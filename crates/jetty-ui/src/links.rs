//! The link under the pointer, as pure state: which request is pending, which file link waits on the
//! window's worker, the hover itself and whether Ctrl arms it; plus the pill's text and the escaping of
//! everything it shows. The window (`app::links`) sends the requests, feeds the answers in and draws.
//!
//! # Rules
//! - A request goes out only when the pointer enters a cell outside the hover's ranges, from pointer
//!   movement alone; one is pending at a time, and a newer one replaces it.
//! - An answer is dropped when its id is not the pending one, or when the pointer has left its ranges.
//! - A `File` target becomes a hover only once the worker found the file (`Some` facts); a `Url` or a
//!   refused link hovers at once.
//! - [`LinkState::drop_hover`] forgets the hover, the pending request and the pointer's cell, so nothing
//!   is asked again until the pointer moves.

use std::ops::Range;

use jetty_platform::DesktopApp;
use jetty_preview::{FileFacts, FileKind};
use jetty_protocol::{LinkTargetView, LinkView, Pos, TermUpdate, TerminalId};
use jetty_render::{LinkLook, SelRange};

/// The link under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hover {
    /// The terminal it is in.
    pub term: TerminalId,
    /// What the server answered.
    pub link: LinkView,
    /// For a file: what the worker found. `None` for a URL or a refused link.
    pub facts: Option<FileFacts>,
    /// Ctrl is held.
    pub armed: bool,
    /// For a file: the desktop's app for its type, as the worker named it (for text, the default
    /// `text/plain` app); `None` when unknown or not a file.
    pub app: Option<DesktopApp>,
    /// Its visible cells when it was answered, in viewport cells.
    pub cells: Vec<SelRange>,
    /// The first and last viewport rows `cells` covers.
    pub rows: (u16, u16),
}

impl Hover {
    /// Whether viewport cell `cell` (`(col, row)`) of a grid `cols` wide is one of its cells.
    #[must_use]
    // Read through `ClientApp::armed_link_at`, which Ctrl+click (the next step) uses.
    #[cfg_attr(not(test), expect(dead_code))]
    pub fn covers(&self, cell: (u16, u16), cols: u16) -> bool {
        self.cells.iter().any(|r| {
            r.cols_on_row(cell.1, cols)
                .is_some_and(|(a, b)| cell.0 >= a && cell.0 < b)
        })
    }

    /// How the renderer draws it.
    #[must_use]
    pub fn look(&self) -> LinkLook {
        if self.armed {
            LinkLook::Armed
        } else {
            LinkLook::Hover
        }
    }
}

/// Whether `link` covers the position `at`.
fn covers_pos(link: &LinkView, at: Pos) -> bool {
    link.ranges.iter().any(|r| r.start <= at && at <= r.end)
}

/// Where the pointer is over a terminal: its cell (`(col, row)`) and that cell's position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pointer {
    term: TerminalId,
    cell: (u16, u16),
    at: Pos,
}

/// A `File` answer waiting for the worker's facts.
#[derive(Debug)]
struct Waiting {
    term: TerminalId,
    request: u32,
    link: LinkView,
}

/// What to do with a `Link` answer.
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    /// Nothing: stale, empty, or the pointer has left it.
    Ignore,
    /// Ask the worker about this file; the hover waits for its facts.
    Facts(String),
    /// Hover this link now.
    Hover(LinkView),
}

/// The window's link state; see the module docs.
#[derive(Debug, Default)]
pub(crate) struct LinkState {
    hover: Option<Hover>,
    /// The request whose answer is wanted.
    pending: Option<(TerminalId, u32)>,
    waiting: Option<Waiting>,
    pointer: Option<Pointer>,
    /// Ctrl is held (as of this frame).
    ctrl: bool,
    /// Counts hover changes, so what is built from a hover (the pill) knows when to build again.
    generation: u64,
}

impl LinkState {
    /// The link under the pointer, if any.
    #[must_use]
    pub fn hover(&self) -> Option<&Hover> {
        self.hover.as_ref()
    }

