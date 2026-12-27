//! Pushes, and what mass takes along when it moves: height and motion (the `push`, `with_mass` and `pays` parts of `build`, lines 789-859
//! of kernel.py, the synthetic row `~moves`, lines 671-675, and `meet`, lines 1191-1209, as far as the solver must see it).
use super::super::gauge::Gauge;
use super::super::motion::movers;
use super::super::place::Places;
use super::super::store::SlotId;
use super::acts::{Draft, Side};
use super::scope::{Gauges, PlaceScope};
use super::{Bound, Flow, Gate, Pulse, Site, What};
use crate::book::{Book, End};
use crate::error::Result;
use crate::expr::code::{Code, Op};
use crate::expr::Expr;
use std::collections::BTreeSet;

/// The beginning of the key of a row that no law of the book says: what has a speed changes its place.
const MOVES: &str = "~moves";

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
            let gauge = gauges.number(&format!("{} {speed}", node.name), || Gauge::Level(m.speed))?;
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
/// speed is a state does it get the push the other way; else it counts as standing still.
///
/// Flows, in this order, v the speed at `of` and vo that at `against` (0 without one):
/// 1. [`What::Push`], rate F / I, not fading.
/// 2. With a moving `against`: [`What::Follow`], rate -F / its own inertia.
/// 3. [`What::Work`] that the payer gives: max(F (v - vo), 0). Not for a payer that is heat of a node inside without `makes_work`
///    (`from_heat`): such a push never gets work ([`super::super::step::eval::rates`]).
/// 4. [`What::Work`] that the taker gets: max(-F (v - vo), 0).
///
/// In an event the parts 2 to 4 are there too, with the same codes; nothing uses their amounts then. F is copied into each: an `if` in it is
/// met in each flow alike. If the payer or the taker is the heat of a node, a [`super::HeatPass`] with `free: true` for its part, so that this heat is
/// not taken for heat that goes with stuff and an event or a short step sees that it cannot take more than there is.
pub(super) fn push(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    force: &Expr,
    along: &str,
    of: &str,
    (by, to): (Option<&End>, Option<&End>),
    against: Option<&str>,
) -> Result<()> {
    todo!("commit 3, task bind")
}

/// Height (`with_mass`, lines 789-808): a kg that goes from `a` to `b` takes `energy(a, b)` J of each `with_mass` row along, out of the field of the
/// one that gives. `amount` is the code of the rate of the kind, `kg` the mass of one unit, `by` who pays.
///
/// A row counts only where both nodes have every word of its energy; else it is left out (the words are not lacking; see `PlaceScope::look` for
/// how a `sum` does that). `a` in the energy is the letter that gives and `b` the one that takes, whatever they are called in the law. For x = amount x kg
/// and e the energy per kg:
/// * the giver stands higher (e > 0): x e goes from the field of the giver into the heat of the taker;
/// * the taker stands higher (e < 0): -x e goes from the payer `by` into the field of the giver. (A field is counted for the place where the mass was;
///   the prototype does so, and the sum of all books closes.) Without `by` the code -x e goes into [`super::Bound::lifts`] instead.
///
/// When the amount is below 0 the mass goes back: the same with a and b changed about, as flows of their own whose amounts are cut to 0 while the mass
/// goes on. (The prototype lets the first flows run backwards and takes heat for it; see DECISIONS.) Every flow is a `Task::Pair` of energy; the
/// one that brings heat gets a [`super::HeatPass`] with `from: None`, and one whose payer is the heat of a node one with `from` that temperature; both are
/// `free` as [`push`] says, but a payer that is heat needs `makes_work` for that. A field that is not there is wanted; that of an outside node is the account
/// `~out.E.<field>`.
pub(super) fn heights(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    amount: &[Op],
    kg: f64,
    (giver, taker): (&str, &str),
    by: Option<&End>,
) -> Result<()> {
    todo!("commit 3, task bind")
}

/// Motion that goes along with mass (what `meet` does after the step, lines 1191-1209). For each motion whose inertia is the mass and that at least one of
/// the two nodes has: one [`super::Load`] for the flow `flow`, and for the solver these flows, x = amount x kg, v the speed of each side (0 for one that stands
/// still or is outside):
/// * the side that takes, if it moves: [`What::Follow`], rate |x| (v giver - v taker) / its mass;
/// * [`What::Work`], rate 0.5 |x| (v giver - v taker)^2, into the heat of the side that takes, with a `free` [`super::HeatPass`].
///
/// Who gives and who takes changes with the sign of x (`acts::by_course`). The speed of the side that gives does not change. The mass in the divisor is never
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
    todo!("commit 3, task bind")
}

/// The motions whose inertia is this state (lines 856-859; all of them, where the prototype keeps the last): of each the speed and who pays.
///
/// Refused if there is one and the law has no `pays`: `<word> is the inertia of a motion; say with "pays" which store gives or takes the work of changing it`.
/// None for a state of a link. For the solver it adds to the draft, for each, r the rate of the state, I the inertia and v the speed:
/// [`What::Follow`] with rate -v r / I, and [`What::Work`] that the payer gives, 0.5 v^2 r (I v stays; below 0 the payer gets it).
/// A payer that is the heat of a node gets a [`super::HeatPass`] as in [`heights`].
pub(super) fn spins(
    s: &mut PlaceScope<'_>,
    d: &mut Draft,
    (letter, word): (&str, &str),
    rate: &[Op],
    pays: Option<&End>,
) -> Result<Vec<(SlotId, Side)>> {
    todo!("commit 3, task bind")
}
