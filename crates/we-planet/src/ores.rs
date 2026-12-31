//! \[NEW\] What water, the heat of the ground, air and life lay down out of the matter of the planet itself.
//!
//! Nothing here is given: each ore is taken from something that has it, by something that moves it. Iron lay dissolved in the sea
//! until life let out oxygen; copper comes with the hot water of the melt over a sinking plate; tin and gold with the water of
//! rock that was pressed and molten again, and rivers wash the gold out; salt is what a sea or a lake leaves when the sun
//! takes the water; clay is worn rock; peat is plants that drowned before they could rot, and coal is old peat under other rock.
//! Rivers break the ground down as fast as it rises and lay it where it sinks and before their mouths; dead matter of the sea
//! that lies deep enough under it is cooked to oil and gas. Uranium goes with water that holds oxygen, until dead matter takes
//! that away.
//! The rock of a place has only so much of a metal, the buried carbon of a planet bounds its coal, and the salt in the sea
//! bounds the salt on the land. Amounts are kg on a m2 of ground, down to where it can be dug. Numbers marked \[A\] are rounded and
//! \[unverified\].

use crate::dawn::Step;
use crate::grid::Grid;
use crate::hydrology::{topo, Hydrology};
use crate::records::*;
use crate::relief::Relief;
use crate::stellar::GLOWS_W_KG;
use we_core::math::{self, clamp};

/// Metals in the crust of the Earth, parts of its weight (Rudnick & Gao 2003).
const COPPER: f64 = 27.0e-6;
const TIN: f64 = 1.7e-6;
const GOLD: f64 = 1.3e-9;
const URANIUM: f64 = 1.3e-6;
/// \[A\] Rock that melts over a sinking plate, and rock that is pressed and molten where lands meet, kg on a m2 of the strongest
/// border; rock under a vent.
const ARC_KG: f64 = 2.7e7;
const PRESSED_KG: f64 = 1.4e7;
const VENT_KG: f64 = 6.0e6;
/// \[A\] Part of the metal in such rock that hot water gathers within reach. Tin and gold stay in the last of the melt, so
/// more of them goes with the water. Uranium is no worse there than tin, but most of its veins are poor.
const GATHERED: [f64; 4] = [2.0e-3, 1.2e-2, 1.5e-2, 1.0e-4];
/// \[A\] Of the gold of the hills so much is washed out, and at every step of the way so much of it stays in the gravel.
const WASHED: f64 = 0.4;
const GRAVEL: f64 = 0.4;
/// \[A\] Iron that the ground gave to the sea before there was oxygen, kg a year on the whole Earth of today's heat, and the part that
/// came down on old land and still lies there.
const IRON_TO_SEA: f64 = 1.5e11;
const IRON_KEPT: f64 = 3.0e-3;
/// \[A\] For so long after life has begun to split water its oxygen goes into the rust of the sea, Gyr.
const RUSTS_GYR: f64 = 0.8;
/// \[A\] Clay that a m of water wears out of rock at 15 C, kg on a m2; for how long, years; and the part that rivers carry down.
const CLAY_KG_M: f64 = 0.04;
const WORN_YEARS: f64 = 5.0e4;
const CLAY_RUNS: f64 = 0.5;
/// \[A\] Salt in a km3 of river water, kg, and for how long a dry basin has gathered it, years; for how long an arm of the sea dries
/// up at the edge of a dry land.
const RIVER_SALT_KG_KM3: f64 = 1.0e8;
const BASIN_YEARS: f64 = 2.0e5;
const ARM_YEARS: f64 = 300.0;
/// \[A\] The salt on the land is at most as much as what is left in the sea.
const SALT_ON_LAND: f64 = 1.0;
/// \[A\] Part of what grows that never rots where the ground is always wet, at 5 C; it halves with every so many degrees; peat has
/// gathered since the last ice, years.
const DROWNS: f64 = 0.08;
const ROTS_K: f64 = 10.0;
const PEAT_YEARS: f64 = 8000.0;
/// \[A\] Of all dead matter that is buried this part lies as coal in seams (the Earth: 1e16 kg out of 1.5e19).
const IN_SEAMS: f64 = 7.0e-4;
/// Rock that a mm of rise in a year brings up on a m2, kg.
const ROCK_KG_MM: f64 = 2.7;
/// \[A\] Water that runs off with which streams carry half of it away, mm a year.
const CARRIES_MM: f64 = 30.0;
/// \[A\] So long the broken rock gathers until plates swallow it or fold it up again, years (the Earth: 2.7e21 kg at 2e13 kg a
/// year), and the part of what a river carries that stays in each cell of sinking ground on its way.
const PILES_YEARS: f64 = 1.3e8;
const SINKS_KEEP: f64 = 0.5;
/// \[A\] Where the rivers end half of it lies; waves and its own weight take the other half on.
const AT_MOUTH: f64 = 0.5;
const SILT_KG_M3: f64 = 2300.0;
/// Heat that such rock carries, W/(m K); dead matter becomes oil from so many C on, and has given its last gas at so many.
const SILT_CARRIES: f64 = 2.5;
const COOKS_C: (f64, f64) = (60.0, 225.0);
/// \[A\] Of the dead matter that was cooked so much is caught as oil and gas under tight rock (the Earth: some 1.5e15 kg).
const CAUGHT: f64 = 7.0e-3;
/// \[A\] Oxygen of the air at which water takes half as much uranium out of worn rock as it ever can, bar; the part of it that it
/// gathers into ore, where dead matter meets it, and elsewhere.
const LOOSENS_O2: f64 = 5.0e-3;
const LEACHED: f64 = 3.0e-4;
const DEAD_TAKES: f64 = 0.4;
const BARE_TAKES: f64 = 0.02;
/// \[A\] Amount at which a country is half as rich in it as can be, kg on a m2.
const HALF: [(Resource, f64); 10] = [
    (Resource::Iron, 1500.0),
    (Resource::Copper, 1.6),
    (Resource::Tin, 0.35),
    (Resource::Gold, 1.5e-4),
    (Resource::Salt, 6.0e3),
    (Resource::Clay, 1200.0),
    (Resource::Coal, 150.0),
    (Resource::Peat, 250.0),
    (Resource::Oil, 30.0),
    (Resource::Uranium, 1.0e-2),
];

