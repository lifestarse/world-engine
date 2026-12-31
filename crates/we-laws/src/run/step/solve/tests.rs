use super::super::super::store::Owner;
use super::factors::Factors;
use super::method::{beside, damped, stiff};
use super::past_aim::{one_stage, stop};
use super::*;
use crate::{check, Sources, World};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::Arc;
use we_core::math;

/// The world after so many seconds, with the thing `t` of the one node `a` in it, and its gaps.
fn after(seconds: Ms, law: Value) -> (World, Vec<String>) {
    after_ms(seconds * 1000, json!([law]))
}

fn after_ms(until: Ms, laws: Value) -> (World, Vec<String>) {
    after_from("0", until, laws)
}

/// As `after_ms`, with this `x` at the start.
fn after_from(x: &str, until: Ms, laws: Value) -> (World, Vec<String>) {
    let book = json!({
        "world": {"T_air": "300 K"},
        "cycles": {"round": "1000 s"},
        "words": {
            "x": ["1", "a number"], "y": ["1", "another number"], "up": ["s^-1", "how fast x rises"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": laws
    });
    let node = json!({
        "stuff": {"k1": "10 kg"}, "state": {"x": x, "y": "0"}, "par": {"up": "1 s^-1"}
    });
    ran(book, node, until)
}

/// The world after so many ms, with the thing `t` of this one node `a` in it, and its gaps.
fn ran(book: Value, node: Value, until: Ms) -> (World, Vec<String>) {
    ran_with(book, json!({"nodes": {"a": node}}), until)
}

/// As `ran`, with the whole thing `t`.
fn ran_with(book: Value, thing: Value, until: Ms) -> (World, Vec<String>) {
    let things = json!({ "t": thing });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(until).unwrap();
    assert!(w.books().unwrap().is_zero());
    let gaps = w.gaps().map(|g| &g.note);
    let gaps = gaps.map(|n| format!("{} {}: {}", n.at, n.sort, n.text));
    let gaps = gaps.collect();
    (w, gaps)
}

fn near(w: &World, word: &str, want: f64, off: f64) {
    let got = w.get("t.a", word).unwrap().unwrap().value;
    assert!((got - want).abs() <= off, "{word}: {got} is not {want}");
}

#[test]
fn a_pulse_of_an_hour_after_a_day_of_rest_is_not_stepped_over() {
    let (w, gaps) = after(
        864_000,
        json!({
            "id": "l1", "on": ["a"], "outside": "for the test",
            "num": {"peak": "1000 W", "late": "86400 s", "wide": "3600 s"},
            "do": [{"energy": "peak*exp(-((a.age-late)/wide)^2)", "from": "w", "to": "a"}]
        }),
    );
    // 1000 W x 3600 s x sqrt(pi) into 10 kJ/K.
    near(&w, "T", 300.0 + 360.0 * math::sqrt(PI), 1.0);
    assert!(gaps.is_empty(), "{gaps:?}");
    assert!(w.work().0 < 500, "{} steps", w.work().0);
}

#[test]
fn a_pulse_much_shorter_than_its_cycle_comes_in_every_round() {
    let (w, gaps) = after(
        10_000,
        json!({
            "id": "l1", "on": ["a"], "num": {"late": "0.53", "wide": "0.004"},
            "do": [{"state": "a.x", "by": "a.up*exp(-((w.round-late)/wide)^2)"}]
        }),
    );
    // 4 s x sqrt(pi) in each of ten rounds.
    near(&w, "x", 40.0 * math::sqrt(PI), 1.0);
    assert!(gaps.is_empty(), "{gaps:?}");
}

#[test]
fn a_rate_by_the_clock_that_has_no_bound_is_told() {
    // The lines have no answer for a tangent.
    let (w, gaps) = after(
        50_000,
        json!({
            "id": "l1", "on": ["a"], "num": {"long": "1e5 s"},
            "do": [{"state": "a.x", "by": "a.up*tan(a.age/long)"}]
        }),
    );
    near(&w, "x", -1e5 * math::ln(math::cos(0.5)), 10.0);
    let told = "l1@t.a unbounded: no bound was found for a rate that reads a clock; it was only looked at in places";
    assert_eq!(gaps, [told]);
}

/// The speed of 1 kg after so many ms of this push from rest, and what its payer has left.
fn pushed(force: &str, held: &str, until: Ms) -> (f64, f64) {
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"x": {"speed": "vx", "inertia": "m"}},
        "words": {
            "x": ["m", "place"], "vx": ["m s^-1", "speed"], "held": ["J", "what is stored"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "pushes", "on": ["a"], "do": [
            {"push": force, "along": "x", "by": "a.held"}
        ]}]
    });
    let node = json!({
        "stuff": {"k1": "1 kg"}, "energy": {"held": held},
        "state": {"x": "0 m", "vx": "0 m s^-1"}
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    let things = json!({"t": {"nodes": {"a": node}}});
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(until).unwrap();
    assert!(w.books().unwrap().is_zero());
    let get = |word: &str| w.get("t.a", word).unwrap().unwrap().value;
    (get("vx"), get("held"))
}

#[test]
fn a_push_from_rest_does_the_same_both_ways() {
    for held in ["1e-6 J", "1e4 J"] {
        for until in [1, 10, 1000] {
            let (there, left) = pushed("5 N", held, until);
            assert!(there > 0.0, "{held} {until} ms: {there}");
            assert_eq!(pushed("-5 N", held, until), (-there, left), "{held}");
        }
    }
    // Who has plenty pushes nearly in full: 5 m/s after a second, for 12.5 J.
    let (v, left) = pushed("5 N", "1e4 J", 1000);
    assert!((v - 5.0).abs() < 5e-3, "{v}");
    assert!((1e4 - left - 12.5).abs() < 0.025, "{left}");
}

#[test]
fn a_slope_is_taken_to_the_side_to_which_a_state_goes() {
    let row = |sort: Sort, lo: Option<f64>| StoreRow {
        name: "t.a.x".to_string(),
        sort,
        owner: Owner::Node("t.a".to_string()),
        scale: 1.0,
        lo,
        hi: None,
        fixed: false,
    };
    let state = row(Sort::State, None);
    assert!(beside(&state, 0.0, 2.0) > 0.0);
    assert!(beside(&state, 0.0, 0.0) > 0.0);
    assert!(beside(&state, 0.0, -2.0) < 0.0);
    // Never below a limit, and never less stuff or energy.
    assert!(beside(&row(Sort::State, Some(0.0)), 0.0, -2.0) > 0.0);
    assert!(beside(&row(Sort::State, Some(0.0)), 1.0, -2.0) < 1.0);
    assert!(beside(&row(Sort::Energy, None), 1.0, -2.0) > 1.0);
}

#[test]
fn a_sparse_system_is_solved() {
    let rows = vec![
        BTreeMap::from([(0, 4.0), (2, 1.0)]),
        BTreeMap::from([(1, 3.0), (2, -1.0)]),
        BTreeMap::from([(0, 1.0), (1, 2.0), (2, 5.0)]),
    ];
    let x = [1.0, -2.0, 3.0];
    let mut b: Vec<f64> = rows
        .iter()
        .map(|r| r.iter().map(|(c, v)| v * x[*c]).sum())
        .collect();
    Factors::of(rows).unwrap().solve(&mut b).unwrap();
    for (got, want) in b.iter().zip(x) {
        assert!((got - want).abs() < 1e-14, "{got} {want}");
    }
    let flat = vec![
        BTreeMap::from([(0, 1.0), (1, 1.0)]),
        BTreeMap::from([(0, 1.0), (1, 1.0)]),
    ];
    assert!(Factors::of(flat).is_none());
    // Something that grows faster than the step can follow, moving and at rest.
    let grows = Factors::of(vec![BTreeMap::from([(0, -1.0)])]).unwrap();
    assert!(grows.solve(&mut [1.0]).is_none());
    assert!(grows.solve(&mut [0.0]).is_some());
}

const TOO_FAST: &str =
    "t.a too fast: something changes too fast for the shortest step; its amount is rough";

#[test]
fn what_grows_faster_than_the_shortest_step_can_follow_is_told() {
    let grows = |by: &str| {
        let law = json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]});
        after(20, law)
    };
    // e^12 and e^5 in 1 ms: no number is given, least of all one that falls.
    for by in ["12000 s^-1*(1+a.x)", "5000 s^-1*(1+a.x)"] {
        let (w, gaps) = grows(by);
        assert_eq!(gaps, ["t.a stuck: cannot be stepped"], "{by}");
        near(&w, "x", 0.0, 0.0);
    }
    // e in 1 ms: followed, but not exactly. It ends at 1000.
    let (w, gaps) = grows("1000 s^-1*(1+a.x)*(1-a.x/1000)");
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1000.0, 1.0);
    // e in 1 s.
    let (w, gaps) = grows("1 s^-1*(1+a.x)*(1-a.x/1000)");
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "x", 1000.0, 1.0);
}

