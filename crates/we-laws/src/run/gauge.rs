//! What an expression can read at a place. One formula each, for plain numbers and for lines with a band, so that a
//! condition is proved with the same arithmetic with which it is worked out (`World.read` of kernel.py, whose text
//! became code twice).
//!
//! In the code of a bound law `Op::Slot(n)` is number n of [`super::bind::Binding::gauges`], for as long as the law is bound:
//! the same word of a node with one store more is another gauge. What cannot change (a
//! number of a thing, everything kept in an outside node) is a constant in the code and has no gauge.
//! One exception: the temperature of the side that gives only when a flow runs back is always a gauge, because an outside
//! node may be empty, and the law must then rest only while something is asked of it. In a hosted world the temperature of every outside node
//! is a gauge too ([`Gauge::Told`]), and so is every other number that is told of its room, and each sum over what is told ([`Gauge::OfRoom`]).
use super::place::Node;
use super::store::SlotId;
use super::{Ms, T0};
use crate::book::Book;
use crate::expr::code::CmpOp;
use crate::expr::run::{Arith, Stop};
use crate::thing::LEAST_CAPACITY;
use std::collections::BTreeMap;

/// The cause in `Stop::Math` when a temperature is asked of a node that holds nothing with a heat capacity. It is no gap:
/// a law that reads it rests.
pub const EMPTY: &str = "the temperature of something empty";

/// The mass of a node is read with this much more, kg, so that a rate can be divided by it. A node whose mass is read as no more than
/// this has none: one grain of mass alone would be seen beside it.
pub const NO_MASS: f64 = 1e-30;

/// The heat of a node and what holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Warmth {
    pub node: String,
    pub heat: SlotId,
    /// Every kind of the node with h or c_p: store, h, c_p. Sorted by name of the kind.
    pub kinds: Vec<(SlotId, f64, f64)>,
    pub capacity0: f64,
}

impl Warmth {
    pub fn of(book: &Book, node: &Node) -> Warmth {
        Warmth::with(book, node, &node.stuff)
    }

    /// The same, if the node holds this stuff.
    pub(super) fn with(book: &Book, node: &Node, stuff: &BTreeMap<String, SlotId>) -> Warmth {
        let kinds = stuff.iter().filter_map(|(id, s)| {
            let k = book.kinds.get(id)?;
            (k.h != 0.0 || k.c_p != 0.0).then_some((*s, k.h, k.c_p))
        });
        Warmth {
            node: node.name.clone(),
            heat: node.heat,
            kinds: kinds.collect(),
            capacity0: node.capacity0,
        }
    }

    /// Is there a store of a kind that can hold heat (be it empty now)?
    pub fn can_hold_heat(&self) -> bool {
        self.kinds.iter().any(|(_, _, c_p)| *c_p != 0.0)
    }

    /// The sum of max(x, 0) x c_p.
    fn capacity<V: Arith, R: Reader<V>>(&self, at: &R) -> Result<V, Stop> {
        let holding = self.kinds.iter().filter(|(_, _, c_p)| *c_p != 0.0);
        total(holding.map(|(s, _, c_p)| there(at, *s)?.mul(V::of(*c_p))))
    }

    /// The heat above that of the same stuff at T0.
    fn content<V: Arith, R: Reader<V>>(&self, at: &R) -> Result<V, Stop> {
        let formed = self.kinds.iter().filter(|(_, h, _)| *h != 0.0);
        let formed = total(formed.map(|(s, h, _)| at.level(*s)?.mul(V::of(*h))))?;
        at.level(self.heat)?.sub(formed)
    }

    /// The same number as [`super::place::Places::temperature`].
    fn temperature<V: Arith, R: Reader<V>>(&self, at: &R) -> Result<V, Stop> {
        let capacity: V = self.capacity(at)?;
        let least = V::of(1e-9 * self.capacity0 + LEAST_CAPACITY);
        if !capacity.cmp(CmpOp::Gt, least)?.truth()? {
            return Err(Stop::Math(EMPTY));
        }
        let content: V = self.content(at)?;
        V::of(T0).add(content.div(capacity)?)
    }

