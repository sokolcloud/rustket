//! File downloads from messages: save dialog (portal), streaming download
//! with progress, opening files with the system handler.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::futures::{SinkExt, Stream, StreamExt};
use rocketchat::RestClient;
use tokio::io::AsyncWriteExt;

/// Progress events of one download.
#[derive(Debug, Clone)]
pub enum DlEvent {
    Progress(u64, Option<u64>),
    Done(PathBuf),
    Failed(String),
}

pub use rustket_core::files::safe_file_name;

/// Asks where to save `name` (xdg-desktop-portal through `rfd`).
pub async fn ask_save_path(name: String) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_file_name(safe_file_name(&name))
        .save_file()
        .await
        .map(|h| h.path().to_path_buf())
}

/// File extension for media handed to the system player/viewer, from an
/// allow-list of MIME types (the sender's file name is never used: it
/// decides which application opens the file).
pub fn media_ext(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    Some(match mime.to_ascii_lowercase().as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/webm" => "webm",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/ogg" => "ogv",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        _ => return None,
    })
}

/// Image extension guessed from a URL path (allow-listed).
pub fn image_ext_from_url(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    media_ext(&format!("image/{ext}"))
}

/// Private per-user directory for media opened with the system player
/// (`<cache>/media`, mode 0700).
pub fn media_dir(images_dir: Option<&Path>) -> Option<PathBuf> {
    let base = images_dir
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| {
            directories::ProjectDirs::from("", "", "rustket").map(|d| d.cache_dir().to_path_buf())
        })?;
    Some(base.join("media"))
}

/// Media files opened with the system player are deleted after this age.
pub const MEDIA_TTL: Duration = Duration::from_secs(24 * 3600);
/// How often a running app deletes stale media ([`MEDIA_TTL`]).
pub const MEDIA_PURGE_INTERVAL: Duration = Duration::from_secs(3600);

/// Deletes the media opened with the system player from `dir` (see
/// [`media_dir`]): everything, including decrypted end-to-end media, or only
/// files older than [`MEDIA_TTL`] when `stale_only`. Run off the UI thread.
pub fn purge_media(dir: &Path, stale_only: bool) {
    if !stale_only {
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else {
            continue;
        };
        let stale = meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age >= MEDIA_TTL);
        if meta.is_file() && stale {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// [`purge_media`] for the media directory next to `images_dir`, as a task.
/// The stale purge also takes stale download staging files (a save cut off
/// by quitting); a full one leaves them, a download may be writing there.
pub fn purge_media_task<M: Send + 'static>(
    images_dir: Option<&Path>,
    stale_only: bool,
    done: M,
) -> iced::Task<M> {
    let Some(dir) = media_dir(images_dir) else {
        return iced::Task::none();
    };
    let staging = stale_only.then(staging_dir).flatten();
    iced::Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || {
                purge_media(&dir, stale_only);
                if let Some(staging) = staging {
                    purge_media(&staging, true);
                }
            })
            .await;
        },
        move |()| done,
    )
}

/// A fresh random file name with extension `ext` in `dir`.
pub fn media_path(dir: &Path, ext: &str) -> PathBuf {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    dir.join(format!("{:016x}.{ext}", h.finish()))
}

async fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).await?;
    }
    Ok(())
}

/// Where downloads to a path the user picked are written first
/// (`<cache>/downloads`): the App Sandbox grants the picked file only, not a
/// `.part` file next to it.
pub fn staging_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "rustket").map(|d| d.cache_dir().join("downloads"))
}

/// A fresh private staging file in `dir` (created 0700); staging files left
/// for longer than [`MEDIA_TTL`] by an earlier run are deleted first.
async fn staging_file(dir: &Path) -> std::io::Result<PathBuf> {
    create_private_dir(dir).await?;
    let stale = dir.to_owned();
    let _ = tokio::task::spawn_blocking(move || purge_media(&stale, true)).await;
    Ok(media_path(dir, "part"))
}

/// Moves the verified staging file to `dest` (the picked path, replaced):
/// renamed when that works (an atomic replace on the same volume), else
/// copied and the staging file deleted, also when the copy fails.
async fn deliver(staging: &Path, dest: &Path) -> std::io::Result<()> {
    if tokio::fs::rename(staging, dest).await.is_ok() {
        return Ok(());
    }
    let copied = tokio::fs::copy(staging, dest).await.map(drop);
    let _ = tokio::fs::remove_file(staging).await;
    copied
}

/// Where a download goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A path the user picked: staged in [`staging_dir`] (else a `.part`
    /// file next to it), checked, then moved there.
    Chosen,
    /// A new private media file: created exclusively, never replaced.
    Private,
}

