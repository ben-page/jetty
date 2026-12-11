use super::*;
use jetty_protocol::StatusView;

#[test]
fn every_tab_reserves_the_marker_and_tint_width() {
    assert_eq!(tab_width(50.0), 50.0 + 2.0 * PAD + GAP + MARK_W + TINT_W);
}

#[test]
fn titles_are_measured_in_the_active_tabs_font() {
    let mut style = egui::Style::default();
    chrome::apply_style_to(
        &mut style,
        &chrome::chrome_colors(&jetty_config::ColorScheme::default()),
    );
    let f = measure_font(&style);
    assert_eq!(f.family, egui::FontFamily::Name(chrome::MEDIUM.into()));
    assert_eq!(f.size, TextStyle::Button.resolve(&style).size);
}

#[test]
fn the_close_button_has_the_titles_font() {
    let regular = FontId::proportional(13.5);
    assert_eq!(title_font(false, &regular), regular);
    let active = title_font(true, &regular);
    assert_eq!(active, chrome::medium(13.5));
    assert_ne!(active, regular);
}

#[test]
fn a_click_on_the_slot_closes_elsewhere_selects() {
    let tab = Rect::from_min_size(pos2(10.0, 0.0), vec2(120.0, TAB_H));
    let slot = marker_slot(tab);
    assert_eq!(
        click_command(2, slot, Some(slot.center())),
        Command::CloseTab(2)
    );
    assert_eq!(
        click_command(2, slot, Some(pos2(tab.left() + 5.0, tab.center().y))),
        Command::SelectTab(2)
    );
    assert_eq!(click_command(2, slot, None), Command::SelectTab(2));
}

#[test]
fn the_close_button_shares_the_marker_slot() {
    let tab = Rect::from_min_size(pos2(10.0, 0.0), vec2(120.0, TAB_H));
    let slot = marker_slot(tab);
    assert!(tab.contains_rect(slot));
    assert_eq!(slot.right(), tab.right() - PAD);
    assert_eq!(slot.width(), MARK_W);
}

/// A bar drawn in real frames (Inter installed) in a window (600 × 400
/// unless set), with what the tests look at.
struct Bar {
    ctx: egui::Context,
    cache: TabBarCache,
    style: TabStyle,
    decos: Vec<TabDeco>,
    /// The window's size, in points.
    window: egui::Vec2,
    /// The active tab of every [`Bar::step`] frame.
    active: usize,
    /// Where each tab was drawn in the last frame, in index order.
    rects: Vec<Rect>,
    /// The shapes of the last frame.
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The chrome's colours the bar is drawn in.
    colors: ChromeColors,
    /// The widgets the last frame named for assistive technology, and
    /// where they were.
    labels: Vec<(String, Rect)>,
    /// egui's clock at the last frame, in seconds.
    time: f64,
}

/// One frame of a [`Bar`]: the tab list it draws, the active tab,
/// egui's clock and the input events.
struct BarFrame<'a> {
    tabs: &'a [TabView],
    active: usize,
    time: f64,
    events: Vec<egui::Event>,
}

/// The time between two [`Bar::step`] frames.
const STEP: f64 = 1.0 / 60.0;

impl Bar {
    fn new(style: TabStyle, decos: &[TabDeco]) -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(chrome::fonts());
        ctx.enable_accesskit();
        Self {
            ctx,
            cache: TabBarCache::default(),
            style,
            decos: decos.to_vec(),
            window: vec2(600.0, 400.0),
            active: 0,
            rects: Vec::new(),
            shapes: Vec::new(),
            colors: chrome::chrome_colors(&jetty_config::ColorScheme::default()),
            labels: Vec::new(),
            time: 0.0,
        }
    }

    /// Runs `tab_bar` for one frame; returns what it picked.
    fn frame(&mut self, f: BarFrame<'_>) -> Option<Command> {
        let colors = self.colors;
        let terminals = HashMap::new();
        let panel = |_| PanelItem::default();
        let mut picked = None;
        let mut out = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.window)),
                time: Some(f.time),
                events: f.events,
                ..Default::default()
            },
            |ui| {
                let model = TabBarModel {
                    tabs: f.tabs,
                    decos: &self.decos,
                    active: f.active,
                    style: self.style,
                    max_height: self.window.y / 3.0,
                    profiles: &[],
                    shortcuts: &NewShortcuts::default(),
                    focused: None,
                    workspaces: &[],
                    terminals: &terminals,
                    panel: &panel,
                    colors: &colors,
                    window_mode: WindowMode::Window,
                };
                picked = tab_bar(ui, &model, &mut self.cache, &mut self.rects).picked;
            },
        );
        out.textures_delta.clear();
        self.shapes = out.shapes;
        self.labels.clear();
        for (_, node) in out
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| &u.nodes)
        {
            if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                #[allow(clippy::cast_possible_truncation)] // test: points fit an f32
                let rect = Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                self.labels.push((label.to_owned(), rect));
            }
        }
        self.time = f.time;
        picked
    }

    /// Runs a frame [`STEP`] after the last one, with tab
    /// [`Bar::active`] active (tab 0 unless set).
    fn step(&mut self, tabs: &[TabView], events: Vec<egui::Event>) -> Option<Command> {
        let time = self.time + STEP;
        self.frame(BarFrame {
            tabs,
            active: self.active,
            time,
            events,
        })
    }

    /// The rect of the text `text` the last frame drew, anywhere.
    fn text_rect(&self, text: &str) -> Option<Rect> {
        self.shapes.iter().find_map(|cs| match &cs.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                Some(Rect::from_min_size(t.pos, t.galley.size()))
            }
            _ => None,
        })
    }

    /// Every rect of the text `text` the last frame drew, in paint order
    /// (the bar's layer before the floating copy's).
    fn text_rects(&self, text: &str) -> Vec<Rect> {
        self.shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .collect()
    }

    /// The rect of the widget the last frame named `label` for assistive
    /// technology.
    fn labeled(&self, label: &str) -> Option<Rect> {
        self.labels
            .iter()
            .find_map(|(l, r)| (l == label).then_some(*r))
    }

    /// The bounds of the dashes the last frame drew in the open slot's
    /// colour: the slot, if one is open.
    fn slot(&self) -> Option<Rect> {
        let mut bounds = Rect::NOTHING;
        for cs in &self.shapes {
            if let egui::Shape::LineSegment { points, stroke } = &cs.shape
                && stroke.color == drag::slot_color(&self.colors)
            {
                bounds = bounds.union(Rect::from_two_pos(points[0], points[1]));
            }
        }
        bounds.is_positive().then_some(bounds)
    }

    /// The rects the last frame outlined in the selection colour.
    fn selection_outlines(&self) -> Vec<Rect> {
        let color = self.ctx.global_style().visuals.selection.stroke.color;
        self.shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Rect(r) if r.stroke.width > 0.0 && r.stroke.color == color => {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect()
    }

    fn rows(&self) -> Vec<Vec<usize>> {
        self.cache
            .rows
            .iter()
            .map(|r| self.cache.order[r.clone()].to_vec())
            .collect()
    }

    /// The rect of the text `text` the last frame drew inside `tab`.
    fn text_in(&self, tab: Rect, text: &str) -> Rect {
        self.shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == text && tab.contains(t.pos) => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {text:?} drawn in {tab:?}"))
    }

    /// The width of `text` in `font`, measured as the bar measures.
    fn width(&self, text: &str, font: FontId) -> f32 {
        self.ctx.fonts_mut(|f| {
            f.layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                .size()
                .x
        })
    }
}

