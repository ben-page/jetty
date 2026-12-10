//! The tray item and its menu against a fake status notifier watcher on the in-process bus.

use std::time::Duration;

use crossbeam_channel::{Receiver, unbounded};

use super::*;
use crate::testing::{FakeBus, FakePeer};
use crate::token::ManualClock;
use crate::{
    AppIdentity, MatchRule, Message, PROPERTIES_INTERFACE, Properties, Reply, Signature,
    error_name, name_has_owner, name_owner_changes, request_name,
};

const WAIT: Duration = Duration::from_secs(5);

/// An application's identity whose every string differs from Jetty's: nothing of Jetty's is built in.
fn identity() -> AppIdentity {
    AppIdentity {
        name: "Example App".into(),
        notification_icon: "org.example.app".into(),
        tray_icon: "org.example.app-tray".into(),
        desktop_entry: "org.example.App".into(),
        item_id: "example-app".into(),
        item_title: "Example App".into(),
        click_label: "Open".into(),
    }
}

/// A channel for the item's events that nobody reads.
fn no_events() -> crossbeam_channel::Sender<TrayEvent> {
    unbounded().0
}

fn item_name() -> String {
    format!("org.kde.StatusNotifierItem-{}-1", std::process::id())
}

/// A handler for the watcher's object that forwards every call and answers it.
fn watcher_handler(
    tx: crossbeam_channel::Sender<Message>,
) -> impl FnMut(&Message) -> Reply + Send + 'static {
    move |m: &Message| {
        tx.send(m.clone()).unwrap();
        Reply::empty()
    }
}

/// A status notifier watcher on its own connection; its calls arrive on the returned channel.
fn watcher(bus: &FakeBus) -> (FakePeer, Receiver<Message>) {
    let peer = bus.peer(WATCHER_NAME);
    let (tx, rx) = unbounded();
    peer.handle(WATCHER_PATH, watcher_handler(tx));
    (peer, rx)
}

/// A watcher that is ready (its object exported) before it takes the name, as a restarting host is.
fn ready_watcher(bus: &FakeBus) -> (Connection, Receiver<Message>) {
    let c = bus.connect();
    let (tx, rx) = unbounded();
    c.export(WATCHER_PATH, Box::new(watcher_handler(tx)))
        .unwrap();
    request_name(&c, WATCHER_NAME).unwrap();
    (c, rx)
}

/// Closes `watcher` and waits until the bus has released its name (`observer` watches it).
fn close_watcher(observer: &Connection, watcher: &Connection) {
    let changes = name_owner_changes(observer, WATCHER_NAME).unwrap();
    watcher.close();
    while changes.recv_timeout(WAIT).unwrap().1.is_some() {}
}

fn assert_registered(calls: &Receiver<Message>, by: &Connection) {
    let m = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.member.as_deref(), Some("RegisterStatusNotifierItem"));
    assert_eq!(m.interface.as_deref(), Some(WATCHER_NAME));
    assert_eq!(m.body, vec![Value::Str(item_name())]);
    assert_eq!(m.sender.as_deref(), Some(by.unique_name()));
}

fn action(id: u32, label: &str) -> MenuItem {
    MenuItem::Action {
        id,
        label: label.into(),
        enabled: true,
    }
}

fn model() -> TrayModel {
    TrayModel {
        tooltip: "Jetty".into(),
        attention: false,
        badge: Vec::new(),
        badge_size: 0,
        icon_pixmaps: vec![(2, (0..16).collect())],
        menu: vec![
            MenuItem::Submenu {
                id: 7,
                label: "work — window 1".into(),
                items: vec![action(1, "claude — Needs you")],
            },
            MenuItem::Separator { id: 8 },
            action(2, "Open Overview"),
        ],
    }
}

fn pixmap(size: i32, bytes: &[u8]) -> Value {
    Value::Struct(vec![
        Value::I32(size),
        Value::I32(size),
        Value::Bytes(bytes.to_vec()),
    ])
}

