//! Reads CBOR into serde types, straight from a slice.
//!
//! Most of a structure is floats. `ciborium` reads from any source a few bytes
//! at a time, which takes several times as long for each of them, and it could
//! not read a packed structure, whose floats are apart from the rest. The two
//! accept the same, but this refuses tags, as nothing here has a use for one,
//! and the longer form of null and its like, which CBOR does not allow.

use std::{borrow::Cow, io};

use serde::de::{self, DeserializeSeed, Visitor, value::SeqDeserializer};

use super::pack::Floats;

pub(super) type Error = ciborium::de::Error<io::Error>;

const MOST_NESTED: u32 = 256;

pub(super) const HALF: u8 = 0xf9;
pub(super) const SINGLE: u8 = 0xfa;
const DOUBLE: u8 = 0xfb;
const LONG_SIMPLE: u8 = 0xf8;

/// The start of an item. A length is `None` when a break ends it.
enum Head {
    Unsigned(u64),
    Negative(u64),
    Bytes(Option<u64>),
    Text(Option<u64>),
    Array(Option<u64>),
    Map(Option<u64>),
    Tag,
    Simple(u8),
    Float(f32),
    Double(f64),
    Break,
}

pub(super) struct Reader<'de> {
    rest: &'de [u8],
    /// Of a packed structure; otherwise each float follows its head.
    floats: Option<Floats<'de>>,
    len: usize,
    nested: u32,
}

impl<'de> Reader<'de> {
    pub(super) const fn new(cbor: &'de [u8], floats: Option<Floats<'de>>) -> Self {
        Self {
            rest: cbor,
            floats,
            len: cbor.len(),
            nested: 0,
        }
    }

    fn bytes<const LEN: usize>(&mut self) -> Result<[u8; LEN], Error> {
        let (bytes, rest) = self.rest.split_first_chunk().ok_or_else(cut_short)?;
        self.rest = rest;
        Ok(*bytes)
    }

    const fn offset(&self) -> usize {
        self.len - self.rest.len()
    }

    /// The next item if it is a float no wider than `f32`, as almost all are.
    #[inline]
    fn float(&mut self) -> Result<Option<f32>, Error> {
        let Some((&head @ (HALF | SINGLE), rest)) = self.rest.split_first() else {
            return Ok(None);
        };
        self.rest = rest;
        let float = match (&mut self.floats, head) {
            (Some(floats), HALF) => floats.half().ok_or_else(cut_short)?,
            (Some(floats), _) => floats.single().ok_or_else(cut_short)?,
            (None, HALF) => half_to_f32(u16::from_be_bytes(self.bytes()?)),
            (None, _) => f32::from_be_bytes(self.bytes()?),
        };
        Ok(Some(float))
    }

    fn head(&mut self) -> Result<Head, Error> {
        if let Some(float) = self.float()? {
            return Ok(Head::Float(float));
        }
        if let Some(floats) = &mut self.floats {
            floats.end_run();
        }
        let at = self.offset();
        let [first] = self.bytes()?;
        let argument = match first & 0x1f {
            small @ 0..24 => Some(u64::from(small)),
            24 => Some(u64::from(self.bytes::<1>()?[0])),
            25 => Some(u64::from(u16::from_be_bytes(self.bytes()?))),
            26 => Some(u64::from(u32::from_be_bytes(self.bytes()?))),
            27 => Some(u64::from_be_bytes(self.bytes()?)),
            31 => None,
            _ => return Err(Error::Syntax(at)),
        };
        Ok(match (first >> 5, argument) {
            (0, Some(value)) => Head::Unsigned(value),
            (1, Some(value)) => Head::Negative(value),
            (2, len) => Head::Bytes(len),
            (3, len) => Head::Text(len),
            (4, len) => Head::Array(len),
            (5, len) => Head::Map(len),
            (6, Some(_)) => Head::Tag,
            (7, None) => Head::Break,
            (7, Some(bits)) if first == DOUBLE => Head::Double(f64::from_bits(bits)),
            // CBOR reserves the longer form for the values that need it.
            (7, Some(value)) if first != LONG_SIMPLE || value >= 32 => Head::Simple(value as u8),
            _ => return Err(Error::Syntax(at)),
        })
    }

