//! What there is in all, in grains (`total`, `off_by` of kernel.py), and the account of the outside.
use super::grains::Grains;
use super::motion;
use super::place::{Node, Places};
use super::store::{Owner, SlotId, Sort, Stores};
use super::world::World;
use crate::book::{Book, Grain, Kind};
use crate::error::{LawsError, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Steps of a share in one: 2^32.
const SHARE_STEPS: f64 = 4_294_967_296.0;
/// Grains of 2^-100 kg in one grain of 2^-64 of a unit that weighs 1 kg: 2^36.
const KG_STEPS: f64 = 68_719_476_736.0;

/// Everything that is kept, with what the outside gave or took and with what is under way. It never changes by a grain
/// but through [`super::World::place`]. The energy of motion is in `joules` ([`super::motion`]).
///
/// * The energy content of a kind is in the heat of its node already, so it is not counted a second time.
/// * One unit of a kind that is not counted in kg weighs a whole number of steps of 2^-36 kg here; the kg of its row are
///   rounded to that, always in the same way.
/// * A share in `parts` is rounded to the nearest step of 2^-32. For a share that is no multiple of it the sum is that of the
///   rounded shares: it still stands still while kinds are only moved, but it is not the exact product.
/// * `parts` holds only what this book keeps to the grain. A share is left out if some reaction with a kind that is not
///   counted in kg changes the sum of its rounded shares, or has numbers that are not whole: such a reaction (one that says
///   what it `keeps`, or that is balanced only nearly) changes it by its own rule, and no difference could tell a fault.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub joules: Grains,
    /// The mass of all kinds, in 2^-100 kg.
    pub kg: Grains,
    /// For kinds not counted in kg, by what one unit consists of: grains times the share, the share in steps of 2^-32.
    /// What is 0 is left out.
    pub parts: BTreeMap<String, Grains>,
}

impl Totals {
    /// Adds up all nodes and accounts. What does not fit the ledger is an error with the name of the sum.
    pub fn of(book: &Book, places: &Places, stores: &Stores) -> Result<Totals> {
        let kept = kept(book);
        let mut out = Totals::default();
        for node in places.nodes.values() {
            out.add_node(&kept, book, stores, node)?;
        }
        out.add_joules(motion::total(book, places, stores)?)?;
        for (slot, row) in stores.by_name() {
            if row.owner != Owner::Account {
                continue;
            }
            match row.sort {
                Sort::Energy => out.add_joules(held(stores, slot)?)?,
                Sort::Kind(_) => {
                    let kind = kind_of(book, &row.name).ok_or_else(|| {
                        LawsError::why("is an account of a kind that is not in the book")
                            .at(&row.name)
                    })?;
                    out.add_kind(&kept, kind, held(stores, slot)?)?;
                }
                Sort::State => {
                    return Err(LawsError::why("is an account and a state").at(&row.name));
                }
            }
        }
        out.parts.retain(|_, g| !g.is_zero());
        Ok(out)
    }

