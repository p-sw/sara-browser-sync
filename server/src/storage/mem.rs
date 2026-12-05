// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! In-memory storage (tests, simulator). M10 WP2 (CP2a).
//!
//! All tables live in one `MemData` behind a `tokio::sync::RwLock` (the lock
//! needs no runtime). A read transaction holds a shared guard (a consistent
//! snapshot); a write transaction holds the exclusive guard for its whole
//! lifetime, so every writer is serialised (like SQLite's single writer) and
//! nobody sees uncommitted data. Writes are applied in place and recorded in
//! an undo log; dropping an uncommitted transaction replays the log backwards
//! (rollback). Uncontended futures resolve on the first poll, so the
//! single-threaded simulator can poll them with a no-op waker. Never open a
//! second transaction while holding one in the same task: it would wait
//! forever (the same pattern deadlocks SQLite too).
//!
//! Foreign keys are emulated like the SQL schema: rows that belong to a user
//! need the user (else `Conflict`), batch records need their batch, and
//! deleting a user or a batch cascades.

use super::{
    BatchRow, CollectionRow, DeviceRow, InviteRow, NewUser, RecordRow, Storage, StorageError,
    StorageResult, StorageTx, TokenKind, TokenRow, UploadRow, UserId, UserRow,
};
use sara_sync_proto::Seq;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::future::{ready, Future, Ready};
use std::ops::Bound;
use std::sync::Arc;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

type RecKey = (UserId, String, String); // (user, collection, id)
type SeqKey = (UserId, String, Seq, String); // (user, collection, seq, id)

#[derive(Debug, Default)]
struct MemData {
    /// Last handed-out user id (ids are never reused, like AUTOINCREMENT).
    last_user_id: BTreeMap<(), UserId>,
    users: BTreeMap<UserId, UserRow>,
    emails: BTreeMap<String, UserId>,
    devices: BTreeMap<(UserId, String), DeviceRow>,
    tokens: BTreeMap<String, TokenRow>,
    collections: BTreeMap<(UserId, String), CollectionRow>,
    records: BTreeMap<RecKey, RecordRow>,
    by_seq: BTreeMap<SeqKey, ()>,
    uploads: BTreeMap<(UserId, String), UploadRow>,
    batches: BTreeMap<(UserId, String), BatchRow>,
    batch_records: BTreeMap<(UserId, String, String), RecordRow>, // (user, batch, id)
    cursors: BTreeMap<(UserId, String, String), Seq>,             // (user, collection, device)
    invites: BTreeMap<String, InviteRow>,
    meta: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct MemStorage {
    data: Arc<RwLock<MemData>>,
}

impl MemStorage {
    pub fn new() -> MemStorage {
        MemStorage::default()
    }

    /// `Debug` text of every table (all stored strings: emails, ciphertext,
    /// encrypted device names, …) for the simulator's "no plaintext on the
    /// server" scan. `None` while a write transaction is open.
    pub fn debug_dump(&self) -> Option<String> {
        let data = self.data.try_read().ok()?;
        let mut out = String::new();
        let _ = write!(out, "{:?}", *data);
        Some(out)
    }
}

enum Guard {
    Read(OwnedRwLockReadGuard<MemData>),
    Write(OwnedRwLockWriteGuard<MemData>),
}

type Undo = Box<dyn FnOnce(&mut MemData) + Send>;

/// A transaction on [`MemStorage`] (see the module docs).
pub struct MemTx {
    guard: Guard,
    undo: Vec<Undo>,
    committed: bool,
}

impl Storage for MemStorage {
    type Tx = MemTx;

    fn migrate(&self) -> impl Future<Output = StorageResult<()>> + Send {
        ready(Ok(()))
    }

    fn ping(&self) -> impl Future<Output = StorageResult<()>> + Send {
        ready(Ok(()))
    }

