//! A proxy with what is known about its sign-in.
//!
//! Behind a proxy's sign-in is often the company's directory, which locks an account after a few
//! wrong tries. So a sign-in is tried by one connection before the others use it, and one that was
//! refused goes out again only after growing pauses. A right one is not kept from a server for the
//! sake of another server, a picture or a silence.
//!
//! The sign-in is
//! - *new*: never accepted, or refused by two servers since it was last accepted;
//! - *fresh*: accepted less than 5 minutes ago, and nothing refused or closed since;
//! - *old*: accepted before, and neither of these;
//! - *held* back until a time.
//!
//! Beside that a server has a mark ([`Is`]) for a time, or none. An address is *foreign* when it
//! comes from elsewhere, as that of a picture in a message, else *own*. What a request gets
//! ([`Gate::way`]):
//!
//! | mark                        | new                       | fresh  | old  | held |
//! |-----------------------------|---------------------------|--------|------|------|
//! | `Free`                      | without                   | without | without | without |
//! | `Failed`, `Refused`         | that failure              | the same | the same | the same |
//! | `Asks`                      | own: ask; foreign: refused | signed | ask  | refused |
//! | `Failed`, `Refused`, ended  | own: ask; foreign: bare   | ask    | ask  | own: ask, SOCKS5: refused; foreign: bare |
//! | none, or another that ended | own: ask; foreign: bare   | signed | ask  | the same |
//!
//! - *signed* is with the sign-in, *without* is without it.
//! - *bare* is without it too, and what the proxy says to that is of this request alone.
//! - *ask* asks the proxy first, without the sign-in and after a 407 with it; SOCKS5 only with it.
//!   Where the first one passes the server is `Free`, and `Failed` when Basic is not offered. While
//!   the sign-in is *held* the second one is left out, and the server is marked `Asks`.
//! - *refused* is sent nowhere, and fails as what led to the hold.
//! - For a foreign `http` address *old* is as *new*, and for a foreign `https` one without a mark
//!   while there is no room for another mark.
//!
//! Nobody asks about a server that a redirect leads to: the request goes there *signed* while the
//! sign-in is *fresh* and no mark but `Asks` lasts, else *without*. A 407 to the latter says
//! nothing of the sign-in; where there is a tunnel the server is asked about then, as before any
//! request, for the next one.
//!
//! What the proxy says to a question with the sign-in, or to a request or live connection that was
//! sent with it ([`Gate::answered`]):
//!
//! | the proxy                       | mark of the server          | the sign-in |
//! |---------------------------------|-----------------------------|-------------|
//! | takes it: all not named below   | none                        | *fresh*, no refusals; the first time every `Refused` ends |
//! | refuses it (407, SOCKS5, no Basic) | `Refused`                | *old*, or *new* if never accepted or by a second server; *held* by the second own server, with SOCKS5 by the first |
//! | the same for an `http` server, not with SOCKS5 | `Refused`    | *fresh* becomes *old* |
//! | closes, or speaks no HTTP       | `Refused`                   | *fresh* becomes *old* |
//! | is silent (a question only)     | `Failed`                    | stays |
//! | did not get it                  | stays                       | stays |
//!
//! What a foreign `http` address is told changes only its own mark. How long it lasts, in minutes:
//! - `Free` and `Asks` 5, `Failed` 1; after silence 1, then 5 each time in a row.
//! - `Refused` and a hold 1, 5, then 30 in a row; 5, then 30 for a sign-in that was never accepted,
//!   unless the proxy closed.
//! - Over HTTP a hold that an own server leads to by its first refusal is as long as the first one
//!   and not counted. The own servers that refused wait a minute longer than the hold, so that
//!   another one asks first after it.
//!
//! A row ends when the server takes the sign-in, or 30 minutes after its last pause; that of the
//! hold when any server takes it. That ends the rows of silence too, and leaves a silent server's
//! mark a minute at most. It is not said more often than every 5 minutes or so, so beside a server
//! that works the pauses of a silent one can still reach nearly 5. All times end by either clock of
//! [`Moment`].
//!
//! A request that is given up before the proxy answers tells nothing. That ends with *fresh*: the
//! questions after it are tasks of their own, which nobody gives up.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use meteor_ddp::{Connector, Ended, Proxy, ProxyFailure, ProxyScheme, SignIn};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::http::Uri;
use tracing::info;
use url::Url;

use super::bypass::Server;
use crate::moment::Moment;

const MINUTE: Duration = Duration::from_secs(60);
/// The longest time a sign-in is held back, and how long after it a refusal is a first one again.
const HELD: Duration = Duration::from_secs(30 * 60);
/// How long it is remembered that the proxy asks for a sign-in on the way to a server, or not.
const KNOWN_FOR: Duration = Duration::from_secs(5 * 60);
const FAILED_FOR: Duration = MINUTE;
/// The pauses after the first and the second refusal in a row; after each later one it is [`HELD`].
const PAUSES: [Duration; 2] = [MINUTE, Duration::from_secs(5 * 60)];
/// The same for a sign-in that was never accepted.
const UNPROVED: [Duration; 2] = [Duration::from_secs(5 * 60), HELD];
/// The most servers something is known about at a time.
const MAX_KNOWN: usize = 256;
/// Longest wait for others' and the own question: two of them.
pub(super) const READY_WITHIN: Duration = Duration::from_secs(30);
/// How long a silent proxy keeps others from trying the sign-in.
const SILENT_FOR: Duration = Duration::from_secs(5);

const REFUSED: ProxyFailure = ProxyFailure::SignIn { refused: true };

type Answer = Result<(), ProxyFailure>;

/// Asks a proxy whether it takes its sign-in ([`meteor_ddp::ask`]).
pub(super) type Ask = Arc<
    dyn Fn(Proxy, Url, Option<Connector>) -> BoxFuture<'static, Result<(), Ended>> + Send + Sync,
>;

/// A proxy that connections go through. `Debug` and `Display` write `scheme://host:port`.
pub struct Via {
    id: u64,
    /// Its sign-in is [`SignIn::Withheld`] or [`SignIn::None`].
    proxy: Proxy,
    sign_in: SignIn,
    bare: Url,
    signed: Option<Url>,
    gate: Mutex<Gate>,
    /// Held while a sign-in that is not fresh is tried.
    trying: tokio::sync::Mutex<()>,
    /// Held before `trying` for a foreign address: of these one at most stands before an own one.
    trying_foreign: tokio::sync::Mutex<()>,
    ask: Ask,
}

impl fmt::Display for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.proxy, f)
    }
}

impl fmt::Debug for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Via({}, {})", self.id, self.proxy)
    }
}

/// What is known about the sign-in, and about single servers.
#[derive(Default)]
struct Gate {
    socks: bool,
    /// How often the sign-in was accepted: names each time.
    passes: u64,
    /// Since it was accepted, while nothing was refused.
    fresh: Option<Term>,
    /// Who refused it since it was accepted: two at most, and the own ones.
    refused: HashSet<Server>,
    refused_own: HashSet<Server>,
    /// The last time it was held back, and for what.
    hold: Option<(ProxyFailure, Term)>,
    marks: HashMap<Server, Mark>,
    /// The questions under way, for all who wait for one.
    flights: HashMap<Server, Flight>,
}

type Asked = Shared<BoxFuture<'static, Answer>>;

/// A question.
struct Flight {
    task: AbortHandle,
    answer: Asked,
    /// Whether an own request waits for it.
    own: watch::Sender<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    New,
    Fresh,
    Old,
    Held(ProxyFailure),
}

/// What is known about the way to one server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    /// The proxy wants no sign-in.
    Free,
    /// It wants one.
    Asks,
    /// It says nothing usable, whatever the sign-in is.
    Failed(ProxyFailure),
    /// It did not take the sign-in.
    Refused(ProxyFailure),
}

struct Mark {
    is: Is,
    /// Learned from an own address.
    own: bool,
    term: Term,
}

/// A time that has begun, and how many refusals and silences in a row led to it.
#[derive(Clone, Copy)]
struct Term {
    since: Moment,
    span: Duration,
    refusals: u32,
    silences: u32,
}

impl Term {
    fn of(span: Duration) -> Self {
        Self {
            since: Moment::now(),
            span,
            refusals: 0,
            silences: 0,
        }
    }

    /// That of one more refusal after `last`.
    fn after(last: Option<Self>, pauses: [Duration; 2]) -> Self {
        let before = last.filter(Self::in_a_row).map_or(0, |t| t.refusals);
        let span = pauses.get(before as usize).copied().unwrap_or(HELD);
        Self {
            refusals: before + 1,
            ..Self::of(span)
        }
    }

    /// Whether what comes now is in a row with what led to this time.
    fn in_a_row(&self) -> bool {
        self.passed() < self.span + HELD
    }

    fn passed(&self) -> Duration {
        self.since.until(Moment::now())
    }

    fn left(&self) -> Duration {
        self.span.saturating_sub(self.passed())
    }

    fn lasts(&self) -> bool {
        !self.left().is_zero()
    }
}

/// How a request may go to the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// There is no sign-in.
    Unsigned,
    /// Without the sign-in that there is: the proxy does not ask for it.
    Free,
    /// The same, and the proxy may ask for it: what it says is of this request alone.
    Bare,
    /// With the sign-in, accepted for the `n`th time.
    Signed(u64),
}

impl Gate {
    fn state(&self) -> State {
        match self.hold {
            Some((why, term)) if term.lasts() => State::Held(why),
            _ if self.passes == 0 || self.refused.len() > 1 => State::New,
            _ if self.fresh.is_some_and(|t| t.lasts()) => State::Fresh,
            _ => State::Old,
        }
    }

    /// The first table: the way to `server` as far as it is known; `None` when the proxy must be
    /// asked.
    fn way(&self, server: &Server, foreign: bool) -> Option<Result<Way, ProxyFailure>> {
        let mark = self.marks.get(server);
        let lasts = mark.is_some_and(|m| m.term.lasts());
        let state = match self.state() {
            State::Old if foreign && !server.secure => State::New,
            state => state,
        };
        match (mark.map(|m| m.is), state) {
            (Some(Is::Free), _) if lasts => Some(Ok(Way::Free)),
            (Some(Is::Failed(why) | Is::Refused(why)), _) if lasts => Some(Err(why)),
            // One that lasts is `Asks` from here on.
            (_, State::Held(why)) if lasts => Some(Err(why)),
            (_, State::New) if lasts && foreign => Some(Err(REFUSED)),
            (_, State::New | State::Held(_)) if foreign => Some(Ok(Way::Bare)),
            // What it is told could not be kept.
            (None, State::Old) if foreign && self.is_full() => Some(Ok(Way::Bare)),
            (_, State::Held(why)) if self.socks => Some(Err(why)),
            (Some(Is::Failed(_) | Is::Refused(_)), State::Fresh) => None,
            (_, State::Fresh) => Some(Ok(Way::Signed(self.passes))),
            (_, State::New | State::Old | State::Held(_)) => None,
        }
    }

    /// The way of a request that is sent now, to a server that a redirect led to as well: nobody
    /// asked about that one, but the sign-in was accepted a moment ago.
    fn way_now(&self, server: &Server) -> Way {
        match self.way(server, false) {
            Some(way) => way.unwrap_or(Way::Bare),
            None if self.state() == State::Fresh => Way::Signed(self.passes),
            None => Way::Bare,
        }
    }

    fn learn(&mut self, server: &Server, foreign: bool, is: Is, span: Duration) {
        let term = Term::of(span);
        let term = self.marks.get(server).map_or(term, |m| Term {
            refusals: m.term.refusals,
            silences: m.term.silences,
            ..term
        });
        self.mark(server, foreign, is, term);
    }

    /// The proxy was silent once more after the sign-in.
    fn silent(&mut self, server: &Server, foreign: bool, why: ProxyFailure) {
        let last = self.marks.get(server).map(|m| m.term);
        let before = last.filter(Term::in_a_row).map_or(0, |t| t.silences);
        let span = PAUSES[usize::from(before > 0)];
        let term = Term {
            refusals: last.map_or(0, |t| t.refusals),
            silences: before + 1,
            ..Term::of(span)
        };
        self.mark(server, foreign, Is::Failed(why), term);
    }

