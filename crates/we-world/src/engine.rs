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
use std::sync::{Arc, OnceLock};
use we_contracts::control::Controller;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::ControllerId;
use we_core::canon::{self, Hash128, Versions};
use we_core::data::Embedded;
use we_core::event::{Event, Scope};
use we_core::id::{ActorId, EventSeq, PersonId, PlaceId, SceneId, SiteId, WorldSeed};
use we_core::record::{EventStore, Record, SnapshotWrite, StoreError};
use we_core::sched::Lod;
use we_core::time::{Epoch, Instant, Span, MINUTES_PER_YEAR, STD_DAY_MINUTES};
use we_links::{LinkError, LinkId, LinkRegistry, LinkWorldData, Point};
use we_sim::{SimEvent, WorldOracles, WorldState};

/// Snapshot format of this crate. 3: `LinkWorldData::last_daily` counts settlement local days
/// (w1 7.4), no longer standard 1440-minute days, so a format-2 save would never run the links
/// daily again and is refused. 4: the snapshot stores `NameService::generator_hash` (s05 8.10). 5: a
/// stored trace carries its exact key and the sense that finds it (`TraceRec.key`,
/// `TraceRec.channel`), the state holds `WorldState::entity_states` and `WorldState::attached`, and a
/// deferred residue effect keeps the class of its act (`ActsExt::router`) and the food state it was
/// planned from (`ActsExt::planned_from`). An older save with traces cannot be read, and one without
/// traces would replay its log under other effect rules. 6: the hazard state of an open scene carries
/// the offset of the site's ledger clock (`HazardScene.ledger_off_min`), its building, the homes of the
/// settlement (`homes`), its frights, the fear it raised and the burns it counted (`raised`, `burnt`); an
/// older scene has no offset and would read the ledger on the wrong clock. It no longer has the flag
/// `thunder`: the thunder sign is read from the hourly rows in `HazardScene.weather`. The place graphs in
/// use are saved while the state has moved on from them (`Snapshot.places`). The world state changed too,
/// with or without an open scene: `SiteState.hazard_site` carries the required `Site.t_cold_c`, so an
/// older save of a planet world that has had its first daily hazard pass does not parse; and a displaced
/// person carries the home place it lost (`we_sim::wide::Displaced.home`), which an older save does not
/// name. `LinkWorldData.hazards_applied` is gone: the people a scene settled an event for are kept only in
/// the `applied` of the site ledger.
/// 7: `SceneRun.busy` holds the verb only, and the checks and contests of acts roll under
/// `we_checks::resolve::act_key`, so the rows after an older snapshot would be replayed with other
/// dice.
/// 8 (DECISIONS.md 38): the body-environment state of a fighter in an open scene is `ActorSheet.body`,
/// no longer sheet conditions (`core_c`, `breath_held`, ...), `SceneActor.world_body` names the
/// fighters whose world body owns their breath in water, and the fight's morale save is keyed by its own
/// `("fear", moment, actor)` stream. An older save would parse, but lose that state and replay its fights
/// with other dice.
/// 9: the deferred effects of a going act name the doer of a wound next to the wounded body
/// (`ActEffect::Wound.by`), and the frame of the act keeps its unresolved names per role
/// (`ActFrame.unbound`).
/// 10 (DECISIONS.md 41): `SocietyScene::refusals` is keyed by (speaker, hearer, kind), the site and
/// the scene hold the land law of their state, `WorldState` has lost its own `format`, and a load
/// derives the society again from species profiles that carry their own grip and tech ceiling; the RNG
/// domains `society.civ.body`, `society.address` and `society.civ.space` of we-society are gone.
/// 11 (DECISIONS.md 42): the attack records of the fights are kept in `WorldState.attacks` and, until
/// the world takes them, in the open scene (`Scene.attacks`); an open scene also stores what a beast
/// hunts and can do (`CombatantInfo.hungry`, `eats`, `species_card`; `BeastInfo.prey`, `card`); a free
/// strike rolls under its own `free_strike` key and a bandage in a fight follows the body's aid rule. A
/// stored `Effect::Aid` has the degree of the check (`degree`) instead of `ok`, so an older one does not
/// parse. Any other format-10 save can, but it would start with an empty ledger although fights came
/// before it, and replay its fights with other dice.
/// 12 (DECISIONS.md 43 to 51): the state holds the land store (`ActsStore.family_state`), the snapshot
/// holds the fires and water that acts left (`ActsExt::elements`), and their earthworks and shelters are
/// in `LinkWorldData.features` with those of the scenes, a deferred element port call names its doer and
/// its place (`PortCall.actor`, `PortCall.place`), and a going act keeps whether its family judged it
/// alone (`Process.alone`). An older save with a deferred port call cannot be read, and
/// one without would replay its land and element acts under other effect rules.
/// 13 (DECISIONS.md 52): the layout is that of 12, but a load derives the society from the real
/// planet columns (deposits, rivers, lakes, plate boundaries, cell areas), which gives other sites,
/// maps, homes and polities than under format 12, `genesis_home` draws the occupations of the
/// known people under the new key `("job", pid)` of the RNG domain `society.home`, and relatives
/// live only in settlements that pass the livability test.
/// 14: `EnvPoint.humidity` of an open scene (`Scene.env`, `Scene.outside`) is a share 0..1; format 13 and
/// older stored percent, and the scene would read 60 % as the share 60.0 until the next world minute.
/// 15 (DECISIONS.md 60): `Snapshot.roster`, the generation of residents that fills the home settlement
/// (`genesis::RosterEpoch`): after a far skip it cannot be derived from the seed.
/// 16 (DECISIONS.md 61, 63): a place of a saved graph has a stable `key`, an optional `name` and a typed
/// `address`, and the percepts of an open scene carry `dist_m` and `place`. The hazard step reads all
/// places of the graph in use and meets people where they stand, so the log after an older snapshot would
/// also be replayed under other rules.
/// 17 (DECISIONS.md 67): a site remembers since when and why the facts of its country are missing
/// (`SiteState.polity_lost`), `polity_now.guard` holds the guards of the settlement itself, and whoever has
/// a job at the workplace of another occupation works there, so the log after an older snapshot would be
/// replayed under other rules. DECISIONS.md 69: an open scene keeps who left it in flight
/// (`SocietyScene.left_fled`) and no draw times of its own (`LinkConfig.draw_s` is gone), and a hazard
/// wound has one id in the scene and in the body. DECISIONS.md 66: a person keeps since when it decides for
/// itself (`PlanExt.acts_from`), the record of a captive when his custody ended (`Captive.until`), and the
/// population anchor of a site is the count of its year.
/// DECISIONS.md 65: the whereabouts registry keeps the movements since the last hazard pass
/// (`WhereaboutsRegistry.trail`), a tracked wildfire knows whether it was seen from the town
/// (`Wildfire.seen`), and hazards meet people where they were at the hour of the event.
///
/// `Snapshot::decode` refuses every other number, so it must rise with every change of the snapshot
/// layout or its meaning, and with every change of an RNG domain name or draw key layout outside
/// we-core (ARCHITECTURE.md 10.2). This is the only number of the snapshot: it also covers the
/// embedded `WorldState` and `LinkWorldData` with the tables of the lower crates in them.
///
/// The number is all that tells two layouts apart at a load, so one number never stands for two
/// layouts: a merge that brings in another layout takes the next free number and says here what
/// changed, also when both sides carry the same number and git reports no conflict (DECISIONS 29).
pub const SNAPSHOT_FORMAT: u32 = 17;

/// \[NEW\] (DECISIONS 66) The longest span of one `advance` or `run_until_decision`, in standard years. A long skip
/// keeps the rows of every site and every year in memory until its commit, so its length is bounded; a
/// longer time takes several runs, each committed.
pub const MAX_RUN_YEARS: i64 = 10_000;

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
    /// Scenes a link error stopped since the previous report (w2 3.1), in order, without those
    /// `Engine::take_failures` handed out in between; each also has a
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
    /// `SNAPSHOT_FORMAT` of the build that wrote it; `Snapshot::decode` refuses any other
    /// number, also when the other fields no longer decode.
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
    /// Which generation of residents the roster of the home settlement is (the roster itself is derived).
    pub roster: genesis::RosterEpoch,
    /// The world state (the whereabouts registry included, with the movements since the last hazard pass).
    pub state: WorldState,
    pub link: LinkWorldData,
    pub scenes: Vec<SceneRun>,
    pub sessions: Vec<Session>,
    pub watch: Vec<SiteId>,
    pub next_controller: u64,
    pub reported_dead: Vec<ControllerId>,
    pub ended: bool,
    /// World-side state of the act families (absent while empty).
    #[serde(default)]
    pub acts_ext: crate::dispatch::ActsExt,
    /// The place graphs in use, when they are not those of the state: they are rebuilt once per
    /// standard day (`Engine::refresh_places`), so a home lost, a birth or a death since then is
    /// not in them yet. Absent = the graphs of the state.
    #[serde(default)]
    pub places: Option<BTreeMap<SiteId, SiteGraph>>,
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
    roster: genesis::RosterEpoch,
    state: &'a WorldState,
    link: &'a LinkWorldData,
    scenes: Vec<&'a SceneRun>,
    sessions: Vec<&'a Session>,
    watch: Vec<SiteId>,
    next_controller: u64,
    reported_dead: Vec<ControllerId>,
    ended: bool,
    #[serde(skip_serializing_if = "acts_ext_idle")]
    acts_ext: &'a crate::dispatch::ActsExt,
    #[serde(skip_serializing_if = "Option::is_none")]
    places: Option<&'a BTreeMap<SiteId, SiteGraph>>,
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
    /// Derived: the place graph of every site with materialised people, as of the last
    /// `refresh_places` (saved only while the state has moved on: `Snapshot.places`).
    pub(crate) graphs: BTreeMap<SiteId, SiteGraph>,
    /// The statistical resident roster of the home settlement (owner decision 10): derived from the seed,
    /// the spec and its epoch, and the snapshot keeps the epoch.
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
    /// Scene failures not yet handed out by `take_failures` or a `StepReport` (never serialized).
    pub(crate) failures: Vec<SceneFailure>,
    /// The last journal commit failed (its text): pending rows are not durable and inputs are
    /// refused until a commit succeeds (requests/_external-review.md B3). Never serialized.
    pub(crate) degraded: Option<String>,
    /// Family state the contract records cannot carry: food states of items and the deferred
    /// family effects (`dispatch::ActsExt`; saved in the snapshot).
    pub(crate) acts_ext: crate::dispatch::ActsExt,
    /// The things moved by the effects applied since the running `Engine::moves_of` began (scene.rs;
    /// None: none is running). Never serialized.
    pub(crate) moves_seen: Option<BTreeSet<we_core::id::ItemId>>,
}

