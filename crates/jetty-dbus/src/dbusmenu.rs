//! The tray item's menu: `com.canonical.dbusmenu`, exported at `/MenuBar`.
//!
//! The host asks for the menu (`GetLayout`, `GetGroupProperties`, `GetProperty`) and reports clicks (`Event`,
//! `EventGroup`). Each menu change bumps the layout revision and emits `LayoutUpdated(revision, 0)`, after which
//! the host asks again.
//!
//! Item ids (R22): id 0 is the root. A [`MenuItem::Action`]'s id is the caller's, in `1..=`[`MAX_ACTION_ID`]
//! (2^30 − 1), and a click on it is reported with that id. Submenus and separators get ids from 2^30 up, in tree
//! order, assigned afresh on every menu change; they never collide with an action's id, and a click on one (or
//! on an unknown id) reports nothing.

use std::collections::{HashMap, HashSet};

use crate::introspect::{self, INTROSPECTABLE_INTERFACE, introspection};
use crate::object::error_name;
use crate::wire::fits_in_a_reply;
use crate::{DbusError, Message, Properties, Reply, Signature, Value};

/// The menu object's path.
pub(crate) const MENU_PATH: &str = "/MenuBar";
/// The interface.
pub(crate) const DBUSMENU_INTERFACE: &str = "com.canonical.dbusmenu";
/// The largest id a caller's action may have; ids above it are the generated ids of submenus and separators.
pub const MAX_ACTION_ID: u32 = (1 << 30) - 1;
/// The first id given to a submenu or separator.
const FIRST_GENERATED_ID: i32 = 1 << 30;
/// The most items one menu may hold.
const MAX_MENU_ITEMS: usize = 1024;
/// The deepest one menu may nest (the root's items are level 1). Each level nests three D-Bus containers.
const MAX_MENU_DEPTH: usize = 8;
/// The most clicks one call reports (an `EventGroup` may list many).
const MAX_CLICKS_PER_CALL: usize = 16;
/// The dbusmenu protocol version this menu speaks.
const DBUSMENU_VERSION: u32 = 3;

/// One entry of the tray menu.
///
/// Callers build it as a literal; it is `#[non_exhaustive]` so new kinds of entry can be added.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuItem {
    /// An entry the user can click. A click is reported with `id`, which must be in `1..=`[`MAX_ACTION_ID`] and
    /// unique in the menu. A disabled entry is shown greyed out and its clicks are not reported.
    Action {
        /// The caller's id for the entry.
        id: u32,
        /// The text shown, as given (an underscore is shown as one; this crate escapes dbusmenu's mnemonic mark).
        label: String,
        /// Whether the entry can be clicked.
        enabled: bool,
    },
    /// An entry that opens a submenu.
    Submenu {
        /// The text shown.
        label: String,
        /// The submenu's entries.
        items: Vec<MenuItem>,
    },
    /// A separator line.
    Separator,
}

/// What a node of the built menu is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Root,
    Action {
        label: String,
        enabled: bool,
        id: u32,
    },
    Submenu {
        label: String,
    },
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    id: i32,
    kind: Kind,
    /// Indices into `Menu::nodes`.
    children: Vec<usize>,
}

/// A validated menu with its dbusmenu ids: `nodes[0]` is the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Menu {
    nodes: Vec<Node>,
    /// dbusmenu id → index into `nodes`.
    index: HashMap<i32, usize>,
}

impl Menu {
    /// Validates `items` and assigns their ids.
    ///
    /// # Errors
    /// [`DbusError::InvalidValue`] for an action id of 0 (the root's) or above [`MAX_ACTION_ID`], two actions
    /// with one id, more than 1024 items, nesting deeper than 8 levels, or labels so long the menu's layout
    /// (`GetLayout`, the largest reply) would not fit in one message.
    pub(crate) fn build(items: &[MenuItem]) -> Result<Self, DbusError> {
        let mut menu = Self {
            nodes: vec![Node {
                id: 0,
                kind: Kind::Root,
                children: Vec::new(),
            }],
            index: HashMap::from([(0, 0)]),
        };
        let mut next_generated = FIRST_GENERATED_ID;
        let mut action_ids = HashSet::new();
        menu.add(items, 0, 1, &mut next_generated, &mut action_ids)?;
        let layout = menu
            .layout(0, -1, Wanted::ALL)
            .map(|layout| vec![Value::U32(0), layout]);
        match layout {
            Some(body) if fits_in_a_reply(&body, &Signature::fixed("u(ia{sv}av)")) => Ok(menu),
            _ => Err(DbusError::InvalidValue(
                "a menu whose layout would not fit in one message",
            )),
        }
    }

