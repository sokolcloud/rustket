//! Tells a session's runner that its connection is likely dead before the
//! heartbeat finds out (up to 40 s): the machine slept, or the system now
//! reaches the server from another local address (another Wi-Fi, a dock, a
//! VPN), or the settings now lead another way (another proxy, or none). What
//! the runner does then is in [`super::runner`].
//!
//! Every [`TICK`] a [`Watcher`] asks its [`Senses`]. Neither question sends
//! anything. A step of the wall clock is no sleep: it is never read.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Once;
use std::time::Duration;

use rocketchat::session::Link;
use socket2::{Domain, Socket, Type};
use tokio::time::Instant;

/// How often the senses are asked.
pub const TICK: Duration = Duration::from_secs(5);
/// The least time between two signals; one inside it is given at its end.
pub const MIN_INTERVAL: Duration = Duration::from_secs(10);
/// The most a changed address waits while the connection is up, after
/// reconnects that went out from the old address again (see `Watcher::pause`).
const MAX_PAUSE: Duration = Duration::from_secs(300);
/// Ticks running on which another address must be seen: an interface that
/// comes up shows addresses that do not last.
const SETTLED_TICKS: u32 = 2;
/// Less sleep than this is the time between two readings of the clocks.
pub const MIN_SLEEP: Duration = Duration::from_secs(1);
/// Where no clock tells sleep: a tick this late means the machine slept. A
/// busy machine delays a timer by less.
const LATE_TICK: Duration = Duration::from_secs(15);

/// How long the machine slept since the last call. The argument is how late
/// the tick is.
pub type SleepSense = Box<dyn FnMut(Duration) -> Duration + Send>;
/// Answers as [`local_address`].
pub type NetworkSense = Box<dyn FnMut(Option<SocketAddr>, Option<IpAddr>) -> Option<IpAddr> + Send>;

/// What a [`Watcher`] asks the system; tests give their own.
pub struct Senses {
    pub slept: SleepSense,
    pub local: NetworkSense,
}

impl Senses {
    /// The senses of this machine.
    pub fn system() -> Self {
        let origin = std::time::Instant::now();
        Self {
            slept: slept_since(move || total_sleep(origin)),
            local: Box::new(local_address),
        }
    }
}

/// The sense of sleep from a reading of [`total_sleep`].
fn slept_since(mut total: impl FnMut() -> Option<Duration> + Send + 'static) -> SleepSense {
    let mut last = total();
    Box::new(move |late| {
        let now = total();
        match (std::mem::replace(&mut last, now), now) {
            (Some(before), Some(now)) => now.saturating_sub(before),
            _ if late >= LATE_TICK => late,
            _ => Duration::ZERO,
        }
    })
}

impl std::fmt::Debug for Senses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Senses").finish_non_exhaustive()
    }
}

/// How long the machine has slept, counted from a fixed point: the clock that
/// counts sleep minus the one that stands still in it. `None` where the
/// system gives no such pair (Windows: `Instant` counts sleep, so a tick after
/// it is late; the clock that does not is read only with `unsafe`).
#[cfg(target_os = "linux")]
fn total_sleep(_origin: std::time::Instant) -> Option<Duration> {
    let all = clock(rustix::time::ClockId::Boottime)?;
    let awake = clock(rustix::time::ClockId::Monotonic)?;
    Some(all.saturating_sub(awake))
}

