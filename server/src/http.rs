// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! HTTP layer (axum). Thin: parse, call the services, map `ApiError` to the
//! status + JSON body of PROTOCOL §4. Every `/v1/…` route except the email
//! verification link requires `Sara-Sync-Protocol` (§3) and answers with it.
//! Handlers read the raw body themselves so oversize bodies are 413
//! `request_too_large` and bad JSON is 400 `bad_request` (axum's own
//! rejections would be 413/422 plain text).

use crate::auth::{AuthService, RegisterOutcome};
use crate::service::{AuthContext, PostOutcome, SyncService, WriteHeaders};
use crate::storage::Storage;
use crate::{Backend, Clock, Shared};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use sara_sync_proto::client_header::SaraClient;
use sara_sync_proto::discovery::WellKnown;
use sara_sync_proto::error::{details, ApiError, ErrorCode};
use sara_sync_proto::storage::{check_body_len, is_page_token, BatchParam, GetQuery, PostBody};
use sara_sync_proto::{headers, ids, PROTOCOL_VERSION};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

/// Internal detail carrying `Retry-After` seconds; moved to the header.
const RETRY_AFTER_DETAIL: &str = "retry_after";

pub struct AppState<B: Backend> {
    pub sync: Arc<SyncService<B>>,
    pub auth: Arc<AuthService<B>>,
    pub shared: Arc<Shared<B>>,
    pub limiter: Arc<RateLimiter>,
}

impl<B: Backend> Clone for AppState<B> {
    fn clone(&self) -> AppState<B> {
        AppState {
            sync: self.sync.clone(),
            auth: self.auth.clone(),
            shared: self.shared.clone(),
            limiter: self.limiter.clone(),
        }
    }
}

impl<B: Backend> AppState<B> {
    pub fn new(shared: Arc<Shared<B>>) -> AppState<B> {
        AppState {
            sync: Arc::new(SyncService::new(shared.clone())),
            auth: Arc::new(AuthService::new(shared.clone())),
            shared,
            limiter: Arc::new(RateLimiter::new(30, 10)),
        }
    }
}

pub fn router<B: Backend>(state: AppState<B>) -> Router {
    Router::new()
        .route(headers::WELL_KNOWN_PATH, get(well_known::<B>))
        .route("/healthz", get(healthz::<B>))
        .route("/v1/account/verify", get(verify_email::<B>))
        .route("/v1/account/prelogin", post(prelogin::<B>))
        .route("/v1/account/register", post(register::<B>))
        .route("/v1/session/login", post(login::<B>))
        .route("/v1/session/refresh", post(refresh::<B>))
        .route("/v1/session/logout", post(logout::<B>))
        .route("/v1/account/password", post(change_password::<B>))
        .route("/v1/account/recovery", post(regenerate_recovery::<B>))
        .route("/v1/account/recover/begin", post(recover_begin::<B>))
        .route("/v1/account/recover/finish", post(recover_finish::<B>))
        .route("/v1/account/reset/begin", post(reset_begin::<B>))
        .route("/v1/account/reset/finish", post(reset_finish::<B>))
        .route("/v1/account", delete(delete_account::<B>))
        .route("/v1/devices", get(devices::<B>))
        .route("/v1/devices/self", put(set_device_name::<B>))
        .route("/v1/devices/{id}", delete(revoke_device::<B>))
        .route("/v1/info/collections", get(info_collections::<B>))
        .route("/v1/storage/{coll}", get(get_records::<B>).post(post_records::<B>))
        .route("/v1/storage/{coll}/schema", post(upgrade_schema::<B>))
        .fallback(not_found)
        .layer(middleware::from_fn(protocol_layer))
        .with_state(state)
}

// --- plumbing ---------------------------------------------------------------

