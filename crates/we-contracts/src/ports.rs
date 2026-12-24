//! Subsystem ports (s01 4.1) as Rust traits. Every method is deterministic in its arguments and the world
//! seed; query methods never mutate the world; heavy objects are generated lazily and cached with a size
//! bound. Book-era parts (tube queries, contacts bound to a protagonist) are dropped.

use crate::actions::{ActionRequest, Outcome, Verdict};
use crate::body::Wound;
use crate::control::Observation;
use crate::genesis::{GenesisSpec, GiftKey};
use crate::keys::*;
use crate::polity::{Coexistence, MapLore, PolityQuery, SocietyFault, SocietyWorld};
use crate::scales::*;
use crate::world::*;
use std::sync::Arc;
use we_core::canon::Hash128;
use we_core::gap::Known;
use we_core::geo::Xy;
use we_core::id::{PersonId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::{Instant, Span};
use we_core::units::Compass;

pub use crate::env::ChannelGeometry;
pub use crate::space::{Built, Materials};

/// The real planet surface model.
pub trait PlanetHandle {
    fn card(&self) -> PlanetCard;
    fn cell(&self, i: CellId) -> Option<CellInfo>;
    fn nearest(&self, lat: f64, lon: f64) -> CellId;
    /// Includes lake_depth_m.
    fn sample(&self, lat: f64, lon: f64) -> SurfaceSample;
    /// level City, n 33 by default.
    fn refine(&self, lat: f64, lon: f64, level: RefineLevel, n: u32) -> RefinedPatch;
    /// The per-cell columns of s04b B.2 (resources, rivers, lakes, plate boundaries, cell areas).
    /// MUST pass `PlanetColumns::errors` and have `card().cells` entries.
    fn columns(&self) -> PlanetColumns;
    fn fingerprint(&self) -> Hash128;
}

/// The cosmos: planets by reference.
pub trait PlanetCosmos {
    fn genesis_world(&self, seed: WorldSeed, spec: &GenesisSpec) -> PlanetRef;
    fn planet_ref(&self, seed: WorldSeed, path: [i64; 5]) -> PlanetRef;
    fn planets_of(&self, seed: WorldSeed, system: [i64; 4]) -> Vec<PlanetRef>;
    /// Cheap; false GUARANTEES no life.
    fn may_host(&self, r: &PlanetRef) -> bool;
    fn conditions(&self, r: &PlanetRef) -> PlanetConditions;
    /// Lazy + cached; the same ref gives the same fingerprint.
    fn planet(&self, r: &PlanetRef) -> Arc<dyn PlanetHandle>;
    fn cache_info(&self) -> CacheInfo;
    fn snapshot_year(&self, r: &PlanetRef) -> CosmicYear;
    /// Without surface generation.
    fn window(&self, r: &PlanetRef) -> LifeWindow;
}

/// Life on a planet.
pub trait Life {
    /// False GUARANTEES no human species.
    fn may_have_humans(&self, r: &PlanetRef, year: CosmicYear) -> bool;
    /// None = no minds.
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> Option<Biosphere>;
    fn genesis_biosphere(&self, c: &PlanetConditions, spec: &GenesisSpec, year: CosmicYear) -> Biosphere;
    fn body_facts(&self, p: &SpeciesProfile, seed: WorldSeed, age_years: f64) -> BodyFacts;
    /// Deterministic by the stream key.
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> BodyDraft;
    /// Sex and age from the spec when given; drawn from the stream otherwise.
    fn genesis_body(&self, spec: &GenesisSpec, rng: Stream) -> BodyDraft;
    /// Does not affect memory.
    fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> f64;
}

/// Society on a planet. An input with no answer is an error (s04b F.2-F.4: no species, a genesis
/// biosphere, no settlement sites at the tech, unknown settlement, roll outside [0, 1), no home), never
/// an empty map or a degenerate home. `SocietyWorld.tech` is `WorldConfig.tech`.
pub trait Society {
    /// The map at `year` with its lore. MUST pass population_errors.
    fn political_map(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<(PoliticalMap, MapLore), SocietyFault>;
    /// MUST pass population_errors and home_setup_errors. `site_ok(lat, lon)`, when given, must accept
    /// the home settlement's centre (the caller knows the weather and the body; the society does not).
    fn genesis_home(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, year: CosmicYear, site_ok: Option<&dyn Fn(f64, f64) -> bool>) -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault>;
    fn scene_point(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, q: &PlaceQuery) -> Result<ScenePoint, SocietyFault>;
    /// Same history as genesis_home at home_year.
    fn genesis_map(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<(PoliticalMap, MapLore), SocietyFault>;
    /// Nearest settlement + local density here.
    fn point_at(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, lat: f64, lon: f64) -> Result<ScenePoint, SocietyFault>;
    fn trip(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, from: &ScenePoint, settlement: SiteId) -> Result<Trip, NoLandRoute>;
    /// The s04 B.5 polity world at `year`: ownership, capitals and people from the history behind
    /// `political_map`, run on from there with the full state model.
    fn polity(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<Box<dyn PolityQuery>, SocietyFault>;
    /// The polity world of a genesis world: the same history and settlement people as genesis_map at
    /// home_year (a genesis biosphere is allowed). A map place's state is `PolityQuery::state_of(cell)`.
    fn genesis_polity(&self, w: &SocietyWorld<'_>, spec: &GenesisSpec, home_year: CosmicYear) -> Result<Box<dyn PolityQuery>, SocietyFault>;
    /// s04 8.9 multi-species coexistence: per-species polity layers and contact edges at `year`.
    fn coexistence(&self, w: &SocietyWorld<'_>, year: CosmicYear, gifts: &[GiftKey]) -> Result<Coexistence, SocietyFault>;
}

/// An open scene.
pub trait SceneHandle {
    fn now(&self) -> Instant;
    fn fatal(&self) -> Option<FatalInfo>;
    fn request(&self) -> &SceneRequest;
    /// Advance and return observations for the ledger.
    fn step(&mut self, span: Span) -> Vec<MemoryRow>;
    /// ONLY what the body perceives.
    fn perceive(&self) -> Observation;
    fn can_do(&self, verb: &crate::keys::VerbKey) -> Result<(), RefuseReason>;
    /// x east, y north.
    fn go(&mut self, bearing: Compass, metres: f64) -> bool;
    /// People who died in the scene.
    fn fallen(&self) -> Vec<PersonId>;
    fn body_alive(&self) -> bool;
    fn body_xy(&self) -> Xy;
    fn walking(&self) -> bool;
    fn alive(&self) -> u32;
    /// open(request, Some(dump)) resumes exactly here.
    fn dump(&self) -> SceneSnapshot;
    fn fingerprint(&self) -> Hash128;
}

/// Opens scenes.
pub trait ScenePort {
    fn open(&self, req: &SceneRequest, saved: Option<&SceneSnapshot>) -> Box<dyn SceneHandle>;
}

/// The knowledge ledger port.
pub trait Knowledge {
    type Ledger;
    fn new_ledger(&self, seed: WorldSeed) -> Self::Ledger;
    /// Number accepted.
    fn ingest(&self, l: &mut Self::Ledger, rows: &[MemoryRow]) -> usize;
    /// MUST pass memory_topic_errors.
    fn genesis_rows(&self, spec: &GenesisSpec, home: &HomeSetup, actor: ActorId, t: Instant) -> Vec<MemoryRow>;
    fn body_lost(&self, l: &mut Self::Ledger, actor: ActorId, t: Instant);
    fn body_gained(&self, l: &mut Self::Ledger, actor: ActorId, t: Instant);
    /// Top-ranked rows the bearer remembers (limit 40 by default); the observation builder maps them to handles.
    /// Order: strongest first by the ledger's rank (recall strength, then importance), ties broken by
    /// ascending fact id, so two implementers give the same list for the same ledger.
    fn top(&self, l: &Self::Ledger, actor: ActorId, t: Instant, limit: usize) -> Vec<MemoryRow>;
    fn dump(&self, l: &Self::Ledger) -> String;
    fn load(&self, text: &str) -> Result<Self::Ledger, crate::error::ContractError>;
}

/// The action port.
pub trait ActPort {
    fn judge(&self, r: &ActionRequest) -> Verdict;
    fn act(&mut self, r: &ActionRequest) -> Outcome;
}

/// Wound tier of a wound: the body crate supplies lethality and shock; the tier rule of s01 3.8 is shared.
pub trait WoundTierPort {
    /// Lethality 0..1 of a wound.
    fn lethality(&self, w: &Wound) -> Known<f64>;
    /// Shock class 0..=4 the wound causes.
    fn shock(&self, w: &Wound) -> Known<u8>;
    /// None = not a wound worth a tier (severity 0).
    fn tier(&self, w: &Wound) -> Known<Option<WoundTier>> {
        self.lethality(w).zip(self.shock(w)).and_then(|(l, s)| match crate::body::tier_from(w.severity, l, s) {
            Ok(t) => Known::Value(t),
            Err(_) => Known::Gap(we_core::gap::Gap::new("contracts.wound.tier_input")),
        })
    }
}

/// Default limit of 'Knowledge::top'.
pub const KNOWLEDGE_LIMIT: usize = 40;
/// Default refine grid.
pub const REFINE_N: u32 = 33;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::CodeKey;
    use crate::validate::Record;

    #[allow(clippy::too_many_arguments)]
    fn _object_safe(_: &dyn PlanetHandle, _: &dyn PlanetCosmos, _: &dyn Life, _: &dyn Society, _: &dyn SceneHandle, _: &dyn ScenePort, _: &dyn ActPort, _: &dyn WoundTierPort, _: &dyn Knowledge<Ledger = Vec<MemoryRow>>) {}

    struct Mem;
    impl Knowledge for Mem {
        type Ledger = Vec<MemoryRow>;
        fn new_ledger(&self, _: WorldSeed) -> Vec<MemoryRow> {
            Vec::new()
        }
        fn ingest(&self, l: &mut Vec<MemoryRow>, rows: &[MemoryRow]) -> usize {
            let ok: Vec<MemoryRow> = rows.iter().filter(|r| r.check().is_ok()).cloned().collect();
            let n = ok.len();
            l.extend(ok);
            n
        }
        fn genesis_rows(&self, _: &GenesisSpec, _: &HomeSetup, _: ActorId, _: Instant) -> Vec<MemoryRow> {
            Vec::new()
        }
        fn body_lost(&self, _: &mut Vec<MemoryRow>, _: ActorId, _: Instant) {}
        fn body_gained(&self, _: &mut Vec<MemoryRow>, _: ActorId, _: Instant) {}
        fn top(&self, l: &Vec<MemoryRow>, _: ActorId, t: Instant, limit: usize) -> Vec<MemoryRow> {
            let mut v: Vec<MemoryRow> = l.iter().filter(|r| r.t <= t).cloned().collect();
            v.sort_by(|a, b| b.importance.total_cmp(&a.importance).then(a.t.cmp(&b.t)));
            v.truncate(limit);
            v
        }
        fn dump(&self, l: &Vec<MemoryRow>) -> String {
            serde_json::to_string(l).unwrap_or_default()
        }
        fn load(&self, text: &str) -> Result<Vec<MemoryRow>, crate::error::ContractError> {
            serde_json::from_str(text).map_err(|e| crate::error::ContractError::Parse { what: "ledger", reason: e.to_string() })
        }
    }

    #[test]
    fn knowledge_stub_round_trip() {
        let k = Mem;
        let mut l = k.new_ledger(WorldSeed(1));
        assert_eq!(k.ingest(&mut l, &[]), 0);
        let text = k.dump(&l);
        assert_eq!(k.load(&text).unwrap(), l);
        assert!(k.load("{").is_err());
        assert!(k.top(&l, ActorId::Person(PersonId(1)), Instant::ZERO, KNOWLEDGE_LIMIT).is_empty());
    }

    struct Refuser;
    impl ActPort for Refuser {
        fn judge(&self, _: &ActionRequest) -> Verdict {
            Verdict::refuse(CodeKey::new("no_engine").unwrap(), None, None)
        }
        fn act(&mut self, r: &ActionRequest) -> Outcome {
            Outcome::refused(0, self.judge(r))
        }
    }

    #[test]
    fn act_stub_never_changes_world() {
        let mut p = Refuser;
        let r = ActionRequest::new(ActorId::Person(PersonId(1)), crate::keys::VerbKey::new("dig").unwrap());
        let o = p.act(&r);
        assert!(!o.done && o.effects.is_empty());
    }

    struct Tiers;
    impl WoundTierPort for Tiers {
        fn lethality(&self, w: &Wound) -> Known<f64> {
            Known::Value(f64::from(w.severity) / 5.0)
        }
        fn shock(&self, w: &Wound) -> Known<u8> {
            if w.severity > 5 {
                Known::Gap(we_core::gap::Gap::new("test.shock"))
            } else {
                Known::Value(w.severity.min(4))
            }
        }
    }

    #[test]
    fn tier_port_default_rule() {
        let w = Wound::new(WoundId(1), Some(BodyPart::Chest), WoundKind::Cut, 5, Instant::ZERO);
        assert!(matches!(Tiers.tier(&w), Known::Value(Some(WoundTier::Mortal))));
        let w9 = Wound { severity: 9, ..w };
        assert!(matches!(Tiers.tier(&w9), Known::Gap(_)));
    }
}
