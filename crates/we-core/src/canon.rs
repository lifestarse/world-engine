//! Canonical JSON, 128-bit hashes and fingerprints (ARCHITECTURE.md 5.7).
//!
//! Canonical JSON: compact, object keys sorted by code point, integers exact, floats as the shortest
//! round-trip decimal (`-0.0` written as `0.0`), non-finite numbers rejected, ids as their text form
//! in map keys. It is the only input to hashes and fingerprints.
//!
//! **128-bit integers.** A bare `i128`/`u128` is refused (`CanonError::Wide128`): JSON numbers
//! beyond 64 bits do not survive `serde_json::Value` (the event body form), and a string form that the
//! derived impls cannot read back would break round trips silently. Use [`Wide`] / [`UWide`] (decimal
//! strings both ways; `Option<Wide>`, `Vec<Wide>`, arrays all work) or `#[serde(with = "canon::i128_str")]`.
//!
//! **Map keys.** Strings, chars, integers, bools, unit variants and ids (text form). A struct or enum
//! with data may be a map key only if it opts in: its serde name starts with [`KEY_MARKER`] and its
//! `Deserialize` reads the text form back (see [`from_key_or_value`]; `SiteId` and `event::Scope` do).
//! The key text is the canonical JSON of the value, e.g. `{"cell":2,"nth":3}`. Any other key is
//! refused at write time, so a map that could not be read back never gets written.

use blake2::digest::consts::{U16, U8};
use blake2::digest::Digest;
use blake2::Blake2b;
use serde::ser;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

/// Why a value could not be canonicalised.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum CanonError {
    #[error("non-finite number")]
    NonFinite,
    #[error("json: {0}")]
    Json(String),
    #[error("not simple data")]
    NotSimple,
    /// A bare `i128`/`u128`: wrap it in `canon::Wide` / `canon::UWide`.
    #[error("bare i128/u128 is not canonical: use canon::Wide / canon::UWide or #[serde(with = \"canon::i128_str\")]")]
    Wide128,
}

impl ser::Error for CanonError {
    fn custom<T: core::fmt::Display>(msg: T) -> Self {
        CanonError::Json(msg.to_string())
    }
}

/// 128-bit BLAKE2b digest; serialized as 32 lowercase hex characters.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Hash128(pub [u8; 16]);

impl Hash128 {
    pub const ZERO: Hash128 = Hash128([0; 16]);
    pub fn hex(&self) -> String {
        let mut s = String::with_capacity(32);
        for b in self.0 {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }
    /// Exactly 32 hex digits (either case).
    pub fn from_hex(s: &str) -> Option<Hash128> {
        if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, o) in out.iter_mut().enumerate() {
            *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Hash128(out))
    }
    /// First 8 bytes as a little-endian u64 (for keyed uses of a digest).
    pub fn low_u64(&self) -> u64 {
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.0[..8]);
        u64::from_le_bytes(b)
    }
}

impl core::fmt::Debug for Hash128 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Hash128({})", self.hex())
    }
}
impl core::fmt::Display for Hash128 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.hex())
    }
}
impl Serialize for Hash128 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}
impl<'de> Deserialize<'de> for Hash128 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Hash128::from_hex(&s).ok_or_else(|| serde::de::Error::custom("expected 32 hex characters"))
    }
}
impl crate::rng::KeyPart for Hash128 {
    fn absorb(&self, h: &mut crate::rng::KeyHasher) {
        h.tag(crate::rng::tag::KEY128);
        h.raw(&self.0);
    }
}

/// Unkeyed BLAKE2b with a 16-byte digest (a distinct function from truncated BLAKE2b-512).
pub fn hash128(bytes: &[u8]) -> Hash128 {
    let mut h = Blake2b::<U16>::new();
    Digest::update(&mut h, bytes);
    let out = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&out);
    Hash128(b)
}

/// Unkeyed BLAKE2b with an 8-byte digest (Python `hashlib.blake2b(bytes, digest_size=8)`); the digest bytes
/// read big-endian, so `format!("{:016x}", blake2b64(b))` is Python's `hexdigest()`.
pub fn blake2b64(bytes: &[u8]) -> u64 {
    let mut h = Blake2b::<U8>::new();
    Digest::update(&mut h, bytes);
    let out = h.finalize();
    let mut b = [0u8; 8];
    b.copy_from_slice(&out);
    u64::from_be_bytes(b)
}

/// BLAKE2b-128(prev || bytes): the record chain link.
pub fn hash128_chain(prev: Hash128, bytes: &[u8]) -> Hash128 {
    let mut h = Blake2b::<U16>::new();
    Digest::update(&mut h, prev.0);
    Digest::update(&mut h, bytes);
    let out = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&out);
    Hash128(b)
}

/// Canonical JSON bytes.
pub fn to_canon_bytes<T: Serialize + ?Sized>(v: &T) -> Result<Vec<u8>, CanonError> {
    let value = to_value(v)?;
    let mut out = Vec::with_capacity(128);
    write_canon(&value, &mut out)?;
    Ok(out)
}

