//! Files of the room (`channels.files` / `groups.files` / `im.files`) with a
//! type filter, name search and download through a save dialog.

use std::collections::HashSet;

use crate::i18n::t;
use iced::widget::{column, mouse_area, row, scrollable};
use iced::{Alignment, Element, Length, Task};
use rocketchat::models::Paginated;
use rustket_core::e2e::memory::Why;
use rustket_core::workspace::Changes;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, font_medium};
use rustket_ui::widget::{ellipsis, icon_button, text};

use super::api::{self, FILE_TYPES, FileItem, PAGE};
use super::common;
use super::debounce;
use super::paged::{LoadState, PageReq, Paged};
use crate::e2e::outgoing::room_search_block;
use crate::e2e::room::{Searched, search_note};
use crate::error::Res;
use crate::room::render::{FileRef, RenderMsg, Transfer};
use crate::room::timeline::pictures::{self, Row};
use crate::room::timeline::{Viewer, ViewerMsg};
use crate::room::{Action, UpdateCtx, ViewCtx};

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    /// The person agreed to readable text in the room ([`search_note`]).
    Agree,
    Search(u64),
    Type(Option<&'static str>),
    Page(PageReq, Res<Paginated<FileItem>>),
    More,
    Retry,
    /// Downloads, media and the image lightbox (shared with the timeline).
    View(ViewerMsg),
    /// The files around the shown one ([`Files::check_shown`]), from an offset.
    Checked(Box<FileItem>, u64, Res<Paginated<FileItem>>),
}

/// The question whether the server still has the shown file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Check {
    #[default]
    None,
    Asked,
    /// Another message was deleted since it was asked.
    AskAgain,
}

#[derive(Default)]
pub struct Files {
    query: String,
    query_seq: u64,
    type_group: Option<&'static str>,
    list: Paged<FileItem>,
    viewer: Viewer,
    check: Check,
}

/// Whether `page`, the files from `offset` on (newest first), shows that `file`
/// is not among them: it is not there and older and newer ones are.
fn is_missing(file: &FileItem, offset: u64, page: &Paginated<FileItem>) -> bool {
    let items = &page.items;
    // One that could not be read may be the one looked for.
    if page.raw_len != items.len() || items.iter().any(|f| f.id == file.id) {
        return false;
    }
    let Some(at) = file.uploaded_at else {
        return false;
    };
    let time = |f: Option<&FileItem>| f.and_then(|f| f.uploaded_at);
    let newer = offset == 0 || time(items.first()).is_some_and(|t| t > at);
    let older = (items.len() as u64) < PAGE || time(items.last()).is_some_and(|t| t < at);
    newer && older
}

