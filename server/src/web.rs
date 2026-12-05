// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The admin website: `sara-sync-server admin web` (until Ctrl+C) or the
//! `sara-sync-web` service. The page (`server/web/`) is built into the
//! binary.
//!
//! It is a separate listener from the sync API (127.0.0.1:8081 by default)
//! and opens the same SQLite database, like the admin CLI. Signing in takes
//! a one-time code: `admin web` prints a link with one, `admin web-link`
//! makes one for a website that already runs. Codes live in the database
//! (`admin_logins`, schema v2) because the command that makes a code and the
//! website that takes it can be different processes; only their SHA-256 is
//! stored, each works once, for [`LOGIN_TTL_MS`]. A code becomes a session
//! cookie (HttpOnly, SameSite=Strict) held in this process's memory, so
//! stopping the website signs everyone out. Every `/api/` request also needs
//! the `X-Sara-Admin: 1` header, which a page from another site cannot send
//! without a CORS preflight that this server never answers.
//!
//! The sync server forwards `<public URL>/admin/` to this website
//! ([`proxy_router`]), so with HTTPS set up it opens on the server's own port
//! and certificate while it runs, and answers 404 otherwise. The page uses
//! relative addresses; the forwarded request carries `X-Forwarded-Prefix:
//! /admin` and `X-Forwarded-Proto`, which scope the cookie to `/admin/`
//! (`Secure` over HTTPS).

use crate::auth::{AuthService, LogMailer};
use crate::clock::{Clock, SystemClock};
use crate::config::ServerConfig;
use crate::hasher::Argon2Hasher;
use crate::storage::sqlite::SqliteStorage;
use crate::storage::{Storage, StorageError, StorageTx};
use crate::util::{b64u, random_bytes, sha256_hex};
use crate::{Production, Shared};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Redirect;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The website's default address (`SARA_SYNC_ADMIN_LISTEN`).
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8081";
/// A sign-in code works once, for 15 minutes.
pub const LOGIN_TTL_MS: i64 = 15 * 60 * 1000;
/// A session lasts 12 hours (or until the website stops).
pub const SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000;
const COOKIE: &str = "sara_sync_admin";
/// Where the sync server shows the website.
pub const PREFIX: &str = "/admin";
const API_HEADER: &str = "x-sara-admin";

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLE_CSS: &str = include_str!("../web/style.css");
const ICON_SVG: &str = include_str!("../web/icon.svg");

type Auth = AuthService<Production<SqliteStorage>>;

struct Web {
    storage: SqliteStorage,
    auth: Auth,
    config: ServerConfig,
    /// SHA-256 of the session token → expiry (Unix ms).
    sessions: Mutex<HashMap<String, i64>>,
}

impl Web {
    fn now(&self) -> i64 {
        SystemClock.now_ms()
    }
}

/// Makes a one-time sign-in code (stored as its hash).
pub async fn new_login_code(storage: &SqliteStorage) -> Result<String, String> {
    let now = SystemClock.now_ms();
    let code = b64u(&random_bytes::<24>());
    sqlx::query("DELETE FROM admin_logins WHERE expires_ms <= $1")
        .bind(now)
        .execute(storage.pool())
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("INSERT INTO admin_logins (code_hash, expires_ms, created_ms) VALUES ($1, $2, $3)")
        .bind(sha256_hex(code.as_bytes()))
        .bind(now + LOGIN_TTL_MS)
        .bind(now)
        .execute(storage.pool())
        .await
        .map_err(|e| e.to_string())?;
    Ok(code)
}

/// Uses up a sign-in code; false when unknown, used or expired.
async fn take_login_code(storage: &SqliteStorage, code: &str, now: i64) -> Result<bool, String> {
    let done = sqlx::query("DELETE FROM admin_logins WHERE code_hash = $1 AND expires_ms > $2")
        .bind(sha256_hex(code.trim().as_bytes()))
        .bind(now)
        .execute(storage.pool())
        .await
        .map_err(|e| e.to_string())?;
    Ok(done.rows_affected() == 1)
}

/// The address to open: an unspecified listen address (0.0.0.0, ::) is
/// shown as this computer's loopback.
pub fn site_url(listen: SocketAddr) -> String {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    format!("http://{}/", SocketAddr::new(ip, listen.port()))
}

