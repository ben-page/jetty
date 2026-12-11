//! The Jetty window as an eframe app: one window showing one workspace (or,
//! opened with `AttachTo::Overview`, only the Overview until a workspace is
//! chosen there).
//!
//! # Frame loop
//! `logic` runs before every frame and also while the window is hidden
//! (eframe then skips `ui`): it drains the server's messages (workspace
//! views, screen updates, Recently closed, busy flags) and applies screen
//! updates to its [`TermView`]s in place, so the inbox never grows while the
//! window is hidden. `ui` routes keyboard and mouse input, draws the chrome
//! (menu bar, banner, tab bar) and the panes, prepares the visible grids
//! with `jetty-render`, and then acknowledges every applied update with
//! `FrameDone`. Acknowledging only after drawing means a hidden window stops
//! acknowledging, so the server's credit window pauses its pushes until the
//! window is drawn again. Pane sizes go out as `Resize` (at most one per
//! terminal per frame); the display's refresh rate goes out as `Pace`.
//!
//! Nothing here waits on the socket: [`Connection`] queues outgoing messages
//! and its reader thread wakes the UI with a repaint request. Connecting (and
//! restarting the server) runs on a short-lived background thread.
//!
//! Submodules: `session` (connection lifecycle and server messages),
//! `keys` (keyboard routing, shortcut actions), `ime` (input-method
//! composition), `menu_mode` (the menu bar
//! from the keyboard), `commands` (menu and palette
//! commands), `dialogs` (the modal dialogs), `dialog_slot` (the one owner
//! of opening and closing them), `dialog_frame` (the frame they share), `help` (the Help menu's dialogs), `persist`
//! (saving settings), `client_state` (saving the scratch height and the Overview layout), `view_settings` (font size, tab style, tab position, saving the font
//! size), `pointer` (mouse and wheel), `drags`
//! (separator and activity panel edge drags), `view` (chrome and
//! panes), `scratch` (the drop-down scratch terminal), `windows` (opening
//! windows, dragging tabs between them), `workspaces` (the workspace list,
//! workspace commands, renaming, and the preferences the server needs),
//! `activity_view` (the activity panel beside agent terminals), `overview`
//! (the Overview: a centred panel over the whole dimmed window, or all of
//! the window under the menu bar when it has no workspace), `empty_window`
//! (a window with no workspace, showing only the Overview), `raise`
//! (raising this window and others with activation tokens, reporting
//! focus), `search` (the search bar: its keys, the server's answers, the
//! highlights and the overlay),
//! `select_mode` (keyboard select-and-copy: its keys, cursor and hint), `links`
//! (the link under the pointer: its requests, underline, hand pointer and pill),
//! `link_worker` (the thread that checks a link's file, asks the desktop and
//! opens links and the user guides),
//! and in tests only `test_support` (a `ClientApp` without a window, for routing
//! tests), `pointer_tests`, `ime_tests`, `activity_tests` and `links_tests`.

#[cfg(test)]
mod activity_tests;
mod activity_view;
mod banner;
mod client_state;
mod commands;
mod dialog_frame;
mod dialog_slot;
mod dialogs;
mod drags;
mod empty_window;
#[cfg(test)]
mod end_workspace_tests;
mod help;
mod ime;
#[cfg(test)]
mod ime_tests;
#[cfg(test)]
mod key_tag_tests;
#[cfg(test)]
mod key_text_tests;
#[cfg(test)]
mod keypad_tests;
mod keys;
mod link_worker;
mod links;
#[cfg(test)]
mod links_tests;
mod menu_mode;
mod modes;
mod notice;
mod overview;
#[cfg(test)]
mod overview_tests;
mod persist;
mod pointer;
#[cfg(test)]
mod pointer_tests;
mod preview_hold;
#[cfg(test)]
mod preview_hold_tests;
mod raise;
mod scratch;
mod scrollbar_view;
mod search;
mod select_mode;
mod session;
mod settings_view;
#[cfg(test)]
mod test_support;
mod view;
mod view_settings;
mod windows;
mod workspaces;

/// Where a requested text goes when the server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyTarget {
    Clipboard,
    Primary,
}

use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use egui::Event;
use jetty_config::{Action, Chord, Loaded, Settings, TabPosition, TabStyle, Watcher};
use jetty_core::{ClientState, ClientStateStore};
use jetty_platform::{Desktop, KeyTap, NoKeyTap};
use jetty_preview::FileReader;
use jetty_protocol::{
    AttachTo, ClientEnv, ClientMsg, LaunchSpec, OverviewRequest, ServerMsg, SessionId, SessionView,
    TabId, TerminalId, WorkspaceId, WorkspaceView,
};
use jetty_render::{PaintStamp, RenderResources, RenderShared, ViewKey};

use crate::activity::{ActivityPanel, PanelOpen};
use crate::chrome;
use crate::conn::{ConnState, Connection, SocketTransport, UiError};
use crate::device_loss::{DeviceLoss, WindowFailure};
use crate::focus_report::{FocusState, focus_changes, remembered_focus};
use crate::gpu::GpuPower;
use crate::input_router::{ClickCounter, KeyRouter, WheelAccum};
use crate::key_tags::{KeyTagger, KeypadTag};
use crate::latency::{FrameStamps, FrameTrace};
use crate::menu_keys::MenuNav;
use crate::new_button::NewShortcuts;
use crate::palette::{Palette, PaletteSource};
use crate::panes::{RatioOverrides, Separator};
use crate::profiles::{ProfileLabel, launch_spec, profile_labels};
use crate::selection::Selection;
use crate::term_view::{ResizeTracker, TermView};

/// Starts the server (in the background) so the client can connect.
pub type StartServer = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

/// What a new window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowTarget {
    /// This detached workspace (Move Tab to New Window, a tab dropped
    /// outside every window).
    Workspace(WorkspaceId),
    /// A new workspace with one tab started in `cwd_from`'s folder (New
    /// Window, New Workspace in window mode); `None` or unknown: the default
    /// folder.
    NewWorkspace {
        /// The terminal whose folder the tab starts in.
        cwd_from: Option<TerminalId>,
        /// The profile the first tab runs (New Tab with
        /// `new_terminal = "window"`); `None`: the default profile.
        profile: Option<String>,
        /// The name the user gave the workspace (New Workspace); `None`: a
        /// generated name.
        name: Option<String>,
    },
    /// A window with no workspace showing only the Overview, opened for
    /// `request` (the server's `OpenOverview`: no window to show it in).
    Overview {
        /// What the Overview opens for.
        request: OverviewRequest,
    },
}

