//! Reads CBOR into serde types, straight from a slice.
//!
//! Most of a structure is floats. `ciborium` reads from any source a few bytes
//! at a time, which takes several times as long for each of them, and it could
//! not read a packed structure, whose floats are apart from the rest. The two
//! accept the same, but this refuses tags and names stored as bytes, as nothing
//! here has a use for them, and the longer form of null and its like, which
//! CBOR does not allow. It takes an integer for a float, which JSON makes of
//! some.
//!
//! Whatever is generic here is compiled for every type there is to read, so it
//! does no more than hand a visitor what others read: each method of the
//! deserializer calls the one or two methods of a visitor that fit, never
//! [`Reader::visit`], which knows all of them.
//!
//! To tell the variants of an enum apart by a tag or by their fields, serde
//! holds the item back in a type of its own, and reads the variant from that
//! with as much code again. What a model or a scene consists of is read as a
//! struct of all that any variant has, and turned into the variant after.

use std::borrow::Cow;

use serde::de::{
    self, Deserialize as _, DeserializeSeed, Visitor,
    value::{SeqAccessDeserializer, SeqDeserializer},
};

use super::pack::Floats;

/// Why CBOR could not be read.
///
/// A pointer, so that no result is larger for it.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct Error(Box<Reason>);

#[derive(Debug, thiserror::Error)]
enum Reason {
    #[error("it ends in the middle of an item")]
    CutShort,
    #[error("a syntax error at byte {0}")]
    Syntax(usize),
    #[error("it nests more than {MOST_NESTED} levels deep")]
    TooDeep,
    #[error("{0}")]
    Other(String),
}

impl From<Reason> for Error {
    #[cold]
    fn from(reason: Reason) -> Self {
        Self(Box::new(reason))
    }
}

impl de::Error for Error {
    #[cold]
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Reason::Other(message.to_string()).into()
    }
}

const MOST_NESTED: u32 = 256;

pub(super) const HALF: u8 = 0xf9;
pub(super) const SINGLE: u8 = 0xfa;
const DOUBLE: u8 = 0xfb;
const LONG_SIMPLE: u8 = 0xf8;

