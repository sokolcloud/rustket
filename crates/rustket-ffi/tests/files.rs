//! `Account.download`: a file of the server written into the host's cache
//! directory, against the mock server of `support/mock_rc.rs`. The path and
//! its modes, hostile names, answers from the disk, `max_bytes`, progress,
//! every way out of a transfer (none leaves a part file), the limit of four
//! at once, the removal at a sign-out, a removal and the start's sweep.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rustket_ffi::{Account, DownloadedFile, FfiError, Refusal, SignedOutReason, TransferListener};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::proxied;
use support::rooms::*;

/// How long something that must not happen is waited for.
const WINDOW: Duration = Duration::from_millis(300);

fn download(
    account: &Arc<Account>,
    url: String,
    name: Option<&str>,
    max_bytes: Option<u64>,
    listener: Option<Arc<dyn TransferListener>>,
) -> Result<DownloadedFile, FfiError> {
    let (a, name) = (account.clone(), name.map(str::to_owned));
    call("download", async move {
        a.download(url, name, max_bytes, listener).await
    })
}

/// A download on a foreign executor of its own; sending on the returned
/// channel drops its future (a Kotlin cancellation).
fn started(
    account: &Arc<Account>,
    url: String,
    name: Option<&str>,
    listener: Option<Arc<dyn TransferListener>>,
) -> (
    tokio::sync::oneshot::Sender<()>,
    std::thread::JoinHandle<Option<Result<DownloadedFile, FfiError>>>,
) {
    let (a, name) = (account.clone(), name.map(str::to_owned));
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = a.download(url, name, None, listener) => Some(r),
                    Ok(()) = cancelled => None,
                }
            })
    });
    (cancel, thread)
}

fn downloads_dir(s: &Setup) -> PathBuf {
    Path::new(&s.rk.dirs().cache_dir).join("downloads")
}

/// Every file under `dir`, relative to it (none when it is missing).
fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().unwrap().is_dir() {
            out.extend(files(&e.path()).into_iter().map(|f| format!("{name}/{f}")));
        } else {
            out.push(name);
        }
    }
    out.sort();
    out
}

fn part_files(dir: &Path) -> Vec<String> {
    files(dir)
        .into_iter()
        .filter(|f| f.rsplit('/').next().unwrap().starts_with(".part-"))
        .collect()
}

/// Records the progress reports; with `fail`, every report fails.
#[derive(Default)]
struct Progress {
    calls: Mutex<Vec<(u64, Option<u64>)>>,
    changed: Condvar,
    fail: bool,
}

impl Progress {
    fn new(fail: bool) -> Arc<Self> {
        Arc::new(Self {
            fail,
            ..Self::default()
        })
    }

    fn calls(&self) -> Vec<(u64, Option<u64>)> {
        self.calls.lock().unwrap().clone()
    }

    fn wait(&self, what: &str, f: impl Fn(&[(u64, Option<u64>)]) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut calls = self.calls.lock().unwrap();
        while !f(&calls) {
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}: {calls:?}"));
            calls = self.changed.wait_timeout(calls, left).unwrap().0;
        }
    }
}

