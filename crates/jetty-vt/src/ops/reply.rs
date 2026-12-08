//! Replies to queries.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Answers `ESC Z` like DA1. Body: plan 03.
pub(crate) fn decid(_ctx: &mut Ctx<'_>) {}

/// Answers DA1. Body: plan 03.
pub(crate) fn primary_attributes(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Answers DA2. Body: plan 03.
pub(crate) fn secondary_attributes(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Answers DSR 5 and 6. Body: plan 03.
pub(crate) fn device_status(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Reports an ANSI mode (DECRQM). Body: plan 03.
pub(crate) fn request_ansi_mode(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Reports a DEC mode (DECRQM). Body: plan 03.
pub(crate) fn request_dec_mode(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