/// `ApiError` → status + `Sara-Sync-Protocol` + JSON body (+ `Retry-After`
/// on 429/503).
pub fn error_response(e: &ApiError) -> Response {
    let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut body = e.clone();
    let retry = body.details.remove(RETRY_AFTER_DETAIL).and_then(|v| v.as_u64());
    let mut resp = (status, [(headers::PROTOCOL, "1")], Json(body)).into_response();
    let retry = match e.error {
        ErrorCode::RateLimited => Some(retry.unwrap_or(1)),
        ErrorCode::Unavailable => Some(retry.unwrap_or(1)),
        _ => None,
    };
    if let Some(s) = retry
        && let Ok(v) = HeaderValue::from_str(&s.to_string())
    {
        resp.headers_mut().insert(headers::RETRY_AFTER, v);
    }
    resp
}

fn finish(r: Result<Response, ApiError>) -> Response {
    r.unwrap_or_else(|e| error_response(&e))
}

fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    (status, Json(body)).into_response()
}

fn bad_request(field: &str, message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::BadRequest, message).with(details::FIELD, field)
}

fn rate_limited(retry_after: u64) -> ApiError {
    ApiError::new(ErrorCode::RateLimited, "too many requests, slow down")
        .with(RETRY_AFTER_DETAIL, retry_after)
}

/// PROTOCOL §3: missing or older than `min` → 426, newer than `max` → 400.
fn check_protocol(h: &HeaderMap) -> Result<(), ApiError> {
    let Some(v) = h.get(headers::PROTOCOL) else {
        return Err(ApiError::new(ErrorCode::ProtocolTooOld, "missing Sara-Sync-Protocol header"));
    };
    let v: u32 = v.to_str().ok().and_then(|s| s.trim().parse().ok()).ok_or_else(|| {
        bad_request(headers::PROTOCOL, "Sara-Sync-Protocol must be a decimal number")
    })?;
    if v < PROTOCOL_VERSION {
        return Err(ApiError::new(ErrorCode::ProtocolTooOld, "protocol too old"));
    }
    if v > PROTOCOL_VERSION {
        return Err(ApiError::new(
            ErrorCode::ProtocolUnsupported,
            "protocol newer than this server",
        ));
    }
    Ok(())
}

async fn protocol_layer(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let enforce = path.starts_with("/v1/") && path != "/v1/account/verify";
    if enforce && let Err(e) = check_protocol(req.headers()) {
        return error_response(&e);
    }
    let mut resp = next.run(req).await;
    if enforce {
        resp.headers_mut().insert(headers::PROTOCOL, HeaderValue::from_static("1"));
    }
    resp
}

async fn not_found() -> Response {
    error_response(&ApiError::new(ErrorCode::NotFound, "no such endpoint"))
}

async fn read_body<B: Backend>(
    st: &AppState<B>,
    h: &HeaderMap,
    body: Body,
) -> Result<Bytes, ApiError> {
    let limits = &st.shared.config.limits;
    if let Some(len) = h
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
    {
        check_body_len(len, limits)?;
    }
    let max = usize::try_from(limits.max_request_bytes).unwrap_or(usize::MAX);
    let bytes = axum::body::to_bytes(body, max).await.map_err(|_| {
        ApiError::new(ErrorCode::RequestTooLarge, "request body too large")
            .with(details::LIMIT, limits.max_request_bytes)
    })?;
    check_body_len(bytes.len(), limits)?;
    Ok(bytes)
}

fn parse_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(bytes)
        .map_err(|e| bad_request("body", format!("invalid JSON body: {e}")))
}

