// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! Drawing the admin screen: a header card, the view tabs, the view, and a
//! prompt at the bottom (a slash-command menu under it) that a dialog takes
//! the place of. Thin rounded borders, one accent colour, muted grey for
//! secondary text; the terminal's own background shows through, so it reads
//! well on dark and light terminals.

use super::app::{command_help, signup_name, App, Dialog, Tab, ToastKind, EXPIRY_DAYS};
use super::text::{self, fill};
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Padding, Paragraph, Row, Table, TableState};
use ratatui::Frame;
use sara_sync_proto::discovery::Registration;
use unicode_width::UnicodeWidthStr;

/// Smallest usable window (a phone's SSH app in portrait is about 40 wide).
pub const MIN_WIDTH: u16 = 30;
pub const MIN_HEIGHT: u16 = 14;
/// Below this content width lists stack into two lines per item and labels
/// go above their values.
const NARROW: u16 = 64;
/// Most slash-menu rows shown at once.
const MENU_ROWS: usize = 9;

/// Colours and glyphs for this terminal.
#[derive(Debug, Clone)]
pub struct Theme {
    pub accent: Color,
    pub on_accent: Color,
    pub muted: Color,
    pub border: Color,
    pub danger: Color,
    pub success: Color,
    pub warning: Color,
    pub pointer: &'static str,
    pub star: &'static str,
    pub border_type: BorderType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    True,
    Ansi256,
    Basic,
    Mono,
}

impl Theme {
    /// From `NO_COLOR`, `COLORTERM` and `TERM`. 24-bit colour when the
    /// terminal says so (sudo drops `COLORTERM`, so known terminals count by
    /// `TERM`), else the nearest of 256 colours; the Linux console gets the
    /// 16 basic ones and plain glyphs.
    pub fn detect(env: impl Fn(&str) -> Option<String>) -> Theme {
        let term = env("TERM").unwrap_or_default();
        let colorterm = env("COLORTERM").unwrap_or_default();
        let depth = if env("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            Depth::Mono
        } else if term == "linux" || term == "vt100" || term == "dumb" {
            Depth::Basic
        } else if colorterm == "truecolor"
            || colorterm == "24bit"
            || term.contains("direct")
            || ["alacritty", "kitty", "foot", "wezterm", "ghostty", "contour", "rio"]
                .iter()
                .any(|t| term.contains(t))
        {
            Depth::True
        } else {
            Depth::Ansi256
        };
        let ascii = term == "linux" || term == "vt100" || term == "dumb";
        let c = |hex: u32, basic: Color| color(depth, hex, basic);
        Theme {
            accent: c(0x7c8cff, Color::LightBlue),
            on_accent: c(0x0e101a, Color::Black),
            muted: c(0x8f93a3, Color::Gray),
            border: c(0x464a58, Color::DarkGray),
            danger: c(0xff6b6b, Color::LightRed),
            success: c(0x5fd38d, Color::LightGreen),
            warning: c(0xf5b84a, Color::Yellow),
            pointer: if ascii { ">" } else { "❯" },
            star: if ascii { "*" } else { "✻" },
            border_type: if ascii { BorderType::Plain } else { BorderType::Rounded },
        }
    }

    fn muted(&self) -> Style {
        Style::new().fg(self.muted)
    }

    fn accent(&self) -> Style {
        Style::new().fg(self.accent)
    }

    fn card(&self, color: Color) -> Block<'static> {
        Block::bordered()
            .border_type(self.border_type)
            .border_style(Style::new().fg(color))
            .padding(Padding::horizontal(1))
    }
}

fn color(depth: Depth, hex: u32, basic: Color) -> Color {
    let (r, g, b) = ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    match depth {
        Depth::True => Color::Rgb(r, g, b),
        Depth::Ansi256 => Color::Indexed(nearest_256(r, g, b)),
        Depth::Basic => basic,
        Depth::Mono => Color::Reset,
    }
}

/// The closest colour of xterm's 6×6×6 cube and grey ramp.
fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let dist = |a: [i32; 3]| {
        let d = [a[0] - i32::from(r), a[1] - i32::from(g), a[2] - i32::from(b)];
        d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
    };
    let level = |v: u8| (0..6).min_by_key(|&i| (LEVELS[i] - i32::from(v)).abs()).unwrap_or(0);
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = [LEVELS[ri], LEVELS[gi], LEVELS[bi]];
    let cube_index = 16 + 36 * ri + 6 * gi + bi;
    let avg = (i32::from(r) + i32::from(g) + i32::from(b)) / 3;
    let gi = ((avg - 8) / 10).clamp(0, 23);
    let grey = 8 + 10 * gi;
    if dist([grey; 3]) < dist(cube) {
        (232 + gi) as u8
    } else {
        cube_index as u8
    }
}

pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Breaks `text` into lines of at most `max` columns: at spaces, and
/// between wide (CJK) characters, which have no spaces between words.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut tokens: Vec<String> = Vec::new();
    for ch in text.chars() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) > 1;
        let new_token = ch == ' '
            || wide
            || tokens.last().is_none_or(|t| t == " " || width(t) > 1 && !t.is_ascii());
        if new_token {
            tokens.push(ch.to_string());
        } else if let Some(last) = tokens.last_mut() {
            last.push(ch);
        }
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for token in tokens {
        let tw = width(&token);
        if width(&line) + tw > max && !line.trim().is_empty() {
            lines.push(line.trim_end().to_string());
            line.clear();
            if token == " " {
                continue;
            }
        }
        if tw > max {
            for ch in token.chars() {
                if width(&line) + width(&ch.to_string()) > max {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
            continue;
        }
        line.push_str(&token);
    }
    if !line.trim().is_empty() {
        lines.push(line.trim_end().to_string());
    }
    lines
}

/// Joins as many leading `parts` as fit in `max` columns (at least the first,
/// cut with `…`).
fn fit(parts: &[String], sep: &str, max: usize) -> String {
    let mut out = String::new();
    for part in parts {
        let next = if out.is_empty() { part.clone() } else { format!("{out}{sep}{part}") };
        if width(&next) > max {
            break;
        }
        out = next;
    }
    if out.is_empty()
        && let Some(first) = parts.first()
    {
        out = cut(first, max);
    }
    out
}

/// `text` cut to `max` columns, ending in `…` when cut.
fn cut(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        if width(&out) + width(&ch.to_string()) + 1 > max {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

/// The part of an input that fits in `room` columns with the cursor in
/// view (`…` where text is cut off), and the cursor's column in it.
fn scroll(input: &super::app::Input, room: usize) -> (String, usize) {
    let room = room.max(2);
    let chars: Vec<char> = input.text.chars().collect();
    let cw = |c: &char| unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
    let mut start = 0;
    // Keep one column for the cursor past the end.
    while chars[start..input.cursor].iter().map(cw).sum::<usize>() + usize::from(start > 0) >= room
    {
        start += 1;
    }
    let mut shown = String::new();
    let mut used = 0;
    if start > 0 {
        shown.push('…');
        used = 1;
    }
    let col = used + chars[start..input.cursor].iter().map(cw).sum::<usize>();
    for c in &chars[start..] {
        if used + cw(c) > room {
            break;
        }
        shown.push(*c);
        used += cw(c);
    }
    (shown, col)
}

fn pad(s: &str, to: usize) -> String {
    format!("{s}{}", " ".repeat(to.saturating_sub(width(s))))
}

pub fn draw(f: &mut Frame, app: &App, th: &Theme) {
    let t = app.t;
    let full = f.area();
    if full.width < MIN_WIDTH || full.height < MIN_HEIGHT {
        let y = full.y + full.height / 2;
        let row = Rect { y, height: 1, ..full };
        f.render_widget(
            Paragraph::new(t.too_small).style(th.muted()).alignment(Alignment::Center),
            row,
        );
        return;
    }
    let margin = if full.width >= 50 { 1 } else { 0 };
    let area = full.inner(Margin { horizontal: margin, vertical: 0 });
    let inner_width = usize::from(area.width.saturating_sub(4));
    let (dialog_lines, dialog_cursor) = match &app.dialog {
        Some(d) => dialog(app, th, d, inner_width),
        None => (Vec::new(), None),
    };
    let menu = app.menu_items();
    let bottom_height = if app.dialog.is_some() {
        dialog_lines.len() as u16 + 2
    } else {
        3 + menu.len().min(MENU_ROWS) as u16
    };
    // Short windows drop the gaps, then the header card, before the view
    // or a dialog loses lines.
    let gap = u16::from(area.height >= 22);
    let fixed = bottom_height + 2 + 2 * gap;
    let header_height = if area.height >= fixed + 4 + 8 { 4 } else { 0 };
    let [header, _, tabs, _, content, bottom, hint] = Layout::vertical([
        Constraint::Length(header_height),
        Constraint::Length(gap.min(header_height)),
        Constraint::Length(1),
        Constraint::Length(gap),
        Constraint::Fill(1),
        Constraint::Length(bottom_height),
        Constraint::Length(1),
    ])
    .areas(area);

    if header_height > 0 {
        draw_header(f, app, th, header);
    }
    draw_tabs(f, app, th, tabs);
    let content = content.inner(Margin { horizontal: margin, vertical: 0 });
    if !app.loaded {
        f.render_widget(Paragraph::new("…").style(th.muted()), content);
    } else {
        match app.tab {
            Tab::Overview => draw_overview(f, app, th, content),
            Tab::Accounts => draw_accounts(f, app, th, content),
            Tab::Invites => draw_invites(f, app, th, content),
        }
    }

    if let Some(d) = &app.dialog {
        let danger = matches!(d, Dialog::DeleteAccount { .. } | Dialog::DeleteInvite { .. });
        let block = th.card(if danger { th.danger } else { th.accent });
        let inner = block.inner(bottom);
        f.render_widget(Paragraph::new(dialog_lines).block(block), bottom);
        if let Some((line, col)) = dialog_cursor {
            f.set_cursor_position(Position { x: inner.x + col, y: inner.y + line });
        }
    } else {
        draw_prompt(f, app, th, bottom, &menu);
    }
    draw_hint(f, app, th, hint);
}

fn draw_header(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    let block = th.card(th.accent);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let s = &app.snap.server;
    let title = Line::from(vec![
        Span::styled(format!("{} ", th.star), th.accent()),
        Span::styled(t.title, Style::new().add_modifier(Modifier::BOLD)),
    ]);
    let mut details = Vec::new();
    if app.loaded {
        if !s.public_url.is_empty() {
            details.push(s.public_url.clone());
        }
        details.push(format!("{}: {}", t.info_signup, signup_name(t, s.registration)));
        details.push(s.data_dir.display().to_string());
    }
    let details = Line::styled(fit(&details, "  ·  ", usize::from(inner.width)), th.muted());
    f.render_widget(Paragraph::new(vec![title, details]), inner);
    let version = Line::styled(format!("v{}", s.version), th.muted());
    if usize::from(inner.width) < width(t.title) + 12 {
        return;
    }
    f.render_widget(Paragraph::new(version).alignment(Alignment::Right), inner);
}

fn draw_tabs(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    let tabs: Vec<(Tab, &str, Option<usize>)> = Tab::ALL
        .iter()
        .map(|&tab| match tab {
            Tab::Overview => (tab, t.tab_overview, None),
            Tab::Accounts => (tab, t.tab_accounts, Some(app.snap.users.len())),
            Tab::Invites => (tab, t.tab_invites, Some(app.snap.invites.len())),
        })
        .collect();
    let selected = Style::new().fg(th.on_accent).bg(th.accent).bold();
    // Every tab with its count; then without counts; then only the open one.
    for (counts, gap) in [(true, "  "), (false, " ")] {
        let mut spans = Vec::new();
        for (tab, name, count) in &tabs {
            let label = match count.filter(|_| app.loaded && counts) {
                Some(n) => format!(" {name}  {n} "),
                None => format!(" {name} "),
            };
            let style = if *tab == app.tab { selected } else { th.muted() };
            spans.push(Span::styled(label, style));
            spans.push(Span::raw(gap));
        }
        let line = Line::from(spans);
        if line.width() <= usize::from(area.width) {
            f.render_widget(Paragraph::new(line), area);
            return;
        }
    }
    let (_, name, count) = tabs.iter().find(|(tab, ..)| *tab == app.tab).expect("open tab");
    let label = match count.filter(|_| app.loaded) {
        Some(n) => format!(" {name}  {n} "),
        None => format!(" {name} "),
    };
    let position = format!("  {}/{}  Tab ›", app.tab_index() + 1, tabs.len());
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(label, selected),
            Span::styled(position, th.muted()),
        ])),
        area,
    );
}