    /// The same for these nodes alone, without any account: what they hold, and the energy of their motion. Links hold nothing that is kept.
    pub fn of_nodes<'a>(
        book: &Book,
        stores: &Stores,
        nodes: impl IntoIterator<Item = &'a Node>,
    ) -> Result<Totals> {
        let kept = kept(book);
        let mut out = Totals::default();
        for node in nodes {
            out.add_node(&kept, book, stores, node)?;
            out.add_joules(motion::of_node(book, stores, node)?)?;
        }
        out.parts.retain(|_, g| !g.is_zero());
        Ok(out)
    }

    /// Adds what a node holds. The energy of its motion is not in it.
    fn add_node(
        &mut self,
        kept: &BTreeSet<&str>,
        book: &Book,
        stores: &Stores,
        node: &Node,
    ) -> Result<()> {
        for (id, slot) in &node.stuff {
            let kind = book.kinds.get(id).ok_or_else(|| {
                LawsError::why(format!("holds {id}, which is not in the book")).at(&node.name)
            })?;
            self.add_kind(kept, kind, held(stores, *slot)?)?;
        }
        for slot in std::iter::once(&node.heat).chain(node.energy.values()) {
            self.add_joules(held(stores, *slot)?)?;
        }
        Ok(())
    }

    fn add_joules(&mut self, x: Grains) -> Result<()> {
        self.joules = self
            .joules
            .add_to("the sum of all joules", x, Grain::Fine)?;
        Ok(())
    }

    fn add_kind(&mut self, kept: &BTreeSet<&str>, kind: &Kind, x: Grains) -> Result<()> {
        const KG: &str = "the sum of all kg";
        if kind.grain == Grain::Mass {
            self.kg = self.kg.add_to(KG, x, Grain::Mass)?;
            return Ok(());
        }
        let kg = times(KG, x, steps(kind.kg, KG_STEPS), kind.kg)?;
        self.kg = self.kg.add_to(KG, kg, Grain::Mass)?;
        for (part, share) in &kind.of {
            if !kept.contains(part.as_str()) {
                continue;
            }
            let name = format!("the sum of all {part}");
            let more = times(&name, x, steps(*share, SHARE_STEPS), *share)?;
            let sum = self.parts.entry(part.clone()).or_default();
            *sum = sum
                .plus(more)
                .ok_or_else(|| too_much(&name, x.amount(Grain::Fine) * share))?;
        }
        Ok(())
    }

    /// `self - o`; a part that one of them lacks counts as 0.
    pub fn minus(&self, o: &Totals) -> Result<Totals> {
        let parts = o.parts.iter().map(|(k, g)| (k.clone(), g.negated()));
        self.plus(&Totals {
            joules: o.joules.negated(),
            kg: o.kg.negated(),
            parts: parts.collect(),
        })
    }
    pub fn plus(&self, o: &Totals) -> Result<Totals> {
        let mut parts = self.parts.clone();
        for (part, g) in &o.parts {
            let sum = parts.entry(part.clone()).or_default();
            *sum = sum.plus(*g).ok_or_else(|| {
                let amount = (sum.amount(Grain::Fine) + g.amount(Grain::Fine)) / SHARE_STEPS;
                too_much(&format!("the sum of all {part}"), amount)
            })?;
        }
        parts.retain(|_, g| !g.is_zero());
        Ok(Totals {
            joules: self
                .joules
                .add_to("the sum of all joules", o.joules, Grain::Fine)?,
            kg: self.kg.add_to("the sum of all kg", o.kg, Grain::Mass)?,
            parts,
        })
    }
    /// Is every number 0?
    pub fn is_zero(&self) -> bool {
        self.joules.is_zero() && self.kg.is_zero() && self.parts.values().all(|g| g.is_zero())
    }
}

/// What these grains, and this change of the energy of motion, add to everything that is kept. A step whose books close adds nothing.
///
/// It is as exact as [`Totals::of`], but costs only what was moved. The shares are looked at only if the amount of a kind that has some changes.
pub(super) fn added(
    book: &Book,
    stores: &Stores,
    moved: &[(SlotId, Grains)],
    motion: impl IntoIterator<Item = Grains>,
) -> Result<Totals> {
    let (mut joules, mut kg) = (Balance::default(), Balance::default());
    let mut counted: BTreeMap<&str, (&Kind, Balance)> = BTreeMap::new();
    motion.into_iter().for_each(|x| joules.add(x));
    for (slot, x) in moved {
        let row = stores.row(*slot);
        let row = row.ok_or_else(|| LawsError::why(format!("no store number {}", slot.0)))?;
        match row.sort {
            Sort::Energy => joules.add(*x),
            Sort::Kind(Grain::Mass) => kg.add(*x),
            Sort::Kind(_) => {
                let kind = kind_of(book, &row.name).ok_or_else(|| {
                    LawsError::why("holds a kind that is not in the book").at(&row.name)
                })?;
                let sum = counted.entry(&kind.id);
                sum.or_insert_with(|| (kind, Balance::default())).1.add(*x);
            }
            Sort::State => {
                return Err(LawsError::why("is a state, and grains were moved").at(&row.name));
            }
        }
    }
    let mut out = Totals {
        joules: joules.sum("the sum of all joules", Grain::Fine)?,
        kg: kg.sum("the sum of all kg", Grain::Mass)?,
        ..Totals::default()
    };
    let mut changed = Vec::new();
    for (id, (kind, sum)) in counted {
        let sum = sum.sum(id, Grain::Fine)?;
        if !sum.is_zero() {
            changed.push((kind, sum));
        }
    }
    if !changed.is_empty() {
        let kept = kept(book);
        for (kind, sum) in changed {
            out.add_kind(&kept, kind, sum)?;
        }
        out.parts.retain(|_, g| !g.is_zero());
    }
    Ok(out)
}

