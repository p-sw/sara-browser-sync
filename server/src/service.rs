// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Storage API semantics (M10 WP3; PROTOCOL §9, §12). Upload order:
//! replay (request hash) → schema 426 → precondition 412 → quota 507 →
//! write with one new seq, all in one `write(Some(user))` transaction.
//!
//! Bookkeeping the storages do not do: `collections.count` / `bytes` are the
//! number of live (non-tombstone) records and the sum of their payload
//! lengths, maintained here on every write, expiry and purge; the user's
//! used bytes (quota) are the sum over the collections.

use crate::storage::{
    BatchRow, CollectionRow, RecordRow, Storage, StorageTx, UploadRow, UserId, UserRow,
};
use crate::util::{b64u, sha256, sha256_hex, storage_err};
use crate::{Backend, Clock, Shared};
use sara_sync_proto::client_header::SaraClient;
use sara_sync_proto::discovery::Limits;
use sara_sync_proto::error::{details, ApiError, ErrorCode};
use sara_sync_proto::storage::{
    BatchAppended, BatchParam, BatchStarted, CollectionInfo, GetPage, GetQuery, InfoCollections,
    OutRecord, PostBody, PostResult, QuotaInfo, SchemaUpgrade, SchemaUpgraded, WireRecord,
};
use sara_sync_proto::{Collection, Seq};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

pub const DAY_MS: i64 = 86_400_000;
/// Devices seen within this window must support a new schema (PROTOCOL §9.6).
pub const SCHEMA_READY_WINDOW_MS: i64 = 30 * DAY_MS;
/// Revoked device rows are kept this long (PROTOCOL §12).
pub const REVOKED_DEVICE_RETENTION_MS: i64 = 30 * DAY_MS;
/// Rows handled per maintenance step (bounded transactions).
const MAINT_CHUNK: u32 = 1_000;

/// The authenticated caller (from `AuthService::authenticate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthContext {
    pub user: UserId,
    pub device: String,
    pub client: SaraClient,
}

