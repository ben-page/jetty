//! What a window does with wgpu's uncaptured errors and with a lost device (issue #309). Neither
//! eframe nor egui-wgpu registers a handler, and wgpu's default panics on any error outside an
//! error scope, so the window registers these two on its device (`jetty-ui`'s `ClientApp::new`).
//!
//! - An uncaptured error is logged at `error` with wgpu's message, which names the call and the
//!   label of the pass, pipeline or resource. A validation error is a bug in our wgpu use: under
//!   [`ValidationPolicy::Panic`] (debug builds) it panics after logging; under
//!   [`ValidationPolicy::Log`] (release builds) the window carries on. Out-of-memory and internal
//!   errors are not bugs in our calls, so every build logs them and carries on. An error that
//!   repeats (every frame, say) is logged once a minute, with a count of the repeats in between.
//! - A lost device closes the window, when wgpu lost it on its own
//!   ([`wgpu::DeviceLostReason::Unknown`], driver errors included). `Destroyed` means `destroy`
//!   was called, which is not a failure, so it is logged at `debug` only. The device is not
//!   rebuilt in place (eframe cannot recreate it under a running window); the server keeps the
//!   terminals, so a new window shows them again.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui_wgpu::wgpu;

/// What an uncaptured validation error does after it is logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationPolicy {
    /// Panic: the bug shows where it happened (debug builds).
    Panic,
    /// Carry on: the window keeps drawing what it can (release builds).
    Log,
}

impl ValidationPolicy {
    /// [`Self::Panic`] for a build with `debug_assertions`, [`Self::Log`] for one without.
    pub fn for_build(debug_assertions: bool) -> Self {
        if debug_assertions {
            Self::Panic
        } else {
            Self::Log
        }
    }
}

/// Whether `err` panics under `policy` (after it is logged): only a validation error does, and
/// only under [`ValidationPolicy::Panic`].
fn panics(err: &wgpu::Error, policy: ValidationPolicy) -> bool {
    matches!(err, wgpu::Error::Validation { .. }) && policy == ValidationPolicy::Panic
}

/// The kind of `err`, for the log line.
fn kind(err: &wgpu::Error) -> &'static str {
    match err {
        wgpu::Error::OutOfMemory { .. } => "out of memory",
        wgpu::Error::Validation { .. } => "validation",
        wgpu::Error::Internal { .. } => "internal",
    }
}

/// How long a repeated error stays quiet: after this long since the last logged line, a repeat
/// is logged again (with the count suppressed meanwhile).
const REPEAT_WINDOW: Duration = Duration::from_secs(60);

/// What [`RepeatThrottle::admit`] says about one error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Admit {
    /// Log it, saying how many repeats of the previous line were suppressed since it.
    Log { suppressed: u64 },
    /// The same message as the last logged line, within [`REPEAT_WINDOW`]: counted, not logged.
    Suppress,
}

/// Keeps an error that repeats every frame (a release build carries on after a validation error)
/// from logging at frame rate: a message identical to the last logged one is not logged again
/// until a different message arrives or [`REPEAT_WINDOW`] has passed since the last logged line.
/// It keeps a hash of the last message, not the message, so a suppressed error costs nothing.
#[derive(Debug, Default)]
struct RepeatThrottle {
    /// The hash of the last logged message and when it was logged.
    last: Option<(u64, Instant)>,
    /// Repeats suppressed since the last logged line.
    suppressed: u64,
}

impl RepeatThrottle {
    /// Whether `message`, arriving at `now`, is logged.
    fn admit(&mut self, message: &str, now: Instant) -> Admit {
        let mut hasher = DefaultHasher::new();
        message.hash(&mut hasher);
        let hash = hasher.finish();
        if let Some((last, logged_at)) = self.last
            && last == hash
            && now.saturating_duration_since(logged_at) < REPEAT_WINDOW
        {
            self.suppressed += 1;
            return Admit::Suppress;
        }
        self.last = Some((hash, now));
        Admit::Log {
            suppressed: std::mem::take(&mut self.suppressed),
        }
    }
}

/// wgpu's message for `err` (what its `Display` writes), without formatting a new string.
fn message(err: &wgpu::Error) -> &str {
    match err {
        wgpu::Error::OutOfMemory { .. } => "Out of Memory",
        wgpu::Error::Validation { description, .. } | wgpu::Error::Internal { description, .. } => {
            description
        }
    }
}

/// The handler for `wgpu::Device::on_uncaptured_error`: logs `err` at `error` with wgpu's
/// message, then panics if `policy` says so ([`ValidationPolicy`]). A message identical to the
/// last logged one is not logged again within a minute ([`RepeatThrottle`]); the next line logged
/// carries `suppressed_repeats`.
///
/// # Panics
/// The handler panics, after logging, on a validation error under [`ValidationPolicy::Panic`].
pub fn uncaptured_error_handler(
    policy: ValidationPolicy,
) -> impl Fn(wgpu::Error) + Send + Sync + 'static {
    let throttle = Mutex::new(RepeatThrottle::default());
    move |err| {
        // A panic below cannot poison this lock: it is released first.
        let admit = throttle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admit(message(&err), Instant::now());
        if let Admit::Log { suppressed } = admit {
            tracing::error!(
                kind = kind(&err),
                error = %err,
                suppressed_repeats = suppressed,
                "uncaptured wgpu error"
            );
        }
        // Debug builds only (`ValidationPolicy::for_build`): the owner's policy for #309.
        assert!(!panics(&err, policy), "wgpu validation error: {err}");
    }
}

/// What a lost device means for the window that owns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LostAction {
    /// wgpu lost it on its own: the window cannot draw again, so it closes.
    CloseWindow,
    /// `destroy` was called: not a failure.
    Ignore,
}

