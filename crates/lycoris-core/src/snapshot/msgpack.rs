//! The snapshot wire format: MessagePack, written and read by a serializer
//! and deserializer built for small generated code.
//!
//! The layout is rmp-serde's named one: a struct is a map from field name to
//! value, a sequence or tuple an array, `None` and `()` nil, `Some` and a
//! newtype struct their inner value, a unit struct an empty array, a unit
//! variant its name, any other variant a one-entry map from its name to its
//! data, and a 128-bit integer its 16 big-endian bytes. Integers take their
//! smallest form; floats keep their exact bits.
//!
//! Serde generates each type's (de)serializer once per format, in the crate
//! that asks for it, so whatever a format does per request is repeated for
//! each of the engine's ~1,700 types. A general deserializer answers every
//! request by dispatching on the next marker to any visitor method, which
//! generates a struct visitor's `visit_seq` and all its rejection paths next
//! to its `visit_map`. This reader answers each request with the one visitor
//! method that request can meet in a snapshot (a struct is always a map) and
//! keeps the byte work in plain functions.
use serde::{
    de::{self, DeserializeSeed, Visitor},
    ser::{self, Serialize},
};
use std::fmt;

/// An encode or decode failure.
#[derive(Debug)]
pub(super) struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

impl de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

type Result<T> = std::result::Result<T, Error>;

#[cold]
fn fail(message: &str) -> Error {
    Error(message.to_owned())
}

#[cold]
fn unexpected(marker: u8, expected: &str) -> Error {
    Error(format!(
        "snapshot holds marker {marker:#04x} where {expected} belongs"
    ))
}

// ----------------------------------------------------------------- writing --

/// Writes one snapshot into `out`.
#[derive(Default)]
pub(super) struct Writer {
    pub(super) out: Vec<u8>,
}

impl Writer {
    fn uint(&mut self, value: u64) {
        if value < 0x80 {
            self.out.push(value as u8);
        } else if value <= 0xff {
            self.out.extend_from_slice(&[0xcc, value as u8]);
        } else if value <= 0xffff {
            self.out.push(0xcd);
            self.out.extend_from_slice(&(value as u16).to_be_bytes());
        } else if value <= 0xffff_ffff {
            self.out.push(0xce);
            self.out.extend_from_slice(&(value as u32).to_be_bytes());
        } else {
            self.out.push(0xcf);
            self.out.extend_from_slice(&value.to_be_bytes());
        }
    }

    fn sint(&mut self, value: i64) {
        if value >= 0 {
            self.uint(value as u64);
        } else if value >= -32 {
            self.out.push(value as u8);
        } else if value >= i64::from(i8::MIN) {
            self.out.extend_from_slice(&[0xd0, value as u8]);
        } else if value >= i64::from(i16::MIN) {
            self.out.push(0xd1);
            self.out.extend_from_slice(&(value as i16).to_be_bytes());
        } else if value >= i64::from(i32::MIN) {
            self.out.push(0xd2);
            self.out.extend_from_slice(&(value as i32).to_be_bytes());
        } else {
            self.out.push(0xd3);
            self.out.extend_from_slice(&value.to_be_bytes());
        }
    }

    /// A length header: the fix form below `fix_limit`, then the 8-bit
    /// (`wide[0]`, 0 for none), 16-bit and 32-bit forms.
    fn header(&mut self, len: usize, fix: u8, fix_limit: usize, wide: [u8; 3]) -> Result<()> {
        let long = u32::try_from(len).map_err(|_| fail("snapshot value is too long"))?;
        if len < fix_limit {
            self.out.push(fix | len as u8);
        } else if wide[0] != 0 && len <= 0xff {
            self.out.extend_from_slice(&[wide[0], len as u8]);
        } else if len <= 0xffff {
            self.out.push(wide[1]);
            self.out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            self.out.push(wide[2]);
            self.out.extend_from_slice(&long.to_be_bytes());
        }
        Ok(())
    }

    fn str(&mut self, value: &str) -> Result<()> {
        self.header(value.len(), 0xa0, 32, [0xd9, 0xda, 0xdb])?;
        self.out.extend_from_slice(value.as_bytes());
        Ok(())
    }

