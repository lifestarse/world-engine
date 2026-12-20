//! The planet as the society reads it: plain per-cell arrays. Built from a full 'we_planet::Planet'
//! (rich: resources, rivers, plate boundaries) or from the 'PlanetHandle' port alone (poor: the port has
//! no resource, river or lake columns, so those are estimated - see requests/we-society.md).

use we_contracts::ports::PlanetHandle;
use we_contracts::world::PlanetConditions;
use we_core::canon::Hash128;
use we_core::id::CellId;
use we_core::math;
use we_planet::{Biome, Gas, Planet, Resource};

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub fingerprint: Hash128,
    /// True when built from the full planet.
    pub rich: bool,
    pub n: usize,
    pub radius_km: f64,
    pub area_km2: f64,
    pub xyz: Vec<[f64; 3]>,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    pub frac: Vec<f64>,
    pub nbr: Vec<Vec<u32>>,
    pub sea: Vec<bool>,
    pub lake: Vec<bool>,
    pub ice: Vec<bool>,
    pub river: Vec<bool>,
    pub elev_m: Vec<f64>,
    pub t_mean_c: Vec<f64>,
    pub precip_mm: Vec<f64>,
    pub flow_km3y: Vec<f64>,
    /// Downstream cell or -1.
    pub next: Vec<i32>,
    /// Plate boundary kind 0..6 (we-planet Boundary).
    pub boundary: Vec<u8>,
    pub volcano: Vec<f64>,
    pub fertile: Vec<f64>,
    pub fresh: Vec<f64>,
    pub iron: Vec<f64>,
    pub copper: Vec<f64>,
    pub tin: Vec<f64>,
    pub salt: Vec<f64>,
    pub coal: Vec<f64>,
    /// Travel roughness of the biome (B.2 step 3).
    pub rough: Vec<f64>,
    /// Connected component among non-sea cells (-1 on sea).
    pub land_id: Vec<i32>,
    /// Connected component among sea cells (-1 on land).
    pub sea_id: Vec<i32>,
    pub o2_bar: f64,
    pub pressure_bar: f64,
    /// Water is liquid or frozen.
    pub wet: bool,
    pub life: bool,
    pub land_plants: bool,
}

fn rough_key(biome: &str) -> f64 {
    match biome {
        "ice_sheet" => 4.0,
        "alpine" => 2.4,
        "wetland" | "tropical_rainforest" => 2.2,
        "desert" => 1.7,
        "taiga" => 1.3,
        "tundra" => 1.5,
        "barren" => 1.8,
        _ => 1.0,
    }
}

fn rough_biome(b: Biome) -> f64 {
    match b {
        Biome::IceSheet => 4.0,
        Biome::Alpine => 2.4,
        Biome::Wetland | Biome::TropicalRainforest => 2.2,
        Biome::Desert => 1.7,
        Biome::Taiga => 1.3,
        Biome::Tundra => 1.5,
        Biome::Barren => 1.8,
        _ => 1.0,
    }
}

fn components(nbr: &[Vec<u32>], member: &dyn Fn(usize) -> bool) -> Vec<i32> {
    let mut id = vec![-1i32; nbr.len()];
    let mut next = 0;
    for s in 0..nbr.len() {
        if !member(s) || id[s] >= 0 {
            continue;
        }
        let mut stack = vec![s];
        id[s] = next;
        while let Some(i) = stack.pop() {
            for j in &nbr[i] {
                let j = *j as usize;
                if member(j) && id[j] < 0 {
                    id[j] = next;
                    stack.push(j);
                }
            }
        }
        next += 1;
    }
    id
}

