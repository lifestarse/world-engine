//! Event filling (p5 3.5) and forced events (p5 3.6, typed and strict: fixes p5 7.4).
//!
//! Draw order per kind is fixed and documented here (it is the stream layout): every scheduled event
//! stream first spends one reserved draw, then the band variable x, then the kind's draws below.

use super::input::{finite, range, tech_at, InputError, PlanetInput, TechEpoch, VolcanoKind};
use super::stock::Place;
use super::types::{Event, EventParams, Impactor, Kind, Precursor, Sign};
use crate::physics::{self, geo, quake::BoundaryKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math::{asin, round_half_even, sin, to_deg, to_rad, TAU};
use we_core::rng::SeqRng;

/// A forced-event parameter value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ForcedValue {
    Bool(bool),
    Num(f64),
    Text(String),
}

/// A forced event (the only mutable input of the schedule; recorded for replay).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForcedEventSpec {
    pub kind: Kind,
    pub t: f64,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub scale: Option<u8>,
    #[serde(default)]
    pub params: BTreeMap<String, ForcedValue>,
}

impl ForcedEventSpec {
    pub fn new(kind: Kind, t: f64) -> ForcedEventSpec {
        ForcedEventSpec {
            kind,
            t,
            lat: None,
            lon: None,
            scale: None,
            params: BTreeMap::new(),
        }
    }
    #[must_use]
    pub fn at(mut self, lat: f64, lon: f64) -> ForcedEventSpec {
        self.lat = Some(lat);
        self.lon = Some(lon);
        self
    }
    #[must_use]
    pub fn num(mut self, k: &str, v: f64) -> ForcedEventSpec {
        self.params.insert(k.to_string(), ForcedValue::Num(v));
        self
    }
    #[must_use]
    pub fn flag(mut self, k: &str, v: bool) -> ForcedEventSpec {
        self.params.insert(k.to_string(), ForcedValue::Bool(v));
        self
    }
    #[must_use]
    pub fn text(mut self, k: &str, v: &str) -> ForcedEventSpec {
        self.params
            .insert(k.to_string(), ForcedValue::Text(v.to_string()));
        self
    }
    #[must_use]
    pub fn with_scale(mut self, s: u8) -> ForcedEventSpec {
        self.scale = Some(s);
        self
    }
}

/// The main parameter of a kind (MAIN_PARAM).
pub fn main_param(kind: Kind) -> &'static str {
    match kind {
        Kind::Earthquake => "mw",
        Kind::Volcano => "vei",
        Kind::Impact => "diameter_km",
        Kind::Flare => "energy_j",
        Kind::Supernova => "distance_pc",
        Kind::Drought => "deficit",
        Kind::CropBlight => "loss",
        Kind::Greenhouse => "gtc",
        Kind::Pandemic => "mortality",
        Kind::NuclearWar => "share_used",
        Kind::ReactorAccident | Kind::EngineeredEpidemic | Kind::StationFall => "severity",
        Kind::IceAge => "cooling_k",
    }
}

/// PARAM_RANGES (radius_km is [NEW]).
pub fn param_range(k: &str) -> Option<(f64, f64)> {
    Some(match k {
        "mw" => (1.0, 10.0),
        "vei" => (0.0, 9.0),
        "diameter_km" => (1e-3, 1000.0),
        "energy_j" => (1.0, 1e36),
        "distance_pc" => (0.1, 1e5),
        "deficit" | "loss" | "mortality" | "share_used" | "severity" | "ifr" => (0.0, 1.0),
        "gtc" => (0.0, 1e6),
        "cooling_k" => (0.0, 30.0),
        "r0" => (0.0, 50.0),
        "density" => (1.0, 25000.0),
        "velocity_km_s" => (1.0, 100.0),
        "angle_deg" => (1.0, 90.0),
        "duration_years" => (1e-3, 1e9),
        "warheads" => (1.0, 1e6),
        "warhead_kt" => (1e-3, 1e6),
        "mass_t" => (1e-3, 1e7),
        "radius_km" => (1.0, 1e5),
        _ => return None,
    })
}

#[derive(Copy, Clone, PartialEq)]
enum Ty {
    Num,
    Bool,
    Text,
}

