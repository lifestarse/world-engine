//! Ice, wetlands, resources, biomes, seas and landmasses (s03 3.16-3.19), plus the [NEW]
//! productivity (8.6) and soil (8.7) columns.

use crate::dawn::{Dawn, Step, Waters, UNDER_ICE};
use crate::grid::Grid;
use crate::hydrology::{components, Hydrology};
use crate::noise::Noise;
use crate::records::*;
use crate::relief::Relief;
use serde::{Deserialize, Serialize};
use we_core::math::{self, clamp};

/// Ice and wetland masks (s03 3.16). The summer is the warmest of both solstices and the twelve
/// [NEW] monthly means (s03 8.5 "warmest month"), K, so a glacier never has a month at or above 5 C.
#[allow(clippy::too_many_arguments)]
pub fn ice_and_wetlands(
    n: usize,
    water: WaterState,
    land_plants: bool,
    sea: &[bool],
    tm: &[f64],
    tn: &[f64],
    ts: &[f64],
    months: &[[f64; 12]],
    precip: &[f64],
    pet: &[f64],
    hyd: &Hydrology,
) -> (Vec<bool>, Vec<bool>) {
    let mut ice = vec![false; n];
    let mut wetland = vec![false; n];
    if water.is_condensed() {
        for i in 0..n {
            let t = tm[i] - 273.15;
            let warm_month = months[i].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let summer_c = tn[i].max(ts[i]).max(warm_month) - 273.15;
            if sea[i] {
                ice[i] = t < -7.0;
            } else if summer_c < 0.0 || (t < -8.0 && summer_c < 5.0) {
                ice[i] = true;
            }
        }
    }
    if land_plants && water.is_condensed() {
        for i in 0..n {
            if sea[i] || hyd.lake[i] >= 0 || ice[i] {
                continue;
            }
            let r = hyd.rec[i];
            let drop = if r >= 0 {
                hyd.surface[i] - hyd.surface[r as usize]
            } else {
                0.0
            };
            let slope_ok = drop < 45.0 && hyd.h[i] < 300.0;
            let moist = precip[i] >= 0.9 * pet[i] && precip[i] > 500.0;
            if slope_ok && moist && tm[i] > 271.0 && hyd.flow[i] > 12.0 {
                wetland[i] = true;
            }
        }
    }
    (ice, wetland)
}

/// Everything `make_resources` reads.
pub struct ResourceInputs<'a> {
    pub relief: &'a Relief,
    pub atmosphere: &'a Atmosphere,
    pub interior: &'a Interior,
    pub star_age_gyr: f64,
    pub h: &'a [f64],
    pub sea: &'a [bool],
    pub tm: &'a [f64],
    pub precip: &'a [f64],
    pub pet: &'a [f64],
    pub runoff: &'a [f64],
    pub hyd: &'a Hydrology,
    pub ice: &'a [bool],
    pub wetland: &'a [bool],
}

