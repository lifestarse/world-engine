//! The fight in the scene (w2 3.9): the FightPorts implementation over the scene, the fight link that
//! runs the resolver in place, morale, and the beast link (hunger, flight distance, prey).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::Link;
use crate::scene::{Moves, RawFightFact, Scene, SceneEvent, SceneEventKind};
use std::collections::{BTreeMap, BTreeSet};
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_contracts::actions::TargetRef;
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::fight::*;
use we_contracts::keys::*;
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::Known;
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;
use we_core::rng::Stream;
use we_core::scale::{Difficulty, SkillId};
use we_fight::ctx::{BeastDrive, FightCtx, Prey};
use we_fight::kernel::KernelPorts;
use we_mind::mind::morale::{fear_intensity, MoraleEventKind, PerceivedMoraleEvent};

/// The mind inputs of the morale port loaded from the world at scene start (w2 3.11 "morale port:
/// requires info traits/stress/cohesion"; s07 3.4 `+ STRESS_SHIFT * clamp01(stress / 1000)`).
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct MoraleScene {
    /// Stress 0..1000 of each person fighter at the scene start (we-mind `MindState::stress_at`
    /// with the world's mood config); a person missing from the world has none (stress 0).
    #[serde(with = "we_contracts::validate::pairs")]
    pub stress: BTreeMap<ActorId, i16>,
    /// The world's morale constants (`WorldOracles.mind.morale`). None = no oracles: the defaults,
    /// with the gap 'fight.morale.no_config' recorded at scene start.
    pub config: Option<we_mind::config::MoraleConfig>,
}

impl MoraleScene {
    pub fn is_empty(&self) -> bool {
        self.stress.is_empty() && self.config.is_none()
    }
}

/// Loads the morale inputs of the scene's persons from the world (scene start of the fight link):
/// each person's stress now and the world's morale config. Without oracles the default mind
/// config is used with the gap 'fight.morale.no_config' (a config the host set is kept).
pub fn load_morale(s: &mut Scene, w: &crate::registry::LinkWorld<'_>) {
    let people: Vec<(ActorId, we_core::id::PersonId)> = s.actors.keys().filter_map(|a| a.person().map(|p| (*a, p))).collect();
    if people.is_empty() {
        return;
    }
    let fallback = we_mind::MindConfig::default();
    let mind = match w.oracles {
        Some(o) => {
            s.morale.config = Some(o.mind.morale.clone());
            &o.mind
        }
        None => {
            if s.morale.config.is_none() {
                s.gap(LinkId::Fight, "fight.morale.no_config", s.key.clone());
            }
            &fallback
        }
    };
    for (a, p) in people {
        if let Some(x) = w.state.people.get(p) {
            s.morale.stress.insert(a, x.mind.stress_at(s.minute, &mind.mood));
        }
    }
}

/// The water of a scene's fight: the scene's water zones by their exact outline (as in the chase) and the
/// water of the scene's env, which covers the whole arena. The one water rule of the scene: the options,
/// speeds, forced moves, body step and morale of a fight ask it, and so does hearing
/// (`attend::water_depth_at`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SceneWater {
    zones: Vec<we_contracts::arena::Zone>,
    all: Option<FightWater>,
}

impl SceneWater {
    pub(crate) fn of(s: &Scene) -> SceneWater {
        // the whole arena is water of the env depth (no water map in the scene) // [NEW]
        let all = s.env.as_ref().and_then(|e| e.water.as_ref()).filter(|w| w.depth_m > 0.0).map(|w| {
            let to = w.flow_to.to_math_rad();
            FightWater { depth_m: w.depth_m, flow_m_s: Xy::new(w.flow_ms * math::cos(to), w.flow_ms * math::sin(to)) }
        });
        SceneWater { zones: s.space.water.clone(), all }
    }
    /// The deepest water at a point; None = dry ground.
    pub fn at(&self, p: Xy) -> Option<FightWater> {
        let zone = crate::space::deepest_zone(&self.zones, p).map(|z| FightWater { depth_m: z.depth_m, flow_m_s: Xy::new(0.0, 0.0) });
        // of equal depths the last one wins: the env water, which knows its flow
        zone.into_iter().chain(self.all.clone()).max_by(|a, b| a.depth_m.total_cmp(&b.depth_m))
    }
}

/// The fight's ports over a scene: the we-checks kernel, with the scene's moment length (C5), the
/// scene's water and the scene's standing fear as a floor of morale.
pub struct ScenePorts {
    pub kernel: KernelPorts,
    /// Fear already held in the scene (a panicking actor stays panicked).
    pub fear: BTreeMap<ActorId, FearState>,
    /// Fear shift from addresses (society), points on the 0..100 scale.
    pub shift: BTreeMap<ActorId, f64>,
    /// Cohesion 0..1 of each actor's group.
    pub cohesion: BTreeMap<ActorId, f64>,
    /// Morale extras of the space link: enemy in the rear, neighbours fleeing.
    pub extras: BTreeMap<ActorId, Vec<MoraleEventKind>>,
    /// Wounds each fighter had before this moment (new ones are "self wounded").
    pub wounds_before: BTreeMap<ActorId, usize>,
    pub lux: Option<f64>,
    /// Lethality by wound severity 0..5 (config fight.self_wound_lethality).
    pub lethality: [f64; 6],
    /// Stream of the morale saves: dkey(fight, fear, moment, actor).
    pub stream: Stream,
    /// Personality of each person fighter (we-mind traits of (world seed, person); panic and
    /// bravery shift the fear intensity).
    pub traits: BTreeMap<ActorId, we_mind::Traits>,
    /// Stress 0..1000 of each person fighter (`Scene.morale`, loaded from the world).
    pub stress: BTreeMap<ActorId, i16>,
    /// The world's morale constants (`Scene.morale.config`, else the defaults).
    pub morale: we_mind::config::MoraleConfig,
    /// The ground and light everybody in the fight moves on (w2 3.11 "locomotion env"), without water.
    pub ground: MoveEnv,
    /// The water of the scene.
    pub water: SceneWater,
    /// Where each actor stands as the moment starts (the speed port gets a sheet, not a place).
    pub at: BTreeMap<ActorId, Xy>,
    /// Swimming speed of each actor in still water, m/s (`SceneActor.swim_ms`: the host reads it from the
    /// body, by its own swim skill, wounds and effort); absent = unknown.
    pub swim_ms: BTreeMap<ActorId, f64>,
    /// The mover of each actor's body as the moment starts (`SceneActor.mover`: old wounds, hunger, spent
    /// effort); absent = no body behind the sheet.
    pub movers: BTreeMap<ActorId, MoverView>,
    /// The share of the healthy speed the sheet of each actor gave as the moment started.
    pub sheet_share: BTreeMap<ActorId, f64>,
    /// Mass of the armour each fighter wears, kg (w2 3.11 "worn armour mass"); absent = none.
    pub armor_kg: BTreeMap<ActorId, f64>,
    /// Locomotion constants of the body.
    pub body: &'static we_body::params::BodyParams,
}

/// Fight event codes that count as "an own one fell near" (w2 3.11).
pub const FELL_CODES: [&str; 5] = ["fell", "died", "fainted", "collapsed", "drowned"];

