//! Keeps the things in open scenes in step with the world records when acts, broken-off acts or link effects change them.

use super::*;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::scales::PlaceSlot;
use we_links::fire::FireChange;

/// Effects that stand or fall together: a thing with its new owner, a payment with its goods. The order
/// stays; whatever else a moment left is applied one by one.
fn link_batches(fx: &[Effect]) -> Vec<Vec<Effect>> {
    let mut out: Vec<Vec<Effect>> = Vec::new();
    for e in fx {
        match out.last_mut() {
            Some(b) if b.iter().any(|x| paired(x, e)) => b.push(e.clone()),
            _ => out.push(vec![e.clone()]),
        }
    }
    out
}

/// A move and the change of owner of one thing, or a payment next to a thing that comes to the payer.
fn paired(a: &Effect, b: &Effect) -> bool {
    match (a, b) {
        (Effect::ItemMoved { item: x, .. }, Effect::ItemOwner { item: y, .. }) => x == y,
        _ => {
            pays(a).is_some_and(|p| gets(b) == Some(p))
                || pays(b).is_some_and(|p| gets(a) == Some(p))
        }
    }
}

/// Who pays by this effect.
fn pays(e: &Effect) -> Option<PersonId> {
    match e {
        Effect::Money {
            from: Party::Person(p),
            ..
        } => Some(*p),
        _ => None,
    }
}

/// Who gets a thing by this effect.
fn gets(e: &Effect) -> Option<PersonId> {
    match e {
        Effect::ItemMoved {
            to: ItemAt::Person { holder, .. },
            ..
        } => holder.person(),
        Effect::Thing {
            to: Party::Person(p),
            ..
        }
        | Effect::Food {
            to: FoodAt::Of(Party::Person(p)),
            ..
        } => Some(*p),
        _ => None,
    }
}

impl<S: EventStore> Engine<S> {
    /// Runs something that acts on the world records from inside a scene (a free act, a step or the
    /// break-off of a long act) and brings the scene's own copy of the things it changed in step.
    /// The links read that copy (`Scene.items`, `SceneActor.hands`), not the records. The other open
    /// scenes are brought in step too (`with_open_gear`): one who left them with a thing can use it,
    /// lay it down or hand it on here, and they still have a copy of it.
    pub(super) fn with_gear<R>(
        &mut self,
        run: &mut SceneRun,
        act: impl FnOnce(&mut Self, &SceneRun) -> R,
    ) -> R {
        let before = self.gear_records(&run.scene);
        let (r, moved) = self.moves_of(|e| e.with_open_gear(|e| act(e, run)));
        self.refresh_gear(&mut run.scene, &before, &moved);
        // Where a thrown thing came down is told by now.
        self.thrown_at.clear();
        r
    }

    /// Runs something that acts on the world records and brings every open scene in step: the held
    /// residue of a long act that lands between two moments, a free act outside the scenes, and the
    /// acts and link effects of a scene that is out of `self.scenes` while it runs, for the others.
    pub(crate) fn with_open_gear<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> R {
        let before: Vec<(SceneId, BTreeMap<ItemId, Item>)> = self
            .scenes
            .iter()
            .map(|(id, run)| (*id, self.gear_records(&run.scene)))
            .collect();
        let (r, moved) = self.moves_of(act);
        for (id, before) in before {
            if let Some(mut run) = self.scenes.remove(&id) {
                self.refresh_gear(&mut run.scene, &before, &moved);
                self.scenes.insert(id, run);
            }
        }
        r
    }

    /// Runs `act` and returns the things it moved (`note_moves`) with its result. An outer call
    /// learns of them too.
    pub(super) fn moves_of<R>(
        &mut self,
        act: impl FnOnce(&mut Self) -> R,
    ) -> (R, BTreeSet<ItemId>) {
        let outer = self.moves_seen.replace(BTreeSet::new());
        let r = act(self);
        let moved = std::mem::replace(&mut self.moves_seen, outer).unwrap_or_default();
        if let Some(outer) = self.moves_seen.as_mut() {
            outer.extend(&moved);
        }
        (r, moved)
    }

    /// Notes the things that applied effects moved, for the `moves_of` that is running. The records
    /// alone do not tell: a thing dropped or wrested by the links and taken back by the one its record
    /// still names moves to where the record already has it. `log_sim` calls this for all applied
    /// effects, in a replay too.
    pub(crate) fn note_moves(&mut self, evs: &[we_sim::events::SimEvent]) {
        let Some(seen) = self.moves_seen.as_mut() else {
            return;
        };
        for ev in evs {
            if let we_sim::events::SimEvent::Applied { effect, .. } = ev {
                if let we_contracts::effect::Effect::ItemMoved { item, .. } = effect.as_ref() {
                    seen.insert(*item);
                }
            }
        }
    }

