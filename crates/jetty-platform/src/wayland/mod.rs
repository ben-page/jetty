//! The window's Wayland session: our own view of eframe's Wayland connection, with two capabilities, activation
//! ([`activation`]: raise a client window, hand the right to raise to another window) and the key tap ([`keys`]:
//! what the toolkit drops from the keyboard).
//!
//! [`WaylandSession`] holds objects on a private event queue on eframe's `wl_display`. [`seat`] binds every
//! `wl_seat` with its keyboard and pointer and learns the latest input serial on our surface; `xdg_activation_v1`
//! (when the compositor offers it) turns that into a token, or uses a token to activate our surface. Each keyboard's
//! keymap, modifiers and keys also feed the key tap, which [`WaylandSession::keys`] hands out.
//!
//! eframe's event loop reads the shared socket; libwayland routes our objects' events to our queue, and
//! [`WaylandSession::pump`] only dispatches what is already there. It never reads the socket, so it never blocks and
//! never takes eframe's events. Only [`WaylandSession::new`] blocks, for one registry roundtrip at window start.
//!
//! The connection is adopted from borrowed handles (valid for the call). Every later call that touches Wayland takes
//! the display handle again and proceeds only if it is the adopted display, so a handle to another live display is
//! refused. The check compares addresses, so it assumes one Wayland connection per process: a display freed and
//! another allocated at the same address, and a display and surface taken from different connections, are not
//! detected. The `WaylandSession` stays on the window's thread (`!Send`, `!Sync`). [`WaylandSession::close`]
//! releases our objects given the display; a plain drop has no display to use, so it leaks them instead.

mod activation;
mod keys;
mod seat;

use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::ptr::NonNull;