fn draw_overview(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    let totals = &app.snap.totals;
    let stats = [
        (t.stat_users, text::number(totals.users as u64)),
        (t.stat_devices, text::number(totals.devices as u64)),
        (t.stat_records, text::number(totals.records)),
        (t.stat_bytes, text::bytes(totals.bytes)),
    ];
    let max = usize::from(area.width);
    let mut lines: Vec<Line> = Vec::new();
    // Four cards in a row, two by two, or (narrow) one line each.
    let cards_height = match area.width {
        w if w >= 4 * 18 + 3 => 4,
        w if w >= 44 => 8,
        _ => 0,
    };
    // Short windows: lines, so the numbers stay in view.
    let cards_height = if area.height >= cards_height + 8 { cards_height } else { 0 };
    if cards_height == 0 {
        let lw = stats.iter().map(|(l, _)| width(l)).max().unwrap_or(0) + 3;
        for (label, value) in &stats {
            lines.push(Line::from(vec![
                Span::styled(pad(label, lw), th.muted()),
                Span::styled(value.clone(), Style::new().bold()),
            ]));
        }
        lines.push(Line::default());
    }
    let [cards, _, rest] = Layout::vertical([
        Constraint::Length(cards_height),
        Constraint::Length(u16::from(cards_height > 0)),
        Constraint::Fill(1),
    ])
    .areas(area);
    if cards_height > 0 {
        let cells: Vec<Rect> = if cards_height == 4 {
            Layout::horizontal([Constraint::Fill(1); 4]).spacing(1).split(cards).to_vec()
        } else {
            let rows: [Rect; 2] = Layout::vertical([Constraint::Length(4); 2]).areas(cards);
            rows.iter()
                .flat_map(|r| {
                    Layout::horizontal([Constraint::Fill(1); 2]).spacing(1).split(*r).to_vec()
                })
                .collect()
        };
        for ((label, value), cell) in stats.iter().zip(cells) {
            let lines = vec![Line::styled(*label, th.muted()), Line::from(value.clone().bold())];
            f.render_widget(Paragraph::new(lines).block(th.card(th.border)), cell);
        }
    }

    let s = &app.snap.server;
    let rows = [
        (t.info_version, format!("{} · protocol {}", s.version, s.protocol)),
        (t.info_address, s.public_url.clone()),
        (t.info_signup, signup_name(t, s.registration).to_string()),
        (t.info_data, s.data_dir.display().to_string()),
        (t.info_db, text::bytes(s.database_bytes)),
    ];
    let label_width = rows.iter().map(|(l, _)| width(l)).max().unwrap_or(0) + 4;
    lines.push(Line::from(t.info_title.bold()));
    lines.push(Line::default());
    let stacked = rows.iter().any(|(_, v)| label_width + width(v) > max);
    for (label, value) in rows {
        if stacked {
            // Narrow: the label above its value.
            lines.push(Line::styled(label, th.muted()));
            lines.push(Line::raw(format!("  {}", cut(&value, max.saturating_sub(2)))));
        } else {
            lines.push(Line::from(vec![
                Span::styled(pad(label, label_width), th.muted()),
                Span::raw(value),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(Line::from(t.backup_title.bold()));
    lines.push(Line::default());
    let text = format!("{}  /backup", t.backup_text);
    for l in wrap(&text, max) {
        match l.strip_suffix("/backup") {
            Some(before) => lines.push(Line::from(vec![
                Span::styled(before.to_string(), th.muted()),
                Span::styled("/backup", th.accent()),
            ])),
            None => lines.push(Line::styled(l, th.muted())),
        }
    }
    // ↑↓ scroll what doesn't fit (narrow windows stack the rows).
    let over = (lines.len() as u16).saturating_sub(rest.height);
    let scroll = app.overview_scroll.min(over);
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), rest);
}

fn header_row<'a>(th: &Theme, cells: &[&'a str]) -> Row<'a> {
    let mut row = vec![Cell::from("")];
    row.extend(cells.iter().map(|c| Cell::from(Span::styled(*c, th.muted()))));
    Row::new(row).bottom_margin(1)
}