/// Opens a window as a new client process.
pub struct WindowLaunch {
    /// What the new window shows.
    pub target: WindowTarget,
    /// The windowing system's activation token, handed to the new process so
    /// the compositor gives its window focus; `None` if none arrived in time.
    pub activation_token: Option<String>,
}

/// Starts a new client process for a [`WindowLaunch`]; the UI spawns no
/// process itself.
pub type OpenWindow = Arc<dyn Fn(WindowLaunch) -> io::Result<()> + Send + Sync>;

/// `$VISUAL` and `$EDITOR` as the client process sees them; read once in the
/// composition root, since the UI reads no environment itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorVars {
    /// `$VISUAL`.
    pub visual: Option<String>,
    /// `$EDITOR`.
    pub editor: Option<String>,
}

/// Saves a screenshot (debug option `--screenshot`).
pub struct Screenshot {
    /// How long after start to take it.
    pub after: Duration,
    /// Called with the image on eframe's thread; the window closes afterwards.
    pub save: Box<dyn FnOnce(&egui::ColorImage) + Send>,
}

/// What the composition root hands the app.
pub struct AppOptions {
    /// The config file, watched for changes.
    pub settings_path: PathBuf,
    /// The settings loaded at start.
    pub settings: Settings,
    /// Every error in the settings file at start (each `ConfigError`'s
    /// text, in file order): each cost its key, which runs on its default.
    /// Empty: the file loaded whole.
    pub settings_errors: Vec<String>,
    /// Starts the server when none is running.
    pub start_server: StartServer,
    /// Take a screenshot and close (debugging and GUI checks).
    pub screenshot: Option<Screenshot>,
    /// Shortcut actions to run once the first screen arrives (debugging and
    /// GUI checks).
    pub debug_actions: Vec<Action>,
    /// Size the window once at start so the first pane holds exactly this
    /// many `(cols, rows)` (benchmarks compare terminals at one grid size).
    pub grid: Option<(u16, u16)>,
    /// The workspace this window opens. A restart after a lost server always
    /// attaches by default: the old server's ids mean nothing.
    /// `AttachTo::Overview` opens a window with no workspace, showing only
    /// the Overview (pass `overview` too).
    pub attach: AttachTo,
    /// Open the Overview for this request once connected (`jetty
    /// --overview`); `None`: closed.
    pub overview: Option<OverviewRequest>,
    /// Extra command palette entries, after the built-in actions. Empty
    /// unless the composition root registers some.
    pub palette_sources: Vec<Box<dyn PaletteSource>>,
    /// Preferences remembered across launches (the scratch terminal's
    /// height), loaded before the window opens.
    pub client_state: ClientState,
    /// Saves [`ClientState`] when it changes; called off the UI thread.
    pub client_state_store: Arc<dyn ClientStateStore>,
    /// Opens a window as a new client process (when the server asks, for
    /// Move Tab to New Window or a tab dropped outside every window).
    pub open_window: OpenWindow,
    /// Opens addresses, files and programs on the desktop (Help › User Guides;
    /// opened links), on the window's link worker; the UI thread spawns no
    /// process itself.
    pub desktop: Arc<dyn Desktop>,
    /// `$VISUAL` and `$EDITOR`, for opening a link's file in an editor.
    pub editor_env: EditorVars,
    /// Checks and sniffs a link's file (on the window's link worker, never the UI thread).
    pub files: Arc<dyn FileReader>,
    /// The profile this window's first tab runs (a window opened by New Tab
    /// with `new_terminal = "window"`); `None`, or a name no profile has:
    /// the default profile.
    pub first_profile: Option<String>,
    /// Log the latency split trace's client half: each update's arrival and
    /// drawn frame, at `info` on target `jetty_latency`
    /// (`JETTY_LATENCY_TRACE=1`; see [`crate::latency`]).
    pub latency_trace: bool,
    /// A connection already attached as this window (a single window mode
    /// launch that found no window to hand off to, see [`crate::handoff`]);
    /// `None`: the window connects (starting the server if needed) with
    /// `attach`, which must then be the same target.
    pub connection: Option<crate::handoff::PreConnected>,
    /// This client's session variables, sent with every attach (this window's connect and its restarts). The
    /// composition root reads them from the process environment; this crate does not.
    pub env: ClientEnv,
    /// Set when the window closes because it failed (its GPU device was lost); the composition
    /// root keeps a clone and exits non-zero when it is set.
    pub failure: WindowFailure,
    /// The power preference this window's adapter was requested with (the one given to
    /// [`native_options`]), logged with the adapter it got.
    pub gpu_power: GpuPower,
}

/// The launch for a window's first workspace: the profile named
/// `first_profile` if there is one, else the default profile's (what a window
/// opened with these settings starts; a launch's handoff sends it before the
/// window exists).
#[must_use]
pub fn first_launch(settings: &Settings, first_profile: Option<&str>) -> Option<LaunchSpec> {
    ProfileState::load(settings).first_launch(settings, first_profile)
}

