//! Client preferences remembered across launches.

/// The scratch terminal's default height, as a fraction of the pane area.
pub const DEFAULT_SCRATCH_HEIGHT: f32 = 0.40;
/// The smallest scratch terminal height, as a fraction of the pane area.
pub const MIN_SCRATCH_HEIGHT: f32 = 0.15;
/// The largest scratch terminal height, as a fraction of the pane area.
pub const MAX_SCRATCH_HEIGHT: f32 = 0.90;

/// How the Overview groups its list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverviewGrouping {
    /// Under a heading per status (the default).
    #[default]
    Status,
    /// Under a section per workspace.
    Workspace,
}

/// The Overview's layout every window opens with: its grouping and the
/// Quiet and Recently closed folds. Never its Show filter or search: kept,
/// either would hide a Needs-you row on the next opening without saying so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverviewLayout {
    /// How the list is grouped.
    pub group: OverviewGrouping,
    /// The status view's Quiet heading is folded (the default).
    pub quiet_folded: bool,
    /// The workspace view's Recently closed is folded.
    pub closed_folded: bool,
}

impl Default for OverviewLayout {
    fn default() -> Self {
        Self {
            group: OverviewGrouping::Status,
            quiet_folded: true,
            closed_folded: false,
        }
    }
}

/// Client preferences remembered across launches (not settings: the user never edits them).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClientState {
    /// The scratch terminal's height as a fraction of the pane area.
    pub scratch_height: f32,
    /// The Overview's layout.
    pub overview: OverviewLayout,
}

impl Default for ClientState {
    fn default() -> Self {
        Self {
            scratch_height: DEFAULT_SCRATCH_HEIGHT,
            overview: OverviewLayout::default(),
        }
    }
}

impl ClientState {
    /// Sets the scratch height, clamped to the allowed range; NaN or infinite becomes the default.
    #[must_use]
    pub fn with_scratch_height(self, fraction: f32) -> Self {
        let scratch_height = if fraction.is_finite() {
            fraction.clamp(MIN_SCRATCH_HEIGHT, MAX_SCRATCH_HEIGHT)
        } else {
            DEFAULT_SCRATCH_HEIGHT
        };
        Self {
            scratch_height,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_height_is_clamped_and_sanitized() {
        let s = ClientState::default();
        assert!((s.with_scratch_height(0.0).scratch_height - 0.15).abs() < f32::EPSILON);
        assert!((s.with_scratch_height(2.0).scratch_height - 0.90).abs() < f32::EPSILON);
        assert!((s.with_scratch_height(f32::NAN).scratch_height - 0.40).abs() < f32::EPSILON);
        assert!((s.with_scratch_height(f32::INFINITY).scratch_height - 0.40).abs() < f32::EPSILON);
        assert!((s.with_scratch_height(0.5).scratch_height - 0.5).abs() < f32::EPSILON);
    }
}
