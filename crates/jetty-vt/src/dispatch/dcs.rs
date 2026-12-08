//! The DCS table. APC, PM and SOS never reach it: the parser consumes them to their terminator.

use super::Hooked;
use crate::ops::{Ctx, sync};
use crate::parser::{Sequence, StringEnd};

/// Matches a DCS header against the table.
pub(super) fn hook(header: &Sequence<'_>) -> Hooked {
    match (
        header.marker,
        header.intermediates,
        header.final_byte,
        header.params.value(0),
    ) {
        (Some(b'='), [], b's', number @ (1 | 2)) => Hooked::Iterm2Sync { begin: number == 1 },
        _ => Hooked::None,
    }
}

/// Acts on the DCS that ended. Only a string ended by ST acts; a cancelled one does nothing.
pub(super) fn unhook(ctx: &mut Ctx<'_>, hooked: Hooked, end: StringEnd) {
    if end != StringEnd::St {
        return;
    }
    match hooked {
        Hooked::Iterm2Sync { begin } => sync::iterm2_sync(ctx, begin),
        Hooked::None => {}
    }
}