/// Canonical JSON text.
pub fn to_canon_string<T: Serialize + ?Sized>(v: &T) -> Result<String, CanonError> {
    let b = to_canon_bytes(v)?;
    String::from_utf8(b).map_err(|e| CanonError::Json(e.to_string()))
}

/// Parse JSON bytes into a typed value.
pub fn from_json_bytes<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T, CanonError> {
    serde_json::from_slice(b).map_err(|e| CanonError::Json(e.to_string()))
}

/// The canonical `serde_json::Value` of any serializable value (same rules as `to_canon_bytes`).
pub fn to_value<T: Serialize + ?Sized>(v: &T) -> Result<Value, CanonError> {
    v.serialize(ValueSer)
}

/// Canonical bytes of an existing JSON value.
pub fn value_bytes(v: &Value) -> Result<Vec<u8>, CanonError> {
    to_canon_bytes(v)
}

/// Write a value in canonical form (keys sorted here regardless of the Map implementation).
fn write_canon(v: &Value, out: &mut Vec<u8>) -> Result<(), CanonError> {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if !(n.is_i64() || n.is_u64()) && !f.is_finite() {
                    return Err(CanonError::NonFinite);
                }
            }
            serde_json::to_writer(&mut *out, n).map_err(|e| CanonError::Json(e.to_string()))?;
        }
        Value::String(s) => serde_json::to_writer(&mut *out, s).map_err(|e| CanonError::Json(e.to_string()))?,
        Value::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canon(x, out)?;
            }
            out.push(b']');
        }
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push(b'{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, k).map_err(|e| CanonError::Json(e.to_string()))?;
                out.push(b':');
                if let Some(x) = m.get(*k) {
                    write_canon(x, out)?;
                }
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// Content fingerprint of any serializable value. Blanket-implemented. A value that cannot be
/// canonicalised (a NaN inside, a refused map key, a bare i128) fingerprints as the hash of the error
/// text and never panics; use `try_fingerprint` where such a value is a bug to surface (tests and
/// snapshot writers should).
pub trait Fingerprint {
    fn fingerprint(&self) -> Hash128;
    /// The fingerprint, or why the value is not canonical.
    fn try_fingerprint(&self) -> Result<Hash128, CanonError>;
}
impl<T: Serialize + ?Sized> Fingerprint for T {
    fn fingerprint(&self) -> Hash128 {
        match to_canon_bytes(self) {
            Ok(b) => hash128(&b),
            Err(e) => hash128(format!("\u{0}canon-error:{e}").as_bytes()),
        }
    }
    fn try_fingerprint(&self) -> Result<Hash128, CanonError> {
        to_canon_bytes(self).map(|b| hash128(&b))
    }
}

/// "Simple data" of s01 3.2: null, bool, integer, finite float, string, list, string-keyed object.
pub fn is_simple(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(_) | Value::String(_) => true,
        Value::Number(n) => n.is_i64() || n.is_u64() || n.as_f64().is_some_and(f64::is_finite),
        Value::Array(a) => a.iter().all(is_simple),
        Value::Object(m) => m.values().all(is_simple),
    }
}

/// Version stamp stored in every save and checked on load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Versions {
    pub format: u32,
    pub engine: String,
    pub rng: u32,
    pub data: Hash128,
}

impl Versions {
    /// The versions of this build with the given data hash.
    pub fn current(data: Hash128) -> Versions {
        Versions {
            format: crate::FORMAT_VERSION,
            engine: format!("{}+libm-{}", crate::ENGINE_VERSION, crate::math::LIBM_VERSION),
            rng: crate::rng::RNG_VERSION,
            data,
        }
    }
}

/// A canonical 128-bit signed integer: serialized as a decimal string, read from a string or a JSON
/// integer. Use it (not a bare `i128`) in state and event payloads.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Wide(pub i128);

/// A canonical 128-bit unsigned integer (decimal string, like [`Wide`]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct UWide(pub u128);

impl From<i128> for Wide {
    fn from(v: i128) -> Wide {
        Wide(v)
    }
}
impl From<Wide> for i128 {
    fn from(v: Wide) -> i128 {
        v.0
    }
}
impl From<u128> for UWide {
    fn from(v: u128) -> UWide {
        UWide(v)
    }
}
impl From<UWide> for u128 {
    fn from(v: UWide) -> u128 {
        v.0
    }
}
impl core::fmt::Display for Wide {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl core::fmt::Display for UWide {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl Serialize for Wide {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        i128_str::serialize(&self.0, s)
    }
}
impl<'de> Deserialize<'de> for Wide {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        i128_str::deserialize(d).map(Wide)
    }
}
impl Serialize for UWide {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        u128_str::serialize(&self.0, s)
    }
}
impl<'de> Deserialize<'de> for UWide {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        u128_str::deserialize(d).map(UWide)
    }
}
impl crate::rng::KeyPart for Wide {
    fn absorb(&self, h: &mut crate::rng::KeyHasher) {
        self.0.absorb(h)
    }
}
impl crate::rng::KeyPart for UWide {
    fn absorb(&self, h: &mut crate::rng::KeyHasher) {
        self.0.absorb(h)
    }
}

