//! The `Engine`: owner of the world state, the oracles, the record and the master loop
//! (ARCHITECTURE.md 7.2, 9.3, 10.2).
//!
//! Time moves only in `advance` / `step`. The loop visits fixed instants: every standard hour
//! (automatic scene checks), every standard day (tier re-evaluation, link daily point, place
//! graphs) and the moment instants of open scenes; between them the world layer runs
//! (`we_sim::daily::advance`, itself bound to local-day boundaries). Because every facade-side
//! decision is taken at an instant of that grid, the result does not depend on how a span is cut
//! into calls (step-size independence outside long skips).
use crate::config::EngineConfig;
use crate::control::Session;
use crate::error::{EngineError, GenesisError};
use crate::events::WorldEvent;
use crate::genesis::{self, Derived, GenesisInfo};
use crate::places::{site_graph, SiteGraph};
use crate::scene::SceneRun;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_contracts::control::Controller;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::ControllerId;
use we_core::canon::{self, Hash128, Versions};
use we_core::event::{Event, Scope};
use we_core::id::{ActorId, EventSeq, PersonId, PlaceId, SceneId, SiteId, WorldSeed};
use we_core::record::{EventStore, Record, SnapshotWrite, StoreError};
use we_core::sched::Lod;
use we_core::time::{Epoch, Instant, Span, MINUTES_PER_YEAR, STD_DAY_MINUTES};
use we_links::{LinkError, LinkId, LinkRegistry, LinkWorldData, Point};
use we_sim::{SimEvent, WorldOracles, WorldState};

/// Snapshot format of this crate. 3: `LinkWorldData::last_daily` counts settlement local days
/// (w1 7.4), no longer standard 1440-minute days, so a format-2 save would never run the links
/// daily again and is refused. 4: the snapshot stores `NameService::generator_hash` (s05 8.10).
/// 5: `EnvPoint.humidity` of an open scene (`Scene.env`, `Scene.outside`) is a share 0..1; format 4
/// and older stored percent, and the scene would read 60 % as the share 60.0 until the next world
/// minute, so such a save is refused. 6: the snapshot stores the place graphs (`Snapshot::places`),
/// and the percepts of an open scene carry `dist_m` and `place`; a format-5 save has no graphs, and
/// the ones in use when it was written cannot be derived from it. The hazard step reads these graphs
/// (DECISIONS.md 34), so the log after a format-5 snapshot would also be replayed under other rules.
///
/// A save of another format is intact, only not readable by this build: opening it is a
/// `LoadError::VersionMismatch` (ARCHITECTURE.md 10.2), never a damaged snapshot.
// 4 is taken by `names_generator` (r1-names), 5 by the humidity share (r1-body-wiring), 6 by the
// place graphs and percepts (r1-space-place-graph). A branch that changes the saved layout takes the
// next free number when it merges, even if it also says 6.
pub const SNAPSHOT_FORMAT: u32 = 6; // place graphs, percept distance and place

/// Why `advance` / `step` returned (ARCHITECTURE.md 9.3).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    BudgetSpent,
    NeedDecision,
    ControlledPersonDied(ControllerId),
    WorldEnded,
}

/// The report of one `advance` / `step` call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepReport {
    pub now: Instant,
    pub stopped: StopReason,
    /// Events appended by this call.
    pub events: u64,
    /// Controllers the engine waits for.
    pub waiting: Vec<ControllerId>,
    /// Decisions this call deferred to the NPC policy (`advance` only).
    #[serde(default)]
    pub deferred: u64,
    /// Scenes a link error stopped since the previous report (w2 3.1), in order; each also has a
    /// `WorldEvent::SceneFailed` row and was closed with the end `SCENE_FAILED`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<SceneFailure>,
}

/// A scene that a link error stopped (w2 3.1 `LinkError`): which link, at which point, why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneFailure {
    pub scene: SceneId,
    pub link: LinkId,
    pub point: Point,
    pub error: String,
}

impl SceneFailure {
    pub fn of(scene: SceneId, e: &LinkError) -> SceneFailure {
        SceneFailure {
            scene,
            link: e.link,
            point: e.point,
            error: e.cause.clone(),
        }
    }
}

/// Why snapshot bytes were refused by `Snapshot::decode`.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SnapshotError {
    /// Written under another `SNAPSHOT_FORMAT`.
    #[error("snapshot format {0} (engine {engine})", engine = SNAPSHOT_FORMAT)]
    Format(u32),
    /// This build's format (or no readable format number), but the bytes do not decode.
    #[error("{0}")]
    Decode(String),
}

/// The serialized world (ARCHITECTURE.md 10.2): inputs, state and the facade's own open work.
#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub format: u32,
    pub seed: WorldSeed,
    /// `NameService::generator_hash` of the run that wrote the snapshot (s05 8.10). The state keeps
    /// the generated display names of its persons and sites, but the names of people born or
    /// materialised later, with the parts taken from the recorded parents (only people born in the
    /// simulation have them) and from the spouse, come from the generator: another one would give
    /// new names that do not fit the stored ones, so `Engine::open` and `Engine::rollback` refuse
    /// the snapshot.
    pub names_generator: Hash128,
    pub spec: GenesisSpec,
    pub cfg: EngineConfig,
    pub info: GenesisInfo,
    /// The world state (the whereabouts registry included; its transient movement log is not saved).
    pub state: WorldState,
    pub link: LinkWorldData,
    /// The place graphs in use (`Engine::graphs`), in site order. They are those of the last
    /// `refresh_places`, which the people of `state` may have outrun since (a death, a new job), so
    /// they are saved and not derived again: roads and the hazard day read them, and a restored
    /// world has to go on as the one that was saved.
    pub places: Vec<SiteGraph>,
    pub scenes: Vec<SceneRun>,
    pub sessions: Vec<Session>,
    pub watch: Vec<SiteId>,
    pub next_controller: u64,
    pub reported_dead: Vec<ControllerId>,
    pub ended: bool,
    /// World-side state of the act families (absent while empty).
    #[serde(default)]
    pub acts_ext: crate::dispatch::ActsExt,
}

impl Snapshot {
    /// Decodes snapshot bytes of this build's `SNAPSHOT_FORMAT`. A snapshot of another format is
    /// refused by its format number, also when its fields no longer decode here.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Snapshot, SnapshotError> {
        #[derive(Deserialize)]
        struct Head {
            format: u32,
        }
        match canon::from_json_bytes::<Snapshot>(bytes) {
            Ok(snap) if snap.format == SNAPSHOT_FORMAT => Ok(snap),
            Ok(snap) => Err(SnapshotError::Format(snap.format)),
            Err(e) => match canon::from_json_bytes::<Head>(bytes) {
                Ok(head) if head.format != SNAPSHOT_FORMAT => Err(SnapshotError::Format(head.format)),
                _ => Err(SnapshotError::Decode(e.to_string())),
            },
        }
    }
}

fn acts_ext_idle(x: &&crate::dispatch::ActsExt) -> bool {
    x.is_empty()
}

