//! Pushes, and what mass takes along when it moves: height and motion (the `push`, `with_mass` and `pays` parts of `build`, lines 789-859
//! of kernel.py, the synthetic row `~moves`, lines 671-675, and `meet`, lines 1191-1209, as far as the solver must see it).
use super::super::gauge::{Gauge, Warmth, EMPTY};
use super::super::motion::movers;
use super::super::place::Places;
use super::super::store::SlotId;
use super::acts::{end, heat_of, rate};
use super::draft::{Draft, LoadTask, Side, Task};
use super::scope::{AsTheyAre, Gauges, PlaceScope, Want};
use super::{Bound, Flow, Gate, Pulse, Site, What};
use crate::book::{Book, End, Grain, Motion};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::{Expr, Stop};
use crate::text::g;
use std::collections::BTreeSet;

/// The beginning of the key of a row that no law of the book says: what has a speed changes its place.
const MOVES: &str = "~moves";
/// Mass that arrives is never divided by a smaller mass than this, kg: a node may start empty.
const LEAST_MASS: f64 = 1e-9;

/// A row for every node and way on which it moves: `~moves@<node>.<way>`, running, with one [`What::Way`] whose rate is the speed
/// (lines 671-675). It has no condition and no heat, and its law is no law of the book.
pub(super) fn ways(book: &Book, places: &Places, gauges: &mut Gauges) -> Result<Vec<Bound>> {
    let mut out = Vec::new();
    for node in places.nodes.values() {
        for m in movers(book, node)? {
            let named = |slot: &SlotId| node.state.iter().find(|(_, s)| *s == slot);
            let (Some((place, _)), Some((speed, _))) = (named(&m.place), named(&m.speed)) else {
                continue;
            };
            // The name under which the laws read it too.
            let gauge =
                gauges.number(&format!("{} {speed}", node.name), || Gauge::Level(m.speed))?;
            out.push(Bound {
                key: format!("{MOVES}@{}.{place}", node.name),
                law: MOVES.to_string(),
                site: Site {
                    a: node.name.clone(),
                    b: None,
                    c: None,
                    link: None,
                    reaction: None,
                },
                pulse: Pulse::Running,
                leaves: Vec::new(),
                when: Gate::Fixed(true),
                ifs: Vec::new(),
                flows: vec![Flow {
                    rate: Code::new(vec![Op::Slot(gauge)])?,
                    fade: false,
                    what: What::Way {
                        place: m.place,
                        speed: m.speed,
                    },
                }],
                heat: Vec::new(),
                lifts: Vec::new(),
                loads: Vec::new(),
                sends: Vec::new(),
                eats: Vec::new(),
                stock: BTreeSet::new(),
                reads: BTreeSet::from([m.speed]),
                reads_time: false,
                longest_ms: None,
                nodes: BTreeSet::from([node.name.clone()]),
            });
        }
    }
    Ok(out)
}

