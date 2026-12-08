//! Storage: cells, styles, rows and damage tracking.

mod cell;
mod damage;
mod row;
mod style;

pub use cell::{Cell, CellKind};
pub use damage::DamageReport;
pub use row::{MarkKinds, Row};
pub use style::{Attrs, Blink, Color, Style, StyleId, Styles, Underline};
