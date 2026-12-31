//! The planet as the society reads it: plain per-cell arrays, built from the 'PlanetHandle' port (its
//! cells and its B.2 columns: resources, rivers, lakes, plate boundaries, cell areas).

use we_contracts::ports::PlanetHandle;
use we_contracts::validate::Record;
use we_contracts::world::PlanetConditions;
use we_core::canon::Hash128;
use we_core::id::CellId;
use we_core::math;
use we_core::units::ZERO_CELSIUS_K;

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub fingerprint: Hash128,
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
    /// \[NEW\] Where people build beside the river of the cell; None where none leaves it.
    pub stand: Vec<Option<(f64, f64)>>,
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
    /// Oxygen and air pressure at sea level, bar.
    pub o2_bar: f64,
    pub pressure_bar: f64,
    /// Air pressure and oxygen of each cell at the height of its ground, bar.
    pub cell_pressure_bar: Vec<f64>,
    pub cell_o2_bar: Vec<f64>,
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
    /// From the port: the cells (centre, elevation, land, biome, climate, neighbours) and the B.2
    /// columns (cell areas, lakes, ice, rivers, flow, plate boundaries, volcanoes, resources). Columns
    /// that fail `PlanetColumns::errors` or do not match the card's cell count are refused.
    pub fn from_handle(h: &dyn PlanetHandle, c: &PlanetConditions) -> Result<Surface, String> {
        let card = h.card();
        let n = card.cells as usize;
        let cols = h.columns();
        let bad = cols.errors();
        if !bad.is_empty() {
            return Err(format!("{bad:?}"));
        }
        if cols.cells() != n {
            return Err(format!("{} column entries for {n} cells", cols.cells()));
        }
        // The planet's own values, never replaced: without them neither the air of a cell nor the days of a
        // year are known.
        for (what, x) in [
            ("gravity_g", c.gravity_g),
            ("solar_day_h", c.solar_day_h),
            ("year_days", c.year_days),
            ("air_gas_constant", c.air_gas_constant),
        ] {
            if !(x.is_finite() && x > 0.0) {
                return Err(format!("{what} of the planet is {x}"));
            }
        }
        let radius_km = card.radius_m / 1000.0;
        let mut s = Surface {
            fingerprint: h.fingerprint(),
            n,
            radius_km,
            area_km2: 4.0 * std::f64::consts::PI * radius_km * radius_km,
            xyz: Vec::with_capacity(n),
            lat: Vec::with_capacity(n),
            lon: Vec::with_capacity(n),
            frac: cols.area_frac,
            nbr: Vec::with_capacity(n),
            sea: cols.sea,
            lake: cols.lake,
            ice: cols.ice,
            river: cols.river,
            elev_m: Vec::with_capacity(n),
            t_mean_c: Vec::with_capacity(n),
            precip_mm: Vec::with_capacity(n),
            flow_km3y: cols.flow_km3y,
            next: cols
                .next
                .iter()
                .map(|x| x.map_or(-1, |c| c.0 as i32))
                .collect(),
            stand: (cols.stand.iter())
                .map(|x| x.map(|p| (p.lat_deg, p.lon_deg)))
                .collect(),
            boundary: cols.boundary.iter().map(|b| b.index() as u8).collect(),
            volcano: cols.volcano,
            fertile: cols.fertile_soil,
            fresh: cols.fresh_water,
            iron: cols.iron,
            copper: cols.copper,
            tin: cols.tin,
            salt: cols.salt,
            coal: cols.coal,
            rough: Vec::with_capacity(n),
            land_id: Vec::new(),
            sea_id: Vec::new(),
            o2_bar: c.o2_bar,
            pressure_bar: c.pressure_bar,
            cell_pressure_bar: Vec::with_capacity(n),
            cell_o2_bar: Vec::with_capacity(n),
            wet: c.sea_fraction > 0.0 || c.ice_fraction > 0.0,
            life: c.has_life,
            land_plants: c.land_plants,
        };
        let sea_air = c.sea_level();
        let lapse_k_m = c.lapse_k_per_km / 1000.0;
        for i in 0..n {
            let x = h
                .cell(CellId(i as u32))
                .ok_or_else(|| format!("cell {i} of {n} is missing"))?;
            s.xyz.push(x.center.to_xyz());
            s.lat.push(x.center.lat_deg);
            s.lon.push(x.center.lon_deg);
            s.nbr.push(x.neighbors.iter().map(|c| c.0).collect());
            s.elev_m.push(x.elev_m);
            s.t_mean_c.push(x.t_mean_c);
            s.precip_mm.push(x.precip_mm_y);
            s.rough.push(rough_key(x.biome.as_str()));
            // The air thins with height as in the weather model: the sea-level temperature of the cell by the
            // planet's lapse rate, isothermal above 0.72 of it.
            let height = x.elev_m.max(0.0);
            let t_sea = (x.t_mean_c + ZERO_CELSIUS_K + lapse_k_m * height).max(30.0);
            let p = we_core::air::pressure_at_height(
                sea_air.pressure_bar,
                height,
                sea_air.gravity_ms2,
                t_sea,
                lapse_k_m,
                Some(0.72 * t_sea),
                sea_air.r_dry,
            );
            s.cell_pressure_bar.push(p);
            s.cell_o2_bar.push(sea_air.at_pressure(p).o2_bar);
        }
        s.finish();
        Ok(s)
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
            let best = self.nbr[cur].iter().map(|j| *j as usize).fold(cur, |b, j| {
                if dot(j) > dot(b) {
                    j
                } else {
                    b
                }
            });
            if best == cur {
                return cur;
            }
            cur = best;
        }
    }
    /// C.3.1 step 1: area-weighted land means, scaled and clamped.
    pub fn stores(&self) -> crate::civ::Stores {
        let any_land = self.sea.iter().any(|s| !*s);
        let cells: Vec<usize> = (0..self.n).filter(|i| !any_land || !self.sea[*i]).collect();
        let w = math::sum_neumaier(cells.iter().map(|i| self.frac[*i]));
        let mean = |f: &dyn Fn(usize) -> f64| {
            if w > 0.0 {
                math::sum_neumaier(cells.iter().map(|i| f(*i) * self.frac[*i])) / w
            } else {
                0.0
            }
        };
        crate::civ::Stores {
            metal: (2.0 * mean(&|i| self.ore(i))).clamp(0.0, 1.0),
            fuel: (3.0 * mean(&|i| self.coal[i])).clamp(0.0, 1.0),
            fertile: mean(&|i| self.fertile[i]).clamp(0.0, 1.0),
        }
    }
}