/// Nine resource fields, 0..=1 (stream "resources" -> one Noise; s03 3.17). Coefficients come from
/// the embedded table `data/resources.json` (s03 8.4).
pub fn make_resources(g: &Grid, noise: &Noise, inp: &ResourceInputs<'_>) -> [Vec<f64>; 9] {
    let n = g.n;
    let mut res: [Vec<f64>; 9] = std::array::from_fn(|_| vec![0.0; n]);
    let tect = inp.interior.plate_tectonics;
    let atm = inp.atmosphere;
    let k = crate::tables::resources();
    let rad = clamp(
        inp.interior.radiogenic_tw / k.radiogenic_ref_tw,
        k.radiogenic_min,
        k.radiogenic_max,
    );
    let o2 = atm.partial(Gas::O2);
    let age = inp.star_age_gyr;
    let condensed = atm.water_state.is_condensed();
    let mut salty = vec![false; n];
    for &t in &inp.hyd.terminal {
        salty[t as usize] = true;
    }
    for lk in &inp.hyd.lakes {
        if lk.endorheic {
            for &c in &lk.cells {
                salty[c as usize] = true;
            }
        }
    }
    let patch = |p: f64| clamp((p - k.patch_lo) * k.patch_gain, 0.0, 1.0);
    for i in 0..n {
        let v = g.xyz[i];
        let pa = patch(0.5 + 0.5 * noise.fbm(v[0], v[1], v[2], 3, 5.3, 0.5));
        let pb = patch(0.5 + 0.5 * noise.fbm(v[0] + 7.7, v[1] - 3.3, v[2] + 1.1, 3, 6.1, 0.5));
        let pc = patch(0.5 + 0.5 * noise.fbm(v[0] - 2.9, v[1] + 8.8, v[2] - 6.2, 3, 4.7, 0.5));
        let rel = inp.relief;
        let b = if tect { rel.kind[i] } else { Boundary::None };
        let d = if tect { f64::from(rel.dist[i]) } else { 99.0 };
        let s = if tect { rel.strength[i] } else { 0.0 };
        let cont = rel.continental[i];
        let h = inp.h[i];
        let sea = inp.sea[i];
        let precip = inp.precip[i];
        let pet = inp.pet[i];
        let volcano = rel.volcano[i];
        let flow = inp.hyd.flow[i];
        let craton = cont && d >= k.craton_min_dist;
        let arc = if matches!(b, Boundary::Subduction | Boundary::IslandArc) {
            s * math::exp(-(d / k.arc_decay_steps) * (d / k.arc_decay_steps))
        } else {
            0.0
        };
        let orogen = if b == Boundary::Collision {
            s * math::exp(-(d / k.orogen_decay_steps) * (d / k.orogen_decay_steps))
        } else {
            0.0
        };
        let foreland = cont
            && matches!(b, Boundary::Collision | Boundary::Subduction)
            && (k.foreland_min_dist..=k.foreland_max_dist).contains(&d);
        let rift = cont && b == Boundary::Rift && d <= k.rift_max_dist;
        let low = h > k.lowland_min_m && h < k.lowland_max_m;
        let shelf = sea && h > k.shelf_min_m && cont;
        let arid = pet > k.arid_pet_ratio * precip && pet > 0.0;
        // iron: banded iron formations on cratons
        res[0][i] = if craton {
            clamp(
                (k.iron_craton_base
                    + if atm.photosynthesis && age > k.iron_bif_min_age_gyr {
                        k.iron_bif_bonus
                    } else {
                        0.0
                    })
                    * pa,
                0.0,
                1.0,
            )
        } else if volcano > 0.0 {
            k.iron_volcanic * volcano * pa
        } else {
            0.0
        };
        res[1][i] = clamp(
            (k.copper_arc * arc + k.copper_volcanic * volcano) * pb,
            0.0,
            1.0,
        );
        res[2][i] = if cont {
            clamp(k.orogen_metal * orogen * pc, 0.0, 1.0)
        } else {
            0.0
        };
        res[3][i] = if atm.land_plants
            && age > k.coal_min_age_gyr
            && cont
            && low
            && (foreland || inp.wetland[i] || (rift && precip > k.coal_rift_min_precip_mm))
        {
            clamp(
                (k.coal_base + k.coal_precip_gain * (precip / k.coal_precip_ref_mm).min(1.0)) * pa,
                0.0,
                1.0,
            )
        } else {
            0.0
        };
        res[4][i] = if atm.life && age > k.oil_min_age_gyr && (shelf || foreland || rift) {
            clamp(
                if shelf { k.oil_shelf } else { k.oil_basin }
                    * pb
                    * if atm.photosynthesis {
                        1.0
                    } else {
                        k.oil_without_photosynthesis
                    },
                0.0,
                1.0,
            )
        } else {
            0.0
        };
        res[5][i] = if condensed && (salty[i] || (arid && (foreland || rift)) || (shelf && arid)) {
            clamp(
                if salty[i] {
                    k.salt_terminal
                } else {
                    k.salt_arid
                } * (k.salt_base + k.salt_noise * pc),
                0.0,
                1.0,
            )
        } else {
            0.0
        };
        res[6][i] = if cont && (craton || orogen > k.radioactive_min_orogen) {
            clamp(
                (k.radioactive_base
                    + if o2 > k.radioactive_min_o2_bar {
                        k.radioactive_oxygen_bonus
                    } else {
                        0.0
                    })
                    * rad
                    * pc
                    * pa
                    * k.radioactive_gain,
                0.0,
                1.0,
            )
        } else {
            0.0
        };
        let t_c = inp.tm[i] - 273.15;
        let is_lake = inp.hyd.lake[i] >= 0;
        res[7][i] = if !sea && !is_lake && atm.land_plants && !inp.ice[i] && t_c > k.soil_min_t_c {
            let climate_ok = clamp(precip / k.soil_precip_ref_mm, 0.0, 1.0)
                * clamp((t_c - k.soil_min_t_c) / k.soil_t_span_c, 0.0, 1.0);
            let alluvial = clamp(flow / k.soil_alluvial_ref_km3y, 0.0, k.soil_alluvial_max);
            let volcanic = k.soil_volcanic * volcano;
            let flat = if h < k.soil_flat_below_m {
                1.0
            } else {
                clamp(
                    1.0 - (h - k.soil_flat_below_m) / k.soil_flat_span_m,
                    0.0,
                    1.0,
                )
            };
            clamp(
                (k.soil_climate * climate_ok + alluvial + volcanic) * flat,
                0.0,
                1.0,
            )
        } else {
            0.0
        };
        res[8][i] = if sea {
            0.0
        } else {
            let mut fresh = clamp(
                inp.runoff[i] / k.fresh_runoff_ref_mm,
                0.0,
                k.fresh_runoff_max,
            ) + clamp(flow / k.fresh_flow_ref_km3y, 0.0, k.fresh_flow_max);
            if is_lake {
                fresh = if inp.hyd.lakes[inp.hyd.lake[i] as usize].endorheic {
                    0.0
                } else {
                    1.0
                };
            }
            if inp.tm[i] < k.fresh_cold_below_k {
                fresh *= k.fresh_cold_factor;
            }
            clamp(fresh, 0.0, 1.0)
        };
    }
    res
}

