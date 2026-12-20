//! Hydrology: depressions, lakes, routing, rivers and connected components
//! (s03 3.14, 3.15, 3.19; Python `sim/planet/hydrology.py`).
//!
//! s03 7.1 fix: with no condensed water (state None or Steam) no depression becomes a lake: every
//! pit is a dry basin, water is routed down the true relief and nothing is filled. Even on a wet
//! planet an open (fresh) lake needs strictly positive inflow.

use crate::consts::LAKE_MIN_DEPTH_M;
use crate::grid::Grid;
use crate::records::RiverEnd;
use crate::relief::{flood, receivers, Key, MinHeap};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap, VecDeque};

/// A lake record (s03 2.6). Area, level and depth are rounded at storage (1 dp).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lake {
    pub id: u32,
    /// Python kind "salt" == endorheic.
    pub salt: bool,
    pub endorheic: bool,
    /// Sorted.
    pub cells: Vec<u32>,
    pub cells_n: u32,
    pub area_km2: f64,
    pub level_m: f64,
    pub max_depth_m: f64,
    pub outlet: Option<u32>,
}

/// A river: course from source to mouth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct River {
    pub id: u32,
    pub course: Vec<u32>,
    pub length_cells: u32,
    /// At the mouth cell, km3/yr (3 dp).
    pub discharge_km3y: f64,
    pub end: RiverEnd,
}

/// Inputs of hydrology taken from the climate.
pub struct WaterInputs<'a> {
    pub precip: &'a [f64],
    pub pet: &'a [f64],
    pub runoff: &'a [f64],
}

/// Output of `make_hydrology`.
#[derive(Clone, Debug, PartialEq)]
pub struct Hydrology {
    pub h: Vec<f64>,
    pub rec: Vec<i32>,
    pub flow: Vec<f64>,
    pub lake: Vec<i32>,
    pub lakes: Vec<Lake>,
    pub surface: Vec<f64>,
    /// Sorted sink cells of closed basins (salt pans).
    pub terminal: Vec<u32>,
    /// [NEW] Members of closed basins (dry or with a salt lake): their water never reaches the sea.
    pub endorheic_basin: Vec<bool>,
}

/// Kahn topological order of a receiver graph (sources first, FIFO seeded in index order).
pub fn topo(rec: &[i32]) -> Vec<u32> {
    let n = rec.len();
    let mut indeg = vec![0u32; n];
    for &r in rec {
        if r >= 0 {
            indeg[r as usize] += 1;
        }
    }
    let mut q: VecDeque<u32> = (0..n as u32).filter(|&i| indeg[i as usize] == 0).collect();
    let mut out = Vec::with_capacity(n);
    while let Some(i) = q.pop_front() {
        out.push(i);
        let r = rec[i as usize];
        if r >= 0 {
            indeg[r as usize] -= 1;
            if indeg[r as usize] == 0 {
                q.push_back(r as u32);
            }
        }
    }
    out
}

fn cut_hot(rec: &mut [i32], hot: &[bool]) {
    for i in 0..rec.len() {
        if hot[i] || (rec[i] >= 0 && hot[rec[i] as usize]) {
            rec[i] = -1;
        }
    }
}

