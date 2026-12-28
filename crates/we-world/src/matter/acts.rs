//! What an act does to a lump: heating, cutting, pouring together, eating. Each works on the matter as it is when
//! the act lands, and none of them loses a grain.
use super::air::{medium, Cell};
use super::run_through;
use crate::dispatch::MASS_EPS_KG;
use crate::engine::Engine;
use std::collections::{BTreeMap, BTreeSet};
use we_acts_material::common::{MatterOp, Piece};
use we_contracts::actions::TargetRef;
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Bed, Lump, Sink};
use we_contracts::makeup;
use we_contracts::scales::{ItemKind, ItemSize, PersonSlot, PlaceSlot};
use we_core::id::{ActorId, ItemId, PlaceId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};

/// The marks of what was heated through, and of what was not.
pub(super) const COOKED: &str = "cooked";
const UNDER: &str = "under";
/// The mark that an act gives to what lay in the heat for too long.
const BURNT: &str = "burnt";

/// What came of heating a thing.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Heated {
    /// Its inside got as hot as it should.
    Through,
    Under,
    /// Hot enough, and for too long.
    Burnt,
}

fn spec_key(spec: &str) -> Result<SpecKey, String> {
    SpecKey::new(spec).map_err(|e| format!("bad spec {spec}: {e}"))
}

fn lying_at(place: PlaceId) -> ItemAt {
    ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: place,
        pos: None,
    }
}

/// The size class by the largest dimension, as `ItemSize` has it.
fn size_of(lump: &Lump) -> ItemSize {
    match lump.shape.size_m {
        m if m < 0.05 => ItemSize::Tiny,
        m if m < 0.3 => ItemSize::Small,
        m if m < 1.0 => ItemSize::Medium,
        m if m < 2.0 => ItemSize::Large,
        _ => ItemSize::Huge,
    }
}

/// A piece of a cut with all that could be refused looked up.
struct Laid {
    spec: SpecKey,
    kind: ItemKind,
    at: ItemAt,
    owner: Option<ActorId>,
}

impl<S: EventStore> Engine<S> {
    /// A thing and its lump, brought to `at`. Err also when the air of a place where it lay before is unknown: what it is now
    /// nobody can tell then, and its stays are kept.
    fn matter_at(&mut self, id: ItemId, at: Instant) -> Result<(Item, Lump), String> {
        let it = self.st.items.get(id).ok_or("there is no such thing")?;
        if it.lump.is_none() {
            return Err(format!("{} has no matter that is known", it.spec.as_str()));
        }
        self.bring_item(id, at);
        let it = self.st.items.get(id).ok_or("nothing is left of it")?;
        let lump = it.lump.clone().ok_or("it has no matter")?;
        if !lump.past.is_empty() {
            return Err("nobody knows what became of it where it lay before".into());
        }
        Ok((it.clone(), lump))
    }

    /// Stores the lump of a thing, with the spec it has from now on.
    fn store_lump(&mut self, id: ItemId, mut lump: Lump, spec: Option<SpecKey>) {
        let mut keys = we_sim::gear::keys_in(&self.st, id);
        let respec = spec.is_some();
        if let Some(it) = self.st.items.get_mut(id) {
            if let Some(spec) = spec {
                lump.shape_as(spec.as_str());
                it.spec = spec;
            }
            it.set_lump(lump);
        }
        if respec {
            keys.extend(we_sim::gear::keys_in(&self.st, id));
            let holder = self.st.items.holder_of(id);
            self.recount_holder(holder, &keys);
        }
    }

    /// The counters of who carries things follow the things.
    fn recount_holder(&mut self, holder: Option<ActorId>, keys: &BTreeSet<&'static str>) {
        if let Some(ActorId::Person(p)) = holder {
            we_sim::gear::recount(&mut self.st, p, keys);
        }
    }