const TITLES: [&str; 10] = [
    "zsh",
    "vim",
    "cargo watch",
    "ssh prod",
    "htop",
    "a",
    "bb",
    "ccc",
    "dddd",
    "eeeee",
];

/// Runs `tab_bar` in a real frame (Inter installed) for the ten
/// `TITLES` in a bar 600 wide, in a window tall enough that every row is
/// in view (a third of it is more than ten rows).
fn draw_bar(active: usize, status: Option<StatusView>, decos: &[TabDeco]) -> Bar {
    let mut all = tabs(&TITLES);
    if let Some(s) = status {
        all[3].status = s;
    }
    let mut bar = Bar::new(TabStyle::Wrap, decos);
    bar.window = vec2(600.0, 1600.0);
    for _ in 0..2 {
        // The first frame installs the fonts.
        bar.frame(BarFrame {
            tabs: &all,
            active,
            time: 0.0,
            events: Vec::new(),
        });
    }
    bar
}

/// Five tabs, ids 0 to 4. Tabs 3 and 4 share a title: the tab that
/// slides into position 3 looks like the one that left it.
fn five_tabs() -> Vec<TabView> {
    tabs(&["zsh", "vim", "htop", "zsh", "zsh"])
}

/// A bar of `list`, after the frames that install the fonts.
fn bar_of(list: &[TabView]) -> Bar {
    let mut bar = Bar::new(TabStyle::Wrap, &[]);
    bar.step(list, Vec::new());
    bar.step(list, Vec::new());
    bar
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Presses on tab `from` of `list` and drags it onto `onto` (a point);
/// returns what each frame picked.
fn start_drag(
    bar: &mut Bar,
    list: &[TabView],
    from: usize,
    onto: egui::Pos2,
) -> Vec<Option<Command>> {
    let at = bar.rects[from].center();
    let picked = vec![
        bar.step(list, vec![egui::Event::PointerMoved(at)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
        bar.step(list, vec![egui::Event::PointerMoved(at + vec2(10.0, 0.0))]),
        bar.step(list, vec![egui::Event::PointerMoved(onto)]),
        bar.step(list, Vec::new()),
    ];
    assert_eq!(
        dragged(bar),
        Some(list[from].id),
        "the drag of tab {from} started"
    );
    picked
}

/// The tab the drag-and-drop payload names, if a tab is being dragged.
fn dragged(bar: &Bar) -> Option<TabId> {
    egui::DragAndDrop::payload::<TabDrag>(&bar.ctx).map(|d| d.tab)
}

/// Clicks the primary button at `at`, after moving there; returns what
/// each frame picked.
fn click(bar: &mut Bar, list: &[TabView], at: egui::Pos2) -> Vec<Option<Command>> {
    vec![
        bar.step(list, vec![egui::Event::PointerMoved(at)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
    ]
}

/// Releases the primary button at `at`, after moving there, over two
/// frames of `list`; returns what each frame picked.
fn release(bar: &mut Bar, list: &[TabView], at: egui::Pos2) -> Vec<Option<Command>> {
    vec![
        bar.step(list, vec![egui::Event::PointerMoved(at)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
    ]
}

/// The commands among `picked`.
fn commands(picked: Vec<Option<Command>>) -> Vec<Command> {
    picked.into_iter().flatten().collect()
}

/// A point on the left half of `tab`, a quarter of its width in.
fn front(tab: Rect) -> egui::Pos2 {
    tab.left_center() + vec2(tab.width() / 4.0, 0.0)
}

/// A point on the right half of `tab`, a quarter of its width in.
fn back(tab: Rect) -> egui::Pos2 {
    tab.right_center() - vec2(tab.width() / 4.0, 0.0)
}

/// Drags tab `from` of `list` and drops it at `at`; returns the
/// commands given.
fn drop_at(bar: &mut Bar, list: &[TabView], from: usize, at: egui::Pos2) -> Vec<Command> {
    let mut picked = start_drag(bar, list, from, at);
    picked.extend(release(bar, list, at));
    commands(picked)
}

#[test]
fn a_drop_moves_the_dragged_tab_after_an_earlier_tab_closes() {
    let all = five_tabs();
    let mut bar = bar_of(&all);
    let first = front(bar.rects[0]);
    let mut picked = start_drag(&mut bar, &all, 3, first);
    // Tab 1's shell exits before the release: the dragged tab (id 3)
    // is now at index 2, and the other "zsh" (id 4) at index 3.
    let mut closed = all.clone();
    closed.remove(1);
    picked.push(bar.step(&closed, Vec::new()));
    picked.extend(release(&mut bar, &closed, first));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 2, to: 0 }]);
}

#[test]
fn a_drop_moves_the_dragged_tab_after_a_tab_is_inserted_before_it() {
    let all = five_tabs();
    let mut bar = bar_of(&all);
    let first = front(bar.rects[0]);
    let mut picked = start_drag(&mut bar, &all, 3, first);
    // Promote Pane to Tab inserts a "zsh" tab (id 9) first: the dragged
    // tab is now at index 4, and the drop lands on the new tab.
    let mut inserted = all.clone();
    inserted.insert(0, tabs(&["zsh"]).remove(0));
    inserted[0].id = TabId::from(9);
    picked.push(bar.step(&inserted, Vec::new()));
    let onto = front(bar.rects[0]);
    picked.extend(release(&mut bar, &inserted, onto));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 4, to: 0 }]);
}

#[test]
fn a_drag_whose_tab_is_gone_drops_nothing() {
    let all = five_tabs();
    let mut bar = bar_of(&all);
    let first = bar.rects[0].center();
    let mut picked = start_drag(&mut bar, &all, 3, first);
    // The dragged tab's own shell exits before the release.
    let mut closed = all.clone();
    closed.remove(3);
    picked.push(bar.step(&closed, Vec::new()));
    picked.extend(release(&mut bar, &closed, first));
    assert_eq!(commands(picked), Vec::<Command>::new());
}

#[test]
fn a_click_after_a_lost_tab_release_selects() {
    let all = five_tabs();
    // The drag's release never arrives: the window loses focus with the
    // button still down, or the pointer leaves the window.
    let lost: [(&str, Vec<egui::Event>); 2] = [
        ("focus lost", vec![egui::Event::WindowFocused(false)]),
        ("pointer gone", vec![egui::Event::PointerGone]),
    ];
    for (how, events) in lost {
        let mut bar = bar_of(&all);
        let first = bar.rects[0].center();
        let mut picked = start_drag(&mut bar, &all, 3, first);
        picked.push(bar.step(&all, events));
        picked.push(bar.step(&all, Vec::new()));
        // Leaving the window with the button down may be a drag out to
        // another window: the drag is kept until the next press.
        assert_eq!(dragged(&bar), Some(TabId::from(3)), "{how}: drag kept");
        picked.push(bar.step(&all, vec![egui::Event::WindowFocused(true)]));
        assert_eq!(commands(picked), Vec::<Command>::new(), "{how}: no drop");
        let second = bar.rects[1].center();
        let picked = click(&mut bar, &all, second);
        assert_eq!(
            commands(picked),
            vec![Command::SelectTab(1)],
            "{how}: the click selects"
        );
        assert_eq!(dragged(&bar), None, "{how}: no drag is left");
    }
    // After a lost release, a click whose press and release arrive in one
    // frame still selects.
    let mut bar = bar_of(&all);
    let first = bar.rects[0].center();
    let mut picked = start_drag(&mut bar, &all, 3, first);
    picked.push(bar.step(&all, vec![egui::Event::WindowFocused(false)]));
    picked.push(bar.step(&all, vec![egui::Event::WindowFocused(true)]));
    let second = bar.rects[1].center();
    picked.push(bar.step(&all, vec![egui::Event::PointerMoved(second)]));
    picked.push(bar.step(
        &all,
        vec![
            button(second, egui::PointerButton::Primary, true),
            button(second, egui::PointerButton::Primary, false),
        ],
    ));
    assert_eq!(commands(picked), vec![Command::SelectTab(1)], "one frame");
    assert_eq!(dragged(&bar), None, "one frame: no drag is left");
    // A release that does arrive, with the next press in the same frame,
    // is still a drop.
    let mut bar = bar_of(&all);
    let at = front(bar.rects[0]);
    let mut picked = start_drag(&mut bar, &all, 3, at);
    picked.push(bar.step(
        &all,
        vec![
            button(at, egui::PointerButton::Primary, false),
            button(at, egui::PointerButton::Primary, true),
        ],
    ));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 3, to: 0 }]);
}