use raw_window_handle::{
    DisplayHandle, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use wayland_backend::client::{Backend, ObjectId, WaylandError};
use wayland_client::globals::{GlobalList, registry_queue_init};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::XdgActivationTokenV1;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use self::keys::KeyTaps;
use self::seat::{Seat, SerialTracker};
use crate::PlatformError;
use crate::keys::{KeyTap, NoKeyTap};

pub use self::activation::MAX_ACTIVATION_TOKEN;

/// Our own view of eframe's Wayland connection: a private event queue on the foreign display, our own `wl_seat`
/// keyboard and pointer listeners (to learn the latest input serial on our surface, and to tap the keyboard), and,
/// when the compositor offers it, `xdg_activation_v1`. The session has two capabilities: activation
/// ([`can_activate`](Self::can_activate)) and the key tap ([`keys`](Self::keys)).
///
/// Every method takes the window's display handle (eframe's `Frame` implements `HasDisplayHandle`) and touches
/// Wayland only when it is the display this `WaylandSession` was created on; with another display it does nothing (or
/// returns an error, for [`activate`](Self::activate)). It never closes or takes over eframe's connection and never
/// destroys the window's surface. It is `!Send` and `!Sync`: it stays on the window's thread.
///
/// Close it with [`close`](Self::close) while the window is open. Dropping it without `close` cannot prove the
/// display is still live, so it leaks our Wayland objects and queue instead of touching a possibly freed display:
/// harmless at exit (there is one `WaylandSession` per window process), but our seat listeners keep queueing events
/// that nobody dispatches, so a window that drops a `WaylandSession` and keeps running should `close` it instead.
///
/// ```compile_fail
/// fn on_another_thread<T: Send>() {}
/// on_another_thread::<jetty_platform::WaylandSession>();
/// ```
/// ```compile_fail
/// fn shared_across_threads<T: Sync>() {}
/// shared_across_threads::<jetty_platform::WaylandSession>();
/// ```
pub struct WaylandSession {
    /// `None` once [`close`](Self::close) has released it (only `close` and `Drop` take it).
    session: Option<Session>,
    /// The adopted `wl_display`, only compared, never dereferenced.
    display: NonNull<c_void>,
    /// What [`keys`](Self::keys) hands out once the session is gone (only inside `close` and `Drop`).
    no_keys: NoKeyTap,
    /// Keeps the `WaylandSession` on the window's thread (`!Send`, `!Sync`), where the display is used.
    _thread_bound: PhantomData<*const ()>,
}

/// Our objects on the foreign connection.
struct Session {
    conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    /// Kept so the registry keeps telling us about seats; `Option` so `Drop` can hand it to `destroy`.
    globals: Option<GlobalList>,
    state: State,
}

/// What our event queue's handlers update.
struct State {
    /// The window's own surface (winit's object; we only name it in requests).
    surface: WlSurface,
    /// `None` when the compositor does not offer `xdg_activation_v1`.
    activation: Option<XdgActivationV1>,
    seats: Vec<Seat>,
    tracker: SerialTracker,
    /// The token request in flight, if any.
    pending: Option<XdgActivationTokenV1>,
    /// The token the compositor sent (already checked by `activation`'s `check_token`), until
    /// [`WaylandSession::poll_token`] takes it.
    token: Option<String>,
    /// The key tap, fed by every seat's keyboard.
    keys: KeyTaps,
}

impl WaylandSession {
    /// None when the handles are not Wayland. A session whenever both are, whether or not the compositor offers
    /// `xdg_activation_v1` (see [`can_activate`](Self::can_activate)).
    ///
    /// `handles` is the window (eframe's `Frame`); call it on the window's thread. Blocks for one registry
    /// roundtrip.
    ///
    /// # Errors
    /// [`PlatformError::Wayland`] when a handle is unavailable, the roundtrip fails, or the window handle is not a
    /// `wl_surface` that winit's wayland-backend manages.
    pub fn new(
        handles: &(impl HasDisplayHandle + HasWindowHandle),
    ) -> Result<Option<Self>, PlatformError> {
        // Both borrowed handles stay alive for the whole call: the pointers they carry are valid until we return.
        let display_handle = handles
            .display_handle()
            .map_err(|e| wayland_error("display handle", &e))?;
        if !matches!(display_handle.as_raw(), RawDisplayHandle::Wayland(_)) {
            return Ok(None);
        }
        let window_handle = handles
            .window_handle()
            .map_err(|e| wayland_error("window handle", &e))?;
        let Some((display, surface)) =
            wayland_pair(display_handle.as_raw(), window_handle.as_raw())
        else {
            return Ok(None);
        };
        let conn = guest_connection(&display_handle, display);
        let surface = foreign_surface(&conn, &window_handle, surface)?;
        let (globals, queue) = registry_queue_init::<State>(&conn)
            .map_err(|e| wayland_error("registry roundtrip", &e))?;
        let qh = queue.handle();
        // Not offered on every compositor: the session then has no activation, and nothing is left behind for it.
        let activation = globals.bind::<XdgActivationV1, _, _>(&qh, 1..=1, ()).ok();
        // A copy, so no lock on the list is held while we send requests (once, at window start).
        let seats = globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|g| g.interface == WlSeat::interface().name)
            .map(|g| Seat::bind(globals.registry(), g.name, g.version, &qh))
            .collect();
        let state = State {
            surface,
            activation,
            seats,
            tracker: SerialTracker::default(),
            pending: None,
            token: None,
            keys: KeyTaps::default(),
        };
        let session = Session {
            conn,
            queue,
            qh,
            globals: Some(globals),
            state,
        };
        // Not fatal: eframe's loop flushes before it next waits.
        let _ = session.flush("flush");
        Ok(Some(Self {
            session: Some(session),
            display,
            no_keys: NoKeyTap,
            _thread_bound: PhantomData,
        }))
    }

    /// Once per frame: dispatches our queue without blocking (events eframe's loop already read from the socket).
    /// Does nothing when `display` is not the adopted display.
    pub fn pump(&mut self, display: &impl HasDisplayHandle) {
        let Some(_live) = self.proof(display) else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        // A dispatch error means the connection is dead; libwayland keeps it, and the next `activate` reports it
        // from its flush. eframe's own loop fails on the same connection.
        let _ = session.queue.dispatch_pending(&mut session.state);
    }

    /// The key tap: the keypad records and modifiers that [`pump`](Self::pump) dispatched from our keyboards. Its
    /// `drain` and `mods_now` touch no Wayland object, so this takes no display handle.
    pub fn keys(&mut self) -> &mut dyn KeyTap {
        match self.session.as_mut() {
            Some(session) => &mut session.state.keys,
            None => &mut self.no_keys,
        }
    }

    /// Destroys our Wayland objects and queue, after checking that `display` is the adopted display (so it is
    /// live). With another display it leaks them, as a plain drop does (see the type docs).
    pub fn close(mut self, display: &impl HasDisplayHandle) {
        if let Some(_live) = self.proof(display) {
            drop(self.session.take());
        }
    }

    /// `display`'s handle if it is the adopted display: holding it keeps that display live (the handle's borrow
    /// guarantees validity) while we use our connection.
    fn proof<'d>(&self, display: &'d impl HasDisplayHandle) -> Option<DisplayHandle<'d>> {
        let handle = display.display_handle().ok()?;
        is_display(handle.as_raw(), self.display).then_some(handle)
    }
}

