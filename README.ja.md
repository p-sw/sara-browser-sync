# Sara Sync サーバー

[English](README.md) · [한국어](README.ko.md) · **日本語** · [简体中文](README.zh.md)

[Sara Browser](https://sara-os.com) の同期サーバーです。ブックマーク、タブ、スペース、履歴、パスワード、
拡張機能、設定を複数のデバイスでそろえます。データはすべてデバイス上で暗号化してから送るので、
サーバーには読めないデータだけが保存されます。

データベース (SQLite) を内蔵した 1 つのプログラムです。インストールするとすぐにシステムサービスとして動きます。

- [インストール](#インストール)
- [Sara Browser をつなぐ](#sara-browser-をつなぐ)
- [ほかのデバイスから使う (HTTPS)](#ほかのデバイスから使う-https)
- [アカウントと招待コードを管理する](#アカウントと招待コードを管理する)
- [設定](#設定)
- [バックアップと復元](#バックアップと復元)
- [アップデートと削除](#アップデートと削除)
- [動作確認](#動作確認)
- [ソースからビルド](#ソースからビルド)

## インストール

### SaraOS の場合

```sh
sudo pacman -S sara-sync-server
```

パッケージが `sara-sync` ユーザーを作り、`sara-sync-server` サービスをすぐに起動します。

### ほかの Linux ディストリビューションの場合

systemd を使う Linux (x86_64、aarch64) ならどれでも使えます。

```sh
curl -fsSL https://raw.githubusercontent.com/sara-os-org/sara-browser-sync/main/install.sh | sudo sh
```

スクリプトは最新リリースをダウンロードし、SHA-256 を確かめてから次のようにインストールします。

| 内容 | 場所 |
|---|---|
| サーバーと管理コマンド | `/usr/local/bin/sara-sync-server`、`/usr/local/bin/sara-sync-admin` |
| サービス | `/etc/systemd/system/sara-sync-server.service` (有効化して起動) |
| 設定 | `/etc/sara-sync-server/config` |
| データ | `/var/lib/sara-sync-server/` |

バージョンを指定するには `curl -fsSL …/install.sh | sudo sh -s -- --version v0.1.0` とします。
SaraOS では同じスクリプトが pacman でパッケージをインストールします。

動いているか確かめます。

```sh
systemctl status sara-sync-server
```

## Sara Browser をつなぐ

1. サーバーで招待コードを作ります: `sudo sara-sync-admin invite`
2. Sara Browser で同期のログインを開き、サーバーのアドレスを入力します。
   - 同じコンピューターの Sara Browser: `http://localhost:8080`
   - ほかのデバイス: `https://<自分のドメイン>` (次の節)
3. 招待コードでアカウントを作ります。ほかのデバイスでは同じアカウントでログインします。

## ほかのデバイスから使う (HTTPS)

Sara Browser はほかのコンピューターのサーバーに HTTPS でだけ接続します。次のどれかを選んで
`/etc/sara-sync-server/config` を編集し、`sudo systemctl restart sara-sync-server` を実行します。

**自動の証明書。** DNS がこのコンピューターを指すドメインがあり、インターネットからポート 443 に届く場合です。
サーバーが Let's Encrypt の証明書を自分で取得し、更新します。

```sh
SARA_SYNC_DOMAIN=sync.example.com
SARA_SYNC_ACME_EMAIL=you@example.com
```

**自分の証明書。** ファイルは `sara-sync` ユーザーが読める必要があります。証明書を更新したら
`sudo systemctl reload sara-sync-server` で読み直します。

```sh
SARA_SYNC_TLS_CERT=/etc/sara-sync-server/fullchain.pem
SARA_SYNC_TLS_KEY=/etc/sara-sync-server/privkey.pem
SARA_SYNC_PUBLIC_URL=https://sync.example.com
```

**リバースプロキシの後ろで** (Caddy、nginx など)。`127.0.0.1:8080` に転送し、外から見たアドレスと
プロキシの IP をサーバーに伝えます。

```sh
SARA_SYNC_PUBLIC_URL=https://sync.example.com
SARA_SYNC_TRUSTED_PROXIES=127.0.0.1
```

## アカウントと招待コードを管理する

サーバーで実行します（ほかのコンピューターからは SSH で接続して）。ターミナルに管理画面が開き、キーボードだけで操作できます。

```sh
sudo sara-sync-admin
```

![管理画面、アカウント](docs/images/admin-accounts.png)

画面は 3 つです。**概要**（合計、サーバーのアドレス、データベースのサイズ）、**アカウント**（デバイス、最終同期、
保存データ）、**招待コード**。下の入力欄に `/` を入力するとコマンドが表示されます。

| したいこと | 操作 |
|---|---|
| 招待コードを作る | `/invite`、使用回数と有効期限を選んで Enter。**コピー**でクリップボードに入ります |
| パスワードと回復キーの両方をなくした人を助ける | **アカウント**でアカウントを選んで Enter、**リセットコード**。コードを使うと同期済みのデータは削除されます |
| アカウントを削除する | 選んで Enter、**アカウントを削除**、メールアドレスを入力 |
| 招待コードを削除する | **招待コード**で選んで Enter |
| 誰でもアカウントを作れるようにする（招待コードをオフ） | `/signup`、**誰でも (招待コードをオフ)** |
| 新しいアカウントを止める | `/signup`、**誰も作成できない (登録停止)** |
| アカウントを探す | **アカウント**でメールアドレスの一部を入力 |
| バックアップ | `/backup`（[バックアップと復元](#バックアップと復元)） |

| キー | |
|---|---|
| `↑` `↓` | 移動 |
| `Enter` | 開く、確定 |
| `Tab`、`←` `→` | 次の画面 |
| `/` | コマンド（`Tab` で補完） |
| `Esc` | 戻る |
| `Ctrl+C` | 終了 |

画面はシステムの言語（英語、韓国語、日本語、中国語）に従います。`--lang ja` で指定することもできます。

既定では、アカウントを作るには招待コードが必要です。Sara Browser が招待コードなしで登録を送るとサーバーが断り、
ブラウザーに「This server needs an invite code to sign up」と表示されます。招待コードをオフにすると、誰でもコードなしで
アカウントを作れます（コードが送られても使用回数は減りません）。`/signup` はすぐに反映され、設定ファイルの
`SARA_SYNC_REGISTRATION` より優先されます。

### スクリプト用のコマンド

`sudo sara-sync-admin <コマンド>` は画面なしで同じことをします。

| コマンド | 内容 |
|---|---|
| `invite [--uses N] [--expires-days D]` | 新しい招待コードを表示します |
| `signup [invite\|open\|closed]` | アカウントを作れる人を表示、または変更します。`open` で招待コードがオフになります |
| `list-users` | アカウントの一覧を表示します |
| `reset-account <メール>` | パスワードと回復キーの両方をなくした人に渡すリセットコードを表示します (使うと同期したデータは消えます) |
| `delete-user <メール>` | アカウントとそのデータを削除します |
| `stats` | アカウント・デバイス・レコードの数と保存容量を表示します |
| `backup <ファイル>` | データベースの一貫したコピーを書き出します |

## 設定

設定はすべて `/etc/sara-sync-server/config` の環境変数です。
`sara-sync-server serve --help` ですべてのオプションを確認できます。

| 設定 | 初期値 | 意味 |
|---|---|---|
| `SARA_SYNC_LISTEN` | `127.0.0.1:8080` | HTTP のアドレス |
| `SARA_SYNC_REGISTRATION` | `invite` | `invite`、`open`、`closed`（`/signup` で選ぶまで） |
| `SARA_SYNC_DOMAIN` | | 自動の証明書を取るドメイン (カンマ区切り) |
| `SARA_SYNC_ACME_EMAIL` | | Let's Encrypt の連絡先メール |
| `SARA_SYNC_TLS_CERT`、`SARA_SYNC_TLS_KEY` | | 自分の証明書 (PEM) |
| `SARA_SYNC_HTTPS_LISTEN` | `0.0.0.0:443` | HTTPS のアドレス |
| `SARA_SYNC_PUBLIC_URL` | 上の設定から決まる | デバイスが接続するアドレス |
| `SARA_SYNC_TRUSTED_PROXIES` | | リバースプロキシの IP (カンマ区切り) |
| `SARA_SYNC_DATA_DIR` | `/var/lib/sara-sync-server` | データベースと証明書 |
| `SARA_SYNC_LOG` | `info` | ログの詳しさ (`journalctl -u sara-sync-server`) |

## バックアップと復元

サーバーの動作中でもバックアップできます。管理画面の `/backup` か、次のコマンドを使います。

```sh
sudo sara-sync-admin backup /var/lib/sara-sync-server/backup-$(date +%F).db
```

バックアップから戻します。

```sh
sudo systemctl stop sara-sync-server
sudo rm -f /var/lib/sara-sync-server/sara-sync.db-wal /var/lib/sara-sync-server/sara-sync.db-shm
sudo install -o sara-sync -g sara-sync -m 640 backup.db /var/lib/sara-sync-server/sara-sync.db
sudo systemctl start sara-sync-server
```

## アップデートと削除

- SaraOS: システムのアップデートと一緒に届きます。削除は `sudo pacman -R sara-sync-server`。
- ほかのディストリビューション: インストールのコマンドをもう一度実行するとアップデートされます。削除は
  `curl -fsSL …/install.sh | sudo sh -s -- --uninstall` (データと設定は残ります)。

## 動作確認

`scripts/smoke-test.sh` はテスト用のアカウントを作り、2 台のデバイスの間で 2 件のレコードを同期してから
アカウントを削除します。`scripts/healthcheck.sh` はほかのコンピューターから何も変えずにサーバーと証明書の期限を確かめます。

```sh
scripts/smoke-test.sh --invite "$(sudo sara-sync-admin invite | tail -n 1)" http://127.0.0.1:8080
scripts/healthcheck.sh https://sync.example.com
```

## ソースからビルド

Rust (stable) が必要です。

```sh
cargo build --release --locked
./target/release/sara-sync-server --dev --data ./data   # http://127.0.0.1:8080、だれでも登録可
cargo test --workspace --locked
```

`proto/` は Sara Browser と共有するプロトコルの型、`server/` はサーバーです。

## ライセンス

MIT。[LICENSE](LICENSE) をご覧ください。

