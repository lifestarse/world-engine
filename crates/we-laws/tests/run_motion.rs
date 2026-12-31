//! Motion against closed formulas, with small books of its own: falling, throwing, lifting, pulling and braking, meeting, mass that is handed over
//! or thrown out, turning, and heat that is pumped. What the shipped files do is in `run_motion_things.rs`; the pushes one by one are in `run_step/`.
//!
//! Every world here goes in parts, and after each part its books and those of a look a little ahead must be 0 to the grain ([`go`]).
//! The numbers are worked out by hand; the allowed distances are those of the prototype kernel.py for the same rows, with room.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::sync::Arc;
use we_core::math;
use we_laws::run::grains::Grains;
use we_laws::run::{Ms, World};
use we_laws::{check, Sources};

const TIGHT: f64 = 0.001;
const BOTH: [f64; 2] = [World::TOLERANCE, TIGHT];
/// J for each kg and K, of everything here.
const C: f64 = 1000.0;

/// A world with the thing `t`, on a planet with this pull.
fn on_planet(g: &str, laws: Value, thing: &Value, tol: f64) -> World {
    let book = json!({
        "world": {"T_air": "300 K", "g": g},
        "cycles": {"round": "8 s"},
        "motions": {
            "x": {"speed": "vx", "inertia": "m"},
            "z": {"speed": "vz", "inertia": "m"},
            "turned": {"speed": "spin", "inertia": "I"}
        },
        "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
        "fields": ["height"],
        "words": {
            "x": ["m", "place along x"], "vx": ["m s^-1", "speed along x"],
            "z": ["m", "height"], "vz": ["m s^-1", "speed upwards"],
            "turned": ["1", "how far it has turned"], "spin": ["s^-1", "how fast it turns"],
            "I": ["kg m^2", "what resists turning"], "arm": ["m", "length of an arm"],
            "food": ["J", "what a runner can spend"], "held": ["J", "what is stored"],
            "pull": ["N", "a steady force"], "drag": ["kg s^-1", "force for each m/s"],
            "keel": ["kg m^-1", "force for each (m/s)^2"], "slim": ["kg m^2 s^-1", "how fast the arms come in"],
            "flows": ["kg s^-1", "what goes in a second"], "jet": ["m s^-1", "speed of the fume"],
            "lot": ["kg", "what goes at once"], "loose": ["1", "1: it flies"], "tied": ["1", "1: joined"],
            "draw": ["W", "heat that is pumped"], "work": ["W", "work for that"]
        },
        "kinds": {
            "ore": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"},
            "fume": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}
        },
        "laws": laws
    });
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &json!({ "t": thing }).to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = World::new(Arc::new(c.book.unwrap()), tol).unwrap();
    w.place("t", &c.things["t"]).unwrap();
    w
}

fn world(laws: Value, thing: &Value, tol: f64) -> World {
    on_planet("10 m s^-2", laws, thing, tol)
}

/// Two nodes with one link.
fn pair(a: Value, b: Value, par: Value) -> Value {
    json!({"nodes": {"p": a, "q": b}, "links": [{"a": "p", "b": "q", "par": par}]})
}

fn get(w: &World, node: &str, word: &str) -> f64 {
    let q = w.get(&format!("t.{node}"), word).unwrap();
    q.unwrap_or_else(|| panic!("{node} {word} has no value"))
        .value
}

fn near(got: f64, want: f64, off: f64) {
    assert!(
        (got - want).abs() <= off,
        "{got:e} is not {want:e} +- {off:e}"
    );
}

/// The same with a distance that is a share of what is wanted.
fn close(got: f64, want: f64, share: f64) {
    near(got, want, share * want.abs());
}

fn closes(w: &World) {
    let off = w.books().unwrap();
    assert!(off.is_zero(), "at {} ms: {off:?}", w.now_ms());
}

/// Goes on to this instant in equal parts. The books are 0 after each, and in a look a little ahead. Gives the world as it is then.
fn go(w: &mut World, until: Ms, parts: Ms) -> World {
    let from = w.now_ms();
    for i in 1..=parts {
        let at = from + (until - from) * i / parts;
        w.run_to(at).unwrap();
        closes(w);
        closes(&w.look(at + 7).unwrap());
    }
    w.look(until).unwrap()
}

fn gaps(w: &World) -> Vec<String> {
    let all = w.gaps();
    all.map(|g| format!("{} {}: {}", g.note.at, g.note.sort, g.note.text))
        .collect()
}

fn no_gaps(w: &World) {
    assert_eq!(gaps(w), Vec::<String>::new());
}

/// What was done, with its instant.
fn done(w: &World) -> Vec<(Ms, &str)> {
    let all = w.events().iter().filter(|e| e.done);
    all.map(|e| (e.at_ms, e.law.as_str())).collect()
}

/// The energy of motion along x, J.
fn motion(w: &World, node: &str) -> f64 {
    let v = get(w, node, "vx");
    0.5 * get(w, node, "m") * v * v
}

/// The heat in a node above that at 300 K, J.
fn warmth(w: &World, node: &str) -> f64 {
    C * get(w, node, "m") * (get(w, node, "T") - 300.0)
}

/// What a store holds, to the grain.
fn grains(w: &World, store: &str) -> Grains {
    let all: Value = serde_json::from_str(&w.save().unwrap()).unwrap();
    let grains = all["stores"][store]["grains"].as_str();
    let grains = grains.unwrap_or_else(|| panic!("there is no store {store}"));
    grains.parse().unwrap()
}

// ---- falling and throwing ----

