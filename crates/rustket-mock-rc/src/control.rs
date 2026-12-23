//! The control server: a [`MockRc`] whose routes under `/__mock/` start the
//! other servers and act on them. Every answer is JSON, a refused call
//! `{"error": "…"}`.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::mock_rc::{MockRc, Reply, Request};
use crate::scenes;

/// The servers started so far; a server's id is its place, counted from 1.
type Servers = Arc<Mutex<Vec<MockRc>>>;

pub fn start() -> MockRc {
    let control = MockRc::start();
    // A probe of the control server finds no Rocket.Chat.
    control.route(
        "GET",
        "/api/info",
        Reply::raw(404, "text/plain", "Not Found"),
    );

    let servers = Servers::default();
    let all = servers.clone();
    control.route_fn("POST", "/__mock/start", move |r| {
        let scene = r.query_param("scene").unwrap_or_default();
        let Some(mock) = scenes::start(&scene) else {
            let names: Vec<_> = scenes::names().collect();
            let error = format!("unknown scene {scene:?}");
            return Reply::json(400, json!({"error": error, "scenes": names}));
        };
        let url = mock.url();
        let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(mock);
        Reply::json(200, json!({"id": all.len(), "url": url}))
    });

    on_server(&control, &servers, "GET", "requests", |mock, _| {
        let requests = mock.requests();
        let rows = requests
            .iter()
            .map(|r| json!({"method": r.method, "path": r.path, "query": r.query}));
        Ok(rows.collect())
    });
    on_server(&control, &servers, "GET", "sockets", |mock, _| {
        let spans = mock.ddp_spans();
        let live = spans.iter().filter(|(_, end)| end.is_none()).count();
        Ok(json!({"opened": spans.len(), "live": live}))
    });
    on_server(&control, &servers, "POST", "kill", |mock, _| {
        mock.kill();
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "refuse", |mock, r| {
        let on = match r.query_param("on").as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => return Err("on must be true or false"),
        };
        mock.refuse(on);
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "revoke", |mock, _| {
        mock.accept_token(false);
        Ok(json!({}))
    });
    control
}

/// Routes `/__mock/<name>?id=…` to `f` with the server of that id: 404 for an
/// id that names none, 400 for what `f` refuses.
fn on_server(
    control: &MockRc,
    servers: &Servers,
    method: &str,
    name: &str,
    f: impl Fn(&MockRc, &Request) -> Result<Value, &'static str> + Send + Sync + 'static,
) {
    let servers = servers.clone();
    control.route_fn(method, &format!("/__mock/{name}"), move |r| {
        let mock = r
            .query_param("id")
            .and_then(|id| id.parse::<usize>().ok()?.checked_sub(1))
            .and_then(|i| {
                let all = servers.lock().unwrap_or_else(PoisonError::into_inner);
                all.get(i).cloned()
            });
        let Some(mock) = mock else {
            return Reply::json(404, json!({"error": "no server has this id"}));
        };
        match f(&mock, r) {
            Ok(answer) => Reply::json(200, answer),
            Err(error) => Reply::json(400, json!({"error": error})),
        }
    });
}
