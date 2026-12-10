//! Fixed vectors. Every expected byte string is laid out by hand from the D-Bus specification's message format
//! (offsets in the comments), never captured from the encoder.
#![allow(clippy::unwrap_used)]

use jetty_dbus::{DbusError, Message, MessageType, Signature, Value, decode_body, encode_body};

fn sig(s: &str) -> Signature {
    Signature::parse(s).unwrap()
}

fn variant(v: Value) -> Value {
    Value::Variant(Box::new(v))
}

fn encode(values: &[Value], s: &str) -> Result<Vec<u8>, DbusError> {
    let mut out = Vec::new();
    encode_body(values, &sig(s), &mut out).map(|()| out)
}

#[test]
fn hello_method_call_byte_for_byte() {
    let mut m = Message::method_call("/org/freedesktop/DBus", "Hello");
    m.serial = 1;
    m.interface = Some("org.freedesktop.DBus".into());
    m.destination = Some("org.freedesktop.DBus".into());

    let parts: &[&[u8]] = &[
        // 0: little-endian 'l', type 1 (method call), flags 0, protocol version 1
        b"l\x01\x00\x01",
        // 4: body length 0; 8: serial 1
        &[0, 0, 0, 0],
        &[1, 0, 0, 0],
        // 12: header field array length 109, counted from 16 to 125
        &[109, 0, 0, 0],
        // 16: struct (PATH=1, variant signature "o"); 20: length 21; 24..45 the path; 45: NUL
        b"\x01\x01o\x00",
        &[21, 0, 0, 0],
        b"/org/freedesktop/DBus\x00",
        // 46: pad to 48; (INTERFACE=2, "s"); 52: length 20; 56..76; 76: NUL
        &[0, 0],
        b"\x02\x01s\x00",
        &[20, 0, 0, 0],
        b"org.freedesktop.DBus\x00",
        // 77: pad to 80; (MEMBER=3, "s"); 84: length 5; 88..93 "Hello"; 93: NUL
        &[0, 0, 0],
        b"\x03\x01s\x00",
        &[5, 0, 0, 0],
        b"Hello\x00",
        // 94: pad to 96; (DESTINATION=6, "s"); 100: length 20; 104..124; 124: NUL
        &[0, 0],
        b"\x06\x01s\x00",
        &[20, 0, 0, 0],
        b"org.freedesktop.DBus\x00",
        // 125: pad the header to 128; the body is empty
        &[0, 0, 0],
    ];
    let want = parts.concat();
    assert_eq!(want.len(), 128);
    assert_eq!(m.encode().unwrap(), want);
    assert_eq!(Message::decode(&want).unwrap(), (m, 128));
}

#[test]
fn get_capabilities_reply_decodes() {
    let parts: &[&[u8]] = &[
        // 0: 'l', type 2 (method return), flags 1 (NO_REPLY_EXPECTED), version 1
        b"l\x02\x01\x01",
        // 4: body length 28; 8: serial 3; 12: header field array length 45 (16..61)
        &[28, 0, 0, 0],
        &[3, 0, 0, 0],
        &[45, 0, 0, 0],
        // 16: (REPLY_SERIAL=5, "u"); 20: 7
        b"\x05\x01u\x00",
        &[7, 0, 0, 0],
        // 24: (DESTINATION=6, "s"); 28: length 4; 32..36 ":1.5"; 36: NUL
        b"\x06\x01s\x00",
        &[4, 0, 0, 0],
        b":1.5\x00",
        // 37: pad to 40; (SIGNATURE=8, "g"); 44: signature length 2, "as", NUL
        &[0, 0, 0],
        b"\x08\x01g\x00",
        b"\x02as\x00",
        // 48: (SENDER=7, "s"), after SIGNATURE: fields come in any order; 52: length 4; 56..60 ":1.2"; 60: NUL
        b"\x07\x01s\x00",
        &[4, 0, 0, 0],
        b":1.2\x00",
        // 61: pad the header to 64
        &[0, 0, 0],
        // body 0: array byte length 24 (4..28); elements are 4-aligned, so no padding before the first
        &[24, 0, 0, 0],
        // 4: length 4, "body", NUL; 13: pad to 16; 16: length 7, "actions", NUL; ends at 28
        &[4, 0, 0, 0],
        b"body\x00",
        &[0, 0, 0],
        &[7, 0, 0, 0],
        b"actions\x00",
    ];
    let mut bytes = parts.concat();
    assert_eq!(bytes.len(), 92);

    let mut want = Message::method_return(7);
    want.serial = 3;
    want.no_reply = true;
    want.destination = Some(":1.5".into());
    want.sender = Some(":1.2".into());
    want.signature = sig("as");
    want.body = vec![Value::Array(
        sig("s"),
        vec![Value::Str("body".into()), Value::Str("actions".into())],
    )];
    assert_eq!(Message::decode(&bytes).unwrap(), (want.clone(), 92));

    // The start of the next message does not change the answer.
    bytes.extend(b"l\x01\x00\x01");
    assert_eq!(Message::decode(&bytes).unwrap(), (want, 92));
}