/// `push` (lines 834-847). F is the force in a running row, the impulse in an event; I the inertia of the node `of`.
///
/// Lacking: the speed at `of`, if that is no state there. (An outside node has none, so a law that pushes one sleeps.) The payer is `by`, else
/// `to`; the taker is `to`, else `by` (the checker saw that one of them is there). `against`: only if that node is not outside and its
/// speed is a state does it get the push the other way; else it stands still. A speed that is only a number is refused ([`speed_at`]).
///
/// Flows, in this order, v the speed at `of` and vo that at `against` (0 without one):
/// 1. [`What::Push`], rate F / I, not fading.
/// 2. With a moving `against`: [`What::Follow`], rate -F / its own inertia.
/// 3. [`What::Work`] that the payer gives: max(F (v - vo), 0). Not for a payer that is heat of a node, inside or outside, without `makes_work`
///    (`from_heat`): such a push never gets work ([`super::super::step::eval::rates`]).
/// 4. [`What::Work`] that the taker gets: max(-F (v - vo), 0).
///
/// In an event the parts 2 to 4 are there too, with the same codes; nothing uses their amounts then. F is copied into each: an `if` in it is
/// met in each flow alike. If the payer or the taker is the heat of a node, a [`super::HeatPass`] with `free: true` for its part, so that
/// an event or a short step sees that it cannot take more than there is.
pub(super) fn push(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    force: &Expr,
    along: &str,
    of: &str,
    (by, to): (Option<&End>, Option<&End>),
    against: Option<&str>,
) -> Result<()> {
    let (book, law) = (s.book, s.law);
    let Some(m) = book.settings.motions.get(along) else {
        return Err(LawsError::why(format!("no motion \"{along}\" in the book")));
    };
    let (Some(payer), Some(taker)) = (by.or(to), to.or(by)) else {
        return Err(LawsError::why(
            "a push needs \"by\" (who pays for its work) or \"to\" (who takes the heat)",
        ));
    };
    let force = rate(s, force);
    let (gives, takes) = (end(s, payer), end(s, taker));
    let (hot, cold) = (heat_at(s, payer), heat_at(s, taker));
    let speed = match speed_at(s, Some(of), &m.speed) {
        Ok(None) => Err(s.lacking(format!("{of}.{}", m.speed))),
        Ok(Some(speed)) => Ok(speed),
        Err(e) => Err(e),
    };
    let other = speed_at(s, against, &m.speed);
    let (force, gives, takes, hot, cold) = (force?, gives?, takes?, hot?, cold?);
    let ((speed, v), other) = (speed?, other?);

    let from_heat = matches!(payer, End::Node(_)) && law.makes_work.is_none();
    let mut drives = force.clone();
    drives.extend(s.of_node(of, &m.inertia)?);
    drives.push(Op::Div);
    let task = Task::Push {
        speed,
        other: other.as_ref().map(|(slot, _)| *slot),
        by: gives.clone(),
        to: takes.clone(),
        from_heat,
    };
    d.flows.push((Code::new(drives)?, false, task));
    if let (Some(letter), Some((slot, _))) = (against, &other) {
        let mut back = force.clone();
        back.extend(s.of_node(letter, &m.inertia)?);
        back.extend([Op::Div, Op::Neg]);
        let task = Task::Ready(What::Follow { speed: *slot });
        d.flows.push((Code::new(back)?, false, task));
    }

    let mut power = force;
    power.extend(faster(Some(&v), other.as_ref().map(|(_, vo)| vo)));
    power.push(Op::Mul);
    if !from_heat {
        let mut ops = power.clone();
        ops.extend([Op::Const(0.0), Op::Max]);
        let task = Task::Work {
            store: gives,
            gives: true,
        };
        d.passes(ops, task, (hot, None), true)?;
    }
    power.extend([Op::Neg, Op::Const(0.0), Op::Max]);
    let task = Task::Work {
        store: takes,
        gives: false,
    };
    d.passes(power, task, (None, cold), true)
}

/// A state of motion as a slot and as the code that reads it.
type Speed = (SlotId, Vec<Op>);

/// The speed of a node on one way. None: it does not move on it, or is outside, or there is no letter (the outside itself); it stands still.
///
/// Refused: a node whose speed is a plain number other than 0. A law reads that number, but nothing here can count with it: no push slows the node
/// down, and its motion is in no book. As standing still it would give a wrong work, a wrong heat and a wrong motion of mass that comes from it.
fn speed_at(s: &mut PlaceScope<'_>, letter: Option<&str>, word: &str) -> Result<Option<Speed>> {
    let Some(letter) = letter else {
        return Ok(None);
    };
    let spot = s.spot(letter)?;
    if let Some(v) = spot.par.get(word).filter(|v| **v != 0.0) {
        return Err(LawsError::why(format!(
            "{} has the speed {word} = {} only as a number; a push and mass that moves count only a speed that is a state",
            spot.name,
            g(*v, 6)
        )));
    }
    match spot.state.get(word).filter(|_| !spot.outside) {
        Some(slot) => Ok(Some((*slot, s.of_node(letter, word)?))),
        None => Ok(None),
    }
}

/// The first speed less the second; what has none stands still.
fn faster(v: Option<&Vec<Op>>, than: Option<&Vec<Op>>) -> Vec<Op> {
    let mut ops = v.cloned().unwrap_or_else(|| vec![Op::Const(0.0)]);
    if let Some(than) = than {
        ops.extend_from_slice(than);
        ops.push(Op::Sub);
    }
    ops
}

