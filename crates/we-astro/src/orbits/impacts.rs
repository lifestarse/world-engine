//! \[NEW\] Impact scheduler (p2 8): a Poisson process per small-body family and target, keyed by
//! (target, family, bucket) so any split of a time window gives the same impacts. This replaces the
//! exhaustive catalogue scan for world-time stepping; `scan_hazards` stays an on-demand query.
//!
//! Rate of impacts by bodies larger than D on a planet of radius R:
//! lambda = N_cross(>D) * P_i * pi R^2 * (1 + v_esc^2 / v^2) * (a_home / a)^2,
//! with N_cross = count_larger * crossing fraction (Opik/Wetherill intrinsic probability).

use super::collision::{collision_outcome, CollisionInput, CollisionOutcome};
use super::small::{count_larger, SmallKind, TAXONOMY};
use super::system::StarSystem;
use crate::domains;
use crate::error::{AstroError, AstroResult};
use crate::util::pow10;
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::F64Bits;

/// Intrinsic collision probability of a planet-crossing NEA, km^-2 yr^-1. Calibrated so the
/// derived Earth rate for D > 1 km is within x1.3 of 1.5e-6 /yr (main-belt value 2.85e-18,
/// Bottke et al. 1994, is too low for Earth crossers). \[unverified\]
pub const INTRINSIC_P_KM2_YR: f64 = 1.2e-17;
/// Fraction of each family on planet-crossing orbits of the home planet. \[unverified\]
pub fn crossing_fraction(kind: SmallKind) -> f64 {
    match kind {
        SmallKind::Asteroid => 0.0,
        SmallKind::Nea => 1.0,
        SmallKind::Jfc => 0.05,
        SmallKind::Oort => 1e-9,
    }
}
/// Typical encounter speed at infinity, km/s (NEA ~20, JFC ~25, long-period comets ~55). \[unverified\]
pub fn typical_v_inf_kms(kind: SmallKind) -> f64 {
    match kind {
        SmallKind::Asteroid | SmallKind::Nea => 20.0,
        SmallKind::Jfc => 25.0,
        SmallKind::Oort => 55.0,
    }
}
/// Families that can reach a planet.
pub const IMPACT_FAMILIES: [SmallKind; 3] = [SmallKind::Nea, SmallKind::Jfc, SmallKind::Oort];
pub const MAX_IMPACT_BUCKETS: u64 = 1_000_000;

/// Highest diameter decade drawn as its own layer (10^3 km and up is one open layer). [NEW]
pub const IMPACT_TOP_DECADE: i32 = 3;

/// Impacts per year on `target` by family members larger than D at time t; the more, the younger the system.
pub fn impact_rate(
    sys: &StarSystem,
    target: &str,
    kind: SmallKind,
    d_km: f64,
    t_yr: f64,
) -> AstroResult<f64> {
    if !(d_km > 0.0) || !d_km.is_finite() {
        return Err(AstroError::BadParam("diameter must be positive"));
    }
    if !sys.alive(target, t_yr) {
        return Ok(0.0);
    }
    let r_km = sys.radius_at(target, t_yr)?;
    let m = sys.mass_at(target, t_yr)?;
    let a = match sys.moon(target) {
        Some(moon) => sys.planet(&moon.parent)?.a_au,
        None => sys.planet(target)?.a_au,
    };
    let v_esc = math::sqrt(2.0 * super::consts::G_SI * m / (r_km * 1000.0)) / 1000.0;
    let scale = (sys.belts.home_a / a) * (sys.belts.home_a / a);
    let young = sys.star.age_yr.map_or(1.0, |now| left_over(now + t_yr));
    Ok(meets(kind, d_km, r_km, v_esc) * scale * young)
}

/// \[NEW\] Hits at an age of a system against those of its long old age: what was left over when the planets grew is swept up, and
/// what falls later comes out of the belts at an even rate [ATTR: Neukum et al. 2001, craters of the Moon].
fn left_over(age_yr: f64) -> f64 {
    1.0 + LEFT_OVER * math::exp(-age_yr.max(0.0) / SWEPT_UP_YR)
}
const LEFT_OVER: f64 = 2.6e4;
const SWEPT_UP_YR: f64 = 1.44e8;

/// Impacts per year of bodies of a family larger than D on a home planet of this radius, km, and speed of escape, km/s.
fn meets(kind: SmallKind, d_km: f64, r_km: f64, v_esc: f64) -> f64 {
    let v = typical_v_inf_kms(kind);
    let focus = 1.0 + (v_esc / v) * (v_esc / v);
    count_larger(kind, d_km)
        * crossing_fraction(kind)
        * INTRINSIC_P_KM2_YR
        * math::PI
        * r_km
        * r_km
        * focus
}

