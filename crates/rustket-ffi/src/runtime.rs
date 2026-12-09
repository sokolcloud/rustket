//! The process-global tokio runtime behind every exported async fn.
//!
//! Swift and Kotlin poll exported futures on their own executors, while the core
//! needs an ambient tokio runtime, so async bodies are spawned here and only the
//! `JoinHandle` (or a reply, [`Claim`]) is awaited by the foreign executor.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, ready};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::FfiError;

const MAX_WORKER_THREADS: usize = 4;

/// The stack of the runtime's threads, where messages are parsed and rows
/// built: the workers and every thread of tokio's blocking pool (DNS
/// lookups, files, the secret store), which `thread_stack_size` sizes too.
/// The deepest message `serde_json` accepts, 63 nested attachments, needs
/// 1744 KiB to parse and publish in a debug build and 496 KiB in release;
/// attachments nested 48 deep with an `md` and a `descriptionMd` tree at
/// the tree depth limit in the innermost need 1424 and 416 KiB. tokio's
/// default of 2 MiB left less than twice that; this is more than four times
/// the debug need, and `the_deepest_message_fits_the_runtime_stack` runs
/// that message on a third of it. A stack is address space reserved per
/// thread, not memory: only the pages touched are committed (about 34 MB
/// resident for 21 threads with either size), and the blocking pool can
/// grow to 512 threads, 4 GiB of address space at this size (on a 32-bit
/// target, more than there is).
pub(crate) const THREAD_STACK: usize = 8 * 1024 * 1024;

// Never dropped: dropping a runtime inside an async context panics.
static RUNTIME: OnceLock<Runtime> = OnceLock::new();
// Serialises the first build so that a losing builder never has to drop its runtime.
static INIT: Mutex<()> = Mutex::new(());

/// The facade runtime, built on first use.
pub(crate) fn runtime() -> Result<&'static Runtime, FfiError> {
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt);
    }
    let _guard = INIT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt);
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKER_THREADS);
    let rt = Builder::new_multi_thread()
        .worker_threads(workers)
        .thread_name("rustket-rt")
        .thread_stack_size(THREAD_STACK)
        .enable_all()
        .build()
        .map_err(|e| FfiError::internal(format!("cannot start the runtime: {e}")))?;
    Ok(RUNTIME.get_or_init(|| rt))
}

/// Runs `fut` on the facade runtime and awaits its result from whatever executor
/// polls the returned future. Dropping the returned future aborts the task.
///
/// Only Kotlin drops it on cancellation (its coroutine frees the Rust future in
/// `finally`). Swift's generated code ignores `Task.cancel()` and frees the
/// future once it completes, so on iOS the task always runs to the end. Use
/// this for operations that are safe to abort midway: reads (a probe, an asset
/// download) and waiters that only await a reply from work that lives elsewhere
/// (an account actor).
pub(crate) async fn run<F, T>(fut: F) -> Result<T, FfiError>
where
    F: Future<Output = Result<T, FfiError>> + Send + 'static,
    T: Send + 'static,
{
    let mut task = AbortOnDrop(runtime()?.spawn(fut));
    joined((&mut task.0).await)
}

/// Runs `fut` on the facade runtime to completion: dropping the returned future
/// (Kotlin cancellation) only stops waiting, the task runs on.
///
/// Use this for orchestration that must not stop halfway whoever gave up on
/// the result: `start`, `handle_url`, `suspend`, `remove_server`, anything that
/// writes the config or the secret store in several steps. Bound the work
/// itself (timeouts inside `fut`), since nothing can cancel it.
pub(crate) async fn run_detached<F, T>(fut: F) -> Result<T, FfiError>
where
    F: Future<Output = Result<T, FfiError>> + Send + 'static,
    T: Send + 'static,
{
    joined(runtime()?.spawn(fut).await)
}

/// Awaits a reply from work that lives elsewhere (an account's actor, a
/// detached task) on whatever executor polls it, without a task of the
/// runtime: dropping it (Kotlin cancellation) drops the receiver at once, so
/// a reply sent afterwards fails and its sender knows that nobody waits. A
/// reply that came before the drop but was never read goes to `unread`,
/// which runs on the dropping thread: it must only queue work.
pub(crate) struct Claim<T, F: FnOnce(T)> {
    rx: oneshot::Receiver<T>,
    unread: Option<F>,
}

