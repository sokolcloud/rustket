//! `Room.run_command`: a slash command the user typed runs on the server, as
//! the desktop's composer runs it (`crates/rustket/src/room/composer/send.rs`
//! `dispatch_text`, `crates/rustket/src/uikit/commands.rs`): `commands.run`
//! with the command, its parameters, the room, the thread and a fresh
//! trigger id.
//!
//! A write: an actor command whose request runs to its end in a task of its
//! own, also when the caller stops waiting (a command half-run is worse than
//! one run unseen), and whose call answers after the server's answer. What
//! the command did comes as the session's stream brings it (a message, a
//! room's change); nothing is added here.
//!
//! The text's checks come first, when the call arrives; the room's checks
//! and the command's (in the server's list `suggest` keeps, which this waits
//! for when it is not there) at the call's turn: one command of a room at a
//! time, the others wait behind it in their order. A sign-out answers every
//! call `NotSignedIn` (a request already sent may still run on the server),
//! a suspension the calls not yet sent `NotConnected`, the account's end
//! `AccountStopped`.
//!
//! For a host that keeps drafts (`Rustket.set_keep_unsent`) the text
//! of a call that ends in an error is the room's or thread's draft again
//! ([`give_back`]), whoever still waits for the answer.
//!
//! The text, the parameters and the server's answer reach no log line, no
//! error text and no `Debug` output: nothing here derives `Debug`, a failure
//! is logged by its kind and mapped by its code.

use std::collections::{HashMap, VecDeque};

use rocketchat::RestClient;
use rocketchat::models::SlashCommand;
use rustket_core::compose::suggest::may_run;

use super::*;
use crate::account::{lifecycle, view};

/// The server's answer to a command it does not have (`commands.run`:
/// `API.v1.failure(...)`, the text as its code).
const UNKNOWN: &str = "The command provided does not exist (or is disabled).";

/// The server's answer to a thread that is not one of the room's.
const INVALID_THREAD: &str = "Invalid thread.";

/// The ends of this area's requests.
pub(crate) struct CommandDone {
    epoch: u64,
    seq: u64,
    rid: String,
    result: rocketchat::Result<()>,
}

/// The commands of each room: the one running and the ones waiting.
#[derive(Default)]
pub(in crate::account) struct Commands {
    rooms: HashMap<String, Line>,
    /// Numbers the requests.
    next: u64,
}

#[derive(Default)]
struct Line {
    /// The request running, its caller and what was typed.
    running: Option<(u64, Reply<()>, Typed)>,
    /// The calls waiting, first the one at its turn (which may wait for the
    /// server's list of commands).
    queue: VecDeque<Call>,
}

/// What a call was asked to run, and the draft it becomes when it fails.
struct Typed {
    text: String,
    tmid: Option<String>,
}

/// A call whose text passed its checks.
struct Call {
    /// The handle it was made on: checked again at its turn.
    handle: u64,
    /// The command's name as typed, without the slash.
    name: String,
    params: String,
    typed: Typed,
    reply: Reply<()>,
}

/// What a call's turn comes to.
enum Step {
    /// The server's list of commands is not there: wait for its load.
    Wait,
    /// Run `command` (the list's name) with this client.
    Run {
        rest: RestClient,
        command: String,
        tmid: Option<String>,
    },
}

