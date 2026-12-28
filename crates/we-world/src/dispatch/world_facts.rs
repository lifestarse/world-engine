//! What the world tells the act families: facts of actors, things and places, their reach, observers and day weather.

use super::*;

impl<S: EventStore> Engine<S> {

    /// The open state key acts left on an entity: a place's from `Effect::PlaceState`, any other's
    /// from `Effect::EntityState`. None = no act changed it.
    pub(super) fn open_state(&self, id: &TargetRef) -> Option<&StateKey> {
        match id {
            TargetRef::Place(p) => self.st.place_states.get(p),
            _ => self.st.entity_states.get(id),
        }
    }

    /// The facts of an actor or a place a role names (`role_entity`) with its open state, and for a living
    /// person or beast the props the catalogue gives the living (s11 3.8 `person:*`: alive). A dead one has
    /// none of these.
    pub(super) fn role_facts(
        &self,
        cat: &ActsCatalog,
        actor: ActorId,
        kind: EntityKind,
        id: &TargetRef,
        scene: Option<&crate::scene::SceneRun>,
    ) -> EntityFacts {
        let mut e = role_entity(cat, actor, kind, id, self.open_state(id).cloned(), scene);
        if let TargetRef::Actor(a) = id {
            if self.living(*a, scene) {
                for p in cat.living_props(a.person().is_some(), false) {
                    if !e.props.contains(&p) {
                        e.props.push(p);
                    }
                }
            }
        }
        e
    }

    /// Whether an actor lives: by the scene he is in, his record and his body. A beast without any is taken
    /// to live.
    pub(super) fn living(&self, a: ActorId, scene: Option<&crate::scene::SceneRun>) -> bool {
        scene.and_then(|run| run.scene.actors.get(&a)).is_none_or(|x| x.alive)
            && a.person().is_none_or(|p| {
                self.st.people.get(p).is_some_and(|q| q.core.alive && q.body.as_ref().is_none_or(|b| b.vit.alive))
            })
    }

    /// The place an act of the actor starts at: that of his scene, else where he is.
    pub(super) fn act_place(&self, actor: ActorId, scene: Option<&crate::scene::SceneRun>) -> Option<PlaceId> {
        scene.map_or_else(|| self.st.whereabouts.place_of(actor), |run| Some(run.scene.place))
    }

    /// Where a scene has a thing that its links moved: the place of the scene and who has the thing
    /// there (None: it lies there). The links drop and wrest things in the scene's copy only, so the
    /// record still names the old holder, also after he left (DECISIONS.md 28). What changes a record
    /// brings the copies in step (`with_open_gear`), so a copy with another holder than the record is
    /// the newer of the two. `scene`: the one that is running, out of `self.scenes` meanwhile; it goes
    /// before the other open ones. None = no scene has moved it.
    pub(crate) fn moved_copy(&self, it: &we_contracts::items::Item, scene: Option<&crate::scene::SceneRun>) -> Option<(PlaceId, Option<ActorId>)> {
        scene
            .into_iter()
            .chain(self.scenes.values())
            .filter_map(|run| Some((run.scene.place, run.scene.items.get(&it.id)?.holder)))
            .find(|(_, holder)| *holder != it.at.holder_actor())
    }

    /// The facts of a person for an act (`act_facts_without`) without the things that were dropped or
    /// wrested from him in an open scene (`moved_copy`): the record still has them on him, but he can
    /// no longer act on them as his own, the hands that held them are free and he does not carry them.
    pub(super) fn own_facts(&mut self, person: PersonId, cat: &ActsCatalog, scene: Option<&crate::scene::SceneRun>) -> we_acts::Facts {
        let on_him = self.st.items.on(ActorId::Person(person));
        let gone: BTreeSet<ItemId> = on_him.into_iter().filter(|it| self.moved_copy(it, scene).is_some()).map(|it| it.id).collect();
        self.act_facts_without(person, cat, &gone)
    }