/// Serde name prefix of a struct or enum that may be a canonical map key (`#[serde(rename =
/// "$we_key:Name")]`). Its `Deserialize` must accept the key text: use [`from_key_or_value`].
pub const KEY_MARKER: &str = "$we_key:";

/// Deserialize helper for map-key-capable types: reads the plain value form through `R`, or a
/// string holding the canonical JSON of it (the map-key text), or a string that `R` itself
/// accepts (a unit variant like `"world"`). `R` is a derived "repr" type, not the type itself.
pub fn from_key_or_value<'de, D, R>(d: D) -> Result<R, D::Error>
where
    D: Deserializer<'de>,
    R: serde::de::DeserializeOwned,
{
    let v = Value::deserialize(d)?;
    match v {
        Value::String(s) => {
            if let Ok(r) = R::deserialize(Value::String(s.clone())) {
                return Ok(r);
            }
            serde_json::from_str::<R>(&s).map_err(serde::de::Error::custom)
        }
        other => R::deserialize(other).map_err(serde::de::Error::custom),
    }
}

/// serde helper: i128 as a decimal string (reads strings or JSON integers).
pub mod i128_str {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &i128, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i128, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            S(String),
            I(i64),
            U(u64),
        }
        match Either::deserialize(d)? {
            Either::S(s) => s.parse().map_err(serde::de::Error::custom),
            Either::I(i) => Ok(i128::from(i)),
            Either::U(u) => Ok(i128::from(u)),
        }
    }
}

/// serde helper: u128 as a decimal string (reads strings or JSON integers).
pub mod u128_str {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            S(String),
            U(u64),
        }
        match Either::deserialize(d)? {
            Either::S(s) => s.parse().map_err(serde::de::Error::custom),
            Either::U(u) => Ok(u128::from(u)),
        }
    }
}

// ------------------------------------------------------------------------------- value serializer

struct ValueSer;

fn float_value(v: f64) -> Result<Value, CanonError> {
    if !v.is_finite() {
        return Err(CanonError::NonFinite);
    }
    let v = if v == 0.0 { 0.0 } else { v };
    Number::from_f64(v).map(Value::Number).ok_or(CanonError::NonFinite)
}

fn object(map: BTreeMap<String, Value>) -> Value {
    let mut m = Map::new();
    for (k, v) in map {
        m.insert(k, v);
    }
    Value::Object(m)
}

fn single(key: &str, v: Value) -> Value {
    let mut m = Map::new();
    m.insert(key.to_string(), v);
    Value::Object(m)
}

impl Serializer for ValueSer {
    type Ok = Value;
    type Error = CanonError;
    type SerializeSeq = SeqSer;
    type SerializeTuple = SeqSer;
    type SerializeTupleStruct = SeqSer;
    type SerializeTupleVariant = VariantSeqSer;
    type SerializeMap = MapSer;
    type SerializeStruct = MapSer;
    type SerializeStructVariant = VariantMapSer;