#[test]
fn a_same_window_drop_lands_by_the_half_hit() {
    // The server's MoveTab removes the tab at `from`, then inserts it at
    // `to`: the gap a drop hits counts one less past the dragged tab.
    let all = five_tabs();
    let mut bar = bar_of(&all);
    assert_eq!(bar.rows().len(), 1, "five tabs fit one row");
    let r = bar.rects.clone();
    let mv = |from, to| vec![Command::MoveTab { from, to }];
    let none = Vec::<Command>::new();
    // Before or after a tab by the half hit.
    assert_eq!(drop_at(&mut bar, &all, 3, back(r[0])), mv(3, 1));
    assert_eq!(drop_at(&mut bar, &all, 3, front(r[0])), mv(3, 0));
    assert_eq!(drop_at(&mut bar, &all, 1, front(r[3])), mv(1, 2));
    assert_eq!(drop_at(&mut bar, &all, 1, back(r[3])), mv(1, 3));
    // On the dragged tab itself, either half: no move.
    assert_eq!(drop_at(&mut bar, &all, 2, front(r[2])), none, "own front");
    assert_eq!(drop_at(&mut bar, &all, 2, back(r[2])), none, "own back");
    // On a neighbour's near half: the gap beside the dragged tab.
    assert_eq!(drop_at(&mut bar, &all, 2, back(r[1])), none, "left near");
    assert_eq!(drop_at(&mut bar, &all, 2, front(r[3])), none, "right near");
    // The bar's empty space, past the last tab: to the end.
    let past = pos2(r[4].right() + 150.0, r[4].center().y);
    assert_eq!(drop_at(&mut bar, &all, 1, past), mv(1, 4), "past the end");
    assert_eq!(drop_at(&mut bar, &all, 4, past), none, "already last");
    // Off the bar, the release is the app's (a drag out, or a cancel):
    // beside the window at a row's height, and over the panes.
    let beside = pos2(-5.0, r[0].center().y);
    assert_eq!(drop_at(&mut bar, &all, 3, beside), none, "outside");
    let below = pos2(r[0].center().x, 300.0);
    assert_eq!(drop_at(&mut bar, &all, 3, below), none, "over the panes");

    // Wrapped rows (Wrap style): the ten titles take more than one row.
    let ten = tabs(&TITLES);
    let mut bar = bar_of(&ten);
    let rows = bar.rows();
    assert!(
        rows.len() > 1,
        "the bar must wrap for this to mean anything"
    );
    let r = bar.rects.clone();
    let (end0, start1) = (rows[0][rows[0].len() - 1], rows[1][0]);
    assert_eq!(start1, end0 + 1);
    // The second row's first tab, front half: before it.
    assert_eq!(
        drop_at(&mut bar, &ten, 0, front(r[start1])),
        mv(0, start1 - 1)
    );
    assert_eq!(drop_at(&mut bar, &ten, 9, front(r[start1])), mv(9, start1));
    // The first row's last tab, back half: the same gap.
    assert_eq!(drop_at(&mut bar, &ten, 0, back(r[end0])), mv(0, end0));
    // Between the rows, just above the second: on it, by the half hit.
    let (above, below) = (r[end0].bottom(), r[start1].top());
    assert!(
        above < below,
        "the rows must have a gap for this to mean anything"
    );
    let between = pos2(front(r[start1]).x, below - 1.0);
    assert_eq!(
        drop_at(&mut bar, &ten, 0, between),
        mv(0, start1 - 1),
        "between rows"
    );
}

/// Whether `a` and `b` are the same rect within a point.
fn near(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length() < 1.0 && (a.max - b.max).length() < 1.0
}

/// Where the last frame drew the titles of `list` ("tab N" titles), each
/// drawn exactly once.
fn titles_drawn(bar: &Bar, list: &[TabView]) -> Vec<Rect> {
    list.iter()
        .map(|t| {
            let drawn = bar.text_rects(&t.title);
            assert_eq!(drawn.len(), 1, "{} is drawn once: {drawn:?}", t.title);
            drawn[0]
        })
        .collect()
}

/// Asserts the last frame drew tab `i`'s title at `at` (its title rect at
/// rest, `rest`, moved by `by`).
fn assert_moved(bar: &Bar, list: &[TabView], i: usize, rest: Rect, by: egui::Vec2) {
    let drawn = bar.text_rects(&list[i].title);
    assert!(
        drawn
            .first()
            .is_some_and(|d| (d.min - (rest.min + by)).length() < 0.5),
        "tab {i} drawn at {drawn:?}, expected {:?}",
        rest.min + by
    );
}

