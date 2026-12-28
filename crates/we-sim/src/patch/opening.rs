//! Tile lookups, starting fauna and people, opening or resuming a patch, its random draws, focus position, state copy and fingerprint.

use super::*;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::animals::{animals, AnimalRow, SAPIENT};
use we_core::id::SiteId;

impl PatchGround {
    pub fn check(&self) -> SimResult<()> {
        if self.tiles.len() != GRID * GRID || self.biome.len() != GRID * GRID {
            return Err(bad("ground", "41 x 41 tiles and biomes"));
        }
        if !self.t_c.is_finite() {
            return Err(bad("ground.t_c", "finite"));
        }
        Ok(())
    }

    pub fn tile(&self, tx: usize, ty: usize) -> Tile {
        self.tiles[ty * GRID + tx]
    }

    pub fn set(&mut self, tx: usize, ty: usize, t: Tile) {
        if tx < GRID && ty < GRID {
            self.tiles[ty * GRID + tx] = t;
        }
    }

    pub(super) fn tile_at(&self, x: f64, y: f64) -> Option<Tile> {
        cell_of(x, y).map(|(tx, ty)| self.tile(tx, ty))
    }

    pub fn passable(&self, m: Medium, x: f64, y: f64) -> bool {
        self.tile_at(x, y).is_some_and(|t| m.passable(t))
    }

    pub(super) fn cells(&self, m: Medium) -> Vec<usize> {
        (0..GRID * GRID)
            .filter(|i| m.passable(self.tiles[*i]))
            .collect()
    }
}

pub(super) fn cell_of(x: f64, y: f64) -> Option<(usize, usize)> {
    if !((0.0..SIZE_M).contains(&x) && (0.0..SIZE_M).contains(&y)) {
        return None;
    }
    Some((
        ((x / CELL_M) as usize).min(GRID - 1),
        ((y / CELL_M) as usize).min(GRID - 1),
    ))
}

pub(super) fn centre(i: usize) -> (f64, f64) {
    (
        (i % GRID) as f64 * CELL_M + CELL_M / 2.0,
        (i / GRID) as f64 * CELL_M + CELL_M / 2.0,
    )
}

impl PatchSky for NoSky {
    fn sun_elev_deg(&self, _m: i64) -> Option<f64> {
        None
    }
    fn horizon_deg(&self) -> Option<f64> {
        None
    }
    fn lux(&self, _m: i64) -> Option<f64> {
        None
    }
}

/// Largest-remainder split of `total` over weights (ties of the fraction by the given order of
/// `weights`; callers pass them sorted by species id). s10 4.2.
pub fn split_largest_remainder(total: u64, weights: &[(String, u64)]) -> Vec<u64> {
    let sum: u128 = weights.iter().map(|w| u128::from(w.1)).sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut out: Vec<u64> = Vec::with_capacity(weights.len());
    let mut rem: Vec<(u128, &str, usize)> = Vec::new();
    for (i, (k, w)) in weights.iter().enumerate() {
        let num = u128::from(total) * u128::from(*w);
        out.push((num / sum) as u64);
        rem.push((num % sum, k.as_str(), i));
    }
    let mut left = total - out.iter().sum::<u64>();
    rem.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
    for (_, _, i) in rem {
        if left == 0 {
            break;
        }
        out[i] += 1;
        left -= 1;
    }
    out
}

pub(super) fn diet(eats: &[String]) -> Vec<DietItem> {
    eats.iter()
        .map(|e| {
            if e == SAPIENT {
                DietItem::Sapient
            } else {
                DietItem::Species(e.clone())
            }
        })
        .collect()
}

/// Where a kind lives in the patch, which has no air of its own: what flies is over the land.
fn medium_of(row: &AnimalRow) -> Medium {
    if row.medium == "water" {
        Medium::Water
    } else {
        Medium::Land
    }
}

