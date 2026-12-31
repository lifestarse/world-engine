//! Sub-cell refinement: `sample(lat, lon)` and `refine` (s03 3.22), plus the [NEW] slope and
//! aspect query (s03 8.8).
//!
//! A pure function of the stored (rounded) columns plus three seeded noises: "refine-warp",
//! "refine-detail" and one meander stream per river edge. Continuous across coasts and identical at
//! every zoom level. Rust fixes: the lapse rate is the planet's stored one (7.8); the channel law
//! uses the planet's year (7.6, 8.9); closed basins below sea level keep their elevation (7.3).

use crate::channel::ChannelLaw;
use crate::error::PlanetError;
use crate::grid::{cross, dot, latlon_to_xyz, unit, xyz_to_latlon};
use crate::noise::Noise;
use crate::planet::Planet;
use crate::records::*;
use crate::relief::VALLEY_HALF_M;
use crate::rng::{meander_stream, names, stream};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use we_core::id::CellId;
use we_core::math::{self, clamp, round_to, sqrt};

/// Around the middle of a cell the hills fade out within this part of it.
const HILLS_FADE: f64 = 30.0;
/// \[A\] [NEW] The least rise of the ground from the banks of a river to half the way to the next stream, and how steeply the land may
/// fall away behind that, as shares of the way.
const VALLEY_RISES: (f64, f64) = (0.002, 0.02);
/// \[A\] Mean of the shape of the hills between the bed of a stream (0) and the top (1).
const HILLS_MEAN: f64 = 0.29;

/// Values at one point (s03 2.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub lat: f64,
    pub lon: f64,
    /// Grid cell whose categorical data (biome, ice) apply here.
    pub owner: u32,
    /// Bed elevation at the point, 2 dp.
    pub elev_m: f64,
    /// False only in the sea.
    pub land: bool,
    pub water: Option<WaterBody>,
    /// Lake depth at the point, >= 0.01, 2 dp; None outside lakes.
    pub depth_m: Option<f64>,
    /// Area-weighted mean depth of the whole lake; None if unknown or not a lake.
    pub lake_depth_m: Option<f64>,
    /// True when the point is inside the bankfull channel.
    pub river: bool,
    pub river_id: i32,
    /// Distance to the nearest river polyline, 4 dp; None in sea / lake or with no river near.
    pub river_dist_km: Option<f64>,
    /// Bankfull width of that river, 1 dp (0 if none).
    pub river_width_m: f64,
    pub t_mean_c: f64,
    pub precip_mm: f64,
    pub biome: Biome,
    pub ice: bool,
    /// [NEW] (s03 8.7) Soil of the owner cell.
    pub soil: Soil,
    /// [NEW] (s03 8.6) Productivity of the owner cell.
    pub npp_g_m2_y: f64,
}

/// One refined sample.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefinedSample {
    pub s: Sample,
    pub river_visible: bool,
}

/// A refined n x n patch (rows south -> north, columns west -> east).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefinedPatch {
    pub lat: f64,
    pub lon: f64,
    pub level: RefineLevel,
    pub spacing_km: f64,
    pub n: u32,
    pub size_km: f64,
    pub samples: Vec<Vec<RefinedSample>>,
    /// Sorted unique owner cells.
    pub owners: Vec<u32>,
}

/// [NEW] (s03 8.8) Terrain slope and aspect at a point.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gradient {
    pub slope_deg: f64,
    /// Compass direction the slope faces (downhill), 0 = north, clockwise; None on flat ground.
    pub aspect_deg: Option<f64>,
}

type Poly = Arc<Vec<[f64; 4]>>;

/// Memo caches of refinement. Never serialized, never fingerprinted, never change results.
pub struct RefineCaches {
    pub(crate) law: ChannelLaw,
    pub(crate) has_sea: OnceLock<bool>,
    noises: OnceLock<(Noise, Noise)>,
    incoming: OnceLock<BTreeMap<u32, Vec<u32>>>,
    pub(crate) feeders: OnceLock<Vec<Vec<u32>>>,
    pub(crate) scatter: OnceLock<Vec<crate::river_water::Scatter>>,
    poly: Mutex<BTreeMap<u32, Poly>>,
    cand: Mutex<BTreeMap<u32, Arc<Vec<u32>>>>,
    lake_mean: Mutex<BTreeMap<u32, Option<f64>>>,
}

