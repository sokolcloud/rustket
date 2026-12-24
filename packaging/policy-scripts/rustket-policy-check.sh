#!/bin/sh
# Inventory and compliance check for Rustket on macOS and Linux: finds the
# installed copy, reports its version and, when a policy key is given,
# whether that key is applied (Rustket's own `--dump-policy` report).
#
#   rustket-policy-check.sh [--jamf] [KEY]
#
# Tools that pass no arguments (a Jamf Pro extension attribute, most
# compliance agents): set DEFAULT_KEY and JAMF below in the copy you upload.
#
# Exit status: 0 when Rustket 0.4.0 or later is installed and KEY (if given)
# is applied; 1 otherwise (not installed, too old, key not applied, report
# unreadable). With --jamf the summary is printed as <result>...</result>
# for a Jamf Pro extension attribute and the exit status is always 0.
# RUSTKET_BIN overrides the executable (a copy installed elsewhere, e.g. /opt).
#
# Run as root (Jamf, a management agent) it reports the computer's policy;
# on macOS it may not see a profile installed for a user, not the device. It
# then starts only a copy that root alone can change: the file and every
# directory above it, no symbolic link among them (a directory on the PATH may
# be one: its real place is checked; /Applications itself may be writable for
# the administrators). Any other copy, for example one that a user dragged to
# /Applications, is reported without starting it, status 1.
# Reads the JSON report with osascript (JavaScript) on macOS, which every
# Mac has, and with python3 on Linux. Writes only a temporary file.
set -u

# Used when the script gets no arguments: a policy key such as RequireHttps,
# and 1 for the <result> output of a Jamf Pro extension attribute.
DEFAULT_KEY=""
JAMF=0

jamf="$JAMF"
key="$DEFAULT_KEY"
if [ "$#" -gt 0 ]; then
    jamf=0
    if [ "$1" = "--jamf" ]; then
        jamf=1
        shift
    fi
    key="${1:-}"
fi

finish() {
    # $1: exit status, $2: summary line (printf: no escapes are expanded).
    if [ "$jamf" = 1 ]; then
        printf '<result>%s</result>\n' "$2"
        exit 0
    fi
    printf '%s\n' "$2"
    exit "$1"
}

# The installed copy. On macOS only the executable inside the app bundle
# sees the managed preferences.
os="$(uname -s)"
bin="${RUSTKET_BIN:-}"
if [ -z "$bin" ]; then
    if [ "$os" = Darwin ]; then
        bin=/Applications/Rustket.app/Contents/MacOS/rustket
    else
        bin="$(command -v rustket 2>/dev/null || echo /usr/bin/rustket)"
        # The real directory: /bin and /usr/sbin are links on many systems.
        dir="$(CDPATH='' cd -P "$(dirname "$bin")" 2>/dev/null && pwd -P)" &&
            bin="${dir%/}/$(basename "$bin")"
    fi
fi
[ -x "$bin" ] || finish 1 "Rustket not installed ($bin not found)"

