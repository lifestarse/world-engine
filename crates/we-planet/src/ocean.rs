//! \[NEW\] What the sea carries: heat and salt.
//!
//! Three things move it. The wind drags its top, and since the planet turns, the water gathers in great rings that lean on the
//! western side of a basin (Stommel 1948). Cold salt water sinks where it is heaviest, runs along the floor and comes up again
//! wherever wind and tides stir the depths; the top follows it back. And eddies mix neighbours. Water is never made or lost on the
//! way, so what warms one coast cools another. The air takes the heat over and spreads it over sea and land; ice floats where the
//! water would be colder than its frost. Numbers marked \[A\] are rounded and \[unverified\].

use crate::grid::{cross, dot, Grid};
use crate::records::Body;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use we_core::math::{self, clamp, powf, PI};

/// Heat of a m3 of sea water, J/K, and its weight, kg.
pub(crate) const HOLDS_J_M3_K: f64 = 4.1e6;
const WATER_KG_M3: f64 = 1025.0;
/// Salt of the sea of the Earth, g/kg, and the most that water holds before salt falls out of it.
pub const EARTH_SALT: f64 = 35.0;
pub const FULL_OF_SALT: f64 = 260.0;
/// Drag of the wind on the sea of the Earth, N/m2.
const DRAG_N_M2: f64 = 0.12;
/// \[A\] What brakes a current at the floor and the shores, 1/s.
const BRAKES: f64 = 1.5e-6;
/// The strongest ring that does not break up into eddies, m3/s.
const STRONGEST: f64 = 1.5e8;
/// \[A\] Water that sinks on the Earth, m3/s, over an ocean of such an area, m2, and how much heavier than the rest it is there,
/// kg/m3.
const SINKS: f64 = 3.0e7;
const EARTH_SEA_M2: f64 = 3.6e14;
const HEAVIER: f64 = 2.5;
/// \[A\] Part of a sea where water sinks, and the smallest sea that turns over, cells.
const SINKS_ON: f64 = 0.02;
const LEAST_SEA: usize = 12;
/// \[A\] Eddies: m2/s, and the depth they mix, m.
const EDDIES_M2_S: f64 = 1000.0;
const EDDIES_M: f64 = 400.0;
/// \[A\] The top gives heat to the air by so much for each kelvin, W/(m2 K), and the air gives it to the sky. The wind takes the heat of
/// the lowest km along, W/(m K) under a bar, and eddies of the air spread it by so much over a planet of radius one.
const TO_AIR: f64 = 30.0;
const TO_SKY: f64 = 2.0;
const WIND_CARRIES: f64 = 1.5e7;
const AIR_SPREADS: f64 = 0.35;
/// \[A\] How much more of the deep water comes up where the wind drives the top off a shore, and at the equator.
const UP_AT_SHORES: f64 = 25.0;
const UP_AT_EQUATOR: f64 = 3.0;
/// Rounds in which the rings settle, and the heat with the salt.
const RING_ROUNDS: usize = 50;
const HEAT_ROUNDS: usize = 45;
/// Leap of a round over its goal, so that it settles sooner.
const LEAPS: f64 = 1.5;

/// Salt of the sea of a planet, g/kg, that has so much water left: it came with the water, and stays when water is lost to the star.
pub fn salt_of(body: &Body, left_km3: f64) -> f64 {
    let came_km3 = body.water_fraction * body.mass_earth * crate::consts::M_E / 1.0e12;
    (EARTH_SALT * (came_km3 / left_km3.max(1.0e-9)).max(1.0)).min(FULL_OF_SALT)
}

/// Heat at which the sea freezes, C, by its salt.
pub fn freezes_c(salt: f64) -> f64 {
    -0.054 * salt
}

/// Weight of sea water less a constant, kg/m3.
fn heavy(t_c: f64, salt: f64) -> f64 {
    0.80 * salt - 0.07 * t_c - 0.0045 * t_c * t_c
}