    /// Does one operation on a thing, brought to `at` first. Some = what came of heating. Err = the text of the gap; then the
    /// operation changed nothing.
    pub(crate) fn matter_op(
        &mut self,
        thing: ItemId,
        op: &MatterOp,
        by: ActorId,
        at: Instant,
    ) -> Result<Option<Heated>, String> {
        match op {
            MatterOp::Mark { add, remove } => {
                let (_, mut lump) = self.matter_at(thing, at)?;
                for mark in remove {
                    lump.marks.remove(mark);
                }
                lump.marks.extend(add.iter().cloned());
                self.store_lump(thing, lump, None);
                Ok(None)
            }
            MatterOp::Heat {
                medium,
                seconds,
                done_k,
                into,
                marks,
            } => self
                .heat_matter(thing, medium, *seconds, *done_k, into.as_deref(), marks, at)
                .map(Some),
            MatterOp::Cut { pieces, left } => self
                .cut_matter(thing, pieces, left.as_deref(), by, at)
                .map(|()| None),
            MatterOp::Become { spec, marks } => {
                let spec = spec_key(spec)?;
                let (_, mut lump) = self.matter_at(thing, at)?;
                lump.marks.extend(marks.iter().cloned());
                self.store_lump(thing, lump, Some(spec));
                Ok(None)
            }
            MatterOp::Pour { from, kg } => self
                .pour_matter(thing, from.as_ref(), *kg, at)
                .map(|()| None),
            MatterOp::Swallow { kg } => {
                if !(kg.is_finite() && *kg >= 0.0) {
                    return Err(format!("{kg} kg cannot be swallowed"));
                }
                self.matter_at(thing, at)?;
                if !self.st.use_up(thing, Some(*kg), Sink::Eaten) {
                    return Err("there is no such thing".into());
                }
                if self.st.items.get(thing).is_none() {
                    self.acts_ext.elements.water.remove(&thing);
                }
                Ok(None)
            }
        }
    }

    /// The thing lies in a medium for so long, up to `at`. A thing that was dealt with in that time starts from there and
    /// still lies in it for the whole time.
    fn heat_matter(
        &mut self,
        thing: ItemId,
        name: &str,
        seconds: f64,
        done_k: Option<f64>,
        into: Option<&str>,
        marks: &[String],
        at: Instant,
    ) -> Result<Heated, String> {
        let row = makeup::data().media.get(name);
        let row = row.ok_or_else(|| format!("no medium {name} is known"))?;
        let spec = into.map(spec_key).transpose()?;
        let long = Span::from_seconds_f64(seconds).map_err(|e| e.to_string())?;
        if long.is_negative() {
            return Err(format!("{seconds} s cannot be heated"));
        }
        // Where it lay before it came here is behind it when it is laid into the heat.
        let known = self.st.items.get(thing).and_then(|it| it.lump.as_ref());
        let came = known.and_then(|l| l.past.last()).map(|s| s.until);
        let start = came.map_or(at - long, |t| t.min(at).max(at - long));
        let (it, lump) = self.matter_at(thing, start)?;
        let (book, what) = self
            .matter_book()
            .ok_or("no laws of matter are described")?;
        let spot = self.spot_of(&it).ok_or("nobody knows where it is")?;
        let air = self.spot_air(&spot, start).ok_or("the air is unknown")?;
        let around = medium(&air.place, row, air.vapour_kpa());
        if !(around.kelvin.is_finite() && around.kelvin > 0.0) {
            return Err(format!("{name}: no temperature is known here"));
        }
        let from = lump.aged_to;
        let cells = [Cell {
            until: from + long,
            around,
        }];
        let (mut next, gained) =
            run_through(&book, &what, &lump, from, &cells).map_err(|e| e.to_string())?;
        // Where older air is unknown the stamp stays, and that time is made up later.
        next.aged_to = if from >= start { from.max(at) } else { from };
        let done = done_k.is_none_or(|k| next.kelvin.is_some_and(|t| t >= k));
        if done {
            if done_k.is_some() {
                next.marks.remove(UNDER);
                next.marks.insert(COOKED.to_string());
            }
            next.marks.extend(marks.iter().cloned());
        } else {
            next.marks.insert(UNDER.to_string());
        }
        let heated = match done {
            false => Heated::Under,
            true if marks.iter().any(|m| m == BURNT) => Heated::Burnt,
            true => Heated::Through,
        };
        let to = if row.around == "water" {
            Sink::Water
        } else {
            Sink::Air
        };
        self.st.matter_out.out(to, &gained);
        let left_kg = next.kg();
        self.store_lump(thing, next, spec.filter(|_| done));
        // Water may boil away to the last drop.
        if !(left_kg > MASS_EPS_KG) {
            self.st.remove_item(thing);
            self.acts_ext.elements.water.remove(&thing);
        }
        Ok(heated)
    }