/// A row that adds to `word` at an even rate while `when` holds.
fn adds(id: &str, when: &str, word: &str, by: &str) -> Value {
    json!({"id": id, "on": ["a"], "when": when, "do": [{"state": word, "by": by}]})
}

/// The scale of a state is 1e-3 and the ramp 1e-7 wide, so even these slow rows look there like growth of e^50 and more in 1 ms.
#[test]
fn a_slow_row_that_lifts_itself_over_its_threshold_goes_on() {
    let seeps = json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
    // A change of a condition may be passed over if it costs less than the 1e-4 by which a state near 0 may be off.
    let off = 3e-4;
    let mut steps = Vec::new();
    for (when, by, until, want) in [
        // kernel.py gives these numbers.
        ("a.x>0", "0.01 s^-1", 100, 9.91e-4),
        ("a.x>0", "0.01 s^-1", 1000, 0.0100),
        ("a.x>0", "0.01 s^-1", 2000, 0.0200),
        // The threshold is reached after 100 ms.
        ("a.x>1e-6", "0.05 s^-1", 2000, 0.0950),
    ] {
        let laws = json!([seeps, adds("l2", when, "a.x", by)]);
        let (w, gaps) = after_ms(until, laws);
        assert!(gaps.is_empty(), "{when} {until} ms: {gaps:?}");
        near(&w, "x", want, off);
        steps.push(w.work().0);
    }
    // Two rows that lift each other.
    let (w, gaps) = after_ms(
        1000,
        json!([
            seeps,
            adds("l2", "a.x>0", "a.y", "0.01 s^-1"),
            adds("l3", "a.y>0", "a.x", "0.01 s^-1")
        ]),
    );
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "x", 0.01, off);
    near(&w, "y", 0.01, off);
    steps.push(w.work().0);
    assert!(steps.iter().all(|n| *n < 200), "{steps:?}");
}

/// After 1 ms the row does a tenth of itself, but the second stage of the next step sees it whole. It must not throw x below 0, where the
/// row would sleep for ever.
#[test]
fn a_stiff_row_that_starts_on_its_ramp_reaches_its_aim_and_is_told() {
    let seeps = json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
    for (by, want, off) in [
        ("3000 s^-1*(1-a.x)", 1.0, 1e-3),
        ("30000 s^-1*(1-a.x)", 1.0, 1e-3),
        ("1e5 s^-1*(1-a.x)", 1.0, 1e-3),
        ("1e6 s^-1*(1-a.x)", 1.0, 1e-3),
        // Not stiff, but the step in which it leaves the ramp is off by more than is allowed.
        ("1 s^-1", 1.0, 3e-3),
    ] {
        let (w, gaps) = after_ms(1000, json!([seeps, adds("l2", "a.x>0", "a.x", by)]));
        assert_eq!(gaps, [TOO_FAST], "{by}");
        near(&w, "x", want, off);
    }
}