async fn json_body<B: Backend, T: DeserializeOwned>(
    st: &AppState<B>,
    req: Request,
) -> Result<(HeaderMap, T, Bytes), ApiError> {
    let (parts, body) = req.into_parts();
    let bytes = read_body(st, &parts.headers, body).await?;
    let value = parse_json(&bytes)?;
    Ok((parts.headers, value, bytes))
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ApiError> {
    h.get(name)
        .map(|v| v.to_str().map_err(|_| bad_request(name, "header is not ASCII")))
        .transpose()
}

async fn authenticate<B: Backend>(
    st: &AppState<B>,
    h: &HeaderMap,
) -> Result<AuthContext, ApiError> {
    let bearer = header_str(h, headers::AUTHORIZATION)?
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    let client = header_str(h, headers::CLIENT)?;
    st.auth.authenticate(bearer, client).await
}

/// The write headers (presence is the service's 428; format errors are 400 here).
fn write_headers(h: &HeaderMap) -> Result<WriteHeaders, ApiError> {
    let if_unmodified_since = header_str(h, headers::IF_UNMODIFIED_SINCE_SEQ)?
        .map(|v| {
            v.trim().parse::<u64>().map_err(|_| {
                bad_request(headers::IF_UNMODIFIED_SINCE_SEQ, "expected an unsigned decimal")
            })
        })
        .transpose()?;
    let upload_id = header_str(h, headers::UPLOAD_ID)?
        .map(|v| {
            let v = v.trim();
            if ids::is_upload_id(v) {
                Ok(v.to_string())
            } else {
                Err(ApiError::new(ErrorCode::InvalidId, "invalid upload id")
                    .with(details::FIELD, headers::UPLOAD_ID))
            }
        })
        .transpose()?;
    let client = header_str(h, headers::CLIENT)?
        .map(|v| SaraClient::parse(v).map_err(|e| bad_request(headers::CLIENT, e.to_string())))
        .transpose()?;
    Ok(WriteHeaders { if_unmodified_since, upload_id, client })
}

fn query_pairs(q: Option<&str>) -> HashMap<String, String> {
    q.unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (p.to_string(), String::new()),
        })
        .collect()
}

/// The client address for rate limits: the peer, or the right-most
/// `X-Forwarded-For` entry when the peer is a trusted proxy. Never stored.
fn client_ip<B: Backend>(st: &AppState<B>, req: &Request) -> String {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let Some(peer) = peer else {
        return "local".to_string();
    };
    if st.shared.config.trusted_proxies.contains(&peer)
        && let Some(ip) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return ip.to_string();
    }
    peer.to_string()
}

fn email_key(email: &str) -> String {
    format!("acct:{}", sara_sync_proto::account::normalize_email(email))
}

impl<B: Backend> AppState<B> {
    fn now(&self) -> i64 {
        self.shared.clock.now_ms()
    }

    /// 429 when any key is already over budget (does not consume).
    fn peek_limits(&self, keys: &[String]) -> Result<(), ApiError> {
        let now = self.now();
        for k in keys {
            self.limiter.peek(k, 1, now).map_err(rate_limited)?;
        }
        Ok(())
    }

    /// Consumes one unit of every key; 429 when one is over budget.
    fn charge(&self, keys: &[String]) -> Result<(), ApiError> {
        let now = self.now();
        let mut worst = None;
        for k in keys {
            if let Err(s) = self.limiter.check(k, 1, now) {
                worst = Some(worst.map_or(s, |w: u64| w.max(s)));
            }
        }
        worst.map_or(Ok(()), |s| Err(rate_limited(s)))
    }

    /// Failed credentials cost budget; success is free.
    fn charge_on_failure<T>(&self, keys: &[String], r: Result<T, ApiError>) -> Result<T, ApiError> {
        if let Err(e) = &r
            && matches!(e.error, ErrorCode::InvalidCredentials | ErrorCode::InvalidToken)
        {
            let _ = self.charge(keys);
        }
        r
    }
}

// --- discovery, health, verification ------------------------------------------

async fn well_known<B: Backend>(State(st): State<AppState<B>>) -> Json<WellKnown> {
    let mut known = st.shared.config.well_known();
    // The admin screen can change who may sign up while the server runs.
    if let Ok(registration) = st.auth.registration().await {
        known.registration = registration;
    }
    Json(known)
}

async fn healthz<B: Backend>(State(st): State<AppState<B>>) -> Response {
    match st.shared.storage.ping().await {
        Ok(()) => (StatusCode::OK, "ok").into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "healthz");
            (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response()
        }
    }
}

async fn verify_email<B: Backend>(
    State(st): State<AppState<B>>,
    RawQuery(q): RawQuery,
) -> Response {
    let token = query_pairs(q.as_deref()).remove("token").unwrap_or_default();
    match st.auth.verify_email(&token).await {
        Ok(()) => Html(
            "<!doctype html><title>Sara Sync</title><p>Email confirmed. You can return to Sara.</p>",
        )
        .into_response(),
        Err(_) => (
            StatusCode::BAD_REQUEST,
            Html(
                "<!doctype html><title>Sara Sync</title><p>This link is invalid or has expired.</p>",
            ),
        )
            .into_response(),
    }
}