/// The temperature of an end that is the heat of a node.
fn heat_at(s: &mut PlaceScope<'_>, e: &End) -> Result<Option<Code>> {
    match e {
        End::Node(letter) => warm(s, letter),
        End::Store { .. } | End::Carrier(_) | End::World => Ok(None),
    }
}

/// The temperature of a node. None for an outside node that holds nothing with a heat capacity: its heat never changes and nothing here needs
/// its temperature, so it is not lacking.
fn warm(s: &mut PlaceScope<'_>, letter: &str) -> Result<Option<Code>> {
    let (book, stores) = (s.book, s.stores);
    let spot = s.spot(letter)?;
    if !spot.outside {
        return Ok(Some(Code::new(s.of_node(letter, "T")?)?));
    }
    let t: std::result::Result<f64, Stop> =
        Gauge::Temperature(Warmth::of(book, spot)).read(&AsTheyAre(stores));
    match t {
        Ok(t) => Ok(Some(Code::new(vec![Op::Const(t)])?)),
        Err(Stop::Math(EMPTY)) => Ok(None),
        Err(stop) => Err(book.library.explain(stop)),
    }
}

/// The kg that go from the giver to the taker, 0 while they go the other way. With -`kg`: those that come back.
fn going(amount: &[Op], kg: f64) -> Vec<Op> {
    let mut ops = amount.to_vec();
    ops.extend([Op::Const(kg), Op::Mul, Op::Const(0.0), Op::Max]);
    ops
}

/// What a kg takes along by one row of `with_mass`, J: from the giver to the taker, and back.
pub(super) struct Carried<'a> {
    /// Place in the list of the book.
    row: usize,
    field: &'a str,
    on: Vec<Op>,
    back: Vec<Op>,
}

/// The rows of `with_mass` that count between two nodes. Asked for before anything else of a move, so that no store is made for a law that sleeps.
///
/// * Both have every word of its energy: the row counts.
/// * Exactly one of them has a word: nobody can know what the mass would take along, so it must not move. The word is lacking and the law sleeps
///   here, all of it: what it does besides is one deed with the move. [`PlaceScope::one_sided`] keeps which node is without which word.
/// * Neither has a word: it is not known at this place, and the row does not count. The mass moves.
///
/// Two letters that are the same node: no row counts. (kernel.py moves the mass without a word where only one node has a height; see DECISIONS.)
pub(super) fn counted<'a>(
    s: &mut PlaceScope<'a>,
    giver: &str,
    taker: &str,
) -> Result<Vec<Carried<'a>>> {
    let book = s.book;
    let mut out = Vec::new();
    if s.spot(giver)?.name == s.spot(taker)?.name {
        return Ok(out);
    }
    let mut fault = None;
    for (row, one) in book.settings.with_mass.iter().enumerate() {
        let field = one.store.as_str();
        let on = s.with_mass(&one.energy, giver, taker)?;
        let back = s.with_mass(&one.energy, taker, giver)?;
        match (on, back) {
            (Ok(on), Ok(back)) => out.push(Carried {
                row,
                field,
                on,
                back,
            }),
            (on, back) => {
                let without = [on.err(), back.err()].into_iter().flatten().flatten();
                let without: BTreeSet<String> = without.collect();
                let found = s.one_sided(field, (giver, taker), &without)?;
                fault = found.or(fault);
            }
        }
    }
    fault.map_or(Ok(out), Err)
}

