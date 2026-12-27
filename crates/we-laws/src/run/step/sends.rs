//! What a law sends, worked out at an instant, and whether a step is too long for it (`louder`, lines 1354-1363 of kernel.py).
use super::super::bind::ways::{Coord, Spot};
use super::super::bind::{Bound, Pulse, Send, What};
use super::super::signal::path::{length, NEAR_M};
use super::super::world::GapNote;
use super::eval::{flags, level, on_one_side, rates, refused, rest, Flags, Point, Rest};
use super::stretch::Course;
use super::Ctx;
use crate::expr::code::Code;
use crate::expr::run::run;

/// A value may change by so many steps of its carrier in one step of an island.
const STEPS_AT_ONCE: f64 = 2.5;
/// Nobody goes more than this share of the way to a sender or a hearer in one step, however large the `step` of the carrier is: else two who
/// meet could pass each other within a step.
const MOST_OF_THE_WAY: f64 = 0.25;
/// Of the most that a value has been, this share counts as its size when it is less.
const PART_OF_PEAK: f64 = 0.1;
/// A row may say so much more than it sends, as a share of what it says, before that is a gap.
const UNTOLD: f64 = 0.1;
const UNPAID: &str =
    "says more than it sends: it acts only in part, near a threshold, an empty store or 0 K";

/// The values of one send, in the order of [`Send::with`]; zeros if the law does not act at this instant. An error: one has no value here.
///
/// An `if` in them goes as it stands at the instant: [`Flags::sides`] holds only those of the rates.
pub(in crate::run) fn sent(
    at: &Point<'_>,
    law: &Bound,
    send: &Send,
    flags: &Flags,
    stack: &mut Vec<f64>,
) -> Result<Vec<f64>, Rest> {
    if !flags.on {
        return Ok(vec![0.0; send.with.len()]);
    }
    let lib = &at.ctx.book.library;
    let values = send.with.iter().map(|code| run(lib, code, at, &[], stack));
    let values: Result<Vec<f64>, _> = values.collect();
    values.map_err(|stop| rest(at.ctx, &law.key, stop))
}

/// The gap of a running row that says more than it sends. [`rates`] lets a row act only in part near a strict threshold, near the end of a store
/// and near 0 K, but what is `sent` stands as the book says it. The gap comes if a value and the part of it that the row really does differ by
/// more than [`UNTOLD`], by the rule of [`differs`]. A row that changes nothing has no part, and one that is refused sends nothing.
///
/// Where a carrier names what `adds` up, only that is an amount; what stands beside it, such as a yield, is as true of a part as of the whole.
pub(in crate::run) fn unpaid(
    at: &Point<'_>,
    law: &Bound,
    send: &Send,
    sent: &[f64],
    stack: &mut Vec<f64>,
) -> Option<GapNote> {
    if sent.iter().all(|x| *x == 0.0) {
        return None;
    }
    let part = part_done(at, law, stack)?;
    let carrier = at.ctx.book.carriers.get(&send.carrier)?;
    // Two equal sends of a law tell the same, so the first will do for both.
    let place = law.sends.iter().position(|s| s == send)?;
    let air = at.ctx.signals.air.get(&law.emitter(place));
    let mut values = carrier.sends.keys().zip(sent).enumerate();
    let too_much = values.any(|(k, (name, x))| {
        let peak = air.and_then(|a| a.peak.get(k).copied()).unwrap_or(0.0);
        let amount = carrier.adds.is_empty() || carrier.adds.contains(name);
        amount && differs(*x, part * x, peak, UNTOLD)
    });
    too_much.then(|| refused(law, "unpaid", UNPAID))
}

/// Which part of what the book says a running row does at this instant, 0 to 1: [`rates`] multiplies all flows by one factor. None: it changes
/// nothing, or is refused.
fn part_done(at: &Point<'_>, law: &Bound, stack: &mut Vec<f64>) -> Option<f64> {
    let here = flags(at, law, stack);
    let done = rates(at, law, &here, stack).ok()?;
    law.flows.iter().zip(done).find_map(|(f, done)| {
        let whole = run(&at.ctx.book.library, &f.rate, at, &[], stack).ok()?;
        // What is left of a reaction backwards within the rounding is no flow.
        let none = matches!(f.what, What::Turn { reverse: false, .. }) && whole < 0.0;
        // Below the least normal f64 the digits are lost, and with them the factor.
        (!none && whole.abs() >= f64::MIN_POSITIVE).then(|| done / whole)
    })
}

