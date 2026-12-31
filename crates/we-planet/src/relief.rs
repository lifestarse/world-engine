//! Plates, relief, sea level, relief cap and erosion (s03 3.8-3.11; Python `sim/planet/relief.py`).

use crate::grid::{dot, unit, Grid};
use crate::noise::Noise;
use crate::overrides::PlanetOverrides;
use crate::records::*;
use crate::rng::{gauss, index, u};
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, VecDeque};
use we_core::math::{self, clamp, sqrt};
use we_core::rng::SeqRng;

/// Total order on f64 for heaps (no NaN enters the model).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Key(pub f64);
impl Eq for Key {}
impl PartialOrd for Key {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Key {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Min-heap of (value, cell) with ties broken by the lower cell.
pub(crate) type MinHeap = BinaryHeap<Reverse<(Key, u32)>>;

/// Output of `make_relief`.
#[derive(Clone, Debug, PartialEq)]
pub struct Relief {
    pub h: Vec<f64>,
    pub plate: Vec<u32>,
    pub continental: Vec<bool>,
    pub kind: Vec<Boundary>,
    pub strength: Vec<f64>,
    pub dist: Vec<u8>,
    pub volcano: Vec<f64>,
    /// 0 when there is no plate tectonics.
    pub n_plates: u32,
    /// [NEW] The model's Euler rotation vector of each plate (dimensionless, |w| in 1..10), the
    /// one the boundary kinds were classified from. Empty when there is no plate tectonics. Scaled
    /// to rad/yr by `Planet::plate_euler`.
    pub poles: Vec<[f64; 3]>,
}

/// Every draw of the "relief" stream that follows the plate count, in stream order: plate seed
/// cells and growth weights (3.8), continental bias per plate, the continental target uniform and
/// the Euler poles. Shared by `make_relief` and `plate_poles` so both read the same values.
pub(crate) struct PlateDraws {
    seeds: Vec<usize>,
    weight: Vec<f64>,
    bias: Vec<f64>,
    target_u: f64,
    poles: Vec<[f64; 3]>,
}

fn draw_plates(rng: &mut SeqRng, n: usize, k: usize) -> PlateDraws {
    let mut seeds: Vec<usize> = Vec::with_capacity(k);
    let mut guard = 0usize;
    while seeds.len() < k.min(n) {
        let i = index(rng, n);
        guard += 1;
        if !seeds.contains(&i) {
            seeds.push(i);
        } else if guard > 64 * n {
            // deterministic fallback: lowest free cell (never reached for k <= 64)
            if let Some(free) = (0..n).find(|c| !seeds.contains(c)) {
                seeds.push(free);
            }
        }
    }
    let weight: Vec<f64> = (0..seeds.len()).map(|_| 1.0 + 0.6 * u(rng)).collect();
    let bias: Vec<f64> = (0..k).map(|_| gauss(rng, 0.0, 0.22)).collect();
    let target_u = u(rng);
    let mut poles = Vec::with_capacity(k);
    for _ in 0..k {
        let (x, y, z) = (
            gauss(rng, 0.0, 1.0),
            gauss(rng, 0.0, 1.0),
            gauss(rng, 0.0, 1.0),
        );
        let r = sqrt(x * x + y * y + z * z);
        let r = if r > 0.0 { r } else { 1.0 };
        let w = 1.0 + 9.0 * u(rng);
        poles.push([x / r * w, y / r * w, z / r * w]);
    }
    PlateDraws {
        seeds,
        weight,
        bias,
        target_u,
        poles,
    }
}

/// [NEW] The Euler poles of a planet's plates, replayed from its "relief" stream: the same values
/// `make_relief` drew for `n_cells` cells and `n_plates` plates. Empty for `n_plates == 0`.
pub(crate) fn plate_poles(
    seed: u64,
    planet_id: u64,
    n_cells: usize,
    n_plates: u32,
) -> Vec<[f64; 3]> {
    if n_plates == 0 {
        return Vec::new();
    }
    let mut rng = crate::rng::stream(seed, planet_id, crate::rng::names::RELIEF);
    let _drawn = index(&mut rng, 13); // the plate count draw of make_relief
    draw_plates(&mut rng, n_cells, n_plates as usize).poles
}

fn grow_plates(g: &Grid, noise: &Noise, seeds: &[usize], weight: &[f64]) -> Vec<u32> {
    let n = g.n;
    let mut plate = vec![u32::MAX; n];
    let mut heap: BinaryHeap<Reverse<(Key, u32, u32)>> = BinaryHeap::new();
    for (c, &s) in seeds.iter().enumerate() {
        heap.push(Reverse((Key(0.0), c as u32, s as u32)));
    }
    while let Some(Reverse((Key(cost), c, i))) = heap.pop() {
        if plate[i as usize] != u32::MAX {
            continue;
        }
        plate[i as usize] = c;
        for &j in &g.nbr[i as usize] {
            if plate[j as usize] == u32::MAX {
                let v = g.xyz[j as usize];
                let step = weight[c as usize]
                    * (1.0 + 0.8 * noise.at(v[0] * 3.1, v[1] * 3.1, v[2] * 3.1).abs());
                heap.push(Reverse((Key(cost + step), c, j)));
            }
        }
    }
    plate
        .iter()
        .map(|&p| if p == u32::MAX { 0 } else { p })
        .collect()
}

/// \[NEW\] What the continents of a planet with moving plates are.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Continents {
    /// Part of the planet they cover.
    pub share: f64,
    /// How high they stand over the floor of the sea, m.
    pub rise_m: f64,
    /// How deep the sea lies over them, m; 0 = they stand out of it.
    pub drowned_m: f64,
}

/// Part of the Earth under continents, and the thickness of their crust, m.
pub const EARTH_CONTINENTS: f64 = 0.40;
const CRUST_M: f64 = 38_000.0;
/// Rise of such a crust over a floor without water, m: with the sea of the Earth on the floor it is 4700.
const DRY_RISE_M: f64 = 3350.0;
/// What a metre more of crust (2830 kg/m3) lifts it on rock of 3300, and a metre of water pushes the floor down.
const CRUST_LIFTS: f64 = 0.142;
const WATER_SINKS: f64 = 0.31;
/// How high worn continents stand over the sea, m.
const FREEBOARD_M: f64 = 350.0;
/// \[A\] The thinnest crust that wear leaves, and the thickest that carries itself at 1 g before it flows apart below, m.
const THIN_M: f64 = 25_000.0;
const THICK_M: f64 = 70_000.0;

/// \[NEW\] Continents at rest with their sea (constant freeboard, Wise 1974): what stands out of the water is worn down and
/// laid at the edges, what lies under it is not worn and thickens where plates press it. The rock stays the same, so thicker
/// ones cover less. `share` is what they cover with the crust of the Earth, or for good if `fixed`; `sea_m` the depth of the
/// liquid water on even ground. Without a sea nothing wears them.
pub fn continents(share: f64, fixed: bool, sea_m: f64, gravity_g: f64) -> Continents {
    if sea_m <= 0.0 {
        return Continents {
            share,
            rise_m: DRY_RISE_M + WATER_SINKS * 4350.0,
            drowned_m: 0.0,
        };
    }
    let covers = |t: f64| {
        if fixed {
            share
        } else {
            (share * CRUST_M / t).min(0.6)
        }
    };
    let dry = |t: f64| DRY_RISE_M + CRUST_LIFTS * (t - CRUST_M);
    // Depth of the sea at which this crust stands just so high over it.
    let fits = |t: f64| ((dry(t) - FREEBOARD_M) / (1.0 - WATER_SINKS)).max(0.0);
    let (mut lo, mut hi) = (THIN_M, (THICK_M / gravity_g).max(THIN_M));
    for _ in 0..50 {
        let t = 0.5 * (lo + hi);
        if (1.0 - covers(t)) * fits(t) < sea_m {
            lo = t;
        } else {
            hi = t;
        }
    }
    let t = 0.5 * (lo + hi);
    let share = covers(t);
    let over = sea_m - (1.0 - share) * fits(t);
    // What the basins do not hold spreads over all.
    let drowned_m = if over > 1.0 {
        (over - FREEBOARD_M).max(0.0)
    } else {
        0.0
    };
    let depth = (sea_m / (1.0 - share).max(0.05)).min(fits(t) + over.max(0.0));
    Continents {
        share,
        rise_m: dry(t) + WATER_SINKS * depth,
        drowned_m,
    }
}

/// \[NEW\] Part of a planet above its sea by the same law, for its history, where no map is drawn. The Earth: 0.29. Where the
/// sea is shallow the floor itself comes out; `plates` = its plates move and make continents.
pub fn land_above(sea_m: f64, gravity_g: f64, plates: bool) -> f64 {
    let floor = clamp(1.0 - 0.71 * sqrt(sea_m * gravity_g / 2700.0), 0.0, 1.0);
    if !plates || sea_m <= 0.0 {
        return floor;
    }
    let c = continents(EARTH_CONTINENTS, false, sea_m, gravity_g);
    // Shelves lie under water; mountains stand out of a sea that covers the rest.
    floor.max(0.29 / EARTH_CONTINENTS * c.share * math::exp(-c.drowned_m * gravity_g / 800.0))
}

/// Plates and relief (streams "relief" and "relief-noise"). `sea_m` is the depth its liquid water has on even ground.
pub fn make_relief(
    g: &Grid,
    rng: &mut SeqRng,
    noise: &Noise,
    body: &Body,
    inner: &Interior,
    star: &Star,
    sea_m: f64,
    ov: &PlanetOverrides,
) -> Relief {
    let n = g.n;
    let tect = inner.plate_tectonics;
    let gs = clamp(1.0 / body.gravity_g, 0.25, 3.0); // relief scales inversely with gravity
    let k = if tect {
        let drawn = 6 + index(rng, 13) as u32; // 6..18 plates; drawn even if overridden
        ov.n_plates.unwrap_or(drawn).max(1) as usize
    } else {
        1
    };
    let mut h = vec![0.0; n];
    let mut plate = vec![0u32; n];
    let mut cont = vec![false; n];
    let mut kind = vec![Boundary::None; n];
    let mut strength = vec![0.0; n];
    let mut dist = vec![99u8; n];
    let field: Vec<f64> = g
        .xyz
        .iter()
        .map(|v| noise.fbm(v[0] + 3.1, v[1] - 1.7, v[2] + 0.4, 6, 1.6, 0.5))
        .collect();
    let rough: Vec<f64> = g
        .xyz
        .iter()
        .map(|v| noise.fbm(v[0] - 5.3, v[1] + 2.2, v[2] + 8.1, 6, 3.4, 0.5))
        .collect();
    let mut poles = Vec::new();
    if tect {
        let d = draw_plates(rng, n, k);
        plate = grow_plates(g, noise, &d.seeds, &d.weight);
        let bias = d.bias;
        let score: Vec<f64> = (0..n).map(|i| field[i] + bias[plate[i] as usize]).collect();
        let target_s = clamp(
            EARTH_CONTINENTS * 1.0f64.min(star.age_gyr / 3.0) * (0.6 + 0.8 * d.target_u),
            0.08,
            0.6,
        );
        let given = ov.continental_fraction;
        let land = continents(
            given.unwrap_or(target_s),
            given.is_some(),
            sea_m,
            body.gravity_g,
        );
        let target = land.share;
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| score[b].total_cmp(&score[a]).then(a.cmp(&b)));
        let mut acc = 0.0;
        for &i in &order {
            if acc >= target {
                break;
            }
            cont[i] = true;
            acc += g.frac[i];
        }
        poles = d.poles;
        let vel: Vec<[f64; 3]> = (0..n)
            .map(|i| crate::grid::cross(poles[plate[i] as usize], g.xyz[i]))
            .collect();
        let mut best = vec![0.0f64; n];
        for i in 0..n {
            let xi = g.xyz[i];
            for &jj in &g.nbr[i] {
                let j = jj as usize;
                if plate[j] == plate[i] {
                    continue;
                }
                let xj = g.xyz[j];
                let d = [xj[0] - xi[0], xj[1] - xi[1], xj[2] - xi[2]];
                let r = sqrt(dot(d, d));
                let rel = [
                    vel[i][0] - vel[j][0],
                    vel[i][1] - vel[j][1],
                    vel[i][2] - vel[j][2],
                ];
                let c = dot(rel, d) / r; // positive = converging
                let sp = sqrt(dot(rel, rel));
                let speed = if sp > 0.0 { sp } else { 1.0 };
                if c.abs() <= best[i].abs() && kind[i] != Boundary::None {
                    continue;
                }
                best[i] = c;
                kind[i] = if c.abs() / speed < 0.3 {
                    Boundary::Transform
                } else if c > 0.0 {
                    if cont[i] && cont[j] {
                        Boundary::Collision
                    } else if !cont[i] && !cont[j] {
                        Boundary::IslandArc
                    } else {
                        Boundary::Subduction
                    }
                } else if cont[i] && cont[j] {
                    Boundary::Rift
                } else {
                    Boundary::Ridge
                };
                strength[i] = clamp(c.abs() / 8.0, 0.15, 1.0);
            }
        }
        let mut queue: VecDeque<usize> = VecDeque::new();
        for i in 0..n {
            if kind[i] != Boundary::None {
                dist[i] = 0;
                queue.push_back(i);
            }
        }
        while let Some(i) = queue.pop_front() {
            let d = dist[i] + 1;
            if d > 9 {
                continue;
            }
            for &j in &g.nbr[i] {
                let j = j as usize;
                if dist[j] > d {
                    dist[j] = d;
                    kind[j] = kind[i];
                    strength[j] = strength[i];
                    queue.push_back(j);
                }
            }
        }
        for i in 0..n {
            // The whole is scaled by the gravity below; how high a crust floats does not go by it.
            let mut base = if cont[i] {
                -4200.0 + land.rise_m / gs
            } else {
                -4200.0
            };
            let d = f64::from(dist[i]);
            let s = strength[i];
            let sq = |x: f64| x * x;
            match kind[i] {
                Boundary::Collision => base += 5200.0 * s * math::exp(-sq(d / 2.2)),
                Boundary::Subduction => {
                    if cont[i] {
                        base += 3200.0 * s * math::exp(-sq((d - 1.0) / 1.8)); // coastal range
                    } else {
                        base -= 2600.0 * s * math::exp(-sq(d / 1.0)); // trench
                    }
                }
                Boundary::IslandArc => {
                    base += 3300.0 * s * math::exp(-sq((d - 1.2) / 0.9));
                    base -= 2000.0 * s * math::exp(-sq(d / 0.7));
                }
                Boundary::Ridge if !cont[i] => base += 2400.0 * math::exp(-d / 2.2),
                Boundary::Rift => base -= 700.0 * math::exp(-d / 1.2),
                _ => {}
            }
            h[i] = base;
        }
        // Slopes even out within a crust. The step from one crust to the other is some 100 km wide, less than a cell.
        for _ in 0..2 {
            h = (0..n)
                .map(|i| {
                    let (mut sum, mut like) = (0.0, 0.0);
                    for &j in g.nbr[i].iter().filter(|j| cont[**j as usize] == cont[i]) {
                        sum += h[j as usize];
                        like += 1.0;
                    }
                    if like > 0.0 {
                        0.5 * h[i] + 0.5 * sum / like
                    } else {
                        h[i]
                    }
                })
                .collect();
        }
        for i in 0..n {
            if cont[i] {
                h[i] += 1100.0 * rough[i] + 500.0 * field[i];
            } else {
                h[i] += 420.0 * rough[i];
            }
        }
    } else {
        // stagnant lid: hemispheric dichotomy plus impact basins
        let axis = unit(
            gauss(rng, 0.0, 1.0),
            gauss(rng, 0.0, 1.0),
            gauss(rng, 0.0, 1.0),
        );
        for i in 0..n {
            let dich = dot(g.xyz[i], axis);
            h[i] = 1800.0 * math::tanh(2.5 * dich) + 2600.0 * field[i] + 900.0 * rough[i];
            cont[i] = dich > 0.0;
        }
        let basins = (4.0 + u(rng) * 8.0).floor() as usize;
        for _ in 0..basins {
            let c = g.xyz[index(rng, n)];
            let radius = 0.12 + 0.35 * u(rng);
            let depth = 1200.0 + 2600.0 * u(rng);
            let cosr = math::cos(radius);
            for i in 0..n {
                let d = dot(g.xyz[i], c);
                if d > cosr {
                    let ang = math::acos(clamp(d, -1.0, 1.0)) / radius;
                    let rim = (ang - 1.0) / 0.12;
                    h[i] -= depth * (1.0 - ang * ang) - 0.25 * depth * math::exp(-(rim * rim));
                }
            }
        }
    }
    // hotspot volcanoes (both regimes)
    let mut volcano = vec![0.0; n];
    let hotspots = (2.0 + u(rng) * 6.0 * clamp(inner.volcanism_index, 0.3, 2.0)).floor() as usize;
    for _ in 0..hotspots {
        let mut i = index(rng, n);
        let length = if tect { 1 + index(rng, 6) } else { 1 };
        let peak = if tect { 5600.0 } else { 7000.0 } * (0.7 + 0.5 * u(rng));
        for step in 0..length {
            let amp = peak * (1.0 - step as f64 / (length as f64 + 1.0));
            h[i] += amp;
            volcano[i] = f64::max(volcano[i], amp / peak);
            for &j in &g.nbr[i] {
                h[j as usize] += 0.35 * amp;
                volcano[j as usize] = f64::max(volcano[j as usize], 0.35 * amp / peak);
            }
            let nb = &g.nbr[i];
            i = nb[index(rng, nb.len())] as usize;
        }
    }
    for x in &mut h {
        *x *= gs;
    }
    Relief {
        h,
        plate,
        continental: cont,
        kind,
        strength,
        dist,
        volcano,
        n_plates: if tect { k as u32 } else { 0 },
        poles,
    }
}

