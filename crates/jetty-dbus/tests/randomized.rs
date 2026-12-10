//! Randomized and hostile-input tests (plan decision F4): seeded generators on `rand`, 2000 cases each. A failure
//! names its seed and case; set `JETTY_DBUS_SEED=<n>` to replay or to explore other seeds.
#![allow(clippy::unwrap_used)]

use std::panic::{AssertUnwindSafe, catch_unwind};

use jetty_dbus::{
    DbusError, MAX_ARRAY, MAX_MESSAGE, MAX_VALUES, Message, Signature, Value, decode_body,
    encode_body,
};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

const CASES: usize = 2000;
/// Deepest signature the round trip generates, per the brief.
const MAX_GEN_DEPTH: usize = 6;

fn seed(default: u64) -> u64 {
    std::env::var("JETTY_DBUS_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn sig(s: &str) -> Signature {
    Signature::parse(s).unwrap()
}

/// A generated type: the test's own model, independent of the crate's.
#[derive(Debug, Clone)]
enum Ty {
    Basic(u8),
    Variant,
    Array(Box<Ty>),
    Dict(u8, Box<Ty>),
    Struct(Vec<Ty>),
}

const BASIC: &[u8] = b"ybnqiuxtdsog";

impl Ty {
    fn write(&self, out: &mut String) {
        match self {
            Ty::Basic(c) => out.push(char::from(*c)),
            Ty::Variant => out.push('v'),
            Ty::Array(e) => {
                out.push('a');
                e.write(out);
            }
            Ty::Dict(k, v) => {
                out.push_str("a{");
                out.push(char::from(*k));
                v.write(out);
                out.push('}');
            }
            Ty::Struct(fields) => {
                out.push('(');
                for f in fields {
                    f.write(out);
                }
                out.push(')');
            }
        }
    }

    fn sig(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }
}

fn basic(rng: &mut StdRng) -> u8 {
    BASIC[rng.random_range(0..BASIC.len())]
}

fn gen_ty(rng: &mut StdRng, depth: usize) -> Ty {
    let pick = if depth == 0 {
        rng.random_range(0..6)
    } else {
        rng.random_range(0..10)
    };
    match pick {
        0..=4 => Ty::Basic(basic(rng)),
        5 => Ty::Variant,
        6 | 7 => Ty::Array(Box::new(gen_ty(rng, depth - 1))),
        8 => Ty::Dict(basic(rng), Box::new(gen_ty(rng, depth - 1))),
        _ => Ty::Struct(
            (0..rng.random_range(1..=3))
                .map(|_| gen_ty(rng, depth - 1))
                .collect(),
        ),
    }
}

fn gen_string(rng: &mut StdRng) -> String {
    const SAMPLES: &[char] = &[
        'a', 'Z', '0', ' ', '_', '/', 'é', '日', '🦀', '\u{7f}', '\n', '\u{fffd}',
    ];
    (0..rng.random_range(0..8))
        .map(|_| {
            if rng.random_bool(0.5) {
                SAMPLES[rng.random_range(0..SAMPLES.len())]
            } else {
                // Any scalar value but NUL, which a D-Bus string cannot hold.
                let c: char = rng.random();
                if c == '\0' { 'x' } else { c }
            }
        })
        .collect()
}

fn gen_path(rng: &mut StdRng) -> String {
    const CHARS: &[u8] = b"abcXYZ019_";
    let n = rng.random_range(0..4);
    if n == 0 {
        return "/".into();
    }
    let mut path = String::new();
    for _ in 0..n {
        path.push('/');
        for _ in 0..rng.random_range(1..5) {
            path.push(char::from(CHARS[rng.random_range(0..CHARS.len())]));
        }
    }
    path
}

fn gen_basic_value(rng: &mut StdRng, code: u8) -> Value {
    match code {
        b'y' => Value::Byte(rng.random()),
        b'b' => Value::Bool(rng.random()),
        b'n' => Value::I16(rng.random()),
        b'q' => Value::U16(rng.random()),
        b'i' => Value::I32(rng.random()),
        b'u' => Value::U32(rng.random()),
        b'x' => Value::I64(rng.random()),
        b't' => Value::U64(rng.random()),
        b'd' => {
            let f = f64::from_bits(rng.random());
            Value::F64(if f.is_nan() { 0.5 } else { f })
        }
        b's' => Value::Str(gen_string(rng)),
        b'o' => Value::Path(gen_path(rng)),
        b'g' => {
            let n = rng.random_range(0..3);
            Value::Sig((0..n).map(|_| gen_ty(rng, 2).sig()).collect())
        }
        _ => unreachable!("not a basic code"),
    }
}

/// A random value of type `t`; a variant holds a random type no deeper than `depth`.
fn gen_value(rng: &mut StdRng, t: &Ty, depth: usize) -> Value {
    match t {
        Ty::Basic(c) => gen_basic_value(rng, *c),
        Ty::Variant => {
            let inner = gen_ty(rng, depth.saturating_sub(1));
            Value::Variant(Box::new(gen_value(rng, &inner, depth.saturating_sub(1))))
        }
        // An `ay` is one `Bytes` value, however the generator reaches it.
        Ty::Array(e) if matches!(**e, Ty::Basic(b'y')) => {
            Value::Bytes((0..rng.random_range(0..4)).map(|_| rng.random()).collect())
        }
        Ty::Array(e) => {
            let items = (0..rng.random_range(0..4))
                .map(|_| gen_value(rng, e, depth))
                .collect();
            Value::Array(sig(&e.sig()), items)
        }
        Ty::Dict(k, v) => {
            let entries = (0..rng.random_range(0..4))
                .map(|_| (gen_basic_value(rng, *k), gen_value(rng, v, depth)))
                .collect();
            Value::Dict(sig(&char::from(*k).to_string()), sig(&v.sig()), entries)
        }
        Ty::Struct(fields) => {
            Value::Struct(fields.iter().map(|f| gen_value(rng, f, depth)).collect())
        }
    }
}

/// A random body: up to four complete types, each up to `MAX_GEN_DEPTH` deep, signature within 255 bytes.
fn gen_body(rng: &mut StdRng) -> (Signature, Vec<Value>) {
    loop {
        let types: Vec<Ty> = (0..rng.random_range(0..=4))
            .map(|_| gen_ty(rng, MAX_GEN_DEPTH))
            .collect();
        let text: String = types.iter().map(Ty::sig).collect();
        if text.len() > 255 {
            continue;
        }
        let values = types
            .iter()
            .map(|t| gen_value(rng, t, MAX_GEN_DEPTH))
            .collect();
        return (sig(&text), values);
    }
}

fn gen_message(rng: &mut StdRng, serial: u32) -> Message {
    let mut m = match rng.random_range(0..4) {
        0 => {
            let mut m = Message::method_call("/org/example/Obj", "Frob");
            m.interface = rng.random_bool(0.5).then(|| "org.example.Iface".into());
            m.destination = Some("org.example.Service".into());
            m.no_reply = rng.random();
            m
        }
        1 => Message::method_return(rng.random_range(1..=u32::MAX)),
        2 => Message::error(rng.random_range(1..=u32::MAX), "org.example.Error.Failed"),
        _ => Message::signal("/", "org.example.Iface", "Changed"),
    };
    m.serial = serial;
    if rng.random_bool(0.5) {
        m.sender = Some(":1.7".into());
    }
    let (s, body) = gen_body(rng);
    m.signature = s;
    m.body = body;
    m
}

#[test]
fn random_values_round_trip() {
    let seed = seed(0x0d0b_0001);
    let mut rng = StdRng::seed_from_u64(seed);
    for case in 0..CASES {
        let (s, values) = gen_body(&mut rng);
        let ctx = format!("seed {seed} case {case} signature {:?}", s.as_str());
        let mut out = Vec::new();
        encode_body(&values, &s, &mut out).unwrap_or_else(|e| panic!("{ctx}: encode: {e}"));
        let back = decode_body(&out, false, &s).unwrap_or_else(|e| panic!("{ctx}: decode: {e}"));
        assert_eq!(back, values, "{ctx}");

        let serial = u32::try_from(case).unwrap() + 1;
        let m = gen_message(&mut rng, serial);
        let bytes = m
            .encode()
            .unwrap_or_else(|e| panic!("{ctx}: message encode: {e}"));
        assert_eq!(Message::needed(&bytes).unwrap(), Some(bytes.len()), "{ctx}");
        let (back, used) =
            Message::decode(&bytes).unwrap_or_else(|e| panic!("{ctx}: message decode: {e}"));
        assert_eq!(used, bytes.len(), "{ctx}");
        assert_eq!(back, m, "{ctx}");
    }
}

/// Values a hostile peer would put in a length or count field.
const NASTY_U32: &[u32] = &[
    0,
    1,
    7,
    8,
    0xFF,
    0xFFFF,
    0x0010_0000,
    0x4000_0000,
    0x7FFF_FFFF,
    0xFFFF_FFF0,
    u32::MAX,
];

fn mutate(rng: &mut StdRng, bytes: &mut Vec<u8>) {
    match rng.random_range(0..7) {
        0 if !bytes.is_empty() => {
            let i = rng.random_range(0..bytes.len());
            bytes[i] ^= 1 << rng.random_range(0..8);
        }
        1 => {
            let i = rng.random_range(0..=bytes.len());
            bytes.insert(i, rng.random());
        }
        2 if !bytes.is_empty() => {
            let i = rng.random_range(0..bytes.len());
            bytes.remove(i);
        }
        3 => {
            let n = rng.random_range(0..=bytes.len());
            bytes.truncate(n);
        }
        4 if bytes.len() >= 4 => {
            // A 4-aligned word: lengths and counts live there.
            let i = rng.random_range(0..bytes.len() / 4) * 4;
            let v = NASTY_U32[rng.random_range(0..NASTY_U32.len())];
            bytes[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        5 if !bytes.is_empty() => bytes[0] = if bytes[0] == b'l' { b'B' } else { b'l' },
        _ if !bytes.is_empty() => {
            let i = rng.random_range(0..bytes.len());
            bytes[i] = rng.random();
        }
        _ => bytes.push(rng.random()),
    }
}

#[test]
fn mutated_messages_never_panic() {
    let seed = seed(0x0d0b_0002);
    let mut rng = StdRng::seed_from_u64(seed);
    let (mut ok, mut err) = (0usize, 0usize);
    for case in 0..CASES {
        let serial = u32::try_from(case).unwrap() + 1;
        let m = gen_message(&mut rng, serial);
        let mut bytes = m.encode().unwrap();
        for _ in 0..rng.random_range(1..=4) {
            mutate(&mut rng, &mut bytes);
        }
        let body_sig = m.signature.clone();
        let big_endian = rng.random();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let _ = Message::needed(&bytes);
            let _ = decode_body(&bytes, big_endian, &body_sig);
            match Message::decode(&bytes) {
                Ok((decoded, used)) => {
                    assert!(used <= bytes.len());
                    // Whatever decodes is a valid message: it encodes again and reads back the same. Compared as
                    // bytes, since a mutated `d` may be NaN, which is not equal to itself.
                    let again = decoded.encode().unwrap();
                    assert_eq!(Message::decode(&again).unwrap().0.encode().unwrap(), again);
                    true
                }
                Err(_) => false,
            }
        }));
        let decoded =
            outcome.unwrap_or_else(|_| panic!("seed {seed} case {case}: panicked on {bytes:02x?}"));
        if decoded {
            ok += 1;
        } else {
            err += 1;
        }
    }
    // The mutations are meant to break most messages, not all of them.
    assert!(
        err > CASES / 2,
        "seed {seed}: only {err} of {CASES} mutations were refused"
    );
    assert!(ok > 0, "seed {seed}: no mutation survived");
}

