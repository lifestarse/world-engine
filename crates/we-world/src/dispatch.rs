//! The family dispatcher and registry (w2 3.14): one catalogue over the twelve act families,
//! a fixed priority order, and the route of a free act frame to the family that owns its class.
mod residue;
mod social;
mod typed;
#[cfg(test)]
mod tests_typed;

pub use residue::{clock_s, due_instant, fact_key, ActsExt, MASS_EPS_KG};
pub use typed::{food_state_of, spoiled_from, SUN_LUX};

use crate::control::{HKey, GO_ROAD_ABOUT, GO_ROAD_GAP};
use crate::engine::Engine;
use crate::events::WorldEvent;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_acts::{ActFamily, ActsCatalog, Families, FamilyId, ProcState, ProcessReport, ProcessWorld};
use we_acts_material::family::MaterialFamily;
use we_acts_social::family::SocialFamily;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFacts, ActFrame, EntityFacts, RoleFill};
use we_contracts::control::{EntityRef, Frame};
use we_contracts::keys::{ClassId, ControllerId, ProcessId, StateKey};
use we_contracts::scales::{EntityKind, RefuseReason};
use we_core::id::{ActorId, PersonId, PlaceId};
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
    pub(crate) fn dispatch_free(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> FreeRun {
        self.dispatch_free_in(c, person, frame, None)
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
                we_sim::sky::outside_weather(&self.st, &self.or, p.core.site, now)
            {
                // Rain that wets the ground (s11 3.11 WASH): snow washes no trace away, nor does the
                // trace of rain the planet's split leaves in every snowfall.
                act.place.rain = !act.place.indoors && we_sim::sky::wetting_rain(&w) > 0.0;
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
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb,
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
            if act.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                roles.insert(*role, RoleFill::Entity(id));
                continue;
            }
            if let TargetRef::Item(i) = id {
                // A thing named by a role has the facts of its item record (s11 3.8).
                let Some(it) = self.st.items.get(i) else {
                    self.gap("world.dispatch.item", format!("{i:?}: named by a role, not in the item registry"));
                    unbound.push(crate::scene::kind_code(role));
                    continue;
                };
                match thing_facts(cat, it, actor, false, role_reach(actor, &id, scene)) {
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
            act.entities
                .insert(id.clone(), role_entity(actor, kind, &id, scene));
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
        // An act that carries the actor to another place takes at least the minutes of his own way
        // there, as the Go move does. Nobody gets there without a walking speed or on a road nobody
        // knows, nor out of a scene: a scene is left by its Leave move (DECISIONS.md 26).
        let mut walk = None;
        if let Some(to) = way_of(cat, &af, facts.act.place.id) {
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
        let mut report = self
            .st
            .acts
            .attempt(&ctx, &mut self.st.ids, actor, &facts, &af);
        let done = report.observation.done;
        let going = report.observation.going;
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
        self.apply_act_contract(&report.contract, residue_makes, now, "world.dispatch.effects");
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
            going,
            minutes,
            seconds: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
            verb,
            refusal,
            by_leave: false,
        }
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

impl<S: EventStore> Engine<S> {
    /// Applies the contract effects of an act or of a long-act report to the world state, then
    /// settles what the act made: every made record of the acts store must have become an item
    /// (`Effect::ItemMade` of the same contract); one that did not is a recorded gap, never
    /// silently kept or dropped. The made records are taken out, so the store stays bounded.
    /// `residue_makes`: the act was staged on a material family, whose residue makes the things
    /// with their mass and food state; its `ItemMade` effects are not applied a second time, and
    /// they still account for the made records.
    pub(crate) fn apply_act_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        residue_makes: bool,
        at: Instant,
        code: &'static str,
    ) {
        let applied: Vec<we_contracts::effect::Effect> = contract
            .iter()
            .filter(|e| !(residue_makes && matches!(e, we_contracts::effect::Effect::ItemMade { .. })))
            .cloned()
            .collect();
        if !applied.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, &applied, None, at) {
                Ok(ev) => self.log_sim(ev),
                Err(e) => self.gap(code, e.to_string()),
            }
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
        for rec in self.st.acts.drain_made() {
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
        let mut facts = self.act_facts(person, cat);
        for fill in roles.values() {
            let RoleFill::Entity(id) = fill else { continue };
            if facts.act.entities.contains_key(id) {
                continue;
            }
            if let TargetRef::Item(i) = id {
                let Some(it) = self.st.items.get(*i) else { continue };
                match thing_facts(cat, it, actor, false, role_reach(actor, id, scene)) {
                    Ok(f) => {
                        facts.act.entities.insert(id.clone(), f);
                        facts.item_kinds.insert(id.clone(), it.kind);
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
            facts
                .act
                .entities
                .insert(id.clone(), role_entity(actor, kind, id, scene));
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
            let roles: Vec<BTreeMap<we_contracts::scales::Role, RoleFill>> = self
                .st
                .acts
                .procs_of(None, Some(*a), true)
                .iter()
                .map(|p| p.plan.frame.roles.clone())
                .collect();
            // One actor runs one long act at a time in a scene; the roles of all of them are
            // merged so that the re-check of each sees the entities it names.
            let mut merged = BTreeMap::new();
            for r in roles {
                merged.extend(r);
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
            let residue_makes = self.staged_end(rep);
            self.apply_act_contract(&rep.contract, residue_makes, at, "world.acts.process");
            self.emit_long_act(rep);
        }
        self.st.acts.sweep_processes();
        // What the family re-checks leave in the cached adapters a save would lose (ACTS-10).
        let held = acts.held_state();
        if !held.is_empty() {
            self.gap("world.dispatch.held_state", format!("long acts: {}", held.join("; ")));
        }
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
                let residue_makes = self.staged_end(&rep);
                self.apply_act_contract(&rep.contract, residue_makes, at, "world.acts.interrupt");
                self.emit_long_act(&rep);
                n += 1;
            }
        }
        if n > 0 {
            self.st.acts.sweep_processes();
            // The attended work of a staged family act is left with it: its held residue goes.
            self.acts_ext.router.cancel(actor);
        }
        n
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

    /// The day boundary of the acts store (s11 3.11, 8.9): traces past their life are dropped,
    /// the log of the day that ended is closed (only the rows of long acts still going stay)
    /// and its time use is logged as one world event when anything was done.
    pub(crate) fn acts_day(&mut self, at: Instant, day: i64) {
        self.st.acts.decay_traces(at);
        let acts = Arc::clone(&self.acts);
        let d = self.st.acts.close_day(&acts.catalog, day.saturating_sub(1));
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

/// The facts of an entity a role of a free act names, when the actor does not hold it: its
/// kind, and whether it is in reach (in a scene an actor beyond arm's reach is not).
fn role_entity(
    actor: ActorId,
    kind: EntityKind,
    id: &TargetRef,
    scene: Option<&crate::scene::SceneRun>,
) -> EntityFacts {
    EntityFacts {
        kind,
        words: Vec::new(),
        props: Vec::new(),
        reach: role_reach(actor, id, scene),
        held: false,
        mass_kg: None,
        owner: None,
        state: None,
        mine: false,
    }
}

/// Whether an entity a role names is in the actor's reach: in a scene an actor beyond arm's
/// reach is not; everything else is.
fn role_reach(actor: ActorId, id: &TargetRef, scene: Option<&crate::scene::SceneRun>) -> bool {
    match (id, scene) {
        (TargetRef::Actor(a), Some(run)) if *a != actor => run
            .scene
            .dist(actor, *a)
            .is_none_or(|d| d <= crate::stage::ARM_REACH_M),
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
    /// Seconds the act takes (0 when unknown).
    pub seconds: f64,
    pub verb: String,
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
            let at = e.act_facts(who, &acts.catalog).act.place;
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

    /// A free act refused because of the way there: nothing done, the minute of the attempt.
    fn refused(class: &str, refusal: Option<RefuseReason>) -> FreeRun {
        FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb: class.to_string(),
            refusal,
            by_leave: false,
        }
    }

    /// DECISIONS.md 26: he is told that it is his body, as by the Go move.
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
        let r = e.dispatch_free(c, who, &cut);
        assert_eq!((r.verb.as_str(), r.refusal), ("cut", None));
        assert!(r.done, "cut bread with knife: gaps {:?}", e.st.gaps);
        let eat = frame("food.eat", &[(Role::Patient, bread)]);
        let r = e.dispatch_free(c, who, &eat);
        assert!(r.done, "eat the bread: gaps {:?}", e.st.gaps);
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

/// The break-offs of a long act that need the engine's inner state to set up (s11 3.10, w3
/// 3.12 step 4, 3.14): an actor who can no longer act, one who dies, one who leaves by schedule;
/// and the settling of what an act made.
#[cfg(test)]
mod long_act_tests {
    use super::*;
    use crate::control::ControlMode;
    use crate::events::LeftReason;
    use we_contracts::control::{Choice, Intent};
    use we_contracts::effect::{Effect, ThingSpec};
    use we_contracts::keys::{SceneKey, SpecKey};
    use we_contracts::scales::{CastTier, ItemKind, Role, SceneKind};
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
        // p1 is a second whose shift is due at the next moment, somewhere else.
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
        go_on(&mut e, c);
        assert_eq!(going(&e, p[1]), 0, "no long act runs on behind a leaver");
        assert_eq!(
            ends(&e, p[1]),
            vec!["stopped".to_string(), format!("left:{:?}", LeftReason::Schedule)]
        );
        assert!(e.st.acts.processes.is_empty());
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
        food.stage_next(&e.st.acts, &cook, typed).unwrap();
        // The next moment has no free act: only the long-act step can see the staging.
        go_on(&mut e, c);
        assert!(!acts.held_state().is_empty());
        assert_eq!(gaps(&e, "world.dispatch.held_state"), held + 1);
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
        // Staged on a material family: the residue makes the thing, the contract does not make
        // it again, and its ItemMade still accounts for the record (no made_lost gap).
        e.st.acts.made.push(rec(3));
        e.apply_act_contract(&[item], true, now, "t.contract");
        assert_eq!(breads(&e), 1, "no second bread from the contract");
        assert_eq!(gaps(&e, "world.acts.made_lost"), 0);
        assert!(e.st.acts.made.is_empty());
        // Made with no item (no mass known): a recorded gap, and the record does not pile up.
        e.st.acts.made.push(rec(2));
        e.apply_act_contract(&[], false, now, "t.contract");
        assert_eq!(gaps(&e, "world.acts.made_lost"), 1);
        assert!(e.st.acts.made.is_empty());
    }
}
