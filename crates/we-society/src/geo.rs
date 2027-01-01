//! Geographic layer of the political map (s04 B.2): capacity, travel weights, settlement sites,
//! catchments, urban fractions, provinces with adjacency (incl. straits), roads and cultures.
//! A pure function of (surface, seed, species, tech tier).

use crate::surface::Surface;
use crate::tech::{
    diet_factor, machine_yield, tech, Species, Tech, MACHINES_FILL, MAX_SETTLEMENTS, TIERS,
};
use crate::{stream, DOM_CULTURE, DOM_SITE};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::fmt::Debug;
use std::sync::Arc;
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpeciesId;
use we_contracts::ports::PlanetHandle;
use we_contracts::scales::Habitat;
use we_core::math;

/// Why a settlement stands where it stands (the contract type, s04b F.2 lore).
pub use we_contracts::polity::SiteReason as Reason;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoadKind {
    Current,
    Tunnel,
    Road,
    SeaLane,
    Mixed,
}

pub const FAITH_KINDS: [&str; 7] = [
    "ancestor_cult",
    "sky_cult",
    "earth_cult",
    "sea_cult",
    "dual_creed",
    "one_god",
    "philosophy",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub cell: u32,
    /// 0 = the primary site of the cell; 1.. = its villages.
    pub slot: u16,
    pub primary: bool,
    pub score: f64,
    pub weight: f64,
    pub reasons: Vec<Reason>,
    /// Capacity in people at this tier.
    pub ks: f64,
    /// Urban fraction.
    pub uf: f64,
    /// \[NEW\] The land its people live on, km2: its part of the catchment `ks` is counted for.
    pub km2: f64,
    /// \[NEW\] The most of its people that this land can feed in a town (`town_fed`).
    pub town: f64,
    pub prov: u32,
    pub roads: u32,
}

impl Site {
    /// \[NEW\] Where the settlement stands: the first of a cell beside its river, over the floods anybody remembers, or in its
    /// centre where no river runs; the others 0.5..0.8 of the way from there
    /// to the nearest border of the cell, so always on the land of their own cell; the second and third on opposite sides.
    pub fn lat_lon(&self, s: &Surface, seed: u64) -> (f64, f64) {
        let i = self.cell as usize;
        let near = s.nbr[i]
            .iter()
            .map(|j| s.km(i, *j as usize))
            .fold(f64::INFINITY, f64::min);
        if self.slot == 0 || !near.is_finite() {
            return s.stand[i].unwrap_or((s.lat[i], s.lon[i]));
        }
        let r = stream(seed, DOM_SITE);
        let km = 0.5 * near * (0.5 + 0.3 * r.unit(("slot-km", self.cell, self.slot)));
        let turn = r.unit(("slot-turn", self.cell)) + 0.5 * f64::from(self.slot - 1);
        crate::engine::offset(s.lat[i], s.lon[i], km, turn, s.radius_km)
    }
}

/// \[NEW\] Ground a trade needs within a daily walk of the home.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ground {
    Field,
    Pasture,
    Wood,
    Game,
    Water,
}

/// \[NEW\] One hour's walk each way \[unverified\].
pub const DAILY_WALK_KM: f64 = 4.0;

/// The grounds of a biome \[unverified\]; none of a biome that is not in the table.
fn grounds_of(biome: &str) -> &'static [Ground] {
    use Ground::{Field, Game, Pasture, Wood};
    match biome {
        "temperate_forest"
        | "temperate_rainforest"
        | "tropical_seasonal_forest"
        | "tropical_rainforest"
        | "savanna" => &[Field, Pasture, Wood, Game],
        "grassland" | "shrubland" => &[Field, Pasture, Game],
        "wetland" | "taiga" => &[Pasture, Wood, Game],
        "tundra" | "alpine" => &[Pasture, Game],
        "desert" => &[Pasture],
        _ => &[],
    }
}