/// Animals of a kind per km2 of its own medium where the land bears `rich` times the base; tame around people, and no
/// eaters of others in a town.
fn row_density(row: &AnimalRow, rich: f64, kind: SettlementKind) -> f64 {
    if !row.eats.is_empty() && matches!(kind, SettlementKind::Town | SettlementKind::BigCity) {
        return 0.0;
    }
    row.density_km2 * rich * kind.tameness()
}

/// \[NEW\] The animals of the open country (or of its waters) around a settlement of `people`, per km2 by name.
/// Empty where no life is known.
pub fn fauna_density(wild: &WildSite, people: u64, water: bool) -> BTreeMap<String, f64> {
    let Some(eco) = wild.eco else {
        return BTreeMap::new();
    };
    let (medium, rich) = if water {
        (Medium::Water, eco.rich_water)
    } else {
        (Medium::Land, eco.rich_land)
    };
    let kind = SettlementKind::of(people);
    animals()
        .iter()
        .filter(|(_, r)| medium_of(r) == medium)
        .map(|(name, r)| (name.clone(), row_density(r, rich, kind)))
        .collect()
}

/// \[NEW\] The life of the open country at a site, read from the planet. None = no planet model.
pub fn wild_site(st: &WorldState, or: &WorldOracles, site: SiteId) -> SimResult<Option<WildSite>> {
    let s = st.site(site)?;
    let Some(model) = or.model.as_ref() else {
        return Ok(None);
    };
    let planet = &model.planet;
    let r = planet
        .refine(
            s.lat,
            s.lon,
            we_planet::records::RefineLevel::Street,
            GRID as u32,
        )
        .map_err(|e| bad("ground.refine", e.to_string()))?;
    let mut counts: BTreeMap<PatchBiome, usize> = BTreeMap::new();
    for x in r.samples.iter().flatten().filter(|x| x.s.land) {
        *counts.entry(biome_of(x.s.biome)).or_default() += 1;
    }
    let most = counts.values().max().copied();
    let biome = counts
        .iter()
        .find(|(_, n)| Some(**n) == most)
        .map(|(b, _)| *b);
    // No known life, no animals: the rule of `population`.
    let eco = if s.population == 0 && model.biosphere.is_none() {
        None
    } else {
        let light = we_planet::surface::star_light_factor(planet.card().star.spectral_class);
        planet_land_means(planet).map(|(p, t)| PatchGround::eco_of(&r, p, t, light))
    };
    let kg = if eco.is_some() {
        let (n, t) = r
            .samples
            .iter()
            .flatten()
            .fold((0usize, 0.0), |(n, t), x| (n + 1, t + x.s.t_mean_c));
        animal_kg(st.seed, or.gravity_ms2(), t / n.max(1) as f64)
    } else {
        BTreeMap::new()
    };
    Ok(Some(WildSite { eco, biome, kg }))
}