    fn serialize_bool(self, v: bool) -> Result<Value, CanonError> {
        Ok(Value::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_i16(self, v: i16) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_i32(self, v: i32) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_i64(self, v: i64) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_i128(self, _: i128) -> Result<Value, CanonError> {
        Err(CanonError::Wide128)
    }
    fn serialize_u8(self, v: u8) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_u16(self, v: u16) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_u32(self, v: u32) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_u64(self, v: u64) -> Result<Value, CanonError> {
        Ok(Value::from(v))
    }
    fn serialize_u128(self, _: u128) -> Result<Value, CanonError> {
        Err(CanonError::Wide128)
    }
    fn serialize_f32(self, v: f32) -> Result<Value, CanonError> {
        float_value(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<Value, CanonError> {
        float_value(v)
    }
    fn serialize_char(self, v: char) -> Result<Value, CanonError> {
        Ok(Value::String(v.to_string()))
    }
    fn serialize_str(self, v: &str) -> Result<Value, CanonError> {
        Ok(Value::String(v.to_string()))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Value, CanonError> {
        Ok(Value::Array(v.iter().map(|b| Value::from(*b)).collect()))
    }
    fn serialize_none(self) -> Result<Value, CanonError> {
        Ok(Value::Null)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<Value, CanonError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<Value, CanonError> {
        Ok(Value::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Value, CanonError> {
        Ok(Value::Null)
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<Value, CanonError> {
        Ok(Value::String(variant.to_string()))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Result<Value, CanonError> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        v: &T,
    ) -> Result<Value, CanonError> {
        Ok(single(variant, v.serialize(ValueSer)?))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<SeqSer, CanonError> {
        Ok(SeqSer(Vec::with_capacity(len.unwrap_or(0))))
    }
    fn serialize_tuple(self, len: usize) -> Result<SeqSer, CanonError> {
        Ok(SeqSer(Vec::with_capacity(len)))
    }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<SeqSer, CanonError> {
        Ok(SeqSer(Vec::with_capacity(len)))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<VariantSeqSer, CanonError> {
        Ok(VariantSeqSer(variant, Vec::with_capacity(len)))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<MapSer, CanonError> {
        Ok(MapSer { map: BTreeMap::new(), key: None })
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<MapSer, CanonError> {
        Ok(MapSer { map: BTreeMap::new(), key: None })
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<VariantMapSer, CanonError> {
        Ok(VariantMapSer(variant, BTreeMap::new()))
    }
}

struct SeqSer(Vec<Value>);

impl ser::SerializeSeq for SeqSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        self.0.push(v.serialize(ValueSer)?);
        Ok(())
    }
    fn end(self) -> Result<Value, CanonError> {
        Ok(Value::Array(self.0))
    }
}
impl ser::SerializeTuple for SeqSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        ser::SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> Result<Value, CanonError> {
        ser::SerializeSeq::end(self)
    }
}
impl ser::SerializeTupleStruct for SeqSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        ser::SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> Result<Value, CanonError> {
        ser::SerializeSeq::end(self)
    }
}

struct VariantSeqSer(&'static str, Vec<Value>);

impl ser::SerializeTupleVariant for VariantSeqSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        self.1.push(v.serialize(ValueSer)?);
        Ok(())
    }
    fn end(self) -> Result<Value, CanonError> {
        Ok(single(self.0, Value::Array(self.1)))
    }
}

struct MapSer {
    map: BTreeMap<String, Value>,
    key: Option<String>,
}

impl MapSer {
    fn put(&mut self, k: String, v: Value) -> Result<(), CanonError> {
        if self.map.insert(k.clone(), v).is_some() {
            return Err(CanonError::Json(format!("duplicate key {k:?}")));
        }
        Ok(())
    }
}

impl ser::SerializeMap for MapSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, k: &T) -> Result<(), CanonError> {
        self.key = Some(k.serialize(KeySer)?);
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        let k = self.key.take().ok_or_else(|| CanonError::Json("value without key".into()))?;
        let v = v.serialize(ValueSer)?;
        self.put(k, v)
    }
    fn end(self) -> Result<Value, CanonError> {
        Ok(object(self.map))
    }
}
impl ser::SerializeStruct for MapSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), CanonError> {
        let v = v.serialize(ValueSer)?;
        self.put(key.to_string(), v)
    }
    fn end(self) -> Result<Value, CanonError> {
        Ok(object(self.map))
    }
}

struct VariantMapSer(&'static str, BTreeMap<String, Value>);

impl ser::SerializeStructVariant for VariantMapSer {
    type Ok = Value;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), CanonError> {
        self.1.insert(key.to_string(), v.serialize(ValueSer)?);
        Ok(())
    }
    fn end(self) -> Result<Value, CanonError> {
        Ok(single(self.0, object(self.1)))
    }
}

/// Map-key serializer: strings, chars, integers (decimal), bools, unit variants, ids (text form), and
/// opted-in types (serde name starting with `KEY_MARKER`) as the canonical JSON text of their value.
struct KeySer;

fn key_err() -> CanonError {
    CanonError::Json(
        "map key must be a string, integer, bool, unit variant, id or a KEY_MARKER type (else use store::Table)".into(),
    )
}

fn key_ok(name: &str) -> Result<(), CanonError> {
    if name.starts_with(KEY_MARKER) {
        Ok(())
    } else {
        Err(key_err())
    }
}

fn key_text(v: Value) -> Result<String, CanonError> {
    let mut out = Vec::new();
    write_canon(&v, &mut out)?;
    String::from_utf8(out).map_err(|e| CanonError::Json(e.to_string()))
}

/// Collects an opted-in key through the value serializer, then turns it into its canonical text.
struct KeyVia<T>(T);

impl ser::SerializeTupleVariant for KeyVia<VariantSeqSer> {
    type Ok = String;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        ser::SerializeTupleVariant::serialize_field(&mut self.0, v)
    }
    fn end(self) -> Result<String, CanonError> {
        key_text(ser::SerializeTupleVariant::end(self.0)?)
    }
}
impl ser::SerializeTupleStruct for KeyVia<SeqSer> {
    type Ok = String;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), CanonError> {
        ser::SerializeTupleStruct::serialize_field(&mut self.0, v)
    }
    fn end(self) -> Result<String, CanonError> {
        key_text(ser::SerializeTupleStruct::end(self.0)?)
    }
}
impl ser::SerializeStruct for KeyVia<MapSer> {
    type Ok = String;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), CanonError> {
        ser::SerializeStruct::serialize_field(&mut self.0, key, v)
    }
    fn end(self) -> Result<String, CanonError> {
        key_text(ser::SerializeStruct::end(self.0)?)
    }
}
impl ser::SerializeStructVariant for KeyVia<VariantMapSer> {
    type Ok = String;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), CanonError> {
        ser::SerializeStructVariant::serialize_field(&mut self.0, key, v)
    }
    fn end(self) -> Result<String, CanonError> {
        key_text(ser::SerializeStructVariant::end(self.0)?)
    }
}

impl Serializer for KeySer {
    type Ok = String;
    type Error = CanonError;
    type SerializeSeq = ser::Impossible<String, CanonError>;
    type SerializeTuple = ser::Impossible<String, CanonError>;
    type SerializeTupleStruct = KeyVia<SeqSer>;
    type SerializeTupleVariant = KeyVia<VariantSeqSer>;
    type SerializeMap = ser::Impossible<String, CanonError>;
    type SerializeStruct = KeyVia<MapSer>;
    type SerializeStructVariant = KeyVia<VariantMapSer>;

