//! A [`ClientApp`] for unit tests, so the window's routing (pointer, keys,
//! drags) is tested through its real methods instead of reimplementations.
//!
//! [`ClientApp::for_test`] builds the app with no window, renderer, socket,
//! thread or config file: the link is `Failed`, the settings writer and the
//! watcher are absent, the cell size is the fixed [`CELL_PX`] at one pixel per
//! point. What the app would send to the server and queue for the config file
//! is kept in [`Recorded`] (filled by `send` and `save_setting` in test
//! builds); [`ClientApp::take_sent`] and [`ClientApp::take_saved`] read it.
//! [`ClientApp::set_conn_state`] makes the app report a connection state
//! (a live link) though it has none; [`ClientApp::deliver`] takes a server
//! message as `drain` would.
//!
//! A test lays out a workspace with [`ClientApp::show`] (the real layout code
//! fills `geom` for [`AREA`]), adds terminals with [`ClientApp::add_term`],
//! and drives the pointer with [`ClientApp::press_at`], [`ClientApp::move_to`]
//! and [`ClientApp::release_at`], which run the real `pointer` on the panes'
//! layer. The egui context has run two passes over [`AREA`], so `layer_id_at`
//! finds the panes' (background) layer there, as in a drawn window, and
//! egui asks for no repaint of its own. [`ClientApp::pass`] runs a frame
//! with a `Ui` (for drawing code) and returns the repaint it asked for;
//! [`ClientApp::hover`] moves the pointer between frames.
//! [`ClientApp::overview_frame`] runs one frame of the open Overview (its
//! keys, then its drawing over [`AREA`]) a tenth of a second after the last,
//! so a press and the next frame's release are an egui click;
//! [`ClientApp::overview_frame_at`] runs one at a given time.
//! [`ClientApp::window_frame`] runs one frame in the window's order without
//! the renderer: the Overview's keys, the preview's hold, the pane pass (its
//! resizes) and the Overview's drawing.
//! [`ClientApp::frame_in`] runs a pass in a window of any size and returns
//! egui's output; [`ClientApp::show_dialog`] runs the open dialog with it.
//! [`ClientApp::key_frame`] runs a keyboard frame: `handle_keys` and the
//! per-frame input-method glue.
//! [`ClientApp::hidden_frame`] runs a pass of a hidden window (only
//! `logic`'s own focus and settings work, `frame_free_logic`, through egui's
//! `run_logic`);
//! [`ClientApp::shown_frame`] runs that work and `ui`'s terminal focus report
//! in one pass. [`ClientApp::reload_file`] queues a reload of the config file
//! as the watcher does.
//!
//! Every pointer call ([`ClientApp::feed`] and those built on it) advances the
//! clock one second, so repeated presses on one spot are separate clicks, not
//! a double click; [`ClientApp::pass`] and [`ClientApp::hover`] take their own
//! time, which must stay ahead of it.
//!
//! [`ClientApp::hover_with`] runs a frame with modifiers held (Ctrl arms a
//! link) and returns the cursor it set; [`ClientApp::press_with`] and
//! [`ClientApp::release_with`] press and release with modifiers held. The link worker runs inline over a
//! [`FakeFiles`] that knows no file; [`ClientApp::flush_worker`] applies its
//! ready replies.
//!
//! Saving the scratch terminal's height starts a thread: a test that drags
//! the scratch terminal's edge should not change its height.

use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{Sender, unbounded};
use egui::output::IMEOutput;
use egui::{
    Event, FullOutput, Galley, LayerId, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2,
};
use jetty_config::{Loaded, SettingChange, Settings};
use jetty_core::{ClientState, ClientStateStore, StoreError};
use jetty_platform::{Desktop, DesktopApp};
use jetty_preview::{FileFacts, FileHead, FileReader, PreviewError};
use jetty_protocol::{
    AttachTo, ClientEnv, ClientMsg, LayoutNode, Pos, ScratchView, ScreenView, SplitDir, TabView,
    TerminalId, WorkspaceView,
};

use super::dialog_frame::modal_id;
use super::persist::FileRead;
use super::{
    ActivityState, ClientApp, Dialog, Geometry, Link, ProfileState, RenderChanges, ScratchUi,
    ShotState, StatusState, chrome, empty_window, load_bindings, raise, windows, workspaces,
};
use crate::new_button::NewShortcuts;
use crate::term_view::TermView;

/// The pane area every test app lays out: 1200 × 800 points at the origin.
pub(super) const AREA: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 800.0));