/// A valid little-endian message whose body is `ay` holding `[1, 2, 3]`.
fn byte_array_message() -> Vec<u8> {
    let mut m = Message::signal("/a", "org.example.I", "M");
    m.serial = 1;
    m.signature = sig("ay");
    m.body = vec![Value::Bytes(vec![1, 2, 3])];
    m.encode().unwrap()
}

/// `n` nested variants around a byte.
fn nested_variants(n: usize) -> Vec<u8> {
    let mut b = b"\x01v\x00".repeat(n - 1);
    b.extend(b"\x01y\x00\x2a");
    b
}

fn too_large<T>(r: &Result<T, DbusError>) -> bool {
    matches!(r, Err(DbusError::TooLarge { .. }))
}

fn truncated<T>(r: &Result<T, DbusError>) -> bool {
    matches!(r, Err(DbusError::Truncated(_)))
}

/// 32 arrays around 32 structs around one `inner` type code.
fn deep_signature(inner: char) -> String {
    format!(
        "{}{}{inner}{}",
        "a".repeat(32),
        "(".repeat(32),
        ")".repeat(32)
    )
}

/// A body for [`deep_signature`]: array `k` (1-based) has its length at `4(k-1)` and its one element from `4k`; the
/// 32nd array's struct elements start at 128, already 8-aligned, where `prefix` and then the byte 42 sit.
fn deep_body(prefix: &[u8]) -> Vec<u8> {
    let end = u32::try_from(128 + prefix.len() + 1).unwrap();
    let mut b = Vec::new();
    for k in 1..=32u32 {
        b.extend((end - 4 * k).to_le_bytes());
    }
    b.extend(prefix);
    b.push(42);
    b
}

