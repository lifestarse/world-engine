//! Wildland fire on cells (s09 2.8, 3.17 step_fire; `fire.py`): Rothermel spread between linked cells, burn-out,
//! rain, sources, extinguishing, heat and light at a point, smoke plumes.

use super::fuel::{ignition_probability, ros_m_s, wood_ncv_dry_j_kg, Fuel, IgnitionTool, RAIN_FINE_MOISTURE};
use super::radiant::source_effect;
use super::smoke::Plume;
use super::sources::FireSource;
use super::{FireCellId, FireEvent, FireEventKind, FireTarget, SourceId, DOMAIN_IGNITE};
use crate::consts::{Tile, CELL_M, GRID};
use crate::error::{nonneg, positive, EnvResult, EnvironError};
use crate::water::pk;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::env::{HeatSource, PlacePhysics};
use we_core::math;
use we_core::rng::{F64Bits, Stream};
use we_planet::Biome;

/// Burn state of a cell, monotone Unburnt -> Burning -> Burnt (s09 I9). A burning cell put out (rain above its
/// moisture of extinction, extinguish) becomes Burnt: its fine fuel is charred and it cannot rekindle. The Python
/// returned it to Unburnt, which broke I9; the Rust engine follows the invariant.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellFireState {
    Unburnt,
    Burning,
    Burnt,
}

/// One fuel cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireCell {
    /// None: nothing to burn (water, street, bare rock).
    pub fuel: Option<Fuel>,
    pub moisture_pct: f64,
    pub area_m2: f64,
    /// Under a closed canopy (WAF 0.15).
    pub sheltered: bool,
    /// Dry fuel load, kg/m2; None = the fuel model's load.
    pub load_kg_m2: Option<f64>,
    pub state: CellFireState,
    pub burn_s: f64,
    /// Spread progress 0..1 toward each neighbour.
    pub progress: BTreeMap<FireCellId, f64>,
    /// \[NEW\] Centre of the cell, m (for heat, light and smoke at a point).
    pub xy: Option<(f64, f64)>,
}

impl FireCell {
    pub fn new(fuel: Option<Fuel>, moisture_pct: f64, area_m2: f64) -> FireCell {
        FireCell { fuel, moisture_pct, area_m2, sheltered: false, load_kg_m2: None, state: CellFireState::Unburnt, burn_s: 0.0, progress: BTreeMap::new(), xy: None }
    }
    pub fn load(&self) -> f64 {
        self.load_kg_m2.or(self.fuel.map(Fuel::load_kg_m2)).unwrap_or(0.0)
    }
}

/// A directed link between cells (inserted as a symmetric pair).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireLink {
    pub to: FireCellId,
    /// Compass bearing from the cell to the neighbour.
    pub bearing_deg: f64,
    pub dist_m: f64,
}

/// Weather of a fire step.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireEnv {
    pub wind_ms: f64,
    /// Where the wind blows FROM.
    pub wind_from_deg: f64,
    /// Rain rate, mm/h.
    pub rain_mm_h: f64,
    pub air_c: f64,
}

impl FireEnv {
    pub fn calm(air_c: f64) -> FireEnv {
        FireEnv { wind_ms: 0.0, wind_from_deg: 0.0, rain_mm_h: 0.0, air_c }
    }
}

/// Wildland fire state.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WildFire {
    pub t_s: f64,
    pub cells: BTreeMap<FireCellId, FireCell>,
    pub links: BTreeMap<FireCellId, Vec<FireLink>>,
    pub sources: BTreeMap<SourceId, FireSource>,
    pub next_source: u32,
}

fn ev(t_s: f64, kind: FireEventKind, target: FireTarget) -> FireEvent {
    FireEvent { t_s, kind, target, from: None }
}

impl WildFire {
    pub fn new() -> WildFire {
        WildFire::default()
    }

    pub fn add_cell(&mut self, id: FireCellId, cell: FireCell) -> EnvResult<()> {
        positive(cell.area_m2, "cell.area_m2")?;
        nonneg(cell.moisture_pct, "cell.moisture_pct")?;
        if self.cells.contains_key(&id) {
            return Err(EnvironError::Refused { what: "add_cell", why: "duplicate cell" });
        }
        self.cells.insert(id, cell);
        Ok(())
    }

