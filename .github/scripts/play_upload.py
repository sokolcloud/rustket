#!/usr/bin/env python3
"""Uploads a signed app bundle to a Google Play testing track (docs/mobile.md, Releasing for
Android). Python's standard library only; the service account's RS256 token signature is made
by the `openssl` command.

    PLAY_SERVICE_ACCOUNT_JSON=<key JSON> play_upload.py --package <id> --version-code <n>
        --release-name <name> [--track internal] [--status draft|completed] <app.aab>

Steps (Google Play Developer API v3, edits): a token for the service account; insert an edit;
upload the bundle (Play must report the expected version code and the file's SHA-256); set
the track's release to that version code; commit. Any failure after the edit was inserted
deletes the edit, so none stays open.

Exit codes: 0 committed; 1 any other failure; 2 bad arguments or key; 3 Play does not know
the package (no bundle was ever uploaded by hand, or the service account has no access to the
app); 4 the version code was already used.

The key, the signed assertion and the access token never reach the output: error texts quote
only Play's own error message, cut short.
"""

import argparse
import base64
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

API_ROOT = "https://androidpublisher.googleapis.com"
TOKEN_URL = "https://oauth2.googleapis.com/token"
SCOPE = "https://www.googleapis.com/auth/androidpublisher"
TIMEOUT = 60
UPLOAD_TIMEOUT = 600
ERROR_MAX = 500

EXIT_FAILED = 1
EXIT_USAGE = 2
EXIT_UNKNOWN_PACKAGE = 3
EXIT_VERSION_USED = 4


class PlayError(Exception):
    def __init__(self, message, code=EXIT_FAILED, status=None):
        super().__init__(message)
        self.code = code
        self.status = status


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def check_url(url, what):
    """https, or plain http to the loopback address only (the tests' fake server)."""
    parts = urllib.parse.urlsplit(url)
    if parts.scheme == "https" and parts.hostname:
        return url.rstrip("/")
    if parts.scheme == "http" and parts.hostname == "127.0.0.1":
        return url.rstrip("/")
    raise PlayError(f"{what} must be an https URL", EXIT_USAGE)


def load_key(text):
    try:
        key = json.loads(text)
    except ValueError:
        raise PlayError("PLAY_SERVICE_ACCOUNT_JSON is not JSON (expected the service "
                        "account's key file)", EXIT_USAGE) from None
    if not isinstance(key, dict):
        raise PlayError("PLAY_SERVICE_ACCOUNT_JSON is not a JSON object", EXIT_USAGE)
    if key.get("type") != "service_account":
        raise PlayError("PLAY_SERVICE_ACCOUNT_JSON is not a service account key "
                        "(\"type\" is not \"service_account\")", EXIT_USAGE)
    for field in ("client_email", "private_key"):
        if not isinstance(key.get(field), str) or not key[field]:
            raise PlayError(f"PLAY_SERVICE_ACCOUNT_JSON has no {field}", EXIT_USAGE)
    if "PRIVATE KEY-----" not in key["private_key"]:
        raise PlayError("the service account's private_key is not a PEM key", EXIT_USAGE)
    return key


def rs256(private_key_pem, data):
    """The RS256 signature of `data`. The key goes to openssl on stdin, the data in a file of
    a private temporary directory; nothing of the key is written to disk."""
    with tempfile.TemporaryDirectory(prefix="play-jwt-") as tmp:
        path = os.path.join(tmp, "input")
        with open(path, "wb") as f:
            f.write(data)
        try:
            proc = subprocess.run(
                ["openssl", "dgst", "-sha256", "-sign", "/dev/stdin", path],
                input=private_key_pem.encode("utf-8"),
                capture_output=True,
                check=False,
            )
        except OSError:
            raise PlayError("cannot run openssl") from None
    if proc.returncode != 0 or not proc.stdout:
        # openssl's stderr is not quoted: it could echo parts of what it was given.
        raise PlayError("openssl could not sign the token request with the service "
                        "account's private_key", EXIT_USAGE)
    return proc.stdout


def assertion(key, token_url, now):
    header = {"alg": "RS256", "typ": "JWT"}
    if isinstance(key.get("private_key_id"), str) and key["private_key_id"]:
        header["kid"] = key["private_key_id"]
    claims = {
        "iss": key["client_email"],
        "scope": SCOPE,
        "aud": token_url,
        "iat": now,
        "exp": now + 3600,
    }
    signing_input = (b64url(json.dumps(header, separators=(",", ":")).encode()) + "."
                     + b64url(json.dumps(claims, separators=(",", ":")).encode()))
    signature = rs256(key["private_key"], signing_input.encode("ascii"))
    return signing_input + "." + b64url(signature)