/// \[NEW\] What lies within `DAILY_WALK_KM` of a place: the place itself and four rings of eight points around it.
/// Known limit: 33 points can miss a narrow water; a river the settlement was founded for is known by its reason.
pub fn ground_at(h: &dyn PlanetHandle, lat: f64, lon: f64, reasons: &[Reason]) -> BTreeSet<Ground> {
    let r_km = h.card().radius_m / 1000.0;
    let ring = |n: u32| {
        (0..8u32).map(move |k| {
            crate::engine::offset(
                lat,
                lon,
                DAILY_WALK_KM * f64::from(n) / 4.0,
                f64::from(k) / 8.0,
                r_km,
            )
        })
    };
    let points = std::iter::once((lat, lon)).chain((1..=4u32).flat_map(ring));
    let samples: Vec<_> = points.map(|(a, o)| h.sample(a, o)).collect();
    // The river of the site is the reason it stands there; lakes and the sea are looked for, because their reasons only
    // say that a neighbouring cell has them. Under an ice sheet the river is frozen.
    let frozen = samples
        .first()
        .is_some_and(|s| s.biome.as_str() == "ice_sheet");
    let river = reasons.iter().any(|r| {
        matches!(
            r,
            Reason::River | Reason::Confluence | Reason::Estuary | Reason::Crossing
        )
    });
    let mut out = BTreeSet::new();
    if river && !frozen {
        out.insert(Ground::Water);
    }
    for s in &samples {
        let biome = s.biome.as_str();
        if !s.is_land || s.lake_depth_m.is_some() || s.river_q_m3s.is_some() {
            if !matches!(biome, "ice_sheet" | "sea_ice") {
                out.insert(Ground::Water);
            }
        } else {
            out.extend(grounds_of(biome).iter().copied());
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prov {
    /// Best-scoring settlement.
    pub main: u32,
    /// Score-descending.
    pub sites: Vec<u32>,
    /// People its land keeps at the tier of the map (`keeps` of that tier).
    pub k: f64,
    /// \[NEW\] The same by the ways of every tier, and what a head wins there of its need where land is free.
    pub keeps: [f64; TIERS],
    pub most: [f64; TIERS],
    pub cells: Vec<u32>,
    pub area_km2: f64,
    pub lang: u32,
    pub faith: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Road {
    pub a: u32,
    pub b: u32,
    pub days: f64,
    pub km: f64,
    pub kind: RoadKind,
    /// \[NEW\] The part of its length that boats go: over the sea, over lakes and along rivers that bear them.
    pub by_water: f64,
    pub cells: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityGeo {
    pub tier: TechTier,
    /// People each cell keeps in number (`crate::people`).
    pub k: Vec<f64>,
    /// Habitable for the species.
    pub terr: Vec<bool>,
    /// Settlement id order: primary first, score descending.
    pub sites: Vec<Site>,
    /// Per cell: the primary site of its catchment or -1.
    pub catch_of: Vec<i32>,
    /// Per cell: province or -1.
    pub pcell: Vec<i32>,
    pub provs: Vec<Prov>,
    /// Sorted by neighbour; weight in days. The reach of migration and trade between provinces, not the journey of a
    /// person.
    pub padj: Vec<Vec<(u32, f64)>>,
    /// \[NEW\] The part of the way between two provinces (a < b) that lies on the sea; without a row there is land between
    /// them.
    #[serde(with = "we_contracts::validate::pairs")]
    pub straits: BTreeMap<(u32, u32), f64>,
    /// \[NEW\] Per settlement, sorted by province: who comes there.
    pub near: Vec<Vec<Near>>,
    pub roads: Vec<Road>,
    pub n_langs: u32,
    /// Faith kind index into FAITH_KINDS per faith.
    pub faiths: Vec<u8>,
    pub sum_ks: f64,
    /// \[NEW\] Per settlement: the other species of the planet that can live there beside this one; the engine fills it, for
    /// the grid itself knows of one species.
    pub guests: Vec<Vec<SpeciesId>>,
    /// \[NEW\] What its people speak and tell in the year the engine drew it for; None = nobody knows how it came to be, and the
    /// languages and faiths of the provinces are those of the machine tiers.
    #[serde(default)]
    pub told: Option<crate::tales::Told>,
}

#[derive(Copy, Clone, PartialEq)]
struct Dist(f64);
impl Eq for Dist {}
impl PartialOrd for Dist {
    fn partial_cmp(&self, o: &Dist) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Dist {
    fn cmp(&self, o: &Dist) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// \[NEW\] The mean way from the middle of a round land to all of it, for a side of 1.
const MEAN_WAY: f64 = 0.376;

/// \[NEW\] The part of a people that can live in a town where a head on the land wins `most` needs at best and the way eats the
/// part `eaten` of what is brought: whoever sows no field eats what the others have over, and the carters and their beasts
/// eat first.
pub fn town_fed(most: f64, eaten: f64) -> f64 {
    let over = (most - 1.0).max(0.0) * (1.0 - eaten.clamp(0.0, 1.0));
    over / (1.0 + over)
}

/// \[NEW\] The people of a province against a place: how many of them get there and home again within the season of an army,
/// by the cheapest way over the land and the water. They stand on the cells as the land feeds them. It is the one measure of
/// how far a place is for those who come to it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Near {
    pub prov: u32,
    /// The part of them who get there in time, and the mean days of way of these.
    pub part: f64,
    pub days: f64,
    /// What one of all of them is worth there by the ways of a tier (`crate::power::at_hand`).
    pub worth: [f64; FED_TIERS],
}

impl Near {
    /// What one of them is worth there by the ways of a tier; an age of machines goes as the last before it.
    pub fn worth(&self, tier: usize) -> f64 {
        self.worth[tier.min(FED_TIERS - 1)]
    }
}

/// Multi-source Dijkstra. Ties: smaller distance, then smaller node; a node keeps its first label.
pub fn dijkstra(
    n: usize,
    sources: &[(u32, u32)],
    limit: f64,
    edges: &dyn Fn(usize, &mut Vec<(u32, f64)>),
) -> (Vec<f64>, Vec<i32>, Vec<i32>) {
    let mut dist = vec![f64::INFINITY; n];
    let mut label = vec![-1i32; n];
    let mut parent = vec![-1i32; n];
    let mut heap = BinaryHeap::new();
    for (node, l) in sources {
        if dist[*node as usize] > 0.0 {
            dist[*node as usize] = 0.0;
            label[*node as usize] = *l as i32;
            heap.push(Reverse((Dist(0.0), *node)));
        }
    }
    let mut buf = Vec::new();
    while let Some(Reverse((Dist(d), u))) = heap.pop() {
        if d > dist[u as usize] {
            continue;
        }
        buf.clear();
        edges(u as usize, &mut buf);
        for (v, w) in &buf {
            let nd = d + *w;
            if nd < dist[*v as usize] && nd <= limit {
                dist[*v as usize] = nd;
                label[*v as usize] = label[u as usize];
                parent[*v as usize] = u as i32;
                heap.push(Reverse((Dist(nd), *v)));
            }
        }
    }
    (dist, label, parent)
}

/// \[NEW\] The climate as the bodies of a species feel it. The society knows neither weather nor bodies: its caller does.
pub trait ClimateTest: Send + Sync + Debug {
    /// Do people of the species live through the worst spells of the weather at a point? None = not known.
    fn lives(&self, species: SpeciesId, lat: f64, lon: f64) -> Option<bool>;
    /// \[NEW\] What it has found so far and goes by, to be kept with a grid between runs.
    fn told(&self) -> Verdicts {
        Verdicts::new()
    }
    /// \[NEW\] Take back what an earlier run had found when it was asked the same.
    fn recall(&self, _: Verdicts) {}
}

/// \[NEW\] The verdicts of a climate test: species, days, heat or cold and class of the spell, and under each the two numbers
/// that make it harsher with whether the bodies bear it, in the order they were found.
pub type Verdicts = Vec<((SpeciesId, u32, bool, [i32; 3]), Vec<([i32; 2], bool)>)>;

/// \[NEW\] Can the species live at a settlement of others, by its medium and by the climate?
pub(crate) fn settles(
    s: &Surface,
    sp: &Species,
    climate: Option<&dyn ClimateTest>,
    cell: usize,
) -> bool {
    let medium = match sp.habitat {
        Habitat::Water => {
            s.sea[cell] || s.lake[cell] || s.nbr[cell].iter().any(|j| s.sea[*j as usize])
        }
        _ => !s.sea[cell],
    };
    medium && habitable(s, sp, climate, cell)
}

/// \[NEW\] The tiers whose people live by hands and beasts: their food is counted from the land (`FoodTest`). Over them stand
/// the machines.
pub const FED_TIERS: usize = 5;

/// \[NEW\] What a km2 of a cell gives a people.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// People it keeps in number: as many are born as die (`crate::people`).
    pub keeps: f64,
    /// What the hands of a head win of its need where land is free.
    pub most: f64,
}

/// \[NEW\] The ways to live off the land by hand: to gather and to hunt, then those of each of the first `FED_TIERS` tiers.
pub const WAYS: usize = 1 + FED_TIERS;

/// \[NEW\] The food of the land. The society knows neither plants nor beasts nor soil: its caller does.
pub trait FoodTest: Send + Sync + Debug {
    /// What a km2 of the cell gives the people of the species by each way, were the planet `colder_k` colder than its map.
    fn ways(&self, species: SpeciesId, cell: u32, colder_k: f64) -> [Board; WAYS];
}

/// \[NEW\] What all the land of a planet gives a people that lives by one way.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Feeds {
    /// People it keeps in number, and what the hands of a head win of its need where land is free.
    pub keeps: f64,
    pub most: f64,
    /// The part of them all that lives on a km2 around a mean head: they stand thick where the land is good.
    pub near: f64,
}

/// \[NEW\] The land of a planet as a species lives off it by each way, in the warm time of its map and in the cold of its
/// ice, so many K colder. It is the sum of the very boards that feed its settlements.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Land {
    pub warm: [Feeds; WAYS],
    pub cold: [Feeds; WAYS],
}

impl Land {
    pub fn of(s: &Surface, sp: &Species, out: Outside, colder_k: f64) -> Land {
        let Some(food) = out.food else {
            return Land::default();
        };
        let open: Vec<usize> = (0..s.n)
            .filter(|i| machine_land(s, sp, out.climate, *i).0 > 0.0)
            .collect();
        let at = |colder: f64| {
            let mut sums = [Feeds::default(); WAYS];
            for i in open.iter().copied() {
                if s.t_mean_c[i] - colder < sp.t_min_c && sp.habitat != Habitat::Underground {
                    continue;
                }
                let km2 = s.cell_area_km2(i);
                let ways = food.ways(sp.id, i as u32, colder);
                for (f, b) in sums.iter_mut().zip(ways) {
                    f.keeps += b.keeps * km2;
                    f.most += b.keeps * km2 * b.most;
                    f.near += b.keeps * b.keeps * km2;
                }
            }
            for f in &mut sums {
                f.most /= f.keeps.max(1e-300);
                f.near /= (f.keeps * f.keeps).max(1e-300);
            }
            sums
        };
        let warm = at(0.0);
        Land {
            warm,
            cold: if colder_k > 0.0 { at(colder_k) } else { warm },
        }
    }

    /// What a way gives when the cold has come so far, 0..1.
    pub fn feeds(&self, way: usize, cold: f64) -> Feeds {
        let (a, b) = (self.warm[way], self.cold[way]);
        let keeps = math::lerp(a.keeps, b.keeps, cold);
        // Hands win and neighbours stand as they do where the people are.
        let there = cold * b.keeps / keeps.max(1e-300);
        Feeds {
            keeps,
            most: math::lerp(a.most, b.most, there),
            near: math::lerp(a.near, b.near, there),
        }
    }
}

/// \[NEW\] The outside world as a map of a people needs it.
#[derive(Copy, Clone, Debug, Default)]
pub struct Outside<'a> {
    /// None = no weather is known: it kills nobody.
    pub climate: Option<&'a dyn ClimateTest>,
    /// None = no food is known: nobody eats before the machines.
    pub food: Option<&'a dyn FoodTest>,
    /// The people of the first tier have not found yet how to sow or to herd: they live by what grows of itself.
    pub gathers: bool,
}

/// \[NEW\] \[A\] What a head wins of its need with machines where land is free.
const BY_MACHINES: f64 = 2.0;

/// \[NEW\] Warmth of a deep dwelling over the yearly mean of the ground, K.
const DEEP_WARMTH_K: f64 = 12.0;

/// \[NEW\] Can the species live in the cell? The one answer for the map: the air, the warmth its kind bears over the
/// year, and the worst weather its bodies meet there (`climate`; None = no weather is known). Whether the cell is
/// of its medium is asked by the caller.
pub(crate) fn habitable(
    s: &Surface,
    sp: &Species,
    climate: Option<&dyn ClimateTest>,
    i: usize,
) -> bool {
    let year_c = match sp.habitat {
        Habitat::Underground => s.t_mean_c[i] + DEEP_WARMTH_K,
        Habitat::Water | Habitat::Land => s.t_mean_c[i],
    };
    sp.breathes(s.cell_o2_bar[i], s.cell_pressure_bar[i])
        && sp.t_min_c <= year_c
        && year_c <= sp.t_max_c
        // The spells are those of the air: who lives in the water does not meet them.
        && (sp.habitat == Habitat::Water
            || climate
                .and_then(|c| c.lives(sp.id, s.lat[i], s.lon[i]))
                .unwrap_or(true))
}

/// \[NEW\] What a cell gives by the ways of every tier, people of the whole cell, and whether it is of the medium of the
/// species. Up to the machines the food of the land says it, over them the table of tiers.
fn cell_board(s: &Surface, sp: &Species, out: Outside, i: usize) -> ([Board; TIERS], bool) {
    let (area, terr) = machine_land(s, sp, out.climate, i);
    let mut b = [Board::default(); TIERS];
    if !(area > 0.0) {
        return (b, terr);
    }
    if let Some(food) = out.food {
        let ways = food.ways(sp.id, i as u32, 0.0);
        b[..FED_TIERS].copy_from_slice(&ways[1..]);
        if out.gathers {
            b[0] = ways[0];
        }
        let km2 = s.cell_area_km2(i);
        b[..FED_TIERS].iter_mut().for_each(|b| b.keeps *= km2);
    }
    // Who learns a new way forgets none: where the machines bring less than the fields before them, those stay.
    let mut known = Board::default();
    for (tier, b) in b.iter_mut().enumerate() {
        if let Some(y) = machine_yield(tier) {
            *b = Board {
                keeps: area * y * MACHINES_FILL / crate::hist::f0(tier),
                most: BY_MACHINES,
            };
        }
        if b.keeps < known.keeps {
            *b = known;
        }
        known = *b;
    }
    (b, terr)
}

/// Land of a cell as machines use it, km2 of the best (B.2 step 2), 0 where the species cannot live, and whether the
/// cell is of its medium.
fn machine_land(
    s: &Surface,
    sp: &Species,
    climate: Option<&dyn ClimateTest>,
    i: usize,
) -> (f64, bool) {
    let y = sp.density * diet_factor(&sp.diet);
    let area = s.cell_area_km2(i);
    let tm = s.t_mean_c[i];
    match sp.habitat {
        Habitat::Water => {
            let terr = s.sea[i] || s.lake[i];
            if !(terr && s.wet && habitable(s, sp, climate, i)) {
                return (0.0, terr);
            }
            let depth = if s.sea[i] { -s.elev_m[i] } else { 50.0 };
            let shelf = if depth < 200.0 {
                1.0
            } else if depth < 1000.0 {
                0.45
            } else {
                0.10
            };
            let coast = s.nbr[i].iter().any(|j| !s.sea[*j as usize]);
            let nutr = (0.45 + 0.55 * f64::from(u8::from(coast))) * if s.life { 1.0 } else { 0.25 };
            let ice = if s.ice[i] { 0.25 } else { 1.0 };
            (
                area * y * shelf * nutr * ice * (1.1 - (tm - 16.0).abs() / 40.0).clamp(0.2, 1.0),
                true,
            )
        }
        Habitat::Underground => {
            let terr = !s.sea[i];
            if !(terr && habitable(s, sp, climate, i)) {
                return (0.0, terr);
            }
            let base = 0.18 + 0.5 * s.volcano[i] + 0.25 * s.ore(i) + 0.3 * s.fresh[i];
            (
                area * y * base.clamp(0.05, 1.0) * if s.wet { 1.0 } else { 0.5 },
                true,
            )
        }
        Habitat::Land => {
            let terr = !s.sea[i] && !s.lake[i];
            // Asked last: it costs the most.
            if !(terr && !s.ice[i] && s.land_plants && habitable(s, sp, climate, i)) {
                return (0.0, terr);
            }
            let f = 0.05 + 0.95 * s.fertile[i];
            let river = (math::ln(1.0 + s.flow_km3y[i].max(0.0)) / 7.0).clamp(0.0, 1.0);
            let water =
                (0.1 + 0.9 * s.fresh[i].max(river).max(s.precip_mm[i] / 900.0)).clamp(0.05, 1.0);
            let warm = (1.15 - (tm - 17.0).abs() / 34.0).clamp(0.08, 1.0);
            let high = (1.25 - s.elev_m[i] / 3200.0).clamp(0.05, 1.0);
            (area * y * f * water * warm * high, true)
        }
    }
}

/// \[A\] A river of so much water in a year bears loaded boats, km3.
const BOATS_KM3Y: f64 = 2.0;

/// Whether a load goes by boat from one cell to the next.
fn boats(s: &Surface, i: usize, j: usize) -> bool {
    let open = |c: usize| s.sea[c] || s.lake[c];
    // The upper of two cells on one river has the less water.
    let along = s.next[i] == j as i32 || s.next[j] == i as i32;
    let least = [i, j].into_iter().filter(|c| !open(*c));
    let least = least.map(|c| s.flow_km3y[c]).fold(f64::INFINITY, f64::min);
    // Between two shores of one water a boat goes along the coast.
    let shore = || {
        s.nbr[i]
            .iter()
            .any(|k| open(*k as usize) && s.nbr[j].contains(k))
    };
    open(i) || open(j) || along && least >= BOATS_KM3Y || shore()
}

fn travel_factor(s: &Surface, sp: &Species, t: &Tech, i: usize) -> f64 {
    match sp.habitat {
        Habitat::Water => {
            if s.sea[i] || s.lake[i] {
                0.8
            } else {
                40.0
            }
        }
        Habitat::Underground => {
            if s.sea[i] {
                30.0
            } else {
                1.6 + if matches!(s.boundary[i], 1 | 2) {
                    0.7
                } else {
                    0.0
                }
            }
        }
        Habitat::Land => {
            if s.sea[i] {
                1.2 / (t.sea + 0.03)
            } else if s.lake[i] {
                1.4
            } else {
                s.rough[i] * if s.river[i] { 0.75 } else { 1.0 }
            }
        }
    }
}

impl PolityGeo {
    pub fn build(s: &Surface, seed: u64, sp: &Species, tier: TechTier, out: Outside) -> PolityGeo {
        let t = tech(tier);
        let n = s.n;
        let h = |name: &'static str, a: u64, b: u64| stream(seed, DOM_SITE).unit((name, a, b));
        // 2. capacity
        let (mut boards, terr): (Vec<_>, Vec<_>) =
            (0..n).map(|i| cell_board(s, sp, out, i)).unzip();
        let mut k: Vec<f64> = boards.iter().map(|b| b[tier.index()].keeps).collect();
        // 3. travel and hard weights per (cell, neighbour slot)
        let tf: Vec<f64> = (0..n).map(|i| travel_factor(s, sp, t, i)).collect();
        let along = |i: usize, j: usize| s.next[i] == j as i32 || s.next[j] == i as i32;
        let mut w: Vec<Vec<f64>> = Vec::with_capacity(n);
        let mut wh: Vec<Vec<f64>> = Vec::with_capacity(n);
        for i in 0..n {
            let (mut wi, mut whi) = (Vec::new(), Vec::new());
            for j in s.nbr[i].iter().map(|j| *j as usize) {
                let d = s.km(i, j);
                let dh = (s.elev_m[i].max(0.0) - s.elev_m[j].max(0.0)).abs();
                let mut x = d / t.kmd * 0.5 * (tf[i] + tf[j]) * (1.0 + dh / d.max(1.0) / 6.0);
                if sp.habitat == Habitat::Land && s.sea[i] != s.sea[j] {
                    x += 3.0;
                }
                if s.flow_km3y[j] > 80.0 && !along(i, j) && !s.sea[j] {
                    x += 0.6;
                }
                let mut xh = x * (1.0 + dh / 220.0);
                if ((s.river[i] && s.flow_km3y[i] > 12.0) || (s.river[j] && s.flow_km3y[j] > 12.0))
                    && !along(i, j)
                {
                    xh += 2.5 * d / t.kmd;
                }
                wi.push(x);
                whi.push(xh);
            }
            w.push(wi);
            wh.push(whi);
        }
        // 4. sites
        let kmax = k.iter().copied().fold(0.0, f64::max);
        let mut prim: Vec<(f64, u32, Vec<Reason>)> = Vec::new();
        for i in 0..n {
            if !(k[i] > 0.0) {
                continue;
            }
            let mut score = 1.5 * math::sqrt(k[i] / kmax);
            let mut r = Vec::new();
            let nb = || s.nbr[i].iter().map(|j| *j as usize);
            let mut add = |on: bool, bonus: f64, why: Reason, score: &mut f64| {
                if on {
                    *score += bonus;
                    r.push(why);
                }
            };
            match sp.habitat {
                Habitat::Land => {
                    add(s.river[i], 0.6, Reason::River, &mut score);
                    add(
                        nb().filter(|j| s.next[*j] == i as i32 && s.flow_km3y[*j] > 2.0)
                            .count()
                            >= 2,
                        0.5,
                        Reason::Confluence,
                        &mut score,
                    );
                    let seas = nb().filter(|j| s.sea[*j]).count();
                    add((1..=3).contains(&seas), 0.8, Reason::Harbor, &mut score);
                    add(seas >= 4, 0.25, Reason::Coast, &mut score);
                    add(
                        s.river[i] && s.flow_km3y[i] > 40.0 && s.elev_m[i] < 400.0,
                        0.3,
                        Reason::Crossing,
                        &mut score,
                    );
                    add(nb().any(|j| s.lake[j]), 0.3, Reason::Lake, &mut score);
                    add(
                        s.elev_m[i] > 400.0
                            && nb().filter(|j| s.elev_m[*j] > s.elev_m[i] + 900.0).count() >= 2,
                        0.35,
                        Reason::Pass,
                        &mut score,
                    );
                }
                Habitat::Water => {
                    add(
                        nb().any(|j| !s.sea[j]) && s.elev_m[i] > -200.0,
                        0.6,
                        Reason::CoastShelf,
                        &mut score,
                    );
                    add(s.volcano[i] > 0.2, 0.6, Reason::Vent, &mut score);
                    add(nb().any(|j| s.river[j]), 0.5, Reason::Estuary, &mut score);
                    add(s.elev_m[i] > -200.0, 0.4, Reason::Reef, &mut score);
                }
                Habitat::Underground => {
                    add(s.volcano[i] > 0.2, 0.6, Reason::Vent, &mut score);
                    add(s.fresh[i] > 0.3, 0.4, Reason::Aquifer, &mut score);
                    add(
                        matches!(s.boundary[i], 1 | 2 | 5),
                        0.3,
                        Reason::Cavern,
                        &mut score,
                    );
                }
            }
            add(s.ore(i) > 0.35, 0.5 * s.ore(i), Reason::Ore, &mut score);
            add(s.salt[i] > 0.4, 0.3, Reason::Salt, &mut score);
            if r.is_empty() {
                r.push(if sp.habitat == Habitat::Land {
                    Reason::Farmland
                } else {
                    Reason::Habitat
                });
            }
            prim.push((score + 0.25 * h("site", i as u64, 0), i as u32, r));
        }
        prim.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        prim.truncate(MAX_SETTLEMENTS * 72 / 100);
        let n_prim = prim.len();
        let mut sites: Vec<Site> = prim
            .iter()
            .map(|(score, cell, r)| Site {
                cell: *cell,
                slot: 0,
                primary: true,
                score: *score,
                weight: 1.0,
                reasons: r.clone(),
                ks: 0.0,
                uf: 0.0,
                km2: 0.0,
                town: 1.0,
                prov: 0,
                roads: 0,
            })
            .collect();
        let mut extra: Vec<Site> = Vec::new();
        for (rank, (score, cell, _)) in prim.iter().enumerate().take(n_prim / 3) {
            for e in 1..=(if rank < n_prim / 10 { 2u16 } else { 1 }) {
                extra.push(Site {
                    cell: *cell,
                    slot: e,
                    primary: false,
                    score: 0.45 * score,
                    weight: 0.12 + 0.1 * h("extra", u64::from(*cell), u64::from(e)),
                    reasons: vec![Reason::Farmland],
                    ks: 0.0,
                    uf: 0.0,
                    km2: 0.0,
                    town: 1.0,
                    prov: 0,
                    roads: 0,
                });
            }
        }
        extra.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.cell.cmp(&b.cell))
                .then(a.slot.cmp(&b.slot))
        });
        extra.truncate(MAX_SETTLEMENTS.saturating_sub(n_prim));
        sites.extend(extra);
        // 5. catchments over the hard weights
        let hard_edges = |i: usize, out: &mut Vec<(u32, f64)>| {
            out.extend(s.nbr[i].iter().copied().zip(wh[i].iter().copied()))
        };
        let sources: Vec<(u32, u32)> = (0..n_prim).map(|i| (sites[i].cell, i as u32)).collect();
        let (cdist, catch_of, cparent) = dijkstra(n, &sources, f64::INFINITY, &hard_edges);
        // The bread of the townspeople comes over that land, and those who bring it eat of it: so many fewer live on it.
        let mut fed = vec![[(0.0, 0.0, 0.0); FED_TIERS]; n_prim];
        let kmd = |at: usize| tech(crate::tech::tier_at(at)).kmd;
        for i in (0..n).filter(|i| catch_of[*i] >= 0) {
            let inside = MEAN_WAY * math::sqrt(s.cell_area_km2(i)) * tf[i];
            let km = cdist[i] * t.kmd + inside;
            for (at, sum) in fed[catch_of[i] as usize].iter_mut().enumerate() {
                let b = boards[i][at];
                sum.0 += b.keeps;
                sum.1 += b.keeps * b.most;
                sum.2 += b.keeps * crate::power::eaten(at, km / kmd(at));
            }
        }
        // By tier: the most of the people that can live in the town, and the part of the food left by the way. A town grows by
        // what its tier wins over the one before and not at the price of people: the land keeps no fewer than it did.
        let fed: Vec<[(f64, f64); FED_TIERS]> = (fed.into_iter())
            .map(|tiers| {
                let mut before = 0.0;
                std::array::from_fn(|at| {
                    let (keeps, most, eaten) = tiers[at];
                    if !(keeps > 0.0) {
                        return (0.0, 1.0);
                    }
                    let way = eaten / keeps;
                    // To bring one need so many set out; where nothing is left of them there is no town.
                    let carts = if way < 1.0 { way / (1.0 - way) } else { 0.0 };
                    let mut town = town_fed(most / keeps, way);
                    if before > 0.0 && carts > 0.0 {
                        town = town.min((keeps / before - 1.0).max(0.0) / carts);
                    }
                    let live = tech(crate::tech::tier_at(at)).urban.min(town);
                    let left = 1.0 / (1.0 + live * carts);
                    before = keeps * left;
                    (town, left)
                })
            })
            .collect();
        for i in (0..n).filter(|i| catch_of[*i] >= 0) {
            for (b, (_, left)) in boards[i].iter_mut().zip(fed[catch_of[i] as usize]) {
                b.keeps *= left;
            }
            k[i] = boards[i][tier.index()].keeps;
        }
        let mut base = vec![0.0; n_prim];
        let mut land = vec![0.0; n_prim];
        for i in 0..n {
            if catch_of[i] >= 0 {
                base[catch_of[i] as usize] += k[i];
                if terr[i] {
                    land[catch_of[i] as usize] += s.cell_area_km2(i);
                }
            }
        }
        let mut wsum: BTreeMap<u32, f64> = BTreeMap::new();
        for st in &sites {
            *wsum.entry(st.cell).or_default() += st.weight;
        }
        let prim_of: BTreeMap<u32, usize> = (0..n_prim).map(|i| (sites[i].cell, i)).collect();
        for st in sites.iter_mut() {
            let (at, part) = (prim_of[&st.cell], st.weight / wsum[&st.cell]);
            st.ks = base[at] * part;
            st.km2 = land[at] * part;
            if let Some((town, _)) = fed[at].get(tier.index()) {
                st.town = *town;
            }
        }
        let sum_ks = math::sum_neumaier(sites.iter().map(|x| x.ks));
        let m = sites.len();
        // What wars and plagues leave of the people the land keeps.
        let fill = crate::hist::f0(tier.index());
        let harmonic: f64 = (0..m).map(|r| math::powf(r as f64 + 1.0, -0.85)).sum();
        let top = if m == 0 {
            0.0
        } else {
            (0.55 * t.max_city as f64).min(t.urban * sum_ks * fill / harmonic)
        };
        for (r, st) in sites.iter_mut().enumerate() {
            let size = top * math::powf(r as f64 + 1.0, -0.85) * (0.8 + 0.4 * h("uf", r as u64, 0));
            let f = (size / (fill * st.ks).max(1.0)).clamp(0.0005, 0.9);
            st.uf = f.min(st.town);
        }
        // 6. provinces
        let comp = |c: u32| {
            if sp.habitat == Habitat::Water {
                s.sea_id[c as usize]
            } else {
                s.land_id[c as usize]
            }
        };
        let n_target = ((n_prim as f64 / 6.0).round() as usize).max(1);
        let hab_km2: f64 = (0..n)
            .filter(|i| terr[*i])
            .map(|i| s.cell_area_km2(i))
            .sum();
        let spacing = 0.75 * math::sqrt(hab_km2 / n_target as f64);
        let mut seeds: Vec<usize> = Vec::new();
        let mut seen = BTreeSet::new();
        for i in 0..n_prim {
            if seen.insert(comp(sites[i].cell)) {
                seeds.push(i);
            }
        }
        for i in 0..n_prim {
            if seeds.len() >= n_target {
                break;
            }
            if !seeds.contains(&i)
                && seeds
                    .iter()
                    .all(|q| s.km(sites[*q].cell as usize, sites[i].cell as usize) >= spacing)
            {
                seeds.push(i);
            }
        }
        seeds.sort_unstable();
        let psrc: Vec<(u32, u32)> = seeds
            .iter()
            .enumerate()
            .map(|(p, i)| (sites[*i].cell, p as u32))
            .collect();
        let (_, plabel, _) = dijkstra(n, &psrc, f64::INFINITY, &hard_edges);
        let seed_cells: Vec<usize> = seeds.iter().map(|i| sites[*i].cell as usize).collect();
        let nearest_seed = |cell: u32| {
            seed_cells
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    s.km(*a.1, cell as usize)
                        .total_cmp(&s.km(*b.1, cell as usize))
                })
                .map_or(0, |x| x.0 as u32)
        };
        for i in 0..sites.len() {
            let c = sites[i].cell;
            sites[i].prov = if plabel[c as usize] >= 0 {
                plabel[c as usize] as u32
            } else {
                nearest_seed(c)
            };
        }
        let pcell: Vec<i32> = (0..n)
            .map(|i| {
                if catch_of[i] >= 0 {
                    sites[catch_of[i] as usize].prov as i32
                } else {
                    -1
                }
            })
            .collect();
        let np = seeds.len();
        let mut provs: Vec<Prov> = (0..np)
            .map(|_| Prov {
                main: 0,
                sites: Vec::new(),
                k: 0.0,
                keeps: [0.0; TIERS],
                most: [0.0; TIERS],
                cells: Vec::new(),
                area_km2: 0.0,
                lang: 0,
                faith: 0,
            })
            .collect();
        for (i, st) in sites.iter().enumerate() {
            provs[st.prov as usize].sites.push(i as u32);
            provs[st.prov as usize].k += st.ks;
        }
        for i in 0..n {
            if terr[i] && pcell[i] >= 0 {
                provs[pcell[i] as usize].cells.push(i as u32);
                provs[pcell[i] as usize].area_km2 += s.cell_area_km2(i);
            }
            // A cell lies in the province of its settlement, by which its food is counted.
            if pcell[i] >= 0 {
                let pr = &mut provs[pcell[i] as usize];
                for (tier, b) in boards[i].iter().enumerate() {
                    pr.keeps[tier] += b.keeps;
                    pr.most[tier] += b.keeps * b.most;
                }
            }
        }
        for pr in &mut provs {
            for (m, k) in pr.most.iter_mut().zip(pr.keeps) {
                *m = if k > 0.0 { *m / k } else { 0.0 };
            }
        }
        for (p, pr) in provs.iter_mut().enumerate() {
            pr.sites.sort_by(|a, b| {
                sites[*b as usize]
                    .score
                    .total_cmp(&sites[*a as usize].score)
                    .then(a.cmp(b))
            });
            pr.main = pr.sites.first().copied().unwrap_or(seeds[p] as u32);
        }
        // adjacency: land contact + straits
        let passable = |i: usize| {
            if sp.habitat == Habitat::Water {
                s.sea[i] || s.lake[i]
            } else {
                !s.sea[i]
            }
        };
        let mut contact: BTreeMap<(u32, u32), (f64, bool)> = BTreeMap::new();
        let mut link = |a: i32, b: i32, x: f64, wet: bool| {
            if a >= 0 && b >= 0 && a != b {
                let key = (a.min(b) as u32, a.max(b) as u32);
                let e = contact.entry(key).or_insert((f64::INFINITY, false));
                if x < e.0 {
                    *e = (x, wet);
                }
            }
        };
        for i in 0..n {
            if !passable(i) {
                continue;
            }
            for (slot, j) in s.nbr[i].iter().enumerate() {
                if passable(*j as usize) && i < *j as usize {
                    link(pcell[i], pcell[*j as usize], w[i][slot], false);
                }
            }
        }
        if sp.habitat == Habitat::Land {
            let limit = t.reach_km * math::sqrt(t.sea);
            let coast: Vec<(u32, u32)> = (0..n)
                .filter(|i| {
                    !s.sea[*i] && pcell[*i] >= 0 && s.nbr[*i].iter().any(|j| s.sea[*j as usize])
                })
                .map(|i| (i as u32, pcell[i] as u32))
                .collect();
            let sea_edges = |i: usize, out: &mut Vec<(u32, f64)>| {
                out.extend(
                    s.nbr[i]
                        .iter()
                        .filter(|j| s.sea[**j as usize])
                        .map(|j| (*j, s.km(i, *j as usize))),
                )
            };
            let (sd, sl, _) = dijkstra(n, &coast, limit + 2.0 * s.radius_km * 0.2, &sea_edges);
            let step = if n > 0 {
                s.radius_km * math::sqrt(4.0 * std::f64::consts::PI / n as f64)
            } else {
                0.0
            };
            for i in (0..n).filter(|i| s.sea[*i] && sl[*i] >= 0) {
                for j in s.nbr[i].iter().map(|j| *j as usize) {
                    let (other, km) = if s.sea[j] {
                        (sl[j], sd[i] + sd[j] + s.km(i, j))
                    } else {
                        (pcell[j], sd[i] + s.km(i, j))
                    };
                    let width = km - step;
                    if other >= 0 && other != sl[i] && width <= limit {
                        link(sl[i], other, km / t.kmd / t.sea.max(0.03), true);
                    }
                }
            }
        }
        let mut padj: Vec<Vec<(u32, f64)>> = vec![Vec::new(); np];
        let mut straits = BTreeMap::new();
        for ((a, b), (cw, wet)) in &contact {
            let (ma, mb) = (
                sites[provs[*a as usize].main as usize].cell as usize,
                sites[provs[*b as usize].main as usize].cell as usize,
            );
            let days = s.km(ma, mb) / t.kmd + 2.0 * cw;
            if *wet {
                straits.insert((*a, *b), 2.0 * cw / days.max(1e-9));
            }
            padj[*a as usize].push((*b, days));
            padj[*b as usize].push((*a, days));
        }
        for row in padj.iter_mut() {
            row.sort_by_key(|x| x.0);
        }
        // 7. roads
        let mut best: BTreeMap<(u32, u32), (f64, u32, u32)> = BTreeMap::new();
        for i in 0..n {
            for (slot, j) in s.nbr[i].iter().enumerate() {
                let j = *j as usize;
                let (a, b) = (catch_of[i], catch_of[j]);
                if a >= 0 && b >= 0 && a < b {
                    let total = cdist[i] + w[i][slot] + cdist[j];
                    let e = best
                        .entry((a as u32, b as u32))
                        .or_insert((f64::INFINITY, 0, 0));
                    if total < e.0 {
                        *e = (total, i as u32, j as u32);
                    }
                }
            }
        }
        let mut links: Vec<((u32, u32), (f64, u32, u32))> = best.into_iter().collect();
        links.sort_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then(a.0.cmp(&b.0)));
        let cap = 30.0 + 2500.0 / t.kmd;
        let mut dsu: Vec<usize> = (0..n_prim).collect();
        fn find(d: &mut [usize], mut x: usize) -> usize {
            while d[x] != x {
                d[x] = d[d[x]];
                x = d[x];
            }
            x
        }
        let mut chosen: Vec<usize> = Vec::new();
        let mut spare: Vec<usize> = Vec::new();
        for (li, ((a, b), (total, _, _))) in links.iter().enumerate() {
            let (ra, rb) = (find(&mut dsu, *a as usize), find(&mut dsu, *b as usize));
            if ra != rb && *total < 6.0 * cap {
                dsu[ra] = rb;
                chosen.push(li);
            } else if ra == rb && *total < cap {
                spare.push(li);
            }
        }
        let n_tree = chosen.len();
        chosen.extend(spare.into_iter().take((n_tree / 6).max(1)));
        let chain = |mut c: i32| {
            let mut v = Vec::new();
            while c >= 0 {
                v.push(c as u32);
                c = cparent[c as usize];
            }
            v
        };
        let mut roads = Vec::new();
        for li in chosen {
            let ((a, b), (total, i, j)) = links[li];
            let mut cells = chain(i as i32);
            cells.reverse();
            cells.extend(chain(j as i32));
            let seas = cells.iter().filter(|c| s.sea[**c as usize]).count();
            let kind = match sp.habitat {
                Habitat::Water => RoadKind::Current,
                Habitat::Underground => RoadKind::Tunnel,
                Habitat::Land if seas == 0 => RoadKind::Road,
                Habitat::Land if seas + 2 >= cells.len() => RoadKind::SeaLane,
                Habitat::Land => RoadKind::Mixed,
            };
            let (mut km, mut wet_km) = (0.0, 0.0);
            for p in cells.windows(2) {
                let (i, j) = (p[0] as usize, p[1] as usize);
                let d = s.km(i, j);
                km += d;
                if boats(s, i, j) {
                    wet_km += d;
                }
            }
            let by_water = if km > 0.0 { wet_km / km } else { 0.0 };
            sites[a as usize].roads += 1;
            sites[b as usize].roads += 1;
            roads.push(Road {
                a,
                b,
                days: total,
                km,
                kind,
                by_water,
                cells,
            });
        }
        for st in sites.iter_mut().filter(|x| x.roads >= 3) {
            st.reasons.push(Reason::Trade);
            st.uf = (st.uf * 1.35).clamp(0.002, 0.9).min(st.town);
        }
        // 8. cultures
        let shuffled = |name: &'static str| {
            let mut v: Vec<u32> = (0..np as u32).collect();
            v.sort_by(|a, b| {
                stream(seed, DOM_CULTURE)
                    .unit((name, *a))
                    .total_cmp(&stream(seed, DOM_CULTURE).unit((name, *b)))
                    .then(a.cmp(b))
            });
            v
        };
        let grow = |seeds: &[u32]| {
            let src: Vec<(u32, u32)> = seeds
                .iter()
                .enumerate()
                .map(|(k, p)| (*p, k as u32))
                .collect();
            let (_, label, _) = dijkstra(np, &src, f64::INFINITY, &|p, out| {
                out.extend(padj[p].iter().copied())
            });
            label
        };
        let nl = ((np as f64 / 9.0).round() as usize).max(1).min(np.max(1));
        let nf = ((np as f64 / 22.0).round() as usize).max(1).min(np.max(1));
        let lang_seeds: Vec<u32> = shuffled("lang").into_iter().take(nl).collect();
        let faith_seeds: Vec<u32> = shuffled("faith").into_iter().take(nf).collect();
        let (ll, fl) = (grow(&lang_seeds), grow(&faith_seeds));
        // Provinces no seed reaches (islands) speak their own tongue: label by the nearest seed in id space.
        for p in 0..np {
            provs[p].lang = if ll[p] >= 0 {
                ll[p] as u32
            } else {
                (p % nl) as u32
            };
            provs[p].faith = if fl[p] >= 0 {
                fl[p] as u32
            } else {
                (p % nf) as u32
            };
        }
        let faiths = (0..nf)
            .map(|f| ((stream(seed, DOM_CULTURE).unit(("kind", f as u32)) * 7.0) as u8).min(6))
            .collect();
        // 9. who comes where
        let mut heads = vec![0.0; np];
        for (p, k) in pcell.iter().zip(&k).filter(|(p, _)| **p >= 0) {
            heads[*p as usize] += k;
        }
        let ways = |i: usize, out: &mut Vec<(u32, f64)>| {
            out.extend(s.nbr[i].iter().copied().zip(w[i].iter().copied()))
        };
        let in_time = 0.5 * crate::power::rules().season_d;
        let comes_to = |cell: u32| -> Vec<Near> {
            let days = dijkstra(n, &[(cell, 0)], in_time, &ways).0;
            let mut row: BTreeMap<u32, Near> = BTreeMap::new();
            for (i, d) in days.into_iter().enumerate() {
                if !(d < in_time && pcell[i] >= 0 && k[i] > 0.0) {
                    continue;
                }
                let p = pcell[i] as u32;
                // Those of the cell itself stand around the place.
                let d = if i == cell as usize {
                    MEAN_WAY * math::sqrt(s.cell_area_km2(i)) * tf[i] / t.kmd
                } else {
                    d
                };
                let part = k[i] / heads[p as usize];
                let x = row.entry(p).or_insert(Near {
                    prov: p,
                    part: 0.0,
                    days: 0.0,
                    worth: [0.0; FED_TIERS],
                });
                x.part += part;
                x.days += part * d;
                for (tier, worth) in x.worth.iter_mut().enumerate() {
                    *worth += part * crate::power::at_hand(tier, d);
                }
            }
            let mean = |x: Near| Near {
                days: x.days / x.part,
                ..x
            };
            row.into_values().map(mean).collect()
        };
        let mut at: BTreeMap<u32, Vec<Near>> = BTreeMap::new();
        for x in &sites {
            at.entry(x.cell).or_insert_with(|| comes_to(x.cell));
        }
        let near = sites.iter().map(|x| at[&x.cell].clone()).collect();
        PolityGeo {
            near,
            tier,
            k,
            terr,
            sites,
            catch_of,
            pcell,
            provs,
            padj,
            straits,
            roads,
            n_langs: nl as u32,
            faiths,
            sum_ks,
            guests: Vec::new(),
            told: None,
        }
    }

    /// \[NEW\] The kind of a faith, index into [`FAITH_KINDS`]. One that parted from another has its number and some times as
    /// many as there were (`hist::ToldFaith`).
    pub fn faith_kind(&self, faith: u32) -> u8 {
        let n = self.faiths.len() as u32;
        let known = faith
            .checked_rem(n)
            .and_then(|f| self.faiths.get(f as usize));
        known.copied().unwrap_or(0)
    }

    /// \[NEW\] The same map with what its people have come to speak and to tell.
    pub fn telling(&self, told: crate::tales::Told) -> PolityGeo {
        let mut g = self.clone();
        for ((pr, lang), faith) in g.provs.iter_mut().zip(&told.lang).zip(&told.faith) {
            (pr.lang, pr.faith) = (*lang, *faith);
        }
        g.n_langs = told.lang.iter().max().map_or(0, |l| l + 1);
        let kind = |c: &we_contracts::polity::Creed| FAITH_KINDS.iter().position(|k| *k == c.kind);
        g.faiths = (told.lore.creeds.iter())
            .map(|c| kind(c).unwrap_or(0) as u8)
            .collect();
        g.told = Some(told);
        g
    }

    /// \[NEW\] The map with the speech and the faiths that the rulers of a history have brought to its provinces since. Where
    /// nobody knows what was told nothing changes.
    pub fn ruled(self: Arc<Self>, hist: &crate::hist::Hist) -> Arc<PolityGeo> {
        if self.told.is_none() {
            return self;
        }
        let mut g = PolityGeo::clone(&self);
        for (pr, h) in g.provs.iter_mut().zip(&hist.prov) {
            pr.faith = u32::try_from(h.fa).unwrap_or(pr.faith);
            pr.lang = h.speech;
        }
        Arc::new(g)
    }

    /// The townspeople of a settlement of so many, `most` of them at most. `seat`: for a capital, how far it has grown into one
    /// (0..1), and the needs a year that the lands that obey it bring to its gates: a court is as large as its bread.
    pub fn townspeople(&self, i: usize, people: u64, seat: Option<(f64, f64)>, most: u64) -> u64 {
        let st = &self.sites[i];
        let mut f = st.uf;
        if let Some((grown, sent)) = seat {
            f += ((2.2 * f + 0.05).clamp(0.0, 0.85) - f) * grown.clamp(0.0, 1.0);
            f = f.min(st.town + sent.max(0.0) / (people as f64).max(1.0));
        }
        people.min(math::round_half_even((people as f64 * f).min(most as f64)) as u64)
    }

    pub fn has_sites(&self) -> bool {
        !self.sites.is_empty()
    }
}

