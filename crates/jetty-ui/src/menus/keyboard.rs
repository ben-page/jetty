//! Menu mode's drawing (D2): a boxed key badge on every title and entry, a
//! breadcrumb after the titles, and the open path as drop-downs anchored
//! under or beside their parents, with the highlight. Everything here is
//! built only while menu mode is on.

use egui::style::StyleModifier;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Button, Color32, CornerRadius, Layout, Margin, Popup, PopupAnchor, RectAlign, Stroke, Ui,
};

use super::{Command, MenuContext, draw_entries, menu_entries, menu_popup_id};
use crate::chrome::MenuStyles;
use crate::menu_keys::MenuBarMode;
use crate::menu_tree::{Entry, EntryKind, TOP_MENUS};

/// The least width of a drop-down, so short menus do not look cramped.
const MIN_MENU_WIDTH: f32 = 180.0;

/// The bar in `Bar` or `Open` mode, drawn inside the menu bar. The titles
/// still open their menus with the mouse.
pub(super) fn keyboard_bar(
    ui: &mut Ui,
    cx: &MenuContext<'_>,
    mode: &MenuBarMode,
    highlight: Option<usize>,
    styles: &MenuStyles,
    picked: &mut Option<Command>,
) {
    let path: &[usize] = match mode {
        MenuBarMode::Open(path) => path,
        MenuBarMode::Bar | MenuBarMode::Off => &[],
    };
    let marked = match mode {
        MenuBarMode::Bar => highlight,
        _ => path.first().copied(),
    };
    let root = path
        .first()
        .and_then(|&i| TOP_MENUS.get(i))
        .map(|top| menu_entries(top, cx));
    let mut anchor = None;
    for (i, top) in TOP_MENUS.iter().enumerate() {
        let title = badged(ui, Some(top.letter), top.title, marked == Some(i));
        let r = ui.menu_button(title, |ui| {
            let entries = menu_entries(top, cx);
            draw_entries(ui, &entries, picked);
        });
        if path.first() == Some(&i) {
            anchor = Some(PopupAnchor::from(&r.response));
        }
    }
    ui.weak(breadcrumb(path, root.as_deref()));
    if let (Some(anchor), Some(root)) = (anchor, &root) {
        draw_open_path(ui, root, path, highlight, anchor, &styles.popup, picked);
    }
}

/// "Tab ›" or "Edit › New Tab with Profile ›" for an open path; a hint in
/// the bar.
fn breadcrumb(path: &[usize], root: Option<&[Entry]>) -> String {
    let Some(top) = path.first().and_then(|&i| TOP_MENUS.get(i)) else {
        return "Menus: press a letter, Esc to leave".to_owned();
    };
    let mut text = format!("{} ›", top.title);
    let mut level = root.unwrap_or_default();
    for &i in &path[1..] {
        let Some(e) = level.get(i) else { break };
        text.push(' ');
        text.push_str(&e.label);
        text.push_str(" ›");
        level = match &e.kind {
            EntryKind::Submenu(children) => children,
            _ => &[],
        };
    }
    text
}

/// Draws one drop-down per level of `path`: the top menu under its title,
/// each submenu beside its entry. The deepest level shows `highlight`; the
/// levels above it mark the entry whose submenu is open.
fn draw_open_path(
    ui: &Ui,
    root: &[Entry],
    path: &[usize],
    highlight: Option<usize>,
    anchor: PopupAnchor,
    style: &StyleModifier,
    picked: &mut Option<Command>,
) {
    let mut level = root;
    let mut anchor = anchor;
    let mut align = RectAlign::BOTTOM_START;
    for depth in 0..path.len() {
        let child = path.get(depth + 1).copied();
        let marked = child.or(highlight);
        let shown = Popup::new(
            menu_popup_id(depth),
            ui.ctx().clone(),
            anchor,
            ui.layer_id(),
        )
        .align(align)
        .style(style.clone())
        .layout(Layout::top_down_justified(Align::Min))
        .show(|ui| {
            ui.set_min_width(MIN_MENU_WIDTH);
            draw_level(ui, level, marked, child, picked)
        });
        let (Some(child), Some(Some(child_anchor))) = (child, shown.map(|r| r.inner)) else {
            break;
        };
        let Some(EntryKind::Submenu(children)) = level.get(child).map(|e| &e.kind) else {
            break;
        };
        level = children;
        anchor = child_anchor;
        align = RectAlign::RIGHT_START;
    }
}