#[derive(Serialize)]
struct SnapshotRef<'a> {
    format: u32,
    seed: WorldSeed,
    names_generator: Hash128,
    spec: &'a GenesisSpec,
    cfg: &'a EngineConfig,
    info: &'a GenesisInfo,
    state: &'a WorldState,
    link: &'a LinkWorldData,
    places: Vec<&'a SiteGraph>,
    scenes: Vec<&'a SceneRun>,
    sessions: Vec<&'a Session>,
    watch: Vec<SiteId>,
    next_controller: u64,
    reported_dead: Vec<ControllerId>,
    ended: bool,
    #[serde(skip_serializing_if = "acts_ext_idle")]
    acts_ext: &'a crate::dispatch::ActsExt,
}

/// The engine facade.
pub struct Engine<S: EventStore> {
    pub(crate) cfg: EngineConfig,
    pub(crate) seed: WorldSeed,
    pub(crate) spec: GenesisSpec,
    pub(crate) derived: Derived,
    pub(crate) or: WorldOracles,
    pub(crate) st: WorldState,
    pub(crate) link: LinkWorldData,
    pub(crate) scenes: BTreeMap<SceneId, SceneRun>,
    pub(crate) sessions: BTreeMap<ControllerId, Session>,
    /// In-process controllers (never serialized).
    pub(crate) scripted: BTreeMap<ControllerId, Box<dyn Controller>>,
    pub(crate) watch: BTreeSet<SiteId>,
    pub(crate) info: GenesisInfo,
    pub(crate) next_controller: u64,
    pub(crate) reported_dead: BTreeSet<ControllerId>,
    pub(crate) ended: bool,
    /// The place graph of every site with materialised people, as of the last `refresh_places`
    /// (saved in the snapshot).
    pub(crate) graphs: BTreeMap<SiteId, SiteGraph>,
    /// Derived: the statistical resident roster of the home settlement (owner decision 10).
    pub(crate) roster: genesis::Roster,
    pub(crate) record: Record<S>,
    /// Replay of a save: nothing is appended to the record.
    pub(crate) replaying: bool,
    pub(crate) events: u64,
    pub(crate) rows_since_snapshot: u64,
    /// Derived: the act families, their catalogue and the free classes offered to controllers,
    /// built once per engine (never serialized; spec-acts ACTS-10).
    pub(crate) acts: Arc<crate::dispatch::ActsSetup>,
    /// Opened with `open_read_only`: commits are refused.
    pub(crate) read_only: bool,
    /// The link registry of the scene and daily points (never serialized: code, not state).
    pub(crate) links: &'static LinkRegistry,
    /// Scene failures not yet handed out in a `StepReport` (never serialized).
    pub(crate) failures: Vec<SceneFailure>,
    /// The last journal commit failed (its text): pending rows are not durable and inputs are
    /// refused until a commit succeeds (requests/_external-review.md B3). Never serialized.
    pub(crate) degraded: Option<String>,
    /// Family state the contract records cannot carry: food states of items and the deferred
    /// family effects (`dispatch::ActsExt`; saved in the snapshot).
    pub(crate) acts_ext: crate::dispatch::ActsExt,
}

/// The embedded-data stamp of this build (`Versions::data`): bumped by hand, not a hash of the tables.
/// Bump the literal in the same commit as any change to an embedded data table (ARCHITECTURE.md 10.1,
/// OPEN in requests/we-world.md).
fn data_hash() -> Hash128 {
    canon::hash128(b"we-world.data.v1")
}

impl<S: EventStore> Engine<S> {
    /// Creates a world (w1 3.2) and commits its first snapshot.
    pub fn genesis(
        seed: WorldSeed,
        spec: &GenesisSpec,
        cfg: EngineConfig,
        store: S,
    ) -> Result<Engine<S>, GenesisError> {
        let acts = Arc::new(crate::dispatch::ActsSetup::standard(seed).map_err(GenesisError::Acts)?);
        let mut record = Record::open(store)?;
        if record.load_snapshot()?.is_some() {
            return Err(GenesisError::NotEmpty);
        }
        if record.versions()?.is_none() {
            record.stamp(Versions::current(data_hash()))?;
        }
        let derived = genesis::derive(seed, spec, &cfg)?;
        let (or, gaps) = genesis::oracles(seed, spec, &cfg, &derived, Epoch::new(derived.start()));
        let (st, sim_events, info) = genesis::populate(seed, spec, &cfg, &derived, &or)?;
        let roster = genesis::roster(seed, spec, &cfg, &derived, &st)?;
        let mut e = Engine {
            cfg,
            seed,
            spec: spec.clone(),
            derived,
            or,
            st,
            link: LinkWorldData::default(),
            scenes: BTreeMap::new(),
            sessions: BTreeMap::new(),
            scripted: BTreeMap::new(),
            watch: BTreeSet::new(),
            info,
            next_controller: 0,
            reported_dead: BTreeSet::new(),
            ended: false,
            graphs: BTreeMap::new(),
            roster,
            record,
            replaying: false,
            events: 0,
            rows_since_snapshot: 0,
            read_only: false,
            degraded: None,
            acts,
            links: we_links::registry::standard(),
            failures: Vec::new(),
            acts_ext: Default::default(),
        };
        if let Some(model) = e.derived.model.clone() {
            let rec = model.materialized();
            if let Ok(ev) = Event::new(e.st.now, Scope::World, &rec) {
                e.push_event(ev);
            }
        }
        for g in gaps {
            let ev = e.st.gap("world.genesis.oracle", g);
            e.log_sim(ev.into_iter().collect());
        }
        e.log_sim(sim_events);
        {
            let mut w = we_links::LinkWorld::new(&mut e.st, &mut e.link).with_oracles(&e.or);
            if let Err(err) = e.links.install(&mut w) {
                let ev = e.st.gap("world.links.install", format!("{err:?}"));
                e.log_sim(ev.into_iter().collect());
            }
        }
        // Sites that start Active are the first watch points (owner decision 10).
        e.watch =
            e.st.sites
                .iter()
                .filter(|(_, s)| s.lod == Lod::Active)
                .map(|(id, _)| id)
                .collect();
        e.refresh_places();
        let persons = e.st.people.len() as u32;
        let (site, year) = (e.info.home_site, e.info.year);
        e.emit(WorldEvent::Started {
            seed: seed.0,
            site,
            persons,
            year,
        });
        e.commit(true, false).map_err(|x| match x {
            EngineError::Store(s) => GenesisError::Store(s),
            other => GenesisError::Sim(other.to_string()),
        })?;
        Ok(e)
    }

    // ---- reads ------------------------------------------------------------------------------

    pub fn now(&self) -> Instant {
        self.st.now
    }
    pub fn config(&self) -> &EngineConfig {
        &self.cfg
    }
    pub fn seed(&self) -> WorldSeed {
        self.seed
    }
    pub fn info(&self) -> &GenesisInfo {
        &self.info
    }
    /// The genesis spec this world was created from (requests/we-cli.md item 3).
    pub fn spec(&self) -> &GenesisSpec {
        &self.spec
    }
    /// Head of the event record.
    pub fn head(&self) -> EventSeq {
        self.record.head().seq
    }
    /// The record (read access for tools and tests).
    pub fn record(&self) -> &Record<S> {
        &self.record
    }
    /// Gives the store back (clean exit should call `close` first).
    pub fn into_store(self) -> S {
        self.record.into_store()
    }
    /// The statistical resident roster of the home settlement: every household of it, whether
    /// materialised yet or not (owner decision 10).
    pub fn roster(&self) -> &genesis::Roster {
        &self.roster
    }
    /// Open scenes in id order.
    pub fn open_scenes(&self) -> Vec<SceneId> {
        self.scenes.keys().copied().collect()
    }
    /// Replaces the link registry (w2 3.1) the scenes, their menus and the daily link point run
    /// on from now on; the default is `we_links::registry::standard()`, which genesis installed.
    /// The registry is code, not state: it is not saved, and `Engine::open` replays a save on
    /// the standard registry.
    pub fn set_links(&mut self, links: &'static LinkRegistry) {
        self.links = links;
    }

