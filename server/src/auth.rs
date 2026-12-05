// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Accounts, sessions, devices (M10 WP3; PROTOCOL §5, §6).
//!
//! Tokens are 32 random bytes (b64u); only their SHA-256 is stored. A
//! revoked session is not deleted but marked in `tokens.replaced_by`
//! ([`REVOKED_MARK`], [`RESET_MARK`], [`REAUTH_MARK`]) so the device's next
//! request gets the specific 401 (`device_revoked`, `account_reset`,
//! `reauth_required`). Marks only ever get stronger ([`mark_session`]): a
//! device that sleeps through several events gets the strongest pending
//! reason — revoked > reset > reauth — whatever their order (simulator
//! finding K1: a later logout-others must not turn `account_reset` into
//! `reauth_required`, let alone into `device_revoked`). A revoked device
//! keeps its marked token rows until they expire; its device row survives an
//! account reset, so the id stays refused. A new login of the device deletes
//! its old rows.
//! Refresh rotation derives the new pair from the presented refresh token
//! with a server key (HMAC), so a repeat within the 60 s grace window gets
//! the same pair without the server storing any token.

use crate::hasher::SecretHasher;
use crate::service::{invalid_token, parse_schemas, AuthContext};
use crate::storage::{
    DeviceRow, InviteRow, NewUser, Storage, StorageError, StorageTx, TokenKind, TokenRow, UserId,
    UserRow,
};
use crate::util::{
    b64u, bad_request, hmac_sha256, new_token, random_bytes, sha256_hex, storage_err,
};
use crate::{Backend, Clock, Shared};
use base64::Engine;
use sara_sync_proto::account::{
    normalize_email, Credentials, DeleteAccountRequest, DeviceHello, KdfParams, LoginRequest,
    LoginResponse, PasswordChangeRequest, Platform, PreloginRequest, PreloginResponse,
    RecoverBeginRequest, RecoverBeginResponse, RecoverFinishRequest, RecoveryBundle,
    RecoveryRegenRequest, RefreshRequest, RefreshResponse, RegisterAccepted, RegisterRequest,
    ResetBeginRequest, ResetFinishRequest,
};
use sara_sync_proto::client_header::SaraClient;
use sara_sync_proto::devices::{DeviceInfo, DeviceList, SetDeviceName};
use sara_sync_proto::discovery::Registration;
use sara_sync_proto::error::{ApiError, ErrorCode};
use sara_sync_proto::ids;
use std::future::{ready, Future};
use std::sync::Arc;
use tokio::sync::OnceCell;

pub const ACCESS_TTL_SECS: u64 = 15 * 60;
pub const REFRESH_TTL_SECS: u64 = 90 * 24 * 60 * 60;
pub const RECOVERY_TTL_SECS: u64 = 5 * 60;
pub const RESET_TTL_SECS: u64 = 24 * 60 * 60;
pub const VERIFY_TTL_SECS: u64 = 24 * 60 * 60;
/// A rotated refresh token presented again within this window gets the same new pair.
pub const REFRESH_GRACE_MS: i64 = 60_000;
/// `last_seen_ms` is rewritten at most this often (one write per minute, not per request).
pub const TOUCH_INTERVAL_MS: i64 = 60_000;
/// `tokens.replaced_by` of a session revoked by a password change with
/// `logout_others`, a recovery or a refresh-token reuse.
pub const REAUTH_MARK: &str = "!reauth";
/// `tokens.replaced_by` of a session that predates an account reset.
pub const RESET_MARK: &str = "!reset";
/// `tokens.replaced_by` of a session of a revoked device (PROTOCOL §6).
pub const REVOKED_MARK: &str = "!revoked";

/// Strength of a `replaced_by` value: a rotated refresh token (a token hash)
/// or none = 0 < reauth < reset < revoked.
fn mark_rank(replaced_by: Option<&str>) -> u8 {
    match replaced_by {
        Some(REVOKED_MARK) => 3,
        Some(RESET_MARK) => 2,
        Some(REAUTH_MARK) => 1,
        _ => 0,
    }
}

/// Marks a session token revoked with `mark` unless it already carries an
/// equal or stronger mark; `true` when the row changed (and must be stored).
fn mark_session(t: &mut TokenRow, mark: &str, now: i64) -> bool {
    if mark_rank(Some(mark)) <= mark_rank(t.replaced_by.as_deref()) {
        return false;
    }
    t.replaced_by = Some(mark.to_string());
    t.used_ms.get_or_insert(now);
    true
}
/// `server_meta` key of the 32-byte server secret (fake prelogin salts, refresh rotation).
pub const SERVER_SECRET_KEY: &str = "server_secret";
/// `server_meta` key of who may sign up, set from the admin screen
/// (`sara-sync-admin signup`): it comes before `SARA_SYNC_REGISTRATION`.
pub const REGISTRATION_KEY: &str = "registration";
/// Upper bound for envelope strings (wrapped keys, device names).
pub const MAX_ENVELOPE_LEN: usize = 4096;

/// Outgoing mail (verification links, reset links). SMTP lands before the
/// default server opens publicly (M10.md Y17).
pub trait Mailer: Send + Sync + 'static {
    fn send(
        &self,
        to: &str,
        subject: &str,
        body: &str,
    ) -> impl Future<Output = Result<(), String>> + Send;
}

/// Logs that a mail would be sent (never the address or the body).
#[derive(Debug, Clone, Copy, Default)]
pub struct LogMailer;