/// See the Linux one: here `CLOCK_MONOTONIC` counts sleep and `Instant`
/// (`CLOCK_UPTIME_RAW`) does not.
#[cfg(target_os = "macos")]
fn total_sleep(origin: std::time::Instant) -> Option<Duration> {
    let all = clock(rustix::time::ClockId::Monotonic)?;
    Some(all.saturating_sub(origin.elapsed()))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn total_sleep(_origin: std::time::Instant) -> Option<Duration> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn clock(id: rustix::time::ClockId) -> Option<Duration> {
    Duration::try_from(rustix::time::clock_gettime(id)).ok()
}

/// The address of this machine from which the system would reach `peer` now;
/// without a `peer`, or when it cannot be reached, any far address. `None`:
/// no network. A connected UDP socket tells it and no packet is sent.
///
/// `own` is the address in use. IPv6 gives a machine a new address of the
/// same network from time to time while the old one goes on working: then the
/// answer is `own`.
pub fn local_address(peer: Option<SocketAddr>, own: Option<IpAddr>) -> Option<IpAddr> {
    // Of the ranges for documentation: only the default route leads there.
    const FAR: [IpAddr; 2] = [
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
        IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
    ];
    let found = peer
        .into_iter()
        .chain(FAR.map(|ip| SocketAddr::new(ip, 443)))
        .find_map(|to| {
            address_towards(to)
                .inspect_err(|e| {
                    static REFUSED: Once = Once::new();
                    if e.kind() == ErrorKind::PermissionDenied {
                        REFUSED.call_once(
                            || tracing::debug!(error = %e, "the system refuses the network probe"),
                        );
                    }
                })
                .ok()
        })?;
    match own {
        Some(own) if same_network(own, found) && still_here(own) => Some(own),
        _ => Some(found),
    }
}

/// Whether this machine still has the address. Any other refusal (a sandbox
/// allows no bind) does not say that it is gone.
fn still_here(own: IpAddr) -> bool {
    !matches!(UdpSocket::bind((own, 0)), Err(e) if e.kind() == ErrorKind::AddrNotAvailable)
}

/// Never binds: the sandbox of the Mac App Store build allows a client only to
/// connect, and that alone gives the socket its address.
fn address_towards(peer: SocketAddr) -> std::io::Result<IpAddr> {
    let socket = Socket::new(Domain::for_address(peer), Type::DGRAM, None)?;
    socket.connect(&peer.into())?;
    Ok(UdpSocket::from(socket).local_addr()?.ip())
}

/// Two IPv6 addresses of one /64.
fn same_network(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V6(a), IpAddr::V6(b)) => a.segments()[..4] == b.segments()[..4],
        _ => false,
    }
}

/// The realtime connection as the runner sees it at a tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Watched {
    /// The addresses of the last connection; none before the first.
    pub link: Option<Link>,
    /// Whether it is up, as far as the client knows.
    pub connected: bool,
    /// The way a new one would go ([`rocketchat::TlsContext::way_of`]).
    pub route: u64,
}

/// Why a [`Watcher`] gave a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Slept,
    NetworkChanged,
    /// Another proxy, another sign-in for it, or none.
    ProxyChanged,
}

/// Turns what the [`Senses`] say into signals.
#[derive(Debug)]
pub struct Watcher {
    senses: Senses,
    next: Instant,
    link: Option<Link>,
    /// The way in use, or the last one signalled. `None`: not asked yet.
    route: Option<u64>,
    /// The local address in use; `Some(None)`: no network. `None`: not
    /// asked yet.
    base: Option<Option<IpAddr>>,
    /// Another answer than `base`, and on how many ticks running.
    other: Option<(Option<IpAddr>, u32)>,
    /// The address of the last change signalled. When the connection made
    /// after it still leaves from another one, the system routes the probe
    /// apart from it: no reason to reconnect again and again.
    signalled: Option<IpAddr>,
    /// The local address of a connection that was up when a change of network
    /// was signalled, until the next connection shows where it leaves from.
    left: Option<IpAddr>,
    /// How long after a signal a changed address waits while the connection
    /// is up. It doubles with every such reconnect that left from the same
    /// address again: the probe's answers change, the connection's way does not.
    pause: Duration,
    last: Option<Instant>,
    due: Option<Signal>,
}

impl Watcher {
    pub fn new(senses: Senses) -> Self {
        Self {
            senses,
            next: Instant::now(),
            link: None,
            route: None,
            base: None,
            other: None,
            signalled: None,
            left: None,
            pause: Duration::ZERO,
            last: None,
            due: None,
        }
    }

    /// Waits for the next signal. Dropping the future loses nothing. `now`
    /// tells the state of the connection at a tick.
    pub async fn signal(&mut self, now: impl Fn() -> Watched) -> Signal {
        // Not asked for a while: that is no late tick.
        self.next = self.next.max(Instant::now());
        loop {
            let free = self.last.map_or(self.next, |last| last + MIN_INTERVAL);
            let wake = match self.due {
                Some(_) => self.next.min(free),
                None => self.next,
            };
            tokio::time::sleep_until(wake).await;
            let at = Instant::now();
            let watched = now();
            self.follow(watched.link);
            if at >= self.next {
                let late = at - self.next;
                self.next = at + TICK;
                self.tick(late, watched);
            }
            if let Some(signal) = self.due
                && self.last.is_none_or(|last| at >= last + MIN_INTERVAL)
            {
                self.due = None;
                self.last = Some(at);
                // The reconnect goes out from the address seen now.
                if let Some((seen, _)) = self.other.take() {
                    self.base = Some(seen);
                    self.signalled = seen;
                }
                self.left = self
                    .outward()
                    .filter(|_| signal == Signal::NetworkChanged && watched.connected)
                    .map(|l| l.local.ip());
                return signal;
            }
        }
    }

