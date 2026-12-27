use super::super::super::bind::{Bound, Flow, Load, LoadEnd, Spin};
use super::*;
use crate::expr::code::{Code, Op};
use crate::{check, Sources, World};
use serde_json::json;
use std::sync::Arc;

const SECOND: Manner = Manner::Running { length_s: 1.0 };

/// Two nodes in one island. `a` (2 kg) runs at 3 m/s and turns at 5 / s with the inertia 4; `b` (6 kg) stands. No law of the book pushes.
fn scene() -> World {
    with_a("2 kg", "3 m s^-1")
}

/// The same, with so much in `a` and this speed of it.
fn with_a(kg: &str, u: &str) -> World {
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
            "ang": ["1", "how far it has turned"], "om": ["s^-1", "how fast it turns"],
            "moi": ["kg m^2", "what resists turning"],
            "x": ["1", "a number"], "k": ["s^-1", "how fast it changes"],
            "held": ["J", "what is stored"]
        },
        "motions": {"p": {"speed": "u", "inertia": "m"}, "ang": {"speed": "om", "inertia": "moi"}},
        "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
        "laws": [{"id": "joins", "on": ["a", "b"], "do": [{"state": "a.x", "by": "a.k*b.x"}]}]
    });
    let a = json!({
        "stuff": {"k1": kg}, "energy": {"held": "100 J"}, "par": {"k": "1 s^-1"},
        "state": {"u": u, "om": "5 s^-1", "moi": "4 kg m^2", "x": "0"}
    });
    let b = json!({"stuff": {"k1": "6 kg"}, "state": {"u": "0 m s^-1", "x": "0"}});
    let things = json!({"t": {"nodes": {"a": a, "b": b}, "links": [{"a": "a", "b": "b"}]}});
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    assert_eq!(w.binding.islands.len(), 1);
    w
}

fn slot(w: &World, name: &str) -> SlotId {
    w.stores.find(name).unwrap()
}

fn place(w: &World, name: &str) -> usize {
    let slot = slot(w, name);
    let slots = &w.binding.islands.get(0).unwrap().slots;
    slots.iter().position(|s| *s == slot).unwrap()
}

/// A law that does this, with amounts that a test gives.
fn law(w: &World, whats: Vec<What>, loads: Vec<Load>) -> Bound {
    let flow = |what| Flow {
        rate: Code::new(vec![Op::Const(0.0)]).unwrap(),
        fade: false,
        what,
    };
    Bound {
        key: "l".to_string(),
        flows: whats.into_iter().map(flow).collect(),
        heat: Vec::new(),
        lifts: Vec::new(),
        loads,
        ..w.binding.law(0).unwrap().clone()
    }
}

/// A push on `a` that the store `by` pays and whose heat stays in `a`.
fn push(w: &World, by: &str, against: bool) -> What {
    What::Push {
        speed: slot(w, "t.a.u"),
        other: against.then(|| slot(w, "t.b.u")),
        by: slot(w, by),
        to: slot(w, "t.a.H"),
        from_heat: by == "t.a.H",
    }
}

/// kg from `a` to `b`.
fn load(w: &World) -> (What, Load) {
    let end = |node: &str| LoadEnd {
        speed: Some(slot(w, &format!("t.{node}.u"))),
        heat: slot(w, &format!("t.{node}.H")),
    };
    let what = What::Pair {
        from: slot(w, "t.a.kg.k1"),
        to: slot(w, "t.b.kg.k1"),
        grain: Grain::Mass,
    };
    let load = Load {
        flow: 0,
        kg: 1.0,
        from: end("a"),
        to: end("b"),
    };
    (what, load)
}

struct Outcome {
    values: Vec<f64>,
    settled: Settled,
}

impl Outcome {
    fn of(&self, w: &World, name: &str) -> f64 {
        self.values[place(w, name)]
    }
    /// Joules that motion brought to a store.
    fn paid(&self, w: &World, name: &str) -> f64 {
        let of = slot(w, name);
        let own = self.settled.moved.iter().filter(|p| p.store == of);
        own.map(|p| p.grains.amount(Grain::Fine)).sum()
    }
}