    fn read(&self) -> impl Future<Output = StorageResult<MemTx>> + Send {
        let data = self.data.clone();
        async move {
            let guard = data.read_owned().await;
            Ok(MemTx { guard: Guard::Read(guard), undo: Vec::new(), committed: false })
        }
    }

    fn write(&self, user: Option<UserId>) -> impl Future<Output = StorageResult<MemTx>> + Send {
        let _ = user; // every Mem writer is serialised, whatever the user
        let data = self.data.clone();
        async move {
            let guard = data.write_owned().await;
            Ok(MemTx { guard: Guard::Write(guard), undo: Vec::new(), committed: false })
        }
    }
}

impl Drop for MemTx {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Guard::Write(data) = &mut self.guard {
            while let Some(undo) = self.undo.pop() {
                undo(data);
            }
        }
    }
}

/// Table accessors as plain fn pointers (the undo closures store them).
macro_rules! tables {
    ($($name:ident: $field:ident -> $k:ty => $v:ty;)*) => {
        $(fn $name(d: &mut MemData) -> &mut BTreeMap<$k, $v> { &mut d.$field })*
    };
}
tables! {
    t_last_user_id: last_user_id -> () => UserId;
    t_users: users -> UserId => UserRow;
    t_emails: emails -> String => UserId;
    t_devices: devices -> (UserId, String) => DeviceRow;
    t_tokens: tokens -> String => TokenRow;
    t_collections: collections -> (UserId, String) => CollectionRow;
    t_records: records -> RecKey => RecordRow;
    t_by_seq: by_seq -> SeqKey => ();
    t_uploads: uploads -> (UserId, String) => UploadRow;
    t_batches: batches -> (UserId, String) => BatchRow;
    t_batch_records: batch_records -> (UserId, String, String) => RecordRow;
    t_cursors: cursors -> (UserId, String, String) => Seq;
    t_invites: invites -> String => InviteRow;
    t_meta: meta -> String => String;
}

fn read_only() -> StorageError {
    StorageError::Backend("read-only transaction".to_string())
}

fn no_user(user: UserId) -> StorageError {
    StorageError::Conflict(format!("foreign key: no user {user}"))
}

fn keys_in<K: Ord + Clone, V>(map: &BTreeMap<K, V>, pred: impl Fn(&K, &V) -> bool) -> Vec<K> {
    map.iter().filter(|(k, v)| pred(k, v)).map(|(k, _)| k.clone()).collect()
}

impl MemTx {
    fn data(&self) -> &MemData {
        match &self.guard {
            Guard::Read(g) => g,
            Guard::Write(g) => g,
        }
    }

    fn data_mut(&mut self) -> StorageResult<&mut MemData> {
        match &mut self.guard {
            Guard::Read(_) => Err(read_only()),
            Guard::Write(g) => Ok(&mut **g),
        }
    }

    fn writable(&self) -> StorageResult<()> {
        match self.guard {
            Guard::Read(_) => Err(read_only()),
            Guard::Write(_) => Ok(()),
        }
    }

    /// Sets (`Some`) or removes (`None`) one row and logs the inverse.
    fn set<K, V>(
        &mut self,
        table: fn(&mut MemData) -> &mut BTreeMap<K, V>,
        key: K,
        value: Option<V>,
    ) -> StorageResult<Option<V>>
    where
        K: Ord + Clone + Send + 'static,
        V: Clone + Send + 'static,
    {
        let map = table(self.data_mut()?);
        let old = match value {
            Some(v) => map.insert(key.clone(), v),
            None => map.remove(&key),
        };
        let restore = old.clone();
        self.undo.push(Box::new(move |d: &mut MemData| {
            let map = table(d);
            match restore {
                Some(v) => {
                    map.insert(key, v);
                }
                None => {
                    map.remove(&key);
                }
            }
        }));
        Ok(old)
    }

    fn need_user(&self, user: UserId) -> StorageResult<()> {
        if self.data().users.contains_key(&user) {
            Ok(())
        } else {
            Err(no_user(user))
        }
    }