/// `RoomCmd::RunCommand`: checks `raw`, then queues the call behind the
/// room's command running, if any.
pub(super) fn start(actor: &mut Actor, handle: u64, raw: String, reply: Reply<()>) {
    let (rid, tmid) = match handle_of(actor, handle) {
        Ok((rid, kind)) => (rid, kind.tmid().map(str::to_owned)),
        Err(e) => return answer(actor, reply, Err(e)),
    };
    if !actor.is_signed_in() {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    let (name, params) = match parse(actor, &raw) {
        Ok(v) => v,
        Err(e) => {
            give_back(actor, &rid, &Typed { text: raw, tmid });
            return answer(actor, reply, Err(e));
        }
    };
    let line = actor.rooms.commands.rooms.entry(rid.clone()).or_default();
    line.queue.push_back(Call {
        handle,
        name,
        params,
        typed: Typed { text: raw, tmid },
        reply,
    });
    advance(actor, &rid);
}

/// A call failed: its text is a draft again, in front of one typed since (the
/// rule by which a host's field takes a refused text back). Nothing for a
/// host that keeps no drafts, an account without a user or a room that is gone.
/// Whether the draft may stand on the disk is asked where drafts are written
/// (`cache::drafts`).
fn give_back(actor: &mut Actor, rid: &str, typed: &Typed) {
    if !unsent::wanted(actor).drafts || !actor.is_signed_in() || actor.ws.room(rid).is_none() {
        return;
    }
    let tmid = typed.tmid.as_deref();
    let text = match actor.ws.draft(rid, tmid) {
        // The host left it there.
        Some(d) if d.trim() == typed.text.trim() => return,
        Some(d) => format!("{}\n{d}", typed.text),
        None => typed.text.clone(),
    };
    actor.ws.set_draft(rid, tmid, &text);
}

/// The text's checks: within the facade's bound for a text (1 MiB of
/// UTF-8) and the server's limit, a command (`/name …`, as the composer
/// takes the text from its field).
fn parse(actor: &Actor, raw: &str) -> Result<(String, String), FfiError> {
    if compose::too_many_bytes(raw) {
        return Err(FfiError::invalid_argument("the text is over 1 MiB"));
    }
    let typed = compose::typed(raw);
    let Some((name, params)) = compose::parse_slash(&typed) else {
        return Err(FfiError::invalid_argument(
            "the text is not a slash command",
        ));
    };
    let max = actor.ws.settings().max_message_size();
    if compose::too_long(&typed, max) {
        return Err(FfiError::MessageTooLong {
            max: u32::try_from(max).unwrap_or(u32::MAX),
        });
    }
    Ok((name, params))
}

/// Runs the calls of `rid`'s line in turn, each unless its checks answer
/// it, until one runs or waits for the list of commands.
fn advance(actor: &mut Actor, rid: &str) {
    loop {
        let Some(line) = actor.rooms.commands.rooms.get_mut(rid) else {
            return;
        };
        if line.running.is_some() {
            return;
        }
        let Some(call) = line.queue.pop_front() else {
            actor.rooms.commands.rooms.remove(rid);
            return;
        };
        match step(actor, rid, &call) {
            Ok(Step::Run {
                rest,
                command,
                tmid,
            }) => return run(actor, rid, rest, command, tmid, call),
            Ok(Step::Wait) => {
                let line = actor
                    .rooms
                    .commands
                    .rooms
                    .entry(rid.to_owned())
                    .or_default();
                line.queue.push_front(call);
                return;
            }
            Err(e) => {
                give_back(actor, rid, &call.typed);
                answer(actor, call.reply, Err(e));
            }
        }
    }
}

/// The checks of `call` at its turn: the handle, the room, the client, the
/// command.
fn step(actor: &mut Actor, rid: &str, call: &Call) -> Result<Step, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    // A room that left the workspace has no handle once its batch ends
    // (`after_changes`): this answers `UnknownRoom`. Within that batch (a
    // `CommandDone` or a call handled after the stream's removal),
    // `room_accepts` answers `Refused { RoomNotWritable }`, as for `send`.
    let (_, kind) = handle_of(actor, call.handle)?;
    let tmid = kind.tmid().map(str::to_owned);
    if let Some(tmid) = &tmid {
        threads::accepts_reply(actor, rid, tmid)?;
    }
    // What `send` asks: a command's parameters may be posted as a message
    // (`/shrug x`, `/me x`), and the facade sends no plain text into an
    // end-to-end encrypted room, also where the server allows it.
    room_accepts(actor, rid)?;
    // Saved rooms do not say whether the room was encrypted since.
    if lifecycle::is_suspended(actor) || !view::is_loaded(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    let Some(list) = suggest::kept_commands(actor) else {
        suggest::load_commands(actor, &rest);
        return Ok(Step::Wait);
    };
    let command = known(&list, &call.name)?;
    if !may_run(&actor.ws, rid, command) {
        return Err(FfiError::Refused {
            refusal: Refusal::NotAllowed,
        });
    }
    Ok(Step::Run {
        rest,
        command: command.command.clone(),
        tmid,
    })
}

/// The command of the server's list named `name` (the server compares in
/// lower case), when the facade runs it: not an app's. One the list marks
/// `clientOnly` runs too, as on the desktop: Rocket.Chat 8.9.1's are
/// `/shrug`, `/gimme`, `/lennyface`, `/tableflip` and `/unflip`, whose
/// server side does what the web client does itself.
fn known<'a>(list: &'a [SlashCommand], name: &str) -> Result<&'a SlashCommand, FfiError> {
    let refused = |refusal| FfiError::Refused { refusal };
    // The kept names are at most `MAX_ID_LEN` bytes.
    if name.len() > MAX_ID_LEN {
        return Err(refused(Refusal::UnknownCommand));
    }
    let name = name.to_lowercase();
    let Some(c) = list.iter().find(|c| c.command.to_lowercase() == name) else {
        return Err(refused(Refusal::UnknownCommand));
    };
    if c.app_id.is_some() {
        return Err(refused(Refusal::AppCommand));
    }
    Ok(c)
}

