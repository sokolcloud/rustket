#!/usr/bin/env bash
# Idempotently switches on SAML login on the local dev Rocket.Chat (service provider
# "rustket-saml") against the Keycloak realm "rustket" (identity provider), for the
# opt-in live test `live_saml_browser_login` of crates/rustket-ffi. Adds one SAML
# client to the realm. Before its first write it saves the values of the settings it
# writes (in $RUSTKET_DEV_STATE, default ~/.local/state/rustket-dev, one file per
# server; a later run keeps the first file). `--off` switches SAML off (always, even
# when it was on before), writes the other saved values back, checks each by reading
# it, then removes the Keycloak client.
#
# SAML is off by default on the shared dev server: run `--off` when done. Every SAML
# login adds an entry to kcuser's resume tokens, and the server keeps only the newest
# 50: SAML runs sign out older kcuser sessions.
set -euo pipefail

SERVER="${RUSTKET_TEST_SERVER:-http://localhost:3000}"
SERVER="${SERVER%/}"
KEYCLOAK="${RUSTKET_TEST_KEYCLOAK:-http://localhost:8081}"
KEYCLOAK="${KEYCLOAK%/}"
REALM=rustket
PROVIDER=rustket-saml
ISSUER="$SERVER/_saml/metadata/$PROVIDER"
ACS="$SERVER/_saml/validate/$PROVIDER"
P=SAML_Custom_Default
WRITTEN=("${P}_provider" "${P}_entry_point" "${P}_issuer" "${P}_cert" "${P}_button_label_text" "$P")
STATE_DIR="${RUSTKET_DEV_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/rustket-dev}"
SAVED="$STATE_DIR/setup-saml.$(printf '%s' "$SERVER" | sed 's#^[a-z]*://##; s#[^A-Za-z0-9.-]#_#g').json"

die() { echo "setup-saml: $*" >&2; exit 1; }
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
# The login services the server lists; "?" when it cannot be asked (not an error:
# the work is done by then).
services() {
  local out
  out=$(curl -sSf "$SERVER/api/v1/settings.oauth" 2>/dev/null) || { echo '?'; return 0; }
  printf '%s' "$out" | json '[s.get("service") for s in d["services"]]' 2>/dev/null || echo '?'
}

keycloak_login() {
  local out kt
  out=$(curl -sSf -X POST "$KEYCLOAK/realms/master/protocol/openid-connect/token" \
    -d grant_type=password -d client_id=admin-cli -d username=admin -d password=admin) \
    || die "Keycloak admin login at $KEYCLOAK failed"
  kt=$(printf '%s' "$out" | json 'd["access_token"]')
  KH=(-H "Authorization: Bearer $kt" -H 'content-type: application/json')
}
CLIENT_Q=$(python3 -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$ISSUER")
delete_client() {
  local out id
  out=$(curl -sSf "$KEYCLOAK/admin/realms/$REALM/clients?clientId=$CLIENT_Q" "${KH[@]}") \
    || die "failed to look up the Keycloak client"
  id=$(printf '%s' "$out" | json '(d[0]["id"] if d else "")')
  if [ -n "$id" ]; then
    curl -sSf -X DELETE "$KEYCLOAK/admin/realms/$REALM/clients/$id" "${KH[@]}" \
      || die "failed to delete the Keycloak client"
  fi
}

if [ "${1:-}" = "--off" ]; then
  # The server side first: it does not need Keycloak.
  set_setting "$P" false
  if [ -f "$SAVED" ]; then
    bad=0
    for k in "${WRITTEN[@]}"; do
      [ "$k" = "$P" ] && continue
      v=$(python3 -c 'import sys,json; print(json.dumps(json.load(open(sys.argv[1]))[sys.argv[2]]))' "$SAVED" "$k")
      [ "$(get_setting "$k")" = "$v" ] || set_setting "$k" "$v"
      [ "$(get_setting "$k")" = "$v" ] || { echo "setup-saml: $k does not hold its saved value" >&2; bad=1; }
    done
    [ "$bad" = 0 ] || die "settings not restored; the saved values stay in $SAVED"
    rm -f "$SAVED"
    rmdir "$STATE_DIR" 2>/dev/null || true
    echo "SAML switched off, saved settings restored"
  else
    echo "SAML switched off (nothing saved in $SAVED to restore)"
  fi
  [ "$(get_setting "$P")" = false ] || die "$P is not false"
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    s=$(services)
    case "$s" in *saml*) sleep 1 ;; *) break ;; esac
  done
  # In a subshell: its failure must say that only the Keycloak part is left.
  (keycloak_login && delete_client) \
    || die "SAML is off and the settings are restored, but the Keycloak client $ISSUER remains: run --off again when Keycloak answers"
  echo "Keycloak client removed"
  echo "$s"
  exit 0