/// The cell size in physical pixels (one pixel per point).
pub(super) const CELL_PX: (f32, f32) = (8.0, 16.0);

/// What the app sent and saved, in order.
#[derive(Default)]
pub(super) struct Recorded {
    /// Every message given to `send`, connected or not.
    pub(super) sent: RefCell<Vec<ClientMsg>>,
    /// Every setting given to `save_setting`, writer or not.
    pub(super) saved: RefCell<Vec<SettingChange>>,
    /// The connection state `conn_state` reports instead of the link's
    /// `None`, when set ([`ClientApp::set_conn_state`]): the test app has no
    /// connection.
    pub(super) conn_state: Option<crate::ConnState>,
    /// The writer's end of `settings_rx`, as its reloads use it
    /// ([`ClientApp::reload_file`]).
    pub(super) settings_tx: Option<Sender<FileRead>>,
    /// How many dialogs closed unanswered (`close_dialog`), whether or not
    /// their kind has a duty to run.
    pub(super) unanswered_closes: usize,
    /// How many reloads applied (`on_settings_loaded`), from the watcher or
    /// a Save's reply.
    pub(super) reloads: usize,
}

/// One call to the recording [`FakeDesktop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DesktopCall {
    /// `open_url`.
    Url(String),
    /// `open_path`.
    Path(std::path::PathBuf),
    /// `spawn_detached`.
    Spawn(Vec<String>),
    /// `default_app`, with the MIME type asked about.
    DefaultApp(String),
    /// `file_type`, with the path asked about.
    FileType(std::path::PathBuf),
}

/// A [`Desktop`] that records its calls instead of opening anything.
///
/// `fail` makes `open_url`, `open_path` and `spawn_detached` return an error (a `NotFound` with that text);
/// `apps` answers `default_app` by MIME type, and `file_types` answers `file_type` by path (`None`
/// otherwise, as with no `xdg-mime`). Clones share the same record.
#[derive(Clone, Default)]
pub(super) struct FakeDesktop {
    /// Every call, in order.
    pub(super) calls: Arc<Mutex<Vec<DesktopCall>>>,
    /// The error text to fail with, if any.
    pub(super) fail: Arc<Mutex<Option<String>>>,
    /// The default app for each MIME type.
    pub(super) apps: Arc<Mutex<Vec<(String, DesktopApp)>>>,
    /// The desktop's type for each path.
    pub(super) file_types: Arc<Mutex<Vec<(String, String)>>>,
}

impl FakeDesktop {
    /// Records `call`, then fails if told to.
    fn record(&self, call: DesktopCall) -> io::Result<()> {
        self.calls.lock().expect("calls lock").push(call);
        match self.fail.lock().expect("fail lock").as_deref() {
            Some(text) => Err(io::Error::new(io::ErrorKind::NotFound, text.to_owned())),
            None => Ok(()),
        }
    }

    /// The calls so far.
    pub(super) fn calls(&self) -> Vec<DesktopCall> {
        self.calls.lock().expect("calls lock").clone()
    }
}

impl Desktop for FakeDesktop {
    fn open_url(&self, url: &str) -> io::Result<()> {
        self.record(DesktopCall::Url(url.to_owned()))
    }

    fn open_path(&self, path: &Path) -> io::Result<()> {
        self.record(DesktopCall::Path(path.to_owned()))
    }

    fn spawn_detached(&self, argv: &[String]) -> io::Result<()> {
        self.record(DesktopCall::Spawn(argv.to_vec()))
    }

    fn default_app(&self, mime: &str) -> Option<DesktopApp> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(DesktopCall::DefaultApp(mime.to_owned()));
        let apps = self.apps.lock().expect("apps lock");
        apps.iter().find(|(m, _)| m == mime).map(|(_, a)| a.clone())
    }

    fn file_type(&self, path: &Path) -> Option<String> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(DesktopCall::FileType(path.to_owned()));
        let types = self.file_types.lock().expect("file types lock");
        types
            .iter()
            .find(|(p, _)| Path::new(p) == path)
            .map(|(_, t)| t.clone())
    }
}

/// A [`FileReader`] answering from a table of paths, counting its `facts` calls; a path not in the
/// table is unreadable (an error). A path the table has facts for has a head: the one
/// [`FakeFiles::set_head`] gave it, else [`FakeFiles::PLAIN`] (mode 0644, plain text).
#[derive(Default)]
pub(super) struct FakeFiles {
    table: Mutex<Vec<(String, Option<FileFacts>)>>,
    heads: Mutex<Vec<(String, FileHead)>>,
    calls: Mutex<usize>,
}

