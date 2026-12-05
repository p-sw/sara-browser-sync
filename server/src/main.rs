// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! `sara-sync-server` — one binary: HTTP API + SQLite storage + admin CLI. `sara-sync-server --dev --listen 127.0.0.1:0 --data <dir>`
//! prints `sara-sync-server listening on <addr>` once bound. The secret
//! hasher is always Argon2id (`FastHasher` exists for tests only).

#![forbid(unsafe_code)]

mod tls;

use clap::{Args, Parser, Subcommand, ValueEnum};
use sara_sync_proto::discovery::Registration;
use sara_sync_server::admin::{self, AdminCommand};
use sara_sync_server::auth::{registration_name, LogMailer};
use sara_sync_server::clock::SystemClock;
use sara_sync_server::config::ServerConfig;
use sara_sync_server::hasher::Argon2Hasher;
use sara_sync_server::http::{router, AppState};
use sara_sync_server::service::spawn_maintenance;
use sara_sync_server::storage::Storage;
use sara_sync_server::util::shutdown_signal;
use sara_sync_server::{Production, Shared};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "sara-sync-server",
    version,
    about = "Sara Sync server (docs/sync/PROTOCOL.md)",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    serve: ServeArgs,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API (the default without a subcommand).
    Serve(ServeArgs),
    /// Administration: the interactive admin screen, or a command for scripts.
    Admin {
        #[command(subcommand)]
        command: Option<AdminCommand>,
        /// Language of the admin screen (en, ko, ja, zh); the locale by default.
        #[arg(long, env = "SARA_SYNC_ADMIN_LANG")]
        lang: Option<String>,
        #[command(flatten)]
        db: ServeArgs,
    },
    /// Apply database migrations and exit.
    Migrate(ServeArgs),
    /// Exit 0 when the server answers /healthz (for monitoring).
    Healthcheck {
        #[arg(long, default_value = "http://127.0.0.1:8080/healthz")]
        url: String,
    },
    /// Print the version and the protocol range.
    Version,
}

