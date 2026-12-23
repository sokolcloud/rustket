#!/usr/bin/env bash
# Waits for the run of .github/workflows/ios.yml on a commit and fetches what it left: the
# pictures of the walks with their contact sheets, the logs of the jobs and the time of each step.
# A job that got no runner is started again, at most three times; a job that failed never.
#
# usage: dev/ios-ci.sh <commit> [run id]
#   The run id is needed only when the commit has several runs and another one than the newest
#   push is wanted.
#
# exit: 0 the run is green and everything is here, 1 the run failed or was cancelled, 2 wrong use,
#   3 no runner after three new starts, 4 no run or no end within the time, 5 the run is green but
#   something could not be fetched.
#
# env: IOS_CI_OUT (the folder to fill, must be empty or new; default: a new one below TMPDIR),
# IOS_CI_POLL (seconds between two questions, default 20), IOS_CI_FIND (seconds to wait for the run
# to appear, default 300), IOS_CI_WAIT (seconds to wait for one attempt's end, default 14400).
#
# Needs gh (signed in; a GITHUB_TOKEN in the environment wins over its own login), jq, and python3
# with Pillow for the sheets.
set -euo pipefail

say() { echo "ios-ci.sh: $*" >&2; }
die() {
    local code="$1"
    shift
    say "$*"
    exit "$code"
}

[ $# -ge 1 ] && [ $# -le 2 ] && [ -n "$1" ] || die 2 "usage: dev/ios-ci.sh <commit> [run id]"
wanted_run="${2:-}"
case "$wanted_run" in *[!0-9]*) die 2 "not a run id: $wanted_run" ;; esac
for tool in gh jq python3; do
    command -v "$tool" >/dev/null 2>&1 || die 2 "$tool not found on PATH"
done

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# A commit of this checkout by any name, or another one by its full hash. Named before the cd: a
# relative name such as HEAD means the caller's checkout.
if ! commit="$(git rev-parse --verify --quiet "$1^{commit}")"; then
    commit="$1"
    [[ "$commit" =~ ^[0-9a-f]{40}$ ]] || die 2 "not a commit of this checkout and not a full hash: $1"
fi
# Also before the cd, and before a wait of an hour.
out="${IOS_CI_OUT:-}"
if [ -n "$out" ]; then
    mkdir -p -- "$out" || die 2 "cannot create $out"
    out="$(CDPATH='' cd -- "$out" && pwd)" || die 2 "cannot enter $IOS_CI_OUT"
    [ -z "$(ls -A "$out")" ] || die 2 "$out is not empty"
fi
# gh takes the repository from the checkout.
cd "$root"

poll="${IOS_CI_POLL:-20}"
find_for="${IOS_CI_FIND:-300}"
wait_for="${IOS_CI_WAIT:-14400}"
api="repos/{owner}/{repo}/actions"
marker="not acquired by Runner"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# One GET into a file; a network that fails for a moment does not end a wait of an hour.
get() {
    local path="$1" file="$2" try
    for try in 1 2 3 4 5; do
        if gh api "$path" >"$file.new" 2>"$work/error" && jq -e . "$file.new" >/dev/null 2>&1; then
            mv "$file.new" "$file"
            return 0
        fi
        [ "$try" = 5 ] || sleep "$poll"
    done
    die 4 "gh api $path: $(head -c 400 "$work/error")"
}

# --- the run ---------------------------------------------------------------------------------

run="$wanted_run"
started=$SECONDS
said=
while [ -z "$run" ]; do
    get "$api/runs?head_sha=$commit&per_page=100" "$work/runs.json"
    # A push before a pull request (which tests a merge), then the newest.
    jq '[.workflow_runs[] | select((.path // "") | startswith(".github/workflows/ios.yml"))]
        | sort_by([(.event == "push"), .id]) | reverse' "$work/runs.json" >"$work/ours.json"
    run="$(jq -r '.[0].id // empty' "$work/ours.json")"
    if [ -z "$run" ]; then
        [ $((SECONDS - started)) -lt "$find_for" ] ||
            die 4 "no run of ios.yml for $commit after $find_for s (is it pushed, and does it touch the workflow's paths?)"
        [ -n "$said" ] || say "no run yet for $commit, waiting"
        said=1
        sleep "$poll"
    elif [ "$(jq length "$work/ours.json")" -gt 1 ]; then
        say "several runs for this commit, taking $run:"
        jq -r '.[] | "  \(.id)  \(.event)  \(.head_branch)  \(.status)  \(.conclusion // "-")"' "$work/ours.json" >&2
    fi
done

get "$api/runs/$run" "$work/run.json"
[ "$(jq -r .head_sha "$work/run.json")" = "$commit" ] || die 2 "run $run is not of commit $commit"
say "run $run: $(jq -r .html_url "$work/run.json")"

# Waits until the attempt with this number, or a later one, has ended.
wait_for_attempt() {
    local attempt="$1" state="" now since=$SECONDS
    while :; do
        get "$api/runs/$run" "$work/run.json"
        now="$(jq -r '"\(.status) (attempt \(.run_attempt))"' "$work/run.json")"
        if [ "$now" != "$state" ]; then
            say "$(date +%H:%M:%S) $now"
            state="$now"
        fi
        if jq -e --argjson n "$attempt" '.status == "completed" and .run_attempt >= $n' "$work/run.json" >/dev/null; then
            return 0
        fi
        [ $((SECONDS - since)) -lt "$wait_for" ] || die 4 "run $run has not ended after $wait_for s: $now"
        sleep "$poll"
    done
}

