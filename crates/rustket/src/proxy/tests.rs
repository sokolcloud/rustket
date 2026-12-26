use std::io::Write;
use std::sync::{Arc, Mutex};

use rocketchat::proxy::{Installed, Origin, Unsupported};
use rustket_core::secrets::{MemoryStore, SecretBackend, SecretStore};

use super::view::{Data, as_dialog, card};
use super::*;
use crate::tree_probe::{overflow, states, text_input_tag, texts};

const LANGUAGES: [&str; 5] = ["en", "ru", "es", "th", "zh"];

fn form(address: &str, user: &str, password: &str) -> Form {
    Form {
        mode: ProxyMode::Manual,
        address: address.into(),
        user: user.into(),
        password: password.into(),
        ..Form::default()
    }
}

fn prefs(address: &str, user: &str) -> ProxyPrefs {
    ProxyPrefs {
        mode: ProxyMode::Manual,
        address: address.into(),
        bypass: String::new(),
        user: user.into(),
    }
}

fn secret(address: &str, user: &str, password: &str) -> Secret {
    Secret {
        address: address.into(),
        user: user.into(),
        password: password.into(),
    }
}

fn save(form: &mut Form, saved: &Saved) -> Result<(ProxyPrefs, Password), Problem> {
    match form.update(Message::Save, &ProxyPrefs::default(), saved) {
        Some(Ask::Save(prefs, password)) => Ok((prefs, password)),
        other => {
            assert_eq!(other, None);
            Err(form.problem.clone().unwrap())
        }
    }
}

/// The saved password goes to the proxy and with the user name it was entered for, not to
/// another one that stands in the config.
#[test]
fn a_password_belongs_to_one_proxy_and_user() {
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    let sign_in = |p: &ProxyPrefs, saved: &Saved| match choice(p, saved) {
        Choice::Manual { sign_in, .. } => sign_in,
        other => panic!("{other:?}"),
    };
    let right = SignIn::Basic {
        user: "me".into(),
        password: "pw".into(),
    };
    assert!(sign_in(&prefs("http://a.test:80", "me"), &saved) == right);
    for (address, user) in [
        ("http://b.test:80", "me"),
        ("http://a.test:81", "me"),
        ("https://a.test:80", "me"),
        ("http://a.test:80", "you"),
        ("http://a.test:80", ""),
    ] {
        let got = sign_in(&prefs(address, user), &saved);
        assert!(got == SignIn::None, "{address} {user}");
    }
    // Without a password the name alone is not sent either.
    for saved in [Saved::Unread, Saved::Nothing, Saved::Unreadable] {
        assert!(sign_in(&prefs("http://a.test:80", "me"), &saved) == SignIn::None);
    }
    for (mode, is) in [
        (ProxyMode::System, Choice::System),
        (ProxyMode::None, Choice::None),
    ] {
        let p = ProxyPrefs {
            mode,
            ..prefs("http://a.test:80", "me")
        };
        assert!(choice(&p, &saved) == is);
    }
}

#[test]
fn a_sign_in_in_the_address_moves_into_the_fields() {
    let mut f = form("http://me:p%41w@A.test", "", "");
    let (p, password) = save(&mut f, &Saved::Nothing).unwrap();
    assert_eq!(p, prefs("http://a.test:80", "me"));
    let entered = secret("http://a.test:80", "me", "pAw");
    assert!(password == Password::New(entered));
    // Also when it is not saved: it does not stay readable in the address.
    let mut f = form("me:pw@a.test", "", "");
    f.bypass = "http://".into();
    assert!(save(&mut f, &Saved::Nothing).is_err());
    assert_eq!(f.address, "http://a.test:80");
    assert_eq!((&*f.user, &*f.password), ("me", "pw"));
    // What was typed into the fields counts before it.
    let mut f = form("me:pw@a.test", "you", "other");
    let (p, password) = save(&mut f, &Saved::Nothing).unwrap();
    assert_eq!(p.user, "you");
    assert!(password == Password::New(secret("http://a.test:80", "you", "other")));
}

