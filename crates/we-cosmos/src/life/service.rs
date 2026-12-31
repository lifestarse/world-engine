//! The life service (s03 3.32, 4.2): the biosphere of a planet at a year,
//! bodies, and the `Life` port.

use super::biology::{self, Timing};
use super::flora::plants_of;
use super::species::*;
use super::tables::*;
use super::tree::{Ground, Tree};
use crate::address;
use crate::error::{CosmosError, CosmosResult};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};
use we_contracts::animals::Kinds;
use we_contracts::error::{PortError, PortResult};
use we_contracts::fight::SpeciesCard;
use we_contracts::genesis::{can_use_fire, GenesisSpec, PlanetPreset};
use we_contracts::keys::SpeciesId;
use we_contracts::plants::Flora;
use we_contracts::ports::Life;
use we_contracts::scales::Sex;
use we_contracts::validate::Record;
use we_contracts::world::{
    Biosphere, BodyDraft, BodyFacts, CosmicYear, PlanetConditions, PlanetRef, SpeciesProfile,
};
use we_core::canon::{Fingerprint, Hash128};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::Stream;
use we_core::store::Lru;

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
}

impl we_core::event::EventPayload for BiosphereResolved {
    const KIND: &'static str = "cosmos.biosphere_resolved";
    const AUDIENCE: we_core::event::Audience = we_core::event::Audience::Diagnostics;
}

/// Memo key: the conditions' fingerprint (vents included) and the epoch.
type Key = (Hash128, i64);

/// The life model of a world. Every answer is a function of its arguments (no call history, no side channel).
pub struct LifeService {
    cache: Mutex<Lru<Key, Option<Arc<BiosphereBuild>>>>,
    /// The trees of the last planets asked for, each as far as it was asked: a later epoch grows on from there.
    trees: Mutex<Lru<Hash128, Tree>>,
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

impl Default for LifeService {
    fn default() -> LifeService {
        LifeService::new()
    }
}

/// Can this species of the planet keep a fire: it has hands for it and the air feeds a flame.
pub fn keeps_fire(c: &PlanetConditions, p: &SpeciesProfile) -> bool {
    can_use_fire(p.fire, p.habitat, c.o2_bar, c.pressure_bar)
}

/// The species that think on a planet in an epoch: the branches of the tree of its life whose brain paid; None = nobody does.
pub fn minds_of(c: &PlanetConditions, epoch: i64) -> Option<BiosphereBuild> {
    // Nobody before the first minds: that is known without the tree.
    if epoch < epoch_of(c.minds_from?.0) {
        return None;
    }
    minds_in(&Tree::grown(Ground::of(c)?, epoch), c, epoch)
}

/// [`minds_of`] with a tree grown at least so far.
pub(crate) fn minds_in(tree: &Tree, c: &PlanetConditions, epoch: i64) -> Option<BiosphereBuild> {
    let kinds = tree.minds_at(epoch);
    // They share the planet as they share its food.
    let shares = shares_of(&kinds.iter().map(|k| k.kcal_yr).collect::<Vec<f64>>())?;
    let species: Vec<Arc<Species>> = kinds.iter().map(|k| Arc::new(make_species(k, c))).collect();
    let profiles = species.iter().map(|s| s.profile()).collect();
    Some(BiosphereBuild {
        epoch,
        species,
        profiles,
        shares,
    })
}

impl LifeService {
    pub fn new() -> LifeService {
        LifeService {
            cache: Mutex::new(Lru::new(4096)),
            trees: Mutex::new(Lru::new(16)),
        }
    }

    /// Build the species of an epoch (memoized on the conditions and the epoch). The planet's
    /// hydrothermal vents come from `c.hydrothermal_vents` (s03 8.10). Conditions with a non-finite
    /// number have no canonical fingerprint, so they are built without the memo: a shared key would
    /// give one planet the species of another. The port refuses them.
    pub fn build(&self, c: &PlanetConditions, epoch: i64) -> Option<Arc<BiosphereBuild>> {
        let Ok(print) = c.try_fingerprint() else {
            return minds_of(c, epoch).map(Arc::new);
        };
        let key = (print, epoch);
        if let Some(hit) = lock(&self.cache).get(&key) {
            return hit.clone();
        }
        let built = self.with_tree(c, print, epoch).map(Arc::new);
        lock(&self.cache).insert(key, built.clone());
        built
    }

    fn with_tree(
        &self,
        c: &PlanetConditions,
        print: Hash128,
        epoch: i64,
    ) -> Option<BiosphereBuild> {
        if epoch < epoch_of(c.minds_from?.0) {
            return None;
        }
        self.in_tree(c, print, epoch, |t| minds_in(t, c, epoch))?
    }