impl ScenePorts {
    pub fn of(s: &Scene) -> ScenePorts {
        let mut kernel = KernelPorts::new(s.key_stream("fight.ports"));
        kernel.round_s = s.step_s;
        // the beasts' own natural weapons and hides, sized by their mass (w2 3.11)
        for a in s.actors.values() {
            let Some(b) = &a.beast else { continue };
            for k in &b.weapons {
                if kernel.catalog.weapon(k.as_str()).is_err() {
                    if let Some(w) = crate::creatures::natural_weapon_of(k.as_str(), a.sheet.mass_kg, a.id) {
                        kernel.catalog.weapons.insert(w.name.clone(), w);
                    }
                }
            }
            if b.hide.iter().any(|h| h.as_str() == "hide") {
                if let Some(l) = crate::creatures::hide_layer_of(a.sheet.mass_kg, a.id) {
                    kernel.catalog.armor.insert(l.name.clone(), l);
                }
            }
        }
        let fear = s.actors.values().map(|a| (a.id, a.fear)).collect();
        let shift = s.society.fear.clone();
        let cohesion = s.actors.values().filter_map(|a| a.group.map(|g| (a.id, crate::social::cohesion_of(s, g)))).collect();
        let mut extras: BTreeMap<ActorId, Vec<MoraleEventKind>> = BTreeMap::new();
        for a in &s.space.exposed {
            extras.entry(*a).or_default().push(MoraleEventKind::EnemyRear);
        }
        for (a, list) in &s.space.form.threats {
            let e = extras.entry(*a).or_default();
            for k in list {
                // a back already reported by the scene geometry is one event, not two
                if !e.contains(k) {
                    e.push(k.clone());
                }
            }
        }
        for (a, (count, of)) in &s.space.fleeing_seen {
            extras.entry(*a).or_default().push(MoraleEventKind::NeighborsFleeing { count: *count, of: Some(*of) });
        }
        let wounds_before = s.fight.as_ref().map(|f| f.bodies.iter().map(|(a, b)| (*a, b.wounds.len())).collect()).unwrap_or_default();
        let traits = s.actors.keys().filter_map(|a| a.person().map(|p| (*a, we_mind::mind::traits::traits_of(s.seed, p)))).collect();
        let stress = s.morale.stress.clone();
        let morale = s.morale.config.clone().unwrap_or_default();
        let mut armor_kg: BTreeMap<ActorId, f64> = BTreeMap::new();
        for i in s.items.values().filter(|i| i.worn && i.kind == ItemKind::Armor) {
            if let Some(h) = i.holder {
                *armor_kg.entry(h).or_insert(0.0) += i.mass_kg.max(0.0);
            }
        }
        let at = s.actors.values().filter_map(|a| a.pos.map(|p| (a.id, p))).collect();
        let swim_ms = s.actors.values().filter_map(|a| a.swim_ms.map(|v| (a.id, v))).collect();
        let movers = s.actors.values().filter_map(|a| a.mover.clone().map(|m| (a.id, m))).collect();
        // a sheet the checks refuse has no share: `move_speed_m_s` names its gap
        let sheet_share = s.actors.values().filter_map(|a| we_fight::kernel::actor_of(&a.sheet).ok().map(|x| (a.id, speed_share(&x)))).collect();
        ScenePorts { kernel, fear, shift, cohesion, extras, wounds_before, lux: s.lux(), lethality: s.config.self_wound_lethality, stream: s.key_stream("fight"), traits, stress, morale, ground: fight_ground(s), water: SceneWater::of(s), at, swim_ms, movers, sheet_share, armor_kg, body: crate::body::params() }
    }

    /// What frightens a person fighter this moment (w2 3.11), each kind once.
    fn morale_events(&self, state: &FightState, actor: ActorId, sheet: &ActorSheet, events: &[FightEvent]) -> Vec<MoraleEventKind> {
        let my = state.sides.get(&actor);
        let mut ev: Vec<MoraleEventKind> = Vec::new();
        let allies: BTreeSet<ActorId> = state.sides.iter().filter(|(a, sd)| **a != actor && Some(*sd) == my).map(|(a, _)| *a).collect();
        let fell: BTreeSet<ActorId> = events.iter().filter(|e| FELL_CODES.contains(&e.code.as_str())).filter_map(|e| e.actor).filter(|a| allies.contains(a)).collect();
        if !fell.is_empty() {
            ev.push(MoraleEventKind::OwnFellNear { count: fell.len() as u32, of: Some(allies.len() as u32) });
        }
        if self.lux.is_some_and(|l| we_checks::resolve::light_modifier(l) < 0.0) {
            ev.push(MoraleEventKind::Dark);
        }
        if state.arena.pos.get(&actor).and_then(|p| self.water.at(*p)).is_some() {
            ev.push(MoraleEventKind::Water);
        }
        let before = self.wounds_before.get(&actor).copied().unwrap_or(0);
        if let Some(sev) = sheet.wounds.iter().skip(before).map(|w| w.severity).max() {
            ev.push(MoraleEventKind::SelfWounded { lethality: self.lethality[usize::from(sev.min(5))] });
        }
        if let Some(x) = self.extras.get(&actor) {
            for k in x {
                if !ev.iter().any(|e| std::mem::discriminant(e) == std::mem::discriminant(k)) {
                    ev.push(k.clone());
                }
            }
        }
        ev
    }
}

/// The share of its healthy speed capacity that the wounds, blood loss and conditions of a checks actor
/// leave it.
fn speed_share(a: &we_checks::Actor) -> f64 {
    let healthy = we_checks::actor::Capacities::of_body(&a.body).speed;
    if healthy > 0.0 {
        we_checks::actor::capacities(a).speed / healthy
    } else {
        0.0
    }
}

