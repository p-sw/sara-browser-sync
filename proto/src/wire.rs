// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Request and response bodies (PROTOCOL §2, §5, §6, §9).

/// `GET /.well-known/sara-sync` (PROTOCOL §2).
pub mod discovery {
    use serde::{Deserialize, Serialize};

    pub const SERVICE: &str = "sara-sync";

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct WellKnown {
        pub service: String,
        pub protocol: ProtocolRange,
        pub server: String,
        pub registration: Registration,
        #[serde(default)]
        pub email_verification: bool,
        pub public_url: String,
        #[serde(default)]
        pub status_url: Option<String>,
        pub limits: Limits,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ProtocolRange {
        pub min: u32,
        pub max: u32,
    }

    impl ProtocolRange {
        pub fn contains(self, version: u32) -> bool {
            self.min <= version && version <= self.max
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Registration {
        Open,
        Invite,
        Closed,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Limits {
        pub max_request_records: u32,
        pub max_request_bytes: u64,
        pub max_record_payload_bytes: u64,
        pub max_batch_records: u32,
        pub max_page_records: u32,
        pub max_response_bytes: u64,
        pub quota_bytes: u64,
        pub tombstone_retention_days: u32,
        pub batch_ttl_secs: u64,
        pub upload_id_retention_days: u32,
    }

    impl Default for Limits {
        /// PROTOCOL §2 / §10 defaults.
        fn default() -> Limits {
            Limits {
                max_request_records: 100,
                max_request_bytes: 2 * 1024 * 1024,
                max_record_payload_bytes: 256 * 1024,
                max_batch_records: 10_000,
                max_page_records: 500,
                max_response_bytes: 1024 * 1024,
                quota_bytes: 1024 * 1024 * 1024,
                tombstone_retention_days: 180,
                batch_ttl_secs: 2 * 60 * 60,
                upload_id_retention_days: 30,
            }
        }
    }
}

/// Accounts and sessions (PROTOCOL §5). Binary values are b64u strings.
pub mod account {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum KdfAlg {
        Scrypt,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct KdfParams {
        pub alg: KdfAlg,
        pub n: u64,
        pub r: u32,
        pub p: u32,
        /// b64u, 16 random bytes chosen by the client at registration.
        pub salt: String,
    }

    impl KdfParams {
        /// Client-side downgrade floor (PROTOCOL §5.1, M10.md Y14).
        pub const MIN_N: u64 = 32_768;
        pub const MIN_R: u32 = 8;
        /// Default for new accounts (128 MiB; measured in M10 track B).
        pub const DEFAULT_N: u64 = 131_072;
        /// Ceilings so a hostile server cannot make a client allocate
        /// unbounded memory (PROTOCOL §5.1).
        pub const MAX_N: u64 = 1 << 20;
        pub const MAX_R: u32 = 32;
        pub const MAX_P: u32 = 16;
        /// scrypt needs `128 · n · r` bytes.
        pub const MAX_MEMORY_BYTES: u64 = 1 << 30;
        pub const SALT_BYTES: usize = 16;

        /// The defaults for a new account with the given b64u salt.
        pub fn new_default(salt: String) -> KdfParams {
            KdfParams { alg: KdfAlg::Scrypt, n: Self::DEFAULT_N, r: 8, p: 1, salt }
        }

        /// `128 · n · r`, the memory scrypt needs.
        pub fn memory_bytes(&self) -> u64 {
            self.n.saturating_mul(128).saturating_mul(u64::from(self.r))
        }

        pub fn is_acceptable(&self) -> bool {
            self.alg == KdfAlg::Scrypt
                && self.n >= Self::MIN_N
                && self.n <= Self::MAX_N
                && self.n.is_power_of_two()
                && self.r >= Self::MIN_R
                && self.r <= Self::MAX_R
                && self.p >= 1
                && self.p <= Self::MAX_P
                && self.memory_bytes() <= Self::MAX_MEMORY_BYTES
                && crate::ids::is_b64u(&self.salt, Self::SALT_BYTES)
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PreloginRequest {
        pub email: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PreloginResponse {
        pub kdf: KdfParams,
    }

    /// What a password defines: the auth value and the wrapped root key.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Credentials {
        pub auth_key: String,
        pub kdf: KdfParams,
        pub wrapped_root_key: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecoveryBundle {
        pub wrapped_root_key: String,
        pub verifier: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Platform {
        Windows,
        Linux,
        Mac,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DeviceHello {
        /// Client-generated UUID, kept in `Account.bin`.
        pub id: String,
        pub platform: Platform,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RegisterRequest {
        pub email: String,
        pub auth_key: String,
        pub kdf: KdfParams,
        pub wrapped_root_key: String,
        pub recovery: RecoveryBundle,
        #[serde(default)]
        pub invite: Option<String>,
        pub device: DeviceHello,
    }

    /// 202 when the server requires email verification.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RegisterAccepted {
        pub verification: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct LoginRequest {
        pub email: String,
        pub auth_key: String,
        pub device: DeviceHello,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct LoginResponse {
        pub user_id: String,
        pub sync_id: String,
        pub access_token: String,
        pub access_expires_in: u64,
        pub refresh_token: String,
        pub refresh_expires_in: u64,
        pub wrapped_root_key: String,
        pub kdf: KdfParams,
        pub recovery_set: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RefreshRequest {
        pub refresh_token: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RefreshResponse {
        pub access_token: String,
        pub access_expires_in: u64,
        pub refresh_token: String,
        pub refresh_expires_in: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PasswordChangeRequest {
        pub auth_key: String,
        pub new: Credentials,
        #[serde(default)]
        pub logout_others: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecoveryRegenRequest {
        pub auth_key: String,
        pub recovery: RecoveryBundle,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecoverBeginRequest {
        pub email: String,
        pub verifier: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecoverBeginResponse {
        pub recovery_token: String,
        pub wrapped_root_key: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecoverFinishRequest {
        pub recovery_token: String,
        pub new: Credentials,
        pub recovery: RecoveryBundle,
        pub device: DeviceHello,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ResetBeginRequest {
        pub email: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ResetFinishRequest {
        pub reset_token: String,
        pub auth_key: String,
        pub kdf: KdfParams,
        pub wrapped_root_key: String,
        pub recovery: RecoveryBundle,
        pub device: DeviceHello,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DeleteAccountRequest {
        pub auth_key: String,
    }

    /// Lower-cases and trims an email the way server and client both do.
    pub fn normalize_email(email: &str) -> String {
        email.trim().to_lowercase()
    }
}

/// Devices (PROTOCOL §6).
pub mod devices {
    use super::account::Platform;
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DeviceInfo {
        pub id: String,
        pub platform: Platform,
        #[serde(default)]
        pub name_enc: Option<String>,
        pub created_ms: i64,
        pub last_seen_ms: i64,
        #[serde(default)]
        pub schemas: BTreeMap<String, u32>,
        #[serde(default)]
        pub current: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct DeviceList {
        pub devices: Vec<DeviceInfo>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SetDeviceName {
        pub name_enc: String,
    }
}

/// Storage API (PROTOCOL §8.2, §9).
pub mod storage {
    use super::discovery::Limits;
    use crate::error::{details, ApiError, ErrorCode};
    use crate::Seq;
    use serde::{Deserialize, Serialize};
    use std::collections::{BTreeMap, BTreeSet};

    fn is_false(b: &bool) -> bool {
        !*b
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct CollectionInfo {
        pub last_seq: Seq,
        #[serde(default = "one")]
        pub schema: u32,
        #[serde(default)]
        pub purged_through_seq: Seq,
        #[serde(default)]
        pub count: u64,
        #[serde(default)]
        pub bytes: u64,
    }

    fn one() -> u32 {
        1
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct QuotaInfo {
        pub used_bytes: u64,
        pub quota_bytes: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct InfoCollections {
        pub sync_id: String,
        pub seq: Seq,
        pub collections: BTreeMap<String, CollectionInfo>,
        #[serde(default)]
        pub quota: QuotaInfo,
    }

    /// A record as the server returns it.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct WireRecord {
        pub id: String,
        pub seq: Seq,
        #[serde(default)]
        pub deleted: bool,
        #[serde(default)]
        pub ttl_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub payload: Option<String>,
    }

    /// A record as the client uploads it (the server ignores any `seq`).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct OutRecord {
        pub id: String,
        #[serde(default, skip_serializing_if = "is_false")]
        pub deleted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ttl_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub payload: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct GetQuery {
        pub since: Seq,
        #[serde(default)]
        pub limit: Option<u32>,
        #[serde(default)]
        pub page: Option<String>,
    }

    impl GetQuery {
        /// `since=<n>[&limit=<n>][&page=<token>]` (page tokens are URL-safe
        /// by contract, PROTOCOL §9.2, so nothing needs escaping).
        pub fn to_query(&self) -> String {
            let mut q = format!("since={}", self.since);
            if let Some(limit) = self.limit {
                q.push_str(&format!("&limit={limit}"));
            }
            if let Some(page) = &self.page {
                q.push_str("&page=");
                q.push_str(page);
            }
            q
        }

        /// The page size the server uses: 0, absent or above the limit → the limit.
        pub fn effective_limit(&self, limits: &Limits) -> u32 {
            match self.limit {
                Some(n) if n > 0 && n <= limits.max_page_records => n,
                _ => limits.max_page_records,
            }
        }
    }

    /// Characters a server-made page token may use (PROTOCOL §9.2).
    pub fn is_page_token(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 256
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct GetPage {
        pub records: Vec<WireRecord>,
        pub last_seq: Seq,
        /// Every record with `since < seq <= complete_through` has been
        /// returned; the client's cursor only ever moves to this value.
        pub complete_through: Seq,
        pub more: bool,
        #[serde(default)]
        pub next: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PostBody {
        pub records: Vec<OutRecord>,
    }

    /// 413 `request_too_large` when a raw request body exceeds the limit
    /// (checked before parsing, PROTOCOL §9.3).
    pub fn check_body_len(len: usize, limits: &Limits) -> Result<(), ApiError> {
        if len as u64 > limits.max_request_bytes {
            return Err(ApiError::new(ErrorCode::RequestTooLarge, "request body too large")
                .with(details::LIMIT, limits.max_request_bytes));
        }
        Ok(())
    }

    impl PostBody {
        /// The shape rules of PROTOCOL §9.3/§10 in their documented order;
        /// the first violation wins. `allow_empty` is for batch start and
        /// commit requests (0–100 records).
        pub fn validate(&self, limits: &Limits, allow_empty: bool) -> Result<(), ApiError> {
            if self.records.is_empty() && !allow_empty {
                return Err(ApiError::new(ErrorCode::BadRequest, "no records")
                    .with(details::FIELD, "records"));
            }
            if self.records.len() as u64 > u64::from(limits.max_request_records) {
                return Err(ApiError::new(ErrorCode::TooManyRecords, "too many records")
                    .with(details::LIMIT, limits.max_request_records));
            }
            let mut seen = BTreeSet::new();
            for (i, r) in self.records.iter().enumerate() {
                if !crate::ids::is_record_id(&r.id) {
                    return Err(ApiError::new(ErrorCode::InvalidId, "invalid record id")
                        .with(details::FIELD, format!("records[{i}].id")));
                }
                if !seen.insert(r.id.as_str()) {
                    return Err(ApiError::new(ErrorCode::BadRequest, "duplicate record id")
                        .with(details::FIELD, format!("records[{i}].id")));
                }
                match (r.deleted, &r.payload) {
                    (true, Some(_)) => {
                        return Err(ApiError::new(
                            ErrorCode::BadRequest,
                            "a tombstone has no payload",
                        )
                        .with(details::FIELD, format!("records[{i}].payload")));
                    }
                    (false, None) => {
                        return Err(ApiError::new(
                            ErrorCode::BadRequest,
                            "a live record needs a payload",
                        )
                        .with(details::FIELD, format!("records[{i}].payload")));
                    }
                    _ => {}
                }
                if let Some(p) = &r.payload
                    && p.len() as u64 > limits.max_record_payload_bytes
                {
                    return Err(ApiError::new(ErrorCode::RecordTooLarge, "payload too large")
                        .with(details::FIELD, format!("records[{i}].payload"))
                        .with(details::LIMIT, limits.max_record_payload_bytes));
                }
            }
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct PostResult {
        pub seq: Seq,
        #[serde(default)]
        pub replayed: bool,
    }

    /// The `batch` / `commit` query parameters (PROTOCOL §9.4).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum BatchParam {
        None,
        Start,
        Append(String),
        Commit(String),
    }

    impl BatchParam {
        pub fn from_query(batch: Option<&str>, commit: bool) -> Result<BatchParam, &'static str> {
            match (batch, commit) {
                (None, false) => Ok(BatchParam::None),
                (None, true) => Err("commit=true needs batch=<id>"),
                (Some("start"), false) => Ok(BatchParam::Start),
                (Some("start"), true) => Err("cannot commit a batch that is not started"),
                (Some(id), false) => Ok(BatchParam::Append(id.to_string())),
                (Some(id), true) => Ok(BatchParam::Commit(id.to_string())),
            }
        }

        /// The query parameters of this batch step (`None` for a plain POST).
        pub fn to_query(&self) -> Option<String> {
            match self {
                BatchParam::None => None,
                BatchParam::Start => Some("batch=start".to_string()),
                BatchParam::Append(id) => Some(format!("batch={id}")),
                BatchParam::Commit(id) => Some(format!("batch={id}&commit=true")),
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct BatchStarted {
        pub batch: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct BatchAppended {
        pub batch: String,
        pub count: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SchemaUpgrade {
        pub schema: u32,
        #[serde(default)]
        pub force: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SchemaUpgraded {
        pub seq: Seq,
    }
}
