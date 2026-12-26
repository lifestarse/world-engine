//! The family dispatcher and registry (w2 3.14): one catalogue over the twelve act families,
//! a fixed priority order, and the route of a free act frame to the family that owns its class.
mod elements;
mod elements_typed;
mod residue;
mod social;
mod typed;
#[cfg(test)]
mod tests_elements;
#[cfg(test)]
mod tests_typed;

pub use elements::{ActFire, ElementStore, HeldWater};
pub use residue::{clock_s, due_instant, fact_key, ActsExt, MASS_EPS_KG};
pub use typed::{spoiled_from, SUN_LUX};

use crate::control::{HKey, GO_ROAD_ABOUT, GO_ROAD_GAP};
use crate::engine::Engine;
use crate::events::WorldEvent;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_acts::{ActFamily, ActsCatalog, Families, FamilyId, ProcState, ProcessReport, ProcessWorld};
use we_acts_material::family::MaterialFamily;
use we_acts_social::family::SocialFamily;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFacts, ActFrame, EntityFacts, GraspSlot, RoleFill, SlotKind, SlotUse, SpeciesCaps, Unbound};
use we_contracts::control::{EntityRef, Frame};
use we_contracts::keys::{ClassId, ControllerId, ProcessId, PropKey, StateKey};
use we_contracts::scales::{EntityKind, Feel, RefuseReason};
use we_contracts::simple::SimpleValue;
use we_contracts::world::{SpeciesProfile, FINE_GRIP};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, Span};
use we_core::record::EventStore;
use we_sim::oracles::RoadTime;

/// Priority of the families when several could take an act (w2 3.14 `ORDER`).
pub const ORDER: [&str; 12] = [
    "violence",
    "talk_society",
    "knowledge",
    "play_art_faith",
    "food",
    "land_animals",
    "craft",
    "elements",
    "body_care",
    "motion",
    "things_exchange",
    "trades",
];

/// The place prop the core steps that need a fire ask for (we-acts `place:fire`).
const FIRE_PROP: &str = "fire";

/// All act families of the build.
pub struct FamilyRegistry {
    pub material: Vec<MaterialFamily>,
    pub social: Vec<SocialFamily>,
}

impl FamilyRegistry {
    /// The six material and the six social families.
    pub fn standard() -> Result<FamilyRegistry, String> {
        Ok(FamilyRegistry {
            material: MaterialFamily::all()?,
            social: SocialFamily::all()?,
        })
    }

    /// The standard families with the dice of the staged family outcomes keyed under the
    /// world seed (`MaterialFamily::with_root`; the default root is world seed 0).
    pub fn seeded(seed: we_core::id::WorldSeed) -> Result<FamilyRegistry, String> {
        let mut reg = FamilyRegistry::standard()?;
        let root = we_core::rng::Stream::root(seed);
        reg.material = reg.material.into_iter().map(|m| m.with_root(root)).collect();
        Ok(reg)
    }

    /// The material family adapter with this id.
    pub fn material_of(&self, id: &FamilyId) -> Option<&MaterialFamily> {
        self.material.iter().find(|m| &m.id() == id)
    }

    /// The social family adapter with this id.
    pub fn social_of(&self, id: &FamilyId) -> Option<&SocialFamily> {
        self.social.iter().find(|m| &m.id() == id)
    }

    /// The registered view the act pipeline reads.
    pub fn families(&self) -> Result<Families<'_>, String> {
        let mut f = Families::new();
        for m in &self.material {
            f.register(m).map_err(|e| e.to_string())?;
        }
        we_acts_social::family::register_all(&mut f, &self.social)?;
        Ok(f)
    }

    /// Family ids in dispatch order: the fixed priority first, unknown families after it by id.
    pub fn ids(&self) -> Result<Vec<FamilyId>, String> {
        let f = self.families()?;
        let mut ids: Vec<FamilyId> = f.ids().cloned().collect();
        ids.sort_by_key(|id| (priority(&family_key(id)), family_key(id)));
        Ok(ids)
    }

    /// The merged catalogue (a duplicate class id is an error).
    pub fn catalog(&self) -> Result<ActsCatalog, String> {
        self.families()?.catalog().map_err(|e| e.to_string())
    }

    /// The family that owns a class.
    pub fn route(&self, cat: &ActsCatalog, class: &ClassId) -> Option<FamilyId> {
        cat.class(class).map(|c| c.family.clone())
    }
}

/// The act families of a world with their merged catalogue and the free classes, built once per
/// engine (spec-acts ACTS-10): the adapters live as long as the engine, so what a family keeps
/// between the calls of one act (staging, residue) is the state the next call reads. A derived
/// cache: never serialized, rebuilt from the embedded tables when a save is opened. That is
/// sound because the adapters hold nothing a save needs past one call: the world stages typed
/// facts right before an attempt and takes the residue and outcomes right after it (spec-acts
/// ACTS-1), and the persistent state of a family (the land store of LAND_ANIMALS) is the
/// family state of `WorldState.acts` (`ActsStore.family_state`, in the snapshot): it is loaded
/// into the adapter before a call (`load_states`, and by the acts store around its own hooks),
/// taken back by the acts store after it and then emptied from the adapter (`release_states`).
/// The dispatcher checks this after every call (`held_state`) and records the gap
/// `world.dispatch.held_state` when an adapter keeps something a save would lose.
pub struct ActsSetup {
    pub registry: FamilyRegistry,
    /// The merged catalogue of the registry.
    pub catalog: ActsCatalog,
    /// The free classes of the catalogue in dispatch order (`free_classes`).
    pub classes: Vec<ClassId>,
}

impl ActsSetup {
    /// The standard registry of a world (family dice keyed under its seed, `FamilyRegistry::
    /// seeded`) and its catalogue; an error of either is the error of the setup.
    pub fn standard(seed: we_core::id::WorldSeed) -> Result<ActsSetup, String> {
        let registry = FamilyRegistry::seeded(seed)?;
        let catalog = registry.catalog()?;
        let classes = free_classes(&catalog);
        Ok(ActsSetup {
            registry,
            catalog,
            classes,
        })
    }

    /// Hands the stored family states of `store` to the adapters ('SimpleValue::NULL' when
    /// none is stored), for the calls that read them outside the acts store's own hooks (the
    /// staging and role binding of a free act).
    pub fn load_states(&self, store: &we_acts::ActsStore) {
        for m in &self.registry.material {
            let id = we_acts::ActFamily::id(m);
            we_acts::ActFamily::load_state(m, store.family_state.get(&id).unwrap_or(&SimpleValue::NULL));
        }
    }

    /// Empties the state of every stateful adapter (after the acts store took it back), so the
    /// cache holds nothing between calls.
    pub fn release_states(&self) {
        for m in &self.registry.material {
            we_acts::ActFamily::load_state(m, &SimpleValue::NULL);
        }
    }

    /// The family state faults of the adapters since the last call (a stored state that did not
    /// decode, a state that did not encode), one line each; taken.
    pub fn state_faults(&self) -> Vec<String> {
        self.registry.material.iter().filter_map(MaterialFamily::take_state_fault).collect()
    }

    /// What the adapters keep that the snapshot does not hold: staged facts, undrained
    /// residues, errors and typed runs, and a family state other than the one `store` holds for the
    /// family. An empty state (NULL) is nothing a save would lose: a long act of another family runs
    /// without the land store being loaded. One line per family that keeps something, in registry
    /// order; empty while the cache is sound. Reading a state may set the state fault of its adapter
    /// (`state_faults`).
    pub fn held_state(&self, store: &we_acts::ActsStore) -> Vec<String> {
        let mut out = Vec::new();
        for m in &self.registry.material {
            let mut parts = Vec::new();
            if m.staged_len() > 0 {
                parts.push(format!("{} staged", m.staged_len()));
            }
            if m.residue_len() > 0 {
                parts.push(format!("{} residues", m.residue_len()));
            }
            if m.errors_len() > 0 {
                parts.push(format!("{} errors", m.errors_len()));
            }
            let id = we_acts::ActFamily::id(m);
            if let Some(state) = we_acts::ActFamily::state(m) {
                if !state.is_null() && Some(&state) != store.family_state.get(&id) {
                    parts.push("family state not in the world state".to_string());
                }
            }
            if !parts.is_empty() {
                out.push(format!("{}: {}", family_key(&m.id()), parts.join(", ")));
            }
        }
        for f in &self.registry.social {
            let mut parts = Vec::new();
            if f.staged_len() > 0 {
                parts.push(format!("{} staged", f.staged_len()));
            }
            if f.outcomes_len() > 0 {
                parts.push(format!("{} typed runs", f.outcomes_len()));
            }
            if !parts.is_empty() {
                out.push(format!("{}: {}", family_key(&f.id()), parts.join(", ")));
            }
        }
        out
    }
}

/// Class ids of a catalogue in dispatch order of their families, then by id: the free acts a
/// controller may name (`Observation.classes`).
pub fn free_classes(cat: &ActsCatalog) -> Vec<ClassId> {
    let mut rows: Vec<(usize, ClassId)> = cat
        .classes()
        .map(|c| (priority(&family_key(&c.family)), c.id.clone()))
        .collect();
    rows.sort();
    rows.into_iter().map(|r| r.1).collect()
}

/// Text key of a family id.
pub fn family_key(id: &FamilyId) -> String {
    match serde_json::to_value(id) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// Rank of a family in the dispatch order; unknown families come last.
pub fn priority(family: &str) -> usize {
    ORDER
        .iter()
        .position(|f| *f == family)
        .unwrap_or(ORDER.len())
}

impl<S: EventStore> Engine<S> {
    /// Runs a free act of a controlled person through the act pipeline (w2 3.14): the frame is
    /// bound to what the person perceives, routed to the family of its class and attempted.
    /// The act runs outside the scenes, but it can take a thing one of them has a copy of (off its
    /// floor, or carried out by one who left): every open scene is brought in step (`with_open_gear`),
    /// as `item_reach` trusts that copy.
    ///
    /// The act is judged by the body of this minute: at a decision point of the daily mode it has been
    /// brought to the clock (`bodies_to_clock`).
    pub(crate) fn dispatch_free(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> FreeRun {
        self.with_open_gear(|e| e.dispatch_free_in(c, person, frame, None))
    }

    /// What the species of a person can do (s11 3.4 species card): from its profile in the world's
    /// biosphere ([`species_caps`], found by the rule the scenes share,
    /// `population::native_profile`); the template human, a person without a species and a bare
    /// world (no biosphere to read) have the human card. A species the biosphere of the world does
    /// not list is a gap.
    fn species_caps_of(&mut self, person: PersonId) -> SpeciesCaps {
        let card = we_links::population::native_profile(&self.st, &self.or, person)
            .map(|p| p.map_or_else(we_acts::human_caps, species_caps));
        card.unwrap_or_else(|g| {
            self.report_gaps([g]);
            we_acts::human_caps()
        })
    }

    /// The read-only facts of a person for the act pipeline (w2 3.14, s11 Facts): the abilities of
    /// the species ([`species_caps`]), the reference human adjusted by the body (consciousness,
    /// sleep, posture, fatigue, pain, cold and hurt hands, the grasp slots, the manual-work factor
    /// and the walking speed), the needs, the place (indoors, light, rain, wind, a fire), the skill
    /// levels of the sheet and the things the person holds.
    ///
    /// The fires acts lit are burnt down to now first. One that burns with a flame at the place gives it
    /// the prop `fire`, for a new act and for the re-check of a long one alike.
    ///
    /// A thing's facts are those of its item record (s11 3.8): its spec as the word, its kind,
    /// mass, owner and state, and its props as the union the catalogue gives for its kind, word
    /// and state.
    ///
    /// The hand slots (s11 8.4) hold the things in the hands in id order, the right hand first; a
    /// thing takes as many hands as its grips, at least one (as in the scene), so a two-handed
    /// thing is in both slots. A species has the slots of its own hands: a body that cannot grip has
    /// only the mouth. A hand whose arm does not work is lost (`hand_lost`) and holds
    /// nothing; grips beyond the working hands get no slot. `free_hands` is the count of the free
    /// hand slots. The walking speed is under the whole carried mass with the water soaked into
    /// wet things (`we_space::items::load_kg`).
    ///
    /// `consent` stays empty: the world keeps no record of who asked for or permitted an act.
    ///
    /// `gone`: the things the person no longer has, though their records still name him
    /// (`own_facts`). They are not among his things, fill no hand and weigh nothing on him.
    fn act_facts_without(&mut self, person: PersonId, cat: &ActsCatalog, gone: &BTreeSet<ItemId>) -> we_acts::Facts {
        let actor = ActorId::Person(person);
        let mut act: ActFacts = we_acts::human_facts();
        act.species = self.species_caps_of(person);
        let now = self.st.now;
        self.burn_elements(now);
        // The things in the hands, in id order, each once per hand it takes (its grips,
        // s09 3.18 hands_used; at least one, as the scene counts them, w3 3.13).
        let mut in_hands: Vec<ItemId> = Vec::new();
        let mut carried_kg = 0.0;
        for it in self.st.items.on(actor) {
            if gone.contains(&it.id) {
                continue;
            }
            carried_kg += we_space::items::load_kg(it);
            if it.at.in_hand_of(actor) {
                in_hands.extend(std::iter::repeat_n(it.id, usize::from(it.grips.max(1))));
            }
        }
        in_hands.sort();
        // The hands that do not work, right first.
        let hands = [SlotKind::RightHand, SlotKind::LeftHand];
        let mut lost = [false; 2];
        if let Some(b) = self.st.people.get(person).and_then(|p| p.body.as_ref()) {
            let ctx = self.st.step_ctx(person, now);
            // s06 3.23: manual actions take base / fine capacity (not below the floor). The
            // capacity already has the hand factor in it (cold and shivering hands), with
            // arousal, alcohol, tremor, wounds and age, so no second factor is applied. The
            // walking speed is the body's own on level ground with what it carries.
            let p = &self.or.body;
            let caps = b.caps(&ctx, p);
            act.body.manual = 1.0 / caps.fine.max(p.cfg.manual_floor);
            // What he can lift (s12 craft): that of an able human by his strength. A heavier thing is refused.
            act.body.lift_kg = Some(we_acts_material::craft::CraftActor::human(actor).lift_kg * caps.strength.max(0.0));
            let mover = b.mover_view(carried_kg, &ctx, p);
            act.body.speed_m_s = Some(we_body::locomotion::speed_ms(
                &mover,
                we_body::locomotion::Gait::Walk,
                &we_body::locomotion::MoveEnv::default(),
                p,
            ));
            let nv = b.needs_view(&ctx, &self.or.body);
            act.body.pain = we_body::pain::pain01(b.pain);
            act.body.asleep = b.asleep();
            act.body.conscious = b.vit.alive && b.vit.conscious();
            act.body.posture = coarse_posture(b.posture, b.water.in_water);
            act.body.tired = nv.exhausted.min(4);
            let signs = we_body::signs::own_signs(b, &ctx, &self.or.body);
            act.body.cold_hands = signs.contains(&we_contracts::body::OwnSign::HandsNumb);
            lost = hands.map(|h| hand_lost(&b.wounds, h));
            act.body.hurt_hands = b.wounds.iter().any(|w| {
                w.healed < 1.0
                    && w.severity >= 2
                    && matches!(
                        w.part,
                        we_core::scale::BodyPart::LeftArm | we_core::scale::BodyPart::RightArm
                    )
            });
            // Need levels 0..1: the sheet levels 0..3 of the body (s06 3.27) over 3.
            act.needs.hunger = f64::from(nv.food_level.min(3)) / 3.0;
            act.needs.thirst = f64::from(nv.water_level.min(3)) / 3.0;
            act.needs.sleep = f64::from(nv.sleep_level.min(3)) / 3.0;
            act.needs.cold = if signs.contains(&we_contracts::body::OwnSign::VeryCold) {
                1.0
            } else if signs.contains(&we_contracts::body::OwnSign::Cold) {
                0.5
            } else {
                0.0
            };
        }
        if let Some(p) = self.st.people.get(person) {
            let here = self.st.whereabouts.place_of(actor);
            act.place.id = here;
            if let (Some(g), Some(h)) = (self.graphs.get(&p.core.site), here) {
                act.place.indoors = g.indoors(h);
            }
            if self.lit_fire_at(here).is_some() {
                act.place.props.extend(PropKey::new(FIRE_PROP).ok());
            }
            // The light at the place, the same the observation and the scene have.
            let lux = self.lux_at(p.core.site, here);
            // [NEW] [unverified] Enough light for hand work: 10 lx (deep civil twilight reads
            // about 3 lx, a lit room 100 lx and more).
            // Unknown light is not enough light (gaps are never guessed); the caller records the gap.
            act.place.lux_ok = lux.is_some_and(|l| l >= LUX_OK);
            if let Some(w) =
                we_sim::sky::outside_weather(&self.st, &self.or, p.core.site, now)
            {
                // Rain that wets the ground (s11 3.11 WASH): snow washes no trace away, nor does the
                // trace of rain the planet's split leaves in every snowfall.
                act.place.rain = !act.place.indoors && we_sim::sky::wetting_rain(&w) > 0.0;
                act.place.wind = !act.place.indoors && w.wind_m_s >= WINDY_M_S;
            }
        }
        match we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            Ok(Some(sheet)) => {
                for (k, v) in &sheet.memory.skills {
                    act.skills.insert(*k, f64::from(*v));
                }
            }
            // Nobody, or a person without a body: no skills to read.
            Ok(None) => {}
            Err(e) => self.no_sheet(person, &e),
        }
        let mut bad = Vec::new();
        for it in self.st.items.on(actor) {
            if gone.contains(&it.id) {
                continue;
            }
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                // Carrying a thing does not make it his: owner and mine come from the item record.
                let held = slot == we_contracts::scales::PersonSlot::Hand;
                match thing_facts(cat, it, self.open_state(&TargetRef::Item(it.id)), self.st.attached.contains(&it.id), actor, held, true) {
                    Ok(f) => {
                        act.entities.insert(TargetRef::Item(it.id), f);
                    }
                    Err(e) => bad.push(e),
                }
            }
        }
        for e in bad {
            self.gap("world.dispatch.thing", e);
        }
        // s11 8.4: the hand slots name what they hold; a thing whose facts could not be built
        // still fills its hand (busy). A lost hand holds nothing: the things are in the others.
        let mut gripped = in_hands.into_iter().map(TargetRef::Item);
        let mut slots = Vec::with_capacity(3);
        act.body.free_hands = 0;
        for (kind, lost) in hands.into_iter().zip(lost).take(usize::from(act.species.hands)) {
            let state = if lost {
                SlotUse::Lost
            } else {
                match gripped.next() {
                    Some(id) if act.entities.contains_key(&id) => SlotUse::Holds(id),
                    Some(_) => SlotUse::Busy,
                    None => {
                        act.body.free_hands += 1;
                        SlotUse::Free
                    }
                }
            };
            slots.push(GraspSlot::new(kind, state));
        }
        slots.push(GraspSlot::new(SlotKind::Mouth, SlotUse::Free));
        act.body.slots = Some(slots);
        act
    }

    /// The facts by the item records alone, with nothing `gone`, for the tests. An act is judged by
    /// `own_facts`, which also knows what an open scene took from the person.
    #[cfg(test)]
    pub(crate) fn act_facts(&mut self, person: PersonId, cat: &ActsCatalog) -> we_acts::Facts {
        self.act_facts_without(person, cat, &BTreeSet::new())
    }

    /// A person whose stored data make no character sheet: a gap, once per person. His act is
    /// judged without skills.
    fn no_sheet(&mut self, person: PersonId, e: &we_sim::SimError) {
        let ev = we_sim::action::sheet_gap(&mut self.st, person, e);
        self.log_sim(ev.into_iter().collect());
    }

    /// The free act of a person, inside a scene when `scene` is given (w3 3.12 step 4 "free
    /// act"): the step length bounds the act, the scene cast are its observers (with the levels
    /// at which each perceives the actor this moment) and an actor out of arm's reach is not in
    /// reach of the act. A thing a role names is in reach only where it is (`item_reach`), outside
    /// scenes from where the act has led the actor by then (`reach_along`).
    pub(crate) fn dispatch_free_in(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        scene: Option<&crate::scene::SceneRun>,
    ) -> FreeRun {
        let verb = frame.class.as_str().to_string();
        let actor = ActorId::Person(person);
        let fail = |verb: String| FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb,
            feel: Feel::Refused,
            refusal: None,
            by_leave: false,
        };
        // The registry of the engine (built once, ACTS-10); the Arc keeps it borrowable while
        // the engine itself is changed below.
        let acts = Arc::clone(&self.acts);
        let (reg, cat) = (&acts.registry, &acts.catalog);
        let fams = match reg.families() {
            Ok(f) => f,
            Err(e) => {
                self.gap("world.dispatch.families", format!("{verb}: {e}"));
                return fail(verb);
            }
        };
        let mut facts = self.own_facts(person, cat, scene);
        if let Some(p) = self.st.people.get(person) {
            let site = p.core.site;
            if self.lux_of(site, self.st.now).is_none() {
                self.gap("world.dispatch.lux", format!("{site:?}: light unknown, taken as dark"));
            }
        }
        let mut roles = BTreeMap::new();
        let mut unbound = Vec::new();
        for (role, target) in &frame.roles {
            let key = match target {
                EntityRef::Me => Some(HKey::Actor(actor)),
                EntityRef::Known(h)
                | EntityRef::Stranger(h)
                | EntityRef::Thing(h)
                | EntityRef::Place(h) => self.sessions.get(&c).and_then(|s| s.resolve(h.0)),
            };
            let (id, kind) = match key {
                Some(HKey::Actor(a)) => (
                    TargetRef::Actor(a),
                    if a == actor {
                        EntityKind::Myself
                    } else {
                        EntityKind::Person
                    },
                ),
                Some(HKey::Item(i)) => (TargetRef::Item(i), EntityKind::Thing),
                Some(HKey::Place(p)) => (TargetRef::Place(p), EntityKind::Place),
                None => {
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                }
            };
            if facts.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                roles.insert(*role, RoleFill::Entity(id));
                continue;
            }
            if let TargetRef::Item(i) = id {
                // A thing named by a role has the facts of its item record (s11 3.8).
                let Some(it) = self.st.items.get(i) else {
                    self.gap("world.dispatch.item", format!("{i:?}: named by a role, not in the item registry"));
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                };
                match thing_facts(cat, it, self.open_state(&id), self.st.attached.contains(&i), actor, false, self.item_reach(actor, it, scene, self.act_place(actor, scene))) {
                    Ok(f) => {
                        facts.entities.insert(id.clone(), f);
                        roles.insert(*role, RoleFill::Entity(id));
                    }
                    Err(e) => {
                        self.gap("world.dispatch.thing", e);
                        unbound.push(Unbound::role(*role, ref_name(target)));
                    }
                }
                continue;
            }
            let seen = self.role_facts(cat, actor, kind, &id, scene);
            facts.entities.insert(id.clone(), seen);
            roles.insert(*role, RoleFill::Entity(id));
        }
        name_destination(cat, &frame.class, &mut roles, &unbound);
        let mut af = ActFrame {
            cls: frame.class.clone(),
            lemma: None,
            roles,
            unbound,
            source: we_contracts::scales::FrameSource::Free,
        };
        // A frame with no plan is refused by the attempt. In a scene no act leads elsewhere (below).
        if let (None, Ok(plan)) = (scene, we_acts::decompose(cat, &af)) {
            self.reach_along(cat, actor, &plan, &mut facts);
        }
        let fam_id = reg.route(cat, &frame.class);
        let family = fam_id
            .as_ref()
            .map(family_key)
            .unwrap_or_else(|| "core".to_string());
        let now = self.st.now;
        // A new act: the actor has left any attended work still in progress.
        self.acts_ext.router.cancel(actor);
        // An act that carries the actor to another place takes at least the minutes of his own way
        // there, as the Go move does. Nobody gets there without a walking speed or on a road nobody
        // knows, nor out of a scene: a scene is left by its Leave move (DECISIONS.md 54).
        let mut walk = None;
        // A walk that names neither a place to go to nor somebody or something to walk up to leads nowhere: it is
        // refused, not done where he stands. A name nobody could resolve keeps its own refusal.
        let to_somewhere = af.roles.contains_key(&we_contracts::scales::Role::Destination)
            || af.roles.values().any(|f| match f {
                RoleFill::Entity(TargetRef::Actor(a)) => *a != actor,
                RoleFill::Entity(TargetRef::Item(_)) => true,
                _ => false,
            });
        if NEEDS_A_WAY.contains(&verb.as_str()) && af.unbound.is_empty() && !to_somewhere {
            self.emit(WorldEvent::FamilyAct { actor, family, class: verb.clone(), done: false, seconds: 0.0 });
            return FreeRun { refusal: Some(RefuseReason::ThingNone), ..fail(verb) };
        }
        if let Some(to) = way_of(cat, &af, self.act_place(actor, scene)) {
            let road = scene.is_none().then(|| self.go_road(person, to, now));
            if road == Some(RoadTime::Unknown) {
                self.gap(GO_ROAD_GAP, GO_ROAD_ABOUT);
            }
            let Some(RoadTime::Minutes(minutes)) = road else {
                self.emit(WorldEvent::FamilyAct {
                    actor,
                    family,
                    class: verb.clone(),
                    done: false,
                    seconds: 0.0,
                });
                return FreeRun {
                    refusal: (road == Some(RoadTime::CannotWalk))
                        .then_some(RefuseReason::BodyPosture),
                    by_leave: scene.is_some(),
                    ..fail(verb)
                };
            };
            let way = Span::minutes((minutes.ceil() as i64).max(1));
            walk = Some((way, self.go_ground_gaps(person, to, now)));
        }
        // The staging and role binding below read the family states (the land store).
        acts.load_states(&self.st.acts);
        // The typed family facts of the world, staged on the family for this attempt (ACTS-1).
        let staged = self.stage_act(
            reg,
            cat,
            fam_id.as_ref(),
            person,
            &mut af,
            &mut facts,
            scene.map(|r| r.spec.step_seconds()),
        );
        let mut sheets = BTreeMap::new();
        match we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            Ok(Some(sheet)) => {
                sheets.insert(actor, sheet);
            }
            Ok(None) => {}
            Err(e) => self.no_sheet(person, &e),
        }
        let roller = we_acts::system::SheetRoller {
            judge: &self.or.judge,
            dice: we_checks::dice::DiceSource::new(self.seed, we_checks::dice::DiceScope::Act),
            sheets: &sheets,
        };
        let observers: Vec<we_acts::notice::ObserverView> = scene
            .map(|run| observers_of(run, actor))
            .unwrap_or_default();
        let ctx = we_acts::system::AttemptCtx {
            cat,
            families: &fams,
            rules: Default::default(),
            now,
            step_s: scene.map(|r| r.spec.step_seconds()),
            roller: &roller,
            observers: &observers,
        };
        let mut report = self
            .st
            .acts
            .attempt(&ctx, &mut self.st.ids, actor, &facts, &af);
        let done = report.observation.done;
        let going = report.observation.going;
        let feel = report.observation.feel;
        let refusal = report.observation.refused.as_ref().map(|r| r.reason);
        let mut seconds = report.ledger.seconds;
        // The way is charged when the act did move him: a failed one leaves him where he is.
        let mut undecided = Vec::new();
        if let Some((way, ground)) = walk.filter(|_| moves(&report.contract, actor)) {
            seconds = seconds.max(way.as_seconds_f64());
            for fx in &mut report.contract {
                if let we_contracts::effect::Effect::Time { who, spent } = fx {
                    if *who == actor {
                        *spent = (*spent).max(way);
                    }
                }
            }
            undecided = ground;
        }
        // The things a staged act makes come with their mass and food state in the residue.
        let residue_makes = matches!(staged, residue::Staged::Material { .. });
        if residue_makes {
            if let Some(pid) = report.process {
                // A long act: its finished or broken-off contract must not make them again.
                self.acts_ext.staged_procs.insert(pid);
            }
        }
        let end = act_end(&report.contract, actor, now);
        let contract = typed::food_contract(&af.cls, residue_makes, &report.contract);
        self.apply_act_contract(&contract, residue_makes, end, "world.dispatch.effects");
        for (code, about) in undecided {
            self.gap(code, about);
        }
        self.settle_act(reg, &staged, actor, &af.cls, &report, &facts, now);
        self.emit(WorldEvent::FamilyAct {
            actor,
            family,
            class: verb.clone(),
            done,
            seconds,
        });
        // State an adapter keeps past the act lives only in the cache: a save would lose it.
        self.settle_adapters(&acts, &verb);
        let minutes = if seconds.is_finite() && seconds > 0.0 {
            (seconds / 60.0).ceil() as i64
        } else {
            1
        };
        FreeRun {
            done,
            going,
            minutes,
            seconds: if seconds.is_finite() { seconds.max(0.0) } else { 0.0 },
            verb,
            feel,
            refusal,
            by_leave: false,
        }
    }
}

