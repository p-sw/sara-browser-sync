// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Small helpers shared by the services (M10 WP3): randomness, b64u,
//! SHA-256/HMAC, storage error mapping.

use crate::storage::StorageError;
use base64::Engine;
use sara_sync_proto::error::{ApiError, ErrorCode};
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// `n` bytes from the OS generator.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).expect("OS random generator");
    out
}

/// base64url without padding (PROTOCOL §0).
pub fn b64u(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// SHA-256 as lower-case hex (token hashes, verifier hashes, request hashes).
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&sha256(bytes))
}

/// HMAC-SHA256 (RFC 2104) — fake prelogin salts and refresh rotation.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// A new opaque token: 32 random bytes, b64u (PROTOCOL §5.3).
pub fn new_token() -> String {
    b64u(&random_bytes::<32>())
}

/// Storage failures as API errors: `Busy` is retryable (503), the rest is
/// logged and answered with 500 (no internals in the body).
pub fn storage_err(e: StorageError) -> ApiError {
    match e {
        StorageError::Busy => ApiError::new(ErrorCode::Unavailable, "database busy, retry later"),
        other => {
            tracing::error!(error = %other, "storage error");
            ApiError::new(ErrorCode::Internal, "internal server error")
        }
    }
}

pub fn bad_request(field: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::BadRequest, message)
        .with(sara_sync_proto::error::details::FIELD, field)
}

/// Resolves on Ctrl+C or SIGTERM (graceful shutdown of the API and the admin website).
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc4231_case_2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(hex(&mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // Case 6: a key longer than the block is hashed first.
        let mac =
            hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(hex(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn tokens_are_32_byte_b64u() {
        let t = new_token();
        assert!(sara_sync_proto::ids::is_b64u(&t, 32), "{t}");
        assert_ne!(t, new_token());
    }
}
