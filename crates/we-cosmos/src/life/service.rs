//! The life service (s03 3.32, 4.2): the biosphere of a planet at a year, template placement,
//! bodies, and the `Life` port.

use super::biology::{self, Body, Timing};
use super::species::*;
use super::tables::*;
use crate::error::{CosmosError, CosmosResult};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};
use we_contracts::error::{PortError, PortResult};
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::SpeciesId;
use we_contracts::ports::Life;
use we_contracts::scales::Sex;
use we_contracts::world::{Biosphere, BodyDraft, BodyFacts, CosmicYear, LifeConfig, PlanetConditions, PlanetRef, SpeciesProfile};
use we_core::canon::{Fingerprint, Hash128};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::Stream;
use we_core::store::Lru;

/// Where the template species is placed. Replaceable; `id()` is stored in saves.
pub trait Placement: Send + Sync {
    fn id(&self) -> String;
    /// Does slot `slot` of the epoch hold the template, given the configured share.
    fn places(&self, seed: WorldSeed, r: &PlanetRef, epoch: i64, slot: u32, share: f64) -> bool;
}

/// unit(seed, "human-place", path, epoch, slot) < share.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Uniform;

impl Placement for Uniform {
    fn id(&self) -> String {
        "uniform/v1".to_string()
    }
    fn places(&self, seed: WorldSeed, r: &PlanetRef, epoch: i64, slot: u32, share: f64) -> bool {
        Stream::root(seed).domain(HUMAN_PLACE_DOMAIN).sub(r.path).unit((epoch, slot)) < share
    }
}

/// Calls the base with min(1, share / suitable): compensates for the share of worlds that can
/// host the template at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Scaled<P: Placement> {
    base: P,
    suitable: f64,
}

impl<P: Placement> Scaled<P> {
    /// `suitable` must be in (0, 1].
    pub fn new(base: P, suitable: f64) -> CosmosResult<Scaled<P>> {
        if suitable > 0.0 && suitable <= 1.0 {
            Ok(Scaled { base, suitable })
        } else {
            Err(CosmosError::Life("suitable must be in (0, 1]"))
        }
    }
    /// The share handed to the base.
    pub fn scaled_share(&self, share: f64) -> f64 {
        (share / self.suitable).min(1.0)
    }
}

impl<P: Placement> Placement for Scaled<P> {
    fn id(&self) -> String {
        format!("scaled({},{})/v1", self.base.id(), self.suitable)
    }
    fn places(&self, seed: WorldSeed, r: &PlanetRef, epoch: i64, slot: u32, share: f64) -> bool {
        self.base.places(seed, r, epoch, slot, self.scaled_share(share))
    }
}

/// Never places the template.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Never;

impl Placement for Never {
    fn id(&self) -> String {
        "never/v1".to_string()
    }
    fn places(&self, _: WorldSeed, _: &PlanetRef, _: i64, _: u32, _: f64) -> bool {
        false
    }
}

/// Places the template in every slot (so in the first one).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Always;

impl Placement for Always {
    fn id(&self) -> String {
        "always/v1".to_string()
    }
    fn places(&self, _: WorldSeed, _: &PlanetRef, _: i64, _: u32, _: f64) -> bool {
        true
    }
}

/// The species of one planet-epoch: full records, profiles and population shares.
#[derive(Clone, Debug, PartialEq)]
pub struct BiosphereBuild {
    pub epoch: i64,
    pub species: Vec<Arc<Species>>,
    pub profiles: Vec<SpeciesProfile>,
    /// > 0, sum exactly 1.
    pub shares: Vec<f64>,
}

/// [NEW] (s03 4.3) Audit record of a resolved biosphere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BiosphereResolved {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub epoch: i64,
    pub species_ids: Vec<SpeciesId>,
    pub placement_id: String,
}

impl we_core::event::EventPayload for BiosphereResolved {
    const KIND: &'static str = "cosmos.biosphere_resolved";
    const AUDIENCE: we_core::event::Audience = we_core::event::Audience::Diagnostics;
}

/// Memo key: the conditions' fingerprint (vents included) and the epoch.
type Key = (Hash128, i64);

