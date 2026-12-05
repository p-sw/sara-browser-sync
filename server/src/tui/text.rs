// Copyright 2026 The Sara Browser Authors. MIT.
// SPDX-License-Identifier: MIT

//! The admin screen's words in English, Korean, Japanese and Simplified
//! Chinese, picked from the terminal's locale (`LANGUAGE`, `LC_ALL`,
//! `LC_MESSAGES`, `LANG`) or `--lang`. Command names (`/invite`) stay English.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Ko,
    Ja,
    Zh,
}

impl Lang {
    /// `ko`, `ko_KR.UTF-8`, `ja-JP`, `zh_CN` …; `None` for other languages.
    pub fn parse(tag: &str) -> Option<Lang> {
        let tag = tag.trim().to_ascii_lowercase();
        let primary = tag.split(['_', '-', '.', '@']).next().unwrap_or("");
        match primary {
            "en" => Some(Lang::En),
            "ko" => Some(Lang::Ko),
            "ja" => Some(Lang::Ja),
            "zh" => Some(Lang::Zh),
            _ => None,
        }
    }

    /// `--lang` if given, else the locale; English when nothing matches.
    pub fn detect(flag: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Lang {
        if let Some(lang) = flag.and_then(Lang::parse) {
            return lang;
        }
        // LANGUAGE is a priority list (ko:en) and only counts with a real locale.
        let real_locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| env(k).filter(|v| !v.is_empty()))
            .next();
        if real_locale.as_deref().is_some_and(|l| l != "C" && l != "POSIX")
            && let Some(lang) = env("LANGUAGE").and_then(|l| l.split(':').find_map(Lang::parse))
        {
            return lang;
        }
        real_locale.as_deref().and_then(Lang::parse).unwrap_or(Lang::En)
    }

    pub fn text(self) -> &'static Text {
        match self {
            Lang::En => &EN,
            Lang::Ko => &KO,
            Lang::Ja => &JA,
            Lang::Zh => &ZH,
        }
    }
}

/// Every string of the screen. `{n}`, `{email}`, `{when}`, `{date}`,
/// `{path}` are filled in with [`fill`].
pub struct Text {
    pub title: &'static str,
    pub tab_overview: &'static str,
    pub tab_accounts: &'static str,
    pub tab_invites: &'static str,

    pub stat_users: &'static str,
    pub stat_devices: &'static str,
    pub stat_records: &'static str,
    pub stat_bytes: &'static str,
    pub info_title: &'static str,
    pub info_version: &'static str,
    pub info_address: &'static str,
    pub info_signup: &'static str,
    pub signup_invite: &'static str,
    pub signup_open: &'static str,
    pub signup_closed: &'static str,
    pub info_data: &'static str,
    pub info_db: &'static str,
    pub backup_title: &'static str,
    pub backup_text: &'static str,
    pub backup_path: &'static str,
    pub backup_save: &'static str,
    pub backup_done: &'static str,
    pub backup_exists: &'static str,

    pub accounts_empty: &'static str,
    pub accounts_no_match: &'static str,
    pub col_email: &'static str,
    pub col_devices: &'static str,
    pub col_last_sync: &'static str,
    pub col_data: &'static str,
    pub col_created: &'static str,
    pub col_code: &'static str,
    pub col_uses_left: &'static str,
    pub col_expires: &'static str,
    pub unverified: &'static str,
    pub no_devices: &'static str,
    pub device_added: &'static str,
    pub device_seen: &'static str,
    pub pick_account: &'static str,

    pub action_reset: &'static str,
    pub action_delete: &'static str,
    pub reset_title: &'static str,
    pub reset_text: &'static str,
    pub reset_make: &'static str,
    pub reset_made_title: &'static str,
    pub reset_done: &'static str,
    pub delete_title: &'static str,
    pub delete_text: &'static str,
    pub delete_mismatch: &'static str,