/// Keys a kind accepts (p5 7.4: anything else is rejected).
fn allowed(kind: Kind) -> &'static [(&'static str, Ty)] {
    use Ty::*;
    match kind {
        Kind::Earthquake => &[("mw", Num), ("offshore", Bool), ("thrust", Bool)],
        Kind::Volcano => &[("vei", Num)],
        Kind::Impact => &[
            ("diameter_km", Num),
            ("body", Text),
            ("density", Num),
            ("velocity_km_s", Num),
            ("angle_deg", Num),
            ("ocean", Bool),
        ],
        Kind::Flare => &[("energy_j", Num)],
        Kind::Supernova => &[("distance_pc", Num)],
        Kind::IceAge => &[("cooling_k", Num), ("duration_years", Num)],
        Kind::Drought => &[
            ("deficit", Num),
            ("duration_years", Num),
            ("radius_km", Num),
            ("region", Text),
        ],
        Kind::CropBlight => &[
            ("loss", Num),
            ("duration_years", Num),
            ("radius_km", Num),
            ("region", Text),
        ],
        Kind::Greenhouse => &[("gtc", Num), ("duration_years", Num)],
        Kind::Pandemic => &[
            ("mortality", Num),
            ("r0", Num),
            ("duration_years", Num),
            ("region", Text),
        ],
        Kind::EngineeredEpidemic => &[
            ("severity", Num),
            ("r0", Num),
            ("ifr", Num),
            ("duration_years", Num),
            ("region", Text),
        ],
        Kind::NuclearWar => &[("share_used", Num), ("warheads", Num), ("warhead_kt", Num)],
        Kind::ReactorAccident => &[("severity", Num), ("region", Text)],
        Kind::StationFall => &[("severity", Num), ("mass_t", Num)],
    }
}

/// Validate a forced spec against the planet; errors name the field.
pub fn validate_forced(
    i: usize,
    s: &ForcedEventSpec,
    planet: &PlanetInput,
) -> Result<(), InputError> {
    let f = |n: &str| format!("forced[{i}].{n}");
    finite(s.t, &f("t"))?;
    if let Some(la) = s.lat {
        range(la, -90.0, 90.0, &f("lat"))?;
    }
    if let Some(lo) = s.lon {
        range(lo, -360.0, 360.0, &f("lon"))?;
    }
    if let Some(sc) = s.scale {
        if !(1..=5).contains(&sc) {
            return Err(InputError::new(f("scale"), "must be 1..=5"));
        }
    }
    if s.kind == Kind::Greenhouse && planet.co2_base_ppm().is_none() {
        return Err(InputError::new(
            f("kind"),
            "a greenhouse needs CO2 in the planet's air",
        ));
    }
    let main = main_param(s.kind);
    if !matches!(s.params.get(main), Some(ForcedValue::Num(_))) {
        return Err(InputError::new(
            f(&format!("params.{main}")),
            "main parameter required",
        ));
    }
    let ok = allowed(s.kind);
    for (k, v) in &s.params {
        let field = f(&format!("params.{k}"));
        let Some((_, ty)) = ok.iter().find(|(n, _)| n == k) else {
            return Err(InputError::new(
                field,
                format!("unknown parameter for {}", s.kind),
            ));
        };
        match (ty, v) {
            (Ty::Num, ForcedValue::Num(x)) => {
                if let Some((lo, hi)) = param_range(k) {
                    range(*x, lo, hi, &field)?;
                } else {
                    finite(*x, &field)?;
                }
            }
            (Ty::Bool, ForcedValue::Bool(_)) => {}
            (Ty::Text, ForcedValue::Text(t)) => {
                if k == "body" && Impactor::from_name(t).is_none() {
                    return Err(InputError::new(field, "comet, iron or stone"));
                }
                if k == "region" && !planet.regions.iter().any(|r| &r.id == t) {
                    return Err(InputError::new(field, "unknown region"));
                }
            }
            _ => return Err(InputError::new(field, "wrong type")),
        }
    }
    Ok(())
}