/// \[NEW\] A made-up land for tests of what stands on it: every km2 that can be lived on feeds alike.
pub mod fixtures {
    use super::*;

    /// People on a km2 by tier.
    pub const EVEN_KM2: [f64; FED_TIERS] = [1.0, 4.0, 10.0, 20.0, 30.0];

    #[derive(Debug)]
    pub struct EvenFood;

    impl FoodTest for EvenFood {
        fn ways(&self, _: SpeciesId, _: u32, _: f64) -> [Board; WAYS] {
            std::array::from_fn(|w| Board {
                keeps: if w == 0 { 0.05 } else { EVEN_KM2[w - 1] },
                most: 1.6,
            })
        }
    }

    /// The land of the Earth, 1e8 km2 of it, were it all alike, and a sixth less in its cold times.
    pub fn even_land() -> Land {
        let km2 = 1.0e8;
        let at = |part: f64| {
            EvenFood.ways(SpeciesId(0), 0, 0.0).map(|b| Feeds {
                keeps: b.keeps * km2 * part,
                most: b.most,
                near: 1.0 / km2,
            })
        };
        Land {
            warm: at(1.0),
            cold: at(5.0 / 6.0),
        }
    }

    pub const EVEN: Outside = Outside {
        climate: None,
        food: Some(&EvenFood),
        gathers: false,
    };
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn geo(tier: TechTier) -> (Surface, PolityGeo) {
        let s = crate::surface::tests::earth_surface();
        let g = PolityGeo::build(&s, 5, &Species::human(), tier, fixtures::EVEN);
        (s, g)
    }

