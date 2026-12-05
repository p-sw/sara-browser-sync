// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! SQLite storage (default; self-hosting). M10 WP2.
//!
//! File databases use WAL (`synchronous = NORMAL`) so readers never block
//! the writer; every write transaction starts with `BEGIN IMMEDIATE` (the
//! single SQLite writer lock, so writers of any user are serialised and a
//! read-then-write never fails with a lock upgrade), waiting up to
//! `busy_timeout` = 5 s before `StorageError::Busy`. Read transactions are
//! deferred `BEGIN`s: one snapshot from the first read on. `sqlite::memory:`
//! (tests, the simulator's differential slice) uses one connection that
//! lives as long as the pool, so the database survives between transactions
//! and every transaction is serialised behind the pool.
//!
//! The `StorageTx` methods come from `super::sql`. Admin helper:
//! [`SqliteStorage::backup`] (`VACUUM INTO`).

use super::sql::{
    common_error, parse_version, sql_storage_tx, CREATE_META, MIGRATIONS, SCHEMA_VERSION_KEY,
};
use super::{Storage, StorageResult, StorageTx, UserId};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::Executor as _;
use std::future::Future;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

/// SQLite waits this long for the writer lock before `Busy` (M10-A §6).
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct SqliteStorage {
    pool: SqlitePool,
}

pub(crate) fn sqlite_error(e: sqlx::Error) -> super::StorageError {
    if let sqlx::Error::Database(db) = &e {
        // SQLITE_BUSY (5) and SQLITE_LOCKED (6), incl. extended codes
        let primary = db.code().and_then(|c| c.parse::<i32>().ok()).map(|c| c & 0xff);
        if matches!(primary, Some(5 | 6)) {
            return super::StorageError::Busy;
        }
    }
    common_error(e)
}

fn is_memory(url: &str) -> bool {
    url.contains(":memory:") || url.contains("mode=memory")
}

impl SqliteStorage {
    /// `sqlite://<path>` (created if missing) or `sqlite::memory:`.
    pub async fn open(url: &str) -> StorageResult<SqliteStorage> {
        let options = SqliteConnectOptions::from_str(url)
            .map_err(sqlite_error)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);
        let pool = if is_memory(url) {
            SqlitePoolOptions::new()
                .max_connections(1)
                .min_connections(1)
                .idle_timeout(None)
                .max_lifetime(None)
                .connect_with(options)
                .await
        } else {
            let options =
                options.journal_mode(SqliteJournalMode::Wal).synchronous(SqliteSynchronous::Normal);
            SqlitePoolOptions::new().max_connections(8).connect_with(options).await
        }
        .map_err(sqlite_error)?;
        Ok(SqliteStorage { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// `sara-sync-server admin backup`: a consistent copy of the whole
    /// database into a new file (`VACUUM INTO`; safe while the server runs).
    /// Refuses to overwrite an existing file.
    pub async fn backup(&self, to: &Path) -> StorageResult<()> {
        if to.exists() {
            return Err(super::StorageError::Conflict(format!("{} already exists", to.display())));
        }
        let to = to.to_str().ok_or_else(|| {
            super::StorageError::Backend(format!("backup path is not UTF-8: {}", to.display()))
        })?;
        sqlx::query("VACUUM INTO $1").bind(to).execute(&self.pool).await.map_err(sqlite_error)?;
        Ok(())
    }
}

pub struct SqliteTx {
    tx: sqlx::Transaction<'static, sqlx::Sqlite>,
    read_only: bool,
}

impl Storage for SqliteStorage {
    type Tx = SqliteTx;

    /// Applies the embedded migrations newer than `server_meta.schema_version`
    /// in one `BEGIN IMMEDIATE` transaction (idempotent; concurrent servers
    /// wait for each other). A database newer than this binary is an error.
    fn migrate(&self) -> impl Future<Output = StorageResult<()>> + Send {
        let pool = self.pool.clone();
        async move {
            let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(sqlite_error)?;
            (&mut *tx).execute(CREATE_META).await.map_err(sqlite_error)?;
            let current: Option<String> =
                sqlx::query_scalar("SELECT value FROM server_meta WHERE key = $1")
                    .bind(SCHEMA_VERSION_KEY)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(sqlite_error)?;
            let current = parse_version(current)?;
            for (version, sql) in MIGRATIONS.iter().filter(|m| m.0 > current) {
                (&mut *tx).execute(*sql).await.map_err(sqlite_error)?;
                sqlx::query(
                    "INSERT INTO server_meta (key, value) VALUES ($1, $2) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                )
                .bind(SCHEMA_VERSION_KEY)
                .bind(version.to_string())
                .execute(&mut *tx)
                .await
                .map_err(sqlite_error)?;
            }
            tx.commit().await.map_err(sqlite_error)
        }
    }

    fn ping(&self) -> impl Future<Output = StorageResult<()>> + Send {
        let pool = self.pool.clone();
        async move { sqlx::query("SELECT 1").execute(&pool).await.map(|_| ()).map_err(sqlite_error) }
    }

    fn read(&self) -> impl Future<Output = StorageResult<SqliteTx>> + Send {
        let pool = self.pool.clone();
        async move {
            let tx = pool.begin().await.map_err(sqlite_error)?;
            Ok(SqliteTx { tx, read_only: true })
        }
    }

    /// `BEGIN IMMEDIATE`: SQLite has one writer, so `user` needs no extra lock.
    fn write(&self, user: Option<UserId>) -> impl Future<Output = StorageResult<SqliteTx>> + Send {
        let _ = user;
        let pool = self.pool.clone();
        async move {
            let tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(sqlite_error)?;
            Ok(SqliteTx { tx, read_only: false })
        }
    }
}

sql_storage_tx!(SqliteTx, sqlx::Sqlite, sqlx::sqlite::SqliteRow, sqlite_error);