/// Overrides of a fill (empty for scheduled events).
#[derive(Clone, Debug, Default)]
pub(crate) struct Fix {
    pub num: BTreeMap<String, f64>,
    pub flag: BTreeMap<String, bool>,
    pub text: BTreeMap<String, String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// The store a burst comes from.
    pub place: Option<Place>,
}

impl Fix {
    pub fn of(s: &ForcedEventSpec) -> Fix {
        let mut f = Fix {
            lat: s.lat,
            lon: s.lon,
            ..Fix::default()
        };
        for (k, v) in &s.params {
            match v {
                ForcedValue::Num(x) => {
                    f.num.insert(k.clone(), *x);
                }
                ForcedValue::Bool(b) => {
                    f.flag.insert(k.clone(), *b);
                }
                ForcedValue::Text(t) => {
                    f.text.insert(k.clone(), t.clone());
                }
            }
        }
        f
    }
    fn n(&self, k: &str) -> Option<f64> {
        self.num.get(k).copied()
    }
    fn b(&self, k: &str) -> Option<bool> {
        self.flag.get(k).copied()
    }
}

fn pick_weighted(rng: &mut SeqRng, w: &[f64]) -> usize {
    let u = rng.unit();
    let total: f64 = w.iter().sum();
    if !(total > 0.0) {
        return ((u * w.len() as f64) as usize).min(w.len().saturating_sub(1));
    }
    let x = u * total;
    let mut acc = 0.0;
    for (i, wi) in w.iter().enumerate() {
        acc += wi;
        if x < acc {
            return i;
        }
    }
    w.len() - 1
}

fn pick_region(rng: &mut SeqRng, planet: &PlanetInput, fix: &Fix, by_area: bool) -> usize {
    if let Some(id) = fix.text.get("region") {
        if let Some(i) = planet.regions.iter().position(|r| &r.id == id) {
            return i;
        }
    }
    let w: Vec<f64> = planet
        .regions
        .iter()
        .map(|r| {
            if by_area {
                r.radius_km * r.radius_km
            } else {
                r.population
            }
        })
        .collect();
    pick_weighted(rng, &w)
}

/// Slowest spread of a drawn (tier) epidemic, km/yr [unverified]. Bounds the arrival delay used to
/// size the tier lookback (p5 8.10).
pub const MIN_SPREAD_KM_YR: f64 = 500.0;
/// Longest drawn epidemic duration, years (range 1.5..3.5).
pub const MAX_EPIDEMIC_YEARS: f64 = 3.5;

