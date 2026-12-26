//! The fight in the scene (w2 3.9): the FightPorts implementation over the scene, the fight link that
//! runs the resolver in place, morale, and the beast link (hunger, flight distance, prey).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::Link;
use crate::scene::{DeathCause, Moves, RawFightFact, Scene, SceneEvent, SceneEventKind};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_contracts::actions::TargetRef;
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::effect::Effect;
use we_contracts::fight::*;
use we_contracts::keys::*;
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_core::scale::{Difficulty, SkillId};
use we_fight::ctx::FightCtx;
use we_fight::kernel::KernelPorts;
use we_fight::ops::{apply_op, cond, Op};
use we_fight::resolve::{FightError, MomentResult};
use we_mind::mind::morale::{fear_intensity, MoraleEventKind, PerceivedMoraleEvent};

/// How far a fighter is down.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Down {
    Senseless,
    Dead,
}

/// The inputs of the morale port that the fight state does not hold: those loaded from the world at
/// scene start (w2 3.11 "morale port: requires info traits/stress/cohesion"; s07 3.4 `+ STRESS_SHIFT *
/// clamp01(stress / 1000)`), and who was down when the last fight moment ended.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct MoraleScene {
    /// Stress 0..1000 of each person fighter at the scene start (we-mind `MindState::stress_at`
    /// with the world's mood config); a person missing from the world has none (stress 0).
    #[serde(with = "we_contracts::validate::pairs")]
    pub stress: BTreeMap<ActorId, i16>,
    /// The world's morale constants (`WorldOracles.mind.morale`). None = no oracles: the defaults,
    /// with the gap 'fight.morale.no_config' recorded at scene start.
    pub config: Option<we_mind::config::MoraleConfig>,
    /// The fighters senseless or dead at the end of the last fight moment (at the opening before the
    /// first one). Who is further down when the next moment is resolved fell outside the fight.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub down: BTreeMap<ActorId, Down>,
    /// Who fell, fainted or died in the last fight moment only after its fear phase (`MomentResult.fell_late`),
    /// or bled out of his senses in it, of which the fight has no row: their side fears it in the next one.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fell_late: BTreeSet<ActorId>,
}

impl MoraleScene {
    pub fn is_empty(&self) -> bool {
        self.stress.is_empty() && self.config.is_none() && self.down.is_empty() && self.fell_late.is_empty()
    }
}

/// Which fighters are down now, by the scene actor (the world body, a hazard) or by the fight
/// (`senseless`). What becomes of one who left the scene, nobody here sees.
fn down_now(s: &Scene) -> BTreeMap<ActorId, Down> {
    let Some(f) = s.fight.as_ref() else { return BTreeMap::new() };
    let down = |a: ActorId| {
        let x = s.actors.get(&a)?;
        if f.has_status(a, FightStatus::Dead) || f.has_status(a, FightStatus::Drowned) || !x.alive {
            Some(Down::Dead)
        } else if x.unconscious || senseless(s, a) {
            Some(Down::Senseless)
        } else {
            None
        }
    };
    f.sides.keys().filter_map(|a| down(*a).map(|d| (*a, d))).collect()
}

/// Who is further down now than he was before.
fn new_falls(was: &BTreeMap<ActorId, Down>, now: &BTreeMap<ActorId, Down>) -> BTreeSet<ActorId> {
    now.iter().filter(|(a, d)| was.get(a).is_none_or(|w| w < d)).map(|(a, _)| *a).collect()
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
        // a current whose direction nobody knows has a speed and no vector: the fight tells the gap
        let all = s.env.as_ref().and_then(|e| e.water.as_ref()).filter(|w| w.depth_m > 0.0).map(|w| {
            let (flow_m_s, undirected_ms) = match w.flow_to {
                Some(to) => (Xy::new(0.0, 0.0).step(to, w.flow_ms), None),
                None => (Xy::new(0.0, 0.0), Some(w.flow_ms).filter(|ms| *ms > 0.0)),
            };
            FightWater { depth_m: w.depth_m, flow_m_s, undirected_ms }
        });
        SceneWater { zones: s.space.water.clone(), all }
    }
    /// The deepest water at a point; None = dry ground.
    pub fn at(&self, p: Xy) -> Option<FightWater> {
        let zone = crate::space::deepest_zone(&self.zones, p).map(|z| FightWater { depth_m: z.depth_m, flow_m_s: Xy::new(0.0, 0.0), undirected_ms: None });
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
    /// Who fainted or died since the last fight moment outside the fight (drowned by his world body,
    /// killed by a hazard). The fight has no row for such a fall, and it frightens his side all the same.
    pub fell: BTreeSet<ActorId>,
    /// Who fell in the last fight moment unknown to its fear phase (`MoraleScene.fell_late`).
    pub fell_late: BTreeSet<ActorId>,
    /// Wounds each fighter had before this moment (new ones are "self wounded").
    pub wounds_before: BTreeMap<ActorId, usize>,
    pub lux: Option<f64>,
    /// Lethality by wound severity 0..5 (config fight.self_wound_lethality), for a wound the body
    /// physics cannot judge, and the floor for a burn or a frostbite (`body::worst_new_lethality`).
    pub lethality: [f64; 6],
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
    /// Gaps of morale answers that still have a value (the fear the actor already holds): the port
    /// can answer a value or a gap, not both. `run_moment` moves them into `Scene.diag`.
    pub gaps: RefCell<Vec<Gap>>,
}

impl ScenePorts {
    pub fn of(s: &Scene) -> ScenePorts {
        let mut kernel = KernelPorts::new();
        kernel.round_s = s.step_s;
        kernel.judge = crate::fear::judge(s.config.rules);
        // one owner of a head under water and of the blood: the world body where there is one (w3 3.15)
        let embodied: BTreeSet<ActorId> = s.actors.values().filter(|a| a.world_body).map(|a| a.id).collect();
        kernel.water_breath_elsewhere = embodied.clone();
        kernel.blood_elsewhere = embodied;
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
        let fell = new_falls(&s.morale.down, &down_now(s));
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
        ScenePorts { kernel, fear, shift, cohesion, extras, fell, fell_late: s.morale.fell_late.clone(), wounds_before, lux: s.lux(), lethality: s.config.self_wound_lethality, traits, stress, morale, gaps: RefCell::default(), ground: fight_ground(s), water: SceneWater::of(s), at, swim_ms, movers, sheet_share, armor_kg, body: crate::body::params() }
    }