impl Mailer for LogMailer {
    fn send(
        &self,
        to: &str,
        subject: &str,
        body: &str,
    ) -> impl Future<Output = Result<(), String>> + Send {
        tracing::info!(
            to_len = to.len(),
            subject,
            body_len = body.len(),
            "mail not sent (log mailer)"
        );
        ready(Ok(()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterOutcome {
    /// 201 + session.
    LoggedIn(LoginResponse),
    /// 202: email verification required.
    Accepted(RegisterAccepted),
}

fn err(code: ErrorCode, message: &str) -> ApiError {
    ApiError::new(code, message)
}

fn invalid_credentials() -> ApiError {
    err(ErrorCode::InvalidCredentials, "invalid credentials")
}

fn ms(secs: u64) -> i64 {
    i64::try_from(secs).unwrap_or(i64::MAX / 1000) * 1000
}

pub fn platform_str(p: Platform) -> &'static str {
    match p {
        Platform::Windows => "windows",
        Platform::Linux => "linux",
        Platform::Mac => "mac",
    }
}

fn parse_platform(s: &str) -> Platform {
    match s {
        "windows" => Platform::Windows,
        "mac" => Platform::Mac,
        _ => Platform::Linux,
    }
}

/// The opaque `user_id` of the login response: b64u of the 8-byte id.
pub fn user_id_string(id: UserId) -> String {
    b64u(&(id as u64).to_be_bytes())
}

fn b64u_decode(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).ok()
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// SHA-256 (hex) of the decoded recovery verifier.
pub fn verifier_hash(verifier: &str) -> String {
    sha256_hex(&b64u_decode(verifier).unwrap_or_default())
}

// --- request validation (400 bad_request with `field`) -----------------------

fn check_email(email: &str) -> Result<String, ApiError> {
    let e = normalize_email(email);
    if e.is_empty() || e.len() > 254 || !e.contains('@') {
        return Err(bad_request("email", "invalid email"));
    }
    Ok(e)
}

fn check_b64u32(s: &str, field: &str) -> Result<(), ApiError> {
    if ids::is_b64u(s, 32) {
        Ok(())
    } else {
        Err(bad_request(field, "expected 32 bytes b64u"))
    }
}

fn check_envelope(s: &str, field: &str) -> Result<(), ApiError> {
    let ok = !s.is_empty()
        && s.len() <= MAX_ENVELOPE_LEN
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(bad_request(field, "invalid envelope"))
    }
}

fn check_kdf(kdf: &KdfParams, field: &str) -> Result<(), ApiError> {
    if kdf.is_acceptable() {
        Ok(())
    } else {
        Err(bad_request(field, "unacceptable kdf parameters"))
    }
}

fn check_credentials(c: &Credentials, prefix: &str) -> Result<(), ApiError> {
    check_b64u32(&c.auth_key, &format!("{prefix}auth_key"))?;
    check_kdf(&c.kdf, &format!("{prefix}kdf"))?;
    check_envelope(&c.wrapped_root_key, &format!("{prefix}wrapped_root_key"))
}

fn check_recovery(r: &RecoveryBundle) -> Result<(), ApiError> {
    check_envelope(&r.wrapped_root_key, "recovery.wrapped_root_key")?;
    check_b64u32(&r.verifier, "recovery.verifier")
}

fn check_device(d: &DeviceHello) -> Result<(), ApiError> {
    if ids::is_uuid(&d.id) {
        Ok(())
    } else {
        Err(bad_request("device.id", "device id must be a UUID"))
    }
}

/// `open`, `invite`, `closed` (discovery, `SARA_SYNC_REGISTRATION`).
pub fn registration_name(r: Registration) -> &'static str {
    match r {
        Registration::Open => "open",
        Registration::Invite => "invite",
        Registration::Closed => "closed",
    }
}

pub fn parse_registration(name: &str) -> Option<Registration> {
    match name.trim() {
        "open" => Some(Registration::Open),
        "invite" => Some(Registration::Invite),
        "closed" => Some(Registration::Closed),
        _ => None,
    }
}

/// Invite codes are compared upper-case without separators.
pub fn normalize_invite(code: &str) -> String {
    code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

fn new_invite_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes = random_bytes::<12>();
    let chars: Vec<char> = bytes.iter().map(|b| ALPHABET[(*b as usize) % 32] as char).collect();
    chars.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

type Tx<B> = <<B as Backend>::Storage as Storage>::Tx;

pub struct AuthService<B: Backend> {
    shared: Arc<Shared<B>>,
    secret: OnceCell<[u8; 32]>,
    dummy_hash: OnceCell<String>,
}

impl<B: Backend> AuthService<B> {
    pub fn new(shared: Arc<Shared<B>>) -> AuthService<B> {
        AuthService { shared, secret: OnceCell::new(), dummy_hash: OnceCell::new() }
    }

    pub fn shared(&self) -> &Arc<Shared<B>> {
        &self.shared
    }

    fn now(&self) -> i64 {
        self.shared.clock.now_ms()
    }

    /// The server secret from `server_meta` (generated on first use).
    async fn secret(&self) -> Result<[u8; 32], ApiError> {
        self.secret
            .get_or_try_init(|| async {
                let storage = &self.shared.storage;
                let mut tx = storage.read().await.map_err(storage_err)?;
                let found = tx.meta_get(SERVER_SECRET_KEY).await.map_err(storage_err)?;
                drop(tx);
                let hex_value = match found {
                    Some(v) => v,
                    None => {
                        let mut tx = storage.write(None).await.map_err(storage_err)?;
                        let v = match tx.meta_get(SERVER_SECRET_KEY).await.map_err(storage_err)? {
                            Some(v) => v,
                            None => {
                                let v = crate::util::hex(&random_bytes::<32>());
                                tx.meta_put(SERVER_SECRET_KEY, &v).await.map_err(storage_err)?;
                                v
                            }
                        };
                        tx.commit().await.map_err(storage_err)?;
                        v
                    }
                };
                let mut out = [0u8; 32];
                if hex_value.len() != 64 {
                    return Err(err(ErrorCode::Internal, "bad server secret"));
                }
                for (i, o) in out.iter_mut().enumerate() {
                    *o = u8::from_str_radix(&hex_value[2 * i..2 * i + 2], 16)
                        .map_err(|_| err(ErrorCode::Internal, "bad server secret"))?;
                }
                Ok(out)
            })
            .await
            .copied()
    }

    async fn subkey(&self, label: &str) -> Result<[u8; 32], ApiError> {
        Ok(hmac_sha256(&self.secret().await?, label.as_bytes()))
    }

    /// Verifies `auth_key` against the user (or a dummy hash for no user, so
    /// both paths cost one slow hash).
    async fn check_password(&self, user: Option<&UserRow>, auth_key: &str) -> bool {
        match user {
            Some(u) => self.shared.hasher.verify(auth_key.as_bytes(), &u.auth_hash).await,
            None => {
                let dummy = self
                    .dummy_hash
                    .get_or_init(|| self.shared.hasher.hash(b"sara-sync dummy auth key"))
                    .await;
                let _ = self.shared.hasher.verify(auth_key.as_bytes(), dummy).await;
                false
            }
        }
    }

    async fn user_by_email(&self, email: &str) -> Result<Option<UserRow>, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        tx.user_by_email(email).await.map_err(storage_err)
    }

    async fn user_by_id(&self, id: UserId) -> Result<UserRow, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        tx.user_by_id(id).await.map_err(storage_err)?.ok_or_else(invalid_token)
    }

