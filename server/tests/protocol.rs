// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Protocol conformance through the real router (`tower::ServiceExt::oneshot`,
//! no sockets) on Mem, SQLite and (when `SARA_SYNC_TEST_POSTGRES_URL` is set;
//! required under `CI`) Postgres — one macro instantiates every spec per
//! backend (`mem::`, `sqlite::`, `postgres::`). The last test starts the real
//! binary on a socket (`--dev --listen 127.0.0.1:0`).

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use sara_sync_proto::client_header::SaraClient;
use sara_sync_proto::discovery::{Registration, WellKnown};
use sara_sync_server::auth::{AuthService, Mailer};
use sara_sync_server::clock::ManualClock;
use sara_sync_server::config::ServerConfig;
use sara_sync_server::hasher::FastHasher;
use sara_sync_server::http::{router, AppState};
use sara_sync_server::service::SyncService;
use sara_sync_server::storage::mem::MemStorage;
use sara_sync_server::storage::sqlite::SqliteStorage;
use sara_sync_server::storage::{Storage, StorageTx};
use sara_sync_server::util::b64u;
use sara_sync_server::{Backend, MemBackend, Shared};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::future::{ready, Future};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const T0: i64 = 1_794_441_600_000;
const SEC: i64 = 1_000;
const DAY: i64 = 86_400_000;

// --- harness ------------------------------------------------------------------

#[derive(Clone, Default)]
struct CaptureMailer(Arc<Mutex<Vec<(String, String)>>>);

impl CaptureMailer {
    /// The last token-looking word mailed to `to`.
    fn last_token(&self, to: &str) -> String {
        let mails = self.0.lock().unwrap();
        let body = &mails.iter().rev().find(|(t, _)| t == to).expect("a mail").1;
        let word = body.split_whitespace().last().unwrap();
        word.rsplit("token=").next().unwrap().to_string()
    }
}

impl Mailer for CaptureMailer {
    fn send(
        &self,
        to: &str,
        _subject: &str,
        body: &str,
    ) -> impl Future<Output = Result<(), String>> + Send {
        self.0.lock().unwrap().push((to.to_string(), body.to_string()));
        ready(Ok(()))
    }
}

struct TestBackend<S>(PhantomData<fn() -> S>);

impl<S: Storage> Backend for TestBackend<S> {
    type Storage = S;
    type Clock = ManualClock;
    type Hasher = FastHasher;
    type Mailer = CaptureMailer;
}

struct Srv<S: Storage> {
    app: axum::Router,
    clock: ManualClock,
    mail: CaptureMailer,
    sync: Arc<SyncService<TestBackend<S>>>,
    auth: Arc<AuthService<TestBackend<S>>>,
    storage: S,
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    json: Value,
}

impl Resp {
    fn code(&self) -> &str {
        self.json["error"].as_str().unwrap_or("")
    }

    #[track_caller]
    fn expect(self, status: u16, code: &str) -> Resp {
        assert_eq!((self.status.as_u16(), self.code()), (status, code), "{}", self.json);
        self
    }

    #[track_caller]
    fn ok(self) -> Resp {
        assert!(self.status.is_success(), "{} {}", self.status, self.json);
        self
    }
}

/// One signed-in device.
#[derive(Clone)]
struct Dev {
    access: String,
    refresh: String,
    client: String,
}

fn device_id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn key(seed: u8) -> String {
    b64u(&[seed; 32])
}

fn kdf(seed: u8) -> Value {
    json!({ "alg": "scrypt", "n": 131072, "r": 8, "p": 1, "salt": b64u(&[seed; 16]) })
}

fn recovery(seed: u8) -> Value {
    json!({ "wrapped_root_key": b64u(&[seed ^ 0x55; 73]), "verifier": b64u(&[seed ^ 0xaa; 32]) })
}

fn register_body(email: &str, seed: u8, dev: u32) -> Value {
    json!({
        "email": email, "auth_key": key(seed), "kdf": kdf(seed),
        "wrapped_root_key": b64u(&[seed; 73]), "recovery": recovery(seed),
        "device": { "id": device_id(dev), "platform": "linux" }
    })
}

fn rec(id: &str, payload: &str) -> Value {
    json!({ "id": id, "payload": payload })
}

fn tomb(id: &str) -> Value {
    json!({ "id": id, "deleted": true })
}

fn client_with(c: &str, schema: u32) -> String {
    let mut rc = SaraClient::current("0.10.0");
    rc.schemas.insert(c.to_string(), schema);
    rc.to_header()
}

impl<S: Storage> Srv<S> {
    async fn new(storage: S) -> Srv<S> {
        Srv::with(storage, |_| {}).await
    }

    async fn with(storage: S, f: impl FnOnce(&mut ServerConfig)) -> Srv<S> {
        storage.migrate().await.unwrap();
        let mut config = ServerConfig::dev("/nonexistent".into(), "127.0.0.1:0".parse().unwrap());
        f(&mut config);
        let clock = ManualClock::new(T0);
        let mail = CaptureMailer::default();
        let shared = Shared::<TestBackend<S>>::new(
            storage.clone(),
            clock.clone(),
            FastHasher,
            mail.clone(),
            config,
        );
        let state = AppState::new(shared);
        let (sync, auth) = (state.sync.clone(), state.auth.clone());
        Srv { app: router(state), clock, mail, sync, auth, storage }
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Resp {
        let body = body.map(|v| serde_json::to_vec(&v).unwrap());
        self.raw(method, path, headers, body).await
    }

    async fn raw(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Resp {
        let mut b = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let body = match body {
            Some(bytes) => {
                b = b
                    .header("content-type", "application/json")
                    .header("content-length", bytes.len());
                Body::from(bytes)
            }
            None => Body::empty(),
        };
        let resp = self.app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20).await.unwrap();
        Resp { status, headers, json: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
    }

    /// Public endpoint with the protocol header.
    async fn public(&self, method: &str, path: &str, body: Value) -> Resp {
        self.call(method, path, &[("Sara-Sync-Protocol", "1")], Some(body)).await
    }

    fn session(&self, json: &Value, _dev: u32) -> Dev {
        Dev {
            access: json["access_token"].as_str().expect("access token").to_string(),
            refresh: json["refresh_token"].as_str().expect("refresh token").to_string(),
            client: SaraClient::current("0.10.0").to_header(),
        }
    }

    async fn register(&self, email: &str, seed: u8, dev: u32) -> Dev {
        let r = self.public("POST", "/v1/account/register", register_body(email, seed, dev)).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
        self.session(&r.json, dev)
    }

    async fn login_raw(&self, email: &str, seed: u8, dev: u32) -> Resp {
        let body = json!({ "email": email, "auth_key": key(seed), "device": { "id": device_id(dev), "platform": "windows" } });
        self.public("POST", "/v1/session/login", body).await
    }

    async fn login(&self, email: &str, seed: u8, dev: u32) -> Dev {
        let r = self.login_raw(email, seed, dev).await.ok();
        self.session(&r.json, dev)
    }

    async fn refresh_raw(&self, token: &str) -> Resp {
        self.public("POST", "/v1/session/refresh", json!({ "refresh_token": token })).await
    }

    async fn refresh(&self, d: &mut Dev) {
        let r = self.refresh_raw(&d.refresh.clone()).await.ok();
        d.access = r.json["access_token"].as_str().unwrap().to_string();
        d.refresh = r.json["refresh_token"].as_str().unwrap().to_string();
    }

    async fn authed(&self, d: &Dev, method: &str, path: &str, body: Option<Value>) -> Resp {
        let bearer = format!("Bearer {}", d.access);
        let h = [
            ("Sara-Sync-Protocol", "1"),
            ("Authorization", bearer.as_str()),
            ("Sara-Client", d.client.as_str()),
        ];
        self.call(method, path, &h, body).await
    }

    async fn post_q(
        &self,
        d: &Dev,
        coll: &str,
        query: &str,
        precond: u64,
        upload: &str,
        records: Vec<Value>,
    ) -> Resp {
        let bearer = format!("Bearer {}", d.access);
        let pre = precond.to_string();
        let h = [
            ("Sara-Sync-Protocol", "1"),
            ("Authorization", bearer.as_str()),
            ("Sara-Client", d.client.as_str()),
            ("Sara-If-Unmodified-Since-Seq", pre.as_str()),
            ("Sara-Upload-Id", upload),
        ];
        let path = if query.is_empty() {
            format!("/v1/storage/{coll}")
        } else {
            format!("/v1/storage/{coll}?{query}")
        };
        self.call("POST", &path, &h, Some(json!({ "records": records }))).await
    }

    async fn post(
        &self,
        d: &Dev,
        coll: &str,
        precond: u64,
        upload: &str,
        records: Vec<Value>,
    ) -> Resp {
        self.post_q(d, coll, "", precond, upload, records).await
    }

    async fn schema(&self, d: &Dev, precond: u64, upload: &str, body: Value) -> Resp {
        let bearer = format!("Bearer {}", d.access);
        let pre = precond.to_string();
        let h = [
            ("Sara-Sync-Protocol", "1"),
            ("Authorization", bearer.as_str()),
            ("Sara-Client", d.client.as_str()),
            ("Sara-If-Unmodified-Since-Seq", pre.as_str()),
            ("Sara-Upload-Id", upload),
        ];
        self.call("POST", "/v1/storage/spaces/schema", &h, Some(body)).await
    }

    async fn get(&self, d: &Dev, coll: &str, query: &str) -> Resp {
        self.authed(d, "GET", &format!("/v1/storage/{coll}?{query}"), None).await
    }

    async fn info(&self, d: &Dev) -> Value {
        self.authed(d, "GET", "/v1/info/collections", None).await.ok().json
    }

    async fn last_seq(&self, d: &Dev, coll: &str) -> u64 {
        self.info(d).await["collections"][coll]["last_seq"].as_u64().unwrap_or(0)
    }

    /// Every record of `coll` since `since`, following pages.
    async fn get_all(&self, d: &Dev, coll: &str, since: u64) -> Vec<Value> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let q = match &page {
                Some(p) => format!("since={since}&page={p}"),
                None => format!("since={since}"),
            };
            let r = self.get(d, coll, &q).await.ok();
            out.extend(r.json["records"].as_array().unwrap().iter().cloned());
            if !r.json["more"].as_bool().unwrap() {
                return out;
            }
            page = Some(r.json["next"].as_str().unwrap().to_string());
        }
    }

