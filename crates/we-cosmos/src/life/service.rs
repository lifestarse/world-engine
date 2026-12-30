//! The life service (s03 3.32, 4.2): the biosphere of a planet at a year, template placement,
//! bodies, and the `Life` port.

use super::biology::{self, Timing};
use super::species::*;
use super::tables::*;
use crate::address;
use crate::error::{CosmosError, CosmosResult};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};
use we_contracts::error::{PortError, PortResult};
use we_contracts::fight::SpeciesCard;
use we_contracts::genesis::{can_use_fire, GenesisSpec, TechTier};
use we_contracts::keys::SpeciesId;
use we_contracts::ports::Life;
use we_contracts::scales::Sex;
use we_contracts::validate::Record;
use we_contracts::world::{
    Biosphere, BodyDraft, BodyFacts, CosmicYear, LifeConfig, PlanetConditions, PlanetRef,
    SpeciesProfile,
};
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
        Stream::root(seed)
            .domain(HUMAN_PLACE_DOMAIN)
            .sub(r.path)
            .unit((epoch, slot))
            < share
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
        self.base
            .places(seed, r, epoch, slot, self.scaled_share(share))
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

/// Conditions the life model may answer for: a valid record without a non-finite number anywhere
/// (the record rules leave the years of the life window unchecked).
fn check_conditions(c: &PlanetConditions) -> CosmosResult<()> {
    c.check()?;
    c.try_fingerprint()
        .map(drop)
        .map_err(|_| CosmosError::BadArg("planet conditions hold a non-finite number"))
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
    pub fn new(
        config: LifeConfig,
        placement: Option<Box<dyn Placement>>,
    ) -> CosmosResult<LifeService> {
        if !(config.human_share >= 0.0 && config.human_share <= 1.0) {
            return Err(CosmosError::Life("human_share must be in [0, 1]"));
        }
        Ok(LifeService {
            config,
            placement: placement.unwrap_or_else(|| Box::new(Uniform)),
            cache: Mutex::new(Lru::new(4096)),
        })
    }

    pub fn config(&self) -> &LifeConfig {
        &self.config
    }

    pub fn placement_id(&self) -> String {
        self.placement.id()
    }

    /// The first of these places whose kind is the template. It keeps the place as long as any kind does.
    fn template_slot(&self, r: &PlanetRef, epoch: i64, count: u32) -> Option<u32> {
        if self.config.human_share <= 0.0 {
            return None;
        }
        (0..count).find(|s| {
            let kind = kind_epoch(r, epoch, *s);
            self.placement
                .places(r.seed, r, kind, *s, self.config.human_share)
        })
    }

    /// False guarantees that no biosphere of the planet in that year's epoch holds the template
    /// (a cheap pre-filter before generating the planet: it asks for the most kinds a planet can feed, and not whether
    /// it has minds at all, which only the history of its life tells). The ref is trusted; the port checks it.
    pub fn may_have_humans(&self, r: &PlanetRef, year: f64) -> bool {
        if !year.is_finite() {
            return false;
        }
        let epoch = epoch_of(year);
        self.template_slot(r, epoch, MINDS_MOST).is_some()
    }

    /// Build the species of an epoch (memoized on the conditions and the epoch). The planet's
    /// hydrothermal vents come from `c.hydrothermal_vents` (s03 8.10). Conditions with a non-finite
    /// number have no canonical fingerprint, so they are built without the memo: a shared key would
    /// give one planet the species of another. The port refuses them.
    pub fn build(&self, c: &PlanetConditions, epoch: i64) -> Option<Arc<BiosphereBuild>> {
        let Ok(print) = c.try_fingerprint() else {
            return self.build_uncached(c, epoch, false).map(Arc::new);
        };
        let key = (print, epoch);
        if let Some(hit) = lock(&self.cache).get(&key) {
            return hit.clone();
        }
        let built = self.build_uncached(c, epoch, false).map(Arc::new);
        lock(&self.cache).insert(key, built.clone());
        built
    }

    fn build_uncached(
        &self,
        c: &PlanetConditions,
        epoch: i64,
        force_one: bool,
    ) -> Option<BiosphereBuild> {
        let r = &c.planet;
        let live = c
            .minds_from
            .is_some_and(|from| mind_kind(r, from.0, epoch, 0).is_some());
        let count = match live {
            true => mind_places(c),
            false => u32::from(force_one),
        };
        if count == 0 {
            return None;
        }
        let world = world_of(r);
        let card = biocard(c);
        let slot_h = if human_can_live(c) {
            self.template_slot(r, epoch, count)
        } else {
            None
        };
        // Who thinks on land lives off what grows on land, who thinks in the water off the rest.
        let food = |aquatic: bool| {
            if aquatic {
                c.growth_kg_yr - c.land_growth_kg_yr
            } else {
                c.land_growth_kg_yr
            }
        };
        let fits: Vec<&PlanRow> = PLANS
            .iter()
            .filter(|p| food(p.is_aquatic()) > 0.0 && plan_can_live(p, &card, c))
            .collect();
        let on_land = fits.iter().any(|p| !p.is_aquatic());
        // Each place has its own body plans for good, so a new kind in one place does not change its neighbours.
        let by_lot = Stream::root(r.seed).domain(LIFE_PLAN_DOMAIN).sub(world);
        let mut species: Vec<Arc<Species>> = Vec::new();
        let mut weights: Vec<f64> = Vec::new();
        for slot in 0..count {
            if Some(slot) == slot_h {
                species.push(Arc::new(human()));
                weights.push(food(false));
                continue;
            }
            let kind = kind_epoch(r, epoch, slot);
            // The first species is not aquatic where the land feeds one; the others are of other plans.
            let mut pool: Vec<&PlanRow> = fits
                .iter()
                .copied()
                .filter(|p| slot > 0 || !on_land || !p.is_aquatic())
                .collect();
            pool.sort_by_key(|p| (by_lot.u64(p.plan as u64), p.plan));
            let own: Vec<&PlanRow> = pool
                .iter()
                .copied()
                .filter(|p| {
                    by_lot.below(("place", p.plan as u64), u64::from(count)) == u64::from(slot)
                })
                .collect();
            let pool = if own.is_empty() { pool } else { own };
            // Kinds spring from each other and keep the plan; after a great dying others take the place.
            let pick = by_lot.sub((line_epoch(r, epoch), slot));
            let Some(row) = pool
                .into_iter()
                .min_by_key(|p| (pick.u64(p.plan as u64), p.plan))
            else {
                continue;
            };
            let sp = make_species(r.seed, world, kind, slot, row, &card, c.hydrothermal_vents);
            weights.push(sp.abundance * food(row.is_aquatic()));
            species.push(Arc::new(sp));
        }
        // A species without food is not part of the biosphere.
        let keep: Vec<usize> = (0..species.len()).filter(|i| weights[*i] > 0.0).collect();
        let species: Vec<Arc<Species>> = keep.iter().map(|i| species[*i].clone()).collect();
        let weights: Vec<f64> = keep.iter().map(|i| weights[*i]).collect();
        let shares = shares_of(&weights)?;
        let profiles = species.iter().map(|s| s.profile()).collect();
        Some(BiosphereBuild {
            epoch,
            species,
            profiles,
            shares,
        })
    }

    fn window_open(c: &PlanetConditions, year: f64) -> bool {
        let Some(from) = c.minds_from else {
            return false;
        };
        c.has_life && year.is_finite() && year >= from.0 && c.life_until.is_none_or(|u| year <= u.0)
    }

    /// The biosphere at a year; None = no minds.
    pub fn biosphere(&self, c: &PlanetConditions, year: f64) -> Option<Biosphere> {
        if !LifeService::window_open(c, year) {
            return None;
        }
        let b = self.build(c, epoch_of(year))?;
        Some(Biosphere {
            planet: c.planet.clone(),
            epoch: b.epoch,
            year: CosmicYear(year),
            species: b.profiles.clone(),
            shares: b.shares.clone(),
            genesis: false,
        })
    }

    /// The template alone, shares (1.0); it asks nothing about the planet.
    fn template_only(c: &PlanetConditions, year: f64) -> Biosphere {
        Biosphere {
            planet: c.planet.clone(),
            epoch: epoch_of(year),
            year: CosmicYear(year),
            species: vec![human_profile()],
            shares: vec![1.0],
            genesis: true,
        }
    }

    /// The founder biosphere: the template only, shares (1.0). Refused where the template cannot live.
    pub fn founder_biosphere(&self, c: &PlanetConditions, year: f64) -> CosmosResult<Biosphere> {
        if !year.is_finite() {
            return Err(CosmosError::Life("year must be finite"));
        }
        if !human_can_live(c) {
            return Err(CosmosError::FounderUnfit);
        }
        Ok(LifeService::template_only(c, year))
    }

    /// [NEW] The biosphere a genesis starts from (DECISIONS.md: no canon, "species None = the lead
    /// sapient species of the biosphere"). The natives are the natural biosphere of the year or,
    /// when a great dying has emptied the places for it, the species that would hold the first of them.
    /// * The template is requested (by id or by the Earth preset): the natural biosphere when it
    ///   holds the template, else the template alone, whatever the planet.
    /// * Another species is requested: the natives, which must hold it (`MissingSpecies`).
    /// * No request: the natural biosphere, else the founder biosphere, else the natives; a planet
    ///   that has none of them is `FounderUnfit`. A time of metal is asked of natives of whom one can
    ///   have fire; where none can, founders come.
    ///
    /// A non-finite year and invalid conditions are errors.
    pub fn genesis_biosphere(
        &self,
        c: &PlanetConditions,
        spec: &GenesisSpec,
        year: f64,
    ) -> CosmosResult<Biosphere> {
        if !year.is_finite() {
            return Err(CosmosError::Life("year must be finite"));
        }
        check_conditions(c)?;
        // The society engine places the home for the same species (`GenesisSpec::wanted_species`).
        let wanted = spec.wanted_species();
        let natural = self
            .biosphere(c, year)
            .map(|b| Biosphere { genesis: true, ..b });
        let grown = || {
            // Bodies that could bear a mind are asked for: cells alone grow no natives.
            let b = (c.has_life && c.minds_from.is_some())
                .then(|| self.build_uncached(c, epoch_of(year), true))
                .flatten()?;
            Some(Biosphere {
                planet: c.planet.clone(),
                epoch: b.epoch,
                year: CosmicYear(year),
                species: b.profiles,
                shares: b.shares,
                genesis: true,
            })
        };
        let air = c.sea_level();
        let fires =
            |p: &SpeciesProfile| can_use_fire(p.fire, p.habitat, air.o2_bar, air.pressure_bar);
        match (wanted, natural) {
            (Some(HUMAN_ID), natural) => Ok(natural
                .filter(|b| b.species(HUMAN_ID).is_some())
                .unwrap_or_else(|| LifeService::template_only(c, year))),
            (Some(id), natural) => natural
                .or_else(grown)
                .filter(|b| b.species(id).is_some())
                .ok_or(CosmosError::MissingSpecies(id)),
            (None, Some(b))
                if spec.tech == TechTier::Neolithic || b.species.iter().any(|p| fires(p)) =>
            {
                Ok(b)
            }
            // The world is asked for at a time of metal, and no native can have come to it.
            (None, Some(b)) => Ok(self.founder_biosphere(c, year).unwrap_or(b)),
            (None, None) => self
                .founder_biosphere(c, year)
                .or_else(|unfit| grown().ok_or(unfit)),
        }
    }

    /// The audit record of a biosphere (s03 4.3).
    pub fn resolved(&self, b: &Biosphere) -> BiosphereResolved {
        BiosphereResolved {
            planet: b.planet.clone(),
            epoch: b.epoch,
            species_ids: b.species.iter().map(|s| s.species_id).collect(),
            placement_id: self.placement_id(),
        }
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
        self.build(c, epoch_of(year))
            .map(|b| b.species.clone())
            .unwrap_or_default()
    }

    /// Facts about a body of a profile at an age (development is the Python "imprint"). Like every
    /// method on a profile, it refuses an invalid one.
    pub fn body_facts(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<BodyFacts> {
        p.check()?;
        let age = biology::check_age(age_years)?;
        let t = timing_of(p);
        Ok(BodyFacts {
            species_id: p.species_id,
            is_human: t.template,
            solo_mind: p.solo_mind,
            imprint: t.development(age),
            age_years: age,
        })
    }

    /// A young body of a profile, drawn from the species' own sexes (the profile carries its sex
    /// system).
    pub fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> CosmosResult<BodyDraft> {
        profile_body(p, Phase::Immature, None, None, rng)
    }

    /// Brain power of a profile at an age ([`biology::brain_power`] with the profile's own mass).
    pub fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> CosmosResult<f64> {
        p.check()?;
        let age = biology::check_age(age_years)?;
        Ok(biology::brain_power(
            p.mass_kg,
            timing_of(p).maturity(Some(age)),
        ))
    }

    /// A genesis body of a profile: sex and age from the spec when given, else an adult drawn
    /// from the stream. A requested contract sex picks the first sex of the species whose index
    /// parity maps onto it (the contract only knows Female/Male); a species with no such body
    /// sex is an error. A requested age must be finite and not negative;
    /// the span is then the one of s03 3.33 for a body of that age (see `profile_body`).
    pub fn genesis_body_of(
        &self,
        p: &SpeciesProfile,
        spec: &GenesisSpec,
        rng: Stream,
    ) -> CosmosResult<BodyDraft> {
        let age = spec.age_years.map(biology::check_age).transpose()?;
        let sex = match spec.sex {
            Some(want) => {
                let parity = usize::from(want == Sex::Male);
                Some(
                    (0..profile_sexes(p).len())
                        .find(|i| i % 2 == parity)
                        .ok_or(CosmosError::Life(
                            "the species has no body of the requested sex",
                        ))?,
                )
            }
            None => None,
        };
        profile_body(p, Phase::Adult, sex, age, rng)
    }
}

/// The sexes of a profile's species, in the species' order (the template: female, male).
pub fn profile_sexes(p: &SpeciesProfile) -> &'static [SexName] {
    sexes_of(p.sex_system)
}

