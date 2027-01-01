//! The same code, but what stands in it more than once is worked out once.
//!
//! A let is copied in whole at each use, and lets use lets, so one part can stand in a rate dozens of times. While a code runs, nothing that it reads
//! changes: each copy gives the same bits. So the first one that is met is noted ([`Op::Note`]), and the others are jumped over ([`Op::Known`]).
//! What hangs on plain numbers alone is worked out before, by the same operations.
use super::code::{Code, Op};
use super::run::{run, NoEnv};
use crate::formula::Library;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Most parts of one code that are noted.
pub(super) const MOST_NOTED: usize = 64;
/// A part of fewer operations is worked out sooner than it is looked up.
const LEAST: usize = 4;

/// Operations that leave one value, in the order in which they run.
struct Part {
    /// Its own operations and the parts between them.
    steps: Rc<[Step]>,
    /// How many operations it has, all in it counted.
    size: usize,
    /// Its value, if nothing in it hangs on the world: at a place the numbers of the things there are plain numbers too.
    value: Option<f64>,
    /// In how many places it stands, a place inside another part counted once however often that one stands somewhere.
    places: usize,
}

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    /// An operation of its own.
    Op(Own),
    /// The part with this number.
    Part(usize),
}

/// An operation, told from others by its sort and its bits.
#[derive(Copy, Clone)]
struct Own {
    bits: [u64; 2],
    op: Op,
}

impl PartialEq for Own {
    fn eq(&self, other: &Own) -> bool {
        self.bits == other.bits
    }
}

impl Eq for Own {}

impl PartialOrd for Own {
    fn partial_cmp(&self, other: &Own) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Own {
    fn cmp(&self, other: &Own) -> Ordering {
        self.bits.cmp(&other.bits)
    }
}

fn own(op: Op) -> Step {
    Step::Op(Own { bits: bits(op), op })
}

/// All parts of a code; equal ones are one.
#[derive(Default)]
struct Parts {
    list: Vec<Part>,
    numbers: BTreeMap<Rc<[Step]>, usize>,
}

impl Parts {
    fn number(&mut self, steps: &[Step]) -> usize {
        if let Some(n) = self.numbers.get(steps) {
            return *n;
        }
        let mut size = 0;
        for step in steps {
            size += match step {
                Step::Op(_) => 1,
                Step::Part(n) => {
                    let part = &mut self.list[*n];
                    part.places += 1;
                    part.size
                }
            };
        }
        let n = self.list.len();
        let steps: Rc<[Step]> = steps.into();
        self.numbers.insert(Rc::clone(&steps), n);
        self.list.push(Part {
            steps,
            size,
            value: None,
            places: 0,
        });
        n
    }

    /// What an operation gives of these parts, if all of them have a value. None too if it gives none: then the run shall say so.
    fn settled(&self, lib: &Library, inputs: &[usize], op: Op) -> Option<f64> {
        if let Op::Const(x) = op {
            return Some(x);
        }
        if matches!(op, Op::Arg(_) | Op::Slot(_)) {
            return None;
        }
        if inputs.iter().any(|n| self.list[*n].value.is_none()) {
            return None;
        }
        let values = inputs.iter().filter_map(|n| self.list[*n].value);
        let ops: Vec<Op> = values.map(Op::Const).chain([op]).collect();
        run(lib, &Code::new(ops).ok()?, &NoEnv, &[], &mut Vec::new()).ok()
    }

