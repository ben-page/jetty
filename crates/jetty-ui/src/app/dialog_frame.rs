//! The one frame every modal dialog but the command palette shows its
//! contents in: padded, as wide as its content up to a cap, a body that
//! scrolls when it is taller than most of the window, and the buttons
//! right-aligned below it.
//!
//! egui sizes the modal's `Area` to what was drawn in it, so the frame is as
//! wide as its widest line up to [`max_width`]. The buttons get a row exactly
//! as wide as the dialog (the body's width, or the buttons' own width as
//! drawn last frame when that is wider, up to the cap) and are laid out left
//! to right after a space that pushes them to its right edge, so Tab visits
//! them in reading order. Buttons wider than the cap wrap onto more lines,
//! left-aligned. egui centres the modal by last frame's size, so a frame that
//! changes the size asks for another.

use egui::{Align, Frame, Id, Layout, Modal, ScrollArea, TextWrapMode, Ui, Vec2, vec2};

/// The frame's inner margin, in points.
pub(super) const PAD: f32 = 20.0;
/// The space between the body and the buttons, in points.
pub(super) const BUTTON_GAP: f32 = 12.0;
/// The width cap of most dialogs, in points.
pub(super) const NARROW: f32 = 440.0;
/// The width cap of dialogs that need more room, in points.
pub(super) const WIDE: f32 = 560.0;

/// The widest a dialog with width cap `cap` may be in a window
/// `window_width` wide: `cap`, or nine tenths of the window if less.
pub(super) fn max_width(cap: f32, window_width: f32) -> f32 {
    cap.min(window_width * 0.9)
}

/// The tallest a dialog's body may be before it scrolls: six tenths of the
/// window, so the buttons stay on screen.
pub(super) fn body_max_height(window_height: f32) -> f32 {
    window_height * 0.6
}

/// Shows the open dialog for one frame: `body` (scrolling when taller than
/// [`body_max_height`]), then `buttons`, added left to right in reading
/// order and right-aligned (wrapping when wider than the cap). The dialog is
/// no wider than [`max_width`] of `cap`, padding included, and narrower when
/// its content is. Returns what `buttons` returns.
pub(super) fn dialog<R>(
    ctx: &egui::Context,
    cap: f32,
    body: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui) -> R,
) -> R {
    let window = ctx.content_rect();
    let frame = Frame::popup(&ctx.global_style()).inner_margin(PAD);
    // The padding and the frame's stroke: the cap is the outer width.
    let edges = frame.total_margin().sum().x;
    let id = modal_id();
    let opening = super::dialog_slot::opening(ctx);
    let remembered_id = id.with("buttons-width");
    let remembered = ctx.data_mut(|d| *d.get_temp_mut_or_default::<f32>(remembered_id));
    let last_size = ctx.memory(|m| m.area_rect(id)).map(|r| r.size());
    let shown = Modal::new(id).frame(frame).show(ctx, |ui| {
        let max = max_width(cap, window.width()) - edges;
        ui.set_max_width(max);
        // At least as wide as the buttons, so the row below fits them.
        ui.set_min_width(remembered.min(max));
        // A fresh scroll area per opening: a dialog opens at its top.
        ScrollArea::vertical()
            .id_salt(opening)
            .max_height(body_max_height(window.height()))
            .show(ui, body);
        ui.add_space(BUTTON_GAP);
        let width = ui.min_rect().width();
        let row = vec2(width, ui.spacing().interact_size.y);
        // Buttons known to be too wide for the cap wrap onto more lines.
        let wrap = remembered > max;
        let layout = Layout::left_to_right(Align::Center).with_main_wrap(wrap);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            // A button keeps its label on one line; the row wraps instead.
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            if !wrap {
                ui.add_space((width - remembered).max(0.0));
            }
            let start = ui.cursor().min;
            let inner = buttons(ui);
            // The buttons' width on one line; unknown once they wrapped.
            let measured = (ui.cursor().min.y - start.y).abs() < 0.5;
            let measured = measured.then(|| ui.min_rect().right() - start.x);
            (inner, measured)
        })
        .inner
    });
    let (inner, buttons_width) = shown.inner;
    if let Some(buttons_width) = buttons_width
        && (buttons_width - remembered).abs() > 0.5
    {
        // The first frame (or one after another dialog) guessed the buttons'
        // width: draw again with the measured one.
        ctx.data_mut(|d| d.insert_temp(remembered_id, buttons_width));
        ctx.request_repaint();
    }
    if last_size.is_some_and(|s| (s - shown.response.rect.size()).length() > 0.5) {
        // egui centres the modal by last frame's size: centre it again.
        ctx.request_repaint();
    }
    inner
}

