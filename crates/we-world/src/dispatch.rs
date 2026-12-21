//! The family dispatcher and registry (w2 3.14): one catalogue over the twelve act families,
//! a fixed priority order, and the route of a free act frame to the family that owns its class.
mod residue;
mod social;
mod typed;
#[cfg(test)]
mod tests_typed;

pub use residue::{clock_s, due_instant, fact_key, ActsExt, MASS_EPS_KG};
pub use typed::{food_state_of, spoiled_from, SUN_LUX};

use crate::control::HKey;
use crate::engine::Engine;
use crate::events::WorldEvent;
use std::collections::BTreeMap;
use std::sync::Arc;
use we_acts::{ActFamily, ActsCatalog, Families, FamilyId};
use we_acts_material::family::MaterialFamily;
use we_acts_social::family::SocialFamily;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFacts, ActFrame, EntityFacts, RoleFill};
use we_contracts::control::{EntityRef, Frame};
use we_contracts::keys::{ClassId, ControllerId, StateKey};
use we_contracts::scales::EntityKind;
use we_core::id::{ActorId, PersonId};
use we_core::record::EventStore;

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
/// sound only while the adapters hold nothing past one act: the world stages typed facts right
/// before an attempt and takes the residue and outcomes right after it (spec-acts ACTS-1), and
/// it never stages land acts nor ticks the land store (`MaterialFamily::daily_to`). Whoever
/// wires the land store must save it with the world state (spec-acts ACTS-10), not leave it
/// in this cache. The dispatcher checks this after every free act (`held_state`) and records
/// the gap `world.dispatch.held_state` when an adapter keeps something a save would lose.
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

    /// What the adapters keep that the snapshot does not hold: staged facts, undrained
    /// residues and typed runs, a land store with anything in it. One line per family that
    /// keeps something, in registry order; empty while the cache is sound.
    pub fn held_state(&self) -> Vec<String> {
        let mut out = Vec::new();
        for m in &self.registry.material {
            let mut parts = Vec::new();
            if m.staged_len() > 0 {
                parts.push(format!("{} staged", m.staged_len()));
            }
            if m.residue_len() > 0 {
                parts.push(format!("{} residues", m.residue_len()));
            }
            if !m.land_is_empty() {
                parts.push("land store".to_string());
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
    /// Returns (done, minutes, verb).
    pub(crate) fn dispatch_free(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> (bool, i64, String) {
        let r = self.dispatch_free_in(c, person, frame, None);
        (r.done, r.minutes, r.verb)
    }

    /// The read-only facts of a person for the act pipeline (w2 3.14, s11 Facts): the reference
    /// human adjusted by the body (consciousness, sleep, posture, fatigue, pain, cold and hurt
    /// hands, free hands after what is held), the needs, the place (indoors, light, rain, wind),
    /// the skill levels of the sheet and the things the person holds.
    ///
    /// A thing's facts are those of its item record (s11 3.8): its spec as the word, its mass,
    /// owner and state, and its props as the union the catalogue gives for its kind, word and state.
    pub(crate) fn act_facts(&mut self, person: PersonId, cat: &ActsCatalog) -> we_acts::Facts {
        let actor = ActorId::Person(person);
        let mut facts = we_acts::Facts::human();
        let mut act: ActFacts = facts.act.clone();
        let now = self.st.now;
        let in_hands = self
            .st
            .items
            .on(actor)
            .iter()
            .filter(|it| {
                matches!(
                    it.at,
                    we_contracts::items::ItemAt::Person {
                        slot: we_contracts::scales::PersonSlot::Hand,
                        ..
                    }
                )
            })
            .count();
        if let Some(b) = self.st.people.get(person).and_then(|p| p.body.as_ref()) {
            let ctx = self.st.step_ctx(person, now);
            let nv = b.needs_view(&ctx, &self.or.body);
            act.body.pain = crate::observe::pain01(b.pain);
            act.body.asleep = b.asleep();
            act.body.conscious = b.vit.alive && b.vit.conscious();
            act.body.posture = coarse_posture(b.posture, b.water.in_water);
            act.body.tired = nv.exhausted.min(4);
            let signs = we_body::signs::own_signs(b, &ctx, &self.or.body);
            act.body.cold_hands = signs.contains(&we_contracts::body::OwnSign::HandsNumb);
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
        act.body.free_hands = act.body.free_hands.saturating_sub(in_hands.min(2) as u8);
        if let Some(p) = self.st.people.get(person) {
            let here = self.st.whereabouts.place_of(actor);
            act.place.id = here;
            if let (Some(g), Some(h)) = (self.graphs.get(&p.core.site), here) {
                act.place.indoors = g.indoors(h);
            }
            let lux = self.lux_of(p.core.site, now);
            // Indoors by the 2 % daylight factor of a windowed room (crate::surround::DF_WINDOW).
            let lux = lux.map(|l| {
                if act.place.indoors {
                    l * crate::surround::DF_WINDOW
                } else {
                    l
                }
            });
            // [NEW] [unverified] Enough light for hand work: 10 lx (deep civil twilight reads
            // about 3 lx, a lit room 100 lx and more).
            // Unknown light is not enough light (gaps are never guessed); the caller records the gap.
            act.place.lux_ok = lux.is_some_and(|l| l >= LUX_OK);
            if let Some(w) =
                we_sim::sky::outside_env(&self.st, &self.or, p.core.site, now).map(|w| w.0)
            {
                act.place.rain = !act.place.indoors && w.precip_mm_h > 0.0;
                act.place.wind = !act.place.indoors && w.wind_m_s >= WINDY_M_S;
            }
        }
        if let Some(sheet) = we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            for (k, v) in &sheet.memory.skills {
                act.skills.insert(*k, f64::from(*v));
            }
        }
        let mut bad = Vec::new();
        for it in self.st.items.on(actor) {
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                // Carrying a thing does not make it his: owner and mine come from the item record.
                let held = slot == we_contracts::scales::PersonSlot::Hand;
                match thing_facts(cat, it, actor, held, true) {
                    Ok(f) => {
                        act.entities.insert(TargetRef::Item(it.id), f);
                        facts.item_kinds.insert(TargetRef::Item(it.id), it.kind);
                    }
                    Err(e) => bad.push(e),
                }
            }
        }
        for e in bad {
            self.gap("world.dispatch.thing", e);
        }
        facts.act = act;
        facts
    }

    /// The free act of a person, inside a scene when `scene` is given (w3 3.12 step 4 "free
    /// act"): the step length bounds the act, the scene cast are its observers (with the levels
    /// at which each perceives the actor this moment) and an actor out of arm's reach is not in
    /// reach of the act.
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
            minutes: 1,
            seconds: 0.0,
            verb,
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
        let mut facts = self.act_facts(person, cat);
        if let Some(p) = self.st.people.get(person) {
            let site = p.core.site;
            if self.lux_of(site, self.st.now).is_none() {
                self.gap("world.dispatch.lux", format!("{site:?}: light unknown, taken as dark"));
            }
        }
        let mut act: ActFacts = facts.act.clone();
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
                    unbound.push(crate::scene::kind_code(role));
                    continue;
                }
            };
            let reach = match (&id, scene) {
                (TargetRef::Actor(a), Some(run)) if *a != actor => run
                    .scene
                    .dist(actor, *a)
                    .is_none_or(|d| d <= crate::stage::ARM_REACH_M),
                _ => true,
            };
            if act.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                roles.insert(*role, RoleFill::Entity(id.clone()));
                continue;
            }
            if let TargetRef::Item(i) = id {
                // A thing named by a role has the facts of its item record (s11 3.8).
                let Some(it) = self.st.items.get(i) else {
                    self.gap("world.dispatch.item", format!("{i:?}: named by a role, not in the item registry"));
                    unbound.push(crate::scene::kind_code(role));
                    continue;
                };
                match thing_facts(cat, it, actor, false, reach) {
                    Ok(f) => {
                        act.entities.insert(id.clone(), f);
                        facts.item_kinds.insert(id.clone(), it.kind);
                        roles.insert(*role, RoleFill::Entity(id));
                    }
                    Err(e) => {
                        self.gap("world.dispatch.thing", e);
                        unbound.push(crate::scene::kind_code(role));
                    }
                }
                continue;
            }
            act.entities.insert(
                id.clone(),
                EntityFacts {
                    kind,
                    words: Vec::new(),
                    props: Vec::new(),
                    reach,
                    held: false,
                    mass_kg: None,
                    owner: None,
                    state: None,
                    mine: false,
                },
            );
            roles.insert(*role, RoleFill::Entity(id));
        }
        facts.act = act;
        let mut af = ActFrame {
            cls: frame.class.clone(),
            lemma: None,
            roles,
            unbound,
            source: we_contracts::scales::FrameSource::Free,
        };
        let fam_id = reg.route(cat, &frame.class);
        let family = fam_id
            .as_ref()
            .map(family_key)
            .unwrap_or_else(|| "core".to_string());
        let now = self.st.now;
        // A new act: the actor has left any attended work still in progress.
        self.acts_ext.router.cancel(actor);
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
        if let Some(sheet) = we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            sheets.insert(actor, sheet);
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
        let report = self
            .st
            .acts
            .attempt(&ctx, &mut self.st.ids, actor, &facts, &af);
        let done = report.observation.done;
        let seconds = report.ledger.seconds;
        let mut contract = report.contract.clone();
        if matches!(staged, residue::Staged::Material { .. }) {
            // The things a staged act makes come with their mass and food state in the residue.
            contract.retain(|e| !matches!(e, we_contracts::effect::Effect::ItemMade { .. }));
        }
        if !contract.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, &contract, None, now) {
                Ok(ev) => self.log_sim(ev),
                Err(e) => self.gap("world.dispatch.effects", e.to_string()),
            }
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
        let held = acts.held_state();
        if !held.is_empty() {
            self.gap("world.dispatch.held_state", format!("{verb}: {}", held.join("; ")));
        }
        let minutes = if seconds.is_finite() && seconds > 0.0 {
            (seconds / 60.0).ceil() as i64
        } else {
            1
        };
        FreeRun {
            done,
            minutes,
            seconds: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
            verb,
        }
    }
}