    /// Takes note of a new connection. It was made after what is due, which
    /// is thereby done.
    fn follow(&mut self, link: Option<Link>) {
        let Some(link) = link.filter(|_| self.link != link) else {
            return;
        };
        let own = link.local.ip();
        let left = self.left.take();
        let old = self.link.replace(link);
        self.route = Some(link.route);
        if self.due.take() == Some(Signal::NetworkChanged) {
            // Never given, so it has not been tried.
            self.signalled = None;
        }
        if leads_out(&link).is_none() {
            // Where the proxy goes from here is what the default route says.
            if old.as_ref().and_then(leads_out).is_some() {
                self.base = None;
                self.other = None;
            }
            return;
        }
        if left == Some(own) {
            self.pause = (self.pause * 2).clamp(MIN_INTERVAL * 2, MAX_PAUSE);
        } else if old.is_some_and(|old| old.local.ip() != own) {
            self.pause = Duration::ZERO;
        }
        self.base = Some(Some(own));
        self.other = None;
    }

    /// The connection, when its addresses tell where this machine is.
    fn outward(&self) -> Option<Link> {
        self.link.as_ref().and_then(leads_out)
    }

    fn tick(&mut self, late: Duration, watched: Watched) {
        let slept = (self.senses.slept)(late);
        if slept >= MIN_SLEEP {
            // The interval passed while the machine slept.
            if slept >= MIN_INTERVAL {
                self.last = None;
            }
            self.due = Some(Signal::Slept);
        }
        if self.moved(watched) && self.due != Some(Signal::Slept) {
            self.due = Some(Signal::NetworkChanged);
        }
        // One signal for a change, whether or not a connection comes about.
        if *self.route.get_or_insert(watched.route) != watched.route {
            self.route = Some(watched.route);
            self.due.get_or_insert(Signal::ProxyChanged);
        }
    }

    /// Whether the system settled on another address than the one in use.
    fn moved(&mut self, watched: Watched) -> bool {
        let own = self.base.flatten();
        let peer = self.outward().map(|l| l.peer);
        let seen = (self.senses.local)(peer, own);
        let base = *self.base.get_or_insert(seen);
        if seen == base {
            self.other = None;
            if self.outward().map(|l| l.local.ip()) == seen {
                self.signalled = None;
            }
            return false;
        }
        // Without any network there is nothing to connect over, and the same
        // address may come back to a connection that is still up.
        if seen.is_none() && watched.connected {
            self.other = None;
            return false;
        }
        let ticks = match self.other {
            Some((other, ticks)) if other == seen => ticks + 1,
            _ => 1,
        };
        self.other = Some((seen, ticks));
        let paused = watched.connected
            && self
                .last
                .is_some_and(|last| Instant::now() < last + self.pause);
        if ticks < SETTLED_TICKS || paused || (seen.is_some() && seen == self.signalled) {
            return false;
        }
        self.base = Some(seen);
        self.other = None;
        self.signalled = seen;
        seen.is_some()
    }
}