    fn stores(&self) -> impl Iterator<Item = SlotId> + '_ {
        self.kinds.iter().map(|(s, _, _)| *s)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gauge {
    /// A state or a store of energy as it is.
    Level(SlotId),
    /// An amount of a kind, or of all kinds with a tag: the sum of max(x, 0).
    Amount(Vec<SlotId>),
    /// `a.m`: the sum of amount x kg, plus [`NO_MASS`].
    Mass(Vec<(SlotId, f64)>),
    /// `a.gas`: the sum of max(x, 0) / M.
    Moles(Vec<(SlotId, f64)>),
    /// `a.C`: the sum of max(x, 0) x c_p, plus 1e-30.
    Capacity(Warmth),
    /// `a.heat`: H minus the sum of x h.
    Heat(Warmth),
    /// `a.T`: T0 + heat / capacity (without the 1e-30), or [`EMPTY`] if the capacity is not above 1e-9 capacity0 + 1e-24.
    Temperature(Warmth),
    /// `a.T` or a word of an outside node in a hosted world: what was told of its room ([`super::host`]). No step changes it.
    Told(SlotId),
    /// Another gauge that reads nothing but what was told of a room, such as an amount of a kind there. No step changes it either.
    OfRoom(Box<Gauge>),
    /// `left`: the least of max(x, 0) / n over what a reaction uses up and is no gas.
    Left(Vec<(SlotId, f64)>),
    /// `a.age`, `l.age`: seconds since `born_ms`, plus `start_s`.
    Age { born_ms: Ms, start_s: f64 },
    /// `w.<cycle>`: the share 0..1 of a cycle that has passed.
    Phase { length_ms: Ms },
}

/// Where a gauge reads: an instant, or a stretch of a step.
pub trait Reader<V> {
    fn level(&self, s: SlotId) -> Result<V, Stop>;
    /// Seconds since an instant. From whole ms, so the same at every slicing.
    fn since(&self, born_ms: Ms) -> Result<V, Stop>;
    /// (now mod length) / length, from whole ms. Over a stretch that passes the end of the cycle: the band 0..1.
    fn phase(&self, length_ms: Ms) -> Result<V, Stop>;
}

/// What is in a store, never less than nothing.
fn there<V: Arith, R: Reader<V>>(at: &R, s: SlotId) -> Result<V, Stop> {
    Ok(at.level(s)?.max(V::of(0.0)))
}

/// The sum, from the first on; 0 of nothing.
fn total<V: Arith>(parts: impl Iterator<Item = Result<V, Stop>>) -> Result<V, Stop> {
    let mut sum: Option<V> = None;
    for part in parts {
        let part = part?;
        sum = Some(match sum {
            None => part,
            Some(before) => before.add(part)?,
        });
    }
    Ok(sum.unwrap_or(V::of(0.0)))
}

impl Gauge {
    /// The mass of a node. There is one way to add it up, so that everybody finds the same bits.
    pub fn mass(book: &Book, node: &Node) -> Gauge {
        Gauge::mass_of(book, &node.stuff)
    }

    /// The mass of this stuff.
    pub(super) fn mass_of(book: &Book, stuff: &BTreeMap<String, SlotId>) -> Gauge {
        let kinds = stuff.iter().filter_map(|(id, s)| {
            let kg = book.kinds.get(id)?.kg;
            (kg != 0.0).then_some((*s, kg))
        });
        Gauge::Mass(kinds.collect())
    }

    pub fn read<V: Arith, R: Reader<V>>(&self, at: &R) -> Result<V, Stop> {
        match self {
            Gauge::Level(s) | Gauge::Told(s) => at.level(*s),
            Gauge::OfRoom(gauge) => gauge.read(at),
            Gauge::Amount(kinds) => total(kinds.iter().map(|s| there(at, *s))),
            Gauge::Mass(kinds) => total(kinds.iter().map(|(s, kg)| at.level(*s)?.mul(V::of(*kg))))?
                .add(V::of(NO_MASS)),
            Gauge::Moles(kinds) => total(
                kinds
                    .iter()
                    .map(|(s, molar)| there(at, *s)?.div(V::of(*molar))),
            ),
            Gauge::Capacity(w) => w.capacity::<V, R>(at)?.add(V::of(1e-30)),
            Gauge::Heat(w) => w.content(at),
            Gauge::Temperature(w) => w.temperature(at),
            Gauge::Left(kinds) => {
                let mut least: Option<V> = None;
                for (s, n) in kinds {
                    let lasts = there(at, *s)?.div(V::of(*n))?;
                    least = Some(match least {
                        None => lasts,
                        Some(before) => before.min(lasts),
                    });
                }
                least.ok_or(Stop::Math(
                    "what is left of a reaction that uses up only gases",
                ))
            }
            Gauge::Age { born_ms, start_s } => at.since(*born_ms)?.add(V::of(*start_s)),
            Gauge::Phase { length_ms } => at.phase(*length_ms),
        }
    }

