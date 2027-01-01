//! Settlement place graph (s09 3.1): geometry helpers, grid helpers, which public places exist, buildings
//! and fronts, dwelling interiors, work places, field and water, the street mesh, wild places, and graph
//! queries with a defined shortest-path tie-break.
//!
//! Every place is keyed by its natural s09 key ("street.home", "bld.s12.h7.f3.hall", "pub.shop") which is
//! stored in 'Place.key' and from which the id is derived ('ids::Keyer'). 'Place.name' is a display name and
//! this generator gives none. Rooms carry 'parent' = the entry place of their dwelling, and the entry of a
//! dwelling in a building carries 'parent' = the stairs of the building (DECISIONS 61; the contract requires
//! parents to be places of the graph, and the Python base id is not a place).

use crate::consts::{
    settlement_area_km2, settlement_kind, SettlementKind, Tile, AREA_KM2, CELL_M, GRID,
};
use crate::error::{SpaceError, SpaceResult};
use crate::ids::Keyer;
use crate::transport::{modes_at, TransportMode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use we_contracts::config::SpaceConfig;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{BiomeKey, DoorId, PropKey};
use we_contracts::scales::FastenerKind;
use we_contracts::scales::{DoorKind, DoorState, Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Address, Door, Fastener, Link, Place, PlaceGraph};
use we_core::id::{ActorId, PersonId, PlaceId, PlanetId, SiteId, WorldSeed};
use we_core::math;
use we_environ::dwelling::{area_per_person_m2, AreaKey, Build, HousingClass};

// ---------------------------------------------------------------- 3.1.1 geometry

/// Standing area per person of a dense queue without contact, m2 (Fruin 1971 *Pedestrian Planning and
/// Design*: 0.3-0.65 m2, midpoint 0.5).
pub const STANDING_M2: f64 = 0.5;

/// capacity_of(area) = max(1, floor(area / 0.5)); None for no area.
pub fn capacity_of(area_m2: Option<f64>) -> Option<u32> {
    let a = area_m2.filter(|a| a.is_finite() && *a >= 0.0)?;
    Some(((a / STANDING_M2).floor() as u32).max(1))
}

/// Mean distance between two random points of the settlement disc, m: R = sqrt(area/pi) 1000,
/// mean = 128 R / (45 pi) (geometric probability). 20 000 people -> 2312.97 m.
pub fn mean_city_trip_m(people: i64) -> f64 {
    let area = settlement_area_km2(people as f64);
    let r = (area / math::PI).sqrt() * 1000.0;
    128.0 * r / (45.0 * math::PI)
}

/// Half side of a square room of the given area (centre to wall), m.
pub fn half_side(area_m2: Option<f64>) -> Option<f64> {
    area_m2
        .filter(|a| a.is_finite() && *a >= 0.0)
        .map(|a| 0.5 * a.sqrt())
}

// ---------------------------------------------------------------- 3.1.2 grid helpers

/// A cell (x east, y north) of the 41 x 41 scene grid.
pub type CellXy = (usize, usize);

/// Centre cell (GRID // 2, GRID // 2) = (20, 20).
pub const CENTRE: CellXy = (GRID / 2, GRID / 2);

fn tile_at(tiles: &[Vec<Tile>], c: CellXy) -> Option<Tile> {
    tiles.get(c.1).and_then(|r| r.get(c.0)).copied()
}

fn nbrs(c: CellXy, w: usize, h: usize) -> impl Iterator<Item = CellXy> {
    let (x, y) = (c.0 as i64, c.1 as i64);
    [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
        .into_iter()
        .filter(move |(a, b)| *a >= 0 && *b >= 0 && (*a as usize) < w && (*b as usize) < h)
        .map(|(a, b)| (a as usize, b as usize))
}

fn dims(tiles: &[Vec<Tile>]) -> (usize, usize) {
    (tiles.first().map_or(0, Vec::len), tiles.len())
}

/// BFS path (4-neighbourhood, neighbour order (x+1,y),(x-1,y),(x,y+1),(x,y-1)) from a to b stepping only
/// onto cells passable for the medium; the target itself may be impassable. Inclusive cell list.
pub fn cell_path(
    tiles: &[Vec<Tile>],
    a: CellXy,
    b: CellXy,
    medium: we_environ::consts::Medium,
) -> Option<Vec<CellXy>> {
    let (w, h) = dims(tiles);
    if a.0 >= w || a.1 >= h || b.0 >= w || b.1 >= h {
        return None;
    }
    if a == b {
        return Some(vec![a]);
    }
    let mut prev: BTreeMap<CellXy, CellXy> = BTreeMap::new();
    let mut q = VecDeque::new();
    let mut seen = BTreeSet::new();
    seen.insert(a);
    q.push_back(a);
    while let Some(c) = q.pop_front() {
        for n in nbrs(c, w, h) {
            if seen.contains(&n) {
                continue;
            }
            let ok = n == b || tile_at(tiles, n).is_some_and(|t| t.passable(medium));
            if !ok {
                continue;
            }
            seen.insert(n);
            prev.insert(n, c);
            if n == b {
                let mut path = vec![b];
                let mut cur = b;
                while let Some(p) = prev.get(&cur) {
                    path.push(*p);
                    cur = *p;
                }
                path.reverse();
                return Some(path);
            }
            q.push_back(n);
        }
    }
    None
}

/// Metres of a cell path: (len - 1) CELL_M.
pub fn cell_metres(path: &[CellXy]) -> f64 {
    path.len().saturating_sub(1) as f64 * CELL_M
}

/// Connected 4-neighbour components of one tile, scanned row-major (y outer, x inner), cells in BFS order.
pub fn components(tiles: &[Vec<Tile>], mark: Tile) -> Vec<Vec<CellXy>> {
    let (w, h) = dims(tiles);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if seen.contains(&(x, y)) || tile_at(tiles, (x, y)) != Some(mark) {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            seen.insert((x, y));
            q.push_back((x, y));
            while let Some(c) = q.pop_front() {
                comp.push(c);
                for n in nbrs(c, w, h) {
                    if !seen.contains(&n) && tile_at(tiles, n) == Some(mark) {
                        seen.insert(n);
                        q.push_back(n);
                    }
                }
            }
            out.push(comp);
        }
    }
    out
}

/// \[NEW\] How many steps every cell lies from `from` for the medium. A cell it cannot pass is reached and goes no further, as
/// the target of [`cell_path`]; what is not in the answer cannot be reached.
pub fn steps_from(
    tiles: &[Vec<Tile>],
    from: CellXy,
    medium: we_environ::consts::Medium,
) -> BTreeMap<CellXy, u32> {
    let (w, h) = dims(tiles);
    let mut out = BTreeMap::from([(from, 0)]);
    let mut q = VecDeque::from([(from, 0)]);
    while let Some((c, n)) = q.pop_front() {
        if c != from && !tile_at(tiles, c).is_some_and(|t| t.passable(medium)) {
            continue;
        }
        for next in nbrs(c, w, h) {
            if let std::collections::btree_map::Entry::Vacant(e) = out.entry(next) {
                e.insert(n + 1);
                q.push_back((next, n + 1));
            }
        }
    }
    out
}

pub(crate) fn centre_key(c: CellXy) -> (usize, usize, usize) {
    (c.0.abs_diff(CENTRE.0) + c.1.abs_diff(CENTRE.1), c.1, c.0)
}

/// Front cell of a building: over the 4-neighbours of its cells, tier [Street] first, then [Yard, Open];
/// minimal (manhattan to centre, y, x). None if no tier hits.
pub fn front(tiles: &[Vec<Tile>], comp: &[CellXy]) -> Option<CellXy> {
    let (w, h) = dims(tiles);
    let tiers: [&[Tile]; 2] = [&[Tile::Street], &[Tile::Yard, Tile::Open]];
    for tier in tiers {
        let best = comp
            .iter()
            .flat_map(|c| nbrs(*c, w, h))
            .filter(|n| tile_at(tiles, *n).is_some_and(|t| tier.contains(&t)))
            .min_by_key(|n| centre_key(*n));
        if best.is_some() {
            return best;
        }
    }
    None
}

/// Nearest cell to the centre with a tile in 'marks': minimal (manhattan, y, x).
pub fn nearest(tiles: &[Vec<Tile>], marks: &[Tile]) -> Option<CellXy> {
    let (w, h) = dims(tiles);
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|c| tile_at(tiles, *c).is_some_and(|t| marks.contains(&t)))
        .min_by_key(|c| centre_key(*c))
}

