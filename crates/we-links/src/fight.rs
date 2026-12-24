//! The fight in the scene (w2 3.9): the FightPorts implementation over the scene, the fight link that
//! runs the resolver in place, morale, and the beast link (hunger, flight distance, prey).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::Link;
use crate::scene::{Moves, RawFightFact, Scene, SceneEvent, SceneEventKind};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::TargetRef;
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::fight::*;
use we_contracts::keys::*;
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::Known;
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_core::scale::{Difficulty, SkillId};
use we_fight::ctx::{BeastDrive, FightCtx, Prey};
use we_fight::kernel::{KernelPorts, WaterZone};
use we_fight::resolve::{FightError, MomentResult};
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
    /// Lethality by wound severity 0..5 (config fight.self_wound_lethality), for a wound the body
    /// physics cannot judge (`self_wounded`).
    pub lethality: [f64; 6],
    /// Personality of each person fighter (we-mind traits of (world seed, person); panic and
    /// bravery shift the fear intensity).
    pub traits: BTreeMap<ActorId, we_mind::Traits>,
    /// Stress 0..1000 of each person fighter (`Scene.morale`, loaded from the world).
    pub stress: BTreeMap<ActorId, i16>,
    /// The world's morale constants (`Scene.morale.config`, else the defaults).
    pub morale: we_mind::config::MoraleConfig,
}

