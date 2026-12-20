//! Icosphere grid (s03 2.5, 3.7). Shared, immutable, one per subdivision level.

use crate::consts::{cells_for, MAX_SUBDIV};
use smallvec::SmallVec;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use we_core::math;

/// Cell neighbour / vertex triangle lists.
pub type Adj = SmallVec<[u32; 6]>;

/// The icosphere. Vertex order is part of the model (cell indices are public).
#[derive(Debug)]
pub struct Grid {
    pub subdiv: u8,
    /// 10*4^subdiv + 2.
    pub n: usize,
    /// Unit vectors of the cell centres.
    pub xyz: Vec<[f64; 3]>,
    /// 20*4^subdiv triangles.
    pub tris: Vec<[u32; 3]>,
    /// Neighbours in ascending index order; 12 cells have 5, the rest 6.
    pub nbr: Vec<Adj>,
    /// Triangles around each vertex, in triangle-index order.
    pub vtris: Vec<Adj>,
    /// Cell area as a fraction of the sphere; sums to 1.
    pub frac: Vec<f64>,
    /// Degrees; lat = asin(z).
    pub lat: Vec<f64>,
    /// Degrees; lon = atan2(y, x).
    pub lon: Vec<f64>,
    pub east: Vec<[f64; 3]>,
    pub north: Vec<[f64; 3]>,
    /// 10-degree lat/lon bucket -> first cell index falling in it (19 x 37 boxes, u32::MAX = empty).
    bucket: Vec<u32>,
    /// Mean angular distance (rad) from cell 0 to its neighbours.
    pub edge: f64,
}

