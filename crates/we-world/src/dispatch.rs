//! The family dispatcher and registry (w2 3.14): one catalogue over the twelve act families,
//! a fixed priority order, and the route of a free act frame to the family that owns its class.
mod course;
mod elements;
mod elements_typed;
mod ground;
mod judge_free;
mod residue;
mod row_store;
mod social;
mod social_way;
#[cfg(test)]
mod tests_elements;
#[cfg(test)]
mod tests_every_act;
#[cfg(test)]
mod tests_typed;
mod typed;

pub(crate) use residue::SocialEnd;
pub use residue::{clock_s, due_instant, fact_key, ActsExt, HeldSocial, MASS_EPS_KG};
pub use social::{Ask, Offer};
pub use typed::SUN_LUX;

use crate::control::HKey;
use crate::engine::Engine;
use crate::events::WorldEvent;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_acts::{ActFamily, ActsCatalog, Families, FamilyId, ProcState, ProcessReport, ProcessWorld};
use we_acts_material::family::MaterialFamily;
use we_acts_social::family::SocialFamily;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{
    ActFacts, ActFrame, EntityFacts, GraspSlot, RoleFill, SlotKind, SlotUse, SpeciesCaps, Unbound,
};
use we_contracts::control::{EntityRef, Frame};
use we_contracts::keys::{ClassId, ControllerId, ProcessId, PropKey, StateKey};
use we_contracts::scales::{EntityKind, Feel, RefuseReason};
use we_contracts::simple::SimpleValue;
use we_contracts::world::{SpeciesProfile, FINE_GRIP};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};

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
        reg.material = reg
            .material
            .into_iter()
            .map(|m| m.with_root(root))
            .collect();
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
    /// The free classes of the catalogue in dispatch order (`free_classes`), without the `shut` ones.
    pub classes: Vec<ClassId>,
    /// \[NEW\] The classes that promise what nothing in the world can carry out: refused with `NoOutcome`.
    pub shut: BTreeSet<ClassId>,
}

impl ActsSetup {
    /// The standard registry of a world (family dice keyed under its seed, `FamilyRegistry::
    /// seeded`) and its catalogue; an error of either is the error of the setup.
    pub fn standard(seed: we_core::id::WorldSeed) -> Result<ActsSetup, String> {
        let registry = FamilyRegistry::seeded(seed)?;
        let catalog = registry.catalog()?;
        let shut = row_store::shut_classes();
        let mut classes = free_classes(&catalog);
        classes.retain(|c| !shut.contains(c));
        Ok(ActsSetup {
            registry,
            catalog,
            classes,
            shut,
        })
    }