/// Biome classification (s03 3.18), first match wins. A Whittaker-style scheme with the model's
/// own thresholds, read from the embedded table `data/biomes.json` (s03 8.4).
#[allow(clippy::too_many_arguments)]
pub fn classify_biome(
    t_c: f64,
    p: f64,
    plants: bool,
    ice: bool,
    sea: bool,
    is_lake: bool,
    wetland: bool,
    elev: f64,
) -> Biome {
    let b = crate::tables::biomes();
    if sea {
        return if ice { Biome::SeaIce } else { Biome::Ocean };
    }
    if is_lake {
        return Biome::Lake;
    }
    if ice {
        return Biome::IceSheet;
    }
    if !plants {
        return Biome::Barren;
    }
    if wetland {
        return Biome::Wetland;
    }
    if elev > b.alpine_elev_m && t_c < b.alpine_t_max_c {
        return Biome::Alpine;
    }
    if t_c < b.tundra_t_max_c {
        return Biome::Tundra;
    }
    if p < b.desert_p_base_mm + b.desert_p_per_c_mm * t_c.max(0.0) {
        return Biome::Desert;
    }
    if t_c < b.boreal_t_max_c {
        return if p >= b.taiga_p_min_mm {
            Biome::Taiga
        } else {
            Biome::Tundra
        };
    }
    if t_c < b.temperate_t_max_c {
        return if p < b.temperate_grassland_p_max_mm {
            Biome::Grassland
        } else if p < b.temperate_shrubland_p_max_mm {
            Biome::Shrubland
        } else if p >= b.temperate_rainforest_p_min_mm {
            Biome::TemperateRainforest
        } else {
            Biome::TemperateForest
        };
    }
    if p < b.tropical_shrubland_p_max_mm {
        Biome::Shrubland
    } else if p < b.savanna_p_max_mm {
        Biome::Savanna
    } else if p >= b.tropical_rainforest_p_min_mm {
        Biome::TropicalRainforest
    } else {
        Biome::TropicalSeasonalForest
    }
}

/// A connected sea component (s03 3.19).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sea {
    pub id: u32,
    pub kind: SeaKind,
    pub cells: Vec<u32>,
    pub area_km2: f64,
    pub max_depth_m: f64,
    pub frozen_share: f64,
}

/// A connected landmass (lake cells are land).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Landmass {
    pub id: u32,
    pub kind: LandKind,
    pub cells: Vec<u32>,
    pub area_km2: f64,
    pub max_elev_m: f64,
}