    fn serialize_bool(self, v: bool) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_i8(self, v: i8) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_i16(self, v: i16) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_i32(self, v: i32) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_i64(self, v: i64) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_i128(self, v: i128) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_u8(self, v: u8) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_u16(self, v: u16) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_u32(self, v: u32) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_u64(self, v: u64) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_u128(self, v: u128) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_f32(self, _: f32) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_f64(self, _: f64) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_char(self, v: char) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_str(self, v: &str) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_none(self) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<String, CanonError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<String, CanonError> {
        Err(key_err())
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<String, CanonError> {
        Ok(variant.to_string())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, name: &'static str, v: &T) -> Result<String, CanonError> {
        if let Some(tag) = name.strip_prefix(crate::id::ID_MARKER) {
            let raw: u64 = v.serialize(KeySer)?.parse().map_err(|_| key_err())?;
            return Ok(crate::id::id_text(tag, raw));
        }
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        i: u32,
        variant: &'static str,
        v: &T,
    ) -> Result<String, CanonError> {
        key_ok(name)?;
        key_text(ValueSer.serialize_newtype_variant(name, i, variant, v)?)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, CanonError> {
        Err(key_err())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, CanonError> {
        Err(key_err())
    }
    fn serialize_tuple_struct(self, name: &'static str, len: usize) -> Result<Self::SerializeTupleStruct, CanonError> {
        key_ok(name)?;
        Ok(KeyVia(ValueSer.serialize_tuple_struct(name, len)?))
    }
    fn serialize_tuple_variant(
        self,
        name: &'static str,
        i: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, CanonError> {
        key_ok(name)?;
        Ok(KeyVia(ValueSer.serialize_tuple_variant(name, i, variant, len)?))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, CanonError> {
        Err(key_err())
    }
    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Self::SerializeStruct, CanonError> {
        key_ok(name)?;
        Ok(KeyVia(ValueSer.serialize_struct(name, len)?))
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        i: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, CanonError> {
        key_ok(name)?;
        Ok(KeyVia(ValueSer.serialize_struct_variant(name, i, variant, len)?))
    }
}

// ----------------------------------------------------------------------------------------- patch

/// Restricted RFC 6902 patch: exactly four operations (add, remove, replace, test), applied atomically.
/// Paths are RFC 6901 JSON pointers (`~0` = `~`, `~1` = `/`, array indices, `-` = append for add).
pub mod patch {
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
    pub enum PatchOp {
        Add { path: String, value: Value },
        Remove { path: String },
        Replace { path: String, value: Value },
        Test { path: String, value: Value },
    }

    impl PatchOp {
        pub fn path(&self) -> &str {
            match self {
                PatchOp::Add { path, .. }
                | PatchOp::Remove { path }
                | PatchOp::Replace { path, .. }
                | PatchOp::Test { path, .. } => path,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
    #[serde(rename_all = "snake_case")]
    pub enum PatchError {
        #[error("bad path {0:?}")]
        BadPath(String),
        #[error("missing target {0:?}")]
        Missing(String),
        #[error("test failed at {0:?}")]
        TestFailed(String),
        #[error("not a container at {0:?}")]
        NotContainer(String),
        #[error("the root document cannot be replaced")]
        RootReplace,
    }

    fn tokens(path: &str) -> Result<Vec<String>, PatchError> {
        if path.is_empty() {
            return Err(PatchError::RootReplace);
        }
        let rest = path.strip_prefix('/').ok_or_else(|| PatchError::BadPath(path.to_string()))?;
        rest.split('/')
            .map(|t| {
                let mut out = String::with_capacity(t.len());
                let mut chars = t.chars();
                while let Some(c) = chars.next() {
                    if c == '~' {
                        match chars.next() {
                            Some('0') => out.push('~'),
                            Some('1') => out.push('/'),
                            _ => return Err(PatchError::BadPath(path.to_string())),
                        }
                    } else {
                        out.push(c);
                    }
                }
                Ok(out)
            })
            .collect()
    }

    fn index(tok: &str, len: usize, allow_end: bool, path: &str) -> Result<usize, PatchError> {
        if tok == "-" && allow_end {
            return Ok(len);
        }
        if tok.is_empty() || (tok.len() > 1 && tok.starts_with('0')) || !tok.bytes().all(|b| b.is_ascii_digit()) {
            return Err(PatchError::BadPath(path.to_string()));
        }
        let i: usize = tok.parse().map_err(|_| PatchError::BadPath(path.to_string()))?;
        let max = if allow_end { len } else { len.saturating_sub(1) };
        if i > max || (!allow_end && len == 0) {
            return Err(PatchError::Missing(path.to_string()));
        }
        Ok(i)
    }

    fn parent<'a>(doc: &'a mut Value, toks: &[String], path: &str) -> Result<&'a mut Value, PatchError> {
        let mut cur = doc;
        for t in toks {
            cur = match cur {
                Value::Object(m) => m.get_mut(t).ok_or_else(|| PatchError::Missing(path.to_string()))?,
                Value::Array(a) => {
                    let i = index(t, a.len(), false, path)?;
                    &mut a[i]
                }
                _ => return Err(PatchError::NotContainer(path.to_string())),
            };
        }
        Ok(cur)
    }

    /// JSON equality with numbers compared by value (RFC 6902 4.6: 1 == 1.0).
    pub fn json_eq(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64(), x.as_u64(), y.as_u64()) {
                (Some(p), Some(q), _, _) => p == q,
                (_, _, Some(p), Some(q)) => p == q,
                _ => x.as_f64() == y.as_f64(),
            },
            (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q)),
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
            }
            _ => a == b,
        }
    }

    fn apply_one(doc: &mut Value, op: &PatchOp) -> Result<(), PatchError> {
        let path = op.path();
        let toks = tokens(path)?;
        let (last, init) = match toks.split_last() {
            Some(x) => x,
            None => return Err(PatchError::RootReplace),
        };
        let p = parent(doc, init, path)?;
        match op {
            PatchOp::Add { value, .. } => match p {
                Value::Object(m) => {
                    m.insert(last.clone(), value.clone());
                }
                Value::Array(a) => {
                    let i = index(last, a.len(), true, path)?;
                    a.insert(i, value.clone());
                }
                _ => return Err(PatchError::NotContainer(path.to_string())),
            },
            PatchOp::Remove { .. } => match p {
                Value::Object(m) => {
                    m.remove(last).ok_or_else(|| PatchError::Missing(path.to_string()))?;
                }
                Value::Array(a) => {
                    let i = index(last, a.len(), false, path)?;
                    a.remove(i);
                }
                _ => return Err(PatchError::NotContainer(path.to_string())),
            },
            PatchOp::Replace { value, .. } => {
                let slot = match p {
                    Value::Object(m) => m.get_mut(last).ok_or_else(|| PatchError::Missing(path.to_string()))?,
                    Value::Array(a) => {
                        let i = index(last, a.len(), false, path)?;
                        &mut a[i]
                    }
                    _ => return Err(PatchError::NotContainer(path.to_string())),
                };
                *slot = value.clone();
            }
            PatchOp::Test { value, .. } => {
                let cur = match p {
                    Value::Object(m) => m.get(last).ok_or_else(|| PatchError::Missing(path.to_string()))?,
                    Value::Array(a) => {
                        let i = index(last, a.len(), false, path)?;
                        &a[i]
                    }
                    _ => return Err(PatchError::NotContainer(path.to_string())),
                };
                if !json_eq(cur, value) {
                    return Err(PatchError::TestFailed(path.to_string()));
                }
            }
        }
        Ok(())
    }

    /// Returns Ok(true) if the document changed. On error the document is untouched. An empty
    /// patch is refused (`BadPath("")`); so is any operation on the root path `""`.
    pub fn apply(doc: &mut Value, ops: &[PatchOp]) -> Result<bool, PatchError> {
        if ops.is_empty() {
            return Err(PatchError::BadPath(String::new()));
        }
        let mut work = doc.clone();
        for op in ops {
            apply_one(&mut work, op)?;
        }
        let changed = work != *doc;
        if changed {
            *doc = work;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::patch::{apply, PatchError, PatchOp};
    use super::*;
    use serde_json::json;

    #[test]
    fn hash_vectors() {
        // RFC 7693 style check: BLAKE2b-128 of "abc" (also the s02 3.2 digest vector).
        assert_eq!(hash128(b"abc").hex(), "cf4ab791c62b8d2b2109c90275287816");
        let h = Hash128::from_hex("cf4ab791c62b8d2b2109c90275287816").unwrap();
        assert_eq!(h, hash128(b"abc"));
        // Python hashlib.blake2b(digest_size=8).hexdigest()
        assert_eq!(format!("{:016x}", blake2b64(b"abc")), "d8bb14d833d59559");
        assert_eq!(format!("{:016x}", blake2b64(b"")), "e4a6a0577479b2b4");
        assert!(Hash128::from_hex("xyz").is_none());
        assert_eq!(serde_json::to_string(&h).unwrap(), "\"cf4ab791c62b8d2b2109c90275287816\"");
        assert_ne!(hash128_chain(Hash128::ZERO, b"x"), hash128(b"x"));
        let mut both = vec![0u8; 16];
        both.extend_from_slice(b"x");
        assert_eq!(hash128_chain(Hash128::ZERO, b"x"), hash128(&both));
    }

    #[test]
    fn canonical_ordering_and_numbers() {
        #[derive(Serialize)]
        struct S {
            z: u8,
            a: f64,
            m: Option<u8>,
            big: Wide,
        }
        let s = to_canon_string(&S { z: 1, a: 1.0, m: None, big: Wide(-(1i128 << 100)) }).unwrap();
        assert_eq!(s, "{\"a\":1.0,\"big\":\"-1267650600228229401496703205376\",\"m\":null,\"z\":1}");
        assert_eq!(to_canon_string(&-0.0f64).unwrap(), "0.0");
        assert_eq!(to_canon_string(&0.1f64).unwrap(), "0.1");
        assert_eq!(to_canon_string(&1e300f64).unwrap(), "1e+300");
        assert_eq!(to_canon_string(&f64::NAN), Err(CanonError::NonFinite));
        assert_eq!(to_canon_string(&vec![f64::INFINITY]), Err(CanonError::NonFinite));
        let v = json!({"b": [1, {"y": 2, "x": "é\n"}], "a": true});
        assert_eq!(to_canon_string(&v).unwrap(), "{\"a\":true,\"b\":[1,{\"x\":\"é\\n\",\"y\":2}]}");
        let m: BTreeMap<String, u8> = [("é".to_string(), 1), ("z".to_string(), 2), ("A".to_string(), 3)].into();
        assert_eq!(to_canon_string(&m).unwrap(), "{\"A\":3,\"z\":2,\"é\":1}");
    }

    #[test]
    fn round_trip() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        enum E {
            Unit,
            New(u8),
            Tup(u8, u8),
            Str { x: f64 },
        }
        let xs = vec![E::Unit, E::New(3), E::Tup(1, 2), E::Str { x: 2.5 }];
        let b = to_canon_bytes(&xs).unwrap();
        assert_eq!(String::from_utf8(b.clone()).unwrap(), "[\"Unit\",{\"New\":3},{\"Tup\":[1,2]},{\"Str\":{\"x\":2.5}}]");
        let back: Vec<E> = from_json_bytes(&b).unwrap();
        assert_eq!(back, xs);
        assert_eq!(xs.fingerprint(), back.fingerprint());
        for x in [0.1, 1.0 / 3.0, 1e-310, 123_456_789.123_456_78, f64::MAX, f64::MIN_POSITIVE] {
            let s = to_canon_string(&x).unwrap();
            let y: f64 = serde_json::from_str(&s).unwrap();
            assert_eq!(x.to_bits(), y.to_bits(), "{s}");
        }
    }

    #[test]
    fn i128_helpers() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct P {
            #[serde(with = "i128_str")]
            x: i128,
            #[serde(with = "u128_str")]
            y: u128,
        }
        let p = P { x: -(1 << 90), y: 1 << 100 };
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<P>(&s).unwrap(), p);
        assert_eq!(serde_json::from_str::<P>("{\"x\":5,\"y\":6}").unwrap(), P { x: 5, y: 6 });
        assert_eq!(to_canon_string(&p).unwrap(), s.replace(' ', ""));
    }

    #[test]
    fn wide_integers_round_trip_and_bare_ones_are_refused() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Big {
            pos: Wide,
            opt: Option<Wide>,
            none: Option<Wide>,
            list: Vec<Wide>,
            arr: [UWide; 2],
            #[serde(with = "i128_str")]
            raw: i128,
        }
        let b = Big {
            pos: Wide(i128::MIN),
            opt: Some(Wide(5)),
            none: None,
            list: vec![Wide(-(1 << 100)), Wide(0), Wide(i128::MAX)],
            arr: [UWide(u128::MAX), UWide(7)],
            raw: 1 << 90,
        };
        let bytes = to_canon_bytes(&b).unwrap();
        let back: Big = from_json_bytes(&bytes).unwrap();
        assert_eq!(back, b);
        // through a serde_json::Value too (the event body path)
        let v = to_value(&b).unwrap();
        assert_eq!(serde_json::from_value::<Big>(v).unwrap(), b);
        // small values may also be written as plain JSON integers by hand
        assert_eq!(serde_json::from_str::<Wide>("5").unwrap(), Wide(5));
        // bare 128-bit integers are refused loudly, never written in a form that cannot be read back
        #[derive(Serialize)]
        struct Bare {
            pos: i128,
        }
        assert_eq!(to_canon_bytes(&Bare { pos: 5 }), Err(CanonError::Wide128));
        assert_eq!(to_canon_bytes(&Some(5u128)), Err(CanonError::Wide128));
        assert_eq!(to_canon_bytes(&vec![5i128]), Err(CanonError::Wide128));
        assert!(Bare { pos: 1 }.try_fingerprint().is_err());
        // 128-bit integer map keys stay fine (keys are strings anyway)
        let m: BTreeMap<i128, u8> = [(-(1i128 << 100), 1u8)].into();
        let back: BTreeMap<i128, u8> = from_json_bytes(&to_canon_bytes(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn struct_map_keys_need_the_marker() {
        #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
        struct Plain {
            a: u8,
        }
        let m: BTreeMap<Plain, u8> = [(Plain { a: 1 }, 2)].into();
        assert!(to_canon_bytes(&m).is_err(), "unmarked struct keys are refused at write time");
        assert!(m.try_fingerprint().is_err());
    }

    #[test]
    fn simple_data() {
        assert!(is_simple(&json!({"a": [1, 2.5, null, "x", {"b": false}]})));
    }

    #[test]
    fn patch_ops() {
        let mut doc = json!({"hp": 5, "list": [1, 2], "a/b": {"~": 1}});
        let ok = apply(
            &mut doc,
            &[
                PatchOp::Replace { path: "/hp".into(), value: json!(1) },
                PatchOp::Add { path: "/list/-".into(), value: json!(3) },
                PatchOp::Add { path: "/list/0".into(), value: json!(0) },
                PatchOp::Remove { path: "/a~1b/~0".into() },
                PatchOp::Test { path: "/hp".into(), value: json!(1.0) },
            ],
        )
        .unwrap();
        assert!(ok);
        assert_eq!(doc, json!({"hp": 1, "list": [0, 1, 2, 3], "a/b": {}}));
        // no-op patch reports unchanged
        assert!(!apply(&mut doc, &[PatchOp::Test { path: "/hp".into(), value: json!(1) }]).unwrap());
        assert!(!apply(&mut doc, &[PatchOp::Replace { path: "/hp".into(), value: json!(1) }]).unwrap());
    }

    #[test]
    fn patch_atomicity_and_errors() {
        let orig = json!({"hp": 5});
        let mut doc = orig.clone();
        let e = apply(
            &mut doc,
            &[PatchOp::Replace { path: "/hp".into(), value: json!(1) }, PatchOp::Test { path: "/hp".into(), value: json!(99) }],
        );
        assert_eq!(e, Err(PatchError::TestFailed("/hp".into())));
        assert_eq!(doc, orig);
        let e = apply(
            &mut doc,
            &[PatchOp::Add { path: "/new".into(), value: json!(1) }, PatchOp::Add { path: "/hp/x".into(), value: json!(1) }],
        );
        assert_eq!(e, Err(PatchError::NotContainer("/hp/x".into())));
        assert_eq!(doc, orig);
        assert_eq!(apply(&mut doc, &[PatchOp::Replace { path: "".into(), value: json!({}) }]), Err(PatchError::RootReplace));
        assert_eq!(apply(&mut doc, &[PatchOp::Remove { path: "/nope".into() }]), Err(PatchError::Missing("/nope".into())));
        assert_eq!(apply(&mut doc, &[PatchOp::Replace { path: "/nope".into(), value: json!(1) }]), Err(PatchError::Missing("/nope".into())));
        assert_eq!(apply(&mut doc, &[PatchOp::Add { path: "hp".into(), value: json!(1) }]), Err(PatchError::BadPath("hp".into())));
        assert_eq!(apply(&mut doc, &[]), Err(PatchError::BadPath(String::new())));
        let mut arr = json!({"l": [1]});
        assert!(apply(&mut arr, &[PatchOp::Add { path: "/l/01".into(), value: json!(1) }]).is_err());
        assert!(apply(&mut arr, &[PatchOp::Add { path: "/l/2".into(), value: json!(1) }]).is_err());
        assert!(apply(&mut arr, &[PatchOp::Remove { path: "/l/-".into() }]).is_err());
    }

    #[test]
    fn patch_wire_format_is_strict() {
        let ok: PatchOp = serde_json::from_str("{\"op\":\"add\",\"path\":\"/a\",\"value\":1}").unwrap();
        assert_eq!(ok, PatchOp::Add { path: "/a".into(), value: json!(1) });
        assert!(serde_json::from_str::<PatchOp>("{\"op\":\"move\",\"from\":\"/a\",\"path\":\"/b\"}").is_err());
        assert!(serde_json::from_str::<PatchOp>("{\"op\":\"copy\",\"from\":\"/a\",\"path\":\"/b\"}").is_err());
        assert!(serde_json::from_str::<PatchOp>("{\"op\":\"remove\",\"path\":\"/a\",\"value\":1}").is_err());
        assert!(serde_json::from_str::<PatchOp>("{\"op\":\"add\",\"path\":\"/a\"}").is_err());
        assert_eq!(to_canon_string(&ok).unwrap(), "{\"op\":\"add\",\"path\":\"/a\",\"value\":1}");
    }
}
