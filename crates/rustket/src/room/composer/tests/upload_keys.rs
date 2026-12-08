//! Keys in the upload dialog, on the composer's real widget tree: Enter
//! uploads the shown file whatever has the focus inside the dialog, a focused
//! button keeps its own Enter, and the editor under the dialog never sees the
//! key.

use iced::advanced::input_method;
use iced::advanced::widget::Id as WId;
use iced::advanced::widget::operation::{Focusable, Operation, TextInput, focusable};
use iced::keyboard::Location;
use iced::keyboard::key::{Code, Named, Physical};
use iced::{Event, Rectangle, Size, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use super::*;

type Ui<'a> = UserInterface<'a, Message, iced::Theme, iced::Renderer>;

/// A file as a clipboard paste makes it; `error` disables Upload.
fn pending(name: &str, error: Option<&str>) -> upload::PendingFile {
    upload::PendingFile {
        name: name.into(),
        mime: "image/png".into(),
        size: 10,
        source: upload::Source::Bytes(std::sync::Arc::new(vec![1; 10])),
        thumb: None,
        error: error.map(str::to_owned),
    }
}

/// As winit sends it: an Enter carries its text, the keypad's its own code.
fn key_event(named: Named, location: Location, modifiers: Modifiers, repeat: bool) -> Event {
    let key = Key::Named(named);
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: Physical::Code(match (named, location) {
            (Named::Tab, _) => Code::Tab,
            (Named::Escape, _) => Code::Escape,
            (_, Location::Numpad) => Code::NumpadEnter,
            _ => Code::Enter,
        }),
        location,
        modifiers,
        text: (named == Named::Enter).then(|| "\r".into()),
        repeat,
    })
}

fn enter() -> Event {
    key_event(Named::Enter, Location::Standard, Modifiers::empty(), false)
}

fn held_enter() -> Event {
    key_event(Named::Enter, Location::Standard, Modifiers::empty(), true)
}

fn enter_up() -> Event {
    let key = Key::Named(Named::Enter);
    Event::Keyboard(keyboard::Event::KeyReleased {
        modified_key: key.clone(),
        key,
        physical_key: Physical::Code(Code::Enter),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
    })
}

fn tab() -> Event {
    key_event(Named::Tab, Location::Standard, Modifiers::empty(), false)
}

fn shift_tab() -> Event {
    key_event(Named::Tab, Location::Standard, Modifiers::SHIFT, false)
}

fn escape() -> Event {
    key_event(Named::Escape, Location::Standard, Modifiers::empty(), false)
}

/// The Enter key a Windows input method took: logical `Process`, physical Enter.
fn process_key() -> Event {
    key_event(
        Named::Process,
        Location::Standard,
        Modifiers::empty(),
        false,
    )
}

/// A chord as a keyboard delivers it: iced's text_input reads modifiers from
/// `ModifiersChanged`, other widgets from the press itself.
fn chord(m: Modifiers) -> Vec<Event> {
    vec![
        Event::Keyboard(keyboard::Event::ModifiersChanged(m)),
        key_event(Named::Enter, Location::Standard, m, false),
        Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())),
    ]
}

/// Published messages by name: `Upload::Send`, `Upload::Close`…, other
/// composer messages by their own variant name.
fn sent(ms: &[Message]) -> Vec<String> {
    ms.iter()
        .map(|m| match m {
            Message::Upload(u) => {
                let s = format!("{u:?}");
                format!("Upload::{}", s.split(['(', ' ']).next().unwrap_or_default())
            }
            other => names(std::slice::from_ref(other)).remove(0),
        })
        .collect()
}

fn no_send(ms: &[Message]) -> bool {
    sent(ms).iter().all(|s| s != "Upload::Send")
}

/// The composer in a 1000x700 window, rebuilt from its cache for every step
/// as the runtime rebuilds the view after each update.
struct Window {
    cache: Option<Cache>,
    renderer: iced::Renderer,
}

impl Window {
    fn new() -> Self {
        Self {
            cache: Some(Cache::default()),
            renderer: crate::tree_probe::renderer(),
        }
    }

