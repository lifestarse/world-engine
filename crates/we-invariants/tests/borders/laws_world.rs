//! we-laws and its data: the shipped things run on their laws, and nothing comes from nothing.
use serde_json::{json, Value};
use std::sync::Arc;
use we_invariants::{none, within};
use we_laws::run::World;
use we_laws::{check, Checked, Sources};

fn shipped(name: &str) -> Value {
    let path = format!("{}/../../laws/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn checked(book: &Value, things: &Value) -> Checked {
    let mut s = Sources::default();
    s.add("library.json", &shipped("library.json").to_string())
        .unwrap();
    s.add("book.json", &book.to_string()).unwrap();
    s.add("things.json", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    c
}

fn placed(c: &Checked, name: &str) -> World {
    let book = Arc::new(c.book.clone().unwrap());
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &c.things[name]).unwrap();
    w
}

/// The mass of all nodes that are not outside, added up here and not by the kernel.
fn mass(w: &World) -> f64 {
    let inside: Vec<String> = w
        .places()
        .nodes
        .values()
        .filter(|n| !n.outside)
        .map(|n| n.name.clone())
        .collect();
    inside
        .iter()
        .map(|n| w.get(n, "m").unwrap().unwrap().value)
        .sum()
}

/// What has left for the outside, by the account.
fn gone(w: &World, unit: &str) -> f64 {
    let rows = w.account();
    rows.iter()
        .filter(|r| r.unit == unit)
        .map(|r| r.amount)
        .sum()
}

/// What is wrong with a world after a run that began with `before` kg.
fn faults(w: &World, before: f64) -> Vec<String> {
    let mut out = Vec::new();
    // Some islands stand before now; a look brings all of them to one instant.
    let w = &w.look(w.now_ms()).unwrap();
    let books = w.books().unwrap();
    if !books.is_zero() {
        out.push(format!("the books do not close: {books:?}"));
    }
    if let Err(e) = w.check_kept() {
        out.push(format!("kept lists: {e:?}"));
    }
    let (left, went) = (mass(w), gone(w, "kg"));
    let lost = (before - left - went).abs();
    if lost.is_nan() || lost > 1e-9 * before {
        out.push(format!(
            "{before} kg became {left} kg here and {went} kg outside"
        ));
    }
    out
}

const SHIPPED: [(&str, i64); 5] = [
    ("camp_fire", 600_000),
    ("charge", 10_000),
    ("dam", 60_000),
    ("stone", 5_000),
    ("breaker", 1_000),
];

fn all_run(book: Value) -> Vec<String> {
    within("the shipped things", 180, move || {
        let c = checked(&book, &shipped("things.json"));
        assert_eq!(
            c.things.len(),
            SHIPPED.len(),
            "a new thing needs its row here"
        );
        let mut out = Vec::new();
        for (name, until) in SHIPPED {
            let mut w = placed(&c, name);
            let before = mass(&w);
            for part in 1..=4 {
                w.run_to(until * part / 4).unwrap();
                out.extend(
                    faults(&w, before)
                        .into_iter()
                        .map(|f| format!("{name}: {f}")),
                );
            }
        }
        out
    })
}

#[test]
fn the_shipped_things_make_no_mass_and_no_energy() {
    none("on Earth", &all_run(shipped("book.json")));
}

/// Light and heavy worlds, thin and thick air, none at all.
#[test]
fn the_shipped_things_close_their_books_on_other_planets() {
    for (g, p, rho) in [
        ("1.62", "0", "0"),
        ("3.7", "600", "0.02"),
        ("24", "2e6", "20"),
    ] {
        let mut book = shipped("book.json");
        book["world"]["g"] = json!(format!("{g} m s^-2"));
        book["world"]["p_air"] = json!(format!("{p} Pa"));
        book["world"]["rho_air"] = json!(format!("{rho} kg m^-3"));
        none(&format!("g {g}, {p} Pa"), &all_run(book));
    }
}

/// A fire takes wood and oxygen, and its heat is not more than the wood had.
#[test]
fn a_fire_burns_its_wood() {
    let c = checked(&shipped("book.json"), &shipped("things.json"));
    let mut w = placed(&c, "camp_fire");
    let wood = |w: &World| w.get("x.bed", "kg.dry_wood").unwrap().unwrap().value;
    let mut last = wood(&w);
    let start = last;
    for minute in 1..=20 {
        w.run_to(minute * 60_000).unwrap();
        let now = wood(&w);
        assert!(
            now >= 0.0 && now <= last,
            "minute {minute}: {last} -> {now} kg"
        );
        last = now;
    }
    assert!(last < start, "it burns and all {start} kg are left");
    assert!(gone(&w, "J").is_finite());
}

/// Two bodies and the outside: the heat that one loses is what the others get.
#[test]
fn heat_goes_over_and_is_not_made() {
    let book = json!({
        "world": {"T_air": "288.15 K"},
        "words": {"lead": ["W K^-1", "heat that passes per degree"], "loose": ["s^-1", "share that trickles in a second"]},
        "kinds": {"ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [
            {"id": "leaks", "on": ["a", "b"], "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
            {"id": "trickles", "on": ["a", "b"], "do": [{"move": "l.loose*a.kg.ore", "of": "ore", "from": "a", "to": "b"}]}
        ]
    });
    let link = |a: &str, b: &str| json!({"a": a, "b": b, "par": {"lead": "5 W K^-1", "loose": "0.0001 s^-1"}});
    let things = json!({"x": {
        "nodes": {
            "hot": {"stuff": {"ore": "2 kg"}, "T": "900 K"},
            "cold": {"stuff": {"ore": "1 kg"}, "T": "290 K"},
            "yard": {"outside": true, "stuff": {"ore": "1e6 kg"}}
        },
        "links": [link("hot", "cold"), link("cold", "yard")]
    }});
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = placed(&c, "x");
    let heat = |w: &World| -> f64 {
        ["x.hot", "x.cold"]
            .iter()
            .map(|n| w.get(n, "heat").unwrap().unwrap().value)
            .sum()
    };
    let (kg, joules) = (mass(&w), heat(&w));
    for hour in 1..=3 {
        w.run_to(hour * 3_600_000).unwrap();
        none("two bodies", &faults(&w, kg));
        let seen = w.look(w.now_ms()).unwrap();
        let (left, went) = (heat(&seen), gone(&seen, "J"));
        assert!(
            (joules - left - went).abs() < 1e-6 * joules,
            "{joules} J: {left} here, {went} outside"
        );
        assert!(went > 0.0);
    }
}

/// One run, a run in odd slices and one through a save end in the same bits.
#[test]
fn slices_and_saves_change_no_bit() {
    let c = checked(&shipped("book.json"), &shipped("things.json"));
    let until = 300_000;
    let mut whole = placed(&c, "camp_fire");
    whole.run_to(until).unwrap();
    let mut sliced = placed(&c, "camp_fire");
    for at in [1, 777, 12_345, 12_346, 100_001, 222_222] {
        sliced.run_to(at).unwrap();
        let text = sliced.save().unwrap();
        sliced = World::load(Arc::new(c.book.clone().unwrap()), &text).unwrap();
    }
    sliced.run_to(until).unwrap();
    assert_eq!(whole.save().unwrap(), sliced.save().unwrap());
}
