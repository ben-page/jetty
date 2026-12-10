//! The GPU harness shared by the GPU tests (`tests/gpu_smoke.rs`) and the GPU bench
//! (`benches/prepare.rs`, which pulls this file in with `#[path]`): a headless device on the
//! default adapter. Without one it panics, naming what is missing; it never skips.

use egui_wgpu::wgpu;
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

/// Wakes the thread that is blocked in [`block_on`].
struct ThreadWaker(std::thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `f` to completion on this thread.
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = Box::pin(f);
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

/// A headless device and its queue on the default adapter. Panics, naming what is missing, when
/// the machine has no adapter or the adapter gives no device.
pub fn headless_device() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .unwrap_or_else(|e| panic!("needs a GPU: no wgpu adapter ({e})"));
    block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .unwrap_or_else(|e| panic!("needs a GPU: the adapter gave no device ({e})"))
}