/// Area of the component of 'mark' containing the cell, m2 (cells x 100); 100 m2 when the cell is not of
/// that tile.
pub fn region_m2(tiles: &[Vec<Tile>], mark: Tile, cell: CellXy) -> f64 {
    components(tiles, mark)
        .into_iter()
        .find(|c| c.contains(&cell))
        .map_or(CELL_M * CELL_M, |c| c.len() as f64 * CELL_M * CELL_M)
}

// ---------------------------------------------------------------- inputs

/// A workplace as a typed entity (the Python workplace-name matcher is dropped, s09 3.1.3).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WorkplaceRef {
    /// Slug key unique in the settlement ("smithy", "mill_2").
    pub key: String,
    pub kind: PlaceKind,
}

/// One job of a townsperson.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub person: Option<PersonId>,
    pub workplace: WorkplaceRef,
}

/// The focus household (any household can be the focus: no hero, s09 8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Household {
    pub address: Address,
    pub housing: HousingClass,
    pub workplace: Option<WorkplaceRef>,
    /// Key holders of the dwelling.
    pub holders: Vec<ActorId>,
    /// Members working at 'workplace'.
    pub members: Vec<PersonId>,
}

/// The settlement the graph is built for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettlementInfo {
    pub site: SiteId,
    pub planet: Option<PlanetId>,
    pub people: i64,
    pub tech: Option<TechTier>,
    pub is_land: bool,
}

