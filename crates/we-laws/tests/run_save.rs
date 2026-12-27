//! A running world as text and back.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::sync::Arc;
use we_laws::run::World;
use we_laws::thing::Thing;
use we_laws::{check, Book, LawsError, Quantity, Sources};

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

/// A world in the middle of its life, with an open gate, something given and an event behind it.
fn lived() -> World {
    let mut w = world();
    let (open, heat) = (q(&w, "1"), q(&w, "2e5 J"));
    w.run_to(10_001).unwrap();
    w.set("x#0", "gate", &open).unwrap();
    w.give("x.bed", "H", &heat).unwrap();
    w.run_to(200_003).unwrap();
    w
}

fn reopened(w: &World) -> World {
    World::load(Arc::new(w.book().clone()), &w.save().unwrap()).unwrap()
}

#[test]
fn equal_worlds_give_equal_bytes() {
    let (a, b) = (lived(), lived());
    let text = a.save().unwrap();
    assert_eq!(text, b.save().unwrap());
    let c = reopened(&a);
    assert_eq!(text, c.save().unwrap());
    assert_eq!(c.now_ms(), a.now_ms());
    assert!(!c.book_changed());
    assert!(c.events().is_empty());
    assert!(c.books().unwrap().is_zero());
    assert_eq!(c.account(), a.account());
}

#[test]
fn the_order_of_rows_leaves_no_trace() {
    let mut turned = book_json();
    turned["laws"].as_array_mut().unwrap().reverse();
    let (book, thing) = checked(&turned, &bench());
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w.run_to(HOUR).unwrap();
    let mut same = world();
    same.run_to(HOUR).unwrap();
    assert_eq!(w.save().unwrap(), same.save().unwrap());
}

#[test]
fn opening_at_any_instant_changes_no_bit() {
    let mut whole = lived();
    let mut often = lived();
    whole.run_to(2 * HOUR).unwrap();
    for i in 1..=12 {
        often.run_to(200_003 + i * 511_111).unwrap();
        often = reopened(&often);
    }
    often.run_to(2 * HOUR).unwrap();
    assert_eq!(whole.save().unwrap(), often.save().unwrap());
}

#[test]
fn an_input_after_opening_is_the_same_input() {
    let mut a = lived();
    let mut b = reopened(&a);
    for w in [&mut a, &mut b] {
        let sand = q(w, "0.25 kg");
        w.give("x.tray", "sand", &sand).unwrap();
        w.run_to(HOUR).unwrap();
    }
    assert_eq!(a.save().unwrap(), b.save().unwrap());
}

#[test]
fn a_book_that_has_grown_acts_from_now_on() {
    let w = lived();
    let mut more = book_json();
    more["kinds"]["glass"] = json!({"of": {"glass": 1}});
    more["words"]["cools"] = json!(["W", "heat that is taken away"]);
    more["laws"].as_array_mut().unwrap().push(json!({
        "id": "warmed", "on": ["a"], "outside": "a flame below it", "num": {"k": "1 W K^-1"},
        "when": "a.struck<1e6", "do": [{"energy": "k*a.T", "from": "w", "to": "a"}]
    }));
    let (book, _) = checked(&more, &bench());
    let mut new = World::load(Arc::clone(&book), &w.save().unwrap()).unwrap();
    assert!(new.book_changed());
    assert!(new.books().unwrap().is_zero());
    assert_eq!(new.now_ms(), w.now_ms());
    assert!(new.wakes("x").laws.contains("warmed"));
    let there = |w: &World| w.get("x.bed", "T").unwrap().unwrap().value;
    // The old laws brought it to now.
    assert!((there(&new) - there(&w)).abs() < 1e-9);
    assert!(new
        .account()
        .iter()
        .all(|r| r.name != "~out.E.given/warmed"));

    new.run_to(HOUR).unwrap();
    assert!(new.books().unwrap().is_zero());
    let given = new.account();
    let given = given
        .iter()
        .find(|r| r.name == "~out.E.given/warmed")
        .unwrap();
    assert!(given.amount < 0.0);
    // Saved again, it belongs to the new book.
    let text = new.save().unwrap();
    assert!(!World::load(book, &text).unwrap().book_changed());
}

