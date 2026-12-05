// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! `sara-sync-server admin …`. Admin commands open the SQLite database in
//! the data directory directly (the server may be running: every command is
//! one short transaction).

use crate::auth::{AuthService, LogMailer};
use crate::clock::SystemClock;
use crate::config::ServerConfig;
use crate::hasher::Argon2Hasher;
use crate::storage::sqlite::SqliteStorage;
use crate::storage::{Storage, StorageTx};
use crate::{Production, Shared};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, clap::Subcommand)]
pub enum AdminCommand {
    /// Create an invite code (printed once).
    Invite {
        #[arg(long, default_value_t = 1)]
        uses: u32,
        #[arg(long)]
        expires_days: Option<u32>,
    },
    /// Issue a reset code for an account without a recovery key (deletes its data when used).
    ResetAccount { email: String },
    /// List accounts.
    ListUsers,
    /// Delete an account and all its data.
    DeleteUser { email: String },
    /// Consistent SQLite copy (`VACUUM INTO`).
    Backup { to: PathBuf },
    /// Accounts, devices, records and stored bytes.
    Stats,
    /// Open the admin website until Ctrl+C and print a sign-in link.
    Web {
        /// Website address. From another computer, use an SSH tunnel to it.
        #[arg(long, env = "SARA_SYNC_ADMIN_LISTEN", default_value = crate::web::DEFAULT_LISTEN)]
        listen: SocketAddr,
        /// Print no sign-in link (the sara-sync-web service; links come from `web-link`).
        #[arg(long)]
        no_link: bool,
    },
    /// Print a sign-in link for the admin website that already runs (the sara-sync-web service).
    WebLink {
        #[arg(long, env = "SARA_SYNC_ADMIN_LISTEN", default_value = crate::web::DEFAULT_LISTEN)]
        listen: SocketAddr,
    },
}

/// `sqlite://<data>/sara-sync.db`.
pub fn database_url(config: &ServerConfig) -> String {
    format!("sqlite://{}", config.sqlite_path().display())
}

/// Opens (and creates) the database in the data directory.
pub async fn open(config: &ServerConfig) -> Result<SqliteStorage, String> {
    std::fs::create_dir_all(&config.data_dir)
        .map_err(|e| format!("{}: {e}", config.data_dir.display()))?;
    SqliteStorage::open(&database_url(config)).await.map_err(|e| e.to_string())
}

pub async fn run(command: AdminCommand, config: &ServerConfig) -> Result<(), String> {
    match command {
        AdminCommand::Backup { to } => {
            let s = open(config).await?;
            s.migrate().await.map_err(|e| e.to_string())?;
            s.backup(&to).await.map_err(|e| e.to_string())?;
            println!("backup written to {}", to.display());
            Ok(())
        }
        AdminCommand::Web { listen, no_link } => {
            let s = open(config).await?;
            crate::web::serve(s, config.clone(), listen, !no_link, crate::util::shutdown_signal())
                .await
        }
        AdminCommand::WebLink { listen } => {
            let target = match listen.ip() {
                ip if ip.is_unspecified() => crate::web::site_url(listen),
                _ => format!("http://{listen}/"),
            };
            let reach = target.trim_start_matches("http://").trim_end_matches('/').to_string();
            let up = tokio::time::timeout(
                Duration::from_secs(3),
                tokio::net::TcpStream::connect(reach.as_str()),
            )
            .await;
            if !matches!(up, Ok(Ok(_))) {
                return Err(format!(
                    "the admin website does not run on {listen}. Open it for now with \
                     `sara-sync-admin web`, or keep it running with \
                     `systemctl enable --now sara-sync-web`"
                ));
            }
            let s = open(config).await?;
            s.migrate().await.map_err(|e| e.to_string())?;
            let code = crate::web::new_login_code(&s).await?;
            eprintln!("Sign-in link (works once, within 15 minutes):");
            let links = crate::web::login_links(config, listen, &code);
            println!("{}", links[0]);
            if let Some(local) = links.get(1) {
                eprintln!("On this computer: {local}");
            }
            Ok(())
        }
        other => run_with(open(config).await?, other, config).await,
    }
}

async fn run_with<S: Storage>(
    storage: S,
    command: AdminCommand,
    config: &ServerConfig,
) -> Result<(), String> {
    storage.migrate().await.map_err(|e| e.to_string())?;
    let shared = Shared::<Production<S>>::new(
        storage.clone(),
        SystemClock,
        Argon2Hasher,
        LogMailer,
        config.clone(),
    );
    let auth = AuthService::new(shared);
    let msg = |e: sara_sync_proto::error::ApiError| e.message;
    let db = |e: crate::storage::StorageError| e.to_string();
    match command {
        AdminCommand::Invite { uses, expires_days } => {
            let ttl = expires_days.map(|d| u64::from(d) * 86_400);
            println!("{}", auth.create_invite(uses, ttl).await.map_err(msg)?);
        }
        AdminCommand::ResetAccount { email } => {
            let token = auth.admin_reset_token(&email).await.map_err(msg)?;
            eprintln!("reset code (valid 24 h; using it deletes the account's synced data):");
            println!("{token}");
        }
        AdminCommand::ListUsers => {
            let mut tx = storage.read().await.map_err(db)?;
            println!("id\temail\tverified\tcreated_ms\tdevices\tseq");
            for u in tx.list_users().await.map_err(db)? {
                let devices = tx.list_devices(u.id).await.map_err(db)?;
                let active = devices.iter().filter(|d| d.revoked_ms.is_none()).count();
                println!(
                    "{}\t{}\t{}\t{}\t{active}\t{}",
                    u.id, u.email, u.verified, u.created_ms, u.seq
                );
            }
        }
        AdminCommand::DeleteUser { email } => {
            let email = sara_sync_proto::account::normalize_email(&email);
            let mut tx = storage.read().await.map_err(db)?;
            let user =
                tx.user_by_email(&email).await.map_err(db)?.ok_or("no account with this email")?;
            drop(tx);
            let mut tx = storage.write(Some(user.id)).await.map_err(db)?;
            tx.delete_user(user.id).await.map_err(db)?;
            tx.commit().await.map_err(db)?;
            println!("deleted user {}", user.id);
        }
        AdminCommand::Stats => {
            let mut tx = storage.read().await.map_err(db)?;
            let users = tx.list_users().await.map_err(db)?;
            let (mut devices, mut records, mut bytes) = (0usize, 0u64, 0u64);
            for u in &users {
                devices += tx
                    .list_devices(u.id)
                    .await
                    .map_err(db)?
                    .iter()
                    .filter(|d| d.revoked_ms.is_none())
                    .count();
                for c in tx.collections(u.id).await.map_err(db)? {
                    records += c.count;
                    bytes += c.bytes;
                }
            }
            println!(
                "users\t{}\ndevices\t{devices}\nrecords\t{records}\nbytes\t{bytes}",
                users.len()
            );
        }
        AdminCommand::Backup { .. } | AdminCommand::Web { .. } | AdminCommand::WebLink { .. } => {
            unreachable!("handled in run")
        }
    }
    Ok(())
}
