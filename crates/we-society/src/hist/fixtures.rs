//! Made-up history inputs with provinces laid out as a ring or a grid.

use super::*;
use crate::tech::TECHS;

fn base(n: usize, adj: Vec<Vec<(u32, f64, f64)>>, seed: u64) -> HistInput {
    // As much land in each, better and worse; a tier feeds more than the one before.
    let land = |p: usize| 4000.0 + 900.0 * ((p * 7) % 5) as f64;
    HistInput {
        keeps: (0..n)
            .map(|p| [1.0, 5.0, 12.0, 25.0, 40.0, 120.0, 300.0].map(|k| k * land(p)))
            .collect(),
        most: vec![[1.6; TIERS]; n],
        pace: 1.0,
        adj,
        area_km2: vec![40_000.0; n],
        prov_of: (0..n * 3).map(|i| (i / 3) as i32).collect(),
        share: (0..n * 3).map(|i| [0.6, 0.3, 0.1][i % 3]).collect(),
        kmd: TECHS[3].kmd,
        reach_km: std::array::from_fn(|t| TECHS[t].reach_km),
        armies: std::array::from_fn(|t| TECHS[t].army),
        seed,
        start: 0,
        tech0: 3,
        changes: Vec::new(),
        shocks: Vec::new(),
        told: None,
    }
}

/// A ring of n provinces, 8 days and 200 km apart.
pub fn ring(n: usize, seed: u64) -> HistInput {
    let adj = (0..n)
        .map(|p| {
            let mut v = vec![
                (((p + n - 1) % n) as u32, 8.0, 200.0),
                (((p + 1) % n) as u32, 8.0, 200.0),
            ];
            v.sort_by_key(|x| x.0);
            v.dedup_by_key(|x| x.0);
            v
        })
        .collect();
    base(n, adj, seed)
}

/// A w x h grid, 4-neighbour.
pub fn grid(w: usize, h: usize, seed: u64) -> HistInput {
    let adj = (0..w * h)
        .map(|p| {
            let (x, y) = (p % w, p / w);
            let mut v = Vec::new();
            if y > 0 {
                v.push((p - w) as u32);
            }
            if x > 0 {
                v.push((p - 1) as u32);
            }
            if x + 1 < w {
                v.push((p + 1) as u32);
            }
            if y + 1 < h {
                v.push((p + w) as u32);
            }
            v.into_iter().map(|q| (q, 6.0, 150.0)).collect()
        })
        .collect();
    base(w * h, adj, seed)
}
