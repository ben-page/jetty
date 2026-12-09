# UI refresh 1: the chrome — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jetty's own UI looks modern and simple: bundled Inter at about 10 pt, roomier menus and tabs with no
separator lines, quiet pill tabs, a split `[+ New | ▾]` button, a right-aligned Overview button with a needs-you
badge, and `crisp-dark` as the default colour scheme.

**Architecture:** A new `jetty-ui::chrome` module owns the chrome's look: it installs the fonts once, and derives
egui's style and a `ChromeColors` value from the active `ColorScheme`, applied at start and whenever the scheme
changes. The tab bar and the new split button draw from `ChromeColors`. The badge's count is computed by the server
(one appended `ServerMsg`) and pushed to every window.

**Tech Stack:** Rust, egui/eframe 0.38, serde wire protocol (`jetty-protocol`), `jetty-server` router.

**Spec:** `docs/superpowers/specs/2026-12-08-ui-refresh-design.md` (piece 1). Read its Anti-goals and piece 1 before
Task 1.

## Global Constraints

- `scripts/check.sh` (fmt, clippy `-D warnings`, `cargo test --workspace`, `cargo deny check`) passes before every
  commit. Conventional Commits scoped by crate (`feat(jetty-ui): …`). Stage by path.
- `jetty-core` stays pure; nothing in this plan touches it.
- No line in the chrome drawn just to separate things: no accent bars, stripes, panel separators or borders between
  the menu bar, tab bar and panes. The tab-drag outline stays. Lines inside the pane area are unchanged.
- No tab changes width when its state changes (hover, active, status marker, close button, tint arriving) (R25).
- Chrome text: Inter, `Body` and `Button` about 13.5 points; `Small` and `Heading` scaled by the same ratio (13.5/13).
- Spacing: menu button padding about 10×5; menu bar inner margin about 6 vertical, 10 horizontal; `TAB_H` about 32,
  `PAD` about 14, `GAP` about 4; active tab corner radius about 7; tint dot about 6 pt.
- Chrome background: the scheme background moved about 3% toward its foreground; hover and active fills further
  along the same line. Strong text: the scheme foreground; dim text: the scheme's bright black (palette 8).
- Inter is shipped unmodified (SIL OFL 1.1 with Reserved Font Name: no subsetting or renaming), with its licence,
  under `assets/fonts/`. Binary growth under about 1 MB.
- crisp-dark: foreground `#dadada`, background `#1b1c1f`, selection `#213546`. crisp-light: foreground `#1c1e22`,
  background `#eeeeeb`, selection `#bfd4e7`. Palettes from `github.com/ben-page/zellij-theme-crisp` (CC0).
- GUI checks run sandboxed (temp `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`); screenshots on X11
  (`env -u WAYLAND_DISPLAY DISPLAY=:0`). Never connect to or stop the owner's live Jetty.

## Review Focus

1. **A tab whose state changes while the bar wraps** (it becomes active, gets a status, is hovered, or its repo tint
   arrives when git context loads): every tab keeps its width, so no row gains or loses a tab. Test in Task 3.
2. **A light scheme** (`crisp-light`, `solarized-light`) or a user who overrides only `[colors] background`: the
   chrome follows the actual background and its text stays readable. Test in Task 2.
3. **A glyph the chrome draws that Inter lacks** (`▾`, `×`, the built-in profile icons): it still renders through
   the fallback fonts and is not a box. Test in Task 2.
4. **A Needs-you terminal that is muted, closed or moved to another workspace:** the badge count drops; a window that
   attaches later gets the current count at once. Tests in Task 5.
5. **No focused terminal** (an empty tab bar, or a window still connecting): the split button's Split entries are
   disabled, not sending a split for a stale terminal. Test in Task 4.

---

### Task 0: Pre-flight scan

**Files:** none changed. Record every finding that differs from this plan in the ledger (see Task 6).

- [ ] **Step 1: Check the egui 0.38 APIs this plan names** in `~/.cargo/registry/src/*/egui-0.38.0` and
  `epaint-0.38.0`: `egui::FontDefinitions`/`FontData::from_static`, adding a named family
  (`FontFamily::Name(..)`), `Context::set_fonts`, `Context::all_styles_mut` or `set_style`, `Visuals::dark()/light()`,
  `Panel::show_separator_line(bool)` (found at `containers/panel.rs:365` when this plan was written), `Panel::frame`,
  `Layout::right_to_left`. Where a name differs, use the real one and note it.