#[derive(Args, Clone, Debug)]
struct ServeArgs {
    /// Plain HTTP address (loopback by default: local clients, healthcheck, a reverse proxy).
    #[arg(long, env = "SARA_SYNC_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// Where the database (sara-sync.db), backups and certificates live.
    #[arg(long, env = "SARA_SYNC_DATA_DIR", default_value = "/var/lib/sara-sync-server")]
    data: PathBuf,
    /// Serve HTTPS with an automatic Let's Encrypt certificate for these domains (comma-separated).
    #[arg(long, env = "SARA_SYNC_DOMAIN", value_delimiter = ',')]
    domain: Vec<String>,
    /// Contact email for Let's Encrypt (expiry notices).
    #[arg(long, env = "SARA_SYNC_ACME_EMAIL")]
    acme_email: Option<String>,
    /// Use the Let's Encrypt staging directory (testing; untrusted certificates).
    #[arg(long, env = "SARA_SYNC_ACME_STAGING")]
    acme_staging: bool,
    /// Serve HTTPS with this PEM certificate chain (with --tls-key).
    #[arg(long, env = "SARA_SYNC_TLS_CERT", requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// PEM private key of --tls-cert.
    #[arg(long, env = "SARA_SYNC_TLS_KEY", requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// HTTPS address (used with --domain or --tls-cert).
    #[arg(long, env = "SARA_SYNC_HTTPS_LISTEN", default_value = "0.0.0.0:443")]
    https_listen: SocketAddr,
    #[arg(long, env = "SARA_SYNC_PUBLIC_URL")]
    public_url: Option<String>,
    #[arg(long, env = "SARA_SYNC_REGISTRATION", value_enum)]
    registration: Option<RegistrationArg>,
    /// Require email verification before the first login (needs a real mailer).
    #[arg(long, env = "SARA_SYNC_EMAIL_VERIFICATION")]
    email_verification: bool,
    /// Proxies whose X-Forwarded-For is trusted for rate limits (comma-separated IPs).
    #[arg(long, env = "SARA_SYNC_TRUSTED_PROXIES", value_delimiter = ',')]
    trusted_proxies: Vec<IpAddr>,
    /// Seconds between maintenance runs (TTL expiry, tombstone purge, cleanup).
    #[arg(long, env = "SARA_SYNC_MAINTENANCE_SECS", default_value_t = 600)]
    maintenance_secs: u64,
    /// Development mode: open registration, no email verification.
    #[arg(long)]
    dev: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum RegistrationArg {
    Open,
    Invite,
    Closed,
}

fn config_from(args: &ServeArgs) -> Result<ServerConfig, String> {
    let mut config = ServerConfig::dev(args.data.clone(), args.listen);
    config.dev = args.dev;
    config.registration = match args.registration {
        Some(RegistrationArg::Open) => Registration::Open,
        Some(RegistrationArg::Invite) => Registration::Invite,
        Some(RegistrationArg::Closed) => Registration::Closed,
        None if args.dev => Registration::Open,
        None => Registration::Invite,
    };
    config.email_verification = args.email_verification && !args.dev;
    config.trusted_proxies = args.trusted_proxies.clone();
    config.maintenance_interval_secs = args.maintenance_secs.max(1);
    let first_domain = args.domain.iter().map(|d| d.trim()).find(|d| !d.is_empty());
    match (&args.public_url, first_domain) {
        (Some(url), _) if !url.is_empty() => {
            config.public_url = url.trim_end_matches('/').to_string()
        }
        (_, Some(domain)) => {
            config.public_url = match args.https_listen.port() {
                443 => format!("https://{domain}"),
                port => format!("https://{domain}:{port}"),
            }
        }
        _ if args.dev => {}
        _ if args.tls_cert.is_some() => {
            return Err("set --public-url / SARA_SYNC_PUBLIC_URL (https://<your domain>) with \
                        --tls-cert"
                .to_string());
        }
        // A loopback-only server is its own public URL (this machine's browser).
        _ if args.listen.ip().is_loopback() => {
            config.public_url = format!("http://localhost:{}", args.listen.port())
        }
        _ => {
            return Err("set --public-url / SARA_SYNC_PUBLIC_URL (or --domain) when listening \
                        beyond loopback"
                .to_string());
        }
    }
    Ok(config)
}

/// The server's settings for admin commands, which need no public URL: the
/// admin screen shows the real one when the settings give one.
fn admin_config(args: &ServeArgs) -> Result<ServerConfig, String> {
    if let Ok(config) = config_from(args) {
        return Ok(config);
    }
    let mut config = config_from(&ServeArgs { dev: true, ..args.clone() })?;
    config.dev = args.dev;
    if !args.dev && args.registration.is_none() {
        config.registration = Registration::Invite;
    }
    Ok(config)
}

fn tls_from(args: &ServeArgs) -> Result<tls::Tls, String> {
    let domains: Vec<String> =
        args.domain.iter().map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).collect();
    match (&args.tls_cert, &args.tls_key, domains.is_empty()) {
        (Some(_), _, false) => Err("use either --domain or --tls-cert, not both".to_string()),
        (Some(cert), Some(key), true) => {
            Ok(tls::Tls::Files { cert: cert.clone(), key: key.clone() })
        }
        (None, _, false) => Ok(tls::Tls::Acme {
            domains,
            email: args.acme_email.clone().filter(|e| !e.is_empty()),
            cache: args.data.join("acme"),
            staging: args.acme_staging,
        }),
        _ => Ok(tls::Tls::Off),
    }
}

async fn run<S: Storage>(
    storage: S,
    config: ServerConfig,
    tls: tls::Tls,
    https_listen: SocketAddr,
) -> Result<(), String> {
    storage.migrate().await.map_err(|e| format!("migrate: {e}"))?;
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", config.listen))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let public_url = config.public_url.clone();
    let every = Duration::from_secs(config.maintenance_interval_secs);
    let shared =
        Shared::<Production<S>>::new(storage, SystemClock, Argon2Hasher, LogMailer, config);
    let state = AppState::new(shared);
    if let Ok(chosen) = state.auth.registration().await
        && chosen != state.shared.config.registration
    {
        tracing::info!(
            registration = registration_name(chosen),
            "sign-up as chosen with sara-sync-admin (comes before SARA_SYNC_REGISTRATION)"
        );
    }
    let maintenance = spawn_maintenance(state.sync.clone(), every);
    let app = router(state);
    let handle = axum_server::Handle::<SocketAddr>::new();
    let https = if tls.is_on() {
        tracing::info!(%https_listen, ?tls, "https");
        println!("sara-sync-server serving https on {https_listen}");
        Some(tokio::spawn(tls::serve(tls, https_listen, app.clone(), handle.clone())))
    } else {
        None
    };
    println!("sara-sync-server listening on {addr}");
    tracing::info!(%addr, %public_url, "listening");
    let stop = {
        let handle = handle.clone();
        async move {
            shutdown_signal().await;
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
        }
    };
    let mut served = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(stop)
        .await
        .map_err(|e| e.to_string());
    if let Some(https) = https {
        let r = https.await.map_err(|e| e.to_string()).and_then(|r| r);
        served = served.and(r);
    }
    maintenance.abort();
    tracing::info!("stopped");
    served
}