// --- accounts and sessions (§5) -------------------------------------------------

async fn prelogin<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let (_, r, _) = json_body(&st, req).await?;
            Ok(json(StatusCode::OK, &st.auth.prelogin(r).await?))
        }
        .await,
    )
}

async fn register<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            st.charge(&[format!("register:{}", client_ip(&st, &req))])?;
            let (_, r, _) = json_body(&st, req).await?;
            Ok(match st.auth.register(r).await? {
                RegisterOutcome::LoggedIn(l) => json(StatusCode::CREATED, &l),
                RegisterOutcome::Accepted(a) => json(StatusCode::ACCEPTED, &a),
            })
        }
        .await,
    )
}

async fn login<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let ip = format!("ip:{}", client_ip(&st, &req));
            let (_, r, _): (_, sara_sync_proto::account::LoginRequest, _) =
                json_body(&st, req).await?;
            let keys = [ip, email_key(&r.email)];
            st.peek_limits(&keys)?;
            let out = st.charge_on_failure(&keys, st.auth.login(r).await)?;
            Ok(json(StatusCode::OK, &out))
        }
        .await,
    )
}

async fn refresh<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let keys = [format!("ip:{}", client_ip(&st, &req))];
            st.peek_limits(&keys)?;
            let (_, r, _) = json_body(&st, req).await?;
            let out = st.charge_on_failure(&keys, st.auth.refresh(r).await)?;
            Ok(json(StatusCode::OK, &out))
        }
        .await,
    )
}

async fn logout<B: Backend>(State(st): State<AppState<B>>, h: HeaderMap) -> Response {
    finish(
        async {
            let a = authenticate(&st, &h).await?;
            st.auth.logout(&a).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn change_password<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let (h, r, _) = json_body(&st, req).await?;
            let a = authenticate(&st, &h).await?;
            let keys = [format!("user:{}", a.user)];
            st.peek_limits(&keys)?;
            st.charge_on_failure(&keys, st.auth.change_password(&a, r).await)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn regenerate_recovery<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let (h, r, _) = json_body(&st, req).await?;
            let a = authenticate(&st, &h).await?;
            let keys = [format!("user:{}", a.user)];
            st.peek_limits(&keys)?;
            st.charge_on_failure(&keys, st.auth.regenerate_recovery(&a, r).await)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn recover_begin<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let ip = format!("ip:{}", client_ip(&st, &req));
            let (_, r, _): (_, sara_sync_proto::account::RecoverBeginRequest, _) =
                json_body(&st, req).await?;
            let keys = [ip, email_key(&r.email)];
            st.peek_limits(&keys)?;
            let out = st.charge_on_failure(&keys, st.auth.recover_begin(r).await)?;
            Ok(json(StatusCode::OK, &out))
        }
        .await,
    )
}

async fn recover_finish<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let keys = [format!("ip:{}", client_ip(&st, &req))];
            st.peek_limits(&keys)?;
            let (_, r, _) = json_body(&st, req).await?;
            let out = st.charge_on_failure(&keys, st.auth.recover_finish(r).await)?;
            Ok(json(StatusCode::OK, &out))
        }
        .await,
    )
}

async fn reset_begin<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let ip = format!("ip:{}", client_ip(&st, &req));
            let (_, r, _): (_, sara_sync_proto::account::ResetBeginRequest, _) =
                json_body(&st, req).await?;
            st.charge(&[ip, email_key(&r.email)])?;
            st.auth.reset_begin(r).await?;
            Ok(StatusCode::ACCEPTED.into_response())
        }
        .await,
    )
}

async fn reset_finish<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let keys = [format!("ip:{}", client_ip(&st, &req))];
            st.peek_limits(&keys)?;
            let (_, r, _) = json_body(&st, req).await?;
            let out = st.charge_on_failure(&keys, st.auth.reset_finish(r).await)?;
            Ok(json(StatusCode::OK, &out))
        }
        .await,
    )
}