/// A sum of grains that does not fit only if its end does not fit: what would pass the most on the way waits for terms of the other sign.
#[derive(Default)]
struct Balance {
    sum: Grains,
    waits: Vec<Grains>,
}

impl Balance {
    fn add(&mut self, x: Grains) {
        match self.sum.plus(x) {
            Some(sum) => self.sum = sum,
            None => self.waits.push(x),
        }
    }
    fn sum(mut self, name: &str, grain: Grain) -> Result<Grains> {
        while !self.waits.is_empty() {
            let waited = std::mem::take(&mut self.waits);
            let before = waited.len();
            waited.into_iter().for_each(|x| self.add(x));
            if self.waits.len() == before {
                return Err(LawsError::Ledger {
                    store: name.to_string(),
                    amount: self
                        .waits
                        .iter()
                        .fold(self.sum.amount(grain), |sum, x| sum + x.amount(grain)),
                    most: grain.most(),
                });
            }
        }
        Ok(self.sum)
    }
}

/// What a store adds to the sums: its grains, or for a fixed one only what was booked.
pub(super) fn held(stores: &Stores, s: SlotId) -> Result<Grains> {
    let row = stores
        .row(s)
        .ok_or_else(|| LawsError::why(format!("no store number {}", s.0)))?;
    if row.fixed {
        return Ok(stores.levels.booked.get(&s).copied().unwrap_or_default());
    }
    usize::try_from(s.0)
        .ok()
        .and_then(|i| stores.levels.grains.get(i).copied())
        .ok_or_else(|| LawsError::why("has no grains").at(&row.name))
}

/// `x` in whole steps, `per_one` of them in one; None: more than an i64 holds.
fn steps(x: f64, per_one: f64) -> Option<i64> {
    let whole = (x * per_one).round_ties_even();
    // Below 2^63 the conversion is exact.
    (whole.abs() < 9e18).then_some(whole as i64)
}

fn times(name: &str, x: Grains, n: Option<i64>, each: f64) -> Result<Grains> {
    n.and_then(|n| x.times(n))
        .ok_or_else(|| too_much(name, x.amount(Grain::Fine) * each))
}

fn too_much(name: &str, amount: f64) -> LawsError {
    LawsError::Ledger {
        store: name.to_string(),
        amount,
        most: Grain::Fine.most() / SHARE_STEPS,
    }
}

/// The shares of kinds not counted in kg that no reaction can change by a grain; see [`Totals`].
pub(super) fn kept(book: &Book) -> BTreeSet<&str> {
    let counted = |id: &str| book.kinds.get(id).filter(|k| k.grain == Grain::Fine);
    let mut out: BTreeSet<&str> = book
        .kinds
        .values()
        .filter(|k| k.grain == Grain::Fine)
        .flat_map(|k| k.of.keys().map(String::as_str))
        .collect();
    for r in book.reactions.values() {
        let whole = r.turn.values().all(|n| n.fract() == 0.0 && n.abs() < 1e9);
        out.retain(|part| {
            let mut touched = false;
            let mut net = 0_i128;
            for (id, n) in &r.turn {
                let Some(share) = counted(id).and_then(|k| k.of.get(*part)) else {
                    continue;
                };
                let Some(share) = steps(*share, SHARE_STEPS) else {
                    return false;
                };
                touched = true;
                net += i128::from(*n as i64) * i128::from(share);
            }
            !touched || (whole && net == 0)
        });
    }
    out
}

