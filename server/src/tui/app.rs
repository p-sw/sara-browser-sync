// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The admin screen's state and keys, without a terminal: a key gives
//! [`Effect`]s for the runner to carry out, and their results come back
//! through [`App::on_outcome`]. Tests drive it with key presses alone.

use super::data::{ActionError, InviteView, Snapshot, UserView};
use super::text::{fill, Lang, Text};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sara_sync_proto::discovery::Registration;
use std::path::{Path, PathBuf};

/// How long a message under the prompt stays.
const TOAST_MS: i64 = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Accounts,
    Invites,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Overview, Tab::Accounts, Tab::Invites];

    pub fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    fn step(self, by: isize) -> Tab {
        let n = Tab::ALL.len() as isize;
        Tab::ALL[((self.index() as isize + by).rem_euclid(n)) as usize]
    }
}

/// The slash commands, in menu order.
pub const COMMANDS: [&str; 10] = [
    "invite", "signup", "reset", "delete", "backup", "overview", "accounts", "invites", "help",
    "quit",
];

pub fn command_help(t: &Text, name: &str) -> &'static str {
    match name {
        "overview" => t.cmd_overview,
        "accounts" => t.cmd_accounts,
        "invites" => t.cmd_invites,
        "invite" => t.cmd_invite,
        "signup" => t.cmd_signup,
        "reset" => t.cmd_reset,
        "delete" => t.cmd_delete,
        "backup" => t.cmd_backup,
        "help" => t.cmd_help,
        _ => t.cmd_quit,
    }
}

/// The choices of `/signup`, in order (then Cancel).
pub const SIGNUP: [Registration; 3] =
    [Registration::Invite, Registration::Open, Registration::Closed];

/// Invite expiry choices (days; `None` = never).
pub const EXPIRY_DAYS: [Option<u32>; 5] = [None, Some(1), Some(7), Some(30), Some(90)];
const DEFAULT_EXPIRY: usize = 2;

/// One line of text with a cursor (in chars).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Input {
    pub text: String,
    pub cursor: usize,
}

impl Input {
    pub fn new(text: &str) -> Input {
        Input { text: text.to_string(), cursor: text.chars().count() }
    }

    fn byte(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(i, _)| i)
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn before_cursor(&self) -> &str {
        &self.text[..self.byte(self.cursor)]
    }

    fn clear(&mut self) {
        *self = Input::default();
    }