const FALSE: u8 = 20;
const TRUE: u8 = 21;
const NULL: u8 = 22;
const UNDEFINED: u8 = 23;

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
            (Some(floats), _) => floats.next(head).ok_or_else(cut_short)?,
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
            _ => return Err(Reason::Syntax(at).into()),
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
            _ => return Err(Reason::Syntax(at).into()),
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
                    _ => return Err(Reason::Syntax(at).into()),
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

    fn text(&mut self, len: Option<u64>) -> Result<Cow<'de, str>, Error> {
        let at = self.offset();
        let text = match self.string(len, true)? {
            Cow::Borrowed(bytes) => str::from_utf8(bytes).ok().map(Cow::Borrowed),
            Cow::Owned(bytes) => String::from_utf8(bytes).ok().map(Cow::Owned),
        };
        text.ok_or_else(|| Reason::Syntax(at).into())
    }

    /// The next item, if it is text.
    #[inline(never)]
    fn next_text(&mut self) -> Result<Cow<'de, str>, Error> {
        match self.head()? {
            Head::Text(len) => self.text(len),
            _ => Err(expected("text")),
        }
    }

    /// Goes into the next item, if it is a map.
    #[inline(never)]
    fn next_map(&mut self) -> Result<Contents<'_, 'de>, Error> {
        match self.head()? {
            Head::Map(left) => self.enter(left),
            _ => Err(expected("map")),
        }
    }

    /// The next item, if it is an integer.
    #[inline(never)]
    fn next_integer(&mut self) -> Result<Integer, Error> {
        match self.head()? {
            Head::Unsigned(value) => Ok(Integer::Unsigned(value)),
            Head::Negative(value) => Ok(Integer::Negative(value)),
            _ => Err(expected("integer")),
        }
    }

    /// The next item, if it is a number.
    #[inline(never)]
    fn next_number(&mut self) -> Result<f64, Error> {
        Ok(match self.head()? {
            Head::Float(value) => value.into(),
            Head::Double(value) => value,
            Head::Unsigned(value) => value as f64,
            Head::Negative(value) => -1.0 - value as f64,
            _ => return Err(expected("number")),
        })
    }

    /// The next item, if it is an array of numbers.
    fn next_floats(&mut self) -> Result<Vec<f32>, Error> {
        let Head::Array(len) = self.head()? else {
            return Err(expected("array"));
        };
        let mut contents = self.enter(len)?;
        let len = contents.hint().unwrap_or(0);
        let reader = &mut *contents.reader;
        // A number takes at least a byte.
        let mut floats = Vec::with_capacity(len.min(reader.rest.len()));
        if let Some(packed) = &mut reader.floats
            && let Some((heads, rest)) = reader.rest.split_at_checked(len)
            && heads.iter().all(|head| matches!(*head, HALF | SINGLE))
        {
            for head in heads {
                floats.push(packed.next(*head).ok_or_else(cut_short)?);
            }
            reader.rest = rest;
            contents.left = contents.left.map(|left| left - len as u64);
        }
        while contents.has_next()? {
            floats.push(match contents.reader.float()? {
                Some(float) => float,
                None => contents.reader.next_number()? as f32,
            });
        }
        Ok(floats)
    }

    /// Refuses a list of more than so many items next, of which what reads a
    /// tuple would leave the rest.
    fn check_length(&mut self, most: usize) -> Result<(), Error> {
        let before = self.rest;
        let head = self.head()?;
        self.rest = before;
        match head {
            Head::Array(Some(len)) if len > most as u64 => Err(expected("a shorter array")),
            _ => Ok(()),
        }
    }

    /// Goes one level further down, until what it answers is dropped.
    fn enter(&mut self, left: Option<u64>) -> Result<Contents<'_, 'de>, Error> {
        if self.nested == MOST_NESTED {
            return Err(Reason::TooDeep.into());
        }
        self.nested += 1;
        Ok(Contents { reader: self, left })
    }

    /// Visits the next item, whatever it is.
    fn visit<V: Visitor<'de>>(&mut self, head: Head, visitor: V) -> Result<V::Value, Error> {
        match head {
            Head::Unsigned(value) => visit_integer(Integer::Unsigned(value), visitor),
            Head::Negative(value) => visit_integer(Integer::Negative(value), visitor),
            Head::Bytes(len) => match self.string(len, false)? {
                Cow::Borrowed(bytes) => visitor.visit_borrowed_bytes(bytes),
                Cow::Owned(bytes) => visitor.visit_byte_buf(bytes),
            },
            Head::Text(len) => visit_text(self.text(len)?, visitor),
            Head::Array(len) => visitor.visit_seq(self.enter(len)?),
            Head::Map(len) => visitor.visit_map(self.enter(len)?),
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

enum Integer {
    Unsigned(u64),
    /// Stands for −1 less this.
    Negative(u64),
}

fn visit_integer<'de, V: Visitor<'de>>(value: Integer, visitor: V) -> Result<V::Value, Error> {
    match value {
        Integer::Unsigned(value) => visitor.visit_u64(value),
        Integer::Negative(value) => match i64::try_from(value) {
            Ok(value) => visitor.visit_i64(!value),
            Err(_) => visitor.visit_i128(!i128::from(value)),
        },
    }
}

fn visit_text<'de, V: Visitor<'de>>(text: Cow<'de, str>, visitor: V) -> Result<V::Value, Error> {
    match text {
        Cow::Borrowed(text) => visitor.visit_borrowed_str(text),
        Cow::Owned(text) => visitor.visit_string(text),
    }
}

/// By this name [`floats`] asks for a list of them.
const FLOATS: &str = "floats";

/// A list of floats, as most of a structure is. A [`Reader`] reads it whole,
/// several times faster than serde can ask for one after another.
pub(super) fn floats<'de, D: de::Deserializer<'de>>(deserializer: D) -> Result<Vec<f32>, D::Error> {
    struct List;

    impl<'de> Visitor<'de> for List {
        type Value = Vec<f32>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a list of numbers")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, list: A) -> Result<Vec<f32>, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(list))
        }
    }

    deserializer.deserialize_tuple_struct(FLOATS, 0, List)
}

#[cold]
fn cut_short() -> Error {
    Reason::CutShort.into()
}