    fn with_ui<T>(
        &mut self,
        c: &Composer,
        env: &Env,
        f: impl FnOnce(&mut Ui<'_>, &mut iced::Renderer) -> T,
    ) -> T {
        let vctx = view_ctx(env);
        let cache = self.cache.take().unwrap_or_default();
        let mut ui = UserInterface::build(
            c.view(&vctx),
            Size::new(1000.0, 700.0),
            cache,
            &mut self.renderer,
        );
        let out = f(&mut ui, &mut self.renderer);
        self.cache = Some(ui.into_cache());
        out
    }

    /// Feeds `events`; what the widgets published and each event's status.
    fn send(
        &mut self,
        c: &Composer,
        env: &Env,
        events: &[Event],
    ) -> (Vec<Message>, Vec<iced::event::Status>) {
        self.with_ui(c, env, |ui, r| {
            let mut out = Vec::new();
            let (_, status) = ui.update(
                events,
                mouse::Cursor::Unavailable,
                r,
                &mut iced::advanced::clipboard::Null,
                &mut out,
            );
            (out, status)
        })
    }

    fn operate(&mut self, c: &Composer, env: &Env, op: &mut dyn Operation) {
        self.with_ui(c, env, |ui, r| ui.operate(r, op));
    }

    /// No focus in the dialog (the editor under it keeps its own).
    fn unfocus(&mut self, c: &Composer, env: &Env) {
        self.operate(c, env, &mut focusable::unfocus::<()>());
    }

    fn ring(&mut self, c: &Composer, env: &Env) -> Ring {
        let mut ring = Ring::default();
        self.operate(c, env, &mut ring);
        ring
    }

    /// `None`: nothing focused; `Some(n)`: the `n`-th field.
    fn start(&mut self, c: &Composer, env: &Env, start: Option<usize>) {
        match start {
            Some(n) => self.operate(c, env, &mut field(n)),
            None => self.unfocus(c, env),
        }
    }
}

/// Focuses the `n`-th text field of the dialog (0 File name, 1 Description,
/// 2 Message) and unfocuses its other focusables.
struct Field {
    n: usize,
    seen: usize,
    hit: bool,
}

fn field(n: usize) -> Field {
    Field {
        n,
        seen: 0,
        hit: false,
    }
}

impl Operation for Field {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    // A text_input reports `text_input`, then `focusable`.
    fn text_input(&mut self, _: Option<&WId>, _: Rectangle, _: &mut dyn TextInput) {
        self.hit = self.seen == self.n;
        self.seen += 1;
    }

    fn focusable(&mut self, _: Option<&WId>, _: Rectangle, state: &mut dyn Focusable) {
        if std::mem::take(&mut self.hit) {
            state.focus();
        } else {
            state.unfocus();
        }
    }
}

/// The dialog's focusables in order and which one has the focus (the base is
/// hidden from operations while the modal is up).
#[derive(Default)]
struct Ring {
    total: usize,
    focused: Option<usize>,
}

impl Operation for Ring {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&WId>, _: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.focused = Some(self.total);
        }
        self.total += 1;
    }
}

/// The report's state: a draft in the composer, its editor focused, then a
/// pasted image (the `Loaded` a paste ends in).
fn opened(env: &mut Env, c: &mut Composer, w: &mut Window, files: Vec<upload::PendingFile>) {
    type_text(c, env, "draft");
    let editor = c.editor_id().clone();
    w.operate(c, env, &mut focusable::focus::<()>(editor));
    let a = c.update(
        Message::Upload(upload::Message::Loaded(files)),
        &mut env.ctx(),
    );
    assert!(a.effects.is_empty());
    assert!(outputs(a.task).is_empty());
    assert!(c.is_upload_dialog_open());
}

fn apply(env: &mut Env, c: &mut Composer, ms: Vec<Message>) {
    for m in ms {
        let _ = c.update(m, &mut env.ctx());
    }
}

fn shown(c: &Composer) -> &str {
    c.uploads
        .dialog
        .as_ref()
        .unwrap()
        .current()
        .unwrap()
        .name
        .as_str()
}