/// Each hostile length is refused by the check that compares it against the bytes present and the caps, before
/// anything is allocated from it: the error kind shows which check fired.
#[test]
fn hostile_lengths_are_refused() {
    // An array claiming 0xFFFF_FFF0 bytes.
    let body = [0xF0, 0xFF, 0xFF, 0xFF, 1, 2, 3, 4];
    assert!(too_large(&decode_body(&body, false, &sig("ay"))));
    assert!(
        too_large(&decode_body(&[0xFF, 0xFF, 0xFF, 0xF0, 1], true, &sig("ay"))),
        "big-endian"
    );
    // The same inside a message: the array length sits at the body's start.
    let mut bytes = byte_array_message();
    let body_at = bytes.len() - 7; // length (4) + three bytes
    bytes[body_at..body_at + 4].copy_from_slice(&0xFFFF_FFF0_u32.to_le_bytes());
    assert!(too_large(&Message::decode(&bytes)));
    // An array one byte past the body.
    bytes[body_at..body_at + 4].copy_from_slice(&4u32.to_le_bytes());
    assert!(truncated(&Message::decode(&bytes)));
    // More elements than MAX_ARRAY, though the bytes are all there.
    let mut body = u32::try_from(MAX_ARRAY + 1).unwrap().to_le_bytes().to_vec();
    body.resize(4 + MAX_ARRAY + 1, 0);
    assert!(too_large(&decode_body(&body, false, &sig("ay"))));

    // A string length past the end, and one at u32::MAX.
    assert!(truncated(&decode_body(
        b"\x10\x00\x00\x00ab\x00",
        false,
        &sig("s")
    )));
    assert!(decode_body(b"\xff\xff\xff\xffab\x00", false, &sig("s")).is_err());
    assert!(truncated(&decode_body(b"\x09ab\x00", false, &sig("g"))));

    // Nesting: the spec's 64 containers decode, the 65th is refused; a deep pile never overflows the stack.
    assert!(decode_body(&nested_variants(64), false, &sig("v")).is_ok());
    assert!(matches!(
        decode_body(&nested_variants(65), false, &sig("v")),
        Err(DbusError::TooDeep(64))
    ));
    assert!(matches!(
        decode_body(&nested_variants(100_000), false, &sig("v")),
        Err(DbusError::TooDeep(64))
    ));
    // Inside 32 arrays and 32 structs (64 containers), a byte decodes and a variant (the 65th) is refused.
    assert!(decode_body(&deep_body(b""), false, &sig(&deep_signature('y'))).is_ok());
    assert!(matches!(
        decode_body(&deep_body(b"\x01y\x00"), false, &sig(&deep_signature('v'))),
        Err(DbusError::TooDeep(64))
    ));

    // A header field array claiming 1 GiB, and a body claiming 1 GiB.
    let mut bytes = byte_array_message();
    bytes[12..16].copy_from_slice(&0x4000_0000_u32.to_le_bytes());
    assert!(too_large(&Message::needed(&bytes)));
    assert!(too_large(&Message::decode(&bytes)));
    let mut bytes = byte_array_message();
    bytes[4..8].copy_from_slice(&0x4000_0000_u32.to_le_bytes());
    assert!(too_large(&Message::decode(&bytes)));

    // A body larger than MAX_MESSAGE is refused before it is read.
    assert!(too_large(&decode_body(
        &vec![0; MAX_MESSAGE + 1],
        false,
        &sig("ay")
    )));
}

