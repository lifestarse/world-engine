//! Made-up history inputs with provinces laid out as a ring or a grid.

use super::*;
use crate::tech::TECHS;

/// Provinces so many days from one to the next.
fn base(n: usize, adj: Vec<Vec<u32>>, step: f64, seed: u64) -> HistInput {
    // As much land in each, better and worse; a tier feeds more than the one before.
    let land = |p: usize| 4000.0 + 900.0 * ((p * 7) % 5) as f64;
    let edges = |p: usize, out: &mut Vec<(u32, f64)>| out.extend(adj[p].iter().map(|q| (*q, step)));
    // The chief place stands in the middle, each of the others a quarter of the way towards one of the neighbours.
    let comes = |i: usize| -> Vec<Near> {
        let q = i / 3;
        let days =
            crate::geo::dijkstra(n, &[(q as u32, 0)], 0.5 * power::rules().season_d, &edges).0;
        let to = (i % 3).checked_sub(1).and_then(|k| adj[q].get(k));
        let near = |(p, d): (usize, f64)| {
            let d = match to {
                // Its own people stand around the place, a third of the way to the next.
                _ if p == q => step / 3.0,
                None => d,
                Some(to) if *to as usize == p => d - step / 4.0,
                Some(_) => d + step / 4.0,
            };
            Near {
                prov: p as u32,
                part: 1.0,
                days: d,
                worth: std::array::from_fn(|t| power::at_hand(t, d)),
            }
        };
        let there = days.into_iter().enumerate().filter(|x| x.1.is_finite());
        there.map(near).collect()
    };
    HistInput {
        comes: (0..n * 3).map(comes).collect(),
        chief: (0..n as u32).map(|p| p * 3).collect(),
        town: (0..n * 3).map(|i| [0.1, 0.01, 0.01][i % 3]).collect(),
        keeps: (0..n)
            .map(|p| [1.0, 5.0, 12.0, 25.0, 40.0, 120.0, 300.0].map(|k| k * land(p)))
            .collect(),
        most: vec![[1.6; TIERS]; n],
        pace: 1.0,
        adj,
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

/// A ring of n provinces, 8 days apart.
pub fn ring(n: usize, seed: u64) -> HistInput {
    let adj = (0..n)
        .map(|p| {
            let mut v = vec![((p + n - 1) % n) as u32, ((p + 1) % n) as u32];
            v.sort_unstable();
            v.dedup();
            v
        })
        .collect();
    base(n, adj, 8.0, seed)
}

/// A w x h grid, 4-neighbour, 6 days from one to the next.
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
            v
        })
        .collect();
    base(w * h, adj, 6.0, seed)
}