    /// Whether there is no room for what a foreign address teaches.
    fn is_full(&self) -> bool {
        self.marks.len() >= MAX_KNOWN && self.marks.values().all(|m| m.own || m.term.lasts())
    }

    /// When there are too many, a foreign one that ended goes first, and a foreign one makes no
    /// other go.
    fn mark(&mut self, server: &Server, foreign: bool, is: Is, term: Term) {
        let before = self.marks.get(server);
        let own = !foreign || before.is_some_and(|m| m.own);
        if before.is_none() && self.marks.len() >= MAX_KNOWN {
            if foreign && self.is_full() {
                return;
            }
            let marks = self.marks.iter();
            let least = marks.min_by_key(|(_, m)| (m.own, m.term.left()));
            if let Some(least) = least.map(|(server, _)| server.clone()) {
                self.marks.remove(&least);
            }
        }
        self.marks.insert(server.clone(), Mark { is, own, term });
    }

    /// Ends the marks that `which` names, and their rows.
    fn end(&mut self, which: impl Fn(Is) -> bool) {
        for mark in self.marks.values_mut().filter(|m| which(m.is)) {
            mark.term.span = Duration::ZERO;
            mark.term.refusals = 0;
            mark.term.silences = 0;
        }
    }

    /// Nobody refused the sign-in, and it is not held.
    fn forgive(&mut self) {
        self.hold = None;
        self.refused.clear();
        self.refused_own.clear();
    }

    /// The second table: what the proxy said to the sign-in on the way to `server`.
    fn answered(&mut self, proxy: &Proxy, server: &Server, foreign: bool, answer: Answer) {
        let alone = foreign && !server.secure;
        let why = match answer {
            Ok(()) => {
                self.marks.remove(server);
                if !alone {
                    if self.passes == 0 {
                        self.end(|is| matches!(is, Is::Refused(_)));
                    }
                    // The proxy answers: a silent server may do so soon.
                    for mark in self.marks.values_mut() {
                        mark.term.silences = 0;
                        if let Is::Failed(ProxyFailure::NoAnswer | ProxyFailure::Timeout) = mark.is
                        {
                            mark.term.span = mark.term.span.min(FAILED_FOR);
                        }
                    }
                    self.passes += 1;
                    self.fresh = Some(Term::of(KNOWN_FOR));
                    self.forgive();
                }
                return;
            }
            // It was not sent.
            Err(ProxyFailure::Unreachable | ProxyFailure::Unusable | ProxyFailure::Refused) => {
                return;
            }
            Err(why @ (ProxyFailure::NoAnswer | ProxyFailure::Timeout)) => {
                return self.silent(server, foreign, why);
            }
            Err(why) => why,
        };
        let closed = why == ProxyFailure::BadAnswer;
        let pauses = if self.passes > 0 { PAUSES } else { UNPROVED };
        let last = self.marks.get(server).map(|m| m.term);
        let term = Term::after(last, if closed { PAUSES } else { pauses });
        self.mark(server, foreign, Is::Refused(why), term);
        if !alone {
            self.fresh = None;
        }
        // A 407 for an `http` address may be the server's own word.
        if (server.secure || self.socks) && !alone && !closed {
            if self.refused.len() < 2 {
                self.refused.insert(server.clone());
            }
            if !foreign {
                self.hold_back(server, why, pauses);
            }
        }
        let held = matches!(self.state(), State::Held(_));
        info!(%proxy, %why, held, "the proxy refused the sign-in");
    }

    /// An own server refused the sign-in: holds it back for all when that is enough. Those that
    /// refused it wait a minute longer, so that when it ends another one is the first to ask; and
    /// over HTTP a server that refuses it for the first time makes the pause no longer than the
    /// shortest one: the refusal may be its own.
    fn hold_back(&mut self, server: &Server, why: ProxyFailure, pauses: [Duration; 2]) {
        let first = self.refused_own.len() < MAX_KNOWN && self.refused_own.insert(server.clone());
        let enough = self.socks || self.refused_own.len() > 1;
        if enough && !matches!(self.state(), State::Held(_)) {
            let last = self.hold.map(|(_, term)| term);
            let term = match last.filter(Term::in_a_row) {
                Some(last) if first && !self.socks => Term {
                    refusals: last.refusals,
                    ..Term::of(pauses[0])
                },
                _ => Term::after(last, pauses),
            };
            self.hold = Some((why, term));
        }
        let Some((_, hold)) = self.hold.filter(|(_, term)| term.lasts()) else {
            return;
        };
        let wait = hold.left() + MINUTE;
        for server in &self.refused_own {
            if let Some(mark) = self.marks.get_mut(server)
                && matches!(mark.is, Is::Refused(_))
                && mark.term.left() < wait
            {
                mark.term.span = mark.term.passed() + wait;
            }
        }
    }
}

impl Via {
    /// `None` when the address, or the one with the sign-in, is none that reqwest reads.
    pub(super) fn new(proxy: Proxy) -> Option<Arc<Self>> {
        let ask: Ask = Arc::new(|proxy, url, connector| {
            async move { meteor_ddp::ask(&proxy, &url, connector.as_ref()).await }.boxed()
        });
        Self::asking(proxy, ask)
    }

    pub(super) fn asking(proxy: Proxy, ask: Ask) -> Option<Arc<Self>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (bare, signed) = addresses(&proxy)?;
        let withheld = match proxy.sign_in {
            SignIn::Basic { .. } => SignIn::Withheld,
            SignIn::Withheld | SignIn::None => SignIn::None,
        };
        let sign_in = proxy.sign_in.clone();
        Some(Arc::new(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            gate: Mutex::new(Gate {
                socks: proxy.scheme == ProxyScheme::Socks5,
                ..Gate::default()
            }),
            proxy: Proxy {
                sign_in: withheld,
                ..proxy
            },
            sign_in,
            bare,
            signed,
            trying: tokio::sync::Mutex::default(),
            trying_foreign: tokio::sync::Mutex::default(),
            ask,
        }))
    }

    /// Names this proxy with this sign-in in this run of the program; never 0.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The proxy, without its sign-in.
    pub fn proxy(&self) -> &Proxy {
        &self.proxy
    }

    pub(super) fn has_sign_in(&self) -> bool {
        self.signed.is_some()
    }

    pub(super) fn is(&self, proxy: &Proxy) -> bool {
        (self.proxy.scheme, &self.proxy.host, self.proxy.port)
            == (proxy.scheme, &proxy.host, proxy.port)
            && self.sign_in == proxy.sign_in
    }

    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The address for reqwest on the way to `url`, which may come from a redirect, and how the
    /// request goes there: with the sign-in only while the proxy accepts it. The address is a
    /// secret.
    pub(super) fn leave(&self, url: &Url) -> (Url, Way) {
        let Some(signed) = &self.signed else {
            return (self.bare.clone(), Way::Unsigned);
        };
        let way = self.gate().way_now(&Server::of(url));
        let address = match way {
            Way::Signed(_) => signed,
            _ => &self.bare,
        };
        (address.clone(), way)
    }

    /// The address alone.
    pub(super) fn address(&self, url: &Url) -> Url {
        self.leave(url).0
    }

    /// Whether a request to `url` goes through a tunnel; else reqwest writes the sign-in into it.
    pub(super) fn tunnels(&self, url: &Url) -> bool {
        Server::of(url).secure || self.proxy.scheme == ProxyScheme::Socks5
    }

    /// Lets the next caller try a sign-in that is held back again at once.
    pub(super) fn retry(&self) {
        let mut gate = self.gate();
        gate.forgive();
        gate.end(|is| matches!(is, Is::Failed(_) | Is::Refused(_)));
    }

    /// Waits until it is known how `url` may be asked for through this proxy. `foreign`: the
    /// address comes from elsewhere, as that of a picture in a message.
    ///
    /// It is called before every request and every connection, within a tokio runtime, and the
    /// [`Pass`] is for that one only. With a sign-in the proxy is asked, on a connection of its
    /// own, by the first who comes; those who want the same server meanwhile share the answer, a
    /// failure too. For different servers a sign-in that is not fresh is tried by one at a time, or
    /// by the next one after 5 seconds of silence. The question is a task of its own: a caller that is
    /// dropped stops neither it nor the others. Nobody waits longer than 30 seconds.
    ///
    /// `connector` is the TLS configuration for an `https://` proxy.
    pub async fn ready(
        self: &Arc<Self>,
        url: &Url,
        connector: Option<&Connector>,
        foreign: bool,
    ) -> Result<Pass, ProxyFailure> {
        let server = Server::of(url);
        let pass = |way| Pass {
            via: Arc::clone(self),
            server: server.clone(),
            url: url.clone(),
            foreign,
            way,
            moved: false,
        };
        if !self.has_sign_in() {
            return Ok(pass(Way::Unsigned));
        }
        let found = async {
            loop {
                let answer = {
                    let mut gate = self.gate();
                    if let Some(way) = gate.way(&server, foreign) {
                        return way;
                    }
                    self.answer(&mut gate, &server, url, connector, foreign)
                };
                answer.await?;
            }
        };
        match timeout(READY_WITHIN, found).await {
            Ok(way) => way.map(pass),
            Err(_) => Err(ProxyFailure::NoAnswer),
        }
    }

    /// The answer to the question about `server` that is under way, or to a new one.
    fn answer(
        self: &Arc<Self>,
        gate: &mut Gate,
        server: &Server,
        url: &Url,
        connector: Option<&Connector>,
        foreign: bool,
    ) -> Asked {
        gate.flights.retain(|_, flight| !flight.task.is_finished());
        if let Some(flight) = gate.flights.get(server) {
            if !foreign {
                flight.own.send_replace(true);
            }
            return flight.answer.clone();
        }
        let (own, of_question) = watch::channel(!foreign);
        let question =
            Arc::clone(self).question(server.clone(), url.clone(), connector.cloned(), of_question);
        let asked = tokio::spawn(question);
        let task = asked.abort_handle();
        // One that was cut off, or broke, is no answer.
        let answer = async { asked.await.unwrap_or(Err(ProxyFailure::NoAnswer)) };
        let answer = answer.boxed().shared();
        let flight = Flight {
            task,
            answer: answer.clone(),
            own,
        };
        gate.flights.insert(server.clone(), flight);
        answer
    }

    /// Asks the proxy about the way to `server` and writes down what it says. `Ok`: whoever waits
    /// looks at the gate again. `own`: an own request asks it, or has come to wait for it.
    async fn question(
        self: Arc<Self>,
        server: Server,
        url: Url,
        connector: Option<Connector>,
        mut own: watch::Receiver<bool>,
    ) -> Answer {
        // SOCKS5 names no kinds of sign-in, and a refusal of "none" says nothing new.
        if self.proxy.scheme != ProxyScheme::Socks5 || !self.has_sign_in() {
            let answer = (self.ask)(self.proxy.clone(), url.clone(), connector.clone()).await;
            let answer = answer.map_err(|ended| ended.failure);
            let (is, lasts) = match answer {
                Ok(()) => (Is::Free, KNOWN_FOR),
                Err(ProxyFailure::SignIn { .. }) => (Is::Asks, FAILED_FOR),
                Err(why @ ProxyFailure::NoBasic) => (Is::Failed(why), FAILED_FOR),
                Err(_) => return answer,
            };
            if is != Is::Asks || !self.has_sign_in() {
                let foreign = !*own.borrow();
                self.gate().learn(&server, foreign, is, lasts);
                return answer;
            }
        }
        let mut turn = None;
        if self.gate().state() != State::Fresh {
            let wanted = async {
                let _ = own.wait_for(|own| *own).await;
            };
            let behind = tokio::select! {
                biased;
                () = wanted => None,
                behind = self.trying_foreign.lock() => Some(behind),
            };
            turn = Some((self.trying.lock().await, behind));
        }
        {
            let foreign = !*own.borrow();
            let mut gate = self.gate();
            // Another server's question may have settled it.
            if gate.way(&server, foreign).is_some() {
                return Ok(());
            }
            if let State::Held(_) = gate.state() {
                gate.learn(&server, foreign, Is::Asks, KNOWN_FOR);
                return Ok(());
            }
        }
        let signed = Proxy {
            sign_in: self.sign_in.clone(),
            ..self.proxy.clone()
        };
        let mut asked = (self.ask)(signed, url, connector);
        let answer = match timeout(SILENT_FOR, &mut asked).await {
            Ok(answer) => answer,
            Err(_) => {
                drop(turn);
                asked.await
            }
        };
        let sent = !answer.is_err_and(|ended| ended.unsent);
        let answer = answer.map_err(|ended| ended.failure);
        if sent {
            let foreign = !*own.borrow();
            self.gate().answered(&self.proxy, &server, foreign, answer);
        }
        answer
    }
}

