//! The own profile and avatar (`Account.profile`, `check_profile`,
//! `save_profile`, `set_avatar`, `reset_avatar`) against the mock server of
//! `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, AccountNotice, CredentialFactor, FfiError, FieldError, FieldState, FileToSend,
    OwnProfile, PresenceStatus, ProfileCheck, ProfileEdits, Refusal, Rustket, StatusClear,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, fixture};
use support::{block_on_foreign, proxied};

const UPDATE: &str = "/api/v1/users.updateOwnBasicInfo";
const SET_AVATAR: &str = "/api/v1/users.setAvatar";
const RESET_AVATAR: &str = "/api/v1/users.resetAvatar";
const SET_STATUS: &str = "/api/v1/users.setStatus";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

struct Setup {
    mock: MockRc,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    /// The own record `/me` answered, as the server holds it.
    me: Arc<Mutex<Value>>,
    /// The answers `users.updateOwnBasicInfo` gets in turn; after them the
    /// own record with the body's fields over it.
    answers: Arc<Mutex<Vec<Reply>>>,
    /// Where the test's files go.
    files: PathBuf,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// A signed-in account on a mock whose `/me` is the fixture's alice
/// (password, one verified address) with `extra` over it; `prepare` runs
/// before the sign-in. `None` when a proxy hides the mock.
fn setup(name: &str, extra: Value, prepare: impl FnOnce(&MockRc)) -> Option<Setup> {
    if proxied() {
        return None;
    }
    let mock = MockRc::start();
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        me[k] = v.clone();
    }
    mock.route("GET", "/api/v1/me", Reply::json(200, me.clone()));
    let me = Arc::new(Mutex::new(me));
    let answers: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let (a, m) = (answers.clone(), me.clone());
    mock.route_fn("POST", UPDATE, move |r| {
        let mut a = a.lock().unwrap();
        if !a.is_empty() {
            return a.remove(0);
        }
        let mut me = m.lock().unwrap();
        for (k, v) in r.json()["data"].as_object().unwrap() {
            me[k] = v.clone();
        }
        Reply::json(200, json!({"user": me.clone(), "success": true}))
    });
    mock.route("POST", SET_AVATAR, ok());
    mock.route("POST", RESET_AVATAR, ok());
    mock.route("POST", SET_STATUS, ok());
    prepare(&mock);
    let (rk, account, dirs) = account_on(&mock, name);
    let files = PathBuf::from(&dirs.config_dir)
        .parent()
        .unwrap()
        .join("files");
    std::fs::create_dir_all(&files).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Some(Setup {
        mock,
        rk,
        account,
        rec,
        me,
        answers,
        files,
    })
}

impl Setup {
    fn answer_next(&self, reply: Reply) {
        self.answers.lock().unwrap().push(reply);
    }

    fn profile(&self) -> OwnProfile {
        let a = self.account.clone();
        block_on_foreign(async move { a.profile().await }).unwrap()
    }

    fn check(&self, edits: ProfileEdits) -> ProfileCheck {
        self.account.check_profile(edits).unwrap()
    }

    fn save(&self, edits: ProfileEdits) -> Result<OwnProfile, FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.save_profile(edits).await })
    }

    fn set_avatar(&self, file: FileToSend) -> Result<(), FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.set_avatar(file).await })
    }

    fn reset_avatar(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.reset_avatar().await })
    }

    /// The bodies of the saves so far.
    fn saves(&self) -> Vec<Value> {
        self.mock
            .requests_to("POST", UPDATE)
            .iter()
            .map(|r| r.json()["data"].clone())
            .collect()
    }

    fn avatar_requests(&self) -> usize {
        self.mock.requests_to("POST", SET_AVATAR).len()
            + self.mock.requests_to("POST", RESET_AVATAR).len()
    }

    /// A file of `len` bytes named `name` in the test's directory.
    fn file(&self, name: &str, len: usize) -> String {
        let path = self.files.join(name);
        std::fs::write(&path, vec![b'p'; len]).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// The `AvatarChanged` notices so far.
    fn avatar_notices(&self) -> usize {
        self.rec
            .seen
            .lock()
            .unwrap()
            .notices
            .iter()
            .filter(|n| matches!(n, AccountNotice::AvatarChanged { .. }))
            .count()
    }

    fn logout(&self) {
        let a = self.account.clone();
        block_on_foreign(async move { a.logout(false).await }).unwrap();
    }

    fn suspend(&self) {
        let rk = self.rk.clone();
        block_on_foreign(async move { rk.suspend().await }).unwrap();
    }
}

