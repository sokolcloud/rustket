//! The question before a click on a message goes to an app that did not write
//! the message (docs/uikit.md §3.2). The rule is `rustket_core::uikit::consent`;
//! this asks the server who the author is, once, and only at a click, and
//! words the question. The app shows it like the confirmation of a sign-in
//! link (`app::Modal::ConfirmApp`).

use std::borrow::Cow;
use std::time::{Duration, Instant};

use iced::Task;
use iced::widget::{column, container};
use iced::{Element, Length};
use rocketchat::RestClient;
use rocketchat::models::Message;
use rocketchat::rest::UserLookup;
use rustket_core::Workspace;
use rustket_core::room_list::display_name;
use rustket_core::shown_text::shown_name;
use rustket_core::uikit::{
    AppRef, Author, CoreAsk, Held, Named, SurfaceKey, Verdict, Why, author_mark,
};
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, font_semibold};
use rustket_ui::widget::text::Wrapping;
use rustket_ui::widget::{BannerKind, banner, text};
use rustket_ui::{style, theme::font_mono};
use serde_json::Value;

use super::{Ctx, Effect, Out, emit_action, message_ref, store_value};
use crate::i18n::t;
use crate::screens::login::quote_untrusted;

/// Longest wait for the author's record, and then for the list of apps;
/// after it the click asks.
pub const LOOK_TIMEOUT: Duration = Duration::from_secs(3);
/// Most characters of a name in the question.
const NAME_CHARS: usize = 64;
/// Most characters of one thing the app gets; the question says how many it
/// leaves out.
const SENT_CHARS: usize = 1_000;
/// People named one by one.
const PEOPLE_MAX: usize = 5;

/// What the lookup of an author brought; `None`: nothing.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub uid: String,
    pub author: Option<Author>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Found(Box<Found>),
    /// The installed apps; `None`: they could not be read.
    Apps(Option<Vec<AppRef>>),
    /// The clicks that wait for the list of apps since then wait no longer.
    Late {
        uid: String,
        since: Instant,
    },
    /// The person's answer to the question about this click.
    Answer {
        held: Box<Held>,
        yes: bool,
    },
}

/// A click that waits for the person's yes, in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub held: Held,
    /// The app that gets the click.
    pub app: String,
    /// Who wrote the message, or what the click does.
    pub why: String,
    /// What the app gets from the block, by the names the server gives it.
    pub sent: Vec<(&'static str, String)>,
    /// The host and the address of the link that opens too.
    pub opens: Option<(String, String)>,
    /// The app user whose later clicks a yes covers too.
    pub covers: Option<String>,
    /// The text of the message as it is now, when it changed after the click.
    pub changed: Option<String>,
}

pub(super) fn update(ctx: &mut Ctx<'_>, msg: Msg) -> Out {
    match msg {
        Msg::Found(f) => found(ctx, *f),
        Msg::Apps(apps) => apps_read(ctx, apps),
        Msg::Late { uid, since } => {
            if ctx.ws.uikit().consent().looking_since(&uid) != Some(since) {
                return Out::none();
            }
            resume(ctx, &uid, true)
        }
        Msg::Answer { held, yes } => {
            ctx.ws.uikit_mut().consent_mut().answer(&held, yes);
            if yes {
                perform(ctx, *held)
            } else {
                Out::none()
            }
        }
    }
}

/// A click on a message: sent, asked about, or held until its author is known.
pub(super) fn gate(ctx: &mut Ctx<'_>, mut held: Held) -> Out {
    held.edited = clicked(ctx.ws, &held).and_then(|m| m.edited_at);
    let looked = ctx.rest.is_none();
    if held.typed
        && held.req.value.as_ref().and_then(Value::as_str) == Some("")
        && verdict(ctx.ws, &held, looked) == Some(Verdict::Refused)
    {
        // An emptied field starts over: the next text asks again.
        ctx.ws.uikit_mut().consent_mut().forget_no(&held);
        return Out::none();
    }
    judge(ctx, held, looked)
}

