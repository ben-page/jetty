//! A thin wrapper over libxkbcommon, loaded at run time through `xkbcommon-dl` (ADR-0033): a compiled keymap and a
//! keyboard state, with only the calls the key tap needs. Nothing here knows Wayland or the key tap's rules.
//!
//! Every wrapper owns one libxkbcommon reference and drops it on drop; a state holds its own reference to its keymap
//! (libxkbcommon's), so the wrappers drop in any order. They hold raw pointers, so they are `!Send` and `!Sync`: they
//! stay on the thread that made them.

use std::ffi::{CStr, c_char, c_uint};
use std::ptr::NonNull;

use xkbcommon_dl::{
    XKB_MOD_INVALID, XkbCommon, xkb_context, xkb_context_flags, xkb_keymap,
    xkb_keymap_compile_flags, xkb_keymap_format, xkb_log_level, xkb_state, xkb_state_component,
    xkbcommon_option,
};

/// Why libxkbcommon gave no keymap or state. The messages never include keymap content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum XkbError {
    /// The shared library could not be loaded.
    #[error("libxkbcommon (libxkbcommon.so.0) could not be loaded")]
    LibraryMissing,
    /// libxkbcommon could not make a context (out of memory).
    #[error("libxkbcommon could not create a context")]
    Context,
    /// The keymap is empty or does not compile.
    #[error("the keymap does not compile")]
    Compile,
    /// libxkbcommon could not make a keyboard state (out of memory).
    #[error("libxkbcommon could not create a keyboard state")]
    State,
}

/// libxkbcommon, loaded once per process (`xkbcommon-dl` keeps the handle).
pub(crate) fn library() -> Result<&'static XkbCommon, XkbError> {
    xkbcommon_option().ok_or(XkbError::LibraryMissing)
}

/// A set of the eight real modifiers, one bit each in X11's order (Shift, Lock, Control, Mod1 to Mod5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RealMods(u8);

impl RealMods {
    pub(crate) const EMPTY: Self = Self(0);
    pub(crate) const SHIFT: Self = Self(1);
    pub(crate) const LOCK: Self = Self(1 << 1);
    pub(crate) const CONTROL: Self = Self(1 << 2);
    #[cfg(test)]
    pub(crate) const MOD1: Self = Self(1 << 3);
    #[cfg(test)]
    pub(crate) const MOD2: Self = Self(1 << 4);
    #[cfg(test)]
    pub(crate) const MOD3: Self = Self(1 << 5);
    #[cfg(test)]
    pub(crate) const MOD4: Self = Self(1 << 6);
    #[cfg(test)]
    pub(crate) const MOD5: Self = Self(1 << 7);

