//! Outbound HTTP: clients that ignore proxy settings and follow no redirect, the time
//! budget of a call, and bounded reading of answers.

use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use tokio::time::Instant;

use crate::limits::{APPLE_PING_AFTER, APPLE_PING_ANSWER};

#[derive(Debug, thiserror::Error)]
#[error("cannot build an HTTP client")]
pub struct ClientBuildError;

/// A client for one kind of peer. No proxy from the environment (a gateway must not
/// send tokens through one), no redirects, no cookies. Each request sets its own
/// timeout from the request's deadline ([`budget`]).
///
/// No automatic decompression, whatever features reqwest was built with: in a
/// workspace build other crates switch them on, and the client would then add an
/// `accept-encoding` header to a relayed request and inflate an answer before it is
/// read with a bound.
///
/// HTTP/1.1 only: the relay and Google are asked as they always were, whatever the
/// client for Apple needs.
pub fn client(connect: Duration) -> Result<reqwest::Client, ClientBuildError> {
    builder(connect)
        .http1_only()
        .build()
        .map_err(|_| ClientBuildError)
}

/// The client for one environment of Apple, which speaks only HTTP/2: otherwise as
/// [`client`]. One connection for all pushes, kept as long as Apple keeps it. No repeats
/// of its own: `apns` counts the tries.
pub fn http2_client(connect: Duration) -> Result<reqwest::Client, ClientBuildError> {
    builder(connect)
        .http2_prior_knowledge()
        .retry(reqwest::retry::never())
        .pool_idle_timeout(None)
        .http2_keep_alive_interval(APPLE_PING_AFTER)
        .http2_keep_alive_timeout(APPLE_PING_ANSWER)
        .http2_keep_alive_while_idle(true)
        .build()
        .map_err(|_| ClientBuildError)
}

fn builder(connect: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
}

/// How an attempt at a call went, for the breaker; of two attempts the later in this
/// order counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Heard {
    /// Nothing was asked: it says nothing about the peer.
    NotAsked,
    /// No connection was made, so nothing was sent.
    Unconnected,
    Silence,
    Answer,
}

/// A random time between the two, so that a burst does not come back as one.
pub(crate) fn spread((from, to): (Duration, Duration)) -> Duration {
    let mut b = [0u8; 2];
    // Without randomness the longer wait.
    let part = match SystemRandom::new().fill(&mut b) {
        Ok(()) => u32::from(u16::from_be_bytes(b)),
        Err(_) => u32::from(u16::MAX),
    };
    from + to.saturating_sub(from) * part / u32::from(u16::MAX)
}

/// What is left until `deadline` less `margin`; `None` when nothing is.
pub fn budget(deadline: Instant, margin: Duration) -> Option<Duration> {
    deadline
        .saturating_duration_since(Instant::now())
        .checked_sub(margin)
        .filter(|d| !d.is_zero())
}

/// Reads at most `cap` bytes of an answer's body; the rest is not read.
pub async fn read_capped(
    resp: &mut reqwest::Response,
    cap: usize,
) -> Result<(Vec<u8>, bool), reqwest::Error> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        let room = cap - out.len();
        if chunk.len() > room {
            out.extend_from_slice(&chunk[..room]);
            return Ok((out, true));
        }
        out.extend_from_slice(&chunk);
    }
    Ok((out, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn budget_leaves_the_margin() {
        let m = Duration::from_millis(500);
        assert!(budget(Instant::now(), m).is_none());
        assert!(budget(Instant::now() + Duration::from_millis(400), m).is_none());
        let b = budget(Instant::now() + Duration::from_secs(2), m).expect("time left");
        assert!(b <= Duration::from_millis(1500) && b > Duration::from_millis(1000));
    }
}
