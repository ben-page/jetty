//! D-Bus values and type signatures.

use std::fmt;

use crate::DbusError;

/// The longest signature the spec allows, in bytes.
const MAX_SIGNATURE: usize = 255;
/// The most arrays one signature may nest.
const MAX_ARRAY_NESTING: usize = 32;
/// The most structs (and dict entries) one signature may nest.
const MAX_STRUCT_NESTING: usize = 32;
/// The most containers (arrays, structs, dict entries, variants) nested anywhere in one message body: 32 arrays
/// around 32 structs is the spec's deepest signature; a variant inside that is one too many.
pub(crate) const MAX_DEPTH: usize = 64;

/// A validated D-Bus type signature: zero or more complete types, at most 255 bytes, at most 32 nested arrays and
/// 32 nested structs. Unix file descriptors (`h`) are not supported.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Signature(String);

impl Signature {
    /// Parses and validates a signature.
    ///
    /// # Errors
    /// [`DbusError::BadSignature`] for malformed or over-long text or too deep nesting;
    /// [`DbusError::UnsupportedType`] for `h`.
    pub fn parse(s: &str) -> Result<Self, DbusError> {
        parse_types(s)?;
        Ok(Self(s.to_owned()))
    }

    /// The signature's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the signature has no types (an empty body).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The complete types, in order.
    pub(crate) fn types(&self) -> Result<Vec<Type>, DbusError> {
        parse_types(&self.0)
    }

    /// A signature written as a literal in this crate's source.
    #[allow(clippy::expect_used)]
    pub(crate) fn fixed(s: &'static str) -> Self {
        Self::parse(s)
            .expect("a signature literal in this crate's source is valid (tests send every one)")
    }

    /// The signature of a type that came from a validated signature (any sub-type of one is valid too).
    pub(crate) fn of(t: &Type) -> Self {
        Self(t.signature())
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A D-Bus value. Arrays and dicts carry their element signatures, so an empty one still has a type.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// `y`
    Byte(u8),
    /// `b`
    Bool(bool),
    /// `n`
    I16(i16),
    /// `q`
    U16(u16),
    /// `i`
    I32(i32),
    /// `u`
    U32(u32),
    /// `x`
    I64(i64),
    /// `t`
    U64(u64),
    /// `d`
    F64(f64),
    /// `s`: UTF-8 without NUL.
    Str(String),
    /// `o`: an object path such as `/org/freedesktop/DBus`.
    Path(String),
    /// `g`: a signature.
    Sig(String),
    /// `ay`: a byte array, as one value. This is the only representation of an `ay`: decoding always yields it, and
    /// encoding a [`Value::Array`] of [`Value::Byte`]s as `ay` is a type mismatch.
    Bytes(Vec<u8>),
    /// `a…` other than `ay`: the element signature (one complete type, not a dict entry) and the elements.
    Array(Signature, Vec<Value>),
    /// `a{…}`: the key signature (a basic type), the value signature and the entries in order.
    Dict(Signature, Signature, Vec<(Value, Value)>),
    /// `(…)`: at least one field.
    Struct(Vec<Value>),
    /// `v`: any one value.
    Variant(Box<Value>),
}

impl Value {
    /// The value's own signature: exactly one complete type.
    ///
    /// # Errors
    /// [`DbusError::BadSignature`] when the value has no valid signature (an empty struct, an array whose element
    /// signature is not one complete type, nesting beyond the limits).
    pub fn signature(&self) -> Result<Signature, DbusError> {
        let mut s = String::new();
        self.write_signature(&mut s)?;
        let types = parse_types(&s)?;
        if types.len() != 1 {
            return Err(DbusError::BadSignature {
                signature: s,
                reason: "a value has exactly one complete type",
            });
        }
        Ok(Signature(s))
    }

    fn write_signature(&self, out: &mut String) -> Result<(), DbusError> {
        if out.len() > MAX_SIGNATURE {
            return Err(DbusError::BadSignature {
                signature: out.clone(),
                reason: "longer than 255 bytes",
            });
        }
        match self {
            Value::Byte(_) => out.push('y'),
            Value::Bool(_) => out.push('b'),
            Value::I16(_) => out.push('n'),
            Value::U16(_) => out.push('q'),
            Value::I32(_) => out.push('i'),
            Value::U32(_) => out.push('u'),
            Value::I64(_) => out.push('x'),
            Value::U64(_) => out.push('t'),
            Value::F64(_) => out.push('d'),
            Value::Str(_) => out.push('s'),
            Value::Path(_) => out.push('o'),
            Value::Sig(_) => out.push('g'),
            Value::Variant(_) => out.push('v'),
            Value::Bytes(_) => out.push_str("ay"),
            Value::Array(element, _) => {
                out.push('a');
                out.push_str(element.as_str());
            }
            Value::Dict(key, value, _) => {
                out.push_str("a{");
                out.push_str(key.as_str());
                out.push_str(value.as_str());
                out.push('}');
            }
            Value::Struct(fields) => {
                out.push('(');
                for field in fields {
                    field.write_signature(out)?;
                }
                out.push(')');
            }
        }
        Ok(())
    }
}

/// One complete type, parsed from a validated signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Type {
    Byte,
    Bool,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F64,
    Str,
    Path,
    Sig,
    Variant,
    Array(Box<Type>),
    Dict(Box<Type>, Box<Type>),
    Struct(Vec<Type>),
}