/// The kind that a store holds, from the end of its name: `x.n.kg.<kind>`, `~out.M.given/<law>/<kind>`.
pub(super) fn kind_of<'a>(book: &'a Book, store: &str) -> Option<&'a Kind> {
    book.kinds
        .values()
        .filter(|k| {
            store
                .strip_suffix(k.id.as_str())
                .is_some_and(|before| before.ends_with(".kg.") || before.ends_with('/'))
        })
        .max_by_key(|k| k.id.len())
}

/// One line of the account: what came into an outside store or went under way (positive), or came from it.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountRow {
    /// The name of the store, as in [`super::store::StoreRow::name`].
    pub name: String,
    pub amount: f64,
    pub unit: String,
}

/// All lines that are not 0, sorted by name.
pub fn account(book: &Book, stores: &Stores) -> Vec<AccountRow> {
    let mut out = Vec::new();
    for (slot, row) in stores.by_name() {
        let booked = stores.levels.booked.get(&slot).filter(|g| !g.is_zero());
        let (Some(booked), Some(grain)) = (booked, row.sort.grain()) else {
            continue;
        };
        let unit = match kind_of(book, &row.name) {
            Some(k) if row.sort != Sort::Energy => book.units.show(&k.dim),
            _ => "J".to_string(),
        };
        out.push(AccountRow {
            name: row.name.clone(),
            amount: booked.amount(grain),
            unit,
        });
    }
    out
}

