//! A share of a node as a value: taken out of one world and poured or placed into another. As in [`super::world`] it is done wholly or not at all.
//!
//! What is taken and what is left add up to the grain, for every kind and for the heat. All of it is booked on the accounts of the hand, as with
//! [`World::give`], so over two worlds these accounts cancel.
//!
//! A kind that the caller does not name goes along with the common share ([`Share::all`]), so nothing is left behind by being forgotten.
//!
//! The numbers of a node (`par`) do not go along, for they never change in a running world. Whoever divides something takes all of it and
//! places each part with numbers of its own, also the part that stays.
use super::books::{added, held};
use super::grains::Grains;
use super::hand::{only, HAND};
use super::motion;
use super::world::World;
use super::T0;
use crate::book::{Book, Grain, Kind};
use crate::error::{LawsError, Result};
use crate::text::g;
use crate::thing::{NodeRow, Thing, LEAST_CAPACITY};
use std::collections::BTreeMap;
use std::sync::Arc;

/// How the heat of a lot is called in a message.
const ITS_HEAT: &str = "the heat of a lot";

/// Stuff with its heat, its states and its age, in no world.
#[derive(Clone, Debug, PartialEq)]
pub struct Lot {
    /// By kind. What is 0 is left out.
    stuff: BTreeMap<String, Grains>,
    /// With the energy content of the kinds in it, as in a node.
    heat: Grains,
    /// In the unit of the word.
    states: BTreeMap<String, f64>,
    age_s: f64,
}

/// How much of a node is taken, 0..=1.
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    /// Of every kind that is not named in `of`.
    pub all: f64,
    /// Of these kinds. One that the node does not have changes nothing.
    pub of: BTreeMap<String, f64>,
}

impl Share {
    /// All there is.
    pub fn whole() -> Share {
        Share {
            all: 1.0,
            of: BTreeMap::new(),
        }
    }

    fn check(&self, book: &Book) -> Result<()> {
        let named = self.of.iter().map(|(kind, x)| (kind.as_str(), *x));
        for (what, x) in named.chain([("everything", self.all)]) {
            if !(0.0..=1.0).contains(&x) {
                let why = format!(
                    "a share of {} of {what} cannot be; it goes from 0 to 1",
                    g(x, 6)
                );
                return Err(LawsError::why(why));
            }
        }
        self.of.keys().try_for_each(|id| known(book, id).map(drop))
    }
}

impl Lot {
    /// Stuff at a temperature: the heat is the sum of amount x (h + c_p x (T - T0)). It has no states, and its age is 0.
    ///
    /// Refused: a kind that is not in the book; less than nothing of one; a T that is not finite or not above 0; more heat than the ledger holds.
    pub fn at(book: &Book, stuff: BTreeMap<String, Grains>, kelvin: f64) -> Result<Lot> {
        if !(kelvin.is_finite() && kelvin > 0.0) {
            let why = format!("a T of {kelvin} K cannot be; it must be finite and above 0");
            return Err(LawsError::why(why));
        }
        for (id, x) in &stuff {
            known(book, id)?;
            if x.is_negative() {
                return Err(LawsError::why(format!("less than nothing of {id}")));
            }
        }
        let mut stuff = stuff;
        stuff.retain(|_, x| !x.is_zero());
        let heat = heat_of(book, &stuff, kelvin)?;
        Ok(Lot {
            stuff,
            heat,
            states: BTreeMap::new(),
            age_s: 0.0,
        })
    }

    pub fn stuff(&self) -> &BTreeMap<String, Grains> {
        &self.stuff
    }

    /// The temperature, K. None for an empty lot, and for one that holds nothing that can have a temperature.
    pub fn kelvin(&self, book: &Book) -> Option<f64> {
        let (mut capacity, mut content) = (0.0, 0.0);
        for (id, x) in &self.stuff {
            let k = book.kinds.get(id)?;
            let x = x.amount(k.grain);
            capacity += x * k.c_p;
            content += x * k.h;
        }
        let heat = self.heat.amount(Grain::Fine) - content;
        (capacity > LEAST_CAPACITY).then(|| T0 + heat / capacity)
    }