#[test]
fn needed_rejects_oversize() {
    let header = |body_len: u32, fields_len: u32| {
        let mut b = b"l\x01\x00\x01".to_vec();
        b.extend(body_len.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(fields_len.to_le_bytes());
        b
    };
    assert!(
        matches!(
            Message::needed(&header(2 << 20, 0)),
            Err(DbusError::TooLarge { .. })
        ),
        "2 MiB body"
    );
    assert!(
        matches!(
            Message::needed(&header(0, 2 << 20)),
            Err(DbusError::TooLarge { .. })
        ),
        "2 MiB fields"
    );
    assert!(matches!(
        Message::needed(&header(u32::MAX, u32::MAX)),
        Err(DbusError::TooLarge { .. })
    ));
    let edge = u32::try_from(MAX_MESSAGE - 16).unwrap();
    assert_eq!(
        Message::needed(&header(edge, 0)).unwrap(),
        Some(MAX_MESSAGE)
    );
    assert!(matches!(
        Message::needed(&header(edge + 1, 0)),
        Err(DbusError::TooLarge { .. })
    ));
    // Wrong byte order or protocol version.
    let mut b = header(0, 0);
    b[0] = b'x';
    assert!(matches!(Message::needed(&b), Err(DbusError::Malformed(_))));
    let mut b = header(0, 0);
    b[3] = 2;
    assert!(matches!(Message::needed(&b), Err(DbusError::Malformed(_))));
}

/// A body `aay` whose `n` inner arrays are empty: `1 + n` decoded values, an `ay` being one.
fn byte_arrays(n: usize) -> Vec<Value> {
    vec![Value::Array(sig("ay"), vec![Value::Bytes(Vec::new()); n])]
}

/// The decoder counts every value it builds (containers included) and refuses a message past `MAX_VALUES`, so a
/// legal-sized message cannot expand into tens of megabytes of `Value`s.
#[test]
fn decoded_values_are_capped() {
    assert_eq!(MAX_VALUES, MAX_MESSAGE / 8);
    // Two `aay` bodies: (1 + first) + (1 + second) values, exactly MAX_VALUES.
    let first = MAX_ARRAY;
    let second = MAX_VALUES - 2 - first;
    let sigs = sig("aayaay");
    let two = |second: usize| [byte_arrays(first), byte_arrays(second)].concat();
    let mut at_cap = Vec::new();
    encode_body(&two(second), &sigs, &mut at_cap).unwrap();
    assert_eq!(decode_body(&at_cap, false, &sigs).unwrap(), two(second));

    let mut over = Vec::new();
    encode_body(&two(second + 1), &sigs, &mut over).unwrap();
    assert!(matches!(
        decode_body(&over, false, &sigs),
        Err(DbusError::TooManyValues(MAX_VALUES))
    ));

    // In a message the header's values count against the same budget: a body at the cap is one too many.
    let mut m = Message::signal("/a", "org.example.I", "M");
    m.serial = 1;
    m.signature = sigs.clone();
    m.body = two(second);
    let bytes = m.encode().unwrap();
    assert!(matches!(
        Message::decode(&bytes),
        Err(DbusError::TooManyValues(MAX_VALUES))
    ));
}