/// Angle between two unit vectors, rad.
pub fn arc(a: [f64; 3], b: [f64; 3]) -> f64 {
    math::acos((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0))
}

/// Unit vector of (lat, lon) in degrees.
pub fn xyz_of(lat: f64, lon: f64) -> [f64; 3] {
    let (la, lo) = (math::to_rad(lat), math::to_rad(lon));
    [
        math::cos(la) * math::cos(lo),
        math::cos(la) * math::sin(lo),
        math::sin(la),
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, OnceLock};
    use we_planet::{Planet, Resource};

    /// A small Earth preset shared by the tests of this crate.
    pub(crate) fn earth() -> Arc<Planet> {
        static P: OnceLock<Arc<Planet>> = OnceLock::new();
        P.get_or_init(|| {
            Arc::new(we_planet::generate(11, 3, &we_planet::PlanetOverrides::earth_at(4)).unwrap())
        })
        .clone()
    }

    /// The society's surface of that Earth, read through the port as the engine reads it.
    pub(crate) fn earth_surface() -> Surface {
        let h = crate::engine::tests::handle();
        Surface::from_handle(&h, &crate::engine::tests::conditions(&h)).unwrap()
    }

    #[test]
    fn surface_is_consistent() {
        let s = earth_surface();
        assert_eq!(s.n, 2562);
        assert!(s.o2_bar > 0.1);
        assert!((0..s.n).all(|i| (s.land_id[i] >= 0) != s.sea[i] && (s.sea_id[i] >= 0) == s.sea[i]));
        assert!(s.sea.iter().any(|x| *x) && s.sea.iter().any(|x| !*x));
        let st = s.stores();
        assert!((0.0..=1.0).contains(&st.metal) && st.fertile > 0.0);
        for i in (0..s.n).step_by(97) {
            assert_eq!(s.nearest(s.xyz[i], 0), i);
            assert!((arc(xyz_of(s.lat[i], s.lon[i]), s.xyz[i])).abs() < 1e-6);
        }
    }

    /// The air of a cell is the air of the planet at the height of the cell: heavier gravity thins it faster.
    #[test]
    fn the_air_of_a_cell_follows_its_height_and_the_planet() {
        let h = crate::engine::tests::handle();
        let c = crate::engine::tests::conditions(&h);
        let light = Surface::from_handle(
            &h,
            &PlanetConditions {
                gravity_g: 0.4,
                ..c.clone()
            },
        )
        .unwrap();
        let heavy = Surface::from_handle(
            &h,
            &PlanetConditions {
                gravity_g: 2.0,
                ..c.clone()
            },
        )
        .unwrap();
        let mut high = 0;
        for i in 0..light.n {
            if light.elev_m[i] <= 0.0 {
                assert!((light.cell_pressure_bar[i] - c.pressure_bar).abs() < 1e-12);
            } else if light.elev_m[i] > 100.0 {
                high += 1;
                assert!(
                    heavy.cell_pressure_bar[i] < light.cell_pressure_bar[i]
                        && light.cell_pressure_bar[i] < c.pressure_bar,
                    "cell {i}"
                );
            }
            let share = light.cell_o2_bar[i] / light.cell_pressure_bar[i];
            assert!(
                (share - c.o2_bar / c.pressure_bar).abs() < 1e-9,
                "the oxygen keeps its share"
            );
        }
        assert!(high > 100);
        // An airless planet has no air anywhere; a planet without a day is refused, not given one.
        let bare = Surface::from_handle(
            &h,
            &PlanetConditions {
                pressure_bar: 0.0,
                o2_bar: 0.0,
                ..c.clone()
            },
        )
        .unwrap();
        assert!(bare
            .cell_pressure_bar
            .iter()
            .chain(&bare.cell_o2_bar)
            .all(|x| *x == 0.0));
        assert!(Surface::from_handle(
            &h,
            &PlanetConditions {
                solar_day_h: 0.0,
                ..c
            }
        )
        .unwrap_err()
        .contains("solar_day_h"));
    }

    /// requests we-society 3 / spec-society:SOC-6: the surface behind the port carries the planet's
    /// resources, rivers, lakes, plate boundaries and cell areas, and the C.3.1 stores are the
    /// area-weighted land means of the planet's own resource columns (not fixed middling stores).
    #[test]
    fn port_surface_reads_the_planet_columns() {
        let p = earth();
        let s = earth_surface();
        let c = &p.columns;
        let res = |r: Resource| c.res[r as usize].as_slice().to_vec();
        assert_eq!(s.iron, res(Resource::Iron));
        assert_eq!(s.copper, res(Resource::Copper));
        assert_eq!(s.tin, res(Resource::Tin));
        assert_eq!(s.coal, res(Resource::Coal));
        assert_eq!(s.salt, res(Resource::Salt));
        assert_eq!(s.fertile, res(Resource::FertileSoil));
        assert_eq!(s.fresh, res(Resource::FreshWater));
        assert_eq!(s.frac, p.grid().frac);
        assert_eq!(s.flow_km3y, c.flow_km3y.as_slice().to_vec());
        assert_eq!(s.next, c.next.as_slice().to_vec());
        assert_eq!(
            s.boundary,
            c.boundary
                .as_slice()
                .iter()
                .map(|b| *b as u8)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            s.river,
            c.river
                .as_slice()
                .iter()
                .map(|x| *x >= 0)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            s.lake,
            c.lake
                .as_slice()
                .iter()
                .map(|x| *x >= 0)
                .collect::<Vec<_>>()
        );
        assert!(s.river.iter().any(|x| *x), "an Earth has rivers");
        // C.3.1 step 1 by hand over the planet columns.
        let land: Vec<usize> = (0..s.n).filter(|i| !c.sea.as_slice()[*i]).collect();
        let w: f64 = land.iter().map(|i| p.grid().frac[*i]).sum();
        let mean = |f: &dyn Fn(usize) -> f64| {
            land.iter().map(|i| f(*i) * p.grid().frac[*i]).sum::<f64>() / w
        };
        let ore = |i: usize| {
            res(Resource::Iron)[i]
                .max(res(Resource::Copper)[i])
                .max(res(Resource::Tin)[i])
        };
        let st = s.stores();
        assert!(
            (st.metal - (2.0 * mean(&ore)).clamp(0.0, 1.0)).abs() < 1e-9,
            "metal {}",
            st.metal
        );
        assert!(
            (st.fuel - (3.0 * mean(&|i| res(Resource::Coal)[i])).clamp(0.0, 1.0)).abs() < 1e-9,
            "fuel {}",
            st.fuel
        );
        assert!(
            (st.fertile - mean(&|i| res(Resource::FertileSoil)[i]).clamp(0.0, 1.0)).abs() < 1e-9,
            "fertile {}",
            st.fertile
        );
    }
}