    /// Seconds, as the node counted them from which it was taken.
    pub fn age_s(&self) -> f64 {
        self.age_s
    }

    /// Makes the row of a node that is to be placed hold this lot, as nearly as plain numbers can say it. Its own stuff, energy and T do not count.
    fn fill(&self, book: &Book, row: &mut NodeRow) -> Result<()> {
        if row.outside {
            return Err(LawsError::why(
                "is outside; a lot can only be placed inside",
            ));
        }
        row.stuff.clear();
        for (id, x) in &self.stuff {
            let kind = known(book, id)?;
            row.stuff.insert(id.clone(), x.amount(kind.grain));
        }
        row.energy.clear();
        row.temperature = self.kelvin(book);
        row.age = self.age_s;
        for (word, x) in &self.states {
            let motion = book.settings.motions.get(word);
            if let Some(state) = row.state.get_mut(word) {
                let low = state.min.is_some_and(|m| *x < m);
                if low || state.max.is_some_and(|m| *x > m) {
                    return Err(LawsError::why(format!(
                        "{word} = {} is outside its own range {}..{}",
                        g(*x, 6),
                        g(state.min.unwrap_or(f64::NEG_INFINITY), 6),
                        g(state.max.unwrap_or(f64::INFINITY), 6)
                    )));
                }
                state.value = *x;
            } else if motion.is_some_and(|m| row.state.contains_key(&m.speed)) {
                // Where something can move, its place becomes a state when it is placed, and starts from this number.
                row.par.insert(word.clone(), *x);
            } else {
                return Err(no_state(word));
            }
        }
        Ok(())
    }
}

impl World {
    /// Takes a share of a node out of the world, with its heat, its states and its age. The island is first brought exactly to now.
    ///
    /// The amount of each kind is rounded once to grains, and the same grains are subtracted. The heat of the lot is that of its stuff at the T of the
    /// node, and the rest keeps the difference; of the two the one with less heat capacity is worked out and the other one gets what remains, so that a
    /// trace does not get the rounding of a large heap. Both have the T of before to rounding. After the share 1 nothing at all is left.
    ///
    /// Refused, with the world as it was: a share below 0 or above 1; a named kind that is not in the book; an outside node; a node that moves; a node
    /// with something in a store of energy or in a field such as height, for no lot can say whose it would be.
    pub fn take(&mut self, node: &str, share: &Share) -> Result<Lot> {
        if !self.places.nodes.contains_key(node) {
            return Err(self.no_place(node, false));
        }
        let done = share.check(&self.book).and_then(|()| {
            self.deed(|w| {
                w.ready(node)?;
                w.resting(node)?;
                w.take_lot(node, share)
            })
        });
        done.map_err(|e| e.at(node))
    }

    /// Pours a lot into a node that is there. The heats add up, so the temperatures mix. The age of the node stays.
    ///
    /// A kind that the node did not have gets a store, and laws may wake by that, as with [`World::give`]. The lot itself is not used up: who pours it
    /// twice has given it twice, and the accounts of the hand say so.
    ///
    /// Refused, with the world as it was: an outside node; a node that moves; a node with something in a store of energy or in a field; a state of the lot
    /// that the node does not have or has with another value, for nobody can say what the two would be together; a kind that is not in the book.
    pub fn pour(&mut self, node: &str, lot: &Lot) -> Result<()> {
        if !self.places.nodes.contains_key(node) {
            return Err(self.no_place(node, false));
        }
        let done = self.deed(|w| w.pour_lot(node, lot));
        done.map_err(|e| e.at(node))
    }