/// Fill an event's location and parameters from its band variable x.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_event(
    id: super::types::EventId,
    kind: Kind,
    tier: super::types::TierRef,
    scale: u8,
    t: f64,
    lookback: f64,
    x: f64,
    rng: &mut SeqRng,
    planet: &PlanetInput,
    tech: &[TechEpoch],
    fix: &Fix,
) -> Event {
    let epoch = tech_at(tech, t);
    let wet = planet.wet();
    let (mut lat, mut lon) = (0.0, 0.0);
    let source: String;
    let params = match kind {
        Kind::Earthquake => {
            let target = fix.n("mw").unwrap_or(x);
            let bears =
                |i: &usize| planet.boundaries[*i].kind.max_mw(planet.heat_flow_w_m2) >= target;
            let mut cand: Vec<usize> = match &fix.place {
                Some(Place::Fault(run)) => run.clone(),
                _ => (0..planet.boundaries.len()).filter(bears).collect(),
            };
            if cand.is_empty() {
                cand = (0..planet.boundaries.len()).collect();
            }
            let btype;
            if cand.is_empty() {
                let (u, v) = (rng.unit(), rng.unit());
                (lat, lon) = geo::sphere_point(u, v);
                source = "free".into();
                btype = BoundaryKind::Subduction;
            } else {
                let w: Vec<f64> = cand
                    .iter()
                    .map(|&i| planet.boundaries[i].stores_nm_yr)
                    .collect();
                let b = &planet.boundaries[cand[pick_weighted(rng, &w)]];
                (lat, lon) = geo::along_arc(b.a, b.b, rng.unit());
                source = b.id.clone();
                btype = b.kind;
            }
            let mw = if fix.place.is_some() {
                target
            } else {
                target.min(btype.max_mw(planet.heat_flow_w_m2))
            };
            let draw = rng.unit();
            let depth_km = rng.range_f64(10.0, 40.0);
            let p_off = if btype == BoundaryKind::Subduction {
                0.85
            } else {
                0.2
            };
            let offshore = wet && fix.b("offshore").unwrap_or(draw < p_off);
            let thrust = fix.b("thrust").unwrap_or(btype == BoundaryKind::Subduction);
            EventParams::Earthquake {
                mw,
                boundary: btype,
                depth_km,
                offshore,
                thrust,
                rupture_km: physics::rupture_length_km(mw),
                slip_m: physics::mean_slip_m(mw),
                energy_j: physics::energy_from_mw(mw),
            }
        }
        Kind::Volcano => {
            let vei = fix.n("vei").unwrap_or(x);
            let mut pool: Vec<usize> = if let Some(Place::Vent(i)) = &fix.place {
                vec![*i]
            } else if vei >= 7.0 {
                (0..planet.volcanoes.len())
                    .filter(|&i| planet.volcanoes[i].kind == VolcanoKind::Caldera)
                    .collect()
            } else {
                Vec::new()
            };
            if pool.is_empty() {
                pool = (0..planet.volcanoes.len()).collect();
            }
            if pool.is_empty() {
                let (u, v) = (rng.unit(), rng.unit());
                (lat, lon) = geo::sphere_point(u, v);
                source = "free".into();
            } else {
                let i = ((rng.unit() * pool.len() as f64) as usize).min(pool.len() - 1);
                let v = &planet.volcanoes[pool[i]];
                (lat, lon) = (v.lat, v.lon);
                source = v.id.clone();
            }
            let volume_km3 = physics::vei_volume_km3(vei);
            EventParams::Volcano {
                vei,
                volume_km3,
                so2_mt: physics::eruption_so2_mt(volume_km3),
                supervolcano: vei >= 8.0,
            }
        }
        Kind::Impact => {
            let d = fix.n("diameter_km").unwrap_or(x);
            let draw = rng.unit();
            let vu = rng.unit();
            // Speeds at which these bodies hit the Earth (escape speed included).
            let (mut body, mut rho, v_earth) = if draw < 0.07 {
                (Impactor::Comet, 600.0, 30.0 + 30.0 * vu)
            } else if draw < 0.12 {
                (Impactor::Iron, 7800.0, 13.0 + 9.0 * vu)
            } else {
                (Impactor::Stone, 3000.0, 14.0 + 11.0 * vu)
            };
            if let Some(b) = fix.text.get("body").and_then(|s| Impactor::from_name(s)) {
                body = b;
                rho = match b {
                    Impactor::Comet => 600.0,
                    Impactor::Iron => 7800.0,
                    Impactor::Stone => 3000.0,
                };
            }
            rho = fix.n("density").unwrap_or(rho);
            let v = fix.n("velocity_km_s").unwrap_or_else(|| {
                physics::entry_speed_kms(
                    v_earth,
                    planet.g,
                    planet.radius_km,
                    planet.orbital_speed_kms,
                )
            });
            let angle = fix
                .n("angle_deg")
                .unwrap_or(physics::entry_angle_deg(rng.unit()));
            let (u1, u2) = (rng.unit(), rng.unit());
            (lat, lon) = geo::sphere_point(u1, u2);
            let ou = rng.unit();
            let ocean = fix.b("ocean").unwrap_or(ou < planet.ocean_fraction) && wet;
            let d_m = d * 1000.0;
            let energy_j = physics::impact_energy_j(d_m, v * 1000.0, rho);
            let airburst = physics::is_airburst(d_m, rho, planet.pressure_bar);
            let transient_m = if airburst {
                0.0
            } else {
                physics::transient_crater_m(
                    d_m,
                    v * 1000.0,
                    rho,
                    physics::impact::TARGET_RHO,
                    planet.g,
                    angle,
                )
            };
            source = body.name().into();
            EventParams::Impact {
                diameter_km: d,
                body,
                density: rho,
                velocity_km_s: v,
                angle_deg: angle,
                ocean,
                airburst,
                energy_j,
                energy_mt: energy_j / physics::J_PER_MT,
                transient_km: transient_m / 1000.0,
                burst_km: if airburst {
                    physics::airburst_height_km(d_m)
                } else {
                    0.0
                },
                crater_km: if airburst {
                    0.0
                } else {
                    physics::final_crater_km(transient_m, planet.g)
                },
            }
        }
        Kind::Flare => {
            source = "star".into();
            EventParams::Flare {
                energy_j: fix.n("energy_j").unwrap_or(x),
            }
        }
        Kind::Supernova => {
            let pc = fix.n("distance_pc").unwrap_or(1.0 / x);
            source = "sky".into();
            EventParams::Supernova {
                distance_pc: pc,
                // No oxygen, no ozone column to lose.
                ozone_loss: if planet.o2_bar > 0.0 {
                    physics::supernova_ozone_loss(pc)
                } else {
                    0.0
                },
                dose_gy: physics::supernova_dose_gy(pc),
                radiation_death: physics::supernova_radiation_death(pc),
            }
        }
        Kind::IceAge => {
            source = "orbit".into();
            EventParams::IceAge {
                cooling_k: fix.n("cooling_k").unwrap_or(x),
                duration_years: fix.n("duration_years").unwrap_or(20000.0),
            }
        }
        Kind::Drought | Kind::CropBlight => {
            let ri = pick_region(rng, planet, fix, true);
            let r = &planet.regions[ri];
            (lat, lon) = (r.lat, r.lon);
            source = r.id.clone();
            if kind == Kind::Drought {
                let d = fix.n("deficit").unwrap_or(x);
                let e = rng.exp(1.0);
                let years = fix
                    .n("duration_years")
                    .unwrap_or((e * d * 15.0).clamp(1.0, 35.0));
                let radius_km = fix
                    .n("radius_km")
                    .unwrap_or((500.0 * we_core::math::sqrt(d / 0.2)).min(1500.0));
                EventParams::Drought {
                    deficit: d,
                    duration_years: years,
                    radius_km,
                }
            } else {
                let loss = fix.n("loss").unwrap_or(x);
                let yu = rng.range_f64(1.0, 4.0);
                let years = fix.n("duration_years").unwrap_or(yu);
                let radius_km = fix
                    .n("radius_km")
                    .unwrap_or((350.0 * we_core::math::sqrt(loss / 0.2)).min(1200.0));
                EventParams::CropBlight {
                    loss,
                    duration_years: years,
                    radius_km,
                }
            }
        }
        Kind::Greenhouse => {
            let gtc = fix.n("gtc").unwrap_or(x);
            // The base and the moles of air are the planet's; without CO2 there is neither the tier nor a forced one.
            let (warming, forcing) = planet.co2_base_ppm().map_or((0.0, 0.0), |base| {
                let k = planet.gtc_per_ppm();
                (
                    physics::carbon_pulse_warming_k(gtc, base, k),
                    physics::co2_forcing_w_m2(base + physics::carbon_pulse_ppm(gtc, k), base),
                )
            });
            let margin =
                physics::runaway_margin(planet.star.flux_w_m2, planet.star.albedo, forcing);
            let duration = fix.n("duration_years").unwrap_or(1e5);
            let runaway = margin <= 0.0;
            let (rw, ro) = if runaway {
                let over = -margin;
                let stellar =
                    physics::stellar_warming_k(planet.star.flux_w_m2, planet.star.albedo).max(0.0);
                (
                    (warming + stellar + 60.0 + 4.0 * over).min(600.0),
                    (5000.0 / (1.0 + over / 5.0)).max(200.0).min(0.5 * duration),
                )
            } else {
                (0.0, 0.0)
            };
            source = "carbon".into();
            EventParams::Greenhouse {
                gtc,
                warming_k: warming,
                forcing_w_m2: forcing,
                runaway,
                runaway_margin_w_m2: margin,
                duration_years: duration,
                runaway_warming_k: runaway.then_some(rw),
                runaway_onset_years: runaway.then_some(ro),
            }
        }
        Kind::Pandemic | Kind::EngineeredEpidemic => {
            let ri = pick_region(rng, planet, fix, false);
            let r = &planet.regions[ri];
            (lat, lon) = (r.lat, r.lon);
            source = r.id.clone();
            let speed = epoch.spread_km_yr.max(MIN_SPREAD_KM_YR);
            let ru = rng.unit();
            let du = rng.range_f64(1.5, 3.5);
            let duration = fix.n("duration_years").unwrap_or(du);
            if kind == Kind::Pandemic {
                let r0 = fix.n("r0").unwrap_or(1.4 + 2.1 * ru);
                let attack = physics::final_size(r0);
                let m = fix.n("mortality").unwrap_or(x).min(0.8 * attack);
                let ifr = if attack > 0.0 { m / attack } else { 0.0 };
                EventParams::Pandemic {
                    r0,
                    attack,
                    ifr,
                    mortality: m,
                    speed_km_yr: speed,
                    duration_years: duration,
                }
            } else {
                let sev = fix.n("severity").unwrap_or(x);
                let r0 = fix.n("r0").unwrap_or(2.0 + 4.0 * ru);
                let attack = physics::final_size(r0);
                let ifr = fix.n("ifr").unwrap_or(0.02 + 0.48 * sev * sev);
                EventParams::EngineeredEpidemic {
                    severity: sev,
                    r0,
                    attack,
                    ifr,
                    mortality: attack * ifr,
                    speed_km_yr: speed,
                    duration_years: duration,
                }
            }
        }
        Kind::NuclearWar => {
            let share = fix.n("share_used").unwrap_or(0.01 + 0.99 * x * x);
            let warheads = fix.n("warheads").unwrap_or(if epoch.warheads > 0 {
                f64::from(epoch.warheads)
            } else {
                1000.0
            });
            let kt = fix.n("warhead_kt").unwrap_or(if epoch.warhead_kt > 0.0 {
                epoch.warhead_kt
            } else {
                100.0
            });
            let used = round_half_even(warheads * share).max(1.0) as u32;
            let mut order: Vec<usize> = (0..planet.regions.len()).collect();
            order.sort_by(|&a, &b| {
                planet.regions[b]
                    .population
                    .total_cmp(&planet.regions[a].population)
                    .then(planet.regions[a].id.cmp(&planet.regions[b].id))
            });
            let n = (round_half_even(4.0 + 20.0 * share).max(1.0) as usize).min(order.len());
            let top = (2 * n).max(6).min(order.len());
            let mut keyed: Vec<(f64, usize)> =
                order[..top].iter().map(|&i| (rng.unit(), i)).collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let targets: Vec<(f64, f64)> = keyed[..n]
                .iter()
                .map(|&(_, i)| (planet.regions[i].lat, planet.regions[i].lon))
                .collect();
            if let Some(&(a, b)) = targets.first() {
                (lat, lon) = (a, b);
            }
            let total_mt = f64::from(used) * kt / 1000.0;
            source = "war".into();
            EventParams::NuclearWar {
                share_used: share,
                warheads_used: used,
                warhead_kt: kt,
                total_mt,
                strikes_per_target: (used / (n.max(1) as u32)).max(1),
                targets,
                soot_tg: physics::war_soot_tg(total_mt),
            }
        }
        Kind::ReactorAccident => {
            let ri = pick_region(rng, planet, fix, false);
            let r = &planet.regions[ri];
            let sev = fix.n("severity").unwrap_or(x);
            let (a, b) = (rng.range_f64(-3.0, 3.0), rng.range_f64(-3.0, 3.0));
            (lat, lon) = ((r.lat + a).clamp(-90.0, 90.0), r.lon + b);
            source = r.id.clone();
            EventParams::ReactorAccident {
                severity: sev,
                exclusion_km: 20.0 + 40.0 * sev,
                contamination_km: 150.0 + 350.0 * sev,
            }
        }
        Kind::StationFall => {
            let sev = fix.n("severity").unwrap_or(x);
            let mass = fix.n("mass_t").unwrap_or(if epoch.station_mass_t > 0.0 {
                epoch.station_mass_t
            } else {
                100.0
            });
            let u = rng.unit();
            lat = to_deg(asin(sin(to_rad(52.0)) * sin(TAU * u)));
            lon = rng.range_f64(-180.0, 180.0);
            source = "orbit".into();
            EventParams::StationFall {
                severity: sev,
                mass_t: mass,
                energy_j: physics::reentry_energy_j(mass * 1000.0, planet.g, planet.radius_km),
                surviving_t: mass * (0.1 + 0.3 * sev),
                footprint_km: 30.0 + 70.0 * sev,
            }
        }
    };
    if let Some(la) = fix.lat {
        lat = la;
    }
    if let Some(lo) = fix.lon {
        lon = lo;
    }
    let precursors = precursors(kind, &params, &epoch, rng);
    Event {
        id,
        kind,
        tier,
        scale,
        t,
        source,
        lat,
        lon,
        params,
        precursors,
        deflected: false,
        lookback,
    }
}

