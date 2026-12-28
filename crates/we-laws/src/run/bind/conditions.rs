//! Conditions of a law taken apart into comparisons, each with its margin (`~conds` and `~ifs` of kernel.py).
use super::super::gauge::Gauge;
use super::scope::{goes_over, PlaceScope};
use super::{Gate, Leaf};
use crate::book::scope::{over, Over};
use crate::book::Act;
use crate::error::{LawsError, Result};
use crate::expr::code::{CmpOp, Code, Fn1, Op};
use crate::expr::{compile, Node, Scope};
use std::collections::BTreeSet;

/// Takes a condition apart. Its comparisons are added to `leaves`, without a ramp. A let that is a condition is taken apart where it is
/// used, but worked out where it stands: `b` in it is that of the row, not a neighbour.
pub(super) fn gate(s: &mut PlaceScope<'_>, node: &Node, leaves: &mut Vec<Leaf>) -> Result<Gate> {
    match node {
        Node::And(parts) => Ok(Gate::And(gates(s, parts, leaves)?)),
        Node::Or(parts) => Ok(Gate::Or(gates(s, parts, leaves)?)),
        Node::Cmp(op, left, right) => {
            leaves.push(leaf(s, *op, left, right)?);
            Ok(Gate::Leaf(leaves.len() - 1))
        }
        Node::Name(name) => {
            let law = s.law;
            let Some((_, e)) = law.lets.iter().find(|(n, _)| n == name) else {
                return Err(LawsError::why(format!("{name} is no condition")));
            };
            let before = s.enter(None);
            let made = gate(s, &e.node, leaves);
            s.enter(before);
            made
        }
        Node::Call { name, plain, .. } if matches!(name.as_str(), "same" | "known") => {
            let settled = s.call(name, plain)?;
            let yes = settled.is_some_and(|n| n.ops == [Op::Const(1.0)]);
            Ok(Gate::Fixed(yes))
        }
        _ => Err(LawsError::why("a number is used as a condition")),
    }
}

fn gates(s: &mut PlaceScope<'_>, parts: &[Node], leaves: &mut Vec<Leaf>) -> Result<Vec<Gate>> {
    parts.iter().map(|p| gate(s, p, leaves)).collect()
}

/// One comparison. What is too long for one code is refused with that reason ([`Code::new`]).
fn leaf(s: &mut PlaceScope<'_>, op: CmpOp, left: &Node, right: &Node) -> Result<Leaf> {
    let (left, _) = compile(left, s)?;
    let (right, _) = compile(right, s)?;
    let mut margin = left.ops().to_vec();
    margin.extend_from_slice(right.ops());
    margin.push(Op::Sub);
    let size_of = Op::Fn1(Fn1::Abs);
    let mut size = left.ops().to_vec();
    size.push(size_of);
    size.extend_from_slice(right.ops());
    size.extend([size_of, Op::Add]);
    // What is told of a room is as good as a number: no step changes it.
    let still = |side: &Code| {
        side.ops().iter().all(|op| match op {
            Op::Slot(n) => s.gauges.get(*n).is_some_and(Gauge::is_told),
            _ => true,
        })
    };
    let threshold = [right, left].into_iter().find(still);
    Ok(Leaf {
        margin: Code::new(margin)?,
        size: Code::new(size)?,
        threshold,
        below: matches!(op, CmpOp::Lt | CmpOp::Le),
        strict: matches!(op, CmpOp::Lt | CmpOp::Gt),
        ramp: false,
    })
}

/// The conditions of every `if` in the actions of the law and in the lets that they use, for each neighbour of a `sum` too, and in the
/// energies of `with_mass` that its moves read (`masses`, see [`super::draft::Draft`]). The rates may hold several copies of one `if`; it
/// stands here once, because all copies change together.
pub(super) fn ifs(
    s: &mut PlaceScope<'_>,
    masses: &BTreeSet<(usize, String, String)>,
    leaves: &mut Vec<Leaf>,
) -> Result<Vec<Gate>> {
    let (book, law) = (s.book, s.law);
    let mut used: BTreeSet<&str> = BTreeSet::new();
    for e in law.acts.iter().flat_map(Act::exprs) {
        used.extend(e.node.names());
    }
    // A let uses only what stands before it, so going backwards finds all.
    for (name, e) in law.lets.iter().rev() {
        if used.contains(name.as_str()) {
            used.extend(e.node.names());
        }
    }
    let mut out = Vec::new();
    for (name, e) in &law.lets {
        if used.contains(name.as_str()) {
            inside(s, &e.node, leaves, &mut out)?;
        }
    }
    for e in law.acts.iter().flat_map(Act::exprs) {
        inside(s, &e.node, leaves, &mut out)?;
    }
    for (row, giver, taker) in masses {
        let Some(one) = book.settings.with_mass.get(*row) else {
            continue;
        };
        let before = s.carry(Some([giver.clone(), taker.clone()]));
        let made = inside(s, &one.energy.node, leaves, &mut out);
        s.carry(before);
        made?;
    }
    Ok(out)
}

fn inside(
    s: &mut PlaceScope<'_>,
    node: &Node,
    leaves: &mut Vec<Leaf>,
    out: &mut Vec<Gate>,
) -> Result<()> {
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        match n {
            Node::If(three) => {
                let [condition, ..] = &**three;
                out.push(gate(s, condition, leaves)?);
                todo.extend(n.parts().into_iter().rev());
            }
            Node::Call { name, plain, .. } if goes_over(name) => {
                let (x, whom) = over(name, plain)?;
                for (neighbour, _) in s.neighbours(x, whom)? {
                    let before = s.enter(Some(neighbour));
                    let made = inside(s, x, leaves, out);
                    s.enter(before);
                    made?;
                }
                if let Over::Links(Some(other)) = whom {
                    todo.push(other);
                }
            }
            _ => todo.extend(n.parts().into_iter().rev()),
        }
    }
    Ok(())
}
