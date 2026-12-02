"""Tests of play_upload.py against a fake token server and Play API on 127.0.0.1.

    python3 -I -B -m unittest discover -s .github/scripts -p 'test_play_upload.py'

They pin the requests the script makes (order, methods, paths, headers, bodies, the token's
claims and RS256 signature) and how it fails. The service account key is a throwaway RSA key
made by openssl for the run.
"""

import base64
import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.dont_write_bytecode = True  # no __pycache__ in the checkout
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import play_upload  # noqa: E402

PACKAGE = "io.github.sokolcloud.rustket"
TOKEN = "test-access-token-not-real"
EDIT = "edit-123"


def unb64(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


class Fake:
    """Answers by (method, path without query); records every request."""

    def __init__(self):
        self.requests = []
        self.routes = {}
        self.lock = threading.Lock()

    def route(self, method, path, status, body):
        self.routes[(method, path)] = (status, body)

    def handle(self, handler, method):
        length = int(handler.headers.get("Content-Length") or 0)
        body = handler.rfile.read(length) if length else b""
        split = urllib.parse.urlsplit(handler.path)
        with self.lock:
            self.requests.append({
                "method": method, "path": split.path, "query": split.query,
                "headers": dict(handler.headers), "body": body,
            })
        status, reply = self.routes.get((method, split.path),
                                        (500, {"error": {"message": "unexpected request"}}))
        if callable(reply):
            reply = reply(body)
        data = json.dumps(reply).encode() if reply is not None else b""
        handler.send_response(status)
        handler.send_header("Content-Type", "application/json")
        handler.send_header("Content-Length", str(len(data)))
        if 300 <= status < 400:
            handler.send_header("Location", "/elsewhere")
        handler.end_headers()
        handler.wfile.write(data)


def make_handler(fake):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            fake.handle(self, "GET")

        def do_POST(self):
            fake.handle(self, "POST")

        def do_PUT(self):
            fake.handle(self, "PUT")

        def do_DELETE(self):
            fake.handle(self, "DELETE")

    return Handler


class PlayUploadTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="play-upload-test-")
        d = cls.tmp.name
        cls.key_path = os.path.join(d, "key.pem")
        cls.pub_path = os.path.join(d, "pub.pem")
        subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt",
                        "rsa_keygen_bits:2048", "-out", cls.key_path],
                       check=True, capture_output=True)
        subprocess.run(["openssl", "pkey", "-in", cls.key_path, "-pubout", "-out", cls.pub_path],
                       check=True, capture_output=True)
        with open(cls.key_path) as f:
            cls.private_key = f.read()
        cls.bundle = os.path.join(d, "app.aab")
        with open(cls.bundle, "wb") as f:
            f.write(b"PK\x03\x04 fake bundle " * 1000)
        with open(cls.bundle, "rb") as f:
            cls.bundle_bytes = f.read()
        cls.sha256 = hashlib.sha256(cls.bundle_bytes).hexdigest()

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def setUp(self):
        self.fake = Fake()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(self.fake))
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.root = f"http://127.0.0.1:{self.server.server_port}"
        self.key_json = json.dumps({
            "type": "service_account",
            "client_email": "uploader@example.iam.gserviceaccount.com",
            "private_key_id": "kid-1",
            "private_key": self.private_key,
            "token_uri": "https://oauth2.googleapis.com/token",
        })
        base = f"/androidpublisher/v3/applications/{PACKAGE}/edits"
        self.base = base
        self.fake.route("POST", "/token", 200, {"access_token": TOKEN, "expires_in": 3599})
        self.fake.route("POST", base, 200, {"id": EDIT, "expiryTimeSeconds": "1"})
        self.fake.route("POST", f"/upload{base}/{EDIT}/bundles", 200,
                        {"versionCode": 40001, "sha256": self.sha256, "sha1": "x"})
        self.fake.route("PUT", f"{base}/{EDIT}/tracks/internal", 200,
                        lambda body: json.loads(body))
        self.fake.route("POST", f"{base}/{EDIT}:commit", 200, {"id": EDIT})
        self.fake.route("DELETE", f"{base}/{EDIT}", 204, None)

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def run_main(self, *extra, env_key=None, bundle=None):
        argv = ["--package", PACKAGE, "--version-code", "40001", "--release-name", "0.4.0+1",
                "--api-root", self.root, "--token-url", self.root + "/token", *extra,
                bundle or self.bundle]
        out, err = io.StringIO(), io.StringIO()
        old = os.environ.get("PLAY_SERVICE_ACCOUNT_JSON")
        os.environ["PLAY_SERVICE_ACCOUNT_JSON"] = self.key_json if env_key is None else env_key
        try:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = play_upload.main(argv)
        finally:
            if old is None:
                os.environ.pop("PLAY_SERVICE_ACCOUNT_JSON", None)
            else:
                os.environ["PLAY_SERVICE_ACCOUNT_JSON"] = old
        text = out.getvalue() + err.getvalue()
        self.assert_no_secret(text)
        return code, text

    def assert_no_secret(self, text):
        self.assertNotIn(TOKEN, text)
        self.assertNotIn("PRIVATE KEY", text)
        for line in self.private_key.splitlines()[1:-1]:
            self.assertNotIn(line, text)
        for r in self.fake.requests:
            if r["path"] == "/token":
                jwt = urllib.parse.parse_qs(r["body"].decode())["assertion"][0]
                self.assertNotIn(jwt.split(".")[2], text)

    def calls(self):
        return [(r["method"], r["path"]) for r in self.fake.requests]

    def test_success_pins_the_requests(self):
        code, text = self.run_main()
        self.assertEqual(code, 0, text)
        b = self.base
        self.assertEqual(self.calls(), [
            ("POST", "/token"),
            ("POST", b),
            ("POST", f"/upload{b}/{EDIT}/bundles"),
            ("PUT", f"{b}/{EDIT}/tracks/internal"),
            ("POST", f"{b}/{EDIT}:commit"),
        ])
        token, insert, up, track, commit = self.fake.requests

        # The token request: a JWT bearer grant signed with the key.
        self.assertEqual(token["headers"]["Content-Type"], "application/x-www-form-urlencoded")
        self.assertNotIn("Authorization", token["headers"])
        form = urllib.parse.parse_qs(token["body"].decode())
        self.assertEqual(form["grant_type"], ["urn:ietf:params:oauth:grant-type:jwt-bearer"])
        header_b64, claims_b64, sig_b64 = form["assertion"][0].split(".")
        header = json.loads(unb64(header_b64))
        claims = json.loads(unb64(claims_b64))
        self.assertEqual(header, {"alg": "RS256", "typ": "JWT", "kid": "kid-1"})
        self.assertEqual(claims["iss"], "uploader@example.iam.gserviceaccount.com")
        self.assertEqual(claims["scope"], "https://www.googleapis.com/auth/androidpublisher")
        self.assertEqual(claims["aud"], self.root + "/token")
        self.assertEqual(claims["exp"] - claims["iat"], 3600)
        self.assertEqual(set(claims), {"iss", "scope", "aud", "iat", "exp"})
        with tempfile.TemporaryDirectory() as d:
            data, sig = os.path.join(d, "data"), os.path.join(d, "sig")
            with open(data, "wb") as f:
                f.write(f"{header_b64}.{claims_b64}".encode())
            with open(sig, "wb") as f:
                f.write(unb64(sig_b64))
            verified = subprocess.run(["openssl", "dgst", "-sha256", "-verify", self.pub_path,
                                       "-signature", sig, data], capture_output=True)
            self.assertEqual(verified.returncode, 0, verified.stderr)

        for r in (insert, up, track, commit):
            self.assertEqual(r["headers"]["Authorization"], "Bearer " + TOKEN)
        self.assertEqual(up["query"], "uploadType=media")
        self.assertEqual(up["headers"]["Content-Type"], "application/octet-stream")
        self.assertEqual(up["body"], self.bundle_bytes)
        self.assertEqual(json.loads(track["body"]), {
            "track": "internal",
            "releases": [{"name": "0.4.0+1", "versionCodes": ["40001"], "status": "draft"}],
        })
        self.assertIn("committed", text)

    def test_status_and_track(self):
        self.fake.route("PUT", f"{self.base}/{EDIT}/tracks/alpha", 200, lambda b: json.loads(b))
        code, text = self.run_main("--status", "completed", "--track", "alpha")
        self.assertEqual(code, 0, text)
        track = self.fake.requests[3]
        self.assertEqual(track["path"], f"{self.base}/{EDIT}/tracks/alpha")
        self.assertEqual(json.loads(track["body"])["releases"][0]["status"], "completed")

    def test_unknown_package_is_the_first_upload_case(self):
        self.fake.route("POST", self.base, 404, {"error": {
            "code": 404, "message": f"Package not found: {PACKAGE}.", "status": "NOT_FOUND"}})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_UNKNOWN_PACKAGE, text)
        self.assertIn("Package not found", text)
        self.assertIn("by hand", text)
        self.assertEqual(self.calls(), [("POST", "/token"), ("POST", self.base)])

    def test_no_permission(self):
        self.fake.route("POST", self.base, 403, {"error": {
            "code": 403, "message": "The caller does not have permission"}})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("does not have permission", text)
        self.assertIn("Users and permissions", text)
        self.assertEqual(len(self.fake.requests), 2)

    def test_version_code_already_used(self):
        self.fake.route("POST", f"/upload{self.base}/{EDIT}/bundles", 403, {"error": {
            "code": 403, "message": "Version code 40001 has already been used.",
            "status": "PERMISSION_DENIED"}})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_VERSION_USED, text)
        self.assertIn("already been used", text)
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))
        self.assertNotIn(("PUT", f"{self.base}/{EDIT}/tracks/internal"), self.calls())

    def test_apk_style_version_message(self):
        self.fake.route("POST", f"/upload{self.base}/{EDIT}/bundles", 400, {"error": {
            "message": "APK specifies a version code that has already been used."}})
        code, _ = self.run_main()
        self.assertEqual(code, play_upload.EXIT_VERSION_USED)

    def test_commit_refused_deletes_the_edit(self):
        self.fake.route("POST", f"{self.base}/{EDIT}:commit", 400, {"error": {
            "code": 400, "message": "Only releases with status draft may be created on draft app.",
            "status": "FAILED_PRECONDITION"}})
        code, text = self.run_main("--status", "completed")
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("draft app", text)
        self.assertIn("ANDROID_PLAY_RELEASE_STATUS", text)
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))

    def test_track_refused_deletes_the_edit(self):
        self.fake.route("PUT", f"{self.base}/{EDIT}/tracks/internal", 400,
                        {"error": {"message": "Track internal: bad release"}})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))
        self.assertNotIn(("POST", f"{self.base}/{EDIT}:commit"), self.calls())

    def test_track_reply_without_the_release_aborts(self):
        self.fake.route("PUT", f"{self.base}/{EDIT}/tracks/internal", 200,
                        {"track": "internal", "releases": [{"versionCodes": ["40000"]}]})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("no release with version code 40001", text)
        self.assertNotIn(("POST", f"{self.base}/{EDIT}:commit"), self.calls())
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))

    def test_other_version_code_reported_aborts(self):
        self.fake.route("POST", f"/upload{self.base}/{EDIT}/bundles", 200,
                        {"versionCode": 40002, "sha256": self.sha256})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("40002", text)
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))

    def test_other_sha256_reported_aborts(self):
        self.fake.route("POST", f"/upload{self.base}/{EDIT}/bundles", 200,
                        {"versionCode": 40001, "sha256": "00" * 32})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertEqual(self.calls()[-1], ("DELETE", f"{self.base}/{EDIT}"))

    def test_failed_delete_is_reported_not_raised(self):
        self.fake.route("POST", f"{self.base}/{EDIT}:commit", 500, {"error": {"message": "boom"}})
        self.fake.route("DELETE", f"{self.base}/{EDIT}", 500, {"error": {"message": "gone"}})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("committing the edit: HTTP 500: boom", text)
        self.assertIn("could not delete edit", text)

    def test_token_refused(self):
        self.fake.route("POST", "/token", 400, {"error": "invalid_grant",
                                                "error_description": "Invalid JWT Signature."})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertIn("invalid_grant: Invalid JWT Signature.", text)
        self.assertEqual(self.calls(), [("POST", "/token")])

    def test_redirect_is_not_followed(self):
        self.fake.route("POST", self.base, 307, {})
        self.fake.route("POST", "/elsewhere", 200, {"id": EDIT})
        code, text = self.run_main()
        self.assertEqual(code, play_upload.EXIT_FAILED, text)
        self.assertEqual(self.calls(), [("POST", "/token"), ("POST", self.base)])

    def test_bad_keys(self):
        for key in ["", "not json", "[]", json.dumps({"type": "user"}),
                    json.dumps({"type": "service_account", "client_email": "a@b"}),
                    json.dumps({"type": "service_account", "client_email": "a@b",
                                "private_key": "secret-but-not-pem"}),
                    json.dumps({"type": "service_account", "client_email": "a@b",
                                "private_key": "-----BEGIN PRIVATE KEY-----\nc2VjcmV0LWJ1dC1icm9rZW4=\n"
                                               "-----END PRIVATE KEY-----\n"})]:
            with self.subTest(key=key[:20]):
                self.fake.requests.clear()
                code, text = self.run_main(env_key=key)
                self.assertEqual(code, play_upload.EXIT_USAGE, text)
                self.assertNotIn("secret-but", text)
                self.assertNotIn("c2VjcmV0", text)
                self.assertEqual(self.fake.requests, [])

    def test_plain_http_only_to_loopback(self):
        with self.assertRaises(play_upload.PlayError):
            play_upload.check_url("http://example.com", "x")
        self.assertEqual(play_upload.check_url("https://example.com/", "x"),
                         "https://example.com")

    def test_missing_bundle(self):
        code, _ = self.run_main(bundle=os.path.join(self.tmp.name, "missing.aab"))
        self.assertEqual(code, play_upload.EXIT_USAGE)
        self.assertEqual(self.fake.requests, [])

    def test_defaults_are_google(self):
        args = play_upload.parse_args(["--package", PACKAGE, "--version-code", "1",
                                       "--release-name", "x", "a.aab"])
        self.assertEqual(args.api_root, "https://androidpublisher.googleapis.com")
        self.assertEqual(args.token_url, "https://oauth2.googleapis.com/token")
        self.assertEqual(args.track, "internal")
        self.assertEqual(args.status, "draft")


if __name__ == "__main__":
    unittest.main()