/// Shows the open dialog for one frame at a fixed size: [`max_width`] of
/// `cap.x` wide and `cap.y` or nine tenths of the window high, whichever is
/// less, padding included. `body` gets the whole inner width and the inner
/// height less the button row, and scrolls on its own. In the button row,
/// `left` is drawn at the left edge, then `buttons` right-aligned, added left
/// to right in reading order. Returns what `buttons` returns.
pub(super) fn sized<R>(
    ctx: &egui::Context,
    cap: Vec2,
    body: impl FnOnce(&mut Ui),
    left: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui) -> R,
) -> R {
    let window = ctx.content_rect();
    let frame = Frame::popup(&ctx.global_style()).inner_margin(PAD);
    // The padding and the frame's stroke: the cap is the outer size.
    let edges = frame.total_margin().sum();
    let outer = vec2(
        max_width(cap.x, window.width()),
        cap.y.min(window.height() * 0.9),
    );
    let inner = (outer - edges).max(Vec2::ZERO);
    let id = modal_id();
    let remembered_id = id.with("sized-buttons-width");
    let remembered = ctx.data_mut(|d| *d.get_temp_mut_or_default::<f32>(remembered_id));
    let last_size = ctx.memory(|m| m.area_rect(id)).map(|r| r.size());
    let shown = Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_min_size(inner);
        ui.set_max_size(inner);
        let row = vec2(inner.x, ui.spacing().interact_size.y);
        // The body, the item spacing after it, the gap and the row fill it.
        let rest = row.y + ui.spacing().item_spacing.y + BUTTON_GAP;
        let body_size = vec2(inner.x, (inner.y - rest).max(0.0));
        ui.allocate_ui_with_layout(body_size, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(body_size);
            body(ui);
        });
        ui.add_space(BUTTON_GAP);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            left(ui);
            // The buttons as wide as last frame measured, at the right edge.
            ui.add_space((ui.available_width() - remembered).max(0.0));
            let start = ui.cursor().min.x;
            let inner = buttons(ui);
            (inner, ui.min_rect().right() - start)
        })
        .inner
    });
    let (inner, buttons_width) = shown.inner;
    if (buttons_width - remembered).abs() > 0.5 {
        // The first frame guessed the buttons' width: draw again with it.
        ctx.data_mut(|d| d.insert_temp(remembered_id, buttons_width));
        ctx.request_repaint();
    }
    if last_size.is_some_and(|s| (s - shown.response.rect.size()).length() > 0.5) {
        // egui centres the modal by last frame's size: centre it again.
        ctx.request_repaint();
    }
    inner
}

/// The dialogs' modal (an egui `Area`, so its rect is in egui's memory).
pub(super) fn modal_id() -> Id {
    Id::unique("jetty-dialog")
}

#[cfg(test)]
mod tests {
    use egui::Rect;

    use super::*;
    use crate::app::test_support::{AREA, button, dialog_rect, shown, text, window};
    use crate::app::{ClientApp, Confirmed, Dialog};

    fn confirm(text: &str) -> Dialog {
        Dialog::Confirm {
            text: text.to_owned(),
            ok: "Close Tab",
            then: Confirmed::Send(Vec::new()),
        }
    }

