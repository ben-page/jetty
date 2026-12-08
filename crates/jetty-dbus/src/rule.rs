//! Signal match rules: the string the bus's `AddMatch` takes, and the same test applied locally.

use crate::{Message, MessageType, Value};

/// The bus's own name, which it also uses as the sender of the signals it emits.
pub(crate) const BUS_NAME: &str = "org.freedesktop.DBus";

/// Which signals a subscription wants ([`Connection::signals`](crate::Connection::signals)). Every field left
/// `None` matches anything; the rule always has `type='signal'`.
///
/// The connection sends the rule to the bus (`AddMatch`) and also applies it locally, because the bus delivers a
/// signal once if it matches *any* of the connection's rules, and delivers a signal addressed to the connection
/// (a destination) whatever its rules say. A signal carries its sender's unique name, so locally a `sender` that
/// is a unique name (`:1.42`) or the bus itself (`org.freedesktop.DBus`) is compared directly, and a well-known
/// name (`org.freedesktop.Notifications`) is compared against its current owner, which the connection resolves
/// (`GetNameOwner`) and tracks (`NameOwnerChanged`). While a well-known name has no known owner, the rule
/// matches nothing.
///
/// ```
/// use jetty_dbus::MatchRule;
/// let rule = MatchRule::new().interface("org.freedesktop.Notifications").member("ActionInvoked");
/// assert_eq!(
///     rule.to_rule_string(),
///     "type='signal',interface='org.freedesktop.Notifications',member='ActionInvoked'"
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MatchRule {
    /// The sender's bus name.
    pub sender: Option<String>,
    /// The object path the signal comes from.
    pub path: Option<String>,
    /// The signal's interface.
    pub interface: Option<String>,
    /// The signal's name.
    pub member: Option<String>,
    /// The first body argument, which must be a string equal to this (as `NameOwnerChanged`'s name).
    pub arg0: Option<String>,
}

impl MatchRule {
    /// A rule matching every signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Only signals from `sender`.
    #[must_use]
    pub fn sender(mut self, sender: &str) -> Self {
        self.sender = Some(sender.to_owned());
        self
    }

    /// Only signals from the object at `path`.
    #[must_use]
    pub fn path(mut self, path: &str) -> Self {
        self.path = Some(path.to_owned());
        self
    }

    /// Only signals of `interface`.
    #[must_use]
    pub fn interface(mut self, interface: &str) -> Self {
        self.interface = Some(interface.to_owned());
        self
    }

    /// Only signals named `member`.
    #[must_use]
    pub fn member(mut self, member: &str) -> Self {
        self.member = Some(member.to_owned());
        self
    }

    /// Only signals whose first argument is the string `arg0`.
    #[must_use]
    pub fn arg0(mut self, arg0: &str) -> Self {
        self.arg0 = Some(arg0.to_owned());
        self
    }

    /// The rule as `AddMatch` takes it: `type='signal'` then each set field, values quoted, an apostrophe written
    /// `'\''` as the specification requires.
    pub fn to_rule_string(&self) -> String {
        let mut out = String::from("type='signal'");
        let fields = [
            ("sender", &self.sender),
            ("path", &self.path),
            ("interface", &self.interface),
            ("member", &self.member),
            ("arg0", &self.arg0),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                out.push(',');
                out.push_str(key);
                out.push_str("='");
                out.push_str(&value.replace('\'', r"'\''"));
                out.push('\'');
            }
        }
        out
    }

    /// The rule's sender when it is a well-known name, which only its current owner may use.
    pub(crate) fn well_known_sender(&self) -> Option<&str> {
        self.sender
            .as_deref()
            .filter(|s| !s.starts_with(':') && *s != BUS_NAME)
    }

    /// Whether `msg` is a signal this rule matches. For a well-known `sender`, `owner` is that name's current
    /// owner (`None`: unknown, so nothing matches); otherwise it is unused.
    pub(crate) fn matches(&self, msg: &Message, owner: Option<&str>) -> bool {
        let field = |want: &Option<String>, got: &Option<String>| {
            want.as_ref().is_none_or(|w| got.as_ref() == Some(w))
        };
        let sender_ok = if self.well_known_sender().is_some() {
            owner.is_some() && msg.sender.as_deref() == owner
        } else {
            field(&self.sender, &msg.sender)
        };
        msg.kind == MessageType::Signal
            && sender_ok
            && field(&self.path, &msg.path)
            && field(&self.interface, &msg.interface)
            && field(&self.member, &msg.member)
            && self
                .arg0
                .as_ref()
                .is_none_or(|a| matches!(msg.body.first(), Some(Value::Str(s)) if s == a))
    }
}

/// The rule for `name`'s `NameOwnerChanged` signals from the bus.
pub(crate) fn owner_rule(name: &str) -> MatchRule {
    MatchRule::new()
        .sender(BUS_NAME)
        .path("/org/freedesktop/DBus")
        .interface(BUS_NAME)
        .member("NameOwnerChanged")
        .arg0(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Signature;

    fn signal(sender: &str, member: &str, arg0: &str) -> Message {
        let mut m = Message::signal("/a", "org.example.I", member);
        m.sender = Some(sender.to_owned());
        m.signature = Signature::parse("s").unwrap();
        m.body = vec![Value::Str(arg0.to_owned())];
        m
    }

    #[test]
    fn empty_rule_matches_every_signal_and_nothing_else() {
        assert_eq!(MatchRule::new().to_rule_string(), "type='signal'");
        assert!(MatchRule::new().matches(&signal(":1.1", "M", "x"), None));
        let mut call = Message::method_call("/a", "M");
        call.sender = Some(":1.1".into());
        assert!(!MatchRule::new().matches(&call, None));
    }

    #[test]
    fn every_field_is_quoted_and_escaped() {
        let rule = MatchRule::new()
            .sender(":1.7")
            .path("/a")
            .interface("org.example.I")
            .member("M")
            .arg0("a'b");
        assert_eq!(
            rule.to_rule_string(),
            "type='signal',sender=':1.7',path='/a',interface='org.example.I',member='M',arg0='a'\\''b'"
        );
    }

    #[test]
    fn sender_is_compared_directly_or_against_the_owner() {
        let unique = MatchRule::new().sender(":1.1");
        assert!(unique.matches(&signal(":1.1", "M", "x"), None));
        assert!(!unique.matches(&signal(":1.2", "M", "x"), None));
        let bus = MatchRule::new().sender(BUS_NAME);
        assert!(!bus.matches(&signal(":1.2", "M", "x"), None));
        assert_eq!(bus.well_known_sender(), None);
        // A well-known name: only its current owner, and nothing while the owner is unknown.
        let rule = MatchRule::new().sender("org.example.Svc");
        assert_eq!(rule.well_known_sender(), Some("org.example.Svc"));
        assert!(rule.matches(&signal(":1.2", "M", "x"), Some(":1.2")));
        assert!(!rule.matches(&signal(":1.3", "M", "x"), Some(":1.2")));
        assert!(!rule.matches(&signal(":1.2", "M", "x"), None));
    }

    #[test]
    fn arg0_needs_a_string_first_argument() {
        let rule = MatchRule::new().arg0("x");
        assert!(rule.matches(&signal(":1.1", "M", "x"), None));
        assert!(!rule.matches(&signal(":1.1", "M", "y"), None));
        let mut m = signal(":1.1", "M", "x");
        m.body = vec![Value::U32(1)];
        assert!(!rule.matches(&m, None));
        m.body.clear();
        assert!(!rule.matches(&m, None));
    }
}
