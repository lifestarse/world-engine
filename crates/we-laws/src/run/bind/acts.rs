//! What each action of a law moves at one place (`act`, `box`, `two`, `carry` in `World.build` of kernel.py).
//!
//! In each function all that a place may lack is asked for before the first failure is given back, so that the list of
//! lacking words becomes whole.
use super::super::gauge::{Gauge, Warmth};
use super::super::store::SlotId;
use super::super::T0;
use super::build::Way;
use super::draft::{Draft, Side, Task};
use super::scope::{used_up, PlaceScope, Want};
use super::{push, HeatPass, Part, Send, What};
use crate::book::scope::has_tag;
use crate::book::{Act, End, Grain, Kind};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::{compile, Expr};
use std::collections::{BTreeMap, BTreeSet};

/// What the reaction uses up and is no gas must have a store in `a`; else the law sleeps.
pub(super) fn reactants(s: &mut PlaceScope<'_>) -> Result<()> {
    let Some(r) = s.reaction else {
        return Ok(());
    };
    let mut fault = None;
    for (kind, _) in used_up(s.book, r) {
        fault = held(s, "a", kind).err().or(fault);
    }
    fault.map_or(Ok(()), Err)
}

pub(super) fn act(s: &mut PlaceScope<'_>, a: &Act, d: &mut Draft) -> Result<()> {
    match a {
        Act::Energy { amount, from, to } => energy(s, d, amount, from, to),
        Act::Move {
            amount,
            of,
            from,
            to,
            by,
        } => moves(s, d, amount, of, (from, to), by.as_ref()),
        Act::Turn { amount, gas } => turn(s, d, amount, gas),
        Act::State {
            letter,
            word,
            by,
            pays,
        } => state(s, d, (letter, word), by, pays.as_ref()),
        Act::Push {
            force,
            along,
            of,
            by,
            to,
            against,
        } => {
            let ends = (by.as_ref(), to.as_ref());
            push::push(s, d, force, along, of, ends, against.as_deref())
        }
        Act::Send {
            carrier,
            with,
            energy,
        } => send(s, d, carrier, with, energy.as_ref()),
    }
}

/// A signal. The energy that goes with it leaves its store as in [`energy`] and waits in the account of what is under way.
fn send(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    carrier: &str,
    with: &BTreeMap<String, Expr>,
    joules: Option<&(Expr, End)>,
) -> Result<()> {
    let mut fault = None;
    let mut values = Vec::new();
    for e in with.values() {
        match rate(s, e).and_then(Code::new) {
            Ok(code) => values.push(code),
            Err(e) => fault = Some(e),
        }
    }
    if let Some((amount, from)) = joules {
        energy(s, d, amount, from, &End::Carrier(carrier.to_string()))?;
    }
    if let Some(e) = fault {
        return Err(e);
    }
    d.sends.push(Send {
        carrier: carrier.to_string(),
        with: values,
    });
    Ok(())
}

pub(super) fn rate(s: &mut PlaceScope<'_>, e: &Expr) -> Result<Vec<Op>> {
    Ok(compile(&e.node, s)?.0.ops().to_vec())
}

/// The store of a kind that must be there.
fn held(s: &mut PlaceScope<'_>, letter: &str, kind: &str) -> Result<SlotId> {
    match s.spot(letter)?.stuff.get(kind) {
        Some(x) => Ok(*x),
        None => Err(s.lacking(format!("{letter}.kg.{kind}"))),
    }
}

/// The store of a kind that is made if it is not there.
fn room_for(s: &mut PlaceScope<'_>, letter: &str, kind: &str) -> Result<SlotId> {
    let spot = s.spot(letter)?;
    match spot.stuff.get(kind) {
        Some(x) => Ok(*x),
        None => Err(s.wanting(Want::Kind {
            node: spot.name.clone(),
            kind: kind.to_string(),
        })),
    }
}