    /// Whether `self` and `other` share a modifier.
    pub(crate) const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// The modifiers in `self` that are not in `other`.
    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// The real modifiers' names, in [`RealMods`]' bit order.
const REAL_NAMES: [&CStr; 8] = [
    c"Shift", c"Lock", c"Control", c"Mod1", c"Mod2", c"Mod3", c"Mod4", c"Mod5",
];

/// The keymap's index of each real modifier, in [`RealMods`]' bit order (`XKB_MOD_INVALID` if absent).
type RealIndices = [u32; 8];

/// A compiled keymap.
pub(crate) struct Keymap {
    lib: &'static XkbCommon,
    raw: NonNull<xkb_keymap>,
    real: RealIndices,
}

impl Keymap {
    /// Compiles `text` (an `xkb_v1` keymap, without its trailing NUL) with a context that has no include paths, takes
    /// no names from the environment and logs only libxkbcommon's critical internal errors (its other messages can
    /// quote the keymap).
    #[allow(unsafe_code)]
    pub(crate) fn compile(text: &[u8]) -> Result<Self, XkbError> {
        let lib = library()?;
        if text.is_empty() {
            return Err(XkbError::Compile);
        }
        let context = Context::new(lib)?;
        // SAFETY: `context.raw` is a live context (owned by `context` until the end of this function). `text` is a
        // live slice for the call and libxkbcommon reads exactly `text.len()` bytes from it (it needs no NUL and does
        // not keep the pointer). The format and flags are values of the C enums the function takes.
        let raw = unsafe {
            (lib.xkb_keymap_new_from_buffer)(
                context.raw.as_ptr(),
                text.as_ptr().cast::<c_char>(),
                text.len(),
                xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        // The keymap holds its own reference to the context; ours goes when `context` drops.
        let raw = NonNull::new(raw).ok_or(XkbError::Compile)?;
        let mut keymap = Self {
            lib,
            raw,
            real: [XKB_MOD_INVALID; 8],
        };
        keymap.real = REAL_NAMES.map(|name| keymap.mod_index(name));
        Ok(keymap)
    }

    /// The real modifiers the modifier `name` (virtual or real) maps to; empty when the keymap has no such
    /// modifier. Resolved with a scratch state: the modifier's own bit set as depressed, then the real modifiers
    /// that are active.
    pub(crate) fn real_mods(&self, name: &CStr) -> Result<RealMods, XkbError> {
        let Some(bit) = 1u32.checked_shl(self.mod_index(name)) else {
            // `XKB_MOD_INVALID`, or an index past the 32 a mask holds.
            return Ok(RealMods::EMPTY);
        };
        let mut scratch = State::new(self)?;
        scratch.update_mask(bit, 0, 0, 0);
        Ok(scratch.active())
    }

    /// The keymap's index of the modifier `name`, `XKB_MOD_INVALID` if it has none.
    #[allow(unsafe_code)]
    fn mod_index(&self, name: &CStr) -> u32 {
        // SAFETY: `self.raw` is a live keymap (we hold a reference until drop) and `name` a NUL-terminated string
        // that lives for the call; libxkbcommon does not keep it.
        unsafe { (self.lib.xkb_keymap_mod_get_index)(self.raw.as_ptr(), name.as_ptr()) }
    }
}

impl Drop for Keymap {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: we own one reference to the keymap, released once here; nothing uses `raw` afterwards.
        unsafe { (self.lib.xkb_keymap_unref)(self.raw.as_ptr()) }
    }
}

/// A keyboard state on a keymap: the modifiers and group the compositor reports.
pub(crate) struct State {
    lib: &'static XkbCommon,
    raw: NonNull<xkb_state>,
    real: RealIndices,
}

impl State {
    /// A state with no modifiers active.
    #[allow(unsafe_code)]
    pub(crate) fn new(keymap: &Keymap) -> Result<Self, XkbError> {
        // SAFETY: `keymap.raw` is a live keymap; the new state takes its own reference to it.
        let raw = unsafe { (keymap.lib.xkb_state_new)(keymap.raw.as_ptr()) };
        let raw = NonNull::new(raw).ok_or(XkbError::State)?;
        Ok(Self {
            lib: keymap.lib,
            raw,
            real: keymap.real,
        })
    }

    /// Sets the depressed, latched and locked modifier masks and the locked group, as `wl_keyboard.modifiers`
    /// reports them (the masks may carry virtual modifiers' bits; libxkbcommon resolves them).
    #[allow(unsafe_code)]
    pub(crate) fn update_mask(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        // SAFETY: `self.raw` is a live state we hold a reference to; the masks are plain integers (libxkbcommon
        // ignores bits past the keymap's modifiers and wraps an out-of-range group).
        unsafe {
            (self.lib.xkb_state_update_mask)(
                self.raw.as_ptr(),
                depressed,
                latched,
                locked,
                0,
                0,
                group,
            );
        }
    }

    /// The keysym of the key with xkb keycode `keycode` at this state; `0` (`NoSymbol`) when it has none or more
    /// than one.
    #[allow(unsafe_code)]
    pub(crate) fn key_sym(&self, keycode: u32) -> u32 {
        // SAFETY: `self.raw` is a live state; any keycode is accepted (an unknown one gives `NoSymbol`).
        unsafe { (self.lib.xkb_state_key_get_one_sym)(self.raw.as_ptr(), keycode) }
    }

