//! The pages of the browser sign-in in a real browser: a headless Chrome or
//! Chromium, driven over its DevTools socket. Nothing here says an address, a
//! link or a script's answer at a failure.
//!
//! Linux only: there the browser can be kept from handing a `rocketchat://`
//! link to an app of the desktop.

use std::cell::{Cell, RefCell};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustket_ffi::{BrowserCompletion, FfiError, LinkOutcome};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, WebSocket, client};

use crate::{App, Folder, Program, SIGNED_IN, WAIT, proxied, wait};

/// The programs themselves: a wrapper script needs a `PATH`.
const PROGRAMS: [&str; 4] = [
    "/opt/google/chrome/chrome",
    "/opt/chromium.org/chromium/chromium",
    "/usr/lib/chromium/chromium",
    "/usr/lib/chromium-browser/chromium-browser",
];

/// The browser's own start, on a machine that builds beside the test.
const START_WAIT: Duration = Duration::from_secs(120);

struct Chrome {
    child: Child,
    ws: RefCell<WebSocket<TcpStream>>,
    asked: Cell<u64>,
    /// The events that came so far.
    events: RefCell<Vec<Value>>,
    /// Goes last: the browser writes into it.
    _home: Folder,
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Chrome {
    /// `None` where none is installed.
    fn start() -> Option<Self> {
        let Some(program) = PROGRAMS.iter().find(|p| Path::new(p).exists()) else {
            eprintln!("skipped: no Chrome or Chromium is installed");
            return None;
        };
        let name = format!("rustket-mock-rc-chrome-{}", std::process::id());
        let home = Folder(std::env::temp_dir().join(name));
        let profile = home.0.join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        // No PATH, no display, no bus: it can start no program and reach no
        // app of the desktop.
        let child = Command::new(program)
            .env_clear()
            .env("HOME", &home.0)
            .env("TMPDIR", &home.0)
            .env("PATH", "/nonexistent")
            .env("XDG_DATA_DIRS", "/nonexistent")
            .env("XDG_CONFIG_DIRS", "/nonexistent")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-default-browser-check",
                "--no-proxy-server",
                "--disable-extensions",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-sync",
                "--window-size=390,844",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut chrome = Starting(Some(child));
        // Two lines: the port and the path of the socket.
        let file = profile.join("DevToolsActivePort");
        let deadline = Instant::now() + START_WAIT;
        let (port, path) = loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if let Some((port, path)) = text.trim_end().split_once('\n') {
                break (port.to_owned(), path.to_owned());
            }
            assert!(!chrome.ended(), "the browser ended at its start");
            assert!(Instant::now() < deadline, "the browser did not start");
            std::thread::sleep(Duration::from_millis(10));
        };
        let host = format!("127.0.0.1:{port}");
        let s = TcpStream::connect(&host).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let (ws, _) = client(format!("ws://{host}{path}"), s).unwrap();
        Some(Self {
            child: chrome.0.take().unwrap(),
            ws: RefCell::new(ws),
            asked: Cell::new(0),
            events: RefCell::default(),
            _home: home,
        })
    }

    fn ask(&self, session: Option<&str>, method: &str, params: &Value) -> Value {
        let id = self.asked.get() + 1;
        self.asked.set(id);
        let mut frame = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            frame["sessionId"] = json!(session);
        }
        let mut ws = self.ws.borrow_mut();
        ws.send(Message::text(frame.to_string())).unwrap();
        loop {
            let Ok(message) = ws.read() else {
                panic!("the browser did not answer {method}");
            };
            let mut answer: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            if answer["id"] == id {
                assert!(answer["error"].is_null(), "{method} failed");
                return answer["result"].take();
            }
            if answer["id"].is_null() {
                self.events.borrow_mut().push(answer);
            }
        }
    }

    /// Opens a page in a tab of its own: after a link to an app a tab takes no
    /// more taps.
    fn open(&self, address: &str) -> Tab<'_> {
        let blank = json!({"url": "about:blank"});
        let target = self.ask(None, "Target.createTarget", &blank)["targetId"].take();
        let attach = json!({"targetId": target, "flatten": true});
        let session = self.ask(None, "Target.attachToTarget", &attach);
        let session = session["sessionId"].as_str().unwrap().to_owned();
        let tab = Tab {
            chrome: self,
            target,
            session,
        };
        for domain in ["Page.enable", "Runtime.enable"] {
            tab.ask(domain, &json!({}));
        }
        tab.ask("Page.navigate", &json!({"url": address}));
        tab
    }

    /// How many tabs and pop-ups there are.
    fn pages(&self) -> usize {
        let targets = self.ask(None, "Target.getTargets", &json!({}));
        let targets = targets["targetInfos"].as_array().unwrap();
        targets.iter().filter(|t| t["type"] == "page").count()
    }
}