/// Window options the app relies on: the wgpu renderer, the app id and icon
/// that tie the window to `jetty.desktop`, and egui's
/// clipboard shortcuts turned off so Ctrl+C, Ctrl+V and Ctrl+X reach the
/// shell as keys (copy and paste are Ctrl+Shift+C/V, see `KeyRouter`).
///
/// `transparent` creates the window with an alpha surface: pass `true` only when
/// `[window] opacity` is below 1.0 at start, as an opaque surface is cheaper for the compositor.
/// `gpu` is the power preference the window's adapter is requested with (see [`GpuPower`]);
/// the rest of the wgpu setup is egui-wgpu's default.
#[must_use]
pub fn native_options(transparent: bool, gpu: GpuPower) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([240.0, 160.0])
        .with_title(crate::window_title::APP_TITLE)
        .with_app_id(jetty_platform::APP_ID)
        .with_transparent(transparent);
    if let Some(icon) = crate::icon::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        clipboard_shortcuts: false,
        wgpu_options: egui_wgpu::WgpuConfiguration {
            wgpu_setup: crate::gpu::wgpu_setup(gpu),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Why the app could not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AppError {
    /// eframe was not started with the wgpu renderer.
    #[error("the wgpu renderer is required")]
    NoWgpu,
}

/// How long a notice stays up.
const NOTICE_TIME: Duration = Duration::from_secs(6);
/// Refresh rate assumed when the monitor does not report one.
const DEFAULT_HZ: f32 = 60.0;

/// The connection's lifecycle as the app sees it.
enum Link {
    /// A background thread is connecting (and starting the server if needed).
    Connecting(Receiver<Result<Connection<SocketTransport>, UiError>>),
    /// Connected (the handshake may still be in progress).
    Live(Connection<SocketTransport>),
    /// Connecting failed.
    Failed(String),
}

/// What a confirmation dialog does when the user confirms.
enum Confirmed {
    /// Send these messages.
    Send(Vec<ClientMsg>),
    /// Quit and End Everything.
    QuitAll,
    /// Stop the older server and start this version's.
    RestartServer,
}

/// A modal dialog.
enum Dialog {
    /// Asks before doing something that ends programs.
    Confirm {
        /// The question.
        text: String,
        /// The confirming button's label.
        ok: &'static str,
        /// Done if the user confirms.
        then: Confirmed,
    },
    /// Renames a tab.
    Rename {
        /// The tab.
        tab: TabId,
        /// The text being edited.
        text: String,
    },
    /// The command palette.
    Palette(Palette),
    /// The keyboard shortcuts, as (what, keys) rows built when it opened.
    Shortcuts(Vec<(String, crate::help::ShortcutKeys)>),
    /// The settings dialog (boxed: it is much larger than the rest).
    Settings(Box<settings_view::SettingsDialog>),
    /// Version and license.
    About,
    /// Asks before reopening a session and running its last command again.
    Rerun {
        /// The session to reopen.
        session: SessionId,
        /// The command as shown: in full, control characters made visible.
        command: String,
        /// The question, naming the session.
        label: String,
        /// The session's profile resolved, for starting it again.
        launch: Option<LaunchSpec>,
        /// A profile that no longer exists: its notice shows on reopening.
        missing: Option<String>,
    },
    /// Asks before running the command a restored terminal holds (ADR-0034): the re-run dialog with Run and
    /// Don't Run.
    Held {
        /// The restored terminal.
        term: TerminalId,
        /// The command as shown: in full, control characters made visible.
        command: String,
        /// The question, naming the tab.
        label: String,
    },
    /// Names a new workspace before it is created (New Workspace).
    NewWorkspace {
        /// The text being edited.
        text: String,
    },
    /// Renames a workspace.
    RenameWorkspace {
        /// The workspace.
        workspace: WorkspaceId,
        /// Its name when the dialog opened.
        current: String,
        /// The text being edited.
        text: String,
    },
    /// Asks before Jetty adds hooks to an agent's global settings.
    Consent(dialogs::ConsentDialog),
}

/// What the renderer must pick up the next time it is locked.
// Independent dirty flags, one per renderer setter; a state machine would not model them.
#[allow(clippy::struct_excessive_bools)]
#[derive(Default)]
struct RenderChanges {
    colors: bool,
    font: bool,
    emoji: bool,
    cursor: bool,
    opacity: bool,
    /// `[panes] unfocused_dim`.
    dim: bool,
    ligatures: bool,
    /// The open settings dialog wants the installed font families.
    font_list: bool,
}

/// The notice for a changed `[window] opacity`: a window opened opaque cannot turn
/// transparent, so a value below 1.0 waits for a new window. A transparent window applies
/// every change live and needs no notice.
fn opacity_notice(opened_transparent: bool, new_opacity: f32) -> Option<&'static str> {
    (!opened_transparent && new_opacity < 1.0).then_some("Opacity takes effect in new windows.")
}

/// Pane geometry of the active tab and the shown scratch terminal,
/// recomputed only when the layout, the window area, the scratch height or
/// its visibility changes.
struct Geometry {
    /// The area the layout fills.
    area: egui::Rect,
    /// `(terminal, grid rect snapped to pixels, whole pane rect)`: the active
    /// tab's panes, then the scratch terminal last while it is shown (so it
    /// is resized, prepared and painted like a pane, and is the topmost).
    panes: Vec<(TerminalId, egui::Rect, egui::Rect)>,
    /// Split separators.
    seps: Vec<Separator>,
    /// `(terminal, panel rect)`: the open activity panels of the active
    /// tab, each carved from its pane's rect (so `panes` holds what is left
    /// for the terminal).
    panels: Vec<(TerminalId, egui::Rect)>,
    /// The shown scratch terminal's whole rect.
    scratch: Option<egui::Rect>,
    valid: bool,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            area: egui::Rect::NOTHING,
            panes: Vec::new(),
            seps: Vec::new(),
            panels: Vec::new(),
            scratch: None,
            valid: false,
        }
    }
}

impl Geometry {
    /// The active tab's panes, without the scratch terminal.
    fn tab_panes(&self) -> &[(TerminalId, egui::Rect, egui::Rect)] {
        let n = self
            .panes
            .len()
            .saturating_sub(usize::from(self.scratch.is_some()));
        &self.panes[..n]
    }

    /// The shown scratch terminal's entry in `panes`.
    fn scratch_pane(&self) -> Option<&(TerminalId, egui::Rect, egui::Rect)> {
        self.scratch.and_then(|_| self.panes.last())
    }
}

/// A separator being dragged.
#[derive(Clone, Copy)]
struct SepDrag {
    sep: Separator,
    /// The tab the split is in.
    tab: TabId,
    /// The last ratio dragged to (`None` until the pointer moves).
    ratio: Option<f32>,
}

/// A scrollbar thumb being dragged.
#[derive(Clone, Copy)]
struct ScrollDrag {
    /// The terminal whose thumb is dragged.
    term: TerminalId,
    /// The pointer's distance below the thumb's top when the drag began.
    grab_dy: f32,
    /// The offset the drag last asked the server for (the view's offset at
    /// the press until it sends one): a move sends its target only when the
    /// target differs from it.
    last_sent: u32,
}

/// An activity panel's edge being dragged.
#[derive(Clone, Copy)]
struct PanelDrag {
    /// The terminal whose panel is dragged.
    term: TerminalId,
    /// The width when the drag began.
    start: f32,
}

/// The window's copy of the terminals' statuses.
#[derive(Default)]
struct StatusState {
    /// Each terminal's status, as the server last sent it.
    terminals: HashMap<TerminalId, jetty_protocol::TerminalView>,
    /// The status each terminal was last marked seen at (see
    /// [`crate::status::seen_to_send`]).
    seen_sent: HashMap<TerminalId, jetty_protocol::StatusView>,
    /// Scratch list of the terminals in view, reused every frame.
    visible: Vec<TerminalId>,
}