/// What moves the sea of a planet and what it starts from.
pub struct Moved<'a> {
    pub g: &'a Grid,
    pub sea: &'a [bool],
    pub radius_m: f64,
    /// Turn of the planet, rad/s, and where the bands of its winds end, degrees; None = one side always looks at its star.
    pub turns: Option<(f64, f64, f64)>,
    pub wind: (&'a [f64], &'a [f64]),
    /// The air each cell gets, from which neighbours and what part from each.
    pub up: &'a [Vec<(u32, f64)>],
    pub pressure_bar: f64,
    /// Light and tides, the Earth = 1.
    pub light: f64,
    pub tides: f64,
    /// Heat at the level of the sea if nothing flowed, C.
    pub t_c: &'a [f64],
    /// Water that a cell of the sea loses to the air less what rain and rivers bring, mm a year; it sums up to nothing.
    pub dries_mm: &'a [f64],
    /// Mean salt, g/kg.
    pub salt: f64,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ocean {
    /// How much warmer each cell is for the currents, K; on land by the air that comes from the sea.
    pub warmer_k: Vec<f64>,
    /// Salt of each cell of the sea, g/kg.
    pub salt: Vec<f64>,
    /// Water that sinks and comes up again, m3/s, and the strongest ring.
    pub sinks_m3_s: f64,
    pub ring_m3_s: f64,
}

/// Drag of the wind to the east at a latitude, a share of the strongest: trades, westerlies, winds from the poles.
fn drag(lat: f64, trades_to: f64, west_to: f64) -> f64 {
    let a = lat.abs();
    if a < trades_to {
        -0.8 * math::sin(PI * a / trades_to)
    } else if a < west_to {
        math::sin(PI * (a - trades_to) / (west_to - trades_to))
    } else {
        -0.3 * math::sin(PI * (a - west_to) / (90.0 - west_to).max(1.0))
    }
}

/// The rings that the wind drives: how much water runs between a cell and the shore, m3/s.
fn rings(m: &Moved<'_>, drag_n_m2: f64) -> Vec<f64> {
    let (g, n) = (m.g, m.g.n);
    let mut ring = vec![0.0; n];
    let Some((omega, trades_to, west_to)) = m.turns else {
        return ring;
    };
    let step_m = g.edge * m.radius_m;
    let brakes = 2.0 / (3.0 * step_m * step_m) * BRAKES;
    struct Cell {
        i: usize,
        east: Vec<(usize, f64)>,
        all: f64,
        turned: f64,
    }
    let mut cells: Vec<Cell> = Vec::new();
    for i in (0..n).filter(|&i| m.sea[i]) {
        let lat = g.lat[i];
        // It turns by how the drag changes on the way to the pole.
        let at = |l: f64| drag(l, trades_to, west_to) * math::cos(math::to_rad(l));
        let round = (at(lat - 2.0) - at(lat + 2.0)) / math::to_rad(4.0);
        let turned =
            drag_n_m2 / WATER_KG_M3 * round / (m.radius_m * math::cos(math::to_rad(lat)).max(0.05));
        let beta = 2.0 * omega * math::cos(math::to_rad(lat)) / m.radius_m;
        let mut east = Vec::new();
        let mut far = 0.0;
        for &j in &g.nbr[i] {
            let j = j as usize;
            let d: f64 = (0..3)
                .map(|k| (g.xyz[j][k] - g.xyz[i][k]) * g.east[i][k])
                .sum();
            if d > 0.0 {
                east.push((j, d));
                far += d * d;
            }
        }
        for e in &mut east {
            e.1 *= beta / (far * m.radius_m);
        }
        let all = east.iter().map(|e| e.1).sum::<f64>() + brakes * g.nbr[i].len() as f64;
        cells.push(Cell {
            i,
            east,
            all,
            turned,
        });
    }
    // The news of a shore runs west.
    cells.sort_by(|a, b| g.lon[b.i].total_cmp(&g.lon[a.i]).then(a.i.cmp(&b.i)));
    for _ in 0..RING_ROUNDS {
        for c in &cells {
            let near: f64 = g.nbr[c.i].iter().map(|&j| ring[j as usize]).sum();
            let east: f64 = c.east.iter().map(|&(j, w)| w * ring[j]).sum();
            let to = (east + brakes * near - c.turned) / c.all;
            ring[c.i] = clamp(to, -STRONGEST, STRONGEST);
        }
    }
    ring
}