    /// Link two cells both ways (bearing a -> b; the reverse gets bearing + 180).
    pub fn link(&mut self, a: FireCellId, b: FireCellId, bearing_deg: f64, dist_m: f64) -> EnvResult<()> {
        if a == b {
            return Err(EnvironError::Refused { what: "link", why: "a cell cannot link to itself" });
        }
        positive(dist_m, "link.dist_m")?;
        for c in [a, b] {
            if !self.cells.contains_key(&c) {
                return Err(EnvironError::Unknown { what: "fire cell", id: c.0.to_string() });
            }
        }
        let mut put = |from: FireCellId, to: FireCellId, bearing: f64| {
            let v = self.links.entry(from).or_default();
            v.retain(|l| l.to != to);
            v.push(FireLink { to, bearing_deg: math::wrap_deg(bearing), dist_m });
            v.sort_by_key(|l| l.to);
        };
        put(a, b, bearing_deg);
        put(b, a, bearing_deg + 180.0);
        Ok(())
    }

    pub fn add_source(&mut self, src: FireSource) -> SourceId {
        let id = SourceId(self.next_source);
        self.next_source += 1;
        self.sources.insert(id, src);
        id
    }

    /// Light a source (no roll: a source is lit from a flame).
    pub fn light_source(&mut self, id: SourceId) -> EnvResult<FireEvent> {
        let s = self.sources.get_mut(&id).ok_or(EnvironError::Unknown { what: "fire source", id: id.0.to_string() })?;
        s.lit = s.can_burn() && s.fuel_kg > 0.0;
        Ok(ev(self.t_s, if s.lit { FireEventKind::Ignited } else { FireEventKind::KindleFailed }, FireTarget::Source(id)))
    }

    /// Try to ignite a cell: P = ignition_probability(air, moisture, tool); roll d10000 keyed by (cell, time),
    /// lit iff roll <= round(P 10000).
    pub fn ignite(&mut self, id: FireCellId, tool: IgnitionTool, env: &FireEnv, rng: Stream) -> EnvResult<FireEvent> {
        let t = self.t_s;
        let c = self.cells.get_mut(&id).ok_or(EnvironError::Unknown { what: "fire cell", id: id.0.to_string() })?;
        let Some(fuel) = c.fuel else {
            return Ok(ev(t, FireEventKind::KindleFailed, FireTarget::Cell(id)));
        };
        if c.state != CellFireState::Unburnt {
            return Ok(ev(t, FireEventKind::KindleFailed, FireTarget::Cell(id)));
        }
        let p = ignition_probability(env.air_c, c.moisture_pct, tool, fuel);
        let roll = rng.domain(DOMAIN_IGNITE).die((id, F64Bits(t)), 10_000);
        if f64::from(roll) <= math::round_half_even(p * 10_000.0) && p > 0.0 {
            c.state = CellFireState::Burning;
            c.burn_s = 0.0;
            Ok(ev(t, FireEventKind::Ignited, FireTarget::Cell(id)))
        } else {
            Ok(ev(t, FireEventKind::KindleFailed, FireTarget::Cell(id)))
        }
    }

    /// Set a cell burning without a roll (a fire arriving from outside the patch).
    pub fn set_burning(&mut self, id: FireCellId) -> EnvResult<()> {
        let c = self.cells.get_mut(&id).ok_or(EnvironError::Unknown { what: "fire cell", id: id.0.to_string() })?;
        if c.state == CellFireState::Unburnt && c.fuel.is_some() {
            c.state = CellFireState::Burning;
            c.burn_s = 0.0;
        }
        Ok(())
    }

    /// Burning time of a cell, s: sqrt(area)/ROS(along 1) + residence.
    pub fn cell_duration_s(c: &FireCell, wind_ms: f64) -> f64 {
        let Some(f) = c.fuel else { return 0.0 };
        let r = ros_m_s(f, c.moisture_pct, wind_ms, 1.0, c.sheltered);
        let cross = if r > 0.0 { math::sqrt(c.area_m2) / r } else { 0.0 };
        cross + f.residence_s()
    }

    /// Power of a burning cell, W: load area NCV_dry(M) / max(duration, 1 s).
    pub fn cell_power_w(c: &FireCell, wind_ms: f64) -> f64 {
        c.load() * c.area_m2 * wood_ncv_dry_j_kg(c.moisture_pct) / WildFire::cell_duration_s(c, wind_ms).max(1.0)
    }

