//! Whether a value can be written canonically, found out without writing it: the rules of `to_value`, nothing kept.
//! Two keys of a map with one text are not looked for here; `to_value` refuses them.

use super::{CanonError, KeySer};
use serde::ser::{self, Serialize, Serializer};

struct Check;

/// Ok when every number in `v` is finite and every map key has a text.
pub fn check<T: Serialize + ?Sized>(v: &T) -> Result<(), CanonError> {
    v.serialize(Check)
}

macro_rules! plain {
    ($($f:ident: $t:ty),*) => { $(fn $f(self, _: $t) -> Result<(), CanonError> { Ok(()) })* };
}

impl Serializer for Check {
    type Ok = ();
    type Error = CanonError;
    type SerializeSeq = Check;
    type SerializeTuple = Check;
    type SerializeTupleStruct = Check;
    type SerializeTupleVariant = Check;
    type SerializeMap = Check;
    type SerializeStruct = Check;
    type SerializeStructVariant = Check;

    plain!(serialize_bool: bool, serialize_i8: i8, serialize_i16: i16, serialize_i32: i32, serialize_i64: i64,
        serialize_u8: u8, serialize_u16: u16, serialize_u32: u32, serialize_u64: u64,
        serialize_char: char, serialize_str: &str, serialize_bytes: &[u8], serialize_unit_struct: &'static str);

    fn serialize_i128(self, _: i128) -> Result<(), CanonError> {
        Err(CanonError::Wide128)
    }
    fn serialize_u128(self, _: u128) -> Result<(), CanonError> {
        Err(CanonError::Wide128)
    }
    fn serialize_f32(self, v: f32) -> Result<(), CanonError> {
        self.serialize_f64(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<(), CanonError> {
        if v.is_finite() {
            Ok(())
        } else {
            Err(CanonError::NonFinite)
        }
    }
    fn serialize_none(self) -> Result<(), CanonError> {
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), CanonError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), CanonError> {
        Ok(())
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Result<(), CanonError> {
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Result<(), CanonError> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(self, _: &'static str, _: u32, _: &'static str, v: &T) -> Result<(), CanonError> {
        v.serialize(self)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_tuple(self, _: usize) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Check, CanonError> {
        Ok(self)
    }
    fn serialize_struct_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Check, CanonError> {
        Ok(self)
    }
}

/// The parts of a list, a tuple or a struct are checked one by one.
macro_rules! parts {
    ($($t:ident $f:ident ($($key:ty)?)),*) => { $(impl ser::$t for Check {
        type Ok = ();
        type Error = CanonError;
        fn $f<T: Serialize + ?Sized>(&mut self, $(_: $key,)? v: &T) -> Result<(), CanonError> {
            check(v)
        }
        fn end(self) -> Result<(), CanonError> {
            Ok(())
        }
    })* };
}

parts!(
    SerializeSeq serialize_element (),
    SerializeTuple serialize_element (),
    SerializeTupleStruct serialize_field (),
    SerializeTupleVariant serialize_field (),
    SerializeStruct serialize_field (&'static str),
    SerializeStructVariant serialize_field (&'static str)
);

impl ser::SerializeMap for Check {
    type Ok = ();
    type Error = CanonError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, k: &T) -> Result<(), CanonError> {
        k.serialize(KeySer).map(|_| ())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        check(v)
    }
    fn end(self) -> Result<(), CanonError> {
        Ok(())
    }
}