#[test]
fn what_is_wrong_is_said_at_its_field() {
    let long = "x".repeat(256);
    let longest_user = "%".repeat(MAX_PROXY_USER);
    let longest = "%".repeat(MAX_PROXY_PASSWORD);
    let too_long_user = format!("{longest_user}x");
    let too_long = format!("{longest}x");
    let many = "b.test, ".repeat(MAX_PROXY_EXCEPTIONS);
    let one_more = format!("{many}c.test");
    let much = format!("b.test,{}c.test", " ".repeat(MAX_PROXY_EXCEPTIONS_TEXT));
    for (address, user, password, bypass, problem) in [
        (" ", "", "", "", Problem::NoAddress),
        ("socks4://a.test", "", "", "", Problem::Scheme),
        ("ftp://a.test:1", "", "", "", Problem::Scheme),
        ("http://a.test/proxy.pac", "", "", "", Problem::Path),
        ("a.test:80/x?y", "", "", "", Problem::Path),
        ("a b", "", "", "", Problem::Address),
        ("a.test:99999", "", "", "", Problem::Address),
        ("http://", "", "", "", Problem::Address),
        ("http//a.test:8080", "", "", "", Problem::Address),
        ("HTTPS:/a.test", "", "", "", Problem::Address),
        ("http:a.test/", "", "", "", Problem::Address),
        ("https.test/x", "", "", "", Problem::Path),
        ("a.test", "", "pw", "", Problem::NoUser),
        ("a.test", "me", "", "", Problem::NoPassword),
        ("me@a.test", "", "", "", Problem::NoPassword),
        // Its password is not another user's.
        ("me:pw@a.test", "you", "", "", Problem::NoPassword),
        ("a.test", "m:e", "pw", "", Problem::SignIn),
        ("socks5://a.test", &long, "pw", "", Problem::SignIn),
        ("socks5://a.test", "me", &long, "", Problem::SignIn),
        ("a.test", &too_long_user, "pw", "", Problem::SignIn),
        ("https://a.test", "me", &too_long, "", Problem::SignIn),
        ("a.test", "", "", &one_more, Problem::TooMany),
        ("a.test", "", "", &much, Problem::TooMany),
        (
            "a.test",
            "",
            "",
            "b.test, 10.0.0.0/99; http:// c.test",
            Problem::Bypass(vec!["10.0.0.0/99".into(), "http://".into()]),
        ),
    ] {
        let mut f = form(address, user, password);
        f.bypass = bypass.into();
        assert_eq!(save(&mut f, &Saved::Nothing), Err(problem), "{address}");
        // Typing on takes the text away.
        f.update(Message::User("x".into()), &prefs("", ""), &Saved::Nothing);
        assert_eq!(f.problem, None);
    }
    for (address, user, password, bypass) in [
        ("a.test", "", "", ""),
        ("https://[::1]:1", "me", "p:w", "*.b.test, <local>, 10.*"),
        ("socks5://a.test", "m:e", "pw", "<-loopback>"),
        ("a.test", "me", &long, "10.0.0.0/8 b.test:443"),
        ("https://a.test", &longest_user, &longest, &many),
    ] {
        let mut f = form(address, user, password);
        f.bypass = bypass.into();
        let (p, password) = save(&mut f, &Saved::Nothing).unwrap();
        let saved = match password {
            Password::New(secret) => Saved::Password(secret),
            _ => Saved::Nothing,
        };
        // And it can be used.
        let Choice::Manual {
            address,
            bypass,
            sign_in,
        } = choice(&p, &saved)
        else {
            panic!("{address}");
        };
        assert_eq!(sign_in == SignIn::None, user.is_empty(), "{address}");
        let rules = Rules::manual(&address, &bypass, sign_in);
        assert!(matches!(rules.https(), Entry::Via(_)), "{address}");
    }
    // The limits of the list are those of its reader.
    assert!(Bypass::parse(&one_more) == Bypass::parse(&many));
    let all_but_one = many.strip_suffix("b.test, ").unwrap();
    assert!(Bypass::parse(all_but_one) != Bypass::parse(&many));
    assert!(Bypass::parse(&much) == Bypass::parse("b.test"));
}

/// Texts that look like an address or an exception and are none.
#[test]
fn what_is_no_address_and_no_exception_is_refused() {
    for address in [
        "8080",
        "192.168.1:3128",
        "proxy.example.com,8080",
        "proxy.example.com;8080",
        "http=proxy.example.com:8080",
    ] {
        let got = save(&mut form(address, "", ""), &Saved::Nothing);
        assert_eq!(got, Err(Problem::Address), "{address}");
    }
    for bypass in [
        "192.168.1",
        "10.0.0.0-10.0.0.255",
        "10.0.0.1-20",
        "192.168.1.0-24",
        "\"chat.example.com\"",
    ] {
        let mut f = form("a.test", "", "");
        f.bypass = bypass.into();
        let problem = Problem::Bypass(vec![bypass.into()]);
        assert_eq!(save(&mut f, &Saved::Nothing), Err(problem));
    }
    // A range with spaces, and not only the address before and the one after it.
    let mut f = form("a.test", "", "");
    f.bypass = "10.0.0.1 - 10.0.0.20".into();
    let problem = Problem::Bypass(vec!["-".into()]);
    assert_eq!(save(&mut f, &Saved::Nothing), Err(problem));
}

