//! Tests of the step budget, rows due in one ms, payments made wholly or not at all, refused laws, missing words, and mass that rises or falls.

use super::*;

/// A pump that switches hard at a mark, against a hole: it goes on and off every ms and never comes to rest.
#[test]
pub(super) fn a_pump_that_never_stops_keeps_to_its_budget_and_says_so() {
    let laws = json!([
        {"id": "fills", "on": ["a", "b"], "when": "a.kg.ore<=l.full", "do": [
            {"move": "l.pump", "of": "ore", "from": "b", "to": "a"}
        ]},
        {"id": "loses", "on": ["a", "b"], "do": [{"move": "l.k*a.kg.ore", "of": "ore", "from": "a", "to": "b"}]}
    ]);
    let thing = json!({
        "nodes": {"a": {"stuff": {"ore": "0.5 kg"}, "T": "320 K"}, "b": {"stuff": {"ore": "100 kg"}}},
        "links": [{"a": "a", "b": "b", "par": {"full": "1 kg", "pump": "0.1 kg s^-1", "k": "0.01 s^-1"}}]
    });
    let w = world(laws, &thing);
    // 200,000 steps would take a while. So the save says that most of them were used up this day.
    let mut save: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    for node in ["t.a", "t.b"] {
        assert_eq!(save["nodes"][node]["pace"]["steps"], 0);
        save["nodes"][node]["pace"]["steps"] = json!(198_000);
    }
    let mut w = World::load(Arc::new(w.book().clone()), &save.to_string()).unwrap();
    // It is full after 5.5 s; then it switches.
    w.run_to(6000).unwrap();
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    let used = w.work().0;
    assert!(used > 50, "{used} steps");
    near(value(&w, "t.a", "kg.ore"), 1.0, 1e-3);

    w.run_to(10 * MINUTE).unwrap();
    let told = ["t.a budget: needs more than 200000 steps in a day; held at 1 s"];
    assert_eq!(gaps(&w), told);
    let used = w.work().0;
    assert!((2000..6000).contains(&used), "{used} steps");
    // In steps of 1 s it overshoots by what the pump gives in one, and by no more.
    let level = value(&w, "t.a", "kg.ore");
    assert!((0.97..=1.11).contains(&level), "{level}");
    assert_eq!(below_zero(&w), Vec::<String>::new());
    closes(&w);
}

// ---- in one ms ----

#[test]
pub(super) fn an_event_starts_another_in_the_same_ms() {
    // By name the last comes first, so each has to be looked at again after the one before it.
    let laws = json!([
        {"id": "grows", "on": ["a"], "do": [{"state": "a.mark", "by": "a.up"}]},
        {"id": "c.first", "on": ["a"], "event": true, "when": "a.mark>1", "do": [{"state": "a.other", "by": "1"}]},
        {"id": "b.second", "on": ["a"], "event": true, "when": "a.other>0.5", "do": [
            {"energy": "a.held", "from": "a.held", "to": "a"}
        ]},
        {"id": "a.third", "on": ["a"], "event": true, "when": "a.T>301 K", "do": [{"state": "a.last", "by": "1"}]}
    ]);
    let mut w = world(
        laws,
        &one(json!({
            "stuff": {"ore": "1 kg"}, "energy": {"held": "2e4 J"},
            "state": {"mark": "0", "other": "0", "last": "0"}, "par": {"up": "0.1 s^-1"}
        })),
    );
    w.run_to(20_000).unwrap();
    let at = w.events()[0].at_ms;
    assert!((9_998..=10_004).contains(&at), "{at}");
    let want = ["c.first", "b.second", "a.third"].map(|law| (at, law, true));
    assert_eq!(events(&w), want);
    near(value(&w, "t.a", "T"), 320.0, 1e-9);
    assert_eq!(
        (value(&w, "t.a", "held"), value(&w, "t.a", "last")),
        (0.0, 1.0)
    );
    closes(&w);
}