/// The named files of `crates/` as embedded tables.
macro_rules! embedded_tables {
    ($($path:literal),* $(,)?) => {
        &[$(Embedded { name: $path, text: include_str!(concat!("../../", $path)) }),*]
    };
}

/// Every data file the crates embed (ARCHITECTURE.md 10.1, "structured small tables"). Not here: the
/// O*NET pack of we-acts-material (`data/onet`), which the engine does not load (DECISIONS.md 12),
/// and test fixtures. The test `the_data_stamp_covers_every_data_file` finds a missing file.
const EMBEDDED_DATA: &[Embedded] = embedded_tables![
    "we-acts-material/data/body_care_beast.json",
    "we-acts-material/data/body_care_care.json",
    "we-acts-material/data/body_care_home.json",
    "we-acts-material/data/body_care_self.json",
    "we-acts-material/data/body_care_traces.json",
    "we-acts-material/data/body_care_treat.json",
    "we-acts-material/data/craft_actions.json",
    "we-acts-material/data/craft_materials.json",
    "we-acts-material/data/craft_recipes.json",
    "we-acts-material/data/craft_things.json",
    "we-acts-material/data/elements_classes.json",
    "we-acts-material/data/elements_world.json",
    "we-acts-material/data/food_classes.json",
    "we-acts-material/data/food_foods.json",
    "we-acts-material/data/food_spoil.json",
    "we-acts-material/data/food_tools.json",
    "we-acts-material/data/land_beasts.json",
    "we-acts-material/data/land_classes.json",
    "we-acts-material/data/land_crops.json",
    "we-acts-material/data/land_forage.json",
    "we-acts-material/data/land_tools.json",
    "we-acts-material/data/land_traces.json",
    "we-acts-material/data/trades_atus05.tsv",
    "we-acts-material/data/trades_classes.json",
    "we-acts-material/data/trades_gwa.tsv",
    "we-acts-material/data/trades_traces.json",
    "we-acts-material/data/trades_world.json",
    "we-acts-social/data/paf_classes.json",
    "we-acts-social/data/paf_customs.json",
    "we-acts-social/data/paf_society.json",
    "we-acts-social/data/paf_traces.json",
    "we-acts/data/classes.tsv",
    "we-acts/data/primitives.tsv",
    "we-acts/data/props.tsv",
    "we-acts/data/rules.tsv",
    "we-environ/data/materials.json",
    "we-environ/data/service_life.json",
    "we-environ/data/trees.json",
    "we-names/data/meanings.tsv",
    "we-planet/data/biomes.json",
    "we-planet/data/resources.json",
    "we-society/data/households/modern.json",
    "we-society/data/households/premodern.json",
];

/// The embedded-data stamp of this build (`Versions::data`, ARCHITECTURE.md 10.1): the hash of the
/// text of every embedded data file, so any edit of one makes older saves another build's. Tables
/// written as Rust constants are code, not data files: this hash does not see them.
fn data_hash() -> Hash128 {
    static HASH: OnceLock<Hash128> = OnceLock::new();
    *HASH.get_or_init(|| hash_tables(EMBEDDED_DATA))
}

