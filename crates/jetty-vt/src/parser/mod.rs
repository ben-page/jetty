//! The byte parser: UTF-8 decoding, parameters and, later, the state machine.

mod params;
mod utf8;

#[expect(
    unused_imports,
    reason = "first used by the parser state machine in Task 4"
)]
pub(crate) use params::{MAX_PARAMS, Params};
#[expect(
    unused_imports,
    reason = "first used by the parser state machine in Task 4"
)]
pub(crate) use utf8::{Utf8, Utf8Step};