#[test]
fn a_dragged_tab_opens_a_slot_at_the_gap_it_would_drop_in() {
    let all = numbered(5);
    // Leftward: tab 3 over tab 1's front half, the gap before tab 1.
    let mut bar = bar_of(&all);
    assert_eq!(bar.rows().len(), 1, "five tabs fit one row");
    let r = bar.rects.clone();
    let rest = titles_drawn(&bar, &all);
    let at = front(r[1]);
    let mut picked = start_drag(&mut bar, &all, 3, at);
    let width = r[3].width();
    let open = Rect::from_min_size(r[1].min, vec2(width, TAB_H));
    let slot = bar.slot().expect("a slot is open");
    assert!(near(slot, open), "slot {slot:?}, expected {open:?}");
    assert_eq!(bar.selection_outlines(), Vec::<Rect>::new(), "no outline");
    let by = vec2(width + GAP, 0.0);
    for (i, shift) in [
        (0, egui::Vec2::ZERO),
        (1, by),
        (2, by),
        (4, egui::Vec2::ZERO),
    ] {
        assert_moved(&bar, &all, i, rest[i], shift);
    }
    // The dragged tab leaves the bar and follows the pointer, held where
    // it was pressed.
    let grab = at - r[3].center();
    let drawn = bar.text_rects(&all[3].title);
    assert_eq!(drawn.len(), 1, "tab 3 is drawn only floating: {drawn:?}");
    assert!(
        (drawn[0].min - (rest[3].min + grab)).length() < 0.5,
        "the floating tab 3 at {drawn:?}"
    );
    picked.extend(release(&mut bar, &all, at));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 3, to: 1 }]);

    // Rightward: tab 1 over tab 3's back half, the gap after tab 3. The
    // tabs between close up; the slot opens where they end.
    let mut bar = bar_of(&all);
    let at = back(r[3]);
    let mut picked = start_drag(&mut bar, &all, 1, at);
    let width = r[1].width();
    let open = Rect::from_min_size(
        pos2(r[4].left() - width - GAP, r[4].top()),
        vec2(width, TAB_H),
    );
    let slot = bar.slot().expect("a slot is open");
    assert!(near(slot, open), "slot {slot:?}, expected {open:?}");
    assert_eq!(bar.selection_outlines(), Vec::<Rect>::new(), "no outline");
    let by = vec2(-(width + GAP), 0.0);
    for (i, shift) in [
        (0, egui::Vec2::ZERO),
        (2, by),
        (3, by),
        (4, egui::Vec2::ZERO),
    ] {
        assert_moved(&bar, &all, i, rest[i], shift);
    }
    picked.extend(release(&mut bar, &all, at));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 1, to: 3 }]);
}

#[test]
fn over_its_own_gap_the_slot_sits_in_the_tabs_place() {
    let all = numbered(5);
    let bar = bar_of(&all);
    let r = bar.rects.clone();
    let rest = titles_drawn(&bar, &all);
    for (name, at) in [
        ("own front", front(r[2])),
        ("own back", back(r[2])),
        ("left near", back(r[1])),
        ("right near", front(r[3])),
    ] {
        let mut bar = bar_of(&all);
        let mut picked = start_drag(&mut bar, &all, 2, at);
        let slot = bar
            .slot()
            .unwrap_or_else(|| panic!("{name}: a slot is open"));
        assert!(
            near(slot, r[2]),
            "{name}: slot {slot:?}, tab 2 at {:?}",
            r[2]
        );
        assert_eq!(
            bar.selection_outlines(),
            Vec::<Rect>::new(),
            "{name}: no outline"
        );
        for i in [0, 1, 3, 4] {
            assert_moved(&bar, &all, i, rest[i], egui::Vec2::ZERO);
        }
        picked.extend(release(&mut bar, &all, at));
        assert_eq!(commands(picked), Vec::<Command>::new(), "{name}: no move");
    }
}

#[test]
fn off_the_bar_the_slot_closes() {
    let all = numbered(5);
    let mut bar = bar_of(&all);
    let r = bar.rects.clone();
    let rest = titles_drawn(&bar, &all);
    let mut picked = start_drag(&mut bar, &all, 1, front(r[3]));
    assert!(bar.slot().is_some(), "a slot is open over the bar");
    for (name, at) in [
        ("over the panes", pos2(r[3].center().x, 300.0)),
        ("beside the window", pos2(-5.0, r[0].center().y)),
    ] {
        picked.push(bar.step(&all, vec![egui::Event::PointerMoved(at)]));
        assert_eq!(bar.slot(), None, "{name}: no slot");
        assert_eq!(titles_drawn(&bar, &all), rest, "{name}: tabs in place");
        assert_eq!(dragged(&bar), Some(all[1].id), "{name}: still dragging");
    }
    assert_eq!(commands(picked), Vec::<Command>::new());
}

#[test]
fn over_the_empty_space_the_slot_opens_at_the_end_and_the_space_is_outlined() {
    let all = numbered(5);
    for style in [TabStyle::Wrap, TabStyle::Scroll] {
        let mut bar = Bar::new(style, &[]);
        bar.step(&all, Vec::new());
        bar.step(&all, Vec::new());
        let r = bar.rects.clone();
        // Right of the last tab, or of "+ New ▾" in Scroll style.
        let x = if style == TabStyle::Scroll {
            bar.text_rect("▾").expect("\"▾\" is drawn").right() + 20.0
        } else {
            r[4].right() + 30.0
        };
        let at = pos2(x, r[4].center().y);
        let mut picked = start_drag(&mut bar, &all, 1, at);
        let width = r[1].width();
        let end = Rect::from_min_max(pos2(r[4].right() - width, r[4].top()), r[4].max);
        let slot = bar
            .slot()
            .unwrap_or_else(|| panic!("{style:?}: a slot is open"));
        assert!(
            near(slot, end),
            "{style:?}: slot {slot:?}, expected {end:?}"
        );
        let outlines = bar.selection_outlines();
        assert_eq!(outlines.len(), 1, "{style:?}: one outline: {outlines:?}");
        let space = outlines[0];
        assert!(space.contains(at), "{style:?}: {space:?} holds the pointer");
        assert!(
            space.left() >= slot.right(),
            "{style:?}: {space:?} after the slot"
        );
        assert!(
            space.right() <= bar.window.x,
            "{style:?}: {space:?} in the window"
        );
        assert_eq!(
            space.y_range(),
            r[4].y_range(),
            "{style:?}: the row's height"
        );
        if style == TabStyle::Scroll {
            let arrow = bar.text_rect("▾").expect("\"▾\" is drawn");
            assert!(space.left() >= arrow.right(), "{style:?}: after \"▾\"");
        } else {
            let plus = bar.labeled("New tab").expect("the pinned + is drawn");
            assert!(space.right() <= plus.left(), "{style:?}: before the +");
        }
        picked.extend(release(&mut bar, &all, at));
        assert_eq!(
            commands(picked),
            vec![Command::MoveTab { from: 1, to: 4 }],
            "{style:?}"
        );
    }
}

#[test]
fn wrapped_rows_reflow_around_the_slot() {
    let all = numbered(10);
    let mut bar = bar_of(&all);
    let rows = bar.rows();
    assert!(
        rows.len() > 1,
        "the bar must wrap for this to mean anything"
    );
    let r = bar.rects.clone();
    let rest = titles_drawn(&bar, &all);
    let (last0, first1) = (rows[0][rows[0].len() - 1], rows[1][0]);
    // Row 1's first tab over row 0's first tab: row 0 would not hold it,
    // so the slot pushes row 0's last tab to the start of row 1.
    let at = front(r[0]);
    let mut picked = start_drag(&mut bar, &all, first1, at);
    let open = Rect::from_min_size(r[0].min, vec2(r[first1].width(), TAB_H));
    let slot = bar.slot().expect("a slot is open");
    assert!(near(slot, open), "slot {slot:?}, expected {open:?}");
    assert_moved(&bar, &all, last0, rest[last0], r[first1].min - r[last0].min);
    picked.extend(release(&mut bar, &all, at));
    assert_eq!(
        commands(picked),
        vec![Command::MoveTab {
            from: first1,
            to: 0
        }]
    );
}

