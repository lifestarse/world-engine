//! The space branch's targets (s04b C.3.4) over the real cosmos: the other planets of the world's own
//! star system and the living planets of the stars around it, from the we-cosmos address tree.
//! we-society defines the port ('TargetProvider'), we-cosmos knows the planets; this crate joins them.

use std::fmt;
use std::sync::Arc;

use we_contracts::world::PlanetRef;
use we_core::id::{PlanetId, WorldSeed};
use we_cosmos::address;
use we_cosmos::life::{epoch_of, minds, tables::OCEAN_WORLD};
use we_cosmos::service::PlanetCosmosService;
use we_cosmos::CosmosError;
use we_society::civ::chronicle::SpaceTarget;
use we_society::civ::space::{TargetError, TargetProvider};
use we_society::civ::CivWorld;

/// \[NEW\] Stars searched for targets, ly: about 90 stars at the address tree's stellar density
/// (1e-4 per cubic ly). A ship at the branch's cruise speeds (0.004-0.1 c and up) needs 600 to
/// 15 000 years for it, less than one chronicle epoch. \[unverified\]
pub const TARGET_RADIUS_LY: f64 = 60.0;

/// Colonisation targets from the we-cosmos star map and planet service. A target is a planet with a
/// biosphere whose life window overlaps the home world's mind window:
/// * 'born' / 'dies' = the years its biosphere starts and ends;
/// * 'ocean' = Some(true) on a water world (fits water-dwellers only), Some(false) without any sea
///   (fits land-dwellers only), None where both find room;
/// * minds = the species count of the planet's life epoch is not zero inside its mind window
///   (surface-free; a full biosphere can still come out empty on such a planet).
pub struct CosmosTargets {
    cosmos: Arc<PlanetCosmosService>,
    radius_ly: f64,
}

impl fmt::Debug for CosmosTargets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CosmosTargets").field("radius_ly", &self.radius_ly).finish_non_exhaustive()
    }
}

impl CosmosTargets {
    /// The service must be the one the world's genesis preset is registered in.
    pub fn new(cosmos: Arc<PlanetCosmosService>) -> CosmosTargets {
        CosmosTargets { cosmos, radius_ly: TARGET_RADIUS_LY }
    }

    fn list(&self, w: &CivWorld) -> Result<Vec<SpaceTarget>, CosmosError> {
        // Without a mind window there is no civilisation to send ships.
        let Some(from) = w.minds_from else { return Ok(Vec::new()) };
        let until = w.life_until.unwrap_or(f64::INFINITY);
        let seed = WorldSeed(w.seed);
        let home = PlanetRef { seed, path: w.path, planet_id: PlanetId(w.planet) };
        let here = self.cosmos.check_ref(&home)?;
        let system = [here[0], here[1], here[2], here[3]];
        let mut systems = vec![(system, 0.0)];
        systems.extend(address::stars_within(seed, system, self.radius_ly)?.into_iter().map(|s| (s.system, s.gap_ly)));
        let mut out = Vec::new();
        for (sys, gap_ly) in systems {
            let same = sys == system;
            for r in self.cosmos.try_planets_of(seed, address::path_to_i64(sys))? {
                if r == home || !self.cosmos.try_may_host(&r)? {
                    continue;
                }
                let span = self.cosmos.life_span(&r)?;
                let (Some(born), Some(dies)) = (span.biosphere_from, span.life_until) else { continue };
                if born > until || dies <= from {
                    continue;
                }
                let sea = self.cosmos.coarse_sea_fraction(&r)?;
                let path = self.cosmos.check_ref(&r)?;
                out.push(SpaceTarget {
                    key: r.planet_id.0,
                    path: r.path,
                    // The search stays inside one galaxy, where the star index names the system.
                    system: sys[3],
                    ly: if same { address::distance_ly(seed, &here, &path) } else { gap_ly },
                    same,
                    born,
                    dies,
                    ocean: ocean_flag(sea),
                    minds_from: span.minds_from,
                });
            }
        }
        out.sort_by(|a, b| a.ly.total_cmp(&b.ly).then(a.key.cmp(&b.key)));
        Ok(out)
    }
}