    /// Where a piece lands that names a target.
    fn piece_landing(&self, to: &TargetRef) -> Result<ItemAt, String> {
        match to {
            TargetRef::Place(p) => Ok(lying_at(*p)),
            TargetRef::Item(c) if self.st.items.get(*c).is_some() => {
                Ok(ItemAt::In { container: *c })
            }
            TargetRef::Actor(a) => Ok(ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: *a,
            }),
            other => Err(format!("a piece cannot land at {}", other.fact_word())),
        }
    }

    /// Cuts all pieces from the lump as it is. What remains stays the same thing; the matter only changes hands.
    fn cut_matter(
        &mut self,
        thing: ItemId,
        pieces: &[Piece],
        left: Option<&str>,
        by: ActorId,
        at: Instant,
    ) -> Result<(), String> {
        let left = left.map(spec_key).transpose()?;
        let (it, mut rest) = self.matter_at(thing, at)?;
        // Pieces of what is held in a hand do not all go into that hand.
        let here = match &it.at {
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder,
            } => {
                let place = self.st.whereabouts.place_of(*holder);
                let place = place.or_else(|| self.st.whereabouts.place_of(by));
                place.map_or_else(|| it.at.clone(), lying_at)
            }
            other => other.clone(),
        };
        let foods = &we_acts_material::food::data().foods;
        let mut laid = Vec::with_capacity(pieces.len());
        for p in pieces {
            let food = foods.contains_key(&p.spec);
            laid.push(Laid {
                spec: spec_key(&p.spec)?,
                kind: match food {
                    _ if p.spec == it.spec.as_str() => it.kind,
                    true => ItemKind::Food,
                    false => ItemKind::Misc,
                },
                at: match &p.at {
                    Some(to) => self.piece_landing(to)?,
                    None => here.clone(),
                },
                owner: p.owner.or(it.owner),
            });
        }
        let shares: Vec<(f64, BTreeMap<String, f64>)> =
            pieces.iter().map(|p| (p.share, p.kinds.clone())).collect();
        let lumps = rest.cut(&shares).map_err(|e| e.to_string())?;
        for ((mut lump, to), p) in lumps.into_iter().zip(laid).zip(pieces) {
            if lump.stuff.is_empty() {
                continue;
            }
            lump.shape_as(to.spec.as_str());
            lump.marks.extend(p.marks.iter().cloned());
            lump.bed = Bed::Open;
            let id = self.st.items.create(
                &mut self.st.ids,
                to.kind,
                to.spec,
                lump.kg(),
                size_of(&lump),
                to.at,
                to.owner,
            );
            if let Some(new) = self.st.items.get_mut(id) {
                new.set_lump(lump);
            }
            let keys = we_sim::gear::keys_in(&self.st, id);
            let holder = self.st.items.holder_of(id);
            self.recount_holder(holder, &keys);
        }
        if rest.stuff.is_empty() {
            self.st.lift_item(thing);
            self.acts_ext.elements.water.remove(&thing);
        } else {
            self.store_lump(thing, rest, left);
        }
        Ok(())
    }

    /// So many kg of another thing, at most all of it, or of the water of the place go into a thing.
    fn pour_matter(
        &mut self,
        thing: ItemId,
        from: Option<&TargetRef>,
        kg: f64,
        at: Instant,
    ) -> Result<(), String> {
        if !(kg.is_finite() && kg >= 0.0) {
            return Err(format!("{kg} kg cannot be poured"));
        }
        if kg == 0.0 {
            return Ok(());
        }
        let source = match from {
            None | Some(TargetRef::Place(_)) => None,
            Some(TargetRef::Item(id)) if *id == thing => {
                return Err("a thing cannot be poured into itself".into());
            }
            Some(TargetRef::Item(id)) => Some(*id),
            Some(other) => return Err(format!("nothing pours out of {}", other.fact_word())),
        };
        let Some(source) = source else {
            let (_, mut lump) = self.matter_at(thing, at)?;
            // It has the temperature of what it goes into: nobody told another.
            let water = Lump::of_spec("water", kg, None, lump.aged_to)
                .ok_or("the make-up of water is not known")?;
            self.st.matter_out.came(Sink::Water, &water.stuff);
            lump.pour(water);
            self.store_lump(thing, lump, None);
            return Ok(());
        };
        let (_, mut giver) = self.matter_at(source, at)?;
        let (_, mut lump) = self.matter_at(thing, at)?;
        let has = giver.kg();
        let all = kg >= has - MASS_EPS_KG;
        let share = if all { 1.0 } else { kg / has };
        let mut part = giver.take(share, &BTreeMap::new());
        // Both stand at `at`, unless the air of one of them is unknown; that is a gap already.
        let stamp = part.aged_to.max(lump.aged_to);
        part.aged_to = stamp;
        lump.aged_to = stamp;
        lump.pour(part);
        if giver.stuff.is_empty() {
            self.st.lift_item(source);
            self.acts_ext.elements.water.remove(&source);
        } else {
            self.store_lump(source, giver, None);
        }
        self.store_lump(thing, lump, None);
        Ok(())
    }
}
