//! The Help menu: the shortcut list and About dialogs, and opening the user
//! guides through the injected [`Desktop`](jetty_platform::Desktop), on the
//! link worker.

use std::fmt::Display;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Context, Grid, Key, RichText, Stroke, TextureHandle, Ui, vec2};

use super::dialog_frame::{NARROW, WIDE, dialog};
use super::link_worker::{Job, Open, Origin};
use super::{ClientApp, Dialog};
use crate::help::{REPOSITORY_URL, ShortcutKeys, USER_GUIDES_URL, about_lines, shortcut_rows};
use crate::icon::icon_image;
use crate::menus::keycap_format;

impl ClientApp {
    /// Help › Keyboard Shortcuts: lists the shortcuts as they are bound now.
    pub(super) fn show_shortcuts(&mut self) {
        let d = self.shortcuts_dialog();
        self.open_dialog(d);
    }

    /// The Keyboard Shortcuts dialog for the shortcuts as they are bound now.
    pub(super) fn shortcuts_dialog(&self) -> Dialog {
        Dialog::Shortcuts(shortcut_rows(
            &self.bindings,
            &self.settings.profiles,
            &self.profiles.bindings,
            self.settings.menus.alt_tap,
        ))
    }

    /// Help › User Guides: opens them in the browser, on the link worker; a
    /// failure (its reply, [`Self::user_guides_failed`]) shows where they are
    /// instead.
    pub(super) fn open_user_guides(&mut self) {
        // Help opens guides over https only, whatever the desktop opener also accepts.
        if USER_GUIDES_URL.starts_with("https://") {
            self.link_worker.send(Job::Open {
                open: Open::Url(USER_GUIDES_URL.to_owned()),
                origin: Origin::UserGuides,
            });
        } else {
            self.user_guides_failed(&"the guides address is not https");
        }
    }

    /// The user guides did not open, for `error`: says where they are.
    pub(super) fn user_guides_failed(&mut self, error: &dyn Display) {
        self.show_notice(guides_failure_notice(error));
    }
}

/// The notice for a failed Help › User Guides.
fn guides_failure_notice(e: &dyn Display) -> String {
    format!("Could not open the user guides: {e}. They are at {USER_GUIDES_URL}.")
}

/// The shortcut list: a two-column grid (the frame scrolls it) and a Close
/// button (Escape closes too). Returns whether to close.
pub(super) fn show_shortcuts(ctx: &Context, rows: &[(String, ShortcutKeys)]) -> bool {
    let body = |ui: &mut Ui| {
        ui.heading("Keyboard Shortcuts");
        ui.add_space(6.0);
        Grid::new("jetty-shortcuts")
            .num_columns(2)
            .striped(true)
            .spacing([24.0, 4.0])
            .show(ui, |ui| {
                for (what, keys) in rows {
                    ui.label(what.as_str());
                    // The last column wraps at the dialog's width.
                    match keys {
                        ShortcutKeys::Chord(keys) => {
                            ui.add(egui::Label::new(keycaps(ui, keys)).wrap());
                        }
                        ShortcutKeys::Prose(text) => {
                            ui.add(egui::Label::new(text.as_str()).wrap());
                        }
                    }
                    ui.end_row();
                }
            });
    };
    dialog(ctx, WIDE, body, close_row)
}

/// One box per key, a few points apart (no "+").
///
/// A plain space between the keys ends epaint's background run: it merges
/// neighbouring glyphs with equal backgrounds into one rect. The box
/// reaches `background_margin` + `expand_bg` (4 pt) past its glyphs on each
/// side: with the space glyph itself, 8 pt of `leading_space` leaves about 4 pt between boxes.
fn keycaps(ui: &Ui, keys: &[String]) -> LayoutJob {
    const SEPARATOR_WIDTH: f32 = 8.0;
    let format = keycap_format(ui, false);
    let plain = TextFormat {
        background: Color32::TRANSPARENT,
        background_stroke: Stroke::NONE,
        ..format.clone()
    };
    let mut job = LayoutJob::default();
    for (i, key) in keys.iter().enumerate() {
        if i > 0 {
            job.append(" ", SEPARATOR_WIDTH, plain.clone());
        }
        job.append(key, 0.0, format.clone());
    }
    job
}