/// The sign-in link: the code rides in the fragment, which browsers never
/// send to the server or put in a Referer.
pub fn login_url(listen: SocketAddr, code: &str) -> String {
    format!("{}#login={code}", site_url(listen))
}

/// The links to print for a code: through the sync server's HTTPS address
/// when it has one, and on this computer.
pub fn login_links(config: &ServerConfig, listen: SocketAddr, code: &str) -> Vec<String> {
    let mut links = Vec::new();
    if config.public_url.starts_with("https://") {
        links.push(format!("{}{PREFIX}/#login={code}", config.public_url.trim_end_matches('/')));
    }
    links.push(login_url(listen, code));
    links
}

/// Serves the website on `listen` until `stop` finishes. With `link`, prints
/// a sign-in link once it listens (`admin web`); the service runs without.
pub async fn serve(
    storage: SqliteStorage,
    config: ServerConfig,
    listen: SocketAddr,
    link: bool,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    storage.migrate().await.map_err(|e| format!("migrate: {e}"))?;
    clean_backups(&config);
    let listener = tokio::net::TcpListener::bind(listen).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!(
                "{listen} is in use. If the admin website already runs as a service \
                 (sara-sync-web), get a sign-in link with `sara-sync-admin web-link`; \
                 otherwise pick another address with --listen"
            )
        } else {
            format!("bind {listen}: {e}")
        }
    })?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = router(storage.clone(), config.clone());
    if link {
        let code = new_login_code(&storage).await?;
        let links = login_links(&config, addr, &code);
        println!("Sara Sync admin website: {}", links[0]);
        if let Some(local) = links.get(1) {
            println!("On this computer: {local}");
        }
        println!("The link works once, within 15 minutes. Press Ctrl+C to stop the website.");
        if addr.ip().is_loopback() && links.len() == 1 {
            println!(
                "From another computer: ssh -L {port}:127.0.0.1:{port} <this server>, then open \
                 the link there.",
                port = addr.port()
            );
        }
    } else {
        println!("sara-sync-server admin website on {addr}");
    }
    if !addr.ip().is_loopback() {
        tracing::warn!(%addr, "the admin website uses plain HTTP; reach it over a trusted network");
    }
    tracing::info!(%addr, "admin website");
    axum::serve(listener, app).with_graceful_shutdown(stop).await.map_err(|e| e.to_string())
}

/// The website's routes (tests drive it without a socket).
pub fn router(storage: SqliteStorage, config: ServerConfig) -> Router {
    let shared = Shared::<Production<SqliteStorage>>::new(
        storage.clone(),
        SystemClock,
        Argon2Hasher,
        LogMailer,
        config.clone(),
    );
    let web =
        Arc::new(Web { storage, auth: Auth::new(shared), config, sessions: Mutex::default() });
    let api = Router::new()
        .route("/overview", get(overview))
        .route("/users", get(users))
        .route("/users/reset", post(reset_user))
        .route("/users/delete", post(delete_user))
        .route("/invites", get(invites).post(create_invite))
        .route("/invites/delete", post(delete_invite))
        .route("/backup", get(backup))
        .route("/logout", post(logout))
        .route_layer(middleware::from_fn_with_state(web.clone(), require_session))
        .route("/login", post(login))
        .route("/session", get(session))
        .fallback(|| async { api_error(StatusCode::NOT_FOUND, "not_found", "no such API") })
        .layer(middleware::from_fn(require_api_header));
    Router::new()
        .route("/", get(|| async { asset("text/html; charset=utf-8", INDEX_HTML) }))
        .route("/app.js", get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }))
        .route("/style.css", get(|| async { asset("text/css; charset=utf-8", STYLE_CSS) }))
        .route("/icon.svg", get(|| async { asset("image/svg+xml", ICON_SVG) }))
        .nest("/api", api)
        .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
        .layer(middleware::from_fn(security_headers))
        .with_state(web)
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    let set = |h: &mut HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(
        h,
        "content-security-policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
         connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    );
    set(h, "x-content-type-options", "nosniff");
    set(h, "referrer-policy", "no-referrer");
    set(h, "cache-control", "no-store");
    resp
}

fn api_error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({ "error": code, "message": message }))).into_response()
}

