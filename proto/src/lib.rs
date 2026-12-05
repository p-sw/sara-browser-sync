// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Sara Sync Protocol v1 — wire and payload types (`docs/sync/PROTOCOL.md`).
//!
//! Shared by the client engine (built by GN inside Chromium: `serde` and
//! `serde_json` only) and the server. Frozen interface of M10 (M10-A §4.1):
//! change additively and log it in `INTERFACE-CHANGES.md`. Where this crate
//! and PROTOCOL.md disagree, fix the wrong one in the same commit.
//!
//! Every JSON example in PROTOCOL.md is a golden fixture in
//! `sync/proto/testdata/` and round-trips through these types (the tests in
//! `fixture_tests.rs`).

#![forbid(unsafe_code)]

pub mod error;
pub mod payload;
/// M11 (docs/milestones/M11.md J11): the recovery key's text form.
pub mod recovery_key;
mod wire;

#[cfg(test)]
mod fixture_tests;

pub use wire::{account, devices, discovery, storage};

use serde::{Deserialize, Serialize};

/// The protocol version this crate implements (`Sara-Sync-Protocol`).
pub const PROTOCOL_VERSION: u32 = 1;

/// Server-assigned, per-user, strictly increasing write number (PROTOCOL §0).
pub type Seq = u64;

/// Largest integer every JSON reader handles exactly (PROTOCOL §1).
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Header and path names (PROTOCOL §3).
pub mod headers {
    pub const PROTOCOL: &str = "Sara-Sync-Protocol";
    pub const CLIENT: &str = "Sara-Client";
    pub const AUTHORIZATION: &str = "Authorization";
    pub const IF_UNMODIFIED_SINCE_SEQ: &str = "Sara-If-Unmodified-Since-Seq";
    pub const UPLOAD_ID: &str = "Sara-Upload-Id";
    pub const RETRY_AFTER: &str = "Retry-After";
    pub const WELL_KNOWN_PATH: &str = "/.well-known/sara-sync";
}

/// The v1 collections, in sync order (PROTOCOL §8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collection {
    Meta,
    Spaces,
    Prefs,
    Bookmarks,
    Extensions,
    Passwords,
    History,
    HistoryDeletes,
    Tabs,
}

/// What "in the shadow but no longer on the server" means during a 410
/// reconcile (M10.md Y9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Absence {
    /// Another device deleted it: delete locally too.
    Deleted,
    /// The server's TTL expired it silently: keep the local data.
    Expired,
}

const DAY_SECS: u64 = 86_400;

impl Collection {
    /// Sync order (PHASE1 §4.12.3 + `history_deletes`).
    pub const ALL: [Collection; 9] = [
        Collection::Meta,
        Collection::Spaces,
        Collection::Prefs,
        Collection::Bookmarks,
        Collection::Extensions,
        Collection::Passwords,
        Collection::History,
        Collection::HistoryDeletes,
        Collection::Tabs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Collection::Meta => "meta",
            Collection::Spaces => "spaces",
            Collection::Prefs => "prefs",
            Collection::Bookmarks => "bookmarks",
            Collection::Extensions => "extensions",
            Collection::Passwords => "passwords",
            Collection::History => "history",
            Collection::HistoryDeletes => "history_deletes",
            Collection::Tabs => "tabs",
        }
    }

    pub fn parse(s: &str) -> Option<Collection> {
        Collection::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// Position in [`Collection::ALL`].
    pub fn index(self) -> usize {
        Collection::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }

    /// Record TTL the client sets on upload (PROTOCOL §8.1, M10.md Y13).
    pub fn ttl_secs(self) -> Option<u64> {
        match self {
            Collection::History => Some(90 * DAY_SECS),
            Collection::HistoryDeletes => Some(180 * DAY_SECS),
            Collection::Tabs => Some(14 * DAY_SECS),
            _ => None,
        }
    }

    pub fn absence(self) -> Absence {
        if self.ttl_secs().is_some() {
            Absence::Expired
        } else {
            Absence::Deleted
        }
    }

    /// Highest collection schema this build understands (all 1 in v1).
    pub fn schema(self) -> u32 {
        1
    }

    /// Whether record ids are HMACs of a natural key (PROTOCOL §7.2).
    pub fn has_natural_keys(self) -> bool {
        matches!(
            self,
            Collection::Prefs
                | Collection::Extensions
                | Collection::Passwords
                | Collection::History
        )
    }
}

