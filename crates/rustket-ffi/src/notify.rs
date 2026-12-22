//! Delivery of observer callbacks on one Rust-owned thread, `rustket-cb`.
//!
//! - A [`Slot`] holds the latest snapshot of one kind (account state, room
//!   list, an open room's timeline). [`Slot::put`] replaces it and queues at
//!   most one delivery job: a slow host only delays callbacks, and the
//!   snapshots in between collapse into the latest one.
//! - [`Notifier::notice`] queues one job per call (notices are FIFO and never
//!   coalesced). Slot deliveries and notices share the queue, so they reach the
//!   host in the order they were queued.
//! - An observer is read from its [`ObserverCell`] when the job runs, called
//!   with no lock held, and a callback returning `Err` is logged at debug level
//!   and ignored. A replaced observer is dropped after the cell's lock is
//!   released (its deinit or finalizer may call back into the facade).
//! - The thread ends once the [`Notifier`] is dropped and the queued jobs have
//!   run. Slots keep only a weak handle, so a host that keeps an `Account`
//!   alive does not keep the thread alive.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak, mpsc};
use std::thread::JoinHandle;

use crate::FfiError;

const THREAD_NAME: &str = "rustket-cb";

enum Job {
    Deliver(Arc<dyn Deliver>),
    Run(Box<dyn FnOnce() + Send>),
}

trait Deliver: Send + Sync {
    fn deliver(&self);
}

/// Owner of the callback thread. One per `Rustket`.
pub(crate) struct Notifier {
    tx: Arc<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

/// A handle to the callback queue that does not keep the thread alive.
#[derive(Clone)]
pub(crate) struct NotifyHandle(Weak<mpsc::Sender<Job>>);

impl Notifier {
    pub(crate) fn new() -> Result<Self, FfiError> {
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name(THREAD_NAME.into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    run_job(job);
                }
            })
            .map_err(|e| FfiError::internal(format!("cannot start the callback thread: {e}")))?;
        Ok(Self {
            tx: Arc::new(tx),
            thread: Some(thread),
        })
    }

    pub(crate) fn handle(&self) -> NotifyHandle {
        NotifyHandle(Arc::downgrade(&self.tx))
    }

    /// Closes the queue and returns the thread, which ends after the queued
    /// jobs. For tests; dropping the `Notifier` does the same without joining
    /// (it may be dropped on the callback thread itself).
    #[cfg(test)]
    pub(crate) fn close(mut self) -> Option<JoinHandle<()>> {
        self.thread.take()
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        // The sender goes with `self.tx`; the thread drains and ends by itself.
        drop(self.thread.take());
    }
}

impl NotifyHandle {
    fn send(&self, job: Job) -> bool {
        match self.0.upgrade() {
            Some(tx) => tx.send(job).is_ok(),
            None => false,
        }
    }

    /// Queues a call of `f` with the observer that `cell` holds when the job
    /// runs (nothing when it holds none). Every call is delivered, in order.
    /// `what` names the callback in the debug log.
    pub(crate) fn notice<O, F>(&self, cell: &Arc<ObserverCell<O>>, what: &'static str, f: F)
    where
        O: ?Sized + Send + Sync + 'static,
        F: FnOnce(&O) -> Result<(), FfiError> + Send + 'static,
    {
        let cell = cell.clone();
        self.send(Job::Run(Box::new(move || {
            if let Some(observer) = cell.get() {
                report(what, f(&observer));
            }
        })));
    }

    /// Queues any closure on the callback thread (FIFO with the deliveries).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn run(&self, f: impl FnOnce() + Send + 'static) -> bool {
        self.send(Job::Run(Box::new(f)))
    }
}

impl Notifier {
    /// See [`NotifyHandle::notice`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn notice<O, F>(&self, cell: &Arc<ObserverCell<O>>, what: &'static str, f: F)
    where
        O: ?Sized + Send + Sync + 'static,
        F: FnOnce(&O) -> Result<(), FfiError> + Send + 'static,
    {
        self.handle().notice(cell, what, f);
    }
}

fn run_job(job: Job) {
    let outcome = catch_unwind(AssertUnwindSafe(|| match job {
        Job::Deliver(slot) => slot.deliver(),
        Job::Run(f) => f(),
    }));
    if outcome.is_err() {
        tracing::warn!("an observer callback panicked");
    }
}