    fn set_record(&mut self, key: RecKey, row: Option<RecordRow>) -> StorageResult<()> {
        let old = self.set(t_records, key.clone(), row.clone())?;
        if let Some(old) = old {
            self.set(t_by_seq, (key.0, key.1.clone(), old.seq, key.2.clone()), None)?;
        }
        if let Some(row) = row {
            self.set(t_by_seq, (key.0, key.1, row.seq, key.2), Some(()))?;
        }
        Ok(())
    }

    /// Deletes every row of `user` except the user row itself.
    fn wipe(&mut self, user: UserId) -> StorageResult<()> {
        self.writable()?;
        let d = self.data();
        let records = keys_in(&d.records, |k, _| k.0 == user);
        let devices = keys_in(&d.devices, |k, _| k.0 == user);
        let tokens = keys_in(&d.tokens, |_, t| t.user == user);
        let collections = keys_in(&d.collections, |k, _| k.0 == user);
        let uploads = keys_in(&d.uploads, |k, _| k.0 == user);
        let batches = keys_in(&d.batches, |k, _| k.0 == user);
        let batch_records = keys_in(&d.batch_records, |k, _| k.0 == user);
        let cursors = keys_in(&d.cursors, |k, _| k.0 == user);
        for k in records {
            self.set_record(k, None)?;
        }
        for k in devices {
            self.set(t_devices, k, None)?;
        }
        for k in tokens {
            self.set(t_tokens, k, None)?;
        }
        for k in collections {
            self.set(t_collections, k, None)?;
        }
        for k in uploads {
            self.set(t_uploads, k, None)?;
        }
        for k in batch_records {
            self.set(t_batch_records, k, None)?;
        }
        for k in batches {
            self.set(t_batches, k, None)?;
        }
        for k in cursors {
            self.set(t_cursors, k, None)?;
        }
        Ok(())
    }

    fn remove_device_cursors(&mut self, user: UserId, device: &str) -> StorageResult<()> {
        let keys = keys_in(&self.data().cursors, |k, _| k.0 == user && k.2 == device);
        for k in keys {
            self.set(t_cursors, k, None)?;
        }
        Ok(())
    }

    fn remove_batch(&mut self, user: UserId, batch: &str) -> StorageResult<()> {
        let rows = keys_in(&self.data().batch_records, |k, _| k.0 == user && k.1 == batch);
        for k in rows {
            self.set(t_batch_records, k, None)?;
        }
        self.set(t_batches, (user, batch.to_string()), None)?;
        Ok(())
    }

    fn op_insert_user(&mut self, new: &NewUser) -> StorageResult<UserId> {
        self.writable()?;
        if self.data().emails.contains_key(&new.email) {
            return Err(StorageError::Conflict("users.email is taken".to_string()));
        }
        let id = self.data().last_user_id.get(&()).copied().unwrap_or(0) + 1;
        self.set(t_last_user_id, (), Some(id))?;
        let row = UserRow {
            id,
            email: new.email.clone(),
            auth_hash: new.auth_hash.clone(),
            kdf: new.kdf.clone(),
            wrapped_root_key: new.wrapped_root_key.clone(),
            recovery_wrapped_root_key: new.recovery_wrapped_root_key.clone(),
            recovery_verifier_hash: new.recovery_verifier_hash.clone(),
            sync_id: new.sync_id.clone(),
            seq: 0,
            verified: new.verified,
            created_ms: new.created_ms,
        };
        self.set(t_emails, new.email.clone(), Some(id))?;
        self.set(t_users, id, Some(row))?;
        Ok(id)
    }

    fn op_update_user(&mut self, row: &UserRow) -> StorageResult<()> {
        self.writable()?;
        let Some(old) = self.data().users.get(&row.id).cloned() else {
            return Err(StorageError::NotFound);
        };
        if old.email != row.email {
            if self.data().emails.contains_key(&row.email) {
                return Err(StorageError::Conflict("users.email is taken".to_string()));
            }
            self.set(t_emails, old.email, None)?;
            self.set(t_emails, row.email.clone(), Some(row.id))?;
        }
        self.set(t_users, row.id, Some(row.clone()))?;
        Ok(())
    }