#[test]
fn other_commas_separate_exceptions_too() {
    let mut f = form("a.test", "", "");
    f.bypass = "b.test，c.test、d.test；e.test".into();
    let (p, _) = save(&mut f, &Saved::Nothing).unwrap();
    assert_eq!(p.bypass, "b.test,c.test,d.test,e.test");
}

/// What `view` publishes for `key`, pressed (with Ctrl or Cmd when `command`) in the input
/// `focused`, with `clipboard` to paste.
fn press<M>(
    view: iced::Element<'_, M>,
    focused: &'static str,
    key: iced::keyboard::Key,
    command: bool,
    clipboard: &str,
) -> Vec<M> {
    use iced::advanced::clipboard::{Clipboard, Kind};
    use iced::keyboard::{Event, Location, Modifiers, key::NativeCode, key::Physical};
    use iced_runtime::user_interface::{Cache, UserInterface};
    struct Clip(String);
    impl Clipboard for Clip {
        fn read(&self, _: Kind) -> Option<String> {
            Some(self.0.clone())
        }
        fn write(&mut self, _: Kind, _: String) {}
    }
    let mut renderer = crate::tree_probe::renderer();
    let size = iced::Size::new(600.0, 900.0);
    let mut ui = UserInterface::build(view, size, Cache::default(), &mut renderer);
    let mut focus = iced::advanced::widget::operation::focusable::focus::<()>(focused.into());
    ui.operate(&renderer, &mut focus);
    let modifiers = if command {
        Modifiers::COMMAND
    } else {
        Modifiers::empty()
    };
    let events = [
        Event::ModifiersChanged(modifiers),
        Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Unidentified(NativeCode::Unidentified),
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        },
    ];
    let mut out = Vec::new();
    let _ = ui.update(
        &events.map(iced::Event::Keyboard),
        iced::mouse::Cursor::Unavailable,
        &mut renderer,
        &mut Clip(clipboard.into()),
        &mut out,
    );
    out
}

#[test]
fn a_pasted_list_keeps_its_separators() {
    use super::paste::{one_line, tidy};
    for (pasted, line) in [
        ("b.test", "b.test"),
        (" b.test, c.test", " b.test, c.test"),
        ("b.test\r\nc.test", "b.test, c.test"),
        ("b.test\tc.test\n\n\td.test", "b.test, c.test, d.test"),
        ("b.test,\nc.test;\nd.test", "b.test, c.test; d.test"),
        ("b.test\u{2028}c.test", "b.test, c.test"),
    ] {
        assert_eq!(one_line(pasted), line, "{pasted:?}");
    }
    // Whole lines are entries of their own, wherever they are put.
    for (before, pasted, after, all) in [
        ("a.test", "b.test\n", "", "a.test, b.test"),
        ("a.test", "\r\nb.test", "", "a.test, b.test"),
        ("", "b.test\r\nc.test\r\n", "", "b.test, c.test"),
        ("a.test, ", " \tb.test\n", "", "a.test, b.test"),
        ("a.test,", "b.test\n", ";d.test", "a.test,b.test;d.test"),
        ("", "b.test\n", "a.test", "b.test, a.test"),
        (
            "a.test",
            "b.test\u{2028}",
            "c.test",
            "a.test, b.test, c.test",
        ),
        ("a.test", "\n", "b.test", "a.test, b.test"),
        // Inside of a word where there is no line end.
        ("a.", "test", "", "a.test"),
    ] {
        let got = tidy(format!("{before}{}{after}", one_line(pasted)));
        assert_eq!(got, all, "{before:?} {pasted:?} {after:?}");
    }
    let (mut p, saved) = (prefs("http://a.test:80", ""), Saved::Nothing);
    p.bypass = "a.test, ".into();
    let d = data(&p, &saved, None);
    let paste = |id| {
        let key = iced::keyboard::Key::Character("v".into());
        press(card(None, &d), id, key, true, "b.test\nc.test")
    };
    let all = "a.test, b.test, c.test";
    let got = paste("proxy-bypass");
    assert!(got == [Message::Bypass(all.into())], "{got:?}");
    p.bypass = "a.test".into();
    let d = data(&p, &saved, None);
    let paste = |id| {
        let key = iced::keyboard::Key::Character("v".into());
        press(card(None, &d), id, key, true, "b.test\n")
    };
    let got = paste("proxy-bypass");
    assert!(got == [Message::Bypass("a.test, b.test".into())], "{got:?}");
    // Only there.
    assert!(paste("proxy-user") == [Message::User("b.test".into())]);
}

#[test]
fn a_saved_password_need_not_be_typed_again() {
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    let (_, password) = save(&mut form("a.test", " me ", ""), &saved).unwrap();
    assert!(password == Password::Kept);
    for (address, user) in [
        ("b.test", "me"),
        ("a.test", "you"),
        ("https://a.test", "me"),
    ] {
        let got = save(&mut form(address, user, ""), &saved);
        assert_eq!(got, Err(Problem::NoPassword), "{address} {user}");
    }
    // Without a user name it goes.
    let (_, password) = save(&mut form("a.test", "", ""), &saved).unwrap();
    assert!(password == Password::None);
}