async fn require_api_header(req: Request, next: Next) -> Response {
    if req.headers().get(API_HEADER).and_then(|v| v.to_str().ok()) != Some("1") {
        return api_error(StatusCode::FORBIDDEN, "forbidden", "missing X-Sara-Admin header");
    }
    next.run(req).await
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

fn signed_in(web: &Web, headers: &HeaderMap) -> bool {
    let Some(token) = session_token(headers) else { return false };
    let now = web.now();
    let mut sessions = web.sessions.lock().expect("sessions");
    sessions.retain(|_, expires| *expires > now);
    sessions.contains_key(&sha256_hex(token.as_bytes()))
}

async fn require_session(State(web): State<Arc<Web>>, req: Request, next: Next) -> Response {
    if !signed_in(&web, req.headers()) {
        return api_error(StatusCode::UNAUTHORIZED, "unauthorized", "sign in again");
    }
    next.run(req).await
}

fn server_error(e: impl std::fmt::Display) -> Response {
    tracing::error!(error = %e, "admin website");
    api_error(StatusCode::INTERNAL_SERVER_ERROR, "server", "server error (see the log)")
}

fn db_error(e: StorageError) -> Response {
    match e {
        StorageError::Busy => {
            api_error(StatusCode::SERVICE_UNAVAILABLE, "busy", "database busy, try again")
        }
        e => server_error(e),
    }
}

// --- sign-in ----------------------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    code: String,
}

async fn login(
    State(web): State<Arc<Web>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Response {
    let now = web.now();
    match take_login_code(&web.storage, &body.code, now).await {
        Ok(true) => {}
        Ok(false) => {
            return api_error(
                StatusCode::UNAUTHORIZED,
                "bad_link",
                "the sign-in link is used or expired",
            );
        }
        Err(e) => return server_error(e),
    }
    let token = b64u(&random_bytes::<32>());
    web.sessions
        .lock()
        .expect("sessions")
        .insert(sha256_hex(token.as_bytes()), now + SESSION_TTL_MS);
    let cookie =
        format!("{COOKIE}={token}; {}; Max-Age={}", cookie_scope(&headers), SESSION_TTL_MS / 1000);
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

/// `Path=/` here, `Path=/admin/; Secure` behind the sync server's HTTPS.
fn cookie_scope(headers: &HeaderMap) -> String {
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok());
    let path = if get("x-forwarded-prefix") == Some(PREFIX) { "/admin/" } else { "/" };
    let secure = if get("x-forwarded-proto") == Some("https") { "; Secure" } else { "" };
    format!("Path={path}; HttpOnly; SameSite=Strict{secure}")
}

async fn session(State(web): State<Arc<Web>>, headers: HeaderMap) -> Response {
    Json(json!({ "signed_in": signed_in(&web, &headers) })).into_response()
}

async fn logout(State(web): State<Arc<Web>>, headers: HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        web.sessions.lock().expect("sessions").remove(&sha256_hex(token.as_bytes()));
    }
    let cookie = format!("{COOKIE}=; {}; Max-Age=0", cookie_scope(&headers));
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

// --- overview ---------------------------------------------------------------

#[derive(Serialize, Default)]
struct Totals {
    users: usize,
    devices: usize,
    records: u64,
    bytes: u64,
}

async fn overview(State(web): State<Arc<Web>>) -> Response {
    let totals = async {
        let mut tx = web.storage.read().await?;
        let mut t = Totals::default();
        for u in tx.list_users().await? {
            t.users += 1;
            t.devices +=
                tx.list_devices(u.id).await?.iter().filter(|d| d.revoked_ms.is_none()).count();
            for c in tx.collections(u.id).await? {
                t.records += c.count;
                t.bytes += c.bytes;
            }
        }
        Ok::<_, StorageError>(t)
    };
    let totals = match totals.await {
        Ok(t) => t,
        Err(e) => return db_error(e),
    };
    let db = web.config.sqlite_path();
    let database_bytes: u64 = ["", "-wal"]
        .iter()
        .filter_map(|suffix| {
            let mut p = db.clone().into_os_string();
            p.push(suffix);
            std::fs::metadata(p).ok().map(|m| m.len())
        })
        .sum();
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": sara_sync_proto::PROTOCOL_VERSION,
        "public_url": web.config.public_url,
        "registration": web.config.registration,
        "data_dir": web.config.data_dir.display().to_string(),
        "database_bytes": database_bytes,
        "totals": totals,
    }))
    .into_response()
}

// --- accounts ---------------------------------------------------------------