/// The window's activity panels: each terminal's entries and which panels
/// are open (this window's process only, ADR-0014).
#[derive(Default)]
struct ActivityState {
    /// Each terminal's panel model, created by its first `Activity`.
    panels: HashMap<TerminalId, ActivityPanel>,
    /// Which panels are open.
    open: PanelOpen,
    /// Expanded outputs laid out, kept while drawn.
    galleys: activity_view::LayoutCache<Arc<egui::Galley>>,
}

/// The window's side of the scratch terminal.
#[derive(Default)]
struct ScratchUi {
    /// Whether the shown scratch terminal has the keyboard (see
    /// [`crate::scratch::key_target`]).
    focus: bool,
    /// The height when a drag of the bottom edge started.
    edge_drag: Option<f32>,
}

/// A mouse button held down and reported to a terminal.
#[derive(Clone, Copy)]
struct ReportedPress {
    term: TerminalId,
    button: u8,
    /// The cell last reported for this press: its release goes here when
    /// the pointer's own cell is not known (the pane left the view).
    cell: (u16, u16),
}

/// Progress of the `--grid` option: the window is resized until the first
/// pane holds `target` cells.
struct GridFit {
    target: (u16, u16),
    /// The window size when the last resize was asked for: nothing more is
    /// asked until the window has changed size.
    asked_at: Option<egui::Vec2>,
    attempts: u8,
}

/// Progress of the `--screenshot` debug option.
struct ShotState {
    /// Still to be taken.
    plan: Option<Screenshot>,
    /// Requested and not saved yet.
    in_flight: bool,
    /// Set by the screenshot callback once the image is saved.
    done: Arc<AtomicBool>,
    started: Instant,
}

impl ShotState {
    /// A screenshot to take `plan.after` from now, if any.
    fn new(plan: Option<Screenshot>) -> Self {
        Self {
            plan,
            in_flight: false,
            done: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
        }
    }
}

/// The Jetty client window.
#[allow(clippy::struct_excessive_bools)] // independent window flags: quitting, detached, restart_later
pub struct ClientApp {
    ctx: egui::Context,
    /// The menu and tab bars' colours, derived from the colour scheme.
    chrome: chrome::ChromeColors,
    start_server: StartServer,
    /// The session variables every attach of this window sends ([`AppOptions::env`]).
    client_env: ClientEnv,
    open_window: OpenWindow,
    /// `$VISUAL` and `$EDITOR`, read once at start; they name the editor a link's file opens in.
    editor_env: EditorVars,
    /// The link under the pointer (see `crate::links`).
    links: crate::links::LinkState,
    /// Checks files and asks the desktop for links, off the UI thread.
    link_worker: link_worker::LinkWorker,
    /// The armed link's pill, as last laid out.
    link_pill: Option<links::PillCache>,
    /// A Ctrl+click opened a link: its primary release is Jetty's too, never reported or ending a
    /// selection.
    link_press: bool,
    link: Link,
    /// The latency trace's arrival stamps, shared with every connection's
    /// reader.
    trace: Arc<FrameStamps>,
    /// The latency trace's key-in and paint stamps (see [`crate::latency`]).
    frame_trace: FrameTrace,
    /// Stamped by every terminal paint while the trace is on; read on the
    /// next frame.
    paint_stamp: Arc<PaintStamp>,

    settings: Settings,
    bindings: Vec<(Chord, Action)>,
    /// The shortcut text of the New button's window and split rows.
    new_shortcuts: NewShortcuts,
    /// The profiles' shortcuts and tab bar rows, rebuilt with `bindings`.
    profiles: ProfileState,
    _watcher: Option<Watcher>,
    /// Saves tab bar and font size choices to the config file, and is the
    /// window's one reader of it; `None` if its thread did not start.
    settings_writer: Option<persist::SettingsWriter>,
    /// The settings dialog's Save, until the writer answers it. The window
    /// holds it, not the dialog, so a Save applies whatever became of the
    /// dialog meanwhile (`settings_view::apply_file_reads`).
    pending_save: Option<settings_view::PendingSave>,
    /// Every read of the config file the window applies, reloads and Saves'
    /// read-backs, in the order they were made (`persist::FileRead`).
    settings_rx: Receiver<persist::FileRead>,
    /// The last load's errors (at start or on a reload), until a reload has
    /// none; the settings dialog lists them above its pages.
    config_errors: Vec<String>,
    /// The config file, which the settings dialog's Open config.toml opens.
    settings_path: PathBuf,
    tab_style: TabStyle,
    tab_position: TabPosition,
    font_px: f32,
    ppp: f32,
    /// Cell size in physical pixels, from the renderer.
    cell_px: (f32, f32),
    render_changes: RenderChanges,
    /// Whether the window was created with an alpha surface (opacity below 1.0 at start); it
    /// cannot change afterwards.
    transparent: bool,

    ws: Option<WorkspaceView>,
    /// The window title, kept to the shown workspace's name.
    title: crate::window_title::WindowTitle,
    /// What each tab draws of its focused terminal's git context; recomputed
    /// when a workspace view or the colour scheme arrives.
    tab_decos: Vec<crate::context::TabDeco>,
    /// The active tab's layout as a core layout (ratio overrides applied).
    active_layout: Option<jetty_core::Layout>,
    focused: Option<TerminalId>,
    terms: HashMap<TerminalId, TermView>,
    closed: Vec<SessionView>,
    /// How many terminals need the user across every workspace (0 until the
    /// server says).
    needs_you: u32,
    busy: HashMap<TerminalId, bool>,
    /// Terminal statuses and what was marked seen.
    statuses: StatusState,
    /// The activity panels.
    activity: ActivityState,
    ratios: RatioOverrides,
    geom: Geometry,
    resizes: ResizeTracker,
    /// Update sequence numbers applied this frame, acknowledged after drawing.
    seqs: Vec<u64>,
    /// Views (terminals, the Overview's preview) whose GPU state should be dropped.
    removed: Vec<ViewKey>,
    sent_hz: Option<f32>,