impl FakeFiles {
    /// The head of a file the table has facts for and no head was set for.
    pub(super) const PLAIN: (u32, &'static [u8]) = (0o100_644, b"plain text\n");

    /// A reader answering `entries` (path, facts).
    pub(super) fn with(entries: &[(&str, Option<FileFacts>)]) -> Arc<Self> {
        Arc::new(Self {
            table: Mutex::new(
                entries
                    .iter()
                    .map(|(p, f)| ((*p).to_owned(), f.clone()))
                    .collect(),
            ),
            heads: Mutex::new(Vec::new()),
            calls: Mutex::new(0),
        })
    }

    /// Gives `path` the permission bits `mode` and first bytes `head`.
    pub(super) fn set_head(&self, path: &str, mode: u32, head: &[u8]) {
        let mut heads = self.heads.lock().expect("heads lock");
        heads.retain(|(p, _)| p != path);
        heads.push((
            path.to_owned(),
            FileHead {
                mode,
                head: head.to_vec(),
            },
        ));
    }

    /// Makes `path` answer `facts` from now on (a file written, changed or deleted).
    pub(super) fn set(&self, path: &str, facts: Option<FileFacts>) {
        let mut table = self.table.lock().expect("table lock");
        table.retain(|(p, _)| p != path);
        table.push((path.to_owned(), facts));
    }

    /// How many times `facts` was called.
    pub(super) fn calls(&self) -> usize {
        *self.calls.lock().expect("calls lock")
    }
}

impl FileReader for FakeFiles {
    fn facts(&self, path: &Path) -> Result<Option<FileFacts>, PreviewError> {
        *self.calls.lock().expect("calls lock") += 1;
        let table = self.table.lock().expect("table lock");
        match table.iter().find(|(p, _)| Path::new(p) == path) {
            Some((_, f)) => Ok(f.clone()),
            None => Err(PreviewError::Io {
                path: path.display().to_string(),
                source: io::Error::other("unreadable"),
            }),
        }
    }

    fn head(&self, path: &Path) -> Result<Option<FileHead>, PreviewError> {
        let there = self
            .table
            .lock()
            .expect("table lock")
            .iter()
            .any(|(p, f)| Path::new(p) == path && f.is_some());
        if !there {
            return Ok(None);
        }
        let heads = self.heads.lock().expect("heads lock");
        Ok(Some(
            heads
                .iter()
                .find(|(p, _)| Path::new(p) == path)
                .map_or_else(
                    || FileHead {
                        mode: Self::PLAIN.0,
                        head: Self::PLAIN.1.to_vec(),
                    },
                    |(_, h)| h.clone(),
                ),
        ))
    }
}

/// A client state store that keeps nothing.
struct NoStore;

impl ClientStateStore for NoStore {
    fn load(&self) -> Result<ClientState, StoreError> {
        Ok(ClientState::default())
    }

    fn save(&self, _state: &ClientState) -> Result<(), StoreError> {
        Ok(())
    }
}

/// Terminal `n`.
pub(super) fn term(n: u64) -> TerminalId {
    TerminalId::from(n)
}

/// A workspace with one tab: `a` and `b` split half and half, `b` to the
/// right of `a` (`SplitDir::Right`) or below it (`SplitDir::Down`).
pub(super) fn split(dir: SplitDir, a: TerminalId, b: TerminalId) -> WorkspaceView {
    let mut tab = TabView::default();
    tab.layout.nodes = vec![
        LayoutNode::Split { dir, ratio: 0.5 },
        LayoutNode::Leaf(a),
        LayoutNode::Leaf(b),
    ];
    tab.focused = a;
    let mut ws = WorkspaceView::default();
    ws.tabs.push(tab);
    ws
}

/// `ws` with `term` as its shown scratch terminal.
pub(super) fn with_scratch(mut ws: WorkspaceView, term: TerminalId) -> WorkspaceView {
    let mut s = ScratchView::default();
    s.term = term;
    s.shown = true;
    ws.scratch = Some(s);
    ws
}

/// A primary-screen terminal of `cols` × `rows` with `history` lines of
/// scrollback, scrolled back `offset` lines, no mouse reporting. Its rows
/// start at lines 0, 1, 2, … so a press anywhere maps to a position.
pub(super) fn term_view(cols: u16, rows: u16, history: u32, offset: u32) -> TermView {
    let mut v = TermView::default();
    v.grid.resize(cols, rows);
    v.history = history;
    v.display_offset = offset;
    v.row_starts = (0..u64::from(rows))
        .map(|line| Pos::new(ScreenView::Primary, line, 0))
        .collect();
    v
}

/// A window `w` × `h` points at the origin.
pub(super) fn window(w: f32, h: f32) -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(w, h))
}

