//! Whether the X server's input focus is really in the window. X tells also
//! the window under the pointer of a focus that went to one around it or to
//! none, even while that window is being hidden, and winit takes this for the
//! window's own focus and then leaves out the real one.

use std::time::Duration;

use x11rb::connection::Connection as _;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{ConnectionExt as _, MapState};
use x11rb::rust_connection::RustConnection;

/// The longest one answer of the server may take.
const ASK_TIMEOUT: Duration = Duration::from_secs(2);
/// The pause after the first "no"; it doubles up to [`MAX_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_millis(50);
const MAX_PAUSE: Duration = Duration::from_secs(1);

/// A question about the focus: `id` tells it from an earlier one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Question {
    pub id: u64,
    pub window: u32,
}

/// Gives the question's id once `window` has the focus, or when the server
/// cannot be asked.
pub(super) fn gained(q: &Question) -> impl futures::Stream<Item = u64> + use<> {
    let Question { id, window } = *q;
    futures::stream::once(async move {
        until_yes(ASK_TIMEOUT, move |conn: Option<RustConnection>| {
            let conn = match conn {
                Some(conn) => conn,
                None => x11rb::connect(None).ok()?.0,
            };
            let has = has_focus(&conn, window).ok()?;
            Some((conn, has))
        })
        .await;
        id
    })
}

/// Asks, over the connection of the last answer, until the answer is yes. A
/// server that gives no first answer within `limit` counts as yes; after a no
/// only a yes ends it, however long the server is busy.
async fn until_yes<C, F>(limit: Duration, ask: F)
where
    C: Send + 'static,
    F: Fn(Option<C>) -> Option<(C, bool)> + Clone + Send + 'static,
{
    let mut conn = None;
    let mut refused = false;
    let mut pause = FIRST_PAUSE;
    loop {
        let ask = ask.clone();
        let mut asked = tokio::task::spawn_blocking(move || ask(conn));
        let answer = match tokio::time::timeout(limit, &mut asked).await {
            Ok(answer) => answer,
            // Not asked anew: each question would hold a thread.
            Err(_) if refused => asked.await,
            Err(_) => return,
        };
        conn = match answer {
            Ok(Some((_, true))) => return,
            Ok(Some((c, false))) => {
                refused = true;
                Some(c)
            }
            _ if refused => None,
            _ => return,
        };
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(MAX_PAUSE);
    }
}

fn has_focus(conn: &RustConnection, window: u32) -> Result<bool, ReplyError> {
    let focus = conn.get_input_focus()?.reply()?.focus;
    if focus == window {
        return Ok(true);
    }
    // Without a window manager the focus follows the pointer.
    let roots = &conn.setup().roots;
    let follows = focus == u32::from(x11rb::protocol::xproto::InputFocus::POINTER_ROOT)
        || roots.iter().any(|s| s.root == focus);
    if !follows {
        return Ok(false);
    }
    let shown = conn.get_window_attributes(window)?.reply()?.map_state == MapState::VIEWABLE;
    Ok(shown && under_pointer(conn, window)?)
}

/// Whether the pointer is inside `window`.
fn under_pointer(conn: &RustConnection, window: u32) -> Result<bool, ReplyError> {
    let at = conn.query_pointer(window)?.reply()?;
    let size = conn.get_geometry(window)?.reply()?;
    let inside = |at: i16, size: u16| u16::try_from(at).is_ok_and(|at| at < size);
    Ok(at.same_screen && inside(at.win_x, size.width) && inside(at.win_y, size.height))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const LIMIT: Duration = Duration::from_millis(50);

    #[derive(Clone, Copy)]
    enum Server {
        Yes,
        No,
        /// A no that takes longer than the limit.
        LateNo,
        Lost,
    }

    /// Runs the question against `script`; gives how often it was asked and
    /// how often over a connection from before.
    async fn asked(script: &'static [Server]) -> (usize, usize) {
        let count = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
        let seen = count.clone();
        let ask = move |conn: Option<()>| {
            let n = seen.0.fetch_add(1, Ordering::SeqCst);
            seen.1
                .fetch_add(usize::from(conn.is_some()), Ordering::SeqCst);
            match script[n] {
                Server::Yes => Some(((), true)),
                Server::No => Some(((), false)),
                Server::LateNo => {
                    std::thread::sleep(LIMIT * 6);
                    Some(((), false))
                }
                Server::Lost => None,
            }
        };
        until_yes(LIMIT, ask).await;
        (
            count.0.load(Ordering::SeqCst),
            count.1.load(Ordering::SeqCst),
        )
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_asked_counts_as_yes() {
        assert_eq!(asked(&[Server::Lost]).await, (1, 0));
        assert_eq!(asked(&[Server::LateNo]).await, (1, 0));
    }

    #[tokio::test]
    async fn after_a_no_only_a_yes_ends_the_question() {
        use Server::{LateNo, Lost, No, Yes};
        assert_eq!(asked(&[No, Yes]).await, (2, 1));
        assert_eq!(asked(&[No, LateNo, No, Yes]).await, (4, 3), "busy");
        assert_eq!(asked(&[No, Lost, Lost, Yes]).await, (4, 1), "gone");
    }
}