fi

keycloak_login

# Save what this script overwrites, once, before the first write.
if [ ! -f "$SAVED" ]; then
  mkdir -p "$STATE_DIR"
  {
    echo '{'
    sep=
    for k in "${WRITTEN[@]}"; do
      v=$(get_setting "$k")
      printf '%s"%s": %s\n' "$sep" "$k" "$v"
      sep=,
    done
    echo '}'
  } >"$SAVED.tmp"
  python3 -c 'import sys,json; json.load(open(sys.argv[1]))' "$SAVED.tmp" || die "could not save the settings"
  mv "$SAVED.tmp" "$SAVED"
fi

# The Keycloak client: its id is the issuer, the server's validate URL its consumer.
# Rocket.Chat sends unsigned requests and by default checks the signatures of both
# the response and the assertion; it reads attributes by `Name`.
mapper() {
  printf '{"name":"%s","protocol":"saml","protocolMapper":"saml-user-property-mapper","config":{"user.attribute":"%s","attribute.name":"%s","attribute.nameformat":"Basic"}}' "$1" "$2" "$1"
}
CLIENT=$(cat <<EOF
{"clientId":"$ISSUER","name":"Rocket.Chat SAML (dev)","protocol":"saml","enabled":true,
 "redirectUris":["$SERVER/_saml/validate/*"],"frontchannelLogout":false,
 "attributes":{"saml_assertion_consumer_url_post":"$ACS","saml.client.signature":"false",
  "saml.server.signature":"true","saml.assertion.signature":"true",
  "saml.signature.algorithm":"RSA_SHA256","saml_name_id_format":"email",
  "saml.force.name.id.format":"true","saml.authnstatement":"true"},
 "protocolMappers":[$(mapper username username),$(mapper email email),$(mapper cn firstName)]}
EOF
)
delete_client
curl -sSf -X POST "$KEYCLOAK/admin/realms/$REALM/clients" "${KH[@]}" -d "$CLIENT" \
  || die "failed to create the Keycloak client"

# The realm's signing certificate (public), from its SAML descriptor.
DESCRIPTOR=$(curl -sSf "$KEYCLOAK/realms/$REALM/protocol/saml/descriptor") \
  || die "failed to read the realm's SAML descriptor"
CERT=$(printf '%s' "$DESCRIPTOR" \
  | python3 -c 'import sys,re; print(re.search(r"<ds:X509Certificate>([^<]+)<", sys.stdin.read()).group(1))')

set_setting "${P}_provider" "\"$PROVIDER\""
set_setting "${P}_entry_point" "\"$KEYCLOAK/realms/$REALM/protocol/saml\""
set_setting "${P}_issuer" "\"$ISSUER\""
set_setting "${P}_cert" "\"$CERT\""
set_setting "${P}_button_label_text" '"Keycloak SAML"'
set_setting "$P" true

echo "SAML '$PROVIDER' configured (kcuser / kcpass); switch it off with --off"
for _ in 1 2 3 4 5 6 7 8 9 10; do
  s=$(services)
  case "$s" in *saml*) break ;; esac
  sleep 1
done
echo "$s"
