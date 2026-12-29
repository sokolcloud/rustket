#!/usr/bin/env bash
# A step of the app's build (project.yml). In a build for a phone the word in the Info.plist, by which the app tells the
# push gateway where Apple knows it, and the entitlement say the same, or neither is there. A difference would show on the
# phone only as notifications that never come.
set -euo pipefail

[ "${PLATFORM_NAME:?}" = iphoneos ] || exit 0

value() { plutil -extract "$1" raw -o - "$2" 2>/dev/null || true; }

word="$(value RustketPushEnvironment "${TARGET_BUILD_DIR:?}/${INFOPLIST_PATH:?}")"
right=
if [ -n "${CODE_SIGN_ENTITLEMENTS:-}" ]; then
    case "$CODE_SIGN_ENTITLEMENTS" in
        /*) file="$CODE_SIGN_ENTITLEMENTS" ;;
        *) file="${SRCROOT:?}/$CODE_SIGN_ENTITLEMENTS" ;;
    esac
    [ -f "$file" ] || { echo "error: no entitlements at $CODE_SIGN_ENTITLEMENTS"; exit 1; }
    if plutil -extract aps-environment raw -o /dev/null "$file" 2>/dev/null; then
        right="$(value aps-environment "$file")"
        # Xcode puts the build setting in when it signs, after this step.
        # shellcheck disable=SC2016
        [ "$right" != '$(APS_ENVIRONMENT)' ] || right="${APS_ENVIRONMENT:-}"
        right="${right:-empty}"
    fi
fi

case "$right:$word" in
    : | development:development | production:production) ;;
    *)
        echo "error: the entitlement aps-environment is \"$right\" and RustketPushEnvironment in the Info.plist \"$word\"" \
            "(APS_ENVIRONMENT in project.yml): this app would get no notifications"
        exit 1
        ;;
esac
