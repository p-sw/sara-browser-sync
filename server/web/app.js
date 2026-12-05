// Sara Sync admin website. Plain DOM, no build step; text goes in through
// textContent only. Every API call carries X-Sara-Admin: 1 (see web.rs).
// Addresses are relative: the page also lives at https://<domain>/admin/.
"use strict";

const STRINGS = {
  en: {
    nav_overview: "Overview",
    nav_accounts: "Accounts",
    nav_invites: "Invite codes",
    sign_out: "Sign out",
    signin_title: "Sign in",
    signin_text: "Run this on the server and open the link it prints.",
    signin_bad_link: "This link was already used or has expired.",
    stat_users: "Accounts",
    stat_devices: "Devices",
    stat_records: "Synced items",
    stat_bytes: "Stored data",
    info_title: "Server",
    info_version: "Version",
    info_address: "Address for devices",
    info_signup: "Sign-up",
    signup_invite: "With an invite code",
    signup_open: "Anyone",
    signup_closed: "Closed",
    info_data: "Data folder",
    info_db: "Database size",
    backup_title: "Backup",
    backup_text: "Download a copy of the whole database.",
    backup_button: "Download backup",
    backup_working: "Preparing…",
    accounts_empty: "No accounts.",
    col_email: "Email",
    col_devices: "Devices",
    col_last_sync: "Last sync",
    col_data: "Data",
    col_created: "Created",
    col_uses_left: "Uses left",
    col_expires: "Expires",
    unverified: "Unverified",
    no_devices: "No devices",
    device_added: "Added {date}",
    device_seen: "Last sync {when}",
    action_reset: "Reset code",
    action_delete: "Delete",
    reset_title: "Reset code for {email}",
    reset_text: "For someone who lost both their password and recovery key. When they use the code, their synced data is deleted and they start over.",
    reset_make: "Make code",
    reset_done: "Valid for 24 hours. It is shown only now.",
    delete_title: "Delete {email}?",
    delete_text: "The account and all its synced data are deleted. Type the email to confirm.",
    invite_new_title: "New invite code",
    invite_uses: "Uses",
    invite_expires: "Expires after",
    expires_never: "Never",
    days: "{n} days",
    invite_make: "Make code",
    invite_made_title: "Invite code",
    invite_made: "Give this code to the person. It is shown only now.",
    invites_active: "Active codes",
    invites_note: "Codes are shown only when made.",
    invites_empty: "No active codes.",
    invite_delete_title: "Delete this invite code?",
    invite_delete_text: "Nobody can create an account with it anymore.",
    never: "Never",
    cancel: "Cancel",
    close: "Close",
    copy: "Copy",
    copied: "Copied",
    deleted: "Deleted",
    error: "Something went wrong. Try again.",
    error_busy: "The database is busy. Try again.",
    error_no_account: "There is no account with this email.",
  },
  ko: {
    nav_overview: "개요",
    nav_accounts: "계정",
    nav_invites: "초대 코드",
    sign_out: "로그아웃",
    signin_title: "로그인",
    signin_text: "서버에서 아래 명령을 실행하고 나온 링크를 여세요.",
    signin_bad_link: "이미 쓴 링크이거나 만료된 링크예요.",
    stat_users: "계정",
    stat_devices: "기기",
    stat_records: "동기화 항목",
    stat_bytes: "저장된 데이터",
    info_title: "서버",
    info_version: "버전",
    info_address: "기기에서 쓰는 주소",
    info_signup: "가입",
    signup_invite: "초대 코드로",
    signup_open: "누구나",
    signup_closed: "닫힘",
    info_data: "데이터 폴더",
    info_db: "데이터베이스 크기",
    backup_title: "백업",
    backup_text: "데이터베이스 전체를 복사해 내려받아요.",
    backup_button: "백업 내려받기",
    backup_working: "준비하는 중…",
    accounts_empty: "계정이 없어요.",
    col_email: "이메일",
    col_devices: "기기",
    col_last_sync: "마지막 동기화",
    col_data: "데이터",
    col_created: "만든 날",
    col_uses_left: "남은 횟수",
    col_expires: "만료",
    unverified: "미인증",
    no_devices: "기기 없음",
    device_added: "{date} 추가",
    device_seen: "마지막 동기화 {when}",
    action_reset: "초기화 코드",
    action_delete: "삭제",
    reset_title: "{email} 초기화 코드",
    reset_text: "비밀번호와 복구 키를 모두 잃은 사람에게 줘요. 코드를 쓰면 동기화된 데이터가 지워지고 처음부터 다시 시작해요.",
    reset_make: "코드 만들기",
    reset_done: "24시간 동안 쓸 수 있어요. 지금만 보여요.",
    delete_title: "{email} 계정을 삭제할까요?",
    delete_text: "계정과 동기화된 데이터가 모두 지워져요. 확인하려면 이메일을 입력하세요.",
    invite_new_title: "새 초대 코드",
    invite_uses: "쓸 수 있는 횟수",
    invite_expires: "만료",
    expires_never: "없음",
    days: "{n}일 뒤",
    invite_make: "코드 만들기",
    invite_made_title: "초대 코드",
    invite_made: "이 코드를 상대에게 알려 주세요. 지금만 보여요.",
    invites_active: "쓸 수 있는 코드",
    invites_note: "코드는 만들 때만 보여요.",
    invites_empty: "쓸 수 있는 코드가 없어요.",
    invite_delete_title: "이 초대 코드를 삭제할까요?",
    invite_delete_text: "이 코드로는 더 이상 계정을 만들 수 없어요.",
    never: "없음",
    cancel: "취소",
    close: "닫기",
    copy: "복사",
    copied: "복사했어요",
    deleted: "삭제했어요",
    error: "문제가 생겼어요. 다시 해 보세요.",
    error_busy: "데이터베이스가 바빠요. 다시 해 보세요.",
    error_no_account: "이 이메일로 된 계정이 없어요.",
  },
  ja: {
    nav_overview: "概要",
    nav_accounts: "アカウント",
    nav_invites: "招待コード",
    sign_out: "サインアウト",
    signin_title: "サインイン",
    signin_text: "サーバーで次のコマンドを実行し、表示されたリンクを開いてください。",
    signin_bad_link: "このリンクは使用済みか、期限切れです。",
    stat_users: "アカウント",
    stat_devices: "デバイス",
    stat_records: "同期項目",
    stat_bytes: "保存データ",
    info_title: "サーバー",
    info_version: "バージョン",
    info_address: "デバイスが使うアドレス",
    info_signup: "登録",
    signup_invite: "招待コードで",
    signup_open: "誰でも",
    signup_closed: "停止中",
    info_data: "データフォルダー",
    info_db: "データベースのサイズ",
    backup_title: "バックアップ",
    backup_text: "データベース全体のコピーをダウンロードします。",
    backup_button: "バックアップをダウンロード",
    backup_working: "準備中…",
    accounts_empty: "アカウントはありません。",
    col_email: "メール",
    col_devices: "デバイス",
    col_last_sync: "最終同期",
    col_data: "データ",
    col_created: "作成日",
    col_uses_left: "残り回数",
    col_expires: "期限",
    unverified: "未確認",
    no_devices: "デバイスなし",
    device_added: "{date} に追加",
    device_seen: "最終同期 {when}",
    action_reset: "リセットコード",
    action_delete: "削除",
    reset_title: "{email} のリセットコード",
    reset_text: "パスワードと回復キーの両方をなくした人に渡します。コードを使うと同期済みのデータは削除され、最初からやり直しになります。",
    reset_make: "コードを作成",
    reset_done: "24時間有効です。表示されるのは今だけです。",
    delete_title: "{email} を削除しますか？",
    delete_text: "アカウントと同期済みのデータがすべて削除されます。確認のためメールアドレスを入力してください。",
    invite_new_title: "新しい招待コード",
    invite_uses: "使用回数",
    invite_expires: "有効期限",
    expires_never: "なし",
    days: "{n}日後",
    invite_make: "コードを作成",
    invite_made_title: "招待コード",
    invite_made: "このコードを相手に伝えてください。表示されるのは今だけです。",
    invites_active: "有効なコード",
    invites_note: "コードは作成したときだけ表示されます。",
    invites_empty: "有効なコードはありません。",
    invite_delete_title: "この招待コードを削除しますか？",
    invite_delete_text: "このコードではアカウントを作成できなくなります。",
    never: "なし",
    cancel: "キャンセル",
    close: "閉じる",
    copy: "コピー",
    copied: "コピーしました",
    deleted: "削除しました",
    error: "問題が発生しました。もう一度お試しください。",
    error_busy: "データベースが混み合っています。もう一度お試しください。",
    error_no_account: "このメールアドレスのアカウントはありません。",
  },
  zh: {
    nav_overview: "概览",
    nav_accounts: "账户",
    nav_invites: "邀请码",
    sign_out: "退出登录",
    signin_title: "登录",
    signin_text: "在服务器上运行以下命令，然后打开它输出的链接。",
    signin_bad_link: "此链接已使用或已过期。",
    stat_users: "账户",
    stat_devices: "设备",
    stat_records: "同步项目",
    stat_bytes: "存储数据",
    info_title: "服务器",
    info_version: "版本",
    info_address: "设备使用的地址",
    info_signup: "注册",
    signup_invite: "凭邀请码",
    signup_open: "任何人",
    signup_closed: "已关闭",
    info_data: "数据文件夹",
    info_db: "数据库大小",
    backup_title: "备份",
    backup_text: "下载整个数据库的副本。",
    backup_button: "下载备份",
    backup_working: "正在准备…",
    accounts_empty: "没有账户。",
    col_email: "邮箱",
    col_devices: "设备",
    col_last_sync: "上次同步",
    col_data: "数据",
    col_created: "创建时间",
    col_uses_left: "剩余次数",
    col_expires: "到期",
    unverified: "未验证",
    no_devices: "无设备",
    device_added: "{date} 添加",
    device_seen: "上次同步 {when}",
    action_reset: "重置码",
    action_delete: "删除",
    reset_title: "{email} 的重置码",
    reset_text: "提供给同时丢失密码和恢复密钥的人。使用该代码后，其已同步的数据会被删除，并从头开始。",
    reset_make: "生成代码",
    reset_done: "24 小时内有效。仅显示这一次。",
    delete_title: "删除 {email}？",
    delete_text: "账户及其所有已同步的数据都会被删除。请输入邮箱以确认。",
    invite_new_title: "新邀请码",
    invite_uses: "可用次数",
    invite_expires: "有效期",
    expires_never: "永不过期",
    days: "{n} 天",
    invite_make: "生成代码",
    invite_made_title: "邀请码",
    invite_made: "把这个代码告诉对方。仅显示这一次。",
    invites_active: "有效的代码",
    invites_note: "代码仅在生成时显示。",
    invites_empty: "没有有效的代码。",
    invite_delete_title: "删除这个邀请码？",
    invite_delete_text: "之后就不能再用它创建账户。",
    never: "永不",
    cancel: "取消",
    close: "关闭",
    copy: "复制",
    copied: "已复制",
    deleted: "已删除",
    error: "出现问题，请重试。",
    error_busy: "数据库繁忙，请重试。",
    error_no_account: "没有使用此邮箱的账户。",
  },
};
const LANGS = { en: "English", ko: "한국어", ja: "日本語", zh: "简体中文" };
const EXPIRY_DAYS = [null, 1, 7, 30, 90];

