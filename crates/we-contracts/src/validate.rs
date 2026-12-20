//! Validation of records (s01 3, 3.1): every record checks its value ranges on construction and
//! after deserialisation. 'Record::errors' lists every violation (never panics); 'parse' is the
//! only way JSON becomes a record.

use crate::error::{ContractError, ContractResult};
use serde::de::DeserializeOwned;
use serde::Serialize;
use we_core::error::InvalidReason;

/// A contract record: serde plus value checks.
pub trait Record: Serialize + DeserializeOwned {
    /// Every violated rule, in field order. Empty = valid.
    fn errors(&self) -> Vec<ContractError> {
        Vec::new()
    }
    /// Ok if 'errors' is empty, else the first error.
    fn check(&self) -> ContractResult<()> {
        match self.errors().into_iter().next() {
            None => Ok(()),
            Some(e) => Err(e),
        }
    }
    /// Consume and return self if valid.
    fn validated(self) -> ContractResult<Self> {
        self.check()?;
        Ok(self)
    }
}

/// Parse JSON text into a validated record (unknown fields rejected by the record's serde rules).
pub fn parse<T: Record>(json: &str) -> ContractResult<T> {
    let v: T = serde_json::from_str(json).map_err(|e| ContractError::Parse { what: core::any::type_name::<T>(), reason: e.to_string() })?;
    v.validated()
}

/// Parse a JSON value into a validated record.
pub fn from_value<T: Record>(v: serde_json::Value) -> ContractResult<T> {
    let x: T = serde_json::from_value(v).map_err(|e| ContractError::Parse { what: core::any::type_name::<T>(), reason: e.to_string() })?;
    x.validated()
}

/// Canonical JSON text of a valid record (the "plain" form of s01 3.1, keys sorted).
pub fn to_json<T: Record>(x: &T) -> ContractResult<String> {
    x.check()?;
    we_core::canon::to_canon_string(x).map_err(|e| ContractError::Parse { what: core::any::type_name::<T>(), reason: e.to_string() })
}

/// Collector used by 'errors' implementations.
#[derive(Debug, Default)]
pub struct Errs(pub Vec<ContractError>);

impl Errs {
    pub fn new() -> Errs {
        Errs(Vec::new())
    }
    pub fn push(&mut self, e: ContractError) {
        self.0.push(e);
    }
    pub fn bad(&mut self, field: &'static str, reason: InvalidReason) {
        self.0.push(ContractError::invalid(field, reason));
    }
    /// Push a rule error when 'violated' is true.
    pub fn rule(&mut self, violated: bool, field: &'static str, rule: &'static str) {
        if violated {
            self.0.push(ContractError::rule(field, rule));
        }
    }
    pub fn finite(&mut self, field: &'static str, x: f64) {
        if !x.is_finite() {
            self.bad(field, InvalidReason::NonFinite);
        }
    }
    /// Finite and >= 0.
    pub fn nonneg(&mut self, field: &'static str, x: f64) {
        if !x.is_finite() {
            self.bad(field, InvalidReason::NonFinite);
        } else if x < 0.0 {
            self.bad(field, InvalidReason::Negative);
        }
    }
    /// Finite and > 0.
    pub fn positive(&mut self, field: &'static str, x: f64) {
        if !x.is_finite() {
            self.bad(field, InvalidReason::NonFinite);
        } else if x <= 0.0 {
            self.bad(field, InvalidReason::OutOfRange { lo: 0.0, hi: f64::MAX, got: x });
        }
    }
    /// Finite and in [lo, hi].
    pub fn range(&mut self, field: &'static str, x: f64, lo: f64, hi: f64) {
        if !x.is_finite() {
            self.bad(field, InvalidReason::NonFinite);
        } else if x < lo || x > hi {
            self.bad(field, InvalidReason::OutOfRange { lo, hi, got: x });
        }
    }
    /// Finite share in [0, 1].
    pub fn share(&mut self, field: &'static str, x: f64) {
        self.range(field, x, 0.0, 1.0)
    }
    pub fn opt_nonneg(&mut self, field: &'static str, x: Option<f64>) {
        if let Some(x) = x {
            self.nonneg(field, x)
        }
    }
    pub fn opt_positive(&mut self, field: &'static str, x: Option<f64>) {
        if let Some(x) = x {
            self.positive(field, x)
        }
    }
    pub fn opt_finite(&mut self, field: &'static str, x: Option<f64>) {
        if let Some(x) = x {
            self.finite(field, x)
        }
    }
    pub fn opt_share(&mut self, field: &'static str, x: Option<f64>) {
        if let Some(x) = x {
            self.share(field, x)
        }
    }
    pub fn opt_range(&mut self, field: &'static str, x: Option<f64>, lo: f64, hi: f64) {
        if let Some(x) = x {
            self.range(field, x, lo, hi)
        }
    }
    pub fn non_empty(&mut self, field: &'static str, s: &str) {
        if s.is_empty() {
            self.bad(field, InvalidReason::Empty);
        }
    }
    /// Every item unique (by the given key).
    pub fn unique<T, K: Ord>(&mut self, field: &'static str, xs: &[T], key: impl Fn(&T) -> K) {
        let mut seen = std::collections::BTreeSet::new();
        for x in xs {
            if !seen.insert(key(x)) {
                self.bad(field, InvalidReason::Duplicate);
                return;
            }
        }
    }
    /// Append the errors of a nested record.
    pub fn nested<R: Record>(&mut self, r: &R) {
        self.0.extend(r.errors());
    }
    pub fn finish(self) -> Vec<ContractError> {
        self.0
    }
}

