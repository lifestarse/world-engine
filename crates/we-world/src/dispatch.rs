//! The family dispatcher and registry (w2 3.14): one catalogue over the twelve act families,
//! a fixed priority order, and the route of a free act frame to the family that owns its class.
use crate::control::HKey;
use crate::engine::Engine;
use crate::events::WorldEvent;
use std::collections::{BTreeMap, BTreeSet};
use we_acts::{ActsCatalog, Families, FamilyId, ProcState, ProcessReport, ProcessWorld};
use we_acts_material::family::MaterialFamily;
use we_acts_social::family::SocialFamily;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFacts, ActFrame, EntityFacts, RoleFill};
use we_contracts::control::{EntityRef, Frame};
use we_contracts::keys::{ClassId, ControllerId};
use we_contracts::scales::EntityKind;
use we_contracts::keys::ProcessId;
use we_core::id::{ActorId, PersonId, PlaceId};
use we_core::time::Instant;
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

/// Class ids of the merged catalogue in dispatch order of their families, then by id: the free
/// acts a controller may name (`Observation.classes`). Empty when the catalogue cannot be built.
pub fn free_classes() -> Vec<ClassId> {
    let Ok(reg) = FamilyRegistry::standard() else {
        return Vec::new();
    };
    let Ok(cat) = reg.catalog() else {
        return Vec::new();
    };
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
    pub(crate) fn act_facts(&self, person: PersonId) -> we_acts::Facts {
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
        for it in self.st.items.on(actor) {
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                act.entities.insert(
                    TargetRef::Item(it.id),
                    EntityFacts {
                        kind: EntityKind::Thing,
                        words: vec![it.spec.as_str().to_string()],
                        props: Vec::new(),
                        reach: true,
                        held: slot == we_contracts::scales::PersonSlot::Hand,
                        mass_kg: None,
                        owner: Some(actor),
                        state: None,
                        mine: true,
                    },
                );
            }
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
        };
        let reg = match FamilyRegistry::standard() {
            Ok(r) => r,
            Err(e) => {
                self.gap("world.dispatch.families", e);
                return fail(verb);
            }
        };
        let (fams, cat) = match (reg.families(), reg.catalog()) {
            (Ok(f), Ok(c)) => (f, c),
            _ => {
                self.gap("world.dispatch.catalog", &verb);
                return fail(verb);
            }
        };
        let mut facts = self.act_facts(person);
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
            if !act.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                act.entities
                    .insert(id.clone(), role_entity(actor, kind, &id, scene));
            }
            roles.insert(*role, RoleFill::Entity(id));
        }
        facts.act = act;
        let af = ActFrame {
            cls: frame.class.clone(),
            lemma: None,
            roles,
            unbound,
            source: we_contracts::scales::FrameSource::Free,
        };
        let family = reg
            .route(&cat, &frame.class)
            .map(|f| family_key(&f))
            .unwrap_or_else(|| "core".to_string());
        let now = self.st.now;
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
            cat: &cat,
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
        let going = report.observation.going;
        let seconds = report.ledger.seconds;
        self.apply_act_contract(&report.contract, now, "world.dispatch.effects");
        self.emit(WorldEvent::FamilyAct {
            actor,
            family,
            class: verb.clone(),
            done,
            seconds,
        });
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
        }
    }
}

impl<S: EventStore> Engine<S> {
    /// Applies the contract effects of an act or of a long-act report to the world state, then
    /// settles what the act made: every made record of the acts store must have become an item
    /// (`Effect::ItemMade` of the same contract); one that did not is a recorded gap, never
    /// silently kept or dropped. The made records are taken out, so the store stays bounded.
    pub(crate) fn apply_act_contract(
        &mut self,
        contract: &[we_contracts::effect::Effect],
        at: Instant,
        code: &'static str,
    ) {
        if !contract.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, contract, None, at) {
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
    /// (no re-check).
    fn process_facts(
        &self,
        actor: ActorId,
        roles: &BTreeMap<we_contracts::scales::Role, RoleFill>,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Option<we_acts::Facts> {
        let person = actor.person()?;
        let mut facts = self.act_facts(person);
        for fill in roles.values() {
            let RoleFill::Entity(id) = fill else { continue };
            if facts.act.entities.contains_key(id) {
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
        let reg = match FamilyRegistry::standard() {
            Ok(r) => r,
            Err(e) => {
                self.gap("world.acts.families", e);
                return Vec::new();
            }
        };
        let (fams, cat) = match (reg.families(), reg.catalog()) {
            (Ok(f), Ok(c)) => (f, c),
            (Err(e), _) | (_, Err(e)) => {
                self.gap("world.acts.catalog", e);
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
            let facts = self.process_facts(*a, &merged, Some(run));
            rows.insert(*a, (facts, observers_of(run, *a)));
        }
        let world = ProcWorld { rows };
        let reports = self.st.acts.advance_processes_of(
            &cat,
            &we_acts::JudgeRules::default(),
            Some(&fams),
            &world,
            &actors,
            at,
            run.spec.step_seconds(),
        );
        for rep in &reports {
            self.apply_act_contract(&rep.contract, at, "world.acts.process");
            self.emit_long_act(rep);
        }
        self.st.acts.sweep_processes();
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
        let mut n = 0;
        for id in ids {
            let roles = self
                .st
                .acts
                .processes
                .get(&id)
                .map(|p| p.plan.frame.roles.clone())
                .unwrap_or_default();
            let facts = self.process_facts(actor, &roles, scene);
            if let Some(rep) = self.st.acts.interrupt(id, at, facts.as_ref()) {
                self.apply_act_contract(&rep.contract, at, "world.acts.interrupt");
                self.emit_long_act(&rep);
                n += 1;
            }
        }
        if n > 0 {
            self.st.acts.sweep_processes();
        }
        n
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
        let cat = match FamilyRegistry::standard().and_then(|r| r.catalog()) {
            Ok(c) => c,
            Err(e) => {
                self.gap("world.acts.catalog", e);
                return;
            }
        };
        let d = self.st.acts.close_day(&cat, day.saturating_sub(1));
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
    let reach = match (id, scene) {
        (TargetRef::Actor(a), Some(run)) if *a != actor => run
            .scene
            .dist(actor, *a)
            .is_none_or(|d| d <= crate::stage::ARM_REACH_M),
        _ => true,
    };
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