    /// The storage-side invariant: collection count/bytes match the records.
    async fn check_counts(&self, user: i64) {
        let mut tx = self.storage.read().await.unwrap();
        let total = tx.user_bytes(user).await.unwrap();
        let colls = tx.collections(user).await.unwrap();
        assert_eq!(total, colls.iter().map(|c| c.bytes).sum::<u64>(), "bytes bookkeeping");
        for c in colls {
            let rows = tx.records_since(user, &c.name, 0, None, u32::MAX).await.unwrap();
            let live = rows.iter().filter(|r| !r.deleted).count() as u64;
            assert_eq!(live, c.count, "count bookkeeping of {}", c.name);
        }
    }
}

// --- specs ----------------------------------------------------------------------

/// PROTOCOL §3: missing/old `Sara-Sync-Protocol` → 426, too new → 400; missing write headers → 428.
async fn protocol_and_write_headers<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let a = srv.register("a@example.com", 1, 1).await;
    let bearer = format!("Bearer {}", a.access);
    let bearer = bearer.as_str();
    let path = "/v1/info/collections";
    srv.call("GET", path, &[("Authorization", bearer)], None).await.expect(426, "protocol_too_old");
    srv.call("GET", path, &[("Sara-Sync-Protocol", "0"), ("Authorization", bearer)], None)
        .await
        .expect(426, "protocol_too_old");
    srv.call("GET", path, &[("Sara-Sync-Protocol", "2"), ("Authorization", bearer)], None)
        .await
        .expect(400, "protocol_unsupported");
    let r = srv
        .call("GET", path, &[("Sara-Sync-Protocol", "x"), ("Authorization", bearer)], None)
        .await;
    assert_eq!(r.expect(400, "bad_request").json["field"], "Sara-Sync-Protocol");
    let r = srv.authed(&a, "GET", path, None).await.ok();
    assert_eq!(r.headers["Sara-Sync-Protocol"], "1");
    assert_eq!(r.json["seq"], 0);
    // discovery and health need no protocol header
    srv.call("GET", "/.well-known/sara-sync", &[], None).await.ok();
    // tokens
    srv.call("GET", path, &[("Sara-Sync-Protocol", "1")], None).await.expect(401, "invalid_token");
    srv.call("GET", path, &[("Sara-Sync-Protocol", "1"), ("Authorization", "Bearer nope")], None)
        .await
        .expect(401, "invalid_token");
    // unknown path, bad collection, missing since
    srv.authed(&a, "GET", "/v1/nope", None).await.expect(404, "not_found");
    srv.get(&a, "nope", "since=0").await.expect(400, "invalid_collection");
    srv.get(&a, "Bookmarks", "since=0").await.expect(400, "invalid_collection");
    assert_eq!(
        srv.get(&a, "bookmarks", "").await.expect(400, "bad_request").json["field"],
        "since"
    );
    srv.get(&a, "bookmarks", "since=0&page=a%20b").await.expect(400, "bad_request");

    // write headers: each one missing → 428 naming it
    let body = Some(json!({ "records": [rec("r1", "AAAA")] }));
    let all = [
        ("Sara-Sync-Protocol", "1"),
        ("Authorization", bearer),
        ("Sara-Client", a.client.as_str()),
        ("Sara-If-Unmodified-Since-Seq", "0"),
        ("Sara-Upload-Id", "d1.1"),
    ];
    for missing in ["Sara-If-Unmodified-Since-Seq", "Sara-Upload-Id", "Sara-Client"] {
        let h: Vec<_> = all.iter().copied().filter(|(k, _)| *k != missing).collect();
        let r = srv.call("POST", "/v1/storage/bookmarks", &h, body.clone()).await;
        assert_eq!(r.expect(428, "precondition_required").json["header"], missing);
    }
    let with = |k: &'static str, v: &'static str| {
        let mut h: Vec<(&str, &str)> = all.iter().copied().filter(|(n, _)| *n != k).collect();
        h.push((k, v));
        h
    };
    let r = srv
        .call(
            "POST",
            "/v1/storage/bookmarks",
            &with("Sara-If-Unmodified-Since-Seq", "-1"),
            body.clone(),
        )
        .await;
    assert_eq!(r.expect(400, "bad_request").json["field"], "Sara-If-Unmodified-Since-Seq");
    let r = srv
        .call("POST", "/v1/storage/bookmarks", &with("Sara-Upload-Id", "a b"), body.clone())
        .await;
    assert_eq!(r.expect(400, "invalid_id").json["field"], "Sara-Upload-Id");
    let r = srv
        .call("POST", "/v1/storage/bookmarks", &with("Sara-Client", "firefox/1"), body.clone())
        .await;
    assert_eq!(r.expect(400, "bad_request").json["field"], "Sara-Client");
    srv.call("POST", "/v1/storage/bookmarks", &all, body.clone()).await.ok();
    // bad JSON
    let r = srv
        .raw("POST", "/v1/storage/bookmarks", &with("Sara-Upload-Id", "d1.2"), Some(b"{".to_vec()))
        .await;
    r.expect(400, "bad_request");
    // batch query errors
    srv.post_q(&a, "bookmarks", "commit=true", 1, "d1.3", vec![]).await.expect(400, "bad_request");
    srv.post_q(&a, "bookmarks", "batch=start&commit=true", 1, "d1.4", vec![])
        .await
        .expect(400, "bad_request");
}