    /// Changes whenever the hover is set or dropped.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The pointer moved over cell `cell` (`(col, row)`) of `term`, at position `at`. Returns `true`
    /// when a request should go out for it (then call [`requested`](Self::requested)). Leaving the
    /// hover's ranges drops it.
    pub fn moved(&mut self, term: TerminalId, cell: (u16, u16), at: Pos) -> bool {
        let here = Pointer { term, cell, at };
        let same = self.pointer == Some(here);
        self.pointer = Some(here);
        if let Some(h) = &self.hover {
            if h.term == term && covers_pos(&h.link, at) {
                return false;
            }
            self.forget_hover();
        }
        !same
    }

    /// A request `request` went out for the pointer's cell in `term`: it is the pending one, and any
    /// file waiting on the worker is superseded.
    pub fn requested(&mut self, term: TerminalId, request: u32) {
        self.pending = Some((term, request));
        self.waiting = None;
    }

    /// Drops the hover, the pending request, a file waiting on the worker and the pointer's cell
    /// (the pointer left the pane, a row under the hover was redrawn, the view scrolled, the terminal
    /// closed, a selection drag started). Returns whether a hover was shown.
    pub fn drop_hover(&mut self) -> bool {
        self.pending = None;
        self.waiting = None;
        self.pointer = None;
        self.forget_hover()
    }

    fn forget_hover(&mut self) -> bool {
        let had = self.hover.take().is_some();
        if had {
            self.generation += 1;
        }
        had
    }

    /// Whether the pointer is in `term` over `link`.
    fn pointer_on(&self, term: TerminalId, link: &LinkView) -> bool {
        self.pointer
            .is_some_and(|p| p.term == term && covers_pos(link, p.at))
    }

    /// Takes the server's answer to request `request` in `term`.
    pub fn answer(&mut self, term: TerminalId, request: u32, link: Option<LinkView>) -> Answer {
        if self.pending != Some((term, request)) {
            return Answer::Ignore;
        }
        self.pending = None;
        let Some(link) = link.filter(|l| self.pointer_on(term, l)) else {
            return Answer::Ignore;
        };
        match &link.target {
            LinkTargetView::File { path, .. } => {
                let path = path.clone();
                self.waiting = Some(Waiting {
                    term,
                    request,
                    link,
                });
                Answer::Facts(path)
            }
            _ => Answer::Hover(link),
        }
    }

    /// Takes the worker's facts for the file answered to request `request` in `term`. Returns the
    /// link to hover: the file is there, its answer is still the newest and the pointer is still on
    /// it.
    pub fn facts(
        &mut self,
        term: TerminalId,
        request: u32,
        facts: Option<&FileFacts>,
    ) -> Option<LinkView> {
        let w = self.waiting.take()?;
        if (w.term, w.request) != (term, request) {
            // Not this one's facts: it still waits for its own.
            self.waiting = Some(w);
            return None;
        }
        (facts.is_some() && self.pointer_on(term, &w.link)).then_some(w.link)
    }

    /// Shows `link` in `term` as the hover, armed if Ctrl is held. `cells` are its visible cells; with
    /// none nothing is shown.
    pub fn set_hover(
        &mut self,
        term: TerminalId,
        link: LinkView,
        facts: Option<FileFacts>,
        app: Option<DesktopApp>,
        cells: Vec<SelRange>,
    ) {
        let first = cells.iter().map(|r| r.start.0).min();
        let last = cells.iter().map(|r| r.end.0).max();
        let (Some(first), Some(last)) = (first, last) else {
            return;
        };
        self.hover = Some(Hover {
            term,
            link,
            facts,
            armed: self.ctrl,
            app,
            cells,
            rows: (first, last),
        });
        self.generation += 1;
    }

    /// Ctrl is held (`true`) or not, as of this frame. Returns whether the hover's look changed.
    pub fn set_ctrl(&mut self, ctrl: bool) -> bool {
        self.ctrl = ctrl;
        match &mut self.hover {
            Some(h) if h.armed != ctrl => {
                h.armed = ctrl;
                true
            }
            _ => false,
        }
    }
}