fn pixmaps(list: Vec<Value>) -> Value {
    Value::Array(Signature::fixed("(iiay)"), list)
}

/// A call from `c` to the item's object `path`.
fn call(
    c: &Connection,
    path: &str,
    interface: &str,
    member: &str,
    sig: &str,
    body: Vec<Value>,
) -> Result<Message, DbusError> {
    let mut m = Message::method_call(path, member);
    m.destination = Some(item_name());
    m.interface = Some(interface.into());
    m.signature = Signature::parse(sig).unwrap();
    m.body = body;
    c.call(m, WAIT)
}

fn item_call(c: &Connection, member: &str, sig: &str, body: Vec<Value>) -> Message {
    call(c, ITEM_PATH, ITEM_INTERFACE, member, sig, body).unwrap()
}

fn menu_call(
    c: &Connection,
    member: &str,
    sig: &str,
    body: Vec<Value>,
) -> Result<Message, DbusError> {
    call(c, MENU_PATH, DBUSMENU_INTERFACE, member, sig, body)
}

fn get(c: &Connection, name: &str) -> Value {
    let reply = call(
        c,
        ITEM_PATH,
        PROPERTIES_INTERFACE,
        "Get",
        "ss",
        vec![Value::Str(ITEM_INTERFACE.into()), Value::Str(name.into())],
    )
    .unwrap();
    match reply.body.as_slice() {
        [Value::Variant(v)] => (**v).clone(),
        other => panic!("{other:?}"),
    }
}

fn event(c: &Connection, id: i32) -> Result<Message, DbusError> {
    menu_call(
        c,
        "Event",
        "isvu",
        vec![
            Value::I32(id),
            Value::Str("clicked".into()),
            Value::Variant(Box::new(Value::I32(0))),
            Value::U32(0),
        ],
    )
}

fn provide_token(c: &Connection, token: &str) {
    item_call(
        c,
        "ProvideXdgActivationToken",
        "s",
        vec![Value::Str(token.into())],
    );
}

fn activate(c: &Connection) {
    item_call(c, "Activate", "ii", vec![Value::I32(0), Value::I32(0)]);
}

#[test]
fn sni_registers_with_the_watcher() {
    let bus = FakeBus::new();
    let (_watcher, calls) = watcher(&bus);
    let c = bus.connect();
    let _item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    assert_registered(&calls, &c);
    let host = bus.connect();
    assert!(name_has_owner(&host, &item_name()).unwrap());
    let reply = call(
        &host,
        ITEM_PATH,
        PROPERTIES_INTERFACE,
        "GetAll",
        "s",
        vec![Value::Str(ITEM_INTERFACE.into())],
    )
    .unwrap();
    let [Value::Dict(_, _, entries)] = reply.body.as_slice() else {
        panic!("{:?}", reply.body)
    };
    let prop = |name: &str| {
        entries
            .iter()
            .find(|(k, _)| *k == Value::Str(name.into()))
            .map_or_else(|| panic!("no property {name}"), |(_, v)| v.clone())
    };
    let variant = |v: Value| Value::Variant(Box::new(v));
    assert_eq!(
        prop("Category"),
        variant(Value::Str("ApplicationStatus".into()))
    );
    assert_eq!(prop("Id"), variant(Value::Str("example-app".into())));
    assert_eq!(prop("Title"), variant(Value::Str("Example App".into())));
    assert_eq!(prop("Status"), variant(Value::Str("Active".into())));
    assert_eq!(
        prop("IconName"),
        variant(Value::Str("org.example.app-tray".into()))
    );
    assert_eq!(prop("ItemIsMenu"), variant(Value::Bool(false)));
    assert_eq!(prop("Menu"), variant(Value::Path("/MenuBar".into())));
    let icon: Vec<u8> = (0..16).collect();
    assert_eq!(prop("IconPixmap"), variant(pixmaps(vec![pixmap(2, &icon)])));
    assert_eq!(prop("OverlayIconPixmap"), variant(pixmaps(vec![])));
    assert_eq!(
        prop("ToolTip"),
        variant(Value::Struct(vec![
            Value::Str(String::new()),
            pixmaps(vec![]),
            Value::Str("Jetty".into()),
            Value::Str(String::new()),
        ]))
    );
}