#[inline]
pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(crate) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[inline]
pub(crate) fn unit(x: f64, y: f64, z: f64) -> [f64; 3] {
    let r = math::sqrt(x * x + y * y + z * z);
    if r > 0.0 {
        [x / r, y / r, z / r]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Spherical excess of a triangle (Van Oosterom-Strackee).
fn solid(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let num = dot(a, cross(b, c)).abs();
    let den = 1.0 + dot(a, b) + dot(b, c) + dot(c, a);
    2.0 * math::atan2(num, den)
}

/// Unit vector of a latitude / longitude in degrees.
pub fn latlon_to_xyz(lat_deg: f64, lon_deg: f64) -> [f64; 3] {
    let p = math::to_rad(lat_deg);
    let q = math::to_rad(lon_deg);
    [math::cos(p) * math::cos(q), math::cos(p) * math::sin(q), math::sin(p)]
}

/// Latitude / longitude in degrees of a unit vector.
pub fn xyz_to_latlon(p: [f64; 3]) -> (f64, f64) {
    (math::to_deg(math::asin(math::clamp(p[2], -1.0, 1.0))), math::to_deg(math::atan2(p[1], p[0])))
}

fn bucket_index(lat: f64, lon: f64) -> usize {
    let a = (((lat + 90.0) / 10.0).floor() as i64).clamp(0, 18) as usize;
    let b = (((lon + 180.0) / 10.0).floor() as i64).clamp(0, 36) as usize;
    a * 37 + b
}

impl Grid {
    /// Build the icosphere of a subdivision level (0..=7; the model uses 2..=7).
    pub fn build(subdiv: u8) -> Grid {
        let t = (1.0 + math::sqrt(5.0)) / 2.0;
        let raw: [[f64; 3]; 12] = [
            [-1.0, t, 0.0],
            [1.0, t, 0.0],
            [-1.0, -t, 0.0],
            [1.0, -t, 0.0],
            [0.0, -1.0, t],
            [0.0, 1.0, t],
            [0.0, -1.0, -t],
            [0.0, 1.0, -t],
            [t, 0.0, -1.0],
            [t, 0.0, 1.0],
            [-t, 0.0, -1.0],
            [-t, 0.0, 1.0],
        ];
        let mut verts: Vec<[f64; 3]> = raw.iter().map(|v| unit(v[0], v[1], v[2])).collect();
        let mut faces: Vec<[u32; 3]> = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];
        for _ in 0..subdiv {
            let mut cache: BTreeMap<(u32, u32), u32> = BTreeMap::new();
            let mut next = Vec::with_capacity(faces.len() * 4);
            let mut mid = |a: u32, b: u32, verts: &mut Vec<[f64; 3]>| -> u32 {
                let key = if a < b { (a, b) } else { (b, a) };
                if let Some(&m) = cache.get(&key) {
                    return m;
                }
                let va = verts[a as usize];
                let vb = verts[b as usize];
                verts.push(unit(va[0] + vb[0], va[1] + vb[1], va[2] + vb[2]));
                let m = (verts.len() - 1) as u32;
                cache.insert(key, m);
                m
            };
            for &[a, b, c] in &faces {
                let ab = mid(a, b, &mut verts);
                let bc = mid(b, c, &mut verts);
                let ca = mid(c, a, &mut verts);
                next.push([a, ab, ca]);
                next.push([b, bc, ab]);
                next.push([c, ca, bc]);
                next.push([ab, bc, ca]);
            }
            faces = next;
        }
        let n = verts.len();
        let mut nbr: Vec<Adj> = vec![Adj::new(); n];
        let mut vtris: Vec<Adj> = vec![Adj::new(); n];
        let mut area = vec![0.0; n];
        let add = |list: &mut Adj, x: u32| {
            if !list.contains(&x) {
                list.push(x);
            }
        };
        for (k, &[a, b, c]) in faces.iter().enumerate() {
            add(&mut nbr[a as usize], b);
            add(&mut nbr[a as usize], c);
            add(&mut nbr[b as usize], a);
            add(&mut nbr[b as usize], c);
            add(&mut nbr[c as usize], a);
            add(&mut nbr[c as usize], b);
            vtris[a as usize].push(k as u32);
            vtris[b as usize].push(k as u32);
            vtris[c as usize].push(k as u32);
            let e = solid(verts[a as usize], verts[b as usize], verts[c as usize]) / 3.0;
            area[a as usize] += e;
            area[b as usize] += e;
            area[c as usize] += e;
        }
        for l in &mut nbr {
            l.sort_unstable();
        }
        let total: f64 = area.iter().sum();
        let frac: Vec<f64> = area.iter().map(|x| x / total).collect();
        let mut lat = Vec::with_capacity(n);
        let mut lon = Vec::with_capacity(n);
        let mut east = Vec::with_capacity(n);
        let mut north = Vec::with_capacity(n);
        for v in &verts {
            let (la, lo) = xyz_to_latlon(*v);
            lat.push(la);
            lon.push(lo);
            let p = math::to_rad(la);
            let q = math::to_rad(lo);
            east.push([-math::sin(q), math::cos(q), 0.0]);
            north.push([-math::sin(p) * math::cos(q), -math::sin(p) * math::sin(q), math::cos(p)]);
        }
        let mut bucket = vec![u32::MAX; 19 * 37];
        for i in 0..n {
            let b = bucket_index(lat[i], lon[i]);
            if bucket[b] == u32::MAX {
                bucket[b] = i as u32;
            }
        }
        let edge = nbr[0]
            .iter()
            .map(|&j| math::acos(math::clamp(dot(verts[0], verts[j as usize]), -1.0, 1.0)))
            .sum::<f64>()
            / nbr[0].len() as f64;
        Grid { subdiv, n, xyz: verts, tris: faces, nbr, vtris, frac, lat, lon, east, north, bucket, edge }
    }

    /// The bucket cell of a 10-degree box, if any cell falls in it.
    pub fn bucket_cell(&self, lat: f64, lon: f64) -> Option<u32> {
        let b = self.bucket[bucket_index(lat, lon)];
        (b != u32::MAX).then_some(b)
    }

    /// Nearest cell centre: start at the bucket cell, then steepest ascent of the dot product
    /// (first maximum in ascending neighbour order). Returns the global nearest vertex.
    pub fn nearest_xyz(&self, p: [f64; 3]) -> u32 {
        let (la, lo) = xyz_to_latlon(p);
        let mut i = self.bucket_cell(la, lo).unwrap_or(0);
        let mut best = dot(self.xyz[i as usize], p);
        loop {
            let mut moved = false;
            let cur = i;
            for &j in &self.nbr[cur as usize] {
                let d = dot(self.xyz[j as usize], p);
                if d > best {
                    best = d;
                    i = j;
                    moved = true;
                }
            }
            if !moved {
                return i;
            }
        }
    }

    /// Nearest cell by brute force (tests and tools).
    pub fn nearest_brute(&self, p: [f64; 3]) -> u32 {
        let mut best = f64::NEG_INFINITY;
        let mut bi = 0;
        for (i, v) in self.xyz.iter().enumerate() {
            let d = dot(*v, p);
            if d > best {
                best = d;
                bi = i as u32;
            }
        }
        bi
    }

    /// Triangle around vertex `i` containing `p` and its barycentric weights (clamped >= 0,
    /// renormalized). Returns the triangle's corners, weights and triangle index.
    pub fn barycentric(&self, i: u32, p: [f64; 3]) -> ([u32; 3], [f64; 3]) {
        let (c, w, _) = self.barycentric_tri(i, p);
        (c, w)
    }

    /// Like `barycentric`, also returning the triangle index (s03 8.13).
    pub fn barycentric_tri(&self, i: u32, p: [f64; 3]) -> ([u32; 3], [f64; 3], u32) {
        let mut best: Option<([u32; 3], [f64; 3], u32)> = None;
        let mut best_min = -1e9;
        for &k in &self.vtris[i as usize] {
            let [ia, ib, ic] = self.tris[k as usize];
            let a = self.xyz[ia as usize];
            let b = self.xyz[ib as usize];
            let c = self.xyz[ic as usize];
            let mut wa = dot(p, cross(b, c));
            let mut wb = dot(p, cross(c, a));
            let mut wc = dot(p, cross(a, b));
            let s = wa + wb + wc;
            if s == 0.0 {
                continue;
            }
            wa /= s;
            wb /= s;
            wc /= s;
            let m = wa.min(wb).min(wc);
            if m > best_min {
                best_min = m;
                best = Some(([ia, ib, ic], [wa, wb, wc], k));
            }
            if m >= 0.0 {
                break;
            }
        }
        let (c, w, k) = best.unwrap_or(([i, i, i], [1.0, 0.0, 0.0], self.vtris[i as usize][0]));
        let wa = w[0].max(0.0);
        let wb = w[1].max(0.0);
        let wc = w[2].max(0.0);
        let s = wa + wb + wc;
        if s > 0.0 {
            (c, [wa / s, wb / s, wc / s], k)
        } else {
            (c, [1.0, 0.0, 0.0], k)
        }
    }

    /// Chord distance squared between two cell centres.
    pub fn chord2(&self, i: usize, j: usize) -> f64 {
        let a = self.xyz[i];
        let b = self.xyz[j];
        (a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]) + (a[2] - b[2]) * (a[2] - b[2])
    }

    /// Whether `j` is a neighbour of `i`.
    pub fn is_neighbor(&self, i: u32, j: u32) -> bool {
        self.nbr[i as usize].binary_search(&j).is_ok()
    }
}

