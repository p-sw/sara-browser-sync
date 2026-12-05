# Sara Sync 服务器

[English](README.md) · [한국어](README.ko.md) · [日本語](README.ja.md) · **简体中文**

[Sara Browser](https://sara-os.com) 的同步服务器。它让书签、标签页、空间、历史记录、密码、扩展程序和设置
在你的多台设备之间保持一致。所有数据都会先在设备上加密再发送，服务器只保存它无法读取的数据。

它是一个内置数据库 (SQLite) 的程序。安装后会立即作为系统服务运行。

- [安装](#安装)
- [连接 Sara Browser](#连接-sara-browser)
- [在其他设备上使用 (HTTPS)](#在其他设备上使用-https)
- [管理账户和邀请码](#管理账户和邀请码)
- [设置](#设置)
- [备份和恢复](#备份和恢复)
- [更新和卸载](#更新和卸载)
- [检查运行状态](#检查运行状态)
- [从源代码构建](#从源代码构建)

## 安装

### 在 SaraOS 上

```sh
sudo pacman -S sara-sync-server
```

软件包会创建 `sara-sync` 用户，并立即启动 `sara-sync-server` 服务。

### 在其他 Linux 发行版上

任何使用 systemd 的 Linux (x86_64、aarch64) 都可以:

```sh
curl -fsSL https://raw.githubusercontent.com/sara-os-org/sara-browser-sync/main/install.sh | sudo sh
```

脚本会下载最新版本，校验 SHA-256，然后安装:

| 内容 | 位置 |
|---|---|
| 服务器和管理命令 | `/usr/local/bin/sara-sync-server`、`/usr/local/bin/sara-sync-admin` |
| 服务 | `/etc/systemd/system/sara-sync-server.service` (已启用并启动) |
| 设置 | `/etc/sara-sync-server/config` |
| 数据 | `/var/lib/sara-sync-server/` |

安装指定版本: `curl -fsSL …/install.sh | sudo sh -s -- --version v0.1.0`。
在 SaraOS 上，同一个脚本会用 pacman 安装软件包。

确认它正在运行:

```sh
systemctl status sara-sync-server
```

## 连接 Sara Browser

1. 在服务器上生成邀请码: `sudo sara-sync-admin invite`
2. 在 Sara Browser 中打开同步登录，输入服务器地址:
   - 同一台电脑上的 Sara Browser: `http://localhost:8080`
   - 其他设备: `https://<你的域名>` (见下一节)
3. 用邀请码创建账户。在其他设备上用同一个账户登录。

## 在其他设备上使用 (HTTPS)

Sara Browser 只通过 HTTPS 连接其他电脑上的服务器。选择下面一种方式，编辑
`/etc/sara-sync-server/config`，然后运行 `sudo systemctl restart sara-sync-server`。

**自动证书。** 你有一个 DNS 指向这台电脑的域名，并且可以从互联网访问 443 端口。
服务器会自己申请并续期 Let's Encrypt 证书。

```sh
SARA_SYNC_DOMAIN=sync.example.com
SARA_SYNC_ACME_EMAIL=you@example.com
```

**自己的证书。** 文件需要能被 `sara-sync` 用户读取。证书续期后运行
`sudo systemctl reload sara-sync-server` 重新读取。

```sh
SARA_SYNC_TLS_CERT=/etc/sara-sync-server/fullchain.pem
SARA_SYNC_TLS_KEY=/etc/sara-sync-server/privkey.pem
SARA_SYNC_PUBLIC_URL=https://sync.example.com
```

**在反向代理后面** (Caddy、nginx 等)。转发到 `127.0.0.1:8080`，并告诉服务器它的外部地址和代理的 IP。

```sh
SARA_SYNC_PUBLIC_URL=https://sync.example.com
SARA_SYNC_TRUSTED_PROXIES=127.0.0.1
```

## 管理账户和邀请码

在服务器上运行（从其他电脑通过 SSH 连接）。管理界面会在终端中打开，只用键盘即可操作。

```sh
sudo sara-sync-admin
```

![管理界面：账户](docs/images/admin-accounts.png)

界面有三个视图：**概览**（合计、服务器地址、数据库大小）、**账户**（设备、上次同步、存储数据）和**邀请码**。
在底部的输入框中输入 `/` 即可看到命令。

| 想要 | 操作 |
|---|---|
| 生成邀请码 | `/invite`，选择可用次数和有效期，按 Enter。**复制**会把它放进剪贴板 |
| 帮助同时丢失密码和恢复密钥的人 | 在**账户**中选择账户，按 Enter，选择**重置码**。使用该代码后，其已同步的数据会被删除 |
| 删除账户 | 选择账户，按 Enter，选择**删除账户**，输入邮箱 |
| 删除邀请码 | 在**邀请码**中选择它，按 Enter |
| 让任何人都能创建账户（关闭邀请码） | `/signup`，选择**任何人（关闭邀请码）** |
| 停止创建新账户 | `/signup`，选择**任何人都不行（关闭注册）** |
| 查找账户 | 在**账户**中输入邮箱的一部分 |
| 备份 | `/backup`（[备份和恢复](#备份和恢复)） |

| 按键 | |
|---|---|
| `↑` `↓` | 移动 |
| `Enter` | 打开、确认 |
| `Tab`、`←` `→` | 下一个视图 |
| `/` | 命令（`Tab` 补全） |
| `Esc` | 返回 |
| `Ctrl+C` | 退出 |

界面跟随系统语言（英语、韩语、日语、中文）；也可以用 `--lang zh` 指定。

默认情况下，创建账户需要邀请码。Sara Browser 不带邀请码发送注册时，服务器会拒绝，浏览器显示
“This server needs an invite code to sign up”。关闭邀请码后，任何人都可以不用邀请码创建账户（即使发送了邀请码，也不会减少次数）。
`/signup` 立即生效，并优先于设置文件中的 `SARA_SYNC_REGISTRATION`。

### 用于脚本的命令

`sudo sara-sync-admin <命令>` 不打开界面，做同样的事：

| 命令 | 作用 |
|---|---|
| `invite [--uses N] [--expires-days D]` | 显示一个新的邀请码 |
| `signup [invite\|open\|closed]` | 显示或更改谁可以创建账户；`open` 会关闭邀请码 |
| `list-users` | 列出账户 |
| `reset-account <邮箱>` | 为同时丢失密码和恢复密钥的人显示重置码 (使用后其已同步的数据会被删除) |
| `delete-user <邮箱>` | 删除账户及其数据 |
| `stats` | 显示账户、设备、记录数量和存储用量 |
| `backup <文件>` | 写出数据库的一致副本 |

## 设置

所有设置都是 `/etc/sara-sync-server/config` 中的环境变量。
`sara-sync-server serve --help` 会列出所有选项。

| 设置 | 默认值 | 含义 |
|---|---|---|
| `SARA_SYNC_LISTEN` | `127.0.0.1:8080` | HTTP 地址 |
| `SARA_SYNC_REGISTRATION` | `invite` | `invite`、`open` 或 `closed`（直到用 `/signup` 选择） |
| `SARA_SYNC_DOMAIN` | | 申请自动证书的域名 (逗号分隔) |
| `SARA_SYNC_ACME_EMAIL` | | Let's Encrypt 联系邮箱 |
| `SARA_SYNC_TLS_CERT`、`SARA_SYNC_TLS_KEY` | | 自己的证书 (PEM) |
| `SARA_SYNC_HTTPS_LISTEN` | `0.0.0.0:443` | HTTPS 地址 |
| `SARA_SYNC_PUBLIC_URL` | 由上面的设置决定 | 设备连接的地址 |
| `SARA_SYNC_TRUSTED_PROXIES` | | 反向代理 IP (逗号分隔) |
| `SARA_SYNC_DATA_DIR` | `/var/lib/sara-sync-server` | 数据库和证书 |
| `SARA_SYNC_LOG` | `info` | 日志级别 (`journalctl -u sara-sync-server`) |

## 备份和恢复

服务器运行时也可以备份：在管理界面中使用 `/backup`，或者：

```sh
sudo sara-sync-admin backup /var/lib/sara-sync-server/backup-$(date +%F).db
```

从备份恢复:

```sh
sudo systemctl stop sara-sync-server
sudo rm -f /var/lib/sara-sync-server/sara-sync.db-wal /var/lib/sara-sync-server/sara-sync.db-shm
sudo install -o sara-sync -g sara-sync -m 640 backup.db /var/lib/sara-sync-server/sara-sync.db
sudo systemctl start sara-sync-server
```

## 更新和卸载

- SaraOS: 随系统更新一起更新。卸载: `sudo pacman -R sara-sync-server`。
- 其他发行版: 再次运行安装命令即可更新。卸载:
  `curl -fsSL …/install.sh | sudo sh -s -- --uninstall` (保留数据和设置)。

## 检查运行状态

`scripts/smoke-test.sh` 会创建一个测试账户，在两台模拟设备之间同步两条记录，然后删除该账户。
`scripts/healthcheck.sh` 从另一台电脑检查服务器和证书有效期，不做任何更改。

```sh
scripts/smoke-test.sh --invite "$(sudo sara-sync-admin invite | tail -n 1)" http://127.0.0.1:8080
scripts/healthcheck.sh https://sync.example.com
```

## 从源代码构建

需要 Rust (stable)。

```sh
cargo build --release --locked
./target/release/sara-sync-server --dev --data ./data   # http://127.0.0.1:8080，任何人都可注册
cargo test --workspace --locked
```

`proto/` 是与 Sara Browser 共享的协议类型，`server/` 是服务器。

## 许可证

MIT。见 [LICENSE](LICENSE)。