impl RefineCaches {
    pub(crate) fn new(law: ChannelLaw) -> RefineCaches {
        RefineCaches {
            law,
            has_sea: OnceLock::new(),
            noises: OnceLock::new(),
            incoming: OnceLock::new(),
            feeders: OnceLock::new(),
            scatter: OnceLock::new(),
            poly: Mutex::new(BTreeMap::new()),
            cand: Mutex::new(BTreeMap::new()),
            lake_mean: Mutex::new(BTreeMap::new()),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn c(i: u32) -> CellId {
    CellId(i)
}

/// River proximity: (distance km, edge cell, interpolated z, nearest point).
type Near = Option<(f64, u32, f64, [f64; 3])>;

impl Planet {
    fn noises(&self) -> &(Noise, Noise) {
        self.caches.noises.get_or_init(|| {
            let d = &self.data();
            (
                Noise::new(&mut stream(d.seed, d.planet_id, names::REFINE_WARP)),
                Noise::new(&mut stream(d.seed, d.planet_id, names::REFINE_DETAIL)),
            )
        })
    }

    /// Land/sea field: > 0 land, < 0 sea, 0 = coastline.
    pub fn phi_at(&self, p: [f64; 3]) -> f64 {
        let g = self.grid();
        let raw = g.nearest_xyz(p);
        let (corners, w, _) = g.barycentric_tri(raw, p);
        self.phi_in(p, &corners, &w)
    }

    /// s03 8.13: the land/sea field inside an already located triangle (`sample` locates the
    /// triangle once and does not recompute nearest + barycentric for the field).
    fn phi_in(&self, p: [f64; 3], corners: &[u32; 3], w: &[f64; 3]) -> f64 {
        let g = self.grid();
        let fade = clamp((1.0 - w[0].max(w[1]).max(w[2])) * 1.6, 0.0, 1.0);
        let wobble = if fade > 0.0 {
            let (warp, _) = self.noises();
            clamp(
                warp.fbm(p[0] + 5.0, p[1] + 7.0, p[2] + 13.0, 6, 2.0 / g.edge, 0.55) * 1.4,
                -1.0,
                1.0,
            ) * 0.45
                * fade
        } else {
            0.0
        };
        let sea = &self.columns.sea;
        let w_sea: f64 = (0..3).filter(|&k| sea[c(corners[k])]).map(|k| w[k]).sum();
        (1.0 - 2.0 * w_sea) + wobble
    }

    /// Polyline of the river edge a -> next[a] (65 points: x, y, z, elevation), memoized.
    pub fn river_polyline(&self, a: u32) -> Arc<Vec<[f64; 4]>> {
        self.river_poly(a)
    }

    fn river_poly(&self, a: u32) -> Poly {
        if let Some(p) = lock(&self.caches.poly).get(&a) {
            return p.clone();
        }
        let cols = &self.columns;
        let g = self.grid();
        let b = cols.next[c(a)];
        let pa = g.xyz[a as usize];
        let (pb, b_sea, zb) = if b >= 0 {
            let bu = b as u32;
            (
                g.xyz[b as usize],
                cols.sea[c(bu)],
                if cols.sea[c(bu)] {
                    0.0
                } else {
                    cols.surface_m[c(bu)]
                },
            )
        } else {
            (pa, false, cols.surface_m[c(a)])
        };
        let za = cols.surface_m[c(a)];
        let mut rng = meander_stream(self.seed, self.planet_id, a);
        let mut pts: Vec<([f64; 3], f64)> = vec![(pa, 0.0), (pb, 1.0)];
        let mut amp = 0.16 * math::acos(clamp(dot(pa, pb), -1.0, 1.0));
        for _ in 0..6 {
            let mut nxt = Vec::with_capacity(pts.len() * 2);
            nxt.push(pts[0]);
            for k in 0..pts.len() - 1 {
                let (p, s) = pts[k];
                let (q, t) = pts[k + 1];
                let m = unit(p[0] + q[0], p[1] + q[1], p[2] + q[2]);
                let side = cross(m, [q[0] - p[0], q[1] - p[1], q[2] - p[2]]);
                let r = sqrt(dot(side, side));
                let r = if r > 0.0 { r } else { 1.0 };
                let off = (rng.unit() * 2.0 - 1.0) * amp;
                nxt.push((
                    unit(
                        m[0] + side[0] / r * off,
                        m[1] + side[1] / r * off,
                        m[2] + side[2] / r * off,
                    ),
                    0.5 * (s + t),
                ));
                nxt.push((q, t));
            }
            pts = nxt;
            amp *= 0.5;
        }
        let mut out: Vec<[f64; 4]> = pts
            .iter()
            .map(|(p, t)| [p[0], p[1], p[2], za + (zb - za) * t])
            .collect();
        if b_sea {
            // estuary: the profile falls monotonically to 0 at the coastline
            let mut cur = za;
            for pt in &mut out {
                cur = cur.min(clamp(self.phi_at([pt[0], pt[1], pt[2]]), 0.0, 1.0) * pt[3]);
                pt[3] = cur;
            }
        }
        let poly = Arc::new(out);
        lock(&self.caches.poly).insert(a, poly.clone());
        poly
    }

    fn candidates(&self, raw: u32) -> Arc<Vec<u32>> {
        if let Some(v) = lock(&self.caches.cand).get(&raw) {
            return v.clone();
        }
        let cols = &self.columns;
        let incoming = self.caches.incoming.get_or_init(|| {
            let mut m: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for i in 0..self.n_cells() as u32 {
                if cols.river[c(i)] >= 0 && cols.next[c(i)] >= 0 {
                    m.entry(cols.next[c(i)] as u32).or_default().push(i);
                }
            }
            m
        });
        let mut edges: Vec<u32> = Vec::new();
        let g = self.grid();
        let mut ks: Vec<u32> = vec![raw];
        ks.extend_from_slice(&g.nbr[raw as usize]);
        for k in ks {
            if cols.river[c(k)] >= 0 && cols.next[c(k)] >= 0 {
                edges.push(k);
            }
            if let Some(v) = incoming.get(&k) {
                edges.extend_from_slice(v);
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let v = Arc::new(edges);
        lock(&self.caches.cand).insert(raw, v.clone());
        v
    }

    fn river_near(&self, raw: u32, p: [f64; 3]) -> Near {
        let flow = &self.columns.flow_km3y;
        let mut best: Option<(f64, u32, f64, [f64; 3])> = None;
        for &a in self.candidates(raw).iter() {
            let poly = self.river_poly(a);
            for k in 0..poly.len() - 1 {
                let s = poly[k];
                let q = poly[k + 1];
                let d = [q[0] - s[0], q[1] - s[1], q[2] - s[2]];
                let w = [p[0] - s[0], p[1] - s[1], p[2] - s[2]];
                let ll = dot(d, d);
                let t = if ll > 0.0 {
                    clamp(dot(w, d) / ll, 0.0, 1.0)
                } else {
                    0.0
                };
                let e = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
                let d2 = dot(e, e);
                // at a confluence the main stem (larger flow) wins
                let better = match best {
                    None => true,
                    Some((bd2, be, _, _)) => {
                        d2 < bd2 - 1e-16 || (d2 <= bd2 + 1e-16 && flow[c(a)] > flow[c(be)])
                    }
                };
                if better {
                    let at = [s[0] + t * d[0], s[1] + t * d[1], s[2] + t * d[2]];
                    best = Some((d2, a, s[3] + t * (q[3] - s[3]), at));
                }
            }
        }
        best.map(|(d2, e, z, at)| (sqrt(d2) * self.body.radius_km, e, z, at))
    }

    /// \[NEW\] The river nearest to a point, if one runs in its cell or beside it.
    pub fn river_beside(&self, lat: f64, lon: f64) -> Option<crate::RiverNear> {
        let p = latlon_to_xyz(lat, lon);
        let (dist_km, cell, z, at) = self.river_near(self.grid().nearest_xyz(p), p)?;
        let at = unit(at[0], at[1], at[2]);
        let (lat, lon) = crate::xyz_to_latlon(at);
        Some(crate::RiverNear {
            dist_km,
            cell,
            bank_m: self.bank_level(z),
            width_m: self
                .caches
                .law
                .width_of_flow(self.columns.flow_km3y[c(cell)]),
            lat,
            lon,
        })
    }

    /// The water of a river stands over the sea it runs to.
    fn bank_level(&self, river_z: f64) -> f64 {
        if self.has_sea() && river_z >= 0.0 {
            river_z.max(0.01)
        } else {
            river_z
        }
    }

    /// Area-weighted mean depth of a lake over its cells whose lake column still equals the id;
    /// None when unknown (no positive max depth, no cells, mean <= 0). Memoized.
    pub fn lake_mean_depth(&self, id: u32) -> Option<f64> {
        if let Some(v) = lock(&self.caches.lake_mean).get(&id) {
            return *v;
        }
        let v = self.count_lake_mean(id);
        lock(&self.caches.lake_mean).insert(id, v);
        v
    }

    fn count_lake_mean(&self, id: u32) -> Option<f64> {
        let rec = self.lakes.get(id as usize)?;
        if !(rec.max_depth_m > 0.0) {
            return None;
        }
        let cols = &self.columns;
        let frac = &self.grid().frac;
        let cells: Vec<u32> = rec
            .cells
            .iter()
            .copied()
            .filter(|&k| cols.lake[c(k)] == id as i32)
            .collect();
        if cells.is_empty() {
            return None;
        }
        let num: f64 = cells
            .iter()
            .map(|&k| frac[k as usize] * (cols.surface_m[c(k)] - cols.elev_m[c(k)]).max(0.0))
            .sum();
        let den: f64 = cells.iter().map(|&k| frac[k as usize]).sum();
        let mean = num / den;
        (mean > 0.0).then_some(mean)
    }

    /// Values at a point given as a unit vector; `lat`/`lon` are written into the result.
    pub fn sample_xyz(&self, p: [f64; 3], lat: f64, lon: f64) -> Sample {
        let g = self.grid();
        let cols = &self.columns;
        let (warp, detail) = self.noises();
        let raw = g.nearest_xyz(p);
        let (corners, w, _tri) = g.barycentric_tri(raw, p);
        let fade = clamp((1.0 - w[0].max(w[1]).max(w[2])) * 1.6, 0.0, 1.0);
        let mut owner = raw;
        if fade > 0.0 {
            let amp = 0.40 * g.edge * fade;
            let f = 2.0 / g.edge;
            let wx = warp.fbm(p[0] + 11.0, p[1], p[2], 8, f, 0.55);
            let wy = warp.fbm(p[0], p[1] + 23.0, p[2], 8, f, 0.55);
            let wz = warp.fbm(p[0], p[1], p[2] + 37.0, 8, f, 0.55);
            let q = unit(p[0] + amp * wx, p[1] + amp * wy, p[2] + amp * wz);
            let found = g.nearest_xyz(q);
            owner = if found == raw || g.is_neighbor(raw, found) {
                found
            } else {
                raw
            };
        }
        let elev = &cols.elev_m;
        let sea_col = &cols.sea;
        let lake_col = &cols.lake;
        let e = |k: usize| elev[c(corners[k])];
        let is_sea_k = |k: usize| sea_col[c(corners[k])];
        let base = w[0] * e(0) + w[1] * e(1) + w[2] * e(2);
        let relief = 60.0f64.max(0.25 * (e(0).max(e(1)).max(e(2)) - e(0).min(e(1)).min(e(2))));
        let mut bump = if fade > 0.0 {
            detail.fbm(p[0], p[1], p[2], 14, 1.0 / g.edge, 0.56) * relief * fade
        } else {
            0.0
        };
        // [NEW] The hills between the streams, with the low ground wide and flat and the heights steep; the height of a cell is that of
        // its middle, so they fade out around it.
        let hills: f64 = (0..3).map(|k| w[k] * cols.hills_m[c(corners[k])]).sum();
        let away = clamp((1.0 - w[0].max(w[1]).max(w[2])) * HILLS_FADE, 0.0, 1.0);
        if hills * away > 0.0 {
            let to_next = self.body.radius_km * 1000.0 / VALLEY_HALF_M;
            let up = clamp(
                0.5 + detail.fbm(p[0], p[1], p[2], 4, to_next, 0.45),
                0.0,
                1.0,
            );
            bump += (up * up - HILLS_MEAN) * hills * away;
        }
        let w_sea: f64 = (0..3).filter(|&k| is_sea_k(k)).map(|k| w[k]).sum();
        let w_land = 1.0 - w_sea;
        let any_sea = (0..3).any(is_sea_k);
        let all_sea = (0..3).all(is_sea_k);
        let mixed = w_sea > 0.0 && w_sea < 1.0 && any_sea && !all_sea;
        let phi = self.phi_in(p, &corners, &w);
        let wobble = phi - (w_land - w_sea);
        let mut is_sea = phi < 0.0;
        let psi = if mixed { 1.0f64.min(phi.abs()) } else { 1.0 };
        let has_sea = self.has_sea();
        // s03 7.3: dry closed basins below sea level keep their elevation; the +1 m floor applies
        // only above them
        let is_lake_k = |k: usize| lake_col[c(corners[k])] >= 0;
        let below = |k: usize| !is_sea_k(k) && !is_lake_k(k) && e(k) < 0.0;
        // lowest water or ground surface of the non-sea corners (lake level for lake corners)
        let ground = |k: usize| {
            if is_lake_k(k) {
                cols.surface_m[c(corners[k])]
            } else {
                e(k)
            }
        };
        let dry_floor = if has_sea {
            (0..3)
                .filter(|&k| !is_sea_k(k))
                .map(ground)
                .fold(1.0f64, f64::min)
        } else {
            f64::NEG_INFINITY
        };
        let tiny_floor = dry_floor.min(0.01);
        let mut water: Option<WaterBody> = None;
        let mut lake_id: i32 = -1;
        let mut lake_depth: Option<f64> = None;
        // Level of the lake that the dry ground here falls to, and how far off it is, 1 = out of its reach.
        let mut shore: Option<(f64, f64)> = None;
        let mut z;
        if is_sea {
            let depth = (0..3)
                .filter(|&k| is_sea_k(k))
                .map(|k| w[k] * e(k).min(-1.0))
                .sum::<f64>()
                / w_sea.max(1e-12);
            z = (-0.01f64).min(psi * (-1.0f64).min(depth + bump));
            water = Some(WaterBody::Sea);
        } else {
            let top = if w_land > 0.0 {
                (0..3)
                    .filter(|&k| !is_sea_k(k))
                    .map(|k| {
                        w[k] * if !has_sea || below(k) {
                            e(k)
                        } else if is_lake_k(k) {
                            e(k).max(ground(k).min(1.0))
                        } else {
                            e(k).max(1.0)
                        }
                    })
                    .sum::<f64>()
                    / w_land
            } else {
                1.0
            };
            let mut z_land = top + bump;
            if has_sea {
                z_land = z_land.max(dry_floor);
            }
            let lake_corner = (0..3)
                .filter(|&k| lake_col[c(corners[k])] >= 0)
                .max_by(|&a, &b| w[a].total_cmp(&w[b]).then(corners[a].cmp(&corners[b])));
            if let Some(kk) = lake_corner {
                let key = corners[kk];
                lake_id = lake_col[c(key)];
                let level = cols.surface_m[c(key)];
                let members: Vec<usize> = (0..3)
                    .filter(|&k| lake_col[c(corners[k])] == lake_id)
                    .collect();
                let w_lake: f64 = members.iter().map(|&k| w[k]).sum();
                let lam = (2.0 * w_lake - 1.0) + 0.45 * wobble; // lake shore field
                if lam > 0.0 {
                    let mut bed = members.iter().map(|&k| w[k] * e(k)).sum::<f64>() / w_lake + bump;
                    let limit = self
                        .lakes
                        .get(lake_id as usize)
                        .map(|l| 0.01f64.max(l.max_depth_m));
                    bed = match limit {
                        None => (level - 0.5).min(bed),
                        // never deeper than the record
                        Some(lim) => (level - 0.5f64.min(lim)).min((level - lim).max(bed)),
                    };
                    z_land = (level - 0.01).min(level + 1.0f64.min(lam) * (bed - level));
                    water = Some(WaterBody::Lake);
                    lake_depth = Some(psi * (level - z_land));
                } else {
                    lake_id = -1;
                    z_land = level + 1.0f64.min(-lam) * (z_land - level); // shore rises smoothly
                    shore = Some((level, 1.0f64.min(-lam)));
                }
            }
            z = psi * z_land;
            if has_sea && water.is_none() {
                z = z.max(tiny_floor);
            }
        }
        let law = &self.caches.law;
        // an inland river is not interrupted by a sea / lake classification near a coast or in a lake
        if water.is_some() && fade > 0.0 && (mixed || water == Some(WaterBody::Lake)) {
            if let Some((d0, e0, _, _)) = self.river_near(raw, p) {
                let n0 = cols.next[c(e0)];
                let half = law.width_of_flow(cols.flow_km3y[c(e0)]) / 2.0;
                if n0 >= 0
                    && !sea_col[c(n0 as u32)]
                    && lake_col[c(n0 as u32)] < 0
                    && d0 * 1000.0 <= half
                {
                    water = None;
                    is_sea = false;
                    lake_id = -1;
                    lake_depth = None;
                    z = z.max(tiny_floor);
                }
            }
        }
        // the owner must be of the same kind as the point (sea / this lake / dry land)
        let kind_ok = |k: u32| -> bool {
            if is_sea {
                sea_col[c(k)]
            } else if water == Some(WaterBody::Lake) {
                lake_col[c(k)] == lake_id
            } else {
                !sea_col[c(k)] && lake_col[c(k)] < 0
            }
        };
        if !kind_ok(owner) {
            let pick = |ok: &dyn Fn(u32) -> bool| {
                (0..3)
                    .filter(|&k| ok(corners[k]))
                    .max_by(|&a, &b| w[a].total_cmp(&w[b]).then(corners[a].cmp(&corners[b])))
            };
            let mut fit = pick(&kind_ok);
            if fit.is_none() && !is_sea {
                fit = pick(&|k: u32| !sea_col[c(k)]);
            }
            if let Some(k) = fit {
                owner = corners[k];
            }
        }
        let mut dist = None;
        let mut width = 0.0;
        let mut on_river = false;
        let mut rid = -1;
        if water.is_none() {
            if let Some((d_km, edge, river_z, _)) = self.river_near(raw, p) {
                dist = Some(d_km);
                width = law.width_of_flow(cols.flow_km3y[c(edge)]);
                let half_km = width / 2000.0;
                let rz = self.bank_level(river_z);
                if d_km <= half_km {
                    on_river = true;
                    rid = cols.river[c(edge)];
                    z = rz;
                } else {
                    // valley: terrain converges to the channel
                    let span = (3.0 * width / 1000.0).max(1.0);
                    if d_km < half_km + span {
                        let u = (d_km - half_km) / span;
                        let target = if mixed { psi * river_z } else { river_z };
                        z = target + (z - target) * u * u * (3.0 - 2.0 * u);
                        if has_sea {
                            z = z.max(tiny_floor.min(target));
                        }
                    }
                    // [NEW] A river runs where the land is lowest: the ground rises from its banks to half the way to the next stream,
                    // and what lies lower lies behind that.
                    let (rises, back) = VALLEY_RISES;
                    let half_way = VALLEY_HALF_M / 1000.0;
                    let off = d_km - half_km;
                    let least = rises * off.min(half_way) - back * (off - half_way).max(0.0);
                    if !mixed {
                        let stands = rz + 1000.0 * least;
                        // Where the land falls to a lake, the sides of the valley fall with it.
                        z = z.max(
                            shore.map_or(stands, |(level, off)| level + off * (stands - level)),
                        );
                    }
                }
            }
        }
        let tm = &cols.t_mean_c;
        let t = (0..3).map(|k| w[k] * tm[c(corners[k])]).sum::<f64>()
            - (self.lapse_k_per_km / 1000.0) * (z - base.max(0.0)).max(0.0);
        let pr = &cols.precip_mm;
        let precip = (0..3).map(|k| w[k] * pr[c(corners[k])]).sum::<f64>();
        let o = c(owner);
        Sample {
            lat,
            lon,
            owner,
            elev_m: round_to(z, 2),
            land: !is_sea,
            water,
            depth_m: lake_depth.map(|d| 0.01f64.max(round_to(d, 2))),
            lake_depth_m: if water == Some(WaterBody::Lake) && lake_id >= 0 {
                self.lake_mean_depth(lake_id as u32)
            } else {
                None
            },
            river: on_river,
            river_id: rid,
            river_dist_km: dist.map(|d| round_to(d, 4)),
            river_width_m: round_to(width, 1),
            t_mean_c: round_to(t, 2),
            precip_mm: round_to(precip, 1),
            biome: cols.biome[o],
            ice: cols.ice[o],
            soil: Soil {
                texture: cols.soil_texture[o],
                depth_m: cols.soil_depth_m[o],
            },
            npp_g_m2_y: cols.npp_g_m2_y[o],
        }
    }

    /// Values at any point: a pure function, identical at every zoom level.
    pub fn sample(&self, lat: f64, lon: f64) -> Sample {
        let lat = if lat.is_finite() {
            clamp(lat, -90.0, 90.0)
        } else {
            0.0
        };
        let lon = if lon.is_finite() { lon } else { 0.0 };
        self.sample_xyz(latlon_to_xyz(lat, lon), lat, lon)
    }

    /// An n x n grid of samples around a point (`n` odd, 3..=129) with the level's spacing in a
    /// local tangent basis.
    pub fn refine(
        &self,
        lat: f64,
        lon: f64,
        level: RefineLevel,
        n: u32,
    ) -> Result<RefinedPatch, PlanetError> {
        if !(3..=129).contains(&n) || n.is_multiple_of(2) {
            return Err(PlanetError::BadRefineArgs("n must be odd, 3..=129"));
        }
        if !lat.is_finite() || !lon.is_finite() {
            return Err(PlanetError::BadCoordinate("refine"));
        }
        let spacing = level.spacing_km();
        let cxyz = latlon_to_xyz(lat, lon);
        let pr = math::to_rad(lat);
        let qr = math::to_rad(lon);
        let east = [-math::sin(qr), math::cos(qr), 0.0];
        let north = [
            -math::sin(pr) * math::cos(qr),
            -math::sin(pr) * math::sin(qr),
            math::cos(pr),
        ];
        let half = (n / 2) as f64;
        let r = self.body.radius_km;
        let mut rows = Vec::with_capacity(n as usize);
        let mut owners: Vec<u32> = Vec::new();
        for row in 0..n {
            let v = (f64::from(row) - half) * spacing / r;
            let mut line = Vec::with_capacity(n as usize);
            for colx in 0..n {
                let u = (f64::from(colx) - half) * spacing / r;
                let p = unit(
                    cxyz[0] + u * east[0] + v * north[0],
                    cxyz[1] + u * east[1] + v * north[1],
                    cxyz[2] + u * east[2] + v * north[2],
                );
                let (la, lo) = xyz_to_latlon(p);
                let s = self.sample_xyz(p, la, lo);
                let river_visible = match (s.river_dist_km, s.water) {
                    (Some(d), None) => s.river || d <= spacing / 2.0,
                    _ => false,
                };
                owners.push(s.owner);
                line.push(RefinedSample { s, river_visible });
            }
            rows.push(line);
        }
        owners.sort_unstable();
        owners.dedup();
        Ok(RefinedPatch {
            lat,
            lon,
            level,
            spacing_km: spacing,
            n,
            size_km: spacing * f64::from(n - 1),
            samples: rows,
            owners,
        })
    }

    /// [NEW] (s03 8.8) Slope and aspect by central differences of `sample` at +-scale_km.
    pub fn gradient(&self, lat: f64, lon: f64, scale_km: f64) -> Result<Gradient, PlanetError> {
        if !lat.is_finite() || !lon.is_finite() || !(scale_km > 0.0) || !scale_km.is_finite() {
            return Err(PlanetError::BadCoordinate("gradient"));
        }
        let cxyz = latlon_to_xyz(lat, lon);
        let pr = math::to_rad(lat);
        let qr = math::to_rad(lon);
        let east = [-math::sin(qr), math::cos(qr), 0.0];
        let north = [
            -math::sin(pr) * math::cos(qr),
            -math::sin(pr) * math::sin(qr),
            math::cos(pr),
        ];
        let a = scale_km / self.body.radius_km;
        let at = |du: f64, dv: f64| {
            let p = unit(
                cxyz[0] + du * east[0] + dv * north[0],
                cxyz[1] + du * east[1] + dv * north[1],
                cxyz[2] + du * east[2] + dv * north[2],
            );
            let (la, lo) = xyz_to_latlon(p);
            self.sample_xyz(p, la, lo).elev_m
        };
        let dzdx = (at(a, 0.0) - at(-a, 0.0)) / (2.0 * scale_km * 1000.0);
        let dzdy = (at(0.0, a) - at(0.0, -a)) / (2.0 * scale_km * 1000.0);
        let mag = math::hypot(dzdx, dzdy);
        let slope_deg = math::to_deg(math::atan(mag));
        let aspect_deg = we_core::units::Compass::from_vector(-dzdx, -dzdy)
            .filter(|_| mag > 0.0)
            .map(|c| c.deg());
        Ok(Gradient {
            slope_deg,
            aspect_deg,
        })
    }
}
