// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The interactive admin screen (`sara-sync-admin`): what it reads and does
//! on a SQLite file in a fresh data directory, the keys that drive it (no
//! terminal: key presses in, effects out), and how it draws in each language
//! (ratatui's TestBackend).

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use sara_sync_proto::discovery::Registration;
use sara_sync_server::admin;
use sara_sync_server::config::ServerConfig;
use sara_sync_server::storage::{DeviceRow, NewUser, Storage, StorageTx};
use sara_sync_server::tui::app::{App, Dialog, Effect, Outcome, Tab};
use sara_sync_server::tui::data::{ActionError, Admin};
use sara_sync_server::tui::text::Lang;
use sara_sync_server::tui::ui::{self, Theme};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

static DIRS: AtomicU32 = AtomicU32::new(0);

fn data_dir(tag: &str) -> PathBuf {
    let n = DIRS.fetch_add(1, Ordering::SeqCst);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("sara-sync-tui-tests")
        .join(format!("{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn user(email: &str, verified: bool) -> NewUser {
    NewUser {
        email: email.to_string(),
        auth_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".to_string(),
        kdf: r#"{"alg":"scrypt","n":131072,"r":8,"p":1,"salt":"c2FsdA"}"#.to_string(),
        wrapped_root_key: "d3JhcHBlZA".to_string(),
        recovery_wrapped_root_key: None,
        recovery_verifier_hash: None,
        sync_id: format!("sync-{email}"),
        verified,
        created_ms: 1_700_000_000_000,
    }
}

const NOW: i64 = 1_765_000_000_000;

/// A server with ann (two devices, one revoked) and bob (unverified).
async fn server(tag: &str) -> Admin {
    let dir = data_dir(tag);
    let mut config = ServerConfig::dev(dir, "127.0.0.1:8080".parse().unwrap());
    config.dev = false;
    config.public_url = "https://sync.example.com".to_string();
    config.registration = Registration::Invite;
    let storage = admin::open(&config).await.unwrap();
    storage.migrate().await.unwrap();
    let mut tx = storage.write(None).await.unwrap();
    let ann = tx.insert_user(&user("ann@example.com", true)).await.unwrap();
    tx.insert_user(&user("bob@example.com", false)).await.unwrap();
    for (id, seen, revoked) in [("d1", NOW - 180_000, None), ("d2", NOW, Some(NOW))] {
        tx.put_device(&DeviceRow {
            user: ann,
            id: id.to_string(),
            platform: "linux".to_string(),
            name_enc: None,
            schemas: "{}".to_string(),
            created_ms: NOW - 86_400_000,
            last_seen_ms: seen,
            revoked_ms: revoked,
        })
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    Admin::new(storage, config)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn no_backup() -> PathBuf {
    PathBuf::from("/srv/backup.db")
}

/// Presses keys; returns the effects of the last one.
fn press(app: &mut App, keys: &[KeyCode]) -> Vec<Effect> {
    let mut last = Vec::new();
    for k in keys {
        last = app.on_key(key(*k), &no_backup);
    }
    last
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        app.on_key(key(KeyCode::Char(c)), &no_backup);
    }
}

fn screen(app: &App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    let theme = Theme::detect(|k| (k == "TERM").then(|| "xterm-256color".to_string()));
    term.draw(|f| ui::draw(f, app, &theme)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[tokio::test]
async fn reads_the_server_and_carries_out_every_action() {
    let s = server("actions").await;
    let snap = s.snapshot(NOW).await.unwrap();
    assert_eq!(snap.server.public_url, "https://sync.example.com");
    assert_eq!((snap.totals.users, snap.totals.devices), (2, 1), "revoked devices don't count");
    assert!(snap.server.database_bytes > 0);
    let emails: Vec<_> = snap.users.iter().map(|u| u.email.as_str()).collect();
    assert_eq!(emails, ["ann@example.com", "bob@example.com"]);
    assert_eq!(snap.users[0].last_seen_ms, Some(NOW - 180_000));
    assert_eq!(snap.users[1].last_seen_ms, None);

    // reset codes and deleting accounts
    assert!(s.reset_code("ANN@example.com").await.unwrap().len() > 20);
    assert_eq!(s.reset_code("nobody@example.com").await, Err(ActionError::NoAccount));
    s.delete_user("Bob@Example.com").await.unwrap();
    assert_eq!(s.delete_user("bob@example.com").await, Err(ActionError::NoAccount));

    // invite codes
    let code = s.create_invite(3, Some(7)).await.unwrap();
    assert_eq!(code.len(), 14);
    assert!(s.create_invite(0, None).await.is_err());
    assert!(s.create_invite(1, Some(4000)).await.is_err());
    let snap = s.snapshot(NOW).await.unwrap();
    assert_eq!(snap.users.len(), 1);
    assert_eq!(snap.invites.len(), 1);
    assert_eq!(snap.invites[0].uses_left, 3);
    s.delete_invite(&snap.invites[0].id).await.unwrap();
    assert!(s.snapshot(NOW).await.unwrap().invites.is_empty());

    // who may sign up: the settings say invite until the screen chooses
    assert_eq!(snap.server.registration, Registration::Invite);
    s.set_registration(Registration::Open).await.unwrap();
    assert_eq!(s.snapshot(NOW).await.unwrap().server.registration, Registration::Open);

    // backups: never over a file, the default name moves on
    let path = s.default_backup_path(NOW);
    assert!(path.file_name().unwrap().to_string_lossy().starts_with("backup-"));
    s.backup(&path).await.unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"SQLite format 3\0"));
    assert_eq!(s.backup(&path).await, Err(ActionError::Exists));
    let next = s.default_backup_path(NOW);
    assert_ne!(next, path);
    assert!(next.to_string_lossy().ends_with("-2.db"));
}

#[tokio::test]
async fn keys_drive_every_action() {
    let s = server("keys").await;
    let mut app = App::new(Lang::En, NOW);
    app.on_outcome(Outcome::Snapshot(s.snapshot(NOW).await));
    assert!(app.loaded);

    // the slash menu filters as you type; Tab completes, Enter runs
    type_text(&mut app, "/in");
    assert_eq!(app.menu_items(), ["invite", "invites"]);
    press(&mut app, &[KeyCode::Down, KeyCode::Tab]);
    assert_eq!(app.prompt.text, "/invites ");
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!((app.tab, app.prompt.text.as_str()), (Tab::Invites, ""));

    // a new invite code: 5 uses, never expires
    type_text(&mut app, "/invite");
    press(&mut app, &[KeyCode::Enter]);
    assert!(matches!(app.dialog, Some(Dialog::NewInvite { .. })));
    press(&mut app, &[KeyCode::Backspace]);
    type_text(&mut app, "x5");
    press(&mut app, &[KeyCode::Down, KeyCode::Left, KeyCode::Left]);
    let effects = press(&mut app, &[KeyCode::Enter]);
    assert_eq!(effects, [Effect::CreateInvite { uses: 5, days: None }]);
    let code = s.create_invite(5, None).await;
    let effects = app.on_outcome(Outcome::InviteMade(code.clone()));
    assert_eq!(effects, [Effect::Refresh]);
    let Some(Dialog::Code { code: shown, .. }) = app.dialog.clone() else {
        panic!("{:?}", app.dialog)
    };
    assert_eq!(Ok(shown.clone()), code);
    assert_eq!(press(&mut app, &[KeyCode::Char('c')]), [Effect::Copy(shown)]);
    press(&mut app, &[KeyCode::Esc]);
    assert!(app.dialog.is_none());

    // 0 uses is refused in the dialog
    type_text(&mut app, "/invite");
    press(&mut app, &[KeyCode::Enter, KeyCode::Backspace]);
    type_text(&mut app, "0");
    assert!(press(&mut app, &[KeyCode::Enter]).is_empty());
    assert!(matches!(app.dialog, Some(Dialog::NewInvite { bad_uses: true, .. })));
    press(&mut app, &[KeyCode::Esc]);

    // /signup: invite codes off, from the invite codes view
    type_text(&mut app, "/signup");
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(app.dialog, Some(Dialog::Signup { choice: 0 }), "starts at the current one");
    assert!(screen(&app, 100, 30).contains("People with an invite code"));
    let effects = press(&mut app, &[KeyCode::Down, KeyCode::Enter]);
    assert_eq!(effects, [Effect::SetSignup(Registration::Open)]);
    let done = s.set_registration(Registration::Open).await;
    assert_eq!(app.on_outcome(Outcome::SignupSet(Registration::Open, done)), [Effect::Refresh]);
    assert!(app.dialog.is_none());
    assert_eq!(app.toast.as_ref().unwrap().text, "Sign-up: Anyone");
    let text = screen(&app, 100, 30);
    assert!(
        text.contains("Invite codes are off: anyone can create an account.  /signup"),
        "{text}"
    );
    // picking the current one changes nothing; Cancel too
    type_text(&mut app, "/signup");
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(app.dialog, Some(Dialog::Signup { choice: 1 }));
    assert!(press(&mut app, &[KeyCode::Enter]).is_empty());
    assert!(app.dialog.is_none());
    type_text(&mut app, "/signup");
    assert!(press(&mut app, &[KeyCode::Enter, KeyCode::Char('4')]).is_empty());
    assert!(app.dialog.is_none());
    type_text(&mut app, "/signup");
    let effects = press(&mut app, &[KeyCode::Enter, KeyCode::Char('1')]);
    assert_eq!(effects, [Effect::SetSignup(Registration::Invite)]);
    app.on_outcome(Outcome::SignupSet(Registration::Invite, Ok(())));

    // deleting the invite from its row
    app.on_outcome(Outcome::Snapshot(s.snapshot(NOW).await));
    let id = app.snap.invites[0].id.clone();
    assert_eq!(press(&mut app, &[KeyCode::Enter, KeyCode::Enter]), [Effect::DeleteInvite(id)]);

    // accounts: search, open, reset code
    press(&mut app, &[KeyCode::Esc, KeyCode::BackTab]);
    assert_eq!(app.tab, Tab::Accounts);
    type_text(&mut app, "bob");
    assert_eq!(app.visible_users().len(), 1);
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(app.dialog, Some(Dialog::Account { email: "bob@example.com".into(), choice: 0 }));
    let effects = press(&mut app, &[KeyCode::Enter, KeyCode::Enter]);
    assert_eq!(effects, [Effect::ResetCode("bob@example.com".into())]);
    app.on_outcome(Outcome::ResetMade(Ok("RESET".into())));
    assert!(matches!(&app.dialog, Some(Dialog::Code { code, .. }) if code == "RESET"));
    press(&mut app, &[KeyCode::Char('2')]);
    assert!(app.dialog.is_none());

    // deleting needs the email typed
    press(&mut app, &[KeyCode::Enter, KeyCode::Char('2')]);
    assert!(matches!(app.dialog, Some(Dialog::DeleteAccount { .. })));
    type_text(&mut app, "ann@example.com");
    assert!(press(&mut app, &[KeyCode::Enter]).is_empty());
    assert!(matches!(app.dialog, Some(Dialog::DeleteAccount { mismatch: true, .. })));
    let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
    app.on_key(ctrl_u, &no_backup);
    type_text(&mut app, "BOB@example.com");
    let effects = press(&mut app, &[KeyCode::Enter]);
    assert_eq!(effects, [Effect::DeleteUser("bob@example.com".into())]);
    let effects = app.on_outcome(Outcome::UserDeleted(s.delete_user("bob@example.com").await));
    assert_eq!(effects, [Effect::Refresh]);
    assert!(app.dialog.is_none() && app.toast.is_some());

    // /delete with no account to act on points at the accounts view
    press(&mut app, &[KeyCode::Esc, KeyCode::Tab]);
    type_text(&mut app, "/delete");
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.dialog.is_none());
    assert_eq!(app.tab, Tab::Accounts);

    // backup: the default path, editable
    type_text(&mut app, "/backup");
    press(&mut app, &[KeyCode::Enter]);
    assert!(
        matches!(&app.dialog, Some(Dialog::Backup { path, .. }) if path.text == "/srv/backup.db")
    );
    assert_eq!(press(&mut app, &[KeyCode::Enter]), [Effect::Backup("/srv/backup.db".into())]);
    app.on_outcome(Outcome::BackupSaved("/srv/backup.db".into(), Err(ActionError::Exists)));
    assert!(matches!(app.dialog, Some(Dialog::Backup { exists: true, .. })));
    press(&mut app, &[KeyCode::Esc]);

    // unknown commands say so; Ctrl+C clears, then quits
    type_text(&mut app, "/nope");
    assert!(press(&mut app, &[KeyCode::Enter]).is_empty());
    assert!(app.toast.is_some());
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(app.on_key(ctrl_c, &no_backup).is_empty());
    assert_eq!(app.on_key(ctrl_c, &no_backup), [Effect::Quit]);
}

/// Desktop, a phone in portrait (40×30) and landscape (64×15), the smallest.
const SIZES: [(u16, u16); 4] = [(100, 30), (40, 30), (64, 15), (ui::MIN_WIDTH, ui::MIN_HEIGHT)];

#[tokio::test]
async fn draws_every_view_and_dialog_in_four_languages() {
    let s = server("draw").await;
    s.create_invite(2, Some(30)).await.unwrap();
    let snap = s.snapshot(NOW).await;
    for (lang, words) in [
        (Lang::En, ["Overview", "Accounts", "Invite codes", "Synced items"]),
        (Lang::Ko, ["개요", "계정", "초대 코드", "동기화 항목"]),
        (Lang::Ja, ["概要", "アカウント", "招待コード", "同期項目"]),
        (Lang::Zh, ["概览", "账户", "邀请码", "同步项目"]),
    ] {
        let mut app = App::new(lang, NOW);
        app.on_outcome(Outcome::Snapshot(snap.clone()));
        let screen_text = screen(&app, 100, 30);
        for w in words {
            // CJK cells are drawn with a blank after each wide character.
            let compact: String = screen_text.replace(' ', "");
            assert!(compact.contains(&w.replace(' ', "")), "{lang:?} {w}\n{screen_text}");
        }
        assert!(screen_text.contains("https://sync.example.com"));
        for tab in [KeyCode::Tab, KeyCode::Tab] {
            press(&mut app, &[tab]);
            for (w, h) in SIZES {
                let text = screen(&app, w, h);
                assert!(text.contains("ann@example") || text.contains('#'), "{w}x{h}\n{text}");
            }
        }
        // every dialog draws, wide and at the smallest size (on accounts)
        press(&mut app, &[KeyCode::Tab, KeyCode::Tab]);
        assert_eq!(app.tab, Tab::Accounts);
        for cmd in ["/invite", "/signup", "/backup", "/help", "/reset", "/delete"] {
            type_text(&mut app, cmd);
            press(&mut app, &[KeyCode::Enter]);
            assert!(app.dialog.is_some(), "{lang:?} {cmd}");
            for (w, h) in SIZES {
                let text = screen(&app, w, h);
                // draws (with its border) at every size
                assert!(text.contains('│'), "{lang:?} {cmd} {w}x{h}\n{text}");
            }
            press(&mut app, &[KeyCode::Esc]);
        }
        // invite codes off or sign-up closed: the invite codes view says so first
        for r in [Registration::Open, Registration::Closed] {
            let mut off = App::new(lang, NOW);
            let mut snap = snap.clone().unwrap();
            snap.server.registration = r;
            off.on_outcome(Outcome::Snapshot(Ok(snap)));
            press(&mut off, &[KeyCode::BackTab]);
            assert_eq!(off.tab, Tab::Invites);
            for (w, h) in SIZES {
                let text = screen(&off, w, h);
                assert!(text.contains("/signup") && text.contains('#'), "{lang:?} {w}x{h}\n{text}");
            }
            if std::env::var_os("SARA_TUI_DUMP").is_some() {
                println!("{}", screen(&off, 40, 30));
                type_text(&mut off, "/signup");
                press(&mut off, &[KeyCode::Enter]);
                println!("{}", screen(&off, 40, 30));
                println!("{}", screen(&off, 100, 30));
            }
        }
        // a phone in portrait: the list stacks, every account and the dialog's choices show
        let narrow = screen(&app, 40, 30);
        assert!(
            narrow.contains("ann@example.com") && narrow.contains("bob@example.com"),
            "{narrow}"
        );
        press(&mut app, &[KeyCode::Enter]);
        assert!(matches!(app.dialog, Some(Dialog::Account { .. })));
        assert!(screen(&app, 100, 30).contains("linux"));
        let narrow = screen(&app, 40, 30);
        assert!(narrow.contains("linux") && narrow.contains("3. "), "{narrow}");
    }
    let app = App::new(Lang::En, NOW);
    assert!(screen(&app, 40, 10).contains("Make the window larger."));
    assert!(!screen(&app, 40, 30).contains("Make the window larger."));
}

/// Without a terminal the binary says to use the commands; they still work.
#[tokio::test]
async fn the_binary_without_a_terminal() {
    let dir = data_dir("binary");
    let bin = env!("CARGO_BIN_EXE_sara-sync-server");
    let out = tokio::process::Command::new(bin)
        .args(["admin", "--data", dir.to_str().unwrap()])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs a terminal"));
    let out = tokio::process::Command::new(bin)
        .args(["admin", "--data", dir.to_str().unwrap(), "invite", "--uses", "2"])
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim().len(), 14);
    // who may sign up: print, set (no settings here: invite)
    for (args, printed) in [(&[][..], "invite"), (&["open"][..], "open"), (&[][..], "open")] {
        let out = tokio::process::Command::new(bin)
            .args(["admin", "--data", dir.to_str().unwrap(), "signup"])
            .args(args)
            .env_remove("SARA_SYNC_REGISTRATION")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), printed);
    }
}
