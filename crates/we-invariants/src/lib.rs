//! Helpers of the invariant tests: a ledger that names what does not balance, the one list of known sources and
//! sinks, a search for amounts below zero, the first difference of two worlds and a guard against hangs. The tests stand in `tests/borders`, one file
//! for each border between two layers. No crate of the engine depends on this one.
#![forbid(unsafe_code)]

pub mod apart;
pub mod known;

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc;
use std::time::Duration;

/// How much of each commodity each holder has, in whole units.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    rows: BTreeMap<String, BTreeMap<String, i128>>,
}

/// One booked move of a commodity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    pub what: String,
    pub from: String,
    pub to: String,
    pub amount: i128,
}

impl Ledger {
    pub fn new() -> Ledger {
        Ledger::default()
    }

    /// Adds to what a holder has.
    pub fn add(&mut self, what: impl Into<String>, holder: impl Into<String>, amount: i128) {
        *self
            .rows
            .entry(what.into())
            .or_default()
            .entry(holder.into())
            .or_default() += amount;
    }

    pub fn of(&self, what: &str, holder: &str) -> i128 {
        self.rows
            .get(what)
            .and_then(|r| r.get(holder))
            .copied()
            .unwrap_or(0)
    }

    pub fn total(&self, what: &str) -> i128 {
        self.rows.get(what).map_or(0, |r| r.values().sum())
    }

    /// Every commodity that stands in one of the two.
    pub fn kinds<'a>(&'a self, other: &'a Ledger) -> BTreeSet<&'a String> {
        self.rows.keys().chain(other.rows.keys()).collect()
    }

    /// The commodities whose sum over all holders differs by more than `slack` units, each with the holders that changed.
    pub fn unbalanced(&self, after: &Ledger, slack: i128) -> Vec<String> {
        let mut out = Vec::new();
        for what in self.kinds(after) {
            let (a, b) = (self.total(what), after.total(what));
            if (b - a).abs() > slack {
                let empty = BTreeMap::new();
                let was = self.rows.get(what).unwrap_or(&empty);
                let is = after.rows.get(what).unwrap_or(&empty);
                let holders: BTreeSet<&String> = was.keys().chain(is.keys()).collect();
                let moved: Vec<String> = holders
                    .into_iter()
                    .map(|h| (h, after.of(what, h) - self.of(what, h)))
                    .filter(|(_, d)| *d != 0)
                    .take(8)
                    .map(|(h, d)| format!("{h} {d:+}"))
                    .collect();
                out.push(format!(
                    "{what}: {a} -> {b} ({:+}): {}",
                    b - a,
                    moved.join(", ")
                ));
            }
        }
        out
    }

    /// The holders whose amount did not change by exactly what the flows say.
    pub fn unbooked(&self, after: &Ledger, flows: &[Flow]) -> Vec<String> {
        let mut want = self.clone();
        for f in flows {
            want.add(&f.what, &f.from, -f.amount);
            want.add(&f.what, &f.to, f.amount);
        }
        let mut out = Vec::new();
        for what in want.kinds(after) {
            let holders: BTreeSet<&String> = [&want, after]
                .into_iter()
                .filter_map(|l| l.rows.get(what))
                .flat_map(BTreeMap::keys)
                .collect();
            for h in holders {
                let (w, is) = (want.of(what, h), after.of(what, h));
                if w != is {
                    let was = self.of(what, h);
                    out.push(format!("{what} of {h}: {was} -> {is}, booked {w}"));
                }
            }
        }
        out
    }

    /// Everybody who has less than nothing, except the holders `may` lets.
    pub fn overdrawn(&self, may: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for (what, row) in &self.rows {
            for (h, n) in row {
                if *n < 0 && !may(h) {
                    out.push(format!("{what} of {h}: {n}"));
                }
            }
        }
        out
    }
}

/// A real amount in whole units of `grain`, for a ledger.
pub fn grains(x: f64, grain: f64) -> i128 {
    assert!(x.is_finite(), "{x} is not an amount");
    (x / grain).round() as i128
}

/// Paths of numbers below zero whose key is in `amounts`, in anything serialized.
pub fn below_zero(v: &Value, amounts: &[&str]) -> Vec<String> {
    fn walk(v: &Value, path: &str, counts: bool, amounts: &[&str], out: &mut Vec<String>) {
        match v {
            Value::Number(n) if counts && n.as_f64().is_some_and(|x| x < 0.0) => {
                out.push(format!("{path} = {n}"));
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    walk(x, &format!("{path}[{i}]"), counts, amounts, out);
                }
            }
            Value::Object(m) => {
                for (k, x) in m {
                    let counts = amounts.contains(&k.as_str());
                    walk(x, &format!("{path}.{k}"), counts, amounts, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, "", false, amounts, &mut out);
    out
}

/// Runs `f` in a thread of its own and fails when it takes longer than `seconds`: a hang is a failure with a name.
pub fn within<T: Send + 'static>(
    what: &str,
    seconds: u64,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (tx, rx) = mpsc::channel();
    let work = std::thread::spawn(move || {
        // Nobody listens any more after a timeout.
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(x) => x,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: hangs, no end after {seconds} s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => match work.join() {
            Err(why) => std::panic::resume_unwind(why),
            Ok(()) => panic!("{what}: ended without a result"),
        },
    }
}

/// Whole numbers that look random, the same in every run.
pub struct Dice(pub u64);

impl Dice {
    pub fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    /// Between `lo` and `hi`.
    pub fn real(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.below(1_000_001) as f64 / 1e6
    }
}

/// Fails with every line of `faults`.
#[track_caller]
pub fn none(what: &str, faults: &[String]) {
    let shown = faults
        .iter()
        .take(12)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n  ");
    assert!(
        faults.is_empty(),
        "{what}: {} faults\n  {shown}",
        faults.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two(a: i128, b: i128) -> Ledger {
        let mut l = Ledger::new();
        l.add("coin", "a", a);
        l.add("coin", "b", b);
        l
    }

    #[test]
    fn the_ledger_names_what_does_not_balance() {
        let was = two(5, 0);
        assert!(was.unbalanced(&two(2, 3), 0).is_empty());
        assert_eq!(was.unbalanced(&two(5, 3), 0), ["coin: 5 -> 8 (+3): b +3"]);
        let gift = Flow {
            what: "coin".into(),
            from: "a".into(),
            to: "b".into(),
            amount: 3,
        };
        assert!(was
            .unbooked(&two(2, 3), std::slice::from_ref(&gift))
            .is_empty());
        assert_eq!(
            was.unbooked(&two(5, 3), &[gift]),
            ["coin of a: 5 -> 5, booked 2"]
        );
        assert_eq!(two(-1, 1).overdrawn(|_| false), ["coin of a: -1"]);
        assert!(two(-1, 1).overdrawn(|h| h == "a").is_empty());
    }

    #[test]
    fn amounts_below_zero_are_found_by_their_path() {
        let v = serde_json::json!({"x": [{"kg": 1.0}, {"kg": -2.0, "t_c": -5.0}]});
        assert_eq!(below_zero(&v, &["kg"]), [".x[1].kg = -2.0"]);
    }

    #[test]
    #[should_panic(expected = "hangs")]
    fn a_hang_is_a_failure() {
        within("a sleeper", 0, || {
            std::thread::sleep(Duration::from_millis(300))
        });
    }
}