    inbox: Vec<ServerMsg>,
    events: Vec<Event>,
    /// Matches the key tap's keypad records to the frame's presses (ADR-0033).
    key_tags: KeyTagger,
    /// The tag of each of `events`, by index, filled before any mode sees them.
    tags: Vec<Option<KeypadTag>>,
    /// The window lacked the keyboard in this pass, or in one since the tagger last drained the tap while the
    /// window had it: what the tagger drains next may be from before the focus change.
    key_focus_lost: bool,
    /// The key tap while there is no Wayland session: `NoKeyTap`, or a test's.
    other_key_tap: Box<dyn KeyTap>,
    keys: KeyRouter,
    /// Input-method composition: the preedit and the terminal it belongs to.
    ime: ime::ImeUi,
    /// The focus last reported to the server.
    focus: FocusState,
    selection: Option<Selection>,
    /// The terminal a selection drag is in.
    sel_drag: Option<TerminalId>,
    clicks: ClickCounter,
    /// The id the next `Span` or `Search` request carries.
    next_request: u32,
    /// The word-span request whose answer is still wanted: its terminal and id.
    pending_span: Option<(TerminalId, u32)>,
    /// The reported presses held, by report button number (0 left,
    /// 1 middle, 2 right): one per button, each released once.
    reported: [Option<ReportedPress>; 3],
    /// The cell last reported for motion, whichever terminal it went to.
    last_report_cell: Option<(u16, u16)>,
    wheel: WheelAccum,
    sep_drag: Option<SepDrag>,
    /// An activity panel's edge being dragged.
    panel_drag: Option<PanelDrag>,
    /// A scrollbar thumb being dragged.
    scroll_drag: Option<ScrollDrag>,
    /// Each terminal's scrollbar fade and the `display_offset` it last saw (a
    /// change counts as scrolling). One entry per terminal, dropped with it.
    scroll_fades: HashMap<TerminalId, (crate::scrollbar::Fade, u32)>,
    /// Resize mode (arrows move pane edges), tied to the tab it began in.
    resize_mode: Option<TabId>,
    /// Menu mode: the menu bar driven from the keyboard.
    menu: MenuNav,
    /// The search bar, while open (it takes every key first).
    search: crate::search::SearchSlot,
    /// Select mode, while on (it takes every key first).
    select: Option<crate::select_mode::MarkMode>,
    scratch: ScratchUi,
    windows: windows::WindowsUi,
    client_state: ClientState,
    client_state_store: Arc<dyn ClientStateStore>,
    /// Whether a refusal to save over a newer client-state file has been warned about.
    client_state_newer: Arc<jetty_core::NewerOnce>,
    pending_paste: Option<TerminalId>,
    /// Who asked for each outstanding `SelectText*`, in request order: the
    /// server answers every request exactly once, in order.
    copy_targets: VecDeque<CopyTarget>,

    /// The open dialog: opened and closed only through `dialog_slot`.
    dialog: dialog_slot::DialogSlot,
    /// About's icon, loaded the first time About opens.
    about_icon: help::AboutIcon,
    /// Consent requests that arrived while a dialog was open.
    consent_queue: crate::consent::ConsentQueue,
    /// Restored terminals whose held command this window already asked about: Cancel leaves the command held
    /// without asking again here.
    held_asked: std::collections::HashSet<TerminalId>,
    notice: Option<(String, Instant)>,
    quitting: bool,
    detached: bool,
    /// "Later" was chosen on the connected-on-an older-protocol banner.
    restart_later: bool,

    shot: ShotState,
    /// A lost GPU device, handed over by wgpu's callback; it closes the window.
    device_loss: DeviceLoss,
    debug_actions: Vec<Action>,
    palette_sources: Vec<Box<dyn PaletteSource>>,
    grid_fit: Option<GridFit>,
    workspaces: workspaces::WorkspacesUi,
    /// The "Move to repo workspace" toast.
    toasts: crate::toast::Toasts,
    /// The Overview overlay, while open.
    overview: Option<crate::overview::overlay::OverviewState>,
    /// The Overview's grouping, filter and search while it is closed: they
    /// last for the window's life (never saved), Status by default.
    overview_list: crate::overview::ListOptions,
    /// The user's home folder, read once at start (the Overview shows `~`
    /// for it); `None` when unset or not UTF-8.
    home: Option<String>,
    /// Terminals the Overview stopped previewing since the last workspace
    /// view: their late updates are dropped (see `overlay::route_update`).
    stopped_previews: Vec<TerminalId>,
    /// The terminal the Overview's preview holds at its own size while it
    /// has the keyboard, with the size last sent for it (see
    /// `preview_hold`).
    preview_hold: Option<(TerminalId, (u16, u16))>,
    /// The Overview request to open once connected (`AppOptions::overview`).
    pending_overview: Option<OverviewRequest>,
    /// Whether this window still has no workspace.
    empty: empty_window::EmptyWindow,
    /// Raising this window and others, and reporting its focus.
    raise: raise::RaiseUi,
    /// Tests only: every message `send` was given and every setting
    /// `save_setting` queued (see `test_support`).
    #[cfg(test)]
    recorded: test_support::Recorded,
}