/// Settles these laws. `changed` are the values that stuff and states have at the end. What the stores get must be what motion has lost.
fn run(
    w: &World,
    laws: &[(Bound, Vec<f64>)],
    changed: &[(&str, f64)],
    manner: Manner,
) -> std::result::Result<Outcome, Cut> {
    let ctx = w.ctx();
    let isl = w.binding.islands.get(0).unwrap();
    let start: Vec<f64> = isl.slots.iter().map(|s| w.stores.value(*s)).collect();
    let mut values = start.clone();
    for (name, x) in changed {
        values[place(w, name)] = *x;
    }
    let deeds: Vec<Deed<'_>> = laws
        .iter()
        .map(|(law, amounts)| Deed {
            law,
            amounts,
            pulls: Vec::new(),
            share: 1.0,
        })
        .collect();
    let settled = settle(&ctx, isl, &start, &values, &deeds, manner).unwrap()?;
    for (s, x) in &settled.states {
        let place = isl.slots.iter().position(|of| of == s).unwrap();
        values[place] = *x;
    }
    let motion = |values: &[f64]| {
        let at = Point {
            ctx: &ctx,
            values,
            at_ms: 0,
        };
        isl.movers.iter().fold(Grains::ZERO, |sum, m| {
            let speed = level(&ctx, values, m.speed);
            let one = m.energy(m.inertia.read(&at).unwrap(), speed).unwrap();
            sum.plus(one).unwrap()
        })
    };
    let mut sum = motion(&values).minus(motion(&start)).unwrap();
    for p in &settled.moved {
        sum = sum.plus(p.grains).unwrap();
    }
    assert!(sum.is_zero(), "{sum} grains too many");
    Ok(Outcome { values, settled })
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-9, "{got} is not {want}");
}

#[test]
fn a_push_costs_what_the_speed_gains() {
    let w = scene();
    let push = law(&w, vec![push(&w, "t.a.E.held", false)], Vec::new());
    for manner in [SECOND, Manner::Event] {
        let o = run(&w, &[(push.clone(), vec![2.0])], &[], manner).unwrap();
        near(o.of(&w, "t.a.u"), 5.0);
        near(o.paid(&w, "t.a.E.held"), -16.0);
        // Braking: from 3 to 1 m/s.
        let o = run(&w, &[(push.clone(), vec![-2.0])], &[], manner).unwrap();
        near(o.of(&w, "t.a.u"), 1.0);
        near(o.paid(&w, "t.a.H"), 8.0);
        assert_eq!(o.paid(&w, "t.a.E.held"), 0.0);
    }
}

#[test]
fn a_push_against_another_keeps_the_momentum() {
    let w = scene();
    let push = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
    for a in [1.0, -1.0, 1.0 / 3.0, -2.9] {
        let o = run(&w, &[(push.clone(), vec![a])], &[], SECOND).unwrap();
        let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
        near(ua, 3.0 + a);
        near(2.0 * ua + 6.0 * ub, 6.0);
    }
}

#[test]
fn what_nothing_changes_keeps_its_bits() {
    let w = scene();
    let idle = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
    let o = run(&w, &[(idle, vec![0.0])], &[], SECOND).unwrap();
    assert_eq!(
        o.settled,
        Settled {
            size: 50.0,
            ..Settled::default()
        }
    );
}

#[test]
fn the_place_goes_on_by_the_mean_speed_and_not_in_an_event() {
    let w = scene();
    let way = What::Way {
        place: slot(&w, "t.a.p"),
        speed: slot(&w, "t.a.u"),
    };
    let both = law(&w, vec![push(&w, "t.a.E.held", false), way], Vec::new());
    let o = run(&w, &[(both.clone(), vec![2.0, 4.0])], &[], SECOND).unwrap();
    near(o.of(&w, "t.a.p"), 4.0);
    let o = run(&w, &[(both, vec![2.0, 4.0])], &[], Manner::Event).unwrap();
    assert_eq!(o.of(&w, "t.a.p"), 0.0);
}