/// Do two values differ by more than `share` of the larger of them, or of a tenth of the most that it has been?
pub(in crate::run) fn differs(a: f64, b: f64, peak: f64, share: f64) -> bool {
    let size = a.abs().max(b.abs()).max(PART_OF_PEAK * peak);
    (a - b).abs() > share * size
}

/// A value that a law sends.
struct Told<'l> {
    code: &'l Code,
    /// [`super::super::signal::Air::peak`].
    peak: f64,
    /// The `step` of the carrier.
    step: f64,
}

fn told<'l>(ctx: &Ctx<'_>, law: &'l Bound) -> Vec<Told<'l>> {
    let mut out = Vec::new();
    for (i, send) in law.sends.iter().enumerate() {
        // A law that sends what cannot travel is refused with its book.
        let Some(wave) = ctx.binding.waves.get(&send.carrier) else {
            continue;
        };
        let air = ctx.signals.air.get(&law.emitter(i));
        for (k, code) in send.with.iter().enumerate() {
            let peak = air.and_then(|a| a.peak.get(k).copied());
            out.push(Told {
                code,
                peak: peak.unwrap_or(0.0),
                step: wave.step,
            });
        }
    }
    out
}

/// Does a value that a running row of the island sends change too much in this step to be told once at its end? Too much is more than 2.5 x step x max(|a|, |b|,
/// 0.1 x peak), with a and b the value at the start and at the end, `step` that of the carrier and the peak that of [`super::Ctx::signals`]. A
/// row that does not act at the start of the step is not asked, nor is a value that cannot be worked out at both ends. `before` holds
/// the conditions at the start, by place in the laws of the island.
///
/// It is asked in every step, also in one in which no store moves: what is sent may hang on a clock alone. Each `if` stays on the side on
/// which it is at the start, so a jump makes no step short: [`super::locate::locate`] finds its ms.
///
/// It is too much too if the kernel lets such a row act only at one end of the step ([`rates`]). Else who hears it would be told late that it goes on.
pub(super) fn too_much(course: &Course<'_>, before: &[Flags]) -> bool {
    let ctx = course.ctx;
    let Some(island) = ctx.binding.islands.get(course.island) else {
        return false;
    };
    let start = Point {
        ctx,
        values: course.start,
        at_ms: course.start_ms,
    };
    let end = Point {
        ctx,
        values: course.end,
        at_ms: course.start_ms.saturating_add(course.length_ms),
    };
    let mut stack = Vec::new();
    let laws = island.laws.iter().zip(before).filter(|(_, f)| f.on);
    let mut laws = laws.filter_map(|(l, f)| Some((ctx.binding.laws.get(*l)?, f)));
    laws.any(|(law, before)| {
        if law.pulse != Pulse::Running || law.sends.is_empty() {
            return false;
        }
        let changes = told(ctx, law).into_iter().any(|t| {
            on_one_side(t.code, &start, &end, &mut stack)
                .is_ok_and(|(a, b)| differs(a, b, t.peak, STEPS_AT_ONCE * t.step))
        });
        let after = flags(&end, law, &mut stack);
        changes
            || after.on
                && rates(&start, law, before, &mut stack).is_ok()
                    != rates(&end, law, &after, &mut stack).is_ok()
    })
}

/// How far somebody may go in one step who stands `r_m` from a sender or a hearer of a carrier with this `step`, m.
pub(in crate::run) fn stride(r_m: f64, step: f64) -> f64 {
    (STEPS_AT_ONCE * step).min(MOST_OF_THE_WAY) * r_m.max(NEAR_M)
}