#[test]
fn between_wrapped_rows_the_slot_stays_on_a_row() {
    let ten = numbered(10);
    let mut bar = bar_of(&ten);
    let rows = bar.rows();
    assert!(
        rows.len() > 1,
        "the bar must wrap for this to mean anything"
    );
    let r = bar.rects.clone();
    let (end0, start1) = (rows[0][rows[0].len() - 1], rows[1][0]);
    let (above, below) = (r[end0].bottom(), r[start1].top());
    assert!(
        above < below,
        "the rows must have a gap for this to mean anything"
    );
    // Tab 0 dragged down across the space between the rows, over row 1's
    // third tab.
    let at = pos2(r[start1 + 2].center().x, f32::midpoint(above, below));
    let mut picked = start_drag(&mut bar, &ten, 0, at);
    let slot = bar.slot().expect("a slot is open");
    let w0 = r[0].width();
    let end = Rect::from_min_max(pos2(r[9].right() - w0, r[9].top()), r[9].max);
    assert!(!near(slot, end), "the slot {slot:?} jumped to the end");
    picked.extend(release(&mut bar, &ten, at));
    let moved = commands(picked);
    assert!(
        matches!(moved.as_slice(), [Command::MoveTab { from: 0, to }] if *to < 9),
        "the drop stays on a row: {moved:?}"
    );
}

#[test]
fn tabs_are_painted_under_the_scroll_areas_fade() {
    let all = numbered(40);
    for style in [TabStyle::Scroll, TabStyle::Wrap] {
        let mut bar = Bar::new(style, &[]);
        settle(&mut bar, &all);
        let fade = bar
            .shapes
            .iter()
            .position(|cs| matches!(cs.shape, egui::Shape::Mesh(_)))
            .unwrap_or_else(|| panic!("{style:?}: the scroll area draws a fade"));
        let last_title = bar
            .shapes
            .iter()
            .rposition(|cs| {
                matches!(&cs.shape, egui::Shape::Text(t) if t.galley.text().starts_with("tab "))
            })
            .unwrap_or_else(|| panic!("{style:?}: titles are drawn"));
        assert!(
            last_title < fade,
            "{style:?}: a title (shape {last_title}) is painted over the fade (shape {fade})"
        );
    }
}

#[test]
fn a_scroll_style_drag_to_the_edge_scrolls_the_slot_into_view() {
    let all = numbered(40);
    let mut bar = Bar::new(TabStyle::Scroll, &[]);
    settle(&mut bar, &all);
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    let seen = (0..all.len())
        .filter(|&i| bar.rects[i].is_positive())
        .max()
        .expect("a tab is in view");
    let edge = bar.rects[seen];
    assert!(
        edge.width() < bar.cache.widths[seen] - GAP - 1.0,
        "tab {seen} is cut off by \"+ New\", for this to mean anything"
    );
    let rest = bar.text_rect(&all[1].title).expect("tab 1 is drawn");
    let press = bar.rects[1].center();
    let at = back(edge);
    let mut picked = start_drag(&mut bar, &all, 1, at);
    for _ in 0..10 {
        picked.push(bar.step(&all, Vec::new()));
    }
    let slot = bar.slot().expect("a slot is open");
    assert!(
        slot.left() >= 0.0 && slot.right() <= new.left() + 0.5,
        "the slot {slot:?} is scrolled into view (\"+ New\" at {new:?})"
    );
    let floating = bar.text_rects(&all[1].title);
    assert_eq!(floating.len(), 1, "tab 1 floats: {floating:?}");
    assert!(
        (floating[0].min - (rest.min + (at - press))).length() < 0.5,
        "the floating tab 1 at {floating:?} stays held where it was pressed"
    );
    picked.extend(release(&mut bar, &all, at));
    assert_eq!(
        commands(picked),
        vec![Command::MoveTab { from: 1, to: seen }]
    );
}

#[test]
fn a_drop_keeps_its_order_until_the_new_order_arrives() {
    let all = numbered(5);
    let mut bar = bar_of(&all);
    let r = bar.rects.clone();
    let rest = titles_drawn(&bar, &all);
    let at = front(r[1]);
    let drop = |bar: &mut Bar| {
        let mut picked = start_drag(bar, &all, 3, at);
        picked.extend(release(bar, &all, at));
        assert_eq!(commands(picked), vec![Command::MoveTab { from: 3, to: 1 }]);
    };
    drop(&mut bar);
    // The release frame and the next, before the new order arrives: tab 3
    // in the slot's place, tabs 1 and 2 after it.
    let by = vec2(r[3].width() + GAP, 0.0);
    for frame in ["release", "next"] {
        if frame == "next" {
            bar.step(&all, Vec::new());
        }
        assert_eq!(bar.slot(), None, "{frame}: no slot outline");
        titles_drawn(&bar, &all);
        assert_moved(&bar, &all, 3, rest[3], r[1].min - r[3].min);
        for (i, shift) in [
            (0, egui::Vec2::ZERO),
            (1, by),
            (2, by),
            (4, egui::Vec2::ZERO),
        ] {
            assert_moved(&bar, &all, i, rest[i], shift);
        }
    }
    // The new order arrives: every tab where it rests.
    let moved: Vec<TabView> = [0, 3, 1, 2, 4].iter().map(|&i| all[i].clone()).collect();
    bar.step(&moved, Vec::new());
    let inset = rest[0].min - r[0].min;
    for (k, t) in titles_drawn(&bar, &moved).iter().enumerate() {
        assert!(
            (t.min - (bar.rects[k].min + inset)).length() < 0.5,
            "{} at {t:?} rests at {:?}",
            moved[k].title,
            bar.rects[k]
        );
    }
    // An order that never arrives: after half a second the bar shows the
    // order it has.
    let mut bar = bar_of(&all);
    drop(&mut bar);
    for _ in 0..40 {
        bar.step(&all, Vec::new());
    }
    assert_eq!(titles_drawn(&bar, &all), rest, "back to the list's order");
}

/// Right-clicks tab `index` of `list` and draws its menu; returns what
/// each frame picked.
fn open_menu(bar: &mut Bar, list: &[TabView], index: usize) -> Vec<Option<Command>> {
    let at = bar.rects[index].center();
    let picked = vec![
        bar.step(list, vec![egui::Event::PointerMoved(at)]),
        bar.step(list, vec![button(at, egui::PointerButton::Secondary, true)]),
        bar.step(
            list,
            vec![button(at, egui::PointerButton::Secondary, false)],
        ),
        bar.step(list, Vec::new()),
    ];
    assert!(bar.text_rect("Close").is_some(), "the tab menu is open");
    picked
}