#[test]
fn mass_brings_its_speed_and_the_meeting_is_heat() {
    let w = scene();
    let (what, load) = load(&w);
    let pours = law(&w, vec![what], vec![load]);
    let after = [("t.a.kg.k1", 1.0), ("t.b.kg.k1", 7.0)];
    let o = run(&w, &[(pours.clone(), vec![1.0])], &after, Manner::Event).unwrap();
    assert_eq!(o.of(&w, "t.a.u"), 3.0);
    near(o.of(&w, "t.b.u"), 3.0 / 7.0);
    // 4.5 J came, and 0.5 x 7 kg x (3/7 m/s)^2 are left.
    near(o.paid(&w, "t.b.H"), 4.5 - 4.5 / 7.0);
    // Back: what stands slows the other down.
    let after = [("t.a.kg.k1", 3.0), ("t.b.kg.k1", 5.0)];
    let o = run(&w, &[(pours, vec![-1.0])], &after, Manner::Event).unwrap();
    near(o.of(&w, "t.a.u"), 2.0);
    assert_eq!(o.of(&w, "t.b.u"), 0.0);
    near(o.paid(&w, "t.a.H"), 9.0 - 6.0);
}

#[test]
fn mass_that_comes_to_what_does_not_move_ends_as_heat() {
    let w = scene();
    let (what, mut load) = load(&w);
    load.to.speed = None;
    let pours = law(&w, vec![what], vec![load]);
    let after = [("t.a.kg.k1", 1.5), ("t.b.kg.k1", 6.5)];
    let o = run(&w, &[(pours, vec![0.5])], &after, SECOND).unwrap();
    assert_eq!(o.of(&w, "t.a.u"), 3.0);
    near(o.paid(&w, "t.b.H"), 0.5 * 0.5 * 9.0);
}

/// `a` and `b` hand each other so many kg in one step, so both keep their mass.
fn hand_over(w: &World, kg: f64, push: Option<(What, f64)>, manner: Manner) -> Outcome {
    let (what, load) = load(w);
    let pours = law(w, vec![what], vec![load]);
    let mut laws = vec![(pours.clone(), vec![kg]), (pours, vec![-kg])];
    if let Some((push, a)) = push {
        laws.push((law(w, vec![push], Vec::new()), vec![a]));
    }
    run(w, &laws, &[], manner).unwrap()
}

#[test]
fn however_much_passes_it_only_evens_out_the_speeds() {
    let w = scene();
    // Ten times what `a` holds: 22 ua = 6 + 20 ub and 26 ub = 20 ua.
    for manner in [SECOND, Manner::Event] {
        let o = hand_over(&w, 20.0, None, manner);
        near(o.of(&w, "t.a.u"), 156.0 / 172.0);
        near(o.of(&w, "t.b.u"), 120.0 / 172.0);
    }
    for kg in [0.5, 2.0, 2.1, 7.0, 1e3, 1e6] {
        for manner in [SECOND, Manner::Event] {
            for push in [None, Some(1.0), Some(-0.5)] {
                let by_hand = push.map(|a| (self::push(&w, "t.a.E.held", false), a));
                let o = hand_over(&w, kg, by_hand, manner);
                let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
                let momentum = 6.0 + 2.0 * push.unwrap_or(0.0);
                assert!((2.0 * ua + 6.0 * ub - momentum).abs() < 1e-6, "{kg} kg");
                assert!((0.0..=5.0).contains(&ua), "{ua} m/s with {kg} kg");
                assert!((0.0..=5.0).contains(&ub), "{ub} m/s with {kg} kg");
                // Meeting only warms.
                for heat in ["t.a.H", "t.b.H"] {
                    let got = o.paid(&w, heat);
                    assert!(got > -1e-6, "{heat} gets {got} J with {kg} kg");
                }
            }
        }
    }
}