/// Streams `url` into `path`, reporting progress at most every 100 ms.
pub fn download(
    rest: RestClient,
    url: String,
    path: PathBuf,
    target: Target,
) -> impl Stream<Item = DlEvent> {
    iced::stream::channel(
        16,
        async move |mut tx: iced::futures::channel::mpsc::Sender<DlEvent>| {
            let result = run(&rest, &url, &path, target, &Rules::app(), &mut tx).await;
            let last = match result {
                Ok(()) => DlEvent::Done(path),
                Err(e) => DlEvent::Failed(e),
            };
            let _ = tx.send(last).await;
        },
    )
}

/// Category of a failed download (shown localised).
pub fn error_text(e: &DlError) -> String {
    use std::io::ErrorKind;
    let key = match e {
        DlError::Network => "room_timeline.dl_error_network",
        DlError::Io(ErrorKind::PermissionDenied) => "room_timeline.dl_error_permission",
        DlError::Io(ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => {
            "room_timeline.dl_error_disk_full"
        }
        DlError::Io(_) => "room_timeline.dl_error_disk",
        DlError::OverAnnounced => "room_render.dl_error_over_announced",
        DlError::ForeignLimit => "room_render.dl_error_foreign_limit",
    };
    crate::i18n::t!(key).into_owned()
}

#[derive(Debug)]
pub enum DlError {
    Network,
    Io(std::io::ErrorKind),
    /// The body went on past its announced size ([`OVER_ANNOUNCED`]).
    OverAnnounced,
    /// Larger than what is taken from other hosts ([`FOREIGN_LIMIT`]).
    ForeignLimit,
}

fn io(e: std::io::Error) -> String {
    tracing::debug!(error = %e, "download: file error");
    error_text(&DlError::Io(e.kind()))
}

fn net(e: impl std::fmt::Display) -> String {
    tracing::debug!(error = %e, "download: transfer error");
    error_text(&DlError::Network)
}

/// The most bytes a body may have over its announced size.
const OVER_ANNOUNCED: u64 = 1024 * 1024;
/// The most bytes taken from anywhere but the workspace's file routes,
/// whatever was announced.
const FOREIGN_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// The two ends of a body ([`OVER_ANNOUNCED`], [`FOREIGN_LIMIT`]).
#[derive(Debug, Clone, Copy)]
struct Limits {
    over_announced: u64,
    foreign: u64,
}

const LIMITS: Limits = Limits {
    over_announced: OVER_ANNOUNCED,
    foreign: FOREIGN_LIMIT,
};

impl Limits {
    /// Refuses a body of `size` bytes so far (or as announced). A file of
    /// the workspace's own routes (`own`) has passed its upload limit: only
    /// its announced size counts.
    fn check(self, size: u64, announced: Option<u64>, own: bool) -> Result<(), DlError> {
        if !own && size > self.foreign {
            return Err(DlError::ForeignLimit);
        }
        if announced.is_some_and(|n| size > n.saturating_add(self.over_announced)) {
            return Err(DlError::OverAnnounced);
        }
        Ok(())
    }
}

/// What one download is held to, where it is staged and how the saved file
/// is marked (tests replace each).
struct Rules {
    limits: Limits,
    staging: Option<PathBuf>,
    mark: fn(&Path),
}

impl Rules {
    fn app() -> Self {
        Self {
            limits: LIMITS,
            staging: staging_dir(),
            mark: crate::desktop::origin::mark,
        }
    }
}

/// Runs the blocking [`Rules::mark`] on `path`.
async fn marked(mark: fn(&Path), path: &Path) {
    let path = path.to_owned();
    let _ = tokio::task::spawn_blocking(move || mark(&path)).await;
}

async fn run(
    rest: &RestClient,
    url: &str,
    path: &Path,
    target: Target,
    rules: &Rules,
    tx: &mut iced::futures::channel::mpsc::Sender<DlEvent>,
) -> Result<(), String> {
    // End-to-end encrypted files are decrypted while they are written.
    let mut e2e = crate::e2e::files::Decryptor::for_url(url);
    if e2e.is_none() && crate::e2e::files::is_marked(url) {
        // Never save the ciphertext as if it were the file.
        return Err(crate::e2e::files::key_missing_text());
    }
    let url = crate::e2e::files::strip(url).unwrap_or(url);
    let server = rest.server();
    let own = server.is_credentialed_asset(&server.absolute(url));
    let dl = rest.download(url).await.map_err(net)?;
    let total = dl.content_length;
    if let Some(n) = total {
        rules
            .limits
            .check(n, total, own)
            .map_err(|e| error_text(&e))?;
    }
    let write_path = match target {
        Target::Chosen => match &rules.staging {
            Some(dir) => staging_file(dir).await.map_err(io)?,
            None => {
                let mut part = path.as_os_str().to_owned();
                part.push(".part");
                PathBuf::from(part)
            }
        },
        Target::Private => {
            if let Some(dir) = path.parent() {
                create_private_dir(dir).await.map_err(io)?;
            }
            path.to_path_buf()
        }
    };
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true);
    match target {
        // The default mode: the picked file gets it from the staging file
        // (whose directory is private).
        Target::Chosen => {
            opts.create(true).truncate(true);
        }
        Target::Private => {
            opts.create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);
        }
    }
    let file = opts.open(&write_path).await.map_err(io)?;
    let body = Body {
        announced: total,
        own,
        limits: rules.limits,
    };
    let stream = Box::pin(dl.stream());
    body.save(stream, file, &write_path, e2e.as_mut(), tx)
        .await?;
    if let Some(d) = e2e
        && !d.finish()
    {
        let _ = tokio::fs::remove_file(&write_path).await;
        return Err(crate::e2e::files::hash_mismatch_text());
    }
    // Before the move, so that the picked file is never there unmarked, and
    // after it, for a copy that left the mark behind.
    marked(rules.mark, &write_path).await;
    if write_path != path {
        deliver(&write_path, path).await.map_err(io)?;
        marked(rules.mark, path).await;
    }
    Ok(())
}

