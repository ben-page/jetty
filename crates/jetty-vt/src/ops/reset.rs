//! Full and soft reset.

use crate::ops::Ctx;

/// Resets the terminal (RIS). Body: plan 03.
pub(crate) fn full_reset(_ctx: &mut Ctx<'_>) {}

/// Soft-resets the terminal (DECSTR). Body: plan 03.
pub(crate) fn soft_reset(_ctx: &mut Ctx<'_>) {}