/// Falls while it is above the ground; there all its motion becomes heat.
fn falls_and_lands() -> Value {
    json!([
        {"id": "falls", "on": ["a"], "when": "a.z>0*a.z", "do": [
            {"push": "-a.m*w.g", "along": "z", "by": "a.height"}
        ]},
        {"id": "lands", "on": ["a"], "event": true, "when": "a.z<=0*a.z", "do": [
            {"push": "-a.m*a.vx", "along": "x", "to": "a"}, {"push": "-a.m*a.vz", "along": "z", "to": "a"}
        ]}
    ])
}

#[test]
fn a_fall_and_a_throw_on_two_planets_follow_the_closed_formula() {
    // The pull, the height at the start, the speed upwards.
    for (g, z0, up) in [(9.8_f64, 100.0_f64, 0.0_f64), (3.7, 5.0, 12.0)] {
        for tol in BOTH {
            let ball = json!({"nodes": {"ball": {
                "stuff": {"ore": "2 kg"}, "par": {"z": format!("{z0} m")},
                "state": {"vx": "3 m s^-1", "vz": format!("{up} m s^-1")}
            }}});
            let g_text = format!("{g} m s^-2");
            let mut w = on_planet(&g_text, falls_and_lands(), &ball, tol);
            for s in [1, 2, 4] {
                let end = go(&mut w, s * 1000, 3);
                let t = s as f64;
                let z = z0 + up * t - 0.5 * g * t * t;
                near(get(&end, "ball", "x"), 3.0 * t, 1e-9);
                near(get(&end, "ball", "z"), z, 1e-8);
                near(get(&end, "ball", "vz"), up - g * t, 1e-8);
                near(get(&end, "ball", "height"), 2.0 * g * (z - z0), 1e-6);
                near(get(&end, "ball", "T"), 300.0, 1e-9);
            }
            // z0 + up t - g t^2 / 2 = 0.
            let lands = (up + (up * up + 2.0 * g * z0).sqrt()) / g;
            let end = go(&mut w, 10_000, 5);
            let events = done(&end);
            assert_eq!(events.len(), 1, "{events:?}");
            near(events[0].0 as f64, 1000.0 * lands, 1.5);
            near(get(&end, "ball", "z"), 0.0, 0.05);
            for word in ["vx", "vz"] {
                near(get(&end, "ball", word), 0.0, 1e-9);
            }
            // All that it had and all that its height gave is heat.
            let all = 9.0 + up * up - get(&end, "ball", "height");
            near(warmth(&end, "ball"), all, 1e-6);
            no_gaps(&end);
        }
    }
}

/// A weight of 1000 kg on the short arm throws 20 kg from the long one. The beam lets go at 45 degrees and stops; what it had left is its heat.
#[test]
fn a_trebuchet_gives_the_load_what_the_weight_loses() {
    let laws = json!([
        {"id": "beam", "on": ["a", "b", "c"], "when": "l.tied>0 and b.loose<0.5", "do": [
            {"push": "c.m*w.g*c.arm*cos(a.turned)", "along": "turned", "by": "c.height"},
            {"push": "-b.m*w.g*b.arm*cos(a.turned)", "along": "turned", "by": "b.height"}
        ]},
        {"id": "falls", "on": ["a"], "when": "a.loose>0.5", "do": [
            {"push": "-a.m*w.g", "along": "z", "by": "a.height"}
        ]},
        {"id": "lets.go", "on": ["a", "b"], "event": true, "let": {"v": "b.arm*a.spin"},
         "when": "l.tied>0 and b.loose<0.5 and a.turned>=pi/4", "do": [
            {"push": "-a.I*a.spin", "along": "turned", "to": "a.held"},
            {"push": "-b.m*v*sin(a.turned)", "along": "x", "of": "b", "by": "a.held"},
            {"push": "b.m*v*cos(a.turned)", "along": "z", "of": "b", "by": "a.held"},
            {"energy": "0.5*(a.I*a.spin^2-b.m*v^2)", "from": "a.held", "to": "a"},
            {"state": "b.loose", "by": "1"}
        ]}
    ]);
    // I = 1000 kg x (1 m)^2 + 20 kg x (5 m)^2 + 500 kg m^2 of the beam itself.
    let start = -std::f64::consts::FRAC_PI_4;
    let thing = json!({
        "nodes": {
            "beam": {
                "stuff": {"ore": "50 kg"}, "energy": {"held": "1 J"},
                "par": {"I": "2000 kg m^2", "turned": format!("{start}")}, "state": {"spin": "0 s^-1"}
            },
            "shot": {
                "stuff": {"ore": "20 kg"}, "par": {"arm": "5 m"},
                "state": {"vx": "0 m s^-1", "vz": "0 m s^-1", "loose": "0"}
            },
            "weight": {"stuff": {"ore": "1000 kg"}, "par": {"arm": "1 m"}}
        },
        "links": [{"a": "beam", "b": "shot", "c": "weight", "par": {"tied": "1"}}]
    });
    for (tol, share) in [(World::TOLERANCE, 1e-3), (TIGHT, 1e-4)] {
        let mut w = world(laws.clone(), &thing, tol);
        let end = go(&mut w, 1000, 10);
        let events = done(&end);
        assert!(matches!(events[..], [(_, "lets.go")]), "{events:?}");
        near(get(&end, "beam", "spin"), 0.0, 1e-12);
        let at = events[0].0 as f64 / 1000.0;
        let turned = get(&end, "beam", "turned");
        assert!((0.785..0.795).contains(&turned), "{turned}");

        // I w^2 / 2 = (1000 x 1 - 20 x 5) kg m x 10 m/s^2 x (sin - sin at the start).
        let rise = math::sin(turned) - math::sin(start);
        let spin = (2.0 * 900.0 * 10.0 * rise / 2000.0).sqrt();
        let v = 5.0 * spin;
        close(get(&end, "weight", "height"), -10_000.0 * rise, share);
        close(get(&end, "shot", "vx"), -v * math::sin(turned), share);

        // From there it flies as any stone.
        let (x, z) = (get(&end, "shot", "x"), get(&end, "shot", "z"));
        let (vx, vz) = (get(&end, "shot", "vx"), get(&end, "shot", "vz"));
        close(vz, v * math::cos(turned) - 10.0 * (1.0 - at), 2.0 * share);
        close(x, vx * (1.0 - at), 1e-6);
        for s in [3, 6] {
            let end = go(&mut w, s * 1000, 4);
            let t = (s - 1) as f64;
            near(get(&end, "shot", "x"), x + vx * t, 1e-6);
            near(get(&end, "shot", "z"), z + vz * t - 5.0 * t * t, 1e-6);
            // What the weight has lost is the motion of the load, its height and the heat of the beam.
            let (vx, vz) = (get(&end, "shot", "vx"), get(&end, "shot", "vz"));
            let load = 10.0 * (vx * vx + vz * vz) + get(&end, "shot", "height");
            let heat = warmth(&end, "beam");
            assert!(heat > 1000.0, "{heat}");
            let lost = -get(&end, "weight", "height");
            near(load + heat, lost, 1e-4);
            near(get(&end, "beam", "held"), 1.0, 1e-6);
            no_gaps(&end);
        }
    }
}