impl FightPorts for ScenePorts {
    fn check(&self, sheet: &ActorSheet, skill: SkillId, rng: Stream, difficulty: Difficulty, tool: &SimpleValue, env: &FightEnv, advantage: u32, disadvantage: u32, modifier: i32) -> Known<CheckResult> {
        self.kernel.check(sheet, skill, rng, difficulty, tool, env, advantage, disadvantage, modifier)
    }
    fn opposed(&self, active: &CheckResult, passive: &CheckResult) -> Known<OpposedResult> {
        self.kernel.opposed(active, passive)
    }
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> Known<ForceContest> {
        self.kernel.force_vs_force(a, b, rng)
    }
    fn save_shock(&self, sheet: &ActorSheet, rng: Stream) -> Known<ShockEffect> {
        self.kernel.save_shock(sheet, rng)
    }
    fn capacities(&self, sheet: &ActorSheet) -> Known<Capacities> {
        self.kernel.capacities(sheet)
    }
    fn vital_status(&self, sheet: &ActorSheet) -> Known<VitalStatus> {
        self.kernel.vital_status(sheet)
    }
    fn passive_attention(&self, observer: &ActorSheet, signal: f64, env: &FightEnv) -> Known<AttentionResult> {
        self.kernel.passive_attention(observer, signal, env)
    }
    fn effective_force_n(&self, sheet: &ActorSheet) -> Known<f64> {
        self.kernel.effective_force_n(sheet)
    }
    fn start_turn(&self, sheet: &ActorSheet, round_s: f64) -> Known<TurnBudget> {
        self.kernel.start_turn(sheet, round_s)
    }
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool {
        self.kernel.spend(turn, what, amount)
    }
    fn stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, round_s: f64) -> Known<()> {
        self.kernel.stand_up(sheet, turn, round_s)
    }
    fn add_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey, until_s: Option<f64>, level: u8) {
        self.kernel.add_condition(sheet, name, until_s, level)
    }
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey) {
        self.kernel.remove_condition(sheet, name)
    }
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord> {
        self.kernel.weapon(key)
    }
    fn strike_wound(&self, attacker: &ActorSheet, defender: &ActorSheet, spec: &StrikeSpec, rng: Stream, env: &FightEnv) -> Known<StrikeResult> {
        self.kernel.strike_wound(attacker, defender, spec, rng, env)
    }
    fn aid(&self, helper: &ActorSheet, patient: &ActorSheet, kind: AidKind, rng: Stream) -> Known<AidResult> {
        self.kernel.aid(helper, patient, kind, rng)
    }
    fn fall_wound(&self, sheet: &ActorSheet, height_m: f64, surface: Surface, rng: Stream) -> Known<Option<Wound>> {
        self.kernel.fall_wound(sheet, height_m, surface, rng)
    }
    /// C5: the scene's moment, never a constant.
    fn step_seconds(&self, _kind: SceneKind) -> f64 {
        self.kernel.round_s
    }
    fn duration_s(&self, key: &DurationKey, sheet: &ActorSheet) -> Known<f64> {
        self.kernel.duration_s(key, sheet)
    }
    fn drag_plan(&self, carriers: &[ActorSheet], load: &DragLoad, env: &FightEnv) -> Known<DragResult> {
        self.kernel.drag_plan(carriers, load, env)
    }
    fn hold(&self, sheet: &ActorSheet, what: &HoldWhat) -> Known<f64> {
        self.kernel.hold(sheet, what)
    }
    fn env_advance(&self, sheet: &ActorSheet, env: &BodyEnv, seconds: f64, rng: Stream, effort_met: f64) -> Known<EnvStepResult> {
        self.kernel.env_advance(sheet, env, seconds, rng, effort_met)
    }
    fn water_at(&self, _env: &FightEnv, pos: Xy) -> Option<FightWater> {
        self.water.at(pos)
    }
    /// The swim speed of the body (s06 3.6), the one the chase uses: wounds and effort are already in it.
    fn swim_speed_m_s(&self, sheet: &ActorSheet, _water: &FightWater) -> Known<f64> {
        match self.swim_ms.get(&sheet.actor) {
            Some(v) => Known::Value(*v),
            None => Known::Gap(we_core::gap::Gap::new("fight.swim_speed")),
        }
    }
    fn head_under(&self, sheet: &ActorSheet, water: &FightWater, posture: Posture) -> Known<bool> {
        self.kernel.head_under(sheet, water, posture)
    }
    /// w2 3.11: the locomotion speed (s06 3.6) on the fight's ground and in its light, with the worn
    /// armour. The legs and the breath are those of the body (`SceneActor.mover`). The sheet knows what this
    /// moment did to him (a new wound, a tourniquet), the body knows its old wounds, hunger and spent
    /// effort, and both know the wounds he came with: of the two shares of the healthy speed he starts
    /// the moment with the lower holds, so nothing counts twice, and what the sheet loses after that
    /// slows him further. Without a body the sheet is all there is. The held, the unconscious and the
    /// dead do not move; the prone crawl. In the water he stands in he wades; from the swim depth on he
    /// swims in every gait (`swim_speed_m_s`).
    fn move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> Known<f64> {
        // a sheet the checks refuse: the kernel names the gap
        let Ok(a) = we_fight::kernel::actor_of(sheet) else { return self.kernel.move_speed_m_s(sheet, mode) };
        if we_checks::combat::effective_speed(&a) <= 0.0 {
            return Known::Value(0.0);
        }
        let caps = we_checks::actor::capacities(&a);
        let healthy = we_checks::actor::Capacities::of_body(&a.body).speed;
        let (speed_cap, healthy_speed_cap, effort_speed) = match self.movers.get(&sheet.actor) {
            Some(b) => {
                let now = speed_share(&a);
                let start = self.sheet_share.get(&sheet.actor).copied().unwrap_or(now);
                let since = if start > 0.0 { (now / start).min(1.0) } else { 0.0 };
                (b.speed_cap.min(b.healthy_speed_cap * start) * since, b.healthy_speed_cap, b.effort_speed)
            }
            None => (caps.speed, healthy, 1.0),
        };
        let armor_kg = self.armor_kg.get(&sheet.actor).copied().unwrap_or(0.0);
        let mover = MoverView {
            speed_cap,
            healthy_speed_cap,
            effort_speed,
            lying: a.has(we_checks::actor::Condition::Prone),
            agility: caps.agility,
            strength: caps.strength,
            load_frac: armor_kg / a.body.mass_kg.max(1.0),
            ..MoverView::light(sheet.age_years, a.body.height_m, a.body.mass_kg)
        };
        let water = self.at.get(&sheet.actor).and_then(|p| self.water.at(*p));
        if let Some(w) = water.as_ref().filter(|w| !mover.lying && w.depth_m >= self.body.cfg.swim_depth_frac * mover.height_m) {
            return self.swim_speed_m_s(sheet, w);
        }
        let ground = MoveEnv { depth_m: water.map_or(0.0, |w| w.depth_m), ..self.ground.clone() };
        let gait = match mode {
            MoveMode::Walk => Gait::Walk,
            MoveMode::Run => Gait::Run,
            MoveMode::Sprint => Gait::Sprint,
        };
        Known::Value(speed_ms(&mover, gait, &ground, self.body))
    }
    fn rel_angle(&self, arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw> {
        self.kernel.rel_angle(arena, observer, other)
    }
    fn distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64> {
        self.kernel.distance(arena, a, b)
    }
    /// Morale (w2 3.11): events own_fell_near{count, of}, dark (light modifier < 0), water (standing
    /// in water), self_wounded{lethality} (worst wound of this moment by the severity table), plus
    /// the space extras. No events: no fear check. x = fear_intensity + fear_shift, clamped to
    /// 0..100; one composure save keyed (fight, fear, moment, actor). The fear already held in the
    /// scene is a floor. A creature (no person id) keeps the kernel rule.
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent]) -> Known<MoraleResult> {
        let held = self.fear.get(&actor).copied().unwrap_or(FearState::Steady);
        let floor = |mut r: MoraleResult| {
            if held > r.effect {
                r.effect = held;
            }
            Known::Value(r)
        };
        let (Some(pid), Some(sheet)) = (actor.person(), state.bodies.get(&actor)) else {
            return match self.kernel.morale(state, actor, events) {
                Known::Value(r) => floor(r),
                Known::Gap(g) => Known::Gap(g),
            };
        };
        let ev = self.morale_events(state, actor, sheet, events);
        if ev.is_empty() {
            return floor(MoraleResult { effect: FearState::Steady, until_s: None });
        }
        let perceived: Vec<PerceivedMoraleEvent> = ev.into_iter().map(|kind| PerceivedMoraleEvent { perceiver: pid, kind }).collect();
        let coh = self.cohesion.get(&actor).copied().unwrap_or(0.0);
        let tr = self.traits.get(&actor).copied().unwrap_or_default();
        let stress = self.stress.get(&actor).copied().unwrap_or(0);
        let base = match fear_intensity(pid, &perceived, &tr, stress, coh, &self.morale) {
            Ok(x) => x,
            Err(_) => return Known::Gap(we_core::gap::Gap::new("fight.morale.intensity")),
        };
        let x = (base + self.shift.get(&actor).copied().unwrap_or(0.0)).clamp(0.0, 100.0);
        let Ok(a) = we_fight::kernel::actor_of(sheet) else { return Known::Gap(we_core::gap::Gap::new("fight.morale.sheet")) };
        let src = we_checks::dice::DiceSource::from_root(self.stream, we_checks::dice::DiceScope::Scene);
        let key = we_checks::dice::RollKey::new(("fight", "fear", state.moment, actor));
        let effect = match crate::fear::judge().save_fear(&a, x, &src, &key) {
            Ok(r) => match r.effect {
                we_checks::saves::SaveEffect::Panic => FearState::Panic,
                we_checks::saves::SaveEffect::Shaken => FearState::Shaken,
                _ => FearState::Steady,
            },
            Err(_) => FearState::Steady,
        };
        floor(MoraleResult { effect, until_s: None })
    }
    fn species_can(&self, info: &CombatantInfo, action: &MoveKey, age_years: f64) -> (bool, Option<we_contracts::actions::CodeKey>) {
        self.kernel.species_can(info, action, age_years)
    }
    fn natural_weapons(&self, info: &CombatantInfo, sheet: &ActorSheet) -> Vec<WeaponRecord> {
        self.kernel.natural_weapons(info, sheet)
    }
}

/// \[NEW\] The body environment of the scene's fight: the light, slope and surface of the scene's
/// point (requests/we-body.md 2); without an env they stay unknown. Air, water, wind and radiant heat
/// are left out on purpose: they would switch on the fight kernel's thermal model next to the world's
/// own body tick.
fn fight_body_env(s: &Scene) -> BodyEnv {
    let ground = s.env.as_ref().map(|e| &e.ground);
    BodyEnv { lux: s.lux(), slope_deg: ground.map(|g| g.slope_deg), surface: ground.map(|g| g.surface), ..BodyEnv::default() }
}