impl ClientApp {
    /// Sets up the renderer, the settings watch and the connection.
    ///
    /// # Errors
    /// [`AppError::NoWgpu`] if eframe runs without wgpu.
    // One straight-line setup of every field; splitting it would only scatter the borrows.
    #[allow(clippy::too_many_lines)]
    pub fn new(cc: &eframe::CreationContext<'_>, opts: AppOptions) -> Result<Self, AppError> {
        // The system's monospace font, asked now so its wait overlaps the font scan below; answered
        // once, when the atlas is built, set `font.family` or not: a later clear needs the answer.
        let monospace = jetty_platform::MonospaceFamilies::ask();
        let ctx = cc.egui_ctx.clone();
        // Ctrl+Plus/Minus/0 are font-size shortcuts here, not egui zoom.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        chrome::install_fonts(&ctx);
        let chrome = chrome::chrome_colors(&opts.settings.colors);
        chrome::apply_style(&ctx, &chrome);
        let rs = cc.wgpu_render_state.as_ref().ok_or(AppError::NoWgpu)?;
        let gpu = rs.adapter.get_info();
        tracing::info!(
            adapter = %gpu.name,
            device_type = ?gpu.device_type,
            power_preference = ?opts.gpu_power.preference,
            power_source = opts.gpu_power.source.name(),
            "gpu adapter"
        );
        // What the window does with wgpu's errors (#309): a validation error is logged and panics
        // a debug build only; a lost device closes the window with a failure.
        let validation = jetty_render::ValidationPolicy::for_build(cfg!(debug_assertions));
        rs.device
            .on_uncaptured_error(Arc::new(jetty_render::uncaptured_error_handler(validation)));
        let device_loss = DeviceLoss::new(opts.failure);
        rs.device
            .set_device_lost_callback(jetty_render::device_lost_callback(
                device_loss.on_lost(&ctx),
            ));
        let ppp = ctx.pixels_per_point();
        let s = &opts.settings;
        let mut shared = RenderShared::new(
            &rs.device,
            rs.target_format,
            &s.font,
            &s.emoji_font,
            &s.colors,
            ppp,
            // The desktop's monospace font, then fontconfig's, each as a family name to try.
            move || monospace.answer(),
        );
        shared.set_cursor_style(s.cursor.style);
        let (link_hover, link_armed) = chrome::link_colors(&chrome);
        shared.set_link_colors(link_hover, link_armed);
        let transparent = s.window.opacity < 1.0;
        shared.set_opacity(s.window.opacity);
        shared.set_unfocused_dim(s.panes.unfocused_dim);
        let cell_px = shared.cell_size();
        // One flag for the UI thread's trace: the paint stamp follows it.
        let frame_trace = FrameTrace::new(opts.latency_trace);
        let clock: fn() -> u64 = jetty_platform::monotonic_ns;
        let paint_stamp = Arc::new(PaintStamp::new(frame_trace.on().then_some(clock)));
        let mut resources = RenderResources::new(shared);
        resources.set_paint_stamp(Arc::clone(&paint_stamp));
        rs.renderer.write().callback_resources.insert(resources);

        let profiles = ProfileState::load(s);
        let bindings = load_bindings(s);
        let new_shortcuts = NewShortcuts::new(&bindings);
        let (reads, settings_rx) = unbounded();
        let settings_writer = persist::SettingsWriter::start(
            opts.settings_path.clone(),
            s.clone(),
            reads.clone(),
            ctx.clone(),
        )
        .inspect_err(|e| tracing::warn!(error = %e, "settings changes will not be saved"))
        .ok();
        let watcher = persist::watch_file(
            &opts.settings_path,
            settings_writer.as_ref(),
            s.clone(),
            reads,
            ctx.clone(),
        );

        let empty = empty_window::EmptyWindow::new(&opts.attach);
        let (rx, trace) = if let Some(pre) = opts.connection {
            let wake = ctx.clone();
            pre.conn
                .set_repaint(Box::new(move || wake.request_repaint()));
            (session::connected(pre.conn), pre.trace)
        } else {
            let trace = Arc::new(FrameStamps::new(opts.latency_trace));
            let rx = session::spawn_connect(
                &opts.start_server,
                opts.attach,
                profiles.first_launch(s, opts.first_profile.as_deref()),
                opts.env.clone(),
                &ctx,
                &trace,
            );
            (rx, trace)
        };
        let link = Link::Connecting(rx);
        let mut app = Self {
            start_server: opts.start_server,
            client_env: opts.env,
            trace,
            frame_trace,
            paint_stamp,
            open_window: opts.open_window,
            link_worker: link_worker::LinkWorker::spawn(opts.files, opts.desktop, {
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            }),
            editor_env: opts.editor_env,
            links: crate::links::LinkState::default(),
            link_pill: None,
            link_press: false,
            link,
            chrome,
            tab_style: s.tabs.style,
            tab_position: s.tabs.position,
            font_px: s.font.size_px,
            bindings,
            new_shortcuts,
            settings: opts.settings,
            profiles,
            _watcher: watcher,
            settings_writer,
            pending_save: None,
            settings_rx,
            config_errors: Vec::new(),
            settings_path: opts.settings_path,
            ppp,
            cell_px,
            render_changes: RenderChanges::default(),
            transparent,
            ws: None,
            tab_decos: Vec::new(),
            active_layout: None,
            focused: None,
            terms: HashMap::new(),
            closed: Vec::new(),
            needs_you: 0,
            busy: HashMap::new(),
            statuses: StatusState::default(),
            activity: ActivityState::default(),
            ratios: RatioOverrides::default(),
            geom: Geometry::default(),
            resizes: ResizeTracker::default(),
            seqs: Vec::new(),
            removed: Vec::new(),
            sent_hz: None,
            inbox: Vec::new(),
            events: Vec::new(),
            key_tags: KeyTagger::default(),
            tags: Vec::new(),
            key_focus_lost: false,
            other_key_tap: Box::new(NoKeyTap),
            keys: KeyRouter::default(),
            ime: ime::ImeUi::default(),
            focus: FocusState::default(),
            selection: None,
            sel_drag: None,
            clicks: ClickCounter::default(),
            next_request: 0,
            pending_span: None,
            reported: [None; 3],
            last_report_cell: None,
            wheel: WheelAccum::default(),
            sep_drag: None,
            panel_drag: None,
            scroll_drag: None,
            scroll_fades: HashMap::new(),
            resize_mode: None,
            menu: MenuNav::default(),
            search: crate::search::SearchSlot::default(),
            select: None,
            scratch: ScratchUi::default(),
            windows: windows::WindowsUi::default(),
            client_state: opts.client_state,
            client_state_store: opts.client_state_store,
            client_state_newer: Arc::default(),
            pending_paste: None,
            copy_targets: VecDeque::new(),
            dialog: dialog_slot::DialogSlot::empty(),
            about_icon: help::AboutIcon::default(),
            consent_queue: crate::consent::ConsentQueue::default(),
            held_asked: std::collections::HashSet::new(),
            notice: None,
            quitting: false,
            detached: false,
            restart_later: false,
            shot: ShotState::new(opts.screenshot),
            device_loss,
            debug_actions: opts.debug_actions,
            palette_sources: opts.palette_sources,
            grid_fit: opts.grid.map(|target| GridFit {
                target,
                asked_at: None,
                attempts: 0,
            }),
            workspaces: workspaces::WorkspacesUi::default(),
            toasts: crate::toast::Toasts::default(),
            overview: None,
            overview_list: crate::overview::ListOptions::default(),
            home: jetty_platform::home_dir().and_then(|p| p.into_os_string().into_string().ok()),
            stopped_previews: Vec::new(),
            preview_hold: None,
            pending_overview: opts.overview,
            empty,
            raise: raise::RaiseUi::default(),
            title: crate::window_title::WindowTitle::default(),
            #[cfg(test)]
            recorded: test_support::Recorded::default(),
            ctx,
        };
        app.take_startup_errors(opts.settings_errors);
        Ok(app)
    }

    /// Takes in the settings file's errors at start
    /// (`AppOptions::settings_errors`): the window opens with a notice, and
    /// the settings dialog lists them until a reload has none, as after a
    /// reload with errors.
    fn take_startup_errors(&mut self, errors: Vec<String>) {
        self.notice = notice::startup_notice(&errors);
        self.config_errors = errors;
    }

