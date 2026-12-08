//! Wayland activation: raise a client window, and hand the right to raise to another window.
//!
//! winit 0.30 on Wayland cannot raise an existing window: `focus_window` does nothing, and
//! `request_activation_token` sends no input serial, so compositors with focus stealing prevention ignore the
//! token. [`Activator`] is our own small xdg-activation client on eframe's Wayland connection: its objects live on
//! a private event queue, its own `wl_seat` keyboard and pointer learn the latest input serial on our surface, and
//! `xdg_activation_v1` turns that into a token (for another window to use) or uses a token to activate our surface.
//!
//! eframe's event loop reads the shared socket; libwayland routes our objects' events to our queue, and
//! [`Activator::pump`] only dispatches what is already there. It never reads the socket, so it never blocks and
//! never takes eframe's events. Only [`Activator::new`] blocks, for one registry roundtrip at window start.
//!
//! The connection is adopted from borrowed handles (valid for the call). Every later call that touches Wayland takes
//! the display handle again and proceeds only if it is the adopted display, so a handle to another live display is
//! refused. The check compares addresses, so it assumes one Wayland connection per process: a display freed and
//! another allocated at the same address, and a display and surface taken from different connections, are not
//! detected. The `Activator` stays on the window's thread (`!Send`, `!Sync`). [`Activator::close`] releases our
//! objects given the display; a plain drop has no display to use, so it leaks them instead.

use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::ptr::NonNull;

