//! Adapter: a `/dev/uinput` virtual keyboard implementing [`Keyboard`].
//!
//! The device registers only the two keys the probe ever types (`.` and
//! Backspace), so it cannot type anything else even through a bug. Dropping
//! [`UinputKeyboard`] closes `/dev/uinput`, which makes the kernel destroy the
//! device.

use std::io;
use std::time::Instant;

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventType, InputEvent, KeyCode, SynchronizationCode};

use crate::probe::{Key, Keyboard, KeyboardError, ProbeError};

/// Name the virtual device shows up with (e.g. in `libinput list-devices`).
pub const DEVICE_NAME: &str = "latency-probe";

/// The evdev key code for `key`.
fn key_code(key: Key) -> KeyCode {
    match key {
        Key::Dot => KeyCode::KEY_DOT,
        Key::Backspace => KeyCode::KEY_BACKSPACE,
    }
}

/// The events for one tap of `key`: press, `SYN_REPORT`, release, `SYN_REPORT`.
///
/// Pure, so the exact sequence is unit-tested without a device.
#[must_use]
pub fn tap_events(key: Key) -> [InputEvent; 4] {
    let code = key_code(key).code();
    let syn = InputEvent::new(
        EventType::SYNCHRONIZATION.0,
        SynchronizationCode::SYN_REPORT.0,
        0,
    );
    [
        InputEvent::new(EventType::KEY.0, code, 1),
        syn,
        InputEvent::new(EventType::KEY.0, code, 0),
        syn,
    ]
}

/// A virtual keyboard on `/dev/uinput` that can type only `.` and Backspace.
///
/// Implements [`Keyboard`]: each [`tap`](Keyboard::tap) writes press and
/// release in one `write(2)`, so a key is never left held. Dropping it
/// destroys the device.
///
/// The compositor needs a moment to pick up a new input device; keys typed
/// immediately after [`UinputKeyboard::new`] may be lost, so callers should
/// let it settle (a few hundred milliseconds) before the first tap.
pub struct UinputKeyboard {
    device: VirtualDevice,
}

/// A uinput failure at `context`, as a [`ProbeError`].
fn uinput(context: &'static str, source: io::Error) -> ProbeError {
    KeyboardError::Uinput { context, source }.into()
}

impl UinputKeyboard {
    /// Creates the virtual device "latency-probe" with keys `KEY_DOT` and
    /// `KEY_BACKSPACE` only.
    ///
    /// # Errors
    /// [`ProbeError::Keyboard`] if `/dev/uinput` is missing or not writable,
    /// or the kernel refuses the device.
    pub fn new() -> Result<Self, ProbeError> {
        let mut keys = AttributeSet::<KeyCode>::new();
        keys.insert(KeyCode::KEY_DOT);
        keys.insert(KeyCode::KEY_BACKSPACE);
        let device = VirtualDevice::builder()
            .map_err(|e| uinput("opening /dev/uinput", e))?
            .name(DEVICE_NAME)
            .with_keys(&keys)
            .map_err(|e| uinput("registering keys on /dev/uinput", e))?
            .build()
            .map_err(|e| uinput("creating the uinput device", e))?;
        Ok(Self { device })
    }
}

impl Keyboard for UinputKeyboard {
    fn tap(&mut self, key: Key) -> Result<Instant, ProbeError> {
        let events = tap_events(key);
        // One emit: all four events go out in a single write(2). `emit` then
        // appends its own SYN_REPORT, an empty report the kernel discards.
        let t0 = Instant::now();
        self.device.emit(&events).map_err(KeyboardError::Write)?;
        Ok(t0)
    }
}

#[cfg(test)]
mod tests {
    use evdev::{EventType, KeyCode, SynchronizationCode};

    use super::*;

    fn summary(events: &[InputEvent]) -> Vec<(EventType, u16, i32)> {
        events
            .iter()
            .map(|e| (e.event_type(), e.code(), e.value()))
            .collect()
    }

    #[test]
    fn tap_emits_press_then_release_and_sync() {
        let syn = (
            EventType::SYNCHRONIZATION,
            SynchronizationCode::SYN_REPORT.0,
            0,
        );
        assert_eq!(
            summary(&tap_events(Key::Dot)),
            vec![
                (EventType::KEY, KeyCode::KEY_DOT.0, 1),
                syn,
                (EventType::KEY, KeyCode::KEY_DOT.0, 0),
                syn,
            ]
        );
    }

    #[test]
    fn tap_backspace_uses_backspace_code() {
        let codes: Vec<u16> = tap_events(Key::Backspace)
            .iter()
            .filter(|e| e.event_type() == EventType::KEY)
            .map(InputEvent::code)
            .collect();
        assert_eq!(codes, vec![KeyCode::KEY_BACKSPACE.0; 2]);
    }
}
