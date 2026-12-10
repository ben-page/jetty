//! What a window does with wgpu's uncaptured errors and with a lost device (issue #309). Neither
//! eframe nor egui-wgpu registers a handler, and wgpu's default panics on any error outside an
//! error scope, so the window registers these two on its device (`jetty-ui`'s `ClientApp::new`).
//!
//! - An uncaptured error is logged at `error` with wgpu's message, which names the call and the
//!   label of the pass, pipeline or resource. A validation error is a bug in our wgpu use: under
//!   [`ValidationPolicy::Panic`] (debug builds) it panics after logging; under
//!   [`ValidationPolicy::Log`] (release builds) the window carries on. Out-of-memory and internal
//!   errors are not bugs in our calls, so every build logs them and carries on.
//! - A lost device closes the window, when wgpu lost it on its own
//!   ([`wgpu::DeviceLostReason::Unknown`], driver errors included). `Destroyed` means `destroy`
//!   was called, which is not a failure, so it is logged at `debug` only. The device is not
//!   rebuilt in place (eframe cannot recreate it under a running window); the server keeps the
//!   terminals, so a new window shows them again.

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

/// The handler for `wgpu::Device::on_uncaptured_error`: logs `err` at `error` with wgpu's
/// message, then panics if `policy` says so ([`ValidationPolicy`]).
///
/// # Panics
/// The handler panics, after logging, on a validation error under [`ValidationPolicy::Panic`].
pub fn uncaptured_error_handler(
    policy: ValidationPolicy,
) -> impl Fn(wgpu::Error) + Send + Sync + 'static {
    move |err| {
        tracing::error!(kind = kind(&err), error = %err, "uncaptured wgpu error");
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