    /// Adds `items` as the children of node `parent`, at nesting level `level`.
    fn add(
        &mut self,
        items: &[MenuItem],
        parent: usize,
        level: usize,
        next_generated: &mut i32,
        action_ids: &mut HashSet<u32>,
    ) -> Result<(), DbusError> {
        if level > MAX_MENU_DEPTH {
            return Err(DbusError::InvalidValue(
                "a menu nested deeper than 8 levels",
            ));
        }
        for item in items {
            if self.nodes.len() > MAX_MENU_ITEMS {
                return Err(DbusError::InvalidValue("a menu of more than 1024 items"));
            }
            let (id, kind) = match item {
                MenuItem::Action { id, label, enabled } => {
                    if *id == 0 {
                        return Err(DbusError::InvalidValue(
                            "menu action id 0 is the root's: action ids start at 1",
                        ));
                    }
                    let Some(dbus_id) = i32::try_from(*id).ok().filter(|_| *id <= MAX_ACTION_ID)
                    else {
                        return Err(DbusError::InvalidValue(
                            "a menu action id above MAX_ACTION_ID (2^30 - 1)",
                        ));
                    };
                    if !action_ids.insert(*id) {
                        return Err(DbusError::InvalidValue("two menu actions share an id"));
                    }
                    (
                        dbus_id,
                        Kind::Action {
                            label: label.clone(),
                            enabled: *enabled,
                            id: *id,
                        },
                    )
                }
                MenuItem::Submenu { label, .. } => (
                    generated(next_generated),
                    Kind::Submenu {
                        label: label.clone(),
                    },
                ),
                MenuItem::Separator => (generated(next_generated), Kind::Separator),
            };
            let at = self.nodes.len();
            self.nodes.push(Node {
                id,
                kind,
                children: Vec::new(),
            });
            self.index.insert(id, at);
            if let Some(node) = self.nodes.get_mut(parent) {
                node.children.push(at);
            }
            if let MenuItem::Submenu { items, .. } = item {
                self.add(items, at, level + 1, next_generated, action_ids)?;
            }
        }
        Ok(())
    }

    fn node(&self, id: i32) -> Option<&Node> {
        self.nodes.get(*self.index.get(&id)?)
    }

    /// The layout `(ia{sv}av)` of item `id` and its descendants down to `depth` levels (`-1`: all).
    fn layout(&self, id: i32, depth: i32, wanted: Wanted) -> Option<Value> {
        let node = self.node(id)?;
        let children = if depth == 0 {
            Vec::new()
        } else {
            let below = if depth < 0 { depth } else { depth - 1 };
            node.children
                .iter()
                .filter_map(|&at| self.nodes.get(at))
                .filter_map(|child| self.layout(child.id, below, wanted))
                .map(|child| Value::Variant(Box::new(child)))
                .collect()
        };
        Some(Value::Struct(vec![
            Value::I32(node.id),
            properties(node, wanted),
            Value::Array(Signature::fixed("v"), children),
        ]))
    }

    /// The caller's id of item `id` when it is an enabled action.
    fn clicked(&self, id: i32) -> Option<u32> {
        match self.node(id)?.kind {
            Kind::Action {
                id, enabled: true, ..
            } => Some(id),
            _ => None,
        }
    }
}

/// The next generated id (submenus and separators). At most `MAX_MENU_ITEMS` are made, so it stays far below
/// `i32::MAX`.
fn generated(next: &mut i32) -> i32 {
    let id = *next;
    *next = next.saturating_add(1);
    id
}

/// A label as dbusmenu shows it as given: `_` marks a mnemonic there, so a literal one is doubled.
fn escape_label(label: &str) -> String {
    label.replace('_', "__")
}

/// The item property names this menu serves.
const ITEM_PROPERTIES: [&str; 4] = ["label", "enabled", "children-display", "type"];

