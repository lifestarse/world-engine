//! \[NEW\] s04 8.9 multi-species coexistence: one PolityGeo per sapient species on the shared cell grid,
//! each with its own part A history, and contact edges where the species' provinces touch (same cell or
//! neighbouring cells). Pure function of the geos and the surface; deterministic order everywhere.

use std::collections::BTreeMap;

use crate::geo::PolityGeo;
use crate::surface::Surface;

pub use we_contracts::polity::{Coexistence, Contact, SpeciesPolity};

/// Province of each cell of a geo (cells outside any province are absent).
fn cell_owner(g: &PolityGeo) -> BTreeMap<u32, u32> {
    let mut m = BTreeMap::new();
    for (p, pr) in g.provs.iter().enumerate() {
        for c in &pr.cells {
            m.entry(*c).or_insert(p as u32);
        }
    }
    m
}

/// Contact edges between every pair of geos (index order of 'geos').
pub fn contacts(s: &Surface, geos: &[Option<&PolityGeo>]) -> Vec<Contact> {
    let owners: Vec<Option<BTreeMap<u32, u32>>> = geos.iter().map(|g| g.map(cell_owner)).collect();
    let mut out = Vec::new();
    for a in 0..geos.len() {
        for b in a + 1..geos.len() {
            let (Some(ga), Some(ob)) = (geos[a], owners[b].as_ref()) else { continue };
            let mut edges: BTreeMap<(u32, u32), (u32, bool)> = BTreeMap::new();
            for (pa, pr) in ga.provs.iter().enumerate() {
                for c in &pr.cells {
                    let ci = *c as usize;
                    let mut seen: Vec<u32> = Vec::new();
                    if let Some(pb) = ob.get(c) {
                        let e = edges.entry((pa as u32, *pb)).or_insert((0, false));
                        e.0 += 1;
                        e.1 = true;
                        seen.push(*pb);
                    }
                    for j in s.nbr.get(ci).into_iter().flatten() {
                        if let Some(pb) = ob.get(j) {
                            if !seen.contains(pb) {
                                seen.push(*pb);
                                edges.entry((pa as u32, *pb)).or_insert((0, false)).0 += 1;
                            }
                        }
                    }
                }
            }
            out.extend(edges.into_iter().map(|((pa, pb), (cells, overlap))| Contact { a, b, prov_a: pa, prov_b: pb, cells, overlap }));
        }
    }
    out
}
