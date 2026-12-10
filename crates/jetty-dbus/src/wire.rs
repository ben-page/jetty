//! The D-Bus marshalling format: values to bytes and back.
//!
//! Every value is aligned to its type's boundary, counted from the start of the message; a body starts on an 8-byte
//! boundary, so counting from the body's start is the same. Padding is zero bytes. An array's byte length counts
//! from its first element, after the padding that aligns it.
//!
//! The decoder never trusts a length: each one is checked against the bytes present (and [`MAX_MESSAGE`],
//! [`MAX_ARRAY`]) before it is used, nothing is pre-allocated from a length, nesting is capped at 64 containers, so
//! recursion is bounded too, and one message may build at most [`MAX_VALUES`] values.

use crate::message::{MAX_ARRAY, MAX_MESSAGE, MAX_VALUES};
use crate::value::{MAX_DEPTH, Type, is_object_path, parse_types};
use crate::{DbusError, Signature, Value};

/// Room left in [`MAX_MESSAGE`] for a reply's header (its fields take a few hundred bytes).
const REPLY_HEADER_ROOM: usize = 4096;

/// Whether a reply with body `values` of signature `sig` encodes and fits in one message, so state an object
/// accepts can always be served.
pub(crate) fn fits_in_a_reply(values: &[Value], sig: &Signature) -> bool {
    let mut out = Vec::new();
    encode_body(values, sig, &mut out).is_ok() && out.len() <= MAX_MESSAGE - REPLY_HEADER_ROOM
}

/// Appends `values`, marshalled little-endian against `sig`, to `out`. Alignment counts from `out`'s length on
/// entry, which must be an 8-byte boundary of the message (true for a body).
///
/// # Errors
/// [`DbusError::TypeMismatch`] when the values do not match `sig`; [`DbusError::InvalidValue`] or
/// [`DbusError::BadSignature`] for an invalid string, path, signature or struct; [`DbusError::TooLarge`] or
/// [`DbusError::TooDeep`] past the caps. On error `out` may hold a partial body.
pub fn encode_body(values: &[Value], sig: &Signature, out: &mut Vec<u8>) -> Result<(), DbusError> {
    let types = sig.types()?;
    if types.len() != values.len() {
        return Err(DbusError::TypeMismatch(sig.as_str().to_owned()));
    }
    let base = out.len();
    let mut encoder = Encoder::new(out, base);
    for (t, v) in types.iter().zip(values) {
        encoder.value(t, v)?;
    }
    Ok(())
}

/// Decodes a whole body: `bytes` holds exactly the values of `sig`, starting on an 8-byte boundary.
///
/// # Errors
/// [`DbusError::TooLarge`] for a body over [`MAX_MESSAGE`] or a length past a cap; [`DbusError::Truncated`] when a
/// value runs past the end; [`DbusError::TooDeep`] past 64 nested containers; [`DbusError::Malformed`] for invalid
/// bytes (non-zero padding, a boolean other than 0 or 1, a string that is not UTF-8 or holds NUL, a bad object path
/// or signature, bytes left over); [`DbusError::TooManyValues`] past [`MAX_VALUES`] values.
pub fn decode_body(
    bytes: &[u8],
    big_endian: bool,
    sig: &Signature,
) -> Result<Vec<Value>, DbusError> {
    decode_values(bytes, big_endian, sig, MAX_VALUES)
}

/// [`decode_body`] with at most `budget` values left of the message's [`MAX_VALUES`].
pub(crate) fn decode_values(
    bytes: &[u8],
    big_endian: bool,
    sig: &Signature,
    budget: usize,
) -> Result<Vec<Value>, DbusError> {
    if bytes.len() > MAX_MESSAGE {
        return Err(too_large("body length", bytes.len(), MAX_MESSAGE));
    }
    let types = sig.types()?;
    let mut decoder = Decoder::new(bytes, 0, big_endian);
    decoder.values_left = budget.min(MAX_VALUES);
    let values = types
        .iter()
        .map(|t| decoder.value(t))
        .collect::<Result<Vec<_>, _>>()?;
    decoder.finish()?;
    Ok(values)
}

/// A [`DbusError::TooLarge`] for `what` of `len` past `cap`.
pub(crate) fn too_large(what: &'static str, len: usize, cap: usize) -> DbusError {
    let wide = |v: usize| u64::try_from(v).unwrap_or(u64::MAX);
    DbusError::TooLarge {
        what,
        len: wide(len),
        cap: wide(cap),
    }
}

/// Marshals values little-endian onto the end of a buffer.
pub(crate) struct Encoder<'a> {
    out: &'a mut Vec<u8>,
    /// Where offset 0 of the message (or body) is in `out`.
    base: usize,
    depth: usize,
}