#[test]
fn lifting_costs_m_g_h_to_the_grain_and_coming_down_gives_it_as_heat() {
    let laws = json!([
        {"id": "lifts", "on": ["a", "b"], "every": "20 s", "at": "1 s", "when": "l.tied>0", "do": [
            {"move": "l.lot", "of": "ore", "from": "a", "to": "b", "by": "a.food"}
        ]},
        {"id": "lowers", "on": ["a", "b"], "every": "20 s", "at": "11 s", "when": "l.tied>0", "do": [
            {"move": "l.lot", "of": "ore", "from": "b", "to": "a"}
        ]}
    ]);
    let thing = pair(
        json!({"stuff": {"ore": "10 kg"}, "energy": {"food": "5000 J"}, "par": {"z": "0 m"}}),
        json!({"stuff": {"ore": "5 kg"}, "par": {"z": "20 m"}}),
        json!({"lot": "3 kg", "tied": "1"}),
    );
    // 3 kg x 9.8 m/s^2 x 20 m.
    let one = 588.0;
    let mut w = on_planet("9.8 m s^-2", laws, &thing, World::TOLERANCE);
    let full = grains(&w, "t.p.E.food");
    for round in 0..2 {
        let n = round as f64;
        let up = go(&mut w, round * 20_000 + 5000, 5);
        assert_eq!(get(&up, "q", "m"), 8.0);
        near(5000.0 - get(&up, "p", "food"), one * (n + 1.0), 1e-9);
        let paid = full.minus(grains(&up, "t.p.E.food")).unwrap();
        assert_eq!(grains(&up, "t.p.E.height"), paid);
        near(warmth(&up, "p") + warmth(&up, "q"), one * n, 1e-6);

        let down = go(&mut w, round * 20_000 + 15_000, 5);
        assert_eq!(get(&down, "q", "m"), 5.0);
        near(5000.0 - get(&down, "p", "food"), one * (n + 1.0), 1e-9);
        let heights = get(&down, "p", "height") + get(&down, "q", "height");
        near(heights, 0.0, 1e-9);
        near(
            warmth(&down, "p") + warmth(&down, "q"),
            one * (n + 1.0),
            1e-6,
        );
        no_gaps(&down);
    }
    assert_eq!(done(&w).len(), 4);
}

// ---- pulling and braking ----

#[test]
fn a_cart_pulled_against_a_steady_drag_comes_to_its_speed() {
    let laws = json!([
        {"id": "pulls", "on": ["a", "b"], "do": [{"push": "l.pull", "along": "x", "by": "b.food"}]},
        {"id": "rubs", "on": ["a", "b"], "do": [{"push": "-l.drag*a.vx", "along": "x", "to": "b"}]}
    ]);
    let thing = pair(
        json!({"stuff": {"ore": "100 kg"}, "state": {"vx": "0 m s^-1"}}),
        json!({"stuff": {"ore": "600 kg"}, "energy": {"food": "1e6 J"}}),
        json!({"pull": "300 N", "drag": "100 kg s^-1"}),
    );
    for (tol, share) in [(World::TOLERANCE, 2e-3), (TIGHT, 2e-4)] {
        let mut w = world(laws.clone(), &thing, tol);
        for s in [1, 3, 20] {
            let end = go(&mut w, s * 1000, 4);
            let t = s as f64;
            // It takes m / drag = 1 s, and ends at 3 m/s.
            let short = 1.0 - math::exp(-t);
            let x = get(&end, "p", "x");
            close(get(&end, "p", "vx"), 3.0 * short, share);
            close(x, 3.0 * (t - short), share);
            let spent = 1e6 - get(&end, "q", "food");
            close(spent, 300.0 * x, share);
            near(warmth(&end, "q"), spent - motion(&end, "p"), 1e-3);
            no_gaps(&end);
        }
    }
}

/// Somebody pulls with a steady force and water holds against it with the square of the speed.
fn rows() -> Value {
    json!([
        {"id": "rows", "on": ["a"], "do": [{"push": "a.pull", "along": "x", "by": "a.food"}]},
        {"id": "holds", "on": ["a", "b"], "do": [
            {"push": "-l.keel*a.vx*abs(a.vx)", "along": "x", "to": "b"}
        ]}
    ])
}