let lang = pickLang();
let current = { overview: null, users: [], invites: [] };

function pickLang() {
  const saved = localStorage.getItem("sara-sync-admin-lang");
  if (saved && STRINGS[saved]) return saved;
  for (const l of navigator.languages || [navigator.language || "en"]) {
    const short = String(l).toLowerCase().slice(0, 2);
    if (STRINGS[short]) return short;
  }
  return "en";
}

function t(key, vars) {
  let s = STRINGS[lang][key] ?? STRINGS.en[key] ?? key;
  for (const [k, v] of Object.entries(vars || {})) s = s.replace(`{${k}}`, v);
  return s;
}

function el(tag, attrs, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") node.className = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return node;
}

const $ = (sel) => document.querySelector(sel);

const PLATFORMS = { windows: "Windows", linux: "Linux", mac: "macOS" };

function chevron() {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("class", "chevron");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", "M6 4l4 4-4 4");
  svg.append(path);
  return svg;
}

// --- formatting -------------------------------------------------------------

function fmtNumber(n) {
  return new Intl.NumberFormat(lang).format(n);
}

function fmtBytes(n) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  const digits = i === 0 || v >= 100 ? 0 : 1;
  return `${new Intl.NumberFormat(lang, { maximumFractionDigits: digits }).format(v)} ${units[i]}`;
}