/// Lakes, flow routing and the final water surface.
#[allow(clippy::too_many_arguments)]
pub fn make_hydrology(g: &Grid, h: &[f64], sea: &[bool], clim: &WaterInputs<'_>, area_km2: f64, wet: bool, hot: &[bool]) -> Hydrology {
    let n = g.n;
    let a_cell: Vec<f64> = g.frac.iter().map(|f| f * area_km2).collect();
    let local: Vec<f64> = (0..n).map(|i| clim.runoff[i] * a_cell[i] * 1e-6).collect(); // km3/yr made in the cell
    let evap: Vec<f64> = (0..n).map(|i| (clim.pet[i] - clim.precip[i]).max(0.0) * a_cell[i] * 1e-6).collect();
    let mut h = h.to_vec();
    if !wet {
        return dry_hydrology(g, h, sea, &local, hot);
    }

    // Step A: depressions
    let (mut filled, _) = flood(g, &h, sea);
    let in_dep: Vec<bool> = (0..n).map(|i| !sea[i] && !hot[i] && filled[i] - h[i] >= LAKE_MIN_DEPTH_M).collect();
    for i in 0..n {
        if !sea[i] && !in_dep[i] {
            h[i] = h[i].max(filled[i]); // shallow pits are silted up
        }
    }
    for i in 0..n {
        if !in_dep[i] {
            filled[i] = h[i];
        }
    }
    let mut dep_id = vec![-1i32; n];
    let mut deps: Vec<Vec<u32>> = Vec::new();
    for i in 0..n {
        if in_dep[i] && dep_id[i] < 0 {
            let did = deps.len() as i32;
            dep_id[i] = did;
            let mut cells = vec![i as u32];
            let mut stack = vec![i];
            while let Some(c) = stack.pop() {
                for &j in &g.nbr[c] {
                    let ju = j as usize;
                    if in_dep[ju] && dep_id[ju] < 0 && (filled[ju] - filled[c]).abs() <= 1.0 {
                        dep_id[ju] = did;
                        cells.push(j);
                        stack.push(ju);
                    }
                }
            }
            deps.push(cells);
        }
    }
    let mut rec = receivers(g, &filled, sea);
    let mut outlets: Vec<u32> = Vec::with_capacity(deps.len());
    for (did, cells) in deps.iter().enumerate() {
        let out = *cells
            .iter()
            .min_by(|&&a, &&b| filled[a as usize].total_cmp(&filled[b as usize]).then(a.cmp(&b)))
            .unwrap_or(&cells[0]);
        outlets.push(out);
        let mut seen = BTreeSet::from([out]);
        let mut queue = VecDeque::from([out]);
        while let Some(c) = queue.pop_front() {
            for &j in &g.nbr[c as usize] {
                if dep_id[j as usize] == did as i32 && seen.insert(j) {
                    rec[j as usize] = c as i32; // everything drains to the outlet
                    queue.push_back(j);
                }
            }
        }
    }
    cut_hot(&mut rec, hot);

    // Step B: is each depression open or closed?
    let mut outlet_of = vec![-1i32; n];
    for (d, &o) in outlets.iter().enumerate() {
        outlet_of[o as usize] = d as i32;
    }
    let need: Vec<f64> = deps.iter().map(|cells| cells.iter().map(|&c| evap[c as usize]).sum()).collect();
    let mut q = vec![0.0; n];
    let mut closed = vec![false; deps.len()];
    for &i in &topo(&rec) {
        let i = i as usize;
        if sea[i] {
            continue;
        }
        q[i] += local[i];
        let d = outlet_of[i];
        if d >= 0 {
            let du = d as usize;
            if q[i] > 0.0 && q[i] >= need[du] {
                q[i] -= need[du]; // the lake overflows: open
            } else {
                closed[du] = true; // nothing passes downstream
                continue;
            }
        }
        if rec[i] >= 0 {
            let r = rec[i] as usize;
            q[r] += q[i];
        }
    }

    // Step C: build lakes
    let mut lake = vec![-1i32; n];
    let mut lakes: Vec<Lake> = Vec::new();
    let mut level: Vec<Option<f64>> = vec![None; n];
    let mut terminal: BTreeSet<u32> = BTreeSet::new();
    let mut endorheic_basin = vec![false; n];
    for (did, cells) in deps.iter().enumerate() {
        if !closed[did] {
            let lid = lakes.len() as i32;
            let lv = filled[outlets[did] as usize];
            for &c in cells {
                lake[c as usize] = lid;
                level[c as usize] = Some(lv);
            }
            let mut sorted = cells.clone();
            sorted.sort_unstable();
            let area: f64 = cells.iter().map(|&c| a_cell[c as usize]).sum();
            let max_depth = cells.iter().map(|&c| lv - h[c as usize]).fold(f64::NEG_INFINITY, f64::max);
            lakes.push(Lake {
                id: lid as u32,
                salt: false,
                endorheic: false,
                cells_n: sorted.len() as u32,
                cells: sorted,
                area_km2: area,
                level_m: lv,
                max_depth_m: max_depth,
                outlet: Some(outlets[did]),
            });
            continue;
        }
        // closed (endorheic) basin
        for &c in cells {
            endorheic_basin[c as usize] = true;
        }
        let is_member = |c: u32| dep_id[c as usize] == did as i32;
        let sink = *cells
            .iter()
            .min_by(|&&a, &&b| h[a as usize].total_cmp(&h[b as usize]).then(a.cmp(&b)))
            .unwrap_or(&cells[0]);
        let mut inner: Vec<Option<f64>> = vec![None; 0];
        inner.resize(cells.len(), None);
        // map cell -> position in `cells` (cells are few; sorted index for lookup)
        let mut pos: Vec<(u32, usize)> = cells.iter().enumerate().map(|(k, &c)| (c, k)).collect();
        pos.sort_unstable();
        let at = |c: u32| pos.binary_search_by(|p| p.0.cmp(&c)).map(|k| pos[k].1).ok();
        let mut heap: MinHeap = BinaryHeap::new();
        if let Some(k) = at(sink) {
            inner[k] = Some(h[sink as usize]);
        }
        heap.push(Reverse((Key(h[sink as usize]), sink)));
        let mut popped: Vec<u32> = Vec::with_capacity(cells.len());
        let mut done = vec![false; cells.len()];
        while let Some(Reverse((Key(f), c))) = heap.pop() {
            let Some(kc) = at(c) else { continue };
            if done[kc] {
                continue;
            }
            done[kc] = true;
            popped.push(c);
            for &j in &g.nbr[c as usize] {
                if !is_member(j) {
                    continue;
                }
                let Some(kj) = at(j) else { continue };
                if done[kj] {
                    continue;
                }
                let nf = h[j as usize].max(f + 0.01);
                if inner[kj].is_none_or(|x| nf < x) {
                    inner[kj] = Some(nf);
                    heap.push(Reverse((Key(nf), j)));
                }
            }
        }
        let inner_v: Vec<f64> = cells.iter().enumerate().map(|(k, &c)| inner[k].unwrap_or(h[c as usize])).collect();
        let inner_of = |c: u32| at(c).map_or(0.0, |k| inner_v[k]);
        let inflow = q[outlets[did] as usize]; // water that reached the basin
        let area_all: f64 = cells.iter().map(|&c| a_cell[c as usize]).sum();
        let evap_rate = need[did] / area_all.max(1e-9); // km3/yr per km2
        let wet_area = if evap_rate > 0.0 { inflow / evap_rate } else { 0.0 };
        let mut chosen: Vec<u32> = Vec::new();
        let mut acc = 0.0;
        if inflow > 0.5 {
            for &c in &popped {
                if acc >= wet_area && !chosen.is_empty() {
                    break;
                }
                chosen.push(c);
                acc += a_cell[c as usize];
            }
        }
        let chosen_set: BTreeSet<u32> = chosen.iter().copied().collect();
        for &c in cells {
            let iv = inner_of(c);
            filled[c as usize] = iv;
            if !chosen_set.contains(&c) {
                h[c as usize] = iv;
            }
        }
        rec[outlets[did] as usize] = -1;
        for &c in cells {
            let ic = inner_of(c);
            let mut best = -1i32;
            let mut slope = 0.0;
            for &j in &g.nbr[c as usize] {
                if is_member(j) {
                    let drop = ic - inner_of(j);
                    if drop > slope {
                        slope = drop;
                        best = j as i32;
                    }
                }
            }
            rec[c as usize] = best;
        }
        rec[sink as usize] = -1;
        terminal.insert(sink);
        if !chosen.is_empty() {
            let lv = chosen.iter().map(|&c| inner_of(c)).fold(f64::NEG_INFINITY, f64::max);
            let lid = lakes.len() as i32;
            for &c in &chosen {
                lake[c as usize] = lid;
                level[c as usize] = Some(lv);
                filled[c as usize] = lv;
                rec[c as usize] = -1;
            }
            for &c in cells {
                if level[c as usize].is_none() && filled[c as usize] < lv {
                    filled[c as usize] = lv + 0.01;
                }
            }
            let mut sorted = chosen.clone();
            sorted.sort_unstable();
            let area: f64 = chosen.iter().map(|&c| a_cell[c as usize]).sum();
            let max_depth = chosen.iter().map(|&c| lv - h[c as usize]).fold(f64::NEG_INFINITY, f64::max);
            lakes.push(Lake {
                id: lid as u32,
                salt: true,
                endorheic: true,
                cells_n: sorted.len() as u32,
                cells: sorted,
                area_km2: area,
                level_m: lv,
                max_depth_m: max_depth,
                outlet: None,
            });
        }
    }
    cut_hot(&mut rec, hot);

    // Step D: final surface and discharge
    let mut surface: Vec<f64> = (0..n).map(|i| if sea[i] { 0.0 } else { filled[i] }).collect();
    for i in 0..n {
        if let Some(lv) = level[i] {
            surface[i] = lv;
        }
    }
    let order = topo(&rec);
    let mut flow = vec![0.0; n];
    for &i in &order {
        let i = i as usize;
        if sea[i] {
            continue;
        }
        flow[i] += local[i];
        let lid = lake[i];
        if lid >= 0 {
            let lk = &lakes[lid as usize];
            if lk.outlet == Some(i as u32) {
                let e: f64 = lk.cells.iter().map(|&c| evap[c as usize]).sum();
                flow[i] = (flow[i] - e).max(0.0);
            }
            if lk.endorheic {
                continue; // water stops here
            }
        }
        if rec[i] >= 0 {
            let r = rec[i] as usize;
            flow[r] += flow[i];
        }
    }
    for i in 0..n {
        if !sea[i] && lake[i] < 0 {
            h[i] = surface[i];
        }
    }
    for &i in order.iter().rev() {
        let i = i as usize;
        let r = rec[i];
        if r >= 0 && surface[r as usize] > surface[i] && lake[i] < 0 {
            surface[i] = surface[r as usize];
            if !sea[i] {
                h[i] = surface[i];
            }
        }
    }
    Hydrology { h, rec, flow, lake, lakes, surface, terminal: terminal.into_iter().collect(), endorheic_basin }
}

