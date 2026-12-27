//! What each action of a law moves at one place (`act`, `box`, `two`, `carry` in `World.build` of kernel.py).
//!
//! In each function all that a place may lack is asked for before the first failure is given back, so that the list of
//! lacking words becomes whole.
use super::super::store::{SlotId, Stores};
use super::super::T0;
use super::build::Way;
use super::scope::{used_up, PlaceScope, Want};
use super::{HeatPass, Part, What};
use crate::book::scope::has_tag;
use crate::book::{Act, End, Grain, Kind};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::{compile, Expr};

/// One side of a pair. Accounts are opened when it is sure that the law acts.
pub(super) enum Side {
    Store(SlotId),
    Energy(String),
    Kind(String, Grain),
}

impl Side {
    pub(super) fn open(self, stores: &mut Stores) -> Result<SlotId> {
        match self {
            Side::Store(s) => Ok(s),
            Side::Energy(name) => stores.energy_account(&name),
            Side::Kind(name, grain) => stores.kind_account(&name, grain),
        }
    }
}

pub(super) enum Task {
    Pair { from: Side, to: Side, grain: Grain },
    Ready(What),
}

/// What the actions looked at so far move.
#[derive(Default)]
pub(super) struct Draft {
    /// Rate, fading (see [`super::Flow`]), and what is done.
    pub flows: Vec<(Code, bool, Task)>,
    pub heat: Vec<HeatPass>,
    pub ways: Vec<Way>,
}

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
        // `by` pays when something is lifted; that is part of the height.
        Act::Move {
            amount,
            of,
            from,
            to,
            by: _,
        } => moves(s, d, amount, of, from, to),
        Act::Turn { amount, gas } => turn(s, d, amount, gas),
        Act::State {
            letter,
            word,
            by,
            // Who pays for a change of inertia matters only for what moves, and nothing moves in this part.
            pays: _,
        } => state(s, d, letter, word, by),
        Act::Push {
            force,
            along,
            of,
            by,
            to,
            against,
        } => {
            let Some(m) = s.book.settings.motions.get(along) else {
                return Err(LawsError::why(format!("no motion \"{along}\" in the book")));
            };
            let pushed = s.spot(of).and_then(|n| match n.state.get(&m.speed) {
                Some(_) => Ok(()),
                None => Err(s.lacking(format!("{of}.{}", m.speed))),
            });
            let pays = by.as_ref().map_or(Ok(()), |e| end(s, e).map(drop));
            let takes = to.as_ref().map_or(Ok(()), |e| end(s, e).map(drop));
            let other = against.as_ref().map_or(Ok(()), |l| s.spot(l).map(drop));
            let force = rate(s, force).map(drop);
            pushed.and(pays).and(takes).and(other).and(force)?;
            Err(LawsError::not_yet("push"))
        }
        Act::Send { with, energy, .. } => {
            let gives = energy.as_ref().map_or(Ok(()), |(e, from)| {
                let from = end(s, from).map(drop);
                rate(s, e).map(drop).and(from)
            });
            for e in with.values() {
                rate(s, e)?;
            }
            gives?;
            Err(LawsError::not_yet("send"))
        }
    }
}