/// The second stage reads the row below its threshold, where it sleeps. Without its correction there x would end below 0 for ever.
#[test]
fn a_stiff_row_that_is_whole_is_not_thrown_past_its_threshold() {
    for (x, by) in [
        ("1.5", "30000 s^-1*(1-a.x)"),
        ("2", "5000 s^-1*(1-a.x)"),
        ("3", "3000 s^-1*(1-a.x)"),
        // Here the two stages see no error at all.
        ("3", "3414 s^-1*(1-a.x)"),
        ("10", "1e5 s^-1*(1-a.x)"),
    ] {
        let (w, gaps) = after_from(x, 1000, json!([adds("l1", "a.x>0", "a.x", by)]));
        assert_eq!(gaps, [TOO_FAST], "{x} {by}");
        near(&w, "x", 1.0, 1e-3);
    }
    // The aim lies beyond the threshold: the row stops somewhere between the two.
    let falls = adds("l1", "a.x>0", "a.x", "-30000 s^-1*(1+a.x)");
    let (w, gaps) = after_from("1.5", 1000, json!([falls]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", -0.5, 0.5);
}

/// What throws a store is the sum of all that reaches it, however it is written.
#[test]
fn a_stiff_rate_in_several_parts_is_not_thrown_past_its_threshold() {
    let (gain, loss) = ("30000 s^-1", "-30000 s^-1*a.x");
    let one_law = json!([{"id": "l1", "on": ["a"], "when": "a.x>0", "do": [
        {"state": "a.x", "by": gain}, {"state": "a.x", "by": loss}
    ]}]);
    let two_laws = json!([
        adds("l1", "a.x>0", "a.x", gain),
        adds("l2", "a.x>0", "a.x", loss)
    ]);
    // Only the supply has a condition. Without it x would rest at 0.3.
    let damped_by_another = json!([
        adds("l1", "a.x>0.5", "a.x", "21000 s^-1"),
        {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-30000 s^-1*(a.x-0.3)"}]}
    ]);
    for laws in [one_law, two_laws, damped_by_another] {
        let (w, gaps) = after_from("1.5", 1000, laws.clone());
        assert_eq!(gaps, [TOO_FAST], "{laws}");
        near(&w, "x", 1.0, 1e-3);
    }
}

/// The row ends rightly, but what it brings to its aim meanwhile must not be left far beyond it.
#[test]
fn a_row_that_falls_asleep_throws_nothing_else() {
    let laws = json!([{"id": "l1", "on": ["a"], "when": "a.x>0", "do": [
        {"state": "a.x", "by": "-1000 s^-1"}, {"state": "a.y", "by": "30000 s^-1*(1-a.y)"}
    ]}]);
    let (w, gaps) = after_from("0.5", 1000, laws);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "y", 1.0, 0.05);
}

/// x hops: above 0 it is drawn down, below 0 it is driven up. In the ms in which it passes 0 the second stage reads the row that draws down where
/// it sleeps. That is right, for it has just ended, and nothing here is stiff.
#[test]
fn a_row_that_ends_at_its_threshold_on_the_way_is_no_gap() {
    for x in ["0.5", "0.4", "0.3", "0.2"] {
        let laws = json!([
            adds("l1", "a.x>0", "a.y", "-9.8 s^-1"),
            {"id": "l2", "on": ["a"], "do": [
                {"state": "a.y", "by": "8 s^-1"}, {"state": "a.x", "by": "1 s^-1*a.y"}
            ]}
        ]);
        let (w, gaps) = after_from(x, 5000, laws);
        assert!(gaps.is_empty(), "{x}: {gaps:?}");
        // By hand: y^2/2 + 1.8 x above 0 and y^2/2 - 8 x below it stay what they were. A crossing is off by a ms at most.
        let now = |word: &str| w.get("t.a", word).unwrap().unwrap().value;
        let (at, speed) = (now("x"), now("y"));
        let held = 0.5 * speed * speed + if at > 0.0 { 1.8 * at } else { -8.0 * at };
        let want = 1.8 * x.parse::<f64>().unwrap();
        assert!((held - want).abs() < 0.08, "{x}: {held} is not {want}");
    }
}

#[test]
fn what_follows_something_stiff_is_stiff_too() {
    // Flow i reaches store i. Store 1 follows store 0, 2 follows 1, and 3 follows nobody.
    let targets: Vec<Vec<(usize, f64)>> = (0..4).map(|c| vec![(c, 1.0)]).collect();
    let slopes = [
        BTreeMap::from([(0, -30000.0)]),
        BTreeMap::from([(0, 0.1)]),
        BTreeMap::from([(1, 0.1)]),
        BTreeMap::from([(3, -1.0)]),
    ];
    let found = stiff(&[31.0, 1.0, 1.0, 1.001], &targets, &slopes);
    assert_eq!(found, BTreeSet::from([0, 1, 2]));
    // The other way round nothing is passed on.
    let found = stiff(&[1.0, 1.0, 31.0, 1.001], &targets, &slopes);
    assert_eq!(found, BTreeSet::from([2]));
}

/// Without a ramp the second stage reads the row whole, and two stages still pass the aim by up to a fifth of the way.
#[test]
fn a_stiff_row_without_a_ramp_is_not_thrown_past_its_threshold() {
    for (x, by) in [
        ("10", "30000 s^-1*(1-a.x)"),
        ("10", "5000 s^-1*(1-a.x)"),
        // Here the two stages see no error at all.
        ("12", "3414 s^-1*(1-a.x)"),
    ] {
        let (w, gaps) = after_from(x, 1000, json!([adds("l1", "a.x>=0", "a.x", by)]));
        assert_eq!(gaps, [TOO_FAST], "{x} {by}");
        near(&w, "x", 1.0, 1e-3);
    }
    // Far from the threshold nothing is lost by it.
    let stays = adds("l1", "a.x>=-5", "a.x", "30000 s^-1*(1-a.x)");
    let (w, gaps) = after_from("10", 1000, json!([stays]));
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "x", 1.0, 1e-3);
    // Where it is thrown to, the rate has no value.
    let ends = adds("l1", "a.x>=0", "a.x", "30000 s^-1*(1-sqrt(a.x))");
    let (_, gaps) = after_from("10", 1000, json!([ends]));
    assert!(gaps.iter().any(|g| g == TOO_FAST), "{gaps:?}");
}

#[test]
fn what_is_thrown_past_its_aim_starts_no_event_and_changes_no_side() {
    let falls =
        json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "30000 s^-1*(1-a.x)"}]});
    let event = json!({
        "id": "l2", "on": ["a"], "event": true, "when": "a.x<0",
        "do": [{"state": "a.y", "by": "1"}]
    });
    let (w, gaps) = after_from("10", 1000, json!([falls, event]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1.0, 1e-3);
    near(&w, "y", 0.0, 0.0);
    let chooses = json!({"id": "l1", "on": ["a"], "do": [
        {"state": "a.x", "by": "if(a.x>=0, 30000 s^-1*(1-a.x), 0 s^-1)"}
    ]});
    let (w, gaps) = after_from("10", 1000, json!([chooses]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1.0, 1e-3);
}

/// Beyond the aim the rate is 0 or nearly so, and nothing would bring back what is thrown there. The two stages leave the first one at -1217.8.
#[test]
fn a_stiff_rate_that_a_function_cuts_off_stops_at_its_aim_and_is_told() {
    for (x, by) in [
        ("1000", "0 s^-1-max(0 s^-1, 5000 s^-1*(a.x-1))"),
        ("1000", "-max(0 s^-1, 2000 s^-1*(a.x-1))"),
        // Here the two stages see no error at all.
        ("1000", "-max(0 s^-1, 3414 s^-1*(a.x-1))"),
        ("2", "-max(0 s^-1, 30000 s^-1*(a.x-1))"),
        ("1.05", "-max(0 s^-1, 1e6 s^-1*(a.x-1))"),
        ("-1000", "max(0 s^-1, 5000 s^-1*(1-a.x))"),
        ("1000", "min(0 s^-1, 5000 s^-1*(1-a.x))"),
        // It is cut off at a little more than 0.
        ("1000", "-max(1e-6 s^-1, 5000 s^-1*(a.x-1))"),
    ] {
        let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
        for until in [100, 2000] {
            let (w, gaps) = after_from(x, until, row.clone());
            assert_eq!(gaps, [TOO_FAST], "{x} {by}");
            near(&w, "x", 1.0, 1e-3);
        }
    }
    // A condition that holds all the while changes nothing.
    let row = adds("l1", "a.x>-1e6", "a.x", "-max(0 s^-1, 5000 s^-1*(a.x-1))");
    let (w, gaps) = after_from("1000", 1000, json!([row]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1.0, 1e-3);
}

#[test]
fn a_rate_that_is_cut_off_but_not_thrown_is_no_gap() {
    for by in [
        "-max(0 s^-1, 1 s^-1*(a.x-1))",
        "-max(0 s^-1, 1000 s^-1*(a.x-1))",
        "-5000 s^-1*(a.x-1)",
    ] {
        let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
        let (w, gaps) = after_from("10", 20_000, row);
        assert!(gaps.is_empty(), "{by}: {gaps:?}");
        near(&w, "x", 1.0, 1e-3);
    }
}

#[test]
fn heat_and_stuff_stop_at_the_aim_of_a_rate_that_is_cut_off() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "l1", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
            {"energy": "max(0 W, 1e8 W K^-1*(a.T-350 K))", "from": "a", "to": "w"}
        ]}]
    });
    let node = json!({"stuff": {"k1": "10 kg"}, "T": "500 K"});
    let (w, gaps) = ran(book, node, 1000);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "T", 350.0, 0.3);

    let rate = "max(0 kg s^-1, 5000 s^-1*(a.kg.k1-1 kg))";
    let (w, gaps) = turned_over(&[("l1", rate, false)]);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "kg.k1", 1.0, 5e-3);
    near(&w, "kg.k2", 10.0, 5e-3);
}