/// Which item properties a call asks for (bit `i`: `ITEM_PROPERTIES[i]`). It is made once per call from the
/// call's `propertyNames`, so filtering costs one pass over the names however long the list and however many
/// items it is applied to; duplicate and unknown names change nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wanted(u8);

impl Wanted {
    /// Every property (an empty `propertyNames`).
    const ALL: Self = Self(u8::MAX);

    /// From a `propertyNames` argument (`as`); `None` when it is not one.
    fn from_names(v: &Value) -> Option<Self> {
        let Value::Array(_, names) = v else {
            return None;
        };
        if names.is_empty() {
            return Some(Self::ALL);
        }
        let mut bits = 0;
        for name in names {
            let Value::Str(name) = name else {
                return None;
            };
            bits |= Self::bit(name);
        }
        Some(Self(bits))
    }

    /// Only the property `name`.
    fn one(name: &str) -> Self {
        Self(Self::bit(name))
    }

    fn bit(name: &str) -> u8 {
        ITEM_PROPERTIES
            .iter()
            .position(|p| *p == name)
            .map_or(0, |i| 1 << i)
    }

    fn has(self, name: &str) -> bool {
        self.0 & Self::bit(name) != 0
    }
}

/// Item `node`'s properties that `wanted` asks for.
fn properties(node: &Node, wanted: Wanted) -> Value {
    let all: Vec<(&str, Value)> = match &node.kind {
        Kind::Root => vec![("children-display", Value::Str("submenu".into()))],
        Kind::Action { label, enabled, .. } => vec![
            ("label", Value::Str(escape_label(label))),
            ("enabled", Value::Bool(*enabled)),
        ],
        Kind::Submenu { label } => vec![
            ("label", Value::Str(escape_label(label))),
            ("children-display", Value::Str("submenu".into())),
        ],
        Kind::Separator => vec![("type", Value::Str("separator".into()))],
    };
    Value::Dict(
        Signature::fixed("s"),
        Signature::fixed("v"),
        all.into_iter()
            .filter(|(name, _)| wanted.has(name))
            .map(|(name, v)| (Value::Str(name.to_owned()), Value::Variant(Box::new(v))))
            .collect(),
    )
}

/// The ids of an `ai` argument.
fn id_list(v: &Value) -> Option<Vec<i32>> {
    let Value::Array(_, items) = v else {
        return None;
    };
    items
        .iter()
        .map(|v| match v {
            Value::I32(i) => Some(*i),
            _ => None,
        })
        .collect()
}

fn ids_value(ids: Vec<i32>) -> Value {
    Value::Array(
        Signature::fixed("i"),
        ids.into_iter().map(Value::I32).collect(),
    )
}

fn invalid_args(expected: &str) -> Reply {
    Reply::Error(
        error_name::INVALID_ARGS.to_owned(),
        format!("expected arguments `{expected}`"),
    )
}

fn unknown_id(id: i32) -> Reply {
    Reply::Error(
        error_name::INVALID_ARGS.to_owned(),
        format!("no menu item {id}"),
    )
}

/// The `/MenuBar` object's state: the menu, its revision and the interface's properties.
#[derive(Debug, Clone)]
pub(crate) struct MenuBar {
    items: Vec<MenuItem>,
    menu: Menu,
    revision: u32,
    props: Properties,
}

impl MenuBar {
    /// A menu bar at revision 1.
    pub(crate) fn new(items: Vec<MenuItem>, menu: Menu) -> Self {
        let mut props = Properties::new();
        props.set(DBUSMENU_INTERFACE, "Version", Value::U32(DBUSMENU_VERSION));
        props.set(
            DBUSMENU_INTERFACE,
            "TextDirection",
            Value::Str("ltr".into()),
        );
        props.set(DBUSMENU_INTERFACE, "Status", Value::Str("normal".into()));
        props.set(
            DBUSMENU_INTERFACE,
            "IconThemePath",
            Value::Array(Signature::fixed("s"), Vec::new()),
        );
        Self {
            items,
            menu,
            revision: 1,
            props,
        }
    }

    /// Replaces the menu (`menu` built from `items`). Returns the new revision when the menu changed.
    pub(crate) fn replace(&mut self, items: Vec<MenuItem>, menu: Menu) -> Option<u32> {
        if items == self.items {
            return None;
        }
        self.items = items;
        self.menu = menu;
        self.revision = self.revision.wrapping_add(1).max(1);
        Some(self.revision)
    }