    /// A town eats what the others have over, less what the way takes; its people live on the land they are counted for.
    #[test]
    fn a_town_is_as_large_as_its_bread() {
        assert_eq!(town_fed(0.9, 0.0), 0.0);
        assert_eq!(town_fed(1.5, 1.0), 0.0);
        assert!((town_fed(1.5, 0.0) - 1.0 / 3.0).abs() < 1e-12);
        let (s, g) = geo(TechTier::Bronze);
        let mut land = 0.0;
        for x in &g.sites {
            assert!(x.uf <= x.town && x.town < town_fed(1.6, 0.0), "{x:?}");
            land += x.km2;
        }
        let caught = (0..s.n).filter(|i| g.terr[*i] && g.catch_of[*i] >= 0);
        let all: f64 = caught.map(|i| s.cell_area_km2(i)).sum();
        assert!((land - all).abs() < 1e-6 * all, "{land} of {all}");
        // No lands that obey: no larger than its own bread allows.
        let i = (g.sites.iter()).position(|x| x.ks > 1000.0).unwrap();
        let most = (1000.0 * g.sites[i].town).round() as u64;
        assert!(g.townspeople(i, 1000, Some((1.0, 0.0)), u64::MAX) <= most);
        assert!(g.townspeople(i, 1000, Some((1.0, 1e9)), u64::MAX) <= 1000);
    }