    fn op_delete_user(&mut self, user: UserId) -> StorageResult<()> {
        self.wipe(user)?;
        if let Some(old) = self.set(t_users, user, None)? {
            self.set(t_emails, old.email, None)?;
        }
        Ok(())
    }

    fn op_delete_tokens(
        &mut self,
        user: UserId,
        device: Option<&str>,
        kinds: &[TokenKind],
    ) -> StorageResult<u64> {
        self.writable()?;
        let keys = keys_in(&self.data().tokens, |_, t| {
            t.user == user
                && kinds.contains(&t.kind)
                && device.is_none_or(|d| t.device.as_deref() == Some(d))
        });
        let n = keys.len() as u64;
        for k in keys {
            self.set(t_tokens, k, None)?;
        }
        Ok(n)
    }

    fn op_records_since(
        &self,
        user: UserId,
        collection: &str,
        since: Seq,
        after: Option<(Seq, String)>,
        limit: u32,
    ) -> Vec<RecordRow> {
        let c = collection.to_string();
        let lower = match after {
            Some((seq, id)) if seq > since => Bound::Excluded((user, c, seq, id)),
            _ => match since.checked_add(1) {
                Some(s) => Bound::Included((user, c, s, String::new())),
                None => return Vec::new(),
            },
        };
        let d = self.data();
        d.by_seq
            .range((lower, Bound::Unbounded))
            .take_while(|(k, _)| k.0 == user && k.1 == collection)
            .take(limit as usize)
            .filter_map(|(k, _)| d.records.get(&(k.0, k.1.clone(), k.3.clone())).cloned())
            .collect()
    }

    fn op_put_device_cursor(
        &mut self,
        user: UserId,
        device: &str,
        collection: &str,
        seq: Seq,
    ) -> StorageResult<()> {
        self.writable()?;
        self.need_user(user)?;
        let key = (user, collection.to_string(), device.to_string());
        let old = self.data().cursors.get(&key).copied();
        let new = old.map_or(seq, |o| o.max(seq));
        if old != Some(new) {
            self.set(t_cursors, key, Some(new))?;
        }
        Ok(())
    }

    fn op_take_invite(&mut self, code_hash: &str, now_ms: i64) -> StorageResult<bool> {
        self.writable()?;
        let Some(mut row) = self.data().invites.get(code_hash).cloned() else {
            return Ok(false);
        };
        if row.uses_left == 0 || row.expires_ms.is_some_and(|e| e <= now_ms) {
            return Ok(false);
        }
        row.uses_left -= 1;
        self.set(t_invites, code_hash.to_string(), Some(row))?;
        Ok(true)
    }

    fn op_purge<K, V>(
        &mut self,
        table: fn(&mut MemData) -> &mut BTreeMap<K, V>,
        pred: impl Fn(&K, &V) -> bool,
    ) -> StorageResult<Vec<K>>
    where
        K: Ord + Clone + Send + 'static,
        V: Clone + Send + 'static,
    {
        let keys = keys_in(table(self.data_mut()?), pred);
        for k in &keys {
            self.set(table, k.clone(), None)?;
        }
        Ok(keys)
    }

    fn op_put<K, V>(
        &mut self,
        owner: Option<UserId>,
        table: fn(&mut MemData) -> &mut BTreeMap<K, V>,
        key: K,
        row: &V,
    ) -> StorageResult<()>
    where
        K: Ord + Clone + Send + 'static,
        V: Clone + Send + 'static,
    {
        self.writable()?;
        if let Some(user) = owner {
            self.need_user(user)?;
        }
        self.set(table, key, Some(row.clone())).map(|_| ())
    }
}

/// Every method body is synchronous; the future is already resolved.
fn done<T>(r: StorageResult<T>) -> Ready<StorageResult<T>> {
    ready(r)
}