fn report(what: &'static str, result: Result<(), FfiError>) {
    if let Err(e) = result {
        tracing::debug!(callback = what, error = %e, "observer failed");
    }
}

/// The host observer of one target, shared by its slots and notices.
pub(crate) struct ObserverCell<O: ?Sized>(Mutex<Option<Arc<O>>>);

impl<O: ?Sized> ObserverCell<O> {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(None)))
    }

    pub(crate) fn get(&self) -> Option<Arc<O>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Removes the observer and hands it to the caller, who drops it with no
    /// lock held (`account::download` drops it on the callback thread).
    pub(crate) fn take(&self) -> Option<Arc<O>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// Replaces the observer. The old one is dropped here, after the lock is
    /// released: its deinit or finalizer may call back into the facade.
    pub(crate) fn set(&self, observer: Option<Arc<O>>) {
        let old = {
            let mut cell = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *cell, observer)
        };
        drop(old);
    }
}

struct SlotState<T> {
    value: Option<T>,
    /// Bumped by every `put`.
    seq: u64,
    /// The `seq` last handed to the observer (or skipped without one).
    delivered: u64,
}

/// The latest snapshot of one kind and its coalesced delivery.
pub(crate) struct Slot<T, O: ?Sized> {
    state: Mutex<SlotState<T>>,
    queued: AtomicBool,
    observer: Arc<ObserverCell<O>>,
    notify: NotifyHandle,
    what: &'static str,
    call: fn(&O, T) -> Result<(), FfiError>,
    #[cfg(test)]
    pause: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl<T, O> Slot<T, O>
where
    T: Clone + Send + 'static,
    O: ?Sized + Send + Sync + 'static,
{
    /// A slot delivering through `call` (for example
    /// `|o, s| o.on_state(s)`) to the observer in `observer`. `what` names the
    /// callback in the debug log.
    pub(crate) fn new(
        notify: NotifyHandle,
        observer: Arc<ObserverCell<O>>,
        what: &'static str,
        call: fn(&O, T) -> Result<(), FfiError>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SlotState {
                value: None,
                seq: 0,
                delivered: 0,
            }),
            queued: AtomicBool::new(false),
            observer,
            notify,
            what,
            call,
            #[cfg(test)]
            pause: Mutex::new(None),
        })
    }

    /// The latest value put, delivered or not (the sync getters). Cloned
    /// under the lock: a slot of a large value holds it in an `Arc`, and the
    /// caller copies it afterwards (`room::TimelineSlot`).
    pub(crate) fn get(&self) -> Option<T> {
        self.lock().value.clone()
    }

    /// Replaces the value and queues a delivery unless one is queued already.
    /// Never blocks on the host. The old value is dropped after the lock.
    pub(crate) fn put(self: &Arc<Self>, value: T) {
        let old = {
            let mut st = self.lock();
            st.seq += 1;
            st.value.replace(value)
        };
        drop(old);
        self.queue();
    }

    /// [`Self::put`], unless the slot holds `value` already.
    pub(crate) fn put_changed(self: &Arc<Self>, value: T)
    where
        T: PartialEq,
    {
        let old = {
            let mut st = self.lock();
            if st.value.as_ref() == Some(&value) {
                return;
            }
            st.seq += 1;
            st.value.replace(value)
        };
        drop(old);
        self.queue();
    }

    /// Changes the value in place, without a copy (`f` says whether it
    /// changed), and queues a delivery when it did. Nothing without a value.
    pub(crate) fn modify(self: &Arc<Self>, f: impl FnOnce(&mut T) -> bool) {
        {
            let mut st = self.lock();
            let Some(value) = st.value.as_mut() else {
                return;
            };
            if !f(value) {
                return;
            }
            st.seq += 1;
        }
        self.queue();
    }

    /// Delivers the current value again, for example to a newly set observer.
    pub(crate) fn redeliver(self: &Arc<Self>) {
        {
            let mut st = self.lock();
            if st.value.is_none() {
                return;
            }
            st.delivered = st.seq.wrapping_sub(1);
        }
        self.queue();
    }

    fn queue(self: &Arc<Self>) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            let job: Arc<dyn Deliver> = self.clone();
            // `false` when the callback thread is gone: nothing will deliver.
            // Not logged: callers may hold an account's locks, and the log
            // sink is host code.
            let _ = self.notify.send(Job::Deliver(job));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SlotState<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T, O> Deliver for Slot<T, O>