#[test]
fn a_new_row_may_join_what_was_stepped_apart() {
    let apart = json!({
        "nodes": {
            "a": {"stuff": {"ore": "1 kg"}, "T": "500 K", "state": {"struck": 0}},
            "b": {"stuff": {"ore": "1 kg"}, "T": "300 K"}
        },
        "links": [{"a": "a", "b": "b", "par": {"gate": "0.25"}}]
    });
    let (book, thing) = checked(&book_json(), &apart);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    // One stands at its last date, the other somewhere on its own way.
    w.run_to(100_007).unwrap();
    let mut more = book_json();
    more["laws"].as_array_mut().unwrap().push(json!({
        "id": "joins", "on": ["a", "b"], "num": {"k": "1 W K^-1"},
        "do": [{"energy": "l.gate*k*(a.T-b.T)", "from": "a", "to": "b"}]
    }));
    let (book, _) = checked(&more, &apart);
    let mut w = World::load(book, &w.save().unwrap()).unwrap();
    let read = |w: &World, n: &str| w.get(n, "T").unwrap().unwrap().value;
    assert!((read(&w, "x.a") - 500.0).abs() < 1e-9);
    w.run_to(HOUR).unwrap();
    assert!(read(&w, "x.a") < 450.0 && read(&w, "x.b") > 350.0);
    assert!(w.books().unwrap().is_zero());
}

fn refused(book: &Arc<Book>, text: &str, says: &str) {
    match World::load(Arc::clone(book), text) {
        Err(LawsError::Save(why)) => assert!(why.contains(says), "{says}: {why}"),
        Err(other) => panic!("{says}: {other}"),
        Ok(_) => panic!("{says}: it was opened"),
    }
}

#[test]
fn a_book_that_does_not_fit_is_refused_by_name() {
    let text = lived().save().unwrap();
    let small = json!({"nodes": {"n": {"stuff": {"ore": "1 kg"}}}});
    let with = |change: &dyn Fn(&mut Value)| {
        let mut b = book_json();
        change(&mut b);
        checked(&b, &small).0
    };
    let drop_law = |b: &mut Value, id: &str| {
        b["laws"].as_array_mut().unwrap().retain(|l| l["id"] != id);
    };

    let book = with(&|b| {
        drop_law(b, "trickles");
        b["kinds"].as_object_mut().unwrap().remove("sand");
    });
    refused(&book, &text, "the kind sand");
    let book = with(&|b| b["kinds"]["sand"]["h"] = json!("0 J kg^-1"));
    refused(&book, &text, "h of one unit of the kind sand");
    let book = with(&|b| {
        drop_law(b, "goes");
        b["words"].as_object_mut().unwrap().remove("limit");
    });
    refused(&book, &text, "limit");
    let book = with(&|b| {
        drop_law(b, "goes");
        b["words"]["limit"] = json!(["m", "something else"]);
    });
    refused(&book, &text, "the word limit was in K, the book says m");
}

#[test]
fn a_kind_counted_otherwise_is_refused() {
    let money = json!({"nodes": {"n": {"stuff": {"money": "3 coin"}}}});
    let (book, thing) = checked(&book_json(), &money);
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    let mut other = book_json();
    other["laws"]
        .as_array_mut()
        .unwrap()
        .retain(|l| l["id"] != "pays");
    other["kinds"]["money"] = json!({"unit": "bit", "of": {"coin": 1}});
    let small = json!({"nodes": {"n": {"stuff": {"ore": "1 kg"}}}});
    let (book, _) = checked(&other, &small);
    let says = "the kind money was counted in coin, the book says bit";
    refused(&book, &w.save().unwrap(), says);
}

