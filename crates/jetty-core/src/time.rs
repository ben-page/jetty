//! Moments in wall-clock time.

/// A moment as whole seconds since the Unix epoch (UTC).
///
/// Every `u64` is a valid moment, so the field is public: the type exists only so that another
/// time form (a count, an id, unix milliseconds) fails to compile where unix seconds are expected.
/// Wire and file formats keep a bare `u64`; convert at the boundary.
///
/// ```
/// use jetty_core::{Model, UnixSeconds};
/// let mut m = Model::new(Vec::new());
/// let _ = m.quit_all(UnixSeconds(5));
/// ```
///
/// A bare `u64` is not unix seconds:
///
/// ```compile_fail,E0308
/// let mut m = jetty_core::Model::new(Vec::new());
/// let _ = m.quit_all(5_u64);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct UnixSeconds(pub u64);
