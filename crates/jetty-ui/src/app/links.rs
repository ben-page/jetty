//! The link under the pointer in the window: asking the server what is under the pointer, taking its
//! answers and the link worker's, the grid's underline, the hand pointer and the pill. The state and
//! its rules are `crate::links`; the worker is `link_worker`.
//!
//! Plain hover only underlines. With Ctrl held the link is armed: its text and underline take the
//! accent, the pointer is a hand, and a pill under its first cell says what Ctrl+click will open.
//! Ctrl+click opens it ([`ClientApp::open_link`]) by the same plan the pill showed, through the
//! worker; a terminal editor's new tab (a `Launch`) is sent once the worker has checked its file.
//! Nothing here touches the file system or the desktop: the worker does.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, CursorIcon, Frame, Id, LayerId, Pos2, Rect, TextStyle, Ui, pos2, vec2};
use jetty_platform::{DesktopApp, EditorEnv, EditorSetting, OpenPlan, plan_open};
use jetty_preview::{FileFacts, FileKind};
use jetty_protocol::{
    ClientMsg, LaunchCwd, LaunchPlace, LaunchSpec, LinkTargetView, LinkView, TerminalId,
};

use super::ClientApp;
use super::link_worker::{Job, Open, OpenFailure, Origin, Reply};
use crate::chrome::{ChromeColors, medium};
use crate::links::{
    Answer, Hover, Opener, PillText, not_for_desktop_notice, open_failure_notice, pill_text,
};
use crate::term_view::range_cells;

/// Space between the pill and the link's cell, in points.
const PILL_GAP: f32 = 4.0;

/// The pill as last laid out: rebuilt only when the hover, the editor setting or the chrome changes,
/// so an armed frame copies nothing.
pub(super) struct PillCache {
    generation: u64,
    editor: String,
    colors: ChromeColors,
    job: Arc<LayoutJob>,
}

/// The `[links] editor` setting as `plan_open` takes it.
fn editor_setting(editor: &str) -> EditorSetting<'_> {
    if editor == "auto" {
        EditorSetting::Auto
    } else {
        EditorSetting::Template(editor)
    }
}

/// `text` laid out as the pill shows it: the notice's text, its bold part in Inter Medium and the
/// strong colour.
fn pill_job(text: &PillText, style: &egui::Style, colors: &ChromeColors) -> LayoutJob {
    let body = TextStyle::Body.resolve(style);
    let plain = TextFormat::simple(body.clone(), colors.text);
    let strong = TextFormat::simple(medium(body.size), colors.strong);
    let mut job = LayoutJob::default();
    let mut at = 0;
    if let Some(bold) = text.bold.clone() {
        job.append(&text.text[..bold.start], 0.0, plain.clone());
        job.append(&text.text[bold.clone()], 0.0, strong);
        at = bold.end;
    }
    job.append(&text.text[at..], 0.0, plain);
    job
}

/// Where the pill goes for a link whose first visible cell is `cell`, in a pane `pane`, when it is
/// `height` tall: under the cell, or above it when it would leave the pane there. Returns the point
/// and the pill's corner that sits on it.
fn pill_place(cell: Rect, height: f32, pane: Rect) -> (Pos2, Align2) {
    let below = cell.bottom() + PILL_GAP;
    if below + height <= pane.bottom() {
        (pos2(cell.left(), below), Align2::LEFT_TOP)
    } else {
        (
            pos2(cell.left(), cell.top() - PILL_GAP),
            Align2::LEFT_BOTTOM,
        )
    }
}

impl ClientApp {
    /// The pointer moved to `pos`: asks about the cell under it when it is over a terminal's grid
    /// (on the panes' layer), and drops the hover when it is not.
    pub(super) fn link_pointer_at(&mut self, pos: Pos2, layer: LayerId) {
        let over = self
            .on_panes(pos, layer)
            .then(|| self.pane_at(pos))
            .flatten()
            .filter(|(_, inner)| inner.contains(pos))
            .and_then(|(term, _)| Some((term, self.cell(term, pos)?)));
        match over {
            Some((term, cell)) => self.link_hover_moved(term, cell),
            None => self.drop_link_hover(),
        }
    }