fn judge(ctx: &mut Ctx<'_>, held: Held, looked: bool) -> Out {
    match verdict(ctx.ws, &held, looked) {
        Some(Verdict::Pass) => perform(ctx, held),
        Some(Verdict::Ask(why)) => {
            Out::effect(Effect::Ask(Box::new(Question::new(ctx.ws, held, &why))))
        }
        Some(Verdict::Look(uid)) => look(ctx, uid, held),
        // The message is gone, or the person said no to this field.
        Some(Verdict::Refused) | None => Out::none(),
    }
}

/// The message of the click as it is now.
fn clicked<'w>(ws: &'w Workspace, held: &Held) -> Option<&'w Message> {
    match &held.req.surface {
        SurfaceKey::Message { rid, mid, tmid } => message_ref(ws, rid, mid, tmid.as_deref()),
        _ => None,
    }
}

fn verdict(ws: &Workspace, held: &Held, looked: bool) -> Option<Verdict> {
    let SurfaceKey::Message { rid, mid, tmid } = &held.req.surface else {
        return Some(Verdict::Pass);
    };
    let msg = message_ref(ws, rid, mid, tmid.as_deref())?;
    let named = message_ref(ws, rid, &held.req.block_id, tmid.as_deref())
        .filter(|m| m.rid == *rid && ws.user_id() == Some(m.u.id.as_str()));
    let eph = ws.is_ephemeral(rid, mid);
    Some(ws.uikit().consent().verdict(msg, eph, held, named, looked))
}

fn perform(ctx: &mut Ctx<'_>, held: Held) -> Out {
    if let Some(v) = held.value {
        store_value(ctx.ws, &held.req, v);
    }
    emit_action(ctx, held.req)
}

/// Holds the click until the record of its author is there and, where that
/// is not enough, the list of apps. Meanwhile the element shows that it is
/// loading and takes no second click. Each is waited for [`LOOK_TIMEOUT`].
fn look(ctx: &mut Ctx<'_>, uid: String, held: Held) -> Out {
    let now = Instant::now();
    let key = held.req.key();
    let store = ctx.ws.uikit_mut();
    let Some(first) = store.consent_mut().wait(&uid, held, now) else {
        // Too many wait already.
        return Out::effect(Effect::Toast(
            BannerKind::Info,
            t!("uikit.ask_not_shown").into_owned(),
            String::new(),
        ));
    };
    store.scratch_mut().loading.insert(key, author_mark(&uid));
    let known = store.consent().knows_author(&uid);
    let list = known || store.consent().apps_due();
    let mut out = Out::none();
    if let Some(rest) = ctx.rest.clone().filter(|_| first) {
        out = Out::task(if known {
            Task::perform(super::sleep(LOOK_TIMEOUT), move |()| {
                super::Msg::Ask(Msg::Late {
                    uid: uid.clone(),
                    since: now,
                })
            })
        } else {
            Task::perform(
                async move {
                    let author = author_of(&rest, &uid).await;
                    Found { uid, author }
                },
                |f| super::Msg::Ask(Msg::Found(Box::new(f))),
            )
        });
    }
    if list {
        out = out.merge(read_apps(ctx));
    }
    out
}

async fn author_of(rest: &RestClient, uid: &str) -> Option<Author> {
    let user = tokio::time::timeout(LOOK_TIMEOUT, rest.users_info(UserLookup::Id(uid)));
    match user.await {
        Ok(Ok(u)) => Author::of(uid, &u),
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "the author of an app's message is not known");
            None
        }
        Err(_) => None,
    }
}

async fn installed(rest: &RestClient) -> Option<Vec<AppRef>> {
    match rest.known_apps().await {
        Ok(l) => Some(l.into_iter().map(AppRef::from).collect()),
        Err(e) => {
            tracing::debug!(error = %e, "the installed apps are not known");
            None
        }
    }
}

/// Reads the installed apps when the list is missing or old.
pub(super) fn fetch_apps(ctx: &mut Ctx<'_>) -> Out {
    if ctx.ws.uikit().consent().apps_due() {
        read_apps(ctx)
    } else {
        Out::none()
    }
}

/// Reads the installed apps unless that is being done. A server may need
/// long for the list: only the client's own limits end this.
fn read_apps(ctx: &mut Ctx<'_>) -> Out {
    let Some(rest) = ctx.rest.clone() else {
        return Out::none();
    };
    if !ctx.ws.uikit_mut().consent_mut().start_apps(Instant::now()) {
        return Out::none();
    }
    Out::task(Task::perform(async move { installed(&rest).await }, |l| {
        super::Msg::Ask(Msg::Apps(l))
    }))
}