/// The ground and light the fighters move on (w2 3.11 "locomotion env"): the slope, surface and light of
/// the open fight's own env (`FightEnv.body`, brought up to the scene before every moment) or, before a
/// fight, those it would open with; dry ground indoors is a floor. The slope has no direction, so it slows
/// every way alike. The water is not here: it differs from place to place (`SceneWater`).
fn fight_ground(s: &Scene) -> MoveEnv {
    let g = match &s.fight {
        Some(f) => MoveEnv::from_body_env(&f.env.body),
        None => MoveEnv::from_body_env(&fight_body_env(s)),
    };
    if s.indoors {
        g.on_floor()
    } else {
        g
    }
}

/// \[NEW\] What a fight in a scene without an env point does not know: the light and, outdoors, the ground
/// (it is fought on level dry earth; a floor is level whatever the weather).
fn note_no_env(s: &mut Scene) {
    if s.env.is_some() {
        return;
    }
    s.gap(LinkId::Fight, "fight.no_lux", s.place);
    if !s.indoors {
        s.gap(LinkId::Fight, "fight.no_ground", s.place);
    }
}

/// Opens a fight over the scene's cast (the arena -> fight sync of w2 3.11): every living actor on
/// the arena with a side becomes a combatant with its sheet, position and facing; beasts carry their
/// natural weapons; the env takes the scene's light and footing. Replaces any fight already there.
pub fn open_fight(s: &mut Scene) -> bool {
    let mut st = FightState {
        arena: FightArena { pos: BTreeMap::new(), facing: BTreeMap::new(), places: BTreeMap::new(), place: Some(s.place), body_r_m: Some(geom::body_radius_m(geom::DEFAULT_HEIGHT_M)) },
        bodies: BTreeMap::new(),
        info: BTreeMap::new(),
        sides: BTreeMap::new(),
        gear: BTreeMap::new(),
        items: BTreeMap::new(),
        grabbed: BTreeMap::new(),
        covers: BTreeMap::new(),
        formations: BTreeMap::new(),
        zones: BTreeMap::new(),
        env: FightEnv { lux: s.lux().unwrap_or(0.0), footing: s.env.as_ref().map_or(Footing::Good, |e| e.ground.footing), situation: None, body: fight_body_env(s) },
        status: BTreeMap::new(),
        forced: BTreeMap::new(),
        turns: BTreeMap::new(),
        rear: BTreeMap::new(),
        carried: vec![],
        moment: s.moment,
        time_s: s.seconds,
    };
    note_no_env(s);
    for a in s.actors.values().filter(|a| a.alive && a.pos.is_some()) {
        let (Some(side), Some(pos)) = (a.side, a.pos) else { continue };
        st.arena.pos.insert(a.id, pos);
        st.arena.facing.insert(a.id, a.facing);
        st.bodies.insert(a.id, a.sheet.clone());
        st.sides.insert(a.id, side);
        let (kind, species, natural) = match &a.beast {
            Some(b) => (CombatantKind::Beast, b.species, natural_keys(a)),
            None => (CombatantKind::Person, None, vec![]),
        };
        st.info.insert(a.id, CombatantInfo { kind, width_m: Some(geom::shoulder_m(a.height_m())), species, natural_weapons: natural, buoyancy_n: None });
    }
    let live = st.active_sides().len() >= 2;
    s.fight = Some(st);
    sync_gear(s);
    // a new fight forms up anew (w2 3.7)
    s.space.form = crate::formations::FormState::default();
    live
}

/// Weapon keys of a beast for the fight: catalogue weapons as they are, a natural part (teeth,
/// claws, ...) as its mass-scaled row `<key>.<actor>` (registered by `ScenePorts::of`).
pub fn natural_keys(a: &crate::scene::SceneActor) -> Vec<WeaponKey> {
    let cat = we_checks::combat::Catalog::standard();
    let Some(b) = &a.beast else { return vec![] };
    b.weapons
        .iter()
        .map(|k| {
            if cat.weapon(k.as_str()).is_ok() {
                k.clone()
            } else {
                crate::creatures::natural_weapon_of(k.as_str(), a.sheet.mass_kg, a.id).and_then(|w| WeaponKey::new(w.name).ok()).unwrap_or_else(|| k.clone())
            }
        })
        .collect()
}

/// Hide rows of a beast worn in the fight (w2 3.11 link_beast: hide armour into gear.worn).
pub fn hide_keys(a: &crate::scene::SceneActor) -> Vec<WeaponKey> {
    let Some(b) = &a.beast else { return vec![] };
    if !b.hide.iter().any(|h| h.as_str() == "hide") {
        return b.hide.clone();
    }
    match crate::creatures::hide_layer_of(a.sheet.mass_kg, a.id) {
        Some(l) => WeaponKey::new(l.name).ok().into_iter().collect(),
        None => vec![],
    }
}

/// \[NEW\] Brings the fight's gear and items in step with the scene: what each fighter holds in the
/// hands (weapon key = the item's own, else its spec when the weapon catalogue knows it; a weapon the
/// catalogue does not know is a gap and fights as a thing), what is carried, and what lies on the
/// ground. Run when a fight opens and before every fight moment, so that draw/stow/drop of the hand
/// link are seen by the resolver.
pub fn sync_gear(s: &mut Scene) {
    let Some(mut f) = s.fight.take() else { return };
    let catalog = we_checks::combat::Catalog::standard();
    let mut unknown: Vec<ItemId> = Vec::new();
    f.items.clear();
    for it in s.items.values() {
        let mine = it.holder.is_some_and(|h| f.sides.contains_key(&h));
        if !mine && it.at.is_none() {
            continue;
        }
        let weapon = match (&it.weapon, it.kind) {
            (Some(w), _) => Some(w.clone()),
            (None, ItemKind::Weapon) => match WeaponKey::new(it.spec.clone()) {
                Ok(k) if catalog.weapon(k.as_str()).is_ok() => Some(k),
                _ => {
                    unknown.push(it.id);
                    None
                }
            },
            _ => None,
        };
        let kind = match (it.kind, it.spec.as_str()) {
            (ItemKind::Weapon, _) if weapon.is_some() => FightItemKind::Weapon,
            (ItemKind::Shield, _) => FightItemKind::Shield,
            (_, "bandage") => FightItemKind::Bandage,
            (_, "tourniquet") => FightItemKind::Tourniquet,
            _ => FightItemKind::Thing,
        };
        f.items.insert(it.id, FightItem { kind, weapon, mass_kg: it.mass_kg.max(0.0), width_m: None, pos: if mine { None } else { it.at }, wet_mass_kg: None, consumed: true });
    }
    for a in s.actors.values().filter(|a| f.sides.contains_key(&a.id)) {
        let hands: Vec<Option<ItemId>> = a.hands.iter().map(|h| h.filter(|i| f.items.contains_key(i))).collect();
        let carried: Vec<ItemId> = s.items.values().filter(|i| i.holder == Some(a.id) && !a.holds(i.id) && !i.worn).map(|i| i.id).collect();
        let mut worn = f.gear.get(&a.id).map(|g| g.worn.clone()).unwrap_or_default();
        for h in hide_keys(a) {
            if !worn.contains(&h) {
                worn.push(h);
            }
        }
        f.gear.insert(a.id, Gear { hands, worn, carried });
    }
    s.fight = Some(f);
    for i in unknown {
        s.gap(LinkId::Fight, "fight.unknown_weapon", i);
    }
}

/// \[NEW\] The other way after a fight moment: hands and ground items of the scene follow the fight
/// (a weapon knocked out or wrested, an item dropped).
fn mirror_gear(s: &mut Scene, st: &FightState) {
    for (a, g) in &st.gear {
        let Some(x) = s.actors.get_mut(a) else { continue };
        if x.hands.len() == g.hands.len() {
            x.hands = g.hands.clone();
        }
        for i in g.hands.iter().flatten() {
            if let Some(it) = s.items.get_mut(i) {
                it.holder = Some(*a);
                it.slot = Some(PersonSlot::Hand);
                it.at = None;
            }
        }
    }
    for (i, fi) in &st.items {
        if let (Some(p), Some(it)) = (fi.pos, s.items.get_mut(i)) {
            it.holder = None;
            it.slot = None;
            it.at = Some(p);
        }
    }
}