    pub(crate) fn snapshot_bytes(&self) -> Result<Vec<u8>, EngineError> {
        let names_generator = self
            .or
            .names
            .generator_hash()
            .map_err(|e| EngineError::Snapshot(e.to_string()))?;
        let snap = SnapshotRef {
            format: SNAPSHOT_FORMAT,
            seed: self.seed,
            names_generator,
            spec: &self.spec,
            cfg: &self.cfg,
            info: &self.info,
            state: &self.st,
            link: &self.link,
            places: self.graphs.values().collect(),
            scenes: self.scenes.values().collect(),
            sessions: self.sessions.values().collect(),
            watch: self.watch.iter().copied().collect(),
            next_controller: self.next_controller,
            reported_dead: self.reported_dead.iter().copied().collect(),
            ended: self.ended,
            acts_ext: &self.acts_ext,
        };
        canon::to_canon_bytes(&snap).map_err(|e| EngineError::Snapshot(e.to_string()))
    }

    /// BLAKE2b-128 of the canonical snapshot (ARCHITECTURE.md 11 determinism tests). A world
    /// whose snapshot cannot be serialized has no fingerprint: the snapshot error is returned.
    pub fn fingerprint(&self) -> Result<Hash128, EngineError> {
        self.snapshot_bytes().map(|b| canon::hash128(&b))
    }

    // ---- events -----------------------------------------------------------------------------

    pub(crate) fn planet_id(&self) -> Option<we_core::id::PlanetId> {
        self.st.planet.as_ref().map(|p| p.planet_id)
    }

    pub(crate) fn push_event(&mut self, ev: Event) {
        if self.replaying {
            return;
        }
        self.events += 1;
        // A due snapshot holds the count at the row limit, which may be u64::MAX.
        self.rows_since_snapshot = self.rows_since_snapshot.saturating_add(1);
        self.record.add_events([ev]);
    }

    /// Appends a world-layer event at the current instant.
    pub(crate) fn emit(&mut self, ev: WorldEvent) {
        if self.replaying {
            return;
        }
        let scope = match ev.scene() {
            Some(s) => Scope::Scene(s),
            None => Scope::World,
        };
        match Event::new(self.st.now, scope, &ev) {
            Ok(e) => self.push_event(e),
            Err(err) => {
                let _ = self.st.gap("world.event.encode", err.to_string());
            }
        }
    }

    /// Appends world-state events.
    pub(crate) fn log_sim(&mut self, evs: Vec<SimEvent>) {
        if self.replaying || evs.is_empty() {
            return;
        }
        let (at, planet) = (self.st.now, self.planet_id());
        for ev in &evs {
            match we_sim::events::to_event(ev, at, planet, Scope::World) {
                Ok(e) => self.push_event(e),
                Err(err) => {
                    let _ = self.st.gap("world.event.encode", err.to_string());
                }
            }
        }
    }

    /// Appends world-state events, each at the instant it happened.
    pub(crate) fn log_sim_at(&mut self, evs: Vec<(Instant, SimEvent)>) {
        if self.replaying || evs.is_empty() {
            return;
        }
        let planet = self.planet_id();
        for (at, ev) in &evs {
            match we_sim::events::to_event(ev, *at, planet, Scope::World) {
                Ok(e) => self.push_event(e),
                Err(err) => {
                    let _ = self.st.gap("world.event.encode", err.to_string());
                }
            }
        }
    }

    pub(crate) fn gap(&mut self, code: &'static str, about: impl core::fmt::Display) {
        let ev = self.st.gap(code, about);
        self.log_sim(ev.into_iter().collect());
    }

    /// Commits pending rows; with `snapshot` also the state (kept = a save point). A failure
    /// marks the engine degraded (inputs are refused, see `degraded`); a success clears it.
    pub(crate) fn commit(&mut self, snapshot: bool, keep: bool) -> Result<EventSeq, EngineError> {
        if self.replaying {
            return Ok(self.record.head().seq);
        }
        if self.read_only {
            return Err(EngineError::Store(we_core::record::StoreError::ReadOnly(
                "engine opened read-only".into(),
            )));
        }
        match self.commit_rows(snapshot, keep) {
            Ok(seq) => {
                self.degraded = None;
                Ok(seq)
            }
            Err(e) => {
                self.degraded = Some(e.to_string());
                Err(e)
            }
        }
    }

    fn commit_rows(&mut self, snapshot: bool, keep: bool) -> Result<EventSeq, EngineError> {
        let due = snapshot || self.rows_since_snapshot >= self.cfg.snapshot_every_rows;
        let snap = if due {
            Some(SnapshotWrite {
                bytes: self.snapshot_bytes()?,
                keep,
            })
        } else {
            None
        };
        if snap.is_none() && self.record.pending() == 0 {
            return Ok(self.record.head().seq);
        }
        let snapped = snap.is_some();
        // On failure the record restores its head and pending rows, so a later commit retries them.
        let head = self.record.commit(snap)?;
        if snapped {
            self.rows_since_snapshot = 0;
        }
        Ok(head.seq)
    }

    /// The commit that ends an input (a step of the loop, a submitted intent). A read-only
    /// engine runs in memory only (`open_read_only`): there is nothing to commit, by design.
    pub(crate) fn commit_input(&mut self) -> Result<(), String> {
        if self.read_only {
            return Ok(());
        }
        self.commit(false, false).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Refuses an input while the engine is degraded: first retries the failed commit; the input
    /// goes ahead only when that retry succeeds (requests/_external-review.md B3).
    pub(crate) fn refuse_if_degraded(&mut self) -> Result<(), String> {
        if self.degraded.is_none() {
            return Ok(());
        }
        self.commit(false, false).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Why the engine refuses inputs: the error of the last failed journal commit, until a
    /// commit succeeds (any input retries it first; `save_point` and `close` commit too).
    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }

    // ---- place graphs -------------------------------------------------------------------------

    /// Rebuilds the place graphs of the sites with materialised people, puts people without a
    /// place at their home and hands the graphs to the road oracle (requests/we-sim.md item 28).
    /// It runs only at instants that do not depend on how a caller cuts the time: standard midnights
    /// (`grid_hooks`), a change of the watch, an attach and the end of a long skip. A rebuild at the
    /// start of each slice of `advance_world` would make the places of a hazard day depend on the cut;
    /// a restored world needs none, because it gets the graphs of its snapshot (`load_snapshot`).
    pub(crate) fn refresh_places(&mut self) {
        let mut sites: BTreeSet<SiteId> = BTreeSet::new();
        for (_, p) in self.st.people.iter() {
            if p.core.alive {
                sites.insert(p.core.site);
            }
        }
        let mut graphs = BTreeMap::new();
        for site in sites {
            // Open water at the site: only what the model says ([NEW]: a port or a river tile).
            let water = self.derived.map.as_ref().is_some_and(|m| {
                m.settlements
                    .iter()
                    .any(|s| s.settlement_id == site && s.is_port)
            });
            graphs.insert(site, site_graph(&self.st, site, water));
        }
        let mut moves: Vec<(PersonId, PlaceId, Option<PlaceId>)> = Vec::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive {
                continue;
            }
            let Some(g) = graphs.get(&p.core.site) else {
                continue;
            };
            let home = g.home_of.get(&pid).copied();
            let here = self.st.whereabouts.place_of(ActorId::Person(pid));
            let known = here.is_some_and(|h| g.place(h).is_some());
            if !known || p.ext.home != home {
                moves.push((pid, home.unwrap_or(g.street), home));
            }
        }
        for (pid, at, home) in moves {
            let here = self.st.whereabouts.place_of(ActorId::Person(pid));
            let known = here.is_some_and(|h| {
                self.st
                    .people
                    .get(pid)
                    .and_then(|p| graphs.get(&p.core.site))
                    .is_some_and(|g| g.place(h).is_some())
            });
            if !known {
                put(&mut self.st, ActorId::Person(pid), at);
            }
            if let Some(p) = self.st.people.get_mut(pid) {
                p.ext.home = home;
                if let (Some(job), Some(g)) = (p.econ.job.as_mut(), graphs.get(&p.core.site)) {
                    if job.place.is_none() {
                        job.place = g.work_of.get(&pid).copied();
                    }
                }
            }
        }
        self.use_graphs(graphs);
    }