/// `link`, unless it goes to a proxy on this machine.
fn leads_out(link: &Link) -> Option<Link> {
    (link.route == 0 || !link.peer.ip().to_canonical().is_loopback()).then_some(*link)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const HOME: &str = "192.168.1.7";
    const PHONE: &str = "172.20.10.2";

    /// A machine whose sleep and network the test sets.
    #[derive(Clone, Default)]
    pub(crate) struct Machine(Arc<Mutex<(Duration, Option<IpAddr>)>>);

    impl Machine {
        pub(crate) fn at(address: &str) -> Self {
            let m = Self::default();
            m.moves(Some(address));
            m
        }

        pub(crate) fn sleeps(&self, secs: u64) {
            self.0.lock().unwrap().0 += Duration::from_secs(secs);
        }

        pub(crate) fn moves(&self, address: Option<&str>) {
            self.0.lock().unwrap().1 = address.map(|a| a.parse().unwrap());
        }

        /// Senses without a clock that tells sleep, as on Windows.
        pub(crate) fn senses_without_clocks(&self) -> Senses {
            Senses {
                slept: slept_since(|| None),
                ..self.senses()
            }
        }

        pub(crate) fn senses(&self) -> Senses {
            let (clock, network) = (self.0.clone(), self.0.clone());
            Senses {
                slept: Box::new(move |_| std::mem::take(&mut clock.lock().unwrap().0)),
                local: Box::new(move |_, _| network.lock().unwrap().1),
            }
        }
    }

    fn link(local: &str, port: u16) -> Link {
        Link {
            local: SocketAddr::new(local.parse().unwrap(), port),
            peer: "203.0.113.5:443".parse().unwrap(),
            route: 0,
        }
    }

    fn up(local: &str, port: u16) -> Watched {
        Watched {
            link: Some(link(local, port)),
            connected: true,
            route: 0,
        }
    }

    fn down(local: &str, port: u16) -> Watched {
        Watched {
            connected: false,
            ..up(local, port)
        }
    }

    /// The signal of the next `secs` seconds with the second it came at.
    async fn within(w: &mut Watcher, secs: u64, watched: Watched) -> Option<(Signal, u64)> {
        let t0 = Instant::now();
        tokio::time::timeout(Duration::from_secs(secs), w.signal(|| watched))
            .await
            .ok()
            .map(|s| (s, t0.elapsed().as_secs()))
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_happens_nothing_is_said() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 3600, up(HOME, 1)).await, None);
        assert_eq!(within(&mut w, 3600, Watched::default()).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_is_told_at_the_next_tick_and_at_most_every_ten_seconds() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 12, up(HOME, 1)).await, None);
        machine.sleeps(3);
        // Asked at 0, 5, 10 and 15 s; now is 12 s.
        let slept = Some((Signal::Slept, 3));
        assert_eq!(within(&mut w, 5, up(HOME, 1)).await, slept);
        // Again at once: at the end of the interval, once.
        machine.sleeps(3);
        let deferred = Some((Signal::Slept, 10));
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, deferred);
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        // The interval passed in a long sleep.
        machine.sleeps(3);
        assert!(within(&mut w, 6, up(HOME, 1)).await.is_some());
        machine.sleeps(3600);
        let after = within(&mut w, 6, up(HOME, 1)).await.unwrap();
        assert!(after.1 <= 5, "{after:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn another_address_counts_when_seen_twice() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 7, up(HOME, 1)).await, None);
        // Seen by the tick that comes at once, gone at the one after it.
        machine.moves(Some(PHONE));
        assert_eq!(within(&mut w, 3, up(HOME, 1)).await, None);
        machine.moves(Some(HOME));
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        machine.moves(Some(PHONE));
        let (signal, after) = within(&mut w, 60, up(HOME, 1)).await.unwrap();
        assert_eq!(signal, Signal::NetworkChanged);
        assert!((5..=10).contains(&after), "{after}");
        // Once; the connection made over it is at rest.
        assert_eq!(within(&mut w, 60, up(PHONE, 2)).await, None);
        // And back.
        machine.moves(Some(HOME));
        assert!(within(&mut w, 11, up(PHONE, 2)).await.is_some());
    }

    /// A network that comes and goes gives one signal in 10 s at most.
    #[tokio::test(start_paused = true)]
    async fn a_flapping_network_is_bounded() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        let mut at = Vec::new();
        let t0 = Instant::now();
        for turn in 0..40 {
            machine.moves(Some(if turn % 2 == 0 { PHONE } else { HOME }));
            let end = Instant::now() + Duration::from_secs(12);
            while tokio::time::timeout_at(end, w.signal(Watched::default))
                .await
                .is_ok()
            {
                at.push(t0.elapsed().as_secs());
            }
        }
        assert!(at.len() > 10, "{at:?}");
        assert!(at.windows(2).all(|p| p[1] - p[0] >= 10), "{at:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_gap_is_told_at_its_end_and_only_when_the_connection_was_lost() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 7, up(HOME, 1)).await, None);
        machine.moves(None);
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        machine.moves(Some(HOME));
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        machine.moves(None);
        assert_eq!(within(&mut w, 60, down(HOME, 1)).await, None);
        machine.moves(Some(HOME));
        let back = within(&mut w, 60, down(HOME, 1)).await.unwrap();
        assert_eq!(back.0, Signal::NetworkChanged);
        assert!(back.1 <= 10, "{back:?}");
        // The same without a connection: a start that waits.
        let machine = Machine::default();
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 60, Watched::default()).await, None);
        machine.moves(Some(HOME));
        assert!(within(&mut w, 11, Watched::default()).await.is_some());
    }

    /// The system sends the probe over another interface than the
    /// connection: one try, not one every 10 s.
    #[tokio::test(start_paused = true)]
    async fn a_probe_routed_apart_does_not_reconnect_for_ever() {
        let machine = Machine::at(PHONE);
        let mut w = Watcher::new(machine.senses());
        assert!(within(&mut w, 60, up(HOME, 1)).await.is_some());
        // A tick before the new connection is there.
        assert_eq!(within(&mut w, 6, down(HOME, 1)).await, None);
        assert_eq!(within(&mut w, 3600, up(HOME, 2)).await, None);
        // A real change is still seen.
        machine.moves(Some("10.0.0.4"));
        assert!(within(&mut w, 11, up(HOME, 2)).await.is_some());
    }

    /// The first tick after a wake sees the sleep and the new address; the
    /// connection made then takes longer than the interval. It is the answer
    /// to both.
    #[tokio::test(start_paused = true)]
    async fn a_wake_in_another_network_is_one_signal() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 7, up(HOME, 1)).await, None);
        machine.sleeps(3600);
        machine.moves(Some(PHONE));
        let slept = Some((Signal::Slept, 3));
        assert_eq!(within(&mut w, 6, up(HOME, 1)).await, slept);
        assert_eq!(within(&mut w, 12, down(HOME, 1)).await, None);
        assert_eq!(within(&mut w, 60, up(PHONE, 2)).await, None);
        // The way back is a change again.
        machine.moves(Some(HOME));
        assert!(within(&mut w, 11, up(PHONE, 2)).await.is_some());
    }

    /// A signal that waits for the end of the interval is dropped by a
    /// connection made meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_new_connection_answers_what_is_due() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 2, up(HOME, 1)).await, None);
        machine.sleeps(3);
        assert!(within(&mut w, 4, up(HOME, 1)).await.is_some());
        machine.sleeps(3);
        // Noted at 10 s, to be given at 15 s; the connection is of 11 s.
        assert_eq!(within(&mut w, 6, down(HOME, 1)).await, None);
        assert_eq!(within(&mut w, 60, up(HOME, 2)).await, None);
    }

    /// The probe's answer alternates while every connection leaves from the
    /// same address: the reconnects become rare. A lost connection does not
    /// wait for that.
    #[tokio::test(start_paused = true)]
    async fn an_alternating_probe_reconnects_ever_more_rarely() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        let (mut port, mut signals) = (1, 0);
        for turn in 0..120 {
            machine.moves(Some(if turn % 2 == 0 { PHONE } else { HOME }));
            let end = Instant::now() + Duration::from_secs(10);
            while tokio::time::timeout_at(end, w.signal(|| up(HOME, port)))
                .await
                .is_ok()
            {
                port += 1;
                signals += 1;
            }
        }
        assert!((2..=9).contains(&signals), "{signals} in 20 minutes");
        machine.moves(Some(HOME));
        assert_eq!(within(&mut w, 11, down(HOME, port)).await, None);
        machine.moves(Some("10.0.0.4"));
        assert!(within(&mut w, 11, down(HOME, port)).await.is_some());
    }

    /// Connected by the way `made`, to a proxy at `peer`, while a new connection would go `now`.
    fn through(peer: &str, port: u16, made: u64, now: u64) -> Watched {
        let mut watched = up(HOME, port);
        let link = watched.link.as_mut().unwrap();
        link.route = made;
        link.peer = peer.parse().unwrap();
        watched.route = now;
        watched
    }

    const AFAR: &str = "192.168.1.1:3128";
    const HERE: &str = "127.0.0.1:3128";

    #[tokio::test(start_paused = true)]
    async fn another_way_is_told_once() {
        let machine = Machine::at(HOME);
        for peer in [AFAR, HERE] {
            let mut w = Watcher::new(machine.senses());
            // Changed between the connection and the first tick.
            let told = within(&mut w, 60, through(peer, 1, 1, 2)).await;
            assert_eq!(told, Some((Signal::ProxyChanged, 0)), "{peer}");
            // Once, also when no new connection comes about, or one that went the way of before.
            assert_eq!(within(&mut w, 3600, through(peer, 1, 1, 2)).await, None);
            assert_eq!(within(&mut w, 3600, through(peer, 2, 2, 2)).await, None);
            // To none, and back within the interval.
            let gone = within(&mut w, 60, through(peer, 2, 2, 0)).await.unwrap();
            assert_eq!(gone.0, Signal::ProxyChanged);
            assert!(gone.1 <= 5, "{gone:?}");
            let back = within(&mut w, 60, through(peer, 2, 2, 3)).await;
            assert_eq!(back, Some((Signal::ProxyChanged, 10)));
            assert_eq!(within(&mut w, 3600, through(peer, 3, 3, 3)).await, None);
        }
    }

    /// While a start waits for its next try there is no connection to compare with.
    #[tokio::test(start_paused = true)]
    async fn another_way_is_told_without_a_connection() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        let offline = |route| Watched {
            route,
            ..Watched::default()
        };
        assert_eq!(within(&mut w, 60, offline(4)).await, None);
        let told = within(&mut w, 60, offline(5)).await.unwrap();
        assert_eq!(told.0, Signal::ProxyChanged);
        assert_eq!(within(&mut w, 60, offline(5)).await, None);
        assert_eq!(within(&mut w, 60, through(AFAR, 1, 5, 5)).await, None);
    }

    /// The address of a connection to a proxy on this machine is always the same: the way out
    /// of the machine is watched instead.
    #[tokio::test(start_paused = true)]
    async fn behind_a_proxy_on_this_machine_the_network_is_watched() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        let mut here = through(HERE, 1, 1, 1);
        here.link.as_mut().unwrap().local = "127.0.0.1:50000".parse().unwrap();
        // First with a connection that shows an address.
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        let mut to_proxy = here;
        to_proxy.route = 1;
        assert_eq!(within(&mut w, 3600, to_proxy).await, None);
        for (n, address) in [PHONE, HOME, PHONE].into_iter().enumerate() {
            machine.moves(Some(address));
            let told = within(&mut w, 60, here).await.unwrap();
            assert_eq!(told.0, Signal::NetworkChanged, "{address}");
            assert!((5..=10).contains(&told.1), "{told:?}");
            // The next connection looks the same but for its port.
            let local = &mut here.link.as_mut().unwrap().local;
            local.set_port(50001 + u16::try_from(n).unwrap());
            assert_eq!(within(&mut w, 3600, here).await, None);
        }
    }

    /// A new connection to a proxy on this machine was made where the machine is now: the address of
    /// the connection before it counts no more.
    #[tokio::test(start_paused = true)]
    async fn a_proxy_on_this_machine_begins_where_the_machine_is() {
        let machine = Machine::at(HOME);
        let mut w = Watcher::new(machine.senses());
        assert_eq!(within(&mut w, 60, up(HOME, 1)).await, None);
        machine.moves(Some(PHONE));
        let here = through(HERE, 2, 1, 1);
        assert_eq!(within(&mut w, 3600, here).await, None);
        machine.moves(Some(HOME));
        let told = within(&mut w, 60, here).await.unwrap();
        assert_eq!(told.0, Signal::NetworkChanged);
    }

    /// With a clock that counts sleep only its growth matters; without one a
    /// tick that is much too late does.
    #[test]
    fn sleep_from_the_clocks_or_from_a_late_tick() {
        let secs = Duration::from_secs;
        let mut readings = [100, 100, 160, 160].into_iter();
        let mut slept = slept_since(move || readings.next().map(secs));
        assert_eq!(slept(secs(40)), secs(0), "late, but awake");
        assert_eq!(slept(secs(0)), secs(60));
        assert_eq!(slept(secs(0)), secs(0));
        let mut slept = slept_since(|| None);
        assert_eq!(slept(secs(3)), secs(0));
        assert_eq!(slept(secs(600)), secs(600));
    }

    #[test]
    fn the_systems_own_senses_are_quiet() {
        let mut senses = Senses::system();
        assert!((senses.slept)(Duration::ZERO) < MIN_SLEEP);
        // That the two clocks are the right ones is checked by reading: on a
        // machine that never slept they do not differ.
        let clocks = cfg!(any(target_os = "linux", target_os = "macos"));
        assert_eq!(total_sleep(std::time::Instant::now()).is_some(), clocks);
        let loopback: IpAddr = Ipv4Addr::LOCALHOST.into();
        let peer = SocketAddr::new(loopback, 9);
        assert_eq!((senses.local)(Some(peer), Some(loopback)), Some(loopback));
        assert!(still_here(loopback));
        assert!(!still_here(Ipv4Addr::new(192, 0, 2, 1).into()));
    }

    #[test]
    fn a_renewed_ipv6_address_is_the_same_network() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(same_network(
            ip("2001:db8:1:2::a"),
            ip("2001:db8:1:2:9:8:7:6")
        ));
        assert!(!same_network(ip("2001:db8:1:2::a"), ip("2001:db8:1:3::a")));
        assert!(!same_network(ip("192.168.1.7"), ip("192.168.1.8")));
    }
}
