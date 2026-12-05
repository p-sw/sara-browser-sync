# Sara Sync 서버

[English](README.md) · **한국어** · [日本語](README.ja.md) · [简体中文](README.zh.md)

[Sara Browser](https://sara-os.com)의 동기화 서버예요. 북마크, 탭, 스페이스, 방문 기록, 비밀번호, 확장
프로그램, 설정을 여러 기기에서 똑같이 맞춰 줘요. 모든 데이터는 기기에서 암호화한 뒤 보내기 때문에
서버는 읽을 수 없는 데이터만 저장해요.

데이터베이스(SQLite)가 들어 있는 프로그램 하나예요. 설치하면 바로 시스템 서비스로 돌아가요.

- [설치](#설치)
- [Sara Browser 연결하기](#sara-browser-연결하기)
- [다른 기기에서 쓰기 (HTTPS)](#다른-기기에서-쓰기-https)
- [계정과 초대 코드](#계정과-초대-코드)
- [웹 브라우저로 관리하기](#웹-브라우저로-관리하기)
- [설정](#설정)
- [백업과 복원](#백업과-복원)
- [업데이트와 삭제](#업데이트와-삭제)
- [동작 확인](#동작-확인)
- [소스에서 빌드](#소스에서-빌드)

## 설치

### SaraOS에서

```sh
sudo pacman -S sara-sync-server
```

패키지가 `sara-sync` 사용자를 만들고 `sara-sync-server` 서비스를 바로 시작해요.

### 다른 리눅스 배포판에서

systemd를 쓰는 리눅스(x86_64, aarch64)라면 어디서나 돼요.

```sh
curl -fsSL https://raw.githubusercontent.com/sara-os-org/sara-browser-sync/main/install.sh | sudo sh
```

스크립트가 최신 릴리스를 받아 SHA-256을 확인한 뒤 이렇게 설치해요.

| 무엇 | 어디 |
|---|---|
| 서버와 관리 명령 | `/usr/local/bin/sara-sync-server`, `/usr/local/bin/sara-sync-admin` |
| 서비스 | `/etc/systemd/system/sara-sync-server.service` (켜고 시작함) |
| 설정 | `/etc/sara-sync-server/config` |
| 데이터 | `/var/lib/sara-sync-server/` |

특정 버전을 설치하려면 `curl -fsSL …/install.sh | sudo sh -s -- --version v0.1.0`처럼 해요.
SaraOS에서는 같은 스크립트가 pacman으로 패키지를 설치해요.

돌아가는지 확인해요.

```sh
systemctl status sara-sync-server
```

## Sara Browser 연결하기

1. 서버에서 초대 코드를 만들어요: `sudo sara-sync-admin invite`
2. Sara Browser에서 동기화 로그인을 열고 서버 주소를 넣어요.
   - 같은 컴퓨터의 Sara Browser: `http://localhost:8080`
   - 다른 기기: `https://<내 도메인>` (다음 절)
3. 초대 코드로 계정을 만들어요. 다른 기기에서는 같은 계정으로 로그인해요.

## 다른 기기에서 쓰기 (HTTPS)

Sara Browser는 다른 컴퓨터의 서버에 HTTPS로만 연결해요. 아래 가운데 하나를 골라
`/etc/sara-sync-server/config`를 고친 뒤 `sudo systemctl restart sara-sync-server`를 실행해요.

**자동 인증서.** DNS가 이 컴퓨터를 가리키는 도메인이 있고, 인터넷에서 443 포트로 들어올 수 있을 때예요.
서버가 Let's Encrypt 인증서를 직접 받고 갱신해요.

```sh
SARA_SYNC_DOMAIN=sync.example.com
SARA_SYNC_ACME_EMAIL=you@example.com
```

**내 인증서.** 파일은 `sara-sync` 사용자가 읽을 수 있어야 해요. 인증서를 갱신한 뒤
`sudo systemctl reload sara-sync-server`를 실행하면 다시 읽어요.

```sh
SARA_SYNC_TLS_CERT=/etc/sara-sync-server/fullchain.pem
SARA_SYNC_TLS_KEY=/etc/sara-sync-server/privkey.pem
SARA_SYNC_PUBLIC_URL=https://sync.example.com
```

**리버스 프록시 뒤에서** (Caddy, nginx 등). `127.0.0.1:8080`으로 넘기고, 서버에 바깥 주소와 프록시 IP를
알려 줘요.

```sh
SARA_SYNC_PUBLIC_URL=https://sync.example.com
SARA_SYNC_TRUSTED_PROXIES=127.0.0.1
```

## 계정과 초대 코드

기본값은 초대 코드가 있어야 계정을 만들 수 있어요. 관리 명령은 `sudo sara-sync-admin`으로 실행해요.

| 명령 | 하는 일 |
|---|---|
| `invite [--uses N] [--expires-days D]` | 새 초대 코드를 출력해요 |
| `list-users` | 계정 목록을 보여 줘요 |
| `reset-account <이메일>` | 비밀번호와 복구 키를 모두 잃은 사람에게 줄 초기화 코드를 출력해요 (쓰면 동기화된 데이터가 지워져요) |
| `delete-user <이메일>` | 계정과 데이터를 지워요 |
| `stats` | 계정·기기·레코드 수와 저장한 용량을 보여 줘요 |
| `backup <파일>` | 데이터베이스를 그대로 복사해요 |
| `web` | Ctrl+C를 누를 때까지 관리 웹사이트를 열어요 ([아래](#웹-브라우저로-관리하기)) |
| `web-link` | 관리 웹사이트 서비스의 로그인 링크를 출력해요 |

누구나 계정을 만들게 하려면 `SARA_SYNC_REGISTRATION=open`, 가입을 막으려면 `closed`로 해요.

## 웹 브라우저로 관리하기

관리 웹사이트에서 계정·기기·저장한 용량을 보고, 초대 코드와 초기화 코드를 만들고, 계정을 지우고,
백업을 내려받아요.

**필요할 때만.** 서버에서 실행하면 로그인 링크를 출력하고, Ctrl+C를 누를 때까지 웹사이트가 열려 있어요.

```sh
sudo sara-sync-admin web
```

**계속 켜 두기.** 서비스로 실행하고, 필요할 때 로그인 링크를 받아요. 링크는 15분 안에 한 번만 쓸 수 있어요.

```sh
sudo systemctl enable --now sara-sync-web
sudo sara-sync-admin web-link
```

끄려면 `sudo systemctl disable --now sara-sync-web`.

**다른 컴퓨터에서.** [HTTPS](#다른-기기에서-쓰기-https)를 설정했으면 웹사이트가 떠 있는 동안
`https://<도메인>/admin/`으로도 열려요(같은 포트와 인증서). 명령이 이 링크를 먼저 출력해요. HTTPS가 없으면
`127.0.0.1:8081`(이 컴퓨터만)에서 열리니 SSH 터널을 연 뒤 내 컴퓨터에서 링크를 여세요.

```sh
ssh -L 8081:127.0.0.1:8081 you@your-server
```

다른 주소를 쓰려면 `/etc/sara-sync-server/config`에 `SARA_SYNC_ADMIN_LISTEN`을 적어요 (웹사이트는 HTTP로
열려요).

## 설정

설정은 모두 `/etc/sara-sync-server/config`의 환경 변수예요.
`sara-sync-server serve --help`에서 모든 옵션을 볼 수 있어요.

| 설정 | 기본값 | 뜻 |
|---|---|---|
| `SARA_SYNC_LISTEN` | `127.0.0.1:8080` | HTTP 주소 |
| `SARA_SYNC_REGISTRATION` | `invite` | `invite`, `open`, `closed` |
| `SARA_SYNC_DOMAIN` | | 자동 인증서를 받을 도메인 (쉼표로 여러 개) |
| `SARA_SYNC_ACME_EMAIL` | | Let's Encrypt 연락 이메일 |
| `SARA_SYNC_TLS_CERT`, `SARA_SYNC_TLS_KEY` | | 내 인증서 (PEM) |
| `SARA_SYNC_HTTPS_LISTEN` | `0.0.0.0:443` | HTTPS 주소 |
| `SARA_SYNC_PUBLIC_URL` | 위 설정에서 정함 | 기기가 접속하는 주소 |
| `SARA_SYNC_TRUSTED_PROXIES` | | 리버스 프록시 IP (쉼표로 여러 개) |
| `SARA_SYNC_DATA_DIR` | `/var/lib/sara-sync-server` | 데이터베이스와 인증서 |
| `SARA_SYNC_ADMIN_LISTEN` | `127.0.0.1:8081` | 관리 웹사이트 주소 |
| `SARA_SYNC_LOG` | `info` | 로그 수준 (`journalctl -u sara-sync-server`) |

## 백업과 복원

서버가 돌아가는 중에도 백업할 수 있어요.

```sh
sudo sara-sync-admin backup /var/lib/sara-sync-server/backup-$(date +%F).db
```

백업을 되돌려요.

```sh
sudo systemctl stop sara-sync-server
sudo rm -f /var/lib/sara-sync-server/sara-sync.db-wal /var/lib/sara-sync-server/sara-sync.db-shm
sudo install -o sara-sync -g sara-sync -m 640 backup.db /var/lib/sara-sync-server/sara-sync.db
sudo systemctl start sara-sync-server
```

## 업데이트와 삭제

- SaraOS: 시스템 업데이트에 함께 들어와요. 삭제는 `sudo pacman -R sara-sync-server`.
- 다른 배포판: 설치 명령을 다시 실행하면 업데이트돼요. 삭제는
  `curl -fsSL …/install.sh | sudo sh -s -- --uninstall` (데이터와 설정은 남겨요).

## 동작 확인

`scripts/smoke-test.sh`는 시험 계정을 만들어 기기 두 대 사이에 레코드 두 개를 동기화해 보고 계정을
지워요. `scripts/healthcheck.sh`는 다른 컴퓨터에서 아무것도 바꾸지 않고 서버와 인증서 만료일을 확인해요.

```sh
scripts/smoke-test.sh --invite "$(sudo sara-sync-admin invite | tail -n 1)" http://127.0.0.1:8080
scripts/healthcheck.sh https://sync.example.com
```

## 소스에서 빌드

Rust(stable)가 필요해요.

```sh
cargo build --release --locked
./target/release/sara-sync-server --dev --data ./data   # http://127.0.0.1:8080, 누구나 가입
cargo test --workspace --locked
```

`proto/`는 Sara Browser와 같이 쓰는 프로토콜 타입, `server/`는 서버예요.

## 라이선스

MIT. [LICENSE](LICENSE)를 보세요.