/// Beast drives of the fight (hungry = alive and fed time passed).
pub fn beast_drives(s: &Scene) -> BTreeMap<ActorId, BeastDrive> {
    let mut out = BTreeMap::new();
    for a in s.actors.values() {
        if let Some(b) = &a.beast {
            let mut eats = BTreeSet::new();
            if b.eats_humans {
                eats.insert(Prey::Sapient);
            }
            out.insert(a.id, BeastDrive { hungry: a.alive && b.carnivore && b.full_min <= s.minute, eats });
        }
    }
    out
}

/// Moves of the moment for the fight: actors in the fight with a fight key.
pub fn fight_moves(s: &Scene, moves: &Moves) -> BTreeMap<ActorId, Move> {
    let mut out = BTreeMap::new();
    let Some(f) = s.fight.as_ref() else { return out };
    for (a, m) in moves {
        if !f.sides.contains_key(a) {
            continue;
        }
        let Some(k) = m.fight.as_ref().and_then(|k| MoveKey::new(k.clone()).ok()) else { continue };
        // a holder on a hold order does not flee (w2 3.9): the move is dropped, he stands
        if k.as_str() == "flee" && crate::society::holds_ground(s, *a) {
            continue;
        }
        let (target, kind) = match &m.target {
            Target::Actor(t) => {
                let same = f.sides.contains_key(t) && f.sides.get(t) == f.sides.get(a);
                (Some(TargetRef::Actor(*t)), if same { TargetKind::AllyUp } else { TargetKind::Enemy })
            }
            Target::Item(i) => (Some(TargetRef::Item(*i)), TargetKind::Item),
            Target::Zone(z) => (Some(TargetRef::Zone(*z)), TargetKind::Place),
            _ => (None, TargetKind::None),
        };
        out.insert(*a, Move { actor: *a, key: k, target, target_kind: kind });
    }
    out
}

/// The fight context of the scene's current moment (dice stream, moment length, beast drives, missile
/// ranges): the one builder for the resolver, the options and the outcome, so they read the same fight.
pub fn scene_ctx<'a>(s: &Scene, ports: &ScenePorts) -> FightCtx<'a> {
    let mut ctx = FightCtx::new(s.key_stream("fight"), s.step_s);
    ctx.beasts = beast_drives(s);
    ctx.ranged = ports.kernel.ranged_specs();
    ctx
}

/// Runs `f` with the fight rule context of the scene (ports, context, current moment) over the scene's
/// fight state; None without a fight.
pub fn with_cx<R>(s: &Scene, f: impl FnOnce(&we_fight::ctx::Cx, &FightState) -> R) -> Option<R> {
    let st = s.fight.as_ref()?;
    let ports = ScenePorts::of(s);
    let ctx = scene_ctx(s, &ports);
    let cx = we_fight::ctx::Cx { p: &ports, ctx: &ctx, m: s.moment };
    Some(f(&cx, st))
}

/// The moves the default fight rules (s10 10 `DefaultController`, ARCHITECTURE 9.5 "fighters use the
/// default FightController rules") choose for every fighter of the scene's fight, over the scene's own
/// ports and context, so they pick from the same options the resolver gates. The fight's body copies
/// are refreshed from the scene sheets first (as `run_moment` does), so a body the scene changed since
/// the last fight moment (fainted, wounded) is chosen for as it is now. Empty without a fight.
pub fn default_moves(s: &mut Scene) -> BTreeMap<ActorId, Move> {
    refresh_bodies(s);
    with_cx(s, |cx, st| we_fight::controller::choose_moves(cx, st, &BTreeMap::new())).unwrap_or_default()
}

/// The scene target of a fight move's target, the exact inverse of the mapping in `fight_moves`:
/// None for none; Err for a target the scene's moves cannot carry into the fight (door, exit, place,
/// body part, good), so the caller reports it instead of the move being dropped silently.
pub fn scene_target(t: Option<&TargetRef>) -> Result<Target, TargetRef> {
    match t {
        None => Ok(Target::None),
        Some(TargetRef::Actor(a)) => Ok(Target::Actor(*a)),
        Some(TargetRef::Item(i)) => Ok(Target::Item(*i)),
        Some(TargetRef::Zone(z)) => Ok(Target::Zone(*z)),
        Some(other) => Err(other.clone()),
    }
}

/// The fight options of an actor in the scene (s10 options over the scene's own ports and context);
/// empty without a fight or for someone outside it.
pub fn options_of(s: &Scene, a: ActorId) -> Vec<we_fight::options::MoveOption> {
    with_cx(s, |cx, st| if st.bodies.contains_key(&a) { we_fight::options::options(cx, st, a) } else { Vec::new() }).unwrap_or_default()
}

/// The fight's outcome now (s10 outcome over the scene's ports and context, with the blows that landed);
/// None without a fight.
pub fn outcome_of(s: &Scene, hits: Option<u32>) -> Option<FightOutcome> {
    with_cx(s, |cx, st| we_fight::outcome::outcome(cx, st, hits)).flatten()
}

/// Runs one fight moment in place: the new state replaces the scene's, positions are mirrored back,
/// events become scene events and raw facts for the body link, effects leave the scene.
pub fn run_moment(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    sync_gear(s);
    refresh_bodies(s);
    let Some(state) = s.fight.clone() else { return vec![] };
    let fm = fight_moves(s, moves);
    let ports = ScenePorts::of(s);
    let ctx = scene_ctx(s, &ports);
    let r = match we_fight::resolve::resolve_moment(&state, &fm, &ctx, &ports) {
        Ok(r) => r,
        Err(e) => {
            s.gap(LinkId::Fight, "fight.resolve", e.to_string());
            return vec![];
        }
    };
    let mut out = Vec::new();
    for (a, f) in &r.state.arena.facing {
        if let Some(x) = s.actors.get_mut(a) {
            x.facing = *f;
        }
    }
    for e in &r.events {
        let target = e.target.as_ref().and_then(|t| t.actor());
        let p_hit = e.data.get().get("p_hit").and_then(|v| v.as_f64());
        s.fight_facts.push(RawFightFact { code: e.code.as_str().to_string(), actor: e.actor, target, weapon: e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok()), p_hit, depth_m: e.data.get().get("depth_m").and_then(|v| v.as_f64()), flow_ms: e.data.get().get("flow_ms").and_then(|v| v.as_f64()), aware: !e.data.get().get("unaware").and_then(|v| v.as_bool()).unwrap_or(false) });
        let weapon = e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok());
        let mut ev = SceneEvent::new(SceneEventKind::Fight { code: e.code.as_str().to_string(), forced: e.forced, weapon, part: e.part }, e.actor, s.moment);
        if let Some(t) = target {
            ev = ev.on(Target::Actor(t));
        }
        out.push(ev);
    }
    // positions out of the arena are clamped back onto it; a fighter the fight let flee is off it
    let side = s.side_m;
    for (a, p) in &r.state.arena.pos {
        let fled = r.state.has_status(*a, FightStatus::Fled);
        if let Some(x) = s.actors.get_mut(a) {
            x.pos = if fled { None } else { Some(geom::clamp_arena(*p, side)) };
        }
    }
    // the scene's body copies follow the fight's sheets (new wounds, conditions)
    for (a, sheet) in &r.state.bodies {
        if let Some(x) = s.actors.get_mut(a) {
            x.sheet = sheet.clone();
            if sheet.conditions.keys().any(|k| k.as_str() == "dead") {
                x.alive = false;
            }
        }
    }
    crate::society::note_fight_deeds(s, &r.events);
    s.effects.extend(r.effects);
    mirror_gear(s, &r.state);
    let mut st = r.state;
    for (a, p) in st.arena.pos.iter_mut() {
        if let Some(q) = s.actors.get(a).and_then(|x| x.pos) {
            *p = q;
        }
    }
    s.fight = Some(st);
    out
}