/// What lies in a country so rich in it, kg on a m2; 0 for what is not dug.
pub fn lies_kg_m2(of: Resource, rich: f64) -> f64 {
    let half = HALF.iter().find(|x| x.0 == of).map_or(0.0, |x| x.1);
    let rich = clamp(rich, 0.0, 0.999);
    half * rich / (1.0 - rich)
}

/// What the ores are made from.
pub struct Matter<'a> {
    pub g: &'a Grid,
    pub relief: &'a Relief,
    pub atmosphere: &'a Atmosphere,
    pub interior: &'a Interior,
    pub body: &'a Body,
    /// Heavy metals in the matter of the star against the Sun.
    pub metals: f64,
    pub age_gyr: f64,
    pub h: &'a [f64],
    pub sea: &'a [bool],
    pub t_c: &'a [f64],
    pub precip: &'a [f64],
    pub pet: &'a [f64],
    pub runoff: &'a [f64],
    pub hyd: &'a Hydrology,
    pub ice: &'a [bool],
    pub wetland: &'a [bool],
    /// What grows, g of dry matter on a m2 in a year.
    pub npp: &'a [f64],
    /// How fast the ground rises, mm a year, and with it what the rivers wear off.
    pub rises_mm: &'a [f64],
    /// Salt of the sea, g/kg: in the mean, and of each cell.
    pub salt: (f64, &'a [f64]),
    /// Luck of the place for each of three kinds, 0..1.
    pub luck: &'a [[f64; 3]],
}

/// kg on a m2 of each cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Ores {
    pub iron: Vec<f64>,
    pub copper: Vec<f64>,
    pub tin: Vec<f64>,
    pub gold: Vec<f64>,
    pub salt: Vec<f64>,
    pub clay: Vec<f64>,
    pub coal: Vec<f64>,
    pub peat: Vec<f64>,
    /// Oil and gas.
    pub oil: Vec<f64>,
    pub uranium: Vec<f64>,
}