where
    T: Clone + Send + 'static,
    O: ?Sized + Send + Sync + 'static,
{
    fn deliver(&self) {
        // Cleared first: a `put` from now on queues a new job.
        self.queued.store(false, Ordering::Release);
        // The value is claimed before the observer is read. An observer set
        // and `redeliver`ed meanwhile is then either read below or served by
        // the job `redeliver` queued: at worst it gets the value twice, never
        // not at all.
        let value = {
            let mut st = self.lock();
            if st.seq == st.delivered {
                return;
            }
            st.delivered = st.seq;
            st.value.clone()
        };
        #[cfg(test)]
        self.pause_before_observer();
        if let (Some(observer), Some(value)) = (self.observer.get(), value) {
            report(self.what, (self.call)(&observer, value));
        }
    }
}

#[cfg(test)]
impl<T, O: ?Sized> Slot<T, O> {
    /// Makes the next delivery wait between claiming the value and reading
    /// the observer: `entered` gets a message there, then it waits for
    /// `release`.
    fn pause_next_delivery(&self, entered: mpsc::Sender<()>, release: mpsc::Receiver<()>) {
        *self.pause.lock().unwrap_or_else(PoisonError::into_inner) = Some((entered, release));
    }

    fn pause_before_observer(&self) {
        let pause = self
            .pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((entered, release)) = pause {
            let _ = entered.send(());
            let _ = release.recv();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(10);

    trait Watch: Send + Sync {
        fn on_value(&self, v: u32) -> Result<(), FfiError>;
        fn on_notice(&self, n: u32) -> Result<(), FfiError>;
    }

    /// Records calls; `gate` makes the first `on_value` wait for the test.
    struct Recorder {
        calls: Sender<String>,
        gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
        fail: bool,
    }

    impl Recorder {
        fn new(fail: bool) -> (Arc<Self>, Receiver<String>) {
            let (calls, rx) = channel();
            (
                Arc::new(Self {
                    calls,
                    gate: Mutex::new(None),
                    fail,
                }),
                rx,
            )
        }

        fn result(&self) -> Result<(), FfiError> {
            if self.fail {
                Err(FfiError::internal("observer failed"))
            } else {
                Ok(())
            }
        }
    }

    impl Watch for Recorder {
        fn on_value(&self, v: u32) -> Result<(), FfiError> {
            let gate = self.gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            self.calls.send(format!("value {v}")).unwrap();
            self.result()
        }

        fn on_notice(&self, n: u32) -> Result<(), FfiError> {
            self.calls.send(format!("notice {n}")).unwrap();
            self.result()
        }
    }

    fn slot(n: &Notifier, cell: &Arc<ObserverCell<dyn Watch>>) -> Arc<Slot<u32, dyn Watch>> {
        Slot::new(n.handle(), cell.clone(), "on_value", |o, v| o.on_value(v))
    }

    /// Waits until every job queued so far has run.
    fn drain(n: &Notifier) {
        let (tx, rx) = channel();
        assert!(n.handle().run(move || tx.send(()).unwrap()));
        rx.recv_timeout(WAIT).unwrap();
    }

    fn received(rx: &Receiver<String>) -> Vec<String> {
        rx.try_iter().collect()
    }

    #[test]
    fn slow_observer_gets_only_the_latest_snapshot() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let (rec, rx) = Recorder::new(false);
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        *rec.gate.lock().unwrap() = Some((entered_tx, release_rx));
        cell.set(Some(rec));
        let s = slot(&n, &cell);
        s.put(1);
        // The observer is inside the first callback now.
        entered.recv_timeout(WAIT).unwrap();
        for v in 2..=50 {
            s.put(v);
        }
        assert_eq!(s.get(), Some(50));
        release.send(()).unwrap();
        drain(&n);
        assert_eq!(received(&rx), ["value 1", "value 50"]);
    }

    #[test]
    fn put_changed_skips_an_equal_value() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let (rec, rx) = Recorder::new(false);
        cell.set(Some(rec));
        let s = slot(&n, &cell);
        s.put_changed(1);
        drain(&n);
        s.put_changed(1);
        drain(&n);
        s.put_changed(2);
        drain(&n);
        assert_eq!(received(&rx), ["value 1", "value 2"]);
    }