/// The fight's body copies follow the scene sheets before every fight moment: wounds and
/// conditions laid on by other links since the last moment (fire burns, hazard harm, aid of the
/// touch link) are seen by the resolver and never overwritten by the stale copy.
pub fn refresh_bodies(s: &mut Scene) {
    let sheets: Vec<(ActorId, ActorSheet)> = s.actors.values().map(|a| (a.id, a.sheet.clone())).collect();
    if let Some(f) = s.fight.as_mut() {
        for (a, sh) in sheets {
            if let Some(b) = f.bodies.get_mut(&a) {
                *b = sh;
            }
        }
    }
}

/// \[NEW\] Grapples end when the two are no longer within reach of each other (fist reach plus
/// both body radii) or one of them has left the arena.
pub fn release_out_of_reach(s: &mut Scene) {
    let reach: BTreeMap<ActorId, (Option<Xy>, f64)> = s.actors.values().map(|a| (a.id, (a.pos, a.r_body()))).collect();
    if let Some(f) = s.fight.as_mut() {
        f.grabbed.retain(|g, grab| {
            let (Some((Some(p), rp)), Some((Some(q), rq))) = (reach.get(g), reach.get(&grab.target)) else { return false };
            p.dist(*q) <= geom::FIST_REACH_M + rp + rq + 1e-9
        });
    }
}

/// The fight link.
pub struct FightLink;

impl Link for FightLink {
    fn id(&self) -> LinkId {
        LinkId::Fight
    }
    /// Loads the morale inputs (stress, morale config) of the scene's persons from the world.
    fn scene_start(&self, s: &mut Scene, w: &mut crate::registry::LinkWorld<'_>) -> LinkResult<()> {
        load_morale(s, w);
        Ok(())
    }
    /// Keeps the fight arena in step with the scene before the inputs are taken: positions, the
    /// sheets, the light, footing and ground of the moment, grapples out of reach released.
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        let pos: Vec<(ActorId, Option<Xy>, bool)> = s.actors.values().map(|a| (a.id, a.pos, a.alive)).collect();
        let lux = s.lux();
        let footing = s.env.as_ref().map(|e| e.ground.footing);
        let seen = fight_body_env(s);
        if s.fight.is_some() {
            note_no_env(s);
        }
        refresh_bodies(s);
        if let Some(f) = s.fight.as_mut() {
            if let Some(l) = lux {
                f.env.lux = l;
            }
            if let Some(ft) = footing {
                f.env.footing = ft;
            }
            // what the fighters move on (`fight_ground`); without an env unknown, as `note_no_env` tells
            f.env.body.lux = seen.lux;
            f.env.body.slope_deg = seen.slope_deg;
            f.env.body.surface = seen.surface;
            for (a, p, alive) in pos {
                if !f.sides.contains_key(&a) {
                    continue;
                }
                match p {
                    Some(p) => {
                        f.arena.pos.insert(a, p);
                    }
                    None => {
                        f.status.entry(a).or_default().insert(FightStatus::Fled);
                    }
                }
                if !alive {
                    f.status.entry(a).or_default().insert(FightStatus::Out);
                }
            }
        }
        release_out_of_reach(s);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        if !s.fight_live() {
            return Ok(vec![]);
        }
        Ok(run_moment(s, moves))
    }
}

/// The beast link: beasts outside a fight keep their flight distance or close on prey (w2 3.9).
pub struct BeastLink;

impl BeastLink {
    /// \[NEW\] Moves of the beasts that are not fighting: a wild beast flees when a person is inside its
    /// flight distance unless it is hungry for that prey; a hungry man-eater closes on the nearest person.
    pub fn step(s: &mut Scene) -> Vec<SceneEvent> {
        let mut out = Vec::new();
        let ids: Vec<ActorId> = s.actors.values().filter(|a| a.beast.is_some() && a.alive && a.pos.is_some()).map(|a| a.id).collect();
        let in_fight = |s: &Scene, a: ActorId| s.fight.as_ref().is_some_and(|f| f.active().contains(&a));
        for b in ids {
            if in_fight(s, b) {
                continue;
            }
            let Some(me) = s.actor(b).cloned() else { continue };
            let Some(info) = me.beast.clone() else { continue };
            if info.tame || info.restrained || info.trapped || info.fled {
                continue;
            }
            let Some(p) = me.pos else { continue };
            let Some((near, d)) = s.nearest_where(b, |x| x.beast.is_none() && x.alive) else { continue };
            let Some(q) = s.pos(near) else { continue };
            let step = info.speed_m_min / 60.0 * s.step_s;
            let hungry = info.carnivore && info.eats_humans && info.full_min <= s.minute;
            if hungry {
                let np = geom::toward(p, q, step.min((d - geom::FIST_REACH_M).max(0.0)));
                s.set_pos(b, np);
            } else if d < info.flee_m {
                let np = geom::away(p, q, step);
                s.set_pos(b, np);
                let edge = np.x <= 0.0 || np.y <= 0.0 || np.x >= s.side_m || np.y >= s.side_m;
                if edge {
                    if let Some(x) = s.actor_mut(b) {
                        x.pos = None;
                        if let Some(bi) = x.beast.as_mut() {
                            bi.fled = true;
                        }
                    }
                    out.push(SceneEvent::new(SceneEventKind::GotAway, Some(b), s.moment));
                }
            }
        }
        out
    }
}