impl Ores {
    /// How rich each cell is, 0..1.
    pub fn rich(&self) -> [(Resource, Vec<f64>); 10] {
        let all = [
            &self.iron,
            &self.copper,
            &self.tin,
            &self.gold,
            &self.salt,
            &self.clay,
            &self.coal,
            &self.peat,
            &self.oil,
            &self.uranium,
        ];
        std::array::from_fn(|k| {
            let (of, half) = HALF[k];
            (of, all[k].iter().map(|kg| kg / (kg + half)).collect())
        })
    }
}

/// Lays `all` kg down on the cells by their weights, kg on a m2 of each.
fn lay(all: f64, weight: &[f64], area: &dyn Fn(usize) -> f64) -> Vec<f64> {
    let sum: f64 = weight.iter().enumerate().map(|(i, w)| w * area(i)).sum();
    if !(sum > 0.0) {
        return vec![0.0; weight.len()];
    }
    weight.iter().map(|w| all * w / sum).collect()
}

/// Lets what the rivers carry run down: each cell gives `load` kg, and at every step the part `stays(i)` is laid down. All of it
/// stays somewhere; what comes to the sea lies at the mouth. Back come kg on a m2.
fn wash(
    m: &Matter<'_>,
    load: Vec<f64>,
    stays: &dyn Fn(usize) -> f64,
    area: &dyn Fn(usize) -> f64,
) -> Vec<f64> {
    let mut runs = load;
    let mut laid = vec![0.0; m.g.n];
    for i in topo(&m.hyd.rec) {
        let i = i as usize;
        let to = m.hyd.rec[i];
        if m.sea[i] || to < 0 {
            laid[i] += runs[i];
            continue;
        }
        let here = runs[i] * clamp(stays(i), 0.0, 1.0);
        laid[i] += here;
        runs[to as usize] += runs[i] - here;
    }
    (0..m.g.n).map(|i| laid[i] / area(i)).collect()
}

/// Rock that streams have broken in a cell, kg on a m2: old mountains stand still, so it is what rises, if water carries it off.
fn broken(m: &Matter<'_>, i: usize) -> f64 {
    if m.sea[i] {
        return 0.0;
    }
    m.rises_mm[i] * ROCK_KG_MM * m.runoff[i] / (m.runoff[i] + CARRIES_MM) * PILES_YEARS
}

/// Broken rock that the rivers have laid down, kg on a m2.
fn silt(m: &Matter<'_>, sinks: &dyn Fn(usize) -> bool, area: &dyn Fn(usize) -> f64) -> Vec<f64> {
    let load = (0..m.g.n).map(|i| broken(m, i) * area(i)).collect();
    let stays = |i: usize| {
        if m.hyd.lake[i] >= 0 {
            1.0
        } else if sinks(i) {
            SINKS_KEEP
        } else {
            0.0
        }
    };
    let laid = wash(m, load, &stays, area);
    let mut out = laid.clone();
    for i in (0..m.g.n).filter(|&i| m.sea[i] && laid[i] > 0.0) {
        let on: Vec<usize> = (m.g.nbr[i].iter().map(|&j| j as usize))
            .filter(|&j| m.sea[j])
            .collect();
        if on.is_empty() {
            continue;
        }
        let goes = (1.0 - AT_MOUTH) * laid[i];
        out[i] -= goes;
        for &j in &on {
            out[j] += goes * area(i) / on.len() as f64 / area(j);
        }
    }
    out
}