/// The acts that are nothing but a way to another place.
const NEEDS_A_WAY: [&str; 2] = ["motion.walk", "motion.travel"];

impl<S: EventStore> Engine<S> {
    /// Whom a free act of plain going leads `actor` up to: the other person its frame names.
    pub(crate) fn walks_up_to(&self, c: ControllerId, actor: ActorId, frame: &Frame) -> Option<ActorId> {
        let class = frame.class.as_str();
        if class != "motion.approach" && !NEEDS_A_WAY.contains(&class) {
            return None;
        }
        let s = self.sessions.get(&c)?;
        frame.roles.values().find_map(|r| match r {
            EntityRef::Known(h) | EntityRef::Stranger(h) => match s.resolve(h.0)? {
                HKey::Actor(a) if a != actor => Some(a),
                _ => None,
            },
            _ => None,
        })
    }
}

/// Gives an act of moving the destination its `move_self` step reads when the frame names the place it
/// leads to in the role `place` or `patient` only. An act of another family can be about a place without
/// going there.
fn name_destination(
    cat: &ActsCatalog,
    class: &ClassId,
    roles: &mut BTreeMap<we_contracts::scales::Role, RoleFill>,
    unbound: &[Unbound],
) {
    use we_contracts::scales::Role;
    let Some(def) = cat.class(class) else { return };
    let moving = family_key(&def.family) == "motion"
        || ["move_self", "climb", "crawl", "violence.flee"].contains(&class.as_str());
    if !moving
        || !def.plan.iter().any(|s| s.prim == we_acts::Prim::MoveSelf)
        || roles.contains_key(&Role::Destination)
        || unbound.iter().any(|u| u.for_role(Role::Destination))
    {
        return;
    }
    let named = [Role::Place, Role::Patient]
        .iter()
        .filter_map(|r| roles.get(r))
        .find(|f| matches!(f, RoleFill::Entity(TargetRef::Place(_))))
        .cloned();
    if let Some(to) = named {
        roles.insert(Role::Destination, to);
    }
}

/// The place other than `here` where the plan of a frame leaves its actor: the destination of the last
/// `move_self` step that leads away. None = the act keeps him where he is.
fn way_of(cat: &ActsCatalog, af: &ActFrame, here: Option<PlaceId>) -> Option<PlaceId> {
    // A frame that has no plan moves nobody: the attempt refuses it with its reason.
    let plan = we_acts::decompose(cat, af).ok()?;
    plan.steps
        .iter()
        .rev()
        .filter(|s| s.prim == we_acts::Prim::MoveSelf)
        .find_map(|s| match s.entity(we_contracts::scales::Role::Destination) {
            Some(TargetRef::Place(p)) if Some(*p) != here => Some(*p),
            _ => None,
        })
}

/// Whether a contract moves the actor to a place.
fn moves(contract: &[we_contracts::effect::Effect], actor: ActorId) -> bool {
    contract
        .iter()
        .any(|e| matches!(e, we_contracts::effect::Effect::Move { who, .. } if *who == actor))
}