    /// The pointer is over cell `cell` (`(col, row)`) of `term`: sends a `LinkAt` when the cell is
    /// new and outside the hover's ranges.
    pub(super) fn link_hover_moved(&mut self, term: TerminalId, cell: (u16, u16)) {
        let Some(at) = self.pos_of(term, cell) else {
            self.drop_link_hover();
            return;
        };
        if self.links.moved(term, cell, at) {
            let request = self.next_request;
            self.next_request = request.wrapping_add(1);
            self.links.requested(term, request);
            self.send(ClientMsg::LinkAt { term, request, at });
        }
    }

    /// Drops the hover; nothing is asked again until the pointer moves.
    pub(super) fn drop_link_hover(&mut self) {
        self.links.drop_hover();
    }

    /// Ctrl is held or not, as of this frame: arms or disarms the hover.
    pub(super) fn link_ctrl(&mut self, ctrl: bool) {
        self.links.set_ctrl(ctrl);
    }

    /// Takes the server's answer to a `LinkAt`.
    ///
    /// The answer may arrive a frame before the `TermUpdate` the server built from the same engine
    /// state (output that redrew the link's row). That update then drops the hover, or the file
    /// waiting on the worker, when it is applied, so a stale underline lasts at most until it.
    pub(super) fn apply_link(&mut self, term: TerminalId, request: u32, link: Option<LinkView>) {
        let rows_of = |link: &LinkView| {
            let v = self.terms.get(&term)?;
            let cells = link
                .ranges
                .iter()
                .filter_map(|r| range_cells(*r, &v.row_starts, v.grid.cols()));
            cells.fold(None, |rows: Option<(u16, u16)>, c| {
                Some(rows.map_or((c.start.0, c.end.0), |(a, b)| {
                    (a.min(c.start.0), b.max(c.end.0))
                }))
            })
        };
        match self.links.answer(term, request, link, rows_of) {
            Answer::Ignore => {}
            Answer::Facts(path) => self.link_worker.send(Job::Facts {
                term,
                request,
                path,
            }),
            Answer::Hover(link) => self.show_link(term, link, None, None),
        }
    }

    /// Shows `link` in `term` as the hover, with its visible cells as the screen is now.
    fn show_link(
        &mut self,
        term: TerminalId,
        link: LinkView,
        facts: Option<FileFacts>,
        app: Option<DesktopApp>,
    ) {
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let cells = link
            .ranges
            .iter()
            .filter_map(|r| range_cells(*r, &v.row_starts, v.grid.cols()))
            .collect();
        self.links.set_hover(term, link, facts, app, cells);
    }

    /// Applies the link worker's replies that arrived (each frame, from `logic`).
    pub(super) fn drain_link_worker(&mut self) {
        while let Some(reply) = self.link_worker.try_recv() {
            match reply {
                Reply::Facts {
                    term,
                    request,
                    facts,
                    app,
                } => {
                    if let Some(link) = self.links.facts(term, request, facts.as_ref()) {
                        self.show_link(term, link, facts, app);
                        self.ctx.request_repaint();
                    }
                }
                // The terminal closed while the worker checked: its folder is gone, so no tab.
                Reply::Opened {
                    open: Open::InTab { term, .. },
                    origin: Origin::Link,
                    result: Ok(()),
                } if !self.terms.contains_key(&term) => {}
                Reply::Opened {
                    open: Open::InTab { argv, term, .. },
                    origin: Origin::Link,
                    result: Ok(()),
                } => {
                    // `profile` names a configured profile (Recently closed reopens by it), so an
                    // editor's name stays out of it.
                    let mut spec = LaunchSpec::default();
                    spec.command = argv;
                    spec.cwd = LaunchCwd::FromTerminal(term);
                    self.send(ClientMsg::Launch {
                        spec,
                        place: LaunchPlace::NewTab,
                    });
                }
                Reply::Opened { result: Ok(()), .. } => {}
                Reply::Opened {
                    open,
                    origin: Origin::Link,
                    result: Err(OpenFailure::NotForDesktop { text }),
                } => {
                    let notice = not_for_desktop_notice(open.target(), text, self.home.as_deref());
                    self.show_notice(notice);
                }
                Reply::Opened {
                    open,
                    origin: Origin::Link,
                    result: Err(OpenFailure::Failed(e)),
                } => {
                    let path = !matches!(open, Open::Url(_));
                    let notice = open_failure_notice(open.target(), path, &e, self.home.as_deref());
                    self.show_notice(notice);
                }
                Reply::Opened {
                    origin: Origin::UserGuides,
                    result: Err(e),
                    ..
                } => self.user_guides_failed(&e),
            }
        }
    }

