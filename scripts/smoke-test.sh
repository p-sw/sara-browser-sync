#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright 2026 The Sara Browser Authors. MIT.
#
# smoke-test.sh — checks a running Sara Sync server end to end with curl
# (README "Check it"): discovery → register device A (with an invite
# code) → device A uploads two records → device B logs in to the same
# account → device B sees and downloads them → the test account is deleted.
# Records are opaque test envelopes (no real data, no crypto); the account is
# smoke-<random>@example.invalid and is removed at the end (unless --keep).
#
#   ./smoke-test.sh [--invite CODE] [--cacert FILE] [--resolve HOST:PORT:ADDR] [--keep] URL
#
#   URL        https://sync.example.com (or http://127.0.0.1:8080 on the same machine)
#   --invite   invite code (servers with SARA_SYNC_REGISTRATION=invite)
#   --cacert   CA certificate to trust (a self-signed or private CA certificate)
#   --resolve  passed to curl, e.g. sync.example.com:443:127.0.0.1 (no DNS yet)
#   --keep     keep the test account
#
# Needs bash, curl, base64, od, tr, sed (Linux). Exit 0 = every step passed.
# shellcheck disable=SC2015  # `check && check || fail` = fail when any check fails (intended)
set -euo pipefail

INVITE="" KEEP=0 BASE=""
CURL=(curl -sS --max-time 20)
while (($#)); do
  case $1 in
    --invite) INVITE=${2:?}; shift 2 ;;
    --cacert) CURL+=(--cacert "${2:?}"); shift 2 ;;
    --resolve) CURL+=(--resolve "${2:?}"); shift 2 ;;
    --keep) KEEP=1; shift ;;
    -h|--help) sed -n '5,20p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "smoke-test: unknown option $1" >&2; exit 2 ;;
    *) BASE=${1%/}; shift ;;
  esac
done
[[ -n $BASE ]] || { echo "usage: $0 [--invite CODE] [--cacert FILE] [--resolve H:P:A] [--keep] URL" >&2; exit 2; }

TMP=$(mktemp -d)
trap 'rm -f "$TMP"/*; rmdir "$TMP"' EXIT
STEP=0
pass() { echo "PASS $STEP. $*"; }
fail() { echo "FAIL $STEP. $*" >&2; [[ -s $TMP/body ]] && { echo "--- response:" >&2; head -c 2000 "$TMP/body" >&2; echo >&2; }; exit 1; }
# req METHOD PATH [curl args...] → sets CODE, body in $TMP/body
req() {
  local method=$1 path=$2
  shift 2
  STEP=$((STEP + 1))
  CODE=$("${CURL[@]}" -X "$method" -o "$TMP/body" -w '%{http_code}' "$@" "$BASE$path") || fail "$method $path: curl failed (TLS, DNS or connection)"
}
field() { sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" "$TMP/body"; }
b64u() { head -c "$1" /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n'; }
uuid() { cat /proc/sys/kernel/random/uuid; }

P='Sara-Sync-Protocol: 1'
J='Content-Type: application/json'
CLIENT='Sara-Client: sara/0.1.0-smoke; proto=1; schemas=bookmarks:1,extensions:1,history:1,history_deletes:1,meta:1,passwords:1,prefs:1,spaces:1,tabs:1'
EMAIL="smoke-$(head -c 6 /dev/urandom | od -An -tx1 | tr -d ' \n')@example.invalid"
AUTH_KEY=$(b64u 32)
SALT=$(b64u 16)
DEV_A=$(uuid)
DEV_B=$(uuid)
REC1=$(uuid)
REC2=$(uuid)
INV=null
[[ -n $INVITE ]] && INV="\"$INVITE\""

req GET /.well-known/sara-sync
[[ $CODE == 200 ]] && grep -q '"service":"sara-sync"' "$TMP/body" || fail "discovery: HTTP $CODE"
pass "discovery: $(sed -n 's/.*"registration":"\([^"]*\)".*/registration=\1/p' "$TMP/body"), $(sed -n 's/.*"public_url":"\([^"]*\)".*/public_url=\1/p' "$TMP/body")"

req POST /v1/account/register -H "$P" -H "$J" -d '{"email":"'"$EMAIL"'","invite":'"$INV"',"auth_key":"'"$AUTH_KEY"'",
  "kdf":{"alg":"scrypt","n":131072,"r":8,"p":1,"salt":"'"$SALT"'"},
  "wrapped_root_key":"AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w",
  "recovery":{"wrapped_root_key":"AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMk","verifier":"'"$(b64u 32)"'"},
  "device":{"id":"'"$DEV_A"'","platform":"linux"}}'
[[ $CODE == 201 ]] || fail "register device A ($EMAIL): HTTP $CODE"
TOKEN_A=$(field access_token)
pass "register device A: HTTP 201 ($EMAIL)"

req POST /v1/storage/bookmarks -H "$P" -H "$J" -H "Authorization: Bearer $TOKEN_A" -H "$CLIENT" \
  -H 'Sara-If-Unmodified-Since-Seq: 0' -H "Sara-Upload-Id: $DEV_A.1" \
  -d '{"records":[{"id":"'"$REC1"'","payload":"AXNtb2tlLXRlc3QtMQ"},{"id":"'"$REC2"'","payload":"AXNtb2tlLXRlc3QtMg"}]}'
[[ $CODE == 200 ]] && grep -q '"seq":1' "$TMP/body" || fail "device A upload: HTTP $CODE"
pass "device A upload 2 records: HTTP 200 $(cat "$TMP/body")"

req POST /v1/session/login -H "$P" -H "$J" -d '{"email":"'"$EMAIL"'","auth_key":"'"$AUTH_KEY"'","device":{"id":"'"$DEV_B"'","platform":"linux"}}'
[[ $CODE == 200 ]] || fail "login device B: HTTP $CODE"
TOKEN_B=$(field access_token)
pass "login device B: HTTP 200"

req GET /v1/info/collections -H "$P" -H "Authorization: Bearer $TOKEN_B" -H "$CLIENT"
[[ $CODE == 200 ]] && grep -q '"bookmarks":{"last_seq":1' "$TMP/body" || fail "device B info/collections: HTTP $CODE"
pass "device B info/collections: HTTP 200, bookmarks last_seq=1"

req GET '/v1/storage/bookmarks?since=0' -H "$P" -H "Authorization: Bearer $TOKEN_B" -H "$CLIENT"
[[ $CODE == 200 ]] && grep -q "$REC1" "$TMP/body" && grep -q "$REC2" "$TMP/body" && grep -q '"more":false' "$TMP/body" \
  || fail "device B download: HTTP $CODE"
pass "device B download: HTTP 200, both records, complete_through=$(sed -n 's/.*"complete_through":\([0-9]*\).*/\1/p' "$TMP/body")"

if ((KEEP)); then
  echo "kept test account $EMAIL"
else
  req DELETE /v1/account -H "$P" -H "$J" -H "Authorization: Bearer $TOKEN_B" -d '{"auth_key":"'"$AUTH_KEY"'"}'
  [[ $CODE == 204 ]] || fail "delete test account: HTTP $CODE"
  pass "delete test account: HTTP 204"
fi
echo "smoke-test: OK ($BASE)"
