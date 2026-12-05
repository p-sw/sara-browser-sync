#!/bin/sh
# Sara Sync server installer for Linux with systemd.
#
#   curl -fsSL https://raw.githubusercontent.com/sara-os-org/sara-browser-sync/main/install.sh | sudo sh
#
# On SaraOS it installs the `sara-sync-server` package with pacman. Elsewhere it
# downloads the release binary from GitHub, checks its SHA-256, and installs:
#   /usr/local/bin/sara-sync-server, /usr/local/bin/sara-sync-admin
#   /etc/systemd/system/sara-sync-server.service
#   /etc/sysusers.d/sara-sync-server.conf, /etc/sara-sync-server/config (kept if it exists)
# then starts the server. Running it again updates the binary.
#
# Options (after `sh -s --` when piped):
#   --version vX.Y.Z   install that release instead of the latest
#   --uninstall        stop and remove everything except the data (/var/lib/sara-sync-server)
#                      and the settings (/etc/sara-sync-server)
#   --no-start         install but do not enable/start the service
# Environment: SARA_SYNC_RELEASE_URL=<url> takes the release files from there instead of GitHub.
set -eu

REPO=sara-os-org/sara-browser-sync
PREFIX=/usr/local
version=latest
action=install
start=1

say() { printf '%s\n' "$*"; }
die() { printf 'sara-sync-server install: %s\n' "$*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case $1 in
    --version) [ $# -ge 2 ] || die "--version needs a value"; version=$2; shift 2 ;;
    --version=*) version=${1#*=}; shift ;;
    --uninstall) action=uninstall; shift ;;
    --no-start) start=0; shift ;;
    -h | --help) sed -n '2,19p' "$0" 2>/dev/null || true; exit 0 ;;
    *) die "unknown option: $1" ;;
    esac
done

[ "$(id -u)" = 0 ] || die "run as root (curl … | sudo sh)"
[ "$(uname -s)" = Linux ] || die "Linux only"
command -v systemctl >/dev/null 2>&1 || die "systemd is required"

os_id=
if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    os_id=$(. /etc/os-release && printf '%s' "${ID:-}")
fi

if [ "$action" = uninstall ]; then
    if [ "$os_id" = saraos ] && pacman -Q sara-sync-server >/dev/null 2>&1; then
        exec pacman -R --noconfirm sara-sync-server
    fi
    systemctl disable --now sara-sync-web.service sara-sync-server.service 2>/dev/null || true
    rm -f /etc/systemd/system/sara-sync-server.service /etc/systemd/system/sara-sync-web.service \
        "$PREFIX/bin/sara-sync-server" \
        "$PREFIX/bin/sara-sync-admin" /etc/sysusers.d/sara-sync-server.conf
    systemctl daemon-reload
    say "Removed. Data (/var/lib/sara-sync-server) and settings (/etc/sara-sync-server) are kept."
    exit 0
fi

# SaraOS: the package does everything (service user, unit, start).
if [ "$os_id" = saraos ]; then
    say "SaraOS: installing the sara-sync-server package"
    pacman -Sy --needed --noconfirm sara-sync-server
    exit 0
fi

case $(uname -m) in
x86_64 | amd64) arch=x86_64 ;;
aarch64 | arm64) arch=aarch64 ;;
*) die "no release binary for $(uname -m); build from source (README)" ;;
esac

fetch() { # url dest
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        die "curl or wget is required"
    fi
}

asset=sara-sync-server-$arch-linux.tar.gz
if [ -n "${SARA_SYNC_RELEASE_URL:-}" ]; then
    base=$SARA_SYNC_RELEASE_URL # a mirror or a local test server with the release files
elif [ "$version" = latest ]; then
    base=https://github.com/$REPO/releases/latest/download
else
    base=https://github.com/$REPO/releases/download/$version
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM
say "Downloading $asset ($version)"
fetch "$base/$asset" "$tmp/$asset"
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"
(cd "$tmp" && grep " $asset\$" SHA256SUMS | sha256sum -c - >/dev/null) || die "checksum mismatch"
tar -xzf "$tmp/$asset" -C "$tmp"
src=$tmp/sara-sync-server-$arch-linux
[ -x "$src/sara-sync-server" ] || die "archive has no sara-sync-server"

was_active=0
systemctl is-active --quiet sara-sync-server.service && was_active=1
# 0.2.0's admin website service is gone (the admin screen is `sara-sync-admin`).
if [ -e /etc/systemd/system/sara-sync-web.service ]; then
    systemctl disable --now sara-sync-web.service 2>/dev/null || true
    rm -f /etc/systemd/system/sara-sync-web.service
fi

install -Dm755 "$src/sara-sync-server" "$PREFIX/bin/sara-sync-server"
install -Dm755 "$src/packaging/sara-sync-admin" "$PREFIX/bin/sara-sync-admin"
for unit in "$src"/packaging/systemd/*.service; do
    name=${unit##*/}
    sed "s#^ExecStart=/usr/bin/#ExecStart=$PREFIX/bin/#" "$unit" >"$tmp/$name"
    install -Dm644 "$tmp/$name" "/etc/systemd/system/$name"
done
install -Dm644 "$src/packaging/sysusers.d/sara-sync-server.conf" /etc/sysusers.d/sara-sync-server.conf
if [ ! -e /etc/sara-sync-server/config ]; then
    install -Dm644 "$src/packaging/config" /etc/sara-sync-server/config
fi

if command -v systemd-sysusers >/dev/null 2>&1; then
    systemd-sysusers /etc/sysusers.d/sara-sync-server.conf
elif ! id sara-sync >/dev/null 2>&1; then
    useradd --system --home-dir /var/lib/sara-sync-server --no-create-home \
        --shell /usr/sbin/nologin --comment "Sara Sync server" sara-sync
fi

systemctl daemon-reload
if [ "$start" = 1 ]; then
    systemctl enable sara-sync-server.service >/dev/null
    if [ "$was_active" = 1 ]; then
        systemctl restart sara-sync-server.service
    else
        systemctl start sara-sync-server.service
    fi
fi

say ""
say "Installed $("$PREFIX/bin/sara-sync-server" version)."
if [ "$start" = 1 ]; then
    say "The service is running: systemctl status sara-sync-server"
fi
say "Settings: /etc/sara-sync-server/config   Invite code: sudo sara-sync-admin invite"
say "Accounts, invite codes and backups: sudo sara-sync-admin"