#[test]
fn only_a_click_asks_for_something() {
    let p = prefs("http://a.test:80", "");
    let mut f = Form::of(&p);
    for m in [
        Message::Address("b.test".into()),
        Message::Bypass("c.test".into()),
        Message::User("me".into()),
        Message::Password("pw".into()),
        Message::Mode(ProxyMode::Manual),
    ] {
        assert_eq!(f.update(m, &p, &Saved::Nothing), None);
    }
    let ask = f.update(Message::Mode(ProxyMode::None), &p, &Saved::Nothing);
    assert_eq!(ask, Some(Ask::Mode(ProxyMode::None)));
    // Back to what is in force already.
    let system = ProxyPrefs::default();
    let mut f = Form::of(&system);
    let ask = f.update(Message::Mode(ProxyMode::Manual), &system, &Saved::Nothing);
    assert_eq!(ask, None);
    let ask = f.update(Message::Mode(ProxyMode::System), &system, &Saved::Nothing);
    assert_eq!(ask, None);
}

#[test]
fn the_store_holds_the_password_with_its_proxy() {
    let store = MemoryStore::new();
    assert_eq!(Saved::read(&store), Saved::Nothing);
    let saved = Saved::Password(secret("http://a.test:80", "me", "p\"w ü"));
    saved.secret().unwrap().store(&store).unwrap();
    assert!(Saved::read(&store) == saved);
    store.set(SECRET_KEY, "pw").unwrap();
    assert_eq!(Saved::read(&store), Saved::Unreadable);
    let long = "x".repeat(MAX_PROXY_PASSWORD + 1);
    let long = secret("http://a.test:80", "me", &long);
    long.store(&store).unwrap();
    assert_eq!(Saved::read(&store), Saved::Unreadable);
}

/// A writer into a shared buffer.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn no_proxy_secret_in_debug_or_log() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let mut shown = String::new();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("the log is read");
        let store = MemoryStore::new();
        let mut f = Form::default();
        for m in [
            Message::Mode(ProxyMode::Manual),
            Message::Address("http://Xus3r:Xs3cret@a.test".into()),
            Message::User("Xus3r".into()),
            Message::Password("Xs3cret".into()),
            Message::Save,
        ] {
            shown += &format!("{m:?} ");
            shown += &format!("{:?} ", crate::message::Message::Proxy(m.clone()));
            let m2 = crate::screens::settings::Message::Proxy(m.clone());
            shown += &format!(
                "{m2:?} {:?} ",
                crate::component::Effect::Proxy(m2_inner(&m2))
            );
            let ask = f.update(m, &ProxyPrefs::default(), &Saved::Nothing);
            shown += &format!("{f:?} {ask:?} ");
            if let Some(Ask::Save(p, Password::New(secret))) = ask {
                secret.store(&store).unwrap();
                let saved = Saved::Password(secret);
                let order = Order::Set(choice(&p, &saved));
                shown += &format!("{p:?} {saved:?} {order:?} ");
            }
        }
        assert!(matches!(Saved::read(&store), Saved::Password(_)));
        store.set(SECRET_KEY, "Xs3cret").unwrap();
        shown += &format!("{:?}", Saved::read(&store));
    });
    assert!(
        shown.contains("Save(") && shown.contains("Secret(..)"),
        "{shown}"
    );
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("the log is read"));
    for text in [&shown, &log] {
        assert!(!text.contains("s3cret") && !text.contains("us3r"), "{text}");
    }
}

fn m2_inner(m: &crate::screens::settings::Message) -> Message {
    match m {
        crate::screens::settings::Message::Proxy(m) => m.clone(),
        other => panic!("{other:?}"),
    }
}

fn via(address: &str) -> Entry {
    Rules::manual(address, "", SignIn::None).http().clone()
}

