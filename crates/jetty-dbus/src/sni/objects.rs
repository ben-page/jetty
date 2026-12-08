//! The tray item's two exported objects (`/StatusNotifierItem`, `/MenuBar`), the state they share with
//! [`StatusNotifier`](super::StatusNotifier), and how a [`TrayModel`] becomes the item's property values.

use std::sync::{Arc, Mutex};

use crossbeam_channel::{Sender, TrySendError};

use super::{
    ICON_NAME, ITEM_INTERFACE, MAX_PIXMAP_BYTES, MAX_PIXMAP_SIZE, TrayEvent, TrayModel, lock,
};
use crate::dbusmenu::{MENU_PATH, Menu, MenuBar};
use crate::introspect::{self, INTROSPECTABLE_INTERFACE, introspection};
use crate::token::{Clock, Pairing};
use crate::{DbusError, Message, ObjectHandler, Properties, Reply, Signature, Value, error_name};

/// A model turned into property values, validated.
pub(super) struct Rendered {
    pub(super) status: &'static str,
    pub(super) tooltip: Value,
    pub(super) icon: Value,
    pub(super) overlay: Value,
    pub(super) menu: Menu,
}

impl Rendered {
    pub(super) fn of(model: &TrayModel) -> Result<Self, DbusError> {
        let total = model.badge.len()
            + model
                .icon_pixmaps
                .iter()
                .map(|(_, bytes)| bytes.len())
                .sum::<usize>();
        if total > MAX_PIXMAP_BYTES {
            return Err(DbusError::InvalidValue(
                "pixmaps of more than 96 KiB together",
            ));
        }
        let icon = model
            .icon_pixmaps
            .iter()
            .map(|(size, bytes)| pixmap(*size, bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let overlay = if model.badge.is_empty() {
            Vec::new()
        } else {
            vec![pixmap(model.badge_size, &model.badge)?]
        };
        Ok(Self {
            status: if model.attention {
                "NeedsAttention"
            } else {
                "Active"
            },
            // (icon name, icon pixmaps, title, description)
            tooltip: Value::Struct(vec![
                Value::Str(String::new()),
                pixmaps(Vec::new()),
                Value::Str(model.tooltip.clone()),
                Value::Str(String::new()),
            ]),
            icon: pixmaps(icon),
            overlay: pixmaps(overlay),
            menu: Menu::build(&model.menu)?,
        })
    }
}

/// One `(iiay)` pixmap: width, height, then the ARGB32 bytes as given (network byte order).
fn pixmap(size: u32, bytes: &[u8]) -> Result<Value, DbusError> {
    if size == 0 || size > MAX_PIXMAP_SIZE {
        return Err(DbusError::InvalidValue("a pixmap side of 0 or above 256"));
    }
    // At most 256 × 256 × 4: no overflow.
    if bytes.len() != (size * size * 4) as usize {
        return Err(DbusError::InvalidValue(
            "a pixmap whose bytes are not side × side × 4",
        ));
    }
    let px = Value::I32(i32::try_from(size).unwrap_or(i32::MAX));
    Ok(Value::Struct(vec![
        px.clone(),
        px,
        Value::Array(
            Signature::fixed("y"),
            bytes.iter().copied().map(Value::Byte).collect(),
        ),
    ]))
}

fn pixmaps(list: Vec<Value>) -> Value {
    Value::Array(Signature::fixed("(iiay)"), list)
}

/// The item's properties.
pub(super) fn item_properties(r: &Rendered) -> Properties {
    let mut p = Properties::new();
    let mut set = |name: &str, v: Value| {
        p.set(ITEM_INTERFACE, name, v);
    };
    set("Category", Value::Str("ApplicationStatus".into()));
    set("Id", Value::Str("jetty".into()));
    set("Title", Value::Str("Jetty".into()));
    set("Status", Value::Str(r.status.to_owned()));
    set("IconName", Value::Str(ICON_NAME.into()));
    set("IconPixmap", r.icon.clone());
    set("OverlayIconPixmap", r.overlay.clone());
    set("ToolTip", r.tooltip.clone());
    set("ItemIsMenu", Value::Bool(false));
    set("Menu", Value::Path(MENU_PATH.into()));
    p
}

impl Item {
    /// Pairs the event with a provided token and sends it, never waiting: a full channel drops it.
    fn report(&mut self, pending: Pending) {
        let now = (self.clock)();
        for (pending, token) in self.pairing.action((), pending, now) {
            let event = match pending {
                Pending::Activate => TrayEvent::Activated { token },
                Pending::Menu(id) => TrayEvent::Menu { id, token },
            };
            match self.events.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    tracing::warn!("the tray event channel is full; dropping an event");
                }
                Err(TrySendError::Disconnected(_)) => {
                    tracing::debug!("nobody receives tray events");
                }
            }
        }
    }
}

