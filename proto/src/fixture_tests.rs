// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Golden fixtures (`sync/proto/testdata/*.json` = the PROTOCOL.md examples)
//! and the payload unknown-field rule (PROTOCOL §11).

use crate::account::*;
use crate::devices::*;
use crate::discovery::*;
use crate::error::{details, ApiError, ErrorCode};
use crate::payload::{self, AnyPayload, PayloadError};
use crate::storage::*;
use crate::Collection;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

macro_rules! fixtures {
    ($($name:literal),* $(,)?) => {
        const FIXTURES: &[(&str, &str)] = &[$(($name, include_str!(concat!("../testdata/", $name))),)*];
    };
}

fixtures! {
    "well-known.json",
    "error.json",
    "error-details.json",
    "prelogin-request.json",
    "prelogin-response.json",
    "register-request.json",
    "register-accepted.json",
    "login-request.json",
    "login-response.json",
    "refresh-request.json",
    "refresh-response.json",
    "password-change-request.json",
    "recovery-regen-request.json",
    "recover-begin-request.json",
    "recover-begin-response.json",
    "recover-finish-request.json",
    "reset-begin-request.json",
    "reset-finish-request.json",
    "delete-account-request.json",
    "device-list.json",
    "set-device-name.json",
    "wire-record.json",
    "payloads.json",
    "info-collections.json",
    "get-page.json",
    "post-body.json",
    "post-result.json",
    "post-result-replayed.json",
    "batch-started.json",
    "batch-appended.json",
    "schema-upgrade.json",
    "schema-upgraded.json",
}

fn fixture(name: &str) -> &'static str {
    FIXTURES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t).unwrap_or_else(|| panic!("{name}"))
}

/// Parses the fixture as `T`, writes it back, and requires the same JSON
/// value (no field lost, renamed, added or defaulted differently).
fn round_trip<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let value: Value =
        serde_json::from_str(fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let typed: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(back, value, "{name} does not round-trip");
    typed
}