/// Height (`with_mass`, lines 789-808): a kg that goes from `a` to `b` takes `energy(a, b)` J of each row of `with_mass` that counts here
/// ([`counted`]) along, out of the field of the one that gives. `amount` is the code of the rate of the kind, `kg` the mass of one unit, `by` who pays.
///
/// `a` in the energy is the letter that gives and `b` the one that takes, whatever they are called in the law. For
/// x = amount x kg and e the energy per kg:
/// * the giver stands higher (e > 0): x e goes from the field of the giver into the heat of the taker;
/// * the taker stands higher (e < 0): -x e goes from the payer `by` into the field of the giver. (A field is counted for the place where the mass was;
///   the prototype does so, and the sum of all books closes.) Without `by` the code -x e goes into [`super::Bound::lifts`] instead. So it does if
///   `by` is that very field of the giver: what a store pays to itself changes no number, so nobody would have paid.
///
/// When the amount is below 0 the mass goes back: the same with a and b changed about, as flows of their own whose amounts are cut to 0 while the mass
/// goes on. (The prototype lets the first flows run backwards and takes heat for it; see DECISIONS.) Every flow is a `Task::Pair` of energy; the
/// one that brings heat gets a [`super::HeatPass`] with `from: None`, and one whose payer is the heat of a node one with `from` that temperature; both are
/// `free` as [`push`] says, but a payer that is heat needs `makes_work` for that: without it the second law stops the row at run time.
///
/// Order for each row: down and up while the mass goes on, then down and up while it goes back. A
/// field that is not there is wanted; that of an outside node is the account `~out.E.<field>`.
///
/// The gas that a turn sends to another node comes through here too, always without `by`: if it rises, that goes into `lifts`.
pub(super) fn heights(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    (amount, kg): (&[Op], f64),
    (giver, taker): (&str, &str),
    carried: Vec<Carried<'_>>,
    by: Option<&End>,
) -> Result<()> {
    let mut fault = None;
    for one in carried {
        let Carried {
            row,
            field,
            on,
            back,
        } = one;
        for (first, last, energy, kg) in [(giver, taker, on, kg), (taker, giver, back, -kg)] {
            d.masses.insert((row, first.to_string(), last.to_string()));
            let going = going(amount, kg);
            let made = height(s, d, (&going, &energy), (first, last), field, by);
            fault = made.err().or(fault);
        }
    }
    fault.map_or(Ok(()), Err)
}

/// One row of `with_mass` for one way of the mass: `going` kg, never below 0, with `energy` J each.
fn height(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    (going, energy): (&[Op], &[Op]),
    (giver, taker): (&str, &str),
    field: &str,
    by: Option<&End>,
) -> Result<()> {
    let store = field_of(s, giver, field);
    let (heat, cold) = (heat_of(s, Some(taker)), warm(s, taker));
    let pays = by.map(|e| (end(s, e), heat_at(s, e)));
    let (store, heat, cold) = (store?, heat?, cold?);

    let mut falls = going.to_vec();
    falls.extend_from_slice(energy);
    falls.extend([Op::Const(0.0), Op::Max, Op::Mul]);
    let task = Task::Pair {
        from: store.clone(),
        to: heat,
        grain: Grain::Fine,
    };
    d.passes(falls, task, (None, cold), true)?;

    let mut rises = going.to_vec();
    rises.extend_from_slice(energy);
    rises.extend([Op::Neg, Op::Const(0.0), Op::Max, Op::Mul]);
    let payer = match pays {
        Some((from, hot)) => Some((from?, hot?)),
        None => None,
    };
    let Some((from, hot)) = payer.filter(|(from, _)| !same_store(from, &store)) else {
        d.lifts.push(Code::new(rises)?);
        return Ok(());
    };
    let task = Task::Pair {
        from,
        to: store,
        grain: Grain::Fine,
    };
    let free = s.law.makes_work.is_some();
    d.passes(rises, task, (hot, None), free)
}

/// Whether a payer is the store that it would pay into. The field of an outside node is an account that no payer has ([`field_of`], [`end`]).
fn same_store(payer: &Side, store: &Side) -> bool {
    matches!((payer, store), (Side::Store(a), Side::Store(b)) if a == b)
}

/// The store of a field in a node.
fn field_of(s: &mut PlaceScope<'_>, letter: &str, field: &str) -> Result<Side> {
    let spot = s.spot(letter)?;
    if spot.outside {
        return Ok(Side::Energy(format!("~out.E.{field}")));
    }
    match spot.energy.get(field) {
        Some(slot) => Ok(Side::Store(*slot)),
        None => Err(s.wanting(Want::Field {
            node: spot.name.clone(),
            field: field.to_string(),
        })),
    }
}