#[test]
fn a_broken_text_is_refused_and_never_a_panic() {
    let w = lived();
    let book = Arc::new(w.book().clone());
    let text = w.save().unwrap();
    let good: Value = serde_json::from_str(&text).unwrap();
    let broken = |says: &str, change: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        change(&mut v);
        refused(&book, &v.to_string(), says);
    };

    // The forms before this one, and one that nobody knows.
    for old in [2, 3] {
        let says = format!("its format is {old}, this build reads 4");
        broken(&says, &|v| v["format"] = json!(old));
    }
    broken("its format is 5", &|v| v["format"] = json!(5));
    for key in ["signals", "carriers"] {
        broken(&format!("missing {key}"), &|v| {
            v.as_object_mut().unwrap().remove(key);
        });
    }
    broken("missing gets", &|v| {
        v["nodes"]["x.bed"].as_object_mut().unwrap().remove("gets");
    });
    broken("whose units are not told", &|v| {
        v["nodes"]["x.bed"]["gets"] = json!(["smoke"]);
    });
    broken("it needs the carrier smoke", &|v| {
        v["carriers"]["smoke"] = json!({"sends": {}, "feels": {}, "reads": {}});
    });
    broken("missing air", &|v| {
        v["signals"].as_object_mut().unwrap().remove("air");
    });
    broken("missing motions", &|v| {
        v.as_object_mut().unwrap().remove("motions");
    });
    broken("colour", &|v| v["colour"] = json!(1));
    broken("colour", &|v| v["nodes"]["x.bed"]["colour"] = json!(1));
    broken("missing gaps", &|v| {
        v.as_object_mut().unwrap().remove("gaps");
    });
    broken("missing pace", &|v| {
        v["nodes"]["x.bed"].as_object_mut().unwrap().remove("pace");
    });
    broken("16 hex digits", &|v| v["tol"] = json!("0.1"));
    broken("16 hex digits", &|v| {
        v["stores"]["x.bed.H"]["value"] = json!("7ff0000000000000");
    });
    broken("now_ms must be a whole number", &|v| {
        v["now_ms"] = json!(-1)
    });
    broken("at_ms must be a whole number", &|v| {
        v["nodes"]["x.bed"]["pace"]["at_ms"] = json!(10 * HOUR);
    });
    broken("is no whole number of grains", &|v| {
        v["stores"]["x.bed.H"]["grains"] = json!("+5");
    });
    broken("is not that of its grains", &|v| {
        v["stores"]["x.bed.H"]["grains"] = json!("5");
    });
    broken("the store x.bed.H is missing", &|v| {
        v["stores"].as_object_mut().unwrap().remove("x.bed.H");
    });
    broken("a store of nothing that is there", &|v| {
        v["stores"]["x.shelf.H"] = v["stores"]["x.bed.H"].clone();
    });
    broken("link to unknown node x.shelf", &|v| {
        v["links"]["x#0"]["b"] = json!("x.shelf");
    });
    broken("whose unit is not told", &|v| {
        v["words"].as_object_mut().unwrap().remove("limit");
    });
    broken("no law has this key", &|v| {
        v["memory"]["nobody@x.bed"] = json!({"spent": true, "fired_ms": null});
    });
    broken("its books do not close", &|v| {
        v["placed"]["joules"] = json!("5");
    });
    broken("outside its own range", &|v| {
        v["stores"]["x#0.gate"]["value"] = json!("4000000000000000");
    });
    broken("stand apart", &|v| {
        v["nodes"]["x.bed"]["pace"]["step_ms"] = json!(77);
    });

    refused(&book, "", "its text");
    refused(&book, "[]", "format");
    refused(&book, &format!("{text} 1"), "its text");
    for share in 1..40 {
        let cut = text.len() * share / 40;
        refused(&book, text.get(..cut).unwrap_or(""), "");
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

#[test]
fn a_world_that_moves_comes_back_with_the_same_bits() {
    let mut whole = moving();
    let mut often = moving();
    whole.run_to(100_000).unwrap();
    for i in 1..=9 {
        often.run_to(i * 10_007).unwrap();
        often = reopened(&often);
    }
    often.run_to(100_000).unwrap();
    let text = whole.save().unwrap();
    assert_eq!(text, often.save().unwrap());
    assert!(often.books().unwrap().is_zero());

    let v: Value = serde_json::from_str(&text).unwrap();
    let motions = json!({
        "turned": {"speed": "spin", "inertia": "I"},
        "x": {"speed": "vx", "inertia": "m"}
    });
    assert_eq!(v["motions"], motions);
    // The place was a number of the thing; since it moves it is a state.
    let sled = &v["nodes"]["x.sled"];
    assert_eq!(sled["state"], json!(["vx", "x"]));
    assert!(sled["par"].get("x").is_none());
    assert_eq!(v["stores"]["x.sled.x"]["sort"], json!("state"));
}

#[test]
fn a_motion_that_the_book_lacks_for_the_save_is_not_in_it() {
    let v: Value = serde_json::from_str(&lived().save().unwrap()).unwrap();
    assert_eq!(v["motions"], json!({}));
}

#[test]
fn a_world_without_signals_says_so() {
    let v: Value = serde_json::from_str(&lived().save().unwrap()).unwrap();
    let none = json!({
        "next": 0, "air": [], "way": [], "heard": [], "got": [], "strides": {},
        "senders_before": [], "hearers_before": []
    });
    assert_eq!(v["signals"], none);
    assert_eq!(v["carriers"], json!({}));
    assert_eq!(v["nodes"]["x.bed"]["gets"], json!([]));
}

#[test]
fn a_book_that_moves_things_otherwise_is_refused() {
    let mut w = moving();
    w.run_to(20_003).unwrap();
    let text = w.save().unwrap();
    let small = json!({"nodes": {"n": {"stuff": {"ore": "1 kg"}}}});
    let mut more = moving_book();
    more["words"]["new"] = json!(["1", "a word that nobody uses"]);
    let (book, _) = checked(&more, &small);
    let grown = World::load(book, &text).unwrap();
    assert!(grown.book_changed() && grown.books().unwrap().is_zero());

    let mut heavy = moving_book();
    heavy["motions"]["x"]["inertia"] = json!("heft");
    let (heavy, _) = checked(&heavy, &small);
    let says = "move along x with the speed vx and the inertia m, by the book with the speed vx and the inertia heft";
    refused(&heavy, &text, says);

    let mut still = moving_book();
    still["motions"].as_object_mut().unwrap().remove("turned");
    let (still, _) = checked(&still, &small);
    let says = "move along turned with the speed spin and the inertia I, by the book not at all";
    refused(&still, &text, says);

    // What was only a state gets no energy of motion from a new book.
    let wheel = json!({"nodes": {"n": {"state": {"spin": "3 s^-1", "I": "2 kg m^2"}}}});
    let (_, wheel) = checked(&moving_book(), &wheel);
    let mut w = World::new(still, World::TOLERANCE).unwrap();
    w.place("x", &wheel).unwrap();
    let (book, _) = checked(&moving_book(), &small);
    let says = "move along turned not at all, by the book with the speed spin and the inertia I";
    refused(&book, &w.save().unwrap(), says);
}

#[test]
fn a_changed_motion_in_the_text_is_found() {
    let mut w = moving();
    w.run_to(20_003).unwrap();
    let book = Arc::new(w.book().clone());
    let good: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    let broken = |says: &str, change: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        change(&mut v);
        refused(&book, &v.to_string(), says);
    };
    // 4 instead of 3, and 4 kg m^2 instead of 2.
    broken("its books do not close", &|v| {
        v["stores"]["x.wheel.spin"]["value"] = json!("4010000000000000");
    });
    broken("its books do not close", &|v| {
        v["stores"]["x.wheel.I"]["value"] = json!("4010000000000000");
    });
    broken("its inertia I is 0", &|v| {
        v["stores"]["x.wheel.I"]["value"] = json!("0000000000000000");
    });
    // It stands above 2 m, so these limits themselves would hold.
    for (key, limit) in [("lo", "0000000000000000"), ("hi", "7fe0000000000000")] {
        broken("its place x moves with the speed vx", &|v| {
            v["stores"]["x.sled.x"][key] = json!(limit);
        });
    }
    broken("by the book with the speed vx", &|v| {
        v["motions"].as_object_mut().unwrap().remove("x");
    });
    broken("missing inertia", &|v| {
        v["motions"]["x"].as_object_mut().unwrap().remove("inertia");
    });
    broken("has the speed vx, but no place x", &|v| {
        v["nodes"]["x.sled"]["state"] = json!(["vx"]);
        v["stores"].as_object_mut().unwrap().remove("x.sled.x");
    });
    broken("nothing moves it", &|v| {
        v["nodes"]["x.wheel"]["outside"] = json!(true);
    });
}