/// Output of `apply_sea_level`.
#[derive(Clone, Debug, PartialEq)]
pub struct SeaLevel {
    /// Elevation relative to the sea level.
    pub h: Vec<f64>,
    pub sea: Vec<bool>,
    /// The sea level in the raw elevation frame (None without water).
    pub level: Option<f64>,
}

/// Sea level from water volume: flood from the deepest cell; only cells connected to the growing
/// ocean are flooded. s03 7.3 fix (behaviour change, MODEL_VERSION 3): unconnected basins below the
/// level keep their true negative elevation; hydrology fills them (salt lake or dry depression).
pub fn apply_sea_level(g: &Grid, h: &[f64], area_km2: f64, volume_km3: f64) -> SeaLevel {
    let n = g.n;
    if volume_km3 <= 0.0 {
        let mean: f64 = (0..n).map(|i| h[i] * g.frac[i]).sum();
        return SeaLevel {
            h: h.iter().map(|x| x - mean).collect(),
            sea: vec![false; n],
            level: None,
        };
    }
    let start = (0..n)
        .min_by(|&a, &b| h[a].total_cmp(&h[b]).then(a.cmp(&b)))
        .unwrap_or(0);
    let mut heap: MinHeap = BinaryHeap::new();
    heap.push(Reverse((Key(h[start]), start as u32)));
    let mut seen = vec![false; n];
    seen[start] = true;
    let mut joined = vec![false; n];
    let (mut acc_area, mut acc_vol) = (0.0f64, 0.0f64);
    let mut level = h[start];
    let mut done = false;
    while let Some(Reverse((Key(hi), i))) = heap.pop() {
        let i = i as usize;
        let a = g.frac[i] * area_km2;
        if hi > level {
            let add = acc_area * (hi - level) / 1000.0; // raise the whole ocean to hi (km3)
            if acc_vol + add >= volume_km3 {
                level += (volume_km3 - acc_vol) / acc_area * 1000.0;
                done = true;
                break;
            }
            acc_vol += add;
            level = hi;
        } else {
            acc_vol += a * (level - hi) / 1000.0;
        }
        acc_area += a;
        joined[i] = true;
        if acc_vol >= volume_km3 {
            level -= (acc_vol - volume_km3) / acc_area * 1000.0;
            done = true;
            break;
        }
        for &j in &g.nbr[i] {
            if !seen[j as usize] {
                seen[j as usize] = true;
                heap.push(Reverse((Key(h[j as usize]), j)));
            }
        }
    }
    if !done && acc_area > 0.0 {
        level += (volume_km3 - acc_vol) / acc_area * 1000.0; // water world
    }
    let mut out: Vec<f64> = h.iter().map(|x| x - level).collect();
    let mut sea: Vec<bool> = (0..n).map(|i| joined[i] && out[i] < 0.0).collect();
    // cells left in the heap below the final level are connected to the ocean: flood them too, so
    // only basins behind a ridge above the level stay dry
    let mut stack: Vec<usize> = (0..n).filter(|&i| sea[i]).collect();
    while let Some(i) = stack.pop() {
        for &j in &g.nbr[i] {
            let j = j as usize;
            if !sea[j] && out[j] < 0.0 {
                sea[j] = true;
                joined[j] = true;
                stack.push(j);
            }
        }
    }
    // A basin that the sea has just run over into takes its share of the water: all of it stands lower then.
    let holds: f64 = (0..n)
        .filter(|&i| sea[i])
        .map(|i| -out[i] * g.frac[i] * area_km2 / 1000.0)
        .sum();
    if holds > volume_km3 * (1.0 + 1.0e-9) {
        let mut floor: Vec<(f64, f64)> = (0..n)
            .filter(|&i| sea[i])
            .map(|i| (h[i], g.frac[i] * area_km2 / 1000.0))
            .collect();
        floor.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut wide, mut full) = (0.0, 0.0);
        for (k, &(low, area)) in floor.iter().enumerate() {
            wide += area;
            let next = floor.get(k + 1).map_or(f64::INFINITY, |x| x.0);
            if full + wide * (next - low) >= volume_km3 {
                level = low + (volume_km3 - full) / wide;
                break;
            }
            full += wide * (next - low);
        }
        for i in 0..n {
            out[i] = h[i] - level;
            sea[i] &= out[i] < 0.0;
        }
    }
    for i in 0..n {
        if sea[i] {
            out[i] = out[i].min(-1.0);
        } else if out[i] >= 0.0 || joined[i] {
            out[i] = out[i].max(1.0);
        }
        // else: an unconnected basin below sea level keeps its true elevation (7.3 fix)
    }
    SeaLevel {
        h: out,
        sea,
        level: Some(level),
    }
}

