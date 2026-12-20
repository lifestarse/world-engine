//! \[NEW\] s04 8.9 multi-species coexistence: one PolityGeo per sapient species on the shared cell grid,
//! each with its own part A history, and contact edges where the species' provinces touch (same cell or
//! neighbouring cells). Pure function of the geos and the surface; deterministic order everywhere.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpeciesId;

use crate::geo::PolityGeo;
use crate::surface::Surface;

/// A contact edge between a province of one species and a province of another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    /// Indices into Coexistence.species, a < b.
    pub a: usize,
    pub b: usize,
    pub prov_a: u32,
    pub prov_b: u32,
    /// Cells of province a that touch province b (shared or adjacent).
    pub cells: u32,
    /// Both provinces lie in the same cells somewhere (e.g. land dwellers over a lake people).
    pub overlap: bool,
}

/// One species' own polity layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeciesPolity {
    pub species_id: SpeciesId,
    pub tier: TechTier,
    pub provinces: u32,
    pub sites: u32,
    /// Living states of its history at the year (0 without a history: no sites).
    pub states: u32,
    /// People of its history at the year.
    pub people: f64,
    /// History fingerprint (hex), empty without a history.
    pub history: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coexistence {
    pub year: i64,
    /// Lead order (share-descending, then id).
    pub species: Vec<SpeciesPolity>,
    /// Sorted by (a, b, prov_a, prov_b).
    pub contacts: Vec<Contact>,
}

impl Coexistence {
    /// Contact edges of one species pair.
    pub fn between(&self, a: usize, b: usize) -> impl Iterator<Item = &Contact> + '_ {
        let (a, b) = (a.min(b), a.max(b));
        self.contacts.iter().filter(move |c| c.a == a && c.b == b)
    }

    /// \[NEW\] contact pressure of a species pair: touching cells over the smaller species' cell count,
    /// in [0, 1]. A consumer (diplomacy, war between species, trade) can scale its rates by it.
    pub fn pressure(&self, a: usize, b: usize, cells: &[u32]) -> f64 {
        let touch: u32 = self.between(a, b).map(|c| c.cells).sum();
        let small = cells.get(a).copied().unwrap_or(0).min(cells.get(b).copied().unwrap_or(0)).max(1);
        (f64::from(touch) / f64::from(small)).clamp(0.0, 1.0)
    }
}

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
