//! The web pages of the scenes with login services. A page works with its own
//! script alone and loads nothing. The hand-overs to the app are those of
//! Rocket.Chat 8.9.1's web client (`client/views/root`): the address is opened
//! by a script, then the page's own address changes without a load.

use serde_json::json;

use crate::mock_rc::Reply;

/// The address of "Sign in at another address": a server that nobody added,
/// on a port where nothing listens.
const ELSEWHERE: &str = "http://127.0.0.1:1";

const HEAD: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Rustket Demo</title>
<style>
:root { color-scheme: light dark; }
body { font: 18px/1.4 system-ui, -apple-system, sans-serif; max-width: 30rem; margin: 0 auto; padding: 24px 16px; }
h1 { font-size: 26px; }
a { display: block; box-sizing: border-box; min-height: 56px; margin: 16px 0; padding: 14px 16px; border: 2px solid; border-radius: 12px; text-align: center; }
</style>
</head>
<body>
<h1>Rustket Demo</h1>
"#;

/// The server's web app: signs in by a tap, or finds the session it stored.
const WEB_APP: &str = r##"<nav id="links" hidden>
<a href="#" id="sign-in">Sign in</a>
<a href="#" id="pop-up">Sign in with a pop-up</a>
<a href="#" id="elsewhere">Sign in at another address</a>
</nav>
<p id="welcome" hidden>Welcome</p>
<script>
{
  // A session of the server for this page, used by a tap.
  const fresh = FRESH;
  const client = new URLSearchParams(location.search).get("loginClient");
  const shares = client === "desktop" || client === "mobile";
  const show = (id) => { document.getElementById(id).hidden = false; };
  const onTap = (id, f) => {
    document.getElementById(id).addEventListener("click", (event) => {
      event.preventDefault();
      f();
    });
  };
  const openApp = (host, token, userId, delay) => {
    location.href = `rocketchat://auth?host=${host}&token=${token}&userId=${userId}`;
    setTimeout(() => history.replaceState(null, "", "/home"), delay);
  };
  const signedIn = (token, userId) => {
    document.getElementById("links").hidden = true;
    show("welcome");
    if (shares) openApp(location.origin, token, userId, 100);
  };

  onTap("sign-in", () => {
    localStorage.setItem("Meteor.loginToken", fresh.token);
    localStorage.setItem("Meteor.userId", fresh.userId);
    signedIn(fresh.token, fresh.userId);
  });
  onTap("elsewhere", () => openApp("ELSEWHERE", fresh.token, fresh.userId, 100));
  onTap("pop-up", () => window.open("/oauth/popup?loginClient=desktop", "", "width=600,height=800"));
  window.addEventListener("message", (event) => {
    if (event.origin !== location.origin || event.data?.oauthPopupCommand !== "redirect") return;
    const to = new URL(event.data.path, location.origin);
    history.pushState(null, "", to);
    openApp(location.origin, to.searchParams.get("resumeToken"), to.searchParams.get("userId"), 0);
  });

  const token = localStorage.getItem("Meteor.loginToken");
  const userId = localStorage.getItem("Meteor.userId");
  if (token && userId) {
    // One that was signed out meanwhile is forgotten.
    const headers = { "x-auth-token": token, "x-user-id": userId };
    fetch("SESSION", { headers }).then((answer) => {
      if (answer.ok) return signedIn(token, userId);
      localStorage.removeItem("Meteor.loginToken");
      localStorage.removeItem("Meteor.userId");
      show("links");
    }).catch(() => show("links"));
  } else {
    show("links");
  }
}
</script>
"##;

/// The web app signed in by the server: keeps the session, opens nothing.
const SIGNED_IN: &str = r#"<p>Welcome</p>
<script>
{
  const fresh = FRESH;
  localStorage.setItem("Meteor.loginToken", fresh.token);
  localStorage.setItem("Meteor.userId", fresh.userId);
  history.replaceState(null, "", "/home");
}
</script>
"#;

pub struct Session {
    pub user_id: String,
    pub token: String,
}

impl Session {
    fn script(&self) -> String {
        json!({"token": self.token, "userId": self.user_id}).to_string()
    }
}

/// `/home`; `session_path` answers whether a stored session is still good.
pub fn web_app(fresh: &Session, session_path: &str) -> Reply {
    let body = WEB_APP
        .replace("FRESH", &fresh.script())
        .replace("ELSEWHERE", ELSEWHERE)
        .replace("SESSION", session_path);
    page(&body)
}

pub fn signed_in(session: &Session) -> Reply {
    page(&SIGNED_IN.replace("FRESH", &session.script()))
}

/// A login page of links: their text and address.
pub fn links(links: &[(&str, &str)]) -> Reply {
    let rows = links.iter();
    let rows = rows.map(|(text, to)| format!("<a href=\"{}\">{text}</a>\n", escape(to)));
    page(&rows.collect::<String>())
}

/// Opens `link` when it loads, and with `home` becomes `/home` at once.
pub fn open_app(link: &str, home: bool) -> Reply {
    let link = json!(link);
    let then = if home {
        "\nsetTimeout(() => history.replaceState(null, \"\", \"/home\"), 0);"
    } else {
        ""
    };
    page(&format!(
        "<script>\nlocation.href = {link};{then}\n</script>\n"
    ))
}

/// The end of a login in a pop-up. Opened by itself it is a dead end: it has
/// no `opener`, its script fails and nothing goes on.
pub fn post_to_opener(session: &Session) -> Reply {
    let Session { user_id, token } = session;
    let path = format!("home?resumeToken={token}&userId={user_id}&loginClient=desktop");
    let command = json!({"oauthPopupCommand": "redirect", "path": path});
    page(&format!(
        "<script>\nwindow.opener.postMessage({command}, window.location.origin);\nwindow.close();\n</script>\n"
    ))
}

/// The end of a CAS login, as the server sends it.
pub fn close() -> Reply {
    html("<html><head><script>window.close()</script></head></html>".to_owned())
}

pub fn redirect(to: &str) -> Reply {
    Reply::raw(302, "text/plain", "").header("location", to)
}

fn page(body: &str) -> Reply {
    html(format!("{HEAD}{body}</body>\n</html>\n"))
}

/// Not kept by the browser: a page holds a session or a link of its own.
fn html(body: String) -> Reply {
    Reply::raw(200, "text/html; charset=utf-8", body).header("cache-control", "no-store")
}

fn escape(attribute: &str) -> String {
    attribute
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}