/// Water that runs from a cell to its neighbours in the rings, m3/s. Between two cells passes the difference of the rings at the
/// two corners they share, so what comes into a cell goes out of it, and none runs ashore.
fn ring_flows(m: &Moved<'_>, ring: &[f64], out: &mut Vec<(u32, u32, f64)>) {
    let g = m.g;
    for i in (0..g.n).filter(|&i| m.sea[i]) {
        for &j in g.nbr[i]
            .iter()
            .filter(|j| **j as usize > i && m.sea[**j as usize])
        {
            let (xi, xj) = (g.xyz[i], g.xyz[j as usize]);
            let way = [xj[0] - xi[0], xj[1] - xi[1], xj[2] - xi[2]];
            let right = cross(way, xi);
            let mut runs = 0.0;
            for &k in &g.nbr[i] {
                let ku = k as usize;
                if !m.sea[ku] || !g.nbr[j as usize].contains(&k) {
                    continue;
                }
                let xk = g.xyz[ku];
                let side = dot(right, [xk[0] - xi[0], xk[1] - xi[1], xk[2] - xi[2]]);
                let corner = (ring[i] + ring[j as usize] + ring[ku]) / 3.0;
                runs += if side > 0.0 { corner } else { -corner };
            }
            if runs > 0.0 {
                out.push((i as u32, j, runs));
            } else if runs < 0.0 {
                out.push((j, i as u32, -runs));
            }
        }
    }
}

/// Where water sinks and comes up, and its way over the top between them.
struct Turning {
    /// m3/s for each cell.
    sinks: Vec<f64>,
    rises: Vec<f64>,
    all: f64,
}

/// How much of the deep water comes up in a cell for each m2 of it: most where the wind drives the top off the shore.
fn stirred(m: &Moved<'_>, i: usize) -> f64 {
    let g = m.g;
    let lat = g.lat[i];
    if m.turns.is_none() {
        return 1.0;
    }
    if lat.abs() < 4.0 {
        return 1.0 + UP_AT_EQUATOR;
    }
    // The top moves to the right of the wind in the north, to the left in the south.
    let (u, v, s) = (m.wind.0[i], m.wind.1[i], lat.signum());
    let goes: [f64; 3] = std::array::from_fn(|k| s * (v * g.east[i][k] - u * g.north[i][k]));
    let (mut off, mut shores) = (0.0, 0.0);
    for &j in g.nbr[i].iter().filter(|j| !m.sea[**j as usize]) {
        let xj = g.xyz[j as usize];
        let ashore = [
            xj[0] - g.xyz[i][0],
            xj[1] - g.xyz[i][1],
            xj[2] - g.xyz[i][2],
        ];
        off -= dot(goes, ashore) / g.edge;
        shores += 1.0;
    }
    1.0 + if shores > 0.0 {
        UP_AT_SHORES * (off / shores).max(0.0)
    } else {
        0.0
    }
}