/// A giver or a taker of energy.
pub(super) fn end(s: &mut PlaceScope<'_>, e: &End) -> Result<Side> {
    match e {
        End::World => Ok(Side::Energy(format!("~out.E.given/{}", s.law.id))),
        End::Carrier(id) => Ok(Side::Energy(format!("~out.E.under way/{id}"))),
        End::Node(letter) => Ok(Side::Store(s.spot(letter)?.heat)),
        End::Store { letter, store } => {
            let spot = s.spot(letter)?;
            if let Some(x) = spot.energy.get(store) {
                return Ok(Side::Store(*x));
            }
            if s.book.settings.fields.contains(store) {
                return Err(s.wanting(Want::Field {
                    node: spot.name.clone(),
                    field: store.clone(),
                }));
            }
            Err(s.lacking(format!("{letter}.{store}")))
        }
    }
}

/// The heat of a letter, or for None the account of what the outside gives.
pub(super) fn heat_of(s: &mut PlaceScope<'_>, letter: Option<&str>) -> Result<Side> {
    match letter {
        Some(l) => Ok(Side::Store(s.spot(l)?.heat)),
        None => Ok(Side::Energy(format!("~out.E.given/{}", s.law.id))),
    }
}

/// The letter of the node of an end.
fn letter_of(e: &End) -> Option<&str> {
    match e {
        End::Node(letter) | End::Store { letter, .. } => Some(letter),
        End::Carrier(_) | End::World => None,
    }
}

/// Notes that `what` goes between two nodes, if the law names its path.
fn way(s: &mut PlaceScope<'_>, d: &mut Draft, from: &End, to: &End, what: &str) -> Result<()> {
    let law = s.law;
    let (Some(a), Some(b), Some(path)) = (letter_of(from), letter_of(to), &law.path) else {
        return Ok(());
    };
    let (a, b) = (&s.spot(a)?.name, &s.spot(b)?.name);
    if a != b {
        d.ways.push(Way {
            one: a.min(b).clone(),
            other: a.max(b).clone(),
            what: what.to_string(),
            path: path.clone(),
        });
    }
    Ok(())
}

fn energy(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    amount: &Expr,
    from: &End,
    to: &End,
) -> Result<()> {
    let (giver, taker) = (end(s, from), end(s, to));
    let (hot, cold) = (warmth(s, from), warmth(s, to));
    let rate = Code::new(rate(s, amount)?)?;
    let (giver, taker, hot, cold) = (giver?, taker?, hot?, cold?);
    way(s, d, from, to, "heat")?;
    if hot.is_some() || cold.is_some() {
        let sent = matches!(to, End::Carrier(_));
        d.heat.push(HeatPass {
            flow: d.flows.len(),
            from: hot,
            to: cold,
            free: s.law.makes_work.is_some() || sent,
            sent,
        });
    }
    let pair = Task::Pair {
        from: giver,
        to: taker,
        grain: Grain::Fine,
    };
    d.flows.push((rate, true, pair));
    Ok(())
}

/// The temperature of an end that is the heat of a node.
fn warmth(s: &mut PlaceScope<'_>, e: &End) -> Result<Option<Code>> {
    match e {
        End::Node(letter) => Ok(Some(Code::new(s.of_node(letter, "T")?)?)),
        _ => Ok(None),
    }
}

/// Which way an amount flows. Above 0 it goes on, as the law says it; below 0 it goes back, and then the end that the law
/// calls the taker is the one that gives.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Course {
    On,
    Back,
}