#[test]
fn the_systems_proxy_in_words() {
    let (a, b, direct) = (via("a.test:1"), via("socks5://b.test"), Entry::Direct);
    let a2 = via("a.test:1");
    let says = |http, https, origin, unsupported| {
        super::view::describe(http, https, origin, unsupported, false)
    };
    let system = |http, https, unsupported| says(http, https, Origin::System, unsupported);
    let used = |proxy: &str| t!("settings.proxy_in_use", proxy = proxy).into_owned();
    assert_eq!(system(&a, &a, None), used("http://a.test:1"));
    assert_eq!(system(&a, &a2, None), used("http://a.test:1"));
    assert_eq!(
        system(&a, &b, None),
        used("socks5://b.test:1080 (https), http://a.test:1 (http)")
    );
    assert_eq!(system(&direct, &a, None), used("http://a.test:1 (https)"));
    assert_eq!(
        system(&direct, &direct, None),
        t!("settings.proxy_system_none")
    );
    let script = t!("settings.proxy_script");
    let unsupported = Some(Unsupported::Automatic);
    assert_eq!(system(&direct, &direct, unsupported), script);
    assert_eq!(
        system(&a, &a, unsupported),
        format!("{} {script}", used("http://a.test:1"))
    );
    assert_eq!(
        system(&direct, &direct, Some(Unsupported::Entry)),
        t!("settings.proxy_unknown_kind")
    );
    let environment = |http, https| says(http, https, Origin::Environment, None);
    assert_eq!(
        environment(&a, &a),
        t!("settings.proxy_in_use_env", proxy = "http://a.test:1")
    );
    let unusable = &Entry::Unusable;
    assert_eq!(
        environment(unusable, unusable),
        t!("settings.proxy_env_unusable")
    );
    // The servers with http:// are reached.
    let only_https = t!("settings.proxy_env_unusable_https");
    assert_eq!(environment(&direct, unusable), only_https);
    let used = t!(
        "settings.proxy_in_use_env",
        proxy = "http://a.test:1 (http)"
    );
    assert_eq!(environment(&a, unusable), format!("{used} {only_https}"));
    // The servers with https:// are reached.
    let only_http = t!("settings.proxy_env_unusable_http");
    assert_eq!(environment(&Entry::Unusable, &direct), only_http);
    let used = t!(
        "settings.proxy_in_use_env",
        proxy = "http://a.test:1 (https)"
    );
    assert_eq!(
        environment(&Entry::Unusable, &a),
        format!("{used} {only_http}")
    );
}

/// That no proxy is set is said only where the system's settings were read.
#[test]
fn settings_that_were_not_read_are_told() {
    let (p, saved) = (ProxyPrefs::default(), Saved::Nothing);
    let mut d = data(&p, &saved, None);
    d.unread = true;
    let has = |d: &Data<'_>, key: &str| texts(card(None, d)).contains(&t!(key).into_owned());
    assert!(has(&d, "settings.proxy_system_unread"));
    assert!(!has(&d, "settings.proxy_system_none"));
    // What was read before that is in use still.
    let rules = Rules::manual("a.test:1", "", SignIn::None);
    d.installed = Arc::new(Installed { rules, revision: 1 });
    let used = t!("settings.proxy_in_use", proxy = "http://a.test:1");
    assert!(texts(card(None, &d)).iter().any(|t| *t == used));
    assert!(!has(&d, "settings.proxy_system_unread"));
    d = data(&p, &saved, None);
    assert!(!has(&d, "settings.proxy_system_unread"));
}

fn data<'a>(prefs: &'a ProxyPrefs, saved: &'a Saved, store: Option<SecretBackend>) -> Data<'a> {
    Data {
        prefs,
        saved,
        store,
        kept: Kept::Stored,
        installed: Arc::new(Installed {
            rules: Rules::direct(),
            revision: 0,
        }),
        unread: false,
    }
}

/// Where the password is kept is said as it is, and that it goes out readable.
#[test]
fn the_card_says_what_holds() {
    let p = prefs("http://a.test:80", "me");
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    let shown = |d: &Data<'_>, form: Option<&Form>| texts(card(form, d));
    let has = |shown: &[String], key: &str| shown.contains(&t!(key).into_owned());
    let stores = [
        (Some(SecretBackend::Keyring), "settings.proxy_store_keyring"),
        (Some(SecretBackend::File), "settings.proxy_store_file"),
        (Some(SecretBackend::Memory), "settings.proxy_store_memory"),
        (
            Some(SecretBackend::MemoryByPolicy),
            "settings.proxy_store_memory",
        ),
        (
            Some(SecretBackend::MemoryForced),
            "settings.proxy_store_memory",
        ),
        (None, "settings.secret_store_loading"),
    ];
    for (store, key) in stores {
        assert!(
            has(&shown(&data(&p, &saved, store), None), key),
            "{store:?}"
        );
    }
    let keyring = Some(SecretBackend::Keyring);
    let refused = Data {
        kept: Kept::Refused,
        ..data(&p, &saved, keyring)
    };
    let waiting = Data {
        kept: Kept::Waiting,
        ..data(&p, &saved, keyring)
    };
    let s = shown(&waiting, None);
    assert!(has(&s, "settings.secret_store_loading"));
    assert!(!has(&s, "settings.proxy_store_keyring"));
    let s = shown(&refused, None);
    assert!(has(&s, "settings.proxy_store_memory"));
    assert!(!has(&s, "settings.proxy_store_keyring"));

    let d = data(&p, &saved, keyring);
    assert!(has(&shown(&d, None), "settings.proxy_password_kept"));
    let other = form("http://a.test:81", "me", "");
    assert!(!has(
        &shown(&d, Some(&other)),
        "settings.proxy_password_kept"
    ));
    let lost = data(&p, &Saved::Unreadable, keyring);
    assert!(has(
        &shown(&lost, None),
        "settings.proxy_password_unreadable"
    ));

    for (address, clear) in [
        ("a.test", true),
        ("socks5://a.test", true),
        ("", true),
        ("https://a.test", false),
        (" HTTPS://a.test:", false),
    ] {
        let s = shown(&d, Some(&form(address, "", "")));
        assert_eq!(has(&s, "settings.proxy_in_clear"), clear, "{address}");
    }
    let system = ProxyPrefs::default();
    let s = shown(&data(&system, &saved, keyring), None);
    assert!(has(&s, "settings.proxy_system_none"));
    assert!(!has(&s, "settings.proxy_save") && !has(&s, "settings.proxy_in_clear"));
}

