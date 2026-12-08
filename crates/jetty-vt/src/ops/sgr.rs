//! Select Graphic Rendition: the pen.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Applies the SGR parameters to the pen. Body: plan 02.
pub(crate) fn sgr(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
