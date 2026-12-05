//! Size caps for peer-supplied data and the validation that enforces them.

use crate::messages::ClientMsg;

/// Largest frame body accepted or written (64 MiB).
pub const MAX_FRAME: usize = 64 * 1024 * 1024;
/// Largest terminal dimension (columns or rows) a client may request.
pub const MAX_DIM: u16 = 1000;
/// Largest `Input` payload (1 MiB).
pub const MAX_INPUT: usize = 1024 * 1024;
/// Largest `Paste` text (10 MiB).
pub const MAX_PASTE: usize = 10 * 1024 * 1024;
/// Longest tab title, in characters.
pub const MAX_TITLE: usize = 256;
/// Longest `client_version` string, in bytes.
const MAX_VERSION: usize = 64;

/// A client message violated a cap.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CapError {
    /// A size or length exceeded its limit.
    #[error("{field} is {actual}, over the limit of {limit}")]
    TooLarge {
        /// The offending field.
        field: &'static str,
        /// The maximum allowed.
        limit: usize,
        /// The value received.
        actual: usize,
    },
    /// A dimension was 0 or above [`MAX_DIM`].
    #[error("{field} is {actual}, must be within 1..={limit}")]
    BadDimension {
        /// The offending field.
        field: &'static str,
        /// The maximum allowed.
        limit: u16,
        /// The value received.
        actual: u16,
    },
    /// A float was NaN or infinite, or not positive where required.
    #[error("{field} is not an acceptable number")]
    BadNumber {
        /// The offending field.
        field: &'static str,
    },
}

fn check_len(field: &'static str, actual: usize, limit: usize) -> Result<(), CapError> {
    if actual > limit {
        Err(CapError::TooLarge {
            field,
            limit,
            actual,
        })
    } else {
        Ok(())
    }
}

fn check_dim(field: &'static str, actual: u16) -> Result<(), CapError> {
    if (1..=MAX_DIM).contains(&actual) {
        Ok(())
    } else {
        Err(CapError::BadDimension {
            field,
            limit: MAX_DIM,
            actual,
        })
    }
}

/// Checks every peer-supplied size in `msg` against the caps.
///
/// # Errors
/// Returns the first [`CapError`] found.
pub fn validate_client_msg(msg: &ClientMsg) -> Result<(), CapError> {
    match msg {
        ClientMsg::Hello { client_version, .. } => {
            check_len("client_version", client_version.len(), MAX_VERSION)
        }
        ClientMsg::Pace { refresh_hz } => {
            if refresh_hz.is_finite() && *refresh_hz > 0.0 {
                Ok(())
            } else {
                Err(CapError::BadNumber {
                    field: "refresh_hz",
                })
            }
        }
        ClientMsg::FrameDone { draw_ms, .. } => {
            if draw_ms.is_finite() {
                Ok(())
            } else {
                Err(CapError::BadNumber { field: "draw_ms" })
            }
        }
        ClientMsg::Input { bytes, .. } => check_len("input", bytes.len(), MAX_INPUT),
        ClientMsg::Paste { text, .. } => check_len("paste", text.len(), MAX_PASTE),
        ClientMsg::Resize { cols, rows, .. } => {
            check_dim("cols", *cols)?;
            check_dim("rows", *rows)
        }
        ClientMsg::RenameTab {
            title: Some(title), ..
        } => check_len("title", title.chars().count(), MAX_TITLE),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> crate::TerminalId {
        crate::TerminalId(1)
    }

    #[test]
    fn validate_rejects_oversized() {
        let resize = ClientMsg::Resize {
            term: term(),
            cols: 2000,
            rows: 10,
        };
        assert!(validate_client_msg(&resize).is_err());
        let input = ClientMsg::Input {
            term: term(),
            bytes: vec![0; 2 * 1024 * 1024],
        };
        assert!(validate_client_msg(&input).is_err());
        let paste = ClientMsg::Paste {
            term: term(),
            text: "x".repeat(11 * 1024 * 1024),
        };
        assert!(validate_client_msg(&paste).is_err());
    }

    #[test]
    fn validate_accepts_limits_and_rejects_the_rest() {
        let ok = |cols, rows| {
            validate_client_msg(&ClientMsg::Resize {
                term: term(),
                cols,
                rows,
            })
        };
        assert!(ok(1, 1).is_ok());
        assert!(ok(MAX_DIM, MAX_DIM).is_ok());
        assert!(ok(0, 10).is_err());
        assert!(ok(10, 0).is_err());
        assert!(ok(MAX_DIM + 1, 10).is_err());

        let title = |n| {
            validate_client_msg(&ClientMsg::RenameTab {
                tab: crate::TabId(1),
                title: Some("é".repeat(n)),
            })
        };
        assert!(title(MAX_TITLE).is_ok());
        assert!(title(MAX_TITLE + 1).is_err());

        let hello = |n| {
            validate_client_msg(&ClientMsg::Hello {
                proto: 1,
                client_version: "v".repeat(n),
            })
        };
        assert!(hello(64).is_ok());
        assert!(hello(65).is_err());

        assert!(validate_client_msg(&ClientMsg::Pace { refresh_hz: 0.0 }).is_err());
        assert!(
            validate_client_msg(&ClientMsg::Pace {
                refresh_hz: f32::NAN
            })
            .is_err()
        );
        assert!(validate_client_msg(&ClientMsg::Pace { refresh_hz: 60.0 }).is_ok());
        let done = |draw_ms| validate_client_msg(&ClientMsg::FrameDone { seq: 1, draw_ms });
        assert!(done(f32::INFINITY).is_err());
        assert!(done(2.5).is_ok());
    }
}