    /// Advance the fire by dt seconds.
    pub fn step(&mut self, dt_s: f64, env: &FireEnv) -> EnvResult<Vec<FireEvent>> {
        positive(dt_s, "dt_s")?;
        let mut events = Vec::new();
        let wind = env.wind_ms.max(0.0);
        let to_deg = math::wrap_deg(env.wind_from_deg + 180.0);
        let rain = env.rain_mm_h.max(0.0) * dt_s / 3600.0;
        let t_end = self.t_s + dt_s;
        if rain > 0.0 {
            for (id, c) in self.cells.iter_mut() {
                let Some(f) = c.fuel else { continue };
                if c.state == CellFireState::Burnt {
                    continue;
                }
                c.moisture_pct = c.moisture_pct.max(RAIN_FINE_MOISTURE);
                if c.state == CellFireState::Burning && c.moisture_pct >= f.mx_pct() {
                    c.state = CellFireState::Burnt;
                    c.progress.clear();
                    events.push(ev(t_end, FireEventKind::OutRain, FireTarget::Cell(*id)));
                }
            }
        }
        let snapshot: BTreeMap<FireCellId, (Option<Fuel>, f64, bool, CellFireState)> =
            self.cells.iter().map(|(k, c)| (*k, (c.fuel, c.moisture_pct, c.sheltered, c.state))).collect();
        let mut newly = Vec::new();
        for (id, c) in self.cells.iter_mut() {
            if c.state != CellFireState::Burning {
                continue;
            }
            c.burn_s += dt_s;
            for l in self.links.get(id).map(Vec::as_slice).unwrap_or(&[]) {
                let Some(&(Some(nf), nm, nsh, nst)) = snapshot.get(&l.to) else { continue };
                if nst != CellFireState::Unburnt {
                    continue;
                }
                let along = math::cos(math::to_rad(l.bearing_deg - to_deg));
                let r = ros_m_s(nf, nm, wind, along, nsh);
                if r <= 0.0 {
                    continue;
                }
                let p = c.progress.entry(l.to).or_insert(0.0);
                *p = (*p + r * dt_s / l.dist_m).min(1.0);
                if *p >= 1.0 {
                    newly.push(l.to);
                }
            }
            if c.burn_s >= WildFire::cell_duration_s(c, wind) {
                c.state = CellFireState::Burnt;
                events.push(ev(t_end, FireEventKind::BurntOut, FireTarget::Cell(*id)));
            }
        }
        newly.sort();
        newly.dedup();
        for nid in newly {
            if let Some(n) = self.cells.get_mut(&nid) {
                if n.state == CellFireState::Unburnt {
                    n.state = CellFireState::Burning;
                    n.burn_s = 0.0;
                    events.push(ev(t_end, FireEventKind::Spread, FireTarget::Cell(nid)));
                }
            }
        }
        for (id, s) in self.sources.iter_mut() {
            if !s.lit {
                continue;
            }
            if !s.can_burn() {
                s.lit = false;
                events.push(ev(t_end, FireEventKind::SourceOut, FireTarget::Source(*id)));
                continue;
            }
            let burn = s.burn_kg_h().unwrap_or(0.0);
            s.fuel_kg = (s.fuel_kg - burn * dt_s / 3600.0).max(0.0);
            if s.fuel_kg <= 0.0 {
                s.lit = false;
                events.push(ev(t_end, FireEventKind::SourceOut, FireTarget::Source(*id)));
            }
        }
        self.t_s = t_end;
        Ok(events)
    }

    /// Put out a cell or a source (douse, stamp, cover).
    pub fn extinguish(&mut self, target: FireTarget) -> EnvResult<FireEvent> {
        match target {
            FireTarget::Source(id) => {
                let s = self.sources.get_mut(&id).ok_or(EnvironError::Unknown { what: "fire source", id: id.0.to_string() })?;
                s.lit = false;
            }
            FireTarget::Cell(id) => {
                let c = self.cells.get_mut(&id).ok_or(EnvironError::Unknown { what: "fire cell", id: id.0.to_string() })?;
                if c.state == CellFireState::Burning {
                    c.state = CellFireState::Burnt;
                    c.progress.clear();
                }
            }
            FireTarget::Room(_) => return Err(EnvironError::Refused { what: "extinguish", why: "rooms belong to a building fire" }),
        }
        Ok(ev(self.t_s, FireEventKind::Extinguished, target))
    }

    /// Burning cells, in id order.
    pub fn burning(&self) -> Vec<FireCellId> {
        self.cells.iter().filter(|(_, c)| c.state == CellFireState::Burning).map(|(k, _)| *k).collect()
    }

    /// Heat sources a body at xy sees: burning cells (distance to the centre, at least half the cell side) and
    /// lit placed sources, in id order.
    pub fn effects_at(&self, xy: (f64, f64), wind_ms: f64, bsa_m2: f64) -> EnvResult<Vec<HeatSource>> {
        let mut out = Vec::new();
        for c in self.cells.values() {
            if c.state != CellFireState::Burning {
                continue;
            }
            let Some(p) = c.xy else { continue };
            let d = math::hypot(p.0 - xy.0, p.1 - xy.1).max(math::sqrt(c.area_m2) / 2.0);
            out.push(source_effect(pk("wildfire"), WildFire::cell_power_w(c, wind_ms), d, bsa_m2)?);
        }
        for s in self.sources.values() {
            if !s.lit {
                continue;
            }
            let Some(p) = s.xy else { continue };
            let d = math::hypot(p.0 - xy.0, p.1 - xy.1);
            out.push(source_effect(pk(s.kind.key()), s.power_w()?, d, bsa_m2)?);
        }
        Ok(out)
    }

