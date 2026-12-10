//! A bounded wait for a thread to end (standards §1.5): shared by the places
//! that join a thread on the way out and must not hang on it.

use std::convert::Infallible;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError};

/// How a bounded wait for a thread ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Joined {
    /// The thread ended and was joined; `panicked` if it ended in a panic.
    Ended { panicked: bool },
    /// The thread had not ended by the deadline; it is left running.
    TimedOut,
}

/// Waits at most `wait` for the thread `ended` belongs to (the receiver is
/// disconnected once the thread ends, and nothing is ever sent on it), then
/// joins `handle`, which does not wait once the thread has ended. A
/// `handle` already taken (`None`) joins nothing.
pub(crate) fn join_within(
    ended: &Receiver<Infallible>,
    handle: Option<JoinHandle<()>>,
    wait: Duration,
) -> Joined {
    match ended.recv_timeout(wait) {
        Ok(never) => match never {},
        Err(RecvTimeoutError::Disconnected) => Joined::Ended {
            panicked: handle.is_some_and(|h| h.join().is_err()),
        },
        Err(RecvTimeoutError::Timeout) => Joined::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use crossbeam_channel::bounded;

    use super::*;

    fn spawn(body: fn()) -> (Receiver<Infallible>, JoinHandle<()>) {
        let (tx, ended) = bounded::<Infallible>(0);
        let h = thread::spawn(move || {
            let _ended = tx;
            body();
        });
        (ended, h)
    }

    #[test]
    fn a_thread_that_ends_is_joined() {
        let (ended, h) = spawn(|| {});
        assert_eq!(
            join_within(&ended, Some(h), Duration::from_secs(20)),
            Joined::Ended { panicked: false }
        );
    }

    #[test]
    fn a_thread_that_panicked_is_reported() {
        let (ended, h) = spawn(|| panic!("test panic"));
        assert_eq!(
            join_within(&ended, Some(h), Duration::from_secs(20)),
            Joined::Ended { panicked: true }
        );
    }

    #[test]
    fn a_thread_that_does_not_end_times_out() {
        let (tx, ended) = bounded::<Infallible>(0);
        assert_eq!(
            join_within(&ended, None, Duration::from_millis(20)),
            Joined::TimedOut
        );
        drop(tx);
    }
}