    /// Makes `graphs` the place graphs of the engine and of the road oracle.
    fn use_graphs(&mut self, graphs: BTreeMap<SiteId, SiteGraph>) {
        let roads = we_sim::oracles::GraphRoads {
            graphs: graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect(),
            opts: Default::default(),
        };
        self.or.roads = Some(Arc::new(roads));
        self.graphs = graphs;
    }

    /// The place of a person and the graph it belongs to.
    pub(crate) fn place_of(&self, pid: PersonId) -> Option<(&SiteGraph, PlaceId)> {
        let p = self.st.people.get(pid)?;
        let g = self.graphs.get(&p.core.site)?;
        let here = self
            .st
            .whereabouts
            .place_of(ActorId::Person(pid))
            .filter(|h| g.place(*h).is_some())
            .unwrap_or(g.street);
        Some((g, here))
    }

    // ---- tiers --------------------------------------------------------------------------------

    /// The focus set (ARCHITECTURE.md 7.3): sites of controlled persons and the watch points.
    pub(crate) fn focus(&self) -> BTreeSet<SiteId> {
        let mut f = self.watch.clone();
        for s in self.sessions.values() {
            if let Some(p) = self.st.people.get(s.person) {
                if p.core.alive {
                    f.insert(p.core.site);
                }
            }
        }
        f
    }

    /// Re-evaluates the tier of every site: focus sites are Active, the others Background.
    /// Statistical sites stay Statistical until they enter the focus (ARCHITECTURE.md 7.3).
    pub(crate) fn reassign_lod(&mut self) {
        let focus = self.focus();
        let plan: Vec<(SiteId, Lod)> = self
            .st
            .sites
            .iter()
            .filter_map(|(id, s)| {
                let want = if focus.contains(&id) {
                    Lod::Active
                } else if s.lod == Lod::Statistical {
                    Lod::Statistical
                } else {
                    Lod::Background
                };
                (want != s.lod).then_some((id, want))
            })
            .collect();
        for (site, lod) in plan {
            self.set_lod(site, lod);
        }
        self.materialise_near_observed();
    }

    /// Materialises the roster households near the observed agents (owner decision 10, w1 8.5):
    /// a watched home settlement observes the genesis household, a controlled resident its own
    /// household; every household within `genesis::RESIDENT_WINDOW` roster positions of one of
    /// them is added. Materialised residents stay (they only become unobserved).
    pub(crate) fn materialise_near_observed(&mut self) {
        let site = self.roster.site;
        let mut anchors = BTreeSet::new();
        if self.watch.contains(&site) {
            anchors.insert(0);
        }
        for s in self.sessions.values() {
            if let Some(p) = self.st.people.get(s.person) {
                if p.core.alive && p.core.site == site {
                    anchors.insert(genesis::Roster::position(&p.core.natural));
                }
            }
        }
        let (start, now) = (self.derived.start(), self.st.now);
        let mut events = Vec::new();
        let mut new = BTreeSet::new();
        for i in self.roster.near(&anchors) {
            match genesis::materialise_household(&mut self.st, &self.or, &self.roster, i, start, now, &mut events) {
                Ok(ids) => new.extend(ids),
                Err(e) => {
                    if let Some(g) = self.st.gap("world.residents.materialise", format!("household {i}:{e}")) {
                        events.push(g);
                    }
                }
            }
        }
        if !new.is_empty() {
            genesis::settle_new(&mut self.st, &self.or, &self.derived, &new, &mut events);
        }
        self.log_sim(events);
    }

    pub(crate) fn set_lod(&mut self, site: SiteId, lod: Lod) {
        match self.st.set_site_lod(site, lod) {
            Ok(ev) => {
                self.log_sim(ev);
                self.emit(WorldEvent::SiteLod { site, lod });
            }
            Err(e) => self.gap("world.lod", format!("{site:?}:{e}")),
        }
    }

