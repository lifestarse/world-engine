//! Causal chains (p5 3.8-3.9): a pure function of (seed, event, planet).
//!
//! Rust fixes: the shaking field has an explicit visibility cutoff so the spatial prefilter is a pure
//! optimisation (p5 7.1); negative infrastructure losses are clamped (7.2); every chain carries its
//! effective end including arrival delays (7.3); the runaway greenhouse is caused by the greenhouse
//! root and enters the social cascade (7.5). [NEW] the social cascade can be switched off (8.2) and
//! earthquakes spawn aftershocks (8.9).

use super::input::{CascadeMode, PlanetInput, Region};
use super::types::*;
use crate::physics::{self, geo::*, DAY_YEARS, HOUR_YEARS};
use serde::{Deserialize, Serialize};
use we_core::math::{exp, hypot, log10, powf, PI};
use we_core::rng::Stream;

/// Share of a coastal region's population living on the exposed coast.
pub const COASTAL_SHARE: f64 = 0.03;
/// Share for inland regions (p5 7.11: likely intended 0; kept as parameter).
pub const INLAND_COASTAL_SHARE: f64 = 0.02;
/// Imports cover part of a local food deficit.
pub const TRADE_RELIEF: f64 = 0.4;
/// Radius of the "state" disc around an event, km.
pub const POLITY_KM: f64 = 1000.0;
/// Number of geometric rings of the compact aggregation.
pub const RINGS: usize = 28;
/// Aftershocks kept per main shock (largest first) [NEW].
pub const MAX_AFTERSHOCKS: usize = 40;
/// Horizon of the aftershocks of a main shock, days of 24 h (the unit of the Reasenberg & Jones law).
pub const AFTERSHOCK_DAYS: f64 = 365.0;

/// Inputs of chain construction.
pub struct ChainCtx<'a> {
    pub planet: &'a PlanetInput,
    pub root: Stream,
    pub cascade: CascadeMode,
    pub aftershocks: bool,
}

/// Visibility cutoff of an earthquake's shaking, km: 2.5 max(r(MMI 6) + L/2, 300). Equal to the
/// spatial prefilter, so the filter never changes outputs.
pub fn quake_reach_km(mw: f64, rupture_km: f64) -> f64 {
    2.5 * (physics::radius_for_mmi(mw, 6.0) + rupture_km / 2.0).max(300.0)
}

/// (value, death share, arrival delay in years) of a field at a point.
pub fn field_at(
    field: &Field,
    c_lat: f64,
    c_lon: f64,
    lat: f64,
    lon: f64,
    site: QuerySite,
    planet: &PlanetInput,
) -> (f64, f64, f64) {
    if let Field::Global { peak, death } = field {
        return (*peak, *death, 0.0);
    }
    let d = distance_km(c_lat, c_lon, lat, lon, planet.radius_km);
    match field {
        Field::Global { .. } => (0.0, 0.0, 0.0),
        Field::Radial { r_km, peak, death } => {
            if d > 2.5 * r_km {
                return (0.0, 0.0, 0.0);
            }
            let x = d / r_km;
            let w = exp(-x * x);
            (peak * w, death * w, 0.0)
        }
        Field::Spread {
            peak,
            death,
            speed_km_yr,
        } => (*peak, *death, d / speed_km_yr),
        Field::Mmi {
            mw,
            rupture_km,
            r_eq_km,
            standoff_km,
            depth_km,
        } => {
            if d > quake_reach_km(*mw, *rupture_km) {
                return (0.0, 0.0, 0.0);
            }
            let dr = (d - r_eq_km).max(*depth_km) + standoff_km;
            let mmi = physics::mmi_at(*mw, dr).min(11.0);
            (mmi, physics::mmi_death_share(mmi), 0.0)
        }
        Field::WaveQuake { .. } | Field::WaveImpact { .. } => {
            let (wave, deep) = match field {
                Field::WaveQuake { mw, deep_m } => {
                    (physics::quake_tsunami_coast_m(*mw, d, *deep_m), *deep_m)
                }
                Field::WaveImpact {
                    transient_km,
                    deep_m,
                } => (
                    physics::impact_tsunami_coast_m(*transient_km, d, *deep_m),
                    *deep_m,
                ),
                _ => (0.0, 0.0),
            };
            let reach = physics::tsunami_reach_km(wave);
            let delay = physics::tsunami_arrival_years(d, deep, planet.g);
            if site.coast_km > reach {
                return (0.0, 0.0, delay);
            }
            (wave, physics::wave_death_share(wave, site.elev_m), delay)
        }
        Field::Ash { volume_km3 } => {
            let ash = physics::ash_thickness_m(*volume_km3, d);
            if d <= physics::pyroclastic_radius_km(*volume_km3) {
                return (ash, 0.2, 0.0);
            }
            (
                ash,
                if ash >= 0.1 {
                    (0.01 * ash).min(0.05)
                } else {
                    0.0
                },
                0.0,
            )
        }
        Field::Blast {
            yield_kt,
            height_km,
        } => {
            let psi =
                physics::overpressure_psi(*yield_kt, hypot(d, *height_km), planet.pressure_bar);
            (psi, physics::blast_death_share(psi), 0.0)
        }
        Field::Targets {
            targets,
            yield_kt,
            strikes,
        } => {
            let (mut best, mut near) = (0.0f64, false);
            for &(tla, tlo) in targets {
                let dt = distance_km(tla, tlo, lat, lon, planet.radius_km);
                near |= dt <= physics::URBAN_KM;
                best = best.max(physics::overpressure_psi(
                    *yield_kt,
                    dt,
                    planet.pressure_bar,
                ));
            }
            let mut death = physics::blast_death_share(best);
            if near {
                death = death.max(physics::city_death_share(
                    *yield_kt,
                    *strikes,
                    physics::URBAN_KM,
                    planet.pressure_bar,
                ));
            }
            (best, death, 0.0)
        }
    }
}

