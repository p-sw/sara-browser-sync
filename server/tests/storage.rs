// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Storage conformance (M10 WP2): one suite, instantiated for Mem, SQLite
//! (memory and file) and Postgres (`SARA_SYNC_TEST_POSTGRES_URL`; each test
//! gets its own database, the variable's user needs CREATEDB). Without the
//! variable the Postgres instantiation passes as a no-op and says so on
//! stderr. Deterministic: ids come from a seeded SplitMix64.

use sara_sync_server::storage::mem::MemStorage;
use sara_sync_server::storage::sqlite::SqliteStorage;
use sara_sync_server::storage::{
    BatchRow, CollectionRow, DeviceRow, InviteRow, NewUser, RecordRow, Storage, StorageError,
    StorageTx, TokenKind, TokenRow, UploadRow, UserId, UserRow, SCHEMA_VERSION_KEY,
};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

// --- fixtures ---------------------------------------------------------------

/// Hand-rolled SplitMix64 (same generator as the simulator; no test crates).
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A record id of the PROTOCOL §8.1 alphabet.
    fn id(&mut self, len: usize) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        (0..len).map(|_| ABC[(self.next_u64() % 64) as usize] as char).collect()
    }
}

fn new_user(email: &str) -> NewUser {
    NewUser {
        email: email.to_string(),
        auth_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_string(),
        kdf: r#"{"alg":"scrypt","n":131072,"r":8,"p":1,"salt":"c2FsdA"}"#.to_string(),
        wrapped_root_key: "d3JhcHBlZA".to_string(),
        recovery_wrapped_root_key: Some("cmVjb3Zlcnk".to_string()),
        recovery_verifier_hash: Some("ab".repeat(32)),
        sync_id: format!("sync-{email}"),
        verified: false,
        created_ms: 1_000,
    }
}

fn user_row(id: UserId, new: &NewUser) -> UserRow {
    UserRow {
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
    }
}

fn rec(user: UserId, collection: &str, id: &str, seq: u64, payload: Option<&str>) -> RecordRow {
    RecordRow {
        user,
        collection: collection.to_string(),
        id: id.to_string(),
        seq,
        deleted: payload.is_none(),
        payload: payload.map(str::to_string),
        ttl_secs: None,
        expires_ms: None,
        deleted_ms: if payload.is_none() { Some(100) } else { None },
    }
}

fn device(user: UserId, id: &str, revoked_ms: Option<i64>) -> DeviceRow {
    DeviceRow {
        user,
        id: id.to_string(),
        platform: "linux".to_string(),
        name_enc: Some(format!("enc-{id}")),
        schemas: r#"{"bookmarks":1,"spaces":1}"#.to_string(),
        created_ms: 10,
        last_seen_ms: 11,
        revoked_ms,
    }
}

fn token(hash: &str, kind: TokenKind, user: UserId, dev: Option<&str>, expires: i64) -> TokenRow {
    TokenRow {
        hash: hash.to_string(),
        kind,
        user,
        device: dev.map(str::to_string),
        expires_ms: expires,
        used_ms: None,
        replaced_by: None,
        created_ms: 5,
    }
}

fn is_conflict<T: std::fmt::Debug>(r: Result<T, StorageError>) -> bool {
    matches!(r, Err(StorageError::Conflict(_)))
}

// --- backends ---------------------------------------------------------------

async fn mem_storage(_tag: &str) -> Option<MemStorage> {
    Some(MemStorage::new())
}

static DB_FILES: AtomicU32 = AtomicU32::new(0);

/// A fresh database path under cargo's per-target tmp dir.
fn tmp_db(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sara-sync-storage-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let n = DB_FILES.fetch_add(1, Ordering::SeqCst);
    let path = dir.join(format!("{tag}-{}-{n}.db", std::process::id()));
    remove_db(&path);
    path
}

