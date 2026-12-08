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

use std::ffi::c_void;
use std::io;
use std::ptr::NonNull;

use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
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

/// The longest activation token we pass on: the wire protocol's cap (`jetty_protocol::MAX_ACTIVATION_TOKEN`,
/// checked by `jetty_protocol::valid_activation_token`). jetty-platform does not depend on jetty-protocol
/// (standards §1.2), so the rule is repeated here; keep the two in step.
const MAX_ACTIVATION_TOKEN: usize = 256;

/// The `wl_seat` version we bind at most: 5 is the first with `wl_seat.release`, and `wl_keyboard.release` and
/// `wl_pointer.release` exist from 3, so every object we create can be released when the window closes.
const SEAT_VERSION: u32 = 5;

/// Our own view of eframe's Wayland connection: a private event queue on the foreign display, our own `wl_seat`
/// keyboard and pointer listeners (to learn the latest input serial on our surface), and `xdg_activation_v1`.
///
/// Create it on the window's thread from the window's live handles, call [`pump`](Self::pump) once per frame on
/// that thread, and drop it before the window (eframe drops the app before its event loop, which owns the
/// connection). It never closes or takes over eframe's connection, and it never destroys the window's surface.
pub struct Activator {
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
    /// The token the compositor sent, until [`Activator::poll_token`] takes it.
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
    /// The handles must be a live window's, on its thread (eframe's `HasDisplayHandle` and `HasWindowHandle`), and
    /// the window must outlive the `Activator` (see the type docs). Blocks for one registry roundtrip.
    ///
    /// # Errors
    /// [`PlatformError::Wayland`] when the roundtrip fails or the window handle is not a `wl_surface`.
    pub fn new(
        display: RawDisplayHandle,
        window: RawWindowHandle,
    ) -> Result<Option<Self>, PlatformError> {
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) =
            (display, window)
        else {
            return Ok(None);
        };
        let conn = guest_connection(display.display);
        let surface = foreign_surface(&conn, window.surface)?;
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
        let activator = Self {
            conn,
            queue,
            qh,
            globals: Some(globals),
            state,
        };
        // Not fatal: eframe's loop flushes before it next waits.
        let _ = activator.flush("flush");
        Ok(Some(activator))
    }

    /// Once per frame: dispatches our queue without blocking (events eframe's loop already read from the socket).
    pub fn pump(&mut self) {
        // A dispatch error means the connection is dead; libwayland keeps it, and the next `activate` reports it
        // from its flush. eframe's own loop fails on the same connection.
        let _ = self.queue.dispatch_pending(&mut self.state);
    }

    /// Starts a token request for our surface with the latest input serial and its seat.
    ///
    /// Without an input serial on our surface the request goes out without one; the compositor then decides
    /// whether the token may raise anything. A request still in flight is replaced. If the request cannot be sent
    /// (the connection is dead), [`poll_token`](Self::poll_token) stays `None`.
    pub fn request_token(&mut self) {
        if let Some(old) = self.state.pending.take() {
            old.destroy();
        }
        let token = self.state.activation.get_activation_token(&self.qh, ());
        if let Some((serial, seat)) = self.state.tracker.latest()
            && let Some(seat) = self.state.seats.iter().find(|s| s.name == seat)
        {
            token.set_serial(serial, &seat.proxy);
        }
        token.set_surface(&self.state.surface);
        token.commit();
        self.state.pending = Some(token);
        let _ = self.flush("flush");
    }

    /// The token once the compositor answers; None while pending.
    pub fn poll_token(&mut self) -> Option<String> {
        self.state.token.take()
    }

    /// Activates our surface with a token another client obtained.
    ///
    /// # Errors
    /// [`PlatformError::InvalidActivationToken`] (before any Wayland request) when the token is empty, longer than
    /// 256 bytes or not printable, non-space ASCII; [`PlatformError::Wayland`] when the surface is gone or the
    /// connection failed.
    pub fn activate(&mut self, token: &str) -> Result<(), PlatformError> {
        check_token(token)?;
        if !self.state.surface.is_alive() {
            return Err(PlatformError::Wayland {
                context: "activate",
                message: "the window's surface is gone".to_owned(),
            });
        }
        self.state
            .activation
            .activate(token.to_owned(), &self.state.surface);
        self.flush("activate")
    }

    /// Sends our requests now. A full socket is not an error: eframe's loop flushes before it next waits.
    fn flush(&self, context: &'static str) -> Result<(), PlatformError> {
        match self.conn.flush() {
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            other => other.map_err(|e| wayland_error(context, &e)),
        }
    }
}

impl Drop for Activator {
    /// Destroys every object we created (never the surface), so the compositor sends nothing more to a queue that
    /// is about to go; the guest backend then forgets its proxies and leaves the connection open.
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
fn guest_connection(display: NonNull<c_void>) -> Connection {
    // SAFETY: `from_foreign_display` needs the `wl_display` to stay live while the backend exists. The pointer is
    // the display of a live eframe window (`new`'s contract: a live window's handle, on its thread), and the
    // window, and so winit's connection, outlives the `Activator`, which owns the only clone of this backend
    // (`Connection` and the queue hold it; neither escapes). Guest mode never calls `wl_display_disconnect`, and
    // `Drop` destroys our objects first, as `from_foreign_display`'s docs ask.
    let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
    Connection::from_backend(backend)
}

/// A proxy for the window's own `wl_surface`, which winit created and manages; we only name it in requests.
#[allow(unsafe_code)]
fn foreign_surface(
    conn: &Connection,
    surface: NonNull<c_void>,
) -> Result<WlSurface, PlatformError> {
    // SAFETY: `from_ptr` needs a valid `wl_proxy` for as long as it runs: the pointer is the live surface of the
    // eframe window whose handle we were given, on its thread, so winit cannot destroy it concurrently. It checks
    // the proxy's class is `wl_surface` (an error, not UB, otherwise). Afterwards the id is not a raw pointer use:
    // winit's surface is managed by the same wayland-backend, so the id carries winit's liveness flag and every
    // later request through it fails cleanly once winit destroys the surface.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) }
        .map_err(|e| wayland_error("window surface", &e))?;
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
            state.token = Some(value);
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

    use raw_window_handle::{XcbWindowHandle, XlibDisplayHandle, XlibWindowHandle};

    use super::*;

    #[test]
    fn non_wayland_handles_give_none() {
        let display = RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0));
        let xlib = RawWindowHandle::Xlib(XlibWindowHandle::new(7));
        assert!(
            matches!(Activator::new(display, xlib), Ok(None)),
            "an Xlib pair is not Wayland"
        );
        let xcb = RawWindowHandle::Xcb(XcbWindowHandle::new(NonZeroU32::MIN));
        assert!(
            matches!(Activator::new(display, xcb), Ok(None)),
            "an Xlib display with an Xcb window is not Wayland"
        );
    }

    #[test]
    fn activate_checks_the_token() {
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
