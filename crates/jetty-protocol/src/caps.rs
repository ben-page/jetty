//! Size caps for peer-supplied data and the validation that enforces them.

use crate::messages::{ClientMsg, ServerMsg};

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
/// Most zero-width chars (combining marks) carried per cell; the server drops
/// the rest when it copies a row, and the renderer draws no more than this.
pub const MAX_ZEROWIDTH_PER_CELL: usize = 16;
/// Most nodes a tab's flat layout may carry.
pub const MAX_LAYOUT_NODES: usize = 2 * 1024;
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
        ClientMsg::SetRatio { ratio, .. } => {
            if ratio.is_finite() {
                Ok(())
            } else {
                Err(CapError::BadNumber { field: "ratio" })
            }
        }
        _ => Ok(()),
    }
}

/// Checks the sizes in a server message before the client allocates or indexes by them.
///
/// # Errors
/// Returns the first [`CapError`] found.
pub fn validate_server_msg(msg: &ServerMsg) -> Result<(), CapError> {
    match msg {
        ServerMsg::TermUpdate(u) => {
            check_dim("cols", u.cols)?;
            check_dim("rows", u.rows)?;
            check_len("changed rows", u.changed.len(), usize::from(u.rows))?;
            for row in &u.changed {
                if row.index >= u.rows {
                    return Err(CapError::TooLarge {
                        field: "row index",
                        limit: usize::from(u.rows) - 1,
                        actual: usize::from(row.index),
                    });
                }
            }
            Ok(())
        }
        ServerMsg::Workspace(w) => {
            for tab in &w.tabs {
                check_len("layout nodes", tab.layout.nodes.len(), MAX_LAYOUT_NODES)?;
            }
            Ok(())
        }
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
    fn validate_accepts_new_messages() {
        use crate::{AttachTo, TabId, WorkspaceId};
        for msg in [
            ClientMsg::Attach {
                to: AttachTo::Default,
            },
            ClientMsg::Attach {
                to: AttachTo::Workspace(WorkspaceId(3)),
            },
            ClientMsg::Attach {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(crate::TerminalId(3)),
                },
            },
            ClientMsg::MoveTabToNewWindow { tab: TabId(1) },
            ClientMsg::DropTabOutside { tab: TabId(1) },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(1),
                index: Some(u32::MAX),
            },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(1),
                index: None,
            },
            ClientMsg::ToggleScratch,
            ClientMsg::PromoteScratch,
        ] {
            assert!(validate_client_msg(&msg).is_ok(), "{msg:?}");
        }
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
    fn validate_server_rejects_bad_update() {
        use crate::{EncodedRow, TermUpdate};
        let mut u = TermUpdate {
            cols: 80,
            rows: 24,
            ..TermUpdate::default()
        };
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_ok());
        let row = EncodedRow {
            index: 24,
            ..EncodedRow::default()
        };
        u.changed.push(row);
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.changed.clear();
        u.rows = 0;
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.rows = 2000;
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.rows = 1;
        u.changed = vec![EncodedRow::default(), EncodedRow::default()];
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u)).is_err());

        let mut tab = crate::TabView::default();
        tab.layout.nodes =
            vec![crate::LayoutNode::Leaf(crate::TerminalId(1)); MAX_LAYOUT_NODES + 1];
        let mut ws = crate::WorkspaceView::default();
        ws.tabs.push(tab);
        assert!(validate_server_msg(&ServerMsg::Workspace(ws)).is_err());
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

        let ratio = |ratio| {
            validate_client_msg(&ClientMsg::SetRatio {
                tab: crate::TabId(1),
                a: term(),
                b: crate::TerminalId(2),
                ratio,
            })
        };
        assert!(ratio(0.3).is_ok());
        assert!(ratio(7.0).is_ok(), "out of range is clamped, not rejected");
        assert!(ratio(f32::NAN).is_err());
        assert!(ratio(f32::INFINITY).is_err());
    }
}
