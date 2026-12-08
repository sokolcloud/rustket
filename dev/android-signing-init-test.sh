#!/usr/bin/env bash
# Test of dev/android-signing-init.sh: runs it in a temporary directory with a made-up
# password fed on stdin (keytool reads it from there when there is no terminal) and checks the
# keystore it makes, the files' modes, what it prints and what it refuses. Linux (GNU stat) with
# openssl; also runs shellcheck on both scripts when it is installed.
set -euo pipefail

here="$(cd -- "$(dirname -- "$0")" && pwd -P)"
script="$here/android-signing-init.sh"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/rustket-signing-test.XXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

mode() { stat -c %a -- "$1"; }

# Made up for this test only.
pass="throwaway-test-pass-$$"
feed() { printf '%s\n%s\n%s\n' "$pass" "$pass" "$pass"; }

key="$tmp/key"
out="$tmp/out.txt"
# keytool buffers stdin: the export's password is written only once the first keytool has
# written the keystore (it read its two lines before generating the key).
{
    printf '%s\n%s\n' "$pass" "$pass"
    for _ in $(seq 600); do [ -s "$key/rustket-release.p12" ] && break; sleep 0.1; done
    sleep 1
    printf '%s\n' "$pass"
} | RUSTKET_SIGNING_INIT_STDIN="test" bash "$script" --dname "CN=Rustket test" "$key" >"$out" 2>&1 || { cat "$out"; fail "init failed"; }

ks="$key/rustket-release.p12"
cert="$key/rustket-release-cert.pem"
[ -f "$ks" ] || fail "no keystore"
[ -f "$cert" ] || fail "no certificate"
[ "$(mode "$key")" = 700 ] || fail "directory mode $(mode "$key")"
[ "$(mode "$ks")" = 600 ] || fail "keystore mode $(mode "$ks")"
[ "$(mode "$cert")" = 600 ] || fail "certificate mode $(mode "$cert")"
[ "$(find "$key" -mindepth 1 | wc -l)" -eq 2 ] || fail "unexpected files: $(find "$key" -mindepth 1)"

export TEST_STOREPASS="$pass"
list="$(keytool -list -v -keystore "$ks" -storetype PKCS12 -storepass:env TEST_STOREPASS)"
grep -q '^Keystore type: PKCS12' <<<"$list" || fail "not PKCS12"
grep -q '^Your keystore contains 1 entry' <<<"$list" || fail "not exactly one entry"
grep -q '^Alias name: rustket$' <<<"$list" || fail "alias is not rustket"
grep -q '^Entry type: PrivateKeyEntry' <<<"$list" || fail "not a private key entry"
grep -q '4096-bit RSA key' <<<"$list" || fail "not RSA 4096"
grep -q '^Signature algorithm name: SHA256withRSA' <<<"$list" || fail "not SHA256withRSA"
grep -q '^Owner: CN=Rustket test$' <<<"$list" || fail "subject"

# Valid for 30 years (of 365.25 days) from now at least.
openssl x509 -in "$cert" -noout -checkend $((30 * 31557600)) >/dev/null \
    || fail "valid for less than 30 years: $(openssl x509 -in "$cert" -noout -enddate)"

fp="$(sed -n 's/^[[:space:]]*SHA256: //p' <<<"$list" | head -1)"
[[ "$fp" =~ ^([0-9A-F]{2}:){31}[0-9A-F]{2}$ ]] || fail "fingerprint $fp"
grep -qF "$fp" "$out" || fail "the fingerprint is not printed"
grep -qF "$pass" "$out" && fail "the password reached the output"
grep -qF -- "--keystore=\"$ks\" --alias=rustket" "$out" || fail "no PEPK command"
grep -q -- '--rsa-aes-encryption --encryption-key-path=' "$out" || fail "PEPK encryption options"
grep -q 'ANDROID_KEYSTORE_B64' "$out" || fail "secret names"
grep -q 'ANDROID_SIGNING_CERT_SHA256' "$out" || fail "variable name"
sum="$(sha256sum <"$ks")"

# No overwrite, no non-empty or nested directory, nothing inside a git repository.
feed | RUSTKET_SIGNING_INIT_STDIN="test" bash "$script" "$key" >/dev/null 2>&1 && fail "a second run overwrote the key"
[ "$(sha256sum <"$ks")" = "$sum" ] || fail "the keystore changed"
mkdir "$tmp/full" && touch "$tmp/full/x"
feed | RUSTKET_SIGNING_INIT_STDIN="test" bash "$script" "$tmp/full" >/dev/null 2>&1 && fail "accepted a non-empty directory"
mkdir -p "$tmp/repo/.git" "$tmp/repo/sub"
feed | RUSTKET_SIGNING_INIT_STDIN="test" bash "$script" "$tmp/repo/sub/key" >/dev/null 2>&1 && fail "accepted a directory inside a git repository"
[ -e "$tmp/repo/sub/key" ] && fail "created a directory inside a git repository"
# A missing parent is created, private (the fed input cannot complete this run: see above).
feed | RUSTKET_SIGNING_INIT_STDIN="test" bash "$script" "$tmp/missing/key" >/dev/null 2>&1 || true
[ "$(mode "$tmp/missing")" = 700 ] || fail "a missing parent is not created with mode 700"
# Without a terminal the script stops before keytool and leaves nothing.
bash "$script" "$tmp/notty" </dev/null >"$out" 2>&1 && fail "ran without a terminal"
grep -q 'not a terminal' "$out" || fail "no message about the terminal"
[ -z "$(find "$tmp/notty" -mindepth 1 2>/dev/null)" ] || fail "left files without a terminal"
bash "$script" >/dev/null 2>&1 && fail "accepted no argument"
bash "$script" --password x "$tmp/k2" >/dev/null 2>&1 && fail "accepted an unknown option"

# --secret: the base64 file, mode 600, not on the terminal.
bash "$script" --secret "$key" >"$out" 2>&1 || { cat "$out"; fail "--secret failed"; }
b64="$key/keystore.b64"
[ "$(mode "$b64")" = 600 ] || fail "keystore.b64 mode $(mode "$b64")"
[ "$(wc -l <"$b64")" -eq 0 ] || fail "keystore.b64 is not one line"
base64 -d <"$b64" | cmp -s - "$ks" || fail "keystore.b64 does not decode to the keystore"
grep -qF "$(head -c 40 "$b64")" "$out" && fail "--secret printed the base64"
bash "$script" --secret "$tmp/full" >/dev/null 2>&1 && fail "--secret without a keystore"

if command -v shellcheck >/dev/null 2>&1; then
    shellcheck "$script" "$0"
else
    echo "shellcheck not installed: skipped"
fi
echo "android-signing-init: all checks passed"
