//! OSC sequences that report something to the host: working directory, notifications, progress, shell marks.

use crate::event::ShellMark;
use crate::ops::Ctx;

/// The working directory changed (`OSC 7`). Body: plan 03.
pub(crate) fn cwd(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// A notification or a progress report (`OSC 9`). Body: plan 03.
pub(crate) fn osc9(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// Sets the cursor shape (`OSC 50`). Body: plan 03.
pub(crate) fn osc50(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// One chunk of a kitty notification (`OSC 99`). Body: plan 03.
pub(crate) fn kitty_notification(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// A notification (`OSC 777`). Body: plan 03.
pub(crate) fn osc777(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// A program status report or query (`OSC 7501`). Body: plan 03.
pub(crate) fn program_status(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// A shell integration mark reaches the host as an event (`OSC 133`, `OSC 633`). Body: plan 03.
pub(crate) fn shell_mark(_ctx: &mut Ctx<'_>, _mark: ShellMark) {}