/// The author's record came or did not: with it a click may still have to
/// wait for the list of apps.
fn found(ctx: &mut Ctx<'_>, f: Found) -> Out {
    let known = f.author.is_some();
    if let Some(author) = f.author {
        ctx.ws.uikit_mut().consent_mut().set_author(&f.uid, author);
    }
    resume(ctx, &f.uid, !known)
}

/// The list of apps came or did not: what waited for it goes on.
fn apps_read(ctx: &mut Ctx<'_>, apps: Option<Vec<AppRef>>) -> Out {
    let store = ctx.ws.uikit_mut();
    match apps {
        Some(apps) => store.set_apps(apps),
        None => store.consent_mut().apps_failed(),
    }
    let consent = store.consent();
    let mut uids = consent.awaited();
    uids.retain(|uid| consent.knows_author(uid));
    uids.into_iter()
        .fold(Out::none(), |out, uid| out.merge(resume(ctx, &uid, true)))
}

/// Judges every click that waited for `uid`; `last`: with what is known now.
fn resume(ctx: &mut Ctx<'_>, uid: &str, last: bool) -> Out {
    let store = ctx.ws.uikit_mut();
    store.scratch_mut().settle(&author_mark(uid));
    let held = store.consent_mut().looked(uid);
    let looked = last || ctx.rest.is_none();
    held.into_iter()
        .fold(Out::none(), |out, h| out.merge(judge(ctx, h, looked)))
}

/// The app `id` by its name and the name of its user.
pub(in crate::uikit) fn app_label(ws: &Workspace, id: &str) -> String {
    if id.ends_with("-core") {
        return format!("Rocket.Chat ({})", quote_untrusted(id, NAME_CHARS));
    }
    match ws.uikit().consent().app(id) {
        Some(a) => format!(
            "{} @{}",
            quote_untrusted(&a.name, NAME_CHARS),
            bare(&a.username())
        ),
        None => t!(
            "uikit.ask_app_unknown",
            id = quote_untrusted(id, NAME_CHARS)
        )
        .into_owned(),
    }
}

/// An untrusted name without the quotes, where a sign stands before it.
fn bare(s: &str) -> String {
    let q = quote_untrusted(s, NAME_CHARS);
    q.trim_matches(['“', '”']).to_owned()
}

/// `s` on one line, and on the next how many characters of it are left out.
fn shown(s: &str) -> String {
    let s = shown_name(s);
    let Some((end, _)) = s.char_indices().nth(SENT_CHARS) else {
        return s.into_owned();
    };
    format!("{}\n+{}", &s[..end], s[end..].chars().count())
}

/// The first people of a list, and how many more there are.
fn named(people: &[Named], one: impl Fn(&Named) -> String) -> String {
    let mut s = people
        .iter()
        .take(PEOPLE_MAX)
        .map(one)
        .collect::<Vec<_>>()
        .join(", ");
    if people.len() > PEOPLE_MAX {
        // On a line of its own: a name written from right to left would take
        // the count into its middle.
        s.push_str(&format!("\n+{}", people.len() - PEOPLE_MAX));
    }
    s
}