/// Motion that goes along with mass (what `meet` does after the step, lines 1191-1209). For each motion whose inertia is the mass and that at least one of
/// the two nodes has: one [`super::Load`] for the flow `flow`, and for the solver these flows, x = amount x kg, v the speed of each side (0 for one that stands
/// still or is outside):
/// * the side that takes, if it moves: [`What::Follow`], rate |x| (v giver - v taker) / its mass;
/// * [`What::Work`], rate 0.5 |x| (v giver - v taker)^2, into the heat of the side that takes, with a `free` [`super::HeatPass`].
///
/// Who gives and who takes changes with the sign of x. So these flows are there for each way of the mass, first for the way on, and those of the way on
/// which it does not go are 0. The speed of the side that gives does not change. The mass in the divisor is never
/// taken below 1e-9 kg, so that a node that starts empty does not stop the solver. Two letters that are the same node: nothing. None is the
/// outside; its heat is the account `~out.E.given/<law>`.
pub(super) fn loads(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    flow: usize,
    amount: &[Op],
    kg: f64,
    (giver, taker): (Option<&str>, Option<&str>),
) -> Result<()> {
    let book = s.book;
    if let (Some(a), Some(b)) = (giver, taker) {
        if s.spot(a)?.name == s.spot(b)?.name {
            return Ok(());
        }
    }
    let by_mass = |m: &&Motion| m.inertia == "m";
    for m in book.settings.motions.values().filter(by_mass) {
        let from = speed_at(s, giver, &m.speed)?;
        let to = speed_at(s, taker, &m.speed)?;
        if from.is_none() && to.is_none() {
            continue;
        }
        let ways = [(&from, &to, taker, kg), (&to, &from, giver, -kg)];
        for (first, last, letter, kg) in ways {
            let going = going(amount, kg);
            let faster = faster(
                first.as_ref().map(|(_, v)| v),
                last.as_ref().map(|(_, v)| v),
            );
            if let (Some((slot, _)), Some(letter)) = (last, letter) {
                let mut ops = going.clone();
                ops.extend_from_slice(&faster);
                ops.push(Op::Mul);
                ops.extend(s.of_node(letter, &m.inertia)?);
                ops.extend([Op::Const(LEAST_MASS), Op::Max, Op::Div]);
                let task = Task::Ready(What::Follow { speed: *slot });
                d.flows.push((Code::new(ops)?, false, task));
            }
            let mut ops = going;
            ops.extend(faster);
            ops.extend([Op::PowI(2), Op::Mul, Op::Const(0.5), Op::Mul]);
            let task = Task::Work {
                store: heat_of(s, letter)?,
                gives: false,
            };
            let cold = letter.map_or(Ok(None), |l| warm(s, l))?;
            d.passes(ops, task, (None, cold), true)?;
        }
        d.loads.push(LoadTask {
            flow,
            kg,
            from: (from.map(|(slot, _)| slot), heat_of(s, giver)?),
            to: (to.map(|(slot, _)| slot), heat_of(s, taker)?),
        });
    }
    Ok(())
}

