//! Motion of the shipped things under the shipped laws (`laws/*.json`): the stone from the sky against the closed formula of the library, the
//! pot that bursts, and a cold box added to the shipped book. No shipped row is changed.
//!
//! Sending is not in this build; the harness makes moves to the carrier of the sends ([`common::case`]).
#![allow(clippy::unwrap_used)]

mod common;

use common::case::{data, Case, Run};
use common::Plan;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use we_laws::run::Ms;
use we_laws::{LawsError, Quantity};

fn shipped(name: &str) -> Value {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws");
    let text = std::fs::read_to_string(dir.join(name)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// The thing `x` under this book, with these words (node, word, unit) read at these instants. Between them the world is looked at too.
fn case_of(book: Value, thing: &Value, at: &[Ms], words: &[[&str; 3]]) -> Result<Case, LawsError> {
    let values: Vec<Value> = at
        .iter()
        .flat_map(|t| {
            let of = move |[node, word, unit]: &[&str; 3]| json!({"at_ms": t, "node": node, "word": word, "unit": unit});
            words.iter().map(of)
        })
        .collect();
    let row = json!({
        "id": "shipped", "book": book, "place": [{"as": "x", "thing": thing}],
        "read": {"at_ms": at}, "expected": {"values": values}
    });
    Case::of(row, None)
}

/// A run whose books were 0 at every instant that was read, in the world and in a look at it.
fn run(case: &Case, tight: bool) -> Run {
    let run = case.run(&Plan {
        tight,
        ..Plan::default()
    });
    assert_eq!(run.faults, Vec::<String>::new());
    run
}

fn read(run: &Run, at: Ms, node: &str, word: &str) -> f64 {
    let key = (at, node.to_string(), word.to_string());
    run.values[&key].unwrap_or_else(|| panic!("{node} {word} has no value at {at} ms"))
}

/// When a law was done for the first time.
fn first(run: &Run, law: &str) -> Option<Ms> {
    let mut done = run.events.iter().filter(|e| e.done && e.law == law);
    done.next().map(|e| e.at_ms)
}

fn gaps(run: &Run) -> Vec<String> {
    let all = run.last.gaps();
    all.map(|g| format!("{} {}: {}", g.note.at, g.note.sort, g.note.text))
        .collect()
}

#[test]
fn the_shipped_stone_bursts_where_the_library_says() {
    let stone = &shipped("things.json")["stone"];
    let words = [["x.body", "z", "m"], ["x.body", "vx", "m s^-1"]];
    for tight in [false, true] {
        let whole = case_of(shipped("book.json"), stone, &[60_000], &[]).unwrap();
        let burst = first(&run(&whole, tight), "comes.apart").unwrap();
        let mut at: Vec<Ms> = (0..burst - 1).step_by(500).collect();
        at.extend([burst - 1, burst]);
        let case = case_of(shipped("book.json"), stone, &at, &words).unwrap();
        let seen = run(&case, tight);

        // The same numbers as in the thing, given to the closed formula.
        let book = seen.last.book();
        let given = [
            ("L", "50 m"),
            ("rhoi", "3300 kg m^-3"),
            ("v", "17000 m s^-1"),
            ("th", "0.7853981633974483 rad"),
            ("Y", "2.1e6 Pa"),
            ("rho0", "1.225 kg m^-3"),
            ("H", "8000 m"),
        ];
        let given: BTreeMap<String, Quantity> = given
            .iter()
            .map(|(name, x)| (name.to_string(), Quantity::parse(&book.units, x).unwrap()))
            .collect();
        let formula = book
            .library
            .calc(&book.units, "impact.burst_altitude", &given)
            .unwrap()
            .value;
        assert!((formula - 7162.4657).abs() < 0.001, "{formula} m");

        // The formula keeps the speed on the way. The stone keeps it only high up and loses most of it while it flattens, in the last
        // seconds. So it bursts a little lower.
        let z = read(&seen, burst, "x.body", "z");
        let lower = (formula - z) / formula;
        assert!(
            (0.0..0.0075).contains(&lower),
            "{z} m at {burst} ms, by the formula {formula} m"
        );
        // It falls all the way, and slows down all the way, until it stops at once.
        for pair in at.windows(2) {
            let of = |word: &str| [pair[0], pair[1]].map(|t| read(&seen, t, "x.body", word));
            let (z, vx) = (of("z"), of("vx"));
            assert!(z[1] < z[0], "{z:?} m at {pair:?} ms");
            assert!(vx[1] < vx[0], "{vx:?} m/s at {pair:?} ms");
        }
        // Of 12021 m/s at the start it has 12010 at 5 s, 10794 at 7 s, 4736 at 8 s (the prototype too) and 3680 one ms before the burst.
        // So the air takes a part of the speed, and the burst takes a large rest at once.
        assert!(read(&seen, 5000, "x.body", "vx") > 12_000.0);
        assert!(read(&seen, burst - 1, "x.body", "vx") > 3_000.0);
        assert!(read(&seen, burst, "x.body", "vx").abs() < 1e-6);
    }
}

#[test]
fn the_wall_of_a_shut_pot_gives_by_the_gas_that_expands_and_not_without_saying_so() {
    let row = data("regress.closed_pot");
    let pot = &row["place"][0]["thing"];
    let mut book = shipped("book.json");
    let case = case_of(
        book.clone(),
        pot,
        &[300_000, 619_000, 621_000, 1_200_000],
        &[],
    )
    .unwrap();
    let burst = first(&run(&case, false), "wall.gives").unwrap();
    assert!((600_000..640_000).contains(&burst), "{burst} ms");

    // The same law without the word is refused before anything runs.
    let laws = book["laws"].as_array_mut().unwrap();
    let wall = laws.iter_mut().find(|l| l["id"] == "wall.gives").unwrap();
    assert!(wall.as_object_mut().unwrap().remove("makes_work").is_some());
    let refused = case_of(book, pot, &[1000], &[]).err().unwrap().to_string();
    assert!(refused.contains("turns heat of a into a.held"), "{refused}");
}

/// The shipped book, with the laws of this case that it does not have.
fn with_laws_of(id: &str) -> (Value, Value) {
    let mut row = data(id);
    let mut book = shipped("book.json");
    let laws = book["laws"].as_array_mut().unwrap();
    let there: Vec<Value> = laws.iter().map(|l| l["id"].clone()).collect();
    let own = row["book"]["laws"].as_array().unwrap().iter();
    laws.extend(own.filter(|l| !there.contains(&l["id"])).cloned());
    assert_eq!(laws.len(), there.len() + 3);
    (book, row["place"][0]["thing"].take())
}

#[test]
fn a_cold_box_with_a_motor_stays_cold_and_without_its_work_it_warms_up() {
    const HOUR: Ms = 3_600_000;
    let at = [1, 3, 6, 12, 24, 48].map(|h| h * HOUR);
    let words = [["x.box", "T", "K"], ["x.room", "T", "K"]];

    let (book, thing) = with_laws_of("attack.cold_box");
    let cools = run(&case_of(book, &thing, &at, &words).unwrap(), false);
    for t in at {
        // It switches at 276 K and 279 K.
        let box_t = read(&cools, t, "x.box", "T");
        assert!((275.9..=279.1).contains(&box_t), "{box_t} K at {t} ms");
    }
    // The room gets the work of the motor besides.
    assert!(read(&cools, at[5], "x.room", "T") > read(&cools, at[0], "x.room", "T"));
    assert_eq!(gaps(&cools), Vec::<String>::new());

    let (book, thing) = with_laws_of("attack.cold_box_unpaid");
    let stands = run(&case_of(book, &thing, &at, &words).unwrap(), false);
    let box_t = at.map(|t| read(&stands, t, "x.box", "T"));
    assert!(box_t.is_sorted(), "{box_t:?}");
    assert!(box_t[5] > 290.0, "{box_t:?}");
    let told = "uphill: would make heat run uphill without enough work to pay for it";
    let all = gaps(&stands);
    assert!(
        matches!(&all[..], [one] if one.starts_with("heat.pump@") && one.ends_with(told)),
        "{all:?}"
    );
}