impl Question {
    fn new(ws: &Workspace, mut held: Held, why: &Why) -> Self {
        held.unlisted = match why {
            Why::Unlisted(uid) => Some(uid.clone()),
            _ => None,
        };
        let covers = held.unlisted.as_deref().map(|uid| {
            let author = ws.uikit().consent().author(uid);
            let name = author.map_or(uid, |a| &a.username);
            quote_untrusted(&format!("@{name}"), NAME_CHARS)
        });
        let r = &held.req;
        let why = match why {
            Why::Author(name) => t!(
                "uikit.ask_author",
                author = quote_untrusted(&format!("@{name}"), NAME_CHARS)
            ),
            Why::Unknown | Why::Unlisted(_) => t!("uikit.ask_author_unknown"),
            Why::Core(CoreAsk::AddUsers(people)) => {
                let room = match &r.surface {
                    SurfaceKey::Message { rid, .. } => ws.room(rid),
                    _ => None,
                };
                let room = room.map(|e| display_name(ws, e, false)).unwrap_or_default();
                t!(
                    "uikit.ask_add",
                    list = named(people, |p| quote_untrusted(
                        &format!("@{}", p.username),
                        NAME_CHARS
                    )),
                    room = quote_untrusted(&room, NAME_CHARS)
                )
            }
            // The message goes to the id, whatever name stands beside it.
            Why::Core(CoreAsk::ShareMessage(people)) => t!(
                "uikit.ask_share",
                list = named(people, |p| format!(
                    "{} ({})",
                    quote_untrusted(&format!("@{}", p.username), NAME_CHARS),
                    quote_untrusted(&p.id, NAME_CHARS)
                ))
            ),
            Why::Core(CoreAsk::Other) => t!("uikit.ask_core"),
        }
        .into_owned();
        let value = match &r.value {
            Some(Value::String(v)) => Cow::from(v),
            Some(v) => v.to_string().into(),
            None => "".into(),
        };
        let sent = [
            ("actionId", r.action_id.as_str()),
            ("blockId", &r.block_id),
            ("value", &value),
        ];
        let mut q = Self {
            app: app_label(ws, r.app_id.as_deref().unwrap_or_default()),
            why,
            sent: sent
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k, shown(v)))
                .collect(),
            opens: r
                .url
                .as_deref()
                .and_then(crate::uikit::link)
                .map(|l| (l.host, shown(&l.url))),
            covers,
            changed: None,
            held,
        };
        q.refresh(ws);
        q
    }

    /// Whether the message was edited since the click or the last look: the
    /// question then shows its text, and a yes is about the message as it is
    /// now.
    pub(crate) fn refresh(&mut self, ws: &Workspace) -> bool {
        let Some(m) = clicked(ws, &self.held).filter(|m| m.edited_at != self.held.edited) else {
            return false;
        };
        self.held.edited = m.edited_at;
        self.changed = Some(shown(&m.msg));
        true
    }

    /// The body of the dialog.
    pub fn body<'a, M: Clone + 'a>(&self) -> Element<'a, M> {
        let small = |s: String| {
            text(s)
                .size(TEXT_CAPTION)
                .style(style::text_secondary)
                .wrapping(Wrapping::WordOrGlyph)
        };
        // Broken anywhere: broken at words, a line of both directions can run
        // out of the box.
        let mono = |s: &str| {
            text(s.to_owned())
                .font(font_mono())
                .size(TEXT_BODY)
                .wrapping(Wrapping::Glyph)
        };
        let boxed = |c: Element<'a, M>| {
            container(c)
                .padding(SPACE_2)
                .width(Length::Fill)
                .style(style::container_code_block)
        };
        // Each under its own name: a value cannot pass for another line.
        let sent = self.sent.iter().map(|(name, v)| {
            column![small((*name).to_owned()), mono(v)]
                .width(Length::Fill)
                .into()
        });
        let mut c = column![
            column![
                small(t!("uikit.ask_goes_to").into_owned()),
                text(self.app.clone())
                    .size(TEXT_BODY)
                    .font(font_semibold())
                    .wrapping(Wrapping::WordOrGlyph),
            ]
            .spacing(SPACE_1),
            banner(BannerKind::Warning, self.why.clone(), None),
            column![
                small(t!("uikit.ask_sent").into_owned()),
                boxed(column(sent).spacing(SPACE_2).into()),
            ]
            .spacing(SPACE_1),
        ]
        .spacing(SPACE_3);
        if let Some(author) = &self.covers {
            let s = t!("uikit.ask_covers", author = author.as_str());
            c = c.push(small(s.into_owned()));
        }
        if self.held.typed {
            c = c.push(small(t!("uikit.ask_typed").into_owned()));
        }
        if let Some((host, url)) = &self.opens {
            c = c.push(
                column![
                    small(t!("uikit.ask_opens", host = host.as_str()).into_owned()),
                    boxed(mono(url).into()),
                ]
                .spacing(SPACE_1),
            );
        }
        // Last, next to the buttons: a small window shows only the end there.
        if let Some(now) = &self.changed {
            let notice = t!("uikit.ask_changed").into_owned();
            c = c.push(banner(BannerKind::Warning, notice, None));
            if !now.is_empty() {
                c = c.push(boxed(mono(now).into()));
            }
        }
        c.into()
    }
}