/// The write headers of PROTOCOL §3 (missing → 428).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteHeaders {
    pub if_unmodified_since: Option<Seq>,
    pub upload_id: Option<String>,
    pub client: Option<SaraClient>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostOutcome {
    Written(PostResult),
    BatchStarted(BatchStarted),
    BatchAppended(BatchAppended),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaintenanceReport {
    pub expired_records: u64,
    pub purged_tombstones: u64,
    pub purged_uploads: u64,
    pub purged_batches: u64,
    pub purged_devices: u64,
    pub purged_tokens: u64,
}

pub(crate) fn invalid_token() -> ApiError {
    ApiError::new(ErrorCode::InvalidToken, "unknown token")
}

/// 400 `invalid_collection` unless `name` is one of the v1 collections (§8.1).
pub fn parse_collection(name: &str) -> Result<Collection, ApiError> {
    Collection::parse(name).ok_or_else(|| {
        ApiError::new(ErrorCode::InvalidCollection, "unknown collection")
            .with(details::FIELD, "collection")
    })
}

fn missing_header(name: &str) -> ApiError {
    ApiError::new(ErrorCode::PreconditionRequired, "missing header").with(details::HEADER, name)
}

/// The three write headers or 428 naming the first missing one.
fn require_write_headers(h: &WriteHeaders) -> Result<(Seq, String, SaraClient), ApiError> {
    use sara_sync_proto::headers;
    let precond =
        h.if_unmodified_since.ok_or_else(|| missing_header(headers::IF_UNMODIFIED_SINCE_SEQ))?;
    let upload_id = h.upload_id.clone().ok_or_else(|| missing_header(headers::UPLOAD_ID))?;
    let client = h.client.clone().ok_or_else(|| missing_header(headers::CLIENT))?;
    Ok((precond, upload_id, client))
}

/// SHA-256 over `collection ‖ 0 ‖ precondition ‖ 0 ‖ step ‖ 0 ‖ body` (the
/// step is the batch query or `schema`, so one upload id cannot be replayed
/// as a different kind of request).
fn request_hash(c: Collection, precond: Seq, step: &str, body: &[u8]) -> String {
    let mut input = Vec::with_capacity(body.len() + 64);
    input.extend_from_slice(c.as_str().as_bytes());
    input.push(0);
    input.extend_from_slice(precond.to_string().as_bytes());
    input.push(0);
    input.extend_from_slice(step.as_bytes());
    input.push(0);
    input.extend_from_slice(body);
    sha256_hex(&input)
}

/// Batch ids are derived from the starting upload id, so a replayed
/// `batch=start` returns the same id without storing it (`[A-Za-z0-9_-]{22}`).
fn batch_id_for(upload_id: &str) -> String {
    b64u(&sha256(format!("sara-sync/batch\0{upload_id}").as_bytes())[..16])
}

fn is_batch_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Page tokens: `p1.<seq>.<id>` = the last returned `(seq, id)`.
fn encode_page(seq: Seq, id: &str) -> String {
    format!("p1.{seq}.{id}")
}

fn decode_page(token: &str) -> Result<(Seq, String), ApiError> {
    let bad = || crate::util::bad_request("page", "invalid page token");
    let rest = token.strip_prefix("p1.").ok_or_else(bad)?;
    let (seq, id) = rest.split_once('.').ok_or_else(bad)?;
    let seq: Seq = seq.parse().map_err(|_| bad())?;
    if !sara_sync_proto::ids::is_record_id(id) {
        return Err(bad());
    }
    Ok((seq, id.to_string()))
}

fn live_bytes(r: &RecordRow) -> u64 {
    if r.deleted {
        0
    } else {
        r.payload.as_ref().map_or(0, |p| p.len() as u64)
    }
}

fn ttl_expiry(now_ms: i64, ttl_secs: Option<u64>) -> Option<i64> {
    ttl_secs
        .map(|t| now_ms.saturating_add(i64::try_from(t).unwrap_or(i64::MAX).saturating_mul(1000)))
}

fn new_collection(user: UserId, c: Collection) -> CollectionRow {
    CollectionRow {
        user,
        name: c.as_str().to_string(),
        last_seq: 0,
        schema: 1,
        purged_through_seq: 0,
        count: 0,
        bytes: 0,
    }
}

/// A device's per-collection schemas from its stored `Sara-Client` JSON.
pub(crate) fn parse_schemas(json: &str) -> BTreeMap<String, u32> {
    serde_json::from_str(json).unwrap_or_default()
}

/// What one write puts into the collection (before `seq` is assigned).
struct Incoming {
    id: String,
    deleted: bool,
    payload: Option<String>,
    ttl_secs: Option<u64>,
}

impl From<OutRecord> for Incoming {
    fn from(r: OutRecord) -> Incoming {
        Incoming { id: r.id, deleted: r.deleted, payload: r.payload, ttl_secs: r.ttl_secs }
    }
}

impl From<RecordRow> for Incoming {
    fn from(r: RecordRow) -> Incoming {
        Incoming { id: r.id, deleted: r.deleted, payload: r.payload, ttl_secs: r.ttl_secs }
    }
}

fn staged(user: UserId, c: Collection, r: &OutRecord) -> RecordRow {
    RecordRow {
        user,
        collection: c.as_str().to_string(),
        id: r.id.clone(),
        seq: 0,
        deleted: r.deleted,
        payload: if r.deleted { None } else { r.payload.clone() },
        ttl_secs: r.ttl_secs,
        expires_ms: None,
        deleted_ms: None,
    }
}

pub struct SyncService<B: Backend> {
    shared: Arc<Shared<B>>,
}

impl<B: Backend> SyncService<B> {
    pub fn new(shared: Arc<Shared<B>>) -> SyncService<B> {
        SyncService { shared }
    }

    pub fn shared(&self) -> &Arc<Shared<B>> {
        &self.shared
    }

    fn now(&self) -> i64 {
        self.shared.clock.now_ms()
    }

    fn limits(&self) -> &Limits {
        &self.shared.config.limits
    }

    /// `GET /v1/info/collections`.
    pub async fn info_collections(&self, auth: &AuthContext) -> Result<InfoCollections, ApiError> {
        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        let user =
            tx.user_by_id(auth.user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        let rows = tx.collections(auth.user).await.map_err(storage_err)?;
        drop(tx);
        let used_bytes = rows.iter().map(|r| r.bytes).sum();
        let collections = rows
            .into_iter()
            .map(|r| {
                let info = CollectionInfo {
                    last_seq: r.last_seq,
                    schema: r.schema,
                    purged_through_seq: r.purged_through_seq,
                    count: r.count,
                    bytes: r.bytes,
                };
                (r.name, info)
            })
            .collect();
        Ok(InfoCollections {
            sync_id: user.sync_id,
            seq: user.seq,
            collections,
            quota: QuotaInfo { used_bytes, quota_bytes: self.limits().quota_bytes },
        })
    }

    /// `GET /v1/storage/{coll}` (paging with `complete_through`, 410, device cursor).
    pub async fn get_records(
        &self,
        auth: &AuthContext,
        coll: &str,
        q: GetQuery,
    ) -> Result<GetPage, ApiError> {
        let c = parse_collection(coll)?;
        let limits = *self.limits();
        let limit = q.effective_limit(&limits);
        let after = q.page.as_deref().map(decode_page).transpose()?;
        let now = self.now();
        let user = auth.user;

        let mut tx = self.shared.storage.read().await.map_err(storage_err)?;
        let crow = tx.collection(user, c.as_str()).await.map_err(storage_err)?;
        let (last_seq, purged) = crow.map_or((0, 0), |r| (r.last_seq, r.purged_through_seq));
        if q.since != 0 && q.since < purged {
            return Err(ApiError::new(
                ErrorCode::CursorTooOld,
                format!("since {} is older than purged_through_seq {purged}", q.since),
            ));
        }

        let mut out: Vec<WireRecord> = Vec::new();
        let mut bytes = 0u64;
        let mut scan = after;
        // seq of the first record not returned; `Some` means more pages
        let mut next_seq: Option<Seq> = None;
        'scan: loop {
            let chunk = tx
                .records_since(user, c.as_str(), q.since, scan.clone(), limit + 1)
                .await
                .map_err(storage_err)?;
            let exhausted = chunk.len() <= limit as usize;
            for r in chunk {
                scan = Some((r.seq, r.id.clone()));
                if r.expires_ms.is_some_and(|e| e <= now) {
                    continue; // expired: silently gone (§12)
                }
                let size =
                    r.id.len() as u64 + r.payload.as_ref().map_or(0, |p| p.len() as u64) + 64;
                if out.len() == limit as usize
                    || (!out.is_empty() && bytes + size > limits.max_response_bytes)
                {
                    next_seq = Some(r.seq);
                    break 'scan;
                }
                bytes += size;
                out.push(WireRecord {
                    id: r.id,
                    seq: r.seq,
                    deleted: r.deleted,
                    ttl_secs: r.ttl_secs,
                    payload: if r.deleted { None } else { r.payload },
                });
            }
            if exhausted {
                break;
            }
        }
        let cursors = tx.device_cursors(user, c.as_str()).await.map_err(storage_err)?;
        drop(tx);

        // The request's `since` is this device's cursor (tombstone rule, §12).
        let known = cursors.iter().find(|(d, _)| *d == auth.device).map(|(_, s)| *s);
        if known.is_none_or(|s| s < q.since) {
            let mut tx = self.shared.storage.write(Some(user)).await.map_err(storage_err)?;
            tx.put_device_cursor(user, &auth.device, c.as_str(), q.since)
                .await
                .map_err(storage_err)?;
            tx.commit().await.map_err(storage_err)?;
        }

        let more = next_seq.is_some();
        let next = match (more, out.last()) {
            (true, Some(r)) => Some(encode_page(r.seq, &r.id)),
            _ => None,
        };
        let complete_through = match next_seq {
            Some(s) => s - 1,
            None => last_seq,
        };
        Ok(GetPage { records: out, last_seq, complete_through, more, next })
    }

    /// `POST /v1/storage/{coll}` incl. batches; `body_bytes` feed the request hash.
    pub async fn post_records(
        &self,
        auth: &AuthContext,
        coll: &str,
        headers: WriteHeaders,
        batch: BatchParam,
        body: PostBody,
        body_bytes: &[u8],
    ) -> Result<PostOutcome, ApiError> {
        let c = parse_collection(coll)?;
        let (precond, upload_id, client) = require_write_headers(&headers)?;
        let limits = *self.limits();
        let allow_empty = matches!(batch, BatchParam::Start | BatchParam::Commit(_));
        body.validate(&limits, allow_empty)?;
        if let BatchParam::Append(id) | BatchParam::Commit(id) = &batch
            && !is_batch_id(id)
        {
            return Err(ApiError::new(ErrorCode::NotFound, "unknown batch"));
        }
        let step = batch.to_query().unwrap_or_default();
        let hash = request_hash(c, precond, &step, body_bytes);
        let now = self.now();
        let user = auth.user;

        let mut tx = self.shared.storage.write(Some(user)).await.map_err(storage_err)?;
        // 1. replay
        if let Some(up) = tx.upload(user, &upload_id).await.map_err(storage_err)? {
            if up.request_hash != hash {
                return Err(ApiError::new(
                    ErrorCode::UploadIdMismatch,
                    "this upload id was used for a different request",
                ));
            }
            return match &batch {
                BatchParam::None | BatchParam::Commit(_) => {
                    Ok(PostOutcome::Written(PostResult { seq: up.result_seq, replayed: true }))
                }
                BatchParam::Start => {
                    Ok(PostOutcome::BatchStarted(BatchStarted { batch: batch_id_for(&upload_id) }))
                }
                BatchParam::Append(id) => {
                    let count = tx.batch_records(user, id).await.map_err(storage_err)?.len();
                    Ok(PostOutcome::BatchAppended(BatchAppended {
                        batch: id.clone(),
                        count: count as u32,
                    }))
                }
            };
        }
        let urow = tx.user_by_id(user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        let crow = tx
            .collection(user, c.as_str())
            .await
            .map_err(storage_err)?
            .unwrap_or_else(|| new_collection(user, c));
        // 2. schema
        let writer_schema = client.schema_for(c).unwrap_or(1);
        if writer_schema < crow.schema {
            return Err(ApiError::new(
                ErrorCode::SchemaTooOld,
                format!("collection schema is {}", crow.schema),
            )
            .with(details::COLLECTION, c.as_str())
            .with(details::REQUIRED, crow.schema));
        }
        // 3. precondition (checked early for batch start/append too)
        if crow.last_seq > precond {
            return Err(ApiError::new(
                ErrorCode::PreconditionFailed,
                format!("collection changed since {precond}"),
            )
            .with(details::LAST_SEQ, crow.last_seq));
        }
        let upload = UploadRow {
            user,
            upload_id: upload_id.clone(),
            collection: c.as_str().to_string(),
            request_hash: hash,
            result_seq: 0,
            created_ms: now,
        };
        match batch {
            BatchParam::None => {
                let records = body.records.into_iter().map(Incoming::from).collect();
                let seq = self.write_records(&mut tx, urow, crow, c, records, upload, now).await?;
                tx.commit().await.map_err(storage_err)?;
                Ok(PostOutcome::Written(PostResult { seq, replayed: false }))
            }
            BatchParam::Start => {
                let id = batch_id_for(&upload_id);
                if tx.batch(user, &id).await.map_err(storage_err)?.is_some() {
                    return Err(ApiError::new(
                        ErrorCode::UploadIdMismatch,
                        "batch already started",
                    ));
                }
                tx.put_batch(&BatchRow {
                    user,
                    id: id.clone(),
                    collection: c.as_str().to_string(),
                    created_ms: now,
                })
                .await
                .map_err(storage_err)?;
                for r in &body.records {
                    tx.put_batch_record(user, &id, &staged(user, c, r))
                        .await
                        .map_err(storage_err)?;
                }
                tx.put_upload(&upload).await.map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(PostOutcome::BatchStarted(BatchStarted { batch: id }))
            }
            BatchParam::Append(id) => {
                self.open_batch(&mut tx, user, &id, c, now).await?;
                for r in &body.records {
                    tx.put_batch_record(user, &id, &staged(user, c, r))
                        .await
                        .map_err(storage_err)?;
                }
                let count = tx.batch_records(user, &id).await.map_err(storage_err)?.len();
                if count as u64 > u64::from(limits.max_batch_records) {
                    return Err(too_many_in_batch(&limits));
                }
                tx.put_upload(&upload).await.map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(PostOutcome::BatchAppended(BatchAppended { batch: id, count: count as u32 }))
            }
            BatchParam::Commit(id) => {
                self.open_batch(&mut tx, user, &id, c, now).await?;
                let mut merged: BTreeMap<String, Incoming> = BTreeMap::new();
                for r in tx.batch_records(user, &id).await.map_err(storage_err)? {
                    merged.insert(r.id.clone(), r.into());
                }
                for r in body.records {
                    merged.insert(r.id.clone(), r.into());
                }
                if merged.len() as u64 > u64::from(limits.max_batch_records) {
                    return Err(too_many_in_batch(&limits));
                }
                let records = merged.into_values().collect();
                let seq = self.write_records(&mut tx, urow, crow, c, records, upload, now).await?;
                tx.delete_batch(user, &id).await.map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(PostOutcome::Written(PostResult { seq, replayed: false }))
            }
        }
    }

    /// The batch `id` of this user and collection, still open (404 / 410).
    async fn open_batch(
        &self,
        tx: &mut <B::Storage as Storage>::Tx,
        user: UserId,
        id: &str,
        c: Collection,
        now: i64,
    ) -> Result<BatchRow, ApiError> {
        let b = tx
            .batch(user, id)
            .await
            .map_err(storage_err)?
            .filter(|b| b.collection == c.as_str())
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "unknown batch"))?;
        let ttl_ms = i64::try_from(self.limits().batch_ttl_secs).unwrap_or(i64::MAX / 1000) * 1000;
        if b.created_ms.saturating_add(ttl_ms) <= now {
            return Err(ApiError::new(ErrorCode::BatchExpired, "batch expired"));
        }
        Ok(b)
    }

    /// Steps 4–5 of §9.3: quota, then one new seq for every record.
    #[allow(clippy::too_many_arguments)]
    async fn write_records(
        &self,
        tx: &mut <B::Storage as Storage>::Tx,
        mut urow: UserRow,
        mut crow: CollectionRow,
        c: Collection,
        records: Vec<Incoming>,
        mut upload: UploadRow,
        now: i64,
    ) -> Result<Seq, ApiError> {
        let user = urow.id;
        let mut delta_bytes: i64 = 0;
        let mut delta_count: i64 = 0;
        for r in &records {
            let old = tx.record(user, c.as_str(), &r.id).await.map_err(storage_err)?;
            let old_bytes = old.as_ref().map_or(0, live_bytes) as i64;
            let old_live = old.as_ref().is_some_and(|o| !o.deleted) as i64;
            let new_bytes =
                if r.deleted { 0 } else { r.payload.as_ref().map_or(0, |p| p.len() as i64) };
            delta_bytes += new_bytes - old_bytes;
            delta_count += (!r.deleted) as i64 - old_live;
        }
        // 4. quota: only writes that grow the account can fail.
        if delta_bytes > 0 {
            let used: u64 =
                tx.collections(user).await.map_err(storage_err)?.iter().map(|r| r.bytes).sum();
            let quota = self.limits().quota_bytes;
            if used.saturating_add(delta_bytes as u64) > quota {
                return Err(ApiError::new(ErrorCode::QuotaExceeded, "quota exceeded")
                    .with(details::QUOTA_BYTES, quota)
                    .with(details::USED_BYTES, used));
            }
        }
        // 5. write with one new seq
        let seq = urow.seq + 1;
        for r in records {
            let row = RecordRow {
                user,
                collection: c.as_str().to_string(),
                id: r.id,
                seq,
                deleted: r.deleted,
                payload: if r.deleted { None } else { r.payload },
                ttl_secs: r.ttl_secs,
                expires_ms: ttl_expiry(now, r.ttl_secs),
                deleted_ms: r.deleted.then_some(now),
            };
            tx.put_record(&row).await.map_err(storage_err)?;
        }
        crow.last_seq = seq;
        crow.count = (crow.count as i64 + delta_count).max(0) as u64;
        crow.bytes = (crow.bytes as i64 + delta_bytes).max(0) as u64;
        tx.put_collection(&crow).await.map_err(storage_err)?;
        urow.seq = seq;
        tx.update_user(&urow).await.map_err(storage_err)?;
        upload.result_seq = seq;
        tx.put_upload(&upload).await.map_err(storage_err)?;
        Ok(seq)
    }

    /// `POST /v1/storage/{coll}/schema`.
    pub async fn upgrade_schema(
        &self,
        auth: &AuthContext,
        coll: &str,
        headers: WriteHeaders,
        req: SchemaUpgrade,
    ) -> Result<SchemaUpgraded, ApiError> {
        let c = parse_collection(coll)?;
        let (precond, upload_id, client) = require_write_headers(&headers)?;
        let body = format!("{{\"schema\":{},\"force\":{}}}", req.schema, req.force);
        let hash = request_hash(c, precond, "schema", body.as_bytes());
        let now = self.now();
        let user = auth.user;

        let mut tx = self.shared.storage.write(Some(user)).await.map_err(storage_err)?;
        if let Some(up) = tx.upload(user, &upload_id).await.map_err(storage_err)? {
            if up.request_hash != hash {
                return Err(ApiError::new(
                    ErrorCode::UploadIdMismatch,
                    "this upload id was used for a different request",
                ));
            }
            return Ok(SchemaUpgraded { seq: up.result_seq });
        }
        let mut urow = tx.user_by_id(user).await.map_err(storage_err)?.ok_or_else(invalid_token)?;
        let mut crow = tx
            .collection(user, c.as_str())
            .await
            .map_err(storage_err)?
            .unwrap_or_else(|| new_collection(user, c));
        if client.schema_for(c).unwrap_or(1) < crow.schema {
            return Err(ApiError::new(
                ErrorCode::SchemaTooOld,
                format!("collection schema is {}", crow.schema),
            )
            .with(details::COLLECTION, c.as_str())
            .with(details::REQUIRED, crow.schema));
        }
        if crow.last_seq > precond {
            return Err(ApiError::new(
                ErrorCode::PreconditionFailed,
                format!("collection changed since {precond}"),
            )
            .with(details::LAST_SEQ, crow.last_seq));
        }
        if req.schema <= crow.schema {
            return Err(ApiError::new(
                ErrorCode::SchemaNotNewer,
                format!("collection schema is already {}", crow.schema),
            ));
        }
        if !req.force {
            let behind: Vec<String> = tx
                .list_devices(user)
                .await
                .map_err(storage_err)?
                .into_iter()
                .filter(|d| {
                    d.revoked_ms.is_none() && d.last_seen_ms >= now - SCHEMA_READY_WINDOW_MS
                })
                .filter(|d| {
                    parse_schemas(&d.schemas).get(c.as_str()).copied().unwrap_or(1) < req.schema
                })
                .map(|d| d.id)
                .collect();
            if !behind.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::DevicesNotReady,
                    format!("devices still below schema {}", req.schema),
                )
                .with(details::DEVICES, behind));
            }
        }
        let seq = urow.seq + 1;
        crow.schema = req.schema;
        crow.last_seq = seq;
        tx.put_collection(&crow).await.map_err(storage_err)?;
        urow.seq = seq;
        tx.update_user(&urow).await.map_err(storage_err)?;
        tx.put_upload(&UploadRow {
            user,
            upload_id,
            collection: c.as_str().to_string(),
            request_hash: hash,
            result_seq: seq,
            created_ms: now,
        })
        .await
        .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(SchemaUpgraded { seq })
    }

    /// TTL expiry, tombstone purge rule, uploads/batches/devices/tokens cleanup.
    pub async fn maintenance(&self) -> Result<MaintenanceReport, ApiError> {
        let now = self.now();
        let limits = *self.limits();
        let storage = &self.shared.storage;
        let mut report = MaintenanceReport::default();

        // TTL expiry: silent, no tombstone, no seq (§8.2, §12).
        loop {
            let mut tx = storage.read().await.map_err(storage_err)?;
            let expired = tx.expired_records(now, MAINT_CHUNK).await.map_err(storage_err)?;
            drop(tx);
            if expired.is_empty() {
                break;
            }
            let full = expired.len() == MAINT_CHUNK as usize;
            let mut by_user: BTreeMap<UserId, Vec<RecordRow>> = BTreeMap::new();
            for r in expired {
                by_user.entry(r.user).or_default().push(r);
            }
            let mut removed = 0;
            for (user, rows) in by_user {
                let mut tx = storage.write(Some(user)).await.map_err(storage_err)?;
                let mut colls: BTreeMap<String, CollectionRow> = BTreeMap::new();
                for r in rows {
                    // re-read under the user's lock: it may have been rewritten
                    let Some(cur) =
                        tx.record(user, &r.collection, &r.id).await.map_err(storage_err)?
                    else {
                        continue;
                    };
                    if !cur.expires_ms.is_some_and(|e| e <= now) {
                        continue;
                    }
                    tx.delete_record(user, &cur.collection, &cur.id).await.map_err(storage_err)?;
                    removed += 1;
                    if !colls.contains_key(&cur.collection)
                        && let Some(row) =
                            tx.collection(user, &cur.collection).await.map_err(storage_err)?
                    {
                        colls.insert(cur.collection.clone(), row);
                    }
                    if let Some(row) = colls.get_mut(&cur.collection) {
                        row.bytes = row.bytes.saturating_sub(live_bytes(&cur));
                        row.count = row.count.saturating_sub((!cur.deleted) as u64);
                    }
                }
                for row in colls.values() {
                    tx.put_collection(row).await.map_err(storage_err)?;
                }
                tx.commit().await.map_err(storage_err)?;
            }
            report.expired_records += removed;
            if !full || removed == 0 {
                break;
            }
        }

        // Tombstones: retention AND every recently active device past the seq.
        let retention_ms = i64::from(limits.tombstone_retention_days) * DAY_MS;
        let mut tx = storage.read().await.map_err(storage_err)?;
        let users = tx.users_with_tombstones(u32::MAX).await.map_err(storage_err)?;
        drop(tx);
        for user in users {
            let mut tx = storage.write(Some(user)).await.map_err(storage_err)?;
            let active: BTreeSet<String> = tx
                .list_devices(user)
                .await
                .map_err(storage_err)?
                .into_iter()
                .filter(|d| d.revoked_ms.is_none() && d.last_seen_ms >= now - retention_ms)
                .map(|d| d.id)
                .collect();
            for mut crow in tx.collections(user).await.map_err(storage_err)? {
                let cursors: BTreeMap<String, Seq> = tx
                    .device_cursors(user, &crow.name)
                    .await
                    .map_err(storage_err)?
                    .into_iter()
                    .collect();
                // a device without a cursor for this collection blocks (0)
                let max_seq = active
                    .iter()
                    .map(|d| cursors.get(d).copied().unwrap_or(0))
                    .min()
                    .unwrap_or(crow.last_seq);
                if max_seq == 0 {
                    continue;
                }
                let rows = tx
                    .tombstones_before(user, &crow.name, now - retention_ms, max_seq, u32::MAX)
                    .await
                    .map_err(storage_err)?;
                if rows.is_empty() {
                    continue;
                }
                for r in &rows {
                    tx.delete_record(user, &crow.name, &r.id).await.map_err(storage_err)?;
                    crow.purged_through_seq = crow.purged_through_seq.max(r.seq);
                }
                report.purged_tombstones += rows.len() as u64;
                tx.put_collection(&crow).await.map_err(storage_err)?;
            }
            tx.commit().await.map_err(storage_err)?;
        }

        // Global cleanups.
        let mut tx = storage.write(None).await.map_err(storage_err)?;
        let upload_ms = i64::from(limits.upload_id_retention_days) * DAY_MS;
        let batch_ms = i64::try_from(limits.batch_ttl_secs).unwrap_or(i64::MAX / 1000) * 1000;
        report.purged_uploads = tx.purge_uploads(now - upload_ms).await.map_err(storage_err)?;
        // a batch is expired when created_ms + ttl <= now (same bound as
        // `open_batch`); purge_batches is strict `<`, hence the + 1
        report.purged_batches =
            tx.purge_batches(now.saturating_sub(batch_ms) + 1).await.map_err(storage_err)?;
        report.purged_devices =
            tx.purge_devices(now - REVOKED_DEVICE_RETENTION_MS).await.map_err(storage_err)?;
        report.purged_tokens = tx.purge_tokens(now).await.map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(report)
    }
}