/// `b` pours 1 kg/s of k1 at 600 K into `a`, which holds `stuff` at `t`, and this law acts too.
/// `moves`: is the speed of a node a real one, so that its inertia is read?
fn poured((stuff, t): (&str, &str), moves: bool, law: Value, until: Ms) -> (World, Vec<String>) {
    let motions = if moves {
        json!({"p": {"speed": "u", "inertia": "m"}})
    } else {
        json!({})
    };
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
            "rub": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is pumped"],
            "lead": ["W K^-1", "heat that is lost for each degree"]
        },
        "motions": motions,
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [
            {"id": "pours", "on": ["a", "b"], "do": [{"move": "l.pump", "of": "k1", "from": "b", "to": "a"}]},
            law
        ]
    });
    let a = json!({
        "stuff": {"k1": stuff}, "T": t, "state": {"u": "5 m s^-1"},
        "par": {"rub": "1e6 kg s^-1", "lead": "10 W K^-1"}
    });
    let b = json!({"stuff": {"k1": "100 kg"}, "T": "600 K", "state": {"u": "5 m s^-1"}});
    let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
    let thing = json!({"nodes": {"a": a, "b": b}, "links": [link]});
    ran_with(book, thing, until)
}

/// At the start the loss is stiff for so little stuff, but after 1 ms there is a thousand times as much.
#[test]
fn a_crumb_that_is_filled_with_hot_stuff_is_no_gap() {
    let cools = json!({
        "id": "cools", "on": ["a"], "outside": "for the test", "makes_work": "for the test",
        "do": [{"energy": "a.lead*(a.T-300 K)", "from": "a", "to": "w"}]
    });
    // Without motion nothing but the heat capacity says that the stuff grows.
    for moves in [true, false] {
        let (w, _) = poured(("1e-6 kg", "301 K"), moves, cools.clone(), 1000);
        let end = w.look(1000).unwrap();
        let told: Vec<_> = end.gaps().collect();
        assert!(told.is_empty(), "{moves}: {told:?}");
        near(&end, "kg.k1", 1.0, 1e-3);
        // 1000 W/K come in with the stuff, and 10 W/K are lost.
        near(&end, "T", 597.0, 0.5);
    }
}