    /// Answers a call to `/MenuBar`; the caller ids of clicked, enabled actions are pushed to `clicks`.
    pub(crate) fn answer(&self, msg: &Message, clicks: &mut Vec<u32>) -> Reply {
        if msg.interface.as_deref() == Some(INTROSPECTABLE_INTERFACE)
            && msg.member.as_deref() == Some("Introspect")
        {
            return introspect::reply(MENU_XML);
        }
        if let Some(reply) = self.props.answer(msg) {
            return reply;
        }
        if msg
            .interface
            .as_deref()
            .is_some_and(|i| i != DBUSMENU_INTERFACE)
        {
            return Reply::unknown_method(msg);
        }
        let body = msg.body.as_slice();
        match msg.member.as_deref() {
            Some("GetLayout") => self.get_layout(body),
            Some("GetGroupProperties") => self.get_group_properties(body),
            Some("GetProperty") => self.get_property(body),
            Some("Event") => match body {
                [Value::I32(id), Value::Str(event), _, Value::U32(_)] => {
                    if self.event(*id, event, clicks, &mut 0) {
                        Reply::empty()
                    } else {
                        unknown_id(*id)
                    }
                }
                _ => invalid_args("isvu"),
            },
            Some("EventGroup") => self.event_group(body, clicks),
            Some("AboutToShow") => match body {
                [Value::I32(id)] if self.menu.node(*id).is_some() => {
                    Reply::Ok(Signature::fixed("b"), vec![Value::Bool(false)])
                }
                [Value::I32(id)] => unknown_id(*id),
                _ => invalid_args("i"),
            },
            Some("AboutToShowGroup") => match body {
                [ids] => match id_list(ids) {
                    Some(ids) => {
                        let errors = ids
                            .into_iter()
                            .filter(|id| self.menu.node(*id).is_none())
                            .collect();
                        Reply::Ok(
                            Signature::fixed("aiai"),
                            vec![ids_value(Vec::new()), ids_value(errors)],
                        )
                    }
                    None => invalid_args("ai"),
                },
                _ => invalid_args("ai"),
            },
            _ => Reply::unknown_method(msg),
        }
    }

    fn get_layout(&self, body: &[Value]) -> Reply {
        let [Value::I32(parent), Value::I32(depth), names] = body else {
            return invalid_args("iias");
        };
        let Some(wanted) = Wanted::from_names(names) else {
            return invalid_args("iias");
        };
        match self.menu.layout(*parent, *depth, wanted) {
            Some(layout) => Reply::Ok(
                Signature::fixed("u(ia{sv}av)"),
                vec![Value::U32(self.revision), layout],
            ),
            None => unknown_id(*parent),
        }
    }

    fn get_group_properties(&self, body: &[Value]) -> Reply {
        let [ids, names] = body else {
            return invalid_args("aias");
        };
        let (Some(ids), Some(wanted)) = (id_list(ids), Wanted::from_names(names)) else {
            return invalid_args("aias");
        };
        // An empty list asks for every item. Otherwise each known id is answered once, however often it is
        // listed: at most one entry per menu item.
        let nodes: Vec<&Node> = if ids.is_empty() {
            self.menu.nodes.iter().collect()
        } else {
            let mut seen = HashSet::new();
            ids.iter()
                .filter_map(|id| self.menu.node(*id))
                .filter(|node| seen.insert(node.id))
                .collect()
        };
        let entries = nodes
            .into_iter()
            .map(|node| Value::Struct(vec![Value::I32(node.id), properties(node, wanted)]))
            .collect();
        Reply::Ok(
            Signature::fixed("a(ia{sv})"),
            vec![Value::Array(Signature::fixed("(ia{sv})"), entries)],
        )
    }

    fn get_property(&self, body: &[Value]) -> Reply {
        let [Value::I32(id), Value::Str(name)] = body else {
            return invalid_args("is");
        };
        let Some(node) = self.menu.node(*id) else {
            return unknown_id(*id);
        };
        match properties(node, Wanted::one(name)) {
            Value::Dict(_, _, mut entries) if !entries.is_empty() => {
                let (_, value) = entries.swap_remove(0);
                Reply::Ok(Signature::fixed("v"), vec![value])
            }
            _ => Reply::Error(
                error_name::INVALID_ARGS.to_owned(),
                format!("menu item {id} has no property {name}"),
            ),
        }
    }