/// Who a sea share fits: water-dwellers only (true), land-dwellers only (false), or both (None).
fn ocean_flag(sea: f64) -> Option<bool> {
    if sea >= OCEAN_WORLD {
        Some(true)
    } else if sea <= 0.0 {
        Some(false)
    } else {
        None
    }
}

impl TargetProvider for CosmosTargets {
    fn targets(&self, world: &CivWorld) -> Result<Vec<SpaceTarget>, TargetError> {
        self.list(world).map_err(|e| TargetError(e.to_string()))
    }

    fn minds(&self, world: &CivWorld, t: &SpaceTarget, abs_year: f64) -> bool {
        let r = PlanetRef { seed: WorldSeed(world.seed), path: t.path, planet_id: PlanetId(t.key) };
        t.minds_from.is_some_and(|m| abs_year >= m) && abs_year <= t.dies && minds(&r, epoch_of(abs_year)) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::genesis::derive;
    use std::collections::BTreeSet;
    use we_contracts::genesis::{ChronicleConfig, GenesisSpec, TechConfig, TechTier};
    use we_cosmos::service::CosmosConfig;
    use we_society::civ::Stores;

    const SEED: WorldSeed = WorldSeed(1);

    /// The genesis world of the seed, as the society engine sees it.
    fn world() -> (Arc<PlanetCosmosService>, CivWorld) {
        let cosmos = Arc::new(PlanetCosmosService::new(CosmosConfig { subdiv: 2, ..CosmosConfig::default() }).unwrap());
        let spec = GenesisSpec::default();
        let r = cosmos.try_genesis_world(SEED, &spec).unwrap();
        let c = cosmos.try_conditions(&r).unwrap();
        let life = we_cosmos::life::LifeService::new(we_contracts::world::LifeConfig { human_share: 0.01 }, None).unwrap();
        let b = life.genesis_biosphere(&c, &spec, cosmos.try_snapshot_year(&r).unwrap()).unwrap();
        (cosmos, CivWorld::new(&c, &b, Stores::UNKNOWN))
    }

    #[test]
    fn targets_are_living_planets_of_the_real_star_map() {
        let (cosmos, w) = world();
        let p = CosmosTargets::new(cosmos.clone());
        let t = p.targets(&w).unwrap();
        assert_eq!(t, p.targets(&w).unwrap());
        assert!(t.windows(2).all(|x| x[0].ly <= x[1].ly));
        assert!(t.iter().any(|x| !x.same), "some star within {TARGET_RADIUS_LY} ly has a living planet");
        assert_eq!(t.iter().map(|x| x.key).collect::<BTreeSet<_>>().len(), t.len());
        let near = address::stars_within(SEED, [w.path[0] as u64, w.path[1] as u64, w.path[2] as u64, w.path[3] as u64], TARGET_RADIUS_LY).unwrap();
        let (from, until) = (w.minds_from.unwrap(), w.life_until.unwrap_or(f64::INFINITY));
        for x in &t {
            // Every target is a real planet of the cosmos, never the home world.
            let r = cosmos.try_planet_ref(SEED, x.path).unwrap();
            assert_eq!((r.planet_id.0, x.system), (x.key, x.path[3] as u64));
            assert_ne!(x.path, w.path);
            assert!(cosmos.try_may_host(&r).unwrap());
            let span = cosmos.life_span(&r).unwrap();
            assert_eq!((Some(x.born), Some(x.dies), x.minds_from), (span.biosphere_from, span.life_until, span.minds_from));
            // Its life overlaps the time in which the home world can send ships.
            assert!(x.born <= until && x.dies > from, "{x:?} outside {from}..{until}");
            // The ocean flag follows the planet's own sea.
            let sea = cosmos.coarse_sea_fraction(&r).unwrap();
            let ocean = match x.ocean {
                Some(true) => sea >= OCEAN_WORLD,
                Some(false) => sea == 0.0,
                None => sea > 0.0 && sea < OCEAN_WORLD,
            };
            assert!(ocean, "{:?} at sea share {sea}", x.ocean);
            assert_eq!(x.same, x.path[..4] == w.path[..4]);
            if !x.same {
                assert!(near.iter().any(|s| s.system[3] == x.system && s.gap_ly == x.ly));
            }
            // Minds follow the planet's own life: none before its mind window or after its life.
            if let Some(m) = x.minds_from {
                assert!(!p.minds(&w, x, m - 1.0) && !p.minds(&w, x, x.dies + 1.0));
                assert_eq!(p.minds(&w, x, m), minds(&r, epoch_of(m)) > 0);
            } else {
                assert!(!p.minds(&w, x, x.born));
            }
        }
        // A narrower home window drops exactly the targets outside it: a planet that dies in the
        // year the first minds appear is out, one born in the home world's last year is still in.
        let first_death = t.iter().map(|x| x.dies).fold(f64::INFINITY, f64::min);
        let late = p.targets(&CivWorld { minds_from: Some(first_death), ..w.clone() }).unwrap();
        assert_eq!(late, t.iter().filter(|x| x.dies > first_death).cloned().collect::<Vec<_>>());
        assert!(late.len() < t.len());
        let last_birth = t.iter().map(|x| x.born).fold(0.0, f64::max);
        assert_eq!(p.targets(&CivWorld { life_until: Some(last_birth), ..w.clone() }).unwrap(), t);
        let early = p.targets(&CivWorld { life_until: Some(last_birth - 1.0), ..w.clone() }).unwrap();
        assert_eq!(early, t.iter().filter(|x| x.born <= last_birth - 1.0).cloned().collect::<Vec<_>>());
        assert!(early.len() < t.len());
        // A forged world is refused, not answered with some other sky.
        assert!(p.targets(&CivWorld { planet: w.planet ^ 1, ..w.clone() }).is_err());
        assert_eq!(p.targets(&CivWorld { minds_from: None, ..w }).unwrap(), Vec::new());
    }

    #[test]
    fn the_ocean_flag_splits_at_no_sea_and_at_an_ocean_world() {
        assert_eq!((ocean_flag(0.0), ocean_flag(f64::MIN_POSITIVE)), (Some(false), None));
        assert_eq!((ocean_flag(OCEAN_WORLD - 1e-9), ocean_flag(OCEAN_WORLD), ocean_flag(1.0)), (None, Some(true), Some(true)));
    }

    #[test]
    fn genesis_works_with_the_space_branch_on() {
        // 'derive' plugs the provider in; an engine without one refuses the space branch, so no
        // tier could give a home.
        let tech = TechConfig::Chronicle(ChronicleConfig { space: true, ..ChronicleConfig::default() });
        let cfg = EngineConfig { cosmos_subdiv: 2, tech, ..EngineConfig::default() };
        let mut errs = Vec::new();
        let got = TechTier::ALL.iter().find_map(|t| {
            // The chronicle decides the tier of the year; the spec has to ask for that one.
            let spec = GenesisSpec { persons: 8, tech: *t, ..GenesisSpec::default() };
            derive(SEED, &spec, &cfg).map(|d| (spec, d)).map_err(|e| errs.push(e.to_string())).ok()
        });
        let Some((spec, d)) = got else { panic!("no tier has a home: {errs:?}") };
        let (m, society) = (d.model.unwrap(), d.society.unwrap());
        let year = we_contracts::world::CosmicYear(d.year);
        let (tier, _) = society.try_genesis_tech(&*m.surface, &m.conditions, m.biosphere.as_ref().unwrap(), &spec, year, d.year as i64 + 100).unwrap();
        assert_eq!(tier, spec.tech);
    }
}