/// The act facts of a thing from its item record (s11 3.8): the spec is its word, the props are the
/// catalogue union over its kind, word and state ("whole" adds none), the mass and the owner are
/// the record's, and it is `mine` when `actor` owns it. `held`: it is in the actor's hand.
/// Err: the item state has no valid state key.
pub(crate) fn thing_facts(
    cat: &ActsCatalog,
    it: &we_contracts::items::Item,
    actor: ActorId,
    held: bool,
    reach: bool,
) -> Result<EntityFacts, String> {
    let words = vec![it.spec.as_str().to_string()];
    let state = match it.state {
        we_contracts::scales::ItemState::Whole => None,
        s => Some(StateKey::new(s.key()).map_err(|e| format!("{:?} state {}: {e}", it.id, s.key()))?),
    };
    let props = cat.thing_props(Some(it.kind), &words, state.as_ref(), &[]);
    Ok(EntityFacts {
        kind: EntityKind::Thing,
        words,
        props,
        reach,
        held,
        mass_kg: Some(it.mass_kg),
        owner: it.owner,
        state,
        mine: it.owner == Some(actor),
    })
}

/// The result of a free act through the dispatcher.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FreeRun {
    pub done: bool,
    /// Whole minutes charged (at least 1).
    pub minutes: i64,
    /// Seconds the act takes (0 when unknown).
    pub seconds: f64,
    pub verb: String,
}