/// At the start of the ms the rate is flat, so its slope says nothing of the aim. Untold, the first one would rest at 0.
#[test]
fn a_flat_rate_that_is_cut_off_within_a_ms_stops_at_its_aim_and_is_told() {
    for (x, by) in [
        ("1000", "-5000 s^-1*min(1, max(0, a.x-1))"),
        ("3", "-5000 s^-1*min(1, max(0, a.x-1))"),
        ("3.3", "-5000 s^-1*min(1, max(0, a.x-1))"),
        ("-1", "5000 s^-1*min(1, max(0, 1-a.x))"),
        // The cut is much narrower than the way of one ms.
        ("1.01", "-5000 s^-1*min(1, max(0, 1e6*(a.x-1)))"),
        // What drives it is even, and what stops it comes up on the way.
        ("-1.3", "5000 s^-1 - 5000 s^-1*min(1, max(0, a.x))"),
    ] {
        let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
        let (w, gaps) = after_from(x, 1000, row);
        assert_eq!(gaps, [TOO_FAST], "{x} {by}");
        near(&w, "x", 1.0, 1e-3);
    }
    // The same in two laws.
    let two = json!([
        {"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "5000 s^-1"}]},
        {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-5000 s^-1*min(1, max(0, a.x))"}]}
    ]);
    let (w, gaps) = after_from("-1.3", 1000, two);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1.0, 1e-3);
}

#[test]
fn a_flat_flow_that_is_cut_off_within_a_ms_stops_at_its_aim() {
    // 0.2 kg in each ms, from 10 kg. It is thrown past those aims that do not lie at the end of a ms.
    for aim in [9.95, 9.97, 9.85, 1.05] {
        let rate = format!("200 kg s^-1*min(1, max(0, (a.kg.k1-{aim} kg)/(0.01 kg)))");
        let (w, gaps) = turned_over(&[("l1", &rate, false)]);
        assert_eq!(gaps, [TOO_FAST], "{aim}");
        near(&w, "kg.k1", aim, 5e-3);
        near(&w, "kg.k2", 11.0 - aim, 5e-3);
    }
    // 100 K in each ms, from 500 K.
    let book = json!({
        "world": {"T_air": "300 K"},
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "l1", "on": ["a"], "outside": "for the test", "makes_work": "for the test", "do": [
            {"energy": "1e9 W*min(1, max(0, (a.T-470 K)/(1 K)))", "from": "a", "to": "w"}
        ]}]
    });
    let node = json!({"stuff": {"k1": "10 kg"}, "T": "500 K"});
    let (w, gaps) = ran(book, node, 1000);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "T", 470.0, 0.3);
}