    /// The `len` bytes of a string, or its pieces up to a break, put together.
    fn string(&mut self, len: Option<u64>, text: bool) -> Result<Cow<'de, [u8]>, Error> {
        let Some(len) = len else {
            let mut whole = Vec::new();
            loop {
                let at = self.offset();
                let len = match self.head()? {
                    Head::Break => return Ok(Cow::Owned(whole)),
                    Head::Text(Some(len)) if text => len,
                    Head::Bytes(Some(len)) if !text => len,
                    _ => return Err(Error::Syntax(at)),
                };
                whole.extend_from_slice(self.take(len)?);
            }
        };
        Ok(Cow::Borrowed(self.take(len)?))
    }

    fn take(&mut self, len: u64) -> Result<&'de [u8], Error> {
        let len = usize::try_from(len).map_err(|_| cut_short())?;
        let (taken, rest) = self.rest.split_at_checked(len).ok_or_else(cut_short)?;
        self.rest = rest;
        Ok(taken)
    }

    fn visit_text<V: Visitor<'de>>(
        &mut self,
        len: Option<u64>,
        visitor: V,
    ) -> Result<V::Value, Error> {
        let at = self.offset();
        match self.string(len, true)? {
            Cow::Borrowed(bytes) => match str::from_utf8(bytes) {
                Ok(text) => visitor.visit_borrowed_str(text),
                Err(_) => Err(Error::Syntax(at)),
            },
            Cow::Owned(bytes) => match String::from_utf8(bytes) {
                Ok(text) => visitor.visit_string(text),
                Err(_) => Err(Error::Syntax(at)),
            },
        }
    }

    /// Reads what `within` takes one level further down.
    fn nest<T>(
        &mut self,
        left: Option<u64>,
        within: impl FnOnce(Contents<'_, 'de>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.nested == MOST_NESTED {
            return Err(Error::RecursionLimitExceeded);
        }
        self.nested += 1;
        let read = within(Contents { reader: self, left });
        self.nested -= 1;
        read
    }

    /// Visits the next item if its head is one of `kind`. A visitor may well
    /// take others, such as an array for a struct.
    fn visit_only<V: Visitor<'de>>(
        &mut self,
        visitor: V,
        kind: &str,
        is_kind: impl Fn(&Head) -> bool,
    ) -> Result<V::Value, Error> {
        let head = self.head()?;
        if is_kind(&head) {
            self.visit(head, visitor)
        } else {
            Err(expected(kind))
        }
    }

    fn visit<V: Visitor<'de>>(&mut self, head: Head, visitor: V) -> Result<V::Value, Error> {
        const FALSE: u8 = 20;
        const TRUE: u8 = 21;
        const NULL: u8 = 22;
        const UNDEFINED: u8 = 23;

        match head {
            Head::Unsigned(value) => visitor.visit_u64(value),
            Head::Negative(value) => match i64::try_from(value) {
                Ok(value) => visitor.visit_i64(!value),
                Err(_) => visitor.visit_i128(!i128::from(value)),
            },
            Head::Bytes(len) => match self.string(len, false)? {
                Cow::Borrowed(bytes) => visitor.visit_borrowed_bytes(bytes),
                Cow::Owned(bytes) => visitor.visit_byte_buf(bytes),
            },
            Head::Text(len) => self.visit_text(len, visitor),
            Head::Array(len) => self.nest(len, |items| visitor.visit_seq(items)),
            Head::Map(len) => self.nest(len, |items| visitor.visit_map(items)),
            Head::Float(value) => visitor.visit_f32(value),
            Head::Double(value) => visitor.visit_f64(value),
            Head::Simple(FALSE) => visitor.visit_bool(false),
            Head::Simple(TRUE) => visitor.visit_bool(true),
            Head::Simple(NULL | UNDEFINED) => visitor.visit_none(),
            Head::Simple(_) => Err(expected("a known simple value")),
            Head::Tag | Head::Break => Err(expected("an item")),
        }
    }
}

fn cut_short() -> Error {
    Error::Io(io::ErrorKind::UnexpectedEof.into())
}

fn expected(what: &str) -> Error {
    de::Error::custom(format_args!("expected {what}"))
}

