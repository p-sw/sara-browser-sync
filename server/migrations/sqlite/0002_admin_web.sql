-- Copyright 2026 The Sara Browser Authors. MIT.
-- SPDX-License-Identifier: MIT
--
-- Schema v2: one-time sign-in codes of the admin website
-- (`sara-sync-server admin web`, `admin web-link`). The command that makes a
-- code and the website that takes it can be different processes (the CLI and
-- the sara-sync-web service), so the codes live in the database. Only the
-- SHA-256 of a code is stored; a code works once, until expires_ms.
--
-- Unused since the admin website made way for the admin screen
-- (`sara-sync-admin`); the table stays so that schema v2 is the same everywhere.

CREATE TABLE admin_logins (
    code_hash  TEXT PRIMARY KEY NOT NULL,
    expires_ms INTEGER NOT NULL,
    created_ms INTEGER NOT NULL
);