# Succeeds when root alone can change $1, which is no link.
root_only() {
    [ ! -L "$1" ] &&
        [ -n "$(find "$1" -prune -user 0 ! -perm -020 ! -perm -002 2>/dev/null)" ]
}
# /Applications belongs to root and macOS's administrators (group 80).
applications() {
    [ "$os" = Darwin ] && [ "$1" = /Applications ] && [ ! -L "$1" ] &&
        [ -n "$(find "$1" -prune -user 0 -group 80 ! -perm -002 2>/dev/null)" ]
}
# As root, $run is the program inside its own directory, entered before the
# check: a directory further up that changes later leads nowhere else.
run="$bin"
if [ "$(id -u)" -eq 0 ]; then
    refused="Rustket at $bin: not started as root, because others than root can change it or a directory above it, or one of them is a link; run the check as the user who owns the copy"
    case "$bin" in
        /*) ;;
        *) finish 1 "Rustket not started as root: $bin is not an absolute path" ;;
    esac
    p="$bin"
    while :; do
        root_only "$p" || applications "$p" || finish 1 "$refused"
        [ "$p" = / ] && break
        p="$(dirname "$p")"
    done
    run="./$(basename "$bin")"
    cd "$(dirname "$bin")" 2>/dev/null && root_only . && root_only "$run" && [ -f "$run" ] ||
        finish 1 "$refused"
fi

# `rustket --version` prints "rustket X.Y.Z".
version="$("$run" --version 2>/dev/null | awk 'NR == 1 { print $2 }')"
case "$version" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) finish 1 "Rustket at $bin: cannot read the version" ;;
esac
major="${version%%.*}"
minor="${version#*.}"
minor="${minor%%.*}"
case "$major$minor" in
    *[!0-9]*) finish 1 "Rustket at $bin: cannot read the version" ;;
esac
# Policy exists from 0.4.0. Older copies ignore --dump-policy and open their
# window, so they are never asked for the report.
if [ "$major" -eq 0 ] && [ "$minor" -lt 4 ]; then
    finish 1 "Rustket $version at $bin: older than 0.4.0, reads no policy"
fi
[ -n "$key" ] || finish 0 "Rustket $version at $bin"

# macOS never runs python3: without the developer tools /usr/bin/python3 is
# a stub that asks the signed-in user to install them.
if [ "$os" != Darwin ] && ! command -v python3 >/dev/null 2>&1; then
    finish 1 "Rustket $version at $bin: python3 is needed to read the policy report"
fi
report="$(mktemp)" || finish 1 "Rustket $version: cannot create a temporary file"
trap 'rm -f "$report"' EXIT
# Standard output, redirected by the shell: Rustket writes no path itself.
if ! "$run" --dump-policy >"$report" 2>/dev/null; then
    finish 1 "Rustket $version at $bin: --dump-policy failed"
fi

# Both readers print "<status>|<summary>"; status 0 when a row of KEY is
# applied.
if [ "$os" = Darwin ]; then
    result="$(osascript -l JavaScript -e '
function run(argv) {
    ObjC.import("Foundation");
    var path = argv[0], key = argv[1], dump;
    var text = ObjC.unwrap($.NSString.stringWithContentsOfFileEncodingError(
        path, $.NSUTF8StringEncoding, null));
    if (typeof text !== "string") return "1|cannot read the policy report";
    try { dump = JSON.parse(text); } catch (e) {
        return "1|cannot read the policy report: " + e;
    }
    var rows = (dump.rows || []).filter(function (r) { return r.key === key; });
    var applied = rows.filter(function (r) { return r.status === "applied"; });
    var blocked = dump.blocked ? " (blocked)" : "";
    if (applied.length) {
        var a = applied[0];
        return "0|" + key + " applied: " + a.value + " from " + a.source + blocked;
    }
    if (rows.length) {
        var r = rows[0];
        return "1|" + key + " " + r.status + ": " + r.value + " from " + r.source + blocked;
    }
    return "1|" + key + " not set" + blocked;
}' "$report" "$key" 2>/dev/null)"
else
    result="$(python3 -I - "$report" "$key" <<'EOF'
import json, sys

path, key = sys.argv[1], sys.argv[2]
try:
    with open(path, encoding="utf-8") as f:
        dump = json.load(f)
except (OSError, ValueError) as e:
    print("1|cannot read the policy report: %s" % e)
    sys.exit()
rows = [r for r in dump.get("rows", []) if r.get("key") == key]
applied = [r for r in rows if r.get("status") == "applied"]
blocked = " (blocked)" if dump.get("blocked") else ""
if applied:
    r = applied[0]
    print("0|%s applied: %s from %s%s" % (key, r.get("value"), r.get("source"), blocked))
elif rows:
    r = rows[0]
    print("1|%s %s: %s from %s%s" % (key, r.get("status"), r.get("value"), r.get("source"), blocked))
else:
    print("1|%s not set%s" % (key, blocked))
EOF
)"
fi
case "$result" in
    0\|*) finish 0 "Rustket $version: ${result#0|}" ;;
    1\|*) finish 1 "Rustket $version: ${result#1|}" ;;
    *) finish 1 "Rustket $version: cannot read the policy report" ;;
esac