/// Groups of a patch: minds split by largest remainder, fauna by density (s10 4.2).
pub fn population(req: &PatchRequest, ground: &PatchGround) -> Vec<Group> {
    let mut groups = Vec::new();
    let cells = |m: Medium| ground.cells(m).len();
    let rows: Vec<&RosterRow> = req.roster.iter().filter(|r| cells(r.medium) > 0).collect();
    let mut keyed: Vec<(String, u64, &RosterRow)> = rows
        .iter()
        .map(|r| (format!("sp{}", r.species.0), r.count, *r))
        .collect();
    // Ties of the fractional part by species id, numerically (s10 4.2).
    keyed.sort_by_key(|k| k.2.species.0);
    let weights: Vec<(String, u64)> = keyed.iter().map(|k| (k.0.clone(), k.1)).collect();
    let split = split_largest_remainder(req.people_here.min(MAX_PEOPLE), &weights);
    for ((name, _, r), n) in keyed.iter().zip(split) {
        if n > 0 {
            groups.push(Group {
                species: name.clone(),
                mind: true,
                medium: r.medium,
                count: n as u32,
                span_y: r.lifespan_y.unwrap_or(75.0),
                speed_m_min: r.speed_ms.map(|s| s * 60.0).unwrap_or(r.medium.speed()),
                kg: r.kg.unwrap_or(0.0),
                eats: Vec::new(),
            });
        }
    }
    // "Nothing is known about life here" without any roster people: no animals.
    if !req.roster.iter().any(|r| r.count > 0) {
        return groups;
    }
    let kind = SettlementKind::of(req.people_here);
    let mean_rich = ground.biome.iter().map(|b| b.richness()).sum::<f64>() / (GRID * GRID) as f64;
    let s = stream(req.seed, D_PATCH)
        .sub("fauna")
        .sub(req.place_key.as_str());
    let masses = animal_kg(req.seed, req.gravity_ms2, ground.t_c);
    let mut total = 0u32;
    for (name, row) in animals() {
        // No mass by the law: no such animal lives here.
        let Some(kg) = masses.get(name).copied() else {
            continue;
        };
        let medium = medium_of(row);
        let n_cells = cells(medium);
        let rich = match (req.eco, medium) {
            (Some(e), Medium::Water) => e.rich_water,
            (Some(e), _) => e.rich_land,
            (None, _) => mean_rich,
        };
        let e = row_density(row, rich, kind) * AREA_KM2 * n_cells as f64 / (GRID * GRID) as f64;
        if !(e > 0.0) {
            continue;
        }
        let mut count = e.floor().min(f64::from(MAX_FAUNA)) as u32
            + u32::from(s.unit(name.as_str()) < e - e.floor());
        count = count.min(MAX_FAUNA - total);
        total += count;
        if count > 0 {
            groups.push(Group {
                species: name.clone(),
                mind: false,
                medium,
                count,
                span_y: row.lifespan_y,
                speed_m_min: row.speed_m_min,
                kg,
                eats: diet(&row.eats),
            });
        }
    }
    groups
}

/// Largest 4-connected passable region for a medium.
pub(super) fn largest_region(g: &PatchGround, m: Medium) -> Vec<usize> {
    let mut seen = vec![false; GRID * GRID];
    let mut best: Vec<usize> = Vec::new();
    for start in 0..GRID * GRID {
        if seen[start] || !m.passable(g.tiles[start]) {
            continue;
        }
        let mut region = Vec::new();
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        while let Some(i) = q.pop_front() {
            region.push(i);
            for n in neighbours(i) {
                if !seen[n] && m.passable(g.tiles[n]) {
                    seen[n] = true;
                    q.push_back(n);
                }
            }
        }
        if region.len() > best.len() {
            best = region;
        }
    }
    best.sort_unstable();
    best
}

pub(super) fn neighbours(i: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % GRID, i / GRID);
    let mut v = [usize::MAX; 4];
    if x > 0 {
        v[0] = i - 1;
    }
    if x + 1 < GRID {
        v[1] = i + 1;
    }
    if y > 0 {
        v[2] = i - GRID;
    }
    if y + 1 < GRID {
        v[3] = i + GRID;
    }
    v.into_iter().filter(|n| *n != usize::MAX)
}

pub(super) fn grid_d2(a: usize, b: usize) -> usize {
    let (dx, dy) = ((a % GRID).abs_diff(b % GRID), (a / GRID).abs_diff(b / GRID));
    dx * dx + dy * dy
}