/// Serde helper: 'skip_serializing_if' for default values (sparse fields, s01 3.1 rule 2).
pub fn is_default<T: Default + PartialEq>(x: &T) -> bool {
    *x == T::default()
}

/// Serde helper for sparse bools.
pub fn is_false(b: &bool) -> bool {
    !*b
}

/// Serde helper for sparse bools that default to true.
pub fn is_true(b: &bool) -> bool {
    *b
}

/// Serde default helper.
pub fn yes() -> bool {
    true
}

/// Serde helper for sparse zero floats.
pub fn is_zero_f64(x: &f64) -> bool {
    *x == 0.0
}

/// Serde adapter: a map whose keys are not JSON string keys (ActorId, TargetRef, tuples) written as a
/// sorted list of [key, value] pairs. Duplicate keys are rejected on read.
///
/// Integration v2 (requests/we-contracts.md 1 follow-up): this list form STAYS the wire form of every
/// ActorId-keyed contract map even though ActorId is now a canon KEY_MARKER key. `parse`, `from_value`,
/// the knowledge dump and every other plain `serde_json` path reject an ActorId map key (serde_json
/// takes only string-like keys; the KEY_MARKER text form is understood by `we_core::canon` alone), and
/// TargetRef keys are not KEY_MARKER types at all. Dropping the adapters would need every read and
/// write of these records to go through canon and a snapshot format bump (test
/// `pairs_stay_the_wire_form`).
pub mod pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer, K: Serialize, V: Serialize>(m: &BTreeMap<K, V>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(m.iter())
    }
    pub fn deserialize<'de, D: Deserializer<'de>, K: Deserialize<'de> + Ord, V: Deserialize<'de>>(d: D) -> Result<BTreeMap<K, V>, D::Error> {
        let v: Vec<(K, V)> = Vec::deserialize(d)?;
        let n = v.len();
        let m: BTreeMap<K, V> = v.into_iter().collect();
        if m.len() != n {
            return Err(serde::de::Error::custom("duplicate key"));
        }
        Ok(m)
    }
}

#[cfg(test)]
mod pairs_tests {
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;
    use we_core::id::{ActorId, PersonId};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Keyed {
        #[serde(with = "super::pairs")]
        m: BTreeMap<ActorId, u8>,
    }

    #[test]
    fn pairs_stay_the_wire_form() {
        let m: BTreeMap<ActorId, u8> = [(ActorId::Person(PersonId(2)), 7), (ActorId::Person(PersonId(1)), 3)].into_iter().collect();
        // Plain serde_json cannot write an ActorId map key: this is why the adapter stays.
        assert!(serde_json::to_string(&m).is_err());
        let k = Keyed { m };
        let j = serde_json::to_string(&k).unwrap();
        assert_eq!(j, r#"{"m":[[{"person":1},3],[{"person":2},7]]}"#);
        assert_eq!(serde_json::from_str::<Keyed>(&j).unwrap(), k);
        assert_eq!(we_core::canon::to_canon_string(&k).unwrap(), j);
        assert!(serde_json::from_str::<Keyed>(r#"{"m":[[{"person":1},3],[{"person":1},4]]}"#).is_err(), "duplicate key");
    }
}

/// 'pairs' for an optional map.
pub mod opt_pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer, K: Serialize, V: Serialize>(m: &Option<BTreeMap<K, V>>, s: S) -> Result<S::Ok, S::Error> {
        match m {
            None => s.serialize_none(),
            Some(m) => s.serialize_some(&m.iter().collect::<Vec<_>>()),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>, K: Deserialize<'de> + Ord, V: Deserialize<'de>>(d: D) -> Result<Option<BTreeMap<K, V>>, D::Error> {
        let v: Option<Vec<(K, V)>> = Option::deserialize(d)?;
        match v {
            None => Ok(None),
            Some(v) => {
                let n = v.len();
                let m: BTreeMap<K, V> = v.into_iter().collect();
                if m.len() != n {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
                Ok(Some(m))
            }
        }
    }
}
