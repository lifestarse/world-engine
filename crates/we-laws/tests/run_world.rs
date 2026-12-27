//! The front door of a running world: run, look, give, set, get, wakes, why and the books.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use we_laws::run::{Why, World, MAX_MS};
use we_laws::thing::Thing;
use we_laws::{check, Book, Quantity, Sources};

const HOUR: i64 = 3_600_000;

fn book_json() -> Value {
    json!({
        "world": {"T_air": "288.15 K"},
        "fields": ["height"],
        "words": {
            "lead": ["W K^-1", "heat that passes per degree"],
            "gate": ["1", "1: open"],
            "loose": ["s^-1", "share that trickles in a second"],
            "limit": ["K", "temperature at which the spring goes"],
            "held": ["J", "energy in the spring"],
            "struck": ["1", "how often the bell was struck"],
            "worth": ["coin s^-1", "coins paid in a second"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "sand": {"of": {"sand": 1}, "h": "-3e5 J kg^-1", "c_p": "800 J kg^-1 K^-1"},
            "money": {"unit": "coin", "of": {"coin": 1}}
        },
        "laws": [
            {"id": "leaks", "on": ["a", "b"],
             "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]},
            {"id": "trickles", "on": ["a", "b"], "when": "l.gate>0.5",
             "do": [{"move": "l.loose*a.kg.sand", "of": "sand", "from": "a", "to": "b"}]},
            {"id": "goes", "on": ["a"], "event": true, "when": "a.T>a.limit and a.held>0*a.held",
             "do": [{"energy": "a.held", "from": "a.held", "to": "a"}]},
            {"id": "strikes", "on": ["a"], "every": "60 s",
             "do": [{"state": "a.struck", "by": "1"}]},
            {"id": "pays", "on": ["a", "b"], "when": "a.kg.money>1e-6 coin",
             "do": [{"move": "l.worth*a.kg.money/(a.kg.money+1 coin)", "of": "money", "from": "a", "to": "b"}]}
        ]
    })
}

fn checked(book: &Value, thing: &Value) -> (Arc<Book>, Thing) {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({"x": thing}).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (Arc::new(c.book.unwrap()), c.things["x"].clone())
}

/// A hot bed that leaks into a cold tray and, through the tray, to the outside; a gate for sand, a spring, a bell.
fn bench() -> Value {
    json!({
        "nodes": {
            "bed": {"stuff": {"ore": "2 kg", "sand": "3 kg"}, "T": "500 K", "energy": {"held": "2e5 J"},
                    "par": {"limit": "520 K"}},
            "tray": {"stuff": {"ore": "1 kg"}, "T": "290 K",
                     "state": {"struck": {"value": 0, "min": 0, "max": 1000}}},
            "yard": {"outside": true, "stuff": {"ore": "1e6 kg"}}
        },
        "links": [
            {"a": "bed", "b": "tray", "par": {"lead": "5 W K^-1", "loose": "0.002 s^-1"},
             "state": {"gate": {"value": 0, "min": 0, "max": 1}}},
            {"a": "tray", "b": "yard", "par": {"lead": "2 W K^-1"}}
        ]
    })
}

fn world() -> World {
    let (book, thing) = checked(&book_json(), &bench());
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w
}

fn q(w: &World, text: &str) -> Quantity {
    Quantity::parse(&w.book().units, text).unwrap()
}

fn value(w: &World, node: &str, word: &str) -> f64 {
    w.get(node, word).unwrap().unwrap().value
}

/// Whole numbers that look random, always the same.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as i64
    }
}

/// The same inputs at the same instants, with whatever else is done in between.
fn story(mut between: impl FnMut(&mut World, i64)) -> World {
    let mut w = world();
    between(&mut w, 100_000);
    w.run_to(100_000).unwrap();
    let open = q(&w, "1");
    w.set("x#0", "gate", &open).unwrap();
    between(&mut w, 900_001);
    w.run_to(900_001).unwrap();
    let heat = q(&w, "4e5 J");
    w.give("x.bed", "H", &heat).unwrap();
    between(&mut w, 2 * HOUR);
    w.run_to(2 * HOUR).unwrap();
    w
}

