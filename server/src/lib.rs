// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Sara Sync server: the HTTP API of the Sara Sync protocol over SQLite.
//!
//! Protocol semantics live once in [`service::SyncService`] and
//! [`auth::AuthService`]; storages ([`storage`]) are dumb transactional row
//! stores (Mem, SQLite) that pass one conformance suite. A
//! [`Backend`] picks the storage, clock, secret hasher and mailer at the type
//! level, so the simulator runs the same service code in-process.

#![forbid(unsafe_code)]

pub mod admin;
pub mod auth;
pub mod hasher;
pub mod http;
pub mod service;
pub mod storage;
pub mod tui;
pub mod util;

use std::sync::Arc;

/// Time source (the simulator jumps time with [`clock::ManualClock`]).
pub mod clock {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    pub trait Clock: Clone + Send + Sync + 'static {
        /// Unix milliseconds.
        fn now_ms(&self) -> i64;
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct SystemClock;

    impl Clock for SystemClock {
        fn now_ms(&self) -> i64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(0)
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct ManualClock(Arc<AtomicI64>);

    impl ManualClock {
        pub fn new(start_ms: i64) -> ManualClock {
            ManualClock(Arc::new(AtomicI64::new(start_ms)))
        }

        pub fn set(&self, ms: i64) {
            self.0.store(ms, Ordering::SeqCst);
        }

        pub fn advance(&self, ms: i64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for ManualClock {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }
}

/// Server configuration (`sara-sync-server serve`; env names in main.rs).
pub mod config {
    use sara_sync_proto::discovery::{Limits, ProtocolRange, Registration, WellKnown, SERVICE};
    use sara_sync_proto::PROTOCOL_VERSION;
    use std::net::{IpAddr, SocketAddr};
    use std::path::PathBuf;

    #[derive(Debug, Clone)]
    pub struct ServerConfig {
        /// Peers whose `X-Forwarded-For` is believed for rate limits
        /// (`SARA_SYNC_TRUSTED_PROXIES`, comma-separated; M10 WP3, additive).
        pub trusted_proxies: Vec<IpAddr>,
        pub listen: SocketAddr,
        pub data_dir: PathBuf,
        /// `SARA_SYNC_PUBLIC_URL` — the only address the server knows.
        pub public_url: String,
        pub status_url: Option<String>,
        /// `SARA_SYNC_REGISTRATION`; the admin screen's choice comes first
        /// ([`crate::auth::AuthService::registration`]).
        pub registration: Registration,
        pub email_verification: bool,
        pub limits: Limits,
        pub dev: bool,
        pub maintenance_interval_secs: u64,
    }

    impl ServerConfig {
        /// `--dev`: open registration, no email verification, SQLite in `data_dir`.
        pub fn dev(data_dir: PathBuf, listen: SocketAddr) -> ServerConfig {
            ServerConfig {
                trusted_proxies: Vec::new(),
                listen,
                data_dir,
                public_url: format!("http://{listen}"),
                status_url: None,
                registration: Registration::Open,
                email_verification: false,
                limits: Limits::default(),
                dev: true,
                maintenance_interval_secs: 600,
            }
        }

        pub fn sqlite_path(&self) -> PathBuf {
            self.data_dir.join("sara-sync.db")
        }

        /// `GET /.well-known/sara-sync` (PROTOCOL §2).
        pub fn well_known(&self) -> WellKnown {
            WellKnown {
                service: SERVICE.to_string(),
                protocol: ProtocolRange { min: PROTOCOL_VERSION, max: PROTOCOL_VERSION },
                server: format!("sara-sync-server/{}", env!("CARGO_PKG_VERSION")),
                registration: self.registration,
                email_verification: self.email_verification,
                public_url: self.public_url.clone(),
                status_url: self.status_url.clone(),
                limits: self.limits,
            }
        }
    }
}

pub use clock::Clock;

/// Type-level choice of storage, clock, secret hasher and mailer.
pub trait Backend: Send + Sync + 'static {
    type Storage: storage::Storage;
    type Clock: clock::Clock;
    type Hasher: hasher::SecretHasher;
    type Mailer: auth::Mailer;
}

/// Everything the services share.
pub struct Shared<B: Backend> {
    pub storage: B::Storage,
    pub clock: B::Clock,
    pub hasher: B::Hasher,
    pub mailer: B::Mailer,
    pub config: config::ServerConfig,
}

impl<B: Backend> Shared<B> {
    pub fn new(
        storage: B::Storage,
        clock: B::Clock,
        hasher: B::Hasher,
        mailer: B::Mailer,
        config: config::ServerConfig,
    ) -> Arc<Shared<B>> {
        Arc::new(Shared { storage, clock, hasher, mailer, config })
    }
}

/// The binary's backend: system clock, Argon2id, log mailer.
pub struct Production<S>(std::marker::PhantomData<fn() -> S>);

impl<S: storage::Storage> Backend for Production<S> {
    type Storage = S;
    type Clock = clock::SystemClock;
    type Hasher = hasher::Argon2Hasher;
    type Mailer = auth::LogMailer;
}

/// Tests and the simulator: memory storage, manual clock, fast hasher.
pub struct MemBackend;

impl Backend for MemBackend {
    type Storage = storage::mem::MemStorage;
    type Clock = clock::ManualClock;
    type Hasher = hasher::FastHasher;
    type Mailer = auth::LogMailer;
}