/// `1.5 MB`-style size with translated units.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = [
        "room_panel.size_b",
        "room_panel.size_kb",
        "room_panel.size_mb",
        "room_panel.size_gb",
    ];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let unit = t!(UNITS[u]);
    if u == 0 {
        format!("{bytes} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

fn type_label(t: Option<&str>) -> String {
    match t {
        None => t!("room_panel.all"),
        Some("image") => t!("room_panel.files_images"),
        Some("video") => t!("room_panel.files_videos"),
        Some("audio") => t!("room_panel.files_audio"),
        Some("text") => t!("room_panel.files_texts"),
        _ => t!("room_panel.files_other"),
    }
    .into_owned()
}

fn file_icon(f: &FileItem) -> Icon {
    match f.type_group.as_deref() {
        Some("image") => Icon::Image,
        Some("video") => Icon::Video,
        Some("audio") => Icon::Mic,
        Some("text") => Icon::FileText,
        _ => Icon::File,
    }
}

impl Files {
    pub fn activate(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        self.reload(ctx)
    }

    fn reload(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let req = self.list.reset();
        self.fetch(req, ctx)
    }

    fn fetch(&self, req: PageReq, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        self.ask(self.list.span(req), ctx, move |r| Msg::Page(req, r))
    }

    /// `count` files of the list from `offset` on.
    fn ask(
        &self,
        (offset, count): (u64, u64),
        ctx: &UpdateCtx<'_>,
        then: impl FnOnce(Res<Paginated<FileItem>>) -> Msg + Send + 'static,
    ) -> Action<Msg> {
        let t = ctx
            .workspace
            .room(ctx.rid)
            .map(|e| e.room_type())
            .unwrap_or_default();
        // The names of an encrypted room's files are not the server's to know.
        let q = match room_search_block(ctx.workspace, ctx.rid) {
            Some(_) => String::new(),
            None => self.query.clone(),
        };
        let (rid, tg) = (ctx.rid.to_owned(), self.type_group);
        Action::task(ctx.rest_task(
            move |rest| api::files(rest, t, rid, tg, q, offset, count),
            then,
        ))
    }

    /// A room that turned encrypted loses the name typed. The files of deleted
    /// messages go.
    pub fn on_changes(&mut self, changes: &Changes, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let a = Action::task(self.forget_query(ctx));
        let of_room = || changes.deleted.values().filter(|d| d.rid == ctx.rid);
        if of_room().next().is_none() {
            return a;
        }
        let files: HashSet<&str> = of_room()
            .flat_map(|d| d.files.iter().flatten())
            .map(String::as_str)
            .collect();
        self.drop_files(&files);
        let a = a.and(self.serve_viewer(ctx));
        // A file does not say of which message it is.
        if of_room().any(|d| d.files.is_none()) {
            a.and(self.check_shown(ctx))
        } else {
            a
        }
    }

    fn drop_files(&mut self, gone: &HashSet<&str>) {
        self.list.remove(|f| &f.id, gone);
        self.viewer.note_deleted(|id| gone.contains(id));
    }

    /// A message nothing is known of was deleted: asks the server whether the
    /// file in the viewer was in it, one question at a time.
    fn check_shown(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let Some(mid) = self.viewer.shown_mid() else {
            return Action::none();
        };
        let Some(at) = self.list.items.iter().position(|f| f.id == mid) else {
            return Action::none();
        };
        if self.check != Check::None {
            self.check = Check::AskAgain;
            return Action::none();
        }
        self.check = Check::Asked;
        let file = Box::new(self.list.items[at].clone());
        // The middle of a page, as files may have come and gone.
        let offset = (at as u64).saturating_sub(PAGE / 2);
        self.ask((offset, PAGE), ctx, move |r| Msg::Checked(file, offset, r))
    }

    /// Once the names are not searched any more the field is gone, and what
    /// was typed with it: the files are listed without it.
    fn forget_query(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        if self.query.is_empty() || room_search_block(ctx.workspace, ctx.rid).is_none() {
            return Task::none();
        }
        self.query.clear();
        // A search that waits for the typing pause is over.
        self.query_seq += 1;
        self.reload(ctx).task
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        let forgotten = self.forget_query(ctx);
        let a = self.handle(msg, ctx);
        let viewer = self.serve_viewer(ctx);
        Action::task(forgotten).and(a).and(viewer)
    }

    /// Tells the open lightbox which pictures the list has, takes it off a
    /// deleted one and loads the next page when it asks for one.
    fn serve_viewer(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let asked = self.load_for_viewer(ctx);
        if self.viewer.goes_along() && self.list.loaded {
            let row = Row {
                pictures: pictures::of_files(&self.list.items, ctx.server),
                older: self.list.older(),
                ..Row::default()
            };
            self.viewer.follow(row, ctx);
        }
        let left = self.viewer.leave_deleted(ctx);
        let task = Task::batch([asked, self.load_for_viewer(ctx)]);
        left.into_iter().fold(Action::task(task), Action::with)
    }

    fn load_for_viewer(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        if !self.viewer.take_page() {
            return Task::none();
        }
        let more = self.list.begin_more();
        more.map_or_else(Task::none, |req| self.fetch(req, ctx).task)
    }

    fn handle(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Agree => {
                ctx.workspace.agree_to_readable(ctx.rid, Why::RoomOff);
                Action::none()
            }
            // The field was there when it was typed.
            Msg::Query(_) if room_search_block(ctx.workspace, ctx.rid).is_some() => Action::none(),
            Msg::Query(q) => {
                self.query = q;
                self.query_seq += 1;
                Action::task(debounce(Msg::Search(self.query_seq)))
            }
            Msg::Search(seq) if seq == self.query_seq => self.reload(ctx),
            Msg::Search(_) => Action::none(),
            Msg::Type(t) => {
                self.type_group = t;
                self.reload(ctx)
            }
            Msg::Page(req, r) => {
                let r = r.map(|mut p| {
                    crate::e2e::files::process_file_items(
                        ctx.workspace,
                        ctx.server,
                        ctx.rid,
                        &mut p.items,
                    );
                    p
                });
                let again = self.list.finish_new(req, r, |f| &f.id);
                again.map_or_else(Action::none, |req| self.fetch(req, ctx))
            }
            Msg::More => match self.list.begin_more() {
                Some(req) => self.fetch(req, ctx),
                None => Action::none(),
            },
            Msg::Retry => self.reload(ctx),
            Msg::View(m) => self.viewer.update(m, ctx).map(Msg::View),
            Msg::Checked(file, offset, r) => {
                let again = std::mem::take(&mut self.check) == Check::AskAgain;
                if r.is_ok_and(|page| is_missing(&file, offset, &page)) {
                    self.drop_files(&HashSet::from([file.id.as_str()]));
                }
                if again {
                    self.check_shown(ctx)
                } else {
                    Action::none()
                }
            }
        }
    }

    /// Whether [`Self::overlay`] shows something.
    pub fn has_overlay(&self) -> bool {
        self.viewer.image_open()
    }

    /// The image lightbox, if open, and the message that closes it.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(Element<'a, Msg>, Msg)> {
        self.viewer
            .overlay(ctx)
            .map(|e| (e.map(Msg::View), Msg::View(ViewerMsg::CloseImage)))
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let top = column![
            match room_search_block(ctx.workspace, ctx.rid) {
                Some(why) => search_note(ctx, why, Searched::FileNames, Msg::Agree),
                None => common::search_field(
                    &self.query,
                    t!("room_panel.search_files").into_owned(),
                    Msg::Query,
                ),
            },
            common::filter_pills(
                &FILE_TYPES.map(|t| (t, type_label(t))),
                self.type_group,
                Msg::Type,
            ),
        ]
        .spacing(SPACE_2)
        .padding([SPACE_3, SPACE_4]);
        let body: Element<'a, Msg> = match &self.list.state {
            LoadState::Loading => common::loading(),
            LoadState::Failed(e) if self.list.items.is_empty() => {
                common::error_state(e, Msg::Retry)
            }
            _ if self.list.loaded && self.list.items.is_empty() => {
                common::empty(Icon::Paperclip, t!("room_panel.no_files").into_owned())
            }
            _ => {
                let mut col = column![].spacing(0);
                for f in &self.list.items {
                    let mut meta = vec![human_size(f.size)];
                    if let Some(u) = f.user.as_ref().and_then(|u| u.username.clone()) {
                        meta.push(format!("@{u}"));
                    }
                    if f.uploaded_at.is_some() {
                        meta.push(common::time_label(f.uploaded_at, ctx));
                    }
                    let url = f.download_path().map(|p| ctx.server.absolute(p));
                    let file = url.as_ref().map(|url| FileRef {
                        mid: f.id.clone(),
                        url: url.clone(),
                        name: f.name.clone(),
                        size: Some(f.size),
                        mime: f.mime.clone(),
                    });
                    let transfer = url
                        .as_deref()
                        .and_then(|u| self.viewer.render.transfer(&f.id, u));
                    match transfer {
                        Some(Transfer::Running { received, total }) => {
                            let total = total.unwrap_or(f.size);
                            meta = vec![
                                t!(
                                    "room_panel.file_downloading",
                                    received = human_size(*received),
                                    total = human_size(total)
                                )
                                .into_owned(),
                            ];
                        }
                        Some(Transfer::Failed(e)) => meta = vec![e.clone()],
                        _ => {}
                    }
                    let action = match (transfer, &file) {
                        (Some(Transfer::Done(path)), _) => icon_button(
                            Icon::FolderOpen,
                            Some(Msg::View(ViewerMsg::Render(RenderMsg::OpenFile(
                                path.clone(),
                            )))),
                            t!("room_panel.file_open"),
                        ),
                        (Some(Transfer::Running { .. }), _) => {
                            icon_button(Icon::Download, None, t!("room_panel.download"))
                        }
                        (_, Some(file)) => icon_button(
                            Icon::Download,
                            Some(Msg::View(ViewerMsg::Render(RenderMsg::Download(
                                file.clone(),
                            )))),
                            t!("room_panel.download"),
                        ),
                        (_, None) => icon_button(Icon::Download, None, t!("room_panel.download")),
                    };
                    // Images open in the lightbox, audio/video in the player.
                    let open = match (f.type_group.as_deref(), &file) {
                        (Some("image"), Some(_)) => {
                            crate::room::render::file_picture(f, ctx.server)
                                .map(|p| RenderMsg::OpenImage(p.image))
                        }
                        (Some("video" | "audio"), Some(file)) => {
                            Some(RenderMsg::Play(file.clone()))
                        }
                        _ => None,
                    };
                    let name: Element<'a, Msg> = match open {
                        Some(m) => mouse_area(
                            ellipsis(crate::room::render::file_label(&f.name))
                                .size(TEXT_BODY)
                                .font(font_medium())
                                .style(|theme| Some(rustket_ui::theme::tokens(theme).link)),
                        )
                        .interaction(iced::mouse::Interaction::Pointer)
                        .on_press(Msg::View(ViewerMsg::Render(m)))
                        .into(),
                        None => ellipsis(crate::room::render::file_label(&f.name))
                            .size(TEXT_BODY)
                            .font(font_medium())
                            .into(),
                    };
                    let line = row![
                        iced::widget::container(
                            icon::sized(file_icon(f), 20.0).style(style::text_secondary)
                        )
                        .padding(6)
                        .style(style::container_card),
                        column![
                            name,
                            text(meta.join(" · "))
                                .size(TEXT_CAPTION)
                                .style(style::text_hint),
                        ]
                        .width(Length::Fill),
                        action,
                    ]
                    .spacing(SPACE_3)
                    .align_y(Alignment::Center);
                    col = col.push(iced::widget::container(line).padding([SPACE_2, SPACE_4]));
                }
                col = col.push(common::load_more(
                    self.list.state == LoadState::LoadingMore,
                    self.list.has_more(),
                    Msg::More,
                ));
                scrollable(col)
                    .height(Length::Fill)
                    .style(style::scrollable)
                    .into()
            }
        };
        column![top, body].height(Length::Fill).into()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(11), "11 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }

    fn file(id: &str, at: i64) -> FileItem {
        FileItem {
            id: id.into(),
            name: format!("{id}.png"),
            type_group: Some("image".into()),
            path: Some(format!("/file-upload/{id}/{id}.png")),
            uploaded_at: rocketchat::RcDate::from_millis(at),
            ..Default::default()
        }
    }

    fn page(files: &[(&str, i64)], total: u64) -> Paginated<FileItem> {
        Paginated {
            raw_len: files.len(),
            count: files.len() as u64,
            items: files.iter().map(|(id, at)| file(id, *at)).collect(),
            offset: 0,
            total,
            refused: 0,
            dropped: 0,
        }
    }

    /// Only a page that would show the file tells that it is gone.
    #[test]
    fn a_file_is_missing_where_it_would_stand() {
        let b = file("b", 20);
        let full = |newest: i64, oldest: i64| {
            let mut p = page(&[("n", newest)], 99);
            p.items
                .extend((2..PAGE as i64).map(|i| file(&format!("f{i}"), oldest)));
            p.items.push(file("o", oldest));
            p.raw_len = p.items.len();
            p
        };
        assert!(is_missing(&b, 0, &page(&[("c", 30), ("a", 10)], 2)));
        assert!(is_missing(&b, 0, &page(&[], 0)));
        assert!(!is_missing(&b, 0, &page(&[("c", 30), ("b", 20)], 2)));
        assert!(is_missing(&b, 5, &full(30, 10)));
        assert!(!is_missing(&b, 5, &full(15, 10)), "it stands before");
        assert!(!is_missing(&b, 5, &full(30, 25)), "it stands after");
        let mut unread = page(&[("c", 30), ("a", 10)], 3);
        unread.raw_len = 3;
        assert!(!is_missing(&b, 0, &unread));
    }

    struct Rig {
        ws: rustket_core::Workspace,
        images: crate::images::Images,
        files: Files,
    }

    impl Rig {
        /// Files `c`, `b` (shown) and `a`.
        fn new() -> Self {
            let mut rig = Self {
                ws: rustket_core::Workspace::new(),
                images: crate::images::Images::new(None),
                files: Files::default(),
            };
            let all = [("c", 30), ("b", 20), ("a", 10)];
            let req = rig.files.list.reset();
            rig.files.list.finish(req, Ok(page(&all, 3)));
            rig.with(|files, ctx| {
                let b = crate::room::render::file_picture(&files.list.items[1], ctx.server);
                let open = RenderMsg::OpenImage(b.unwrap().image);
                files.update(Msg::View(ViewerMsg::Render(open)), ctx)
            });
            rig
        }

        /// The notices of what `f` does.
        fn with(&mut self, f: impl FnOnce(&mut Files, &mut UpdateCtx<'_>) -> Action<Msg>) -> usize {
            let sid = rustket_core::ServerId("s".into());
            let url = rocketchat::ServerUrl::parse("http://chat.test").unwrap();
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: &mut self.ws,
                session: None,
                images: &self.images,
                prefs: &Default::default(),
            };
            f(&mut self.files, &mut ctx).effects.len()
        }

        fn deleted(&mut self, id: &str) -> usize {
            self.with(|files, ctx| {
                ctx.workspace.apply_message_deleted("R1", id);
                let changes = ctx.workspace.take_changes();
                files.on_changes(&changes, ctx)
            })
        }

        fn shown(&self) -> Option<&str> {
            self.files.viewer.shown_mid()
        }
    }

    /// The files of a message held here go with it, and the viewer goes on.
    #[tokio::test]
    async fn the_files_of_a_deleted_message_go() {
        let mut rig = Rig::new();
        rig.ws.open_room("R1");
        for id in ["a", "b", "c"] {
            let m = serde_json::json!({"_id": format!("m{id}"), "rid": "R1", "msg": "",
                "ts": "2026-11-20T14:00:00.000Z", "u": {"_id": "b", "username": "bob"},
                "files": [{"_id": id, "name": "x.png"}]});
            rig.ws.apply_message(serde_json::from_value(m).unwrap());
        }
        rig.ws.take_changes();
        assert_eq!(rig.deleted("mb"), 1);
        assert_eq!(rig.shown(), Some("c"));
        assert_eq!(rig.deleted("mc"), 1);
        assert_eq!(rig.shown(), Some("a"));
        assert_eq!(rig.deleted("ma"), 1);
        assert_eq!(rig.shown(), None);
        assert_eq!(rig.files.check, Check::None, "nothing is asked");
    }

    /// A page read before a deletion does not bring the file back; one that may
    /// lack a file is asked for again.
    #[tokio::test]
    async fn a_page_under_way_keeps_to_the_deletions() {
        let mut rig = Rig::new();
        let req = rig.files.list.reset();
        rig.files
            .list
            .finish(req, Ok(page(&[("e", 50), ("d", 40)], 5)));
        rig.with(|files, ctx| files.update(Msg::More, ctx));
        let seq = req.seq;
        let answer = |rig: &mut Rig, offset: u64, files: &[(&str, i64)], total: u64| {
            let p = Ok(Paginated {
                offset,
                ..page(files, total)
            });
            rig.with(|f, ctx| f.update(Msg::Page(PageReq { seq, offset }, p), ctx))
        };
        rig.files.drop_files(&HashSet::from(["b"]));
        answer(&mut rig, 2, &[("c", 30), ("b", 20)], 5);
        rig.with(|files, ctx| files.update(Msg::More, ctx));
        rig.files.drop_files(&HashSet::from(["d"]));
        answer(&mut rig, 3, &[], 3);
        assert!(rig.files.list.is_busy(), "asked again");
        answer(&mut rig, 2, &[("a", 10)], 3);
        let ids: Vec<&str> = rig.files.list.items.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["e", "c", "a"]);
    }

    /// A message that was not held here is deleted, and the next page comes
    /// before anyone tells of it: no file is left out.
    #[tokio::test]
    async fn a_page_that_begins_too_late_is_asked_for_again() {
        let mut rig = Rig::new();
        let req = rig.files.list.reset();
        let first = page(&[("e", 50), ("d", 40)], 5);
        rig.files.list.finish(req, Ok(first));
        rig.with(|files, ctx| files.update(Msg::More, ctx));
        let req = PageReq { offset: 2, ..req };
        assert_eq!(rig.files.list.span(req), (1, PAGE + 1));
        let answer = |rig: &mut Rig, offset: u64, files: &[(&str, i64)]| {
            let p = Paginated {
                offset,
                ..page(files, 4)
            };
            rig.with(|f, ctx| f.update(Msg::Page(req, Ok(p)), ctx))
        };
        // Without "e".
        answer(&mut rig, 1, &[("b", 20), ("a", 10)]);
        assert!(rig.files.list.is_busy(), "asked again");
        assert_eq!(rig.files.list.span(req), (0, PAGE + 2));
        answer(&mut rig, 0, &[("d", 40), ("c", 30), ("b", 20), ("a", 10)]);
        let ids: Vec<&str> = rig.files.list.items.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["e", "d", "c", "b", "a"]);
        assert!(!rig.files.list.is_busy() && !rig.files.list.has_more());
    }

    /// Of a message that was not held here the server knows which file was its.
    #[tokio::test]
    async fn the_server_is_asked_about_an_unknown_message() {
        let mut rig = Rig::new();
        assert_eq!(rig.deleted("x"), 0);
        assert_eq!(rig.files.check, Check::Asked);
        assert_eq!(rig.deleted("y"), 0);
        assert_eq!(rig.files.check, Check::AskAgain, "one question at a time");
        let answer = |rig: &mut Rig, files: &[(&str, i64)]| {
            let b = Box::new(file("b", 20));
            let p = page(files, files.len() as u64);
            rig.with(|files, ctx| files.update(Msg::Checked(b, 0, Ok(p)), ctx))
        };
        assert_eq!(answer(&mut rig, &[("c", 30), ("b", 20), ("a", 10)]), 0);
        assert_eq!(rig.shown(), Some("b"));
        assert_eq!(rig.files.check, Check::Asked);
        assert_eq!(answer(&mut rig, &[("c", 30), ("a", 10)]), 1);
        assert_eq!(rig.shown(), Some("c"));
        assert_eq!(rig.files.check, Check::None);
        assert_eq!(rig.files.list.items.len(), 2);
    }
}