    /// Nobody forgets how his fathers lived: where a new way wins little over the old one, the towns of its age take no people
    /// from the land, and poor land under machines keeps those whom its fields kept. Yet a town stands there.
    #[test]
    fn a_later_age_keeps_no_fewer_people() {
        #[derive(Debug)]
        struct Hardly;
        impl FoodTest for Hardly {
            fn ways(&self, _: SpeciesId, cell: u32, _: f64) -> [Board; WAYS] {
                // Every other cell feeds more than any machine.
                let good = if cell % 2 == 0 { 400.0 } else { 10.0 };
                std::array::from_fn(|w| Board {
                    keeps: good * (1.0 + 0.001 * w as f64),
                    most: 1.6,
                })
            }
        }
        let s = crate::surface::tests::earth_surface();
        let out = Outside {
            food: Some(&Hardly),
            ..fixtures::EVEN
        };
        for tier in [TechTier::Medieval, TechTier::Industrial] {
            let g = PolityGeo::build(&s, 5, &Species::human(), tier, out);
            for p in &g.provs {
                let grows = |w: &[f64]| w[1] >= w[0] * (1.0 - 1e-12);
                assert!(p.keeps.windows(2).all(grows), "{:?}", p.keeps);
            }
            assert!(g.sites.iter().any(|x| x.uf > 0.01));
        }
    }