/// Does somebody in the island go so far in this step that he could pass a sender or a hearer, or be told too late? Too far is more than his
/// [`stride`]. The middle of the step is looked at as well as its end, so that there and back is seen.
///
/// * To and from other islands: how far he goes himself, against [`super::super::signal::Signals::strides`]. Where the others are now is not asked,
///   for they may stand later when this step is worked out again after an opening. If one of them comes near while the step runs,
///   `World::ask_senders` ends it.
/// * Inside the island: how much the way between the two changes. So two who go together do not make steps short.
/// * A word that a carrier reads: as a value that is sent, with the scale of its store in place of the peak.
pub(super) fn too_far(course: &Course<'_>) -> bool {
    let ctx = course.ctx;
    let Some(island) = ctx.binding.islands.get(course.island) else {
        return false;
    };
    let ways = &island.ways;
    if ways.goers.is_empty() && ways.couples.is_empty() && ways.words.is_empty() {
        return false;
    }
    let at = |values: &[f64], spot: &Spot| {
        spot.map(|c| match c {
            Coord::Number(x) => x,
            Coord::State(s) => level(ctx, values, s),
        })
    };
    let from_to = |[ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]| [bx - ax, by - ay, bz - az];
    let start = course.start;
    let middle = course.at(course.length_ms / 2);
    let mut ends = [middle.as_slice(), course.end].into_iter();
    ends.any(|then| {
        let goes = ways.goers.iter().any(|g| {
            let gone = length(from_to(at(start, &g.spot), at(then, &g.spot)));
            let stride = ctx.signals.strides.get(&g.node);
            stride.is_some_and(|most| gone > *most)
        });
        let parts = ways.couples.iter().any(|c| {
            let way = |values: &[f64]| from_to(at(values, &c.from), at(values, &c.to));
            let old = way(start);
            length(from_to(old, way(then))) > stride(length(old), c.step)
        });
        let reads = ways.words.iter().any(|(slot, step)| {
            let scale = ctx.stores.row(*slot).map_or(0.0, |r| r.scale);
            let (a, b) = (level(ctx, start, *slot), level(ctx, then, *slot));
            differs(a, b, scale, STEPS_AT_ONCE * step)
        });
        goes || parts || reads
    })
}