/// Sends `commands.run` for `call` in a task of its own, which nothing
/// stops: its end comes back as [`CommandDone`].
fn run(
    actor: &mut Actor,
    rid: &str,
    rest: RestClient,
    command: String,
    tmid: Option<String>,
    call: Call,
) {
    let c = &mut actor.rooms.commands;
    c.next += 1;
    let seq = c.next;
    let line = c.rooms.entry(rid.to_owned()).or_default();
    line.running = Some((seq, call.reply, call.typed));
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, params) = (rid.to_owned(), call.params);
    // As the desktop makes it (`UiKitStore::slash_command_trigger`).
    let trigger = rocketchat::ids::random_id();
    tokio::spawn(async move {
        let result = rest
            .commands_run(&command, &params, &rid, tmid.as_deref(), Some(&trigger))
            .await;
        let _ = tx.send(Done::Room(RoomDone::Command(CommandDone {
            epoch,
            seq,
            rid,
            result,
        })));
    });
}

/// A request ended: its caller gets the server's answer, the next call of
/// the room takes its turn.
pub(super) fn done(actor: &mut Actor, done: CommandDone) {
    let CommandDone {
        epoch,
        seq,
        rid,
        result,
    } = done;
    if epoch != actor.epoch {
        return;
    }
    let Some(line) = actor.rooms.commands.rooms.get_mut(&rid) else {
        return;
    };
    if line.running.as_ref().is_none_or(|(s, ..)| *s != seq) {
        return;
    }
    let Some((_, reply, typed)) = line.running.take() else {
        return;
    };
    let result = result.map_err(|e| {
        let error = failure(&e);
        let kind = ErrorInfo::from(&error).kind;
        tracing::debug!(server = %actor.sid, kind = ?kind, "a slash command failed");
        error
    });
    if result.is_err() {
        give_back(actor, &rid, &typed);
    }
    answer(actor, reply, result);
    advance(actor, &rid);
}

/// The error of a failed `commands.run`, by the server's code (never its
/// text, which may repeat the parameters). A connection that could not be
/// made sent nothing: `NotConnected`, the command did not run. Any other
/// transport failure (a timeout, also one while connecting, or a failure
/// after the request was written) leaves the outcome unknown: `Network` or
/// `Timeout`, as before.
fn failure(e: &rocketchat::Error) -> FfiError {
    let refused = |refusal| FfiError::Refused { refusal };
    match e {
        e if crate::error::never_sent(e) => FfiError::NotConnected,
        rocketchat::Error::Api { status, .. } if *status < 500 => {
            match e.api_error_code().map(str::trim) {
                Some(UNKNOWN) => refused(Refusal::UnknownCommand),
                Some(INVALID_THREAD) => refused(Refusal::MessageGone),
                Some("invalid-params" | "invalid-command-usage") => {
                    FfiError::invalid_argument("the server refused the command's parameters")
                }
                Some("error-room-not-found" | "error-invalid-room") => FfiError::UnknownRoom,
                _ => FfiError::of_action(e),
            }
        }
        _ => FfiError::of_action(e),
    }
}

/// What a waiting command is told when the list could not be loaded.
/// Nothing of the command was sent, so a transport failure of that load is
/// `NotConnected`, never the unknown outcome (`Network`, `Timeout`) of a
/// failed `commands.run`.
fn not_sent(e: &FfiError) -> FfiError {
    match e {
        FfiError::Network { .. } | FfiError::Timeout => FfiError::NotConnected,
        other => other.clone(),
    }
}

/// The load of the server's commands ended (`suggest`): the calls waiting
/// for it take their turn, or (it failed) the first of each room gets its
/// error ([`not_sent`]).
pub(super) fn list_loaded(actor: &mut Actor, outcome: Result<(), FfiError>) {
    let waiting: Vec<String> = actor
        .rooms
        .commands
        .rooms
        .iter()
        .filter(|(_, l)| l.running.is_none() && !l.queue.is_empty())
        .map(|(rid, _)| rid.clone())
        .collect();
    for rid in waiting {
        if let Err(e) = &outcome
            && let Some(call) = actor
                .rooms
                .commands
                .rooms
                .get_mut(&rid)
                .and_then(|l| l.queue.pop_front())
        {
            give_back(actor, &rid, &call.typed);
            answer(actor, call.reply, Err(not_sent(e)));
        }
        advance(actor, &rid);
    }
}