fn hash_tables(tables: &[Embedded]) -> Hash128 {
    we_core::data::data_hash(&tables.iter().collect::<Vec<_>>())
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
            record.stamp(versions())?;
        }
        let derived = genesis::derive(seed, spec, &cfg)?;
        let (or, gaps) = genesis::oracles(seed, spec, &cfg, &derived, Epoch::new(derived.start()));
        let (st, sim_events, info) = genesis::populate(seed, spec, &cfg, &derived, &or)?;
        let roster = genesis::roster(seed, spec, &cfg, &derived, genesis::first_epoch(&derived, &st))?;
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
            moves_seen: None,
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
            roster: self.roster.epoch,
            state: &self.st,
            link: &self.link,
            scenes: self.scenes.values().collect(),
            sessions: self.sessions.values().collect(),
            watch: self.watch.iter().copied().collect(),
            next_controller: self.next_controller,
            reported_dead: self.reported_dead.iter().copied().collect(),
            ended: self.ended,
            acts_ext: &self.acts_ext,
            places: (self.graphs != self.graphs_of_state()).then_some(&self.graphs),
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

    /// Appends world-state events. A replay appends none, but it still notes the things they moved, so
    /// that it brings the open scenes in step the same way.
    pub(crate) fn log_sim(&mut self, evs: Vec<SimEvent>) {
        self.note_moves(&evs);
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

    /// Logs the gaps the links noted in a scene (`Scene.diag`) since the last call: `logged` counts
    /// the rows already taken over. It is only a scan cursor and is not saved: `WorldState.gaps`
    /// (through `WorldState::report_gap`) keeps each gap to one row of the log. The subject leads with the link
    /// that noted the gap (w2 3.1: `scene_end: <link>: <msg>`), so equal texts of two links stay two
    /// gaps, each with its source.
    pub(crate) fn log_link_gaps(&mut self, s: &we_links::Scene, logged: &mut usize) {
        let evs: Vec<SimEvent> = s
            .diag
            .iter()
            .skip(*logged)
            .filter_map(|d| {
                let about = format!("{:?}: {}", d.link, d.subject);
                self.st
                    .report_gap(we_core::gap::Gap::owned(d.code.clone()).about(about))
            })
            .collect();
        *logged = s.diag.len();
        self.log_sim(evs);
    }

    /// Records gaps in the world, each once, and logs the new ones.
    pub(crate) fn report_gaps(&mut self, gaps: impl IntoIterator<Item = we_core::gap::Gap>) {
        let evs: Vec<SimEvent> = gaps.into_iter().filter_map(|g| self.st.report_gap(g)).collect();
        self.log_sim(evs);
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

    /// The place graphs of the sites with materialised people, as the state has them now.
    fn graphs_of_state(&self) -> BTreeMap<SiteId, SiteGraph> {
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
        graphs
    }

    /// Takes `graphs` into use, also as the road oracle (requests/we-sim.md item 28).
    fn use_graphs(&mut self, graphs: BTreeMap<SiteId, SiteGraph>) {
        let roads = we_sim::oracles::GraphRoads {
            graphs: graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect(),
            opts: Default::default(),
        };
        self.or.roads = Some(Arc::new(roads));
        self.graphs = graphs;
    }

    /// Rebuilds the place graphs from the state, takes them into use and puts people without a
    /// place at their home. Who has another home in the new graph is registered there and does not
    /// move (DECISIONS 65). This changes where people are, so it runs at fixed instants and inputs
    /// only, never at a load (`load_snapshot`).
    pub(crate) fn refresh_places(&mut self) {
        let graphs = self.graphs_of_state();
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
            let Some(g) = self.st.people.get(pid).and_then(|p| graphs.get(&p.core.site)) else {
                continue;
            };
            // The home of the graph used until now: `ext.home` names a later one after two losses.
            let registered = self
                .graphs
                .get(&g.graph.settlement)
                .and_then(|old| old.home_of.get(&pid))
                .copied();
            // Another home in the new graph is no movement, so this comes before `put`.
            we_sim::hazards::register_home(&mut self.st, pid, registered, home, |h| {
                g.place(h).is_some()
            });
            let here = self.st.whereabouts.place_of(ActorId::Person(pid));
            if !here.is_some_and(|h| g.place(h).is_some()) {
                put(&mut self.st, ActorId::Person(pid), at);
            }
            if let Some(job) = self.st.people.get_mut(pid).and_then(|p| p.econ.job.as_mut()) {
                if job.place.is_none() {
                    job.place = g.work_of.get(&pid).copied();
                }
            }
        }
        self.use_graphs(graphs);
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

    /// Re-evaluates the tier of every site (`retier`) and materialises the residents near the observers.
    pub(crate) fn reassign_lod(&mut self) {
        self.retier();
        self.materialise_near_observed();
    }

    /// Focus sites are Active, the others Background. Statistical sites stay Statistical until they enter
    /// the focus (ARCHITECTURE.md 7.3). What such a site missed, the local hazards of its yearly steps
    /// (`hazards_to_cursor`) and the days since the last of them, is settled at once, by the people who
    /// lived it: whoever is materialised after this did not.
    pub(crate) fn retier(&mut self) {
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
        let back: Vec<SiteId> = plan
            .iter()
            .map(|(site, _)| *site)
            .filter(|site| self.st.sites.get(*site).is_some_and(|s| s.lod == Lod::Statistical))
            .collect();
        for (site, lod) in plan {
            self.set_lod(site, lod);
        }
        if !back.is_empty() {
            self.refresh_places();
            let before = self.links_day();
            let mut past = self.hazards_to_cursor(&back);
            past.extend(we_sim::daily::settle_missed(&mut self.st, &self.or));
            past.sort_by_key(|(t, _)| *t);
            self.log_sim_at(past);
            self.clock_moved(before);
        }
    }

    /// \[NEW\] (DECISIONS 60) Brings the local hazards of `sites` up to their cursors (`daily_done`). The
    /// yearly step of a Statistical site moves the cursor and not the hazard ledger, and the next daily
    /// pass applies every day the ledger is behind to whoever lives there by then. A skip that ends
    /// before the next local midnight leaves no missed day to do that in time. A ledger that was never
    /// stepped starts with the day of its first pass and has nothing to catch up.
    fn hazards_to_cursor(&mut self, sites: &[SiteId]) -> Vec<(Instant, SimEvent)> {
        let mut out = Vec::new();
        for site in sites {
            let Some(s) = self.st.sites.get(*site) else {
                continue;
            };
            let at = s.daily_done;
            // the local day that ended at the cursor
            let day = we_core::time::LocalDay(s.clock(self.st.epoch).local(at).day.0 - 1);
            if s.hazards.state.day.is_some_and(|last| last < day.0) {
                let ev = we_sim::hazards::local_day(&mut self.st, &self.or, *site, day, at);
                out.extend(ev.into_iter().map(|e| (at, e)));
            }
        }
        out
    }

    /// \[NEW\] (goldens:G6, DECISIONS 60) The return from a far skip: a new generation of residents fills the
    /// home settlement around those who still live there. The deaths of the skip must be settled.
    fn next_generation(&mut self) {
        let epoch = genesis::next_epoch(self.roster.epoch, &self.st, self.roster.site, self.st.now);
        let planned = genesis::roster(self.seed, &self.spec, &self.cfg, &self.derived, epoch);
        self.take_generation(epoch.generation, planned);
    }

    /// Takes a planned generation into use. One that cannot be planned is a gap in the log: the roster
    /// stays that of the generation before, of which only those are still materialised whose life span has
    /// not ended, so nobody dead comes back and the settlement may stay empty.
    fn take_generation(&mut self, generation: u32, planned: Result<genesis::Roster, GenesisError>) {
        match planned {
            Ok(roster) => self.roster = roster,
            Err(e) => self.gap("world.residents.generation", format!("generation {generation}: {e}")),
        }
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
                    anchors.insert(self.roster.position(&p.core.natural));
                }
            }
        }
        let now = self.st.now;
        let mut events = Vec::new();
        let mut new = BTreeSet::new();
        for i in self.roster.near(&anchors) {
            match genesis::materialise_household(&mut self.st, &self.or, &self.roster, i, now, &mut events) {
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
            // The residents it brought in may stand beside a controller who is asked next.
            self.bodies_to_clock();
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

    /// Defers every waiting external controller, in id order; the number deferred. The world
    /// settles after each, as the replay of each `Deferred` row does: the moments of two scenes
    /// due at one instant are resolved in the same order in both.
    fn defer_waiting(&mut self) -> Result<u64, EngineError> {
        let mut n = 0;
        for c in self.waiting() {
            // A moment resolved for an earlier one can have taken this decision away.
            if !self.sessions.get(&c).is_some_and(|s| self.needs_decision(s)) {
                continue;
            }
            self.defer_inner(c);
            self.settle()?;
            n += 1;
        }
        Ok(n)
    }

    /// The loop behind `advance`, `run_until_decision` and `step`. Refused while the engine is
    /// degraded, and with `EngineError::SpanTooLong` for more than `MAX_RUN_YEARS` at once, before anything
    /// is changed; a failed commit at its end is `EngineError::Commit` (the world moved in memory,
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
        let minutes = target.since(start).as_minutes_floor();
        if many && !self.replaying && minutes > MAX_RUN_YEARS * MINUTES_PER_YEAR {
            return Err(EngineError::SpanTooLong { max_years: MAX_RUN_YEARS });
        }
        let mut deferred = 0u64;
        // Whether the run changed the world without moving the clock (see `Advanced` below).
        let mut changed = false;
        if defer {
            changed |= self.settle()?;
            deferred += self.defer_waiting()?;
        }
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
            failed: self.take_failures(),
        })
    }

    /// The scene failures nobody was told of yet, each handed out once. A `StepReport` takes them
    /// itself; `defer`, `wait` and `submit` can stop a scene too and return no report, so their
    /// caller asks here (or finds them in the next report).
    pub fn take_failures(&mut self) -> Vec<SceneFailure> {
        std::mem::take(&mut self.failures)
    }

    /// The next fixed instant after now, not beyond `target`.
    fn next_instant(&self, target: Instant) -> Instant {
        let now = self.st.now;
        let grid = if self.cfg.auto_scenes || self.cfg.scene.day_scenes {
            60
        } else {
            STD_DAY_MINUTES
        };
        let mut next = target.min(next_on_grid(now, grid));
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
        self.clock_moved(before);
    }

    /// The facade work owed whenever the world layer has moved the clock: the deferred family effects
    /// whose time has come (the passive phase of an act) and the links daily of the local days begun
    /// since `before`, the `links_day` of the moment before the move.
    fn clock_moved(&mut self, before: Option<we_core::time::LocalDay>) {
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
            let day = m.div_euclid(STD_DAY_MINUTES);
            self.acts_day(at, day, day - 1);
            self.reassign_lod();
            self.refresh_places();
        }
        if self.cfg.auto_scenes && m.rem_euclid(60) == 0 {
            self.auto_scenes();
        }
        if self.cfg.scene.day_scenes && m.rem_euclid(60) == 0 {
            self.day_scenes();
        }
    }

    /// A long skip (ARCHITECTURE.md 7.2): scenes close, every site is demoted for the skip and
    /// the focus is promoted again at the end; detail inside the skip is folded. The day upkeep of the
    /// acts store is brought up to the last midnight of the skip, once, at its end (DECISIONS 49).
    ///
    /// Folded days and the days after them run hazards and the economy, which read the homes of the
    /// place graphs (`ext.home`: who a hazard finds in which building, who shares a purse). So the
    /// graphs are brought up to date at the start of the skip, right after its fold (no standard
    /// midnight in general), at every later standard midnight, as in the master loop, and at the end of
    /// the skip: who lost a home before or in the skip is judged at the new one from the next of these
    /// on (DECISIONS 29). Inside the fold they stay as they are; its hazards find a home taken since by
    /// themselves (`we_sim::hazards`). The fold comes first and by itself, because its end depends on
    /// the end of the skip and not on that of a slice. It moves the clock, with `max_catchup_days` 0 up
    /// to the target itself, so the facade work it owes is done at its end (`clock_moved`) and does not
    /// wait for a slice that may not come. A far skip has no daily pipeline: every site is Statistical and
    /// settles its timeline years (`we_sim::daily`: polity, cataclysms, population). It runs in one piece
    /// and refreshes the graphs only at its end. There the sites in focus settle the local
    /// hazards of the last days of these years and what is left of their last year as missed days
    /// (`retier`), and then a new generation of residents fills the places of the dead
    /// (`next_generation`); a site out of focus stays Statistical.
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
        if far {
            self.advance_world(target);
            if !self.ended {
                self.retier();
                self.next_generation();
            }
        } else {
            self.refresh_places();
            let before = self.links_day();
            let folded = we_sim::daily::fold_timed(&mut self.st, &self.or, target);
            self.log_sim_at(folded);
            if self.st.now > from {
                self.clock_moved(before);
            }
            while !self.ended && self.st.now < target {
                self.refresh_places();
                self.advance_world(target.min(next_on_grid(self.st.now, STD_DAY_MINUTES)));
            }
        }
        // The day boundary of the acts store, as `grid_hooks` runs it at every midnight. Here it runs once, for
        // the last midnight passed: the families catch up the days before it, so what is done after the
        // skip finds the plots, fires and traces of its own day. The acts in the log were done before the
        // skip, on the day it began.
        let day = self.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
        let began = from.minute().0.div_euclid(STD_DAY_MINUTES);
        if day > began {
            self.acts_day(Instant::at_minute(day * STD_DAY_MINUTES), day, began);
        }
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

    /// Loads a decoded snapshot (`Snapshot::decode` checks its format) into this engine
    /// (state, sessions, scenes); in-process controllers are lost. The place graphs are those the saved
    /// world was using, and nobody is moved: a refresh here would come earlier than in the world that ran
    /// on, and change its state and decisions.
    pub(crate) fn load_snapshot(&mut self, snap: Snapshot) -> Result<(), String> {
        if snap.seed != self.seed || snap.spec != self.spec {
            return Err("snapshot of another world".to_string());
        }
        if snap.roster != self.roster.epoch {
            self.roster = genesis::roster(self.seed, &self.spec, &self.cfg, &self.derived, snap.roster)
                .map_err(|e| e.to_string())?;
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
        let graphs = snap.places.unwrap_or_else(|| self.graphs_of_state());
        self.use_graphs(graphs);
        Ok(())
    }
}

/// The first instant after `now` on the grid of every `grid` standard minutes.
fn next_on_grid(now: Instant, grid: i64) -> Instant {
    let m = now.minute().0;
    Instant::at_minute(m.div_euclid(grid).saturating_add(1).saturating_mul(grid))
}

