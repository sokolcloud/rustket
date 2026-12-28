//! Interaction state of rendered message bodies, shared by every message
//! list (room timeline, thread, pinned/search/files panels): revealed
//! spoilers, collapsed attachments, downloads with progress, media opened
//! with the system player and the image lightbox. Links, mentions and
//! copies become [`Effect`]s.

use std::path::PathBuf;

use crate::i18n::t;
use iced::{Element, Task};
use rocketchat::models::Message as RcMessage;
use rustket_ui::widget::BannerKind;

use super::actions;
use super::dialogs;
use super::pictures::{Older, Row, Step, Walk, Way};
use super::transfer::{self, DlEvent};
use crate::images::ImageRequest;
use crate::room::panel::Kind;
use crate::room::render::{self, FileRef, ImageRef, RenderCtx, RenderMsg, RenderState, Transfer};
use crate::room::{Action, Effect, UpdateCtx, ViewCtx};

#[derive(Debug, Clone)]
pub enum ViewerMsg {
    Render(RenderMsg),
    CloseImage,
    /// To the picture before or after the shown one.
    Go(Way),
    ToggleZoom,
    /// The zoomed picture is moved or zoomed further while a step waits.
    Stay,
    /// Download the lightbox image privately and open it in the image viewer.
    OpenImageExternally,
    SaveImage,
    SaveTo(FileRef, Option<PathBuf>),
    Transfer(FileRef, DlEvent, bool),
    Opened(Result<(), String>),
}

#[derive(Debug, Clone, PartialEq)]
struct Lightbox {
    image: ImageRef,
    /// 1:1 with panning and wheel zoom instead of fit-to-window.
    zoom: bool,
    along: Along,
    /// The shown picture, once its message was deleted in a list that goes on
    /// by itself then ([`Viewer::leave_deleted`]).
    deleted: Option<ImageRef>,
}

/// Where the lightbox can go on to.
#[derive(Debug, Clone, PartialEq)]
enum Along {
    /// The list it was opened in has not said yet.
    Unknown,
    /// Its picture stands in no row.
    Alone,
    Row(Box<Walk>),
}

#[derive(Debug, Default)]
pub struct Viewer {
    pub render: RenderState,
    /// Hidden-word matches of a timeline's or thread's rows.
    pub(crate) collapse: super::list::CollapseCache,
    lightbox: Option<Lightbox>,
    /// The list is to load its next older page ([`Self::take_page`]).
    page: bool,
    /// The message the lightbox was left at ([`Self::take_last_seen`]).
    last_seen: Option<String>,
}

/// Whether `m` opens the lightbox (lists of several rooms remember the
/// room of the image it shows).
pub fn opens_image(m: &ViewerMsg) -> bool {
    matches!(m, ViewerMsg::Render(RenderMsg::OpenImage(_)))
}

fn toast_error(title: String, body: String) -> Effect {
    Effect::Toast(BannerKind::Error, title, body)
}

fn toast_ok(title: String) -> Effect {
    Effect::Toast(BannerKind::Success, title, String::new())
}

/// Characters of a file's name in a notice.
const NOTICE_NAME: usize = 60;

/// The name of a file in a notice, which may stand over another picture.
fn notice_name(name: &str) -> String {
    let mut name = render::file_label(name);
    if let Some((cut, _)) = name.char_indices().nth(NOTICE_NAME) {
        name.truncate(cut);
        name.push('…');
    }
    name
}

fn download_failed(f: &FileRef, why: String) -> Effect {
    let name = notice_name(&f.name);
    toast_error(
        t!("room_timeline.download_failed", name = name).into_owned(),
        why,
    )
}

