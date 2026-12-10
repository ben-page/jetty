//! Routing: the parser's actions to named operations in `ops`.
//!
//! One file per family holds the routing table as `match` arms in the order of the inventory. Nothing here does the
//! work of a sequence; it picks the operation, decodes its typed arguments from the parameters (defaults applied),
//! stores mode flags, and frames a few payloads. The parser's `Sequence` goes no further. A sequence that no row
//! matches is consumed and does nothing.

mod control;
mod csi;
mod dcs;
mod esc;
mod modes;
mod osc;
mod sgr;

use crate::ops::{self, Ctx};
use crate::parser::{Perform, Sequence, StringEnd};

/// The DCS in progress, if a table row matched its header. It outlives a feed, so a DCS may span feeds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Hooked {
    /// No DCS, or one no row matches: its data is discarded.
    #[default]
    None,
    /// `DCS = 1 s` (begin) or `DCS = 2 s` (end) of a synchronized update.
    Iterm2Sync {
        /// Whether the update begins.
        begin: bool,
    },
}

/// Receives the parser's actions and routes them through the tables.
pub(crate) struct Dispatcher<'a> {
    pub(crate) ctx: Ctx<'a>,
    pub(crate) hooked: &'a mut Hooked,
}

impl Perform for Dispatcher<'_> {
    fn print(&mut self, c: char) {
        ops::print::print(self.ctx.state, c);
    }

    fn print_ascii(&mut self, run: &[u8]) {
        ops::print::print_ascii(self.ctx.state, run);
    }

    fn execute(&mut self, byte: u8) {
        ops::edit::note_control(self.ctx.state);
        control::dispatch(&mut self.ctx, byte);
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        ops::edit::note_control(self.ctx.state);
        esc::dispatch(&mut self.ctx, intermediates, byte);
    }

    fn csi_dispatch(&mut self, seq: &Sequence<'_>) {
        if !csi::is_repeat(seq) {
            ops::edit::note_control(self.ctx.state);
        }
        csi::dispatch(&mut self.ctx, seq);
    }

    fn osc_dispatch(&mut self, data: &[u8], truncated: bool) {
        ops::edit::note_control(self.ctx.state);
        osc::dispatch(&mut self.ctx, data, truncated);
    }

    fn dcs_hook(&mut self, header: &Sequence<'_>) {
        ops::edit::note_control(self.ctx.state);
        *self.hooked = dcs::hook(header);
    }

    fn dcs_put(&mut self, _byte: u8) {}

    fn dcs_unhook(&mut self, end: StringEnd) {
        dcs::unhook(&mut self.ctx, std::mem::take(self.hooked), end);
    }
}