#[test]
fn little_that_passes_follows_the_closed_formula() {
    let w = scene();
    // The speed between the two falls with exp(-kg (1/2 + 1/6)); the rule of the middle is off by a twelfth of the cube.
    let o = hand_over(&w, 0.1, None, SECOND);
    let apart = o.of(&w, "t.a.u") - o.of(&w, "t.b.u");
    let want = 3.0 * we_core::math::exp(-0.2 / 3.0);
    assert!((apart - want).abs() < 1e-4, "{apart} is not {want}");
}

#[test]
fn a_node_that_runs_empty_keeps_the_speed_that_it_would_have() {
    let w = scene();
    let (what, load) = load(&w);
    let both = law(&w, vec![what, push(&w, "t.a.E.held", false)], vec![load]);
    let after = [("t.a.kg.k1", 0.0), ("t.b.kg.k1", 8.0)];
    for manner in [SECOND, Manner::Event] {
        let o = run(&w, &[(both.clone(), vec![2.0, 1.0])], &after, manner).unwrap();
        near(o.of(&w, "t.a.u"), 4.0);
        // It left with 3.5 m/s on the mean; in an event after the push.
        let left = if manner == SECOND { 3.5 } else { 4.0 };
        near(o.of(&w, "t.b.u"), 2.0 * left / 8.0);
    }
}

#[test]
fn nothing_cannot_be_pushed_but_it_can_be_filled() {
    let w = with_a("0 kg", "0 m s^-1");
    let from_b = What::Push {
        speed: slot(&w, "t.b.u"),
        other: Some(slot(&w, "t.a.u")),
        by: slot(&w, "t.a.E.held"),
        to: slot(&w, "t.b.H"),
        from_heat: false,
    };
    let still: [(&str, f64); 0] = [];
    let filled = [("t.a.kg.k1", 1.0), ("t.b.kg.k1", 5.0)];
    for manner in [SECOND, Manner::Event] {
        for what in [push(&w, "t.a.E.held", false), from_b.clone()] {
            let pushes = law(&w, vec![what], Vec::new());
            for after in [&still[..], &filled[..]] {
                // 10 N for 1 ms on 1e-30 kg, and hardly anything.
                for a in [1e28, 1e-3] {
                    let got = run(&w, &[(pushes.clone(), vec![a])], after, manner);
                    if manner == Manner::Event {
                        assert_eq!(got.err(), Some(Cut::Inertia { deeds: vec![0] }));
                        continue;
                    }
                    // Such a push was 0 when the step began. Neither side feels it and nobody pays.
                    let o = got.unwrap();
                    assert!(o.settled.left_out);
                    assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.b.u")), (0.0, 0.0));
                    assert!(o.settled.moved.is_empty(), "{:?}", o.settled.moved);
                }
            }
        }
        let (what, load) = load(&w);
        let pours = law(&w, vec![what], vec![load]);
        let o = run(&w, &[(pours, vec![-1.0])], &filled, manner).unwrap();
        assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.b.u")), (0.0, 0.0));
        assert!(!o.settled.left_out);
    }
}

