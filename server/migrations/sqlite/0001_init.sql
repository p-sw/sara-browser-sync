-- Copyright 2026 The Sara Browser Authors. MIT.
-- SPDX-License-Identifier: MIT
--
-- Sara Sync server schema v1, SQLite (M10 WP2; M10-A §4.4). Applied by
-- SqliteStorage::migrate inside one BEGIN IMMEDIATE transaction; the
-- applied version lives in server_meta('schema_version'). Same logical
-- schema as ../postgres/0001_init.sql (copy relies on identical columns).
-- Text keys use SQLite's default BINARY collation (byte order), matching
-- MemStorage and the Postgres schema's COLLATE "C".

CREATE TABLE IF NOT EXISTS server_meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE users (
    id                        INTEGER PRIMARY KEY AUTOINCREMENT,
    email                     TEXT NOT NULL UNIQUE,
    auth_hash                 TEXT NOT NULL,
    kdf                       TEXT NOT NULL,
    wrapped_root_key          TEXT NOT NULL,
    recovery_wrapped_root_key TEXT,
    recovery_verifier_hash    TEXT,
    sync_id                   TEXT NOT NULL,
    seq                       INTEGER NOT NULL DEFAULT 0,
    verified                  BOOLEAN NOT NULL DEFAULT FALSE,
    created_ms                INTEGER NOT NULL
);

CREATE TABLE devices (
    user_id      INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    id           TEXT NOT NULL,
    platform     TEXT NOT NULL,
    name_enc     TEXT,
    schemas      TEXT NOT NULL,
    created_ms   INTEGER NOT NULL,
    last_seen_ms INTEGER NOT NULL,
    revoked_ms   INTEGER,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX devices_revoked ON devices (revoked_ms) WHERE revoked_ms IS NOT NULL;

CREATE TABLE tokens (
    hash        TEXT PRIMARY KEY NOT NULL,
    kind        TEXT NOT NULL,
    user_id     INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    device      TEXT,
    expires_ms  INTEGER NOT NULL,
    used_ms     INTEGER,
    replaced_by TEXT,
    created_ms  INTEGER NOT NULL
);
CREATE INDEX tokens_user ON tokens (user_id, device);
CREATE INDEX tokens_expires ON tokens (expires_ms);

CREATE TABLE collections (
    user_id            INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name               TEXT NOT NULL,
    last_seq           INTEGER NOT NULL,
    coll_schema        INTEGER NOT NULL,
    purged_through_seq INTEGER NOT NULL,
    record_count       INTEGER NOT NULL,
    bytes              INTEGER NOT NULL,
    PRIMARY KEY (user_id, name)
);

CREATE TABLE records (
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    collection TEXT NOT NULL,
    id         TEXT NOT NULL,
    seq        INTEGER NOT NULL,
    deleted    BOOLEAN NOT NULL,
    payload    TEXT,
    ttl_secs   INTEGER,
    expires_ms INTEGER,
    deleted_ms INTEGER,
    PRIMARY KEY (user_id, collection, id)
);
CREATE INDEX records_seq ON records (user_id, collection, seq, id);
CREATE INDEX records_expires ON records (expires_ms) WHERE expires_ms IS NOT NULL;
CREATE INDEX records_tombstones ON records (user_id, collection, deleted, deleted_ms);

CREATE TABLE uploads (
    user_id      INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    upload_id    TEXT NOT NULL,
    collection   TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    result_seq   INTEGER NOT NULL,
    created_ms   INTEGER NOT NULL,
    PRIMARY KEY (user_id, upload_id)
);
CREATE INDEX uploads_created ON uploads (created_ms);

CREATE TABLE batches (
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    id         TEXT NOT NULL,
    collection TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX batches_created ON batches (created_ms);

CREATE TABLE batch_records (
    user_id    INTEGER NOT NULL,
    batch_id   TEXT NOT NULL,
    collection TEXT NOT NULL,
    id         TEXT NOT NULL,
    seq        INTEGER NOT NULL,
    deleted    BOOLEAN NOT NULL,
    payload    TEXT,
    ttl_secs   INTEGER,
    expires_ms INTEGER,
    deleted_ms INTEGER,
    PRIMARY KEY (user_id, batch_id, id),
    FOREIGN KEY (user_id, batch_id) REFERENCES batches (user_id, id) ON DELETE CASCADE
);

CREATE TABLE device_cursors (
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    collection TEXT NOT NULL,
    device     TEXT NOT NULL,
    seq        INTEGER NOT NULL,
    PRIMARY KEY (user_id, collection, device)
);

CREATE TABLE invites (
    code_hash  TEXT PRIMARY KEY NOT NULL,
    uses_left  INTEGER NOT NULL,
    expires_ms INTEGER,
    created_ms INTEGER NOT NULL
);