def play_message(body):
    """Play's (or the token server's) own error text, without anything else of the reply."""
    try:
        data = json.loads(body.decode("utf-8", errors="replace"))
    except ValueError:
        return ""
    if not isinstance(data, dict):
        return ""
    err = data.get("error")
    if isinstance(err, dict) and isinstance(err.get("message"), str):
        text = err["message"]
    elif isinstance(err, str):
        text = err
        if isinstance(data.get("error_description"), str):
            text += ": " + data["error_description"]
    else:
        return ""
    text = " ".join(text.split())
    return text[:ERROR_MAX]


def network_reason(e):
    reason = getattr(e, "reason", e)
    return " ".join(f"{type(reason).__name__}: {reason}".split())[:200]


class Client:
    def __init__(self, api_root, token, opener=None):
        self.api_root = api_root
        self.token = token
        self.opener = opener or urllib.request.build_opener(NoRedirect)

    def request(self, method, url, what, body=None, content_type=None, timeout=TIMEOUT):
        headers = {"Authorization": "Bearer " + self.token, "Accept": "application/json"}
        if content_type:
            headers["Content-Type"] = content_type
        req = urllib.request.Request(url, data=body, method=method, headers=headers)
        try:
            with self.opener.open(req, timeout=timeout) as resp:
                raw = resp.read()
        except urllib.error.HTTPError as e:
            msg = play_message(e.read())
            raise PlayError(f"{what}: HTTP {e.code}" + (f": {msg}" if msg else ""),
                            status=e.code) from None
        except (urllib.error.URLError, OSError) as e:
            raise PlayError(f"{what}: {network_reason(e)}") from None
        if not raw:
            return {}
        try:
            return json.loads(raw)
        except ValueError:
            raise PlayError(f"{what}: the reply is not JSON") from None


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect would carry the bearer token elsewhere: the API never redirects."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def fetch_token(key, token_url, opener, now=None):
    jwt = assertion(key, token_url, int(time.time()) if now is None else now)
    body = urllib.parse.urlencode({
        "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
        "assertion": jwt,
    }).encode("ascii")
    req = urllib.request.Request(
        token_url, data=body, method="POST",
        headers={"Content-Type": "application/x-www-form-urlencoded",
                 "Accept": "application/json"})
    try:
        with opener.open(req, timeout=TIMEOUT) as resp:
            raw = resp.read()
    except urllib.error.HTTPError as e:
        msg = play_message(e.read())
        raise PlayError("token request refused: HTTP " + str(e.code)
                        + (f": {msg}" if msg else "")
                        + " (check the service account key in PLAY_SERVICE_ACCOUNT_JSON)") from None
    except (urllib.error.URLError, OSError) as e:
        raise PlayError(f"token request: {network_reason(e)}") from None
    try:
        token = json.loads(raw).get("access_token")
    except (ValueError, AttributeError):
        token = None
    if not isinstance(token, str) or not token:
        raise PlayError("token request: no access_token in the reply")
    return token


def version_used(message):
    m = message.lower()
    return "version code" in m and ("already been used" in m or "already used" in m)