    /// Shows the hover in its terminal's grid and clears it elsewhere. The grid's copy changes only
    /// when the hover or its look does. A hover whose terminal is no longer drawn (another tab is
    /// shown, the scratch terminal was hidden) is dropped.
    pub(super) fn sync_link_view(&mut self) {
        let panes = &self.geom.panes;
        if self
            .links
            .hover()
            .is_some_and(|h| !panes.iter().any(|(t, _, _)| *t == h.term))
        {
            self.links.drop_hover();
        }
        let want = self.links.hover().map(|h| (h.term, &h.cells, h.look()));
        for (t, v) in &mut self.terms {
            let want = want.filter(|(term, _, _)| term == t);
            let same = match (&v.grid.link, want) {
                (None, None) => true,
                (Some((cells, look)), Some((_, want_cells, want_look))) => {
                    cells == want_cells && *look == want_look
                }
                _ => false,
            };
            if !same {
                v.grid.link = want.map(|(_, cells, look)| (cells.clone(), look));
            }
        }
    }

    /// The armed link at cell `cell` (`(col, row)`) of `term`, if the pointer is on one with Ctrl
    /// held.
    pub(super) fn armed_link_at(&self, term: TerminalId, cell: (u16, u16)) -> Option<&Hover> {
        let cols = self.terms.get(&term)?.grid.cols();
        self.links
            .hover()
            .filter(|h| h.armed && h.term == term && h.covers(cell, cols))
    }