/// Where a password is kept is said only when there is one or one is being entered.
#[test]
fn where_the_password_is_kept_is_said_with_a_password() {
    let keyring = Some(SecretBackend::Keyring);
    let says = |saved: &Saved, user: &str, password: &str| {
        let p = prefs("http://a.test:80", user);
        let f = form("http://a.test:80", user, password);
        let shown = texts(card(Some(&f), &data(&p, saved, keyring)));
        shown.contains(&t!("settings.proxy_store_keyring").into_owned())
    };
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    assert!(says(&saved, "me", ""));
    assert!(says(&Saved::Nothing, "", "p"));
    assert!(says(&Saved::Unread, "me", ""));
    assert!(!says(&Saved::Nothing, "me", ""));
    assert!(!says(&Saved::Unread, "", ""));
}

/// With a user name the card says that a password is missing, or cannot be read, and that it
/// goes out readable only when there is one.
#[test]
fn a_missing_password_is_said() {
    let keyring = Some(SecretBackend::Keyring);
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    let keys = [
        "settings.proxy_password_kept",
        "settings.proxy_password_unreadable",
        "settings.proxy_no_password",
        "settings.proxy_in_clear",
    ];
    for (known, user, password, is) in [
        (&saved, "me", "", [true, false, false, true]),
        // Another one is being entered.
        (&saved, "me", "x", [false, false, false, true]),
        (&saved, "you", "", [false, false, true, true]),
        (&Saved::Nothing, "me", "", [false, false, true, false]),
        (&Saved::Nothing, "me", "x", [false, false, false, true]),
        (&Saved::Nothing, "", "", [false; 4]),
        (&Saved::Unreadable, "me", "", [false, true, false, false]),
        (&Saved::Unreadable, "", "", [false; 4]),
        // Nobody knows yet.
        (&Saved::Unread, "me", "", [false; 4]),
    ] {
        let p = prefs("http://a.test:80", "me");
        let f = form("http://a.test:80", user, password);
        let shown = texts(card(Some(&f), &data(&p, known, keyring)));
        let has = keys.map(|key| shown.contains(&t!(key).into_owned()));
        assert_eq!(has, is, "{known:?} {user} {password}");
    }
}

/// The two other choices say that a password is saved for a manual proxy.
#[test]
fn a_password_that_is_not_in_use_is_said() {
    let saved = Saved::Password(secret("http://a.test:80", "me", "pw"));
    for (known, is) in [
        (&saved, true),
        (&Saved::Unreadable, true),
        (&Saved::Nothing, false),
        (&Saved::Unread, false),
    ] {
        for mode in [ProxyMode::System, ProxyMode::None, ProxyMode::Manual] {
            let p = ProxyPrefs {
                mode,
                ..prefs("http://a.test:80", "me")
            };
            let d = data(&p, known, Some(SecretBackend::Keyring));
            let f = Form::of(&p);
            for view in [card(None, &d), as_dialog(&f, &d, |m| m, Message::Save)] {
                let shown = texts(view);
                for key in [
                    "settings.proxy_password_unused",
                    "settings.proxy_password_delete",
                ] {
                    let has = shown.contains(&t!(key).into_owned());
                    assert_eq!(has, is && mode != ProxyMode::Manual, "{known:?} {mode:?}");
                }
            }
        }
    }
}