/// How far one body is read.
struct Body {
    announced: Option<u64>,
    own: bool,
    limits: Limits,
}

impl Body {
    /// Writes `stream` to `file` at `path` (decrypted by `e2e`); the file is
    /// removed when the transfer fails or passes a limit.
    async fn save<E: std::fmt::Display>(
        &self,
        stream: impl Stream<Item = Result<impl AsRef<[u8]>, E>> + Unpin,
        file: tokio::fs::File,
        path: &Path,
        e2e: Option<&mut crate::e2e::files::Decryptor>,
        tx: &mut iced::futures::channel::mpsc::Sender<DlEvent>,
    ) -> Result<(), String> {
        let r = self.write(stream, file, e2e, tx).await;
        if r.is_err() {
            let _ = tokio::fs::remove_file(path).await;
        }
        r
    }

    async fn write<E: std::fmt::Display>(
        &self,
        mut stream: impl Stream<Item = Result<impl AsRef<[u8]>, E>> + Unpin,
        mut file: tokio::fs::File,
        mut e2e: Option<&mut crate::e2e::files::Decryptor>,
        tx: &mut iced::futures::channel::mpsc::Sender<DlEvent>,
    ) -> Result<(), String> {
        let mut received = 0u64;
        let mut last = Instant::now();
        let _ = tx.send(DlEvent::Progress(0, self.announced)).await;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(net)?;
            let chunk = chunk.as_ref();
            received += chunk.len() as u64;
            self.limits
                .check(received, self.announced, self.own)
                .map_err(|e| error_text(&e))?;
            match e2e.as_mut() {
                Some(d) => file.write_all(&d.apply(chunk)).await,
                None => file.write_all(chunk).await,
            }
            .map_err(io)?;
            if last.elapsed() >= Duration::from_millis(100) {
                last = Instant::now();
                let _ = tx.send(DlEvent::Progress(received, self.announced)).await;
            }
        }
        file.flush().await.map_err(io)
    }
}

/// The types "Open file" hands to the system's default application, by the
/// extension of the saved file. They are what a viewer, a player or an
/// archive program shows; every other type, known or not, is shown in its
/// folder. Left out on purpose: web pages, SVG and XML (a browser runs
/// their scripts), the Office formats `doc`, `xls`, `ppt` and the `m` types
/// (they can hold macros; OpenDocument and RTF are on the list although
/// theirs can too), Windows Media (it can carry commands for the player),
/// playlists and shortcuts, disk images, installers, programs and scripts.
///
/// A type belongs here only when the Linux type table (shared-mime-info)
/// knows its extension, also in its older releases: the desktop judges any
/// other file by its content. So `weba`, `jfif` and `toml` are not here. Some
/// desktops read the content also when several types share an extension
/// (`png`, `ogg`, `json`), hence [`is_program`].
const OPENED_TYPES: &[(&str, &[&str])] = &[
    (
        "documents",
        &[
            "pdf", "docx", "dotx", "xlsx", "xltx", "pptx", "ppsx", "potx", "odt", "ods", "odp",
            "odg", "rtf", "epub",
        ],
    ),
    (
        "pictures",
        &[
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif",
            "ico",
        ],
    ),
    (
        "sound",
        &[
            "mp3", "ogg", "oga", "opus", "wav", "m4a", "aac", "flac", "aif", "aiff", "amr",
        ],
    ),
    (
        "video",
        &[
            "mp4", "m4v", "webm", "ogv", "mov", "mkv", "avi", "mpg", "mpeg", "3gp",
        ],
    ),
    (
        "archives",
        &[
            "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst",
        ],
    ),
    (
        "plain text",
        &[
            "txt", "log", "md", "csv", "tsv", "json", "yaml", "yml", "srt", "vtt",
        ],
    ),
];