/// Section 16 of the design: rows due in the same ms act one after another, each seeing what the last one did.
#[test]
pub(super) fn rows_with_one_date_act_in_the_order_of_their_names() {
    let climbs = |id: &str, when: &str| {
        json!({"id": id, "on": ["a", "b"], "every": "10 s", "at": "10 s", "when": when, "do": [
            {"move": "a.kg.ore", "of": "ore", "from": "a", "to": "b"}
        ]})
    };
    let thing = json!({
        "nodes": {
            "p": {"stuff": {"ore": "3 kg"}}, "q": {"stuff": {"ore": "0 kg"}}, "r": {"stuff": {"ore": "0 kg"}}
        },
        "links": [{"a": "p", "b": "q", "par": {"gate": "1"}}, {"a": "q", "b": "r", "par": {"gate": "2"}}]
    });
    let run = |lower: &str, upper: &str| {
        let laws = json!([climbs(lower, "l.gate<1.5"), climbs(upper, "l.gate>1.5")]);
        let mut w = world(laws, &thing);
        w.run_to(10_000).unwrap();
        closes(&w);
        ["t.p", "t.q", "t.r"].map(|n| value(&w, n, "kg.ore"))
    };
    // From below all climb to the top at once; from above each climbs one step.
    assert_eq!(run("step.1", "step.2"), [0.0, 0.0, 3.0]);
    assert_eq!(run("step.2", "step.1"), [0.0, 3.0, 0.0]);
}

#[test]
pub(super) fn a_tax_is_taken_wholly_or_not_at_all() {
    let laws = json!([{"id": "tax", "on": {"a": null, "k": "a.ruler"}, "every": "10 s", "at": "10 s", "do": [
        {"move": "5 coin", "of": "money", "from": "a", "to": "k"}
    ]}]);
    let thing = json!({"nodes": {
        "v": {"stuff": {"money": "12 coin"}, "ref": {"ruler": "r"}}, "r": {"stuff": {"money": "0 coin"}}
    }});
    let mut w = world(laws, &thing);
    w.run_to(45_000).unwrap();
    let have = |node| value(&w, node, "kg.money");
    assert_eq!((have("t.v"), have("t.r")), (2.0, 10.0));
    let want = [
        (10_000, true),
        (20_000, true),
        (30_000, false),
        (40_000, false),
    ];
    assert_eq!(events(&w), want.map(|(at, done)| (at, "tax", done)));
    assert_eq!(
        gaps(&w),
        ["tax@t.v not done: not done: too little of t.v.kg.money"]
    );
    closes(&w);
}

// ---- what is refused ----

#[test]
pub(super) fn cold_that_warms_the_hot_stands_still_unless_the_book_allows_it() {
    let laws = json!([{"id": "frost", "on": ["a", "b"], "do": [
        {"energy": "l.lead*(b.T-a.T)", "from": "a", "to": "b"}
    ]}]);
    let thing = json!({
        "nodes": {"p": {"stuff": {"ore": "1 kg"}, "T": "280 K"}, "q": {"stuff": {"ore": "1 kg"}, "T": "300 K"}},
        "links": [{"a": "p", "b": "q", "par": {"lead": "1 W K^-1"}}]
    });
    let mut book = book_with(laws, json!([]));
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    near(value(&w, "t.p", "T"), 280.0, 1e-9);
    near(value(&w, "t.q", "T"), 300.0, 1e-9);
    let told =
        "frost@t.p>t.q/t#0 uphill: would make heat run uphill without enough work to pay for it";
    assert_eq!(gaps(&w), [told]);

    book["law_of_heat"] = json!(false);
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    // The difference grows with exp(2 t / 1000 s).
    let apart = 10.0 * we_core::math::exp(0.2);
    near(value(&w, "t.p", "T"), 290.0 - apart, 0.02);
    near(value(&w, "t.q", "T"), 290.0 + apart, 0.02);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);

    // One law alone may do it if it says by what. It does the same as in a book without the rule.
    let free = ["t.p", "t.q"].map(|n| value(&w, n, "T"));
    book["law_of_heat"] = json!(true);
    book["laws"][0]["makes_work"] = json!("for the test");
    let mut w = world_of(&book, &thing);
    w.run_to(100_000).unwrap();
    near(value(&w, "t.p", "T"), free[0], 1e-9);
    near(value(&w, "t.q", "T"), free[1], 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);

    // A book without the rule lets heat go where it likes, but not become motion.
    let drives = json!([{"id": "drives", "on": ["a"], "do": [{"push": "1 N", "to": "a"}]}]);
    let mut book = book_with(drives, json!([]));
    book["law_of_heat"] = json!(false);
    let mut w = world_of(&book, &one(moving("1 kg", "1 m s^-1")));
    w.run_to(5000).unwrap();
    assert_eq!(value(&w, "t.a", "vx"), 1.0);
    near(value(&w, "t.a", "T"), 300.0, 1e-9);
    let told = ["drives@t.a motion: would make motion out of heat"];
    assert_eq!(gaps(&w), told);
    closes(&w);
}

