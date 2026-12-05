#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright 2026 The Sara Browser Authors. MIT.
#
# healthcheck.sh — outside-in check of a running Sara Sync server
# from outside: run it from another machine (cron, a laptop),
# not on the server. Read-only: it creates no account and sends no data.
#
#   ./healthcheck.sh [--min-cert-days N] [--cacert FILE] [--resolve HOST:PORT:ADDR] URL
#
#   URL               https://sync.example.com
#   --min-cert-days   fail when the TLS certificate expires in fewer days (default 14;
#                     Caddy renews ~30 days before expiry, so < 14 means renewal is broken)
#   --cacert          CA certificate to trust (Caddy local_certs: root.crt)
#   --resolve         passed to curl, e.g. sync.example.com:443:127.0.0.1 (no DNS yet)
#
# Checks: 1. GET /healthz = 200 "ok" (server + database)  2. GET /.well-known/sara-sync
# is Sara Sync discovery JSON  3. the certificate's days left (needs openssl; skipped
# with a note if missing or the URL is plain http).
# Exit 0 = healthy, 1 = a check failed, 2 = usage. One line per check on stdout.
set -euo pipefail

MIN_DAYS=14 BASE="" CACERT="" RESOLVE=""
CURL=(curl -sS --max-time 15)
while (($#)); do
  case $1 in
    --min-cert-days) MIN_DAYS=${2:?}; shift 2 ;;
    --cacert) CACERT=${2:?}; CURL+=(--cacert "$CACERT"); shift 2 ;;
    --resolve) RESOLVE=${2:?}; CURL+=(--resolve "$RESOLVE"); shift 2 ;;
    -h|--help) sed -n '5,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "healthcheck: unknown option $1" >&2; exit 2 ;;
    *) BASE=${1%/}; shift ;;
  esac
done
[[ -n $BASE ]] || { echo "usage: $0 [--min-cert-days N] [--cacert FILE] [--resolve H:P:A] URL" >&2; exit 2; }
[[ $MIN_DAYS =~ ^[0-9]+$ ]] || { echo "healthcheck: --min-cert-days needs a number" >&2; exit 2; }

TMP=$(mktemp)
trap 'rm -f "$TMP" "$TMP.err"' EXIT
FAILED=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; FAILED=1; }

# 1. /healthz
if code=$("${CURL[@]}" -o "$TMP" -w '%{http_code}' "$BASE/healthz" 2>"$TMP.err"); then
  if [[ $code == 200 && $(tr -d '\r\n' <"$TMP") == ok ]]; then ok "healthz: 200 ok"
  else bad "healthz: HTTP $code $(head -c 80 "$TMP" | tr -d '\r\n')"; fi
else
  bad "healthz: $(head -n 1 "$TMP.err")"
fi

# 2. discovery
if code=$("${CURL[@]}" -o "$TMP" -w '%{http_code}' "$BASE/.well-known/sara-sync" 2>"$TMP.err"); then
  if [[ $code == 200 ]] && grep -q '"service"[[:space:]]*:[[:space:]]*"sara-sync"' "$TMP"; then
    reg=$(sed -n 's/.*"registration"[[:space:]]*:[[:space:]]*"\([a-z]*\)".*/\1/p' "$TMP")
    ok "discovery: sara-sync${reg:+ (registration: $reg)}"
  else
    bad "discovery: HTTP $code, not Sara Sync discovery JSON"
  fi
else
  bad "discovery: $(head -n 1 "$TMP.err")"
fi

# 3. certificate days left
if [[ $BASE != https://* ]]; then
  echo "SKIP cert: $BASE is not https"
elif ! command -v openssl >/dev/null; then
  echo "SKIP cert: openssl not installed"
else
  hostport=${BASE#https://}; hostport=${hostport%%/*}
  host=${hostport%%:*}; port=443
  [[ $hostport == *:* ]] && port=${hostport##*:}
  connect="$host:$port"
  if [[ -n $RESOLVE ]]; then connect="${RESOLVE##*:}:$port"; fi
  end=$(openssl s_client -connect "$connect" -servername "$host" </dev/null 2>/dev/null \
        | openssl x509 -noout -enddate 2>/dev/null | sed 's/^notAfter=//') || end=""
  if [[ -z $end ]]; then
    bad "cert: could not read the certificate of $connect"
  else
    left=$(( ($(date -d "$end" +%s) - $(date +%s)) / 86400 ))
    if (( left >= MIN_DAYS )); then ok "cert: $left days left (until $end)"
    else bad "cert: only $left days left (until $end; minimum $MIN_DAYS)"; fi
  fi
fi

if ((FAILED)); then echo "healthcheck: FAIL $BASE"; exit 1; fi
echo "healthcheck: OK $BASE"