#[test]
fn slices_and_looks_change_no_bit() {
    let whole = story(|_, _| {});
    let mut dice = Dice(7);
    let sliced = story(|w, until| {
        let from = w.now_ms();
        let mut cuts: Vec<i64> = (0..100).map(|_| from + dice.below(until - from)).collect();
        cuts.sort_unstable();
        for (i, cut) in cuts.into_iter().enumerate() {
            w.run_to(cut).unwrap();
            if i % 10 == 0 {
                w.look(cut + 5).unwrap();
                w.get("x.bed", "T").unwrap();
            }
        }
    });
    assert_eq!(whole.save().unwrap(), sliced.save().unwrap());
    assert_eq!(whole.events(), sliced.events());
    assert!(whole.events().len() > 100, "{}", whole.events().len());
}

#[test]
fn a_look_changes_nothing_here() {
    let mut w = world();
    w.run_to(12_345).unwrap();
    let (text, work) = (w.save().unwrap(), w.work());
    let later = w.look(HOUR).unwrap();
    assert_eq!(later.now_ms(), HOUR);
    assert!(value(&later, "x.bed", "T") < value(&w, "x.bed", "T"));
    assert_eq!((w.save().unwrap(), w.work()), (text, work));
    assert!(w.look(12_344).is_err());
}

#[test]
fn the_books_close_and_the_account_tells_what_went_out() {
    let mut w = world();
    let heat = |w: &World| {
        value(w, "x.bed", "heat") + value(w, "x.tray", "heat") + value(w, "x.bed", "held")
    };
    let before = heat(&w);
    w.run_to(HOUR).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
    let account = w.account();
    let names: Vec<&str> = account.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["x.yard.H"]);
    assert_eq!(account[0].unit, "J");
    let lost = before - heat(&w);
    assert!(lost > 0.0);
    assert!((account[0].amount - lost).abs() < 1e-6 * lost, "{lost}");
}

#[test]
fn what_is_given_and_taken_back_leaves_no_grain() {
    let mut w = world();
    let start = value(&w, "x.bed", "T");
    for (store, some, back) in [
        ("H", "12345.678 J", "-12345.678 J"),
        ("held", "0.1 J", "-0.1 J"),
        ("sand", "0.7 kg", "-0.7 kg"),
    ] {
        let (some, back) = (q(&w, some), q(&w, back));
        w.give("x.bed", store, &some).unwrap();
        assert!(w.books().unwrap().is_zero(), "{store}");
        w.check_kept().unwrap();
        assert!(
            w.account().iter().any(|r| r.name.contains("given/hand")),
            "{store}"
        );
        w.give("x.bed", store, &back).unwrap();
        assert!(w.books().unwrap().is_zero(), "{store}");
    }
    assert!((value(&w, "x.bed", "T") - start).abs() < 1e-9);
    assert_eq!(value(&w, "x.bed", "held"), 2e5);
}

#[test]
fn a_kind_that_was_not_there_can_be_given_and_wakes_its_laws() {
    let mut thing = bench();
    thing["links"][0]["par"]["worth"] = json!("0.5 coin s^-1");
    let (book, thing) = checked(&book_json(), &thing);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w.run_to(5_000).unwrap();
    assert!(!w.wakes("x").laws.contains("pays"));
    assert_eq!(value(&w, "x.bed", "kg.money"), 0.0);
    let coins = q(&w, "8 coin");
    w.give("x.bed", "money", &coins).unwrap();
    assert_eq!(value(&w, "x.bed", "kg.money"), 8.0);
    assert!(w.wakes("x").laws.contains("pays"));
    w.check_kept().unwrap();
    w.run_to(60_000).unwrap();
    w.check_kept().unwrap();
    let (gone, come) = (
        value(&w, "x.bed", "kg.money"),
        value(&w, "x.tray", "kg.money"),
    );
    assert!(
        come > 1.0 && (gone + come - 8.0).abs() < 1e-12,
        "{gone} {come}"
    );
    assert!(w.books().unwrap().is_zero());
    let row = w.account().into_iter().find(|r| r.unit == "coin").unwrap();
    assert_eq!(
        (row.name.as_str(), row.amount),
        ("~out.M.given/hand/money", -8.0)
    );
}