/// Is something that the law sends another value at `here` than it would be if each `if` had stayed on the side on which it was at `start`?
/// Another one is one that must be told, or that there is a value on one side only.
pub(super) fn jumps(
    law: &Bound,
    start: &Point<'_>,
    here: &Point<'_>,
    stack: &mut Vec<f64>,
) -> bool {
    let ctx = here.ctx;
    told(ctx, law).into_iter().any(|t| {
        let held = on_one_side(t.code, start, here, stack);
        let is = run(&ctx.book.library, t.code, here, &[], stack);
        match (held, is) {
            (Ok((_, held)), Ok(is)) => differs(held, is, t.peak, t.step),
            (Err(_), Err(_)) => false,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => true,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// A world with one node that holds 10 J and 1e6 J, and these laws. `adds` is that of the carrier `rays`.
    fn world(laws: &Value, adds: &Value) -> World {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "held": ["J", "what is stored"], "deep": ["J", "what is stored elsewhere"],
                "full": ["1", "how full it is"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "carriers": {
                "rays": {
                    "sends": {"P": "W", "eta": "1"}, "speed": "10 m s^-1", "carries": "energy", "adds": adds
                },
                "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}
            },
            "laws": laws
        });
        let node = json!({
            "stuff": {"k1": "1 kg"}, "T": "300 K",
            "energy": {"held": "10 J", "deep": "1e6 J"}, "state": {"full": "10"}
        });
        placed(&book, &json!({"nodes": {"a": node}}))
    }

    /// A world under this book in which the thing `t` stands.
    fn placed(book: &Value, thing: &Value) -> World {
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &json!({"t": thing}).to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w
    }

    fn told(w: &World) -> Vec<String> {
        let all = w.gaps().map(|g| &g.note);
        all.map(|n| format!("{} {}: {}", n.at, n.sort, n.text))
            .collect()
    }

    fn get(w: &World, word: &str) -> f64 {
        at_node(w, "t.a", word)
    }

    fn at_node(w: &World, node: &str, word: &str) -> f64 {
        w.get(node, word).unwrap().unwrap().value
    }

    fn shines(power: &str) -> Value {
        json!({"id": "shines", "on": ["a"], "do": [
            {"send": "rays", "with": {"P": power, "eta": "1"}, "energy": power, "from": "a.held"}
        ]})
    }

    /// 1 W comes in.
    fn fills() -> Value {
        json!({"id": "fills", "on": ["a"], "do": [{"energy": "1 W", "from": "a.deep", "to": "a.held"}]})
    }

    #[test]
    fn a_row_that_hovers_at_its_threshold_says_more_than_it_sends() {
        let mut law = shines("10 W");
        law["when"] = json!("a.held>5 J");
        let w = world(&json!([law, fills()]), &json!([]));
        assert_eq!(told(&w.look(300).unwrap()), Vec::<String>::new());
        let w = w.look(20_000).unwrap();
        // The ramp is 0.01 J wide, and a tenth of it lets out what comes in.
        let held = get(&w, "held");
        assert!((5.0..5.01).contains(&held), "{held}");
        assert_eq!(told(&w), [format!("shines@t.a unpaid: {UNPAID}")]);
    }

    #[test]
    fn a_row_without_energy_that_hovers_is_told_as_well() {
        let laws = json!([
            {"id": "sounds", "on": ["a"], "when": "a.full>5", "do": [
                {"send": "hum", "with": {"v": "1"}}, {"state": "a.full", "by": "-10 s^-1"}
            ]},
            {"id": "fills", "on": ["a"], "do": [{"state": "a.full", "by": "1 s^-1"}]}
        ]);
        let w = world(&laws, &json!([])).look(20_000).unwrap();
        let full = get(&w, "full");
        assert!((5.0..5.01).contains(&full), "{full}");
        assert_eq!(told(&w), [format!("sounds@t.a unpaid: {UNPAID}")]);
    }

    #[test]
    fn a_row_that_sends_less_by_itself_says_what_it_sends() {
        // It settles near 2 J, where 1 W goes out.
        let laws = json!([shines("10 W*min(1, a.held/20 J)"), fills()]);
        let w = world(&laws, &json!([])).look(100_000).unwrap();
        let held = get(&w, "held");
        assert!((1.9..2.3).contains(&held), "{held}");
        assert_eq!(told(&w), Vec::<String>::new());
    }

    #[test]
    fn what_is_no_amount_is_as_true_of_a_part() {
        // The power falls with the store, and what is missing of it at the end is less than anybody is told. The yield stays 1.
        let run = |adds: Value| {
            let w = world(&json!([shines("a.held*0.1 s^-1")]), &adds);
            let w = w.look(100_000).unwrap();
            assert!(get(&w, "held") < 0.1);
            told(&w)
        };
        assert_eq!(run(json!(["P"])), Vec::<String>::new());
        // Where the carrier does not say which of them is an amount, each may be one.
        assert_eq!(run(json!([])), [format!("shines@t.a unpaid: {UNPAID}")]);
    }

    /// `t.p` sends the hum with this law and `t.q` hears it; m3 keeps what it felt when that rose above 0.5.
    fn heard(sends: &Value, moves: &Value, feel: &Value, reads: &Value, thing: &Value) -> World {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {
                "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                "vx": ["m s^-1", "how fast it goes east"], "loud": ["1", "how loud it is"],
                "lean": ["1", "a number that the hum reads"], "kept": ["1", "what was felt"]
            },
            "carriers": {
                "hum": {"sends": {"v": "1"}, "speed": "1e6 m s^-1", "reads": reads, "feel": {"near": feel}}
            },
            "laws": [sends, moves, {
                "id": "m3", "on": ["a"], "event": true, "when": "a.gets.hum.near>0.5",
                "do": [{"state": "a.kept", "by": "a.gets.hum.near"}]
            }]
        });
        placed(&book, thing)
    }

    /// When m3 happened.
    fn kept_at(w: &World) -> Vec<i64> {
        let events = w.events().iter().filter(|e| e.law == "m3");
        events.map(|e| e.at_ms).collect()
    }

    fn lasting() -> Value {
        json!({"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]})
    }

    /// Two who stand still, 10 m apart. The hum is felt as loud as `lean` of one of them says, which runs evenly.
    fn leaning(sends: &Value, letter: &str, from: f64, by: f64) -> World {
        let mut p = json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m", "loud": "1"}});
        let mut q = json!({"par": {"x": "10 m", "y": "0 m", "z": "0 m"}, "state": {"kept": "0"}});
        let whose = if letter == "a" { &mut p } else { &mut q };
        whose["state"]["lean"] = json!(from.to_string());
        let leans = json!({"id": "m2", "on": ["a"], "do": [{"state": "a.lean", "by": format!("{by} s^-1")}]});
        let read = format!("{letter}.lean");
        let feel = json!(format!("v*{read}"));
        let reads = json!({ read: "1" });
        let thing = json!({"nodes": {"p": p, "q": q}});
        heard(sends, &leans, &feel, &reads, &thing)
    }

    #[test]
    fn a_word_that_a_carrier_reads_makes_steps_short_while_it_changes() {
        // Nothing else happens, so nothing else makes a step short.
        for letter in ["a", "b"] {
            for (from, by) in [(1.0, 0.1), (100.0, -0.1)] {
                let mut w = leaning(&lasting(), letter, from, by);
                for s in 1..=990 {
                    w.run_to(s * 1000).unwrap();
                    let is = from + by * s as f64;
                    let felt = at_node(&w, "t.q", "gets.hum.near");
                    // Not told of a tenth, and then one step of a quarter, each of the larger value: 1 / (0.9 x 0.75).
                    let off = felt.max(is) / felt.min(is);
                    assert!(off < 1.49, "{letter}.lean {is} felt as {felt} at {s} s");
                }
                assert!(w.work().0 < 1000, "{} steps", w.work().0);
                assert_eq!(told(&w), Vec::<String>::new());
            }
        }
    }

    #[test]
    fn a_pulse_is_felt_with_the_word_of_its_instant() {
        let calls = json!({
            "id": "m1", "on": ["a"], "every": "10000 s", "at": "500 s",
            "do": [{"send": "hum", "with": {"v": "a.loud"}}]
        });
        let mut w = leaning(&calls, "b", 1.0, 0.1);
        w.run_to(499_999).unwrap();
        // No lasting hum makes its steps short: the one in which the hearer is began long before.
        let q = w.island_of("t.q").unwrap();
        assert!(w.pace(q).unwrap().at_ms < 400_000);
        w.run_to(600_000).unwrap();
        assert_eq!(kept_at(&w), [500_001]);
        // 1 and 0.1 in each of 500 s.
        let kept = at_node(&w, "t.q", "kept");
        assert!((kept - 51.0).abs() < 1e-6, "{kept}");
        assert_eq!(told(&w), Vec::<String>::new());
    }

    #[test]
    fn two_of_one_island_who_pass_each_other_are_heard() {
        // One law moves q alone, or both. They start 5 km apart and pass at 1 m. More than 0.5 is felt within 20 m.
        let one = json!([{"state": "b.x", "by": "a.vx"}]);
        let both = json!([{"state": "a.x", "by": "-a.vx"}, {"state": "b.x", "by": "a.vx"}]);
        for (moves, speed, p) in [
            (
                one,
                1,
                json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m", "vx": "1 m s^-1", "loud": "1"}}),
            ),
            (
                both,
                2,
                json!({
                    "par": {"y": "0 m", "z": "0 m", "vx": "1 m s^-1", "loud": "1"}, "state": {"x": "0 m"}
                }),
            ),
        ] {
            let q =
                json!({"par": {"y": "1 m", "z": "0 m"}, "state": {"x": "-5000 m", "kept": "0"}});
            let thing = json!({"nodes": {"p": p, "q": q}, "links": [{"a": "p", "b": "q"}]});
            let moves = json!({"id": "m2", "on": ["a", "b"], "do": moves});
            let mut w = heard(&lasting(), &moves, &json!("v*(10 m/r)"), &json!({}), &thing);
            assert_eq!(w.island_of("t.p"), w.island_of("t.q"));
            w.run_to(10_000_000 / speed).unwrap();
            let at = kept_at(&w);
            let [once] = at[..] else {
                panic!("{at:?}");
            };
            let (near_ms, meet_ms) = (4_980_000 / speed, 5_000_000 / speed);
            assert!((near_ms..meet_ms).contains(&once), "{once}");
            // Now they are 5 km apart again, and it is felt so: a tenth and one step of a quarter late at most.
            let share = at_node(&w, "t.q", "gets.hum.near") / (10.0 / 5000.0);
            assert!((0.999..1.4).contains(&share), "{share}");
            assert!(w.work().0 < 1000, "{} steps", w.work().0);
            assert_eq!(told(&w), Vec::<String>::new());
        }
    }
}