#[test]
fn enter_uploads_the_pasted_file_with_no_click() {
    let mut env = Env::new("t-upk-paste");
    let mut c = Composer::new("R1");
    let mut w = Window::new();
    opened(
        &mut env,
        &mut c,
        &mut w,
        vec![pending("clipboard-20261203-101500.png", None)],
    );
    let (ms, status) = w.send(&c, &env, &[enter()]);
    assert_eq!(sent(&ms), ["Upload::Send"]);
    assert_eq!(status, [iced::event::Status::Captured]);
    let numpad = key_event(Named::Enter, Location::Numpad, Modifiers::empty(), false);
    let (ms, _) = w.send(&c, &env, &[numpad]);
    assert_eq!(sent(&ms), ["Upload::Send"]);
}

#[test]
fn enter_uploads_when_no_field_has_the_focus() {
    let (mut env, mut c, mut w) = (Env::new("t-upk-none"), Composer::new("R1"), Window::new());
    opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
    w.unfocus(&c, &env);
    assert_eq!(w.ring(&c, &env).focused, None);
    let (ms, _) = w.send(&c, &env, &[enter()]);
    assert_eq!(sent(&ms), ["Upload::Send"]);
}

#[test]
fn enter_uploads_from_every_field() {
    for n in 0..3 {
        let (mut env, mut c, mut w) =
            (Env::new("t-upk-fields"), Composer::new("R1"), Window::new());
        opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
        w.operate(&c, &env, &mut field(n));
        assert_eq!(w.ring(&c, &env).focused, Some(n + 1), "field {n}");
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"], "field {n}");
    }
}

#[test]
fn a_file_with_an_error_is_not_sent_by_enter() {
    let (mut env, mut c, mut w) = (Env::new("t-upk-error"), Composer::new("R1"), Window::new());
    opened(
        &mut env,
        &mut c,
        &mut w,
        vec![pending("big.png", Some("too large"))],
    );
    assert_eq!(w.ring(&c, &env).total, 5, "Upload is not focusable");
    for start in [None, Some(0), Some(1), Some(2)] {
        w.start(&c, &env, start);
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert!(no_send(&ms), "{start:?}: {:?}", sent(&ms));
        apply(&mut env, &mut c, ms);
        assert_eq!(shown(&c), "big.png");
        assert!(upload::transfers(env.sid.as_str(), "R1", None).is_empty());
    }

    // The next file of a queue has an error: Enter does not send it either.
    let (mut env, mut c, mut w) = (
        Env::new("t-upk-error-q"),
        Composer::new("R1"),
        Window::new(),
    );
    opened(
        &mut env,
        &mut c,
        &mut w,
        vec![
            pending("ok.png", None),
            pending("big.png", Some("too large")),
        ],
    );
    apply(
        &mut env,
        &mut c,
        vec![Message::Upload(upload::Message::Skip)],
    );
    assert_eq!(shown(&c), "big.png");
    let (ms, _) = w.send(&c, &env, &[enter()]);
    assert!(no_send(&ms), "{:?}", sent(&ms));
}