impl<'a> Encoder<'a> {
    /// An encoder whose offsets count from `out[base]`.
    pub(crate) fn new(out: &'a mut Vec<u8>, base: usize) -> Self {
        Self {
            out,
            base,
            depth: 0,
        }
    }

    /// Pads with zeros to a multiple of `n`.
    pub(crate) fn align(&mut self, n: usize) {
        let pos = self.out.len() - self.base;
        let padded = pos.next_multiple_of(n);
        self.out.resize(self.base + padded, 0);
    }

    fn enter(&mut self) -> Result<(), DbusError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(DbusError::TooDeep(MAX_DEPTH));
        }
        Ok(())
    }

    fn u32(&mut self, v: u32) {
        self.align(4);
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn string(&mut self, s: &str) -> Result<(), DbusError> {
        if s.contains('\0') {
            return Err(DbusError::InvalidValue("a string holding NUL"));
        }
        let len =
            u32::try_from(s.len()).map_err(|_| too_large("string length", s.len(), MAX_MESSAGE))?;
        self.u32(len);
        self.out.extend_from_slice(s.as_bytes());
        self.out.push(0);
        Ok(())
    }

    fn signature(&mut self, s: &str) -> Result<(), DbusError> {
        parse_types(s)?;
        // A valid signature is at most 255 bytes.
        let len = u8::try_from(s.len())
            .map_err(|_| DbusError::InvalidValue("a signature over 255 bytes"))?;
        self.out.push(len);
        self.out.extend_from_slice(s.as_bytes());
        self.out.push(0);
        Ok(())
    }

    /// Marshals `v` as type `t`.
    pub(crate) fn value(&mut self, t: &Type, v: &Value) -> Result<(), DbusError> {
        match (t, v) {
            (Type::Byte, Value::Byte(x)) => self.out.push(*x),
            (Type::Bool, Value::Bool(x)) => self.u32(u32::from(*x)),
            (Type::I16, Value::I16(x)) => self.fixed(&x.to_le_bytes()),
            (Type::U16, Value::U16(x)) => self.fixed(&x.to_le_bytes()),
            (Type::I32, Value::I32(x)) => self.fixed(&x.to_le_bytes()),
            (Type::U32, Value::U32(x)) => self.u32(*x),
            (Type::I64, Value::I64(x)) => self.fixed(&x.to_le_bytes()),
            (Type::U64, Value::U64(x)) => self.fixed(&x.to_le_bytes()),
            (Type::F64, Value::F64(x)) => self.fixed(&x.to_le_bytes()),
            (Type::Str, Value::Str(s)) => self.string(s)?,
            (Type::Path, Value::Path(p)) => {
                if !is_object_path(p) {
                    return Err(DbusError::InvalidValue("an invalid object path"));
                }
                self.string(p)?;
            }
            (Type::Sig, Value::Sig(s)) => self.signature(s)?,
            (Type::Array(element), Value::Bytes(bytes)) if **element == Type::Byte => {
                self.array(1, bytes.len(), |enc| {
                    enc.out.extend_from_slice(bytes);
                    Ok(())
                })?;
            }
            (Type::Array(element), Value::Array(sig, items))
                if **element != Type::Byte && sig.as_str() == element.signature() =>
            {
                self.array(element.alignment(), items.len(), |enc| {
                    items.iter().try_for_each(|item| enc.value(element, item))
                })?;
            }
            (Type::Dict(key_type, value_type), Value::Dict(key_sig, value_sig, entries))
                if key_sig.as_str() == key_type.signature()
                    && value_sig.as_str() == value_type.signature() =>
            {
                self.array(8, entries.len(), |enc| {
                    entries.iter().try_for_each(|(key, value)| {
                        enc.enter()?;
                        enc.align(8);
                        enc.value(key_type, key)?;
                        enc.value(value_type, value)?;
                        enc.depth -= 1;
                        Ok(())
                    })
                })?;
            }
            (Type::Struct(fields), Value::Struct(values)) if fields.len() == values.len() => {
                self.enter()?;
                self.align(8);
                for (field, value) in fields.iter().zip(values) {
                    self.value(field, value)?;
                }
                self.depth -= 1;
            }
            (Type::Variant, Value::Variant(inner)) => {
                self.enter()?;
                let sig = inner.signature()?;
                let types = sig.types()?;
                let [inner_type] = types.as_slice() else {
                    return Err(DbusError::TypeMismatch(sig.as_str().to_owned()));
                };
                self.signature(sig.as_str())?;
                self.value(inner_type, inner)?;
                self.depth -= 1;
            }
            _ => return Err(DbusError::TypeMismatch(t.signature())),
        }
        Ok(())
    }

    /// A fixed-size value aligned to its own size.
    fn fixed(&mut self, bytes: &[u8]) {
        self.align(bytes.len());
        self.out.extend_from_slice(bytes);
    }

    /// An array: its byte length, padding to the element alignment, then the elements `body` writes.
    fn array(
        &mut self,
        element_alignment: usize,
        count: usize,
        body: impl FnOnce(&mut Self) -> Result<(), DbusError>,
    ) -> Result<(), DbusError> {
        if count > MAX_ARRAY {
            return Err(too_large("array element count", count, MAX_ARRAY));
        }
        self.enter()?;
        self.u32(0);
        let length_at = self.out.len() - 4;
        self.align(element_alignment);
        let start = self.out.len();
        body(self)?;
        let len = self.out.len() - start;
        if len > MAX_MESSAGE {
            return Err(too_large("array length", len, MAX_MESSAGE));
        }
        let len = u32::try_from(len).map_err(|_| too_large("array length", len, MAX_MESSAGE))?;
        if let Some(slot) = self.out.get_mut(length_at..length_at + 4) {
            slot.copy_from_slice(&len.to_le_bytes());
        }
        self.depth -= 1;
        Ok(())
    }
}

