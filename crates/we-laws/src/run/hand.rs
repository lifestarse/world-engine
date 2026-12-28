//! What comes from outside into a running world: a hand gives, takes and sets (`give` of kernel.py). As in [`super::world`] it is done wholly or not at all.
//!
//! An input ends the step of the island that it changes, and of no other. Only a new sort of store can touch more, because laws may wake by it:
//! then those are brought to now that are bound in another way afterwards.
use super::grains::Grains;
use super::motion;
use super::place::{Node, HEAT};
use super::store::{Owner, SlotId};
use super::world::{listed, World};
use super::T0;
use crate::book::settings::PACE;
use crate::book::{Grain, Kind};
use crate::error::{LawsError, Result};
use crate::quantity::Quantity;
use crate::text::g;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The account of the energy that a hand gives or takes.
pub(super) const HAND: &str = "~out.E.given/hand";

impl World {
    /// Gives something from outside, or takes it (negative): joules to `H` (the heat) or a store, or an amount of a kind, which brings
    /// its heat at the temperature of the node, else of `T_air` (refused in a hosted world). Booked on `~out.E.given/hand` and `~out.M.given/hand/<kind>` (`give`). The island is
    /// first brought exactly to now and its look-ahead dropped. Afterwards it is asked what it sends now. More than is there is refused.
    ///
    /// A kind or a field that the node did not have gets a store. Some laws may wake by that, here or where somebody looks at this node. So all islands
    /// that are bound in another way afterwards are brought to now too, by the laws of before, and then the laws that this touches are bound anew
    /// ([`World::place`] does the same). Every other island keeps its step. Heat may be taken down to 0 K, that not included.
    ///
    /// Mass comes with the speed of the node and is taken with it, so no speed changes; the energy of that motion is booked on `~out.E.given/hand`
    /// too. Taking the last mass of a node that moves is refused, because there would be a speed of nothing: set the speed to 0 before. A field
    /// such as height does not change with it; it can be given for itself.
    pub fn give(&mut self, node: &str, store: &str, amount: &Quantity) -> Result<()> {
        if !self.places.nodes.contains_key(node) {
            return Err(self.no_place(node, false));
        }
        let book = Arc::clone(&self.book);
        let done = self.deed(|w| match book.kinds.get(store) {
            Some(kind) => w.give_kind(node, kind, amount, None),
            None => w.give_joules(node, store, amount),
        });
        done.map_err(|e| e.at(node))
    }

    /// Gives an amount of a kind that comes with a temperature of its own, K, whatever the node has: something cold laid into a hot bed cools it.
    /// All else is as with [`World::give`], also the accounts, the laws that wake and the motion. A node without a temperature needs none here.
    ///
    /// Refused, with the world as it was: a T that is not finite or not above 0; a store that is no kind, for joules have no temperature; less than
    /// nothing, for what is taken has the temperature of the node (that is [`World::give`]); and whatever [`World::give`] refuses.
    pub fn give_at(
        &mut self,
        node: &str,
        kind: &str,
        amount: &Quantity,
        kelvin: f64,
    ) -> Result<()> {
        if !self.places.nodes.contains_key(node) {
            return Err(self.no_place(node, false));
        }
        if !(kelvin.is_finite() && kelvin > 0.0) {
            let why = format!("a T of {kelvin} K cannot be; it must be finite and above 0");
            return Err(LawsError::why(why).at(node));
        }
        let book = Arc::clone(&self.book);
        let Some(kind) = book.kinds.get(kind) else {
            let why =
                format!("\"{kind}\" is no kind of the book, and nothing else has a T of its own");
            return Err(LawsError::why(why).at(node));
        };
        let done = self.deed(|w| w.give_kind(node, kind, amount, Some(kelvin)));
        done.map_err(|e| e.at(node))
    }

    /// Sets a state from outside, such as a hand on a switch; within its limits. `node` may also name a link (`thing#0`).
    /// Another pace of time than 1 is `not_yet("time_rate other than 1")`.
    ///
    /// Who sends from its island is asked at once what it sends now, and who hears it is told (`ask_senders`). If a place is set, the steps of those who
    /// go by elsewhere end now too (`rouse`).
    ///
    /// Setting a speed, or the inertia of a node that moves, changes its energy of motion; the difference is booked on `~out.E.given/hand`. Setting a
    /// place books nothing. Refused: an inertia that is not above 0; a speed other than 0 for a node without mass.
    pub fn set(&mut self, node: &str, state: &str, value: &Quantity) -> Result<()> {
        let states = match (self.places.nodes.get(node), self.places.links.get(node)) {
            (Some(n), _) if n.outside => {
                return Err(LawsError::why("is outside; nothing changes it").at(node));
            }
            (Some(n), _) => &n.state,
            (None, Some(l)) => &l.state,
            (None, None) => return Err(self.no_place(node, true)),
        };
        let Some(&slot) = states.get(state) else {
            let there: Vec<&str> = states.keys().map(String::as_str).collect();
            let why = format!("has no state \"{state}\"; {}", listed(&there));
            return Err(LawsError::why(why).at(node));
        };
        let done = self.deed(|w| w.set_slot(slot, state, value));
        done.map_err(|e| e.at(node))
    }
}