/// \[NEW\] [unverified] Light enough for hand work, lx.
pub const LUX_OK: f64 = 10.0;
/// \[NEW\] [unverified] Wind from which the place counts as windy for acts, m/s (Beaufort 5,
/// fresh breeze, 8.0-10.7 m/s).
pub const WINDY_M_S: f64 = 8.0;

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
mod tests {
    use super::*;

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
        let ids: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in ids {
            if let Some(it) = e.st.items.get_mut(id) {
                if matches!(it.at, ItemAt::Person { slot: PersonSlot::Hand, .. }) {
                    it.at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
                }
            }
        }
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

    #[test]
    fn held_things_have_the_props_mass_and_kind_of_their_items() {
        let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
        let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
        let facts = e.act_facts(who, &cat);
        let f = &facts.act.entities[&TargetRef::Item(bread)];
        let props: Vec<&str> = f.props.iter().map(|p| p.as_str()).collect();
        for p in ["grabbable", "edible", "cuttable", "cookable"] {
            assert!(props.contains(&p), "bread props {props:?}");
        }
        assert_eq!(f.words, vec!["bread".to_string()]);
        assert_eq!(f.mass_kg, Some(0.5));
        assert!(f.held && f.mine);
        assert_eq!(
            facts.item_kinds.get(&TargetRef::Item(bread)),
            Some(&we_contracts::scales::ItemKind::Food)
        );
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
        let f = &facts.act.entities[&TargetRef::Item(theirs)];
        assert_eq!((f.owner, f.mine), (Some(other), false));
        let f = &facts.act.entities[&TargetRef::Item(found)];
        assert_eq!((f.owner, f.mine), (None, false));
        let f = &facts.act.entities[&TargetRef::Item(mine_bread)];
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
        let (done, _, verb) = e.dispatch_free(c, who, &cut);
        assert_eq!(verb, "cut");
        assert!(done, "cut bread with knife: gaps {:?}", e.st.gaps);
        let eat = frame("food.eat", &[(Role::Patient, bread)]);
        let (done, _, _) = e.dispatch_free(c, who, &eat);
        assert!(done, "eat the bread: gaps {:?}", e.st.gaps);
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
        let (done, _, _) = e.dispatch_free(c, who, &cut);
        assert!(done, "cut the bread on the ground: gaps {:?}", e.st.gaps);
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
        let (done, _, _) = e.dispatch_free(c, who, &mix);
        assert!(done, "mix flour in the pot: gaps {:?}", e.st.gaps);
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
                fam.stage_next(&e.st.acts, &cls, t(me)).unwrap();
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
            let held = e.acts.held_state();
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
            assert_eq!(e.acts.held_state(), Vec::<String>::new(), "after {cls:?}");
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