/// Precursor table rows (sign, lead years, radius km or global, reliability).
pub fn precursor_rows(kind: Kind) -> Vec<(Sign, f64, Option<f64>, f64)> {
    let d = physics::DAY_YEARS;
    use Sign::*;
    match kind {
        Kind::Earthquake => vec![
            (GroundTremor, 7.0 * d, Some(150.0), 0.3),
            (WellWaterChange, 30.0 * d, Some(80.0), 0.1),
            (GroundSwell, 30.0 * d, Some(60.0), 0.05),
        ],
        Kind::Volcano => vec![
            (GroundTremor, 60.0 * d, Some(80.0), 0.8),
            (GroundSwell, 1.0, Some(40.0), 0.5),
            (WellWaterChange, 30.0 * d, Some(60.0), 0.6),
        ],
        Kind::Impact => vec![(SkyAnomaly, 0.5, None, 0.1)],
        Kind::Flare => vec![(SkyAnomaly, 3.0 * d, None, 0.5)],
        Kind::Supernova => vec![(SkyAnomaly, 0.2, None, 0.3)],
        Kind::IceAge => vec![(UnusualSeasons, 200.0, None, 0.7)],
        Kind::Drought => vec![
            (UnusualSeasons, 0.5, Some(900.0), 0.7),
            (PoorFields, 0.3, Some(900.0), 0.6),
        ],
        Kind::Greenhouse => vec![(UnusualSeasons, 300.0, None, 0.7)],
        Kind::Pandemic => vec![(RumorsOfSickness, 0.25, None, 0.6)],
        Kind::CropBlight => vec![(PoorFields, 0.2, Some(700.0), 0.7)],
        Kind::NuclearWar => vec![
            (PoliticalTension, 1.0, None, 0.7),
            (OfficialWarnings, 0.5, None, 0.6),
        ],
        Kind::ReactorAccident => vec![],
        Kind::EngineeredEpidemic => vec![
            (RumorsOfSickness, 0.1, None, 0.4),
            (PoliticalTension, 0.1, None, 0.2),
        ],
        Kind::StationFall => vec![(OfficialWarnings, 0.05, None, 0.8)],
    }
}