/// When what `contract` reports of `who` from `from` on is over: its Time effect says how long the act, or
/// the reported tick of a long act, took. A long act that only starts, or is broken off, has none.
fn act_end(contract: &[we_contracts::effect::Effect], who: ActorId, from: Instant) -> Instant {
    let spent = contract.iter().rev().find_map(|e| match e {
        we_contracts::effect::Effect::Time { who: w, spent } if *w == who => Some(*spent),
        _ => None,
    });
    from.saturating_add(spent.unwrap_or(we_core::time::Span::ZERO))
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

impl<S: EventStore> Engine<S> {
    /// The open state key acts left on an entity: a place's from `Effect::PlaceState`, any other's
    /// from `Effect::EntityState`. None = no act changed it.
    fn open_state(&self, id: &TargetRef) -> Option<&StateKey> {
        match id {
            TargetRef::Place(p) => self.st.place_states.get(p),
            _ => self.st.entity_states.get(id),
        }
    }

    /// The facts of an actor or a place a role names (`role_entity`) with its open state, and for a living
    /// person or beast the props the catalogue gives the living (s11 3.8 `person:*`: alive). A dead one has
    /// none of these.
    fn role_facts(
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
    fn living(&self, a: ActorId, scene: Option<&crate::scene::SceneRun>) -> bool {
        scene.and_then(|run| run.scene.actors.get(&a)).is_none_or(|x| x.alive)
            && a.person().is_none_or(|p| {
                self.st.people.get(p).is_some_and(|q| q.core.alive && q.body.as_ref().is_none_or(|b| b.vit.alive))
            })
    }

    /// The place an act of the actor starts at: that of his scene, else where he is.
    fn act_place(&self, actor: ActorId, scene: Option<&crate::scene::SceneRun>) -> Option<PlaceId> {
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
    fn own_facts(&mut self, person: PersonId, cat: &ActsCatalog, scene: Option<&crate::scene::SceneRun>) -> we_acts::Facts {
        let on_him = self.st.items.on(ActorId::Person(person));
        let gone: BTreeSet<ItemId> = on_him.into_iter().filter(|it| self.moved_copy(it, scene).is_some()).map(|it| it.id).collect();
        self.act_facts_without(person, cat, &gone)
    }

    /// Whether a thing is in reach of the actor when he is at `here`: on him; on another within arm's
    /// reach in the scene (one who left it is not), or at the same place outside scenes; or lying at
    /// that place. Who has a thing in a scene is what the scene's copy of it says, for those outside
    /// that scene too (`moved_copy`).
    fn item_reach(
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
    fn reach_along(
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

    /// Applies the contract effects of an act done at once to the world state, then settles what
    /// the act made (`settle_made`).
    /// `residue_makes`: the act was staged on a material family, whose residue makes the things
    /// with their mass and food state; its `ItemMade` effects are not applied a second time.
    /// `at` is the end of the act or of the reported tick (`act_end`), as
    /// `we_sim::apply_effects` expects of a batch with a Time effect.
    ///
    /// `Effect::Trace` is left out for every caller: the acts store that lowered the contract has
    /// already committed the same traces (`ActsStore`: an act done at once, a finished and an
    /// interrupted process), with their family and the life of their environment. Applying them
    /// here would lay each trace a second time under the core family. Traces that no act of the
    /// store left (scene links) go to `we_sim::apply_effects` directly, not through here.
    pub(crate) fn apply_act_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        at: Instant,
        code: &'static str,
    ) {
        self.apply_contract_batch(&contract_batch(contract, residue_makes), at, code);
        self.settle_made(contract, residue_makes, None);
    }

    /// As `apply_act_contract`, for a long act that finished or was broken off: its effects were
    /// planned when it started, and others may have changed or used up its things since. They are
    /// first resolved against the world as it is now (`we_sim::effects::settle_late`), so one
    /// vanished thing does not lose the time, the skill use and the products of the act. Each
    /// effect with nothing left to act on, or on a thing that is not where the act could take it, is
    /// the gap `world.acts.late`. The made records of the act are the caller's to settle (`settle_made`).
    fn apply_late_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        at: Instant,
        code: &'static str,
    ) {
        let batch = contract_batch(contract, residue_makes);
        let (kept, left_out) = we_sim::effects::settle_late(&self.st, &batch);
        for e in left_out {
            self.gap("world.acts.late", format!("{e:?}"));
        }
        self.apply_contract_batch(&kept, at, code);
    }

    fn apply_contract_batch(&mut self, batch: &[we_contracts::effect::Effect], at: Instant, code: &'static str) {
        if batch.is_empty() {
            return;
        }
        match we_sim::apply_effects(&mut self.st, &self.or, batch, None, at) {
            Ok(ev) => {
                self.log_sim(ev);
                self.keep_cooked(batch);
            }
            Err(e) => self.gap(code, e.to_string()),
        }
    }

    /// Takes the made records of an act out of the acts store, so it stays bounded. Each must have
    /// become an item (`Effect::ItemMade` of the contract); one that did not is the gap
    /// `world.acts.made_lost`. `residue_makes`: nothing is asked of the contract. It has an
    /// `ItemMade` only for what is made of things of a known mass, not for the sheaves of a reaped
    /// field, and the residue that makes the things reports those it cannot make (`world.acts.residue`,
    /// `world.acts.late`). `act`: the number of the act; the store commits all long acts that end in one
    /// moment before the first of them is settled, and the records of the others wait for their own
    /// report. None = the store has only the records of this act.
    fn settle_made(&mut self, contract: &[we_contracts::effect::Effect], residue_makes: bool, act: Option<u64>) {
        let (made, others): (Vec<_>, Vec<_>) = self
            .st
            .acts
            .drain_made()
            .into_iter()
            .partition(|rec| act.is_none_or(|n| rec.key.n == n));
        self.st.acts.made = others;
        if residue_makes {
            return;
        }
        let mut items: Vec<(ActorId, &str, PlaceId)> = contract
            .iter()
            .filter_map(|e| match e {
                we_contracts::effect::Effect::ItemMade { spec, by, at } => {
                    Some((*by, spec.spec.as_str(), *at))
                }
                _ => None,
            })
            .collect();
        for rec in made {
            let hit = items.iter().position(|(by, kind, at)| {
                *by == rec.by && *kind == rec.kind.as_str() && rec.at.is_none_or(|p| p == *at)
            });
            match hit {
                Some(i) => {
                    items.remove(i);
                }
                None => self.gap(
                    "world.acts.made_lost",
                    format!(
                        "{:?} made {} at {:?}: no item (no mass known)",
                        rec.by,
                        rec.kind.as_str(),
                        rec.at
                    ),
                ),
            }
        }
    }

    /// The going long acts (processes) of an actor, by id.
    pub(crate) fn going_acts(&self, actor: ActorId) -> Vec<ProcessId> {
        self.st
            .acts
            .procs_of(None, Some(actor), true)
            .iter()
            .map(|p| p.id)
            .collect()
    }

    /// The facts of the actor of a long act for its mid-process re-check (s11 8.6): his facts
    /// now, with the entities the roles of the act name. None for an actor who is not a person
    /// (no re-check). A thing a role names has the facts of its item record (s11 3.8), as in
    /// the free act; a thing no longer in the registry is absent from the facts.
    fn process_facts(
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

    /// One scene moment of the long acts of its cast (s11 3.10, 8.6; w3 3.12 step 4): every
    /// going process of an actor present in the scene advances by the step at his tempo and is
    /// re-checked against his facts now; each report is applied to the world (a finished act
    /// commits its deferred effects, an interrupted one its half-done states), then finished
    /// and stopped processes are swept. Processes of other scenes are not touched.
    pub(crate) fn advance_acts(
        &mut self,
        run: &crate::scene::SceneRun,
        at: Instant,
    ) -> Vec<ProcessReport> {
        let actors: BTreeSet<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| !self.going_acts(*a).is_empty())
            .collect();
        if actors.is_empty() {
            return Vec::new();
        }
        // The registry of the engine (built once, ACTS-10): the family re-checks of the
        // processes read the same adapters as the free act that started them.
        let acts = Arc::clone(&self.acts);
        let (reg, cat) = (&acts.registry, &acts.catalog);
        let fams = match reg.families() {
            Ok(f) => f,
            Err(e) => {
                self.gap("world.acts.families", e);
                return Vec::new();
            }
        };
        let mut rows = BTreeMap::new();
        for a in &actors {
            // One actor runs one long act at a time in a scene; the roles of all of them are
            // merged so that the re-check of each sees the entities it names. Each is at the place
            // of the scene to its end: none leads elsewhere (DECISIONS.md 54).
            let mut merged = BTreeMap::new();
            for p in self.st.acts.procs_of(None, Some(*a), true) {
                merged.extend(p.plan.frame.roles.clone());
            }
            let facts = self.process_facts(cat, *a, &merged, Some(run));
            rows.insert(*a, (facts, observers_of(run, *a)));
        }
        let world = ProcWorld { rows };
        let reports = self.st.acts.advance_processes_of(
            cat,
            &we_acts::JudgeRules::default(),
            Some(&fams),
            &world,
            &actors,
            at,
            run.spec.step_seconds(),
        );
        for rep in &reports {
            let facts = world.rows.get(&rep.actor).and_then(|r| r.0.as_ref());
            self.settle_long_act(rep, facts, at, "world.acts.process");
        }
        self.st.acts.sweep_processes();
        // What the family re-checks leave in the cached adapters a save would lose (ACTS-10).
        self.settle_adapters(&acts, "long acts");
        reports
    }

    /// Breaks off every going long act of an actor (he left the scene, can no longer act, chose
    /// something else, or the scene closed): deferred state changes become half-done if any
    /// work was done (s11 3.10), applied to the world; the processes are swept. Returns how
    /// many were stopped.
    pub(crate) fn interrupt_acts_of(
        &mut self,
        actor: ActorId,
        scene: Option<&crate::scene::SceneRun>,
        at: Instant,
    ) -> usize {
        let ids = self.going_acts(actor);
        if ids.is_empty() {
            return 0;
        }
        let acts = Arc::clone(&self.acts);
        let mut n = 0;
        for id in ids {
            let roles = self
                .st
                .acts
                .processes
                .get(&id)
                .map(|p| p.plan.frame.roles.clone())
                .unwrap_or_default();
            let facts = self.process_facts(&acts.catalog, actor, &roles, scene);
            if let Some(rep) = self.st.acts.interrupt(id, at, facts.as_ref()) {
                self.settle_long_act(&rep, facts.as_ref(), at, "world.acts.interrupt");
                n += 1;
            }
        }
        if n > 0 {
            self.st.acts.sweep_processes();
        }
        n
    }

    /// Applies the report of a long act to the world: its contract (`apply_late_contract`, then
    /// `settle_made`; a refused batch is the gap `code`; without the state `cooked` of an act that does not cook,
    /// `typed::food_contract`), then the typed effects the contract has no variant for
    /// (`route_late`), then its end as an event. An act that stopped unfinished leaves its attended
    /// work with it, whoever stopped it: the residue held for its end (products, food states, needs,
    /// moods) is dropped. Not so the residue of an act that is done, whatever he does next, and that
    /// of land work, whose step was done on the plot when it started (DECISIONS 47). Called before
    /// the processes are swept.
    /// `facts`: those of the re-check; None = an actor who is not a person.
    fn settle_long_act(
        &mut self,
        rep: &ProcessReport,
        facts: Option<&we_acts::Facts>,
        at: Instant,
        code: &'static str,
    ) {
        let staged = self.staged_end(rep);
        let (n, land) = self
            .st
            .acts
            .processes
            .get(&rep.id)
            .map_or((None, false), |p| (Some(p.n), p.family.as_str() == we_acts_material::common::LAND));
        let kept = rep.state == ProcState::Done || (rep.state == ProcState::Stopped && land);
        if let Some(n) = n.filter(|_| staged && kept) {
            self.keep_residue(rep.actor, n);
        }
        if rep.state == ProcState::Stopped {
            self.acts_ext.router.cancel(rep.actor);
        }
        let contract = match self.st.acts.processes.get(&rep.id) {
            Some(p) => typed::food_contract(&p.plan.frame.cls, staged, &rep.contract),
            None => rep.contract.clone(),
        };
        // The contract lands at the end of the reported tick (`act_end`), as that of an act at once.
        let end = act_end(&contract, rep.actor, at);
        self.apply_late_contract(&contract, staged, end, code);
        self.settle_made(&contract, staged, n);
        self.route_late(rep, staged, facts, at);
        self.emit_long_act(rep);
    }

    /// Unties the residue held for the end of act `n` from its actor: it lands at its time, also when
    /// he leaves or starts something else before. It is the first entry of the act (`settle_act` holds
    /// the whole residue back as one); the attended tails the family itself planned come after it and
    /// stay tied to him.
    fn keep_residue(&mut self, actor: ActorId, n: u64) {
        for d in &mut self.acts_ext.router.queue {
            if d.actor == actor && d.seq == n && d.k == 0 {
                d.attend = false;
            }
        }
    }

    /// The typed-only effects of a long act (`Engine::route_typed`). They were deferred when it
    /// started, so its `AttemptReport` had none, and the report of its end carries them.
    /// `staged`: the act was staged on a material family.
    ///
    /// Sleep is the exception: `Effect::Need` puts the person to sleep from now on for the length
    /// of the act, and here that time is already over. Applying it would make him sleep it a
    /// second time, so it is the gap `world.acts.effect` instead.
    fn route_late(&mut self, rep: &ProcessReport, staged: bool, facts: Option<&we_acts::Facts>, at: Instant) {
        let Some(p) = self.st.acts.processes.get(&rep.id) else {
            self.gap("world.acts.effect", format!("{:?}: reported, not in the acts store", rep.id));
            return;
        };
        let verb = p.plan.frame.cls.as_str().to_string();
        let typed_food = staged && p.family.as_str() == we_acts_material::common::FOOD;
        let (slept, rest): (Vec<we_acts::ActEffect>, Vec<we_acts::ActEffect>) = rep
            .effects
            .iter()
            .cloned()
            .partition(|e| matches!(e, we_acts::ActEffect::Need { need: we_acts::BodyNeed::Sleep, .. }));
        if !slept.is_empty() {
            self.gap("world.acts.effect", format!("{verb}:need:sleep: the time of the long act is over"));
        }
        // The acts store lowers the effects of an actor without facts against the same ones.
        let human = we_acts::human_facts();
        self.route_typed(&verb, &rest, typed_food, facts.unwrap_or(&human), at);
    }

    /// Whether a long-act report is of an act staged on a material family (its residue makes
    /// the things); an ended one is forgotten, so the set stays bounded.
    fn staged_end(&mut self, rep: &ProcessReport) -> bool {
        if rep.state == ProcState::Going {
            self.acts_ext.staged_procs.contains(&rep.id)
        } else {
            self.acts_ext.staged_procs.remove(&rep.id)
        }
    }

    /// The end of a long act as a world event (a step of a going one is not logged).
    fn emit_long_act(&mut self, rep: &ProcessReport) {
        let end = match rep.state {
            ProcState::Going => return,
            ProcState::Done => "done",
            ProcState::Stopped => "stopped",
        };
        self.emit(WorldEvent::LongAct {
            actor: rep.actor,
            process: rep.id,
            end: end.to_string(),
            refused: rep.refused.as_ref().map(|r| crate::scene::kind_code(&r.reason)),
        });
    }

    /// After a call into the act families: what an adapter keeps that the world state does not
    /// hold is the gap `world.dispatch.held_state`, a family state that did not encode or decode
    /// is the gap `world.acts.family_state`; then the adapters' states are emptied, so the
    /// cache holds nothing between calls (spec-acts ACTS-10). The faults are taken last, because
    /// `held_state` encodes the states once more: a fault it sets belongs to this call, not to the next.
    pub(crate) fn settle_adapters(&mut self, acts: &ActsSetup, what: &str) {
        let held = acts.held_state(&self.st.acts);
        for fault in acts.state_faults() {
            self.gap("world.acts.family_state", format!("{what}: {fault}"));
        }
        if !held.is_empty() {
            self.gap("world.dispatch.held_state", format!("{what}: {}", held.join("; ")));
        }
        acts.release_states();
    }

    /// The day boundary of the acts store (s11 3.11, 8.9): the day upkeep of the act families
    /// runs for the day that starts (the land store grows its plots and springs its traps,
    /// `ActFamily::daily`, with the day weather of the world), traces past their life are
    /// dropped, the log of the day that ended is closed (only the rows of long acts still going
    /// stay) and its time use is logged as one world event when anything was done. The fires that
    /// acts lit burn down to the new day. `Engine::long_skip` calls it too, once, for the last midnight
    /// the skip passed; the families then catch up the days before it. `closes` is the day the acts logged
    /// since the last call were done on: the day before `day` at a midnight, the day a long skip began on,
    /// for nobody acts during a skip. The food states and the water of things that are gone
    /// go too: the sync of a person's gear with the item registry removes items without an act.
    pub(crate) fn acts_day(&mut self, at: Instant, day: i64, closes: i64) {
        self.burn_elements(at);
        let items = &self.st.items;
        self.acts_ext.food.retain(|id, _| items.get(*id).is_some());
        self.acts_ext.elements.retain_items(|id| items.get(id).is_some());
        let acts = Arc::clone(&self.acts);
        match acts.registry.families() {
            Ok(fams) => {
                // The store is taken out for the upkeep so that the weather adapter can read
                // the rest of the engine.
                let mut store = std::mem::take(&mut self.st.acts);
                let world = DayWorld { eng: self, sites: Default::default(), misses: Default::default() };
                store.daily(&fams, &we_acts::DailyCtx { day, now: at, world: &world });
                let misses = world.misses.into_inner();
                self.st.acts = store;
                if !misses.is_empty() {
                    let list: Vec<String> = misses.into_iter().collect();
                    self.gap("world.acts.daily", format!("day {day}: weather unknown at {}", list.join(", ")));
                }
                self.settle_adapters(&acts, "day upkeep");
            }
            Err(e) => self.gap("world.acts.families", e),
        }
        self.st.acts.decay_traces(at);
        let d = self.st.acts.close_day(&acts.catalog, closes);
        if !d.rows.is_empty() {
            self.emit(WorldEvent::ActsDay {
                day: d.day,
                acts: d.time_use.acts,
                seconds: d.time_use.total_s,
                by_major: d.time_use.by_major,
            });
        }
    }
}

/// The site an open-air place belongs to; None for a place under a roof or of no site. The answer
/// comes from the saved state alone: `Engine.graphs` has only the sites somebody lives at, so what is
/// stored by place must not be looked up there.
fn open_site(st: &we_sim::WorldState, place: PlaceId) -> Option<SiteId> {
    let keys: Vec<String> = crate::places::open_keys().collect();
    st.sites.keys().find(|s| keys.iter().any(|k| crate::places::place_id(st.seed, *s, k) == place))
}

/// The world as the day upkeep of the act families sees it (`we_acts::DailyWorld`): the day
/// weather of a place is the mean of four samples a quarter of a day apart over the standard
/// day (its air temperature) and their mean rate over the day (its rain, mm), at the site the
/// place belongs to (`open_site`). A place that is no open place of a site, or a day the weather
/// oracle does not know, is unknown (and remembered in `misses`). No fauna model: no animal densities.
struct DayWorld<'a, S: EventStore> {
    eng: &'a Engine<S>,
    /// The sites of the places asked for so far: a catch-up asks for each of them every day.
    sites: std::cell::RefCell<BTreeMap<PlaceId, Option<SiteId>>>,
    misses: std::cell::RefCell<BTreeSet<String>>,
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
    fn day_weather(&self, place: &TargetRef, day: i64) -> Option<we_acts::DayWeatherView> {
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
fn hand_lost(wounds: &[we_body::types::Wound], hand: SlotKind) -> bool {
    hand.arm().is_some_and(|arm| {
        we_body::injury::part_factors(wounds)[arm as usize] <= 0.0
            || wounds.iter().any(|w| w.part == arm && w.limb_told >= 2)
    })
}

/// The effects of an act contract that `we_sim::apply_effects` is to apply (see
/// `Engine::apply_act_contract` for what is left out).
fn contract_batch(
    contract: &[we_contracts::effect::Effect],
    residue_makes: bool,
) -> Vec<we_contracts::effect::Effect> {
    contract
        .iter()
        .filter(|e| match e {
            we_contracts::effect::Effect::Trace { .. } => false,
            we_contracts::effect::Effect::ItemMade { .. } => !residue_makes,
            _ => true,
        })
        .cloned()
        .collect()
}

/// The facts of an actor or a place a role of an act names (a thing has `thing_facts`): its
/// kind, the state acts left on it (`Engine::open_state`) with the props the catalogue gives that
/// state (a wet person can be dried), and whether it is in reach (`role_reach`). What it has as a living
/// being is added by `Engine::role_facts`.
fn role_entity(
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
fn ref_name(target: &EntityRef) -> String {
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
fn role_reach(actor: ActorId, id: &TargetRef, scene: Option<&crate::scene::SceneRun>) -> bool {
    match (id, scene) {
        (TargetRef::Actor(a), Some(run)) if *a != actor => {
            let radius = |x: ActorId| run.scene.actors.get(&x).map_or(0.0, |s| s.r_body());
            let reach = crate::stage::ARM_REACH_M + radius(actor) + radius(*a);
            run.scene.dist(actor, *a).is_none_or(|d| d <= reach)
        }
        _ => true,
    }
}

/// What a scene moment supplies to the long acts of its cast: per actor his facts now (None =
/// no re-check) and how the others perceive him.
struct ProcWorld {
    rows: BTreeMap<ActorId, (Option<we_acts::Facts>, Vec<we_acts::notice::ObserverView>)>,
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

/// The result of a free act through the dispatcher.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FreeRun {
    pub done: bool,
    /// The act goes on as a long act (a process of the acts store, s11 3.10): not done yet,
    /// and not refused.
    pub going: bool,
    /// Whole minutes charged (at least 1).
    pub minutes: i64,
    /// Seconds the attempt took; 0 when it was refused before it began or they are unknown.
    pub seconds: f64,
    pub verb: String,
    /// What the actor feels of it (s11 3.9): `Refused` only when nothing was tried, `Going` for a long act.
    /// A failed roll is a `Partial`, `Spoiled` or `Hurt` one: it was tried, and it took its time.
    pub feel: Feel,
    /// Why the act was refused: the reason of the act pipeline, or `BodyPosture` for a way his body
    /// cannot walk. None = not refused, a failed roll, or no reason of the body, the thing or the
    /// place (a road nobody knows, `by_leave`).
    pub refusal: Option<RefuseReason>,
    /// Refused because it leads out of the running scene, which only the Leave move does.
    pub by_leave: bool,
}

/// \[NEW\] [unverified] Light enough for hand work, lx.
pub const LUX_OK: f64 = 10.0;
/// \[NEW\] [unverified] Wind from which the place counts as windy for acts, m/s (Beaufort 5,
/// fresh breeze, 8.0-10.7 m/s).
pub const WINDY_M_S: f64 = 8.0;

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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_cosmos::life::species::HUMAN_ID;

    /// The genesis planet of seed 1 with a biosphere of native species: (species id, manipulator
    /// grade).
    pub(crate) fn native_model(natives: &[(u64, f64)]) -> Arc<we_cosmos::PlanetModel> {
        use we_contracts::genesis::GenesisSpec;
        use we_contracts::keys::SpeciesId;
        use we_contracts::world::{Biosphere, CosmicYear};
        use we_cosmos::{CosmosConfig, PlanetCosmosService};
        let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, ..CosmosConfig::default() }).unwrap();
        let planet = cosmos.try_genesis_world(we_core::id::WorldSeed(1), &GenesisSpec::default()).unwrap();
        let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
        let species = natives.iter().map(|(id, manipulator)| SpeciesProfile {
            species_id: SpeciesId(*id),
            is_human: false,
            manipulator: *manipulator,
            ..we_cosmos::life::species::human_profile()
        });
        model.biosphere = Some(Biosphere {
            planet: model.refs.clone(),
            epoch: 0,
            year: CosmicYear(0.0),
            species: species.collect(),
            shares: vec![1.0 / natives.len() as f64; natives.len()],
            genesis: true,
        });
        Arc::new(model)
    }

    /// A world with one person holding bread and a knife in the hands (s11 3.8: the things have
    /// the facts of their item records), the controller attached and the handles of both things.
    fn bread_and_knife(
        seed: u64,
    ) -> (
        Engine<we_core::record::MemStore>,
        ControllerId,
        PersonId,
        we_core::id::ItemId,
        EntityRef,
        EntityRef,
    ) {
        use we_contracts::items::ItemAt;
        use we_contracts::keys::SpecKey;
        use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
        let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = 2;
        let mut e = Engine::genesis(
            we_core::id::WorldSeed(seed),
            &s,
            crate::config::EngineConfig::bare(),
            we_core::record::MemStore::new(),
        )
        .unwrap();
        let who = e.info().head.unwrap();
        let me = ActorId::Person(who);
        // Free hands: whatever genesis put in them goes to the bag.
        empty_hands(&mut e, who);
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let bread = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Food,
            SpecKey::new("bread").unwrap(),
            0.5,
            ItemSize::Small,
            hand.clone(),
            Some(me),
        );
        let knife = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Weapon,
            SpecKey::new("knife").unwrap(),
            0.3,
            ItemSize::Small,
            hand,
            Some(me),
        );
        let c = e.attach(who, crate::control::ControlMode::External).unwrap();
        let obs = e.observe(c).unwrap();
        let h = |id| {
            let s = e.sessions.get(&c).unwrap();
            obs.me
                .held
                .iter()
                .find(|v| s.resolve(v.thing.0) == Some(HKey::Item(id)))
                .map(|v| EntityRef::Thing(v.thing))
                .unwrap()
        };
        let (b, k) = (h(bread), h(knife));
        (e, c, who, bread, b, k)
    }

    fn frame(class: &str, roles: &[(we_contracts::scales::Role, EntityRef)]) -> Frame {
        Frame {
            class: ClassId::new(class).unwrap(),
            roles: roles.iter().cloned().collect(),
            amount: None,
        }
    }

    /// A world as in `bread_and_knife` in which the person has hardly an eye for things, so that many of
    /// his looks at the bread fail, and the frame of such a look: it takes nothing and changes nothing.
    fn poor_eye(seed: u64) -> (Engine<we_core::record::MemStore>, ControllerId, PersonId, Frame) {
        let (mut e, c, who, _, bread, _) = bread_and_knife(seed);
        e.st.people.get_mut(who).unwrap().mind.learned.insert(we_core::scale::SkillId::ATTENTION, 5);
        (e, c, who, frame("look", &[(we_contracts::scales::Role::Patient, bread)]))
    }

    /// s11 3.9: a free act is felt by the degree of its roll. One that was tried and failed is not a
    /// refused one, and a slow success is told from a full one.
    #[test]
    fn a_free_act_is_felt_by_its_degree() {
        let (mut e, c, who, look) = poor_eye(72);
        let mut seen = BTreeSet::new();
        for _ in 0..200 {
            let r = e.dispatch_free(c, who, &look);
            assert_eq!(r.refusal, None, "gaps {:?}", e.st.gaps);
            let degree = e.st.acts.log.last().unwrap().degree.expect("a look is rolled").value();
            let felt = match degree {
                2 | 3 => r.feel == Feel::Done,
                1 => r.feel == Feel::DoneSlow,
                -1 => r.feel == Feel::Partial,
                _ => matches!(r.feel, Feel::Partial | Feel::Spoiled),
            };
            assert!(felt && r.done == (degree >= 1) && !r.going, "degree {degree}: {r:?}");
            seen.insert(degree);
        }
        assert!(seen.contains(&1) && seen.contains(&-1), "{seen:?}");
    }

    /// The view of the controller says the same: his failed look is a try that came to little, with no
    /// reason of a refusal.
    #[test]
    fn the_view_tells_a_failed_free_act_from_a_refused_one() {
        use we_contracts::control::{Choice, Intent};
        let (mut e, c, _, look) = poor_eye(72);
        for _ in 0..40 {
            e.run_until_decision(Span::minutes(5)).unwrap();
            e.submit(c, Intent { choice: Choice::Free(look.clone()), ..Intent::wait() }).unwrap();
            let row = e.st.acts.log.last().expect("the look is in the log");
            let degree = row.degree.expect("a look is rolled").value();
            let view = e.sessions[&c].inbox.results.last().expect("a view");
            assert_eq!((view.verb.as_str(), view.refusal), ("look", None));
            if degree >= 1 {
                assert!(matches!(view.feel, Feel::Done | Feel::DoneSlow), "{degree}: {view:?}");
                continue;
            }
            assert!(matches!(view.feel, Feel::Partial | Feel::Spoiled), "{degree}: {view:?}");
            return;
        }
        panic!("no look failed: {:?}", e.st.acts.log);
    }

    #[test]
    fn held_things_have_the_props_mass_and_kind_of_their_items() {
        let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let facts = e.act_facts(who, &cat);
        let f = &facts.entities[&TargetRef::Item(bread)];
        let props: Vec<&str> = f.props.iter().map(|p| p.as_str()).collect();
        for p in ["grabbable", "edible", "cuttable", "cookable"] {
            assert!(props.contains(&p), "bread props {props:?}");
        }
        assert_eq!(f.words, vec!["bread".to_string()]);
        assert_eq!(f.mass_kg, Some(0.5));
        assert!(f.held && f.mine);
        assert_eq!(f.item_kind, Some(we_contracts::scales::ItemKind::Food));
    }

    #[test]
    fn the_body_fills_the_grasp_slots_manual_factor_and_walking_speed() {
        // requests/we-acts.md 1: the facts fields come from the world, not from the defaults.
        use we_contracts::validate::Record;
        let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let facts = e.act_facts(who, &cat);
        assert!(facts.check().is_ok(), "{:?}", facts.check());
        let held: Vec<TargetRef> = e
            .st
            .items
            .on(ActorId::Person(who))
            .iter()
            .filter(|it| it.at.in_hand_of(ActorId::Person(who)))
            .map(|it| TargetRef::Item(it.id))
            .collect();
        assert_eq!(held.len(), 2);
        assert!(held.contains(&TargetRef::Item(bread)));
        let (first, second) = (held.iter().min().unwrap().clone(), held.iter().max().unwrap().clone());
        assert_eq!(
            facts.body.slots,
            Some(vec![
                GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(first.clone())),
                GraspSlot::new(SlotKind::LeftHand, SlotUse::Holds(second)),
                GraspSlot::new(SlotKind::Mouth, SlotUse::Free),
            ])
        );
        assert_eq!(facts.body.free_hands, 0);
        // A held thing a step acts on frees its own hand; the other stays full.
        assert_eq!(facts.hands_for(&[&first]), 1);
        // The body's own walking speed (a healthy adult walks at about 1.2-1.6 m/s) and its
        // manual factor (the fine capacity of a calm body: about the reference).
        let v = facts.body.speed_m_s.expect("a body has a walking speed");
        assert!((0.8..2.0).contains(&v), "walk {v} m/s");
        let b = e.st.people.get(who).and_then(|p| p.body.as_ref()).unwrap();
        let p = &e.or.body;
        let ctx = e.st.step_ctx(who, e.st.now);
        assert_eq!(facts.body.manual, 1.0 / b.caps(&ctx, p).fine.max(p.cfg.manual_floor));
        assert!(facts.body.manual.is_finite() && facts.body.manual >= 1.0, "manual {}", facts.body.manual);
    }

    #[test]
    fn numb_hands_and_alcohol_slow_manual_work() {
        // s06 3.23: manual time is base / (fine capacity with the hand factor); numb hands keep a
        // tenth of their function (s06 hand_function), 2 g/L of alcohol 0.7 of the fine motor.
        let (mut e, _c, who, _, _, _) = bread_and_knife(70);
        let mut manual = |hand_exposure: f64, bac_g_l: f64| {
            let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
            b.thermal.shiver = 0.0;
            b.thermal.hand_exposure = hand_exposure;
            b.intox.bac_g_l = bac_g_l;
            hands_of(&mut e, who).0.body.manual
        };
        let calm = manual(0.0, 0.0);
        let numb = manual(1.0, 0.0);
        let drunk = manual(0.0, 2.0);
        assert!(numb >= 5.0 * calm, "numb {numb}, calm {calm}");
        assert!(drunk > 1.3 * calm, "drunk {drunk}, calm {calm}");
    }

    /// Puts everything in the hands of a person into the bag.
    fn empty_hands(e: &mut Engine<we_core::record::MemStore>, who: PersonId) {
        use we_contracts::items::ItemAt;
        let me = ActorId::Person(who);
        let held: Vec<_> = e.st.items.on(me).iter().filter(|it| it.at.in_hand_of(me)).map(|it| it.id).collect();
        for id in held {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: we_contracts::scales::PersonSlot::Bag, holder: me };
        }
    }

    /// The facts of a person, checked against the contract, and the use of the right and left hand.
    fn hands_of(e: &mut Engine<we_core::record::MemStore>, who: PersonId) -> (we_acts::Facts, SlotUse, SlotUse) {
        use we_contracts::validate::Record;
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let facts = e.act_facts(who, &cat);
        assert!(facts.check().is_ok(), "{:?}", facts.check());
        let slots = facts.body.slots.clone().unwrap();
        let hand = |k: SlotKind| slots.iter().find(|s| s.kind == k).unwrap().state.clone();
        let (right, left) = (hand(SlotKind::RightHand), hand(SlotKind::LeftHand));
        (facts, right, left)
    }

    #[test]
    fn a_two_handed_thing_fills_both_hands() {
        // s09 3.18: the hands in use are the sum of the grips.
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot};
        let (mut e, _c, who, _, _, _) = bread_and_knife(70);
        empty_hands(&mut e, who);
        let me = ActorId::Person(who);
        let (free, right, left) = hands_of(&mut e, who);
        assert_eq!((free.body.free_hands, right, left), (2, SlotUse::Free, SlotUse::Free));

        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let plank = put(&mut e, ItemKind::Float, "plank", 6.0, hand, Some(me));
        e.st.items.get_mut(plank).unwrap().grips = 2;
        let that = TargetRef::Item(plank);
        let (facts, right, left) = hands_of(&mut e, who);
        assert_eq!((right, left), (SlotUse::Holds(that.clone()), SlotUse::Holds(that.clone())));
        assert_eq!(facts.body.free_hands, 0);
        assert_eq!(facts.hands_for(&[]), 0);
        assert_eq!(facts.hands_for(&[&that]), 2);

        // A thing of no grips still takes the hand it is in; the other stays free.
        e.st.items.get_mut(plank).unwrap().grips = 0;
        let (facts, right, left) = hands_of(&mut e, who);
        assert_eq!((right, left), (SlotUse::Holds(that), SlotUse::Free));
        assert_eq!(facts.body.free_hands, 1);
    }

    #[test]
    fn a_hand_whose_arm_does_not_work_is_lost() {
        use we_body::types::Wound;
        use we_core::id::WoundId;
        use we_core::scale::BodyPart;
        for (tourniquet_s, limb_told) in [(Some(60.0), 0), (None, 2)] {
            let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
            empty_hands(&mut e, who);
            let now = e.st.now;
            let mut w = Wound::new(WoundId(1), BodyPart::LeftArm, we_contracts::scales::WoundKind::Cut, 3, 0.0, now);
            let hurt = |e: &mut Engine<we_core::record::MemStore>, w: &Wound| {
                e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds = vec![w.clone()];
            };
            // The wound alone leaves the hand its use.
            hurt(&mut e, &w);
            let (facts, right, left) = hands_of(&mut e, who);
            assert_eq!((facts.body.free_hands, right, left), (2, SlotUse::Free, SlotUse::Free));

            w.tourniquet_s = tourniquet_s;
            w.limb_told = limb_told;
            hurt(&mut e, &w);
            let (facts, right, left) = hands_of(&mut e, who);
            assert_eq!((facts.body.free_hands, right, left), (1, SlotUse::Free, SlotUse::Lost));
            assert_eq!(facts.hands_for(&[]), 1);

            // With the right arm hurt instead, what is held is in the left hand; a two-handed
            // thing gets no hand the body does not have.
            w.part = BodyPart::RightArm;
            hurt(&mut e, &w);
            let me = ActorId::Person(who);
            let it = e.st.items.get_mut(bread).unwrap();
            it.at = we_contracts::items::ItemAt::Person { slot: we_contracts::scales::PersonSlot::Hand, holder: me };
            it.grips = 2;
            let that = TargetRef::Item(bread);
            let (facts, right, left) = hands_of(&mut e, who);
            assert_eq!((facts.body.free_hands, right, left), (0, SlotUse::Lost, SlotUse::Holds(that.clone())));
            assert_eq!(facts.hands_for(&[&that]), 1);
        }
    }

    #[test]
    fn water_soaked_into_worn_things_slows_the_walk() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, ItemState, PersonSlot};
        let (mut e, _c, who, _, _, _) = bread_and_knife(70);
        let me = ActorId::Person(who);
        let worn = ItemAt::Person { slot: PersonSlot::Worn, holder: me };
        let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, worn, Some(me));
        let dry = hands_of(&mut e, who).0.body.speed_m_s.unwrap();
        let it = e.st.items.get_mut(cloak).unwrap();
        it.state = ItemState::Wet;
        it.soak = Some(5.0);
        let wet = hands_of(&mut e, who).0.body.speed_m_s.unwrap();
        assert!(wet < dry, "wet {wet} m/s, dry {dry} m/s");
    }

    /// A person whose stored data make no sheet acts without skills, and that is reported, once.
    #[test]
    fn a_free_act_without_a_sheet_is_a_gap() {
        let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
        let job = serde_json::from_value(serde_json::json!({
            "person": who,
            "occupation": "clerk",
            "hirer": we_contracts::effect::Party::World,
            "wage": 0,
            "period_days": 7,
            "paid_to": 0,
            "state": "employed",
            "years": -1.0
        }))
        .unwrap();
        e.st.people.get_mut(who).unwrap().econ.job = Some(job);
        let gaps = |e: &Engine<we_core::record::MemStore>| {
            e.st.gaps.seen().filter(|(code, _)| code.as_str() == "sim.action.sheet").count()
        };
        assert_eq!(gaps(&e), 0);
        use we_contracts::scales::Role;
        let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
        e.dispatch_free(c, who, &cut);
        assert_eq!(gaps(&e), 1);
    }

    #[test]
    fn snowfall_is_no_rain_for_an_act_and_washes_no_footprint_away() {
        use we_acts::trace::{life_of, TraceEnv};
        use we_contracts::effect::TraceKind;
        // Whether an act in the open (or at home) has rain when 2 mm/h fall at this air temperature,
        // and the life of a footprint it leaves.
        let act = |air_c: f64, snow_mm_h: f64, open: bool| {
            let mut e = crate::scene::fixture::bare(74, 2, |c| {
                let w = c.bare_weather.as_mut().unwrap();
                (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 2.0, snow_mm_h);
            });
            let who = e.info().head.unwrap();
            let site = e.st.people.get(who).unwrap().core.site;
            let g = e.graphs.get(&site).unwrap();
            let place = if open { g.street } else { g.home_of[&who] };
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), place));
            let acts = Arc::clone(&e.acts);
            let at = e.act_facts(who, &acts.catalog).place;
            assert_eq!((at.id, at.indoors), (Some(place), !open));
            let env = TraceEnv { indoors: at.indoors, rain: at.rain, wind: at.wind };
            (at.rain, life_of(TraceKind::Footprint, env))
        };
        let dry = life_of(TraceKind::Footprint, TraceEnv::default());
        let (rain, washed) = act(10.0, 0.0, true);
        assert!(rain && washed < dry, "{washed:?}");
        assert_eq!(act(-10.0, 0.0, true), (false, dry), "a sample without a split");
        assert_eq!(act(-10.0, 2.0, true), (false, dry), "a sample with its own split");
        // The planet's split is a logistic of the wet bulb: some rain is left in every snowfall.
        let planet = 2.0 * (1.0 - 1e-10);
        assert!(planet < 2.0);
        assert_eq!(act(-10.0, planet, true), (false, dry), "a snowfall of the planet's weather");
        // Sleet: its rain part washes.
        assert_eq!(act(1.0, 1.0, true), (true, washed));
        // No rain falls under a roof.
        assert!(!act(10.0, 0.0, false).0);
    }

    /// A head of a household at home, whose ways out are 600 m long, with the frame of `class` to the
    /// first of them; a leg wound of `severity` (0 = none).
    fn way_out(
        class: &str,
        severity: u8,
    ) -> (Engine<we_core::record::MemStore>, ControllerId, PersonId, PlaceId, Frame) {
        use we_contracts::scales::Role;
        let mut e = crate::scene::fixture::bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        // First: it rebuilds the place graphs and the roads.
        let c = e.attach(who, crate::control::ControlMode::External).unwrap();
        for g in e.graphs.values_mut() {
            for l in &mut g.graph.links {
                l.length_m = Some(600.0);
            }
        }
        let graphs = e.graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect();
        e.or.roads = Some(Arc::new(we_sim::oracles::GraphRoads { graphs, opts: Default::default() }));
        let now = e.st.now;
        let p = e.st.people.get_mut(who).unwrap();
        let site = p.core.site;
        if severity > 0 {
            p.body.as_mut().unwrap().wounds.push(we_body::types::Wound::new(
                we_core::id::WoundId(1),
                we_core::scale::BodyPart::LeftLeg,
                we_contracts::scales::WoundKind::Cut,
                severity,
                0.0,
                now,
            ));
        }
        let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let to = e.graphs[&site].neighbours(here)[0].0;
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(to));
        let to_exit = EntityRef::Place(we_contracts::control::Handle(h));
        (e, c, who, to, frame(class, &[(Role::Destination, to_exit)]))
    }

    /// requests:REQ-BODY-2: a free act to another place is no short cut past the road: it takes the
    /// minutes of the Go move, and a failed one leaves the person where he was.
    #[test]
    fn a_free_act_to_another_place_takes_the_minutes_of_the_way() {
        for class in ["climb", "crawl"] {
            let (mut e, c, who, to, act) = way_out(class, 0);
            let me = ActorId::Person(who);
            let here = e.st.whereabouts.place_of(me).unwrap();
            let now = e.st.now;
            // The roll of an attempt may fail; the dice of each one differ.
            let mut tries = 0;
            let (way, minutes) = loop {
                let RoadTime::Minutes(road) = e.go_road(who, to, now) else {
                    panic!("{class}: he can walk a known road");
                };
                let way = (road.ceil() as i64).max(1);
                let minutes = e.dispatch_free(c, who, &act).minutes;
                if e.st.whereabouts.place_of(me) == Some(to) {
                    break (way, minutes);
                }
                assert_eq!(e.st.whereabouts.place_of(me), Some(here));
                assert!(minutes < way, "{class}: a failed act does not take the way");
                tries += 1;
                assert!(tries < 20, "{class}: log {:?}", e.st.acts.log.last());
            };
            assert!(way > 1, "{class}: 600 m take {way} min");
            assert_eq!(minutes, way, "{class}");
            let until = e.st.people.get(who).unwrap().ext.onscreen;
            assert_eq!(until, Some(now.saturating_add(Span::minutes(way))), "{class}");
        }
    }

    /// s01 3.9, s09 3.16: a free act that carried the person over open ground records what is undecided
    /// of it, as the Go move does; a try that left him where he was records nothing.
    #[test]
    fn a_free_act_to_another_place_records_the_undecided_mud_and_snow() {
        use we_sim::oracles::{WeatherSample, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
        use we_sim::sky::{MUD_GAP, SNOW_GAP};
        // (mud, snow) recorded.
        let told = |e: &Engine<we_core::record::MemStore>| {
            let gap = |code: &str, subject: &str| {
                e.st.gaps.seen().any(|(k, about)| k.as_str() == code && about == Some(subject))
            };
            (gap(MUD_GAP, ROAD_MUD_ABOUT), gap(SNOW_GAP, ROAD_SNOW_ABOUT))
        };
        for class in ["climb", "crawl"] {
            for (air_c, precip_mm_h, want) in
                [(16.0, 3.0, (true, false)), (-10.0, 0.0, (false, true)), (16.0, 0.0, (false, false))]
            {
                let what = format!("{class} at {air_c} C, {precip_mm_h} mm/h");
                let (mut e, c, who, to, act) = way_out(class, 0);
                e.or.cfg.mud_rain_mm = None;
                e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                    air_c,
                    rh: 0.6,
                    wind_m_s: 2.0,
                    cloud: 0.4,
                    precip_mm_h,
                    snow_mm_h: 0.0,
                    fog: false,
                })));
                let me = ActorId::Person(who);
                let here = e.st.whereabouts.place_of(me);
                assert_eq!(told(&e), (false, false), "{what}: the set-up");
                // A sleeper has the legs for the way, but his attempt is refused.
                let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
                let awake = body.needs.sleep.clone();
                body.needs.sleep = awake.apply_sleep(body.now_min(), 60.0, None);
                assert!(matches!(e.go_road(who, to, e.st.now), RoadTime::Minutes(_)), "{what}");
                let r = e.dispatch_free(c, who, &act);
                assert_eq!((r.done, r.refusal), (false, Some(RefuseReason::BodyDown)), "{what}");
                assert_eq!(e.st.whereabouts.place_of(me), here, "{what}");
                assert_eq!(told(&e), (false, false), "{what}: nobody went");
                e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().needs.sleep = awake;
                // The roll of an attempt may fail; the dice of each one differ.
                let mut tries = 0;
                loop {
                    e.dispatch_free(c, who, &act);
                    if e.st.whereabouts.place_of(me) == Some(to) {
                        break;
                    }
                    assert_eq!(told(&e), (false, false), "{what}: a failed try");
                    tries += 1;
                    assert!(tries < 20, "{what}: log {:?}", e.st.acts.log.last());
                }
                assert_eq!(told(&e), want, "{what}");
            }
        }
    }

    /// P3: a walk leads to the place it names, also in the role `place` or `patient`; it is never done
    /// while he stands where he was. One that names nothing is refused.
    #[test]
    fn a_walk_goes_to_the_place_it_names_in_any_role() {
        use we_contracts::scales::Role;
        for (class, role) in [
            ("motion.walk", Role::Destination),
            ("motion.walk", Role::Place),
            ("motion.walk", Role::Patient),
            ("motion.travel", Role::Place),
            ("move_self", Role::Place),
        ] {
            let what = format!("{class} {role:?}");
            let (mut e, c, who, to, act) = way_out(class, 0);
            let me = ActorId::Person(who);
            let here = e.st.whereabouts.place_of(me);
            let act = frame(class, &[(role, act.roles[&Role::Destination])]);
            let mut tries = 0;
            loop {
                let r = e.dispatch_free(c, who, &act);
                if e.st.whereabouts.place_of(me) == Some(to) {
                    assert!(r.done, "{what}: {r:?}");
                    break;
                }
                assert_eq!(e.st.whereabouts.place_of(me), here, "{what}");
                assert!(!r.done, "{what}: done, but he did not move: {r:?}");
                tries += 1;
                assert!(tries < 20, "{what}: log {:?}", e.st.acts.log.last());
            }
        }
        for class in NEEDS_A_WAY {
            let (mut e, c, who, _, _) = way_out(class, 0);
            let want = refused(class, Some(RefuseReason::ThingNone));
            assert_eq!(e.dispatch_free(c, who, &frame(class, &[])), want);
            // The place he sets out from is no place to go to.
            let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(here));
            let from = EntityRef::Place(we_contracts::control::Handle(h));
            assert_eq!(e.dispatch_free(c, who, &frame(class, &[(Role::Source, from)])), want);
            for role in [Role::Destination, Role::Place] {
                let unknown = EntityRef::Place(we_contracts::control::Handle(9999));
                let r = e.dispatch_free(c, who, &frame(class, &[(role, unknown)]));
                assert_eq!((r.done, r.refusal), (false, Some(RefuseReason::ThingNotSeen)), "{class} {role:?}");
            }
        }
    }

    /// P13: a living person can be touched, embraced and examined; a dead one is not alive for the judge.
    #[test]
    fn a_living_person_can_be_touched_and_a_dead_one_is_not_alive() {
        use we_contracts::control::Handle;
        use we_contracts::scales::Role;
        let (mut e, c, who, _, _, _) = bread_and_knife(74);
        empty_hands(&mut e, who);
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        assert!(crate::engine::put(&mut e.st, ActorId::Person(other), here));
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(ActorId::Person(other)));
        let touch = |class: &str| frame(class, &[(Role::Patient, EntityRef::Stranger(Handle(h)))]);
        let to = |class: &str| frame(class, &[(Role::Recipient, EntityRef::Stranger(Handle(h)))]);
        let mut acts = ["body_contact", "body_care.touch_other", "body_care.embrace", "body_care.examine"].map(touch).to_vec();
        for class in ["talk_society.hug", "talk_society.kiss", "talk_society.comfort"] {
            acts.extend([touch(class), to(class)]);
        }
        for act in &acts {
            let class = act.class.as_str();
            let r = e.dispatch_free(c, who, act);
            assert_eq!(r.refusal, None, "{class}: {r:?}");
            assert_ne!(r.feel, Feel::Refused, "{class}: {r:?}");
        }
        e.st.people.get_mut(other).unwrap().core.alive = false;
        let r = e.dispatch_free(c, who, &touch("body_contact"));
        assert_eq!(r.refusal, Some(RefuseReason::ThingUnfit), "{r:?}");
    }

    /// A free act refused because of the way there: nothing done, the minute of the attempt.
    fn refused(class: &str, refusal: Option<RefuseReason>) -> FreeRun {
        FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb: class.to_string(),
            feel: Feel::Refused,
            refusal,
            by_leave: false,
        }
    }

    /// DECISIONS.md 54: he is told that it is his body, as by the Go move.
    #[test]
    fn who_cannot_walk_gets_nowhere_by_a_free_act() {
        for class in ["climb", "crawl"] {
            let (mut e, c, who, to, act) = way_out(class, 5);
            let me = ActorId::Person(who);
            let here = e.st.whereabouts.place_of(me).unwrap();
            assert_eq!(e.go_road(who, to, e.st.now), RoadTime::CannotWalk, "the set-up");
            for _ in 0..10 {
                let want = refused(class, Some(RefuseReason::BodyPosture));
                assert_eq!(e.dispatch_free(c, who, &act), want);
                assert_eq!(e.st.whereabouts.place_of(me), Some(here), "{class}");
            }
        }
    }

    /// Without a known road the act is refused and the gap told, as for the Go move; his body is sound.
    #[test]
    fn a_free_act_on_a_road_nobody_knows_is_refused_and_told() {
        let (mut e, c, who, _, act) = way_out("climb", 0);
        e.or.roads = None;
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.place_of(me).unwrap();
        assert_eq!(e.dispatch_free(c, who, &act), refused("climb", None));
        assert_eq!(e.st.whereabouts.place_of(me), Some(here));
        assert!(e.st.gaps.seen().any(|(k, _)| k.as_str() == GO_ROAD_GAP), "{:?}", e.st.gaps);
    }

    #[test]
    fn a_carried_thing_keeps_its_owner_and_eating_it_is_theft() {
        // s11 3.5: grasping or eating a thing owned by another (not mine) is Stole with that owner
        // as the victim; carrying it does not make it the carrier's.
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, Role};
        let (mut e, _c, who, mine_bread, _, _) = bread_and_knife(73);
        let me = ActorId::Person(who);
        let other = e
            .st
            .people
            .keys()
            .find(|p| *p != who)
            .map(ActorId::Person)
            .unwrap();
        let bag = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        let theirs = put(&mut e, ItemKind::Food, "bread", 0.5, bag.clone(), Some(other));
        let found = put(&mut e, ItemKind::Food, "bread", 0.5, bag, None);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let facts = e.act_facts(who, &cat);
        let f = &facts.entities[&TargetRef::Item(theirs)];
        assert_eq!((f.owner, f.mine), (Some(other), false));
        let f = &facts.entities[&TargetRef::Item(found)];
        assert_eq!((f.owner, f.mine), (None, false));
        let f = &facts.entities[&TargetRef::Item(mine_bread)];
        assert_eq!((f.owner, f.mine), (Some(me), true));
        let eat = |item| ActFrame {
            cls: ClassId::new("food.eat").unwrap(),
            lemma: None,
            roles: [(Role::Patient, RoleFill::Entity(TargetRef::Item(item)))].into_iter().collect(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        let quals = |item| {
            let plan = we_acts::decompose(&cat, &eat(item)).unwrap();
            we_acts::quals(&cat, &plan, &facts, &Default::default())
        };
        let stole = quals(theirs);
        assert!(
            stole.iter().any(|o| o.kind == we_contracts::effect::OffenceKind::Stole && o.victim == other),
            "eating another's bread: {stole:?}"
        );
        assert_eq!(quals(mine_bread), Vec::new());
        assert_eq!(quals(found), Vec::new());
    }

    #[test]
    fn a_person_holding_bread_and_a_knife_cuts_the_bread_and_eats_it() {
        use we_contracts::scales::Role;
        let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
        let cut = frame("cut", &[(Role::Patient, bread.clone()), (Role::Instrument, knife)]);
        let r = e.dispatch_free(c, who, &cut);
        assert_eq!((r.verb.as_str(), r.refusal), ("cut", None));
        assert!(r.done, "cut bread with knife: gaps {:?}", e.st.gaps);
        let eat = frame("food.eat", &[(Role::Patient, bread)]);
        let r = e.dispatch_free(c, who, &eat);
        assert!(r.done, "eat the bread: gaps {:?}", e.st.gaps);
    }

    /// The manipulator grade of a person's own species decides what its hands can do (s11 3.4):
    /// cutting is fine work, refused below `FINE_GRIP`; a body that cannot grip has no hands and
    /// still eats with its mouth. With the human card for everybody all of them cut the bread.
    #[test]
    fn the_grip_of_the_species_gates_the_acts_of_its_people() {
        use we_contracts::keys::SpeciesId;
        use we_contracts::scales::{RefuseReason, Role};
        // A planet whose biosphere has three native species, by grip: fine work, grip only, none.
        let model = native_model(&[(77, FINE_GRIP), (78, 0.4), (79, 0.12)]);
        // A person of the species with bread and a knife in the hands, in the world of that planet.
        let world = |id| {
            let mut w = bread_and_knife(70);
            w.0.or.model = Some(Arc::clone(&model));
            w.0.st.people.get_mut(w.2).unwrap().core.species = Some(SpeciesId(id));
            w
        };
        let refused = |e: &Engine<we_core::record::MemStore>| e.st.acts.log.last().unwrap().refusal.as_ref().map(|r| r.reason);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        for (id, grip, hands, fine) in [(77, FINE_GRIP, 2, true), (78, 0.4, 2, false), (79, 0.12, 0, false)] {
            let (mut e, c, who, _, bread, knife) = world(id);
            let facts = e.act_facts(who, &cat);
            let s = &facts.species;
            assert_eq!((s.grip, s.hands, s.fine), (grip, hands, fine), "species {id}");
            assert_eq!(facts.body.free_hands, 0, "both hands are full, or there are none");
            e.dispatch_free(c, who, &frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]));
            let want = (!fine).then_some(RefuseReason::SpeciesCannot);
            assert_eq!(refused(&e), want, "species {id} cuts: gaps {:?}", e.st.gaps);
            if hands == 0 {
                e.dispatch_free(c, who, &frame("food.eat", &[(Role::Patient, bread)]));
                assert_eq!(refused(&e), None, "species {id} eats: gaps {:?}", e.st.gaps);
            }
            // With nothing held the free hands are the hands of the species, not the human two.
            let (mut e, _, who, _, _, _) = world(id);
            empty_hands(&mut e, who);
            assert_eq!(e.act_facts(who, &cat).body.free_hands, hands, "species {id}, empty hands");
        }
        let gaps = |e: &Engine<we_core::record::MemStore>| {
            e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.dispatch.species").count()
        };
        // The template human needs no row in the biosphere; another missing species is a gap.
        for (id, n) in [(HUMAN_ID.0, 0), (99, 1)] {
            let (mut e, _, who, _, _, _) = world(id);
            assert_eq!(e.act_facts(who, &cat).species, we_acts::human_caps());
            assert_eq!(gaps(&e), n, "species {id}");
        }
        // A bare world has no biosphere to read.
        let (mut e, _, who, _, _, _) = world(78);
        e.or.model = None;
        assert_eq!(e.act_facts(who, &cat).species, we_acts::human_caps());
        assert_eq!(gaps(&e), 0);
    }

    /// w1 3.10: a free act of the daily mode keeps him on screen until it ends, as every verb does.
    #[test]
    fn a_free_act_keeps_him_on_screen_until_it_ends() {
        use we_contracts::scales::Role;
        use we_core::time::Span;
        let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
        let now = e.st.now;
        let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
        let r = e.dispatch_free(c, who, &cut);
        assert!(r.done, "cut bread with knife: gaps {:?}", e.st.gaps);
        let seconds = e.st.acts.log.last().expect("the act is logged").seconds;
        assert!(seconds > 0.0);
        let spent = Span::from_seconds_f64(seconds).unwrap();
        assert_eq!(e.st.people.get(who).unwrap().ext.onscreen, Some(now.saturating_add(spent)));
    }

    /// Who went to bed at ten in the evening acts at six in the morning. The daily step at midnight
    /// left his body inside the sleep, and nothing steps it again before the next midnight: judged
    /// by that body, every free act of the day was refused as one of a sleeper (BodyDown).
    #[test]
    fn a_free_act_after_a_night_of_sleep_is_not_refused_as_asleep() {
        use we_contracts::actions::ActionRequest;
        use we_contracts::keys::VerbKey;
        use we_core::time::Span;
        let (mut e, c, who, _, _, _) = bread_and_knife(78);
        let clock = e.st.clock_of(who);
        // He idles until two hours before his local midnight and goes to bed as the menu row does.
        let t = clock.local(e.st.now);
        let idle = (i64::from(t.day_minutes) - 120 - i64::from(t.minute)).rem_euclid(i64::from(t.day_minutes));
        e.wait(c, Span::minutes(idle.max(1))).unwrap();
        assert_eq!(e.run_until_decision(Span::std_days(2)).unwrap().waiting, vec![c]);
        let bed = e.st.now;
        let sleep = ActionRequest::new(ActorId::Person(who), VerbKey::new("sleep").unwrap());
        let mut exec = we_sim::ports::LocalExecutor;
        let (out, _) = we_sim::action::run(&mut e.st, &e.or, &mut exec, &sleep, Some(bed));
        assert!(out.done, "{:?}", out.verdict);
        e.busy(who, i64::from(out.cost.minutes));
        assert_eq!(e.run_until_decision(Span::std_days(1)).unwrap().waiting, vec![c]);
        let now = e.st.now;
        assert_eq!(now, bed.saturating_add(Span::minutes(i64::from(out.cost.minutes))));
        assert!(clock.local(now).day > clock.local(bed).day, "the night crossed midnight");

        e.dispatch_free(c, who, &frame("play_art_faith.relax_muse", &[]));
        let row = e.st.acts.log.last().expect("the act is logged");
        assert_eq!(row.class.as_str(), "play_art_faith.relax_muse");
        assert!(row.refusal.is_none(), "{row:?}");
        let p = e.st.people.get(who).unwrap();
        assert_eq!(p.cursor, now, "the body lived up to the act");
        assert!(!p.body.as_ref().unwrap().asleep());
    }

    /// The acts store lays the traces of an act itself (s11 3.11): the contract of the same act
    /// must not lay them again. The other effects of the contract are still applied.
    #[test]
    fn a_free_act_leaves_each_trace_once() {
        use we_contracts::effect::TraceKind;
        use we_contracts::scales::Role;
        let (mut e, c, who, item, bread, knife) = bread_and_knife(70);
        let me = ActorId::Person(who);
        let place = e.st.whereabouts.place_of(me).unwrap();
        let now = e.st.now;
        let key = we_contracts::keys::TraceKey::from(TraceKind::Shavings);
        let laid = |e: &Engine<we_core::record::MemStore>| -> Vec<we_acts::TraceRec> {
            e.st.acts
                .traces_at(place, now, None)
                .into_iter()
                .map(|(t, _)| t)
                .filter(|t| t.key == key)
                .collect()
        };
        assert!(laid(&e).is_empty(), "no shavings before the act");
        let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
        assert!(e.dispatch_free(c, who, &cut).done, "cut: gaps {:?}", e.st.gaps);
        let got = laid(&e);
        assert_eq!(got.len(), 1, "one cut leaves its shavings once: {got:?}");
        assert_eq!((got[0].kind, got[0].by, got[0].at), (TraceKind::Shavings, me, now));
        assert_eq!(
            e.st.entity_states.get(&TargetRef::Item(item)).map(|k| k.as_str()),
            Some("cut"),
            "the rest of the contract is applied"
        );
    }

    /// REQ-ACTS-2 in the running world: the open state an act leaves is stored and read back by
    /// the next act, and a thing handed over belongs to its new owner.
    #[test]
    fn an_act_leaves_its_open_state_and_the_new_owner() {
        use we_contracts::scales::Role;
        let (mut e, c, who, item, bread, knife) = bread_and_knife(70);
        let id = TargetRef::Item(item);
        let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
        assert!(e.dispatch_free(c, who, &cut).done, "cut: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.entity_states.get(&id).map(|k| k.as_str()), Some("cut"), "gaps {:?}", e.st.gaps);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let seen = e.act_facts(who, &cat).entities[&id].state.clone();
        assert_eq!(seen.as_ref().map(|k| k.as_str()), Some("cut"));
        // The record's own state, when newer, replaces it.
        let now = e.st.now;
        let wet = we_contracts::effect::Effect::ItemState { item, from: None, to: we_contracts::scales::ItemState::Wet };
        e.apply_act_contract(&[wet], false, now, "t.contract");
        let seen = e.act_facts(who, &cat).entities[&id].state.clone();
        assert_eq!(seen.as_ref().map(|k| k.as_str()), Some("wet"));
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(ActorId::Person(other)));
        let give = frame(
            "transfer_possession",
            &[(Role::Patient, bread), (Role::Recipient, EntityRef::Stranger(we_contracts::control::Handle(h)))],
        );
        assert_eq!(e.st.items.get(item).and_then(|i| i.owner), Some(ActorId::Person(who)));
        assert!(e.dispatch_free(c, who, &give).done, "give: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.items.get(item).and_then(|i| i.owner), Some(ActorId::Person(other)));
    }

    /// A new item of `spec` at `at`, owned by `owner`.
    fn put(
        e: &mut Engine<we_core::record::MemStore>,
        kind: we_contracts::scales::ItemKind,
        spec: &str,
        mass_kg: f64,
        at: we_contracts::items::ItemAt,
        owner: Option<ActorId>,
    ) -> we_core::id::ItemId {
        e.st.items.create(
            &mut e.st.ids,
            kind,
            we_contracts::keys::SpecKey::new(spec).unwrap(),
            mass_kg,
            we_contracts::scales::ItemSize::Small,
            at,
            owner,
        )
    }

    #[test]
    fn a_thing_named_by_a_role_off_the_body_has_the_props_of_its_item() {
        // Bread on the ground where the person stands (not carried, so not in act_facts): the
        // role path must give it the catalogue props, or "cut" refuses it as unfit.
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PlaceSlot, Role};
        let (mut e, c, who, _, _, knife) = bread_and_knife(71);
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.place_of(me).unwrap();
        let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: here, pos: None };
        let loaf = put(&mut e, ItemKind::Food, "bread", 0.8, floor, None);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(loaf));
        let cut = frame(
            "cut",
            &[
                (Role::Patient, EntityRef::Thing(we_contracts::control::Handle(h))),
                (Role::Instrument, knife),
            ],
        );
        let r = e.dispatch_free(c, who, &cut);
        assert!(r.done, "cut the bread on the ground: gaps {:?}", e.st.gaps);
        // The next act on the loaf, and the re-check of a long act that names it, find it cut.
        let id = TargetRef::Item(loaf);
        assert_eq!(e.st.entity_states.get(&id).map(|k| k.as_str()), Some("cut"));
        let acts = Arc::clone(&e.acts);
        let roles = [(Role::Patient, RoleFill::Entity(id.clone()))].into_iter().collect();
        let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
        assert_eq!(facts.entities[&id].state.as_ref().map(|k| k.as_str()), Some("cut"));
        let cool = frame("cool", &[(Role::Patient, EntityRef::Thing(we_contracts::control::Handle(h)))]);
        assert!(e.dispatch_free(c, who, &cool).done, "cool: gaps {:?}", e.st.gaps);
        assert_eq!(last_from(&e, &id).as_deref(), Some("cut"));
    }

    /// The state the last logged act found on an entity it changed.
    fn last_from(e: &Engine<we_core::record::MemStore>, id: &TargetRef) -> Option<String> {
        e.st.acts
            .log
            .last()
            .unwrap()
            .effects
            .iter()
            .find_map(|x| match x {
                we_acts::ActEffect::StateChange { entity, from, .. } if entity == id => Some(from.clone()),
                _ => None,
            })
            .expect("the act changed the entity")
            .map(|k| k.as_str().to_string())
    }

    /// The state an act leaves on a person or a place is what the next act finds there.
    #[test]
    fn the_state_of_a_person_and_of_a_place_is_read_by_the_next_act() {
        use we_contracts::control::Handle;
        use we_contracts::scales::Role;
        let (mut e, c, who, _, _, _) = bread_and_knife(74);
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.place_of(me).unwrap();
        let other = ActorId::Person(e.st.people.keys().find(|p| *p != who).unwrap());
        let s = e.sessions.get_mut(&c).unwrap();
        let (h_other, h_here) = (s.handle(HKey::Actor(other)), s.handle(HKey::Place(here)));
        let acts = Arc::clone(&e.acts);
        for (class, target, id, left) in [
            ("groom", EntityRef::Stranger(Handle(h_other)), TargetRef::Actor(other), "groomed"),
            ("cool", EntityRef::Place(Handle(h_here)), TargetRef::Place(here), "cool"),
        ] {
            let act = frame(class, &[(Role::Patient, target)]);
            assert!(e.dispatch_free(c, who, &act).done, "{class}: gaps {:?}", e.st.gaps);
            assert_eq!(last_from(&e, &id), None, "{class}: nothing done to it before");
            let roles = [(Role::Patient, RoleFill::Entity(id.clone()))].into_iter().collect();
            let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
            assert_eq!(facts.entities[&id].state.as_ref().map(|k| k.as_str()), Some(left));
            assert!(e.dispatch_free(c, who, &act).done, "{class} again: gaps {:?}", e.st.gaps);
            assert_eq!(last_from(&e, &id).as_deref(), Some(left));
        }
        // The state brings its props: "dry" needs a wet patient, and a person can be one.
        let id = TargetRef::Actor(other);
        let dry = frame("dry", &[(Role::Patient, EntityRef::Stranger(Handle(h_other)))]);
        assert!(!e.dispatch_free(c, who, &dry).done, "a groomed person is not wet");
        e.st.entity_states.insert(id.clone(), StateKey::new("wet").unwrap());
        assert!(e.dispatch_free(c, who, &dry).done, "dry: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.entity_states.get(&id).map(|k| k.as_str()), Some("dry"));
    }

    /// Putting a wet cloak on moves it to the worn slot: it can still be dried, it stays worn when it
    /// is dry, and it can be taken off into the hand. An open state does not hide the state of the
    /// item record: a lit torch that was struck can still be put out.
    #[test]
    fn an_open_state_keeps_the_props_of_the_records_own_state() {
        use we_contracts::control::Handle;
        use we_contracts::effect::Effect;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, ItemState, PersonSlot, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(75);
        let me = ActorId::Person(who);
        // Empty the hands (bread and knife) for the cloak and the torch.
        let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in held {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, hand.clone(), Some(me));
        let torch = put(&mut e, ItemKind::Light, "torch", 0.5, hand, Some(me));
        e.st.items.get_mut(cloak).unwrap().state = ItemState::Wet;
        e.st.items.get_mut(torch).unwrap().state = ItemState::Lit;
        let s = e.sessions.get_mut(&c).unwrap();
        let (h_cloak, h_torch) = (s.handle(HKey::Item(cloak)), s.handle(HKey::Item(torch)));
        let on = |class: &str, h: u32| frame(class, &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let seen = |e: &mut Engine<we_core::record::MemStore>, item| {
            let f = e.act_facts(who, &cat).entities[&TargetRef::Item(item)].clone();
            let props: Vec<String> = f.props.iter().map(|p| p.as_str().to_string()).collect();
            (f.state.map(|k| k.as_str().to_string()), props)
        };

        assert!(e.dispatch_free(c, who, &on("wear", h_cloak)).done, "wear: gaps {:?}", e.st.gaps);
        let slot = |e: &Engine<we_core::record::MemStore>, slot| {
            e.st.items.get(cloak).unwrap().at == ItemAt::Person { slot, holder: me }
        };
        assert!(slot(&e, PersonSlot::Worn), "{:?}", e.st.items.get(cloak));
        let (state, props) = seen(&mut e, cloak);
        assert_eq!(state.as_deref(), Some("wet"));
        assert!(props.iter().any(|p| p == "worn") && props.iter().any(|p| p == "wet"), "{props:?}");
        assert!(e.dispatch_free(c, who, &on("dry", h_cloak)).done, "dry: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.items.get(cloak).map(|i| i.state), Some(ItemState::Whole));
        let (_, props) = seen(&mut e, cloak);
        assert!(props.iter().any(|p| p == "worn") && !props.iter().any(|p| p == "wet"), "{props:?}");
        assert!(e.dispatch_free(c, who, &on("undress", h_cloak)).done, "undress: gaps {:?}", e.st.gaps);
        assert!(slot(&e, PersonSlot::Hand), "{:?}", e.st.items.get(cloak));
        assert!(!seen(&mut e, cloak).1.iter().any(|p| p == "worn"));

        // Struck: the open state is set directly, a strike rolls dice.
        let struck = Effect::EntityState { entity: TargetRef::Item(torch), from: None, to: StateKey::new("struck").unwrap() };
        let now = e.st.now;
        e.apply_act_contract(&[struck], false, now, "t.contract");
        let (state, props) = seen(&mut e, torch);
        assert_eq!(state.as_deref(), Some("struck"));
        assert!(props.iter().any(|p| p == "burning"), "{props:?}");
        assert!(e.dispatch_free(c, who, &on("extinguish", h_torch)).done, "extinguish: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.items.get(torch).map(|i| i.state), Some(ItemState::Whole));
    }

    /// Worn is where the thing is, not something said of it: what genesis or anybody put in the worn
    /// slot can be taken off, and a worn thing that passes into another's hand is not worn there.
    #[test]
    fn worn_is_the_slot_the_thing_is_in() {
        use we_contracts::control::Handle;
        use we_contracts::effect::Effect;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(77);
        let me = ActorId::Person(who);
        let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in held {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let worn_by = |e: &mut Engine<we_core::record::MemStore>, p: PersonId, item| {
            e.act_facts(p, &cat).entities[&TargetRef::Item(item)].props.iter().any(|k| k.as_str() == "worn")
        };
        let on_me = ItemAt::Person { slot: PersonSlot::Worn, holder: me };
        let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, on_me, Some(me));
        assert!(worn_by(&mut e, who, cloak));
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let theirs = ItemAt::Person { slot: PersonSlot::Hand, holder: ActorId::Person(other) };
        let now = e.st.now;
        e.apply_act_contract(&[Effect::ItemMoved { item: cloak, to: theirs }], false, now, "t.contract");
        assert!(!worn_by(&mut e, other, cloak));

        let on_me = ItemAt::Person { slot: PersonSlot::Worn, holder: me };
        let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, on_me, Some(me));
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
        let undress = frame("undress", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
        assert!(e.dispatch_free(c, who, &undress).done, "undress: gaps {:?}", e.st.gaps);
        assert_eq!(e.st.items.get(cloak).unwrap().at, ItemAt::Person { slot: PersonSlot::Hand, holder: me });
    }

    /// Wearing is having the thing on oneself: a cloak within reach, on the ground or on somebody else,
    /// is taken first, so dressing in it works and takes its time.
    #[test]
    fn dressing_in_a_cloak_in_reach_takes_it_first() {
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(78);
        let me = ActorId::Person(who);
        let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in held {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let other = e.st.people.keys().find(|p| *p != who).map(ActorId::Person).unwrap();
        let here = e.st.whereabouts.place_of(me).unwrap();
        assert!(crate::engine::put(&mut e.st, other, here));
        for from in [
            ItemAt::Place { slot: PlaceSlot::Place, holder: here, pos: None },
            ItemAt::Person { slot: PersonSlot::Hand, holder: other },
            ItemAt::Person { slot: PersonSlot::Worn, holder: other },
        ] {
            let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, from.clone(), Some(me));
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
            let dress = frame("dress", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
            e.st.people.get_mut(who).unwrap().ext.onscreen = None;
            let before = e.st.now;
            assert!(e.dispatch_free(c, who, &dress).done, "{from:?}: gaps {:?}", e.st.gaps);
            assert_eq!(e.st.items.get(cloak).unwrap().at, ItemAt::Person { slot: PersonSlot::Worn, holder: me }, "{from:?}");
            assert!(e.st.people.get(who).unwrap().ext.onscreen.is_some_and(|t| t > before), "{from:?}: no time charged");
            assert!(!e.st.gaps.seen().any(|(code, _)| code.as_str() == "world.dispatch.effects"), "{from:?}: {:?}", e.st.gaps);
        }
    }

    /// A thing is in reach where it is: on somebody at the same place or lying there, and not on one who
    /// went away or lying elsewhere. An act on a thing out of reach is refused.
    #[test]
    fn a_thing_is_in_reach_only_at_the_actors_place() {
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, RefuseReason, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(80);
        let me = ActorId::Person(who);
        let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let other = e.st.people.keys().find(|p| *p != who).map(ActorId::Person).unwrap();
        let here = e.st.whereabouts.place_of(me).unwrap();
        let away = {
            let (g, at) = e.place_of(who).unwrap();
            assert_eq!(at, here);
            let l = g.graph.links.iter().find(|l| l.a == here || l.b == here).unwrap();
            if l.a == here { l.b } else { l.a }
        };
        assert_ne!(away, here);
        let theirs = ItemAt::Person { slot: PersonSlot::Hand, holder: other };
        let lying = |holder| ItemAt::Place { slot: PlaceSlot::Place, holder, pos: None };
        let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, theirs.clone(), Some(me));
        let id = TargetRef::Item(cloak);
        let roles = [(Role::Patient, RoleFill::Entity(id.clone()))].into_iter().collect();
        let acts = Arc::clone(&e.acts);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(cloak));
        let grasp = frame("grasp", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
        for (other_at, at, reach) in [
            (here, theirs.clone(), true),
            (away, theirs, false),
            (away, lying(here), true),
            (here, lying(away), false),
        ] {
            assert!(crate::engine::put(&mut e.st, other, other_at));
            e.st.items.get_mut(cloak).unwrap().at = at.clone();
            let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
            assert_eq!(facts.entities[&id].reach, reach, "{at:?}");
            assert_eq!(e.dispatch_free(c, who, &grasp).done, reach, "{at:?}: gaps {:?}", e.st.gaps);
            let taken = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
            assert_eq!(e.st.items.get(cloak).unwrap().at, if reach { taken } else { at });
            let refused = e.st.acts.log.last().unwrap().refusal.as_ref().map(|r| r.reason);
            assert_eq!(refused, (!reach).then_some(RefuseReason::ThingNoReach));
        }
    }

    /// `fetch` goes to the source and takes the thing there (s11 3.2): the step that takes it is judged
    /// from the place the step before it led to. An act that does not go there does not reach the thing.
    #[test]
    fn fetch_takes_the_thing_at_the_place_it_goes_to() {
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, PlaceSlot, RefuseReason, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(80);
        let me = ActorId::Person(who);
        let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let (away, here) = {
            let (g, at) = e.place_of(who).unwrap();
            let l = g.graph.links.iter().find(|l| l.a == at || l.b == at).unwrap();
            (if l.a == at { l.b } else { l.a }, at)
        };
        assert_ne!(away, here);
        let there = ItemAt::Place { slot: PlaceSlot::Place, holder: away, pos: None };
        let loaf = put(&mut e, ItemKind::Food, "bread", 0.5, there.clone(), None);
        let s = e.sessions.get_mut(&c).unwrap();
        let patient = (Role::Patient, EntityRef::Thing(Handle(s.handle(HKey::Item(loaf)))));
        let from_here = (Role::Source, EntityRef::Place(Handle(s.handle(HKey::Place(here)))));
        let from_there = (Role::Source, EntityRef::Place(Handle(s.handle(HKey::Place(away)))));
        for act in [frame("grasp", &[patient.clone()]), frame("fetch", &[patient.clone(), from_here])] {
            assert!(!e.dispatch_free(c, who, &act).done, "{act:?}");
            let refused = e.st.acts.log.last().unwrap().refusal.as_ref().map(|r| r.reason);
            assert_eq!(refused, Some(RefuseReason::ThingNoReach), "{act:?}");
            assert_eq!(e.st.items.get(loaf).unwrap().at, there);
            assert_eq!(e.st.whereabouts.place_of(me), Some(here));
        }
        // Neither the going nor the taking is rolled.
        let r = e.dispatch_free(c, who, &frame("fetch", &[patient, from_there]));
        assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
        assert_eq!(e.st.whereabouts.place_of(me), Some(away), "gaps {:?}", e.st.gaps);
        assert_eq!(e.st.items.get(loaf).unwrap().at, ItemAt::Person { slot: PersonSlot::Hand, holder: me });
    }

    /// P2: a load he can lift is carried without a roll, a heavier one is refused with that reason and stays.
    #[test]
    fn a_load_beyond_his_strength_is_refused_and_a_lighter_one_carried() {
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PlaceSlot, RefuseReason, Role};
        for (class, share, done) in [("bring", 0.9, true), ("bring", 1.1, false), ("fetch", 0.9, true), ("fetch", 1.1, false)] {
            let (mut e, c, who, _, _, _) = bread_and_knife(80);
            empty_hands(&mut e, who);
            let me = ActorId::Person(who);
            let acts = Arc::clone(&e.acts);
            let kg = share * e.act_facts(who, &acts.catalog).body.lift_kg.unwrap();
            let (g, here) = e.place_of(who).unwrap();
            let away = g.neighbours(here)[0].0;
            let (lies, role) = if class == "bring" { (here, Role::Destination) } else { (away, Role::Source) };
            let at = ItemAt::Place { slot: PlaceSlot::Place, holder: lies, pos: None };
            let sack = put(&mut e, ItemKind::Food, "bread", kg, at.clone(), None);
            let s = e.sessions.get_mut(&c).unwrap();
            let patient = (Role::Patient, EntityRef::Thing(Handle(s.handle(HKey::Item(sack)))));
            let place = (role, EntityRef::Place(Handle(s.handle(HKey::Place(away)))));
            let r = e.dispatch_free(c, who, &frame(class, &[patient, place]));
            let why = (!done).then_some(RefuseReason::BodyWeak);
            assert_eq!((r.done, r.refusal), (done, why), "{class} {kg} kg: {r:?} gaps {:?}", e.st.gaps);
            assert_eq!(e.st.items.get(sack).unwrap().at == at, !done, "{class} {kg} kg");
            if !done {
                assert_eq!(e.st.whereabouts.place_of(me), Some(here), "{class} {kg} kg");
            }
        }
    }

    /// An item the gear sync drops leaves the registry without an act; its food state goes at the next
    /// day boundary, and the state of food that is still there stays.
    #[test]
    fn food_states_of_things_that_are_gone_end_with_the_day() {
        use we_acts_material::food::new_state;
        let (mut e, _, who, bread, _, _) = bread_and_knife(79);
        let hand = e.st.items.get(bread).unwrap().at.clone();
        let gone = put(&mut e, we_contracts::scales::ItemKind::Food, "meat", 0.5, hand, Some(ActorId::Person(who)));
        for (id, food) in [(bread, "bread"), (gone, "meat")] {
            e.acts_ext.food.insert(id, new_state(food, &[], 0.3));
        }
        e.st.items.remove(gone);
        let at = e.st.now;
        e.acts_day(at, 1, 0);
        assert_eq!(e.acts_ext.food.keys().copied().collect::<Vec<_>>(), [bread]);
    }

    /// What `attach` left can be detached, also when the thing was cut since, and a loose thing cannot
    /// (`state:attached` of the prop table).
    #[test]
    fn an_attached_rope_can_be_detached() {
        use we_contracts::control::Handle;
        use we_contracts::effect::Effect;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, RefuseReason, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(76);
        let me = ActorId::Person(who);
        let bag = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        let held: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in held {
            e.st.items.get_mut(id).unwrap().at = bag.clone();
        }
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let ruling = |e: &mut Engine<we_core::record::MemStore>, item| {
            let af = ActFrame {
                cls: ClassId::new("detach").unwrap(),
                lemma: None,
                roles: [(Role::Patient, RoleFill::Entity(TargetRef::Item(item)))].into_iter().collect(),
                unbound: Vec::new(),
                source: we_contracts::scales::FrameSource::Free,
            };
            let facts = e.act_facts(who, &cat);
            we_acts::judge(&cat, &we_acts::decompose(&cat, &af).unwrap(), &facts)
        };
        // The roll may fail, and a bad failure spoils the rope: each try is on a new one.
        for _ in 0..40 {
            let rope = put(&mut e, ItemKind::Rope, "rope", 0.5, bag.clone(), Some(me));
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(rope));
            let detach = frame("detach", &[(Role::Patient, EntityRef::Thing(Handle(h)))]);
            assert_eq!(ruling(&mut e, rope).reason, Some(RefuseReason::ThingUnfit), "a loose rope");
            assert!(!e.dispatch_free(c, who, &detach).done, "a loose rope");
            let to = |key: &str| Effect::EntityState { entity: TargetRef::Item(rope), from: None, to: StateKey::new(key).unwrap() };
            let now = e.st.now;
            e.apply_act_contract(&[to("attached"), to("cut")], false, now, "t.contract");
            assert!(e.st.attached.contains(&rope), "gaps {:?}", e.st.gaps);
            assert!(ruling(&mut e, rope).ok, "an attached rope: gaps {:?}", e.st.gaps);
            if e.dispatch_free(c, who, &detach).done {
                assert!(!e.st.attached.contains(&rope), "gaps {:?}", e.st.gaps);
                assert_eq!(e.st.entity_states.get(&TargetRef::Item(rope)).map(|k| k.as_str()), Some("cut"));
                assert_eq!(ruling(&mut e, rope).reason, Some(RefuseReason::ThingUnfit), "loose again");
                return;
            }
        }
        panic!("no detach succeeded: log {:?}", e.st.acts.log.last());
    }

    #[test]
    fn mixing_held_flour_in_a_pot_makes_a_mixture_item_with_mass() {
        // lower() makes an Effect::ItemMade only when the sources have a mass > 0 (s11 3.8):
        // the item records give it.
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot, Role};
        let (mut e, c, who, _, _, _) = bread_and_knife(72);
        let me = ActorId::Person(who);
        // Empty the hands (bread and knife) for the flour and the pot.
        let in_hand: Vec<_> = e
            .st
            .items
            .on(me)
            .iter()
            .filter(|it| matches!(it.at, ItemAt::Person { slot: PersonSlot::Hand, .. }))
            .map(|it| it.id)
            .collect();
        for id in in_hand {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let flour = put(&mut e, ItemKind::Food, "flour", 0.4, hand.clone(), Some(me));
        let pot = put(&mut e, ItemKind::Misc, "pot", 1.2, hand, Some(me));
        let s = e.sessions.get_mut(&c).unwrap();
        let (hf, hp) = (s.handle(HKey::Item(flour)), s.handle(HKey::Item(pot)));
        let mix = frame(
            "mix",
            &[
                (Role::Material, EntityRef::Thing(we_contracts::control::Handle(hf))),
                (Role::Destination, EntityRef::Thing(we_contracts::control::Handle(hp))),
            ],
        );
        let r = e.dispatch_free(c, who, &mix);
        assert!(r.done, "mix flour in the pot: gaps {:?}", e.st.gaps);
        let made: Vec<f64> = e
            .st
            .items
            .iter()
            .filter(|it| it.spec.as_str() == "mixture")
            .map(|it| it.mass_kg)
            .collect();
        assert_eq!(made.len(), 1, "one mixture made: gaps {:?}", e.st.gaps);
        assert!(made[0] > 0.0, "mixture mass {made:?}");
    }

    /// The land store of the world (decoded from `ActsStore.family_state`), None while empty.
    fn land_of(e: &Engine<we_core::record::MemStore>) -> Option<we_acts_material::land::LandStore> {
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        e.st.acts.family_state.get(&id).map(|v| serde_json::from_value(v.get().clone()).unwrap())
    }

    /// A world whose head person stands on the field of his site with only a spade in hand, his
    /// controller, the person and the field.
    fn on_field(seed: u64) -> (Engine<we_core::record::MemStore>, ControllerId, PersonId, PlaceId) {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot};
        let (mut e, c, who, _, _, _) = bread_and_knife(seed);
        let me = ActorId::Person(who);
        for it in e.st.items.on(me).iter().map(|it| it.id).collect::<Vec<_>>() {
            if let Some(it) = e.st.items.get_mut(it) {
                it.at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
            }
        }
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        put(&mut e, ItemKind::Tool, "spade", 2.0, hand, Some(me));
        let site = e.st.people.get(who).unwrap().core.site;
        let field = e.graphs[&site].keys["field"];
        assert!(crate::engine::put(&mut e.st, me, field));
        (e, c, who, field)
    }

    /// The world of `on_field` after he plowed the field (a free act staged on the land family), the
    /// controller detached. A bad roll is tried again. Returns the engine and the field.
    fn plowed(seed: u64) -> (Engine<we_core::record::MemStore>, PlaceId) {
        let (mut e, c, who, field) = on_field(seed);
        let done = (0..20).any(|_| e.dispatch_free(c, who, &frame("land.plow", &[])).done);
        assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        assert!(!held_gap(&e), "{:?}", e.st.gaps);
        e.detach(c).unwrap();
        (e, field)
    }

    /// DECISIONS 43: a step of field work leaves the tool in the hand, so the next step goes on with it.
    #[test]
    fn a_second_plow_step_goes_on_with_the_spade_in_the_hand() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PersonSlot;
        let (mut e, c, who, field) = on_field(81);
        let plot = TargetRef::Place(field);
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: ActorId::Person(who) };
        let spade = e.st.items.iter().find(|it| it.spec.as_str() == "spade" && it.at == hand).unwrap().id;
        let done = (0..20).any(|_| e.dispatch_free(c, who, &frame("land.plow", &[])).done);
        assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        let first = land_of(&e).unwrap().plots[&plot].tilled;
        assert!(first > 0.0);
        assert_eq!(e.st.items.get(spade).unwrap().at, hand);
        // The work goes on with the roll it began with, so this step cannot fail.
        let degree = e.st.acts.log.last().unwrap().degree;
        assert!(e.dispatch_free(c, who, &frame("land.plow", &[])).done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        assert_eq!(e.st.acts.log.last().unwrap().degree, degree);
        assert!(land_of(&e).unwrap().plots[&plot].tilled > first);
        assert_eq!(e.st.items.get(spade).unwrap().at, hand);
    }

    /// The same for the seed: what is not sown yet stays in the hand of the sower.
    #[test]
    fn the_seed_that_is_left_stays_in_the_hand() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemKind, PersonSlot};
        let (mut e, c, who, field) = on_field(83);
        let me = ActorId::Person(who);
        let plot = TargetRef::Place(field);
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        for id in e.st.items.on(me).iter().map(|it| it.id).collect::<Vec<_>>() {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let seed = put(&mut e, ItemKind::Misc, "wheat", 50.0, hand.clone(), Some(me));
        let mut land = we_acts_material::land::LandStore::default();
        land.plot(&plot).tilled = 1.0;
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        e.st.acts.family_state.insert(id, SimpleValue::of(&land).unwrap());
        let done = (0..20).any(|_| {
            e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
            // A bad roll wastes seed.
            e.st.items.get_mut(seed).unwrap().mass_kg = 50.0;
            e.dispatch_free(c, who, &frame("land.sow", &[])).done
        });
        assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        let sown = land_of(&e).unwrap().plots[&plot].clone();
        assert!(sown.sown > 0.0 && sown.crop.as_deref() == Some("wheat"), "{sown:?}");
        let left = e.st.items.get(seed).unwrap();
        assert!(left.at == hand && left.mass_kg < 50.0, "{left:?}");
    }

    /// The summary of the acts names the day they were done on, also when a long skip follows them: nobody
    /// acts during the skip, so its one day boundary closes the day it began on.
    #[test]
    fn a_long_skip_closes_the_acts_of_the_day_it_began_on() {
        use we_contracts::scales::Role;
        const DAYS: i64 = 40;
        let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
        let day = |e: &Engine<we_core::record::MemStore>| e.now().minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
        let began = day(&e);
        e.dispatch_free(c, who, &frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]));
        assert_eq!(e.st.acts.log.len(), 1);
        assert!(DAYS > e.cfg.skip_threshold_days, "a long skip");
        e.advance(we_core::time::Span::std_days(DAYS)).unwrap();
        assert_eq!(day(&e), began + DAYS);
        let days: Vec<(i64, u64)> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| if let WorldEvent::ActsDay { day, acts, .. } = w { Some((day, acts)) } else { None })
            .collect();
        assert_eq!(days, [(began, 1)]);
        assert!(e.st.acts.log.is_empty());
    }

    /// The first act on the land dates its store, and a long skip ticks every day since: the ground that was
    /// plowed reverts for each of them, and the store is at today when the skip ends.
    #[test]
    fn a_long_skip_after_the_plowing_ticks_every_day() {
        const DAYS: i64 = 100;
        let (mut e, field) = plowed(81);
        let plot = TargetRef::Place(field);
        let today = |e: &Engine<we_core::record::MemStore>| e.now().minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
        let mut land = land_of(&e).unwrap();
        assert_eq!(land.last_day, Some(today(&e)), "dated by the act");
        land.plots.get_mut(&plot).unwrap().tilled = 0.9;
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        e.st.acts.family_state.insert(id, SimpleValue::of(&land).unwrap());
        assert!(DAYS > e.cfg.skip_threshold_days, "a long skip");
        e.advance(we_core::time::Span::std_days(DAYS)).unwrap();
        let after = land_of(&e).unwrap();
        assert_eq!(after.last_day, Some(today(&e)));
        let want = 0.9 - DAYS as f64 * we_acts_material::land::data().crops.soil.revert_per_day;
        assert!((after.plots[&plot].tilled - want).abs() < 1e-9, "{} for {want}", after.plots[&plot].tilled);
    }

    /// The details of the distinct gaps of a code.
    fn details(e: &Engine<we_core::record::MemStore>, code: &str) -> Vec<String> {
        e.st.gaps.seen().filter(|(c, _)| c.as_str() == code).map(|(_, s)| s.unwrap_or("").to_string()).collect()
    }

    /// REQ-ACTS-MAT-3, spec-acts ACTS-10 and ACTS-1: plowing is staged on the land family and
    /// writes its land store, which is the family state of the world state, not of the cached
    /// adapter: it survives a save and reopen, the day upkeep ticks it (its plot changes and its
    /// last day moves), and the reopened world goes on exactly as the one that was not reopened.
    #[test]
    fn a_plowed_field_is_saved_with_the_world_and_ticks_every_day() {
        let (mut kept, field) = plowed(81);
        let plot = TargetRef::Place(field);
        let land = land_of(&kept).expect("plowing fills the land store");
        let tilled = land.plots[&plot].clone();
        assert!(tilled.tilled > 0.0, "{tilled:?}");
        assert!(kept.acts.registry.material.iter().all(MaterialFamily::land_is_empty), "the adapter keeps nothing");
        assert_eq!(kept.acts.held_state(&kept.st.acts), Vec::<String>::new());
        // Save and reopen a second, identical world.
        let (mut other, _) = plowed(81);
        assert_eq!(land_of(&other), Some(land.clone()));
        other.close().unwrap();
        let mut reopened = Engine::open(other.into_store(), None).unwrap();
        assert_eq!(land_of(&reopened), Some(land.clone()), "the land store is in the save");
        let start = kept.now();
        for e in [&mut kept, &mut reopened] {
            let target = start.saturating_add(we_core::time::Span::std_days(2));
            while e.now() < target {
                let before = e.now();
                e.run_until_decision(target.since(before)).unwrap();
                assert!(e.now() > before, "the world stands still: {:?}", e.st.gaps);
            }
            assert!(!held_gap(e), "{:?}", e.st.gaps);
            for code in ["world.acts.daily", "world.acts.family_state"] {
                assert!(details(e, code).is_empty(), "{:?}", e.st.gaps);
            }
        }
        let after = land_of(&kept).unwrap();
        let day = |at: Instant| at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
        assert_eq!(after.last_day, Some(day(kept.now())), "ticked up to today");
        assert!(land.last_day.is_none_or(|d| d < day(kept.now())));
        assert_ne!(after.plots[&plot], tilled, "the plot changed over the days");
        assert!(after.plots[&plot].tilled < tilled.tilled, "an unsown tilled plot reverts");
        assert_eq!(land_of(&reopened), Some(after));
        assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
    }

    /// A plot whose weather the world does not know is not ticked on made-up weather and does not hold up
    /// the others; with no weather at all the land store stays at its last day. The miss is a gap that
    /// names the place.
    #[test]
    fn a_day_upkeep_without_weather_leaves_the_land_store_and_records_a_gap() {
        let (mut e, field) = plowed(82);
        let before = land_of(&e).unwrap();
        // A place of no site has no weather.
        let stray = PlaceId(u64::MAX);
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let mut land = before.clone();
        land.plots.insert(TargetRef::Place(stray), land.plots[&TargetRef::Place(field)].clone());
        e.st.acts.family_state.insert(id, SimpleValue::of(&land).unwrap());
        let at = e.now();
        let day = at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES) + 1;
        let known = e.or.weather.take();
        e.acts_day(at, day, day - 1);
        assert_eq!(land_of(&e), Some(land.clone()), "nothing ticked");
        let misses = details(&e, "world.acts.daily");
        assert!(misses.len() == 1 && misses[0].contains(&format!("{:?}", TargetRef::Place(field))), "{misses:?}");

        e.or.weather = known;
        e.acts_day(at, day + 1, day);
        let after = land_of(&e).unwrap();
        assert_eq!(after.last_day, Some(day + 1));
        let [near, far] = [field, stray].map(TargetRef::Place);
        assert_eq!(after.plots[&far], land.plots[&far], "no made-up weather");
        assert!(after.plots[&near].tilled < land.plots[&near].tilled, "the field of the site ticks");
        let want = format!("day {}: weather unknown at {far:?}", day + 1);
        assert!(details(&e, "world.acts.daily").contains(&want), "{:?}", e.st.gaps);
        assert!(!held_gap(&e));
    }

    /// Every place a site has is either an open one, whose site is found without the place graph, or
    /// under a roof. The workplace of a farmer is an open one.
    #[test]
    fn the_open_places_of_a_site_are_found_from_the_saved_state() {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 12;
        let store = we_core::record::MemStore::new();
        let mut e = Engine::genesis(we_core::id::WorldSeed(9), &spec, crate::config::EngineConfig::bare(), store).unwrap();
        let site = crate::genesis::BARE_SITE;
        let mut job = e.st.people.iter().find_map(|(_, p)| p.econ.job.clone()).expect("somebody has a job");
        (job.occupation, job.place) = ("farmer".into(), None);
        let farmer = job.person;
        e.st.people.get_mut(farmer).unwrap().econ.job = Some(job);
        let g = crate::places::site_graph(&e.st, site, true);
        for (key, id) in &g.keys {
            assert_eq!(open_site(&e.st, *id), (!g.indoors(*id)).then_some(site), "{key}");
        }
        for key in ["street", "market", "water", "field"] {
            assert!(g.keys.contains_key(key), "{key}");
        }
        let work = g.keys.get("work.farmer").expect("the farmer has a workplace");
        assert!(!g.indoors(*work));
        assert_eq!(open_site(&e.st, PlaceId(u64::MAX)), None);
    }

    /// The last resident of a site leaves it: its plot has weather as before, and it does not hold up
    /// the plot at the site he went to.
    #[test]
    fn the_plots_of_a_site_nobody_lives_at_tick_with_the_others() {
        let (mut e, field) = plowed(86);
        let site = crate::genesis::BARE_SITE;
        let other = SiteId { nth: site.nth + 1, ..site };
        let (lat, lon) = e.st.sites.get(site).map(|s| (s.lat, s.lon)).unwrap();
        e.st.add_site(we_sim::state::SiteState::new(other, lat, lon, e.st.now));
        for p in e.st.people.keys().collect::<Vec<_>>() {
            e.st.people.get_mut(p).unwrap().core.site = other;
        }
        e.refresh_places();
        assert_eq!(e.graphs.keys().copied().collect::<Vec<_>>(), [other]);
        let plots = [TargetRef::Place(field), TargetRef::Place(e.graphs[&other].keys["field"])];
        let mut land = land_of(&e).unwrap();
        land.plots.insert(plots[1].clone(), land.plots[&plots[0]].clone());
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        e.st.acts.family_state.insert(id, SimpleValue::of(&land).unwrap());
        let at = e.now();
        let day = at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES) + 1;
        e.acts_day(at, day, day - 1);
        assert!(details(&e, "world.acts.daily").is_empty(), "{:?}", e.st.gaps);
        let after = land_of(&e).unwrap();
        assert_eq!(after.last_day, Some(day));
        for p in &plots {
            assert_ne!(after.plots[p], land.plots[p], "{p:?} did not tick");
        }
    }

    /// The last residents of a site die during the day. The place graph of the site is gone from midnight on, and
    /// the field still ticks, the same in the running world and in a reopened one.
    #[test]
    fn a_field_whose_last_residents_died_ticks_the_same_after_a_reopen() {
        let emptied = || {
            let (mut e, field) = plowed(87);
            let all: Vec<(PersonId, String)> = e.st.people.keys().map(|p| (p, "t".to_string())).collect();
            let now = e.st.now;
            we_sim::life::apply_deaths(&mut e.st, &all, now);
            (e, field)
        };
        let ((mut kept, field), (mut other, _)) = (emptied(), emptied());
        let plot = TargetRef::Place(field);
        let tilled = land_of(&kept).unwrap().plots[&plot].clone();
        other.close().unwrap();
        let mut reopened = Engine::open(other.into_store(), None).unwrap();
        assert!(!kept.graphs.is_empty() && reopened.graphs == kept.graphs, "both have the graph until midnight");
        for e in [&mut kept, &mut reopened] {
            e.advance(we_core::time::Span::std_days(1)).unwrap();
            assert!(e.graphs.is_empty(), "nobody lives there any more");
            assert!(details(e, "world.acts.daily").is_empty(), "{:?}", e.st.gaps);
        }
        let after = land_of(&kept).unwrap();
        assert_eq!(after.last_day, Some(kept.now().minute().0.div_euclid(we_core::time::STD_DAY_MINUTES)));
        assert_ne!(after.plots[&plot], tilled, "the plot changed over the night");
        assert_eq!(land_of(&reopened), Some(after));
        assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
    }

    /// A stored land state that does not decode takes no act: the act has one family state gap and one
    /// staging gap under its own name, the stored value stays as it was, and nothing is left in the
    /// adapters for the next act.
    #[test]
    fn a_land_state_that_does_not_decode_is_a_gap_of_its_act_and_stays_stored() {
        let (mut e, c, who, _) = on_field(83);
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let raw = SimpleValue::new(serde_json::json!({"plots": 7})).unwrap();
        e.st.acts.family_state.insert(id.clone(), raw.clone());
        e.dispatch_free(c, who, &frame("land.plow", &[]));
        let faults = details(&e, "world.acts.family_state");
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].starts_with("land.plow: ") && faults[0].contains("does not decode"), "{faults:?}");
        let stage = details(&e, "world.acts.stage");
        assert_eq!(stage.len(), 1, "{stage:?}");
        assert!(details(&e, "world.acts.typed").is_empty(), "the world has the facts: {:?}", e.st.gaps);
        assert_eq!(e.st.acts.family_state.get(&id), Some(&raw), "the stored value is not touched");
        assert!(!held_gap(&e), "{:?}", e.st.gaps);
        assert_eq!(e.acts.state_faults(), Vec::<String>::new());
        assert_eq!(e.acts.held_state(&e.st.acts), Vec::<String>::new());
        // With a sound state the next act has no gap of either kind.
        e.st.acts.family_state.remove(&id);
        e.dispatch_free(c, who, &frame("land.weed", &[]));
        assert_eq!(details(&e, "world.acts.family_state"), faults);
        assert_eq!(details(&e, "world.acts.stage"), stage);
    }

    /// A family state that does not encode is the fault of the call that left it, once: the check of
    /// what the adapters hold reads the state again and must not leave the fault to the next call.
    #[test]
    fn a_family_state_fault_is_recorded_once_under_its_own_act() {
        let (mut e, _, _, _, _, _) = bread_and_knife(70);
        let acts = Arc::clone(&e.acts);
        let land = acts.registry.material_of(&FamilyId::new(we_acts_material::common::LAND).unwrap()).unwrap();
        land.with_land(|l| l.plot(&TargetRef::Place(PlaceId(1))).tilled = f64::NAN);
        e.settle_adapters(&acts, "first");
        e.settle_adapters(&acts, "second");
        let faults = details(&e, "world.acts.family_state");
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].starts_with("first: "), "{faults:?}");
        assert!(land.land_is_empty());
    }

    /// The facts of a free act are those of now: a fire an act lit at the place three days ago has
    /// burnt out by the time of the act, though no day upkeep ran since.
    #[test]
    fn a_free_act_finds_the_fires_burnt_down_to_now() {
        let (mut e, c, who, field) = on_field(84);
        let source = we_links::fire::acts::new_source(we_environ::fire::sources::SourceKind::Campfire, 5.0, 15.0, true);
        e.acts_ext.elements.fires.insert(field, ActFire { source, smoulder: false, by: ActorId::Person(who) });
        let lit = e.st.now.minute().0;
        e.acts_ext.elements.burnt_to = Some(lit);
        e.dispatch_free(c, who, &frame("land.weed", &[]));
        assert!(e.acts_ext.elements.fires[&field].burning(), "no time has passed");
        e.st.now = Instant::at_minute(lit + 3 * we_core::time::STD_DAY_MINUTES);
        e.dispatch_free(c, who, &frame("land.weed", &[]));
        assert!(e.acts_ext.elements.is_empty(), "{:?}", e.acts_ext.elements);
    }

    #[test]
    fn registry_holds_twelve_families_in_order() {
        let reg = FamilyRegistry::standard().unwrap();
        let ids: Vec<String> = reg.ids().unwrap().iter().map(family_key).collect();
        assert_eq!(ids.len(), 12, "{ids:?}");
        let ranks: Vec<usize> = ids.iter().map(|i| priority(i)).collect();
        let mut sorted = ranks.clone();
        sorted.sort();
        assert_eq!(ranks, sorted);
        assert_eq!(priority("violence"), 0);
        assert_eq!(priority("trades"), 11);
        assert_eq!(priority("nope"), 12);
    }

    /// One registry per engine (spec-acts ACTS-10): typed facts staged on a family of the
    /// engine's registry before a free act are what that act's family hooks read. A staged
    /// refusal refuses an act the table path allows, and a staged success is consumed by the
    /// act's outcome. With a registry rebuilt for every act the act never saw the staging: it
    /// was done by the table path and the staging stayed behind.
    #[test]
    fn a_free_act_reads_the_family_state_of_the_engine_registry() {
        use crate::control::ControlMode;
        use we_acts_material::body_care::{BcFacts, BcFrame};
        use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame};
        use we_acts_material::Typed;
        use we_contracts::control::{Choice, Intent};
        use we_core::id::WorldSeed;
        // One free act of the head person of a fresh world; `typed` is staged on the engine's
        // family of the class first. Whether the act was done and whether the staging is left.
        let run = |class: &str, typed: Option<&dyn Fn(ActorId) -> Typed>| {
            let cls = ClassId::new(class).unwrap();
            let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
            spec.persons = 3;
            let mut e = Engine::genesis(
                WorldSeed(50),
                &spec,
                crate::config::EngineConfig::bare(),
                we_core::record::MemStore::new(),
            )
            .unwrap();
            let who = e.info().head.unwrap();
            let me = ActorId::Person(who);
            let c = e.attach(who, ControlMode::External).unwrap();
            let acts = Arc::clone(&e.acts);
            let key = class.split('.').next().unwrap();
            let fam = acts
                .registry
                .material
                .iter()
                .find(|m| family_key(&m.id()) == key)
                .unwrap();
            if let Some(t) = typed {
                fam.stage(&cls, t(me)).unwrap();
                assert!(fam.staged(&cls, me).is_some());
            }
            let intent = Intent {
                choice: Choice::Free(Frame {
                    class: cls.clone(),
                    roles: Default::default(),
                    amount: None,
                }),
                ..Intent::wait()
            };
            e.submit(c, intent).unwrap();
            // The engine still holds the registry the staging was put on.
            assert!(Arc::ptr_eq(&acts, &e.acts));
            let done: Vec<bool> = e
                .god()
                .events_of::<WorldEvent>()
                .unwrap()
                .iter()
                .filter_map(|w| match w {
                    WorldEvent::FamilyAct { done, .. } => Some(*done),
                    _ => None,
                })
                .collect();
            assert_eq!(done.len(), 1, "{class}: {done:?}");
            // What the adapters keep past the act is state a save would lose: the dispatcher
            // records it as a gap.
            let held = e.acts.held_state(&e.st.acts);
            assert_eq!(held_gap(&e), !held.is_empty(), "{class}: {held:?}");
            (done[0], fam.staged(&cls, me).is_some(), held)
        };
        // Cooking with nothing to cook: the food engine refuses what the table path allows.
        let nothing = |me: ActorId| Typed::Food {
            frame: FoodFrame::new("cook"),
            facts: FoodFacts::new(FoodActor::human(me)),
        };
        assert!(we_acts_material::judge_typed(&nothing(ActorId::Person(PersonId(1))), None).is_err());
        // The world stages its own typed facts on the engine's registry (spec-acts ACTS-1): a
        // cook with nothing to cook is refused by the food engine, which only a staging read
        // from that registry can do (the class table alone allows it), and nothing is left.
        assert_eq!(
            run("food.cook", None),
            (false, false, vec![]),
            "the act did not read the world's staging"
        );
        assert!(!run("food.cook", Some(&nothing)).0, "the act did not read the staging");
        // Sitting down staged: done, the outcome consumed the staging and the world drained
        // the residue of its typed outcome (settle_act), so the adapters keep nothing.
        let sit = |me: ActorId| Typed::BodyCare {
            frame: BcFrame::new("sit_down"),
            facts: BcFacts::new(me),
        };
        assert_eq!(
            run("body_care.sit_down", Some(&sit)),
            (true, false, vec![]),
            "the staging was not consumed"
        );
    }

    /// Whether the engine recorded the `world.dispatch.held_state` gap.
    fn held_gap<S: EventStore>(e: &Engine<S>) -> bool {
        e.st.gaps.seen().any(|(c, _)| c.as_str() == "world.dispatch.held_state")
    }

    /// The registry cache is sound (spec-acts ACTS-10) only while no adapter keeps state past an
    /// act, since the snapshot does not hold it. Every free class of the catalogue, done once by
    /// the same person of one world, leaves the engine's adapters empty and records no
    /// `world.dispatch.held_state` gap.
    #[test]
    fn free_acts_leave_no_state_in_the_cached_adapters() {
        use crate::control::ControlMode;
        use we_contracts::control::{Choice, Intent};
        use we_core::id::WorldSeed;
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let mut e = Engine::genesis(
            WorldSeed(51),
            &spec,
            crate::config::EngineConfig::bare(),
            we_core::record::MemStore::new(),
        )
        .unwrap();
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let classes = e.acts.classes.clone();
        assert!(classes.len() > 100, "{} free classes", classes.len());
        let mut acts = 0usize;
        for cls in classes {
            let intent = Intent {
                choice: Choice::Free(Frame {
                    class: cls.clone(),
                    roles: Default::default(),
                    amount: None,
                }),
                ..Intent::wait()
            };
            if e.submit(c, intent).is_err() {
                break; // the person can no longer act (dead or gone): what ran so far counts
            }
            acts += 1;
            assert_eq!(e.acts.held_state(&e.st.acts), Vec::<String>::new(), "after {cls:?}");
        }
        assert!(acts > 100, "only {acts} free acts ran");
        assert!(!held_gap(&e));
    }

    #[test]
    fn every_class_routes_to_one_family() {
        let reg = FamilyRegistry::standard().unwrap();
        let cat = reg.catalog().unwrap();
        let mut n = 0;
        for c in cat.classes() {
            assert_eq!(reg.route(&cat, &c.id), Some(c.family.clone()));
            n += 1;
        }
        assert!(n > 12, "catalogue has {n} classes");
    }
}

