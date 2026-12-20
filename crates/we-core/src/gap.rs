//! Missing inputs (ARCHITECTURE.md principle 5). A missing input is a typed `Gap`, reported once
//! (deduplicated per `(code, subject)`) and logged as a `core.gap` event, never replaced by a guessed number.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;

/// Stable dotted code of a missing input: `"<crate>.<mechanic>.<what>"`, for example `"space.door.no_build"`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GapCode(pub Cow<'static, str>);

impl GapCode {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Display for GapCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One missing input: what is missing and, optionally, about whom (id text or config key).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    pub code: GapCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

impl Gap {
    pub fn new(code: &'static str) -> Gap {
        Gap { code: GapCode(Cow::Borrowed(code)), subject: None }
    }
    /// A gap with a code built at run time (data-driven mechanics).
    pub fn owned(code: String) -> Gap {
        Gap { code: GapCode(Cow::Owned(code)), subject: None }
    }
    pub fn about(mut self, subject: impl core::fmt::Display) -> Gap {
        self.subject = Some(subject.to_string());
        self
    }
}

impl core::fmt::Display for Gap {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.subject {
            Some(s) => write!(f, "{} ({s})", self.code),
            None => write!(f, "{}", self.code),
        }
    }
}

/// A value that may be unknown. Unknown is never replaced by a guessed number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Known<T> {
    Value(T),
    Gap(Gap),
}

impl<T> Known<T> {
    pub fn value(self) -> Option<T> {
        match self {
            Known::Value(v) => Some(v),
            Known::Gap(_) => None,
        }
    }
    pub fn is_known(&self) -> bool {
        matches!(self, Known::Value(_))
    }
    pub fn gap(&self) -> Option<&Gap> {
        match self {
            Known::Gap(g) => Some(g),
            Known::Value(_) => None,
        }
    }
    pub fn as_ref(&self) -> Known<&T> {
        match self {
            Known::Value(v) => Known::Value(v),
            Known::Gap(g) => Known::Gap(g.clone()),
        }
    }
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Known<U> {
        match self {
            Known::Value(v) => Known::Value(f(v)),
            Known::Gap(g) => Known::Gap(g),
        }
    }
    pub fn and_then<U>(self, f: impl FnOnce(T) -> Known<U>) -> Known<U> {
        match self {
            Known::Value(v) => f(v),
            Known::Gap(g) => Known::Gap(g),
        }
    }
    /// Both values, or the first gap.
    pub fn zip<U>(self, other: Known<U>) -> Known<(T, U)> {
        match (self, other) {
            (Known::Value(a), Known::Value(b)) => Known::Value((a, b)),
            (Known::Gap(g), _) | (_, Known::Gap(g)) => Known::Gap(g),
        }
    }
    /// The value, or report the gap to the log and give None.
    pub fn ok_or_log(self, log: &mut GapLog) -> Option<T> {
        match self {
            Known::Value(v) => Some(v),
            Known::Gap(g) => {
                log.report(g);
                None
            }
        }
    }
    pub fn from_option(v: Option<T>, gap: impl FnOnce() -> Gap) -> Known<T> {
        match v {
            Some(v) => Known::Value(v),
            None => Known::Gap(gap()),
        }
    }
    pub fn into_result(self) -> Result<T, Gap> {
        match self {
            Known::Value(v) => Ok(v),
            Known::Gap(g) => Err(g),
        }
    }
}

impl<T> From<Result<T, Gap>> for Known<T> {
    fn from(r: Result<T, Gap>) -> Self {
        match r {
            Ok(v) => Known::Value(v),
            Err(g) => Known::Gap(g),
        }
    }
}

/// Deduplicating collector. `report()` returns true the first time a `(code, subject)` pair is seen.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GapLog {
    seen: BTreeSet<(GapCode, Option<String>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fresh: Vec<Gap>,
}

impl GapLog {
    pub fn report(&mut self, gap: Gap) -> bool {
        let key = (gap.code.clone(), gap.subject.clone());
        if self.seen.insert(key) {
            self.fresh.push(gap);
            true
        } else {
            false
        }
    }
    /// Gaps first seen since the last drain, in report order (turned into `core.gap` events by the driver).
    pub fn drain_fresh(&mut self) -> Vec<Gap> {
        core::mem::take(&mut self.fresh)
    }
    pub fn seen(&self) -> impl Iterator<Item = (&GapCode, Option<&str>)> {
        self.seen.iter().map(|(c, s)| (c, s.as_deref()))
    }
    pub fn len(&self) -> usize {
        self.seen.len()
    }
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup() {
        let mut log = GapLog::default();
        assert!(log.report(Gap::new("space.door.no_build").about("a_1")));
        assert!(!log.report(Gap::new("space.door.no_build").about("a_1")));
        assert!(log.report(Gap::new("space.door.no_build").about("a_2")));
        assert!(log.report(Gap::new("space.door.no_build")));
        let fresh = log.drain_fresh();
        assert_eq!(fresh.len(), 3);
        assert!(log.drain_fresh().is_empty());
        assert_eq!(log.seen().count(), 3);
        let back: GapLog = serde_json::from_str(&serde_json::to_string(&log).unwrap()).unwrap();
        assert_eq!(back, log);
    }

    #[test]
    fn known_combinators() {
        let a: Known<i32> = Known::Value(2);
        let b: Known<i32> = Known::Gap(Gap::new("x.y.z"));
        assert_eq!(a.clone().map(|v| v * 2).value(), Some(4));
        assert_eq!(a.clone().zip(b.clone()).gap().unwrap().code.as_str(), "x.y.z");
        assert_eq!(b.clone().zip(Known::<u8>::Gap(Gap::new("other"))).gap().unwrap().code.as_str(), "x.y.z");
        let mut log = GapLog::default();
        assert_eq!(b.clone().ok_or_log(&mut log), None);
        assert_eq!(log.len(), 1);
        assert_eq!(Known::from_option(None::<u8>, || Gap::new("g")).gap().unwrap().code.as_str(), "g");
        assert_eq!(a.and_then(|v| if v > 1 { Known::Value(v) } else { Known::Gap(Gap::new("small")) }).value(), Some(2));
        assert_eq!(serde_json::to_string(&b).unwrap(), "{\"gap\":{\"code\":\"x.y.z\"}}");
    }
}