/// MAX_LEAD per kind (impact overridden to 2.0, reactor 0).
pub fn max_lead(kind: Kind) -> f64 {
    if kind == Kind::Impact {
        return 2.0;
    }
    precursor_rows(kind).iter().map(|r| r.1).fold(0.0, f64::max)
}

fn precursors(
    kind: Kind,
    params: &EventParams,
    epoch: &TechEpoch,
    rng: &mut SeqRng,
) -> Vec<Precursor> {
    let mut out = Vec::new();
    for (sign, mut lead, mut radius, mut rel) in precursor_rows(kind) {
        match params {
            EventParams::Impact {
                diameter_km, body, ..
            } => {
                let seen = if epoch.telescopes {
                    0.9
                } else if *body == Impactor::Comet {
                    0.7
                } else {
                    0.05
                };
                rel = if *diameter_km >= 0.05 { seen } else { 0.02 };
                lead = if epoch.telescopes { 2.0 } else { 0.5 };
            }
            EventParams::Volcano { vei, .. } => {
                lead *= 1.0 + 3.0 * (vei - 5.0).max(0.0);
                radius = radius.map(|r| r * (1.0 + (vei - 4.0).max(0.0)));
            }
            _ => {}
        }
        if rng.unit() < rel {
            out.push(Precursor {
                sign,
                lead_years: lead,
                radius_km: radius,
                strength: rel,
            });
        }
    }
    out
}