/// The entries of one open level, `marked` highlighted. Returns where the
/// entry at `child` is, to anchor its submenu.
fn draw_level(
    ui: &mut Ui,
    entries: &[Entry],
    marked: Option<usize>,
    child: Option<usize>,
    picked: &mut Option<Command>,
) -> Option<PopupAnchor> {
    let mut child_anchor = None;
    for (i, e) in entries.iter().enumerate() {
        let selected = marked == Some(i);
        match &e.kind {
            EntryKind::Separator => {
                ui.separator();
            }
            EntryKind::Note => {
                ui.add_enabled(false, Button::new(e.label.as_str()));
            }
            EntryKind::Command { command, enabled } => {
                let mut button =
                    Button::new(badged(ui, e.letter, &e.label, false)).selected(selected);
                if let Some(shortcut) = &e.shortcut {
                    button = button.shortcut_text(shortcut.as_str());
                }
                if ui.add_enabled(*enabled, button).clicked() {
                    *picked = Some(*command);
                }
            }
            EntryKind::Radio {
                command,
                selected: on,
            } => {
                let button = Button::new(badged(ui, e.letter, &e.label, false))
                    .selected(selected)
                    .shortcut_text(if *on { "✔" } else { "" });
                if ui.add(button).clicked() {
                    *picked = Some(*command);
                }
            }
            EntryKind::Check {
                command,
                checked,
                enabled,
            } => {
                let shortcut = e.shortcut.as_deref().unwrap_or_default();
                let text = if *checked {
                    format!("✔ {shortcut}")
                } else {
                    shortcut.to_owned()
                };
                let button = Button::new(badged(ui, e.letter, &e.label, false))
                    .selected(selected)
                    .shortcut_text(text);
                if ui.add_enabled(*enabled, button).clicked() {
                    *picked = Some(*command);
                }
            }
            EntryKind::Submenu(_) => {
                let button = Button::new(badged(ui, e.letter, &e.label, false))
                    .selected(selected)
                    .shortcut_text("›");
                let r = ui.add(button);
                if child == Some(i) {
                    child_anchor = Some(PopupAnchor::from(&r));
                }
            }
        }
    }
    child_anchor
}

/// The box around a key: the keycap fill, a rounded 1 pt outline, and the
/// text color of the widget it sits in. `strong` fills with the selection
/// color. Shared by menu mode's badges and the shortcuts dialog.
pub(crate) fn keycap_format(ui: &Ui, strong: bool) -> TextFormat {
    let visuals = ui.visuals();
    let (fill, color) = if strong {
        (visuals.selection.bg_fill, visuals.selection.stroke.color)
    } else {
        (visuals.extreme_bg_color, Color32::PLACEHOLDER)
    };
    TextFormat {
        font_id: egui::TextStyle::Button.resolve(ui.style()),
        color,
        background: fill,
        background_margin: Margin::symmetric(3, 0),
        background_corner_radius: CornerRadius::same(3),
        background_stroke: Stroke::new(1.0, visuals.weak_text_color()),
        ..TextFormat::default()
    }
}

/// `label` after its key in a box (uppercase, as on a keycap); `strong`
/// fills the box with the selection color. No letter: the label alone.
fn badged(ui: &Ui, letter: Option<char>, label: &str, strong: bool) -> LayoutJob {
    let plain = TextFormat {
        font_id: egui::TextStyle::Button.resolve(ui.style()),
        // Resolved to the widget's own text color, so hover still shows.
        color: Color32::PLACEHOLDER,
        ..TextFormat::default()
    };
    let mut job = LayoutJob::default();
    if let Some(letter) = letter {
        let badge = keycap_format(ui, strong);
        let mut buf = [0u8; 4];
        job.append(
            letter.to_ascii_uppercase().encode_utf8(&mut buf),
            0.0,
            badge,
        );
        job.append(label, 6.0, plain);
    } else {
        job.append(label, 0.0, plain);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumb_follows_the_open_path() {
        let root = vec![
            Entry::command("New Tab", Command::NewTab),
            Entry::submenu(
                "New Tab with Profile",
                vec![Entry::command("Shell", Command::NewTabWith(0))],
            ),
        ];
        assert_eq!(breadcrumb(&[], None), "Menus: press a letter, Esc to leave");
        assert_eq!(breadcrumb(&[1], Some(&root)), "Edit ›");
        assert_eq!(
            breadcrumb(&[1, 1], Some(&root)),
            "Edit › New Tab with Profile ›"
        );
        // A stale path stops where it leads nowhere.
        assert_eq!(breadcrumb(&[1, 7], Some(&root)), "Edit ›");
    }
}