    /// Smoke plumes of burning cells and lit sources with positions; the flames stand in the place's air.
    pub fn plumes(&self, wind_ms: f64, air: &PlacePhysics, air_c: f64) -> Vec<Plume> {
        let mut out = Vec::new();
        for c in self.cells.values() {
            if let (CellFireState::Burning, Some(p)) = (c.state, c.xy) {
                let burn = c.load() * c.area_m2 / WildFire::cell_duration_s(c, wind_ms).max(1.0);
                out.push(Plume::of_burn(p, burn, math::sqrt(c.area_m2) / 2.0));
            }
        }
        for s in self.sources.values() {
            if let (true, Some(p)) = (s.lit, s.xy) {
                out.push(Plume::of_burn(p, s.burn_kg_h().unwrap_or(0.0) / 3600.0, s.flame_m(air, air_c)));
            }
        }
        out
    }

    /// \[NEW\] Fire cells of a 41 x 41 tile grid (s09 8): open and yard tiles burn as grass, or as timber under
    /// forest biomes (sheltered) and litter in taiga; brush in shrubland and savanna; streets, houses and water
    /// carry no wildland fuel. Cell id = y * 41 + x; eight-neighbour links; centres at (x + 0.5, y + 0.5) CELL_M.
    pub fn from_grid(tiles: &[Vec<Tile>], biomes: &[Vec<Biome>], moisture_pct: f64) -> EnvResult<WildFire> {
        let mut f = WildFire::new();
        let n = tiles.len().min(GRID);
        for (y, row) in tiles.iter().enumerate().take(n) {
            for (x, t) in row.iter().enumerate().take(GRID) {
                let biome = biomes.get(y).and_then(|r| r.get(x)).copied();
                let (fuel, sheltered) = match t {
                    Tile::Open | Tile::Yard => match biome {
                        Some(Biome::Taiga) => (Some(Fuel::Litter), true),
                        Some(Biome::TemperateForest | Biome::TemperateRainforest | Biome::TropicalSeasonalForest | Biome::TropicalRainforest) => (Some(Fuel::Timber), true),
                        Some(Biome::Shrubland | Biome::Savanna) => (Some(Fuel::Brush), false),
                        Some(Biome::Desert | Biome::Barren | Biome::IceSheet | Biome::SeaIce | Biome::Ocean | Biome::Lake) => (None, false),
                        _ => (Some(Fuel::Grass), false),
                    },
                    _ => (None, false),
                };
                let mut c = FireCell::new(fuel, moisture_pct, CELL_M * CELL_M);
                c.sheltered = sheltered;
                c.xy = Some(((x as f64 + 0.5) * CELL_M, (y as f64 + 0.5) * CELL_M));
                f.add_cell(FireCellId((y * GRID + x) as u32), c)?;
            }
        }
        let ids: Vec<(FireCellId, usize, usize)> = f.cells.keys().map(|k| (*k, k.0 as usize % GRID, k.0 as usize / GRID)).collect();
        for (id, x, y) in ids {
            for (dx, dy) in [(1i64, 0i64), (0, 1), (1, 1), (-1, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx as usize >= GRID {
                    continue;
                }
                let nid = FireCellId((ny as usize * GRID + nx as usize) as u32);
                if f.cells.contains_key(&nid) {
                    let bearing = we_core::units::Compass::from_vector(dx as f64, dy as f64).map_or(0.0, |c| c.deg());
                    f.link(id, nid, bearing, CELL_M * math::hypot(dx as f64, dy as f64))?;
                }
            }
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    fn strip(n: u32, fuel: Fuel) -> WildFire {
        let mut f = WildFire::new();
        for i in 0..n {
            let mut c = FireCell::new(Some(fuel), 6.0, 100.0);
            c.xy = Some((f64::from(i) * 10.0 + 5.0, 5.0));
            f.add_cell(FireCellId(i), c).unwrap();
        }
        for i in 0..n - 1 {
            f.link(FireCellId(i), FireCellId(i + 1), 90.0, 10.0).unwrap();
        }
        f
    }

    #[test]
    fn spreads_downwind_and_burns_out() {
        let mut f = strip(6, Fuel::Grass);
        f.set_burning(FireCellId(0)).unwrap();
        let env = FireEnv { wind_ms: 5.0, wind_from_deg: 270.0, rain_mm_h: 0.0, air_c: 20.0 };
        let mut spread = 0;
        let mut states: BTreeMap<FireCellId, CellFireState> = f.cells.iter().map(|(k, c)| (*k, c.state)).collect();
        for _ in 0..200 {
            for e in f.step(3.0, &env).unwrap() {
                if e.kind == FireEventKind::Spread {
                    spread += 1;
                }
            }
            for (k, c) in &f.cells {
                let before = states[k];
                assert!(!(before == CellFireState::Burnt && c.state != CellFireState::Burnt), "burnt is final");
                assert!(c.progress.values().all(|p| (0.0..=1.0).contains(p)));
                states.insert(*k, c.state);
            }
        }
        assert_eq!(spread, 5, "fire ran the whole strip downwind");
        assert!(f.cells.values().all(|c| c.state == CellFireState::Burnt));
    }

    #[test]
    fn rain_puts_out() {
        let mut f = strip(2, Fuel::Grass);
        f.set_burning(FireCellId(0)).unwrap();
        let ev = f.step(1.0, &FireEnv { rain_mm_h: 5.0, ..FireEnv::calm(10.0) }).unwrap();
        assert!(ev.iter().any(|e| e.kind == FireEventKind::OutRain));
        assert!(f.burning().is_empty());
        // I9: the put-out cell is Burnt and cannot be lit again; the wet neighbour stays Unburnt
        assert_eq!(f.cells[&FireCellId(0)].state, CellFireState::Burnt);
        assert_eq!(f.cells[&FireCellId(1)].state, CellFireState::Unburnt);
        f.set_burning(FireCellId(0)).unwrap();
        assert!(f.burning().is_empty());
        let mut g = strip(2, Fuel::Grass);
        g.set_burning(FireCellId(1)).unwrap();
        g.extinguish(FireTarget::Cell(FireCellId(1))).unwrap();
        assert_eq!(g.cells[&FireCellId(1)].state, CellFireState::Burnt);
    }

    #[test]
    fn ignite_is_deterministic() {
        let rng = Stream::root(WorldSeed(7));
        let env = FireEnv::calm(25.0);
        let mut a = strip(3, Fuel::Grass);
        let mut b = strip(3, Fuel::Grass);
        for i in 0..3 {
            let ea = a.ignite(FireCellId(i), IgnitionTool::Spark, &env, rng).unwrap();
            let eb = b.ignite(FireCellId(i), IgnitionTool::Spark, &env, rng).unwrap();
            assert_eq!(ea, eb);
        }
        let mut c = strip(1, Fuel::Grass);
        assert_eq!(c.ignite(FireCellId(0), IgnitionTool::Flame, &env, rng).unwrap().kind, FireEventKind::Ignited);
        assert!(c.ignite(FireCellId(9), IgnitionTool::Flame, &env, rng).is_err());
        assert!(c.link(FireCellId(0), FireCellId(0), 0.0, 1.0).is_err());
    }

    #[test]
    fn sources_and_effects() {
        let mut f = WildFire::new();
        let mut s = FireSource::new(super::super::sources::SourceKind::Candle, 0.0063);
        s.xy = Some((0.0, 0.0));
        let id = f.add_source(s);
        f.light_source(id).unwrap();
        let fx = f.effects_at((1.0, 0.0), 0.0, 1.8).unwrap();
        assert_eq!(fx.len(), 1);
        assert!((fx[0].lux - 1.0).abs() < 1e-6);
        let ev = f.step(3600.0, &FireEnv::calm(20.0)).unwrap();
        assert!(ev.iter().any(|e| e.kind == FireEventKind::SourceOut), "candle of one hour burns out");
        let air = PlacePhysics { gravity_ms2: we_core::units::G0, pressure_bar: 1.01325, o2_bar: 0.2123, r_dry: 287.05, cp_j_kg_k: 1005.0 };
        assert!(f.plumes(0.0, &air, 20.0).is_empty());
    }

    #[test]
    fn grid_cells() {
        let tiles = vec![vec![Tile::Open; GRID]; GRID];
        let biomes = vec![vec![Biome::Grassland; GRID]; GRID];
        let f = WildFire::from_grid(&tiles, &biomes, 8.0).unwrap();
        assert_eq!(f.cells.len(), GRID * GRID);
        assert_eq!(f.links[&FireCellId(0)].len(), 3);
        assert_eq!(f.links[&FireCellId(42)].len(), 8);
    }
}