/// Lays the ores of a planet down.
pub fn lay_down(m: &Matter<'_>) -> Ores {
    let (g, n) = (m.g, m.g.n);
    let area = |i: usize| g.frac[i] * m.body.area_km2 * 1.0e6;
    let whole = m.body.area_km2 * 1.0e6;
    let plates = m.interior.plate_tectonics;
    let rel = m.relief;
    let near = |i: usize, kinds: &[Boundary], wide: f64| {
        if !plates || !kinds.contains(&rel.kind[i]) {
            return 0.0;
        }
        let d = f64::from(rel.dist[i]) / wide;
        rel.strength[i] * math::exp(-d * d)
    };
    let warm = m.interior.heat_flow_w_m2 / 0.087;
    let wet = m.atmosphere.water_state.is_condensed();
    // Hot water moves the metals; where there is none they stay in the rock.
    let brines = if wet { warm } else { 0.0 };
    let gathered = |k: usize, part: f64, rock_kg: f64, luck: f64| {
        // No more than the rock had, however lucky the place.
        (rock_kg * part) * (GATHERED[k] * brines * 2.0 * luck).min(0.5)
    };
    let arc = |i: usize| {
        ARC_KG * near(i, &[Boundary::Subduction, Boundary::IslandArc], 2.0)
            + VENT_KG * rel.volcano[i]
    };
    let pressed = |i: usize| {
        if rel.continental[i] {
            PRESSED_KG * near(i, &[Boundary::Collision], 2.4)
        } else {
            0.0
        }
    };
    let copper: Vec<f64> = (0..n)
        .map(|i| gathered(0, COPPER * m.metals, arc(i), m.luck[i][1]))
        .collect();
    let tin: Vec<f64> = (0..n)
        .map(|i| gathered(1, TIN * m.metals, pressed(i), m.luck[i][2]))
        .collect();
    let veins: Vec<f64> = (0..n)
        .map(|i| gathered(2, GOLD * m.metals, pressed(i) + 0.3 * arc(i), m.luck[i][0]))
        .collect();
    let gold = if wet && !m.sea.iter().all(|&s| s) {
        let load = (0..n)
            .map(|i| {
                if m.sea[i] {
                    0.0
                } else {
                    WASHED * veins[i] * area(i)
                }
            })
            .collect();
        let washed = wash(m, load, &|_| GRAVEL, &area);
        (0..n).map(|i| if m.sea[i] { veins[i] } else { (1.0 - WASHED) * veins[i] } + washed[i]).collect()
    } else {
        veins
    };

    // Iron: the sea holds it until something gives it oxygen.
    let dawn = &m.atmosphere.dawn;
    let rust = m.interior.crust.get(Oxide::FeO);
    let old = |i: usize| rel.continental[i] && (!plates || rel.dist[i] >= 3);
    let mut iron = vec![0.0; n];
    if let Some(from) = dawn.at(Step::WaterSplit) {
        let years = (m.age_gyr - from).clamp(0.0, RUSTS_GYR) * 1.0e9;
        // The ground of a young planet is hotter.
        let gave = IRON_TO_SEA * whole / 5.101e14
            * m.interior.volcanism_index.max(0.1)
            * 2.0
            * (rust / 0.07)
            * years;
        let weight: Vec<f64> = (0..n)
            .map(|i| if old(i) { m.luck[i][0] } else { 0.0 })
            .collect();
        iron = lay(gave * IRON_KEPT, &weight, &area);
    }
    // Clay, and the rust that stays where rain has washed the rest out of the rock.
    let wear: Vec<f64> = (0..n)
        .map(|i| {
            if m.sea[i] || m.ice[i] {
                return 0.0;
            }
            let speed = math::exp((m.t_c[i] - 15.0) / 13.7).min(4.0);
            CLAY_KG_M * m.runoff[i] / 1000.0 * speed * WORN_YEARS
        })
        .collect();
    let slow = |i: usize| {
        let to = m.hyd.rec[i];
        let drop = if to >= 0 {
            m.hyd.surface[i] - m.hyd.surface[to as usize]
        } else {
            0.0
        };
        if m.hyd.lake[i] >= 0 {
            1.0
        } else {
            0.1 + 0.4 / (1.0 + drop / 100.0)
        }
    };
    let down = wash(
        m,
        (0..n).map(|i| CLAY_RUNS * wear[i] * area(i)).collect(),
        &slow,
        &area,
    );
    let clay: Vec<f64> = (0..n)
        .map(|i| (1.0 - CLAY_RUNS) * wear[i] + down[i])
        .collect();
    for i in 0..n {
        // The worn rock had its iron too, and warm rain leaves it.
        let left = if m.t_c[i] > 18.0 { 0.5 } else { 0.05 };
        iron[i] += wear[i] * rust / 0.16 * left * m.luck[i][1];
        iron[i] += rel.volcano[i] * VENT_KG * rust * 2.0e-4 * m.luck[i][0];
    }

    // Ground that sinks and is filled up: at the foot of mountains and in rifts.
    let sinks = |i: usize| {
        let foot = matches!(rel.kind[i], Boundary::Collision | Boundary::Subduction)
            && (2..=6).contains(&rel.dist[i]);
        let rift = rel.kind[i] == Boundary::Rift && rel.dist[i] <= 3;
        plates && rel.continental[i] && (foot || rift)
    };

    // Salt: a basin without a way out keeps what its rivers bring, and an arm of the sea dries up where the sun takes more than
    // falls and the ground sinks.
    let mut salt = vec![0.0; n];
    let dries = |i: usize| ((m.pet[i] - m.precip[i]) / 1000.0).max(0.0);
    if wet {
        for lk in m.hyd.lakes.iter().filter(|l| l.endorheic) {
            let kg: f64 = lk
                .cells
                .iter()
                .map(|&c| m.hyd.flow[c as usize])
                .fold(0.0, f64::max);
            let on: f64 = lk.cells.iter().map(|&c| area(c as usize)).sum();
            for &c in &lk.cells {
                salt[c as usize] += kg * RIVER_SALT_KG_KM3 * BASIN_YEARS / on;
            }
        }
        for &t in &m.hyd.terminal {
            let t = t as usize;
            if m.hyd.lake[t] < 0 {
                salt[t] += m.hyd.flow[t] * RIVER_SALT_KG_KM3 * BASIN_YEARS / area(t);
            }
        }
        let (mean, of) = m.salt;
        for i in (0..n).filter(|&i| rel.continental[i]) {
            let shelf = m.sea[i] && m.h[i] > -400.0;
            // On a dry shore lagoons dry up today, of the water that lies before it.
            let (sum, count) = (g.nbr[i].iter().map(|&j| j as usize))
                .filter(|&j| !m.sea[i] && m.sea[j])
                .fold((0.0, 0.0), |(s, c), j| (s + of[j], c + 1.0));
            let comes = if shelf {
                of[i]
            } else if m.h[i] < 1500.0 && sinks(i) {
                mean
            } else if count > 0.0 && m.h[i] < 300.0 {
                sum / count
            } else {
                continue;
            };
            salt[i] += dries(i) * comes * ARM_YEARS * 2.0 * m.luck[i][2];
        }
        let on_land: f64 = (0..n).map(|i| salt[i] * area(i)).sum();
        let in_sea = m.atmosphere.surface_water_km3 * 1.0e12 * mean / 1000.0;
        let most = (SALT_ON_LAND * in_sea / on_land.max(1.0)).min(1.0);
        for s in &mut salt {
            *s *= most;
        }
    }

    // Peat, and out of old peat coal.
    let mut peat = vec![0.0; n];
    if m.atmosphere.land_plants {
        for i in (0..n).filter(|&i| !m.sea[i] && !m.ice[i] && m.hyd.lake[i] < 0) {
            let soaked = if m.wetland[i] {
                1.0
            } else {
                // Part of the ground that stands under water because more falls than dries.
                0.3 * clamp(m.precip[i] / m.pet[i].max(200.0) - 1.0, 0.0, 1.0)
            };
            let rots = math::exp(std::f64::consts::LN_2 * (m.t_c[i] - 5.0) / ROTS_K);
            peat[i] = m.npp[i] / 1000.0 * (DROWNS / rots).min(0.3) * soaked * PEAT_YEARS;
        }
    }
    let covered = dawn
        .at(Step::LandCover)
        .map_or(0.0, |t| (m.age_gyr - t).max(0.0));
    let mut coal = vec![0.0; n];
    let dead_kg = m.atmosphere.carbon.buried * 1.0e5 / m.body.gravity_ms2 * 12.0 / 44.0 * whole;
    if covered > 0.0 {
        let weight: Vec<f64> = (0..n)
            .map(|i| {
                // It has to sink under other rock before it is worn away: at the foot of mountains, in rifts, in great marshes.
                let sinks = sinks(i) || m.wetland[i];
                let low = m.h[i] > -200.0 && m.h[i] < 1500.0;
                if !(rel.continental[i] && sinks && low) {
                    return 0.0;
                }
                // The marshes of old times lay where rain and growth are great now or were then.
                let grew = m.npp[i] / 1000.0 + 0.2;
                let damp = clamp(m.precip[i] / m.pet[i].max(50.0), 0.1, 1.5);
                grew * damp * m.luck[i][0]
            })
            .collect();
        // Part of the time since plants came to the land that the oldest seams have lasted.
        let time = (covered / 0.4).min(1.0);
        coal = lay(dead_kg * IN_SEAMS * time, &weight, &area);
    }

    // Oil and gas: what grew in the sea and sank is buried where the rivers lay their load, and the ground cooks it from below.
    let silt = silt(m, &sinks, &area);
    let mut oil = vec![0.0; n];
    if dead_kg > 0.0 && wet {
        let in_sea = 1.0 - dawn.land_growth_kg_yr / dawn.growth_kg_yr.max(1.0e-9);
        let (grew, on) = (0..n).filter(|&i| m.sea[i]).fold((0.0, 0.0), |(s, a), i| {
            (s + m.npp[i] * area(i), a + area(i))
        });
        let mean = grew / on.max(1.0);
        // The floor of the deep sea goes down again with all that lies on it.
        let weight: Vec<f64> = (0..n)
            .map(|i| {
                let keeps = rel.continental[i] && (m.sea[i] || sinks(i));
                let grew = if m.sea[i] { m.npp[i] } else { mean };
                if keeps {
                    silt[i] * grew
                } else {
                    0.0
                }
            })
            .collect();
        let per_m = m.interior.heat_flow_w_m2 / SILT_CARRIES;
        let laid = lay(dead_kg * in_sea.max(0.0), &weight, &area);
        for i in (0..n).filter(|&i| laid[i] > 0.0) {
            let deep = silt[i] / SILT_KG_M3;
            let at = |t: f64| ((t - m.t_c[i]) / per_m).max(0.0);
            let cooked = (deep.min(at(COOKS_C.1)) - at(COOKS_C.0)).max(0.0) / deep;
            oil[i] = laid[i] * cooked * CAUGHT * 2.0 * m.luck[i][1];
        }
    }

    // Uranium stands in the rock as it warms it.
    let glows = m.interior.radiogenic_tw * 1.0e12
        / ((1.0 - m.body.cmf) * m.body.mass_earth * crate::consts::M_E * GLOWS_W_KG);
    let in_rock = URANIUM * glows;
    let o2 = m.atmosphere.partial(Gas::O2);
    let loose = if wet { o2 / (o2 + LOOSENS_O2) } else { 0.0 };
    let load = (0..n)
        .map(|i| broken(m, i) * in_rock * LEACHED * loose * area(i))
        .collect();
    let takes = |i: usize| {
        if m.hyd.lake[i] >= 0 || coal[i] > 0.0 || peat[i] > 0.1 * HALF[7].1 {
            DEAD_TAKES
        } else {
            BARE_TAKES
        }
    };
    let washed = wash(m, load, &takes, &area);
    let uranium: Vec<f64> = (0..n)
        .map(|i| {
            // What comes to the sea is spread through all of it.
            let laid = if m.sea[i] { 0.0 } else { washed[i] };
            laid * 2.0 * m.luck[i][2] + gathered(3, in_rock, pressed(i), m.luck[i][0])
        })
        .collect();
    Ores {
        iron,
        copper,
        tin,
        gold,
        salt,
        clay,
        coal,
        peat,
        oil,
        uranium,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_laid_down_is_what_there_was() {
        let area = |i: usize| 1.0 + i as f64;
        let laid = lay(500.0, &[0.0, 1.0, 3.0], &area);
        let sum: f64 = laid.iter().enumerate().map(|(i, x)| x * area(i)).sum();
        assert!((sum - 500.0).abs() < 1.0e-9 && laid[0] == 0.0 && laid[2] > laid[1]);
        assert_eq!(lay(500.0, &[0.0, 0.0], &area), vec![0.0, 0.0]);
    }
}
