//! Tracking the owner of a well-known name that a subscription's rule names as its sender.

use std::sync::PoisonError;

use super::shared::{OwnerWatch, WatchPhase, lock};
use super::{BUS_CALL_TIMEOUT, Connection, bus_method};
use crate::rule::owner_rule;
use crate::{DbusError, Value};

/// The bus's error for `GetNameOwner` on a name nobody owns.
const NAME_HAS_NO_OWNER: &str = "org.freedesktop.DBus.Error.NameHasNoOwner";

impl Connection {
    /// Takes a reference to `name`'s owner watch and returns once the watch is set up, so a subscription that
    /// names `name` as its sender matches its owner's signals from the start.
    ///
    /// The subscriber that finds the watch idle sets it up: it adds the bus rule for `name`'s
    /// `NameOwnerChanged` signals, then asks `GetNameOwner` (in that order, so no change is missed); a change the
    /// reader applies before the reply arrives wins over the reply. Subscribers that join meanwhile wait. When
    /// the set-up fails, its subscriber releases its reference and returns the error, and a waiting subscriber
    /// takes over and tries again; so no subscription is ever left behind a watch that will never resolve.
    pub(super) fn watch_owner(&self, name: &str) -> Result<(), DbusError> {
        let shared = self.shared();
        {
            let mut state = lock(&shared.state);
            if state.closed {
                return Err(DbusError::Disconnected);
            }
            state
                .owners
                .entry(name.to_owned())
                .or_insert_with(OwnerWatch::new)
                .refs += 1;
            // A joiner is a state change for anything waiting on the watch.
            shared.owner_settled.notify_all();
            loop {
                let phase = match state.owners.get(name) {
                    _ if state.closed => None,
                    Some(watch) => Some(watch.phase),
                    // Unreachable while this reference is held; treat it as the end of the connection.
                    None => None,
                };
                match phase {
                    Some(WatchPhase::Watching) => return Ok(()),
                    Some(WatchPhase::InFlight) => {
                        state = shared
                            .owner_settled
                            .wait(state)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    Some(WatchPhase::Idle) => {
                        if let Some(watch) = state.owners.get_mut(name) {
                            watch.phase = WatchPhase::InFlight;
                        }
                        break;
                    }
                    None => {
                        drop(state);
                        shared.release_owner_watch(name);
                        return Err(DbusError::Disconnected);
                    }
                }
            }
        }
        let result = self.resolve_owner(name);
        if let Some(watch) = lock(&shared.state).owners.get_mut(name) {
            match &result {
                Ok(owner) => {
                    watch.phase = WatchPhase::Watching;
                    if !watch.resolved {
                        watch.owner.clone_from(owner);
                        watch.resolved = true;
                    }
                }
                Err(_) => watch.phase = WatchPhase::Idle,
            }
        }
        shared.owner_settled.notify_all();
        result
            .map(|_| ())
            .inspect_err(|_| shared.release_owner_watch(name))
    }

    /// Adds the bus rule for `name`'s owner changes, then asks who owns it now (`None`: nobody).
    fn resolve_owner(&self, name: &str) -> Result<Option<String>, DbusError> {
        let owner = self
            .call(
                bus_method(
                    "AddMatch",
                    vec![Value::Str(owner_rule(name).to_rule_string())],
                ),
                BUS_CALL_TIMEOUT,
            )
            .and_then(|_| {
                self.call(
                    bus_method("GetNameOwner", vec![Value::Str(name.to_owned())]),
                    BUS_CALL_TIMEOUT,
                )
            });
        match owner {
            Ok(reply) => Ok(match reply.body.first() {
                Some(Value::Str(owner)) => Some(owner.clone()),
                _ => None,
            }),
            Err(DbusError::Remote { name: error, .. }) if error == NAME_HAS_NO_OWNER => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
#[cfg(feature = "testing")]
mod tests {
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use crossbeam_channel::unbounded;

    use super::super::shared::Delivery;
    use super::*;
    use crate::rule::BUS_NAME;
    use crate::testing::{accept_sasl, read_message};
    use crate::{MatchRule, Message, Signature};

    const WAIT: Duration = Duration::from_secs(5);
    const NAME: &str = "org.example.Svc";

    /// The bus end of a connection, driven by the test: it answers only what the test tells it to.
    struct ScriptedBus {
        reader: BufReader<UnixStream>,
        writer: Arc<Mutex<UnixStream>>,
        serial: Arc<AtomicU32>,
    }

    /// Writes `msg` as the bus would deliver it: from the bus itself unless it names another sender.
    fn write(writer: &Mutex<UnixStream>, serial: &AtomicU32, mut msg: Message) {
        msg.sender.get_or_insert_with(|| BUS_NAME.to_owned());
        msg.serial = serial.fetch_add(1, Ordering::Relaxed);
        let bytes = msg.encode().unwrap();
        writer.lock().unwrap().write_all(&bytes).unwrap();
    }

    fn reply(writer: &Mutex<UnixStream>, serial: &AtomicU32, call: &Message, body: Vec<Value>) {
        let mut m = Message::method_return(call.serial);
        m.destination.clone_from(&call.sender);
        m.signature = Signature::parse(match body.first() {
            Some(Value::Str(_)) => "s",
            _ => "",
        })
        .unwrap();
        m.body = body;
        write(writer, serial, m);
    }

    /// A connection over a socket pair whose other end the test drives: SASL and `Hello` are answered, then
    /// nothing until the test says so.
    fn scripted() -> (Connection, ScriptedBus) {
        let (client, server) = UnixStream::pair().unwrap();
        let handshake = thread::spawn(move || {
            let writer = Arc::new(Mutex::new(server.try_clone().unwrap()));
            let mut reader = BufReader::new(server);
            assert!(accept_sasl(&mut reader, &writer));
            let hello = read_message(&mut reader).unwrap();
            let serial = Arc::new(AtomicU32::new(1));
            let mut hello_reply = hello.clone();
            hello_reply.sender = Some(":1.1".into());
            reply(
                &writer,
                &serial,
                &hello_reply,
                vec![Value::Str(":1.1".into())],
            );
            ScriptedBus {
                reader,
                writer,
                serial,
            }
        });
        let c = Connection::over(client, 1000).unwrap();
        (c, handshake.join().unwrap())
    }

    fn is_owner_add_match(m: &Message) -> bool {
        m.member.as_deref() == Some("AddMatch")
            && matches!(m.body.first(), Some(Value::Str(r)) if r.contains("NameOwnerChanged"))
    }

    #[test]
    fn a_subscriber_that_joins_a_failing_owner_watch_still_gets_its_signals() {
        let (c, mut bus) = scripted();
        // A: the first subscription naming the well-known sender starts the owner watch...
        let (results_tx, results) = unbounded();
        let first = {
            let (c, tx) = (c.clone(), results_tx.clone());
            thread::spawn(move || {
                let r = c.signals(MatchRule::new().sender(NAME).member("A"));
                tx.send(("A", r.map(|_| ()))).unwrap();
            })
        };
        // ...whose first bus call the test holds unanswered.
        let held = read_message(&mut bus.reader).unwrap();
        assert!(is_owner_add_match(&held), "{held:?}");
        // B joins the watch while A's calls are in flight.
        let (b_tx, b_rx) = unbounded();
        let second = {
            let c = c.clone();
            thread::spawn(move || {
                b_tx.send(c.signals(MatchRule::new().sender(NAME).member("B")))
                    .unwrap();
            })
        };
        let (state, waited) = c
            .shared()
            .owner_settled
            .wait_timeout_while(lock(&c.shared().state), WAIT, |s| {
                s.owners.get(NAME).is_none_or(|w| w.refs < 2)
            })
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!waited.timed_out(), "B never joined the watch");
        drop(state);
        // A's watch fails.
        let mut failed = Message::error(held.serial, "org.freedesktop.DBus.Error.Failed");
        failed.signature = Signature::parse("s").unwrap();
        failed.body = vec![Value::Str("no".into())];
        write(&bus.writer, &bus.serial, failed);
        // From here the bus answers everything: the owner is :1.9.
        let (writer, serial) = (Arc::clone(&bus.writer), Arc::clone(&bus.serial));
        thread::spawn(move || {
            while let Some(mut m) = read_message(&mut bus.reader) {
                m.sender = Some(":1.1".into());
                match m.member.as_deref() {
                    Some("GetNameOwner") => {
                        reply(
                            &bus.writer,
                            &bus.serial,
                            &m,
                            vec![Value::Str(":1.9".into())],
                        );
                    }
                    _ if !m.no_reply => reply(&bus.writer, &bus.serial, &m, vec![]),
                    _ => {}
                }
            }
        });
        let (who, a) = results.recv_timeout(WAIT).unwrap();
        assert_eq!(who, "A");
        assert!(a.is_err(), "A's watch failed");
        let b = b_rx.recv_timeout(WAIT).unwrap().expect("B subscribed");
        first.join().unwrap();
        second.join().unwrap();
        // The owner's signal reaches B: its subscription was not left matching nothing.
        let mut signal = Message::signal("/x", "org.example.I", "B");
        signal.destination = Some(":1.1".into());
        signal.sender = Some(":1.9".into());
        write(&writer, &serial, signal);
        let got = b.recv_timeout(WAIT).expect("the owner's signal reaches B");
        assert_eq!(got.sender.as_deref(), Some(":1.9"));
    }

    /// The bus's `NameOwnerChanged` for [`NAME`] from `old` to `new`.
    fn owner_changed(bus: &ScriptedBus, old: &str, new: &str) {
        let mut m = Message::signal("/org/freedesktop/DBus", BUS_NAME, "NameOwnerChanged");
        m.signature = Signature::parse("sss").unwrap();
        m.body = [NAME, old, new]
            .into_iter()
            .map(|s| Value::Str(s.into()))
            .collect();
        write(&bus.writer, &bus.serial, m);
    }

    /// Reads the client's next call, which must be `member`, and returns it with the client's name as its sender.
    fn next_call(bus: &mut ScriptedBus, member: &str) -> Message {
        let mut m = read_message(&mut bus.reader).unwrap();
        assert_eq!(m.member.as_deref(), Some(member), "{m:?}");
        m.sender = Some(":1.1".into());
        m
    }

    #[test]
    fn the_owner_noted_at_registration_and_the_changes_after_it_leave_none_out_and_repeat_none() {
        let (c, mut bus) = scripted();
        // A subscription naming NAME as its sender watches its owner: `:1.5`.
        let first = {
            let c = c.clone();
            thread::spawn(move || {
                c.signals(MatchRule::new().sender(NAME).member("A"))
                    .map(|_| ())
            })
        };
        let m = next_call(&mut bus, "AddMatch");
        reply(&bus.writer, &bus.serial, &m, vec![]);
        let m = next_call(&mut bus, "GetNameOwner");
        reply(
            &bus.writer,
            &bus.serial,
            &m,
            vec![Value::Str(":1.5".into())],
        );
        let m = next_call(&mut bus, "AddMatch");
        reply(&bus.writer, &bus.serial, &m, vec![]);
        first.join().unwrap().unwrap();
        // An observer of the owner changes, so the test knows when the reader has applied one.
        let observer = {
            let c = c.clone();
            thread::spawn(move || c.signals(MatchRule::new().member("NameOwnerChanged")))
        };
        let m = next_call(&mut bus, "AddMatch");
        reply(&bus.writer, &bus.serial, &m, vec![]);
        let seen_changes = observer.join().unwrap().unwrap();
        // A change applied before the registration: it is in the answer, and never reaches the sink.
        owner_changed(&bus, ":1.5", ":1.6");
        seen_changes.recv_timeout(WAIT).unwrap();
        let (sink_tx, changes) = unbounded();
        let noting = {
            let c = c.clone();
            thread::spawn(move || {
                c.subscribe_noting(
                    owner_rule(NAME),
                    Box::new(move |m: &Message| {
                        if let [_, _, Value::Str(new)] = m.body.as_slice() {
                            sink_tx.send(new.clone()).unwrap();
                        }
                        Delivery::Delivered
                    }),
                    Some(NAME),
                )
            })
        };
        // The subscription is registered before its `AddMatch` goes out. A change while that call is held reaches
        // the sink, and is not in the answer.
        let add = next_call(&mut bus, "AddMatch");
        owner_changed(&bus, ":1.6", ":1.7");
        reply(&bus.writer, &bus.serial, &add, vec![]);
        assert_eq!(noting.join().unwrap().unwrap().as_deref(), Some(":1.6"));
        // The reader delivered the change before the reply, so the sink has everything it will get.
        assert_eq!(changes.try_iter().collect::<Vec<_>>(), [":1.7"]);
    }
}