/// "Manual" shows what was saved before; in force it is only once it is saved.
#[test]
fn a_proxy_that_is_not_in_use_is_said() {
    let line = t!("settings.proxy_not_in_use").into_owned();
    let saved = Saved::Nothing;
    for mode in [ProxyMode::System, ProxyMode::None, ProxyMode::Manual] {
        let p = ProxyPrefs {
            mode,
            ..prefs("http://a.test:80", "")
        };
        let d = data(&p, &saved, None);
        let f = Form {
            mode: ProxyMode::Manual,
            ..Form::of(&p)
        };
        let not_yet = mode != ProxyMode::Manual;
        let shown = texts(card(Some(&f), &d));
        assert_eq!(shown.contains(&line), not_yet, "{mode:?}");
        if not_yet {
            let at = |text: &str| shown.iter().position(|t| t == text);
            assert!(at(&line) < at(&t!("settings.proxy_address")));
            assert!(!texts(card(None, &d)).contains(&line));
        }
        let shown = texts(as_dialog(&f, &d, |m| m, Message::Save));
        assert_eq!(shown.contains(&line), not_yet, "{mode:?}");
    }
}

#[test]
fn every_problem_is_shown() {
    let (p, saved) = (prefs("", ""), Saved::Nothing);
    let d = data(&p, &saved, None);
    for problem in [
        Problem::NoAddress,
        Problem::Scheme,
        Problem::Path,
        Problem::Address,
        Problem::Bypass(vec!["x/y".into()]),
        Problem::TooMany,
        Problem::NoUser,
        Problem::NoPassword,
        Problem::SignIn,
    ] {
        let mut f = Form::of(&p);
        let text = problem.text();
        assert!(!text.contains("settings."), "{text}");
        assert!(!texts(card(Some(&f), &d)).contains(&text));
        f.problem = Some(problem);
        assert!(texts(card(Some(&f), &d)).contains(&text), "{text}");
        let dialog = as_dialog(&f, &d, |m| m, Message::Save);
        assert!(texts(dialog).contains(&text), "{text}");
    }
}

#[test]
fn save_is_a_click_or_return() {
    use iced::keyboard::{Key, key::Named};
    let (p, saved) = (prefs("http://a.test:80", ""), Saved::Nothing);
    let d = data(&p, &saved, None);
    let f = Form::of(&p);
    let views = || {
        [
            card(Some(&f), &d),
            as_dialog(&f, &d, |m| m, Message::Mode(p.mode)),
        ]
    };
    for view in views() {
        let got = crate::tree_probe::click_text(view, &t!("settings.proxy_save"));
        assert!(got == Some(vec![Message::Save]), "{got:?}");
    }
    for id in [
        "proxy-address",
        "proxy-bypass",
        "proxy-user",
        "proxy-password",
    ] {
        for view in views() {
            let got = press(view, id, Key::Named(Named::Enter), false, "");
            assert!(got == [Message::Save], "{id} {got:?}");
        }
    }
}

/// Passwords of one length look the same.
#[test]
fn the_password_is_not_readable() {
    let (p, saved) = (prefs("http://a.test:80", ""), Saved::Nothing);
    let d = data(&p, &saved, None);
    let dir = tempfile::tempdir().unwrap();
    let picture = |user: &str, password: &str| {
        let f = form("http://a.test:80", user, password);
        crate::tree_probe::shoot(card(Some(&f), &d), 400.0, 700.0, dir.path(), "x.png");
        std::fs::read(dir.path().join("x.png")).unwrap()
    };
    let one = picture("abc", "abc");
    assert!(one == picture("abc", "wwi"));
    assert!(one != picture("abc", "abcd"));
    assert!(one != picture("wwi", "abc"));
}

/// The card says what is in force in the process.
#[test]
fn the_card_reads_the_rules_in_force() {
    let (p, saved) = (ProxyPrefs::default(), Saved::Nothing);
    let mut d = data(&p, &saved, None);
    let rules = Rules::from_environment(|n| (n == "HTTPS_PROXY").then(|| "a.test:1".into()));
    d.installed = Arc::new(Installed { rules, revision: 1 });
    let line = t!(
        "settings.proxy_in_use_env",
        proxy = "http://a.test:1 (https)"
    );
    let f = Form::of(&p);
    for view in [card(None, &d), as_dialog(&f, &d, |m| m, Message::Save)] {
        assert!(texts(view).iter().any(|t| *t == line));
    }
}

/// The four fields are the ones Tab goes through, on the card and in the dialog.
#[test]
fn the_fields_take_the_focus() {
    let (p, saved) = (prefs("http://a.test:80", ""), Saved::Nothing);
    let d = data(&p, &saved, None);
    let f = Form::of(&p);
    let dialog = as_dialog(&f, &d, |m| m, Message::Save);
    for mut view in [card(None, &d), dialog] {
        let mut tree = iced::advanced::widget::Tree::new(&view);
        view.as_widget_mut().diff(&mut tree);
        assert_eq!(states(&tree, text_input_tag()).len(), 4);
    }
}