    /// Puts a thing into a hosted world, as [`World::place_in`] does, with a lot in each node that is named in `lots` by its name in the thing. Of
    /// such a node the stuff, the energy and the T of the thing do not count; its age and the states that the lot has are those of the lot. What comes with
    /// a lot is booked as given by the hand and not as placed.
    ///
    /// What counts as little in such a node hangs on what the lot brings, as if the thing had been written with it.
    ///
    /// Refused, with the world as it was: a lot for a node that is not there, is outside or moves; a state of the lot that the node does not have,
    /// or outside the range that it has there; a kind that is not in the book; and whatever [`World::place_in`] refuses.
    pub fn place_lot(
        &mut self,
        id: &str,
        thing: &Thing,
        rooms: &BTreeMap<String, String>,
        lots: &BTreeMap<String, Lot>,
    ) -> Result<()> {
        let mut filled = thing.clone();
        for (name, lot) in lots {
            let at = format!("{id}.{name}");
            let Some(row) = filled.nodes.get_mut(name) else {
                return Err(LawsError::why("has a lot, but is no node").at(&at));
            };
            lot.fill(&self.book, row).map_err(|e| e.at(&at))?;
        }
        self.deed(|w| {
            w.place_in(id, &filled, rooms)?;
            for (name, lot) in lots {
                let at = format!("{id}.{name}");
                w.make_exact(&at, lot).map_err(|e| e.at(&at))?;
            }
            Ok(())
        })
    }
}

/// All of these are parts of a deed, which is taken back on an error.
impl World {
    /// Refuses a node of which nobody can say what a share of it is, or what comes of it when something is added.
    fn resting(&self, node: &str) -> Result<()> {
        let n = self.node(node)?;
        if n.outside {
            return Err(LawsError::why(
                "is outside; it has no share and takes no lot",
            ));
        }
        for way in motion::movers(&self.book, n)? {
            let speed = self.stores.value(way.speed);
            if speed != 0.0 {
                let v = g(speed, 6);
                let why =
                    format!("moves with a speed of {v}; stop it before you divide or fill it");
                return Err(LawsError::why(why));
            }
        }
        for (word, slot) in &n.energy {
            if !held(&self.stores, *slot)?.is_zero() {
                let x = g(self.stores.value(*slot), 6);
                let why = format!("has {x} J under {word}, and no lot can carry that");
                return Err(LawsError::why(why));
            }
        }
        Ok(())
    }

    fn take_lot(&mut self, node: &str, share: &Share) -> Result<Lot> {
        let book = Arc::clone(&self.book);
        let n = self.node(node)?.clone();
        let mut all = Lot {
            stuff: BTreeMap::new(),
            heat: held(&self.stores, n.heat)?,
            states: BTreeMap::new(),
            age_s: n.age_s + (self.now_ms - n.born_ms) as f64 / 1000.0,
        };
        for (word, slot) in &n.state {
            all.states.insert(word.clone(), self.stores.value(*slot));
        }
        let (mut taken, mut rest) = (BTreeMap::new(), BTreeMap::new());
        for (id, slot) in &n.stuff {
            let x = held(&self.stores, *slot)?;
            if x.is_zero() {
                continue;
            }
            let part = share.of.get(id).copied().unwrap_or(share.all);
            let part = x.part(part);
            let part = part.ok_or_else(|| LawsError::why("a share goes from 0 to 1"))?;
            let kind = known(&book, id)?;
            let left = x.add_to(id, part.negated(), kind.grain)?;
            all.stuff.insert(id.clone(), x);
            if !left.is_zero() {
                rest.insert(id.clone(), left);
            }
            if part.is_zero() {
                continue;
            }
            taken.insert(id.clone(), part);
            let account = self.hand_of(kind)?;
            self.stores.shift(*slot, part.negated())?;
            self.stores.shift(account, part)?;
        }
        // Without anything that has a temperature the energy content at T0 is all there is.
        let t = all.kelvin(&book).unwrap_or(T0);
        let heat = if taken.is_empty() {
            Grains::ZERO
        } else if capacity(&book, &rest)? <= capacity(&book, &taken)? {
            let stays = heat_of(&book, &rest, t)?;
            all.heat.add_to(ITS_HEAT, stays.negated(), Grain::Fine)?
        } else {
            heat_of(&book, &taken, t)?
        };
        let account = self.stores.energy_account(HAND)?;
        self.stores.shift(n.heat, heat.negated())?;
        self.stores.shift(account, heat)?;
        // Next to 0 K the grains of the heat may round to nothing.
        self.still_warm(node)?;
        self.tell_from(node)?;
        Ok(Lot {
            stuff: taken,
            heat,
            ..all
        })
    }