/// The `/StatusNotifierItem` object.
pub(super) struct ItemObject(pub(super) Arc<Mutex<Item>>);

impl ObjectHandler for ItemObject {
    fn call(&mut self, msg: &Message) -> Reply {
        if msg.interface.as_deref() == Some(INTROSPECTABLE_INTERFACE)
            && msg.member.as_deref() == Some("Introspect")
        {
            return introspect::reply(ITEM_XML);
        }
        let mut item = lock(&self.0);
        if let Some(reply) = item.props.answer(msg) {
            return reply;
        }
        if msg
            .interface
            .as_deref()
            .is_some_and(|i| i != ITEM_INTERFACE)
        {
            return Reply::unknown_method(msg);
        }
        match msg.member.as_deref() {
            // The click position is not used, so the arguments are not checked.
            Some("Activate") => {
                item.report(Pending::Activate);
                Reply::empty()
            }
            Some("SecondaryActivate" | "ContextMenu" | "Scroll") => Reply::empty(),
            Some("ProvideXdgActivationToken") => match msg.body.as_slice() {
                [Value::Str(token)] => {
                    let now = (item.clock)();
                    // With no grace for events, a token never completes one: it waits for the next.
                    let _ = item.pairing.token((), token, now);
                    Reply::empty()
                }
                _ => Reply::Error(
                    error_name::INVALID_ARGS.to_owned(),
                    "expected arguments `s`".to_owned(),
                ),
            },
            _ => Reply::unknown_method(msg),
        }
    }
}

/// The `/MenuBar` object.
pub(super) struct MenuObject(pub(super) Arc<Mutex<Item>>);

impl ObjectHandler for MenuObject {
    fn call(&mut self, msg: &Message) -> Reply {
        let mut item = lock(&self.0);
        let mut clicks = Vec::new();
        let reply = item.menu.answer(msg, &mut clicks);
        for id in clicks {
            item.report(Pending::Menu(id));
        }
        reply
    }
}

/// What the item's objects share with [`StatusNotifier`](super::StatusNotifier).
pub(super) struct Item {
    pub(super) props: Properties,
    pub(super) menu: MenuBar,
    pub(super) pairing: Pairing<(), Pending>,
    pub(super) events: Sender<TrayEvent>,
    pub(super) clock: Clock,
}

impl std::fmt::Debug for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Item").finish_non_exhaustive()
    }
}

/// An event waiting to be paired with a token.
pub(super) enum Pending {
    Activate,
    Menu(u32),
}

/// `/StatusNotifierItem`'s introspection document.
const ITEM_XML: &str = introspection!(
    " <interface name=\"org.kde.StatusNotifierItem\">\n",
    "  <property name=\"Category\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"Id\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"Title\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"Status\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"IconName\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"IconPixmap\" type=\"a(iiay)\" access=\"read\"/>\n",
    "  <property name=\"OverlayIconPixmap\" type=\"a(iiay)\" access=\"read\"/>\n",
    "  <property name=\"ToolTip\" type=\"(sa(iiay)ss)\" access=\"read\"/>\n",
    "  <property name=\"ItemIsMenu\" type=\"b\" access=\"read\"/>\n",
    "  <property name=\"Menu\" type=\"o\" access=\"read\"/>\n",
    "  <method name=\"Activate\">\n",
    "   <arg name=\"x\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"y\" type=\"i\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <method name=\"SecondaryActivate\">\n",
    "   <arg name=\"x\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"y\" type=\"i\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <method name=\"ContextMenu\">\n",
    "   <arg name=\"x\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"y\" type=\"i\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <method name=\"Scroll\">\n",
    "   <arg name=\"delta\" type=\"i\" direction=\"in\"/>\n",
    "   <arg name=\"orientation\" type=\"s\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <method name=\"ProvideXdgActivationToken\">\n",
    "   <arg name=\"token\" type=\"s\" direction=\"in\"/>\n",
    "  </method>\n",
    "  <signal name=\"NewIcon\"/>\n",
    "  <signal name=\"NewOverlayIcon\"/>\n",
    "  <signal name=\"NewToolTip\"/>\n",
    "  <signal name=\"NewStatus\">\n",
    "   <arg name=\"status\" type=\"s\"/>\n",
    "  </signal>\n",
    " </interface>\n",
);
