# Sara Sync server

**English** · [한국어](README.ko.md) · [日本語](README.ja.md) · [简体中文](README.zh.md)

The sync server of [Sara Browser](https://sara-os.com). It keeps your bookmarks, tabs, Spaces,
history, passwords, extensions and settings in step across your devices. Everything is encrypted
on your devices before it is sent, so the server only stores data it cannot read.

It is one program with a built-in database (SQLite). Install it and it runs as a system service.

- [Install](#install)
- [Connect Sara Browser](#connect-sara-browser)
- [Use it from other devices (HTTPS)](#use-it-from-other-devices-https)
- [Accounts and invite codes](#accounts-and-invite-codes)
- [Manage it in a web browser](#manage-it-in-a-web-browser)
- [Settings](#settings)
- [Back up and restore](#back-up-and-restore)
- [Update and uninstall](#update-and-uninstall)
- [Check it](#check-it)
- [Build from source](#build-from-source)

## Install

### On SaraOS

```sh
sudo pacman -S sara-sync-server
```

The package creates the `sara-sync` user and starts the `sara-sync-server` service right away.

### On other Linux distributions

Any Linux with systemd, on x86_64 or aarch64:

```sh
curl -fsSL https://raw.githubusercontent.com/sara-os-org/sara-browser-sync/main/install.sh | sudo sh
```

The script downloads the latest release, checks its SHA-256 and installs:

| What | Where |
|---|---|
| Server and admin command | `/usr/local/bin/sara-sync-server`, `/usr/local/bin/sara-sync-admin` |
| Service | `/etc/systemd/system/sara-sync-server.service` (enabled and started) |
| Settings | `/etc/sara-sync-server/config` |
| Data | `/var/lib/sara-sync-server/` |

To install a specific version: `curl -fsSL …/install.sh | sudo sh -s -- --version v0.1.0`.
On SaraOS the same script installs the package with pacman.

Check that it runs:

```sh
systemctl status sara-sync-server
```

## Connect Sara Browser

1. Make an invite code on the server: `sudo sara-sync-admin invite`
2. In Sara Browser, open sync sign-in and enter the server address:
   - Sara Browser on the same computer: `http://localhost:8080`
   - Other devices: `https://<your domain>` (see the next section)
3. Create an account with the invite code. Sign in with the same account on your other devices.

## Use it from other devices (HTTPS)

Sara Browser connects to other machines only over HTTPS. Pick one of these and edit
`/etc/sara-sync-server/config`, then run `sudo systemctl restart sara-sync-server`.

**Automatic certificate.** You have a domain whose DNS points to this machine, and port 443 is
reachable from the internet. The server gets and renews a Let's Encrypt certificate itself.

```sh
SARA_SYNC_DOMAIN=sync.example.com
SARA_SYNC_ACME_EMAIL=you@example.com
```

**Your own certificate.** The files must be readable by the `sara-sync` user. `sudo systemctl
reload sara-sync-server` re-reads them after a renewal.

```sh
SARA_SYNC_TLS_CERT=/etc/sara-sync-server/fullchain.pem
SARA_SYNC_TLS_KEY=/etc/sara-sync-server/privkey.pem
SARA_SYNC_PUBLIC_URL=https://sync.example.com
```

**Behind your reverse proxy** (Caddy, nginx, …). Forward to `127.0.0.1:8080` and tell the server
its address and the proxy's IP.

```sh
SARA_SYNC_PUBLIC_URL=https://sync.example.com
SARA_SYNC_TRUSTED_PROXIES=127.0.0.1
```

## Accounts and invite codes

New accounts need an invite code by default. Run admin commands with `sudo sara-sync-admin`:

| Command | What it does |
|---|---|
| `invite [--uses N] [--expires-days D]` | Prints a new invite code |
| `list-users` | Lists accounts |
| `reset-account <email>` | Prints a reset code for someone who lost their password and recovery key (their synced data is deleted when it is used) |
| `delete-user <email>` | Deletes an account and its data |
| `stats` | Shows accounts, devices, records and stored bytes |
| `backup <file>` | Writes a consistent copy of the database |
| `web` | Opens the admin website until Ctrl+C ([below](#manage-it-in-a-web-browser)) |
| `web-link` | Prints a sign-in link for the admin website service |

To let anyone create an account, set `SARA_SYNC_REGISTRATION=open` (`closed` stops sign-ups).

## Manage it in a web browser

The admin website shows accounts, devices and stored data, makes invite and reset codes, deletes
accounts and downloads a backup.

**Now and then.** Run this on the server. It prints a sign-in link and keeps the website open
until you press Ctrl+C.

```sh
sudo sara-sync-admin web
```

**Always on.** Run it as a service and get a sign-in link when you need one. A link works once,
within 15 minutes.

```sh
sudo systemctl enable --now sara-sync-web
sudo sara-sync-admin web-link
```

To turn it off: `sudo systemctl disable --now sara-sync-web`.

**From another computer.** With [HTTPS](#use-it-from-other-devices-https) set up, the website also
opens at `https://<your domain>/admin/` while it runs, on the same port and certificate; the
commands print that link first. Without HTTPS it listens on `127.0.0.1:8081` (this computer only):
open an SSH tunnel, then open the link on your computer.

```sh
ssh -L 8081:127.0.0.1:8081 you@your-server
```

To use another address, set `SARA_SYNC_ADMIN_LISTEN` in `/etc/sara-sync-server/config` (the
website uses plain HTTP).

## Settings

All settings are environment variables in `/etc/sara-sync-server/config`.
`sara-sync-server serve --help` lists every option.

| Setting | Default | Meaning |
|---|---|---|
| `SARA_SYNC_LISTEN` | `127.0.0.1:8080` | Plain HTTP address |
| `SARA_SYNC_REGISTRATION` | `invite` | `invite`, `open` or `closed` |
| `SARA_SYNC_DOMAIN` | | Domain(s) for the automatic certificate, comma-separated |
| `SARA_SYNC_ACME_EMAIL` | | Contact email for Let's Encrypt |
| `SARA_SYNC_TLS_CERT`, `SARA_SYNC_TLS_KEY` | | Your own certificate (PEM) |
| `SARA_SYNC_HTTPS_LISTEN` | `0.0.0.0:443` | HTTPS address |
| `SARA_SYNC_PUBLIC_URL` | from the above | The address devices use |
| `SARA_SYNC_TRUSTED_PROXIES` | | Reverse proxy IPs, comma-separated |
| `SARA_SYNC_DATA_DIR` | `/var/lib/sara-sync-server` | Database and certificates |
| `SARA_SYNC_ADMIN_LISTEN` | `127.0.0.1:8081` | Admin website address |
| `SARA_SYNC_LOG` | `info` | Log level (`journalctl -u sara-sync-server`) |

## Back up and restore

Back up while the server runs:

```sh
sudo sara-sync-admin backup /var/lib/sara-sync-server/backup-$(date +%F).db
```

Restore a backup:

```sh
sudo systemctl stop sara-sync-server
sudo rm -f /var/lib/sara-sync-server/sara-sync.db-wal /var/lib/sara-sync-server/sara-sync.db-shm
sudo install -o sara-sync -g sara-sync -m 640 backup.db /var/lib/sara-sync-server/sara-sync.db
sudo systemctl start sara-sync-server
```

## Update and uninstall

- SaraOS: updates come with system updates. Uninstall: `sudo pacman -R sara-sync-server`.
- Other distributions: run the install command again to update. Uninstall:
  `curl -fsSL …/install.sh | sudo sh -s -- --uninstall` (keeps your data and settings).

## Check it

`scripts/smoke-test.sh` creates a test account, syncs two records between two simulated devices
and deletes the account. `scripts/healthcheck.sh` checks a server from another machine without
changing anything, including the certificate's expiry.

```sh
scripts/smoke-test.sh --invite "$(sudo sara-sync-admin invite | tail -n 1)" http://127.0.0.1:8080
scripts/healthcheck.sh https://sync.example.com
```

## Build from source

Needs Rust (stable).

```sh
cargo build --release --locked
./target/release/sara-sync-server --dev --data ./data   # open sign-up on http://127.0.0.1:8080
cargo test --workspace --locked
```

`proto/` holds the protocol types shared with Sara Browser; `server/` is the server.

## License

MIT. See [LICENSE](LICENSE).