#[test]
fn a_wrong_input_is_refused_and_changes_nothing() {
    let mut w = world();
    w.run_to(1_500).unwrap();
    let text = w.save().unwrap();
    for (node, store, amount, says) in [
        ("x.bed", "held", "-3e5 J", "only 200000 is there"),
        ("x.bed", "sand", "-3.5 kg", "is there"),
        ("x.bed", "money", "-1 coin", "has no money"),
        (
            "x.bed",
            "H",
            "-1e9 J",
            "more heat is asked for than is there",
        ),
        ("x.bed", "H", "5 kg", "has unit kg"),
        ("x.bed", "sand", "5 J", "needs kg"),
        ("x.bed", "nothing", "5 J", "there is H, held"),
        ("x.tray", "struck", "1", "is a state"),
        ("x.shelf", "H", "5 J", "there is x.bed, x.tray, x.yard"),
        ("x.bed", "ore", "1e300 kg", "ledger"),
    ] {
        let amount = q(&w, amount);
        let e = w.give(node, store, &amount).unwrap_err().to_string();
        assert!(e.contains(says), "{node} {store}: {e}");
        assert_eq!(w.save().unwrap(), text, "{node} {store}");
        w.check_kept().unwrap();
    }
}

#[test]
fn a_state_is_set_within_its_limits() {
    let mut w = world();
    w.run_to(1_500).unwrap();
    let text = w.save().unwrap();
    for (place, state, to, says) in [
        ("x#0", "gate", "1.5", "outside its own range 0..1"),
        ("x#0", "gate", "1 kg", "has unit kg"),
        ("x#0", "door", "1", "there is gate"),
        ("x.bed", "held", "1 J", "there is nothing"),
        ("x.yard", "struck", "1", "is outside; nothing changes it"),
        ("x#9", "gate", "1", "x#0"),
    ] {
        let to = q(&w, to);
        let e = w.set(place, state, &to).unwrap_err().to_string();
        assert!(e.contains(says), "{place} {state}: {e}");
    }
    assert_eq!(w.save().unwrap(), text);

    let open = q(&w, "1");
    w.set("x#0", "gate", &open).unwrap();
    assert_eq!(value(&w, "x#0", "gate"), 1.0);
    w.run_to(HOUR).unwrap();
    assert!(value(&w, "x.tray", "kg.sand") > 1.0);
    assert!(w.books().unwrap().is_zero());
}

#[test]
fn a_value_at_the_ms_of_an_input_is_the_one_before_it() {
    let mut w = world();
    w.run_to(77_777).unwrap();
    let before = value(&w, "x.bed", "T");
    let heat = q(&w, "44000 J");
    w.give("x.bed", "H", &heat).unwrap();
    let after = value(&w, "x.bed", "T");
    // 2 kg of ore and 3 kg of sand: 4400 J/K.
    assert!((after - before - 10.0).abs() < 1e-6, "{before} {after}");
}

#[test]
fn an_event_happens_once_and_arms_itself_again() {
    let mut w = world();
    assert!(w.wakes("x").at_once.is_empty());
    let heat = q(&w, "2e5 J");
    w.give("x.bed", "H", &heat).unwrap();
    assert_eq!(w.wakes("x").at_once, BTreeSet::from(["goes".to_string()]));
    w.run_to(10).unwrap();
    let count = |w: &World| w.events().iter().filter(|e| e.law == "goes").count();
    assert_eq!((count(&w), value(&w, "x.bed", "held")), (1, 0.0));
    let e = w.events().iter().find(|e| e.law == "goes").unwrap();
    assert!(e.done && e.node == "x.bed" && e.key == "goes@x.bed");
    // Its condition ended with the store; filled again, it goes again.
    w.run_to(5_000).unwrap();
    let more = q(&w, "1000 J");
    w.give("x.bed", "held", &more).unwrap();
    w.run_to(10_000).unwrap();
    assert_eq!(count(&w), 2);
    assert!(w.books().unwrap().is_zero());
}