fn too_many_in_batch(limits: &Limits) -> ApiError {
    ApiError::new(ErrorCode::TooManyRecords, "too many records in the batch")
        .with(details::LIMIT, limits.max_batch_records)
}

/// Runs `maintenance` every `every` until the runtime stops.
pub fn spawn_maintenance<B: Backend>(
    svc: Arc<SyncService<B>>,
    every: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            match svc.maintenance().await {
                Ok(report) => tracing::debug!(?report, "maintenance"),
                Err(e) => tracing::warn!(error = %e.message, "maintenance failed"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_tokens_round_trip_and_are_url_safe() {
        let t = encode_page(9_007_199_254_740_991, "Xb3r1T0aP9sLq2Wc8nVd-A");
        assert!(sara_sync_proto::storage::is_page_token(&t), "{t}");
        assert_eq!(
            decode_page(&t).unwrap(),
            (9_007_199_254_740_991, "Xb3r1T0aP9sLq2Wc8nVd-A".into())
        );
        for bad in ["", "p1.", "p1.x.a", "p2.1.a", "p1.1.", "p1.1.a.b"] {
            assert!(decode_page(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn batch_ids_are_deterministic_and_valid() {
        let a = batch_id_for("6f1e2d3c-4b5a-4987-8a6b-5c4d3e2f1a0b.17");
        assert_eq!(a, batch_id_for("6f1e2d3c-4b5a-4987-8a6b-5c4d3e2f1a0b.17"));
        assert_ne!(a, batch_id_for("6f1e2d3c-4b5a-4987-8a6b-5c4d3e2f1a0b.18"));
        assert!(is_batch_id(&a) && a.len() == 22, "{a}");
    }

    #[test]
    fn request_hash_separates_its_inputs() {
        let a = request_hash(Collection::Bookmarks, 1, "", b"12");
        assert_ne!(a, request_hash(Collection::Bookmarks, 11, "", b"2"));
        assert_ne!(a, request_hash(Collection::Bookmarks, 1, "batch=start", b"12"));
        assert_ne!(a, request_hash(Collection::History, 1, "", b"12"));
    }
}
