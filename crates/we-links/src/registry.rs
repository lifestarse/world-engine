//! The link registry (w2 2.1, 3.1, 4): lifecycle points in a fixed order, error wrapping, scene-start
//! rollback, "run all, raise first" at scene end, unique verbs and ports built once.

use crate::error::{BuildError, LinkError, LinkResult, Point};
use crate::ids::{ActionId, LinkId, PortFail, PortId, Target};
use crate::pipeline::{self, Phase};
use crate::scene::{ActionResult, Intent, Moves, OfferRow, Percepts, Scene, SceneEvent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::Effect;
use we_contracts::keys::{ItemId, PlaceId};
use we_contracts::scene::SceneLog;
use we_core::id::ActorId;
use we_sim::WorldState;

/// Days a daily catch-up covers at most (w2 3.6 CATCHUP_DAYS).
pub const CATCHUP_DAYS: i64 = 366;

/// Primitive of a port call (w2 2.5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Primitive {
    /// Start (or one-shot do).
    #[default]
    Plan,
    KeepDoing,
    Stop,
    Query,
    /// A domain primitive name (core 65-primitive table key).
    Prim(String),
}

/// A call into a port (executor of the action pipeline).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct PortCall {
    pub family: String,
    pub class: Option<String>,
    pub primitive: Primitive,
    pub patient: Target,
    pub recipient: Target,
    pub source: Target,
    pub destination: Target,
    pub instrument: Target,
    pub amount: Option<f64>,
    pub method: Option<String>,
    pub topic: Option<String>,
    /// Family cost (duration), s.
    pub seconds: Option<f64>,
    pub step_s: f64,
    pub left_s: Option<f64>,
    pub degree: Option<i8>,
    pub society: Vec<String>,
    pub events: Vec<String>,
    pub witnesses: Option<Vec<ActorId>>,
}

/// A port's reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct PortReply {
    pub ok: bool,
    pub reason: Option<PortFail>,
    pub effects: Vec<Effect>,
    pub finished: bool,
    /// Numbers of a query reply (kind codes as keys).
    pub data: BTreeMap<String, f64>,
}

impl PortReply {
    pub fn ok() -> PortReply {
        PortReply { ok: true, ..Default::default() }
    }
    pub fn done() -> PortReply {
        PortReply { ok: true, finished: true, ..Default::default() }
    }
    pub fn fail(why: PortFail) -> PortReply {
        PortReply { ok: false, reason: Some(why), finished: true, ..Default::default() }
    }
    pub fn with(mut self, k: &str, v: f64) -> PortReply {
        self.data.insert(k.to_string(), v);
        self
    }
}

/// A port executor.
pub type PortFn = fn(&mut Scene, ActorId, &PortCall) -> PortReply;
/// Offer rows of an action for an actor (targets).
pub type OfferFn = fn(&Scene, ActorId) -> Vec<Target>;
/// Apply an action.
pub type ApplyFn = fn(&mut Scene, ActorId, &Intent) -> ActionResult;

/// An action a link contributes.
#[derive(Clone, Copy)]
pub struct ActionDecl {
    pub id: ActionId,
    /// None => offered to everyone with no target.
    pub offer: Option<OfferFn>,
    pub apply: ApplyFn,
    /// Reachable from a free intent only.
    pub hidden: bool,
}

/// A long-running heat job on an item (w2 2.6 acts_heat).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeatRec {
    pub c: f64,
    pub minute: i64,
}

/// A feature left at a place by earthworks (w2 3.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    pub kind: String,
    pub by: ActorId,
    /// Share done (1 = finished; partial work persists).
    pub frac: f64,
    pub minute: i64,
}

/// A hand move in progress (w2 2.10): the item is in the hand only from ready_s on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandMove {
    pub actor: ActorId,
    pub draw: bool,
    pub ready_s: Option<f64>,
    pub from: Option<we_contracts::scales::PersonSlot>,
}

/// A law case queued for the society law step (w2 3.5, 3.9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LawCase {
    pub minute: i64,
    pub offence: String,
    pub actor: ActorId,
    pub victim: Option<ActorId>,
    pub witnesses: Vec<ActorId>,
    pub self_defence: bool,
}

/// An engagement record (w2 3.9 scene end tally, 3.13 war score).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Engagement {
    pub scene: String,
    pub minute: i64,
    /// Per side: dead, wounded, fled, captured.
    pub sides: BTreeMap<we_contracts::keys::SideId, [u32; 4]>,
}