impl<T, F: FnOnce(T)> Claim<T, F> {
    pub(crate) fn new(rx: oneshot::Receiver<T>, unread: F) -> Self {
        Self {
            rx,
            unread: Some(unread),
        }
    }
}

impl<T, F: FnOnce(T) + Unpin> Future for Claim<T, F> {
    type Output = Result<T, oneshot::error::RecvError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let got = ready!(Pin::new(&mut self.rx).poll(cx));
        self.unread = None;
        Poll::Ready(got)
    }
}

impl<T, F: FnOnce(T)> Drop for Claim<T, F> {
    fn drop(&mut self) {
        if let Some(unread) = self.unread.take() {
            // After `close` a send has either failed or left its value here.
            self.rx.close();
            if let Ok(value) = self.rx.try_recv() {
                unread(value);
            }
        }
    }
}

fn joined<T>(r: Result<Result<T, FfiError>, tokio::task::JoinError>) -> Result<T, FfiError> {
    match r {
        Ok(result) => result,
        Err(e) if e.is_panic() => Err(FfiError::internal("task panicked")),
        Err(_) => Err(FfiError::Cancelled),
    }
}

struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::Poll;
    use std::time::Duration;

    #[test]
    fn dropping_the_future_aborts_the_task() {
        /// Signals when the task's future is dropped.
        struct DropSignal(std::sync::mpsc::Sender<()>);
        impl Drop for DropSignal {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }

        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let (dropped_tx, dropped) = std::sync::mpsc::channel();
        let signal = DropSignal(dropped_tx);
        let fut = run(async move {
            let _signal = signal;
            // Only the test can let the task finish.
            let _ = released.await;
            flag.store(true, Ordering::SeqCst);
            Ok(())
        });
        // Poll once, as a foreign executor would, so the task is spawned, then drop.
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            rt.block_on(async move {
                let mut fut = Box::pin(fut);
                poll_fn(|cx| {
                    assert!(fut.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
            });
        })
        .join()
        .unwrap();
        dropped
            .recv_timeout(Duration::from_secs(10))
            .expect("the task was not aborted");
        let _ = release.send(());
        assert!(!done.load(Ordering::SeqCst), "the aborted task ran on");
    }

    #[test]
    fn dropping_the_detached_waiter_keeps_the_task() {
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let (finished_tx, finished) = std::sync::mpsc::channel();
        let fut = run_detached(async move {
            // Only the test can let the task finish.
            let _ = released.await;
            let _ = finished_tx.send(());
            Ok(7)
        });
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            rt.block_on(async move {
                let mut fut = Box::pin(fut);
                poll_fn(|cx| {
                    assert!(fut.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
            });
        })
        .join()
        .unwrap();
        // The waiter is gone; the task still waits for `release` and then runs on.
        release.send(()).unwrap();
        finished
            .recv_timeout(Duration::from_secs(10))
            .expect("the detached task was stopped with its waiter");
    }

    #[test]
    fn detached_result_and_panic() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(rt.block_on(run_detached(async { Ok(3) })), Ok(3));
        let panicked: Result<(), FfiError> =
            rt.block_on(run_detached(async { panic!("boom in a test task") }));
        assert!(matches!(panicked, Err(FfiError::Internal { .. })));
    }

    #[test]
    fn a_claim_hands_on_only_a_reply_nobody_read() {
        let poll =
            |c: Pin<&mut Claim<u8, _>>| c.poll(&mut Context::from_waker(std::task::Waker::noop()));
        let (unread_tx, unread) = std::sync::mpsc::channel();
        let on_unread = move |v: u8| unread_tx.send(v).unwrap();
        // Dropped before the reply: sending it fails at once.
        let (tx, rx) = oneshot::channel();
        let mut claim = Box::pin(Claim::new(rx, on_unread.clone()));
        assert!(poll(claim.as_mut()).is_pending());
        drop(claim);
        assert_eq!(tx.send(1), Err(1));
        // Sent and never read: handed on.
        let (tx, rx) = oneshot::channel();
        let claim = Claim::new(rx, on_unread.clone());
        tx.send(2).unwrap();
        drop(claim);
        // Read: not handed on.
        let (tx, rx) = oneshot::channel();
        let mut claim = Box::pin(Claim::new(rx, on_unread));
        tx.send(3).unwrap();
        assert!(matches!(poll(claim.as_mut()), Poll::Ready(Ok(3))));
        drop(claim);
        assert_eq!(unread.try_iter().collect::<Vec<_>>(), [2]);
    }
}