    /// Whether a thing is in reach of the actor when he is at `here`: on him; on another within arm's
    /// reach in the scene (one who left it is not), or at the same place outside scenes; or lying at
    /// that place. Who has a thing in a scene is what the scene's copy of it says, for those outside
    /// that scene too (`moved_copy`).
    pub(super) fn item_reach(
        &self,
        actor: ActorId,
        it: &we_contracts::items::Item,
        scene: Option<&crate::scene::SceneRun>,
        here: Option<PlaceId>,
    ) -> bool {
        use we_contracts::items::ItemAt;
        let own = scene.and_then(|run| Some((run.scene.place, run.scene.items.get(&it.id)?.holder)));
        let (holder, lies) = match (self.moved_copy(it, scene).or(own), &it.at) {
            (Some((place, holder)), _) => (holder, Some(place)),
            (None, ItemAt::Person { holder, .. }) => (Some(*holder), None),
            (None, ItemAt::Place { holder, .. }) => (None, Some(*holder)),
        };
        match holder {
            Some(h) if h == actor => true,
            Some(h) => match scene.filter(|run| here == Some(run.scene.place)) {
                Some(run) => run.scene.dist(actor, h).is_some_and(|d| d <= crate::stage::ARM_REACH_M),
                None => here.is_some() && self.st.whereabouts.place_of(h) == here,
            },
            None => here.is_some() && lies == here,
        }
    }

    /// The reach of the things of a plan that moves the actor itself (s11 3.2 `fetch`: move_self, then
    /// grasp). The judge (s11 3.3) reads one `reach` per thing, so it is set here to the reach from
    /// where the actor is at the steps that need it: the place an earlier `move_self` led to, not the
    /// one the act starts at. After a `grasp` the thing goes with him. Only for an act outside scenes:
    /// in a scene no act leads to another place (DECISIONS.md 54).
    pub(super) fn reach_along(
        &self,
        cat: &ActsCatalog,
        actor: ActorId,
        plan: &we_acts::Plan,
        facts: &mut we_acts::Facts,
    ) {
        use we_acts::{Need, Prim};
        use we_contracts::scales::Role;
        let start = self.act_place(actor, None);
        let mut here = start;
        let mut moved = false;
        let mut taken: BTreeSet<&TargetRef> = BTreeSet::new();
        let mut reach: BTreeMap<&TargetRef, bool> = BTreeMap::new();
        for step in &plan.steps {
            for need in &cat.prim(step.prim).needs {
                let (Need::Reach(role) | Need::Held(role)) = need else { continue };
                let Some(id) = step.entity(*role).filter(|id| !taken.contains(id)) else { continue };
                let TargetRef::Item(i) = id else { continue };
                let Some(it) = self.st.items.get(*i) else { continue };
                let near = self.item_reach(actor, it, None, here);
                reach.entry(id).and_modify(|r| *r &= near).or_insert(near);
            }
            match step.prim {
                Prim::Grasp => taken.extend(step.entity(Role::Patient)),
                Prim::MoveSelf => {
                    if let Some(TargetRef::Place(to)) = step.entity(Role::Destination) {
                        here = Some(*to);
                        moved |= here != start;
                    }
                }
                _ => {}
            }
        }
        if !moved {
            return;
        }
        for (id, near) in reach {
            if let Some(e) = facts.entities.get_mut(id) {
                e.reach = near;
            }
        }
    }