#[test]
fn a_ship_comes_to_the_speed_at_which_the_water_holds_it() {
    let thing = pair(
        json!({"stuff": {"ore": "5000 kg"}, "energy": {"food": "1e7 J"}, "par": {"pull": "500 N"}, "state": {"vx": "0 m s^-1"}}),
        json!({"outside": true, "stuff": {"ore": "1e12 kg"}}),
        json!({"keel": "125 kg m^-1"}),
    );
    for (tol, share) in [(World::TOLERANCE, 2e-3), (TIGHT, 2e-4)] {
        let mut w = world(rows(), &thing, tol);
        for s in [10, 20, 60, 600] {
            let end = go(&mut w, s * 1000, 4);
            // 2 m/s = sqrt(500 / 125), and 20 s = 5000 / sqrt(500 x 125).
            let t = s as f64 / 20.0;
            let x = 40.0 * math::ln(math::cosh(t));
            close(get(&end, "p", "vx"), 2.0 * math::tanh(t), share);
            close(get(&end, "p", "x"), x, share);
            close(1e7 - get(&end, "p", "food"), 500.0 * x, 2.0 * share);
            no_gaps(&end);
        }
    }
}

#[test]
fn a_runner_whose_food_runs_out_slows_down_and_never_goes_backwards() {
    let thing = pair(
        json!({"stuff": {"ore": "50 kg"}, "energy": {"food": "3000 J"}, "par": {"pull": "100 N"}, "state": {"vx": "0 m s^-1"}}),
        json!({"stuff": {"ore": "10 kg"}}),
        json!({"keel": "4 kg m^-1"}),
    );
    for tol in BOTH {
        let mut w = world(rows(), &thing, tol);
        let (mut food, mut far, mut fast) = (3000.0, 0.0, 0.0_f64);
        for i in 1..=200 {
            let at = go(&mut w, i * 100, 1);
            let (left, x, v) = (
                get(&at, "p", "food"),
                get(&at, "p", "x"),
                get(&at, "p", "vx"),
            );
            assert!((0.0..=food).contains(&left), "{left} J after {food} J");
            assert!(v >= 0.0 && x >= far, "{v} m/s at {x} m after {far} m");
            // Nothing is spent but on motion and on the heat of the ground.
            near(warmth(&at, "q"), 3000.0 - left - motion(&at, "p"), 1e-6);
            // It ran out before 9 s; from then on it only slows down.
            if i > 90 {
                assert!(v <= fast + 1e-9, "{v} m/s after {fast} m/s");
            }
            (food, far, fast) = (left, x, v);
        }
        assert!(food < 3.0, "{food} J are left");
        // Without a pull 1/v grows by 4/50 for each second.
        let end = go(&mut w, 60_000, 10);
        close(get(&end, "p", "vx"), fast / (1.0 + fast * 0.08 * 40.0), 0.1);
        no_gaps(&end);
    }
}

/// A cart that is pulled by this row, and a drag that goes with its speed.
fn pulled_and_rubbed(pull: Value) -> Value {
    json!([
        {"id": "pulls", "on": ["a"], "do": [pull]},
        {"id": "rubs", "on": ["a", "b"], "do": [{"push": "-l.drag*a.vx", "along": "x", "to": "b"}]}
    ])
}

/// The cart for these laws: 100 kg and a pull of 100 N, with this food and speed.
fn cart(food: &str, v: &str) -> Value {
    let p = json!({
        "stuff": {"ore": "100 kg"}, "energy": {"food": food}, "par": {"pull": "100 N"}, "state": {"vx": v}
    });
    let q = json!({"stuff": {"ore": "10 kg"}});
    pair(p, q, json!({"drag": "50 kg s^-1"}))
}

/// Like the runner above, but what holds against it goes with the speed itself, so the speed falls to nothing and slips past it by a hair.
#[test]
fn a_cart_whose_food_runs_out_comes_to_rest_and_time_goes_on() {
    // The heat of braking warms the cart; it does not go back into the food.
    let laws = pulled_and_rubbed(json!(
        {"push": "a.pull", "along": "x", "by": "a.food", "to": "a"}
    ));
    for (tol, most) in [(World::TOLERANCE, 2000), (TIGHT, 10_000)] {
        let mut w = world(laws.clone(), &cart("1e5 J", "0 m s^-1"), tol);
        let end = go(&mut w, 1_200_000, 12);
        near(get(&end, "p", "vx"), 0.0, 1e-6);
        // 1e5 J / 100 N, and then 2 m/s x 100 kg / (50 kg/s).
        near(get(&end, "p", "x"), 1004.0, 1.0);
        let left = get(&end, "p", "food");
        assert!((0.0..1.0).contains(&left), "{left} J");
        near(warmth(&end, "q"), 1e5 - left - motion(&end, "p"), 1e-6);
        no_gaps(&end);
        assert!(w.work().0 < most, "{} steps at {tol}", w.work().0);

        // It rolls backwards with nothing to spend: the push may stop it and no more.
        let mut w = world(laws.clone(), &cart("0 J", "-0.3 m s^-1"), tol);
        let end = go(&mut w, 60_000, 6);
        near(get(&end, "p", "vx"), 0.0, 1e-6);
        // -(0.3 - 2 ln(1.15)) x 2 s with the 2 m/s at which drag and push are equal.
        near(get(&end, "p", "x"), -0.6 + 4.0 * math::ln(1.15), 1e-3);
        assert_eq!(get(&end, "p", "food"), 0.0);
        near(warmth(&end, "q") + warmth(&end, "p"), 4.5, 1e-6);
        no_gaps(&end);
        assert!(w.work().0 < most, "{} steps at {tol}", w.work().0);
    }
}