#[test]
fn an_empty_node_with_a_drag_is_filled_from_a_moving_one_without_a_gap() {
    let pour = json!({"move": "l.pump", "of": "k1", "from": "a", "to": "b"});
    // The drag as a law of its own, and in the law that fills the node.
    let alone = json!([
        {"id": "pours", "on": ["a", "b"], "do": [pour]},
        {"id": "drags", "on": ["a"], "do": [{"push": "-a.rub*a.u", "along": "p", "to": "a"}]}
    ]);
    let drag = json!({"push": "-b.rub*b.u", "along": "p", "of": "b", "to": "b"});
    let together = json!([{"id": "pours", "on": ["a", "b"], "do": [pour, drag]}]);
    for laws in [alone, together] {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                "rub": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is pumped"]
            },
            "motions": {"p": {"speed": "u", "inertia": "m"}},
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": laws
        });
        let a = json!({"stuff": {"k1": "100 kg"}, "state": {"u": "4 m s^-1"}});
        let b = json!({
            "stuff": {"k1": "0 kg"}, "par": {"rub": "1 kg s^-1"}, "state": {"u": "0 m s^-1"}
        });
        let link = json!({"a": "a", "b": "b", "par": {"pump": "1 kg s^-1"}});
        let things = json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        for ms in [1, 2, 10_000] {
            w.run_to(ms).unwrap();
            let end = w.look(ms).unwrap();
            let told: Vec<_> = end.gaps().collect();
            assert!(told.is_empty(), "{told:?}");
            assert!(end.books().unwrap().is_zero());
        }
        let end = w.look(10_000).unwrap();
        let u = |node: &str| end.get(node, "u").unwrap().unwrap().value;
        assert!((u("t.a") - 4.0).abs() < 1e-9, "{}", u("t.a"));
        // d(m u)/dt = pump x 4 - rub u with m = pump t: u = 4 pump / (pump + rub).
        assert!((u("t.b") - 2.0).abs() < 0.04, "{}", u("t.b"));
    }
}

#[test]
fn a_smaller_inertia_turns_faster_and_its_payer_gives_the_work() {
    let w = scene();
    let pulls = What::State {
        slot: slot(&w, "t.a.moi"),
        spins: vec![Spin {
            speed: slot(&w, "t.a.om"),
            pays: slot(&w, "t.a.E.held"),
        }],
    };
    let pulls = law(&w, vec![pulls], Vec::new());
    let o = run(
        &w,
        &[(pulls.clone(), vec![-2.0])],
        &[("t.a.moi", 2.0)],
        SECOND,
    )
    .unwrap();
    near(o.of(&w, "t.a.om"), 10.0);
    near(o.paid(&w, "t.a.E.held"), -50.0);
    for left in [0.0, -1.0] {
        let cut = run(
            &w,
            &[(pulls.clone(), vec![-4.0])],
            &[("t.a.moi", left)],
            SECOND,
        );
        assert_eq!(cut.err(), Some(Cut::Inertia { deeds: vec![0] }));
    }
}

#[test]
fn a_push_that_brakes_and_then_drives_tells_the_share_that_brings_to_rest() {
    let w = scene();
    // 3 m/s; against `b` the speed between the two changes by a (1 + 2/6).
    for (against, much) in [(false, -4.0), (true, -3.0)] {
        let pulls = law(&w, vec![push(&w, "t.a.E.held", against)], Vec::new());
        let past = |laws: &[(Bound, Vec<f64>)], manner| {
            let o = run(&w, laws, &[], manner).unwrap();
            o.settled.past_rest
        };
        let one = past(&[(pulls.clone(), vec![much])], SECOND);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].0, 0);
        near(one[0].1, 0.75);
        // Two alike share it.
        let alike = (pulls.clone(), vec![much]);
        let two = past(&[alike.clone(), alike], SECOND);
        assert_eq!(two.len(), 2);
        for (deed, (of, share)) in two.into_iter().enumerate() {
            assert_eq!(of, deed);
            near(share, 0.375);
        }
        // One that only brakes, one that drives from the start, and an event.
        for (a, manner) in [(0.5 * much, SECOND), (-much, SECOND), (much, Manner::Event)] {
            assert!(past(&[(pulls.clone(), vec![a])], manner).is_empty());
        }
    }
}