/// Clicks the menu entry `entry` of the last frame; returns what each
/// frame picked.
fn click_entry(bar: &mut Bar, list: &[TabView], entry: &str) -> Vec<Option<Command>> {
    let at = bar
        .text_rect(entry)
        .unwrap_or_else(|| panic!("no menu entry {entry:?}"))
        .center();
    vec![
        bar.step(list, vec![egui::Event::PointerMoved(at)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
        bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
    ]
}

#[test]
fn an_open_tab_menu_stays_on_its_tab() {
    let all = five_tabs();
    let mut bar = bar_of(&all);
    let mut picked = open_menu(&mut bar, &all, 3);
    // Tab 1 closes while the menu is open: its tab (id 3) is now at
    // index 2, and the other "zsh" (id 4) slides into index 3.
    let mut closed = all.clone();
    closed.remove(1);
    picked.push(bar.step(&closed, Vec::new()));
    assert!(bar.text_rect("Close").is_some(), "the menu is still open");
    picked.extend(click_entry(&mut bar, &closed, "Close"));
    assert_eq!(commands(picked), vec![Command::CloseTab(2)]);
}

#[test]
fn a_tab_menu_whose_tab_closes_closes() {
    let all = five_tabs();
    let mut bar = bar_of(&all);
    let mut picked = open_menu(&mut bar, &all, 3);
    // The menu's own tab closes; the other "zsh" slides into its place.
    let mut closed = all.clone();
    closed.remove(3);
    picked.push(bar.step(&closed, Vec::new()));
    picked.push(bar.step(&closed, Vec::new()));
    assert!(!egui::Popup::is_any_open(&bar.ctx), "the menu closed");
    assert_eq!(bar.text_rect("Close"), None, "no menu is drawn");
    assert_eq!(commands(picked), Vec::<Command>::new());
}

/// The cached widths and the wrapped rows of a bar.
fn laid_out(
    active: usize,
    status: Option<StatusView>,
    decos: &[TabDeco],
) -> (Vec<f32>, Vec<Vec<usize>>) {
    let bar = draw_bar(active, status, decos);
    (bar.cache.widths.clone(), bar.rows())
}

#[test]
fn every_title_is_measured_in_the_medium_font() {
    let bar = draw_bar(0, None, &[]);
    let style = egui::Style::default();
    let size = TextStyle::Button.resolve(&style).size;
    // The medium weight must be wider than the regular one for this to
    // tell the two apart.
    let regular = FontId::proportional(size);
    let wider = TITLES
        .iter()
        .filter(|t| bar.width(t, chrome::medium(size)) > bar.width(t, regular.clone()))
        .count();
    assert!(wider > 0, "Inter Medium must measure wider than Regular");
    for (title, w) in TITLES.iter().zip(&bar.cache.widths) {
        assert_eq!(*w, tab_width(bar.width(title, chrome::medium(size))));
    }
}

#[test]
fn a_branch_label_beside_a_medium_title_neither_overlaps_nor_widens() {
    let branch = "feature/long-branch-name";
    let decos: Vec<TabDeco> = (0..TITLES.len())
        .map(|_| TabDeco {
            branch: Some(branch.to_owned()),
            tint: Some(jetty_config::Rgb(200, 80, 80)),
        })
        .collect();
    let on_first = draw_bar(0, None, &decos);
    let on_third = draw_bar(2, None, &decos);
    assert_eq!(on_first.cache.widths, on_third.cache.widths, "width");
    for (active, bar) in [(0, &on_first), (2, &on_third)] {
        for (i, title) in TITLES.iter().enumerate() {
            let tab = bar.rects[i];
            let (t, b) = (bar.text_in(tab, title), bar.text_in(tab, branch));
            assert!(
                t.right() <= b.left(),
                "tab {i} (active {active}): title ends at {}, label starts at {}",
                t.right(),
                b.left()
            );
            assert!(
                b.right() <= marker_slot(tab).left(),
                "tab {i} (active {active}): the label ends at {}, the marker slot starts at {}",
                b.right(),
                marker_slot(tab).left()
            );
        }
    }
}

#[test]
fn a_tabs_state_never_changes_the_row_split() {
    let plain = laid_out(0, None, &[]);
    assert!(
        plain.1.len() > 1,
        "the bar must wrap for this to mean anything"
    );
    let tinted: Vec<TabDeco> = (0..10)
        .map(|_| TabDeco {
            branch: None,
            tint: Some(jetty_config::Rgb(200, 80, 80)),
        })
        .collect();
    assert_eq!(laid_out(4, None, &[]), plain, "another tab active");
    assert_eq!(
        laid_out(0, Some(StatusView::NeedsYou), &[]),
        plain,
        "a marker"
    );
    assert_eq!(laid_out(0, None, &tinted), plain, "tints arrive");
}

#[test]
fn tab_message_comes_from_the_loudest_terminal() {
    let t = TerminalId::from;
    let mut tab = TabView::default();
    tab.layout.nodes = vec![
        LayoutNode::Leaf(t(1)),
        LayoutNode::Leaf(t(2)),
        LayoutNode::Leaf(t(3)),
    ];
    tab.status = StatusView::NeedsYou;
    let view = |n: u64, status, msg: Option<&str>| {
        let mut v = TerminalView::default();
        v.id = t(n);
        v.status = status;
        v.status_msg = msg.map(str::to_owned);
        (t(n), v)
    };
    let terms: HashMap<_, _> = [
        view(1, StatusView::Working, Some("thinking")),
        view(2, StatusView::NeedsYou, None),
        view(3, StatusView::NeedsYou, Some("allow rm?")),
    ]
    .into();
    assert_eq!(tab_message(&tab, &terms), Some("allow rm?"));
    tab.status = StatusView::Done;
    assert_eq!(tab_message(&tab, &terms), None);
}

fn tab_rows(widths: &[f32], available: f32, style: TabStyle) -> Vec<Vec<usize>> {
    let (mut order, mut rows) = (Vec::new(), Vec::new());
    tab_rows_into(widths, available, available, style, &mut order, &mut rows);
    rows.iter().map(|r| order[r.clone()].to_vec()).collect()
}

fn short_title(title: &str) -> String {
    let mut s = String::new();
    short_title_into(title, &mut s);
    s
}

fn tabs(titles: &[&str]) -> Vec<TabView> {
    titles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut v = TabView::default();
            v.id = TabId::from(u64::try_from(i).unwrap());
            v.title = (*t).to_owned();
            v
        })
        .collect()
}