    /// The facts of the actor of a long act for its mid-process re-check (s11 8.6): his facts
    /// now, with the entities the roles of the act name. None for an actor who is not a person
    /// (no re-check). A thing a role names has the facts of its item record (s11 3.8), as in
    /// the free act; a thing no longer in the registry is absent from the facts.
    pub(super) fn process_facts(
        &mut self,
        cat: &ActsCatalog,
        actor: ActorId,
        roles: &BTreeMap<we_contracts::scales::Role, RoleFill>,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Option<we_acts::Facts> {
        let person = actor.person()?;
        let mut facts = self.own_facts(person, cat, scene);
        for fill in roles.values() {
            let RoleFill::Entity(id) = fill else { continue };
            if facts.entities.contains_key(id) {
                continue;
            }
            if let TargetRef::Item(i) = id {
                let Some(it) = self.st.items.get(*i) else { continue };
                match thing_facts(cat, it, self.open_state(id), self.st.attached.contains(i), actor, false, self.item_reach(actor, it, scene, self.act_place(actor, scene))) {
                    Ok(f) => {
                        facts.entities.insert(id.clone(), f);
                    }
                    Err(e) => self.gap("world.dispatch.thing", e),
                }
                continue;
            }
            let kind = match id {
                TargetRef::Actor(a) if *a == actor => EntityKind::Myself,
                TargetRef::Actor(_) => EntityKind::Person,
                TargetRef::Item(_) => EntityKind::Thing,
                TargetRef::Place(_) => EntityKind::Place,
                _ => continue,
            };
            let seen = self.role_facts(cat, actor, kind, id, scene);
            facts.entities.insert(id.clone(), seen);
        }
        Some(facts)
    }
}

/// The site an open-air place belongs to; None for a place under a roof or of no site. The answer
/// comes from the saved state alone: `Engine.graphs` has only the sites somebody lives at, so what is
/// stored by place must not be looked up there.
pub(super) fn open_site(st: &we_sim::WorldState, place: PlaceId) -> Option<SiteId> {
    let keys: Vec<String> = crate::places::open_keys().collect();
    st.sites.keys().find(|s| keys.iter().any(|k| crate::places::place_id(st.seed, *s, k) == place))
}

impl<S: EventStore> we_acts::DailyWorld for DayWorld<'_, S> {
    fn weather(&self, place: &TargetRef, day: i64) -> Option<we_acts::DayWeatherView> {
        let w = self.day_weather(place, day);
        if w.is_none() {
            self.misses.borrow_mut().insert(format!("{place:?}"));
        }
        w
    }
}

impl<S: EventStore> DayWorld<'_, S> {
    pub(super) fn day_weather(&self, place: &TargetRef, day: i64) -> Option<we_acts::DayWeatherView> {
        let TargetRef::Place(p) = place else { return None };
        let e = self.eng;
        let site = (*self.sites.borrow_mut().entry(*p).or_insert_with(|| open_site(&e.st, *p)))?;
        let s = e.st.sites.get(site)?;
        let wx = e.or.weather.as_ref()?;
        let start = day.checked_mul(we_core::time::STD_DAY_MINUTES)?;
        let (mut t, mut rain, mut n) = (0.0, 0.0, 0.0);
        for k in 0..4i64 {
            let at = Instant::at_minute(start + k * we_core::time::STD_DAY_MINUTES / 4);
            let w = wx.at(s.lat, s.lon, at)?;
            t += w.air_c;
            rain += w.precip_mm_h.max(0.0);
            n += 1.0;
        }
        Some(we_acts::DayWeatherView { t_c: t / n, rain_mm: rain / n * 24.0, density: BTreeMap::new() })
    }
}

/// Whether the hand of a grasp slot cannot work (s11 8.4 `Lost`): its arm has no function left
/// (a tourniquet, s06 3.12) or a wound on it has cost the limb (s06 `LimbLost`). The mouth has
/// no arm to lose.
pub(super) fn hand_lost(wounds: &[we_body::types::Wound], lost_parts: &[we_core::scale::BodyPart], hand: SlotKind) -> bool {
    hand.arm().is_some_and(|arm| {
        lost_parts.contains(&arm)
            || we_body::injury::part_factors(wounds)[arm as usize] <= 0.0
            || wounds.iter().any(|w| w.part == arm && w.limb_told >= 2)
    })
}