# Prints the id of a job that ended because nobody took it. A job of which a step ran had a runner.
job_without_runner() {
    local id
    for id in $(jq -r '.jobs[]
        | select(.conclusion == "cancelled" or .conclusion == "failure")
        | select([.steps[]? | select(.conclusion == "success" or .conclusion == "failure")] | length == 0)
        | .id' "$work/jobs.json"); do
        # A job is a check run with the same id.
        get "repos/{owner}/{repo}/check-runs/$id/annotations?per_page=100" "$work/annotations.json"
        if jq -e --arg marker "$marker" 'any(.[]; (.message // "") | contains($marker))' \
            "$work/annotations.json" >/dev/null; then
            echo "$id"
            return 0
        fi
    done
}

attempt="$(jq -r .run_attempt "$work/run.json")"
starts=0
result=
while [ -z "$result" ]; do
    wait_for_attempt "$attempt"
    attempt="$(jq -r .run_attempt "$work/run.json")"
    get "$api/runs/$run/jobs?filter=latest&per_page=100" "$work/jobs.json"
    if [ "$(jq -r .conclusion "$work/run.json")" = success ]; then
        result=0
        break
    fi
    job="$(job_without_runner)"
    if [ -z "$job" ]; then
        result=1
    elif jq -e --argjson job "$job" 'any(.jobs[]; .id != $job and .conclusion == "failure")' "$work/jobs.json" >/dev/null; then
        say "job $job got no runner, but another job failed: not started again"
        result=1
    elif [ "$starts" -ge 3 ]; then
        say "no runner after $starts new starts"
        result=3
    else
        starts=$((starts + 1))
        say "job $job got no runner: new start $starts of 3"
        gh run rerun --job "$job" >&2 || die 4 "gh run rerun --job $job failed"
        attempt=$((attempt + 1))
    fi
done

# --- what it left ----------------------------------------------------------------------------

[ -n "$out" ] || out="$(mktemp -d "${TMPDIR:-/tmp}/ios-ci-${commit:0:12}-$run.XXXXXX")"
missing=0

# Seconds per step, for the report.
jq -r '
    def seconds: if .started_at and .completed_at
        then ((.completed_at | fromdateiso8601) - (.started_at | fromdateiso8601) | tostring) else "-" end;
    .jobs[] | "\(.name)  \(.conclusion)  \(seconds) s",
        (.steps[]? | "  \(seconds) s\t\(.conclusion)\t\(.name)")' "$work/jobs.json" >"$out/steps.txt" ||
    { say "the times of the steps could not be read"; missing=1; }

# Newer versions of gh refuse a text with escape sequences unless asked for it; they are taken out here.
raw=
case "$(gh api --help 2>/dev/null)" in *--allow-escape-sequences*) raw=--allow-escape-sequences ;; esac
# A job without a runner or one that was skipped has no log.
while IFS=$'\t' read -r id name; do
    log="$out/$name.log"
    fetched=
    for try in 1 2 3; do
        if gh api $raw "$api/jobs/$id/logs" 2>"$work/error" |
            LC_ALL=C sed $'s/\033\\[[0-9;?]*[A-Za-z]//g' >"$log" && [ -s "$log" ]; then
            fetched=1
            break
        fi
        [ "$try" = 3 ] || sleep "$poll"
    done
    if [ -z "$fetched" ]; then
        rm -f "$log"
        say "no log of job $id ($name): $(head -c 400 "$work/error")"
        missing=1
    fi
done < <(jq -r '.jobs[] | select([.steps[]? | select(.conclusion == "success" or .conclusion == "failure")] | length > 0)
    | [.id, (.name | ascii_downcase | gsub("[^a-z0-9]+"; "-") | gsub("^-|-$"; ""))] | @tsv' "$work/jobs.json")

get "$api/runs/$run/artifacts?per_page=100" "$work/artifacts.json"
jq -r '.artifacts[] | select((.name | startswith("ios-pictures")) and (.expired | not)) | .name' \
    "$work/artifacts.json" | sort -u >"$work/pictures"
[ -s "$work/pictures" ] || { say "the run left no ios-pictures"; missing=1; }
# One of each Mac of the run.
while read -r artifact; do
    into="$out/pictures/$artifact"
    fetched=
    for try in 1 2 3; do
        rm -rf "$into"
        if gh run download "$run" --name "$artifact" --dir "$into" >&2 </dev/null; then
            fetched=1
            break
        fi
        [ "$try" = 3 ] || sleep "$poll"
    done
    if [ -z "$fetched" ]; then
        rm -rf "$into"
        say "$artifact could not be downloaded"
        missing=1
    elif ! python3 -I "$root/dev/ios_sheet.py" "$into" >&2; then
        say "not every sheet could be made"
        missing=1
    fi
done <"$work/pictures"

if [ "$result" != 0 ]; then
    say "what did not end well:"
    grep -vE $'^  .*\t(success|skipped)\t|^[^ ].*  success  ' "$out/steps.txt" >&2 || true
fi
echo "$out"
[ "$result" = 0 ] || exit "$result"
[ "$missing" = 0 ] || exit 5