#[test]
fn a_held_enter_sends_only_the_shown_file() {
    for start in ["nothing", "message", "upload"] {
        let (mut env, mut c, mut w) = (Env::new("t-upk-held"), Composer::new("R1"), Window::new());
        let files = vec![
            pending("a.png", None),
            pending("b.png", None),
            pending("c.png", None),
        ];
        opened(&mut env, &mut c, &mut w, files);
        match start {
            "message" => w.operate(&c, &env, &mut field(2)),
            "upload" => {
                // X, File name, Description, Message, Skip, Cancel, Upload.
                w.unfocus(&c, &env);
                let _ = w.send(&c, &env, &vec![tab(); 7]);
                assert_eq!(w.ring(&c, &env).focused, Some(6));
            }
            _ => w.unfocus(&c, &env),
        }
        // A repeat can come in the same batch as the press.
        let (ms, _) = w.send(&c, &env, &[enter(), held_enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"], "{start}");
        // Without a session `Send` keeps the file; `Skip` runs the same advance.
        apply(
            &mut env,
            &mut c,
            vec![Message::Upload(upload::Message::Skip)],
        );
        assert_eq!(shown(&c), "b.png");
        let (ms, _) = w.send(&c, &env, &[held_enter(), held_enter(), enter_up()]);
        assert!(
            ms.is_empty(),
            "{start}: repeats send nothing: {:?}",
            sent(&ms)
        );
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"], "{start}: a fresh press does");
    }
}

#[test]
fn enter_with_a_modifier_does_not_upload() {
    // Raw flags, not `Modifiers::COMMAND` (LOGO on macOS, CTRL elsewhere).
    for start in [None, Some(0), Some(1), Some(2)] {
        for m in [
            Modifiers::SHIFT,
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::LOGO,
        ] {
            let (mut env, mut c, mut w) =
                (Env::new("t-upk-mods"), Composer::new("R1"), Window::new());
            opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
            w.start(&c, &env, start);
            let (ms, _) = w.send(&c, &env, &chord(m));
            assert!(no_send(&ms), "{start:?} {m:?}: {:?}", sent(&ms));
        }
    }
}

#[test]
fn the_enter_of_an_input_method_does_not_upload() {
    let im = Event::InputMethod;
    for n in 0..3 {
        let (mut env, mut c, mut w) = (Env::new("t-upk-ime"), Composer::new("R1"), Window::new());
        opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
        w.operate(&c, &env, &mut field(n));
        let _ = w.send(
            &c,
            &env,
            &[
                im(input_method::Event::Opened),
                im(input_method::Event::Preedit("ni".into(), Some(0..2))),
            ],
        );
        let (ms, _) = w.send(&c, &env, &[process_key()]);
        assert!(ms.is_empty(), "{n}: {:?}", sent(&ms));
        // The commit types the text, never a Send.
        let (ms, _) = w.send(
            &c,
            &env,
            &[
                im(input_method::Event::Preedit(String::new(), None)),
                im(input_method::Event::Commit("你".into())),
            ],
        );
        assert!(no_send(&ms), "{n}: {:?}", sent(&ms));
    }
}

#[test]
fn the_editor_under_the_dialog_never_gets_the_enter() {
    for tmid in [None, Some("T1")] {
        let mut env = Env::new("t-upk-editor");
        let mut c = match tmid {
            None => Composer::new("R1"),
            Some(t) => {
                env.ws.open_thread("R1", t);
                Composer::for_thread("R1", t)
            }
        };
        let mut w = Window::new();
        opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"], "{tmid:?}");
        apply(&mut env, &mut c, ms);
        assert!(c.is_upload_dialog_open(), "not connected: the file stays");
        for events in [
            vec![held_enter()],
            chord(Modifiers::SHIFT),
            chord(Modifiers::CTRL),
        ] {
            let (ms, _) = w.send(&c, &env, &events);
            assert!(
                ms.iter().all(|m| matches!(m, Message::Upload(_))),
                "{tmid:?}: {:?}",
                sent(&ms)
            );
            apply(&mut env, &mut c, ms);
        }
        assert_eq!(c.text(), "draft", "{tmid:?}: no line break, nothing sent");
        assert!(env.ws.pending_messages("R1").is_empty(), "{tmid:?}");
    }
}

#[test]
fn tab_and_enter_on_the_dialog_buttons() {
    let (mut env, mut c, mut w) = (Env::new("t-upk-tab"), Composer::new("R1"), Window::new());
    opened(
        &mut env,
        &mut c,
        &mut w,
        vec![pending("a.png", None), pending("b.png", None)],
    );
    // X, File name, Description, Message, Skip, Cancel, Upload.
    for (tabs, want) in [
        (1, "Upload::Close"),
        (5, "Upload::Skip"),
        (6, "Upload::Close"),
        (7, "Upload::Send"),
    ] {
        w.unfocus(&c, &env);
        let (ms, _) = w.send(&c, &env, &vec![tab(); tabs]);
        assert!(ms.is_empty());
        let ring = w.ring(&c, &env);
        assert_eq!((ring.total, ring.focused), (7, Some(tabs - 1)));
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), [want], "after {tabs} Tab");
    }
    w.unfocus(&c, &env);
    let (ms, _) = w.send(&c, &env, &[shift_tab()]);
    assert!(ms.is_empty());
    assert_eq!(w.ring(&c, &env).focused, Some(6));
}

