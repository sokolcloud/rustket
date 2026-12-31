#!/usr/bin/env python3
"""Decides whether an `xcrun altool` run succeeded, from its output.

    python3 -I packaging/macos/altool_result.py <log file> <exit code> [--upload]

altool has exited 0 after printing errors, so the output decides as well as
the exit code: the run fails on a non-zero exit, empty output, any
`ERROR:`/`ERROR ITMS-…`/`*** Error`/`UPLOAD FAILED` line (also behind a timestamp or log
prefix), or a JSON result with `product-errors`. With `--upload` it fails also
without altool's word that the upload is complete, and a crash (a signal) after
that word is only a warning. Prints the reason and exits 1 on failure, 0
otherwise. Used by .github/workflows/app-store.yml and ios-release.yml.
"""

import json
import re
import sys

ERROR_LINE = [
    re.compile(r"^\s*error\b", re.I | re.M),
    re.compile(r"\*\*\*\s*error\b", re.I),
    re.compile(r"\bERROR:"),
    re.compile(r"\bERROR\s+ITMS-\d+", re.I),
    re.compile(r"\b(UPLOAD|VERIFY) FAILED\b"),
]
# Printed for every output format.
DELIVERED = re.compile(r"\bUPLOAD SUCCEEDED\b.*?^Delivery UUID: [0-9a-f]{8}-[0-9a-f-]{27}\s*$", re.I | re.M | re.S)


def json_results(text):
    """Every JSON object in `text`, which may mix log lines and JSON."""
    decoder = json.JSONDecoder()
    found = []
    at = text.find("{")
    while at >= 0:
        try:
            value, end = decoder.raw_decode(text, at)
        except ValueError:
            at = text.find("{", at + 1)
            continue
        if isinstance(value, dict):
            found.append(value)
        at = text.find("{", end)
    return found


def crashed_after_upload(text, code):
    return 128 < code < 160 and DELIVERED.search(text) is not None


def failure(text, code, upload):
    if code != 0 and not (upload and crashed_after_upload(text, code)):
        return f"altool exited with {code}"
    if not text.strip():
        return "altool printed nothing"
    for pattern in ERROR_LINE:
        match = pattern.search(text)
        if match:
            start = text.rfind("\n", 0, match.start()) + 1
            line = text[start:].splitlines()[0].strip()
            return f"altool reported an error: {line}"
    for result in json_results(text):
        if result.get("product-errors"):
            return f"altool reported product errors: {json.dumps(result['product-errors'])}"
    if upload and not DELIVERED.search(text):
        return "altool did not confirm the upload; look in App Store Connect whether the build is there"
    return None


def main():
    upload = sys.argv[3:] == ["--upload"]
    if len(sys.argv) != 3 and not upload:
        sys.exit("usage: altool_result.py <log file> <exit code> [--upload]")
    with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
        text = f.read()
    code = int(sys.argv[2])
    reason = failure(text, code, upload)
    if reason:
        print(f"::error::{reason}")
        sys.exit(1)
    if code != 0:
        print(f"::warning::altool crashed (exit {code}) after the upload was complete")


if __name__ == "__main__":
    main()