    pub invite_new_title: &'static str,
    pub invite_uses: &'static str,
    pub invite_uses_bad: &'static str,
    pub invite_expires: &'static str,
    pub expires_never: &'static str,
    pub days: &'static str,
    pub invite_make: &'static str,
    pub invite_made_title: &'static str,
    pub invite_made: &'static str,
    pub invites_note: &'static str,
    pub invites_empty: &'static str,
    pub invite_delete_title: &'static str,
    pub invite_delete_text: &'static str,
    pub invite_delete: &'static str,
    pub signup_title: &'static str,
    pub signup_now: &'static str,
    pub signup_text: &'static str,
    pub signup_choice_invite: &'static str,
    pub signup_choice_open: &'static str,
    pub signup_choice_closed: &'static str,
    pub invites_off: &'static str,
    pub invites_closed: &'static str,

    pub never: &'static str,
    pub cancel: &'static str,
    pub close: &'static str,
    pub copy: &'static str,
    pub copied: &'static str,
    pub deleted: &'static str,
    pub error_busy: &'static str,
    pub error_no_account: &'static str,
    pub too_small: &'static str,

    pub prompt_hint: &'static str,
    pub prompt_hint_accounts: &'static str,
    pub no_command: &'static str,
    pub hint_shortcuts: &'static str,
    pub hint_menu: &'static str,
    pub hint_confirm: &'static str,
    pub hint_choose: &'static str,
    pub hint_change: &'static str,
    pub hint_close: &'static str,
    pub help_title: &'static str,
    pub key_move: &'static str,
    pub key_open: &'static str,
    pub key_views: &'static str,
    pub key_commands: &'static str,
    pub key_back: &'static str,
    pub key_quit: &'static str,

    pub cmd_overview: &'static str,
    pub cmd_accounts: &'static str,
    pub cmd_invites: &'static str,
    pub cmd_invite: &'static str,
    pub cmd_signup: &'static str,
    pub cmd_reset: &'static str,
    pub cmd_delete: &'static str,
    pub cmd_backup: &'static str,
    pub cmd_help: &'static str,
    pub cmd_quit: &'static str,

    pub just_now: &'static str,
    /// minute, hour, day, month, year; `[one, many]` (only English differs).
    pub ago: [[&'static str; 2]; 5],
}

/// `KEY=value` (quotes allowed) from a file like /etc/locale.conf.
pub fn conf_value(conf: &str, key: &str) -> Option<String> {
    conf.lines()
        .find_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            (k.trim() == key).then(|| v.trim().trim_matches('"').trim_matches('\'').to_string())
        })
        .filter(|v| !v.is_empty())
}

/// Fills `{key}` placeholders.
pub fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