- [ ] **Step 2: Check the protocol version.** `crates/jetty-protocol/src/lib.rs` `PROTO_VERSION` was 10. Run
  `git log --oneline main -- crates/jetty-protocol` and `git branch -a --list 'plan/*'`; if another branch has
  bumped it, Task 5 takes the next free number at rebase time.
- [ ] **Step 3: Check the server facts Task 5 relies on:** `Model::terminal(t)` returning an info with `.attention`
  (`crates/jetty-server/src/overview_view.rs:86` used it), `Router::give_workspaces` called on attach
  (`router.rs:472`), `Router::publish_overview` taking `overview_dirty` (`router/observers.rs`), and whether
  `set_attention` and terminal removal set `overview_dirty`.
- [ ] **Step 4: Get Inter.** Download the official Inter 4.1 release zip from `github.com/rsms/inter/releases` and
  find the static `Inter-Regular.ttf` and `Inter-Medium.ttf` (or `.otf` if no TTF) and the licence file. Record the
  zip's URL and each file's `sha256sum` and size. If the two files together exceed 1.2 MB, stop and report to the
  owner before Task 2.

### Task 1: Crisp schemes, crisp-dark the default

**Files:**
- Modify: `crates/jetty-config/src/schemes.rs` (names, `scheme`, module doc credit, tests)
- Modify: `crates/jetty-config/src/settings.rs` (`ColorScheme` doc, `Default`, test `default_is_jetty_dark`)
- Modify: `docs/user/settings.md:36,48` (default and list)
- Test: `crates/jetty-config/src/schemes.rs` tests, `crates/jetty-config/src/settings.rs` tests

**Interfaces:**
- Produces: `SCHEME_NAMES` = `["crisp-dark", "crisp-light", "jetty-dark", "solarized-dark", "solarized-light",
  "gruvbox-dark"]`; `scheme("crisp-dark")`, `scheme("crisp-light")`; `ColorScheme::default() ==
  scheme("crisp-dark")`; `scheme("jetty-dark")` keeps today's values.

- [ ] **Step 1: Write the failing tests** in `schemes.rs` tests, next to `pinned_values`:

```rust
const CRISP_DARK_PAL: &str = "#33353a #fe6f63 #83ca40 #dab05e #44aefe #ba81e7 #3dbbca #dadada #8b8d96 #fe958a #a0da6f #eccc8d #7dc3fe #cda3ef #7dd1db #f2f1ec";
const CRISP_LIGHT_PAL: &str = "#1c1e22 #ac2220 #1d6717 #705419 #1654b7 #8526bd #1b626b #c4c3bd #4e5157 #c02826 #23741c #80601d #1b5fcd #962bd5 #216e78 #ffffff";

#[test]
fn crisp_values_are_pinned() {
    let d = scheme("crisp-dark").unwrap();
    assert_eq!((d.foreground, d.background, d.selection), (h("#dadada"), h("#1b1c1f"), h("#213546")));
    assert_eq!(d.palette, pal(CRISP_DARK_PAL));
    let l = scheme("crisp-light").unwrap();
    assert_eq!((l.foreground, l.background, l.selection), (h("#1c1e22"), h("#eeeeeb"), h("#bfd4e7")));
    assert_eq!(l.palette, pal(CRISP_LIGHT_PAL));
}

#[test]
fn jetty_dark_keeps_its_v0_values() {
    let j = scheme("jetty-dark").unwrap();
    assert_eq!((j.foreground, j.background), (h("#d8d8d8"), h("#181818")));
}
```

  Re-check both palettes against `~/Solutions/zellij-theme-crisp/themes/crisp-{dark,light}.kdl`
  `terminal_colors` (order: black, red, green, yellow, blue, magenta, cyan, white, then the bright ones). Cursor:
  the scheme foreground (ruling R1). Rename `default_is_jetty_dark` in `settings.rs` to `default_is_crisp_dark`,
  asserting `Settings::default().colors == schemes::scheme("crisp-dark").unwrap()` and that a file with
  `scheme = "crisp-dark"` loads to `ColorScheme::default()`.

