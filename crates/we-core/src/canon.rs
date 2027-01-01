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
        Value::String(s) => {
            serde_json::to_writer(&mut *out, s).map_err(|e| CanonError::Json(e.to_string()))?
        }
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
            engine: format!(
                "{}+libm-{}",
                crate::ENGINE_VERSION,
                crate::math::LIBM_VERSION
            ),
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
    Number::from_f64(v)
        .map(Value::Number)
        .ok_or(CanonError::NonFinite)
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
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<Value, CanonError> {
        Ok(Value::String(variant.to_string()))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        v: &T,
    ) -> Result<Value, CanonError> {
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
        Ok(MapSer {
            map: BTreeMap::new(),
            key: None,
        })
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<MapSer, CanonError> {
        Ok(MapSer {
            map: BTreeMap::new(),
            key: None,
        })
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
        let k = self
            .key
            .take()
            .ok_or_else(|| CanonError::Json("value without key".into()))?;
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
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        v: &T,
    ) -> Result<(), CanonError> {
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
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        v: &T,
    ) -> Result<(), CanonError> {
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

/// `got`: what the key was, so that the refused map can be found.
fn key_err(got: &str) -> CanonError {
    CanonError::Json(format!(
        "map key must be a string, integer, bool, unit variant, id or a KEY_MARKER type (else use store::Table), not {got}"
    ))
}

fn key_ok(name: &str) -> Result<(), CanonError> {
    if name.starts_with(KEY_MARKER) {
        Ok(())
    } else {
        Err(key_err(name))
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
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        v: &T,
    ) -> Result<(), CanonError> {
        ser::SerializeStruct::serialize_field(&mut self.0, key, v)
    }
    fn end(self) -> Result<String, CanonError> {
        key_text(ser::SerializeStruct::end(self.0)?)
    }
}
impl ser::SerializeStructVariant for KeyVia<VariantMapSer> {
    type Ok = String;
    type Error = CanonError;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        v: &T,
    ) -> Result<(), CanonError> {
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
        Err(key_err("f32"))
    }
    fn serialize_f64(self, _: f64) -> Result<String, CanonError> {
        Err(key_err("f64"))
    }
    fn serialize_char(self, v: char) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_str(self, v: &str) -> Result<String, CanonError> {
        Ok(v.to_string())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<String, CanonError> {
        Err(key_err("bytes"))
    }
    fn serialize_none(self) -> Result<String, CanonError> {
        Err(key_err("none"))
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<String, CanonError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<String, CanonError> {
        Err(key_err("unit"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<String, CanonError> {
        Err(key_err("unit_struct"))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<String, CanonError> {
        Ok(variant.to_string())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        v: &T,
    ) -> Result<String, CanonError> {
        if let Some(tag) = name.strip_prefix(crate::id::ID_MARKER) {
            let raw: u64 = v.serialize(KeySer)?.parse().map_err(|_| key_err(name))?;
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
        Err(key_err("seq"))
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, CanonError> {
        Err(key_err("tuple"))
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, CanonError> {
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
        Ok(KeyVia(
            ValueSer.serialize_tuple_variant(name, i, variant, len)?,
        ))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, CanonError> {
        Err(key_err("map"))
    }
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, CanonError> {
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
        Ok(KeyVia(
            ValueSer.serialize_struct_variant(name, i, variant, len)?,
        ))
    }
}

// ----------------------------------------------------------------------------------------- patch

/// Restricted RFC 6902 patch: exactly four operations (add, remove, replace, test), applied atomically.
/// Paths are RFC 6901 JSON pointers (`~0` = `~`, `~1` = `/`, array indices, `-` = append for add).
pub mod patch;

pub mod differ;

mod check;
pub use check::check;

#[cfg(test)]
mod tests;
