// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Storage (M10 WP2; M10-A §4.4). Dumb, transactional row stores; the
//! protocol rules live in `service`/`auth`. Every method of a transaction
//! sees the transaction's own writes; `commit` makes them durable atomically;
//! dropping a transaction rolls it back. `Storage::write(Some(user))`
//! serialises writers (SQLite `BEGIN IMMEDIATE`).
//!
//! Common contract (checked by `tests/storage.rs` on every backend):
//! - **Errors poison the transaction.** After any `Err` (e.g. a `Conflict`
//!   from a duplicate email) drop the transaction and start a new one.
//! - **Read transactions are read-only** and see one consistent snapshot;
//!   their write methods fail with `Backend("read-only transaction")`.
//! - **Serialisation:** Mem and SQLite serialise *all* writers (one writer at
//!   a time). `write(Some(user))` for a user
//!   that does not exist still opens a transaction (nothing to lock).
//! - **Foreign keys:** rows owned by a user need the user row (else
//!   `Conflict`); batch records need their batch. `delete_user` cascades to
//!   everything of the user; `delete_batch`/`purge_batches` to the batch's
//!   records; `delete_device`/`purge_devices` also drop that device's
//!   cursors (tokens are the service's job via `delete_tokens`).
//! - **Upserts:** every `put_*` inserts or replaces by primary key;
//!   `update_user` of a missing user is `NotFound`; deleting a missing row
//!   is not an error.
//! - **Ordering:** lists are ordered by primary key (users by id, devices by
//!   id, collections by name, batch records by id, cursors by device);
//!   `records_since`/`tombstones_before` by `(seq, id)`; `expired_records`
//!   by `(expires_ms, user, collection, id)`.
//! - Time bounds: a record is expired when `expires_ms <= now_ms`; a token
//!   when `expires_ms <= now_ms`; an invite when `expires_ms <= now_ms`;
//!   `purge_*(before)` and `tombstones_before` use strict `<`.
//! - Lengths (`user_bytes`) count bytes of the b64u payload strings.

use sara_sync_proto::Seq;
use std::future::Future;

pub mod mem;
pub(crate) mod sql;
pub mod sqlite;

pub use sql::SCHEMA_VERSION_KEY;

pub type UserId = i64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub id: UserId,
    /// Normalised (trimmed, lower-case).
    pub email: String,
    /// PHC string of `Argon2id(auth_key)`.
    pub auth_hash: String,
    /// `KdfParams` JSON.
    pub kdf: String,
    pub wrapped_root_key: String,
    pub recovery_wrapped_root_key: Option<String>,
    /// SHA-256 (hex) of the recovery verifier.
    pub recovery_verifier_hash: Option<String>,
    pub sync_id: String,
    /// The user's `seq` counter (last value handed out).
    pub seq: Seq,
    pub verified: bool,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    pub email: String,
    pub auth_hash: String,
    pub kdf: String,
    pub wrapped_root_key: String,
    pub recovery_wrapped_root_key: Option<String>,
    pub recovery_verifier_hash: Option<String>,
    pub sync_id: String,
    pub verified: bool,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub user: UserId,
    pub id: String,
    pub platform: String,
    pub name_enc: Option<String>,
    /// `{"spaces": 1, …}` JSON from the last `Sara-Client` header.
    pub schemas: String,
    pub created_ms: i64,
    pub last_seen_ms: i64,
    pub revoked_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Access,
    Refresh,
    Recovery,
    Reset,
    Verify,
}

impl TokenKind {
    pub const ALL: [TokenKind; 5] = [
        TokenKind::Access,
        TokenKind::Refresh,
        TokenKind::Recovery,
        TokenKind::Reset,
        TokenKind::Verify,
    ];