/// \[NEW\] How often bodies larger than D hit the home planet of a system, the Earth = 1.
pub fn hits_against_earth(d_km: f64, r_km: f64, v_esc: f64) -> f64 {
    let all = |r: f64, v: f64| {
        IMPACT_FAMILIES
            .iter()
            .map(|&k| meets(k, d_km, r, v))
            .sum::<f64>()
    };
    all(r_km, v_esc) / all(6371.0, 11.186)
}

/// Total rate over the impact families.
pub fn total_impact_rate(sys: &StarSystem, target: &str, d_km: f64, t_yr: f64) -> AstroResult<f64> {
    IMPACT_FAMILIES
        .iter()
        .map(|&k| impact_rate(sys, target, k, d_km, t_yr))
        .sum()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ImpactQuery {
    /// None: the home planet.
    pub target: Option<String>,
    pub d_min_km: f64,
    pub bucket_yr: f64,
}

impl Default for ImpactQuery {
    fn default() -> ImpactQuery {
        ImpactQuery {
            target: None,
            d_min_km: 0.05,
            bucket_yr: 100.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledImpact {
    pub id: String,
    pub t_yr: f64,
    pub target: String,
    pub family: SmallKind,
    pub diameter_km: f64,
    pub density_kg_m3: f64,
    pub mass_kg: f64,
    pub v_inf_kms: f64,
    /// sin of the angle from the normal; 45 deg most likely.
    pub b: f64,
    pub outcome: CollisionOutcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactBatch {
    pub impacts: Vec<ScheduledImpact>,
    /// False when the bucket cap cut the window.
    pub complete: bool,
}

/// Diameter D >= d_min whose count N(>D) equals n (bisection in log D).
fn diameter_for_count(kind: SmallKind, d_min: f64, n: f64) -> f64 {
    let top = kind.sfd()[kind.sfd().len() - 1].0;
    if d_min >= top {
        return d_min;
    }
    let (mut lo, mut hi) = (math::ln(d_min), math::ln(top));
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if count_larger(kind, math::exp(mid)) > n {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    math::exp(0.5 * (lo + hi))
}

/// Impacts on a target in [t0, t1). Same (system, query) gives the same impacts for any split.
pub fn impacts_between(
    sys: &StarSystem,
    t0: f64,
    t1: f64,
    q: &ImpactQuery,
) -> AstroResult<ImpactBatch> {
    let t0 = crate::error::number("t0", t0)?;
    let t1 = crate::error::number("t1", t1)?;
    let bucket = crate::error::positive("bucket_yr", q.bucket_yr)?;
    let d_min = crate::error::positive("d_min_km", q.d_min_km)?;
    let target = q.target.clone().unwrap_or_else(|| sys.home.clone());
    if sys.moon(&target).is_none() {
        sys.planet(&target)?;
    }
    let mut impacts = Vec::new();
    if t1 <= t0 {
        return Ok(ImpactBatch {
            impacts,
            complete: true,
        });
    }
    let k0 = f64::floor(t0 / bucket) as i64;
    let k1 = f64::ceil(t1 / bucket) as i64;
    let complete = ((k1 - k0) as u64) <= MAX_IMPACT_BUCKETS;
    let k_end = if complete {
        k1
    } else {
        k0 + MAX_IMPACT_BUCKETS as i64
    };
    // [NEW] Diameter decades are independent layers keyed by (family, bucket, decade), never by
    // d_min, so a larger-d_min query returns exactly the subset of a smaller-d_min one with the
    // same bucket (review fix).
    let base = sys
        .stream()
        .domain(domains::ORBITS_IMPACTS)
        .sub((target.as_str(), F64Bits(bucket)));
    let lo = f64::floor(math::log10(d_min)) as i32;
    let hi = lo.max(IMPACT_TOP_DECADE);
    for kind in IMPACT_FAMILIES {
        for k in k0..k_end {
            let mid = (k as f64 + 0.5) * bucket;
            for layer in lo..=hi {
                let top = layer == hi;
                let da = pow10(layer as f64);
                let db = pow10(layer as f64 + 1.0);
                let ra = impact_rate(sys, &target, kind, da, mid)?;
                let rb = if top {
                    0.0
                } else {
                    impact_rate(sys, &target, kind, db, mid)?
                };
                let lambda = (ra - rb).max(0.0) * bucket;
                if lambda <= 0.0 {
                    continue;
                }
                let na = count_larger(kind, da);
                let nb = if top { 0.0 } else { count_larger(kind, db) };
                let mut r = base.sub((kind.name(), k, layer)).seq();
                let n = r.poisson(lambda);
                for j in 0..n {
                    let t = (k as f64 + r.unit()) * bucket;
                    let u_size = r.unit_open();
                    let u_tax = r.unit();
                    let v_inf = typical_v_inf_kms(kind) * math::exp(0.25 * r.normal());
                    let b = math::sqrt(r.unit()).min(0.999);
                    let d = diameter_for_count(kind, da, nb + (na - nb) * u_size);
                    if d < d_min {
                        continue;
                    }
                    if t < t0 || t >= t1 || !sys.alive(&target, t) {
                        continue;
                    }
                    let density = if kind.is_comet() {
                        600.0
                    } else {
                        let mut acc = 0.0;
                        let mut rho = TAXONOMY[0].2;
                        for row in TAXONOMY {
                            acc += row.1;
                            if u_tax <= acc {
                                rho = row.2;
                                break;
                            }
                        }
                        rho
                    };
                    let mass = math::PI / 6.0 * density * math::powi(d * 1000.0, 3);
                    let input = CollisionInput::new(sys.mass_at(&target, t)?, mass, v_inf, b)
                        .radii(Some(sys.radius_at(&target, t)?), Some(d / 2.0))
                        .at_infinity();
                    let outcome = collision_outcome(&input)?;
                    impacts.push(ScheduledImpact {
                        id: format!("{target}-{}-{k}-d{layer}-{j}", kind.name()),
                        t_yr: t,
                        target: target.clone(),
                        family: kind,
                        diameter_km: d,
                        density_kg_m3: density,
                        mass_kg: mass,
                        v_inf_kms: v_inf,
                        b,
                        outcome,
                    });
                }
            }
        }
    }
    impacts.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.id.cmp(&b.id)));
    Ok(ImpactBatch { impacts, complete })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::small::impact_rate_per_year;
    use crate::orbits::system::solar_system;

    #[test]
    fn derived_rate_matches_earth_calibration() {
        let sys = solar_system();
        for d in [1.0, 10.0] {
            let derived = total_impact_rate(&sys, "Earth", d, 0.0).unwrap();
            let earth = impact_rate_per_year(d).unwrap();
            let ratio = derived / earth;
            assert!(
                ratio > 1.0 / 3.0 && ratio < 3.0,
                "D {d}: {derived} vs {earth}"
            );
        }
    }

    #[test]
    fn hits_fade_as_the_left_over_rock_is_swept_up() {
        let sys = solar_system();
        let at = |gyr_ago: f64| total_impact_rate(&sys, "Earth", 1.0, -gyr_ago * 1.0e9).unwrap();
        assert!((at(1.0) / at(0.0) - 1.0).abs() < 1.0e-3);
        assert!(at(4.0) > 100.0 * at(0.0), "{} vs {}", at(4.0), at(0.0));
    }

    #[test]
    fn scheduler_is_split_invariant_and_sane() {
        let sys = solar_system();
        let q = ImpactQuery {
            d_min_km: 0.05,
            ..ImpactQuery::default()
        };
        let whole = impacts_between(&sys, 0.0, 20_000.0, &q).unwrap();
        let a = impacts_between(&sys, 0.0, 7_777.0, &q).unwrap();
        let b = impacts_between(&sys, 7_777.0, 20_000.0, &q).unwrap();
        let joined: Vec<_> = a.impacts.iter().chain(&b.impacts).cloned().collect();
        assert_eq!(whole.impacts, joined);
        assert!(whole.complete);
        // Expected count ~ rate * span.
        let expected = total_impact_rate(&sys, "Earth", 0.05, 0.0).unwrap() * 20_000.0;
        let got = whole.impacts.len() as f64;
        assert!(
            (got - expected).abs() < 5.0 * expected.sqrt() + 3.0,
            "{got} vs {expected}"
        );
        assert!(whole
            .impacts
            .iter()
            .all(|i| i.diameter_km >= 0.05 && i.outcome.contact_speed_kms >= i.outcome.v_esc_kms));
    }

    #[test]
    fn larger_d_min_returns_a_subset() {
        let sys = solar_system();
        let lo = impacts_between(
            &sys,
            0.0,
            200_000.0,
            &ImpactQuery {
                d_min_km: 0.05,
                ..ImpactQuery::default()
            },
        )
        .unwrap();
        let hi = impacts_between(
            &sys,
            0.0,
            200_000.0,
            &ImpactQuery {
                d_min_km: 0.3,
                ..ImpactQuery::default()
            },
        )
        .unwrap();
        let sub: Vec<_> = lo
            .impacts
            .iter()
            .filter(|i| i.diameter_km >= 0.3)
            .cloned()
            .collect();
        assert!(!hi.impacts.is_empty());
        assert_eq!(hi.impacts, sub);
    }
}