    /// Whoever lives at the border is near a place beyond it, however far the chief place of his province is; the farther a
    /// people lies, the less it is worth there, and nobody counts who would not be home again within the season.
    #[test]
    fn those_come_to_a_place_who_live_near_it() {
        let (_, g) = geo(TechTier::Medieval);
        let in_time = 0.5 * crate::power::rules().season_d;
        let at = TechTier::Medieval.index();
        assert_eq!(g.near.len(), g.sites.len());
        let (mut beside, mut by_part) = (0, 0);
        for (site, row) in g.sites.iter().zip(&g.near) {
            assert!(row.windows(2).all(|x| x[0].prov < x[1].prov));
            let of = |p: u32| row.iter().find(|x| x.prov == p);
            let own = of(site.prov).expect("those who live there");
            for x in row {
                assert!(
                    x.part > 0.0 && x.part < 1.0 + 1e-9 && x.days < in_time,
                    "{x:?}"
                );
                // The worth falls ever slower with the way, so that of a crowd is no less than at its mean way, and no more than
                // that of men who are there already.
                let mean = x.part * crate::power::at_hand(at, x.days);
                assert!(
                    x.worth(at) >= mean * (1.0 - 1e-9) && x.worth(at) < x.part,
                    "{x:?}"
                );
                by_part += usize::from(x.prov != site.prov && x.part < 1.0 - 1e-9);
            }
            assert!(own.days < in_time);
        }
        // Between neighbours somebody gets to some place of the other.
        for (p, row) in g.padj.iter().enumerate() {
            for (q, _) in row {
                let sites = g.provs[*q as usize].sites.iter();
                let mut rows = sites.flat_map(|i| &g.near[*i as usize]);
                beside += usize::from(rows.any(|x| x.prov == p as u32));
            }
        }
        let pairs: usize = g.padj.iter().map(Vec::len).sum();
        assert!(beside * 100 >= pairs * 95, "{beside} of {pairs}");
        // And by far the most have a place of the other nearer to them than the chief one.
        let nearer = (g.padj.iter().enumerate())
            .flat_map(|(p, row)| row.iter().map(move |(q, _)| (p as u32, *q as usize)))
            .filter(|(p, q)| {
                let to = |i: u32| {
                    let row = g.near[i as usize].iter();
                    (row.filter(|x| x.prov == *p)).fold(f64::INFINITY, |_, x| x.days)
                };
                let chief = to(g.provs[*q].main);
                g.provs[*q].sites.iter().any(|i| to(*i) < chief)
            })
            .count();
        assert!(nearer * 100 >= pairs * 80, "{nearer} of {pairs}");
        assert!(by_part > 0, "a far people comes in part");
    }