/// PROTOCOL §9.3: replay before precondition, request hash, 409 mismatch, 412 writes nothing.
async fn upload_replay_precondition_and_mismatch<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let a = srv.register("a@example.com", 1, 1).await;
    let b = srv.login("a@example.com", 1, 2).await;
    let first =
        srv.post(&a, "bookmarks", 0, "a.1", vec![rec("x", "AAAA"), rec("y", "BBBBBB")]).await.ok();
    assert_eq!(first.json, json!({ "seq": 1, "replayed": false }));
    let again =
        srv.post(&a, "bookmarks", 0, "a.1", vec![rec("x", "AAAA"), rec("y", "BBBBBB")]).await.ok();
    assert_eq!(again.json, json!({ "seq": 1, "replayed": true }));
    srv.post(&a, "bookmarks", 0, "a.1", vec![rec("x", "CCCC")])
        .await
        .expect(409, "upload_id_mismatch");
    // the same id for another collection is another request
    srv.post(&a, "prefs", 0, "a.1", vec![rec("x", "AAAA"), rec("y", "BBBBBB")])
        .await
        .expect(409, "upload_id_mismatch");
    // 412: nothing written, upload id not recorded
    let r = srv.post(&b, "bookmarks", 0, "b.1", vec![rec("x", "DDDD")]).await;
    assert_eq!(r.expect(412, "precondition_failed").json["last_seq"], 1);
    assert_eq!(srv.last_seq(&a, "bookmarks").await, 1);
    let r = srv.post(&b, "bookmarks", 1, "b.1", vec![rec("x", "DDDD")]).await.ok();
    assert_eq!(r.json, json!({ "seq": 2, "replayed": false }));
    // replay is checked before the precondition
    let r =
        srv.post(&a, "bookmarks", 0, "a.1", vec![rec("x", "AAAA"), rec("y", "BBBBBB")]).await.ok();
    assert_eq!(r.json, json!({ "seq": 1, "replayed": true }));
    // same content, new id → new seq
    let r = srv.post(&a, "bookmarks", 2, "a.2", vec![rec("x", "DDDD")]).await.ok();
    assert_eq!(r.json["seq"], 3);
    // tombstone from b
    srv.post(&b, "bookmarks", 3, "b.2", vec![tomb("y")]).await.ok();
    let got = srv.get(&a, "bookmarks", "since=0").await.ok().json;
    assert_eq!(
        got["records"],
        json!([
            { "id": "x", "seq": 3, "deleted": false, "ttl_secs": null, "payload": "DDDD" },
            { "id": "y", "seq": 4, "deleted": true, "ttl_secs": null }
        ])
    );
    assert_eq!(
        (got["last_seq"].as_u64(), got["complete_through"].as_u64(), got["more"].as_bool()),
        (Some(4), Some(4), Some(false))
    );
    assert_eq!(got["next"], Value::Null);
    let since3 = srv.get(&a, "bookmarks", "since=3").await.ok().json;
    assert_eq!(since3["records"].as_array().unwrap().len(), 1);
    // body rules (PostBody::validate order)
    let r = srv.post(&a, "bookmarks", 4, "a.3", vec![]).await;
    assert_eq!(r.expect(400, "bad_request").json["field"], "records");
    let r = srv.post(&a, "bookmarks", 4, "a.3", vec![rec("bad id", "AAAA")]).await;
    assert_eq!(r.expect(400, "invalid_id").json["field"], "records[0].id");
    srv.post(&a, "bookmarks", 4, "a.3", vec![rec("x", "AA"), rec("x", "BB")])
        .await
        .expect(400, "bad_request");
    let r = srv
        .post(
            &a,
            "bookmarks",
            4,
            "a.3",
            vec![json!({ "id": "x", "deleted": true, "payload": "AA" })],
        )
        .await;
    assert_eq!(r.expect(400, "bad_request").json["field"], "records[0].payload");
    srv.post(&a, "bookmarks", 4, "a.3", vec![json!({ "id": "x" })])
        .await
        .expect(400, "bad_request");
    // bookkeeping: x live (4 bytes), y tombstone
    let info = srv.info(&a).await;
    assert_eq!(info["seq"], 4);
    assert_eq!(
        info["collections"]["bookmarks"],
        json!({ "last_seq": 4, "schema": 1, "purged_through_seq": 0, "count": 1, "bytes": 4 })
    );
    assert_eq!(info["quota"]["used_bytes"], 4);
    srv.check_counts(1).await;
}

/// PROTOCOL §9.2: complete_through over a 10,000-record same-seq batch with interleaved writes; 410.
async fn paging_complete_through_and_cursor_too_old<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let mut a = srv.register("a@example.com", 1, 1).await;
    let mut b = srv.login("a@example.com", 1, 2).await;
    let id = |i: usize| format!("r{i:05}");
    let chunk = |n: usize| {
        (n * 100..n * 100 + 100)
            .map(|i| rec(&id(i), "QUFBQUFBQUFBQUFBQUFBQUFBQUE"))
            .collect::<Vec<_>>()
    };
    let started = srv.post_q(&a, "history", "batch=start", 0, "a.b0", chunk(0)).await.ok();
    let batch = started.json["batch"].as_str().unwrap().to_string();
    for n in 1..99 {
        let r = srv
            .post_q(&a, "history", &format!("batch={batch}"), 0, &format!("a.b{n}"), chunk(n))
            .await
            .ok();
        assert_eq!(r.json["count"], (n + 1) * 100);
    }
    let r = srv
        .post_q(&a, "history", &format!("batch={batch}&commit=true"), 0, "a.b99", chunk(99))
        .await
        .ok();
    assert_eq!(r.json, json!({ "seq": 1, "replayed": false }));
    srv.post(&a, "history", 1, "a.p1", vec![rec("s00001", "AAAA"), rec("s00002", "BBBB")])
        .await
        .ok();

    // page through, moving one seen and one unseen record mid-way
    let mut seen: Vec<(u64, String)> = Vec::new();
    let mut page: Option<String> = None;
    let mut pages = 0;
    let mut last_ct = 0;
    loop {
        let q = match &page {
            Some(p) => format!("since=0&page={p}"),
            None => "since=0".to_string(),
        };
        let r = srv.get(&b, "history", &q).await.ok().json;
        pages += 1;
        let records = r["records"].as_array().unwrap();
        assert!(records.len() <= 500);
        for x in records {
            seen.push((x["seq"].as_u64().unwrap(), x["id"].as_str().unwrap().to_string()));
        }
        let more = r["more"].as_bool().unwrap();
        let ct = r["complete_through"].as_u64().unwrap();
        assert!(ct >= last_ct, "complete_through never moves back");
        last_ct = ct;
        if more {
            // never past a partly returned seq group
            if seen.last().unwrap().0 == 1 {
                assert_eq!(ct, 0, "inside the 10,000-record group");
            }
        } else {
            assert_eq!(ct, r["last_seq"].as_u64().unwrap());
            break;
        }
        if pages == 3 {
            srv.post(
                &a,
                "history",
                2,
                "a.p2",
                vec![rec(&id(10), "Q0NDQw"), rec(&id(9000), "RERERA")],
            )
            .await
            .ok();
        }
        page = Some(r["next"].as_str().unwrap().to_string());
    }
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "strict (seq, id) order");
    let ids: BTreeSet<&str> = seen.iter().map(|(_, i)| i.as_str()).collect();
    assert_eq!(ids.len(), 10_002, "every record seen");
    assert_eq!(seen.iter().filter(|(_, i)| *i == id(10)).count(), 2, "moved after being seen");
    assert_eq!(
        seen.iter().filter(|(_, i)| *i == id(9000)).map(|(s, _)| *s).collect::<Vec<_>>(),
        vec![3]
    );
    assert_eq!(seen.len(), 10_003);

    // pages also stop before max_response_bytes (1 MiB)
    let big = "A".repeat(4000);
    let mut tab_seqs = Vec::new();
    for n in 0..3u64 {
        let recs = (0..100).map(|i| rec(&format!("b{n}x{i:03}"), &big)).collect();
        let pre = srv.last_seq(&a, "tabs").await;
        tab_seqs.push(
            srv.post(&a, "tabs", pre, &format!("a.t{n}"), recs).await.ok().json["seq"]
                .as_u64()
                .unwrap(),
        );
    }
    let r = srv.get(&a, "tabs", "since=0").await.ok().json;
    let n = r["records"].as_array().unwrap().len();
    assert!(n < 300 && n > 200, "{n} records in the first page");
    assert_eq!(
        (r["more"].as_bool(), r["complete_through"].as_u64()),
        (Some(true), Some(tab_seqs[1]))
    );
    assert_eq!(srv.get_all(&a, "tabs", 0).await.len(), 300);

    // 410 cursor_too_old after a purge
    let s1 = srv
        .post(&a, "prefs", 0, "a.f1", vec![rec("p1", "AAAA"), rec("p2", "AAAA")])
        .await
        .ok()
        .json["seq"]
        .as_u64()
        .unwrap();
    let s2 = srv.post(&a, "prefs", s1, "a.f2", vec![tomb("p1")]).await.ok().json["seq"]
        .as_u64()
        .unwrap();
    srv.clock.advance(181 * DAY);
    a = srv.login("a@example.com", 1, 1).await;
    b = srv.login("a@example.com", 1, 2).await;
    for d in [&a, &b] {
        srv.get(d, "prefs", &format!("since={s2}")).await.ok();
    }
    let report = srv.sync.maintenance().await.unwrap();
    assert_eq!(report.purged_tombstones, 1);
    assert_eq!(srv.info(&a).await["collections"]["prefs"]["purged_through_seq"], s2);
    srv.get(&a, "prefs", &format!("since={s1}")).await.expect(410, "cursor_too_old");
    let full = srv.get(&a, "prefs", "since=0").await.ok().json;
    assert_eq!(full["records"].as_array().unwrap().len(), 1);
    srv.get(&a, "prefs", &format!("since={s2}")).await.ok();
    srv.check_counts(1).await;
}

