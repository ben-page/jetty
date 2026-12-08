//! Static introspection data (`org.freedesktop.DBus.Introspectable.Introspect`) for the objects this crate
//! exports. Some tray hosts introspect an item before they use it.

/// The introspection document of an object with the given interface elements (string literals), followed by the
/// standard interfaces every exported object answers: `Properties` (read-only), `Introspectable` and `Peer`.
macro_rules! introspection {
    ($($interface:literal),* $(,)?) => {
        concat!(
            "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n",
            " \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n",
            "<node>\n",
            $($interface,)*
            " <interface name=\"org.freedesktop.DBus.Properties\">\n",
            "  <method name=\"Get\">\n",
            "   <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
            "   <arg name=\"property_name\" type=\"s\" direction=\"in\"/>\n",
            "   <arg name=\"value\" type=\"v\" direction=\"out\"/>\n",
            "  </method>\n",
            "  <method name=\"GetAll\">\n",
            "   <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
            "   <arg name=\"properties\" type=\"a{sv}\" direction=\"out\"/>\n",
            "  </method>\n",
            "  <method name=\"Set\">\n",
            "   <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
            "   <arg name=\"property_name\" type=\"s\" direction=\"in\"/>\n",
            "   <arg name=\"value\" type=\"v\" direction=\"in\"/>\n",
            "  </method>\n",
            " </interface>\n",
            " <interface name=\"org.freedesktop.DBus.Introspectable\">\n",
            "  <method name=\"Introspect\">\n",
            "   <arg name=\"xml_data\" type=\"s\" direction=\"out\"/>\n",
            "  </method>\n",
            " </interface>\n",
            " <interface name=\"org.freedesktop.DBus.Peer\">\n",
            "  <method name=\"Ping\"/>\n",
            "  <method name=\"GetMachineId\">\n",
            "   <arg name=\"machine_uuid\" type=\"s\" direction=\"out\"/>\n",
            "  </method>\n",
            " </interface>\n",
            "</node>\n",
        )
    };
}

pub(crate) use introspection;

/// The interface `Introspect` belongs to.
pub(crate) const INTROSPECTABLE_INTERFACE: &str = "org.freedesktop.DBus.Introspectable";

/// The reply to `Introspect`: the document `xml`.
pub(crate) fn reply(xml: &'static str) -> crate::Reply {
    crate::Reply::Ok(
        crate::Signature::fixed("s"),
        vec![crate::Value::Str(xml.to_owned())],
    )
}
