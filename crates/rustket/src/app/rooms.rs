//! Rooms: opening and closing room views, sidebar actions, threads, flags,
//! room effects and calls.

use std::time::Instant;

use crate::i18n::t;
use iced::Task;
use rustket_core::ServerId;
use rustket_core::find::forward_target;
use rustket_ui::widget::BannerKind;

use super::{App, Screen, components};
use crate::component;
use crate::error::Failure;
use crate::message::Message;
use crate::room::{self, RoomView, UpdateCtx, timeline};
use crate::workspace::ServerState;
use crate::workspace::sidebar;

impl App {
    /// The window has the focus (on X11 after the server confirmed it).
    pub(super) fn on_focus_gained(&mut self) {
        self.focused = true;
        self.retry_waiting(Instant::now());
    }

    /// Whether the user can be looking at the window: neither hidden nor
    /// minimized, and focused.
    pub(crate) fn window_in_use(&self) -> bool {
        self.focused && self.desktop.in_use()
    }

    /// Tells every room view whether it is on screen: the window is
    /// focused, its server is active and the server view is shown (not a
    /// page such as Settings or Administration, a view in place of the room
    /// area (`ServerState::room_area_taken`) or a dialog over it) and it is
    /// the server's active room. A room that
    /// becomes readable catches up on its read mark (`RoomView::set_visible`).
    pub(super) fn sync_room_visibility(&mut self) -> Task<Message> {
        let shown =
            self.window_in_use() && matches!(self.screen, Screen::Server) && self.modals.is_empty();
        let mut tasks = Vec::new();
        for (sid, s) in self.servers.iter_mut() {
            let server_shown = shown && self.active.as_ref() == Some(sid) && !s.room_area_taken();
            let epoch = s.generation;
            for (rid, rv) in s.rooms.iter_mut() {
                let visible = server_shown && s.active_room.as_deref() == Some(rid.as_str());
                let mut ctx = UpdateCtx {
                    server_id: &s.id,
                    server: &s.url,
                    rid,
                    workspace: &mut s.workspace,
                    session: s.session.as_ref(),
                    images: &self.images,
                    prefs: &self.config.ui,
                };
                let task = rv.set_visible(visible, &mut ctx);
                tasks.push(Self::room_task(sid, epoch, rid, task));
            }
        }
        Task::batch(tasks)
    }

    /// A result of the sidebar Threads loader; drops kept threads whose
    /// parent no longer exists from the config.
    pub(super) fn on_threads(
        &mut self,
        sid: ServerId,
        epoch: u64,
        m: crate::workspace::threads::Msg,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_current(epoch) {
            return Task::none();
        }
        let mut save = false;
        for out in s.threads.update(m, &mut s.workspace, Instant::now()) {
            match out {
                crate::workspace::threads::Out::Unkeep { rid, tmid } => {
                    tracing::debug!(%rid, %tmid, "kept thread not found: removed");
                    if let Some(e) = self.config.server_mut(&sid) {
                        save |= e.set_thread_kept(&rid, &tmid, false);
                    }
                }
            }
        }
        if save {
            self.save_config_unasked()
        } else {
            Task::none()
        }
    }

    /// A result of the flag sync; tells the user when it gave up.
    pub(super) fn on_flags(
        &mut self,
        sid: ServerId,
        epoch: u64,
        m: crate::workspace::flags::Msg,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_current(epoch) {
            return Task::none();
        }
        let outs = s.flags.update(m, Instant::now());
        let tasks: Vec<_> = outs
            .into_iter()
            .map(|out| match out {
                crate::workspace::flags::Out::Failed(f) => self.toast(
                    BannerKind::Error,
                    t!("sidebar.flags_sync_failed"),
                    f.user_text(),
                ),
            })
            .collect();
        Task::batch(tasks)
    }

    /// A push of the synced keys finished: each key takes its part.
    pub(super) fn on_service_pushed(
        &mut self,
        sid: ServerId,
        epoch: u64,
        o: crate::workspace::service_sync::Outcome,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_current(epoch) {
            return Task::none();
        }
        let parts = s.service_pushed(&o, Instant::now());
        let mut tasks = Vec::new();
        if let Some(m) = parts.flags {
            tasks.push(self.on_flags(sid.clone(), epoch, m));
        }
        if let Some(m) = parts.mention_groups {
            tasks.push(self.on_mention_groups(sid.clone(), epoch, m));
        }
        if let Some(m) = parts.later {
            tasks.push(self.on_later_sync(sid.clone(), epoch, m));
        }
        if let Some(m) = parts.reminders {
            tasks.push(self.on_reminder_sync(sid, epoch, m));
        }
        Task::batch(tasks)
    }

    /// A recovery of an unreadable service room ended, or its retry time
    /// came: the update that follows starts what is due (`after_update`).
    pub(super) fn on_service_recovery(
        &mut self,
        sid: ServerId,
        epoch: u64,
        m: crate::workspace::service_sync::RecoveryMsg,
    ) -> Task<Message> {
        use crate::workspace::service_sync::{RecoveryMsg, recovery_done, recovery_woken};
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_current(epoch) {
            return Task::none();
        }
        match m {
            RecoveryMsg::Done(o) => recovery_done(&mut s.service, &o, Instant::now()),
            RecoveryMsg::Wake { at } => recovery_woken(&mut s.service, at),
        }
        Task::none()
    }