fn edits(name: Option<&str>, nickname: Option<&str>, bio: Option<&str>) -> ProfileEdits {
    ProfileEdits {
        name: name.map(str::to_owned),
        nickname: nickname.map(str::to_owned),
        bio: bio.map(str::to_owned),
    }
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn long_address() -> String {
    format!("{}@x.io", "a".repeat(300))
}

fn png(path: String) -> FileToSend {
    FileToSend {
        path,
        name: "me.png".into(),
        mime: Some("image/png".into()),
        width: None,
        height: None,
    }
}

/// The own record and the server's settings as `profile()` shows them.
#[test]
fn profile_reads_the_own_record_and_settings() {
    let Some(s) = setup(
        "profile-read",
        json!({"name": "Alice  Liddell", "nickname": "Al", "bio": "Line one\n\n\nLine two"}),
        |m| {
            m.set_setting("FileUpload_MaxFileSize", json!(5000));
        },
    ) else {
        return;
    };
    let p = s.profile();
    assert!(p.can_send);
    assert_eq!(p.name.value, "Alice Liddell");
    assert_eq!(p.name.state, FieldState::Editable);
    assert_eq!(p.name.max_chars, None);
    assert_eq!(p.nickname.value, "Al");
    assert_eq!(p.nickname.max_chars, Some(120));
    assert_eq!(p.bio.value, "Line one\n\nLine two");
    assert_eq!(p.bio.max_chars, Some(260));
    assert_eq!(p.username.as_deref(), Some("alice"));
    let email = p.email.unwrap();
    assert_eq!(email.address, "alice@rustket.local");
    assert!(email.verified);
    assert!(p.avatar.change);
    assert_eq!(p.avatar.max_bytes, 5000);
    assert_eq!(p.credentials.email, FieldState::Editable);
    assert_eq!(p.credentials.password, FieldState::Editable);
    assert_eq!(p.credentials.factor, CredentialFactor::Password);

    // Settings that lock fields; no password on this server; two-factor off;
    // no size limit; an address and a user name over 255 bytes are left out.
    let Some(s) = setup(
        "profile-read-locked",
        json!({"services": {}, "email": long_address(), "username": "u".repeat(256),
               "emails": [{"address": long_address(), "verified": true}]}),
        |m| {
            m.set_setting("Accounts_AllowRealNameChange", json!(false));
            m.set_setting("Accounts_AllowEmailChange", json!(false));
            m.set_setting("Accounts_AllowUserAvatarChange", json!(false));
            m.set_setting("Accounts_TwoFactorAuthentication_Enabled", json!(false));
            m.set_setting("FileUpload_MaxFileSize", json!(-1));
        },
    ) else {
        return;
    };
    let p = s.profile();
    assert_eq!(p.name.state, FieldState::Locked);
    assert_eq!(p.nickname.state, FieldState::Editable);
    assert_eq!(p.email, None);
    assert_eq!(p.username, None);
    assert!(!p.avatar.change);
    assert_eq!(p.avatar.max_bytes, 16 * 1024 * 1024);
    assert_eq!(p.credentials.email, FieldState::Locked);
    assert_eq!(p.credentials.password, FieldState::Locked);
    assert_eq!(p.credentials.factor, CredentialFactor::None);

    let Some(s) = setup("profile-read-off", json!({}), |m| {
        m.set_setting("Accounts_AllowUserProfileChange", json!(false));
    }) else {
        return;
    };
    let p = s.profile();
    for f in [&p.name, &p.nickname, &p.bio] {
        assert_eq!(f.state, FieldState::Locked);
    }
    assert_eq!(p.credentials.password, FieldState::Locked);
}

/// A field longer than this version keeps or sends is `Cut`: shown bounded
/// and never sent back, also when the host passes the shown value back; a
/// change of it is refused.
#[test]
fn a_cut_field_is_cut_and_never_sent() {
    let Some(s) = setup(
        "profile-cut",
        json!({"nickname": "n".repeat(400), "bio": "b".repeat(300)}),
        |_| {},
    ) else {
        return;
    };
    let p = s.profile();
    assert_eq!(p.nickname.state, FieldState::Cut);
    assert_eq!(p.bio.state, FieldState::Cut);
    assert!(p.nickname.value.chars().count() <= 120);
    assert!(p.nickname.value.ends_with('…'));
    assert!(p.bio.value.chars().count() <= 260);
    let back = edits(
        Some(" Alice B "),
        Some(&p.nickname.value),
        Some(&p.bio.value),
    );
    assert_eq!(
        s.check(back.clone()),
        ProfileCheck {
            name: None,
            nickname: None,
            bio: None,
            changes: true
        }
    );
    s.save(back).unwrap();
    assert_eq!(s.saves(), [json!({"name": "Alice B"})]);
    let changed = edits(None, Some("short"), Some("new bio"));
    assert_eq!(
        s.check(changed.clone()),
        ProfileCheck {
            name: None,
            nickname: Some(FieldError::Locked),
            bio: Some(FieldError::Locked),
            changes: false
        }
    );
    assert!(matches!(
        s.save(changed),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(s.saves().len(), 1);
}

/// `check_profile` reports each field's error by the core's rules, and
/// whether a save would send something.
#[test]
fn check_profile_reports_each_field() {
    let Some(s) = setup("profile-check", json!({}), |_| {}) else {
        return;
    };
    assert_eq!(
        s.check(ProfileEdits::default()),
        ProfileCheck {
            name: None,
            nickname: None,
            bio: None,
            changes: false
        }
    );
    assert_eq!(
        s.check(edits(
            Some("  "),
            Some(&"n".repeat(121)),
            Some(&"b".repeat(261))
        )),
        ProfileCheck {
            name: Some(FieldError::Required),
            nickname: Some(FieldError::TooLong { max: 120 }),
            bio: Some(FieldError::TooLong { max: 260 }),
            changes: true
        }
    );
    assert_eq!(
        s.check(edits(Some("A/B"), Some(&"n".repeat(120)), None))
            .name,
        Some(FieldError::NameChars)
    );
    let fine = s.check(edits(Some("Alice"), Some(&"n".repeat(120)), Some("")));
    assert_eq!(
        fine,
        ProfileCheck {
            name: None,
            nickname: None,
            bio: None,
            changes: true
        }
    );
    // The stored name passed back is untouched.
    assert!(!s.check(edits(Some(" Alice "), None, None)).changes);

    let Some(s) = setup("profile-check-locked", json!({}), |m| {
        m.set_setting("Accounts_AllowRealNameChange", json!(false));
    }) else {
        return;
    };
    let c = s.check(edits(Some("Bob"), Some("nick"), None));
    assert_eq!(c.name, Some(FieldError::Locked));
    assert_eq!(c.nickname, None);
    assert!(matches!(
        s.save(edits(Some("Bob"), Some("nick"), None)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(s.saves().is_empty());
    let a = s.account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    assert_eq!(
        s.account.check_profile(ProfileEdits::default()),
        Err(FfiError::NotSignedIn)
    );
}

/// A save sends the changed fields only, trimmed, in one request, and
/// answers the new profile.
#[test]
fn save_sends_only_changed_fields_once() {
    let Some(s) = setup("profile-save", json!({"nickname": "Al"}), |_| {}) else {
        return;
    };
    let p = s
        .save(edits(Some("Alice"), Some("  Ally "), Some("Hello\nthere")))
        .unwrap();
    assert_eq!(
        s.saves(),
        [json!({"nickname": "Ally", "bio": "Hello\nthere"})]
    );
    assert_eq!(p.nickname.value, "Ally");
    assert_eq!(p.bio.value, "Hello\nthere");
    assert_eq!(p.name.value, "Alice");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.saves().len(), 1);
    // An empty nickname clears it.
    s.save(edits(None, Some(""), None)).unwrap();
    assert_eq!(s.saves()[1], json!({"nickname": ""}));
}

/// Nothing to change sends nothing and answers the current profile.
#[test]
fn save_without_changes_sends_nothing() {
    let Some(s) = setup("profile-nothing", json!({"nickname": "Al"}), |_| {}) else {
        return;
    };
    let before = s.profile();
    assert_eq!(s.save(ProfileEdits::default()), Ok(before.clone()));
    assert_eq!(
        s.save(edits(Some("Alice "), Some("Al"), Some(""))),
        Ok(before)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.saves().is_empty());
}

/// When a save answers, the state already shows the new name, and
/// `check_profile` reads the saved values.
#[test]
fn save_applies_the_answer_before_replying() {
    let Some(s) = setup("profile-published", json!({}), |_| {}) else {
        return;
    };
    // The publish follows the answer within microseconds when the order is
    // broken: each check catches it only sometimes, so it runs 20 times.
    for i in 0..20 {
        let name = format!("Alice {i}");
        let p = s.save(edits(Some(&name), None, None)).unwrap();
        assert_eq!(p.name.value, name);
        assert_eq!(
            s.account.state().me.unwrap().name.as_deref(),
            Some(name.as_str())
        );
        assert!(!s.check(edits(Some(&name), None, None)).changes);
    }
    assert_eq!(s.saves().len(), 20);
}

/// A rate-limited save says how long to wait and applies nothing; so does
/// any other error.
#[test]
fn rate_limited_save_says_how_long() {
    let Some(s) = setup("profile-limited", json!({}), |_| {}) else {
        return;
    };
    let before = s.profile();
    s.answer_next(Reply::rate_limited(30_000));
    match s.save(edits(Some("Other"), None, None)) {
        Err(FfiError::RateLimited {
            retry_after_ms: Some(ms),
        }) => assert!((25_000..=31_000).contains(&ms), "{ms}"),
        other => panic!("{other:?}"),
    }
    s.answer_next(Reply::json(500, json!({"success": false})));
    assert!(matches!(
        s.save(edits(Some("Other"), None, None)),
        Err(FfiError::Server { .. })
    ));
    s.answer_next(Reply::json(
        400,
        json!({"success": false, "error": "Nickname size exceeds 120 characters [error-nickname-size-exceeded]",
               "errorType": "error-nickname-size-exceeded"}),
    ));
    assert_eq!(
        s.save(edits(None, Some("x"), None)),
        Err(refused(Refusal::Other))
    );
    assert_eq!(s.saves().len(), 3);
    assert_eq!(s.profile(), before);
    assert_eq!(s.account.state().me.unwrap().name.as_deref(), Some("Alice"));
}

/// The file's checks run before anything of it is read: a file over the
/// limit, an empty one, something else than a regular file, a relative path
/// are refused with nothing sent.
#[test]
fn avatar_checks_size_before_reading() {
    let Some(s) = setup("avatar-size", json!({}), |m| {
        m.set_setting("FileUpload_MaxFileSize", json!(1000));
    }) else {
        return;
    };
    assert_eq!(
        s.set_avatar(png(s.file("big.png", 1001))),
        Err(refused(Refusal::FileTooLarge))
    );
    assert_eq!(
        s.set_avatar(png(s.file("empty.png", 0))),
        Err(refused(Refusal::FileEmpty))
    );
    let dir = s.files.to_string_lossy().into_owned();
    assert!(matches!(
        s.set_avatar(png(dir)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        s.set_avatar(png("me.png".into())),
        Err(FfiError::InvalidArgument { .. })
    ));
    // Size before type: an empty file of another type is empty.
    assert_eq!(
        s.set_avatar(FileToSend {
            path: s.file("empty.txt", 0),
            name: String::new(),
            mime: None,
            width: None,
            height: None,
        }),
        Err(refused(Refusal::FileEmpty))
    );
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_requests(), 0);
    assert_eq!(s.set_avatar(png(s.file("fits.png", 1000))), Ok(()));
    assert_eq!(s.avatar_requests(), 1);
}

/// Only png, jpeg, gif and webp go: by `mime`, else by the name's
/// extension.
#[test]
fn avatar_refuses_other_types() {
    let Some(s) = setup("avatar-types", json!({}), |_| {}) else {
        return;
    };
    let file = |name: &str, mime: Option<&str>| FileToSend {
        path: s.file(name, 10),
        name: String::new(),
        mime: mime.map(str::to_owned),
        width: None,
        height: None,
    };
    for f in [
        file("a.svg", None),
        file("b.bmp", None),
        file("c.png", Some("image/svg+xml")),
        file("d", None),
        file("e.txt", Some("text/plain")),
    ] {
        assert_eq!(s.set_avatar(f), Err(refused(Refusal::FileTypeNotAllowed)));
    }
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_requests(), 0);
    assert_eq!(s.set_avatar(file("f.webp", None)), Ok(()));
    assert_eq!(s.set_avatar(file("g.txt", Some("image/jpeg"))), Ok(()));
    let bodies: Vec<String> = s
        .mock
        .requests_to("POST", SET_AVATAR)
        .into_iter()
        .map(|r| r.body.to_ascii_lowercase())
        .collect();
    assert!(
        bodies[0].contains("content-type: image/webp"),
        "{}",
        bodies[0]
    );
    assert!(
        bodies[1].contains("content-type: image/jpeg"),
        "{}",
        bodies[1]
    );
}

/// A new avatar is sent as the `image` part, and its success raises
/// `AvatarChanged` for the own user.
#[test]
fn avatar_success_raises_avatar_changed() {
    let Some(s) = setup("avatar-ok", json!({}), |_| {}) else {
        return;
    };
    let path = s.files.join("pic.png");
    std::fs::write(&path, b"PNG-CONTENT-1234").unwrap();
    assert_eq!(
        s.set_avatar(FileToSend {
            path: path.to_string_lossy().into_owned(),
            name: "my-picture.png".into(),
            mime: None,
            width: None,
            height: None,
        }),
        Ok(())
    );
    let reqs = s.mock.requests_to("POST", SET_AVATAR);
    assert_eq!(reqs.len(), 1);
    let body = &reqs[0].body;
    assert!(body.contains("name=\"image\""), "{body}");
    assert!(body.contains("filename=\"my-picture.png\""), "{body}");
    assert!(
        body.to_ascii_lowercase()
            .contains("content-type: image/png"),
        "{body}"
    );
    assert!(body.contains("PNG-CONTENT-1234"), "{body}");
    let uid = s.me.lock().unwrap()["_id"].as_str().unwrap().to_owned();
    s.rec.wait("AvatarChanged", |seen| {
        seen.notices
            .iter()
            .find(|n| {
                matches!(n, AccountNotice::AvatarChanged { username, user_id, rid, discussions }
                    if username.as_deref() == Some("alice")
                        && user_id.as_deref() == Some(uid.as_str())
                        && rid.is_none()
                        && discussions.is_empty())
            })
            .cloned()
    });
}

/// `reset_avatar` sends the own id and raises `AvatarChanged`.
#[test]
fn reset_avatar_sends_the_own_id() {
    let Some(s) = setup("avatar-reset", json!({}), |_| {}) else {
        return;
    };
    assert_eq!(s.reset_avatar(), Ok(()));
    let uid = s.me.lock().unwrap()["_id"].as_str().unwrap().to_owned();
    assert_eq!(
        s.mock
            .requests_to("POST", RESET_AVATAR)
            .iter()
            .map(|r| r.json())
            .collect::<Vec<_>>(),
        [json!({"userId": uid})]
    );
    s.rec.wait("AvatarChanged", |seen| {
        seen.notices
            .iter()
            .find(|n| matches!(n, AccountNotice::AvatarChanged { user_id, .. } if user_id.as_deref() == Some(uid.as_str())))
            .cloned()
    });
    s.mock.route(
        "POST",
        RESET_AVATAR,
        Reply::json(500, json!({"success": false})),
    );
    assert!(matches!(s.reset_avatar(), Err(FfiError::Server { .. })));
}

/// Without `Accounts_AllowUserAvatarChange` both avatar calls are refused
/// before anything else is looked at.
#[test]
fn avatar_refused_without_the_setting() {
    let Some(s) = setup("avatar-off", json!({}), |m| {
        m.set_setting("Accounts_AllowUserAvatarChange", json!(false));
    }) else {
        return;
    };
    assert!(!s.profile().avatar.change);
    assert_eq!(
        s.set_avatar(png("not-even-absolute".into())),
        Err(refused(Refusal::NotAllowed))
    );
    assert_eq!(
        s.set_avatar(png(s.file("ok.png", 10))),
        Err(refused(Refusal::NotAllowed))
    );
    assert_eq!(s.reset_avatar(), Err(refused(Refusal::NotAllowed)));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_requests(), 0);
}

/// The profile's writes wait in the same queue as the status writes: a save
/// and an avatar behind a held status write go out after it, in order.
#[test]
fn profile_writes_share_the_status_queue() {
    let gate = Gate::new();
    let held = ok().held(&gate);
    let Some(s) = setup("profile-queue", json!({}), move |m| {
        let first = std::sync::atomic::AtomicBool::new(true);
        m.route_fn("POST", SET_STATUS, move |_| {
            if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                held.clone()
            } else {
                ok()
            }
        });
    }) else {
        return;
    };
    let a = s.account.clone();
    let status = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));
    let a = s.account.clone();
    let save = begun(async move { a.save_profile(edits(None, Some("Queued"), None)).await });
    let (a, path) = (s.account.clone(), s.file("q.png", 10));
    let avatar = begun(async move { a.set_avatar(png(path)).await });
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.saves().is_empty(), "a save went out early");
    assert_eq!(s.avatar_requests(), 0, "an avatar went out early");
    gate.open();
    assert_eq!(join_within(status), Ok(()));
    assert_eq!(join_within(save).unwrap().nickname.value, "Queued");
    assert_eq!(join_within(avatar), Ok(()));
    let save_at = s.mock.requests_to("POST", UPDATE)[0].at;
    let avatar_at = s.mock.requests_to("POST", SET_AVATAR)[0].at;
    assert!(save_at <= avatar_at);
}