/// What one unit of a kind brings with it at the temperature of a letter, J: h + c_p (T - T0).
///
/// The law needs the temperature of the letter that gives when the amount goes on; without it the law sleeps. The letter that
/// gives only when the amount goes back may be empty: the law rests at the instants at which something is asked of it.
fn content(s: &mut PlaceScope<'_>, kind: &Kind, letter: &str, course: Course) -> Result<Vec<Op>> {
    let mut ops = vec![Op::Const(kind.h)];
    if kind.c_p != 0.0 {
        ops.push(Op::Const(kind.c_p));
        match course {
            Course::On => ops.extend(s.of_node(letter, "T")?),
            Course::Back => {
                let (book, spot) = (s.book, s.spot(letter)?);
                let make = || Gauge::Temperature(Warmth::of(book, spot));
                let name = format!("{} T", spot.name);
                ops.push(Op::Slot(s.gauges.number(&name, make)?));
            }
        }
        ops.extend([Op::Const(T0), Op::Sub, Op::Mul, Op::Add]);
    }
    Ok(ops)
}

/// The amount `rate` with `on` done to it where it is not below 0, else with `back`. Both take the amount from the stack and leave
/// one number. The branch that is not taken is not worked out.
fn by_course(rate: &[Op], on: Vec<Op>, back: Vec<Op>) -> Result<Vec<Op>> {
    let mut ops = rate.to_vec();
    if on == back {
        ops.extend(on);
        return Ok(ops);
    }
    let jump = |n: usize| {
        u16::try_from(n)
            .map_err(|_| LawsError::why(format!("is too long: a jump over {n} operations")))
    };
    ops.extend_from_slice(rate);
    // No `if` of the law: the way is that of each instant, not that of the start of the step.
    ops.push(Op::SkipIfBelow(jump(on.len() + 1)?));
    ops.extend(on);
    ops.push(Op::Skip(jump(back.len())?));
    ops.extend(back);
    Ok(ops)
}

/// Makes of an amount of all kinds with a tag that of one kind: by its share of what is there at the letter.
fn share(s: &mut PlaceScope<'_>, kind: &Kind, tag: &str, letter: &str) -> Result<Vec<Op>> {
    let mut ops = s.of_node(letter, &format!("kg.{}", kind.id))?;
    ops.push(Op::Mul);
    ops.extend(s.of_node(letter, &format!("kg.{tag}"))?);
    ops.extend([Op::Const(1e-30), Op::Add, Op::Div]);
    Ok(ops)
}

fn has_content(kind: &Kind) -> bool {
    kind.h != 0.0 || kind.c_p != 0.0
}

fn moves(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    amount: &Expr,
    of: &str,
    (from, to): (&End, &End),
    by: Option<&End>,
) -> Result<()> {
    let book = s.book;
    // Asked for in any case, so that a word that it lacks is told.
    let pays = by.map_or(Ok(()), |e| end(s, e).map(drop));
    let side = |e: &End| match e {
        End::World => Ok(None),
        End::Node(letter) => Ok(Some(letter.clone())),
        End::Store { .. } | End::Carrier(_) => {
            Err(LawsError::why(format!("{of} is moved from node to node")))
        }
    };
    let (giver, taker) = (side(from)?, side(to)?);
    let ends = (giver.as_deref(), taker.as_deref());
    let rate = rate(s, amount);

    if let Some(kind) = book.kinds.get(of) {
        let made = carry(s, d, kind, ends, rate, None, by);
        pays.and(made)?;
    } else {
        let Some(giver) = ends.0 else {
            return Err(LawsError::why(format!(
                "says only the tag {of} of what comes from the outside; name the kind"
            )));
        };
        let tagged = |id: &&String| book.kinds.get(*id).is_some_and(|k| has_tag(k, of));
        let mut ids: BTreeSet<&String> = s.spot(giver)?.stuff.keys().filter(tagged).collect();
        if ids.is_empty() {
            return Err(s.lacking(format!("{giver}.kg.{of}")));
        }
        // What only the taker has can come back.
        if let Some(taker) = ends.1 {
            ids.extend(s.spot(taker)?.stuff.keys().filter(tagged));
        }
        let mut fault = pays.err();
        for kind in ids.into_iter().filter_map(|id| book.kinds.get(id)) {
            let made = carry(s, d, kind, ends, rate.clone(), Some(of), by);
            fault = made.err().or(fault);
        }
        if let Some(e) = fault {
            return Err(e);
        }
    }
    way(s, d, from, to, of)
}