    /// One event; returns whether the item exists. A `clicked` on an enabled action is pushed to `clicks`,
    /// unless `clicks` already holds [`MAX_CLICKS_PER_CALL`]; then it is counted in `ignored`.
    fn event(&self, id: i32, event: &str, clicks: &mut Vec<u32>, ignored: &mut usize) -> bool {
        if self.menu.node(id).is_none() {
            return false;
        }
        if event == "clicked"
            && let Some(action) = self.menu.clicked(id)
        {
            if clicks.len() < MAX_CLICKS_PER_CALL {
                clicks.push(action);
            } else {
                *ignored += 1;
            }
        }
        true
    }

    fn event_group(&self, body: &[Value], clicks: &mut Vec<u32>) -> Reply {
        let [Value::Array(_, events)] = body else {
            return invalid_args("a(isvu)");
        };
        let mut errors = Vec::new();
        let mut ignored = 0;
        for event in events {
            let Value::Struct(fields) = event else {
                return invalid_args("a(isvu)");
            };
            let [Value::I32(id), Value::Str(kind), _, Value::U32(_)] = fields.as_slice() else {
                return invalid_args("a(isvu)");
            };
            if !self.event(*id, kind, clicks, &mut ignored) {
                errors.push(*id);
            }
        }
        if ignored > 0 {
            tracing::warn!(
                ignored,
                "a menu EventGroup listed more clicks than one call reports; ignoring the rest"
            );
        }
        Reply::Ok(Signature::fixed("ai"), vec![ids_value(errors)])
    }
}

/// `/MenuBar`'s introspection document.
pub(crate) const MENU_XML: &str = introspection!(
    " <interface name=\"com.canonical.dbusmenu\">\n",
    "  <property name=\"Version\" type=\"u\" access=\"read\"/>\n",
    "  <property name=\"TextDirection\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"Status\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"IconThemePath\" type=\"as\" access=\"read\"/>\n",
    "  <method name=\"GetLayout\">\n",
    "   <arg name=\"parentId\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"recursionDepth\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"propertyNames\" type=\"as\" direction=\"in\"/>\n",
    "   <arg name=\"revision\" type=\"u\" direction=\"out\"/>\n",
    "   <arg name=\"layout\" type=\"(ia{sv}av)\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <method name=\"GetGroupProperties\">\n",
    "   <arg name=\"ids\" type=\"ai\" direction=\"in\"/>\n",
    "   <arg name=\"propertyNames\" type=\"as\" direction=\"in\"/>\n",
    "   <arg name=\"properties\" type=\"a(ia{sv})\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <method name=\"GetProperty\">\n",
    "   <arg name=\"id\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"name\" type=\"s\" direction=\"in\"/>\n",
    "   <arg name=\"value\" type=\"v\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <method name=\"Event\">\n",
    "   <arg name=\"id\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"eventId\" type=\"s\" direction=\"in\"/>\n",
    "   <arg name=\"data\" type=\"v\" direction=\"in\"/>\n",
    "   <arg name=\"timestamp\" type=\"u\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <method name=\"EventGroup\">\n",
    "   <arg name=\"events\" type=\"a(isvu)\" direction=\"in\"/>\n",
    "   <arg name=\"idErrors\" type=\"ai\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <method name=\"AboutToShow\">\n",
    "   <arg name=\"id\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"needUpdate\" type=\"b\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <method name=\"AboutToShowGroup\">\n",
    "   <arg name=\"ids\" type=\"ai\" direction=\"in\"/>\n",
    "   <arg name=\"updatesNeeded\" type=\"ai\" direction=\"out\"/>\n",
    "   <arg name=\"idErrors\" type=\"ai\" direction=\"out\"/>\n",
    "  </method>\n",
    "  <signal name=\"LayoutUpdated\">\n",
    "   <arg name=\"revision\" type=\"u\"/>\n",
    "   <arg name=\"parent\" type=\"i\"/>\n",
    "  </signal>\n",
    " </interface>\n",
);

#[cfg(test)]
mod tests;