impl Type {
    /// The type's alignment on the wire. A dict's entries are 8-aligned like structs.
    pub(crate) fn alignment(&self) -> usize {
        match self {
            Type::Byte | Type::Sig | Type::Variant => 1,
            Type::I16 | Type::U16 => 2,
            Type::Bool
            | Type::I32
            | Type::U32
            | Type::Str
            | Type::Path
            | Type::Array(_)
            | Type::Dict(..) => 4,
            Type::I64 | Type::U64 | Type::F64 | Type::Struct(_) => 8,
        }
    }

    fn is_basic(&self) -> bool {
        !matches!(
            self,
            Type::Variant | Type::Array(_) | Type::Dict(..) | Type::Struct(_)
        )
    }

    /// The type's signature text.
    pub(crate) fn signature(&self) -> String {
        let mut s = String::new();
        self.write_signature(&mut s);
        s
    }

    fn write_signature(&self, out: &mut String) {
        let code = match self {
            Type::Byte => 'y',
            Type::Bool => 'b',
            Type::I16 => 'n',
            Type::U16 => 'q',
            Type::I32 => 'i',
            Type::U32 => 'u',
            Type::I64 => 'x',
            Type::U64 => 't',
            Type::F64 => 'd',
            Type::Str => 's',
            Type::Path => 'o',
            Type::Sig => 'g',
            Type::Variant => 'v',
            Type::Array(element) => {
                out.push('a');
                element.write_signature(out);
                return;
            }
            Type::Dict(key, value) => {
                out.push_str("a{");
                key.write_signature(out);
                value.write_signature(out);
                out.push('}');
                return;
            }
            Type::Struct(fields) => {
                out.push('(');
                for field in fields {
                    field.write_signature(out);
                }
                out.push(')');
                return;
            }
        };
        out.push(code);
    }
}

/// Parses a signature into its complete types, enforcing the spec's limits.
pub(crate) fn parse_types(s: &str) -> Result<Vec<Type>, DbusError> {
    let mut parser = SignatureParser {
        text: s,
        pos: 0,
        arrays: 0,
        structs: 0,
    };
    if s.len() > MAX_SIGNATURE {
        return Err(parser.bad("longer than 255 bytes"));
    }
    let mut types = Vec::new();
    while parser.pos < s.len() {
        types.push(parser.complete_type()?);
    }
    Ok(types)
}

/// A recursive-descent signature parser. Recursion is bounded by the nesting limits (at most 64 levels).
struct SignatureParser<'a> {
    text: &'a str,
    pos: usize,
    arrays: usize,
    structs: usize,
}

impl SignatureParser<'_> {
    fn bad(&self, reason: &'static str) -> DbusError {
        DbusError::BadSignature {
            signature: self.text.to_owned(),
            reason,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn enter_struct(&mut self) -> Result<(), DbusError> {
        self.structs += 1;
        if self.structs > MAX_STRUCT_NESTING {
            return Err(self.bad("more than 32 nested structs"));
        }
        Ok(())
    }

    fn complete_type(&mut self) -> Result<Type, DbusError> {
        let code = self.peek().ok_or_else(|| self.bad("an incomplete type"))?;
        self.pos += 1;
        Ok(match code {
            b'y' => Type::Byte,
            b'b' => Type::Bool,
            b'n' => Type::I16,
            b'q' => Type::U16,
            b'i' => Type::I32,
            b'u' => Type::U32,
            b'x' => Type::I64,
            b't' => Type::U64,
            b'd' => Type::F64,
            b's' => Type::Str,
            b'o' => Type::Path,
            b'g' => Type::Sig,
            b'v' => Type::Variant,
            b'h' => return Err(DbusError::UnsupportedType('h')),
            b'a' => {
                self.arrays += 1;
                if self.arrays > MAX_ARRAY_NESTING {
                    return Err(self.bad("more than 32 nested arrays"));
                }
                let t = if self.peek() == Some(b'{') {
                    self.pos += 1;
                    self.dict_entry()?
                } else {
                    Type::Array(Box::new(self.complete_type()?))
                };
                self.arrays -= 1;
                t
            }
            b'(' => {
                self.enter_struct()?;
                let mut fields = Vec::new();
                loop {
                    match self.peek() {
                        Some(b')') => break,
                        Some(_) => fields.push(self.complete_type()?),
                        None => return Err(self.bad("an unclosed struct")),
                    }
                }
                self.pos += 1;
                if fields.is_empty() {
                    return Err(self.bad("an empty struct"));
                }
                self.structs -= 1;
                Type::Struct(fields)
            }
            b'{' => return Err(self.bad("a dict entry outside an array")),
            b')' | b'}' => return Err(self.bad("an unbalanced bracket")),
            _ => return Err(self.bad("an unknown type code")),
        })
    }

    /// The rest of `a{…}` after the `{`.
    fn dict_entry(&mut self) -> Result<Type, DbusError> {
        self.enter_struct()?;
        let key = self.complete_type()?;
        if !key.is_basic() {
            return Err(self.bad("a dict key that is not a basic type"));
        }
        let value = self.complete_type()?;
        if self.peek() != Some(b'}') {
            return Err(self.bad("a dict entry without exactly two types"));
        }
        self.pos += 1;
        self.structs -= 1;
        Ok(Type::Dict(Box::new(key), Box::new(value)))
    }
}

/// Whether `s` is a valid object path: `/`, or `/`-separated non-empty elements of `[A-Za-z0-9_]`.
pub(crate) fn is_object_path(s: &str) -> bool {
    if s == "/" {
        return true;
    }
    s.strip_prefix('/').is_some_and(|rest| {
        rest.split('/')
            .all(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    })
}