#[test]
fn sni_reregisters_when_the_watcher_restarts() {
    let bus = FakeBus::new();
    let c = bus.connect();
    // No watcher yet: the item starts anyway and registers once one appears.
    let _item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    let (first, calls) = ready_watcher(&bus);
    assert_registered(&calls, &c);
    // The host restarts: the name goes away, then a new owner takes it.
    close_watcher(&bus.connect(), &first);
    let (_second, calls) = ready_watcher(&bus);
    assert_registered(&calls, &c);
}

#[test]
fn sni_properties_follow_set() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let signals = host
        .signals(
            MatchRule::new()
                .sender(&item_name())
                .interface(ITEM_INTERFACE),
        )
        .unwrap();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    let badge: Vec<u8> = vec![7; 4 * 4 * 4];
    let changed = TrayModel {
        tooltip: "Jetty — 2 need you".into(),
        attention: true,
        badge: badge.clone(),
        badge_size: 4,
        ..model()
    };
    item.set(changed.clone()).unwrap();
    let mut members: Vec<(String, Vec<Value>)> = (0..3)
        .map(|_| {
            let m = signals.recv_timeout(WAIT).unwrap();
            (m.member.unwrap(), m.body)
        })
        .collect();
    members.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        members,
        vec![
            ("NewOverlayIcon".into(), vec![]),
            (
                "NewStatus".into(),
                vec![Value::Str("NeedsAttention".into())]
            ),
            ("NewToolTip".into(), vec![]),
        ]
    );
    assert_eq!(get(&host, "Status"), Value::Str("NeedsAttention".into()));
    assert_eq!(
        get(&host, "OverlayIconPixmap"),
        pixmaps(vec![pixmap(4, &badge)])
    );
    let Value::Struct(tooltip) = get(&host, "ToolTip") else {
        panic!()
    };
    assert_eq!(
        tooltip.get(2),
        Some(&Value::Str("Jetty — 2 need you".into()))
    );
    // The same model again changes nothing: the next signal is the icon's, from the change after it.
    item.set(changed.clone()).unwrap();
    item.set(TrayModel {
        icon_pixmaps: vec![(1, vec![1, 2, 3, 4])],
        ..changed
    })
    .unwrap();
    let mut icon_signals: Vec<String> = (0..2)
        .map(|_| signals.recv_timeout(WAIT).unwrap().member.unwrap())
        .collect();
    icon_signals.sort();
    assert_eq!(icon_signals, ["NewAttentionIcon", "NewIcon"]);
    assert!(signals.try_recv().is_err(), "one signal per change");
    assert_eq!(
        get(&host, "IconPixmap"),
        pixmaps(vec![pixmap(1, &[1, 2, 3, 4])])
    );
}

#[test]
fn the_identity_given_is_what_the_server_sees() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    let seen = |host: &Connection| {
        ["Id", "Title", "IconName", "AttentionIconName"].map(|name| get(host, name))
    };
    let given = [
        Value::Str("example-app".into()),
        Value::Str("Example App".into()),
        Value::Str("org.example.app-tray".into()),
        Value::Str("org.example.app-tray".into()),
    ];
    assert_eq!(seen(&host), given);
    // A change of model leaves the identity as given.
    item.set(TrayModel {
        attention: true,
        tooltip: "changed".into(),
        ..model()
    })
    .unwrap();
    assert_eq!(get(&host, "Status"), Value::Str("NeedsAttention".into()));
    assert_eq!(seen(&host), given);
}