impl Link for BeastLink {
    fn id(&self) -> LinkId {
        LinkId::Beast
    }
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        let ev = BeastLink::step(s);
        s.events.extend(ev);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add_side, give, room, scene};
    use we_core::scale::BodyPart;

    const MODES: [MoveMode; 3] = [MoveMode::Walk, MoveMode::Run, MoveMode::Sprint];

    /// Two enemies 15 m apart on level dry ground in daylight.
    fn field() -> (Scene, ActorId) {
        let mut s = scene("fight-speed");
        let a = add_side(&mut s, 1, 2.0, 10.0, 1);
        add_side(&mut s, 2, 17.0, 10.0, 2);
        (s, a)
    }
    fn speeds(s: &Scene, a: ActorId) -> [f64; 3] {
        let p = ScenePorts::of(s);
        MODES.map(|m| p.move_speed_m_s(&s.actors[&a].sheet, m).value().expect("a known speed"))
    }
    fn budgets(s: &Scene, a: ActorId) -> [f64; 3] {
        with_cx(s, |cx, st| MODES.map(|m| we_fight::turns::move_budget(cx, st, &mut we_fight::turns::Budgets::new(), a, m).value().expect("a known budget"))).expect("a fight")
    }

    #[test]
    fn ground_light_and_armour_slow_a_fighter() {
        let (mut flat, a) = field();
        assert!(open_fight(&mut flat));
        let (v0, m0) = (speeds(&flat, a), budgets(&flat, a));
        assert!(0.0 < v0[0] && v0[0] < v0[1] && v0[1] < v0[2], "{v0:?}");

        let slower = |what: &str, change: &dyn Fn(&mut Scene)| {
            let (mut s, a) = field();
            change(&mut s);
            assert!(open_fight(&mut s));
            let (v, m) = (speeds(&s, a), budgets(&s, a));
            for (i, mode) in MODES.iter().enumerate() {
                assert!(v[i] > 0.0 && v[i] < v0[i], "{what}, {mode}: {} m/s, level dry ground {}", v[i], v0[i]);
                assert!(m[i] > 0.0 && m[i] < m0[i], "{what}, {mode}: {} m, level dry ground {}", m[i], m0[i]);
            }
        };
        slower("a 20 degree slope", &|s| s.env.as_mut().unwrap().ground.slope_deg = 20.0);
        for surface in [Surface::Mud, Surface::Snow, Surface::Ice, Surface::ShallowWater] {
            slower(surface.key(), &move |s| s.env.as_mut().unwrap().ground.surface = surface);
        }
        slower("darkness", &|s| s.env.as_mut().unwrap().lux = 0.1);
        slower("25 kg of worn mail", &|s| {
            let a = crate::fixtures::pid(1);
            let i = give(s, 50, "mail", ItemKind::Armor, 25.0, a);
            s.items.get_mut(&i).unwrap().worn = true;
        });
    }

    /// Water of this depth over the whole arena, on a riverbed (depth 0 = the bed alone).
    fn flood(s: &mut Scene, depth_m: f64) {
        let e = s.env.as_mut().unwrap();
        e.ground.surface = Surface::ShallowWater;
        e.water = Some(we_contracts::env::WaterAt {
            depth_m,
            flow_ms: 0.0,
            flow_to: we_core::units::Compass::new(0.0),
            temp_c: Some(15.0),
            temp_gap: None,
            temp_hours_needed: None,
            bottom: PropKey::new("sand").unwrap(),
            kind: PropKey::new("lake").unwrap(),
            wade: we_contracts::env::wade_level(depth_m, 1.71, we_contracts::env::SWIM_DEPTH_FRAC).unwrap(),
            lake_depth_m: None,
            temp_window_full: true,
        });
    }

    #[test]
    fn standing_water_is_waded_and_deep_water_is_swum() {
        let at = |depth_m: f64| {
            let (mut s, a) = field();
            flood(&mut s, depth_m);
            assert!(open_fight(&mut s));
            (s, a)
        };
        let (bed, a) = at(0.0);
        let (v0, m0) = (speeds(&bed, a), budgets(&bed, a));
        let (wade, _) = at(0.8);
        let (v, m) = (speeds(&wade, a), budgets(&wade, a));
        for (i, mode) in MODES.iter().enumerate() {
            assert!(v[i] > 0.0 && v[i] < v0[i], "{mode}: {} m/s in 0.8 m of water, {} on the bed", v[i], v0[i]);
            assert!(m[i] > 0.0 && m[i] < m0[i], "{mode}: {} m in 0.8 m of water, {} on the bed", m[i], m0[i]);
        }
        // the depth is no part of the fight's body env: it would start the kernel's thermal model
        assert_eq!(wade.fight.as_ref().unwrap().env.body.depth_m, None);

        // no footing at 2 m: every gait is the swim of the body, whatever the athletics or the wounds of the
        // sheet say (the wounds are in `swim_ms` already)
        let (mut deep, _) = at(2.0);
        for athletics in [0u8, 60] {
            let x = deep.actors.get_mut(&a).unwrap();
            x.sheet.skills.insert(SkillId::ATHLETICS, athletics);
            x.sheet.wounds = vec![Wound::new(WoundId(7), Some(BodyPart::LeftLeg), WoundKind::Cut, 3, we_core::time::Instant::at_minute(0))];
            for swim in [0.0, 0.2, 1.6] {
                deep.actors.get_mut(&a).unwrap().swim_ms = Some(swim);
                assert_eq!(speeds(&deep, a), [swim; 3], "athletics {athletics}");
            }
        }
        // an unknown swim is told, not made up
        deep.actors.get_mut(&a).unwrap().swim_ms = None;
        let p = ScenePorts::of(&deep);
        for mode in MODES {
            assert_eq!(p.move_speed_m_s(&deep.actors[&a].sheet, mode).gap(), Some(&we_core::gap::Gap::new("fight.swim_speed")));
        }
    }

    #[test]
    fn a_current_sweeps_who_swims_slower_than_it() {
        let (mut s, a) = field();
        // good athletics do not hold a poor or lame swimmer
        s.actors.get_mut(&a).unwrap().sheet.skills.insert(SkillId::ATHLETICS, 60);
        let swept = Some(ForcedCause::Swept);
        for (depth_m, flow_ms, swim, cause) in [
            // no footing: the swim against the current
            (2.0, 0.5, Some(0.0), swept),
            (2.0, 0.5, Some(0.2), swept),
            (2.0, 0.5, Some(1.0), None),
            // on his feet: who cannot swim stands, and nobody asks how he swims
            (0.15, 0.1, Some(0.0), None),
            (0.2, 0.1, Some(0.0), None),
            (0.2, 0.1, None, None),
            (1.0, 0.5, Some(0.0), None),
            // waist-deep and fast: the feet do not hold, so again the swim decides
            (1.0, 1.5, Some(0.0), swept),
            (1.0, 1.5, Some(1.6), None),
        ] {
            flood(&mut s, depth_m);
            s.env.as_mut().unwrap().water.as_mut().unwrap().flow_ms = flow_ms;
            s.actors.get_mut(&a).unwrap().swim_ms = swim;
            assert!(open_fight(&mut s));
            let forced = with_cx(&s, |cx, st| we_fight::forced::forced_for(cx, st, a, None)).expect("a fight").value().expect("a known answer");
            assert_eq!(forced.map(|f| f.cause), cause, "a swim of {swim:?} m/s in {depth_m} m of water at {flow_ms} m/s");
        }
    }

    #[test]
    fn a_current_carries_the_way_it_flows() {
        // compass: 0 = north (+y), 90 = east (+x)
        for (flow_to, way) in [(0.0, (0.0, 1.0)), (90.0, (1.0, 0.0)), (180.0, (0.0, -1.0))] {
            let (mut s, a) = field();
            flood(&mut s, 2.0);
            let w = s.env.as_mut().unwrap().water.as_mut().unwrap();
            w.flow_ms = 0.5;
            w.flow_to = we_core::units::Compass::new(flow_to);
            s.actors.get_mut(&a).unwrap().swim_ms = Some(0.0);
            assert!(open_fight(&mut s));
            let from = s.pos(a).unwrap();
            run_moment(&mut s, &Moves::new());
            let to = s.pos(a).unwrap();
            let m = 0.5 * s.step_s;
            assert!((to.x - from.x - way.0 * m).abs() < 1e-9 && (to.y - from.y - way.1 * m).abs() < 1e-9, "a current to {flow_to}: {from:?} to {to:?}");
        }
    }

    #[test]
    fn the_ground_of_the_moment_moves_the_open_fight() {
        let (mut s, a) = field();
        assert!(open_fight(&mut s));
        let dry = speeds(&s, a);
        let e = s.env.as_mut().unwrap();
        e.ground.slope_deg = 20.0;
        e.ground.surface = Surface::Mud;
        FightLink.before_inputs(&mut s).unwrap();
        let hill = speeds(&s, a);
        for (i, mode) in MODES.iter().enumerate() {
            assert!(hill[i] > 0.0 && hill[i] < dry[i], "{mode}: {} m/s up the mud, {} before", hill[i], dry[i]);
        }
        // the env of the fight itself is what they move on
        s.fight.as_mut().unwrap().env.body.surface = Some(Surface::Ice);
        assert_ne!(speeds(&s, a), hill);
        // the ground is no longer known: level dry earth, as the gap says
        s.env = None;
        FightLink.before_inputs(&mut s).unwrap();
        assert!(s.has_gap("fight.no_ground"));
        assert_eq!(speeds(&s, a), dry);
    }

    /// A cut on the left leg of the sheet.
    fn leg_cut(severity: u8) -> Wound {
        Wound::new(WoundId(7), Some(BodyPart::LeftLeg), WoundKind::Cut, severity, we_core::time::Instant::at_minute(0))
    }

    #[test]
    fn a_fighter_moves_on_the_legs_and_the_breath_of_his_body() {
        let (mut s, a) = field();
        let mut with = |speed_cap: f64, effort_speed: f64, wounds: Vec<Wound>| {
            let x = s.actors.get_mut(&a).unwrap();
            x.mover = Some(MoverView { speed_cap, effort_speed, ..MoverView::light(30.0, 1.71, 70.0) });
            x.sheet.wounds = wounds;
            speeds(&s, a)
        };
        let well = with(1.0, 1.0, vec![]);
        assert!(well.iter().all(|v| *v > 0.0), "{well:?}");
        let factor = we_checks::actor::WOUND_FACTOR[3];
        for (what, got, share) in [
            ("spent effort", with(1.0, 0.5, vec![]), 0.5),
            ("hunger or an old wound, unknown to the sheet", with(0.5, 1.0, vec![]), 0.5),
            ("a wound of this moment, unknown to the body", with(1.0, 1.0, vec![leg_cut(3)]), factor),
            ("a wound both know counts once", with(factor, 1.0, vec![leg_cut(3)]), factor),
            ("legs that carry nobody", with(0.0, 1.0, vec![]), 0.0),
        ] {
            for (i, mode) in MODES.iter().enumerate() {
                assert!((got[i] - share * well[i]).abs() < 1e-9, "{what}, {mode}: {} of {}", got[i], well[i]);
            }
        }
    }

    #[test]
    fn a_wound_of_the_moment_slows_a_spent_and_lame_body_further() {
        use we_checks::actor::WOUND_FACTOR;
        let (mut s, a) = field();
        let x = s.actors.get_mut(&a).unwrap();
        x.mover = Some(MoverView { speed_cap: 0.5 * WOUND_FACTOR[2], effort_speed: 0.6, ..MoverView::light(30.0, 1.71, 70.0) });
        x.sheet.wounds = vec![leg_cut(2)];
        let ports = ScenePorts::of(&s);
        let speed = |x: &ActorSheet| MODES.map(|m| ports.move_speed_m_s(x, m).value().expect("a known speed"));
        let mut sheet = s.actors[&a].sheet.clone();
        let before = speed(&sheet);
        assert!(before.iter().all(|v| *v > 0.0), "{before:?}");
        // the resolver asks again with the sheet it has just wounded
        sheet.wounds.push(Wound { id: WoundId(8), ..leg_cut(3) });
        for (i, v) in speed(&sheet).into_iter().enumerate() {
            assert!((v - WOUND_FACTOR[3] * before[i]).abs() < 1e-9, "{}: {v} of {}", MODES[i], before[i]);
        }
        sheet.conditions.insert(ConditionKey::new("grabbed").unwrap(), SheetCondition { level: 1, until_s: None });
        assert_eq!(speed(&sheet), [0.0; 3], "held: no step");
    }

    #[test]
    fn a_leg_under_a_tourniquet_carries_nobody_and_a_healed_one_runs() {
        for mover in [None, Some(MoverView::light(30.0, 1.71, 70.0))] {
            let (mut s, a) = field();
            s.actors.get_mut(&a).unwrap().mover = mover;
            let well = speeds(&s, a);
            let mut with = |w: Wound| {
                s.actors.get_mut(&a).unwrap().sheet.wounds = vec![w];
                speeds(&s, a)
            };
            let cut = with(leg_cut(2));
            assert!((0..3).all(|i| cut[i] > 0.0 && cut[i] < well[i]), "{cut:?} vs {well:?}");
            assert_eq!(with(Wound { tourniquet_s: Some(0.0), ..leg_cut(2) }), [0.0; 3], "as put on by the aid of the fight");
            let healed = with(Wound { healed: 1.0, ..leg_cut(2) });
            assert!((0..3).all(|i| (healed[i] - well[i]).abs() < 1e-9), "{healed:?} vs {well:?}");
        }
    }

    #[test]
    fn a_fight_without_an_env_names_the_unknown_ground() {
        let (mut s, _) = field();
        assert!(open_fight(&mut s));
        assert!(!s.has_gap("fight.no_ground") && !s.has_gap("fight.no_lux"));
        s.env = None;
        FightLink.before_inputs(&mut s).unwrap();
        assert!(s.has_gap("fight.no_ground") && s.has_gap("fight.no_lux"), "{:?}", s.diag);
        // the floor of a room is level: only its light is unknown
        let mut r = room("fight-no-env");
        add_side(&mut r, 1, 2.0, 2.0, 1);
        add_side(&mut r, 2, 4.0, 2.0, 2);
        r.env = None;
        assert!(open_fight(&mut r));
        assert!(r.has_gap("fight.no_lux") && !r.has_gap("fight.no_ground"), "{:?}", r.diag);
    }

    #[test]
    fn a_ford_slows_only_who_stands_in_it() {
        use we_contracts::arena::{Rect, Zone};
        let (mut s, a) = field();
        let b = crate::fixtures::pid(2);
        let (a0, b0) = (speeds(&s, a), speeds(&s, b));
        // b stands 5 m off the ford, inside the disc around it
        s.space.water.push(Zone { id: ZoneId(1), kind: ZoneKind::Ford, rect: Some(Rect::new(0.0, 0.0, 12.0, 20.0)), polygon: vec![], crossing_m: 0.0, depth_m: 0.8, beyond: None });
        let (a1, b1) = (speeds(&s, a), speeds(&s, b));
        assert_eq!(b1, b0, "on the bank");
        // the options, the body step and the forced moves see the same water as the speed
        assert!(open_fight(&mut s));
        let wet = |who: ActorId| with_cx(&s, |cx, st| we_fight::options::in_water(cx, st, who).map(|w| w.depth_m)).expect("a fight");
        assert_eq!((wet(a), wet(b)), (Some(0.8), None));
        for (i, mode) in MODES.iter().enumerate() {
            assert!(a1[i] > 0.0 && a1[i] < a0[i], "{mode}: {} m/s in the ford, {} on dry ground", a1[i], a0[i]);
        }
        // and so does morale: by daylight, with nothing else going on, only the water frightens
        let mut ports = ScenePorts::of(&s);
        let mut st = s.fight.clone().expect("a fight");
        assert_eq!(ports.morale_events(&st, a, &st.bodies[&a], &[]), vec![MoraleEventKind::Water]);
        assert_eq!(ports.morale_events(&st, b, &st.bodies[&b], &[]), Vec::<MoraleEventKind>::new());
        ports.shift = BTreeMap::from([(a, 100.0), (b, 100.0)]);
        let mut afraid = |who: ActorId| {
            (0..20u32).any(|m| {
                st.moment = m;
                ports.morale(&st, who, &[]).value().expect("a known effect").effect != FearState::Steady
            })
        };
        assert_eq!((afraid(a), afraid(b)), (true, false), "no event, no fear check");
    }

    #[test]
    fn a_floor_is_easier_than_dry_earth() {
        let (out, a) = field();
        let mut inside = room("fight-floor");
        let b = add_side(&mut inside, 1, 2.0, 2.0, 1);
        let (vo, vi) = (speeds(&out, a), speeds(&inside, b));
        for (i, mode) in MODES.iter().enumerate() {
            assert!(vi[i] > vo[i], "{mode}: floor {}, earth {}", vi[i], vo[i]);
        }
    }

    #[test]
    fn wounds_and_conditions_count_once_in_the_speed() {
        let (mut s, a) = field();
        s.env.as_mut().unwrap().ground.slope_deg = 10.0;
        let well = speeds(&s, a);
        let healthy = s.actors[&a].sheet.clone();
        let sheet = |s: &mut Scene, change: &dyn Fn(&mut ActorSheet)| {
            let mut x = healthy.clone();
            change(&mut x);
            s.actors.get_mut(&a).unwrap().sheet = x;
        };

        sheet(&mut s, &|x| x.wounds.push(Wound::new(WoundId(7), Some(BodyPart::LeftLeg), WoundKind::Cut, 3, we_core::time::Instant::at_minute(0))));
        let lame = speeds(&s, a);
        let factor = we_checks::actor::WOUND_FACTOR[3];
        for (i, mode) in MODES.iter().enumerate() {
            assert!((lame[i] - factor * well[i]).abs() < 1e-9, "{mode}: {} of {}", lame[i], well[i]);
        }

        let with = |key: &'static str| move |x: &mut ActorSheet| {
            x.conditions.insert(ConditionKey::new(key).unwrap(), SheetCondition { level: 1, until_s: None });
        };
        sheet(&mut s, &with("grabbed"));
        assert_eq!(speeds(&s, a), [0.0; 3], "held: no step");
        sheet(&mut s, &with("prone"));
        let crawl = we_checks::combat::effective_speed(&we_fight::kernel::actor_of(&s.actors[&a].sheet).unwrap());
        for v in speeds(&s, a) {
            assert!(v > 0.0 && (v - crawl).abs() < 1e-12, "prone: a crawl, {v} vs {crawl}");
        }
    }
}