    fn bin(&mut self, value: &[u8]) -> Result<()> {
        self.header(value.len(), 0, 0, [0xc4, 0xc5, 0xc6])?;
        self.out.extend_from_slice(value);
        Ok(())
    }

    fn array(&mut self, len: usize) -> Result<()> {
        self.header(len, 0x90, 16, [0, 0xdc, 0xdd])
    }

    fn map(&mut self, len: usize) -> Result<()> {
        self.header(len, 0x80, 16, [0, 0xde, 0xdf])
    }

    /// Start a one-entry variant map: `{variant: data}`.
    fn variant(&mut self, variant: &str) -> Result<()> {
        self.map(1)?;
        self.str(variant)
    }
}

/// A sequence, tuple, map or struct being written.
pub(super) struct Compound<'a> {
    writer: &'a mut Writer,
    /// A sequence or map whose length was not given up front: where its
    /// header goes, how many entries it has so far, and whether it is a map.
    unsized_at: Option<(usize, usize, bool)>,
}

impl<'a> Compound<'a> {
    fn sized(writer: &'a mut Writer) -> Self {
        Self {
            writer,
            unsized_at: None,
        }
    }

    fn open(writer: &'a mut Writer, len: Option<usize>, map: bool) -> Result<Self> {
        match len {
            Some(len) if map => writer.map(len)?,
            Some(len) => writer.array(len)?,
            None => {
                let start = writer.out.len();
                return Ok(Self {
                    writer,
                    unsized_at: Some((start, 0, map)),
                });
            }
        }
        Ok(Self::sized(writer))
    }

    fn count(&mut self) {
        if let Some((_, count, _)) = &mut self.unsized_at {
            *count += 1;
        }
    }

    fn element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.count();
        value.serialize(&mut *self.writer)
    }

    fn field<T: ?Sized + Serialize>(&mut self, key: &str, value: &T) -> Result<()> {
        self.writer.str(key)?;
        value.serialize(&mut *self.writer)
    }

    /// Insert an unsized header now that the entry count is known.
    fn finish(self) -> Result<()> {
        let Some((start, count, map)) = self.unsized_at else {
            return Ok(());
        };
        let mut header = Writer::default();
        if map {
            header.map(count)?;
        } else {
            header.array(count)?;
        }
        let entries = self.writer.out.split_off(start);
        self.writer.out.extend_from_slice(&header.out);
        self.writer.out.extend_from_slice(&entries);
        Ok(())
    }
}

impl<'a> ser::Serializer for &'a mut Writer {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = Compound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = Compound<'a>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, value: bool) -> Result<()> {
        self.out.push(if value { 0xc3 } else { 0xc2 });
        Ok(())
    }

    fn serialize_i8(self, value: i8) -> Result<()> {
        self.sint(i64::from(value));
        Ok(())
    }

    fn serialize_i16(self, value: i16) -> Result<()> {
        self.sint(i64::from(value));
        Ok(())
    }

    fn serialize_i32(self, value: i32) -> Result<()> {
        self.sint(i64::from(value));
        Ok(())
    }

    fn serialize_i64(self, value: i64) -> Result<()> {
        self.sint(value);
        Ok(())
    }

    fn serialize_i128(self, value: i128) -> Result<()> {
        self.bin(&value.to_be_bytes())
    }

    fn serialize_u8(self, value: u8) -> Result<()> {
        self.uint(u64::from(value));
        Ok(())
    }

    fn serialize_u16(self, value: u16) -> Result<()> {
        self.uint(u64::from(value));
        Ok(())
    }

    fn serialize_u32(self, value: u32) -> Result<()> {
        self.uint(u64::from(value));
        Ok(())
    }

    fn serialize_u64(self, value: u64) -> Result<()> {
        self.uint(value);
        Ok(())
    }

    fn serialize_u128(self, value: u128) -> Result<()> {
        self.bin(&value.to_be_bytes())
    }

    fn serialize_f32(self, value: f32) -> Result<()> {
        self.out.push(0xca);
        self.out.extend_from_slice(&value.to_bits().to_be_bytes());
        Ok(())
    }

    fn serialize_f64(self, value: f64) -> Result<()> {
        self.out.push(0xcb);
        self.out.extend_from_slice(&value.to_bits().to_be_bytes());
        Ok(())
    }

    fn serialize_char(self, value: char) -> Result<()> {
        self.str(value.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, value: &str) -> Result<()> {
        self.str(value)
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<()> {
        self.bin(value)
    }

    fn serialize_none(self) -> Result<()> {
        self.out.push(0xc0);
        Ok(())
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.out.push(0xc0);
        Ok(())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.array(0)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.str(variant)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.variant(variant)?;
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Compound<'a>> {
        Compound::open(self, len, false)
    }

    fn serialize_tuple(self, len: usize) -> Result<Compound<'a>> {
        self.array(len)?;
        Ok(Compound::sized(self))
    }

    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a>> {
        self.array(len)?;
        Ok(Compound::sized(self))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a>> {
        self.variant(variant)?;
        self.array(len)?;
        Ok(Compound::sized(self))
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Compound<'a>> {
        Compound::open(self, len, true)
    }

    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Compound<'a>> {
        self.map(len)?;
        Ok(Compound::sized(self))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Compound<'a>> {
        self.variant(variant)?;
        self.map(len)?;
        Ok(Compound::sized(self))
    }
}