/// A generated graph with its key index and the per-person workplace map (s09 8: no 'work.hero').
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteMap {
    pub graph: PlaceGraph,
    /// Natural key -> id.
    pub keys: BTreeMap<String, PlaceId>,
    pub work_of: BTreeMap<PersonId, PlaceId>,
    pub people: i64,
    pub planet: Option<PlanetId>,
    pub tech: Option<TechTier>,
    /// Flats per storey used for stair climbs.
    pub flats_per_floor: Option<u32>,
    /// Modes of transport available.
    pub modes: Vec<TransportMode>,
    /// Dwelling entrance doors, recorded by dwelling() from the real housing class (s09 3.4 scene_link:
    /// "first a dwelling entrance"). Includes the \[NEW\] House / RoomInHouse hall-yard door.
    #[serde(default)]
    pub entrances: BTreeSet<DoorId>,
    /// Entrances that get the modern dwelling-door sound norm (s09 3.4: hall-stairs of Flat/RoomInFlat,
    /// room0-hall of Dorm only).
    #[serde(default)]
    pub sealed_entrances: BTreeSet<DoorId>,
}

/// Light regime of a place kind (LIGHT_OF).
pub fn light_of(kind: PlaceKind) -> Light {
    use PlaceKind::*;
    match kind {
        Room => Light::Window,
        Hall | Stairs | Shop | Cafe | Clinic | Work => Light::Indoor,
        Yard | Street | Market | Station | Pier | Field | Water | Forest => Light::Outdoor,
    }
}

fn tag(s: &str) -> PropKey {
    PropKey::new(s).unwrap_or_else(|_| unreachable_tag())
}
#[allow(clippy::panic)]
fn unreachable_tag() -> PropKey {
    // Only static, valid tag literals reach 'tag'.
    panic!("invalid static tag")
}

/// Tag keys of places.
pub mod tags {
    pub const HOME: &str = "home";
    pub const OWN: &str = "own";
    pub const WORK: &str = "work";
    pub const WILD: &str = "wild";
    /// s09 3.1.3: a bus-only station is named "stop".
    pub const STOP: &str = "stop";
}

impl SiteMap {
    pub fn keyer(&self) -> Keyer {
        Keyer::new(self.graph.seed, self.graph.settlement, self.planet)
    }
    /// Id of a key (whether or not the place exists).
    pub fn id_of(&self, key: &str) -> PlaceId {
        self.keyer().place(key)
    }
    /// The place of a key, if present.
    pub fn get(&self, key: &str) -> Option<PlaceId> {
        self.keys.get(key).copied()
    }
    pub fn has(&self, key: &str) -> bool {
        self.keys.contains_key(key)
    }
    pub fn place(&self, id: PlaceId) -> Option<&Place> {
        self.graph.places.iter().find(|p| p.id == id)
    }
    /// Natural key of a place.
    pub fn key_of(&self, id: PlaceId) -> Option<&str> {
        self.place(id).map(|p| p.key.as_str())
    }
    /// Unknown-length estimates for routing (s09 7.1).
    pub fn path_opts(&self, windows: bool) -> PathOpts {
        PathOpts {
            windows,
            street_unknown_m: mean_city_trip_m(self.people),
            other_unknown_m: CELL_M,
        }
    }