impl Drop for WaylandSession {
    /// Without [`close`](WaylandSession::close)'s proof that the display is live, touching our connection could use a
    /// freed `wl_display`, so the session is leaked (see the type docs).
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            std::mem::forget(session);
        }
    }
}

impl Session {
    /// Sends our requests now. A full socket is not an error: eframe's loop flushes before it next waits.
    fn flush(&self, context: &'static str) -> Result<(), PlatformError> {
        match self.conn.flush() {
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            other => other.map_err(|e| wayland_error(context, &e)),
        }
    }
}

impl Drop for Session {
    /// Destroys every object we created (never the surface), so the compositor sends nothing more to a queue that
    /// is about to go; the guest backend then forgets its proxies and leaves the connection open. Runs only from
    /// [`WaylandSession::close`], with the display proven live.
    fn drop(&mut self) {
        let state = &mut self.state;
        if let Some(token) = state.pending.take() {
            token.destroy();
        }
        for seat in state.seats.drain(..) {
            seat.release();
        }
        if let Some(activation) = state.activation.take() {
            activation.destroy();
        }
        if let Some(globals) = self.globals.take() {
            globals.destroy();
        }
        let _ = self.conn.flush();
    }
}

/// The display and surface pointers when both handles are Wayland; `None` for any other pair. Pure: the pointers
/// are not dereferenced.
fn wayland_pair(
    display: RawDisplayHandle,
    window: RawWindowHandle,
) -> Option<(NonNull<c_void>, NonNull<c_void>)> {
    match (display, window) {
        (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => Some((d.display, w.surface)),
        _ => None,
    }
}

/// Whether `handle` is the Wayland display at `adopted`. Pure: compares pointers, dereferences nothing.
fn is_display(handle: RawDisplayHandle, adopted: NonNull<c_void>) -> bool {
    matches!(handle, RawDisplayHandle::Wayland(d) if d.display == adopted)
}

/// A connection on eframe's `wl_display`, in guest mode: dropping it never closes the display.
#[allow(unsafe_code)]
fn guest_connection(_handle: &DisplayHandle<'_>, display: NonNull<c_void>) -> Connection {
    // SAFETY: `from_foreign_display` needs the `wl_display` to stay live while the backend exists. `display` comes
    // from `_handle`, a borrowed handle, so it is live now. Afterwards the backend is used only inside `WaylandSession`
    // methods that first obtain a display handle with this same pointer and hold it for the call (`proof`), so the
    // display is live whenever we touch it; `WaylandSession` is `!Send`, so that happens on the window's thread; and
    // without that proof the session is leaked, never dropped (`Drop for WaylandSession`). The backend never escapes
    // (`Connection` and the queue hold it, both inside the `WaylandSession`). Guest mode never calls
    // `wl_display_disconnect`, and `close` destroys our objects first, as `from_foreign_display`'s docs ask.
    let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
    Connection::from_backend(backend)
}

/// A proxy for the window's own `wl_surface`, which winit created and manages; we only name it in requests.
#[allow(unsafe_code)]
fn foreign_surface(
    conn: &Connection,
    _handle: &raw_window_handle::WindowHandle<'_>,
    surface: NonNull<c_void>,
) -> Result<WlSurface, PlatformError> {
    // SAFETY: `from_ptr` needs a valid `wl_proxy` for as long as it runs: `surface` comes from `_handle`, a borrowed
    // window handle held by our caller for the call, so the surface is live and winit (on this thread) cannot
    // destroy it meanwhile. `from_ptr` checks the proxy's class is `wl_surface` (an error, not UB, otherwise).
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) }
        .map_err(|e| wayland_error("window surface", &e))?;
    // After this call the raw pointer is never used unguarded: a proxy managed by wayland-rs (winit's, through the
    // same wayland-backend build) gives the id winit's liveness flag, so requests through it fail cleanly once
    // winit destroys the surface. An unmanaged proxy has no flag (`is_alive` would always say yes) and no object
    // data, so we refuse it.
    if conn.get_object_data(id.clone()).is_err() {
        return Err(PlatformError::Wayland {
            context: "window surface",
            message: "the surface is not managed by this wayland-backend build".to_owned(),
        });
    }
    WlSurface::from_id(conn, id).map_err(|e| wayland_error("window surface", &e))
}

