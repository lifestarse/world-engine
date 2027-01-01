//! The fight in the scene (w2 3.9): the FightPorts implementation over the scene, the fight link that
//! runs the resolver in place, morale, and the beast link (hunger, flight distance, prey).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::Link;
use crate::scene::{DeathCause, Moves, RawFightFact, Scene, SceneEvent, SceneEventKind};
use std::borrow::Cow;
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
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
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
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub down: BTreeMap<ActorId, Down>,
    /// Who fell, fainted or died in the last fight moment only after its fear phase (`MomentResult.fell_late`),
    /// or bled out of his senses in it, of which the fight has no row: their side fears it in the next one.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fell_late: BTreeSet<ActorId>,
    /// \[NEW\] Who stepped into the fight for somebody attacked (`we_fight::ctx::Bonds.helpers`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub helpers: BTreeSet<ActorId>,
    /// \[NEW\] What each fighter has been frightened by so far, and how long it holds him.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub nerve: BTreeMap<ActorId, Nerve>,
    /// \[NEW\] The last fight moment passed without a move of anybody against anybody (`MomentResult.quiet`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// \[NEW\] A threat that stands for a while: it frightens when it begins or grows, not in every moment it is there.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Dread {
    Dark,
    Water,
    Cold,
    Unknown,
    Numbers,
    Rear,
    Flank,
    Fleeing,
    Wound,
}

impl Dread {
    /// None = what happens once (somebody fell, the leader is gone) or is no threat.
    fn of(k: &MoraleEventKind) -> Option<Dread> {
        Some(match k {
            MoraleEventKind::SelfWounded { .. } => Dread::Wound,
            MoraleEventKind::EnemyOutnumber { .. } => Dread::Numbers,
            MoraleEventKind::EnemyRear => Dread::Rear,
            MoraleEventKind::EnemyFlank => Dread::Flank,
            MoraleEventKind::NeighborsFleeing { .. } => Dread::Fleeing,
            MoraleEventKind::Cold => Dread::Cold,
            MoraleEventKind::Water => Dread::Water,
            MoraleEventKind::Dark => Dread::Dark,
            MoraleEventKind::Unknown => Dread::Unknown,
            MoraleEventKind::OwnFellNear { .. }
            | MoraleEventKind::LeaderFell
            | MoraleEventKind::LeaderFled
            | MoraleEventKind::Covered => return None,
        })
    }
    /// What the one who began the fight saw before he began it.
    fn chosen(self) -> bool {
        matches!(self, Dread::Dark | Dread::Water | Dread::Numbers)
    }
}

/// \[NEW\] The nerve of one fighter through the fight.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Nerve {
    /// The threats he has answered already, each at the greatest share (`morale::event_p`) it had while it stood.
    #[serde(with = "we_contracts::validate::pairs")]
    pub felt: BTreeMap<Dread, f64>,
    /// The fear that is left in him.
    pub fear: FearState,
    /// Since when nothing new has frightened or hurt him, s of the fight clock.
    pub calm_since_s: Option<f64>,
    /// Since when he is in panic without a break, s of the fight clock.
    pub panic_since_s: Option<f64>,
}

impl Default for Nerve {
    fn default() -> Nerve {
        Nerve {
            felt: BTreeMap::new(),
            fear: FearState::Steady,
            calm_since_s: None,
            panic_since_s: None,
        }
    }
}

/// \[NEW\] Fear goes down by one step after this time in which nothing new frightened and nothing hurt him, whoever stands
/// near, s. \[unverified\]
const CALM_S: f64 = 20.0;
/// \[NEW\] No panic lasts longer than this in one run, s: then it takes a new threat to raise it again. \[unverified\]
const PANIC_MAX_S: f64 = 60.0;

impl MoraleScene {
    pub fn is_empty(&self) -> bool {
        self.stress.is_empty()
            && self.config.is_none()
            && self.down.is_empty()
            && self.fell_late.is_empty()
            && self.helpers.is_empty()
            && self.nerve.is_empty()
            && !self.quiet
    }
}

/// Which fighters are down now, by the scene actor (the world body, a hazard) or by the fight
/// (`senseless`). What becomes of one who left the scene, nobody here sees.
fn down_now(s: &Scene) -> BTreeMap<ActorId, Down> {
    let Some(f) = s.fight.as_ref() else {
        return BTreeMap::new();
    };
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
    f.sides
        .keys()
        .filter_map(|a| down(*a).map(|d| (*a, d)))
        .collect()
}