    /// The real modifiers active (effective: depressed, latched or locked) in this state.
    #[allow(unsafe_code)]
    pub(crate) fn active(&self) -> RealMods {
        let mut bits = 0u8;
        for (bit, &index) in self.real.iter().enumerate() {
            if index == XKB_MOD_INVALID {
                continue;
            }
            // SAFETY: `self.raw` is a live state and `index` a modifier index of its keymap.
            let active = unsafe {
                (self.lib.xkb_state_mod_index_is_active)(
                    self.raw.as_ptr(),
                    index,
                    xkb_state_component::XKB_STATE_MODS_EFFECTIVE,
                )
            };
            if active > 0 {
                bits |= 1 << bit;
            }
        }
        RealMods(bits)
    }
}

impl Drop for State {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: we own one reference to the state, released once here; nothing uses `raw` afterwards.
        unsafe { (self.lib.xkb_state_unref)(self.raw.as_ptr()) }
    }
}

/// A compile context, alive only while a keymap compiles.
struct Context {
    lib: &'static XkbCommon,
    raw: NonNull<xkb_context>,
}

impl Context {
    #[allow(unsafe_code)]
    fn new(lib: &'static XkbCommon) -> Result<Self, XkbError> {
        type ContextNew = unsafe extern "C" fn(c_uint) -> *mut xkb_context;
        // `xkb_context_flags` is a Rust enum, so it cannot hold two flags at once; C callers pass `A | B`.
        let flags = xkb_context_flags::XKB_CONTEXT_NO_DEFAULT_INCLUDES as c_uint
            | xkb_context_flags::XKB_CONTEXT_NO_ENVIRONMENT_NAMES as c_uint;
        // SAFETY: the pointer is libxkbcommon's `xkb_context_new`, whose C prototype takes `enum xkb_context_flags`,
        // a 32-bit integer on every Linux ABI (whether a compiler makes it `int` or `unsigned int` is its own
        // choice). We pass 3: non-negative and within 31 bits, so its bits are the same whether the callee reads
        // `int` or `unsigned int`, and both are passed alike. `xkbcommon-dl` types the argument as a Rust enum, which
        // cannot hold 3 (an OR of two flags), hence the cast to `fn(c_uint)`.
        let context_new = unsafe {
            std::mem::transmute::<
                unsafe extern "C" fn(xkb_context_flags) -> *mut xkb_context,
                ContextNew,
            >(*lib.xkb_context_new)
        };
        // SAFETY: `flags` is an OR of `xkb_context_flags` values, as the C API documents (see above).
        let raw = unsafe { context_new(flags) };
        let context = Self {
            lib,
            raw: NonNull::new(raw).ok_or(XkbError::Context)?,
        };
        // SAFETY: `context.raw` is the live context just made; the level is a value of the C enum.
        unsafe {
            (lib.xkb_context_set_log_level)(
                context.raw.as_ptr(),
                xkb_log_level::XKB_LOG_LEVEL_CRITICAL,
            );
        }
        Ok(context)
    }
}

impl Drop for Context {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: we own one reference to the context, released once here; a keymap compiled with it holds its own.
        unsafe { (self.lib.xkb_context_unref)(self.raw.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED: &[u8] = include_bytes!("../testdata/keymap-shared.xkb");
    const OWN: &[u8] = include_bytes!("../testdata/keymap-own.xkb");

    fn compile(text: &[u8]) -> Keymap {
        assert!(
            library().is_ok(),
            "this test needs libxkbcommon (libxkbcommon.so.0), which could not be loaded"
        );
        Keymap::compile(text).expect("the fixture compiles")
    }

    #[test]
    fn virtual_modifiers_resolve_to_real_ones() {
        let keymap = compile(SHARED);
        assert_eq!(keymap.real_mods(c"Super"), Ok(RealMods::MOD4), "Super");
        assert_eq!(keymap.real_mods(c"Hyper"), Ok(RealMods::MOD4), "Hyper");
        assert_eq!(keymap.real_mods(c"Meta"), Ok(RealMods::MOD1), "Meta");
        assert_eq!(keymap.real_mods(c"Alt"), Ok(RealMods::MOD1), "Alt");
        assert_eq!(keymap.real_mods(c"NumLock"), Ok(RealMods::MOD2), "NumLock");
        assert_eq!(
            keymap.real_mods(c"Shift"),
            Ok(RealMods::SHIFT),
            "a real modifier is itself"
        );
        assert_eq!(
            keymap.real_mods(c"NoSuchModifier"),
            Ok(RealMods::EMPTY),
            "no such modifier"
        );

        let own = compile(OWN);
        assert_eq!(
            own.real_mods(c"Hyper"),
            Ok(RealMods::MOD3),
            "Hyper on its own modifier"
        );
        assert_eq!(
            own.real_mods(c"Meta"),
            Ok(RealMods::MOD5),
            "Meta on its own modifier"
        );
        assert_eq!(
            own.real_mods(c"Super"),
            Ok(RealMods::MOD4),
            "Super keeps Mod4"
        );
    }

    #[test]
    fn the_real_modifiers_have_the_indices_compositors_send() {
        // Compositors' masks use these indices; the tracker's tests build their masks from them.
        let keymap = compile(SHARED);
        for (i, name) in REAL_NAMES.iter().enumerate() {
            assert_eq!(keymap.mod_index(name) as usize, i, "{name:?}");
        }
    }

    #[test]
    fn what_is_not_a_keymap_does_not_compile() {
        assert!(
            library().is_ok(),
            "this test needs libxkbcommon (libxkbcommon.so.0), which could not be loaded"
        );
        assert_eq!(Keymap::compile(b"").err(), Some(XkbError::Compile), "empty");
        assert_eq!(
            Keymap::compile(&[0xff, 0x00, 0x13, 0x37]).err(),
            Some(XkbError::Compile),
            "not text"
        );
        assert_eq!(
            Keymap::compile(b"xkb_keymap { xkb_symbols { include \"pc\" }; };").err(),
            Some(XkbError::Compile),
            "an include, with no include path"
        );
    }
}