/// Link-owned persistent world data (w2 8 "persisted world-data become typed components").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LinkWorldData {
    pub installed: bool,
    pub last_daily: Option<i64>,
    /// Seconds burnt per lit item.
    pub lit_s: BTreeMap<ItemId, f64>,
    pub acts_heat: BTreeMap<ItemId, HeatRec>,
    pub features: BTreeMap<PlaceId, Vec<Feature>>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub captives: BTreeMap<ActorId, crate::society::Captive>,
    pub hand_moves: BTreeMap<ItemId, HandMove>,
    pub law_queue: Vec<LawCase>,
    pub engagements: Vec<Engagement>,
    /// Accumulated war score per side from engagements (w2 3.13).
    pub war_score: BTreeMap<we_contracts::keys::SideId, f64>,
    /// Hazard events whose harm was applied in a scene, by event id (the daily step skips them).
    pub hazards_applied: BTreeMap<String, Vec<ActorId>>,
    /// Per-family counters (never global: w2 6 "family counters").
    pub counters: BTreeMap<String, u64>,
    /// Days processed by the daily point (for tests and audits).
    pub days_done: u64,
    /// Food stock of each country in months (0..9, we-society `StateCard.food`), recorded by the
    /// host from the polity cards (w2 3.11 population: `state_rec["food_months"]`). \[NEW\] the
    /// we-sim polity facts carry no food stock yet, so the link keeps its own copy.
    pub food_months: BTreeMap<we_contracts::keys::PolityId, f64>,
    /// Food stock of single settlements in months (w2 3.11 `settlement_rec["food_months"]`), used
    /// when the country has none.
    #[serde(with = "we_contracts::validate::pairs")]
    pub site_food_months: BTreeMap<we_core::id::SiteId, f64>,
}

impl LinkWorldData {
    /// Next value of a named counter (1, 2, ...).
    pub fn next(&mut self, name: &str) -> u64 {
        let c = self.counters.entry(name.to_string()).or_insert(0);
        *c += 1;
        *c
    }
}

/// What the world-facing points see: the world state in place plus the link data, and (when the
/// host has them) the world oracles (polity facts for the install-time polity refresh and the law
/// step at scene end, w2 3.13).
pub struct LinkWorld<'a> {
    pub state: &'a mut WorldState,
    pub data: &'a mut LinkWorldData,
    pub oracles: Option<&'a we_sim::WorldOracles>,
}

impl<'a> LinkWorld<'a> {
    /// The world without oracles (every oracle-dependent step is skipped and recorded as a gap).
    pub fn new(state: &'a mut WorldState, data: &'a mut LinkWorldData) -> LinkWorld<'a> {
        LinkWorld { state, data, oracles: None }
    }
    /// The world with its oracles.
    pub fn with_oracles(mut self, or: &'a we_sim::WorldOracles) -> LinkWorld<'a> {
        self.oracles = Some(or);
        self
    }
}

/// One subsystem glued into the scene. Every method is optional.
pub trait Link: Send + Sync {
    fn id(&self) -> LinkId;
    fn install(&self, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        Ok(())
    }
    fn daily(&self, _w: &mut LinkWorld<'_>, _day: i64) -> LinkResult<()> {
        Ok(())
    }
    fn scene_start(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        Ok(())
    }
    fn before_inputs(&self, _s: &mut Scene) -> LinkResult<()> {
        Ok(())
    }
    /// Raw percepts of the moment (the sensing pass that opens the perceive point).
    fn sense(&self, _s: &mut Scene, _p: &mut Percepts) -> LinkResult<()> {
        Ok(())
    }
    fn perceive(&self, _s: &mut Scene, _p: &mut Percepts) -> LinkResult<()> {
        Ok(())
    }
    fn resolve(&self, _s: &mut Scene, _moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        Ok(vec![])
    }
    fn scene_end(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>, _log: Option<&SceneLog>) -> LinkResult<()> {
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![]
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![]
    }
}

/// The registry: links by id (order fixed by LinkId), actions and ports built once.
pub struct LinkRegistry {
    links: BTreeMap<LinkId, Box<dyn Link>>,
    actions: BTreeMap<ActionId, (LinkId, ActionDecl)>,
    ports: BTreeMap<PortId, (LinkId, PortFn)>,
    /// Ports families request (missing_ports reports those without an executor).
    requested: Vec<PortId>,
}

