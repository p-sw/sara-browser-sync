// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Plaintext payloads inside the envelope (PROTOCOL §8.3). Every payload has
//! `v` and `kind`; unknown fields are kept in `extra` and written back
//! unchanged (PROTOCOL §11), so an older device never drops a newer field.
//! Device-clock fields (`*_us`) are data, never merge tie-breakers.

use crate::{Collection, Seq};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type Extra = Map<String, Value>;

/// Payload format version of v1 records.
pub const V1: u32 = 1;

/// `kind` values.
pub mod kinds {
    pub const GLOBAL: &str = "global";
    pub const SPACE: &str = "space";
    pub const ENTRY: &str = "entry";
    pub const SPACES_META: &str = "spaces_meta";
    pub const PREF: &str = "pref";
    pub const FOLDER: &str = "folder";
    pub const URL: &str = "url";
    pub const EXTENSION: &str = "extension";
    pub const LOGIN: &str = "login";
    pub const CONFLICT: &str = "conflict";
    pub const PAGE: &str = "page";
    pub const RANGE: &str = "range";
    pub const DEVICE_TABS: &str = "device_tabs";
}

/// Fixed record ids (PROTOCOL §7.2).
pub mod fixed_ids {
    pub const GLOBAL: &str = "global";
    pub const SPACES_META: &str = "spaces_meta";
    pub const BOOKMARK_BAR: &str = "bar";
    pub const BOOKMARK_OTHER: &str = "other";
    pub const BOOKMARK_MOBILE: &str = "mobile";
    /// "기타 북마크 › 동기화로 옮겨짐" (M10.md Y11).
    pub const BOOKMARK_SYNCED_MOVED: &str = "synced_moved";
}

pub fn payload_v(value: &Value) -> Option<u32> {
    value.get("v")?.as_u64().and_then(|v| u32::try_from(v).ok())
}

pub fn payload_kind(value: &Value) -> Option<&str> {
    value.get("kind")?.as_str()
}

/// `meta/global`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalMeta {
    pub v: u32,
    pub kind: String,
    pub storage_version: u32,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The name of a fresh profile's only space (`sara-app` `SpacesModel::defaults`,
/// theme preset 0). M9 B1: such a space, empty and never synced, gives way to
/// the account's spaces on the first sync.
pub const DEFAULT_SPACE_NAME: &str = "개인";

/// `spaces/space`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub v: u32,
    pub kind: String,
    pub name: String,
    /// M4 `ThemeSpec` JSON, kept as a value (the sync layer does not interpret it).
    pub theme: Value,
    pub order: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Pinned,
    Favorite,
}