/// PROTOCOL §9.4: start/append/commit = one seq; replay; 404; 413; 2 h expiry → 410.
async fn batches<S: Storage>(s: S) {
    let srv = Srv::with(s, |c| c.limits.max_batch_records = 6).await;
    let mut a = srv.register("a@example.com", 1, 1).await;
    let start = srv
        .post_q(
            &a,
            "bookmarks",
            "batch=start",
            0,
            "a.1",
            vec![rec("k1", "AAAA"), rec("k2", "AAAA")],
        )
        .await
        .ok();
    let id = start.json["batch"].as_str().unwrap().to_string();
    assert!(
        id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    );
    // replayed start → same batch id
    let again = srv
        .post_q(
            &a,
            "bookmarks",
            "batch=start",
            0,
            "a.1",
            vec![rec("k1", "AAAA"), rec("k2", "AAAA")],
        )
        .await
        .ok();
    assert_eq!(again.json["batch"], id.as_str());
    let app = srv
        .post_q(
            &a,
            "bookmarks",
            &format!("batch={id}"),
            0,
            "a.2",
            vec![rec("k2", "BBBB"), rec("k3", "AAAA")],
        )
        .await
        .ok();
    assert_eq!(app.json, json!({ "batch": id, "count": 3 }));
    assert_eq!(srv.last_seq(&a, "bookmarks").await, 0, "nothing visible before commit");
    srv.post_q(&a, "prefs", &format!("batch={id}"), 0, "a.3", vec![rec("z", "AA")])
        .await
        .expect(404, "not_found");
    srv.post_q(&a, "bookmarks", "batch=nope", 0, "a.3", vec![rec("z", "AA")])
        .await
        .expect(404, "not_found");
    let done = srv
        .post_q(
            &a,
            "bookmarks",
            &format!("batch={id}&commit=true"),
            0,
            "a.4",
            vec![rec("k4", "AAAA")],
        )
        .await
        .ok();
    assert_eq!(done.json, json!({ "seq": 1, "replayed": false }));
    let got = srv.get(&a, "bookmarks", "since=0").await.ok().json;
    let recs: Vec<(String, u64, String)> = got["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().into(),
                r["seq"].as_u64().unwrap(),
                r["payload"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        recs,
        vec![
            ("k1".into(), 1, "AAAA".into()),
            ("k2".into(), 1, "BBBB".into()),
            ("k3".into(), 1, "AAAA".into()),
            ("k4".into(), 1, "AAAA".into())
        ]
    );
    // a committed batch is gone; its commit replays
    srv.post_q(&a, "bookmarks", &format!("batch={id}"), 1, "a.5", vec![rec("z", "AA")])
        .await
        .expect(404, "not_found");
    let r = srv
        .post_q(
            &a,
            "bookmarks",
            &format!("batch={id}&commit=true"),
            0,
            "a.4",
            vec![rec("k4", "AAAA")],
        )
        .await
        .ok();
    assert_eq!(r.json, json!({ "seq": 1, "replayed": true }));
    // 413 over max_batch_records (6)
    let s2 = srv
        .post_q(
            &a,
            "bookmarks",
            "batch=start",
            1,
            "a.6",
            (0..4).map(|i| rec(&format!("m{i}"), "AA")).collect(),
        )
        .await
        .ok();
    let id2 = s2.json["batch"].as_str().unwrap().to_string();
    let r = srv
        .post_q(
            &a,
            "bookmarks",
            &format!("batch={id2}"),
            1,
            "a.7",
            (4..7).map(|i| rec(&format!("m{i}"), "AA")).collect(),
        )
        .await;
    assert_eq!(r.expect(413, "too_many_records").json["limit"], 6);
    // precondition at commit
    srv.post(&a, "bookmarks", 1, "a.8", vec![rec("k1", "CCCC")]).await.ok();
    srv.post_q(&a, "bookmarks", &format!("batch={id2}&commit=true"), 1, "a.9", vec![])
        .await
        .expect(412, "precondition_failed");
    // 2 h expiry
    let s3 =
        srv.post_q(&a, "bookmarks", "batch=start", 2, "a.10", vec![rec("e1", "AA")]).await.ok();
    let id3 = s3.json["batch"].as_str().unwrap().to_string();
    srv.clock.advance(2 * 3600 * SEC);
    srv.refresh(&mut a).await;
    srv.post_q(&a, "bookmarks", &format!("batch={id3}"), 2, "a.11", vec![rec("e2", "AA")])
        .await
        .expect(410, "batch_expired");
    srv.post_q(&a, "bookmarks", &format!("batch={id3}&commit=true"), 2, "a.12", vec![])
        .await
        .expect(410, "batch_expired");
    let report = srv.sync.maintenance().await.unwrap();
    assert_eq!(report.purged_batches, 2, "the expired and the abandoned batch");
    srv.check_counts(1).await;
}

/// PROTOCOL §9.6: schema upgrade, devices_not_ready, force; older writer → 426.
async fn schema_upgrade_and_426<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let mut a = srv.register("a@example.com", 1, 1).await;
    let mut b = srv.login("a@example.com", 1, 2).await;
    srv.post(&a, "spaces", 0, "a.1", vec![rec("s1", "AAAA")]).await.ok();
    srv.info(&b).await; // b reports spaces:1
    a.client = client_with("spaces", 2);
    let r = srv.schema(&a, 1, "a.2", json!({ "schema": 2 })).await;
    assert_eq!(r.expect(409, "devices_not_ready").json["devices"], json!([device_id(2)]));
    srv.schema(&a, 1, "a.3", json!({ "schema": 1 })).await.expect(409, "schema_not_newer");
    srv.schema(&a, 0, "a.4", json!({ "schema": 2, "force": true }))
        .await
        .expect(412, "precondition_failed");
    let r = srv.schema(&a, 1, "a.5", json!({ "schema": 2, "force": true })).await.ok();
    assert_eq!(r.json, json!({ "seq": 2 }));
    let r = srv.schema(&a, 1, "a.5", json!({ "schema": 2, "force": true })).await.ok();
    assert_eq!(r.json, json!({ "seq": 2 }), "replayed");
    let info = srv.info(&a).await;
    assert_eq!(
        (
            info["collections"]["spaces"]["schema"].as_u64(),
            info["collections"]["spaces"]["last_seq"].as_u64()
        ),
        (Some(2), Some(2))
    );
    // the older writer is refused, with the details the client needs
    let r = srv.post(&b, "spaces", 2, "b.1", vec![rec("s2", "AAAA")]).await;
    let r = r.expect(426, "schema_too_old");
    assert_eq!(
        (r.json["collection"].as_str(), r.json["required"].as_u64()),
        (Some("spaces"), Some(2))
    );
    // other collections are unaffected; after updating, b writes
    srv.post(&b, "bookmarks", 0, "b.2", vec![rec("x", "AAAA")]).await.ok();
    b.client = client_with("spaces", 2);
    srv.post(&b, "spaces", 2, "b.3", vec![rec("s2", "AAAA")]).await.ok();
    let devices = srv.authed(&a, "GET", "/v1/devices", None).await.ok().json;
    assert_eq!(devices["devices"][1]["schemas"]["spaces"], 2);
    // a device not seen for 30 days no longer blocks
    b.client = client_with("spaces", 2);
    srv.clock.advance(31 * DAY);
    srv.refresh(&mut a).await;
    a.client = client_with("spaces", 3);
    let r = srv.schema(&a, 4, "a.6", json!({ "schema": 3 })).await.ok();
    assert_eq!(r.json["seq"], 5);
    // headers are required here too
    let bearer = format!("Bearer {}", a.access);
    let h = [
        ("Sara-Sync-Protocol", "1"),
        ("Authorization", bearer.as_str()),
        ("Sara-Client", a.client.as_str()),
    ];
    srv.call("POST", "/v1/storage/spaces/schema", &h, Some(json!({ "schema": 4 })))
        .await
        .expect(428, "precondition_required");
}