/// Seas and landmasses with their id columns (-1 = not applicable).
pub fn seas_and_land(
    g: &Grid,
    sea: &[bool],
    h: &[f64],
    ice: &[bool],
    area_km2: f64,
) -> (Vec<Sea>, Vec<i32>, Vec<Landmass>, Vec<i32>) {
    let n = g.n;
    let mut sea_id = vec![-1i32; n];
    let mut seas = Vec::new();
    for (sid, cells) in components(g, sea).into_iter().enumerate() {
        let a = cells.iter().map(|&c| g.frac[c as usize]).sum::<f64>() * area_km2;
        let kind = if a >= 0.05 * area_km2 {
            SeaKind::Ocean
        } else if cells.len() > 3 {
            SeaKind::Sea
        } else {
            SeaKind::InlandSea
        };
        for &c in &cells {
            sea_id[c as usize] = sid as i32;
        }
        let max_depth = -cells
            .iter()
            .map(|&c| h[c as usize])
            .fold(f64::INFINITY, f64::min);
        let frozen = cells.iter().filter(|&&c| ice[c as usize]).count() as f64 / cells.len() as f64;
        seas.push(Sea {
            id: sid as u32,
            kind,
            cells,
            area_km2: a,
            max_depth_m: max_depth,
            frozen_share: frozen,
        });
    }
    let land: Vec<bool> = sea.iter().map(|s| !s).collect();
    let mut land_id = vec![-1i32; n];
    let mut lands = Vec::new();
    for (cid, cells) in components(g, &land).into_iter().enumerate() {
        let a = cells.iter().map(|&c| g.frac[c as usize]).sum::<f64>() * area_km2;
        for &c in &cells {
            land_id[c as usize] = cid as i32;
        }
        let max_elev = cells
            .iter()
            .map(|&c| h[c as usize])
            .fold(f64::NEG_INFINITY, f64::max);
        let kind = if a >= 3.0e6 {
            LandKind::Continent
        } else {
            LandKind::Island
        };
        lands.push(Landmass {
            id: cid as u32,
            kind,
            cells,
            area_km2: a,
            max_elev_m: max_elev,
        });
    }
    (seas, sea_id, lands, land_id)
}

/// [NEW] (s03 8.6) Net primary productivity, g dry matter m-2 yr-1, Miami model (Lieth 1975):
/// `min(3000/(1 + exp(1.315 - 0.119 T)), 3000 (1 - exp(-0.000664 P)))`.
pub fn npp_miami(t_c: f64, precip_mm: f64) -> f64 {
    let by_t = 3000.0 / (1.0 + math::exp(1.315 - 0.119 * t_c));
    let by_p = 3000.0 * (1.0 - math::exp(-0.000664 * precip_mm.max(0.0)));
    by_t.min(by_p).max(0.0)
}

/// Dry matter in a kilogram of carbon that life binds, g.
pub const DRY_G_PER_KG_C: f64 = 1000.0 / 0.45;
/// \[A\] Land bears at most so much more than the warmth and rain of the place alone let expect.
const MOST_OF_MIAMI: f64 = 2.5;
/// \[A\] Shallow water, stirred to its floor and fed by rivers, against the open sea (Longhurst 1995), and its depth, m.
const SHALLOWS: (f64, f64) = (3.0, 200.0);
/// \[A\] Along the equator the winds draw deep water up: so much more, up to this latitude.
const DRAWN_UP: (f64, f64) = (2.0, 5.0);

/// A cell for [`growth_map`].
#[derive(Copy, Clone, Debug)]
pub struct GrowthCell {
    /// Lies under water: sea or lake.
    pub water: bool,
    pub ice: bool,
    pub depth_m: f64,
    pub lat_deg: f64,
    /// Light of the star over the year against the mean of the planet.
    pub light: f64,
    pub t_c: f64,
    pub precip_mm: f64,
    pub area_km2: f64,
}

/// \[NEW\] What grows in every cell, g of dry matter m-2 yr-1. The history of life says how much the planet binds on its
/// land and in its water ([`Dawn`]); the place only says where: on land warmth and rain, in water light and what stirs the
/// food up from the deep. A warm sea lies in layers and starves.
pub fn growth_map(dawn: &Dawn, cells: &[GrowthCell]) -> Vec<f64> {
    let by_light = dawn.at(Step::Light).is_some();
    let weigh = |c: &GrowthCell| {
        if c.water {
            if !by_light {
                return 1.0; // on the chemistry of rock and water
            }
            let layers = clamp(1.5 - 0.8 * (c.t_c - 10.0) / 15.0, 0.7, 1.5);
            let shallow = if c.depth_m < SHALLOWS.1 {
                SHALLOWS.0
            } else {
                1.0
            };
            let drawn = if c.lat_deg.abs() < DRAWN_UP.1 {
                DRAWN_UP.0
            } else {
                1.0
            };
            let under = if c.ice { UNDER_ICE } else { 1.0 };
            c.light * layers * shallow.max(drawn) * under
        } else if c.ice || c.light <= 0.0 {
            0.0
        } else {
            npp_miami(c.t_c, c.precip_mm)
        }
    };
    let weights: Vec<f64> = cells.iter().map(weigh).collect();
    let sum = |water: bool| -> f64 {
        let of = cells.iter().zip(&weights).filter(|(c, _)| c.water == water);
        of.map(|(c, w)| w * c.area_km2 * 1.0e6).sum()
    };
    // Life in the pores of the rock feeds nobody above.
    let in_water = if dawn.sea == Some(Waters::InRock) {
        0.0
    } else {
        dawn.growth_kg_yr - dawn.land_growth_kg_yr
    };
    let (grounds, waters) = (sum(false), sum(true));
    let (on_land, in_water) = (
        dawn.land_growth_kg_yr * DRY_G_PER_KG_C,
        in_water * DRY_G_PER_KG_C,
    );
    // What the land there is cannot bear is washed into the water and grows there; where no water is, all grows on land.
    let borne = if waters > 0.0 {
        on_land.min(MOST_OF_MIAMI * grounds)
    } else {
        on_land + in_water
    };
    let share = |g: f64, sum: f64| if sum > 0.0 { g / sum } else { 0.0 };
    let (land, water) = (
        share(borne, grounds),
        share(on_land + in_water - borne, waters),
    );
    cells
        .iter()
        .zip(&weights)
        .map(|(c, w)| w * if c.water { water } else { land })
        .collect()
}