    async fn token_row(&self, token: &str) -> Result<Option<TokenRow>, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        tx.token(&sha256_hex(token.as_bytes())).await.map_err(storage_err)
    }

    fn login_response(
        &self,
        u: &UserRow,
        access: String,
        refresh: String,
    ) -> Result<LoginResponse, ApiError> {
        let kdf: KdfParams = serde_json::from_str(&u.kdf)
            .map_err(|_| err(ErrorCode::Internal, "stored kdf parameters are unreadable"))?;
        Ok(LoginResponse {
            user_id: user_id_string(u.id),
            sync_id: u.sync_id.clone(),
            access_token: access,
            access_expires_in: ACCESS_TTL_SECS,
            refresh_token: refresh,
            refresh_expires_in: REFRESH_TTL_SECS,
            wrapped_root_key: u.wrapped_root_key.clone(),
            kdf,
            recovery_set: u.recovery_verifier_hash.is_some(),
        })
    }

    async fn put_pair(
        tx: &mut Tx<B>,
        user: UserId,
        device: &str,
        access: &str,
        refresh: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        for (token, kind, ttl) in [
            (access, TokenKind::Access, ACCESS_TTL_SECS),
            (refresh, TokenKind::Refresh, REFRESH_TTL_SECS),
        ] {
            tx.put_token(&TokenRow {
                hash: sha256_hex(token.as_bytes()),
                kind,
                user,
                device: Some(device.to_string()),
                expires_ms: now.saturating_add(ms(ttl)),
                used_ms: None,
                replaced_by: None,
                created_ms: now,
            })
            .await
            .map_err(storage_err)?;
        }
        Ok(())
    }

    /// Creates or continues the device row and gives it a fresh session.
    async fn login_device(
        tx: &mut Tx<B>,
        user: UserId,
        d: &DeviceHello,
        now: i64,
    ) -> Result<(String, String), ApiError> {
        let existing = tx.device(user, &d.id).await.map_err(storage_err)?;
        if existing.as_ref().is_some_and(|e| e.revoked_ms.is_some()) {
            return Err(err(ErrorCode::DeviceRevoked, "this device was revoked"));
        }
        let row = DeviceRow {
            user,
            id: d.id.clone(),
            platform: platform_str(d.platform).to_string(),
            name_enc: existing.as_ref().and_then(|e| e.name_enc.clone()),
            schemas: existing.as_ref().map_or_else(|| "{}".to_string(), |e| e.schemas.clone()),
            created_ms: existing.as_ref().map_or(now, |e| e.created_ms),
            last_seen_ms: now,
            revoked_ms: None,
        };
        tx.put_device(&row).await.map_err(storage_err)?;
        tx.delete_tokens(user, Some(&d.id), &[TokenKind::Access, TokenKind::Refresh])
            .await
            .map_err(storage_err)?;
        let (access, refresh) = (new_token(), new_token());
        Self::put_pair(tx, user, &d.id, &access, &refresh, now).await?;
        Ok((access, refresh))
    }

    /// Marks the sessions (access + refresh rows) matching `which` revoked
    /// with `mark`; a stronger mark already on a row stays ([`mark_session`]).
    async fn revoke_sessions(
        tx: &mut Tx<B>,
        user: UserId,
        mark: &str,
        which: impl Fn(&TokenRow) -> bool,
        now: i64,
    ) -> Result<(), ApiError> {
        for mut t in tx.list_tokens(user).await.map_err(storage_err)? {
            if matches!(t.kind, TokenKind::Access | TokenKind::Refresh)
                && which(&t)
                && mark_session(&mut t, mark, now)
            {
                tx.put_token(&t).await.map_err(storage_err)?;
            }
        }
        Ok(())
    }

    /// The 401 for a session token that is not usable (any kind), strongest
    /// reason first: revoked device > account reset > device row gone >
    /// session revoked (PROTOCOL §4).
    async fn session_state(tx: &mut Tx<B>, t: &TokenRow) -> Result<DeviceRow, ApiError> {
        let revoked = || err(ErrorCode::DeviceRevoked, "this device was revoked");
        if t.replaced_by.as_deref() == Some(REVOKED_MARK) {
            return Err(revoked());
        }
        let device = t.device.as_deref().ok_or_else(invalid_token)?;
        let row = tx.device(t.user, device).await.map_err(storage_err)?;
        if row.as_ref().is_some_and(|r| r.revoked_ms.is_some()) {
            return Err(revoked());
        }
        if t.replaced_by.as_deref() == Some(RESET_MARK) {
            return Err(err(ErrorCode::AccountReset, "the account was reset"));
        }
        // gone without a reset: a revoked row purged after its retention
        let row = row.ok_or_else(revoked)?;
        if t.replaced_by.as_deref() == Some(REAUTH_MARK) {
            return Err(err(ErrorCode::ReauthRequired, "this session was revoked"));
        }
        Ok(row)
    }

    /// Bearer token + `Sara-Client` → caller; touches the device (last seen, schemas).
    pub async fn authenticate(
        &self,
        bearer: Option<&str>,
        client: Option<&str>,
    ) -> Result<AuthContext, ApiError> {
        let token = bearer.ok_or_else(|| err(ErrorCode::InvalidToken, "missing bearer token"))?;
        let client = client
            .map(SaraClient::parse)
            .transpose()
            .map_err(|e| bad_request(sara_sync_proto::headers::CLIENT, &e.to_string()))?;
        let now = self.now();
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        let t = tx
            .token(&sha256_hex(token.as_bytes()))
            .await
            .map_err(storage_err)?
            .filter(|t| t.kind == TokenKind::Access)
            .ok_or_else(invalid_token)?;
        let device = Self::session_state(&mut tx, &t).await?;
        if t.expires_ms <= now {
            return Err(err(ErrorCode::TokenExpired, "access token expired"));
        }
        drop(tx);

        let schemas_json =
            client.as_ref().map(|c| serde_json::to_string(&c.schemas).unwrap_or_default());
        let stale = device.last_seen_ms.saturating_add(TOUCH_INTERVAL_MS) <= now;
        if stale || schemas_json.as_ref().is_some_and(|s| *s != device.schemas) {
            let mut tx = self.shared.storage.write(Some(t.user)).await.map_err(storage_err)?;
            if let Some(mut d) = tx.device(t.user, &device.id).await.map_err(storage_err)?
                && d.revoked_ms.is_none()
            {
                d.last_seen_ms = d.last_seen_ms.max(now);
                if let Some(s) = &schemas_json {
                    d.schemas = s.clone();
                }
                tx.put_device(&d).await.map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
            }
        }
        let client = client.unwrap_or_else(|| SaraClient {
            version: String::new(),
            proto: sara_sync_proto::PROTOCOL_VERSION,
            schemas: parse_schemas(&device.schemas),
        });
        Ok(AuthContext { user: t.user, device: device.id, client })
    }

    pub async fn prelogin(&self, r: PreloginRequest) -> Result<PreloginResponse, ApiError> {
        let email = check_email(&r.email)?;
        let key = self.subkey("sara-sync/prelogin-salt").await?;
        match self.user_by_email(&email).await? {
            Some(u) => {
                let kdf = serde_json::from_str(&u.kdf).map_err(|_| {
                    err(ErrorCode::Internal, "stored kdf parameters are unreadable")
                })?;
                Ok(PreloginResponse { kdf })
            }
            None => {
                // deterministic fake: HMAC(server secret, email), first 16 bytes
                let salt = b64u(&hmac_sha256(&key, email.as_bytes())[..KdfParams::SALT_BYTES]);
                Ok(PreloginResponse { kdf: KdfParams::new_default(salt) })
            }
        }
    }

    pub async fn register(&self, r: RegisterRequest) -> Result<RegisterOutcome, ApiError> {
        let config = &self.shared.config;
        let registration = self.registration().await?;
        if registration == Registration::Closed {
            return Err(err(ErrorCode::RegistrationClosed, "registration is closed"));
        }
        let email = check_email(&r.email)?;
        check_b64u32(&r.auth_key, "auth_key")?;
        check_kdf(&r.kdf, "kdf")?;
        check_envelope(&r.wrapped_root_key, "wrapped_root_key")?;
        check_recovery(&r.recovery)?;
        check_device(&r.device)?;
        let invite = match registration {
            Registration::Invite => Some(
                r.invite
                    .as_deref()
                    .map(normalize_invite)
                    .filter(|c| !c.is_empty())
                    .ok_or_else(|| err(ErrorCode::InvalidInvite, "an invite code is required"))?,
            ),
            _ => None,
        };
        let auth_hash = self.shared.hasher.hash(r.auth_key.as_bytes()).await;
        let now = self.now();
        let verified = !config.email_verification;

        let mut tx = self.shared.storage.write(None).await.map_err(storage_err)?;
        if tx.user_by_email(&email).await.map_err(storage_err)?.is_some() {
            return Err(err(ErrorCode::EmailTaken, "this email is already registered"));
        }
        if let Some(code) = invite
            && !tx.take_invite(&sha256_hex(code.as_bytes()), now).await.map_err(storage_err)?
        {
            return Err(err(ErrorCode::InvalidInvite, "unknown or used invite code"));
        }
        let new = NewUser {
            email: email.clone(),
            auth_hash,
            kdf: serde_json::to_string(&r.kdf).unwrap_or_default(),
            wrapped_root_key: r.wrapped_root_key.clone(),
            recovery_wrapped_root_key: Some(r.recovery.wrapped_root_key.clone()),
            recovery_verifier_hash: Some(verifier_hash(&r.recovery.verifier)),
            sync_id: b64u(&random_bytes::<16>()),
            verified,
            created_ms: now,
        };
        let id = match tx.insert_user(&new).await {
            Ok(id) => id,
            Err(StorageError::Conflict(_)) => {
                return Err(err(ErrorCode::EmailTaken, "this email is already registered"));
            }
            Err(e) => return Err(storage_err(e)),
        };
        if !verified {
            let token = new_token();
            tx.put_token(&TokenRow {
                hash: sha256_hex(token.as_bytes()),
                kind: TokenKind::Verify,
                user: id,
                device: None,
                expires_ms: now.saturating_add(ms(VERIFY_TTL_SECS)),
                used_ms: None,
                replaced_by: None,
                created_ms: now,
            })
            .await
            .map_err(storage_err)?;
            tx.commit().await.map_err(storage_err)?;
            let link = format!("{}/v1/account/verify?token={token}", config.public_url);
            if let Err(e) = self
                .shared
                .mailer
                .send(
                    &email,
                    "Sara Sync: confirm your email",
                    &format!("Open this link to confirm: {link}"),
                )
                .await
            {
                tracing::warn!(error = %e, "verification mail failed");
            }
            return Ok(RegisterOutcome::Accepted(RegisterAccepted { verification: "sent".into() }));
        }
        let (access, refresh) = Self::login_device(&mut tx, id, &r.device, now).await?;
        let user = tx.user_by_id(id).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(RegisterOutcome::LoggedIn(self.login_response(&user, access, refresh)?))
    }

    /// `GET /v1/account/verify?token=…` (email verification link).
    pub async fn verify_email(&self, token: &str) -> Result<(), ApiError> {
        let now = self.now();
        let t = self
            .token_row(token)
            .await?
            .filter(|t| t.kind == TokenKind::Verify && t.expires_ms > now)
            .ok_or_else(invalid_token)?;
        let mut tx = self.shared.storage.write(Some(t.user)).await.map_err(storage_err)?;
        let mut user =
            tx.user_by_id(t.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        user.verified = true;
        tx.update_user(&user).await.map_err(storage_err)?;
        tx.delete_tokens(t.user, None, &[TokenKind::Verify]).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    pub async fn login(&self, r: LoginRequest) -> Result<LoginResponse, ApiError> {
        let email = check_email(&r.email)?;
        check_b64u32(&r.auth_key, "auth_key")?;
        check_device(&r.device)?;
        let user = self.user_by_email(&email).await?;
        if !self.check_password(user.as_ref(), &r.auth_key).await {
            return Err(invalid_credentials());
        }
        let user = user.ok_or_else(invalid_credentials)?;
        if !user.verified {
            return Err(err(ErrorCode::EmailUnverified, "confirm your email first"));
        }
        let now = self.now();
        let mut tx = self.shared.storage.write(Some(user.id)).await.map_err(storage_err)?;
        let user =
            tx.user_by_id(user.id).await.map_err(storage_err)?.ok_or_else(invalid_credentials)?;
        let (access, refresh) = Self::login_device(&mut tx, user.id, &r.device, now).await?;
        tx.commit().await.map_err(storage_err)?;
        self.login_response(&user, access, refresh)
    }

    /// The pair a refresh token rotates to (deterministic, see module docs).
    async fn rotated_pair(&self, refresh: &str) -> Result<(String, String), ApiError> {
        let key = self.subkey("sara-sync/refresh-rotation").await?;
        let access = b64u(&hmac_sha256(&key, format!("access\0{refresh}").as_bytes()));
        let next = b64u(&hmac_sha256(&key, format!("refresh\0{refresh}").as_bytes()));
        Ok((access, next))
    }

    pub async fn refresh(&self, r: RefreshRequest) -> Result<RefreshResponse, ApiError> {
        let hash = sha256_hex(r.refresh_token.as_bytes());
        // before any transaction: the secret may need its own (one tx per task)
        let (access, next) = self.rotated_pair(&r.refresh_token).await?;
        let now = self.now();
        let user = self
            .token_row(&r.refresh_token)
            .await?
            .filter(|t| t.kind == TokenKind::Refresh)
            .ok_or_else(invalid_token)?
            .user;
        let mut tx = self.shared.storage.write(Some(user)).await.map_err(storage_err)?;
        let mut t = tx
            .token(&hash)
            .await
            .map_err(storage_err)?
            .filter(|t| t.kind == TokenKind::Refresh)
            .ok_or_else(invalid_token)?;
        let device = Self::session_state(&mut tx, &t).await?;
        if t.expires_ms <= now {
            return Err(err(ErrorCode::InvalidToken, "refresh token expired"));
        }
        match (t.replaced_by.clone(), t.used_ms) {
            (None, _) => {
                Self::put_pair(&mut tx, user, &device.id, &access, &next, now).await?;
                t.used_ms = Some(now);
                t.replaced_by = Some(sha256_hex(next.as_bytes()));
                tx.put_token(&t).await.map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(RefreshResponse {
                    access_token: access,
                    access_expires_in: ACCESS_TTL_SECS,
                    refresh_token: next,
                    refresh_expires_in: REFRESH_TTL_SECS,
                })
            }
            (Some(replaced), Some(used))
                if now - used <= REFRESH_GRACE_MS
                    && ct_eq(&replaced, &sha256_hex(next.as_bytes())) =>
            {
                // concurrent repeat within the grace window: the same pair
                let left = |ttl: u64| (used.saturating_add(ms(ttl)) - now).max(0) as u64 / 1000;
                Ok(RefreshResponse {
                    access_token: access,
                    access_expires_in: left(ACCESS_TTL_SECS),
                    refresh_token: next,
                    refresh_expires_in: left(REFRESH_TTL_SECS),
                })
            }
            _ => {
                // reuse of a rotated token: assume theft, revoke this device's sessions
                let dev = device.id.clone();
                Self::revoke_sessions(
                    &mut tx,
                    user,
                    REAUTH_MARK,
                    |x| x.device.as_deref() == Some(&dev),
                    now,
                )
                .await?;
                tx.commit().await.map_err(storage_err)?;
                tracing::warn!(user, "refresh token reuse: device sessions revoked");
                Err(err(ErrorCode::ReauthRequired, "refresh token reuse"))
            }
        }
    }

    pub async fn logout(&self, a: &AuthContext) -> Result<(), ApiError> {
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        tx.delete_tokens(a.user, Some(&a.device), &[TokenKind::Access, TokenKind::Refresh])
            .await
            .map_err(storage_err)?;
        tx.delete_device(a.user, &a.device).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    pub async fn change_password(
        &self,
        a: &AuthContext,
        r: PasswordChangeRequest,
    ) -> Result<(), ApiError> {
        check_b64u32(&r.auth_key, "auth_key")?;
        check_credentials(&r.new, "new.")?;
        let user = self.user_by_id(a.user).await?;
        if !self.check_password(Some(&user), &r.auth_key).await {
            return Err(invalid_credentials());
        }
        let auth_hash = self.shared.hasher.hash(r.new.auth_key.as_bytes()).await;
        let now = self.now();
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        let mut user =
            tx.user_by_id(a.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        user.auth_hash = auth_hash;
        user.kdf = serde_json::to_string(&r.new.kdf).unwrap_or_default();
        user.wrapped_root_key = r.new.wrapped_root_key;
        tx.update_user(&user).await.map_err(storage_err)?;
        if r.logout_others {
            let me = a.device.clone();
            Self::revoke_sessions(
                &mut tx,
                a.user,
                REAUTH_MARK,
                |t| t.device.as_deref() != Some(&me),
                now,
            )
            .await?;
        }
        tx.commit().await.map_err(storage_err)
    }

    pub async fn regenerate_recovery(
        &self,
        a: &AuthContext,
        r: RecoveryRegenRequest,
    ) -> Result<(), ApiError> {
        check_b64u32(&r.auth_key, "auth_key")?;
        check_recovery(&r.recovery)?;
        let user = self.user_by_id(a.user).await?;
        if !self.check_password(Some(&user), &r.auth_key).await {
            return Err(invalid_credentials());
        }
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        let mut user =
            tx.user_by_id(a.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        user.recovery_wrapped_root_key = Some(r.recovery.wrapped_root_key);
        user.recovery_verifier_hash = Some(verifier_hash(&r.recovery.verifier));
        tx.update_user(&user).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    pub async fn recover_begin(
        &self,
        r: RecoverBeginRequest,
    ) -> Result<RecoverBeginResponse, ApiError> {
        let email = check_email(&r.email)?;
        check_b64u32(&r.verifier, "verifier")?;
        let given = verifier_hash(&r.verifier);
        let user = self.user_by_email(&email).await?.ok_or_else(invalid_credentials)?;
        let (Some(stored), Some(wrapped)) =
            (&user.recovery_verifier_hash, &user.recovery_wrapped_root_key)
        else {
            return Err(invalid_credentials());
        };
        if !ct_eq(stored, &given) {
            return Err(invalid_credentials());
        }
        let now = self.now();
        let token = new_token();
        let mut tx = self.shared.storage.write(Some(user.id)).await.map_err(storage_err)?;
        tx.put_token(&TokenRow {
            hash: sha256_hex(token.as_bytes()),
            kind: TokenKind::Recovery,
            user: user.id,
            device: None,
            expires_ms: now.saturating_add(ms(RECOVERY_TTL_SECS)),
            used_ms: None,
            replaced_by: None,
            created_ms: now,
        })
        .await
        .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(RecoverBeginResponse { recovery_token: token, wrapped_root_key: wrapped.clone() })
    }

    pub async fn recover_finish(&self, r: RecoverFinishRequest) -> Result<LoginResponse, ApiError> {
        check_credentials(&r.new, "new.")?;
        check_recovery(&r.recovery)?;
        check_device(&r.device)?;
        let now = self.now();
        let t = self
            .token_row(&r.recovery_token)
            .await?
            .filter(|t| t.kind == TokenKind::Recovery && t.expires_ms > now)
            .ok_or_else(invalid_token)?;
        let auth_hash = self.shared.hasher.hash(r.new.auth_key.as_bytes()).await;
        let mut tx = self.shared.storage.write(Some(t.user)).await.map_err(storage_err)?;
        if tx.token(&t.hash).await.map_err(storage_err)?.is_none() {
            return Err(invalid_token()); // used concurrently
        }
        let mut user =
            tx.user_by_id(t.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        user.auth_hash = auth_hash;
        user.kdf = serde_json::to_string(&r.new.kdf).unwrap_or_default();
        user.wrapped_root_key = r.new.wrapped_root_key.clone();
        user.recovery_wrapped_root_key = Some(r.recovery.wrapped_root_key.clone());
        user.recovery_verifier_hash = Some(verifier_hash(&r.recovery.verifier));
        tx.update_user(&user).await.map_err(storage_err)?;
        tx.delete_tokens(user.id, None, &[TokenKind::Recovery]).await.map_err(storage_err)?;
        let me = r.device.id.clone();
        Self::revoke_sessions(
            &mut tx,
            user.id,
            REAUTH_MARK,
            |x| x.device.as_deref() != Some(&me),
            now,
        )
        .await?;
        let (access, refresh) = Self::login_device(&mut tx, user.id, &r.device, now).await?;
        tx.commit().await.map_err(storage_err)?;
        self.login_response(&user, access, refresh)
    }

    async fn issue_reset_token(&self, user: UserId) -> Result<String, ApiError> {
        let now = self.now();
        let token = new_token();
        let mut tx = self.shared.storage.write(Some(user)).await.map_err(storage_err)?;
        tx.put_token(&TokenRow {
            hash: sha256_hex(token.as_bytes()),
            kind: TokenKind::Reset,
            user,
            device: None,
            expires_ms: now.saturating_add(ms(RESET_TTL_SECS)),
            used_ms: None,
            replaced_by: None,
            created_ms: now,
        })
        .await
        .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(token)
    }

    /// Always `Ok` (202) — an unknown email is not revealed.
    pub async fn reset_begin(&self, r: ResetBeginRequest) -> Result<(), ApiError> {
        let Ok(email) = check_email(&r.email) else {
            return Ok(());
        };
        if let Some(user) = self.user_by_email(&email).await? {
            let token = self.issue_reset_token(user.id).await?;
            let body = format!(
                "Your Sara Sync reset code (valid 24 hours; resetting deletes the synced data): {token}"
            );
            if let Err(e) = self.shared.mailer.send(&email, "Sara Sync: account reset", &body).await
            {
                tracing::warn!(error = %e, "reset mail failed");
            }
        }
        Ok(())
    }

    pub async fn reset_finish(&self, r: ResetFinishRequest) -> Result<LoginResponse, ApiError> {
        check_b64u32(&r.auth_key, "auth_key")?;
        check_kdf(&r.kdf, "kdf")?;
        check_envelope(&r.wrapped_root_key, "wrapped_root_key")?;
        check_recovery(&r.recovery)?;
        check_device(&r.device)?;
        let now = self.now();
        let t = self
            .token_row(&r.reset_token)
            .await?
            .filter(|t| t.kind == TokenKind::Reset && t.expires_ms > now)
            .ok_or_else(invalid_token)?;
        let auth_hash = self.shared.hasher.hash(r.auth_key.as_bytes()).await;
        let mut tx = self.shared.storage.write(Some(t.user)).await.map_err(storage_err)?;
        if tx.token(&t.hash).await.map_err(storage_err)?.is_none() {
            return Err(invalid_token());
        }
        let mut user =
            tx.user_by_id(t.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        let old_sessions = tx.list_tokens(user.id).await.map_err(storage_err)?;
        // revocations survive the reset: the ids stay refused and their old
        // sessions keep answering device_revoked (strongest reason wins)
        let revoked: Vec<DeviceRow> = tx
            .list_devices(user.id)
            .await
            .map_err(storage_err)?
            .into_iter()
            .filter(|d| d.revoked_ms.is_some())
            .collect();
        tx.wipe_user_data(user.id).await.map_err(storage_err)?;
        for d in &revoked {
            tx.put_device(d).await.map_err(storage_err)?;
        }
        for mut s in old_sessions {
            if !matches!(s.kind, TokenKind::Access | TokenKind::Refresh) {
                continue;
            }
            let was_revoked = revoked.iter().any(|d| s.device.as_deref() == Some(d.id.as_str()));
            let mark = if was_revoked { REVOKED_MARK } else { RESET_MARK };
            mark_session(&mut s, mark, now);
            // wipe_user_data removed every token row: store all old sessions again
            tx.put_token(&s).await.map_err(storage_err)?;
        }
        user.auth_hash = auth_hash;
        user.kdf = serde_json::to_string(&r.kdf).unwrap_or_default();
        user.wrapped_root_key = r.wrapped_root_key.clone();
        user.recovery_wrapped_root_key = Some(r.recovery.wrapped_root_key.clone());
        user.recovery_verifier_hash = Some(verifier_hash(&r.recovery.verifier));
        user.sync_id = b64u(&random_bytes::<16>());
        user.verified = true;
        tx.update_user(&user).await.map_err(storage_err)?;
        let (access, refresh) = Self::login_device(&mut tx, user.id, &r.device, now).await?;
        tx.commit().await.map_err(storage_err)?;
        self.login_response(&user, access, refresh)
    }

    pub async fn delete_account(
        &self,
        a: &AuthContext,
        r: DeleteAccountRequest,
    ) -> Result<(), ApiError> {
        check_b64u32(&r.auth_key, "auth_key")?;
        let user = self.user_by_id(a.user).await?;
        if !self.check_password(Some(&user), &r.auth_key).await {
            return Err(invalid_credentials());
        }
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        tx.delete_user(a.user).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    pub async fn devices(&self, a: &AuthContext) -> Result<DeviceList, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        let rows = tx.list_devices(a.user).await.map_err(storage_err)?;
        let devices = rows
            .into_iter()
            .filter(|d| d.revoked_ms.is_none())
            .map(|d| DeviceInfo {
                current: d.id == a.device,
                platform: parse_platform(&d.platform),
                schemas: parse_schemas(&d.schemas),
                id: d.id,
                name_enc: d.name_enc,
                created_ms: d.created_ms,
                last_seen_ms: d.last_seen_ms,
            })
            .collect();
        Ok(DeviceList { devices })
    }

    pub async fn set_device_name(&self, a: &AuthContext, r: SetDeviceName) -> Result<(), ApiError> {
        check_envelope(&r.name_enc, "name_enc")?;
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        let mut d = tx
            .device(a.user, &a.device)
            .await
            .map_err(storage_err)?
            .ok_or_else(|| err(ErrorCode::DeviceRevoked, "this device was revoked"))?;
        d.name_enc = Some(r.name_enc);
        tx.put_device(&d).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    pub async fn revoke_device(&self, a: &AuthContext, id: &str) -> Result<(), ApiError> {
        if id == a.device {
            return Err(bad_request("id", "use POST /v1/session/logout for this device"));
        }
        let mut tx = self.shared.storage.write(Some(a.user)).await.map_err(storage_err)?;
        let mut d = tx
            .device(a.user, id)
            .await
            .map_err(storage_err)?
            .filter(|d| d.revoked_ms.is_none())
            .ok_or_else(|| err(ErrorCode::NotFound, "unknown device"))?;
        let now = self.now();
        d.revoked_ms = Some(now);
        tx.put_device(&d).await.map_err(storage_err)?;
        // the marks outlive the device row (purged after its retention)
        Self::revoke_sessions(
            &mut tx,
            a.user,
            REVOKED_MARK,
            |t| t.device.as_deref() == Some(id),
            now,
        )
        .await?;
        tx.commit().await.map_err(storage_err)
    }

    /// Who may sign up now: the admin screen's choice when one was made,
    /// else the settings' (`SARA_SYNC_REGISTRATION`). Read on every use, so
    /// a change from `sara-sync-admin` applies without a restart.
    pub async fn registration(&self) -> Result<Registration, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        let chosen = tx.meta_get(REGISTRATION_KEY).await.map_err(storage_err)?;
        Ok(chosen
            .as_deref()
            .and_then(parse_registration)
            .unwrap_or(self.shared.config.registration))
    }

    /// Admin: who may sign up (`open` turns invite codes off).
    pub async fn set_registration(&self, registration: Registration) -> Result<(), ApiError> {
        let mut tx = self.shared.storage.write(None).await.map_err(storage_err)?;
        tx.meta_put(REGISTRATION_KEY, registration_name(registration))
            .await
            .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)
    }

    /// Admin: a new invite code (returned once; only its hash is stored).
    pub async fn create_invite(
        &self,
        uses: u32,
        ttl_secs: Option<u64>,
    ) -> Result<String, ApiError> {
        let now = self.now();
        let code = new_invite_code();
        let mut tx = self.shared.storage.write(None).await.map_err(storage_err)?;
        tx.put_invite(&InviteRow {
            code_hash: sha256_hex(normalize_invite(&code).as_bytes()),
            uses_left: uses.max(1),
            expires_ms: ttl_secs.map(|t| now.saturating_add(ms(t))),
            created_ms: now,
        })
        .await
        .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(code)
    }

    /// Admin (self-hosting): a reset token for `email` (PROTOCOL §5.8).
    pub async fn admin_reset_token(&self, email: &str) -> Result<String, ApiError> {
        let email = check_email(email)?;
        let user = self
            .user_by_email(&email)
            .await?
            .ok_or_else(|| err(ErrorCode::NotFound, "no account with this email"))?;
        self.issue_reset_token(user.id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_codes_normalise() {
        let c = new_invite_code();
        assert_eq!(c.len(), 14, "{c}");
        assert_eq!(normalize_invite(&c.to_lowercase()), normalize_invite(&c));
        assert_eq!(normalize_invite(" abcd-efgh "), "ABCDEFGH");
    }

    #[test]
    fn user_ids_are_b64u() {
        assert_eq!(user_id_string(1), "AAAAAAAAAAE");
    }

    /// K1: every pair (existing value, new mark) ends at the stronger one.
    #[test]
    fn session_marks_only_get_stronger() {
        let before = [None, Some("ab12"), Some(REAUTH_MARK), Some(RESET_MARK), Some(REVOKED_MARK)];
        for first in before {
            for mark in [REAUTH_MARK, RESET_MARK, REVOKED_MARK] {
                let mut t = TokenRow {
                    hash: "h".into(),
                    kind: TokenKind::Refresh,
                    user: 1,
                    device: Some("d".into()),
                    expires_ms: 100,
                    used_ms: None,
                    replaced_by: first.map(str::to_string),
                    created_ms: 0,
                };
                let changed = mark_session(&mut t, mark, 7);
                let stronger = mark_rank(Some(mark)) > mark_rank(first);
                assert_eq!(changed, stronger, "{first:?} + {mark}");
                let want = if stronger { Some(mark) } else { first };
                assert_eq!(t.replaced_by.as_deref(), want, "{first:?} + {mark}");
                assert_eq!(t.used_ms, stronger.then_some(7), "{first:?} + {mark}");
            }
        }
    }
}