/// The states of the card, for the pictures.
fn pictured() -> Vec<(&'static str, ProxyPrefs, Option<Form>, Rules)> {
    let system = ProxyPrefs::default;
    let none = ProxyPrefs {
        mode: ProxyMode::None,
        ..system()
    };
    let unused = ProxyPrefs {
        user: "maria".into(),
        ..system()
    };
    let manual = ProxyPrefs {
        bypass: "chat.example.com, 10.*".into(),
        ..prefs("http://proxy.example.com:8080", "maria")
    };
    let long = format!(
        "http://{}.example.com:8080",
        "proxy-of-the-office".repeat(3)
    );
    let used = |address: &str| {
        let address = address.to_owned();
        Rules::from_environment(move |n| (n == "HTTPS_PROXY").then(|| address.clone()))
    };
    let only_http = Rules::from_environment(|n| match n {
        "HTTPS_PROXY" => Some("proxy.example.com:8080".into()),
        "HTTP_PROXY" => Some("socks4://x".into()),
        _ => None,
    });
    let not_yet = ProxyPrefs {
        mode: ProxyMode::None,
        ..manual.clone()
    };
    let chosen = Form {
        mode: ProxyMode::Manual,
        ..Form::of(&not_yet)
    };
    let empty = form("", "", "");
    let mut many = Form::of(&manual);
    many.problem = Some(Problem::TooMany);
    let mut wrong = form("socks4://proxy.example.com", "maria", "");
    wrong.problem = Some(Problem::Scheme);
    let mut unread = Form::of(&manual);
    unread.problem = Some(Problem::Bypass(vec![
        "x".repeat(NAMED_CHARS),
        "10.0.0.0/99".into(),
    ]));
    vec![
        ("system", system(), None, Rules::direct()),
        ("system-used", system(), None, used(&long)),
        ("system-unusable", system(), None, used("socks4://x")),
        ("none", none, None, Rules::direct()),
        ("system-password", unused, None, Rules::direct()),
        ("system-unusable-http", system(), None, only_http),
        ("manual", manual.clone(), None, Rules::direct()),
        ("manual-not-in-use", not_yet, Some(chosen), Rules::direct()),
        ("manual-empty", system(), Some(empty), Rules::direct()),
        (
            "error-too-many",
            manual.clone(),
            Some(many),
            Rules::direct(),
        ),
        ("error", system(), Some(wrong), Rules::direct()),
        ("error-exceptions", manual, Some(unread), Rules::direct()),
    ]
}

/// Every state in every language, light and dark, narrow and wide, into `$RUSTKET_SHOT_DIR`; no
/// text runs out of its place. It switches the locale of the process: run it alone
/// (`cargo test -p rustket --lib proxy_pictures -- --ignored`).
#[test]
#[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
fn proxy_pictures() {
    use rustket_ui::theme::Mode;
    struct EnglishAfter;
    impl Drop for EnglishAfter {
        fn drop(&mut self) {
            rust_i18n::set_locale("en");
        }
    }
    let dir = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let _english = EnglishAfter;
    let maria = Saved::Password(secret("http://proxy.example.com:8080", "maria", "pw"));
    for language in LANGUAGES {
        rust_i18n::set_locale(language);
        for (name, p, form, rules) in pictured() {
            let saved = if p.user.is_empty() {
                Saved::Nothing
            } else {
                maria.clone()
            };
            let d = Data {
                installed: Arc::new(Installed { rules, revision: 0 }),
                ..data(&p, &saved, Some(SecretBackend::File))
            };
            let dialog_form = form.clone().unwrap_or_else(|| Form::of(&p));
            for (size, width) in [("narrow", 330.0), ("wide", 620.0)] {
                let height = if dialog_form.mode == ProxyMode::Manual {
                    860.0
                } else {
                    360.0
                };
                let view = || {
                    iced::widget::container(card(form.as_ref(), &d))
                        .padding(rustket_ui::theme::SPACE_3)
                };
                let o = overflow(view(), width, height);
                assert!(
                    o.overdrawn.is_empty(),
                    "{language} {name} {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{language} {name} {size}");
                let Some(dir) = &dir else { continue };
                for (mode, light) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
                    let file = format!("card-{name}-{language}-{size}-{light}.png");
                    crate::tree_probe::shoot_in(view(), width, height, dir, &file, mode, None);
                }
            }
            let view = || as_dialog(&dialog_form, &d, |m| m, Message::Save);
            // Its shadow lies beyond it, so only the texts are asked about.
            let o = overflow(view(), 432.0, 900.0);
            assert!(
                o.overdrawn.is_empty(),
                "{language} {name} {:?}",
                o.overdrawn
            );
            if let Some(dir) = &dir {
                let file = format!("dialog-{name}-{language}.png");
                crate::tree_probe::shoot(view(), 460.0, 900.0, dir, &file);
            }
        }
    }
}