/// Types that Linux reads together with the extension before them
/// (`a.svg.gz` is a picture, `a.img.xz` a disk image).
const WRAPPING_TYPES: &[&str] = &["gz", "bz2", "xz", "zst", "zip"];

fn is_listed(ext: &str) -> bool {
    OPENED_TYPES
        .iter()
        .flat_map(|(_, types)| types.iter())
        .any(|t| ext.eq_ignore_ascii_case(t))
}

/// Whether the file at `path` is of a type on [`OPENED_TYPES`]; for one of
/// the [`WRAPPING_TYPES`] the extension before it, if any, has to be on the
/// list too. A part that starts with a digit or holds a space is a number, a
/// date or a word of the name, no extension. Windows drops dots and spaces
/// at the end of a name, so a name with one there has no type here.
fn is_opened_type(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if !is_listed(ext) {
        return false;
    }
    if !WRAPPING_TYPES.iter().any(|t| ext.eq_ignore_ascii_case(t)) {
        return true;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    stem.rsplit_once('.').is_none_or(|(_, e)| {
        e.starts_with(|c: char| c.is_ascii_digit()) || e.contains(' ') || is_listed(e)
    })
}

/// Whether the file at `path` begins as a Windows program does, whatever its
/// name says; no listed type begins so. One that cannot be read counts as one.
fn is_program(path: &Path) -> bool {
    use std::io::Read;
    let mut start = Vec::with_capacity(2);
    let read = std::fs::File::open(path).and_then(|f| f.take(2).read_to_end(&mut start));
    read.is_err() || start == b"MZ"
}

/// How [`open_path`] reaches the desktop (tests replace it).
struct Opener {
    open: fn(&Path) -> Result<(), String>,
    reveal: fn(&Path) -> Result<(), String>,
}

const OPENER: Opener = Opener {
    open: crate::desktop::open::open_path,
    reveal: crate::desktop::open::reveal,
};

/// Opens a folder, a file of an [opened type](OPENED_TYPES) that is no
/// [program](is_program) or the `bundled` file; shows any other file in its
/// folder, which is an error that says so.
/// The other errors hold no text. Blocking.
fn open_or_reveal(path: &Path, bundled: Option<&Path>, with: &Opener) -> Result<(), String> {
    let quiet = |e: String| {
        tracing::debug!(error = %e, "opening a file failed");
        String::new()
    };
    if !path.exists() {
        return Err(quiet("the file is gone".to_owned()));
    }
    let listed = || is_opened_type(path) && !is_program(path);
    if path.is_dir() || bundled == Some(path) || listed() {
        return (with.open)(path).map_err(quiet);
    }
    (with.reveal)(path).map_err(quiet)?;
    Err(crate::i18n::t!("room_render.shown_in_folder").into_owned())
}

/// Opens `path` with the desktop's default application when it is a folder,
/// of a type on [`OPENED_TYPES`] or the notices shipped with the app; shows
/// any other file in its folder. The error is for the user (empty when there
/// is nothing to add), also when only the folder was opened.
pub async fn open_path(path: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let bundled = crate::legal::third_party_notices();
        open_or_reveal(&path, bundled.as_deref(), &OPENER)
    })
    .await
    .map_err(|e| {
        tracing::debug!(error = %e, "opening a file failed");
        String::new()
    })?
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A picked path is written from the staging directory: no file appears
    /// next to it, the staging file is gone afterwards and an existing file
    /// is replaced.
    #[tokio::test]
    async fn chosen_downloads_are_staged_in_the_cache() {
        let cache = tempfile::tempdir().unwrap();
        let picked = tempfile::tempdir().unwrap();
        let staging = cache.path().join("downloads");
        let part = staging_file(&staging).await.unwrap();
        assert_eq!(part.parent(), Some(staging.as_path()));
        assert_eq!(part.extension().and_then(|e| e.to_str()), Some("part"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&staging).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::write(&part, b"new contents").unwrap();
        let dest = picked.path().join("report.pdf");
        std::fs::write(&dest, b"old").unwrap();
        deliver(&part, &dest).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new contents");
        assert!(!part.exists());
        let names: Vec<_> = std::fs::read_dir(picked.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["report.pdf"]);
        // A failed copy still removes the staging file.
        let part = staging_file(&staging).await.unwrap();
        std::fs::write(&part, b"x").unwrap();
        assert!(
            deliver(&part, &picked.path().join("missing/x.pdf"))
                .await
                .is_err()
        );
        assert!(!part.exists());
        // Stale staging files of an earlier run go.
        let old = staging.join("old.part");
        std::fs::write(&old, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - MEDIA_TTL - Duration::from_secs(60))
            .unwrap();
        staging_file(&staging).await.unwrap();
        assert!(!old.exists());
    }

    /// A server that answers every request with `head` and `chunks` pieces
    /// of 16 KiB, in the chunked coding when `head` names no length.
    async fn serve(head: &'static str, chunks: usize) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let coded = !head.contains("Content-Length");
                    let coding = if coded {
                        "Transfer-Encoding: chunked\r\n"
                    } else {
                        ""
                    };
                    let head = format!("HTTP/1.1 200 OK\r\n{head}{coding}\r\n");
                    let mut piece = vec![b'x'; 16 * 1024];
                    if coded {
                        piece.splice(0..0, *b"4000\r\n");
                        piece.extend_from_slice(b"\r\n");
                    }
                    if sock.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    for _ in 0..chunks {
                        if sock.write_all(&piece).await.is_err() {
                            return;
                        }
                    }
                    if coded {
                        let _ = sock.write_all(b"0\r\n\r\n").await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        addr
    }

    fn client(addr: std::net::SocketAddr) -> RestClient {
        let server = rocketchat::ServerUrl::parse(&format!("http://{addr}")).unwrap();
        RestClient::new(server, &crate::session::tls_for(&[]).unwrap()).unwrap()
    }

    /// Stands for the system's mark: a file next to the marked one.
    fn note_mark(path: &Path) {
        std::fs::write(noted(path), b"").unwrap();
    }

    fn noted(path: &Path) -> PathBuf {
        let mut p = path.as_os_str().to_owned();
        p.push(".marked");
        p.into()
    }

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).map_or_else(
            |_| Vec::new(),
            |d| {
                d.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            },
        )
    }

    fn channel() -> iced::futures::channel::mpsc::Sender<DlEvent> {
        // Without its receiver: progress goes nowhere and never waits.
        iced::futures::channel::mpsc::channel(16).0
    }

    const SMALL: Limits = Limits {
        over_announced: 1000,
        foreign: 100_000,
    };

    #[test]
    fn a_body_has_two_ends() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let check = |size, announced, own| match LIMITS.check(size, announced, own) {
            Ok(()) => "goes on",
            Err(DlError::OverAnnounced) => "over announced",
            Err(DlError::ForeignLimit) => "foreign limit",
            Err(_) => "other",
        };
        for (size, announced, own, want) in [
            (OVER_ANNOUNCED + 10, Some(10), true, "goes on"),
            (OVER_ANNOUNCED + 11, Some(10), true, "over announced"),
            (OVER_ANNOUNCED + 11, Some(10), false, "over announced"),
            (100 * GIB, None, true, "goes on"),
            (100 * GIB, Some(100 * GIB), true, "goes on"),
            (2 * GIB, None, false, "goes on"),
            (2 * GIB + 1, None, false, "foreign limit"),
            (2 * GIB + 1, Some(100 * GIB), false, "foreign limit"),
            (u64::MAX, Some(u64::MAX), true, "goes on"),
        ] {
            assert_eq!(
                check(size, announced, own),
                want,
                "{size} {announced:?} {own}"
            );
        }
    }

    #[tokio::test]
    async fn a_body_larger_than_announced_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let part = staging_file(dir.path()).await.unwrap();
        let file = tokio::fs::File::create(&part).await.unwrap();
        let body = Body {
            announced: Some(5000),
            own: true,
            limits: SMALL,
        };
        // Ends by itself far behind the limit, so that a body that is not
        // stopped fails the test instead of filling the disk.
        let mut read = 0;
        let pieces = std::iter::repeat_with(|| {
            read += 1;
            Ok::<_, std::convert::Infallible>([0u8; 1000])
        })
        .take(1000);
        let r = body
            .save(
                iced::futures::stream::iter(pieces),
                file,
                &part,
                None,
                &mut channel(),
            )
            .await;
        assert_eq!(r, Err(error_text(&DlError::OverAnnounced)));
        assert_eq!(read, 7, "5000 bytes and the 1000 over them, then one more");
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn a_foreign_host_ends_at_the_limit() {
        // 1.6 MB, sixteen times the limit.
        let endless = serve("", 100).await;
        let announced = serve("Content-Length: 1638400\r\n", 100).await;
        let cache = tempfile::tempdir().unwrap();
        let picked = tempfile::tempdir().unwrap();
        let rules = Rules {
            limits: SMALL,
            staging: Some(cache.path().join("downloads")),
            mark: note_mark,
        };
        let rest = client(endless);
        for url in [
            // The workspace's host, but none of its file routes.
            format!("http://{endless}/elsewhere/a.pdf"),
            format!("http://{announced}/file-upload/x/a.pdf"),
        ] {
            for target in [Target::Chosen, Target::Private] {
                let path = picked.path().join("a.pdf");
                let r = run(&rest, &url, &path, target, &rules, &mut channel()).await;
                assert_eq!(r, Err(error_text(&DlError::ForeignLimit)), "{url}");
                assert_eq!(names(picked.path()), [""; 0], "{url}");
                assert_eq!(names(&cache.path().join("downloads")), [""; 0], "{url}");
            }
        }
        // A file of the workspace itself is taken whole.
        let path = picked.path().join("own.pdf");
        let url = format!("http://{endless}/file-upload/x/own.pdf");
        run(&rest, &url, &path, Target::Chosen, &rules, &mut channel())
            .await
            .unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 1_638_400);
    }

    #[tokio::test]
    async fn saved_files_carry_the_web_mark() {
        let addr = serve("", 1).await;
        let rest = client(addr);
        let url = format!("http://{addr}/file-upload/x/a.pdf");
        for target in [Target::Chosen, Target::Private] {
            let cache = tempfile::tempdir().unwrap();
            let picked = tempfile::tempdir().unwrap();
            let path = picked.path().join("a.pdf");
            let mut rules = Rules {
                limits: LIMITS,
                staging: Some(cache.path().join("downloads")),
                mark: note_mark,
            };
            run(&rest, &url, &path, target, &rules, &mut channel())
                .await
                .unwrap();
            assert!(path.exists());
            assert!(noted(&path).exists(), "{target:?}");
            // The staged file has it before it is moved.
            let staged = names(&cache.path().join("downloads"));
            assert_eq!(
                staged
                    .iter()
                    .filter(|n| n.ends_with(".part.marked"))
                    .count(),
                usize::from(target == Target::Chosen),
                "{staged:?}"
            );
            // The system's own mark.
            std::fs::remove_file(&path).unwrap();
            rules.mark = Rules::app().mark;
            run(&rest, &url, &path, target, &rules, &mut channel())
                .await
                .unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 16 * 1024);
            #[cfg(any(windows, target_os = "macos"))]
            assert!(crate::desktop::origin::is_marked(&path), "{target:?}");
        }
    }

    /// The type a file is saved with is the last one of its full name, when
    /// that is a type that opens.
    #[test]
    fn the_saved_type_is_the_last_of_the_name() {
        let long = "a".repeat(236);
        for (name, saved) in [
            ("report.pdf".to_owned(), "pdf"),
            ("report.PDF".to_owned(), "PDF"),
            (format!("{long}.txt.pdf"), "pdf"),
            (format!("{long}.bin.pdf"), "pdf"),
            (format!("{}.docx", "\u{436}".repeat(400)), "docx"),
            ("a.p\u{200b}df".to_owned(), "pdf"),
            ("a.bin.pdf ".to_owned(), "pdf"),
        ] {
            let file = PathBuf::from(safe_file_name(&name));
            let ext = file.extension().and_then(|e| e.to_str());
            assert_eq!(ext, Some(saved), "{name:?}");
        }
        // A type too long to keep: none is saved, and the folder is shown.
        let odd = safe_file_name(&format!("{long}.txt.{}", "b".repeat(17)));
        assert_eq!(Path::new(&odd).extension(), None);
    }

    /// What happens to a file `path` that is there, by the types alone.
    fn opens(path: &str) -> bool {
        is_opened_type(Path::new(path))
    }

    #[test]
    fn everyday_types_open() {
        for name in [
            "a.pdf",
            "a.PDF",
            "a.docx",
            "a.xlsx",
            "a.pptx",
            "a.odt",
            "a.ods",
            "a.odp",
            "a.rtf",
            "a.epub",
            "a.png",
            "a.jpg",
            "a.jpeg",
            "a.gif",
            "a.webp",
            "a.heic",
            "a.mp3",
            "a.ogg",
            "a.wav",
            "a.m4a",
            "a.mp4",
            "a.webm",
            "a.mov",
            "a.mkv",
            "a.zip",
            "a.7z",
            "a.rar",
            "a.tar",
            "a.gz",
            "a.tgz",
            "a.tar.gz",
            "a.tar.xz",
            "a.tar.bz2",
            "a.tar.zst",
            "a.txt",
            "a.log",
            "a.md",
            "a.csv",
            "a.json",
            "a.yml",
            // A copy of the notices (macOS opens one).
            "THIRD-PARTY-NOTICES.txt",
            // A compressed file of a listed type; numbers, dates and words.
            "a.pdf.gz",
            "a.txt.ZIP",
            "a 24.12.2026.zip",
            "a-1.2.zip",
            "v1.0-rc.gz",
            "Mr. Smith.zip",
            "a.exe.pdf",
        ] {
            assert!(opens(name), "{name}");
        }
    }

    #[test]
    fn only_listed_types_open() {
        for t in OPENED_TYPES.iter().flat_map(|(_, types)| types.iter()) {
            assert_eq!(*t, t.to_ascii_lowercase());
            assert!(opens(&format!("a.{t}")), "{t}");
            assert!(!opens(&format!("a.{t}.exe")), "{t}");
        }
        assert!(WRAPPING_TYPES.iter().all(|t| is_listed(t)));
        for name in [
            // Programs, scripts, installers, shortcuts, settings.
            "a.exe",
            "a.EXE",
            "a.scr",
            "a.com",
            "a.bat",
            "a.cmd",
            "a.ps1",
            "a.vbs",
            "a.js",
            "a.jse",
            "a.wsf",
            "a.hta",
            "a.msi",
            "a.msix",
            "a.appinstaller",
            "a.lnk",
            "a.url",
            "a.scf",
            "a.reg",
            "a.inf",
            "a.cpl",
            "a.dll",
            "a.jar",
            "a.jnlp",
            "a.chm",
            "a.sh",
            "a.run",
            "a.py",
            "a.desktop",
            "a.AppImage",
            "a.deb",
            "a.rpm",
            "a.flatpakref",
            "a.app",
            "a.command",
            "a.terminal",
            "a.workflow",
            "a.scpt",
            "a.webloc",
            "a.inetloc",
            "a.fileloc",
            "a.pkg",
            "a.mobileconfig",
            "a.apk",
            "a.library-ms",
            "a.search-ms",
            "a.settingcontent-ms",
            "a.theme",
            "a.rdp",
            "a.xpi",
            // Pages a browser runs.
            "a.html",
            "a.htm",
            "a.xhtml",
            "a.mht",
            "a.svg",
            "a.svgz",
            "a.xml",
            "a.xsl",
            // Documents that can hold macros.
            "a.doc",
            "a.dot",
            "a.docm",
            "a.dotm",
            "a.xls",
            "a.xlt",
            "a.xlsm",
            "a.xltm",
            "a.xlsb",
            "a.xlam",
            "a.xll",
            "a.slk",
            "a.iqy",
            "a.ppt",
            "a.pps",
            "a.pptm",
            "a.ppsm",
            "a.ppam",
            "a.one",
            "a.accdb",
            "a.mdb",
            // Types Linux does not know by their extension everywhere.
            "a.weba",
            "a.jfif",
            "a.toml",
            // Types of two extensions.
            "a.img.xz",
            "a.IMG.XZ",
            ".img.xz",
            "a.raw-disk-image.xz",
            "a.svg.gz",
            "a.ps.gz",
            "a.ps.bz2",
            "a.fonts.zip",
            "a.html.zst",
            "a.exe.zip",
            // Disk images, playlists, mail.
            "a.iso",
            "a.img",
            "a.dmg",
            "a.vhd",
            "a.vhdx",
            "a.m3u",
            "a.pls",
            "a.asx",
            "a.eml",
            "a.msg",
            // Windows Media: it can carry commands for the player.
            "a.wmv",
            "a.wma",
            "a.asf",
            // Unknown, none, or not where the system would look for it.
            "a.xyz",
            "a",
            "a.",
            "a.pdf.",
            "a.pdf ",
            ".pdf",
            "pdf",
        ] {
            assert!(!opens(name), "{name}");
        }
        // The media the app opens itself.
        for mime in [
            "audio/mpeg",
            "audio/ogg",
            "audio/opus",
            "audio/wav",
            "audio/webm",
            "audio/mp4",
            "audio/aac",
            "audio/flac",
            "video/mp4",
            "video/webm",
            "video/ogg",
            "video/quicktime",
            "video/x-matroska",
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "image/bmp",
        ] {
            assert!(opens(&format!("a.{}", media_ext(mime).unwrap())), "{mime}");
        }
    }

    /// A file that only got its folder shown is told of, and so is one that
    /// is gone (no folder is opened for it).
    #[test]
    fn opening_says_what_was_not_opened() {
        thread_local!(static CALLS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });
        fn call(what: &str, p: &Path) -> Result<(), String> {
            let name = p.file_name().unwrap().to_string_lossy();
            CALLS.with_borrow_mut(|c| c.push(format!("{what} {name}")));
            Ok(())
        }
        let opener = Opener {
            open: |p| call("open", p),
            reveal: |p| call("reveal", p),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for name in ["a.pdf", "a.doc", "NOTICES"] {
            std::fs::write(path(name), b"x").unwrap();
        }
        for name in ["p.png", "p.ogg", "p.opus", "p.json", "p.pdf"] {
            std::fs::write(path(name), b"MZ\x90\0\x03").unwrap();
        }
        for (name, start) in [("s.png", "\x7fPNG"), ("s.ogg", "OggS"), ("s.txt", "M")] {
            std::fs::write(path(name), start).unwrap();
        }
        std::fs::write(path("empty.txt"), b"").unwrap();
        std::fs::create_dir(path("themes.d")).unwrap();
        let shown = Err(crate::i18n::t!("room_render.shown_in_folder").into_owned());
        for (name, want, called) in [
            ("a.pdf", Ok(()), Some("open a.pdf")),
            ("p.png", shown.clone(), Some("reveal p.png")),
            ("p.ogg", shown.clone(), Some("reveal p.ogg")),
            ("p.opus", shown.clone(), Some("reveal p.opus")),
            ("p.json", shown.clone(), Some("reveal p.json")),
            ("p.pdf", shown.clone(), Some("reveal p.pdf")),
            ("s.png", Ok(()), Some("open s.png")),
            ("s.ogg", Ok(()), Some("open s.ogg")),
            ("s.txt", Ok(()), Some("open s.txt")),
            ("empty.txt", Ok(()), Some("open empty.txt")),
            ("a.doc", shown, Some("reveal a.doc")),
            ("NOTICES", Ok(()), Some("open NOTICES")),
            ("themes.d", Ok(()), Some("open themes.d")),
            ("gone.pdf", Err(String::new()), None),
            ("gone.doc", Err(String::new()), None),
        ] {
            let got = open_or_reveal(&path(name), Some(&path("NOTICES")), &opener);
            assert_eq!(got, want, "{name}");
            let calls = CALLS.take();
            assert_eq!(calls.first().map(String::as_str), called, "{name}");
            assert!(calls.len() <= 1, "{calls:?}");
        }
        let failing = Opener {
            open: |_| Err("secret".to_owned()),
            reveal: |_| Err("secret".to_owned()),
        };
        for name in ["a.pdf", "a.doc"] {
            assert_eq!(
                open_or_reveal(&path(name), None, &failing),
                Err(String::new())
            );
        }
    }

    #[test]
    fn media_purge() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("media");
        std::fs::create_dir_all(dir.join("e2e")).unwrap();
        let old = dir.join("old.mp4");
        let fresh = dir.join("fresh.mp4");
        std::fs::write(&old, b"x").unwrap();
        std::fs::write(&fresh, b"x").unwrap();
        std::fs::write(dir.join("e2e").join("d.mp4"), b"x").unwrap();
        let past = std::time::SystemTime::now() - MEDIA_TTL - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        purge_media(&dir, true);
        assert!(!old.exists());
        assert!(fresh.exists());
        purge_media(&dir, false);
        assert!(!dir.exists());
    }

    #[test]
    fn media_types_are_allow_listed() {
        assert_eq!(media_ext("video/mp4"), Some("mp4"));
        assert_eq!(media_ext("Audio/OGG; codecs=opus"), Some("ogg"));
        // `weba` is unknown to the Linux type table.
        assert_eq!(media_ext("audio/webm"), Some("webm"));
        assert_eq!(media_ext("application/java-archive"), None);
        assert_eq!(media_ext("application/x-desktop"), None);
        assert_eq!(media_ext("text/html"), None);
        assert_eq!(
            image_ext_from_url("https://x/a/b.PNG?rc_uid=1"),
            Some("png")
        );
        assert_eq!(image_ext_from_url("https://x/a/b.svg"), None);
        let dir = Path::new("/cache/media");
        let a = media_path(dir, "mp4");
        assert_eq!(a.parent(), Some(dir));
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert_ne!(a, media_path(dir, "mp4"));
        assert_eq!(
            media_dir(Some(Path::new("/c/rustket/images"))),
            Some(PathBuf::from("/c/rustket/media"))
        );
    }
}