impl World {
    /// The amount of each kind that an outside node has gained since it was placed (negative: it gave), in exact grains; what is 0 is left out.
    ///
    /// It is what the steps have booked that were taken. An island may still stand before now; [`World::look`] at now, and every
    /// [`World::take`] or [`World::pour`] at a node of that island, brings it there.
    ///
    /// Refused: a node that is not there, and one that is not outside, for that one holds what it gained.
    pub fn outside_gain(&self, node: &str) -> Result<BTreeMap<String, Grains>> {
        let Some(n) = self.places.nodes.get(node) else {
            return Err(self.no_place(node, false));
        };
        if !n.outside {
            let why = "is not outside; what it gained is among what it holds";
            return Err(LawsError::why(why).at(node));
        }
        let mut out = BTreeMap::new();
        for (kind, slot) in &n.stuff {
            let gained = held(&self.stores, *slot)?;
            if !gained.is_zero() {
                out.insert(kind.clone(), gained);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::json;

    fn book(reactions: serde_json::Value) -> Book {
        let text = json!({
            "world": {"T_air": "300 K"},
            "kinds": {
                "k": {"of": {"k": 1}},
                "whole_u": {"unit": "coin", "kg": "2 kg", "of": {"e": 2}},
                "half_u": {"unit": "coin", "kg": "1 kg", "of": {"e": 1}},
                "third_u": {"unit": "coin", "of": {"f": 0.3}}
            },
            "words": {"rate": ["s^-1", "how fast"]},
            "laws": [{"id": "l1", "on": ["a", "r"], "do": [{"turn": "a.rate*left"}]}],
            "reactions": reactions
        });
        let mut s = Sources::default();
        s.add("book", &text.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.book.is_some(), "{:?}", c.first_fault());
        c.book.unwrap()
    }

    #[test]
    fn a_share_that_a_reaction_changes_is_not_counted() {
        let even = json!([{"id": "r1", "by": ["l1"], "turn": {"whole_u": -1, "half_u": 2}}]);
        assert_eq!(kept(&book(even)), BTreeSet::from(["e", "f"]));
        let parts = json!([{"id": "r1", "by": ["l1"], "turn": {"whole_u": -0.5, "half_u": 1}}]);
        assert_eq!(kept(&book(parts)), BTreeSet::from(["f"]));
    }

    #[test]
    fn the_kind_of_a_store_is_told_from_its_name() {
        let b = book(json!([{"id": "r1", "by": ["l1"], "turn": {"whole_u": -1, "half_u": 2}}]));
        let id = |name: &str| kind_of(&b, name).map(|k| k.id.as_str());
        assert_eq!(id("x.n.kg.half_u"), Some("half_u"));
        assert_eq!(id("~out.M.given/l1/k"), Some("k"));
        assert_eq!(id("x.n.H"), None);
        assert_eq!(id("x.k"), None);
    }

    #[test]
    fn what_a_step_adds_is_found_to_the_grain() {
        let b = book(json!([{"id": "r1", "by": ["l1"], "turn": {"whole_u": -1, "half_u": 2}}]));
        let mut stores = Stores::default();
        let mut slot = |name: &str| stores.kind_account(name, Grain::Fine).unwrap();
        let (whole, half) = (slot("x.n.kg.whole_u"), slot("x.n.kg.half_u"));
        let heat = stores.energy_account("x.n.H").unwrap();
        let of = |x: f64| Grains::from_amount(x, Grain::Fine).unwrap();
        let one: Grains = "1".parse().unwrap();
        let more = |half_u: Grains, joules: Grains| {
            let moved = [(whole, of(-1.0)), (half, half_u), (heat, joules)];
            added(&b, &stores, &moved, [of(5.0)]).unwrap()
        };
        // One of 2 kg becomes two of 1 kg; 5 J of heat become motion.
        assert!(more(of(2.0), of(-5.0)).is_zero());
        assert_eq!(more(of(2.0), of(-5.0).plus(one).unwrap()).joules, one);
        // A grain of 2^-64 too much weighs 2^36 grains of 2^-100 kg, and has 2^32 steps of one e.
        let off = more(of(2.0).plus(one).unwrap(), of(-5.0));
        assert_eq!(off.kg, "68719476736".parse().unwrap());
        assert_eq!(off.parts["e"], "4294967296".parse().unwrap());
    }

    #[test]
    fn a_sum_that_is_0_may_pass_the_most_on_its_way() {
        let most = Grains::from_amount(1e38, Grain::Fine).unwrap();
        let sum = |all: &[Grains]| {
            let mut sum = Balance::default();
            all.iter().for_each(|x| sum.add(*x));
            sum.sum("x", Grain::Fine)
        };
        let back = most.negated();
        assert_eq!(sum(&[most, most, back, back]).unwrap(), Grains::ZERO);
        assert_eq!(sum(&[back, back, back, most, most]).unwrap(), back);
        assert!(sum(&[most, most]).is_err());
    }

    #[test]
    fn sums_are_exact_and_a_missing_part_is_0() {
        let one = |x: f64| Grains::from_amount(x, Grain::Fine).unwrap();
        let a = Totals {
            joules: one(5.0),
            kg: Grains::ZERO,
            parts: BTreeMap::from([("e".to_string(), one(1.0))]),
        };
        let b = Totals {
            joules: one(5.0),
            ..Totals::default()
        };
        assert!(a.minus(&a).unwrap().is_zero());
        assert_eq!(a.minus(&b).unwrap().parts["e"], one(1.0));
        assert_eq!(b.minus(&a).unwrap().parts["e"], one(-1.0));
        assert_eq!(b.plus(&a).unwrap().joules, one(10.0));
        assert_eq!(steps(0.25, SHARE_STEPS), Some(1 << 30));
        assert_eq!(steps(1e300, SHARE_STEPS), None);
    }
}
