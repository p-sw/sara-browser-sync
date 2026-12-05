// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! What the admin screen reads and does, straight on the SQLite database
//! (the server may be running: each call is one short transaction).

use crate::auth::{AuthService, LogMailer};
use crate::clock::SystemClock;
use crate::config::ServerConfig;
use crate::hasher::Argon2Hasher;
use crate::storage::sqlite::SqliteStorage;
use crate::storage::{Storage, StorageError, StorageTx};
use crate::{Production, Shared};
use sara_sync_proto::discovery::Registration;
use std::path::{Path, PathBuf};

/// Everything the screen shows, read at once.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub server: ServerInfo,
    pub totals: Totals,
    pub users: Vec<UserView>,
    pub invites: Vec<InviteView>,
}

#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub version: String,
    pub protocol: u32,
    pub public_url: String,
    pub registration: Registration,
    pub data_dir: PathBuf,
    pub database_bytes: u64,
}

impl Default for ServerInfo {
    fn default() -> Self {
        ServerInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: sara_sync_proto::PROTOCOL_VERSION,
            public_url: String::new(),
            registration: Registration::Invite,
            data_dir: PathBuf::new(),
            database_bytes: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Totals {
    pub users: usize,
    pub devices: usize,
    pub records: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub platform: String,
    pub created_ms: i64,
    pub last_seen_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserView {
    pub email: String,
    pub verified: bool,
    pub created_ms: i64,
    /// Latest `last_seen_ms` of its devices.
    pub last_seen_ms: Option<i64>,
    pub records: u64,
    pub bytes: u64,
    /// Not revoked, most recently seen first.
    pub devices: Vec<DeviceView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteView {
    /// SHA-256 of the code (the code itself is shown only when made).
    pub id: String,
    pub uses_left: u32,
    pub expires_ms: Option<i64>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// SQLite stayed locked (the server is busy); try again.
    Busy,
    NoAccount,
    /// The backup file exists.
    Exists,
    Other(String),
}

impl From<StorageError> for ActionError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::Busy => ActionError::Busy,
            StorageError::Conflict(_) => ActionError::Exists,
            e => ActionError::Other(e.to_string()),
        }
    }
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ActionError::Busy => f.write_str("database busy"),
            ActionError::NoAccount => f.write_str("no account with this email"),
            ActionError::Exists => f.write_str("file exists"),
            ActionError::Other(e) => f.write_str(e),
        }
    }
}

fn api_error(e: sara_sync_proto::error::ApiError) -> ActionError {
    ActionError::Other(e.message)
}

type Auth = AuthService<Production<SqliteStorage>>;

pub struct Admin {
    storage: SqliteStorage,
    auth: Auth,
    config: ServerConfig,
}

impl Admin {
    pub fn new(storage: SqliteStorage, config: ServerConfig) -> Admin {
        let shared = Shared::<Production<SqliteStorage>>::new(
            storage.clone(),
            SystemClock,
            Argon2Hasher,
            LogMailer,
            config.clone(),
        );
        Admin { storage, auth: Auth::new(shared), config }
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub async fn snapshot(&self, now_ms: i64) -> Result<Snapshot, ActionError> {
        let mut tx = self.storage.read().await?;
        let mut totals = Totals::default();
        let mut users = Vec::new();
        for u in tx.list_users().await? {
            let mut devices: Vec<DeviceView> = tx
                .list_devices(u.id)
                .await?
                .into_iter()
                .filter(|d| d.revoked_ms.is_none())
                .map(|d| DeviceView {
                    platform: d.platform,
                    created_ms: d.created_ms,
                    last_seen_ms: d.last_seen_ms,
                })
                .collect();
            devices.sort_by_key(|d| std::cmp::Reverse(d.last_seen_ms));
            let (mut records, mut bytes) = (0, 0);
            for c in tx.collections(u.id).await? {
                records += c.count;
                bytes += c.bytes;
            }
            totals.users += 1;
            totals.devices += devices.len();
            totals.records += records;
            totals.bytes += bytes;
            users.push(UserView {
                email: u.email,
                verified: u.verified,
                created_ms: u.created_ms,
                last_seen_ms: devices.first().map(|d| d.last_seen_ms),
                records,
                bytes,
                devices,
            });
        }
        let invites = tx
            .list_invites(now_ms)
            .await?
            .into_iter()
            .map(|r| InviteView {
                id: r.code_hash,
                uses_left: r.uses_left,
                expires_ms: r.expires_ms,
                created_ms: r.created_ms,
            })
            .collect();
        drop(tx);
        let registration = self.auth.registration().await.map_err(api_error)?;
        let db = self.config.sqlite_path();
        let database_bytes = ["", "-wal"]
            .iter()
            .filter_map(|suffix| {
                let mut p = db.clone().into_os_string();
                p.push(suffix);
                std::fs::metadata(p).ok().map(|m| m.len())
            })
            .sum();
        Ok(Snapshot {
            server: ServerInfo {
                public_url: self.config.public_url.clone(),
                registration,
                data_dir: self.config.data_dir.clone(),
                database_bytes,
                ..ServerInfo::default()
            },
            totals,
            users,
            invites,
        })
    }

    /// Who may sign up (applies right away; comes before the settings file).
    pub async fn set_registration(&self, r: Registration) -> Result<(), ActionError> {
        self.auth.set_registration(r).await.map_err(api_error)
    }

    /// A new invite code (shown once): `uses` 1–10000, `days` 1–3650 or never.
    pub async fn create_invite(&self, uses: u32, days: Option<u32>) -> Result<String, ActionError> {
        if !(1..=10_000).contains(&uses) || days.is_some_and(|d| !(1..=3650).contains(&d)) {
            return Err(ActionError::Other("uses 1-10000, days 1-3650".to_string()));
        }
        let ttl = days.map(|d| u64::from(d) * 86_400);
        self.auth.create_invite(uses, ttl).await.map_err(|e| ActionError::Other(e.message))
    }

    pub async fn delete_invite(&self, id: &str) -> Result<(), ActionError> {
        let mut tx = self.storage.write(None).await?;
        tx.delete_invite(id).await?;
        Ok(tx.commit().await?)
    }

    /// A reset code for an account without its recovery key (valid 24 h).
    pub async fn reset_code(&self, email: &str) -> Result<String, ActionError> {
        match self.auth.admin_reset_token(email).await {
            Ok(code) => Ok(code),
            Err(e) if e.status() == 404 => Err(ActionError::NoAccount),
            Err(e) => Err(ActionError::Other(e.message)),
        }
    }

    pub async fn delete_user(&self, email: &str) -> Result<(), ActionError> {
        let email = sara_sync_proto::account::normalize_email(email);
        let mut tx = self.storage.write(None).await?;
        let user = tx.user_by_email(&email).await?.ok_or(ActionError::NoAccount)?;
        tx.delete_user(user.id).await?;
        Ok(tx.commit().await?)
    }

    /// A consistent copy of the database into a new file.
    pub async fn backup(&self, to: &Path) -> Result<(), ActionError> {
        Ok(self.storage.backup(to).await?)
    }

    /// `<data>/backup-<date>.db` (a new name when that exists).
    pub fn default_backup_path(&self, now_ms: i64) -> PathBuf {
        super::app::default_backup_path(&self.config.data_dir, &super::text::date(now_ms))
    }
}