/// The About icon's side, in points.
const ICON_SIZE: f32 = 64.0;

/// About's icon texture: loaded the first time About opens, then kept.
#[derive(Default)]
pub(super) enum AboutIcon {
    #[default]
    Unloaded,
    /// The embedded PNG did not decode; About draws without the icon.
    Missing,
    Loaded(TextureHandle),
}

impl AboutIcon {
    /// The texture, loading it on first use.
    fn get(&mut self, ctx: &Context) -> Option<&TextureHandle> {
        if matches!(self, Self::Unloaded) {
            *self = match icon_image() {
                Some(image) => Self::Loaded(ctx.load_texture(
                    "jetty-about-icon",
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                None => Self::Missing,
            };
        }
        match self {
            Self::Loaded(texture) => Some(texture),
            _ => None,
        }
    }
}

/// The About dialog: version, protocol, license and the repository.
pub(super) fn show_about(ctx: &Context, icon: &mut AboutIcon) -> bool {
    let icon = icon.get(ctx);
    let body = |ui: &mut Ui| {
        let [version, protocol, license] = about_lines();
        ui.vertical_centered(|ui| {
            if let Some(icon) = icon {
                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(ICON_SIZE, ICON_SIZE)));
                ui.add_space(12.0);
            }
            ui.heading(version);
            let weak = ui.visuals().weak_text_color();
            ui.label(RichText::new(protocol).color(weak));
            ui.label(RichText::new(license).color(weak));
            // A plain label: the UI opens no links itself (the browser is a port).
            ui.label(RichText::new(REPOSITORY_URL).color(weak));
        });
    };
    dialog(ctx, NARROW, body, close_row)
}

/// A Close button; Escape is Close too.
fn close_row(ui: &mut Ui) -> bool {
    ui.button("Close").clicked() || ui.input(|i| i.key_pressed(Key::Escape))
}

#[cfg(test)]
mod tests {
    use egui::{FullOutput, Shape};

    use super::*;
    use std::io;
    use std::sync::Arc;

    use crate::app::link_worker::LinkWorker;
    use crate::app::test_support::{AREA, DesktopCall, FakeDesktop, FakeFiles};

    #[test]
    fn a_failed_open_names_the_error_and_the_address() {
        let e = io::Error::new(io::ErrorKind::NotFound, "no xdg-open");
        assert_eq!(
            guides_failure_notice(&e),
            "Could not open the user guides: no xdg-open. They are at https://github.com/ben-page/jetty/blob/main/docs/user/README.md."
        );
    }

    #[test]
    fn user_guides_open_the_https_address_through_the_desktop() {
        let mut app = ClientApp::for_test();
        let desktop = FakeDesktop::default();
        app.link_worker = LinkWorker::inline(FakeFiles::with(&[]), Arc::new(desktop.clone()));
        app.open_user_guides();
        app.flush_worker();
        assert_eq!(app.notice, None);
        assert_eq!(
            desktop.calls(),
            [DesktopCall::Url(USER_GUIDES_URL.to_owned())]
        );
        assert!(USER_GUIDES_URL.starts_with("https://"));
    }

    #[test]
    fn a_desktop_failure_shows_the_notice() {
        let mut app = ClientApp::for_test();
        let desktop = FakeDesktop::default();
        *desktop.fail.lock().expect("fail lock") = Some("no xdg-open".to_owned());
        app.link_worker = LinkWorker::inline(FakeFiles::with(&[]), Arc::new(desktop));
        app.open_user_guides();
        assert_eq!(app.notice, None, "the worker's reply brings the failure");
        app.flush_worker();
        let e = io::Error::new(io::ErrorKind::NotFound, "no xdg-open");
        assert_eq!(
            app.notice.map(|(text, _)| text),
            Some(guides_failure_notice(&e))
        );
    }