function fmtDate(ms) {
  return new Intl.DateTimeFormat(lang, { dateStyle: "medium" }).format(new Date(ms));
}

function fmtDateTime(ms) {
  return new Intl.DateTimeFormat(lang, { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
}

function fmtAgo(ms) {
  if (ms === null || ms === undefined) return t("never");
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: "auto" });
  const sec = Math.round((ms - Date.now()) / 1000);
  const steps = [
    [60, "second"],
    [60, "minute"],
    [24, "hour"],
    [30, "day"],
    [12, "month"],
  ];
  let v = sec;
  for (const [size, unit] of steps) {
    if (Math.abs(v) < size) return rtf.format(v, unit);
    v = Math.round(v / size);
  }
  return rtf.format(v, "year");
}

// --- API --------------------------------------------------------------------

class ApiError extends Error {
  constructor(status, code) {
    super(code);
    this.status = status;
    this.code = code;
  }
}

async function api(path, { method = "GET", body, raw = false } = {}) {
  const headers = { "X-Sara-Admin": "1" };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const resp = await fetch(`api/${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
  });
  if (!resp.ok) {
    let code = "error";
    try {
      code = (await resp.json()).error || code;
    } catch (_) {
      // not JSON
    }
    if (resp.status === 401 && path !== "login") showSignin();
    throw new ApiError(resp.status, code);
  }
  return raw ? resp : resp.json();
}

function errorText(e) {
  if (e instanceof ApiError) {
    if (e.code === "busy") return t("error_busy");
    if (e.code === "no_account") return t("error_no_account");
  }
  return t("error");
}

// --- chrome -----------------------------------------------------------------

function applyLang() {
  document.documentElement.lang = lang === "zh" ? "zh-Hans" : lang;
  for (const node of document.querySelectorAll("[data-t]")) node.textContent = t(node.dataset.t);
  for (const sel of document.querySelectorAll(".lang-select")) {
    sel.replaceChildren(
      ...Object.entries(LANGS).map(([code, name]) => el("option", { value: code, selected: code === lang }, name)),
    );
  }
  const expires = $("#invite-form select[name=expires]");
  const chosen = expires.value;
  expires.replaceChildren(
    ...EXPIRY_DAYS.map((d) =>
      el("option", { value: d === null ? "" : String(d) }, d === null ? t("expires_never") : t("days", { n: d })),
    ),
  );
  expires.value = chosen || "7";
}

let toastTimer = 0;
function toast(text, isError = false) {
  const node = $("#toast");
  node.textContent = text;
  node.classList.toggle("error", isError);
  node.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (node.hidden = true), 2600);
}

/// Opens the dialog. `actions`: [{ label, kind, onclick(close) }]. Resolves when it closes.
function openDialog(title, content, actions) {
  const dialog = $("#dialog");
  $("#dialog-title").textContent = title;
  $("#dialog-content").replaceChildren(...content);
  const close = () => dialog.close();
  $("#dialog-actions").replaceChildren(
    ...actions.map((a) =>
      el(
        "button",
        {
          type: "button",
          class: `button ${a.kind || ""}`,
          disabled: a.disabled,
          "data-action": a.id,
          onclick: () => (a.onclick ? a.onclick(close) : close()),
        },
        a.label,
      ),
    ),
  );
  dialog.showModal();
  return new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
}

function secretBox(code) {
  const copy = el("button", { type: "button", class: "button small" }, t("copy"));
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(code);
      copy.textContent = t("copied");
    } catch (_) {
      getSelection().selectAllChildren(box.querySelector("code"));
    }
  });
  const box = el("div", { class: "secret" }, el("code", {}, code), copy);
  return box;
}

// --- pages ------------------------------------------------------------------

function route() {
  const page = (location.hash.slice(1) || "overview").split("&")[0];
  const name = ["overview", "accounts", "invites"].includes(page) ? page : "overview";
  for (const a of document.querySelectorAll(".tabs a")) {
    if (a.dataset.page === name) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  for (const p of document.querySelectorAll(".page")) p.hidden = p.id !== `page-${name}`;
  load(name);
}

async function load(name) {
  try {
    if (name === "overview") {
      current.overview = await api("overview");
      renderOverview();
    } else if (name === "accounts") {
      current.users = (await api("users")).users;
      renderUsers();
    } else {
      current.invites = (await api("invites")).invites;
      renderInvites();
    }
  } catch (e) {
    if (!(e instanceof ApiError && e.status === 401)) toast(errorText(e), true);
  }
}

function renderOverview() {
  const o = current.overview;
  if (!o) return;
  const stat = (label, value) =>
    el("div", { class: "card stat" }, el("span", { class: "stat-label" }, label), el("span", { class: "stat-value" }, value));
  $("#stats").replaceChildren(
    stat(t("stat_users"), fmtNumber(o.totals.users)),
    stat(t("stat_devices"), fmtNumber(o.totals.devices)),
    stat(t("stat_records"), fmtNumber(o.totals.records)),
    stat(t("stat_bytes"), fmtBytes(o.totals.bytes)),
  );
  const row = (label, value) => [el("dt", {}, label), el("dd", {}, value)];
  $("#info").replaceChildren(
    ...row(t("info_version"), `${o.version}`),
    ...row(t("info_address"), el("code", {}, o.public_url)),
    ...row(t("info_signup"), t(`signup_${o.registration}`)),
    ...row(t("info_data"), el("code", {}, o.data_dir)),
    ...row(t("info_db"), fmtBytes(o.database_bytes)),
  );
}

function renderUsers() {
  const body = $("#users");
  $("#users-empty").hidden = current.users.length > 0;
  $("#users-table").hidden = current.users.length === 0;
  body.replaceChildren();
  for (const u of current.users) {
    const detail = el(
      "tr",
      { class: "detail", hidden: true },
      el(
        "td",
        { colspan: "6" },
        u.devices.length === 0
          ? el("p", { class: "muted small" }, t("no_devices"))
          : el(
              "ul",
              { class: "devices" },
              u.devices.map((d) =>
                el(
                  "li",
                  {},
                  el("span", { class: "platform" }, PLATFORMS[d.platform] || d.platform),
                  el("span", { class: "muted" }, t("device_seen", { when: fmtAgo(d.last_seen_ms) })),
                  el("span", { class: "muted" }, t("device_added", { date: fmtDate(d.created_ms) })),
                ),
              ),
            ),
      ),
    );
    const row = el(
      "tr",
      { class: "expandable", "aria-expanded": "false", tabindex: "0" },
      el(
        "td",
        {},
        chevron(),
        el("span", { class: "email" }, u.email),
        u.verified ? null : el("span", { class: "badge" }, t("unverified")),
      ),
      el("td", { class: "num" }, fmtNumber(u.devices.length)),
      el("td", { title: u.last_seen_ms ? fmtDateTime(u.last_seen_ms) : null }, fmtAgo(u.last_seen_ms)),
      el("td", { class: "num hide-narrow" }, fmtBytes(u.bytes)),
      el("td", { class: "hide-narrow" }, fmtDate(u.created_ms)),
      el(
        "td",
        { class: "actions" },
        el("button", { type: "button", class: "button small ghost", onclick: (e) => (e.stopPropagation(), resetUser(u.email)) }, t("action_reset")),
        el("button", { type: "button", class: "button small ghost danger-text", onclick: (e) => (e.stopPropagation(), deleteUser(u.email)) }, t("action_delete")),
      ),
    );
    const toggle = () => {
      const open = row.getAttribute("aria-expanded") !== "true";
      row.setAttribute("aria-expanded", String(open));
      detail.hidden = !open;
    };
    row.addEventListener("click", toggle);
    row.addEventListener("keydown", (e) => {
      if (e.target === row && (e.key === "Enter" || e.key === " ")) {
        e.preventDefault();
        toggle();
      }
    });
    body.append(row, detail);
  }
}

function resetUser(email) {
  const text = el("p", { class: "muted" }, t("reset_text"));
  openDialog(t("reset_title", { email }), [text], [
    { label: t("cancel") },
    {
      label: t("reset_make"),
      kind: "primary",
      onclick: async () => {
        try {
          const { code } = await api("users/reset", { method: "POST", body: { email } });
          $("#dialog-content").replaceChildren(secretBox(code), el("p", { class: "muted" }, t("reset_done")));
          $("#dialog-actions").replaceChildren(
            el("button", { type: "button", class: "button", onclick: () => $("#dialog").close() }, t("close")),
          );
        } catch (e) {
          toast(errorText(e), true);
        }
      },
    },
  ]);
}

function deleteUser(email) {
  const input = el("input", { type: "email", autocomplete: "off", placeholder: email, "aria-label": t("col_email") });
  openDialog(t("delete_title", { email }), [el("p", { class: "muted" }, t("delete_text")), input], [
    { label: t("cancel") },
    {
      id: "confirm",
      label: t("action_delete"),
      kind: "danger",
      disabled: true,
      onclick: async (close) => {
        try {
          await api("users/delete", { method: "POST", body: { email } });
          close();
          toast(t("deleted"));
          load("accounts");
        } catch (e) {
          toast(errorText(e), true);
        }
      },
    },
  ]);
  const confirm = $("#dialog-actions [data-action=confirm]");
  input.addEventListener("input", () => {
    confirm.disabled = input.value.trim().toLowerCase() !== email.toLowerCase();
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      if (!confirm.disabled) confirm.click();
    }
  });
  input.focus();
}

function renderInvites() {
  $("#invites-empty").hidden = current.invites.length > 0;
  $("#invites").replaceChildren(
    ...current.invites.map((i) =>
      el(
        "tr",
        {},
        el("td", {}, fmtDateTime(i.created_ms)),
        el("td", { class: "num" }, fmtNumber(i.uses_left)),
        el("td", {}, i.expires_ms ? fmtDateTime(i.expires_ms) : t("never")),
        el(
          "td",
          { class: "actions" },
          el("button", { type: "button", class: "button small ghost danger-text", onclick: () => deleteInvite(i.id) }, t("action_delete")),
        ),
      ),
    ),
  );
  $("#invites").closest("table").hidden = current.invites.length === 0;
}

function deleteInvite(id) {
  openDialog(t("invite_delete_title"), [el("p", { class: "muted" }, t("invite_delete_text"))], [
    { label: t("cancel") },
    {
      label: t("action_delete"),
      kind: "danger",
      onclick: async (close) => {
        try {
          await api("invites/delete", { method: "POST", body: { id } });
          close();
          toast(t("deleted"));
          load("invites");
        } catch (e) {
          toast(errorText(e), true);
        }
      },
    },
  ]);
}

async function makeInvite(event) {
  event.preventDefault();
  const form = event.target;
  const uses = Number(form.uses.value);
  const expires = form.expires.value;
  const button = form.querySelector("button");
  button.disabled = true;
  try {
    const { code } = await api("invites", {
      method: "POST",
      body: { uses, expires_days: expires === "" ? null : Number(expires) },
    });
    openDialog(t("invite_made_title"), [secretBox(code), el("p", { class: "muted" }, t("invite_made"))], [{ label: t("close") }]);
    load("invites");
  } catch (e) {
    toast(errorText(e), true);
  } finally {
    button.disabled = false;
  }
}

async function downloadBackup() {
  const button = $("#backup");
  button.disabled = true;
  button.textContent = t("backup_working");
  try {
    const resp = await api("backup", { raw: true });
    const blob = await resp.blob();
    const url = URL.createObjectURL(blob);
    const d = new Date();
    const pad = (n) => String(n).padStart(2, "0");
    const name = `sara-sync-backup-${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}.db`;
    const a = el("a", { href: url, download: name });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  } catch (e) {
    toast(errorText(e), true);
  } finally {
    button.disabled = false;
    button.textContent = t("backup_button");
  }
}

// --- sign-in ----------------------------------------------------------------

function showSignin(error) {
  $("#loading").hidden = true;
  $("#app").hidden = true;
  $("#signin").hidden = false;
  const node = $("#signin-error");
  node.hidden = !error;
  node.textContent = error || "";
}

function showApp() {
  $("#loading").hidden = true;
  $("#signin").hidden = true;
  $("#app").hidden = false;
  route();
}

async function start() {
  applyLang();
  for (const sel of document.querySelectorAll(".lang-select")) {
    sel.addEventListener("change", () => {
      lang = sel.value;
      localStorage.setItem("sara-sync-admin-lang", lang);
      applyLang();
      renderOverview();
      renderUsers();
      renderInvites();
    });
  }
  $("#invite-form").addEventListener("submit", makeInvite);
  $("#backup").addEventListener("click", downloadBackup);
  $("#signout").addEventListener("click", async () => {
    try {
      await api("logout", { method: "POST" });
    } catch (_) {
      // signed out either way
    }
    showSignin();
  });
  window.addEventListener("hashchange", () => {
    if (!$("#app").hidden) route();
  });

  // A sign-in link: #login=<code>. Take the code out of the address at once.
  const match = location.hash.match(/^#login=([A-Za-z0-9_-]+)$/);
  if (match) {
    history.replaceState(null, "", location.pathname + "#overview");
    try {
      await api("login", { method: "POST", body: { code: match[1] } });
      showApp();
    } catch (e) {
      showSignin(e instanceof ApiError && e.code === "bad_link" ? t("signin_bad_link") : errorText(e));
    }
    return;
  }
  try {
    const { signed_in } = await api("session");
    if (signed_in) showApp();
    else showSignin();
  } catch (e) {
    showSignin(errorText(e));
  }
}

start();