/// One kind goes from a letter (None: the outside) to another and takes its heat along. With a tag `rate` is the amount of all kinds
/// that have it, and this one goes by its share. Height and motion go along ([`push::heights`], [`push::loads`]); where the height
/// of only one of the two nodes is known, nothing goes ([`push::counted`]).
///
/// Temperature and share are those of the side that gives, which is the taker of the law while the amount is below 0. What comes
/// from the outside is like what is at the letter to which it comes.
fn carry(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    kind: &Kind,
    (giver, taker): (Option<&str>, Option<&str>),
    rate: Result<Vec<Op>>,
    tag: Option<&str>,
    by: Option<&End>,
) -> Result<()> {
    let account = Side::Kind(format!("~out.M.given/{}/{}", s.law.id, kind.id), kind.grain);
    // Who gives when the amount goes on, and who when it goes back.
    let (from, to, first, last) = match (giver, taker) {
        (Some(a), Some(b)) => {
            // Of the kinds with a tag the giver need not have each.
            let from = match tag {
                Some(_) => room_for(s, a, &kind.id),
                None => held(s, a, &kind.id),
            };
            let to = room_for(s, b, &kind.id);
            (from.map(Side::Store), to.map(Side::Store), a, b)
        }
        (Some(a), None) => {
            let from = held(s, a, &kind.id).map(Side::Store);
            (from, Ok(account), a, a)
        }
        (None, Some(b)) => {
            let to = room_for(s, b, &kind.id).map(Side::Store);
            (Ok(account), to, b, b)
        }
        (None, None) => {
            return Err(LawsError::why(format!(
                "moves {} from the outside to the outside",
                kind.id
            )))
        }
    };
    let brings = match has_content(kind) {
        true => content(s, kind, first, Course::On).map(Some),
        false => Ok(None),
    };
    let carried = match (giver, taker) {
        (Some(a), Some(b)) if kind.kg != 0.0 => push::counted(s, a, b),
        _ => Ok(Vec::new()),
    };
    let (from, to, brings, rate, carried) = (from?, to?, brings?, rate?, carried?);
    let (mut on, mut back) = (Vec::new(), Vec::new());
    if let Some(tag) = tag {
        on = share(s, kind, tag, first)?;
        back = share(s, kind, tag, last)?;
    }
    let pair = Task::Pair {
        from,
        to,
        grain: kind.grain,
    };
    let amount = by_course(&rate, on.clone(), back.clone())?;
    let flow = d.flows.len();
    d.flows
        .push((Code::new(amount.clone())?, tag.is_none(), pair));
    if let Some(brings) = brings {
        let returns = match first == last {
            true => brings.clone(),
            false => content(s, kind, last, Course::Back)?,
        };
        for (way, heat) in [(&mut on, brings), (&mut back, returns)] {
            way.extend(heat);
            way.push(Op::Mul);
        }
        let ops = by_course(&rate, on, back)?;
        let pair = Task::Pair {
            from: heat_of(s, giver)?,
            to: heat_of(s, taker)?,
            grain: Grain::Fine,
        };
        d.flows.push((Code::new(ops)?, true, pair));
    }
    if kind.kg != 0.0 {
        push::loads(s, d, flow, &amount, kind.kg, (giver, taker))?;
        if let (Some(a), Some(b)) = (giver, taker) {
            push::heights(s, d, (&amount, kind.kg), (a, b), carried, by)?;
        }
    }
    Ok(())
}