#[test]
pub(super) fn two_laws_on_one_path_are_refused_and_the_world_stays_as_it_was() {
    let warms = |id: &str, path: &str| {
        json!({"id": id, "on": ["a", "b"], "path": path, "do": [
            {"energy": "l.lead*(a.T-b.T)", "from": "a", "to": "b"}
        ]})
    };
    let pair = json!({
        "nodes": {"p": {"stuff": {"ore": "1 kg"}, "T": "400 K"}, "q": {"stuff": {"ore": "1 kg"}}},
        "links": [{"a": "p", "b": "q", "par": {"lead": "1 W K^-1"}}]
    });
    let alone = one(json!({"stuff": {"ore": "1 kg"}}));
    let both = |path: &str| {
        let laws = json!([warms("warms", "touch"), warms("again", path)]);
        let (book, pair) = checked(&book_with(laws, json!([])), &pair);
        let alone = Thing::read(&book, "t", &alone).unwrap();
        let mut w = World::new(book, World::TOLERANCE).unwrap();
        w.place("t", &alone).unwrap();
        w.run_to(1500).unwrap();
        let text = w.save().unwrap();
        let placed = w.place("u", &pair).map_err(|e| e.to_string());
        w.check_kept().unwrap();
        (placed, w.save().unwrap() == text)
    };
    let (placed, unchanged) = both("touch");
    let why = "again and warms both move heat between u.p and u.q by the path \"touch\"; one of them must go";
    assert!(placed.unwrap_err().contains(why));
    assert!(unchanged);
    assert_eq!(both("rays"), (Ok(()), false));
}

/// Places a thing without the word that the law needs, and then one with it: there the law acts, and `now` says whether its
/// condition holds. Nothing that the others do is changed by it.
pub(super) fn acts_only_where_it_lacks_nothing(
    law: Value,
    without: Value,
    lacks: &str,
    with: Value,
    now: bool,
) -> World {
    let id = law["id"].as_str().unwrap().to_string();
    let counts = json!({"id": "counts", "on": ["a"], "do": [{"state": "a.mark", "by": "1 s^-1"}]});
    let (book, without) = checked(&book_with(json!([law, counts]), json!([])), &without);
    let with = Thing::read(&book, "u", &with).unwrap();
    let mut w = World::new(book, World::TOLERANCE).unwrap();
    w.place("t", &without).unwrap();
    assert!(!w.wakes("t").laws.contains(&id), "{id}");
    let why = format!("{:?}", w.why("t", &id).unwrap());
    assert!(why.contains(lacks), "{id}: {why}");
    w.run_to(2000).unwrap();
    near(value(&w, "t.n", "mark"), 2.0, 1e-9);

    w.place("u", &with).unwrap();
    w.check_kept().unwrap();
    assert!(w.wakes("u").laws.contains(&id), "{id}");
    let key = format!("{id}@u.n");
    let why = w.why("u", &id).unwrap();
    let acts = |x: &Why| matches!(x, Why::Acts { key: k, now: n, .. } if *k == key && *n == now);
    assert!(why.iter().any(acts), "{why:?}");
    w.run_to(4000).unwrap();
    near(value(&w, "t.n", "mark"), 4.0, 1e-9);
    near(value(&w, "u.n", "mark"), 2.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
    w
}

/// A thing with the node `n`, which has the words of `par`, and the node `o`, joined.
pub(super) fn joined(par: Value) -> Value {
    json!({
        "nodes": {
            "n": {"stuff": {"ore": "2 kg"}, "state": {"mark": "0"}, "par": par},
            "o": {"stuff": {"ore": "2 kg"}, "par": {"z": "1 m"}}
        },
        "links": [{"a": "n", "b": "o", "par": {"gate": "1"}}]
    })
}

#[test]
pub(super) fn a_law_that_sends_acts_only_where_it_lacks_nothing() {
    let law = json!({"id": "calls", "on": ["a"], "when": "a.damp>0", "do": [
        {"send": "hum", "with": {"v": "1 m s^-1"}}
    ]});
    let with = joined(json!({"damp": "1"}));
    acts_only_where_it_lacks_nothing(law, joined(json!({})), "a.damp", with, true);
}

#[test]
pub(super) fn a_law_that_hears_acts_only_where_it_lacks_nothing() {
    let law = json!({"id": "hears", "on": ["a"], "when": "a.damp>0 and a.gets.hum.v>1 m s^-1", "do": [
        {"state": "a.mark", "by": "1 s^-1"}
    ]});
    let with = joined(json!({"damp": "1"}));
    let w = acts_only_where_it_lacks_nothing(law, joined(json!({})), "a.damp", with, false);

    // Nobody sends, so nothing is heard; and only where the law acts there is a word for it.
    let word = "gets.hum.v";
    let heard = w.get("u.n", word).unwrap().unwrap();
    let unit = w.book().units.parse("m s^-1").unwrap();
    assert_eq!((heard.value, heard.dim), (0.0, unit));
    let words = w.words("u.n").unwrap();
    assert_eq!(words.last().map(String::as_str), Some(word), "{words:?}");
    assert!(!w.words("t.n").unwrap().iter().any(|x| x == word));
    for (node, asked) in [("t.n", word), ("u.n", "gets.hum.w"), ("u.n", "gets.hum")] {
        let e = w.get(node, asked).unwrap_err().to_string();
        let start = format!("has no \"{asked}\"; there is T");
        assert!(e.contains(&start), "{e}");
        assert_eq!(e.ends_with(word), node == "u.n", "{e}");
    }
}

#[test]
pub(super) fn a_push_acts_only_where_something_moves() {
    let law = json!({"id": "pushes", "on": ["a"], "outside": "for the test", "do": [{"push": "1 N", "by": "w"}]});
    let mut thing = joined(json!({}));
    thing["nodes"]["n"]["state"]["vx"] = json!("3 m s^-1");
    let mut w = world(json!([law]), &thing);
    let why = w.why("t", "pushes").unwrap();
    let acts: Vec<&Why> = why
        .iter()
        .filter(|x| matches!(x, Why::Acts { .. }))
        .collect();
    assert!(
        matches!(acts[..], [Why::Acts { key, now: true, .. }] if key == "pushes@t.n"),
        "{why:?}"
    );
    let sleeps = |x: &Why| matches!(x, Why::Sleeps { key, lacks, .. } if key == "pushes@t.o" && *lacks == ["a.vx"]);
    assert!(why.len() == 2 && why.iter().any(sleeps), "{why:?}");

    // 1 N on 2 kg.
    w.run_to(2000).unwrap();
    near(value(&w, "t.n", "vx"), 4.0, 1e-9);
    near(value(&w, "t.n", "x"), 7.0, 1e-9);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));
    closes(&w);
}

