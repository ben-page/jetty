//! The menu's ids, layout, properties and clicks, without a bus.
use super::*;

fn action(id: u32, label: &str) -> MenuItem {
    MenuItem::Action {
        id,
        label: label.into(),
        enabled: true,
    }
}

/// The caller's ids of `sample()`'s submenu and separators.
const SUBMENU: i32 = 40;
const INNER_SEPARATOR: i32 = 41;
const SEPARATOR: i32 = 42;

fn sample() -> Vec<MenuItem> {
    vec![
        MenuItem::Action {
            id: 1,
            label: "2 need you".into(),
            enabled: false,
        },
        MenuItem::Submenu {
            id: SUBMENU.cast_unsigned(),
            label: "my_project — window 3".into(),
            items: vec![
                action(2, "claude — Needs you"),
                MenuItem::Separator {
                    id: INNER_SEPARATOR.cast_unsigned(),
                },
            ],
        },
        MenuItem::Separator {
            id: SEPARATOR.cast_unsigned(),
        },
        action(3, "Open Overview"),
    ]
}

fn submenu(id: u32, items: Vec<MenuItem>) -> MenuItem {
    MenuItem::Submenu {
        id,
        label: "s".into(),
        items,
    }
}

fn call(member: &str, sig: &str, body: Vec<Value>) -> Message {
    let mut m = Message::method_call(MENU_PATH, member);
    m.interface = Some(DBUSMENU_INTERFACE.into());
    m.signature = Signature::parse(sig).unwrap();
    m.body = body;
    m
}

fn names(list: &[&str]) -> Value {
    Value::Array(
        Signature::fixed("s"),
        list.iter().map(|s| Value::Str((*s).into())).collect(),
    )
}

fn get_layout(bar: &MenuBar, parent: i32, depth: i32, props: &[&str]) -> Reply {
    bar.answer(
        &call(
            "GetLayout",
            "iias",
            vec![Value::I32(parent), Value::I32(depth), names(props)],
        ),
        &mut Vec::new(),
    )
}

fn bar(items: Vec<MenuItem>) -> MenuBar {
    let menu = Menu::build(&items).unwrap();
    MenuBar::new(items, menu)
}