def upload(args, key, api_root, upload_root, token_url, opener=None, log=print):
    opener = opener or urllib.request.build_opener(NoRedirect)
    with open(args.bundle, "rb") as f:
        bundle = f.read()
    sha256 = hashlib.sha256(bundle).hexdigest()
    pkg = urllib.parse.quote(args.package, safe="")
    log(f"Play: {args.package}, version code {args.version_code}, track {args.track}, "
        f"status {args.status}, {len(bundle)} bytes, SHA-256 {sha256}")

    token = fetch_token(key, token_url, opener)
    client = Client(api_root, token, opener)
    base = f"{api_root}/androidpublisher/v3/applications/{pkg}/edits"

    try:
        edit = client.request("POST", base, "inserting an edit", body=b"{}",
                              content_type="application/json")
    except PlayError as e:
        if e.status == 404:
            raise PlayError(
                f"Play does not know the package {args.package} ({e}). Either no bundle was "
                "ever uploaded (Play accepts the first one only by hand in Play Console) or "
                "the service account has no access to this app.", EXIT_UNKNOWN_PACKAGE,
                e.status) from None
        if e.status in (401, 403):
            raise PlayError(f"{e}. The service account needs access to this app in Play "
                            "Console (Users and permissions).", e.code, e.status) from None
        raise
    edit_id = edit.get("id") if isinstance(edit, dict) else None
    if not isinstance(edit_id, str) or not edit_id:
        raise PlayError("inserting an edit: no edit id in the reply")
    edit_url = f"{base}/{urllib.parse.quote(edit_id, safe='')}"
    log(f"Play: edit {edit_id} opened")

    committed = False
    try:
        try:
            result = client.request(
                "POST",
                f"{upload_root}/upload/androidpublisher/v3/applications/{pkg}/edits/"
                f"{urllib.parse.quote(edit_id, safe='')}/bundles?uploadType=media",
                "uploading the bundle", body=bundle, content_type="application/octet-stream",
                timeout=UPLOAD_TIMEOUT)
        except PlayError as e:
            if version_used(str(e)):
                raise PlayError(f"{e}. Version code {args.version_code} is already in Play: "
                                "tag a new build number.", EXIT_VERSION_USED, e.status) from None
            raise
        got_code = result.get("versionCode") if isinstance(result, dict) else None
        got_sha = result.get("sha256") if isinstance(result, dict) else None
        if str(got_code) != str(args.version_code):
            raise PlayError(f"Play reports version code {got_code} for the bundle, expected "
                            f"{args.version_code}")
        if got_sha is not None and str(got_sha).lower() != sha256:
            raise PlayError("Play reports another SHA-256 for the bundle than the file's")
        log(f"Play: bundle uploaded, version code {got_code}")

        release = {"name": args.release_name, "versionCodes": [str(args.version_code)],
                   "status": args.status}
        track = client.request(
            "PUT", f"{edit_url}/tracks/{urllib.parse.quote(args.track, safe='')}",
            f"setting the {args.track} track",
            body=json.dumps({"track": args.track, "releases": [release]}).encode("utf-8"),
            content_type="application/json")
        if not isinstance(track, dict) or track.get("track") != args.track:
            raise PlayError(f"setting the {args.track} track: unexpected reply")
        releases = track.get("releases")
        if not isinstance(releases, list) or not any(
                isinstance(r, dict) and isinstance(r.get("versionCodes"), list)
                and str(args.version_code) in [str(c) for c in r["versionCodes"]]
                for r in releases):
            raise PlayError(f"setting the {args.track} track: the reply has no release with "
                            f"version code {args.version_code}")
        log(f"Play: {args.track} track set to version code {args.version_code} ({args.status})")

        try:
            client.request("POST", f"{edit_url}:commit", "committing the edit", body=b"",
                           content_type="application/json")
        except PlayError as e:
            if "draft app" in str(e).lower():
                raise PlayError(f"{e}. The app is still a draft in Play: only status draft is "
                                "accepted (input play_status or the variable "
                                "ANDROID_PLAY_RELEASE_STATUS).", e.code, e.status) from None
            raise
        committed = True
        log(f"Play: edit committed; version code {args.version_code} is on the "
            f"{args.track} track as {args.status}")
    finally:
        if not committed:
            try:
                client.request("DELETE", edit_url, "deleting the edit")
                log(f"Play: edit {edit_id} deleted")
            except PlayError as e:
                log(f"Play: could not delete edit {edit_id} ({e}); Play discards it later")


def parse_args(argv):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--package", required=True)
    p.add_argument("--version-code", required=True, type=int)
    p.add_argument("--release-name", required=True)
    p.add_argument("--track", default="internal")
    p.add_argument("--status", default="draft", choices=["draft", "completed"])
    # For the tests' fake server only.
    p.add_argument("--api-root", default=API_ROOT, help=argparse.SUPPRESS)
    p.add_argument("--upload-root", default=None, help=argparse.SUPPRESS)
    p.add_argument("--token-url", default=TOKEN_URL, help=argparse.SUPPRESS)
    p.add_argument("bundle")
    args = p.parse_args(argv)
    if args.version_code <= 0:
        p.error("--version-code must be positive")
    return args


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        api_root = check_url(args.api_root, "--api-root")
        upload_root = check_url(args.upload_root or args.api_root, "--upload-root")
        token_url = check_url(args.token_url, "--token-url")
        if not os.path.isfile(args.bundle):
            raise PlayError(f"{args.bundle} does not exist", EXIT_USAGE)
        # Read once and dropped, so that no child process (openssl) inherits it.
        text = os.environ.pop("PLAY_SERVICE_ACCOUNT_JSON", "")
        if not text.strip():
            raise PlayError("PLAY_SERVICE_ACCOUNT_JSON is not set", EXIT_USAGE)
        key = load_key(text)
        upload(args, key, api_root, upload_root, token_url)
    except PlayError as e:
        print(f"play_upload: {e}", file=sys.stderr)
        return e.code
    return 0


if __name__ == "__main__":
    sys.exit(main())