    fn add_place(
        &mut self,
        key: &str,
        kind: PlaceKind,
        area: Option<f64>,
        cfg: &SpaceConfig,
    ) -> PlaceId {
        if let Some(id) = self.get(key) {
            return id;
        }
        let id = self.id_of(key);
        let medium = if kind == PlaceKind::Water {
            PlaceMedium::Water
        } else {
            PlaceMedium::Land
        };
        self.graph.places.push(Place {
            id,
            key: key.to_string(),
            kind,
            name: None,
            capacity: capacity_of(area),
            light: light_of(kind),
            medium,
            cell: None,
            hide_spots: cfg.places.hide_spots.get(&kind).copied(),
            cover: cfg.places.cover.get(&kind).copied(),
            area_m2: area,
            parent: None,
            address: None,
            tags: vec![],
            sky_light: None,
            biome: None,
            sight_path_m: None,
        });
        self.keys.insert(key.to_string(), id);
        id
    }

    fn place_mut(&mut self, id: PlaceId) -> Option<&mut Place> {
        self.graph.places.iter_mut().find(|p| p.id == id)
    }

    fn add_link(
        &mut self,
        a: PlaceId,
        b: PlaceId,
        kind: LinkKind,
        length_m: Option<f64>,
        door: Option<DoorId>,
    ) {
        if a == b {
            return;
        }
        self.graph.links.push(Link {
            a,
            b,
            kind,
            length_m,
            door_id: door,
        });
    }

    fn add_door(
        &mut self,
        key: &str,
        kind: DoorKind,
        lockable: bool,
        holders: &[ActorId],
        glazed: bool,
    ) -> DoorId {
        let k = self.keyer();
        let id = k.door(key);
        if self.graph.doors.iter().any(|d| d.id == id) {
            return id;
        }
        let mut d = Door::new(id, kind, DoorState::Closed);
        d.lockable = lockable;
        d.see_through = kind == DoorKind::Window;
        d.peephole = kind == DoorKind::Door && lockable;
        d.key_holders = if lockable { holders.to_vec() } else { vec![] };
        // Fallback Rw of the closed leaf: doors [20, 30] dB, windows [25, 30] dB (SP 51.13330.2011 [S]).
        d.sound_loss_db = if kind == DoorKind::Window {
            k.pick_range(("door_db", key), 25.0, 30.0)
        } else {
            k.pick_range(("door_db", key), 20.0, 30.0)
        };
        if kind == DoorKind::Window {
            if glazed {
                d.glass_m = Some(DEFAULT_GLASS_M);
            }
        } else {
            default_leaf(&mut d, self.tech);
            d.strength_n = crate::doors::door_strength_n(&d, None).value();
        }
        self.graph.doors.push(d);
        id
    }
}

/// \[NEW\] Default window pane, m (4 mm float glass) [unverified].
pub const DEFAULT_GLASS_M: f64 = 0.004;
/// \[NEW\] Default leaf: softwood G 0.45 (pine, Wood Handbook table 5-3a) [unverified], 40 mm thick.
pub const DEFAULT_WOOD_G: f64 = 0.45;
pub const DEFAULT_LEAF_M: f64 = 0.04;

/// \[NEW\] Default construction of a door leaf when no building choice is known: a 0.9 x 2.0 m softwood
/// leaf 40 mm thick (leaf_kg = volume x 450 kg/m3 = 32.4 kg [calc]); hinges/lock held by two #8 wood screws
/// (D 4.17 mm, L 19 mm) from the early-modern tier on, else four forged nails (D 3.3 mm, L 50 mm) [unverified].
pub fn default_leaf(d: &mut Door, tech: Option<TechTier>) {
    d.wood_g = Some(DEFAULT_WOOD_G);
    d.thickness_m = Some(DEFAULT_LEAF_M);
    d.leaf_kg = Some(DEFAULT_LEAF_M * 0.9 * 2.0 * DEFAULT_WOOD_G * 1000.0);
    d.fastener = Some(if tech.unwrap_or_default() >= TechTier::EarlyModern {
        Fastener {
            kind: FastenerKind::Screw,
            n: 2,
            d_m: 0.00417,
            l_m: 0.019,
        }
    } else {
        Fastener {
            kind: FastenerKind::Nail,
            n: 4,
            d_m: 0.0033,
            l_m: 0.05,
        }
    });
}