/// Whether update `u` redraws what a hover over viewport rows `rows` shows, for a terminal whose
/// view was scrolled back `offset` lines and was `dims` (`(cols, rows)`) before it: a changed row
/// among them, a scroll, or a new size.
#[must_use]
pub(crate) fn update_drops_hover(
    rows: (u16, u16),
    offset: u32,
    dims: (u16, u16),
    u: &TermUpdate,
) -> bool {
    u.display_offset != offset
        || (u.cols, u.rows) != dims
        || u.changed
            .iter()
            .any(|r| r.index >= rows.0 && r.index <= rows.1)
}

/// The pill's text, plain, with the byte range shown bold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PillText {
    /// Everything shown, escaped.
    pub text: String,
    /// The part shown bold (the app's name, or the URL), if any.
    pub bold: Option<Range<usize>>,
}

impl PillText {
    /// Appends `s` as shown (escaped), bold or not.
    fn push(&mut self, s: &str, bold: bool) {
        let start = self.text.len();
        push_shown(&mut self.text, s);
        if bold {
            self.bold = Some(start..self.text.len());
        }
    }
}

/// The most characters of any one piece of text (a URL, a path) the pill shows; past it, "…".
const MAX_SHOWN_CHARS: usize = 300;

/// Whether `c` is shown as U+FFFD: a C0 or C1 control, DEL, or a bidirectional embedding, override or
/// isolate (which could make shown text read as something else).
fn hidden_char(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Appends `s` to `out` as the pill shows it: controls and bidi controls as U+FFFD, at most
/// [`MAX_SHOWN_CHARS`] characters, then "…".
fn push_shown(out: &mut String, s: &str) {
    for (i, c) in s.chars().enumerate() {
        if i == MAX_SHOWN_CHARS {
            out.push('…');
            return;
        }
        out.push(if hidden_char(c) { '\u{fffd}' } else { c });
    }
}

/// `path` with `home` shown as `~` (`home` itself, or a path under it).
fn shorten_home<'a>(path: &'a str, home: Option<&str>) -> std::borrow::Cow<'a, str> {
    let home = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| !h.is_empty());
    match home.and_then(|h| path.strip_prefix(h)) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}").into(),
        _ => path.into(),
    }
}

/// The pill for a link to `target`: what Ctrl+click will do, or why it won't.
///
/// `facts` are the worker's for a file; `opener` names what opens it: for text, the editor
/// `plan_open` chose (`None`: the desktop opener); for an image, audio or video, the desktop's
/// default app (`None`: unknown). `home` is shown as `~` in paths. For the desktop opener the pill
/// reads "Open · {path}" with nothing bold; a text file's line follows as ", line {n}".
#[must_use]
pub(crate) fn pill_text(
    target: &LinkTargetView,
    facts: Option<&FileFacts>,
    opener: Option<&str>,
    home: Option<&str>,
) -> PillText {
    let mut p = PillText::default();
    let open_with = |p: &mut PillText| match opener {
        Some(name) => {
            p.push("Open in ", false);
            p.push(name, true);
            p.push(" · ", false);
        }
        None => p.push("Open · ", false),
    };
    match target {
        LinkTargetView::Url(url) => {
            p.push("Open ", false);
            p.push(url, true);
        }
        LinkTargetView::File { path, line, .. } => {
            let shown = shorten_home(path, home);
            match facts.map(|f| f.kind) {
                Some(FileKind::Text) => {
                    open_with(&mut p);
                    p.push(&shown, false);
                    if let Some(n) = line {
                        p.push(&format!(", line {n}"), false);
                    }
                }
                Some(FileKind::Image | FileKind::Audio | FileKind::Video) => {
                    open_with(&mut p);
                    p.push(&shown, false);
                }
                Some(FileKind::Folder) => {
                    p.push("Open folder · ", false);
                    p.push(&shown, false);
                }
                // `Other`, and no facts (never hovered).
                _ => {
                    p.push(&shown, false);
                    p.push(" · Jetty opens text and media files only", false);
                }
            }
        }
        LinkTargetView::RefusedScheme(scheme) => {
            p.push("Jetty doesn't open ", false);
            p.push(scheme, false);
            p.push(": links", false);
        }
        LinkTargetView::RefusedHost(host) => {
            p.push("File on ", false);
            p.push(host, false);
            p.push(", not this computer", false);
        }
        // A target a newer server names: say nothing it could mislead with.
        _ => p.push("Jetty doesn't open this link", false),
    }
    p
}