/// `spaces/entry` (pinned entry or favourite).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpaceEntry {
    pub v: u32,
    pub kind: String,
    pub entry_kind: EntryKind,
    /// Space UUID; `None` for favourites (profile-wide).
    #[serde(default)]
    pub space: Option<String>,
    pub url: String,
    pub title: String,
    pub order: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `spaces/spaces_meta`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpacesMeta {
    pub v: u32,
    pub kind: String,
    pub default_space: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefMerge {
    #[default]
    None,
    Dict,
    List,
}

/// `prefs/pref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pref {
    pub v: u32,
    pub kind: String,
    pub name: String,
    pub value: Value,
    #[serde(default)]
    pub merge: PrefMerge,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `bookmarks/folder` and `bookmarks/url`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub v: u32,
    pub kind: String,
    /// Parent UUID or a fixed folder id.
    pub parent: String,
    pub order: String,
    pub title: String,
    /// URLs only; absent (not `null`) for folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub added_us: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `extensions/extension` (shape follows Chromium's `ExtensionSyncData`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extension {
    pub v: u32,
    pub kind: String,
    pub ext_id: String,
    pub update_url: String,
    pub version: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub disable_reasons: Vec<u32>,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default)]
    pub remote_install: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `passwords/login`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub v: u32,
    pub kind: String,
    pub signon_realm: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub action_url: String,
    #[serde(default)]
    pub username_element: String,
    #[serde(default)]
    pub username_value: String,
    #[serde(default)]
    pub password_element: String,
    #[serde(default)]
    pub password_value: String,
    #[serde(default)]
    pub blocklisted: bool,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub date_created_us: i64,
    #[serde(default)]
    pub date_password_modified_us: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `passwords/conflict`: a value the merge rule superseded (the vault).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasswordConflict {
    pub v: u32,
    pub kind: String,
    /// Record id of the login it belongs to.
    pub login: String,
    pub superseded: Login,
    pub at_seq: Seq,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `history/page`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub v: u32,
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// `[time_us, transition]`, newest 20.
    #[serde(default)]
    pub visits: Vec<(i64, u32)>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `history_deletes/range`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeDelete {
    pub v: u32,
    pub kind: String,
    pub start_us: i64,
    pub end_us: i64,
    /// `None` = every URL in the range.
    #[serde(default)]
    pub urls: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `tabs/device_tabs` (written only by the device it describes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceTabs {
    pub v: u32,
    pub kind: String,
    pub windows: Vec<TabWindow>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabWindow {
    pub tabs: Vec<RemoteTab>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub space: Option<String>,
    #[serde(default)]
    pub last_active_us: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Pref {
    pub fn natural_key(&self) -> Vec<u8> {
        crate::natural_key::pref(&self.name)
    }
}

impl Extension {
    pub fn natural_key(&self) -> Vec<u8> {
        crate::natural_key::extension(&self.ext_id)
    }
}

impl Login {
    /// Chromium's password form primary key (PROTOCOL §7.2).
    pub fn natural_key(&self) -> Vec<u8> {
        crate::natural_key::login(
            &self.signon_realm,
            &self.url,
            &self.username_element,
            &self.username_value,
            &self.password_element,
        )
    }
}

impl PasswordConflict {
    /// The superseded value has the same primary key as the login it lost to.
    pub fn natural_key(&self) -> Vec<u8> {
        crate::natural_key::conflict(&self.superseded.natural_key(), self.at_seq)
    }
}

impl Page {
    pub fn natural_key(&self) -> Vec<u8> {
        crate::natural_key::history(&self.url)
    }
}

/// The collection a `kind` belongs to (kinds are unique across collections).
pub fn collection_of_kind(kind: &str) -> Option<Collection> {
    Some(match kind {
        kinds::GLOBAL => Collection::Meta,
        kinds::SPACE | kinds::ENTRY | kinds::SPACES_META => Collection::Spaces,
        kinds::PREF => Collection::Prefs,
        kinds::FOLDER | kinds::URL => Collection::Bookmarks,
        kinds::EXTENSION => Collection::Extensions,
        kinds::LOGIN | kinds::CONFLICT => Collection::Passwords,
        kinds::PAGE => Collection::History,
        kinds::RANGE => Collection::HistoryDeletes,
        kinds::DEVICE_TABS => Collection::Tabs,
        _ => return None,
    })
}

/// The v1 kinds of a collection.
pub fn kinds_of(c: Collection) -> &'static [&'static str] {
    match c {
        Collection::Meta => &[kinds::GLOBAL],
        Collection::Spaces => &[kinds::SPACE, kinds::ENTRY, kinds::SPACES_META],
        Collection::Prefs => &[kinds::PREF],
        Collection::Bookmarks => &[kinds::FOLDER, kinds::URL],
        Collection::Extensions => &[kinds::EXTENSION],
        Collection::Passwords => &[kinds::LOGIN, kinds::CONFLICT],
        Collection::History => &[kinds::PAGE],
        Collection::HistoryDeletes => &[kinds::RANGE],
        Collection::Tabs => &[kinds::DEVICE_TABS],
    }
}

/// Why a decrypted payload could not be read as a v1 type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    NotAnObject,
    /// `v` is missing, not an integer, or 0.
    BadV,
    /// `v` is newer than this build knows: keep the record verbatim, never
    /// rewrite it (PROTOCOL §11).
    UnknownV(u32),
    MissingKind,
    /// The kind does not exist in this collection (or at all).
    UnknownKind(String),
    /// Known kind, but a field has the wrong type or is missing.
    Malformed(String),
}

impl PayloadError {
    /// Records with these errors may be from a newer build: preserve them.
    pub fn is_from_the_future(&self) -> bool {
        matches!(self, PayloadError::UnknownV(_) | PayloadError::UnknownKind(_))
    }
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PayloadError::NotAnObject => f.write_str("payload is not a JSON object"),
            PayloadError::BadV => f.write_str("payload needs an integer v >= 1"),
            PayloadError::UnknownV(v) => write!(f, "payload v {v} is newer than this build"),
            PayloadError::MissingKind => f.write_str("payload has no kind"),
            PayloadError::UnknownKind(k) => write!(f, "unknown payload kind {k:?}"),
            PayloadError::Malformed(e) => write!(f, "malformed payload: {e}"),
        }
    }
}

impl std::error::Error for PayloadError {}

/// Any v1 payload, dispatched on `kind`. Serialises exactly as the inner
/// type; deserialises by inferring the collection from `kind`.
#[derive(Debug, Clone, PartialEq)]
pub enum AnyPayload {
    Global(GlobalMeta),
    Space(Space),
    Entry(SpaceEntry),
    SpacesMeta(SpacesMeta),
    Pref(Pref),
    Bookmark(Bookmark),
    Extension(Extension),
    Login(Login),
    Conflict(PasswordConflict),
    Page(Page),
    Range(RangeDelete),
    DeviceTabs(DeviceTabs),
}

fn typed<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, PayloadError> {
    T::deserialize(value).map_err(|e| PayloadError::Malformed(e.to_string()))
}

impl AnyPayload {
    /// Reads a decrypted payload of collection `c`. A `v` above
    /// [`Collection::schema`] is [`PayloadError::UnknownV`]; unknown fields
    /// land in the types' `extra` maps.
    pub fn decode(c: Collection, value: &Value) -> Result<AnyPayload, PayloadError> {
        if !value.is_object() {
            return Err(PayloadError::NotAnObject);
        }
        let v = payload_v(value).filter(|v| *v >= 1).ok_or(PayloadError::BadV)?;
        if v > c.schema() {
            return Err(PayloadError::UnknownV(v));
        }
        let kind = payload_kind(value).ok_or(PayloadError::MissingKind)?;
        if collection_of_kind(kind) != Some(c) {
            return Err(PayloadError::UnknownKind(kind.to_string()));
        }
        Ok(match kind {
            kinds::GLOBAL => AnyPayload::Global(typed(value)?),
            kinds::SPACE => AnyPayload::Space(typed(value)?),
            kinds::ENTRY => AnyPayload::Entry(typed(value)?),
            kinds::SPACES_META => AnyPayload::SpacesMeta(typed(value)?),
            kinds::PREF => AnyPayload::Pref(typed(value)?),
            kinds::FOLDER | kinds::URL => AnyPayload::Bookmark(typed(value)?),
            kinds::EXTENSION => AnyPayload::Extension(typed(value)?),
            kinds::LOGIN => AnyPayload::Login(typed(value)?),
            kinds::CONFLICT => AnyPayload::Conflict(typed(value)?),
            kinds::PAGE => AnyPayload::Page(typed(value)?),
            kinds::RANGE => AnyPayload::Range(typed(value)?),
            _ => AnyPayload::DeviceTabs(typed(value)?),
        })
    }

    /// [`AnyPayload::decode`] with the collection taken from `kind`.
    pub fn from_value(value: &Value) -> Result<AnyPayload, PayloadError> {
        let kind = payload_kind(value).ok_or(PayloadError::MissingKind)?;
        let c =
            collection_of_kind(kind).ok_or_else(|| PayloadError::UnknownKind(kind.to_string()))?;
        AnyPayload::decode(c, value)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn collection(&self) -> Collection {
        match self {
            AnyPayload::Global(_) => Collection::Meta,
            AnyPayload::Space(_) | AnyPayload::Entry(_) | AnyPayload::SpacesMeta(_) => {
                Collection::Spaces
            }
            AnyPayload::Pref(_) => Collection::Prefs,
            AnyPayload::Bookmark(_) => Collection::Bookmarks,
            AnyPayload::Extension(_) => Collection::Extensions,
            AnyPayload::Login(_) | AnyPayload::Conflict(_) => Collection::Passwords,
            AnyPayload::Page(_) => Collection::History,
            AnyPayload::Range(_) => Collection::HistoryDeletes,
            AnyPayload::DeviceTabs(_) => Collection::Tabs,
        }
    }

    /// The natural key of the HMAC-id kinds (PROTOCOL §7.2), else `None`.
    pub fn natural_key(&self) -> Option<Vec<u8>> {
        match self {
            AnyPayload::Pref(p) => Some(p.natural_key()),
            AnyPayload::Extension(e) => Some(e.natural_key()),
            AnyPayload::Login(l) => Some(l.natural_key()),
            AnyPayload::Conflict(c) => Some(c.natural_key()),
            AnyPayload::Page(p) => Some(p.natural_key()),
            _ => None,
        }
    }
}

impl Serialize for AnyPayload {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            AnyPayload::Global(p) => p.serialize(s),
            AnyPayload::Space(p) => p.serialize(s),
            AnyPayload::Entry(p) => p.serialize(s),
            AnyPayload::SpacesMeta(p) => p.serialize(s),
            AnyPayload::Pref(p) => p.serialize(s),
            AnyPayload::Bookmark(p) => p.serialize(s),
            AnyPayload::Extension(p) => p.serialize(s),
            AnyPayload::Login(p) => p.serialize(s),
            AnyPayload::Conflict(p) => p.serialize(s),
            AnyPayload::Page(p) => p.serialize(s),
            AnyPayload::Range(p) => p.serialize(s),
            AnyPayload::DeviceTabs(p) => p.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for AnyPayload {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<AnyPayload, D::Error> {
        let value = Value::deserialize(d)?;
        AnyPayload::from_value(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_keeps_unknown_fields() {
        let json = r#"{"v":1,"kind":"url","parent":"bar","order":"V","title":"Docs","url":"https://example.com/","future":{"x":1}}"#;
        let b: Bookmark = serde_json::from_str(json).unwrap();
        assert_eq!(b.extra["future"]["x"], 1);
        let back = serde_json::to_value(&b).unwrap();
        assert_eq!(back["future"]["x"], 1);
        assert_eq!(payload_v(&back), Some(V1));
        assert_eq!(payload_kind(&back), Some(kinds::URL));
    }
}