    /// What frightens a person fighter this moment (w2 3.11), each kind once.
    fn morale_events(&self, state: &FightState, actor: ActorId, sheet: &ActorSheet, events: &[FightEvent]) -> Vec<MoraleEventKind> {
        let my = state.sides.get(&actor);
        let mut ev: Vec<MoraleEventKind> = Vec::new();
        let allies: BTreeSet<ActorId> = state.sides.iter().filter(|(a, sd)| **a != actor && Some(*sd) == my).map(|(a, _)| *a).collect();
        let fell: BTreeSet<ActorId> = we_fight::kernel::fallen(events).into_iter().chain(self.fell.iter().chain(&self.fell_late).copied()).filter(|a| allies.contains(a)).collect();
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
        if let Some(lethality) = crate::body::worst_new_lethality(sheet, before, &self.lethality).filter(|l| *l > 0.0) {
            ev.push(MoraleEventKind::SelfWounded { lethality });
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

    /// The answer of a fear check that could not be made (DECISIONS 29: a gap, never a silent pass).
    /// Fear the scene holds stays in force and the gap is kept in `gaps`. Without held fear, or
    /// when the fight itself has the actor in a panic worse than the held fear, the answer is the
    /// gap, and the resolver leaves the fight's own state of the actor as it is.
    fn unmade_fear_check(&self, state: &FightState, actor: ActorId, gap: Gap) -> Known<MoraleResult> {
        let held = self.fear.get(&actor).copied().unwrap_or(FearState::Steady);
        if held == FearState::Steady || (held < FearState::Panic && state.has_status(actor, FightStatus::Panic)) {
            return Known::Gap(gap);
        }
        self.gaps.borrow_mut().push(gap);
        Known::Value(MoraleResult { effect: held, until_s: None })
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

/// Why a composure save says nothing about the actor's nerve.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SaveRefused {
    /// The kernel refuses the sheet.
    Sheet(we_checks::CheckError),
    /// The save refuses its input (an intensity that is no number).
    Save(we_checks::CheckError),
}

/// The composure save (p6 3.15) of a sheet at a fear intensity 0..100, under the check rules of `judge`, on
/// the dice of `root` under `key`: the fear it leaves, or why there is no answer.
pub(crate) fn composure_save(judge: &we_checks::Judge, sheet: &ActorSheet, x: f64, root: Stream, key: &we_checks::dice::RollKey) -> Result<FearState, SaveRefused> {
    use we_checks::saves::SaveEffect;
    let actor = we_fight::kernel::actor_of(sheet).map_err(SaveRefused::Sheet)?;
    let src = we_checks::dice::DiceSource::from_root(root, we_checks::dice::DiceScope::Scene);
    let r = judge.save_fear(&actor, x, &src, key).map_err(SaveRefused::Save)?;
    Ok(match r.effect {
        SaveEffect::Panic => FearState::Panic,
        SaveEffect::Shaken => FearState::Shaken,
        _ => FearState::Steady,
    })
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
    fn passive_attention(&self, observer: &ActorSheet, signal: &FightSignal, env: &FightEnv) -> Known<AttentionResult> {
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
    /// The body's aid rule (requests/we-body.md 10), see `KernelPorts::aid`.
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
    fn env_advance(&self, sheet: &ActorSheet, place: &PlaceEnv, seconds: f64, rng: Stream, effort_met: f64) -> Known<EnvStepResult> {
        self.kernel.env_advance(sheet, place, seconds, rng, effort_met)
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
    /// Morale (w2 3.11): events own_fell_near{count, of} (allies the fight's rows show fallen,
    /// those who fell late in its last moment, and those who fell outside the fight since then, each once),
    /// dark (light modifier < 0), water (standing
    /// in water), self_wounded{lethality} (worst wound of this moment by the body physics; one that
    /// threatens nothing, like a closed bruise, is no event), plus the space extras. No events: no fear
    /// check. x = fear_intensity + fear_shift, clamped to 0..100; one composure save on the stream the
    /// fight gives (keyed by it per moment and actor). The fear already held in the scene is a floor, also
    /// when the check cannot be made (`unmade_fear_check`: a gap that names the actor and the error). A
    /// creature (no person id) keeps the kernel rule.
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent], rng: Stream) -> Known<MoraleResult> {
        let held = self.fear.get(&actor).copied().unwrap_or(FearState::Steady);
        let floor = |mut r: MoraleResult| {
            if held > r.effect {
                r.effect = held;
            }
            Known::Value(r)
        };
        let unmade = |code: &'static str, e: &dyn std::fmt::Display| self.unmade_fear_check(state, actor, Gap::new(code).about(format!("{actor}:{e}")));
        let (Some(pid), Some(sheet)) = (actor.person(), state.bodies.get(&actor)) else {
            return match self.kernel.morale(state, actor, events, rng) {
                Known::Value(r) => floor(r),
                Known::Gap(g) => {
                    let g = if g.subject.is_some() { g } else { g.about(actor) };
                    self.unmade_fear_check(state, actor, g)
                }
            };
        };
        let ev = self.morale_events(state, actor, sheet, events);
        if ev.is_empty() {
            return floor(MoraleResult { effect: FearState::Steady, until_s: None });
        }
        let perceived: Vec<PerceivedMoraleEvent> = ev.into_iter().map(|kind| PerceivedMoraleEvent { perceiver: pid, kind }).collect();
        // every person of the scene has traits: one without is not in it, and nobody knows his nerve
        let Some(tr) = self.traits.get(&actor).copied() else { return self.unmade_fear_check(state, actor, Gap::new("fight.morale.traits").about(actor)) };
        let coh = self.cohesion.get(&actor).copied().unwrap_or(0.0);
        let stress = self.stress.get(&actor).copied().unwrap_or(0);
        let base = match fear_intensity(pid, &perceived, &tr, stress, coh, &self.morale) {
            Ok(x) => x,
            Err(e) => return unmade("fight.morale.intensity", &e),
        };
        let x = (base + self.shift.get(&actor).copied().unwrap_or(0.0)).clamp(0.0, 100.0);
        // a refused save says nothing about the fighter's nerve: unknown, not calm
        let effect = match composure_save(&self.kernel.judge, sheet, x, rng, &we_checks::dice::RollKey::from_raw(rng.key())) {
            Ok(effect) => effect,
            Err(SaveRefused::Sheet(e)) => return unmade("fight.morale.sheet", &e),
            Err(SaveRefused::Save(e)) => return unmade("fight.morale.save", &e),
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
///
/// Two parts of the env stay empty on purpose (DECISIONS 38). `body`: the world body owns heat and cold
/// and steps in the scene's own environment (w3 3.15). `blow_db` / `ambient_db`: in a scene hearing alone
/// does not make a fighter aware of a strike (s10 5.5 step 4), so the blow gives no sound signal.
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
        env: FightEnv { lux: s.lux().unwrap_or(0.0), footing: s.env.as_ref().map_or(Footing::Good, |e| e.ground.footing), situation: None, body: fight_body_env(s), blow_db: None, ambient_db: None },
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
        let (hungry, eats) = beast_drive(a, s.minute);
        // a person's body can do every move of the catalogue; a beast's record says what its body can do
        let species_card = a.beast.as_ref().and_then(|b| b.card);
        st.info.insert(a.id, CombatantInfo { kind, width_m: Some(geom::shoulder_m(a.height_m())), species, natural_weapons: natural, buoyancy_n: None, hungry, eats, species_card });
    }
    let live = st.active_sides().len() >= 2;
    s.fight = Some(st);
    sync_gear(s);
    // a new fight forms up anew (w2 3.7)
    s.space.form = crate::formations::FormState::default();
    // who is down already is no news to his side
    s.morale.down = down_now(s);
    s.morale.fell_late.clear();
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
            // a used one went back to the world broken (`ItemsLink::scene_end`): it dresses nothing more
            (_, "bandage") if it.state != ItemState::Broken => FightItemKind::Bandage,
            (_, "tourniquet") if it.state != ItemState::Broken => FightItemKind::Tourniquet,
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

/// Hunger and diet of a scene actor at scene minute `minute` (s10 2.8 FighterInfo.hungry / eats): a
/// beast is hungry while alive, a carnivore and past its digestion; it preys on the species of its diet,
/// a man-eater on persons too. A person has neither.
pub fn beast_drive(a: &crate::scene::SceneActor, minute: i64) -> (bool, BTreeSet<DietItem>) {
    let Some(b) = &a.beast else { return (false, BTreeSet::new()) };
    let mut eats: BTreeSet<DietItem> = b.prey.iter().copied().map(DietItem::Species).collect();
    if b.eats_humans {
        eats.insert(DietItem::Sapient);
    }
    (a.alive && b.carnivore && b.full_min <= minute, eats)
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
        // a holder on a hold order does not flee (w2 3.9): the move is dropped, he stands, and
        // `run_moment` reports it (`society::refused_flights`)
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

/// Fight rows whose target felt the actor (w3 3.6.5 contacts of events).
const CONTACT_CODES: [&str; 3] = ["hit", "free_strike", "grabbed"];

/// Out cold or dead by the sheet or the fight: a faint or unconscious condition, a blood loss nobody is
/// awake with, or a Fainted, Dead or Drowned status. A fighter without a world body (a beast) faints only
/// here: `SceneActor.unconscious` follows the world body and never tells of it.
pub fn senseless(s: &Scene, a: ActorId) -> bool {
    let by_sheet = s.actor(a).is_some_and(|x| {
        let out = [cond::FAINTED, cond::UNCONSCIOUS].iter().any(|c| we_fight::predicates::has_cond(&x.sheet, c));
        out || we_fight::kernel::actor_of(&x.sheet).is_ok_and(|b| !we_checks::actor::can_act(&b))
    });
    by_sheet || s.fight.as_ref().is_some_and(|f| [FightStatus::Fainted, FightStatus::Dead, FightStatus::Drowned].iter().any(|st| f.has_status(a, *st)))
}

/// Does `observer` notice `other` in the fight (w3 3.6.6, s10 5.5 step 4)? By sight or touch; hearing
/// alone is not enough. Sight = a current sight percept of the moment (`Scene.perception.last`) of
/// somebody inside the visual field: the perception pass looks all round and its bearing says only
/// "near" at arm's length, so the field is judged here from the facing. A beast's field is not in the
/// scene data: it sees all round, as the pass has it. Touch = `touching`. Asleep, out by the world body
/// or off the arena, one notices nothing. That the fight has him out (fainted, bled out, dead) is judged
/// by the resolver before it asks here (`we_fight::strike::noticed`), on its state within the moment.
pub fn notices(s: &Scene, observer: ActorId, other: ActorId) -> bool {
    use we_contracts::perception::PerceptSource;
    use we_perception::senses::{bearing::in_cone, observer::FIELD_DEG};
    let Some(me) = s.actor(observer).filter(|x| x.able()) else { return false };
    let (Some(p), Some(q)) = (me.pos, s.pos(other)) else { return false };
    let in_field = me.beast.is_some() || geom::rel_deg(p, me.facing, q).is_none_or(|r| in_cone(r, FIELD_DEG));
    let perceived = s.perception.last.get(&observer).is_some_and(|l| {
        l.iter().filter(|x| x.src == PerceptSource::Actor(other) && !x.flags.contains(&PerceptFlag::Stale)).any(|x| match x.level {
            PerceptLevel::Sight(v) => v != SightLevel::None && in_field,
            PerceptLevel::Touch(t) => t != TouchLevel::None,
            _ => false,
        })
    });
    perceived || touching(s, observer, p, other, q)
}

/// Touch contact between two fighters (w3 3.6.5): within the touch distance with no wall between (s08
/// 3.12), one holding the other, or a blow or a grab of `other` that `observer` felt last moment.
fn touching(s: &Scene, observer: ActorId, p: Xy, other: ActorId, q: Xy) -> bool {
    let near = p.dist(q) <= we_perception::senses::channels::TOUCH_M && !crate::perception::barrier(s, p, q).is_some_and(|b| b.sight_blocked);
    let holds = |a: ActorId, b: ActorId| s.fight.as_ref().and_then(|f| f.grabbed.get(&a)).is_some_and(|g| g.target == b);
    let felt = |e: &SceneEvent| {
        e.moment < s.moment && e.actor == Some(other) && e.target == Target::Actor(observer) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if CONTACT_CODES.contains(&code.as_str()))
    };
    near || holds(other, observer) || holds(observer, other) || s.events.iter().rev().take_while(|e| e.moment + 1 >= s.moment).any(felt)
}

/// The fight context of the scene's current moment (dice stream, moment length, who notices whom): the one
/// builder for the resolver, the options and the outcome, so they read the same fight. `see` is `notices`
/// over the scene; it counts once the scene has percepts. In a scene that never ran a perceive point the
/// fight falls back to its passive attention.
pub fn scene_ctx<'a>(s: &Scene, see: we_fight::ctx::Percepts<'a>) -> FightCtx<'a> {
    let mut ctx = FightCtx::new(s.key_stream("fight"), s.step_s);
    ctx.percepts = (!s.perception.last.is_empty()).then_some(see);
    ctx
}

/// Runs `f` with the fight rule context of the scene (ports, context, current moment) over the scene's
/// fight state; None without a fight.
pub fn with_cx<R>(s: &Scene, f: impl FnOnce(&we_fight::ctx::Cx, &FightState) -> R) -> Option<R> {
    let st = s.fight.as_ref()?;
    let ports = ScenePorts::of(s);
    let see = |a: ActorId, b: ActorId| notices(s, a, b);
    let ctx = scene_ctx(s, &see);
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

/// Resolves the moment over the scene as it is now. With the result comes who is dead by the fight's
/// own rule: a Dead or Drowned status, or a sheet no body lives with.
fn resolve_in(s: &Scene, state: &FightState, moves: &BTreeMap<ActorId, Move>, ports: &ScenePorts) -> Result<(MomentResult, BTreeSet<ActorId>), FightError> {
    let see = |a: ActorId, b: ActorId| notices(s, a, b);
    let ctx = scene_ctx(s, &see);
    let r = we_fight::resolve::resolve_moment(state, moves, &ctx, ports)?;
    let cx = we_fight::ctx::Cx { p: ports, ctx: &ctx, m: r.state.moment };
    let dead: BTreeSet<ActorId> = r.state.bodies.keys().copied().filter(|a| !we_fight::predicates::alive(&cx, &r.state, *a)).collect();
    Ok((r, dead))
}

/// A dead scene actor is out of the fight. The sheet may show no cause (killed by a hazard or in the
/// world body), so the status tells the fight; a drowned fighter already counts as drowned.
fn mark_dead(f: &mut FightState, a: ActorId) {
    let st = f.status.entry(a).or_default();
    st.insert(FightStatus::Out);
    if !st.contains(&FightStatus::Drowned) {
        st.insert(FightStatus::Dead);
    }
}

/// Takes a fighter who is not in the scene any more out of the fight: off the arena and fled, until he
/// comes back (`FightLink::before_inputs`).
fn mark_left(f: &mut FightState, a: ActorId) {
    f.arena.pos.remove(&a);
    f.status.entry(a).or_default().insert(FightStatus::Fled);
}

/// \[NEW\] These actors leave the scene while it goes on. The host calls this in the moment they go,
/// with all of them at once and while they are still among the actors, so that the end rules of that
/// moment see the fight without them. Who goes while the fight is live flees it; who goes after it is
/// over is no loss of his side, unless he had fled before. The engagement tally reads it
/// (`SocietyScene.left_fled`).
pub fn leave(s: &mut Scene, who: &[ActorId]) {
    let live = s.fight_live();
    let Some(f) = s.fight.as_mut() else { return };
    for a in who {
        if !f.sides.contains_key(a) {
            continue;
        }
        if live || f.has_status(*a, FightStatus::Fled) {
            s.society.left_fled.insert(*a);
        }
        mark_left(f, *a);
    }
}

/// The speed of the current in a fight row's data, m/s: `flow_ms` where the row tells it (a current of unknown
/// direction has no vector), else the length of `flow` (its east and north parts).
fn flow_speed(data: &serde_json::Value) -> Option<f64> {
    if let Some(ms) = data.get("flow_ms").and_then(|v| v.as_f64()) {
        return Some(ms);
    }
    match data.get("flow")?.as_array()?.as_slice() {
        [x, y] => Some(we_core::math::hypot(x.as_f64()?, y.as_f64()?)),
        _ => None,
    }
}

/// The gaps of a fight moment (events of code `gap`: what is missing, about whom) as rows of
/// `Scene.diag`, which the world logs. The subject is what the gap is about, else the actor of the
/// event, else the scene.
fn note_fight_gaps(s: &mut Scene, events: &[FightEvent]) {
    for e in events.iter().filter(|e| e.code.as_str() == we_fight::codes::Code::Gap.key()) {
        let text = |k: &str| e.data.get().get(k).and_then(|v| v.as_str());
        let subject = text("about").map(str::to_string).or_else(|| e.actor.map(|a| a.to_string())).unwrap_or_else(|| s.key.clone());
        s.gap(LinkId::Fight, text("what").unwrap_or("fight.gap_without_code"), subject);
    }
}

/// Runs one fight moment in place: the new state replaces the scene's, positions are mirrored back,
/// events become scene events and raw facts for the body link, gaps become rows of `Scene.diag`,
/// effects leave the scene.
///
/// The body of a fighter who left the scene takes no part: what it does now happens elsewhere, so here it
/// neither bleeds, faints, dies nor fears. The fight keeps it as it is, for the outcome counts it.
pub fn run_moment(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    sync_gear(s);
    refresh_bodies(s);
    let Some(mut state) = s.fight.clone() else { return vec![] };
    let (here, gone): (BTreeMap<ActorId, ActorSheet>, BTreeMap<ActorId, ActorSheet>) = std::mem::take(&mut state.bodies).into_iter().partition(|(a, _)| s.actors.contains_key(a));
    state.bodies = here;
    let fm = fight_moves(s, moves);
    let ports = ScenePorts::of(s);
    let resolved = resolve_in(s, &state, &fm, &ports);
    // the attacks of the moment go to the scene's ledger (p6 8.1), for the world to keep
    for rec in ports.kernel.take_attacks().iter() {
        if let Err(e) = s.attacks.insert(rec.clone()) {
            // one row per refused record: the diagnostics keep each subject once
            let about = format!("{}: {} {} -> {} {}: {e}", s.key, rec.id(), rec.attacker(), rec.defender(), rec.digest());
            s.gap(LinkId::Fight, "fight.attack_ledger", about);
        }
    }
    for g in ports.gaps.take() {
        let subject = g.subject.unwrap_or_else(|| s.key.clone());
        s.gap(LinkId::Fight, g.code.as_str(), subject);
    }
    let (r, dead) = match resolved {
        Ok(x) => x,
        Err(e) => {
            s.gap(LinkId::Fight, "fight.resolve", e.to_string());
            return vec![];
        }
    };
    note_fight_gaps(s, &r.events);
    let mut out = Vec::new();
    for (a, f) in &r.state.arena.facing {
        if let Some(x) = s.actors.get_mut(a) {
            x.facing = *f;
        }
    }
    for e in &r.events {
        let target = e.target.as_ref().and_then(|t| t.actor());
        let p_hit = e.data.get().get("p_hit").and_then(|v| v.as_f64());
        // a water row names the body in the water as its actor, and its target is a zone or nothing: he is
        // the one the water threatens
        let threatened = if crate::body::WATER_CODES.contains(&e.code.as_str()) { e.actor } else { target };
        // only a strike says whether its target was aware; the other facts are felt by whoever they happen to
        s.fight_facts.push(RawFightFact { code: e.code.as_str().to_string(), actor: e.actor, target: threatened, weapon: e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok()), p_hit, depth_m: e.data.get().get("depth_m").and_then(|v| v.as_f64()), flow_ms: flow_speed(e.data.get()), aware: e.data.get().get("aware").and_then(|v| v.as_bool()).unwrap_or(true) });
        let weapon = e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok());
        let cause = e.data.get().get("cause").and_then(|v| v.as_str()).map(str::to_string);
        let mut ev = SceneEvent::new(SceneEventKind::Fight { code: e.code.as_str().to_string(), forced: e.forced, weapon, part: e.part, cause }, e.actor, s.moment);
        if let Some(t) = target {
            ev = ev.on(Target::Actor(t));
        }
        out.push(ev);
        // A death the fight can explain (shock, a choke, cold, heat) says of what. A `died` row without
        // a cause makes no `Death` event: the world then asks the body, and notes a gap if it is silent.
        if e.code.as_str() == we_fight::codes::Code::Died.key() {
            if let Some(cause) = e.data.get().get("cause").and_then(|v| v.as_str()) {
                out.push(SceneEvent::new(SceneEventKind::Death { cause: DeathCause::Other(cause.to_string()) }, e.actor, s.moment));
            }
        }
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
            if dead.contains(a) {
                x.alive = false;
            }
        }
    }
    crate::society::note_fight_deeds(s, &r.events);
    // a holder's dropped flight is a failure row of his own; last, because the forced phase (w3 3.12.1)
    // is read from the head of the rows
    out.extend(crate::society::refused_flights(s, moves, &r.events));
    s.effects.extend(r.effects);
    mirror_gear(s, &r.state);
    // what the fight used up (a bandage on a wound) is gone from the scene too, else `sync_gear` brings it back
    for i in state.items.keys().filter(|i| !r.state.items.contains_key(*i)) {
        s.consume(*i);
    }
    let mut st = r.state;
    st.bodies.extend(gone);
    // the dead stop counting for their side now, not from the next moment on
    for a in &dead {
        mark_dead(&mut st, *a);
    }
    for (a, p) in st.arena.pos.iter_mut() {
        if let Some(q) = s.actors.get(a).and_then(|x| x.pos) {
            *p = q;
        }
    }
    s.fight = Some(st);
    let down = down_now(s);
    // a faint of blood loss alone comes after the shock phase and has no row
    let told = we_fight::kernel::fallen(&r.events);
    let untold = new_falls(&s.morale.down, &down).into_iter().filter(|a| !told.contains(a) && !ports.fell.contains(a));
    s.morale.fell_late = r.fell_late.into_iter().chain(untold).collect();
    s.morale.down = down;
    out
}

/// The fight's body copies follow the scene sheets before every fight moment: wounds and
/// conditions laid on by other links since the last moment (fire burns, hazard harm, aid of the
/// touch link) are seen by the resolver and never overwritten by the stale copy. The fighters'
/// hunger and diet follow the scene's beasts the same way (a beast fed or killed since is not hungry).
pub fn refresh_bodies(s: &mut Scene) {
    let minute = s.minute;
    let rows: Vec<(ActorId, ActorSheet, (bool, BTreeSet<DietItem>))> = s.actors.values().map(|a| (a.id, a.sheet.clone(), beast_drive(a, minute))).collect();
    if let Some(f) = s.fight.as_mut() {
        for (a, sh, (hungry, eats)) in rows {
            if let Some(b) = f.bodies.get_mut(&a) {
                *b = sh;
            }
            if let Some(i) = f.info.get_mut(&a) {
                i.hungry = hungry;
                i.eats = eats;
            }
        }
    }
}

/// \[NEW\] Grapples end when the two are no longer within reach of each other (fist reach plus
/// both body radii) or one of them has left the arena. They end by the fight's own rule
/// (`Op::Release`): the last body hold on a captive takes his Grabbed status and condition with it, in
/// the fight and on the scene sheet, and the world hears that the hold is over.
pub fn release_out_of_reach(s: &mut Scene) {
    let Some(f) = s.fight.as_ref() else { return };
    let at = |a: ActorId| s.actors.get(&a).and_then(|x| x.pos.map(|p| (p, x.r_body())));
    let in_reach = |h: ActorId, t: ActorId| match (at(h), at(t)) {
        (Some((p, rp)), Some((q, rq))) => p.dist(q) <= geom::FIST_REACH_M + rp + rq + 1e-9,
        _ => false,
    };
    let ended: Vec<(ActorId, Grab)> = f.grabbed.iter().filter(|(h, g)| !in_reach(**h, g.target)).map(|(h, g)| (*h, g.clone())).collect();
    if ended.is_empty() {
        return;
    }
    refresh_bodies(s);
    let ports = ScenePorts::of(s);
    let Some(f) = s.fight.as_mut() else { return };
    for (h, g) in ended {
        apply_op(f, &Op::Release(h, g.target), &ports);
        if let (Some(b), Some(x)) = (f.bodies.get(&g.target), s.actors.get_mut(&g.target)) {
            x.sheet = b.clone();
        }
        if g.what == GrabWhat::Body {
            s.effects.push(Effect::Grab { who: h, target: g.target, on: false });
        }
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
    /// sheets, the light, footing and ground of the moment, grapples out of reach released. A fighter who
    /// is no longer in the scene has fled the fight.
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
                        // who had left the scene (below) and came back is in the fight again
                        if f.arena.pos.insert(a, p).is_none() {
                            if let Some(st) = f.status.get_mut(&a) {
                                st.remove(&FightStatus::Fled);
                            }
                        }
                    }
                    None => {
                        f.status.entry(a).or_default().insert(FightStatus::Fled);
                    }
                }
                if !alive {
                    mark_dead(f, a);
                }
            }
            let left: Vec<ActorId> = f.sides.keys().copied().filter(|a| !s.actors.contains_key(a)).collect();
            for a in left {
                mark_left(f, a);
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
            let (hungry, eats) = beast_drive(&me, s.minute);
            if hungry && eats.contains(&DietItem::Sapient) {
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
    use crate::fixtures::*;
    use crate::scene::{BeastInfo, MoveRec, Percepts, SceneActor};
    use we_core::id::{CreatureId, WorldSeed};
    use we_core::scale::BodyPart;

    /// Water over the whole place, flowing towards the bearing `to_deg`.
    fn water(depth_m: f64, flow_ms: f64, to_deg: f64) -> we_contracts::env::WaterAt {
        we_contracts::env::WaterAt { depth_m, flow_ms, flow_to: Some(we_core::units::Compass::new(to_deg)), temp_c: Some(20.0), temp_gap: None, temp_hours_needed: None, bottom: PropKey::new("sand").unwrap(), kind: PropKey::new("lake").unwrap(), wade: WadeLevel::Waist, lake_depth_m: None, temp_window_full: true }
    }

    fn strike_at(by: ActorId, at: ActorId) -> Moves {
        [(by, MoveRec { fight: Some("strike".into()), target: Target::Actor(at), ..MoveRec::default() })].into()
    }

    /// Person 1 strikes person 2 at arm's length, from behind or face to face: the scene after the moment.
    fn struck(key: &str, from_behind: bool) -> (Scene, ActorId) {
        let mut s = scene(key);
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 5.5, 5.0, 2);
        let (pa, pb) = (Xy::new(5.0, 5.0), Xy::new(5.5, 5.0));
        let facing = if from_behind { pa.bearing_to(pb) } else { pb.bearing_to(pa) };
        s.actors.get_mut(&b).unwrap().facing = facing.unwrap();
        assert!(open_fight(&mut s));
        run_moment(&mut s, &strike_at(a, b));
        (s, b)
    }

    fn strike_facts(s: &Scene, target: ActorId) -> Vec<&RawFightFact> {
        s.fight_facts.iter().filter(|f| f.target == Some(target) && crate::body::STRIKE_CODES.contains(&f.code.as_str())).collect()
    }

    #[test]
    fn the_scene_learns_whether_the_target_noticed_the_strike() {
        for (from_behind, aware) in [(true, false), (false, true)] {
            let (s, b) = struck("aware", from_behind);
            let facts = strike_facts(&s, b);
            assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
            assert_eq!(facts[0].aware, aware, "from behind: {from_behind}");
        }
    }

    #[test]
    fn an_unnoticed_miss_from_behind_frightens_nobody() {
        let mut misses = 0;
        for n in 0..200 {
            let (mut s, b) = struck(&format!("rear-{n}"), true);
            if strike_facts(&s, b).iter().any(|f| f.code == "miss") {
                misses += 1;
                let ev = crate::body::fear_step(&mut s);
                assert!(!ev.iter().any(|e| e.actor == Some(b)), "{ev:?}");
            }
        }
        assert!(misses > 0, "some of the blows miss");
    }

    #[test]
    fn own_wounds_frighten_by_the_body_physics_and_the_table_is_the_fallback() {
        let mut s = scene("self-wounded");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 18.0, 18.0, 2);
        assert!(open_fight(&mut s));
        let st = s.fight.clone().unwrap();
        let wound = |n: u64, part: Option<BodyPart>, kind: WoundKind, sev: u8| Wound::new(WoundId(n), part, kind, sev, start());
        let with = |ws: &[Wound]| {
            let mut st = st.clone();
            st.bodies.get_mut(&a).unwrap().wounds.extend(ws.iter().cloned());
            st
        };
        let bruise = wound(1, Some(BodyPart::Chest), WoundKind::Blunt, 3);
        // grave, but he lives: the dead make no save
        let mut grave = wound(2, Some(BodyPart::Chest), WoundKind::Cut, 4);
        grave.bleed_ml_min = 60.0;
        let somewhere = wound(3, None, WoundKind::Blunt, 3);
        let afraid = |table: f64, before: usize, ws: &[Wound]| {
            let mut ports = ScenePorts::of(&s);
            ports.lethality = [table; 6];
            ports.wounds_before.insert(a, before);
            let st = with(ws);
            (0..200u64).filter(|i| ports.morale(&st, a, &[], Stream::root(WorldSeed(*i))).value().unwrap().effect != FearState::Steady).count()
        };
        // the physics judges a wound it can judge, whatever the table says
        assert_eq!(afraid(1.0, 0, std::slice::from_ref(&bruise)), 0, "a closed bruise loses no blood");
        assert!(afraid(0.0, 0, std::slice::from_ref(&grave)) > 0);
        assert!(afraid(0.0, 0, &[grave.clone(), bruise]) > 0, "the worst wound counts, not the last");
        assert_eq!(afraid(1.0, 1, &[grave]), 0, "an old wound");
        // no body part: the table
        assert!(afraid(1.0, 0, std::slice::from_ref(&somewhere)) > 0);
        assert_eq!(afraid(0.0, 0, &[somewhere]), 0);
        // a burn does not bleed: the table is the floor
        let burn = wound(4, Some(BodyPart::Chest), WoundKind::Burn, 3);
        assert!(afraid(1.0, 0, std::slice::from_ref(&burn)) > 0);
        assert_eq!(afraid(0.0, 0, &[burn]), 0);
    }

    #[test]
    fn an_ally_who_falls_outside_the_fight_frightens_his_side_once() {
        type Fall = fn(&mut Scene, ActorId);
        // as the world body leaves it: no row of the fight
        let faints: Fall = |s, a| s.actors.get_mut(&a).unwrap().unconscious = true;
        let drowns: Fall = |s, a| {
            s.actors.get_mut(&a).unwrap().alive = false;
            s.fight.as_mut().unwrap().status.entry(a).or_default().insert(FightStatus::Drowned);
        };
        let frightened = |foe: bool, fall: Fall| {
            let once = |n: u32| {
                let mut s = scene(&format!("fell-outside-{n}"));
                let a = add_side(&mut s, 1, 2.0, 2.0, 1);
                let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
                let enemy = add_side(&mut s, 3, 18.0, 18.0, 2);
                let who = if foe { enemy } else { ally };
                assert!(open_fight(&mut s));
                run_moment(&mut s, &Moves::new());
                s.advance_clock();
                assert!(ScenePorts::of(&s).fell.is_empty());
                fall(&mut s, who);
                FightLink.before_inputs(&mut s).unwrap();
                assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([who]));
                let ev = run_moment(&mut s, &Moves::new());
                let row = |x: ActorId, codes: &[&str]| ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())));
                assert!(!row(who, &we_fight::kernel::FELL_CODES), "{ev:?}");
                assert!(ScenePorts::of(&s).fell.is_empty(), "a fall counts in one moment");
                row(a, &["panic", "shaken"])
            };
            (0..40).filter(|n| once(*n)).count()
        };
        for fall in [faints, drowns] {
            assert!(frightened(false, fall) > 0);
            assert_eq!(frightened(true, fall), 0, "a fallen foe frightens nobody");
        }
    }

    #[test]
    fn a_comrade_who_falls_after_the_fear_phase_counts_in_the_next_moment_only() {
        let row = |ev: &[SceneEvent], x: ActorId, codes: &[&str]| ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())));
        let fear = ["panic", "shaken"];
        let (mut fell, mut afraid) = (0, 0);
        for n in 0..200 {
            let mut s = scene(&format!("fell-late-{n}"));
            let a = add_side(&mut s, 1, 2.0, 2.0, 1);
            let ally = add_side(&mut s, 2, 10.0, 10.0, 1);
            let foe = add_side(&mut s, 3, 10.5, 10.0, 2);
            assert!(open_fight(&mut s));
            // a shove moves its target after the fear phase, and he may lose his feet where he lands
            let shove: Moves = [(foe, MoveRec { fight: Some("shove".into()), target: Target::Actor(ally), ..MoveRec::default() })].into();
            let ev = run_moment(&mut s, &shove);
            assert!(!row(&ev, a, &fear), "nobody had fallen yet: {ev:?}");
            if !row(&ev, ally, &["fell"]) {
                assert!(!s.morale.fell_late.contains(&ally));
                continue;
            }
            fell += 1;
            assert!(ScenePorts::of(&s).fell_late.contains(&ally));
            s.advance_clock();
            let ev = run_moment(&mut s, &Moves::new());
            afraid += usize::from(row(&ev, a, &fear));
            assert!(ScenePorts::of(&s).fell_late.is_empty(), "a fall counts in one moment");
        }
        assert!(fell > 0 && afraid > 0, "fell {fell}, afraid {afraid}");
    }

    #[test]
    fn a_fighter_who_stays_fainted_falls_once() {
        let row = |ev: &[SceneEvent], x: ActorId, codes: &[&str]| ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if codes.contains(&code.as_str())));
        let (mut collapsed, mut stayed) = (0, 0);
        for n in 0..60 {
            let mut s = scene(&format!("stays-down-{n}"));
            add_side(&mut s, 1, 2.0, 2.0, 1);
            let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
            add_side(&mut s, 3, 18.0, 18.0, 2);
            // class 3 blood loss: awake, and the shock save mostly fails
            bleed(&mut s, ally, 0.35, 0.0);
            assert!(open_fight(&mut s));
            if !row(&run_moment(&mut s, &Moves::new()), ally, &["collapsed"]) {
                continue;
            }
            collapsed += 1;
            for _ in 0..4 {
                s.advance_clock();
                FightLink.before_inputs(&mut s).unwrap();
                let ports = ScenePorts::of(&s);
                assert!(!ports.fell.contains(&ally) && !ports.fell_late.contains(&ally), "his side feared his fall already");
                let ev = run_moment(&mut s, &Moves::new());
                assert!(!row(&ev, ally, &we_fight::kernel::FELL_CODES), "{ev:?}");
                if !s.fight.as_ref().unwrap().has_status(ally, FightStatus::Fainted) {
                    break;
                }
                stayed += 1;
            }
        }
        assert!(collapsed > 0 && stayed > 0, "collapsed {collapsed}, stayed down {stayed}");
    }

    #[test]
    fn a_fighter_out_from_blood_loss_at_the_opening_never_falls() {
        for n in 0..20 {
            let mut s = scene(&format!("bled-before-{n}"));
            add_side(&mut s, 1, 2.0, 2.0, 1);
            let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
            add_side(&mut s, 3, 18.0, 18.0, 2);
            // unconscious by the blood alone: no status and no condition tells it
            bleed(&mut s, ally, 0.45, 0.0);
            assert!(open_fight(&mut s));
            for i in 0..10 {
                FightLink.before_inputs(&mut s).unwrap();
                let ports = ScenePorts::of(&s);
                assert!(!ports.fell.contains(&ally) && !ports.fell_late.contains(&ally), "scene {n}, moment {i}: he was down at the opening");
                let ev = run_moment(&mut s, &Moves::new());
                let told = |code: &str| code == "shock" || we_fight::kernel::FELL_CODES.contains(&code);
                assert!(!ev.iter().any(|e| e.actor == Some(ally) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if told(code.as_str()))), "scene {n}, moment {i}: {ev:?}");
                s.advance_clock();
            }
            assert!(senseless(&s, ally), "scene {n}");
        }
    }

    #[test]
    fn a_shove_in_the_water_of_the_scene_takes_the_head_under() {
        let mut won = 0;
        for n in 0..60 {
            let mut s = scene(&format!("shoved-under-{n}"));
            let a = add_side(&mut s, 1, 10.0, 10.0, 1);
            let foe = add_side(&mut s, 2, 10.5, 10.0, 2);
            s.env.as_mut().unwrap().water = Some(water(2.5, 0.0, 90.0));
            assert!(open_fight(&mut s));
            let shove: Moves = [(foe, MoveRec { fight: Some("shove".into()), target: Target::Actor(a), ..MoveRec::default() })].into();
            let ev = run_moment(&mut s, &shove);
            let row = |what: &str| ev.iter().any(|e| e.actor == Some(a) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == what));
            if !row("pushed") {
                continue;
            }
            won += 1;
            assert!(row("into_water") && row("under") && !row("fell"), "{ev:?}");
            assert!(s.fight.as_ref().unwrap().has_status(a, FightStatus::Under));
            let facts: Vec<&RawFightFact> = s.fight_facts.iter().filter(|f| f.code == "into_water").collect();
            assert_eq!(facts.len(), 1, "{facts:?}");
            assert_eq!((facts[0].target, facts[0].depth_m, facts[0].flow_ms), (Some(a), Some(2.5), Some(0.0)));
        }
        assert!(won > 0);
    }

    #[test]
    fn the_scene_current_is_the_step_of_its_bearing() {
        let zone = |flow_to: Option<we_core::units::Compass>| {
            let mut s = scene("current");
            s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt { flow_to, ..water(1.0, 2.0, 0.0) });
            let w = ScenePorts::of(&s).water.at(Xy::new(1.0, 1.0)).expect("water everywhere");
            (w.flow_m_s, w.undirected_ms)
        };
        let east = we_core::units::Compass::new(90.0);
        assert_eq!(zone(Some(east)), (Xy::new(0.0, 0.0).step(east, 2.0), None));
        assert_eq!(zone(None), (Xy::new(0.0, 0.0), Some(2.0)));
    }

    #[test]
    fn a_death_after_a_faint_is_another_fall_and_one_down_at_the_opening_is_none() {
        let mut s = scene("fell-twice");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 18.0, 18.0, 2);
        s.actors.get_mut(&a).unwrap().unconscious = true;
        open_fight(&mut s);
        assert!(ScenePorts::of(&s).fell.is_empty());
        s.actors.get_mut(&a).unwrap().alive = false;
        assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([a]));
    }

    /// Sets the blood loss of a fighter to a share of his blood, less `short_l` litres.
    fn bleed(s: &mut Scene, a: ActorId, share: f64, short_l: f64) {
        let sheet = &mut s.actors.get_mut(&a).unwrap().sheet;
        let volume_l = we_checks::body_ref::blood_volume_l(&we_fight::kernel::actor_of(sheet).unwrap().body);
        sheet.blood_lost_l = share * volume_l - short_l;
    }

    /// An open artery of the leg: 60 ml in a moment of 6 s.
    fn open_artery() -> Wound {
        let mut leg = Wound::new(WoundId(9), Some(BodyPart::LeftLeg), WoundKind::Cut, 5, start());
        leg.bleed_ml_min = 600.0;
        leg
    }

    #[test]
    fn an_ally_who_bled_out_of_his_senses_since_the_last_moment_is_a_fall() {
        let mut s = scene("bled-between");
        add_side(&mut s, 1, 2.0, 2.0, 1);
        let ally = add_side(&mut s, 2, 3.5, 2.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        s.advance_clock();
        // no world body, no status, no condition: only the blood tells
        bleed(&mut s, ally, 0.45, 0.0);
        FightLink.before_inputs(&mut s).unwrap();
        assert!(!s.actors[&ally].unconscious);
        assert_eq!(ScenePorts::of(&s).fell, BTreeSet::from([ally]));
        run_moment(&mut s, &Moves::new());
        let ports = ScenePorts::of(&s);
        assert!(ports.fell.is_empty() && !ports.fell_late.contains(&ally), "a fall counts in one moment");
    }

    #[test]
    fn an_ally_who_bleeds_out_of_his_senses_in_the_moment_counts_in_the_next() {
        let mut untold = 0;
        for n in 0..200 {
            let mut s = scene(&format!("bled-within-{n}"));
            add_side(&mut s, 1, 2.0, 2.0, 1);
            let ally = add_side(&mut s, 2, 10.0, 10.0, 1);
            add_side(&mut s, 3, 18.0, 18.0, 2);
            // 10 ml short of the loss nobody is awake with
            bleed(&mut s, ally, 0.4, 0.01);
            s.actors.get_mut(&ally).unwrap().sheet.wounds.push(open_artery());
            assert!(open_fight(&mut s));
            assert!(s.morale.down.is_empty());
            let ev = run_moment(&mut s, &Moves::new());
            assert!(senseless(&s, ally));
            // most collapse of shock before that, and the fight tells it
            let told = ev.iter().any(|e| e.actor == Some(ally) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if we_fight::kernel::FELL_CODES.contains(&code.as_str())));
            let ports = ScenePorts::of(&s);
            assert_eq!(ports.fell_late.contains(&ally), !told, "{ev:?}");
            assert!(ports.fell.is_empty());
            untold += usize::from(!told);
        }
        assert!(untold > 0);
    }

    #[test]
    fn a_fighter_who_left_the_scene_is_out_of_the_fight_and_his_body_is_left_alone() {
        let mut s = scene("leaver");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 3.5, 2.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        s.actors.get_mut(&a).unwrap().world_body = true;
        // the dark asks for a fear save, the blood loss for a shock save, and the next 10 ml kill
        s.env.as_mut().unwrap().lux = 0.0;
        bleed(&mut s, a, 0.5, 0.01);
        s.actors.get_mut(&a).unwrap().sheet.wounds.push(open_artery());
        assert!(open_fight(&mut s));
        let body = s.fight.as_ref().unwrap().bodies[&a].clone();
        s.actors.remove(&a);
        for _ in 0..5 {
            FightLink.before_inputs(&mut s).unwrap();
            let f = s.fight.as_ref().unwrap();
            assert!(f.has_status(a, FightStatus::Fled) && !f.active().contains(&a) && !f.arena.pos.contains_key(&a));
            let ev = run_moment(&mut s, &Moves::new());
            assert!(!ev.iter().any(|e| e.actor == Some(a)), "{ev:?}");
            assert_eq!(s.fight.as_ref().unwrap().bodies[&a], body);
            s.advance_clock();
        }
        assert!(with_cx(&s, |cx, st| we_fight::outcome::losses(cx, st).fled).unwrap().contains(&a), "the outcome still counts him");
        // what becomes of him elsewhere is no news here
        s.fight.as_mut().unwrap().status.entry(a).or_default().insert(FightStatus::Drowned);
        assert!(ScenePorts::of(&s).fell.is_empty());
    }

    #[test]
    fn a_fighter_who_left_the_scene_and_came_back_is_in_the_fight_again() {
        let mut s = scene("comes-back");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 3.5, 2.0, 1);
        add_side(&mut s, 3, 18.0, 18.0, 2);
        assert!(open_fight(&mut s));
        let me = s.actors.remove(&a).unwrap();
        FightLink.before_inputs(&mut s).unwrap();
        assert!(s.fight.as_ref().unwrap().has_status(a, FightStatus::Fled));
        run_moment(&mut s, &Moves::new());
        s.advance_clock();
        s.actors.insert(a, me);
        FightLink.before_inputs(&mut s).unwrap();
        assert!(s.fight.as_ref().unwrap().active().contains(&a));
        run_moment(&mut s, &Moves::new());
        assert!(s.pos(a).is_some(), "the fight does not take him off the arena again");
    }

    #[test]
    fn the_nerve_of_a_person_without_traits_is_unknown() {
        let mut s = scene("no-traits");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 18.0, 18.0, 2);
        s.env.as_mut().unwrap().lux = 0.0;
        assert!(open_fight(&mut s));
        let mut ports = ScenePorts::of(&s);
        ports.traits.remove(&a);
        let r = ports.morale(s.fight.as_ref().unwrap(), a, &[], Stream::root(WorldSeed(1)));
        assert_eq!(r.gap(), Some(&we_core::gap::Gap::new("fight.morale.traits").about(a)), "{r:?}");
    }

    #[test]
    fn a_captive_is_free_when_his_holder_leaves() {
        let mut s = scene("holder-leaves");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 5.5, 5.0, 2);
        assert!(open_fight(&mut s));
        let key = ConditionKey::new(cond::GRABBED).unwrap();
        let ports = ScenePorts::of(&s);
        let f = s.fight.as_mut().unwrap();
        for op in [Op::Grab(a, Grab { target: b, what: GrabWhat::Body, item: None }), Op::Cond(b, key.clone(), true, None), Op::Status(b, FightStatus::Grabbed, true)] {
            apply_op(f, &op, &ports);
        }
        s.actors.get_mut(&b).unwrap().sheet = f.bodies[&b].clone();
        // the status, the condition in the fight and the one on the scene sheet
        let marks = |s: &Scene| {
            let f = s.fight.as_ref().unwrap();
            [f.has_status(b, FightStatus::Grabbed), f.bodies[&b].conditions.contains_key(&key), s.actors[&b].sheet.conditions.contains_key(&key)]
        };
        FightLink.before_inputs(&mut s).unwrap();
        assert_eq!(marks(&s), [true; 3], "within reach the hold lasts");
        assert!(s.effects.is_empty());
        // he leaves the scene, as we-world does it
        s.fight.as_mut().unwrap().arena.pos.remove(&a);
        s.actors.remove(&a);
        FightLink.before_inputs(&mut s).unwrap();
        assert!(s.fight.as_ref().unwrap().grabbed.is_empty());
        assert_eq!(marks(&s), [false; 3]);
        assert_eq!(s.effects, vec![Effect::Grab { who: a, target: b, on: false }], "the world's hold ends too");
        run_moment(&mut s, &Moves::new());
        assert_eq!(marks(&s), [false; 3]);
    }

    #[test]
    fn a_gap_of_the_fight_reaches_the_scene_with_its_code_and_fighter() {
        let mut s = scene("fight-gap");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        let b = add_side(&mut s, 2, 18.0, 18.0, 2);
        // darkness calls for a fear save; a shift that is no number makes the save of one fighter impossible
        s.env.as_mut().unwrap().lux = 0.0;
        s.society.fear.insert(a, f64::NAN);
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        let told = |who: ActorId| s.diag.iter().any(|d| d.link == LinkId::Fight && d.code == "fight.morale.save" && d.subject.starts_with(&format!("{who}:")));
        assert!(told(a) && !told(b), "{:?}", s.diag);
    }

    #[test]
    fn every_death_of_the_fight_kills_the_scene_actor() {
        let fight = |key: &str| {
            let mut s = scene(key);
            let a = add_side(&mut s, 1, 2.0, 2.0, 1);
            add_side(&mut s, 2, 18.0, 18.0, 2);
            assert!(open_fight(&mut s));
            (s, a)
        };
        let (mut s, a) = fight("unhurt");
        run_moment(&mut s, &Moves::new());
        assert!(s.actors[&a].alive);
        let (mut s, a) = fight("drowned");
        s.fight.as_mut().unwrap().status.entry(a).or_default().insert(FightStatus::Drowned);
        run_moment(&mut s, &Moves::new());
        assert!(!s.actors[&a].alive, "drowned");
        let (mut s, a) = fight("mortal");
        s.actors.get_mut(&a).unwrap().sheet.wounds.push(Wound::new(WoundId(9), Some(BodyPart::Chest), WoundKind::Pierce, 5, start()));
        run_moment(&mut s, &Moves::new());
        assert!(!s.actors[&a].alive, "a mortal wound");
    }

    #[test]
    fn a_beast_killed_in_the_fight_ends_it_and_stays_where_it_fell() {
        let fight = |key: &str| {
            let mut s = scene(key);
            add_side(&mut s, 1, 8.0, 10.0, 1);
            let wolf = ActorId::Creature(CreatureId(7));
            let mut x = SceneActor::person(wolf, Xy::new(10.0, 10.0));
            x.side = Some(SideId(2));
            x.hands = vec![];
            x.beast = Some(BeastInfo { flee_m: 5.0, speed_m_min: 300.0, full_min: i64::MAX, ..BeastInfo::default() });
            s.actors.insert(wolf, x);
            assert!(open_fight(&mut s));
            (s, wolf)
        };
        let falls = |mut s: Scene, wolf: ActorId| {
            run_moment(&mut s, &Moves::new());
            assert!(!s.actors[&wolf].alive);
            assert!(!s.fight_live(), "one side is left: {:?}", s.fight.as_ref().map(|f| &f.status));
            let at = s.pos(wolf);
            assert!(BeastLink::step(&mut s).is_empty());
            assert_eq!(s.pos(wolf), at, "a carcass does not run from the person beside it");
        };
        let (mut s, wolf) = fight("wolf-mortal");
        s.actors.get_mut(&wolf).unwrap().sheet.wounds.push(Wound::new(WoundId(9), Some(BodyPart::Chest), WoundKind::Pierce, 5, start()));
        falls(s, wolf);
        let (mut s, wolf) = fight("wolf-drowned");
        s.fight.as_mut().unwrap().status.entry(wolf).or_default().insert(FightStatus::Drowned);
        falls(s, wolf);
    }

    #[test]
    fn a_panic_already_held_needs_no_save() {
        let mut s = scene("held-panic");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        let b = add_side(&mut s, 2, 18.0, 18.0, 2);
        s.env.as_mut().unwrap().lux = 0.0;
        for x in [a, b] {
            s.society.fear.insert(x, f64::NAN);
        }
        s.actors.get_mut(&a).unwrap().fear = FearState::Panic;
        s.actors.get_mut(&b).unwrap().fear = FearState::Shaken;
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        let f = s.fight.as_ref().unwrap();
        assert!(f.has_status(a, FightStatus::Panic), "no save calms a panic");
        // shaken may become panic or not: that is unknown, and he stays shaken
        assert!(!f.has_status(b, FightStatus::Panic));
        // neither save was made: both are told (DECISIONS 29)
        for x in [a, b] {
            assert!(s.diag.iter().any(|d| d.code == "fight.morale.save" && d.subject.starts_with(&format!("{x}:"))), "{x}: {:?}", s.diag);
        }
    }

    /// Person 1 with a spear strikes person 2 from `gap_m` south of him in a scene that has percepts;
    /// person 2 faces `facing_deg`. Was the target aware?
    fn aware_of_spear(gap_m: f64, facing_deg: f64, prepare: impl FnOnce(&mut Scene, ActorId, ActorId)) -> bool {
        let mut s = scene("notice");
        let a = add_side(&mut s, 1, 5.0, 5.0 - gap_m, 1);
        let b = add_side(&mut s, 2, 5.0, 5.0, 2);
        give(&mut s, 50, "spear", ItemKind::Weapon, 2.0, a);
        s.actors.get_mut(&b).unwrap().facing = we_core::units::Compass::new(facing_deg);
        assert!(open_fight(&mut s));
        prepare(&mut s, a, b);
        crate::registry::standard().perceive(&mut s, &mut Percepts::new()).unwrap();
        run_moment(&mut s, &strike_at(a, b));
        let facts = strike_facts(&s, b);
        assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
        facts[0].aware
    }

    #[test]
    fn a_scene_fighter_notices_by_sight_or_touch_only() {
        let nothing = |_: &mut Scene, _: ActorId, _: ActorId| {};
        assert!(aware_of_spear(1.5, 180.0, nothing), "face to face");
        assert!(!aware_of_spear(1.5, 0.0, nothing), "out of the visual field, out of touch");
        assert!(aware_of_spear(0.5, 0.0, nothing), "within touch");
        assert!(!aware_of_spear(1.5, 180.0, |s, _, b| s.actors.get_mut(&b).unwrap().asleep = true), "asleep");
        // a shout behind the back is heard, and hearing alone is not enough
        assert!(!aware_of_spear(1.5, 0.0, |s, a, _| {
            s.perception.spoke.insert(a, Volume::Shout);
        }));
    }

    /// Persons 1 and 2, 1.5 m apart, after a perceive point; 2 turns his back on 1 or faces him.
    fn seen_at_spear_length(away: bool, prepare: impl FnOnce(&mut Scene, ActorId)) -> (Scene, ActorId, ActorId) {
        let mut s = scene("field");
        let a = add(&mut s, 1, 5.0, 3.5);
        let b = add(&mut s, 2, 5.0, 5.0);
        s.actors.get_mut(&b).unwrap().facing = we_core::units::Compass::new(if away { 0.0 } else { 180.0 });
        prepare(&mut s, b);
        crate::registry::standard().perceive(&mut s, &mut Percepts::new()).unwrap();
        (s, a, b)
    }

    #[test]
    fn a_beast_sees_all_round_and_a_person_does_not() {
        let (s, a, b) = seen_at_spear_length(true, |_, _| {});
        assert!(!notices(&s, b, a));
        let (s, a, b) = seen_at_spear_length(true, |s, b| s.actors.get_mut(&b).unwrap().beast = Some(BeastInfo::default()));
        assert!(notices(&s, b, a));
    }

    #[test]
    fn a_stale_percept_is_no_notice() {
        let (mut s, a, b) = seen_at_spear_length(false, |_, _| {});
        assert!(notices(&s, b, a));
        for x in s.perception.last.get_mut(&b).unwrap() {
            x.flags.push(PerceptFlag::Stale);
        }
        assert!(!notices(&s, b, a), "seen a moment ago, not now");
    }

    #[test]
    fn a_wall_stops_touch() {
        let mut s = scene("wall-touch");
        let a = add(&mut s, 1, 4.75, 5.0);
        let b = add(&mut s, 2, 5.25, 5.0);
        assert!(notices(&s, a, b) && notices(&s, b, a), "within touch");
        // the wall of a room runs between them, its door far away
        s.perception.room = Some(we_perception::senses::rooms::Room { x0: 0.0, y0: 0.0, x1: 5.0, y1: 20.0 });
        assert!(crate::perception::barrier(&s, Xy::new(4.75, 5.0), Xy::new(5.25, 5.0)).is_some_and(|x| x.sight_blocked));
        assert!(!notices(&s, a, b) && !notices(&s, b, a));
    }

    #[test]
    fn a_hold_and_the_last_blow_are_felt_from_behind() {
        let hold = |s: &mut Scene, by: ActorId, of: ActorId| {
            s.fight.as_mut().unwrap().grabbed.insert(by, Grab { target: of, what: GrabWhat::Body, item: None });
        };
        assert!(aware_of_spear(1.5, 0.0, hold), "held by the attacker");
        // a blow is felt in the next moment, not for ever
        let struck_before = |moments: u32| {
            move |s: &mut Scene, a: ActorId, b: ActorId| {
                let kind = SceneEventKind::Fight { code: "hit".into(), forced: false, weapon: None, part: None, cause: None };
                s.events.push(SceneEvent::new(kind, Some(a), s.moment).on(Target::Actor(b)));
                for _ in 0..moments {
                    s.advance_clock();
                }
            }
        };
        assert!(aware_of_spear(1.5, 0.0, struck_before(1)));
        assert!(!aware_of_spear(1.5, 0.0, struck_before(2)));
    }

    #[test]
    fn a_hold_is_felt_from_behind_before_the_scene_has_percepts() {
        // no perceive point has run, so the fight uses its own attention; the hold is touch all the same
        for held in [false, true] {
            let mut s = scene("held-no-percepts");
            let a = add_side(&mut s, 1, 5.0, 5.0, 1);
            let b = add_side(&mut s, 2, 5.5, 5.0, 2);
            s.actors.get_mut(&b).unwrap().facing = Xy::new(5.0, 5.0).bearing_to(Xy::new(5.5, 5.0)).unwrap();
            assert!(open_fight(&mut s));
            if held {
                s.fight.as_mut().unwrap().grabbed.insert(a, Grab { target: b, what: GrabWhat::Body, item: None });
            }
            assert!(s.perception.last.is_empty());
            run_moment(&mut s, &strike_at(a, b));
            let facts = strike_facts(&s, b);
            assert_eq!(facts.len(), 1, "{:?}", s.fight_facts);
            assert_eq!(facts[0].aware, held);
        }
    }

    #[test]
    fn the_fight_neither_sinks_nor_drowns_a_fighter_with_a_world_body() {
        let mut s = scene("world-breath");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 15.0, 15.0, 2);
        s.actors.get_mut(&a).unwrap().world_body = true;
        s.env.as_mut().unwrap().water = Some(water(2.5, 0.0, 0.0));
        assert!(open_fight(&mut s));
        for x in [a, b] {
            let k = ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
            s.actors.get_mut(&x).unwrap().sheet.conditions.insert(k, SheetCondition { level: 1, until_s: None });
            s.fight.as_mut().unwrap().status.entry(x).or_default().insert(FightStatus::Fainted);
        }
        let mut rows: BTreeSet<(ActorId, String)> = BTreeSet::new();
        for _ in 0..100 {
            for ev in run_moment(&mut s, &Moves::new()) {
                if let (Some(who), SceneEventKind::Fight { code, .. }) = (ev.actor, &ev.kind) {
                    rows.insert((who, code.clone()));
                }
            }
            s.advance_clock();
        }
        for code in ["under", "aspirated", "drowned"] {
            assert!(!rows.contains(&(a, code.to_string())), "{code}: {rows:?}");
            assert!(rows.contains(&(b, code.to_string())), "{code}: {rows:?}");
        }
        assert!(s.actors[&a].alive && !s.actors[&b].alive);
    }

    #[test]
    fn a_fighter_with_a_world_body_does_not_bleed_to_death_in_the_fight() {
        let mut s = scene("world-blood");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 15.0, 15.0, 2);
        s.actors.get_mut(&a).unwrap().world_body = true;
        // 10 ml short of the loss nobody lives with; the open artery loses 60 ml in the moment
        for x in [a, b] {
            bleed(&mut s, x, 0.5, 0.01);
            s.actors.get_mut(&x).unwrap().sheet.wounds.push(open_artery());
        }
        open_fight(&mut s);
        let ev = run_moment(&mut s, &Moves::new());
        let died = |x: ActorId| ev.iter().any(|e| e.actor == Some(x) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == "died"));
        assert!(!died(a) && s.actors[&a].alive, "{ev:?}");
        assert!(died(b) && !s.actors[&b].alive, "{ev:?}");
    }

    #[test]
    fn a_fighter_killed_outside_the_fight_is_dead_in_it() {
        let mut s = scene("hazard-death");
        let a = add_side(&mut s, 1, 2.0, 2.0, 1);
        add_side(&mut s, 2, 18.0, 18.0, 2);
        assert!(open_fight(&mut s));
        // heat that would kill a living body with this core in the next step
        let f = s.fight.as_mut().unwrap();
        f.env.body.air_c = Some(60.0);
        f.env.body.rh = Some(0.9);
        let x = s.actors.get_mut(&a).unwrap();
        x.sheet.body.core_c = Some(42.999);
        x.alive = false;
        FightLink.before_inputs(&mut s).unwrap();
        let ev = run_moment(&mut s, &Moves::new());
        let dying = |e: &SceneEvent| matches!(&e.kind, SceneEventKind::Fight { code, .. } if ["died", "fainted", "drowned"].contains(&code.as_str()));
        assert!(!ev.iter().any(|e| e.actor == Some(a) && dying(e)), "a corpse does not die again: {ev:?}");
        assert_eq!(s.actors[&a].sheet.body.core_c, Some(42.999), "its body is not stepped");
        let killed = with_cx(&s, |cx, st| we_fight::outcome::losses(cx, st).killed).unwrap();
        assert_eq!(killed, vec![a]);
    }

    #[test]
    fn a_current_carries_a_fighter_where_the_water_flows_to() {
        // north, east, south, west: 1 m/s for a moment of 6 s, faster than he swims
        for (to_deg, dx, dy) in [(0.0, 0.0, 6.0), (90.0, 6.0, 0.0), (180.0, 0.0, -6.0), (270.0, -6.0, 0.0)] {
            let mut s = scene("river");
            let a = add_side(&mut s, 1, 10.0, 10.0, 1);
            add_side(&mut s, 2, 16.0, 16.0, 2);
            s.env.as_mut().unwrap().water = Some(water(1.4, 1.0, to_deg));
            assert!(open_fight(&mut s));
            run_moment(&mut s, &Moves::new());
            let p = s.pos(a).unwrap();
            assert!(p.dist(Xy::new(10.0 + dx, 10.0 + dy)) < 1e-6, "flowing to {to_deg}: {p:?}");
        }
    }

    #[test]
    fn a_river_of_unknown_direction_is_a_gap_and_carries_nobody() {
        use we_environ::water::{water_at, Hydro, WaterCell};
        // midstream of a river 100 m wide, as the planet samples it
        let sample = we_planet::Sample {
            lat: 0.0,
            lon: 0.0,
            owner: 0,
            elev_m: 100.0,
            land: true,
            water: None,
            depth_m: None,
            lake_depth_m: None,
            river: true,
            river_id: 0,
            river_dist_km: Some(0.0),
            river_width_m: 100.0,
            t_mean_c: 15.0,
            precip_mm: 800.0,
            biome: we_planet::Biome::Taiga,
            ice: false,
            soil: we_planet::Soil { texture: we_planet::SoilTexture::Loam, depth_m: 1.0 },
            npp_g_m2_y: 500.0,
        };
        let river = |to_deg: Option<f64>| {
            let h = Hydro { flow_to_deg: to_deg, ..Hydro::from_sample(&sample) };
            water_at(&WaterCell::default(), &h, None, 1.7, we_contracts::env::SWIM_DEPTH_FRAC, &we_planet::ChannelLaw::earth()).unwrap()
        };
        assert_eq!(Hydro::from_sample(&sample).flow_to_deg, None, "the sample has no direction");
        for to_deg in [None, Some(90.0)] {
            let mut s = scene("planet-river");
            let a = add_side(&mut s, 1, 5.0, 10.0, 1);
            add_side(&mut s, 2, 16.0, 16.0, 2);
            let w = river(to_deg);
            assert!(w.flow_ms > 0.4, "faster than an unskilled swimmer: {w:?}");
            s.env.as_mut().unwrap().water = Some(w);
            assert!(open_fight(&mut s));
            let forced = with_cx(&s, |cx, st| we_fight::forced::forced_for(cx, st, a, None)).unwrap();
            assert_eq!(forced.gap().map(|g| g.code.as_str()), to_deg.is_none().then_some("fight.water.flow_to"));
            run_moment(&mut s, &Moves::new());
            assert_eq!(s.has_gap_for("fight.water.flow_to", a), to_deg.is_none(), "{:?}", s.diag);
            let p = s.pos(a).unwrap();
            assert_eq!(p.dist(Xy::new(5.0, 10.0)) > 1e-6, to_deg.is_some(), "flowing to {to_deg:?}: {p:?}");
            assert!((p.y - 10.0).abs() < 1e-6, "nothing carries him north: {p:?}");
        }
    }

    #[test]
    fn being_swept_away_frightens_the_one_in_the_water() {
        // (the facts of a sweep, the fear events) of the person in the water
        let swept = |key: &str, flow_ms: f64| {
            let mut s = scene(key);
            let a = add_side(&mut s, 1, 5.0, 10.0, 1);
            add_side(&mut s, 2, 15.0, 15.0, 2);
            s.env.as_mut().unwrap().water = Some(water(1.4, flow_ms, 180.0));
            assert!(open_fight(&mut s));
            run_moment(&mut s, &Moves::new());
            let facts: Vec<RawFightFact> = s.fight_facts.iter().filter(|f| f.code == "swept" && f.actor == Some(a)).cloned().collect();
            let fear = crate::body::fear_step(&mut s).iter().filter(|e| e.actor == Some(a)).count();
            (a, facts, fear)
        };
        let mut afraid = 0;
        for n in 0..30 {
            let (a, facts, fear) = swept(&format!("swept-{n}"), 1.5);
            assert_eq!(facts.len(), 1);
            assert_eq!((facts[0].target, facts[0].depth_m), (Some(a), Some(1.4)));
            assert!(facts[0].flow_ms.is_some_and(|v| (v - 1.5).abs() < 1e-9), "{:?}", facts[0]);
            afraid += fear;
            let (_, facts, fear) = swept(&format!("still-{n}"), 0.0);
            assert!(facts.is_empty() && fear == 0, "still water sweeps nobody away");
        }
        assert!(afraid > 0);
    }

    /// What the default rules choose for a helper with a bandage and a tourniquet beside a fainted ally with
    /// this one wound, no enemy near.
    fn helper_choice(part: BodyPart, tourniquet_s: Option<f64>) -> MoveKey {
        let mut s = scene("helper-choice");
        let helper = add_side(&mut s, 1, 10.0, 10.0, 1);
        let ally = add_side(&mut s, 2, 10.5, 10.0, 1);
        add_side(&mut s, 3, 2.0, 2.0, 2);
        let sheet = &mut s.actors.get_mut(&ally).unwrap().sheet;
        sheet.conditions.insert(ConditionKey::new(cond::FAINTED).unwrap(), SheetCondition { level: 1, until_s: None });
        let mut w = Wound::new(WoundId(1), Some(part), WoundKind::Cut, 2, start());
        // the world's body keeps the rate of a wound under a tourniquet
        w.bleed_ml_min = 30.0;
        w.tourniquet_s = tourniquet_s;
        sheet.wounds.push(w);
        for (n, spec) in [(50, "bandage"), (51, "tourniquet")] {
            let mut it = crate::scene::SceneItem::new(ItemId(n), spec, ItemKind::Misc, 0.1);
            it.holder = Some(helper);
            s.items.insert(ItemId(n), it);
        }
        assert!(open_fight(&mut s));
        let offered = options_of(&s, helper);
        for key in ["bandage", "tourniquet"] {
            assert!(offered.iter().any(|o| o.key.key() == key && o.target == Some(TargetRef::Actor(ally))), "{key} is an option");
        }
        default_moves(&mut s).remove(&helper).expect("a move").key
    }

    #[test]
    fn a_default_helper_chooses_only_an_aid_that_has_a_wound_to_treat() {
        assert_eq!(helper_choice(BodyPart::LeftArm, None).as_str(), "tourniquet");
        assert_eq!(helper_choice(BodyPart::Chest, None).as_str(), "bandage", "no tourniquet for a chest");
        let tied = helper_choice(BodyPart::LeftArm, Some(120.0));
        assert!(!["bandage", "tourniquet"].contains(&tied.as_str()), "nothing is left to treat: {tied:?}");
    }

    #[test]
    fn a_fainted_beast_notices_nobody() {
        // a beast has no world body: only the fight and the sheet tell that it is out
        let beast = |s: &mut Scene, b: ActorId| s.actors.get_mut(&b).unwrap().beast = Some(BeastInfo::default());
        let by_status = |s: &mut Scene, b: ActorId| {
            s.fight.as_mut().unwrap().status.entry(b).or_default().insert(FightStatus::Fainted);
        };
        assert!(aware_of_spear(1.5, 180.0, |s, _, b| beast(s, b)), "awake, face to face");
        assert!(!aware_of_spear(1.5, 180.0, |s, _, b| {
            beast(s, b);
            by_status(s, b);
        }));
        assert!(!aware_of_spear(1.5, 180.0, |s, _, b| {
            beast(s, b);
            s.actors.get_mut(&b).unwrap().sheet.conditions.insert(ConditionKey::new(cond::FAINTED).unwrap(), SheetCondition { level: 1, until_s: None });
        }));
        assert!(!aware_of_spear(0.5, 180.0, |s, a, b| {
            beast(s, b);
            by_status(s, b);
            s.fight.as_mut().unwrap().grabbed.insert(a, Grab { target: b, what: GrabWhat::Body, item: None });
        }), "nor does it feel a grip");
    }

    /// A fight in the dark (a morale event for everybody) with a fear shift that is no number for
    /// fighters 1..=3, so that their saves are refused: 1 holds a panic, 2 holds no fear, 3 is shaken.
    fn unmade_saves() -> (Scene, [ActorId; 3]) {
        let mut s = scene("morale_unmade");
        if let Some(e) = s.env.as_mut() {
            e.lux = 0.0;
        }
        let ids = [add_side(&mut s, 1, 4.0, 5.0, 1), add_side(&mut s, 2, 4.0, 9.0, 1), add_side(&mut s, 3, 16.0, 5.0, 2)];
        for (a, fear) in ids.iter().zip([FearState::Panic, FearState::Steady, FearState::Shaken]) {
            s.actor_mut(*a).unwrap().fear = fear;
            s.society.fear.insert(*a, f64::NAN);
        }
        assert!(open_fight(&mut s));
        (s, ids)
    }

    /// Review pass 2 (DECISIONS 29): a fear save of a fight that cannot be made is a row of
    /// `Scene.diag` for each actor, and the fear the actor holds stays in force.
    #[test]
    fn an_unmade_fight_fear_save_is_noted_and_keeps_the_held_fear() {
        let (mut s, [panicked, steady, shaken]) = unmade_saves();
        let events = run_moment(&mut s, &Moves::new());
        let rows: Vec<&str> = s.diag.iter().filter(|d| d.link == LinkId::Fight && d.code == "fight.morale.save").map(|d| d.subject.as_str()).collect();
        assert_eq!(rows.len(), 3, "{:?}", s.diag);
        for a in [panicked, steady, shaken] {
            assert_eq!(rows.iter().filter(|r| r.starts_with(&format!("{a}:"))).count(), 1, "{a}: {rows:?}");
        }
        let fears = |a: ActorId| -> Vec<(&str, bool)> {
            events
                .iter()
                .filter(|e| e.actor == Some(a))
                .filter_map(|e| match &e.kind {
                    SceneEventKind::Fight { code, forced, .. } if ["panic", "shaken", "steady"].contains(&code.as_str()) => Some((code.as_str(), *forced)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(fears(panicked), vec![("panic", true)]);
        assert_eq!(fears(steady), vec![]);
        assert_eq!(fears(shaken), vec![("shaken", false)]);
        assert!(s.fight.as_ref().unwrap().has_status(panicked, FightStatus::Panic));
    }

    /// The same for a sheet that gives no body (mass 0): the gap is that of the sheet, and a held
    /// panic still makes the actor flee.
    #[test]
    fn a_fighter_without_a_body_leaves_the_sheet_gap_and_keeps_its_panic() {
        let mut s = scene("morale_no_body");
        if let Some(e) = s.env.as_mut() {
            e.lux = 0.0;
        }
        let ids = [add_side(&mut s, 1, 4.0, 5.0, 1), add_side(&mut s, 2, 16.0, 5.0, 2)];
        for (a, fear) in ids.iter().zip([FearState::Panic, FearState::Steady]) {
            let x = s.actor_mut(*a).unwrap();
            x.sheet.mass_kg = 0.0;
            x.fear = fear;
        }
        assert!(open_fight(&mut s));
        run_moment(&mut s, &Moves::new());
        assert!(s.has_gap("fight.morale.sheet"), "{:?}", s.diag);
        for a in ids {
            let who = format!("{a}:");
            assert!(s.diag.iter().any(|d| d.code == "fight.morale.sheet" && d.subject.starts_with(&who)), "{a}: {:?}", s.diag);
        }
        let f = s.fight.as_ref().unwrap();
        assert!(f.has_status(ids[0], FightStatus::Panic));
        assert!(f.forced.get(&ids[0]).is_some_and(|m| m.cause == ForcedCause::Panic), "{:?}", f.forced);
        assert!(!f.has_status(ids[1], FightStatus::Panic));
    }

    /// The same for a creature, whose check is the kernel rule: two enemies against one give it a
    /// fear to save against, and a sheet without a body refuses the save. The port is asked directly
    /// for the subject of the gap, because the forced phase of the moment notes the same code about
    /// the same actor (its vital status needs the body too).
    #[test]
    fn a_creature_without_a_body_names_itself_in_the_gap_and_keeps_its_panic() {
        for held in [FearState::Panic, FearState::Steady] {
            let mut s = scene("morale_beast_no_body");
            add_side(&mut s, 1, 4.0, 5.0, 1);
            add_side(&mut s, 2, 4.0, 9.0, 1);
            let beast = ActorId::Creature(we_core::id::CreatureId(3));
            let mut a = crate::scene::SceneActor::person(beast, Xy::new(16.0, 5.0));
            a.beast = Some(crate::scene::BeastInfo::default());
            a.hands = vec![];
            a.side = Some(SideId(2));
            a.sheet.mass_kg = 0.0;
            a.fear = held;
            s.actors.insert(beast, a);
            assert!(open_fight(&mut s));

            let ports = ScenePorts::of(&s);
            let answer = ports.morale(s.fight.as_ref().unwrap(), beast, &[], Stream::root(WorldSeed(1)));
            let kept = ports.gaps.take();
            let gap = if held == FearState::Panic {
                assert_eq!(kept.len(), 1, "{kept:?}");
                kept.first()
            } else {
                assert!(kept.is_empty(), "{kept:?}");
                answer.gap()
            };
            let gap = gap.unwrap_or_else(|| panic!("{held:?}: no gap in {answer:?}"));
            assert!(gap.code.as_str().starts_with("checks."), "{gap:?}");
            assert_eq!(gap.subject, Some(beast.to_string()), "{gap:?}");

            run_moment(&mut s, &Moves::new());
            assert!(s.diag.iter().any(|d| d.link == LinkId::Fight && d.code == gap.code.as_str() && d.subject == beast.to_string()), "{:?}", s.diag);
            let f = s.fight.as_ref().unwrap();
            assert_eq!(f.has_status(beast, FightStatus::Panic), held == FearState::Panic, "{held:?}: {:?}", f.status);
            assert_eq!(f.forced.get(&beast).is_some_and(|m| m.cause == ForcedCause::Panic), held == FearState::Panic, "{held:?}: {:?}", f.forced);
        }
    }

    /// A check that was not made does not calm a panic of the fight down to the weaker held fear.
    #[test]
    fn an_unmade_fear_save_leaves_a_panic_of_the_fight() {
        let (mut s, [_, _, shaken]) = unmade_saves();
        s.fight.as_mut().unwrap().status.entry(shaken).or_default().insert(FightStatus::Panic);
        let answer = ScenePorts::of(&s).morale(s.fight.as_ref().unwrap(), shaken, &[], Stream::root(WorldSeed(1)));
        assert_eq!(answer.gap().map(|g| g.code.as_str()), Some("fight.morale.save"));
    }

    /// Who died in the events of a moment, and of what.
    fn deaths(events: &[SceneEvent]) -> Vec<(Option<ActorId>, DeathCause)> {
        events
            .iter()
            .filter_map(|e| match &e.kind {
                SceneEventKind::Death { cause } => Some((e.actor, cause.clone())),
                _ => None,
            })
            .collect()
    }

    /// Review pass 4: a choke held longer than a body bears kills, and the scene is told of what.
    #[test]
    fn a_choke_that_kills_is_a_death_with_its_cause() {
        use we_fight::{kernel::CHOKE_DEATH_S, MoveKind};
        let mut s = scene("choke_death");
        s.step_s = CHOKE_DEATH_S + 60.0;
        let holder = add_side(&mut s, 1, 5.0, 5.0, 1);
        let held = add_side(&mut s, 2, 5.5, 5.0, 2);
        for k in [cond::GRABBED, cond::PRONE, cond::FAINTED] {
            s.actor_mut(held).unwrap().sheet.conditions.insert(ConditionKey::new(k).unwrap(), SheetCondition { level: 1, until_s: None });
        }
        assert!(open_fight(&mut s));
        s.fight.as_mut().unwrap().grabbed.insert(holder, Grab { target: held, what: GrabWhat::Body, item: None });
        let mut m = Moves::new();
        let keep = MoveKind::Keep.move_key().as_str().to_string();
        m.insert(holder, crate::scene::MoveRec { fight: Some(keep), target: Target::Actor(held), ..Default::default() });
        let ev = run_moment(&mut s, &m);
        assert_eq!(deaths(&ev), vec![(Some(held), DeathCause::Other("asphyxia".to_string()))], "{ev:?}");
        assert!(!s.actors[&held].alive);
    }

    /// A fighter whose core falls below the line of death by cold dies of what the body model calls
    /// it (`we_body::DeathCause::Hypothermia`), not of the name of the fight phase that noticed it.
    #[test]
    fn a_death_by_cold_in_a_fight_is_hypothermia() {
        use we_fight::kernel::DEATH_CORE_C;
        let mut s = scene("cold_death");
        s.step_s = 3600.0;
        add_side(&mut s, 1, 5.0, 5.0, 1);
        let cold = add_side(&mut s, 2, 15.0, 5.0, 2);
        s.actor_mut(cold).unwrap().sheet.body.core_c = Some(DEATH_CORE_C + 0.5);
        assert!(open_fight(&mut s));
        // `open_fight` leaves the air of the fight's body env unset, so the test sets it
        s.fight.as_mut().unwrap().env.body.air_c = Some(-30.0);
        let ev = run_moment(&mut s, &Moves::new());
        assert_eq!(deaths(&ev), vec![(Some(cold), DeathCause::Other("hypothermia".to_string()))], "{ev:?}");
        assert!(!s.actors[&cold].alive);
    }

    /// Every gap event of a fight moment is noted: about what it names, else about its actor, else
    /// about the scene; other events are not.
    #[test]
    fn gap_events_of_a_fight_become_diag_rows() {
        let mut s = scene("fight_gaps");
        let event = |code: &str, actor: Option<ActorId>, data: serde_json::Value| FightEvent {
            code: we_contracts::actions::CodeKey::new(code).unwrap(),
            actor,
            target: None,
            forced: false,
            part: None,
            sound: None,
            moment: 0,
            data: SimpleValue::new(data).unwrap(),
        };
        let who = pid(1);
        let events = [
            event("gap", Some(who), serde_json::json!({"what": "fight.edge.drop_m", "about": "zone 4"})),
            event("gap", Some(who), serde_json::json!({"what": "fight.position", "about": null})),
            event("gap", None, serde_json::json!({"what": "fight.no_sheet", "about": null})),
            event("hit", Some(who), serde_json::json!({"what": "not a gap"})),
        ];
        note_fight_gaps(&mut s, &events);
        assert!(s.has_gap_for("fight.edge.drop_m", "zone 4"), "{:?}", s.diag);
        assert!(s.has_gap_for("fight.position", who), "{:?}", s.diag);
        assert!(s.has_gap_for("fight.no_sheet", "fight_gaps"), "{:?}", s.diag);
        assert_eq!(s.diag.len(), 3, "{:?}", s.diag);
    }
}

#[cfg(test)]
mod ground_tests {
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
            flow_to: Some(we_core::units::Compass::new(0.0)),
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
            w.flow_to = Some(we_core::units::Compass::new(flow_to));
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
        let st = s.fight.clone().expect("a fight");
        assert_eq!(ports.morale_events(&st, a, &st.bodies[&a], &[]), vec![MoraleEventKind::Water]);
        assert_eq!(ports.morale_events(&st, b, &st.bodies[&b], &[]), Vec::<MoraleEventKind>::new());
        ports.shift = BTreeMap::from([(a, 100.0), (b, 100.0)]);
        let afraid = |who: ActorId| {
            (0..20u64).any(|i| {
                let rng = Stream::root(we_core::id::WorldSeed(i));
                ports.morale(&st, who, &[], rng).value().expect("a known effect").effect != FearState::Steady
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