    /// The connection state; `None` while connecting or after a failure.
    /// A test can set it (`test_support::Recorded::conn_state`).
    fn conn_state(&self) -> Option<ConnState> {
        #[cfg(test)]
        if let Some(state) = &self.recorded.conn_state {
            return Some(state.clone());
        }
        match &self.link {
            Link::Live(c) => Some(c.state()),
            _ => None,
        }
    }

    /// Whether the link is live (the handshake may still be in progress).
    fn is_live(&self) -> bool {
        self.conn_state().is_some()
    }

    /// Queues a message for the server (dropped when not connected).
    fn send(&self, msg: ClientMsg) {
        #[cfg(test)]
        self.recorded.sent.borrow_mut().push(msg.clone());
        if let Link::Live(c) = &self.link {
            c.send(msg);
        }
    }

    /// Tells the server which terminal gained or lost the keyboard's focus
    /// this frame, once the link is live. A release owed to a terminal is dropped on any change: it
    /// must not go to another terminal. Runs in `logic` (a hidden window
    /// too) and again at the end of `ui`, for a change the frame made; a
    /// change is reported once.
    fn report_terminal_focus(&mut self) {
        // While the Overview is open its preview has the keys, or nothing.
        let target = self.overview.as_ref().map_or_else(
            || self.key_target(),
            crate::overview::overlay::OverviewState::typing_target,
        );
        let after = FocusState {
            window: window_has_focus(&self.ctx),
            target,
        };
        let live = self.is_live();
        let mut changes = Vec::new();
        focus_changes(self.focus, after, &mut changes);
        self.focus = remembered_focus(self.focus, after, live);
        if changes.is_empty() || !live {
            return;
        }
        self.keys.forget();
        for (term, focused) in changes {
            self.send(ClientMsg::FocusReport { term, focused });
        }
    }

    /// The part of `logic` that needs no `eframe::Frame` and reads the
    /// window's focus or the settings, in its order: the Overview's rows, the
    /// seen marks, the window's focus report, then the settings and terminal
    /// focus ([`Self::sync_settings_and_focus`]). In `logic` because eframe
    /// calls only `logic` for a hidden window; the steps `logic` runs after it
    /// (tokens, launches, a dropped tab, the title) read neither. The tests'
    /// hidden and shown window passes run this same method.
    fn frame_free_logic(&mut self, ctx: &egui::Context) {
        self.refresh_overview();
        self.send_seen(ctx);
        self.report_focus(ctx);
        // A keypad record must not outlive the window's keyboard focus: no
        // press can claim it, and it must not tag one after focus returns
        // (`tag_keys` also drops what it drains next).
        if !window_has_focus(ctx) {
            self.key_tags.forget();
            self.key_focus_lost = true;
        }
        self.sync_settings_and_focus();
    }

    /// Replaces the key tap used while there is no Wayland session.
    #[cfg(test)]
    fn set_key_tap(&mut self, tap: Box<dyn KeyTap>) {
        self.other_key_tap = tap;
    }

    /// Applies the config file's reloads, sends changed prefs and reports
    /// terminal focus. From [`Self::frame_free_logic`].
    fn sync_settings_and_focus(&mut self) {
        self.reload_settings();
        self.sync_prefs();
        self.report_terminal_focus();
    }

    fn show_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// Shows the menu choices' write errors, then applies the config file's
    /// reads in the order they were made (`apply_file_reads`): the last one
    /// applied is the newest file.
    fn reload_settings(&mut self) {
        let failed = self
            .settings_writer
            .as_ref()
            .map_or_else(Vec::new, persist::SettingsWriter::take_errors);
        for e in failed {
            self.show_notice(format!("Settings not saved: {e}"));
        }
        self.apply_file_reads();
    }

    /// One read of the config file, by the watcher or after a Save. Every
    /// read applies ([`Self::on_settings_loaded`]): a key that failed holds
    /// the value in use. Its errors are shown and kept for the settings
    /// dialog's banner; applying clears the banner, so they are set after it.
    fn apply_reload(&mut self, loaded: Loaded) {
        self.on_settings_loaded(loaded.settings);
        if !loaded.errors.is_empty() {
            let errors: Vec<String> = loaded.errors.iter().map(ToString::to_string).collect();
            self.show_notice(notice::settings_errors(&errors));
            self.config_errors = errors;
        }
    }

    /// Runs the debug actions once the focused terminal has a screen.
    fn run_debug_actions(&mut self) {
        if self.debug_actions.is_empty() {
            return;
        }
        let ready = self
            .focused
            .and_then(|t| self.terms.get(&t))
            .is_some_and(|v| v.grid.rows() > 0);
        if ready {
            for a in std::mem::take(&mut self.debug_actions) {
                self.run_action(a);
            }
        }
    }

    fn maybe_screenshot(&mut self) {
        if self.shot.done.load(Ordering::Acquire) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.shot.in_flight {
            // The capture completes on a later frame; keep frames coming.
            self.ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let Some(plan) = &self.shot.plan else {
            return;
        };
        let remaining = plan.after.saturating_sub(self.shot.started.elapsed());
        if !remaining.is_zero() {
            self.ctx.request_repaint_after(remaining);
            return;
        }
        let Some(plan) = self.shot.plan.take() else {
            return;
        };
        self.shot.in_flight = true;
        let done = Arc::clone(&self.shot.done);
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |img| {
                    (plan.save)(&img);
                    done.store(true, Ordering::Release);
                }),
            ));
        self.ctx.request_repaint_after(Duration::from_millis(50));
    }
}