/// `NotificationClosed(id 42, reason 2)` from `/org/freedesktop/Notifications`, serial 9, in either byte order.
fn notification_closed_bytes(big_endian: bool) -> Vec<u8> {
    let u = |v: u32| {
        if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let mut b = Vec::new();
    // 0: byte order, type 4 (signal), flags 0, version 1
    b.push(if big_endian { b'B' } else { b'l' });
    b.extend([4, 0, 1]);
    // 4: body length 8; 8: serial 9; 12: header field array length 120 (16..136)
    b.extend(u(8));
    b.extend(u(9));
    b.extend(u(120));
    // 16: (PATH=1, "o"); 20: length 30; 24..54 the path; 54: NUL
    b.extend(b"\x01\x01o\x00");
    b.extend(u(30));
    b.extend(b"/org/freedesktop/Notifications\x00");
    // 55: pad to 56; (INTERFACE=2, "s"); 60: length 29; 64..93; 93: NUL
    b.push(0);
    b.extend(b"\x02\x01s\x00");
    b.extend(u(29));
    b.extend(b"org.freedesktop.Notifications\x00");
    // 94: pad to 96; (MEMBER=3, "s"); 100: length 18; 104..122; 122: NUL
    b.extend([0, 0]);
    b.extend(b"\x03\x01s\x00");
    b.extend(u(18));
    b.extend(b"NotificationClosed\x00");
    // 123: pad to 128; (SIGNATURE=8, "g"); 132: length 2, "uu", NUL; the header ends at 136, already 8-aligned
    b.extend([0; 5]);
    b.extend(b"\x08\x01g\x00");
    b.extend(b"\x02uu\x00");
    // body 136: id 42, reason 2
    b.extend(u(42));
    b.extend(u(2));
    assert_eq!(b.len(), 144);
    b
}

fn notification_closed() -> Message {
    let mut m = Message::signal(
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "NotificationClosed",
    );
    m.serial = 9;
    m.signature = sig("uu");
    m.body = vec![Value::U32(42), Value::U32(2)];
    m
}

#[test]
fn notification_closed_signal_byte_for_byte() {
    let want = notification_closed_bytes(false);
    assert_eq!(notification_closed().encode().unwrap(), want);
    assert_eq!(
        Message::decode(&want).unwrap(),
        (notification_closed(), 144)
    );
}

#[test]
fn big_endian_message_decodes() {
    let bytes = notification_closed_bytes(true);
    assert_eq!(Message::needed(&bytes).unwrap(), Some(144));
    assert_eq!(
        Message::decode(&bytes).unwrap(),
        (notification_closed(), 144)
    );
}

#[test]
fn big_endian_fixed_types_decode() {
    let parts: &[&[u8]] = &[
        &[0x01],                                           // 0: y 1
        &[0x00],                                           // 1: pad to 2
        &[0xFF, 0xFE],                                     // 2: n -2
        &[0x01, 0x02],                                     // 4: q 0x0102
        &[0x00, 0x00],                                     // 6: pad to 8
        &[0, 0, 0, 1],                                     // 8: b true
        &[0xFF, 0xFF, 0xFF, 0xFD],                         // 12: i -3
        &[1, 2, 3, 4, 5, 6, 7, 8],                         // 16: x 0x0102030405060708
        &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE], // 24: t u64::MAX - 1
        &[0x3F, 0xF8, 0, 0, 0, 0, 0, 0],                   // 32: d 1.5
    ];
    let got = decode_body(&parts.concat(), true, &sig("ynqbixtd")).unwrap();
    assert_eq!(
        got,
        vec![
            Value::Byte(1),
            Value::I16(-2),
            Value::U16(0x0102),
            Value::Bool(true),
            Value::I32(-3),
            Value::I64(0x0102_0304_0506_0708),
            Value::U64(u64::MAX - 1),
            Value::F64(1.5),
        ]
    );
}