    /// Asks the tree of a planet, grown at least to the epoch. None = nothing ever moved there.
    fn in_tree<T>(
        &self,
        c: &PlanetConditions,
        print: Hash128,
        epoch: i64,
        ask: impl FnOnce(&Tree) -> T,
    ) -> Option<T> {
        let kept = lock(&self.trees).get(&print).cloned();
        let mut tree = match kept {
            Some(t) => t,
            None => Tree::grown(Ground::of(c)?, epoch),
        };
        tree.grow(epoch);
        let got = ask(&tree);
        lock(&self.trees).insert(print, tree);
        Some(got)
    }

    /// \[NEW\] The animals of a planet at a year, by name: the kinds of the tree of its life that do not think. Empty where
    /// nothing moves.
    pub fn animals(&self, c: &PlanetConditions, year: f64) -> Kinds {
        self.at_year(c, year, animals_of).unwrap_or_default()
    }

    /// \[NEW\] The plants of a planet at a year, by name: the green kinds of the same tree.
    pub fn plants(&self, c: &PlanetConditions, year: f64) -> Flora {
        self.at_year(c, year, |t| plants_of(t.greens(), t.ground()))
            .unwrap_or_default()
    }

    /// Asks the tree of a planet as it stands at the year. None = no life, or nothing ever moved there.
    fn at_year<T>(&self, c: &PlanetConditions, year: f64, ask: impl Fn(&Tree) -> T) -> Option<T> {
        let lives = c.has_life && year.is_finite() && c.life_until.is_none_or(|u| year <= u.0);
        let print = c.try_fingerprint().ok().filter(|_| lives)?;
        let epoch = epoch_of(year);
        // A tree that was asked for a later epoch has other kinds by now.
        self.in_tree(c, print, epoch, |t| {
            if t.last() == epoch {
                Some(ask(t))
            } else {
                Ground::of(c).map(|g| ask(&Tree::grown(g, epoch)))
            }
        })
        .flatten()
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

    /// [NEW] The biosphere a genesis starts from: the natural one of the year. Nobody is put on a planet who did not
    /// come of its own life:
    /// * a species is requested: the natives must hold it (`MissingSpecies`);
    /// * none is: all natives; `NoMinds` where nobody thinks.
    ///
    /// The Earth preset is the one given thing: it has the template human, whom the history of the Earth gave.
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
        if wanted == Some(HUMAN_ID) && matches!(spec.planet_preset, PlanetPreset::Earth) {
            return Ok(Biosphere {
                planet: c.planet.clone(),
                epoch: epoch_of(year),
                year: CosmicYear(year),
                species: vec![human_profile()],
                shares: vec![1.0],
                genesis: true,
            });
        }
        let natural = self
            .biosphere(c, year)
            .map(|b| Biosphere { genesis: true, ..b });
        match wanted {
            Some(id) => natural
                .filter(|b| b.species(id).is_some())
                .ok_or(CosmosError::MissingSpecies(id)),
            None => natural.ok_or(CosmosError::NoMinds),
        }
    }