/// Who is further down now than he was before.
fn new_falls(was: &BTreeMap<ActorId, Down>, now: &BTreeMap<ActorId, Down>) -> BTreeSet<ActorId> {
    now.iter()
        .filter(|(a, d)| was.get(a).is_none_or(|w| w < d))
        .map(|(a, _)| *a)
        .collect()
}

/// Loads the morale inputs of the scene's persons from the world (scene start of the fight link):
/// each person's stress now and the world's morale config. Without oracles the default mind
/// config is used with the gap 'fight.morale.no_config' (a config the host set is kept).
pub fn load_morale(s: &mut Scene, w: &crate::registry::LinkWorld<'_>) {
    let people: Vec<(ActorId, we_core::id::PersonId)> = s
        .actors
        .keys()
        .filter_map(|a| a.person().map(|p| (*a, p)))
        .collect();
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
            s.morale
                .stress
                .insert(a, x.mind.stress_at(s.minute, &mind.mood));
        }
    }
}

/// The water of a scene's fight: the scene's water zones by their exact outline and the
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
        let all = s
            .env
            .as_ref()
            .and_then(|e| e.water.as_ref())
            .filter(|w| w.depth_m > 0.0)
            .map(|w| {
                let (flow_m_s, undirected_ms) = match w.flow_to {
                    Some(to) => (Xy::new(0.0, 0.0).step(to, w.flow_ms), None),
                    None => (Xy::new(0.0, 0.0), Some(w.flow_ms).filter(|ms| *ms > 0.0)),
                };
                FightWater {
                    depth_m: w.depth_m,
                    flow_m_s,
                    undirected_ms,
                }
            });
        SceneWater {
            zones: s.space.water.clone(),
            all,
        }
    }
    /// The deepest water at a point; None = dry ground.
    pub fn at(&self, p: Xy) -> Option<FightWater> {
        let zone = crate::space::deepest_zone(&self.zones, p).map(|z| FightWater {
            depth_m: z.depth_m,
            flow_m_s: Xy::new(0.0, 0.0),
            undirected_ms: None,
        });
        // of equal depths the last one wins: the env water, which knows its flow
        zone.into_iter()
            .chain(self.all.clone())
            .max_by(|a, b| a.depth_m.total_cmp(&b.depth_m))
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
    /// Light of the environment, the same for all, lx; that of the flames is in `flame_lux`.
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
    /// \[NEW\] Walk and run speed of each beast's own body, m/s (`creatures::individual`).
    pub beasts: BTreeMap<ActorId, (f64, f64)>,
    /// The share of the healthy speed the sheet of each actor gave as the moment started.
    pub sheet_share: BTreeMap<ActorId, f64>,
    /// Mass of everything each fighter has on him, kg: worn, in the hands and carried, with the water soaked
    /// into it; absent = nothing.
    pub load_kg: BTreeMap<ActorId, f64>,
    /// Light the open flames of the scene give where each actor stands, lx; absent = none.
    pub flame_lux: BTreeMap<ActorId, f64>,
    /// Locomotion constants of the body.
    pub body: &'static we_body::params::BodyParams,
    /// Gaps of morale answers that still have a value (the fear the actor already holds): the port
    /// can answer a value or a gap, not both. `run_moment` moves them into `Scene.diag`.
    pub gaps: RefCell<Vec<Gap>>,
    /// \[NEW\] Who has begun an attack in this scene: the dark, the water and the numbers he chose himself.
    pub began: BTreeSet<ActorId>,
    /// \[NEW\] The nerve of each as the moment found it (`MoraleScene.nerve`).
    pub nerve: BTreeMap<ActorId, Nerve>,
    /// \[NEW\] The nerve of each as the moment leaves it; `run_moment` writes it to the scene.
    pub nerve_after: RefCell<BTreeMap<ActorId, Nerve>>,
}

/// \[NEW\] Below this light at the eyes it is dark, lx: a lamp-lit room or a street lamp is not. Work goes worse from
/// 100 lx down (`light_modifier`), but nobody fears a dim room. \[unverified\]
const DARK_LUX: f64 = 5.0;