fn remove_db(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

fn sqlite_url(path: &Path) -> String {
    format!("sqlite://{}", path.display())
}

async fn sqlite_memory(_tag: &str) -> Option<SqliteStorage> {
    Some(SqliteStorage::open("sqlite::memory:").await.unwrap())
}

async fn sqlite_file(tag: &str) -> Option<SqliteStorage> {
    Some(SqliteStorage::open(&sqlite_url(&tmp_db(tag))).await.unwrap())
}

// --- the suite --------------------------------------------------------------

/// Every `StorageTx` method on one backend; rollback on drop; read-only reads.
async fn round_trips<S: Storage>(s: &S) {
    s.migrate().await.unwrap();
    s.migrate().await.unwrap(); // idempotent
    s.ping().await.unwrap();

    // users
    let (na, nb) = (new_user("a@example.com"), new_user("b@example.com"));
    let mut tx = s.write(None).await.unwrap();
    let a = tx.insert_user(&na).await.unwrap();
    let b = tx.insert_user(&nb).await.unwrap();
    assert_ne!(a, b);
    let mut ua = tx.user_by_id(a).await.unwrap().unwrap();
    assert_eq!(ua, user_row(a, &na));
    assert_eq!(tx.user_by_email("a@example.com").await.unwrap(), Some(ua.clone()));
    assert_eq!(tx.user_by_email("nobody@example.com").await.unwrap(), None);
    assert_eq!(tx.user_by_id(a.max(b) + 1000).await.unwrap(), None);
    tx.commit().await.unwrap();

    let mut tx = s.write(None).await.unwrap();
    assert!(is_conflict(tx.insert_user(&new_user("a@example.com")).await), "duplicate email");
    drop(tx);

    let mut tx = s.write(Some(a)).await.unwrap();
    ua.email = "a2@example.com".to_string();
    ua.seq = 41;
    ua.verified = true;
    ua.recovery_wrapped_root_key = None;
    ua.recovery_verifier_hash = None;
    tx.update_user(&ua).await.unwrap();
    assert_eq!(tx.user_by_id(a).await.unwrap(), Some(ua.clone()));
    assert_eq!(tx.user_by_email("a@example.com").await.unwrap(), None);
    assert_eq!(tx.user_by_email("a2@example.com").await.unwrap(), Some(ua.clone()));
    tx.commit().await.unwrap();

    let mut tx = s.write(None).await.unwrap();
    let mut ghost = ua.clone();
    ghost.id = a.max(b) + 1000;
    ghost.email = "ghost@example.com".to_string();
    assert!(matches!(tx.update_user(&ghost).await, Err(StorageError::NotFound)));
    drop(tx);

    // devices, tokens, collections, records, uploads, batches, cursors, invites, meta
    let mut tx = s.write(Some(a)).await.unwrap();
    assert_eq!(
        tx.list_users().await.unwrap().iter().map(|u| u.id).collect::<Vec<_>>(),
        vec![a.min(b), a.max(b)]
    );
    let d1 = device(a, "dev1", None);
    let mut d2 = device(a, "dev2", Some(50));
    d2.name_enc = None;
    tx.put_device(&d1).await.unwrap();
    tx.put_device(&d2).await.unwrap();
    assert_eq!(tx.device(a, "dev1").await.unwrap(), Some(d1.clone()));
    assert_eq!(tx.device(b, "dev1").await.unwrap(), None);
    d2.last_seen_ms = 99;
    tx.put_device(&d2).await.unwrap(); // upsert
    assert_eq!(tx.list_devices(a).await.unwrap(), vec![d1.clone(), d2.clone()]);
    tx.delete_device(a, "dev2").await.unwrap();
    tx.delete_device(a, "missing").await.unwrap();
    assert_eq!(tx.list_devices(a).await.unwrap(), vec![d1.clone()]);
    tx.put_device(&d2).await.unwrap();
    assert!(tx.list_devices(b).await.unwrap().is_empty());

    let mut t_refresh = token("h-refresh-1", TokenKind::Refresh, a, Some("dev1"), 9_000);
    t_refresh.used_ms = Some(7);
    t_refresh.replaced_by = Some("h-refresh-2".to_string());
    let tokens = [
        token("h-access-1", TokenKind::Access, a, Some("dev1"), 2_000),
        t_refresh.clone(),
        token("h-refresh-3", TokenKind::Refresh, a, Some("dev2"), 9_000),
        token("h-reset", TokenKind::Reset, a, None, 3_000),
        token("h-verify", TokenKind::Verify, a, None, 3_000),
        token("h-recovery", TokenKind::Recovery, a, None, 3_000),
        token("h-b-refresh", TokenKind::Refresh, b, Some("dev1"), 9_000),
    ];
    for t in &tokens {
        tx.put_token(t).await.unwrap();
    }
    for t in &tokens {
        assert_eq!(tx.token(&t.hash).await.unwrap().as_ref(), Some(t));
    }
    assert_eq!(tx.token("h-none").await.unwrap(), None);
    let both = [TokenKind::Access, TokenKind::Refresh];
    assert_eq!(tx.delete_tokens(a, Some("dev1"), &both).await.unwrap(), 2);
    assert_eq!(tx.delete_tokens(a, None, &[]).await.unwrap(), 0);
    assert_eq!(tx.delete_tokens(a, None, &[TokenKind::Reset]).await.unwrap(), 1);
    assert_eq!(tx.token("h-refresh-1").await.unwrap(), None);
    assert!(tx.token("h-refresh-3").await.unwrap().is_some());
    assert!(tx.token("h-verify").await.unwrap().is_some());
    assert!(tx.token("h-b-refresh").await.unwrap().is_some());

    let c_bm = CollectionRow {
        user: a,
        name: "bookmarks".to_string(),
        last_seq: 5,
        schema: 1,
        purged_through_seq: 0,
        count: 2,
        bytes: 10,
    };
    let mut c_hist = CollectionRow { name: "history".to_string(), ..c_bm.clone() };
    tx.put_collection(&c_hist).await.unwrap();
    tx.put_collection(&c_bm).await.unwrap();
    c_hist.last_seq = 6;
    c_hist.schema = 2;
    c_hist.purged_through_seq = 3;
    c_hist.count = u64::from(u32::MAX) + 7;
    c_hist.bytes = 1 << 40;
    tx.put_collection(&c_hist).await.unwrap(); // upsert
    assert_eq!(tx.collection(a, "history").await.unwrap(), Some(c_hist.clone()));
    assert_eq!(tx.collection(b, "history").await.unwrap(), None);
    assert_eq!(tx.collections(a).await.unwrap(), vec![c_bm.clone(), c_hist.clone()]);
    assert!(tx.collections(b).await.unwrap().is_empty());

    let r1 = rec(a, "bookmarks", "r1", 3, Some("cGF5bG9hZDE"));
    let r2 = rec(a, "bookmarks", "r2", 3, Some("cDI"));
    let r3 = rec(a, "bookmarks", "r3", 4, None);
    let mut h1 = rec(a, "history", "h1", 4, Some("aGlzdG9yeQ"));
    h1.ttl_secs = Some(60);
    h1.expires_ms = Some(5_000);
    let other = rec(b, "bookmarks", "r1", 1, Some("b3RoZXI"));
    for r in [&r3, &r2, &r1, &h1, &other] {
        tx.put_record(r).await.unwrap();
    }
    assert_eq!(tx.record(a, "bookmarks", "r1").await.unwrap(), Some(r1.clone()));
    assert_eq!(tx.record(a, "bookmarks", "r3").await.unwrap(), Some(r3.clone()));
    assert_eq!(tx.record(a, "history", "h1").await.unwrap(), Some(h1.clone()));
    assert_eq!(tx.record(a, "bookmarks", "zz").await.unwrap(), None);
    let page = tx.records_since(a, "bookmarks", 0, None, 10).await.unwrap();
    assert_eq!(page, vec![r1.clone(), r2.clone(), r3.clone()]);
    assert_eq!(tx.records_since(a, "bookmarks", 3, None, 10).await.unwrap(), vec![r3.clone()]);
    let after_r1 = Some((3, "r1".to_string()));
    let page = tx.records_since(a, "bookmarks", 0, after_r1, 10).await.unwrap();
    assert_eq!(page, vec![r2.clone(), r3.clone()]);
    // an `after` at or below `since` changes nothing
    let page = tx.records_since(a, "bookmarks", 3, Some((3, "r1".to_string())), 10).await.unwrap();
    assert_eq!(page, vec![r3.clone()]);
    let page = tx.records_since(a, "bookmarks", 3, Some((2, "zz".to_string())), 10).await.unwrap();
    assert_eq!(page, vec![r3.clone()]);
    let page = tx.records_since(a, "bookmarks", 0, Some((3, "r2".to_string())), 10).await.unwrap();
    assert_eq!(page, vec![r3.clone()]);
    assert_eq!(tx.records_since(a, "bookmarks", 0, None, 1).await.unwrap(), vec![r1.clone()]);
    assert!(tx.records_since(a, "bookmarks", 4, None, 10).await.unwrap().is_empty());
    assert!(tx.records_since(a, "tabs", 0, None, 10).await.unwrap().is_empty());
    let mut r1b = r1.clone();
    r1b.seq = 5;
    r1b.payload = Some("bmV3ZXI".to_string());
    tx.put_record(&r1b).await.unwrap(); // moves to a later seq
    let page = tx.records_since(a, "bookmarks", 0, None, 10).await.unwrap();
    assert_eq!(page, vec![r2.clone(), r3.clone(), r1b.clone()]);
    let bytes = ["bmV3ZXI", "cDI", "aGlzdG9yeQ"].iter().map(|p| p.len() as u64).sum::<u64>();
    assert_eq!(tx.user_bytes(a).await.unwrap(), bytes);
    assert_eq!(tx.user_bytes(b).await.unwrap(), "b3RoZXI".len() as u64);
    tx.delete_record(a, "bookmarks", "r2").await.unwrap();
    tx.delete_record(a, "bookmarks", "missing").await.unwrap();
    assert_eq!(tx.record(a, "bookmarks", "r2").await.unwrap(), None);
    assert_eq!(tx.user_bytes(a).await.unwrap(), bytes - 3);

    let up = UploadRow {
        user: a,
        upload_id: "dev1.1".to_string(),
        collection: "bookmarks".to_string(),
        request_hash: "cd".repeat(32),
        result_seq: 5,
        created_ms: 1_000,
    };
    tx.put_upload(&up).await.unwrap();
    assert_eq!(tx.upload(a, "dev1.1").await.unwrap(), Some(up.clone()));
    assert_eq!(tx.upload(b, "dev1.1").await.unwrap(), None);

    let bt = BatchRow {
        user: a,
        id: "bt1".to_string(),
        collection: "bookmarks".to_string(),
        created_ms: 1_000,
    };
    tx.put_batch(&bt).await.unwrap();
    assert_eq!(tx.batch(a, "bt1").await.unwrap(), Some(bt.clone()));
    assert_eq!(tx.batch(b, "bt1").await.unwrap(), None);
    let x2 = rec(a, "bookmarks", "x2", 0, None);
    let x1 = rec(a, "bookmarks", "x1", 0, Some("djE"));
    let mut x1b = x1.clone();
    x1b.payload = Some("djI".to_string());
    for r in [&x2, &x1, &x1b] {
        tx.put_batch_record(a, "bt1", r).await.unwrap();
    }
    assert_eq!(tx.batch_records(a, "bt1").await.unwrap(), vec![x1b.clone(), x2.clone()]);
    assert!(tx.batch_records(b, "bt1").await.unwrap().is_empty());
    tx.delete_batch(a, "bt1").await.unwrap();
    assert_eq!(tx.batch(a, "bt1").await.unwrap(), None);
    assert!(tx.batch_records(a, "bt1").await.unwrap().is_empty());

    tx.put_device_cursor(a, "dev1", "bookmarks", 5).await.unwrap();
    tx.put_device_cursor(a, "dev1", "bookmarks", 3).await.unwrap(); // never regresses
    tx.put_device_cursor(a, "dev2", "bookmarks", 2).await.unwrap();
    tx.put_device_cursor(a, "dev1", "history", 4).await.unwrap();
    assert_eq!(
        tx.device_cursors(a, "bookmarks").await.unwrap(),
        vec![("dev1".to_string(), 5), ("dev2".to_string(), 2)]
    );
    tx.put_device_cursor(a, "dev1", "bookmarks", 9).await.unwrap();
    assert_eq!(tx.device_cursors(a, "bookmarks").await.unwrap()[0], ("dev1".to_string(), 9));
    assert!(tx.device_cursors(b, "bookmarks").await.unwrap().is_empty());

    let inv =
        InviteRow { code_hash: "i1".to_string(), uses_left: 2, expires_ms: None, created_ms: 1 };
    tx.put_invite(&inv).await.unwrap();
    assert!(tx.take_invite("i1", 10).await.unwrap());
    assert!(tx.take_invite("i1", 10).await.unwrap());
    assert!(!tx.take_invite("i1", 10).await.unwrap(), "used up");
    let inv2 = InviteRow {
        code_hash: "i2".to_string(),
        uses_left: 5,
        expires_ms: Some(1_000),
        created_ms: 1,
    };
    tx.put_invite(&inv2).await.unwrap();
    assert!(tx.take_invite("i2", 999).await.unwrap());
    assert!(!tx.take_invite("i2", 1_000).await.unwrap(), "expired");
    assert!(!tx.take_invite("unknown", 1).await.unwrap());
    // the admin website lists live invites (newest first) and deletes them
    let inv3 =
        InviteRow { code_hash: "i3".to_string(), uses_left: 1, expires_ms: None, created_ms: 7 };
    tx.put_invite(&inv3).await.unwrap();
    let live = |rows: Vec<InviteRow>| rows.into_iter().map(|r| r.code_hash).collect::<Vec<_>>();
    assert_eq!(live(tx.list_invites(999).await.unwrap()), ["i3", "i2"], "i1 is used up");
    assert_eq!(live(tx.list_invites(1_000).await.unwrap()), ["i3"], "i2 expired");
    tx.delete_invite("i3").await.unwrap();
    tx.delete_invite("unknown").await.unwrap();
    assert!(!tx.take_invite("i3", 10).await.unwrap(), "deleted");
    assert_eq!(live(tx.list_invites(999).await.unwrap()), ["i2"]);

    tx.meta_put("server_secret", "v1").await.unwrap();
    tx.meta_put("server_secret", "v2").await.unwrap();
    assert_eq!(tx.meta_get("server_secret").await.unwrap().as_deref(), Some("v2"));
    assert_eq!(tx.meta_get("missing").await.unwrap(), None);
    tx.commit().await.unwrap();

    // a read transaction sees the commit and refuses writes
    let mut rtx = s.read().await.unwrap();
    assert_eq!(rtx.user_by_id(a).await.unwrap(), Some(ua.clone()));
    assert_eq!(rtx.record(a, "bookmarks", "r1").await.unwrap(), Some(r1b.clone()));
    assert!(matches!(rtx.meta_put("k", "v").await, Err(StorageError::Backend(_))));
    drop(rtx);
    let mut rtx = s.read().await.unwrap();
    assert!(rtx.put_record(&rec(a, "bookmarks", "ro", 9, Some("eA"))).await.is_err());
    drop(rtx);

    // rollback on drop
    let mut tx = s.write(None).await.unwrap();
    let c = tx.insert_user(&new_user("c@example.com")).await.unwrap();
    tx.put_record(&rec(c, "bookmarks", "rc", 1, Some("eA"))).await.unwrap();
    tx.put_record(&rec(a, "bookmarks", "r1", 99, Some("eA"))).await.unwrap();
    tx.meta_put("server_secret", "rolled back").await.unwrap();
    drop(tx);
    let mut rtx = s.read().await.unwrap();
    assert_eq!(rtx.user_by_email("c@example.com").await.unwrap(), None);
    assert_eq!(rtx.user_by_id(c).await.unwrap(), None);
    assert_eq!(rtx.record(c, "bookmarks", "rc").await.unwrap(), None);
    assert_eq!(rtx.record(a, "bookmarks", "r1").await.unwrap(), Some(r1b.clone()));
    assert_eq!(rtx.meta_get("server_secret").await.unwrap().as_deref(), Some("v2"));
    drop(rtx);

    // foreign keys (each error poisons its transaction)
    let missing = a.max(b) + 1000;
    let mut tx = s.write(None).await.unwrap();
    assert!(is_conflict(tx.put_device(&device(missing, "d", None)).await), "device needs user");
    drop(tx);
    let mut tx = s.write(None).await.unwrap();
    assert!(is_conflict(tx.put_record(&rec(missing, "bookmarks", "r", 1, None)).await));
    drop(tx);
    let mut tx = s.write(None).await.unwrap();
    assert!(is_conflict(tx.put_batch_record(a, "nope", &x1).await), "batch record needs batch");
    drop(tx);

    // maintenance
    let mut tx = s.write(None).await.unwrap();
    assert!(tx.expired_records(4_999, 10).await.unwrap().is_empty());
    assert_eq!(tx.expired_records(5_000, 10).await.unwrap(), vec![h1.clone()]);
    assert!(tx.expired_records(5_000, 0).await.unwrap().is_empty());
    assert_eq!(tx.tombstones_before(a, "bookmarks", 101, 10, 10).await.unwrap(), vec![r3.clone()]);
    assert!(tx.tombstones_before(a, "bookmarks", 100, 10, 10).await.unwrap().is_empty());
    assert!(tx.tombstones_before(a, "bookmarks", 101, 3, 10).await.unwrap().is_empty());
    assert_eq!(tx.users_with_tombstones(10).await.unwrap(), vec![a]);
    assert!(tx.users_with_tombstones(0).await.unwrap().is_empty());
    assert_eq!(tx.purge_uploads(1_000).await.unwrap(), 0);
    assert_eq!(tx.purge_uploads(1_001).await.unwrap(), 1);
    assert_eq!(tx.upload(a, "dev1.1").await.unwrap(), None);
    let bt2 = BatchRow { id: "bt2".to_string(), ..bt.clone() };
    tx.put_batch(&bt2).await.unwrap();
    tx.put_batch_record(a, "bt2", &x1).await.unwrap();
    assert_eq!(tx.purge_batches(1_000).await.unwrap(), 0);
    assert_eq!(tx.purge_batches(1_001).await.unwrap(), 1);
    assert_eq!(tx.batch(a, "bt2").await.unwrap(), None);
    assert!(tx.batch_records(a, "bt2").await.unwrap().is_empty());
    assert_eq!(tx.purge_devices(50).await.unwrap(), 0);
    assert_eq!(tx.purge_devices(51).await.unwrap(), 1);
    assert_eq!(tx.device(a, "dev2").await.unwrap(), None);
    assert_eq!(tx.device_cursors(a, "bookmarks").await.unwrap(), vec![("dev1".to_string(), 9)]);
    assert_eq!(tx.purge_tokens(2_999).await.unwrap(), 0);
    assert_eq!(tx.purge_tokens(3_000).await.unwrap(), 2); // verify + recovery
    assert!(tx.token("h-refresh-3").await.unwrap().is_some());
    tx.commit().await.unwrap();

    // account reset keeps the user row; account deletion cascades
    let mut tx = s.write(Some(a)).await.unwrap();
    tx.wipe_user_data(a).await.unwrap();
    assert_eq!(tx.user_by_id(a).await.unwrap(), Some(ua.clone()));
    assert!(tx.list_devices(a).await.unwrap().is_empty());
    assert!(tx.collections(a).await.unwrap().is_empty());
    assert!(tx.records_since(a, "bookmarks", 0, None, 10).await.unwrap().is_empty());
    assert!(tx.records_since(a, "history", 0, None, 10).await.unwrap().is_empty());
    assert!(tx.device_cursors(a, "history").await.unwrap().is_empty());
    assert_eq!(tx.token("h-refresh-3").await.unwrap(), None);
    assert_eq!(tx.user_bytes(a).await.unwrap(), 0);
    assert_eq!(tx.record(b, "bookmarks", "r1").await.unwrap(), Some(other.clone()));
    tx.commit().await.unwrap();

    let mut tx = s.write(Some(b)).await.unwrap();
    tx.delete_user(b).await.unwrap();
    tx.delete_user(b).await.unwrap(); // already gone
    tx.commit().await.unwrap();
    let mut rtx = s.read().await.unwrap();
    assert_eq!(rtx.user_by_id(b).await.unwrap(), None);
    assert_eq!(rtx.user_by_email("b@example.com").await.unwrap(), None);
    assert_eq!(rtx.record(b, "bookmarks", "r1").await.unwrap(), None);
    assert_eq!(rtx.token("h-b-refresh").await.unwrap(), None);
    assert_eq!(rtx.list_users().await.unwrap().iter().map(|u| u.id).collect::<Vec<_>>(), vec![a]);
    assert_eq!(rtx.meta_get("server_secret").await.unwrap().as_deref(), Some("v2"));
    drop(rtx);

    // ids are not reused after a delete
    let mut tx = s.write(None).await.unwrap();
    let d = tx.insert_user(&new_user("d@example.com")).await.unwrap();
    assert!(d > a.max(b), "user ids are never reused");
    tx.commit().await.unwrap();
}

/// One read-modify-write of the user's `seq` (the service's write pattern).
async fn bump<S: Storage>(s: &S, user: UserId, id: String) -> u64 {
    let mut tx = s.write(Some(user)).await.unwrap();
    let mut u = tx.user_by_id(user).await.unwrap().unwrap();
    tokio::task::yield_now().await; // invite interleaving
    u.seq += 1;
    tx.put_record(&rec(user, "bookmarks", &id, u.seq, Some("eA"))).await.unwrap();
    tx.update_user(&u).await.unwrap();
    tx.commit().await.unwrap();
    u.seq
}

/// Writers of one user serialise (no lost `seq`); on Postgres different users
/// write in parallel, on Mem/SQLite every writer waits for the open one.
async fn writers_serialise<S: Storage>(s: &S, parallel_users: bool) {
    const TASKS: usize = 8;
    const ITERS: usize = 20;
    s.migrate().await.unwrap();
    let mut tx = s.write(None).await.unwrap();
    let a = tx.insert_user(&new_user("a@example.com")).await.unwrap();
    let b = tx.insert_user(&new_user("b@example.com")).await.unwrap();
    tx.commit().await.unwrap();

    let mut handles = Vec::new();
    for t in 0..TASKS {
        let s = s.clone();
        handles.push(tokio::spawn(async move {
            let mut seqs = Vec::new();
            for i in 0..ITERS {
                seqs.push(bump(&s, a, format!("t{t}-{i}")).await);
            }
            seqs
        }));
    }
    let mut all: Vec<u64> = Vec::new();
    for h in handles {
        all.extend(h.await.unwrap());
    }
    all.sort_unstable();
    let total = (TASKS * ITERS) as u64;
    assert_eq!(all, (1..=total).collect::<Vec<_>>(), "every write got its own seq");
    let mut rtx = s.read().await.unwrap();
    assert_eq!(rtx.user_by_id(a).await.unwrap().unwrap().seq, total);
    let rows = rtx.records_since(a, "bookmarks", 0, None, 10_000).await.unwrap();
    assert_eq!(rows.len() as u64, total);
    drop(rtx);

    // an open writer of `a` blocks the next writer of `a` until it commits
    let mut open = s.write(Some(a)).await.unwrap();
    let mut u = open.user_by_id(a).await.unwrap().unwrap();
    let s2 = s.clone();
    let waiter = tokio::spawn(async move { bump(&s2, a, "late".to_string()).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiter.is_finished(), "second writer of the same user must wait");
    if parallel_users {
        let s3 = s.clone();
        let other = tokio::spawn(async move { bump(&s3, b, "b-1".to_string()).await });
        let seq = tokio::time::timeout(Duration::from_secs(5), other).await;
        assert_eq!(seq.expect("other user's writer must not wait").unwrap(), 1);
    }
    u.seq += 1;
    open.update_user(&u).await.unwrap();
    open.commit().await.unwrap();
    let late = tokio::time::timeout(Duration::from_secs(10), waiter).await.unwrap().unwrap();
    assert_eq!(late, total + 2, "the waiting writer saw the committed seq");
}

/// `records_since` with `after` pages through a 10,000-record same-seq group
/// in `(seq, id)` order, also while other writes move records to a later seq.
async fn records_paging<S: Storage>(s: &S) {
    const GROUP: usize = 10_000;
    const PAGE: u32 = 500;
    s.migrate().await.unwrap();
    let mut rng = SplitMix64(0x5eed_0002);
    let mut ids = BTreeSet::new();
    while ids.len() < GROUP + 6 {
        let len = 4 + (rng.next_u64() % 20) as usize;
        ids.insert(rng.id(len));
    }
    let mut ids: Vec<String> = ids.into_iter().collect();
    // shuffle so insertion order is not id order (Fisher–Yates, seeded)
    for i in (1..ids.len()).rev() {
        ids.swap(i, (rng.next_u64() % (i as u64 + 1)) as usize);
    }
    let (early, rest) = ids.split_at(3);
    let (late, group) = rest.split_at(3);

    let mut tx = s.write(None).await.unwrap();
    let a = tx.insert_user(&new_user("a@example.com")).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = s.write(Some(a)).await.unwrap();
    for id in early {
        tx.put_record(&rec(a, "history", id, 5, Some("ZWFybHk"))).await.unwrap();
    }
    for id in group {
        tx.put_record(&rec(a, "history", id, 7, Some("Z3JvdXA"))).await.unwrap();
    }
    for id in late {
        tx.put_record(&rec(a, "history", id, 9, Some("bGF0ZQ"))).await.unwrap();
    }
    tx.commit().await.unwrap();

    let mut sorted_group: Vec<&String> = group.iter().collect();
    sorted_group.sort();
    let seen_then_moved = sorted_group[0].clone();
    let unseen_then_moved = sorted_group[GROUP - 1].clone();

    let mut got: Vec<(u64, String)> = Vec::new();
    let mut after: Option<(u64, String)> = None;
    let mut pages = 0;
    loop {
        let mut rtx = s.read().await.unwrap();
        let rows = rtx.records_since(a, "history", 4, after.clone(), PAGE).await.unwrap();
        drop(rtx);
        if rows.is_empty() {
            break;
        }
        assert!(rows.len() <= PAGE as usize);
        pages += 1;
        for r in &rows {
            let key = (r.seq, r.id.clone());
            if let Some(prev) = got.last() {
                assert!(key > *prev, "strict (seq, id) order: {prev:?} then {key:?}");
            }
            got.push(key);
        }
        after = got.last().cloned();
        if pages == 3 {
            // interleaved write: one record already returned and one not yet
            // returned move to seq 11 (a later page)
            let mut tx = s.write(Some(a)).await.unwrap();
            for id in [&seen_then_moved, &unseen_then_moved] {
                tx.put_record(&rec(a, "history", id, 11, Some("bW92ZWQ"))).await.unwrap();
            }
            tx.commit().await.unwrap();
        }
    }
    let count = |seq: u64| got.iter().filter(|(s, _)| *s == seq).count();
    assert_eq!(count(5), 3);
    assert_eq!(count(7), GROUP - 1, "the group minus the record that moved before its page");
    assert_eq!(count(9), 3);
    assert_eq!(count(11), 2);
    assert_eq!(got.len(), GROUP + 6 + 1, "the moved, already-seen record appears twice");
    let distinct: BTreeSet<&String> = got.iter().map(|(_, id)| id).collect();
    assert_eq!(distinct.len(), GROUP + 6, "every record was returned");
    assert!(got.contains(&(11, seen_then_moved)) && got.contains(&(11, unseen_then_moved)));
    assert!(pages >= (GROUP / PAGE as usize), "{pages} pages");
}

macro_rules! conformance {
    ($name:ident, parallel_users = $par:expr, $make:ident) => {
        mod $name {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn storage_tx_round_trips() {
                let Some(s) = $make(concat!(stringify!($name), "_rt")).await else { return };
                round_trips(&s).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn writers_of_one_user_serialise() {
                let Some(s) = $make(concat!(stringify!($name), "_ws")).await else { return };
                writers_serialise(&s, $par).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn records_since_paging() {
                let Some(s) = $make(concat!(stringify!($name), "_rp")).await else { return };
                records_paging(&s).await;
            }
        }
    };
}

conformance!(mem, parallel_users = false, mem_storage);
conformance!(sqlite_memory, parallel_users = false, sqlite_memory);
conformance!(sqlite_file, parallel_users = false, sqlite_file);

// --- migrations, backup, copy -------------------------------------------------

const COLLS: [&str; 3] = ["bookmarks", "history", "tabs"];

/// Rows in every table (two users, 1,250 records — more than one copy
/// chunk — tombstones, TTLs, a deleted user leaving an id gap). Returns the
/// live users and the deleted user's id.
async fn fill<S: Storage>(s: &S) -> (Vec<UserId>, UserId) {
    let mut rng = SplitMix64(0x5eed_0004);
    let mut tx = s.write(None).await.unwrap();
    let a = tx.insert_user(&new_user("a@example.com")).await.unwrap();
    let mut nb = new_user("b@example.com");
    nb.recovery_wrapped_root_key = None;
    nb.recovery_verifier_hash = None;
    nb.verified = true;
    let b = tx.insert_user(&nb).await.unwrap();
    let c = tx.insert_user(&new_user("c@example.com")).await.unwrap();
    tx.delete_user(c).await.unwrap();
    for (u, n) in [(a, 1_200usize), (b, 30)] {
        tx.put_device(&device(u, "dev1", None)).await.unwrap();
        tx.put_device(&device(u, "dev2", Some(70))).await.unwrap();
        for (i, kind) in TokenKind::ALL.into_iter().enumerate() {
            let dev = (i < 2).then_some("dev1");
            let mut t = token(&format!("tok-{u}-{i}"), kind, u, dev, 9_000 + i as i64);
            if i == 1 {
                t.used_ms = Some(3);
                t.replaced_by = Some("tok-next".to_string());
            }
            tx.put_token(&t).await.unwrap();
        }
        for (ci, coll) in COLLS.iter().enumerate() {
            let row = CollectionRow {
                user: u,
                name: coll.to_string(),
                last_seq: 50 + ci as u64,
                schema: 1 + ci as u32,
                purged_through_seq: ci as u64,
                count: n as u64,
                bytes: 1_000,
            };
            tx.put_collection(&row).await.unwrap();
            for i in 0..(if ci == 0 { n } else { 5 }) {
                let id = rng.id(16);
                let payload = (i % 7 != 3).then(|| rng.id(40));
                let mut r = rec(u, coll, &id, 1 + (i as u64 % 13), payload.as_deref());
                if ci == 1 {
                    r.ttl_secs = Some(7_776_000);
                    r.expires_ms = Some(1_000 + i as i64);
                }
                tx.put_record(&r).await.unwrap();
            }
            tx.put_device_cursor(u, "dev1", coll, 10 + ci as u64).await.unwrap();
        }
        let up = UploadRow {
            user: u,
            upload_id: "dev1.1".to_string(),
            collection: "bookmarks".to_string(),
            request_hash: "ef".repeat(32),
            result_seq: 7,
            created_ms: 1,
        };
        tx.put_upload(&up).await.unwrap();
        let bt = BatchRow {
            user: u,
            id: "bt".to_string(),
            collection: "bookmarks".to_string(),
            created_ms: 2,
        };
        tx.put_batch(&bt).await.unwrap();
        for i in 0..3 {
            let r = rec(u, "bookmarks", &format!("b{i}"), 0, (i != 1).then_some("YmF0Y2g"));
            tx.put_batch_record(u, "bt", &r).await.unwrap();
        }
    }
    let inv =
        InviteRow { code_hash: "inv-1".to_string(), uses_left: 3, expires_ms: None, created_ms: 1 };
    tx.put_invite(&inv).await.unwrap();
    let inv = InviteRow {
        code_hash: "inv-2".to_string(),
        uses_left: 1,
        expires_ms: Some(5_000),
        created_ms: 1,
    };
    tx.put_invite(&inv).await.unwrap();
    tx.meta_put("server_secret", "c2VjcmV0").await.unwrap();
    tx.commit().await.unwrap();
    (vec![a, b], c)
}

/// Everything `fill` wrote, read back through the trait (invites by using
/// them up inside a transaction that is rolled back).
async fn dump<S: Storage>(s: &S, users: &[UserId]) -> String {
    let mut out = String::new();
    let mut tx = s.write(None).await.unwrap();
    writeln!(out, "{:?}", tx.list_users().await.unwrap()).unwrap();
    for &u in users {
        writeln!(out, "{:?}", tx.list_devices(u).await.unwrap()).unwrap();
        writeln!(out, "{:?}", tx.collections(u).await.unwrap()).unwrap();
        for coll in COLLS {
            let rows = tx.records_since(u, coll, 0, None, 100_000).await.unwrap();
            writeln!(out, "{rows:?}").unwrap();
            writeln!(out, "{:?}", tx.device_cursors(u, coll).await.unwrap()).unwrap();
        }
        for i in 0..TokenKind::ALL.len() {
            writeln!(out, "{:?}", tx.token(&format!("tok-{u}-{i}")).await.unwrap()).unwrap();
        }
        writeln!(out, "{:?}", tx.upload(u, "dev1.1").await.unwrap()).unwrap();
        writeln!(out, "{:?}", tx.batch(u, "bt").await.unwrap()).unwrap();
        writeln!(out, "{:?}", tx.batch_records(u, "bt").await.unwrap()).unwrap();
        writeln!(out, "bytes {}", tx.user_bytes(u).await.unwrap()).unwrap();
    }
    let secret = tx.meta_get("server_secret").await.unwrap();
    let version = tx.meta_get(SCHEMA_VERSION_KEY).await.unwrap();
    writeln!(out, "{secret:?} {version:?}").unwrap();
    for code in ["inv-1", "inv-2"] {
        let mut uses = 0;
        while tx.take_invite(code, 4_999).await.unwrap() {
            uses += 1;
        }
        writeln!(out, "{code} {uses}").unwrap();
    }
    drop(tx); // rollback
    out
}

/// Migrations are idempotent (and refuse a newer database); admin backup
/// (`VACUUM INTO`) keeps every row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrations_backup_copy() {
    let src_path = tmp_db("mbc-src");
    let src = SqliteStorage::open(&sqlite_url(&src_path)).await.unwrap();
    for _ in 0..3 {
        src.migrate().await.unwrap();
    }
    let (users, _deleted) = fill(&src).await;
    let want = dump(&src, &users).await;
    assert!(want.contains("Some(\"2\")"), "schema_version 2 recorded");
    assert!(want.contains("inv-1 3\ninv-2 1\n"));
    assert_eq!(dump(&src, &users).await, want, "dump has no side effects");

    // backup: a consistent copy, never over an existing file
    let backup_path = tmp_db("mbc-backup");
    src.backup(&backup_path).await.unwrap();
    assert!(matches!(src.backup(&backup_path).await, Err(StorageError::Conflict(_))));
    let restored = SqliteStorage::open(&sqlite_url(&backup_path)).await.unwrap();
    restored.migrate().await.unwrap();
    assert_eq!(dump(&restored, &users).await, want);
    restored.pool().close().await;

    // a database written by a newer server is refused
    let newer_path = tmp_db("mbc-newer");
    let newer = SqliteStorage::open(&sqlite_url(&newer_path)).await.unwrap();
    newer.migrate().await.unwrap();
    let mut tx = newer.write(None).await.unwrap();
    tx.meta_put(SCHEMA_VERSION_KEY, "999").await.unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(newer.migrate().await, Err(StorageError::Backend(_))));
    newer.pool().close().await;

    src.pool().close().await;
    for path in [&src_path, &backup_path, &newer_path] {
        remove_db(path);
    }
}