/// Unmarshals values from untrusted bytes. Offsets count from `buf[0]`, the start of the message (or body).
pub(crate) struct Decoder<'a> {
    buf: &'a [u8],
    pos: usize,
    big_endian: bool,
    depth: usize,
    /// How many more values this decoder may build (the decode budget, [`MAX_VALUES`] per message).
    values_left: usize,
}

impl<'a> Decoder<'a> {
    /// A decoder reading `buf` from offset `pos`.
    pub(crate) fn new(buf: &'a [u8], pos: usize, big_endian: bool) -> Self {
        Self {
            buf,
            pos,
            big_endian,
            depth: 0,
            values_left: MAX_VALUES,
        }
    }

    /// How many more values this decoder may build.
    pub(crate) fn values_left(&self) -> usize {
        self.values_left
    }

    /// The current offset.
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// An error unless every byte was read.
    pub(crate) fn finish(&self) -> Result<(), DbusError> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(DbusError::Malformed("bytes left over after the values"))
        }
    }

    /// The next `n` bytes; `n` is checked against what remains before anything is read.
    fn take(&mut self, n: usize) -> Result<&'a [u8], DbusError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(DbusError::Truncated("a length past the end"))?;
        let bytes = self
            .buf
            .get(self.pos..end)
            .ok_or(DbusError::Truncated("a value runs past the end"))?;
        self.pos = end;
        Ok(bytes)
    }

    /// Skips padding to a multiple of `n`; the padding must be present and zero.
    pub(crate) fn align(&mut self, n: usize) -> Result<(), DbusError> {
        let padding = self.pos.next_multiple_of(n) - self.pos;
        if self.take(padding)?.iter().any(|&b| b != 0) {
            return Err(DbusError::Malformed("non-zero padding"));
        }
        Ok(())
    }

    fn enter(&mut self) -> Result<(), DbusError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(DbusError::TooDeep(MAX_DEPTH));
        }
        Ok(())
    }

    /// `N` bytes aligned to `N`, reordered to little-endian for `from_le_bytes`.
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], DbusError> {
        self.align(N)?;
        let mut bytes: [u8; N] = self
            .take(N)?
            .try_into()
            .map_err(|_| DbusError::Truncated("a value runs past the end"))?;
        if self.big_endian {
            bytes.reverse();
        }
        Ok(bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, DbusError> {
        self.fixed::<4>().map(u32::from_le_bytes)
    }

    /// A string's bytes (`s` or `o`): length, bytes, NUL. The length is bounded by the bytes present.
    fn string(&mut self) -> Result<String, DbusError> {
        let len = self.u32()?;
        let len = usize::try_from(len)
            .map_err(|_| DbusError::Truncated("a string length past the end"))?;
        let bytes = self.take(len)?;
        self.terminated_text(bytes)
    }

    /// A signature (`g`): one length byte, bytes, NUL; validated.
    fn signature(&mut self) -> Result<Signature, DbusError> {
        let [len] = self.fixed::<1>()?;
        let bytes = self.take(usize::from(len))?;
        let text = self.terminated_text(bytes)?;
        Signature::parse(&text).map_err(|e| match e {
            DbusError::UnsupportedType(c) => DbusError::UnsupportedType(c),
            _ => DbusError::Malformed("an invalid signature"),
        })
    }

    fn terminated_text(&mut self, bytes: &[u8]) -> Result<String, DbusError> {
        if self.take(1)? != [0] {
            return Err(DbusError::Malformed("a string without its NUL terminator"));
        }
        if bytes.contains(&0) {
            return Err(DbusError::Malformed("a string holding NUL"));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DbusError::Malformed("a string that is not UTF-8"))?;
        Ok(text.to_owned())
    }

    /// Unmarshals one value of type `t`, counting it against the budget before reading it.
    pub(crate) fn value(&mut self, t: &Type) -> Result<Value, DbusError> {
        self.values_left = self
            .values_left
            .checked_sub(1)
            .ok_or(DbusError::TooManyValues(MAX_VALUES))?;
        Ok(match t {
            Type::Byte => {
                let [b] = self.fixed()?;
                Value::Byte(b)
            }
            Type::Bool => match self.u32()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(DbusError::Malformed("a boolean other than 0 or 1")),
            },
            Type::I16 => Value::I16(i16::from_le_bytes(self.fixed()?)),
            Type::U16 => Value::U16(u16::from_le_bytes(self.fixed()?)),
            Type::I32 => Value::I32(i32::from_le_bytes(self.fixed()?)),
            Type::U32 => Value::U32(self.u32()?),
            Type::I64 => Value::I64(i64::from_le_bytes(self.fixed()?)),
            Type::U64 => Value::U64(u64::from_le_bytes(self.fixed()?)),
            Type::F64 => Value::F64(f64::from_le_bytes(self.fixed()?)),
            Type::Str => Value::Str(self.string()?),
            Type::Path => {
                let p = self.string()?;
                if !is_object_path(&p) {
                    return Err(DbusError::Malformed("an invalid object path"));
                }
                Value::Path(p)
            }
            Type::Sig => Value::Sig(self.signature()?.as_str().to_owned()),
            Type::Array(element) if **element == Type::Byte => Value::Bytes(self.bytes()?),
            Type::Array(element) => {
                let items = self.array(element.alignment(), |d| d.value(element))?;
                Value::Array(Signature::of(element), items)
            }
            Type::Dict(key_type, value_type) => {
                let entries = self.array(8, |d| {
                    d.enter()?;
                    d.align(8)?;
                    let key = d.value(key_type)?;
                    let value = d.value(value_type)?;
                    d.depth -= 1;
                    Ok((key, value))
                })?;
                Value::Dict(Signature::of(key_type), Signature::of(value_type), entries)
            }
            Type::Struct(fields) => {
                self.enter()?;
                self.align(8)?;
                let values = fields
                    .iter()
                    .map(|f| self.value(f))
                    .collect::<Result<Vec<_>, _>>()?;
                self.depth -= 1;
                Value::Struct(values)
            }
            Type::Variant => {
                self.enter()?;
                let sig = self.signature()?;
                let types = sig.types()?;
                let [inner] = types.as_slice() else {
                    return Err(DbusError::Malformed(
                        "a variant signature that is not one complete type",
                    ));
                };
                let value = self.value(inner)?;
                self.depth -= 1;
                Value::Variant(Box::new(value))
            }
        })
    }

    /// An `ay`: the byte length, then the bytes. The length is checked against [`MAX_ARRAY`] and against the bytes
    /// present before the bytes are copied, so nothing is allocated from an untrusted length.
    fn bytes(&mut self) -> Result<Vec<u8>, DbusError> {
        let len = usize::try_from(self.u32()?).unwrap_or(usize::MAX);
        if len > MAX_ARRAY {
            return Err(too_large("array element count", len, MAX_ARRAY));
        }
        self.enter()?;
        let bytes = self.take(len)?.to_vec();
        self.depth -= 1;
        Ok(bytes)
    }

    /// An array: the byte length (capped, and bounded by the bytes present), padding to the element alignment,
    /// then elements read by `element` until exactly that many bytes are consumed. Elements are read from a view
    /// that ends where the array does, so none can run past it.
    fn array<T>(
        &mut self,
        element_alignment: usize,
        mut element: impl FnMut(&mut Self) -> Result<T, DbusError>,
    ) -> Result<Vec<T>, DbusError> {
        let len = usize::try_from(self.u32()?).unwrap_or(usize::MAX);
        if len > MAX_MESSAGE {
            return Err(too_large("array length", len, MAX_MESSAGE));
        }
        self.enter()?;
        self.align(element_alignment)?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or(DbusError::Truncated("an array runs past the end"))?;
        let view = self
            .buf
            .get(..end)
            .ok_or(DbusError::Truncated("an array runs past the end"))?;
        let whole = std::mem::replace(&mut self.buf, view);
        let mut items = Vec::new();
        let result = loop {
            if self.pos == end {
                break Ok(());
            }
            if items.len() == MAX_ARRAY {
                break Err(too_large("array element count", MAX_ARRAY + 1, MAX_ARRAY));
            }
            match element(self) {
                Ok(item) => items.push(item),
                Err(e) => break Err(e),
            }
        };
        self.buf = whole;
        result?;
        self.depth -= 1;
        Ok(items)
    }
}