/// \[A\] Half the way from a stream to the next one, m, and the steepest slope that broken rock keeps, as a share of the way.
pub(crate) const VALLEY_HALF_M: f64 = 2500.0;
const HOLDS_SLOPE: f64 = 0.62;
/// \[A\] Rise of the ground, mm a year: at the strongest border of plates, at a rift, under a vent, for each km that old
/// mountains still stand up, and everywhere; and that at which streams keep half of the steepest slopes.
const RISES: [f64; 5] = [1.6, 0.25, 0.4, 0.035, 0.008];
const CUTS: f64 = 0.35;

/// \[NEW\] How fast the ground of each cell rises, mm a year. Old mountains stand as high as they do since streams wear off as much.
pub fn rises_mm(rel: &Relief, h: &[f64]) -> Vec<f64> {
    (0..h.len())
        .map(|i| {
            let d = f64::from(rel.dist[i]);
            let border = rel.strength[i]
                * match rel.kind[i] {
                    Boundary::Collision | Boundary::Subduction | Boundary::IslandArc => {
                        let far = (d - 0.5).max(0.0) / 1.6;
                        RISES[0] * math::exp(-far * far)
                    }
                    Boundary::Rift | Boundary::Transform => RISES[1] * math::exp(-d),
                    _ => 0.0,
                };
            border + RISES[2] * rel.volcano[i] + RISES[3] * h[i].max(0.0) / 1000.0 + RISES[4]
        })
        .collect()
}