impl std::fmt::Display for Collection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Collection {
    type Err = UnknownCollection;

    fn from_str(s: &str) -> Result<Collection, UnknownCollection> {
        Collection::parse(s).ok_or(UnknownCollection)
    }
}

/// `str::parse::<Collection>()` failed (PROTOCOL §8.1: 400 `invalid_collection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownCollection;

impl std::fmt::Display for UnknownCollection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a v1 collection")
    }
}

impl std::error::Error for UnknownCollection {}

/// Name and id rules (PROTOCOL §3, §5, §7.2, §8.1).
pub mod ids {
    pub const MAX_RECORD_ID_LEN: usize = 64;
    pub const MAX_UPLOAD_ID_LEN: usize = 80;
    pub const MAX_COLLECTION_NAME_LEN: usize = 32;
    /// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`
    pub const UUID_LEN: usize = 36;

    fn id_byte(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
    }

    /// `^[A-Za-z0-9_-]{1,64}$`
    pub fn is_record_id(s: &str) -> bool {
        !s.is_empty() && s.len() <= MAX_RECORD_ID_LEN && s.bytes().all(id_byte)
    }

    /// `^[a-z][a-z0-9_]{0,31}$`
    pub fn is_collection_name(s: &str) -> bool {
        let b = s.as_bytes();
        !b.is_empty()
            && b.len() <= MAX_COLLECTION_NAME_LEN
            && b[0].is_ascii_lowercase()
            && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
    }

    /// `^[A-Za-z0-9._-]{1,80}$`
    pub fn is_upload_id(s: &str) -> bool {
        !s.is_empty() && s.len() <= MAX_UPLOAD_ID_LEN && s.bytes().all(|b| id_byte(b) || b == b'.')
    }

    /// Lower-case hyphenated UUID text (`base::Uuid::AsLowercaseString()`):
    /// device ids, bookmark/space/entry/range record ids (PROTOCOL §7.2).
    /// The format is checked, not the version nibble.
    pub fn is_uuid(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() == UUID_LEN
            && b.iter().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => *c == b'-',
                _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
            })
    }

    /// Length of `n` bytes in b64u (no padding).
    pub const fn b64u_len(n: usize) -> usize {
        (n * 4).div_ceil(3)
    }

    fn b64u_value(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }

    /// Canonical b64u (no padding, url-safe alphabet, zero trailing bits) of
    /// exactly `n_bytes` bytes: salts (16), `auth_key` and `verifier` (32),
    /// HMAC record ids (16).
    pub fn is_b64u(s: &str, n_bytes: usize) -> bool {
        let b = s.as_bytes();
        if b.len() != b64u_len(n_bytes) || !b.iter().all(|c| b64u_value(*c).is_some()) {
            return false;
        }
        let last = b.last().and_then(|c| b64u_value(*c)).unwrap_or(0);
        match n_bytes % 3 {
            1 => last & 0x0f == 0,
            2 => last & 0x03 == 0,
            _ => true,
        }
    }
}

/// Natural keys of the HMAC-id collections (PROTOCOL §7.2): the bytes that
/// go after `collection ‖ 0x00` into `HMAC-SHA256(id_key, …)`. The HMAC
/// itself is crypto and lives in C++ (BoringSSL) and `sara-sync-testcrypto`.
pub mod natural_key {
    use super::{Collection, Seq};

    /// `prefs/pref`: the pref name.
    pub fn pref(name: &str) -> Vec<u8> {
        name.as_bytes().to_vec()
    }

    /// `extensions/extension`: the 32-character extension id.
    pub fn extension(ext_id: &str) -> Vec<u8> {
        ext_id.as_bytes().to_vec()
    }