use raw_window_handle::{
    DisplayHandle, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use wayland_backend::client::{Backend, ObjectId, WaylandError};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{
    self, XdgActivationTokenV1,
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use crate::PlatformError;

/// The longest activation token, in bytes, that [`Activator`] passes on or accepts: the wire protocol's cap
/// (`jetty_protocol::MAX_ACTIVATION_TOKEN`, checked by `jetty_protocol::valid_activation_token`). jetty-platform
/// does not depend on jetty-protocol (standards §1.2), so the rule is repeated here; a jetty-ui test pins the two
/// together.
pub const MAX_ACTIVATION_TOKEN: usize = 256;

/// The `wl_seat` version we bind at most: 5 is the first with `wl_seat.release`, and `wl_keyboard.release` and
/// `wl_pointer.release` exist from 3, so every object we create can be released when the window closes.
const SEAT_VERSION: u32 = 5;

/// Our own view of eframe's Wayland connection: a private event queue on the foreign display, our own `wl_seat`
/// keyboard and pointer listeners (to learn the latest input serial on our surface), and `xdg_activation_v1`.
///
/// Every method takes the window's display handle (eframe's `Frame` implements `HasDisplayHandle`) and touches
/// Wayland only when it is the display this `Activator` was created on; with another display it does nothing (or
/// returns an error, for [`activate`](Self::activate)). It never closes or takes over eframe's connection and never
/// destroys the window's surface. It is `!Send` and `!Sync`: it stays on the window's thread.
///
/// Close it with [`close`](Self::close) while the window is open. Dropping it without `close` cannot prove the
/// display is still live, so it leaks our Wayland objects and queue instead of touching a possibly freed display:
/// harmless at exit (there is one `Activator` per window process), but our seat listeners keep queueing events
/// that nobody dispatches, so a window that drops an `Activator` and keeps running should `close` it instead.
///
/// ```compile_fail
/// fn on_another_thread<T: Send>() {}
/// on_another_thread::<jetty_platform::Activator>();
/// ```
/// ```compile_fail
/// fn shared_across_threads<T: Sync>() {}
/// shared_across_threads::<jetty_platform::Activator>();
/// ```
pub struct Activator {
    /// `None` once [`close`](Self::close) has released it (only `close` and `Drop` take it).
    session: Option<Session>,
    /// The adopted `wl_display`, only compared, never dereferenced.
    display: NonNull<c_void>,
    /// Keeps the `Activator` on the window's thread (`!Send`, `!Sync`), where the display is used.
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
    activation: XdgActivationV1,
    seats: Vec<Seat>,
    tracker: SerialTracker,
    /// The token request in flight, if any.
    pending: Option<XdgActivationTokenV1>,
    /// The token the compositor sent (already checked by [`check_token`]), until [`Activator::poll_token`] takes it.
    token: Option<String>,
}

/// One `wl_seat` global we bound, with the keyboard and pointer we created on it.
struct Seat {
    /// The global's registry name, also the seat's key in [`SerialTracker`].
    name: u32,
    proxy: WlSeat,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
}

impl Activator {
    /// None when the handles are not Wayland or the compositor lacks `xdg_activation_v1`.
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
        let Ok(activation) = globals.bind::<XdgActivationV1, _, _>(&qh, 1..=1, ()) else {
            // Not offered: nothing to do on this compositor. Leave nothing behind on the connection.
            globals.destroy();
            return Ok(None);
        };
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

    /// Starts a token request for our surface with the latest input serial and its seat.
    ///
    /// Without an input serial on our surface the request goes out without one; the compositor then decides
    /// whether the token may raise anything. A request still in flight is replaced. If the request cannot be sent
    /// (the connection is dead), [`poll_token`](Self::poll_token) stays `None`. Does nothing when `display` is not
    /// the adopted display.
    pub fn request_token(&mut self, display: &impl HasDisplayHandle) {
        let Some(_live) = self.proof(display) else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let state = &mut session.state;
        if let Some(old) = state.pending.take() {
            old.destroy();
        }
        let token = state.activation.get_activation_token(&session.qh, ());
        if let Some((serial, seat)) = state.tracker.latest()
            && let Some(seat) = state.seats.iter().find(|s| s.name == seat)
        {
            token.set_serial(serial, &seat.proxy);
        }
        token.set_surface(&state.surface);
        token.commit();
        state.pending = Some(token);
        let _ = session.flush("flush");
    }

    /// The token once the compositor answers; None while pending, and when `display` is not the adopted display
    /// (the token is kept for a call with the right one). A token the compositor sent that breaks the activation
    /// token rule is dropped, so this never returns one.
    pub fn poll_token(&mut self, display: &impl HasDisplayHandle) -> Option<String> {
        let _live = self.proof(display)?;
        self.session.as_mut()?.state.token.take()
    }

    /// Activates our surface with a token another client obtained.
    ///
    /// # Errors
    /// [`PlatformError::InvalidActivationToken`] (before any Wayland request) when the token is empty, longer than
    /// 256 bytes or not printable, non-space ASCII; [`PlatformError::Wayland`] when `display` is not the adopted
    /// display, the surface is gone or the connection failed.
    pub fn activate(
        &mut self,
        display: &impl HasDisplayHandle,
        token: &str,
    ) -> Result<(), PlatformError> {
        check_token(token)?;
        let not_live = || PlatformError::Wayland {
            context: "activate",
            message: "the display handle is not this window's Wayland display".to_owned(),
        };
        let _live = self.proof(display).ok_or_else(not_live)?;
        let session = self.session.as_mut().ok_or_else(not_live)?;
        let state = &session.state;
        if !state.surface.is_alive() {
            return Err(PlatformError::Wayland {
                context: "activate",
                message: "the window's surface is gone".to_owned(),
            });
        }
        state.activation.activate(token.to_owned(), &state.surface);
        session.flush("activate")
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

impl Drop for Activator {
    /// Without [`close`](Activator::close)'s proof that the display is live, touching our connection could use a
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
    /// [`Activator::close`], with the display proven live.
    fn drop(&mut self) {
        let state = &mut self.state;
        if let Some(token) = state.pending.take() {
            token.destroy();
        }
        for seat in state.seats.drain(..) {
            seat.release();
        }
        state.activation.destroy();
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

impl Seat {
    fn bind(registry: &WlRegistry, name: u32, version: u32, qh: &QueueHandle<State>) -> Self {
        Self {
            name,
            proxy: registry.bind::<WlSeat, _, _>(name, version.min(SEAT_VERSION), qh, name),
            keyboard: None,
            pointer: None,
        }
    }

    fn release(self) {
        if let Some(keyboard) = self.keyboard {
            release_keyboard(&keyboard);
        }
        if let Some(pointer) = self.pointer {
            release_pointer(&pointer);
        }
        if self.proxy.version() >= 5 {
            self.proxy.release();
        }
    }
}

fn release_keyboard(keyboard: &WlKeyboard) {
    if keyboard.version() >= 3 {
        keyboard.release();
    }
}

fn release_pointer(pointer: &WlPointer) {
    if pointer.version() >= 3 {
        pointer.release();
    }
}

/// A connection on eframe's `wl_display`, in guest mode: dropping it never closes the display.
#[allow(unsafe_code)]
fn guest_connection(_handle: &DisplayHandle<'_>, display: NonNull<c_void>) -> Connection {
    // SAFETY: `from_foreign_display` needs the `wl_display` to stay live while the backend exists. `display` comes
    // from `_handle`, a borrowed handle, so it is live now. Afterwards the backend is used only inside `Activator`
    // methods that first obtain a display handle with this same pointer and hold it for the call (`proof`), so the
    // display is live whenever we touch it; `Activator` is `!Send`, so that happens on the window's thread; and
    // without that proof the session is leaked, never dropped (`Drop for Activator`). The backend never escapes
    // (`Connection` and the queue hold it, both inside the `Activator`). Guest mode never calls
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

/// The activation token rule: non-empty, at most [`MAX_ACTIVATION_TOKEN`] bytes, every byte printable, non-space
/// ASCII (`0x21..=0x7e`). The protocol allows an absent token, never an empty one we would send.
fn check_token(token: &str) -> Result<(), PlatformError> {
    let valid = !token.is_empty()
        && token.len() <= MAX_ACTIVATION_TOKEN
        && token.bytes().all(|b| b.is_ascii_graphic());
    if valid {
        Ok(())
    } else {
        Err(PlatformError::InvalidActivationToken)
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    /// Seats that come and go after start (a seat added or removed at run time).
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == WlSeat::interface().name => {
                state.seats.push(Seat::bind(registry, name, version, qh));
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = state.seats.iter().position(|s| s.name == name) {
                    state.seats.swap_remove(i).release();
                    state.tracker.forget_seat(name);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, u32> for State {
    /// Keeps one keyboard and one pointer per seat while the seat has them.
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        name: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities { capabilities } = event else {
            return;
        };
        let caps = match capabilities {
            WEnum::Value(caps) => caps,
            // Bits this protocol version does not name: keep the ones it does.
            WEnum::Unknown(bits) => wl_seat::Capability::from_bits_truncate(bits),
        };
        let Some(entry) = state.seats.iter_mut().find(|s| s.name == *name) else {
            return;
        };
        let has_keyboard = caps.contains(wl_seat::Capability::Keyboard);
        match (&entry.keyboard, has_keyboard) {
            (None, true) => entry.keyboard = Some(seat.get_keyboard(qh, *name)),
            (Some(_), false) => {
                if let Some(keyboard) = entry.keyboard.take() {
                    release_keyboard(&keyboard);
                }
                state.tracker.leave(*name, Device::Keyboard);
            }
            _ => {}
        }
        let has_pointer = caps.contains(wl_seat::Capability::Pointer);
        match (&entry.pointer, has_pointer) {
            (None, true) => entry.pointer = Some(seat.get_pointer(qh, *name)),
            (Some(_), false) => {
                if let Some(pointer) = entry.pointer.take() {
                    release_pointer(&pointer);
                }
                state.tracker.leave(*name, Device::Pointer);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, u32> for State {
    /// Focus on our surface and key presses (the keymap fd, an `OwnedFd`, is closed on drop).
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        seat: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter {
                serial, surface, ..
            } if surface == state.surface => {
                state.tracker.enter(*seat, Device::Keyboard, serial);
            }
            wl_keyboard::Event::Leave { surface, .. } if surface == state.surface => {
                state.tracker.leave(*seat, Device::Keyboard);
            }
            wl_keyboard::Event::Key {
                serial,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => state.tracker.input(*seat, Device::Keyboard, serial),
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, u32> for State {
    /// Focus on our surface and button presses.
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        seat: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial, surface, ..
            } if surface == state.surface => {
                state.tracker.enter(*seat, Device::Pointer, serial);
            }
            wl_pointer::Event::Leave { surface, .. } if surface == state.surface => {
                state.tracker.leave(*seat, Device::Pointer);
            }
            wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => state.tracker.input(*seat, Device::Pointer, serial),
            _ => {}
        }
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
    /// `xdg_activation_v1` has no events.
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for State {
    /// The compositor's answer to [`Activator::request_token`]; answers to a replaced request are dropped.
    fn event(
        state: &mut Self,
        token: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let xdg_activation_token_v1::Event::Done { token: value } = event else {
            return;
        };
        if state.pending.as_ref() == Some(token) {
            state.pending = None;
            token.destroy();
            // Tokens are checked before any use: one that breaks the rule is dropped, never handed on.
            state.token = check_token(&value).is_ok().then_some(value);
        }
    }
}

/// Which of a seat's devices an event came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Device {
    Keyboard,
    Pointer,
}

/// The latest input serial on our surface and its seat, from enter, key and button events.
///
/// A device counts while it focuses our surface (from its enter to its leave); its serial is that of its latest
/// enter or press. The latest of those, by arrival, wins: serials are per seat, so their values do not order
/// events across seats. Pure bookkeeping, keyed by the seat's registry name.
#[derive(Debug, Default)]
pub(crate) struct SerialTracker {
    /// One entry per device that focuses our surface (a handful at most).
    focused: Vec<Focused>,
    /// Arrival order of the events, for "latest".
    clock: u64,
}

#[derive(Debug)]
struct Focused {
    seat: u32,
    device: Device,
    serial: u32,
    /// When `serial` arrived, by [`SerialTracker::clock`].
    at: u64,
}

impl SerialTracker {
    /// The device entered our surface with `serial`.
    pub(crate) fn enter(&mut self, seat: u32, device: Device, serial: u32) {
        self.clock += 1;
        let at = self.clock;
        match self.find(seat, device) {
            Some(f) => {
                f.serial = serial;
                f.at = at;
            }
            None => self.focused.push(Focused {
                seat,
                device,
                serial,
                at,
            }),
        }
    }

    /// A press on the device; counted only while it focuses our surface.
    pub(crate) fn input(&mut self, seat: u32, device: Device, serial: u32) {
        self.clock += 1;
        let at = self.clock;
        if let Some(f) = self.find(seat, device) {
            f.serial = serial;
            f.at = at;
        }
    }

    /// The device left our surface (or the seat lost it): its serial no longer counts.
    pub(crate) fn leave(&mut self, seat: u32, device: Device) {
        self.focused
            .retain(|f| (f.seat, f.device) != (seat, device));
    }

    /// The seat is gone: none of its serials count.
    pub(crate) fn forget_seat(&mut self, seat: u32) {
        self.focused.retain(|f| f.seat != seat);
    }

    /// `(serial, seat)` of the latest enter or press on our surface, if a device still focuses it.
    pub(crate) fn latest(&self) -> Option<(u32, u32)> {
        self.focused
            .iter()
            .max_by_key(|f| f.at)
            .map(|f| (f.serial, f.seat))
    }

    fn find(&mut self, seat: u32, device: Device) -> Option<&mut Focused> {
        self.focused
            .iter_mut()
            .find(|f| f.seat == seat && f.device == device)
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
                matches!(Activator::new(&Handles(display)), Ok(None)),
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

    #[test]
    fn check_token_applies_the_protocol_rule() {
        let longest = "a".repeat(256);
        for good in ["x", "kwin-12345_abc.DEF~!", longest.as_str()] {
            assert!(check_token(good).is_ok(), "{good:?} is a valid token");
        }
        let too_long = "a".repeat(257);
        for bad in [
            "",
            " ",
            "has space",
            "tab\there",
            "new\nline",
            "nul\0",
            "\u{7f}",
            "caf\u{e9}",
            too_long.as_str(),
        ] {
            assert!(
                matches!(check_token(bad), Err(PlatformError::InvalidActivationToken)),
                "{bad:?} is refused"
            );
        }
    }

    #[test]
    fn serial_tracker_keeps_latest() {
        const SEAT_A: u32 = 10;
        const SEAT_B: u32 = 11;
        let mut t = SerialTracker::default();
        assert_eq!(t.latest(), None, "no input yet");

        // Input from a device that has not entered our surface is not ours.
        t.input(SEAT_A, Device::Keyboard, 1);
        assert_eq!(
            t.latest(),
            None,
            "a key without keyboard focus on our surface"
        );

        t.enter(SEAT_A, Device::Keyboard, 5);
        assert_eq!(t.latest(), Some((5, SEAT_A)), "keyboard enter");
        t.input(SEAT_A, Device::Keyboard, 6);
        assert_eq!(t.latest(), Some((6, SEAT_A)), "a key press after enter");

        t.enter(SEAT_B, Device::Pointer, 20);
        t.input(SEAT_B, Device::Pointer, 21);
        assert_eq!(
            t.latest(),
            Some((21, SEAT_B)),
            "the latest event wins, with its seat"
        );

        // A later key on seat A wins over the pointer, whatever the serial values (they are per seat).
        t.input(SEAT_A, Device::Keyboard, 7);
        assert_eq!(
            t.latest(),
            Some((7, SEAT_A)),
            "latest by arrival, not by serial value"
        );

        // Leave clears that device's serial; the other focused device's latest serial remains.
        t.leave(SEAT_A, Device::Keyboard);
        assert_eq!(
            t.latest(),
            Some((21, SEAT_B)),
            "keyboard left: the pointer's serial remains"
        );
        t.input(SEAT_A, Device::Keyboard, 8);
        assert_eq!(
            t.latest(),
            Some((21, SEAT_B)),
            "a key after the keyboard left is not ours"
        );
        t.leave(SEAT_B, Device::Pointer);
        assert_eq!(t.latest(), None, "everything left");

        // A removed seat takes its serials with it.
        t.enter(SEAT_A, Device::Pointer, 30);
        t.forget_seat(SEAT_A);
        assert_eq!(t.latest(), None, "seat removed");
    }
}
