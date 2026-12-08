//! Recording shell marks on rows.

use crate::event::ShellMark;
use crate::ops::Ctx;

/// Records `mark` on the cursor's row. Body: plan 06.
pub(crate) fn record(_ctx: &mut Ctx<'_>, _mark: &ShellMark) {}
