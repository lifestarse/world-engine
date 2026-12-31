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
use crate::described::{Described, DescribedKey};
use crate::error::{EngineError, GenesisError};
use crate::events::WorldEvent;
use crate::genesis::{self, Derived, GenesisInfo};
use crate::places::{site_graph, SiteGraph};
use crate::scene::SceneRun;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};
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
/// the offset of the site's ledger clock (`HazardScene.clock`), its building, the homes of the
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
/// 18 (DECISIONS.md 79): the values of the Earth are gone from the state. A scene stores the gas constant and
/// the heat capacity of its air (`Scene.r_dry`, `Scene.cp_j_kg_k`) and always its sunlight, a body
/// environment its gravity and pressure, a fight its gravity (`FightEnv.gravity`), a population event the share
/// of its year (`PEvent.frac`), the configuration the place of a bare world (`EngineConfig::bare_place`), and the
/// states of the weather, the planet, the polity and the cataclysms have new numbers of their own. The log
/// after an older snapshot would be replayed in other air, under another calendar and with other disasters.
/// 19 (DECISIONS.md, the entries from 80 on: the parts of the engine act on each other). One number for all of it.
/// Clock and place: a site holds the exact day of its calendar (`SiteState.local_day`), its townspeople as a share
/// (`urban_share`), its species, its reasons and its ground, and follows the tier of the year; it keeps its province
/// (`society`), what its people were lost to (`losses`; `pop_anchor` is the count without them) and the instant up to
/// which its births are lived (`vital_done`). The world keeps the seed of its languages (`WorldState.lang_seed`), and
/// `Snapshot.rosters` holds one epoch per settlement with residents, with all it is drawn from.
/// Hazards: the events of a local day are drawn when it begins and strike at their own minute (`HazardLedger.ahead`,
/// `shocks_done`, `aftershocks`), who is in a scene keeps since when (`Person.held_since`), the news of a loss and
/// the repairs are in `WideState`, a plot keeps its snow (`Plot.snow`), the land store the strikes of days it has not
/// ticked, the hazard ledger the water standing at places, and the world the struck ground not told yet.
/// Persons: a person keeps the hours that passed without a decision and the meals they owe (`PlanExt.off`), why it did
/// not work on the last day (`PlanExt.no_work`), a pregnancy (`maternity`), a journey and the home it left (`journey`,
/// `left`), the kit of its country (`issued`), its given name, whether it lives in town (`PersonCore.in_town`) and in
/// the household of its child (`lives_in`), whom it succeeded as head (`succeeded`), and its job whether it is paid in
/// food (`Job.food`). Deaths wait for their estate in `WorldState.open_deaths`; who knows whom is in
/// `WorldState.acquainted`.
/// Bodies and things: bodies hold food poisonings, the world the instant up to which each food is aged, and exposure is
/// rolled by the local day; a thing can lie inside another one (the third form of `ItemAt`) and keeps its burnt time;
/// the locks of things (`WorldState::locked`), the held results of long social acts and the open offers (`ActsExt`).
/// Law and country: a law case knows the site, the things and the wounds of its deed; captivity is held once, in
/// `SocietyStore.captives` (`Captive.captor` is typed, `side` is gone), and `LinkWorldData` has neither `captives` nor
/// `law_queue`; battles and fines are kept by year (`SocietyStore.outside`).
/// Scenes: a scene actor carries the profile of his native species (`SceneActor.species`), his sight, his lost hands and
/// the load the scene has no items for, a body and its mover the pace of the species (`BodyProfile.pace`,
/// `MoverView.pace`), and a heard line the sense it came by (`HeardItem.channel`); the run keeps the words, the unheard
/// sounds and the felt deeds that are not told yet; hiding has its instant (`Marks.hidden_since`).
/// Control: a session keeps a deferral apart from the autopilot, the account of the time lived without a decision
/// (`Session.lived`), its news and what is left of its last intent; menus and handles name doors, journeys and
/// settlements (`MenuKind`, `HKey`), and the place graphs have the doors of the houses.
///
/// `Snapshot::decode` refuses every other number, so it must rise with every change of the snapshot
/// layout or its meaning, and with every change of an RNG domain name or draw key layout outside
/// we-core (ARCHITECTURE.md 10.2). This is the only number of the snapshot: it also covers the
/// embedded `WorldState` and `LinkWorldData` with the tables of the lower crates in them.
///
/// The number is all that tells two layouts apart at a load, so one number never stands for two
/// layouts: a merge that brings in another layout takes the next free number and says here what
/// changed, also when both sides carry the same number and git reports no conflict (DECISIONS 29).
/// 19 -> 20: the care of the body. New are the aid kinds clean, debride and release of a tourniquet, `Body.lost_parts`,
/// `LocCause::Co`, the smoke and the heat of a fire in `BodyAction`, `FightState.aid_work`, the effects of a dose, an
/// antidote and a used up thing, and the substance table of a world. The number also stands for the described book of
/// laws in the save (DECISIONS.md 105) and for the illnesses that run in standard days.
/// 20 -> 21 (DECISIONS.md 108 to 116): one matter. A thing that has a make-up holds its matter itself (`Item.lump`: stuff by substance in
/// grains, temperature, shape, the instant up to which it is aged), the dead among them: a dead person keeps no body and names his
/// remains (`PlanExt.remains`). `WorldState.strays` holds remains at no known place, `WorldState.matter_out` the ledger of what left the
/// lumps and came into them. Gone are `WorldState.food_aged`, `ActsExt.food` and `ActsExt.planned_from` (new is `ActsExt.planned_dry_kg`), and the carcasses of the land
/// store; a trap keeps what it caught and when that died (`Caught`), and the land store the work done on a thing that is being cut up
/// (`LandStore.cut_kg`). A deferred effect of an act on matter is an operation, no planned state.
/// 21 -> 22: food, the dead and fire are one matter too. A household has a larder of lots (`Econ.larder`) and a settlement a stall
/// (`SiteState.market`) in place of counted groceries and portions; the hours off screen owe kcal and water (`PlanExt.off`), and
/// `PlanExt.plate_kcal` is gone. A lump keeps the stays that are not worked out yet (`Lump.past`) and the share of its skin that burns
/// (`Lump.alight`), and can lie under stones (`Bed::Stones`). A settlement knows its dwellings by place (`SiteState.houses`), who died of
/// what the life table does not hold (`struck`) and how many were named at first (`named0`); the world keeps the dead that wait for their
/// rite (`WorldState.burials`). A fire of the acts holds its fuel as a lump and what is laid on it.
/// 22 -> 23: one store for one question. The fires of the acts, the scenes and the hearths are `WorldState.fires` (no longer
/// `ActsExt.elements.fires`), the warmth of the homes comes out of their piles of wood (`WorldState.piles`, `hearths`), and
/// what a body wears are the things on him. With it go the new fields of the other causes that were cured together.
/// 23 -> 24: a worked plot has ground with stocks of its own (`LandStore`), a body keeps a book of what goes in and out of it, and
/// the conditions of a planet tell since when bodies move there and the land is green. The open country and the yards have
/// the same ground, the world keeps what fell on it until the store takes it (`WorldState.laid`), and the woods and the
/// fuel of the wildfires are what stands there (`SiteState.woods`, `HazardState.load_kg_m2`).
/// 24 -> 25 (DECISIONS.md 138): a country holds its kinds of animals as cards (`WildSite.fauna`) in place of masses and numbers by name.
/// 25 -> 26 (DECISIONS.md 142 to 144): a country holds its plants as cards (`WildSite.flora`), a plot knows what is sown on it by its row
/// (`Plot.row`), homes are matter (`WorldState.fabrics`, `dug`), a tame animal has a body (`HerdRec.body`), and a body its coat.
/// 26 -> 27 (DECISIONS.md 148 to 155): a settlement holds its sick and safe (`SiteState.sick`) and the hours its work asks (`round`), a job
/// what is owed for it by the second, a person a nature, a plot its plants by cards, and the states are the one count of people.
/// 27 -> 28 (DECISIONS.md 162 to 165): the planet has hills and salt of the sea, the wild of a site is a stock (`WildSite.now`), field and
/// herd have holders (`WorldState.holdings`), a settlement holds the crafts of its people (`SiteState.crafts`), a person the hours in each trade
/// (`MindState.trades`), a made thing its stuff and work (`Item.made`).
/// 28 -> 29 (DECISIONS.md 169, 170): the hazards of a site hold its river, the height over it and the stage of the day before, the ground
/// its place beside the river; wares keep their lots by maker, stuff and work.
/// 29 -> 30 (DECISIONS.md 179, 181): people know customs as they know trades, and a province of the history keeps its food (`HProv.food`).
pub const SNAPSHOT_FORMAT: u32 = 30;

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
    /// Which generation of residents fills each settlement, in site order (the rosters themselves are derived from it).
    pub rosters: Vec<genesis::RosterEpoch>,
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
    /// The laws described to the world: the row of the log that holds them, and hashes (absent while nothing is described).
    #[serde(default)]
    pub described: Option<DescribedKey>,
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
                Ok(head) if head.format != SNAPSHOT_FORMAT => {
                    Err(SnapshotError::Format(head.format))
                }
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
    rosters: Vec<genesis::RosterEpoch>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    described: Option<DescribedKey>,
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
    /// The statistical resident rosters of the settlements that have residents (owner decision 10): each derived
    /// from the seed and its epoch, and the snapshot keeps the epochs. The home always has one.
    pub(crate) rosters: BTreeMap<SiteId, genesis::Roster>,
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
    /// Family state the contract records cannot carry: the deferred family effects and what goes with them
    /// (`dispatch::ActsExt`; saved in the snapshot).
    pub(crate) acts_ext: crate::dispatch::ActsExt,
    /// The things moved by the effects applied since the running `Engine::moves_of` began (scene.rs;
    /// None: none is running). Never serialized.
    pub(crate) moves_seen: Option<BTreeSet<we_core::id::ItemId>>,
    /// Whom the things thrown by the running effects were thrown at: they fall at his feet (scene/gear.rs, which
    /// clears it). Never serialized.
    pub(crate) thrown_at: BTreeMap<we_core::id::ItemId, ActorId>,
    /// The laws described to the world (described.rs). The book is derived from the log; the snapshot holds only its key.
    pub(crate) described: Option<Described>,
    /// The lumps worked out for the present instant (`crate::matter`). A pure function of the state: never serialized, emptied at a
    /// load and whenever the clock moves on.
    pub(crate) seen: Mutex<crate::matter::SeenNow>,
    /// How far a live world has looked (`crate::ahead`); None: nobody drives it live. Never serialized.
    pub(crate) ahead: Option<crate::ahead::Ahead>,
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
    "we-acts-material/data/burial.json",
    "we-acts-material/data/craft_actions.json",
    "we-acts-material/data/craft_materials.json",
    "we-acts-material/data/craft_recipes.json",
    "we-acts-material/data/craft_things.json",
    "we-acts-material/data/elements_classes.json",
    "we-acts-material/data/elements_world.json",
    "we-acts-material/data/food_classes.json",
    "we-acts-material/data/food_foods.json",
    "we-acts-material/data/food_offers.tsv",
    "we-acts-material/data/food_spoil.json",
    "we-acts-material/data/food_tools.json",
    "we-acts-material/data/land_beasts.json",
    "we-acts-material/data/land_classes.json",
    "we-acts-material/data/land_crops.json",
    "we-acts-material/data/land_forage.json",
    "we-acts-material/data/land_ground.json",
    "we-acts-material/data/land_tools.json",
    "we-acts-material/data/land_traces.json",
    "we-acts-material/data/trades_atus05.tsv",
    "we-acts-material/data/trades_classes.json",
    "we-acts-material/data/trades_gwa.tsv",
    "we-acts-material/data/trades_traces.json",
    "we-acts-material/data/trades_world.json",
    "we-acts-social/data/no_owner.json",
    "we-acts-social/data/paf_classes.json",
    "we-acts-social/data/paf_customs.json",
    "we-acts-social/data/paf_society.json",
    "we-acts-social/data/paf_traces.json",
    "we-acts-social/data/synonyms.json",
    "we-acts/data/classes.tsv",
    "we-acts/data/primitives.tsv",
    "we-acts/data/props.tsv",
    "we-acts/data/rules.tsv",
    "we-contracts/data/animals.json",
    "we-contracts/data/makeup.json",
    "we-contracts/data/market.json",
    "we-contracts/data/plants.json",
    "we-contracts/data/substances.json",
    "we-environ/data/materials.json",
    "we-environ/data/service_life.json",
    "we-environ/data/trees.json",
    "we-mind/data/skills.json",
    "we-mind/data/trades.json",
    "we-names/data/meanings.tsv",
    "we-planet/data/biomes.json",
    "we-planet/data/resources.json",
    "we-sim/data/clothes.json",
    "we-sim/data/customs.json",
    "we-sim/data/handmade.json",
    "we-sim/data/raw.json",
    "we-society/data/carriage.json",
    "we-society/data/crafts.json",
    "we-society/data/households/modern.json",
    "we-society/data/households/premodern.json",
    "we-society/data/power.json",
    "we-society/data/tales.json",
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
        let cfg = cfg.asked_by(spec);
        let acts =
            Arc::new(crate::dispatch::ActsSetup::standard(seed).map_err(GenesisError::Acts)?);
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
        let epochs = genesis::first_epochs(spec, &cfg, &derived, &st, &or);
        let rosters = genesis::plan_rosters(seed, epochs, &or)?;
        if !rosters.contains_key(&info.home_site) {
            return Err(GenesisError::Sim(format!(
                "no roster for the home {:?}",
                info.home_site
            )));
        }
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
            rosters,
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
            thrown_at: BTreeMap::new(),
            described: None,
            seen: Default::default(),
            ahead: None,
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
        // The hazards of the day the world begins in: drawn before anybody lives it.
        let rows = we_sim::hazards::draw_open_days(&mut e.st, &e.or);
        e.log_sim_at(rows);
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
    /// materialised yet or not (owner decision 10). It is always there: genesis plans it or fails, and a load
    /// without it is refused.
    pub fn roster(&self) -> &genesis::Roster {
        self.rosters
            .get(&self.info.home_site)
            .expect("the home has a roster")
    }
    /// The rosters of all settlements that have residents, the home's among them.
    pub fn rosters(&self) -> &BTreeMap<SiteId, genesis::Roster> {
        &self.rosters
    }
    /// \[NEW\] A thing of the world with its matter as it is now, worked out from the instant up to which it is stored (its
    /// `aged_to`). Nothing is stored. None = no such thing, or one without a make-up.
    pub fn thing_now(&self, id: we_core::id::ItemId) -> Option<we_contracts::lump::Lump> {
        self.lump_seen(self.st.items.get(id)?)
    }
    /// \[NEW\] The food of one sort in a larder or at a stall as it is now. Nothing is stored.
    pub fn food_now(
        &self,
        at: we_contracts::effect::FoodAt,
        spec: &we_contracts::keys::SpecKey,
    ) -> Option<we_contracts::larder::Lot> {
        self.lot_seen(at, spec, false)
    }
    /// What the rosters are planned from, in site order (the saved part of them).
    pub(crate) fn epochs(&self) -> Vec<genesis::RosterEpoch> {
        self.rosters.values().map(|r| r.epoch.clone()).collect()
    }
}

#[cfg(test)]
mod tests;

mod journal;
pub use journal::*;

mod master_loop;
pub(crate) use master_loop::*;