    #[test]
    fn earth_medieval_geo() {
        let (s, g) = geo(TechTier::Medieval);
        assert_eq!(
            g,
            PolityGeo::build(&s, 5, &Species::human(), TechTier::Medieval, fixtures::EVEN)
        );
        assert!(g.sites.len() > 50 && g.sites.len() <= MAX_SETTLEMENTS);
        assert!(g
            .sites
            .iter()
            .all(|x| !s.sea[x.cell as usize] && x.ks >= 0.0 && (0.0005..=0.9).contains(&x.uf)));
        let ksum: f64 = g.k.iter().sum();
        assert!(
            (g.sum_ks - ksum).abs() <= 1e-6 * ksum,
            "all capacity lands in a catchment: {} vs {ksum}",
            g.sum_ks
        );
        for p in &g.provs {
            let at = TechTier::Medieval.index();
            assert!((p.keeps[at] - p.k).abs() <= 1e-6 * p.k.max(1.0));
            assert!(p.keeps.windows(2).all(|w| w[0] <= w[1]));
        }
        // Primary ids come first and in score order; ids are unique.
        let prim = g.sites.iter().take_while(|x| x.primary).count();
        assert!(g.sites[prim..].iter().all(|x| !x.primary));
        assert!(g.sites[..prim].windows(2).all(|w| w[0].score >= w[1].score));
        let ids: BTreeSet<(u32, u16)> = g.sites.iter().map(|x| (x.cell, x.slot)).collect();
        assert_eq!(ids.len(), g.sites.len());
        // Provinces partition the settlements; adjacency is symmetric and sorted.
        assert_eq!(
            g.provs.iter().map(|p| p.sites.len()).sum::<usize>(),
            g.sites.len()
        );
        assert!(g.provs.iter().all(|p| !p.sites.is_empty()
            && p.lang < g.n_langs
            && (p.faith as usize) < g.faiths.len()));
        for (p, row) in g.padj.iter().enumerate() {
            assert!(row.windows(2).all(|w| w[0].0 < w[1].0));
            for (q, d) in row {
                assert!(
                    *d > 0.0
                        && g.padj[*q as usize]
                            .iter()
                            .any(|x| x.0 == p as u32 && x.1 == *d)
                );
            }
        }
        assert!(!g.roads.is_empty() && g.roads.iter().all(|r| r.km > 0.0 && r.cells.len() >= 2));
        // More food per km2 means more people.
        let (_, m) = geo(TechTier::Modern);
        assert!(m.sum_ks > g.sum_ks);
    }