/// A push that names only its payer gives the work of braking back to it: `to` is who takes it, and without `to` that is `by`.
#[test]
fn a_push_that_brakes_and_names_only_its_payer_fills_the_payer() {
    let laws = pulled_and_rubbed(json!({"push": "a.pull", "along": "x", "by": "a.food"}));
    for tol in BOTH {
        let mut w = world(laws.clone(), &cart("0 J", "-0.3 m s^-1"), tol);
        // It stands still after 2 s x ln(1.15) = 0.2795 s.
        let end = go(&mut w, 280, 1);
        near(get(&end, "p", "vx"), 0.0, 5e-3);
        // 100 N over the way of the test above.
        near(get(&end, "p", "food"), 60.0 - 400.0 * math::ln(1.15), 0.01);
        near(warmth(&end, "p"), 0.0, 1e-6);
        no_gaps(&end);
    }
}

#[test]
fn a_push_without_a_payer_brings_two_to_one_speed_and_not_apart() {
    let laws = json!([
        {"id": "pulls", "on": ["a", "b"], "do": [
            {"push": "l.pull", "along": "x", "by": "a.food", "against": "b"}
        ]},
        {"id": "grips", "on": ["a", "b"], "do": [
            {"push": "-l.drag*(a.vx-b.vx)", "along": "x", "to": "b", "against": "b"}
        ]}
    ]);
    let thing = pair(
        json!({"stuff": {"ore": "100 kg"}, "energy": {"food": "0 J"}, "state": {"vx": "3.7 m s^-1"}}),
        json!({"stuff": {"ore": "300 kg"}, "state": {"vx": "4 m s^-1"}}),
        json!({"pull": "100 N", "drag": "50 kg s^-1"}),
    );
    for tol in BOTH {
        let mut w = world(laws.clone(), &thing, tol);
        let end = go(&mut w, 60_000, 6);
        for node in ["p", "q"] {
            near(get(&end, node, "vx"), 3.925, 1e-6);
        }
        // While it is the slower one, what holds it back pays into the food, and it spends that at once. The last of it stands in balance, so it is
        // no crumb and is not swept up.
        let food = get(&end, "p", "food");
        assert!((0.0..1e-9).contains(&food), "{food} J");
        no_gaps(&end);
        assert!(w.work().0 < 10_000, "{} steps at {tol}", w.work().0);
    }
}

#[test]
fn a_push_that_drives_and_brakes_in_turn_takes_from_one_and_warms_the_other() {
    let laws = json!([{"id": "swings", "on": ["a", "b"], "do": [
        {"push": "l.pull*cos(2*pi*w.round)", "along": "x", "by": "a.food", "to": "b"}
    ]}]);
    let thing = pair(
        json!({"stuff": {"ore": "2 kg"}, "energy": {"food": "1e4 J"}, "state": {"vx": "0 m s^-1"}}),
        json!({"stuff": {"ore": "1 kg"}}),
        json!({"pull": "20 N"}),
    );
    // v = 40/pi sin(2 pi t / 8 s): it drives for 2 s, brakes for 2 s, and the same backwards.
    let top = 40.0 / std::f64::consts::PI;
    for (tol, off) in [(World::TOLERANCE, 0.05), (TIGHT, 5e-3)] {
        let mut w = world(laws.clone(), &thing, tol);
        let quarters = [(2, top, 1.0), (4, 0.0, 1.0), (6, -top, 2.0), (8, 0.0, 2.0)];
        for (s, v, drives) in quarters {
            let end = go(&mut w, s * 1000, 5);
            near(get(&end, "p", "vx"), v, off);
            let spent = 1e4 - get(&end, "p", "food");
            near(spent, drives * top * top, 30.0 * off);
            near(warmth(&end, "q"), spent - motion(&end, "p"), 1e-6);
            near(get(&end, "p", "T"), 300.0, 1e-9);
            no_gaps(&end);
        }
    }
}

#[test]
fn heat_never_drives_but_where_the_law_says_by_what() {
    let node =
        |v: &str| json!({"stuff": {"ore": "1 kg"}, "state": {"vx": v}, "par": {"pull": "1000 N"}});
    // Turned about, friction would drive the two apart.
    let apart = json!([{"id": "rubs", "on": ["a", "b"], "do": [
        {"push": "l.drag*(a.vx-b.vx)", "along": "x", "to": "b", "against": "b"}
    ]}]);
    let thing = pair(
        node("5 m s^-1"),
        node("1 m s^-1"),
        json!({"drag": "1 kg s^-1"}),
    );
    let end = go(&mut world(apart, &thing, World::TOLERANCE), 5000, 5);
    assert_eq!((get(&end, "p", "vx"), get(&end, "q", "vx")), (5.0, 1.0));
    near(get(&end, "q", "T"), 300.0, 1e-9);
    let told = ["rubs@t.p>t.q/t#0 motion: would make motion out of heat"];
    assert_eq!(gaps(&end), told);

    // With an engine heat drives, and is used up: 1 kg at 300 K has 3e5 J.
    let engine = json!([{"id": "drives", "on": ["a"], "makes_work": "an engine", "do": [
        {"push": "a.pull", "along": "x", "by": "a"}
    ]}]);
    let thing = json!({"nodes": {"p": node("0 m s^-1")}});
    let mut w = world(engine, &thing, World::TOLERANCE);
    let end = go(&mut w, 500, 5);
    near(get(&end, "p", "vx"), 500.0, 1e-3);
    near(get(&end, "p", "T"), 175.0, 1e-3);
    for at in [700, 780, 1000] {
        let end = go(&mut w, at, 4);
        let (v, t) = (get(&end, "p", "vx"), get(&end, "p", "T"));
        near(0.5 * v * v + C * t, 3e5, 1e-3);
        assert!(t >= 0.0, "{t} K");
        // sqrt(2 x 3e5) m/s is all that there is.
        assert!(v <= 774.6, "{v} m/s");
    }
}

