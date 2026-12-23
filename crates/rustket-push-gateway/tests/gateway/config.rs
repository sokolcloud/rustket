//! Configuration with a real (test) key file (test 7; the rest is in `src/config.rs`).

use rustket_push_gateway::Config;
use rustket_push_gateway::config::{
    APPLE_PRODUCTION, APPLE_SANDBOX, Content, FCM_API_BASE, GOOGLE_TOKEN_URL,
};

use crate::fake_apple::{KEY_ID, SANDBOX_KEY_ID, TEAM_ID, TOPIC, apple_key};
use crate::support::*;

fn with_fcm(dir: &std::path::Path, sa_text: &str, fcm_extra: &str) -> Result<Config, String> {
    let sa = dir.join("sa.json");
    std::fs::write(&sa, sa_text).expect("write");
    let text = format!(
        "listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n{fcm_extra}",
        serde_json::json!(sa.to_str().expect("utf8"))
    );
    Config::from_toml(&text).map_err(|e| {
        let (s, d) = (e.to_string(), format!("{e:?}"));
        for leak in [SECRET, test_key().0.as_str(), "MII"] {
            assert!(!s.contains(leak) && !d.contains(leak), "{s} / {d}");
        }
        s
    })
}

#[test]
fn a_full_configuration_is_accepted_and_its_debug_hides_secrets() {
    let dir = temp_dir();
    let c = with_fcm(&dir, &service_account_json(PROJECT), "").expect("valid");
    let fcm = c.fcm.as_ref().expect("fcm");
    assert_eq!(fcm.account.project_id, PROJECT);
    assert_eq!(fcm.content, Content::Full);
    // the file's token_uri does not redirect the assertions
    assert_eq!(fcm.token_url, GOOGLE_TOKEN_URL);
    assert_eq!(fcm.api_base, FCM_API_BASE);
    let d = format!("{c:?}");
    assert!(!d.contains(SECRET), "{d}");
    assert!(!d.contains("PRIVATE KEY") && !d.contains("MII"), "{d}");
    assert!(d.contains(PROJECT));
    let c = with_fcm(
        &dir,
        &service_account_json(PROJECT),
        "content = \"id-only\"\n",
    )
    .expect("valid");
    assert_eq!(c.fcm.expect("fcm").content, Content::IdOnly);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_urls_follow_the_upstream_rules() {
    let dir = temp_dir();
    let sa = service_account_json(PROJECT);
    let c = with_fcm(
        &dir,
        &sa,
        "token_url = \"http://127.0.0.1:1/token/\"\napi_base = \"https://localhost/\"\n",
    )
    .expect("valid");
    let fcm = c.fcm.expect("fcm");
    assert_eq!(fcm.token_url, "http://127.0.0.1:1/token");
    assert_eq!(fcm.api_base, "https://localhost");
    for (extra, key) in [
        ("token_url = \"http://10.1.1.1/token\"\n", "fcm.token_url"),
        ("token_url = \"https://u:p@h/token\"\n", "fcm.token_url"),
        ("api_base = \"https://h/?q\"\n", "fcm.api_base"),
        ("api_base = \"http://example.org\"\n", "fcm.api_base"),
        // test-only keys: a loopback host only, so the access token cannot go elsewhere
        ("api_base = \"https://fcm.example.org/\"\n", "fcm.api_base"),
        (
            "token_url = \"https://oauth2.example.org/token\"\n",
            "fcm.token_url",
        ),
    ] {
        let e = with_fcm(&dir, &sa, extra).expect_err(extra);
        assert!(e.starts_with(key), "{e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_file_rules() {
    let dir = temp_dir();
    // over 64 KiB
    let mut big = service_account_json(PROJECT);
    big.insert_str(1, &format!("\"pad\":\"{}\",", "x".repeat(70 * 1024)));
    assert!(
        with_fcm(&dir, &big, "")
            .expect_err("big")
            .contains("larger than 65536")
    );
    // unknown fields are fine (Google adds fields)
    let mut extra = service_account_json(PROJECT);
    extra.insert_str(1, "\"new_google_field\":{\"a\":1},");
    assert!(with_fcm(&dir, &extra, "").is_ok());
    // a key that is not RSA PKCS#8
    let bad = service_account_json(PROJECT).replace(
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----",
    );
    let e = with_fcm(&dir, &bad, "").expect_err("pkcs1 header");
    assert!(e.contains("private_key"), "{e}");
    // a project id that would not fit a URL
    let e = with_fcm(&dir, &service_account_json("a/b?c"), "").expect_err("pid");
    assert!(e.contains("project_id"), "{e}");
    // the file missing
    std::fs::remove_file(dir.join("sa.json")).ok();
    let text = format!(
        "listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n",
        serde_json::json!(dir.join("missing.json").to_str().expect("utf8"))
    );
    let e = Config::from_toml(&text).expect_err("missing").to_string();
    assert!(e.contains("service account file"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A configuration with these `[apns]` lines. No error holds an id, the key or the path.
fn with_apns(lines: &str) -> Result<Config, String> {
    let text = format!("listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n{lines}");
    Config::from_toml(&text).map_err(|e| {
        let (s, d) = (e.to_string(), format!("{e:?}"));
        for leak in [SECRET, TEAM_ID, KEY_ID, "PATHMARK", "MIG", "MII", "PRIVATE"] {
            assert!(!s.contains(leak) && !d.contains(leak), "{leak}");
        }
        s
    })
}

fn apns(team: &str, extra: &str, key_file: &std::path::Path, key_id: &str) -> String {
    format!(
        "[apns]\nteam_id = \"{team}\"\n{extra}[apns.production]\nkey_file = {}\nkey_id = \"{key_id}\"\n",
        serde_json::json!(key_file.to_str().expect("utf8"))
    )
}

#[test]
fn an_apple_table_is_accepted_and_its_debug_hides_secrets() {
    let dir = temp_dir();
    let key = dir.join("PATHMARK.p8");
    std::fs::write(&key, &apple_key(0).0).expect("write");
    let c = with_apns(&apns(TEAM_ID, "", &key, KEY_ID)).expect("valid");
    let a = c.apns.as_ref().expect("apns");
    assert_eq!((a.topic.as_str(), a.content), (TOPIC, Content::Full));
    assert_eq!(a.environments(), "production");
    let production = a.production.as_ref().expect("production");
    assert_eq!(production.api_base, APPLE_PRODUCTION);
    assert_eq!(APPLE_PRODUCTION, "https://api.push.apple.com");
    assert_eq!(APPLE_SANDBOX, "https://api.sandbox.push.apple.com");
    assert!(a.sandbox.is_none());
    let d = format!("{c:?}{a:?}{production:?}");
    for leak in [TEAM_ID, KEY_ID, "PATHMARK", "MIG"] {
        assert!(!d.contains(leak), "{d}");
    }
    assert!(d.contains(TOPIC));
    // the same file for both, as an older key allows
    let both = format!(
        "{}[apns.sandbox]\nkey_file = {}\nkey_id = \"{SANDBOX_KEY_ID}\"\n",
        apns(
            TEAM_ID,
            "topic = \"org.example.app\"\ncontent = \"id-only\"\n",
            &key,
            KEY_ID
        ),
        serde_json::json!(key.to_str().expect("utf8"))
    );
    let a = with_apns(&both).expect("valid").apns.expect("apns");
    assert_eq!(a.environments(), "production, sandbox");
    assert_eq!(
        (a.topic.as_str(), a.content),
        ("org.example.app", Content::IdOnly)
    );
    assert_eq!(a.sandbox.expect("sandbox").api_base, APPLE_SANDBOX);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apple_ids_topics_and_addresses() {
    let dir = temp_dir();
    let key = dir.join("PATHMARK.p8");
    std::fs::write(&key, &apple_key(0).0).expect("write");
    let refused = |text: String, starts: &str| {
        let e = with_apns(&text).expect_err(starts);
        assert!(e.starts_with(starts), "{e}");
    };
    for id in [
        "",
        "ABCDE1234",
        "ABCDE123456",
        "abcde12345",
        "ABCDE-2345",
        "ABCDE1234É",
    ] {
        refused(apns(id, "", &key, KEY_ID), "[apns] team_id");
        refused(apns(TEAM_ID, "", &key, id), "[apns.production] key_id");
    }
    for topic in [
        "",
        "org example",
        "org.example_app",
        "org.example.app.voip",
        "org.example.app.sandbox",
        &"a".repeat(156),
    ] {
        let extra = format!("topic = \"{topic}\"\n");
        refused(apns(TEAM_ID, &extra, &key, KEY_ID), "[apns] topic");
    }
    let longest = format!("topic = \"{}\"\n", "a".repeat(155));
    assert!(with_apns(&apns(TEAM_ID, &longest, &key, KEY_ID)).is_ok());
    // neither environment
    refused(format!("[apns]\nteam_id = \"{TEAM_ID}\"\n"), "[apns]");
    // only a test's own address, never another host for the key and the texts
    for base in [
        "https://api.push.example.org",
        "http://10.0.0.1",
        "https://u:p@localhost",
    ] {
        let text = format!("{}api_base = \"{base}\"\n", apns(TEAM_ID, "", &key, KEY_ID));
        refused(text, "[apns.production] api_base");
    }
    for unknown in ["bundle = \"x\"\n", "content = \"none\"\n"] {
        assert!(with_apns(&apns(TEAM_ID, unknown, &key, KEY_ID)).is_err());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_apple_key_file_that_cannot_be_used() {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair};
    let dir = temp_dir();
    let file = dir.join("PATHMARK.p8");
    let p384 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &SystemRandom::new())
        .expect("p384");
    let good = &apple_key(0).0;
    for (what, text, says) in [
        ("P-384", pem("PRIVATE KEY", p384.as_ref()), "P-256"),
        ("RSA", test_key().0.clone(), "P-256"),
        ("a certificate", pem("CERTIFICATE", b"not one"), "PEM"),
        ("SEC1", good.replace("PRIVATE KEY", "EC PRIVATE KEY"), "PEM"),
        ("cut", good[..good.len() / 2].to_string(), "PEM"),
        ("empty", String::new(), "PEM"),
        (
            "too large",
            format!("{}{good}", " ".repeat(70_000)),
            "larger",
        ),
    ] {
        std::fs::write(&file, text).expect("write");
        let e = with_apns(&apns(TEAM_ID, "", &file, KEY_ID)).expect_err(what);
        assert!(e.starts_with("[apns.production] key_file: "), "{what}: {e}");
        assert!(e.contains(says), "{what}: {e}");
    }
    for (path, says) in [
        (dir.join("PATHMARK-missing.p8"), "no such file"),
        (dir.clone(), "not a regular file"),
    ] {
        let e = with_apns(&apns(TEAM_ID, "", &path, KEY_ID)).expect_err(says);
        // opening a directory fails on Windows before its kind is seen
        assert!(e.contains(says) || cfg!(windows), "{e}");
        assert!(!e.contains(path.to_str().expect("utf8")), "{e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