/// Inputs. All of these are parts of a deed, which is taken back on an error.
impl World {
    /// Ready for an input at a node: its island stands at now.
    pub(super) fn ready(&mut self, node: &str) -> Result<()> {
        match self.island_of(node) {
            Some(island) => self.bring(island),
            // An outside node is in no island; it never changes.
            None => Ok(()),
        }
    }

    /// After an input at a node: what its island sends may be something else now.
    pub(super) fn tell_from(&mut self, node: &str) -> Result<()> {
        match self.island_of(node) {
            Some(island) => self.ask_senders(island),
            None => Ok(()),
        }
    }

    /// `own`: the temperature with which it comes, K; None: that of the node.
    fn give_kind(
        &mut self,
        node: &str,
        kind: &Kind,
        amount: &Quantity,
        own: Option<f64>,
    ) -> Result<()> {
        let x = finite(amount.in_unit(&self.book.units, &kind.dim)?)?;
        if own.is_some() && x < 0.0 {
            return Err(LawsError::why(
                "what is taken has the T of the node, so nobody can say another one",
            ));
        }
        let there = self.places.nodes.get(node).map(|n| &n.stuff);
        let new = !there.is_some_and(|s| s.contains_key(&kind.id));
        if new && x < 0.0 {
            return Err(LawsError::why(format!("has no {}", kind.id)));
        }
        if new {
            self.bring_touched(&only(node), |w| {
                let made = w.places.stuff(&w.book, &mut w.stores, node, &kind.id);
                made.map(|_| ())
            })?;
        } else {
            self.ready(node)?;
        }
        let warmth = if kind.c_p == 0.0 {
            T0
        } else if let Some(own) = own {
            own
        } else {
            match self.places.temperature(&self.book, &self.stores, node) {
                Some(t) => t,
                None => self.air()?,
            }
        };
        let before = self.motion_of(node)?;
        let slot = self
            .places
            .stuff(&self.book, &mut self.stores, node, &kind.id)?;
        let account = self.hand_of(kind)?;
        self.pay(slot, account, x, kind.grain)?;

        let heat = finite(x * (kind.h + kind.c_p * (warmth - T0)))?;
        if heat != 0.0 {
            let slot = self.node(node)?.heat;
            let account = self.stores.energy_account(HAND)?;
            self.pay(slot, account, heat, Grain::Fine)?;
        }
        if x < 0.0 && kind.kg != 0.0 {
            motion::no_empty_flight(&self.book, &self.stores, self.node(node)?)?;
        }
        // Next to 0 K the grains of the heat may round to nothing.
        if own.is_some() && !self.node(node)?.outside {
            self.still_warm(node)?;
        }
        self.pay_motion(node, before)?;
        if new {
            // This also asks what is sent now.
            return self.bind_touched(&only(node));
        }
        self.tell_from(node)
    }

    fn give_joules(&mut self, node: &str, store: &str, amount: &Quantity) -> Result<()> {
        let n = self.node(node)?;
        let outside = n.outside;
        let mut slot = match store {
            HEAT => Some(n.heat),
            _ => n.energy.get(store).copied(),
        };
        if slot.is_none() && !self.book.settings.fields.contains(store) {
            if n.state.contains_key(store) {
                return Err(LawsError::why(format!(
                    "{store} is a state; it is set, not given"
                )));
            }
            let there: Vec<&str> = std::iter::once(HEAT)
                .chain(n.energy.keys().map(String::as_str))
                .collect();
            return Err(LawsError::why(format!(
                "has no store \"{store}\"; {}, and any kind of the book can be given",
                listed(&there)
            )));
        }
        let joule = self.book.units.parse("J")?;
        let x = finite(amount.in_unit(&self.book.units, &joule)?)?;
        let new = slot.is_none();
        if new {
            self.bring_touched(&only(node), |w| {
                let made = w.places.field(&w.book, &mut w.stores, node, store);
                made.map(|_| ())
            })?;
            slot = Some(
                self.places
                    .field(&self.book, &mut self.stores, node, store)?,
            );
        } else {
            self.ready(node)?;
        }
        let Some(slot) = slot else {
            return Err(LawsError::why(format!("has no store \"{store}\"")));
        };
        let account = self.stores.energy_account(HAND)?;
        self.pay(slot, account, x, Grain::Fine)?;
        if store == HEAT && x < 0.0 && !outside {
            self.still_warm(node)?;
        }
        if new {
            // This also asks what is sent now.
            return self.bind_touched(&only(node));
        }
        self.tell_from(node)
    }