impl PatchRun {
    /// Opens a patch (s10 6.2 `open`). With `saved`, resumes it exactly; a snapshot of another format or place is an error.
    pub fn open(
        req: &PatchRequest,
        ground: PatchGround,
        saved: Option<PatchRun>,
    ) -> SimResult<PatchRun> {
        if let Some(s) = saved {
            if s.format != PATCH_FORMAT || s.key != req.place_key {
                return Err(SimError::Snapshot(
                    "patch snapshot of another format or place".to_string(),
                ));
            }
            s.ground.check()?;
            return Ok(s);
        }
        ground.check()?;
        if !req.body.age_years.is_finite() || req.body.age_years < 0.0 {
            return Err(bad("body.age_years", "finite and non-negative"));
        }
        if !(req.gravity_ms2.is_finite() && req.gravity_ms2 > 0.0) {
            return Err(bad("gravity_ms2", "finite and above 0"));
        }
        // Mass of a person: that of his body, else of the roster row of his species, else 0 = not known.
        let person_kg = |own: Option<f64>, species: SpeciesId| {
            own.or_else(|| {
                req.roster
                    .iter()
                    .find(|r| r.species == species)
                    .and_then(|r| r.kg)
            })
            .filter(|kg| kg.is_finite() && *kg > 0.0)
            .unwrap_or(0.0)
        };
        let s = stream(req.seed, D_PATCH)
            .sub("scene")
            .sub(req.place_key.as_str())
            .sub(req.minute);
        // One raw 64-bit draw (we-core `Stream::u64`; requests/we-sim.md 16).
        let rng0 = s.u64("rng");
        let groups = population(req, &ground);
        let mut run = PatchRun {
            format: PATCH_FORMAT,
            key: req.place_key.clone(),
            seed: req.seed,
            ground,
            origin: req.minute,
            minute: 0,
            next_id: 1,
            rng: rng0,
            creatures: Vec::new(),
            noted: BTreeMap::new(),
            fatal: None,
            target: None,
            way: Vec::new(),
            groups: groups.clone(),
            people_here: req.people_here,
            lit_streets: req.lit_streets,
            body: req.body.clone(),
            dead: Vec::new(),
        };
        for g in &groups {
            for _ in 0..g.count {
                run.spawn(g);
            }
        }
        for c in &req.contacts {
            let medium = [c.medium, Medium::Land, Medium::Water]
                .into_iter()
                .find(|m| !run.ground.cells(*m).is_empty())
                .unwrap_or(c.medium);
            let cells = run.ground.cells(medium);
            let (x, y) = if cells.is_empty() {
                (SIZE_M / 2.0, SIZE_M / 2.0)
            } else {
                run.random_spot(&cells)
            };
            let dies = (((c.span_years - c.age_years) * MIN_PER_YEAR).ceil() as i64).max(1);
            let id = run.take_id();
            let heading = run.r() * TAU;
            run.creatures.push(PatchCreature {
                id,
                species: format!("sp{}", c.species.0),
                mind: true,
                medium,
                age_y: c.age_years,
                dies_at: Some(dies),
                speed_m_min: medium.speed(),
                x,
                y,
                heading_rad: heading,
                alive: true,
                kg: person_kg(c.kg, c.species),
                gut_kcal: 0.0,
                eats: Vec::new(),
                known_as: Some(c.person),
                is_focus: false,
                size_m: None,
            });
        }
        // Focus body.
        let m = req.body.medium;
        let region = largest_region(&run.ground, m);
        let spot_cell = req
            .spot
            .and_then(|(x, y)| cell_of(x, y))
            .map(|(tx, ty)| ty * GRID + tx);
        let (x, y) = match (req.spot, spot_cell) {
            (Some(p), Some(i)) if region.binary_search(&i).is_ok() => p,
            _ => {
                let want = spot_cell.unwrap_or((GRID / 2) * GRID + GRID / 2);
                region
                    .iter()
                    .min_by_key(|i| (grid_d2(**i, want), **i))
                    .map(|i| centre(*i))
                    .unwrap_or((SIZE_M / 2.0, SIZE_M / 2.0))
            }
        };
        let speed = req
            .body
            .speed_ms
            .map(|s| s * 60.0)
            .unwrap_or(m.speed() * if req.body.phase == 0 { 0.5 } else { 1.0 });
        let id = run.take_id();
        run.creatures.push(PatchCreature {
            id,
            species: format!("sp{}", req.body.species.0),
            mind: true,
            medium: m,
            age_y: req.body.age_years,
            dies_at: None,
            speed_m_min: speed,
            x,
            y,
            heading_rad: 0.0,
            alive: true,
            kg: person_kg(req.body.kg, req.body.species),
            gut_kcal: 0.0,
            eats: Vec::new(),
            known_as: req.body.person,
            is_focus: true,
            size_m: None,
        });
        Ok(run)
    }