/// The leave to send one request or open one connection through a [`Via`].
pub struct Pass {
    via: Arc<Via>,
    server: Server,
    url: Url,
    foreign: bool,
    way: Way,
    /// A redirect led to this server.
    moved: bool,
}

impl fmt::Debug for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let signed = matches!(self.way, Way::Signed(_));
        write!(f, "Pass({:?}, signed: {signed})", self.via)
    }
}

impl Pass {
    /// The proxy with what it is told about who asks.
    pub fn proxy(&self) -> Proxy {
        let mut proxy = self.via.proxy.clone();
        if let Way::Signed(_) = self.way {
            proxy.sign_in = self.via.sign_in.clone();
        }
        proxy
    }

    /// The proxy ended this request with `failure`. Only [`ProxyFailure::SignIn`],
    /// [`ProxyFailure::NoBasic`] and, after a sign-in, [`ProxyFailure::BadAnswer`] are taken up,
    /// and a sign-in is held back for a server once for each time it was accepted, however many
    /// requests it was refused to.
    pub fn told(&self, failure: ProxyFailure) {
        use ProxyFailure::{BadAnswer, NoBasic, SignIn};
        let mut gate = self.via.gate();
        let mark = gate.marks.get(&self.server);
        let is = mark.map(|m| m.is);
        match (self.way, failure) {
            (Way::Signed(n), SignIn { .. } | NoBasic | BadAnswer) => {
                // After a redirect it goes out again without a question.
                let ended = self.moved && mark.is_some_and(|m| !m.term.lasts());
                let counted = matches!(is, Some(Is::Refused(_))) && !ended;
                if n == gate.passes && !counted {
                    gate.answered(&self.via.proxy, &self.server, self.foreign, Err(failure));
                }
            }
            (Way::Free, SignIn { .. }) if is == Some(Is::Free) => {
                gate.marks.remove(&self.server);
            }
            (Way::Free | Way::Unsigned, NoBasic) => {
                gate.learn(&self.server, self.foreign, Is::Failed(failure), FAILED_FOR);
            }
            _ => {}
        }
    }

    /// Of a request that has gone to the proxy `via` on the way to `url`, by `way` when that is
    /// known. `moved`: a redirect led there from another server, of which this says nothing.
    pub(super) fn gone(
        via: &Arc<Via>,
        url: &Url,
        way: Option<Way>,
        foreign: bool,
        moved: bool,
    ) -> Self {
        let way = match way {
            _ if !via.has_sign_in() => Way::Unsigned,
            Some(way) if !moved || via.tunnels(url) => way,
            // To another name, also the same with a final dot, reqwest leaves the sign-in out when
            // it needs no tunnel.
            _ => Way::Bare,
        };
        Self {
            via: Arc::clone(via),
            server: Server::of(url),
            url: url.clone(),
            foreign,
            way,
            moved,
        }
    }

    /// What a 407 is to this request. With a sign-in set nobody is asked to enter one.
    fn asked(&self) -> ProxyFailure {
        ProxyFailure::SignIn {
            refused: self.way != Way::Unsigned,
        }
    }

    /// Whether the sign-in was left out though the request was not to go without it: after a
    /// redirect, or because it was refused elsewhere a moment before.
    pub(super) fn left_out(&self) -> bool {
        match self.way {
            Way::Bare => self.moved || !self.foreign,
            Way::Free => self.moved,
            Way::Unsigned | Way::Signed(_) => false,
        }
    }

    /// After a 407 to a request that [left the sign-in out](Self::left_out): asks about its server
    /// as before any request, so that the next one goes right, and gives the failure to show. It
    /// takes `within` at most; the question itself goes on. Not after a redirect without a tunnel,
    /// where reqwest leaves the sign-in out every time.
    pub(super) async fn ask_for_the_next(
        &self,
        connector: &Connector,
        within: Duration,
    ) -> ProxyFailure {
        if self.moved && !self.via.tunnels(&self.url) {
            return ProxyFailure::BadAnswer;
        }
        let ready = self.via.ready(&self.url, Some(connector), self.foreign);
        match timeout(within, ready).await {
            Ok(Err(failure)) => failure,
            // Nothing is wrong with the settings, as far as it is known.
            Ok(Ok(_)) | Err(_) => ProxyFailure::BadAnswer,
        }
    }

    /// The proxy asked for a sign-in and named the kinds it takes, Basic among them or not.
    /// Tells the gate, and gives the failure to show.
    pub fn answered(&self, basic: bool) -> ProxyFailure {
        let failure = if basic {
            self.asked()
        } else {
            ProxyFailure::NoBasic
        };
        self.told(failure);
        failure
    }

    /// The proxy asked for a sign-in and did not say, or it is not known, which kinds it takes.
    /// Tells the gate, and gives the failure to show. For a proxy without a sign-in it is asked
    /// once a minute at most which kinds they are; else as [`told`](Self::told).
    pub async fn asked_to_sign_in(&self, connector: Option<&Connector>) -> ProxyFailure {
        let failure = self.asked();
        if self.way != Way::Unsigned {
            self.told(failure);
            return failure;
        }
        let answer = {
            let mut gate = self.via.gate();
            if let Some(mark) = gate.marks.get(&self.server).filter(|m| m.term.lasts()) {
                return match mark.is {
                    Is::Failed(why) => why,
                    _ => failure,
                };
            }
            self.via
                .answer(&mut gate, &self.server, &self.url, connector, self.foreign)
        };
        match timeout(READY_WITHIN, answer).await {
            Ok(Err(ProxyFailure::NoBasic)) => ProxyFailure::NoBasic,
            _ => failure,
        }
    }
}