/// Timing of a profile (the template uses the human bands). For a generated species it equals
/// `Timing::of` of the full record (same teen and old rules).
pub fn timing_of(p: &SpeciesProfile) -> Timing {
    if is_template(p) {
        Timing::of(&HUMAN)
    } else {
        Timing::of_profile(p.maturity_y, p.lifespan_y)
    }
}

/// What a body of this species and age can do in a fight (s10 2.8), by the Run and Swim rules of
/// `biology::can`. The profile has no stage names, so a dormant stage (a pupa) is not known here.
pub fn species_card(p: &SpeciesProfile, age: f64) -> SpeciesCard {
    let t = timing_of(p);
    let m = t.maturity(Some(age));
    SpeciesCard {
        run: p.run
            && m >= biology::RUN_MATURITY
            && HUMAN_SPEED * p.pace * biology::pace_share(&t, age) >= biology::RUN_SPEED,
        swim: p.swim
            && (p.habitat == we_contracts::scales::Habitat::Water || m >= biology::SWIM_MATURITY),
    }
}

/// A body of a profile; deterministic in the stream (draws "age", "span", "rest", "sex").
/// `sex` = an index into the species' sexes, `age` = years (each drawn when None). A requested age
/// has the span of s03 3.33 `genesis_body_of`: the species' life, or a year more than an age past it (so
/// the body is alive), never the span drawn for another age.
fn profile_body(
    p: &SpeciesProfile,
    phase: Phase,
    sex: Option<usize>,
    age: Option<f64>,
    rng: Stream,
) -> CosmosResult<BodyDraft> {
    p.check()?;
    let t = timing_of(p);
    let (age, span) = match age {
        Some(a) => (a, t.life_y.max(a + 1.0)),
        None => biology::body_years(
            &t,
            phase,
            rng.unit("age"),
            rng.unit("span"),
            rng.unit("rest"),
        ),
    };
    let sex_index =
        sex.unwrap_or_else(|| biology::sex_index(profile_sexes(p).len(), rng.unit("sex")));
    Ok(biology::body_draft(p.species_id, &t, age, span, sex_index))
}