impl LinkRegistry {
    /// Builds a registry: validates the schedule, unique links, actions and ports.
    pub fn build(links: Vec<Box<dyn Link>>) -> Result<LinkRegistry, BuildError> {
        pipeline::check()?;
        let mut map: BTreeMap<LinkId, Box<dyn Link>> = BTreeMap::new();
        for l in links {
            let id = l.id();
            if map.contains_key(&id) {
                return Err(BuildError::DuplicateLink(id));
            }
            map.insert(id, l);
        }
        let mut actions = BTreeMap::new();
        let mut ports = BTreeMap::new();
        for (id, l) in &map {
            for a in l.actions() {
                if let Some((other, _)) = actions.get(&a.id) {
                    return Err(BuildError::DuplicateAction { action: a.id, a: *other, b: *id });
                }
                actions.insert(a.id, (*id, a));
            }
            for (p, f) in l.ports() {
                if let Some((other, _)) = ports.get(&p) {
                    return Err(BuildError::DuplicatePort { port: p, a: *other, b: *id });
                }
                ports.insert(p, (*id, f));
            }
        }
        Ok(LinkRegistry { links: map, actions, ports, requested: PortId::ALL.to_vec() })
    }

    /// The standard registry with every link of this crate.
    pub fn standard() -> LinkRegistry {
        let links: Vec<Box<dyn Link>> = vec![
            Box::new(crate::process::ActsLink),
            Box::new(crate::touch::ApproachLink),
            Box::new(crate::fight::BeastLink),
            Box::new(crate::body::BodyLink),
            Box::new(crate::creatures::CreaturesLink),
            Box::new(crate::fight::FightLink),
            Box::new(crate::fire::FireLink),
            Box::new(crate::fire::acts::FireActsLink),
            Box::new(crate::touch::GearHandsLink),
            Box::new(crate::hazards::HazardsLink),
            Box::new(crate::items::ItemsLink),
            Box::new(crate::knowledge::KnowledgeLink),
            Box::new(crate::perception::PerceptionLink),
            Box::new(crate::society::SocietyLink),
            Box::new(crate::space::SpaceLink),
            Box::new(crate::touch::TouchLink),
            Box::new(crate::water::WaterLink),
            Box::new(crate::knowledge::WorldDataLink),
        ];
        match LinkRegistry::build(links) {
            Ok(r) => r,
            // The standard set is fixed at compile time; a duplicate is a programming error caught by tests.
            Err(e) => panic!("standard link registry: {e}"),
        }
    }

    /// Sets the ports families request (missing_ports checks against them).
    pub fn with_requested(mut self, ports: Vec<PortId>) -> LinkRegistry {
        self.requested = ports;
        self
    }

    pub fn link_ids(&self) -> Vec<LinkId> {
        self.links.keys().copied().collect()
    }

    fn each(&self, phase: Phase) -> impl Iterator<Item = &Box<dyn Link>> {
        pipeline::list(phase).iter().filter_map(move |id| self.links.get(id))
    }