/// Mean neighbour slope of a cell, m/m.
pub fn cell_slope(g: &Grid, h: &[f64], radius_km: f64, i: usize) -> f64 {
    let nb = &g.nbr[i];
    let mut s = 0.0;
    for &j in nb {
        let d_m = math::sqrt(g.chord2(i, j as usize)) * radius_km * 1000.0;
        if d_m > 0.0 {
            s += (h[i] - h[j as usize]).abs() / d_m;
        }
    }
    s / nb.len().max(1) as f64
}

/// [NEW] [unverified] (s03 8.7) Soil of a land cell from biome, slope, flow (alluvium), volcano (ash
/// soils) and crust silica. Sea cells get marine mud (clay) or shelf sand.
#[allow(clippy::too_many_arguments)]
pub fn soil_of(
    biome: Biome,
    sea: bool,
    h: f64,
    slope: f64,
    flow: f64,
    volcano: f64,
    precip: f64,
    t_c: f64,
    crust_sio2: f64,
    continental: bool,
) -> Soil {
    use SoilTexture::*;
    if sea {
        return if continental && h > -400.0 {
            Soil {
                texture: Sand,
                depth_m: 20.0,
            }
        } else {
            Soil {
                texture: Clay,
                depth_m: 100.0,
            }
        };
    }
    match biome {
        Biome::IceSheet | Biome::SeaIce => {
            return Soil {
                texture: Ice,
                depth_m: 0.0,
            }
        }
        Biome::Lake => {
            return Soil {
                texture: Clay,
                depth_m: 5.0,
            }
        }
        Biome::Wetland => {
            return Soil {
                texture: Peat,
                depth_m: 2.5,
            }
        }
        _ => {}
    }
    if slope > 0.01 || h > 3500.0 || biome == Biome::Alpine {
        return Soil {
            texture: Rock,
            depth_m: 0.2,
        };
    }
    if flow > 50.0 {
        return Soil {
            texture: Loam,
            depth_m: 4.0 + (flow / 500.0).min(6.0),
        }; // alluvium
    }
    if volcano > 0.3 {
        return Soil {
            texture: Loam,
            depth_m: 2.0,
        }; // andosols on ash
    }
    match biome {
        Biome::Desert => Soil {
            texture: if crust_sio2 >= 0.55 { Sand } else { Rock },
            depth_m: 0.5,
        },
        Biome::Barren => Soil {
            texture: if precip < 250.0 { Sand } else { Rock },
            depth_m: 0.3,
        },
        Biome::Tundra => Soil {
            texture: if precip > 300.0 { Peat } else { Loam },
            depth_m: 0.6,
        },
        Biome::Taiga => Soil {
            texture: Sand,
            depth_m: 1.0,
        }, // podzols
        Biome::TropicalRainforest | Biome::TropicalSeasonalForest => Soil {
            texture: Clay,
            depth_m: 5.0,
        }, // laterites
        Biome::Grassland | Biome::Savanna => Soil {
            texture: Loam,
            depth_m: 1.5 + clamp(t_c / 30.0, 0.0, 1.0),
        },
        _ => {
            if precip > 1500.0 {
                Soil {
                    texture: Clay,
                    depth_m: 2.0,
                }
            } else {
                Soil {
                    texture: Loam,
                    depth_m: 1.2,
                }
            }
        }
    }
}