    /// Applies a flag edit of the user: shown at once, stored on the server
    /// by the flag sync (`after_update` persists it until then).
    pub(super) fn set_flag(
        &mut self,
        sid: &ServerId,
        edit: rustket_core::flags::FlagEdit,
    ) -> Task<Message> {
        let (device, created) = self.config.ensure_device_id();
        let save = if created {
            self.save_config()
        } else {
            Task::none()
        };
        let Some(s) = self.servers.get_mut(sid) else {
            return save;
        };
        match s
            .flags
            .edit(&mut s.workspace, &edit, &device, Instant::now())
        {
            Ok(_) => save,
            Err(e) => {
                tracing::warn!(server = %sid, error = %e, "flag edit refused");
                let title = match e {
                    rustket_core::flags::FlagError::Full => t!("sidebar.flags_full"),
                    rustket_core::flags::FlagError::Budget => t!("sidebar.flags_full_recent"),
                    rustket_core::flags::FlagError::InvalidId => t!("sidebar.flag_failed"),
                };
                Task::batch([save, self.toast(BannerKind::Error, title, String::new())])
            }
        }
    }

    pub(super) fn on_sidebar(&mut self, sid: ServerId, m: sidebar::Message) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        match s.sidebar.update(m) {
            sidebar::Out::None => Task::none(),
            sidebar::Out::OpenRoom(rid) => self.open_room(&sid, &rid),
            sidebar::Out::ToggleSection(key) => {
                if !self.ui_state.collapsed_sections.remove(&key) {
                    self.ui_state.collapsed_sections.insert(key);
                }
                self.save_config()
            }
            sidebar::Out::Status(m) => self.on_status_menu(sid, m),
            sidebar::Out::Omni(m) => self.on_omni_sidebar(sid, m),
            sidebar::Out::Inbox(kind) => self.open_inbox(&sid, kind, false),
            sidebar::Out::Later => self.open_later(&sid, None, false),
            sidebar::Out::Drafts => self.open_drafts(&sid, false),
            sidebar::Out::Search => self.open_search(&sid, false),
            sidebar::Out::Directory => self.navigate(component::Nav::Directory),
            sidebar::Out::Create => self.navigate(component::Nav::CreateRoom(
                crate::dialogs::create_room::Kind::Channel,
            )),
            sidebar::Out::OpenThread { rid, tmid, head } => {
                // Unsaved admin settings: the click is replayed after
                // "Discard" (`Go::Room` would lose the head).
                let replay = sidebar::Message::OpenThread {
                    rid: rid.clone(),
                    tmid: tmid.clone(),
                };
                if head && !self.may_leave(Message::Sidebar(sid.clone(), replay)) {
                    return Task::none();
                }
                let open = self.go(crate::message::Go::Room {
                    sid: sid.clone(),
                    rid: rid.clone(),
                    tmid: Some(tmid.clone()),
                });
                if !head {
                    return open;
                }
                // In the view `go` opened (nothing when it opened none).
                let head = self.room_run(&sid, &rid, |rv, ctx| rv.show_thread_head(&tmid, ctx));
                Task::batch([open, head])
            }
            sidebar::Out::KeepThread { rid, tmid, keep } => {
                self.keep_thread(&sid, &rid, &tmid, keep)
            }
            sidebar::Out::StarThread { rid, tmid, on } => self.star_thread(&sid, rid, tmid, on),
            sidebar::Out::ThreadCall { rid, tmid, call } => {
                let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
                    return Task::none();
                };
                let (s2, room) = (sid.clone(), rid.clone());
                let before = matches!(call, sidebar::ThreadCall::MarkRoomRead)
                    .then(|| s.workspace.reading_here(&rid))
                    .flatten();
                let task = Task::perform(
                    async move {
                        rustket_core::unseen::over(before).await;
                        match call {
                            sidebar::ThreadCall::MarkRead => rest.read_thread(&tmid).await,
                            sidebar::ThreadCall::MarkRoomRead => {
                                rest.subscriptions_read_with(&rid, true).await
                            }
                            sidebar::ThreadCall::Unfollow => rest.unfollow_message(&tmid).await,
                        }
                        .map_err(Failure::from)
                    },
                    move |r| Message::SidebarThreadDone(s2.clone(), room.clone(), call, r),
                );
                self.answers(&sid, task)
            }
            sidebar::Out::Favorite { rid, on } => {
                let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
                    return Task::none();
                };
                let s2 = sid.clone();
                let task = Task::perform(
                    async move { rest.rooms_favorite(&rid, on).await.map_err(Failure::from) },
                    move |r| Message::SidebarFavoriteDone(s2.clone(), on, r),
                );
                self.answers(&sid, task)
            }
            sidebar::Out::Flag(edit) => self.set_flag(&sid, edit),
            sidebar::Out::Layout(e) => {
                let applied = rustket_core::sidebar_layout::apply(&mut self.config.ui, e);
                let mut changed = applied.changed;
                for key in &applied.dropped_collapse_keys {
                    changed |= self.ui_state.collapsed_sections.remove(key);
                }
                if changed {
                    self.save_config()
                } else {
                    Task::none()
                }
            }
            sidebar::Out::RefreshThreads => {
                s.threads.refresh(&s.workspace);
                Task::none()
            }
            sidebar::Out::RefreshStarred => {
                s.threads.refresh_starred(&s.workspace);
                Task::none()
            }
            sidebar::Out::OpenSettings { ungroup, flag } => {
                self.navigate(component::Nav::SidebarSettings { ungroup, flag })
            }
            sidebar::Out::ScrollBy(dy) => iced::widget::operation::scroll_by(
                sidebar::LIST_ID,
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: dy },
            ),
        }
    }

    /// Opens a room of a server: closes the previous room view (dropping its
    /// watch), creates the new one (timeline, watch, history, read mark).
    pub fn open_room(&mut self, sid: &ServerId, rid: &str) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        if s.workspace.room(rid).is_none() || s.drafts_dialog_open() {
            return Task::none();
        }
        s.omni.close_contact_center();
        s.close_main_view();
        if s.active_room.as_deref() == Some(rid) && s.rooms.contains_key(rid) {
            return Task::none();
        }
        let old: Vec<String> = s
            .rooms
            .keys()
            .filter(|r| r.as_str() != rid)
            .cloned()
            .collect();
        let mut closed = Vec::new();
        for r in old {
            if let Some(rv) = s.rooms.remove(&r) {
                closed.push(rv.close(&mut s.workspace, s.session.as_ref()).discard());
                crate::uikit::controller::room_closed(&mut s.workspace, &r);
            }
        }
        s.active_room = Some(rid.to_owned());
        let epoch = s.generation;
        let mut ctx = UpdateCtx {
            server_id: &s.id,
            server: &s.url,
            rid,
            workspace: &mut s.workspace,
            session: s.session.as_ref(),
            images: &self.images,
            prefs: &self.config.ui,
        };
        let (rv, action) = RoomView::open(&mut ctx);
        s.rooms.insert(rid.to_owned(), rv);
        let task = Self::room_task(sid, epoch, rid, action.task);
        if let Some(e) = self.config.server_mut(sid) {
            e.last_room = Some(rid.to_owned());
        }
        closed.extend([
            task,
            self.handle_effects(sid, rid, action.effects),
            self.save_config(),
        ]);
        Task::batch(closed)
    }

    pub(super) fn on_room(
        &mut self,
        sid: ServerId,
        epoch: u64,
        rid: String,
        m: room::Message,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_current(epoch) {
            // The result of a send still settles: the later messages of the
            // room wait for it.
            let Some(id) = m.sent_id() else {
                return Task::none();
            };
            if s.workspace.outbox_items().any(|i| i.message.id == id) {
                room::orphan_result(m, &sid, &rid, &mut s.workspace);
            } else {
                room::composer::outbox_forget_done(&sid, id);
            }
            return Task::none();
        }
        let Some(rv) = s.rooms.get_mut(&rid) else {
            // Uploads and thread replies outlive the room view: their
            // results still settle (a failed upload becomes a toast).
            let effects = room::orphan_result(m, &sid, &rid, &mut s.workspace);
            return self.handle_effects(&sid, &rid, effects);
        };
        let mut ctx = UpdateCtx {
            server_id: &s.id,
            server: &s.url,
            rid: &rid,
            workspace: &mut s.workspace,
            session: s.session.as_ref(),
            images: &self.images,
            prefs: &self.config.ui,
        };
        let action = rv.update(m, &mut ctx);
        let task = Self::room_task(&sid, epoch, &rid, action.task);
        Task::batch([task, self.handle_effects(&sid, &rid, action.effects)])
    }

    /// Runs `f` on the open room views of `sid` (all, or only `only`).
    pub(super) fn for_rooms(
        &mut self,
        sid: &ServerId,
        only: Option<&str>,
        f: impl Fn(&mut RoomView, &mut UpdateCtx<'_>) -> room::Action<room::Message>,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let epoch = s.generation;
        let mut tasks = Vec::new();
        for (rid, rv) in s.rooms.iter_mut() {
            if only.is_some_and(|o| o != rid) {
                continue;
            }
            let mut ctx = UpdateCtx {
                server_id: &s.id,
                server: &s.url,
                rid,
                workspace: &mut s.workspace,
                session: s.session.as_ref(),
                images: &self.images,
                prefs: &self.config.ui,
            };
            let action = f(rv, &mut ctx);
            tasks.push(Self::room_task(sid, epoch, rid, action.task));
        }
        Task::batch(tasks)
    }

    /// Drops the view of `rid` (the room stays in the workspace).
    fn close_room_view(&mut self, sid: &ServerId, rid: &str) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let typing = match s.rooms.remove(rid) {
            Some(rv) => rv.close(&mut s.workspace, s.session.as_ref()).discard(),
            None => Task::none(),
        };
        crate::uikit::controller::room_closed(&mut s.workspace, rid);
        if s.active_room.as_deref() == Some(rid) {
            s.active_room = None;
        }
        if let Some(e) = self.config.server_mut(sid)
            && e.last_room.as_deref() == Some(rid)
        {
            e.last_room = None;
            return Task::batch([typing, self.save_config()]);
        }
        typing
    }

    pub(crate) fn handle_effects(
        &mut self,
        sid: &ServerId,
        rid: &str,
        effects: Vec<room::Effect>,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        for e in effects {
            tasks.push(match e {
                room::Effect::CloseRoom => self.close_room_view(sid, rid),
                room::Effect::Toast(kind, title, body) => self.toast(kind, title, body),
                room::Effect::EditGone { why, edit } => self.tell_failed_edit(&why, edit),
                room::Effect::Downloaded(path) => self.toast_downloaded(path),
                room::Effect::OpenRoom(rid) => self.open_room(sid, &rid),
                room::Effect::OpenUrl(url) => self.open_room_url(sid, url),
                // Handled by RoomView.
                room::Effect::LoadOlder
                | room::Effect::MarkRead
                | room::Effect::MarkAllRead
                | room::Effect::OpenPanel(_)
                | room::Effect::ClosePanel
                | room::Effect::ShowMessage(_)
                | room::Effect::Compose(_)
                | room::Effect::Omni(_) => Task::none(),
                room::Effect::MarkUnread(mid) => self.mark_unread(sid, rid, mid),
                room::Effect::AskReadAll => self.ask_read_all(),
                room::Effect::Forward(refs) => self.navigate(component::Nav::Forward(refs)),
                room::Effect::ReplyInDm { dm, quote } => self.reply_in_dm(sid, rid, &dm, quote),
                room::Effect::ReplyInDmFailed { text, retry } => {
                    self.reply_in_dm_failed(sid, rid, text, retry)
                }
                room::Effect::ManageMentionGroups => {
                    self.navigate(component::Nav::MentionGroupSettings)
                }
                room::Effect::OpenDrafts => self.open_drafts(sid, false),
                room::Effect::Call(a) => {
                    self.on_calls(crate::videoconf::Message::Action(sid.clone(), a))
                }
                room::Effect::UiKit(m) => self.on_uikit(
                    sid.clone(),
                    crate::uikit::Msg::Ui {
                        rid: Some(rid.to_owned()),
                        msg: *m,
                    },
                ),
                room::Effect::StartDiscussion { pmid } => self.start_discussion(sid, rid, pmid),
                room::Effect::KeepThread { rid, tmid, keep } => {
                    self.keep_thread(sid, &rid, &tmid, keep)
                }
                room::Effect::StarThread { rid, tmid, on } => self.star_thread(sid, rid, tmid, on),
                room::Effect::SetFlag(edit) => self.set_flag(sid, edit),
                room::Effect::Later(edit) => self.set_later(sid, edit),
                room::Effect::Reminder(edit) => self.set_reminder(sid, edit),
                room::Effect::E2e(req) => self.on_e2e_room(sid, req),
                room::Effect::RecentEmoji(key) => {
                    self.config.push_recent_emoji(&key);
                    crate::room::emoji_picker::set_recent(&self.config.recent_emoji);
                    self.save_config()
                }
            });
        }
        Task::batch(tasks)
    }

    /// "Reply in direct message" from room `rid`: opens `dm` with `quote` in
    /// its composer, where a message can be quoted ([`forward_target`]). The
    /// direct message may have been waited for: nothing happens once the
    /// person has gone to another room, view, screen or server.
    fn reply_in_dm(
        &mut self,
        sid: &ServerId,
        rid: &str,
        dm: &str,
        quote: room::ForwardRef,
    ) -> Task<Message> {
        let Some(s) = self.room_shown(sid, rid) else {
            return Task::none();
        };
        let ws = &s.workspace;
        if !ws.room(dm).is_some_and(|e| forward_target(ws, e)) {
            return self.toast(
                BannerKind::Error,
                t!("room_timeline.reply_in_dm_refused"),
                String::new(),
            );
        }
        self.open_and_compose(sid, dm, room::ComposeIntent::ReplyTo(quote))
    }

    /// Why [`Self::reply_in_dm`] has no direct message to open, while the
    /// person still looks at the room it was asked in.
    fn reply_in_dm_failed(
        &mut self,
        sid: &ServerId,
        rid: &str,
        text: String,
        retry: Option<(String, room::ForwardRef)>,
    ) -> Task<Message> {
        let Some(epoch) = self.room_shown(sid, rid).map(|s| s.generation) else {
            return Task::none();
        };
        let title = t!("room_timeline.act_reply_in_dm");
        let Some((uid, quote)) = retry else {
            return self.toast(BannerKind::Error, title, text);
        };
        let again = timeline::Message::Item(timeline::ItemMsg::ReplyInDm { uid, quote });
        self.toast_with_action(
            BannerKind::Error,
            title,
            text,
            t!("room_panel.retry"),
            Message::Room(
                sid.clone(),
                epoch,
                rid.to_owned(),
                room::Message::Timeline(again),
            ),
        )
    }

    /// Server `sid` while its room `rid` is what the window shows.
    fn room_shown(&self, sid: &ServerId, rid: &str) -> Option<&ServerState> {
        let s = self.servers.get(sid)?;
        (matches!(self.screen, Screen::Server)
            && self.active.as_ref() == Some(sid)
            && s.active_room.as_deref() == Some(rid)
            && !s.room_area_taken())
        .then_some(s)
    }

    /// "Keep in sidebar" / "Remove from sidebar": edits the server's kept
    /// threads (deduped and capped) and saves only on a change; the next
    /// `after_update` mirrors the list into the workspace.
    fn keep_thread(&mut self, sid: &ServerId, rid: &str, tmid: &str, keep: bool) -> Task<Message> {
        let changed = self
            .config
            .server_mut(sid)
            .is_some_and(|e| e.set_thread_kept(rid, tmid, keep));
        if changed {
            self.save_config()
        } else {
            Task::none()
        }
    }

    /// Stars or unstars the parent of thread `tmid`: the sidebar shows the
    /// change right away, the realtime echo confirms it, a failure reverts it.
    fn star_thread(
        &mut self,
        sid: &ServerId,
        rid: String,
        tmid: String,
        on: bool,
    ) -> Task<Message> {
        let ts = self
            .servers
            .get(sid)
            .and_then(|s| super::later::message_ts(&s.workspace, &rid, &tmid));
        let later = self.later_starred(sid, &rid, &tmid, ts, on);
        Task::batch([later, self.star_thread_call(sid, rid, tmid, on, false)])
    }

    /// [`Self::star_thread`]; `queued`: for "Move kept threads to
    /// Favorites" (`star_kept`), whose failures are reported together.
    pub(super) fn star_thread_call(
        &mut self,
        sid: &ServerId,
        rid: String,
        tmid: String,
        on: bool,
        queued: bool,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
            return Task::none();
        };
        s.workspace.set_thread_starred(&rid, &tmid, on);
        let (sid, epoch) = (sid.clone(), s.generation);
        let call_tmid = tmid.clone();
        Task::perform(
            async move {
                if on {
                    rest.star_message(&call_tmid).await
                } else {
                    rest.unstar_message(&call_tmid).await
                }
                .map_err(Failure::from)
            },
            move |r| Message::ThreadStarred {
                sid: sid.clone(),
                epoch,
                rid: rid.clone(),
                tmid: tmid.clone(),
                on,
                queued,
                result: r,
            },
        )
    }

    /// "Mark unread": leaves the room first (like the web client), so the
    /// automatic read mark of the open room cannot undo it, then calls
    /// `subscriptions.unread`.
    fn mark_unread(&mut self, sid: &ServerId, rid: &str, mid: String) -> Task<Message> {
        // The timeline goes with the view.
        let ts =
            (self.servers.get(sid)).and_then(|s| super::later::message_ts(&s.workspace, rid, &mid));
        let close = self.close_room_view(sid, rid);
        let Some((rest, ws)) = self.servers.get_mut(sid).and_then(|s| {
            let rest = s.session.as_ref()?.rest().clone();
            Some((rest, &mut s.workspace))
        }) else {
            return close;
        };
        let before = ws.marking_unread_here(rid, ts);
        let (s2, rid) = (sid.clone(), rid.to_owned());
        let marked = rid.clone();
        let call = Task::perform(
            async move {
                rustket_core::unseen::over(before).await;
                rest.subscriptions_unread(&rid, Some(&mid))
                    .await
                    .map_err(Failure::from)
            },
            move |r| Message::MarkedUnread(s2.clone(), marked.clone(), ts, r),
        );
        Task::batch([close, self.answers(sid, call)])
    }

    /// The "create discussion" dialog with `rid` as the parent room
    /// (optionally from message `pmid`).
    fn start_discussion(
        &mut self,
        sid: &ServerId,
        rid: &str,
        pmid: Option<String>,
    ) -> Task<Message> {
        self.go(crate::message::Go::Discussion {
            sid: sid.clone(),
            rid: rid.to_owned(),
            pmid,
        })
    }

    /// Hands a dropped file to the shown room (the room composer's upload
    /// dialog on screen, else its open thread, else the room composer). Nothing
    /// happens while no room is shown (another page, a view in place of the
    /// room area or a dialog is on screen).
    pub(super) fn route_file_drop(&mut self, path: std::path::PathBuf) -> Task<Message> {
        if !matches!(self.screen, Screen::Server) || !self.modals.is_empty() {
            return Task::none();
        }
        let Some(sid) = self.active.clone() else {
            return Task::none();
        };
        let Some(s) = self.servers.get(&sid) else {
            return Task::none();
        };
        if s.room_area_taken() {
            return Task::none();
        }
        let Some(rid) = s.active_room.clone().filter(|r| s.rooms.contains_key(r)) else {
            return Task::none();
        };
        Task::done(Message::Room(
            sid,
            s.generation,
            rid,
            room::Message::FilesDropped(vec![path]),
        ))
    }

    /// Video-call messages (`crate::videoconf`) and their effects.
    pub(super) fn on_calls(&mut self, m: crate::videoconf::Message) -> Task<Message> {
        let (task, effects) = crate::videoconf::update(self, m);
        self.call_effects(task, effects)
    }

    pub(super) fn call_effects(
        &mut self,
        task: Task<Message>,
        effects: Vec<(ServerId, component::Effect)>,
    ) -> Task<Message> {
        let mut tasks = vec![task];
        for (sid, e) in effects {
            tasks.push(self.component_effects(Some(&sid), components::Source::StatusMenu, vec![e]));
        }
        Task::batch(tasks)
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use rocketchat::RcDate;
    use rocketchat::models::{IdRef, Room, RoomType, Subscription as Sub, User, UserRef};
    use rustket_core::config::ServerEntry;
    use rustket_core::sync::InitialData;

    use super::*;
    use crate::app::{Flags, SecretsMode};
    use crate::workspace::sidebar;

    fn message(id: &str, ms: i64) -> rocketchat::models::Message {
        rocketchat::models::Message {
            id: id.into(),
            rid: "R1".into(),
            msg: format!("text of {id}"),
            ts: RcDate::from_millis(ms),
            u: UserRef {
                id: "bob".into(),
                username: Some("bob".into()),
                name: None,
            },
            ..Default::default()
        }
    }

    /// An app showing server "One" with room R1 (not open): thread H of R1
    /// is starred (Favorites), thread T is not; R1's messages are loaded
    /// (no session: the room's own first page fails at once).
    pub(in crate::app) fn app() -> (App, ServerId) {
        let (mut app, _) = App::new(Flags {
            ephemeral: true,
            secrets: SecretsMode::Memory,
            open_urls: false,
            ..Flags::default()
        });
        let entry = ServerEntry::new("http://localhost:3999", "One");
        let sid = app.config.add_server(entry.clone());
        let mut s = super::super::ServerState::from_entry(&entry, &Default::default()).unwrap();
        s.restoring = false;
        s.credentials = Some(rocketchat::Credentials {
            user_id: "me".into(),
            auth_token: "tok".into(),
        });
        let ws = &mut s.workspace;
        ws.apply_initial(InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            subscriptions: vec![Sub {
                id: "sub-R1".into(),
                rid: "R1".into(),
                name: "general".into(),
                t: RoomType::Channel,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                open: true,
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "R1".into(),
                t: RoomType::Channel,
                name: Some("general".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        ws.set_starred_threads(true);
        let mut head = message("H", 1_000_000);
        head.tcount = Some(2);
        head.starred = Some(vec![IdRef { id: "me".into() }]);
        let mut other = message("T", 1_100_000);
        other.tcount = Some(1);
        ws.apply_thread_parents(vec![head.clone()]);
        ws.open_room("R1");
        ws.apply_message(message("old", 500_000));
        ws.apply_message(head);
        ws.apply_message(other);
        for i in 0..100 {
            ws.apply_message(message(&format!("n{i:03}"), 2_000_000 + i * 1000));
        }
        app.servers.insert(sid.clone(), s);
        app.active = Some(sid.clone());
        app.screen = Screen::Server;
        // The sidebar is computed after an update.
        let _ = app.update(Message::Sidebar(sid.clone(), sidebar::Message::ClearFilter));
        (app, sid)
    }

    fn open_thread(app: &mut App, sid: &ServerId, tmid: &str) {
        let _ = app.update(Message::Sidebar(
            sid.clone(),
            sidebar::Message::OpenThread {
                rid: "R1".into(),
                tmid: tmid.into(),
            },
        ));
    }

    fn room<'a>(app: &'a App, sid: &ServerId) -> &'a RoomView {
        app.servers[sid].rooms.get("R1").unwrap()
    }

    /// Defect 2026-12-01: a starred thread opened from Favorites showed its
    /// room at the end; it shows the head now, beside the thread, also when
    /// the room is open already.
    #[tokio::test]
    async fn a_favorites_thread_opens_at_its_head() {
        let (mut app, sid) = app();
        let fav = app.servers[&sid]
            .sidebar
            .sections
            .iter()
            .find(|s| s.is(rustket_core::room_list::SectionKind::Favorites))
            .unwrap();
        assert!(fav.threads.iter().any(|t| t.tmid == "H"));
        open_thread(&mut app, &sid, "H");
        let rv = room(&app, &sid);
        assert_eq!(
            rv.panel.kind(),
            Some(&crate::room::panel::Kind::Thread("H".into()))
        );
        assert_eq!(rv.timeline.selected(), Some("H"));
        assert!(!rv.timeline.at_bottom());
        // Open already, back at the end: shown again.
        let s = app.servers.get_mut(&sid).unwrap();
        let rv = s.rooms.get_mut("R1").unwrap();
        let mut ctx = UpdateCtx {
            server_id: &s.id,
            server: &s.url,
            rid: "R1",
            workspace: &mut s.workspace,
            session: None,
            images: &app.images,
            prefs: &app.config.ui,
        };
        let _ = rv
            .timeline
            .update(crate::room::timeline::Message::JumpToLatest, &mut ctx);
        assert!(rv.timeline.at_bottom());
        open_thread(&mut app, &sid, "H");
        assert!(!room(&app, &sid).timeline.at_bottom());
        assert_eq!(room(&app, &sid).timeline.selected(), Some("H"));
    }

    /// Other thread rows open the room as before (at its end).
    #[tokio::test]
    async fn other_thread_rows_keep_the_room_at_its_end() {
        let (mut app, sid) = app();
        open_thread(&mut app, &sid, "T");
        let rv = room(&app, &sid);
        assert_eq!(
            rv.panel.kind(),
            Some(&crate::room::panel::Kind::Thread("T".into()))
        );
        assert_eq!(rv.timeline.selected(), None);
        assert!(rv.timeline.at_bottom());
    }

    /// Nothing is read in a hidden or minimized window, whatever X tells it
    /// of the focus; it is read again once the window has the focus.
    #[tokio::test]
    async fn a_hidden_window_reads_nothing() {
        let (mut app, sid) = app();
        open_thread(&mut app, &sid, "T");
        assert!(room(&app, &sid).is_visible());
        app.desktop = crate::desktop::Desktop::x11_with_tray();
        app.config.ui.close_to_tray = true;
        let read = |app: &mut App, what: Message| {
            let _ = app.update(what);
            room(app, &sid).is_visible()
        };
        assert!(read(&mut app, Message::Noop));
        assert!(!read(
            &mut app,
            Message::CloseRequested(iced::window::Id::unique())
        ));
        assert!(app.desktop.hidden);
        assert!(!read(&mut app, Message::WindowFocused(false)));
        assert!(!read(&mut app, Message::WindowFocused(true)));
        // A second start shows it.
        assert!(!read(&mut app, Message::DeepLinks(Vec::new())));
        assert!(!app.desktop.hidden);
        let answer = app.desktop.focus_answer().unwrap();
        assert!(read(&mut app, Message::Desktop(answer)));
        // Minimized: the same words, and the server never says yes.
        assert!(!read(&mut app, Message::WindowFocused(false)));
        assert!(!read(&mut app, Message::WindowFocused(true)));
    }

    /// The next notification server counts from 1 again: a click there does
    /// not reach what the one before it showed.
    #[tokio::test]
    async fn ids_end_with_the_notification_server() {
        use crate::desktop::notifications::{Event, Message as Note, MockNotifier};
        use crate::later::notify::{Msg as Reminder, Shown};
        use crate::videoconf::notify as call;
        let (mut app, sid) = app();
        let backend = std::sync::Arc::new(MockNotifier::default());
        let shown = |id| Event::Shown {
            id,
            server_sound: false,
        };
        let n = &mut app.reminder_timer.notify;
        let _ = n.show_missed(backend.clone(), &sid, 2, None);
        let _ = n.update(Reminder::Shown(Shown::Missed(sid.clone()), shown(1), None));
        let n = &mut app.calls.notify;
        let _ = n.show(backend, &sid, "c", "bob");
        let _ = call::update(n, call::Msg::Shown(sid.clone(), "c".into(), shown(2)));
        assert!(app.reminder_timer.notify.owns(1));
        let gone = crate::desktop::Message::Notifications(Note::ServerGone);
        let _ = app.update(Message::Desktop(gone));
        assert!(!app.reminder_timer.notify.owns(1));
        let click = crate::desktop::notifications::Signal::Action("default".into());
        let (call, _) = call::update(&mut app.calls.notify, call::Msg::Signal(2, click));
        assert!(call.is_none());
    }

    /// `app()` with a second room R2 the user is in.
    fn app2() -> (App, ServerId) {
        let (mut app, sid) = app();
        let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
        ws.apply_room(
            rustket_core::Change::Inserted,
            Room {
                id: "R2".into(),
                t: RoomType::Channel,
                name: Some("random".into()),
                ..Default::default()
            },
        );
        ws.apply_subscription(
            rustket_core::Change::Inserted,
            Sub {
                id: "sub-R2".into(),
                rid: "R2".into(),
                name: "random".into(),
                t: RoomType::Channel,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                open: true,
                ..Default::default()
            },
        );
        (app, sid)
    }

    fn to_composer(app: &mut App, sid: &ServerId, rid: &str, m: room::composer::Message) {
        let epoch = app.servers[sid].generation;
        let _ = app.update(Message::Room(
            sid.clone(),
            epoch,
            rid.into(),
            room::Message::Composer(m),
        ));
    }

    fn type_in(app: &mut App, sid: &ServerId, rid: &str, s: &str) {
        use iced::widget::text_editor::{Action, Edit};
        for ch in s.chars() {
            let m = room::composer::Message::Editor(Action::Edit(Edit::Insert(ch)));
            to_composer(app, sid, rid, m);
        }
    }

    /// Type in a room, switch rooms, come back to the draft, undo: the
    /// draft is there and undo has nothing of the earlier visit (review).
    #[tokio::test]
    async fn a_room_switch_keeps_no_history() {
        use room::composer::Message::{Redo, Undo};
        let (mut app, sid) = app2();
        let _ = app.open_room(&sid, "R1");
        type_in(&mut app, &sid, "R1", "hello world");
        assert_eq!(room(&app, &sid).composer.text(), "hello world");
        let _ = app.open_room(&sid, "R2");
        assert!(!app.servers[&sid].rooms.contains_key("R1"));
        type_in(&mut app, &sid, "R2", "other");
        let _ = app.open_room(&sid, "R1");
        assert_eq!(room(&app, &sid).composer.text(), "hello world", "the draft");
        to_composer(&mut app, &sid, "R1", Undo);
        assert_eq!(room(&app, &sid).composer.text(), "hello world");
        to_composer(&mut app, &sid, "R1", Redo);
        assert_eq!(room(&app, &sid).composer.text(), "hello world");
        // The new visit has its own steps.
        type_in(&mut app, &sid, "R1", "!");
        to_composer(&mut app, &sid, "R1", Undo);
        assert_eq!(room(&app, &sid).composer.text(), "hello world");
    }

    /// Shows the admin settings page of `sid` with an unsaved edit.
    fn dirty_admin(app: &mut App, sid: &ServerId) {
        use crate::screens::admin::{self, settings};
        let mut ws = rustket_core::Workspace::new();
        ws.apply_me(User {
            id: "me".into(),
            username: Some("admin".into()),
            roles: Some(vec!["admin".into(), "user".into()]),
            ..Default::default()
        });
        ws.apply_permission(
            rustket_core::Change::Inserted,
            rocketchat::models::Permission {
                id: "edit-privileged-setting".into(),
                roles: vec!["admin".into()],
                updated_at: None,
            },
        );
        let defs: Vec<rocketchat::models::admin::SettingDef> =
            serde_json::from_value(serde_json::json!([
                {"_id": "Accounts", "type": "group", "i18nLabel": "Accounts"},
                {"_id": "A_bool", "type": "boolean", "group": "Accounts", "value": true,
                 "packageValue": true, "sorter": 1},
            ]))
            .unwrap();
        let url = rocketchat::ServerUrl::parse("http://localhost:3999").unwrap();
        let images = crate::images::Images::new(None);
        let config = rustket_core::AppConfig::default();
        let mut ctx = crate::component::Ctx {
            server_id: sid,
            server: &url,
            workspace: &mut ws,
            session: None,
            images: &images,
            config: &config,
        };
        let i18n = rustket_core::admin::server_i18n::ServerI18n::default();
        let mut cx = crate::screens::admin::common::Cx {
            ctx: &mut ctx,
            i18n: &i18n,
            license: None,
            effects: Vec::new(),
            confirm: None,
        };
        let mut st = settings::State::new();
        let _ = st.update(settings::Msg::Loaded(Ok(defs)), &mut cx);
        let _ = st.update(settings::Msg::OpenGroup("Accounts".into()), &mut cx);
        let _ = st.update(
            settings::Msg::Set("A_bool".into(), serde_json::json!(false)),
            &mut cx,
        );
        assert!(st.is_dirty());
        let mut a = admin::Admin::new();
        a.page = admin::Page::Settings(Box::new(st));
        app.screen = Screen::Admin(sid.clone(), Box::new(a));
    }

    /// Review: with unsaved admin settings the Favorites click is held
    /// back by the question; it jumped the room's open view meanwhile, and
    /// after "Discard" `Go::Room` opened the room without the jump.
    #[tokio::test]
    async fn a_favorites_thread_waits_for_unsaved_admin_settings() {
        use futures::{FutureExt, StreamExt};
        let (mut app, sid) = app();
        let _ = app.open_room(&sid, "R1");
        assert!(room(&app, &sid).timeline.at_bottom());
        dirty_admin(&mut app, &sid);
        open_thread(&mut app, &sid, "H");
        assert!(matches!(&app.screen, Screen::Admin(_, a) if a.confirm.is_some()));
        let rv = room(&app, &sid);
        assert_eq!(rv.timeline.selected(), None, "not before the answer");
        assert!(rv.timeline.at_bottom());
        let discard = app.update(Message::Admin(
            sid.clone(),
            crate::screens::admin::Message::DiscardAndLeave,
        ));
        let mut replayed = Vec::new();
        if let Some(mut stream) = iced_runtime::task::into_stream(discard) {
            while let Some(Some(a)) = stream.next().now_or_never() {
                if let iced_runtime::Action::Output(m @ Message::Sidebar(..)) = a {
                    replayed.push(m);
                }
            }
        }
        assert_eq!(replayed.len(), 1);
        for m in replayed {
            let _ = app.update(m);
        }
        assert!(matches!(app.screen, Screen::Server));
        let rv = room(&app, &sid);
        assert_eq!(
            rv.panel.kind(),
            Some(&crate::room::panel::Kind::Thread("H".into()))
        );
        assert_eq!(rv.timeline.selected(), Some("H"));
        assert!(!rv.timeline.at_bottom());
    }

    /// A new flag refused because the synced data is full of recent
    /// removals says so (not "too many flagged items"); removing one passes.
    #[tokio::test]
    async fn a_flag_refused_for_recent_removals_says_so() {
        use rustket_core::flags::{FlagBlob, FlagColor, FlagEdit};
        let (mut app, sid) = app();
        let t = chrono::Utc::now().timestamp_millis() - 3_600_000;
        let threads: serde_json::Map<String, serde_json::Value> = (0..1700)
            .map(|n| {
                let e = serde_json::json!({"c": null, "rid": format!("u{n:0>16}v{n:0>16}"), "t": t, "d": "Zx9Yw8Vu7Ts6Rq5Po"});
                (format!("T{n:0>16}"), e)
            })
            .collect();
        let mut blob = FlagBlob::from_value_at(Some(&serde_json::json!({ "threads": threads })), t);
        blob.merge(&FlagBlob::from_value_at(
            Some(&serde_json::json!({ "rooms": { "R1": { "c": "red", "t": t, "d": "x" } } })),
            t,
        ));
        let s = app.servers.get_mut(&sid).unwrap();
        s.flags.reset();
        s.flags.follow_account(Some("me"), |_| blob.clone());
        let toasts = app.toasts.len();
        let flag = |color| FlagEdit::Thread {
            rid: "R1".into(),
            tmid: "T".into(),
            color,
        };
        let _ = app.set_flag(&sid, flag(Some(FlagColor::Blue)));
        assert_eq!(app.toasts.len(), toasts + 1);
        assert_eq!(
            app.toasts.last().unwrap().title,
            t!("sidebar.flags_full_recent")
        );
        let ws = &app.servers[&sid].workspace;
        assert_eq!(ws.flags().thread("T"), None);
        let off = FlagEdit::Room {
            rid: "R1".into(),
            color: None,
        };
        let _ = app.set_flag(&sid, off);
        assert_eq!(app.toasts.len(), toasts + 1, "removing passes");
        assert_eq!(app.servers[&sid].workspace.flags().room("R1"), None);
    }
}