/// The facts of an actor or a place a role of an act names (a thing has `thing_facts`): its
/// kind, the state acts left on it (`Engine::open_state`) with the props the catalogue gives that
/// state (a wet person can be dried), and whether it is in reach (`role_reach`). What it has as a living
/// being is added by `Engine::role_facts`.
pub(super) fn role_entity(
    cat: &ActsCatalog,
    actor: ActorId,
    kind: EntityKind,
    id: &TargetRef,
    state: Option<StateKey>,
    scene: Option<&crate::scene::SceneRun>,
) -> EntityFacts {
    let props = state.as_ref().map(|k| cat.props_of(&format!("state:{k}")).to_vec()).unwrap_or_default();
    EntityFacts {
        kind,
        words: Vec::new(),
        props,
        reach: role_reach(actor, id, scene),
        held: false,
        mass_kg: None,
        owner: None,
        state,
        mine: false,
        item_kind: None,
    }
}

/// The name a controller used for an entity that resolved to nothing (an unbound name of the
/// frame): the kind of reference and its handle.
pub(super) fn ref_name(target: &EntityRef) -> String {
    match target {
        EntityRef::Me => "me".to_string(),
        EntityRef::Known(h) => format!("known#{}", h.0),
        EntityRef::Stranger(h) => format!("stranger#{}", h.0),
        EntityRef::Thing(h) => format!("thing#{}", h.0),
        EntityRef::Place(h) => format!("place#{}", h.0),
    }
}

/// Whether an actor or a place a role names is in the actor's reach (`role_entity`): in a scene
/// another actor is when an arm bridges the gap between the two bodies, as for the touch of the menu
/// (we-links `touch`); everything else is. A thing has `Engine::item_reach`.
pub(super) fn role_reach(actor: ActorId, id: &TargetRef, scene: Option<&crate::scene::SceneRun>) -> bool {
    match (id, scene) {
        (TargetRef::Actor(a), Some(run)) if *a != actor => {
            let radius = |x: ActorId| run.scene.actors.get(&x).map_or(0.0, |s| s.r_body());
            let reach = crate::stage::ARM_REACH_M + radius(actor) + radius(*a);
            run.scene.dist(actor, *a).is_none_or(|d| d <= reach)
        }
        _ => true,
    }
}

impl ProcessWorld for ProcWorld {
    fn tempo(&self, actor: ActorId) -> f64 {
        self.rows
            .get(&actor)
            .and_then(|r| r.0.as_ref())
            .map_or(1.0, |f| f.tempo())
    }
    fn facts(&self, actor: ActorId) -> Option<we_acts::Facts> {
        self.rows.get(&actor).and_then(|r| r.0.clone())
    }
    fn observers(&self, actor: ActorId) -> Vec<we_acts::notice::ObserverView> {
        self.rows.get(&actor).map(|r| r.1.clone()).unwrap_or_default()
    }
}

/// The s11 3.4 species card of a native species, from its profile. The grip is the manipulator grade
/// and the grade decides fine work (`FINE_GRIP`). The profile has no hand count
/// (requests/we-links.md item 8), so the hands follow from the grip too (`population::hands_of`, the
/// rule the scenes share). The rest is the human card: the people of a running world come from the human person model (gap
/// `world.genesis.species_body`).
pub(crate) fn species_caps(p: &SpeciesProfile) -> SpeciesCaps {
    let human = we_acts::human_caps();
    SpeciesCaps {
        hands: we_links::population::hands_of(p),
        grip: p.manipulator,
        fine: p.manipulator >= FINE_GRIP,
        ..human
    }
}

/// Coarse posture of a body for the act pipeline.
pub fn coarse_posture(
    p: we_contracts::scales::Posture,
    in_water: bool,
) -> we_contracts::scales::CoarsePosture {
    use we_contracts::scales::{CoarsePosture, Posture};
    if in_water || p == Posture::Swim {
        return CoarsePosture::InWater;
    }
    match p {
        Posture::Stand => CoarsePosture::Standing,
        Posture::Sit | Posture::Kneel => CoarsePosture::Sitting,
        Posture::LieDown | Posture::LieUp => CoarsePosture::Lying,
        Posture::Swim => CoarsePosture::InWater,
    }
}