/// A browser that has not answered yet is killed as well.
struct Starting(Option<Child>);

impl Starting {
    fn ended(&mut self) -> bool {
        let child = self.0.as_mut().unwrap();
        child.try_wait().unwrap().is_some()
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Tab<'a> {
    chrome: &'a Chrome,
    target: Value,
    session: String,
}

impl Tab<'_> {
    fn ask(&self, method: &str, params: &Value) -> Value {
        self.chrome.ask(Some(&self.session), method, params)
    }

    /// The value of an expression; null while the page changes.
    fn eval(&self, expression: &str) -> Value {
        let params = json!({"expression": expression, "returnByValue": true});
        self.ask("Runtime.evaluate", &params)["result"]["value"].take()
    }

    fn events(&self, method: &str) -> Vec<Value> {
        // Brings in what has come meanwhile.
        self.eval("0");
        let all = self.chrome.events.borrow();
        let own = all
            .iter()
            .filter(|e| e["sessionId"] == self.session.as_str() && e["method"] == method);
        own.map(|e| e["params"].clone()).collect()
    }

    /// Waits until exactly these links are shown.
    fn wait_links(&self, texts: &[&str]) {
        const SHOWN: &str = "[...document.querySelectorAll('a')]\
            .filter((a) => a.offsetParent).map((a) => a.innerText)";
        wait("the links of a page", || self.eval(SHOWN) == json!(texts));
    }

    fn wait_welcome(&self) {
        const SHOWN: &str = "[...document.querySelectorAll('p')]\
            .filter((p) => p.offsetParent).map((p) => p.innerText)";
        wait("the page's welcome", || {
            self.eval(SHOWN) == json!(["Welcome"])
        });
        self.wait_links(&[]);
    }

    /// The page's address changed without a load.
    fn wait_home(&self) {
        const HOME: &str = "location.pathname + location.search === '/home'";
        wait("the address /home", || self.eval(HOME) == true);
    }

    fn stores(&self) -> bool {
        let stored = self.eval("localStorage.length");
        assert!(stored == 0 || stored == 2, "half a session is stored");
        stored == 2
    }

    /// Presses the middle of the link with this text.
    fn tap(&self, text: &str) {
        let find = format!(
            "(() => {{ const r = [...document.querySelectorAll('a')]\
             .find((a) => a.innerText === {}).getBoundingClientRect();\
             return [r.x + r.width / 2, r.y + r.height / 2]; }})()",
            json!(text)
        );
        let at = self.eval(&find);
        assert!(at[0].is_number(), "no such link: {text}");
        for kind in ["mousePressed", "mouseReleased"] {
            let press = json!({"type": kind, "x": at[0], "y": at[1], "button": "left",
                               "clickCount": 1});
            self.ask("Input.dispatchMouseEvent", &press);
        }
    }

    /// The links to the app that the page has opened so far.
    fn app_links(&self) -> Vec<String> {
        let asked = self.events("Page.frameRequestedNavigation");
        let urls = asked.iter().filter_map(|e| e["url"].as_str());
        urls.filter(|u| u.starts_with("rocketchat:"))
            .map(str::to_owned)
            .collect()
    }

    /// Waits for the one link to the app.
    fn link(&self) -> String {
        wait("a link to the app", || !self.app_links().is_empty());
        let mut links = self.app_links();
        assert!(links.len() == 1, "more than one link to the app");
        links.remove(0)
    }

    /// Every script of the page ran to its end.
    fn close(self) {
        let failed = self.events("Runtime.exceptionThrown").len();
        assert_eq!(failed, 0, "a script of the page failed");
        let target = json!({"targetId": self.target});
        self.chrome.ask(None, "Target.closeTarget", &target);
    }
}

const WEB_APP: [&str; 3] = [
    "Sign in",
    "Sign in with a pop-up",
    "Sign in at another address",
];