    /// A value whose drop reads the slot it was in.
    struct Reads(
        u32,
        Arc<Mutex<Option<Weak<ReadsSlot>>>>,
        Sender<Option<u32>>,
    );

    type ReadsSlot = Slot<Arc<Reads>, dyn Watch>;

    impl PartialEq for Reads {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Drop for Reads {
        fn drop(&mut self) {
            let slot = self.1.lock().unwrap().as_ref().and_then(Weak::upgrade);
            if let Some(slot) = slot {
                let _ = self.2.send(slot.get().map(|v| v.0));
            }
        }
    }

    /// A replaced value is dropped with the slot's lock released. Seen to
    /// catch: the value replaced by an assignment under the lock.
    #[test]
    fn a_replaced_value_is_dropped_after_the_lock() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let s: Arc<ReadsSlot> = Slot::new(n.handle(), cell, "on_value", |_, _| Ok(()));
        let link = Arc::new(Mutex::new(Some(Arc::downgrade(&s))));
        let (tx, rx) = channel();
        let value = |v| Arc::new(Reads(v, link.clone(), tx.clone()));
        let (first, second, third) = (value(1), value(2), value(3));
        // On another thread, so a deadlock fails the test instead of hanging
        // it. The callback thread's copy is gone before each replacement.
        let (n2, s2) = (n.handle(), s.clone());
        std::thread::spawn(move || {
            let drained = |n: &NotifyHandle| {
                let (tx, rx) = channel();
                assert!(n.run(move || tx.send(()).unwrap()));
                rx.recv_timeout(WAIT).unwrap();
            };
            s2.put(first);
            drained(&n2);
            s2.put(second);
            drained(&n2);
            s2.put_changed(third);
        });
        for now in [2, 3] {
            assert_eq!(
                rx.recv_timeout(WAIT).expect("dropped under the lock"),
                Some(now)
            );
        }
        // The last value goes with the slot: its drop finds no slot.
        *link.lock().unwrap() = None;
    }