#[test]
fn a_tray_host_needs_a_watcher_with_a_registered_host() {
    /// A watcher on `bus` whose host-registered property is `registered`.
    fn watcher_with_host(bus: &FakeBus, registered: bool) -> FakePeer {
        let peer = bus.peer(WATCHER_NAME);
        let mut props = Properties::new();
        props.set(WATCHER_NAME, HOST_REGISTERED, Value::Bool(registered));
        peer.handle(WATCHER_PATH, move |m: &Message| {
            props.answer(m).unwrap_or_else(|| Reply::unknown_method(m))
        });
        peer
    }
    let bus = FakeBus::new();
    let c = bus.connect();
    assert!(!tray_host_present(&c).unwrap(), "no watcher");
    let w = watcher_with_host(&bus, false);
    assert!(!tray_host_present(&c).unwrap(), "a watcher with no host");
    close_watcher(&c, w.connection());
    let w = watcher_with_host(&bus, true);
    assert!(tray_host_present(&c).unwrap(), "a watcher with a host");
    close_watcher(&c, w.connection());
    // A watcher that does not answer the property is an error, not a host.
    let bare = bus.peer(WATCHER_NAME);
    bare.handle(WATCHER_PATH, |m: &Message| Reply::unknown_method(m));
    assert!(tray_host_present(&c).is_err());
}

#[test]
fn the_attention_icon_is_the_normal_icon() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let signals = host
        .signals(
            MatchRule::new()
                .sender(&item_name())
                .interface(ITEM_INTERFACE),
        )
        .unwrap();
    let needs = TrayModel {
        attention: true,
        ..model()
    };
    let item = StatusNotifier::start(&c, &identity(), needs.clone(), no_events()).unwrap();
    let icon: Vec<u8> = (0..16).collect();
    // Each of the six, read alone.
    assert_eq!(get(&host, "Status"), Value::Str("NeedsAttention".into()));
    assert_eq!(
        get(&host, "AttentionIconName"),
        Value::Str("org.example.app-tray".into())
    );
    assert_eq!(
        get(&host, "AttentionIconPixmap"),
        pixmaps(vec![pixmap(2, &icon)])
    );
    assert_eq!(get(&host, "AttentionMovieName"), Value::Str(String::new()));
    assert_eq!(get(&host, "OverlayIconName"), Value::Str(String::new()));
    assert_eq!(get(&host, "IconThemePath"), Value::Str(String::new()));
    assert_eq!(get(&host, "WindowId"), Value::I32(0));
    // GetAll lists them.
    let reply = call(
        &host,
        ITEM_PATH,
        PROPERTIES_INTERFACE,
        "GetAll",
        "s",
        vec![Value::Str(ITEM_INTERFACE.into())],
    )
    .unwrap();
    let [Value::Dict(_, _, entries)] = reply.body.as_slice() else {
        panic!("{:?}", reply.body)
    };
    for name in [
        "AttentionIconName",
        "AttentionIconPixmap",
        "AttentionMovieName",
        "OverlayIconName",
        "IconThemePath",
        "WindowId",
    ] {
        assert!(
            entries.iter().any(|(k, _)| *k == Value::Str(name.into())),
            "GetAll lacks {name}"
        );
    }
    // The status going to Active and back leaves the attention icon in place.
    item.set(model()).unwrap();
    assert_eq!(get(&host, "Status"), Value::Str("Active".into()));
    assert_eq!(
        get(&host, "AttentionIconPixmap"),
        pixmaps(vec![pixmap(2, &icon)])
    );
    item.set(needs.clone()).unwrap();
    assert_eq!(
        get(&host, "AttentionIconPixmap"),
        pixmaps(vec![pixmap(2, &icon)])
    );
    // A change of the icon emits NewAttentionIcon beside NewIcon; drain the status signals first.
    while signals.try_recv().is_ok() {}
    item.set(TrayModel {
        icon_pixmaps: vec![(1, vec![1, 2, 3, 4])],
        ..needs.clone()
    })
    .unwrap();
    let mut members: Vec<String> = (0..2)
        .map(|_| signals.recv_timeout(WAIT).unwrap().member.unwrap())
        .collect();
    members.sort();
    assert_eq!(members, ["NewAttentionIcon", "NewIcon"]);
    assert!(signals.try_recv().is_err(), "one signal per change");
    assert_eq!(
        get(&host, "AttentionIconPixmap"),
        pixmaps(vec![pixmap(1, &[1, 2, 3, 4])])
    );
    // A model with no icon pixmaps serves an empty attention pixmap list.
    item.set(TrayModel {
        icon_pixmaps: Vec::new(),
        ..needs
    })
    .unwrap();
    assert_eq!(get(&host, "AttentionIconPixmap"), pixmaps(vec![]));
    assert_eq!(get(&host, "IconPixmap"), pixmaps(vec![]));
}