/// \[NEW\] How high the land of each cell stands over its streams, m. Plates lift it, streams cut into it as fast as it rises, and
/// between them it stands as steep as that takes, up to where rock slides down by itself. Old land is worn flat; without running
/// water nothing cuts, and under ice little.
pub fn hills(
    rises_mm: &[f64],
    h: &[f64],
    water: &[bool],
    ice: &[bool],
    runoff_mm: &[f64],
    wet: bool,
) -> Vec<f64> {
    (0..h.len())
        .map(|i| {
            if water[i] || !wet {
                return 0.0;
            }
            let (up, rises) = (h[i].max(0.0), rises_mm[i]);
            // Where little water runs streams cut slowly, and the ground stands the steeper for the same rise.
            let cuts = CUTS * sqrt(clamp(runoff_mm[i] / 300.0, 0.15, 3.0));
            let stands = VALLEY_HALF_M * HOLDS_SLOPE * rises / (rises + cuts);
            // No stream cuts below the sea.
            stands.min(1.5 * up + 20.0) * if ice[i] { 0.3 } else { 1.0 }
        })
        .collect()
}

/// Relief cap: elevations above `MAX_RELIEF_M / gravity_g` are compressed to `cap + 0.12*(x - cap)`.
pub fn relief_cap(h: &mut [f64], gravity_g: f64) {
    let cap = crate::consts::MAX_RELIEF_M / gravity_g;
    for x in h {
        if *x > cap {
            *x = cap + 0.12 * (*x - cap);
        }
    }
}