/// s03 7.1 fix: a planet without condensed water has no lakes. Water (if any is made) runs down the
/// true relief; pits are dry closed basins.
fn dry_hydrology(g: &Grid, h: Vec<f64>, sea: &[bool], local: &[f64], hot: &[bool]) -> Hydrology {
    let n = g.n;
    let mut rec = receivers(g, &h, sea);
    cut_hot(&mut rec, hot);
    let order = topo(&rec);
    let mut flow = vec![0.0; n];
    for &i in &order {
        let i = i as usize;
        if sea[i] {
            continue;
        }
        flow[i] += local[i];
        if rec[i] >= 0 {
            let r = rec[i] as usize;
            flow[r] += flow[i];
        }
    }
    let surface: Vec<f64> = (0..n).map(|i| if sea[i] { 0.0 } else { h[i] }).collect();
    let endorheic_basin = vec![!sea.iter().any(|&s| s); n];
    Hydrology { h, rec, flow, lake: vec![-1; n], lakes: Vec::new(), surface, terminal: Vec::new(), endorheic_basin }
}

/// River threshold of s03 3.15: `max(8.0, 0.0006*area_km2/n)` km3/yr.
pub fn river_threshold(area_km2: f64, n: usize) -> f64 {
    8.0f64.max(0.0006 * area_km2 / n as f64)
}