fn check_fixture(name: &str) {
    match name {
        "well-known.json" => {
            let wk: WellKnown = round_trip(name);
            assert_eq!(wk.service, SERVICE);
            assert!(wk.protocol.contains(crate::PROTOCOL_VERSION));
            assert_eq!(wk.registration, Registration::Invite);
            assert_eq!(wk.limits, Limits::default(), "PROTOCOL §2 example = Limits::default()");
        }
        "error.json" => {
            let e: ApiError = round_trip(name);
            assert_eq!(e.error, ErrorCode::PreconditionFailed);
            assert_eq!(e.status(), 412);
            assert_eq!(e.last_seq(), Some(815));
        }
        "error-details.json" => {
            let all: Vec<ApiError> = round_trip(name);
            assert_eq!(all.len(), 7);
            assert_eq!(all[0].detail_str(details::FIELD), Some("records[1].payload"));
            assert_eq!(all[1].detail_str(details::HEADER), Some("Sara-Upload-Id"));
            assert_eq!(all[2].detail_u64(details::LIMIT), Some(100));
            assert_eq!(all[4].detail_u64(details::REQUIRED), Some(2));
            assert!(all[5].details[details::DEVICES].is_array());
            assert_eq!(all[6].detail_u64(details::QUOTA_BYTES), Some(1 << 30));
        }
        "prelogin-request.json" => drop(round_trip::<PreloginRequest>(name)),
        "prelogin-response.json" => {
            let r: PreloginResponse = round_trip(name);
            assert_eq!(r.kdf.n, KdfParams::DEFAULT_N);
        }
        "register-request.json" => {
            let r: RegisterRequest = round_trip(name);
            assert_eq!(r.invite.as_deref(), Some("ABCD-EFGH"));
            assert!(crate::ids::is_uuid(&r.device.id));
        }
        "register-accepted.json" => drop(round_trip::<RegisterAccepted>(name)),
        "login-request.json" => {
            let r: LoginRequest = round_trip(name);
            assert_eq!(r.device.platform, Platform::Windows);
        }
        "login-response.json" => {
            let r: LoginResponse = round_trip(name);
            assert_eq!((r.access_expires_in, r.refresh_expires_in), (900, 90 * 86_400));
        }
        "refresh-request.json" => drop(round_trip::<RefreshRequest>(name)),
        "refresh-response.json" => drop(round_trip::<RefreshResponse>(name)),
        "password-change-request.json" => {
            let r: PasswordChangeRequest = round_trip(name);
            assert!(!r.logout_others);
        }
        "recovery-regen-request.json" => drop(round_trip::<RecoveryRegenRequest>(name)),
        "recover-begin-request.json" => drop(round_trip::<RecoverBeginRequest>(name)),
        "recover-begin-response.json" => drop(round_trip::<RecoverBeginResponse>(name)),
        "recover-finish-request.json" => {
            let r: RecoverFinishRequest = round_trip(name);
            assert_eq!(r.device.platform, Platform::Mac);
        }
        "reset-begin-request.json" => drop(round_trip::<ResetBeginRequest>(name)),
        "reset-finish-request.json" => drop(round_trip::<ResetFinishRequest>(name)),
        "delete-account-request.json" => drop(round_trip::<DeleteAccountRequest>(name)),
        "device-list.json" => {
            let l: DeviceList = round_trip(name);
            assert_eq!(l.devices.iter().filter(|d| d.current).count(), 1);
            assert!(l.devices.iter().all(|d| crate::ids::is_uuid(&d.id)));
            assert_eq!(l.devices[1].name_enc, None);
        }
        "set-device-name.json" => drop(round_trip::<SetDeviceName>(name)),
        "wire-record.json" => {
            let r: WireRecord = round_trip(name);
            assert!(!r.deleted && r.payload.is_some());
        }
        "payloads.json" => {
            let all: Vec<AnyPayload> = round_trip(name);
            let mut kinds: Vec<String> = Vec::new();
            for p in &all {
                let v = p.to_value();
                kinds.push(payload::payload_kind(&v).unwrap_or_default().to_string());
                assert_eq!(payload::payload_v(&v), Some(payload::V1));
                assert_eq!(AnyPayload::decode(p.collection(), &v).as_ref(), Ok(p));
                assert_eq!(p.natural_key().is_some(), p.collection().has_natural_keys());
            }
            for c in Collection::ALL {
                for k in payload::kinds_of(c) {
                    assert!(
                        kinds.iter().any(|x| x == k),
                        "payloads.json has no example of {c}/{k}"
                    );
                }
            }
        }
        "info-collections.json" => {
            let i: InfoCollections = round_trip(name);
            assert_eq!(i.collections["bookmarks"].last_seq, 812);
        }
        "get-page.json" => {
            let p: GetPage = round_trip(name);
            assert!(p.more && p.next.is_some());
            assert!(p.records[1].deleted && p.records[1].payload.is_none());
            assert!(p.complete_through < p.records.last().map_or(0, |r| r.seq));
        }
        "post-body.json" => {
            let b: PostBody = round_trip(name);
            assert_eq!(b.validate(&Limits::default(), false), Ok(()));
            assert_eq!(b.records[0].ttl_secs, Collection::History.ttl_secs());
            assert!(b.records[1].deleted);
        }
        "post-result.json" => assert!(!round_trip::<PostResult>(name).replayed),
        "post-result-replayed.json" => assert!(round_trip::<PostResult>(name).replayed),
        "batch-started.json" => drop(round_trip::<BatchStarted>(name)),
        "batch-appended.json" => drop(round_trip::<BatchAppended>(name)),
        "schema-upgrade.json" => drop(round_trip::<SchemaUpgrade>(name)),
        "schema-upgraded.json" => drop(round_trip::<SchemaUpgraded>(name)),
        other => panic!("fixture {other} has no type in check_fixture"),
    }
}

/// `(file, type, body)` of every `<!-- fixture: … -->` block in the doc.
fn doc_blocks(doc: &str) -> Vec<(String, String, String)> {
    let lines: Vec<&str> = doc.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(rest) =
            lines[i].strip_prefix("<!-- fixture: ").and_then(|r| r.strip_suffix(" -->"))
        {
            let (file, ty) =
                rest.split_once(" = ").unwrap_or_else(|| panic!("PROTOCOL.md:{}: bad mark", i + 1));
            assert_eq!(lines.get(i + 1), Some(&"```json"), "PROTOCOL.md:{}", i + 1);
            let end = (i + 2..lines.len()).find(|j| lines[*j] == "```").expect("closing fence");
            out.push((file.to_string(), ty.to_string(), lines[i + 2..end].join("\n") + "\n"));
            i = end;
        } else {
            assert_ne!(
                lines[i],
                "```json",
                "PROTOCOL.md:{}: json block without a fixture mark",
                i + 1
            );
        }
        i += 1;
    }
    out
}