    /// Hands the stored family states of `store` to the adapters ('SimpleValue::NULL' when
    /// none is stored), for the calls that read them outside the acts store's own hooks (the
    /// staging and role binding of a free act).
    pub fn load_states(&self, store: &we_acts::ActsStore) {
        for m in &self.registry.material {
            let id = we_acts::ActFamily::id(m);
            we_acts::ActFamily::load_state(
                m,
                store.family_state.get(&id).unwrap_or(&SimpleValue::NULL),
            );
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
        self.registry
            .material
            .iter()
            .filter_map(MaterialFamily::take_state_fault)
            .collect()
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
    ///
    /// `manner`: how the controller has him do it; read by the classes that take one (`takes_manner`).
    pub(crate) fn dispatch_free(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        manner: Option<we_contracts::scales::Manner>,
    ) -> FreeRun {
        self.with_open_gear(|e| e.dispatch_free_in(c, person, frame, None, manner))
    }

    /// What the species of a person can do (s11 3.4 species card): from its profile in the world's
    /// biosphere ([`species_caps`], found by the rule the scenes share,
    /// `population::native_profile`); the template human, a person without a species and a bare
    /// world (no biosphere to read) have the human card. A species the biosphere of the world does
    /// not list is a gap.
    fn species_caps_of(&self, person: PersonId, gaps: &mut Gaps) -> SpeciesCaps {
        let card = we_links::population::native_profile(&self.st, &self.or, person)
            .map(|p| p.map_or_else(we_acts::human_caps, species_caps));
        card.unwrap_or_else(|g| {
            gaps.push(g);
            we_acts::human_caps()
        })
    }

    /// The read-only facts of a person for the act pipeline (w2 3.14, s11 Facts): the abilities of
    /// the species ([`species_caps`]), the reference human adjusted by the body (consciousness,
    /// sleep, posture, fatigue, pain, cold and hurt hands, the grasp slots, the manual-work factor
    /// and the walking speed), the needs, the place (indoors, light, rain, wind, a fire), the skill
    /// levels of the sheet and the things the person holds.
    ///
    /// The fires and the matter near him are read as they were last brought to (`own_facts` does that first). A fire that
    /// burns with a flame at the place gives it the prop `fire`, for a new act and for the re-check of a long one alike.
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
    /// hand slots. The walking speed is under the whole load (`we_sim::gear::gear_kg`): the things on
    /// him with the water soaked into them and what lies inside them, and the counted goods.
    ///
    /// `consent` stays empty: the world keeps no record of who asked for or permitted an act.
    ///
    /// Without the things that were dropped or wrested from him in an open scene (`moved_copy`): the record still has them
    /// on him, but he can no longer act on them as his own, the hands that held them are free and he does not carry them.
    /// What lies inside such a thing went with it. `put_by`: things he puts away before he begins, as if they were gone too.
    /// In a scene his load and the light on him are those of the scene.
    pub(super) fn facts_now(
        &self,
        person: PersonId,
        cat: &ActsCatalog,
        scene: Option<&crate::scene::SceneRun>,
        put_by: &[ItemId],
        gaps: &mut Gaps,
    ) -> we_acts::Facts {
        let actor = ActorId::Person(person);
        let gone: BTreeSet<ItemId> = self
            .st
            .items
            .on(actor)
            .into_iter()
            .filter(|it| put_by.contains(&it.id) || self.moved_copy(it, scene).is_some())
            .map(|it| it.id)
            .collect();
        let scene_kg = scene.map(|run| run.scene.load_kg(&self.st, actor));
        let mut act: ActFacts = we_acts::human_facts();
        act.species = self.species_caps_of(person, gaps);
        let now = self.st.now;
        // The things in the hands, in id order, each once per hand it takes (its grips,
        // s09 3.18 hands_used; at least one, as the scene counts them, w3 3.13).
        let mut in_hands: Vec<ItemId> = Vec::new();
        let lost_kg: f64 = gone
            .iter()
            .filter_map(|id| self.st.items.get(*id))
            .map(|it| we_space::items::load_kg(it) + self.st.items.contents_kg(it.id))
            .sum();
        let carried_kg = scene_kg
            .unwrap_or_else(|| (we_sim::gear::gear_kg(&self.st, person) - lost_kg).max(0.0));
        for it in self.st.items.on(actor) {
            if gone.contains(&it.id) {
                continue;
            }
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
            // What he can carry, by the law of the body under the pull of this world. A heavier thing is refused.
            act.body.lift_kg = Some(b.hold_limits(self.or.gravity_ms2(), &ctx, p).carry_kg);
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
            lost = hands.map(|h| hand_lost(&b.wounds, &b.lost_parts, h));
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
            let here = self.here_now(person);
            act.place.id = here;
            if let (Some(g), Some(h)) = (self.graphs.get(&p.core.site), here) {
                act.place.indoors = g.indoors(h);
            }
            // What the place is made of (ground to dig, water to draw), and the fire on it.
            let lies = here.and_then(|h| self.graphs.get(&p.core.site)?.place(h));
            if let Some(pl) = lies {
                let tags: Vec<&str> = pl.tags.iter().map(PropKey::as_str).collect();
                act.place.props = cat.place_props(Some(pl.kind), Some(pl.medium), &tags, &[]);
            }
            if self.lit_fire_at(here).is_some() {
                act.place.props.extend(PropKey::new(FIRE_PROP).ok());
            }
            // The light at the place, the same the observation and the scene have.
            let lux = self.lux_at(p.core.site, here);
            // [NEW] [unverified] Enough light for hand work: 10 lx (deep civil twilight reads
            // about 3 lx, a lit room 100 lx and more), by the eyes of his own species.
            // Unknown light is not enough light (gaps are never guessed); the caller records the gap.
            act.place.lux = lux;
            act.place.lux_ok = self.light_enough(person, lux);
            if let Some(w) = we_sim::sky::outside_weather(&self.st, &self.or, p.core.site, now) {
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
            // Nobody, or a person without a body: no skills to read. What makes no sheet the attempt tells.
            Ok(None) | Err(_) => {}
        }
        for it in self.st.items.on(actor) {
            if gone.contains(&it.id) {
                continue;
            }
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                // Carrying a thing does not make it his: owner and mine come from the item record.
                let held = slot == we_contracts::scales::PersonSlot::Hand;
                match thing_facts(
                    cat,
                    it,
                    self.open_state(&TargetRef::Item(it.id)),
                    self.st.attached.contains(&it.id),
                    actor,
                    held,
                    true,
                ) {
                    Ok(f) => {
                        act.entities.insert(TargetRef::Item(it.id), f);
                    }
                    Err(e) => note(gaps, "world.dispatch.thing", e),
                }
            }
        }
        // s11 8.4: the hand slots name what they hold; a thing whose facts could not be built
        // still fills its hand (busy). A lost hand holds nothing: the things are in the others.
        let mut gripped = in_hands.into_iter().map(TargetRef::Item);
        let mut slots = Vec::with_capacity(3);
        act.body.free_hands = 0;
        for (kind, lost) in hands
            .into_iter()
            .zip(lost)
            .take(usize::from(act.species.hands))
        {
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
        if let Some(run) = scene {
            act.place.lux = self.scene_lux(run, actor);
            act.place.lux_ok = self.light_enough(person, act.place.lux);
        }
        act
    }

    /// The facts of an act outside a scene, for the tests.
    #[cfg(test)]
    pub(crate) fn act_facts(&mut self, person: PersonId, cat: &ActsCatalog) -> we_acts::Facts {
        self.own_facts(person, cat, None)
    }
}

/// Whether an act is nothing but going somewhere (every step of its plan is `move_self`), so that it needs a goal. A step
/// aside and a stretch swum are moves in place.
fn is_going(cat: &ActsCatalog, cls: &ClassId) -> bool {
    use we_acts_social::motion::{class, MCls, PaceKind};
    let plan = cat
        .class(cls)
        .map(|c| c.plan.as_slice())
        .unwrap_or_default();
    let motion = cls
        .as_str()
        .strip_prefix("motion.")
        .and_then(MCls::from_key);
    let led = motion.is_none_or(|m| {
        m == MCls::Travel || matches!(class(m).pace, PaceKind::Loco | PaceKind::Sneak)
    });
    led && !plan.is_empty() && plan.iter().all(|s| s.prim == we_acts::Prim::MoveSelf)
}

/// The world as the day upkeep of the act families sees it (`we_acts::DailyWorld`): the day
/// weather of a place is the mean temperature of the 24 weather hours of that standard day, and the
/// water that reached its soil in them: the rain and what melted of the snow lying there, at the site the
/// place belongs to (`open_site`). A place that is no open place of a site, or a day the weather
/// oracle does not know, is unknown (and remembered in `misses`). The wild animals are those of the
/// country around the site (`Engine::game_at`).
struct DayWorld<'a, S: EventStore> {
    eng: &'a Engine<S>,
    /// The sites of the places asked for so far: a catch-up asks for each of them every day.
    sites: std::cell::RefCell<BTreeMap<PlaceId, Option<SiteId>>>,
    /// The 24 weather hours of the last day asked for, by site: its plots share them.
    hours: std::cell::RefCell<BTreeMap<SiteId, (i64, HourRows)>>,
    misses: std::cell::RefCell<BTreeSet<String>>,
}

/// The weather hours of a day, shared by the plots of a site; None = the weather does not know them all.
type HourRows = Option<std::rc::Rc<Vec<HourRow>>>;
/// A weather hour and the sunlight above the air in it over that of the Earth.
type HourRow = (we_environ::weather::WeatherHour, f64);

/// What a scene moment supplies to the long acts of its cast: per actor his facts now (None =
/// no re-check) and how the others perceive him.
struct ProcWorld {
    rows: BTreeMap<ActorId, (Option<we_acts::Facts>, Vec<we_acts::notice::ObserverView>)>,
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
    /// What the actor feels of it (s11 3.9): `Refused` only when nothing was tried, `Going` for a long act and for
    /// food that is still in the heat, of which nobody knows yet how it will be.
    /// A failed roll is a `Partial`, `Spoiled` or `Hurt` one: it was tried, and it took its time.
    pub feel: Feel,
    /// Why the act was refused: the reason of the act pipeline; for a way `BodyPosture` (his body cannot
    /// walk it), `PlaceNoRoad` (nobody knows the road), `PlaceLocked`, `ExitByLeave` (out of a scene),
    /// `LawCustody` for a way out of custody and `BodyHeld` when somebody holds him; what the other party
    /// or the world has no answer for (`ActWay`); `World` when the engine itself is broken. None = not
    /// refused, or a failed roll.
    pub refusal: Option<RefuseReason>,
    /// How it came out: the degree of the roll, or that of the end when something else decided it (the game fled, the
    /// core stayed raw); None = nothing was rolled, or the end is still to come.
    pub degree: Option<we_contracts::scales::Degree>,
    /// Refused because it leads out of the running scene, which only the Leave move does.
    pub by_leave: bool,
}

/// \[NEW\] [unverified] Light enough for hand work, lx.
pub const LUX_OK: f64 = 10.0;
/// \[NEW\] [unverified] Wind from which the place counts as windy for acts, m/s (Beaufort 5,
/// fresh breeze, 8.0-10.7 m/s).
pub const WINDY_M_S: f64 = 8.0;

#[cfg(test)]
pub(crate) mod tests;

/// The break-offs of a long act that need the engine's inner state to set up (s11 3.10, w3
/// 3.12 step 4, 3.14): an actor who can no longer act, one who dies, one who leaves by schedule;
/// and the settling of what an act made.
#[cfg(test)]
mod long_act_tests;

mod free_acts;
pub(crate) use course::piece_g;
use free_acts::*;
pub(crate) use judge_free::May;
use judge_free::{note, Gaps, ReadyAct, See};
pub(crate) use social_way::{is_fight_move, ActTerms, ActWay, PURSUE};

mod care;
mod world_verb;
pub(crate) use care::care_class;
pub(crate) use world_verb::VerbAsk;

mod long_acts;

mod world_facts;
pub use world_facts::*;