    /// Install once per world; returns the links installed now.
    pub fn install(&self, w: &mut LinkWorld<'_>) -> Result<Vec<LinkId>, LinkError> {
        if w.data.installed {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        for l in self.each(Phase::SceneStart) {
            l.install(w).map_err(|c| LinkError::new(l.id(), Point::Install, c))?;
            out.push(l.id());
        }
        w.data.installed = true;
        Ok(out)
    }

    /// Daily point: processes the days (last, day] in order, at most CATCHUP_DAYS (w2 7.14: monotone,
    /// going back in time never re-runs a day). Returns whether any day ran.
    pub fn daily(&self, w: &mut LinkWorld<'_>, day: i64) -> Result<bool, LinkError> {
        let start = match w.data.last_daily {
            Some(last) if last >= day => return Ok(false),
            Some(last) => (last + 1).max(day - CATCHUP_DAYS + 1),
            None => day,
        };
        for d in start..=day {
            for l in self.each(Phase::SceneStart) {
                l.daily(w, d).map_err(|c| LinkError::new(l.id(), Point::Daily, c))?;
            }
            w.data.last_daily = Some(d);
            w.data.days_done += 1;
        }
        Ok(true)
    }

    /// Scene start in order; on failure at link k, scene_end(None) runs on the links started before k
    /// (their errors go to the diagnostics with the link in the subject), then the original error is returned.
    pub fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> Result<(), LinkError> {
        let mut started: Vec<LinkId> = Vec::new();
        for l in self.each(Phase::SceneStart) {
            if let Err(c) = l.scene_start(s, w) {
                let err = LinkError::new(l.id(), Point::SceneStart, c);
                for id in &started {
                    if let Some(prev) = self.links.get(id) {
                        if let Err(e) = prev.scene_end(s, w, None) {
                            s.gap(*id, "scene_end", format!("{id:?}: {e}"));
                        }
                    }
                }
                return Err(err);
            }
            started.push(l.id());
        }
        Ok(())
    }

    pub fn before_inputs(&self, s: &mut Scene) -> Result<(), LinkError> {
        for l in self.each(Phase::BeforeInputs) {
            l.before_inputs(s).map_err(|c| LinkError::new(l.id(), Point::BeforeInputs, c))?;
        }
        Ok(())
    }

    /// The perceive point: the sensing pass fills the percepts, then the perceive chain runs on
    /// them, each link receiving the previous output.
    pub fn perceive(&self, s: &mut Scene, p: &mut Percepts) -> Result<(), LinkError> {
        for l in self.each(Phase::Sense) {
            l.sense(s, p).map_err(|c| LinkError::new(l.id(), Point::Perceive, c))?;
        }
        for l in self.each(Phase::Perceive) {
            l.perceive(s, p).map_err(|c| LinkError::new(l.id(), Point::Perceive, c))?;
        }
        Ok(())
    }

    /// The percepts of the perceive point without touching the scene (we-world request pass 2):
    /// the sensing pass and the perceive chain mutate their scene (wake rolls, attention), so they
    /// run here on a copy, which is dropped.
    pub fn percepts_of(&self, s: &Scene) -> Result<Percepts, LinkError> {
        let mut probe = s.clone();
        let mut p = Percepts::new();
        self.perceive(&mut probe, &mut p)?;
        Ok(p)
    }

    /// Resolve: concatenated events (also appended to the scene log).
    pub fn resolve(&self, s: &mut Scene, moves: &Moves) -> Result<Vec<SceneEvent>, LinkError> {
        let mut out = Vec::new();
        for l in self.each(Phase::Resolve) {
            let ev = l.resolve(s, moves).map_err(|c| LinkError::new(l.id(), Point::Resolve, c))?;
            out.extend(ev);
        }
        s.events.extend(out.iter().cloned());
        Ok(out)
    }

    /// Scene end on all links even if some fail; errors go to the diagnostics, the first is returned.
    pub fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, log: Option<&SceneLog>) -> Result<(), LinkError> {
        let mut first: Option<LinkError> = None;
        for l in self.each(Phase::End) {
            if let Err(c) = l.scene_end(s, w, log) {
                s.gap(l.id(), "scene_end", format!("{:?}: {c}", l.id()));
                if first.is_none() {
                    first = Some(LinkError::new(l.id(), Point::SceneEnd, c));
                }
            }
        }
        match first {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The action menu of an actor: rows sorted by action then target.
    pub fn offers(&self, s: &Scene, a: ActorId) -> Vec<OfferRow> {
        let mut out = Vec::new();
        for (id, (_, d)) in &self.actions {
            if d.hidden {
                continue;
            }
            match d.offer {
                None => out.push(OfferRow { action: *id, target: Target::None }),
                Some(f) => out.extend(f(s, a).into_iter().map(|t| OfferRow { action: *id, target: t })),
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Applies an action; an unknown action is an error.
    pub fn apply(&self, s: &mut Scene, a: ActorId, i: &Intent) -> Result<ActionResult, LinkError> {
        let Some((link, d)) = self.actions.get(&i.action) else {
            return Err(LinkError::new(LinkId::Acts, Point::Apply, format!("unknown action {:?}", i.action)));
        };
        let _ = link;
        Ok((d.apply)(s, a, i))
    }

    pub fn port(&self, id: PortId) -> Option<PortFn> {
        self.ports.get(&id).map(|(_, f)| *f)
    }

    /// Calls a port; a missing executor is a NoPort refusal.
    pub fn call_port(&self, s: &mut Scene, a: ActorId, id: PortId, call: &PortCall) -> PortReply {
        match self.port(id) {
            Some(f) => f(s, a, call),
            None => PortReply::fail(PortFail::NoPort),
        }
    }

    /// Requested or declared ports without an executor (fight.move is served by the fight resolver).
    pub fn missing_ports(&self) -> Vec<PortId> {
        let mut out: Vec<PortId> = self.requested.iter().chain(PortId::ALL.iter()).copied().filter(|p| *p != PortId::FightMove && !self.ports.contains_key(p)).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Every action id the registry knows (hidden included).
    pub fn action_ids(&self) -> Vec<ActionId> {
        self.actions.keys().copied().collect()
    }
}

/// The shared standard registry (built once; used by the process runner to reach ports).
pub fn standard() -> &'static LinkRegistry {
    static REG: std::sync::OnceLock<LinkRegistry> = std::sync::OnceLock::new();
    REG.get_or_init(LinkRegistry::standard)
}

/// Read-only perceive of the standard registry ([`LinkRegistry::percepts_of`]).
pub fn percepts_of(s: &Scene) -> Result<Percepts, LinkError> {
    standard().percepts_of(s)
}