    #[test]
    fn max_width_caps_at_nine_tenths_of_the_window() {
        assert!((max_width(440.0, 1200.0) - 440.0).abs() < f32::EPSILON);
        assert!((max_width(440.0, 400.0) - 360.0).abs() < f32::EPSILON);
        assert!((max_width(560.0, 600.0) - 540.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_short_confirm_is_narrow_and_padded() {
        let (app, out) = shown(confirm("Close this tab?"), AREA);
        let d = dialog_rect(&app);
        let (_, t) = text(&out, "Close this tab?");
        let ok = button(&out, "Close Tab");
        let cancel = button(&out, "Cancel");
        assert!(d.width() < NARROW, "{d:?}");
        assert!(d.width() > t.width(), "{d:?} {t:?}");
        assert!(t.left() - d.left() >= PAD, "{d:?} {t:?}");
        assert!(t.top() - d.top() >= PAD, "{d:?} {t:?}");
        for b in [ok, cancel] {
            assert!(d.bottom() - b.bottom() >= PAD, "{d:?} {b:?}");
            assert!(b.top() - t.bottom() >= BUTTON_GAP, "{t:?} {b:?}");
        }
        // Today's order, read left to right, inset from the right edge as
        // the text is from the left.
        assert!(ok.right() < cancel.left(), "{ok:?} {cancel:?}");
        let (left, right) = (t.left() - d.left(), d.right() - cancel.right());
        assert!((left - right).abs() < 1.0, "{left} {right}");
    }

    #[test]
    fn a_long_confirm_wraps_at_the_cap() {
        let mut long = String::new();
        while long.len() < 600 {
            long.push_str("terminal ");
        }
        long.truncate(600);
        let (app, out) = shown(confirm(&long), AREA);
        let d = dialog_rect(&app);
        let (galley, _) = text(&out, &long);
        assert!(d.width() <= NARROW, "{d:?}");
        assert!(galley.rows.len() > 1, "{} rows", galley.rows.len());
    }

    #[test]
    fn a_long_confirm_scrolls_and_keeps_its_buttons_on_screen() {
        let lines: Vec<String> = (1..=60).map(|n| format!("line {n}")).collect();
        let screen = window(600.0, 400.0);
        let (_, out) = shown(confirm(&lines.join("\n")), screen);
        for label in ["Close Tab", "Cancel"] {
            let b = button(&out, label);
            assert!(screen.contains_rect(b), "{label}: {b:?}");
        }
    }

    /// A wheel scroll down, the pointer in the middle of the dialog.
    fn scroll_down(app: &ClientApp) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(dialog_rect(app).center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -300.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            },
        ]
    }

    #[test]
    fn a_long_dialog_opens_at_its_top_after_another_was_scrolled() {
        let lines: Vec<String> = (1..=60).map(|n| format!("line {n}")).collect();
        let body = lines.join("\n");
        let screen = window(600.0, 400.0);
        let top_of_body = |app: &ClientApp, out: &egui::FullOutput| {
            let d = dialog_rect(app);
            let (_, t) = text(out, &body);
            t.top() - d.top()
        };
        let mut app = ClientApp::for_test();
        // Keyboard Shortcuts, scrolled down and closed.
        assert!(app.open_dialog(shortcuts()));
        app.show_dialog(screen, 8, Vec::new());
        app.show_dialog(screen, 2, scroll_down(&app));
        app.close_dialog();
        // A long confirm opens with its first line in view.
        assert!(app.open_dialog(confirm(&body)));
        let out = app.show_dialog(screen, 8, Vec::new());
        let gap = top_of_body(&app, &out);
        assert!((PAD..PAD + 5.0).contains(&gap), "scrolled by {gap}");
        // The same kind reopened after it was scrolled.
        app.show_dialog(screen, 2, scroll_down(&app));
        app.close_dialog();
        assert!(app.open_dialog(confirm(&body)));
        let out = app.show_dialog(screen, 8, Vec::new());
        let gap = top_of_body(&app, &out);
        assert!(
            (PAD..PAD + 5.0).contains(&gap),
            "reopened, scrolled by {gap}"
        );
    }

    /// Keyboard Shortcuts as `show_shortcuts` opens it.
    fn shortcuts() -> Dialog {
        ClientApp::for_test().shortcuts_dialog()
    }

    #[test]
    fn a_dialog_asks_to_be_drawn_again_until_it_settles() {
        // egui centres a modal by last frame's size, so a frame that changes
        // the dialog's size or place must ask for another; once it holds
        // still, nothing asks.
        for (name, d) in [
            ("Confirm", confirm("Close this tab?")),
            ("About", Dialog::About),
            ("Keyboard Shortcuts", shortcuts()),
        ] {
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(d));
            let mut last: Option<(Rect, std::time::Duration)> = None;
            for frame in 0..12 {
                let out = app.show_dialog(AREA, 1, Vec::new());
                let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                let rect = dialog_rect(&app);
                if let Some((before, asked)) = last
                    && before != rect
                {
                    assert_ne!(asked, std::time::Duration::MAX, "{name} frame {frame}");
                }
                last = Some((rect, delay));
            }
            let settled = last.map(|(_, delay)| delay);
            assert_eq!(settled, Some(std::time::Duration::MAX), "{name}");
        }
    }

    #[test]
    fn buttons_wider_than_a_very_narrow_window_wrap_and_stay_on_screen() {
        for w in [320.0, 280.0, 240.0] {
            let screen = window(w, 600.0);
            let rerun = Dialog::Rerun {
                session: jetty_protocol::SessionId::from(1),
                command: "make".to_owned(),
                label: "Reopen “logs”?".to_owned(),
                launch: None,
                missing: None,
            };
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(rerun));
            app.show_dialog(screen, 8, Vec::new());
            let out = app.show_dialog(screen, 1, Vec::new());
            let d = dialog_rect(&app);
            assert!(d.width() <= max_width(WIDE, w) + 0.5, "{w}: {d:?}");
            let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert_eq!(delay, std::time::Duration::MAX, "{w}: settled");
            let labels = ["Reopen and Run", "Just Reopen", "Cancel"];
            let rects: Vec<Rect> = labels.iter().map(|l| button(&out, l)).collect();
            for (label, b) in labels.iter().zip(&rects) {
                assert!(screen.contains_rect(*b), "{w} {label}: {b:?}");
                assert!(d.contains_rect(*b), "{w} {label}: {b:?} in {d:?}");
            }
            // Still read left to right, then top to bottom.
            for pair in rects.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                assert!(
                    a.right() < b.left() || a.bottom() <= b.top(),
                    "{w}: {a:?} before {b:?}"
                );
            }
        }
    }

    #[test]
    fn dialogs_never_exceed_nine_tenths_of_a_narrow_window() {
        let screen = window(400.0, 600.0);
        let words = "every terminal in every workspace ".repeat(20);
        let rerun = Dialog::Rerun {
            session: jetty_protocol::SessionId::from(1),
            command: "cargo test --workspace ".repeat(30),
            label: "Reopen “logs”? Its last command was:".to_owned(),
            launch: None,
            missing: None,
        };
        for (name, d) in [
            ("Confirm", confirm(&words)),
            ("About", Dialog::About),
            ("Keyboard Shortcuts", shortcuts()),
            ("Re-run", rerun),
        ] {
            let (app, _) = shown(d, screen);
            let r = dialog_rect(&app);
            assert!(r.width() <= 360.0, "{name}: {r:?}");
        }
    }
}