/// `n` tabs titled "tab 0", "tab 1", …, ids 0 to `n - 1`.
fn numbered(n: usize) -> Vec<TabView> {
    let titles: Vec<String> = (0..n).map(|i| format!("tab {i}")).collect();
    tabs(&titles.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Steps `bar` over `list` for half a second of egui's clock, long
/// enough for a scroll's animation to end.
fn settle(bar: &mut Bar, list: &[TabView]) {
    for _ in 0..30 {
        bar.step(list, Vec::new());
    }
}

/// Whether the last frame drew tab `i` wholly inside the window and
/// left of "+ New": none of it scrolled out of sight.
fn shown_before_new(bar: &Bar, i: usize) -> bool {
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    let tab = bar.rects[i];
    tab.is_positive()
        && tab.width() >= bar.cache.widths[i] - GAP - 0.5
        && tab.left() >= 0.0
        && tab.right() <= new.left().min(bar.window.x)
}

/// A mouse wheel turn that moves the content by `delta` points.
fn wheel(delta: egui::Vec2) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn scroll_style_shows_the_active_tab_and_the_new_button() {
    let all = numbered(40);
    let mut bar = Bar::new(TabStyle::Scroll, &[]);
    bar.active = 35;
    settle(&mut bar, &all);
    assert!(
        shown_before_new(&bar, 35),
        "the active tab is shown: {:?}",
        bar.rects[35]
    );
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    assert!(
        new.right() <= bar.window.x,
        "\"+ New\" is in the window: {new:?}"
    );

    // The user scrolls back to the first tabs: the active tab, which did
    // not change, is not pulled back into view.
    bar.step(
        &all,
        vec![egui::Event::PointerMoved(pos2(100.0, TAB_H / 2.0))],
    );
    for _ in 0..10 {
        bar.step(&all, vec![wheel(vec2(1000.0, 0.0))]);
    }
    settle(&mut bar, &all);
    assert!(shown_before_new(&bar, 0), "scrolled back to the first tab");
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    assert!(
        new.right() <= bar.window.x,
        "\"+ New\" is in the window at the first tabs: {new:?}"
    );
    assert!(
        !shown_before_new(&bar, 35),
        "the active tab is scrolled away"
    );
    settle(&mut bar, &all);
    assert!(!shown_before_new(&bar, 35), "and stays away");

    // Another tab becoming active is brought into view.
    bar.active = 39;
    settle(&mut bar, &all);
    assert!(
        shown_before_new(&bar, 39),
        "the new active tab is shown: {:?}",
        bar.rects[39]
    );
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    assert!(new.right() <= bar.window.x, "\"+ New\" stays in the window");
}

#[test]
fn a_drop_on_the_new_button_lands_beside_a_tab_in_view() {
    // Scroll style with more tabs than fit: tabs are scrolled out of
    // sight behind "+ New". A drop on it goes after the last tab the
    // user can see, as a drop past a row's last tab does.
    let all = numbered(40);
    let mut bar = Bar::new(TabStyle::Scroll, &[]);
    settle(&mut bar, &all);
    let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
    let seen = (0..all.len())
        .filter(|&i| bar.rects[i].is_positive() && bar.rects[i].right() <= new.left())
        .max()
        .expect("a tab is in view");
    assert!(
        seen < 20,
        "tabs are scrolled out of sight: tab {seen} is the last in view"
    );
    // The right end of the button, over tabs hidden behind it.
    let at = pos2(bar.window.x - 2.0, new.center().y);
    let moved = drop_at(&mut bar, &all, 1, at);
    assert_eq!(moved, vec![Command::MoveTab { from: 1, to: seen }]);
}

#[test]
fn wrap_style_puts_the_new_buttons_after_the_last_tab() {
    let all = numbered(10);
    let mut bar = Bar::new(TabStyle::Wrap, &[]);
    // Narrow enough that the first row holds one tab more at the bar's
    // full width than it would beside the buttons.
    bar.window = vec2(540.0, 400.0);
    settle(&mut bar, &all);
    let rows = bar.rows();
    assert_eq!(rows.len(), 2, "two rows: {rows:?}");
    let w = &bar.cache.widths;
    let sum = |row: &[usize]| row.iter().map(|&i| w[i]).sum::<f32>();
    let next = w[rows[1][0]];
    assert!(
        sum(&rows[0]) + next > bar.window.x,
        "the first row takes the bar's full width: {rows:?}"
    );
    assert!(
        sum(&rows[0]) > bar.window.x - PINNED_W,
        "the first row reaches under the buttons' column, for this to mean anything"
    );
    assert!(
        sum(&rows[1]) <= bar.window.x - PINNED_W,
        "the bottom row leaves room"
    );
    let plus = bar.labeled("New tab").expect("the + button is named");
    let list = bar
        .labeled("New tab from a profile")
        .expect("the ▾ button is named");
    let bottom = bar.rects[9];
    for (name, r) in [("+", plus), ("▾", list)] {
        assert_eq!(r.top(), bottom.top(), "{name} is on the bottom row's line");
        assert_eq!(r.height(), TAB_H, "{name}");
    }
    assert_eq!(plus.width(), TAB_H, "+ is square");
    assert!(
        list.left() >= plus.right() && list.width() <= 24.0,
        "{list:?}"
    );
    assert!(
        (plus.left() - (bottom.right() + GAP)).abs() < 0.5,
        "+ follows the last tab: {plus:?} after {bottom:?}"
    );
    assert!(
        list.right() < bar.window.x - 10.0,
        "not at the bar's right end: {list:?}"
    );
    // The + is drawn as two strokes, inside the button.
    let strokes = bar
        .shapes
        .iter()
        .filter(|cs| match &cs.shape {
            egui::Shape::LineSegment { points, stroke } => {
                (stroke.width - 1.6).abs() < 0.01 && points.iter().all(|p| plus.contains(*p))
            }
            _ => false,
        })
        .count();
    assert_eq!(strokes, 2, "the + glyph");
    let picked = click(&mut bar, &all, plus.center());
    assert_eq!(commands(picked), vec![Command::NewTab]);
    let picked = click(&mut bar, &all, list.center());
    bar.step(&all, Vec::new());
    assert_eq!(commands(picked), Vec::<Command>::new());
    assert!(
        bar.text_rect("New Window").is_some(),
        "the ▾ opens the profile list"
    );
}

/// While a tab is dragged, Wrap style's buttons wait at the bar's right
/// end, where the reflowed rows leave room (`Bounds::last_width`), and come
/// back after the last tab once it is dropped.
#[test]
fn a_wrap_style_drag_moves_the_new_buttons_to_the_right_end() {
    let all = numbered(3);
    let mut bar = bar_of(&all);
    let rest = bar.labeled("New tab").expect("the + button is named");
    assert!(
        rest.right() < bar.window.x - PINNED_W,
        "+ follows the tabs at rest: {rest:?}"
    );
    let at = front(bar.rects[0]);
    let mut picked = start_drag(&mut bar, &all, 2, at);
    let list = bar
        .labeled("New tab from a profile")
        .expect("the ▾ button is named");
    assert!(
        (list.right() - bar.window.x).abs() < 0.5,
        "right-aligned while dragging: {list:?}"
    );
    picked.extend(release(&mut bar, &all, at));
    assert_eq!(commands(picked), vec![Command::MoveTab { from: 2, to: 0 }]);
    settle(&mut bar, &all);
    let plus = bar.labeled("New tab").expect("the + button is named");
    assert!(
        (plus.left() - rest.left()).abs() < 0.5,
        "+ is back after the last tab: {plus:?}"
    );
}

#[test]
fn scrolled_wrap_rows_keep_the_new_buttons_in_view() {
    let all = numbered(40);
    let mut bar = Bar::new(TabStyle::Wrap, &[]);
    settle(&mut bar, &all);
    let max_height = bar.window.y / 3.0;
    // The rows' most height, with half a point for rounding.
    let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(bar.window.x, max_height)).expand(0.5);
    assert!(
        !bar.rects[39].is_positive(),
        "the rows scroll, for this to mean anything"
    );
    // At the first rows: the buttons sit on the bottom visible row's line.
    let seen_bottom = bar
        .rects
        .iter()
        .filter(|r| r.is_positive())
        .map(Rect::bottom)
        .fold(f32::MIN, f32::max);
    for (name, r) in [
        ("+", bar.labeled("New tab")),
        ("▾", bar.labeled("New tab from a profile")),
    ] {
        let r = r.unwrap_or_else(|| panic!("{name} is named"));
        assert!(area.contains_rect(r), "{name} {r:?} is in the bar {area:?}");
        assert!(
            (r.bottom() - seen_bottom).abs() < 0.5,
            "{name} {r:?} is on the bottom visible row (ending {seen_bottom})"
        );
    }
    // A drop there is not beside a tab covered by the buttons.
    let plus = bar.labeled("New tab").expect("+");
    for (i, t) in bar.rects.iter().enumerate() {
        assert!(
            !t.is_positive() || !t.intersects(plus),
            "tab {i}'s part in view {t:?} is under the + {plus:?}"
        );
    }
    // Scrolled to the last row: the buttons are on its line.
    bar.step(
        &all,
        vec![egui::Event::PointerMoved(pos2(100.0, TAB_H / 2.0))],
    );
    for _ in 0..10 {
        bar.step(&all, vec![wheel(vec2(0.0, -1000.0))]);
    }
    settle(&mut bar, &all);
    assert!(bar.rects[39].is_positive(), "scrolled to the last tab");
    let plus = bar.labeled("New tab").expect("+");
    assert!(area.contains_rect(plus), "{plus:?} is in the bar");
    assert_eq!(plus.top(), bar.rects[39].top(), "on the bottom row's line");
    let picked = click(&mut bar, &all, plus.center());
    assert_eq!(commands(picked), vec![Command::NewTab]);
}

#[test]
fn only_scroll_style_draws_the_text_new_button() {
    let all = numbered(5);
    let mut scroll = Bar::new(TabStyle::Scroll, &[]);
    settle(&mut scroll, &all);
    assert!(scroll.text_rect("+ New").is_some(), "Scroll: \"+ New\"");
    assert!(scroll.labeled("New Tab").is_some(), "Scroll: named New Tab");
    assert_eq!(scroll.labeled("New tab"), None, "Scroll: no pinned +");
    let mut wrap = Bar::new(TabStyle::Wrap, &[]);
    settle(&mut wrap, &all);
    assert_eq!(wrap.text_rect("+ New"), None, "Wrap: no \"+ New\"");
    assert_eq!(wrap.labeled("New Tab"), None, "Wrap: no text button");
    assert!(wrap.labeled("New tab").is_some(), "Wrap: the pinned +");
}

#[test]
fn tab_rows_into_reuses_capacity() {
    let (mut order, mut rows) = (Vec::new(), Vec::new());
    let w = [50.0; 6];
    tab_rows_into(&w, 120.0, 120.0, TabStyle::Wrap, &mut order, &mut rows);
    let (o, r) = (order.as_ptr(), rows.as_ptr());
    tab_rows_into(&w, 120.0, 120.0, TabStyle::Wrap, &mut order, &mut rows);
    assert_eq!((order.as_ptr(), rows.as_ptr()), (o, r));
    assert_eq!(rows, vec![0..2, 2..4, 4..6]);
}

#[test]
#[allow(clippy::cast_precision_loss)] // test: char counts stand in for pixel widths
fn cache_refreshes_only_on_change() {
    let mut cache = TabBarCache::default();
    let mut t = tabs(&["zsh", "vim"]);
    assert!(cache.refresh(&t, &[], 1, |s| s.chars().count() as f32));
    let p = cache.titles[0].as_ptr();
    assert!(!cache.refresh(&t, &[], 1, |_| panic!("measured when unchanged")));
    assert_eq!(cache.titles[0].as_ptr(), p);
    t[1].title = "nvim".into();
    assert!(cache.refresh(&t, &[], 1, |s| s.chars().count() as f32));
    assert_eq!(cache.titles[1], "nvim");
    assert!(
        cache.refresh(&t, &[], 2, |s| s.chars().count() as f32),
        "font change"
    );
    t.pop();
    assert!(cache.refresh(&t, &[], 2, |s| s.chars().count() as f32));
    assert_eq!(cache.titles.len(), 1);
}

#[test]
#[allow(clippy::cast_precision_loss)] // test: char counts stand in for pixel widths
fn cache_remeasures_when_a_branch_label_changes() {
    let measure = |s: &str| s.chars().count() as f32;
    let mut cache = TabBarCache::default();
    let t = tabs(&["zsh"]);
    let deco = |b: Option<&str>| TabDeco {
        branch: b.map(str::to_owned),
        tint: None,
    };
    assert!(cache.refresh(&t, &[deco(None)], 1, measure));
    let bare = cache.widths[0];
    assert!(cache.refresh(&t, &[deco(Some("main"))], 1, measure));
    assert_eq!(cache.widths[0], bare + PAD / 2.0 + 4.0, "label measured");
    assert!(!cache.refresh(&t, &[deco(Some("main"))], 1, |_| panic!("unchanged")));
    assert!(cache.refresh(&t, &[deco(Some("feature"))], 1, measure));
    assert_eq!(cache.widths[0], bare + PAD / 2.0 + 7.0);
    assert!(cache.refresh(&t, &[], 1, measure), "decoration gone");
    assert_eq!(cache.widths[0], bare);
}

#[test]
fn wrap_puts_overflow_on_next_row() {
    assert_eq!(
        tab_rows(&[50.0, 50.0, 50.0], 120.0, TabStyle::Wrap),
        vec![vec![0, 1], vec![2]]
    );
    // An exact fit stays on the row.
    assert_eq!(
        tab_rows(&[60.0, 60.0], 120.0, TabStyle::Wrap),
        vec![vec![0, 1]]
    );
    // A tab wider than the bar gets a row of its own.
    assert_eq!(
        tab_rows(&[50.0, 300.0, 50.0], 120.0, TabStyle::Wrap),
        vec![vec![0], vec![1], vec![2]]
    );
}

#[test]
fn scroll_style_is_single_row() {
    assert_eq!(
        tab_rows(&[50.0; 5], 120.0, TabStyle::Scroll),
        vec![vec![0, 1, 2, 3, 4]]
    );
}

#[test]
fn long_titles_are_cut_and_empty_ones_named() {
    assert_eq!(short_title(""), "Terminal");
    assert_eq!(short_title("zsh"), "zsh");
    let long = "é".repeat(40);
    let cut = short_title(&long);
    assert_eq!(cut.chars().count(), MAX_TITLE + 1);
    assert!(cut.ends_with('…'));
}

#[test]
fn no_tabs_give_no_rows() {
    assert_eq!(
        tab_rows(&[], 100.0, TabStyle::Wrap),
        Vec::<Vec<usize>>::new()
    );
    assert_eq!(
        tab_rows(&[], 100.0, TabStyle::Scroll),
        Vec::<Vec<usize>>::new()
    );
}