/// The speed of 1 kg goes through 5e-4 m/s in the first ms, and 1e-4 is allowed.
#[test]
fn a_push_that_ends_with_its_payer_is_no_gap_but_a_cut_beside_it_is_told() {
    let end = |v: &str, laws: Value| {
        let book = json!({
            "world": {"T_air": "300 K"},
            "motions": {"p": {"speed": "u", "inertia": "m"}},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                "held": ["J", "an empty store"], "rich": ["J", "a full store"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": laws
        });
        let node = json!({
            "stuff": {"k1": "1 kg"}, "energy": {"held": "0 J", "rich": "1e4 J"},
            "state": {"p": "0 m", "u": v}
        });
        ran(book, node, 1000)
    };
    // It may brake the node, but it has nothing to drive it with.
    let brakes = json!({"id": "l1", "on": ["a"], "do": [
        {"push": "1 N", "along": "p", "by": "a.held", "to": "a"}
    ]});
    let (w, gaps) = end("-2e-4 m s^-1", json!([brakes]));
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "u", 0.0, 1e-6);
    near(&w, "held", 0.0, 0.0);
    // The same push does nothing from the start, and a function cuts off another one.
    let drives = json!({"id": "l2", "on": ["a"], "do": [
        {"push": "1 N*min(1, max(0, (3e-4 m s^-1 - a.u)/(1e-6 m s^-1)))", "along": "p", "by": "a.rich", "to": "a"}
    ]});
    let (w, gaps) = end("1e-4 m s^-1", json!([brakes, drives]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "u", 3e-4, 1e-5);
}

#[test]
fn only_a_rate_that_is_cut_off_stops_a_store() {
    // The way is 2.5 long, from 3 to 0.5, and the rate would go 5 in the step.
    let flat = |s: f64| 2.0 * (3.0 - 2.5 * s - 1.0).clamp(0.0, 1.0);
    let share = stop(flat, 0.0, 1e-4, false).unwrap();
    // It comes to 2 after 0.2 of the time, and then nearer to 1 by e^-5 in each whole step.
    let want = (2.0 - math::exp(-4.0)) / 2.5;
    assert!(share < 0.8 && (share - want).abs() < 0.01, "{share}");
    // The same way, but nobody minds.
    assert!(stop(flat, 0.0, 0.3, false).is_none());
    // Straight to the aim at the very end, past it and back, and even all the way.
    assert!(stop(|s| 2.4 * (1.0 - s), 0.0, 1e-4, false).is_none());
    assert!(stop(|s| 5.0 * (0.9 - s), -0.5, 1e-4, false).is_none());
    assert!(stop(|_| 1.0, 1.0, 1e-4, false).is_none());
    // What rests at the start is not driven on, and a rate without a number says nothing.
    assert!(stop(|_| 0.0, 0.0, 1e-4, false).is_none());
    assert!(stop(|_| f64::NAN, 0.0, 1e-4, false).is_none());
    // The same force to both sides of 0.6: it is stopped there if the end is known to lie beyond a bend.
    let both = |s: f64| (100.0 * (0.6 - s)).clamp(-1.0, 1.0);
    assert!(stop(both, -1.0, 1e-4, false).is_none());
    let share = stop(both, -1.0, 1e-4, true).unwrap();
    assert!(share <= 0.6 && share > 0.59, "{share}");
}

/// The same force on both sides of the aim: the two stages of a ms cancel, and x would stand still where it is.
#[test]
fn a_rate_that_is_flat_on_both_sides_of_its_aim_comes_to_it_and_is_told() {
    for (x, by, aim) in [
        ("1000", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
        ("999", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
        ("3", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
        ("-3", "-5000 s^-1*max(-1, min(1, a.x))", 0.0),
        ("1", "-5 s^-1*max(-1, min(1, a.x/0.001))", 0.0),
        // It drives less to one side than to the other.
        ("9.1", "-5000 s^-1*max(-1, min(0.3, a.x-1.7))", 1.7),
        ("3.3", "-5000 s^-1*max(-0.01, min(1, a.x-1))", 1.0),
    ] {
        let row = json!([{"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": by}]}]);
        let (w, gaps) = after_from(x, 10_000, row);
        assert_eq!(gaps, [TOO_FAST], "{x} {by}");
        near(&w, "x", aim, 1e-3);
    }
    // What drives it and what stops it are two laws.
    let two = json!([
        {"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "2000 s^-1"}]},
        {"id": "l2", "on": ["a"], "do": [{"state": "a.x", "by": "-5000 s^-1*max(-1, min(1, a.x))"}]}
    ]);
    let (w, gaps) = after_from("7.7", 10_000, two);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 0.4, 1e-3);
}

#[test]
fn one_stage_comes_past_the_aim_of_a_bent_rate_only() {
    // Straight, however fast, and however the other stores have changed what it does at first.
    for goes in [1e-3, 1.0, 27.78, 1e6] {
        for falls in [0.0, 0.5, 2.0, 51.25, 1e9] {
            let at = one_stage(goes, falls);
            assert!(at > 0.0 && at <= 1.0, "{goes} {falls}: {at}");
            // It is brought back from the end of the way, but not from there.
            if falls > goes {
                assert!(goes - falls * at > 0.0, "{goes} {falls}: {at}");
            }
        }
    }
    // Flat at first, and then the same force from the other side.
    assert_eq!(one_stage(1.0, 0.0), 1.0);
    assert_eq!(one_stage(3.0, 0.0), 1.0);
    // It rises at first, or its slope has no number.
    assert_eq!(one_stage(1.0, -5.0), 1.0);
    assert_eq!(one_stage(1.0, f64::NAN), 1.0);
}

/// The mass that comes in changes the inertia in each step, but the friction is what turns round.
#[test]
fn dry_friction_that_turns_round_while_mass_comes_in_is_told() {
    let rubs = json!({
        "id": "rubs", "on": ["a"],
        "do": [{"push": "-3e4 N*max(-1, min(1, a.u/(0.001 m s^-1)))", "along": "p", "to": "a"}]
    });
    let (w, gaps) = poured(("10 kg", "300 K"), true, rubs, 100);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "u", 0.0, 1e-3);
}

/// It turns round above its own threshold, and one stage ends below it. There the row counts as whole.
#[test]
fn a_rate_that_turns_round_above_its_own_threshold_comes_to_its_aim_and_is_told() {
    let by = "-5000 s^-1*max(-1, min(1, a.x-1.7))";
    let (w, gaps) = after_from("9.1", 10_000, json!([adds("l1", "a.x>0", "a.x", by)]));
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "x", 1.7, 1e-3);
}

/// The legs fade within a ms, for the food comes down to its threshold. Then the drag slows the runner, whom whole legs would drive again.
/// That is a ramp of another store, and no rate has turned round.
#[test]
fn a_push_that_fades_at_the_threshold_of_its_payer_is_no_turn() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"p": {"speed": "u", "inertia": "m"}},
        "words": {
            "p": ["m", "a place"], "u": ["m s^-1", "its speed"], "food": ["J", "what is stored"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [
            {"id": "legs", "on": ["a"], "when": "a.food>100 J", "do": [
                {"push": "40 N", "along": "p", "by": "a.food", "to": "a"}
            ]},
            {"id": "drag", "on": ["a"], "do": [
                {"push": "-4 kg s^-1*a.u", "along": "p", "to": "a"}
            ]}
        ]
    });
    let node = json!({
        "stuff": {"k1": "4 kg"}, "energy": {"food": "100.19 J"},
        "state": {"p": "0 m", "u": {"value": "10 m s^-1", "scale": 0.05}}
    });
    let (w, gaps) = ran(book, node, 1000);
    assert!(gaps.is_empty(), "{gaps:?}");
    // 10 m/s and what 0.19 J add to it, times e^-1.
    near(&w, "u", 3.6805, 0.01);
}