    /// SplitMix64 on the stored state (s10 4.3), a unit in [0, 1).
    pub(super) fn r(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 11) as f64 / 9_007_199_254_740_992.0
    }

    pub(super) fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(super) fn random_spot(&mut self, cells: &[usize]) -> (f64, f64) {
        let i = cells[((self.r() * cells.len() as f64) as usize).min(cells.len() - 1)];
        let (ox, oy) = (self.r(), self.r());
        (
            (i % GRID) as f64 * CELL_M + ox * CELL_M,
            (i / GRID) as f64 * CELL_M + oy * CELL_M,
        )
    }

    pub(super) fn spawn(&mut self, g: &Group) {
        let cells = self.ground.cells(g.medium);
        if cells.is_empty() {
            return;
        }
        let span = g.span_y * (0.7 + 0.6 * self.r());
        let age = self.r() * span * 0.8;
        let (x, y) = self.random_spot(&cells);
        let dies = self.minute + (((span - age) * MIN_PER_YEAR).floor() as i64).max(1);
        let heading = self.r() * TAU;
        let id = self.take_id();
        self.creatures.push(PatchCreature {
            id,
            species: g.species.clone(),
            mind: g.mind,
            medium: g.medium,
            age_y: age,
            dies_at: Some(dies),
            speed_m_min: g.speed_m_min,
            x,
            y,
            heading_rad: heading,
            alive: true,
            kg: g.kg,
            gut_kcal: 0.0,
            eats: g.eats.clone(),
            known_as: None,
            is_focus: false,
            size_m: None,
        });
    }

    pub(super) fn focus_index(&self) -> Option<usize> {
        self.creatures.iter().position(|c| c.is_focus)
    }

    /// Position of the focus body, metres (engine-side only; never part of the slice).
    pub fn focus_xy(&self) -> Option<(f64, f64)> {
        self.focus_index()
            .map(|i| (self.creatures[i].x, self.creatures[i].y))
    }

    /// Plain-data snapshot.
    pub fn dump(&self) -> PatchRun {
        self.clone()
    }

    /// BLAKE2b-128 of the canonical snapshot (s10 4.8).
    pub fn fingerprint(&self) -> SimResult<Hash128> {
        Ok(canon::hash128(
            &canon::to_canon_bytes(self).map_err(|e| SimError::Snapshot(e.to_string()))?,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_biome_is_named_as_it_is_saved() {
        for b in [
            PatchBiome::Ocean,
            PatchBiome::SeaIce,
            PatchBiome::Lake,
            PatchBiome::IceSheet,
            PatchBiome::Tundra,
            PatchBiome::Taiga,
            PatchBiome::TemperateForest,
            PatchBiome::TemperateRainforest,
            PatchBiome::Grassland,
            PatchBiome::Shrubland,
            PatchBiome::Desert,
            PatchBiome::Savanna,
            PatchBiome::TropicalSeasonalForest,
            PatchBiome::TropicalRainforest,
            PatchBiome::Alpine,
            PatchBiome::Wetland,
            PatchBiome::Barren,
        ] {
            assert_eq!(
                serde_json::to_value(b).expect("json"),
                serde_json::json!(b.key())
            );
        }
    }

    #[test]
    fn the_country_has_the_animals_of_its_richness_and_a_town_no_hunters() {
        let wild = WildSite {
            eco: Some(Eco {
                rich_land: 0.5,
                rich_water: 2.0,
            }),
            biome: Some(PatchBiome::Grassland),
        };
        let land = fauna_density(&wild, 0, false);
        assert_eq!(
            (land["rodent"], land["ungulate"], land["predator"]),
            (150.0, 3.0, 0.3)
        );
        assert!(!land.contains_key("fish"));
        let water = fauna_density(&wild, 0, true);
        assert_eq!((water.len(), water["fish"]), (2, 800.0));
        let town = fauna_density(&wild, 5000, false);
        assert_eq!((town["rodent"], town["predator"]), (37.5, 0.0));
        assert!(
            fauna_density(&WildSite { eco: None, ..wild }, 0, false).is_empty(),
            "no life is known"
        );
    }
}