impl StorageTx for MemTx {
    // --- users -----------------------------------------------------------
    fn user_by_email(
        &mut self,
        email: &str,
    ) -> impl Future<Output = StorageResult<Option<UserRow>>> + Send {
        let d = self.data();
        done(Ok(d.emails.get(email).and_then(|id| d.users.get(id)).cloned()))
    }

    fn user_by_id(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Option<UserRow>>> + Send {
        done(Ok(self.data().users.get(&user).cloned()))
    }

    fn insert_user(&mut self, new: &NewUser) -> impl Future<Output = StorageResult<UserId>> + Send {
        done(self.op_insert_user(new))
    }

    fn update_user(&mut self, row: &UserRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_update_user(row))
    }

    fn delete_user(&mut self, user: UserId) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_delete_user(user))
    }

    fn wipe_user_data(&mut self, user: UserId) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.wipe(user))
    }

    fn list_users(&mut self) -> impl Future<Output = StorageResult<Vec<UserRow>>> + Send {
        done(Ok(self.data().users.values().cloned().collect()))
    }

    // --- devices ---------------------------------------------------------
    fn device(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<DeviceRow>>> + Send {
        done(Ok(self.data().devices.get(&(user, id.to_string())).cloned()))
    }

    fn put_device(&mut self, row: &DeviceRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(Some(row.user), t_devices, (row.user, row.id.clone()), row))
    }

    fn list_devices(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<DeviceRow>>> + Send {
        let d = self.data();
        done(Ok(d.devices.values().filter(|r| r.user == user).cloned().collect()))
    }

    fn delete_device(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        let r = self
            .set(t_devices, (user, id.to_string()), None)
            .and_then(|_| self.remove_device_cursors(user, id));
        done(r)
    }

    // --- tokens ----------------------------------------------------------
    fn put_token(&mut self, row: &TokenRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(Some(row.user), t_tokens, row.hash.clone(), row))
    }

    fn token(
        &mut self,
        hash: &str,
    ) -> impl Future<Output = StorageResult<Option<TokenRow>>> + Send {
        done(Ok(self.data().tokens.get(hash).cloned()))
    }

    fn list_tokens(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<TokenRow>>> + Send {
        let d = self.data();
        done(Ok(d.tokens.values().filter(|t| t.user == user).cloned().collect()))
    }

    fn delete_tokens(
        &mut self,
        user: UserId,
        device: Option<&str>,
        kinds: &[TokenKind],
    ) -> impl Future<Output = StorageResult<u64>> + Send {
        done(self.op_delete_tokens(user, device, kinds))
    }

    // --- collections -----------------------------------------------------
    fn collection(
        &mut self,
        user: UserId,
        name: &str,
    ) -> impl Future<Output = StorageResult<Option<CollectionRow>>> + Send {
        done(Ok(self.data().collections.get(&(user, name.to_string())).cloned()))
    }

    fn collections(
        &mut self,
        user: UserId,
    ) -> impl Future<Output = StorageResult<Vec<CollectionRow>>> + Send {
        let d = self.data();
        done(Ok(d.collections.values().filter(|r| r.user == user).cloned().collect()))
    }

    fn put_collection(
        &mut self,
        row: &CollectionRow,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(Some(row.user), t_collections, (row.user, row.name.clone()), row))
    }

    // --- records ---------------------------------------------------------
    fn records_since(
        &mut self,
        user: UserId,
        collection: &str,
        since: Seq,
        after: Option<(Seq, String)>,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send {
        done(Ok(self.op_records_since(user, collection, since, after, limit)))
    }

    fn record(
        &mut self,
        user: UserId,
        collection: &str,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<RecordRow>>> + Send {
        let key = (user, collection.to_string(), id.to_string());
        done(Ok(self.data().records.get(&key).cloned()))
    }

    fn put_record(&mut self, row: &RecordRow) -> impl Future<Output = StorageResult<()>> + Send {
        let r = self.writable().and_then(|()| self.need_user(row.user)).and_then(|()| {
            self.set_record((row.user, row.collection.clone(), row.id.clone()), Some(row.clone()))
        });
        done(r)
    }

    fn delete_record(
        &mut self,
        user: UserId,
        collection: &str,
        id: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.set_record((user, collection.to_string(), id.to_string()), None))
    }

    fn user_bytes(&mut self, user: UserId) -> impl Future<Output = StorageResult<u64>> + Send {
        let d = self.data();
        let start = (user, String::new(), String::new());
        let bytes = d
            .records
            .range(start..)
            .take_while(|(k, _)| k.0 == user)
            .filter(|(_, r)| !r.deleted)
            .map(|(_, r)| r.payload.as_ref().map_or(0, |p| p.len() as u64))
            .sum();
        done(Ok(bytes))
    }

    // --- uploads -----------------------------------------------------------
    fn upload(
        &mut self,
        user: UserId,
        upload_id: &str,
    ) -> impl Future<Output = StorageResult<Option<UploadRow>>> + Send {
        done(Ok(self.data().uploads.get(&(user, upload_id.to_string())).cloned()))
    }

    fn put_upload(&mut self, row: &UploadRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(Some(row.user), t_uploads, (row.user, row.upload_id.clone()), row))
    }

    // --- batches ---------------------------------------------------------
    fn batch(
        &mut self,
        user: UserId,
        id: &str,
    ) -> impl Future<Output = StorageResult<Option<BatchRow>>> + Send {
        done(Ok(self.data().batches.get(&(user, id.to_string())).cloned()))
    }

    fn put_batch(&mut self, row: &BatchRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(Some(row.user), t_batches, (row.user, row.id.clone()), row))
    }

    fn put_batch_record(
        &mut self,
        user: UserId,
        batch: &str,
        row: &RecordRow,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        let r = self.writable().and_then(|()| {
            if !self.data().batches.contains_key(&(user, batch.to_string())) {
                return Err(StorageError::Conflict(format!("foreign key: no batch {batch}")));
            }
            let mut row = row.clone();
            row.user = user;
            let key = (user, batch.to_string(), row.id.clone());
            self.set(t_batch_records, key, Some(row)).map(|_| ())
        });
        done(r)
    }

    fn batch_records(
        &mut self,
        user: UserId,
        batch: &str,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send {
        let d = self.data();
        let start = (user, batch.to_string(), String::new());
        let rows = d
            .batch_records
            .range(start..)
            .take_while(|(k, _)| k.0 == user && k.1 == batch)
            .map(|(_, r)| r.clone())
            .collect();
        done(Ok(rows))
    }

    fn delete_batch(
        &mut self,
        user: UserId,
        batch: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.writable().and_then(|()| self.remove_batch(user, batch)))
    }

    // --- device cursors ----------------------------------------------------
    fn put_device_cursor(
        &mut self,
        user: UserId,
        device: &str,
        collection: &str,
        seq: Seq,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put_device_cursor(user, device, collection, seq))
    }

    fn device_cursors(
        &mut self,
        user: UserId,
        collection: &str,
    ) -> impl Future<Output = StorageResult<Vec<(String, Seq)>>> + Send {
        let d = self.data();
        let start = (user, collection.to_string(), String::new());
        let rows = d
            .cursors
            .range(start..)
            .take_while(|(k, _)| k.0 == user && k.1 == collection)
            .map(|(k, seq)| (k.2.clone(), *seq))
            .collect();
        done(Ok(rows))
    }

    // --- invites and server metadata --------------------------------------
    fn put_invite(&mut self, row: &InviteRow) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(None, t_invites, row.code_hash.clone(), row))
    }

    fn take_invite(
        &mut self,
        code_hash: &str,
        now_ms: i64,
    ) -> impl Future<Output = StorageResult<bool>> + Send {
        done(self.op_take_invite(code_hash, now_ms))
    }

    fn list_invites(
        &mut self,
        now_ms: i64,
    ) -> impl Future<Output = StorageResult<Vec<InviteRow>>> + Send {
        let mut rows: Vec<InviteRow> = self
            .data()
            .invites
            .values()
            .filter(|r| r.uses_left > 0 && r.expires_ms.is_none_or(|e| e > now_ms))
            .cloned()
            .collect();
        rows.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.code_hash.cmp(&b.code_hash)));
        done(Ok(rows))
    }

    fn delete_invite(&mut self, code_hash: &str) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.set(t_invites, code_hash.to_string(), None).map(|_| ()))
    }

    fn meta_get(
        &mut self,
        key: &str,
    ) -> impl Future<Output = StorageResult<Option<String>>> + Send {
        done(Ok(self.data().meta.get(key).cloned()))
    }

    fn meta_put(
        &mut self,
        key: &str,
        value: &str,
    ) -> impl Future<Output = StorageResult<()>> + Send {
        done(self.op_put(None, t_meta, key.to_string(), &value.to_string()))
    }

    // --- maintenance -------------------------------------------------------
    fn expired_records(
        &mut self,
        now_ms: i64,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send {
        let mut rows: Vec<RecordRow> = self
            .data()
            .records
            .values()
            .filter(|r| r.expires_ms.is_some_and(|e| e <= now_ms))
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            let ka = (a.expires_ms, a.user, &a.collection, &a.id);
            ka.cmp(&(b.expires_ms, b.user, &b.collection, &b.id))
        });
        rows.truncate(limit as usize);
        done(Ok(rows))
    }

    fn tombstones_before(
        &mut self,
        user: UserId,
        collection: &str,
        deleted_before_ms: i64,
        max_seq: Seq,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<RecordRow>>> + Send {
        let rows = self
            .op_records_since(user, collection, 0, None, u32::MAX)
            .into_iter()
            .take_while(|r| r.seq <= max_seq)
            .filter(|r| r.deleted && r.deleted_ms.is_some_and(|d| d < deleted_before_ms))
            .take(limit as usize)
            .collect();
        done(Ok(rows))
    }

    fn users_with_tombstones(
        &mut self,
        limit: u32,
    ) -> impl Future<Output = StorageResult<Vec<UserId>>> + Send {
        let mut users: Vec<UserId> =
            self.data().records.values().filter(|r| r.deleted).map(|r| r.user).collect();
        users.dedup(); // records are ordered by user first
        users.truncate(limit as usize);
        done(Ok(users))
    }

    fn purge_uploads(&mut self, before_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send {
        done(self.op_purge(t_uploads, |_, r| r.created_ms < before_ms).map(|k| k.len() as u64))
    }

    fn purge_batches(&mut self, before_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send {
        let r = self.op_purge(t_batches, |_, r| r.created_ms < before_ms).and_then(|keys| {
            for (user, batch) in &keys {
                self.remove_batch(*user, batch)?;
            }
            Ok(keys.len() as u64)
        });
        done(r)
    }

    fn purge_devices(
        &mut self,
        revoked_before_ms: i64,
    ) -> impl Future<Output = StorageResult<u64>> + Send {
        let r = self
            .op_purge(t_devices, |_, r| r.revoked_ms.is_some_and(|t| t < revoked_before_ms))
            .and_then(|keys| {
                for (user, device) in &keys {
                    self.remove_device_cursors(*user, device)?;
                }
                Ok(keys.len() as u64)
            });
        done(r)
    }

    fn purge_tokens(&mut self, now_ms: i64) -> impl Future<Output = StorageResult<u64>> + Send {
        done(self.op_purge(t_tokens, |_, r| r.expires_ms <= now_ms).map(|k| k.len() as u64))
    }

    fn commit(mut self) -> impl Future<Output = StorageResult<()>> + Send {
        self.committed = true;
        self.undo.clear();
        ready(Ok(()))
    }
}
