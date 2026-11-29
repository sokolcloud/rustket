//! The process-global tokio runtime behind every exported async fn.
//!
//! Swift and Kotlin poll exported futures on their own executors, while the core
//! needs an ambient tokio runtime, so async bodies are spawned here and only the
//! `JoinHandle` is awaited by the foreign executor.

use std::future::Future;
use std::sync::{Mutex, OnceLock, PoisonError};

use tokio::runtime::{Builder, Runtime};
use tokio::task::JoinHandle;

use crate::FfiError;

const MAX_WORKER_THREADS: usize = 4;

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
/// this for operations that are safe to abort midway.
pub(crate) async fn run<F, T>(fut: F) -> Result<T, FfiError>
where
    F: Future<Output = Result<T, FfiError>> + Send + 'static,
    T: Send + 'static,
{
    let mut task = AbortOnDrop(runtime()?.spawn(fut));
    match (&mut task.0).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => Err(FfiError::internal("task panicked")),
        Err(_) => Err(FfiError::internal("task cancelled")),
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
}