fn turning(m: &Moved<'_>, t_c: &[f64], salt: &[f64], out: &mut Vec<(u32, u32, f64)>) -> Turning {
    let (g, n) = (m.g, m.g.n);
    let area = |i: usize| g.frac[i] * 4.0 * PI * m.radius_m * m.radius_m;
    let weighs = |i: usize| heavy(t_c[i].max(freezes_c(salt[i])), salt[i]);
    let mut all = Turning {
        sinks: vec![0.0; n],
        rises: vec![0.0; n],
        all: 0.0,
    };
    // The wind and the tides pay for the lift, half each on the Earth.
    let stir = 0.5 * m.light + 0.5 * m.tides;
    let mut seen = vec![false; n];
    for start in 0..n {
        if seen[start] || !m.sea[start] {
            continue;
        }
        let mut basin = vec![start];
        seen[start] = true;
        let mut k = 0;
        while k < basin.len() {
            for &j in &g.nbr[basin[k]] {
                let j = j as usize;
                if m.sea[j] && !seen[j] {
                    seen[j] = true;
                    basin.push(j);
                }
            }
            k += 1;
        }
        if basin.len() < LEAST_SEA {
            continue;
        }
        let wide: f64 = basin.iter().map(|&i| area(i)).sum();
        let mean = basin.iter().map(|&i| area(i) * weighs(i)).sum::<f64>() / wide;
        basin.sort_by(|&a, &b| weighs(b).total_cmp(&weighs(a)).then(a.cmp(&b)));
        let (mut on, mut over, mut count) = (0.0, 0.0, 0);
        for &i in &basin {
            if on >= SINKS_ON * wide {
                break;
            }
            on += area(i);
            over += area(i) * (weighs(i) - mean);
            count += 1;
        }
        let over = (over / on).max(0.0);
        let runs =
            SINKS * wide / EARTH_SEA_M2 * powf(over / HEAVIER, 1.0 / 3.0) * powf(stir, 2.0 / 3.0);
        if !(runs > 0.0) {
            continue;
        }
        all.all += runs;
        let share: Vec<f64> = basin.iter().map(|&i| area(i) * stirred(m, i)).collect();
        let shares: f64 = share.iter().sum();
        for (&i, s) in basin.iter().zip(&share) {
            all.rises[i] = runs * s / shares;
        }
        for &i in &basin[..count] {
            all.sinks[i] = runs * area(i) / on;
        }
        // The shortest ways to where it sinks; along the western shores of a turning planet they are the easiest.
        let mut heap: BinaryHeap<Reverse<(u64, usize)>> = BinaryHeap::new();
        let mut cost = std::collections::BTreeMap::new();
        let mut next = vec![usize::MAX; n];
        for &i in &basin[..count] {
            heap.push(Reverse((0, i)));
            cost.insert(i, 0u64);
        }
        let mut order = Vec::with_capacity(basin.len());
        let mut done = vec![false; n];
        while let Some(Reverse((c, i))) = heap.pop() {
            if done[i] {
                continue;
            }
            done[i] = true;
            order.push(i);
            for &j in &g.nbr[i] {
                let j = j as usize;
                if !m.sea[j] || done[j] {
                    continue;
                }
                let c = c + if m.turns.is_some() && shore_in_the_west(m, j) {
                    4
                } else {
                    10
                };
                if cost.get(&j).is_none_or(|&old| c < old) {
                    cost.insert(j, c);
                    next[j] = i;
                    heap.push(Reverse((c, j)));
                }
            }
        }
        // What comes up runs on with what came from behind; what sinks on the way stays there.
        let mut has: Vec<f64> = all.rises.clone();
        for &i in order.iter().rev() {
            let to = next[i];
            if to != usize::MAX {
                out.push((i as u32, to as u32, has[i]));
                has[to] += has[i];
            }
        }
        // What the sinks got is not what they were to take: the water that sinks is what comes to them.
        for &i in &basin[..count] {
            all.sinks[i] = has[i];
        }
    }
    all
}

fn shore_in_the_west(m: &Moved<'_>, i: usize) -> bool {
    let g = m.g;
    g.nbr[i].iter().any(|&j| {
        let j = j as usize;
        !m.sea[j]
            && (0..3)
                .map(|k| (g.xyz[j][k] - g.xyz[i][k]) * g.east[i][k])
                .sum::<f64>()
                < -0.5 * g.edge
    })
}