pub static EN: Text = Text {
    title: "Sara Sync",
    tab_overview: "Overview",
    tab_accounts: "Accounts",
    tab_invites: "Invite codes",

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
    backup_text: "Save a copy of the whole database on this server.",
    backup_path: "Save to",
    backup_save: "Save backup",
    backup_done: "Backup saved: {path}",
    backup_exists: "A file with this name already exists.",

    accounts_empty: "No accounts.",
    accounts_no_match: "No account matches.",
    col_email: "Email",
    col_devices: "Devices",
    col_last_sync: "Last sync",
    col_data: "Data",
    col_created: "Created",
    col_code: "Code",
    col_uses_left: "Uses left",
    col_expires: "Expires",
    unverified: "Unverified",
    no_devices: "No devices",
    device_added: "Added {date}",
    device_seen: "Last sync {when}",
    pick_account: "Choose an account with ↑↓, then press Enter.",

    action_reset: "Reset code",
    action_delete: "Delete account",
    reset_title: "Reset code for {email}",
    reset_text: "For someone who lost both their password and recovery key. When they use the code, their synced data is deleted and they start over.",
    reset_make: "Make code",
    reset_made_title: "Reset code",
    reset_done: "Valid for 24 hours. It is shown only now.",
    delete_title: "Delete {email}?",
    delete_text: "The account and all its synced data are deleted. Type the email to confirm.",
    delete_mismatch: "The email doesn't match.",

    invite_new_title: "New invite code",
    invite_uses: "Uses",
    invite_uses_bad: "Uses: 1 to 10000.",
    invite_expires: "Expires after",
    expires_never: "Never",
    days: "{n} days",
    invite_make: "Make code",
    invite_made_title: "Invite code",
    invite_made: "Give this code to the person. It is shown only now.",
    invites_note: "Codes are shown only when made.",
    invites_empty: "No active codes.",
    invite_delete_title: "Delete this invite code?",
    invite_delete_text: "Nobody can create an account with it anymore.",
    invite_delete: "Delete code",
    signup_title: "Who can create an account",
    signup_now: "Now",
    signup_text: "Applies right away, and comes before SARA_SYNC_REGISTRATION in the settings file.",
    signup_choice_invite: "People with an invite code",
    signup_choice_open: "Anyone (invite codes off)",
    signup_choice_closed: "Nobody (sign-up closed)",
    invites_off: "Invite codes are off: anyone can create an account.",
    invites_closed: "Sign-up is closed: invite codes don't work either.",

    never: "Never",
    cancel: "Cancel",
    close: "Close",
    copy: "Copy",
    copied: "Copied",
    deleted: "Deleted",
    error_busy: "The database is busy. Try again.",
    error_no_account: "There is no account with this email.",
    too_small: "Make the window larger.",

    prompt_hint: "Type / for commands",
    prompt_hint_accounts: "Type to search, or / for commands",
    no_command: "No such command. Type / to see them.",
    hint_shortcuts: "? for shortcuts",
    hint_menu: "Tab to complete · Enter to run",
    hint_confirm: "Enter to confirm · Esc to cancel",
    hint_choose: "↑↓ to choose · Enter to confirm · Esc to cancel",
    hint_change: "←→ to change",
    hint_close: "Esc to close",
    help_title: "Shortcuts",
    key_move: "Move",
    key_open: "Open",
    key_views: "Next view",
    key_commands: "Commands",
    key_back: "Back, clear",
    key_quit: "Quit",

    cmd_overview: "Server and totals",
    cmd_accounts: "Accounts and their devices",
    cmd_invites: "Invite codes",
    cmd_invite: "Make an invite code",
    cmd_signup: "Who can sign up",
    cmd_reset: "Make a reset code for an account",
    cmd_delete: "Delete an account",
    cmd_backup: "Save a backup of the database",
    cmd_help: "Shortcuts",
    cmd_quit: "Quit",

    just_now: "just now",
    ago: [
        ["{n} minute ago", "{n} minutes ago"],
        ["{n} hour ago", "{n} hours ago"],
        ["{n} day ago", "{n} days ago"],
        ["{n} month ago", "{n} months ago"],
        ["{n} year ago", "{n} years ago"],
    ],
};

