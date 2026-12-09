//! The display variants through the record transport (commit 6b), and the
//! probes P1 and P2 of its plan (ignored; run one at a time, under a
//! memory cap, with `--ignored --exact --nocapture`).
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Instant;

use common::{Chunks, serve_stream};
use rocketchat::models::UserSummary;
use rocketchat::rest::{MemberFilter, Page, TeamRef, UserLookup};
use rocketchat::{Credentials, RestClient, ServerUrl, TlsConfig};
use serde_json::Value;

fn client(port: u16) -> RestClient {
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let c = RestClient::new(url, &tls).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    c
}

fn ok(chunks: Chunks) -> (String, Vec<(String, String)>, Chunks) {
    ("200 OK".into(), Vec::new(), chunks)
}

/// A body made of `head`, `n` generated elements joined by commas, `tail`;
/// generated while it is sent, in pieces of about 64 KiB.
fn generated(
    head: String,
    n: usize,
    elem: impl Fn(usize) -> String + Send + 'static,
    tail: String,
) -> Chunks {
    let mut i = 0;
    let mut head = Some(head);
    let mut tail = Some(tail);
    Box::new(std::iter::from_fn(move || {
        if let Some(h) = head.take() {
            return Some(h.into_bytes());
        }
        if i < n {
            let mut buf = String::new();
            while i < n && buf.len() < 64 << 10 {
                if i > 0 {
                    buf.push(',');
                }
                buf.push_str(&elem(i));
                i += 1;
            }
            return Some(buf.into_bytes());
        }
        tail.take().map(String::into_bytes)
    }))
}

/// `teams.members`: a member without `user._id` is refused, the others kept.
#[tokio::test]
async fn team_members_page_refuses_a_member_without_id() {
    let body = r#"{"members":[
        {"user":{"_id":"a","username":"a"},"roles":["owner"]},
        {"user":{"username":"ghost"},"roles":[]},
        {"user":{"_id":"b","username":"b","name":"B"}}
    ],"total":3,"count":3,"offset":0,"success":true}"#;
    let (port, _) = serve_stream(move |_| ok(common::chunk(body))).await;
    let page = client(port)
        .teams_members(TeamRef::Id("t"), &MemberFilter::default(), Page::new(0, 3))
        .await
        .unwrap();
    let ids: Vec<&str> = page.items.iter().map(|m| m.user.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
}

/// `users.info` with the user's rooms: a long name cut, the rooms counted.
#[tokio::test]
async fn admin_user_info_bounds_its_record() {
    let name = "n".repeat(1 << 20);
    let body = format!(
        r#"{{"user":{{"_id":"u1","username":"bob","name":"{name}","rooms":[{{"_id":"s","rid":"r","t":"c"}}]}},"success":true}}"#
    );
    let (port, _) = serve_stream(move |_| ok(common::chunk(body.clone()))).await;
    let u = client(port)
        .admin_user_info(UserLookup::Username("bob"))
        .await
        .unwrap();
    assert_eq!(u.name.as_deref().map(|n| n.chars().count()), Some(300));
    assert!(u.bounded.user.name_cut);
    assert_eq!(u.rooms.len(), 1);
}

/// Peak resident memory of this process (`VmHWM`), in KiB.
fn peak_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

fn presence_user(i: usize) -> String {
    format!(
        r#"{{"_id":"u{i:016}","username":"user{i:016}","name":"{}","status":"online","statusText":"{}","utcOffset":3,"avatarETag":"e{i}","roles":["user","bot"],"_updatedAt":"2026-01-01T00:00:00.000Z"}}"#,
        "n".repeat(1024),
        "s".repeat(1900),
    )
}

const P1_USERS: usize = 20_000;

/// P1: `users.presence` of 20,000 users of 1 KiB names (a body of about
/// 62 MB). `P1_MODE`: `transport` reads it through `users_presence`;
/// `derived` and `gated` parse the same elements from one `Value` with the
/// derived code (the read before commit 6b) or the gate.
#[tokio::test]
#[ignore = "probe P1: run alone, under a memory cap"]
async fn probe_p1_presence() {
    let mode = std::env::var("P1_MODE").unwrap_or_else(|_| "transport".into());
    let head = r#"{"full":false,"users":["#.to_owned();
    let tail = r#"],"success":true}"#.to_owned();
    let before = peak_kib();
    let (n, secs, body) = if mode == "transport" {
        let (port, stats) = serve_stream(move |_| {
            ok(generated(
                head.clone(),
                P1_USERS,
                presence_user,
                tail.clone(),
            ))
        })
        .await;
        let t = Instant::now();
        let p = client(port).users_presence(None, &[]).await.unwrap();
        (p.users.len(), t.elapsed().as_secs_f64(), stats.sent())
    } else {
        let body: Vec<u8> = generated(head, P1_USERS, presence_user, tail)
            .flatten()
            .collect();
        let len = body.len();
        let mut v: Value = serde_json::from_slice(&body).unwrap();
        drop(body);
        let users = match v.get_mut("users").map(Value::take) {
            Some(Value::Array(a)) => a,
            _ => panic!("no users"),
        };
        let t = Instant::now();
        let kept: Vec<UserSummary> = if mode == "derived" {
            users
                .into_iter()
                .filter_map(|u| UserSummary::deserialize(u).ok())
                .collect()
        } else {
            users
                .into_iter()
                .filter_map(|u| serde_json::from_value(u).ok())
                .collect()
        };
        (kept.len(), t.elapsed().as_secs_f64(), len)
    };
    assert_eq!(n, P1_USERS);
    println!(
        "P1 mode={mode} users={n} body_bytes={body} secs={secs:.3} peak_kib_before={before} peak_kib={}",
        peak_kib()
    );
}

fn admin_room(i: usize) -> String {
    format!(
        r#"{{"_id":"s{i:016}","rid":"r{i:016}","name":"{}","t":"c","unread":0,"roles":["owner"]}}"#,
        "n".repeat(1000)
    )
}

const P2_ROOMS: usize = 60_000;

/// P2: `users.info` of a user in 60,000 rooms (a body of about 66 MB):
/// 1,000 kept (`MAX_ADMIN_USER_ROOMS`), the total counted.
#[tokio::test]
#[ignore = "probe P2: run alone, under a memory cap"]
async fn probe_p2_admin_user_rooms() {
    let head =
        r#"{"success":true,"user":{"_id":"u1","username":"bob","name":"Bob","rooms":["#.to_owned();
    let tail = "]}}".to_owned();
    let (port, stats) =
        serve_stream(move |_| ok(generated(head.clone(), P2_ROOMS, admin_room, tail.clone())))
            .await;
    let before = peak_kib();
    let t = Instant::now();
    let u = client(port)
        .admin_user_info(UserLookup::Id("u1"))
        .await
        .unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(u.rooms.len(), 1_000);
    assert_eq!(u.bounded.rooms_total, Some(P2_ROOMS as u32));
    println!(
        "P2 rooms={} total={:?} body_bytes={} secs={secs:.3} peak_kib_before={before} peak_kib={}",
        u.rooms.len(),
        u.bounded.rooms_total,
        stats.sent(),
        peak_kib()
    );
}