// ---------------------------------------------------------------- 3.1.5 dwelling interior

#[derive(Copy, Clone, Debug)]
struct RoomSpec {
    key: &'static str,
    kind: PlaceKind,
    area: AreaKey,
    own: bool,
}

const fn rs(key: &'static str, kind: PlaceKind, area: AreaKey, own: bool) -> RoomSpec {
    RoomSpec {
        key,
        kind,
        area,
        own,
    }
}

/// Rooms of a housing class: n living rooms ("room0".."room{n-1}").
fn rooms_for(class: HousingClass, n: u32) -> Vec<(String, RoomSpec)> {
    use PlaceKind::*;
    let mut out: Vec<(String, RoomSpec)> = Vec::new();
    let living = |out: &mut Vec<(String, RoomSpec)>, n: u32| {
        for i in 0..n {
            out.push((format!("room{i}"), rs("room", Room, AreaKey::Room, true)));
        }
    };
    match class {
        HousingClass::Flat => {
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push((
                "kitchen".into(),
                rs("kitchen", Room, AreaKey::Kitchen, false),
            ));
            living(&mut out, n.max(1));
            out.push((
                "stairs".into(),
                rs("stairs", Stairs, AreaKey::Stairs, false),
            ));
        }
        HousingClass::RoomInFlat => {
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push((
                "kitchen".into(),
                rs("kitchen", Room, AreaKey::Kitchen, false),
            ));
            living(&mut out, 1);
            out.push((
                "stairs".into(),
                rs("stairs", Stairs, AreaKey::Stairs, false),
            ));
        }
        HousingClass::Dorm => {
            out.push(("room0".into(), rs("room", Room, AreaKey::DormRoom, true)));
            out.push(("hall".into(), rs("hall", Hall, AreaKey::DormHall, false)));
            out.push((
                "kitchen".into(),
                rs("kitchen", Room, AreaKey::Kitchen, false),
            ));
            out.push((
                "stairs".into(),
                rs("stairs", Stairs, AreaKey::Stairs, false),
            ));
        }
        HousingClass::House => {
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push((
                "kitchen".into(),
                rs("kitchen", Room, AreaKey::Kitchen, false),
            ));
            living(&mut out, n.max(1));
            out.push(("yard".into(), rs("yard", Yard, AreaKey::Yard, false)));
        }
        HousingClass::RoomInHouse => {
            living(&mut out, 1);
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push((
                "kitchen".into(),
                rs("kitchen", Room, AreaKey::Kitchen, false),
            ));
            out.push(("yard".into(), rs("yard", Yard, AreaKey::Yard, false)));
        }
    }
    out
}

/// One join: (a, b, link kind, door kind, lockable).
type Join = (String, String, LinkKind, Option<DoorKind>, bool);

// ---------------------------------------------------------------- 3.1 build_places

/// Wanted public / work place.
#[derive(Clone, Debug)]
struct Want {
    key: String,
    kind: PlaceKind,
    workers: u32,
    focus_work: bool,
    workplace: Option<String>,
}

// ---------------------------------------------------------------- 3.1.9 wild places

/// Stem diameter of the Poisson screen, m (stems >= 0.4 m).
pub const STEM_D_M: f64 = 0.4;
/// Cover of open fields (OPEN_COVER).
pub const OPEN_COVER: f64 = 0.03;
/// Stems per hectare used for hiding behind field cover (80 /ha).
pub const FIELD_STEMS_HA: f64 = 80.0;

// ---------------------------------------------------------------- 3.1.10 graph queries

/// Options of the weighted graph. Unknown lengths are estimated, never free (s09 7.1 fix).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathOpts {
    pub windows: bool,
    /// Estimate for an unknown street link, m (mean_city_trip_m).
    pub street_unknown_m: f64,
    /// Estimate for any other unknown link, m (one cell).
    pub other_unknown_m: f64,
}

/// f64 ordered by total_cmp (the order the tie-break uses).
#[derive(Copy, Clone)]
struct W(f64);

/// Fixtures shared by the crate's tests.
#[cfg(test)]
pub(crate) mod tests_support;

#[cfg(test)]
mod tests;

mod place_building;
pub use place_building::*;

mod queries;
pub use queries::*;