    /// The audit record of a biosphere (s03 4.3).
    pub fn resolved(&self, b: &Biosphere) -> BiosphereResolved {
        BiosphereResolved {
            planet: b.planet.clone(),
            epoch: b.epoch,
            species_ids: b.species.iter().map(|s| s.species_id).collect(),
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

    fn svc() -> LifeService {
        LifeService::new()
    }
    const Y: f64 = 5.0e9;

    /// Planets like the Earth in whose tree somebody thinks in the year Y: one in a dozen or two has them, so they are looked
    /// for once for all tests.
    fn minded() -> &'static [PlanetConditions] {
        static MINDED: std::sync::LazyLock<Vec<PlanetConditions>> =
            std::sync::LazyLock::new(|| first_minded(6));
        assert_eq!(MINDED.len(), 6);
        &MINDED
    }

    fn first_minded(n: usize) -> Vec<PlanetConditions> {
        (0..1000)
            .map(|i| addressed(31, i))
            .filter(|c| minds_of(c, epoch_of(Y)).is_some())
            .take(n)
            .collect()
    }

    #[test]
    fn determinism_and_round_trip() {
        // Both services must grow their trees: a kept one would answer for both.
        we_core::kept::reckon_all();
        let (a, b) = (svc(), svc());
        let some = first_minded(2);
        assert_eq!(some.len(), 2);
        for c in &some {
            // One service grows the tree in steps, the other at once.
            for y in [4.6e9, 4.8e9] {
                a.biosphere(c, y);
            }
            let x = a.biosphere(c, Y);
            assert_eq!(x, b.biosphere(c, Y));
            assert_eq!(x, a.biosphere(c, Y), "memoized result is the same");
            let bio = x.unwrap();
            let text = serde_json::to_string(&bio).unwrap();
            assert_eq!(serde_json::from_str::<Biosphere>(&text).unwrap(), bio);
            assert!(bio.check().is_ok(), "{:?}", bio.errors());
            assert_eq!(a.resolved(&bio).species_ids.len(), bio.species.len());
        }
    }

    #[test]
    fn shares_are_exact() {
        let s = svc();
        for c in minded() {
            let b = s.biosphere(c, Y).unwrap();
            assert_eq!(b.species.len(), b.shares.len());
            assert!(b.shares.iter().all(|x| *x > 0.0));
            assert!((b.shares.iter().sum::<f64>() - 1.0).abs() < 1e-12);
            let ids: std::collections::BTreeSet<_> =
                b.species.iter().map(|x| x.species_id).collect();
            assert_eq!(ids.len(), b.species.len());
        }
        assert_eq!(shares_of(&[1.0, 1.0, 2.0]).unwrap(), vec![0.25, 0.25, 0.5]);
        assert!(shares_of(&[]).is_none() && shares_of(&[0.0]).is_none());
    }

    #[test]
    fn conditions_decide_species() {
        // Another warmth or weight under the same address gives other minds or none.
        let c = &minded()[0];
        let own = minds_of(c, epoch_of(Y)).unwrap().species;
        let heavy = PlanetConditions {
            gravity_g: 1.8,
            ..c.clone()
        };
        let cold = PlanetConditions {
            t_surface_k: 260.0,
            ..c.clone()
        };
        for other in [heavy, cold] {
            assert_ne!(
                minds_of(&other, epoch_of(Y)).map(|b| b.species),
                Some(own.clone())
            );
        }
        let dead = lifeless(c.clone());
        assert!(minds_of(&dead, epoch_of(Y)).is_none());
    }

    #[test]
    fn window_closes_the_biosphere() {
        let s = svc();
        let c = minded()[0].clone();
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
        let s = svc();
        let (y, spec) = (CosmicYear(Y), GenesisSpec::default());
        let good = minded()[0].clone();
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
            (ref_at(8, [1, 2, 3, 4, address::PLANETS as i64]), false),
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
        let s = svc();
        let (y, spec) = (CosmicYear(Y), GenesisSpec::default());
        for c in minded() {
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
            let own = s.biosphere(c, Y);
            assert!(own.is_some());
            assert_eq!(s.biosphere(&no_age, Y), own);
        }
    }

    #[test]
    fn an_invalid_profile_is_refused() {
        let s = svc();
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
        let s = svc();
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
    fn genesis_takes_the_natives_or_nobody() {
        let s = svc();
        let ask = |species, planet_preset| GenesisSpec {
            species,
            planet_preset,
            ..GenesisSpec::default()
        };
        let (spec, other) = (GenesisSpec::default(), PlanetPreset::default());
        let nobody = SpeciesId(12345);
        let (mut some, mut none) = (0, 0);
        let worlds = (minded().iter().cloned()).chain((0..6).map(|i| addressed(13, i)));
        for (i, c) in (0u64..).zip(worlds) {
            let g = s.genesis_biosphere(&c, &spec, Y);
            match s.biosphere(&c, Y) {
                Some(natural) => {
                    some += 1;
                    let g = g.unwrap();
                    assert!(g.genesis && g.check().is_ok() && !g.has_human());
                    assert_eq!((&g.species, &g.shares), (&natural.species, &natural.shares));
                    for p in &g.species {
                        let asked = ask(Some(p.species_id), other.clone());
                        assert_eq!(
                            s.genesis_biosphere(&c, &asked, Y).unwrap().species,
                            g.species
                        );
                        let rng = Stream::root(WorldSeed(13)).sub(i);
                        let body = Life::genesis_body(&s, p, &spec, rng).unwrap();
                        assert!(body.check().is_ok() && body.stage == LifeStage::Adult);
                        assert_eq!(body.species_id, p.species_id);
                    }
                }
                None => {
                    none += 1;
                    assert_eq!(g, Err(CosmosError::NoMinds));
                }
            }
            for id in [nobody, HUMAN_ID] {
                assert_eq!(
                    s.genesis_biosphere(&c, &ask(Some(id), other.clone()), Y),
                    Err(CosmosError::MissingSpecies(id))
                );
            }
        }
        assert!(some > 0 && none > 0, "{some} {none}");
        // The Earth is given with its humans.
        let c = addressed(13, 1);
        let g = s
            .genesis_biosphere(&c, &ask(None, PlanetPreset::Earth), Y)
            .unwrap();
        assert!(g.genesis && g.shares == vec![1.0] && g.species == vec![human_profile()]);
        // A non-finite year is an error, not year 0.
        assert!(s.genesis_biosphere(&c, &spec, f64::NAN).is_err());
        assert!(matches!(
            Life::genesis_biosphere(&s, &c, &spec, CosmicYear(f64::INFINITY)),
            Err(PortError::BadArg(_))
        ));
        let dead = lifeless(c);
        assert!(dead.check().is_ok(), "{:?}", dead.errors());
        assert!(matches!(
            Life::genesis_biosphere(&s, &dead, &spec, CosmicYear(Y)),
            Err(PortError::Unavailable {
                what: "biosphere",
                ..
            })
        ));
    }

    /// Another try of a search at the same address has a life of its own.
    #[test]
    fn another_draw_is_another_life() {
        let first = Ground::of(&minded()[0]).unwrap();
        let end = first.movers + 20;
        let next = Ground::of(&PlanetConditions {
            draw: 1,
            ..minded()[0].clone()
        });
        assert_ne!(
            Tree::grown(first, end).kinds(),
            Tree::grown(next.unwrap(), end).kinds()
        );
    }

    /// A planet without life (a valid record).
    fn lifeless(c: PlanetConditions) -> PlanetConditions {
        PlanetConditions {
            has_life: false,
            land_plants: false,
            growth_kg_yr: 0.0,
            land_growth_kg_yr: 0.0,
            biosphere_from: None,
            movers_from: None,
            green_land_from: None,
            minds_from: None,
            life_until: None,
            ..c
        }
    }

    #[test]
    fn bodies_from_profiles() {
        let s = svc();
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
        let c = &minded()[0];
        let bio = svc().biosphere(c, Y).unwrap();
        for p in &bio.species {
            for i in 0..50u64 {
                let b = s.young_body(p, rng.sub(i)).unwrap();
                assert!(b.age_years < p.maturity_y && b.span_years > b.age_years);
            }
            let full = svc()
                .species(c, Y, p.species_id)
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
        let s = svc();
        let mut checked = 0;
        let mut odd_sexes = 0;
        for (i, c) in minded().iter().enumerate() {
            let bio = s.biosphere(c, Y).unwrap();
            for p in bio.species.iter().filter(|p| !is_template(p)) {
                let full = s.species(c, Y, p.species_id).unwrap();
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
                        svc().young_body(p, rng),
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
        // Which sexes a tree brings up is its own chance.
        assert!(checked >= 6 && odd_sexes <= checked);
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
        let s = svc();
        let (mut checked, mut unable) = (0, 0);
        for c in minded() {
            let bio = s.biosphere(c, Y).unwrap();
            for p in bio.species.iter().filter(|p| !is_template(p)) {
                let full = s.species(c, Y, p.species_id).unwrap();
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
        assert!(checked >= 20 && unable <= checked, "{checked} {unable}");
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
        let s = svc();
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
    fn vents_reach_the_species_through_the_conditions() {
        // What they do to a cap is told by the test of make_species.
        let s = svc();
        for c in minded() {
            let vented_c = PlanetConditions {
                hydrothermal_vents: true,
                ..c.clone()
            };
            let (plain, vented) = (s.species_list(c, Y), s.species_list(&vented_c, Y));
            assert_eq!(plain.len(), vented.len());
            for (a, b) in plain.iter().zip(&vented) {
                assert_eq!((a.id, &a.senses), (b.id, &b.senses));
                assert!(a.tech_cap == b.tech_cap || (a.tech_cap == 0 && b.tech_cap == 2));
            }
            let port = Life::biosphere(&s, &vented_c, CosmicYear(Y)).unwrap();
            assert_eq!(
                port.unwrap().species,
                vented.iter().map(|x| x.profile()).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn genesis_bodies_are_pure_in_their_arguments() {
        let s = svc();
        let rng = Stream::root(WorldSeed(3)).sub(1u64);
        let g = s
            .genesis_biosphere(&minded()[0], &GenesisSpec::default(), Y)
            .unwrap();
        assert!(!g.has_human());
        let native = &g.species[0];
        let before = Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap();
        assert_eq!(before.species_id, native.species_id);
        // Other genesis calls in between do not change the answer, nor does another service.
        s.genesis_biosphere(&minded()[1], &GenesisSpec::default(), Y)
            .unwrap();
        assert_eq!(
            Life::genesis_body(&s, native, &GenesisSpec::default(), rng).unwrap(),
            before
        );
        assert_eq!(
            Life::genesis_body(&svc(), native, &GenesisSpec::default(), rng).unwrap(),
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
