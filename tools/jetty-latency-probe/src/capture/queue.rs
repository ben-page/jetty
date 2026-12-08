//! The channel between the `PipeWire` thread and the probe, both ends.
//!
//! Pure (no `PipeWire`), so the [`FrameSource`](crate::FrameSource) contract
//! is unit-tested here with synthetic frames.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, TrySendError};

use crate::frame::Frame;
use crate::probe::ProbeError;

/// What the `PipeWire` thread sends: a frame, or the error that ended the
/// stream (always the last item sent).
pub(super) type Item = Result<Frame, ProbeError>;

/// Capacity of the frame channel: small, so a stalled consumer costs at most
/// a few frames of memory, and the frames it does see are recent.
pub(super) const CAPACITY: usize = 4;

/// Producer side: sends without blocking; when the channel is full the
/// *oldest* queued item is dropped so the newest frame is never lost (a lost
/// newest frame could be the one showing the typed `.`).
pub(super) struct LatestSender {
    tx: Sender<Item>,
    /// A clone of the consumer's receiver, used only to evict the oldest item.
    evict: Receiver<Item>,
    /// How many items were evicted so far; shared with the consumer.
    evicted: Arc<AtomicU64>,
}

impl LatestSender {
    /// Sends `item`, evicting the oldest queued item if the channel is full.
    pub(super) fn send(&self, item: Item) {
        match self.tx.try_send(item) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(item)) => {
                // This is the only producer, so after one eviction there is
                // room unless the consumer is gone; either way never block.
                if self.evict.try_recv().is_ok() {
                    self.evicted.fetch_add(1, Ordering::Relaxed);
                }
                let _ = self.tx.try_send(item);
            }
        }
    }
}

/// Creates a connected producer and consumer.
pub(super) fn channel() -> (LatestSender, FrameQueue) {
    let (tx, rx) = crossbeam_channel::bounded(CAPACITY);
    let evicted = Arc::new(AtomicU64::new(0));
    let sender = LatestSender {
        tx,
        evict: rx.clone(),
        evicted: Arc::clone(&evicted),
    };
    let queue = FrameQueue {
        rx,
        evicted,
        last: None,
        failed: None,
    };
    (sender, queue)
}

/// Consumer side, implementing the [`FrameSource`](crate::FrameSource)
/// contract over the channel.
pub(super) struct FrameQueue {
    rx: Receiver<Item>,
    /// Items the producer dropped because the channel was full.
    evicted: Arc<AtomicU64>,
    /// The newest frame seen so far, for [`FrameQueue::current`] on an idle
    /// screen. Its buffer is reused on every update, so keeping it costs a
    /// copy per frame but no allocation.
    last: Option<Frame>,
    /// Set once the stream has failed; every later call returns it again.
    failed: Option<String>,
}