/// Footprint radius of a node, km.
pub fn footprint_radius(field: &Field, planet: &PlanetInput) -> f64 {
    match field {
        Field::Radial { r_km, .. } => *r_km,
        Field::Mmi { mw, rupture_km, .. } => physics::radius_for_mmi(*mw, 6.0) + rupture_km / 2.0,
        Field::Ash { volume_km3 } => physics::ash_radius_km(*volume_km3, 0.01).max(100.0),
        Field::Blast { yield_kt, .. } => {
            physics::blast_radius_km(*yield_kt, 1.0, planet.pressure_bar)
        }
        Field::Targets { .. } => 2500.0,
        _ => 3000.0,
    }
}

/// Longest arrival delay a node's field can have anywhere on the planet, years (p5 7.3 fix).
pub fn max_delay_years(field: &Field, radius_km: f64, g: f64) -> f64 {
    match field {
        Field::Spread { speed_km_yr, .. } => PI * radius_km / speed_km_yr,
        Field::WaveQuake { deep_m, .. } | Field::WaveImpact { deep_m, .. } => {
            let a = physics::tsunami_arrival_years(PI * radius_km, *deep_m, g);
            if a.is_finite() {
                a
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn node(
    ev: &Event,
    kind: NodeKind,
    cause: Option<String>,
    t0: f64,
    rise: f64,
    duration: f64,
    channel: HazardChannel,
    peak: f64,
    field: Field,
    losses: Losses,
) -> ChainNode {
    let t_end = t0 + duration.max(HOUR_YEARS);
    ChainNode {
        id: format!("{}/{}", ev.id, kind.name()),
        kind,
        event: ev.id,
        cause,
        t_start: t0,
        t_peak: (t0 + rise).min(t_end),
        t_end,
        lat: ev.lat,
        lon: ev.lon,
        channel,
        peak,
        field,
        pop_share: 1.0,
        losses,
    }
}

fn l_infra(x: f64) -> Losses {
    Losses {
        infrastructure: x,
        ..Losses::default()
    }
}

/// Population share in the footprint and mean death share inside it.
pub fn aggregate(mut n: ChainNode, planet: &PlanetInput) -> ChainNode {
    let total = planet.total_population();
    let radius = planet.radius_km;
    if n.field.is_global() {
        n.pop_share = 1.0;
        n.losses.deaths = match n.field {
            Field::Global { death, .. } | Field::Spread { death, .. } => death,
            _ => 0.0,
        };
        return n;
    }
    let (mut hit, mut dead) = (0.0, 0.0);
    if let Field::Targets {
        targets,
        yield_kt,
        strikes,
    } = &n.field
    {
        let city =
            physics::city_death_share(*yield_kt, *strikes, physics::URBAN_KM, planet.pressure_bar);
        for &(tla, tlo) in targets {
            if let Some(r) = nearest_region(&planet.regions, tla, tlo, radius) {
                dead += r.population * physics::URBAN_SHARE * city;
                hit += r.population;
            }
        }
    } else if n.field.is_compact() {
        let is_radial = matches!(n.field, Field::Radial { .. });
        let reach = (footprint_radius(&n.field, planet) * if is_radial { 2.5 } else { 1.0 })
            .clamp(2.0, 0.45 * PI * radius);
        let ratio = powf(reach, 1.0 / RINGS as f64);
        let toward = if n.lat >= 0.0 { -1.0 } else { 1.0 };
        let site = QuerySite {
            coast_km: 1e9,
            elev_m: 0.0,
        };
        let floor = match n.field {
            Field::Radial { peak, .. } => 0.05 * peak,
            _ => 0.0,
        };
        let mut rings = Vec::with_capacity(RINGS);
        let mut inner = 0.0;
        for i in 1..=RINGS {
            let outer = powf(ratio, i as f64);
            let mid = 0.5 * (inner + outer);
            let deg = we_core::math::to_deg(mid / radius);
            let (v, death, _) = field_at(
                &n.field,
                n.lat,
                n.lon,
                n.lat + toward * deg,
                n.lon,
                site,
                planet,
            );
            rings.push((mid, PI * (outer * outer - inner * inner), death, v > floor));
            inner = outer;
        }
        for r in &planet.regions {
            let d = distance_km(n.lat, n.lon, r.lat, r.lon, radius);
            let area = PI * r.radius_km * r.radius_km;
            let (mut share, mut touched) = (0.0, 0.0);
            for &(mid, ra, death, h) in &rings {
                let ov = ring_overlap(mid, d, r.radius_km);
                if ov > 0.0 {
                    share += ra * ov * death;
                    if h {
                        touched += ra * ov;
                    }
                }
            }
            dead += r.population * (share / area).min(1.0);
            hit += r.population * (touched / area).min(1.0);
        }
    } else {
        // waves
        let site = QuerySite {
            coast_km: 0.0,
            elev_m: 3.0,
        };
        for r in &planet.regions {
            let pts = region_stencil(r.lat, r.lon, r.radius_km, radius);
            let vals: Vec<(f64, f64, f64)> = pts
                .iter()
                .map(|&(la, lo)| field_at(&n.field, n.lat, n.lon, la, lo, site, planet))
                .collect();
            let mut share = vals.iter().map(|v| v.1).sum::<f64>() / pts.len() as f64;
            let mut touched =
                vals.iter().filter(|v| v.0 > 0.0 && v.1 > 0.0).count() as f64 / pts.len() as f64;
            let coastal = if r.coast_km < 150.0 {
                COASTAL_SHARE
            } else {
                INLAND_COASTAL_SHARE
            };
            share *= coastal;
            touched *= coastal;
            hit += r.population * touched;
            dead += r.population * share;
        }
    }
    n.pop_share = (hit / total).min(1.0);
    n.losses.deaths = if hit > 0.0 {
        (dead / hit).min(1.0)
    } else {
        0.0
    };
    n
}

/// Nearest region of a point (ties by id).
pub fn nearest_region(regions: &[Region], lat: f64, lon: f64, radius_km: f64) -> Option<&Region> {
    regions.iter().min_by(|a, b| {
        distance_km(lat, lon, a.lat, a.lon, radius_km)
            .total_cmp(&distance_km(lat, lon, b.lat, b.lon, radius_km))
            .then(a.id.cmp(&b.id))
    })
}

/// Population share inside a 1000 km "state" disc around the event (floor 1e-6).
pub fn polity_share(ev: &Event, planet: &PlanetInput) -> f64 {
    let total = planet.total_population();
    let inside: f64 = planet
        .regions
        .iter()
        .map(|r| {
            let d = distance_km(ev.lat, ev.lon, r.lat, r.lon, planet.radius_km);
            r.population * disc_overlap(d, r.radius_km, POLITY_KM)
                / (PI * r.radius_km * r.radius_km)
        })
        .sum();
    (inside / total).max(1e-6)
}

struct Primary {
    node: ChainNode,
    extra: Vec<ChainNode>,
    cooling: f64,
    efold: f64,
    crop: f64,
    crop_r: Option<f64>,
}

fn primary(ev: &Event, planet: &PlanetInput) -> Primary {
    let t = ev.t;
    let deep = planet.ocean_depth_m;
    let wet = planet.wet();
    // The cooling curves are those of a mass spread over the Earth; without air nothing stays aloft.
    let aloft = |mass: f64| {
        if planet.has_air() {
            mass / planet.area()
        } else {
            0.0
        }
    };
    let nk = NodeKind::of(ev.kind);
    let root = format!("{}/{}", ev.id, nk.name());
    let mut extra = Vec::new();
    let (mut cooling, mut efold, mut crop, mut crop_r, mut infra) = (0.0, 3.0, 0.0, None, 0.0);
    let mut nd = match &ev.params {
        EventParams::Earthquake {
            mw,
            offshore,
            thrust,
            rupture_km,
            depth_km,
            ..
        } => {
            infra = powf(10.0, mw - 9.5).min(0.9);
            if wet && *offshore && *thrust && *mw >= 7.5 {
                extra.push(node(
                    ev,
                    NodeKind::Tsunami,
                    Some(root.clone()),
                    t,
                    0.0,
                    6.0 * HOUR_YEARS,
                    HazardChannel::Wave,
                    physics::quake_tsunami_coast_m(*mw, 0.0, deep),
                    Field::WaveQuake {
                        mw: *mw,
                        deep_m: deep,
                    },
                    l_infra(0.4),
                ));
            }
            let f = Field::Mmi {
                mw: *mw,
                rupture_km: *rupture_km,
                r_eq_km: physics::rupture_equivalent_radius_km(*mw),
                standoff_km: if *offshore { 70.0 } else { 0.0 },
                depth_km: *depth_km,
            };
            node(
                ev,
                nk,
                None,
                t,
                0.0,
                3.0 * DAY_YEARS,
                HazardChannel::Shaking,
                *mw,
                f,
                Losses::default(),
            )
        }
        EventParams::Volcano {
            vei,
            volume_km3,
            so2_mt,
            ..
        } => {
            infra = (0.1 * (vei - 3.0)).clamp(0.0, 0.9);
            cooling = physics::sulfate_cooling_k(aloft(*so2_mt));
            efold = 1.5 + 0.7 * (vei - 6.0).max(0.0);
            node(
                ev,
                nk,
                None,
                t,
                0.0,
                30.0 * DAY_YEARS,
                HazardChannel::Ash,
                physics::ash_thickness_m(*volume_km3, 0.0),
                Field::Ash {
                    volume_km3: *volume_km3,
                },
                Losses::default(),
            )
        }
        EventParams::Impact {
            energy_mt,
            crater_km,
            burst_km,
            ocean,
            airburst,
            transient_km,
            ..
        } => {
            let kt = energy_mt * 1000.0;
            infra = (0.15 * log10(energy_mt.max(1.0))).clamp(0.0, 0.95);
            if wet && *ocean && !*airburst {
                extra.push(node(
                    ev,
                    NodeKind::Tsunami,
                    Some(root.clone()),
                    t,
                    0.0,
                    DAY_YEARS,
                    HazardChannel::Wave,
                    physics::impact_tsunami_coast_m(*transient_km, 0.0, deep),
                    Field::WaveImpact {
                        transient_km: *transient_km,
                        deep_m: deep,
                    },
                    l_infra(0.5),
                ));
            }
            let soot = physics::impact_dust_soot_eq_tg(*energy_mt) * if *ocean { 0.6 } else { 1.0 };
            cooling = physics::soot_cooling_k(aloft(soot));
            efold = 5.0 + (0.5 * log10(soot.max(1.0))).min(5.0);
            node(
                ev,
                nk,
                None,
                t,
                0.0,
                DAY_YEARS,
                HazardChannel::Blast,
                physics::overpressure_psi(kt, (crater_km / 2.0).max(1.0), planet.pressure_bar),
                Field::Blast {
                    yield_kt: kt,
                    height_km: *burst_km,
                },
                Losses::default(),
            )
        }
        EventParams::Flare { energy_j } => {
            if *energy_j >= 1e27 {
                crop = (0.1 * log10(energy_j / 1e26)).min(0.3);
            }
            node(
                ev,
                nk,
                None,
                t,
                0.0,
                5.0 * DAY_YEARS,
                HazardChannel::Radiation,
                *energy_j,
                Field::Global {
                    peak: (energy_j / 1e28).min(1.0),
                    death: 0.0,
                },
                Losses::default(),
            )
        }
        EventParams::Supernova {
            ozone_loss,
            radiation_death,
            ..
        } => {
            crop = if *ozone_loss >= 0.1 {
                (0.9 * ozone_loss).min(0.8)
            } else {
                0.0
            };
            node(
                ev,
                nk,
                None,
                t,
                0.1,
                10.0,
                HazardChannel::Uv,
                *ozone_loss,
                Field::Global {
                    peak: *ozone_loss,
                    death: *radiation_death,
                },
                Losses::default(),
            )
        }
        EventParams::IceAge {
            cooling_k,
            duration_years,
        } => node(
            ev,
            nk,
            None,
            t,
            2000.0,
            *duration_years,
            HazardChannel::Cold,
            *cooling_k,
            Field::Global {
                peak: *cooling_k,
                death: 0.0,
            },
            Losses::default(),
        ),
        EventParams::Drought {
            deficit,
            duration_years,
            radius_km,
        } => {
            crop = (1.2 * deficit).min(0.95);
            crop_r = Some(*radius_km);
            node(
                ev,
                nk,
                None,
                t,
                0.5,
                *duration_years,
                HazardChannel::Drought,
                *deficit,
                Field::Radial {
                    r_km: *radius_km,
                    peak: *deficit,
                    death: 0.0,
                },
                Losses::default(),
            )
        }
        EventParams::CropBlight {
            loss,
            duration_years,
            radius_km,
        } => {
            crop = *loss;
            crop_r = Some(*radius_km);
            node(
                ev,
                nk,
                None,
                t,
                0.2,
                *duration_years,
                HazardChannel::CropFailure,
                *loss,
                Field::Radial {
                    r_km: *radius_km,
                    peak: *loss,
                    death: 0.0,
                },
                Losses::default(),
            )
        }
        EventParams::Greenhouse {
            warming_k,
            duration_years,
            ..
        } => {
            crop = (0.03 * warming_k).min(0.3);
            node(
                ev,
                nk,
                None,
                t,
                5000.0,
                *duration_years,
                HazardChannel::Heat,
                *warming_k,
                Field::Global {
                    peak: *warming_k,
                    death: 0.0,
                },
                Losses::default(),
            )
        }
        EventParams::Pandemic {
            attack,
            mortality,
            speed_km_yr,
            duration_years,
            ..
        }
        | EventParams::EngineeredEpidemic {
            attack,
            mortality,
            speed_km_yr,
            duration_years,
            ..
        } => {
            crop = (0.8 * mortality).min(0.5);
            node(
                ev,
                nk,
                None,
                t,
                0.2,
                *duration_years,
                HazardChannel::Disease,
                *mortality,
                Field::Spread {
                    peak: *attack,
                    death: *mortality,
                    speed_km_yr: *speed_km_yr,
                },
                Losses::default(),
            )
        }
        EventParams::NuclearWar {
            share_used,
            warhead_kt,
            total_mt,
            targets,
            soot_tg,
            strikes_per_target,
            ..
        } => {
            infra = (0.2 + share_used).min(0.9);
            cooling = physics::soot_cooling_k(aloft(*soot_tg));
            efold = 5.0;
            node(
                ev,
                nk,
                None,
                t,
                0.0,
                7.0 * DAY_YEARS,
                HazardChannel::Blast,
                *total_mt,
                Field::Targets {
                    targets: targets.clone(),
                    yield_kt: *warhead_kt,
                    strikes: *strikes_per_target,
                },
                l_infra(infra),
            )
        }
        EventParams::ReactorAccident {
            severity,
            contamination_km,
            ..
        } => node(
            ev,
            nk,
            None,
            t,
            0.0,
            30.0,
            HazardChannel::Radiation,
            *severity,
            Field::Radial {
                r_km: contamination_km / 2.0,
                peak: *severity,
                death: 5e-5 + 2e-4 * severity,
            },
            Losses {
                displaced: 0.3,
                ..Losses::default()
            },
        ),
        EventParams::StationFall {
            surviving_t,
            footprint_km,
            ..
        } => node(
            ev,
            nk,
            None,
            t,
            0.0,
            HOUR_YEARS,
            HazardChannel::Debris,
            *surviving_t,
            Field::Radial {
                r_km: *footprint_km,
                peak: *surviving_t,
                death: 2e-5,
            },
            Losses {
                infrastructure: 1e-4,
                ..Losses::default()
            },
        ),
    };
    if infra != 0.0 {
        nd.losses.infrastructure = infra.max(0.0);
    }
    Primary {
        node: nd,
        extra,
        cooling,
        efold,
        crop,
        crop_r,
    }
}

fn survived(nodes: &[ChainNode]) -> f64 {
    nodes
        .iter()
        .fold(1.0, |s, n| s * (1.0 - n.losses.deaths * n.pop_share))
}

fn grow(ctx: &ChainCtx<'_>, ev: &Event) -> Vec<ChainNode> {
    let planet = ctx.planet;
    let p = primary(ev, planet);
    let (cooling, efold) = (p.cooling, p.efold);
    let (mut crop, mut crop_r) = (p.crop, p.crop_r);
    let primary_global = p.node.field.is_global();
    let primary_field = p.node.field.clone();
    let root = p.node.id.clone();
    let mut nodes = vec![aggregate(p.node, planet)];
    nodes.extend(p.extra.into_iter().map(|n| aggregate(n, planet)));
    let t = ev.t;
    let mut last = root.clone();
    let roll = |stage: &str| ctx.root.sub(("chain", ev.id.to_string(), stage)).unit(0u8);
    if cooling >= 0.3 {
        let pulse = node(
            ev,
            NodeKind::DustVeil,
            Some(root.clone()),
            t + 0.02,
            0.25,
            3.0 * efold,
            HazardChannel::Cooling,
            cooling,
            Field::Global {
                peak: cooling,
                death: 0.0,
            },
            Losses::default(),
        );
        last = pulse.id.clone();
        nodes.push(pulse);
        crop = crop.max(physics::crop_loss_from_cooling(cooling));
        crop_r = None;
    }
    let mut famine_share = 0.0;
    let mut eaten = 0.0;
    if crop >= 0.1 {
        let dur = if cooling >= 0.3 {
            efold
        } else {
            ev.params.duration_years().unwrap_or(1.5)
        }
        .max(1.0);
        let f = match crop_r {
            None => Field::Global {
                peak: crop,
                death: 0.0,
            },
            Some(r) => Field::Radial {
                r_km: r,
                peak: crop,
                death: 0.0,
            },
        };
        let cf = node(
            ev,
            NodeKind::CropFailure,
            Some(last.clone()),
            t + 0.1,
            0.4,
            dur,
            HazardChannel::CropFailure,
            crop,
            f,
            Losses {
                crops: crop,
                ..Losses::default()
            },
        );
        let cf = aggregate(cf, planet);
        last = cf.id.clone();
        nodes.push(cf);
        let total = planet.total_population();
        let storage = planet
            .regions
            .iter()
            .map(|r| r.population * r.storage_years)
            .sum::<f64>()
            / total;
        let reserve = (0.2 + 0.2 * storage).min(0.45);
        eaten = if crop_r.is_none() {
            crop
        } else {
            crop * (1.0 - TRADE_RELIEF)
        };
        famine_share = physics::famine_death_share(eaten, reserve);
        if famine_share >= 1e-4 {
            let hf = match crop_r {
                None => Field::Global {
                    peak: crop,
                    death: famine_share,
                },
                Some(r) => Field::Radial {
                    r_km: r,
                    peak: crop,
                    death: famine_share,
                },
            };
            let fam = node(
                ev,
                NodeKind::Famine,
                Some(last.clone()),
                t + 0.1 + storage.min(1.0),
                0.3,
                dur + 1.0,
                HazardChannel::Hunger,
                crop,
                hf,
                Losses::default(),
            );
            let fam = aggregate(fam, planet);
            last = fam.id.clone();
            nodes.push(fam);
        }
    }
    // p5 7.5 fix: the runaway greenhouse is caused by the root and counts in the social cascade.
    if let EventParams::Greenhouse {
        runaway: true,
        runaway_onset_years: Some(onset),
        runaway_warming_k: Some(rw),
        duration_years,
        ..
    } = ev.params
    {
        nodes.push(node(
            ev,
            NodeKind::RunawayGreenhouse,
            Some(root.clone()),
            t + onset,
            1000.0,
            (duration_years - onset).max(100.0),
            HazardChannel::Heat,
            rw,
            Field::Global {
                peak: rw,
                death: 0.99,
            },
            Losses {
                deaths: 0.99,
                crops: 1.0,
                infrastructure: 0.9,
                knowledge: 0.9,
                displaced: 0.0,
            },
        ));
    }
    if ctx.cascade == CascadeMode::Physical {
        return nodes;
    }
    let share = nodes.iter().map(|n| n.pop_share).fold(0.0, f64::max);
    if share <= 0.0 {
        return nodes;
    }
    let polity = share.max(polity_share(ev, planet));
    let local_deaths = ((1.0 - survived(&nodes)) / polity).min(1.0);
    let infra = (nodes
        .iter()
        .map(|n| n.losses.infrastructure * n.pop_share)
        .fold(0.0, f64::max)
        / polity)
        .min(1.0);
    let moved = (nodes
        .iter()
        .map(|n| n.losses.displaced * n.pop_share)
        .fold(0.0, f64::max)
        / polity)
        .min(1.0);
    let pressure =
        (3.0 * famine_share + 2.0 * local_deaths + 0.2 * (eaten - 0.2).max(0.0) + 0.3 * infra)
            .min(0.8);
    let displaced = moved.max(pressure);
    let fp = footprint_radius(&primary_field, planet);
    let downstream = |peak: f64, death: f64| -> Field {
        if primary_global || (crop_r.is_none() && (cooling >= 0.3 || crop >= 0.1)) {
            Field::Global { peak, death }
        } else {
            Field::Radial {
                r_km: crop_r.unwrap_or(fp).max(300.0),
                peak,
                death,
            }
        }
    };
    if displaced < 0.03 {
        return nodes;
    }
    let delay = 0.3 + (0.2 * efold).min(1.5);
    let rf = node(
        ev,
        NodeKind::Refugees,
        Some(last.clone()),
        t + delay,
        0.5,
        3.0 + 6.0 * displaced,
        HazardChannel::Displacement,
        displaced,
        downstream(displaced, 0.03 * displaced),
        Losses {
            displaced,
            ..Losses::default()
        },
    );
    let rf = aggregate(rf, planet);
    last = rf.id.clone();
    nodes.push(rf);
    let mut war = false;
    if pressure >= 0.05 && ev.kind != Kind::NuclearWar {
        let p_war = (2.5 * pressure).min(0.85) * if famine_share >= 0.01 { 1.0 } else { 0.3 };
        if roll("war") < p_war {
            war = true;
            let intensity = (0.02 + 0.4 * pressure).min(0.25);
            let wn = node(
                ev,
                NodeKind::War,
                Some(last.clone()),
                t + delay + 0.8,
                1.0,
                3.0 + 12.0 * pressure,
                HazardChannel::War,
                intensity,
                downstream(intensity, 0.4 * intensity),
                Losses {
                    displaced: (2.0 * intensity).min(0.5),
                    infrastructure: (2.0 * intensity).min(0.7),
                    ..Losses::default()
                },
            );
            let wn = aggregate(wn, planet);
            last = wn.id.clone();
            nodes.push(wn);
        }
    }
    war |= ev.kind == Kind::NuclearWar;
    let deaths = ((1.0 - survived(&nodes)) / polity).min(1.0);
    if deaths >= 0.05 || war {
        let p_fall = (2.0 * deaths + if war { 0.25 } else { 0.0 } + 0.5 * pressure).min(0.95);
        if roll("state_fall") < p_fall {
            let sf = node(
                ev,
                NodeKind::StateCollapse,
                Some(last.clone()),
                t + delay + 2.0,
                2.0,
                5.0 + 25.0 * (2.0 * deaths).min(1.0),
                HazardChannel::StateCollapse,
                p_fall,
                downstream(p_fall, 0.01),
                l_infra((0.2 + deaths).min(0.8)),
            );
            let sf = aggregate(sf, planet);
            let sid = sf.id.clone();
            nodes.push(sf);
            let know = (0.05 + 1.2 * deaths).min(0.9);
            let kn = node(
                ev,
                NodeKind::KnowledgeLoss,
                Some(sid),
                t + delay + 4.0,
                10.0,
                30.0 + 150.0 * deaths.min(1.0),
                HazardChannel::KnowledgeLoss,
                know,
                downstream(know, 0.0),
                Losses {
                    knowledge: know,
                    ..Losses::default()
                },
            );
            nodes.push(aggregate(kn, planet));
        }
    }
    nodes
}

/// [NEW] (p5 8.9) Aftershocks of an earthquake within a year (Reasenberg & Jones 1989; Bath 1965).
fn aftershocks(ctx: &ChainCtx<'_>, ev: &Event) -> Vec<ChainNode> {
    let EventParams::Earthquake {
        mw,
        offshore,
        depth_km,
        ..
    } = ev.params
    else {
        return Vec::new();
    };
    let floor = (mw - 2.0).max(5.0);
    if floor >= mw - physics::BATH_DM {
        return Vec::new();
    }
    let horizon = AFTERSHOCK_DAYS;
    let mean = physics::aftershock_n(mw, floor, 0.0, horizon);
    let mut rng = ctx.root.sub(("aftershock", ev.id.to_string())).seq();
    let count = rng.poisson(mean) as usize;
    let p1 = 1.0 - physics::RJ_P;
    let f = |t: f64| powf(t + physics::RJ_C, p1) / p1;
    let (f0, f1) = (f(0.0), f(horizon));
    let mut shocks: Vec<(f64, f64)> = (0..count)
        .map(|_| {
            let u = rng.unit();
            let ft = f0 + u * (f1 - f0);
            let days = (powf(ft * p1, 1.0 / p1) - physics::RJ_C).clamp(0.0, horizon);
            let m = physics::aftershock_magnitude(mw, floor, rng.unit_open());
            (days, m)
        })
        .collect();
    shocks.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.total_cmp(&b.0)));
    shocks.truncate(MAX_AFTERSHOCKS);
    shocks.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
    shocks
        .into_iter()
        .enumerate()
        .map(|(k, (days, m))| {
            let rupture = physics::rupture_length_km(m);
            let f = Field::Mmi {
                mw: m,
                rupture_km: rupture,
                r_eq_km: physics::rupture_equivalent_radius_km(m),
                standoff_km: if offshore { 70.0 } else { 0.0 },
                depth_km,
            };
            let mut n = node(
                ev,
                NodeKind::Aftershock,
                Some(format!("{}/earthquake", ev.id)),
                ev.t + days * DAY_YEARS,
                0.0,
                HOUR_YEARS,
                HazardChannel::Shaking,
                m,
                f,
                Losses::default(),
            );
            n.id = format!("{}/aftershock{k}", ev.id);
            // Not aggregated: aftershocks act through point hazard only (cheap chains for small quakes).
            n.pop_share = 0.0;
            n
        })
        .collect()
}

/// Build the chain of an event. Deflected events have no nodes.
pub fn build_chain(ctx: &ChainCtx<'_>, ev: &Event) -> Chain {
    let (nodes, after) = if ev.deflected {
        (Vec::new(), Vec::new())
    } else {
        (
            grow(ctx, ev),
            if ctx.aftershocks {
                aftershocks(ctx, ev)
            } else {
                Vec::new()
            },
        )
    };
    let mut w = Losses::default();
    let mut surv = 1.0;
    for n in &nodes {
        let s = n.pop_share;
        surv *= 1.0 - n.losses.deaths * s;
        w.displaced = w.displaced.max(n.losses.displaced * s);
        w.crops = w.crops.max(n.losses.crops * s);
        w.infrastructure = w.infrastructure.max(n.losses.infrastructure * s);
        w.knowledge = w.knowledge.max(n.losses.knowledge * s);
    }
    w.deaths = 1.0 - surv;
    let (r, g) = (ctx.planet.radius_km, ctx.planet.g);
    let t_end = nodes
        .iter()
        .chain(after.iter())
        .map(|n| n.t_end)
        .fold(ev.t, f64::max);
    let t_eff = nodes
        .iter()
        .chain(after.iter())
        .map(|n| n.t_end + max_delay_years(&n.field, r, g))
        .fold(ev.t, f64::max);
    Chain {
        event: ev.id,
        kind: ev.kind,
        t: ev.t,
        scale: ev.scale,
        lat: ev.lat,
        lon: ev.lon,
        stages: nodes.iter().map(|n| n.kind).collect(),
        nodes,
        aftershocks: after,
        precursors: ev.precursors.clone(),
        world_losses: w,
        t_end,
        t_end_effective: t_eff,
    }
}

/// [NEW] (p5 8.2) A region-level shock for the society, economy and demography subsystems.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shock {
    pub event: EventId,
    pub region: String,
    /// First time any physical node reaches the region, years.
    pub t: f64,
    pub food_deficit: f64,
    pub infra_loss: f64,
    pub deaths: f64,
    pub displaced: f64,
}

/// [NEW] Local damage weight in [0, 1] of a node's field value `v` at distance `d_km`: how much of the
/// node's infrastructure / displacement loss a point receives. Fields that stay positive at every
/// distance (overpressure, ash, MMI) get physical thresholds, and nothing outside 2.5x the footprint.
/// Thresholds [unverified]: 1 psi light damage .. 5 psi buildings destroyed; MMI 6 light .. 10
/// destructive; 1 cm ash .. 30 cm roof collapse; 0.5 m .. 10 m coastal wave.
pub fn damage_weight(field: &Field, v: f64, peak: f64, d_km: f64, planet: &PlanetInput) -> f64 {
    let ramp = |x: f64, lo: f64, hi: f64| ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    let w = match field {
        Field::Global { .. } | Field::Spread { .. } => return 1.0,
        Field::Radial { .. } => {
            return if peak > 0.0 {
                (v / peak).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        Field::Mmi { .. } => ramp(v, 6.0, 10.0),
        Field::Blast { .. } | Field::Targets { .. } => ramp(v, 1.0, 5.0),
        Field::Ash { .. } => ramp(v, 0.01, 0.3),
        Field::WaveQuake { .. } | Field::WaveImpact { .. } => return ramp(v, 0.5, 10.0),
    };
    if d_km > 2.5 * footprint_radius(field, planet) {
        0.0
    } else {
        w
    }
}

/// Region shocks of the physical stages of a chain (fields read at region centres).
pub fn shocks(chain: &Chain, planet: &PlanetInput) -> Vec<Shock> {
    let mut out = Vec::new();
    for r in &planet.regions {
        let site = QuerySite {
            coast_km: r.coast_km,
            elev_m: r.elev_m,
        };
        let (mut surv, mut food, mut infra, mut moved, mut t0) =
            (1.0, 0.0f64, 0.0f64, 0.0f64, f64::INFINITY);
        for n in chain.nodes.iter().filter(|n| !n.kind.is_social()) {
            let (v, death, delay) = field_at(&n.field, n.lat, n.lon, r.lat, r.lon, site, planet);
            if !(v > 0.0 || death > 0.0) {
                continue;
            }
            t0 = t0.min(n.t_start + delay);
            surv *= 1.0 - death.clamp(0.0, 1.0);
            if matches!(n.kind, NodeKind::CropFailure | NodeKind::Famine)
                || n.channel == HazardChannel::CropFailure
            {
                let w = if n.peak > 0.0 {
                    (v / n.peak).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                food = food.max(n.losses.crops.max(n.peak) * w);
            }
            let w = damage_weight(
                &n.field,
                v,
                n.peak,
                distance_km(n.lat, n.lon, r.lat, r.lon, planet.radius_km),
                planet,
            );
            infra = infra.max(n.losses.infrastructure * w);
            moved = moved.max(n.losses.displaced * w);
        }
        let deaths = 1.0 - surv;
        if t0.is_finite() && (food > 0.0 || infra > 0.0 || deaths > 0.0 || moved > 0.0) {
            out.push(Shock {
                event: chain.event,
                region: r.id.clone(),
                t: t0,
                food_deficit: food.min(1.0),
                infra_loss: infra.min(1.0),
                deaths,
                displaced: moved.min(1.0),
            });
        }
    }
    out
}
