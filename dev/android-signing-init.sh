#!/usr/bin/env bash
# Creates the Android release key of Rustket (docs/mobile.md, Releasing for Android): one
# PKCS12 keystore with one RSA 4096 key, alias `rustket`, valid for about 33 years. The same
# key signs the GitHub APK and the Play bundle and is handed to Play App Signing as the app
# signing key.
#
#   dev/android-signing-init.sh [--dname "CN=..., O=..., C=.."] <new key directory>
#   dev/android-signing-init.sh --secret <key directory>
#
# The first form creates the directory (mode 700; it must not exist or be empty, and must not
# lie inside a git repository), the keystore and its certificate (mode 600). keytool asks for
# the password on the terminal (twice to create the keystore, once more to export the
# certificate); this script never sees, prints or stores it. At the end it prints what is
# public: the certificate's SHA-256 fingerprint and the next steps.
#
# The second form writes the keystore as one line of base64 to <dir>/keystore.b64 (mode 600),
# the value of the GitHub secret ANDROID_KEYSTORE_B64, without printing it.
#
# Needs only the JDK's keytool (Linux and macOS).
set -euo pipefail
umask 077

ALIAS=rustket
KEYSTORE_NAME=rustket-release.p12
CERT_NAME=rustket-release-cert.pem
SECRET_NAME=keystore.b64
KEY_SIZE=4096
# About 32.8 years; Play requires a key valid beyond 2033 and recommends 25 years or more.
VALIDITY_DAYS=12000
DEFAULT_DNAME="CN=Rustket"

usage() {
    sed -n '2,19s/^# \{0,1\}//p' "$0"
}

die() {
    echo "android-signing-init: $*" >&2
    exit 1
}

# The absolute path of $1. A missing parent is created (private) when a new key
# is being made; otherwise it must exist.
absolute() {
    local parent base
    parent="$(dirname -- "$1")"
    base="$(basename -- "$1")"
    if [ ! -d "$parent" ]; then
        [ "$cmd" = init ] || die "$parent does not exist"
        (umask 077 && mkdir -p -- "$parent") || die "cannot create $parent"
    fi
    parent="$(cd -- "$parent" && pwd -P)"
    if [ "$parent" = / ]; then
        printf '/%s\n' "$base"
    else
        printf '%s/%s\n' "$parent" "$base"
    fi
}

# Whether $1 (an absolute path) or a directory above it holds .git.
inside_git() {
    local d="$1"
    while :; do
        [ -e "$d/.git" ] && return 0
        [ "$d" = / ] && return 1
        d="$(dirname -- "$d")"
    done
}

fingerprint() {
    keytool -printcert -file "$1" | sed -n 's/^[[:space:]]*SHA256:[[:space:]]*//p' | head -1
}

cmd=init
dname="$DEFAULT_DNAME"
while [ $# -gt 0 ]; do
    case "$1" in
        --secret) cmd=secret; shift ;;
        --dname)
            [ $# -ge 2 ] || die "--dname needs a value"
            dname="$2"
            shift 2
            ;;
        -h | --help) usage; exit 0 ;;
        --) shift; break ;;
        -*) die "unknown option $1 (see --help)" ;;
        *) break ;;
    esac