impl ser::SerializeSeq for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeTuple for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeTupleStruct for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeTupleVariant for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        self.element(value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<()> {
        self.element(key)
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<()> {
        value.serialize(&mut *self.writer)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeStruct for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl ser::SerializeStructVariant for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.field(key, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

// ----------------------------------------------------------------- reading --

/// Reads one snapshot.
pub(super) struct Reader<'de> {
    input: &'de [u8],
    position: usize,
}

enum Int {
    Unsigned(u64),
    Signed(i64),
}

enum Float {
    Single(f32),
    Double(f64),
}

impl<'de> Reader<'de> {
    pub(super) fn new(input: &'de [u8]) -> Self {
        Self { input, position: 0 }
    }

    /// Refuse bytes after the top-level value.
    pub(super) fn finish(&self) -> Result<()> {
        if self.position == self.input.len() {
            Ok(())
        } else {
            Err(fail("snapshot has bytes after its value"))
        }
    }

    fn peek(&self) -> Result<u8> {
        self.input
            .get(self.position)
            .copied()
            .ok_or_else(|| fail("snapshot ends early"))
    }

    fn byte(&mut self) -> Result<u8> {
        let byte = self.peek()?;
        self.position += 1;
        Ok(byte)
    }

    fn take(&mut self, len: usize) -> Result<&'de [u8]> {
        let bytes = self
            .position
            .checked_add(len)
            .and_then(|end| self.input.get(self.position..end))
            .ok_or_else(|| fail("snapshot ends early"))?;
        self.position += len;
        Ok(bytes)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        bytes.copy_from_slice(self.take(N)?);
        Ok(bytes)
    }

    fn int(&mut self) -> Result<Int> {
        let marker = self.byte()?;
        Ok(match marker {
            0x00..=0x7f => Int::Unsigned(u64::from(marker)),
            0xe0..=0xff => Int::Signed(i64::from(marker as i8)),
            0xcc => Int::Unsigned(u64::from(self.byte()?)),
            0xcd => Int::Unsigned(u64::from(u16::from_be_bytes(self.fixed()?))),
            0xce => Int::Unsigned(u64::from(u32::from_be_bytes(self.fixed()?))),
            0xcf => Int::Unsigned(u64::from_be_bytes(self.fixed()?)),
            0xd0 => Int::Signed(i64::from(self.byte()? as i8)),
            0xd1 => Int::Signed(i64::from(i16::from_be_bytes(self.fixed()?))),
            0xd2 => Int::Signed(i64::from(i32::from_be_bytes(self.fixed()?))),
            0xd3 => Int::Signed(i64::from_be_bytes(self.fixed()?)),
            _ => return Err(unexpected(marker, "an integer")),
        })
    }

    fn float(&mut self) -> Result<Float> {
        match self.byte()? {
            0xca => Ok(Float::Single(f32::from_bits(u32::from_be_bytes(
                self.fixed()?,
            )))),
            0xcb => Ok(Float::Double(f64::from_bits(u64::from_be_bytes(
                self.fixed()?,
            )))),
            marker => Err(unexpected(marker, "a float")),
        }
    }

    fn bool(&mut self) -> Result<bool> {
        match self.byte()? {
            0xc2 => Ok(false),
            0xc3 => Ok(true),
            marker => Err(unexpected(marker, "a bool")),
        }
    }

    /// `()` and unit structs: nil or an empty array.
    fn unit(&mut self) -> Result<()> {
        match self.byte()? {
            0xc0 | 0x90 => Ok(()),
            marker => Err(unexpected(marker, "a unit")),
        }
    }

    /// A length in 8 (`width` 0), 16 (1) or 32 (2) bits.
    fn wide_len(&mut self, width: u8) -> Result<usize> {
        Ok(match width {
            0 => usize::from(self.byte()?),
            1 => usize::from(u16::from_be_bytes(self.fixed()?)),
            _ => u32::from_be_bytes(self.fixed()?) as usize,
        })
    }

    fn str_bytes(&mut self) -> Result<&'de [u8]> {
        let marker = self.byte()?;
        let len = match marker {
            0xa0..=0xbf => usize::from(marker & 0x1f),
            0xd9..=0xdb => self.wide_len(marker - 0xd9)?,
            _ => return Err(unexpected(marker, "a string")),
        };
        self.take(len)
    }

    fn str(&mut self) -> Result<&'de str> {
        std::str::from_utf8(self.str_bytes()?).map_err(|_| fail("snapshot string is not UTF-8"))
    }

    fn bin(&mut self) -> Result<&'de [u8]> {
        let marker = self.byte()?;
        let len = match marker {
            0xc4..=0xc6 => self.wide_len(marker - 0xc4)?,
            _ => return Err(unexpected(marker, "binary")),
        };
        self.take(len)
    }

    fn wide<const N: usize>(&mut self) -> Result<[u8; N]> {
        <[u8; N]>::try_from(self.bin()?).map_err(|_| fail("snapshot integer has the wrong width"))
    }

    /// The entry count of an array (`values` 1) or map (`values` 2), checked
    /// against the bytes left: every value takes at least one.
    fn count(&mut self, fix: u8, wide: u8, values: usize) -> Result<usize> {
        let marker = self.byte()?;
        let len = if marker & 0xf0 == fix {
            usize::from(marker & 0x0f)
        } else if marker == wide {
            usize::from(u16::from_be_bytes(self.fixed()?))
        } else if marker == wide + 1 {
            u32::from_be_bytes(self.fixed()?) as usize
        } else {
            return Err(unexpected(
                marker,
                if values == 1 { "an array" } else { "a map" },
            ));
        };
        if len.saturating_mul(values) > self.input.len() - self.position {
            return Err(fail("snapshot ends early"));
        }
        Ok(len)
    }

    fn array_len(&mut self) -> Result<usize> {
        self.count(0x90, 0xdc, 1)
    }

    fn map_len(&mut self) -> Result<usize> {
        self.count(0x80, 0xde, 2)
    }

    /// Step over one value: an unknown field's, or anything a type ignores.
    fn skip(&mut self) -> Result<()> {
        let mut values = 1usize;
        while values > 0 {
            values -= 1;
            let marker = self.peek()?;
            match marker {
                0x00..=0x7f | 0xe0..=0xff | 0xc0 | 0xc2 | 0xc3 => self.position += 1,
                0xcc..=0xd3 => {
                    self.int()?;
                }
                0xca | 0xcb => {
                    self.float()?;
                }
                0xa0..=0xbf | 0xd9..=0xdb => {
                    self.str_bytes()?;
                }
                0xc4..=0xc6 => {
                    self.bin()?;
                }
                0x90..=0x9f | 0xdc | 0xdd => values = values.saturating_add(self.array_len()?),
                0x80..=0x8f | 0xde | 0xdf => {
                    values = values.saturating_add(self.map_len()?.saturating_mul(2));
                }
                _ => return Err(unexpected(marker, "a value")),
            }
        }
        Ok(())
    }

    fn visit_array<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let left = self.array_len()?;
        let mut access = Access { reader: self, left };
        let value = visitor.visit_seq(&mut access)?;
        access.done()?;
        Ok(value)
    }

    fn visit_map<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let left = self.map_len()?;
        let mut access = Access { reader: self, left };
        let value = visitor.visit_map(&mut access)?;
        access.done()?;
        Ok(value)
    }
}