/// Column widths: the widest cell or header; `fill` takes the rest.
fn widths(rows: &[Vec<String>], header: &[&str], fill_col: usize) -> Vec<Constraint> {
    let mut out = vec![Constraint::Length(1)];
    for (i, h) in header.iter().enumerate() {
        let w = rows.iter().map(|r| width(&r[i])).chain([width(h)]).max().unwrap_or(0);
        out.push(if i == fill_col {
            Constraint::Min(w.min(40) as u16)
        } else {
            Constraint::Length(w as u16)
        });
    }
    out
}

fn draw_accounts(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    let users = app.visible_users();
    if users.is_empty() {
        let text = if app.snap.users.is_empty() { t.accounts_empty } else { t.accounts_no_match };
        f.render_widget(Paragraph::new(text).style(th.muted()), area);
        return;
    }
    if area.width < NARROW {
        let items = users
            .iter()
            .map(|u| {
                let mut first = vec![Span::raw(u.email.clone())];
                if !u.verified {
                    first.push(Span::styled(
                        format!("  {}", t.unverified),
                        Style::new().fg(th.warning),
                    ));
                }
                let seen =
                    u.last_seen_ms.map_or(t.never.to_string(), |ms| text::ago(t, ms, app.now_ms));
                let second = format!(
                    "{} {}  ·  {seen}  ·  {}",
                    t.col_devices,
                    u.devices.len(),
                    text::bytes(u.bytes)
                );
                (first, second)
            })
            .collect();
        draw_stacked(f, th, area, items, app.account);
        return;
    }
    let mut header = vec![t.col_email, t.col_devices, t.col_last_sync, t.col_data, t.col_created];
    let keep = if area.width >= 92 {
        5
    } else if area.width >= 74 {
        4
    } else {
        3
    };
    header.truncate(keep);
    let cells: Vec<Vec<String>> = users
        .iter()
        .map(|u| {
            let email =
                if u.verified { u.email.clone() } else { format!("{}  {}", u.email, t.unverified) };
            let mut row = vec![
                email,
                text::number(u.devices.len() as u64),
                u.last_seen_ms.map_or(t.never.to_string(), |ms| text::ago(t, ms, app.now_ms)),
                text::bytes(u.bytes),
                text::date(u.created_ms),
            ];
            row.truncate(keep);
            row
        })
        .collect();
    let rows = users.iter().zip(&cells).enumerate().map(|(i, (u, row))| {
        let selected = i == app.account;
        let mut out =
            vec![Cell::from(Span::styled(if selected { th.pointer } else { " " }, th.accent()))];
        for (c, value) in row.iter().enumerate() {
            let cell = if c == 0 {
                let style = if selected { th.accent().bold() } else { Style::new() };
                let mut spans = vec![Span::styled(u.email.clone(), style)];
                if !u.verified {
                    spans.push(Span::styled(
                        format!("  {}", t.unverified),
                        Style::new().fg(th.warning),
                    ));
                }
                Line::from(spans)
            } else {
                let style = if selected { Style::new() } else { th.muted() };
                Line::styled(value.clone(), style)
            };
            out.push(Cell::from(cell));
        }
        Row::new(out)
    });
    let table = Table::new(rows, widths(&cells, &header, 0))
        .header(header_row(th, &header))
        .column_spacing(3);
    let mut state = TableState::default().with_selected(Some(app.account));
    f.render_stateful_widget(table, area, &mut state);
}

