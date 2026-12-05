// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The admin website (`sara-sync-server admin web`) through its router
//! (`tower::ServiceExt::oneshot`, no sockets) on a SQLite file in a fresh
//! data directory: sign-in codes, the API header and session checks, and
//! every action of the page. The last test starts the real binary.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use sara_sync_server::admin;
use sara_sync_server::config::ServerConfig;
use sara_sync_server::storage::sqlite::SqliteStorage;
use sara_sync_server::storage::{NewUser, Storage, StorageTx};
use sara_sync_server::web;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use tower::ServiceExt;

static DIRS: AtomicU32 = AtomicU32::new(0);

fn data_dir(tag: &str) -> PathBuf {
    let n = DIRS.fetch_add(1, Ordering::SeqCst);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("sara-sync-web-tests")
        .join(format!("{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Site {
    app: Router,
    storage: SqliteStorage,
    dir: PathBuf,
}

async fn site(tag: &str) -> Site {
    let dir = data_dir(tag);
    let mut config = ServerConfig::dev(dir.clone(), "127.0.0.1:8080".parse().unwrap());
    config.dev = false;
    config.public_url = "https://sync.example.com".to_string();
    config.registration = sara_sync_proto::discovery::Registration::Invite;
    let storage = admin::open(&config).await.unwrap();
    storage.migrate().await.unwrap();
    Site { app: web::router(storage.clone(), config), storage, dir }
}

impl Site {
    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        cookie: Option<&str>,
        api_header: bool,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(path);
        if api_header {
            req = req.header("x-sara-admin", "1");
        }
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, headers, bytes.to_vec())
    }

    async fn api(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        cookie: &str,
    ) -> (StatusCode, Value) {
        let (status, _, bytes) = self.call(method, path, body, Some(cookie), true).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// Signs in with a fresh code; returns the cookie pair.
    async fn sign_in(&self) -> String {
        let code = web::new_login_code(&self.storage).await.unwrap();
        let (status, headers, _) =
            self.call("POST", "/api/login", Some(json!({ "code": code })), None, true).await;
        assert_eq!(status, StatusCode::OK);
        let set = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"), "{set}");
        set.split(';').next().unwrap().to_string()
    }
}

#[tokio::test]
async fn the_page_is_built_in_with_a_strict_policy() {
    let s = site("page").await;
    let (status, headers, body) = s.call("GET", "/", None, None, false).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(body).unwrap().contains("src=\"app.js\""));
    let csp = headers.get("content-security-policy").unwrap().to_str().unwrap();
    assert!(csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"));
    for path in ["/app.js", "/style.css", "/icon.svg"] {
        assert_eq!(s.call("GET", path, None, None, false).await.0, StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn sign_in_codes_work_once_and_the_api_needs_a_session_and_the_header() {
    let s = site("signin").await;
    // without the header nothing in /api/ answers, not even sign-in
    let code = web::new_login_code(&s.storage).await.unwrap();
    let body = json!({ "code": code });
    let (status, _, _) = s.call("POST", "/api/login", Some(body.clone()), None, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // a code signs in once
    let (status, headers, _) = s.call("POST", "/api/login", Some(body.clone()), None, true).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let (status, v) = s.api("POST", "/api/login", Some(body), "").await;
    assert_eq!((status, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("bad_link")));
    let (status, _) = s.api("POST", "/api/login", Some(json!({ "code": "nope" })), "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // sessions
    assert_eq!(s.api("GET", "/api/overview", None, "").await.0, StatusCode::UNAUTHORIZED);
    let forged = "sara_sync_admin=forged";
    assert_eq!(s.api("GET", "/api/overview", None, forged).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(s.api("GET", "/api/session", None, &cookie).await.1["signed_in"], true);
    let (status, _, _) = s.call("GET", "/api/overview", None, Some(&cookie), false).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the header is needed with a session too");
    assert_eq!(s.api("GET", "/api/overview", None, &cookie).await.0, StatusCode::OK);
    assert_eq!(s.api("POST", "/api/logout", None, &cookie).await.0, StatusCode::OK);
    assert_eq!(s.api("GET", "/api/overview", None, &cookie).await.0, StatusCode::UNAUTHORIZED);

    // an expired code does not sign in
    let old = web::new_login_code(&s.storage).await.unwrap();
    sqlx::query("UPDATE admin_logins SET expires_ms = 1").execute(s.storage.pool()).await.unwrap();
    let (status, v) = s.api("POST", "/api/login", Some(json!({ "code": old })), "").await;
    assert_eq!((status, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("bad_link")));
}

fn user(email: &str) -> NewUser {
    NewUser {
        email: email.to_string(),
        auth_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_string(),
        kdf: r#"{"alg":"scrypt","n":131072,"r":8,"p":1,"salt":"c2FsdA"}"#.to_string(),
        wrapped_root_key: "d3JhcHBlZA".to_string(),
        recovery_wrapped_root_key: None,
        recovery_verifier_hash: None,
        sync_id: format!("sync-{email}"),
        verified: true,
        created_ms: 1_000,
    }
}

#[tokio::test]
async fn overview_accounts_invites_and_backup() {
    let s = site("actions").await;
    let mut tx = s.storage.write(None).await.unwrap();
    tx.insert_user(&user("ann@example.com")).await.unwrap();
    tx.insert_user(&user("bob@example.com")).await.unwrap();
    tx.commit().await.unwrap();
    let cookie = s.sign_in().await;

    let (status, o) = s.api("GET", "/api/overview", None, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(o["public_url"], "https://sync.example.com");
    assert_eq!(o["registration"], "invite");
    assert_eq!(o["totals"]["users"], 2);
    assert!(o["database_bytes"].as_u64().unwrap() > 0);

    let (_, u) = s.api("GET", "/api/users", None, &cookie).await;
    let emails: Vec<_> =
        u["users"].as_array().unwrap().iter().map(|u| u["email"].clone()).collect();
    assert_eq!(emails, [json!("ann@example.com"), json!("bob@example.com")]);
    assert_eq!(u["users"][0]["last_seen_ms"], Value::Null);

    // reset code, delete
    let (status, r) = s
        .api("POST", "/api/users/reset", Some(json!({ "email": "ann@example.com" })), &cookie)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(r["code"].as_str().unwrap().len() > 20);
    let (status, r) = s
        .api("POST", "/api/users/reset", Some(json!({ "email": "nobody@example.com" })), &cookie)
        .await;
    assert_eq!((status, r["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_account")));
    let del = json!({ "email": "Bob@Example.com" });
    assert_eq!(
        s.api("POST", "/api/users/delete", Some(del.clone()), &cookie).await.0,
        StatusCode::OK
    );
    assert_eq!(
        s.api("POST", "/api/users/delete", Some(del), &cookie).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.api("GET", "/api/users", None, &cookie).await.1["users"].as_array().unwrap().len(),
        1
    );

    // invites
    let (status, made) =
        s.api("POST", "/api/invites", Some(json!({ "uses": 3, "expires_days": 7 })), &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(made["code"].as_str().unwrap().len(), 14);
    let bad = json!({ "uses": 0, "expires_days": null });
    assert_eq!(s.api("POST", "/api/invites", Some(bad), &cookie).await.0, StatusCode::BAD_REQUEST);
    let (_, list) = s.api("GET", "/api/invites", None, &cookie).await;
    let list = list["invites"].as_array().unwrap().clone();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["uses_left"], 3);
    assert!(list[0]["expires_ms"].as_i64().unwrap() > list[0]["created_ms"].as_i64().unwrap());
    let id = json!({ "id": list[0]["id"] });
    assert_eq!(s.api("POST", "/api/invites/delete", Some(id), &cookie).await.0, StatusCode::OK);
    assert!(s.api("GET", "/api/invites", None, &cookie).await.1["invites"]
        .as_array()
        .unwrap()
        .is_empty());

    // backup: an SQLite file, and no copy left in the data directory
    let (status, headers, bytes) = s.call("GET", "/api/backup", None, Some(&cookie), true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get(header::CONTENT_DISPOSITION).is_some());
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    let left: Vec<_> = std::fs::read_dir(&s.dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".web-backup-"))
        .collect();
    assert!(left.is_empty());
}

#[test]
fn links_point_at_this_computer() {
    let any: std::net::SocketAddr = "0.0.0.0:8081".parse().unwrap();
    assert_eq!(web::login_url(any, "abc"), "http://127.0.0.1:8081/#login=abc");
    let v6: std::net::SocketAddr = "[::]:9000".parse().unwrap();
    assert_eq!(web::site_url(v6), "http://[::1]:9000/");
}

/// `admin web` on a socket prints a link that signs in; `admin web-link`
/// finds it running.
#[tokio::test]
async fn the_binary_serves_the_website_and_prints_links() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let dir = data_dir("binary");
    let bin = env!("CARGO_BIN_EXE_sara-sync-server");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let listen = format!("127.0.0.1:{port}");
    let mut child = tokio::process::Command::new(bin)
        .args(["admin", "--data", dir.to_str().unwrap(), "web", "--listen", &listen])
        .env_remove("SARA_SYNC_ADMIN_LISTEN")
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = tokio::time::timeout(std::time::Duration::from_secs(20), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let link = first.split_whitespace().last().unwrap().to_string();
    assert!(link.starts_with(&format!("http://{listen}/#login=")), "{first}");

    let out = tokio::process::Command::new(bin)
        .args(["admin", "--data", dir.to_str().unwrap(), "web-link", "--listen", &listen])
        .env_remove("SARA_SYNC_ADMIN_LISTEN")
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let second = String::from_utf8(out.stdout).unwrap();
    assert!(second.trim().starts_with(&format!("http://{listen}/#login=")));

    // both codes sign in once, through the socket
    for link in [link.as_str(), second.trim()] {
        let code = link.rsplit("#login=").next().unwrap();
        let status = post_login(&listen, code).await;
        assert_eq!(status, "200", "{link}");
        assert_eq!(post_login(&listen, code).await, "401");
    }
    child.kill().await.unwrap();

    // web-link refuses when nothing listens
    let out = tokio::process::Command::new(bin)
        .args(["admin", "--data", dir.to_str().unwrap(), "web-link", "--listen", &listen])
        .env_remove("SARA_SYNC_ADMIN_LISTEN")
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("sara-sync-web"));
}

async fn post_login(addr: &str, code: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = json!({ "code": code }).to_string();
    let req = format!(
        "POST /api/login HTTP/1.1\r\nHost: {addr}\r\nX-Sara-Admin: 1\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).split_whitespace().nth(1).unwrap_or("").to_string()
}

/// The sync server forwards `/admin/` to the website while it runs: same
/// page, cookie scoped to `/admin/` and `Secure` behind HTTPS; 404 when the
/// website is off.
#[tokio::test]
async fn the_sync_server_forwards_admin_to_the_running_website() {
    let s = site("proxy").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin = listener.local_addr().unwrap();
    let served = tokio::spawn(axum::serve(listener, s.app.clone()).into_future());
    let proxy = web::proxy_router(admin, true);
    let send = |method: &str, path: &str, body: Option<Value>, cookie: Option<&str>| {
        let mut req = Request::builder().method(method).uri(path).header("x-sara-admin", "1");
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        let req = match body {
            Some(b) => {
                req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string()))
            }
            None => req.body(Body::empty()),
        }
        .unwrap();
        proxy.clone().oneshot(req)
    };

    let resp = send("GET", "/admin", None, None).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(resp.headers()[header::LOCATION], "/admin/");
    let resp = send("GET", "/admin/", None, None).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let page = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    assert!(String::from_utf8_lossy(&page).contains("src=\"app.js\""));
    assert_eq!(send("GET", "/admin/app.js", None, None).await.unwrap().status(), StatusCode::OK);

    let code = web::new_login_code(&s.storage).await.unwrap();
    let resp = send("POST", "/admin/api/login", Some(json!({ "code": code })), None).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let set = resp.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
    assert!(set.contains("Path=/admin/") && set.contains("; Secure"), "{set}");
    let cookie = set.split(';').next().unwrap();
    let resp = send("GET", "/admin/api/overview", None, Some(cookie)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    served.abort();
    let _ = served.await;
    assert_eq!(send("GET", "/admin/", None, None).await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[test]
fn links_go_through_https_when_the_server_has_it() {
    let dir = data_dir("links");
    let mut config = ServerConfig::dev(dir, "127.0.0.1:8080".parse().unwrap());
    let listen = "127.0.0.1:8081".parse().unwrap();
    config.public_url = "https://sync.example.com".to_string();
    assert_eq!(
        web::login_links(&config, listen, "c"),
        ["https://sync.example.com/admin/#login=c", "http://127.0.0.1:8081/#login=c"]
    );
    config.public_url = "http://localhost:8080".to_string();
    assert_eq!(web::login_links(&config, listen, "c"), ["http://127.0.0.1:8081/#login=c"]);
}