    /// The number of the one part that `ops` are. None: they do not leave one value, or they are built as no text is.
    fn of(&mut self, lib: &Library, ops: &[Op]) -> Option<usize> {
        let mut stack: Vec<usize> = Vec::new();
        let mut steps: Vec<Step> = Vec::new();
        let mut at = 0;
        while let Some(op) = ops.get(at) {
            at += 1;
            let takes = match *op {
                Op::Const(_) | Op::Arg(_) | Op::Slot(_) => 0,
                Op::Neg | Op::PowI(_) | Op::Fn1(_) => 1,
                Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow => 2,
                Op::Min | Op::Max | Op::Atan2 | Op::Cmp(_) => 2,
                Op::Call(id) => lib.at(id)?.limits.len(),
                Op::SkipIfNot(n) | Op::SkipIfBelow(n) => {
                    let condition = stack.pop()?;
                    // Its last operation jumps over the other branch.
                    let middle = at + usize::from(n);
                    let Some(Op::Skip(m)) = ops.get(middle.checked_sub(1)?) else {
                        return None;
                    };
                    let end = middle + usize::from(*m);
                    let yes = self.of(lib, ops.get(at..middle - 1)?)?;
                    let no = self.of(lib, ops.get(middle..end)?)?;
                    // How far to jump is seen when the parts are put together again.
                    let first = own(match op {
                        Op::SkipIfNot(_) => Op::SkipIfNot(0),
                        _ => Op::SkipIfBelow(0),
                    });
                    let second = own(Op::Skip(0));
                    let steps = [condition, yes, no].map(Step::Part);
                    let [condition, yes, no] = steps;
                    stack.push(self.number(&[condition, first, yes, second, no]));
                    at = end;
                    continue;
                }
                Op::Skip(_) | Op::Known(..) | Op::Note(_) => return None,
            };
            let first = stack.len().checked_sub(takes)?;
            let value = self.settled(lib, &stack[first..], *op);
            steps.clear();
            steps.extend(stack.drain(first..).map(Step::Part));
            steps.push(own(*op));
            let n = self.number(&steps);
            self.list[n].value = value;
            stack.push(n);
        }
        let one = stack.pop()?;
        stack.is_empty().then_some(one)
    }

    /// Puts the operations of the part `n` behind `out`.
    fn put(&self, n: usize, noted: &BTreeMap<usize, u16>, out: &mut Vec<Op>) -> Option<()> {
        if let Some(x) = self.list.get(n)?.value {
            out.push(Op::Const(x));
            return Some(());
        }
        let from = out.len();
        let place = noted.get(&n).copied();
        if let Some(place) = place {
            out.push(Op::Known(place, 0));
        }
        let part = self.list.get(n)?;
        let mut jumps = Vec::new();
        for step in part.steps.iter() {
            match step {
                Step::Part(n) => self.put(*n, noted, out)?,
                Step::Op(Own { op, .. }) => {
                    let op = *op;
                    if matches!(op, Op::SkipIfNot(_) | Op::SkipIfBelow(_) | Op::Skip(_)) {
                        jumps.push(out.len());
                    }
                    out.push(op);
                }
            }
        }
        if let [first, second] = jumps[..] {
            let yes = u16::try_from(second - first).ok()?;
            let no = u16::try_from(out.len() - second - 1).ok()?;
            out[first] = match out[first] {
                Op::SkipIfNot(_) => Op::SkipIfNot(yes),
                _ => Op::SkipIfBelow(yes),
            };
            out[second] = Op::Skip(no);
        }
        if let Some(place) = place {
            out.push(Op::Note(place));
            out[from] = Op::Known(place, u16::try_from(out.len() - from - 1).ok()?);
        }
        Some(())
    }
}

/// A sort of operation and the bits of its number, so that equal ones are found; two numbers that differ in a bit are not equal.
fn bits(op: Op) -> [u64; 2] {
    match op {
        Op::Const(x) => [0, x.to_bits()],
        Op::Arg(n) => [1, u64::from(n)],
        Op::Slot(n) => [2, u64::from(n)],
        Op::Add => [3, 0],
        Op::Sub => [4, 0],
        Op::Mul => [5, 0],
        Op::Div => [6, 0],
        Op::Pow => [7, 0],
        Op::PowI(n) => [8, (u64::from(n.unsigned_abs()) << 1) | u64::from(n < 0)],
        Op::Neg => [9, 0],
        Op::Fn1(f) => [10, f as u64],
        Op::Min => [11, 0],
        Op::Max => [12, 0],
        Op::Atan2 => [13, 0],
        Op::Cmp(how) => [14, how as u64],
        Op::SkipIfNot(n) => [15, u64::from(n)],
        Op::SkipIfBelow(n) => [16, u64::from(n)],
        Op::Skip(n) => [17, u64::from(n)],
        Op::Call(id) => [18, u64::from(id.0)],
        Op::Known(place, n) => [19, u64::from(place) << 16 | u64::from(n)],
        Op::Note(place) => [20, u64::from(place)],
    }
}

/// The code `ops` with everything noted that is worth it, and how many places the notes need. None: nothing is.
pub(super) fn shared(lib: &Library, ops: &[Op]) -> Option<(Vec<Op>, usize)> {
    let mut parts = Parts::default();
    let whole = parts.of(lib, ops)?;
    let worth = |p: &Part| {
        let calls = |s: &Step| {
            matches!(
                s,
                Step::Op(Own {
                    op: Op::Call(_),
                    ..
                })
            )
        };
        p.value.is_none() && p.places > 1 && (p.size >= LEAST || p.steps.iter().any(calls))
    };
    let all = parts.list.iter().enumerate();
    let mut often: Vec<(usize, usize)> = all
        .filter(|(_, p)| worth(p))
        .map(|(n, p)| (p.size, n))
        .collect();
    often.sort_by(|a, b| b.cmp(a));
    often.truncate(MOST_NOTED);
    let noted: BTreeMap<usize, u16> = often.iter().map(|(_, n)| *n).zip(0..).collect();
    let mut out = Vec::new();
    parts.put(whole, &noted, &mut out)?;
    (out.len() < ops.len() || !noted.is_empty()).then_some((out, noted.len()))
}

#[cfg(test)]
mod tests {
    use super::super::code::CmpOp;
    use super::super::run::{Env, Stop};
    use super::*;
    use std::cell::Cell;