fn draw_invites(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    // Invite codes off (anyone signs up) or sign-up closed: say so first.
    let off = match app.snap.server.registration {
        Registration::Invite => None,
        Registration::Open => Some(t.invites_off),
        Registration::Closed => Some(t.invites_closed),
    };
    let note_lines: Vec<Line> = match off {
        None => vec![Line::styled(t.invites_note, th.muted())],
        Some(off) => wrap(&format!("{off}  /signup"), usize::from(area.width))
            .into_iter()
            .map(|l| match l.strip_suffix("/signup") {
                Some(before) => Line::from(vec![
                    Span::styled(before.to_string(), Style::new().fg(th.warning)),
                    Span::styled("/signup", th.accent()),
                ]),
                None => Line::styled(l, Style::new().fg(th.warning)),
            })
            .collect(),
    };
    let [note, _, list] = Layout::vertical([
        Constraint::Length(note_lines.len() as u16),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(note_lines), note);
    if app.snap.invites.is_empty() {
        let line = Line::from(vec![
            Span::styled(format!("{}  ", t.invites_empty), th.muted()),
            Span::styled("/invite", th.accent()),
        ]);
        f.render_widget(Paragraph::new(line), list);
        return;
    }
    if area.width < NARROW {
        let items = app
            .snap
            .invites
            .iter()
            .map(|i| {
                let first = vec![
                    Span::raw(format!("#{}", &i.id[..i.id.len().min(8)])),
                    Span::styled(format!("  ·  {} {}", t.col_uses_left, i.uses_left), th.muted()),
                ];
                let expires = i.expires_ms.map_or(t.never.to_string(), text::date_time);
                (first, format!("{} {expires}", t.col_expires))
            })
            .collect();
        draw_stacked(f, th, list, items, app.invite);
        return;
    }
    let header = [t.col_code, t.col_uses_left, t.col_expires, t.col_created];
    let cells: Vec<Vec<String>> = app
        .snap
        .invites
        .iter()
        .map(|i| {
            vec![
                format!("#{}", &i.id[..i.id.len().min(8)]),
                text::number(u64::from(i.uses_left)),
                i.expires_ms.map_or(t.never.to_string(), text::date_time),
                text::date(i.created_ms),
            ]
        })
        .collect();
    let rows = cells.iter().enumerate().map(|(i, row)| {
        let selected = i == app.invite;
        let mut out =
            vec![Cell::from(Span::styled(if selected { th.pointer } else { " " }, th.accent()))];
        for (c, value) in row.iter().enumerate() {
            let style = match (selected, c) {
                (true, 0) => th.accent().bold(),
                (true, _) => Style::new(),
                (false, _) => th.muted(),
            };
            out.push(Cell::from(Span::styled(value.clone(), style)));
        }
        Row::new(out)
    });
    let mut constraints = widths(&cells, &header, usize::MAX);
    constraints.push(Constraint::Fill(1));
    let table = Table::new(rows, constraints).header(header_row(th, &header)).column_spacing(4);
    let mut state = TableState::default().with_selected(Some(app.invite));
    f.render_stateful_widget(table, list, &mut state);
}

/// A narrow list: each item a line (bold and accent when selected) and a
/// muted line under it, a blank line between items when there is room.
fn draw_stacked(
    f: &mut Frame,
    th: &Theme,
    area: Rect,
    items: Vec<(Vec<Span<'static>>, String)>,
    selected: usize,
) {
    let per = if area.height >= 9 { 3 } else { 2 };
    let visible = (usize::from(area.height) + 1) / per;
    let offset = (selected + 1).saturating_sub(visible.max(1));
    let max = usize::from(area.width).saturating_sub(2);
    let mut lines = Vec::new();
    for (i, (first, second)) in items.into_iter().enumerate().skip(offset).take(visible) {
        let on = i == selected;
        let mut line =
            vec![Span::styled(if on { th.pointer } else { " " }, th.accent()), Span::raw(" ")];
        line.extend(first.into_iter().enumerate().map(|(n, span)| match (on, n) {
            (true, 0) => span.style(th.accent().bold()),
            _ => span,
        }));
        lines.push(Line::from(line));
        lines.push(Line::styled(format!("  {}", cut(&second, max)), th.muted()));
        if per == 3 {
            lines.push(Line::default());
        }
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_prompt(f: &mut Frame, app: &App, th: &Theme, area: Rect, menu: &[&'static str]) {
    let t = app.t;
    let [input, list] = Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(area);
    let block = th.card(th.border);
    let inner = block.inner(input);
    let caret = Span::styled(format!("{} ", th.pointer), th.muted());
    let line = if app.prompt.text.is_empty() {
        let hint = if app.tab == Tab::Accounts { t.prompt_hint_accounts } else { t.prompt_hint };
        let room = usize::from(inner.width).saturating_sub(2);
        Line::from(vec![caret, Span::styled(cut(hint, room), th.muted())])
    } else {
        let (shown, _) = scroll(&app.prompt, usize::from(inner.width).saturating_sub(2));
        Line::from(vec![caret, Span::raw(shown)])
    };
    f.render_widget(Paragraph::new(line).block(block), input);
    let (_, col) = scroll(&app.prompt, usize::from(inner.width).saturating_sub(2));
    let x = inner.x + 2 + col as u16;
    f.set_cursor_position(Position { x: x.min(inner.right().saturating_sub(1)), y: inner.y });

    if menu.is_empty() {
        return;
    }
    let name_width = if area.width < NARROW { 12 } else { COMMAND_WIDTH };
    let start = app.menu.saturating_sub(MENU_ROWS - 1);
    let lines: Vec<Line> = menu
        .iter()
        .enumerate()
        .skip(start)
        .take(MENU_ROWS)
        .map(|(i, name)| {
            let (name_style, help_style) = if i == app.menu {
                (th.accent().bold(), th.accent())
            } else {
                (Style::new(), th.muted())
            };
            Line::from(vec![
                Span::raw("  "),
                Span::styled(pad(&format!("/{name}"), name_width), name_style),
                Span::styled(command_help(t, name), help_style),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), list);
}

const COMMAND_WIDTH: usize = 14;

fn draw_hint(f: &mut Frame, app: &App, th: &Theme, area: Rect) {
    let t = app.t;
    let margin = if area.width >= 50 { 2 } else { 1 };
    let area = area.inner(Margin { horizontal: margin, vertical: 0 });
    let max = usize::from(area.width);
    if let Some(toast) = &app.toast {
        let (mark, color) = match toast.kind {
            ToastKind::Done => ("✓", th.success),
            ToastKind::Error => ("✗", th.danger),
        };
        let line = Line::from(vec![
            Span::styled(format!("{mark} "), Style::new().fg(color)),
            Span::styled(cut(&toast.text, max.saturating_sub(2)), Style::new().fg(color)),
        ]);
        f.render_widget(Paragraph::new(line), area);
        return;
    }
    let hint = match &app.dialog {
        None if !app.menu_items().is_empty() => t.hint_menu.to_string(),
        None => t.hint_shortcuts.to_string(),
        Some(Dialog::Help) => t.hint_close.to_string(),
        Some(Dialog::NewInvite { .. }) => format!("{} · {}", t.hint_choose, t.hint_change),
        Some(Dialog::DeleteAccount { .. } | Dialog::Backup { .. }) => t.hint_confirm.to_string(),
        Some(_) => t.hint_choose.to_string(),
    };
    // As many of the hint's parts as fit.
    let parts: Vec<String> = hint.split(" · ").map(str::to_string).collect();
    let hint = fit(&parts, " · ", max);
    let count = format!("{} / {}", app.visible_users().len(), app.snap.users.len());
    f.render_widget(Paragraph::new(hint.clone()).style(th.muted()), area);
    if app.dialog.is_none() && app.search().is_some() && width(&hint) + width(&count) + 2 <= max {
        f.render_widget(Paragraph::new(count).style(th.muted()).alignment(Alignment::Right), area);
    }
}

/// A dialog's lines and where its text cursor goes (line, column).
fn dialog(
    app: &App,
    th: &Theme,
    d: &Dialog,
    max: usize,
) -> (Vec<Line<'static>>, Option<(u16, u16)>) {
    let t = app.t;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cursor = None;
    let title = |s: String, color: Option<Color>| {
        let style = color.map_or(Style::new(), |c| Style::new().fg(c));
        Line::from(Span::styled(s, style.bold()))
    };
    let para = |lines: &mut Vec<Line<'static>>, s: &str, style: Style| {
        for l in wrap(s, max) {
            lines.push(Line::styled(l, style));
        }
    };
    let choices = |lines: &mut Vec<Line<'static>>, choice: usize, danger_first: bool| {
        for (i, label) in d.choices(t).iter().enumerate() {
            let text = format!("{}. {label}", i + 1);
            if i == choice {
                let color = if danger_first && i == 0 { th.danger } else { th.accent };
                lines.push(Line::from(vec![
                    Span::styled(format!("{} ", th.pointer), Style::new().fg(color)),
                    Span::styled(text, Style::new().fg(color).bold()),
                ]));
            } else {
                lines.push(Line::from(format!("  {text}")));
            }
        }
    };
    let input_line = |lines: &mut Vec<Line<'static>>,
                      cursor: &mut Option<(u16, u16)>,
                      input: &super::app::Input| {
        let caret = format!("{} ", th.pointer);
        let (shown, col) = scroll(input, max.saturating_sub(width(&caret)));
        *cursor = Some((lines.len() as u16, (width(&caret) + col) as u16));
        lines.push(Line::from(vec![Span::styled(caret, th.accent()), Span::raw(shown)]));
    };
    match d {
        Dialog::Account { email, choice } => {
            let user = app.user(email);
            let mut head = vec![Span::styled(email.clone(), Style::new().bold())];
            if user.is_some_and(|u| !u.verified) {
                head.push(Span::styled(format!("  {}", t.unverified), Style::new().fg(th.warning)));
            }
            lines.push(Line::from(head));
            if let Some(u) = user {
                let facts = format!(
                    "{} {}  ·  {} {}  ·  {} {}",
                    t.col_created,
                    text::date(u.created_ms),
                    t.stat_records,
                    text::number(u.records),
                    t.col_data,
                    text::bytes(u.bytes)
                );
                para(&mut lines, &facts, th.muted());
                lines.push(Line::default());
                lines.push(Line::from(t.col_devices.bold()));
                if u.devices.is_empty() {
                    lines.push(Line::styled(format!("  {}", t.no_devices), th.muted()));
                }
                let pw = u.devices.iter().map(|d| width(&d.platform)).max().unwrap_or(0) + 3;
                for dev in &u.devices {
                    let added = fill(t.device_added, &[("date", &text::date(dev.created_ms))]);
                    let seen = fill(
                        t.device_seen,
                        &[("when", &text::ago(t, dev.last_seen_ms, app.now_ms))],
                    );
                    let facts = format!("{added}  ·  {seen}");
                    if 2 + pw + width(&facts) <= max {
                        lines.push(Line::from(vec![
                            Span::raw(format!("  {}", pad(&dev.platform, pw))),
                            Span::styled(facts, th.muted()),
                        ]));
                    } else {
                        // Narrow: the platform, then its dates under it.
                        lines.push(Line::raw(format!("  {}", dev.platform)));
                        for l in wrap(&format!("{added} · {seen}"), max.saturating_sub(4)) {
                            lines.push(Line::styled(format!("    {l}"), th.muted()));
                        }
                    }
                }
            }
            lines.push(Line::default());
            choices(&mut lines, *choice, false);
        }
        Dialog::ConfirmReset { email, choice } => {
            lines.push(title(fill(t.reset_title, &[("email", email)]), None));
            lines.push(Line::default());
            para(&mut lines, t.reset_text, th.muted());
            lines.push(Line::default());
            choices(&mut lines, *choice, false);
        }
        Dialog::DeleteAccount { email, input, mismatch } => {
            lines.push(title(fill(t.delete_title, &[("email", email)]), Some(th.danger)));
            lines.push(Line::default());
            para(&mut lines, t.delete_text, th.muted());
            lines.push(Line::default());
            input_line(&mut lines, &mut cursor, input);
            if *mismatch {
                lines.push(Line::styled(t.delete_mismatch, Style::new().fg(th.danger)));
            }
        }
        Dialog::NewInvite { uses, expiry, focus, bad_uses } => {
            lines.push(title(t.invite_new_title.to_string(), None));
            lines.push(Line::default());
            let lw = width(t.invite_uses).max(width(t.invite_expires)) + 3;
            let field = |i: usize, label: &str| {
                let selected = *focus == i;
                vec![
                    Span::styled(
                        if selected { format!("{} ", th.pointer) } else { "  ".into() },
                        th.accent(),
                    ),
                    Span::styled(pad(label, lw), if selected { th.accent() } else { th.muted() }),
                ]
            };
            let mut uses_line = field(0, t.invite_uses);
            let before: usize = uses_line.iter().map(|s| width(&s.content)).sum();
            if *focus == 0 {
                cursor = Some((lines.len() as u16, (before + width(uses.before_cursor())) as u16));
            }
            uses_line.push(Span::styled(uses.text.clone(), Style::new().bold()));
            lines.push(Line::from(uses_line));
            let choice = match EXPIRY_DAYS[*expiry] {
                None => t.expires_never.to_string(),
                Some(n) => fill(t.days, &[("n", &n.to_string())]),
            };
            let mut exp = field(1, t.invite_expires);
            let arrows = if *focus == 1 { th.accent() } else { th.muted() };
            exp.push(Span::styled("‹ ", arrows));
            exp.push(Span::styled(choice, Style::new().bold()));
            exp.push(Span::styled(" ›", arrows));
            lines.push(Line::from(exp));
            lines.push(Line::default());
            if *focus == 2 {
                lines.push(Line::from(vec![
                    Span::styled(format!("{} ", th.pointer), th.accent()),
                    Span::styled(t.invite_make, th.accent().bold()),
                ]));
            } else {
                lines.push(Line::from(format!("  {}", t.invite_make)));
            }
            if *bad_uses {
                lines.push(Line::styled(t.invite_uses_bad, Style::new().fg(th.danger)));
            }
        }
        Dialog::Code { title: heading, code, note, choice } => {
            lines.push(title(heading.to_string(), None));
            lines.push(Line::default());
            for part in wrap(code, max.saturating_sub(2)) {
                lines.push(Line::from(Span::styled(format!("  {part}"), th.accent().bold())));
            }
            lines.push(Line::default());
            para(&mut lines, note, th.muted());
            lines.push(Line::default());
            choices(&mut lines, *choice, false);
        }
        Dialog::DeleteInvite { id, choice } => {
            lines.push(title(t.invite_delete_title.to_string(), Some(th.danger)));
            lines.push(Line::default());
            if let Some(i) = app.snap.invites.iter().find(|i| i.id == *id) {
                let expires = i.expires_ms.map_or(t.never.to_string(), text::date_time);
                lines.push(Line::from(vec![
                    Span::styled(format!("#{}", &id[..id.len().min(8)]), Style::new().bold()),
                    Span::styled(format!("  ·  {} {}", t.col_uses_left, i.uses_left), th.muted()),
                ]));
                para(&mut lines, &format!("{} {expires}", t.col_expires), th.muted());
            }
            para(&mut lines, t.invite_delete_text, th.muted());
            lines.push(Line::default());
            choices(&mut lines, *choice, true);
        }
        Dialog::Signup { choice } => {
            lines.push(title(t.signup_title.to_string(), None));
            lines.push(Line::default());
            let now = format!("{}: {}", t.signup_now, signup_name(t, app.snap.server.registration));
            para(&mut lines, &now, Style::new());
            para(&mut lines, t.signup_text, th.muted());
            lines.push(Line::default());
            choices(&mut lines, *choice, false);
        }
        Dialog::Backup { path, exists } => {
            lines.push(title(t.backup_title.to_string(), None));
            lines.push(Line::default());
            para(&mut lines, t.backup_text, th.muted());
            lines.push(Line::default());
            lines.push(Line::styled(t.backup_path, th.muted()));
            input_line(&mut lines, &mut cursor, path);
            if *exists {
                lines.push(Line::styled(t.backup_exists, Style::new().fg(th.danger)));
            }
        }
        Dialog::Help => {
            lines.push(title(t.help_title.to_string(), None));
            lines.push(Line::default());
            let keys = [
                ("↑ ↓", t.key_move),
                ("Enter", t.key_open),
                ("Tab  ← →", t.key_views),
                ("/", t.key_commands),
                ("Esc", t.key_back),
                ("Ctrl+C", t.key_quit),
            ];
            for (key, what) in keys {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {}", pad(key, 12)), th.accent()),
                    Span::raw(what),
                ]));
            }
        }
    }
    (lines, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_cjk() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("가나다라마", 4), ["가나", "다라", "마"]);
        assert_eq!(wrap("ab 가나다", 5), ["ab 가", "나다"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
    }

    #[test]
    fn cuts_fits_and_scrolls_inputs() {
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cut("abc", 4), "abc");
        let parts = ["one".to_string(), "two".to_string(), "three".to_string()];
        assert_eq!(fit(&parts, " · ", 9), "one · two");
        assert_eq!(fit(&parts, " · ", 2), "o…");
        let input = super::super::app::Input::new("/var/lib/sara-sync-server/backup.db");
        let (shown, col) = scroll(&input, 12);
        assert_eq!((shown.as_str(), col), ("…/backup.db", 11));
        let mut start = input.clone();
        start.cursor = 0;
        assert_eq!(scroll(&start, 12), ("/var/lib/sar".to_string(), 0));
    }

    #[test]
    fn colours_follow_the_terminal() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        let th = Theme::detect(env(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]));
        assert_eq!(th.accent, Color::Rgb(0x7c, 0x8c, 0xff));
        assert!(matches!(
            Theme::detect(env(&[("TERM", "xterm-256color")])).accent,
            Color::Indexed(_)
        ));
        assert!(matches!(Theme::detect(env(&[("TERM", "alacritty")])).accent, Color::Rgb(..)));
        let linux = Theme::detect(env(&[("TERM", "linux")]));
        assert_eq!((linux.accent, linux.pointer), (Color::LightBlue, ">"));
        assert_eq!(Theme::detect(env(&[("NO_COLOR", "1")])).accent, Color::Reset);
        assert_eq!(nearest_256(0, 0, 0), 16);
        assert_eq!(nearest_256(0x12, 0x12, 0x12), 233);
    }
}