pub static KO: Text = Text {
    title: "Sara Sync",
    tab_overview: "개요",
    tab_accounts: "계정",
    tab_invites: "초대 코드",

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
    backup_text: "데이터베이스 전체를 이 서버에 복사해 둬요.",
    backup_path: "저장할 곳",
    backup_save: "백업 저장",
    backup_done: "백업을 저장했어요: {path}",
    backup_exists: "같은 이름의 파일이 이미 있어요.",

    accounts_empty: "계정이 없어요.",
    accounts_no_match: "맞는 계정이 없어요.",
    col_email: "이메일",
    col_devices: "기기",
    col_last_sync: "마지막 동기화",
    col_data: "데이터",
    col_created: "만든 날",
    col_code: "코드",
    col_uses_left: "남은 횟수",
    col_expires: "만료",
    unverified: "미인증",
    no_devices: "기기 없음",
    device_added: "{date} 추가",
    device_seen: "마지막 동기화 {when}",
    pick_account: "↑↓로 계정을 고르고 Enter를 누르세요.",

    action_reset: "초기화 코드",
    action_delete: "계정 삭제",
    reset_title: "{email} 초기화 코드",
    reset_text: "비밀번호와 복구 키를 모두 잃은 사람에게 줘요. 코드를 쓰면 동기화된 데이터가 지워지고 처음부터 다시 시작해요.",
    reset_make: "코드 만들기",
    reset_made_title: "초기화 코드",
    reset_done: "24시간 동안 쓸 수 있어요. 지금만 보여요.",
    delete_title: "{email} 계정을 삭제할까요?",
    delete_text: "계정과 동기화된 데이터가 모두 지워져요. 확인하려면 이메일을 입력하세요.",
    delete_mismatch: "이메일이 맞지 않아요.",

    invite_new_title: "새 초대 코드",
    invite_uses: "쓸 수 있는 횟수",
    invite_uses_bad: "횟수는 1부터 10000까지예요.",
    invite_expires: "만료",
    expires_never: "없음",
    days: "{n}일 뒤",
    invite_make: "코드 만들기",
    invite_made_title: "초대 코드",
    invite_made: "이 코드를 상대에게 알려 주세요. 지금만 보여요.",
    invites_note: "코드는 만들 때만 보여요.",
    invites_empty: "쓸 수 있는 코드가 없어요.",
    invite_delete_title: "이 초대 코드를 삭제할까요?",
    invite_delete_text: "이 코드로는 더 이상 계정을 만들 수 없어요.",
    invite_delete: "코드 삭제",
    signup_title: "계정을 만들 수 있는 사람",
    signup_now: "지금",
    signup_text: "바로 적용돼요. 설정 파일의 SARA_SYNC_REGISTRATION보다 이 선택이 앞서요.",
    signup_choice_invite: "초대 코드가 있는 사람",
    signup_choice_open: "누구나 (초대 코드 끄기)",
    signup_choice_closed: "아무도 (가입 닫기)",
    invites_off: "초대 코드가 꺼져 있어요. 누구나 계정을 만들 수 있어요.",
    invites_closed: "가입이 닫혀 있어요. 초대 코드로도 계정을 만들 수 없어요.",

    never: "없음",
    cancel: "취소",
    close: "닫기",
    copy: "복사",
    copied: "복사했어요",
    deleted: "삭제했어요",
    error_busy: "데이터베이스가 바빠요. 다시 해 보세요.",
    error_no_account: "이 이메일로 된 계정이 없어요.",
    too_small: "창을 더 크게 해 주세요.",

    prompt_hint: "/를 입력하면 명령이 나와요",
    prompt_hint_accounts: "입력해서 찾거나 /로 명령",
    no_command: "없는 명령이에요. /를 입력해 보세요.",
    hint_shortcuts: "?: 단축키",
    hint_menu: "Tab 완성 · Enter 실행",
    hint_confirm: "Enter 확인 · Esc 취소",
    hint_choose: "↑↓ 고르기 · Enter 확인 · Esc 취소",
    hint_change: "←→ 바꾸기",
    hint_close: "Esc 닫기",
    help_title: "단축키",
    key_move: "움직이기",
    key_open: "열기",
    key_views: "다음 화면",
    key_commands: "명령",
    key_back: "뒤로, 지우기",
    key_quit: "끝내기",

    cmd_overview: "서버와 합계",
    cmd_accounts: "계정과 기기",
    cmd_invites: "초대 코드",
    cmd_invite: "초대 코드 만들기",
    cmd_signup: "가입할 수 있는 사람 바꾸기",
    cmd_reset: "계정 초기화 코드 만들기",
    cmd_delete: "계정 삭제",
    cmd_backup: "데이터베이스 백업 저장",
    cmd_help: "단축키",
    cmd_quit: "끝내기",

    just_now: "방금",
    ago: [
        ["{n}분 전", "{n}분 전"],
        ["{n}시간 전", "{n}시간 전"],
        ["{n}일 전", "{n}일 전"],
        ["{n}개월 전", "{n}개월 전"],
        ["{n}년 전", "{n}년 전"],
    ],
};