async fn serve(args: ServeArgs) -> Result<(), String> {
    let config = config_from(&args)?;
    let tls = tls_from(&args)?;
    run(admin::open(&config).await?, config, tls, args.https_listen).await
}

async fn migrate(args: ServeArgs) -> Result<(), String> {
    let mut config = config_from(&ServeArgs { dev: true, ..args })?;
    config.dev = false;
    admin::open(&config).await?.migrate().await.map_err(|e| e.to_string())?;
    println!("migrations applied");
    Ok(())
}

/// GET `url` over plain HTTP/1.1 (local, no TLS); Ok on 200.
async fn healthcheck(url: &str) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url.strip_prefix("http://").ok_or("healthcheck needs an http:// URL")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let check = async {
        let mut stream =
            tokio::net::TcpStream::connect(host).await.map_err(|e| format!("{host}: {e}"))?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.map_err(|e| e.to_string())?;
        let head = String::from_utf8_lossy(&buf);
        let status = head.split_whitespace().nth(1).unwrap_or("");
        if status == "200" {
            Ok(())
        } else {
            Err(format!("{url}: status {status:?}"))
        }
    };
    tokio::time::timeout(Duration::from_secs(5), check)
        .await
        .map_err(|_| format!("{url}: timeout"))?
}

#[tokio::main]
async fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_env("SARA_SYNC_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stderr());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(ansi)
        .init();
    let cli = Cli::parse();
    let result = match cli.command {
        None => serve(cli.serve).await,
        Some(Command::Serve(args)) => serve(args).await,
        Some(Command::Admin { command, lang, db }) => match admin_config(&db) {
            Ok(config) => admin::run(command, lang, &config).await,
            Err(e) => Err(e),
        },
        Some(Command::Migrate(args)) => migrate(args).await,
        Some(Command::Healthcheck { url }) => healthcheck(&url).await,
        Some(Command::Version) => {
            println!(
                "sara-sync-server {} (protocol {})",
                env!("CARGO_PKG_VERSION"),
                sara_sync_proto::PROTOCOL_VERSION
            );
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sara-sync-server: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(extra: &[&str]) -> ServeArgs {
        let mut argv = vec!["sara-sync-server"];
        argv.extend_from_slice(extra);
        Cli::try_parse_from(argv).expect("parses").serve
    }

    #[test]
    fn defaults_serve_this_machine_over_loopback() {
        let a = args(&[]);
        assert_eq!(a.listen, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(a.data, PathBuf::from("/var/lib/sara-sync-server"));
        let config = config_from(&a).unwrap();
        assert_eq!(config.public_url, "http://localhost:8080");
        assert!(!config.dev);
        assert_eq!(tls_from(&a).unwrap(), tls::Tls::Off);
    }

    #[test]
    fn a_domain_turns_on_automatic_https() {
        let a = args(&["--domain", "sync.example.com", "--acme-email", "me@example.com"]);
        assert_eq!(config_from(&a).unwrap().public_url, "https://sync.example.com");
        let tls::Tls::Acme { domains, email, cache, staging } = tls_from(&a).unwrap() else {
            panic!("acme")
        };
        assert_eq!(domains, ["sync.example.com"]);
        assert_eq!(email.as_deref(), Some("me@example.com"));
        assert_eq!(cache, PathBuf::from("/var/lib/sara-sync-server/acme"));
        assert!(!staging);
        let a = args(&["--domain", "sync.example.com", "--https-listen", "0.0.0.0:8443"]);
        assert_eq!(config_from(&a).unwrap().public_url, "https://sync.example.com:8443");
    }

    #[test]
    fn listening_beyond_loopback_or_with_cert_files_needs_a_public_url() {
        assert!(config_from(&args(&["--listen", "0.0.0.0:8080"])).is_err());
        let files = ["--tls-cert", "/c.pem", "--tls-key", "/k.pem"];
        assert!(config_from(&args(&files)).is_err());
        let mut with_url = files.to_vec();
        with_url.extend(["--public-url", "https://sync.example.com/"]);
        assert_eq!(config_from(&args(&with_url)).unwrap().public_url, "https://sync.example.com");
        assert!(matches!(tls_from(&args(&files)).unwrap(), tls::Tls::Files { .. }));
        let mut both = files.to_vec();
        both.extend(["--domain", "sync.example.com"]);
        assert!(tls_from(&args(&both)).is_err());
    }
}