fn rate(s: &mut PlaceScope<'_>, e: &Expr) -> Result<Vec<Op>> {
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
fn end(s: &mut PlaceScope<'_>, e: &End) -> Result<Side> {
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
fn heat_of(s: &mut PlaceScope<'_>, letter: Option<&str>) -> Result<Side> {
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

/// What one unit of a kind brings with it at the temperature of a letter, J: h + c_p (T - T0).
fn content(s: &mut PlaceScope<'_>, kind: &Kind, letter: &str) -> Result<Vec<Op>> {
    let mut ops = vec![Op::Const(kind.h)];
    if kind.c_p != 0.0 {
        ops.push(Op::Const(kind.c_p));
        ops.extend(s.of_node(letter, "T")?);
        ops.extend([Op::Const(T0), Op::Sub, Op::Mul, Op::Add]);
    }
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
    from: &End,
    to: &End,
) -> Result<()> {
    let book = s.book;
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

    let mut kinds: Vec<&Kind> = Vec::new();
    if let Some(kind) = book.kinds.get(of) {
        carry(s, d, kind, ends, rate, true)?;
        kinds.push(kind);
    } else {
        let Some(giver) = ends.0 else {
            return Err(LawsError::why(format!(
                "says only the tag {of} of what comes from the outside; name the kind"
            )));
        };
        let there = s.spot(giver)?.stuff.keys();
        let there = there.filter_map(|id| book.kinds.get(id));
        kinds.extend(there.filter(|k| has_tag(k, of)));
        if kinds.is_empty() {
            return Err(s.lacking(format!("{giver}.kg.{of}")));
        }
        let all = s.of_node(giver, &format!("kg.{of}"))?;
        let mut fault = None;
        for kind in &kinds {
            // Each kind by its share of what is there.
            let part = s.of_node(giver, &format!("kg.{}", kind.id))?;
            let share = rate.clone().map(|mut ops| {
                ops.extend(part);
                ops.push(Op::Mul);
                ops.extend_from_slice(&all);
                ops.extend([Op::Const(1e-30), Op::Add, Op::Div]);
                ops
            });
            fault = carry(s, d, kind, ends, share, false).err().or(fault);
        }
        if let Some(e) = fault {
            return Err(e);
        }
    }
    way(s, d, from, to, of)?;
    if let (Some(a), Some(b)) = ends {
        if kinds.iter().any(|k| k.kg != 0.0) && lifts(s, a, b)? {
            return Err(LawsError::not_yet("height (with_mass)"));
        }
    }
    Ok(())
}

/// One kind goes from a letter (None: the outside) to another and takes its heat along.
fn carry(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    kind: &Kind,
    (giver, taker): (Option<&str>, Option<&str>),
    rate: Result<Vec<Op>>,
    fade: bool,
) -> Result<()> {
    let account = Side::Kind(format!("~out.M.given/{}/{}", s.law.id, kind.id), kind.grain);
    let (from, to) = match (giver, taker) {
        (Some(a), Some(b)) => {
            let (from, to) = (held(s, a, &kind.id), room_for(s, b, &kind.id));
            (from.map(Side::Store), to.map(Side::Store))
        }
        (Some(a), None) => (held(s, a, &kind.id).map(Side::Store), Ok(account)),
        (None, Some(b)) => (Ok(account), room_for(s, b, &kind.id).map(Side::Store)),
        (None, None) => {
            return Err(LawsError::why(format!(
                "moves {} from the outside to the outside",
                kind.id
            )))
        }
    };
    let brings = match giver.or(taker) {
        Some(letter) if has_content(kind) => content(s, kind, letter).map(Some),
        _ => Ok(None),
    };
    let (from, to, brings, mut ops) = (from?, to?, brings?, rate?);
    let pair = Task::Pair {
        from,
        to,
        grain: kind.grain,
    };
    d.flows.push((Code::new(ops.clone())?, fade, pair));
    if let Some(brings) = brings {
        ops.extend(brings);
        ops.push(Op::Mul);
        let pair = Task::Pair {
            from: heat_of(s, giver)?,
            to: heat_of(s, taker)?,
            grain: Grain::Fine,
        };
        d.flows.push((Code::new(ops)?, true, pair));
    }
    Ok(())
}

/// Can the energy that goes with a moved kg, such as that of its height, be worked out between these two nodes?
fn lifts(s: &mut PlaceScope<'_>, giver: &str, taker: &str) -> Result<bool> {
    let (a, b) = (s.spot(giver)?, s.spot(taker)?);
    if a.name == b.name {
        return Ok(false);
    }
    let known = |name: &str| {
        let (spot, word) = match name.split_once('.') {
            Some(("a", word)) => (a, word),
            Some(("b", word)) => (b, word),
            // Constants and cycles of the world.
            _ => return true,
        };
        spot.state.contains_key(word)
            || spot.energy.contains_key(word)
            || spot.par.contains_key(word)
    };
    let mut rows = s.book.settings.with_mass.iter();
    Ok(rows.any(|w| w.energy.node.names().into_iter().all(known)))
}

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
    let mut brings: Vec<Op> = Vec::new();
    let apart = s.spot("a")?.name != s.spot(gas)?.name;
    for (kind, n) in kinds
        .iter()
        .filter(|(k, _)| apart && k.gas && has_content(k))
    {
        match content(s, kind, if *n > 0.0 { "a" } else { gas }) {
            Ok(one) => {
                let first = brings.is_empty();
                brings.push(Op::Const(*n));
                brings.extend(one);
                brings.push(Op::Mul);
                if !first {
                    brings.push(Op::Add);
                }
            }
            Err(e) => fault = Some(e),
        }
    }
    let mut ops = rate(s, amount)?;
    if let Some(e) = fault {
        return Err(e);
    }
    let turned = What::Turn {
        parts,
        reverse: r.reverse,
    };
    let code = Code::new(ops.clone())?;
    d.flows.push((code, true, Task::Ready(turned)));
    if !brings.is_empty() {
        ops.extend(brings);
        ops.push(Op::Mul);
        let pair = Task::Pair {
            from: heat_of(s, Some("a"))?,
            to: heat_of(s, Some(gas))?,
            grain: Grain::Fine,
        };
        d.flows.push((Code::new(ops)?, true, pair));
    }
    Ok(())
}

fn state(s: &mut PlaceScope<'_>, d: &mut Draft, letter: &str, word: &str, by: &Expr) -> Result<()> {
    let slot = if letter == "l" {
        s.link_state(word)?
    } else {
        let spot = s.spot(letter)?;
        let Some(slot) = spot.state.get(word) else {
            return Err(s.lacking(format!("{letter}.{word}")));
        };
        if spot.outside {
            return Err(LawsError::why(format!(
                "{}.{word} is outside; nothing changes it",
                spot.name
            )));
        }
        *slot
    };
    let rate = Code::new(rate(s, by)?)?;
    d.flows
        .push((rate, false, Task::Ready(What::State { slot })));
    Ok(())
}