#[test]
fn activate_with_provided_token() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let (tx, events) = unbounded::<TrayEvent>();
    let clock = ManualClock::new();
    let _item =
        StatusNotifier::start_with_clock(&c, &identity(), model(), tx, clock.clock()).unwrap();
    provide_token(&host, "tok-1");
    activate(&host);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated {
            token: Some("tok-1".into())
        }
    );
    // Used once; a host that sends no token gets an event without one, at once.
    activate(&host);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated { token: None }
    );
    // A token older than 100 ms is not used.
    provide_token(&host, "stale");
    clock.advance(Duration::from_millis(101));
    activate(&host);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated { token: None }
    );
    // A menu click takes a token the same way.
    provide_token(&host, "tok-2");
    event(&host, 2).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Menu {
            id: 2,
            token: Some("tok-2".into())
        }
    );
    event(&host, 2).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Menu { id: 2, token: None }
    );
    // An invalid token is dropped.
    provide_token(&host, "has space");
    activate(&host);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated { token: None }
    );
}

#[test]
fn other_item_methods_are_no_ops() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let (tx, events) = unbounded::<TrayEvent>();
    let _item = StatusNotifier::start(&c, &identity(), model(), tx).unwrap();
    for (member, sig, body) in [
        (
            "SecondaryActivate",
            "ii",
            vec![Value::I32(1), Value::I32(2)],
        ),
        ("ContextMenu", "ii", vec![Value::I32(1), Value::I32(2)]),
        (
            "Scroll",
            "is",
            vec![Value::I32(1), Value::Str("vertical".into())],
        ),
    ] {
        assert!(
            item_call(&host, member, sig, body).body.is_empty(),
            "{member}"
        );
    }
    activate(&host);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated { token: None }
    );
    assert!(events.try_recv().is_err(), "only Activate made an event");
    match call(&host, ITEM_PATH, ITEM_INTERFACE, "Nope", "", vec![]) {
        Err(DbusError::Remote { name, .. }) => assert_eq!(name, error_name::UNKNOWN_METHOD),
        other => panic!("{other:?}"),
    }
    match call(
        &host,
        ITEM_PATH,
        ITEM_INTERFACE,
        "ProvideXdgActivationToken",
        "u",
        vec![Value::U32(1)],
    ) {
        Err(DbusError::Remote { name, .. }) => assert_eq!(name, error_name::INVALID_ARGS),
        other => panic!("{other:?}"),
    }
}

/// The whole menu's layout, from the host.
fn layout(host: &Connection) -> Vec<Value> {
    menu_call(
        host,
        "GetLayout",
        "iias",
        vec![
            Value::I32(0),
            Value::I32(-1),
            Value::Array(Signature::fixed("s"), vec![]),
        ],
    )
    .unwrap()
    .body
}

/// `(id, label, children)` of each layout node in `items` (an `av` of `(ia{sv}av)`).
fn children(items: &[Value]) -> Vec<(i32, Option<Value>, Vec<Value>)> {
    items
        .iter()
        .map(|c| {
            let Value::Variant(c) = c else { panic!() };
            let Value::Struct(f) = &**c else { panic!() };
            let (Some(Value::I32(id)), Some(Value::Dict(_, _, props)), Some(Value::Array(_, kids))) =
                (f.first(), f.get(1), f.get(2))
            else {
                panic!("{f:?}")
            };
            let label = props
                .iter()
                .find(|(k, _)| *k == Value::Str("label".into()))
                .map(|(_, v)| v.clone());
            (*id, label, kids.clone())
        })
        .collect()
}