    fn pour_lot(&mut self, node: &str, lot: &Lot) -> Result<()> {
        let book = Arc::clone(&self.book);
        for id in lot.stuff.keys() {
            known(&book, id)?;
        }
        let there = &self.node(node)?.stuff;
        let new: Vec<&String> = lot
            .stuff
            .keys()
            .filter(|id| !there.contains_key(*id))
            .collect();
        // Before a store is made: an outside node would keep it.
        self.resting(node)?;
        if new.is_empty() {
            self.ready(node)?;
        } else {
            self.bring_touched(&only(node), |w| {
                for id in &new {
                    w.places.stuff(&w.book, &mut w.stores, node, id)?;
                }
                Ok(())
            })?;
        }
        // On the way to now it may have changed.
        self.resting(node)?;
        for (word, x) in &lot.states {
            let slot = self.node(node)?.state.get(word).copied();
            let here = self.stores.value(slot.ok_or_else(|| no_state(word))?);
            if here != *x {
                let (here, x) = (g(here, 6), g(*x, 6));
                let why = format!("{word} is {here} here and {x} in the lot; the two do not mix");
                return Err(LawsError::why(why));
            }
        }
        for (id, x) in &lot.stuff {
            let slot = self.places.stuff(&self.book, &mut self.stores, node, id)?;
            let account = self.hand_of(known(&book, id)?)?;
            self.stores.shift(slot, *x)?;
            self.stores.shift(account, x.negated())?;
        }
        let slot = self.node(node)?.heat;
        let account = self.stores.energy_account(HAND)?;
        self.stores.shift(slot, lot.heat)?;
        self.stores.shift(account, lot.heat.negated())?;
        self.still_warm(node)?;
        if new.is_empty() {
            return self.tell_from(node);
        }
        // This also asks what is sent now.
        self.bind_touched(&only(node))
    }

    /// The node was just placed with the plain numbers of a lot ([`Lot::fill`]). Gives it the very grains of the lot, and books them on the hand
    /// instead of as placed.
    fn make_exact(&mut self, node: &str, lot: &Lot) -> Result<()> {
        self.resting(node)?;
        let book = Arc::clone(&self.book);
        let n = self.node(node)?.clone();
        let mut moved = Vec::new();
        for (id, x) in &lot.stuff {
            let Some(slot) = n.stuff.get(id) else {
                return Err(LawsError::why(format!("has no {id}")));
            };
            let kind = known(&book, id)?;
            let has = held(&self.stores, *slot)?;
            moved.push((*slot, x.add_to(id, has.negated(), kind.grain)?));
            moved.push((self.hand_of(kind)?, x.negated()));
        }
        let has = held(&self.stores, n.heat)?;
        let more = lot.heat.add_to(ITS_HEAT, has.negated(), Grain::Fine)?;
        moved.push((n.heat, more));
        moved.push((self.stores.energy_account(HAND)?, lot.heat.negated()));
        for (slot, x) in &moved {
            self.stores.shift(*slot, *x)?;
        }
        // Less by what it was placed with: that came from the hand.
        let change = added(&self.book, &self.stores, &moved, [])?;
        self.placed = self.placed.plus(&change)?;
        self.still_warm(node)?;
        self.tell_from(node)
    }
}

fn known<'a>(book: &'a Book, id: &str) -> Result<&'a Kind> {
    let kind = book.kinds.get(id);
    kind.ok_or_else(|| LawsError::why(format!("unknown kind {id}; describe it first")))
}

fn no_state(word: &str) -> LawsError {
    LawsError::why(format!("has no state \"{word}\", but the lot has one"))
}

/// J/K.
fn capacity(book: &Book, stuff: &BTreeMap<String, Grains>) -> Result<f64> {
    let mut sum = 0.0;
    for (id, x) in stuff {
        let k = known(book, id)?;
        sum += x.amount(k.grain) * k.c_p;
    }
    Ok(sum)
}

/// The heat of stuff at a temperature, with its energy content, rounded once to grains.
fn heat_of(book: &Book, stuff: &BTreeMap<String, Grains>, kelvin: f64) -> Result<Grains> {
    let mut sum = 0.0;
    for (id, x) in stuff {
        let k = known(book, id)?;
        sum += x.amount(k.grain) * (k.h + k.c_p * (kelvin - T0));
    }
    Grains::of(ITS_HEAT, sum, Grain::Fine)
}