impl ScenePorts {
    pub fn of(s: &Scene) -> ScenePorts {
        let mut kernel = KernelPorts::new();
        kernel.round_s = s.step_s;
        kernel.judge = crate::fear::judge(s.config.rules);
        // one owner of a head under water and of the blood: the world body where there is one (w3 3.15)
        let embodied: BTreeSet<ActorId> = s
            .actors
            .values()
            .filter(|a| a.world_body)
            .map(|a| a.id)
            .collect();
        kernel.water_breath_elsewhere = embodied.clone();
        kernel.blood_elsewhere = embodied.clone();
        // his heat and cold are stepped by the world body too
        kernel.heat_elsewhere = embodied;
        let flame_lux: BTreeMap<ActorId, f64> = s
            .actors
            .values()
            .filter_map(|a| a.pos.map(|p| (a.id, crate::fire::flame_lux_at(s, p))))
            .filter(|(_, l)| *l > 0.0)
            .collect();
        kernel.still = s
            .actors
            .values()
            .filter(|a| a.asleep || a.unconscious)
            .map(|a| a.id)
            .collect();
        // the dark hinders each by his own eyes
        if let Some(lux) = s.lux() {
            for a in s.actors.values() {
                if let Some(sp) = &a.species {
                    let here = lux + flame_lux.get(&a.id).copied().unwrap_or(0.0);
                    kernel.own_lux.insert(
                        a.id,
                        we_perception::senses::observer::work_lux(&sp.profile, here),
                    );
                }
            }
        }
        // with the tools a man can strike with
        kernel.catalog = Cow::Borrowed(we_sim::gear::fight_catalog());
        // the beasts' own natural weapons and hides, sized by their mass (w2 3.11)
        for a in s.actors.values() {
            let Some(b) = &a.beast else { continue };
            for k in &b.weapons {
                if kernel.catalog.weapon(k.as_str()).is_err() {
                    if let Some(w) =
                        crate::creatures::natural_weapon_of(k.as_str(), a.sheet.mass_kg, a.id)
                    {
                        kernel.catalog.to_mut().weapons.insert(w.name.clone(), w);
                    }
                }
            }
            if b.hide.iter().any(|h| h.as_str() == "hide") {
                if let Some(l) = crate::creatures::hide_layer_of(a.sheet.mass_kg, a.id) {
                    kernel.catalog.to_mut().armor.insert(l.name.clone(), l);
                }
            }
        }
        let fear = s.actors.values().map(|a| (a.id, a.fear)).collect();
        let shift = s.society.fear.clone();
        let cohesion = s
            .actors
            .values()
            .filter_map(|a| a.group.map(|g| (a.id, crate::social::cohesion_of(s, g))))
            .collect();
        let mut extras: BTreeMap<ActorId, Vec<MoraleEventKind>> = BTreeMap::new();
        for a in &s.space.exposed {
            extras
                .entry(*a)
                .or_default()
                .push(MoraleEventKind::EnemyRear);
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
            extras
                .entry(*a)
                .or_default()
                .push(MoraleEventKind::NeighborsFleeing {
                    count: *count,
                    of: Some(*of),
                });
        }
        let fell = new_falls(&s.morale.down, &down_now(s));
        let wounds_before = s
            .fight
            .as_ref()
            .map(|f| f.bodies.iter().map(|(a, b)| (*a, b.wounds.len())).collect())
            .unwrap_or_default();
        let traits = s
            .actors
            .iter()
            .filter(|(a, _)| a.person().is_some())
            .map(|(a, x)| (*a, x.traits.unwrap_or_default()))
            .collect();
        let stress = s.morale.stress.clone();
        let morale = s.morale.config.clone().unwrap_or_default();
        // what the scene has no thing for (coins, what lies in a bag) the host weighed for it
        let mut load_kg: BTreeMap<ActorId, f64> = s
            .actors
            .values()
            .filter(|a| a.unlisted_kg > 0.0)
            .map(|a| (a.id, a.unlisted_kg))
            .collect();
        for i in s.items.values() {
            if let Some(h) = i.holder {
                // a wet thing of unknown soak weighs what it does dry
                let water = if i.wet { i.soak_kg.unwrap_or(0.0) } else { 0.0 };
                *load_kg.entry(h).or_insert(0.0) += i.mass_kg.max(0.0) + water.max(0.0);
            }
        }
        let at = s
            .actors
            .values()
            .filter_map(|a| a.pos.map(|p| (a.id, p)))
            .collect();
        let swim_ms = s
            .actors
            .values()
            .filter_map(|a| a.swim_ms.map(|v| (a.id, v)))
            .collect();
        let movers = s
            .actors
            .values()
            .filter_map(|a| a.mover.clone().map(|m| (a.id, m)))
            .collect();
        let beasts = s
            .actors
            .values()
            .filter(|a| a.beast.is_some())
            .filter_map(|a| Some((a.id, (a.walk_ms?, a.run_ms?))))
            .collect();
        // a sheet the checks refuse has no share: `move_speed_m_s` names its gap
        let sheet_share = s
            .actors
            .values()
            .filter_map(|a| {
                we_fight::kernel::actor_of(&a.sheet)
                    .ok()
                    .map(|x| (a.id, speed_share(&x)))
            })
            .collect();
        ScenePorts {
            kernel,
            fear,
            shift,
            cohesion,
            extras,
            fell,
            fell_late: s.morale.fell_late.clone(),
            wounds_before,
            lux: s.lux(),
            lethality: s.config.self_wound_lethality,
            traits,
            stress,
            morale,
            gaps: RefCell::default(),
            began: s.society.begun.keys().map(|(by, _)| *by).collect(),
            nerve: s.morale.nerve.clone(),
            nerve_after: RefCell::default(),
            ground: fight_ground(s),
            water: SceneWater::of(s),
            at,
            swim_ms,
            movers,
            beasts,
            sheet_share,
            load_kg,
            flame_lux,
            body: crate::body::params(),
        }
    }