async fn delete_account<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let (h, r, _) = json_body(&st, req).await?;
            let a = authenticate(&st, &h).await?;
            let keys = [format!("user:{}", a.user)];
            st.peek_limits(&keys)?;
            st.charge_on_failure(&keys, st.auth.delete_account(&a, r).await)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

// --- devices (§6) -------------------------------------------------------------------

async fn devices<B: Backend>(State(st): State<AppState<B>>, h: HeaderMap) -> Response {
    finish(
        async {
            let a = authenticate(&st, &h).await?;
            Ok(json(StatusCode::OK, &st.auth.devices(&a).await?))
        }
        .await,
    )
}

async fn set_device_name<B: Backend>(State(st): State<AppState<B>>, req: Request) -> Response {
    finish(
        async {
            let (h, r, _) = json_body(&st, req).await?;
            let a = authenticate(&st, &h).await?;
            st.auth.set_device_name(&a, r).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn revoke_device<B: Backend>(
    State(st): State<AppState<B>>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Response {
    finish(
        async {
            let a = authenticate(&st, &h).await?;
            st.auth.revoke_device(&a, &id).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

// --- storage (§9) -------------------------------------------------------------------

async fn info_collections<B: Backend>(State(st): State<AppState<B>>, h: HeaderMap) -> Response {
    finish(
        async {
            let a = authenticate(&st, &h).await?;
            Ok(json(StatusCode::OK, &st.sync.info_collections(&a).await?))
        }
        .await,
    )
}

fn get_query(q: Option<&str>) -> Result<GetQuery, ApiError> {
    let mut pairs = query_pairs(q);
    let since = pairs
        .remove("since")
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| bad_request("since", "since=<seq> is required"))?;
    let limit = match pairs.remove("limit") {
        None => None,
        Some(l) => {
            Some(l.parse::<u32>().map_err(|_| bad_request("limit", "limit must be a number"))?)
        }
    };
    let page = pairs.remove("page").filter(|p| !p.is_empty());
    if page.as_deref().is_some_and(|p| !is_page_token(p)) {
        return Err(bad_request("page", "invalid page token"));
    }
    Ok(GetQuery { since, limit, page })
}

async fn get_records<B: Backend>(
    State(st): State<AppState<B>>,
    Path(coll): Path<String>,
    RawQuery(q): RawQuery,
    h: HeaderMap,
) -> Response {
    finish(
        async {
            let a = authenticate(&st, &h).await?;
            let query = get_query(q.as_deref())?;
            Ok(json(StatusCode::OK, &st.sync.get_records(&a, &coll, query).await?))
        }
        .await,
    )
}

fn batch_param(q: Option<&str>) -> Result<BatchParam, ApiError> {
    let pairs = query_pairs(q);
    let commit = match pairs.get("commit").map(String::as_str) {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(bad_request("commit", "commit must be true or false")),
    };
    BatchParam::from_query(pairs.get("batch").map(String::as_str), commit)
        .map_err(|m| bad_request("batch", m))
}

async fn post_records<B: Backend>(
    State(st): State<AppState<B>>,
    Path(coll): Path<String>,
    RawQuery(q): RawQuery,
    req: Request,
) -> Response {
    finish(
        async {
            let (parts, body) = req.into_parts();
            let a = authenticate(&st, &parts.headers).await?;
            let wh = write_headers(&parts.headers)?;
            let batch = batch_param(q.as_deref())?;
            let bytes = read_body(&st, &parts.headers, body).await?;
            let body: PostBody = parse_json(&bytes)?;
            Ok(match st.sync.post_records(&a, &coll, wh, batch, body, &bytes).await? {
                PostOutcome::Written(r) => json(StatusCode::OK, &r),
                PostOutcome::BatchStarted(b) => json(StatusCode::OK, &b),
                PostOutcome::BatchAppended(b) => json(StatusCode::OK, &b),
            })
        }
        .await,
    )
}

async fn upgrade_schema<B: Backend>(
    State(st): State<AppState<B>>,
    Path(coll): Path<String>,
    req: Request,
) -> Response {
    finish(
        async {
            let (parts, body) = req.into_parts();
            let a = authenticate(&st, &parts.headers).await?;
            let wh = write_headers(&parts.headers)?;
            let bytes = read_body(&st, &parts.headers, body).await?;
            let r = parse_json(&bytes)?;
            Ok(json(StatusCode::OK, &st.sync.upgrade_schema(&a, &coll, wh, r).await?))
        }
        .await,
    )
}

// --- rate limiting ------------------------------------------------------------------

/// In-memory token buckets (IP and account keys); nothing is persisted.
pub struct RateLimiter {
    per_minute: u32,
    burst: u32,
    buckets: Mutex<HashMap<String, (f64, i64)>>,
}

impl RateLimiter {
    pub fn new(per_minute: u32, burst: u32) -> RateLimiter {
        RateLimiter { per_minute, burst, buckets: Mutex::new(HashMap::new()) }
    }

    fn refilled(&self, entry: (f64, i64), now_ms: i64) -> f64 {
        let rate_per_ms = f64::from(self.per_minute) / 60_000.0;
        let elapsed = (now_ms - entry.1).max(0) as f64;
        (entry.0 + elapsed * rate_per_ms).min(f64::from(self.burst))
    }

    fn retry_after(&self, tokens: f64, cost: f64) -> u64 {
        let rate_per_ms = f64::from(self.per_minute) / 60_000.0;
        ((cost - tokens) / rate_per_ms / 1000.0).ceil().max(1.0) as u64
    }

    /// `Err(retry_after_secs)` when `key` is over its budget.
    pub fn check(&self, key: &str, cost: u32, now_ms: i64) -> Result<(), u64> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        if buckets.len() > 100_000 {
            // bound memory: forget buckets that are full again
            let burst = f64::from(self.burst);
            buckets.retain(|_, e| self.refilled(*e, now_ms) < burst);
        }
        let entry = buckets.entry(key.to_string()).or_insert((f64::from(self.burst), now_ms));
        let tokens = self.refilled(*entry, now_ms);
        let cost = f64::from(cost);
        if tokens >= cost {
            *entry = (tokens - cost, now_ms);
            Ok(())
        } else {
            *entry = (tokens, now_ms);
            Err(self.retry_after(tokens, cost))
        }
    }

    /// Like `check` without consuming.
    pub fn peek(&self, key: &str, cost: u32, now_ms: i64) -> Result<(), u64> {
        let buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = buckets.get(key) else {
            return Ok(());
        };
        let tokens = self.refilled(*entry, now_ms);
        if tokens >= f64::from(cost) {
            Ok(())
        } else {
            Err(self.retry_after(tokens, f64::from(cost)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_refills() {
        let l = RateLimiter::new(60, 2);
        assert!(l.check("ip:1", 1, 0).is_ok());
        assert!(l.peek("ip:1", 1, 0).is_ok());
        assert!(l.check("ip:1", 1, 0).is_ok());
        assert_eq!(l.peek("ip:1", 1, 0), Err(1));
        assert_eq!(l.check("ip:1", 1, 0), Err(1));
        assert!(l.check("ip:2", 1, 0).is_ok(), "keys are independent");
        assert!(l.check("ip:1", 1, 1_000).is_ok(), "one token per second");
    }

    #[test]
    fn protocol_header_rules() {
        let mut h = HeaderMap::new();
        assert_eq!(check_protocol(&h).unwrap_err().error, ErrorCode::ProtocolTooOld);
        h.insert(headers::PROTOCOL, HeaderValue::from_static("0"));
        assert_eq!(check_protocol(&h).unwrap_err().error, ErrorCode::ProtocolTooOld);
        h.insert(headers::PROTOCOL, HeaderValue::from_static("2"));
        assert_eq!(check_protocol(&h).unwrap_err().error, ErrorCode::ProtocolUnsupported);
        h.insert(headers::PROTOCOL, HeaderValue::from_static("x"));
        assert_eq!(check_protocol(&h).unwrap_err().error, ErrorCode::BadRequest);
        h.insert(headers::PROTOCOL, HeaderValue::from_static(" 1 "));
        assert!(check_protocol(&h).is_ok());
    }
}