/// Moves an actor to a place at once, now (the registry's `place` is for first placement only).
pub(crate) fn put(st: &mut WorldState, a: ActorId, to: PlaceId) -> bool {
    st.whereabouts.relocate(a, to, None, st.now);
    st.whereabouts.place_of(a) == Some(to)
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
            | WorldEvent::MomentReady { scene, .. }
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
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::record::MemStore;
    use we_hazards::local as hz;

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

    /// DECISIONS 63: the hazard day reads the place graph of the last hand-over, so the graph is part
    /// of a save. Somebody who lives alone dies before a save point: the world that runs on and the one
    /// that returns to the save point must flood the same places. So for the next day, when his house still
    /// stands in the graph and is flooded too, and for the last day of a long skip, which starts with new
    /// graphs without it.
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
        assert!(!ran_on.0.is_empty(), "{days} days: the flood came");
        assert_eq!(ran_on.0.contains(&house), days == 1, "{days} days: the empty house is flooded: {:?}", ran_on.0);
        e.rollback(sp).expect("rollback");
        assert_eq!(e.graphs, graphs, "the graphs of the save point are back");
        assert_eq!(e.or.place_graph(home_site), Some(&graphs[&home_site].graph));
        assert_eq!(run(&mut e), ran_on, "{days} days");
    }

    /// DECISIONS 63: nobody is stepped during a long skip, so who was on the street when it began meets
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

    /// DECISIONS 63: a far skip makes the home site Statistical, and its last days are settled only when it is
    /// Active again. Nobody lived them, so a storm of those days spares who was on the street when the skip
    /// began, though the whereabouts registry still has him there.
    #[test]
    fn a_storm_of_a_far_skip_spares_who_is_on_the_street_when_it_is_caught_up() {
        let days = EngineConfig::bare().far_threshold_years * MINUTES_PER_YEAR / STD_DAY_MINUTES + 2;
        let trees = hz::HazardKind::Storm { gust_ms: 20.0, level: 0, trees: 1.0, cover: 1.0 };
        let mut e = with_hazard(54, days - 3, trees);
        // The storm is inside the days that are run one by one.
        e.or.cfg.max_catchup_days = 5;
        let site = e.info.home_site;
        let street = e.graphs[&site].street;
        for pid in e.st.residents(site) {
            put(&mut e.st, ActorId::Person(pid), street);
        }
        let target = e.st.now.saturating_add(Span::minutes(days * STD_DAY_MINUTES));
        e.long_skip(target).expect("skip");
        // `events_of` reads committed rows only.
        e.commit(false, false).expect("commit");
        let skipped = e.god().events_of::<WorldEvent>().expect("events");
        assert!(skipped.iter().any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
        assert_eq!(e.st.sites.get(site).expect("home site").lod, Lod::Active);
        let met = e.st.sites.get(site).expect("home site").hazards.applied.get(EVENT).cloned().unwrap_or_default();
        assert!(!met.is_empty(), "the storm came");
        for who in met {
            assert_eq!(e.st.whereabouts.place_of(ActorId::Person(who)), Some(street));
            let p = e.st.people.get(who).expect("met the storm");
            assert!(p.core.alive);
            assert!(p.body.as_ref().expect("body").wounds.is_empty(), "a tree fell on him");
        }
    }

    fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
        let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        s.persons = persons;
        Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis")
    }

    /// A sown field after one long skip is the field after the same days in short steps, already when the
    /// skip ends (in the middle of a day), and the next midnight ticks one day in both worlds.
    #[test]
    fn a_long_skip_ticks_the_land_store_like_the_same_days_in_steps() {
        use we_acts_material::land::{LandStore, Plot};
        use we_contracts::actions::TargetRef;
        use we_contracts::simple::SimpleValue;
        let family = we_acts::FamilyId::new(we_acts_material::common::LAND).unwrap();
        let day = |e: &Engine<MemStore>| e.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
        let land = |e: &Engine<MemStore>| -> LandStore {
            serde_json::from_value(e.st.acts.family_state[&family].get().clone()).unwrap()
        };
        // At noon the field is sown; the act that did it dated the store.
        let sown = Plot { tilled: 1.0, crop: Some("wheat".into()), sown: 1.0, ..Plot::default() };
        let world = || {
            let mut e = bare(88, 4);
            let to_noon = (STD_DAY_MINUTES / 2 - e.st.now.minute().0).rem_euclid(STD_DAY_MINUTES);
            e.advance(Span::minutes(to_noon)).unwrap();
            let field = TargetRef::Place(e.graphs[&e.info.home_site].keys["field"]);
            let mut store = LandStore { last_day: Some(day(&e)), ..LandStore::default() };
            store.plots.insert(field.clone(), sown.clone());
            e.st.acts.family_state.insert(family.clone(), SimpleValue::of(&store).unwrap());
            (e, field)
        };
        let ((mut skipped, field), (mut stepped, _)) = (world(), world());
        let start = day(&skipped);
        assert!((20..40).contains(&skipped.cfg.skip_threshold_days));
        skipped.advance(Span::std_days(40)).unwrap();
        for _ in 0..2 {
            stepped.advance(Span::std_days(20)).unwrap();
        }
        for days in [40, 41] {
            let (a, b) = (land(&skipped), land(&stepped));
            assert_eq!(b.last_day, Some(start + days));
            assert_ne!(b.plots[&field], sown, "the field changed over the days");
            assert_eq!(a, b, "{days} days after the sowing");
            for e in [&mut skipped, &mut stepped] {
                e.advance(Span::std_days(1)).unwrap();
            }
        }
    }

    /// A save of another format is refused by its format, also when an open scene of it lacks a field
    /// this format requires (an older scene has no `ledger_off_min`).
    #[test]
    fn a_snapshot_of_another_format_is_refused_by_its_format() {
        let e = bare(7, 4);
        let bytes = e.snapshot_bytes().expect("snapshot");
        assert!(Snapshot::decode(&bytes).is_ok());
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        old["scenes"] = serde_json::json!([{ "id": 1 }]);
        let unreadable = serde_json::to_vec(&old).expect("bytes");
        let err = Snapshot::decode(&unreadable).err().expect("a scene without its fields");
        assert!(matches!(err, SnapshotError::Decode(_)), "{err:?}");
        old["format"] = serde_json::json!(3);
        let old = serde_json::to_vec(&old).expect("bytes");
        assert_eq!(Snapshot::decode(&old).err(), Some(SnapshotError::Format(3)));
    }

    /// The manifest versions of a save do not name the snapshot format, so an older snapshot is found
    /// only when it is read: still a version mismatch, not a corrupt save.
    #[test]
    fn a_save_of_another_snapshot_format_is_a_version_mismatch() {
        let mut e = bare(7, 4);
        let bytes = e.snapshot_bytes().expect("snapshot");
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        old["format"] = serde_json::json!(3);
        let bytes = serde_json::to_vec(&old).expect("bytes");
        // A healthy store: the snapshot matches its mark.
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .expect("commit");
        match Engine::open(e.into_store(), None).map(|_| ()) {
            Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 3");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }

    /// A home lost at the site's local midnight stays in the place graphs until the next standard
    /// midnight, and who flees reads them. A save in between keeps them: the reopened and the rolled
    /// back world hold the same state, and the reopened one runs on as the one that never stopped.
    #[test]
    fn a_reopened_world_keeps_the_places_of_a_home_just_lost() {
        use we_core::time::LocalDay;
        let mut e = bare(74, 5);
        assert!(e.graphs == e.graphs_of_state(), "fresh after genesis");
        let site = e.info.home_site;
        let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
        let ended = clock.local(e.st.now).day;
        let midnight = clock.day_start(LocalDay(ended.0 + 1));
        e.advance(midnight.since(e.st.now)).expect("advance");
        assert_eq!(e.st.now, midnight);
        let into_day = midnight.minute().0.rem_euclid(STD_DAY_MINUTES);
        let left = STD_DAY_MINUTES - into_day;
        assert!(into_day != 0 && left < 60, "the site lies east of longitude 0: {into_day}");

        // Every house burns in the daily pass of the day that ended, and the survivors panic.
        let ev = we_sim::wide::house_fires(&mut e.st, &e.or, site, ended, midnight, 1.0);
        e.log_sim(ev);
        let now = midnight.minute().0;
        let alive: Vec<PersonId> =
            e.st.people
                .iter()
                .filter(|(_, p)| p.core.alive)
                .map(|(id, _)| id)
                .collect();
        for pid in &alive {
            let p = e.st.people.get_mut(*pid).expect("alive");
            p.mind.fear = we_mind::mind::morale::FearAnchor { m: now, v: 90.0 };
            let old = std::mem::replace(&mut p.plan.busy_until, now);
            e.st.schedule_wake(*pid, Some(old));
        }
        assert!(e.graphs != e.graphs_of_state(), "the burnt homes are still in the graphs");
        let targets = |e: &Engine<MemStore>| -> Vec<Option<PlaceId>> {
            alive
                .iter()
                .map(|p| we_sim::action::flee_target(&e.st, &e.or, *p, e.st.now))
                .collect()
        };
        let sims = |e: &Engine<MemStore>| e.god().events_of::<SimEvent>().expect("events");
        let (saved, run_to) = (e.fingerprint().expect("fingerprint"), targets(&e));
        assert!(run_to.iter().any(Option::is_some), "somebody has to get out");

        let sp = e.save_point().expect("save point");
        let mut again = Engine::open(e.record.store().clone(), None).expect("open");
        assert_eq!(again.fingerprint().expect("fingerprint"), saved);
        assert_eq!(again.graphs, e.graphs);
        assert_eq!(targets(&again), run_to);

        // The next hour, over the standard midnight that brings the graphs up to date.
        let before = sims(&e).len();
        e.advance(Span::minutes(60)).expect("advance");
        again.advance(Span::minutes(60)).expect("advance");
        assert_eq!(sims(&again), sims(&e));
        assert_eq!(again.fingerprint().expect("fingerprint"), e.fingerprint().expect("fingerprint"));
        let fled = sims(&e)[before..]
            .iter()
            .any(|ev| matches!(ev, SimEvent::Action { verb, done: true, .. } if verb.as_str() == we_sim::action::FLEE));
        assert!(fled, "nobody ran out of the burnt houses");

        e.rollback(sp).expect("rollback");
        assert_eq!(e.fingerprint().expect("fingerprint"), saved);
        assert_eq!(targets(&e), run_to);
    }

    /// Mild days without any storm: the hazard stepper brings no event of its own.
    struct CalmDays;

    impl we_sim::oracles::WeatherOracle for CalmDays {
        fn at(&self, _: f64, _: f64, _: Instant) -> Option<we_sim::WeatherSample> {
            EngineConfig::bare().bare_weather
        }
        fn hazard_hours(
            &self,
            _: f64,
            _: f64,
            _: Instant,
            hours: u32,
        ) -> Option<Vec<we_hazards::local::HazardHour>> {
            let hour = we_hazards::local::HazardHour::calm(15.0, 60.0);
            Some(vec![hour; hours as usize])
        }
        fn month_climate(
            &self,
            _: f64,
            _: f64,
            _: Instant,
        ) -> Option<we_hazards::local::MonthClimate> {
            Some(we_hazards::local::MonthClimate::default())
        }
    }

    /// Calm weather at the home site, and on each of the local days `after` days from today a quake
    /// that brings down every house. Returns today.
    fn quakes(e: &mut Engine<MemStore>, after: &[i64]) -> i64 {
        use we_contracts::genesis::TechTier;
        use we_hazards::local::{HazardEvent, HazardKind, Site};
        e.or.weather = Some(Arc::new(CalmDays));
        let (now, epoch) = (e.st.now, e.st.epoch);
        let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
        s.hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
        // Timber houses: the collapse share of the event is that of each of them.
        s.tech = TechTier::Medieval;
        let today = s.clock(epoch).local(now).day.0;
        for day in after.iter().map(|d| today + d) {
            s.hazards.events.push(HazardEvent {
                id: format!("quake.d{day}.test"),
                day,
                minute: 600,
                dur_min: 1,
                near: true,
                start: day * i64::from(s.day_min) + 600,
                data: HazardKind::Quake {
                    mw: 6.5,
                    dist_km: 10.0,
                    mmi: 7.0,
                    collapse: 1.0,
                    main: true,
                    level: 2,
                },
            });
        }
        today
    }

    /// Two quakes inside one long skip bring down every house. Who was rehomed after the first one
    /// is judged at the new home by the second and loses that too, as in a world that runs day by
    /// day (DECISIONS 29). `we_sim::hazards::home_on` finds that home also without rebuilt place
    /// graphs; that the graphs follow the homes in the skip is what the next test shows.
    #[test]
    fn who_was_rehomed_in_a_long_skip_can_lose_the_next_home_in_it() {
        let mut e = bare(74, 8);
        let site = e.info.home_site;
        let people: Vec<PersonId> = e.st.residents(site);
        let first: BTreeSet<PlaceId> = people
            .iter()
            .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
            .collect();
        assert!(!first.is_empty(), "everybody starts in a home of the graph");
        quakes(&mut e, &[5, 25]);
        e.advance(Span::std_days(45)).expect("advance");

        let skips = e.god().events_of::<WorldEvent>().expect("events");
        assert!(
            skips.iter().any(|w| matches!(w, WorldEvent::LongSkip { far: false, .. })),
            "the span runs as one long skip"
        );
        let evs = e.god().events_of::<SimEvent>().expect("events");
        let mut survivors = 0;
        for pid in people {
            let p = e.st.people.get(pid).expect("known");
            if !p.core.alive {
                continue;
            }
            survivors += 1;
            let lost = evs
                .iter()
                .filter(|ev| matches!(ev, SimEvent::Displaced { who, cause } if *who == pid && cause == "quake"))
                .count();
            assert_eq!(lost, 2, "{pid:?} loses the first home and the next one");
            let last = p.ext.displaced.as_ref().and_then(|d| d.home).expect("a lost home");
            assert!(!first.contains(&last), "{pid:?}: the second quake found the ruin");
        }
        assert!(survivors > 0, "somebody lives through both quakes");
    }

    /// A panic of the last night of a long skip is no reason to flee in the hours before it: the
    /// personal clocks go along with the skip (`we_sim::daily::advance_timed`), so nobody acts them
    /// out again. A near skip settles that night on the way, a far one at its end, as a missed day.
    #[test]
    fn a_panic_inside_a_long_skip_is_not_fled_from_in_the_hours_before_it() {
        for (days, far) in [(45, false), (2200, true)] {
            let mut afraid = 0;
            for seed in 74..80 {
                let case = format!("seed {seed}, {days} days");
                let mut e = bare(seed, 8);
                let site = e.info.home_site;
                let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
                let end = e.st.now.saturating_add(Span::std_days(days));
                // the last local day that ends inside the skip
                let night = clock.local(end).day.0 - clock.local(e.st.now).day.0 - 1;
                quakes(&mut e, &[night]);
                e.advance(Span::std_days(days)).expect("skip");
                let back = e.st.now;
                assert_eq!(back, end, "{case}");
                let skips = e.god().events_of::<WorldEvent>().expect("events");
                assert!(skips.iter().any(|w| matches!(w, WorldEvent::LongSkip { far: f, .. } if *f == far)), "{case}");
                assert_eq!(e.st.sites.get(site).expect("home site").lod, Lod::Active, "{case}");
                for pid in e.st.residents(site) {
                    let busy = e.st.people.get(pid).expect("resident").plan.busy_until;
                    assert!(busy >= back.minute().0, "{case}: {pid:?} would act again from {busy} on");
                }

                e.advance(Span::minutes(600)).expect("advance");
                let mut acted = 0;
                for ev in e.god().events_of::<SimEvent>().expect("events") {
                    let SimEvent::Action { actor, verb, start, .. } = ev else {
                        continue;
                    };
                    assert!(start >= back, "{case}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}");
                    acted += 1;
                }
                assert!(acted > 0, "{case}: life goes on");
                // The stored anchor: the fear itself has faded by now.
                afraid += e
                    .st
                    .residents(site)
                    .into_iter()
                    .filter_map(|p| e.st.people.get(p))
                    .filter(|p| p.mind.fear.v >= e.or.mind.morale.flee_threshold)
                    .count();
            }
            assert!(afraid > 0, "{days} days: nobody panicked, the test shows nothing");
        }
    }

    /// A world of penniless brothers of a rich head, each in a house of his own; the head comes first.
    fn penniless_brothers(seed: u64) -> (Engine<MemStore>, Vec<PersonId>) {
        use we_core::units::Money;
        use we_sim::Relation;
        let mut e = bare(seed, 6);
        let people: Vec<PersonId> = e.st.residents(e.info.home_site);
        let head = *people.first().expect("residents");
        for pid in &people {
            let p = e.st.people.get_mut(*pid).expect("resident");
            p.econ = we_mind::Econ::default();
            p.core.relation = Some(Relation::Brother);
            p.core.head = Some(head);
        }
        let h = e.st.people.get_mut(head).expect("head");
        h.econ.wallet.cash = Money(1_000_000_000);
        h.core.relation = Some(Relation::Head);
        h.core.head = None;
        let gaps = we_sim::homes::assign(&mut e.st);
        e.log_sim(gaps);
        e.refresh_places();
        let homes: BTreeSet<PlaceId> = people
            .iter()
            .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
            .collect();
        assert_eq!(homes.len(), people.len(), "seed {seed}: a house for each of them");
        (e, people)
    }

    /// DECISIONS 65: a rebuilt place graph gives a household another home. They were at home all the time, so
    /// the new home is where they are and where they were before the rebuild, and nobody has moved. That
    /// holds too when `ext.home` names a later home than the one of the old graph (two losses).
    #[test]
    fn a_rebuild_gives_a_new_home_without_a_movement() {
        for twice in [false, true] {
            let mut e = bare(74, 6);
            let (site, head) = (e.info.home_site, e.info.head.expect("head"));
            let old = e.graphs[&site].home_of[&head];
            let who = ActorId::Person(head);
            assert!(put(&mut e.st, who, old));
            let before = e.st.now;
            let span = (before.saturating_add(Span::minutes(-1)), before.saturating_add(Span::std_days(2)));
            let moves = e.st.whereabouts.moves_between(who, span.0, span.1);

            let used: BTreeSet<_> = e.st.people.iter().filter_map(|(_, p)| p.ext.address).collect();
            let address = e.st.people.get(head).and_then(|p| p.ext.address).expect("address");
            let mut free = address;
            while used.contains(&free) {
                free.house += 1;
            }
            let ruin = PlaceId(1);
            assert!(e.graphs[&site].place(ruin).is_none(), "the set-up");
            for pid in e.st.residents(site) {
                let ext = &mut e.st.people.get_mut(pid).expect("resident").ext;
                if ext.address == Some(address) {
                    ext.address = Some(free);
                    if twice {
                        ext.home = Some(ruin);
                    }
                }
            }
            e.st.now = before.saturating_add(Span::minutes(300));
            e.refresh_places();

            let new = e.graphs[&site].home_of[&head];
            assert!(new != old && e.graphs[&site].place(old).is_none(), "twice {twice}: the old home is gone");
            let trail = &e.st.whereabouts;
            assert_eq!(trail.place_of(who), Some(new), "twice {twice}");
            let then = before.saturating_add(Span::minutes(100));
            assert_eq!(trail.spot_at(who, then), Some(we_space::whereabouts::Spot::At(new)), "twice {twice}");
            assert_eq!(trail.moves_between(who, span.0, span.1), moves, "twice {twice}: nobody moved");
            assert_eq!(e.st.people.get(head).and_then(|p| p.ext.home), Some(new), "twice {twice}");
        }
    }

    /// Who moved since the last standard midnight lives at the new home from the first day of a long
    /// skip, folded days included: brothers who moved in with the head eat from his purse in the fold.
    #[test]
    fn a_fold_starts_with_the_homes_of_its_first_day() {
        let run = |refreshed: bool| {
            let (mut e, people) = penniless_brothers(74);
            e.or.cfg.max_catchup_days = 40;
            let (head, kin) = people.split_first().expect("residents");
            let address = e.st.people.get(*head).expect("head").ext.address;
            assert!(address.is_some(), "the head has an address");
            for pid in kin {
                e.st.people.get_mut(*pid).expect("brother").ext.address = address;
            }
            assert!(e.graphs != e.graphs_of_state(), "the graphs still have the old homes");
            if refreshed {
                e.refresh_places();
            }
            e.advance(Span::std_days(100)).expect("advance");
            let folded: Vec<i64> = e
                .god()
                .events_of::<SimEvent>()
                .expect("events")
                .into_iter()
                .filter_map(|ev| match ev {
                    SimEvent::RolledUp { net_cash, .. } => Some(net_cash),
                    _ => None,
                })
                .collect();
            (folded, e.fingerprint().expect("fingerprint"))
        };
        let (folded, world) = run(false);
        assert_eq!(folded.len(), 1, "one fold: {folded:?}");
        assert_eq!((folded, world), run(true));
    }

    /// The place graphs follow the homes at every midnight of a long skip, not only at its start and
    /// end. Penniless brothers of a rich head live in houses of their own and go hungry, until a quake
    /// inside the skip brings every house down and the head takes them in. A purse is shared under one
    /// roof (`ext.home`, which only a rebuilt graph moves off the ruins), so they eat from the day
    /// after the quake on.
    #[test]
    fn the_place_graphs_follow_the_homes_inside_a_long_skip() {
        let mut fed = 0;
        for seed in 74..78 {
            let (mut e, people) = penniless_brothers(seed);
            // The lowest id is rehoused first (`homes::plan`), so the others find the head at home.
            let (head, kin) = people.split_first().expect("residents");

            let quake = quakes(&mut e, &[5]) + 5;
            e.advance(Span::std_days(45)).expect("advance");
            let alive = |pid: PersonId| e.st.people.get(pid).is_some_and(|p| p.core.alive);
            if !alive(*head) {
                continue;
            }
            let evs = e.god().events_of::<SimEvent>().expect("events");
            for pid in kin.iter().copied().filter(|p| alive(*p)) {
                let days: Vec<(i64, u32)> = evs
                    .iter()
                    .filter_map(|ev| match ev {
                        SimEvent::Background { who, day, meals, .. } if *who == pid => Some((day.0, *meals)),
                        _ => None,
                    })
                    .collect();
                assert!(days.iter().any(|(d, _)| *d <= quake) && days.iter().any(|(d, _)| *d > quake), "{days:?}");
                for (day, meals) in days {
                    assert_eq!(meals > 0, day > quake, "seed {seed}: {pid:?} on day {day}, quake on day {quake}");
                }
                fed += 1;
            }
        }
        assert!(fed > 0, "a head and a brother live through one of the quakes");
    }

    /// goldens:G6: a far skip outlives everybody. At its end a new generation lives in the home settlement,
    /// and it did not live the days before it came: the missed days of the last year are settled first. The
    /// generation belongs to the save: a snapshot, a replay and a rollback bring back the right one.
    #[test]
    fn a_far_skip_ends_with_a_new_generation_that_the_save_keeps() {
        let mut e = bare(74, 20);
        let home = e.info.home_site;
        let first = e.roster.epoch;
        assert_eq!(first.generation, 0);
        let sp = e.save_point().expect("save point");
        let young = e.fingerprint().expect("fingerprint");

        let back = e.st.now.saturating_add(Span::years(1000).expect("1000 years"));
        e.advance(back.since(e.st.now)).expect("skip");
        assert_eq!(e.st.now, back);
        assert_eq!(e.roster.epoch, genesis::RosterEpoch { generation: 1, at: back, base: 0 });
        let living: BTreeSet<PersonId> = e.st.residents(home).into_iter().collect();
        assert!(!living.is_empty(), "somebody lives in the settlement");
        for pid in &living {
            let core = &e.st.people.get(*pid).expect("resident").core;
            assert!(core.natural.starts_with("gen.1.hh."), "{}", core.natural);
        }
        let s = e.st.sites.get(home).expect("home site");
        assert_eq!(s.lod, Lod::Active);
        assert!(back.since(s.daily_done) < Span::std_days(1), "no missed day is left for the newcomers");

        // The tail of the log is replayed, the skip included; then the same from a snapshot.
        let fp = e.fingerprint().expect("fingerprint");
        let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
        assert_eq!(replayed.roster, e.roster);
        assert_eq!(replayed.fingerprint().expect("fingerprint"), fp);
        e.close().expect("close");
        let mut again = Engine::open(e.record.store().clone(), None).expect("open");
        assert_eq!(again.roster, e.roster);
        assert_eq!(again.fingerprint().expect("fingerprint"), fp);

        e.advance(Span::hours(1)).expect("advance");
        again.advance(Span::hours(1)).expect("advance");
        assert_eq!(again.fingerprint().expect("fingerprint"), e.fingerprint().expect("fingerprint"));
        let lived = |ev: &SimEvent| matches!(ev, SimEvent::Background { who, .. } if living.contains(who));
        let evs = e.god().events_of::<SimEvent>().expect("events");
        assert!(!evs.iter().any(lived), "a newcomer lived days before it came");

        e.rollback(sp).expect("rollback");
        assert_eq!(e.roster.epoch, first);
        assert_eq!(e.fingerprint().expect("fingerprint"), young);
    }

    /// DECISIONS 60: a far skip that ends between the last local midnight of a year and the next one leaves
    /// no missed day. The local hazards before that midnight are settled all the same before the new
    /// generation comes: they hit those who still live there, and no newcomer at the next daily pass.
    #[test]
    fn newcomers_are_not_hit_by_the_hazards_before_the_last_midnight_of_a_far_skip() {
        for years in [7, 1000] {
            let mut e = bare(74, 20);
            let home = e.info.home_site;
            // The ledger is in use before the skip, as in a world that has run for some days.
            quakes(&mut e, &[]);
            e.advance(Span::std_days(2)).expect("advance");
            let s = e.st.sites.get(home).expect("home site");
            assert!(s.hazards.state.day.is_some(), "the daily pass has run");

            let clock = s.clock(e.st.epoch);
            let next_year = Instant::at_minute((e.st.now.year() + years + 1) * MINUTES_PER_YEAR);
            let last = clock.local(next_year.saturating_add(Span::ms(-1))).day;
            let midnight = clock.day_start(last);
            let hit_day = last.0 - 1;
            let today = clock.local(e.st.now).day.0;
            quakes(&mut e, &[hit_day - today]);
            let quake = format!("quake.d{hit_day}.test");
            let back = midnight.saturating_add(Span::hours(10));
            e.advance(back.since(e.st.now)).expect("skip");
            assert_eq!(e.st.now, back);
            let skips = e.god().events_of::<WorldEvent>().expect("events");
            assert!(skips.iter().any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })), "{years} years");

            let s = e.st.sites.get(home).expect("home site");
            assert_eq!(s.daily_done, midnight, "{years} years: no missed day after the yearly step");
            assert_eq!(s.hazards.state.day, Some(hit_day), "{years} years");
            assert!(s.hazards.done.contains(&quake), "{years} years");
            let newcomers: Vec<PersonId> = e
                .st
                .residents(home)
                .into_iter()
                .filter(|p| e.st.people.get(*p).expect("resident").core.natural.starts_with("gen.1."))
                .collect();

            // Over the next local midnight, the first daily pass the newcomers live through.
            let next = clock.day_start(we_core::time::LocalDay(last.0 + 1));
            e.advance(next.since(back) + Span::minutes(1)).expect("advance");
            let s = e.st.sites.get(home).expect("home site");
            assert_eq!(s.hazards.state.day, Some(last.0), "{years} years");
            let met = s.hazards.applied.get(&quake).cloned().unwrap_or_default();
            for pid in &newcomers {
                assert!(!met.contains(pid), "{years} years: {pid:?} met a quake from before it came");
                let lost = e.st.people.get(*pid).expect("newcomer").ext.displaced.as_ref();
                assert!(lost.is_none_or(|d| d.cause != "quake"), "{years} years: {pid:?} lost a home to it");
            }
            if years == 1000 {
                assert!(!newcomers.is_empty(), "a new generation came");
            } else {
                assert!(!met.is_empty(), "the quake hits those who lived through the skip");
            }
        }
    }

    /// far-skip-rollup#1, DECISIONS 66: a run over more than `MAX_RUN_YEARS` is refused before anything
    /// happens; the limit itself is not.
    #[test]
    fn a_run_longer_than_the_limit_is_refused_and_changes_nothing() {
        let mut e = bare(74, 4);
        let state = |e: &Engine<MemStore>| (e.st.now, e.events, e.fingerprint().expect("fingerprint"));
        let before = state(&e);
        let limit = MAX_RUN_YEARS * MINUTES_PER_YEAR;
        for defers in [true, false] {
            let span = Span::minutes(limit + 1);
            let r = if defers { e.advance(span) } else { e.run_until_decision(span) };
            assert!(matches!(r, Err(EngineError::SpanTooLong { max_years: MAX_RUN_YEARS })), "{r:?}");
            assert_eq!(state(&e), before);
        }
        // A world that has ended stops at once, so the limit is asked without living it.
        e.cfg.skip_threshold_days = limit;
        e.ended = true;
        let r = e.advance(Span::minutes(limit)).expect("the limit is allowed");
        assert_eq!((r.stopped, r.now), (StopReason::WorldEnded, before.0));
    }

    /// The households of a new generation that nobody has observed yet are the same people in the saved
    /// world and in the one opened from the save: only the epoch in the snapshot tells who they are.
    #[test]
    fn a_save_after_a_far_skip_materialises_the_same_newcomers() {
        use crate::control::ControlMode;
        let mut e = bare(74, 300);
        e.advance(Span::years(1000).expect("1000 years")).expect("skip");
        e.close().expect("close");
        let mut again = Engine::open(e.record.store().clone(), None).expect("open");
        let known: BTreeSet<PersonId> = e.st.people.keys().collect();
        // Controlling the last materialised household brings in the households after it.
        let last = format!("gen.1.hh.{}.head", genesis::RESIDENT_WINDOW - 1);
        let last = we_sim::det::person_id(e.st.seed, &last);
        let newcomers = |e: &mut Engine<MemStore>| -> Vec<(PersonId, String, Option<String>)> {
            e.attach(last, ControlMode::External).expect("attach");
            e.st.people
                .iter()
                .filter(|(id, _)| !known.contains(id))
                .map(|(id, p)| (id, p.core.natural.clone(), p.core.name.clone()))
                .collect()
        };
        let came = newcomers(&mut e);
        assert!(!came.is_empty(), "households beyond the window are still to come");
        assert!(came.iter().all(|(_, natural, _)| natural.starts_with("gen.1.hh.")), "{came:?}");
        assert_eq!(newcomers(&mut again), came);
        assert_eq!(again.fingerprint().expect("fingerprint"), e.fingerprint().expect("fingerprint"));
    }

    /// A generation that cannot be planned is reported in the log and does not replace the roster.
    #[test]
    fn a_generation_that_cannot_be_planned_is_a_logged_gap() {
        let mut e = bare(74, 4);
        let before = e.roster.clone();
        e.take_generation(1, Err(GenesisError::Sim("no household job".into())));
        assert_eq!(e.roster, before);
        e.commit(false, false).expect("commit");
        let gaps: Vec<Option<String>> = e
            .god()
            .events_of::<we_core::event::GapReported>()
            .expect("events")
            .into_iter()
            .filter(|g| g.code == "world.residents.generation")
            .map(|g| g.subject)
            .collect();
        let why = GenesisError::Sim("no household job".into());
        assert_eq!(gaps, [Some(format!("generation 1: {why}"))]);
    }

    /// A controlled person who dies in a far skip: the death is logged at an instant of the skip, the
    /// run reports it once, and the controller can leave. A replay of the log ends in the same world,
    /// before and after the controller left.
    #[test]
    fn a_controlled_death_in_a_far_skip_is_reported_once_and_replayed() {
        let mut e = bare(74, 4);
        let head = e.info.head.expect("head");
        let c = e.attach(head, crate::control::ControlMode::External).expect("attach");
        // Without the autopilot the engine waits for the controller instead of skipping.
        e.set_autopilot(c, true).expect("autopilot");
        let from = e.st.now;
        let back = from.saturating_add(Span::years(200).expect("200 years"));
        let r = e.advance(back.since(from)).expect("skip");
        assert_eq!((r.now, r.stopped), (back, StopReason::ControlledPersonDied(c)));
        assert!(r.waiting.is_empty(), "nobody decides for the dead: {:?}", r.waiting);
        assert_eq!(e.roster.epoch.generation, 1);
        assert!(!e.st.residents(e.info.home_site).is_empty(), "life goes on around the dead");
        let died: Vec<Instant> = e
            .god()
            .events(EventSeq(1), EventSeq(u64::MAX))
            .expect("events")
            .into_iter()
            .filter(|(_, ev)| {
                matches!(ev.decode::<SimEvent>(), Ok(Some(SimEvent::PersonDied { who, .. })) if who == head)
            })
            .map(|(_, ev)| ev.at)
            .collect();
        assert!(matches!(died[..], [at] if from < at && at < back), "{died:?}");
        let same = |e: &Engine<MemStore>| {
            let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
            assert_eq!(replayed.sessions, e.sessions);
            assert_eq!(replayed.fingerprint().expect("fingerprint"), e.fingerprint().expect("fingerprint"));
        };
        same(&e);

        e.detach(c).expect("detach");
        let r = e.advance(Span::hours(1)).expect("advance");
        assert_eq!(r.stopped, StopReason::BudgetSpent, "the death was reported already");
        assert!(e.sessions.is_empty() && e.reported_dead.is_empty());
        same(&e);
    }

    /// Who lives through a far skip stays, and the new generation takes the free places only.
    #[test]
    fn a_new_generation_leaves_the_places_of_the_survivors() {
        let mut e = bare(74, 20);
        let home = e.info.home_site;
        e.advance(Span::std_days(2200)).expect("skip");
        assert_eq!(e.roster.epoch.generation, 1);
        let living = e.st.residents(home);
        let survivors = living
            .iter()
            .filter(|p| !e.st.people.get(**p).expect("resident").core.natural.starts_with("gen.1."))
            .count() as u32;
        assert!(survivors > 0, "six years do not empty a settlement");
        assert_eq!(e.roster.epoch.base, survivors);
        assert_eq!(e.roster.persons(), 20u32.saturating_sub(survivors));
    }

    /// With `max_catchup_days` 0 the fold of a long skip ends on the target and leaves no daily slice.
    /// The links daily of the days it covered and the family effects that fell due in it are still done
    /// by the end of the skip.
    #[test]
    fn a_long_skip_folded_to_its_end_runs_the_links_daily_and_the_due_effects() {
        let mut e = bare(74, 4);
        e.or.cfg.max_catchup_days = 0;
        let target = e.st.now.saturating_add(Span::std_days(45));
        let clock = e.st.sites.get(e.info.home_site).expect("home site").clock(e.st.epoch);
        let due = e.st.now.saturating_add(Span::std_days(10));
        e.acts_ext.router.queue.push(we_acts_material::route::Deferred {
            due_s: crate::dispatch::clock_s(due),
            seq: 1,
            k: 0,
            actor: ActorId::Person(e.info.head.expect("head")),
            class: we_contracts::keys::ClassId::new("food.thaw").unwrap(),
            attend: false,
            effects: Vec::new(),
        });
        assert_eq!(e.link.last_daily, None);
        e.advance(Span::std_days(45)).expect("advance");
        assert_eq!(e.st.now, target);
        assert_eq!(e.link.last_daily, Some(clock.local(target).day.0));
        assert_eq!(e.acts_ext.router.pending(), 0, "the effect due in the skip has landed");
    }

    /// The daily slices of a long skip do not replace its fold: the days before the catch-up horizon
    /// of the whole skip are rolled up once, and only the rest runs day by day.
    #[test]
    fn a_long_skip_over_the_catch_up_horizon_still_folds() {
        let mut e = bare(74, 4);
        e.or.cfg.max_catchup_days = 40;
        let target = e.st.now.saturating_add(Span::std_days(100));
        e.advance(Span::std_days(100)).expect("advance");
        assert_eq!(e.st.now, target);
        let folded: Vec<u32> = e
            .god()
            .events_of::<SimEvent>()
            .expect("events")
            .into_iter()
            .filter_map(|ev| match ev {
                SimEvent::RolledUp { days, .. } => Some(days),
                _ => None,
            })
            .collect();
        // The fold ends on a grid of blocks of 40 days, at least one block before the target.
        assert_eq!(folded.len(), 1, "one site, folded once: {folded:?}");
        assert!((19..=61).contains(&folded[0]), "{folded:?}");
    }

    /// Two links whose scene end fails with the same text leave two gaps, each naming its link.
    #[test]
    fn a_link_gap_names_its_link() {
        use we_contracts::keys::SceneKey;
        use we_contracts::scales::{CastTier, SceneKind};
        use we_contracts::scene::{CastRole, SceneLog, SceneSpec};
        struct FailsToEnd(LinkId);
        impl we_links::Link for FailsToEnd {
            fn id(&self) -> LinkId {
                self.0
            }
            fn scene_end(
                &self,
                _s: &mut we_links::Scene,
                _w: &mut we_links::LinkWorld<'_>,
                _l: Option<&SceneLog>,
            ) -> Result<(), String> {
                Err("boom".to_string())
            }
        }
        let links: Vec<Box<dyn we_links::Link>> = vec![
            Box::new(FailsToEnd(LinkId::Body)),
            Box::new(FailsToEnd(LinkId::Fire)),
        ];
        let mut e = bare(61, 4);
        e.set_links(Box::leak(Box::new(LinkRegistry::build(links).expect("registry"))));
        let head = ActorId::Person(e.info.head.expect("head"));
        let spec = SceneSpec {
            key: SceneKey::new("t.gaps").expect("key"),
            kind: SceneKind::Daily,
            place: e.st.whereabouts.place_of(head).expect("placed"),
            start: e.st.now,
            step: Span::seconds(6),
            cast: vec![CastRole {
                actor: head,
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            }],
            ends: Vec::new(),
            max_moments: 5,
            beats: Vec::new(),
        };
        let id = e.open_scene(spec).expect("scene");
        e.close_scene(id, "test", None).expect("close");
        e.commit(false, false).expect("commit");
        // The event log holds a gap as `core.gap`, not as a `SimEvent`.
        let gaps: Vec<String> = e
            .god()
            .events_of::<we_core::event::GapReported>()
            .expect("events")
            .into_iter()
            .filter(|g| g.code == "scene_end")
            .filter_map(|g| g.subject)
            .collect();
        assert_eq!(gaps, ["Body: boom", "Fire: boom"]);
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

    /// A closed save whose snapshot carries the format number given and is otherwise this build's.
    fn save_of_format(format: u32) -> (MemStore, Vec<u8>) {
        let mut e = bare(8, 4);
        e.close().expect("closes");
        let bytes = e.snapshot_bytes().expect("serializes");
        let mut snap: Snapshot = canon::from_json_bytes(&bytes).expect("reads back");
        snap.format = format;
        let bytes = canon::to_canon_bytes(&snap).expect("serializes");
        let mut r = Record::open(e.into_store()).expect("the record opens");
        r.commit(Some(SnapshotWrite { bytes: bytes.clone(), keep: false })).expect("commits");
        (r.into_store(), bytes)
    }

    /// A save of format 7 keeps the body state of its fighters in sheet conditions this build no
    /// longer reads, and its fights rolled other morale dice (DECISIONS.md 38): it can parse, so
    /// only the format number refuses it. The save is intact, so the error is a version mismatch.
    #[test]
    fn a_snapshot_from_before_the_body_state_is_a_version_mismatch() {
        let (store, bytes) = save_of_format(7);
        match Engine::open(store, None) {
            Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 7");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(7)));
        // the same save under this build's number opens: the number alone was refused
        let (store, bytes) = save_of_format(SNAPSHOT_FORMAT);
        assert!(Engine::open(store, None).is_ok());
        assert_eq!(Snapshot::decode(&bytes).err(), None);
    }

    /// The places of a format-15 graph have no key and a text for an address, and its open scenes know
    /// percepts without a distance and a place (DECISIONS.md 61). A save without graphs of its own and without
    /// scenes can parse, but its log ran under the old hazard rules (DECISIONS.md 63): the number refuses it.
    #[test]
    fn a_snapshot_from_before_the_place_keys_is_a_version_mismatch() {
        let (store, bytes) = save_of_format(15);
        match Engine::open(store, None) {
            Err(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 15");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(15)));
    }

    /// A person of format 16 does not say since when it decides for itself (`PlanExt.acts_from`, DECISIONS.md
    /// 66). The number refuses the save; under this build's number the missing field makes the snapshot
    /// unreadable, not a person who has decided since minute 0.
    #[test]
    fn a_snapshot_from_before_the_own_decisions_is_a_version_mismatch() {
        fn strip(v: &mut serde_json::Value) -> usize {
            match v {
                serde_json::Value::Object(m) => usize::from(m.remove("acts_from").is_some()) + m.values_mut().map(strip).sum::<usize>(),
                serde_json::Value::Array(a) => a.iter_mut().map(strip).sum(),
                _ => 0,
            }
        }
        let (store, bytes) = save_of_format(16);
        match Engine::open(store, None) {
            Err(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 16");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert!(strip(&mut old) > 0, "every person has the field");
        let bytes = |v: &serde_json::Value| serde_json::to_vec(v).expect("bytes");
        assert_eq!(Snapshot::decode(&bytes(&old)).err(), Some(SnapshotError::Format(16)));
        old["format"] = serde_json::json!(SNAPSHOT_FORMAT);
        let err = Snapshot::decode(&bytes(&old)).err();
        assert!(matches!(&err, Some(SnapshotError::Decode(m)) if m.contains("acts_from")), "{err:?}");
    }

    /// Format 9 has other refusal keys and other species ceilings behind its society (DECISIONS.md 41).
    /// It can parse, so only the number refuses it, on both ways to open a save.
    #[test]
    fn a_snapshot_from_before_the_species_profiles_is_a_version_mismatch() {
        let (store, bytes) = save_of_format(9);
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(9)));
        let refused = [
            Engine::open(store.clone(), None).err(),
            Engine::open_read_only(store, None).err(),
        ];
        for err in refused {
            match err {
                Some(LoadError::VersionMismatch { save, engine }) => {
                    assert_eq!(save, "snapshot format 9");
                    assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
                }
                other => panic!("expected a version mismatch, got {other:?}"),
            }
        }
    }

    /// A save of format 10 has no attack ledger, and its free strikes rolled other dice (DECISIONS.md 42).
    /// It can parse, so only the number refuses it, on both ways to open a save.
    #[test]
    fn a_snapshot_from_before_the_attack_ledger_is_a_version_mismatch() {
        let (store, bytes) = save_of_format(10);
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(10)));
        let refused = [
            Engine::open(store.clone(), None).err(),
            Engine::open_read_only(store, None).err(),
        ];
        for err in refused {
            match err {
                Some(LoadError::VersionMismatch { save, engine }) => {
                    assert_eq!(save, "snapshot format 10");
                    assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
                }
                other => panic!("expected a version mismatch, got {other:?}"),
            }
        }
    }

    /// Format 12 has today's layout, but its society was not derived from the planet columns and its
    /// known people have no drawn occupation (DECISIONS.md 52). Every field decodes, so only the number
    /// refuses it, on both ways to open a save.
    #[test]
    fn a_snapshot_from_before_the_planet_columns_is_a_version_mismatch() {
        let (store, bytes) = save_of_format(12);
        canon::from_json_bytes::<Snapshot>(&bytes).expect("every field of this build decodes");
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(12)));
        let refused = [
            Engine::open(store.clone(), None).err(),
            Engine::open_read_only(store, None).err(),
        ];
        for err in refused {
            match err {
                Some(LoadError::VersionMismatch { save, engine }) => {
                    assert_eq!(save, "snapshot format 12");
                    assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
                }
                other => panic!("expected a version mismatch, got {other:?}"),
            }
        }
    }

    /// A save of format 13 or older holds the humidity of its open scenes in percent. The field still
    /// decodes, so only the format number keeps it from being read as a share, on both ways to open a
    /// save and as a save point to return to.
    #[test]
    fn a_save_with_humidity_in_percent_is_refused() {
        let formats = ("snapshot format 13".to_string(), format!("snapshot format {SNAPSHOT_FORMAT}"));
        let (store, bytes) = save_of_format(13);
        assert_eq!(Snapshot::decode(&bytes).err(), Some(SnapshotError::Format(13)));
        let refused = [
            Engine::open(store.clone(), None).err(),
            Engine::open_read_only(store, None).err(),
        ];
        for err in refused {
            match err {
                Some(LoadError::VersionMismatch { save, engine }) => assert_eq!((save, engine), formats),
                other => panic!("expected a version mismatch, got {other:?}"),
            }
        }
        let mut e = bare(8, 4);
        let kept = e
            .record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .expect("the store takes any bytes")
            .seq;
        match e.rollback(kept) {
            Err(RollbackError::VersionMismatch { save, engine }) => assert_eq!((save, engine), formats),
            other => panic!("rollback to a format-13 save point: {other:?}"),
        }
    }

    /// A snapshot of another format may lack fields of this one: the format number is the reason
    /// told, not the first missing field. In this build's own format a missing field is damage.
    #[test]
    fn a_snapshot_of_another_format_that_does_not_decode_is_refused_by_its_format() {
        let bytes = bare(10, 4).snapshot_bytes().expect("serializes");
        let mut v: serde_json::Value = canon::from_json_bytes(&bytes).expect("json");
        v.as_object_mut().expect("object").remove("info").expect("a required field");
        let same = serde_json::to_vec(&v).expect("bytes");
        assert!(matches!(Snapshot::decode(&same).err(), Some(SnapshotError::Decode(_))));
        for format in [SNAPSHOT_FORMAT - 1, SNAPSHOT_FORMAT + 1] {
            v["format"] = format.into();
            let other = serde_json::to_vec(&v).expect("bytes");
            assert_eq!(Snapshot::decode(&other).err(), Some(SnapshotError::Format(format)));
        }
    }

    /// A save of format 3 or 6 (`busy` with the seconds left, act dice under other keys) is refused by
    /// its format number on open and on rollback, whether or not its fields still decode.
    #[test]
    fn a_snapshot_of_the_old_act_state_is_refused_by_its_format() {
        let mut e = bare(10, 4);
        let cast: Vec<ActorId> = e
            .st
            .people
            .iter()
            .filter(|(_, p)| p.core.alive && p.body.is_some())
            .map(|(id, _)| ActorId::Person(id))
            .take(2)
            .collect();
        let place = e.st.whereabouts.place_of(cast[0]).expect("a placed person");
        for a in &cast {
            assert!(put(&mut e.st, *a, place));
        }
        e.open_scene(SceneSpec {
            key: SceneKey::new("t.format").expect("key"),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(60),
            cast: cast
                .iter()
                .map(|a| CastRole {
                    actor: *a,
                    tier: CastTier::Lead,
                    side: None,
                    group: None,
                    at_m: None,
                    face_deg: None,
                })
                .collect(),
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        })
        .expect("scene");
        let current: serde_json::Value =
            canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
        let with = |format: u32, busy: serde_json::Value| {
            let mut v = current.clone();
            v["format"] = format.into();
            v["scenes"][0]["busy"] = serde_json::json!([[cast[0], busy]]);
            serde_json::to_vec(&v).expect("bytes")
        };
        let (verb, timed) = (serde_json::json!("rest"), serde_json::json!(["rest", 90.0]));
        assert_eq!(Snapshot::decode(&with(SNAPSHOT_FORMAT, verb.clone())).err(), None);
        assert!(matches!(
            Snapshot::decode(&with(SNAPSHOT_FORMAT, timed.clone())).err(),
            Some(SnapshotError::Decode(_))
        ));
        let old = [
            (3, with(3, verb.clone())),
            (3, with(3, timed.clone())),
            (6, with(6, verb)),
            (6, with(6, timed)),
        ];
        for (format, bytes) in &old {
            assert_eq!(Snapshot::decode(bytes).err(), Some(SnapshotError::Format(*format)));
        }

        let fp = e.fingerprint().expect("fingerprint");
        for (format, bytes) in old {
            let sp = e
                .record
                .commit(Some(SnapshotWrite { bytes, keep: true }))
                .expect("the record takes any snapshot bytes")
                .seq;
            match e.rollback(sp) {
                Err(RollbackError::VersionMismatch { save, engine }) => {
                    assert_eq!(save, format!("snapshot format {format}"));
                    assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
                }
                other => panic!("expected a refused rollback, got {other:?}"),
            }
            assert_eq!(e.head(), sp, "a refused rollback writes no row");
            assert_eq!(e.fingerprint().expect("fingerprint"), fp, "nor changes the world");
        }
        // The last of them is now the current snapshot of the store.
        match Engine::open(e.into_store(), None).map(|_| ()) {
            Err(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 6");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }

    /// Format 4 has no trace keys and no `entity_states` or `attached`. A format-4 save without
    /// traces decodes here field by field, so only the number can refuse it.
    #[test]
    fn a_format_4_save_that_decodes_is_refused_by_its_number() {
        let mut e = bare(12, 2);
        e.close().expect("close writes a snapshot");
        let bytes = e.record.load_snapshot().expect("read").expect("a snapshot");
        let mut v: serde_json::Value = canon::from_json_bytes(&bytes).expect("json");
        v["format"] = 4.into();
        let state = v["state"].as_object_mut().expect("the state is an object");
        state.remove("entity_states");
        state.remove("attached");
        let bytes = canon::to_canon_bytes(&v).expect("bytes");
        canon::from_json_bytes::<Snapshot>(&bytes).expect("every field of this build decodes");
        e.record
            .commit(Some(SnapshotWrite { bytes, keep: false }))
            .expect("the record takes any snapshot bytes");
        match Engine::open(e.into_store(), None) {
            Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 4");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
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
            Err(LoadError::NamesGenerator { save: s, engine: g }) => {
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
            Err(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, format!("snapshot format {}", SNAPSHOT_FORMAT - 1));
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
        }
    }

    /// A save written under other tables is of another build: one with the hand-written stamp of
    /// older builds, and one whose prop table differs from this build's by a single row.
    #[test]
    fn a_save_of_other_data_tables_is_refused() {
        let mut tables = EMBEDDED_DATA.to_vec();
        let props = tables
            .iter_mut()
            .find(|t| t.name == "we-acts/data/props.tsv")
            .expect("the prop table is embedded");
        let without: String = props
            .text
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("state:attached\t"))
            .collect();
        assert!(without.len() < props.text.len(), "the row is in the table");
        props.text = Box::leak(without.into_boxed_str());
        for data in [canon::hash128(b"we-world.data.v1"), hash_tables(&tables)] {
            let mut record = Record::open(MemStore::new()).expect("empty record");
            record
                .stamp(Versions::current(data))
                .expect("an empty log takes the stamp");
            let mut spec: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
            spec.persons = 2;
            // Genesis keeps the stamp a store already has.
            let mut e = Engine::genesis(WorldSeed(13), &spec, EngineConfig::bare(), record.into_store())
                .expect("bare genesis");
            e.close().expect("close writes a snapshot");
            let opened = Engine::open(e.into_store(), None).map(|_| ());
            assert!(
                matches!(opened, Err(crate::error::LoadError::VersionMismatch { .. })),
                "{opened:?}"
            );
        }
    }

    /// ARCHITECTURE.md 10.1: `Versions.data` is the hash of all embedded data. The files are read
    /// from the source tree here, so a data file that is not in `EMBEDDED_DATA` fails the test.
    #[test]
    fn the_data_stamp_covers_every_data_file() {
        fn walk(dir: &std::path::Path, name: &str, out: &mut BTreeMap<String, String>) {
            for entry in std::fs::read_dir(dir).expect("a readable directory") {
                let entry = entry.expect("a directory entry");
                let file = entry.file_name().into_string().expect("a UTF-8 name");
                let path = format!("{name}/{file}");
                if !entry.file_type().expect("a file type").is_dir() {
                    let text = std::fs::read_to_string(entry.path()).expect("a text table");
                    out.insert(path, text);
                } else if path != "we-acts-material/data/onet" && file != "fixtures" {
                    walk(&entry.path(), &path, out);
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("the crates directory");
        let mut on_disk = BTreeMap::new();
        for entry in std::fs::read_dir(crates).expect("the crates directory is readable") {
            let entry = entry.expect("a directory entry");
            let data = entry.path().join("data");
            if data.is_dir() {
                let krate = entry.file_name().into_string().expect("a UTF-8 name");
                walk(&data, &format!("{krate}/data"), &mut on_disk);
            }
        }
        let names: Vec<&str> = EMBEDDED_DATA.iter().map(|t| t.name).collect();
        let files: Vec<&str> = on_disk.keys().map(String::as_str).collect();
        assert_eq!(names, files, "EMBEDDED_DATA lists every data file, in name order");
        for t in EMBEDDED_DATA {
            assert_eq!(on_disk[t.name], t.text, "{}", t.name);
        }
        assert_eq!(versions().data, hash_tables(EMBEDDED_DATA));
        for i in 0..EMBEDDED_DATA.len() {
            let mut edited = EMBEDDED_DATA.to_vec();
            edited[i].text = "";
            assert_ne!(versions().data, hash_tables(&edited), "{}", edited[i].name);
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
}