    /// The light where an actor stands, lx: that of the environment and of the flames around him.
    fn light_at(&self, a: ActorId, env: Option<f64>) -> Option<f64> {
        env.map(|l| l + self.flame_lux.get(&a).copied().unwrap_or(0.0))
    }

    /// What frightens a person fighter this moment (w2 3.11), each kind once. Dark is what is dark to his own
    /// eyes where he stands.
    fn morale_events(
        &self,
        state: &FightState,
        actor: ActorId,
        sheet: &ActorSheet,
        events: &[FightEvent],
    ) -> Vec<MoraleEventKind> {
        let my = state.sides.get(&actor);
        let mut ev: Vec<MoraleEventKind> = Vec::new();
        let allies: BTreeSet<ActorId> = state
            .sides
            .iter()
            .filter(|(a, sd)| **a != actor && Some(*sd) == my)
            .map(|(a, _)| *a)
            .collect();
        let fell: BTreeSet<ActorId> = we_fight::kernel::fallen(events)
            .into_iter()
            .chain(self.fell.iter().chain(&self.fell_late).copied())
            .filter(|a| allies.contains(a))
            .collect();
        if !fell.is_empty() {
            ev.push(MoraleEventKind::OwnFellNear {
                count: fell.len() as u32,
                of: Some(allies.len() as u32),
            });
        }
        let lux = self
            .kernel
            .own_lux
            .get(&actor)
            .copied()
            .or_else(|| self.light_at(actor, self.lux));
        // \[NEW\] The dark frightens by the foe who may strike out of it, not when all of them sleep or lie senseless.
        let threatened = state
            .sides
            .iter()
            .any(|(a, sd)| Some(sd) != my && !self.kernel.still.contains(a));
        if threatened && lux.is_some_and(|l| l < DARK_LUX) {
            ev.push(MoraleEventKind::Dark);
        }
        if state
            .arena
            .pos
            .get(&actor)
            .and_then(|p| self.water.at(*p))
            .is_some()
        {
            ev.push(MoraleEventKind::Water);
        }
        let before = self.wounds_before.get(&actor).copied().unwrap_or(0);
        if let Some(lethality) =
            crate::body::worst_new_lethality(sheet, before, &self.lethality).filter(|l| *l > 0.0)
        {
            ev.push(MoraleEventKind::SelfWounded { lethality });
        }
        if let Some(x) = self.extras.get(&actor) {
            for k in x {
                if !ev
                    .iter()
                    .any(|e| std::mem::discriminant(e) == std::mem::discriminant(k))
                {
                    ev.push(k.clone());
                }
            }
        }
        ev
    }

    /// \[NEW\] Of the threats of this moment those that are new or greater than what he has felt already, and what he has
    /// felt with them. What has ended is forgotten, but for the wounds. Who began the fight chose what he found: only what
    /// grows after that is new to him.
    fn news(
        &self,
        actor: ActorId,
        tr: &we_mind::Traits,
        found: Vec<MoraleEventKind>,
    ) -> (Vec<MoraleEventKind>, BTreeMap<Dread, f64>) {
        let none = BTreeMap::new();
        let before = self.nerve.get(&actor).map_or(&none, |n| &n.felt);
        let began = self.began.contains(&actor);
        let mut felt: BTreeMap<Dread, f64> = before
            .iter()
            .filter(|(d, _)| **d == Dread::Wound)
            .map(|(d, x)| (*d, *x))
            .collect();
        let mut new = Vec::new();
        for k in found {
            let Some(d) = Dread::of(&k) else {
                new.push(k);
                continue;
            };
            let now = Some(we_mind::mind::morale::event_p(&k, tr, &self.morale))
                .filter(|x| x.is_finite())
                .unwrap_or(0.0);
            let was = before
                .get(&d)
                .copied()
                .or_else(|| (began && d.chosen()).then_some(now));
            if was.is_none_or(|w| now > w + 1e-9) {
                new.push(k);
            }
            felt.insert(d, was.map_or(now, |w| w.max(now)));
        }
        if new.iter().all(|k| *k == MoraleEventKind::Covered) {
            new.clear();
        }
        (new, felt)
    }