#[test]
fn struct_with_variant_holding_a_dict_is_aligned() {
    let values = vec![Value::Struct(vec![
        Value::Byte(5),
        variant(Value::Dict(
            sig("s"),
            sig("v"),
            vec![(Value::Str("k".into()), variant(Value::U32(7)))],
        )),
    ])];
    let parts: &[&[u8]] = &[
        // 0: the struct, 8-aligned: byte 5
        &[5],
        // 1: variant signature: length 5, "a{sv}", NUL (1..8)
        b"\x05a{sv}\x00",
        // 8: array byte length 16, counted from the first entry (16..32), not from after the length
        &[16, 0, 0, 0],
        // 12: pad to 16, a dict entry's 8-byte alignment
        &[0, 0, 0, 0],
        // 16: key: length 1, "k", NUL
        &[1, 0, 0, 0],
        b"k\x00",
        // 22: variant signature: length 1, "u", NUL
        b"\x01u\x00",
        // 25: pad to 28; 28: 7; ends at 32
        &[0, 0, 0],
        &[7, 0, 0, 0],
    ];
    let want = parts.concat();
    assert_eq!(encode(&values, "(yv)").unwrap(), want);
    assert_eq!(decode_body(&want, false, &sig("(yv)")).unwrap(), values);
}

#[test]
fn empty_array_still_pads_to_its_element_alignment() {
    let values = vec![Value::Dict(sig("s"), sig("v"), Vec::new())];
    // 0: array byte length 0; 4: pad to 8, where the first entry would start
    let want = [0u8, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(encode(&values, "a{sv}").unwrap(), want);
    assert_eq!(decode_body(&want, false, &sig("a{sv}")).unwrap(), values);
    assert!(matches!(
        decode_body(&want[..4], false, &sig("a{sv}")),
        Err(DbusError::Truncated(_))
    ));
}

#[test]
fn needed_reports_the_total_length() {
    let bytes = notification_closed_bytes(false);
    assert_eq!(Message::needed(&bytes[..15]).unwrap(), None);
    assert_eq!(Message::needed(&bytes[..16]).unwrap(), Some(144));
    assert!(matches!(
        Message::decode(&bytes[..100]),
        Err(DbusError::Truncated(_))
    ));
    assert!(matches!(
        Message::decode(&bytes[..15]),
        Err(DbusError::Truncated(_))
    ));
}

#[test]
fn required_header_fields_are_enforced() {
    let header_err = |m: &Message| matches!(m.encode(), Err(DbusError::BadHeader { .. }));

    let mut m = Message::method_call("/a", "M");
    assert!(header_err(&m), "serial 0");
    m.serial = 1;
    assert!(m.encode().is_ok());
    m.member = None;
    assert!(header_err(&m), "a method call needs MEMBER");
    let mut m = Message::method_call("/a", "M");
    m.serial = 1;
    m.path = None;
    assert!(header_err(&m), "a method call needs PATH");

    let mut m = notification_closed();
    m.interface = None;
    assert!(header_err(&m), "a signal needs INTERFACE");

    let mut m = Message::error(5, "org.example.Error.Failed");
    m.serial = 2;
    assert!(m.encode().is_ok());
    m.reply_serial = None;
    assert!(header_err(&m), "an error needs REPLY_SERIAL");
    let mut m = Message::error(5, "org.example.Error.Failed");
    m.serial = 2;
    m.error_name = None;
    assert!(header_err(&m), "an error needs ERROR_NAME");

    let mut m = Message::method_return(5);
    m.serial = 2;
    assert!(m.encode().is_ok());
    m.reply_serial = None;
    assert!(header_err(&m), "a return needs REPLY_SERIAL");

    // Names and paths are checked.
    for (field, bad) in [
        ("path", "/a//b"),
        ("path", "a/b"),
        ("path", "/a/"),
        ("member", "1abc"),
        ("member", "a.b"),
    ] {
        let mut m = Message::method_call("/a", "M");
        m.serial = 1;
        match field {
            "path" => m.path = Some(bad.into()),
            _ => m.member = Some(bad.into()),
        }
        assert!(header_err(&m), "{field} {bad}");
    }
    for bad in ["noDots", "a..b", "org.1x", ""] {
        let mut m = notification_closed();
        m.interface = Some(bad.into());
        assert!(header_err(&m), "interface {bad}");
    }
    for bad in [":", "a", ".a.b", ":1..2"] {
        let mut m = notification_closed();
        m.destination = Some(bad.into());
        assert!(header_err(&m), "destination {bad}");
    }
    let mut m = notification_closed();
    m.destination = Some(":1.42".into());
    m.sender = Some("org.kde.StatusNotifierWatcher".into());
    assert!(m.encode().is_ok());

    // Decoding checks the same rules: renumber the INTERFACE field (offset 56) to an unknown code, which a reader
    // ignores, and the signal lacks INTERFACE.
    let mut bytes = notification_closed_bytes(false);
    assert_eq!(bytes[56], 2);
    bytes[56] = 0x0a;
    assert!(matches!(
        Message::decode(&bytes),
        Err(DbusError::BadHeader {
            kind: MessageType::Signal,
            ..
        })
    ));
    // A zero serial is refused on decode too (offset 8).
    let mut bytes = notification_closed_bytes(false);
    bytes[8] = 0;
    assert!(Message::decode(&bytes).is_err());
}

#[test]
fn values_are_validated() {
    assert!(matches!(
        encode(&[Value::Str("a\0b".into())], "s"),
        Err(DbusError::InvalidValue(_))
    ));
    assert!(matches!(
        encode(&[Value::Path("a/b".into())], "o"),
        Err(DbusError::InvalidValue(_))
    ));
    assert!(matches!(
        encode(&[Value::Sig("a{vs}".into())], "g"),
        Err(DbusError::BadSignature { .. })
    ));
    assert!(
        encode(&[variant(Value::Struct(Vec::new()))], "v").is_err(),
        "an empty struct has no signature"
    );
    assert!(matches!(
        encode(&[Value::U32(1)], "s"),
        Err(DbusError::TypeMismatch(_))
    ));
    assert!(matches!(
        encode(&[Value::U32(1)], "uu"),
        Err(DbusError::TypeMismatch(_))
    ));
    assert!(matches!(
        encode(&[Value::Array(sig("u"), vec![Value::U32(1)])], "as"),
        Err(DbusError::TypeMismatch(_))
    ));
    assert!(matches!(
        encode(
            &[Value::Array(sig("u"), vec![Value::Str("x".into())])],
            "au"
        ),
        Err(DbusError::TypeMismatch(_))
    ));

    // Strings on the wire: no NUL inside, a NUL after, valid UTF-8; booleans are 0 or 1; padding is zero.
    let s = |body: &[u8]| decode_body(body, false, &sig("s"));
    assert!(matches!(
        s(b"\x03\x00\x00\x00a\x00b\x00"),
        Err(DbusError::Malformed(_))
    ));
    assert!(matches!(
        s(b"\x01\x00\x00\x00ax"),
        Err(DbusError::Malformed(_))
    ));
    assert!(matches!(
        s(b"\x01\x00\x00\x00\xff\x00"),
        Err(DbusError::Malformed(_))
    ));
    assert!(matches!(
        decode_body(b"\x02\x00\x00\x00", false, &sig("b")),
        Err(DbusError::Malformed(_))
    ));
    assert!(matches!(
        decode_body(b"\x01\x07\x00\x00\x05\x00\x00\x00", false, &sig("yu")),
        Err(DbusError::Malformed(_))
    ));
    assert!(matches!(
        decode_body(b"\x02\x00\x00\x00a/\x00", false, &sig("o")),
        Err(DbusError::Malformed(_))
    ));
    assert!(
        matches!(
            decode_body(b"\x01\x00\x00\x00\x01", false, &sig("u")),
            Err(DbusError::Malformed(_))
        ),
        "trailing"
    );
}

#[test]
fn signatures_follow_the_spec() {
    for good in [
        "",
        "y",
        "a{sv}",
        "(yv)",
        "aa{s(ii)}",
        "a{oa{sa{sv}}}",
        "ybnqiuxtdsogv",
    ] {
        assert_eq!(sig(good).as_str(), good);
    }
    assert!(matches!(
        Signature::parse("h"),
        Err(DbusError::UnsupportedType('h'))
    ));
    assert!(matches!(
        Signature::parse("a{sh}"),
        Err(DbusError::UnsupportedType('h'))
    ));
    for bad in [
        "a", "(", ")", "()", "{sv}", "a{vs}", "a{s}", "a{sss}", "a{(y)s}", "(y", "z", "a{sv",
    ] {
        assert!(
            matches!(Signature::parse(bad), Err(DbusError::BadSignature { .. })),
            "{bad}"
        );
    }
    assert!(Signature::parse(&"y".repeat(255)).is_ok());
    assert!(Signature::parse(&"y".repeat(256)).is_err());
    let arrays = |n: usize| format!("{}y", "a".repeat(n));
    assert!(Signature::parse(&arrays(32)).is_ok());
    assert!(Signature::parse(&arrays(33)).is_err());
    let structs = |n: usize| format!("{}y{}", "(".repeat(n), ")".repeat(n));
    assert!(Signature::parse(&structs(32)).is_ok());
    assert!(Signature::parse(&structs(33)).is_err());
}

#[test]
fn unknown_message_type_is_its_own_error() {
    // The Hello call with its type byte changed: the spec says a message of unknown type is ignored, so the
    // error must be distinct and `needed` must still give the length to skip.
    let mut m = Message::method_call("/org/freedesktop/DBus", "Hello");
    m.serial = 1;
    let mut bytes = m.encode().unwrap();
    let len = bytes.len();
    bytes[1] = 9;
    assert_eq!(Message::needed(&bytes).unwrap(), Some(len));
    assert!(matches!(
        Message::decode(&bytes),
        Err(DbusError::UnknownMessageType(9))
    ));
    // Type 0 is invalid, not unknown.
    bytes[1] = 0;
    assert!(matches!(
        Message::decode(&bytes),
        Err(DbusError::Malformed(_))
    ));
}

/// An `ay` is one `Bytes` value and the wire bytes are those of a per-byte array: a length, then the bytes.
#[test]
fn ay_is_one_bytes_value() {
    // 0: length 3 (4 bytes); 4: the bytes.
    let plain: &[u8] = &[3, 0, 0, 0, 1, 2, 3];
    assert_eq!(encode(&[Value::Bytes(vec![1, 2, 3])], "ay").unwrap(), plain);
    assert_eq!(
        decode_body(plain, false, &sig("ay")).unwrap(),
        vec![Value::Bytes(vec![1, 2, 3])]
    );
    assert_eq!(
        Value::Bytes(vec![1]).signature().unwrap().as_str(),
        "ay",
        "its own signature"
    );

    // Big-endian: only the length changes.
    assert_eq!(
        decode_body(&[0, 0, 0, 2, 9, 8], true, &sig("ay")).unwrap(),
        vec![Value::Bytes(vec![9, 8])]
    );

    // An empty one: length 0, no bytes, and it stays `Bytes`.
    assert_eq!(encode(&[Value::Bytes(vec![])], "ay").unwrap(), [0, 0, 0, 0]);
    assert_eq!(
        decode_body(&[0, 0, 0, 0], false, &sig("ay")).unwrap(),
        vec![Value::Bytes(vec![])]
    );

    // The length prefix is 4-aligned after a byte: 0: y; 1..4: padding; 4: length; 8: the bytes.
    let after_byte: &[u8] = &[7, 0, 0, 0, 2, 0, 0, 0, 5, 6];
    assert_eq!(
        encode(&[Value::Byte(7), Value::Bytes(vec![5, 6])], "yay").unwrap(),
        after_byte
    );
    assert_eq!(
        decode_body(after_byte, false, &sig("yay")).unwrap(),
        vec![Value::Byte(7), Value::Bytes(vec![5, 6])]
    );

    // `aay`: the outer length counts from the first element; each inner `ay` starts 4-aligned.
    // length 2, two bytes (the elements of `aay` are arrays, 4-aligned).
    let nested: &[u8] = &[
        14, 0, 0, 0, // 0: outer byte length, counted from the first element (4..18)
        1, 0, 0, 0, 0xAA, // 4: first ay: length 1, byte
        0, 0, 0, // 9: pad to 12
        2, 0, 0, 0, 0xBB, 0xCC, // 12: second ay: length 2, bytes
    ];
    let want = vec![Value::Array(
        sig("ay"),
        vec![Value::Bytes(vec![0xAA]), Value::Bytes(vec![0xBB, 0xCC])],
    )];
    assert_eq!(encode(&want, "aay").unwrap(), nested);
    assert_eq!(decode_body(nested, false, &sig("aay")).unwrap(), want);
    let empty_outer = [0, 0, 0, 0];
    assert_eq!(
        decode_body(&empty_outer, false, &sig("aay")).unwrap(),
        vec![Value::Array(sig("ay"), vec![])]
    );

    // In a variant: 0: signature length 2, "ay", NUL (0..4); 4: length 1; 8: the byte.
    let in_variant: &[u8] = &[2, b'a', b'y', 0, 1, 0, 0, 0, 0x42];
    assert_eq!(
        encode(&[variant(Value::Bytes(vec![0x42]))], "v").unwrap(),
        in_variant
    );
    assert_eq!(
        decode_body(in_variant, false, &sig("v")).unwrap(),
        vec![variant(Value::Bytes(vec![0x42]))]
    );

    // In `(iiay)`: 0: i 7; 4: i 8; 8: length 2; 12: the bytes.
    let pixmap: &[u8] = &[7, 0, 0, 0, 8, 0, 0, 0, 2, 0, 0, 0, 9, 10];
    let want = vec![Value::Struct(vec![
        Value::I32(7),
        Value::I32(8),
        Value::Bytes(vec![9, 10]),
    ])];
    assert_eq!(encode(&want, "(iiay)").unwrap(), pixmap);
    assert_eq!(decode_body(pixmap, false, &sig("(iiay)")).unwrap(), want);

    // An `ay` has one representation: a per-byte array is a type mismatch, not a second spelling.
    assert!(matches!(
        encode(&[Value::Array(sig("y"), vec![Value::Byte(1)])], "ay"),
        Err(DbusError::TypeMismatch(_))
    ));
    // `Bytes` is only for `ay`.
    assert!(matches!(
        encode(&[Value::Bytes(vec![1])], "au"),
        Err(DbusError::TypeMismatch(_))
    ));

    // A length above MAX_ARRAY is refused as too large, one past the bytes present as truncated; neither
    // allocates from the length (the bytes are not there).
    let over = u32::try_from(jetty_dbus::MAX_ARRAY + 1)
        .unwrap()
        .to_le_bytes();
    assert!(matches!(
        decode_body(&over, false, &sig("ay")),
        Err(DbusError::TooLarge { .. })
    ));
    assert!(matches!(
        decode_body(&[0xFF, 0xFF, 0xFF, 0xF0, 1], false, &sig("ay")),
        Err(DbusError::TooLarge { .. })
    ));
    assert!(matches!(
        decode_body(&[4, 0, 0, 0, 1, 2, 3], false, &sig("ay")),
        Err(DbusError::Truncated(_))
    ));
    assert!(matches!(
        decode_body(&[3], false, &sig("ay")),
        Err(DbusError::Truncated(_))
    ));
    // The longest legal one round-trips.
    let longest = Value::Bytes(vec![0x5A; jetty_dbus::MAX_ARRAY]);
    let wire = encode(std::slice::from_ref(&longest), "ay").unwrap();
    assert_eq!(
        decode_body(&wire, false, &sig("ay")).unwrap(),
        vec![longest]
    );
    assert!(encode(&[Value::Bytes(vec![0; jetty_dbus::MAX_ARRAY + 1])], "ay").is_err());
}