fn finite_year(year: CosmicYear) -> Result<f64, PortError> {
    if year.0.is_finite() {
        Ok(year.0)
    } else {
        Err(PortError::BadArg(format!("year {} is not finite", year.0)))
    }
}

/// The port: a path outside the tree is `BadAddress`, a forged ref is `ForgedRef`, and an invalid
/// record, year or age is `BadArg`; none of them is answered.
impl Life for LifeService {
    fn may_have_humans(&self, r: &PlanetRef, year: CosmicYear) -> PortResult<bool> {
        // The draws hash the path alone, so a planet that does not exist would get an answer too.
        address::check_ref(r)?;
        Ok(LifeService::may_have_humans(self, r, finite_year(year)?))
    }
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> PortResult<Option<Biosphere>> {
        address::check_ref(&c.planet)?;
        check_conditions(c)?;
        Ok(LifeService::biosphere(self, c, finite_year(year)?))
    }
    fn genesis_biosphere(
        &self,
        c: &PlanetConditions,
        spec: &GenesisSpec,
        year: CosmicYear,
    ) -> PortResult<Biosphere> {
        address::check_ref(&c.planet)?;
        Ok(LifeService::genesis_biosphere(self, c, spec, year.0)?)
    }
    fn body_facts(
        &self,
        p: &SpeciesProfile,
        _seed: WorldSeed,
        age_years: f64,
    ) -> PortResult<BodyFacts> {
        Ok(LifeService::body_facts(self, p, age_years)?)
    }
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> PortResult<BodyDraft> {
        Ok(LifeService::young_body(self, p, rng)?)
    }
    fn genesis_body(
        &self,
        p: &SpeciesProfile,
        spec: &GenesisSpec,
        rng: Stream,
    ) -> PortResult<BodyDraft> {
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
    use we_contracts::world::LifeStage;

    fn svc(share: f64) -> LifeService {
        LifeService::new(LifeConfig { human_share: share }, None).unwrap()
    }
    const Y: f64 = 5.0e9;

    #[test]
    fn config_is_required_and_checked() {
        assert!(LifeService::new(LifeConfig { human_share: 1.5 }, None).is_err());
        assert!(LifeService::new(
            LifeConfig {
                human_share: f64::NAN
            },
            None
        )
        .is_err());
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
            let Some(b) = s.biosphere(&earthlike(2, i), Y) else {
                continue;
            };
            with += 1;
            assert_eq!(b.species.len(), b.shares.len());
            assert!(b.shares.iter().all(|x| *x > 0.0));
            assert!((b.shares.iter().sum::<f64>() - 1.0).abs() < 1e-12);
            let ids: std::collections::BTreeSet<_> =
                b.species.iter().map(|x| x.species_id).collect();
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
        let c = (0..50)
            .map(|i| earthlike(6, i))
            .find(|c| s.biosphere(c, Y).is_some())
            .expect("some world has minds");
        assert!(s
            .biosphere(
                &PlanetConditions {
                    has_life: false,
                    ..c.clone()
                },
                Y
            )
            .is_none());
        assert!(s
            .biosphere(
                &PlanetConditions {
                    minds_from: None,
                    ..c.clone()
                },
                Y
            )
            .is_none());
        assert!(s.biosphere(&c, 3.9e9).is_none(), "before minds");
        assert!(s.biosphere(&c, 9.1e9).is_none(), "after life ends");
        assert!(s.biosphere(&c, f64::NAN).is_none());
        assert!(s.species_list(&c, 3.9e9).is_empty());
        assert_eq!(
            s.species_list(&c, Y).len(),
            s.biosphere(&c, Y).unwrap().species.len()
        );
        // The port reports a bad year: `Ok(None)` would say "no minds".
        let c = PlanetConditions {
            planet: ref_at(6, c.planet.path),
            ..c
        };
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                matches!(
                    Life::biosphere(&s, &c, CosmicYear(bad)),
                    Err(PortError::BadArg(_))
                ),
                "{bad}"
            );
        }
        assert_eq!(
            Life::biosphere(&s, &c, CosmicYear(Y)).unwrap(),
            s.biosphere(&c, Y)
        );
        assert_eq!(Life::biosphere(&s, &c, CosmicYear(3.9e9)), Ok(None));
    }

    /// The ref the address tree gives to a path (`earthlike` has made-up planet ids).
    fn ref_at(seed: u64, path: [i64; 5]) -> PlanetRef {
        let planet_id = address::planet_id(WorldSeed(seed), &address::path_from_i64(path).unwrap());
        PlanetRef {
            seed: WorldSeed(seed),
            path,
            planet_id,
        }
    }

    /// `earthlike` with the ref the address tree gives to its path, as the port wants it.
    fn addressed(seed: u64, i: i64) -> PlanetConditions {
        let c = earthlike(seed, i);
        PlanetConditions {
            planet: ref_at(seed, c.planet.path),
            ..c
        }
    }

    #[test]
    fn the_biosphere_ports_refuse_bad_refs() {
        let s = svc(1.0);
        let (y, spec) = (CosmicYear(Y), GenesisSpec::default());
        let good = addressed(8, 3);
        assert!(
            Life::biosphere(&s, &good, y).is_ok()
                && Life::genesis_biosphere(&s, &good, &spec, y).is_ok()
        );
        let forged = PlanetRef {
            planet_id: we_core::id::PlanetId(good.planet.planet_id.0 + 1),
            ..good.planet.clone()
        };
        let negative = PlanetRef {
            path: [-1, 200, 3, 4, 99],
            ..good.planet.clone()
        };
        for (r, is_forged) in [
            (forged, true),
            (negative, false),
            (ref_at(8, [1, 2, 3, 4, 12]), false),
        ] {
            let c = PlanetConditions {
                planet: r.clone(),
                ..good.clone()
            };
            for e in [
                Life::biosphere(&s, &c, y).err(),
                Life::genesis_biosphere(&s, &c, &spec, y).err(),
            ] {
                let right = if is_forged {
                    e == Some(PortError::ForgedRef)
                } else {
                    matches!(e, Some(PortError::BadAddress(_)))
                };
                assert!(right, "{r:?}: {e:?}");
            }
        }
    }

    #[test]
    fn non_finite_conditions_are_refused_and_never_share_a_memo_entry() {
        let s = svc(0.0);
        let (y, spec) = (CosmicYear(Y), GenesisSpec::default());
        let mut with = 0;
        for i in 0..60 {
            let c = addressed(11, i);
            let no_age = PlanetConditions {
                star_age_gyr: f64::NAN,
                ..c.clone()
            };
            // The record rules do not look at the life window; the port does.
            let no_window = PlanetConditions {
                minds_from: Some(CosmicYear(f64::NAN)),
                ..c.clone()
            };
            for bad in [&no_age, &no_window] {
                assert!(matches!(
                    Life::biosphere(&s, bad, y),
                    Err(PortError::BadArg(_))
                ));
                assert!(matches!(
                    Life::genesis_biosphere(&s, bad, &spec, y),
                    Err(PortError::BadArg(_))
                ));
            }
            // Life does not read the star's age: the inherent method gives each planet its own species.
            let own = s.biosphere(&c, Y);
            assert_eq!(s.biosphere(&no_age, Y), own);
            with += usize::from(own.is_some());
        }
        assert!(with > 10, "{with}");
    }

    #[test]
    fn an_invalid_profile_is_refused() {
        let s = svc(0.0);
        let good = SpeciesProfile {
            species_id: SpeciesId(99),
            is_human: false,
            ..human_profile()
        };
        let rng = Stream::root(WorldSeed(1));
        let spec = GenesisSpec::default();
        assert!(
            Life::brain_power(&s, &good, 40.0).is_ok() && Life::young_body(&s, &good, rng).is_ok()
        );
        // The message names the field and the rule, so three bad values of one field read differently.
        for (bad, field, rule) in [
            (
                SpeciesProfile {
                    maturity_y: f64::NAN,
                    ..good.clone()
                },
                "species.maturity_y",
                "not finite",
            ),
            (
                SpeciesProfile {
                    maturity_y: 0.0,
                    ..good.clone()
                },
                "species.maturity_y",
                "0 outside [0, ",
            ),
            (
                SpeciesProfile {
                    maturity_y: 80.0,
                    lifespan_y: 70.0,
                    ..good.clone()
                },
                "species.maturity_y",
                "maturity at or after the lifespan",
            ),
            (
                SpeciesProfile {
                    lifespan_y: f64::NAN,
                    ..good.clone()
                },
                "species.lifespan_y",
                "not finite",
            ),
            (
                SpeciesProfile {
                    mass_kg: f64::INFINITY,
                    ..good.clone()
                },
                "species.mass_kg",
                "not finite",
            ),
            (
                SpeciesProfile {
                    tech_cap: 17,
                    ..good.clone()
                },
                "species.tech_cap",
                "above the highest tech tier",
            ),
        ] {
            let refused = |e: Option<PortError>| {
                assert!(
                    matches!(&e, Some(PortError::BadArg(m)) if m.contains(field) && m.contains(rule)),
                    "{field}, {rule}: {e:?}"
                );
                let text = e.map(|e| e.to_string()).unwrap_or_default();
                assert_eq!(text.matches("bad argument").count(), 1, "{text}");
            };
            refused(Life::brain_power(&s, &bad, 40.0).err());
            refused(Life::body_facts(&s, &bad, WorldSeed(1), 40.0).err());
            refused(Life::young_body(&s, &bad, rng).err());
            refused(Life::genesis_body(&s, &bad, &spec, rng).err());
        }
        let capped = Life::brain_power(
            &s,
            &SpeciesProfile {
                tech_cap: 17,
                ..good
            },
            40.0,
        )
        .unwrap_err();
        assert_eq!(
            capped.to_string(),
            "bad argument: species.tech_cap: above the highest tech tier"
        );
    }

    #[test]
    fn invalid_conditions_are_refused_with_the_broken_rule() {
        let s = svc(0.0);
        let bad = PlanetConditions {
            o2_bar: 2.0,
            pressure_bar: 1.0,
            ..addressed(8, 3)
        };
        for e in [
            Life::biosphere(&s, &bad, CosmicYear(Y)).err(),
            Life::genesis_biosphere(&s, &bad, &GenesisSpec::default(), CosmicYear(Y)).err(),
        ] {
            assert_eq!(
                e,
                Some(PortError::BadArg(
                    "o2_bar: partial pressure above total".to_string()
                ))
            );
        }
    }

    #[test]
    fn the_human_filter_port_refuses_bad_refs_and_years() {
        let s = svc(1.0);
        let mut answers = [0u32; 2];
        for i in 0..100 {
            let r = ref_at(6, earthlike(6, i).planet.path);
            let got = Life::may_have_humans(&s, &r, CosmicYear(Y)).unwrap();
            assert_eq!(got, s.may_have_humans(&r, Y));
            answers[usize::from(got)] += 1;
            // `Ok(false)` guarantees no humans, so a planet that does not exist gets an error.
            let forged = PlanetRef {
                planet_id: we_core::id::PlanetId(r.planet_id.0 + 1),
                ..r.clone()
            };
            assert_eq!(
                Life::may_have_humans(&s, &forged, CosmicYear(Y)),
                Err(PortError::ForgedRef)
            );
            let negative = PlanetRef {
                path: [-1, 0, 0, 0, 0],
                ..r.clone()
            };
            assert!(matches!(
                Life::may_have_humans(&s, &negative, CosmicYear(Y)),
                Err(PortError::BadAddress(_))
            ));
            // No star has a planet 12: outside the tree even with the id its path hashes to.
            let outside = ref_at(6, [r.path[0], r.path[1], r.path[2], r.path[3], 12]);
            assert!(matches!(
                Life::may_have_humans(&s, &outside, CosmicYear(Y)),
                Err(PortError::BadAddress(_))
            ));
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                assert!(
                    matches!(
                        Life::may_have_humans(&s, &r, CosmicYear(bad)),
                        Err(PortError::BadArg(_))
                    ),
                    "{bad}"
                );
            }
        }
        assert!(answers[0] > 0 && answers[1] > 0, "{answers:?}");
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
                    assert_eq!(mind_kind(&c.planet, 4.0e9, epoch_of(year), 0), None);
                }
            }
        }
        let share = f64::from(humans) / f64::from(species);
        assert!(share > 0.006 && share < 0.014, "{share} of {species}");
    }

    #[test]
    fn placement_is_replaceable() {
        let never =
            LifeService::new(LifeConfig { human_share: 1.0 }, Some(Box::new(Never))).unwrap();
        let always =
            LifeService::new(LifeConfig { human_share: 0.001 }, Some(Box::new(Always))).unwrap();
        for i in 0..80 {
            let c = earthlike(9, i);
            assert!(never.biosphere(&c, Y).is_none_or(|b| !b.has_human()));
            assert!(always.biosphere(&c, Y).is_none_or(|b| b.has_human()));
        }
        assert_eq!(Scaled::new(Uniform, 0.5).unwrap().scaled_share(0.01), 0.02);
        assert_eq!(Scaled::new(Uniform, 0.001).unwrap().scaled_share(0.5), 1.0);
        assert!(Scaled::new(Uniform, 0.0).is_err() && Scaled::new(Uniform, 1.5).is_err());
        assert!(Scaled::new(Uniform, 0.5)
            .unwrap()
            .id()
            .starts_with("scaled(uniform/v1"));
        let r = earthlike(9, 3).planet;
        assert_eq!(
            Uniform.places(WorldSeed(9), &r, 1, 0, 0.5),
            Uniform.places(WorldSeed(9), &r, 1, 0, 0.5)
        );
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
        assert_eq!(
            s.founder_biosphere(&heavy, Y),
            Err(CosmosError::FounderUnfit)
        );
        // Genesis on a living Earth-like world: always some biosphere, marked as genesis, valid.
        let spec = GenesisSpec::default();
        for i in 0..80 {
            let c = earthlike(13, i);
            let g = s.genesis_biosphere(&c, &spec, Y).unwrap();
            assert!(g.genesis && !g.species.is_empty() && g.check().is_ok());
            if let Some(natural) = s.biosphere(&c, Y) {
                assert_eq!(g.species, natural.species);
            } else {
                assert!(
                    g.has_human(),
                    "an Earth-like world without minds is founded by the template"
                );
            }
            for p in &g.species {
                let body =
                    Life::genesis_body(&s, p, &spec, Stream::root(WorldSeed(13)).sub(i)).unwrap();
                assert!(body.check().is_ok() && body.stage == LifeStage::Adult && body.phase == 2);
                assert_eq!(body.species_id, p.species_id);
            }
        }
        // A world the template cannot live on gets a native species.
        let mut hot = earthlike(13, 2);
        hot.t_surface_k = 273.15 + 50.0;
        let g = s.genesis_biosphere(&hot, &spec, Y).unwrap();
        assert!(!g.has_human() && !g.species.is_empty());
        // An explicit request for the template wins.
        let asked = GenesisSpec {
            species: Some(HUMAN_ID),
            sex: Some(Sex::Male),
            age_years: Some(31.0),
            ..GenesisSpec::default()
        };
        let g = s.genesis_biosphere(&hot, &asked, Y).unwrap();
        assert!(g.has_human());
        let body =
            Life::genesis_body(&s, &human_profile(), &asked, Stream::root(WorldSeed(1))).unwrap();
        assert_eq!(
            (body.sex, body.age_years, body.species_id),
            (Sex::Male, 31.0, HUMAN_ID)
        );
        // A non-finite year is an error, not year 0.
        assert!(s.genesis_biosphere(&c, &spec, f64::NAN).is_err());
        let there = addressed(1, 1);
        assert!(Life::genesis_biosphere(&s, &there, &spec, CosmicYear(Y)).is_ok());
        assert!(matches!(
            Life::genesis_biosphere(&s, &there, &spec, CosmicYear(f64::INFINITY)),
            Err(PortError::BadArg(_))
        ));
    }

    /// Too hot for the template, not for every native plan.
    fn hot(c: PlanetConditions) -> PlanetConditions {
        PlanetConditions {
            t_surface_k: 273.15 + 50.0,
            ..c
        }
    }

    /// A planet without life (a valid record).
    fn lifeless(c: PlanetConditions) -> PlanetConditions {
        PlanetConditions {
            has_life: false,
            land_plants: false,
            growth_kg_yr: 0.0,
            land_growth_kg_yr: 0.0,
            biosphere_from: None,
            minds_from: None,
            life_until: None,
            ..c
        }
    }

    #[test]
    fn a_requested_species_is_on_the_planet_or_an_error() {
        let s = svc(0.0);
        let ask = |id| GenesisSpec {
            species: Some(id),
            ..GenesisSpec::default()
        };
        let nobody = SpeciesId(12345);
        let (mut natural, mut grown) = (0, 0);
        for i in 0..60 {
            let c = addressed(13, i);
            for c in [c.clone(), hot(c.clone()), lifeless(c.clone())] {
                assert_eq!(
                    s.genesis_biosphere(&c, &ask(nobody), Y),
                    Err(CosmosError::MissingSpecies(nobody))
                );
                let port = Life::genesis_biosphere(&s, &c, &ask(nobody), CosmicYear(Y));
                assert!(
                    matches!(&port, Err(PortError::BadArg(m)) if m.contains(&nobody.to_string())),
                    "{port:?}"
                );
            }
            // A native is found also in an epoch after a great dying, which has none of its own, and on a planet
            // that suits the template.
            let there = s.biosphere(&c, Y);
            *(if there.is_some() {
                &mut natural
            } else {
                &mut grown
            }) += 1;
            let native = s
                .build_uncached(&c, epoch_of(Y), true)
                .expect("an Earth-like world can grow minds");
            for p in &native.profiles {
                let g = s.genesis_biosphere(&c, &ask(p.species_id), Y).unwrap();
                assert!(g.genesis && g.check().is_ok(), "{:?}", g.errors());
                assert_eq!((&g.species, &g.shares), (&native.profiles, &native.shares));
            }
        }
        assert!(natural > 0 && grown > 0, "{natural} {grown}");
    }

    #[test]
    fn a_planet_nobody_can_live_on_has_no_genesis_biosphere() {
        let s = svc(1.0);
        let c = lifeless(addressed(13, 2));
        assert!(c.check().is_ok(), "{:?}", c.errors());
        let spec = GenesisSpec::default();
        assert_eq!(
            s.genesis_biosphere(&c, &spec, Y),
            Err(CosmosError::FounderUnfit)
        );
        assert!(matches!(
            Life::genesis_biosphere(&s, &c, &spec, CosmicYear(Y)),
            Err(PortError::Unavailable {
                what: "biosphere",
                ..
            })
        ));
        // Only an explicit request puts the template there.
        let asked = GenesisSpec {
            species: Some(HUMAN_ID),
            ..GenesisSpec::default()
        };
        assert_eq!(
            s.genesis_biosphere(&c, &asked, Y).unwrap().species,
            vec![human_profile()]
        );
    }

    #[test]
    fn bodies_from_profiles() {
        let s = svc(0.01);
        let h = human_profile();
        let rng = Stream::root(WorldSeed(2)).domain(YOUNG_BODY_DOMAIN);
        for i in 0..100u64 {
            let b = s.young_body(&h, rng.sub(i)).unwrap();
            assert_eq!(b, s.young_body(&h, rng.sub(i)).unwrap());
            assert!(b.phase == 0 && b.span_years > b.age_years && b.check().is_ok());
        }
        let ages = [0.0, 3.0, 8.0, 12.0, 15.0, 18.0, 40.0];
        let dev: Vec<f64> = ages
            .iter()
            .map(|a| s.body_facts(&h, *a).unwrap().imprint)
            .collect();
        assert!(
            dev[0] == 0.0 && dev[5] == 1.0 && dev[6] == 1.0 && dev.windows(2).all(|w| w[0] <= w[1])
        );
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(s.body_facts(&h, bad).is_err() && s.brain_power(&h, bad).is_err());
        }
        assert!(s.brain_power(&h, 2.0).unwrap() < s.brain_power(&h, 30.0).unwrap());
        assert_eq!(s.brain_power(&h, 30.0).unwrap(), 1.0);
        // A fake template is not treated as the template.
        let fake = SpeciesProfile {
            lifespan_y: 71.0,
            ..h.clone()
        };
        assert!(!s.body_facts(&fake, 20.0).unwrap().is_human);
        assert!(s.body_facts(&h, 20.0).unwrap().is_human);
        // Other species: young bodies are younger than maturity.
        let c = (0..200)
            .map(|i| earthlike(31, i))
            .find(|c| svc(0.0).biosphere(c, Y).is_some())
            .unwrap();
        let bio = svc(0.0).biosphere(&c, Y).unwrap();
        for p in &bio.species {
            for i in 0..50u64 {
                let b = s.young_body(p, rng.sub(i)).unwrap();
                assert!(b.age_years < p.maturity_y && b.span_years > b.age_years);
            }
            let full = svc(0.0)
                .species(&c, Y, p.species_id)
                .expect("the full record exists");
            assert_eq!(full.profile(), *p);
        }
        // The port reports a bad age instead of answering for age 0.
        assert!(matches!(
            Life::body_facts(&s, &h, WorldSeed(1), f64::NAN),
            Err(PortError::BadArg(_))
        ));
        assert!(matches!(
            Life::brain_power(&s, &h, -1.0),
            Err(PortError::BadArg(_))
        ));
    }

    #[test]
    fn profiles_carry_mass_sexes_grip_and_cap() {
        let s = svc(0.0);
        let mut checked = 0;
        let mut odd_sexes = 0;
        for i in 0..200 {
            let c = earthlike(31, i);
            let Some(bio) = s.biosphere(&c, Y) else {
                continue;
            };
            for p in bio.species.iter().filter(|p| !is_template(p)) {
                let full = s.species(&c, Y, p.species_id).unwrap();
                let sexes = sexes_of(full.sex_system);
                assert!(p.check().is_ok(), "{:?}", p.errors());
                assert_eq!(
                    (p.mass_kg, p.manipulator, p.tech_cap),
                    (full.mass_kg, full.grip, full.tech_cap)
                );
                assert_eq!(p.sex_system, full.sex_system);
                // A profile alone gives what the full record gives: no registry, no estimate.
                let t = Timing::of(&full);
                assert_eq!(timing_of(p), t);
                assert_eq!(profile_sexes(p), sexes);
                for age in [0.5 * full.teen_y, full.adult_y, 0.9 * full.life_y] {
                    assert_eq!(
                        s.brain_power(p, age).unwrap(),
                        biology::brain_power(full.mass_kg, biology::maturity(&full, Some(age)))
                    );
                }
                for k in 0..8u64 {
                    let rng = Stream::root(WorldSeed(5)).sub(("young", i, k));
                    let of_record = |phase| {
                        let (age, span) = biology::body_years(
                            &t,
                            phase,
                            rng.unit("age"),
                            rng.unit("span"),
                            rng.unit("rest"),
                        );
                        biology::body_draft(
                            full.id,
                            &t,
                            age,
                            span,
                            biology::sex_index(sexes.len(), rng.unit("sex")),
                        )
                    };
                    assert_eq!(s.young_body(p, rng).unwrap(), of_record(Phase::Immature));
                    assert_eq!(
                        svc(0.0).young_body(p, rng),
                        s.young_body(p, rng),
                        "the same in a fresh service"
                    );
                    assert_eq!(
                        s.genesis_body_of(p, &GenesisSpec::default(), rng).unwrap(),
                        of_record(Phase::Adult)
                    );
                }
                // A requested age: the whole body is the s03 3.33 body of that age, whatever the
                // stream holds (0.98 of the life is where a drawn span is often shorter).
                for age in [full.adult_y + 1.0, 0.98 * full.life_y, 1.5 * full.life_y] {
                    let span = full.life_y.max(age + 1.0);
                    for n in 0..8u64 {
                        let rng = Stream::root(WorldSeed(5)).sub(("aged", i, n));
                        for (k, sex) in [Sex::Female, Sex::Male]
                            .into_iter()
                            .enumerate()
                            .take(sexes.len())
                        {
                            let asked = GenesisSpec {
                                sex: Some(sex),
                                age_years: Some(age),
                                ..GenesisSpec::default()
                            };
                            assert_eq!(
                                s.genesis_body_of(p, &asked, rng).unwrap(),
                                biology::body_draft(full.id, &t, age, span, k)
                            );
                        }
                        let any_sex = GenesisSpec {
                            age_years: Some(age),
                            ..GenesisSpec::default()
                        };
                        let k = biology::sex_index(sexes.len(), rng.unit("sex"));
                        assert_eq!(
                            s.genesis_body_of(p, &any_sex, rng).unwrap(),
                            biology::body_draft(full.id, &t, age, span, k)
                        );
                    }
                }
                // A requested sex: a species whose sexes cannot map onto it is refused.
                let male = GenesisSpec {
                    sex: Some(Sex::Male),
                    age_years: Some(full.adult_y + 1.0),
                    ..GenesisSpec::default()
                };
                let got = s.genesis_body_of(p, &male, Stream::root(WorldSeed(5)));
                if sexes.len() >= 2 {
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
        assert_eq!(
            (h.mass_kg, h.sex_system, h.manipulator, h.tech_cap),
            (70.0, SexSystem::Two, 1.0, 16)
        );
        // Its requested age follows the same rule: the span is the species' life.
        for n in 0..32u64 {
            let asked = GenesisSpec {
                age_years: Some(60.0),
                ..GenesisSpec::default()
            };
            assert_eq!(
                s.genesis_body_of(&h, &asked, Stream::root(WorldSeed(5)).sub(n))
                    .unwrap()
                    .span_years,
                70.0
            );
        }
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            let asked = GenesisSpec {
                age_years: Some(bad),
                ..GenesisSpec::default()
            };
            assert!(
                s.genesis_body_of(&h, &asked, Stream::root(WorldSeed(5)))
                    .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_card_of_a_profile_is_that_of_the_record() {
        let s = svc(0.0);
        let (mut checked, mut unable) = (0, 0);
        for i in 0..200 {
            let c = earthlike(31, i);
            let Some(bio) = s.biosphere(&c, Y) else {
                continue;
            };
            for p in bio.species.iter().filter(|p| !is_template(p)) {
                let full = s.species(&c, Y, p.species_id).unwrap();
                let t = Timing::of(&full);
                for share in [0.1, 0.2, 0.3, 0.6, 1.0, 1.2] {
                    let age = share * full.adult_y;
                    // On the very limit the rounding of the record decides, which a profile does not know.
                    let on_limit = (full.speed * biology::pace_share(&t, age) - biology::RUN_SPEED)
                        .abs()
                        <= 0.0005;
                    if biology::is_dormant(&full, Some(age)) || on_limit {
                        continue;
                    }
                    let want = SpeciesCard {
                        run: biology::can(&full, Capability::Run, Some(age)).is_ok(),
                        swim: biology::can(&full, Capability::Swim, Some(age)).is_ok(),
                    };
                    assert_eq!(species_card(p, age), want, "{:?} at {age} years", full.plan);
                    checked += 1;
                    unable += usize::from(!want.run || !want.swim);
                }
            }
        }
        assert!(checked > 200 && unable > 0, "{checked} {unable}");
        let human = human_profile();
        assert_eq!(
            species_card(&human, 30.0),
            SpeciesCard {
                run: true,
                swim: true
            }
        );
        assert_eq!(
            species_card(&human, 1.0),
            SpeciesCard {
                run: false,
                swim: false
            }
        );
    }

    #[test]
    fn brain_power_follows_the_profile_mass() {
        let s = svc(0.0);
        let h = human_profile();
        let heavy = SpeciesProfile {
            species_id: SpeciesId(99),
            is_human: false,
            mass_kg: 70.0 * 16.0,
            ..h.clone()
        };
        let same_life_light = SpeciesProfile {
            species_id: SpeciesId(98),
            is_human: false,
            mass_kg: 70.0 / 16.0,
            ..h.clone()
        };
        let adult = 40.0;
        assert_eq!(s.brain_power(&h, adult).unwrap(), 1.0);
        assert!((s.brain_power(&heavy, adult).unwrap() - 2.0).abs() < 1e-12);
        assert!((s.brain_power(&same_life_light, adult).unwrap() - 0.5).abs() < 1e-12);
        assert!(s
            .brain_power(
                &SpeciesProfile {
                    mass_kg: 0.0,
                    ..heavy
                },
                adult
            )
            .is_err());
    }

    #[test]
    fn vents_change_aquatic_caps() {
        let s = svc(0.0);
        let mut found = false;
        for i in 0..300 {
            let mut c = addressed(17, i);
            c.sea_fraction = 0.95;
            c.land_fraction = 0.05;
            let Some(plain) = s.build(&c, epoch_of(Y)) else {
                continue;
            };
            let vented_c = PlanetConditions {
                hydrothermal_vents: true,
                ..c.clone()
            };
            let vented = s.build(&vented_c, epoch_of(Y)).unwrap();
            assert!(plain.species.iter().all(|x| x.tech_cap == 0));
            if vented.species.iter().any(|x| x.tech_cap == 2) {
                found = true;
                // The port path sees the vents through the conditions alone.
                let port = Life::biosphere(&s, &vented_c, CosmicYear(Y))
                    .unwrap()
                    .unwrap();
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
        let g = s
            .genesis_biosphere(&hot, &GenesisSpec::default(), Y)
            .unwrap();
        assert!(!g.has_human());
        let native = &g.species[0];
        let before = Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap();
        assert_eq!(before.species_id, native.species_id);
        // Other genesis calls in between do not change the answer, nor does another service.
        s.genesis_biosphere(&earthlike(13, 1), &GenesisSpec::default(), Y)
            .unwrap();
        assert_eq!(
            Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap(),
            before
        );
        assert_eq!(
            Life::genesis_body(&svc(0.01), native, &GenesisSpec::default(), rng).unwrap(),
            before
        );
        let human = Life::genesis_body(&s, &human_profile(), &GenesisSpec::default(), rng).unwrap();
        assert_eq!(human.species_id, HUMAN_ID);
        let bad_age = GenesisSpec {
            age_years: Some(f64::NAN),
            ..GenesisSpec::default()
        };
        assert!(Life::genesis_body(&s, native, &bad_age, rng).is_err());
    }
}