    /// The stored name (`tokens.kind`).
    pub fn as_str(self) -> &'static str {
        match self {
            TokenKind::Access => "access",
            TokenKind::Refresh => "refresh",
            TokenKind::Recovery => "recovery",
            TokenKind::Reset => "reset",
            TokenKind::Verify => "verify",
        }
    }

    pub fn parse(s: &str) -> Option<TokenKind> {
        TokenKind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRow {
    /// SHA-256 (hex) of the token; tokens themselves are never stored.
    pub hash: String,
    pub kind: TokenKind,
    pub user: UserId,
    pub device: Option<String>,
    pub expires_ms: i64,
    pub used_ms: Option<i64>,
    /// Hash of the refresh token that replaced this one (rotation, 60 s grace).
    pub replaced_by: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionRow {
    pub user: UserId,
    pub name: String,
    pub last_seq: Seq,
    pub schema: u32,
    pub purged_through_seq: Seq,
    pub count: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRow {
    pub user: UserId,
    pub collection: String,
    pub id: String,
    pub seq: Seq,
    pub deleted: bool,
    /// The b64u envelope; `None` for tombstones.
    pub payload: Option<String>,
    pub ttl_secs: Option<u64>,
    pub expires_ms: Option<i64>,
    pub deleted_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRow {
    pub user: UserId,
    pub upload_id: String,
    pub collection: String,
    /// SHA-256 (hex) of collection ‖ precondition ‖ body bytes.
    pub request_hash: String,
    pub result_seq: Seq,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRow {
    pub user: UserId,
    pub id: String,
    pub collection: String,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteRow {
    pub code_hash: String,
    pub uses_left: u32,
    pub expires_ms: Option<i64>,
    pub created_ms: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database busy")]
    Busy,
    #[error("storage backend: {0}")]
    Backend(String),
    #[error("not implemented yet: {0} (M10 WP2)")]
    Unimplemented(&'static str),
}

pub type StorageResult<T> = Result<T, StorageError>;

pub trait Storage: Clone + Send + Sync + 'static {
    type Tx: StorageTx;

    /// Applies the embedded migrations (idempotent).
    fn migrate(&self) -> impl Future<Output = StorageResult<()>> + Send;
    fn ping(&self) -> impl Future<Output = StorageResult<()>> + Send;
    /// A read-only transaction (consistent snapshot).
    fn read(&self) -> impl Future<Output = StorageResult<Self::Tx>> + Send;
    /// A write transaction; `Some(user)` serialises writers of that user.
    fn write(&self, user: Option<UserId>) -> impl Future<Output = StorageResult<Self::Tx>> + Send;
}

pub trait StorageTx: Send + Sized + 'static {
    // --- users -----------------------------------------------------------
    fn user_by_email(
        &mut self,
        email: &str,
    ) -> impl Future<Output = StorageResult<Option<UserRow>>> + Send;
    fn user_by_id(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Option<UserRow>>> + Send;
    fn insert_user(&mut self, new: &NewUser) -> impl Future<Output = StorageResult<UserId>> + Send;
    fn update_user(&mut self, row: &UserRow) -> impl Future<Output = StorageResult<()>> + Send;
    /// Deletes the user and everything that cascades from it.
    fn delete_user(&mut self, user: UserId) -> impl Future<Output = StorageResult<()>> + Send;
    /// Account reset: deletes records, collections, uploads, batches, cursors,
    /// devices and tokens, keeps the user row.
    fn wipe_user_data(&mut self, user: UserId) -> impl Future<Output = StorageResult<()>> + Send;
    fn list_users(&mut self) -> impl Future<Output = StorageResult<Vec<UserRow>>> + Send;

    // --- devices ---------------------------------------------------------
    fn device(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<DeviceRow>>> + Send;
    fn put_device(&mut self, row: &DeviceRow) -> impl Future<Output = StorageResult<()>> + Send;
    fn list_devices(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<DeviceRow>>> + Send;
    fn delete_device(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send;

    // --- tokens ----------------------------------------------------------
    fn put_token(&mut self, row: &TokenRow) -> impl Future<Output = StorageResult<()>> + Send;
    fn token(&mut self, hash: &str)
        -> impl Future<Output = StorageResult<Option<TokenRow>>> + Send;
    /// Every token row of the user, ordered by hash (M10 WP3, additive: the
    /// service marks a device's sessions revoked — `reauth_required`,
    /// `account_reset` — instead of deleting them, so the next request with
    /// an old token gets the specific 401).
    fn list_tokens(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<TokenRow>>> + Send;
    /// Deletes the user's tokens of `kinds` (of one device when given); returns the count.
    fn delete_tokens(
        &mut self,
        user: UserId,
        device: Option<&str>,
        kinds: &[TokenKind],
    ) -> impl Future<Output = StorageResult<u64>> + Send;

    // --- collections -----------------------------------------------------
    fn collection(
        &mut self,
        user: UserId,
        name: &str,
    ) -> impl Future<Output = StorageResult<Option<CollectionRow>>> + Send;
    fn collections(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<CollectionRow>>> + Send;
    fn put_collection(
        &mut self,
        row: &CollectionRow,
    ) -> impl Future<Output = StorageResult<()>> + Send;

    // --- records ---------------------------------------------------------
    /// Live records and tombstones with `seq > since` (and `(seq, id) > after`
    /// when given), ordered by `(seq, id)`, at most `limit`, excluding records
    /// whose `expires_ms` has passed is the service's job (it filters by its clock).
    fn records_since(
        &mut self,
        user: UserId,
        collection: &str,
        since: Seq,
        after: Option<(Seq, String)>,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send;
    fn record(
        &mut self,
        user: UserId,
        collection: &str,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<RecordRow>>> + Send;
    fn put_record(&mut self, row: &RecordRow) -> impl Future<Output = StorageResult<()>> + Send;
    fn delete_record(
        &mut self,
        user: UserId,
        collection: &str,
        id: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send;
    /// Sum of payload lengths of the user's live records.
    fn user_bytes(&mut self, user: UserId) -> impl Future<Output = StorageResult<u64>> + Send;

    // --- uploads (idempotency, PROTOCOL §9.3) ------------------------------
    fn upload(
        &mut self,
        user: UserId,
        upload_id: &str,
    ) -> impl Future<Output = StorageResult<Option<UploadRow>>> + Send;
    fn put_upload(&mut self, row: &UploadRow) -> impl Future<Output = StorageResult<()>> + Send;

    // --- batches (PROTOCOL §9.4) -----------------------------------------
    fn batch(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<BatchRow>>> + Send;
    fn put_batch(&mut self, row: &BatchRow) -> impl Future<Output = StorageResult<()>> + Send;
    /// Later records with the same id replace earlier ones.
    fn put_batch_record(
        &mut self,
        user: UserId,
        batch: &str,
        row: &RecordRow,
    ) -> impl Future<Output = StorageResult<()>> + Send;
    fn batch_records(
        &mut self,
        user: UserId,
        batch: &str,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send;
    fn delete_batch(
        &mut self,
        user: UserId,
        batch: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send;

    // --- device cursors (tombstone purge rule, PROTOCOL §12) -------------
    /// Stores `max(old, seq)`.
    fn put_device_cursor(
        &mut self,
        user: UserId,
        device: &str,
        collection: &str,
        seq: Seq,
    ) -> impl Future<Output = StorageResult<()>> + Send;
    fn device_cursors(
        &mut self,
        user: UserId,
        collection: &str,
    ) -> impl Future<Output = StorageResult<Vec<(String, Seq)>>> + Send;

    // --- invites and server metadata --------------------------------------
    fn put_invite(&mut self, row: &InviteRow) -> impl Future<Output = StorageResult<()>> + Send;
    /// Consumes one use; false when unknown, used up or expired.
    fn take_invite(
        &mut self,
        code_hash: &str,
        now_ms: i64,
    ) -> impl Future<Output = StorageResult<bool>> + Send;
    /// Invites with uses left that have not expired, newest first (admin website).
    fn list_invites(
        &mut self,
        now_ms: i64,
    ) -> impl Future<Output = StorageResult<Vec<InviteRow>>> + Send;
    fn delete_invite(&mut self, code_hash: &str) -> impl Future<Output = StorageResult<()>> + Send;
    fn meta_get(&mut self, key: &str)
        -> impl Future<Output = StorageResult<Option<String>>> + Send;
    fn meta_put(
        &mut self,
        key: &str,
        value: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send;

    // --- maintenance (PROTOCOL §12) ----------------------------------------
    fn expired_records(
        &mut self,
        now_ms: i64,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send;
    /// Tombstones of one collection deleted before `deleted_before_ms` with `seq <= max_seq`.
    fn tombstones_before(
        &mut self,
        user: UserId,
        collection: &str,
        deleted_before_ms: i64,
        max_seq: Seq,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send;
    fn users_with_tombstones(
        &mut self,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<UserId>>> + Send;
    fn purge_uploads(&mut self, before_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send;
    fn purge_batches(&mut self, before_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send;
    fn purge_devices(
        &mut self,
        revoked_before_ms: i64,
    ) -> impl Future<Output = StorageResult<u64>> + Send;
    fn purge_tokens(&mut self, now_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send;

    fn commit(self) -> impl Future<Output = StorageResult<()>> + Send;
}
