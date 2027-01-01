//! Two ways to live one world, and the first midnight, row and fields at which they are not the same.
use core::fmt;
use serde_json::Value;
use we_core::canon::differ::{differ, Differs};
use we_core::time::Instant;

/// So many fields are told.
const FIELDS: usize = 20;

/// A row of the log of a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub at: Instant,
    /// Its kind and the name of what happened: `sim.event lod_changed`.
    pub name: String,
    pub body: Value,
}

impl Told {
    pub fn new(at: Instant, kind: &str, body: Value) -> Told {
        let what = match &body {
            Value::String(s) => Some(s.as_str()),
            Value::Object(m) if m.len() == 1 => m.keys().next().map(String::as_str),
            _ => None,
        };
        let name = what.map_or(kind.to_string(), |w| format!("{kind} {w}"));
        Told { at, name, body }
    }
}

/// A world that was lived up to an instant.
#[derive(Clone, Debug, PartialEq)]
pub struct Lived {
    pub state: Value,
    pub rows: Vec<Told>,
}

impl Lived {
    /// The same without the instants of the rows of these names (`known::STAMPED`).
    pub fn unstamped(mut self, rows: &[(&str, &str)]) -> Lived {
        for r in &mut self.rows {
            if rows.iter().any(|(name, _)| *name == r.name) {
                r.at = Instant::at_minute(0);
            }
        }
        self
    }
}

/// Where two worlds are not the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Apart {
    /// The first of the instants looked at by which they are apart.
    pub by: Option<Instant>,
    /// The first row that is not the same, each side counted without the rows that were left out.
    pub row: Option<(usize, Option<Told>, Option<Told>)>,
    pub fields: Vec<Differs>,
}

impl fmt::Display for Apart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(by) = self.by {
            write!(f, "apart by {by:?}")?;
        }
        match &self.row {
            None => write!(f, "\n  the logs are the same")?,
            Some((i, a, b)) => {
                write!(f, "\n  row {i}")?;
                for (side, row) in [("one", a), ("other", b)] {
                    match row {
                        Some(r) => write!(f, "\n    {side}: {:?} {} {}", r.at, r.name, r.body)?,
                        None => write!(f, "\n    {side}: no row")?,
                    }
                }
            }
        }
        for d in &self.fields {
            write!(f, "\n  {d}")?;
        }
        Ok(())
    }
}

/// Where two worlds differ. `leave`: the names of the rows that may (`known::CUT`, `known::SAVED`).
pub fn apart(a: &Lived, b: &Lived, leave: &[(&str, &str)]) -> Option<Apart> {
    let counts = |r: &&Told| leave.iter().all(|(name, _)| *name != r.name);
    let (mut x, mut y) = (a.rows.iter().filter(counts), b.rows.iter().filter(counts));
    let mut i = 0;
    let row = loop {
        match (x.next(), y.next()) {
            (None, None) => break None,
            (p, q) if p == q => i += 1,
            (p, q) => break Some((i, p.cloned(), q.cloned())),
        }
    };
    let fields = differ(&a.state, &b.state, FIELDS);
    (row.is_some() || !fields.is_empty()).then_some(Apart {
        by: None,
        row,
        fields,
    })
}

/// Lives one world in two ways up to the last of the instants `at` and tells where they differ. A way lives the world anew from its
/// beginning up to the instant it is given: a look on the way would cut the time, and that is what is asked about.
/// So only worlds that end apart cost more than one life each; then the first instant of `at` by which they are apart is
/// searched by halves, on the word that they do not come together again after it.
pub fn first_apart(
    at: &[Instant],
    a: impl Fn(Instant) -> Lived + Sync,
    b: impl Fn(Instant) -> Lived + Sync,
    leave: &[(&str, &str)],
) -> Option<Apart> {
    let by = |t: Instant| {
        let (x, y) = std::thread::scope(|s| {
            let x = s.spawn(|| a(t));
            let y = b(t);
            (x.join(), y)
        });
        let x = x.unwrap_or_else(|why| std::panic::resume_unwind(why));
        apart(&x, &y, leave).map(|found| Apart {
            by: Some(t),
            ..found
        })
    };
    let (mut low, mut high) = (0, at.len().checked_sub(1).expect("an instant to live to"));
    let mut found = by(at[high])?;
    while low < high {
        let mid = low + (high - low) / 2;
        match by(at[mid]) {
            Some(x) => (high, found) = (mid, x),
            None => low = mid + 1,
        }
    }
    Some(found)
}

/// Fails with what is told of two worlds that are apart.
#[track_caller]
pub fn together(what: &str, found: Option<Apart>) {
    if let Some(x) = found {
        panic!("{what}: {x}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DAY: i64 = 1440;

    /// A world that counts its hours and tells each; from the hour `odd` on it has a field more, and tells another thing in it.
    fn counts(odd: Option<i64>) -> impl Fn(Instant) -> Lived {
        move |until| {
            let hours = until.minute().0 / 60;
            let is_odd = |h: i64| odd.is_some_and(|o| h >= o);
            let mut state = json!({"hours": hours});
            if is_odd(hours) {
                state["foul"] = json!([odd]);
            }
            let rows = (1..=hours).flat_map(|h| {
                let what = if Some(h) == odd { "cough" } else { "hour" };
                let at = Instant::at_minute(h * 60);
                let slice = (odd.is_some() && h % 5 == 0).then(|| json!({"slice": h}));
                [Some(json!({ what: h })), slice]
                    .into_iter()
                    .flatten()
                    .map(move |body| Told::new(at, "sim.event", body))
            });
            Lived {
                state,
                rows: rows.collect(),
            }
        }
    }

    #[test]
    fn the_first_midnight_and_row_apart_are_named() {
        let midnights: Vec<Instant> = (1..=9).map(|d| Instant::at_minute(d * DAY)).collect();
        let slices = [("sim.event slice", "one for each piece")];
        for hour in [1, 24, 25, 100, 9 * 24] {
            let found = first_apart(&midnights, counts(None), counts(Some(hour)), &slices);
            let found = found.expect("they are apart");
            let day = (hour + 23) / 24;
            assert_eq!(found.by, Some(Instant::at_minute(day * DAY)), "hour {hour}");
            let (i, one, other) = found.row.clone().expect("a row");
            assert_eq!(i as i64, hour - 1);
            assert_eq!(one.expect("one").name, "sim.event hour");
            let other = other.expect("other");
            assert_eq!(
                (other.at, other.name.as_str()),
                (Instant::at_minute(hour * 60), "sim.event cough")
            );
            assert_eq!(found.fields.len(), 1);
            assert_eq!(
                found.fields[0].to_string(),
                format!("/foul: nothing | [{hour}]")
            );
        }
        let never = first_apart(&midnights, counts(None), counts(None), &[]);
        assert_eq!(never, None);
        let late = first_apart(&midnights, counts(None), counts(Some(999)), &slices);
        assert_eq!(late, None, "the slices are left out");
        let told = first_apart(&midnights, counts(None), counts(Some(999)), &[]);
        let (i, _, other) = told.expect("they are not").row.expect("a row");
        assert_eq!(
            (i, other.expect("a slice").name.as_str()),
            (5, "sim.event slice")
        );
    }
}
