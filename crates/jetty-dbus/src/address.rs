//! D-Bus server addresses (`unix:path=/run/user/1000/bus;…`), parsed without touching the filesystem.

use std::path::{Path, PathBuf};

use crate::DbusError;

/// One address this client can connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BusAddress {
    /// A unix socket at a filesystem path (`unix:path=…`).
    UnixPath(PathBuf),
    /// A unix socket in the abstract namespace (`unix:abstract=…`), without the leading NUL.
    UnixAbstract(Vec<u8>),
}

/// Parses a `;`-separated list of D-Bus addresses, in order.
///
/// Values are `%`-unescaped. `guid` and other keys are ignored. Transports other than `unix:path` and
/// `unix:abstract` are skipped without reading their keys, so a malformed entry of another transport does not
/// fail the list.
///
/// # Errors
/// [`DbusError::BadAddress`] for malformed text (no `:`, or in a `unix:` entry a key without `=`, a bad `%`
/// escape, both `path` and `abstract`, or an empty one); [`DbusError::NoUsableAddress`] when nothing usable
/// remains.
pub fn parse_addresses(s: &str) -> Result<Vec<BusAddress>, DbusError> {
    let mut found = Vec::new();
    for entry in s.split(';').filter(|e| !e.is_empty()) {
        if let Some(address) = parse_one(entry)? {
            found.push(address);
        }
    }
    if found.is_empty() {
        return Err(DbusError::NoUsableAddress(s.to_owned()));
    }
    Ok(found)
}

/// One address: `None` when its transport is not one this client speaks.
fn parse_one(entry: &str) -> Result<Option<BusAddress>, DbusError> {
    let bad = |reason| DbusError::BadAddress {
        address: entry.to_owned(),
        reason,
    };
    let (transport, pairs) = entry
        .split_once(':')
        .ok_or_else(|| bad("no `:` after the transport"))?;
    // Another transport's keys and escapes are its own business: skip it before reading them.
    if transport != "unix" {
        tracing::debug!(
            transport,
            "skipping a bus address with an unsupported transport"
        );
        return Ok(None);
    }
    let mut path = None;
    let mut abstract_name = None;
    for pair in pairs.split(',').filter(|p| !p.is_empty()) {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| bad("a key without `=`"))?;
        let value = unescape(value).ok_or_else(|| bad("a bad `%` escape"))?;
        match key {
            "path" => path = Some(value),
            "abstract" => abstract_name = Some(value),
            _ => {} // guid, tmpdir and other keys this client does not use
        }
    }
    match (path, abstract_name) {
        (Some(_), Some(_)) => Err(bad("both `path` and `abstract`")),
        (Some(p), None) if p.is_empty() => Err(bad("an empty `path`")),
        (None, Some(a)) if a.is_empty() => Err(bad("an empty `abstract`")),
        (Some(p), None) => {
            let p = String::from_utf8(p).map_err(|_| bad("a path that is not UTF-8"))?;
            Ok(Some(BusAddress::UnixPath(PathBuf::from(p))))
        }
        (None, Some(a)) => Ok(Some(BusAddress::UnixAbstract(a))),
        (None, None) => {
            tracing::debug!(
                address = entry,
                "skipping a unix bus address with neither `path` nor `abstract`"
            );
            Ok(None)
        }
    }
}

/// Undoes `%XX` escapes; `None` for a malformed escape.
fn unescape(value: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = hex_digit(bytes.next()?)?;
            let lo = hex_digit(bytes.next()?)?;
            out.push(hi << 4 | lo);
        } else {
            out.push(b);
        }
    }
    Some(out)
}

fn hex_digit(b: u8) -> Option<u8> {
    char::from(b)
        .to_digit(16)
        .and_then(|d| u8::try_from(d).ok())
}

/// The session bus addresses: `DBUS_SESSION_BUS_ADDRESS` (`env`) when set and non-empty, otherwise the default
/// `unix:path=$XDG_RUNTIME_DIR/bus`.
///
/// # Errors
/// What [`parse_addresses`] returns for `env`; [`DbusError::NoSessionBus`] when both are unset.
pub fn session_addresses(
    env: Option<&str>,
    runtime_dir: Option<&Path>,
) -> Result<Vec<BusAddress>, DbusError> {
    match (env.filter(|e| !e.is_empty()), runtime_dir) {
        (Some(e), _) => parse_addresses(e),
        (None, Some(dir)) => Ok(vec![BusAddress::UnixPath(dir.join("bus"))]),
        (None, None) => Err(DbusError::NoSessionBus),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_path_abstract_escapes_and_lists() {
        let got = parse_addresses(
            "unix:path=/run/user/1000/bus,guid=0123456789abcdef0123456789abcdef;\
             unix:abstract=%2Ftmp%2fdbus-x%00y;unix:guid=00,path=/tmp/with%20space",
        )
        .unwrap();
        assert_eq!(
            got,
            vec![
                BusAddress::UnixPath(PathBuf::from("/run/user/1000/bus")),
                BusAddress::UnixAbstract(b"/tmp/dbus-x\0y".to_vec()),
                BusAddress::UnixPath(PathBuf::from("/tmp/with space")),
            ]
        );
        // A trailing `;` is an empty entry, not an error.
        assert_eq!(
            parse_addresses("unix:path=/a;").unwrap(),
            vec![BusAddress::UnixPath("/a".into())]
        );
        for bad in [
            "nocolon",
            "unix:path",
            "unix:path=%zz",
            "unix:path=%4",
            "unix:path=/a,abstract=b",
        ] {
            assert!(
                matches!(parse_addresses(bad), Err(DbusError::BadAddress { .. })),
                "{bad} should be malformed"
            );
        }
    }

    #[test]
    fn skips_other_transports() {
        assert_eq!(
            parse_addresses("tcp:host=localhost,port=4000;unix:path=/a;launchd:env=X").unwrap(),
            vec![BusAddress::UnixPath("/a".into())]
        );
        for none in ["tcp:host=localhost,port=4000", "", "unix:tmpdir=/tmp"] {
            assert!(
                matches!(parse_addresses(none), Err(DbusError::NoUsableAddress(_))),
                "`{none}` has no usable address"
            );
        }
    }

    #[test]
    fn skipped_transports_are_not_unescaped() {
        // A bad escape in an entry this client skips must not fail the whole list.
        assert_eq!(
            parse_addresses("tcp:host=%zz,port=1;unix:path=/a").unwrap(),
            vec![BusAddress::UnixPath("/a".into())]
        );
    }

    #[test]
    fn empty_unix_path_or_abstract_is_refused() {
        for bad in ["unix:path=", "unix:abstract=", "unix:path=,guid=00"] {
            assert!(
                matches!(parse_addresses(bad), Err(DbusError::BadAddress { .. })),
                "`{bad}` should be malformed"
            );
        }
    }

    #[test]
    fn default_is_runtime_dir_bus() {
        let dir = Path::new("/run/user/1000");
        assert_eq!(
            session_addresses(None, Some(dir)).unwrap(),
            vec![BusAddress::UnixPath("/run/user/1000/bus".into())]
        );
        assert_eq!(
            session_addresses(Some(""), Some(dir)).unwrap(),
            vec![BusAddress::UnixPath("/run/user/1000/bus".into())],
            "an empty variable counts as unset"
        );
        assert_eq!(
            session_addresses(Some("unix:abstract=x"), Some(dir)).unwrap(),
            vec![BusAddress::UnixAbstract(b"x".to_vec())],
            "the variable wins over the default"
        );
        assert!(matches!(
            session_addresses(None, None),
            Err(DbusError::NoSessionBus)
        ));
    }
}