#[test]
fn the_heat_of_the_outside_drives_no_more_than_that_of_a_node() {
    let cart = || json!({"stuff": {"ore": "1 kg"}, "state": {"vx": "0 m s^-1"}});
    let air = json!({"outside": true, "stuff": {"ore": "1 kg"}});
    let law = |force: &str, end: &str| {
        let mut push = json!({"push": force, "along": "x"});
        push[end] = json!("b");
        json!({"id": "drives", "on": ["a", "b"], "do": [push]})
    };
    let pull = json!({"pull": "10 N"});
    let told = ["drives@t.p>t.q/t#0 motion: would make motion out of heat"];
    // With and without a temperature; as the one that pays and as the one that only takes the heat.
    for sky in [air.clone(), json!({"outside": true})] {
        for end in ["by", "to"] {
            let thing = pair(cart(), sky.clone(), pull.clone());
            let laws = json!([law("l.pull", end)]);
            let still = go(&mut world(laws, &thing, World::TOLERANCE), 5000, 5);
            assert_eq!((get(&still, "p", "vx"), get(&still, "p", "x")), (0.0, 0.0));
            assert_eq!(gaps(&still), told);

            // The same at once.
            let mut kick = law("l.pull*(1 s)", end);
            kick["event"] = json!(true);
            let mut w = world(json!([kick]), &thing, World::TOLERANCE);
            let still = go(&mut w, 1000, 2);
            assert_eq!(get(&still, "p", "vx"), 0.0);
            assert!(done(&still).is_empty(), "{:?}", done(&still));
            assert_eq!(gaps(&still), told);
        }
    }

    // Where the law says by what, it drives, and the outside pays for all of the motion.
    let mut engine = law("l.pull", "by");
    engine["makes_work"] = json!("an engine");
    let thing = pair(cart(), air, pull);
    let end = go(
        &mut world(json!([engine]), &thing, World::TOLERANCE),
        5000,
        5,
    );
    near(get(&end, "p", "vx"), 50.0, 1e-3);
    let account = end.account();
    let paid = account.iter().find(|row| row.name == "t.q.H").unwrap();
    near(-paid.amount, motion(&end, "p"), 1e-3);
    no_gaps(&end);
}

#[test]
fn a_push_on_nothing_does_nothing_and_says_so() {
    let thing = json!({"nodes": {"p": {
        "stuff": {"ore": "0 kg"}, "par": {"pull": "10 N"}, "state": {"vx": "0 m s^-1"}
    }}});
    let told = ["pulls@t.p inertia: an inertia must stay above zero"];
    let pulls = |force: &str, event: bool| {
        json!([{"id": "pulls", "on": ["a"], "event": event, "outside": "for the test", "do": [
            {"push": force, "along": "x", "by": "w"}
        ]}])
    };
    for laws in [pulls("a.pull", false), pulls("a.pull*(1 s)", true)] {
        let mut w = world(laws, &thing, World::TOLERANCE);
        for ms in [1, 10_000] {
            let end = go(&mut w, ms, 1);
            assert_eq!((get(&end, "p", "vx"), get(&end, "p", "x")), (0.0, 0.0));
            assert!(done(&end).is_empty(), "{:?}", done(&end));
            assert_eq!(gaps(&end), told);
        }
    }
}

#[test]
fn a_cart_that_runs_empty_while_it_is_pulled_gets_no_absurd_speed() {
    let laws = json!([
        {"id": "pulls", "on": ["a"], "outside": "for the test", "do": [
            {"push": "a.pull", "along": "x", "by": "w"}
        ]},
        {"id": "pours", "on": ["a", "b"], "when": "l.tied>0", "do": [
            {"move": "a.flows", "of": "ore", "from": "a", "to": "b"}
        ]}
    ]);
    let thing = pair(
        json!({"stuff": {"ore": "10 kg"}, "par": {"pull": "10 N", "flows": "1 kg s^-1"}, "state": {"vx": "0 m s^-1"}}),
        json!({"stuff": {"ore": "1 kg"}}),
        json!({"tied": "1"}),
    );
    for tol in BOTH {
        let mut w = world(laws.clone(), &thing, tol);
        // The rest keeps its speed when some of it leaves: 10 m/s x ln(10 kg / 5 kg).
        let half = go(&mut w, 5000, 5);
        close(get(&half, "p", "vx"), 10.0 * math::ln(2.0), 2e-2);
        no_gaps(&half);
        let end = go(&mut w, 60_000, 11);
        assert_eq!(get(&end, "p", "kg.ore"), 0.0);
        near(get(&end, "q", "kg.ore"), 11.0, 1e-12);
        // The last crumbs get fast, but nothing like 10 N on 1e-30 kg.
        let v = get(&end, "p", "vx");
        assert!((10.0..1e4).contains(&v), "{v} m/s");
        let told = ["pulls@t.p inertia: an inertia must stay above zero"];
        assert_eq!(gaps(&end), told);
    }
}

// ---- meeting and handing over ----