/// While suspended nothing is sent: a save and both avatar calls are
/// `NotConnected`, `can_send` is false; a sign-out answers a waiting one
/// `NotSignedIn`.
#[test]
fn profile_writes_wait_for_a_connection() {
    let Some(s) = setup("profile-suspended", json!({}), |_| {}) else {
        return;
    };
    s.suspend();
    assert!(!s.profile().can_send);
    assert_eq!(
        s.save(edits(None, Some("Asleep"), None)),
        Err(FfiError::NotConnected)
    );
    assert_eq!(
        s.set_avatar(png(s.file("s.png", 10))),
        Err(FfiError::NotConnected)
    );
    assert_eq!(s.reset_avatar(), Err(FfiError::NotConnected));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.saves().is_empty());
    assert_eq!(s.avatar_requests(), 0);
    s.rk.resume();
    wait_until("can_send again", || s.profile().can_send);
    let a = s.account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    assert_eq!(
        s.save(edits(None, Some("Gone"), None)),
        Err(FfiError::NotSignedIn)
    );
    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.profile().await }),
        Err(FfiError::NotSignedIn)
    );
}

/// No value of the profile, path or file name reaches an error text or a
/// log line.
#[test]
fn no_profile_value_in_errors_or_logs() {
    const NAME: &str = "name-mark-4c1e";
    const NICK: &str = "nick-mark-77b0";
    const FILE: &str = "file-mark-a90d";
    const SERVER: &str = "server-mark-3f2a";
    let logs = logs();
    let Some(s) = setup("profile-logs", json!({}), |_| {}) else {
        return;
    };
    let refusal = Reply::json(
        400,
        json!({"success": false, "error": format!("{SERVER} {NAME} {NICK}"),
               "errorType": format!("{SERVER}-type")}),
    );
    let mut errors = Vec::new();
    errors.push(
        s.save(edits(Some(&format!("{NAME}/")), None, None))
            .unwrap_err(),
    );
    s.answer_next(refusal.clone());
    errors.push(s.save(edits(Some(NAME), Some(NICK), None)).unwrap_err());
    s.answer_next(Reply::json(500, json!({"success": false, "error": SERVER})));
    errors.push(s.save(edits(Some(NAME), None, None)).unwrap_err());
    s.mock.route("POST", SET_AVATAR, refusal);
    errors.push(
        s.set_avatar(png(s.file(&format!("{FILE}.png"), 10)))
            .unwrap_err(),
    );
    errors.push(
        s.set_avatar(png(format!("{}/{FILE}-missing.png", s.files.display())))
            .unwrap_err(),
    );
    errors.push(
        s.set_avatar(FileToSend {
            path: s.file(&format!("{FILE}.svg"), 10),
            name: format!("{FILE}.svg"),
            mime: None,
            width: None,
            height: None,
        })
        .unwrap_err(),
    );
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_notices(), 0, "AvatarChanged after a failure");
    for e in &errors {
        for text in [format!("{e}"), format!("{e:?}")] {
            for secret in [NAME, NICK, FILE, SERVER] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }
    wait_log(&logs, &s.account.server_id(), "a profile save failed");
    wait_log(&logs, &s.account.server_id(), "an avatar write failed");
    for out in logs.flushed() {
        for secret in [NAME, NICK, FILE, SERVER] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// The nickname's and the bio's limits count UTF-16 code units of the
/// trimmed text, as the server does: 61 emoji (122 units) are too long
/// and nothing is sent; exactly the limit passes; white space around a text
/// does not count.
#[test]
fn limits_count_utf16_units_of_the_trimmed_text() {
    let Some(s) = setup("profile-utf16", json!({}), |_| {}) else {
        return;
    };
    let emoji = |n: usize| "😀".repeat(n);
    let c = s.check(edits(None, Some(&emoji(61)), Some(&emoji(131))));
    assert_eq!(c.nickname, Some(FieldError::TooLong { max: 120 }));
    assert_eq!(c.bio, Some(FieldError::TooLong { max: 260 }));
    assert!(matches!(
        s.save(edits(None, Some(&emoji(61)), None)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        s.save(edits(None, None, Some(&emoji(131)))),
        Err(FfiError::InvalidArgument { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.saves().is_empty());
    let exact = edits(None, Some(&emoji(60)), Some(&"é".repeat(260)));
    assert_eq!(
        s.check(exact.clone()),
        ProfileCheck {
            name: None,
            nickname: None,
            bio: None,
            changes: true
        }
    );
    s.save(exact).unwrap();
    assert_eq!(
        s.saves(),
        [json!({"nickname": emoji(60), "bio": "é".repeat(260)})]
    );
    let padded = format!("  {}  ", "n".repeat(120));
    let bio = format!("\n{}\n", "b".repeat(260));
    let c = s.check(edits(None, Some(&padded), Some(&bio)));
    assert_eq!((c.nickname, c.bio), (None, None));
    s.save(edits(None, Some(&padded), Some(&bio))).unwrap();
    assert_eq!(
        s.saves()[1],
        json!({"nickname": "n".repeat(120), "bio": "b".repeat(260)})
    );
}

/// The facade reads at most 16 MiB of an avatar, whatever the server
/// allows: a larger file is `FileTooLarge` without being read.
#[test]
fn avatar_is_capped_at_16_mib() {
    let Some(s) = setup("avatar-cap", json!({}), |m| {
        m.set_setting("FileUpload_MaxFileSize", json!(100 * 1024 * 1024));
    }) else {
        return;
    };
    assert_eq!(s.profile().avatar.max_bytes, 16 * 1024 * 1024);
    let path = s.files.join("huge.png");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(
        s.set_avatar(png(path.to_string_lossy().into_owned())),
        Err(refused(Refusal::FileTooLarge))
    );
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_requests(), 0);
}

/// Nothing of a file is read before it was looked at: a pipe is refused
/// (reading it would wait for a writer) and a sparse file of 10 GiB over a
/// limit of 1000 bytes is `FileTooLarge` at once.
#[cfg(unix)]
#[test]
fn avatar_file_is_looked_at_before_it_is_read() {
    let Some(s) = setup("avatar-look", json!({}), |m| {
        m.set_setting("FileUpload_MaxFileSize", json!(1000));
    }) else {
        return;
    };
    let pipe = s.files.join("pipe.png");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let a = s.account.clone();
    let path = pipe.to_string_lossy().into_owned();
    let call = begun(async move { a.set_avatar(png(path)).await });
    assert!(matches!(
        join_within(call),
        Err(FfiError::InvalidArgument { .. })
    ));
    let sparse = s.files.join("sparse.png");
    std::fs::File::create(&sparse)
        .unwrap()
        .set_len(10 * 1024 * 1024 * 1024)
        .unwrap();
    let a = s.account.clone();
    let path = sparse.to_string_lossy().into_owned();
    let call = begun(async move { a.set_avatar(png(path)).await });
    assert_eq!(join_within(call), Err(refused(Refusal::FileTooLarge)));
    assert_eq!(s.avatar_requests(), 0);
}

/// `check_profile` follows a change of the server's settings: once the
/// name may no longer change, a changed name is `Locked`.
#[test]
fn check_profile_follows_a_settings_change() {
    let Some(s) = setup("profile-settings", json!({}), |_| {}) else {
        return;
    };
    assert_eq!(s.check(edits(Some("Bob"), None, None)).name, None);
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Accounts_AllowRealNameChange", "value": false}]),
    );
    wait_until("the name locked", || {
        s.check(edits(Some("Bob"), None, None)).name == Some(FieldError::Locked)
    });
}

/// A sign-out answers the running and the waiting profile writes
/// `NotSignedIn`; an avatar that was waiting is never sent, also after the
/// running save's answer arrives.
#[test]
fn sign_out_answers_the_waiting_profile_writes() {
    let Some(s) = setup("profile-signout-queue", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    let me = s.me.lock().unwrap().clone();
    s.answer_next(Reply::json(200, json!({"user": me, "success": true})).held(&gate));
    let a = s.account.clone();
    let save = begun(async move { a.save_profile(edits(None, Some("Held"), None)).await });
    s.mock.wait_request(|r| r.is("POST", UPDATE));
    let (a, path) = (s.account.clone(), s.file("w.png", 10));
    let avatar = begun(async move { a.set_avatar(png(path)).await });
    let a = s.account.clone();
    let reset = begun(async move { a.reset_avatar().await });
    let a = s.account.clone();
    let again = begun(async move { a.save_profile(edits(None, Some("Next"), None)).await });
    s.logout();
    assert_eq!(join_within(save), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(avatar), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(reset), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(again), Err(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_requests(), 0);
    assert_eq!(s.saves().len(), 1);
    assert_eq!(s.avatar_notices(), 0);
}

/// A sign-out stops a running avatar write: its caller is answered
/// `NotSignedIn`, the upload in flight is dropped (the mock sees its
/// connection closed) and no `AvatarChanged` is raised.
#[test]
fn sign_out_stops_a_running_avatar_write() {
    let Some(s) = setup("avatar-signout", json!({}), |m| {
        m.route("POST", SET_AVATAR, Reply::hang());
    }) else {
        return;
    };
    let (a, path) = (s.account.clone(), s.file("r.png", 10));
    let avatar = begun(async move { a.set_avatar(png(path)).await });
    s.mock.wait_request(|r| r.is("POST", SET_AVATAR));
    s.logout();
    assert_eq!(join_within(avatar), Err(FfiError::NotSignedIn));
    wait_until("the upload dropped", || s.mock.abandoned() == 1);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.avatar_notices(), 0);
    assert_eq!(s.mock.requests_to("POST", SET_AVATAR).len(), 1);
}