#[test]
fn menu_layout_and_click() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let layouts = host
        .signals(
            MatchRule::new()
                .sender(&item_name())
                .path(MENU_PATH)
                .member("LayoutUpdated"),
        )
        .unwrap();
    let (tx, events) = unbounded::<TrayEvent>();
    let item = StatusNotifier::start(&c, &identity(), model(), tx).unwrap();
    let body = layout(&host);
    assert_eq!(body.first(), Some(&Value::U32(1)));
    let label = |s: &str| Some(Value::Variant(Box::new(Value::Str(s.into()))));
    let Value::Struct(fields) = &body[1] else {
        panic!("{body:?}")
    };
    let Some(Value::Array(_, items)) = fields.get(2) else {
        panic!("{fields:?}")
    };
    let root = children(items);
    assert_eq!(root.len(), 3);
    assert_eq!(root[0].1, label("work — window 1"));
    assert_eq!(root[1].1, None, "a separator has no label");
    assert_eq!((root[2].0, root[2].1.clone()), (2, label("Open Overview")));
    let submenu_id = root[0].0;
    assert_eq!((submenu_id, root[1].0), (7, 8), "the caller's ids");
    let sub = children(&root[0].2);
    assert_eq!(
        (sub[0].0, sub[0].1.clone()),
        (1, label("claude — Needs you"))
    );
    // Clicks: a submenu or separator reports nothing; an action reports its id.
    event(&host, submenu_id).unwrap();
    event(&host, root[1].0).unwrap();
    event(&host, 1).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Menu { id: 1, token: None }
    );
    assert!(events.try_recv().is_err());
    // A new menu bumps the revision and says so.
    item.set(TrayModel {
        menu: vec![action(1, "Only")],
        ..model()
    })
    .unwrap();
    let m = layouts.recv_timeout(WAIT).unwrap();
    assert_eq!(m.body, vec![Value::U32(2), Value::I32(0)]);
    assert_eq!(layout(&host).first(), Some(&Value::U32(2)));
    // The same menu again does not.
    item.set(TrayModel {
        menu: vec![action(1, "Only")],
        ..model()
    })
    .unwrap();
    assert!(layouts.try_recv().is_err());
    // The menu's own properties.
    let version = call(
        &host,
        MENU_PATH,
        PROPERTIES_INTERFACE,
        "Get",
        "ss",
        vec![
            Value::Str(DBUSMENU_INTERFACE.into()),
            Value::Str("Version".into()),
        ],
    )
    .unwrap();
    assert_eq!(version.body, vec![Value::Variant(Box::new(Value::U32(3)))]);
}