impl TransferListener for Progress {
    fn on_progress(&self, done: u64, total: Option<u64>) -> Result<(), FfiError> {
        self.calls.lock().unwrap().push((done, total));
        self.changed.notify_all();
        if self.fail {
            Err(FfiError::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn too_large() -> Result<DownloadedFile, FfiError> {
    Err(FfiError::Refused {
        refusal: Refusal::FileTooLarge,
    })
}

/// A file goes to `<cache>/downloads/<account>/<key>/<name>` with the
/// account's credentials (never the address's), private where the platform
/// has modes; the same call again answers from the disk without a request,
/// with the same type, and marks the file as used. Catches: a path outside
/// the layout, credentials of the address used, a second request, a type
/// lost on the second answer, modes left to the umask.
#[test]
fn a_file_is_written_privately_and_answered_from_the_disk() {
    if proxied() {
        return;
    }
    let s = setup("dl-write");
    s.mock.route(
        "GET",
        "/file-upload/f1/report.pdf",
        Reply::raw(200, "Application/PDF; charset=binary", "PDF-BYTES"),
    );
    let url = format!(
        "{}/file-upload/f1/report.pdf?rc_uid=evil&rc_token=evil-token",
        s.mock.url()
    );
    let first = download(&s.account, url.clone(), None, None, None).unwrap();
    assert_eq!(first.content_type.as_deref(), Some("application/pdf"));
    assert_eq!(first.size, 9);
    assert_eq!(std::fs::read(&first.path).unwrap(), b"PDF-BYTES");
    assert!(!format!("{first:?}").contains("report"), "{first:?}");
    let req = s
        .mock
        .wait_request(|r| r.is("GET", "/file-upload/f1/report.pdf"));
    assert_eq!(req.query, "");
    assert_eq!(req.header("x-user-id"), Some(UID));
    assert_eq!(req.header("x-auth-token"), Some(TOKEN));
    assert!(!req.header("cookie").unwrap_or_default().contains("evil"));

    let root = downloads_dir(&s);
    let path = Path::new(&first.path);
    assert_eq!(path.file_name().unwrap(), "report.pdf");
    let key = path.parent().unwrap();
    let account_dir = key.parent().unwrap();
    assert_eq!(account_dir.parent().unwrap(), root);
    assert_eq!(
        account_dir.file_name().unwrap().to_string_lossy(),
        s.account.server_id()
    );
    let key_name = key.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(key_name.len(), 64);
    assert!(key_name.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(part_files(&root).is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for dir in [&root, account_dir, key] {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
        assert_eq!(mode(path), 0o600);
        assert_eq!(mode(&key.join(".type")), 0o600);
    }

    // Marked as used when answered from the disk.
    let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let requests = s
        .mock
        .requests_to("GET", "/file-upload/f1/report.pdf")
        .len();
    let listener = Progress::new(false);
    // The name the address gives, passed: the same file.
    let again = download(
        &s.account,
        url,
        Some("report.pdf"),
        None,
        Some(listener.clone()),
    )
    .unwrap();
    assert_eq!(again, first);
    assert_eq!(listener.calls().last(), Some(&(9, Some(9))));
    let touched = std::fs::metadata(path).unwrap().modified().unwrap();
    assert!(touched > old + Duration::from_secs(24 * 3600));
    std::thread::sleep(WINDOW);
    assert_eq!(
        s.mock
            .requests_to("GET", "/file-upload/f1/report.pdf")
            .len(),
        requests,
        "a second request"
    );
    // Another name is another file.
    let other = download(
        &s.account,
        format!("{}/file-upload/f1/report.pdf", s.mock.url()),
        Some("copy.pdf"),
        None,
        None,
    )
    .unwrap();
    assert_ne!(other.path, first.path);
    assert!(other.path.ends_with("copy.pdf"));
}

/// Names a member can choose stay one file inside the key's directory:
/// separators, `..`, bidi controls, a long Cyrillic name (cut to 240 bytes
/// with its extension), an empty name (the address's). A name over 4 KiB is
/// refused before any request. Catches: a name that leaves the directory,
/// one longer than a file system takes, an empty file name.
#[test]
fn hostile_names_stay_inside() {
    if proxied() {
        return;
    }
    let s = setup("dl-names");
    s.mock.route(
        "GET",
        "/file-upload/f2/x%20y.bin",
        Reply::raw(200, "application/octet-stream", "X"),
    );
    let url = format!("{}/file-upload/f2/x%20y.bin", s.mock.url());
    let long = format!("{}.txt", "ж".repeat(300));
    for (name, expected) in [
        (Some("../../escape.sh"), "_.._escape.sh".to_owned()),
        (Some("a/b\\c"), "a_b_c".to_owned()),
        (Some("bill\u{202E}fdp.exe"), "billfdp.exe".to_owned()),
        (Some(".."), "download".to_owned()),
        (Some(long.as_str()), format!("{}.txt", "ж".repeat(118))),
        (Some(""), "x y.bin".to_owned()),
        (None, "x y.bin".to_owned()),
    ] {
        let f = download(&s.account, url.clone(), name, None, None).unwrap();
        let path = Path::new(&f.path);
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(file, expected, "{name:?}");
        assert!(file.len() <= 240);
        let account_dir = path.parent().unwrap().parent().unwrap();
        assert_eq!(account_dir.parent().unwrap(), downloads_dir(&s), "{name:?}");
        assert_eq!(std::fs::read(path).unwrap(), b"X");
    }
    let requests = s.mock.requests().len();
    let e = download(&s.account, url, Some(&"n".repeat(4097)), None, None).unwrap_err();
    assert!(matches!(e, FfiError::InvalidArgument { .. }), "{e:?}");
    std::thread::sleep(WINDOW);
    assert_eq!(s.mock.requests().len(), requests);
}

/// Another host, another route, an address with a password: refused
/// before any request, with no address in the error. Signed out:
/// `NotSignedIn`. Catches: an address rule of its own that lets a foreign
/// address through.
#[test]
fn foreign_addresses_are_refused() {
    if proxied() {
        return;
    }
    let s = setup("dl-foreign");
    let requests = s.mock.requests().len();
    for url in [
        "http://example.com/file-upload/f1/a.png?rc_token=secret-1".to_owned(),
        format!("{}/api/v1/me?rc_token=secret-1", s.mock.url()),
        format!("http://user:pw@127.0.0.1:{}/avatar/bob", s.mock.port()),
        "/file-upload/f1/a.png".to_owned(),
    ] {
        let e = download(&s.account, url.clone(), None, None, None).unwrap_err();
        assert!(
            matches!(e, FfiError::InvalidArgument { .. }),
            "{url}: {e:?}"
        );
        let text = format!("{e} {e:?}");
        assert!(
            !text.contains("secret") && !text.contains("127.0.0.1") && !text.contains("example"),
            "{text}"
        );
    }
    std::thread::sleep(WINDOW);
    assert_eq!(s.mock.requests().len(), requests);
    assert!(files(&downloads_dir(&s)).is_empty());

    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "dl-signed-out");
    let url = format!("{}/file-upload/f1/a.png", mock.url());
    assert_eq!(
        download(&account, url, None, None, None),
        Err(FfiError::NotSignedIn)
    );
}

/// `max_bytes`: a `Content-Length` above it is refused, and so is a body
/// without one that passes it; a file of exactly that size is kept; a file
/// on the disk larger than a later call's limit is refused too. Nothing is
/// left of a refused one. Catches: the limit checked only by the header,
/// a part file left behind. (That the header is checked before the body is
/// read: `max_bytes_by_the_header_before_the_body`.)
#[test]
fn max_bytes_by_header_and_by_body() {
    if proxied() {
        return;
    }
    let s = setup("dl-max");
    let body = "a".repeat(100);
    s.mock.route(
        "GET",
        "/file-upload/big.bin",
        Reply::raw(200, "application/octet-stream", body.clone()),
    );
    s.mock.route(
        "GET",
        "/file-upload/unsized.bin",
        Reply::raw(200, "application/octet-stream", body.clone()).without_length(),
    );
    for name in ["big.bin", "unsized.bin"] {
        let url = format!("{}/file-upload/{name}", s.mock.url());
        assert_eq!(
            download(&s.account, url.clone(), None, Some(99), None),
            too_large(),
            "{name}"
        );
        assert!(files(&downloads_dir(&s)).iter().all(|f| !f.contains(name)));
        assert!(part_files(&downloads_dir(&s)).is_empty(), "{name}");
        let f = download(&s.account, url.clone(), None, Some(100), None).unwrap();
        assert_eq!(f.size, 100, "{name}");
        // From the disk: larger than this call's limit.
        assert_eq!(
            download(&s.account, url, None, Some(10), None),
            too_large(),
            "{name}"
        );
    }
    assert_eq!(s.mock.requests_to("GET", "/file-upload/big.bin").len(), 2);
}

/// A `Content-Length` above `max_bytes` is refused before the body is read:
/// the call answers while the server still holds the body. Catches: no
/// check of the header (the body's check would refuse only once the body
/// came).
#[test]
fn max_bytes_by_the_header_before_the_body() {
    if proxied() {
        return;
    }
    let s = setup("dl-max-header");
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/h.bin",
        Reply::raw(200, "application/octet-stream", "h".repeat(100)).body_held(0, &gate),
    );
    let url = format!("{}/file-upload/h.bin", s.mock.url());
    assert_eq!(download(&s.account, url, None, Some(99), None), too_large());
    assert!(part_files(&downloads_dir(&s)).is_empty());
    gate.open();
}

/// The listener gets `(0, total)` once the server answered, then the final
/// count, last, before the call returns; counts never go back. Catches:
/// no report before the body, a last report missing or after the answer.
#[test]
fn progress_is_reported_in_order() {
    if proxied() {
        return;
    }
    let s = setup("dl-progress");
    let gate = Gate::new();
    let body = "p".repeat(1000);
    s.mock.route(
        "GET",
        "/file-upload/p.bin",
        Reply::raw(200, "application/octet-stream", body).body_held(10, &gate),
    );
    let listener = Progress::new(false);
    let (_cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/p.bin", s.mock.url()),
        None,
        Some(listener.clone()),
    );
    listener.wait("the first report", |c| !c.is_empty());
    assert_eq!(listener.calls()[0], (0, Some(1000)));
    gate.open();
    let f = join_within(thread).unwrap().unwrap();
    assert_eq!(f.size, 1000);
    // Delivered before the answer.
    let calls = listener.calls();
    assert_eq!(calls.last(), Some(&(1000, Some(1000))), "{calls:?}");
    assert!(calls.windows(2).all(|w| w[0].0 <= w[1].0), "{calls:?}");
}

/// A listener that returns an error stops the transfer: `Cancelled`, and
/// neither the file nor a part of it is left. Catches: a refusal ignored
/// (the call would wait for the body the gate holds).
#[test]
fn a_refusing_listener_cancels() {
    if proxied() {
        return;
    }
    let s = setup("dl-refuse");
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/r.bin",
        Reply::raw(200, "application/octet-stream", "r".repeat(100)).body_held(10, &gate),
    );
    let listener = Progress::new(true);
    let r = download(
        &s.account,
        format!("{}/file-upload/r.bin", s.mock.url()),
        None,
        None,
        Some(listener.clone()),
    );
    assert_eq!(r, Err(FfiError::Cancelled));
    assert!(
        files(&downloads_dir(&s)).is_empty(),
        "{:?}",
        files(&downloads_dir(&s))
    );
    gate.open();
}

/// A listener that blocks in the final report until released.
struct BlocksAtTheEnd {
    total: u64,
    blocked: AtomicBool,
    released: AtomicBool,
}

impl TransferListener for BlocksAtTheEnd {
    fn on_progress(&self, done: u64, _total: Option<u64>) -> Result<(), FfiError> {
        if done == self.total {
            self.blocked.store(true, Ordering::SeqCst);
            while !self.released.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }
}

/// A sign-out while the final report is delivered: the call answers
/// `NotSignedIn`, not the path the sign-out removed. Catches: no check of
/// the cut after the final report.
#[test]
fn a_sign_out_during_the_final_report_is_not_signed_in() {
    if proxied() {
        return;
    }
    let s = setup("dl-final");
    let root = downloads_dir(&s);
    s.mock.route(
        "GET",
        "/file-upload/fin.bin",
        Reply::raw(200, "application/octet-stream", "f".repeat(100)),
    );
    let listener = Arc::new(BlocksAtTheEnd {
        total: 100,
        blocked: AtomicBool::new(false),
        released: AtomicBool::new(false),
    });
    let (_cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/fin.bin", s.mock.url()),
        None,
        Some(listener.clone()),
    );
    wait_until("the final report", || {
        listener.blocked.load(Ordering::SeqCst)
    });
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    assert!(files(&root).is_empty(), "{:?}", files(&root));
    listener.released.store(true, Ordering::SeqCst);
    assert_eq!(join_within(thread).unwrap(), Err(FfiError::NotSignedIn));
}

/// A Kotlin cancellation (the future dropped mid-body) and a body cut short
/// by the server (an error mid-body) leave no part file. Catches: a part
/// file without a guard that removes it on drop.
#[test]
fn cancelled_and_failed_transfers_leave_nothing() {
    if proxied() {
        return;
    }
    let s = setup("dl-cancel");
    let root = downloads_dir(&s);
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/c.bin",
        Reply::raw(200, "application/octet-stream", "c".repeat(100)).body_held(10, &gate),
    );
    let (cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/c.bin", s.mock.url()),
        None,
        None,
    );
    wait_until("the part file", || !part_files(&root).is_empty());
    cancel.send(()).unwrap();
    assert!(join_within(thread).is_none());
    wait_until("the part file removed", || files(&root).is_empty());

    // The server promises more than it sends and closes the connection.
    s.mock.route(
        "GET",
        "/file-upload/short.bin",
        Reply::raw(200, "application/octet-stream", "s".repeat(10))
            .without_length()
            .header("content-length", "1000"),
    );
    let e = download(
        &s.account,
        format!("{}/file-upload/short.bin", s.mock.url()),
        None,
        None,
        None,
    )
    .unwrap_err();
    // `fetch_asset`'s mapping: a body cut short, like a transport error, is
    // `Network` ("the download failed"); an answer not understood would be
    // `Internal`.
    assert!(
        matches!(e, FfiError::Internal { .. } | FfiError::Network { .. }),
        "{e:?}"
    );
    assert!(!format!("{e}").contains("127.0.0.1"), "{e}");
    assert!(files(&root).is_empty(), "{:?}", files(&root));
    gate.open();
}

/// A directory the app cannot write is `Storage { Denied }` with no path in
/// the error. Catches: the system's text (with the path) passed on, a disk
/// failure answered as another kind.
#[cfg(unix)]
#[test]
fn an_unwritable_directory_is_denied() {
    use std::os::unix::fs::PermissionsExt as _;

    if proxied() {
        return;
    }
    let s = setup("dl-denied");
    s.mock.route(
        "GET",
        "/file-upload/d.bin",
        Reply::raw(200, "application/octet-stream", "D"),
    );
    let url = format!("{}/file-upload/d.bin", s.mock.url());
    let first = download(&s.account, url.clone(), Some("one.bin"), None, None).unwrap();
    let account_dir = Path::new(&first.path).parent().unwrap().parent().unwrap();
    std::fs::set_permissions(account_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    // Root ignores the mode: nothing to check then.
    let probe = account_dir.join("probe");
    if std::fs::create_dir(&probe).is_ok() {
        let _ = std::fs::remove_dir(&probe);
        std::fs::set_permissions(account_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let e = download(&s.account, url, Some("two.bin"), None, None).unwrap_err();
    std::fs::set_permissions(account_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        e,
        FfiError::Storage {
            failure: rustket_ffi::StorageFailure::Denied
        }
    );
    assert!(!format!("{e} {e:?}").contains("downloads"));
}

/// Five downloads at once: four requests reach the server, the fifth only
/// once one of them ended; a sixth cancelled while it waits never asks.
/// Catches: no limit, or a limit that holds a slot after its download
/// ended.
#[test]
fn four_run_at_once() {
    if proxied() {
        return;
    }
    let s = setup("dl-four");
    let gates: Vec<Gate> = (0..5).map(|_| Gate::new()).collect();
    for (i, g) in gates.iter().enumerate() {
        s.mock.route(
            "GET",
            &format!("/file-upload/q{i}.bin"),
            Reply::raw(200, "application/octet-stream", format!("q{i}")).held(g),
        );
    }
    let asked = || {
        s.mock
            .requests()
            .into_iter()
            .filter(|r| r.path.starts_with("/file-upload/q"))
            .map(|r| r.path)
            .collect::<Vec<_>>()
    };
    let threads: Vec<_> = (0..5)
        .map(|i| {
            started(
                &s.account,
                format!("{}/file-upload/q{i}.bin", s.mock.url()),
                None,
                None,
            )
        })
        .collect();
    wait_until("four requests", || asked().len() == 4);
    // A sixth waits too, and is cancelled while it waits: it never asks.
    s.mock.route(
        "GET",
        "/file-upload/q9.bin",
        Reply::raw(200, "application/octet-stream", "q9"),
    );
    let (cancel, sixth) = started(
        &s.account,
        format!("{}/file-upload/q9.bin", s.mock.url()),
        None,
        None,
    );
    std::thread::sleep(WINDOW);
    cancel.send(()).unwrap();
    assert!(join_within(sixth).is_none());
    let first = asked();
    assert_eq!(first.len(), 4, "{first:?}");
    let index = |p: &str| -> usize { p["/file-upload/q".len()..][..1].parse().unwrap() };
    gates[index(&first[0])].open();
    wait_until("the fifth request", || asked().len() == 5);
    for g in &gates {
        g.open();
    }
    for (i, (_cancel, t)) in threads.into_iter().enumerate() {
        let f = join_within(t).unwrap().unwrap();
        assert_eq!(std::fs::read(&f.path).unwrap(), format!("q{i}").as_bytes());
    }
    assert_eq!(asked().len(), 5, "the cancelled one asked");
}

/// A sign-out while a download runs: the download answers `NotSignedIn`
/// and, once the sign-out returned and the download ended, the account's
/// download directory holds no file (also the one downloaded before).
/// Catches: a download that goes on after the sign-out, a directory not
/// removed.
#[test]
fn sign_out_during_a_download_leaves_no_file() {
    if proxied() {
        return;
    }
    let s = setup("dl-signout");
    let root = downloads_dir(&s);
    s.mock.route(
        "GET",
        "/file-upload/kept.bin",
        Reply::raw(200, "application/octet-stream", "K"),
    );
    download(
        &s.account,
        format!("{}/file-upload/kept.bin", s.mock.url()),
        None,
        None,
        None,
    )
    .unwrap();
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/o.bin",
        Reply::raw(200, "application/octet-stream", "o".repeat(100)).body_held(10, &gate),
    );
    let (_cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/o.bin", s.mock.url()),
        None,
        None,
    );
    wait_until("the part file", || !part_files(&root).is_empty());
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    let r = join_within(thread).unwrap();
    assert_eq!(r, Err(FfiError::NotSignedIn));
    assert!(files(&root).is_empty(), "{:?}", files(&root));
    gate.open();
    // Signed out, nothing more is written.
    assert_eq!(
        download(
            &s.account,
            format!("{}/file-upload/kept.bin", s.mock.url()),
            None,
            None,
            None,
        ),
        Err(FfiError::NotSignedIn)
    );
}

/// Right after `logout` returned, with a download whose body the server
/// still holds, the account's download directory does not exist: no wait
/// in the test. It states the property; neither a `logout` that answers
/// before the removal nor a disk step that outlives it dies here (the
/// removal beats the revoke's round trip; a step needs a timing hook).
#[test]
fn logout_returns_with_the_directory_removed() {
    if proxied() {
        return;
    }
    let s = setup("dl-logout-dir");
    let root = downloads_dir(&s);
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/held.bin",
        Reply::raw(200, "application/octet-stream", "h".repeat(100)).body_held(10, &gate),
    );
    let (_cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/held.bin", s.mock.url()),
        None,
        None,
    );
    wait_until("the part file", || !part_files(&root).is_empty());
    let account_dir = root.join(s.account.server_id());
    assert!(account_dir.exists());
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    assert!(!account_dir.exists(), "{:?}", files(&root));
    assert_eq!(join_within(thread).unwrap(), Err(FfiError::NotSignedIn));
    gate.open();
}

/// The server ends the session: the account's downloads are removed as at
/// the user's sign-out. Catches: no removal on that path.
#[test]
fn a_session_the_server_ended_removes_the_downloads() {
    if proxied() {
        return;
    }
    let s = setup("dl-ended");
    let root = downloads_dir(&s);
    s.mock.route(
        "GET",
        "/file-upload/e.bin",
        Reply::raw(200, "application/octet-stream", "E"),
    );
    download(
        &s.account,
        format!("{}/file-upload/e.bin", s.mock.url()),
        None,
        None,
        None,
    )
    .unwrap();
    assert!(!files(&root).is_empty());
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    wait_until("the downloads removed", || files(&root).is_empty());
}

/// The account stops (its `Rustket` goes) while a download runs: the
/// download answers `AccountStopped` and leaves no part file.
#[test]
fn a_stopping_account_ends_its_downloads() {
    if proxied() {
        return;
    }
    let s = setup("dl-stop");
    let root = downloads_dir(&s);
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/file-upload/st.bin",
        Reply::raw(200, "application/octet-stream", "s".repeat(100)).body_held(10, &gate),
    );
    let (_cancel, thread) = started(
        &s.account,
        format!("{}/file-upload/st.bin", s.mock.url()),
        None,
        None,
    );
    wait_until("the part file", || !part_files(&root).is_empty());
    let Setup {
        mock,
        rk,
        account,
        rec,
        ..
    } = s;
    drop(rk);
    assert_eq!(join_within(thread).unwrap(), Err(FfiError::AccountStopped));
    assert!(part_files(&root).is_empty(), "{:?}", files(&root));
    gate.open();
    drop((account, rec, mock));
}

/// `remove_server` removes the account's download directory.
#[test]
fn removing_the_server_removes_its_downloads() {
    if proxied() {
        return;
    }
    let s = setup("dl-remove");
    s.mock.route(
        "GET",
        "/file-upload/rm.bin",
        Reply::raw(200, "application/octet-stream", "R"),
    );
    let f = download(
        &s.account,
        format!("{}/file-upload/rm.bin", s.mock.url()),
        None,
        None,
        None,
    )
    .unwrap();
    let account_dir = Path::new(&f.path)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let (rk, sid) = (s.rk.clone(), s.account.server_id());
    call("remove_server", async move { rk.remove_server(sid).await }).unwrap();
    assert!(!account_dir.exists());
}

/// The start's sweep: a file not used for 24 hours, a leftover part file,
/// the directory of an account the config does not have and a stray file
/// go; a fresh file stays. Catches: no sweep, or one that removes what is
/// in use.
#[test]
fn the_start_sweeps_the_downloads() {
    if proxied() {
        return;
    }
    let s = setup("dl-sweep");
    s.mock.route(
        "GET",
        "/file-upload/fresh.bin",
        Reply::raw(200, "application/octet-stream", "F"),
    );
    let fresh = download(
        &s.account,
        format!("{}/file-upload/fresh.bin", s.mock.url()),
        None,
        None,
        None,
    )
    .unwrap();
    let dirs = s.rk.dirs();
    let root = downloads_dir(&s);
    let Setup {
        mock,
        rk,
        account,
        rec,
        ..
    } = s;
    drop((rk, account, rec));
    let key = Path::new(&fresh.path).parent().unwrap().to_owned();
    let account_dir = key.parent().unwrap().to_owned();
    std::fs::write(key.join(".part-0123"), b"left").unwrap();
    let stale_key = account_dir.join("0".repeat(64));
    std::fs::create_dir_all(&stale_key).unwrap();
    std::fs::write(stale_key.join("old.bin"), b"O").unwrap();
    std::fs::File::options()
        .write(true)
        .open(stale_key.join("old.bin"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(25 * 3600))
        .unwrap();
    let ghost = root.join("ghost").join("1".repeat(64));
    std::fs::create_dir_all(&ghost).unwrap();
    std::fs::write(ghost.join("g.bin"), b"G").unwrap();
    std::fs::write(root.join("stray"), b"S").unwrap();

    let (_rk, _account) = restart(&dirs);
    wait_until("the sweep", || files(&root).len() == 2);
    let account = account_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let key = key.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(
        files(&root),
        [
            format!("{account}/{key}/.type"),
            format!("{account}/{key}/fresh.bin"),
        ]
    );
    assert!(!root.join("ghost").exists());
    drop(mock);
}

/// Another user signs in on the account: the downloads on the disk are
/// removed, not answered to the new user. Three cases: the same user signs
/// in again (the files stay); the config saved another user (a login that
/// wins over a token read: removed); user B signs in where user A
/// downloaded (removed, and user B's key is not user A's: B's download asks
/// the server even if the removal failed). Catches: a file of one user
/// answered from the disk to another without a request.
#[test]
fn another_user_does_not_get_the_files_on_the_disk() {
    if proxied() {
        return;
    }
    for case in ["same", "saved-other", "user-b"] {
        let s = setup(&format!("dl-user-{case}"));
        s.mock.route(
            "GET",
            "/file-upload/u.bin",
            Reply::raw(200, "application/octet-stream", "U"),
        );
        let url = format!("{}/file-upload/u.bin", s.mock.url());
        let first = download(&s.account, url.clone(), None, None, None).unwrap();
        let dirs = s.rk.dirs();
        let Setup {
            mock,
            rk,
            account,
            rec,
            ..
        } = s;
        drop((rk, account, rec));
        match case {
            "saved-other" => {
                // The saved user becomes another one.
                let config = Path::new(&dirs.config_dir).join("config.toml");
                let text = std::fs::read_to_string(&config).unwrap();
                assert!(text.contains(UID), "{text}");
                std::fs::write(&config, text.replace(UID, "u-previous")).unwrap();
            }
            "user-b" => mock.set_user("u-user-b"),
            _ => {}
        }
        // The memory secrets are gone with the process's `Rustket`: the
        // account starts signed out and the user signs in by hand.
        let (_rk, account) = restart(&dirs);
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        let a = account.clone();
        call("reload_login_options", async move {
            a.reload_login_options().await
        })
        .unwrap();
        sign_in(&account, &rec);
        let requests = mock.requests_to("GET", "/file-upload/u.bin").len();
        let again = download(&account, url, None, None, None).unwrap();
        assert_eq!(again.path == first.path, case != "user-b", "{case}");
        let asked = mock.requests_to("GET", "/file-upload/u.bin").len() - requests;
        assert_eq!(asked, usize::from(case != "same"), "{case}");
        if case == "user-b" {
            assert!(!Path::new(&first.path).exists(), "user A's file stayed");
        }
    }
}