#[test]
fn two_that_grip_each_other_end_with_one_speed_and_the_rest_is_heat() {
    let laws = json!([{"id": "grips", "on": ["a", "b"], "do": [
        {"push": "-l.drag*(a.vx-b.vx)", "along": "x", "to": "b", "against": "b"}
    ]}]);
    let thing = pair(
        json!({"stuff": {"ore": "3 kg"}, "state": {"vx": "6 m s^-1"}}),
        json!({"stuff": {"ore": "1 kg"}, "state": {"vx": "-2 m s^-1"}}),
        json!({"drag": "1.5 kg s^-1"}),
    );
    for (tol, off) in [(World::TOLERANCE, 5e-3), (TIGHT, 1e-4)] {
        let mut w = world(laws.clone(), &thing, tol);
        for ms in [500, 1000, 20_000] {
            let end = go(&mut w, ms, 4);
            let (p, q) = (get(&end, "p", "vx"), get(&end, "q", "vx"));
            near(3.0 * p + q, 16.0, 1e-9);
            // The reduced mass is 0.75 kg, so the distance of the speeds falls with exp(-2 t).
            near(p - q, 8.0 * math::exp(-0.002 * ms as f64), off);
            let lost = 56.0 - motion(&end, "p") - motion(&end, "q");
            near(warmth(&end, "q"), lost, 1e-6);
            no_gaps(&end);
        }
        let end = w.look(20_000).unwrap();
        near(get(&end, "p", "vx"), 4.0, off);
        // 0.5 x 0.75 kg x (8 m/s)^2.
        near(warmth(&end, "q"), 24.0, 1e-3);
    }
}

#[test]
fn a_kg_handed_over_takes_its_speed_there_and_back() {
    let hands = |id: &str, at: &str, from: &str, to: &str| {
        json!({"id": id, "on": ["a", "b"], "every": "1000 s", "at": at, "when": "l.tied>0", "do": [
            {"move": "l.lot", "of": "ore", "from": from, "to": to}
        ]})
    };
    let laws = json!([
        hands("gives", "1 s", "a", "b"),
        hands("returns", "2 s", "b", "a")
    ]);
    let thing = pair(
        json!({"stuff": {"ore": "3 kg"}, "state": {"vx": "6 m s^-1"}}),
        json!({"stuff": {"ore": "2 kg"}, "state": {"vx": "-2 m s^-1"}}),
        json!({"lot": "1 kg", "tied": "1"}),
    );
    let mut w = world(laws, &thing, World::TOLERANCE);
    // Who gives keeps the speed; who takes has the mean.
    for (ms, p, q) in [(1500, 6.0, 2.0 / 3.0), (2500, 38.0 / 9.0, 2.0 / 3.0)] {
        let end = go(&mut w, ms, 5);
        near(get(&end, "p", "vx"), p, 1e-12);
        near(get(&end, "q", "vx"), q, 1e-12);
        let momentum = |n: &str| get(&end, n, "m") * get(&end, n, "vx");
        near(momentum("p") + momentum("q"), 14.0, 1e-11);
        let heat = warmth(&end, "p") + warmth(&end, "q");
        near(heat, 58.0 - motion(&end, "p") - motion(&end, "q"), 1e-6);
        no_gaps(&end);
    }
    assert_eq!(done(&w), [(1000, "gives"), (2000, "returns")]);
}

#[test]
fn a_rocket_gets_as_fast_as_the_mass_that_it_loses_says() {
    let laws = json!([{"id": "burns", "on": ["a", "b"], "when": "l.tied>0 and a.kg.fume>0*a.kg.fume", "do": [
        {"move": "a.flows", "of": "fume", "from": "a", "to": "b"},
        {"push": "a.flows*a.jet", "along": "x", "by": "a.food"}
    ]}]);
    let thing = pair(
        json!({
            "stuff": {"ore": "100 kg", "fume": "300 kg"}, "energy": {"food": "1e9 J"},
            "par": {"flows": "5 kg s^-1", "jet": "1000 m s^-1"}, "state": {"vx": "0 m s^-1"}
        }),
        json!({"outside": true, "stuff": {"ore": "1e9 kg"}}),
        json!({"tied": "1"}),
    );
    for (tol, speed, energy) in [(World::TOLERANCE, 1e-3, 2e-2), (TIGHT, 1e-4, 3e-3)] {
        let mut w = world(laws.clone(), &thing, tol);
        for s in [20, 40, 70] {
            let end = go(&mut w, s * 1000, 5);
            let m = get(&end, "p", "m");
            near(m, (400.0 - 5.0 * s as f64).max(100.0), 0.02);
            let v = 1000.0 * math::ln(400.0 / m);
            close(get(&end, "p", "vx"), v, speed);
            // The sum of force times speed.
            let paid = 1e6 * (400.0 - m) - 1000.0 * m * v;
            close(1e9 - get(&end, "p", "food"), paid, energy);
            // The fume has what the ship has not, and takes its own warmth along, 300 K where heat is counted from 298.15 K.
            let fume = paid - 0.5 * m * v * v + 1.85 * C * (400.0 - m);
            let account = end.account();
            let sky = account.iter().find(|row| row.name == "t.q.H").unwrap();
            close(sky.amount, fume, 3.0 * energy);
            no_gaps(&end);
        }
    }
}

// ---- turning ----