    /// The account of a kind that a hand gives or takes.
    pub(super) fn hand_of(&mut self, kind: &Kind) -> Result<SlotId> {
        let account = format!("~out.M.given/hand/{}", kind.id);
        self.stores.kind_account(&account, kind.grain)
    }

    /// The same grains into a store and out of an account. Refused if the store then holds less than it may.
    fn pay(&mut self, slot: SlotId, account: SlotId, x: f64, grain: Grain) -> Result<()> {
        let Some(row) = self.stores.row(slot).cloned() else {
            return Err(LawsError::why(format!(
                "there is no store number {}",
                slot.0
            )));
        };
        let had = self.stores.value(slot);
        let grains = Grains::of(&row.name, x, grain)?;
        self.stores.shift(slot, grains)?;
        self.stores.shift(account, grains.negated())?;
        let least = row.lo.unwrap_or(f64::NEG_INFINITY);
        if x < 0.0 && !row.fixed && self.stores.value(slot) < least {
            return Err(LawsError::why(format!(
                "{}: {} is asked for, but only {} is there",
                row.name,
                g(-x, 6),
                g(had - least, 6)
            )));
        }
        Ok(())
    }

    /// After heat was taken: is the node still above 0 K? Without anything that holds heat it must not owe any.
    pub(super) fn still_warm(&self, node: &str) -> Result<()> {
        let warm = match self.places.temperature(&self.book, &self.stores, node) {
            Some(t) => t > 0.0,
            None => {
                let left = self.read(node, "heat")?.map_or(0.0, |q| q.value);
                let all = self.stores.value(self.node(node)?.heat);
                // The difference of two large numbers: a hair below 0 is 0.
                left >= -1e-12 * all.abs().max(1.0)
            }
        };
        if warm {
            return Ok(());
        }
        Err(LawsError::why("more heat is asked for than is there"))
    }

    pub(super) fn node(&self, name: &str) -> Result<&Node> {
        let n = self.places.nodes.get(name);
        n.ok_or_else(|| LawsError::why("is no node"))
    }

    fn motion_of(&self, node: &str) -> Result<Grains> {
        motion::of_node(&self.book, &self.stores, self.node(node)?)
    }

    /// The hand gives what the motion of a node has more than `before`, or gets what it has less.
    fn pay_motion(&mut self, node: &str, before: Grains) -> Result<()> {
        let after = self.motion_of(node)?;
        if after == before {
            return Ok(());
        }
        let less = before.add_to(HAND, after.negated(), Grain::Fine)?;
        let account = self.stores.energy_account(HAND)?;
        self.stores.shift(account, less)
    }

    /// The temperature of the air of the world, K. In a hosted world nobody knows it for a node inside.
    fn air(&self) -> Result<f64> {
        if self.hosted {
            return Err(LawsError::why(
                "has no temperature, and in a hosted world the T_air of the book would be a guess",
            ));
        }
        let units = &self.book.units;
        match self.book.settings.world.get("T_air") {
            Some(q) => q.in_unit(units, &units.parse("K")?),
            None => Err(LawsError::why(
                "has no temperature, and the world has no T_air",
            )),
        }
    }

    fn set_slot(&mut self, slot: SlotId, state: &str, value: &Quantity) -> Result<()> {
        let dim = self.book.settings.word(state)?.dim.clone();
        let x = finite(value.in_unit(&self.book.units, &dim)?)?;
        even_pace(state, x)?;
        let Some(row) = self.stores.row(slot).cloned() else {
            return Err(LawsError::why(format!(
                "there is no store number {}",
                slot.0
            )));
        };
        let (lo, hi) = (
            row.lo.unwrap_or(f64::NEG_INFINITY),
            row.hi.unwrap_or(f64::INFINITY),
        );
        if x < lo || x > hi {
            return Err(LawsError::why(format!(
                "{state} = {} is outside its own range {}..{}",
                g(x, 6),
                g(lo, 6),
                g(hi, 6)
            )));
        }
        let Owner::Node(node) = &row.owner else {
            return Err(LawsError::why("is an account; nobody sets it").at(&row.name));
        };
        self.ready(node)?;
        let before = self.motion_of(node)?;
        self.stores.set_state(slot, x)?;
        let n = self.node(node)?;
        motion::check(&self.book, &self.stores, n)?;
        let ways = motion::movers(&self.book, n)?;
        if ways.iter().any(|m| m.speed == slot) {
            motion::no_empty_flight(&self.book, &self.stores, n)?;
        }
        self.pay_motion(node, before)?;
        self.tell_from(node)?;
        let island = self.island_of(node).filter(|i| {
            let island = self.binding.islands.get(*i);
            island.is_some_and(|i| i.ways.places.contains(&slot))
        });
        match island {
            Some(island) => self.rouse(island),
            None => Ok(()),
        }
    }