/// The speed of 10 kg on a slope after 5 s. Dry friction of so many N fades below the speed `creep`, and 25 N pull.
fn on_a_slope(speed: &str, friction: f64, creep: f64) -> (World, Vec<String>) {
    let rubs = format!("-{friction} N*max(-1, min(1, a.u/({creep} m s^-1)))");
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"p": {"speed": "u", "inertia": "m"}},
        "words": {
            "p": ["m", "a place"], "u": ["m s^-1", "its speed"], "held": ["J", "what is stored"]
        },
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [
            {"id": "pulls", "on": ["a"], "do": [{"push": "25 N", "along": "p", "by": "a.held", "to": "a"}]},
            {"id": "rubs", "on": ["a"], "do": [{"push": rubs, "along": "p", "to": "a"}]}
        ]
    });
    let node = json!({
        "stuff": {"k1": "10 kg"}, "energy": {"held": "1e4 J"}, "state": {"p": "0 m", "u": speed}
    });
    ran(book, node, 5000)
}

#[test]
fn dry_friction_holds_at_the_speed_at_which_it_equals_the_pull() {
    for (speed, friction, creep) in [
        ("0 m s^-1", 40.0, 0.001),
        ("0 m s^-1", 40.0, 0.0001),
        ("1 m s^-1", 400.0, 0.01),
        ("1 m s^-1", 4000.0, 0.01),
        ("-1 m s^-1", 4000.0, 0.01),
    ] {
        let (w, gaps) = on_a_slope(speed, friction, creep);
        // It may be right without a gap, but nothing else may be told.
        assert!(gaps.iter().all(|g| g == TOO_FAST), "{gaps:?}");
        near(&w, "u", creep * 25.0 / friction, 1e-5);
    }
    // It fades over many ms: nothing is rough.
    let (w, gaps) = on_a_slope("0 m s^-1", 40.0, 0.01);
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "u", 0.00625, 1e-5);
}

/// Each of the two loses or gains 1 m/s in a ms, so one ms would only change them about. Neither has an aim while the other stands still.
#[test]
fn two_who_rub_on_each_other_come_to_one_speed_and_are_told() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "motions": {"p": {"speed": "u", "inertia": "m"}},
        "words": {"p": ["m", "a place"], "u": ["m s^-1", "its speed"], "grip": ["N", "friction"]},
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "rubs", "on": ["a", "b"], "do": [{
            "push": "-l.grip*max(-1, min(1, (a.u-b.u)/(0.001 m s^-1)))",
            "along": "p", "to": "b", "against": "b"
        }]}]
    });
    let node = |u: &str| json!({"stuff": {"k1": "1 kg"}, "state": {"p": "0 m", "u": u}});
    let link = json!({"a": "a", "b": "b", "par": {"grip": "1000 N"}});
    let thing = json!({
        "nodes": {"a": node("1 m s^-1"), "b": node("0 m s^-1")}, "links": [link]
    });
    let (w, gaps) = ran_with(book, thing, 1000);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "u", 0.5, 1e-3);
    let other = w.get("t.b", "u").unwrap().unwrap().value;
    assert!((other - 0.5).abs() < 1e-3, "{other}");
}

/// The force on it turns round because its place changes, not its speed. That is no aim, and nothing is held back.
#[test]
fn what_bounces_off_the_ground_has_no_aim_there() {
    let (w, gaps) = after_from(
        "0.1",
        3000,
        json!([{"id": "l1", "on": ["a"], "do": [
            {"state": "a.y", "by": "-9.8 s^-1 + max(0 s^-1, -20000 s^-1*a.x)"},
            {"state": "a.x", "by": "1 s^-1*a.y"}
        ]}]),
    );
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "x", 0.045, 0.08);
}

/// What comes in meanwhile does not hide the cut.
#[test]
fn a_brake_that_is_cut_off_stops_at_its_aim_while_mass_comes_in() {
    let brakes = json!({
        "id": "brakes", "on": ["a"],
        "do": [{"push": "-max(0 N, a.rub*(a.u-1 m s^-1))", "along": "p", "to": "a"}]
    });
    let (w, gaps) = poured(("10 kg", "300 K"), true, brakes, 100);
    assert_eq!(gaps, [TOO_FAST]);
    near(&w, "u", 1.0, 0.02);
}

#[test]
fn a_flow_over_many_stores_damps_each_of_them() {
    // One flow out of three stores that slow it down by a third each; a second one only follows store 0.
    let targets = [vec![(0, -1.0), (1, -1.0), (2, -1.0)], vec![(3, 1.0)]];
    let slopes = [
        BTreeMap::from([(0, 300.0), (1, 300.0), (2, 300.0)]),
        BTreeMap::from([(0, 5000.0)]),
    ];
    let found = damped(1e-3, 4, &targets, &slopes);
    assert_eq!(found, BTreeSet::from([0, 1, 2]));
    assert!(damped(1e-4, 4, &targets, &slopes).is_empty());
}

/// 10 kg of k1 and 1 kg of k2 after a second. Each law turns k1 into k2 by its rate; `reverse` says if it can turn it back.
fn turned_over(rows: &[(&str, &str, bool)]) -> (World, Vec<String>) {
    let laws = rows
        .iter()
        .map(|(id, rate, _)| json!({"id": id, "on": ["a", "r"], "do": [{"turn": rate}]}));
    let reactions = rows.iter().map(|(id, _, reverse)| {
        let mut row = json!({"id": format!("by {id}"), "by": [id], "turn": {"k1": -1, "k2": 1}});
        if *reverse {
            row["reverse"] = json!(true);
        }
        row
    });
    let book = json!({
        "world": {"T_air": "300 K"},
        "kinds": {
            "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "k2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
        },
        "reactions": reactions.collect::<Vec<_>>(),
        "laws": laws.collect::<Vec<_>>()
    });
    let node = json!({"stuff": {"k1": "10 kg", "k2": "1 kg"}});
    ran(book, node, 1000)
}