/// Lets the sea of a planet flow until its heat and its salt come to rest.
pub fn flow(m: &Moved<'_>) -> Ocean {
    let (g, n) = (m.g, m.g.n);
    let area: Vec<f64> = g
        .frac
        .iter()
        .map(|f| f * 4.0 * PI * m.radius_m * m.radius_m)
        .collect();
    // The light pays for the wind: its work goes by the light, its drag by two thirds of it and by the weight of the air.
    let drag_n_m2 = DRAG_N_M2 * powf(m.light, 2.0 / 3.0) * powf(m.pressure_bar, 1.0 / 3.0);
    let ring = rings(m, drag_n_m2);
    let mut in_rings = Vec::new();
    ring_flows(m, &ring, &mut in_rings);
    let eddies = EDDIES_M2_S * EDDIES_M / math::sqrt(3.0);
    let spreads = {
        let r = m.radius_m / crate::consts::R_E;
        let slower = m
            .turns
            .map_or(1.0, |t| powf(7.292e-5 / t.0.max(1.0e-9), 0.5));
        2.0 / 3.0 * AIR_SPREADS * math::sqrt(m.pressure_bar) * clamp(slower, 0.3, 3.0)
            / (g.edge * g.edge * r * r)
    };
    let carries = WIND_CARRIES * m.pressure_bar / (g.edge * m.radius_m);
    let mut air = vec![0.0; n];
    let mut top: Vec<f64> = m.t_c.to_vec();
    let mut salt = vec![m.salt; n];
    let mut sinks_m3_s = 0.0;
    for _ in 0..2 {
        let mut runs = in_rings.clone();
        let turn = turning(m, &top, &salt, &mut runs);
        sinks_m3_s = turn.all;
        let mut into: Vec<Vec<(u32, f64)>> = vec![Vec::new(); n];
        for &(a, b, q) in &runs {
            into[b as usize].push((a, q));
        }
        for i in (0..n).filter(|&i| m.sea[i]) {
            for &j in g.nbr[i].iter().filter(|j| m.sea[**j as usize]) {
                into[i].push((j, eddies));
            }
        }
        let comes: Vec<f64> = (0..n)
            .map(|i| into[i].iter().map(|x| x.1).sum::<f64>() + turn.rises[i])
            .collect();
        let water = |top: &[f64], salt: &[f64], i: usize| top[i].max(freezes_c(salt[i]));
        for _ in 0..HEAT_ROUNDS {
            let (mut deep_t, mut deep_s, mut sunk) = (0.0, 0.0, 0.0);
            for i in (0..n).filter(|&i| turn.sinks[i] > 0.0) {
                deep_t += turn.sinks[i] * water(&top, &salt, i);
                deep_s += turn.sinks[i] * salt[i];
                sunk += turn.sinks[i];
            }
            if sunk > 0.0 {
                (deep_t, deep_s) = (deep_t / sunk, deep_s / sunk);
            }
            for i in 0..n {
                // What the water gives the air, W/m2, and how much less of it for each K the air is warmer: that part is
                // taken with the air of now, else a coarse net, where the air spreads little, swings ever wider.
                let (mut gives, mut less) = (0.0, 0.0);
                if m.sea[i] {
                    let (mut t, mut s) = (turn.rises[i] * deep_t, turn.rises[i] * deep_s);
                    for &(j, q) in &into[i] {
                        t += q * water(&top, &salt, j as usize);
                        s += q * salt[j as usize];
                    }
                    let c = HOLDS_J_M3_K / area[i];
                    // The top is as warm as the light and the air have it and as what comes to it makes it.
                    let rest = m.t_c[i] + air[i];
                    top[i] = (TO_AIR * rest + c * t) / (TO_AIR + c * comes[i]);
                    less = TO_AIR * c * comes[i] / (TO_AIR + c * comes[i]);
                    let ice = freezes_c(salt[i]);
                    if top[i] < ice {
                        less = 0.0;
                        // Under ice the water stays at its frost and gives the rest through it.
                        top[i] = rest + c * (t - comes[i] * ice) / TO_AIR;
                    }
                    gives = TO_AIR * (top[i] - rest) + less * air[i];
                    let loses = m.dries_mm[i] / 1000.0 / crate::consts::YEAR_S * area[i];
                    let holds = comes[i].max(1.0);
                    salt[i] = clamp((s + m.salt * loses) / holds, 0.0, FULL_OF_SALT);
                }
                let near: f64 = g.nbr[i].iter().map(|&j| air[j as usize]).sum();
                let wind: f64 = m.up[i].iter().map(|&(j, a)| a * air[j as usize]).sum();
                let blown = if m.up[i].is_empty() { 0.0 } else { carries };
                let k = g.nbr[i].len() as f64;
                let to =
                    (spreads * near + blown * wind + gives) / (spreads * k + blown + TO_SKY + less);
                air[i] += LEAPS * (to - air[i]);
            }
        }
    }
    let warmer_k = (0..n)
        .map(|i| {
            if m.sea[i] && top[i] > freezes_c(salt[i]) {
                top[i] - m.t_c[i]
            } else {
                air[i]
            }
        })
        .collect();
    Ocean {
        warmer_k,
        salt: (0..n)
            .map(|i| if m.sea[i] { salt[i] } else { 0.0 })
            .collect(),
        sinks_m3_s,
        ring_m3_s: ring.iter().fold(0.0, |a: f64, b| a.max(b.abs())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salt_water_freezes_later_and_is_heavier() {
        assert_eq!(freezes_c(0.0), 0.0);
        assert!((freezes_c(35.0) + 1.9).abs() < 0.2);
        assert!(heavy(2.0, 35.0) > heavy(20.0, 35.0) && heavy(2.0, 35.0) > heavy(2.0, 33.0));
    }

    #[test]
    fn currents_warm_the_poles_out_of_the_heat_of_the_equator() {
        let g = crate::grid::grid(4);
        // A sea with one narrow land from pole to pole.
        let sea: Vec<bool> = (0..g.n).map(|i| g.lon[i].abs() > 15.0).collect();
        let t_c: Vec<f64> = g.lat.iter().map(|l| 29.0 - 0.45 * l.abs()).collect();
        let still = vec![0.0; g.n];
        let up = vec![Vec::new(); g.n];
        let o = flow(&Moved {
            g: &g,
            sea: &sea,
            radius_m: 6.371e6,
            turns: Some((7.292e-5, 30.0, 60.0)),
            wind: (&still, &still),
            up: &up,
            pressure_bar: 1.0,
            light: 1.0,
            tides: 1.0,
            t_c: &t_c,
            dries_mm: &still,
            salt: EARTH_SALT,
        });
        let mean = |from: f64, to: f64| {
            let of: Vec<f64> = (0..g.n)
                .filter(|&i| sea[i] && (from..to).contains(&g.lat[i].abs()))
                .map(|i| o.warmer_k[i])
                .collect();
            of.iter().sum::<f64>() / of.len() as f64
        };
        assert!(o.sinks_m3_s > 0.0 && o.ring_m3_s > 0.0);
        assert!(mean(0.0, 15.0) < 0.0 && mean(50.0, 70.0) > 0.0);
        // Nothing dries or freezes the salt out, so it stays as it was.
        assert!((0..g.n).all(|i| if sea[i] {
            (o.salt[i] - EARTH_SALT).abs() < 0.5
        } else {
            o.salt[i] == 0.0
        }));
        // On wide cells it comes to rest as well: no currents warm or cool a sea by more than it differs from place to place.
        let wide = crate::grid::grid(2);
        let sea: Vec<bool> = (0..wide.n).map(|i| wide.lon[i].abs() > 15.0).collect();
        let t_c: Vec<f64> = wide.lat.iter().map(|l| 29.0 - 0.45 * l.abs()).collect();
        let (still, up) = (vec![0.0; wide.n], vec![Vec::new(); wide.n]);
        let coarse = flow(&Moved {
            g: &wide,
            sea: &sea,
            radius_m: 6.371e6,
            turns: Some((7.292e-5, 30.0, 60.0)),
            wind: (&still, &still),
            up: &up,
            pressure_bar: 1.0,
            light: 1.0,
            tides: 1.0,
            t_c: &t_c,
            dries_mm: &still,
            salt: EARTH_SALT,
        });
        assert!(
            coarse.warmer_k.iter().all(|k| k.abs() < 41.0),
            "{:?}",
            coarse.warmer_k
        );
    }
}