/// How the others of a scene perceive the actor this moment (we-acts notice): the best sight
/// and hearing level of each viewer's percepts of him, with the bearing of the best one.
pub(crate) fn observers_of(
    run: &crate::scene::SceneRun,
    actor: ActorId,
) -> Vec<we_acts::notice::ObserverView> {
    use we_contracts::perception::PerceptSource;
    use we_contracts::scales::{BearingKey, HearLevel, PerceptLevel, SightLevel};
    let mut out = Vec::new();
    for (viewer, ps) in &run.percepts {
        if *viewer == actor {
            continue;
        }
        let mut seen = SightLevel::None;
        let mut heard = HearLevel::None;
        let mut bearing = BearingKey::Ahead;
        for p in ps.iter().filter(|p| p.src == PerceptSource::Actor(actor)) {
            match p.level {
                PerceptLevel::Sight(l) if l > seen => {
                    seen = l;
                    bearing = p.bearing;
                }
                PerceptLevel::Hearing(l) if l > heard => {
                    heard = l;
                    if seen == SightLevel::None {
                        bearing = p.bearing;
                    }
                }
                _ => {}
            }
        }
        if seen == SightLevel::None && heard == HearLevel::None {
            continue;
        }
        out.push(we_acts::notice::ObserverView {
            observer: *viewer,
            seen,
            heard,
            smelt: we_contracts::scales::SmellLevel::None,
            bearing,
        });
    }
    out
}

/// The act facts of a thing from its item record (s11 3.8): the spec is its word, the props are the
/// catalogue union over its kind, word and states ("whole" adds none; a broken thing has no tool
/// props from its kind and word, DECISIONS 40), the mass and the owner are the record's, and it is
/// `mine` when `actor` owns it. `open`: the open state key acts gave it
/// (`WorldState.entity_states`: cut, cooked...). It is newer than the state of the record (a change
/// of the record clears it), so it is the `state` of the facts; the record's own state still holds
/// (a wet torch that was struck is wet), so the props of both count. How the thing is joined holds
/// next to its state and gives its props too: worn by the slot it is in, `attached` by
/// `WorldState::attached`. `held`: it is in the actor's hand. Err: the item state has no valid state
/// key.
pub(crate) fn thing_facts(
    cat: &ActsCatalog,
    it: &we_contracts::items::Item,
    open: Option<&StateKey>,
    attached: bool,
    actor: ActorId,
    held: bool,
    reach: bool,
) -> Result<EntityFacts, String> {
    let words = vec![it.spec.as_str().to_string()];
    let closed = match it.state {
        we_contracts::scales::ItemState::Whole => None,
        s => Some(StateKey::new(s.key()).map_err(|e| format!("{:?} state {}: {e}", it.id, s.key()))?),
    };
    let worn = matches!(
        it.at,
        we_contracts::items::ItemAt::Person { slot: we_contracts::scales::PersonSlot::Worn, .. }
    );
    let mut extra = open.map(|k| cat.props_of(&format!("state:{k}")).to_vec()).unwrap_or_default();
    for (joined, key) in [(worn, "state:worn"), (attached, "state:attached")] {
        if joined {
            extra.extend_from_slice(cat.props_of(key));
        }
    }
    let props = cat.thing_props(Some(it.kind), &words, closed.as_ref(), &extra);
    Ok(EntityFacts {
        kind: EntityKind::Thing,
        words,
        props,
        reach,
        held,
        mass_kg: Some(it.mass_kg),
        owner: it.owner,
        state: open.cloned().or(closed),
        mine: it.owner == Some(actor),
        item_kind: Some(it.kind),
    })
}