macro_rules! integers {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            match self.int()? {
                Int::Unsigned(value) => visitor.visit_u64(value),
                Int::Signed(value) => visitor.visit_i64(value),
            }
        }
    )*};
}

macro_rules! floats {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            match self.float()? {
                Float::Single(value) => visitor.visit_f32(value),
                Float::Double(value) => visitor.visit_f64(value),
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Reader<'de> {
    type Error = Error;

    fn is_human_readable(&self) -> bool {
        false
    }

    /// Only types that buffer their input (internally tagged and untagged
    /// enums) ask for any value.
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.peek()? {
            0xc0 => {
                self.position += 1;
                visitor.visit_unit()
            }
            0xc2 | 0xc3 => visitor.visit_bool(self.bool()?),
            0xca | 0xcb => self.deserialize_f64(visitor),
            0xa0..=0xbf | 0xd9..=0xdb => visitor.visit_borrowed_str(self.str()?),
            0xc4..=0xc6 => visitor.visit_borrowed_bytes(self.bin()?),
            0x90..=0x9f | 0xdc | 0xdd => self.visit_array(visitor),
            0x80..=0x8f | 0xde | 0xdf => self.visit_map(visitor),
            _ => self.deserialize_i64(visitor),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_bool(self.bool()?)
    }

    integers!(
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
    );

    floats!(deserialize_f32 deserialize_f64);

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i128(i128::from_be_bytes(self.wide()?))
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u128(u128::from_be_bytes(self.wide()?))
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_str(self.str()?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_str(self.str()?)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_str(self.str()?)
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_str(self.str()?)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_bytes(self.bin()?)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_borrowed_bytes(self.bin()?)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.peek()? == 0xc0 {
            self.position += 1;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.unit()?;
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.unit()?;
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.visit_array(visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.visit_array(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.visit_array(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.visit_map(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.visit_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        let data = match self.peek()? {
            0xa0..=0xbf | 0xd9..=0xdb => false,
            _ if self.map_len()? == 1 => true,
            _ => return Err(fail("snapshot enum is not a one-entry map")),
        };
        visitor.visit_enum(Variant { reader: self, data })
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.skip()?;
        visitor.visit_unit()
    }
}

/// The entries of one array or map.
struct Access<'a, 'de> {
    reader: &'a mut Reader<'de>,
    left: usize,
}

impl Access<'_, '_> {
    /// A visitor that stops early read fewer entries than were written.
    fn done(&self) -> Result<()> {
        if self.left == 0 {
            Ok(())
        } else {
            Err(fail("snapshot holds more entries than its type reads"))
        }
    }
}

impl<'de> de::SeqAccess<'de> for Access<'_, 'de> {
    type Error = Error;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(&mut *self.reader).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

impl<'de> de::MapAccess<'de> for Access<'_, 'de> {
    type Error = Error;

    fn next_key_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        seed.deserialize(&mut *self.reader).map(Some)
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value> {
        seed.deserialize(&mut *self.reader)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

/// An enum: a bare variant name, or (`data`) a one-entry map from the name
/// to the variant's data.
struct Variant<'a, 'de> {
    reader: &'a mut Reader<'de>,
    data: bool,
}

impl Variant<'_, '_> {
    fn with_data(&self) -> Result<()> {
        if self.data {
            Ok(())
        } else {
            Err(fail("snapshot enum variant has no data"))
        }
    }
}

impl<'de> de::EnumAccess<'de> for Variant<'_, 'de> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self)> {
        let variant = seed.deserialize(&mut *self.reader)?;
        Ok((variant, self))
    }
}

impl<'de> de::VariantAccess<'de> for Variant<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        if self.data {
            self.reader.unit()
        } else {
            Ok(())
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value> {
        self.with_data()?;
        seed.deserialize(self.reader)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.with_data()?;
        self.reader.visit_array(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.with_data()?;
        self.reader.visit_map(visitor)
    }
}