/// The life model of a world. Requires a config: there is no default template share. Every answer
/// is a function of its arguments (no call history, no side channel).
pub struct LifeService {
    config: LifeConfig,
    placement: Box<dyn Placement>,
    cache: Mutex<Lru<Key, Option<Arc<BiosphereBuild>>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Exact-unit-sum shares from positive weights (the last share absorbs the rounding).
fn shares_of(weights: &[f64]) -> Option<Vec<f64>> {
    let sum = math::sum_neumaier(weights.iter().copied());
    if weights.is_empty() || !(sum > 0.0) {
        return None;
    }
    let mut shares: Vec<f64> = weights.iter().map(|w| w / sum).collect();
    let n = shares.len();
    let others = math::sum_neumaier(shares[..n - 1].iter().copied());
    shares[n - 1] = 1.0 - others;
    Some(shares)
}

impl LifeService {
    /// `placement` None = `Uniform`. The share must be in [0, 1].
    pub fn new(config: LifeConfig, placement: Option<Box<dyn Placement>>) -> CosmosResult<LifeService> {
        if !(config.human_share >= 0.0 && config.human_share <= 1.0) {
            return Err(CosmosError::Life("human_share must be in [0, 1]"));
        }
        Ok(LifeService { config, placement: placement.unwrap_or_else(|| Box::new(Uniform)), cache: Mutex::new(Lru::new(4096)) })
    }

    pub fn config(&self) -> &LifeConfig {
        &self.config
    }

    pub fn placement_id(&self) -> String {
        self.placement.id()
    }

    fn template_slot(&self, r: &PlanetRef, epoch: i64, count: u32) -> Option<u32> {
        if self.config.human_share <= 0.0 {
            return None;
        }
        (0..count).find(|s| self.placement.places(r.seed, r, epoch, *s, self.config.human_share))
    }

    /// False guarantees that no biosphere of the planet in that year's epoch holds the template
    /// (a cheap pre-filter before generating the planet).
    pub fn may_have_humans(&self, r: &PlanetRef, year: f64) -> bool {
        if !year.is_finite() {
            return false;
        }
        let epoch = epoch_of(year);
        self.template_slot(r, epoch, minds(r, epoch)).is_some()
    }

    /// Build the species of an epoch (memoized on the conditions and the epoch). The planet's
    /// hydrothermal vents come from `c.hydrothermal_vents` (s03 8.10).
    pub fn build(&self, c: &PlanetConditions, epoch: i64) -> Option<Arc<BiosphereBuild>> {
        let key = (c.fingerprint(), epoch);
        if let Some(hit) = lock(&self.cache).get(&key) {
            return hit.clone();
        }
        let built = self.build_uncached(c, epoch, false).map(Arc::new);
        lock(&self.cache).insert(key, built.clone());
        built
    }

    fn build_uncached(&self, c: &PlanetConditions, epoch: i64, force_one: bool) -> Option<BiosphereBuild> {
        let r = &c.planet;
        let count = if force_one { minds(r, epoch).max(1) } else { minds(r, epoch) };
        if count == 0 {
            return None;
        }
        let world = world_of(r);
        let card = biocard(c);
        let slot_h = if human_can_live(c) { self.template_slot(r, epoch, count) } else { None };
        let fits: Vec<&PlanRow> = PLANS.iter().filter(|p| plan_can_live(p, &card, c)).collect();
        let ocean = card.water >= OCEAN;
        let mut used: Vec<BodyPlan> = Vec::new();
        let mut species: Vec<Arc<Species>> = Vec::new();
        let mut weights: Vec<f64> = Vec::new();
        for slot in 0..count {
            if Some(slot) == slot_h {
                species.push(Arc::new(human()));
                weights.push(c.land_fraction);
                used.push(BodyPlan::Upright);
                continue;
            }
            // The first species of a land world is not aquatic; prefer distinct body plans.
            let base: Vec<&PlanRow> = if species.is_empty() && !ocean { fits.iter().copied().filter(|p| !p.is_aquatic()).collect() } else { fits.clone() };
            let fresh: Vec<&PlanRow> = base.iter().copied().filter(|p| !used.contains(&p.plan)).collect();
            let pool = if fresh.is_empty() { base } else { fresh };
            let pick = Stream::root(r.seed).domain(LIFE_PLAN_DOMAIN).sub((world, epoch, slot));
            let Some(row) = pool.into_iter().min_by_key(|p| (pick.u64(p.plan as u64), p.plan)) else { continue };
            used.push(row.plan);
            let sp = make_species(r.seed, world, epoch, slot, row, &card, c.hydrothermal_vents);
            weights.push(sp.abundance * if row.is_aquatic() { c.sea_fraction } else { c.land_fraction });
            species.push(Arc::new(sp));
        }
        // A species with no room at all (zero land or sea) is not part of the biosphere.
        let keep: Vec<usize> = (0..species.len()).filter(|i| weights[*i] > 0.0).collect();
        let species: Vec<Arc<Species>> = keep.iter().map(|i| species[*i].clone()).collect();
        let weights: Vec<f64> = keep.iter().map(|i| weights[*i]).collect();
        let shares = shares_of(&weights)?;
        let profiles = species.iter().map(|s| s.profile()).collect();
        Some(BiosphereBuild { epoch, species, profiles, shares })
    }