#[test]
fn hide_releases_the_name_until_show() {
    let bus = FakeBus::new();
    let (first, calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    assert_registered(&calls, &c);
    item.hide().unwrap();
    assert!(!name_has_owner(&host, &item_name()).unwrap());
    item.hide().unwrap();
    // The host restarts while the item is hidden; showing it registers with the new watcher.
    close_watcher(&host, first.connection());
    let (_restarted, restarted_calls) = ready_watcher(&bus);
    item.show().unwrap();
    assert!(name_has_owner(&host, &item_name()).unwrap());
    assert_registered(&restarted_calls, &c);
    // The objects stayed exported while hidden, and answer.
    assert_eq!(get(&host, "Id"), Value::Str("example-app".into()));
}

/// The item's introspection document describes the attention properties with their types, and each icon signal once.
fn assert_attention_described(doc: &str) {
    for (name, ty) in [
        ("AttentionIconName", "s"),
        ("AttentionIconPixmap", "a(iiay)"),
        ("AttentionMovieName", "s"),
        ("OverlayIconName", "s"),
        ("IconThemePath", "s"),
        ("WindowId", "i"),
    ] {
        assert!(
            doc.contains(&format!(
                "<property name=\"{name}\" type=\"{ty}\" access=\"read\"/>"
            )),
            "{name} {ty}"
        );
    }
    for signal in [
        "NewIcon",
        "NewAttentionIcon",
        "NewOverlayIcon",
        "NewToolTip",
    ] {
        assert_eq!(
            doc.matches(&format!("<signal name=\"{signal}\"")).count(),
            1,
            "signal {signal} described once"
        );
    }
}

#[test]
fn introspection_describes_what_the_objects_answer() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let _item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    let xml = |path: &str| {
        let reply = call(
            &host,
            path,
            "org.freedesktop.DBus.Introspectable",
            "Introspect",
            "",
            vec![],
        )
        .unwrap();
        match reply.body.as_slice() {
            [Value::Str(xml)] => xml.clone(),
            other => panic!("{other:?}"),
        }
    };
    for (path, interface, methods) in [
        (
            ITEM_PATH,
            ITEM_INTERFACE,
            &[
                "Activate",
                "SecondaryActivate",
                "ContextMenu",
                "Scroll",
                "ProvideXdgActivationToken",
            ][..],
        ),
        (
            MENU_PATH,
            DBUSMENU_INTERFACE,
            &[
                "GetLayout",
                "GetGroupProperties",
                "GetProperty",
                "Event",
                "EventGroup",
                "AboutToShow",
                "AboutToShowGroup",
            ][..],
        ),
    ] {
        let doc = xml(path);
        assert!(doc.starts_with("<!DOCTYPE node"), "{doc}");
        for i in [
            interface,
            PROPERTIES_INTERFACE,
            "org.freedesktop.DBus.Introspectable",
            "org.freedesktop.DBus.Peer",
        ] {
            assert!(
                doc.contains(&format!("<interface name=\"{i}\">")),
                "{path}: {i}"
            );
        }
        for m in methods {
            assert!(
                doc.contains(&format!("<method name=\"{m}\"")),
                "{path}: {m}"
            );
        }
        // Every property the object serves is described with its type.
        let all = call(
            &host,
            path,
            PROPERTIES_INTERFACE,
            "GetAll",
            "s",
            vec![Value::Str(interface.into())],
        )
        .unwrap();
        let [Value::Dict(_, _, entries)] = all.body.as_slice() else {
            panic!()
        };
        assert_ne!(entries.len(), 0);
        for (k, v) in entries {
            let (Value::Str(k), Value::Variant(v)) = (k, v) else {
                panic!()
            };
            let sig = v.signature().unwrap();
            assert!(
                doc.contains(&format!(
                    "<property name=\"{k}\" type=\"{sig}\" access=\"read\"/>"
                )),
                "{path}: {k} {sig}"
            );
        }
        if path == ITEM_PATH {
            assert_attention_described(&doc);
        }
        let properties = doc.matches("<property ").count();
        assert_eq!(
            properties,
            entries.len(),
            "{path}: no property described that is not served"
        );
    }
}