impl ScenePorts {
    pub fn of(s: &Scene) -> ScenePorts {
        let mut kernel = KernelPorts::new();
        kernel.round_s = s.step_s;
        // one owner of a head under water: the world body where there is one (w3 3.15)
        kernel.water_breath_elsewhere = s.actors.values().filter(|a| a.world_body).map(|a| a.id).collect();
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
        ScenePorts { kernel, fear, shift, cohesion, extras, wounds_before, lux: s.lux(), lethality: s.config.self_wound_lethality, traits, stress, morale }
    }
    /// Lethality of the worst wound past the first `before` ones (w2 3.11 self_wounded): the body
    /// physics (`we_body::bleeding::wound_lethality` with the fighter's own blood volume); the severity
    /// table only for a wound without a body part or with a bleeding that is no number. None = no new wound.
    fn self_wounded(&self, sheet: &ActorSheet, before: usize) -> Option<f64> {
        let volume = we_fight::kernel::actor_of(sheet).ok().map(|a| we_checks::body_ref::blood_volume_l(&a.body));
        sheet
            .wounds
            .iter()
            .skip(before)
            .map(|w| match (w.part, volume) {
                (Some(part), Some(v)) if w.bleed_ml_min.is_finite() && w.age_s.is_finite() => {
                    let mut b = we_body::types::Wound::new(w.id, part, w.kind, w.severity, w.bleed_ml_min, w.since);
                    b.age_s = w.age_s;
                    b.tourniquet_s = w.tourniquet_s;
                    we_body::bleeding::wound_lethality(&b, v)
                }
                _ => self.lethality[usize::from(w.severity.min(5))],
            })
            .reduce(f64::max)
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
    /// in water), self_wounded{lethality} (worst wound of this moment by the body physics; one that
    /// threatens nothing, like a closed bruise, is no event), plus the space extras. No events: no fear
    /// check. x = fear_intensity + fear_shift, clamped to 0..100; one composure save on the stream the
    /// fight gives (keyed by it per moment and actor). The fear already held in the scene is a floor, so
    /// a fighter already in panic is in panic whatever a refused save would have said; below panic a
    /// refused save stays a gap. A creature (no person id) keeps the kernel rule.
    fn morale(&self, state: &FightState, actor: ActorId, events: &[FightEvent], rng: Stream) -> Known<MoraleResult> {
        let held = self.fear.get(&actor).copied().unwrap_or(FearState::Steady);
        let floor = |mut r: MoraleResult| {
            if held > r.effect {
                r.effect = held;
            }
            Known::Value(r)
        };
        let refused = |g: we_core::gap::Gap| if held == FearState::Panic { Known::Value(MoraleResult { effect: held, until_s: None }) } else { Known::Gap(g) };
        let (Some(pid), Some(sheet)) = (actor.person(), state.bodies.get(&actor)) else {
            return match self.kernel.morale(state, actor, events, rng) {
                Known::Value(r) => floor(r),
                Known::Gap(g) => refused(g),
            };
        };
        let my = state.sides.get(&actor);
        let mut ev: Vec<MoraleEventKind> = Vec::new();
        let allies: BTreeSet<ActorId> = state.sides.iter().filter(|(a, sd)| **a != actor && Some(*sd) == my).map(|(a, _)| *a).collect();
        let fell: BTreeSet<ActorId> = events.iter().filter(|e| we_fight::kernel::FELL_CODES.contains(&e.code.as_str())).filter_map(|e| e.actor).filter(|a| allies.contains(a)).collect();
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
        if let Some(lethality) = self.self_wounded(sheet, before).filter(|l| *l > 0.0) {
            ev.push(MoraleEventKind::SelfWounded { lethality });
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
            Err(_) => return refused(we_core::gap::Gap::new("fight.morale.intensity").about(actor)),
        };
        let x = (base + self.shift.get(&actor).copied().unwrap_or(0.0)).clamp(0.0, 100.0);
        let Ok(a) = we_fight::kernel::actor_of(sheet) else { return refused(we_core::gap::Gap::new("fight.morale.sheet").about(actor)) };
        let src = we_checks::dice::DiceSource::from_root(rng, we_checks::dice::DiceScope::Scene);
        let key = we_checks::dice::RollKey::from_raw(rng.key());
        let effect = match crate::fear::judge().save_fear(&a, x, &src, &key) {
            Ok(r) => match r.effect {
                we_checks::saves::SaveEffect::Panic => FearState::Panic,
                we_checks::saves::SaveEffect::Shaken => FearState::Shaken,
                _ => FearState::Steady,
            },
            // a refused save says nothing about the fighter's nerve: unknown, not calm
            Err(_) => return refused(we_core::gap::Gap::new("fight.morale.save").about(actor)),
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
///
/// Two parts of the env stay empty on purpose (DECISIONS 25). `body`: the world body owns heat and cold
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
        env: FightEnv { lux: s.lux().unwrap_or(0.0), footing: s.env.as_ref().map_or(Footing::Good, |e| e.ground.footing), situation: None, body: BodyEnv::default(), blow_db: None, ambient_db: None },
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

/// Fight rows whose target felt the actor (w3 3.6.5 contacts of events).
const CONTACT_CODES: [&str; 3] = ["hit", "free_strike", "grabbed"];

/// Does `observer` notice `other` in the fight (w3 3.6.6, s10 5.5 step 4)? By sight or touch; hearing
/// alone is not enough. Sight = a current sight percept of the moment (`Scene.perception.last`) of
/// somebody inside the visual field: the perception pass looks all round and its bearing says only
/// "near" at arm's length, so the field is judged here from the facing. A beast's field is not in the
/// scene data: it sees all round, as the pass has it. Touch = `touching`. Asleep, senseless or off the
/// arena, one notices nothing.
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

/// The fight context of the scene's current moment (dice stream, moment length, beast drives, missile
/// ranges, who notices whom): the one builder for the resolver, the options and the outcome, so they
/// read the same fight. `see` is `notices` over the scene; it counts once the scene has percepts. In a
/// scene that never ran a perceive point the fight falls back to its passive attention.
pub fn scene_ctx<'a>(s: &Scene, ports: &ScenePorts, see: we_fight::ctx::Percepts<'a>) -> FightCtx<'a> {
    let mut ctx = FightCtx::new(s.key_stream("fight"), s.step_s);
    ctx.beasts = beast_drives(s);
    ctx.ranged = ports.kernel.ranged_specs();
    ctx.percepts = (!s.perception.last.is_empty()).then_some(see);
    ctx
}

/// Runs `f` with the fight rule context of the scene (ports, context, current moment) over the scene's
/// fight state; None without a fight.
pub fn with_cx<R>(s: &Scene, f: impl FnOnce(&we_fight::ctx::Cx, &FightState) -> R) -> Option<R> {
    let st = s.fight.as_ref()?;
    let ports = ScenePorts::of(s);
    let see = |a: ActorId, b: ActorId| notices(s, a, b);
    let ctx = scene_ctx(s, &ports, &see);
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
    let ctx = scene_ctx(s, ports, &see);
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

/// Runs one fight moment in place: the new state replaces the scene's, positions are mirrored back,
/// events become scene events and raw facts for the body link, effects leave the scene.
pub fn run_moment(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    sync_gear(s);
    refresh_bodies(s);
    let Some(state) = s.fight.clone() else { return vec![] };
    let fm = fight_moves(s, moves);
    let ports = ScenePorts::of(s);
    let (r, dead) = match resolve_in(s, &state, &fm, &ports) {
        Ok(x) => x,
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
        if e.code.as_str() == we_fight::Code::Gap.key() {
            // the row carries only the code "gap": what was missing, and for whom, goes to the scene's gaps
            let text = |k: &str| e.data.get().get(k).and_then(|v| v.as_str()).map(str::to_string);
            let about = text("about").or_else(|| e.actor.map(|a| a.to_string())).unwrap_or_else(|| s.key.clone());
            s.gap(LinkId::Fight, &text("what").unwrap_or_else(|| "fight.gap".to_string()), about);
        }
        let target = e.target.as_ref().and_then(|t| t.actor());
        let p_hit = e.data.get().get("p_hit").and_then(|v| v.as_f64());
        // only a strike says whether its target was aware; the other facts are felt by whoever they happen to
        s.fight_facts.push(RawFightFact { code: e.code.as_str().to_string(), actor: e.actor, target, weapon: e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok()), p_hit, depth_m: e.data.get().get("depth_m").and_then(|v| v.as_f64()), flow_ms: e.data.get().get("flow_ms").and_then(|v| v.as_f64()), aware: e.data.get().get("aware").and_then(|v| v.as_bool()).unwrap_or(true) });
        let weapon = e.data.get().get("weapon").and_then(|v| v.as_str()).and_then(|w| WeaponKey::new(w).ok());
        let cause = e.data.get().get("cause").and_then(|v| v.as_str()).map(str::to_string);
        let mut ev = SceneEvent::new(SceneEventKind::Fight { code: e.code.as_str().to_string(), forced: e.forced, weapon, part: e.part, cause }, e.actor, s.moment);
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
            if dead.contains(a) {
                x.alive = false;
            }
        }
    }
    crate::society::note_fight_deeds(s, &r.events);
    s.effects.extend(r.effects);
    mirror_gear(s, &r.state);
    let mut st = r.state;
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
                    mark_dead(f, a);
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
    use crate::fixtures::*;
    use crate::scene::{BeastInfo, MoveRec, Percepts, SceneActor};
    use we_core::id::{CreatureId, WorldSeed};
    use we_core::scale::BodyPart;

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
        let ports = ScenePorts::of(&s);
        let st = s.fight.clone().unwrap();
        let wound = |n: u64, part: Option<BodyPart>, kind: WoundKind, sev: u8| Wound::new(WoundId(n), part, kind, sev, start());
        let with = |ws: &[Wound]| {
            let mut st = st.clone();
            st.bodies.get_mut(&a).unwrap().wounds.extend(ws.iter().cloned());
            st
        };
        let lethality = |ws: &[Wound]| ports.self_wounded(&with(ws).bodies[&a], 0);
        let bruise = wound(1, Some(BodyPart::Chest), WoundKind::Blunt, 3);
        let mortal = wound(2, Some(BodyPart::Chest), WoundKind::Cut, 5);
        let somewhere = wound(3, None, WoundKind::Blunt, 3);
        assert_eq!(lethality(&[]), None);
        assert_eq!(lethality(std::slice::from_ref(&bruise)), Some(0.0), "a closed bruise loses no blood");
        assert_eq!(lethality(&[mortal.clone(), bruise.clone()]), Some(1.0), "the worst wound counts");
        assert_eq!(lethality(std::slice::from_ref(&somewhere)), Some(ports.lethality[3]), "no body part: the table");
        assert_eq!(ports.self_wounded(&with(std::slice::from_ref(&mortal)).bodies[&a], 1), None, "an old wound");
        // through the port: the bruise is no fear event, the mortal wound is
        let afraid = |ws: &[Wound]| {
            let st = with(ws);
            (0..200u64).filter(|i| ports.morale(&st, a, &[], Stream::root(WorldSeed(*i))).value().unwrap().effect != FearState::Steady).count()
        };
        assert_eq!(afraid(&[bruise]), 0);
        assert!(afraid(&[mortal]) > 0);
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
        assert!(s.has_gap_for("fight.morale.save", a), "{:?}", s.diag);
        assert!(!s.has_gap_for("fight.morale.save", b), "{:?}", s.diag);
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
        assert!(f.has_status(a, FightStatus::Panic) && !s.has_gap_for("fight.morale.save", a), "no save calms a panic: {:?}", s.diag);
        // shaken may become panic or not: that is unknown
        assert!(!f.has_status(b, FightStatus::Panic) && s.has_gap_for("fight.morale.save", b), "{:?}", s.diag);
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

    #[test]
    fn a_hold_and_the_last_blow_are_felt_from_behind() {
        let hold = |s: &mut Scene, by: ActorId, of: ActorId| {
            s.fight.as_mut().unwrap().grabbed.insert(by, Grab { target: of, what: GrabWhat::Body, item: None });
        };
        assert!(aware_of_spear(1.5, 0.0, |s, a, b| hold(s, a, b)), "held by the attacker");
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
        s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt { depth_m: 2.5, flow_ms: 0.0, flow_to: we_core::units::Compass::new(0.0), temp_c: Some(20.0), temp_gap: None, temp_hours_needed: None, bottom: PropKey::new("sand").unwrap(), kind: PropKey::new("lake").unwrap(), wade: WadeLevel::Waist, lake_depth_m: None, temp_window_full: true });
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
}
