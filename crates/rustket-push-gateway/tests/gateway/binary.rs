//! The binary: `--check`, and a start, one request and a clean stop (test 9).

use std::path::Path;
use std::process::Command;

use crate::fake_apple::{FakeApple, KEY_ID, Say, TEAM_ID, TOPIC};
use crate::support::*;

const BIN: &str = env!("CARGO_BIN_EXE_rustket-push-gateway");

fn write_config(dir: &Path, upstream: &str, with_fcm: bool) -> std::path::PathBuf {
    let mut text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstream = \"{upstream}\"\n"
    );
    if with_fcm {
        let sa = dir.join("sa.json");
        std::fs::write(&sa, service_account_json(PROJECT)).expect("sa");
        text.push_str(&format!(
            "[fcm]\nservice_account = {}\n",
            serde_json::json!(sa.to_str().expect("utf8"))
        ));
    }
    let p = dir.join("gateway.toml");
    std::fs::write(&p, text).expect("config");
    p
}

#[test]
fn check_accepts_a_good_file_and_refuses_a_bad_one() {
    let dir = temp_dir();
    let good = write_config(&dir, "http://127.0.0.1:9", true);
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&good)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");

    let bad = dir.join("bad.toml");
    std::fs::write(
        &bad,
        format!("listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstraem = \"x\"\n"),
    )
    .expect("bad");
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&bad)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unknown key `upstraem`"), "{err}");
    assert!(!err.contains(SECRET));

    let bad_key = dir.join("sa-bad.json");
    std::fs::write(&bad_key, r#"{"client_email":"a@b","private_key_id":"k","project_id":"abcd","private_key":"KEYMARKER"}"#)
        .expect("bad key");
    let cfg = dir.join("bad-key.toml");
    std::fs::write(
        &cfg,
        format!(
            "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n",
            serde_json::json!(bad_key.to_str().expect("utf8"))
        ),
    )
    .expect("cfg");
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&cfg)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("private_key") && !err.contains("KEYMARKER"),
        "{err}"
    );

    let out = Command::new(BIN).output().expect("run");
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn starts_serves_and_stops_on_a_signal() {
    use std::io::BufRead;
    use std::process::Stdio;
    use std::time::Duration;

    for signal in ["-TERM", "-INT"] {
        let up = Fake::start(|_| Action::status(200)).await;
        let dir = temp_dir();
        let cfg = write_config(&dir, &up.url(), false);
        let mut child = Command::new(BIN)
            .arg(&cfg)
            .env("RUSTKET_PUSH_GATEWAY_LOG", "debug")
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut log = Vec::new();
        let addr = loop {
            let line = rx.recv_timeout(WAIT).expect("a log line");
            log.push(line.clone());
            if line.contains("listening")
                && let Some(a) = line.split("listen=").nth(1)
            {
                break a
                    .split_whitespace()
                    .next()
                    .expect("addr")
                    .parse()
                    .expect("addr");
            }
        };
        assert_eq!(raw(addr, b"GET /healthz HTTP/1.1\r\n\r\n").await.0, 200);
        let (s, _) = post_raw(
            addr,
            &push_path("gcm"),
            Some(b"Bearer "),
            &fixture("dm.gcm.json"),
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(up.count(), 1);
        let killed = Command::new("kill")
            .arg(signal)
            .arg(child.id().to_string())
            .status()
            .expect("kill");
        assert!(killed.success());
        let deadline = std::time::Instant::now() + WAIT;
        let status = loop {
            if let Some(s) = child.try_wait().expect("wait") {
                break s;
            }
            assert!(std::time::Instant::now() < deadline, "did not stop");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(status.success(), "{signal}: {status:?}");
        // the reader ends at the pipe's end: read every line until then
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(l) => log.push(l),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("log did not end"),
            }
        }
        let all = log.join("\n");
        assert!(all.contains("upstream_host=127.0.0.1"), "{all}");
        assert!(all.contains("Firebase not configured"), "{all}");
        assert!(all.contains("stopped"), "{all}");
        assert!(
            !all.contains(SECRET) && !all.contains("fake-gcm-token"),
            "{all}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Starts the binary and reads its log until a line holds `until`.
async fn log_until(cfg: std::path::PathBuf, until: &'static str) -> String {
    tokio::task::spawn_blocking(move || {
        use std::io::BufRead;
        use std::process::Stdio;
        let mut child = Command::new(BIN)
            .arg(&cfg)
            .env("RUSTKET_PUSH_GATEWAY_LOG", "info")
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut log = String::new();
        let deadline = std::time::Instant::now() + WAIT;
        while !log.contains(until) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(l) => {
                    log.push_str(&l);
                    log.push('\n');
                }
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        log
    })
    .await
    .expect("binary")
}

#[tokio::test]
async fn the_start_says_whether_google_takes_the_key() {
    let google = Google::start().await;
    let dir = temp_dir();
    let cfg = write_probe_config(&dir, &google.fake.url());
    let ok = "access token fetched";
    let log = log_until(cfg.clone(), ok).await;
    assert!(log.contains(ok), "{log}");
    google.set_token_mode(TokenMode::Fail(400));
    let bad = "access token refresh failed kind=Status(400)";
    let log = log_until(cfg, bad).await;
    assert!(log.contains(bad) && !log.contains(ok), "{log}");
    assert!(google.probes().is_empty() && google.sends().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn write_probe_config(dir: &Path, google: &str) -> std::path::PathBuf {
    let sa = dir.join("sa.json");
    std::fs::write(&sa, service_account_json(PROJECT)).expect("sa");
    let text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\ntoken_url = \"{google}/token\"\napi_base = \"{google}\"\n",
        serde_json::json!(sa.to_str().expect("utf8"))
    );
    let p = dir.join("probe.toml");
    std::fs::write(&p, text).expect("config");
    p
}

/// Runs `--probe` with `stdin` as its standard input: (exit code, stdout, stderr).
async fn run_probe(
    cfg: std::path::PathBuf,
    stdin: String,
    extra: Option<&'static str>,
) -> (Option<i32>, String, String) {
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new(BIN)
            .arg("--probe")
            .arg(&cfg)
            .args(extra)
            .env("RUSTKET_PUSH_GATEWAY_LOG", "trace")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let mut input = child.stdin.take().expect("stdin");
        // a child that refused its arguments may not read it
        let _ = input.write_all(stdin.as_bytes());
        drop(input);
        let out = child.wait_with_output().expect("wait");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    })
    .await
    .expect("probe")
}

#[tokio::test]
async fn probe_says_whether_a_token_is_ours() {
    let google = Google::start().await;
    let dir = temp_dir();
    let cfg = write_probe_config(&dir, &google.fake.url());
    google.set_probe("PROBETOKEN-foreign", Fcm::Code(403, "SENDER_ID_MISMATCH"));
    google.set_probe("PROBETOKEN-gone", Fcm::Code(404, "UNREGISTERED"));
    google.set_probe("PROBETOKEN-down", Fcm::Code(503, "UNAVAILABLE"));
    for (token, code, line) in [
        ("PROBETOKEN-ours", Some(0), "ours"),
        (
            "PROBETOKEN-foreign",
            Some(1),
            "not ours (SENDER_ID_MISMATCH)",
        ),
        ("PROBETOKEN-gone", Some(1), "not ours (UNREGISTERED)"),
        (
            "PROBETOKEN-down",
            Some(2),
            "could not find out (UNAVAILABLE)",
        ),
    ] {
        let (status, out, err) = run_probe(cfg.clone(), format!("{token}\n"), None).await;
        assert_eq!((status, out.trim()), (code, line), "{token}: {err}");
        assert!(
            !out.contains("PROBETOKEN") && !err.contains("PROBETOKEN"),
            "{out}{err}"
        );
        // a failure that may pass is asked about twice
        let asked = if code == Some(2) { 2 } else { 1 };
        assert_eq!(google.probes_for(token), asked, "{token}");
    }
    // nothing usable on standard input
    let long = format!("PROBETOKEN-{}", "x".repeat(5000));
    for input in [
        "",
        "  \n",
        "PROBETOKEN-a PROBETOKEN-b\n",
        "PROBETOKEN-a\nPROBETOKEN-b\n",
        &long,
    ] {
        let (status, out, err) = run_probe(cfg.clone(), input.to_string(), None).await;
        assert_eq!(status, Some(2), "{input:?}");
        assert!(out.is_empty());
        // a fixed line, nothing of the input
        assert!(!err.trim().is_empty());
        assert!(!err.contains("PROBETOKEN"), "{err}");
    }
    // no access token
    google.set_token_mode(TokenMode::Fail(500));
    let (status, out, _) = run_probe(cfg.clone(), "PROBETOKEN-x".into(), None).await;
    assert_eq!(
        (status, out.trim()),
        (Some(2), "could not find out (no-access-token)")
    );
    // the token never goes on a command line: an argument is a usage error
    google.set_token_mode(TokenMode::Ok { expires_in: 3600 });
    let (status, out, _) =
        run_probe(cfg.clone(), "PROBETOKEN-arg".into(), Some("PROBETOKEN-arg")).await;
    assert_eq!((status, out.as_str()), (Some(2), ""));
    assert_eq!(google.probes_for("PROBETOKEN-arg"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn proxy_settings_are_ignored() {
    use std::io::BufRead;
    use std::process::Stdio;

    let up = Fake::start(|_| Action::status(200)).await;
    let proxy = Fake::start(|_| Action::status(200)).await;
    let dir = temp_dir();
    let cfg = write_config(&dir, &up.url(), false);
    let mut cmd = Command::new(BIN);
    cmd.arg(&cfg);
    for k in ["NO_PROXY", "no_proxy"] {
        cmd.env_remove(k);
    }
    for k in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env(k, proxy.url());
    }
    let mut child = cmd.stderr(Stdio::piped()).spawn().expect("spawn");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let addr: std::net::SocketAddr = loop {
        let line = rx.recv_timeout(WAIT).expect("a log line");
        if let Some(a) = line.split("listen=").nth(1)
            && line.contains("listening")
        {
            break a
                .split_whitespace()
                .next()
                .expect("addr")
                .parse()
                .expect("addr");
        }
    };
    let (s, _) = post_raw(
        addr,
        &push_path("gcm"),
        Some(b"Bearer "),
        &fixture("dm.gcm.json"),
    )
    .await;
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(s, 200);
    assert_eq!((up.count(), proxy.count()), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

fn write_apple_config(dir: &Path, production: &str, sandbox: Option<&str>) -> std::path::PathBuf {
    let table = Apns {
        production: Some(production.into()),
        sandbox: sandbox.map(str::to_string),
        ..Apns::default()
    };
    let text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\n{}",
        table.text(dir)
    );
    let p = dir.join("apple.toml");
    std::fs::write(&p, text).expect("config");
    p
}

/// Runs the binary with proxies set that would fail each call: (exit code, stdout, stderr).
async fn run_apple(flag: &'static str, cfg: std::path::PathBuf) -> (Option<i32>, String, String) {
    let (addr, _held) = closed_addr();
    let closed = format!("http://{addr}");
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(BIN);
        cmd.arg(flag).arg(&cfg);
        cmd.env("RUSTKET_PUSH_GATEWAY_LOG", "trace");
        for k in ["NO_PROXY", "no_proxy"] {
            cmd.env_remove(k);
        }
        for k in ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"] {
            cmd.env(k, &closed);
        }
        let out = cmd.output().expect("run");
        let (o, e) = (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        );
        for leak in [
            TEAM_ID,
            KEY_ID,
            "production.p8",
            "eyJ",
            "/3/device/",
            SECRET,
        ] {
            assert!(!o.contains(leak) && !e.contains(leak), "{leak}");
        }
        (out.status.code(), o, e)
    })
    .await
    .expect("run")
}

#[tokio::test]
async fn check_names_the_app_and_the_environments() {
    let dir = temp_dir();
    let cfg = write_apple_config(&dir, "http://127.0.0.1:9", Some("http://127.0.0.1:9"));
    let (code, out, _) = run_apple("--check", cfg).await;
    assert_eq!(code, Some(0));
    assert_eq!(out, format!("ok\nApple: {TOPIC} (production, sandbox)\n"));
    // an error names the table, never the file
    std::fs::write(dir.join("production.p8"), "x").expect("write");
    let (code, out, err) = run_apple("--check", dir.join("apple.toml")).await;
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("[apns.production] key_file"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_start_names_the_app_and_the_environments() {
    let dir = temp_dir();
    let cfg = write_apple_config(&dir, "http://127.0.0.1:9", None);
    let log = log_until(cfg, "listening").await;
    assert!(
        log.contains(&format!(
            "Apple configured topic={TOPIC} environments=\"production\""
        )),
        "{log}"
    );
    assert!(!log.contains(TEAM_ID) && !log.contains(KEY_ID) && !log.contains(".p8"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn check_apple_asks_each_environment_once() {
    let (production, sandbox) = (FakeApple::start().await, FakeApple::with_key(1).await);
    let dir = temp_dir();
    let cfg = write_apple_config(&dir, &production.url(), Some(&sandbox.url()));
    let wrong = || Some(Say::No(400, "BadDeviceToken"));
    let taken = |env: &str| format!("Apple takes the key ({env})");
    let topic = "Apple takes the key, but not for this app: is Push switched on for the App ID, is the key made for it? (sandbox)";
    let mut asked = 0;
    for (p, s, code, second) in [
        (wrong(), wrong(), 0, taken("sandbox")),
        (
            wrong(),
            Some(Say::No(403, "InvalidProviderToken")),
            1,
            "Apple refuses the key (sandbox): InvalidProviderToken: key_file, key_id and team_id do not belong together, or the key was revoked".into(),
        ),
        (
            wrong(),
            Some(Say::No(403, "ExpiredProviderToken")),
            1,
            "Apple refuses the key (sandbox): ExpiredProviderToken: check this machine's clock".into(),
        ),
        (wrong(), Some(Say::No(400, "TopicDisallowed")), 1, topic.into()),
        (
            wrong(),
            Some(Say::No(503, "ServiceUnavailable")),
            2,
            "could not find out (sandbox): Apple is busy".into(),
        ),
        // a refusal counts more than an answer that is missing
        (
            Some(Say::No(403, "InvalidProviderToken")),
            Some(Say::No(500, "InternalServerError")),
            1,
            "could not find out (sandbox): Apple is busy".into(),
        ),
    ] {
        production.always(p);
        sandbox.always(s);
        let (got, out, err) = run_apple("--check-apple", cfg.clone()).await;
        assert_eq!((got, err.as_str()), (Some(code), ""), "{out}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert_eq!(lines[1], second);
        asked += 1;
        assert_eq!((production.count(), sandbox.count()), (asked, asked));
    }
    // what Apple saw: an invented token, no text, nothing kept, another one each time
    let seen = production.seen();
    for r in &seen {
        assert_eq!(r.body, br#"{"aps":{"alert":"test"}}"#);
        assert_eq!(r.header("apns-expiration"), Some("0"));
        assert_eq!(r.token().len(), 64);
    }
    assert_ne!(seen[0].token(), seen[1].token());
    // nobody there, and no table
    let (addr, _held) = closed_addr();
    let gone = write_apple_config(&dir, &format!("http://{addr}"), None);
    let (code, out, _) = run_apple("--check-apple", gone).await;
    assert_eq!(code, Some(2));
    assert_eq!(out, "could not find out (production): no connection\n");
    let none = write_config(&dir, "http://127.0.0.1:9", false);
    let (code, out, err) = run_apple("--check-apple", none).await;
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("no [apns] section"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