impl Viewer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Render context for bodies of this list.
    pub fn rc<'a>(&'a self, ctx: &ViewCtx<'a>) -> RenderCtx<'a> {
        RenderCtx::from_view(ctx, &self.render)
    }

    /// The interactive body of `m`.
    pub fn body<'a>(&self, m: &RcMessage, ctx: &ViewCtx<'a>) -> Element<'static, ViewerMsg> {
        render::message_body_with(m, &RenderCtx::from_view(ctx, &self.render))
            .map(ViewerMsg::Render)
    }

    pub fn image_open(&self) -> bool {
        self.lightbox.is_some()
    }

    /// Shows `image` in the lightbox (fetched right away).
    pub fn open_image(&mut self, image: ImageRef, ctx: &UpdateCtx<'_>) {
        self.last_seen = None;
        self.page = false;
        self.lightbox = Some(Lightbox {
            image,
            zoom: false,
            along: Along::Unknown,
            deleted: None,
        });
        self.fetch(ctx);
    }

    pub fn close_image(&mut self) {
        self.lightbox = None;
    }

    #[cfg(test)]
    pub(crate) fn zoomed(&self) -> bool {
        self.lightbox.as_ref().is_some_and(|lb| lb.zoom)
    }

    fn walk(&self) -> Option<&Walk> {
        match &self.lightbox.as_ref()?.along {
            Along::Row(w) => Some(w),
            _ => None,
        }
    }

    /// Asks for the shown picture in full size and for the one a step ahead,
    /// and lets go of what is neither shown nor next to it.
    fn fetch(&self, ctx: &UpdateCtx<'_>) {
        let Some(lb) = &self.lightbox else {
            return;
        };
        let walk = self.walk();
        let ahead = walk.and_then(Walk::ahead).map(|p| p.image.url.as_str());
        let beside = walk.into_iter().flat_map(Walk::neighbours);
        let fetched = || std::iter::once(lb.image.url.as_str()).chain(ahead);
        ctx.images
            .keep_full(fetched(), beside.map(|p| p.image.url.as_str()));
        for url in fetched() {
            ctx.images.want(ImageRequest {
                full: true,
                ..ImageRequest::new(ctx.server_id.clone(), url.to_owned())
            });
        }
    }

    /// Whether the list the lightbox was opened in is asked for its pictures
    /// ([`Self::follow`]).
    pub(crate) fn goes_along(&self) -> bool {
        self.lightbox
            .as_ref()
            .is_some_and(|lb| lb.along != Along::Alone)
    }

    /// The pictures of the list the lightbox was opened in, as they are now.
    pub(crate) fn follow(&mut self, row: Row, ctx: &UpdateCtx<'_>) {
        let Some(lb) = &mut self.lightbox else {
            return;
        };
        match &mut lb.along {
            Along::Alone => {}
            Along::Unknown => {
                lb.along =
                    Walk::new(row, &lb.image).map_or(Along::Alone, |w| Along::Row(Box::new(w)));
            }
            Along::Row(w) => {
                if w.follow(row) == Step::Moved {
                    self.moved(ctx);
                }
            }
        }
    }

    /// The message (or file) of the shown picture.
    pub(crate) fn shown_mid(&self) -> Option<&str> {
        self.lightbox.as_ref().map(|lb| lb.image.mid.as_str())
    }

    /// Messages were deleted, `is` tells which.
    pub(crate) fn note_deleted(&mut self, is: impl Fn(&str) -> bool) {
        if let Some(lb) = &mut self.lightbox
            && lb.deleted.is_none()
            && is(&lb.image.mid)
        {
            lb.deleted = Some(lb.image.clone());
        }
    }

    /// Goes on from a picture whose message was deleted ([`Self::note_deleted`]),
    /// once the list was told ([`Self::follow`]); without another one the
    /// lightbox closes. The words that say so.
    pub(crate) fn leave_deleted(&mut self, ctx: &UpdateCtx<'_>) -> Option<Effect> {
        let lb = self.lightbox.as_mut()?;
        let deleted = lb.deleted.as_ref()?;
        let name = notice_name(&deleted.title);
        let step = match &mut lb.along {
            // The page that was waited for came.
            _ if deleted.mid != lb.image.mid => Some(Step::Moved),
            Along::Row(w) => w.leave(),
            Along::Unknown | Along::Alone => None,
        };
        match step {
            Some(Step::Stays) => return None,
            Some(Step::Load) => {
                self.page = true;
                return None;
            }
            Some(Step::Moved) => {
                lb.deleted = None;
                self.moved(ctx);
            }
            None => self.shut(ctx),
        }
        let gone = t!("room_timeline.image_gone").into_owned();
        Some(Effect::Toast(BannerKind::Info, gone, name))
    }

    fn shut(&mut self, ctx: &UpdateCtx<'_>) {
        if let Some(lb) = self.lightbox.take() {
            ctx.images.keep_full([lb.image.url.as_str()], []);
        }
    }

    fn go(&mut self, way: Way, ctx: &UpdateCtx<'_>) {
        let Some(Lightbox {
            along: Along::Row(w),
            deleted,
            ..
        }) = &mut self.lightbox
        else {
            return;
        };
        match w.step(way) {
            Step::Moved => {
                *deleted = None;
                self.moved(ctx);
            }
            Step::Load => self.page = true,
            Step::Stays => {}
        }
    }

    fn stay(&mut self) {
        if let Some(Lightbox {
            along: Along::Row(w),
            ..
        }) = &mut self.lightbox
        {
            w.stay();
        }
    }

    /// Another picture of the row is shown: from fit size, and with the page
    /// before it on its way when it is the oldest loaded one.
    fn moved(&mut self, ctx: &UpdateCtx<'_>) {
        if let Some(lb) = &mut self.lightbox
            && let Along::Row(w) = &lb.along
        {
            lb.image = w.shown().image.clone();
            lb.zoom = false;
            self.page |= w.older() == Some(Older::More);
        }
        self.fetch(ctx);
    }

    /// Whether the list has to load its next older page (told once).
    pub(crate) fn take_page(&mut self) -> bool {
        std::mem::take(&mut self.page)
    }

    /// The message of the picture the closed lightbox showed last, when it had
    /// gone on from the one it was opened with (told once).
    pub(crate) fn take_last_seen(&mut self) -> Option<String> {
        self.last_seen.take()
    }

    /// The lightbox, if open (shown as a modal by the room view).
    pub fn overlay(&self, ctx: &ViewCtx<'_>) -> Option<Element<'static, ViewerMsg>> {
        let lb = self.lightbox.as_ref()?;
        let (url, preview) = (&lb.image.url, &lb.image.preview);
        let walk = self.walk();
        let shown = if walk.is_some_and(Walk::is_gone) {
            dialogs::Picture::Gone
        } else if let Some(full) = ctx.images.get_full(ctx.server_id, url) {
            dialogs::Picture::Full(full)
        } else {
            dialogs::Picture::Small {
                copy: ctx.images.peek(preview),
                failed: ctx.images.full_failed(url),
            }
        };
        Some(dialogs::lightbox(&lb.image, lb.zoom, shown, walk))
    }

    pub fn update(&mut self, msg: ViewerMsg, ctx: &mut UpdateCtx<'_>) -> Action<ViewerMsg> {
        match msg {
            ViewerMsg::Render(r) => self.render_msg(r, ctx),
            ViewerMsg::CloseImage => {
                self.last_seen = self
                    .walk()
                    .filter(|w| w.has_moved() && !w.is_gone())
                    .map(|w| w.shown().image.mid.clone());
                self.shut(ctx);
                Action::none()
            }
            ViewerMsg::Go(way) => {
                self.go(way, ctx);
                Action::none()
            }
            ViewerMsg::ToggleZoom => {
                if let Some(lb) = &mut self.lightbox {
                    lb.zoom = !lb.zoom;
                }
                self.stay();
                Action::none()
            }
            ViewerMsg::Stay => {
                self.stay();
                Action::none()
            }
            ViewerMsg::OpenImageExternally => match &self.lightbox {
                Some(Lightbox { image, .. }) => {
                    let ext = image
                        .mime
                        .as_deref()
                        .and_then(transfer::media_ext)
                        .filter(|e| transfer::media_ext(&format!("image/{e}")).is_some())
                        .or_else(|| transfer::image_ext_from_url(&image.url));
                    let f = FileRef {
                        mid: image.mid.clone(),
                        url: image.url.clone(),
                        name: image.title.clone(),
                        size: None,
                        mime: image.mime.clone(),
                    };
                    self.open_privately(f, ext, ctx)
                }
                None => Action::none(),
            },
            ViewerMsg::SaveImage => match &self.lightbox {
                Some(Lightbox { image, .. }) => {
                    let f = FileRef {
                        mid: image.mid.clone(),
                        url: image.url.clone(),
                        name: if image.title.is_empty() {
                            "image".into()
                        } else {
                            image.title.clone()
                        },
                        size: None,
                        mime: image.mime.clone(),
                    };
                    self.render_msg(RenderMsg::Download(f), ctx)
                }
                None => Action::none(),
            },
            ViewerMsg::SaveTo(f, path) => match path {
                Some(p) => self.start_download(f, p, transfer::Target::Chosen, false, ctx),
                None => Action::none(),
            },
            ViewerMsg::Transfer(f, ev, open_after) => match ev {
                DlEvent::Progress(received, total) => {
                    self.render
                        .set_transfer(&f.mid, &f.url, Transfer::Running { received, total });
                    Action::none()
                }
                DlEvent::Done(path) => {
                    if open_after && crate::e2e::files::is_marked(&f.url) {
                        // Decrypted media is not kept on disk (removed later).
                        self.render.clear_transfer(&f.mid, &f.url);
                        return Action::task(Task::perform(
                            async move {
                                let r = transfer::open_path(path.clone()).await;
                                crate::e2e::files::delete_later(path);
                                r
                            },
                            ViewerMsg::Opened,
                        ));
                    }
                    self.render
                        .set_transfer(&f.mid, &f.url, Transfer::Done(path.clone()));
                    if open_after {
                        Action::task(Task::perform(transfer::open_path(path), ViewerMsg::Opened))
                    } else {
                        Action::effect(Effect::Downloaded(path))
                    }
                }
                DlEvent::Failed(e) => {
                    self.render
                        .set_transfer(&f.mid, &f.url, Transfer::Failed(e.clone()));
                    Action::effect(download_failed(&f, e))
                }
            },
            ViewerMsg::Opened(r) => match r {
                Ok(()) => Action::none(),
                Err(e) => {
                    Action::effect(toast_error(t!("room_timeline.open_failed").into_owned(), e))
                }
            },
        }
    }

    /// Handles an interaction inside a rendered body.
    pub fn render_msg(&mut self, r: RenderMsg, ctx: &mut UpdateCtx<'_>) -> Action<ViewerMsg> {
        if self.render.handle(&r) {
            return Action::none();
        }
        match r {
            RenderMsg::OpenUrl(u) => Action::effect(Effect::OpenUrl(u.to_string())),
            RenderMsg::OpenRoom(name) => match render::resolve_room(ctx.workspace, &name) {
                Some(rid) => Action::effect(Effect::OpenRoom(rid)),
                // Not joined: the web shows a preview; open the channel there.
                None => match actions::channel_url(ctx.server, ctx.workspace, &name) {
                    Some(url) => Action::effect(Effect::OpenUrl(url)),
                    None => Action::effect(toast_error(
                        t!("room_timeline.room_not_found", name = name.as_str()).into_owned(),
                        String::new(),
                    )),
                },
            },
            RenderMsg::OpenUser(u) => Action::effect(Effect::OpenPanel(Kind::UserInfo(u))),
            RenderMsg::Copy(s) => Action::task(iced::clipboard::write(s))
                .with(toast_ok(t!("room_timeline.copied").into_owned())),
            RenderMsg::OpenImage(image) => {
                self.open_image(image, ctx);
                Action::none()
            }
            RenderMsg::Download(f) => {
                let name = f.name.clone();
                Action::task(Task::perform(transfer::ask_save_path(name), move |p| {
                    ViewerMsg::SaveTo(f.clone(), p)
                }))
            }
            RenderMsg::Play(f) => {
                let ext = f.mime.as_deref().and_then(transfer::media_ext);
                if ext.is_none() {
                    // Not a known audio/video type: let the user save it.
                    return self.render_msg(RenderMsg::Download(f), ctx);
                }
                self.open_privately(f, ext, ctx)
            }
            RenderMsg::OpenFile(p) => {
                Action::task(Task::perform(transfer::open_path(p), ViewerMsg::Opened))
            }
            RenderMsg::ToggleSpoiler(..)
            | RenderMsg::ToggleCollapsed(..)
            | RenderMsg::ToggleExpanded(..)
            | RenderMsg::ShowMore(..) => Action::none(),
            RenderMsg::Call(a) => Action::effect(Effect::Call(a)),
            RenderMsg::UiKit(m) => Action::effect(Effect::UiKit(m)),
        }
    }

    /// Downloads `f` into a new private media file with extension `ext` (from
    /// an allow-list of media types) and opens it with the system handler.
    fn open_privately(
        &mut self,
        f: FileRef,
        ext: Option<&'static str>,
        ctx: &UpdateCtx<'_>,
    ) -> Action<ViewerMsg> {
        let mut dir = transfer::media_dir(ctx.images.disk_dir());
        let mut purge = Task::none();
        if crate::e2e::files::is_marked(&f.url) {
            dir = dir.map(|d| crate::e2e::files::private_media_dir(&d));
            purge = Task::perform(crate::e2e::files::purge_private_media(true), |_| {
                ViewerMsg::Opened(Ok(()))
            });
        }
        match (ext, dir) {
            (Some(ext), Some(dir)) => {
                let path = transfer::media_path(&dir, ext);
                let mut dl = self.start_download(f, path, transfer::Target::Private, true, ctx);
                dl.task = Task::batch([purge, dl.task]);
                dl
            }
            _ => Action::effect(toast_error(
                t!("room_timeline.unsupported_media").into_owned(),
                String::new(),
            )),
        }
    }

    fn start_download(
        &mut self,
        f: FileRef,
        path: PathBuf,
        target: transfer::Target,
        open_after: bool,
        ctx: &UpdateCtx<'_>,
    ) -> Action<ViewerMsg> {
        let Some(rest) = ctx.rest() else {
            let offline = t!("room_timeline.offline").into_owned();
            return Action::effect(download_failed(&f, offline));
        };
        self.render.set_transfer(
            &f.mid,
            &f.url,
            Transfer::Running {
                received: 0,
                total: f.size,
            },
        );
        let stream = transfer::download(rest, f.url.clone(), path, target);
        Action::task(Task::run(stream, move |ev| {
            ViewerMsg::Transfer(f.clone(), ev, open_after)
        }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::images::{Fetched, Images, Loaded};

    /// What `view` draws at 500 x 400: its texts, how many pixels are red and how
    /// many blue, and whether it goes on drawing (a spinner).
    fn seen(view: &dyn Fn() -> Element<'static, ViewerMsg>) -> (String, [usize; 2], bool) {
        use iced::window::{Event, RedrawRequest};
        use iced_runtime::user_interface::{Cache, State, UserInterface};
        let dir = tempfile::tempdir().unwrap();
        crate::tree_probe::shoot(view(), 500.0, 400.0, dir.path(), "a.png");
        let png = std::fs::read(dir.path().join("a.png")).unwrap();
        let (img, _) = crate::images::read(&png, 2_000, 1 << 24).unwrap();
        let of = |c: [u8; 3]| img.to_rgba8().pixels().filter(|p| p.0[..3] == c).count();
        let mut renderer = crate::tree_probe::renderer();
        let size = iced::Size::new(500.0, 400.0);
        let mut ui = UserInterface::build(view(), size, Cache::new(), &mut renderer);
        let frame = Event::RedrawRequested(std::time::Instant::now());
        let (state, _) = ui.update(
            &[iced::Event::Window(frame)],
            iced::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
        let State::Updated { redraw_request, .. } = state else {
            panic!("outdated");
        };
        let moves = redraw_request != RedrawRequest::Wait;
        let texts = crate::tree_probe::texts(view()).join("|");
        (texts, [of([255, 0, 0]), of([0, 0, 255])], moves)
    }

    fn picture(rgb: [u8; 3], side: u32) -> Loaded {
        let pixels = [rgb[0], rgb[1], rgb[2], 255].repeat((side * side) as usize);
        Loaded {
            handle: iced::widget::image::Handle::from_rgba(side, side, pixels),
            width: side,
            height: side,
        }
    }

    /// Opened, a picture is asked for in full size; until it comes, and when it
    /// cannot be fetched, the copy the message shows stands there.
    #[test]
    fn the_viewer_shows_the_small_copy_until_the_full_one_is_there() {
        rust_i18n::set_locale("en");
        let mut images = Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let server = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = rustket_core::Workspace::new();
        let image = ImageRef {
            mid: "m".into(),
            url: "http://localhost:3000/a.png".into(),
            preview: "http://localhost:3000/thumb-a.png".into(),
            title: "a.png".into(),
            mime: None,
        };
        let mut v = Viewer::new();
        let ctx = UpdateCtx {
            server_id: &sid,
            server: &server,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        v.open_image(image.clone(), &ctx);
        let look = |images: &Images| {
            seen(&|| {
                let ctx = ViewCtx {
                    server_id: &sid,
                    server: &server,
                    rid: "r",
                    workspace: &ws,
                    images,
                    prefs: &prefs,
                    connected: true,
                    panel: None,
                    uncovered: 0,
                    now: std::time::Instant::now(),
                };
                v.overlay(&ctx).unwrap()
            })
        };
        let full = |images: &mut Images| {
            let asked = images.take_wanted(|_| true);
            assert!(asked.iter().all(|r| r.full && r.url == image.url));
            asked.first().map(crate::images::ImageRequest::key)
        };
        let sentence = "The full picture couldn't be loaded";
        let key = full(&mut images).expect("asked for at once");
        let (texts, colors, moves) = look(&images);
        assert!(
            colors == [0, 0] && moves && !texts.contains(sentence),
            "{texts}"
        );
        let small = Ok(Fetched::Image(picture([255, 0, 0], 100)));
        images.finish(&sid, 0, image.preview.clone(), small);
        let (texts, colors, moves) = look(&images);
        assert!(colors[0] > 5_000 && moves, "{colors:?}");
        assert!(!texts.contains(sentence) && !texts.contains('×'), "{texts}");
        assert_eq!(full(&mut images), None, "is on its way");

        images.finish(&sid, 0, key.clone(), Err("gone".into()));
        let (texts, colors, moves) = look(&images);
        assert!(colors[0] > 5_000 && !moves, "{colors:?}");
        assert!(texts.contains(sentence), "{texts}");
        let whole = Ok(Fetched::Image(picture([0, 0, 255], 300)));
        images.finish(&sid, 0, key, whole);
        let (texts, colors, moves) = look(&images);
        assert!(colors[0] == 0 && colors[1] > 5_000 && !moves, "{colors:?}");
        assert!(texts.contains("300 × 300"), "{texts}");

        // Without a small copy; the view asks also when nobody did before.
        let mut images = Images::new(None);
        look(&images);
        let key = full(&mut images).expect("asked for by the view");
        images.finish(&sid, 0, key, Err("gone".into()));
        let (texts, colors, moves) = look(&images);
        assert!(texts.contains(sentence) && colors == [0, 0] && !moves);
        assert!(images.take_wanted(|_| true).is_empty());

        // An SVG is never drawn.
        let mut images = Images::new(None);
        look(&images);
        let key = full(&mut images).expect("asked for by the view");
        images.finish(&sid, 0, key, Ok(Fetched::Initials));
        let (texts, _, moves) = look(&images);
        assert!(texts.contains(sentence) && !moves, "{texts}");
    }

    /// The neighbour a step ahead is fetched after a step only, and given up
    /// when the person turns; no more than three stay decoded.
    #[test]
    fn a_step_fetches_the_one_ahead() {
        let mut images = Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let server = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = rustket_core::Workspace::new();
        let picture = |n: usize| render::Picture {
            image: ImageRef {
                mid: format!("m{n}"),
                url: format!("u{n}"),
                preview: String::new(),
                title: String::new(),
                mime: None,
            },
            size: None,
            ts: None,
        };
        let row = Row {
            pictures: (0..6).map(picture).collect(),
            ..Row::default()
        };
        let mut v = Viewer::new();
        // What goes out after `m`, and what still runs then.
        let mut after = |m: ViewerMsg, answer: &[&str]| {
            let opens = opens_image(&m);
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &server,
                rid: "r",
                workspace: &mut ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            let _ = v.update(m, &mut ctx);
            if opens {
                v.follow(row.clone(), &ctx);
            }
            let mut out: Vec<String> = images
                .take_wanted(|_| true)
                .iter()
                .map(|r| r.url.clone())
                .collect();
            out.sort();
            for r in answer {
                let full = ImageRequest {
                    full: true,
                    ..ImageRequest::new(sid.clone(), (*r).into())
                };
                images.finish(
                    &sid,
                    0,
                    full.key(),
                    Ok(Fetched::Image(self::picture([9; 3], 4))),
                );
            }
            (out.join(" "), images.fetching(), images.len())
        };
        let open = ViewerMsg::Render(RenderMsg::OpenImage(picture(1).image));
        let is = |s: &str, running, kept| (s.to_owned(), running, kept);
        assert_eq!(after(open, &["u1"]), is("u1", 0, 1));
        assert_eq!(after(ViewerMsg::Go(Way::Newer), &["u2"]), is("u2 u3", 1, 2));
        // Back: u3 is given up, and the one on the other side goes out.
        assert_eq!(after(ViewerMsg::Go(Way::Older), &["u0"]), is("u0", 0, 3));
        assert_eq!(after(ViewerMsg::Go(Way::Newer), &["u3"]), is("u3", 0, 3));
        assert_eq!(after(ViewerMsg::Go(Way::Newer), &["u4"]), is("u4", 0, 3));
        assert_eq!(after(ViewerMsg::Go(Way::Newer), &["u5"]), is("u5", 0, 3));
        // Closed, only the shown one is of use.
        assert_eq!(after(ViewerMsg::CloseImage, &[]), is("", 0, 1));
    }

    /// The buttons at the sides stand under the pointer and where the Tab key
    /// has gone, and do what they say.
    #[test]
    fn the_buttons_at_the_sides() {
        use iced::mouse::Cursor;
        use iced_runtime::user_interface::{Cache, UserInterface};
        rust_i18n::set_locale("en");
        let images = Images::new(None);
        let picture = |n: i64| render::Picture {
            image: ImageRef {
                mid: n.to_string(),
                url: n.to_string(),
                preview: String::new(),
                title: format!("{n}.png"),
                mime: None,
            },
            size: None,
            ts: Some(n),
        };
        let row = Row {
            pictures: (1..=3).map(picture).collect(),
            ..Row::default()
        };
        let walk = Walk::new(row, &picture(2).image).unwrap();
        let view = || {
            let none = dialogs::Picture::Small {
                copy: images.peek(""),
                failed: true,
            };
            dialogs::lightbox(&picture(2).image, false, none, Some(&walk))
        };
        let texts = crate::tree_probe::texts(view()).join("|");
        assert!(texts.contains("2 of 3"), "{texts}");
        if let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR") {
            crate::tree_probe::shoot_in(
                view(),
                800.0,
                500.0,
                dir.as_ref(),
                "lightbox_sides",
                rustket_ui::theme::Mode::Light,
                Some(iced::Point::new(400.0, 250.0)),
            );
        }
        let size = iced::Size::new(800.0, 500.0);
        let mut renderer = crate::tree_probe::renderer();
        // What a click at `x`, in the middle of the height, publishes.
        for (x, want) in [
            (40.0, Some(Way::Older)),
            (760.0, Some(Way::Newer)),
            (400.0, None),
        ] {
            let mut ui = UserInterface::build(view(), size, Cache::new(), &mut renderer);
            let at = iced::Point::new(x, 250.0);
            let mouse = iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left);
            let release = iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left);
            let mut out = Vec::new();
            for e in [
                iced::mouse::Event::CursorMoved { position: at },
                mouse,
                release,
            ] {
                let _ = ui.update(
                    &[iced::Event::Mouse(e)],
                    Cursor::Available(at),
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
            }
            let gone: Vec<_> = out
                .iter()
                .filter_map(|m| match m {
                    ViewerMsg::Go(w) => Some(*w),
                    _ => None,
                })
                .collect();
            assert_eq!(gone, Vec::from_iter(want), "{x}");
        }
        // Tab: the four tools of the header, then the two sides.
        let mut ui = UserInterface::build(view(), size, Cache::new(), &mut renderer);
        for _ in 0..5 {
            crate::tree_probe::run_operations(
                &mut ui,
                &renderer,
                rustket_ui::widget::focus_cycle::<()>(true).discard(),
            );
        }
        let mut out = Vec::new();
        let _ = ui.update(
            &[crate::tree_probe::enter()],
            Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut out,
        );
        assert!(matches!(out[..], [ViewerMsg::Go(Way::Older)]), "{out:?}");
    }

    /// A step that waits for an older page is forgotten when the person zooms,
    /// and when they move or zoom a zoomed picture meanwhile.
    #[test]
    fn a_waiting_step_is_not_made_under_the_hand() {
        use iced::mouse::{Button, Cursor, Event as Mouse, ScrollDelta};
        use iced_runtime::user_interface::{Cache, UserInterface};
        let images = Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let server = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = rustket_core::Workspace::new();
        let one = |n: i64| render::Picture {
            image: ImageRef {
                mid: n.to_string(),
                url: n.to_string(),
                preview: String::new(),
                title: String::new(),
                mime: None,
            },
            size: None,
            ts: Some(n),
        };
        let row = |from: i64, older| Row {
            pictures: (from..=6).map(one).collect(),
            older,
            ..Row::default()
        };
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &server,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let full = picture([9; 3], 300);
        let size = iced::Size::new(800.0, 500.0);
        let at = iced::Point::new(400.0, 250.0);
        let moved = Mouse::CursorMoved { position: at };
        let wheel = Mouse::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
        };
        let press = Mouse::ButtonPressed(Button::Left);
        // What `events` over the picture make of the step that waits.
        let mut shown_after = |zoom: bool, events: &[Mouse]| {
            let mut v = Viewer::new();
            v.open_image(one(5).image, &ctx);
            v.follow(row(5, Older::More), &ctx);
            if zoom {
                let _ = v.update(ViewerMsg::ToggleZoom, &mut ctx);
            }
            let _ = v.update(ViewerMsg::Go(Way::Older), &mut ctx);
            v.follow(row(5, Older::Loading), &ctx);
            assert!(v.walk().unwrap().waits());
            let mut out = Vec::new();
            let mut renderer = crate::tree_probe::renderer();
            let shown = dialogs::Picture::Full(&full);
            let view = dialogs::lightbox(&one(5).image, zoom, shown, v.walk());
            let mut ui = UserInterface::build(view, size, Cache::new(), &mut renderer);
            for e in events {
                let _ = ui.update(
                    &[iced::Event::Mouse(*e)],
                    Cursor::Available(at),
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
            }
            drop(ui);
            for m in out {
                let _ = v.update(m, &mut ctx);
            }
            v.follow(row(3, Older::More), &ctx);
            v.walk().unwrap().shown().ts
        };
        assert_eq!(shown_after(true, &[moved]), Some(4), "only looked at");
        assert_eq!(shown_after(false, &[moved, wheel, press]), Some(4));
        assert_eq!(shown_after(true, &[wheel]), Some(5));
        assert_eq!(shown_after(true, &[press]), Some(5));

        let mut v = Viewer::new();
        v.open_image(one(5).image, &ctx);
        v.follow(row(5, Older::More), &ctx);
        let _ = v.update(ViewerMsg::Go(Way::Older), &mut ctx);
        let _ = v.update(ViewerMsg::ToggleZoom, &mut ctx);
        v.follow(row(3, Older::More), &ctx);
        assert_eq!(v.walk().unwrap().shown().ts, Some(5));
        assert!(v.zoomed());
    }

    #[test]
    fn toggles_and_transfers() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = rustket_core::Workspace::new();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut v = Viewer::new();
        let k0 = v.render.key("m");
        let a = v.update(
            ViewerMsg::Render(RenderMsg::ToggleSpoiler("m".into(), 0)),
            &mut ctx,
        );
        assert!(a.effects.is_empty());
        assert!(v.render.is_revealed("m", 0));
        assert_ne!(v.render.key("m"), k0);
        // Images open the lightbox; closing it forgets it.
        let img = ImageRef {
            mid: "m".into(),
            url: "http://localhost:3000/a.png".into(),
            preview: "http://localhost:3000/small.png".into(),
            title: "a.png".into(),
            mime: Some("image/png".into()),
        };
        let _ = v.update(ViewerMsg::Render(RenderMsg::OpenImage(img)), &mut ctx);
        assert!(v.image_open());
        let _ = v.update(ViewerMsg::CloseImage, &mut ctx);
        assert!(!v.image_open());
        // Without a session a download fails right away with a toast.
        let f = FileRef {
            mid: "m".into(),
            url: "http://localhost:3000/f.pdf".into(),
            name: "f.pdf".into(),
            size: Some(10),
            mime: None,
        };
        let a = v.update(
            ViewerMsg::SaveTo(f.clone(), Some("/tmp/x".into())),
            &mut ctx,
        );
        assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
        // Progress events are recorded per message and URL.
        let _ = v.update(
            ViewerMsg::Transfer(f.clone(), DlEvent::Progress(5, Some(10)), false),
            &mut ctx,
        );
        assert_eq!(
            v.render.transfer("m", &f.url),
            Some(&Transfer::Running {
                received: 5,
                total: Some(10)
            })
        );
        let a = v.update(
            ViewerMsg::Transfer(f.clone(), DlEvent::Failed("x".into()), false),
            &mut ctx,
        );
        assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
        // A finished "Save as…" asks for the toast that shows the file.
        let saved = PathBuf::from("/tmp/x/f.pdf");
        let a = v.update(
            ViewerMsg::Transfer(f.clone(), DlEvent::Done(saved.clone()), false),
            &mut ctx,
        );
        assert!(matches!(a.effects.as_slice(), [Effect::Downloaded(p)] if *p == saved));
        assert_eq!(
            v.render.transfer("m", &f.url),
            Some(&Transfer::Done(saved.clone()))
        );
        // Mentions become effects.
        let a = v.update(
            ViewerMsg::Render(RenderMsg::OpenUser("bob".into())),
            &mut ctx,
        );
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::OpenPanel(Kind::UserInfo(u))] if u == "bob"
        ));
    }
}