pub static JA: Text = Text {
    title: "Sara Sync",
    tab_overview: "概要",
    tab_accounts: "アカウント",
    tab_invites: "招待コード",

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
    backup_text: "データベース全体のコピーをこのサーバーに保存します。",
    backup_path: "保存先",
    backup_save: "バックアップを保存",
    backup_done: "バックアップを保存しました: {path}",
    backup_exists: "同じ名前のファイルがすでにあります。",

    accounts_empty: "アカウントはありません。",
    accounts_no_match: "一致するアカウントはありません。",
    col_email: "メール",
    col_devices: "デバイス",
    col_last_sync: "最終同期",
    col_data: "データ",
    col_created: "作成日",
    col_code: "コード",
    col_uses_left: "残り回数",
    col_expires: "期限",
    unverified: "未確認",
    no_devices: "デバイスなし",
    device_added: "{date} に追加",
    device_seen: "最終同期 {when}",
    pick_account: "↑↓ でアカウントを選び、Enter を押してください。",

    action_reset: "リセットコード",
    action_delete: "アカウントを削除",
    reset_title: "{email} のリセットコード",
    reset_text: "パスワードと回復キーの両方をなくした人に渡します。コードを使うと同期済みのデータは削除され、最初からやり直しになります。",
    reset_make: "コードを作成",
    reset_made_title: "リセットコード",
    reset_done: "24時間有効です。表示されるのは今だけです。",
    delete_title: "{email} を削除しますか？",
    delete_text: "アカウントと同期済みのデータがすべて削除されます。確認のためメールアドレスを入力してください。",
    delete_mismatch: "メールアドレスが一致しません。",

    invite_new_title: "新しい招待コード",
    invite_uses: "使用回数",
    invite_uses_bad: "使用回数は 1〜10000 です。",
    invite_expires: "有効期限",
    expires_never: "なし",
    days: "{n}日後",
    invite_make: "コードを作成",
    invite_made_title: "招待コード",
    invite_made: "このコードを相手に伝えてください。表示されるのは今だけです。",
    invites_note: "コードは作成したときだけ表示されます。",
    invites_empty: "有効なコードはありません。",
    invite_delete_title: "この招待コードを削除しますか？",
    invite_delete_text: "このコードではアカウントを作成できなくなります。",
    invite_delete: "コードを削除",
    signup_title: "アカウントを作成できる人",
    signup_now: "現在",
    signup_text: "すぐに反映され、設定ファイルの SARA_SYNC_REGISTRATION より優先されます。",
    signup_choice_invite: "招待コードを持つ人",
    signup_choice_open: "誰でも (招待コードをオフ)",
    signup_choice_closed: "誰も作成できない (登録停止)",
    invites_off: "招待コードはオフです。誰でもアカウントを作成できます。",
    invites_closed: "登録は停止中です。招待コードでもアカウントを作成できません。",

    never: "なし",
    cancel: "キャンセル",
    close: "閉じる",
    copy: "コピー",
    copied: "コピーしました",
    deleted: "削除しました",
    error_busy: "データベースが混み合っています。もう一度お試しください。",
    error_no_account: "このメールアドレスのアカウントはありません。",
    too_small: "ウィンドウを大きくしてください。",

    prompt_hint: "/ でコマンド",
    prompt_hint_accounts: "入力して検索、/ でコマンド",
    no_command: "そのコマンドはありません。/ を入力してください。",
    hint_shortcuts: "? でショートカット",
    hint_menu: "Tab で補完 · Enter で実行",
    hint_confirm: "Enter で確定 · Esc でキャンセル",
    hint_choose: "↑↓ で選択 · Enter で確定 · Esc でキャンセル",
    hint_change: "←→ で変更",
    hint_close: "Esc で閉じる",
    help_title: "ショートカット",
    key_move: "移動",
    key_open: "開く",
    key_views: "次の画面",
    key_commands: "コマンド",
    key_back: "戻る、消去",
    key_quit: "終了",

    cmd_overview: "サーバーと合計",
    cmd_accounts: "アカウントとデバイス",
    cmd_invites: "招待コード",
    cmd_invite: "招待コードを作成",
    cmd_signup: "登録できる人を変更",
    cmd_reset: "アカウントのリセットコードを作成",
    cmd_delete: "アカウントを削除",
    cmd_backup: "データベースのバックアップを保存",
    cmd_help: "ショートカット",
    cmd_quit: "終了",

    just_now: "たった今",
    ago: [
        ["{n}分前", "{n}分前"],
        ["{n}時間前", "{n}時間前"],
        ["{n}日前", "{n}日前"],
        ["{n}か月前", "{n}か月前"],
        ["{n}年前", "{n}年前"],
    ],
};

