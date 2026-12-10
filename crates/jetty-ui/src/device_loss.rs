//! A lost GPU device closes the window with a failure (issue #309; `jetty_render`'s
//! `device_lost_callback` decides which losses count and logs them).
//!
//! wgpu may run its device-lost callback on any thread, so the callback only marks the loss and
//! wakes the window ([`DeviceLoss::on_lost`]); the window's next frame closes it through the
//! normal path, `ViewportCommand::Close` ([`DeviceLoss::close_if_lost`]), and records the failure
//! in the [`WindowFailure`] the composition root reads once the window has closed, so the process
//! exits non-zero. The server keeps the window's terminals, as after Close Window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when the window closed because it failed (its GPU device was lost). The composition root
/// passes a clone in [`crate::AppOptions::failure`] and reads [`Self::failed`] after the window
/// closes, to exit non-zero.
#[derive(Clone, Debug, Default)]
pub struct WindowFailure(Arc<AtomicBool>);

impl WindowFailure {
    /// Whether the window recorded a failure.
    pub fn failed(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Records that the window is closing because it failed.
    fn record(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The window's side of a device loss: a flag the callback sets, and the failure it records.
pub(crate) struct DeviceLoss {
    lost: Arc<AtomicBool>,
    failure: WindowFailure,
}

impl DeviceLoss {
    /// No loss yet; a loss is recorded in `failure`.
    pub(crate) fn new(failure: WindowFailure) -> Self {
        Self {
            lost: Arc::new(AtomicBool::new(false)),
            failure,
        }
    }

    /// What the device-lost callback runs, on any thread: marks the loss and asks `ctx` for a
    /// frame, so a window waiting for input wakes and closes.
    pub(crate) fn on_lost(&self, ctx: &egui::Context) -> impl Fn() + Send + 'static {
        let lost = Arc::clone(&self.lost);
        let wake = ctx.clone();
        move || {
            lost.store(true, Ordering::Release);
            wake.request_repaint();
        }
    }

    /// Run every frame (`logic`, so a hidden window closes too): once the device is lost,
    /// records the failure and asks for the window to close, on every frame until it does.
    pub(crate) fn close_if_lost(&self, ctx: &egui::Context) {
        if self.lost.load(Ordering::Acquire) {
            self.failure.record();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{RawInput, ViewportCommand, ViewportId};

    /// Runs one frame of `loss` and says whether it asked the window to close.
    fn frame_closes(ctx: &egui::Context, loss: &DeviceLoss) -> bool {
        let mut out = ctx.run_ui(RawInput::default(), |ui| loss.close_if_lost(ui.ctx()));
        out.textures_delta.clear();
        out.viewport_output
            .get(&ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&ViewportCommand::Close))
    }

    #[test]
    fn a_window_closes_only_after_the_loss_and_records_the_failure() {
        let ctx = egui::Context::default();
        let failure = WindowFailure::default();
        let loss = DeviceLoss::new(failure.clone());
        assert!(!frame_closes(&ctx, &loss));
        assert!(!failure.failed());

        loss.on_lost(&ctx)();
        assert!(frame_closes(&ctx, &loss));
        assert!(failure.failed());
        // Until the window has closed, every frame asks again.
        assert!(frame_closes(&ctx, &loss));
    }

    #[test]
    fn the_callback_wakes_the_window_from_another_thread() {
        let ctx = egui::Context::default();
        let woken = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&woken);
        ctx.set_request_repaint_callback(move |_| seen.store(true, Ordering::SeqCst));
        let failure = WindowFailure::default();
        let loss = DeviceLoss::new(failure.clone());

        let callback = loss.on_lost(&ctx);
        std::thread::spawn(callback)
            .join()
            .expect("the callback thread");
        assert!(woken.load(Ordering::SeqCst), "no repaint was requested");
        // The callback only hands the loss over: the frame records the failure and closes.
        assert!(!failure.failed());
        assert!(frame_closes(&ctx, &loss));
        assert!(failure.failed());
    }
}