/// A turnover of the reaction. Gases of another node take their heat, motion and height along as in [`carry`].
///
/// A turn has no `by`, so nobody pays when they rise: then the law does nothing and says so ([`super::Bound::lifts`]).
/// It does nothing either where the height of only one of the two nodes is known ([`push::counted`]).
fn turn(s: &mut PlaceScope<'_>, d: &mut Draft, amount: &Expr, gas: &str) -> Result<()> {
    let book = s.book;
    let Some(r) = s.reaction else {
        return Err(LawsError::why("turn needs r in \"on\""));
    };
    let mut kinds = Vec::new();
    for (id, n) in &r.turn {
        let Some(kind) = book.kinds.get(id) else {
            return Err(LawsError::why(format!("unknown kind {id}")));
        };
        kinds.push((kind, *n));
    }
    let mut fault = None;
    let mut parts = Vec::new();
    for (kind, n) in &kinds {
        let slot = match (kind.gas, *n < 0.0) {
            (true, _) => room_for(s, gas, &kind.id),
            (false, true) => held(s, "a", &kind.id),
            (false, false) => room_for(s, "a", &kind.id),
        };
        match slot {
            Ok(slot) => parts.push(Part {
                slot,
                n: *n,
                grain: kind.grain,
                kg: kind.kg,
            }),
            Err(e) => fault = Some(e),
        }
    }

    // Gases that belong to another node take their heat out of `a`, or bring it.
    let apart = s.spot("a")?.name != s.spot(gas)?.name;
    let kg_over = if apart { mass_over(&kinds) } else { 0.0 };
    kinds.retain(|(k, _)| apart && k.gas && has_content(k));
    let brings = gases_bring(s, &kinds, gas, Course::On);
    let carried = match kg_over != 0.0 {
        true => push::counted(s, "a", gas),
        false => Ok(Vec::new()),
    };
    let rate = rate(s, amount)?;
    if let Some(e) = fault {
        return Err(e);
    }
    let (brings, carried) = (brings?, carried?);
    let turned = What::Turn {
        parts,
        reverse: r.reverse,
    };
    let code = Code::new(rate.clone())?;
    let flow = d.flows.len();
    d.flows.push((code, true, Task::Ready(turned)));
    if !kinds.is_empty() {
        let returns = match r.reverse {
            true => gases_bring(s, &kinds, gas, Course::Back)?,
            false => brings.clone(),
        };
        let ops = by_course(&rate, brings, returns)?;
        let pair = Task::Pair {
            from: heat_of(s, Some("a"))?,
            to: heat_of(s, Some(gas))?,
            grain: Grain::Fine,
        };
        d.flows.push((Code::new(ops)?, true, pair));
    }
    if kg_over != 0.0 {
        push::loads(s, d, flow, &rate, kg_over, (Some("a"), Some(gas)))?;
        push::heights(s, d, (&rate, kg_over), ("a", gas), carried, None)?;
    }
    Ok(())
}

/// The kg that go from `a` to the node of the gases for one unit of turnover: what the gases gain. If only gases have a mass, nothing
/// goes over; what their sum is off then, and a rest of rounding, is no mass on its way.
fn mass_over(kinds: &[(&Kind, f64)]) -> f64 {
    let (mut over, mut stays, mut size) = (0.0f64, false, 0.0f64);
    for (kind, n) in kinds {
        let kg = kind.kg * n;
        size += kg.abs();
        if kind.gas {
            over += kg;
        } else {
            stays |= kg != 0.0;
        }
    }
    if stays && over.abs() > 1e-12 * size {
        over
    } else {
        0.0
    }
}

/// Makes of a turnover the heat that goes from `a` to the node of the gases: the sum of n (h + c_p (T - T0)). What is made has the
/// temperature of `a`, what is used up that of its own node; a turn that runs back makes what it else uses up.
fn gases_bring(
    s: &mut PlaceScope<'_>,
    gases: &[(&Kind, f64)],
    gas: &str,
    course: Course,
) -> Result<Vec<Op>> {
    let mut ops: Vec<Op> = Vec::new();
    let mut fault = None;
    for (kind, n) in gases {
        let made = (*n > 0.0) == (course == Course::On);
        match content(s, kind, if made { "a" } else { gas }, course) {
            Ok(one) => {
                let first = ops.is_empty();
                ops.push(Op::Const(*n));
                ops.extend(one);
                ops.push(Op::Mul);
                if !first {
                    ops.push(Op::Add);
                }
            }
            Err(e) => fault = Some(e),
        }
    }
    ops.push(Op::Mul);
    fault.map_or(Ok(ops), Err)
}