/// PROTOCOL §12: tombstone purge needs retention AND every active device past the seq; TTL expiry is silent.
async fn retention_rules<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let a = srv.register("a@example.com", 1, 1).await;
    let b = srv.login("a@example.com", 1, 2).await;
    let c = srv.login("a@example.com", 1, 3).await;
    // TTL: silent expiry, no tombstone, no seq
    srv.post(
        &a,
        "history",
        0,
        "a.1",
        vec![json!({ "id": "h1", "ttl_secs": 60, "payload": "AAAA" }), rec("h2", "BBBB")],
    )
    .await
    .ok();
    let got = srv.get(&a, "history", "since=0").await.ok().json;
    assert_eq!(got["records"][0]["ttl_secs"], 60);
    srv.clock.advance(61 * SEC);
    let ids = |v: &Value| {
        v["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&srv.get(&a, "history", "since=0").await.ok().json),
        vec!["h2"],
        "hidden before maintenance"
    );
    let report = srv.sync.maintenance().await.unwrap();
    assert_eq!(report.expired_records, 1);
    let after = srv.get(&a, "history", "since=0").await.ok().json;
    assert_eq!(ids(&after), vec!["h2"]);
    assert_eq!(after["last_seq"], 1, "expiry takes no seq");
    assert_eq!(srv.info(&a).await["collections"]["history"]["count"], 1);
    srv.check_counts(1).await;

    // tombstones: c fetches once (cursor 0) and goes quiet
    srv.post(&a, "bookmarks", 0, "a.2", vec![rec("x", "AAAA"), rec("keep", "AAAA")]).await.ok();
    srv.post(&a, "bookmarks", 2, "a.3", vec![tomb("x")]).await.ok();
    srv.get(&c, "bookmarks", "since=0").await.ok();
    srv.get(&b, "bookmarks", "since=0").await.ok();
    srv.get(&a, "bookmarks", "since=3").await.ok();
    srv.clock.advance(100 * DAY);
    let b = srv.login("a@example.com", 1, 2).await; // b stays active
    srv.clock.advance(81 * DAY);
    let a = srv.login("a@example.com", 1, 1).await;
    let b2 = srv.login("a@example.com", 1, 2).await;
    let _ = b;
    // b (active) still has cursor 0 → not purged; c is inactive and does not block
    assert_eq!(srv.sync.maintenance().await.unwrap().purged_tombstones, 0);
    srv.get(&b2, "bookmarks", "since=3").await.ok();
    // a fresh tombstone is past every cursor but not past the retention
    srv.post(&a, "bookmarks", 3, "a.4", vec![tomb("keep")]).await.ok();
    srv.get(&a, "bookmarks", "since=4").await.ok();
    srv.get(&b2, "bookmarks", "since=4").await.ok();
    let report = srv.sync.maintenance().await.unwrap();
    assert_eq!(report.purged_tombstones, 1);
    let all = srv.get(&a, "bookmarks", "since=0").await.ok().json;
    assert_eq!(ids(&all), vec!["keep"], "only the old tombstone was purged");
    assert_eq!(srv.info(&a).await["collections"]["bookmarks"]["purged_through_seq"], 3);
    srv.check_counts(1).await;
}