- [ ] **Step 2: Run** `cargo test -p jetty-config` — expected: FAIL (`crisp-dark` unknown).
- [ ] **Step 3: Implement.** Move today's `Default` values into a `JETTY_DARK: ColorScheme`-building path so
  `"jetty-dark"` no longer means "the default"; make `Default` the crisp-dark values; add both names first in
  `SCHEME_NAMES`. Update the module doc (credit Crisp, CC0) and the `[colors]` doc (default `crisp-dark`), and
  `docs/user/settings.md`.
- [ ] **Step 4: Run** `cargo test --workspace` — expected: PASS. A test elsewhere that pinned the old default's
  values (search `0x18, 0x18, 0x18`, `d8d8d8`; `crates/jetty-render/src/pipeline.rs:700` is one candidate) switches
  to `scheme("jetty-dark")` only if it asserts those values; one that merely needs *a* scheme stays on `default()`.
- [ ] **Step 5: Commit** `feat(jetty-config): crisp-dark and crisp-light schemes; crisp-dark is the default`.

### Task 2: The chrome module: fonts, style, colours, no separator lines

**Files:**
- Create: `assets/fonts/Inter-Regular.ttf`, `assets/fonts/Inter-Medium.ttf`, `assets/fonts/OFL.txt` (from Task 0)
- Create: `crates/jetty-ui/src/chrome.rs`
- Modify: `crates/jetty-ui/src/lib.rs` (`pub mod chrome;`)
- Modify: `crates/jetty-ui/src/app.rs` (`ClientApp::new` ~L560, the settings reload ~L745–791, a `chrome:
  ChromeColors` field)
- Modify: `crates/jetty-ui/src/app/view.rs` (`chrome()` menu panel; `tab_panel()` ~L229: frames, no separator)
- Modify: `crates/jetty-ui/src/profiles.rs` test `built_in_icons_and_the_profile_button_render_in_the_chrome_font`
- Test: `crates/jetty-ui/src/chrome.rs` tests

**Interfaces:**
- Produces:
  - `pub struct ChromeColors { pub bg: Color32, pub hover: Color32, pub active: Color32, pub popup: Color32, pub strong: Color32, pub text: Color32, pub dim: Color32 }` (`Copy`, `PartialEq`, `Debug`)
  - `pub fn chrome_colors(scheme: &ColorScheme) -> ChromeColors`
  - `pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb` — per channel `round(a + (b - a) * t)`
  - `pub fn fonts() -> egui::FontDefinitions` — Inter Regular first in `Proportional`, egui's defaults after it;
    a named family `MEDIUM` (`"inter-medium"`) holding Inter Medium then the same fallbacks
  - `pub fn medium(size: f32) -> egui::FontId` — `FontId::new(size, FontFamily::Name(MEDIUM.into()))`
  - `pub fn install_fonts(ctx: &egui::Context)` — once, in `ClientApp::new`
  - `pub fn apply_style_to(style: &mut egui::Style, colors: &ChromeColors)` — text sizes, spacing, visuals (pure;
    tests call it)
  - `pub fn apply_style(ctx: &egui::Context, colors: &ChromeColors)` — `apply_style_to` on every style the context
    holds
  - `pub fn menu_frame(colors: &ChromeColors) -> egui::Frame`, `pub fn bar_frame(colors: &ChromeColors) -> egui::Frame`
  - `ClientApp.chrome: ChromeColors`, refreshed with `apply_style` wherever `render_changes.colors` is set

Values: `bg = mix(background, foreground, 0.03)`, `hover = mix(.., 0.07)`, `active = mix(.., 0.10)`,
`popup = mix(.., 0.06)`, `strong = foreground`, `text = mix(foreground, background, 0.25)`, `dim = palette[8]`.
Dark visuals (`Visuals::dark()` as the base) when the background's relative luminance is below 0.5, else
`Visuals::light()`.

- [ ] **Step 1: Write the failing tests** in `chrome.rs`:

```rust
#[test]
fn crisp_dark_chrome_is_a_shade_off_the_terminal() {
    let c = chrome_colors(&jetty_config::scheme("crisp-dark").unwrap());
    assert_eq!(c.bg, Color32::from_rgb(0x21, 0x22, 0x25));
    assert_eq!(c.active, Color32::from_rgb(0x2e, 0x2f, 0x32));
    assert_eq!(c.strong, Color32::from_rgb(0xda, 0xda, 0xda));
}

#[test]
fn chrome_follows_an_overridden_background() { /* crisp-dark with background = #000000: c.bg == mix(#000000, #dadada, 0.03) */ }

#[test]
fn chrome_text_is_readable_on_every_scheme() {
    // WCAG contrast ratio (relative luminance) of strong and text against bg >= 4.5, and of strong against active >= 4.5,
    // for every name in jetty_config::SCHEME_NAMES.
}

#[test]
fn chrome_glyphs_render_with_jetty_fonts() {
    // ctx.set_fonts(fonts()); run one frame; for "▾", "×", "+ New" and every default_profiles() icon:
    // ctx.fonts_mut(|f| f.has_glyphs(&FontId::proportional(13.5), g)) and the same for medium(13.5).
}
```

  `has_glyphs` usage and the one-frame setup are in `profiles.rs::built_in_icons_and_the_profile_button_render_in_the_chrome_font`;
  that test now installs `fonts()` first (the chrome font is Inter, not egui's default).
- [ ] **Step 2: Run** `cargo test -p jetty-ui chrome` — expected: FAIL (module missing).
- [ ] **Step 3: Implement `chrome.rs`** with the interfaces above. `fonts()` loads the TTFs with
  `include_bytes!("../../../assets/fonts/Inter-Regular.ttf")` (the path `icon.rs:8` uses for the icon). In
  `apply_style`: the text sizes from Global Constraints (`Monospace` unchanged, ruling R2), button padding 10×5,
  visuals' `panel_fill = bg`, `window_fill = popup`, `widgets.inactive.weak_bg_fill = TRANSPARENT`,
  `widgets.hovered.weak_bg_fill = hover`, `widgets.active.weak_bg_fill = active`, text colours from `text`/`strong`,
  window and menu strokes transparent. `menu_frame` fills `bg` with margin 10 horizontal × 6 vertical; `bar_frame`
  fills `bg` with the tab bar's margin.
- [ ] **Step 4: Wire it.** `ClientApp::new`: `chrome::install_fonts(&ctx)`, compute `chrome_colors(&s.colors)`,
  `apply_style`. Settings reload: where `render_changes.colors` is set, recompute and re-apply. `view.rs`: the
  `jetty-menu` and `jetty-tabs` panels use `.frame(chrome::menu_frame(..))` / `bar_frame(..)` and
  `.show_separator_line(false)`; drop the tab panel's `add_space(2.0)` pair in favour of the frame's margin.
- [ ] **Step 5: Run** `cargo test --workspace` — expected: PASS. Text snapshot tests (`*.snap`) must not change; a
  change means behaviour moved, not just looks.
- [ ] **Step 6: Commit** `feat(jetty-ui): bundled Inter, roomier chrome derived from the colour scheme` (include the
  Inter zip URL and sha256 sums from Task 0 in the body).

### Task 3: Style-A tabs

**Files:**
- Modify: `crates/jetty-ui/src/tabs.rs` (constants L22–37, `TabBarModel`, `tab_bar`, `tab_width`, `draw_tab`,
  `paint_tab_fill`, `draw_marker`; tests)
- Modify: `crates/jetty-ui/src/app/view.rs` (`tab_panel` passes `colors`)

**Interfaces:**
- Consumes: `ChromeColors`, `chrome::medium` (Task 2).
- Produces: `TabBarModel.colors: &ChromeColors`; `fn measure_font(style: &egui::Style) -> FontId` (medium, at the
  `Button` size: every title is measured with it, so selecting a tab never changes widths); `fn marker_slot(tab: Rect) -> Rect` (the rect the status marker and
  the hover `×` share); `tab_width(text_w)` = `text_w + 2.0 * PAD + GAP + MARK_W + TINT_W`.

Constants: `TAB_H = 32.0`, `PAD = 14.0`, `GAP = 4.0`, `RADIUS = 7`, `TINT_D = 6.0`, `TINT_W = TINT_D + 6.0`.
Remove `STRIPE_W`, `TINT_BLEND`, the bottom accent bar and the fill blend.

- [ ] **Step 1: Write the failing tests** (the `tabs()` fixture and `tab_rows` helper in `tabs.rs` tests build the
  state):

```rust
#[test]
fn every_tab_reserves_the_marker_and_tint_width() {
    assert_eq!(tab_width(50.0), 50.0 + 2.0 * PAD + GAP + MARK_W + TINT_W);
}

#[test]
fn titles_are_measured_in_the_active_tabs_font() {
    let mut style = egui::Style::default();
    chrome::apply_style_to(&mut style, &chrome::chrome_colors(&jetty_config::ColorScheme::default()));
    let f = measure_font(&style);
    assert_eq!(f.family, egui::FontFamily::Name(chrome::MEDIUM.into()));
    assert_eq!(f.size, egui::TextStyle::Button.resolve(&style).size);
}

#[test]
fn the_close_button_shares_the_marker_slot() {
    let tab = Rect::from_min_size(pos2(10.0, 0.0), vec2(120.0, TAB_H));
    let slot = marker_slot(tab);
    assert!(tab.contains_rect(slot));
    assert_eq!(slot.right(), tab.right() - PAD);
    assert_eq!(slot.width(), MARK_W);
}
```

  Update `every_tab_reserves_the_marker_width` (it pins the old formula) into the first test above.
- [ ] **Step 2: Run** `cargo test -p jetty-ui tabs` — expected: FAIL.
- [ ] **Step 3: Implement.** Measure every title with `chrome::medium(size)` (size from `TextStyle::Button`). Draw:
  inactive tabs no fill and `colors.dim` text in the regular font; hovered tabs `colors.hover`; the active tab
  `colors.active` and `colors.strong` text in the medium font; corner radius `RADIUS`. The repo tint is a filled
  circle of diameter `TINT_D` at the left inside `PAD`, the title after it; every tab leaves that space whether it
  has a tint or not. While hovered, the marker slot shows `×` (in `colors.text`, `colors.strong` when the pointer is
  on it) instead of the marker; a click whose pointer is in `marker_slot` gives `Command::CloseTab(index)`, any other
  click `SelectTab`. Middle-click, drag-and-drop, the drag outline, tooltip and context menu are unchanged.
- [ ] **Step 4: Run** `cargo test --workspace` — expected: PASS.
- [ ] **Step 5: Commit** `feat(jetty-ui): quiet pill tabs with a tint dot and a hover close button`.

### Task 4: The split `[+ New | ▾]` button

**Files:**
- Create: `crates/jetty-ui/src/new_button.rs`
- Modify: `crates/jetty-ui/src/lib.rs`, `crates/jetty-ui/src/tabs.rs` (replace `new_tab_buttons`, `PLUS_W`,
  `DROP_W`; `TabBarModel.focused`), `crates/jetty-ui/src/app/view.rs` (`tab_panel` passes `focused`)
- Test: `crates/jetty-ui/src/new_button.rs` tests

**Interfaces:**
- Consumes: `ChromeColors` (Task 2), `ProfileLabel` (`profiles.rs`), `Command::{NewTab, NewTabWith, NewWindow,
  Split}` (`menus.rs`).
- Produces:
  - `pub enum NewItem { Profile(usize), Separator, NewWindow, Split(SplitDir) }`
  - `pub fn new_menu_items(profiles: usize) -> Vec<NewItem>` — profiles in order, `Separator`, `NewWindow`,
    `Split(Right)`, `Split(Down)`
  - `pub fn item_command(item: &NewItem, focused: Option<TerminalId>) -> Option<Command>` — `None` for `Separator`
    and for `Split` without a focused terminal (drawn disabled)
  - `pub fn new_button(ui: &mut Ui, profiles: &[ProfileLabel], focused: Option<TerminalId>, colors: &ChromeColors) -> Option<Command>`
  - `TabBarModel.focused: Option<TerminalId>` (the active tab's focused terminal, from `view.rs`)

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn the_list_is_profiles_then_window_and_splits() {
    assert_eq!(new_menu_items(2), vec![NewItem::Profile(0), NewItem::Profile(1), NewItem::Separator,
        NewItem::NewWindow, NewItem::Split(SplitDir::Right), NewItem::Split(SplitDir::Down)]);
}

#[test]
fn splits_need_a_focused_terminal() {
    let t = TerminalId::from(7);
    assert_eq!(item_command(&NewItem::Split(SplitDir::Right), None), None);
    assert_eq!(item_command(&NewItem::Split(SplitDir::Down), Some(t)), Some(Command::Split(t, SplitDir::Down)));
    assert_eq!(item_command(&NewItem::Profile(1), None), Some(Command::NewTabWith(1)));
    assert_eq!(item_command(&NewItem::NewWindow, None), Some(Command::NewWindow));
}
```

- [ ] **Step 2: Run** `cargo test -p jetty-ui new_button` — expected: FAIL.
- [ ] **Step 3: Implement.** One unit after the last tab: `+ New` then `▾`, no frame until the pointer is over
  either half, then one rounded `colors.hover` fill under both with a faint divider between them (ruling R3:
  `colors.active` at 1 pt; it is a hover affordance, not a separator in the chrome). `+ New` gives
  `Command::NewTab`; `▾` opens the list as a `MenuButton` popup; profile rows keep today's icon, name and shortcut
  text; New Window and the splits show the same shortcut text the menu bar shows for them (find the label helper
  `menus/entries.rs` uses). Tooltips: "New Tab" and "New…". The tab bar reserves the button's measured width where
  it reserved `PLUS_W + DROP_W`.
- [ ] **Step 4: Run** `cargo test --workspace` — expected: PASS.
- [ ] **Step 5: Commit** `feat(jetty-ui): split New button with profiles, New Window and splits`.

### Task 5: The needs-you count: protocol and server

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs` (`ServerMsg`: append `NeedsYou`), `crates/jetty-protocol/src/lib.rs`
  (`PROTO_VERSION`, version history), `crates/jetty-protocol/tests/golden.rs` (`proto_version_is_10`,
  `server_messages_are_pinned`)
- Modify: `crates/jetty-server/src/router.rs` (field `sent_needs_you: Option<u32>`; the `run` loop ~L333; attach
  ~L472), `crates/jetty-server/src/router/status.rs` (`needs_you_count`, `publish_needs_you`, `give_needs_you`)
- Modify: `crates/jetty-ui/src/app/session.rs` (~L216: handle the message), `crates/jetty-ui/src/app.rs`
  (field `needs_you: u32`)
- Test: `crates/jetty-protocol/tests/golden.rs`, `crates/jetty-server/src/router/status.rs` tests,
  `crates/jetty-server/tests/status.rs`

**Interfaces:**
- Produces:
  - `ServerMsg::NeedsYou { count: u32 }`, appended last. Doc: "How many terminals need the user (Needs you, not
    muted) across every workspace. Sent to every window when it attaches and whenever it changes. Appended in
    `PROTO_VERSION` 11."
  - `Router::needs_you_count(&self) -> u32` — live terminals whose `self.status.status(t) == Status::NeedsYou` and
    whose `Model::terminal(t)` attention is not `Attention::Muted` (the rule `jetty-tray/src/menu.rs::needs_you_count`
    applies to the Overview)
  - `ClientApp.needs_you: u32` (0 until the first message)
- Decision (ruling R4): **`jetty-tray` keeps computing its count from the Overview.** It needs the full Overview for
  its menu anyway, so switching it would add a message to handle and save nothing.

- [ ] **Step 1: Write the failing tests.**
  - `golden.rs`: rename `proto_version_is_10` to `_11` (assert 11); add `ServerMsg::NeedsYou { count: 3 }` to
    `server_messages_are_pinned`. Work out the expected hex from how the codec writes the other unit-like variants
    in that test (the variant's index, then `count`); if the run disagrees, explain the difference before accepting
    the run's bytes.
  - Router unit test in `router/status.rs` tests (its fixtures build a router with terminals and apply
    `StatusInput`s, e.g. `tab_status_is_loudest_terminal`): two terminals reporting `ReportState::Blocked` give
    `needs_you_count() == 2`; muting one (`set_attention(t, AttentionView::Muted)`) gives 1; forgetting the other
    gives 0.
  - Integration test in `tests/status.rs`, beside `osc7501_blocked_reaches_tab_status` (which builds a Needs-you
    terminal with `osc7501("state=blocked:app=demo")`): `needs_you_count_reaches_every_window` — client A makes its
    terminal Needs you; A receives `NeedsYou { count: 1 }` (use `TestClient::wait_for`); a client B attached after
    that receives `NeedsYou { count: 1 }` right after attaching; A types `\r` (user input clears Needs you) and both
    receive `NeedsYou { count: 0 }`.
- [ ] **Step 2: Run** `cargo test -p jetty-protocol -p jetty-server` — expected: FAIL.
- [ ] **Step 3: Implement.** Append the variant; bump `PROTO_VERSION` to 11 (or the next free number, Task 0
  Step 2) with a history line. In `run`, read `overview_dirty` before `publish_overview()` takes it; when it was
  set, `publish_needs_you()` computes the count and, if it differs from `sent_needs_you`, sends it to every client in
  `self.clients` (windows, including empty ones; not observers) and stores it. On attach, beside
  `give_workspaces(w)`, `give_needs_you(w)` sends the current count to `w` alone. If Task 0 Step 3 found that
  `set_attention` or terminal removal does not set `overview_dirty`, set it there: the Overview shows attention, so
  it is stale too. Client: `ServerMsg::NeedsYou { count } => { self.needs_you = count; }` and request a repaint.
- [ ] **Step 4: Run** `cargo test --workspace` — expected: PASS.
- [ ] **Step 5: Commit** `feat(jetty-protocol): ServerMsg::NeedsYou, the needs-you count for every window`
  (server and client in the same commit: one compile unit).

### Task 6: The Overview button and badge; closing checks

**Files:**
- Modify: `crates/jetty-ui/src/menus.rs` (`menu_bar` gains `overview: OverviewButton`), `crates/jetty-ui/src/app/view.rs`
  (`chrome()` builds it), `crates/jetty-ui/src/menus/keyboard.rs` if menu mode draws its own bar
- Test: `crates/jetty-ui/src/menus/tests.rs`

**Interfaces:**
- Consumes: `ClientApp.needs_you` (Task 5), `ChromeColors` (Task 2), `Command::OpenOverview`.
- Produces:
  - `pub struct OverviewButton { pub count: u32, pub open: bool, pub shown: bool }`
  - `pub fn badge_text(count: u32) -> Option<String>` — `None` for 0, `"1"`…`"99"`, `"99+"` above 99 (ruling R5)

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn badge_counts_and_caps() {
    assert_eq!(badge_text(0), None);
    assert_eq!(badge_text(1).as_deref(), Some("1"));
    assert_eq!(badge_text(99).as_deref(), Some("99"));
    assert_eq!(badge_text(100).as_deref(), Some("99+"));
}
```

- [ ] **Step 2: Run** `cargo test -p jetty-ui badge` — expected: FAIL.
- [ ] **Step 3: Implement.** In `menu_bar`, after the menus (both menu modes), a right-to-left layout holds an
  "Overview" button: `colors.hover` fill when hovered, `colors.active` while the Overview is open; the badge after
  the label is a rounded pill in the Needs-you marker's colour (`status::marker(StatusView::NeedsYou)`, today
  `#e5a50a`, ruling R6) with `colors.bg`-coloured text. Click gives `Command::OpenOverview` (which toggles,
  `app/overview.rs::toggle_overview`). `shown` is false in a window with no workspace (ruling R7: there the Overview
  is all the window shows, and the button would close the window).
- [ ] **Step 4: Run** `cargo test --workspace` — expected: PASS. Then `scripts/check.sh` — record its counts
  ("Passed: N, Failed: 0" per test binary summary).
- [ ] **Step 5: Look at it.** Build, then launch sandboxed on X11 with a temp config whose `[colors]` is absent
  (crisp-dark by default):
  `env -u WAYLAND_DISPLAY DISPLAY=:0 XDG_RUNTIME_DIR=$(mktemp -d) XDG_STATE_HOME=$(mktemp -d) XDG_CONFIG_HOME=$(mktemp -d) target/debug/jetty --screenshot /tmp/claude-…/chrome.png 3000`
  (chmod the runtime dir 0700). Open two tabs and one split first with `--debug-action` if one exists for it, else
  record "single tab only". Check against the spec: no line under the menu bar or tab bar; the active tab is the
  only filled tab; `[+ New | ▾]` after the tabs; Overview at the right. Repeat with `scheme = "crisp-light"`. Attach
  both PNGs' paths to the ledger.
- [ ] **Step 6: Commit** `feat(jetty-ui): Overview button with the needs-you badge`. Then report the ledger of
  rulings and deviations to the owner, and file any deferred item as an issue linking this plan.

## Rulings made while writing this plan (owner may overturn)

- R1: Crisp's cursor colour is the scheme foreground (the theme files define none).
- R2: `Monospace` stays 13 pt; only proportional chrome text grows.
- R3: The split button's divider shows only on hover.
- R4: `jetty-tray` keeps its own count from the Overview.
- R5: The badge caps at "99+".
- R6: The badge uses the Needs-you marker's colour (`crates/jetty-ui/src/status.rs`, `#e5a50a`), so it matches the
  tab markers; the mockup's `#fa8837` is Crisp's UI orange, which Jetty does not carry.
- R7: No Overview button in a window with no workspace.