    #[test]
    fn notices_are_not_coalesced_and_keep_order() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let (rec, rx) = Recorder::new(false);
        cell.set(Some(rec));
        let s = slot(&n, &cell);
        n.notice(&cell, "on_notice", |o| o.on_notice(1));
        s.put(7);
        n.notice(&cell, "on_notice", |o| o.on_notice(2));
        n.notice(&cell, "on_notice", |o| o.on_notice(3));
        drain(&n);
        assert_eq!(
            received(&rx),
            ["notice 1", "value 7", "notice 2", "notice 3"]
        );
    }

    #[test]
    fn failing_observer_does_not_stop_delivery() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let (rec, rx) = Recorder::new(true);
        cell.set(Some(rec));
        let s = slot(&n, &cell);
        s.put(1);
        drain(&n);
        n.notice(&cell, "on_notice", |o| o.on_notice(1));
        drain(&n);
        s.put(2);
        drain(&n);
        assert_eq!(received(&rx), ["value 1", "notice 1", "value 2"]);
    }

    #[test]
    fn panicking_job_does_not_end_the_thread() {
        let n = Notifier::new().unwrap();
        n.handle().run(|| panic!("a test job panics"));
        drain(&n);
    }

    #[test]
    fn no_observer_then_redeliver_to_a_new_one() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let s = slot(&n, &cell);
        s.put(4);
        drain(&n);
        let (rec, rx) = Recorder::new(false);
        cell.set(Some(rec));
        drain(&n);
        assert!(received(&rx).is_empty(), "delivered without a put");
        s.redeliver();
        drain(&n);
        assert_eq!(received(&rx), ["value 4"]);
        // Delivered once: a spare job does not repeat it.
        drain(&n);
        assert!(received(&rx).is_empty());
    }

    /// The host sets an observer while a delivery is running: whether the
    /// running job had no observer or the old one, the new observer gets the
    /// value.
    #[test]
    fn observer_set_during_a_delivery_gets_the_value() {
        for old in [false, true] {
            let n = Notifier::new().unwrap();
            let cell = ObserverCell::<dyn Watch>::new();
            let (old_rec, old_rx) = Recorder::new(false);
            if old {
                cell.set(Some(old_rec));
            }
            let s = slot(&n, &cell);
            let (entered_tx, entered) = channel();
            let (release, release_rx) = channel();
            s.pause_next_delivery(entered_tx, release_rx);
            s.put(5);
            // The job has claimed the value and not read the observer yet.
            entered.recv_timeout(WAIT).unwrap();
            let (rec, rx) = Recorder::new(false);
            cell.set(Some(rec));
            s.redeliver();
            release.send(()).unwrap();
            drain(&n);
            let got = received(&rx);
            assert!(!got.is_empty(), "old observer: {old}");
            assert!(got.iter().all(|c| c == "value 5"), "{got:?}");
            assert!(received(&old_rx).is_empty());
        }
    }

    /// Re-enters the facade from its drop, as a Swift `deinit` may do.
    struct Reentrant {
        cell: Arc<ObserverCell<dyn Watch>>,
        slot: Arc<Slot<u32, dyn Watch>>,
        dropped: Sender<std::thread::ThreadId>,
        gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    }

    impl Watch for Reentrant {
        fn on_value(&self, _: u32) -> Result<(), FfiError> {
            let gate = self.gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            Ok(())
        }
        fn on_notice(&self, _: u32) -> Result<(), FfiError> {
            Ok(())
        }
    }

    impl Drop for Reentrant {
        fn drop(&mut self) {
            self.cell.set(None);
            self.slot.put(99);
            let _ = self.slot.get();
            let _ = self.dropped.send(std::thread::current().id());
        }
    }

    #[test]
    fn replaced_observer_may_reenter_from_its_drop() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let s = slot(&n, &cell);
        let (dropped_tx, dropped) = channel();
        cell.set(Some(Arc::new(Reentrant {
            cell: cell.clone(),
            slot: s.clone(),
            dropped: dropped_tx,
            gate: Mutex::new(None),
        })));
        // Replaced from another thread, so a deadlock fails the test instead
        // of hanging it.
        let (rec, rx) = Recorder::new(false);
        let cell2 = cell.clone();
        std::thread::spawn(move || cell2.set(Some(rec)));
        dropped.recv_timeout(WAIT).expect("replacing deadlocked");
        drain(&n);
        // The drop removed the new observer again; nothing was delivered to it.
        assert!(received(&rx).is_empty());
        assert_eq!(s.get(), Some(99));
    }

    #[test]
    fn last_reference_dropped_on_the_callback_thread_may_reenter() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let s = slot(&n, &cell);
        let (dropped_tx, dropped) = channel();
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        cell.set(Some(Arc::new(Reentrant {
            cell: cell.clone(),
            slot: s.clone(),
            dropped: dropped_tx,
            gate: Mutex::new(Some((entered_tx, release_rx))),
        })));
        s.put(1);
        // While the callback runs, the host removes the observer: the clone
        // the callback thread holds is the last reference.
        entered.recv_timeout(WAIT).unwrap();
        cell.set(None);
        release.send(()).unwrap();
        let on = dropped
            .recv_timeout(WAIT)
            .expect("the observer was not dropped");
        assert_ne!(on, std::thread::current().id());
        drain(&n);
        assert_eq!(s.get(), Some(99));
    }

    #[test]
    fn thread_ends_after_draining_when_dropped() {
        let n = Notifier::new().unwrap();
        let cell = ObserverCell::<dyn Watch>::new();
        let (rec, rx) = Recorder::new(false);
        cell.set(Some(rec));
        let s = slot(&n, &cell);
        for i in 0..5 {
            n.notice(&cell, "on_notice", move |o| o.on_notice(i));
        }
        let thread = n.close().unwrap();
        thread.join().unwrap();
        assert_eq!(received(&rx).len(), 5);
        // A slot that outlives the notifier queues nothing and does not panic.
        s.put(1);
        assert_eq!(s.get(), Some(1));
    }
}