/// PROTOCOL §5: prelogin fake params, register/login, refresh rotation + 60 s grace + reuse → reauth_required.
async fn sessions<S: Storage>(s: S) {
    let srv = Srv::new(s.clone()).await;
    // prelogin: deterministic fake for unknown emails, real params for known ones
    let p1 = srv
        .public("POST", "/v1/account/prelogin", json!({ "email": "nobody@example.com" }))
        .await
        .ok()
        .json;
    let p2 = srv
        .public("POST", "/v1/account/prelogin", json!({ "email": " NoBody@Example.com " }))
        .await
        .ok()
        .json;
    let p3 = srv
        .public("POST", "/v1/account/prelogin", json!({ "email": "other@example.com" }))
        .await
        .ok()
        .json;
    assert_eq!(p1, p2);
    assert_ne!(p1["kdf"]["salt"], p3["kdf"]["salt"]);
    let fake: sara_sync_proto::account::KdfParams =
        serde_json::from_value(p1["kdf"].clone()).unwrap();
    assert!(fake.is_acceptable() && fake.n == 131_072, "{fake:?}");
    srv.register("A@Example.com", 1, 1).await;
    let real = srv
        .public("POST", "/v1/account/prelogin", json!({ "email": "a@example.com" }))
        .await
        .ok()
        .json;
    assert_eq!(real["kdf"], kdf(1));
    let r = srv.public("POST", "/v1/account/register", register_body("a@example.com", 2, 9)).await;
    r.expect(409, "email_taken");
    let mut bad = register_body("bad@example.com", 2, 9);
    bad["auth_key"] = json!("short");
    assert_eq!(
        srv.public("POST", "/v1/account/register", bad).await.expect(400, "bad_request").json
            ["field"],
        "auth_key"
    );
    let mut weak = register_body("bad@example.com", 2, 9);
    weak["kdf"]["n"] = json!(1024);
    srv.public("POST", "/v1/account/register", weak).await.expect(400, "bad_request");
    // login
    srv.login_raw("a@example.com", 9, 1).await.expect(401, "invalid_credentials");
    srv.login_raw("nobody@example.com", 1, 1).await.expect(401, "invalid_credentials");
    let login = srv.login_raw("a@example.com", 1, 1).await.ok().json;
    assert_eq!(
        (login["access_expires_in"].as_u64(), login["refresh_expires_in"].as_u64()),
        (Some(900), Some(7_776_000))
    );
    assert_eq!(login["recovery_set"], true);
    assert_eq!(login["wrapped_root_key"], b64u(&[1; 73]));
    let mut a = srv.session(&login, 1);
    // rotation
    let r0 = a.refresh.clone();
    let first = srv.refresh_raw(&r0).await.ok().json;
    assert_ne!(first["refresh_token"], r0.as_str());
    srv.clock.advance(30 * SEC);
    let repeat = srv.refresh_raw(&r0).await.ok().json;
    assert_eq!(
        (&repeat["access_token"], &repeat["refresh_token"]),
        (&first["access_token"], &first["refresh_token"]),
        "grace window"
    );
    assert_eq!(repeat["access_expires_in"], 870);
    a.access = first["access_token"].as_str().unwrap().into();
    a.refresh = first["refresh_token"].as_str().unwrap().into();
    srv.info(&a).await;
    srv.clock.advance(31 * SEC);
    srv.refresh_raw(&r0).await.expect(401, "reauth_required");
    srv.authed(&a, "GET", "/v1/info/collections", None).await.expect(401, "reauth_required");
    srv.refresh_raw(&a.refresh).await.expect(401, "reauth_required");
    // logging in again continues the device
    let mut a = srv.login("a@example.com", 1, 1).await;
    srv.info(&a).await;
    // expiry
    srv.clock.advance(16 * 60 * SEC);
    srv.authed(&a, "GET", "/v1/info/collections", None).await.expect(401, "token_expired");
    srv.refresh(&mut a).await;
    srv.info(&a).await;
    srv.refresh_raw("unknown-token").await.expect(401, "invalid_token");
    // logout
    let r = srv.authed(&a, "POST", "/v1/session/logout", None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    srv.authed(&a, "GET", "/v1/info/collections", None).await.expect(401, "invalid_token");
    // rate limit on failures: 10 per key, then 429 with Retry-After
    srv.clock.advance(60 * SEC); // buckets full again
    for _ in 0..10 {
        srv.login_raw("a@example.com", 9, 1).await.expect(401, "invalid_credentials");
    }
    let r = srv.login_raw("a@example.com", 1, 1).await.expect(429, "rate_limited");
    assert!(r.headers.contains_key("retry-after"));

    // registration modes
    let closed = Srv::with(s.clone(), |c| c.registration = Registration::Closed).await;
    closed
        .public("POST", "/v1/account/register", register_body("c@example.com", 3, 3))
        .await
        .expect(403, "registration_closed");
    let invite = Srv::with(s.clone(), |c| c.registration = Registration::Invite).await;
    invite
        .public("POST", "/v1/account/register", register_body("c@example.com", 3, 3))
        .await
        .expect(403, "invalid_invite");
    let code = invite.auth.create_invite(1, Some(3600)).await.unwrap();
    let mut body = register_body("c@example.com", 3, 3);
    body["invite"] = json!(code.to_lowercase());
    assert_eq!(
        invite.public("POST", "/v1/account/register", body).await.status,
        StatusCode::CREATED
    );
    let mut body = register_body("d@example.com", 4, 4);
    body["invite"] = json!(code);
    invite.public("POST", "/v1/account/register", body).await.expect(403, "invalid_invite");
    // the admin screen's choice comes before the settings, while running
    let wk = "/.well-known/sara-sync";
    assert_eq!(invite.call("GET", wk, &[], None).await.json["registration"], "invite");
    invite.auth.set_registration(Registration::Open).await.unwrap();
    assert_eq!(invite.call("GET", wk, &[], None).await.json["registration"], "open");
    let r = invite.public("POST", "/v1/account/register", register_body("d@example.com", 4, 4));
    assert_eq!(r.await.status, StatusCode::CREATED, "invite codes off: none needed");
    let spare = invite.auth.create_invite(1, None).await.unwrap();
    let mut body = register_body("f@example.com", 6, 6);
    body["invite"] = json!(spare);
    assert_eq!(
        invite.public("POST", "/v1/account/register", body).await.status,
        StatusCode::CREATED,
        "a code sent anyway is fine"
    );
    invite.auth.set_registration(Registration::Closed).await.unwrap();
    invite
        .public("POST", "/v1/account/register", register_body("g@example.com", 7, 7))
        .await
        .expect(403, "registration_closed");
    invite.auth.set_registration(Registration::Invite).await.unwrap();
    let mut body = register_body("g@example.com", 7, 7);
    body["invite"] = json!("  ");
    invite.public("POST", "/v1/account/register", body).await.expect(403, "invalid_invite");
    let mut body = register_body("g@example.com", 7, 7);
    body["invite"] = json!(spare);
    assert_eq!(
        invite.public("POST", "/v1/account/register", body).await.status,
        StatusCode::CREATED,
        "open sign-up did not use up the code"
    );
    // (the storage is shared with the next server, whose settings say open)
    invite.auth.set_registration(Registration::Open).await.unwrap();
    // email verification
    let verify = Srv::with(s, |c| c.email_verification = true).await;
    let r =
        verify.public("POST", "/v1/account/register", register_body("e@example.com", 5, 5)).await;
    assert_eq!(
        (r.status, r.json.clone()),
        (StatusCode::ACCEPTED, json!({ "verification": "sent" }))
    );
    verify.login_raw("e@example.com", 5, 5).await.expect(403, "email_unverified");
    let token = verify.mail.last_token("e@example.com");
    let r = verify.call("GET", &format!("/v1/account/verify?token={token}"), &[], None).await;
    assert_eq!(r.status, StatusCode::OK);
    verify.login_raw("e@example.com", 5, 5).await.ok();
}

/// PROTOCOL §5.6–§5.9, §6: password change, recovery, reset → account_reset, delete, device revoke.
async fn account_lifecycle<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let a = srv.register("a@example.com", 1, 1).await;
    let b = srv.login("a@example.com", 1, 2).await;
    // devices + name
    let r = srv
        .authed(&a, "PUT", "/v1/devices/self", Some(json!({ "name_enc": "ZW5jcnlwdGVk" })))
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let list = srv.authed(&b, "GET", "/v1/devices", None).await.ok().json;
    let devs = list["devices"].as_array().unwrap();
    assert_eq!(devs.len(), 2);
    assert_eq!(
        (devs[0]["id"].as_str(), devs[0]["current"].as_bool(), devs[0]["name_enc"].as_str()),
        (Some(device_id(1).as_str()), Some(false), Some("ZW5jcnlwdGVk"))
    );
    assert_eq!(
        (devs[1]["current"].as_bool(), devs[1]["platform"].as_str(), devs[1]["name_enc"].clone()),
        (Some(true), Some("windows"), Value::Null)
    );
    // password change with logout_others
    let change = |current: u8, new: u8| json!({ "auth_key": key(current), "new": { "auth_key": key(new), "kdf": kdf(new), "wrapped_root_key": b64u(&[new; 73]) }, "logout_others": true });
    srv.authed(&a, "POST", "/v1/account/password", Some(change(9, 2)))
        .await
        .expect(401, "invalid_credentials");
    let r = srv.authed(&a, "POST", "/v1/account/password", Some(change(1, 2))).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    srv.info(&a).await;
    srv.authed(&b, "GET", "/v1/info/collections", None).await.expect(401, "reauth_required");
    srv.login_raw("a@example.com", 1, 2).await.expect(401, "invalid_credentials");
    let b = srv.login("a@example.com", 2, 2).await;
    let pre = srv
        .public("POST", "/v1/account/prelogin", json!({ "email": "a@example.com" }))
        .await
        .ok()
        .json;
    assert_eq!(pre["kdf"], kdf(2));
    // recovery: regenerate, begin, finish on a new device c
    let regen = json!({ "auth_key": key(2), "recovery": recovery(7) });
    assert_eq!(
        srv.authed(&a, "POST", "/v1/account/recovery", Some(regen)).await.status,
        StatusCode::NO_CONTENT
    );
    let begin = |verifier: String| json!({ "email": "a@example.com", "verifier": verifier });
    srv.public(
        "POST",
        "/v1/account/recover/begin",
        begin(recovery(1)["verifier"].as_str().unwrap().into()),
    )
    .await
    .expect(401, "invalid_credentials");
    srv.public(
        "POST",
        "/v1/account/recover/begin",
        json!({ "email": "x@example.com", "verifier": key(3) }),
    )
    .await
    .expect(401, "invalid_credentials");
    let started = srv
        .public(
            "POST",
            "/v1/account/recover/begin",
            begin(recovery(7)["verifier"].as_str().unwrap().into()),
        )
        .await
        .ok()
        .json;
    assert_eq!(started["wrapped_root_key"], recovery(7)["wrapped_root_key"]);
    let finish = json!({
        "recovery_token": started["recovery_token"],
        "new": { "auth_key": key(3), "kdf": kdf(3), "wrapped_root_key": b64u(&[3; 73]) },
        "recovery": recovery(8),
        "device": { "id": device_id(3), "platform": "mac" }
    });
    let done = srv.public("POST", "/v1/account/recover/finish", finish.clone()).await.ok().json;
    let c = srv.session(&done, 3);
    srv.public("POST", "/v1/account/recover/finish", finish).await.expect(401, "invalid_token");
    for d in [&a, &b] {
        srv.authed(d, "GET", "/v1/info/collections", None).await.expect(401, "reauth_required");
    }
    srv.info(&c).await;
    // revoke b
    let b = srv.login("a@example.com", 3, 2).await;
    srv.authed(&c, "DELETE", &format!("/v1/devices/{}", device_id(3)), None)
        .await
        .expect(400, "bad_request");
    srv.authed(&c, "DELETE", &format!("/v1/devices/{}", device_id(42)), None)
        .await
        .expect(404, "not_found");
    assert_eq!(
        srv.authed(&c, "DELETE", &format!("/v1/devices/{}", device_id(2)), None).await.status,
        StatusCode::NO_CONTENT
    );
    srv.authed(&b, "GET", "/v1/info/collections", None).await.expect(401, "device_revoked");
    srv.refresh_raw(&b.refresh).await.expect(401, "device_revoked");
    srv.login_raw("a@example.com", 3, 2).await.expect(401, "device_revoked");
    let list = srv.authed(&c, "GET", "/v1/devices", None).await.ok().json;
    assert!(list["devices"].as_array().unwrap().iter().all(|d| d["id"] != device_id(2).as_str()));
    // reset (no recovery key): data gone, new sync_id, other devices → account_reset
    srv.post(&c, "bookmarks", 0, "c.1", vec![rec("x", "AAAA")]).await.ok();
    let old_sync = srv.info(&c).await["sync_id"].clone();
    assert_eq!(
        srv.public("POST", "/v1/account/reset/begin", json!({ "email": "nobody@example.com" }))
            .await
            .status,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        srv.public("POST", "/v1/account/reset/begin", json!({ "email": "a@example.com" }))
            .await
            .status,
        StatusCode::ACCEPTED
    );
    let mailed = srv.mail.last_token("a@example.com");
    let admin = srv.auth.admin_reset_token("A@example.com").await.unwrap();
    assert_ne!(mailed, admin);
    let reset = |token: &str| {
        json!({
            "reset_token": token, "auth_key": key(4), "kdf": kdf(4), "wrapped_root_key": b64u(&[4; 73]),
            "recovery": recovery(4), "device": { "id": device_id(4), "platform": "linux" }
        })
    };
    srv.public("POST", "/v1/account/reset/finish", reset("bogus"))
        .await
        .expect(401, "invalid_token");
    let done = srv.public("POST", "/v1/account/reset/finish", reset(&admin)).await.ok().json;
    let d = srv.session(&done, 4);
    assert_ne!(done["sync_id"], old_sync);
    srv.authed(&c, "GET", "/v1/info/collections", None).await.expect(401, "account_reset");
    srv.refresh_raw(&c.refresh).await.expect(401, "account_reset");
    let info = srv.info(&d).await;
    assert_eq!(
        (info["collections"].clone(), info["sync_id"].clone()),
        (json!({}), done["sync_id"].clone())
    );
    let list = srv.authed(&d, "GET", "/v1/devices", None).await.ok().json;
    assert_eq!(list["devices"].as_array().unwrap().len(), 1);
    srv.public("POST", "/v1/account/reset/finish", reset(&mailed))
        .await
        .expect(401, "invalid_token");
    // c can come back by logging in with the new password
    let c = srv.login("a@example.com", 4, 3).await;
    srv.info(&c).await;
    // delete
    srv.authed(&d, "DELETE", "/v1/account", Some(json!({ "auth_key": key(9) })))
        .await
        .expect(401, "invalid_credentials");
    assert_eq!(
        srv.authed(&d, "DELETE", "/v1/account", Some(json!({ "auth_key": key(4) }))).await.status,
        StatusCode::NO_CONTENT
    );
    srv.authed(&d, "GET", "/v1/info/collections", None).await.expect(401, "invalid_token");
    srv.login_raw("a@example.com", 4, 4).await.expect(401, "invalid_credentials");
    let mut tx = srv.storage.read().await.unwrap();
    assert!(tx.list_users().await.unwrap().is_empty());
    assert!(tx.list_tokens(1).await.unwrap().is_empty());
}