    /// Adds or removes a watch point; a watched site is Active (ARCHITECTURE.md 9.3 `watch`).
    /// Refused while the engine is degraded (`EngineError::Commit`).
    pub fn watch(&mut self, site: SiteId, on: bool) -> Result<(), EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        if !self.st.sites.contains(site) {
            return Ok(());
        }
        let changed = if on {
            self.watch.insert(site)
        } else {
            self.watch.remove(&site)
        };
        if changed {
            self.emit(WorldEvent::Watch { site, on });
            self.reassign_lod();
            self.refresh_places();
        }
        Ok(())
    }

    // ---- the master loop ----------------------------------------------------------------------

    /// Moves the world clock by `span` (ARCHITECTURE.md 7.2, 9.3-9.4): runs to the end, and every
    /// decision an external controller would have to make on the way is deferred to the NPC policy
    /// (`StepReport.deferred` counts them). Stops early only when a controlled person dies or the
    /// world ends. Use `run_until_decision` to stop at the first decision instead.
    /// `Err(EngineError::Commit)` when the journal commit at its end fails or the engine is
    /// degraded by an earlier failed commit that still cannot be retried. Any other engine error
    /// on the way (a scene whose fingerprint cannot be computed) is returned too; see `run_mode`
    /// for the state it leaves.
    pub fn advance(&mut self, span: Span) -> Result<StepReport, EngineError> {
        let target = self
            .st
            .now
            .saturating_add(if span.is_negative() { Span::ZERO } else { span });
        self.run_mode(target, true, true)
    }

    /// Like `advance`, but stops with `NeedDecision` as soon as an external controller has to
    /// decide (nothing is deferred).
    pub fn run_until_decision(&mut self, span: Span) -> Result<StepReport, EngineError> {
        let target = self
            .st
            .now
            .saturating_add(if span.is_negative() { Span::ZERO } else { span });
        self.run_mode(target, true, false)
    }

    /// One slice of the master loop: at most `budget`, at most up to the next fixed instant.
    pub fn step(&mut self, budget: Span) -> Result<StepReport, EngineError> {
        let target = self.st.now.saturating_add(if budget.is_negative() {
            Span::ZERO
        } else {
            budget
        });
        self.run(target, false)
    }

    pub(crate) fn run(&mut self, target: Instant, many: bool) -> Result<StepReport, EngineError> {
        self.run_mode(target, many, false)
    }

    /// Defers every waiting external controller; the number deferred.
    fn defer_waiting(&mut self) -> Result<u64, EngineError> {
        let w = self.waiting();
        for c in &w {
            self.defer_inner(*c);
        }
        if !w.is_empty() {
            self.settle()?;
        }
        Ok(w.len() as u64)
    }

    /// The loop behind `advance`, `run_until_decision` and `step`. Refused while the engine is
    /// degraded; a failed commit at its end is `EngineError::Commit` (the world moved in memory,
    /// its rows stay pending and the engine is degraded). Any other engine error inside the loop
    /// stops it where it happened and is returned as is: nothing more is emitted or committed, so
    /// the journal ends at the last good commit and the world in memory is part-way through the
    /// failed slice (reopen it from its store).
    pub(crate) fn run_mode(
        &mut self,
        target: Instant,
        many: bool,
        defer: bool,
    ) -> Result<StepReport, EngineError> {
        self.refuse_if_degraded().map_err(EngineError::Commit)?;
        let ev0 = self.events;
        let start = self.st.now;
        let mut deferred = 0u64;
        // Whether the run changed the world without moving the clock (see `Advanced` below).
        let mut changed = false;
        if defer {
            changed |= self.settle()?;
            deferred += self.defer_waiting()?;
        }
        let minutes = target.since(start).as_minutes_floor();
        if many
            && !self.replaying
            && minutes > self.cfg.skip_threshold_days * STD_DAY_MINUTES
            && !self.any_waiting_or_scripted()
        {
            self.long_skip(target)?;
        }
        let stopped = loop {
            if self.ended {
                break StopReason::WorldEnded;
            }
            changed |= self.settle()?;
            if let Some(c) = self.next_dead() {
                changed = true;
                break StopReason::ControlledPersonDied(c);
            }
            if !self.waiting().is_empty() {
                if !defer {
                    break StopReason::NeedDecision;
                }
                let n = self.defer_waiting()?;
                deferred += n;
                // A controller that is still waiting after a deferral cannot be driven: stop.
                if n == 0 || !self.waiting().is_empty() {
                    break StopReason::NeedDecision;
                }
            }
            if self.st.now >= target {
                break StopReason::BudgetSpent;
            }
            let next = self.next_instant(target);
            self.advance_world(next);
            self.grid_hooks(next);
            if !many {
                self.settle()?;
                break if self.waiting().is_empty() {
                    StopReason::BudgetSpent
                } else {
                    StopReason::NeedDecision
                };
            }
        };
        // A run that did not move the clock is logged too when it changed the world (due scene
        // moments, expired deferrals, scripted controllers, a deferral, a death report): replay
        // has to run it at the same place among the inputs. A run that did nothing is not.
        if self.st.now > start || changed || deferred > 0 {
            let to = self.st.now;
            self.emit(WorldEvent::Advanced { to });
        }
        self.commit_input().map_err(EngineError::Commit)?;
        Ok(StepReport {
            now: self.st.now,
            stopped,
            events: self.events - ev0,
            waiting: self.waiting(),
            deferred,
            failed: std::mem::take(&mut self.failures),
        })
    }

    /// The next fixed instant after now, not beyond `target`.
    fn next_instant(&self, target: Instant) -> Instant {
        let now = self.st.now;
        let grid = if self.cfg.auto_scenes || self.cfg.scene.day_scenes {
            60
        } else {
            STD_DAY_MINUTES
        };
        let m = now.minute().0;
        let next_grid =
            Instant::at_minute(m.div_euclid(grid).saturating_add(1).saturating_mul(grid));
        let mut next = target.min(next_grid);
        // A deferred family effect lands at its own instant, not at the next grid point.
        if let Some(due) = self.acts_ext.router.next_due() {
            let t = crate::dispatch::due_instant(due);
            if t > now && t < next {
                next = t;
            }
        }
        for s in self.scenes.values() {
            let t = s.next_time();
            if t > now && t < next {
                next = t;
            }
        }
        for s in self.sessions.values() {
            if let Some(t) = s.defer_until {
                if t > now && t < next {
                    next = t;
                }
            }
            // A controlled person becomes free: a decision point of the daily mode.
            if let Some(p) = self.st.people.get(s.person) {
                let free = Instant::at_minute(p.plan.busy_until);
                if !s.autopilot && p.scene_held.is_none() && free > now && free < next {
                    next = free;
                }
            }
        }
        next
    }

    /// Runs the world layer up to `until` (people in scenes are held by their scene).
    fn advance_world(&mut self, until: Instant) {
        let before = self.links_day();
        let mut exec = we_sim::ports::LocalExecutor;
        match we_sim::daily::advance_timed(&mut self.st, &self.or, &mut exec, until) {
            Ok(ev) => self.log_sim_at(ev),
            Err(e) => {
                self.gap("world.advance.failed", e.to_string());
                self.ended = true;
            }
        }
        if self.st.now < until && !self.ended {
            // The world layer never leaves the clock behind; if it did, time itself ended.
            self.gap("world.advance.short", format!("{:?}", self.st.now));
            self.ended = true;
        }
        // Deferred family effects whose time has come (the passive phase of an act).
        self.residue_due();
        if self.ended {
            return;
        }
        if let Some(day) = self.links_day().filter(|d| before.is_none_or(|b| *d > b)) {
            let mut w = we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            if let Err(err) = self.links.daily(&mut w, day.0) {
                self.gap("world.links.daily", format!("{err:?}"));
            }
        }
    }

    /// The local day the links daily belongs to (w1 7.4: one `LocalDay` per settlement): the
    /// latest local day whose start the we-sim daily pipeline has reached in any settlement
    /// (the `daily_done` cursor, on the site's own solar clock). The link data are one store for
    /// the world, so the links daily runs once per local day, when the first settlement enters
    /// it; the registry's monotone cursor catches up skipped days. None without settlements.
    fn links_day(&self) -> Option<we_core::time::LocalDay> {
        self.st
            .sites
            .values()
            .map(|s| s.clock(self.st.epoch).local(s.daily_done).day)
            .max()
    }

    /// Facade work bound to the fixed grid: hourly scene checks, daily tiers and places (the
    /// links daily follows the settlements' local days, in `advance_world`).
    fn grid_hooks(&mut self, at: Instant) {
        if at.ms_in_minute() != 0 {
            return;
        }
        let m = at.minute().0;
        if m.rem_euclid(STD_DAY_MINUTES) == 0 {
            self.acts_day(at, m.div_euclid(STD_DAY_MINUTES));
            self.reassign_lod();
            self.refresh_places();
            // The registry's movement log is transient (not saved): keep it bounded to the current day.
            self.st.whereabouts.prune_before(at);
        }
        if self.cfg.auto_scenes && m.rem_euclid(60) == 0 {
            self.auto_scenes();
        }
        if self.cfg.scene.day_scenes && m.rem_euclid(60) == 0 {
            self.day_scenes();
        }
    }

    /// A long skip (ARCHITECTURE.md 7.2): scenes close, every site is demoted for the skip and
    /// the focus is promoted again at the end; detail inside the skip is folded.
    pub(crate) fn long_skip(&mut self, target: Instant) -> Result<(), EngineError> {
        let from = self.st.now;
        let far = target.since(from).as_minutes_floor()
            > self
                .cfg
                .far_threshold_years
                .saturating_mul(MINUTES_PER_YEAR);
        self.emit(WorldEvent::LongSkip {
            from,
            to: target,
            far,
        });
        let open: Vec<SceneId> = self.scenes.keys().copied().collect();
        for id in open {
            self.close_scene(id, "skip", None)?;
        }
        let lod = if far {
            Lod::Statistical
        } else {
            Lod::Background
        };
        let sites: Vec<SiteId> = self
            .st
            .sites
            .iter()
            .filter(|(_, s)| s.lod != lod && (far || s.lod != Lod::Statistical))
            .map(|(id, _)| id)
            .collect();
        for s in sites {
            self.set_lod(s, lod);
        }
        self.advance_world(target);
        self.reassign_lod();
        self.refresh_places();
        Ok(())
    }

    // ---- save points and rollback (w1 3.3, 3.32) ---------------------------------------------

    /// Commits a kept snapshot; returns the seq to roll back to. A world whose snapshot cannot
    /// be serialized has no save point: the snapshot error is returned and nothing is emitted.
    pub fn save_point(&mut self) -> Result<EventSeq, EngineError> {
        let fingerprint = self.fingerprint()?;
        self.emit(WorldEvent::SavePoint { fingerprint });
        self.commit(true, true)
    }

    /// Clean exit: commits pending rows and a current snapshot.
    pub fn close(&mut self) -> Result<EventSeq, EngineError> {
        self.commit(true, false)
    }

    /// Save points of the record, ascending.
    pub fn save_points(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.record.save_points()
    }

    /// Loads snapshot bytes into this engine (state, place graphs, sessions, scenes); in-process
    /// controllers are lost. The graphs are the saved ones: a rebuild here would give the restored
    /// world other places than the one that ran on has until its next `refresh_places`.
    pub(crate) fn load_snapshot(&mut self, bytes: &[u8]) -> Result<(), String> {
        let snap = Snapshot::decode(bytes).map_err(|e| e.to_string())?;
        if snap.seed != self.seed || snap.spec != self.spec {
            return Err("snapshot of another world".to_string());
        }
        self.st = snap.state;
        self.link = snap.link;
        self.scenes = snap.scenes.into_iter().map(|s| (s.id, s)).collect();
        self.sessions = snap
            .sessions
            .into_iter()
            .map(|s| (s.controller, s))
            .collect();
        self.watch = snap.watch.into_iter().collect();
        self.info = snap.info;
        self.next_controller = snap.next_controller;
        self.reported_dead = snap.reported_dead.into_iter().collect();
        self.ended = snap.ended;
        self.failures.clear();
        self.acts_ext = snap.acts_ext;
        self.scripted.clear();
        for s in self.sessions.values_mut() {
            s.scripted = false;
        }
        self.use_graphs(snap.places.into_iter().map(|g| (g.graph.settlement, g)).collect());
        Ok(())
    }
}