    fn window_open(c: &PlanetConditions, year: f64) -> bool {
        let Some(from) = c.minds_from else { return false };
        c.has_life && year.is_finite() && year >= from.0 && c.life_until.is_none_or(|u| year <= u.0)
    }

    /// The biosphere at a year; None = no minds.
    pub fn biosphere(&self, c: &PlanetConditions, year: f64) -> Option<Biosphere> {
        if !LifeService::window_open(c, year) {
            return None;
        }
        let b = self.build(c, epoch_of(year))?;
        Some(Biosphere { planet: c.planet.clone(), epoch: b.epoch, year: CosmicYear(year), species: b.profiles.clone(), shares: b.shares.clone(), genesis: false })
    }

    /// The founder biosphere: the template only, shares (1.0). Refused where the template cannot live.
    pub fn founder_biosphere(&self, c: &PlanetConditions, year: f64) -> CosmosResult<Biosphere> {
        if !year.is_finite() {
            return Err(CosmosError::Life("year must be finite"));
        }
        if !human_can_live(c) {
            return Err(CosmosError::FounderUnfit);
        }
        Ok(Biosphere { planet: c.planet.clone(), epoch: epoch_of(year), year: CosmicYear(year), species: vec![human_profile()], shares: vec![1.0], genesis: true })
    }

    /// [NEW] The biosphere a genesis starts from (DECISIONS.md: no canon, "species None = the lead
    /// sapient species of the biosphere"). In order: the natural biosphere of the year when it
    /// exists (and holds the requested species, if one is requested); the template alone when the
    /// template is requested or the planet suits it; otherwise the native species the planet would
    /// grow if this epoch had minds; as the last resort the template alone. A non-finite year is
    /// an error.
    pub fn genesis_biosphere(&self, c: &PlanetConditions, spec: &GenesisSpec, year: f64) -> CosmosResult<Biosphere> {
        if !year.is_finite() {
            return Err(CosmosError::Life("year must be finite"));
        }
        // [NEW] The Earth preset means the template species unless another one is requested.
        let wanted = spec.species.or(matches!(spec.planet_preset, we_contracts::genesis::PlanetPreset::Earth).then_some(HUMAN_ID));
        let template_only = || Biosphere { planet: c.planet.clone(), epoch: epoch_of(year), year: CosmicYear(year), species: vec![human_profile()], shares: vec![1.0], genesis: true };
        Ok(match self.biosphere(c, year) {
            Some(b) if wanted.is_none_or(|id| b.species(id).is_some()) => Biosphere { genesis: true, ..b },
            _ if wanted == Some(HUMAN_ID) || human_can_live(c) => template_only(),
            _ => match self.build_uncached(c, epoch_of(year), true) {
                Some(b) if c.has_life => Biosphere { planet: c.planet.clone(), epoch: b.epoch, year: CosmicYear(year), species: b.profiles, shares: b.shares, genesis: true },
                _ => template_only(),
            },
        })
    }

    /// The audit record of a biosphere (s03 4.3).
    pub fn resolved(&self, b: &Biosphere) -> BiosphereResolved {
        BiosphereResolved { planet: b.planet.clone(), epoch: b.epoch, species_ids: b.species.iter().map(|s| s.species_id).collect(), placement_id: self.placement_id() }
    }

    /// [NEW] (s03 8.3) The full record of a species of the planet's biosphere at a year.
    pub fn species(&self, c: &PlanetConditions, year: f64, id: SpeciesId) -> Option<Arc<Species>> {
        if id == HUMAN_ID {
            return Some(Arc::new(human()));
        }
        let b = self.build(c, epoch_of(year))?;
        b.species.iter().find(|s| s.id == id).cloned()
    }

    /// Every full species record of the biosphere at a year, in biosphere order.
    pub fn species_list(&self, c: &PlanetConditions, year: f64) -> Vec<Arc<Species>> {
        if !LifeService::window_open(c, year) {
            return Vec::new();
        }
        self.build(c, epoch_of(year)).map(|b| b.species.clone()).unwrap_or_default()
    }