    /// No node and no link has another pace of time than 1, neither as a state nor as a fixed value.
    pub(super) fn all_even(&self) -> Result<()> {
        let nodes = self.places.nodes.values();
        let nodes = nodes.map(|n| (&n.name, &n.par, &n.state));
        let links = self.places.links.values();
        let links = links.map(|l| (&l.name, &l.par, &l.state));
        for (name, par, state) in nodes.chain(links) {
            let fixed = par.get(PACE).copied();
            let kept = state.get(PACE).map(|slot| self.stores.value(*slot));
            for x in fixed.into_iter().chain(kept) {
                even_pace(PACE, x).map_err(|e| e.at(name))?;
            }
        }
        Ok(())
    }

    /// Nothing has this name; says what there is.
    pub(super) fn no_place(&self, name: &str, links: bool) -> LawsError {
        let nodes = self.places.nodes.keys();
        let links = self.places.links.keys().filter(|_| links);
        let there: Vec<&str> = nodes.chain(links).map(String::as_str).collect();
        LawsError::why(format!("no place \"{name}\"; {}", listed(&there)))
    }
}

/// Time runs everywhere alike in this build; no step reads its pace.
fn even_pace(word: &str, x: f64) -> Result<()> {
    if word == PACE && x != 1.0 {
        return Err(LawsError::not_yet(format!("{PACE} other than 1")));
    }
    Ok(())
}

pub(super) fn only(node: &str) -> BTreeSet<String> {
    BTreeSet::from([node.to_string()])
}

fn finite(x: f64) -> Result<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(LawsError::why("the amount is not a finite number"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// Two nodes and two links that say how fast time runs, each once as a state and once as a fixed value.
    fn paced() -> World {
        let book = json!({"words": {PACE: ["1", "how fast time runs"]}});
        let things = json!({"x": {
            "nodes": {
                "n": {"state": {PACE: {"value": "1", "min": "0", "max": "2"}}},
                "o": {"par": {PACE: "1"}}
            },
            "links": [
                {"a": "n", "b": "o", "state": {PACE: "1"}},
                {"a": "n", "b": "o", "par": {PACE: "1"}}
            ]
        }});
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
        w.place("x", &c.things["x"]).unwrap();
        w
    }

    fn refusal(place: &str) -> String {
        format!("{place}: time_rate other than 1 is not in this build yet")
    }

    #[test]
    fn a_hand_cannot_change_the_pace_of_time() {
        let mut w = paced();
        let before = w.save().unwrap();
        for place in ["x.n", "x#0"] {
            // The last one is outside the range of the node too; the missing feature is told first.
            for x in [0.01, 0.0, 2.0, 5.0] {
                let e = w.set(place, PACE, &Quantity::plain(x)).unwrap_err();
                assert_eq!(e.to_string(), refusal(place), "{x}");
            }
            assert_eq!(w.save().unwrap(), before);
            w.set(place, PACE, &Quantity::plain(1.0)).unwrap();
        }
    }

    #[test]
    fn a_save_cannot_bring_another_pace_of_time() {
        let w = paced();
        let text = w.save().unwrap();
        assert!(World::load(Arc::clone(&w.book), &text).is_ok());
        for (place, path) in [
            ("x.n", "/stores/x.n.time_rate/value"),
            ("x.o", "/nodes/x.o/par/time_rate"),
            ("x#0", "/stores/x#0.time_rate/value"),
            ("x#1", "/links/x#1/par/time_rate"),
        ] {
            let mut saved: Value = serde_json::from_str(&text).unwrap();
            let x = saved.pointer_mut(path).unwrap();
            assert_eq!(*x, json!("3ff0000000000000"), "{path}");
            // 0.5
            *x = json!("3fe0000000000000");
            let e = World::load(Arc::clone(&w.book), &saved.to_string()).unwrap_err();
            assert_eq!(e.to_string(), refusal(place));
            // The other door, also with another book.
            let same = saved.to_string();
            saved["book"] = json!("0123456789abcdef0123456789abcdef");
            for text in [same, saved.to_string()] {
                let e = crate::run::save::load(Arc::clone(&w.book), &text).unwrap_err();
                assert_eq!(e.to_string(), refusal(place));
            }
        }
    }
}