    /// Land is settled where its own air can be breathed: with oxygen just above the need at sea level a
    /// heavy planet loses its highlands, a light one keeps them.
    #[test]
    fn thin_air_closes_the_highlands() {
        use we_contracts::world::PlanetConditions;
        let h = crate::engine::tests::handle();
        let c = PlanetConditions {
            o2_bar: 0.105,
            ..crate::engine::tests::conditions(&h)
        };
        let build = |gravity_g: f64| {
            let s = Surface::from_handle(
                &h,
                &PlanetConditions {
                    gravity_g,
                    ..c.clone()
                },
            )
            .unwrap();
            let g = PolityGeo::build(&s, 5, &Species::human(), TechTier::Medieval, fixtures::EVEN);
            (s, g)
        };
        let ((hs, heavy), (_, light)) = (build(2.0), build(0.05));
        let settled = |g: &PolityGeo| g.k.iter().filter(|k| **k > 0.0).count();
        assert!(
            settled(&heavy) > 0 && settled(&heavy) < settled(&light),
            "{} vs {}",
            settled(&heavy),
            settled(&light)
        );
        assert!((0..hs.n)
            .all(|i| heavy.k[i] == 0.0 || hs.cell_o2_bar[i] >= Species::human().o2_min_bar));
    }

    /// A planet of the Earth's size with land of one biome east of the zero meridian and sea west of it.
    pub(crate) struct Shore(pub(crate) &'static str);

    impl PlanetHandle for Shore {
        fn card(&self) -> we_contracts::world::PlanetCard {
            we_contracts::world::PlanetCard {
                radius_m: 6_371_000.0,
                ..PlanetHandle::card(&crate::engine::tests::handle())
            }
        }
        fn cell(&self, _: we_core::id::CellId) -> Option<we_contracts::world::CellInfo> {
            None
        }
        fn nearest(&self, _: f64, _: f64) -> we_core::id::CellId {
            we_core::id::CellId(0)
        }
        fn sample(&self, lat: f64, lon: f64) -> we_contracts::world::SurfaceSample {
            let land = lon >= 0.0;
            we_contracts::world::SurfaceSample {
                at: we_core::geo::GeoPoint::new(lat, lon).unwrap(),
                cell: we_core::id::CellId(0),
                elev_m: if land { 20.0 } else { -20.0 },
                is_land: land,
                biome: we_contracts::keys::BiomeKey::new(if land { self.0 } else { "ocean" })
                    .unwrap(),
                t_mean_c: 10.0,
                slope_deg: 0.0,
                lake_depth_m: None,
                river_q_m3s: None,
            }
        }
        fn refine(
            &self,
            _: f64,
            _: f64,
            _: we_contracts::world::RefineLevel,
            _: u32,
        ) -> we_contracts::world::RefinedPatch {
            unreachable!("the ground asks for samples only")
        }
        fn columns(&self) -> we_contracts::world::PlanetColumns {
            unreachable!("the ground asks for samples only")
        }
        fn fingerprint(&self) -> we_core::canon::Hash128 {
            we_core::canon::hash128(self.0.as_bytes())
        }
    }

    #[test]
    fn ground_follows_the_land_within_a_walk() {
        use Ground::{Field, Game, Pasture, Water};
        // On the equator a degree of longitude is 111.195 km.
        let at = |biome: &'static str, km: f64, reasons: &[Reason]| {
            ground_at(&Shore(biome), 0.0, km / 111.195, reasons)
                .into_iter()
                .collect::<Vec<_>>()
        };
        assert_eq!(at("grassland", 154.0, &[]), vec![Field, Pasture, Game]);
        assert_eq!(
            at("grassland", 154.0, &[Reason::Harbor]),
            vec![Field, Pasture, Game],
            "a harbour of the map 154 km off"
        );
        assert_eq!(
            at("grassland", 154.0, &[Reason::River]),
            vec![Field, Pasture, Game, Water]
        );
        assert_eq!(at("grassland", 2.0, &[]), vec![Field, Pasture, Game, Water]);
        assert_eq!(
            at("grassland", 5.0, &[]),
            vec![Field, Pasture, Game],
            "more than a walk"
        );
        assert!(at("ice_sheet", 154.0, &[]).is_empty());
        assert!(
            at("ice_sheet", 154.0, &[Reason::River]).is_empty(),
            "a frozen river"
        );
        assert!(at("no_such_biome", 154.0, &[]).is_empty());
    }

    /// The settlements of a cell stand apart, each on the land of the cell it belongs to.
    #[test]
    fn every_settlement_has_a_place_of_its_own() {
        let h = crate::engine::tests::handle();
        let (s, g) = geo(TechTier::Medieval);
        assert!(
            g.sites.iter().any(|x| x.slot > 0),
            "the map has cells with several settlements"
        );
        let mut seen = BTreeSet::new();
        for x in &g.sites {
            let (lat, lon) = x.lat_lon(&s, 5);
            assert_eq!(
                PlanetHandle::nearest(&h, lat, lon).0,
                x.cell,
                "slot {} at {lat}, {lon}",
                x.slot
            );
            assert!(
                seen.insert((lat.to_bits(), lon.to_bits())),
                "two settlements at {lat}, {lon}"
            );
            assert_eq!(x.lat_lon(&s, 5), (lat, lon));
            if x.slot == 0 {
                let i = x.cell as usize;
                assert_eq!((lat, lon), s.stand[i].unwrap_or((s.lat[i], s.lon[i])));
            }
        }
    }

    #[test]
    fn other_habitats() {
        let s = crate::surface::tests::earth_surface();
        let w = PolityGeo::build(&s, 5, &Species::aquatic(), TechTier::Bronze, fixtures::EVEN);
        assert!(
            w.has_sites()
                && w.sites
                    .iter()
                    .all(|x| s.sea[x.cell as usize] || s.lake[x.cell as usize])
        );
        assert!(w.roads.iter().all(|r| r.kind == RoadKind::Current));
        let c = PolityGeo::build(&s, 5, &Species::cave(), TechTier::Bronze, fixtures::EVEN);
        assert!(c.sites.iter().all(|x| !s.sea[x.cell as usize]));
    }
}