/// The web app of a server where nobody has signed in yet.
fn web_app(chrome: &Chrome, app: &App) {
    let open = || {
        let (address, completion) = app.begin(None).unwrap();
        assert_eq!(completion, BrowserCompletion::DeepLink);
        chrome.open(&address)
    };

    let tab = open();
    tab.wait_links(&WEB_APP);
    assert!(!tab.stores());
    tab.tap("Sign in at another address");
    assert_eq!(app.link(tab.link()), Ok(LinkOutcome::Ignored));
    tab.wait_home();
    assert!(!tab.stores());
    tab.close();

    let tab = open();
    tab.wait_links(&WEB_APP);
    tab.tap("Sign in");
    let first = tab.link();
    tab.wait_welcome();
    tab.wait_home();
    assert!(tab.stores());
    let question = app.question(Some(first.clone()));
    assert_eq!(app.confirm(&question, false), Err(FfiError::Cancelled));
    tab.close();

    // The stored session, without a tap.
    let tab = open();
    let again = tab.link();
    assert!(again == first, "not the stored session");
    tab.wait_welcome();
    tab.wait_home();
    let question = app.question(Some(again));
    assert_eq!(app.confirm(&question, true), SIGNED_IN);
    app.wait_online();
    tab.close();

    // The app's sign-out ended it.
    app.logout();
    let tab = open();
    tab.wait_links(&WEB_APP);
    assert!(!tab.stores());
    let before = chrome.pages();
    tab.tap("Sign in with a pop-up");
    let link = tab.link();
    tab.wait_home();
    assert!(!tab.stores());
    wait("the end of the pop-up", || chrome.pages() == before);
    let question = app.question(Some(link));
    assert_eq!(app.confirm(&question, true), SIGNED_IN);
    app.wait_online();
    tab.close();
    app.logout();
}

/// Goes through the page of a service up to its last page.
fn service<'a>(chrome: &'a Chrome, app: &App, name: &str, links: &[&str], tap: &str) -> Tab<'a> {
    let (address, _) = app.begin(Some(name)).unwrap();
    let tab = chrome.open(&address);
    tab.wait_links(links);
    tab.tap(tap);
    tab
}

#[test]
fn the_pages_work_in_a_real_browser() {
    if proxied() {
        return;
    }
    let Some(chrome) = Chrome::start() else {
        return;
    };
    let p = Program::start();

    let (_, url) = p.server("services");
    let app = App::new(&url);
    web_app(&chrome, &app);
    // The `302` ("Sign in by redirect") is tested with `Browser` only.
    let legacy = ["Sign in", "Sign in by redirect", "Refuse"];
    let tab = service(&chrome, &app, "keycloak", &legacy, "Refuse");
    let told = app.link(tab.link());
    assert!(matches!(told, Ok(LinkOutcome::AuthError { .. })));
    tab.close();
    let tab = service(&chrome, &app, "keycloak", &legacy, "Sign in");
    app.signs_in(Some(tab.link()));
    tab.close();
    app.logout();
    // The page of a CAS login tries to close itself; the poll signs in.
    let tab = service(&chrome, &app, "cas", &["Sign in"], "Sign in");
    app.wait_online();
    tab.close();
    app.logout();
    // The flagged SAML leaves a session that the web app hands over.
    let tab = service(&chrome, &app, "saml", &["Sign in"], "Sign in");
    tab.wait_welcome();
    tab.wait_home();
    assert!(tab.stores());
    assert!(tab.app_links().is_empty());
    tab.close();
    let (address, _) = app.begin(None).unwrap();
    let tab = chrome.open(&address);
    let question = app.question(Some(tab.link()));
    assert_eq!(app.confirm(&question, true), SIGNED_IN);
    app.wait_online();
    tab.close();

    let (_, url) = p.server("services-modern");
    let app = App::new(&url);
    web_app(&chrome, &app);
    for name in ["keycloak", "saml"] {
        let tab = service(&chrome, &app, name, &["Sign in"], "Sign in");
        let question = app.question(Some(tab.link()));
        if name == "saml" {
            tab.wait_home();
        }
        assert!(!tab.stores(), "{name}");
        assert_eq!(app.confirm(&question, true), SIGNED_IN);
        app.wait_online();
        tab.close();
        app.logout();
    }

    // The pop-up's page without an opener: its script fails, nothing opens.
    let tab = chrome.open(&format!("{url}/oauth/popup?loginClient=desktop"));
    wait("the pop-up's dead end", || {
        !tab.events("Runtime.exceptionThrown").is_empty()
    });
    assert!(tab.app_links().is_empty());
}