#[test]
fn invalid_models_are_refused() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let bad_menu = TrayModel {
        menu: vec![action(0, "root id")],
        ..model()
    };
    assert!(matches!(
        StatusNotifier::start(&c, &identity(), bad_menu.clone(), no_events()),
        Err(DbusError::InvalidValue(_))
    ));
    assert!(
        !name_has_owner(&host, &item_name()).unwrap(),
        "nothing was started"
    );
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    for (case, bad) in [
        bad_menu,
        TrayModel {
            icon_pixmaps: vec![(2, vec![0; 15])],
            ..model()
        },
        TrayModel {
            badge: vec![0; 10],
            badge_size: 4,
            ..model()
        },
        TrayModel {
            icon_pixmaps: vec![(MAX_PIXMAP_SIZE + 1, vec![])],
            ..model()
        },
        // One side above 128: its `ay` would hold more than MAX_ARRAY bytes, which no message may carry.
        TrayModel {
            icon_pixmaps: vec![(129, vec![0; 129 * 129 * 4])],
            ..model()
        },
        // A tooltip too long for the GetAll reply to fit in one message.
        TrayModel {
            tooltip: "x".repeat(crate::MAX_MESSAGE),
            ..model()
        },
        // Each pixmap is valid; together they are too many bytes for one message.
        TrayModel {
            icon_pixmaps: vec![(128, vec![0; 128 * 128 * 4]), (128, vec![0; 128 * 128 * 4])],
            ..model()
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            matches!(item.set(bad), Err(DbusError::InvalidValue(_))),
            "case {case}"
        );
    }
    assert_eq!(
        get(&host, "IconPixmap"),
        pixmaps(vec![pixmap(2, &(0..16).collect::<Vec<u8>>())])
    );
}

#[test]
fn the_largest_accepted_pixmap_is_served() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    let side = MAX_PIXMAP_SIZE;
    let bytes: Vec<u8> = (0..side * side * 4).map(|i| (i % 251) as u8).collect();
    item.set(TrayModel {
        icon_pixmaps: vec![(side, bytes.clone())],
        ..model()
    })
    .unwrap();
    assert_eq!(
        get(&host, "IconPixmap"),
        pixmaps(vec![pixmap(i32::try_from(side).unwrap(), &bytes)])
    );
}

#[test]
fn dropping_the_item_releases_its_name_and_objects() {
    let bus = FakeBus::new();
    let (_watcher, _calls) = watcher(&bus);
    let c = bus.connect();
    let host = bus.connect();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    drop(item);
    // The release sent on drop expects no reply; the bus handles one connection's messages in order, so a call
    // from the same connection is answered after it.
    assert!(!name_has_owner(&c, &item_name()).unwrap());
    let mut ping = Message::method_call(ITEM_PATH, "Activate");
    ping.destination = Some(c.unique_name().into());
    ping.interface = Some(ITEM_INTERFACE.into());
    match host.call(ping, WAIT) {
        Err(DbusError::Remote { name, .. }) => assert_eq!(name, error_name::UNKNOWN_OBJECT),
        other => panic!("{other:?}"),
    }
    // A new item can start on the same connection.
    let _again = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
}

#[test]
fn a_new_watcher_is_registered_with_only_while_the_item_is_shown() {
    let bus = FakeBus::new();
    let (_watcher, calls) = watcher(&bus);
    let c = bus.connect();
    let name = item_name();
    // `register` waits for the watcher's reply, and the watcher records the call before it replies: once
    // `watcher_appeared` returns, any registration it made is already on the channel.
    watcher_appeared(&c, &name, &Mutex::new(false));
    assert!(calls.try_recv().is_err(), "hidden: no registration");
    watcher_appeared(&c, &name, &Mutex::new(true));
    assert_registered(&calls, &c);
}

#[test]
fn dropping_never_waits_for_a_registration_in_flight() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let item = StatusNotifier::start(&c, &identity(), model(), no_events()).unwrap();
    // A watcher that takes the registration call and never answers it.
    let silent = bus.connect();
    let (tx, calls) = unbounded();
    silent
        .export(
            WATCHER_PATH,
            Box::new(move |m: &Message| {
                tx.send(m.clone()).unwrap();
                Reply::Ignore
            }),
        )
        .unwrap();
    request_name(&silent, WATCHER_NAME).unwrap();
    calls.recv_timeout(WAIT).unwrap();
    // The watching thread now waits up to WATCHER_TIMEOUT (5 s) for the answer, holding the shown lock.
    let started = std::time::Instant::now();
    drop(item);
    assert!(
        started.elapsed() < WATCHER_TIMEOUT / 2,
        "drop waited {:?}",
        started.elapsed()
    );
}