#[test]
pub(super) fn what_moves_up_needs_a_payer_and_what_moves_down_does_not() {
    let law = json!({"id": "slides", "on": ["a", "b"], "when": "a.damp>0", "do": [
        {"move": "l.gate*1 kg s^-1", "of": "ore", "from": "a", "to": "b"}
    ]});
    let after = |law: &Value, par: Value| {
        let mut w = world(json!([law]), &joined(par));
        w.run_to(1500).unwrap();
        closes(&w);
        w
    };
    // Down by 2 m: what the height loses is heat where it lands.
    let w = after(&law, json!({"damp": "1", "z": "3 m"}));
    let moved = value(&w, "t.o", "kg.ore") - 2.0;
    near(moved, 1.5, 1e-4);
    near(value(&w, "t.n", "height"), -moved * 9.8 * 2.0, 1e-6);
    let warm = 1000.0 * (2.0 + moved) * (value(&w, "t.o", "T") - 300.0);
    near(warm, moved * 9.8 * 2.0, 1e-3);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Up by 1 m and nobody pays: it stands still and says so.
    let up = json!({"damp": "1", "z": "0 m"});
    let w = after(&law, up.clone());
    assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
    assert_eq!(value(&w, "t.n", "height"), 0.0);
    let told = "slides@t.n>t.o/t#0 lift: lifts mass and nobody pays for it; say \"by\" in the move";
    assert_eq!(gaps(&w), [told]);

    // With somebody who pays it goes up.
    let mut paid = law.clone();
    paid["do"][0]["by"] = json!("w");
    paid["outside"] = json!("for the test");
    let w = after(&paid, up);
    let moved = value(&w, "t.o", "kg.ore") - 2.0;
    near(moved, 1.5, 1e-4);
    near(value(&w, "t.n", "height"), moved * 9.8, 1e-6);
    assert!(gaps(&w).is_empty(), "{:?}", gaps(&w));

    // Where only one height is known nobody knows whether it goes up, so it stands still too. (Until the decision of 2026-12-27 it moved: see
    // `mass_moves_between_two_heights_or_where_none_is_known`.)
    let w = after(&law, json!({"damp": "1"}));
    assert_eq!(value(&w, "t.o", "kg.ore"), 2.0);
    assert_eq!(gaps(&w), [unknown_height("slides", "n")]);
}

/// The gap of a law that would move mass between `t.n` and `t.o`, of which this one has no `z`.
pub(super) fn unknown_height(law: &str, node: &str) -> String {
    format!(
        "{law}@t.n>t.o/t#0 no word t.{node} z: does nothing: it moves mass between t.n and t.o, and its height cannot be counted, because t.{node} has no z"
    )
}
