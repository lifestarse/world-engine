//! "Simple data" (s01 3.2): null, bool, integer, finite float, string, list, string-keyed object.
//! Used for opaque payloads (check seals, hook events, fight event data). serde_json cannot hold a
//! NaN, so the only way to break the rule is a non-finite float, which 'SimpleValue::number' rejects.

use crate::error::ContractError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_core::error::InvalidReason;

/// A JSON value restricted to simple data. Default: null. Copies share the value, so a large state is handed on for nothing.
#[derive(Clone, Default)]
pub struct SimpleValue(Option<Arc<serde_json::Value>>);

static NOTHING: serde_json::Value = serde_json::Value::Null;

impl PartialEq for SimpleValue {
    fn eq(&self, other: &SimpleValue) -> bool {
        self.same(other) || self.get() == other.get()
    }
}

impl std::fmt::Debug for SimpleValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SimpleValue").field(self.get()).finish()
    }
}

impl Serialize for SimpleValue {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.get().serialize(s)
    }
}

impl<'de> Deserialize<'de> for SimpleValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<SimpleValue, D::Error> {
        serde_json::Value::deserialize(d).map(SimpleValue::wrap)
    }
}

impl SimpleValue {
    pub const NULL: SimpleValue = SimpleValue(None);

    fn wrap(v: serde_json::Value) -> SimpleValue {
        SimpleValue((!v.is_null()).then(|| Arc::new(v)))
    }
    /// \[NEW\] Both are copies of one value. False does not say that they differ.
    pub fn same(&self, other: &SimpleValue) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }

    /// Wrap a value after checking it (s01 3.2).
    pub fn new(v: serde_json::Value) -> Result<SimpleValue, ContractError> {
        if we_core::canon::is_simple(&v) {
            Ok(SimpleValue::wrap(v))
        } else {
            Err(ContractError::invalid("simple_value", InvalidReason::NonFinite))
        }
    }
    /// A float; NaN and infinities are refused.
    pub fn number(x: f64) -> Result<SimpleValue, ContractError> {
        serde_json::Number::from_f64(x)
            .map(|n| SimpleValue::wrap(serde_json::Value::Number(n)))
            .ok_or_else(|| ContractError::invalid("simple_value", InvalidReason::NonFinite))
    }
    pub fn int(x: i64) -> SimpleValue {
        SimpleValue::wrap(serde_json::Value::from(x))
    }
    pub fn text(s: impl Into<String>) -> SimpleValue {
        SimpleValue::wrap(serde_json::Value::String(s.into()))
    }
    pub fn flag(b: bool) -> SimpleValue {
        SimpleValue::wrap(serde_json::Value::Bool(b))
    }
    /// Serialize any value into simple data (canonical form).
    pub fn of<T: Serialize + ?Sized>(x: &T) -> Result<SimpleValue, ContractError> {
        let v = we_core::canon::to_value(x).map_err(|e| ContractError::Parse { what: "simple_value", reason: e.to_string() })?;
        SimpleValue::new(v)
    }
    pub fn get(&self) -> &serde_json::Value {
        self.0.as_deref().unwrap_or(&NOTHING)
    }
    pub fn into_inner(self) -> serde_json::Value {
        self.0.map_or(serde_json::Value::Null, Arc::unwrap_or_clone)
    }
    pub fn is_null(&self) -> bool {
        self.0.is_none()
    }
    /// Still simple (always true for values built through this type; kept for deserialised data).
    pub fn is_simple(&self) -> bool {
        we_core::canon::is_simple(self.get())
    }
}

/// A string-keyed map of simple values.
pub type SimpleMap = BTreeMap<String, SimpleValue>;

/// An integer or a string (EndRule.arg, s01 3.16).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IntOrStr {
    Int(i64),
    Str(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_rules() {
        assert!(SimpleValue::number(f64::NAN).is_err());
        assert!(SimpleValue::number(f64::INFINITY).is_err());
        assert_eq!(SimpleValue::number(1.5).unwrap().get(), &serde_json::json!(1.5));
        let v = SimpleValue::new(serde_json::json!({"a": [1, "x", null, true, 2.5]})).unwrap();
        let back: SimpleValue = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
        assert!(SimpleValue::default().is_null());
        assert_eq!(serde_json::from_str::<IntOrStr>("5").unwrap(), IntOrStr::Int(5));
        assert_eq!(serde_json::from_str::<IntOrStr>("\"x\"").unwrap(), IntOrStr::Str("x".into()));
    }
}