/// Moves an actor to a place at once (the registry's `place` is for first placement only).
pub(crate) fn put(st: &mut WorldState, a: ActorId, to: PlaceId) -> bool {
    st.whereabouts.remove(a);
    st.whereabouts.place(a, to, None, None).is_ok()
}

/// Version triple of this build (manifest of a save).
pub fn versions() -> Versions {
    Versions::current(data_hash())
}

/// `NameService::generator_hash` of the names service every world of this build runs on (s05 8.10,
/// `genesis::world_names`). It depends on neither seed, spec nor config, so a save can be checked
/// against it without opening the world.
pub fn names_generator() -> Result<Hash128, EngineError> {
    genesis::world_names()
        .generator_hash()
        .map_err(|e| EngineError::Snapshot(e.to_string()))
}

impl WorldEvent {
    /// The scene an event belongs to.
    pub fn scene(&self) -> Option<SceneId> {
        match self {
            WorldEvent::SceneOpened { scene, .. }
            | WorldEvent::ActorSeated { scene, .. }
            | WorldEvent::ActorAdmitted { scene, .. }
            | WorldEvent::ActorLeft { scene, .. }
            | WorldEvent::MomentResolved { scene, .. }
            | WorldEvent::Utterance { scene, .. }
            | WorldEvent::Introduced { scene, .. }
            | WorldEvent::MoveFailed { scene, .. }
            | WorldEvent::Felt { scene, .. }
            | WorldEvent::BodyEvent { scene, .. }
            | WorldEvent::TieDeed { scene, .. }
            | WorldEvent::Salient { scene, .. }
            | WorldEvent::Beat { scene, .. }
            | WorldEvent::Ambient { scene, .. }
            | WorldEvent::Visitor { scene, .. }
            | WorldEvent::Fainted { scene, .. }
            | WorldEvent::SceneFailed { scene, .. }
            | WorldEvent::SceneClosed { scene, .. } => Some(*scene),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{LoadError, RollbackError};
    use we_core::record::MemStore;
    use we_hazards::local as hz;
    use we_sim::oracles::WeatherOracle;

    /// Mild weather with calm hourly rows, so the hazard day of a bare world runs.
    struct CalmDays;

    impl WeatherOracle for CalmDays {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<we_sim::oracles::WeatherSample> {
            EngineConfig::bare().bare_weather
        }
        fn hazard_hours(&self, _lat: f64, _lon: f64, _start: Instant, hours: u32) -> Option<Vec<hz::HazardHour>> {
            Some(vec![hz::HazardHour::calm(15.0, 60.0); hours as usize])
        }
        fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<hz::MonthClimate> {
            Some(hz::MonthClimate { precip_mm: 60.0, norm_precip_mm: 60.0, spi3: 0.0 })
        }
    }

    /// The id of the one event of `with_hazard`.
    const EVENT: &str = "only.x";

    /// A bare world at a standard midnight on calm flat ground, where `data` strikes at 10:00 of the
    /// home site's local day `after` days from today.
    fn with_hazard(seed: u64, after: i64, data: hz::HazardKind) -> Engine<MemStore> {
        let mut e = bare(seed, 4);
        let into_day = e.st.now.minute().0.rem_euclid(STD_DAY_MINUTES);
        e.advance(Span::minutes(STD_DAY_MINUTES - into_day)).expect("advance");
        e.or.weather = Some(Arc::new(CalmDays));
        let (now, epoch) = (e.st.now, e.st.epoch);
        let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
        let today = s.clock(epoch).local(now).day.0;
        let day = today + after;
        s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
        s.hazards.state.day = Some(today - 1);
        s.hazards.events.push(hz::HazardEvent {
            id: EVENT.into(),
            day,
            minute: 600,
            dur_min: 60,
            near: true,
            start: day * i64::from(s.day_min) + 600,
            data,
        });
        e
    }

    /// DECISIONS 34: the hazard day reads the place graph of the last hand-over, so the graph is part
    /// of a save. Somebody who lives alone dies before a save point: the world that runs on and the one
    /// that returns to the save point must flood the same places, his house included. So for the next
    /// day and for the last day of a long skip, which refreshes the graphs only at its end.
    #[test]
    fn a_restored_world_meets_a_hazard_in_the_same_places() {
        same_places_after_a_rollback(1);
        same_places_after_a_rollback(EngineConfig::bare().skip_threshold_days + 1);
    }

    /// The flood comes on the last of `days` days after the save point.
    fn same_places_after_a_rollback(days: i64) {
        let flood = hz::HazardKind::Flood { depth_m: 0.3, rise_m_h: 0.1, fast: false, onset: true, flow_ms: 0.0 };
        let mut e = with_hazard(52, days - 1, flood);
        let (home_site, head) = (e.info.home_site, e.info.head.expect("head"));
        let loner = e.st.people.iter().map(|(id, _)| id).find(|p| *p != head).expect("somebody else");
        // Without an address he has a dwelling of his own.
        e.st.people.get_mut(loner).expect("loner").ext.address = None;
        e.refresh_places();
        let house = e.graphs[&home_site].home_of[&loner];
        assert_eq!(e.graphs[&home_site].home_of.values().filter(|h| **h == house).count(), 1);
        let now = e.st.now;
        we_sim::life::apply_deaths(&mut e.st, &[(loner, "fall".into())], now);
        let sp = e.save_point().expect("save point");
        let graphs = e.graphs.clone();
        // The days after the save point: the damaged places and the fingerprint at their end.
        let run = |e: &mut Engine<MemStore>| {
            e.advance(Span::minutes(days * STD_DAY_MINUTES)).expect("advance");
            let hit: Vec<PlaceId> = e.st.sites.get(home_site).expect("home site").hazards.damage.keys().copied().collect();
            (hit, e.fingerprint().expect("fingerprint"))
        };
        let ran_on = run(&mut e);
        assert!(ran_on.0.contains(&house), "{days} days: the flood reached the house: {:?}", ran_on.0);
        e.rollback(sp).expect("rollback");
        assert_eq!(e.graphs, graphs, "the graphs of the save point are back");
        assert_eq!(e.or.place_graph(home_site), Some(&graphs[&home_site].graph));
        assert_eq!(run(&mut e), ran_on, "{days} days");
    }

    /// DECISIONS 34: nobody is stepped during a long skip, so who was on the street when it began meets
    /// the hazards of its days at home: a storm that fells a tree on everybody outdoors spares him.
    #[test]
    fn a_storm_of_a_long_skip_spares_who_was_on_the_street_when_it_began() {
        let skip = EngineConfig::bare().skip_threshold_days + 1;
        let trees = hz::HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
        let mut e = with_hazard(53, skip - 1, trees);
        let (site, who) = (e.info.home_site, e.info.head.expect("head"));
        let street = e.graphs[&site].street;
        assert!(put(&mut e.st, ActorId::Person(who), street));
        e.advance(Span::minutes(skip * STD_DAY_MINUTES)).expect("advance");
        let skipped = e.god().events_of::<WorldEvent>().expect("events");
        assert!(skipped.iter().any(|w| matches!(w, WorldEvent::LongSkip { .. })));
        let met = &e.st.sites.get(site).expect("home site").hazards.applied;
        assert!(met.get(EVENT).is_some_and(|p| p.contains(&who)), "the storm came: {met:?}");
        let p = e.st.people.get(who).expect("head");
        assert!(p.core.alive);
        assert!(p.body.as_ref().expect("body").wounds.is_empty(), "a tree fell on him");
    }

    /// DECISIONS 34: a far skip makes the home site Statistical, and its last days are caught up only when it is
    /// Active again. Nobody lived them, so a storm of those days spares who stands on the street after the skip.
    #[test]
    fn a_storm_of_a_far_skip_spares_who_is_on_the_street_when_it_is_caught_up() {
        let days = EngineConfig::bare().far_threshold_years * MINUTES_PER_YEAR / STD_DAY_MINUTES + 2;
        let trees = hz::HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
        let mut e = with_hazard(54, days - 3, trees);
        // The storm is inside the days that are run one by one.
        e.or.cfg.max_catchup_days = 5;
        let site = e.info.home_site;
        let target = e.st.now.saturating_add(Span::minutes(days * STD_DAY_MINUTES));
        e.long_skip(target).expect("skip");
        // `events_of` reads committed rows only.
        e.commit(false, false).expect("commit");
        let skipped = e.god().events_of::<WorldEvent>().expect("events");
        assert!(skipped.iter().any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
        assert_eq!(e.st.sites.get(site).expect("home site").lod, Lod::Active);
        let who = e.st.people.iter().find(|(_, p)| p.core.alive && p.core.site == site).map(|(id, _)| id).expect("a survivor");
        let street = e.graphs[&site].street;
        assert!(put(&mut e.st, ActorId::Person(who), street));
        // The days up to the end of the skip, before anybody takes a step.
        we_sim::catch_up(&mut e.st, &e.or, target);
        assert_eq!(e.st.whereabouts.place_of(ActorId::Person(who)), Some(street));
        let met = &e.st.sites.get(site).expect("home site").hazards.applied;
        assert!(met.get(EVENT).is_some_and(|p| p.contains(&who)), "the storm came: {met:?}");
        let p = e.st.people.get(who).expect("survivor");
        assert!(p.core.alive);
        assert!(p.body.as_ref().expect("body").wounds.is_empty(), "a tree fell on him");
    }

    fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
        let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        s.persons = persons;
        Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis")
    }

    /// A world whose snapshot canon refuses (a non-finite number) has no fingerprint and no save
    /// point: the snapshot error comes back, never the zero hash (external review B1).
    #[test]
    fn an_unserializable_world_has_no_fingerprint() {
        let mut e = bare(7, 4);
        let good = e.fingerprint().expect("a fresh world serializes");
        assert_ne!(good, Hash128::ZERO);
        let home = e.info.home_site;
        e.st.sites.get_mut(home).expect("home site").lat = f64::NAN;
        let err = e.fingerprint().expect_err("NaN cannot be canonical");
        assert!(
            matches!(&err, EngineError::Snapshot(m) if m.contains("non-finite")),
            "{err:?}"
        );
        let events = e.events;
        assert!(matches!(e.save_point(), Err(EngineError::Snapshot(_))));
        assert_eq!(e.events, events, "no SavePoint event without a fingerprint");
    }

    /// A names generator that differs from the standard one (another reserved substring).
    fn other_names() -> Arc<we_names::NameService> {
        let settings = we_names::NamesSettings {
            reserved_substrings: vec!["zor".into()],
            ..we_names::NamesSettings::default()
        };
        Arc::new(we_names::NameService::new(settings).expect("names service"))
    }

    /// The hash `we verify` compares a save with is the one an open world stamps.
    #[test]
    fn the_names_generator_of_the_build_is_that_of_a_world() {
        let e = bare(13, 2);
        assert_eq!(
            names_generator().expect("names generator hash"),
            e.or.names.generator_hash().expect("names generator hash")
        );
    }

    /// s05 8.10: the snapshot stores the names generator hash, and a save written by another
    /// generator is refused on open, naming both hashes: the names it would give to people who
    /// come later would not fit the display names stored in the save.
    #[test]
    fn a_save_of_another_names_generator_is_refused() {
        let mut e = bare(8, 4);
        assert!(
            e.st.people.iter().any(|(_, p)| p.core.name.is_some()),
            "generated names are part of the state"
        );
        let engine = e.or.names.generator_hash().expect("names generator hash");
        e.or.names = other_names();
        let save = e.or.names.generator_hash().expect("names generator hash");
        assert_ne!(save, engine);
        e.close().expect("close writes a snapshot");
        match Engine::open(e.into_store(), None) {
            Err(crate::error::LoadError::NamesGenerator { save: s, engine: g }) => {
                assert_eq!((s, g), (save, engine));
            }
            other => panic!("expected a names generator mismatch, got {:?}", other.map(|_| ())),
        }
    }

    /// A snapshot of an older format lacks fields of this one; it is refused by its format number,
    /// not by the first missing field, and opening such a save is a version mismatch.
    #[test]
    fn a_snapshot_of_an_older_format_is_refused_by_its_format() {
        let mut e = bare(10, 4);
        let mut v: serde_json::Value =
            canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
        let o = v.as_object_mut().expect("object");
        o.insert("format".into(), (SNAPSHOT_FORMAT - 1).into());
        o.remove("names_generator").expect("the hash is stored");
        let old = serde_json::to_vec(&v).expect("bytes");
        let err = Snapshot::decode(&old).err().expect("refused");
        assert_eq!(err, SnapshotError::Format(SNAPSHOT_FORMAT - 1));
        assert_eq!(
            err.to_string(),
            format!("snapshot format {} (engine {SNAPSHOT_FORMAT})", SNAPSHOT_FORMAT - 1)
        );
        e.record
            .commit(Some(SnapshotWrite { bytes: old, keep: false }))
            .expect("the record takes any snapshot bytes");
        match Engine::open(e.into_store(), None) {
            Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, format!("snapshot format {}", SNAPSHOT_FORMAT - 1));
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
    }

    /// A bump of meaning only leaves every field decodable: the format number alone refuses such a
    /// snapshot, older or newer.
    #[test]
    fn a_snapshot_of_another_format_is_refused_although_every_field_decodes() {
        let e = bare(11, 4);
        let mut v: serde_json::Value =
            canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
        let same = serde_json::to_vec(&v).expect("bytes");
        assert_eq!(Snapshot::decode(&same).err(), None, "every field decodes");
        for format in [SNAPSHOT_FORMAT - 1, SNAPSHOT_FORMAT + 1] {
            v["format"] = format.into();
            let other = serde_json::to_vec(&v).expect("bytes");
            assert_eq!(Snapshot::decode(&other).err(), Some(SnapshotError::Format(format)));
        }
    }

    /// The same check guards rollback: a save point written under another generator is refused
    /// before the world and the record are touched. The world moves on after the save point, so
    /// a rollback that loaded it (or wrote its branch row) before refusing would show.
    #[test]
    fn a_save_point_of_another_names_generator_is_not_restored() {
        let mut e = bare(9, 4);
        let save = e.or.names.generator_hash().expect("names generator hash");
        let sp = e.save_point().expect("save point");
        let kept = e.fingerprint().expect("fingerprint");
        e.advance(Span::hours(2)).expect("advance");
        // Compared under one generator: the fingerprint covers the generator hash too.
        assert_ne!(e.fingerprint().expect("fingerprint"), kept, "the world left the save point");
        e.or.names = other_names();
        let engine = e.or.names.generator_hash().expect("names generator hash");
        assert_ne!(save, engine);
        // The current snapshot is now one of the running generator, not that of the save point.
        e.close().expect("close writes a snapshot");
        let fp = e.fingerprint().expect("fingerprint");
        let head = e.head();
        assert!(head > sp, "the record went on after the save point");
        let current = e.record().load_snapshot().expect("current snapshot").expect("written");
        assert!(current != e.record().kept_snapshot(sp).expect("kept snapshot"));
        match e.rollback(sp) {
            Err(crate::error::RollbackError::NamesGenerator { save: s, engine: g }) => {
                assert_eq!((s, g), (save, engine));
            }
            other => panic!("expected a refused rollback, got {other:?}"),
        }
        assert_eq!(e.fingerprint().expect("fingerprint"), fp, "a refused rollback changes nothing");
        assert_eq!(e.head(), head, "a refused rollback writes no row");
        let after = e.record().load_snapshot().expect("current snapshot").expect("written");
        assert!(after == current, "a refused rollback keeps the current snapshot");
    }

    /// Commits `old` as the current, kept snapshot of the world; returns its save point.
    fn commit_snapshot(e: &mut Engine<MemStore>, old: &serde_json::Value) -> EventSeq {
        let bytes = canon::to_canon_bytes(old).expect("canonical");
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .expect("the store takes any bytes")
            .seq
    }

    /// The world refuses the snapshot `old` of format `format` as a version mismatch that names both
    /// formats, as a save point to return to and as a save to open.
    fn assert_format_refused(mut e: Engine<MemStore>, old: &serde_json::Value, format: u32) {
        let formats = (
            format!("snapshot format {format}"),
            format!("snapshot format {SNAPSHOT_FORMAT}"),
        );
        let kept = commit_snapshot(&mut e, old);
        match e.rollback(kept) {
            Err(RollbackError::VersionMismatch { save, engine }) => assert_eq!((save, engine), formats),
            other => panic!("rollback to a format-{format} save point: {other:?}"),
        }
        match Engine::open(e.into_store(), None) {
            Err(LoadError::VersionMismatch { save, engine }) => assert_eq!((save, engine), formats),
            Err(other) => panic!("refused for another reason: {other:?}"),
            Ok(_) => panic!("a format-{format} save was opened"),
        }
    }

    /// A save of format 4 or older holds the humidity of its open scenes in percent. The field
    /// still decodes, so only the format number keeps it from being read as a share.
    #[test]
    fn a_save_with_humidity_in_percent_is_refused() {
        let e = bare(8, 4);
        let bytes = e.snapshot_bytes().expect("a fresh world serializes");
        let mut old: serde_json::Value = canon::from_json_bytes(&bytes).expect("snapshot json");
        old["format"] = 4.into();
        assert_format_refused(e, &old, 4);
    }

    /// A save of format 5 has no place graphs, and its open scenes know percepts without a distance
    /// and a place. It is refused as another format, not as a damaged snapshot.
    #[test]
    fn a_save_without_place_graphs_is_refused() {
        let e = bare(12, 4);
        let bytes = e.snapshot_bytes().expect("a fresh world serializes");
        let mut old: serde_json::Value = canon::from_json_bytes(&bytes).expect("snapshot json");
        old["format"] = 5.into();
        old.as_object_mut()
            .expect("a snapshot is an object")
            .remove("places")
            .expect("the graphs are saved");
        assert_format_refused(e, &old, 5);
    }

    /// The state layout of an older format may not decode as this build's `Snapshot`. That is
    /// still a version mismatch, not a damaged snapshot, on rollback as on open.
    #[test]
    fn an_older_snapshot_layout_is_a_version_mismatch() {
        let e = bare(9, 4);
        let bytes = e.snapshot_bytes().expect("a fresh world serializes");
        assert_eq!(Snapshot::decode(&bytes).err(), None, "this build's format decodes");
        let mut old: serde_json::Value = canon::from_json_bytes(&bytes).expect("snapshot json");
        old["format"] = 3.into();
        old.as_object_mut()
            .expect("a snapshot is an object")
            .remove("next_controller")
            .expect("a required field of this format");
        assert_format_refused(e, &old, 3);
        let no_format = Snapshot::decode(b"{}").err();
        assert!(matches!(no_format, Some(SnapshotError::Decode(_))), "{no_format:?}");
    }
}
