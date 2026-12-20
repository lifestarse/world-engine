//! Values of remembered facts (s08 2.2 `Value`): any simple JSON value plus a typed blurred memory.
//! Int-valued floats are canonicalised to integers (Python: 5.0 == 5); bool is never an integer.

use crate::error::KnowledgeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// Wire tag of a blurred memory: the object `{"$blurred": true}`.
pub const BLURRED_TAG: &str = "$blurred";
/// Largest integer exactly representable in f64 (2^53).
const MAX_SAFE: f64 = 9_007_199_254_740_992.0;

/// A fact value.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    /// Finite only; an integral float is stored as `Int`.
    Float(f64),
    Str(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
    /// \[NEW typed\] A memory too blurred to give a value (Python's string "(смутно)").
    Blurred,
}

impl Value {
    /// A float value (integral floats become integers); non-finite is refused.
    pub fn float(x: f64) -> Result<Value, KnowledgeError> {
        if !x.is_finite() {
            return Err(KnowledgeError::ValueType("non-finite float"));
        }
        Ok(Value::Float(x).normalized())
    }
    pub fn text(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }
    /// Canonical numeric form, deep.
    pub fn normalized(self) -> Value {
        match self {
            Value::Float(x) if x.is_finite() && x == x.trunc() && x.abs() < MAX_SAFE => Value::Int(x as i64),
            Value::List(v) => Value::List(v.into_iter().map(Value::normalized).collect()),
            Value::Map(m) => Value::Map(m.into_iter().map(|(k, v)| (k, v.normalized())).collect()),
            o => o,
        }
    }
    /// Every float inside is finite.
    pub fn is_finite(&self) -> bool {
        match self {
            Value::Float(x) => x.is_finite(),
            Value::List(v) => v.iter().all(Value::is_finite),
            Value::Map(m) => m.values().all(Value::is_finite),
            _ => true,
        }
    }
    pub fn validate(&self) -> Result<(), KnowledgeError> {
        if self.is_finite() {
            Ok(())
        } else {
            Err(KnowledgeError::ValueType("non-finite float"))
        }
    }
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Float(_))
    }
    pub fn is_blurred(&self) -> bool {
        matches!(self, Value::Blurred)
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    /// The JSON form (blurred = `{"$blurred": true}`; a non-finite float = null, never produced by
    /// validated values).
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::from(*i),
            Value::Float(x) => serde_json::Number::from_f64(*x).map(J::Number).unwrap_or(J::Null),
            Value::Str(s) => J::String(s.clone()),
            Value::List(v) => J::Array(v.iter().map(Value::to_json).collect()),
            Value::Map(m) => J::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
            Value::Blurred => {
                let mut m = serde_json::Map::new();
                m.insert(BLURRED_TAG.to_string(), J::Bool(true));
                J::Object(m)
            }
        }
    }
    /// From JSON (deep copy, canonical numbers).
    pub fn from_json(v: &serde_json::Value) -> Result<Value, KnowledgeError> {
        use serde_json::Value as J;
        Ok(match v {
            J::Null => Value::Null,
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else if let Some(x) = n.as_f64() {
                    Value::float(x)?
                } else {
                    return Err(KnowledgeError::ValueType("number"));
                }
            }
            J::String(s) => Value::Str(s.clone()),
            J::Array(a) => Value::List(a.iter().map(Value::from_json).collect::<Result<_, _>>()?),
            J::Object(m) => {
                if m.len() == 1 && m.get(BLURRED_TAG) == Some(&J::Bool(true)) {
                    Value::Blurred
                } else {
                    let mut out = BTreeMap::new();
                    for (k, x) in m {
                        out.insert(k.clone(), Value::from_json(x)?);
                    }
                    Value::Map(out)
                }
            }
        })
    }
    /// Canonical JSON text (sorted keys, shortest floats): the equality and hashing form.
    pub fn canonical(&self) -> String {
        we_core::canon::to_canon_string(&self.clone().normalized().to_json()).unwrap_or_default()
    }
    /// Python `same`: canonical equality after int normalisation; bool != int; null != 5.
    pub fn same(&self, o: &Value) -> bool {
        self.canonical() == o.canonical()
    }
    /// Length of the canonical form in Unicode code points.
    pub fn char_len(&self) -> usize {
        self.canonical().chars().count()
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}
impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        let j = serde_json::Value::deserialize(d)?;
        Value::from_json(&j).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_valued_float_is_int() {
        assert_eq!(Value::float(5.0).unwrap(), Value::Int(5));
        assert!(Value::float(5.5).unwrap().same(&Value::Float(5.5)));
        assert!(Value::Float(5.0).same(&Value::Int(5)));
        assert!(!Value::Bool(true).same(&Value::Int(1)));
        assert!(!Value::Null.same(&Value::Int(5)));
        assert!(Value::float(f64::NAN).is_err());
    }

    #[test]
    fn blurred_round_trip() {
        let v = Value::List(vec![Value::Blurred, Value::text("x"), Value::Int(3)]);
        let s = serde_json::to_string(&v).unwrap();
        let back: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(back, v);
        let m: Value = serde_json::from_str(r#"{"b":1,"a":[1.5,true]}"#).unwrap();
        assert_eq!(m.canonical(), r#"{"a":[1.5,true],"b":1}"#);
    }
}