pub static ZH: Text = Text {
    title: "Sara Sync",
    tab_overview: "概览",
    tab_accounts: "账户",
    tab_invites: "邀请码",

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
    backup_text: "把整个数据库的副本保存在这台服务器上。",
    backup_path: "保存到",
    backup_save: "保存备份",
    backup_done: "备份已保存：{path}",
    backup_exists: "已有同名文件。",

    accounts_empty: "没有账户。",
    accounts_no_match: "没有匹配的账户。",
    col_email: "邮箱",
    col_devices: "设备",
    col_last_sync: "上次同步",
    col_data: "数据",
    col_created: "创建时间",
    col_code: "代码",
    col_uses_left: "剩余次数",
    col_expires: "到期",
    unverified: "未验证",
    no_devices: "无设备",
    device_added: "{date} 添加",
    device_seen: "上次同步 {when}",
    pick_account: "用 ↑↓ 选择账户，然后按 Enter。",

    action_reset: "重置码",
    action_delete: "删除账户",
    reset_title: "{email} 的重置码",
    reset_text:
        "提供给同时丢失密码和恢复密钥的人。使用该代码后，其已同步的数据会被删除，并从头开始。",
    reset_make: "生成代码",
    reset_made_title: "重置码",
    reset_done: "24 小时内有效。仅显示这一次。",
    delete_title: "删除 {email}？",
    delete_text: "账户及其所有已同步的数据都会被删除。请输入邮箱以确认。",
    delete_mismatch: "邮箱不一致。",

    invite_new_title: "新邀请码",
    invite_uses: "可用次数",
    invite_uses_bad: "次数为 1 到 10000。",
    invite_expires: "有效期",
    expires_never: "永不过期",
    days: "{n} 天",
    invite_make: "生成代码",
    invite_made_title: "邀请码",
    invite_made: "把这个代码告诉对方。仅显示这一次。",
    invites_note: "代码仅在生成时显示。",
    invites_empty: "没有有效的代码。",
    invite_delete_title: "删除这个邀请码？",
    invite_delete_text: "之后就不能再用它创建账户。",
    invite_delete: "删除代码",
    signup_title: "谁可以创建账户",
    signup_now: "当前",
    signup_text: "立即生效，并优先于设置文件中的 SARA_SYNC_REGISTRATION。",
    signup_choice_invite: "持有邀请码的人",
    signup_choice_open: "任何人（关闭邀请码）",
    signup_choice_closed: "任何人都不行（关闭注册）",
    invites_off: "邀请码已关闭：任何人都可以创建账户。",
    invites_closed: "注册已关闭：邀请码也无法创建账户。",

    never: "永不",
    cancel: "取消",
    close: "关闭",
    copy: "复制",
    copied: "已复制",
    deleted: "已删除",
    error_busy: "数据库繁忙，请重试。",
    error_no_account: "没有使用此邮箱的账户。",
    too_small: "请把窗口调大。",

    prompt_hint: "输入 / 查看命令",
    prompt_hint_accounts: "输入以搜索，或输入 / 查看命令",
    no_command: "没有这个命令。输入 / 查看。",
    hint_shortcuts: "? 查看快捷键",
    hint_menu: "Tab 补全 · Enter 运行",
    hint_confirm: "Enter 确认 · Esc 取消",
    hint_choose: "↑↓ 选择 · Enter 确认 · Esc 取消",
    hint_change: "←→ 更改",
    hint_close: "Esc 关闭",
    help_title: "快捷键",
    key_move: "移动",
    key_open: "打开",
    key_views: "下一个视图",
    key_commands: "命令",
    key_back: "返回、清除",
    key_quit: "退出",

    cmd_overview: "服务器与合计",
    cmd_accounts: "账户及其设备",
    cmd_invites: "邀请码",
    cmd_invite: "生成邀请码",
    cmd_signup: "更改谁可以注册",
    cmd_reset: "为账户生成重置码",
    cmd_delete: "删除账户",
    cmd_backup: "保存数据库备份",
    cmd_help: "快捷键",
    cmd_quit: "退出",

    just_now: "刚刚",
    ago: [
        ["{n} 分钟前", "{n} 分钟前"],
        ["{n} 小时前", "{n} 小时前"],
        ["{n} 天前", "{n} 天前"],
        ["{n} 个月前", "{n} 个月前"],
        ["{n} 年前", "{n} 年前"],
    ],
};