/// It has no `when`, but it sleeps when nothing is left, and past its aim it would run backwards. Neither may be where it is thrown to.
#[test]
fn a_stiff_reaction_that_cannot_run_backwards_stops_at_its_aim() {
    for (rate, told) in [
        ("1000 s^-1*(a.kg.k1-1 kg)", false),
        // Thrown past the aim, but not to the end of the store.
        ("2600 s^-1*(a.kg.k1-1 kg)", true),
        ("5000 s^-1*(a.kg.k1-1 kg)", true),
        ("30000 s^-1*(a.kg.k1-1 kg)", true),
        ("5000 s^-1*(a.kg.k1-7 kg)", true),
    ] {
        let aim = if rate.contains("7 kg") { 7.0 } else { 1.0 };
        let (w, gaps) = turned_over(&[("l1", rate, false)]);
        assert_eq!(gaps.iter().any(|g| g == TOO_FAST), told, "{rate}: {gaps:?}");
        near(&w, "kg.k1", aim, 5e-3);
        near(&w, "kg.k2", 11.0 - aim, 5e-3);
    }
}

#[test]
fn a_stiff_reaction_that_uses_all_up_is_no_gap() {
    for rate in ["5000 s^-1*a.kg.k1", "30000 s^-1*a.kg.k1"] {
        let (w, gaps) = turned_over(&[("l1", rate, false)]);
        assert!(gaps.is_empty(), "{rate}: {gaps:?}");
        near(&w, "kg.k1", 0.0, 1e-6);
        near(&w, "kg.k2", 11.0, 1e-6);
    }
}

/// The stiff one can turn back by itself, but the slow one must not go to sleep because of it.
#[test]
fn what_a_reaction_eats_is_not_thrown_to_its_end_by_another() {
    let (w, gaps) = turned_over(&[
        ("l1", "5000 s^-1*(a.kg.k1-1 kg)", true),
        ("l2", "0.001 kg s^-1", false),
    ]);
    // The store is solved at its own end (`inside`), so nothing is rough.
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "kg.k1", 1.0, 5e-3);
}

#[test]
fn a_row_that_comes_to_its_threshold_and_stops_there_is_no_gap() {
    for by in ["-1 s^-1", "-20 s^-1*(0.1+a.x)"] {
        let (w, gaps) = after_from("0.5", 1000, json!([adds("l1", "a.x>0", "a.x", by)]));
        assert!(gaps.is_empty(), "{by}: {gaps:?}");
        near(&w, "x", 0.0, 2e-3);
    }
}

/// Low on the ramp the row does so small a part of itself that a step can be taken, roughly and told; above it there is none.
#[test]
fn a_ramp_hides_no_growth_of_the_rate_itself() {
    let seeps = json!({"id": "l1", "on": ["a"], "do": [{"state": "a.x", "by": "0.00001 s^-1"}]});
    let bursts = adds("l2", "a.x>0", "a.x", "12000 s^-1*(1+a.x)");
    let (w, gaps) = after_ms(20, json!([seeps, bursts]));
    let stuck = "t.a stuck: cannot be stepped".to_string();
    assert!(gaps.contains(&stuck), "{gaps:?}");
    assert!(w.get("t.a", "x").unwrap().unwrap().value > 0.0);
}

#[test]
fn what_could_grow_fast_but_rests_at_0_holds_nothing_up() {
    let (w, gaps) = after(
        100,
        json!({
            "id": "l1", "on": ["a"], "outside": "for the test",
            "do": [
                {"state": "a.x", "by": "12000 s^-1*a.x"},
                {"energy": "1000 W", "from": "w", "to": "a"}
            ]
        }),
    );
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "x", 0.0, 0.0);
    near(&w, "T", 310.0, 1e-3);
    assert!(w.work().0 < 100, "{} steps", w.work().0);
}

/// What boiled dry leaves a mote of 2e-12 kg. The step of a difference quotient of its heat may not be a share of the scale of that store (1 J): it would
/// warm the mote by 500 K, and what dies above 350 K only would seem to die or to come to life with every hundredth of a degree.
#[test]
fn a_mote_is_looked_at_by_steps_that_hardly_warm_it() {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {"touch": ["1", "how much of it lies free"]},
        "kinds": {
            "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "k2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
        },
        "reactions": [{"id": "r1", "by": ["dies"], "turn": {"k1": -1, "k2": 1}}],
        "laws": [
            {"id": "dies", "on": ["a", "r"], "do": [
                {"turn": "(1e-7 s^-1 + 1e4 s^-1*max(0, (min(a.T, 373 K)-350 K)/(1 K)))*a.kg.k1"}
            ]},
            {"id": "cools", "on": ["a", "b"], "do": [
                {"energy": "l.touch*7e-3 W K^-1*(a.T-b.T)", "from": "a", "to": "b"}
            ]},
            {"id": "settles", "on": ["a", "b"], "do": [
                {"move": "l.touch*5e-18 kg s^-1", "of": "k1", "from": "b", "to": "a"}
            ]}
        ]
    });
    let a = json!({"stuff": {"k1": "1e-15 kg", "k2": "2e-12 kg"}, "T": "300 K"});
    let b = json!({"stuff": {"k1": "1000 kg"}, "T": "287 K"});
    let thing =
        json!({"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b", "par": {"touch": "1"}}]});
    let (w, gaps) = ran_with(book, thing, 3_600_000);
    assert!(gaps.is_empty(), "{gaps:?}");
    near(&w, "T", 287.0, 1e-3);
    // 5e-18 kg/s for an hour, and next to none of it dies.
    near(&w, "kg.k1", 1.9e-14, 1e-16);
    assert!(w.work().0 < 100, "{:?} steps and laws", w.work());
}