#[test]
fn a_thing_says_what_it_wakes() {
    let wakes = world().wakes("x");
    let laws: Vec<&str> = wakes.laws.iter().map(String::as_str).collect();
    assert_eq!(laws, ["goes", "leaks", "strikes", "trickles"]);
    assert!(wakes.at_once.is_empty());
    assert!(world().wakes("y").laws.is_empty());
}

#[test]
fn a_law_says_why_it_rests() {
    let w = world();
    let all = w.why("x", "goes").unwrap();
    assert_eq!(all.len(), 2, "{all:?}");
    let when = "a.T>a.limit and a.held>0*a.held";
    assert_eq!(
        all[0],
        Why::Acts {
            key: "goes@x.bed".into(),
            now: false,
            text: when.into(),
            because: None,
        }
    );
    let Why::Sleeps {
        key,
        lacks,
        because,
    } = &all[1]
    else {
        panic!("{all:?}");
    };
    assert_eq!((key.as_str(), because), ("goes@x.tray", &None));
    assert_eq!(lacks, &["a.held", "a.limit"]);

    let all = w.why("x", "leaks").unwrap();
    assert!(all
        .iter()
        .all(|w| matches!(w, Why::Acts { now: true, text, .. } if text.is_empty())));
    assert_eq!(all.len(), 2);
}

#[test]
fn an_unknown_name_is_answered_with_what_there_is() {
    let w = world();
    let get = |node: &str, word: &str| w.get(node, word).unwrap_err().to_string();
    assert!(get("x.shelf", "T").contains("x.bed, x.tray, x.yard, x#0"));
    let e = get("x.bed", "colour");
    assert!(e.starts_with("x.bed: has no \"colour\""), "{e}");
    for there in ["T", "kg.ore", "kg.sand", "held", "limit"] {
        assert!(e.contains(there), "{e}");
    }
    assert!(get("x.bed", "kg.gold").contains("kg.ore"));
    assert!(get("x#0", "far_off").contains("gate"));
    assert!(w
        .why("y", "goes")
        .unwrap_err()
        .to_string()
        .contains("there is x"));
    assert!(w
        .why("x", "went")
        .unwrap_err()
        .to_string()
        .contains("leaks"));
    assert!(w.words("x.shelf").is_err());
}

#[test]
fn words_are_read_with_their_units() {
    let mut w = world();
    w.run_to(1_000).unwrap();
    let words = |node: &str| w.words(node).unwrap();
    assert_eq!(words("x.bed"), ["T", "kg.ore", "kg.sand", "held"]);
    assert_eq!(words("x#0"), ["gate"]);
    assert!(words("x.yard").is_empty());
    let shown = |node: &str, word: &str| {
        let q = w.get(node, word).unwrap().unwrap();
        (q.value, w.book().units.show(&q.dim))
    };
    assert_eq!(shown("x.bed", "m"), (5.0, "kg".to_string()));
    assert_eq!(shown("x.bed", "limit"), (520.0, "K".to_string()));
    assert_eq!(shown("x.bed", "age"), (1.0, "s".to_string()));
    assert_eq!(shown("x.bed", "height").0, 0.0);
    assert!((shown("x.yard", "T").0 - 288.15).abs() < 1e-9);
}

#[test]
fn something_empty_has_no_temperature() {
    let thing = json!({"nodes": {"n": {"energy": {"held": "1 J"}}}});
    let (book, thing) = checked(&book_json(), &thing);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    assert_eq!(w.get("x.n", "T").unwrap(), None);
    assert_eq!(w.words("x.n").unwrap(), ["held"]);
}