/// Rivers by descending flow; returns the river id column and the river records. River ends are
/// resolved after all rivers exist, so a confluence always names an existing river.
pub fn build_rivers(g: &Grid, sea: &[bool], hyd: &Hydrology, threshold: f64) -> (Vec<i32>, Vec<River>) {
    let n = g.n;
    let rec = &hyd.rec;
    let flow = &hyd.flow;
    let lake = &hyd.lake;
    let is_river: Vec<bool> = (0..n).map(|i| !sea[i] && lake[i] < 0 && flow[i] >= threshold).collect();
    let mut upstream: Vec<Vec<u32>> = vec![Vec::new(); n];
    for i in 0..n {
        let r = rec[i];
        if r >= 0 && is_river[i] && is_river[r as usize] {
            upstream[r as usize].push(i as u32);
        }
    }
    let mut river = vec![-1i32; n];
    let mut courses: Vec<Vec<u32>> = Vec::new();
    let mut cells: Vec<u32> = (0..n as u32).filter(|&c| is_river[c as usize]).collect();
    cells.sort_by(|&a, &b| flow[b as usize].total_cmp(&flow[a as usize]).then(a.cmp(&b)));
    for &i in &cells {
        if river[i as usize] >= 0 {
            continue;
        }
        let rid = courses.len() as i32;
        let mut course = vec![i];
        river[i as usize] = rid;
        let mut c = i;
        loop {
            let best = upstream[c as usize]
                .iter()
                .copied()
                .filter(|&u| river[u as usize] < 0)
                .max_by(|&a, &b| flow[a as usize].total_cmp(&flow[b as usize]).then(b.cmp(&a)));
            match best {
                Some(u) => {
                    river[u as usize] = rid;
                    course.push(u);
                    c = u;
                }
                None => break,
            }
        }
        course.reverse();
        courses.push(course);
    }
    let rivers = courses
        .into_iter()
        .enumerate()
        .map(|(rid, course)| {
            let mouth = course[course.len() - 1] as usize;
            let r = rec[mouth];
            let end = if r < 0 {
                RiverEnd::Endorheic { cell: None }
            } else {
                let ru = r as usize;
                if sea[ru] {
                    RiverEnd::Sea { cell: r as u32 }
                } else if lake[ru] >= 0 {
                    RiverEnd::Lake { lake: lake[ru] as u32 }
                } else if is_river[ru] && river[ru] >= 0 && river[ru] as usize != rid {
                    RiverEnd::Confluence { river: river[ru] as u32 }
                } else {
                    RiverEnd::Endorheic { cell: Some(r as u32) }
                }
            };
            River {
                id: rid as u32,
                length_cells: course.len() as u32,
                discharge_km3y: flow[mouth],
                course,
                end,
            }
        })
        .collect();
    (river, rivers)
}

/// Connected components of a mask (DFS in index order), each component's cells sorted, components
/// ordered by (-cell count, first cell).
pub fn components(g: &Grid, mask: &[bool]) -> Vec<Vec<u32>> {
    let mut seen = vec![false; g.n];
    let mut out: Vec<Vec<u32>> = Vec::new();
    for i in 0..g.n {
        if mask[i] && !seen[i] {
            seen[i] = true;
            let mut cells = vec![i as u32];
            let mut stack = vec![i];
            while let Some(c) = stack.pop() {
                for &j in &g.nbr[c] {
                    if mask[j as usize] && !seen[j as usize] {
                        seen[j as usize] = true;
                        cells.push(j);
                        stack.push(j as usize);
                    }
                }
            }
            cells.sort_unstable();
            out.push(cells);
        }
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    out
}