    /// Store n holds n + 0.1; counts how often it is read.
    struct Shelf(Cell<u32>);

    impl Env<f64> for Shelf {
        fn slot(&self, n: u32) -> Result<f64, Stop> {
            self.0.set(self.0.get() + 1);
            Ok(f64::from(n) + 0.1)
        }
    }

    fn both(ops: Vec<Op>) -> [(Result<f64, Stop>, u32); 2] {
        let lib = Library::default();
        let slow = Code::new(ops).unwrap();
        let mut quick = slow.clone();
        quick.quicken(&lib);
        assert_eq!(quick.ops(), slow.ops());
        [slow, quick].map(|code| {
            let shelf = Shelf(Cell::new(0));
            let value = run(&lib, &code, &shelf, &[], &mut Vec::new());
            (value, shelf.0.get())
        })
    }

    #[test]
    fn what_stands_twice_is_worked_out_once_and_gives_the_same_bits() {
        let part = [
            Op::Slot(1),
            Op::Slot(2),
            Op::Div,
            Op::Fn1(crate::expr::code::Fn1::Exp),
        ];
        let mut ops = part.to_vec();
        ops.extend(part);
        ops.push(Op::Mul);
        ops.extend(part);
        ops.push(Op::Add);
        let [slow, quick] = both(ops);
        assert_eq!(slow.0.unwrap().to_bits(), quick.0.unwrap().to_bits());
        assert_eq!((slow.1, quick.1), (6, 2));
    }

    #[test]
    fn a_part_in_a_branch_that_is_not_taken_is_worked_out_where_it_is_met() {
        let part = [Op::Slot(1), Op::Slot(2), Op::Mul, Op::Slot(3), Op::Add];
        for (left, right) in [(1.0, 2.0), (2.0, 1.0)] {
            let mut ops = vec![Op::Const(left), Op::Const(right), Op::Cmp(CmpOp::Lt)];
            ops.push(Op::SkipIfNot(part.len() as u16 + 1));
            ops.extend(part);
            ops.push(Op::Skip(1));
            ops.push(Op::Slot(4));
            ops.extend(part);
            ops.push(Op::Sub);
            let [slow, quick] = both(ops);
            assert_eq!(slow.0.unwrap().to_bits(), quick.0.unwrap().to_bits());
            assert!(quick.1 <= slow.1);
        }
    }

    #[test]
    fn plain_numbers_are_worked_out_before_and_what_has_no_value_still_says_so() {
        let ops = vec![
            Op::Const(0.1),
            Op::Const(0.2),
            Op::Add,
            Op::Slot(1),
            Op::Mul,
        ];
        let lib = Library::default();
        let (quick, notes) = shared(&lib, &ops).unwrap();
        assert_eq!((quick.len(), notes), (3, 0));
        let [slow, quick] = both(ops);
        assert_eq!(slow.0.unwrap().to_bits(), quick.0.unwrap().to_bits());
        let [slow, quick] = both(vec![Op::Const(1.0), Op::Const(0.0), Op::Div]);
        assert!(slow.0.is_err());
        assert_eq!(slow.0, quick.0);
    }
}