    /// Editing keys; true when the key was one.
    fn edit(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.len(),
            KeyCode::Char('u') if ctrl => {
                self.text = self.text[self.byte(self.cursor)..].to_string();
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let before: Vec<char> = self.before_cursor().chars().collect();
                let mut start = before.len();
                while start > 0 && before[start - 1] == ' ' {
                    start -= 1;
                }
                while start > 0 && before[start - 1] != ' ' {
                    start -= 1;
                }
                let (a, b) = (self.byte(start), self.byte(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor = start;
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                let at = self.byte(self.cursor);
                self.text.insert(at, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor -= 1;
            }
            KeyCode::Delete if self.cursor < self.len() => {
                let (a, b) = (self.byte(self.cursor), self.byte(self.cursor + 1));
                self.text.replace_range(a..b, "");
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.len(),
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// An account: its devices; reset code, delete, close.
    Account {
        email: String,
        choice: usize,
    },
    ConfirmReset {
        email: String,
        choice: usize,
    },
    /// Type the email to delete.
    DeleteAccount {
        email: String,
        input: Input,
        mismatch: bool,
    },
    /// Fields: 0 uses, 1 expiry, 2 the button.
    NewInvite {
        uses: Input,
        expiry: usize,
        focus: usize,
        bad_uses: bool,
    },
    /// A code shown once: copy, close.
    Code {
        title: &'static str,
        code: String,
        note: &'static str,
        choice: usize,
    },
    DeleteInvite {
        id: String,
        choice: usize,
    },
    /// Who may sign up: invite code, anyone, nobody; cancel.
    Signup {
        choice: usize,
    },
    Backup {
        path: Input,
        exists: bool,
    },
    Help,
}

impl Dialog {
    /// The choices of a dialog that has a list of them.
    pub fn choices(&self, t: &Text) -> Vec<&'static str> {
        match self {
            Dialog::Account { .. } => vec![t.action_reset, t.action_delete, t.close],
            Dialog::ConfirmReset { .. } => vec![t.reset_make, t.cancel],
            Dialog::Code { .. } => vec![t.copy, t.close],
            Dialog::DeleteInvite { .. } => vec![t.invite_delete, t.cancel],
            Dialog::Signup { .. } => {
                vec![t.signup_choice_invite, t.signup_choice_open, t.signup_choice_closed, t.cancel]
            }
            _ => Vec::new(),
        }
    }

    fn choice_mut(&mut self) -> Option<&mut usize> {
        match self {
            Dialog::Account { choice, .. }
            | Dialog::ConfirmReset { choice, .. }
            | Dialog::Code { choice, .. }
            | Dialog::DeleteInvite { choice, .. }
            | Dialog::Signup { choice } => Some(choice),
            _ => None,
        }
    }
}

/// Work for the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Quit,
    Refresh,
    CreateInvite {
        uses: u32,
        days: Option<u32>,
    },
    ResetCode(String),
    DeleteUser(String),
    DeleteInvite(String),
    SetSignup(Registration),
    Backup(PathBuf),
    /// Put text on the clipboard (OSC 52).
    Copy(String),
}

/// The result of an [`Effect`].
#[derive(Debug, Clone)]
pub enum Outcome {
    Snapshot(Result<Snapshot, ActionError>),
    InviteMade(Result<String, ActionError>),
    ResetMade(Result<String, ActionError>),
    UserDeleted(Result<(), ActionError>),
    InviteDeleted(Result<(), ActionError>),
    SignupSet(Registration, Result<(), ActionError>),
    BackupSaved(PathBuf, Result<(), ActionError>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    until_ms: i64,
}

pub struct App {
    pub lang: Lang,
    pub t: &'static Text,
    pub snap: Snapshot,
    pub loaded: bool,
    pub tab: Tab,
    pub prompt: Input,
    pub menu: usize,
    pub account: usize,
    pub invite: usize,
    /// Lines scrolled on the overview (a short window can't show it all).
    pub overview_scroll: u16,
    pub dialog: Option<Dialog>,
    pub toast: Option<Toast>,
    pub now_ms: i64,
}

impl App {
    pub fn new(lang: Lang, now_ms: i64) -> App {
        App {
            lang,
            t: lang.text(),
            snap: Snapshot::default(),
            loaded: false,
            tab: Tab::Overview,
            prompt: Input::default(),
            menu: 0,
            account: 0,
            invite: 0,
            overview_scroll: 0,
            dialog: None,
            toast: None,
            now_ms,
        }
    }

    pub fn tab_index(&self) -> usize {
        self.tab.index()
    }

    /// Advances the clock (toasts fade).
    pub fn tick(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
        if self.toast.as_ref().is_some_and(|t| t.until_ms <= now_ms) {
            self.toast = None;
        }
    }

    fn say(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toast = Some(Toast { text: text.into(), kind, until_ms: self.now_ms + TOAST_MS });
    }

    fn fail(&mut self, e: &ActionError) {
        let text = match e {
            ActionError::Busy => self.t.error_busy.to_string(),
            ActionError::NoAccount => self.t.error_no_account.to_string(),
            ActionError::Exists => self.t.backup_exists.to_string(),
            ActionError::Other(e) => e.clone(),
        };
        self.say(text, ToastKind::Error);
    }

    // --- what the screen shows ---------------------------------------------

    /// The search text on the accounts view (the prompt, unless a command).
    pub fn search(&self) -> Option<&str> {
        let text = self.prompt.text.trim();
        (self.tab == Tab::Accounts && !text.is_empty() && !text.starts_with('/')).then_some(text)
    }

    pub fn visible_users(&self) -> Vec<&UserView> {
        let search = self.search().map(str::to_lowercase);
        self.snap
            .users
            .iter()
            .filter(|u| search.as_deref().is_none_or(|s| u.email.contains(s)))
            .collect()
    }

    pub fn selected_user(&self) -> Option<&UserView> {
        self.visible_users().get(self.account).copied()
    }

    pub fn selected_invite(&self) -> Option<&InviteView> {
        self.snap.invites.get(self.invite)
    }

    pub fn user(&self, email: &str) -> Option<&UserView> {
        self.snap.users.iter().find(|u| u.email == email)
    }

    /// The slash menu: commands matching what is typed after `/`, while no
    /// space is typed.
    pub fn menu_items(&self) -> Vec<&'static str> {
        let Some(word) = self.prompt.text.strip_prefix('/') else { return Vec::new() };
        if word.contains(' ') || self.dialog.is_some() {
            return Vec::new();
        }
        let word = word.to_lowercase();
        let mut items: Vec<_> = COMMANDS.iter().copied().filter(|c| c.starts_with(&word)).collect();
        items.extend(
            COMMANDS.iter().copied().filter(|c| !c.starts_with(&word) && c.contains(&word)),
        );
        items
    }

    fn clamp(&mut self) {
        let users = self.visible_users().len();
        self.account = self.account.min(users.saturating_sub(1));
        self.invite = self.invite.min(self.snap.invites.len().saturating_sub(1));
        self.menu = self.menu.min(self.menu_items().len().saturating_sub(1));
    }

    // --- results ----------------------------------------------------------

    pub fn on_outcome(&mut self, outcome: Outcome) -> Vec<Effect> {
        let t = self.t;
        match outcome {
            Outcome::Snapshot(Ok(snap)) => {
                // Keep the same account selected when the list changes.
                let email = self.selected_user().map(|u| u.email.clone());
                self.snap = snap;
                self.loaded = true;
                if let Some(i) =
                    email.and_then(|e| self.visible_users().iter().position(|u| u.email == e))
                {
                    self.account = i;
                }
                if let Some(Dialog::Account { email, .. }) = &self.dialog
                    && self.user(email).is_none()
                {
                    self.dialog = None;
                }
                self.clamp();
                Vec::new()
            }
            Outcome::Snapshot(Err(e)) => {
                self.fail(&e);
                Vec::new()
            }
            Outcome::InviteMade(Ok(code)) => {
                self.dialog = Some(Dialog::Code {
                    title: t.invite_made_title,
                    code,
                    note: t.invite_made,
                    choice: 0,
                });
                vec![Effect::Refresh]
            }
            Outcome::ResetMade(Ok(code)) => {
                self.dialog = Some(Dialog::Code {
                    title: t.reset_made_title,
                    code,
                    note: t.reset_done,
                    choice: 0,
                });
                Vec::new()
            }
            Outcome::UserDeleted(Ok(())) | Outcome::InviteDeleted(Ok(())) => {
                self.dialog = None;
                self.say(t.deleted, ToastKind::Done);
                vec![Effect::Refresh]
            }
            Outcome::SignupSet(r, Ok(())) => {
                self.dialog = None;
                self.snap.server.registration = r;
                let who = signup_name(t, r);
                self.say(format!("{}: {who}", t.info_signup), ToastKind::Done);
                vec![Effect::Refresh]
            }
            Outcome::BackupSaved(path, Ok(())) => {
                self.dialog = None;
                let path = path.display().to_string();
                self.say(fill(t.backup_done, &[("path", &path)]), ToastKind::Done);
                vec![Effect::Refresh]
            }
            Outcome::BackupSaved(_, Err(ActionError::Exists)) => {
                if let Some(Dialog::Backup { exists, .. }) = &mut self.dialog {
                    *exists = true;
                }
                Vec::new()
            }
            Outcome::InviteMade(Err(e))
            | Outcome::ResetMade(Err(e))
            | Outcome::UserDeleted(Err(e))
            | Outcome::InviteDeleted(Err(e))
            | Outcome::SignupSet(_, Err(e))
            | Outcome::BackupSaved(_, Err(e)) => {
                self.dialog = None;
                self.fail(&e);
                vec![Effect::Refresh]
            }
        }
    }

    // --- keys ---------------------------------------------------------------

    /// `backup_path` gives the default backup file when `/backup` opens.
    pub fn on_key(&mut self, key: KeyEvent, backup_path: &dyn Fn() -> PathBuf) -> Vec<Effect> {
        let effects = if self.dialog.is_some() {
            self.dialog_key(key)
        } else {
            self.main_key(key, backup_path)
        };
        self.clamp();
        effects
    }

    fn main_key(&mut self, key: KeyEvent, backup_path: &dyn Fn() -> PathBuf) -> Vec<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let menu = self.menu_items();
        let empty = self.prompt.text.is_empty();
        match key.code {
            KeyCode::Char('c' | 'd') if ctrl => {
                if empty {
                    return vec![Effect::Quit];
                }
                self.prompt.clear();
            }
            KeyCode::Esc => self.prompt.clear(),
            KeyCode::Char('?') if empty => self.dialog = Some(Dialog::Help),
            KeyCode::Tab if !menu.is_empty() => {
                self.prompt = Input::new(&format!("/{} ", menu[self.menu.min(menu.len() - 1)]));
            }
            KeyCode::Tab => self.switch(self.tab.step(1)),
            KeyCode::BackTab => self.switch(self.tab.step(-1)),
            KeyCode::Left if empty => self.switch(self.tab.step(-1)),
            KeyCode::Right if empty => self.switch(self.tab.step(1)),
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                let by: isize = match key.code {
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -10,
                    _ => 10,
                };
                if !menu.is_empty() {
                    self.menu = step(self.menu, by, menu.len(), true);
                } else if self.tab == Tab::Accounts {
                    self.account = step(self.account, by, self.visible_users().len(), false);
                } else if self.tab == Tab::Invites {
                    self.invite = step(self.invite, by, self.snap.invites.len(), false);
                } else {
                    // The drawing stops it at the end.
                    let next = i32::from(self.overview_scroll) + by as i32;
                    self.overview_scroll = next.clamp(0, 200) as u16;
                }
            }
            KeyCode::Enter => {
                if self.prompt.text.trim_start().starts_with('/') {
                    return self.run_prompt(backup_path);
                }
                self.open_selected();
            }
            _ => {
                let before = self.prompt.text.clone();
                self.prompt.edit(&key);
                if self.prompt.text != before {
                    self.menu = 0;
                    if self.tab == Tab::Accounts {
                        self.account = 0;
                    }
                }
            }
        }
        Vec::new()
    }

    fn switch(&mut self, tab: Tab) {
        if self.tab != tab && self.search().is_some() {
            self.prompt.clear();
        }
        self.tab = tab;
    }

    fn open_selected(&mut self) {
        match self.tab {
            Tab::Accounts => {
                if let Some(u) = self.selected_user() {
                    self.dialog = Some(Dialog::Account { email: u.email.clone(), choice: 0 });
                }
            }
            Tab::Invites => {
                if let Some(i) = self.selected_invite() {
                    self.dialog = Some(Dialog::DeleteInvite { id: i.id.clone(), choice: 0 });
                }
            }
            Tab::Overview => {}
        }
    }

    /// Runs `/command [argument]` (the menu's pick while it shows).
    fn run_prompt(&mut self, backup_path: &dyn Fn() -> PathBuf) -> Vec<Effect> {
        let menu = self.menu_items();
        let text = self.prompt.text.trim().trim_start_matches('/').to_string();
        let (word, arg) = match text.split_once(' ') {
            Some((w, a)) => (w.to_lowercase(), a.trim().to_string()),
            None => (text.to_lowercase(), String::new()),
        };
        let name = if COMMANDS.contains(&word.as_str()) {
            Some(word.as_str())
        } else {
            menu.get(self.menu).copied()
        };
        let Some(name) = name else {
            self.say(self.t.no_command, ToastKind::Error);
            return Vec::new();
        };
        self.prompt.clear();
        self.menu = 0;
        match name {
            "overview" => self.switch(Tab::Overview),
            "accounts" => self.switch(Tab::Accounts),
            "invites" => self.switch(Tab::Invites),
            "invite" => {
                self.dialog = Some(Dialog::NewInvite {
                    uses: Input::new("1"),
                    expiry: DEFAULT_EXPIRY,
                    focus: 0,
                    bad_uses: false,
                });
            }
            "signup" => {
                let now = self.snap.server.registration;
                let choice = SIGNUP.iter().position(|r| *r == now).unwrap_or(0);
                self.dialog = Some(Dialog::Signup { choice });
            }
            "reset" | "delete" => {
                let email = if !arg.is_empty() {
                    Some(sara_sync_proto::account::normalize_email(&arg))
                } else if self.tab == Tab::Accounts {
                    self.selected_user().map(|u| u.email.clone())
                } else {
                    None
                };
                match email {
                    Some(email) if name == "reset" => {
                        self.dialog = Some(Dialog::ConfirmReset { email, choice: 0 })
                    }
                    Some(email) => {
                        self.dialog = Some(Dialog::DeleteAccount {
                            email,
                            input: Input::default(),
                            mismatch: false,
                        })
                    }
                    None => {
                        self.switch(Tab::Accounts);
                        self.say(self.t.pick_account, ToastKind::Done);
                    }
                }
            }
            "backup" => {
                let path = if arg.is_empty() { backup_path() } else { PathBuf::from(&arg) };
                self.dialog = Some(Dialog::Backup {
                    path: Input::new(&path.display().to_string()),
                    exists: false,
                });
            }
            "help" => self.dialog = Some(Dialog::Help),
            _ => return vec![Effect::Quit],
        }
        Vec::new()
    }

    fn dialog_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(dialog) = self.dialog.as_mut() else { return Vec::new() };
        if key.code == KeyCode::Esc || (ctrl && matches!(key.code, KeyCode::Char('c' | 'd'))) {
            self.dialog = None;
            return Vec::new();
        }
        if *dialog == Dialog::Help {
            self.dialog = None;
            return Vec::new();
        }
        // Lists of choices: ↑↓ (Tab), a number, Enter.
        let count = dialog.choices(self.t).len();
        let is_code = matches!(dialog, Dialog::Code { .. });
        if let Some(choice) = dialog.choice_mut() {
            match key.code {
                KeyCode::Up | KeyCode::BackTab | KeyCode::Left => {
                    *choice = step(*choice, -1, count, true)
                }
                KeyCode::Down | KeyCode::Tab | KeyCode::Right => {
                    *choice = step(*choice, 1, count, true)
                }
                KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < count => {
                    *choice = c as usize - '1' as usize;
                    return self.choose();
                }
                KeyCode::Char('c') if is_code => {
                    *choice = 0;
                    return self.choose();
                }
                KeyCode::Enter => return self.choose(),
                _ => {}
            }
            return Vec::new();
        }
        match dialog {
            Dialog::DeleteAccount { email, input, mismatch } => {
                if key.code == KeyCode::Enter {
                    let typed = sara_sync_proto::account::normalize_email(&input.text);
                    if typed == *email {
                        return vec![Effect::DeleteUser(email.clone())];
                    }
                    *mismatch = true;
                } else if input.edit(&key) {
                    *mismatch = false;
                }
            }
            Dialog::NewInvite { uses, expiry, focus, bad_uses } => match key.code {
                KeyCode::Enter => match uses.text.trim().parse::<u32>() {
                    Ok(n) if (1..=10_000).contains(&n) => {
                        return vec![Effect::CreateInvite { uses: n, days: EXPIRY_DAYS[*expiry] }];
                    }
                    _ => {
                        *bad_uses = true;
                        *focus = 0;
                    }
                },
                KeyCode::Up | KeyCode::BackTab => *focus = step(*focus, -1, 3, true),
                KeyCode::Down | KeyCode::Tab => *focus = step(*focus, 1, 3, true),
                KeyCode::Left if *focus == 1 => {
                    *expiry = step(*expiry, -1, EXPIRY_DAYS.len(), true)
                }
                KeyCode::Right if *focus == 1 => {
                    *expiry = step(*expiry, 1, EXPIRY_DAYS.len(), true)
                }
                KeyCode::Char(c) if *focus == 0 && !c.is_ascii_digit() && !ctrl => {}
                _ if *focus == 0 && uses.edit(&key) => *bad_uses = false,
                _ => {}
            },
            Dialog::Backup { path, exists } => {
                if key.code == KeyCode::Enter {
                    let p = path.text.trim();
                    if !p.is_empty() {
                        return vec![Effect::Backup(PathBuf::from(p))];
                    }
                } else if path.edit(&key) {
                    *exists = false;
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Enter on a dialog's list of choices.
    fn choose(&mut self) -> Vec<Effect> {
        let Some(dialog) = self.dialog.clone() else { return Vec::new() };
        match dialog {
            Dialog::Account { email, choice: 0 } => {
                self.dialog = Some(Dialog::ConfirmReset { email, choice: 0 })
            }
            Dialog::Account { email, choice: 1 } => {
                self.dialog =
                    Some(Dialog::DeleteAccount { email, input: Input::default(), mismatch: false })
            }
            Dialog::ConfirmReset { email, choice: 0 } => return vec![Effect::ResetCode(email)],
            Dialog::DeleteInvite { id, choice: 0 } => return vec![Effect::DeleteInvite(id)],
            Dialog::Signup { choice } if choice < SIGNUP.len() => {
                if SIGNUP[choice] == self.snap.server.registration {
                    self.dialog = None;
                } else {
                    return vec![Effect::SetSignup(SIGNUP[choice])];
                }
            }
            Dialog::Code { code, choice: 0, .. } => {
                self.say(self.t.copied, ToastKind::Done);
                return vec![Effect::Copy(code)];
            }
            _ => self.dialog = None,
        }
        Vec::new()
    }
}

/// "With an invite code", "Anyone", "Closed".
pub fn signup_name(t: &Text, r: Registration) -> &'static str {
    match r {
        Registration::Open => t.signup_open,
        Registration::Invite => t.signup_invite,
        Registration::Closed => t.signup_closed,
    }
}

/// Moves `i` by `by` in `0..len`, wrapping or stopping at the ends.
fn step(i: usize, by: isize, len: usize, wrap: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let next = i as isize + by;
    if wrap {
        next.rem_euclid(len as isize) as usize
    } else {
        next.clamp(0, len as isize - 1) as usize
    }
}

/// `<dir>/backup-<date>.db`, or `-2`, `-3` … when that file exists.
pub fn default_backup_path(dir: &Path, day: &str) -> PathBuf {
    let first = dir.join(format!("backup-{day}.db"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("backup-{day}-{n}.db"))).find(|p| !p.exists()).unwrap_or(first)
}
