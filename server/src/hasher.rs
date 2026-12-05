// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Slow hashing of `auth_key` (PROTOCOL §5.2: Argon2id, m = 19456 KiB, t = 2,
//! p = 1, per-user salt, PHC string).

use std::fmt::Write;
use std::future::{ready, Future};
use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;

pub trait SecretHasher: Send + Sync + 'static {
    fn hash(&self, secret: &[u8]) -> impl Future<Output = String> + Send;
    fn verify(&self, secret: &[u8], phc: &str) -> impl Future<Output = bool> + Send;
}

/// Argon2id parameters of PROTOCOL §5.2 / M10.md Y14.
pub const ARGON2_M_KIB: u32 = 19_456;
pub const ARGON2_T: u32 = 2;
pub const ARGON2_P: u32 = 1;

/// Production hasher: Argon2id on the blocking pool, at most one hash per
/// CPU at a time (each needs 19 MiB and ~tens of ms), so a burst of logins
/// queues instead of exhausting memory or starving the async workers.
#[derive(Debug, Clone, Copy, Default)]
pub struct Argon2Hasher;

fn permits() -> Arc<Semaphore> {
    static PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    PERMITS
        .get_or_init(|| {
            let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
            Arc::new(Semaphore::new(cpus))
        })
        .clone()
}

fn argon2() -> argon2::Argon2<'static> {
    let params = argon2::Params::new(ARGON2_M_KIB, ARGON2_T, ARGON2_P, None)
        .expect("valid Argon2 parameters");
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
}

/// Argon2id PHC string with a fresh 16-byte salt.
pub fn argon2_hash(secret: &[u8]) -> String {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).expect("OS random generator");
    let salt = SaltString::encode_b64(&salt).expect("16-byte salt");
    argon2()
        .hash_password(secret, &salt)
        .expect("Argon2id hashing cannot fail with valid parameters")
        .to_string()
}

/// Verifies against a PHC string (its own parameters); false on any parse error.
pub fn argon2_verify(secret: &[u8], phc: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    match PasswordHash::new(phc) {
        Ok(parsed) => argon2::Argon2::default().verify_password(secret, &parsed).is_ok(),
        Err(_) => false,
    }
}

impl SecretHasher for Argon2Hasher {
    fn hash(&self, secret: &[u8]) -> impl Future<Output = String> + Send {
        let secret = secret.to_vec();
        async move {
            let _permit = permits().acquire_owned().await.expect("semaphore never closes");
            tokio::task::spawn_blocking(move || argon2_hash(&secret))
                .await
                .expect("Argon2 task panicked")
        }
    }

    fn verify(&self, secret: &[u8], phc: &str) -> impl Future<Output = bool> + Send {
        let (secret, phc) = (secret.to_vec(), phc.to_string());
        async move {
            let _permit = permits().acquire_owned().await.expect("semaphore never closes");
            tokio::task::spawn_blocking(move || argon2_verify(&secret, &phc)).await.unwrap_or(false)
        }
    }
}

/// SHA-256 — **tests and the simulator only**; never selectable from the CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct FastHasher;

fn fast_hash(secret: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut out = String::from("sha256$");
    for b in Sha256::digest(secret) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

impl SecretHasher for FastHasher {
    fn hash(&self, secret: &[u8]) -> impl Future<Output = String> + Send {
        ready(fast_hash(secret))
    }

    fn verify(&self, secret: &[u8], phc: &str) -> impl Future<Output = bool> + Send {
        ready(fast_hash(secret) == phc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn argon2id_round_trip_with_protocol_parameters() {
        let phc = Argon2Hasher.hash(b"auth key bytes").await;
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{phc}");
        assert!(Argon2Hasher.verify(b"auth key bytes", &phc).await);
        assert!(!Argon2Hasher.verify(b"other", &phc).await);
        assert!(!Argon2Hasher.verify(b"auth key bytes", "not a phc").await);
        assert_ne!(phc, Argon2Hasher.hash(b"auth key bytes").await, "per-user salt");
    }
}