impl FrameQueue {
    /// How many queued items the producer has evicted so far (the consumer fell behind).
    pub(super) fn evicted(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    /// See [`FrameSource::next_frame`](crate::FrameSource::next_frame).
    pub(super) fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, ProbeError> {
        self.check_failed()?;
        let item = if timeout.is_zero() {
            self.rx.try_recv().map_err(|e| match e {
                TryRecvError::Empty => RecvTimeoutError::Timeout,
                TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            })
        } else {
            self.rx.recv_timeout(timeout)
        };
        match item {
            Ok(item) => self.accept(item).map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(self.ended()),
        }
    }

    /// See [`FrameSource::current`](crate::FrameSource::current).
    ///
    /// The compositor sends frames only when the screen changes, so on an
    /// idle screen nothing is queued; the newest frame seen earlier is still
    /// what is on screen, and a copy of it is returned (with its original
    /// `captured_at`). That is the one case where the same image can be
    /// returned twice.
    pub(super) fn current(&mut self, timeout: Duration) -> Result<Frame, ProbeError> {
        self.check_failed()?;
        let mut newest = None;
        loop {
            match self.rx.try_recv() {
                Ok(item) => newest = Some(self.accept(item)?),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(self.ended()),
            }
        }
        if let Some(frame) = newest {
            return Ok(frame);
        }
        if let Some(last) = &self.last {
            return Ok(last.clone());
        }
        self.next_frame(timeout)?
            .ok_or_else(|| ProbeError::Source(format!("no frame arrived within {timeout:?}")))
    }

    /// Unwraps a received item, remembering a frame or the failure.
    fn accept(&mut self, item: Item) -> Result<Frame, ProbeError> {
        match item {
            Ok(frame) => {
                self.remember(&frame);
                Ok(frame)
            }
            Err(err) => {
                let msg = match &err {
                    ProbeError::Source(msg) => msg.clone(),
                    other => other.to_string(),
                };
                self.failed = Some(msg);
                Err(err)
            }
        }
    }

    /// Copies `frame` into `last`, reusing its buffer.
    fn remember(&mut self, frame: &Frame) {
        match &mut self.last {
            Some(last) => {
                last.width = frame.width;
                last.height = frame.height;
                last.stride = frame.stride;
                last.captured_at = frame.captured_at;
                last.data.clone_from(&frame.data);
            }
            None => self.last = Some(frame.clone()),
        }
    }

    /// The sticky failure, if any.
    fn check_failed(&self) -> Result<(), ProbeError> {
        match &self.failed {
            Some(msg) => Err(ProbeError::Source(msg.clone())),
            None => Ok(()),
        }
    }

    /// The error for a stream that ended without saying why.
    fn ended(&mut self) -> ProbeError {
        let msg = "the PipeWire capture thread stopped".to_owned();
        self.failed = Some(msg.clone());
        ProbeError::Source(msg)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn frame(tag: u8) -> Frame {
        Frame {
            width: 1,
            height: 1,
            stride: 4,
            data: vec![tag; 4],
            captured_at: Instant::now(),
        }
    }

    fn tag(f: &Frame) -> u8 {
        f.data[0]
    }

    const NO_WAIT: Duration = Duration::ZERO;

    #[test]
    fn next_frame_returns_frames_in_order_then_times_out() {
        let (tx, mut q) = channel();
        tx.send(Ok(frame(1)));
        tx.send(Ok(frame(2)));
        assert_eq!(q.next_frame(NO_WAIT).unwrap().map(|f| tag(&f)), Some(1));
        assert_eq!(q.next_frame(NO_WAIT).unwrap().map(|f| tag(&f)), Some(2));
        assert!(q.next_frame(Duration::from_millis(1)).unwrap().is_none());
    }

    #[test]
    fn full_channel_drops_the_oldest_frame() {
        let (tx, mut q) = channel();
        for t in 1..=u8::try_from(CAPACITY).unwrap() + 2 {
            tx.send(Ok(frame(t)));
        }
        let got: Vec<u8> = std::iter::from_fn(|| q.next_frame(NO_WAIT).unwrap())
            .map(|f| tag(&f))
            .collect();
        assert_eq!(got, vec![3, 4, 5, 6]);
    }

    #[test]
    fn evicted_frames_are_counted() {
        let (tx, q) = channel();
        assert_eq!(q.evicted(), 0);
        for t in 1..=u8::try_from(CAPACITY).unwrap() + 2 {
            tx.send(Ok(frame(t)));
        }
        assert_eq!(q.evicted(), 2);
    }

    #[test]
    fn current_discards_queued_frames_and_returns_newest() {
        let (tx, mut q) = channel();
        tx.send(Ok(frame(1)));
        tx.send(Ok(frame(2)));
        tx.send(Ok(frame(3)));
        assert_eq!(tag(&q.current(NO_WAIT).unwrap()), 3);
        assert!(q.next_frame(NO_WAIT).unwrap().is_none());
    }

    #[test]
    fn current_on_idle_screen_returns_last_seen_frame() {
        let (tx, mut q) = channel();
        tx.send(Ok(frame(7)));
        assert_eq!(q.next_frame(NO_WAIT).unwrap().map(|f| tag(&f)), Some(7));
        assert_eq!(tag(&q.current(NO_WAIT).unwrap()), 7);
        tx.send(Ok(frame(8)));
        assert_eq!(tag(&q.current(NO_WAIT).unwrap()), 8);
        assert_eq!(tag(&q.current(NO_WAIT).unwrap()), 8);
    }

    #[test]
    fn current_without_any_frame_errors_after_timeout() {
        let (_tx, mut q) = channel();
        let err = q.current(Duration::from_millis(1)).unwrap_err();
        assert!(matches!(err, ProbeError::Source(m) if m.contains("no frame")));
    }

    #[test]
    fn error_item_is_reported_after_queued_frames_and_stays() {
        let (tx, mut q) = channel();
        tx.send(Ok(frame(1)));
        tx.send(Err(ProbeError::Source("dmabuf".into())));
        assert!(q.next_frame(NO_WAIT).unwrap().is_some());
        assert!(matches!(q.next_frame(NO_WAIT), Err(ProbeError::Source(m)) if m == "dmabuf"));
        assert!(matches!(q.current(NO_WAIT), Err(ProbeError::Source(m)) if m == "dmabuf"));
    }

    #[test]
    fn producer_gone_is_an_error() {
        let (tx, mut q) = channel();
        drop(tx);
        assert!(matches!(q.next_frame(NO_WAIT), Err(ProbeError::Source(_))));
        assert!(matches!(q.current(NO_WAIT), Err(ProbeError::Source(_))));
    }
}