    /// Applies the effects the links of a scene left (`Scene.effects`) to the world state. That scene
    /// has them already; the other open ones take over what became of their things. What belongs together
    /// is applied together (`link_batches`); one that fails is a gap and does not take the others with it.
    pub(crate) fn apply_link_effects(&mut self, fx: &[Effect], at: Instant) {
        if fx.is_empty() {
            return;
        }
        self.with_open_gear(|e| {
            for batch in link_batches(fx) {
                match we_sim::apply_effects(&mut e.st, &e.or, &batch, None, at) {
                    Ok(ev) => e.log_sim(ev),
                    Err(err) => e.gap("world.scene.effects", err.to_string()),
                }
            }
        });
    }

    /// \[NEW\] What a scene did to the fires of the world. The wood it laid is fuel of the fire of the place now, which the
    /// scene only looks at (`we_links::fire::refresh`), and a room that burns there burns for everybody: its harm to who
    /// is in the house, its things, its repair and its news are of the world.
    pub(super) fn settle_scene_fires(&mut self, s: &mut Scene, at: Instant) {
        let changes = std::mem::take(&mut s.fire.changes);
        let burnt = std::mem::take(&mut s.fire.burnt);
        if !changes.is_empty() {
            let place = s.place;
            let laid = self.with_open_gear(|e| {
                let mut laid: BTreeSet<ItemId> = BTreeSet::new();
                for c in changes {
                    match c {
                        FireChange::Fuel { item, by, at: pos } => {
                            if e.lay_from_scene(place, item, by, pos, at) {
                                laid.insert(item);
                            }
                        }
                        FireChange::Lit { by } => {
                            if let Some(f) = we_sim::fires::fire_at_mut(&mut e.st, place) {
                                if !f.burning() {
                                    f.fuel.aged_to = f.fuel.aged_to.max(at);
                                }
                                f.kindle(1.0);
                                f.by = by;
                            }
                        }
                        FireChange::Out => {
                            if let Some(f) = we_sim::fires::fire_at_mut(&mut e.st, place) {
                                f.put_out();
                            }
                        }
                    }
                }
                laid
            });
            // It is fuel now and no broken thing.
            s.consumed.retain(|i| !laid.contains(i));
        }
        let Some(site) = s.site else { return };
        for b in burnt {
            let rows = we_sim::hazards::room_burns_now(&mut self.st, &self.or, site, &b);
            self.log_sim_at(rows);
        }
    }

    /// A thing goes into the fire of a place as fuel, whole; without a fire there it is the first of a new one at `pos`.
    fn lay_from_scene(
        &mut self,
        place: PlaceId,
        item: ItemId,
        by: ActorId,
        pos: we_core::geo::Xy,
        at: Instant,
    ) -> bool {
        use we_sim::fires::{fire_at_mut, stacked, stick_m, Fire};
        self.bring_item(item, at);
        if !self.st.items.get(item).is_some_and(|i| i.lump.is_some()) {
            self.gap("world.fire.no_matter", item.to_string());
            return false;
        }
        let Some(gone) = self.st.lift_item(item) else {
            return false;
        };
        let Some(mut fuel) = gone.lump else {
            return false;
        };
        let (stick, inner_k) = (stick_m(gone.spec.as_str(), &fuel), fuel.shape.inner_k);
        stacked(&mut fuel, stick, inner_k);
        match fire_at_mut(&mut self.st, place) {
            Some(f) => f.add(fuel, Some(gone.spec)),
            None => {
                fuel.aged_to = fuel.aged_to.max(at);
                let mut f = Fire::of(fuel, Some(gone.spec), by);
                f.pos = Some(pos);
                self.st.fires.insert(place, f);
            }
        }
        true
    }