#[derive(Serialize)]
struct DeviceView {
    platform: String,
    created_ms: i64,
    last_seen_ms: i64,
}

#[derive(Serialize)]
struct UserView {
    email: String,
    verified: bool,
    created_ms: i64,
    /// Latest `last_seen_ms` of its devices.
    last_seen_ms: Option<i64>,
    records: u64,
    bytes: u64,
    devices: Vec<DeviceView>,
}

async fn users(State(web): State<Arc<Web>>) -> Response {
    let list = async {
        let mut tx = web.storage.read().await?;
        let mut out = Vec::new();
        for u in tx.list_users().await? {
            let mut devices: Vec<DeviceView> = tx
                .list_devices(u.id)
                .await?
                .into_iter()
                .filter(|d| d.revoked_ms.is_none())
                .map(|d| DeviceView {
                    platform: d.platform,
                    created_ms: d.created_ms,
                    last_seen_ms: d.last_seen_ms,
                })
                .collect();
            devices.sort_by_key(|d| std::cmp::Reverse(d.last_seen_ms));
            let (mut records, mut bytes) = (0, 0);
            for c in tx.collections(u.id).await? {
                records += c.count;
                bytes += c.bytes;
            }
            out.push(UserView {
                email: u.email,
                verified: u.verified,
                created_ms: u.created_ms,
                last_seen_ms: devices.first().map(|d| d.last_seen_ms),
                records,
                bytes,
                devices,
            });
        }
        Ok::<_, StorageError>(out)
    };
    match list.await {
        Ok(users) => Json(json!({ "users": users })).into_response(),
        Err(e) => db_error(e),
    }
}

#[derive(Deserialize)]
struct EmailBody {
    email: String,
}

async fn reset_user(State(web): State<Arc<Web>>, Json(body): Json<EmailBody>) -> Response {
    match web.auth.admin_reset_token(&body.email).await {
        Ok(code) => Json(json!({ "code": code })).into_response(),
        Err(e) if e.status() == 404 => {
            api_error(StatusCode::NOT_FOUND, "no_account", "no account with this email")
        }
        Err(e) if e.status() < 500 => api_error(StatusCode::BAD_REQUEST, "bad_request", &e.message),
        Err(e) => server_error(e.message),
    }
}

async fn delete_user(State(web): State<Arc<Web>>, Json(body): Json<EmailBody>) -> Response {
    let email = sara_sync_proto::account::normalize_email(&body.email);
    let deleted = async {
        let mut tx = web.storage.write(None).await?;
        let Some(user) = tx.user_by_email(&email).await? else { return Ok(false) };
        tx.delete_user(user.id).await?;
        tx.commit().await?;
        Ok::<_, StorageError>(true)
    };
    match deleted.await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => api_error(StatusCode::NOT_FOUND, "no_account", "no account with this email"),
        Err(e) => db_error(e),
    }
}

// --- invites ----------------------------------------------------------------

async fn invites(State(web): State<Arc<Web>>) -> Response {
    let now = web.now();
    let list = async {
        let mut tx = web.storage.read().await?;
        tx.list_invites(now).await
    };
    match list.await {
        Ok(rows) => {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|r| {
                    json!({
                        "id": r.code_hash,
                        "uses_left": r.uses_left,
                        "expires_ms": r.expires_ms,
                        "created_ms": r.created_ms,
                    })
                })
                .collect();
            Json(json!({ "invites": rows })).into_response()
        }
        Err(e) => db_error(e),
    }
}

#[derive(Deserialize)]
struct NewInvite {
    uses: u32,
    expires_days: Option<u32>,
}

async fn create_invite(State(web): State<Arc<Web>>, Json(body): Json<NewInvite>) -> Response {
    if !(1..=10_000).contains(&body.uses)
        || body.expires_days.is_some_and(|d| !(1..=3650).contains(&d))
    {
        return api_error(StatusCode::BAD_REQUEST, "bad_request", "uses 1-10000, days 1-3650");
    }
    let ttl = body.expires_days.map(|d| u64::from(d) * 86_400);
    match web.auth.create_invite(body.uses, ttl).await {
        Ok(code) => Json(json!({ "code": code })).into_response(),
        Err(e) => server_error(e.message),
    }
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

async fn delete_invite(State(web): State<Arc<Web>>, Json(body): Json<IdBody>) -> Response {
    let deleted = async {
        let mut tx = web.storage.write(None).await?;
        tx.delete_invite(&body.id).await?;
        tx.commit().await
    };
    match deleted.await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => db_error(e),
    }
}