    /// Facts about a body of a profile at an age (development is the Python "imprint").
    pub fn body_facts(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<BodyFacts> {
        let age = biology::check_age(age_years)?;
        let template = is_template(p);
        let t = timing_of(p);
        Ok(BodyFacts { species_id: p.species_id, is_human: template, solo_mind: p.solo_mind, imprint: t.development(age), age_years: age })
    }

    /// A young body of a profile, drawn from the species' own sexes (the profile carries its sex
    /// system); the same body as [`biology::young_body`] on the full record.
    pub fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> BodyDraft {
        profile_body(p, Phase::Immature, None, None, rng)
    }

    /// A body of the full species at a sex and an age.
    pub fn body_at(&self, sp: &Species, sex: SexName, age_years: f64) -> CosmosResult<Body> {
        biology::body_at(sp, sex, age_years)
    }

    /// Brain power from a profile: (mass / 70)^0.25 * max(0.02, maturity^1.5) with the profile's own
    /// body mass; equal to [`biology::brain_power`] on the full record.
    pub fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<f64> {
        let age = biology::check_age(age_years)?;
        if !(p.mass_kg.is_finite() && p.mass_kg > 0.0) {
            return Err(CosmosError::Life("profile mass must be positive"));
        }
        Ok(math::powf(p.mass_kg / 70.0, 0.25) * math::powf(timing_of(p).maturity(Some(age)), 1.5).max(0.02))
    }

    /// A genesis body of a profile: sex and age from the spec when given, else an adult drawn
    /// from the stream. A requested contract sex picks the first sex of the species whose index
    /// parity maps onto it (the contract only knows Female/Male); a species with no such body
    /// sex is an error. A requested age must be finite and not negative.
    pub fn genesis_body_of(&self, p: &SpeciesProfile, spec: &GenesisSpec, rng: Stream) -> CosmosResult<BodyDraft> {
        let age = spec.age_years.map(biology::check_age).transpose()?;
        let sex = match spec.sex {
            Some(want) => {
                let parity = usize::from(want == Sex::Male);
                Some((0..profile_sexes(p).len()).find(|i| i % 2 == parity).ok_or(CosmosError::Life("the species has no body of the requested sex"))?)
            }
            None => None,
        };
        Ok(profile_body(p, Phase::Adult, sex, age, rng))
    }
}

/// The sexes of a profile's species, in the species' order (the template: female, male).
pub fn profile_sexes(p: &SpeciesProfile) -> &'static [SexName] {
    SexSystem::from_contract(p.sex_system).sexes()
}

/// The lead species of a biosphere: the largest share, ties to the earlier slot.
pub fn lead_of(b: &Biosphere) -> Option<&SpeciesProfile> {
    let mut best: Option<usize> = None;
    for (i, s) in b.shares.iter().enumerate() {
        if best.is_none_or(|j| *s > b.shares[j]) {
            best = Some(i);
        }
    }
    best.and_then(|i| b.species.get(i))
}

/// Timing of a profile (the template uses the human bands). For a generated species it equals
/// `Timing::of` of the full record (same teen and old rules).
pub fn timing_of(p: &SpeciesProfile) -> Timing {
    if is_template(p) {
        Timing::of(&human())
    } else {
        Timing::of_profile(p.maturity_y, p.lifespan_y)
    }
}

/// A body of a profile: the same draws ("age", "span", "rest", "sex") as `biology::draw_body`;
/// `sex` = an index into the species' sexes (drawn when None).
fn profile_body(p: &SpeciesProfile, phase: Phase, sex: Option<usize>, age: Option<f64>, rng: Stream) -> BodyDraft {
    let t = timing_of(p);
    let (drawn_age, drawn_span) = biology::body_years(&t, phase, rng.unit("age"), rng.unit("span"), rng.unit("rest"));
    let (age, span) = match age {
        Some(a) => (a, drawn_span.max(a + 1.0)),
        None => (drawn_age, drawn_span),
    };
    let sexes = profile_sexes(p);
    let sex_index = sex.unwrap_or_else(|| biology::sex_index(sexes.len(), rng.unit("sex")));
    let si = t.stage_index(age);
    let body = Body {
        species_id: p.species_id,
        age_years: age,
        span_years: span,
        sex: sexes[sex_index],
        sex_index: sex_index as u8,
        // Only the stage index reaches the contract view.
        stage: StageName::Adult,
        stage_index: si as u8,
        phase: t.phase(age),
    };
    body.to_contract(&t)
}

impl From<CosmosError> for PortError {
    fn from(e: CosmosError) -> PortError {
        match e {
            CosmosError::PathTooLong(_) | CosmosError::BadComponent { .. } | CosmosError::WrongDepth { .. } => PortError::BadAddress(e.to_string()),
            CosmosError::ForgedRef => PortError::ForgedRef,
            CosmosError::Life(_) | CosmosError::BadArg(_) => PortError::BadArg(e.to_string()),
            CosmosError::FounderUnfit => PortError::Unavailable { what: "biosphere", reason: e.to_string() },
            CosmosError::NoSky(_) | CosmosError::Drift { .. } | CosmosError::Planet(_) | CosmosError::Astro(_) | CosmosError::Sky(_) => {
                PortError::Unavailable { what: "planet model", reason: e.to_string() }
            }
        }
    }
}

fn finite_year(year: CosmicYear) -> Result<f64, PortError> {
    if year.0.is_finite() {
        Ok(year.0)
    } else {
        Err(PortError::BadArg(format!("year {} is not finite", year.0)))
    }
}

impl Life for LifeService {
    fn may_have_humans(&self, r: &PlanetRef, year: CosmicYear) -> PortResult<bool> {
        Ok(LifeService::may_have_humans(self, r, finite_year(year)?))
    }
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> PortResult<Option<Biosphere>> {
        Ok(LifeService::biosphere(self, c, finite_year(year)?))
    }
    fn genesis_biosphere(&self, c: &PlanetConditions, spec: &GenesisSpec, year: CosmicYear) -> PortResult<Biosphere> {
        Ok(LifeService::genesis_biosphere(self, c, spec, year.0)?)
    }
    fn body_facts(&self, p: &SpeciesProfile, _seed: WorldSeed, age_years: f64) -> PortResult<BodyFacts> {
        Ok(LifeService::body_facts(self, p, age_years)?)
    }
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> PortResult<BodyDraft> {
        Ok(LifeService::young_body(self, p, rng))
    }
    fn genesis_body(&self, p: &SpeciesProfile, spec: &GenesisSpec, rng: Stream) -> PortResult<BodyDraft> {
        Ok(self.genesis_body_of(p, spec, rng)?)
    }
    fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> PortResult<f64> {
        Ok(LifeService::brain_power(self, p, age_years)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::species::tests::earthlike;
    use super::*;
    use we_contracts::scales::Habitat as PH;
    use we_contracts::validate::Record;
    use we_contracts::world::LifeStage;

    fn svc(share: f64) -> LifeService {
        LifeService::new(LifeConfig { human_share: share }, None).unwrap()
    }
    const Y: f64 = 5.0e9;

    #[test]
    fn config_is_required_and_checked() {
        assert!(LifeService::new(LifeConfig { human_share: 1.5 }, None).is_err());
        assert!(LifeService::new(LifeConfig { human_share: f64::NAN }, None).is_err());
        assert_eq!(svc(0.01).placement_id(), "uniform/v1");
    }

    #[test]
    fn determinism_and_round_trip() {
        let (a, b) = (svc(0.01), svc(0.01));
        let mut some = 0;
        for i in 0..60 {
            let c = earthlike(11, i);
            let x = a.biosphere(&c, Y);
            assert_eq!(x, b.biosphere(&c, Y));
            assert_eq!(x, a.biosphere(&c, Y), "memoized result is the same");
            if let Some(bio) = x {
                some += 1;
                let text = serde_json::to_string(&bio).unwrap();
                assert_eq!(serde_json::from_str::<Biosphere>(&text).unwrap(), bio);
                assert!(bio.check().is_ok(), "{:?}", bio.errors());
                assert_eq!(a.resolved(&bio).species_ids.len(), bio.species.len());
            }
        }
        assert!(some > 10);
    }

    #[test]
    fn shares_are_exact() {
        let s = svc(0.01);
        let mut with = 0;
        for i in 0..300 {
            let Some(b) = s.biosphere(&earthlike(2, i), Y) else { continue };
            with += 1;
            assert_eq!(b.species.len(), b.shares.len());
            assert!(b.shares.iter().all(|x| *x > 0.0));
            assert!((b.shares.iter().sum::<f64>() - 1.0).abs() < 1e-12);
            let ids: std::collections::BTreeSet<_> = b.species.iter().map(|x| x.species_id).collect();
            assert_eq!(ids.len(), b.species.len());
        }
        assert!(with > 50, "{with}");
        assert_eq!(shares_of(&[1.0, 1.0, 2.0]).unwrap(), vec![0.25, 0.25, 0.5]);
        assert!(shares_of(&[]).is_none() && shares_of(&[0.0]).is_none());
    }

    #[test]
    fn conditions_decide_species() {
        let s = svc(0.0);
        let (mut dry_n, mut wet_n) = (0, 0);
        for i in 0..400 {
            let mut dry = earthlike(4, i);
            dry.sea_fraction = 0.05;
            dry.land_fraction = 0.95;
            if let Some(b) = s.biosphere(&dry, Y) {
                dry_n += 1;
                assert!(b.species.iter().all(|x| x.habitat != PH::Water));
            }
            let mut wet = earthlike(4, i);
            wet.sea_fraction = 0.95;
            wet.land_fraction = 0.05;
            if let Some(b) = s.biosphere(&wet, Y) {
                wet_n += 1;
                assert!(b.species.iter().all(|x| x.habitat == PH::Water));
            }
        }
        assert!(dry_n > 100 && wet_n > 100);
    }

    #[test]
    fn window_closes_the_biosphere() {
        let s = svc(1.0);
        let c = (0..50).map(|i| earthlike(6, i)).find(|c| s.biosphere(c, Y).is_some()).expect("some world has minds");
        assert!(s.biosphere(&PlanetConditions { has_life: false, ..c.clone() }, Y).is_none());
        assert!(s.biosphere(&PlanetConditions { minds_from: None, ..c.clone() }, Y).is_none());
        assert!(s.biosphere(&c, 3.9e9).is_none(), "before minds");
        assert!(s.biosphere(&c, 9.1e9).is_none(), "after life ends");
        assert!(s.biosphere(&c, f64::NAN).is_none());
        assert!(s.species_list(&c, 3.9e9).is_empty());
        assert_eq!(s.species_list(&c, Y).len(), s.biosphere(&c, Y).unwrap().species.len());
    }

    #[test]
    fn template_share_extremes() {
        let (none, all) = (svc(0.0), svc(1.0));
        for i in 0..300 {
            let c = earthlike(8, i);
            assert!(!none.may_have_humans(&c.planet, Y));
            if let Some(b) = none.biosphere(&c, Y) {
                assert!(!b.has_human());
            }
            if let Some(b) = all.biosphere(&c, Y) {
                assert_eq!(b.species.iter().filter(|x| x.is_human).count(), 1);
                assert!(is_template(&b.species[0]), "the first slot");
                assert!(all.may_have_humans(&c.planet, Y));
            }
        }
        // Unfit worlds never host the template, whatever the share.
        let mut heavy = earthlike(8, 1);
        heavy.gravity_g = 1.6;
        for i in 0..100 {
            heavy.planet.path[0] = i;
            if let Some(b) = all.biosphere(&heavy, Y) {
                assert!(!b.has_human());
            }
        }
    }

    #[test]
    fn template_share_is_measured() {
        let s = svc(0.01);
        let (mut species, mut humans) = (0u32, 0u32);
        for i in 0..3000 {
            let c = earthlike(21, i);
            for e in 0..4 {
                let year = Y + e as f64 * BIO_EPOCH_YEARS;
                let may = s.may_have_humans(&c.planet, year);
                if let Some(b) = s.biosphere(&c, year) {
                    species += b.species.len() as u32;
                    let h = b.has_human();
                    humans += u32::from(h);
                    assert!(!h || may, "a template implies may_have_humans");
                } else {
                    assert!(!may || minds(&c.planet, epoch_of(year)) > 0);
                }
            }
        }
        let share = f64::from(humans) / f64::from(species);
        assert!(share > 0.006 && share < 0.014, "{share} of {species}");
    }

    #[test]
    fn placement_is_replaceable() {
        let never = LifeService::new(LifeConfig { human_share: 1.0 }, Some(Box::new(Never))).unwrap();
        let always = LifeService::new(LifeConfig { human_share: 0.001 }, Some(Box::new(Always))).unwrap();
        for i in 0..80 {
            let c = earthlike(9, i);
            assert!(never.biosphere(&c, Y).is_none_or(|b| !b.has_human()));
            assert!(always.biosphere(&c, Y).is_none_or(|b| b.has_human()));
        }
        assert_eq!(Scaled::new(Uniform, 0.5).unwrap().scaled_share(0.01), 0.02);
        assert_eq!(Scaled::new(Uniform, 0.001).unwrap().scaled_share(0.5), 1.0);
        assert!(Scaled::new(Uniform, 0.0).is_err() && Scaled::new(Uniform, 1.5).is_err());
        assert!(Scaled::new(Uniform, 0.5).unwrap().id().starts_with("scaled(uniform/v1"));
        let r = earthlike(9, 3).planet;
        assert_eq!(Uniform.places(WorldSeed(9), &r, 1, 0, 0.5), Uniform.places(WorldSeed(9), &r, 1, 0, 0.5));
        assert!(!Uniform.places(WorldSeed(9), &r, 1, 0, 0.0));
    }

    #[test]
    fn founder_and_genesis() {
        let s = svc(0.01);
        let c = earthlike(1, 1);
        let f = s.founder_biosphere(&c, Y).unwrap();
        assert!(f.genesis && f.shares == vec![1.0] && f.species == vec![human_profile()]);
        let mut heavy = c.clone();
        heavy.gravity_g = 1.9;
        assert_eq!(s.founder_biosphere(&heavy, Y), Err(CosmosError::FounderUnfit));
        // Genesis: always some biosphere, marked as genesis, valid.
        let spec = GenesisSpec::default();
        for i in 0..80 {
            let c = earthlike(13, i);
            let g = s.genesis_biosphere(&c, &spec, Y).unwrap();
            assert!(g.genesis && !g.species.is_empty() && g.check().is_ok());
            if let Some(natural) = s.biosphere(&c, Y) {
                assert_eq!(g.species, natural.species);
            } else {
                assert!(g.has_human(), "an Earth-like world without minds is founded by the template");
            }
            let lead = lead_of(&g).unwrap();
            let body = Life::genesis_body(&s, lead, &spec, Stream::root(WorldSeed(13)).sub(i)).unwrap();
            assert!(body.check().is_ok() && body.stage == LifeStage::Adult && body.phase == 2);
            assert_eq!(body.species_id, lead.species_id);
        }
        // A world the template cannot live on gets a native species.
        let mut hot = earthlike(13, 2);
        hot.t_surface_k = 273.15 + 50.0;
        let g = s.genesis_biosphere(&hot, &spec, Y).unwrap();
        assert!(!g.has_human() && !g.species.is_empty());
        // An explicit request for the template wins.
        let asked = GenesisSpec { species: Some(HUMAN_ID), sex: Some(Sex::Male), age_years: Some(31.0), ..GenesisSpec::default() };
        let g = s.genesis_biosphere(&hot, &asked, Y).unwrap();
        assert!(g.has_human());
        let body = Life::genesis_body(&s, &human_profile(), &asked, Stream::root(WorldSeed(1))).unwrap();
        assert_eq!((body.sex, body.age_years, body.species_id), (Sex::Male, 31.0, HUMAN_ID));
        // A non-finite year is an error, not year 0.
        assert!(s.genesis_biosphere(&c, &spec, f64::NAN).is_err());
        assert!(Life::genesis_biosphere(&s, &c, &spec, CosmicYear(f64::INFINITY)).is_err());
    }

    #[test]
    fn bodies_from_profiles() {
        let s = svc(0.01);
        let h = human_profile();
        let rng = Stream::root(WorldSeed(2)).domain(YOUNG_BODY_DOMAIN);
        for i in 0..100u64 {
            let b = s.young_body(&h, rng.sub(i));
            assert_eq!(b, s.young_body(&h, rng.sub(i)));
            assert!(b.phase == 0 && b.span_years > b.age_years && b.check().is_ok());
        }
        let ages = [0.0, 3.0, 8.0, 12.0, 15.0, 18.0, 40.0];
        let dev: Vec<f64> = ages.iter().map(|a| s.body_facts(&h, *a).unwrap().imprint).collect();
        assert!(dev[0] == 0.0 && dev[5] == 1.0 && dev[6] == 1.0 && dev.windows(2).all(|w| w[0] <= w[1]));
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(s.body_facts(&h, bad).is_err() && s.brain_power(&h, bad).is_err());
        }
        assert!(s.brain_power(&h, 2.0).unwrap() < s.brain_power(&h, 30.0).unwrap());
        assert_eq!(s.brain_power(&h, 30.0).unwrap(), 1.0);
        // A fake template is not treated as the template.
        let fake = SpeciesProfile { lifespan_y: 71.0, ..h.clone() };
        assert!(!s.body_facts(&fake, 20.0).unwrap().is_human);
        assert!(s.body_facts(&h, 20.0).unwrap().is_human);
        // Other species: young bodies are younger than maturity.
        let c = (0..200).map(|i| earthlike(31, i)).find(|c| svc(0.0).biosphere(c, Y).is_some()).unwrap();
        let bio = svc(0.0).biosphere(&c, Y).unwrap();
        for p in &bio.species {
            for i in 0..50u64 {
                let b = s.young_body(p, rng.sub(i));
                assert!(b.age_years < p.maturity_y && b.span_years > b.age_years);
            }
            let full = svc(0.0).species(&c, Y, p.species_id).expect("the full record exists");
            assert_eq!(full.profile(), *p);
        }
        // The port reports a bad age instead of answering for age 0.
        assert!(matches!(Life::body_facts(&s, &h, WorldSeed(1), f64::NAN), Err(PortError::BadArg(_))));
        assert!(matches!(Life::brain_power(&s, &h, -1.0), Err(PortError::BadArg(_))));
    }

    #[test]
    fn profiles_carry_mass_sexes_grip_and_cap() {
        let s = svc(0.0);
        let mut checked = 0;
        let mut odd_sexes = 0;
        for i in 0..200 {
            let c = earthlike(31, i);
            let Some(bio) = s.biosphere(&c, Y) else { continue };
            for p in bio.species.iter().filter(|p| !is_template(p)) {
                let full = s.species(&c, Y, p.species_id).unwrap();
                assert!(p.check().is_ok(), "{:?}", p.errors());
                assert_eq!((p.mass_kg, p.manipulator, p.tech_cap), (full.mass_kg, full.grip, full.tech_cap));
                assert_eq!(SexSystem::from_contract(p.sex_system), full.sex_system);
                // A profile alone gives what the full record gives: no registry, no estimate.
                for age in [0.5 * full.teen_y, full.adult_y, 0.9 * full.life_y] {
                    assert_eq!(s.brain_power(p, age).unwrap(), biology::brain_power(&full, Some(age)));
                }
                for k in 0..8u64 {
                    let rng = Stream::root(WorldSeed(5)).sub(("young", i, k));
                    assert_eq!(s.young_body(p, rng), biology::young_body(&full, rng).to_contract(&Timing::of(&full)));
                    assert_eq!(svc(0.0).young_body(p, rng), s.young_body(p, rng), "the same in a fresh service");
                    let adult = biology::draw_body(&full, Phase::Adult, rng).to_contract(&Timing::of(&full));
                    assert_eq!(s.genesis_body_of(p, &GenesisSpec::default(), rng).unwrap(), adult);
                }
                // A requested sex: a species whose sexes cannot map onto it is refused.
                let male = GenesisSpec { sex: Some(Sex::Male), age_years: Some(full.adult_y + 1.0), ..GenesisSpec::default() };
                let got = s.genesis_body_of(p, &male, Stream::root(WorldSeed(5)));
                if full.sexes.len() >= 2 {
                    let g = got.unwrap();
                    assert_eq!((g.sex, g.age_years), (Sex::Male, full.adult_y + 1.0));
                } else {
                    odd_sexes += 1;
                    assert!(got.is_err(), "{:?} has no male body", full.sex_system);
                }
                checked += 1;
            }
        }
        assert!(checked > 50 && odd_sexes > 0, "{checked} {odd_sexes}");
        // The template: the human mass, two sexes, full grip, cap 16.
        let h = human_profile();
        assert_eq!((h.mass_kg, h.sex_system, h.manipulator, h.tech_cap), (70.0, we_contracts::scales::SexSystem::Two, 1.0, 16));
        assert_eq!(human().profile(), h);
    }

    #[test]
    fn brain_power_follows_the_profile_mass() {
        let s = svc(0.0);
        let h = human_profile();
        let heavy = SpeciesProfile { species_id: SpeciesId(99), is_human: false, mass_kg: 70.0 * 16.0, ..h.clone() };
        let same_life_light = SpeciesProfile { species_id: SpeciesId(98), is_human: false, mass_kg: 70.0 / 16.0, ..h.clone() };
        let adult = 40.0;
        assert_eq!(s.brain_power(&h, adult).unwrap(), 1.0);
        assert!((s.brain_power(&heavy, adult).unwrap() - 2.0).abs() < 1e-12);
        assert!((s.brain_power(&same_life_light, adult).unwrap() - 0.5).abs() < 1e-12);
        assert!(s.brain_power(&SpeciesProfile { mass_kg: 0.0, ..heavy }, adult).is_err());
    }

    #[test]
    fn vents_change_aquatic_caps() {
        let s = svc(0.0);
        let mut found = false;
        for i in 0..300 {
            let mut c = earthlike(17, i);
            c.sea_fraction = 0.95;
            c.land_fraction = 0.05;
            let Some(plain) = s.build(&c, epoch_of(Y)) else { continue };
            let vented_c = PlanetConditions { hydrothermal_vents: true, ..c.clone() };
            let vented = s.build(&vented_c, epoch_of(Y)).unwrap();
            assert!(plain.species.iter().all(|x| x.tech_cap == 0));
            if vented.species.iter().any(|x| x.tech_cap == 2) {
                found = true;
                // The port path sees the vents through the conditions alone.
                let port = Life::biosphere(&s, &vented_c, CosmicYear(Y)).unwrap().unwrap();
                assert!(port.species.iter().any(|p| p.tech_cap == 2));
                assert_eq!(s.species_list(&vented_c, Y), vented.species);
                assert_eq!(s.species_list(&c, Y), plain.species);
            }
        }
        assert!(found);
    }

    #[test]
    fn genesis_bodies_are_pure_in_their_arguments() {
        let s = svc(0.01);
        let rng = Stream::root(WorldSeed(3)).sub(1u64);
        let mut hot = earthlike(13, 2);
        hot.t_surface_k = 273.15 + 50.0;
        let g = s.genesis_biosphere(&hot, &GenesisSpec::default(), Y).unwrap();
        assert!(!g.has_human());
        let native = lead_of(&g).unwrap();
        let before = Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap();
        assert_eq!(before.species_id, native.species_id);
        // Other genesis calls in between do not change the answer, nor does another service.
        s.genesis_biosphere(&earthlike(13, 1), &GenesisSpec::default(), Y).unwrap();
        assert_eq!(Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap(), before);
        assert_eq!(Life::genesis_body(&svc(0.01), native, &GenesisSpec::default(), rng).unwrap(), before);
        let human = Life::genesis_body(&s, &human_profile(), &GenesisSpec::default(), rng).unwrap();
        assert_eq!(human.species_id, HUMAN_ID);
        let bad_age = GenesisSpec { age_years: Some(f64::NAN), ..GenesisSpec::default() };
        assert!(Life::genesis_body(&s, native, &bad_age, rng).is_err());
    }
}