impl Surface {
    /// From the full planet.
    pub fn from_planet(p: &Planet) -> Surface {
        let g = p.grid();
        let c = &p.columns;
        let res = |r: Resource| c.res[r as usize].as_slice().to_vec();
        let nbr: Vec<Vec<u32>> = g.nbr.iter().map(|a| a.iter().copied().collect()).collect();
        let sea = c.sea.as_slice().to_vec();
        let mut s = Surface {
            fingerprint: p.fingerprint(),
            rich: true,
            n: g.n,
            radius_km: p.body.radius_km,
            area_km2: p.body.area_km2,
            xyz: g.xyz.clone(),
            lat: g.lat.clone(),
            lon: g.lon.clone(),
            frac: g.frac.clone(),
            lake: c.lake.as_slice().iter().map(|x| *x >= 0).collect(),
            ice: c.ice.as_slice().to_vec(),
            river: c.river.as_slice().iter().map(|x| *x >= 0).collect(),
            elev_m: c.elev_m.as_slice().to_vec(),
            t_mean_c: c.t_mean_c.as_slice().to_vec(),
            precip_mm: c.precip_mm.as_slice().to_vec(),
            flow_km3y: c.flow_km3y.as_slice().to_vec(),
            next: c.next.as_slice().to_vec(),
            boundary: c.boundary.as_slice().iter().map(|b| *b as u8).collect(),
            volcano: c.volcano.as_slice().to_vec(),
            fertile: res(Resource::FertileSoil),
            fresh: res(Resource::FreshWater),
            iron: res(Resource::Iron),
            copper: res(Resource::Copper),
            tin: res(Resource::Tin),
            salt: res(Resource::Salt),
            coal: res(Resource::Coal),
            rough: c.biome.as_slice().iter().map(|b| rough_biome(*b)).collect(),
            land_id: Vec::new(),
            sea_id: Vec::new(),
            o2_bar: p.atmosphere.partial(Gas::O2),
            pressure_bar: p.atmosphere.pressure_bar,
            wet: matches!(p.atmosphere.water_state, we_planet::WaterState::Liquid | we_planet::WaterState::Frozen),
            life: p.atmosphere.life,
            land_plants: p.atmosphere.land_plants,
            nbr,
            sea,
        };
        s.finish();
        s
    }

    /// From the port alone. \[NEW, unverified\] estimates: fertile soil and fresh water from rain and
    /// warmth, no ores (0.2 everywhere), no rivers; lakes and ice from the biome key.
    pub fn from_handle(h: &dyn PlanetHandle, c: &PlanetConditions) -> Surface {
        let card = h.card();
        let n = card.cells as usize;
        let radius_km = card.radius_m / 1000.0;
        let mut s = Surface {
            fingerprint: h.fingerprint(),
            rich: false,
            n,
            radius_km,
            area_km2: 4.0 * std::f64::consts::PI * radius_km * radius_km,
            xyz: Vec::with_capacity(n),
            lat: Vec::with_capacity(n),
            lon: Vec::with_capacity(n),
            frac: vec![1.0 / n.max(1) as f64; n],
            nbr: Vec::with_capacity(n),
            sea: Vec::with_capacity(n),
            lake: Vec::with_capacity(n),
            ice: Vec::with_capacity(n),
            river: vec![false; n],
            elev_m: Vec::with_capacity(n),
            t_mean_c: Vec::with_capacity(n),
            precip_mm: Vec::with_capacity(n),
            flow_km3y: vec![0.0; n],
            next: vec![-1; n],
            boundary: vec![0; n],
            volcano: vec![0.0; n],
            fertile: Vec::with_capacity(n),
            fresh: Vec::with_capacity(n),
            iron: vec![0.2; n],
            copper: vec![0.2; n],
            tin: vec![0.2; n],
            salt: vec![0.2; n],
            coal: vec![0.2; n],
            rough: Vec::with_capacity(n),
            land_id: Vec::new(),
            sea_id: Vec::new(),
            o2_bar: c.o2_bar,
            pressure_bar: c.pressure_bar,
            wet: c.sea_fraction > 0.0 || c.ice_fraction > 0.0,
            life: c.has_life,
            land_plants: c.land_plants,
        };
        for i in 0..n {
            let info = h.cell(CellId(i as u32));
            let (center, elev, land, biome, t, pr, nb) = match &info {
                Some(x) => (x.center.to_xyz(), x.elev_m, x.is_land, x.biome.as_str(), x.t_mean_c, x.precip_mm_y, x.neighbors.iter().map(|c| c.0).collect()),
                None => ([0.0, 0.0, 1.0], 0.0, false, "ocean", 0.0, 0.0, Vec::new()),
            };
            s.xyz.push(center);
            s.lat.push(info.as_ref().map_or(90.0, |x| x.center.lat_deg));
            s.lon.push(info.as_ref().map_or(0.0, |x| x.center.lon_deg));
            s.nbr.push(nb);
            let lake = biome == "lake";
            s.sea.push(!land && !lake);
            s.lake.push(lake);
            s.ice.push(matches!(biome, "ice_sheet" | "sea_ice"));
            s.elev_m.push(elev);
            s.t_mean_c.push(t);
            s.precip_mm.push(pr);
            let rain = (pr / 900.0).clamp(0.0, 1.0);
            let warm = (1.15 - (t - 17.0).abs() / 34.0).clamp(0.0, 1.0);
            s.fertile.push(if land { (rain * warm).clamp(0.0, 1.0) } else { 0.0 });
            s.fresh.push(if land { rain } else { 0.0 });
            s.rough.push(rough_key(biome));
        }
        s.finish();
        s
    }

