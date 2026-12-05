// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! `sara-sync-admin` with no command: the interactive admin screen in the
//! terminal. Everything works from the keyboard: a prompt at the bottom
//! takes `/commands` (with a menu as you type) and searches accounts,
//! ↑↓ and Enter pick, Esc goes back. It opens the SQLite database directly,
//! like the other admin commands, and reads it again every few seconds.

pub mod app;
pub mod data;
pub mod text;
pub mod ui;

use crate::clock::{Clock, SystemClock};
use crate::config::ServerConfig;
use crate::storage::sqlite::SqliteStorage;
use crate::storage::Storage;
use app::{App, Effect, Outcome};
use data::Admin;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};
use text::Lang;

/// How often the screen reads the database again.
const REFRESH: Duration = Duration::from_secs(5);

pub async fn run(
    storage: SqliteStorage,
    config: ServerConfig,
    lang: Option<String>,
) -> Result<(), String> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("the admin screen needs a terminal. For scripts use a command, such as \
                    `sara-sync-admin list-users` (all of them: `sara-sync-admin --help`)"
            .to_string());
    }
    storage.migrate().await.map_err(|e| format!("migrate: {e}"))?;
    // `sudo` drops the locale: then the system's (/etc/locale.conf) counts.
    let locale_conf = std::fs::read_to_string("/etc/locale.conf").unwrap_or_default();
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let locale = |k: &str| {
        env(k).or_else(|| match k {
            "LANG" | "LC_MESSAGES" => text::conf_value(&locale_conf, k),
            _ => None,
        })
    };
    let lang = Lang::detect(lang.as_deref(), locale);
    let theme = ui::Theme::detect(env);
    let admin = Admin::new(storage, config);
    let mut app = App::new(lang, SystemClock.now_ms());
    let first = admin.snapshot(app.now_ms).await;
    app.on_outcome(Outcome::Snapshot(first));

    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app, &admin, &theme).await;
    ratatui::restore();
    result
}

async fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    admin: &Admin,
    theme: &ui::Theme,
) -> Result<(), String> {
    let mut last_read = Instant::now();
    loop {
        app.tick(SystemClock.now_ms());
        terminal.draw(|f| ui::draw(f, app, theme)).map_err(|e| e.to_string())?;
        let mut effects = Vec::new();
        // Polling blocks this thread briefly; nothing else runs meanwhile.
        if event::poll(Duration::from_millis(250)).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let now = app.now_ms;
                    effects = app.on_key(key, &|| admin.default_backup_path(now));
                }
                _ => {}
            }
        }
        if last_read.elapsed() >= REFRESH {
            effects.push(Effect::Refresh);
        }
        while let Some(effect) = (!effects.is_empty()).then(|| effects.remove(0)) {
            let outcome = match effect {
                Effect::Quit => return Ok(()),
                Effect::Refresh => {
                    last_read = Instant::now();
                    Outcome::Snapshot(admin.snapshot(SystemClock.now_ms()).await)
                }
                Effect::CreateInvite { uses, days } => {
                    Outcome::InviteMade(admin.create_invite(uses, days).await)
                }
                Effect::SetSignup(r) => Outcome::SignupSet(r, admin.set_registration(r).await),
                Effect::ResetCode(email) => Outcome::ResetMade(admin.reset_code(&email).await),
                Effect::DeleteUser(email) => Outcome::UserDeleted(admin.delete_user(&email).await),
                Effect::DeleteInvite(id) => Outcome::InviteDeleted(admin.delete_invite(&id).await),
                Effect::Backup(path) => {
                    let r = admin.backup(&path).await;
                    Outcome::BackupSaved(path, r)
                }
                Effect::Copy(text) => {
                    copy(&text);
                    continue;
                }
            };
            effects.extend(app.on_outcome(outcome));
        }
    }
}

/// Puts `text` on the clipboard of the terminal (OSC 52; also over SSH).
fn copy(text: &str) {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64_std(text.as_bytes()));
    let _ = out.flush();
}

fn base64_std(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
