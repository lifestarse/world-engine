//! JSON read strictly: a key given twice and a key nobody knows are refused, never dropped.
use crate::error::{LawsError, Result};
use crate::quantity::Quantity;
use crate::unit::Units;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

/// Parses `text`; `file` stands in the error. A key given twice in one object is refused at any depth.
pub fn parse(file: &str, text: &str) -> Result<Value> {
    let bad = |e: serde_json::Error| LawsError::Json {
        file: file.to_string(),
        why: e.to_string(),
    };
    let mut d = serde_json::Deserializer::from_str(text);
    let v = Strict.deserialize(&mut d).map_err(bad)?;
    d.end().map_err(bad)?;
    Ok(v)
}

struct Strict;

impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("not a finite number"))
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = a.next_element_seed(Strict)? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(k) = a.next_key::<String>()? {
            let v = a.next_value_seed(Strict)?;
            if out.contains_key(&k) {
                return Err(de::Error::custom(format!("the key \"{k}\" is given twice")));
            }
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

/// One JSON object that describes something, with the name it has in messages. Every reader of a row goes
/// through it, so no reader can overlook a key: [`Row::new`] refuses all it does not know.
#[derive(Copy, Clone, Debug)]
pub struct Row<'a> {
    pub at: &'a str,
    map: &'a Map<String, Value>,
}

impl<'a> Row<'a> {
    /// The object `v`, if it has no other keys than `keys` (`only` of kernel.py).
    pub fn new(at: &'a str, v: &'a Value, keys: &[&str]) -> Result<Row<'a>> {
        let row = Row::free(at, v)?;
        let mut unknown: Vec<&String> = row
            .map
            .keys()
            .filter(|k| !keys.contains(&k.as_str()))
            .collect();
        unknown.sort();
        match unknown.first() {
            Some(k) => Err(row.fault(format!(
                "the kernel does not know \"{k}\"; it knows {}",
                keys.join(", ")
            ))),
            None => Ok(row),
        }
    }

    /// An object whose keys are names chosen by the writer.
    pub fn free(at: &'a str, v: &'a Value) -> Result<Row<'a>> {
        match v {
            Value::Object(map) => Ok(Row { at, map }),
            _ => Err(LawsError::why("must be an object with keys").at(at)),
        }
    }

    pub fn fault(&self, why: impl Into<String>) -> LawsError {
        LawsError::why(why).at(self.at)
    }
    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key)
    }
    pub fn need(&self, key: &str) -> Result<&'a Value> {
        self.get(key)
            .ok_or_else(|| self.fault(format!("missing {key}")))
    }
    /// All pairs, sorted by key.
    pub fn entries(&self) -> Vec<(&'a str, &'a Value)> {
        let mut out: Vec<_> = self.map.iter().map(|(k, v)| (k.as_str(), v)).collect();
        out.sort_by_key(|(k, _)| *k);
        out
    }

    pub fn opt_str(&self, key: &str) -> Result<Option<&'a str>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(self.fault(format!("{key} must be a text"))),
        }
    }
    pub fn str(&self, key: &str) -> Result<&'a str> {
        self.need(key)?;
        self.opt_str(key)?
            .ok_or_else(|| self.fault(format!("missing {key}")))
    }
    /// true, false, 1 or 0; absent is false.
    pub fn flag(&self, key: &str) -> Result<bool> {
        match self.get(key) {
            None => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(v) if v.as_f64() == Some(1.0) => Ok(true),
            Some(v) if v.as_f64() == Some(0.0) => Ok(false),
            Some(_) => Err(self.fault(format!("{key} must be true or false"))),
        }
    }
    /// A plain JSON number.
    pub fn opt_num(&self, key: &str) -> Result<Option<f64>> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => match v.as_f64().filter(|x| x.is_finite()) {
                Some(x) => Ok(Some(x)),
                None => Err(self.fault(format!("{key} must be a number"))),
            },
        }
    }
    /// The items of a list; an absent key is an empty list.
    pub fn list(&self, key: &str) -> Result<&'a [Value]> {
        match self.get(key) {
            None => Ok(&[]),
            Some(Value::Array(a)) => Ok(a),
            Some(_) => Err(self.fault(format!("{key} must be a list"))),
        }
    }
    /// A list of texts; an absent key is an empty list.
    pub fn texts(&self, key: &str) -> Result<Vec<String>> {
        let one = |v: &Value| match v {
            Value::String(s) => Ok(s.clone()),
            _ => Err(self.fault(format!("{key} must be a list of texts"))),
        };
        self.list(key)?.iter().map(one).collect()
    }
    /// The pairs of an object with free names, sorted; an absent key is an empty object.
    pub fn pairs(&self, key: &str) -> Result<Vec<(&'a str, &'a Value)>> {
        match self.get(key) {
            None => Ok(Vec::new()),
            Some(v) => match Row::free(self.at, v) {
                Ok(r) => Ok(r.entries()),
                Err(_) => Err(self.fault(format!("{key} must be an object with keys"))),
            },
        }
    }
    pub fn opt_quantity(&self, units: &Units, key: &str) -> Result<Option<Quantity>> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => match Quantity::from_json(units, v) {
                Ok(q) => Ok(Some(q)),
                Err(LawsError::Refused { why, .. }) => Err(self.fault(format!("{key}: {why}"))),
                Err(e) => Err(e),
            },
        }
    }
    /// Quantities under free names (`num`, `par`, `world`).
    pub fn quantities(&self, units: &Units, key: &str) -> Result<BTreeMap<String, Quantity>> {
        let mut out = BTreeMap::new();
        for (k, v) in self.pairs(key)? {
            let q = Quantity::from_json(units, v).map_err(|e| self.fault(format!("{k}: {e}")))?;
            out.insert(k.to_string(), q);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_given_twice_is_refused_at_any_depth() {
        assert!(parse("f", r#"{"a":[1,2.5,null,true,"x"]}"#).is_ok());
        let e = parse("f.json", r#"{"a":{"b":1,"b":2}}"#)
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("f.json: the key \"b\" is given twice"), "{e}");
        assert!(parse("f", "{} {}").is_err());
        assert!(parse("f", "[1e999]").is_err());
    }

    #[test]
    fn an_unknown_key_is_named_with_the_known_ones() {
        let v = parse("f", r#"{"stuff":1,"colour":2}"#).unwrap();
        let e = Row::new("node x", &v, &["stuff", "energy"])
            .unwrap_err()
            .to_string();
        assert_eq!(
            e,
            "node x: the kernel does not know \"colour\"; it knows stuff, energy"
        );
    }
}