#[cold]
fn expected(what: &str) -> Error {
    Reason::Other(format!("expected {what}")).into()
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

/// Methods that do what another does.
macro_rules! forward {
    ($($to:ident: $($from:ident)*,)*) => {$($(
        fn $from<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            self.$to(visitor)
        }
    )*)*};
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
        visitor.visit_f64(self.next_number()?)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visit_integer(self.next_integer()?, visitor)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.head()? {
            Head::Simple(value @ (FALSE | TRUE)) => visitor.visit_bool(value == TRUE),
            _ => Err(expected("bool")),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visit_text(self.next_text()?, visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        const SIMPLE: u8 = 7 << 5;
        match self.rest.first() {
            Some(&head) if [SIMPLE | NULL, SIMPLE | UNDEFINED].contains(&head) => {
                self.head()?;
                visitor.visit_none()
            }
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
            Head::Array(len) => visitor.visit_seq(self.enter(len)?),
            Head::Bytes(len) => {
                let bytes = self.string(len, false)?;
                visitor.visit_seq(SeqDeserializer::new(bytes.iter().copied()))
            }
            _ => Err(expected("array")),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Error> {
        self.check_length(len)?;
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        if name == FLOATS {
            let floats = self.next_floats()?;
            return visitor.visit_seq(SeqDeserializer::new(floats.into_iter()));
        }
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_map(self.next_map()?)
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
        visitor.visit_enum(self.enter(None)?)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    forward! {
        deserialize_i64: deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i128
            deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128,
        deserialize_str: deserialize_string deserialize_char deserialize_identifier,
    }

    serde::forward_to_deserialize_any! {
        bytes byte_buf unit unit_struct ignored_any
    }
}

/// What an array, a map or an enum holds.
struct Contents<'a, 'de> {
    reader: &'a mut Reader<'de>,
    /// Contents or entries still to come; `None` when a break ends them.
    left: Option<u64>,
}

impl Drop for Contents<'_, '_> {
    fn drop(&mut self) {
        self.reader.nested -= 1;
    }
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
        seed.deserialize(&mut *self.reader)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_seq(&mut *self.reader, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_map(&mut *self.reader, visitor)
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
                // JSON writes 1.0 as 1.
                (Ok(_), Err(theirs)) if theirs.to_string().contains("expected float") => {}
                // Theirs leaves the rest of a list that is too long for a tuple.
                (Err(ours), Ok(_)) if ours.to_string().contains("shorter array") => {}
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
    fn an_integer_is_read_where_a_float_is_wanted() {
        for (cbor, value) in [(&[0x07][..], 7.0), (&[0x20], -1.0), (&[0x38, 0x63], -100.0)] {
            assert_eq!(read::<f32>(cbor).unwrap(), value);
        }
    }

    #[test]
    fn a_list_of_floats_is_read_whole_whatever_its_numbers_are() {
        let read = |list: &[u8]| {
            let mut reader = Reader::new(list, None);
            floats(&mut reader).map(|floats| (floats, reader.rest.len()))
        };
        // 1.0 as half, 0.5 as single, -2.0 as double, 3 and -1.
        const NUMBERS: [u8; 19] = [
            0xf9, 0x3c, 0x00, 0xfa, 0x3f, 0x00, 0x00, 0x00, 0xfb, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0x03,
            0x20,
        ];
        let values = vec![1.0, 0.5, -2.0, 3.0, -1.0];
        for (start, end) in [
            (&[0x85][..], &[][..]),
            (&[0x98, 5], &[]),
            (&[0x9f], &[0xff]),
        ] {
            let list = [start, &NUMBERS, end].concat();
            for len in 0..list.len() {
                assert!(read(&list[..len]).is_err(), "cut to {len}");
            }
            let more = [&*list, &[0x01]].concat();
            assert_eq!(read(&more).unwrap(), (values.clone(), 1));
        }
        assert_eq!(read(&[0x80]).unwrap(), (vec![], 0));
        assert!(read(&[0x81, 0x61, b'x']).is_err());
        assert!(read(&[0x01]).is_err());

        let json = serde_json::json!([1, 0.5, -2.0]);
        assert_eq!(floats(json).unwrap(), [1.0, 0.5, -2.0]);
    }

    #[test]
    fn a_tuple_takes_a_list_of_its_length_only() {
        for len in 0..5u8 {
            let list = [&[0x80 | len][..], &[1; 4][..len.into()]].concat();
            assert_eq!(read::<[f32; 2]>(&list).is_ok(), len == 2, "{len}");
            assert_eq!(read::<glam::Vec2>(&list).is_ok(), len == 2, "{len}");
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
        let error = read::<Value>(&deep(MOST_NESTED as usize + 1)).unwrap_err();
        assert!(matches!(*error.0, Reason::TooDeep), "{error}");
    }
}
