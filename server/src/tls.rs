// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Built-in HTTPS for the binary. Sara Browser only talks to `https://`
//! servers (loopback excepted), so a server reachable from other devices
//! needs a certificate. Two ways, no reverse proxy needed:
//!
//! - **Automatic** (`--domain`): a Let's Encrypt certificate over ACME
//!   TLS-ALPN-01 on the HTTPS port itself (port 443 must be reachable from
//!   the internet), kept and renewed in `<data>/acme`.
//! - **Files** (`--tls-cert` + `--tls-key`): PEM files you manage; re-read
//!   on `SIGHUP`.
//!
//! The plain HTTP listener (`--listen`, loopback by default) keeps running
//! next to HTTPS for local clients and `sara-sync-server healthcheck`.

use axum::Router;
use axum_server::Handle;
use futures_util::StreamExt as _;
use rustls_acme::caches::DirCache;
use rustls_acme::AcmeConfig;
use std::net::SocketAddr;
use std::path::PathBuf;

/// How (and whether) to serve HTTPS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tls {
    Off,
    Acme { domains: Vec<String>, email: Option<String>, cache: PathBuf, staging: bool },
    Files { cert: PathBuf, key: PathBuf },
}

impl Tls {
    pub fn is_on(&self) -> bool {
        *self != Tls::Off
    }
}

/// Serves `app` over HTTPS on `addr` until `handle` shuts it down.
pub async fn serve(
    tls: Tls,
    addr: SocketAddr,
    app: Router,
    handle: Handle<SocketAddr>,
) -> Result<(), String> {
    // One process-wide crypto provider (ring: no C/cmake build for the static
    // binary; X25519 + ECDHE is what Sara Browser negotiates today). Ignore
    // "already installed".
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        Tls::Off => Ok(()),
        Tls::Acme { domains, email, cache, staging } => {
            std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
            let mut state = AcmeConfig::new(domains)
                .contact(email.iter().map(|e| format!("mailto:{e}")))
                .cache(DirCache::new(cache))
                .directory_lets_encrypt(!staging)
                .state();
            let acceptor = state.axum_acceptor(state.default_rustls_config());
            tokio::spawn(async move {
                while let Some(event) = state.next().await {
                    match event {
                        Ok(ok) => tracing::info!(?ok, "acme"),
                        Err(err) => tracing::error!(%err, "acme"),
                    }
                }
            });
            axum_server::bind(addr)
                .acceptor(acceptor)
                .handle(handle)
                .serve(service)
                .await
                .map_err(|e| format!("https {addr}: {e}"))
        }
        Tls::Files { cert, key } => {
            let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
                .await
                .map_err(|e| format!("{} / {}: {e}", cert.display(), key.display()))?;
            #[cfg(unix)]
            {
                let config = config.clone();
                tokio::spawn(async move {
                    use tokio::signal::unix::{signal, SignalKind};
                    let Ok(mut hup) = signal(SignalKind::hangup()) else { return };
                    while hup.recv().await.is_some() {
                        match config.reload_from_pem_file(&cert, &key).await {
                            Ok(()) => tracing::info!("certificate reloaded"),
                            Err(err) => tracing::error!(%err, "certificate reload failed"),
                        }
                    }
                });
            }
            axum_server::bind_rustls(addr, config)
                .handle(handle)
                .serve(service)
                .await
                .map_err(|e| format!("https {addr}: {e}"))
        }
    }
}