/// The app is suspended: the calls not sent yet answer `NotConnected`; a
/// request running answers as usual.
pub(super) fn suspended(actor: &mut Actor) {
    let mut waiting = Vec::new();
    for (rid, line) in &mut actor.rooms.commands.rooms {
        // Each goes in front of the draft: the last first.
        waiting.extend(line.queue.drain(..).rev().map(|c| (rid.clone(), c)));
    }
    actor
        .rooms
        .commands
        .rooms
        .retain(|_, l| l.running.is_some());
    for (rid, call) in waiting {
        give_back(actor, &rid, &call.typed);
        answer(actor, call.reply, Err(FfiError::NotConnected));
    }
}

/// The workspace is about to be replaced: every caller answers
/// `NotSignedIn` now, its text no draft of the next one; the ends of the old
/// workspace's requests are dropped.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let lines = std::mem::take(&mut actor.rooms.commands.rooms);
    for (_, line) in lines {
        let all = line
            .running
            .map(|(_, r, _)| r)
            .into_iter()
            .chain(line.queue.into_iter().map(|c| c.reply));
        for reply in all.collect::<Vec<_>>() {
            answer(actor, reply, Err(FfiError::NotSignedIn));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn api(status: u16, error: Option<&str>, error_type: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: error.map(str::to_owned),
            error_type: error_type.map(str::to_owned),
            message: Some("secret params".into()),
            details: None,
        }
    }

    fn refused(refusal: Refusal) -> FfiError {
        FfiError::Refused { refusal }
    }

    /// The server's refusals by their code; the server's text never in the
    /// error.
    #[test]
    fn failures_by_code() {
        for (e, want) in [
            (
                api(400, Some(UNKNOWN), None),
                refused(Refusal::UnknownCommand),
            ),
            (
                api(400, Some(INVALID_THREAD), None),
                refused(Refusal::MessageGone),
            ),
            (
                api(400, Some("secret"), Some("invalid-params")),
                FfiError::invalid_argument("the server refused the command's parameters"),
            ),
            (
                api(400, Some("Not authorized"), Some("error-not-authorized")),
                refused(Refusal::NotAllowed),
            ),
            (api(403, None, None), refused(Refusal::NotAllowed)),
            (
                api(400, Some("x"), Some("error-you-are-last-owner")),
                refused(Refusal::LastOwner),
            ),
            (
                api(400, Some(&format!(" {UNKNOWN} ")), None),
                refused(Refusal::UnknownCommand),
            ),
            (
                api(400, Some("secret"), Some("invalid-command-usage")),
                FfiError::invalid_argument("the server refused the command's parameters"),
            ),
            (
                api(400, Some("x"), Some("error-room-not-found")),
                FfiError::UnknownRoom,
            ),
            (
                api(400, Some("x"), Some("error-invalid-room")),
                FfiError::UnknownRoom,
            ),
            (
                api(400, Some("secret text"), Some("error-user-limit-exceeded")),
                refused(Refusal::Other),
            ),
            (
                api(500, Some(UNKNOWN), None),
                FfiError::Server {
                    reason: "the server failed (HTTP 500)".into(),
                },
            ),
        ] {
            let got = failure(&e);
            assert_eq!(got, want);
            assert!(!format!("{got} {got:?}").contains("secret"));
        }
    }

    /// A connection that could not be made (a closed port) sent nothing:
    /// `NotConnected` (an answer cut after the request was read is in
    /// `tests/commands.rs`).
    #[test]
    fn a_connection_never_made_is_not_connected() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt
            .block_on(
                reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap()
                    .post(format!("http://127.0.0.1:{port}/api/v1/commands.run"))
                    .send(),
            )
            .unwrap_err();
        assert!(e.is_connect() && !e.is_timeout());
        assert_eq!(failure(&rocketchat::Error::from(e)), FfiError::NotConnected);
    }

    fn cmd(name: &str, client_only: bool, app: bool) -> SlashCommand {
        SlashCommand {
            command: name.into(),
            client_only,
            app_id: app.then(String::new),
            ..SlashCommand::default()
        }
    }

    /// The command by its name in lower case, also one the list marks
    /// `clientOnly`; an app's is refused as such.
    #[test]
    fn known_commands() {
        let list = [
            cmd("topic", false, false),
            cmd("shrug", true, false),
            cmd("poll", false, true),
        ];
        assert_eq!(known(&list, "Topic").unwrap().command, "topic");
        assert_eq!(known(&list, "shrug").unwrap().command, "shrug");
        assert_eq!(
            known(&list, "poll").unwrap_err(),
            refused(Refusal::AppCommand)
        );
        assert_eq!(
            known(&list, "nope").unwrap_err(),
            refused(Refusal::UnknownCommand)
        );
        let long = "t".repeat(MAX_ID_LEN + 1);
        assert_eq!(
            known(&list, &long).unwrap_err(),
            refused(Refusal::UnknownCommand)
        );
    }
}