pub(super) fn half_to_f32(bits: u16) -> f32 {
    /// 2^112, between the two exponent biases.
    const REBIAS: f32 = f32::from_bits(0x7780_0000);
    const INFINITY: u32 = 0x7c00 << 13;
    let sign = u32::from(bits & 0x8000) << 16;
    let rest = u32::from(bits & 0x7fff) << 13;
    let magnitude = if rest < INFINITY {
        (f32::from_bits(rest) * REBIAS).to_bits()
    } else {
        rest | 0x7f80_0000
    };
    f32::from_bits(magnitude | sign)
}

impl<'de> de::Deserializer<'de> for &mut Reader<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let head = self.head()?;
        self.visit(head, visitor)
    }

    #[inline]
    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_f64(visitor)
    }

    #[inline]
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if let Some(value) = self.float()? {
            return visitor.visit_f32(value);
        }
        self.visit_only(visitor, "float", |head| {
            matches!(head, Head::Float(_) | Head::Double(_))
        })
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.visit_only(visitor, "text", |head| matches!(head, Head::Text(_)))
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.rest.first() {
            // Null and undefined.
            Some(0xf6 | 0xf7) => self.deserialize_any(visitor),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    /// Bytes are a list of numbers too.
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.head()? {
            head @ Head::Array(_) => self.visit(head, visitor),
            Head::Bytes(len) => {
                let bytes = self.string(len, false)?;
                visitor.visit_seq(SeqDeserializer::new(bytes.iter().copied()))
            }
            _ => Err(expected("array")),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.visit_only(visitor, "map", |head| matches!(head, Head::Map(_)))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_map(visitor)
    }

    /// The variant's name, or a map from it to what it holds.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let before = self.rest;
        match self.head()? {
            Head::Map(Some(1)) => {}
            Head::Text(_) => self.rest = before,
            _ => return Err(expected("enum")),
        }
        self.nest(None, |items| visitor.visit_enum(items))
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 char bytes byte_buf unit
        unit_struct identifier ignored_any
    }
}

/// What an array, a map or an enum holds.
struct Contents<'a, 'de> {
    reader: &'a mut Reader<'de>,
    /// Contents or entries still to come; `None` when a break ends them.
    left: Option<u64>,
}

impl Contents<'_, '_> {
    #[inline]
    fn has_next(&mut self) -> Result<bool, Error> {
        const BREAK: u8 = 0xff;
        if let Some(left) = &mut self.left {
            let more = *left > 0;
            *left = left.saturating_sub(1);
            return Ok(more);
        }
        let more = self.reader.rest.first() != Some(&BREAK);
        if !more {
            self.reader.head()?;
        }
        Ok(more)
    }

    fn hint(&self) -> Option<usize> {
        usize::try_from(self.left?).ok()
    }
}

impl<'de> de::SeqAccess<'de> for Contents<'_, 'de> {
    type Error = Error;

    #[inline]
    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Error> {
        if !self.has_next()? {
            return Ok(None);
        }
        seed.deserialize(&mut *self.reader).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        self.hint()
    }
}

impl<'de> de::MapAccess<'de> for Contents<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Error> {
        if !self.has_next()? {
            return Ok(None);
        }
        seed.deserialize(&mut *self.reader).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Error> {
        seed.deserialize(&mut *self.reader)
    }

    fn size_hint(&self) -> Option<usize> {
        self.hint()
    }
}

impl<'de> de::EnumAccess<'de> for Contents<'_, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self), Error> {
        Ok((seed.deserialize(&mut *self.reader)?, self))
    }
}