    #[test]
    fn shortcuts_draw_each_key_in_a_box() {
        let mut app = ClientApp::for_test();
        app.show_shortcuts();
        let out = app.show_dialog(AREA, 8, Vec::new());
        let keys = all_shapes(&out)
            .into_iter()
            .find_map(|s| match s {
                Shape::Text(t) if t.galley.text().replace(' ', "") == "CtrlShiftT" => Some(t),
                _ => None,
            })
            .expect("New Tab's three keys are one galley, without a \"+\"");
        assert!(!keys.galley.text().contains('+'));
        let fill = egui::Context::default()
            .global_style()
            .visuals
            .extreme_bg_color;
        let boxed: Vec<_> = keys
            .galley
            .job
            .sections
            .iter()
            .filter(|s| s.format.background != egui::Color32::TRANSPARENT)
            .collect();
        assert_eq!(boxed.len(), 3, "{boxed:?}");
        assert!(boxed.iter().all(|s| s.format.background == fill));
        // What is painted: epaint merges neighbouring glyphs with equal
        // backgrounds into one rect, so count the disjoint x-extents of the
        // keycap-filled triangles in the rows' background meshes.
        let mut spans: Vec<(f32, f32)> = Vec::new();
        for row in &keys.galley.rows {
            let mesh = &row.visuals.mesh;
            for tri in mesh.indices[..row.visuals.glyph_index_start].chunks(3) {
                let v: Vec<_> = tri.iter().map(|&i| mesh.vertices[i as usize]).collect();
                if v.iter().any(|v| v.color == fill) {
                    let xs = v.iter().map(|v| v.pos.x);
                    spans.push((
                        xs.clone().fold(f32::MAX, f32::min),
                        xs.fold(f32::MIN, f32::max),
                    ));
                }
            }
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (lo, hi) in spans {
            match merged.last_mut() {
                Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        assert_eq!(merged.len(), 3, "painted boxes: {merged:?}");
    }

    /// Opens About (closing it first if open) and shows it for `frames` passes.
    fn about_shown(app: &mut ClientApp, frames: usize) -> FullOutput {
        app.close_dialog();
        assert!(app.open_dialog(Dialog::About));
        app.show_dialog(AREA, frames, Vec::new())
    }

    fn all_shapes(out: &FullOutput) -> Vec<&Shape> {
        fn walk<'a>(s: &'a Shape, all: &mut Vec<&'a Shape>) {
            if let Shape::Vec(v) = s {
                for s in v {
                    walk(s, all);
                }
            } else {
                all.push(s);
            }
        }
        let mut all = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut all));
        all
    }

    #[test]
    fn about_shows_the_icon_above_the_version() {
        let mut app = ClientApp::for_test();
        let out = about_shown(&mut app, 8);
        let shapes = all_shapes(&out);
        let image = shapes
            .iter()
            .find_map(|s| match s {
                Shape::Rect(r) if r.brush.is_some() => Some(r.rect),
                _ => None,
            })
            .expect("About draws the icon");
        assert!(
            (image.width() - 64.0).abs() < 1.0 && (image.height() - 64.0).abs() < 1.0,
            "{image:?}"
        );
        let top_of = |wanted: &str| {
            shapes
                .iter()
                .find_map(|s| match s {
                    Shape::Text(t) if t.galley.text() == wanted => Some(t),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted:?} is drawn"))
        };
        let version = top_of(&about_lines()[0]);
        let version_top = version.galley.rect.translate(version.pos.to_vec2()).top();
        assert!(image.bottom() <= version_top, "{image:?} vs {version_top}");
        let url = top_of(REPOSITORY_URL);
        let weak = egui::Context::default()
            .global_style()
            .visuals
            .weak_text_color();
        assert_eq!(url.galley.job.sections[0].format.color, weak);
    }

    #[test]
    fn the_about_texture_is_loaded_once() {
        let mut app = ClientApp::for_test();
        about_shown(&mut app, 1);
        let id = |app: &ClientApp| match &app.about_icon {
            AboutIcon::Loaded(t) => Some(t.id()),
            _ => None,
        };
        let first = id(&app).expect("About loaded its icon");
        about_shown(&mut app, 1);
        assert_eq!(id(&app), Some(first));
    }
}