#[test]
fn protocol_examples_round_trip() {
    for (name, _) in FIXTURES {
        check_fixture(name);
    }
    // The examples in the doc are the fixtures, verbatim. The doc is only
    // reachable under cargo; a GN test run checks the round trips above.
    let Some(dir) = option_env!("CARGO_MANIFEST_DIR") else { return };
    let path = std::path::Path::new(dir).join("../../docs/sync/PROTOCOL.md");
    let Ok(doc) = std::fs::read_to_string(&path) else { return };
    let blocks = doc_blocks(&doc);
    for (file, ty, body) in &blocks {
        assert_eq!(
            fixture(file),
            body.as_str(),
            "testdata/{file} differs from its PROTOCOL.md example ({ty}); run sync/proto/testdata/extract_fixtures.py"
        );
    }
    let mut in_doc: Vec<&str> = blocks.iter().map(|(f, _, _)| f.as_str()).collect();
    in_doc.sort_unstable();
    let mut listed: Vec<&str> = FIXTURES.iter().map(|(n, _)| *n).collect();
    listed.sort_unstable();
    assert_eq!(in_doc, listed, "PROTOCOL.md examples and FIXTURES must list the same files");
}

/// Adds unknown fields at every object level a client rewrites.
fn with_future_fields(mut v: Value) -> Value {
    let future = json!({ "nested": [1, "two", { "three": null }], "flag": true });
    if let Value::Object(m) = &mut v {
        m.insert("x_future".into(), future.clone());
        m.insert("x_number".into(), json!(9_007_199_254_740_991_u64));
        if let Some(Value::Object(s)) = m.get_mut("superseded") {
            s.insert("x_future".into(), future.clone());
        }
        if let Some(Value::Array(ws)) = m.get_mut("windows") {
            for w in ws {
                if let Value::Object(wm) = w {
                    wm.insert("x_window".into(), future.clone());
                    if let Some(Value::Array(tabs)) = wm.get_mut("tabs") {
                        for t in tabs {
                            if let Value::Object(tm) = t {
                                tm.insert("x_tab".into(), future.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    v
}

#[test]
fn payload_unknown_fields_survive() {
    let samples: Vec<Value> = serde_json::from_str(fixture("payloads.json")).unwrap();
    for sample in samples {
        let input = with_future_fields(sample);
        let c = payload::collection_of_kind(payload::payload_kind(&input).unwrap()).unwrap();
        let decoded = AnyPayload::decode(c, &input).unwrap_or_else(|e| panic!("{input}: {e}"));
        assert_eq!(decoded.to_value(), input, "unknown fields lost for {c}");
        // And through the concrete type, as the merge code uses it.
        let text = serde_json::to_string(&decoded).unwrap();
        let again: AnyPayload = serde_json::from_str(&text).unwrap();
        assert_eq!(again, decoded);
    }
}

#[test]
fn payload_decode_rejects_and_preserves() {
    let b = json!({ "v": 1, "kind": "url", "parent": "bar", "order": "V", "title": "T", "url": "https://example.com/" });
    assert!(matches!(AnyPayload::decode(Collection::Bookmarks, &b), Ok(AnyPayload::Bookmark(_))));
    // A newer v or an unknown kind is "from the future": keep it verbatim.
    let mut v2 = b.clone();
    v2["v"] = json!(2);
    let e = AnyPayload::decode(Collection::Bookmarks, &v2).unwrap_err();
    assert_eq!(e, PayloadError::UnknownV(2));
    assert!(e.is_from_the_future());
    let mut kind = b.clone();
    kind["kind"] = json!("separator");
    assert!(AnyPayload::decode(Collection::Bookmarks, &kind).unwrap_err().is_from_the_future());
    // The kind of another collection is not accepted here.
    assert_eq!(
        AnyPayload::decode(Collection::Spaces, &b),
        Err(PayloadError::UnknownKind("url".into()))
    );
    for (bad, err) in [
        (json!([1]), PayloadError::NotAnObject),
        (json!({ "kind": "url" }), PayloadError::BadV),
        (json!({ "v": 0, "kind": "url" }), PayloadError::BadV),
        (json!({ "v": "1", "kind": "url" }), PayloadError::BadV),
        (json!({ "v": 1 }), PayloadError::MissingKind),
    ] {
        assert_eq!(AnyPayload::decode(Collection::Bookmarks, &bad), Err(err), "{bad}");
    }
    let missing = json!({ "v": 1, "kind": "url", "order": "V", "title": "T" });
    let e = AnyPayload::decode(Collection::Bookmarks, &missing).unwrap_err();
    assert!(matches!(e, PayloadError::Malformed(_)) && !e.is_from_the_future(), "{e}");
    // A folder writes no `url` key at all.
    let folder = json!({ "v": 1, "kind": "folder", "parent": "bar", "order": "V", "title": "F", "added_us": 0 });
    assert_eq!(AnyPayload::decode(Collection::Bookmarks, &folder).unwrap().to_value(), folder);
    assert!(serde_json::from_value::<AnyPayload>(json!({ "v": 1, "kind": "nope" })).is_err());
}

#[test]
fn kdf_params_acceptance() {
    let ok = KdfParams::new_default("AAAAAAAAAAAAAAAAAAAAAA".into());
    assert!(ok.is_acceptable());
    assert_eq!(ok.memory_bytes(), 128 << 20);
    let with = |f: &dyn Fn(&mut KdfParams)| {
        let mut k = ok.clone();
        f(&mut k);
        k.is_acceptable()
    };
    assert!(with(&|k| k.n = KdfParams::MIN_N));
    assert!(!with(&|k| k.n = KdfParams::MIN_N / 2));
    assert!(!with(&|k| k.n = 131_071));
    assert!(with(&|k| k.n = KdfParams::MAX_N));
    assert!(!with(&|k| k.n = KdfParams::MAX_N * 2));
    assert!(!with(&|k| k.r = 7));
    assert!(with(&|k| k.r = 16));
    assert!(!with(&|k| {
        k.n = KdfParams::MAX_N;
        k.r = 16; // 2 GiB
    }));
    assert!(!with(&|k| k.r = 33));
    assert!(!with(&|k| k.p = 0));
    assert!(with(&|k| k.p = 16));
    assert!(!with(&|k| k.p = 17));
    assert!(!with(&|k| k.salt = "<b64u 16 B>".into()));
    assert!(!with(&|k| k.salt = "AAAAAAAAAAAAAAAAAAAAA".into()));
    assert!(!with(&|k| k.salt = "AAAAAAAAAAAAAAAAAAAAAA==".into()));
    // The simulator's fast profile is below the floor on purpose.
    assert!(!with(&|k| k.n = 1024));
    let parsed: KdfParams = serde_json::from_value(
        json!({"alg":"scrypt","n":131072,"r":8,"p":1,"salt":"AAAAAAAAAAAAAAAAAAAAAA"}),
    )
    .unwrap();
    assert!(parsed.is_acceptable());
    assert!(serde_json::from_value::<KdfParams>(
        json!({"alg":"argon2id","n":1,"r":1,"p":1,"salt":""})
    )
    .is_err());
    assert_eq!(normalize_email("  A@Example.COM \n"), "a@example.com");
}

#[test]
fn post_body_validation_follows_the_documented_order() {
    let limits = Limits::default();
    let live = |id: &str| OutRecord {
        id: id.into(),
        deleted: false,
        ttl_secs: None,
        payload: Some("p".into()),
    };
    let body = |records: Vec<OutRecord>| PostBody { records };
    let err = |b: PostBody, empty: bool| b.validate(&limits, empty).unwrap_err();

    assert_eq!(body(vec![]).validate(&limits, true), Ok(()));
    let e = err(body(vec![]), false);
    assert_eq!((e.error, e.detail_str(details::FIELD)), (ErrorCode::BadRequest, Some("records")));
    let many: Vec<OutRecord> = (0..101).map(|i| live(&format!("r{i}"))).collect();
    let e = err(body(many), false);
    assert_eq!((e.error, e.detail_u64(details::LIMIT)), (ErrorCode::TooManyRecords, Some(100)));
    let full: Vec<OutRecord> = (0..100).map(|i| live(&format!("r{i}"))).collect();
    assert_eq!(body(full).validate(&limits, false), Ok(()));
    let e = err(body(vec![live("ok"), live("a/b")]), false);
    assert_eq!(
        (e.error, e.detail_str(details::FIELD)),
        (ErrorCode::InvalidId, Some("records[1].id"))
    );
    let e = err(body(vec![live("a"), live("a")]), false);
    assert_eq!(
        (e.error, e.detail_str(details::FIELD)),
        (ErrorCode::BadRequest, Some("records[1].id"))
    );
    let tomb_with_payload = OutRecord { deleted: true, ..live("t") };
    let e = err(body(vec![tomb_with_payload]), false);
    assert_eq!(e.detail_str(details::FIELD), Some("records[0].payload"));
    let live_without = OutRecord { payload: None, ..live("l") };
    assert_eq!(err(body(vec![live_without]), false).error, ErrorCode::BadRequest);
    let tomb = OutRecord { deleted: true, payload: None, ..live("t") };
    assert_eq!(body(vec![tomb.clone()]).validate(&limits, false), Ok(()));
    let big = OutRecord { payload: Some("x".repeat(256 * 1024 + 1)), ..live("b") };
    let e = err(body(vec![tomb, big]), false);
    assert_eq!(e.error, ErrorCode::RecordTooLarge);
    assert_eq!(e.detail_u64(details::LIMIT), Some(262_144));
    let edge = OutRecord { payload: Some("x".repeat(256 * 1024)), ..live("b") };
    assert_eq!(body(vec![edge]).validate(&limits, false), Ok(()));

    assert_eq!(check_body_len(2 * 1024 * 1024, &limits), Ok(()));
    assert_eq!(
        check_body_len(2 * 1024 * 1024 + 1, &limits).unwrap_err().error,
        ErrorCode::RequestTooLarge
    );
    // Tombstones and defaults are omitted on the wire.
    let wire = serde_json::to_value(body(vec![
        OutRecord { deleted: true, payload: None, ..live("t") },
        live("l"),
    ]))
    .unwrap();
    assert_eq!(
        wire,
        json!({ "records": [{ "id": "t", "deleted": true }, { "id": "l", "payload": "p" }] })
    );
}

#[test]
fn query_helpers() {
    assert_eq!(GetQuery { since: 700, limit: None, page: None }.to_query(), "since=700");
    assert_eq!(
        GetQuery { since: 0, limit: Some(50), page: Some("p.1~x".into()) }.to_query(),
        "since=0&limit=50&page=p.1~x"
    );
    let limits = Limits::default();
    for (limit, eff) in
        [(None, 500), (Some(0), 500), (Some(1), 1), (Some(500), 500), (Some(501), 500)]
    {
        assert_eq!(GetQuery { since: 0, limit, page: None }.effective_limit(&limits), eff);
    }
    assert!(is_page_token("AbC-_.~9"));
    assert!(!is_page_token("a b") && !is_page_token("a&b") && !is_page_token(""));
    for (batch, commit) in
        [(None, false), (Some("start"), false), (Some("b1"), false), (Some("b1"), true)]
    {
        let p = BatchParam::from_query(batch, commit).unwrap();
        let q = p.to_query();
        let parsed_batch =
            q.as_deref().map(|q| q.split('&').next().unwrap().trim_start_matches("batch="));
        let parsed_commit = q.as_deref().is_some_and(|q| q.ends_with("&commit=true"));
        assert_eq!(BatchParam::from_query(parsed_batch, parsed_commit), Ok(p));
    }
    assert!(BatchParam::from_query(None, true).is_err());
    assert!(BatchParam::from_query(Some("start"), true).is_err());
}

#[test]
fn limits_default_fill_missing_fields() {
    let partial: Limits = serde_json::from_value(json!({ "max_page_records": 50 })).unwrap();
    assert_eq!(partial.max_page_records, 50);
    assert_eq!(partial.quota_bytes, Limits::default().quota_bytes);
    let wk: WellKnown = serde_json::from_value(json!({
        "service": "sara-sync", "protocol": { "min": 1, "max": 2 }, "server": "s", "registration": "open",
        "public_url": "https://sync.example.com", "limits": {}, "x_future": 1
    }))
    .unwrap();
    assert!(!wk.email_verification && wk.status_url.is_none());
    assert!(wk.protocol.contains(1) && wk.protocol.contains(2) && !wk.protocol.contains(3));
    assert_eq!(wk.limits, Limits::default());
}