/// `12,345`.
pub fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `0 B`, `512 B`, `1.2 KB`, `34 MB`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[i])
    } else {
        format!("{v:.0} {}", UNITS[i])
    }
}

/// "3 minutes ago" from Unix ms.
pub fn ago(t: &Text, then_ms: i64, now_ms: i64) -> String {
    let mins = (now_ms - then_ms).max(0) / 60_000;
    if mins < 1 {
        return t.just_now.to_string();
    }
    let (n, unit) = match mins {
        m if m < 60 => (m, 0),
        m if m < 60 * 24 => (m / 60, 1),
        m if m < 60 * 24 * 30 => (m / (60 * 24), 2),
        m if m < 60 * 24 * 365 => (m / (60 * 24 * 30), 3),
        m => (m / (60 * 24 * 365), 4),
    };
    let form = t.ago[unit][usize::from(n != 1)];
    fill(form, &[("n", &n.to_string())])
}

/// Local date `2026-12-05`.
pub fn date(ms: i64) -> String {
    local(ms).map(|z| z.strftime("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Local date and time `2026-12-05 14:30`.
pub fn date_time(ms: i64) -> String {
    local(ms).map(|z| z.strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn local(ms: i64) -> Option<jiff::Zoned> {
    let ts = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(ts.to_zoned(jiff::tz::TimeZone::system()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_language_from_the_locale() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert_eq!(Lang::detect(None, env(&[("LANG", "ko_KR.UTF-8")])), Lang::Ko);
        assert_eq!(Lang::detect(None, env(&[("LANG", "ja_JP.UTF-8")])), Lang::Ja);
        assert_eq!(Lang::detect(None, env(&[("LC_ALL", "zh_CN.UTF-8"), ("LANG", "ko")])), Lang::Zh);
        assert_eq!(Lang::detect(None, env(&[("LANG", "de_DE.UTF-8")])), Lang::En);
        assert_eq!(Lang::detect(None, env(&[])), Lang::En);
        let list = env(&[("LANG", "de_DE.UTF-8"), ("LANGUAGE", "fr:ja:en")]);
        assert_eq!(Lang::detect(None, list), Lang::Ja);
        assert_eq!(Lang::detect(None, env(&[("LANG", "C"), ("LANGUAGE", "ko")])), Lang::En);
        assert_eq!(Lang::detect(Some("zh"), env(&[("LANG", "ko_KR.UTF-8")])), Lang::Zh);
        let conf = "# set by the installer\nLANG=\"ja_JP.UTF-8\"\nLC_TIME=C\n";
        assert_eq!(conf_value(conf, "LANG").as_deref(), Some("ja_JP.UTF-8"));
        assert_eq!(conf_value(conf, "LC_MESSAGES"), None);
    }

    #[test]
    fn formats_numbers_sizes_and_times() {
        assert_eq!(number(0), "0");
        assert_eq!(number(1234567), "1,234,567");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1_234), "1.2 KB");
        assert_eq!(bytes(34_000_000), "34 MB");
        let now = 1_000_000_000_000;
        assert_eq!(ago(&EN, now - 10_000, now), "just now");
        assert_eq!(ago(&EN, now - 60_000, now), "1 minute ago");
        assert_eq!(ago(&EN, now - 3 * 3_600_000, now), "3 hours ago");
        assert_eq!(ago(&KO, now - 2 * 86_400_000, now), "2일 전");
        assert_eq!(fill(EN.days, &[("n", "7")]), "7 days");
    }
}