// --- backup -----------------------------------------------------------------

/// A consistent copy (`VACUUM INTO` a hidden file in the data directory),
/// streamed and removed: the open file stays readable after the unlink.
async fn backup(State(web): State<Arc<Web>>) -> Response {
    let tmp =
        web.config.data_dir.join(format!(".web-backup-{}.db", sha256_hex(&random_bytes::<16>())));
    if let Err(e) = web.storage.backup(&tmp).await {
        return db_error(e);
    }
    let file = tokio::fs::File::open(&tmp).await;
    let _ = std::fs::remove_file(&tmp);
    let file = match file {
        Ok(f) => f,
        Err(e) => return server_error(e),
    };
    let len = file.metadata().await.map(|m| m.len()).ok();
    let stream = futures_util::stream::unfold(file, |mut file| async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(buf), file))
            }
            Err(e) => Some((Err(e), file)),
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.sqlite3"));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"sara-sync-backup.db\""),
    );
    if let Some(len) = len {
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    resp
}

/// Removes backup copies a stopped website left behind.
pub fn clean_backups(config: &ServerConfig) {
    let Ok(dir) = std::fs::read_dir(&config.data_dir) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".web-backup-") && name.ends_with(".db") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// --- through the sync server ------------------------------------------------

/// Routes for the sync server: `/admin/…` goes to the admin website on
/// `admin` while it runs (404 otherwise). `https` = the sync server's public
/// URL is HTTPS, which makes the session cookie `Secure`.
pub fn proxy_router(admin: SocketAddr, https: bool) -> Router {
    let target = match admin.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => {
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), admin.port())
        }
        IpAddr::V6(ip) if ip.is_unspecified() => {
            SocketAddr::new(Ipv6Addr::LOCALHOST.into(), admin.port())
        }
        _ => admin,
    };
    let forward = move |req: Request| proxy(target, https, req);
    Router::new()
        .route(PREFIX, any(|| async { Redirect::permanent("/admin/") }))
        .route("/admin/", any(forward))
        .route("/admin/{*rest}", any(forward))
}

/// Requests to the website are small JSON bodies.
const PROXY_MAX_BODY: usize = 64 * 1024;

async fn proxy(target: SocketAddr, https: bool, req: Request) -> Response {
    let not_running = || (StatusCode::NOT_FOUND, "not found").into_response();
    let (parts, body) = req.into_parts();
    let path = parts.uri.path_and_query().map_or(PREFIX, |p| p.as_str());
    let Some(rest) = path.strip_prefix(PREFIX).filter(|r| r.starts_with('/')) else {
        return not_running();
    };
    let Ok(uri) = rest.parse::<axum::http::Uri>() else { return not_running() };
    let Ok(body) = axum::body::to_bytes(body, PROXY_MAX_BODY).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response();
    };
    let stream =
        match tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(target))
            .await
        {
            Ok(Ok(s)) => s,
            _ => return not_running(),
        };
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = match hyper::client::conn::http1::handshake::<_, Body>(io).await {
        Ok(pair) => pair,
        Err(e) => return proxy_error(e),
    };
    tokio::spawn(conn);
    let mut out = axum::http::Request::builder().method(parts.method).uri(uri);
    for (name, value) in &parts.headers {
        let hop = matches!(
            name.as_str(),
            "host"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "x-forwarded-prefix"
                | "x-forwarded-proto"
        );
        if !hop {
            out = out.header(name, value);
        }
    }
    let out = out
        .header(header::HOST, target.to_string())
        .header("x-forwarded-prefix", PREFIX)
        .header("x-forwarded-proto", if https { "https" } else { "http" })
        .body(Body::from(body));
    let out = match out {
        Ok(r) => r,
        Err(e) => return proxy_error(e),
    };
    match sender.send_request(out).await {
        Ok(resp) => resp.map(Body::new),
        Err(e) => proxy_error(e),
    }
}

fn proxy_error(e: impl std::fmt::Display) -> Response {
    tracing::warn!(error = %e, "admin website proxy");
    (StatusCode::BAD_GATEWAY, "admin website unavailable").into_response()
}