    fn finish(&mut self) {
        let sea = self.sea.clone();
        self.land_id = components(&self.nbr, &|i| !sea[i]);
        self.sea_id = components(&self.nbr, &|i| sea[i]);
    }

    /// Great-circle distance between two cells, km.
    pub fn km(&self, i: usize, j: usize) -> f64 {
        self.radius_km * arc(self.xyz[i], self.xyz[j])
    }
    pub fn cell_area_km2(&self, i: usize) -> f64 {
        self.area_km2 * self.frac[i]
    }
    pub fn ore(&self, i: usize) -> f64 {
        self.iron[i].max(self.copper[i]).max(self.tin[i])
    }
    /// Nearest cell to a unit vector (walks downhill from a start cell; exact on a convex grid).
    pub fn nearest(&self, p: [f64; 3], start: usize) -> usize {
        let dot = |i: usize| self.xyz[i][0] * p[0] + self.xyz[i][1] * p[1] + self.xyz[i][2] * p[2];
        let mut cur = start.min(self.n.saturating_sub(1));
        loop {
            let best = self.nbr[cur].iter().map(|j| *j as usize).fold(cur, |b, j| if dot(j) > dot(b) { j } else { b });
            if best == cur {
                return cur;
            }
            cur = best;
        }
    }
    /// C.3.1 step 1: area-weighted land means, scaled and clamped.
    pub fn stores(&self) -> crate::civ::Stores {
        if !self.rich {
            return crate::civ::Stores::UNKNOWN;
        }
        let any_land = self.sea.iter().any(|s| !*s);
        let cells: Vec<usize> = (0..self.n).filter(|i| !any_land || !self.sea[*i]).collect();
        let w = math::sum_neumaier(cells.iter().map(|i| self.frac[*i]));
        let mean = |f: &dyn Fn(usize) -> f64| if w > 0.0 { math::sum_neumaier(cells.iter().map(|i| f(*i) * self.frac[*i])) / w } else { 0.0 };
        crate::civ::Stores { metal: (2.0 * mean(&|i| self.ore(i))).clamp(0.0, 1.0), fuel: (3.0 * mean(&|i| self.coal[i])).clamp(0.0, 1.0), fertile: mean(&|i| self.fertile[i]).clamp(0.0, 1.0) }
    }
}

/// Angle between two unit vectors, rad.
pub fn arc(a: [f64; 3], b: [f64; 3]) -> f64 {
    math::acos((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0))
}

/// Unit vector of (lat, lon) in degrees.
pub fn xyz_of(lat: f64, lon: f64) -> [f64; 3] {
    let (la, lo) = (math::to_rad(lat), math::to_rad(lon));
    [math::cos(la) * math::cos(lo), math::cos(la) * math::sin(lo), math::sin(la)]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, OnceLock};

    /// A small Earth preset shared by the tests of this crate.
    pub(crate) fn earth() -> Arc<Planet> {
        static P: OnceLock<Arc<Planet>> = OnceLock::new();
        P.get_or_init(|| Arc::new(we_planet::generate(11, 3, &we_planet::PlanetOverrides::earth_at(4)).unwrap())).clone()
    }

    #[test]
    fn rich_surface_is_consistent() {
        let s = Surface::from_planet(&earth());
        assert_eq!(s.n, 2562);
        assert!(s.rich && s.o2_bar > 0.1);
        assert!((0..s.n).all(|i| (s.land_id[i] >= 0) != s.sea[i] && (s.sea_id[i] >= 0) == s.sea[i]));
        assert!(s.sea.iter().any(|x| *x) && s.sea.iter().any(|x| !*x));
        let st = s.stores();
        assert!((0.0..=1.0).contains(&st.metal) && st.fertile > 0.0);
        for i in (0..s.n).step_by(97) {
            assert_eq!(s.nearest(s.xyz[i], 0), i);
            assert!((arc(xyz_of(s.lat[i], s.lon[i]), s.xyz[i])).abs() < 1e-6);
        }
    }
}
