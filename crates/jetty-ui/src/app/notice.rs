//! The notice line and the resize-mode hint: a non-interactive overlay at the
//! terminal area's bottom-left, so showing either never resizes the panes.
//! It draws from the `String` stored when the notice arrived and from the
//! `&'static` hint, and allocates nothing per frame.

use std::time::Instant;

use egui::{Align2, Frame, Id, Rect, Ui, vec2};

use super::{ClientApp, NOTICE_TIME};

/// The notice line while resize mode is on.
const RESIZE_HINT: &str = "Resize panes: arrows (Shift: 5 cells); Enter or Esc to finish.";

/// Space between the overlay and the area's bottom-left corner, in points.
const MARGIN: f32 = 8.0;

/// The notice for a settings file that did not apply: `error` is the
/// `ConfigError`'s text (it carries the line and column of a parse error).
pub(super) fn settings_not_applied(error: impl std::fmt::Display) -> String {
    format!("Settings not applied: {error}")
}

/// The notice a window opens with when the settings file failed to load at
/// start (`AppOptions::settings_error`); `None` when it loaded.
pub(super) fn startup_notice(error: Option<String>) -> Option<(String, Instant)> {
    error.map(|e| (settings_not_applied(e), Instant::now()))
}

impl ClientApp {
    /// Draws the resize hint (while resize mode is on) or the current notice
    /// (until `NOTICE_TIME` passes, then drops it). Returns the overlay's rect
    /// when one was drawn.
    pub(super) fn draw_notice(&mut self, ui: &Ui) -> Option<Rect> {
        let text: &str = if self.resize_mode.is_some() {
            RESIZE_HINT
        } else if let Some((text, at)) = &self.notice {
            let shown = at.elapsed();
            if shown >= NOTICE_TIME {
                self.notice = None;
                return None;
            }
            self.ctx
                .request_repaint_after(NOTICE_TIME.saturating_sub(shown));
            text.as_str()
        } else {
            return None;
        };
        let area = if self.geom.valid {
            self.geom.area
        } else {
            self.ctx.content_rect()
        };
        let shown = egui::Area::new(Id::unique("jetty-notice"))
            .order(egui::Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(area.left_bottom() + vec2(MARGIN, -MARGIN))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(area.width() / 2.0);
                Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
            });
        Some(shown.response.rect)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use egui::Rect;
    use jetty_protocol::SplitDir;

    use super::super::test_support::{AREA, split, term, term_view};
    use super::*;

    /// A laid-out two-pane app.
    fn app() -> ClientApp {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Right, term(1), term(2)));
        app.add_term(term(1), term_view(80, 24, 0, 0));
        app.add_term(term(2), term_view(80, 24, 0, 0));
        app
    }

    /// The space `chrome` leaves for the panes in one frame.
    fn left_by_chrome(app: &mut ClientApp, time: f64) -> Rect {
        let mut left = Rect::NOTHING;
        app.frame_in(AREA, time, Vec::new(), |app, ui| {
            app.chrome(ui);
            left = ui.available_rect_before_wrap();
            app.draw_notice(ui);
        });
        left
    }

    #[test]
    fn chrome_leaves_the_same_area_with_a_notice_or_the_resize_hint() {
        let mut a = app();
        let plain = left_by_chrome(&mut a, 1.0);
        a.show_notice("x");
        assert_eq!(left_by_chrome(&mut a, 2.0), plain, "notice");
        a.notice = None;
        a.resize_mode = a.active_tab_id();
        assert!(a.resize_mode.is_some());
        assert_eq!(left_by_chrome(&mut a, 3.0), plain, "resize hint");
    }

    #[test]
    fn notice_is_not_interactable() {
        let mut a = app();
        a.show_notice("x");
        let mut rect = None;
        for t in [1.0, 2.0] {
            a.frame_in(AREA, t, Vec::new(), |app, ui| rect = app.draw_notice(ui));
        }
        let rect = rect.expect("the notice is drawn");
        let at = rect.center();
        assert!(
            a.geom.panes.iter().any(|(_, _, outer)| outer.contains(at)),
            "the notice sits over a pane"
        );
        assert_eq!(
            a.ctx.layer_id_at(at),
            Some(egui::LayerId::background()),
            "the click reaches the panes' layer"
        );
        a.take_sent();
        a.press_at(at);
        assert!(!a.take_sent().is_empty(), "the pane took the click");
    }

    #[test]
    fn a_startup_settings_error_shows_as_a_notice() {
        assert_eq!(startup_notice(None), None, "no error, no notice");
        let (text, _) = startup_notice(Some("bad key at line 3".into())).expect("a notice");
        assert_eq!(text, "Settings not applied: bad key at line 3");
        let mut a = app();
        a.notice = startup_notice(Some("bad key at line 3".into()));
        let mut drawn = None;
        a.frame_in(AREA, 1.0, Vec::new(), |app, ui| drawn = app.draw_notice(ui));
        assert!(drawn.is_some(), "the first frame draws it");
    }

    #[test]
    fn notice_expires() {
        let mut a = app();
        a.show_notice("x");
        a.notice.as_mut().expect("a notice").1 = Instant::now()
            .checked_sub(NOTICE_TIME)
            .expect("an old instant");
        let mut drawn = Some(Rect::NOTHING);
        a.frame_in(AREA, 1.0, Vec::new(), |app, ui| drawn = app.draw_notice(ui));
        assert_eq!(drawn, None);
        assert!(a.notice.is_none());
    }
}
