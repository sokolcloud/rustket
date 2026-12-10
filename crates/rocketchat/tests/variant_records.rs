//! The display variants through the record transport (commit 6b), and the
//! probes P1 and P2 of its plan and P2 and P3 of commit 6d's (ignored; run
//! one at a time, under a memory cap, with `--ignored --exact --nocapture`).
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Instant;

use common::{Chunks, serve_stream};
use rocketchat::models::{UserSummary, VideoConfUser, VideoConference};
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

fn call_member(i: usize) -> String {
    format!(
        r#"{{"_id":"m{i:08}","username":"user{i:08}","name":"{}","ts":"2026-11-08T00:00:00.000Z","joined":true}}"#,
        "n".repeat(600)
    )
}

const P2_6D_MEMBERS: usize = 90_000;

/// P2 of commit 6d: `video-conference.info` of a call of 90,000 members
/// with 600-byte names (a body just under the 64 MiB body cap), read as a
/// whole body. `P2_6D_MODE`: `derived` reads it as before commit 6d (the
/// body's `Value`, then the derived code: every member through its own
/// gate), `gated` through `videoconf_info` (the call's gate).
#[tokio::test]
#[ignore = "probe P2 of 6d: run alone, under a memory cap"]
async fn probe_p2_6d_videoconf_info() {
    let mode = std::env::var("P2_6D_MODE").unwrap_or_else(|_| "gated".into());
    let head = r#"{"_id":"c1","type":"videoconference","rid":"R","status":1,"providerName":"jitsi","users":["#.to_owned();
    let tail = r#"],"success":true}"#.to_owned();
    let (port, stats) = serve_stream(move |_| {
        ok(generated(
            head.clone(),
            P2_6D_MEMBERS,
            call_member,
            tail.clone(),
        ))
    })
    .await;
    let c = client(port);
    let before = peak_kib();
    let t = Instant::now();
    let call: VideoConference = if mode == "derived" {
        let v: Value = c
            .get(
                "video-conference.info",
                &rocketchat::rest::Query::new().push("callId", "c1"),
            )
            .await
            .unwrap();
        VideoConference::deserialize(v).unwrap()
    } else {
        c.videoconf_info("c1").await.unwrap()
    };
    let secs = t.elapsed().as_secs_f64();
    let strings = |u: &VideoConfUser| {
        u.id.len()
            + u.username.as_ref().map_or(0, String::len)
            + u.name.as_ref().map_or(0, String::len)
            + u.avatar_etag.as_ref().map_or(0, String::len)
    };
    let kept = std::mem::size_of::<VideoConference>()
        + call
            .users
            .iter()
            .map(|u| std::mem::size_of::<VideoConfUser>() + strings(u))
            .sum::<usize>();
    println!(
        "P2-6d mode={mode} members={} last={} body_bytes={} secs={secs:.3} kept_bytes={kept} \
         peak_kib_before={before} peak_kib={}",
        call.users.len(),
        call.users.last().map_or("", |u| u.id.as_str()),
        stats.sent(),
        peak_kib()
    );
}

/// A member of `e2e.getUsersOfRoomWithoutKey` with a 1 MiB public key.
fn key_member(i: usize) -> String {
    format!(
        r#"{{"_id":"u{i:04}","e2e":{{"public_key":"{}"}}}}"#,
        "k".repeat(1 << 20)
    )
}

/// The entry as it was read before commit 6d (`rest/e2e.rs`).
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OldRaw {
    #[serde(rename = "_id")]
    id: String,
    e2e: Option<OldE2e>,
    public_key: Option<String>,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OldE2e {
    public_key: Option<String>,
}

/// P3 of commit 6d: `e2e.getUsersOfRoomWithoutKey` with 60 members whose
/// public keys are 1 MiB each. `P3_6D_MODE`: `before` reads it as before
/// commit 6d (the body's `Value`, then the derived entries; the 60 MiB of
/// keys reach the key parser of the core), `gated` through
/// `e2e_users_of_room_without_key` (streamed, each key dropped at the gate).
#[tokio::test]
#[ignore = "probe P3 of 6d: run alone, under a memory cap"]
async fn probe_p3_6d_users_without_key() {
    let mode = std::env::var("P3_6D_MODE").unwrap_or_else(|_| "gated".into());
    let (port, stats) = serve_stream(move |_| {
        ok(generated(
            r#"{"users":["#.to_owned(),
            60,
            key_member,
            r#"],"success":true}"#.to_owned(),
        ))
    })
    .await;
    let c = client(port);
    let before = peak_kib();
    let t = Instant::now();
    let (entries, key_bytes) = if mode == "before" {
        let v: Value = c
            .get(
                "e2e.getUsersOfRoomWithoutKey",
                &rocketchat::rest::Query::new().push("rid", "R"),
            )
            .await
            .unwrap();
        let users: Vec<OldRaw> = rocketchat::models::lenient::vec_from_value(
            v.get("users").cloned().unwrap_or_default(),
        );
        let keys: Vec<(String, String)> = users
            .into_iter()
            .filter_map(|u| {
                let key = u
                    .public_key
                    .or_else(|| u.e2e.and_then(|e| e.public_key))
                    .filter(|k| !k.is_empty())?;
                (!u.id.is_empty()).then_some((u.id, key))
            })
            .collect();
        let bytes = keys.iter().map(|(_, k)| k.len()).sum::<usize>();
        (keys.len(), bytes)
    } else {
        let got = c.e2e_users_of_room_without_key("R").await.unwrap();
        let bytes = got.iter().map(|u| u.public_key.len()).sum::<usize>();
        (got.len(), bytes)
    };
    let secs = t.elapsed().as_secs_f64();
    println!(
        "P3-6d mode={mode} entries={entries} key_bytes={key_bytes} body_bytes={} secs={secs:.3} \
         peak_kib_before={before} peak_kib={}",
        stats.sent(),
        peak_kib()
    );
}
