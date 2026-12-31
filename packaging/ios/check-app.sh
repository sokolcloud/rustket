#!/usr/bin/env bash
# The static gates on the unsigned iPhone app (ios-release.yml, both jobs): Apple's tools say
# what the three binaries are, ios_app.py decides. Reads the app, runs nothing of it.
#
#   packaging/ios/check-app.sh <Rustket.app>
#
# env: VERSION, IOS_BUILD_RUN (the first part of the build number), GITHUB_RUN_ATTEMPT.
set -euo pipefail

die() {
    echo "::error::$*"
    exit 1
}

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ $# -eq 1 ] && [ -d "$1" ] || die "usage: check-app.sh <Rustket.app>"
app="${1%/}"

facts="$(mktemp -d)"
trap 'rm -rf "$facts"' EXIT
for name in Rustket.app RustketCore RustketKit; do
    case "$name" in
    Rustket.app) binary="$app/Rustket" ;;
    *) binary="$app/Frameworks/$name.framework/$name" ;;
    esac
    [ -f "$binary" ] && [ ! -L "$binary" ] || die "the app has no binary of $name"
    xcrun lipo -archs "$binary" >"$facts/$name.archs" || die "lipo cannot read $name"
    xcrun vtool -show-build "$binary" >"$facts/$name.build" || die "vtool cannot read $name"
    xcrun nm -u "$binary" >"$facts/$name.undefined" || die "nm cannot read $name"
done
sdk="$(xcrun --sdk iphoneos --show-sdk-version)" || die "this Xcode has no iOS SDK"

python3 -I "$here/ios_app.py" gates "$app" "$facts" --sdk "$sdk" --version "${VERSION:?}" \
    --run "${IOS_BUILD_RUN:?}" --attempt "${GITHUB_RUN_ATTEMPT:?}"
echo "the app passes the static gates: version $VERSION, iOS SDK $sdk"
