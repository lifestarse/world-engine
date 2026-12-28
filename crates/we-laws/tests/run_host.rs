//! A world whose outside is told by a host: the temperature of the air of a room changes while the world runs.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_core::canon::hash128;
use we_core::math;
use we_laws::run::World;
use we_laws::thing::Thing;
use we_laws::{check, Book, Quantity, Sources};

const HOUR: i64 = 3_600_000;
/// For numbers worked out by hand to 0.01 K: at [`World::TOLERANCE`] the steps alone are 0.011 K off after an hour, hosted or not.
const FINE: f64 = 0.01;

fn checked(book: &Value, thing: &Value) -> (Arc<Book>, Thing) {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({"x": thing}).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (Arc::new(c.book.unwrap()), c.things["x"].clone())
}

/// A book with these laws. `T_air` is far from every temperature that is told, so that nobody reads it unseen.
fn book(laws: Value) -> Value {
    let turns = laws.as_array().unwrap().iter().any(|l| l["id"] == "turns");
    let burns = json!({"id": "burns", "by": ["turns"], "turn": {"coal": -1, "vane": -2, "fume": 3}, "reverse": true});
    json!({
        "world": {"T_air": "400 K"},
        "motions": {"way": {"speed": "pace", "inertia": "m"}},
        "words": {
            "lead": ["W K^-1", "heat that passes per degree"],
            "glow": ["W K^-4", "heat that shines per degree to the fourth"],
            "pump": ["kg s^-1", "what is pumped"],
            "mark": ["1", "a count"],
            "way": ["m", "place"],
            "pace": ["m s^-1", "speed"],
            "rub": ["kg s^-1", "force for each m/s"]
        },
        "kinds": {
            "ore": {"of": {"ore": 1}, "c_p": "450 J kg^-1 K^-1"},
            "damp": {"of": {"damp": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "coal": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "fume": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "gas": true, "M": "0.05 kg mol^-1"},
            "vane": {"of": {"e": 1}, "c_p": "900 J kg^-1 K^-1", "gas": true, "M": "0.05 kg mol^-1"}
        },
        "reactions": if turns { json!([burns]) } else { json!([]) },
        "laws": laws
    })
}

fn leaks() -> Value {
    json!({"id": "leaks", "on": ["a", "b"],
           "do": [{"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}]})
}

/// 1 kg at 373.15 K that gives 0.2 W/K to the outside, which stands at `t` in an ordinary world.
fn iron(t: &str) -> Value {
    json!({
        "nodes": {
            "bar": {"stuff": {"ore": "1 kg"}, "T": "373.15 K"},
            "out": {"outside": true, "stuff": {"ore": "1e6 kg"}, "T": t}
        },
        "links": [{"a": "bar", "b": "out", "par": {"lead": "0.2 W K^-1"}}]
    })
}

/// The rooms of a thing: `out` stands in this one.
fn out_in(room: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("out".to_string(), room.to_string())])
}

/// A hosted world whose yard is at this T, with the thing `x` in it.
fn hosted(laws: Value, thing: &Value, kelvin: f64, tol: f64) -> World {
    let (book, thing) = checked(&book(laws), thing);
    let mut w = World::hosted(book, tol).unwrap();
    w.tell("yard", kelvin).unwrap();
    w.place_in("x", &thing, &out_in("yard")).unwrap();
    w
}

fn hot_iron() -> World {
    hosted(json!([leaks()]), &iron("250 K"), 283.15, FINE)
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    w.get(node, word).unwrap().unwrap().value
}

fn near(got: f64, want: f64, most: f64) {
    assert!((got - want).abs() <= most, "{got} is not {want}");
}

fn closes(w: &World) {
    let off = w.books().unwrap();
    assert!(off.is_zero(), "at {} ms: {off:?}", w.now_ms());
}

fn quiet(w: &World) {
    let gaps: Vec<_> = w.gaps().collect();
    assert!(gaps.is_empty(), "{gaps:?}");
    w.check_kept().unwrap();
}

fn account(w: &World, name: &str) -> f64 {
    let rows = w.account();
    let row = rows.iter().find(|r| r.name == name);
    row.map_or(0.0, |r| r.amount)
}

/// Tells and looks at all that must hold before and after it.
fn tell(w: &mut World, room: &str, kelvin: f64) {
    closes(w);
    w.tell(room, kelvin).unwrap();
    closes(w);
    w.check_kept().unwrap();
}

/// The text of a world without what is told.
fn without_host(w: &World) -> Value {
    let mut text: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    text.as_object_mut().unwrap().remove("host");
    text
}

// ---- what is told ----

#[test]
fn iron_cools_towards_what_is_told_of_its_yard() {
    // By hand: each hour the difference shrinks by e^-1.6.
    let mut w = hot_iron();
    w.run_to(HOUR).unwrap();
    near(get(&w, "x.bar", "T"), 301.32, 0.01);
    tell(&mut w, "yard", 278.15);
    w.run_to(2 * HOUR).unwrap();
    near(get(&w, "x.bar", "T"), 282.83, 0.01);
    let end = w.look(2 * HOUR).unwrap();
    near(account(&end, "x.out.H"), 40_645.0, 5.0);
    closes(&end);
    quiet(&end);

    // An ordinary world has the same bits in the first hour, at the ordinary tolerance too.
    for tol in [FINE, World::TOLERANCE] {
        let (book, thing) = checked(&book(json!([leaks()])), &iron("283.15 K"));
        let mut plain = World::new(book, tol).unwrap();
        plain.place("x", &thing).unwrap();
        let mut told = hosted(json!([leaks()]), &iron("250 K"), 283.15, tol);
        plain.run_to(HOUR).unwrap();
        told.run_to(HOUR).unwrap();
        assert_eq!(without_host(&told), without_host(&plain));
    }
}

#[test]
fn iron_that_comes_between_two_hours_has_the_weather_of_each() {
    let (book, thing) = checked(&book(json!([leaks()])), &iron("250 K"));
    let mut w = World::hosted(book, FINE).unwrap();
    tell(&mut w, "yard", 283.15);
    w.run_to(44 * 60_000).unwrap();
    w.place_in("x", &thing, &out_in("yard")).unwrap();
    w.run_to(HOUR).unwrap();
    near(get(&w, "x.bar", "T"), 341.89, 0.01);
    tell(&mut w, "yard", 278.15);
    w.run_to(2 * HOUR).unwrap();
    near(get(&w, "x.bar", "T"), 291.02, 0.01);
    quiet(&w);
}

#[test]
fn whoever_asks_gets_the_told_bits() {
    let mut w = hot_iron();
    for (i, kelvin) in [283.15, 278.150_000_000_01, 253.15, 0.1 + 0.2, 1e-300]
        .into_iter()
        .enumerate()
    {
        w.run_to(i as i64 * 1234).unwrap();
        tell(&mut w, "yard", kelvin);
        let look = w.look(w.now_ms() + 77).unwrap();
        for w in [&w, &look] {
            assert_eq!(get(w, "x.out", "T").to_bits(), kelvin.to_bits());
            assert_eq!(w.words("x.out").unwrap(), ["T"]);
        }
    }
    let e = w.get("x.out", "heat").unwrap_err().to_string();
    assert!(e.starts_with("x.out: is outside in a hosted world"), "{e}");

    let (book, thing) = checked(&book(json!([leaks()])), &iron("283.15 K"));
    let mut plain = World::new(book, World::TOLERANCE).unwrap();
    plain.place("x", &thing).unwrap();
    assert!(plain.words("x.out").unwrap().is_empty());
    assert!(plain.get("x.out", "heat").unwrap().is_some());
}

/// A law on a link, with `a` inside and `b` outside, and more that belongs to its row.
fn law(id: &str, act: Value, more: Value) -> Value {
    let mut row = json!({"id": id, "on": ["a", "b"], "do": [act]});
    for (key, x) in more.as_object().unwrap() {
        row[key] = x.clone();
    }
    row
}

/// Runs a thing with one link from `in` to `out` in an ordinary world whose text gives this T, and in a hosted one where the text says another
/// one and this T is told. Both must have the same bits; so must the inside of a third one, placed under 340 K and told this T only then.
/// Gives the hosted one.
fn twins(laws: Value, inside: Value, stuff: Value, link: Value, kelvin: f64) -> World {
    let thing = |t: &str| {
        json!({
            "nodes": {"in": inside, "out": {"outside": true, "stuff": stuff, "T": t}},
            "links": [{"a": "in", "b": "out", "par": link}]
        })
    };
    let (book, ordinary) = checked(&book(laws.clone()), &thing(&format!("{kelvin} K")));
    let mut plain = World::new(book, World::TOLERANCE).unwrap();
    plain.place("x", &ordinary).unwrap();
    // Else the two would not have the same T, and nothing could be compared.
    assert_eq!(get(&plain, "x.out", "T").to_bits(), kelvin.to_bits());
    let mut told = hosted(laws.clone(), &thing("350 K"), kelvin, World::TOLERANCE);
    let mut late = hosted(laws, &thing("350 K"), 340.0, World::TOLERANCE);
    tell(&mut late, "yard", kelvin);
    for w in [&mut plain, &mut told, &mut late] {
        w.run_to(1_000_000).unwrap();
        *w = w.look(1_000_000).unwrap();
        closes(w);
        quiet(w);
    }
    assert_eq!(without_host(&told), without_host(&plain));
    assert_eq!(told.work(), plain.work());
    assert_eq!(told.account(), plain.account());
    let word = |w: &World| get(w, "x.in", "T").to_bits();
    assert_eq!(word(&told), word(&plain));
    // The heat that the outside had at the placing is another one there, so only what is inside can be compared.
    let of_in = |w: &World| {
        let mut stores = without_host(w)["stores"].take();
        let stores = stores.as_object_mut().unwrap();
        stores.retain(|name, _| name.starts_with("x.in."));
        assert!(!stores.is_empty());
        stores.clone()
    };
    assert_eq!(of_in(&late), of_in(&plain));
    told
}

#[test]
fn what_comes_in_brings_the_heat_of_the_told_air() {
    // 2 kg x 1000 J/(kg K) x (253.15 K - 298.15 K), whichever way the law says it.
    for (from, to, amount) in [("b", "a", "l.pump"), ("a", "b", "-l.pump")] {
        let act = json!({"move": amount, "of": "damp", "from": from, "to": to});
        let inside = json!({"stuff": {"ore": "10 kg", "damp": "1 kg"}, "T": "300 K"});
        let w = twins(
            json!([law("flows", act, json!({}))]),
            inside,
            json!({"damp": "1e6 kg"}),
            json!({"pump": "0.002 kg s^-1"}),
            253.15,
        );
        near(account(&w, "x.out.kg.damp"), -2.0, 1e-9);
        near(account(&w, "x.out.H"), 90_000.0, 1e-3);
    }
}

#[test]
fn a_turn_takes_its_gas_at_the_told_temperature() {
    for amount in ["l.pump", "-l.pump"] {
        let mut turns = law("turns", json!({"turn": amount, "gas": "b"}), json!({}));
        turns["on"] = json!(["a", "b", "r"]);
        let w = twins(
            json!([turns]),
            json!({"stuff": {"coal": "10 kg"}, "T": "400 K"}),
            json!({"vane": "1e6 kg", "fume": "1e6 kg"}),
            json!({"pump": "0.001 kg s^-1"}),
            253.15,
        );
        assert!(get(&w, "x.in", "T") < 399.0 || amount.starts_with('-'));
    }
}

#[test]
fn rays_pushes_and_conditions_read_the_told_temperature() {
    let bar = || json!({"stuff": {"ore": "1 kg"}, "T": "600 K", "state": {"mark": "0", "pace": "5 m s^-1", "way": "0 m"}});
    let glow = json!({"energy": "l.glow*(a.T^4-b.T^4)", "from": "a", "to": "b"});
    let rub = json!({"push": "-l.rub*a.pace", "along": "way", "of": "a", "to": "b"});
    let mark = |by: &str| json!({"state": "a.mark", "by": by});
    let laws = [
        json!([law("shines", glow, json!({}))]),
        json!([law("rubs", rub, json!({}))]),
        // A strict threshold just below what is told: the row is whole, as beside a number.
        json!([law(
            "counts",
            mark("1 s^-1"),
            json!({"when": "b.T>253.1 K"})
        )]),
        json!([
            leaks(),
            law("counts", mark("1 s^-1"), json!({"when": "a.T>b.T"}))
        ]),
        json!([law(
            "steps",
            mark("b.T/(1 K)"),
            json!({"when": "b.T<254 K", "event": true})
        )]),
        json!([law(
            "sorts",
            mark("if(b.T>253.1 K, 2, 1)*1 s^-1"),
            json!({})
        )]),
    ];
    for laws in laws {
        // Friction brings heat to the outside whatever its T is; what hangs on that T is in the next two tests.
        let link = json!({"glow": "1e-9 W K^-4", "rub": "0.01 kg s^-1", "lead": "0.2 W K^-1"});
        twins(laws, bar(), json!({"ore": "1e6 kg"}), link, 253.15);
    }
}

/// A push of 0.01 N for which the heat of the outside pays.
fn drives() -> Value {
    let push = json!({"push": "l.rub*1 m s^-1", "along": "way", "of": "a", "by": "b"});
    law("drives", push, json!({"makes_work": "for the test"}))
}

/// Below 1.001 K a giver of heat gives only the share T - 0.001 K: the one thing for which a push asks the T of who pays.
#[test]
fn a_push_paid_by_the_outside_has_the_bits_of_the_told_cold() {
    let inside = json!({"stuff": {"ore": "1 kg"}, "T": "300 K", "state": {"pace": "0 m s^-1", "way": "0 m"}});
    let w = twins(
        json!([drives()]),
        inside,
        json!({"ore": "1e6 kg"}),
        json!({"rub": "0.01 kg s^-1"}),
        0.5,
    );
    // 0.499 of 0.01 m/s^2 for 1000 s.
    near(get(&w, "x.in", "pace"), 4.99, 1e-6);
}

#[test]
fn a_push_and_a_lift_follow_every_t_that_is_told_of_who_pays() {
    let lift = json!({"move": "l.pump", "of": "damp", "from": "b", "to": "a", "by": "b"});
    let lifts = law("lifts", lift, json!({"makes_work": "for the test"}));
    let mut book = book(json!([drives(), lifts]));
    book["world"]["g"] = json!("10 m s^-2");
    book["fields"] = json!(["height"]);
    book["with_mass"] = json!([{"store": "height", "energy": "w.g*(a.z-b.z)"}]);
    book["words"]["z"] = json!(["m", "how high it is"]);
    let out = json!({"outside": true, "stuff": {"ore": "1e6 kg", "damp": "1e6 kg"}, "T": "350 K", "par": {"z": "0 m"}});
    let thing = json!({
        "nodes": {
            "cart": {"stuff": {"ore": "1 kg"}, "T": "300 K", "state": {"pace": "0 m s^-1", "way": "0 m"}},
            "loft": {"stuff": {"ore": "100 kg", "damp": "1 kg"}, "T": "300 K", "par": {"z": "10 m"}},
            "out": out
        },
        "links": [
            {"a": "cart", "b": "out", "par": {"rub": "0.01 kg s^-1"}},
            {"a": "loft", "b": "out", "par": {"pump": "0.01 kg s^-1"}}
        ]
    });
    let (book, thing) = checked(&book, &thing);
    let mut w = World::hosted(book, World::TOLERANCE).unwrap();
    w.tell("yard", 283.15).unwrap();
    w.place_in("x", &thing, &out_in("yard")).unwrap();
    // By hand, 100 s each: whole, half (0.501 K - 0.001 K), whole again. 1 m/s and 1 kg for each whole 100 s.
    let mut whole = 0.0;
    for (i, (kelvin, share)) in [(283.15, 1.0), (0.501, 0.5), (283.15, 1.0)]
        .into_iter()
        .enumerate()
    {
        tell(&mut w, "yard", kelvin);
        w.run_to((i as i64 + 1) * 100_000).unwrap();
        whole += share;
        let look = w.look(w.now_ms()).unwrap();
        near(get(&look, "x.cart", "pace"), whole, 1e-6);
        near(get(&look, "x.loft", "kg.damp"), 1.0 + whole, 1e-6);
        closes(&look);
        quiet(&look);
    }
    // 10 m/s^2 x 10 m = 100 J for each kg that rose, all paid by the outside.
    near(
        account(&w.look(300_000).unwrap(), "~out.E.height"),
        250.0,
        1e-3,
    );
}

#[test]
fn a_hand_brings_stuff_at_the_told_temperature() {
    let mut w = hot_iron();
    w.run_to(1000).unwrap();
    tell(&mut w, "yard", 253.15);
    let two = Quantity::parse(&w.book().units, "2 kg").unwrap();
    w.give("x.out", "ore", &two).unwrap();
    closes(&w);
    near(account(&w, "~out.E.given/hand"), 2.0 * 450.0 * 45.0, 1e-6);
}

#[test]
fn an_event_happens_when_its_weather_is_told() {
    let act = json!({"state": "a.mark", "by": "1"});
    let freezes = law("freezes", act, json!({"when": "b.T<273 K", "event": true}));
    let mut thing = iron("250 K");
    thing["nodes"]["bar"]["state"] = json!({"mark": "0"});
    let mut w = hosted(json!([freezes]), &thing, 283.15, World::TOLERANCE);
    let mut marks = Vec::new();
    for (i, kelvin) in [270.0, 265.0, 280.0, 260.0].into_iter().enumerate() {
        w.run_to((i as i64 + 1) * 100_003).unwrap();
        marks.push(get(&w, "x.bar", "mark"));
        tell(&mut w, "yard", kelvin);
    }
    w.run_to(HOUR).unwrap();
    marks.push(get(&w, "x.bar", "mark"));
    assert_eq!(marks, [0.0, 1.0, 1.0, 1.0, 2.0]);
}

#[test]
fn what_is_sent_changes_at_the_instant_at_which_it_is_told() {
    let mut book = book(json!([
        law("calls", json!({"send": "hum", "with": {"v": "b.T"}}), json!({})),
        {"id": "hears", "on": ["a"], "do": [{"state": "a.mark", "by": "a.gets.hum.v/(1 K s)"}]}
    ]));
    book["carriers"] = json!({"hum": {"sends": {"v": "K"}, "speed": "10 m s^-1"}});
    for axis in ["x", "y", "z"] {
        book["words"][axis] = json!(["m", "place"]);
    }
    let stands = |x: &str| json!({"x": x, "y": "0 m", "z": "0 m"});
    let mut thing = iron("250 K");
    thing["nodes"]["bar"]["par"] = stands("0 m");
    thing["nodes"]["ear"] = json!({"par": stands("10 m"), "state": {"mark": "0"}});
    let (book, thing) = checked(&book, &thing);
    let mut w = World::hosted(book, World::TOLERANCE).unwrap();
    w.tell("yard", 300.0).unwrap();
    w.place_in("x", &thing, &out_in("yard")).unwrap();
    let hears = |w: &World| get(w, "x.ear", "gets.hum.v");
    w.run_to(5000).unwrap();
    assert_eq!(hears(&w), 300.0);
    tell(&mut w, "yard", 200.0);
    // 10 m at 10 m/s.
    w.run_to(5999).unwrap();
    assert_eq!(hears(&w), 300.0);
    w.run_to(6000).unwrap();
    assert_eq!(hears(&w), 200.0);
    quiet(&w);
}

// ---- who is touched ----

#[test]
fn who_does_not_read_the_room_keeps_his_step() {
    let (book, thing) = checked(&book(json!([leaks()])), &iron("250 K"));
    let two = || {
        let mut w = World::hosted(Arc::clone(&book), World::TOLERANCE).unwrap();
        for (id, room) in [("x", "yard"), ("y", "street")] {
            w.tell(room, 283.15).unwrap();
            w.place_in(id, &thing, &out_in(room)).unwrap();
        }
        w.run_to(1_234_567).unwrap();
        w
    };
    let (mut w, mut twin) = (two(), two());
    let pace = |w: &World, node: &str| w.places().paces[node];
    // In the middle of a step, else a step that is cut would not be seen.
    assert!(pace(&w, "x.bar").at_ms < w.now_ms());
    assert!(pace(&w, "y.bar").at_ms < w.now_ms());

    // The same bits, and a room in which nobody stands.
    tell(&mut w, "yard", 283.15);
    assert_eq!(w.save().unwrap(), twin.save().unwrap());
    tell(&mut w, "attic", 260.0);
    tell(&mut w, "attic", 270.0);
    assert_eq!(without_host(&w), without_host(&twin));
    assert_eq!(w.work(), twin.work());

    // Another room.
    let before = pace(&w, "y.bar");
    tell(&mut w, "yard", 278.15);
    assert_eq!(pace(&w, "y.bar"), before);
    assert_eq!(pace(&w, "x.bar").at_ms, w.now_ms());
    for w in [&mut w, &mut twin] {
        w.run_to(HOUR).unwrap();
    }
    let of_y = |w: &World| (get(w, "y.bar", "T").to_bits(), pace(w, "y.bar"));
    assert_eq!(of_y(&w), of_y(&twin));
    assert!(get(&w, "x.bar", "T") < get(&twin, "x.bar", "T"));

    // The step that waits is the same one: so many steps, one island like the other.
    let mut told_nothing = two();
    let mut told_the_same = two();
    for i in 1..200 {
        let at = 1_234_567 + i * 5_003;
        told_nothing.run_to(at).unwrap();
        told_the_same.run_to(at).unwrap();
        told_the_same.tell("yard", 283.15).unwrap();
        told_the_same.tell("attic", 200.0 + i as f64).unwrap();
        assert_eq!(told_the_same.work(), told_nothing.work());
    }
    assert_eq!(without_host(&told_the_same), without_host(&told_nothing));
}

/// The T of the yard from these instants on.
const WEATHER: [(i64, f64); 4] = [
    (HOUR, 278.15),
    (HOUR + 1, 279.0),
    (5_000_011, 260.5),
    (2 * HOUR, 281.0),
];

#[test]
fn one_run_is_that_in_odd_slices() {
    let run = |slice: i64| {
        let mut w = hot_iron();
        for (at, kelvin) in WEATHER {
            while w.now_ms() < at {
                let next = (w.now_ms() + slice).min(at);
                w.run_to(next).unwrap();
            }
            w.tell("yard", kelvin).unwrap();
        }
        w.run_to(3 * HOUR).unwrap();
        quiet(&w);
        w.save().unwrap()
    };
    let once = run(i64::MAX / 8);
    for slice in [777, 60_001, 1_234_567] {
        assert!(run(slice) == once, "{slice}");
    }
}

// ---- refusals ----

#[test]
fn what_a_host_cannot_say_is_refused_and_changes_nothing() {
    let laws = json!([
        leaks(),
        law(
            "weighs",
            json!({"state": "a.mark", "by": "b.heat/(1 J s)"}),
            json!({})
        )
    ]);
    let (book, thing) = checked(&book(laws), &iron("250 K"));
    let mut w = World::hosted(book, World::TOLERANCE).unwrap();
    w.tell("yard", 283.15).unwrap();
    w.place_in("x", &thing, &out_in("yard")).unwrap();
    w.run_to(1_234_567).unwrap();
    let before = (w.save().unwrap(), w.work());
    let same = |w: &World, e: &str| {
        assert_eq!((w.save().unwrap(), w.work()), before, "{e}");
        w.check_kept().unwrap();
    };

    let mut cold = thing.clone();
    cold.nodes.get_mut("bar").unwrap().temperature = None;
    let mut weighed = thing.clone();
    let mark = we_laws::thing::StateRow {
        value: 0.0,
        scale: 1.0,
        min: None,
        max: None,
    };
    let bar = weighed.nodes.get_mut("bar").unwrap();
    bar.state.insert("mark".to_string(), mark);
    let two = BTreeMap::from([
        ("out".to_string(), "yard".to_string()),
        ("bar".to_string(), "yard".to_string()),
    ]);
    let three = BTreeMap::from([
        ("out".to_string(), "yard".to_string()),
        ("who".to_string(), "yard".to_string()),
    ]);
    for (thing, rooms, why) in [
        (&thing, BTreeMap::new(), "y.out: is outside, and nobody says in which room it stands"),
        (&thing, out_in("attic"), "y.out: stands in the room \"attic\", whose T was not told yet"),
        (&thing, two, "y.bar: has a room, but is not outside"),
        (&thing, three, "y.who: has a room, but is no node"),
        (&cold, out_in("yard"), "y.bar: give it a T; in a hosted world the T_air of the book would be a guess"),
        (&weighed, out_in("yard"), "weighs: reads b.heat, but y.out is outside in a hosted world; its T is told, its heat is not known"),
    ] {
        let e = w.place_in("y", thing, &rooms).unwrap_err().to_string();
        assert_eq!(e, why);
        same(&w, why);
    }
    for kelvin in [0.0, -0.0, -5.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for room in ["yard", "attic"] {
            let e = w.tell(room, kelvin).unwrap_err().to_string();
            assert!(
                e.starts_with(&format!("the room \"{room}\": a T of ")),
                "{e}"
            );
            same(&w, &e);
        }
    }
    let e = w.place("y", &thing).unwrap_err().to_string();
    assert_eq!(
        e,
        "thing y: this world is hosted; use place_in, which says in which room it stands"
    );
    same(&w, &e);
    // It is still a world that goes on.
    w.place_in("y", &thing, &out_in("yard")).unwrap();
    w.run_to(HOUR).unwrap();
    closes(&w);
}

#[test]
fn a_hand_does_not_guess_a_temperature_either() {
    let mut thing = iron("250 K");
    thing["nodes"]["tub"] = json!({});
    let mut w = hosted(json!([leaks()]), &thing, 283.15, World::TOLERANCE);
    let before = w.save().unwrap();
    let one = Quantity::parse(&w.book().units, "1 kg").unwrap();
    let e = w.give("x.tub", "ore", &one).unwrap_err().to_string();
    assert!(
        e.ends_with("in a hosted world the T_air of the book would be a guess"),
        "{e}"
    );
    assert_eq!(w.save().unwrap(), before);
}

#[test]
fn an_ordinary_world_has_no_rooms() {
    let (book, thing) = checked(&book(json!([leaks()])), &iron("283.15 K"));
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    let before = w.save().unwrap();
    assert!(w.tell("yard", 283.15).is_err());
    assert!(w.place_in("x", &thing, &out_in("yard")).is_err());
    assert_eq!(w.save().unwrap(), before);
}

// ---- saved and opened ----

fn reopened(w: &World) -> World {
    let text = w.save().unwrap();
    let again = World::load(Arc::new(w.book().clone()), &text).unwrap();
    assert_eq!(again.save().unwrap(), text);
    again
}

#[test]
fn a_hosted_world_is_opened_at_any_instant_to_the_same_bits() {
    let mut whole = hot_iron();
    whole.run_to(HOUR).unwrap();
    whole.tell("yard", 278.15).unwrap();
    whole.run_to(2 * HOUR).unwrap();

    let mut w = hot_iron();
    for at in [1, 1_234_567, HOUR] {
        w.run_to(at).unwrap();
        w = reopened(&w);
    }
    near(get(&w, "x.bar", "T"), 301.32, 0.01);
    tell(&mut w, "yard", 278.15);
    w = reopened(&w);
    assert_eq!(get(&w, "x.out", "T"), 278.15);
    w.run_to(5_000_003).unwrap();
    w = reopened(&w);
    w.run_to(2 * HOUR).unwrap();
    near(get(&w, "x.bar", "T"), 282.83, 0.01);
    assert_eq!(w.save().unwrap(), whole.save().unwrap());

    // It is still hosted.
    let thing = checked(&book(json!([leaks()])), &iron("250 K")).1;
    let e = w.place("y", &thing).unwrap_err().to_string();
    assert!(e.starts_with("thing y: this world is hosted"), "{e}");
    tell(&mut w, "yard", 300.0);
    assert_eq!(get(&w, "x.out", "T"), 300.0);
    w.place_in("y", &thing, &out_in("yard")).unwrap();
    quiet(&w);
}

#[test]
fn a_hosted_world_is_opened_with_a_book_that_has_grown() {
    let mut w = hot_iron();
    w.tell("attic", 260.0).unwrap();
    w.run_to(1_234_567).unwrap();
    let glow = json!({"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"});
    let (grown, _) = checked(
        &book(json!([leaks(), law("more", glow, json!({}))])),
        &iron("250 K"),
    );
    let mut w = World::load(grown, &w.save().unwrap()).unwrap();
    assert!(w.book_changed());
    let was = get(&w, "x.bar", "T");
    tell(&mut w, "yard", 278.15);
    w.run_to(1_234_567 + HOUR).unwrap();
    // Twice the heat goes now.
    near(
        get(&w, "x.bar", "T"),
        278.15 + (was - 278.15) * math::exp(-3.2),
        0.01,
    );
    quiet(&w);
}

#[test]
fn a_host_that_was_changed_by_hand_is_refused_with_the_place() {
    let mut w = hot_iron();
    w.run_to(1000).unwrap();
    let text = w.save().unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    let bits = |x: f64| json!(format!("{:016x}", x.to_bits()));
    assert_eq!(
        saved["host"],
        json!({"rooms": {"yard": bits(283.15)}, "nodes": {"x.out": "yard"}})
    );
    let stores = saved["stores"].as_object().unwrap();
    assert!(stores
        .keys()
        .all(|name| name.starts_with("x.") || name.starts_with("~out.")));

    let no_t = "the room \"yard\" has no T";
    let cannot = "the room \"yard\": a T of ";
    let (none, yard) = (json!({}), json!({"x.out": "yard"}));
    for (rooms, nodes, why) in [
        (
            json!({"yard": bits(283.15)}),
            none.clone(),
            "x.out is outside, but has no room",
        ),
        (
            none,
            yard.clone(),
            "x.out stands in the room \"yard\", which is not listed",
        ),
        (json!({"yard": null}), yard.clone(), no_t),
        (json!({"yard": "283.15"}), yard.clone(), no_t),
        (json!({"yard": bits(f64::NAN)}), yard.clone(), no_t),
        (json!({"yard": bits(f64::INFINITY)}), yard.clone(), no_t),
        (json!({"yard": bits(0.0)}), yard.clone(), cannot),
        (json!({"yard": bits(-3.0)}), yard, cannot),
        (
            json!({"yard": bits(283.15)}),
            json!({"x.out": 5}),
            "the room of x.out must be a text",
        ),
        (
            json!({"yard": bits(283.15)}),
            json!({"x.out": "yard", "x.bar": "yard"}),
            "x.bar has a room, but is not outside",
        ),
        (
            json!({"yard": bits(283.15)}),
            json!({"x.out": "yard", "x.who": "yard"}),
            "x.who has a room, but is no node",
        ),
    ] {
        refused(&w, &saved, json!({"rooms": rooms, "nodes": nodes}), why);
    }
    let mut more = saved["host"].clone();
    more["wind"] = json!({});
    refused(&w, &saved, more, "host: the kernel does not know \"wind\"");
    refused(&w, &saved, json!({"rooms": {}}), "host: missing nodes");
    refused(&w, &saved, Value::Null, "host: must be an object");

    // Only at the top.
    let mut deeper = saved.clone();
    deeper["placed"]["host"] = saved["host"].clone();
    let e = World::load(Arc::new(w.book().clone()), &deeper.to_string()).unwrap_err();
    assert!(
        e.to_string()
            .contains("placed: the kernel does not know \"host\""),
        "{e}"
    );
    // The store of a room stands nowhere else.
    let mut twice = saved.clone();
    twice["stores"]["~room.T/yard"] = saved["stores"]["x.bar.H"].clone();
    let e = World::load(Arc::new(w.book().clone()), &twice.to_string()).unwrap_err();
    assert!(
        e.to_string().contains("~room.T/yard is a store of nothing"),
        "{e}"
    );
}

fn refused(w: &World, saved: &Value, host: Value, why: &str) {
    let mut text = saved.clone();
    text["host"] = host;
    let e = World::load(Arc::new(w.book().clone()), &text.to_string()).unwrap_err();
    let want = format!("the save cannot be read: {why}");
    assert!(e.to_string().starts_with(&want), "{e}\nis not\n{want}");
}

/// The hash was taken from the build before worlds could be hosted.
#[test]
fn a_world_that_is_not_hosted_saves_the_bytes_of_before() {
    let (book, thing) = checked(&book(json!([leaks()])), &iron("283.15 K"));
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    w.run_to(HOUR + 7).unwrap();
    let text = w.save().unwrap();
    assert!(!text.contains("\"host\""));
    assert_eq!(
        hash128(text.as_bytes()).hex(),
        "a9ebd22e7c2a774290b8f9582b8db78b"
    );
}