static GRIDS: [OnceLock<Arc<Grid>>; (MAX_SUBDIV + 1) as usize] =
    [const { OnceLock::new() }; (MAX_SUBDIV + 1) as usize];

/// Process-wide memo of the grid of a subdivision level (clamped to 0..=7).
pub fn grid(subdiv: u8) -> Arc<Grid> {
    let s = subdiv.min(MAX_SUBDIV);
    GRIDS[s as usize].get_or_init(|| Arc::new(Grid::build(s))).clone()
}

/// The grid size of a subdivision level without building it.
pub fn cells(subdiv: u8) -> usize {
    cells_for(subdiv.min(MAX_SUBDIV))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_sizes_and_edges() {
        for (s, n, edge) in [(2u8, 162usize, 0.27678718), (3, 642, 0.13839359), (4, 2562, 0.06919679), (5, 10242, 0.03459840)] {
            let g = grid(s);
            assert_eq!(g.n, n);
            assert_eq!(g.n, cells_for(s));
            assert_eq!(g.tris.len(), 20 * (1 << (2 * s)));
            assert!((g.edge - edge).abs() < 1e-8, "edge {} at {}", g.edge, s);
            assert_eq!(g.nbr.iter().filter(|l| l.len() == 5).count(), 12);
            assert!(g.nbr.iter().all(|l| l.len() == 5 || l.len() == 6));
            let total: f64 = g.frac.iter().sum();
            assert!((total - 1.0).abs() < 1e-12);
        }
        let g = grid(5);
        let mn = g.frac.iter().cloned().fold(f64::INFINITY, f64::min);
        let mx = g.frac.iter().cloned().fold(0.0, f64::max);
        assert!((mn - 7.5505e-5).abs() < 1e-8, "{mn}");
        assert!((mx - 1.17536e-4).abs() < 1e-9, "{mx}");
    }

    #[test]
    fn neighbours_symmetric_and_sorted() {
        let g = grid(4);
        for i in 0..g.n {
            assert!(g.nbr[i].windows(2).all(|w| w[0] < w[1]));
            for &j in &g.nbr[i] {
                assert!(g.nbr[j as usize].contains(&(i as u32)));
            }
        }
    }

    #[test]
    fn nearest_equals_brute_force() {
        let g = grid(4);
        let mut r = crate::rng::stream(3, 0, "nearest-test");
        for _ in 0..300 {
            let p = unit(r.normal(), r.normal(), r.normal());
            let a = g.nearest_xyz(p);
            let b = g.nearest_brute(p);
            assert!((dot(g.xyz[a as usize], p) - dot(g.xyz[b as usize], p)).abs() < 1e-9);
        }
    }

    #[test]
    fn barycentric_weights_reconstruct_point() {
        let g = grid(3);
        let mut r = crate::rng::stream(4, 0, "bary-test");
        for _ in 0..200 {
            let p = unit(r.normal(), r.normal(), r.normal());
            let i = g.nearest_xyz(p);
            let (c, w) = g.barycentric(i, p);
            assert!(w.iter().all(|&x| (0.0..=1.0).contains(&x)));
            assert!((w[0] + w[1] + w[2] - 1.0).abs() < 1e-12);
            assert!(c.contains(&i));
            // the weights reconstruct the point: sum w_k xyz_k is parallel to p (gnomonic weights)
            let q = [0, 1, 2].iter().fold([0.0; 3], |acc, &k| {
                let v = g.xyz[c[k] as usize];
                [acc[0] + w[k] * v[0], acc[1] + w[k] * v[1], acc[2] + w[k] * v[2]]
            });
            let x = cross(q, p);
            let qn = we_core::math::sqrt(dot(q, q));
            assert!(we_core::math::sqrt(dot(x, x)) <= 1e-9 * qn, "weights do not reconstruct the point");
            assert!(dot(q, p) > 0.0);
            // at a vertex, the vertex takes all the weight
            let (_, w0) = g.barycentric(i, g.xyz[i as usize]);
            assert!(w0.iter().cloned().fold(0.0, f64::max) > 1.0 - 1e-9);
        }
    }

    #[test]
    fn latlon_roundtrip() {
        let p = latlon_to_xyz(10.0, 20.0);
        let (la, lo) = xyz_to_latlon(p);
        assert!((la - 10.0).abs() < 1e-12 && (lo - 20.0).abs() < 1e-12);
    }
}