/// The window's answer to a device lost for `reason`.
fn lost_action(reason: wgpu::DeviceLostReason) -> LostAction {
    match reason {
        wgpu::DeviceLostReason::Unknown => LostAction::CloseWindow,
        wgpu::DeviceLostReason::Destroyed => LostAction::Ignore,
    }
}

/// The callback for `wgpu::Device::set_device_lost_callback`. A loss that closes the window
/// ([`wgpu::DeviceLostReason::Unknown`]) is logged at `error` with wgpu's message and then calls
/// `close`; `Destroyed` is logged at `debug` only. wgpu may run it on any thread, so `close`
/// should only hand the loss to the window (a flag and a repaint request).
pub fn device_lost_callback(
    close: impl Fn() + Send + 'static,
) -> impl Fn(wgpu::DeviceLostReason, String) + Send + 'static {
    move |reason, message| match lost_action(reason) {
        LostAction::CloseWindow => {
            tracing::error!(?reason, %message, "gpu device lost; closing the window");
            close();
        }
        LostAction::Ignore => tracing::debug!(?reason, %message, "gpu device destroyed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A validation error with wgpu's shape of message (the call, then the label).
    fn validation(description: &str) -> wgpu::Error {
        wgpu::Error::Validation {
            source: Box::new(std::io::Error::other("source")),
            description: description.to_owned(),
        }
    }

    fn out_of_memory() -> wgpu::Error {
        wgpu::Error::OutOfMemory {
            source: Box::new(std::io::Error::other("source")),
        }
    }

    fn internal() -> wgpu::Error {
        wgpu::Error::Internal {
            source: Box::new(std::io::Error::other("source")),
            description: "internal".to_owned(),
        }
    }

    /// The panic message of `f`, or `None` if it returned.
    fn panic_message(f: impl FnOnce()) -> Option<String> {
        let payload = catch_unwind(AssertUnwindSafe(f)).err()?;
        Some(
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default(),
        )
    }

    #[test]
    fn a_repeated_message_is_logged_once_until_another_arrives_with_the_count() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut throttle = RepeatThrottle::default();
        assert_eq!(
            throttle.admit("bad bind group", at(0)),
            Admit::Log { suppressed: 0 }
        );
        assert_eq!(throttle.admit("bad bind group", at(1)), Admit::Suppress);
        assert_eq!(throttle.admit("bad bind group", at(2)), Admit::Suppress);
        assert_eq!(
            throttle.admit("bad pipeline", at(3)),
            Admit::Log { suppressed: 2 }
        );
        // Back to the first message: it differs from the last logged line, so it logs.
        assert_eq!(
            throttle.admit("bad bind group", at(4)),
            Admit::Log { suppressed: 0 }
        );
    }

    #[test]
    fn a_repeat_logs_again_once_60_s_have_passed_since_the_last_logged_line() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut throttle = RepeatThrottle::default();
        assert_eq!(
            throttle.admit("bad bind group", at(0)),
            Admit::Log { suppressed: 0 }
        );
        assert_eq!(throttle.admit("bad bind group", at(30)), Admit::Suppress);
        assert_eq!(throttle.admit("bad bind group", at(59)), Admit::Suppress);
        assert_eq!(
            throttle.admit("bad bind group", at(60)),
            Admit::Log { suppressed: 2 }
        );
        // The window restarts at the line just logged, not at the first one.
        assert_eq!(throttle.admit("bad bind group", at(119)), Admit::Suppress);
        assert_eq!(
            throttle.admit("bad bind group", at(120)),
            Admit::Log { suppressed: 1 }
        );
    }

    #[test]
    fn a_debug_build_panics_on_validation_errors_and_a_release_build_logs() {
        assert_eq!(ValidationPolicy::for_build(true), ValidationPolicy::Panic);
        assert_eq!(ValidationPolicy::for_build(false), ValidationPolicy::Log);
    }

    #[test]
    fn only_a_validation_error_under_panic_panics() {
        assert!(panics(&validation("bad"), ValidationPolicy::Panic));
        assert!(!panics(&validation("bad"), ValidationPolicy::Log));
        for policy in [ValidationPolicy::Panic, ValidationPolicy::Log] {
            assert!(!panics(&out_of_memory(), policy), "{policy:?}");
            assert!(!panics(&internal(), policy), "{policy:?}");
        }
    }

    #[test]
    fn the_handler_panics_with_wgpu_s_message_under_panic_only() {
        let msg = "In Device::create_render_pipeline, label = 'jetty grid pipeline'";
        let handler = uncaptured_error_handler(ValidationPolicy::Panic);
        let panicked = panic_message(|| handler(validation(msg))).expect("a panic");
        assert!(panicked.contains(msg), "{panicked}");
        assert_eq!(panic_message(|| handler(out_of_memory())), None);
        assert_eq!(panic_message(|| handler(internal())), None);

        let handler = uncaptured_error_handler(ValidationPolicy::Log);
        assert_eq!(panic_message(|| handler(validation(msg))), None);
    }

    #[test]
    fn only_a_loss_wgpu_reports_on_its_own_closes_the_window() {
        assert_eq!(
            lost_action(wgpu::DeviceLostReason::Unknown),
            LostAction::CloseWindow
        );
        assert_eq!(
            lost_action(wgpu::DeviceLostReason::Destroyed),
            LostAction::Ignore
        );
    }

    #[test]
    fn the_lost_callback_closes_on_an_unknown_loss_only() {
        let closes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&closes);
        let callback = device_lost_callback(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        callback(wgpu::DeviceLostReason::Destroyed, "destroyed".to_owned());
        assert_eq!(closes.load(Ordering::SeqCst), 0);
        callback(wgpu::DeviceLostReason::Unknown, "driver reset".to_owned());
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
}