/// Priority-flood (eps 0.01 m) from all sea cells, or with no sea from the lowest cell.
/// Returns the filled surface and the pop order (downstream first).
/// [ATTR: priority-flood, Barnes et al. 2014]
pub fn flood(g: &Grid, h: &[f64], sea: &[bool]) -> (Vec<f64>, Vec<u32>) {
    let n = g.n;
    let eps = 0.01;
    let mut filled = vec![0.0; n];
    let mut seen = vec![false; n];
    let mut heap: MinHeap = BinaryHeap::new();
    for i in 0..n {
        if sea[i] {
            seen[i] = true;
            filled[i] = h[i];
            heap.push(Reverse((Key(h[i]), i as u32)));
        }
    }
    if heap.is_empty() && n > 0 {
        let i = (0..n)
            .min_by(|&a, &b| h[a].total_cmp(&h[b]).then(a.cmp(&b)))
            .unwrap_or(0);
        seen[i] = true;
        filled[i] = h[i];
        heap.push(Reverse((Key(h[i]), i as u32)));
    }
    let mut order = Vec::with_capacity(n);
    while let Some(Reverse((Key(f), i))) = heap.pop() {
        order.push(i);
        for &j in &g.nbr[i as usize] {
            let ju = j as usize;
            if !seen[ju] {
                seen[ju] = true;
                let nf = if h[ju] > f + eps { h[ju] } else { f + eps };
                filled[ju] = nf;
                heap.push(Reverse((Key(nf), j)));
            }
        }
    }
    (filled, order)
}