/// `app` with `dialog` open, shown for a few passes in `screen`.
pub(super) fn shown(dialog: Dialog, screen: Rect) -> (ClientApp, FullOutput) {
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog));
    let out = app.show_dialog(screen, 8, Vec::new());
    (app, out)
}

/// The dialog's rect: the modal's `Area` rect from egui's memory (the
/// area's size is its contents', the frame; the backdrop is a child `Ui`
/// that does not grow it).
pub(super) fn dialog_rect(app: &ClientApp) -> Rect {
    app.ctx
        .memory(|m| m.area_rect(modal_id()))
        .expect("the dialog is shown")
}

/// Every shape egui drew, nested lists flattened.
pub(super) fn shapes(out: &FullOutput) -> Vec<&Shape> {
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
    for c in &out.shapes {
        walk(&c.shape, &mut all);
    }
    all
}

/// The drawn galley of `text` and its rect on screen.
pub(super) fn text(out: &FullOutput, text: &str) -> (std::sync::Arc<Galley>, Rect) {
    shapes(out)
        .into_iter()
        .find_map(|s| match s {
            Shape::Text(t) if t.galley.text() == text => {
                Some((t.galley.clone(), t.galley.rect.translate(t.pos.to_vec2())))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{text:?} is drawn"))
}

/// The button labelled `label`: the smallest drawn rect around its text.
pub(super) fn button(out: &FullOutput, label: &str) -> Rect {
    let (_, inside) = text(out, label);
    shapes(out)
        .into_iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if r.rect.contains_rect(inside) => Some(r.rect),
            _ => None,
        })
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap_or_else(|| panic!("{label:?} has a button"))
}

/// One pass's input: the window is `screen`, the clock reads `time`.
fn input_at(screen: Rect, time: f64, events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(screen),
        time: Some(time),
        events,
        ..RawInput::default()
    }
}

/// A context settled over [`AREA`]: a pass registers the background layer
/// there (the panes'). The first pass asks for another; after the second,
/// egui is settled.
fn settled_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    for _ in 0..2 {
        ctx.run_ui(input_at(AREA, 0.0, Vec::new()), |_| {})
            .drop_without_applying_deltas();
    }
    ctx
}

impl ClientApp {
    /// Swaps in a fresh channel of file reads and returns its sender: what
    /// is sent arrives as the writer's reads do, at the next
    /// `reload_settings`. Dropping the sender is the writer going away.
    pub(super) fn feed_settings(&mut self) -> crossbeam_channel::Sender<FileRead> {
        let (tx, rx) = unbounded();
        self.settings_rx = rx;
        tx
    }

