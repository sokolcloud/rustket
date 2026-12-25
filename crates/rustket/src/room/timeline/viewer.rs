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
use super::transfer::{self, DlEvent};
use crate::images::ImageRequest;
use crate::room::panel::Kind;
use crate::room::render::{self, FileRef, ImageRef, RenderCtx, RenderMsg, RenderState, Transfer};
use crate::room::{Action, Effect, UpdateCtx, ViewCtx};

#[derive(Debug, Clone)]
pub enum ViewerMsg {
    Render(RenderMsg),
    CloseImage,
    ToggleZoom,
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
}

#[derive(Debug, Default)]
pub struct Viewer {
    pub render: RenderState,
    /// Hidden-word matches of a timeline's or thread's rows.
    pub(crate) collapse: super::list::CollapseCache,
    lightbox: Option<Lightbox>,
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
        ctx.images.want(ImageRequest {
            full: true,
            ..ImageRequest::new(ctx.server_id.clone(), image.url.clone())
        });
        self.lightbox = Some(Lightbox { image, zoom: false });
    }

    pub fn close_image(&mut self) {
        self.lightbox = None;
    }

    /// The lightbox, if open (shown as a modal by the room view).
    pub fn overlay(&self, ctx: &ViewCtx<'_>) -> Option<Element<'static, ViewerMsg>> {
        let lb = self.lightbox.as_ref()?;
        let (url, preview) = (&lb.image.url, &lb.image.preview);
        let shown = match ctx.images.get_full(ctx.server_id, url) {
            Some(full) => dialogs::Picture::Full(full),
            None => dialogs::Picture::Small {
                copy: ctx.images.peek(preview),
                failed: ctx.images.full_failed(url),
            },
        };
        Some(dialogs::lightbox(&lb.image, lb.zoom, shown))
    }

    pub fn update(&mut self, msg: ViewerMsg, ctx: &mut UpdateCtx<'_>) -> Action<ViewerMsg> {
        match msg {
            ViewerMsg::Render(r) => self.render_msg(r, ctx),
            ViewerMsg::CloseImage => {
                self.lightbox = None;
                Action::none()
            }
            ViewerMsg::ToggleZoom => {
                if let Some(lb) = &mut self.lightbox {
                    lb.zoom = !lb.zoom;
                }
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
                    Action::effect(toast_error(
                        t!("room_timeline.download_failed", name = f.name.as_str()).into_owned(),
                        e,
                    ))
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
            return Action::effect(toast_error(
                t!("room_timeline.download_failed", name = f.name.as_str()).into_owned(),
                t!("room_timeline.offline").into_owned(),
            ));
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