/// The break-offs of a long act that need the engine's inner state to set up (s11 3.10, w3
/// 3.12 step 4, 3.14): an actor who can no longer act, one who dies, one who leaves by schedule;
/// and the settling of what an act made.
#[cfg(test)]
mod long_act_tests {
    use super::*;
    use crate::control::ControlMode;
    use crate::events::LeftReason;
    use we_contracts::control::{Choice, Intent};
    use we_contracts::effect::{Effect, ThingSpec, TraceKind};
    use we_contracts::keys::{SceneKey, SpecKey, TraceKey};
    use we_contracts::scales::{CastTier, Channel, ItemKind, Role, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::id::{SceneId, WorldSeed};
    use we_core::record::MemStore;

    /// A daily scene of two controlled persons with a step of `step_s` seconds, both waiting
    /// for their first move.
    fn scene_of(
        seed: u64,
        step_s: i64,
    ) -> (Engine<MemStore>, [ControllerId; 2], [PersonId; 2], SceneId) {
        let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        s.persons = 4;
        let mut e = Engine::genesis(
            WorldSeed(seed),
            &s,
            crate::config::EngineConfig::bare(),
            MemStore::new(),
        )
        .unwrap();
        let p: Vec<PersonId> = e
            .st
            .people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .collect();
        let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
        crate::engine::put(&mut e.st, ActorId::Person(p[1]), place);
        let role = |p: PersonId| CastRole {
            actor: ActorId::Person(p),
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        };
        let c0 = e.attach(p[0], ControlMode::External).unwrap();
        let c1 = e.attach(p[1], ControlMode::External).unwrap();
        let spec = SceneSpec {
            key: SceneKey::new("t.long_act").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(step_s),
            cast: vec![role(p[0]), role(p[1])],
            ends: vec![],
            max_moments: 20,
            beats: vec![],
        };
        let id = e.open_scene(spec).unwrap();
        let mut waiting = e.run_until_decision(Span::minutes(5)).unwrap().waiting;
        waiting.sort();
        let mut want = vec![c0, c1];
        want.sort();
        assert_eq!(waiting, want);
        (e, [c0, c1], [p[0], p[1]], id)
    }

    /// A 20 s step: a sweep of 90 work-seconds runs several moments.
    fn scene(seed: u64) -> (Engine<MemStore>, [ControllerId; 2], [PersonId; 2], SceneId) {
        scene_of(seed, 20)
    }

    fn sweep() -> Intent {
        free("sweep")
    }

    /// A free act of a core class on oneself.
    fn free(class: &str) -> Intent {
        Intent {
            choice: Choice::Free(Frame {
                class: ClassId::new(class).unwrap(),
                roles: [(Role::Patient, EntityRef::Me)].into_iter().collect(),
                amount: None,
            }),
            ..Intent::wait()
        }
    }

    fn going(e: &Engine<MemStore>, p: PersonId) -> usize {
        e.going_acts(ActorId::Person(p)).len()
    }

    /// The world events of the actor in log order, by kind: "stopped"/"done" for a long act's
    /// end, "left:<reason>" for leaving the scene.
    fn ends(e: &Engine<MemStore>, p: PersonId) -> Vec<String> {
        let me = ActorId::Person(p);
        e.god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::LongAct { actor, end, .. } if actor == me => Some(end),
                WorldEvent::ActorLeft { actor, reason, .. } if actor == me => {
                    Some(format!("left:{reason:?}"))
                }
                _ => None,
            })
            .collect()
    }

    /// p1 starts sweeping (p0 waits); the act is still going after the first moment.
    fn start(e: &mut Engine<MemStore>, c: [ControllerId; 2], p: [PersonId; 2]) {
        start_with(e, c, p, sweep());
    }

    fn start_with(e: &mut Engine<MemStore>, c: [ControllerId; 2], p: [PersonId; 2], act: Intent) {
        e.submit(c[0], Intent::wait()).unwrap();
        e.submit(c[1], act).unwrap();
        assert_eq!(going(e, p[1]), 1, "the act is longer than the step and runs on");
        assert_eq!(e.run_until_decision(Span::minutes(5)).unwrap().waiting.len(), 2);
    }

    /// The next moment: p0 waits, p1 goes on with his act.
    fn go_on(e: &mut Engine<MemStore>, c: [ControllerId; 2]) {
        e.submit(c[0], Intent::wait()).unwrap();
        e.submit(c[1], Intent { choice: Choice::Continue, ..Intent::wait() }).unwrap();
    }

    /// P13: in a scene another person is in reach of a free act as far as of the menu touch: an arm between
    /// the two bodies, which takes in everybody shown as close. One who died in the scene is not alive.
    #[test]
    fn a_free_act_reaches_who_is_close_in_a_scene() {
        let (mut e, _, p, id) = scene(63);
        let (me, other) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
        let acts = Arc::clone(&e.acts);
        let patient = TargetRef::Actor(other);
        let roles = BTreeMap::from([(Role::Patient, RoleFill::Entity(patient.clone()))]);
        let mut run = e.scenes.remove(&id).unwrap();
        let bodies = run.scene.actors[&me].r_body() + run.scene.actors[&other].r_body();
        let arm = crate::stage::ARM_REACH_M;
        for (d, near) in [(arm - 0.1, true), (arm + bodies - 0.01, true), (arm + bodies + 0.01, false)] {
            run.scene.actors.get_mut(&me).unwrap().pos = Some(we_core::geo::Xy::new(0.0, 0.0));
            run.scene.actors.get_mut(&other).unwrap().pos = Some(we_core::geo::Xy::new(d, 0.0));
            let facts = e.process_facts(&acts.catalog, me, &roles, Some(&run)).unwrap();
            assert_eq!(facts.entities[&patient].reach, near, "at {d} m");
        }
        let alive = |e: &mut Engine<MemStore>, run: &crate::scene::SceneRun| {
            let facts = e.process_facts(&acts.catalog, me, &roles, Some(run)).unwrap();
            facts.entities[&patient].props.iter().any(|p| p.as_str() == "alive")
        };
        assert!(alive(&mut e, &run));
        run.scene.actors.get_mut(&other).unwrap().alive = false;
        assert!(!alive(&mut e, &run));
    }

    /// A free act does not carry an actor out of a running scene within one of its moments, at once
    /// or as a long act: he leaves by the Leave move, which takes him out of the cast.
    #[test]
    fn a_free_act_does_not_carry_an_actor_out_of_his_scene() {
        // Steps longer and shorter than the act.
        for step_s in [20, 1] {
            let (mut e, c, p, id) = scene_of(63, step_s);
            let me = ActorId::Person(p[1]);
            let here = e.st.whereabouts.place_of(me).unwrap();
            let site = e.st.people.get(p[1]).unwrap().core.site;
            let to = e.graphs[&site].neighbours(here)[0].0;
            let h = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Place(to));
            let exit = EntityRef::Place(we_contracts::control::Handle(h));
            let act = Frame {
                class: ClassId::new("climb").unwrap(),
                roles: [(Role::Destination, exit)].into_iter().collect(),
                amount: None,
            };
            let run = e.scenes.remove(&id).unwrap();
            for _ in 0..10 {
                let r = e.dispatch_free_in(c[1], p[1], &act, Some(&run));
                assert!(!r.done && !r.going, "step {step_s} s: {r:?}");
                assert!(r.by_leave, "step {step_s} s: he is told to leave by the Leave move");
                assert_eq!(r.refusal, None, "step {step_s} s: his body is sound");
                assert_eq!(e.st.whereabouts.place_of(me), Some(here), "step {step_s} s");
                assert_eq!(going(&e, p[1]), 0, "step {step_s} s");
            }
        }
    }

    /// Whether an act leads out of a scene is asked from the place of the scene, where he acts. A scene
    /// may be opened with somebody of its site whom the registry has at another place.
    #[test]
    fn the_way_out_of_a_scene_starts_at_the_place_of_the_scene() {
        let (mut e, c, p, id) = scene(63);
        let me = ActorId::Person(p[1]);
        let run = e.scenes.remove(&id).unwrap();
        let here = run.scene.place;
        let away = e.graphs[&run.site].neighbours(here)[0].0;
        assert!(crate::engine::put(&mut e.st, me, away));
        for (to, by_leave) in [(away, true), (here, false)] {
            let h = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Place(to));
            let goal = EntityRef::Place(we_contracts::control::Handle(h));
            let act = Frame {
                class: ClassId::new("climb").unwrap(),
                roles: [(Role::Destination, goal)].into_iter().collect(),
                amount: None,
            };
            let r = e.dispatch_free_in(c[1], p[1], &act, Some(&run));
            assert_eq!(r.by_leave, by_leave, "{r:?}");
        }
    }

    /// A tick of a long act ends with the moment it ran in, and he is on screen until then (w1 3.10).
    #[test]
    fn a_long_act_keeps_him_on_screen_to_the_end_of_the_moment() {
        let (mut e, c, p, id) = scene(63);
        let at = e.scenes[&id].next_time();
        start(&mut e, c, p);
        assert_eq!(e.scenes[&id].scene.moment, 1);
        let end = at.saturating_add(Span::seconds(20));
        assert_eq!(e.st.people.get(p[1]).unwrap().ext.onscreen, Some(end));
    }

    #[test]
    fn an_actor_who_can_no_longer_act_breaks_off_his_long_act() {
        let (mut e, c, p, id) = scene(63);
        start(&mut e, c, p);
        // He fell asleep between the moments: he can no longer act.
        e.scenes
            .get_mut(&id)
            .unwrap()
            .scene
            .actors
            .get_mut(&ActorId::Person(p[1]))
            .unwrap()
            .asleep = true;
        go_on(&mut e, c);
        assert_eq!(going(&e, p[1]), 0, "the act of a sleeper does not run on");
        assert_eq!(ends(&e, p[1]), vec!["stopped".to_string()]);
        assert!(e.st.acts.processes.is_empty());
    }

    #[test]
    fn a_death_breaks_off_the_long_act_before_the_death_is_applied() {
        // Listening (perceive, 3 s at work 2 = 6 s) in a 2 s step: a mind act, which the
        // re-check does not refuse to a worn-out body (a sweep would be refused as tired
        // before the death, and the death path would never be reached).
        let (mut e, c, p, id) = scene_of(63, 2);
        start_with(&mut e, c, p, free("listen"));
        // He is a sip short of a lethal thirst: alive at the long-act step of the next moment,
        // dead after its body tick.
        let r = &mut e.st.people.get_mut(p[1]).unwrap().body.as_mut().unwrap().needs.reserves;
        r.water_def_ml = we_body::needs::LETHAL_TBW_FRAC * r.tbw0_l * 1000.0 - 1e-6;
        go_on(&mut e, c);
        assert!(e.st.people.get(p[1]).is_some_and(|x| !x.core.alive), "he died");
        assert_eq!(going(&e, p[1]), 0);
        // The act is broken off by the death itself, not by a later moment or the scene's end.
        assert_eq!(
            ends(&e, p[1]),
            vec!["stopped".to_string(), format!("left:{:?}", LeftReason::Died)]
        );
        assert!(e.scenes.contains_key(&id), "the scene goes on with the living");
    }

    #[test]
    fn leaving_by_schedule_breaks_off_the_long_act() {
        let (mut e, c, p, id) = scene(63);
        start(&mut e, c, p);
        shift_due(&mut e, p, id);
        go_on(&mut e, c);
        assert_eq!(going(&e, p[1]), 0, "no long act runs on behind a leaver");
        assert_eq!(
            ends(&e, p[1]),
            vec!["stopped".to_string(), format!("left:{:?}", LeftReason::Schedule)]
        );
        assert!(e.st.acts.processes.is_empty());
    }

    /// Who leaves the scene takes his captivity as it stands with him at once: one taken in the
    /// scene is a captive of the world, one set free in it is none, also after the scene's end.
    #[test]
    fn a_leaver_takes_his_captivity_as_it_stands_with_him() {
        use we_links::society::{Captive, CaptiveState};
        for taken in [true, false] {
            let (mut e, c, p, id) = scene(63);
            let me = ActorId::Person(p[1]);
            let held = Captive {
                captor: ActorId::Person(p[0]),
                state: CaptiveState::Accepted,
                since_min: 0,
                bound: false,
                disarmed: false,
                guarded_by: None,
            };
            if taken {
                let s = &mut e.scenes.get_mut(&id).unwrap().scene;
                s.society.captives.insert(me, held.clone());
            } else {
                // Brought in as a captive, released here: the scene no longer has him.
                e.link.captives.insert(me, held.clone());
            }
            shift_due(&mut e, p, id);
            for x in c {
                e.submit(x, Intent::wait()).unwrap();
            }
            assert_eq!(ends(&e, p[1]), vec![format!("left:{:?}", LeftReason::Schedule)]);
            let want = taken.then_some(&held);
            assert_eq!(e.link.captives.get(&me), want, "taken {taken}: as he leaves");
            e.close_scene(id, "test", None).unwrap();
            assert_eq!(e.link.captives.get(&me), want, "taken {taken}: after the scene");
        }
    }

    /// p1 is a second whose shift is due at the next moment, somewhere else.
    fn shift_due(e: &mut Engine<MemStore>, p: [PersonId; 2], id: SceneId) {
        e.scenes.get_mut(&id).unwrap().spec.cast[1].tier = CastTier::Second;
        let at = e.scenes[&id].next_time();
        let lt = e.st.clock_of(p[1]).local(at);
        let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
            "person": p[1],
            "occupation": "clerk",
            "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
            "shift": {"start": lt.minute, "end": (lt.minute + 300) % lt.day_minutes},
            "workdays": 127,
            "wage": 0,
            "period_days": 7,
            "paid_to": 0,
            "state": "employed"
        }))
        .unwrap();
        e.st.people.get_mut(p[1]).unwrap().econ.job = Some(job);
        assert_eq!(
            e.schedule_leavers(&e.scenes[&id], at).len(),
            1,
            "the set-up: p1 leaves by schedule at the next moment"
        );
    }

    /// What a family re-check of a long act leaves in the engine's cached adapters is state a
    /// save would lose (ACTS-10): the long-act step records it as a gap, as a free act does.
    #[test]
    fn state_left_in_the_adapters_after_a_long_act_step_is_a_gap() {
        use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame};
        use we_acts_material::Typed;
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let held = gaps(&e, "world.dispatch.held_state");
        let acts = Arc::clone(&e.acts);
        let food = acts
            .registry
            .material
            .iter()
            .find(|m| family_key(&m.id()) == "food")
            .unwrap();
        let cook = ClassId::new("food.cook").unwrap();
        let me = ActorId::Person(p[1]);
        let typed = Typed::Food {
            frame: FoodFrame::new("cook"),
            facts: FoodFacts::new(FoodActor::human(me)),
        };
        food.stage(&cook, typed).unwrap();
        // The next moment has no free act: only the long-act step can see the staging.
        go_on(&mut e, c);
        assert!(!acts.held_state(&e.st.acts).is_empty());
        assert_eq!(gaps(&e, "world.dispatch.held_state"), held + 1);
    }

    /// The step of a long act of another family does not load the land store: the empty land adapter
    /// is no state a save would lose, and the stored fields stay.
    #[test]
    fn a_long_act_in_a_world_with_fields_holds_no_state() {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let mut land = we_acts_material::land::LandStore::default();
        land.plot(&TargetRef::Place(PlaceId(1))).tilled = 0.5;
        let stored = SimpleValue::of(&land).unwrap();
        e.st.acts.family_state.insert(id.clone(), stored.clone());
        go_on(&mut e, c);
        assert_eq!(gaps(&e, "world.dispatch.held_state"), 0, "{:?}", e.st.gaps);
        assert_eq!(e.st.acts.family_state.get(&id), Some(&stored));
    }

    /// A long act that needs a fire goes on at the one an act lit at the place: the re-check of every moment
    /// sees it, as the start did. When it is out, the act is broken off.
    #[test]
    fn a_long_heating_goes_on_while_the_fire_of_the_place_burns() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        let (mut e, c, p, _) = scene(63);
        let me = ActorId::Person(p[1]);
        let place = e.st.whereabouts.place_of(me).unwrap();
        let at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        let meat = e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("meat").unwrap(), 0.5, ItemSize::Small, at, Some(me));
        let handle = e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Item(meat));
        let source = we_links::fire::acts::new_source(we_environ::fire::sources::SourceKind::Campfire, 5.0, 15.0, true);
        e.acts_ext.elements.fires.insert(place, ActFire { source, smoulder: false, by: me });
        let cook = Frame {
            class: ClassId::new("cook").unwrap(),
            roles: [(Role::Patient, EntityRef::Thing(we_contracts::control::Handle(handle)))].into_iter().collect(),
            amount: None,
        };
        // Five minutes of heating in steps of 20 s.
        start_with(&mut e, c, p, Intent { choice: Choice::Free(cook), ..Intent::wait() });
        go_on(&mut e, c);
        assert_eq!(going(&e, p[1]), 1, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        assert!(ends(&e, p[1]).is_empty());
        assert_eq!(e.run_until_decision(Span::minutes(5)).unwrap().waiting.len(), 2);
        e.acts_ext.elements = ElementStore::default();
        go_on(&mut e, c);
        assert_eq!(going(&e, p[1]), 0);
        assert_eq!(ends(&e, p[1]), vec!["stopped".to_string()]);
    }

    /// The grain lying in the lots of the land store, kg.
    fn lots_kg(e: &Engine<MemStore>) -> f64 {
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let land: we_acts_material::land::LandStore = serde_json::from_value(e.st.acts.family_state[&id].get().clone()).unwrap();
        land.lots.values().map(|l| l.grain_kg).sum()
    }

    /// The mass of the sheaves of the world, kg.
    fn sheaves_kg(e: &Engine<MemStore>) -> f64 {
        e.st.items.iter().filter(|it| it.spec.as_str() == "sheaves").map(|it| it.mass_kg).sum()
    }

    /// DECISIONS 47: land work is done on the plot when its step starts, and what it took from the plot
    /// comes at the end of the step. Broken off, or done and followed by another act before that time,
    /// the reaped grain still becomes sheaves: the plot and the things of the world agree.
    #[test]
    fn what_a_land_act_took_from_the_plot_is_made_however_it_ends() {
        use we_acts_material::land::{self, LandStore};
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        let land_id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let of = |class: &str, roles: BTreeMap<Role, EntityRef>| Frame { class: ClassId::new(class).unwrap(), roles, amount: None };
        for finish in [true, false] {
            let (mut e, c, p, id) = scene(63);
            let (c, who) = (c[0], p[0]);
            let me = ActorId::Person(who);
            let site = e.st.people.get(who).unwrap().core.site;
            let field = e.graphs[&site].keys["field"];
            assert!(crate::engine::put(&mut e.st, me, field));
            let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
            for i in carried {
                e.st.items.get_mut(i).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
            }
            let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
            e.st.items.create(&mut e.st.ids, ItemKind::Tool, SpecKey::new("sickle").unwrap(), 0.5, ItemSize::Small, hand, Some(me));
            let mut store = LandStore::default();
            let plot = store.plot(&TargetRef::Place(field));
            (plot.crop, plot.tilled, plot.sown, plot.density, plot.ripe) = (Some("wheat".to_string()), 1.0, 1.0, 1.0, true);
            let ripe = SimpleValue::of(&store).unwrap();
            let run = e.scenes.remove(&id).unwrap();
            // Reaping lasts one step and is done at once. Only a bare success, half as long again, runs
            // on past the step: he reaps the same ripe field until the roll is one.
            let mut before = 0.0;
            let going = (0..60).any(|_| {
                // A fumble cuts the hand, and a hurt hand reaps nothing more.
                e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
                e.st.acts.family_state.insert(land_id.clone(), ripe.clone());
                before = sheaves_kg(&e);
                e.dispatch_free_in(c, who, &of("land.reap", BTreeMap::new()), Some(&run)).going
            });
            assert!(going, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
            let now = e.st.now;
            assert!(lots_kg(&e) > 0.0, "the plot is cut: {:?}", e.st.gaps);
            assert_eq!(sheaves_kg(&e), before, "the sheaves wait for the end of the work");
            assert_eq!(e.acts_ext.router.pending(), 1);
            let pid = e.going_acts(me)[0];
            let work = e.st.acts.processes.get_mut(&pid).unwrap();
            if finish {
                work.done_s = work.need_s;
                let reports = e.advance_acts(&run, now);
                assert!(reports.iter().any(|r| r.id == pid && r.state == ProcState::Done), "{reports:?}");
            } else {
                work.done_s = 1.0;
                assert_eq!(e.interrupt_acts_of(me, None, now), 1);
            }
            // He turns to something else at once.
            e.dispatch_free(c, who, &of("sweep", [(Role::Patient, EntityRef::Me)].into_iter().collect()));
            assert_eq!(e.acts_ext.router.pending(), 1, "finish {finish}: the reaped grain is lost");
            e.st.now = due_instant(e.acts_ext.router.next_due().unwrap());
            e.residue_due();
            assert_eq!(e.acts_ext.router.pending(), 0);
            let want = lots_kg(&e) * (1.0 + land::data().crops.crops["wheat"].straw);
            let made = sheaves_kg(&e) - before;
            assert!((made - want).abs() < 1e-9, "{made} kg, want {want} kg: {:?}", e.st.gaps);
        }
    }

    /// A long act staged on a material family is known as such while it goes, so its end does
    /// not make the residue's things again, and it is forgotten when it ends.
    #[test]
    fn a_staged_long_act_is_known_until_it_ends() {
        let (mut e, _, p, _) = scene(64);
        let pid = ProcessId(7);
        let rep = |state| ProcessReport {
            id: pid,
            actor: ActorId::Person(p[0]),
            state,
            refused: None,
            feel: we_contracts::scales::Feel::Going,
            effects: Vec::new(),
            contract: Vec::new(),
            events: Vec::new(),
            noticed: Vec::new(),
        };
        assert!(!e.staged_end(&rep(ProcState::Done)), "not staged");
        e.acts_ext.staged_procs.insert(pid);
        assert!(e.staged_end(&rep(ProcState::Going)));
        assert!(e.acts_ext.staged_procs.contains(&pid), "still going");
        assert!(e.staged_end(&rep(ProcState::Stopped)));
        assert!(e.acts_ext.staged_procs.is_empty(), "the ended act is forgotten");
        assert!(e.acts_ext.is_empty());
    }

    /// Gives the going long act of `p` a trace among its deferred effects and returns its id.
    fn defer_trace(e: &mut Engine<MemStore>, p: PersonId, key: &TraceKey) -> ProcessId {
        let me = ActorId::Person(p);
        let place = e.st.whereabouts.place_of(me).unwrap();
        let pid = e.going_acts(me)[0];
        e.st.acts.processes.get_mut(&pid).unwrap().effects.push(we_acts::ActEffect::Trace {
            place: Some(place),
            kind: TraceKind::Debris,
            key: key.clone(),
            channel: Channel::Sight,
            by: me,
            life: Some(Span::hours(1)),
        });
        pid
    }

    /// Who left each stored trace with this key, one entry per record.
    fn left_by(e: &Engine<MemStore>, key: &TraceKey) -> Vec<ActorId> {
        e.st.acts
            .traces
            .by_place
            .values()
            .flatten()
            .filter(|t| t.key == *key)
            .map(|t| t.by)
            .collect()
    }

    #[test]
    fn a_finished_long_act_leaves_each_trace_once() {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let key = TraceKey::new("sweepings").unwrap();
        let pid = defer_trace(&mut e, p[1], &key);
        // All the work is done but the end: the next moment finishes the act.
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.done_s = run.need_s;
        assert!(left_by(&e, &key).is_empty(), "the trace waits for the end of the act");
        go_on(&mut e, c);
        assert_eq!(ends(&e, p[1]), vec!["done".to_string()]);
        assert_eq!(left_by(&e, &key), vec![ActorId::Person(p[1])]);
    }

    #[test]
    fn a_broken_off_long_act_leaves_each_trace_once() {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let key = TraceKey::new("sweepings").unwrap();
        let pid = defer_trace(&mut e, p[1], &key);
        // Some work done on a failed roll: the trace of the mishap stands when he stops (s11 3.10).
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.done_s = 1.0;
        run.degree = Some(we_core::scale::Degree::Fumble);
        let (me, now) = (ActorId::Person(p[1]), e.st.now);
        assert_eq!(e.interrupt_acts_of(me, None, now), 1);
        assert_eq!(going(&e, p[1]), 0);
        assert_eq!(left_by(&e, &key), vec![me]);
    }

    /// A cut loaf on the ground where `p` stands; his going long act will leave it cooked and mark
    /// his craft (no mark yet).
    fn defer_cooking(e: &mut Engine<MemStore>, p: PersonId) -> (we_core::id::ItemId, ProcessId) {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PlaceSlot};
        let me = ActorId::Person(p);
        let holder = e.st.whereabouts.place_of(me).unwrap();
        let loaf = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Food,
            SpecKey::new("bread").unwrap(),
            0.8,
            ItemSize::Small,
            ItemAt::Place { slot: PlaceSlot::Place, holder, pos: None },
            None,
        );
        let id = TargetRef::Item(loaf);
        let cut = StateKey::new("cut").unwrap();
        e.st.entity_states.insert(id.clone(), cut.clone());
        e.st.people.get_mut(p).unwrap().mind.marks.clear();
        let pid = e.going_acts(me)[0];
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.plan.frame.roles.insert(Role::Instrument, RoleFill::Entity(id.clone()));
        run.effects.extend([
            we_acts::ActEffect::StateChange { entity: id, from: Some(cut), to: StateKey::new("cooked").unwrap() },
            we_acts::ActEffect::SkillUsed { who: me, skill: we_core::scale::SkillId::CRAFT },
        ]);
        (loaf, pid)
    }

    /// Two late products of one thing: the first uses it up, the second has nothing left to be made of.
    #[test]
    fn one_thing_makes_one_late_product() {
        use we_contracts::effect::{Effect, ThingSpec};
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, ItemState, PlaceSlot};
        let (mut e, _, p, _) = scene(96);
        let by = ActorId::Person(p[1]);
        let at = e.st.whereabouts.place_of(by).unwrap();
        let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: at, pos: None };
        let flour = e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("flour").unwrap(), 0.4, ItemSize::Small, floor, None);
        let count = |e: &Engine<MemStore>| e.st.items.iter().filter(|it| it.spec.as_str() == "mixture").count();
        let before = count(&e);
        let made = || {
            let spec = ThingSpec { spec: SpecKey::new("mixture").unwrap(), kind: ItemKind::Misc, mass_kg: 0.4, from: vec![flour], state: ItemState::Whole };
            [Effect::ItemMade { spec, by, at }]
        };
        let now = e.st.now;
        for _ in 0..2 {
            e.apply_late_contract(&made(), false, now, "t.contract");
        }
        assert!(e.st.items.get(flour).is_none());
        assert_eq!(count(&e), before + 1, "gaps {:?}", e.st.gaps);
        let late = e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.acts.late").count();
        assert_eq!(late, 1, "{:?}", e.st.gaps);
        assert!(!e.st.gaps.seen().any(|(c, _)| c.as_str() == "t.contract"), "{:?}", e.st.gaps);
    }

    /// Ends the going act of p1: finished at the next moment, or broken off after some work.
    fn end_act(e: &mut Engine<MemStore>, c: [ControllerId; 2], p: [PersonId; 2], pid: ProcessId, finish: bool) {
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        if finish {
            run.done_s = run.need_s;
            go_on(e, c);
        } else {
            run.done_s = 1.0;
            let now = e.st.now;
            assert_eq!(e.interrupt_acts_of(ActorId::Person(p[1]), None, now), 1);
        }
        assert_eq!(going(e, p[1]), 0);
    }

    /// The open state of an entity, as text.
    fn state_of(e: &Engine<MemStore>, id: TargetRef) -> Option<&str> {
        e.st.entity_states.get(&id).map(|k| k.as_str())
    }

    /// The rest of the contract was applied: the skill mark and the state of p1 himself (swept).
    fn rest_applied(e: &Engine<MemStore>, p: PersonId, finish: bool) {
        assert_eq!(gaps(e, "world.acts.process") + gaps(e, "world.acts.interrupt"), 0, "{:?}", e.st.gaps);
        assert!(e.st.people.get(p).unwrap().mind.marks.contains(&we_core::scale::SkillId::CRAFT));
        let left = if finish { "clean" } else { "half" };
        assert_eq!(state_of(e, TargetRef::Actor(ActorId::Person(p))), Some(left));
    }

    #[test]
    fn a_long_act_whose_thing_is_gone_loses_only_that_change() {
        for finish in [true, false] {
            let (mut e, c, p, _) = scene(63);
            start(&mut e, c, p);
            let (loaf, pid) = defer_cooking(&mut e, p[1]);
            // Another ate it meanwhile.
            e.st.remove_item(loaf);
            end_act(&mut e, c, p, pid, finish);
            rest_applied(&e, p[1], finish);
            assert_eq!(state_of(&e, TargetRef::Item(loaf)), None);
            assert_eq!(gaps(&e, "world.acts.late"), 1, "the lost change is reported: {:?}", e.st.gaps);
        }
    }

    #[test]
    fn a_long_act_whose_thing_was_changed_by_another_is_applied() {
        for finish in [true, false] {
            let (mut e, c, p, _) = scene(63);
            start(&mut e, c, p);
            let (loaf, pid) = defer_cooking(&mut e, p[1]);
            // Another coated it meanwhile: it is no longer in the state the act found it in.
            let id = TargetRef::Item(loaf);
            e.st.entity_states.insert(id.clone(), StateKey::new("coated").unwrap());
            end_act(&mut e, c, p, pid, finish);
            rest_applied(&e, p[1], finish);
            assert_eq!(state_of(&e, id), Some(if finish { "cooked" } else { "half" }));
            assert_eq!(gaps(&e, "world.acts.late"), 0, "{:?}", e.st.gaps);
        }
    }

    /// The core `heat` step leaves the state `cooked` also at the end of a long act that only thaws,
    /// or whose food engine has the word (staged): there the meat stays raw. Boiled on the core path
    /// it is cooked.
    #[test]
    fn only_a_long_act_that_cooks_leaves_food_cooked() {
        use we_acts_material::food::FoodLabel;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PlaceSlot};
        for (cls, staged, cooked) in [("food.thaw", false, false), ("food.boil", true, false), ("food.boil", false, true)] {
            let (mut e, c, p, _) = scene(63);
            start(&mut e, c, p);
            let me = ActorId::Person(p[1]);
            let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: e.st.whereabouts.place_of(me).unwrap(), pos: None };
            let meat = e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("meat").unwrap(), 0.5, ItemSize::Small, floor, None);
            let id = TargetRef::Item(meat);
            let pid = e.going_acts(me)[0];
            let run = e.st.acts.processes.get_mut(&pid).unwrap();
            run.plan.frame.cls = ClassId::new(cls).unwrap();
            run.effects.push(we_acts::ActEffect::StateChange { entity: id.clone(), from: None, to: StateKey::new("cooked").unwrap() });
            if staged {
                e.acts_ext.staged_procs.insert(pid);
            }
            end_act(&mut e, c, p, pid, true);
            assert_eq!(ends(&e, p[1]), ["done"], "{cls}, staged {staged}");
            assert_eq!(state_of(&e, id), cooked.then_some("cooked"), "{cls}, staged {staged}");
            let food = e.food_of(e.st.items.get(meat).unwrap()).unwrap();
            assert_eq!((food.has(FoodLabel::Raw), food.has(FoodLabel::Cooked)), (!cooked, cooked), "{cls}, staged {staged}: {food:?}");
        }
    }

    /// A staged long meal whose loaf is gone is stopped by the re-check of the next moment. What the
    /// food engine held for its end goes with it: nobody is fed by a loaf he did not eat.
    #[test]
    fn a_staged_long_act_stopped_by_the_re_check_leaves_no_residue() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        let (mut e, c, p, _) = scene(63);
        let me = ActorId::Person(p[1]);
        // Free hands: whatever genesis put in them goes to the bag.
        let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        let loaf = e.st.items.create(&mut e.st.ids, ItemKind::Food, SpecKey::new("bread").unwrap(), 0.8, ItemSize::Small, hand, Some(me));
        // No role: the food engine takes what is in his hand.
        let eat = Intent {
            choice: Choice::Free(Frame { class: ClassId::new("food.eat").unwrap(), roles: BTreeMap::new(), amount: None }),
            ..Intent::wait()
        };
        start_with(&mut e, c, p, eat);
        let pid = e.going_acts(me)[0];
        assert!(e.acts_ext.staged_procs.contains(&pid), "staged: {:?}", e.st.gaps);
        assert_eq!(e.acts_ext.router.pending(), 1, "the meal waits for its end");
        let due = e.acts_ext.router.next_due().unwrap();
        assert!(due > clock_s(e.st.now));
        // Another took the loaf away.
        e.st.remove_item(loaf);
        go_on(&mut e, c);
        assert_eq!(ends(&e, p[1]), ["stopped"]);
        assert_eq!(e.acts_ext.router.pending(), 0, "the held residue is dropped");
        // Nothing lands when the meal would have been over: no row is applied, and none is left out
        // as late (a held row on the loaf that is gone would be such a gap).
        let fed = |e: &Engine<MemStore>| {
            let x = e.st.people.get(p[1]).unwrap();
            (x.body.as_ref().unwrap().needs.reserves.gut_kcal, x.mind.events.len(), e.st.items.iter().count(), gaps(e, "world.acts.late"))
        };
        let before = fed(&e);
        e.st.now = due_instant(due);
        e.residue_due();
        assert_eq!(fed(&e), before);
    }

    /// The details of the distinct `world.acts.effect` gaps.
    fn effect_gaps(e: &Engine<MemStore>) -> Vec<String> {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == "world.acts.effect")
            .map(|(_, s)| s.unwrap_or("").to_string())
            .collect()
    }

    /// What an act teaches has no contract variant: it is learned when the long act is done, not
    /// when it starts and not when it is broken off.
    #[test]
    fn a_finished_long_act_teaches_what_it_learned() {
        for finish in [true, false] {
            let (mut e, c, p, _) = scene(63);
            start(&mut e, c, p);
            let me = ActorId::Person(p[1]);
            let pid = e.going_acts(me)[0];
            let about = we_acts::outcome::KnowRef::Topic("song.harvest".into());
            let run = e.st.acts.processes.get_mut(&pid).unwrap();
            run.effects.push(we_acts::ActEffect::Learn { who: me, about });
            let fact = fact_key("song.harvest").unwrap();
            let knows = |e: &Engine<MemStore>| {
                e.st.knowledge.ever_learned(me, &fact, e.st.now.saturating_add(Span::hours(1)))
            };
            assert!(!knows(&e), "still at it");
            end_act(&mut e, c, p, pid, finish);
            assert_eq!(knows(&e), finish, "{:?}", e.st.gaps);
            assert_eq!(effect_gaps(&e), Vec::<String>::new());
        }
    }

    /// What no store takes at the end of a long act is a gap, not lost in silence. Sleep is one:
    /// its time is over, so the person is not put to sleep for it again.
    #[test]
    fn a_finished_long_act_records_the_effects_it_cannot_route() {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let me = ActorId::Person(p[1]);
        let pid = e.going_acts(me)[0];
        e.st.acts.processes.get_mut(&pid).unwrap().effects.extend([
            we_acts::ActEffect::Need { who: me, need: we_acts::BodyNeed::Sleep, seconds: 600.0, source: None },
            we_acts::ActEffect::Practice { who: me, topic: None, seconds: 600.0 },
        ]);
        let woke = e.st.people.get(p[1]).unwrap().ext.woke;
        end_act(&mut e, c, p, pid, true);
        assert_eq!(e.st.people.get(p[1]).unwrap().ext.woke, woke, "no second sleep");
        let got = effect_gaps(&e);
        assert!(got.iter().any(|g| g.starts_with("sweep:need:sleep")), "{got:?}");
        assert!(got.iter().any(|g| g == "sweep:practice"), "{got:?}");
    }

    /// The residue of a staged food act carries what was eaten, also when the act was long: the
    /// generic need of its end is no gap. Without a staging it is one.
    #[test]
    fn the_need_of_a_staged_long_meal_is_carried_by_its_residue() {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let me = ActorId::Person(p[1]);
        let pid = e.going_acts(me)[0];
        e.st.acts.processes.get_mut(&pid).unwrap().family = FamilyId::new("food").unwrap();
        let rep = ProcessReport {
            id: pid,
            actor: me,
            state: ProcState::Done,
            refused: None,
            feel: we_contracts::scales::Feel::Done,
            effects: vec![we_acts::ActEffect::Need {
                who: me,
                need: we_acts::BodyNeed::Food,
                seconds: 60.0,
                source: None,
            }],
            contract: Vec::new(),
            events: Vec::new(),
            noticed: Vec::new(),
        };
        let now = e.st.now;
        e.acts_ext.staged_procs.insert(pid);
        e.settle_long_act(&rep, None, now, "t.contract");
        assert_eq!(effect_gaps(&e), Vec::<String>::new());
        // The staging is forgotten with the end of the act.
        e.settle_long_act(&rep, None, now, "t.contract");
        assert_eq!(effect_gaps(&e), ["need:food"]);
    }

    /// Free hands: whatever the two carry goes to the bag.
    fn empty_hands(e: &mut Engine<MemStore>, p: [PersonId; 2]) {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PersonSlot;
        for holder in p.map(ActorId::Person) {
            let ids: Vec<_> = e.st.items.on(holder).iter().map(|it| it.id).collect();
            for i in ids {
                e.st.items.get_mut(i).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder };
            }
        }
    }

    /// The re-check of a long `fetch` (s11 8.6): the act goes on while the thing lies at the place of
    /// the scene and stops once it was carried off to another. (A `fetch` from another place does not
    /// start in a scene, DECISIONS.md 54.)
    #[test]
    fn a_long_fetch_stops_once_the_thing_is_carried_off() {
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PlaceSlot};
        for carried_off in [false, true] {
            let (mut e, c, p, id) = scene_of(63, 1);
            let me = ActorId::Person(p[1]);
            empty_hands(&mut e, p);
            let run = e.scenes.remove(&id).unwrap();
            let here = run.scene.place;
            let away = {
                let (g, _) = e.place_of(p[1]).unwrap();
                let l = g.graph.links.iter().find(|l| l.a == here || l.b == here).unwrap();
                if l.a == here { l.b } else { l.a }
            };
            let lying = |holder| ItemAt::Place { slot: PlaceSlot::Place, holder, pos: None };
            let bread = SpecKey::new("bread").unwrap();
            let loaf = e.st.items.create(&mut e.st.ids, ItemKind::Food, bread, 0.5, ItemSize::Small, lying(here), None);
            let s = e.sessions.get_mut(&c[1]).unwrap();
            let roles = [
                (Role::Patient, EntityRef::Thing(Handle(s.handle(HKey::Item(loaf))))),
                (Role::Source, EntityRef::Place(Handle(s.handle(HKey::Place(here))))),
            ];
            let fetch = Frame { class: ClassId::new("fetch").unwrap(), roles: roles.into_iter().collect(), amount: None };
            assert!(e.dispatch_free_in(c[1], p[1], &fetch, Some(&run)).going, "gaps {:?}", e.st.gaps);
            if carried_off {
                e.st.items.get_mut(loaf).unwrap().at = lying(away);
            }
            let now = e.st.now;
            let mut last = None;
            for _ in 0..10 {
                last = e.advance_acts(&run, now).pop().or(last);
            }
            assert!(e.going_acts(me).is_empty());
            let last = last.unwrap();
            let end = if carried_off { (ProcState::Stopped, Some(RefuseReason::ThingNoReach)) } else { (ProcState::Done, None) };
            assert_eq!((last.state, last.refused.map(|r| r.reason)), end);
        }
    }

    /// The links drop and wrest things in the scene's copy only. A thing dropped there is in reach of
    /// those who are there, wherever the one who dropped it stands or if he left; a wrested one is in
    /// reach of the one who has it now.
    #[test]
    fn a_thing_is_in_reach_where_the_scene_has_it() {
        use crate::control::{MenuKind, Pending};
        use we_contracts::control::Handle;
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        use we_core::geo::Xy;
        let (mut e, c, p, id) = scene(63);
        let [a, b] = p.map(ActorId::Person);
        empty_hands(&mut e, p);
        let hand = |holder| ItemAt::Person { slot: PersonSlot::Hand, holder };
        let spec = SpecKey::new("knife").unwrap();
        let knife = e.st.items.create(&mut e.st.ids, ItemKind::Weapon, spec, 0.3, ItemSize::Small, hand(a), None);
        let mut run = e.scenes.remove(&id).unwrap();
        for (x, who) in [(6.0, a), (1.0, b)] {
            let actor = run.scene.actors.get_mut(&who).unwrap();
            actor.hands.fill(None);
            actor.pos = Some(Xy::new(x, 1.0));
        }
        e.load_gear(&mut run.scene, a);
        assert!(run.scene.actors[&a].holds(knife));
        let reach = |e: &Engine<MemStore>, run: &crate::scene::SceneRun, who: ActorId| {
            e.item_reach(who, e.st.items.get(knife).unwrap(), Some(run), Some(run.scene.place))
        };
        assert!(reach(&e, &run, a) && !reach(&e, &run, b), "in the hand of one who stands far off");
        // The other has wrested it from him; the record still names him.
        let wrested = run.scene.items.get_mut(&knife).unwrap();
        wrested.holder = Some(b);
        assert!(reach(&e, &run, b) && !reach(&e, &run, a));
        run.scene.items.get_mut(&knife).unwrap().holder = Some(a);
        e.scenes.insert(id, run);
        let drop = MenuKind::Link { action: we_links::ActionId::Drop, target: we_links::Target::Item(knife) };
        for (c, kind) in [(c[0], drop), (c[1], MenuKind::Wait)] {
            e.sessions.get_mut(&c).unwrap().pending = Some(Pending { kind, say: None, to: None });
        }
        e.settle().unwrap();
        let mut run = e.scenes.remove(&id).unwrap();
        assert_eq!(run.scene.items[&knife].holder, None, "dropped");
        run.scene.actors.get_mut(&a).unwrap().pos = Some(Xy::new(6.0, 1.0));
        run.scene.actors.get_mut(&b).unwrap().pos = Some(Xy::new(1.0, 1.0));
        let h = Handle(e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Item(knife)));
        let roles = [(Role::Patient, EntityRef::Thing(h))].into_iter().collect();
        let grasp = Frame { class: ClassId::new("grasp").unwrap(), roles, amount: None };
        for left in [false, true] {
            if left {
                run.scene.actors.remove(&a);
            }
            // The record of a thing dropped by the link: still in his hand.
            e.st.items.get_mut(knife).unwrap().at = hand(a);
            assert!(e.dispatch_free_in(c[1], p[1], &grasp, Some(&run)).done, "left {left}: gaps {:?}", e.st.gaps);
            assert_eq!(e.st.items.get(knife).unwrap().at, hand(b), "left {left}");
        }
    }

    /// A scene of two with free hands but for a knife in the hand of `p[who]`, which the scene has a
    /// copy of; the knife and a place next to that of the scene.
    fn knife_scene(who: usize) -> (Engine<MemStore>, [ControllerId; 2], [PersonId; 2], SceneId, we_core::id::ItemId, PlaceId) {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        let (mut e, c, p, id) = scene(63);
        empty_hands(&mut e, p);
        let holder = ActorId::Person(p[who]);
        let hand = ItemAt::Person { slot: PersonSlot::Hand, holder };
        let spec = SpecKey::new("knife").unwrap();
        let knife = e.st.items.create(&mut e.st.ids, ItemKind::Weapon, spec, 0.3, ItemSize::Small, hand, None);
        let mut run = e.scenes.remove(&id).unwrap();
        for a in p.map(ActorId::Person) {
            run.scene.actors.get_mut(&a).unwrap().hands.fill(None);
        }
        e.load_gear(&mut run.scene, holder);
        assert_eq!(run.scene.items[&knife].holder, Some(holder));
        let here = run.scene.place;
        e.scenes.insert(id, run);
        let away = {
            let (g, _) = e.place_of(p[0]).unwrap();
            let l = g.graph.links.iter().find(|l| l.a == here || l.b == here).unwrap();
            if l.a == here { l.b } else { l.a }
        };
        (e, c, p, id, knife, away)
    }

    /// A heavy thing in both hands that the scene has on the ground: the hand slots of the one who
    /// dropped it are free and name it no more (s11 8.4), and he walks without its weight.
    #[test]
    fn a_two_handed_thing_dropped_in_a_scene_frees_both_hands() {
        let (mut e, _, p, id, thing, _) = knife_scene(1);
        let it = e.st.items.get_mut(thing).unwrap();
        (it.grips, it.mass_kg) = (2, 30.0);
        let acts = Arc::clone(&e.acts);
        let hands = |f: &we_acts::Facts| -> Vec<SlotUse> {
            f.grasp_slots().into_iter().filter(|s| s.kind.is_hand()).map(|s| s.state).collect()
        };
        let key = TargetRef::Item(thing);
        let loaded = e.own_facts(p[1], &acts.catalog, None);
        assert_eq!(hands(&loaded), vec![SlotUse::Holds(key.clone()); 2]);
        assert_eq!(loaded.body.free_hands, 0);

        e.scenes.get_mut(&id).unwrap().scene.items.get_mut(&thing).unwrap().holder = None;
        let dropped = e.own_facts(p[1], &acts.catalog, None);
        assert!(!dropped.entities.contains_key(&key));
        assert_eq!(hands(&dropped), vec![SlotUse::Free; 2]);
        assert_eq!(dropped.body.free_hands, 2);
        let speeds = (loaded.speed().unwrap(), dropped.speed().unwrap());
        assert!(speeds.1 > speeds.0, "{speeds:?}");
    }

    /// `p[1]` is out of the cast; the scene keeps its copies of the things, as when one leaves it.
    fn out_of_cast(e: &mut Engine<MemStore>, p: [PersonId; 2], id: SceneId) {
        let run = e.scenes.get_mut(&id).unwrap();
        run.scene.actors.remove(&ActorId::Person(p[1])).unwrap();
        e.st.people.get_mut(p[1]).unwrap().scene_held = None;
    }

    /// The free act `class` of the controller on a thing.
    fn on_thing(e: &mut Engine<MemStore>, c: ControllerId, class: &str, item: we_core::id::ItemId) -> Frame {
        let h = we_contracts::control::Handle(e.sessions.get_mut(&c).unwrap().handle(HKey::Item(item)));
        let roles = [(Role::Patient, EntityRef::Thing(h))].into_iter().collect();
        Frame { class: ClassId::new(class).unwrap(), roles, amount: None }
    }

    /// A `grasp` from inside the scene is refused for want of reach and leaves the thing where it is.
    fn grasp_is_out_of_reach(e: &mut Engine<MemStore>, c: ControllerId, who: PersonId, id: SceneId, item: we_core::id::ItemId) {
        let grasp = on_thing(e, c, "grasp", item);
        let at = e.st.items.get(item).unwrap().at.clone();
        let run = e.scenes.remove(&id).unwrap();
        let done = e.dispatch_free_in(c, who, &grasp, Some(&run)).done;
        e.scenes.insert(id, run);
        assert!(!done, "taken from {at:?}");
        let refused = e.st.acts.log.last().unwrap().refusal.as_ref().map(|r| r.reason);
        assert_eq!(refused, Some(we_contracts::scales::RefuseReason::ThingNoReach));
        assert_eq!(e.st.items.get(item).unwrap().at, at);
    }

    /// One who is not in the scene takes a thing off its floor in the daily mode and goes away: it is
    /// gone from the scene, and nobody there reaches it any more.
    #[test]
    fn a_thing_an_outsider_carried_off_is_out_of_reach_of_the_scene() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{PersonSlot, PlaceSlot};
        let (mut e, c, p, id, knife, away) = knife_scene(0);
        let b = ActorId::Person(p[1]);
        let floor = ItemAt::Place { slot: PlaceSlot::Place, holder: e.scenes[&id].scene.place, pos: None };
        let now = e.st.now;
        let laid = [Effect::ItemMoved { item: knife, to: floor }];
        e.with_open_gear(|e| e.apply_act_contract(&laid, false, now, "t.contract"));
        assert_eq!(e.scenes[&id].scene.items[&knife].holder, None, "on the floor of the scene");
        out_of_cast(&mut e, p, id);
        let grasp = on_thing(&mut e, c[1], "grasp", knife);
        assert!(e.dispatch_free(c[1], p[1], &grasp).done, "gaps {:?}", e.st.gaps);
        let theirs = ItemAt::Person { slot: PersonSlot::Hand, holder: b };
        assert_eq!(e.st.items.get(knife).unwrap().at, theirs);
        assert!(!e.scenes[&id].scene.items.contains_key(&knife), "the scene has it no more");
        assert!(crate::engine::put(&mut e.st, b, away));
        grasp_is_out_of_reach(&mut e, c[0], p[0], id, knife);
    }

    /// One who left the scene with a thing, laid it down elsewhere in the daily mode and came back
    /// does not have it in his hand again.
    #[test]
    fn a_thing_laid_down_elsewhere_does_not_come_back_with_its_bearer() {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PlaceSlot;
        let (mut e, c, p, id, knife, away) = knife_scene(1);
        let b = ActorId::Person(p[1]);
        out_of_cast(&mut e, p, id);
        assert!(crate::engine::put(&mut e.st, b, away));
        let release = on_thing(&mut e, c[1], "release", knife);
        assert!(e.dispatch_free(c[1], p[1], &release).done, "gaps {:?}", e.st.gaps);
        let there = ItemAt::Place { slot: PlaceSlot::Place, holder: away, pos: None };
        assert_eq!(e.st.items.get(knife).unwrap().at, there);
        e.admit(id, p[1]).unwrap();
        assert!(!e.scenes[&id].scene.actors[&b].holds(knife));
        grasp_is_out_of_reach(&mut e, c[1], p[1], id, knife);
    }

    /// One who left the scene `id` is alone in a second one at `place`, with what he has on him.
    fn second_scene(e: &mut Engine<MemStore>, p: [PersonId; 2], id: SceneId, place: PlaceId) -> SceneId {
        let b = ActorId::Person(p[1]);
        out_of_cast(e, p, id);
        assert!(crate::engine::put(&mut e.st, b, place));
        let role = CastRole { actor: b, tier: CastTier::Lead, side: None, group: None, at_m: None, face_deg: None };
        let spec = SceneSpec {
            key: SceneKey::new("t.elsewhere").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(20),
            cast: vec![role],
            ends: vec![],
            max_moments: 20,
            beats: vec![],
        };
        e.open_scene(spec).unwrap()
    }

    /// The same when he laid it down in another scene, by a free act there or by an effect of its
    /// links (put, throw), at a moment or at the end of that scene: the first scene is brought in step.
    #[test]
    fn a_thing_laid_down_in_another_scene_does_not_come_back_with_its_bearer() {
        use crate::control::{MenuKind, Pending};
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PlaceSlot;
        for way in ["free act", "link at a moment", "link at the end"] {
            let (mut e, c, p, id, knife, away) = knife_scene(1);
            let b = ActorId::Person(p[1]);
            let other = second_scene(&mut e, p, id, away);
            assert!(e.scenes[&other].scene.actors[&b].holds(knife));
            assert_eq!(e.scenes[&id].scene.items[&knife].holder, Some(b), "the first scene keeps its copy");
            let there = ItemAt::Place { slot: PlaceSlot::Place, holder: away, pos: None };
            let kind = if way == "free act" {
                MenuKind::Free { frame: on_thing(&mut e, c[1], "release", knife) }
            } else {
                let put = Effect::ItemMoved { item: knife, to: there.clone() };
                e.scenes.get_mut(&other).unwrap().scene.effects.push(put);
                MenuKind::Wait
            };
            if way != "link at the end" {
                e.sessions.get_mut(&c[1]).unwrap().pending = Some(Pending { kind, say: None, to: None });
                e.settle().unwrap();
                assert_eq!(e.st.items.get(knife).unwrap().at, there, "{way}: gaps {:?}", e.st.gaps);
                assert!(!e.scenes[&id].scene.items.contains_key(&knife), "{way}: the first scene has it no more");
            }
            e.close_scene(other, "t.end", None).unwrap();
            assert_eq!(e.st.items.get(knife).unwrap().at, there, "{way}: gaps {:?}", e.st.gaps);
            assert!(!e.scenes[&id].scene.items.contains_key(&knife), "{way}");
            e.admit(id, p[1]).unwrap();
            assert!(!e.scenes[&id].scene.actors[&b].holds(knife), "{way}");
            grasp_is_out_of_reach(&mut e, c[1], p[1], id, knife);
        }
    }

    /// A thing wrested from one or dropped by him in a scene is no longer his to act on, though the
    /// record still names him: neither in that scene, nor elsewhere once he left it, in the daily mode
    /// or in a second scene. It stays with the one who has it now, or on the floor; unless the one who has it
    /// now is within arm's reach (s11 3.3, the next test).
    #[test]
    fn one_who_lost_a_thing_in_a_scene_cannot_lay_it_down() {
        use crate::control::{MenuKind, Pending};
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PersonSlot;
        use we_core::geo::Xy;
        for (wrested, from) in [
            (true, "the scene"),
            (true, "the daily mode"),
            (true, "a second scene"),
            (false, "the daily mode"),
            (false, "a second scene"),
        ] {
            let case = format!("wrested {wrested}, from {from}");
            let (mut e, c, p, id, knife, away) = knife_scene(1);
            let [a, b] = p.map(ActorId::Person);
            let decide = |e: &mut Engine<MemStore>, c: ControllerId, kind: MenuKind| {
                e.sessions.get_mut(&c).unwrap().pending = Some(Pending { kind, say: None, to: None });
            };
            if wrested {
                // What the fight link leaves of a wrest: the scene's copy and the hands there.
                let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
                scene.items.get_mut(&knife).unwrap().holder = Some(a);
                for (who, x, has) in [(a, 6.0, Some(knife)), (b, 1.0, None)] {
                    let actor = scene.actors.get_mut(&who).unwrap();
                    actor.hands[0] = has;
                    actor.hands[1] = None;
                    actor.pos = Some(Xy::new(x, 1.0));
                }
            } else {
                decide(&mut e, c[0], MenuKind::Wait);
                decide(&mut e, c[1], MenuKind::Link { action: we_links::ActionId::Drop, target: we_links::Target::Item(knife) });
                e.settle().unwrap();
            }
            let has = wrested.then_some(a);
            assert_eq!(e.scenes[&id].scene.items[&knife].holder, has, "{case}");
            let recorded = ItemAt::Person { slot: PersonSlot::Hand, holder: b };
            assert_eq!(e.st.items.get(knife).unwrap().at, recorded, "{case}: the links leave the record alone");
            let cat = Arc::clone(&e.acts);
            let facts = e.own_facts(p[1], &cat.catalog, None);
            assert!(!facts.entities.contains_key(&TargetRef::Item(knife)), "{case}");
            assert_eq!(facts.body.free_hands, 2, "{case}");
            let release = on_thing(&mut e, c[1], "release", knife);
            match from {
                "the scene" => {
                    decide(&mut e, c[0], MenuKind::Wait);
                    decide(&mut e, c[1], MenuKind::Free { frame: release });
                    e.settle().unwrap();
                }
                "the daily mode" => {
                    out_of_cast(&mut e, p, id);
                    assert!(crate::engine::put(&mut e.st, b, away));
                    assert!(!e.dispatch_free(c[1], p[1], &release).done, "{case}");
                }
                _ => {
                    second_scene(&mut e, p, id, away);
                    decide(&mut e, c[1], MenuKind::Free { frame: release });
                    e.settle().unwrap();
                }
            }
            let last = e.st.acts.log.last().unwrap();
            assert_eq!(last.actor, b, "{case}");
            let why = last.refusal.as_ref().map(|r| r.reason);
            assert_eq!(why, Some(we_contracts::scales::RefuseReason::ThingNotHeld), "{case}");
            assert_eq!(e.st.items.get(knife).unwrap().at, recorded, "{case}");
            let scene = &e.scenes[&id].scene;
            assert_eq!(scene.items.get(&knife).map(|x| x.holder), Some(has), "{case}: it stays where the scene has it");
            assert_eq!(scene.actors[&a].holds(knife), wrested, "{case}");
        }
    }

    /// A thing in the hand of somebody within arm's reach can be grasped (s11 3.3: held, or in reach and
    /// grabbable), so the one it was wrested from can lay it down out of that hand: it is on the floor of
    /// the scene, in the record and in the scene's copy, and the hand is empty.
    #[test]
    fn one_who_lost_a_thing_lays_it_down_out_of_a_hand_in_reach() {
        use crate::control::{MenuKind, Pending};
        use we_contracts::items::ItemAt;
        use we_contracts::scales::PlaceSlot;
        use we_core::geo::Xy;
        let (mut e, c, p, id, knife, _) = knife_scene(1);
        let [a, b] = p.map(ActorId::Person);
        let here = {
            let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
            scene.items.get_mut(&knife).unwrap().holder = Some(a);
            for (who, x, has) in [(a, 6.0, Some(knife)), (b, 6.5, None)] {
                let actor = scene.actors.get_mut(&who).unwrap();
                actor.hands[0] = has;
                actor.hands[1] = None;
                actor.pos = Some(Xy::new(x, 1.0));
            }
            scene.place
        };
        let release = on_thing(&mut e, c[1], "release", knife);
        for (who, kind) in [(c[0], MenuKind::Wait), (c[1], MenuKind::Free { frame: release })] {
            e.sessions.get_mut(&who).unwrap().pending = Some(Pending { kind, say: None, to: None });
        }
        e.settle().unwrap();
        let last = e.st.acts.log.last().unwrap();
        assert_eq!((last.actor, last.ok, &last.refusal), (b, true, &None));
        let at = &e.st.items.get(knife).unwrap().at;
        assert!(matches!(at, ItemAt::Place { slot: PlaceSlot::Place, holder, .. } if *holder == here), "{at:?}");
        let scene = &e.scenes[&id].scene;
        assert_eq!(scene.items[&knife].holder, None);
        assert!(!scene.actors[&a].holds(knife) && !scene.actors[&b].holds(knife));
    }

    /// One who left the scene where a thing was wrested from him or dropped by him does not bring it
    /// along, though the record still names him: not into a second scene, and not back into the first,
    /// where it stays with the one who has it, or on the floor.
    #[test]
    fn one_who_lost_a_thing_in_a_scene_does_not_bring_it_along() {
        for wrested in [true, false] {
            for back in [false, true] {
                let case = format!("wrested {wrested}, back {back}");
                let (mut e, _, p, id, knife, away) = knife_scene(1);
                let [a, b] = p.map(ActorId::Person);
                let has = wrested.then_some(a);
                // What the links leave of a wrest or a drop: the scene's copy and the hands there.
                let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
                scene.items.get_mut(&knife).unwrap().holder = has;
                scene.actors.get_mut(&a).unwrap().hands[0] = has.map(|_| knife);
                let now_in = if back {
                    out_of_cast(&mut e, p, id);
                    e.admit(id, p[1]).unwrap();
                    id
                } else {
                    let other = second_scene(&mut e, p, id, away);
                    assert!(!e.scenes[&other].scene.items.contains_key(&knife), "{case}");
                    other
                };
                assert!(!e.scenes[&now_in].scene.actors[&b].holds(knife), "{case}");
                assert_eq!(e.st.items.get(knife).unwrap().at.holder_actor(), Some(b), "{case}: the record");
                let first = &e.scenes[&id].scene;
                assert_eq!(first.items[&knife].holder, has, "{case}");
                assert_eq!(first.actors[&a].holds(knife), wrested, "{case}");
            }
        }
    }

    /// A long act broken off by the end of its scene can still change a thing another open scene has a
    /// copy of: the mishap of a failed one stands (s11 3.10), and that scene sees it.
    #[test]
    fn a_long_act_broken_off_by_the_end_of_its_scene_reaches_the_other_scenes() {
        use we_contracts::scales::{FrameSource, ItemState};
        let (mut e, _, p, id, knife, away) = knife_scene(1);
        let b = ActorId::Person(p[1]);
        let other = second_scene(&mut e, p, id, away);
        let frame = ActFrame { cls: ClassId::new("sweep").unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Free };
        let plan = we_acts::Plan { frame, steps: vec![] };
        let breaks = we_acts::ActEffect::StateChange { entity: TargetRef::Item(knife), from: None, to: StateKey::new("apart").unwrap() };
        let now = e.st.now;
        let pid = e.st.acts.start_process(&mut e.st.ids, b, plan, 90.0, Some(away), vec![breaks], FamilyId::core(), we_contracts::simple::SimpleValue::NULL, now);
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.done_s = 1.0;
        run.degree = Some(we_core::scale::Degree::Fumble);
        assert_eq!(e.scenes[&id].scene.items[&knife].state, ItemState::Whole);
        e.close_scene(other, "t.end", None).unwrap();
        assert_eq!(going(&e, p[1]), 0);
        assert_eq!(e.st.items.get(knife).unwrap().state, ItemState::Broken, "gaps {:?}", e.st.gaps);
        assert_eq!(e.scenes[&id].scene.items[&knife].state, ItemState::Broken);
    }

    /// How many distinct gaps of a code the world state has seen.
    fn gaps(e: &Engine<MemStore>, code: &str) -> usize {
        e.st.gaps.seen().filter(|(c, _)| c.as_str() == code).count()
    }

    #[test]
    fn a_made_record_without_its_item_is_a_gap_and_leaves_the_store() {
        let (mut e, _, p, _) = scene(63);
        let by = ActorId::Person(p[0]);
        let place = e.st.whereabouts.place_of(by).unwrap();
        let kind = SpecKey::new("food.bread").unwrap();
        let rec = |n: u64| we_acts::system::MadeRec {
            by,
            key: we_acts::outcome::MadeKey { n, k: 0 },
            kind: kind.clone(),
            at: Some(place),
        };
        // Made with its item in the same contract: no gap.
        e.st.acts.made.push(rec(1));
        let item = Effect::ItemMade {
            spec: ThingSpec {
                spec: kind.clone(),
                kind: ItemKind::Food,
                mass_kg: 0.5,
                from: vec![],
                state: Default::default(),
            },
            by,
            at: place,
        };
        let now = e.st.now;
        let breads = |e: &Engine<MemStore>| e.st.items.iter().filter(|it| it.spec == kind).count();
        e.apply_act_contract(std::slice::from_ref(&item), false, now, "t.contract");
        assert_eq!(gaps(&e, "t.contract"), 0);
        assert_eq!(gaps(&e, "world.acts.made_lost"), 0);
        assert!(e.st.acts.made.is_empty());
        assert_eq!(breads(&e), 1, "the contract made the bread");
        // Staged on a material family: the residue makes the thing and the contract does not make
        // it again. No thing is lost, also when the contract has no ItemMade (reaped sheaves are
        // made of no thing with a mass).
        for contract in [&[item][..], &[]] {
            e.st.acts.made.push(rec(3));
            e.apply_act_contract(contract, true, now, "t.contract");
            assert_eq!(breads(&e), 1, "no second bread from the contract");
            assert_eq!(gaps(&e, "world.acts.made_lost"), 0);
            assert!(e.st.acts.made.is_empty());
        }
        // Made with no item (no mass known): a recorded gap, and the record does not pile up.
        e.st.acts.made.push(rec(2));
        e.apply_act_contract(&[], false, now, "t.contract");
        assert_eq!(gaps(&e, "world.acts.made_lost"), 1);
        assert!(e.st.acts.made.is_empty());
    }

    /// Two long acts end in one moment: the acts store has the made records of both before the first
    /// is settled. The one whose residue makes its thing hides no loss of the other, whichever is first.
    #[test]
    fn long_acts_that_end_together_settle_their_own_made_records() {
        use we_contracts::scales::FrameSource;
        for staged_first in [true, false] {
            let (mut e, _, p, _) = scene(63);
            let now = e.st.now;
            let mut reports = Vec::new();
            for (k, who) in p.into_iter().enumerate() {
                let by = ActorId::Person(who);
                let n = 900 + k as u64;
                let staged = (k == 0) == staged_first;
                let frame = ActFrame { cls: ClassId::new("sweep").unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Free };
                let plan = we_acts::Plan { frame, steps: vec![] };
                let pid = e.st.acts.start_process(&mut e.st.ids, by, plan, 90.0, None, Vec::new(), FamilyId::core(), we_contracts::simple::SimpleValue::NULL, now);
                let run = e.st.acts.processes.get_mut(&pid).unwrap();
                (run.n, run.state) = (n, ProcState::Done);
                if staged {
                    e.acts_ext.staged_procs.insert(pid);
                }
                e.st.acts.made.push(we_acts::system::MadeRec {
                    by,
                    key: we_acts::outcome::MadeKey { n, k: 0 },
                    kind: SpecKey::new(if staged { "sheaves" } else { "mixture" }).unwrap(),
                    at: None,
                });
                reports.push(ProcessReport {
                    id: pid,
                    actor: by,
                    state: ProcState::Done,
                    refused: None,
                    feel: we_contracts::scales::Feel::Done,
                    effects: Vec::new(),
                    contract: Vec::new(),
                    events: Vec::new(),
                    noticed: Vec::new(),
                });
            }
            for rep in &reports {
                e.settle_long_act(rep, None, now, "t.contract");
            }
            let lost: Vec<&str> = e.st.gaps.seen().filter(|(c, _)| c.as_str() == "world.acts.made_lost").filter_map(|(_, s)| s).collect();
            assert!(matches!(lost[..], [one] if one.contains("made mixture")), "staged first {staged_first}: {lost:?}");
            assert!(e.st.acts.made.is_empty());
        }
    }
}