    /// The warmth that it reads, if it reads one.
    pub(super) fn warmth(&mut self) -> Option<&mut Warmth> {
        match self {
            Gauge::Capacity(w) | Gauge::Heat(w) | Gauge::Temperature(w) => Some(w),
            Gauge::OfRoom(gauge) => gauge.warmth(),
            Gauge::Level(_)
            | Gauge::Amount(_)
            | Gauge::Mass(_)
            | Gauge::Moles(_)
            | Gauge::Told(_)
            | Gauge::Left(_)
            | Gauge::Age { .. }
            | Gauge::Phase { .. } => None,
        }
    }

    /// The stores it reads.
    pub fn stores(&self) -> Vec<SlotId> {
        match self {
            Gauge::Level(s) | Gauge::Told(s) => vec![*s],
            Gauge::OfRoom(gauge) => gauge.stores(),
            Gauge::Amount(kinds) => kinds.clone(),
            Gauge::Mass(kinds) | Gauge::Moles(kinds) | Gauge::Left(kinds) => {
                kinds.iter().map(|(s, _)| *s).collect()
            }
            Gauge::Capacity(w) => w.stores().collect(),
            Gauge::Heat(w) | Gauge::Temperature(w) => {
                std::iter::once(w.heat).chain(w.stores()).collect()
            }
            Gauge::Age { .. } | Gauge::Phase { .. } => Vec::new(),
        }
    }

    /// The temperature of a node: that of its heat, or for an outside node of a hosted world what was told of its room. Whoever asks for it asks here.
    pub fn temperature(book: &Book, node: &Node) -> Gauge {
        match &node.room {
            Some(room) => room.gauge(),
            None => Gauge::Temperature(Warmth::of(book, node)),
        }
    }

    /// Does it stay as it is while a step runs, whatever the step does?
    pub fn is_told(&self) -> bool {
        matches!(self, Gauge::Told(_) | Gauge::OfRoom(_))
    }