/// The addresses for reqwest, without and with the sign-in; `None` when it cannot read one.
/// Name and password are encoded whole, as reqwest decodes them.
pub(super) fn addresses(proxy: &Proxy) -> Option<(Url, Option<Url>)> {
    // `socks5h`: the proxy looks the server's name up.
    let scheme = match proxy.scheme {
        ProxyScheme::Http => "http",
        ProxyScheme::Https => "https",
        ProxyScheme::Socks5 => "socks5h",
    };
    let shown = proxy.to_string();
    let (_, address) = shown.split_once("://")?;
    let read = |text: String| {
        let url = Url::parse(&text).ok()?;
        url.as_str().parse::<Uri>().ok()?.authority()?;
        Some(url)
    };
    let bare = read(format!("{scheme}://{address}"))?;
    let signed = match &proxy.sign_in {
        SignIn::Basic { user, password } => {
            let user = utf8_percent_encode(user, NON_ALPHANUMERIC);
            let password = utf8_percent_encode(password, NON_ALPHANUMERIC);
            Some(read(format!("{scheme}://{user}:{password}@{address}"))?)
        }
        SignIn::None | SignIn::Withheld => None,
    };
    Some((bare, signed))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use futures::future::join_all;
    use tokio::time::Instant;

    use super::super::rules::parse_address;
    use super::*;
    use crate::moment::tests::AHEAD;

    const ASKS: ProxyFailure = ProxyFailure::SignIn { refused: false };
    const CHAT: &str = "wss://chat.test/websocket";
    const SECOND: Duration = Duration::from_secs(1);

    /// What the proxy of a test says to a question without and with the sign-in.
    #[derive(Clone, Copy)]
    struct Says {
        bare: Answer,
        signed: Answer,
    }

    const RIGHT: Says = Says {
        bare: Err(REFUSED),
        signed: Ok(()),
    };
    const WRONG: Says = Says {
        bare: Err(REFUSED),
        signed: Err(REFUSED),
    };
    const FREE: Says = Says {
        bare: Ok(()),
        ..WRONG
    };
    const NO_BASIC: Says = Says {
        bare: Err(ProxyFailure::NoBasic),
        ..RIGHT
    };

    fn lost(why: ProxyFailure) -> Says {
        Says {
            signed: Err(why),
            ..RIGHT
        }
    }

    struct Fake {
        says: Mutex<Says>,
        /// What it says about single servers.
        about: Mutex<HashMap<String, Says>>,
        /// Every question: the server's host, and whether the sign-in was sent.
        asked: Mutex<Vec<(String, bool)>>,
    }

    /// A proxy whose every answer takes a second, and whose silence the time of the real one.
    fn proxy(address: &str, says: Says) -> (Arc<Via>, Arc<Fake>) {
        let fake = Arc::new(Fake {
            says: Mutex::new(says),
            about: Mutex::default(),
            asked: Mutex::default(),
        });
        let of_proxy = Arc::clone(&fake);
        let ask: Ask = Arc::new(move |proxy, url, _| {
            let signed = matches!(proxy.sign_in, SignIn::Basic { .. });
            let answer = of_proxy.answer(url.host_str().unwrap(), signed);
            async move { answer.await.map_err(Ended::from) }.boxed()
        });
        let via = Via::asking(parse_address(address).unwrap(), ask).unwrap();
        (via, fake)
    }

    impl Fake {
        fn answer(&self, host: &str, signed: bool) -> BoxFuture<'static, Answer> {
            let about = self.about.lock().unwrap().get(host).copied();
            let says = about.unwrap_or(*self.says.lock().unwrap());
            self.asked.lock().unwrap().push((host.to_owned(), signed));
            let answer = if signed { says.signed } else { says.bare };
            let silent = answer == Err(ProxyFailure::NoAnswer);
            async move {
                tokio::time::sleep(if silent { SECOND * 15 } else { SECOND }).await;
                answer
            }
            .boxed()
        }

        /// How often `host` got the sign-in.
        fn signed(&self, host: &str) -> usize {
            let asked = self.asked.lock().unwrap();
            asked
                .iter()
                .filter(|(h, signed)| *signed && h == host)
                .count()
        }

        fn set(&self, says: Says) {
            *self.says.lock().unwrap() = says;
        }

        fn about(&self, host: &str, says: Says) {
            self.about.lock().unwrap().insert(host.into(), says);
        }

        /// How often it was asked without and with the sign-in.
        fn count(&self) -> (usize, usize) {
            let asked = self.asked.lock().unwrap();
            let signed = asked.iter().filter(|(_, signed)| *signed).count();
            (asked.len() - signed, signed)
        }
    }

    async fn ready(via: &Arc<Via>, url: &str) -> Result<Pass, ProxyFailure> {
        via.ready(&Url::parse(url).unwrap(), None, false).await
    }

    /// A request or a connection from its beginning to its end.
    async fn send(via: &Arc<Via>, fake: &Fake, url: &str, foreign: bool) -> Answer {
        let url = Url::parse(url).unwrap();
        let pass = via.ready(&url, None, foreign).await?;
        let signed = matches!(pass.proxy().sign_in, SignIn::Basic { .. });
        let answer = fake.answer(url.host_str().unwrap(), signed).await;
        answer.inspect_err(|failure| pass.told(*failure))
    }

    async fn failure(via: &Arc<Via>) -> ProxyFailure {
        ready(via, CHAT).await.unwrap_err()
    }

    async fn after(minutes: u32) {
        tokio::time::advance(MINUTE * minutes - SECOND * 2).await;
    }

    fn server(url: &str) -> Server {
        Server::of(&Url::parse(url).unwrap())
    }

    const HELD_BACK: State = State::Held(REFUSED);
    const STATES: [State; 4] = [State::New, State::Fresh, State::Old, HELD_BACK];
    /// Every kind of address: foreign or own, `https` or `http`, and the proxy.
    const ADDRESSES: [&str; 2] = ["u:p@x", "socks5://u:p@x"];
    const SERVERS: [(&str, bool); 4] = [
        ("https://a.test", false),
        ("http://a.test", false),
        ("https://a.test", true),
        ("http://a.test", true),
    ];

    /// Puts the sign-in into `state` and the mark `is` on `server`, one that lasts or has ended.
    fn put(via: &Via, state: State, marked: &Server, is: Option<Is>, lasts: bool) {
        let mut gate = via.gate();
        gate.passes = u64::from(state != State::New);
        gate.fresh = (state == State::Fresh).then(|| Term::of(KNOWN_FOR));
        gate.forgive();
        if let State::Held(why) = state {
            gate.hold = Some((why, Term::of(MINUTE)));
        }
        gate.marks.clear();
        if let Some(is) = is {
            gate.learn(
                marked,
                false,
                is,
                if lasts { MINUTE } else { Duration::ZERO },
            );
        }
    }

    /// The first table, whole.
    #[tokio::test(start_paused = true)]
    async fn what_every_request_gets() {
        let failed = Some(Is::Failed(ProxyFailure::NoAnswer));
        let refused = Some(Is::Refused(ProxyFailure::BadAnswer));
        let (free, asks) = (Some(Is::Free), Some(Is::Asks));
        // An own address, then a foreign one: new, fresh, old, held.
        for (is, lasts, own, foreign) in [
            (free, true, ["free"; 4], ["free"; 4]),
            (failed, true, ["failure"; 4], ["failure"; 4]),
            (refused, true, ["failure"; 4], ["failure"; 4]),
            (
                asks,
                true,
                ["ask", "signed", "ask", "refused"],
                ["refused", "signed", "ask", "refused"],
            ),
            (failed, false, ["ask"; 4], ["bare", "ask", "ask", "bare"]),
            (refused, false, ["ask"; 4], ["bare", "ask", "ask", "bare"]),
            (
                None,
                false,
                ["ask", "signed", "ask", "ask"],
                ["bare", "signed", "ask", "bare"],
            ),
            (
                free,
                false,
                ["ask", "signed", "ask", "ask"],
                ["bare", "signed", "ask", "bare"],
            ),
            (
                asks,
                false,
                ["ask", "signed", "ask", "ask"],
                ["bare", "signed", "ask", "bare"],
            ),
        ] {
            for address in ADDRESSES {
                for (to, of_a_stranger) in SERVERS {
                    for (n, state) in STATES.into_iter().enumerate() {
                        let to = server(to);
                        let mut want = match of_a_stranger {
                            true if !to.secure && state == State::Old => foreign[0],
                            true => foreign[n],
                            false => own[n],
                        };
                        if want == "ask" && state == HELD_BACK && address.starts_with("socks") {
                            want = "refused";
                        }
                        let (via, _) = proxy(address, RIGHT);
                        put(&via, state, &to, is, lasts);
                        let found = match via.gate().way(&to, of_a_stranger) {
                            None => "ask",
                            Some(Ok(Way::Free)) => "free",
                            Some(Ok(Way::Bare)) => "bare",
                            Some(Ok(_)) => "signed",
                            Some(Err(REFUSED)) => "refused",
                            Some(Err(_)) => "failure",
                        };
                        let case = (is, lasts, state, address, of_a_stranger, to.secure);
                        assert_eq!(found, want, "{case:?}");
                    }
                }
            }
        }
    }

    /// The second table, whole: after each answer the mark and its time, and the state.
    #[tokio::test(start_paused = true)]
    async fn what_every_answer_changes() {
        use ProxyFailure::{BadAnswer, NoAnswer, NoBasic, Unreachable, Unusable};
        let [new, fresh, old, held] = STATES;
        for address in ADDRESSES {
            for (to, foreign) in SERVERS {
                let (at, socks) = (server(to), address.starts_with("socks"));
                // Each state, and those that one refusal by another server left.
                let others = [None, Some(false), Some(true)];
                for (state, other) in STATES.into_iter().flat_map(|s| others.map(|o| (s, o))) {
                    if state == fresh && other.is_some() {
                        continue;
                    }
                    for answer in [
                        Ok(()),
                        Err(REFUSED),
                        Err(NoBasic),
                        Err(BadAnswer),
                        Err(NoAnswer),
                        Err(Unreachable),
                        Err(Unusable),
                        Err(ProxyFailure::Refused),
                    ] {
                        let alone = foreign && !at.secure;
                        let or_old = if state == fresh { old } else { state };
                        let state_after = match answer {
                            _ if alone => state,
                            Ok(()) => fresh,
                            Err(BadAnswer) => or_old,
                            Err(REFUSED | NoBasic) if !at.secure && !socks => or_old,
                            Err(REFUSED | NoBasic) => match other {
                                _ if state == held => held,
                                _ if socks && !foreign => State::Held(answer.unwrap_err()),
                                Some(false) if !foreign => State::Held(answer.unwrap_err()),
                                Some(_) => new,
                                None => or_old,
                            },
                            Err(_) => state,
                        };
                        let first = if state == new { 5 } else { 1 };
                        // A minute longer than the hold that it led to.
                        let first = match state_after {
                            State::Held(_) if !foreign && (at.secure || socks) => first + 1,
                            _ => first,
                        };
                        let mark_after = match answer {
                            Ok(()) => None,
                            Err(why @ (REFUSED | NoBasic)) => Some((Is::Refused(why), first)),
                            Err(why @ BadAnswer) => Some((Is::Refused(why), 1)),
                            Err(why @ NoAnswer) => Some((Is::Failed(why), 1)),
                            // As it was.
                            Err(_) => Some((Is::Failed(ASKS), 0)),
                        };
                        let (via, _) = proxy(address, RIGHT);
                        put(&via, state, &at, Some(Is::Failed(ASKS)), false);
                        let mut gate = via.gate();
                        let b = server("https://b.test");
                        match other {
                            Some(true) => gate.answered(&via.proxy, &b, true, Err(REFUSED)),
                            // Over SOCKS5 it would be held.
                            Some(false) => {
                                gate.refused.insert(b.clone());
                                gate.refused_own.insert(b.clone());
                            }
                            None => {}
                        }
                        let before = gate.state();
                        gate.answered(&via.proxy, &at, foreign, answer);
                        let case =
                            format!("{answer:?} {state:?} {other:?} {address} {to} {foreign}");
                        assert_eq!(before, state, "{case}");
                        assert_eq!(gate.state(), state_after, "{case}");
                        let mark = gate.marks.get(&at);
                        let mark = mark.map(|m| (m.is, m.term.left().as_secs().div_ceil(60)));
                        assert_eq!(mark, mark_after, "{case}");
                        // One more by the same server is no second one.
                        if other.is_none() && state == old && !socks {
                            gate.answered(&via.proxy, &at, foreign, answer);
                            assert_eq!(gate.state(), state_after, "{case}");
                        }
                    }
                }
            }
        }
    }

    /// What a question without the sign-in changes.
    #[tokio::test(start_paused = true)]
    async fn what_a_question_without_the_sign_in_changes() {
        let no_basic = Is::Failed(ProxyFailure::NoBasic);
        for state in STATES {
            for (says, want, lasts) in [
                (FREE, Is::Free, KNOWN_FOR),
                (NO_BASIC, no_basic, FAILED_FOR),
                (WRONG, Is::Asks, KNOWN_FOR),
            ] {
                if want == Is::Asks && state != HELD_BACK {
                    continue;
                }
                let (via, fake) = proxy("u:p@x", says);
                // One that ended is asked for in every state.
                let ended = Some(Is::Refused(ProxyFailure::BadAnswer));
                put(&via, state, &server(CHAT), ended, false);
                let _ = ready(&via, CHAT).await;
                assert_eq!(fake.count(), (1, 0));
                let gate = via.gate();
                let mark = &gate.marks[&server(CHAT)];
                assert_eq!((mark.is, mark.term.span), (want, lasts));
                assert_eq!(gate.state(), state);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_asks_for_all() {
        for (says, passes, count) in [
            (RIGHT, true, (1, 1)),
            (WRONG, false, (1, 1)),
            (NO_BASIC, false, (1, 0)),
            (
                Says {
                    bare: Err(ProxyFailure::Unreachable),
                    ..RIGHT
                },
                false,
                (1, 0),
            ),
            (FREE, true, (1, 0)),
        ] {
            let (via, fake) = proxy("u:p@x", says);
            let four = ["https://chat.test/api", CHAT, CHAT, "https://CHAT.test"];
            let answers = join_all(four.map(|url| ready(&via, url))).await;
            assert!(answers.iter().all(|a| a.is_ok() == passes));
            assert_eq!(fake.count(), count);
        }
    }

    /// A right sign-in is tried once for all servers, a wrong one twice.
    #[tokio::test(start_paused = true)]
    async fn different_servers_share_the_sign_in() {
        for (address, says, bare, signed) in [
            ("u:p@x", RIGHT, 4, 1),
            ("u:p@x", WRONG, 4, 2),
            ("u:p@x", lost(ProxyFailure::BadAnswer), 4, 4),
            ("socks5://u:p@x", RIGHT, 0, 1),
            ("socks5://u:p@x", WRONG, 0, 1),
            ("socks5://u:p@x", lost(ProxyFailure::BadAnswer), 0, 4),
        ] {
            let (via, fake) = proxy(address, says);
            let four = ["https://a.test", "https://a.test:81", "wss://b.test", CHAT];
            let answers = join_all(four.map(|url| ready(&via, url))).await;
            let passes = says.signed.is_ok();
            assert!(answers.iter().all(|a| a.is_ok() == passes));
            assert_eq!(fake.count(), (bare, signed), "{address}");
        }
        // One after the other, also where nobody knows what became of it.
        let (via, fake) = proxy("u:p@x", lost(ProxyFailure::NoAnswer));
        for url in ["https://a.test", "https://b.test", CHAT, "https://a.test"] {
            assert!(ready(&via, url).await.is_err());
        }
        assert_eq!(fake.count(), (3, 3));
    }

    /// One server that the proxy wants another sign-in for, however often, keeps no other from
    /// the right one; nor do two whose refusals may be their own.
    #[tokio::test(start_paused = true)]
    async fn a_right_sign_in_is_not_held_back_for_one_server() {
        for refused in [&["https://a.test"][..], &["http://a.test", "http://b.test"]] {
            for first in [true, false] {
                let (via, fake) = proxy("u:p@x", RIGHT);
                fake.about("a.test", WRONG);
                fake.about("b.test", WRONG);
                if first {
                    assert!(ready(&via, CHAT).await.is_ok());
                }
                for _ in 0..120 {
                    for url in refused {
                        // Once it is proved the request itself is refused.
                        match ready(&via, url).await {
                            Ok(pass) => pass.told(REFUSED),
                            Err(failure) => assert_eq!(failure, REFUSED),
                        }
                    }
                    assert!(ready(&via, CHAT).await.is_ok());
                    tokio::time::advance(MINUTE).await;
                }
                // At 0, 1, 6, 36, 66 and 96 minutes, and once more after the first acceptance.
                for host in ["a.test", "b.test"] {
                    assert!(fake.signed(host) <= 7, "{}", fake.signed(host));
                }
            }
        }
    }

    /// While the sign-in is held back for all, a server that needs none is reached.
    #[tokio::test(start_paused = true)]
    async fn a_server_without_a_sign_in_is_never_cut_off() {
        let (via, fake) = proxy("u:p@x", WRONG);
        fake.about("chat.test", FREE);
        for minute in 0..60 {
            for url in ["https://a.test", "https://b.test", "https://c.test"] {
                assert_eq!(ready(&via, url).await.unwrap_err(), REFUSED);
            }
            let pass = ready(&via, CHAT).await.unwrap();
            assert!(pass.proxy().sign_in == SignIn::Withheld, "{minute}");
            tokio::time::advance(MINUTE).await;
        }
        // Two at once; after 5 minutes the third server, after 11 and 42 any of them.
        assert_eq!(fake.count().1, 5);

        // What was found out meanwhile ends with the hold.
        let (via, fake) = proxy("u:p@x", WRONG);
        for url in ["https://a.test", "https://b.test"] {
            assert!(ready(&via, url).await.is_err());
        }
        after(4).await;
        assert_eq!(failure(&via).await, REFUSED);
        assert_eq!(fake.count(), (3, 2));
        assert_eq!(failure(&via).await, REFUSED);
        assert_eq!(fake.count(), (3, 2), "it is remembered");
        fake.set(RIGHT);
        tokio::time::advance(MINUTE + SECOND * 2).await;
        assert!(ready(&via, CHAT).await.is_ok());
    }

    /// Of a wrong sign-in one or two are sent, then one after growing pauses, whoever asks. Over
    /// HTTP the third server's first refusal repeats the shortest one.
    #[tokio::test(start_paused = true)]
    async fn a_sign_in_that_became_wrong_is_tried_seldom() {
        for (address, at_once, minutes) in [
            ("u:p@x", 2, [1, 3, 9, 40, 71]),
            ("socks5://u:p@x", 1, [1, 6, 37, 68, 99]),
        ] {
            let (via, fake) = proxy(address, RIGHT);
            let urls = ["https://a.test", "https://b.test", CHAT];
            let mut passes = Vec::new();
            for url in urls {
                passes.push(ready(&via, url).await.unwrap());
            }
            fake.set(WRONG);
            for pass in &passes[..at_once] {
                pass.told(REFUSED);
            }
            let (began, mut tries) = (Instant::now(), Vec::new());
            while began.elapsed() < MINUTE * 100 {
                for url in urls {
                    let before = fake.count().1;
                    assert_eq!(ready(&via, url).await.unwrap_err(), REFUSED);
                    if fake.count().1 > before {
                        tries.push(began.elapsed().as_secs() / 60);
                    }
                }
                tokio::time::advance(SECOND * 10).await;
            }
            assert_eq!(tries, minutes, "{address}");
        }
    }

    /// The most minutes at a stretch that a right server is kept off in eight hours, beside
    /// `blocked` servers that are always refused; each is asked for every 20 to 40 seconds.
    async fn longest_off(blocked: usize, accepted: bool, mut seed: u64) -> u64 {
        let (via, fake) = proxy("u:p@x", RIGHT);
        let mut urls = vec![CHAT.to_owned()];
        for n in 0..blocked {
            fake.about(&format!("deny{n}.test"), WRONG);
            urls.push(format!("https://deny{n}.test"));
        }
        if accepted {
            assert!(ready(&via, CHAT).await.is_ok());
            tokio::time::advance(MINUTE * 60).await;
        }
        let mut chance = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            SECOND * 20 + Duration::from_millis((seed >> 33) % 20_000)
        };
        let began = Instant::now();
        let mut next: Vec<_> = urls.iter().map(|_| began + chance()).collect();
        let (mut worked, mut longest) = (began, 0);
        while began.elapsed() < MINUTE * 480 {
            let n = (0..next.len()).min_by_key(|n| next[*n]).unwrap();
            tokio::time::sleep_until(next[n]).await;
            let answer = send(&via, &fake, &urls[n], false).await;
            if n == 0 && answer.is_ok() {
                longest = longest.max(worked.elapsed().as_secs() / 60);
                worked = Instant::now();
            }
            next[n] = Instant::now() + chance();
        }
        longest.max(worked.elapsed().as_secs() / 60)
    }

    /// Whichever of them asks first when a hold ends.
    #[tokio::test(start_paused = true)]
    async fn a_right_server_is_back_soon_beside_blocked_ones() {
        for (accepted, limit) in [(false, 25), (true, 6)] {
            for blocked in [2, 3, 4] {
                let mut longest = 0;
                for seed in 1..=20 {
                    longest = longest.max(longest_off(blocked, accepted, seed).await);
                }
                assert!(longest <= limit, "{blocked}, {accepted}: {longest}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_foreign_address_is_not_the_first_to_send_the_sign_in() {
        let foreign = |via: &Arc<Via>, url: &str| {
            let (via, url) = (Arc::clone(via), Url::parse(url).unwrap());
            async move { via.ready(&url, None, true).await }
        };
        for (address, says) in [("u:p@x", RIGHT), ("socks5://u:p@x", RIGHT), ("u:p@x", FREE)] {
            for state in [State::New, HELD_BACK] {
                let (via, fake) = proxy(address, says);
                let picture = server("http://a.test");
                put(&via, state, &picture, None, false);
                // Whatever the proxy says to one, the next one goes the same way.
                for told in [Some(REFUSED), Some(ProxyFailure::NoBasic), None] {
                    let pass = foreign(&via, "http://a.test").await.unwrap();
                    assert!(pass.proxy().sign_in == SignIn::Withheld);
                    let failure = match told {
                        Some(ProxyFailure::NoBasic) => Some(pass.answered(false)),
                        Some(_) => Some(pass.asked_to_sign_in(None).await),
                        None => None,
                    };
                    assert_eq!(failure, told);
                    assert_eq!(via.gate().state(), state);
                    assert!(via.gate().marks.is_empty());
                }
                assert_eq!(fake.count(), (0, 0), "nobody was asked");
                // One that is known to be refused is not sent.
                put(&via, state, &picture, Some(Is::Asks), true);
                assert_eq!(foreign(&via, "http://a.test").await.unwrap_err(), REFUSED);
            }
        }
        let (via, fake) = proxy("u:p@x", RIGHT);
        let pass = foreign(&via, "https://a.test").await.unwrap();
        assert!(pass.proxy().sign_in == SignIn::Withheld);
        assert_eq!(fake.count(), (0, 0), "nor over https");
        assert!(ready(&via, CHAT).await.is_ok());
        let pass = foreign(&via, "http://a.test").await.unwrap();
        assert!(matches!(pass.proxy().sign_in, SignIn::Basic { .. }));
        assert_eq!(fake.count(), (1, 1));
        // The workspace's own address is no foreign one.
        let (via, _) = proxy("u:p@x", RIGHT);
        assert!(ready(&via, "http://a.test").await.is_ok());
    }

    /// A server the proxy cannot reach delays the others by 5 seconds, and while the sign-in is
    /// fresh by nothing.
    #[tokio::test(start_paused = true)]
    async fn a_silent_question_holds_nobody_up_for_long() {
        let (via, fake) = proxy("u:p@x", RIGHT);
        fake.about("dead.test", lost(ProxyFailure::NoAnswer));
        fake.about("late.test", lost(ProxyFailure::NoAnswer));
        let took = async |url| {
            let began = Instant::now();
            let ended = ready(&via, url).await;
            (ended.is_ok(), began.elapsed().as_secs())
        };
        let (dead, chat) = tokio::join!(took("https://dead.test"), took(CHAT));
        assert_eq!((dead, chat), ((false, 16), (true, 7)));
        assert_eq!(took("https://dead.test").await, (false, 0));
        assert_eq!(took(CHAT).await, (true, 0));
        // Two are asked at once now.
        for url in ["https://dead.test", "https://late.test"] {
            let ended = Is::Failed(ASKS);
            via.gate().learn(&server(url), false, ended, Duration::ZERO);
        }
        let both = tokio::join!(took("https://dead.test"), took("https://late.test"));
        assert_eq!(both, ((false, 16), (false, 16)));

        // However many pictures are asked for first.
        let (via, fake) = proxy("u:p@x", lost(ProxyFailure::NoAnswer));
        fake.about("chat.test", RIGHT);
        put(&via, State::Old, &server(CHAT), None, false);
        let urls = (0..8).map(|n| Url::parse(&format!("https://dead{n}.test")).unwrap());
        let pictures = urls.map(|url| {
            let via = Arc::clone(&via);
            async move { via.ready(&url, None, true).await }
        });
        let began = Instant::now();
        let chat = async {
            tokio::time::sleep(SECOND * 2).await;
            assert!(ready(&via, CHAT).await.is_ok());
            began.elapsed().as_secs()
        };
        let (_, chat) = tokio::join!(join_all(pictures), chat);
        assert_eq!(chat, 7);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_without_end() {
        let ask: Ask = Arc::new(|_, _, _| futures::future::pending().boxed());
        let via = Via::asking(parse_address("u:p@x").unwrap(), ask).unwrap();
        let began = Instant::now();
        assert_eq!(failure(&via).await, ProxyFailure::NoAnswer);
        assert_eq!(began.elapsed(), READY_WITHIN);
        assert!(began.elapsed() <= MINUTE / 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_that_leaves_holds_nobody_up() {
        // Dropped while it asks without the sign-in, and while it asks with it.
        for left_after in [500, 1500] {
            let (via, fake) = proxy("u:p@x", WRONG);
            let left_after = Duration::from_millis(left_after);
            let first = timeout(left_after, ready(&via, CHAT));
            let others = join_all((0..3).map(|_| ready(&via, CHAT)));
            let (first, others) = tokio::join!(first, others);
            assert!(first.is_err());
            assert!(others.into_iter().all(|o| o.unwrap_err() == REFUSED));
            assert_eq!(fake.count(), (1, 1));

            // And when nobody is left, the question still comes to its end.
            let (via, fake) = proxy("u:p@x", WRONG);
            assert!(timeout(left_after, ready(&via, CHAT)).await.is_err());
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert_eq!(fake.count(), (1, 1));
            assert!(via.gate().flights.values().all(|f| f.task.is_finished()));
            assert_eq!(failure(&via).await, REFUSED);
            assert_eq!(fake.count(), (1, 1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_sign_in_is_held_back() {
        let (via, fake) = proxy("u:p@x", WRONG);
        assert_eq!(failure(&via).await, REFUSED);
        for (tries, minutes) in (1..).zip([5, 30, 30]) {
            after(minutes).await;
            assert_eq!(failure(&via).await, REFUSED);
            assert_eq!(fake.count().1, tries);
            tokio::time::advance(Duration::from_secs(3)).await;
            assert_eq!(failure(&via).await, REFUSED);
            assert_eq!(fake.count().1, tries + 1);
        }
        via.retry();
        assert_eq!(failure(&via).await, REFUSED);
        assert_eq!(fake.count().1, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_was_accepted_is_tried_again_sooner() {
        let (via, fake) = proxy("u:p@x", RIGHT);
        let pass = ready(&via, CHAT).await.unwrap();
        assert!(matches!(pass.proxy().sign_in, SignIn::Basic { .. }));
        fake.set(WRONG);
        pass.told(REFUSED);
        let mut tries = 1;
        for minutes in [1, 5, 30, 30] {
            after(minutes).await;
            assert_eq!(failure(&via).await, REFUSED);
            assert_eq!(fake.count().1, tries, "{minutes}");
            tokio::time::advance(Duration::from_secs(3)).await;
            assert_eq!(failure(&via).await, REFUSED);
            tries += 1;
            assert_eq!(fake.count().1, tries, "{minutes}");
        }

        // The directory is back; a refusal after that is a first one again.
        via.retry();
        fake.set(RIGHT);
        for (lasted, held) in [(0, 1), (0, 1), (40, 1)] {
            let pass = ready(&via, CHAT).await.unwrap();
            tokio::time::advance(MINUTE * lasted).await;
            pass.told(REFUSED);
            after(held).await;
            assert_eq!(failure(&via).await, REFUSED);
            tokio::time::advance(Duration::from_secs(3)).await;
        }
        assert!(ready(&via, CHAT).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_counts_once_for_each_acceptance() {
        let (via, fake) = proxy("u:p@x", RIGHT);
        let old = join_all((0..4).map(|_| ready(&via, CHAT))).await;
        for pass in &old {
            pass.as_ref().unwrap().told(REFUSED);
        }
        after(1).await;
        assert_eq!(failure(&via).await, REFUSED);
        tokio::time::advance(Duration::from_secs(3)).await;
        // Held for one minute, not for the time of a fourth refusal.
        let new = ready(&via, CHAT).await.unwrap();
        for pass in &old {
            pass.as_ref().unwrap().told(REFUSED);
            pass.as_ref().unwrap().told(ProxyFailure::NoBasic);
        }
        assert!(ready(&via, CHAT).await.is_ok(), "an old pass says nothing");
        // Other failures are none of the sign-in's.
        new.told(ProxyFailure::Refused);
        new.told(ProxyFailure::NoAnswer);
        assert!(ready(&via, CHAT).await.is_ok());
        assert_eq!(fake.count().1, 2);
        new.told(REFUSED);
        assert_eq!(failure(&via).await, REFUSED);
    }

    #[tokio::test(start_paused = true)]
    async fn a_proxy_without_basic_never_gets_the_sign_in() {
        let (via, fake) = proxy("u:p@x", NO_BASIC);
        for _ in 0..3 {
            assert_eq!(failure(&via).await, ProxyFailure::NoBasic);
        }
        assert_eq!(fake.count(), (1, 0));
        tokio::time::advance(FAILED_FOR).await;
        assert_eq!(failure(&via).await, ProxyFailure::NoBasic);
        assert_eq!(fake.count(), (2, 0));

        // One that changed its mind after the sign-in was accepted.
        let (via, fake) = proxy("u:p@x", RIGHT);
        let pass = ready(&via, CHAT).await.unwrap();
        fake.set(NO_BASIC);
        pass.told(ProxyFailure::NoBasic);
        assert_eq!(failure(&via).await, ProxyFailure::NoBasic);
        assert_eq!(
            ready(&via, "https://b.test").await.unwrap_err(),
            ProxyFailure::NoBasic
        );
        assert_eq!(fake.count(), (2, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_proxy_that_does_not_ask_never_gets_the_sign_in() {
        let (via, fake) = proxy("u:p@x", FREE);
        for _ in 0..3 {
            let pass = ready(&via, CHAT).await.unwrap();
            assert!(pass.proxy().sign_in == SignIn::Withheld);
        }
        assert_eq!(fake.count(), (1, 0));
        tokio::time::advance(KNOWN_FOR).await;
        assert!(ready(&via, CHAT).await.is_ok());
        assert_eq!(fake.count(), (2, 0));
        // Now it asks: the request says so, and the next one tries the sign-in. With one set the
        // person is not told to enter it.
        fake.set(RIGHT);
        for told in 0..3 {
            let pass = ready(&via, CHAT).await.unwrap();
            match told {
                0 => assert_eq!(pass.asked_to_sign_in(None).await, REFUSED),
                1 => assert_eq!(pass.answered(true), REFUSED),
                _ => pass.told(REFUSED),
            }
            let pass = ready(&via, CHAT).await.unwrap();
            assert!(matches!(pass.proxy().sign_in, SignIn::Basic { .. }));
            assert_eq!(fake.count(), (3 + told, 1 + told));
            put(&via, State::New, &server(CHAT), Some(Is::Free), true);
        }
        let pass = ready(&via, CHAT).await.unwrap();
        pass.told(ProxyFailure::NoBasic);
        assert_eq!(failure(&via).await, ProxyFailure::NoBasic);
    }

    /// A proxy that ends the connection after a sign-in gets it again after growing pauses, also
    /// one that was never accepted; one that is silent after 1, then every 5 minutes.
    #[tokio::test(start_paused = true)]
    async fn a_sign_in_without_a_proper_answer_waits() {
        for address in ["u:p@x", "socks5://u:p@x"] {
            for (why, pauses) in [
                (ProxyFailure::BadAnswer, [1, 5, 30, 30]),
                (ProxyFailure::NoAnswer, [1, 5, 5, 5]),
            ] {
                let (via, fake) = proxy(address, lost(why));
                for (n, minutes) in (1..).zip(pauses) {
                    assert_eq!(failure(&via).await, why);
                    after(minutes).await;
                    assert_eq!(failure(&via).await, why);
                    assert_eq!(fake.count().1, n);
                    assert_eq!(via.gate().state(), State::New);
                    tokio::time::advance(SECOND * 3).await;
                }
            }
        }
        // The same told by a connection, once for each acceptance.
        for address in ["u:p@x", "socks5://u:p@x"] {
            let (via, fake) = proxy(address, RIGHT);
            let pass = ready(&via, CHAT).await.unwrap();
            pass.told(ProxyFailure::BadAnswer);
            assert_eq!(failure(&via).await, ProxyFailure::BadAnswer);
            // It may have been the server's fault: others are not held back.
            assert!(ready(&via, "https://b.test").await.is_ok());
            tokio::time::advance(MINUTE).await;
            assert!(ready(&via, CHAT).await.is_ok());
            assert_eq!(fake.count().1, 3);
        }
    }

    /// What says nothing about the sign-in is not remembered.
    #[tokio::test(start_paused = true)]
    async fn a_proxy_that_is_not_there_is_asked_again() {
        let gone = Err(ProxyFailure::Unreachable);
        for says in [
            Says {
                bare: gone,
                ..RIGHT
            },
            Says {
                signed: gone,
                ..RIGHT
            },
        ] {
            let (via, fake) = proxy("u:p@x", says);
            for n in 1..4 {
                assert_eq!(failure(&via).await, ProxyFailure::Unreachable);
                assert_eq!(fake.count().0, n);
            }
        }
    }

    /// It ends every hold, and leaves an accepted sign-in alone.
    #[tokio::test(start_paused = true)]
    async fn a_retry_changes_only_what_is_held() {
        let (via, fake) = proxy("u:p@x", RIGHT);
        fake.about("a.test", WRONG);
        let pass = ready(&via, CHAT).await.unwrap();
        assert!(ready(&via, "https://a.test").await.is_ok());
        ready(&via, "https://a.test").await.unwrap().told(REFUSED);
        assert!(ready(&via, "https://a.test").await.is_err());
        via.retry();
        assert_eq!(via.gate().state(), State::Old);
        assert_eq!(fake.count(), (1, 1));
        assert!(ready(&via, "https://a.test").await.is_err());
        assert_eq!(fake.count(), (2, 2), "tried again at once");
        // The refusals before it do not count.
        tokio::time::advance(MINUTE).await;
        assert!(ready(&via, "https://a.test").await.is_err());
        assert_eq!(fake.count(), (3, 3));
        via.retry();

        // Now for all; and what was accepted before is no new one after it.
        for told in ["https://b.test", "https://c.test"] {
            let pass = Pass {
                server: server(told),
                url: Url::parse(told).unwrap(),
                via: Arc::clone(&via),
                ..pass
            };
            pass.told(REFUSED);
        }
        assert_eq!(via.gate().state(), HELD_BACK);
        via.retry();
        assert_eq!(via.gate().state(), State::Old);
        assert!(ready(&via, CHAT).await.is_ok());
        via.retry();
        assert_eq!(via.gate().state(), State::Fresh);
    }

    /// The configuration for an `https://` proxy reaches both questions.
    #[tokio::test(start_paused = true)]
    async fn the_proxys_tls_is_handed_on() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let of_ask = Arc::clone(&seen);
        let ask: Ask = Arc::new(move |_, _, connector| {
            let mut seen = of_ask.lock().unwrap();
            seen.push(matches!(connector, Some(Connector::Plain)));
            let answer = if seen.len() == 1 {
                Err(REFUSED.into())
            } else {
                Ok(())
            };
            async move { answer }.boxed()
        });
        let via = Via::asking(parse_address("https://u:p@x").unwrap(), ask).unwrap();
        let url = Url::parse(CHAT).unwrap();
        let pass = via.ready(&url, Some(&Connector::Plain), false).await;
        assert!(pass.is_ok());
        assert_eq!(*seen.lock().unwrap(), [true, true]);
    }

    #[tokio::test(start_paused = true)]
    async fn socks_is_asked_only_with_the_sign_in() {
        let (via, fake) = proxy("socks5://u:p@x", WRONG);
        let answers = join_all((0..4).map(|_| ready(&via, CHAT))).await;
        assert!(answers.into_iter().all(|a| a.unwrap_err() == REFUSED));
        assert_eq!(fake.count(), (0, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_sign_in_nothing_is_checked() {
        for (bare, shown) in [
            (Err(ProxyFailure::NoBasic), ProxyFailure::NoBasic),
            (Err(ASKS), ASKS),
            (Ok(()), ASKS),
            (Err(ProxyFailure::Unreachable), ASKS),
        ] {
            let (via, fake) = proxy("x", Says { bare, ..WRONG });
            let passes = join_all((0..4).map(|_| ready(&via, CHAT))).await;
            assert_eq!(fake.count(), (0, 0));
            // Which kinds it takes is asked once, by the first request that was refused.
            let failures = passes.iter().map(|p| {
                let pass = p.as_ref().unwrap();
                pass.asked_to_sign_in(None)
            });
            assert!(join_all(failures).await.iter().all(|f| *f == shown));
            assert_eq!(fake.count(), (1, 0));
            let pass = ready(&via, CHAT).await.unwrap();
            // The next one knows it, and once a minute it is asked again.
            if bare != Err(ProxyFailure::Unreachable) {
                assert_eq!(pass.asked_to_sign_in(None).await, shown);
                assert_eq!(fake.count(), (1, 0));
            }
            if shown == ProxyFailure::NoBasic {
                tokio::time::advance(FAILED_FOR).await;
                fake.set(WRONG);
                assert_eq!(pass.asked_to_sign_in(None).await, ASKS);
                // An answer that names the kinds is as good.
                assert_eq!(pass.answered(false), ProxyFailure::NoBasic);
                assert_eq!(pass.asked_to_sign_in(None).await, ProxyFailure::NoBasic);
                assert_eq!(fake.count(), (2, 0));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_that_breaks_ends_for_all() {
        let ask: Ask = Arc::new(|_, _, _| async { panic!("broken") }.boxed());
        let via = Via::asking(parse_address("u:p@x").unwrap(), ask).unwrap();
        for _ in 0..2 {
            let answers = join_all((0..3).map(|_| ready(&via, CHAT))).await;
            assert!(
                answers
                    .into_iter()
                    .all(|a| a.unwrap_err() == ProxyFailure::NoAnswer)
            );
        }
        let ask: Ask = Arc::new(|_, _, _| std::future::pending().boxed());
        let via = Via::asking(parse_address("u:p@x").unwrap(), ask).unwrap();
        let began = Instant::now();
        assert_eq!(failure(&via).await, ProxyFailure::NoAnswer);
        assert_eq!(began.elapsed(), READY_WITHIN);
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_known_of_servers_is_bounded() {
        let address = |what: &str, n| server(&format!("https://{what}{n}.test"));
        let refused = Err(REFUSED);
        let known = |via: &Via, server: &Server| via.gate().marks.contains_key(server);
        // Every kind of what is learned.
        let (via, _) = proxy("u:p@x", FREE);
        for n in 0..MAX_KNOWN + 10 {
            let mut gate = via.gate();
            gate.learn(&address("a", n), false, Is::Free, KNOWN_FOR);
            gate.answered(&via.proxy, &address("b", n), false, refused);
            assert!(gate.marks.len() <= MAX_KNOWN);
        }

        // A foreign one makes no own one go, also none that ended, whose row still counts.
        let (via, _) = proxy("u:p@x", FREE);
        for n in 0..3 {
            via.gate()
                .learn(&address("own", n), false, Is::Free, Duration::ZERO);
        }
        for n in 0..MAX_KNOWN {
            via.gate()
                .learn(&address("a", n), true, Is::Free, KNOWN_FOR);
            via.gate()
                .answered(&via.proxy, &address("b", n), true, refused);
        }
        assert_eq!(via.gate().marks.len(), MAX_KNOWN);
        assert!((0..3).all(|n| known(&via, &address("own", n))));
        assert!(!known(&via, &address("a", MAX_KNOWN - 1)));
        // One that ended makes room.
        via.gate()
            .learn(&address("a", 7), true, Is::Free, Duration::ZERO);
        via.gate()
            .learn(&address("late", 0), true, Is::Free, KNOWN_FOR);
        assert!(known(&via, &address("late", 0)) && !known(&via, &address("a", 7)));
        // An own one always finds room.
        via.gate()
            .learn(&address("own", 3), false, Is::Free, KNOWN_FOR);
        assert!((0..4).all(|n| known(&via, &address("own", n))));

        // A foreign address for which there is none is still served.
        put(&via, State::Old, &address("own", 0), None, false);
        for n in 0..MAX_KNOWN {
            via.gate()
                .learn(&address("own", n), false, Is::Free, KNOWN_FOR);
        }
        let began = Instant::now();
        let url = Url::parse("https://picture.test").unwrap();
        let pass = via.ready(&url, None, true).await.unwrap();
        assert_eq!(pass.way, Way::Bare);
        assert!(began.elapsed() < SECOND * 2);
    }

    /// Two pictures that the proxy refuses, or cuts off, every ten minutes.
    #[tokio::test(start_paused = true)]
    async fn blocked_pictures_cut_nobody_off() {
        for (address, says) in [
            ("u:p@x", WRONG),
            ("u:p@x", lost(ProxyFailure::BadAnswer)),
            ("socks5://u:p@x", WRONG),
            ("socks5://u:p@x", lost(ProxyFailure::BadAnswer)),
        ] {
            let (via, fake) = proxy(address, RIGHT);
            fake.about("a.test", says);
            fake.about("b.test", says);
            for minute in 0..120 {
                if minute % 10 == 0 {
                    for url in ["https://a.test/1.png", "https://b.test/2.png"] {
                        assert!(send(&via, &fake, url, true).await.is_err());
                    }
                }
                let chat = send(&via, &fake, CHAT, false).await;
                assert_eq!(chat, Ok(()), "{address}, minute {minute}");
                tokio::time::advance(MINUTE).await;
            }
        }
    }

    /// Servers that the proxy does not reach at the start, and a directory that is slow.
    #[tokio::test(start_paused = true)]
    async fn silence_holds_no_sign_in_back() {
        let silent = lost(ProxyFailure::NoAnswer);
        for address in ADDRESSES {
            for dead in [
                &["https://a.test"][..],
                &["https://a.test", "https://b.test"],
            ] {
                let (via, fake) = proxy(address, RIGHT);
                fake.about("a.test", silent);
                fake.about("b.test", silent);
                let all = dead.iter().map(|url| send(&via, &fake, url, false));
                for answer in join_all(all).await {
                    assert_eq!(answer, Err(ProxyFailure::NoAnswer));
                }
                assert_eq!(send(&via, &fake, CHAT, false).await, Ok(()));
                // They are back.
                fake.about("a.test", RIGHT);
                fake.about("b.test", RIGHT);
                tokio::time::advance(MINUTE).await;
                for url in dead {
                    assert_eq!(send(&via, &fake, url, false).await, Ok(()));
                }
            }

            // Nobody gets an answer at first.
            let (via, fake) = proxy(address, silent);
            let both = ["https://a.test", CHAT];
            for answer in join_all(both.map(|url| send(&via, &fake, url, false))).await {
                assert_eq!(answer, Err(ProxyFailure::NoAnswer));
            }
            fake.set(RIGHT);
            assert_eq!(send(&via, &fake, "https://c.test", false).await, Ok(()));
            tokio::time::advance(MINUTE).await;
            for url in both {
                assert_eq!(send(&via, &fake, url, false).await, Ok(()));
            }
        }
    }

    /// Five workspaces come back in the morning with a password that was changed in the evening;
    /// the monotonic clock stood still meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_password_changed_overnight_is_tried_twice() {
        for (address, most) in [("u:p@x", 2), ("socks5://u:p@x", 1)] {
            let (via, fake) = proxy(address, RIGHT);
            let servers = (0..5).map(|n| format!("wss://s{n}.test"));
            let servers = servers.collect::<Vec<_>>();
            for url in &servers {
                assert_eq!(send(&via, &fake, url, false).await, Ok(()));
            }
            fake.set(WRONG);
            fake.asked.lock().unwrap().clear();
            tokio::time::advance(MINUTE).await;
            AHEAD.set(AHEAD.get() + MINUTE * 600);
            let four = servers.iter().flat_map(|url| [url; 4]);
            let all = join_all(four.map(|url| send(&via, &fake, url, false))).await;
            assert!(all.iter().all(|a| *a == Err(REFUSED)));
            assert_eq!(fake.count().1, most, "{address}");
            assert_eq!(via.gate().state(), HELD_BACK);
            // Nor does the hold outlast the next night.
            AHEAD.set(AHEAD.get() + MINUTE);
            fake.set(RIGHT);
            assert_eq!(send(&via, &fake, &servers[4], false).await, Ok(()));
        }
    }

    /// A wall clock that was set back leaves the time to the other one.
    #[tokio::test(start_paused = true)]
    async fn a_clock_set_back_makes_nothing_longer() {
        AHEAD.set(MINUTE * 600);
        let (via, fake) = proxy("u:p@x", RIGHT);
        assert!(ready(&via, CHAT).await.is_ok());
        fake.set(WRONG);
        for url in ["https://a.test", "https://b.test"] {
            assert_eq!(send(&via, &fake, url, false).await, Err(REFUSED));
        }
        assert_eq!(via.gate().state(), HELD_BACK);
        AHEAD.set(Duration::ZERO);
        assert_eq!(via.gate().state(), HELD_BACK);
        after(1).await;
        assert_eq!(via.gate().state(), HELD_BACK);
        tokio::time::advance(SECOND * 3).await;
        assert_eq!(via.gate().state(), State::New);
        fake.set(RIGHT);
        assert!(ready(&via, CHAT).await.is_ok());
        assert_eq!(via.gate().state(), State::Fresh);
        tokio::time::advance(KNOWN_FOR).await;
        assert_eq!(via.gate().state(), State::Old);
    }

    /// What was refused before the sign-in was accepted for the first time is asked again.
    #[tokio::test(start_paused = true)]
    async fn the_first_acceptance_ends_the_refusals_before_it() {
        let (via, fake) = proxy("u:p@x", WRONG);
        assert_eq!(send(&via, &fake, CHAT, false).await, Err(REFUSED));
        fake.set(RIGHT);
        assert_eq!(send(&via, &fake, "https://b.test", false).await, Ok(()));
        assert_eq!(send(&via, &fake, CHAT, false).await, Ok(()));
        // Not a later one: that is the server's own refusal.
        fake.about("a.test", WRONG);
        assert_eq!(
            send(&via, &fake, "https://a.test", false).await,
            Err(REFUSED)
        );
        assert_eq!(via.gate().state(), State::Old);
        assert_eq!(send(&via, &fake, CHAT, false).await, Ok(()));
        let sent = fake.signed("a.test");
        assert_eq!(
            send(&via, &fake, "https://a.test", false).await,
            Err(REFUSED)
        );
        assert_eq!(fake.signed("a.test"), sent);
    }

    /// An `http` server that a picture comes from says 407 itself, and names NTLM.
    #[tokio::test(start_paused = true)]
    async fn a_foreign_http_server_speaks_for_itself() {
        for address in ADDRESSES {
            let (via, fake) = proxy(address, RIGHT);
            assert_eq!(send(&via, &fake, CHAT, false).await, Ok(()));
            let under_way = ready(&via, CHAT).await.unwrap();
            let failures = [ProxyFailure::NoBasic, REFUSED, ProxyFailure::BadAnswer];
            for (n, failure) in failures.into_iter().enumerate() {
                for host in ["evil", "worse"] {
                    let url = Url::parse(&format!("http://{host}{n}.test")).unwrap();
                    let pass = via.ready(&url, None, true).await.unwrap();
                    assert!(matches!(pass.way, Way::Signed(_)));
                    pass.told(failure);
                    assert_eq!(via.ready(&url, None, true).await.unwrap_err(), failure);
                    assert_eq!(via.gate().state(), State::Fresh);
                }
            }
            let url = Url::parse(CHAT).unwrap();
            assert_eq!(via.address(&url).username(), "u");
            // The request under way still counts for what it is.
            under_way.told(ProxyFailure::BadAnswer);
            assert_eq!(via.gate().state(), State::Old);
        }
    }

    /// An own and a foreign request share a question, which is the own one's; the state changes
    /// before the sign-in goes out.
    #[tokio::test(start_paused = true)]
    async fn a_foreign_question_fails_nobody() {
        let wiki = Url::parse("http://wiki.test").unwrap();
        let (via, fake) = proxy("u:p@x", RIGHT);
        let ended = Some(Is::Refused(REFUSED));
        put(
            &via,
            State::Fresh,
            &server("http://wiki.test"),
            ended,
            false,
        );
        let later = async {
            tokio::time::sleep(SECOND / 2).await;
            via.gate().fresh = None;
            ready(&via, wiki.as_str()).await
        };
        let (foreign, own) = tokio::join!(via.ready(&wiki, None, true), later);
        assert_eq!(foreign.unwrap().way, Way::Signed(2));
        assert_eq!(own.unwrap().way, Way::Signed(2));
        assert_eq!(fake.count(), (1, 1));

        // It is its turn after two others were refused.
        let (via, fake) = proxy("u:p@x", WRONG);
        put(&via, State::Old, &server(CHAT), None, false);
        let picture = Url::parse("https://picture.test").unwrap();
        let foreign = async {
            tokio::time::sleep(SECOND / 2).await;
            via.ready(&picture, None, true).await
        };
        let own = ["https://a.test", "https://b.test"].map(|url| ready(&via, url));
        let (_, foreign) = tokio::join!(join_all(own), foreign);
        assert_eq!(foreign.unwrap().way, Way::Bare);
        assert_eq!(fake.signed("picture.test"), 0);
    }

    /// While it is held for all, what other requests under way are told makes the time no longer;
    /// and a sign-in that is taken after all ends it.
    #[tokio::test(start_paused = true)]
    async fn a_hold_is_one() {
        let (via, fake) = proxy("u:p@x", RIGHT);
        let mut passes = Vec::new();
        for n in 0..4 {
            passes.push(ready(&via, &format!("https://s{n}.test")).await.unwrap());
        }
        // The wall clock goes on a little meanwhile.
        let seconds = |t: Term| t.left().as_millis().div_ceil(1000);
        let hold = || {
            via.gate()
                .hold
                .map(|(why, t)| (why, t.refusals, seconds(t)))
        };
        // What closed the connection is not what led to it.
        passes[0].told(ProxyFailure::BadAnswer);
        passes[1].told(ProxyFailure::NoBasic);
        assert_eq!(hold(), None);
        passes[2].told(REFUSED);
        assert_eq!(hold(), Some((REFUSED, 1, 60)));
        tokio::time::advance(SECOND * 20).await;
        passes[3].told(ProxyFailure::NoBasic);
        assert_eq!(hold(), Some((REFUSED, 1, 40)));
        assert_eq!(failure(&via).await, REFUSED);

        // A question that was asked before.
        via.gate()
            .answered(&via.proxy, &server(CHAT), false, Ok(()));
        assert_eq!(via.gate().state(), State::Fresh);
        assert_eq!(hold(), None);
        assert!(ready(&via, "https://t.test").await.is_ok());
        assert_eq!(fake.count(), (2, 1));
    }

    /// The word on a way without the sign-in ends that way, and nothing that was learned since.
    #[tokio::test(start_paused = true)]
    async fn only_the_free_way_ends_with_a_407() {
        for (since, ends) in [
            (Is::Free, true),
            (Is::Refused(REFUSED), false),
            (Is::Failed(ProxyFailure::NoAnswer), false),
        ] {
            let (via, _) = proxy("u:p@x", FREE);
            let pass = ready(&via, CHAT).await.unwrap();
            via.gate().learn(&server(CHAT), false, since, MINUTE);
            pass.told(REFUSED);
            assert_eq!(via.gate().marks.is_empty(), ends);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_address_for_reqwest() {
        let (via, _) = proxy("socks5://a%3Ab:p%2541w%20%22%C3%BC@x:9", RIGHT);
        let address = || via.address(&Url::parse(CHAT).unwrap());
        assert_eq!(address().as_str(), "socks5h://x:9");
        let pass = ready(&via, CHAT).await.unwrap();
        assert_eq!(
            address().as_str(),
            "socks5h://a%3Ab:p%2541w%20%22%C3%BC@x:9"
        );
        pass.told(REFUSED);
        assert_eq!(address().as_str(), "socks5h://x:9");
        assert_eq!(via.to_string(), "socks5://x:9");
    }

    /// A mark's place in its rows: refusals, silences and the minutes it lasts.
    fn row(via: &Via, url: &str) -> (u32, u32, u64) {
        let gate = via.gate();
        let term = gate.marks[&server(url)].term;
        (term.refusals, term.silences, term.span.as_secs() / 60)
    }

    /// What is learned in between keeps the rows of refusals and silences, and half an hour
    /// without one ends them; a refusal ends that of the silences.
    #[tokio::test(start_paused = true)]
    async fn a_row_goes_on_until_half_an_hour_has_passed() {
        let (via, _) = proxy("u:p@x", RIGHT);
        put(&via, State::Old, &server(CHAT), None, false);
        let a = "https://a.test";
        let told = |answer| via.gate().answered(&via.proxy, &server(a), false, answer);
        let (refused, silent) = (Err(REFUSED), Err(ProxyFailure::NoAnswer));
        told(refused);
        assert_eq!(row(&via, a), (1, 0, 1));
        told(silent);
        assert_eq!(row(&via, a), (1, 1, 1));
        via.gate().learn(&server(a), false, Is::Asks, KNOWN_FOR);
        told(silent);
        assert_eq!(row(&via, a), (1, 2, 5));
        via.gate().learn(&server(a), false, Is::Free, KNOWN_FOR);
        told(refused);
        assert_eq!(row(&via, a), (2, 0, 5));
        // Its five minutes, and nearly thirty more.
        tokio::time::advance(MINUTE * 35 - SECOND).await;
        told(refused);
        assert_eq!(row(&via, a), (3, 0, 30));
        tokio::time::advance(MINUTE * 60).await;
        told(refused);
        assert_eq!(row(&via, a), (1, 0, 1));
        told(silent);
        tokio::time::advance(MINUTE * 31).await;
        told(silent);
        assert_eq!(row(&via, a), (1, 1, 1));

        // The hold's own row.
        via.retry();
        let hold = || via.gate().hold.map(|(_, t)| (t.refusals, t.span.as_secs()));
        let both = || {
            for url in [a, "https://b.test"] {
                let refused = Err(REFUSED);
                via.gate()
                    .answered(&via.proxy, &server(url), false, refused);
            }
        };
        both();
        assert_eq!(hold(), Some((1, 60)));
        tokio::time::advance(MINUTE * 2).await;
        both();
        assert_eq!(hold(), Some((2, 300)));
        tokio::time::advance(MINUTE * 35).await;
        both();
        assert_eq!(hold(), Some((1, 60)));
    }

    /// An acceptance on the way to any server ends the row of the silent ones, and makes a pause
    /// that has begun no longer than a minute.
    #[tokio::test(start_paused = true)]
    async fn an_acceptance_elsewhere_ends_the_row_of_silences() {
        let silent = lost(ProxyFailure::NoAnswer);
        let (via, fake) = proxy("u:p@x", RIGHT);
        fake.about("dead.test", silent);
        put(&via, State::Old, &server(CHAT), None, false);
        let dead = "https://dead.test";
        for (n, minutes) in [(1, 1), (2, 5)] {
            assert!(ready(&via, dead).await.is_err());
            assert_eq!(row(&via, dead), (0, n, minutes));
            if n == 1 {
                tokio::time::advance(MINUTE).await;
            }
        }
        assert!(ready(&via, CHAT).await.is_ok());
        assert_eq!(row(&via, dead), (0, 0, 1));
        let sent = fake.signed("dead.test");
        assert!(ready(&via, dead).await.is_err());
        assert_eq!(fake.signed("dead.test"), sent, "the mark itself stays");
        tokio::time::advance(MINUTE).await;
        assert!(ready(&via, dead).await.is_err());
        assert_eq!(fake.signed("dead.test"), sent + 1);
        assert_eq!(row(&via, dead), (0, 1, 1));
    }

    /// An own request joins a picture's question: what comes of it counts as the own one's.
    #[tokio::test(start_paused = true)]
    async fn a_question_an_own_request_waits_for_is_an_own_one() {
        for says in [WRONG, NO_BASIC, FREE] {
            // Without the sign-in it is asked in the first second, with it in the next.
            for joins_after in [500, 1500] {
                let (via, _) = proxy("u:p@x", says);
                put(&via, State::Old, &server(CHAT), None, false);
                let url = Url::parse("https://a.test").unwrap();
                let own = async {
                    tokio::time::sleep(Duration::from_millis(joins_after)).await;
                    ready(&via, "https://a.test").await
                };
                let _ = tokio::join!(via.ready(&url, None, true), own);
                let gate = via.gate();
                let refused = says.bare == Err(REFUSED);
                assert_eq!(gate.refused_own.len(), usize::from(refused));
                if refused || joins_after == 500 {
                    assert!(gate.marks[&server("https://a.test")].own);
                }
                drop(gate);
                // A foreign address that teaches the same afterwards changes nothing in that.
                let at = server("https://a.test");
                let was = via.gate().marks[&at].own;
                via.gate().learn(&at, true, Is::Asks, KNOWN_FOR);
                assert_eq!(via.gate().marks[&at].own, was);
            }
        }
    }

    /// The way of a request that is sent now, also to a server that a redirect led to: signed only
    /// while the sign-in is fresh, and then also where a mark has ended.
    #[tokio::test(start_paused = true)]
    async fn what_a_request_leaves_with() {
        let url = Url::parse("https://two.test").unwrap();
        let two = server("https://two.test");
        let refused = Some(Is::Refused(REFUSED));
        for state in STATES {
            for (is, lasts, bare) in [
                (None, false, false),
                (refused, false, false),
                (refused, true, true),
                (Some(Is::Asks), true, false),
            ] {
                let (via, _) = proxy("u:p@x", RIGHT);
                put(&via, state, &two, is, lasts);
                let (address, way) = via.leave(&url);
                let signed = state == State::Fresh && !bare;
                assert_eq!(way, if signed { Way::Signed(1) } else { Way::Bare });
                assert_eq!(address.username(), if signed { "u" } else { "" });
                // It is refused there: once more where the mark had ended, and once for all who
                // were sent before.
                for _ in 0..2 {
                    let pass = Pass::gone(&via, &url, Some(way), false, true);
                    assert_eq!(pass.answered(true), REFUSED);
                    assert_eq!(pass.left_out(), !signed);
                }
                let gate = via.gate();
                let mark = gate.marks.get(&two).map(|m| (m.is, m.term.lasts()));
                let want = if signed {
                    Some((Is::Refused(REFUSED), true))
                } else {
                    is.map(|is| (is, lasts))
                };
                assert_eq!(mark, want, "{state:?} {is:?} {lasts}");
                assert_eq!(gate.refused_own.len(), usize::from(signed));
            }
            let (via, _) = proxy("x", RIGHT);
            assert_eq!(via.leave(&url).1, Way::Unsigned);
        }
    }

    /// What became of a request is judged by how it went, not by what is known after the answer.
    #[tokio::test(start_paused = true)]
    async fn a_request_is_judged_as_it_was_sent() {
        let url = Url::parse("https://two.test").unwrap();
        let other = server("https://other.test");
        for moved in [false, true] {
            // Sent with it; meanwhile another server refused it.
            let (via, _) = proxy("u:p@x", RIGHT);
            put(&via, State::Fresh, &other, None, false);
            let (_, way) = via.leave(&url);
            via.gate().answered(&via.proxy, &other, true, Err(REFUSED));
            let pass = Pass::gone(&via, &url, Some(way), false, moved);
            assert_eq!((pass.answered(true), pass.left_out()), (REFUSED, false));
            assert!(via.gate().refused_own.contains(&server("https://two.test")));

            // Sent without it; meanwhile it was accepted.
            let (via, _) = proxy("u:p@x", RIGHT);
            put(&via, State::Old, &other, None, false);
            let (_, way) = via.leave(&url);
            via.gate().answered(&via.proxy, &other, false, Ok(()));
            let pass = Pass::gone(&via, &url, Some(way), false, moved);
            pass.told(REFUSED);
            assert!(pass.left_out());
            assert_eq!(via.gate().state(), State::Fresh);
            assert!(via.gate().refused_own.is_empty());
        }
        // A picture's goes without it as it should; one the proxy lets pass does, until it is
        // sent on.
        let (via, _) = proxy("u:p@x", FREE);
        for (way, foreign, moved, left_out) in [
            (Way::Bare, true, false, false),
            (Way::Bare, true, true, true),
            (Way::Free, false, false, false),
            (Way::Free, false, true, true),
        ] {
            let pass = Pass::gone(&via, &url, Some(way), foreign, moved);
            assert_eq!(pass.left_out(), left_out, "{way:?} {foreign} {moved}");
        }
    }

    /// After a 407 to a request without the sign-in the next one goes with it, and the failure is
    /// one that passes unless the sign-in is refused; whoever waits does so for the given time.
    #[tokio::test(start_paused = true)]
    async fn a_request_that_left_the_sign_in_out_asks_for_the_next() {
        let url = Url::parse("https://two.test").unwrap();
        let bad = ProxyFailure::BadAnswer;
        for (says, within, failure, took) in [
            (RIGHT, 30, bad, 2),
            (RIGHT, 1, bad, 1),
            (RIGHT, 0, bad, 0),
            (WRONG, 30, REFUSED, 2),
            (NO_BASIC, 30, ProxyFailure::NoBasic, 1),
            (lost(ProxyFailure::NoAnswer), 30, ProxyFailure::NoAnswer, 16),
            (lost(ProxyFailure::NoAnswer), 4, bad, 4),
        ] {
            let (via, _) = proxy("u:p@x", says);
            let pass = Pass::gone(&via, &url, Some(via.leave(&url).1), false, true);
            let began = Instant::now();
            let next = pass.ask_for_the_next(&Connector::Plain, SECOND * within);
            assert_eq!(next.await, failure);
            assert_eq!(began.elapsed().as_secs(), took);
            // The question goes on by itself.
            tokio::time::sleep(SECOND * 20).await;
            assert_eq!(
                via.leave(&url).1 == Way::Signed(1),
                says.signed.is_ok() && says.bare == Err(REFUSED)
            );
        }
    }

    /// Where reqwest never sends it on, nobody is asked.
    #[tokio::test(start_paused = true)]
    async fn a_redirect_without_a_tunnel_asks_nobody() {
        let url = Url::parse("http://two.test").unwrap();
        for (address, asked) in [("u:p@x", (0, 0)), ("socks5://u:p@x", (0, 1))] {
            let (via, fake) = proxy(address, RIGHT);
            let pass = Pass::gone(&via, &url, Some(Way::Bare), false, true);
            let next = pass.ask_for_the_next(&Connector::Plain, READY_WITHIN);
            assert_eq!(next.await, ProxyFailure::BadAnswer);
            assert_eq!(fake.count(), asked, "{address}");
        }
    }

    /// A proxy that ends a connection before it got the sign-in has said nothing about it.
    #[tokio::test(start_paused = true)]
    async fn a_sign_in_that_was_not_sent_changes_nothing() {
        for unsent in [true, false] {
            for failure in [ProxyFailure::BadAnswer, ProxyFailure::NoAnswer] {
                let ask: Ask =
                    Arc::new(move |_, _, _| async move { Err(Ended { failure, unsent }) }.boxed());
                let via = Via::asking(parse_address("socks5://u:p@x").unwrap(), ask).unwrap();
                assert_eq!(ready(&via, CHAT).await.unwrap_err(), failure);
                assert_eq!(via.gate().marks.is_empty(), unsent);
            }
        }
    }
}