/// Simulator finding K1 (seed 25 × 2 devices, shrunk to 3 actions:
/// `ResetAccount{1}`, `Edit{1, prefs, Update}`, `ChangePassword{1, logout_others}`):
/// a password change that logs out the other devices after an account reset
/// must leave the other device at `account_reset` (PROTOCOL §4, §5.8) — not
/// `device_revoked`, which would make its client delete the profile.
async fn reset_then_logout_others_stays_account_reset<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let dev1 = srv.register("k1@example.com", 1, 1).await;
    let dev0 = srv.login("k1@example.com", 1, 2).await;
    srv.post(&dev0, "prefs", 0, "d0.1", vec![rec("p", "AAAA")]).await.ok();
    let seq = srv.last_seq(&dev1, "prefs").await;
    srv.post(&dev1, "prefs", seq, "d1.1", vec![rec("p", "BBBB")]).await.ok();
    // 1. ResetAccount { device: 1 }
    let token = srv.auth.admin_reset_token("k1@example.com").await.unwrap();
    let body = json!({
        "reset_token": token, "auth_key": key(2), "kdf": kdf(2), "wrapped_root_key": b64u(&[2; 73]),
        "recovery": recovery(2), "device": { "id": device_id(1), "platform": "linux" }
    });
    let done = srv.public("POST", "/v1/account/reset/finish", body).await.ok().json;
    let dev1 = srv.session(&done, 1);
    // 2. Edit { device: 1, collection: prefs, op: Update } (the refill upload)
    srv.post(&dev1, "prefs", 0, "d1.2", vec![rec("p", "CCCC")]).await.ok();
    // 3. ChangePassword { device: 1, logout_others: true }
    let change = json!({ "auth_key": key(2), "new": { "auth_key": key(3), "kdf": kdf(3), "wrapped_root_key": b64u(&[3; 73]) }, "logout_others": true });
    let r = srv.authed(&dev1, "POST", "/v1/account/password", Some(change)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    srv.authed(&dev0, "GET", "/v1/info/collections", None).await.expect(401, "account_reset");
    srv.refresh_raw(&dev0.refresh).await.expect(401, "account_reset");
    srv.info(&dev1).await;
    // "refill from this device": a new login continues device 0 on the new sync_id
    let dev0 = srv.login("k1@example.com", 3, 2).await;
    assert_eq!(srv.info(&dev0).await["sync_id"], done["sync_id"]);
    let seq = srv.last_seq(&dev0, "prefs").await;
    srv.post(&dev0, "prefs", seq, "d0.2", vec![rec("p", "DDDD")]).await.ok();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEvent {
    /// The actor resets the account (PROTOCOL §5.8).
    Reset,
    /// The actor changes the password with `logout_others` (§5.6).
    Password,
    /// The actor uses the recovery key (§5.7).
    Recovery,
    /// The actor revokes the observing device (§6).
    Revoke,
}

/// Every ordered selection of the four events: 1 + 4 + 12 + 24 + 24 = 65.
fn session_event_orders() -> Vec<Vec<SessionEvent>> {
    fn go(prefix: &mut Vec<SessionEvent>, out: &mut Vec<Vec<SessionEvent>>) {
        out.push(prefix.clone());
        for e in [
            SessionEvent::Reset,
            SessionEvent::Password,
            SessionEvent::Recovery,
            SessionEvent::Revoke,
        ] {
            if !prefix.contains(&e) {
                prefix.push(e);
                go(prefix, out);
                prefix.pop();
            }
        }
    }
    let mut out = Vec::new();
    go(&mut Vec::new(), &mut out);
    out
}

/// PROTOCOL §4 (401 codes), §5.6–§5.8, §6: an observing device that sleeps
/// through any order of reset / password change (logout others) / recovery /
/// revoke gets the strongest pending reason — `device_revoked` (it was
/// revoked before any reset) > `account_reset` > `reauth_required` — on its
/// access and its refresh token; a new login is refused only when revoked.
/// A revoke after a reset finds no device row (404): the reset already
/// signed the device out.
async fn session_codes_in_every_order<S: Storage>(s: S) {
    let srv = Srv::new(s).await;
    let orders = session_event_orders();
    assert_eq!(orders.len(), 65);
    for (i, order) in orders.iter().enumerate() {
        srv.clock.advance(60 * SEC); // per-IP rate-limit buckets full again
        let email = format!("o{i}@example.com");
        let (mut pw, mut rs) = (1u8, 1u8); // current password / recovery seeds
        let mut actor = srv.register(&email, pw, 1).await;
        let observer = srv.login(&email, pw, 2).await;
        let (mut revoked, mut reset, mut reauth) = (false, false, false);
        for ev in order {
            match ev {
                SessionEvent::Reset => {
                    let token = srv.auth.admin_reset_token(&email).await.unwrap();
                    (pw, rs) = (pw + 1, rs + 1);
                    let body = json!({
                        "reset_token": token, "auth_key": key(pw), "kdf": kdf(pw),
                        "wrapped_root_key": b64u(&[pw; 73]), "recovery": recovery(rs),
                        "device": { "id": device_id(1), "platform": "linux" }
                    });
                    let r = srv.public("POST", "/v1/account/reset/finish", body).await.ok();
                    actor = srv.session(&r.json, 1);
                    reset = true;
                }
                SessionEvent::Password => {
                    let n = pw + 1;
                    let body = json!({
                        "auth_key": key(pw),
                        "new": { "auth_key": key(n), "kdf": kdf(n), "wrapped_root_key": b64u(&[n; 73]) },
                        "logout_others": true
                    });
                    let r = srv.authed(&actor, "POST", "/v1/account/password", Some(body)).await;
                    assert_eq!(r.status, StatusCode::NO_CONTENT, "{order:?}: {}", r.json);
                    pw = n;
                    reauth = true;
                }
                SessionEvent::Recovery => {
                    let begin = json!({ "email": email, "verifier": recovery(rs)["verifier"] });
                    let r = srv.public("POST", "/v1/account/recover/begin", begin).await.ok();
                    (pw, rs) = (pw + 1, rs + 1);
                    let finish = json!({
                        "recovery_token": r.json["recovery_token"],
                        "new": { "auth_key": key(pw), "kdf": kdf(pw), "wrapped_root_key": b64u(&[pw; 73]) },
                        "recovery": recovery(rs),
                        "device": { "id": device_id(1), "platform": "linux" }
                    });
                    let r = srv.public("POST", "/v1/account/recover/finish", finish).await.ok();
                    actor = srv.session(&r.json, 1);
                    reauth = true;
                }
                SessionEvent::Revoke => {
                    let path = format!("/v1/devices/{}", device_id(2));
                    let r = srv.authed(&actor, "DELETE", &path, None).await;
                    let want = if reset { 404 } else { 204 };
                    assert_eq!(r.status.as_u16(), want, "{order:?}: {}", r.json);
                    revoked |= !reset;
                }
            }
        }
        let want = match (revoked, reset, reauth) {
            (true, _, _) => Some("device_revoked"),
            (false, true, _) => Some("account_reset"),
            (false, false, true) => Some("reauth_required"),
            (false, false, false) => None,
        };
        let access = srv.authed(&observer, "GET", "/v1/info/collections", None).await;
        let refresh = srv.refresh_raw(&observer.refresh).await;
        for (what, r) in [("access", &access), ("refresh", &refresh)] {
            match want {
                Some(code) => assert_eq!(
                    (r.status.as_u16(), r.code()),
                    (401, code),
                    "{order:?}: {what} token: {}",
                    r.json
                ),
                None => assert!(r.status.is_success(), "{order:?}: {what} token: {}", r.json),
            }
        }
        srv.info(&actor).await;
        let login = srv.login_raw(&email, pw, 2).await;
        let (status, code) = (login.status.as_u16(), login.code().to_string());
        if revoked {
            assert_eq!((status, code.as_str()), (401, "device_revoked"), "{order:?}: login");
        } else {
            assert_eq!(status, 200, "{order:?}: login: {}", login.json);
        }
    }
}

/// PROTOCOL §10: 413 limits and 507 quota (tombstones and shrinking writes always allowed).
async fn limits_and_quota<S: Storage>(s: S) {
    let srv = Srv::with(s, |c| c.limits.quota_bytes = 1000).await;
    let a = srv.register("a@example.com", 1, 1).await;
    let many: Vec<Value> = (0..101).map(|i| rec(&format!("r{i}"), "AA")).collect();
    let r = srv.post(&a, "bookmarks", 0, "a.1", many).await;
    assert_eq!(r.expect(413, "too_many_records").json["limit"], 100);
    let r = srv.post(&a, "bookmarks", 0, "a.1", vec![rec("big", &"A".repeat(262_145))]).await;
    let r = r.expect(413, "record_too_large");
    assert_eq!(
        (r.json["field"].as_str(), r.json["limit"].as_u64()),
        (Some("records[0].payload"), Some(262_144))
    );
    let huge = vec![b' '; 2 * 1024 * 1024 + 1];
    let bearer = format!("Bearer {}", a.access);
    let h = [
        ("Sara-Sync-Protocol", "1"),
        ("Authorization", bearer.as_str()),
        ("Sara-Client", a.client.as_str()),
        ("Sara-If-Unmodified-Since-Seq", "0"),
        ("Sara-Upload-Id", "a.1"),
    ];
    let r = srv.raw("POST", "/v1/storage/bookmarks", &h, Some(huge)).await;
    assert_eq!(r.expect(413, "request_too_large").json["limit"], 2_097_152);
    // quota 1000 bytes
    srv.post(&a, "bookmarks", 0, "a.2", vec![rec("x", &"A".repeat(600))]).await.ok();
    let r = srv.post(&a, "prefs", 0, "a.3", vec![rec("y", &"A".repeat(500))]).await;
    let r = r.expect(507, "quota_exceeded");
    assert_eq!(
        (r.json["quota_bytes"].as_u64(), r.json["used_bytes"].as_u64()),
        (Some(1000), Some(600))
    );
    // growing within the quota is fine, shrinking always is
    srv.post(&a, "bookmarks", 1, "a.4", vec![rec("x", &"A".repeat(900))]).await.ok();
    srv.post(&a, "bookmarks", 2, "a.5", vec![rec("x", &"A".repeat(1001))])
        .await
        .expect(507, "quota_exceeded");
    srv.post(&a, "bookmarks", 2, "a.6", vec![rec("x", &"A".repeat(800))]).await.ok();
    srv.post(&a, "bookmarks", 3, "a.7", vec![tomb("x")]).await.ok();
    let info = srv.info(&a).await;
    assert_eq!(info["quota"], json!({ "used_bytes": 0, "quota_bytes": 1000 }));
    srv.post(&a, "prefs", 0, "a.8", vec![rec("y", &"A".repeat(1000))]).await.ok();
    srv.check_counts(1).await;
}

// --- backends -------------------------------------------------------------------

macro_rules! suite {
    ($($name:ident),* $(,)?) => {
        mod mem {
            $(#[tokio::test] async fn $name() { super::$name(super::MemStorage::new()).await })*
        }
        mod sqlite {
            $(#[tokio::test] async fn $name() {
                super::$name(super::SqliteStorage::open("sqlite::memory:").await.unwrap()).await
            })*
        }
    };
}

suite!(
    protocol_and_write_headers,
    upload_replay_precondition_and_mismatch,
    paging_complete_through_and_cursor_too_old,
    batches,
    schema_upgrade_and_426,
    retention_rules,
    sessions,
    account_lifecycle,
    reset_then_logout_others_stays_account_reset,
    session_codes_in_every_order,
    limits_and_quota,
);

// --- skeleton test (MemBackend, the simulator's backend) ---------------------------

fn app() -> axum::Router {
    let config = ServerConfig::dev("/nonexistent".into(), "127.0.0.1:0".parse().unwrap());
    let shared = Shared::<MemBackend>::new(
        MemStorage::new(),
        ManualClock::new(0),
        FastHasher,
        sara_sync_server::auth::LogMailer,
        config,
    );
    router(AppState::new(shared))
}

#[tokio::test]
async fn discovery_and_healthz() {
    let resp = app()
        .oneshot(Request::get("/.well-known/sara-sync").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let wk: WellKnown = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wk.service, "sara-sync");
    assert!(wk.protocol.contains(1));
    assert_eq!(wk.limits.max_request_records, 100);

    let resp = app().oneshot(Request::get("/healthz").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

// --- real socket: the binary ------------------------------------------------------

fn http(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (u16, Value) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    let body = body.map(|b| serde_json::to_vec(b).unwrap()).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Content-Type: application/json\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    stream.write_all(&body).unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[test]
fn real_socket_smoke() {
    use std::io::BufRead;
    let bin = env!("CARGO_BIN_EXE_sara-sync-server");
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("sara-sync-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut child = std::process::Command::new(bin)
        .args(["--dev", "--listen", "127.0.0.1:0", "--data"])
        .arg(&dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let addr = line.trim().strip_prefix("sara-sync-server listening on ").expect(&line).to_string();

    let (status, wk) = http(&addr, "GET", "/.well-known/sara-sync", &[], None);
    assert_eq!((status, wk["registration"].as_str()), (200, Some("open")));
    let health = std::process::Command::new(bin)
        .args(["healthcheck", "--url", &format!("http://{addr}/healthz")])
        .status()
        .unwrap();
    assert!(health.success());
    let (status, login) = http(
        &addr,
        "POST",
        "/v1/account/register",
        &[("Sara-Sync-Protocol", "1")],
        Some(&register_body("a@example.com", 1, 1)),
    );
    assert_eq!(status, 201, "{login}");
    let bearer = format!("Bearer {}", login["access_token"].as_str().unwrap());
    let client = SaraClient::current("0.10.0").to_header();
    let h = [
        ("Sara-Sync-Protocol", "1"),
        ("Authorization", bearer.as_str()),
        ("Sara-Client", client.as_str()),
        ("Sara-If-Unmodified-Since-Seq", "0"),
        ("Sara-Upload-Id", "smoke.1"),
    ];
    let (status, posted) = http(
        &addr,
        "POST",
        "/v1/storage/bookmarks",
        &h,
        Some(&json!({ "records": [rec("x", "AAAA")] })),
    );
    assert_eq!((status, posted), (200, json!({ "seq": 1, "replayed": false })));
    let (status, page) = http(&addr, "GET", "/v1/storage/bookmarks?since=0", &h[..3], None);
    assert_eq!((status, page["records"][0]["payload"].as_str()), (200, Some("AAAA")));

    // graceful shutdown on SIGTERM
    let killed = std::process::Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let exit = child.wait().unwrap();
    assert!(exit.success(), "{exit:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