#[test]
fn escape_closes_the_dialog_from_anywhere() {
    for start in [None, Some(0), Some(2)] {
        let (mut env, mut c, mut w) = (Env::new("t-upk-esc"), Composer::new("R1"), Window::new());
        opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
        w.start(&c, &env, start);
        let (ms, _) = w.send(&c, &env, &[escape()]);
        assert_eq!(sent(&ms), ["Upload::Close"], "{start:?}");
        apply(&mut env, &mut c, ms);
        assert!(!c.is_upload_dialog_open(), "{start:?}");
    }
}

/// The dialog for one file with "@all minutes" in Message, in a room where
/// that asks first.
fn broad_opened() -> (Env, Composer, Window) {
    let mut env = broad_env("t-upk-broad", Some(20), &["mention-all"]);
    let (mut c, mut w) = (Composer::new("R1"), Window::new());
    opened(&mut env, &mut c, &mut w, vec![pending("a.png", None)]);
    apply(
        &mut env,
        &mut c,
        vec![Message::Upload(upload::Message::Text(
            "@all minutes".into(),
        ))],
    );
    (env, c, w)
}

fn confirming(c: &Composer) -> bool {
    c.uploads
        .dialog
        .as_ref()
        .is_some_and(|d| d.confirm.is_some())
}

#[test]
fn the_broad_confirmation_keeps_its_keys() {
    let (mut env, mut c, mut w) = broad_opened();
    w.operate(&c, &env, &mut field(2));
    let (ms, _) = w.send(&c, &env, &[enter()]);
    assert_eq!(sent(&ms), ["Upload::Send"]);
    apply(&mut env, &mut c, ms);
    assert!(confirming(&c));
    // Neither a held nor a fresh Enter confirms while nothing has the focus.
    let (ms, _) = w.send(&c, &env, &[held_enter(), enter_up(), enter()]);
    assert!(ms.is_empty(), "{:?}", sent(&ms));
    // X, Cancel, Send: Enter on the focused Send confirms.
    let (ms, _) = w.send(&c, &env, &[tab(), tab(), tab(), enter()]);
    assert_eq!(sent(&ms), ["Upload::BroadConfirmed"]);
    // Escape goes back to the upload dialog.
    let (ms, _) = w.send(&c, &env, &[escape()]);
    assert_eq!(sent(&ms), ["Upload::BroadCancelled"]);
}

#[test]
fn a_focused_upload_does_not_focus_the_broad_send() {
    let (mut env, mut c, mut w) = broad_opened();
    // X, File name, Description, Message, Cancel, Upload.
    w.unfocus(&c, &env);
    let _ = w.send(&c, &env, &vec![tab(); 6]);
    assert_eq!(w.ring(&c, &env).focused, Some(5));
    let (ms, _) = w.send(&c, &env, &[enter()]);
    assert_eq!(sent(&ms), ["Upload::Send"]);
    apply(&mut env, &mut c, ms);
    assert!(confirming(&c));
    assert_eq!(w.ring(&c, &env).focused, None);
    let (ms, _) = w.send(&c, &env, &[enter()]);
    assert!(ms.is_empty(), "{:?}", sent(&ms));
    let (ms, _) = w.send(&c, &env, &[shift_tab(), enter()]);
    assert_eq!(sent(&ms), ["Upload::BroadConfirmed"]);
}

#[test]
fn back_from_the_broad_confirmation_nothing_is_focused() {
    for (label, keys) in [
        ("Enter on the close button", vec![tab(), enter()]),
        ("Enter on Cancel", vec![tab(), tab(), enter()]),
        ("Escape on Cancel", vec![tab(), tab(), escape()]),
    ] {
        let (mut env, mut c, mut w) = broad_opened();
        w.operate(&c, &env, &mut field(2));
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"]);
        apply(&mut env, &mut c, ms);
        assert!(confirming(&c));
        let (ms, _) = w.send(&c, &env, &keys);
        assert_eq!(sent(&ms), ["Upload::BroadCancelled"], "{label}");
        apply(&mut env, &mut c, ms);
        assert!(c.is_upload_dialog_open() && !confirming(&c));
        assert_eq!(w.ring(&c, &env).focused, None, "{label}");
        // The question again, never a Close from a button kept focused.
        let (ms, _) = w.send(&c, &env, &[enter()]);
        assert_eq!(sent(&ms), ["Upload::Send"], "{label}");
    }
}