/// The motions whose inertia is this state (lines 856-859; all of them, where the prototype keeps the last): of each the speed and who pays.
///
/// Refused if there is one and the law has no `pays`: `<letter>.<word> is the inertia of a motion; say with "pays" which store gives or takes the work of changing it`
/// (`check` refuses it before that for every place).
/// None for a state of a link. For the solver it adds to the draft, for each, r the rate of the state, I the inertia and v the speed:
/// [`What::Follow`] with rate -v r / I, and [`What::Work`] that the payer gives, -0.5 v^2 r. (I v stays, so 0.5 I v^2 gets less while I grows; the amount is below 0
/// then, and the payer gets it.)
/// A payer that is the heat of a node gets a [`super::HeatPass`] as in [`heights`].
pub(super) fn spins(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    (letter, word): (&str, &str),
    rate: &[Op],
    pays: Option<&End>,
) -> Result<Vec<(SlotId, Side)>> {
    let book = s.book;
    let mut out = Vec::new();
    if letter == "l" {
        return Ok(out);
    }
    let of_it = |m: &&Motion| m.inertia == word;
    for m in book.settings.motions.values().filter(of_it) {
        let moving = match speed_at(s, Some(letter), &m.speed) {
            Ok(None) => continue,
            Ok(Some(moving)) => Ok(moving),
            Err(e) => Err(e),
        };
        let Some(pays) = pays else {
            return Err(LawsError::why(format!("{letter}.{word} is the inertia of a motion; say with \"pays\" which store gives or takes the work of changing it")));
        };
        let (store, hot) = (end(s, pays), heat_at(s, pays));
        // The speed comes last, so that a payer that is lacking is told first.
        let (store, hot, (speed, v)) = (store?, hot?, moving?);

        let mut ops = v.clone();
        ops.extend_from_slice(rate);
        ops.push(Op::Mul);
        ops.extend(s.of_node(letter, word)?);
        ops.extend([Op::Div, Op::Neg]);
        let task = Task::Ready(What::Follow { speed });
        d.flows.push((Code::new(ops)?, false, task));

        let mut ops = v;
        ops.push(Op::PowI(2));
        ops.extend_from_slice(rate);
        ops.extend([Op::Mul, Op::Const(-0.5), Op::Mul]);
        let task = Task::Work {
            store: store.clone(),
            gives: true,
        };
        let free = s.law.makes_work.is_some();
        d.passes(ops, task, (hot, None), free)?;
        out.push((speed, store));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::super::place::Places;
    use super::super::super::store::Stores;
    use super::super::{Binding, What};
    use crate::run::World;
    use crate::thing::Thing;
    use crate::{check, Book, Sources};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// A book with one law, and the thing `t`: `a` and `b` with one link.
    fn checked(on: &[&str], act: &Value, a: &Value, b: &Value) -> (Book, Thing) {
        let book = json!({
            "world": {"T_air": "300 K", "g": "10 m s^-2"},
            "fields": ["height"],
            "with_mass": [{"store": "height", "energy": "w.g*(a.z-b.z)"}],
            "motions": {
                "p": {"speed": "u", "inertia": "m"},
                "ang": {"speed": "om", "inertia": "moi"}
            },
            "words": {
                "z": ["m", "how high it is"], "p": ["m", "place"], "u": ["m s^-1", "speed"],
                "ang": ["1", "how far it has turned"], "om": ["s^-1", "how fast it turns"],
                "moi": ["kg m^2", "what resists turning"], "held": ["J", "what is stored"],
                "rub": ["kg s^-1", "force for each m/s"], "pump": ["kg s^-1", "what is pumped"]
            },
            "kinds": {"k1": {"of": {"e": 1}, "c_p": "1000 J kg^-1 K^-1"}},
            "laws": [{"id": "l1", "on": on, "do": [act]}]
        });
        let par = json!({"rub": "3 kg s^-1", "pump": "0.01 kg s^-1"});
        let link = json!({"a": "a", "b": "b", "par": par});
        let thing = json!({"t": {"nodes": {"a": a, "b": b}, "links": [link]}});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &thing.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        (c.book.unwrap(), c.things["t"].clone())
    }

    /// The law bound in a world with the thing `t`.
    fn bind(on: &[&str], act: &Value, a: &Value, b: &Value) -> Result<Binding, String> {
        let (book, thing) = checked(on, act, a, b);
        let (mut places, mut stores) = (Places::default(), Stores::default());
        places.add(&book, &mut stores, "t", &thing, 0).unwrap();
        Binding::make(&book, &mut places, &mut stores).map_err(|e| e.to_string())
    }

    fn holds(more: &Value) -> Value {
        let mut node = json!({"stuff": {"k1": "2 kg"}});
        for (key, x) in more.as_object().unwrap() {
            node[key] = x.clone();
        }
        node
    }

    #[test]
    fn a_store_does_not_pay_for_a_lift_into_itself() {
        // Mass goes from a to b, or back with an amount below 0; it goes 100 m up or down.
        for (rate, giver, taker) in [("l.pump", "a", "b"), ("-l.pump", "b", "a")] {
            for (up, payer) in [(true, giver), (true, taker), (false, giver), (false, taker)] {
                let what = format!("{rate}, up: {up}, {payer} pays");
                let by = format!("{payer}.height");
                let act = json!({"move": rate, "of": "k1", "from": "a", "to": "b", "by": by});
                let high = |n: &str| {
                    let z = if (n == taker) == up { "100 m" } else { "0 m" };
                    holds(&json!({"par": {"z": z}}))
                };
                let (book, thing) = checked(&["a", "b"], &act, &high("a"), &high("b"));
                let mut w = World::new(Arc::new(book), World::TOLERANCE).unwrap();
                w.place("t", &thing).unwrap();
                // The look ends the step that waits; only then are its gaps told.
                let w = w.look(1000).unwrap();
                assert!(w.books().unwrap().is_zero(), "{what}");

                let get = |node: &str, word: &str| {
                    let got = w.get(&format!("t.{node}"), word).unwrap();
                    got.unwrap().value
                };
                let sorts: Vec<&str> = w.gaps().map(|g| g.note.sort.as_str()).collect();
                let moved = get(taker, "kg.k1") - 2.0;
                if up && payer == giver {
                    assert_eq!(sorts, ["lift"], "{what}");
                    assert_eq!(moved, 0.0, "{what}");
                    assert_eq!((get("a", "height"), get("b", "height")), (0.0, 0.0));
                    continue;
                }
                assert!(sorts.is_empty(), "{what}: {sorts:?}");
                assert!(moved > 0.005, "{what}: {moved}");
                // 10 m/s^2 x 100 m for each kg. What falls is heat and has no payer.
                let work = 1000.0 * moved;
                let want = if up { (work, -work) } else { (-work, 0.0) };
                let got = (get(giver, "height"), get(taker, "height"));
                let near = |x: f64, y: f64| (x - y).abs() < 1e-6;
                assert!(
                    near(got.0, want.0) && near(got.1, want.1),
                    "{what}: {got:?}"
                );
            }
        }
    }

    fn told(node: &str, word: &str, v: &str) -> String {
        format!(
            "l1: t.{node} has the speed {word} = {v} only as a number; a push and mass that moves count only a speed that is a state"
        )
    }

    #[test]
    fn a_speed_that_is_only_a_number_is_never_taken_for_standing_still() {
        let moves = holds(&json!({"state": {"u": "-1 m s^-1"}}));
        let rubs =
            json!({"push": "l.rub*(b.u-a.u)", "along": "p", "of": "a", "against": "b", "to": "b"});
        let turned =
            json!({"push": "l.rub*(b.u-a.u)", "along": "p", "of": "b", "against": "a", "to": "a"});
        let gives = json!({"move": "l.pump", "of": "k1", "from": "b", "to": "a"});
        let takes = json!({"move": "l.pump", "of": "k1", "from": "a", "to": "b"});
        for outside in [true, false] {
            let with = |v: &str| holds(&json!({"outside": outside, "par": {"u": v}}));
            for act in [&rubs, &turned, &gives, &takes] {
                let e = bind(&["a", "b"], act, &moves, &with("5 m s^-1")).unwrap_err();
                assert_eq!(e, told("b", "u", "5"), "{act}");
            }
            // 0 is what is counted, so nothing is wrong.
            for act in [&rubs, &gives, &takes] {
                let made = bind(&["a", "b"], act, &moves, &with("0 m s^-1")).unwrap();
                let law = made.laws.iter().find(|l| l.law == "l1").unwrap();
                let follows = |w: &What| matches!(w, What::Follow { .. });
                let pushed_back = law.flows.iter().filter(|f| follows(&f.what)).count();
                // Only a can follow, and only what goes along with mass is there.
                assert_eq!(pushed_back, usize::from(act.get("move").is_some()), "{act}");
            }
        }
    }

    #[test]
    fn an_inertia_does_not_change_under_a_speed_that_is_only_a_number() {
        let act = json!({"state": "a.moi", "by": "4 kg m^2 s^-1", "pays": "a.held"});
        let mut a = holds(&json!({"state": {"moi": "2 kg m^2"}, "par": {"om": "3 s^-1"}}));
        // Without the one who pays the law sleeps; that is told first.
        let made = bind(&["a"], &act, &a, &holds(&json!({}))).unwrap();
        let lacks = made.asleep.iter().find(|s| s.site.a == "t.a").unwrap();
        assert_eq!(lacks.lacks, ["a.held"]);
        a["energy"] = json!({"held": "1000 J"});
        let e = bind(&["a"], &act, &a, &holds(&json!({}))).unwrap_err();
        assert_eq!(e, told("a", "om", "3"));
    }
}
