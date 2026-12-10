//! The tray item's two exported objects (`/StatusNotifierItem`, `/MenuBar`), the state they share with
//! [`StatusNotifier`](super::StatusNotifier), and how a [`TrayModel`] and the caller's [`AppIdentity`] become the
//! item's property values.

use std::sync::{Arc, Mutex};

use crossbeam_channel::TrySendError;

use super::{
    ITEM_INTERFACE, ITEM_PATH, MAX_PIXMAP_BYTES, MAX_PIXMAP_SIZE, TrayEvent, TrayModel, lock,
};
use crate::dbusmenu::{MENU_PATH, Menu, MenuBar};
use crate::introspect::{self, INTROSPECTABLE_INTERFACE, introspection};
use crate::token::{Clock, Pairing};
use crate::wire::fits_in_a_reply;
use crate::{
    AppIdentity, DbusError, Message, ObjectHandler, PROPERTIES_INTERFACE, Properties, Reply,
    Signature, Value, error_name,
};

/// A model turned into property values, validated.
pub(super) struct Rendered {
    pub(super) status: &'static str,
    pub(super) tooltip: Value,
    pub(super) icon: Value,
    pub(super) overlay: Value,
    pub(super) menu: Menu,
}

impl Rendered {
    pub(super) fn of(model: &TrayModel, identity: &AppIdentity) -> Result<Self, DbusError> {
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
        let rendered = Self {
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
        };
        // What is accepted must be servable: the largest reply is GetAll's.
        let mut get_all = Message::method_call(ITEM_PATH, "GetAll");
        get_all.interface = Some(PROPERTIES_INTERFACE.to_owned());
        get_all.signature = Signature::fixed("s");
        get_all.body = vec![Value::Str(ITEM_INTERFACE.to_owned())];
        match item_properties(&rendered, identity).answer(&get_all) {
            Some(Reply::Ok(sig, body)) if fits_in_a_reply(&body, &sig) => Ok(rendered),
            _ => Err(DbusError::InvalidValue(
                "the item's properties would not fit in one message",
            )),
        }
    }
}

/// One `(iiay)` pixmap: width, height, then the ARGB32 bytes as given (network byte order).
fn pixmap(size: u32, bytes: &[u8]) -> Result<Value, DbusError> {
    if size == 0 || size > MAX_PIXMAP_SIZE {
        return Err(DbusError::InvalidValue("a pixmap side of 0 or above 128"));
    }
    // At most 128 × 128 × 4: no overflow.
    if bytes.len() != (size * size * 4) as usize {
        return Err(DbusError::InvalidValue(
            "a pixmap whose bytes are not side × side × 4",
        ));
    }
    let px = Value::I32(i32::try_from(size).unwrap_or(i32::MAX));
    Ok(Value::Struct(vec![
        px.clone(),
        px,
        Value::Bytes(bytes.to_vec()),
    ]))
}

fn pixmaps(list: Vec<Value>) -> Value {
    Value::Array(Signature::fixed("(iiay)"), list)
}

/// The item's properties.
pub(super) fn item_properties(r: &Rendered, identity: &AppIdentity) -> Properties {
    let mut p = Properties::new();
    let mut set = |name: &str, v: Value| {
        p.set(ITEM_INTERFACE, name, v);
    };
    set("Category", Value::Str("ApplicationStatus".into()));
    set("Id", Value::Str(identity.item_id.clone()));
    set("Title", Value::Str(identity.item_title.clone()));
    set("Status", Value::Str(r.status.to_owned()));
    set("IconName", Value::Str(identity.tray_icon.clone()));
    set("IconPixmap", r.icon.clone());
    // The attention icon is the normal icon: a host that shows it while the status is NeedsAttention shows
    // the application's icon, not a placeholder. The other specification properties are served empty (#234).
    set("AttentionIconName", Value::Str(identity.tray_icon.clone()));
    set("AttentionIconPixmap", r.icon.clone());
    set("AttentionMovieName", Value::Str(String::new()));
    set("OverlayIconName", Value::Str(String::new()));
    set("IconThemePath", Value::Str(String::new()));
    set("WindowId", Value::I32(0));
    set("OverlayIconPixmap", r.overlay.clone());
    set("ToolTip", r.tooltip.clone());
    set("ItemIsMenu", Value::Bool(false));
    set("Menu", Value::Path(MENU_PATH.into()));
    p
}

impl Item {
    /// Pairs the event with a provided token and sends it, never waiting: a full channel drops it. Returns how
    /// many events were dropped that way, for the caller to report once per call.
    fn report(&mut self, pending: Pending) -> usize {
        let now = (self.clock)();
        let mut dropped = 0;
        for (pending, token) in self.pairing.action((), pending, now) {
            let event = match pending {
                Pending::Activate => TrayEvent::Activated { token },
                Pending::Menu(id) => TrayEvent::Menu { id, token },
            };
            match (self.events)(event) {
                Ok(()) => {}
                Err(TrySendError::Full(())) => dropped += 1,
                Err(TrySendError::Disconnected(())) => {
                    tracing::trace!("nobody receives tray events");
                }
            }
        }
        dropped
    }
}

/// One warning for the events a call dropped because the channel was full.
fn warn_dropped(dropped: usize) {
    if dropped > 0 {
        tracing::warn!(dropped, "the tray event channel is full; dropping events");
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
                warn_dropped(item.report(Pending::Activate));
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
        let dropped = clicks
            .into_iter()
            .map(|id| item.report(Pending::Menu(id)))
            .sum();
        warn_dropped(dropped);
        reply
    }
}

/// Sends one event to the caller's channel, converted to the caller's type, never waiting.
pub(super) type EventSink = Box<dyn Fn(TrayEvent) -> Result<(), TrySendError<()>> + Send>;

/// What the item's objects share with [`StatusNotifier`](super::StatusNotifier).
pub(super) struct Item {
    pub(super) props: Properties,
    pub(super) menu: MenuBar,
    pub(super) pairing: Pairing<(), Pending>,
    pub(super) events: EventSink,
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
    "  <property name=\"AttentionIconName\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"AttentionIconPixmap\" type=\"a(iiay)\" access=\"read\"/>\n",
    "  <property name=\"AttentionMovieName\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"OverlayIconName\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"IconThemePath\" type=\"s\" access=\"read\"/>\n",
    "  <property name=\"WindowId\" type=\"i\" access=\"read\"/>\n",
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
    "  <signal name=\"NewAttentionIcon\"/>\n",
    "  <signal name=\"NewOverlayIcon\"/>\n",
    "  <signal name=\"NewToolTip\"/>\n",
    "  <signal name=\"NewStatus\">\n",
    "   <arg name=\"status\" type=\"s\"/>\n",
    "  </signal>\n",
    " </interface>\n",
);