fn state(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    (letter, word): (&str, &str),
    by: &Expr,
    pays: Option<&End>,
) -> Result<()> {
    let slot = state_of(s, letter, word);
    let rate = rate(s, by);
    // Asked for in any case, so that a word that the payer lacks is told; without a rate the draft is thrown away.
    let known = rate.as_deref().unwrap_or_default();
    let spins = push::spins(s, d, (letter, word), known, pays);
    let (slot, rate, spins) = (slot?, rate?, spins?);
    d.flows
        .push((Code::new(rate)?, false, Task::State { slot, spins }));
    Ok(())
}

/// The state that a law changes.
fn state_of(s: &mut PlaceScope<'_>, letter: &str, word: &str) -> Result<SlotId> {
    if letter == "l" {
        return s.link_state(word);
    }
    let spot = s.spot(letter)?;
    // A word in J may be a plain state at one node and a store of energy at another, so only the place can tell.
    if spot.energy.contains_key(word) {
        return Err(LawsError::why(format!(
            "{letter}.{word} is conserved or follows from what is conserved; use energy, move or turn with a giver and a taker"
        )));
    }
    let Some(slot) = spot.state.get(word) else {
        return Err(s.lacking(format!("{letter}.{word}")));
    };
    if spot.outside {
        return Err(LawsError::why(format!(
            "{}.{word} is outside; nothing changes it",
            spot.name
        )));
    }
    Ok(*slot)
}

#[cfg(test)]
mod tests {
    use crate::{check, Sources, World};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// The world after so many seconds, with the thing `t` in it: `a` and `b` with one link.
    fn after(seconds: i64, act: Value, a: Value, b: Value) -> World {
        let w = ran(seconds, act, json!({"k1": -1, "g1": 1}), a, b);
        assert_eq!(w.gaps().count(), 0);
        w
    }

