#!/usr/bin/env bash
# Signs the unsigned iPhone app for App Store Connect and packs it (ios-release.yml,
# docs/mobile.md: Releasing for iOS). Runs none of the app's code.
#
#   packaging/ios/sign.sh <Rustket.app> <out.ipa>
#   packaging/ios/sign.sh --rehearse <Rustket.app>
#
# The app is copied first and stays as it is. env:
#   IOS_SIGN_IDENTITY          SHA-1 of the Apple Distribution identity in the keychain
#   IOS_PROVISIONING_PROFILE   path of the App Store Connect profile for iOS
#   APPLE_TEAM_ID
#
# --rehearse goes the same way with a profile it makes itself, signed with a throwaway key, and
# leaves no .ipa. It signs ad hoc, or, with IOS_SIGN_IDENTITY and SIGNING_KEYCHAIN, with that
# identity: so everything but Apple's own profile is tried before there is one.
#
# Written for the bash 3.2 that macOS ships.
set -euo pipefail
umask 022

die() {
    echo "::error::$*"
    exit 1
}

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
rehearse=
if [ "${1:-}" = --rehearse ]; then
    rehearse=1
    shift
fi
[ $# -eq "$((rehearse ? 1 : 2))" ] || die "usage: sign.sh <Rustket.app> <out.ipa> | sign.sh --rehearse <Rustket.app>"
[ -d "$1" ] || die "no app at $1"
for tool in codesign openssl python3 xattr zip; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool not found"
done
decide() { python3 -I "$here/ios_app.py" "$@"; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
identity="${IOS_SIGN_IDENTITY:-}"
certificate="$identity"
profile="${IOS_PROVISIONING_PROFILE:-}"
team="${APPLE_TEAM_ID:-}"
ipa="${2:-$work/rehearsal.ipa}"

if [ -n "$rehearse" ]; then
    team="${team:-REHEARSAL0}"
    openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=rehearsal -days 2 \
        -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null || die "openssl made no throwaway key"
    if [ -n "$identity" ]; then
        security find-certificate -a -p "${SIGNING_KEYCHAIN:?}" >"$work/certificates.pem" ||
            die "cannot read the certificates of the signing keychain"
    else
        identity=-
        cp "$work/cert.pem" "$work/certificates.pem"
    fi
    certificate="$(decide rehearsal-profile "$work/certificates.pem" "$work/made.plist" --team "$team" \
        ${certificate:+--sha1 "$certificate"})" || die "no profile for the rehearsal: $certificate"
    profile="$work/made.mobileprovision"
    openssl smime -sign -nodetach -binary -outform DER -signer "$work/cert.pem" -inkey "$work/key.pem" \
        -in "$work/made.plist" -out "$profile" || die "openssl cannot sign the rehearsal's profile"
fi
[[ "$certificate" =~ ^[0-9A-Fa-f]{40}$ ]] || die "IOS_SIGN_IDENTITY must be the SHA-1 of the signing certificate"
[[ "$team" =~ ^[A-Z0-9]{10}$ ]] || die "APPLE_TEAM_ID must be the ten letters and digits of the team"
[ -f "$profile" ] || die "IOS_PROVISIONING_PROFILE must be the path of the provisioning profile"

# Who signed the profile is not asked: App Store Connect does, and a profile that was changed
# is refused there.
openssl smime -verify -noverify -inform DER -in "$profile" -out "$work/profile.plist" 2>/dev/null ||
    die "the provisioning profile cannot be read: IOS_PROVISIONING_PROFILE must be the base64 of the downloaded .mobileprovision file"
decide entitlements "$work/profile.plist" "$work/app.entitlements" --team "$team" --certificate "$certificate"

mkdir "$work/stage" "$work/stage/Payload"
app="$work/stage/Payload/Rustket.app"
cp -Rp "$1" "$app"
xattr -cr "$app"
cp "$profile" "$app/embedded.mobileprovision"
chmod 644 "$app/embedded.mobileprovision"

# From the inside out, each bundle by itself. A framework gets no entitlements.
for item in PlugIns Extensions Watch; do
    [ ! -e "$app/$item" ] || die "$item is in the app: an extension needs a profile and entitlements of its own"
done
frameworks=0
for item in "$app"/Frameworks/*; do
    case "$item" in
    *.framework) codesign --force --sign "$identity" "$item" || die "codesign failed for ${item##*/}" ;;
    *) die "${item##*/} in Frameworks is no framework: sign.sh does not know how to sign it" ;;
    esac
    frameworks=$((frameworks + 1))
done
codesign --force --sign "$identity" --entitlements "$work/app.entitlements" "$app" || die "codesign failed for the app"

for item in "$app"/Frameworks/*.framework "$app"; do
    codesign --verify --strict --verbose=2 "$item" || die "the signature of ${item##*/} is not valid"
    codesign -d --entitlements - --xml "$item" >"$work/signed.entitlements" 2>/dev/null ||
        die "cannot read the entitlements of ${item##*/}"
    if [ "$item" = "$app" ]; then
        decide signed "$work/signed.entitlements" --want "$work/app.entitlements"
    else
        decide signed "$work/signed.entitlements"
    fi
    if [ "$identity" != - ]; then
        codesign -d --verbose=2 "$item" 2>"$work/signature"
        grep -qx "TeamIdentifier=$team" "$work/signature" || die "${item##*/} is not signed by the team of APPLE_TEAM_ID"
    fi
done

# -y keeps links as links; a zip that exists would be added to.
rm -f "$work/app.ipa"
(cd "$work/stage" && zip -qryX "$work/app.ipa" Payload)
decide ipa "$work/app.ipa" "$work/stage/Payload"
mkdir -p "$(dirname "$ipa")"
mv -f "$work/app.ipa" "$ipa"
if [ -n "$rehearse" ]; then
    echo "rehearsal: signed and packed with a made profile, $frameworks frameworks; nothing is kept"
else
    echo "signed: $ipa ($frameworks frameworks)"
fi