/// A layout node as `(id, properties, children)`.
fn node(v: &Value) -> (i32, Vec<(String, Value)>, Vec<Value>) {
    let Value::Struct(fields) = v else {
        panic!("{v:?}")
    };
    let [
        Value::I32(id),
        Value::Dict(_, _, props),
        Value::Array(sig, children),
    ] = fields.as_slice()
    else {
        panic!("{fields:?}")
    };
    assert_eq!(sig.as_str(), "v");
    let props = props
        .iter()
        .map(|(k, v)| {
            let (Value::Str(k), Value::Variant(v)) = (k, v) else {
                panic!("{k:?}")
            };
            (k.clone(), (**v).clone())
        })
        .collect();
    let children = children
        .iter()
        .map(|c| match c {
            Value::Variant(c) => (**c).clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    (*id, props, children)
}

fn prop<'a>(props: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    props.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

#[test]
fn submenu_and_separator_ids_are_the_callers() {
    let bar = bar(sample());
    let Reply::Ok(sig, body) = get_layout(&bar, 0, -1, &[]) else {
        panic!()
    };
    assert_eq!(sig.as_str(), "u(ia{sv}av)");
    assert_eq!(body.first(), Some(&Value::U32(1)), "revision 1");
    let (root, root_props, children) = node(&body[1]);
    assert_eq!(root, 0);
    assert_eq!(
        prop(&root_props, "children-display"),
        Some(&Value::Str("submenu".into()))
    );
    let ids: Vec<i32> = children.iter().map(|c| node(c).0).collect();
    assert_eq!(ids[0], 1);
    assert_eq!(ids[3], 3);
    assert_eq!(ids[1], SUBMENU);
    assert_eq!(ids[2], SEPARATOR);
    let (_, sub_props, sub_children) = node(&children[1]);
    assert_eq!(
        prop(&sub_props, "children-display"),
        Some(&Value::Str("submenu".into()))
    );
    // dbusmenu reads `_` as a mnemonic mark: a literal one is doubled.
    assert_eq!(
        prop(&sub_props, "label"),
        Some(&Value::Str("my__project — window 3".into()))
    );
    assert_eq!(node(&sub_children[0]).0, 2);
    let (sep, sep_props, _) = node(&sub_children[1]);
    assert_eq!(sep, INNER_SEPARATOR);
    assert_eq!(
        prop(&sep_props, "type"),
        Some(&Value::Str("separator".into()))
    );
    let (_, header, _) = node(&children[0]);
    assert_eq!(prop(&header, "enabled"), Some(&Value::Bool(false)));
    assert_eq!(
        prop(&header, "label"),
        Some(&Value::Str("2 need you".into()))
    );
}

#[test]
fn invalid_menus_are_refused() {
    for (case, items) in [
        vec![action(0, "the root's id")],
        vec![action(MAX_ACTION_ID + 1, "an id above the cap")],
        vec![action(1, "a"), action(1, "b")],
        // One id on two kinds, whatever the order and the nesting.
        vec![action(1, "a"), MenuItem::Separator { id: 1 }],
        vec![MenuItem::Separator { id: 1 }, action(1, "a")],
        vec![submenu(1, vec![]), MenuItem::Separator { id: 1 }],
        vec![submenu(1, vec![action(1, "a")])],
        vec![submenu(1, vec![]), submenu(1, vec![])],
        vec![MenuItem::Separator { id: 1 }, MenuItem::Separator { id: 1 }],
        vec![MenuItem::Separator { id: 0 }],
        vec![submenu(0, vec![])],
        vec![MenuItem::Separator {
            id: MAX_ACTION_ID + 1,
        }],
        vec![submenu(MAX_ACTION_ID + 1, vec![])],
        vec![submenu(u32::MAX, vec![])],
        (1..=u32::try_from(MAX_MENU_ITEMS).unwrap() + 1)
            .map(|id| MenuItem::Separator { id })
            .collect(),
        // A label too long for the GetLayout reply to fit in one message.
        vec![action(1, &"x".repeat(crate::MAX_MESSAGE))],
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            matches!(Menu::build(&items), Err(DbusError::InvalidValue(_))),
            "case {case}"
        );
    }
    let mut deep = vec![action(1, "leaf")];
    for level in 0..MAX_MENU_DEPTH {
        deep = vec![submenu(100 + u32::try_from(level).unwrap(), deep)];
    }
    assert!(matches!(
        Menu::build(&deep),
        Err(DbusError::InvalidValue(_))
    ));
    // One level less is fine, and so is the largest action id.
    let MenuItem::Submenu { items, .. } = &deep[0] else {
        panic!()
    };
    assert!(Menu::build(items).is_ok());
    assert!(Menu::build(&[action(MAX_ACTION_ID, "max")]).is_ok());
    assert!(Menu::build(&[MenuItem::Separator { id: MAX_ACTION_ID }]).is_ok());
    assert!(Menu::build(&[submenu(MAX_ACTION_ID, vec![])]).is_ok());
}

#[test]
fn layout_honours_parent_depth_and_property_names() {
    let bar = bar(sample());
    let Reply::Ok(_, body) = get_layout(&bar, 0, 1, &["label"]) else {
        panic!()
    };
    let (_, root_props, children) = node(&body[1]);
    assert!(root_props.is_empty(), "the root has no label");
    let (sub, sub_props, sub_children) = node(&children[1]);
    assert_eq!(sub_props.len(), 1, "only the names asked for");
    assert!(sub_children.is_empty(), "depth 1 stops at the root's items");
    // The submenu's own layout.
    let Reply::Ok(_, body) = get_layout(&bar, sub, 0, &[]) else {
        panic!()
    };
    let (id, _, children) = node(&body[1]);
    assert_eq!(id, sub);
    assert_eq!(children, Vec::<Value>::new());
    assert!(matches!(
        get_layout(&bar, 77, -1, &[]),
        Reply::Error(name, _) if name == error_name::INVALID_ARGS
    ));
}

#[test]
fn clicks_are_reported_for_enabled_actions_only() {
    let bar = bar(sample());
    let Reply::Ok(_, body) = get_layout(&bar, 0, -1, &[]) else {
        panic!()
    };
    let (_, _, children) = node(&body[1]);
    let submenu = node(&children[1]).0;
    let separator = node(&children[2]).0;
    assert_eq!((submenu, separator), (SUBMENU, SEPARATOR));
    let event = |id: i32, kind: &str| {
        call(
            "Event",
            "isvu",
            vec![
                Value::I32(id),
                Value::Str(kind.into()),
                Value::Variant(Box::new(Value::I32(0))),
                Value::U32(0),
            ],
        )
    };
    let mut clicks = Vec::new();
    assert_eq!(
        bar.answer(&event(3, "clicked"), &mut clicks),
        Reply::empty()
    );
    assert_eq!(
        bar.answer(&event(3, "hovered"), &mut clicks),
        Reply::empty()
    );
    assert_eq!(
        bar.answer(&event(1, "clicked"), &mut clicks),
        Reply::empty()
    );
    assert_eq!(
        bar.answer(&event(submenu, "clicked"), &mut clicks),
        Reply::empty()
    );
    assert_eq!(
        bar.answer(&event(separator, "clicked"), &mut clicks),
        Reply::empty()
    );
    assert!(matches!(
        bar.answer(&event(99, "clicked"), &mut clicks),
        Reply::Error(name, _) if name == error_name::INVALID_ARGS
    ));
    assert_eq!(clicks, vec![3], "only the enabled action");
    let group = call(
        "EventGroup",
        "a(isvu)",
        vec![Value::Array(
            Signature::fixed("(isvu)"),
            [2, 99]
                .into_iter()
                .map(|id| {
                    Value::Struct(vec![
                        Value::I32(id),
                        Value::Str("clicked".into()),
                        Value::Variant(Box::new(Value::Str(String::new()))),
                        Value::U32(0),
                    ])
                })
                .collect(),
        )],
    );
    assert_eq!(
        bar.answer(&group, &mut clicks),
        Reply::Ok(
            Signature::fixed("ai"),
            vec![Value::Array(Signature::fixed("i"), vec![Value::I32(99)])]
        )
    );
    assert_eq!(clicks, vec![3, 2]);
}

#[test]
fn group_properties_property_and_about_to_show() {
    let bar = bar(sample());
    let ids = |list: &[i32]| {
        Value::Array(
            Signature::fixed("i"),
            list.iter().map(|i| Value::I32(*i)).collect(),
        )
    };
    let reply = bar.answer(
        &call(
            "GetGroupProperties",
            "aias",
            vec![ids(&[3, 99]), names(&["label"])],
        ),
        &mut Vec::new(),
    );
    let Reply::Ok(sig, body) = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(sig.as_str(), "a(ia{sv})");
    let expected_entry = Value::Struct(vec![
        Value::I32(3),
        Value::Dict(
            Signature::fixed("s"),
            Signature::fixed("v"),
            vec![(
                Value::Str("label".into()),
                Value::Variant(Box::new(Value::Str("Open Overview".into()))),
            )],
        ),
    ]);
    assert_eq!(
        body,
        vec![Value::Array(
            Signature::fixed("(ia{sv})"),
            vec![expected_entry]
        )]
    );
    assert_eq!(
        bar.answer(
            &call(
                "GetProperty",
                "is",
                vec![Value::I32(1), Value::Str("enabled".into())]
            ),
            &mut Vec::new()
        ),
        Reply::Ok(
            Signature::fixed("v"),
            vec![Value::Variant(Box::new(Value::Bool(false)))]
        )
    );
    assert_eq!(
        bar.answer(
            &call("AboutToShow", "i", vec![Value::I32(0)]),
            &mut Vec::new()
        ),
        Reply::Ok(Signature::fixed("b"), vec![Value::Bool(false)])
    );
    assert_eq!(
        bar.answer(
            &call("AboutToShowGroup", "ai", vec![ids(&[0, 99])]),
            &mut Vec::new()
        ),
        Reply::Ok(Signature::fixed("aiai"), vec![ids(&[]), ids(&[99])])
    );
}

#[test]
fn a_new_menu_bumps_the_revision_and_the_same_one_does_not() {
    let mut bar = bar(sample());
    let same = Menu::build(&sample()).unwrap();
    assert_eq!(bar.replace(sample(), same), None);
    let items = vec![action(1, "Only")];
    let menu = Menu::build(&items).unwrap();
    assert_eq!(bar.replace(items, menu), Some(2));
    let Reply::Ok(_, body) = get_layout(&bar, 0, -1, &[]) else {
        panic!()
    };
    assert_eq!(body[0], Value::U32(2));
}

#[test]
fn wrong_arguments_and_unknown_methods_are_errors() {
    let bar = bar(sample());
    assert!(matches!(
        bar.answer(&call("GetLayout", "i", vec![Value::I32(0)]), &mut Vec::new()),
        Reply::Error(name, _) if name == error_name::INVALID_ARGS
    ));
    assert!(matches!(
        bar.answer(&call("Nope", "", vec![]), &mut Vec::new()),
        Reply::Error(name, _) if name == error_name::UNKNOWN_METHOD
    ));
}

#[test]
fn group_properties_answer_each_distinct_known_id_once() {
    let bar = bar(sample());
    let mut ids = vec![Value::I32(3); crate::MAX_ARRAY];
    ids.push(Value::I32(99));
    let mut wanted = vec![Value::Str("label".into()); 1000];
    wanted.push(Value::Str("nope".into()));
    let reply = bar.answer(
        &call(
            "GetGroupProperties",
            "aias",
            vec![
                Value::Array(Signature::fixed("i"), ids),
                Value::Array(Signature::fixed("s"), wanted),
            ],
        ),
        &mut Vec::new(),
    );
    let expected = bar.answer(
        &call(
            "GetGroupProperties",
            "aias",
            vec![
                Value::Array(Signature::fixed("i"), vec![Value::I32(3)]),
                names(&["label"]),
            ],
        ),
        &mut Vec::new(),
    );
    let Reply::Ok(_, body) = &reply else {
        panic!("{reply:?}")
    };
    let [Value::Array(_, entries)] = body.as_slice() else {
        panic!()
    };
    assert_eq!(entries.len(), 1, "one entry per distinct known id");
    assert_eq!(
        reply, expected,
        "duplicate and unknown names change nothing"
    );
}

#[test]
fn one_event_group_reports_a_bounded_number_of_clicks() {
    let bar = bar(sample());
    let events = (0..1000)
        .map(|_| {
            Value::Struct(vec![
                Value::I32(3),
                Value::Str("clicked".into()),
                Value::Variant(Box::new(Value::I32(0))),
                Value::U32(0),
            ])
        })
        .collect();
    let mut clicks = Vec::new();
    let reply = bar.answer(
        &call(
            "EventGroup",
            "a(isvu)",
            vec![Value::Array(Signature::fixed("(isvu)"), events)],
        ),
        &mut clicks,
    );
    assert!(matches!(reply, Reply::Ok(..)), "{reply:?}");
    assert_eq!(clicks, vec![3; MAX_CLICKS_PER_CALL]);
}