    /// An app with no workspace yet; see the module docs for what it lacks.
    // One field per line, as `ClientApp::new` sets them; splitting it would
    // only scatter the fields.
    #[allow(clippy::too_many_lines)]
    pub(super) fn for_test() -> Self {
        let ctx = settled_ctx();
        let settings = Settings::default();
        let bindings = load_bindings(&settings);
        let (settings_tx, settings_rx) = unbounded();
        Self {
            chrome: chrome::chrome_colors(&settings.colors),
            start_server: Arc::new(|| Ok(())),
            client_env: ClientEnv::default(),
            trace: Arc::new(crate::latency::FrameStamps::new(false)),
            frame_trace: crate::latency::FrameTrace::new(false),
            paint_stamp: Arc::new(jetty_render::PaintStamp::new(None)),
            open_window: Arc::new(|_| Ok(())),
            search: crate::search::SearchSlot::default(),
            select: None,
            editor_env: super::EditorVars::default(),
            links: crate::links::LinkState::default(),
            link_worker: super::link_worker::LinkWorker::inline(
                FakeFiles::with(&[]),
                Arc::new(FakeDesktop::default()),
            ),
            link_pill: None,
            link_press: false,
            link: Link::Failed(String::new()),
            new_shortcuts: NewShortcuts::new(&bindings),
            bindings,
            profiles: ProfileState::load(&settings),
            _watcher: None,
            settings_writer: None,
            pending_save: None,
            settings_rx,
            config_errors: Vec::new(),
            settings_path: std::path::PathBuf::new(),
            tab_style: settings.tabs.style,
            tab_position: settings.tabs.position,
            font_px: settings.font.size_px,
            ppp: 1.0,
            cell_px: CELL_PX,
            render_changes: RenderChanges::default(),
            transparent: false,
            settings,
            ws: None,
            tab_decos: Vec::new(),
            active_layout: None,
            focused: None,
            terms: std::collections::HashMap::new(),
            closed: Vec::new(),
            needs_you: 0,
            busy: std::collections::HashMap::new(),
            statuses: StatusState::default(),
            activity: ActivityState::default(),
            ratios: crate::panes::RatioOverrides::default(),
            geom: Geometry::default(),
            resizes: crate::term_view::ResizeTracker::default(),
            seqs: Vec::new(),
            removed: Vec::new(),
            sent_hz: None,
            inbox: Vec::new(),
            events: Vec::new(),
            key_tags: crate::key_tags::KeyTagger::default(),
            tags: Vec::new(),
            key_focus_lost: false,
            other_key_tap: Box::new(jetty_platform::NoKeyTap),
            keys: crate::input_router::KeyRouter::default(),
            ime: super::ime::ImeUi::default(),
            focus: crate::focus_report::FocusState::default(),
            selection: None,
            sel_drag: None,
            clicks: crate::input_router::ClickCounter::default(),
            next_request: 0,
            pending_span: None,
            reported: [None; 3],
            last_report_cell: None,
            wheel: crate::input_router::WheelAccum::default(),
            sep_drag: None,
            panel_drag: None,
            scroll_drag: None,
            scroll_fades: std::collections::HashMap::new(),
            resize_mode: None,
            menu: crate::menu_keys::MenuNav::default(),
            scratch: ScratchUi::default(),
            windows: windows::WindowsUi::default(),
            client_state: ClientState::default(),
            client_state_store: Arc::new(NoStore),
            client_state_newer: Arc::default(),
            pending_paste: None,
            copy_targets: std::collections::VecDeque::new(),
            dialog: super::dialog_slot::DialogSlot::empty(),
            about_icon: super::help::AboutIcon::default(),
            consent_queue: crate::consent::ConsentQueue::default(),
            held_asked: std::collections::HashSet::new(),
            notice: None,
            quitting: false,
            detached: false,
            restart_later: false,
            shot: ShotState::new(None),
            device_loss: crate::device_loss::DeviceLoss::new(crate::WindowFailure::default()),
            debug_actions: Vec::new(),
            palette_sources: Vec::new(),
            grid_fit: None,
            workspaces: workspaces::WorkspacesUi::default(),
            toasts: crate::toast::Toasts::default(),
            overview: None,
            overview_list: crate::overview::ListOptions::default(),
            home: None,
            stopped_previews: Vec::new(),
            preview_hold: None,
            pending_overview: None,
            empty: empty_window::EmptyWindow::new(&AttachTo::Default),
            raise: raise::RaiseUi::default(),
            title: crate::window_title::WindowTitle::default(),
            recorded: Recorded {
                settings_tx: Some(settings_tx),
                ..Recorded::default()
            },
            ctx,
        }
    }

    /// Shows `ws` (its active tab and shown scratch terminal) laid out in
    /// [`AREA`] by the real layout code.
    pub(super) fn show(&mut self, ws: WorkspaceView) {
        self.ws = Some(ws);
        self.refresh_active_layout();
        self.relayout();
    }

    /// Lays the geometry out again (after opening a panel or a drag).
    pub(super) fn relayout(&mut self) {
        self.layout_geometry(AREA);
    }

    /// Adds (or replaces) `term`'s screen.
    pub(super) fn add_term(&mut self, term: TerminalId, v: TermView) {
        self.terms.insert(term, v);
    }

    /// Opens `term`'s activity panel (the real toggle) and lays out again.
    pub(super) fn open_panel(&mut self, term: TerminalId) {
        self.toggle_activity_panel(term);
        self.relayout();
    }

    /// `term`'s activity panel rect; panics if it is not open.
    pub(super) fn panel_rect(&self, term: TerminalId) -> Rect {
        self.geom
            .panels
            .iter()
            .find(|(t, _)| *t == term)
            .map(|(_, r)| *r)
            .expect("the panel is open")
    }

    /// `term`'s `(grid rect, whole pane rect)`; panics if it has no pane.
    pub(super) fn pane_rects(&self, term: TerminalId) -> (Rect, Rect) {
        self.geom
            .panes
            .iter()
            .find(|(t, _, _)| *t == term)
            .map(|(_, inner, outer)| (*inner, *outer))
            .expect("the terminal has a pane")
    }

