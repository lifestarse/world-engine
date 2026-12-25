//! The fight in the scene (w2 3.9): the FightPorts implementation over the scene, the fight link that
//! runs the resolver in place, morale, and the beast link (hunger, flight distance, prey).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::Link;
use crate::scene::{DeathCause, Moves, RawFightFact, Scene, SceneEvent, SceneEventKind};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::fight::*;
use we_contracts::keys::*;
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_core::scale::{Difficulty, SkillId};
use we_fight::ctx::{BeastDrive, FightCtx, Prey};
use we_fight::kernel::{KernelPorts, WaterZone};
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
    /// Gaps of morale answers that still have a value (the fear the actor already holds): the port
    /// can answer a value or a gap, not both. `run_moment` moves them into `Scene.diag`.
    pub gaps: RefCell<Vec<Gap>>,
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
        for z in &s.space.water {
            if let Some(r) = z.extent() {
                let c = Xy::new((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                let (dx, dy) = (r.x1 - r.x0, r.y1 - r.y0);
                let half = 0.5 * we_core::math::sqrt(dx * dx + dy * dy);
                if z.depth_m > 0.0 {
                    kernel.water.push(WaterZone { center: c, r_m: half, depth_m: z.depth_m, flow_m_s: Xy::new(0.0, 0.0) });
                }
            }
        }
        if let Some(w) = s.env.as_ref().and_then(|e| e.water.as_ref()) {
            if w.depth_m > 0.0 {
                // the whole arena is water of the env depth (no water map in the scene) // [NEW]
                kernel.water.push(WaterZone { center: Xy::new(s.side_m / 2.0, s.side_m / 2.0), r_m: s.side_m, depth_m: w.depth_m, flow_m_s: Xy::new(w.flow_ms, 0.0) });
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
        ScenePorts { kernel, fear, shift, cohesion, extras, wounds_before, lux: s.lux(), lethality: s.config.self_wound_lethality, stream: s.key_stream("fight"), traits, stress, morale, gaps: RefCell::default() }
    }

    /// The answer of a fear check that could not be made (DECISIONS 24: a gap, never a silent pass).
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
    fn water_at(&self, env: &FightEnv, pos: Xy) -> Option<FightWater> {
        self.kernel.water_at(env, pos)
    }
    fn swim_speed_m_s(&self, sheet: &ActorSheet, water: &FightWater) -> Known<f64> {
        self.kernel.swim_speed_m_s(sheet, water)
    }
    fn head_under(&self, sheet: &ActorSheet, water: &FightWater, posture: Posture) -> Known<bool> {
        self.kernel.head_under(sheet, water, posture)
    }
    fn move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> Known<f64> {
        self.kernel.move_speed_m_s(sheet, mode)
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
    /// scene is a floor, also when the check cannot be made (a gap that names the actor and the
    /// error). A creature (no person id) keeps the kernel rule.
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
                Known::Gap(g) => {
                    let g = if g.subject.is_some() { g } else { g.about(actor) };
                    self.unmade_fear_check(state, actor, g)
                }
            };
        };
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
        if state.arena.pos.get(&actor).and_then(|p| self.kernel.water_at(&state.env, *p)).is_some_and(|w| w.depth_m > 0.0) {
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
        if ev.is_empty() {
            return floor(MoraleResult { effect: FearState::Steady, until_s: None });
        }
        let perceived: Vec<PerceivedMoraleEvent> = ev.into_iter().map(|kind| PerceivedMoraleEvent { perceiver: pid, kind }).collect();
        let coh = self.cohesion.get(&actor).copied().unwrap_or(0.0);
        let tr = self.traits.get(&actor).copied().unwrap_or_default();
        let stress = self.stress.get(&actor).copied().unwrap_or(0);
        let base = match fear_intensity(pid, &perceived, &tr, stress, coh, &self.morale) {
            Ok(x) => x,
            Err(e) => return self.unmade_fear_check(state, actor, Gap::new("fight.morale.intensity").about(format!("{actor}:{e}"))),
        };
        let x = (base + self.shift.get(&actor).copied().unwrap_or(0.0)).clamp(0.0, 100.0);
        let a = match we_fight::kernel::actor_of(sheet) {
            Ok(a) => a,
            Err(e) => return self.unmade_fear_check(state, actor, Gap::new("fight.morale.sheet").about(format!("{actor}:{e}"))),
        };
        let src = we_checks::dice::DiceSource::from_root(self.stream, we_checks::dice::DiceScope::Scene);
        let key = we_checks::dice::RollKey::new(("fight", "fear", state.moment, actor));
        let effect = match crate::fear::judge().save_fear(&a, x, &src, &key) {
            Ok(r) => match r.effect {
                we_checks::saves::SaveEffect::Panic => FearState::Panic,
                we_checks::saves::SaveEffect::Shaken => FearState::Shaken,
                _ => FearState::Steady,
            },
            Err(e) => return self.unmade_fear_check(state, actor, Gap::new("fight.morale.save").about(format!("{actor}:{e}"))),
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
        env: FightEnv { lux: s.lux().unwrap_or(0.0), footing: s.env.as_ref().map_or(Footing::Good, |e| e.ground.footing), situation: None, body: BodyEnv::default() },
        status: BTreeMap::new(),
        forced: BTreeMap::new(),
        turns: BTreeMap::new(),
        rear: BTreeMap::new(),
        carried: vec![],
        moment: s.moment,
        time_s: s.seconds,
    };
    if s.lux().is_none() {
        s.gap(LinkId::Fight, "fight.no_lux", s.place);
    }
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
pub fn run_moment(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    sync_gear(s);
    refresh_bodies(s);
    let Some(state) = s.fight.clone() else { return vec![] };
    let fm = fight_moves(s, moves);
    let ports = ScenePorts::of(s);
    let ctx = scene_ctx(s, &ports);
    let resolved = we_fight::resolve::resolve_moment(&state, &fm, &ctx, &ports);
    for g in ports.gaps.take() {
        let subject = g.subject.unwrap_or_else(|| s.key.clone());
        s.gap(LinkId::Fight, g.code.as_str(), subject);
    }
    let r = match resolved {
        Ok(r) => r,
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
        s.fight_facts.push(RawFightFact { code: e.code.as_str().to_string(), actor: e.actor, target, weapon: e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok()), p_hit, depth_m: e.data.get().get("depth_m").and_then(|v| v.as_f64()), flow_ms: e.data.get().get("flow_ms").and_then(|v| v.as_f64()), aware: !e.data.get().get("unaware").and_then(|v| v.as_bool()).unwrap_or(false) });
        let weapon = e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok());
        let mut ev = SceneEvent::new(SceneEventKind::Fight { code: e.code.as_str().to_string(), forced: e.forced, weapon, part: e.part }, e.actor, s.moment);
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
            if sheet.conditions.keys().any(|k| k.as_str() == "dead") {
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
    /// sheets, the light and footing of the moment, grapples out of reach released.
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        let pos: Vec<(ActorId, Option<Xy>, bool)> = s.actors.values().map(|a| (a.id, a.pos, a.alive)).collect();
        let lux = s.lux();
        let footing = s.env.as_ref().map(|e| e.ground.footing);
        if s.fight.is_some() && lux.is_none() {
            s.gap(LinkId::Fight, "fight.no_lux", s.place);
        }
        refresh_bodies(s);
        if let Some(f) = s.fight.as_mut() {
            if let Some(l) = lux {
                f.env.lux = l;
            }
            if let Some(ft) = footing {
                f.env.footing = ft;
            }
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
    use crate::fixtures::{add_side, pid, scene};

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

    /// Review pass 2 (DECISIONS 24): a fear save of a fight that cannot be made is a row of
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
            let answer = ports.morale(s.fight.as_ref().unwrap(), beast, &[]);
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
        let answer = ScenePorts::of(&s).morale(s.fight.as_ref().unwrap(), shaken, &[]);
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
        use we_fight::{kernel::CHOKE_DEATH_S, ops::cond, MoveKind};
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
        use we_fight::kernel::{CORE_C, DEATH_CORE_C};
        let mut s = scene("cold_death");
        s.step_s = 3600.0;
        add_side(&mut s, 1, 5.0, 5.0, 1);
        let cold = add_side(&mut s, 2, 15.0, 5.0, 2);
        s.actor_mut(cold).unwrap().sheet.conditions.insert(ConditionKey::new(CORE_C).unwrap(), SheetCondition { level: 1, until_s: Some(DEATH_CORE_C + 0.5) });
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