    /// Brings the world records of the things of a scene in step with where the scene has them: of all
    /// (`who` = None), or of those `who` has or had by the record. A thing the scene used up and one
    /// without a record are left out. The owner does not change: a wrested sword is still its owner's.
    pub(super) fn fold_gear(&mut self, s: &Scene, who: Option<ActorId>, at: Instant) {
        let mut fx: Vec<Effect> = Vec::new();
        for (i, x) in &s.items {
            if s.consumed.contains(i) {
                continue;
            }
            let Some(it) = self.st.items.get(*i) else {
                continue;
            };
            let theirs = who.is_none() || x.holder == who || it.at.holder_actor() == who;
            if !theirs || copy_in_step(s, it) {
                continue;
            }
            let to = match x.holder {
                Some(holder) => {
                    let held = s.actors.get(&holder).is_some_and(|a| a.holds(*i));
                    let Some(slot) = x.slot.or(held.then_some(PersonSlot::Hand)) else {
                        self.gap("world.scene.fold", format!("{i}: no slot"));
                        continue;
                    };
                    ItemAt::Person { slot, holder }
                }
                None => ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder: s.place,
                    pos: x.at,
                },
            };
            fx.push(Effect::ItemMoved { item: *i, to });
        }
        if fx.is_empty() {
            return;
        }
        self.with_open_gear(|e| {
            for one in &fx {
                match we_sim::apply_effects(&mut e.st, &e.or, std::slice::from_ref(one), None, at) {
                    Ok(ev) => e.log_sim(ev),
                    Err(err) => e.gap("world.scene.effects", err.to_string()),
                }
            }
        });
    }

    /// `interrupt_acts_of` for an actor of an open scene.
    pub(super) fn interrupt_in_scene(&mut self, a: ActorId, run: &mut SceneRun, at: Instant) {
        if self.going_acts(a).is_empty() {
            return;
        }
        self.with_gear(run, |e, run| e.interrupt_acts_of(a, Some(run), at));
    }

    /// The world records of the things of a scene: those it has a copy of and those its cast has
    /// on them.
    pub(super) fn gear_records(&self, s: &Scene) -> BTreeMap<ItemId, Item> {
        self.st
            .items
            .iter()
            .filter(|it| {
                s.items.contains_key(&it.id)
                    || it
                        .at
                        .holder_actor()
                        .is_some_and(|a| s.actors.contains_key(&a))
            })
            .map(|it| (it.id, it.clone()))
            .collect()
    }

    /// Carries what changed in the records since `before` into the scene: where a thing is (holder,
    /// slot, worn, hands), its state, the water in it, how long it has burnt and its mass. Only a changed
    /// field is written (the state, the water and the burning go together), and how sharp it is: the links keep changes of their own in the scene copy (a thing
    /// drawn, lit or stowed there) that the record does not know. Such a change of where a thing is ends
    /// when an act moves the thing (`moved`), also to where its record had it all along. A thing whose
    /// record is gone, or that went into another thing, to somebody or somewhere outside the scene, leaves it; one that came
    /// to the cast enters it, unless it was used up in the scene.
    pub(super) fn refresh_gear(
        &self,
        s: &mut Scene,
        before: &BTreeMap<ItemId, Item>,
        moved: &BTreeSet<ItemId>,
    ) {
        let after = self.gear_records(s);
        let ids: BTreeSet<ItemId> = before.keys().chain(after.keys()).copied().collect();
        let mut to_hand: Vec<(ActorId, ItemId)> = Vec::new();
        for i in ids {
            // Used up in the scene, though its record stands until the close: it does not come back.
            if s.consumed.contains(&i) {
                continue;
            }
            let was = before.get(&i);
            let now = after.get(&i);
            let taken_back = moved.contains(&i) && now.is_some_and(|it| !copy_in_step(s, it));
            if taken_back || was.map(|it| &it.at) != now.map(|it| &it.at) {
                // Out of whatever hand had it; a draw or stow under way is void.
                for a in s.actors.values_mut() {
                    for h in a.hands.iter_mut().filter(|h| **h == Some(i)) {
                        *h = None;
                    }
                }
                s.touch.hand.remove(&i);
                s.touch.origin.remove(&i);
                match now.map(|it| (it, &it.at)) {
                    Some((it, ItemAt::Person { slot, holder }))
                        if s.actors.contains_key(holder) =>
                    {
                        let x = s.items.entry(i).or_insert_with(|| {
                            scene_item(it, *holder, *slot, self.is_sharp(i), self.st.now)
                        });
                        x.holder = Some(*holder);
                        x.slot = Some(*slot);
                        x.worn = *slot == PersonSlot::Worn;
                        x.at = None;
                        if *slot == PersonSlot::Hand {
                            to_hand.push((*holder, i));
                        }
                    }
                    Some((_, ItemAt::Place { holder, pos, .. })) if *holder == s.place => {
                        // An act names the place, not the point: a thrown thing lies with the one it
                        // was thrown at, any other where the one who had it stands.
                        let feet = self
                            .thrown_at
                            .get(&i)
                            .copied()
                            .or(s.items.get(&i).and_then(|x| x.holder))
                            .and_then(|h| s.pos(h));
                        if let Some(x) = s.items.get_mut(&i) {
                            x.holder = None;
                            x.slot = None;
                            x.worn = false;
                            x.at = pos.or(feet).or(x.at);
                        }
                    }
                    _ => {
                        s.items.remove(&i);
                    }
                }
            }
            let (Some(now), Some(x)) = (now, s.items.get_mut(&i)) else {
                continue;
            };
            x.sharp = self.is_sharp(i);
            let Some(was) = was else { continue };
            if was.state != now.state || was.soak != now.soak {
                x.state = now.state;
                x.wet = now.state == ItemState::Wet;
                x.soak_kg = if x.wet { now.soak } else { None };
                x.burnt_s = now.burnt_s_at(self.st.now);
            }
            if was.mass_kg != now.mass_kg {
                x.mass_kg = now.mass_kg;
            }
        }
        // After every hand is emptied of what left it: a swap finds the hands free.
        for (a, i) in to_hand {
            // No hand free: it stays among his things, as when he came in with it.
            s.take_in_hands(a, i);
        }
    }
}
