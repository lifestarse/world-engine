//! What the tests of running worlds share: the cases of the prototype ([`case`]) and the ways to run one that must change no bit.
//!
//! The tests at the end check the harness itself, so they run in every file that says `mod common;`. They also call every helper,
//! so that none is dead code in a file that needs only some.
pub mod case;

use case::Case;
use serde_json::Value;
use we_laws::run::Ms;

/// How a case is run. The default is its ordinary run. Whatever stands in the lists changes no bit of the result.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// At the tolerance 0.001 instead of 0.1. That does change the result.
    pub tight: bool,
    /// Instants at which the run stops and goes on.
    pub slices: Vec<Ms>,
    /// Instants at which somebody looks at the end of the run.
    pub looks: Vec<Ms>,
    /// Instants at which the world is saved and opened again, besides those of the case.
    pub opens: Vec<Ms>,
}

/// Rows of a book whose order means nothing. In any other list the order counts.
const ROWS: [&str; 6] = [
    "laws",
    "reactions",
    "checks",
    "with_mass",
    "fields",
    "paths",
];

/// A book as text, with its rows and all keys in an order that hangs on `seed`.
pub fn shuffled(book: &Value, seed: u64) -> String {
    let mut mix = Mix(seed);
    let mut out = Vec::new();
    for (key, v) in book.as_object().unwrap() {
        let v = match v {
            Value::Array(rows) if ROWS.contains(&key.as_str()) => {
                let mut rows: Vec<String> = rows.iter().map(|r| mix.write(r)).collect();
                mix.order(&mut rows);
                format!("[{}]", rows.join(","))
            }
            _ => mix.write(v),
        };
        out.push(format!("{}:{v}", Value::from(key.as_str())));
    }
    mix.order(&mut out);
    format!("{{{}}}", out.join(","))
}

/// Numbers that look like chance, the same for the same seed (splitmix64).
struct Mix(u64);

impl Mix {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn order(&mut self, list: &mut [String]) {
        for i in (1..list.len()).rev() {
            let other = self.draw() % (i as u64 + 1);
            list.swap(i, other as usize);
        }
    }

    /// JSON with the keys of every object in some order; lists stay as they are.
    fn write(&mut self, v: &Value) -> String {
        match v {
            Value::Object(entries) => {
                let mut out = Vec::new();
                for (key, v) in entries {
                    out.push(format!("{}:{}", Value::from(key.as_str()), self.write(v)));
                }
                self.order(&mut out);
                format!("{{{}}}", out.join(","))
            }
            Value::Array(rows) => {
                let rows: Vec<String> = rows.iter().map(|r| self.write(r)).collect();
                format!("[{}]", rows.join(","))
            }
            one => one.to_string(),
        }
    }
}

/// Where two worlds as text ([`case::Run::bits`]) first differ, with both values; None: they are equal to the bit.
pub fn first_difference(a: &str, b: &str) -> Option<String> {
    if a == b {
        return None;
    }
    let read = |t: &str| serde_json::from_str::<Value>(t).unwrap();
    differ("", &read(a), &read(b)).or_else(|| Some("only the form of the text differs".into()))
}

fn differ(at: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => x
            .keys()
            .chain(y.keys())
            .find_map(|k| differ(&format!("{at}/{k}"), &a[k], &b[k])),
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            (0..x.len()).find_map(|i| differ(&format!("{at}/{i}"), &x[i], &y[i]))
        }
        _ => (a != b).then(|| format!("{at}: {a} against {b}")),
    }
}

/// A short case with events, for the tests of the harness.
const SHORT: &str = "attack.gates";

#[test]
fn a_wrong_number_is_told_with_its_place_and_the_distance() {
    let mut row = case::data(SHORT);
    let values = row["expected"]["values"].as_array_mut().unwrap();
    let v = values
        .iter_mut()
        .find(|v| v["word"] == "taken" && v["at_ms"] == 4100)
        .unwrap();
    v["normal"] = Value::from(7);
    v["tight"] = Value::from(7);
    let case = Case::of(row, None).unwrap();
    assert!(case.has_tight());
    let faults = case.compare(&case.run(&Plan::default()), false);
    let [fault] = faults.as_slice() else {
        panic!("{faults:#?}");
    };
    let start =
        "attack.gates (normal): at 4100 ms x.city taken is 2e0; the prototype has 7e0, allowed is ";
    assert!(fault.starts_with(start), "{fault}");
}

#[test]
fn a_wrong_signal_is_told_with_its_place() {
    let told = |change: fn(&mut Value)| {
        let mut row = case::data("derived.bell");
        change(&mut row["expected"]["signals"][0]);
        let case = Case::of(row, None).unwrap();
        case.compare(&case.run(&Plan::default()), false)
    };
    assert_eq!(told(|_| {}), Vec::<String>::new());
    let twice: fn(&mut Value) = |s| {
        s["sent"]["E"] = Value::from(2.0);
        s["tight"]["sent"]["E"] = Value::from(2.0);
    };
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 4] = [
        (twice, "sent ring.E is 1e0; the prototype has 2e0"),
        (
            |s| s["delay_exact_ms"] = Value::from(60.0),
            "on its way for Some(50) ms; it must be Some(60.0) ms",
        ),
        (
            |s| s["sent_at_ms"] = Value::from(900),
            "sent at 1000 ms by event Some(0) of rings; in the prototype at 900 ms",
        ),
        (
            |s| s["sent_at_ms"] = Value::Null,
            "sent at Some(1000) ms; in the prototype at None ms",
        ),
    ];
    for (change, want) in changes {
        let faults = told(change);
        let [fault] = faults.as_slice() else {
            panic!("{want}: {faults:#?}");
        };
        let start = format!("derived.bell (normal): at 1500 ms ring of x.bell at 17 m: {want}");
        assert!(fault.starts_with(&start), "{fault}");
    }
}

#[test]
fn slices_looks_openings_and_another_order_of_rows_change_no_bit() {
    let case = Case::load(SHORT).unwrap();
    let once = case.run(&Plan::default());
    let often = Plan {
        slices: vec![1, 1999, 2000, 3500],
        looks: vec![0, 1500, 4000],
        opens: vec![700, 2000, 4050],
        ..Plan::default()
    };
    let mixed = Case::of(case.row.clone(), Some(7)).unwrap();
    for case in [&case, &mixed] {
        let other = case.run(&often);
        assert_eq!(first_difference(&once.bits, &other.bits), None);
        assert_eq!(once.events, other.events);
    }
    let tight = case.run(&Plan {
        tight: true,
        ..Plan::default()
    });
    assert!(first_difference(&once.bits, &tight.bits).is_some_and(|d| d.starts_with("/")));
}

#[test]
fn a_shuffled_book_has_the_same_rows_in_another_order() {
    let book = case::data(SHORT)["book"].clone();
    let (a, b) = (shuffled(&book, 1), shuffled(&book, 2));
    assert_ne!(a, b);
    assert_eq!(a, shuffled(&book, 1));
    let sorted = |t: &str| {
        let mut v: Value = serde_json::from_str(t).unwrap();
        for key in ROWS {
            if let Some(rows) = v[key].as_array_mut() {
                rows.sort_by_key(Value::to_string);
            }
        }
        v
    };
    assert_eq!(sorted(&a), sorted(&b));
    assert_eq!(sorted(&a), sorted(&book.to_string()));
}