impl eframe::App for ClientApp {
    /// Nothing behind the panels when the window is transparent, so the desktop shows through
    /// wherever nothing paints.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.transparent {
            [0.0; 4]
        } else {
            // eframe's own default, kept for opaque windows.
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    /// With the latency trace on, stamps the frame's key arrival; it is
    /// logged at the frame's end, so no log write delays the key (see
    /// [`crate::latency`]).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.frame_trace.on() {
            self.frame_trace
                .key_in(&raw_input.events, jetty_platform::monotonic_ns);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.pump_wayland(frame);
        self.poll_link();
        // Here rather than in `ui`: eframe calls only `logic` while the
        // window is hidden, and the reader thread keeps delivering.
        self.drain();
        self.drain_link_worker();
        self.carry_out_raise(frame);
        self.frame_free_logic(ctx);
        self.reveal_tokens(frame);
        self.launch_windows(frame);
        self.claim_dropped_tab();
        self.sync_title();
        if matches!(
            self.conn_state(),
            Some(ConnState::Closed | ConnState::HandedOff)
        ) {
            // The server closed this window on purpose (last terminal ended,
            // or Quit and End Everything), or carried out this launch's
            // request in another window: nothing to detach from.
            self.detached = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.quitting && self.conn_state() != Some(ConnState::Ready) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Here rather than in `ui`: a hidden window closes too.
        self.device_loss.close_if_lost(ctx);
        if self.shot.plan.is_some() || self.shot.in_flight {
            // A screenshot run must draw even if the window is not on screen
            // (eframe skips the ui of hidden windows).
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
        self.close_wayland_if_closing(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        if self.conn_state() == Some(ConnState::Ready) {
            self.pace();
        }
        self.run_debug_actions();
        self.handle_keys();
        self.chrome(ui);
        self.central(ui, frame);
        self.dialogs();
        self.report_terminal_focus();
        self.draw_toast();
        // A token for a reveal clicked or keyed in this frame is asked for now.
        self.reveal_tokens(frame);
        self.frame_done(frame_start);
        self.maybe_screenshot();
        if self.frame_trace.on() {
            self.trace_frame_end();
        }
    }

    fn on_exit(&mut self) {
        self.flush_launches();
        // Closing the window leaves the open dialog unanswered: a consent
        // dialog answers Not now.
        self.close_dialog();
        // Before leaving: a terminal of another window gets its size back
        // now (the server would also end the hold when the connection goes).
        self.end_preview_hold();
        if !std::mem::replace(&mut self.detached, true) {
            self.send(ClientMsg::Detach);
        }
    }
}

/// Whether the window has the operating system's keyboard focus, read so
/// that it is current in `logic` too: egui's `run_logic`, which eframe runs
/// for a pass of `logic` alone (a hidden window), updates `raw.focused` and
/// leaves `focused` as the last drawn pass set it. In a drawn pass the two
/// are equal.
fn window_has_focus(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.raw.focused)
}

/// The configured bindings, or the defaults if the configuration is bad.
fn load_bindings(s: &Settings) -> Vec<(Chord, Action)> {
    jetty_config::bindings(&s.keys).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "bad key bindings; using the defaults");
        jetty_config::default_bindings()
    })
}

/// The profiles' shortcuts, or none if they are bad (the settings loader
/// rejects bad ones, so this only guards against a mismatch).
fn load_profile_bindings(s: &Settings) -> Vec<(Chord, usize)> {
    jetty_config::profile_bindings(&s.profiles, &load_bindings(s)).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "bad profile shortcuts; profiles have none");
        Vec::new()
    })
}

/// What a window derives from the profiles: their shortcuts and tab bar
/// rows (rebuilt when the settings reload), and `HOME` for their folders.
struct ProfileState {
    /// The profiles' shortcuts (chord, profile index).
    bindings: Vec<(Chord, usize)>,
    /// The tab bar's profile list.
    labels: Vec<ProfileLabel>,
    /// `HOME` at start, for profiles that start in `~` or `~/…`.
    home: Option<String>,
}

impl ProfileState {
    /// The state for `s`, with `HOME` read now.
    fn load(s: &Settings) -> Self {
        let bindings = load_profile_bindings(s);
        Self {
            labels: profile_labels(&s.profiles, &bindings),
            bindings,
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
        }
    }

    /// Rebuilds the shortcuts and rows from reloaded settings.
    fn reload(&mut self, s: &Settings) {
        self.bindings = load_profile_bindings(s);
        self.labels = profile_labels(&s.profiles, &self.bindings);
    }

    /// The default profile's launch for a workspace this window's attach
    /// creates. No focused terminal: a `Current` folder is left to the
    /// attach's `cwd_from` (New Window) or the server's default.
    fn default_launch(&self, s: &Settings) -> Option<LaunchSpec> {
        self.first_launch(s, None)
    }

    /// The launch for this window's first workspace: the profile named
    /// `first` if there is one, else the default's (an unknown name is
    /// logged at `warn`).
    fn first_launch(&self, s: &Settings, first: Option<&str>) -> Option<LaunchSpec> {
        let named = first.and_then(|name| {
            let found = s.profiles.iter().find(|p| p.name == name);
            if found.is_none() {
                tracing::warn!(profile = name, "unknown profile; using the default");
            }
            found
        });
        named
            .or_else(|| s.profiles.get(s.default_profile_index()))
            .map(|p| launch_spec(p, None, self.home.as_deref(), s.shell_integration.enabled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A power preference from the setting, for tests that need one.
    fn low_power() -> GpuPower {
        GpuPower::resolve(None, jetty_config::PowerPreference::Low)
    }

    #[test]
    fn native_options_open_at_1280_by_800() {
        assert_eq!(
            native_options(false, low_power()).viewport.inner_size,
            Some(egui::vec2(1280.0, 800.0))
        );
        assert_eq!(
            native_options(true, low_power()).viewport.inner_size,
            Some(egui::vec2(1280.0, 800.0))
        );
    }

    #[test]
    fn native_options_request_the_adapter_with_the_chosen_preference() {
        use egui_wgpu::wgpu::PowerPreference as Wgpu;
        for preference in [Wgpu::LowPower, Wgpu::HighPerformance, Wgpu::None] {
            let gpu = GpuPower {
                preference,
                source: crate::PowerSource::Env,
            };
            let native = native_options(false, gpu);
            let egui_wgpu::WgpuSetup::CreateNew(setup) = native.wgpu_options.wgpu_setup else {
                panic!("a new wgpu setup");
            };
            assert_eq!(setup.power_preference, preference);
            assert_eq!(native.renderer, eframe::Renderer::Wgpu);
        }
    }

    #[test]
    fn opacity_change_needs_a_new_window_notice() {
        let notice = opacity_notice(false, 0.8);
        assert_eq!(notice, Some("Opacity takes effect in new windows."));
        // Back to opaque in an opaque window: nothing to wait for.
        assert_eq!(opacity_notice(false, 1.0), None);
        // A transparent window applies every change live.
        assert_eq!(opacity_notice(true, 0.8), None);
        assert_eq!(opacity_notice(true, 1.0), None);
    }

    #[test]
    fn first_profile_selects_the_launch() {
        let s = Settings::default();
        let state = ProfileState::load(&s);
        let default = state.default_launch(&s).expect("a default profile");
        let named = state
            .first_launch(&s, Some("Claude Code here"))
            .expect("a launch");
        assert_eq!(named.profile, "Claude Code here");
        assert_ne!(named.profile, default.profile);
        assert_eq!(
            state.first_launch(&s, Some("No such profile")),
            Some(default.clone())
        );
        assert_eq!(state.first_launch(&s, None), Some(default));
    }
}
