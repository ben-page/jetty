//! Protocol version negotiation (the handshake's `Hello` / `Welcome`).
//!
//! The client sends its newest version in `Hello`; the server answers with the
//! newest version it speaks that is not above it, or `Incompatible`. Both
//! sides are pure functions of version lists, so the table is tested here.

use crate::PROTO_VERSION;

/// The protocol versions this build speaks, newest first. v1.0 speaks one;
/// from v1.1 each client also speaks the previous release's, servers speak one.
pub const SUPPORTED_PROTOS: &[u32] = &[PROTO_VERSION];

/// The server's pick for a client whose newest version is `client_newest`:
/// the newest of `ours` (newest first) not above it, or `None` when the
/// client is older than everything `ours` speaks.
#[must_use]
pub fn pick_proto(ours: &[u32], client_newest: u32) -> Option<u32> {
    ours.iter().copied().filter(|&p| p <= client_newest).max()
}

/// Whether a client speaking `ours` accepts the server's `chosen`.
#[must_use]
pub fn accepts(ours: &[u32], chosen: u32) -> bool {
    ours.contains(&chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_proto_picks_the_newest_common_version() {
        let one = [16];
        assert_eq!(pick_proto(&one, 16), Some(16));
        assert_eq!(pick_proto(&one, 20), Some(16));
        assert_eq!(pick_proto(&one, 15), None);
        let two = [20, 16];
        assert_eq!(pick_proto(&two, 16), Some(16));
        assert_eq!(pick_proto(&two, 18), Some(16));
        assert_eq!(pick_proto(&two, 20), Some(20));
        assert_eq!(pick_proto(&two, 25), Some(20));
        assert_eq!(pick_proto(&two, 15), None);
        assert!(accepts(&two, 16));
        assert!(!accepts(&two, 18));
    }

    #[test]
    fn supported_protos_lead_with_the_current_version() {
        assert_eq!(SUPPORTED_PROTOS.first(), Some(&PROTO_VERSION));
    }
}