fn wayland_error(context: &'static str, e: &dyn std::fmt::Display) -> PlatformError {
    PlatformError::Wayland {
        context,
        message: e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use raw_window_handle::{
        HandleError, WaylandDisplayHandle, WaylandWindowHandle, XcbWindowHandle, XlibDisplayHandle,
        XlibWindowHandle,
    };

    use super::*;

    /// Handles without pointers, so safe code can build them: a non-Wayland display, and no window at all (a
    /// non-Wayland display must give `None` before the window is even asked for).
    struct Handles(DisplayHandle<'static>);

    impl HasDisplayHandle for Handles {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(self.0)
        }
    }

    impl HasWindowHandle for Handles {
        fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    fn wayland_display(p: NonNull<c_void>) -> RawDisplayHandle {
        RawDisplayHandle::Wayland(WaylandDisplayHandle::new(p))
    }

    #[test]
    fn non_wayland_handles_give_none() {
        for display in [
            DisplayHandle::windows(),
            DisplayHandle::web(),
            DisplayHandle::appkit(),
        ] {
            assert!(
                matches!(WaylandSession::new(&Handles(display)), Ok(None)),
                "{display:?} is not Wayland"
            );
        }
    }

    #[test]
    fn only_a_wayland_pair_is_adopted() {
        // Raw handles: never dereferenced here, so dangling pointers are fine (and safe to build).
        let display = NonNull::<u8>::dangling().cast::<c_void>();
        let surface = NonNull::<u16>::dangling().cast::<c_void>();
        let wl_window = RawWindowHandle::Wayland(WaylandWindowHandle::new(surface));
        let xlib_display = RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0));
        let xlib_window = RawWindowHandle::Xlib(XlibWindowHandle::new(7));
        let xcb_window = RawWindowHandle::Xcb(XcbWindowHandle::new(NonZeroU32::MIN));
        assert_eq!(
            wayland_pair(wayland_display(display), wl_window),
            Some((display, surface)),
            "a Wayland pair"
        );
        assert_eq!(
            wayland_pair(wayland_display(display), xlib_window),
            None,
            "Wayland display, Xlib window"
        );
        assert_eq!(
            wayland_pair(wayland_display(display), xcb_window),
            None,
            "Wayland display, Xcb window"
        );
        assert_eq!(
            wayland_pair(xlib_display, wl_window),
            None,
            "Xlib display, Wayland window"
        );
        assert_eq!(
            wayland_pair(xlib_display, xlib_window),
            None,
            "an Xlib pair"
        );
    }

    #[test]
    fn only_the_adopted_display_is_live() {
        let adopted = NonNull::<u8>::dangling().cast::<c_void>();
        let other = NonNull::<u32>::dangling().cast::<c_void>();
        assert_ne!(adopted, other, "the test needs two distinct pointers");
        assert!(
            is_display(wayland_display(adopted), adopted),
            "the adopted display"
        );
        assert!(
            !is_display(wayland_display(other), adopted),
            "another Wayland display"
        );
        assert!(
            !is_display(
                RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0)),
                adopted
            ),
            "an X11 display"
        );
    }
}