#[test]
fn a_skater_who_draws_the_arms_in_and_lets_them_out_gets_all_back() {
    let arms = |id: &str, at: &str, by: &str| {
        json!({"id": id, "on": ["a"], "every": "1000 s", "at": at, "do": [
            {"state": "a.I", "by": by, "pays": "a.held"}
        ]})
    };
    let laws = json!([
        arms("in", "1 s", "-2 kg m^2"),
        arms("out", "2 s", "2 kg m^2")
    ]);
    let thing = json!({"nodes": {"p": {
        "stuff": {"ore": "60 kg"}, "energy": {"held": "100 J"}, "state": {"I": "4 kg m^2", "spin": "3 s^-1"}
    }}});
    let mut w = world(laws, &thing, World::TOLERANCE);
    // 18 J of motion, then 36 J, then 18 J.
    for (ms, inertia, spin, held) in [(1500, 2.0, 6.0, 82.0), (2500, 4.0, 3.0, 100.0)] {
        let end = go(&mut w, ms, 3);
        assert_eq!(get(&end, "p", "I"), inertia);
        near(get(&end, "p", "spin"), spin, 1e-12);
        near(get(&end, "p", "held"), held, 1e-9);
        near(get(&end, "p", "T"), 300.0, 1e-9);
        no_gaps(&end);
    }
    // 3 s^-1 for 1 s, 6 s^-1 for 1 s, 3 s^-1 for half a second.
    let end = w.look(2500).unwrap();
    near(get(&end, "p", "turned"), 10.5, 1e-9);
}

#[test]
fn an_inertia_gets_no_smaller_than_its_payer_can_pay_for() {
    let laws = json!([{"id": "draws", "on": ["a"], "do": [
        {"state": "a.I", "by": "-a.slim", "pays": "a.held"}
    ]}]);
    let thing = json!({"nodes": {"p": {
        "stuff": {"ore": "1 kg"}, "energy": {"held": "91 J"}, "par": {"slim": "0.1 kg m^2 s^-1"},
        "state": {"I": "2 kg m^2", "spin": "3 s^-1"}
    }}});
    for tol in BOTH {
        let mut w = world(laws.clone(), &thing, tol);
        for s in 1..=40 {
            let end = go(&mut w, s * 1000, 2);
            let (inertia, spin) = (get(&end, "p", "I"), get(&end, "p", "spin"));
            let held = get(&end, "p", "held");
            // I w = 6 stays, and with 9 J + 91 J in all I cannot get below 6^2 / (2 x 100).
            assert!(held >= 0.0, "{held} J");
            assert!(inertia >= 0.18 - 1e-9, "{inertia} kg m^2");
            near(inertia * spin, 6.0, 1e-9);
            near(0.5 * inertia * spin * spin + held, 100.0, 1e-6);
        }
    }
}

#[test]
fn of_two_that_would_bring_an_inertia_to_0_only_the_first_acts() {
    let draws = |id: &str| {
        json!({"id": id, "on": ["a"], "every": "1000 s", "at": "1 s", "do": [
            {"state": "a.I", "by": "-1 kg m^2", "pays": "a.held"}
        ]})
    };
    let thing = json!({"nodes": {"p": {
        "stuff": {"ore": "1 kg"}, "energy": {"held": "100 J"}, "state": {"I": "2 kg m^2", "spin": "3 s^-1"}
    }}});
    let mut w = world(
        json!([draws("one"), draws("two")]),
        &thing,
        World::TOLERANCE,
    );
    let end = go(&mut w, 3000, 3);
    assert_eq!(get(&end, "p", "I"), 1.0);
    near(get(&end, "p", "spin"), 6.0, 1e-12);
    near(get(&end, "p", "held"), 91.0, 1e-9);
    assert_eq!(done(&w), [(1000, "one")]);
    let told = ["two@t.p inertia: an inertia must stay above zero"];
    assert_eq!(gaps(&end), told);
}

// ---- heat uphill ----

/// 100 W are pumped out of a box of 100 J/K into a room at 300 K.
fn cold_box(work: bool, makes_work: bool) -> World {
    let mut acts = vec![json!({"energy": "l.draw", "from": "a", "to": "b"})];
    if work {
        acts.push(json!({"energy": "l.work", "from": "a.held", "to": "b"}));
    }
    let mut law = json!({"id": "cools", "on": ["a", "b"], "do": acts});
    if makes_work {
        law["makes_work"] = json!("something that this book does not say");
    }
    let thing = pair(
        json!({"stuff": {"ore": "0.1 kg"}, "T": "295 K", "energy": {"held": "1e5 J"}}),
        json!({"outside": true, "stuff": {"ore": "1e6 kg"}}),
        json!({"draw": "100 W", "work": "10 W"}),
    );
    world(json!([law]), &thing, World::TOLERANCE)
}

#[test]
fn heat_goes_uphill_as_far_as_the_work_pays_for_it() {
    let told =
        "cools@t.p>t.q/t#0 uphill: would make heat run uphill without enough work to pay for it";
    // Nobody pays: it stands still.
    let end = go(&mut cold_box(false, false), 60_000, 5);
    near(get(&end, "p", "T"), 295.0, 1e-9);
    assert_eq!(gaps(&end), [told]);

    // 10 W for 100 W: down to 300 K / 1.1, after 22.3 s.
    let mut w = cold_box(true, false);
    let end = go(&mut w, 20_000, 5);
    near(get(&end, "p", "T"), 275.0, 1e-3);
    near(get(&end, "p", "held"), 1e5 - 200.0, 1e-2);
    no_gaps(&end);
    let end = go(&mut w, 60_000, 5);
    let t = get(&end, "p", "T");
    near(t, 300.0 / 1.1, 0.01);
    // What it drew and what it paid went together to the last joule.
    let spent = 1e5 - get(&end, "p", "held");
    near(spent, (295.0 - t) * 100.0 / 10.0, 1e-3);
    assert_eq!(gaps(&end), [told]);

    // Where the law says by what, the kernel asks for no work.
    let end = go(&mut cold_box(false, true), 60_000, 5);
    near(get(&end, "p", "T"), 235.0, 1e-3);
    no_gaps(&end);
}
