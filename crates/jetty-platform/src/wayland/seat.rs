//! The window's seats: every `wl_seat` we bind, with a keyboard and a pointer on each, and the latest input serial
//! on our surface ([`SerialTracker`]) that activation tokens carry.
//!
//! The seats follow the registry (a seat added or removed at run time) and their capabilities. The keyboard
//! dispatch below is where a seat's keyboard events are handled: focus and presses feed the serial tracker, and the
//! keymap, modifiers, focus and keys feed the key tap ([`super::keys`]). Nothing here blocks or reads the socket;
//! the one file read is the keymap's, a positioned read of the file the compositor sent.

use std::fs::File;

use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use super::State;
use super::keys::{KeymapError, read_keymap};
use crate::keys::KeyAction;

/// The `wl_seat` version we bind at most: 5 is the first with `wl_seat.release`, and `wl_keyboard.release` and
/// `wl_pointer.release` exist from 3, so every object we create can be released when the window closes. Below 10, so
/// the compositor sends no repeated key events: one press and one release per key.
const SEAT_VERSION: u32 = 5;

/// One `wl_seat` global we bound, with the keyboard and pointer we created on it.
pub(super) struct Seat {
    /// The global's registry name, also the seat's key in [`SerialTracker`].
    pub(super) name: u32,
    pub(super) proxy: WlSeat,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
}

impl Seat {
    pub(super) fn bind(
        registry: &WlRegistry,
        name: u32,
        version: u32,
        qh: &QueueHandle<State>,
    ) -> Self {
        Self {
            name,
            proxy: registry.bind::<WlSeat, _, _>(name, version.min(SEAT_VERSION), qh, name),
            keyboard: None,
            pointer: None,
        }
    }

    pub(super) fn release(self) {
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
                    state.keys.forget(name);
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
                state.keys.forget(*name);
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
    /// The keymap (read, then its fd, an `OwnedFd`, closed on drop), modifiers, focus on our surface and keys.
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        seat: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                let keymap = match format {
                    WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) => {
                        read_keymap(&File::from(fd), size)
                    }
                    _ => Err(KeymapError::Format),
                };
                match keymap {
                    Ok(keymap) => state.keys.keymap(*seat, &keymap),
                    Err(why) => state.keys.keymap_unusable(*seat, &why),
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => state
                .keys
                .modifiers(*seat, mods_depressed, mods_latched, mods_locked, group),
            wl_keyboard::Event::Enter {
                serial, surface, ..
            } if surface == state.surface => {
                state.tracker.enter(*seat, Device::Keyboard, serial);
                state.keys.enter(*seat);
            }
            wl_keyboard::Event::Leave { surface, .. } if surface == state.surface => {
                state.tracker.leave(*seat, Device::Keyboard);
                state.keys.leave(*seat);
            }
            wl_keyboard::Event::Key {
                serial,
                key,
                state: WEnum::Value(key_state),
                ..
            } => {
                let action = match key_state {
                    wl_keyboard::KeyState::Pressed => {
                        state.tracker.input(*seat, Device::Keyboard, serial);
                        KeyAction::Press
                    }
                    wl_keyboard::KeyState::Released => KeyAction::Release,
                    // `repeated` needs `wl_keyboard` 10; we bind at most 5 (`SEAT_VERSION`).
                    _ => return,
                };
                state.keys.key(*seat, key, action);
            }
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
    use super::*;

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