/// For every non-skipped cell the neighbour maximizing `drop^2/dist^2` among those with a
/// positive drop (chord distance); -1 if none.
pub fn receivers(g: &Grid, filled: &[f64], skip: &[bool]) -> Vec<i32> {
    let n = g.n;
    let mut rec = vec![-1i32; n];
    for i in 0..n {
        if skip[i] {
            continue;
        }
        let fi = filled[i];
        let mut best = -1i32;
        let mut slope = 0.0;
        for &j in &g.nbr[i] {
            let drop = fi - filled[j as usize];
            if drop > 0.0 {
                let s = drop * drop / g.chord2(i, j as usize);
                if s > slope {
                    slope = s;
                    best = j as i32;
                }
            }
        }
        rec[i] = best;
    }
    rec
}

/// Two implicit stream-power steps with the sea as base level; skipped unless water is liquid
/// and a sea exists. Depressions are left untouched.
/// [ATTR: implicit stream power, Braun & Willett 2013]
pub fn erode(g: &Grid, h: &[f64], sea: &[bool], wet: bool) -> Vec<f64> {
    let mut h = h.to_vec();
    if !wet || !sea.iter().any(|&s| s) {
        return h;
    }
    let n = g.n;
    for _ in 0..2 {
        let (filled, order) = flood(g, &h, sea);
        let rec = receivers(g, &filled, sea);
        let mut acc = vec![1.0f64; n];
        for &i in order.iter().rev() {
            let r = rec[i as usize];
            if r >= 0 {
                acc[r as usize] += acc[i as usize];
            }
        }
        let mut new = filled.clone();
        for &i in &order {
            let i = i as usize;
            let r = rec[i];
            if r >= 0 && !sea[i] {
                let r = r as usize;
                let c = 0.02 * sqrt(acc[i]);
                new[i] = 1.0f64.max((filled[i] + c * new[r]) / (1.0 + c));
                if new[i] <= new[r] {
                    new[i] = new[r] + 0.01;
                }
            }
        }
        h = (0..n)
            .map(|i| {
                if sea[i] || filled[i] > h[i] + 0.02 {
                    h[i]
                } else {
                    new[i]
                }
            })
            .collect();
    }
    h
}
