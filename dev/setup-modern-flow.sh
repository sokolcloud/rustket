#!/usr/bin/env bash
# Switches on `Accounts_OAuth_Use_Modern_Flow` on the local dev Rocket.Chat: the
# server-side OAuth flow (`/oauth/<service>?loginClient=...`, ending on the web
# app's page, whose script redeems a one-time code and opens a link with a login
# token for the app) and the SAML hand-over by link, as Rocket.Chat 9.0 always
# behaves. The server sets its OAuth session cookie only over HTTPS (or with
# `X-Forwarded-Proto: https`): a browser on http://localhost:3000 ends on
# `/login`; the live tests send the header. Before its first write it saves the value it found (in
# $RUSTKET_DEV_STATE, default ~/.local/state/rustket-dev, one file per server; a
# later run keeps the first file). `--off` writes the saved value back (`false`
# when nothing was saved) and checks it by reading.
#
# The setting is off on the shared dev server: run `--off` when done.
set -euo pipefail

SERVER="${RUSTKET_TEST_SERVER:-http://localhost:3000}"
SERVER="${SERVER%/}"
KEY=Accounts_OAuth_Use_Modern_Flow
STATE_DIR="${RUSTKET_DEV_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/rustket-dev}"
SAVED="$STATE_DIR/setup-modern-flow.$(printf '%s' "$SERVER" | sed 's#^[a-z]*://##; s#[^A-Za-z0-9.-]#_#g').json"

die() { echo "setup-modern-flow: $*" >&2; exit 1; }
json() { python3 -c "import sys,json; d=json.load(sys.stdin); print($1)"; }

login=$(curl -sSf -X POST "$SERVER/api/v1/login" -H 'content-type: application/json' \
  -d '{"user":"admin","password":"adminpass"}') || die "admin login to $SERVER failed"
UID_=$(printf '%s' "$login" | json 'd["data"]["userId"]')
TOKEN=$(printf '%s' "$login" | json 'd["data"]["authToken"]')
CODE=$(printf '%s' adminpass | sha256sum | cut -d' ' -f1)
H=(-H "X-User-Id: $UID_" -H "X-Auth-Token: $TOKEN" -H 'content-type: application/json'
  -H 'x-2fa-method: password' -H "x-2fa-code: $CODE")
trap 'curl -s -X POST "$SERVER/api/v1/logout" "${H[@]}" >/dev/null' EXIT

set_setting() {
  curl -s -X POST "$SERVER/api/v1/settings/$1" "${H[@]}" -d "{\"value\":$2}" | grep -q '"success":true' \
    || die "failed to set $1"
}
# A setting's value as JSON.
get_setting() {
  local out
  out=$(curl -sSf "$SERVER/api/v1/settings/$1" "${H[@]}") || die "failed to read $1"
  printf '%s' "$out" | json 'json.dumps(d["value"])'
}
# The public value, as clients (and the facade's probe) read it.
public_value() {
  local out
  out=$(curl -sSf "$SERVER/api/v1/settings.public?_id=$KEY") || die "failed to read the public $KEY"
  printf '%s' "$out" | json 'json.dumps(d["settings"][0]["value"])'
}
# Waits (at most 10 s) until the public value is $1: the server applies a change
# after a short debounce.
wait_public() {
  local v
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    v=$(public_value)
    [ "$v" = "$1" ] && return 0
    sleep 1
  done
  die "the public $KEY is $v, not $1"
}

if [ "${1:-}" = "--off" ]; then
  if [ -f "$SAVED" ]; then
    want=$(python3 -c 'import sys,json; print(json.dumps(json.load(open(sys.argv[1]))[sys.argv[2]]))' "$SAVED" "$KEY") \
      || die "cannot read $SAVED"
  else
    want=false
  fi
  [ "$(get_setting "$KEY")" = "$want" ] || set_setting "$KEY" "$want"
  [ "$(get_setting "$KEY")" = "$want" ] || die "$KEY does not hold $want; the saved value stays in $SAVED"
  wait_public "$want"
  if [ -f "$SAVED" ]; then
    rm -f "$SAVED"
    rmdir "$STATE_DIR" 2>/dev/null || true
    echo "$KEY restored to its saved value $want"
  else
    echo "$KEY set to $want (nothing saved in $SAVED)"
  fi
  exit 0
fi

# Save what this script overwrites, once, before the first write.
if [ ! -f "$SAVED" ]; then
  mkdir -p "$STATE_DIR"
  v=$(get_setting "$KEY")
  printf '{"%s": %s}\n' "$KEY" "$v" >"$SAVED.tmp"
  python3 -c 'import sys,json; json.load(open(sys.argv[1]))' "$SAVED.tmp" || die "could not save $KEY"
  mv "$SAVED.tmp" "$SAVED"
fi

[ "$(get_setting "$KEY")" = true ] || set_setting "$KEY" true
[ "$(get_setting "$KEY")" = true ] || die "$KEY does not hold true"
wait_public true
echo "$KEY is on; switch it back with --off"