    /// The same with this reaction, and there may be gaps.
    fn ran(seconds: i64, act: Value, turn: Value, a: Value, b: Value) -> World {
        let turns = act.get("turn").is_some();
        let on = if turns {
            vec!["a", "b", "r"]
        } else {
            vec!["a", "b"]
        };
        let mut book = json!({
            "world": {"T_air": "300 K", "g": "10 m s^-2"},
            "cycles": {"round": "1000 s"},
            "fields": ["height"],
            "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
            "words": {"pump": ["kg s^-1", "what is pumped"], "z": ["m", "height"]},
            "kinds": {
                "k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "tags": ["loose"]},
                "k2": {"of": {"e": 1}, "c_p": "500 J kg^-1 K^-1", "tags": ["loose"]},
                "g1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "gas": true, "M": "0.05 kg mol^-1"},
                "g2": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1", "gas": true, "M": "0.05 kg mol^-1"}
            },
            "laws": [{"id": "l1", "on": on, "do": [act]}]
        });
        if turns {
            book["reactions"] = json!([{"id": "r1", "by": ["l1"], "turn": turn, "reverse": true}]);
        }
        let link = json!({"a": "a", "b": "b", "par": {"pump": "0.01 kg s^-1"}});
        let thing = json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &thing.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), 0.001).unwrap();
        w.place("t", &c.things["t"]).unwrap();
        w.run_to(seconds * 1000).unwrap();
        assert!(w.books().unwrap().is_zero());
        w
    }

    fn near(w: &World, node: &str, word: &str, want: f64) {
        let got = w.get(&format!("t.{node}"), word).unwrap().unwrap().value;
        assert!(
            (got - want).abs() < 0.05,
            "{node}.{word}: {got} is not {want}"
        );
    }

    fn moves(amount: &str, of: &str) -> Value {
        json!({"move": amount, "of": of, "from": "a", "to": "b"})
    }

    fn holds(stuff: Value, t: &str) -> Value {
        json!({"stuff": stuff, "T": t})
    }

    #[test]
    fn what_flows_back_has_the_heat_of_the_side_that_gives() {
        let (a, b) = (
            holds(json!({"k1": "10 kg"}), "400 K"),
            holds(json!({"k1": "10 kg"}), "300 K"),
        );
        let w = after(500, moves("-l.pump", "k1"), a, b);
        near(&w, "a", "kg.k1", 15.0);
        near(&w, "a", "T", (10.0 * 400.0 + 5.0 * 300.0) / 15.0);
        near(&w, "b", "T", 300.0);
    }

    #[test]
    fn a_flow_that_turns_round_changes_the_side_that_gives() {
        // In the first quarter of the round some goes over; in the second it comes back, mixed with what was there.
        // An `if` in the amount keeps its side for a step; the way of the flow does not.
        for lot in ["5", "if(a.T>1 K, 5, 4)"] {
            let (a, b) = (
                holds(json!({"k1": "10 kg"}), "400 K"),
                holds(json!({"k1": "10 kg"}), "300 K"),
            );
            let amount = format!("{lot}*l.pump*cos(2*pi*w.round)");
            let w = after(500, moves(&amount, "k1"), a, b);
            let over = 50.0 / std::f64::consts::TAU;
            let mixed = (10.0 * 300.0 + over * 400.0) / (10.0 + over);
            near(&w, "a", "kg.k1", 10.0);
            near(&w, "b", "T", mixed);
            near(&w, "a", "T", ((10.0 - over) * 400.0 + over * mixed) / 10.0);
        }
    }

    #[test]
    fn what_flows_back_by_a_tag_has_the_shares_of_the_side_that_gives() {
        // Of k2 there is nothing in a.
        let (a, b) = (
            holds(json!({"k1": "10 kg"}), "400 K"),
            holds(json!({"k1": "2 kg", "k2": "6 kg"}), "300 K"),
        );
        let w = after(100, moves("-l.pump", "loose"), a, b);
        near(&w, "a", "kg.k1", 10.25);
        near(&w, "a", "kg.k2", 0.75);
        near(&w, "b", "kg.k1", 1.75);
        near(&w, "b", "kg.k2", 5.25);
        near(&w, "b", "T", 300.0);
        let (old, new) = (10.0 * 1000.0, 0.25 * 1000.0 + 0.75 * 500.0);
        near(&w, "a", "T", (old * 400.0 + new * 300.0) / (old + new));
    }

    #[test]
    fn an_empty_taker_stops_only_what_would_come_out_of_it() {
        for b in [json!({}), json!({"outside": true})] {
            let a = holds(json!({"k1": "10 kg"}), "400 K");
            let w = after(100, moves("l.pump", "k1"), a.clone(), b.clone());
            near(&w, "a", "kg.k1", 9.0);
            near(&w, "a", "T", 400.0);
            let w = after(100, moves("-l.pump", "k1"), a, b);
            near(&w, "a", "kg.k1", 10.0);
            near(&w, "a", "T", 400.0);
        }
    }

    #[test]
    fn a_turn_that_runs_back_takes_the_gas_at_its_own_temperature() {
        let (a, b) = (
            holds(json!({"k1": "10 kg"}), "400 K"),
            holds(json!({"g1": "2 kg"}), "300 K"),
        );
        let w = after(100, json!({"turn": "-l.pump", "gas": "b"}), a, b);
        near(&w, "a", "kg.k1", 11.0);
        near(&w, "a", "T", (10.0 * 400.0 + 300.0) / 11.0);
        near(&w, "b", "kg.g1", 1.0);
        near(&w, "b", "T", 300.0);
    }

    /// The node with a height, m.
    fn high(mut node: Value, z: &str) -> Value {
        node["par"] = json!({"z": z});
        node
    }

    fn solid() -> Value {
        holds(json!({"k1": "10 kg"}), "400 K")
    }

    fn gas() -> Value {
        holds(json!({"g1": "2 kg"}), "300 K")
    }

    #[test]
    fn the_gas_of_a_turn_that_falls_warms_where_it_lands() {
        let kg = |w: &World, node: &str, kind: &str| {
            let got = w.get(&format!("t.{node}"), &format!("kg.{kind}"));
            got.unwrap().unwrap().value
        };
        // 1 kg falls by 1000 m: 10 kJ.
        let on = json!({"turn": "l.pump", "gas": "b"});
        let w = after(100, on, high(solid(), "1000 m"), high(gas(), "0 m"));
        let fell = kg(&w, "b", "g1") - 2.0;
        near(&w, "a", "kg.k1", 9.0);
        near(&w, "a", "height", -fell * 1e4);
        near(&w, "a", "T", 400.0);
        near(&w, "b", "T", (2.0 * 300.0 + fell * 410.0) / (2.0 + fell));

        // It runs back: the gas comes down to a.
        let back = json!({"turn": "-l.pump", "gas": "b"});
        let w = after(100, back, high(solid(), "0 m"), high(gas(), "1000 m"));
        let fell = kg(&w, "a", "k1") - 10.0;
        near(&w, "b", "kg.g1", 1.0);
        near(&w, "b", "height", -fell * 1e4);
        near(&w, "b", "T", 300.0);
        near(&w, "a", "T", (10.0 * 400.0 + fell * 310.0) / (10.0 + fell));
    }

    #[test]
    fn a_turn_whose_gas_rises_does_nothing_and_says_so() {
        for (rate, a, b) in [("l.pump", "0 m", "1000 m"), ("-l.pump", "1000 m", "0 m")] {
            let act = json!({"turn": rate, "gas": "b"});
            let turn = json!({"k1": -1, "g1": 1});
            let w = ran(100, act, turn, high(solid(), a), high(gas(), b));
            let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
            assert_eq!(sorts, ["lift"], "{rate}");
            let told = w
                .gaps()
                .all(|g| g.note.text.ends_with("until a move takes it up"));
            assert!(told, "{rate}");
            near(&w, "a", "kg.k1", 10.0);
            near(&w, "b", "kg.g1", 2.0);
            near(&w, "a", "height", 0.0);
        }
    }

    #[test]
    fn a_turn_whose_gas_goes_to_an_unknown_height_does_nothing_and_says_so() {
        let turn = json!({"k1": -1, "g1": 1});
        for (a, b, without) in [
            (high(solid(), "5 m"), gas(), "no word t.b z"),
            (solid(), high(gas(), "5 m"), "no word t.a z"),
        ] {
            for rate in ["l.pump", "-l.pump"] {
                let act = json!({"turn": rate, "gas": "b"});
                let w = ran(100, act, turn.clone(), a.clone(), b.clone());
                let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
                assert_eq!(sorts, [without], "{rate}");
                near(&w, "a", "kg.k1", 10.0);
                near(&w, "b", "kg.g1", 2.0);
            }
        }
        // With no height at all it goes.
        let act = json!({"turn": "l.pump", "gas": "b"});
        let w = after(100, act, solid(), gas());
        near(&w, "b", "kg.g1", 3.0);
    }

    #[test]
    fn a_turn_among_gases_alone_lifts_nothing() {
        // The amounts are balanced only nearly, and that is no mass on its way, up or down.
        for (a, b) in [("0 m", "1000 m"), ("1000 m", "0 m")] {
            let act = json!({"turn": "l.pump", "gas": "b"});
            let turn = json!({"g1": -3, "g2": 2.999});
            let w = ran(10, act, turn, high(solid(), a), high(gas(), b));
            assert_eq!(w.gaps().count(), 0);
            near(&w, "b", "kg.g1", 1.7);
            near(&w, "b", "kg.g2", 0.3);
            near(&w, "a", "kg.k1", 10.0);
        }
    }
}