    /// `history/page`: the URL exactly as `GURL::spec()` prints it.
    pub fn history(url: &str) -> Vec<u8> {
        url.as_bytes().to_vec()
    }

    /// `passwords/login`: Chromium's password form primary key, joined by 0x00.
    pub fn login(
        signon_realm: &str,
        url: &str,
        username_element: &str,
        username_value: &str,
        password_element: &str,
    ) -> Vec<u8> {
        [signon_realm, url, username_element, username_value, password_element]
            .join("\0")
            .into_bytes()
    }

    /// `passwords/conflict`: `login key ‖ 0x00 ‖ "conflict" ‖ 0x00 ‖ at_seq (decimal)`.
    pub fn conflict(login_key: &[u8], at_seq: Seq) -> Vec<u8> {
        let mut out = login_key.to_vec();
        out.extend_from_slice(b"\0conflict\0");
        out.extend_from_slice(at_seq.to_string().as_bytes());
        out
    }

    /// The HMAC message: `collection name ‖ 0x00 ‖ natural key`.
    pub fn hmac_input(c: Collection, natural_key: &[u8]) -> Vec<u8> {
        let mut out = c.as_str().as_bytes().to_vec();
        out.push(0);
        out.extend_from_slice(natural_key);
        out
    }
}

/// The `Sara-Client` header (PROTOCOL §3).
pub mod client_header {
    use super::Collection;
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SaraClient {
        pub version: String,
        pub proto: u32,
        pub schemas: BTreeMap<String, u32>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HeaderError {
        MissingProduct,
        BadProto,
        BadSchemas,
    }

    impl std::fmt::Display for HeaderError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(match self {
                HeaderError::MissingProduct => "Sara-Client must start with sara/<version>",
                HeaderError::BadProto => "Sara-Client needs proto=<decimal>",
                HeaderError::BadSchemas => "Sara-Client schemas must be <collection>:<decimal>,…",
            })
        }
    }

    impl std::error::Error for HeaderError {}

    impl SaraClient {
        /// This build: protocol 1 and the schema of every collection.
        pub fn current(version: &str) -> SaraClient {
            SaraClient {
                version: version.to_string(),
                proto: super::PROTOCOL_VERSION,
                schemas: Collection::ALL
                    .iter()
                    .map(|c| (c.as_str().to_string(), c.schema()))
                    .collect(),
            }
        }

        /// `sara/<version>; proto=<n>; schemas=<c>:<n>,…` (whitespace around
        /// parts and values ignored, unknown keys and empty parts skipped,
        /// a repeated collection keeps the last value).
        pub fn parse(s: &str) -> Result<SaraClient, HeaderError> {
            let mut parts = s.split(';').map(str::trim);
            let version = parts
                .next()
                .and_then(|p| p.strip_prefix("sara/"))
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or(HeaderError::MissingProduct)?
                .to_string();
            let mut proto = None;
            let mut schemas = BTreeMap::new();
            for part in parts.filter(|p| !p.is_empty()) {
                let (key, value) = part.split_once('=').unwrap_or((part, ""));
                match key.trim() {
                    "proto" => {
                        proto = Some(value.trim().parse().map_err(|_| HeaderError::BadProto)?)
                    }
                    "schemas" => {
                        for item in value.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                            let (c, n) = item.split_once(':').ok_or(HeaderError::BadSchemas)?;
                            let c = c.trim();
                            if c.is_empty() {
                                return Err(HeaderError::BadSchemas);
                            }
                            let n = n.trim().parse().map_err(|_| HeaderError::BadSchemas)?;
                            schemas.insert(c.to_string(), n);
                        }
                    }
                    _ => {}
                }
            }
            Ok(SaraClient { version, proto: proto.ok_or(HeaderError::BadProto)?, schemas })
        }

        /// Collections in name order (the order carries no meaning).
        pub fn to_header(&self) -> String {
            let schemas: Vec<String> =
                self.schemas.iter().map(|(c, n)| format!("{c}:{n}")).collect();
            format!("sara/{}; proto={}; schemas={}", self.version, self.proto, schemas.join(","))
        }

        pub fn schema_for(&self, c: Collection) -> Option<u32> {
            self.schemas.get(c.as_str()).copied()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::client_header::{HeaderError, SaraClient};
    use super::*;

    #[test]
    fn collections_round_trip_and_are_valid_names() {
        for c in Collection::ALL {
            assert!(ids::is_collection_name(c.as_str()), "{c}");
            assert_eq!(Collection::parse(c.as_str()), Some(c));
            assert_eq!(c.as_str().parse::<Collection>(), Ok(c));
            assert_eq!(Collection::ALL[c.index()], c);
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{}\"", c.as_str()));
            assert_eq!(c.schema(), 1);
            assert_eq!(c.absence() == Absence::Expired, c.ttl_secs().is_some());
        }
        assert_eq!(Collection::History.absence(), Absence::Expired);
        assert_eq!(Collection::Bookmarks.absence(), Absence::Deleted);
        assert_eq!(Collection::History.ttl_secs(), Some(7_776_000));
        assert_eq!(Collection::HistoryDeletes.ttl_secs(), Some(15_552_000));
        assert_eq!(Collection::Tabs.ttl_secs(), Some(1_209_600));
        assert_eq!("Bookmarks".parse::<Collection>(), Err(UnknownCollection));
        assert!(Collection::parse("history-deletes").is_none());
        let natural: Vec<_> =
            Collection::ALL.into_iter().filter(|c| c.has_natural_keys()).collect();
        assert_eq!(
            natural,
            [Collection::Prefs, Collection::Extensions, Collection::Passwords, Collection::History]
        );
    }

    #[test]
    fn id_rules() {
        assert!(ids::is_record_id("3f0c2c1e-8f5b-4c43-9d2a-0d7f6c1b2a10"));
        assert!(ids::is_record_id("bar"));
        assert!(ids::is_record_id(&"x".repeat(64)));
        assert!(!ids::is_record_id(""));
        assert!(!ids::is_record_id("a/b"));
        assert!(!ids::is_record_id("a.b"));
        assert!(!ids::is_record_id("한글"));
        assert!(!ids::is_record_id(&"x".repeat(65)));
        assert!(ids::is_upload_id("3f0c2c1e-8f5b-4c43-9d2a-0d7f6c1b2a10.17"));
        assert!(ids::is_upload_id(&"a".repeat(80)));
        assert!(!ids::is_upload_id(&"a".repeat(81)));
        assert!(!ids::is_upload_id(""));
        assert!(!ids::is_upload_id("a b"));
        assert!(ids::is_collection_name("history_deletes"));
        assert!(ids::is_collection_name(&format!("a{}", "0".repeat(31))));
        assert!(!ids::is_collection_name(&format!("a{}", "0".repeat(32))));
        assert!(!ids::is_collection_name("Bookmarks"));
        assert!(!ids::is_collection_name("1abc"));
        assert!(!ids::is_collection_name("_abc"));
        assert!(!ids::is_collection_name(""));

        assert!(ids::is_uuid("3f0c2c1e-8f5b-4c43-9d2a-0d7f6c1b2a10"));
        assert!(!ids::is_uuid("3F0C2C1E-8F5B-4C43-9D2A-0D7F6C1B2A10"));
        assert!(!ids::is_uuid("3f0c2c1e8f5b4c439d2a0d7f6c1b2a10"));
        assert!(!ids::is_uuid("3f0c2c1e-8f5b-4c43-9d2a-0d7f6c1b2a1g"));
        assert!(!ids::is_uuid("3f0c2c1e-8f5b-4c43-9d2a0-d7f6c1b2a10"));

        assert_eq!(ids::b64u_len(16), 22);
        assert_eq!(ids::b64u_len(32), 43);
        assert_eq!(ids::b64u_len(33), 44);
        assert!(ids::is_b64u("AAAAAAAAAAAAAAAAAAAAAA", 16));
        assert!(ids::is_b64u("kq0xN3Yd5e1r9ZpLw2Ab_Q", 16));
        assert!(!ids::is_b64u("kq0xN3Yd5e1r9ZpLw2Ab_R", 16)); // non-zero trailing bits
        assert!(!ids::is_b64u("kq0xN3Yd5e1r9ZpLw2Ab_Q==", 16));
        assert!(!ids::is_b64u("kq0xN3Yd5e1r9ZpLw2Ab+Q", 16));
        assert!(!ids::is_b64u("kq0xN3Yd5e1r9ZpLw2Ab_", 16));
        assert!(ids::is_b64u(&format!("{}A", "_".repeat(42)), 32));
        assert!(!ids::is_b64u(&format!("{}B", "_".repeat(42)), 32));
        assert!(ids::is_b64u(&"-".repeat(44), 33));
    }

    #[test]
    fn natural_keys() {
        assert_eq!(natural_key::login("r", "u", "ue", "uv", "pe"), b"r\0u\0ue\0uv\0pe".to_vec());
        assert_eq!(natural_key::login("", "", "", "", ""), b"\0\0\0\0".to_vec());
        assert_eq!(natural_key::conflict(b"k", 812), b"k\0conflict\0812".to_vec());
        assert_eq!(natural_key::hmac_input(Collection::Prefs, b"a.b"), b"prefs\0a.b".to_vec());
        assert_eq!(natural_key::pref("p"), b"p".to_vec());
        assert_eq!(natural_key::history("https://example.com/"), b"https://example.com/".to_vec());
        assert_eq!(natural_key::extension("abc"), b"abc".to_vec());
    }

    #[test]
    fn sara_client_header_round_trip() {
        let c = SaraClient::current("0.10.0");
        // PROTOCOL §3's example, verbatim.
        assert_eq!(
            c.to_header(),
            "sara/0.10.0; proto=1; schemas=bookmarks:1,extensions:1,history:1,history_deletes:1,meta:1,passwords:1,prefs:1,spaces:1,tabs:1"
        );
        let parsed = SaraClient::parse(&c.to_header()).unwrap();
        assert_eq!(parsed, c);
        for c in Collection::ALL {
            assert_eq!(parsed.schema_for(c), Some(1));
        }
        let loose = SaraClient::parse(
            " sara/ 1.2 ;proto= 1 ; extra=x;; future ; schemas= spaces:2 , bookmarks : 1 ,, spaces:3,unknown_coll:9 ",
        )
        .unwrap();
        assert_eq!(loose.version, "1.2");
        assert_eq!(loose.proto, 1);
        assert_eq!(loose.schema_for(Collection::Spaces), Some(3));
        assert_eq!(loose.schema_for(Collection::Bookmarks), Some(1));
        assert_eq!(loose.schema_for(Collection::Tabs), None);
        assert_eq!(loose.schemas.get("unknown_coll"), Some(&9));
        // Schemas may be empty or absent; proto may not.
        assert!(SaraClient::parse("sara/1; proto=1").unwrap().schemas.is_empty());
        assert!(SaraClient::parse("sara/1; proto=1; schemas=").unwrap().schemas.is_empty());
        assert_eq!(SaraClient::parse("chrome/1; proto=1"), Err(HeaderError::MissingProduct));
        assert_eq!(SaraClient::parse("sara/; proto=1"), Err(HeaderError::MissingProduct));
        assert_eq!(SaraClient::parse(""), Err(HeaderError::MissingProduct));
        assert_eq!(SaraClient::parse("sara/1"), Err(HeaderError::BadProto));
        assert_eq!(SaraClient::parse("sara/1; proto=x"), Err(HeaderError::BadProto));
        assert_eq!(SaraClient::parse("sara/1; proto=-1"), Err(HeaderError::BadProto));
        assert_eq!(
            SaraClient::parse("sara/1; proto=1; schemas=spaces"),
            Err(HeaderError::BadSchemas)
        );
        assert_eq!(
            SaraClient::parse("sara/1; proto=1; schemas=spaces:x"),
            Err(HeaderError::BadSchemas)
        );
        assert_eq!(SaraClient::parse("sara/1; proto=1; schemas=:1"), Err(HeaderError::BadSchemas));
        assert!(!HeaderError::BadProto.to_string().is_empty());
    }
}