    /// \[NEW\] The nerve he brings to this moment's check: the fear of the scene or of the fight, whichever is greater, as
    /// far as time has left it (`CALM_S`, `PANIC_MAX_S`), whoever stands near him. `stirred`: something new frightened
    /// him now, or he was hurt.
    fn nerve_now(&self, state: &FightState, actor: ActorId, stirred: bool) -> Nerve {
        let now = state.time_s;
        let mut n = self.nerve.get(&actor).cloned().unwrap_or_default();
        n.fear = n
            .fear
            .max(self.fear.get(&actor).copied().unwrap_or(FearState::Steady));
        if n.fear == FearState::Panic {
            n.panic_since_s = n.panic_since_s.or(Some(now));
        }
        let calm_s = now - n.calm_since_s.unwrap_or(now);
        let spent = n.panic_since_s.is_some_and(|t| now - t >= PANIC_MAX_S);
        if stirred || n.calm_since_s.is_none() {
            n.calm_since_s = Some(now);
        }
        if spent || (!stirred && calm_s >= CALM_S) {
            n.fear = match n.fear {
                FearState::Panic => FearState::Shaken,
                FearState::Shaken | FearState::Steady => FearState::Steady,
            };
            n.calm_since_s = Some(now);
            n.panic_since_s = None;
        }
        n
    }

    /// \[NEW\] The answer of the check: the greater of the fear left in him and what the save gave. It is kept for the next
    /// moment.
    fn answered(
        &self,
        state: &FightState,
        actor: ActorId,
        mut n: Nerve,
        mut r: MoraleResult,
    ) -> Known<MoraleResult> {
        if r.effect == FearState::Panic {
            n.panic_since_s = n.panic_since_s.or(Some(state.time_s));
        }
        n.fear = n.fear.max(r.effect);
        r.effect = n.fear;
        self.nerve_after.borrow_mut().insert(actor, n);
        Known::Value(r)
    }

    /// The answer of a fear check that could not be made (DECISIONS 29: a gap, never a silent pass).
    /// The fear he holds stays in force and the gap is kept in `gaps`. Without held fear, or
    /// when the fight itself has the actor in a panic worse than the held fear, the answer is the
    /// gap, and the resolver leaves the fight's own state of the actor as it is.
    fn unmade_fear_check(
        &self,
        state: &FightState,
        actor: ActorId,
        n: Nerve,
        gap: Gap,
    ) -> Known<MoraleResult> {
        let held = n.fear;
        self.nerve_after.borrow_mut().insert(actor, n);
        if held == FearState::Steady
            || (held < FearState::Panic && state.has_status(actor, FightStatus::Panic))
        {
            return Known::Gap(gap);
        }
        self.gaps.borrow_mut().push(gap);
        Known::Value(MoraleResult {
            effect: held,
            until_s: None,
        })
    }
}

/// The share of its healthy speed capacity that the wounds, blood loss and conditions of a checks actor
/// leave it. The state of the body (`SheetState`: tiredness, hunger, illness) is in `a.body`, so it is on both
/// sides of the quotient and cancels: a move takes it from the mover alone.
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
pub(crate) fn composure_save(
    judge: &we_checks::Judge,
    sheet: &ActorSheet,
    x: f64,
    root: Stream,
    key: &we_checks::dice::RollKey,
) -> Result<FearState, SaveRefused> {
    use we_checks::saves::SaveEffect;
    let actor = we_fight::kernel::actor_of(sheet).map_err(SaveRefused::Sheet)?;
    let src = we_checks::dice::DiceSource::from_root(root, we_checks::dice::DiceScope::Scene);
    let r = judge
        .save_fear(&actor, x, &src, key)
        .map_err(SaveRefused::Save)?;
    Ok(match r.effect {
        SaveEffect::Panic => FearState::Panic,
        SaveEffect::Shaken => FearState::Shaken,
        _ => FearState::Steady,
    })
}

/// Fight rows whose target felt the actor (w3 3.6.5 contacts of events).
const CONTACT_CODES: [&str; 3] = ["hit", "free_strike", "grabbed"];

/// The fight link.
pub struct FightLink;

/// The beast link: beasts outside a fight keep their flight distance or close on prey (w2 3.9).
pub struct BeastLink;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod ground_tests;

mod ports_and_opening;
pub use ports_and_opening::*;

mod moment;
pub use moment::*;