done
[ $# -eq 1 ] || { usage >&2; exit 2; }
[ -n "$1" ] || die "the key directory is empty"
command -v keytool >/dev/null 2>&1 || die "keytool not found: install a JDK (17 or newer)"

dir="$(absolute "$1")"
keystore="$dir/$KEYSTORE_NAME"
cert="$dir/$CERT_NAME"

if [ "$cmd" = secret ]; then
    [ -f "$keystore" ] || die "no $KEYSTORE_NAME in $dir"
    out="$dir/$SECRET_NAME"
    rm -f -- "$out"
    base64 <"$keystore" | tr -d '\n' >"$out"
    chmod 600 "$out"
    cat <<EOF
Wrote $out (mode 600): the keystore as one line of base64, the value of the secret
ANDROID_KEYSTORE_B64. Add it, then delete the file:

  gh secret set ANDROID_KEYSTORE_B64 -R sokolcloud/rustket --env android-signing < "$out"
  rm "$out"
EOF
    exit 0
fi

inside_git "$dir" && die "$dir is inside a git repository; keep the key outside any repository"
if [ -e "$dir" ] || [ -L "$dir" ]; then
    if [ ! -d "$dir" ] || [ -L "$dir" ]; then
        die "$dir exists and is not a directory"
    fi
    [ -e "$keystore" ] && die "$keystore exists; refusing to overwrite a key"
    [ -z "$(find "$dir" -mindepth 1 -maxdepth 1)" ] || die "$dir is not empty; name a new directory"
    chmod 700 "$dir"
else
    (umask 077 && mkdir -p -- "$dir")
    chmod 700 "$dir"
fi

# keytool reads the password from the keyboard. Without a terminal it reads nothing, says
# "password is too short" three times and leaves no key (and still exits with success).
if [ ! -t 0 ] && [ "${RUSTKET_SIGNING_INIT_STDIN:-}" != test ]; then
    die "standard input is not a terminal: run this script in a terminal window of your own, where keytool can ask for the password"
fi

cat <<EOF
Creating $keystore
(PKCS12, RSA $KEY_SIZE, alias $ALIAS, $VALIDITY_DAYS days, subject "$dname").
keytool asks for the keystore password now, twice: at least 6 characters; keep it in a
password manager. The same password protects the key.
EOF
keytool -genkeypair -keystore "$keystore" -storetype PKCS12 -alias "$ALIAS" \
    -keyalg RSA -keysize "$KEY_SIZE" -sigalg SHA256withRSA -validity "$VALIDITY_DAYS" \
    -dname "$dname"
[ -s "$keystore" ] || die "keytool made no keystore (was the password entered twice, at least 6 characters?); nothing was created, run the script again"
chmod 600 "$keystore"

echo
echo "keytool asks for the password once more, to export the certificate (public) to $cert."
keytool -exportcert -rfc -keystore "$keystore" -storetype PKCS12 -alias "$ALIAS" -file "$cert" || true
[ -s "$cert" ] || die "the certificate was not exported (a mistyped password?). The new key is unused: remove $dir and run the script again"
chmod 600 "$cert"

sha256="$(fingerprint "$cert")"
[ -n "$sha256" ] || die "could not read the certificate's SHA-256 fingerprint from $cert"
keytool -printcert -file "$cert" | grep -q "$KEY_SIZE-bit RSA key" \
    || die "the certificate in $cert does not carry a $KEY_SIZE-bit RSA key"

cat <<EOF

Done. Everything below is public; the keystore and its password are not.

Certificate SHA-256 fingerprint:
  $sha256

Next steps (docs/mobile.md, Releasing for Android):

1. Repository variable (Settings -> Secrets and variables -> Actions -> Variables):
     gh variable set ANDROID_SIGNING_CERT_SHA256 -R sokolcloud/rustket --body "$sha256"

2. Secrets of the environment android-signing:
     ANDROID_KEYSTORE_B64       the keystore as base64; written to a file of mode 600 by
                                  $0 --secret "$dir"
     ANDROID_KEYSTORE_PASSWORD  the password you just typed:
                                  gh secret set ANDROID_KEYSTORE_PASSWORD -R sokolcloud/rustket --env android-signing

3. Play App Signing, at the first release (Play Console -> Test and release -> Testing ->
   Internal testing -> Create new release -> Change app signing key / "Use a different key"
   -> "Export and upload a key from Java keystore"). CHOOSE AND UPLOAD THIS KEY FIRST; add
   the bundle only when the page shows that releases are signed with your key: the first
   bundle fixes Play App Signing with the choice of that moment (for a new app a
   Google-generated key), and Play cannot switch to this key for everybody afterwards.
   Download pepk.jar and the encryption
   public key (encryption_public_key.pem) from that screen, then run (pepk asks for the
   keystore password and the key password: both are the password above):

     java -jar pepk.jar --keystore="$keystore" --alias=$ALIAS \\
       --output="$dir/rustket-play-key.zip" --include-cert \\
       --rsa-aes-encryption --encryption-key-path=<path of encryption_public_key.pem>

   and upload $dir/rustket-play-key.zip there. Before "Roll out", check Play Console -> Test
   and release -> App integrity -> App signing: it shows this fingerprint as the app signing
   key certificate.

4. Keep an encrypted copy of $dir away from this machine, for example:
     tar -C "$(dirname -- "$dir")" -cf - "$(basename -- "$dir")" | gpg --symmetric --cipher-algo AES256 -o "$dir.tar.gpg"
   A lost key cannot be replaced for GitHub installs: an APK signed with another key cannot
   update them.
EOF
