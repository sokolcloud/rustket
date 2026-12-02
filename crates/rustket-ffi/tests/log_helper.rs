//! The tests' log helper (`support/account.rs`, `Logs`): a reading after
//! lines were dropped fails and says so. A binary of its own: it makes the
//! sink drop lines on purpose, which would fail the readings of tests
//! running beside it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::account::*;

/// More lines than the facade's sink queue holds are logged while the sink
/// thread is blocked: the next reading fails with the drop report, not with
/// a timeout or a wrong count. Seen to catch: the helper ignoring the
/// report.
#[test]
fn a_dropped_line_fails_the_reading() {
    let logs = logs();
    {
        let _held = logs.hold_sink();
        for i in 0..3_000 {
            tracing::info!(target: "rustket_test::flood", "flood {i}");
        }
    }
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        logs.with_flushed(<[String]>::len)
    }));
    let err = read.expect_err("a reading after dropped lines must fail");
    let msg = err
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default();
    assert!(msg.contains("dropped lines"), "{msg}");
}