impl<'de> de::VariantAccess<'de> for Contents<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Error> {
        seed.deserialize(self.reader)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_seq(self.reader, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_map(self.reader, visitor)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use ciborium::Value;
    use serde::Deserialize;

    use super::super::{ClmBindingValues, ClmCell, ClmExtension, ClmMesh, ClmSlot, cbor_into};
    use super::*;

    /// Equal down to the bits of every float.
    pub fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
            }
            (Value::Map(a), Value::Map(b)) => {
                let entry = |(a, b): (&(Value, Value), &(Value, Value))| {
                    same(&a.0, &b.0) && same(&a.1, &b.1)
                };
                a.len() == b.len() && a.iter().zip(b).all(entry)
            }
            (a, b) => a == b,
        }
    }

    fn read<'de, T: Deserialize<'de>>(cbor: &'de [u8]) -> Result<T, Error> {
        T::deserialize(&mut Reader::new(cbor, None))
    }

    #[test]
    fn halves_widen_exactly() {
        for bits in 0..=u16::MAX {
            let cbor = [&[HALF][..], &bits.to_be_bytes()].concat();
            let theirs: f64 = ciborium::from_reader(&cbor[..]).unwrap();
            let ours = f64::from(half_to_f32(bits));
            assert_eq!(ours.to_bits(), theirs.to_bits(), "{bits:#x}");
        }
    }

    /// Every pair of first bytes, before items that can fill whatever they
    /// start.
    #[test]
    fn what_ciborium_reads_is_read_the_same_and_nothing_else() {
        fn check<T: for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(cbor: &[u8]) {
            let theirs = ciborium::from_reader::<T, _>(cbor);
            let ours = read::<T>(cbor);
            let what = std::any::type_name::<T>();
            match (&ours, &theirs) {
                (Ok(ours), Ok(theirs)) => {
                    assert_eq!(
                        format!("{ours:?}"),
                        format!("{theirs:?}"),
                        "{what} {cbor:x?}"
                    );
                }
                (Err(_), Err(_)) => {}
                _ => panic!("{what} {cbor:x?}: {ours:?} for {theirs:?}"),
            }
        }
        const FILL: [u8; 24] = [
            0x01, 0x02, 0xf9, 0x3c, 0x00, 0x61, b'x', 0x03, 0xfa, 0x3f, 0x80, 0x00, 0x00, 0x61,
            b'y', 0x04, 0xf6, 0x80, 0xff, 0xff, 0x05, 0xff, 0x06, 0xff,
        ];
        for first in 0..=u8::MAX {
            for second in 0..=u8::MAX {
                let tagged = first >> 5 == 6 || second >> 5 == 6;
                if tagged || (first == LONG_SIMPLE && second < 32) {
                    continue;
                }
                let cbor = [&[first, second][..], &FILL].concat();
                check::<Value>(&cbor);
                check::<f32>(&cbor);
                check::<Option<u16>>(&cbor);
                check::<i64>(&cbor);
                check::<bool>(&cbor);
                check::<String>(&cbor);
                check::<Vec<f32>>(&cbor);
                check::<(u8, u8)>(&cbor);
                check::<std::collections::BTreeMap<u8, Value>>(&cbor);
            }
        }
    }

    #[test]
    fn tags_are_refused() {
        assert!(read::<f32>(&[0xc1, 0xf9, 0x3c, 0x00]).is_err());
        assert!(read::<Vec<f32>>(&[0xc1, 0x80]).is_err());
        assert!(read::<ClmExtension>(b"\xa1\x64json\xc0\x61x").is_err());
    }

    #[test]
    fn enums_and_structs_keep_ciboriums_shapes() {
        fn check<T: serde::Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
            value: &T,
        ) {
            let mut cbor = Vec::new();
            cbor_into(value, &mut cbor).unwrap();
            assert_eq!(read::<T>(&cbor).unwrap(), *value);
            for len in 0..cbor.len() {
                assert!(read::<T>(&cbor[..len]).is_err(), "cut to {len}");
            }
        }
        check(&ClmMesh::default());
        check(&ClmBindingValues::Opacity(super::super::ClmCells {
            cells: vec![ClmCell {
                x: 1,
                y: 2,
                value: 0.1,
            }],
        }));
        check(&ClmExtension::Json(serde_json::json!({
            "a": [1, -2, 0.5, null, true, "text"],
            "b": {"c": 18_446_744_073_709_551_615_u64},
        })));
        // A struct is a map, never a list of its fields in order.
        assert!(read::<ClmSlot>(&[0x82, 0x61, b'a', 0xf6]).is_err());
    }

    #[test]
    fn nesting_ends_somewhere() {
        let deep = |levels: usize| [vec![0x81; levels], vec![0x01]].concat();
        assert!(read::<Value>(&deep(MOST_NESTED as usize)).is_ok());
        assert!(matches!(
            read::<Value>(&deep(MOST_NESTED as usize + 1)),
            Err(Error::RecursionLimitExceeded)
        ));
    }
}