    /// Does it change by time alone?
    pub fn is_clock(&self) -> bool {
        matches!(self, Gauge::Age { .. } | Gauge::Phase { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::line::{Line, Val};

    /// Stores by number, at 5 s after the start of the world; as lines they are `wide` to both sides.
    struct Shelf {
        levels: Vec<f64>,
        wide: f64,
    }

    impl Reader<f64> for Shelf {
        fn level(&self, s: SlotId) -> Result<f64, Stop> {
            Ok(self.levels[s.0 as usize])
        }
        fn since(&self, born_ms: Ms) -> Result<f64, Stop> {
            Ok((5000 - born_ms) as f64 / 1000.0)
        }
        fn phase(&self, length_ms: Ms) -> Result<f64, Stop> {
            Ok((5000 % length_ms) as f64 / length_ms as f64)
        }
    }

    impl Reader<Val> for Shelf {
        fn level(&self, s: SlotId) -> Result<Val, Stop> {
            let x = self.levels[s.0 as usize];
            Ok(match self.wide == 0.0 {
                true => Val::Still(x),
                false => Val::Line(Line::new(x, self.wide, 0.0)),
            })
        }
        fn since(&self, _: Ms) -> Result<Val, Stop> {
            Err(Stop::Unsure)
        }
        fn phase(&self, _: Ms) -> Result<Val, Stop> {
            Err(Stop::Unsure)
        }
    }

    fn s(n: u32) -> SlotId {
        SlotId(n)
    }

    /// Store 0 is the heat; 1 holds heat, 2 has heat in it already, 3 is overdrawn.
    fn warmth() -> Warmth {
        Warmth {
            node: "x.n".into(),
            heat: s(0),
            kinds: vec![(s(1), 0.0, 4.0), (s(2), 10.0, 0.0), (s(3), 0.0, 8.0)],
            capacity0: 8.0,
        }
    }

    fn all() -> Vec<Gauge> {
        vec![
            Gauge::Level(s(3)),
            Gauge::Amount(vec![s(1), s(3)]),
            Gauge::Mass(vec![(s(1), 2.0), (s(2), 1.0)]),
            Gauge::Moles(vec![(s(1), 0.5), (s(3), 0.5)]),
            Gauge::Capacity(warmth()),
            Gauge::Heat(warmth()),
            Gauge::Temperature(warmth()),
            Gauge::Left(vec![(s(1), 1.0), (s(2), 5.0)]),
        ]
    }

    const LEVELS: [f64; 4] = [110.0, 2.0, 3.0, -1.0];

    #[test]
    fn each_gauge_has_its_formula() {
        let shelf = Shelf {
            levels: LEVELS.to_vec(),
            wide: 0.0,
        };
        let want = [-1.0, 2.0, 7.0, 4.0, 8.0, 80.0, T0 + 10.0, 0.6];
        for (g, want) in all().iter().zip(want) {
            let x: f64 = g.read(&shelf).unwrap();
            assert!((x - want).abs() < 1e-12, "{g:?}: {x} is not {want}");
            // On lines that stand still: the same bits.
            let v: Val = g.read(&shelf).unwrap();
            assert_eq!(v, Val::Still(x), "{g:?}");
        }
        let age = Gauge::Age {
            born_ms: 1000,
            start_s: 60.0,
        };
        assert_eq!(age.read::<f64, _>(&shelf), Ok(64.0));
        let day = Gauge::Phase { length_ms: 4000 };
        assert_eq!(day.read::<f64, _>(&shelf), Ok(0.25));
        assert!(age.is_clock() && !Gauge::Level(s(0)).is_clock());
        assert_eq!(Gauge::Amount(Vec::new()).read::<f64, _>(&shelf), Ok(0.0));
    }

    #[test]
    fn a_line_holds_the_values_of_the_instants() {
        let lines = Shelf {
            levels: LEVELS.to_vec(),
            wide: 0.125,
        };
        for by in [-0.125, 0.0, 0.125] {
            let point = Shelf {
                levels: LEVELS.iter().map(|x| x + by).collect(),
                wide: 0.0,
            };
            for g in all() {
                let x: f64 = g.read(&point).unwrap();
                match g.read::<Val, _>(&lines).unwrap() {
                    Val::Still(y) => assert_eq!(x, y, "{g:?}"),
                    Val::Line(l) => assert!(l.lo() <= x && x <= l.hi(), "{g:?}: {x} {l:?}"),
                }
            }
        }
    }

    #[test]
    fn something_empty_has_no_temperature() {
        let t = Gauge::Temperature(warmth());
        let mut shelf = Shelf {
            levels: vec![5.0, 0.0, 3.0, 0.0],
            wide: 0.0,
        };
        assert_eq!(t.read::<f64, _>(&shelf), Err(Stop::Math(EMPTY)));
        assert_eq!(t.read::<Val, _>(&shelf), Err(Stop::Math(EMPTY)));
        // A billionth of what was there at first is nothing.
        shelf.levels[1] = 1e-9;
        assert_eq!(t.read::<f64, _>(&shelf), Err(Stop::Math(EMPTY)));
        shelf.levels[1] = 1e-6;
        assert!(t.read::<f64, _>(&shelf).is_ok());
        // It may run empty in this stretch.
        shelf.wide = 1e-3;
        assert_eq!(t.read::<Val, _>(&shelf), Err(Stop::Unsure));
    }

    #[test]
    fn a_gauge_tells_what_it_reads() {
        let t = Gauge::Temperature(warmth());
        assert_eq!(t.stores(), [s(0), s(1), s(2), s(3)]);
        assert_eq!(Gauge::Left(vec![(s(2), 5.0)]).stores(), [s(2)]);
        assert!(Gauge::Phase { length_ms: 1 }.stores().is_empty());
    }
}