#[test]
fn a_thing_can_be_placed_while_the_world_runs() {
    let mut w = world();
    w.run_to(100_500).unwrap();
    let (_, second) = checked(
        &book_json(),
        &json!({
            "nodes": {"lid": {"stuff": {"ore": "4 kg"}, "T": "400 K"}},
            "links": [{"a": "lid", "b": "z.tray", "par": {"lead": "3 W K^-1"}}]
        }),
    );
    let text = w.save().unwrap();
    // Its link ends at a thing that is not there.
    let e = w.place("y", &second).unwrap_err().to_string();
    assert!(e.contains("z.tray"), "{e}");
    assert_eq!(w.save().unwrap(), text);
    w.check_kept().unwrap();

    let mut other = second.clone();
    other.links[0].b = "x.tray".into();
    w.place("y", &other).unwrap();
    w.check_kept().unwrap();
    assert_eq!(value(&w, "y.lid", "age"), 0.0);
    assert!(w.books().unwrap().is_zero());
    let struck = value(&w, "x.tray", "struck");
    w.run_to(HOUR).unwrap();
    assert!(value(&w, "y.lid", "T") < 400.0);
    assert!(value(&w, "x.tray", "struck") > struck);
    assert!(w.books().unwrap().is_zero());
    w.check_kept().unwrap();

    let text = w.save().unwrap();
    assert!(w.place("x", &other).is_err());
    assert_eq!(w.save().unwrap(), text);
}

#[test]
fn islands_do_not_feel_each_other() {
    let (book, thing) = checked(&book_json(), &bench());
    let mut one = World::new(Arc::clone(&book), World::TOLERANCE).unwrap();
    one.place("x", &thing).unwrap();
    let mut two = World::new(book, World::TOLERANCE).unwrap();
    two.place("x", &thing).unwrap();
    two.place("y", &thing).unwrap();
    one.run_to(333_333).unwrap();
    two.run_to(333_333).unwrap();
    let heat = q(&two, "1e5 J");
    two.give("y.bed", "H", &heat).unwrap();
    two.check_kept().unwrap();
    one.run_to(HOUR).unwrap();
    two.run_to(HOUR).unwrap();
    for word in ["T", "kg.sand", "held"] {
        let (a, b) = (value(&one, "x.bed", word), value(&two, "x.bed", word));
        assert_eq!(a.to_bits(), b.to_bits(), "{word}");
    }
    assert_ne!(value(&two, "x.bed", "T"), value(&two, "y.bed", "T"));
    let times: Vec<i64> = two.events().iter().map(|e| e.at_ms).collect();
    assert!(times.windows(2).all(|t| t[0] <= t[1]), "{times:?}");
}

#[test]
fn time_only_goes_on_and_not_for_ever() {
    let mut w = world();
    w.run_to(500).unwrap();
    assert!(w.run_to(499).unwrap_err().to_string().contains("499"));
    assert!(w.run_to(MAX_MS + 1).is_err());
    assert_eq!(w.now_ms(), 500);
    for tol in [0.0, -1.0, 1.5, f64::NAN] {
        assert!(
            World::new(Arc::new(w.book().clone()), tol).is_err(),
            "{tol}"
        );
    }
}