#[test]
fn two_that_a_push_brings_to_rest_within_the_rounding_have_one_speed() {
    let w = scene();
    let pulls = law(&w, vec![push(&w, "t.a.E.held", true)], Vec::new());
    // 3 m/s; the speed between the two changes by a (1 + 2/6).
    let ends = |much: f64| {
        let o = run(&w, &[(pulls.clone(), vec![-2.25 * much])], &[], SECOND).unwrap();
        (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"))
    };
    for off in [0.0, 1e-15, -1e-15, 2e-13, -2e-13] {
        let (ua, ub) = ends(1.0 + off);
        assert_eq!(ua, ub, "{off}");
        near(ua, 0.75);
    }
    // More than rounding stays as it is.
    for off in [1e-9, -1e-9] {
        let (ua, ub) = ends(1.0 + off);
        assert!((ub - ua - 3.0 * off).abs() < 1e-12, "{ua} {ub}");
    }
}

#[test]
fn one_speed_keeps_the_momentum_and_fills_no_store() {
    let w = scene();
    // The payer of the push takes the work of braking too.
    let held = slot(&w, "t.a.E.held");
    let pulls = What::Push {
        speed: slot(&w, "t.a.u"),
        other: Some(slot(&w, "t.b.u")),
        by: held,
        to: held,
        from_heat: false,
    };
    let pulls = law(&w, vec![pulls], Vec::new());
    for off in [0.0, 1e-15, -1e-15, 2e-13, -2e-13] {
        let much = 2.25 * (1.0 + off);
        let o = run(&w, &[(pulls.clone(), vec![-much])], &[], SECOND).unwrap();
        let (ua, ub) = (o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
        assert_eq!(ua, ub, "{off}");
        let lost = 2.0 * ua + 6.0 * ub - 6.0;
        assert!(lost.abs() < 1e-14, "{lost} N s with {off}");
        // 2 kg x a over the mean of 3 m/s and 0.
        let over = o.paid(&w, "t.a.E.held") - much * 2.0 * 1.5;
        assert!(over < 1e-14 && over > -1e-11, "{over} J with {off}");
    }
}

#[test]
fn three_in_a_row_that_come_to_rest_have_one_speed() {
    let w = scene();
    // For the settling a speed is a speed: 2 at 3, 6 at 0 and 4 at 5 end at 26/12.
    let against = |speed: &str, other: &str| What::Push {
        speed: slot(&w, speed),
        other: Some(slot(&w, other)),
        by: slot(&w, "t.a.E.held"),
        to: slot(&w, "t.a.H"),
        from_heat: false,
    };
    let whats = vec![against("t.a.u", "t.b.u"), against("t.b.u", "t.a.om")];
    let both = law(&w, whats, Vec::new());
    for off in [0.0, 1e-15, 2e-13, -2e-13] {
        let amounts = vec![-5.0 / 6.0 * (1.0 + off), 34.0 / 18.0 * (1.0 - off)];
        let o = run(&w, &[(both.clone(), amounts)], &[], SECOND).unwrap();
        let v = o.of(&w, "t.b.u");
        assert_eq!((o.of(&w, "t.a.u"), o.of(&w, "t.a.om")), (v, v), "{off}");
        assert!((12.0 * v - 26.0).abs() < 5e-14, "{v} with {off}");
    }
}

#[test]
fn friction_brings_to_rest_and_never_drives() {
    let w = scene();
    // 3 m/s; against `b` the speed between the two changes by a (1 + 2/6).
    for (against, stops) in [(false, 3.0), (true, 2.25)] {
        let rubs = law(&w, vec![push(&w, "t.a.H", against)], Vec::new());
        let o = run(&w, &[(rubs.clone(), vec![-stops])], &[], SECOND).unwrap();
        near(o.of(&w, "t.a.u"), o.of(&w, "t.b.u"));
        let much = run(&w, &[(rubs, vec![-4.0 * stops])], &[], SECOND);
        let Err(Cut::Drives { deed: 0, share }) = much.map(drop) else {
            panic!("it was not cut");
        };
        near(share, 0.25);
    }
    // One that would drive from the start does nothing.
    let drives = law(&w, vec![push(&w, "t.a.H", false)], Vec::new());
    let cut = run(&w, &[(drives, vec![1.0])], &[], SECOND).map(drop);
    assert_eq!(
        cut,
        Err(Cut::Drives {
            deed: 0,
            share: 0.0
        })
    );
}