    /// Runs the real `pointer` on this frame's `events`, over the panes'
    /// layer. egui sees the same events first, so its button state (what
    /// `pointer` checks for a lost release) is the window's.
    pub(super) fn feed(&mut self, events: Vec<Event>) {
        // Each frame is a second after the last, past the double-click window,
        // so two presses on one spot are two single clicks.
        self.feed_after(1.0, events);
    }

    /// [`feed`](Self::feed) `dt` seconds after the last frame: a `dt` inside
    /// the double-click window makes presses on one spot multi-clicks.
    pub(super) fn feed_after(&mut self, dt: f64, events: Vec<Event>) {
        let time = self.ctx.input(|i| i.time) + dt;
        self.pass_with(time, events.clone(), |_, _| {});
        self.events = events;
        self.pointer(LayerId::background());
    }

    /// A press of `button` at `pos`.
    pub(super) fn press_button(&mut self, pos: Pos2, button: PointerButton) {
        self.feed(vec![Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
    }

    /// A primary press at `pos` with `modifiers` held.
    pub(super) fn press_with(&mut self, pos: Pos2, modifiers: Modifiers) {
        self.feed(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers,
        }]);
    }

    /// A press of `button` at `pos` with `mods` held (from this frame on, as in egui).
    pub(super) fn press_button_with(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers) {
        self.feed(vec![
            Event::ModifiersChanged(mods),
            Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers: mods,
            },
        ]);
    }

    /// A release of `button` at `pos` with `mods` held.
    pub(super) fn release_with(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers) {
        self.feed(vec![
            Event::ModifiersChanged(mods),
            Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers: mods,
            },
        ]);
    }

    /// A primary press at `pos`.
    pub(super) fn press_at(&mut self, pos: Pos2) {
        self.press_button(pos, PointerButton::Primary);
    }

    /// A primary release at `pos`.
    pub(super) fn release_at(&mut self, pos: Pos2) {
        self.release_button(pos, PointerButton::Primary);
    }

    /// A release of `button` at `pos`.
    pub(super) fn release_button(&mut self, pos: Pos2, button: PointerButton) {
        self.feed(vec![Event::PointerButton {
            pos,
            button,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
    }

    /// egui sees the primary release at `pos`, the app does not: a release
    /// the window lost. The next `feed` is the next frame.
    pub(super) fn lose_release(&mut self, pos: Pos2) {
        let time = self.ctx.input(|i| i.time);
        let release = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        };
        self.pass_with(time, vec![release], |_, _| {});
    }

    /// The pointer moves to `pos`.
    pub(super) fn move_to(&mut self, pos: Pos2) {
        self.feed(vec![Event::PointerMoved(pos)]);
    }

    /// Runs one egui pass at `time` seconds with no input events, calling
    /// `draw` with the root `Ui` (the panes' layer). Returns the repaint delay
    /// the pass asked for (`Duration::MAX`: none). egui itself asks for
    /// repaints for two passes after any input; [`Self::for_test`] and
    /// [`Self::hover`] wait those out, so the delay is the app's. `time` must
    /// not go back from one pass to the next (egui asserts it).
    pub(super) fn pass(
        &mut self,
        time: f64,
        mut draw: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> Duration {
        self.pass_with(time, Vec::new(), |app, ui| draw(app, ui))
    }

    /// Moves the pointer to `pos` (`None`: off the window) at `time`, drawing
    /// nothing, and lets egui settle.
    pub(super) fn hover(&mut self, time: f64, pos: Option<Pos2>) {
        let ev = pos.map_or(Event::PointerGone, Event::PointerMoved);
        self.pass_with(time, vec![ev], |_, _| {});
        self.pass_with(time, Vec::new(), |_, _| {});
    }

    /// One frame of the window with the Overview open, a tenth of a second
    /// after the last (so a press and its release a frame later are a
    /// click): the overlay takes `events` as keys, is drawn over [`AREA`]
    /// (the whole window), then `after` draws over it, as a popup drawn
    /// later in the frame would.
    pub(super) fn overview_frame(&mut self, events: &[Event], after: impl FnMut(&egui::Context)) {
        let time = self.ctx.input(|i| i.time) + 0.1;
        self.overview_frame_at(time, events, after);
    }

    /// [`Self::overview_frame`] with the clock at `time` seconds (it must
    /// not go back).
    pub(super) fn overview_frame_at(
        &mut self,
        time: f64,
        events: &[Event],
        mut after: impl FnMut(&egui::Context),
    ) {
        self.pass_with(time, events.to_vec(), |app, _| {
            app.events = events.to_vec();
            app.tag_keys();
            app.overview_keys();
            if let Some((rects, grid)) = app.overview_layout(AREA, AREA) {
                app.draw_overview(&rects, grid);
            }
            after(&app.ctx.clone());
        });
    }

    /// One frame of the window in its real order (`view::panes`), without
    /// the renderer: the Overview's keys (none), the preview's hold
    /// (`sync_preview_hold` for the preview's grid in [`AREA`]), the pane
    /// pass (`pane_widgets`, which sends resizes) and the Overview's drawing;
    /// a tenth of a second after the last frame.
    pub(super) fn window_frame(&mut self) {
        self.window_frame_in(AREA);
    }

    /// [`Self::window_frame`] in a window of `screen`: the Overview is laid
    /// out over `screen`; the panes keep their layout.
    pub(super) fn window_frame_in(&mut self, screen: Rect) {
        let time = self.ctx.input(|i| i.time) + 0.1;
        self.frame_in(screen, time, Vec::new(), |app, ui| {
            app.events.clear();
            app.tag_keys();
            app.overview_keys();
            let overview = app.overview_layout(screen, screen);
            app.sync_preview_hold(overview.map(|(_, grid)| grid));
            let _ = app.pane_widgets(ui);
            if let Some((rects, grid)) = overview {
                app.draw_overview(&rects, grid);
            }
        });
    }

    fn pass_with(
        &mut self,
        time: f64,
        events: Vec<Event>,
        draw: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> Duration {
        self.frame_in(AREA, time, events, draw)
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay)
    }

    fn pass_input(
        &mut self,
        input: RawInput,
        mut draw: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> Duration {
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(input, |ui| draw(self, ui));
        out.textures_delta.clear();
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay)
    }

    /// Runs one egui pass in a window of `screen` at `time` seconds with
    /// `events`, calling `draw` with the root `Ui`, and returns what egui
    /// produced (its shapes and viewport commands). `time` must not go back.
    pub(super) fn frame_in(
        &mut self,
        screen: Rect,
        time: f64,
        events: Vec<Event>,
        mut draw: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> egui::FullOutput {
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(input_at(screen, time, events), |ui| draw(self, ui));
        out.textures_delta.clear();
        out
    }

    /// Shows the open dialog (the real `dialogs`) for `frames` passes in a
    /// window of `screen`, each a second after the last, giving `events` to
    /// the last pass; returns that pass's output. egui needs a few passes to
    /// size a new dialog and centre it.
    pub(super) fn show_dialog(
        &mut self,
        screen: Rect,
        frames: usize,
        mut events: Vec<Event>,
    ) -> egui::FullOutput {
        let mut out = egui::FullOutput::default();
        for n in 1..=frames {
            let time = self.ctx.input(|i| i.time) + 1.0;
            let ev = if n == frames {
                std::mem::take(&mut events)
            } else {
                Vec::new()
            };
            out = self.frame_in(screen, time, ev, |app, _| app.dialogs());
        }
        out
    }

    /// One keyboard frame, in the window's order: egui sees `events`,
    /// `handle_keys` routes them, the terminal area keeps keyboard focus
    /// (`hold_keyboard_focus`), select mode's cursor is drawn
    /// (`update_select_cursor`), the input method's frame runs
    /// (`ime_output`) and select mode's cursor is drawn again. Returns the
    /// `PlatformOutput::ime` the app set. The first call gives the terminal
    /// area focus, as a window's first frame does. Advances the clock one second, like [`Self::feed`].
    pub(super) fn key_frame(&mut self, events: Vec<Event>) -> Option<IMEOutput> {
        self.key_frame_in(true, events)
    }

    /// [`Self::key_frame`] with the window focused (`true`) or not.
    pub(super) fn key_frame_in(
        &mut self,
        window_focused: bool,
        events: Vec<Event>,
    ) -> Option<IMEOutput> {
        let time = self.ctx.input(|i| i.time) + 1.0;
        let input = RawInput {
            focused: window_focused,
            ..input_at(AREA, time, events)
        };
        let mut ime = None;
        self.pass_input(input, |app, ui| {
            app.handle_keys();
            app.hold_keyboard_focus(ui, AREA);
            app.update_select_cursor();
            app.ime_output(ui, AREA);
            app.update_select_cursor();
            ime = ui.ctx().output(|o| o.ime);
        });
        ime
    }

    /// One pass of a hidden window: eframe runs only `logic`, through
    /// egui's `run_logic`, which takes the window's focus from `RawInput`
    /// and leaves the rest of the input as the last drawn pass left it.
    /// Runs `logic`'s own focus and settings work (`frame_free_logic`).
    pub(super) fn hidden_frame(&mut self, window_focused: bool) {
        let input = RawInput {
            focused: window_focused,
            ..RawInput::default()
        };
        let ctx = self.ctx.clone();
        let _ = ctx.run_logic(&input, |ctx| self.frame_free_logic(ctx));
    }

    /// One pass of a shown window, a second after the last: `logic`'s own
    /// focus and settings work (`frame_free_logic`), then `ui`'s terminal
    /// focus report (after drawing, for a change the frame made).
    pub(super) fn shown_frame(&mut self, window_focused: bool) {
        let time = self.ctx.input(|i| i.time) + 1.0;
        let input = RawInput {
            focused: window_focused,
            ..input_at(AREA, time, Vec::new())
        };
        self.pass_input(input, |app, ui| {
            app.frame_free_logic(&ui.ctx().clone());
            app.report_terminal_focus();
        });
    }

    /// Queues `settings` as the writer does after a good reload of the
    /// config file.
    pub(super) fn reload_file(&self, settings: Settings) {
        let tx = self
            .recorded
            .settings_tx
            .as_ref()
            .expect("the test app keeps the sender");
        tx.send(FileRead::Reload(Loaded::new(settings, Vec::new())))
            .expect("the app holds the receiver");
    }

    /// Makes `conn_state` report `state` from now on, whatever the link
    /// (`ConnState::Ready`: a live, ready connection).
    pub(super) fn set_conn_state(&mut self, state: crate::ConnState) {
        self.recorded.conn_state = Some(state);
    }

    /// Takes `msg` from the server as `drain` does, in `logic`: before this
    /// frame's keys, commands and dialogs.
    pub(super) fn deliver(&mut self, msg: jetty_protocol::ServerMsg) {
        self.handle(msg);
    }

    /// Terminals 1 and 2 side by side, the keyboard on terminal 1, the app
    /// draining `tap` (a clone: the test keeps `tap` to queue records). One
    /// key frame has run.
    pub(super) fn with_key_tap(tap: &crate::key_tags::FakeTap) -> Self {
        let mut app = Self::for_test();
        app.set_key_tap(Box::new(tap.clone()));
        app.show(split(SplitDir::Right, term(1), term(2)));
        app.add_term(term(1), term_view(80, 24, 100, 0));
        app.add_term(term(2), term_view(80, 24, 100, 0));
        app.focused = Some(term(1));
        app.key_frame(Vec::new());
        app
    }

    /// One frame where the modifiers become `mods` (held from then on, as in egui) and the pointer
    /// moves to `pos` at `time`; the real `pointer` runs on the panes' layer. Returns the cursor the
    /// frame set.
    pub(super) fn hover_with(&mut self, time: f64, pos: Pos2, mods: Modifiers) -> egui::CursorIcon {
        let events = vec![Event::ModifiersChanged(mods), Event::PointerMoved(pos)];
        let input = input_at(AREA, time, events.clone());
        let mut icon = egui::CursorIcon::Default;
        self.pass_input(input, |app, ui| {
            app.events.clone_from(&events);
            app.pointer(LayerId::background());
            icon = ui.ctx().output(|o| o.cursor_icon);
        });
        icon
    }

    /// Applies every reply the (inline) link worker has ready.
    pub(super) fn flush_worker(&mut self) {
        self.drain_link_worker();
    }

    /// The messages sent since the last call.
    pub(super) fn take_sent(&self) -> Vec<ClientMsg> {
        self.recorded.sent.take()
    }

    /// The settings queued for the config file since the last call.
    pub(super) fn take_saved(&self) -> Vec<SettingChange> {
        self.recorded.saved.take()
    }
}

// The module is test-only already.
mod tests {
    use super::*;

    #[test]
    fn the_test_store_meets_the_store_contract() {
        use jetty_core::conformance::{Retention, client_state_store_conformance};
        client_state_store_conformance(|| NoStore, Retention::Discards);
    }

    #[test]
    fn a_test_app_is_settled_over_the_panes_layer() {
        let mut app = ClientApp::for_test();
        let mid = AREA.center();
        assert_eq!(app.ctx.layer_id_at(mid), Some(LayerId::background()));
        assert_eq!(app.pass(0.0, |_, _| {}), Duration::MAX);
        app.hover(1.0, Some(mid));
        assert_eq!(app.pass(1.0, |_, _| {}), Duration::MAX);
        assert_eq!(app.ctx.input(|i| i.pointer.hover_pos()), Some(mid));
    }
}