/// What moves along x and is slowed by rubbing, which warms it; sand that trickles out of it; a wheel that turns.
fn moving_book() -> Value {
    json!({
        "world": {"T_air": "288.15 K"},
        "motions": {
            "x": {"speed": "vx", "inertia": "m"},
            "turned": {"speed": "spin", "inertia": "I"}
        },
        "words": {
            "x": ["m", "place along x"],
            "vx": ["m s^-1", "speed along x"],
            "turned": ["1", "angle"],
            "spin": ["s^-1", "speed of turning"],
            "I": ["kg m^2", "what resists a turn"],
            "heft": ["kg", "another inertia"],
            "rub": ["kg s^-1", "force of rubbing per speed"],
            "loose": ["s^-1", "share that trickles in a second"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "sand": {"of": {"sand": 1}, "h": "-3e5 J kg^-1", "c_p": "800 J kg^-1 K^-1"}
        },
        "laws": [
            {"id": "rubs", "on": ["a"], "do": [{"push": "-a.rub*a.vx", "along": "x", "to": "a"}]},
            {"id": "trickles", "on": ["a", "b"],
             "do": [{"move": "l.loose*a.kg.sand", "of": "sand", "from": "a", "to": "b"}]}
        ]
    })
}

fn moving_things() -> Value {
    json!({
        "nodes": {
            "sled": {"stuff": {"ore": "10 kg", "sand": "4 kg"}, "T": "300 K",
                     "state": {"vx": "5 m s^-1"}, "par": {"x": "2 m", "rub": "0.5 kg s^-1"}},
            "tray": {"stuff": {"ore": "1 kg"}, "T": "300 K"},
            "wheel": {"state": {"spin": "3 s^-1", "I": "2 kg m^2"}},
            "frame": {"state": {"vx": "0 m s^-1"}}
        },
        "links": [{"a": "sled", "b": "tray", "par": {"loose": "0.01 s^-1"}}]
    })
}

fn moving() -> World {
    let (book, thing) = checked(&moving_book(), &moving_things());
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w
}

/// What the hand gave in joules; below 0, as it came out of the outside.
fn by_hand(w: &World) -> f64 {
    let account = w.account();
    let row = account.iter().find(|r| r.name == "~out.E.given/hand");
    row.map_or(0.0, |r| r.amount)
}

#[test]
fn a_hand_on_a_speed_or_an_inertia_pays_for_the_motion() {
    let mut w = moving();
    w.run_to(10_001).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
    assert_eq!(by_hand(&w), 0.0);
    // 0.5 I spin^2: 9 J, then 25 J, then 50 J. A place costs nothing.
    for (word, to, paid) in [
        ("spin", "5 s^-1", -16.0),
        ("I", "4 kg m^2", -41.0),
        ("turned", "100", -41.0),
        ("spin", "0 s^-1", 9.0),
    ] {
        let to = q(&w, to);
        w.set("x.wheel", word, &to).unwrap();
        assert_eq!(value(&w, "x.wheel", word), to.value);
        assert_eq!(by_hand(&w), paid, "{word}");
        assert!(w.books().unwrap().is_zero(), "{word}");
    }
    w.run_to(60_000).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
}

#[test]
fn given_mass_comes_with_the_speed_of_its_node() {
    let mut w = moving();
    w.run_to(10_001).unwrap();
    let (v, t) = (value(&w, "x.sled", "vx"), value(&w, "x.sled", "T"));
    assert!(v > 0.0 && v < 5.0, "{v}");
    let (some, back) = (q(&w, "3 kg"), q(&w, "-3 kg"));
    w.give("x.sled", "ore", &some).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
    assert_eq!(value(&w, "x.sled", "vx").to_bits(), v.to_bits());
    let want = 3.0 * 1000.0 * (t - 298.15) + 0.5 * 3.0 * v * v;
    assert!((by_hand(&w) + want).abs() < 1e-6, "{} {want}", by_hand(&w));
    w.give("x.sled", "ore", &back).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
    assert_eq!(value(&w, "x.sled", "vx").to_bits(), v.to_bits());
    assert!(by_hand(&w).abs() < 1e-6, "{}", by_hand(&w));
    w.run_to(60_000).unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
}

#[test]
fn nothing_cannot_have_a_speed() {
    let mut w = moving();
    w.run_to(1_500).unwrap();
    let (rest, go) = (q(&w, "0 m s^-1"), q(&w, "2 m s^-1"));
    let (some, back) = (q(&w, "2 kg"), q(&w, "-2 kg"));
    let text = w.save().unwrap();
    for (node, word, to, says) in [
        ("x.frame", "vx", "2 m s^-1", "x.frame: without any mass"),
        ("x.wheel", "I", "0 kg m^2", "x.wheel: its inertia I is 0"),
        ("x.wheel", "I", "-1 kg m^2", "x.wheel: its inertia I is -1"),
    ] {
        let to = q(&w, to);
        let e = w.set(node, word, &to).unwrap_err().to_string();
        assert!(e.starts_with(says), "{e}");
        assert_eq!(w.save().unwrap(), text, "{node} {word}");
    }

    w.give("x.frame", "ore", &some).unwrap();
    w.check_kept().unwrap();
    w.set("x.frame", "vx", &go).unwrap();
    w.check_kept().unwrap();
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
    let text = w.save().unwrap();
    // The last mass does not go while it moves, and no energy is left behind in silence.
    let e = w.give("x.frame", "ore", &back).unwrap_err().to_string();
    assert!(e.contains("without any mass"), "{e}");
    assert_eq!(w.save().unwrap(), text);
    w.set("x.frame", "vx", &rest).unwrap();
    w.give("x.frame", "ore", &back).unwrap();
    assert_eq!(value(&w, "x.frame", "kg.ore"), 0.0);
    assert!(w.books().unwrap().is_zero(), "{:?}", w.books());
}

#[test]
fn a_place_that_moves_has_no_limits() {
    for (key, limit) in [("min", "0 m"), ("max", "9 m")] {
        let mut place = json!({"value": "5 m"});
        place[key] = json!(limit);
        let thing =
            |state: Value| json!({"nodes": {"n": {"stuff": {"ore": "1 kg"}, "state": state}}});
        let moves = thing(json!({"x": place.clone(), "vx": "0 m s^-1"}));
        let (book, moves) = checked(&moving_book(), &moves);
        let mut w = World::new(book, World::TOLERANCE).unwrap();
        let before = w.save().unwrap();
        let e = w.place("x", &moves).unwrap_err().to_string();
        let says = "its place x moves with the speed vx, so it can have no min or max";
        assert!(e.contains(says), "{e}");
        assert_eq!(w.save().unwrap(), before);
        // Without a speed it is a state like any other and may have limits.
        let (_, stands) = checked(&moving_book(), &thing(json!({"x": place})));
        w.place("x", &stands).unwrap();
    }
}

#[test]
fn slices_and_looks_change_no_bit_of_a_motion() {
    let story = |cuts: &[i64]| {
        let mut w = moving();
        for part in [0..20_000, 20_000..60_000] {
            for cut in cuts.iter().filter(|c| part.contains(*c)) {
                w.run_to(*cut).unwrap();
                w.look(cut + 77).unwrap();
                w.get("x.sled", "x").unwrap();
            }
            w.run_to(part.end).unwrap();
            let faster = q(&w, "6 m s^-1");
            w.set("x.sled", "vx", &faster).unwrap();
        }
        w.run_to(100_000).unwrap();
        w
    };
    let whole = story(&[]);
    let mut dice = Dice(11);
    let mut cuts: Vec<i64> = (0..60).map(|_| dice.below(60_000)).collect();
    cuts.sort_unstable();
    assert_eq!(whole.save().unwrap(), story(&cuts).save().unwrap());
    assert!(whole.books().unwrap().is_zero(), "{:?}", whole.books());
    let (x, v) = (value(&whole, "x.sled", "x"), value(&whole, "x.sled", "vx"));
    assert!(v > 0.0 && v < 6.0, "{v}");
    assert!(x > 2.0 && x < 2.0 + 6.0 * 100.0, "{x}");
}

#[test]
fn place_speed_and_mass_are_read_at_any_look() {
    let w = moving();
    let mut before = 2.0;
    for at in [1, 500, 7_777, 30_000] {
        let seen = w.look(at).unwrap();
        let x = value(&seen, "x.sled", "x");
        assert!(x > before, "{at}: {x}");
        before = x;
        assert!(value(&seen, "x.sled", "vx") < 5.0);
        assert!(value(&seen, "x.sled", "m") < 14.0);
        // Nothing slows the wheel.
        assert_eq!(value(&seen, "x.wheel", "spin"), 3.0);
        let turned = 3.0 * at as f64 / 1000.0;
        assert!((value(&seen, "x.wheel", "turned") - turned).abs() < 1e-9);
    }
    let words = w.words("x.sled").unwrap();
    assert_eq!(words, ["T", "kg.ore", "kg.sand", "vx", "x"]);
}

#[test]
fn that_a_speed_changes_a_place_is_no_law_of_the_book() {
    let w = moving();
    let wakes = w.wakes("x");
    let laws: Vec<&str> = wakes.laws.iter().map(String::as_str).collect();
    assert_eq!(laws, ["rubs", "trickles"]);
    assert!(wakes.at_once.is_empty());
    let all = w.why("x", "rubs").unwrap();
    // It acts on the sled; the three others lack a word.
    let acts = |w: &&Why| matches!(w, Why::Acts { .. });
    assert_eq!((all.len(), all.iter().filter(acts).count()), (4, 1));
    let e = w.why("x", "~moves").unwrap_err().to_string();
    assert_eq!(e, "no law \"~moves\"; there is rubs, trickles");
}