    /// Shows the hand over an armed link, unless a resize cursor is already set (run after
    /// `resize_cursor`).
    pub(super) fn link_cursor(&self) {
        let armed = self.links.hover().is_some_and(|h| h.armed);
        if armed && self.ctx.output(|o| o.cursor_icon) == CursorIcon::Default {
            self.ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    /// How a text file `hover` names opens: `plan_open` by the `[links] editor` setting,
    /// `$VISUAL`/`$EDITOR` and the desktop's text app the worker named with the hover's facts.
    /// `None` when `hover` is not a text file. The pill and Ctrl+click both ask here, so they agree.
    /// The worker names the text app before the hover shows, so there is no "not known yet": no
    /// text app means none is set, and the plan falls back as `plan_open` says (to the desktop
    /// opener when nothing else names an editor).
    fn text_plan(&self, hover: &Hover) -> Option<OpenPlan> {
        let LinkTargetView::File { path, line, col } = &hover.link.target else {
            return None;
        };
        if hover.facts.as_ref().map(|f| f.kind) != Some(FileKind::Text) {
            return None;
        }
        let env = EditorEnv {
            visual: self.editor_env.visual.as_deref(),
            editor: self.editor_env.editor.as_deref(),
            desktop_text_app: hover.app.as_ref().map(|a| a.id.as_str()),
        };
        let setting = editor_setting(&self.settings.links.editor);
        Some(plan_open(setting, &env, path, *line, *col))
    }

    /// Opens `hover`'s link (a Ctrl+click on it), as its pill says:
    /// - a URL: the browser, through the worker;
    /// - a text file: the plan's editor in a new tab in the clicked terminal's folder (sent once the
    ///   worker has checked the file), or detached through the worker, or the desktop opener through
    ///   the worker (never for a script, a `.desktop` file or an executable);
    /// - an image, audio or video file, or a folder: the desktop opener, through the worker;
    /// - any other file, or a refused link: nothing.
    ///
    /// The worker checks a file again before the desktop gets it; a failure comes back as a notice.
    pub(super) fn open_link(&mut self, hover: &Hover) {
        let kind = hover.facts.as_ref().map(|f| f.kind);
        let open = match (&hover.link.target, kind) {
            (LinkTargetView::Url(url), _) => Open::Url(url.clone()),
            (LinkTargetView::File { path, .. }, Some(FileKind::Text)) => {
                match self.text_plan(hover) {
                    Some(OpenPlan::InTab { argv, .. }) => Open::InTab {
                        argv,
                        file: path.clone(),
                        term: hover.term,
                    },
                    Some(OpenPlan::Detached { argv, .. }) => Open::Editor {
                        argv,
                        file: path.clone(),
                    },
                    Some(OpenPlan::Desktop) | None => Open::Path {
                        path: path.clone(),
                        kind: FileKind::Text,
                    },
                }
            }
            (
                LinkTargetView::File { path, .. },
                Some(
                    kind @ (FileKind::Image | FileKind::Audio | FileKind::Video | FileKind::Folder),
                ),
            ) => Open::Path {
                path: path.clone(),
                kind,
            },
            // `Other`, a file never checked, a refused link, or a target a newer server names.
            _ => return,
        };
        self.link_worker.send(Job::Open {
            open,
            origin: Origin::Link,
        });
    }

    /// What the pill says for `hover`: for a text file the editor [`Self::text_plan`] picks, for
    /// media the desktop's app.
    pub(super) fn hover_pill_text(&self, hover: &Hover) -> PillText {
        let kind = hover.facts.as_ref().map(|f| f.kind);
        let app_name = hover.app.as_ref().map(|a| a.name.as_str());
        let editor = match self.text_plan(hover) {
            Some(OpenPlan::InTab { name, .. } | OpenPlan::Detached { name, .. }) => Some(name),
            Some(OpenPlan::Desktop) | None => None,
        };
        let opener = match (kind, editor.as_deref(), app_name) {
            (Some(FileKind::Text), Some(name), _) => Opener::Editor(name),
            (Some(FileKind::Image | FileKind::Audio | FileKind::Video), _, Some(name)) => {
                Opener::App(name)
            }
            _ => Opener::Desktop,
        };
        pill_text(
            &hover.link.target,
            hover.facts.as_ref(),
            opener,
            self.home.as_deref(),
        )
    }

    /// The pill's layout for the armed hover, built again only when something it shows changed.
    fn pill_job(&mut self, style: &egui::Style) -> Option<Arc<LayoutJob>> {
        let hover = self.links.hover().filter(|h| h.armed)?;
        let generation = self.links.generation();
        let fresh = self.link_pill.as_ref().is_some_and(|p| {
            p.generation == generation
                && p.editor == self.settings.links.editor
                && p.colors == self.chrome
        });
        if !fresh {
            let text = self.hover_pill_text(hover);
            self.link_pill = Some(PillCache {
                generation,
                editor: self.settings.links.editor.clone(),
                colors: self.chrome,
                job: Arc::new(pill_job(&text, style, &self.chrome)),
            });
        }
        self.link_pill.as_ref().map(|p| Arc::clone(&p.job))
    }

    /// Draws the pill of the armed link: a non-interactive popup under its first visible cell, or
    /// above it near the pane's bottom. Returns its rect when drawn.
    pub(super) fn draw_link_pill(&mut self, ui: &Ui) -> Option<Rect> {
        if self.dialog.is_open() || self.overview.is_some() {
            return None;
        }
        let job = self.pill_job(ui.style())?;
        let hover = self.links.hover()?;
        let &(_, inner, outer) = self.geom.panes.iter().find(|(t, _, _)| *t == hover.term)?;
        let (row, col) = hover.cells.first()?.start;
        let (w, h) = (self.cell_px.0 / self.ppp, self.cell_px.1 / self.ppp);
        let cell = Rect::from_min_size(
            inner.min + vec2(f32::from(col) * w, f32::from(row) * h),
            vec2(w, h),
        );
        let id = Id::unique("jetty-link-pill");
        // Its height last frame; on the first, a line of text in the popup frame.
        let height = self.ctx.memory(|m| m.area_rect(id)).map_or_else(
            || ui.text_style_height(&TextStyle::Body) + ui.style().spacing.menu_margin.sum().y,
            |r| r.height(),
        );
        let (at, pivot) = pill_place(cell, height, outer);
        let shown = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain_to(outer)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(outer.width() * 0.8);
                Frame::popup(ui.style()).show(ui, |ui| ui.label(job));
            });
        Some(shown.response.rect)
    }
}
