//! Settlement place graph (s09 3.1): geometry helpers, grid helpers, which public places exist, buildings
//! and fronts, dwelling interiors, work places, field and water, the street mesh, wild places, and graph
//! queries with a defined shortest-path tie-break.
//!
//! Every place is keyed by its natural s09 key ("street.home", "bld.s12.h7.f3.hall", "pub.shop") which is
//! stored in 'Place.key' and from which the id is derived ('ids::Keyer'). 'Place.name' is a display name and
//! this generator gives none. Rooms carry 'parent' = the entry place of their dwelling, and the entry of a
//! dwelling in a building carries 'parent' = the stairs of the building (DECISIONS 61; the contract requires
//! parents to be places of the graph, and the Python base id is not a place).

use crate::consts::{settlement_area_km2, settlement_kind, SettlementKind, Tile, AREA_KM2, CELL_M, GRID};
use crate::error::{SpaceError, SpaceResult};
use crate::ids::Keyer;
use crate::transport::{modes_at, TransportMode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use we_contracts::config::SpaceConfig;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{BiomeKey, DoorId, PropKey};
use we_contracts::scales::{DoorKind, DoorState, Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Address, Door, Fastener, Link, Place, PlaceGraph};
use we_contracts::scales::FastenerKind;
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
    area_m2.filter(|a| a.is_finite() && *a >= 0.0).map(|a| 0.5 * a.sqrt())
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
pub fn cell_path(tiles: &[Vec<Tile>], a: CellXy, b: CellXy, medium: we_environ::consts::Medium) -> Option<Vec<CellXy>> {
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

fn centre_key(c: CellXy) -> (usize, usize, usize) {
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
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|c| tile_at(tiles, *c).is_some_and(|t| marks.contains(&t))).min_by_key(|c| centre_key(*c))
}

/// Area of the component of 'mark' containing the cell, m2 (cells x 100); 100 m2 when the cell is not of
/// that tile.
pub fn region_m2(tiles: &[Vec<Tile>], mark: Tile, cell: CellXy) -> f64 {
    components(tiles, mark).into_iter().find(|c| c.contains(&cell)).map_or(CELL_M * CELL_M, |c| c.len() as f64 * CELL_M * CELL_M)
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
        PathOpts { windows, street_unknown_m: mean_city_trip_m(self.people), other_unknown_m: CELL_M }
    }

    fn add_place(&mut self, key: &str, kind: PlaceKind, area: Option<f64>, cfg: &SpaceConfig) -> PlaceId {
        if let Some(id) = self.get(key) {
            return id;
        }
        let id = self.id_of(key);
        let medium = if kind == PlaceKind::Water { PlaceMedium::Water } else { PlaceMedium::Land };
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

    fn add_link(&mut self, a: PlaceId, b: PlaceId, kind: LinkKind, length_m: Option<f64>, door: Option<DoorId>) {
        if a == b {
            return;
        }
        self.graph.links.push(Link { a, b, kind, length_m, door_id: door });
    }

    fn add_door(&mut self, key: &str, kind: DoorKind, lockable: bool, holders: &[ActorId], glazed: bool) -> DoorId {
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
        d.sound_loss_db = if kind == DoorKind::Window { k.pick_range(("door_db", key), 25.0, 30.0) } else { k.pick_range(("door_db", key), 20.0, 30.0) };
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
        Fastener { kind: FastenerKind::Screw, n: 2, d_m: 0.00417, l_m: 0.019 }
    } else {
        Fastener { kind: FastenerKind::Nail, n: 4, d_m: 0.0033, l_m: 0.05 }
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
    RoomSpec { key, kind, area, own }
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
            out.push(("kitchen".into(), rs("kitchen", Room, AreaKey::Kitchen, false)));
            living(&mut out, n.max(1));
            out.push(("stairs".into(), rs("stairs", Stairs, AreaKey::Stairs, false)));
        }
        HousingClass::RoomInFlat => {
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push(("kitchen".into(), rs("kitchen", Room, AreaKey::Kitchen, false)));
            living(&mut out, 1);
            out.push(("stairs".into(), rs("stairs", Stairs, AreaKey::Stairs, false)));
        }
        HousingClass::Dorm => {
            out.push(("room0".into(), rs("room", Room, AreaKey::DormRoom, true)));
            out.push(("hall".into(), rs("hall", Hall, AreaKey::DormHall, false)));
            out.push(("kitchen".into(), rs("kitchen", Room, AreaKey::Kitchen, false)));
            out.push(("stairs".into(), rs("stairs", Stairs, AreaKey::Stairs, false)));
        }
        HousingClass::House => {
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push(("kitchen".into(), rs("kitchen", Room, AreaKey::Kitchen, false)));
            living(&mut out, n.max(1));
            out.push(("yard".into(), rs("yard", Yard, AreaKey::Yard, false)));
        }
        HousingClass::RoomInHouse => {
            living(&mut out, 1);
            out.push(("hall".into(), rs("hall", Hall, AreaKey::Hall, false)));
            out.push(("kitchen".into(), rs("kitchen", Room, AreaKey::Kitchen, false)));
            out.push(("yard".into(), rs("yard", Yard, AreaKey::Yard, false)));
        }
    }
    out
}

/// One join: (a, b, link kind, door kind, lockable).
type Join = (String, String, LinkKind, Option<DoorKind>, bool);

fn joins_for(class: HousingClass, n: u32) -> Vec<Join> {
    let j = |a: &str, b: &str, k: LinkKind, d: Option<DoorKind>, l: bool| (a.to_string(), b.to_string(), k, d, l);
    let door = Some(DoorKind::Door);
    let mut out = Vec::new();
    let n = match class {
        HousingClass::Flat | HousingClass::House => n.max(1),
        _ => 1,
    };
    match class {
        HousingClass::Flat => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            for i in 0..n {
                out.push(j("hall", &format!("room{i}"), LinkKind::Door, door, false));
            }
            out.push(j("hall", "stairs", LinkKind::Stairs, door, true));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::RoomInFlat => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("hall", "room0", LinkKind::Door, door, true));
            out.push(j("hall", "stairs", LinkKind::Stairs, door, true));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::Dorm => {
            out.push(j("room0", "hall", LinkKind::Door, door, true));
            out.push(j("hall", "kitchen", LinkKind::Opening, None, false));
            out.push(j("hall", "stairs", LinkKind::Stairs, None, false));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::House => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("room0", "kitchen", LinkKind::Door, door, false));
            for i in 1..n {
                out.push(j(&format!("room{i}"), "hall", LinkKind::Door, door, false));
            }
            out.push(j("hall", "yard", LinkKind::Door, door, true));
            out.push(j("yard", "street", LinkKind::Door, Some(DoorKind::Gate), true));
        }
        HousingClass::RoomInHouse => {
            out.push(j("room0", "hall", LinkKind::Door, door, true));
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("hall", "yard", LinkKind::Door, door, true));
            out.push(j("yard", "street", LinkKind::Door, Some(DoorKind::Gate), true));
        }
    }
    for i in 0..n {
        out.push(j(&format!("room{i}"), "street", LinkKind::Window, Some(DoorKind::Window), true));
    }
    out
}

/// Is the link a dwelling entrance (the lockable door into the flat, room or dorm room)? Flat/RoomInFlat
/// hall-stairs and Dorm room0-hall per s09 3.4; House/RoomInHouse hall-yard is a \[NEW\] extension used
/// only for the scene door (see is_sealed_entrance for the sound norm).
pub fn is_entrance(class: HousingClass, a: &str, b: &str) -> bool {
    let pair = |x: &str, y: &str| (a == x && b == y) || (a == y && b == x);
    match class {
        HousingClass::Flat | HousingClass::RoomInFlat => pair("hall", "stairs"),
        HousingClass::Dorm => pair("room0", "hall"),
        HousingClass::House | HousingClass::RoomInHouse => pair("hall", "yard"),
    }
}

/// Entrances that take the modern dwelling-door sound norm: exactly the s09 3.4 list (hall-stairs of
/// Flat/RoomInFlat, room0-hall of Dorm).
pub fn is_sealed_entrance(class: HousingClass, a: &str, b: &str) -> bool {
    !matches!(class, HousingClass::House | HousingClass::RoomInHouse) && is_entrance(class, a, b)
}

/// Storey index of a flat: (flat - 1) // flats_per_floor.
pub fn floor_of(flat: Option<u32>, flats_per_floor: Option<u32>) -> Option<u32> {
    let f = flat?;
    let per = flats_per_floor.filter(|p| *p > 0)?;
    Some(f.saturating_sub(1) / per)
}

impl SiteMap {
    /// Lay out one dwelling (s09 3.1.5) and link it to 'street'. Returns the entry (hall, else room0).
    fn dwelling(&mut self, addr: &Address, class: HousingClass, holders: &[ActorId], build: &Build, own: bool, street: PlaceId, cfg: &SpaceConfig) -> PlaceId {
        let base = addr.base_key();
        let bld = addr.building_key();
        let n = build.living_rooms.max(1);
        let rooms = rooms_for(class, n);
        let mut ids: BTreeMap<String, PlaceId> = BTreeMap::new();
        let mut areas: BTreeMap<String, Option<f64>> = BTreeMap::new();
        let stairs_key = format!("{bld}.stairs");
        let stairs_existed = self.has(&stairs_key);
        for (rk, spec) in &rooms {
            let area = build.area(spec.area);
            let key = if spec.key == "stairs" { stairs_key.clone() } else { format!("{base}.{rk}") };
            let id = self.add_place(&key, spec.kind, area, cfg);
            if spec.key != "stairs" {
                let p = self.place_mut(id);
                if let Some(p) = p {
                    p.address = Some(*addr);
                    if own {
                        p.tags = vec![tag(tags::HOME)];
                        if spec.own {
                            p.tags.push(tag(tags::OWN));
                        }
                    }
                }
            } else if let Some(p) = self.place_mut(id) {
                p.address = Some(addr.building());
            }
            ids.insert(rk.clone(), id);
            areas.insert(rk.clone(), area);
        }
        ids.insert("street".into(), street);
        let entry_key = if ids.contains_key("hall") { "hall" } else { "room0" };
        let entry = ids.get(entry_key).copied().unwrap_or(street);
        // DECISIONS 61: the entry of a dwelling in a building belongs to the building through its stairs.
        if let Some(stairs) = ids.get("stairs").copied() {
            if let Some(p) = self.place_mut(entry) {
                p.parent = Some(stairs);
            }
        }
        for (rk, id) in &ids {
            if rk != entry_key && rk != "street" && rk != "stairs" {
                if let Some(p) = self.place_mut(*id) {
                    p.parent = Some(entry);
                }
            }
        }
        let floor = floor_of(addr.flat, self.flats_per_floor);
        for (a, b, kind, dk, lockable) in joins_for(class, n) {
            if a == "stairs" && b == "street" && stairs_existed {
                continue; // same building: the entrance already exists (s09 3.1.10 add_dwelling)
            }
            let (Some(&ia), Some(&ib)) = (ids.get(&a), ids.get(&b)) else { continue };
            let length = if kind == LinkKind::Window || (a == "stairs" && b == "street") || (a == "street" && b == "stairs") {
                Some(0.0)
            } else if (a == "yard" && b == "street") || (a == "street" && b == "yard") {
                half_side(areas.get("yard").copied().flatten())
            } else if a == "stairs" || b == "stairs" {
                floor.map(|f| f64::from(f) * build.floor_m)
            } else {
                match (half_side(areas.get(&a).copied().flatten()), half_side(areas.get(&b).copied().flatten())) {
                    (Some(x), Some(y)) => Some(x + y),
                    _ => None,
                }
            };
            let door = dk.map(|dk| {
                let base_for = if a == "stairs" && b == "street" { bld.as_str() } else { base.as_str() };
                let key = format!("door.{base_for}.{a}.{b}");
                self.add_door(&key, dk, lockable, holders, build.glazed)
            });
            if let Some(d) = door {
                if kind != LinkKind::Window && is_entrance(class, &a, &b) {
                    self.entrances.insert(d);
                    if is_sealed_entrance(class, &a, &b) {
                        self.sealed_entrances.insert(d);
                    }
                }
            }
            self.add_link(ia, ib, kind, length, door);
        }
        entry
    }
}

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

/// Work place area, m2: max(area_per_person(tech) workers, 7); unknown tech -> 7 m2 per person.
pub fn work_area_m2(tech: Option<TechTier>, workers: u32) -> f64 {
    let per = tech.map_or(we_environ::dwelling::ROOM_MIN_M2, area_per_person_m2);
    (per * f64::from(workers)).max(we_environ::dwelling::ROOM_MIN_M2)
}

/// Build the place graph of a settlement (s09 3.1). 'tiles' is the laid-out 41 x 41 scene grid (rows south
/// to north), None for an off-grid settlement.
pub fn build_places(seed: WorldSeed, hh: &Household, st: &SettlementInfo, tiles: Option<&[Vec<Tile>]>, jobs: &[Job], build: &Build, cfg: &SpaceConfig) -> SiteMap {
    let kind = settlement_kind(st.people);
    let has_water = tiles.is_some_and(|t| t.iter().flatten().any(|x| x.is_water())) || !st.is_land;
    let modes = st.tech.map_or_else(|| vec![TransportMode::Walk], |t| modes_at(t, Some(kind), has_water));
    let mut m = SiteMap {
        graph: PlaceGraph { seed, settlement: st.site, places: vec![], links: vec![], doors: vec![], home: None, work: None },
        keys: BTreeMap::new(),
        work_of: BTreeMap::new(),
        people: st.people,
        planet: st.planet,
        tech: st.tech,
        flats_per_floor: cfg.residents.flats_per_floor,
        modes: modes.clone(),
        entrances: BTreeSet::new(),
        sealed_entrances: BTreeSet::new(),
    };
    let k = m.keyer();

    // 3.1.3 which public places exist
    let focus_key = hh.workplace.as_ref().map(|w| w.key.clone());
    let mut workers: BTreeMap<String, (PlaceKind, u32)> = BTreeMap::new();
    for j in jobs {
        let e = workers.entry(j.workplace.key.clone()).or_insert((j.workplace.kind, 0));
        e.1 += 1;
    }
    let mut names: Vec<String> = workers.keys().filter(|n| Some(*n) != focus_key.as_ref()).cloned().collect();
    names.sort_by_key(|n| (k.pick().u64(("place-order", n.as_str())), n.clone()));
    let mut want: Vec<Want> = Vec::new();
    if let Some(w) = &hh.workplace {
        let n = workers.get(&w.key).map_or(0, |x| x.1) + 1;
        want.push(Want { key: format!("work.{}", w.key), kind: w.kind, workers: n, focus_work: true, workplace: Some(w.key.clone()) });
    }
    for n in &names {
        let (kd, c) = workers.get(n).copied().unwrap_or((PlaceKind::Work, 1));
        want.push(Want { key: format!("pub.{n}"), kind: kd, workers: c, focus_work: false, workplace: Some(n.clone()) });
    }
    if !matches!(kind, SettlementKind::Wild | SettlementKind::Hamlet) && !want.iter().any(|w| w.kind == PlaceKind::Shop) {
        want.push(Want { key: "pub.shop".into(), kind: PlaceKind::Shop, workers: 1, focus_work: false, workplace: None });
    }
    if modes.contains(&TransportMode::Bus) || modes.contains(&TransportMode::Train) {
        want.push(Want { key: "pub.station".into(), kind: PlaceKind::Station, workers: 1, focus_work: false, workplace: None });
    }
    if has_water && (modes.contains(&TransportMode::Boat) || modes.contains(&TransportMode::Ferry)) {
        want.push(Want { key: "pub.pier".into(), kind: PlaceKind::Pier, workers: 1, focus_work: false, workplace: None });
    }

    // 3.1.4 buildings and fronts
    let mut comps: Vec<(CellXy, usize)> = Vec::new();
    if let Some(t) = tiles {
        for c in components(t, Tile::House) {
            if let Some(f) = front(t, &c) {
                comps.push((f, c.len()));
            }
        }
        comps.sort_by_key(|(f, _)| (f.0.abs_diff(CENTRE.0) + f.1.abs_diff(CENTRE.1), k.pick().u64(("bld", f.0 as u64, f.1 as u64)), f.1, f.0));
    }
    let slot_front = |i: usize| comps.get(i).map(|c| c.0);
    let slot_area = |i: usize| comps.get(i).map(|c| c.1 as f64 * CELL_M * CELL_M);
    let mut fronts: Vec<(PlaceId, Option<CellXy>)> = Vec::new();

    let home_street = m.add_place("street.home", PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
    if let (Some(f), Some(p)) = (slot_front(0), m.place_mut(home_street)) {
        p.cell = Some((f.0 as i32, f.1 as i32));
    }
    fronts.push((home_street, slot_front(0)));
    let entry = m.dwelling(&hh.address, hh.housing, &hh.holders, build, true, home_street, cfg);
    m.graph.home = Some(entry);

    // 3.1.6 public / work places
    let mut by_workplace: BTreeMap<String, PlaceId> = BTreeMap::new();
    for (i, w) in want.iter().enumerate() {
        let slot = i + 1;
        let label = w.key.replace('.', "_");
        let street = m.add_place(&format!("street.{label}"), PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
        if let (Some(f), Some(p)) = (slot_front(slot), m.place_mut(street)) {
            p.cell = Some((f.0 as i32, f.1 as i32));
        }
        fronts.push((street, slot_front(slot)));
        let area = slot_area(slot).unwrap_or_else(|| work_area_m2(st.tech, w.workers));
        let pid = m.add_place(&w.key, w.kind, Some(area), cfg);
        if w.key == "pub.station" && !modes.contains(&TransportMode::Train) {
            // s09 3.1.3: the id stays pub.station; only the name becomes "stop" with bus and no train.
            // A tag carries the "stop" naming: clients render it, and the key stays.
            if let Some(p) = m.place_mut(pid) {
                p.tags.push(tag(tags::STOP));
            }
        }
        if w.focus_work {
            if let Some(p) = m.place_mut(pid) {
                p.tags = vec![tag(tags::WORK)];
            }
            m.graph.work = Some(pid);
        }
        if let Some(wk) = &w.workplace {
            by_workplace.insert(wk.clone(), pid);
        }
        if matches!(w.kind, PlaceKind::Market | PlaceKind::Station | PlaceKind::Pier) {
            m.add_link(street, pid, LinkKind::Street, Some(0.0), None);
        } else {
            // [NEW] key holders of a work door: the known workers of that place.
            let mut holders: Vec<ActorId> = jobs.iter().filter(|j| Some(&j.workplace.key) == w.workplace.as_ref()).filter_map(|j| j.person.map(ActorId::Person)).collect();
            if w.focus_work {
                holders.extend(hh.members.iter().map(|p| ActorId::Person(*p)));
            }
            holders.sort();
            holders.dedup();
            let d = m.add_door(&format!("door.{}", w.key), DoorKind::Door, true, &holders, build.glazed);
            m.add_link(street, pid, LinkKind::Door, Some(0.0), Some(d));
        }
    }
    for j in jobs {
        if let (Some(p), Some(pid)) = (j.person, by_workplace.get(&j.workplace.key)) {
            m.work_of.insert(p, *pid);
        }
    }
    if let Some(w) = m.graph.work {
        for p in &hh.members {
            m.work_of.insert(*p, w);
        }
    }

    // 3.1.7 field and water
    let land = we_environ::consts::Medium::Land;
    if let Some(t) = tiles {
        if matches!(kind, SettlementKind::Hamlet | SettlementKind::Village) {
            if let Some(c) = nearest(t, &[Tile::Open]) {
                let f = m.add_place("field.0", PlaceKind::Field, Some(region_m2(t, Tile::Open, c)), cfg);
                if let Some(p) = m.place_mut(f) {
                    p.cell = Some((c.0 as i32, c.1 as i32));
                }
                let len = slot_front(0).and_then(|s| cell_path(t, s, c, land)).map(|p| cell_metres(&p));
                m.add_link(home_street, f, LinkKind::Street, len, None);
            }
        }
        if let Some(c) = nearest(t, &[Tile::Sea, Tile::Lake, Tile::River]) {
            let w = m.add_place("water.0", PlaceKind::Water, Some(CELL_M * CELL_M), cfg);
            if let Some(p) = m.place_mut(w) {
                p.cell = Some((c.0 as i32, c.1 as i32));
            }
            let (from, from_cell) = match m.get("pub.pier") {
                Some(pier) => {
                    let idx = want.iter().position(|x| x.key == "pub.pier").map_or(0, |i| i + 1);
                    (pier, slot_front(idx))
                }
                None => (home_street, slot_front(0)),
            };
            let len = from_cell.and_then(|s| cell_path(t, s, c, land)).map(|p| cell_metres(&p));
            m.add_link(from, w, LinkKind::Water, len, None);
        }
    } else if has_water {
        if let Some(pier) = m.get("pub.pier") {
            let w = m.add_place("water.0", PlaceKind::Water, Some(CELL_M * CELL_M), cfg);
            m.add_link(pier, w, LinkKind::Water, None, None);
        }
    }

    // 3.1.8 street mesh
    let trip = mean_city_trip_m(st.people);
    for i in 0..fronts.len() {
        for j in (i + 1)..fronts.len() {
            let (a, ca) = fronts[i];
            let (b, cb) = fronts[j];
            let len = match (tiles, ca, cb) {
                (Some(t), Some(x), Some(y)) => cell_path(t, x, y, land).map(|p| cell_metres(&p)).unwrap_or(trip),
                _ => trip,
            };
            m.add_link(a, b, LinkKind::Street, Some(len), None);
        }
    }
    m
}

/// Add another dwelling (s09 3.1.10 add_dwelling). Idempotent: a dwelling whose rooms exist is returned as
/// is. In a building whose stairs exist the stairs (and their street door) are shared; a new building gets a
/// street place "street.<bld>" linked to street.home with an unknown length. Stairs that open onto no street
/// are a broken graph: the error 'NoStreet', and nothing is added.
pub fn add_dwelling(m: &mut SiteMap, addr: &Address, class: HousingClass, holders: &[ActorId], build: &Build, cfg: &SpaceConfig) -> SpaceResult<PlaceId> {
    let base = addr.base_key();
    for rk in ["hall", "room0"] {
        if let Some(id) = m.get(&format!("{base}.{rk}")) {
            return Ok(id);
        }
    }
    let bld = addr.building_key();
    let stairs = format!("{bld}.stairs");
    let street = if let Some(sid) = m.get(&stairs) {
        // reuse the street the stairs open onto
        let front = m.graph.links.iter().filter_map(|l| l.other(sid)).find(|o| m.place(*o).is_some_and(|p| p.kind == PlaceKind::Street));
        front.ok_or(SpaceError::NoStreet(stairs))?
    } else {
        let key = format!("street.{}", bld.replace('.', "_"));
        let existed = m.has(&key);
        let s = m.add_place(&key, PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
        if !existed {
            if let Some(h) = m.get("street.home") {
                m.add_link(s, h, LinkKind::Street, None, None);
            }
        }
        s
    };
    Ok(m.dwelling(addr, class, holders, build, false, street, cfg))
}

// ---------------------------------------------------------------- 3.1.9 wild places

/// Stem diameter of the Poisson screen, m (stems >= 0.4 m).
pub const STEM_D_M: f64 = 0.4;
/// Cover of open fields (OPEN_COVER).
pub const OPEN_COVER: f64 = 0.03;
/// Stems per hectare used for hiding behind field cover (80 /ha).
pub const FIELD_STEMS_HA: f64 = 80.0;

/// Canopy of a forest biome: (k, LAI, stems >= 0.4 m per ha, understory free path m), all [unverified].
pub fn forest_canopy(biome: &str) -> Option<(f64, f64, f64, f64)> {
    Some(match biome {
        "taiga" => (0.45, 3.5, 60.0, 50.0),
        "temperate_forest" => (0.55, 5.0, 80.0, 30.0),
        "temperate_rainforest" => (0.55, 6.0, 100.0, 15.0),
        "tropical_seasonal_forest" => (0.55, 4.5, 50.0, 20.0),
        "tropical_rainforest" => (0.6, 6.0, 70.0, 10.0),
        _ => return None,
    })
}

/// Share of open-sky light under a canopy of cover c: (1 - c) + c exp(-k LAI) (Monsi & Saeki 1953).
pub fn sky_light(cover: f64, k: f64, lai: f64) -> f64 {
    let c = cover.clamp(0.0, 1.0);
    (1.0 - c) + c * math::exp(-k * lai)
}

/// Mean free line of sight among stems, m: 1 / (n D + 1 / L_under), n = stems/ha / 1e4.
pub fn sight_path_m(stems_ha: f64, understory_m: f64) -> f64 {
    1.0 / (stems_ha / 1e4 * STEM_D_M + 1.0 / understory_m)
}

/// Append the wild places around a site (s09 3.1.9): a forest for forest biomes plus a field. Nothing for
/// ocean, sea ice, lake, ice sheet. Linked from 'front' by Road links of GRID CELL_M / 2 = 205 m.
pub fn add_wild_places(m: &mut SiteMap, biome: &BiomeKey, cover: f64, front: PlaceId, cfg: &SpaceConfig) -> Vec<PlaceId> {
    let b = biome.as_str();
    if b.is_empty() || matches!(b, "ocean" | "sea_ice" | "lake" | "ice_sheet") {
        return vec![];
    }
    let area = (GRID as f64 * CELL_M) * (GRID as f64 * CELL_M);
    let road = GRID as f64 * CELL_M / 2.0;
    let ha = area / 1e4;
    let mut out = Vec::new();
    let field_cover = if let Some((k, lai, stems, under)) = forest_canopy(b) {
        let f = m.add_place("wild.forest", PlaceKind::Forest, Some(area), cfg);
        if let Some(p) = m.place_mut(f) {
            p.tags = vec![tag(tags::WILD)];
            p.cover = Some(cover.clamp(0.0, 1.0));
            p.hide_spots = Some((ha * stems).floor() as u32);
            p.sky_light = Some(sky_light(cover, k, lai));
            p.biome = Some(biome.clone());
            p.sight_path_m = Some(sight_path_m(stems, under));
        }
        m.add_link(front, f, LinkKind::Road, Some(road), None);
        out.push(f);
        OPEN_COVER
    } else {
        cover.clamp(0.0, 1.0)
    };
    let existed = m.has("field.0");
    let f = m.add_place("field.0", PlaceKind::Field, Some(area), cfg);
    if !existed {
        if let Some(p) = m.place_mut(f) {
            p.tags = vec![tag(tags::WILD)];
            p.cover = Some(field_cover);
            p.hide_spots = Some((AREA_KM2 * 100.0 * FIELD_STEMS_HA * field_cover).floor() as u32);
            p.sky_light = Some(1.0);
            p.biome = Some(biome.clone());
        }
        m.add_link(front, f, LinkKind::Road, Some(road), None);
    }
    out.push(f);
    out
}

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

impl Default for PathOpts {
    fn default() -> Self {
        PathOpts { windows: false, street_unknown_m: mean_city_trip_m(0), other_unknown_m: CELL_M }
    }
}

impl PathOpts {
    pub fn weight(&self, l: &Link) -> f64 {
        match l.length_m {
            Some(x) => x,
            None if matches!(l.kind, LinkKind::Street | LinkKind::Road) => self.street_unknown_m,
            None => self.other_unknown_m,
        }
    }
}

/// Adjacency: neighbour -> (weight, link index), parallel links keep the strictly shorter.
pub fn adjacency(g: &PlaceGraph, o: &PathOpts) -> BTreeMap<PlaceId, BTreeMap<PlaceId, (f64, usize)>> {
    let mut adj: BTreeMap<PlaceId, BTreeMap<PlaceId, (f64, usize)>> = BTreeMap::new();
    for p in &g.places {
        adj.entry(p.id).or_default();
    }
    for (i, l) in g.links.iter().enumerate() {
        if l.kind == LinkKind::Window && !o.windows {
            continue;
        }
        let w = o.weight(l);
        for (x, y) in [(l.a, l.b), (l.b, l.a)] {
            let e = adj.entry(x).or_default();
            match e.get(&y) {
                Some((old, _)) if !(w < *old) => {}
                _ => {
                    e.insert(y, (w, i));
                }
            }
        }
    }
    adj
}

/// Sorted neighbours of a place (all link kinds).
pub fn neighbors(g: &PlaceGraph, id: PlaceId) -> Vec<PlaceId> {
    let s: BTreeSet<PlaceId> = g.links.iter().filter_map(|l| l.other(id)).collect();
    s.into_iter().collect()
}

/// The shortest link between two places (unknown length counted 0 for this comparison), windows included.
pub fn link_between(g: &PlaceGraph, a: PlaceId, b: PlaceId) -> Option<&Link> {
    g.links
        .iter()
        .filter(|l| (l.a == a && l.b == b) || (l.a == b && l.b == a))
        .min_by(|x, y| x.length_m.unwrap_or(0.0).total_cmp(&y.length_m.unwrap_or(0.0)))
}

/// f64 ordered by total_cmp (the order the tie-break uses).
#[derive(Copy, Clone)]
struct W(f64);
impl PartialEq for W {
    fn eq(&self, o: &Self) -> bool {
        self.0.total_cmp(&o.0) == core::cmp::Ordering::Equal
    }
}
impl Eq for W {}
impl PartialOrd for W {
    fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for W {
    fn cmp(&self, o: &Self) -> core::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Shortest path as link indices. Tie-break (s09 3.5, defined): total weight, then hop count, then the
/// lexicographic sequence of place ids. a == b -> []; no path -> None.
///
/// Dijkstra over a binary heap keyed by (weight via total_cmp, hops) with lazy deletion. Each node keeps
/// only a predecessor (place index, link index); the place sequence is rebuilt from the predecessor chain
/// only when weight and hops tie, so the s09 3.5 order is exactly the one of a full-label search.
pub fn path(g: &PlaceGraph, a: PlaceId, b: PlaceId, o: &PathOpts) -> Option<Vec<usize>> {
    use core::cmp::{Ordering, Reverse};
    use std::collections::BinaryHeap;

    if a == b {
        return Some(vec![]);
    }
    let adj = adjacency(g, o);
    let ids: Vec<PlaceId> = adj.keys().copied().collect();
    let ix = |p: PlaceId| ids.binary_search(&p).ok();
    let (ai, bi) = (ix(a)?, ix(b)?);
    // Neighbours by index, in neighbour-id order: (place index, weight, link index).
    let nbrs: Vec<Vec<(usize, f64, usize)>> = adj.values().map(|m| m.iter().filter_map(|(q, (w, li))| Some((ix(*q)?, *w, *li))).collect()).collect();

    #[derive(Copy, Clone)]
    struct Lab {
        w: f64,
        hops: usize,
        /// (predecessor place index, link index); None for the origin.
        pred: Option<(usize, usize)>,
        ver: u32,
    }
    let n = ids.len();
    let mut lab: Vec<Option<Lab>> = vec![None; n];
    let mut done = vec![false; n];
    // Place-id sequence origin..=x from the predecessor chain.
    let seq_of = |lab: &[Option<Lab>], x: usize| -> Vec<PlaceId> {
        let mut v = vec![ids[x]];
        let mut c = x;
        while let Some((p, _)) = lab[c].and_then(|l| l.pred) {
            v.push(ids[p]);
            c = p;
        }
        v.reverse();
        v
    };
    // Heap entry: Reverse((weight, hops)), place index, label version.
    type Entry = (Reverse<(W, usize)>, Reverse<usize>, u32);
    let mut heap: BinaryHeap<Entry> = BinaryHeap::new();
    lab[ai] = Some(Lab { w: 0.0, hops: 0, pred: None, ver: 0 });
    heap.push((Reverse((W(0.0), 0)), Reverse(ai), 0));
    let live = |lab: &[Option<Lab>], done: &[bool], x: usize, ver: u32| !done[x] && lab[x].is_some_and(|l| l.ver == ver);
    loop {
        // The least live (weight, hops) group; within it the least place sequence.
        let mut group: Vec<(usize, u32)> = Vec::new();
        let mut key: Option<(W, usize)> = None;
        while let Some(&(Reverse(k), Reverse(x), ver)) = heap.peek() {
            if !live(&lab, &done, x, ver) {
                heap.pop();
                continue;
            }
            match key {
                None => key = Some(k),
                Some(k0) if k0 == k => {}
                Some(_) => break,
            }
            heap.pop();
            group.push((x, ver));
        }
        let mut pick = 0;
        if group.len() > 1 {
            let mut best_seq = seq_of(&lab, group[0].0);
            for (i, (x, _)) in group.iter().enumerate().skip(1) {
                let s = seq_of(&lab, *x);
                if s < best_seq {
                    best_seq = s;
                    pick = i;
                }
            }
        }
        let k = key?;
        for (i, (x, ver)) in group.iter().enumerate() {
            if i != pick {
                heap.push((Reverse(k), Reverse(*x), *ver));
            }
        }
        let p = group[pick].0;
        let cur = lab[p]?;
        if p == bi {
            let mut links = Vec::with_capacity(cur.hops);
            let mut c = p;
            while let Some((q, li)) = lab[c].and_then(|l| l.pred) {
                links.push(li);
                c = q;
            }
            links.reverse();
            return Some(links);
        }
        done[p] = true;
        for &(q, w, li) in &nbrs[p] {
            if done[q] {
                continue;
            }
            let cw = cur.w + w;
            let ch = cur.hops + 1;
            let better = match lab[q] {
                None => true,
                Some(old) => match cw.total_cmp(&old.w) {
                    Ordering::Less => true,
                    Ordering::Greater => false,
                    Ordering::Equal => match ch.cmp(&old.hops) {
                        Ordering::Less => true,
                        Ordering::Greater => false,
                        // Same length: both sequences end in q, so compare the predecessors' sequences.
                        Ordering::Equal => old.pred.is_some_and(|(op, _)| seq_of(&lab, p) < seq_of(&lab, op)),
                    },
                },
            };
            if better {
                let ver = lab[q].map_or(0, |l| l.ver.wrapping_add(1));
                lab[q] = Some(Lab { w: cw, hops: ch, pred: Some((p, li)), ver });
                heap.push((Reverse((W(cw), ch)), Reverse(q), ver));
            }
        }
    }
}

/// \[NEW\] The accepted place with the shortest way from `from` (which counts itself, at 0 m); of places
/// equally far the lowest id. Weights as in `path`. None = `from` is no place of the graph, or no
/// accepted place can be reached.
pub fn nearest_where(g: &PlaceGraph, from: PlaceId, o: &PathOpts, accept: impl Fn(&Place) -> bool) -> Option<PlaceId> {
    use core::cmp::Reverse;
    use std::collections::BinaryHeap;

    g.place(from).ok()?;
    let accepted: BTreeSet<PlaceId> = g.places.iter().filter(|p| accept(p)).map(|p| p.id).collect();
    let adj = adjacency(g, o);
    let mut dist: BTreeMap<PlaceId, W> = BTreeMap::from([(from, W(0.0))]);
    let mut done: BTreeSet<PlaceId> = BTreeSet::new();
    let mut heap: BinaryHeap<Reverse<(W, PlaceId)>> = BinaryHeap::from([Reverse((W(0.0), from))]);
    let mut best: Option<(W, PlaceId)> = None;
    while let Some(Reverse((w, p))) = heap.pop() {
        // Places as far as the best one are still looked at: a link of 0 m can lead to a lower id.
        if best.is_some_and(|(b, _)| w > b) {
            break;
        }
        if !done.insert(p) {
            continue; // an older, longer entry of a settled place
        }
        if accepted.contains(&p) && best.is_none_or(|(_, b)| p < b) {
            best = Some((w, p));
        }
        for (q, (len, _)) in adj.get(&p).into_iter().flatten() {
            let d = W(w.0 + len);
            if !done.contains(q) && dist.get(q).is_none_or(|old| d < *old) {
                dist.insert(*q, d);
                heap.push(Reverse((d, *q)));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The full-label reference search path() replaced (kept to prove the order is unchanged).
#[cfg(test)]
pub(crate) fn path_reference(g: &PlaceGraph, a: PlaceId, b: PlaceId, o: &PathOpts) -> Option<Vec<usize>> {
    if a == b {
        return Some(vec![]);
    }
    let adj = adjacency(g, o);
    if !adj.contains_key(&a) || !adj.contains_key(&b) {
        return None;
    }
    type Label = (f64, usize, Vec<PlaceId>, Vec<usize>);
    let better = |x: &Label, y: &Label| -> bool {
        match x.0.total_cmp(&y.0) {
            core::cmp::Ordering::Less => true,
            core::cmp::Ordering::Greater => false,
            core::cmp::Ordering::Equal => (x.1, &x.2) < (y.1, &y.2),
        }
    };
    let mut best: BTreeMap<PlaceId, Label> = BTreeMap::new();
    best.insert(a, (0.0, 0, vec![a], vec![]));
    let mut done: BTreeSet<PlaceId> = BTreeSet::new();
    loop {
        let mut cur: Option<(PlaceId, Label)> = None;
        for (p, l) in &best {
            if done.contains(p) {
                continue;
            }
            if cur.as_ref().is_none_or(|(_, c)| better(l, c)) {
                cur = Some((*p, l.clone()));
            }
        }
        let (p, lab) = cur?;
        if p == b {
            return Some(lab.3);
        }
        done.insert(p);
        if let Some(ns) = adj.get(&p) {
            for (q, (w, li)) in ns {
                if done.contains(q) {
                    continue;
                }
                let mut seq = lab.2.clone();
                seq.push(*q);
                let mut links = lab.3.clone();
                links.push(*li);
                let cand: Label = (lab.0 + w, lab.1 + 1, seq, links);
                if best.get(q).is_none_or(|old| better(&cand, old)) {
                    best.insert(*q, cand);
                }
            }
        }
    }
}

/// Places of a kind, sorted by id.
pub fn places_of_kind(g: &PlaceGraph, k: PlaceKind) -> Vec<PlaceId> {
    let mut v: Vec<PlaceId> = g.places.iter().filter(|p| p.kind == k).map(|p| p.id).collect();
    v.sort();
    v
}

/// Set a door's state (Python with_door). False if the door is unknown or the state is not allowed
/// (locking an unlockable door).
pub fn set_door_state(g: &mut PlaceGraph, d: DoorId, s: DoorState) -> bool {
    match g.doors.iter_mut().find(|x| x.id == d) {
        Some(door) if s != DoorState::Locked || door.lockable => {
            door.state = s;
            true
        }
        _ => false,
    }
}

/// Place of an address: a full address -> its hall or room0; a building -> its stairs, hall, yard or room0.
pub fn place_of_address(m: &SiteMap, addr: &Address) -> Option<PlaceId> {
    let base = addr.base_key();
    if addr.flat.is_some() {
        return ["hall", "room0"].iter().find_map(|r| m.get(&format!("{base}.{r}")));
    }
    ["stairs", "hall", "yard", "room0"].iter().find_map(|r| m.get(&format!("{base}.{r}")))
}

/// Whether the place's door on a link can be passed (an opening or an open door).
pub fn can_pass(g: &PlaceGraph, l: &Link) -> bool {
    match l.door_id {
        None => true,
        Some(d) => g.doors.iter().find(|x| x.id == d).is_none_or(Door::passable),
    }
}

/// Fixtures shared by the crate's tests.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use we_core::id::CellId;
    use we_environ::dwelling::{build_dwelling, DwellingClimate};

    pub(crate) fn build(class: HousingClass, tech: TechTier) -> Build {
        build_dwelling(class, tech, &DwellingClimate::default(), 1, Some(5000), 1.71)
    }

    pub(crate) fn plain(id: u64, kind: PlaceKind, area: Option<f64>) -> Place {
        Place {
            id: PlaceId(id),
            key: format!("p{id}"),
            kind,
            name: None,
            capacity: capacity_of(area),
            light: light_of(kind),
            medium: PlaceMedium::Land,
            cell: None,
            hide_spots: None,
            cover: None,
            area_m2: area,
            parent: None,
            address: None,
            tags: vec![],
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    /// a -(street 50 m)- b -(door 50 m, open)- c.
    pub(crate) fn two_link_graph() -> (PlaceGraph, PlaceId, PlaceId, DoorId) {
        let d = DoorId(77);
        let mut door = Door::new(d, DoorKind::Door, DoorState::Open);
        door.wood_g = Some(0.45);
        let g = PlaceGraph {
            seed: WorldSeed(1),
            settlement: SiteId { cell: CellId(0), nth: 0 },
            places: vec![plain(1, PlaceKind::Street, Some(100.0)), plain(2, PlaceKind::Street, Some(100.0)), plain(3, PlaceKind::Room, Some(20.0))],
            links: vec![
                Link { a: PlaceId(1), b: PlaceId(2), kind: LinkKind::Street, length_m: Some(50.0), door_id: None },
                Link { a: PlaceId(2), b: PlaceId(3), kind: LinkKind::Door, length_m: Some(50.0), door_id: Some(d) },
            ],
            doors: vec![door],
            home: None,
            work: None,
        };
        (g, PlaceId(1), PlaceId(3), d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_of(n: u64, links: &[(u64, u64, u8, Option<f64>)]) -> PlaceGraph {
        let (mut g, ..) = super::tests_support::two_link_graph();
        g.places = (1..=n).map(|i| super::tests_support::plain(i, PlaceKind::Street, Some(100.0))).collect();
        g.doors.clear();
        g.links = links
            .iter()
            .map(|&(a, b, k, len)| {
                let kind = [LinkKind::Street, LinkKind::Door, LinkKind::Window, LinkKind::Road][k as usize % 4];
                Link { a: PlaceId(a), b: PlaceId(b), kind, length_m: len, door_id: None }
            })
            .collect();
        g
    }

    /// The whole way counts, not the first link; an unknown length is estimated, not free; of places
    /// equally far the lowest id is taken, also behind a link of 0 m.
    #[test]
    fn nearest_where_is_by_the_whole_way() {
        // 5 = start, 4 = a hall; 1, 2 and 3 are accepted
        let near = |links: &[(u64, u64, u8, Option<f64>)]| nearest_where(&graph_of(5, links), PlaceId(5), &PathOpts::default(), |p| p.id.0 <= 3).map(|p| p.0);
        assert_eq!(near(&[(5, 4, 1, Some(5.0)), (4, 3, 1, Some(5.0)), (5, 2, 1, Some(12.0))]), Some(3), "10 m through the hall, 12 m straight");
        assert_eq!(near(&[(5, 4, 1, Some(5.0)), (4, 3, 1, Some(9.0)), (5, 2, 1, Some(12.0))]), Some(2), "14 m through the hall, 12 m straight");
        assert_eq!(near(&[(5, 3, 1, Some(20.0)), (5, 2, 0, None)]), Some(3), "an unknown length is not 0 m");
        assert_eq!(near(&[(5, 3, 1, Some(10.0)), (5, 2, 1, Some(10.0))]), Some(2), "equally far");
        assert_eq!(near(&[(5, 3, 1, Some(10.0)), (5, 2, 1, Some(10.0)), (3, 1, 1, Some(0.0))]), Some(1), "equally far behind a link of 0 m");
        assert_eq!(near(&[(5, 4, 1, Some(5.0))]), None, "no way to an accepted place");
        let g = graph_of(2, &[(1, 2, 1, Some(1.0))]);
        assert_eq!(nearest_where(&g, PlaceId(2), &PathOpts::default(), |_| true), Some(PlaceId(2)), "the start counts itself");
        assert_eq!(nearest_where(&g, PlaceId(9), &PathOpts::default(), |_| true), None, "not a place of the graph");
    }

    /// SPEC5-06: the heap search returns exactly what the full-label search returns, on a uniform grid
    /// where nearly every route ties on weight and hops (the lexicographic rule decides).
    #[test]
    fn path_heap_matches_reference_on_tied_grid() {
        let w = 9u64;
        let mut links = vec![];
        for y in 0..w {
            for x in 0..w {
                let i = y * w + x + 1;
                if x + 1 < w {
                    links.push((i, i + 1, 0u8, Some(1.0)));
                }
                if y + 1 < w {
                    links.push((i, i + w, 0u8, Some(1.0)));
                }
            }
        }
        let g = graph_of(w * w, &links);
        let o = PathOpts::default();
        for a in 1..=w * w {
            for b in [1, w, w * w / 2 + 1, w * w - w + 1, w * w] {
                assert_eq!(path(&g, PlaceId(a), PlaceId(b), &o), path_reference(&g, PlaceId(a), PlaceId(b), &o), "{a} -> {b}");
            }
        }
    }

    /// SPEC5-06: a long route stays fast (the full-label search cloned the whole sequence on every
    /// relaxation and scanned every label on every extraction: O(V^2 L)).
    #[test]
    fn path_long_line_is_linear_enough() {
        let n = 20_000u64;
        let links: Vec<_> = (1..n).map(|i| (i, i + 1, 0u8, Some(1.0))).collect();
        let g = graph_of(n, &links);
        let t0 = std::time::Instant::now();
        let p = path(&g, PlaceId(1), PlaceId(n), &PathOpts::default()).unwrap();
        // The heap search takes milliseconds here; the full-label search took ~27 s (measured).
        assert!(t0.elapsed().as_secs_f64() < 10.0, "path() took {:?}", t0.elapsed());
        assert_eq!(p.len() as u64, n - 1);
        assert_eq!(p, (0..(n - 1) as usize).collect::<Vec<_>>());
    }

    proptest::proptest! {
        /// SPEC5-06: random small graphs (parallel links, unknown lengths, windows, zero and tied weights,
        /// non-integer sums): path() equals the reference search for every pair, windows on and off.
        #[test]
        fn path_heap_matches_reference(
            n in 2u64..9,
            raw in proptest::collection::vec((1u64..9, 1u64..9, 0u8..4, proptest::option::of(proptest::sample::select(vec![0.0f64, 0.1, 0.2, 0.3, 1.0, 2.0, 3.0]))), 0..24),
            windows in proptest::bool::ANY,
        ) {
            let links: Vec<_> = raw.into_iter().map(|(a, b, k, l)| (1 + (a - 1) % n, 1 + (b - 1) % n, k, l)).collect();
            let g = graph_of(n, &links);
            let o = PathOpts { windows, street_unknown_m: 0.3, other_unknown_m: 0.1 };
            for a in 1..=n + 1 {
                for b in 1..=n + 1 {
                    proptest::prop_assert_eq!(path(&g, PlaceId(a), PlaceId(b), &o), path_reference(&g, PlaceId(a), PlaceId(b), &o), "{} -> {}", a, b);
                }
            }
        }
    }
    use we_contracts::validate::Record;
    use we_core::id::CellId;
    use we_environ::dwelling::{build_dwelling, DwellingClimate};

    pub(crate) fn site(people: i64, tech: Option<TechTier>) -> SettlementInfo {
        SettlementInfo { site: SiteId { cell: CellId(7), nth: 0 }, planet: None, people, tech, is_land: true }
    }
    pub(crate) fn hh(class: HousingClass, flat: Option<u32>) -> Household {
        Household { address: Address { street: 3, house: 7, flat }, housing: class, workplace: None, holders: vec![ActorId::Person(PersonId(1))], members: vec![PersonId(1)] }
    }
    pub(crate) fn build(class: HousingClass, tech: TechTier) -> Build {
        build_dwelling(class, tech, &DwellingClimate::default(), 1, Some(5000), 1.71)
    }

    #[test]
    fn geometry() {
        assert_eq!(capacity_of(Some(10.0)), Some(20));
        assert_eq!(capacity_of(Some(0.3)), Some(1));
        assert_eq!(capacity_of(None), None);
        assert!((mean_city_trip_m(20_000) - 2312.97).abs() < 0.01, "{}", mean_city_trip_m(20_000));
        assert!((settlement_area_km2(10.0) - 0.1681).abs() < 1e-12);
    }

    #[test]
    fn flat_graph() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(9)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        for k in ["bld.s3.h7.f9.hall", "bld.s3.h7.f9.kitchen", "bld.s3.h7.f9.room0", "bld.s3.h7.stairs", "street.home"] {
            assert!(m.has(k), "{k}");
        }
        assert!(m.graph.check().is_ok(), "{:?}", m.graph.check());
        assert!(m.graph.is_connected());
        // flat 9, 4 per floor -> floor 2 -> climb = 2 floor_m
        let hall = m.get("bld.s3.h7.f9.hall").unwrap();
        let st = m.get("bld.s3.h7.stairs").unwrap();
        let l = link_between(&m.graph, hall, st).unwrap();
        assert_eq!(l.kind, LinkKind::Stairs);
        assert!((l.length_m.unwrap() - 2.0 * b.floor_m).abs() < 1e-9);
        assert_eq!(m.graph.home, Some(hall));
        // a village shop exists for a town
        assert!(m.has("pub.shop"));
    }

    /// REQ-SPACE-2, 3, 5 (DECISIONS 61): the natural key is in 'key' and no display name is made up, the
    /// address is typed, and a room belongs to the entry of its dwelling, the entry to the stairs.
    #[test]
    fn places_carry_key_address_and_parent() {
        let cfg = SpaceConfig::default();
        for (class, flat, entry, stairs) in [
            (HousingClass::Flat, Some(9), "bld.s3.h7.f9.hall", true),
            (HousingClass::RoomInFlat, Some(9), "bld.s3.h7.f9.hall", true),
            (HousingClass::Dorm, Some(9), "bld.s3.h7.f9.hall", true),
            (HousingClass::House, None, "bld.s3.h7.hall", false),
            (HousingClass::RoomInHouse, None, "bld.s3.h7.hall", false),
        ] {
            let b = build(class, TechTier::Modern);
            let mut m = build_places(WorldSeed(1), &hh(class, flat), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
            // a second dwelling of the same building shares its stairs
            let next = Address { street: 3, house: if stairs { 7 } else { 8 }, flat: flat.map(|f| f + 1) };
            let e2 = add_dwelling(&mut m, &next, class, &[], &b, &cfg).unwrap();
            assert!(m.graph.check().is_ok(), "{class:?} {:?}", m.graph.check());
            assert!(m.graph.places.iter().all(|p| p.name.is_none() && m.get(&p.key) == Some(p.id) && m.key_of(p.id) == Some(p.key.as_str())), "{class:?}");
            let addr = Address { street: 3, house: 7, flat };
            let entry = m.get(entry).unwrap();
            let up = if stairs { m.get("bld.s3.h7.stairs") } else { None };
            assert_eq!(m.place(entry).unwrap().parent, up, "{class:?}");
            assert_eq!(m.place(e2).unwrap().parent, up, "{class:?}");
            assert_eq!(m.place(m.get("street.home").unwrap()).unwrap().address, None);
            if let Some(s) = up {
                let s = m.place(s).unwrap();
                assert_eq!((s.address, s.parent), (Some(addr.building()), None), "{class:?}");
            }
            let room = m.place(m.get(&format!("{}.room0", addr.base_key())).unwrap()).unwrap();
            assert_eq!((room.address, room.parent), (Some(addr), Some(entry)), "{class:?}");
        }
    }

    /// DECISIONS 61: the ids of places and doors come from the literal s09 key texts ("bld.s3.h7..."), not
    /// from the text form of the address ("s3.h7..."), so the typed address moves no id. Every room of
    /// every flat, added later or not, is under its own hall, and the halls are under the shared stairs.
    #[test]
    fn ids_come_from_the_literal_keys_and_flats_hang_on_the_stairs() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let mut m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(9)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        add_dwelling(&mut m, &Address { street: 3, house: 7, flat: Some(2) }, HousingClass::Flat, &[], &b, &cfg).unwrap();
        // the street number of a key is taken modulo 100 000
        add_dwelling(&mut m, &Address { street: 100_004, house: 1, flat: None }, HousingClass::House, &[], &b, &cfg).unwrap();
        assert!(m.graph.check().is_ok(), "{:?}", m.graph.check());

        let k = Keyer::new(WorldSeed(1), SiteId { cell: CellId(7), nth: 0 }, None);
        for key in ["street.home", "pub.shop", "bld.s3.h7.stairs", "bld.s3.h7.f9.hall", "bld.s3.h7.f9.room0", "bld.s3.h7.f2.kitchen", "street.bld_s4_h1", "bld.s4.h1.hall", "bld.s4.h1.yard"] {
            assert_eq!(m.get(key), Some(k.place(key)), "{key}");
            assert_eq!(m.key_of(k.place(key)), Some(key));
        }
        assert!(m.graph.places.iter().all(|p| p.id == k.place(&p.key)));
        for key in ["door.pub.shop", "door.bld.s3.h7.stairs.street", "door.bld.s3.h7.f9.hall.stairs", "door.bld.s3.h7.f9.room0.street", "door.bld.s3.h7.f2.hall.kitchen", "door.bld.s4.h1.yard.street"] {
            assert!(m.graph.door(k.door(key)).is_ok(), "{key}");
        }

        for flat in ["bld.s3.h7.f9", "bld.s3.h7.f2"] {
            let hall = m.get(&format!("{flat}.hall")).unwrap();
            let rooms: Vec<&Place> = m.graph.places.iter().filter(|p| p.key.starts_with(&format!("{flat}.")) && p.id != hall).collect();
            assert!(rooms.len() >= 2, "{flat}: a kitchen and a room");
            assert!(rooms.iter().all(|p| p.parent == Some(hall)), "{flat}");
            assert_eq!(m.place(hall).unwrap().parent, m.get("bld.s3.h7.stairs"), "{flat}");
        }
        assert_eq!(m.place(k.place("bld.s3.h7.stairs")).unwrap().parent, None);
    }

    #[test]
    fn flat_entrance_is_hall_stairs() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(9)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let hall = m.get("bld.s3.h7.f9.hall").unwrap();
        let room0 = m.get("bld.s3.h7.f9.room0").unwrap();
        let st = m.get("bld.s3.h7.stairs").unwrap();
        let entry = link_between(&m.graph, hall, st).unwrap().door_id.unwrap();
        let inner_link = link_between(&m.graph, hall, room0).unwrap().clone();
        let inner = inner_link.door_id.unwrap();
        assert_eq!(crate::doors::scene_link(&m, hall), Some(entry));
        assert!(m.entrances.contains(&entry) && m.sealed_entrances.contains(&entry));
        assert!(!m.entrances.contains(&inner));
        // the inner room door keeps its drawn fallback with a gap, not the 30 dB entrance norm
        let d = m.graph.doors.iter().find(|x| x.id == inner).unwrap();
        let sealed = m.sealed_entrances.contains(&inner);
        let (db, gap) = crate::doors::sound_loss_db(&inner_link, Some(d), sealed, Some(&b));
        assert_eq!(db, d.sound_loss_db);
        assert!(gap.is_some());
        assert!((db - crate::doors::DWELLING_DOOR_DB).abs() > 1e-9);
    }

    #[test]
    fn house_hall_yard_is_scene_door_but_not_sealed() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::House, TechTier::Modern);
        let m = build_places(WorldSeed(1), &hh(HousingClass::House, None), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let hall = m.get("bld.s3.h7.hall").or_else(|| m.graph.places.iter().find(|p| p.key.ends_with(".hall")).map(|p| p.id)).unwrap();
        let yard = m.graph.places.iter().find(|p| p.key.ends_with(".yard")).map(|p| p.id).unwrap();
        let d = link_between(&m.graph, hall, yard).unwrap().door_id.unwrap();
        assert_eq!(crate::doors::scene_link(&m, hall), Some(d));
        assert!(!m.sealed_entrances.contains(&d));
    }

    #[test]
    fn bus_only_station_keeps_key() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::House, TechTier::Medieval);
        let h = hh(HousingClass::House, None);
        let m = build_places(WorldSeed(1), &h, &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let p = m.place(m.get("pub.station").unwrap()).unwrap();
        let stop = p.tags.iter().any(|t| t.as_str() == tags::STOP);
        assert_eq!(stop, !m.modes.contains(&TransportMode::Train));
        assert!(!m.has("pub.stop"));
    }

    #[test]
    fn public_places_by_kind() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::House, TechTier::Medieval);
        let h = hh(HousingClass::House, None);
        let v = build_places(WorldSeed(1), &h, &site(500, Some(TechTier::Medieval)), None, &[], &b, &cfg);
        assert!(v.has("pub.shop"));
        let ham = build_places(WorldSeed(1), &h, &site(50, Some(TechTier::Medieval)), None, &[], &b, &cfg);
        assert!(!ham.has("pub.shop"));
        let wild = build_places(WorldSeed(1), &h, &site(0, Some(TechTier::Medieval)), None, &[], &b, &cfg);
        assert!(!wild.has("pub.shop"));
        let bus = build_places(WorldSeed(1), &h, &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        assert!(bus.has("pub.station"), "modern has trains");
        // no water on land without a grid -> no pier
        assert!(!bus.has("pub.pier"));
        let mut sea = site(5000, Some(TechTier::Modern));
        sea.is_land = false;
        let p = build_places(WorldSeed(1), &h, &sea, None, &[], &b, &cfg);
        assert!(p.has("pub.pier") && p.has("water.0"));
    }

    #[test]
    fn same_building_shares_stairs() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let mut m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(1)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let st = m.get("bld.s3.h7.stairs").unwrap();
        let before = m.graph.links.iter().filter(|l| (l.a == st || l.b == st) && m.place(l.other(st).unwrap()).unwrap().kind == PlaceKind::Street).count();
        let e = add_dwelling(&mut m, &Address { street: 3, house: 7, flat: Some(2) }, HousingClass::Flat, &[], &b, &cfg).unwrap();
        let after = m.graph.links.iter().filter(|l| (l.a == st || l.b == st) && m.place(l.other(st).unwrap()).unwrap().kind == PlaceKind::Street).count();
        assert_eq!(before, after);
        assert_eq!(before, 1);
        assert_eq!(m.graph.places.iter().filter(|p| p.key.ends_with(".stairs")).count(), 1);
        assert_eq!(add_dwelling(&mut m, &Address { street: 3, house: 7, flat: Some(2) }, HousingClass::Flat, &[], &b, &cfg), Ok(e), "idempotent");
        // a new building gets its own street
        add_dwelling(&mut m, &Address { street: 4, house: 1, flat: None }, HousingClass::House, &[], &b, &cfg).unwrap();
        assert!(m.has("street.bld_s4_h1"));
        assert!(m.graph.check().is_ok());
        assert!(m.graph.is_connected());
    }

    /// Stairs without a street are an error and no made-up street: neither the place 0 nor "street.home",
    /// onto which the building does not open. The refused call adds nothing.
    #[test]
    fn stairs_without_a_street_take_no_new_flat() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let mut m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(1)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let st = m.get("bld.s3.h7.stairs").unwrap();
        let street = m.get("street.home").unwrap();
        m.graph.links.retain(|l| l.other(st) != Some(street));
        let size = (m.graph.places.len(), m.graph.links.len(), m.graph.doors.len());
        let r = add_dwelling(&mut m, &Address { street: 3, house: 7, flat: Some(2) }, HousingClass::Flat, &[], &b, &cfg);
        assert_eq!(r, Err(SpaceError::NoStreet("bld.s3.h7.stairs".into())));
        assert_eq!((m.graph.places.len(), m.graph.links.len(), m.graph.doors.len()), size);
    }

    #[test]
    fn paths() {
        let cfg = SpaceConfig::default();
        let b = build(HousingClass::Flat, TechTier::Modern);
        let m = build_places(WorldSeed(1), &hh(HousingClass::Flat, Some(1)), &site(5000, Some(TechTier::Modern)), None, &[], &b, &cfg);
        let room = m.get("bld.s3.h7.f1.room0").unwrap();
        let street = m.get("street.home").unwrap();
        let p = path(&m.graph, room, street, &m.path_opts(false)).unwrap();
        assert!(p.iter().all(|i| m.graph.links[*i].kind != LinkKind::Window), "no window links");
        let kinds: Vec<LinkKind> = p.iter().map(|i| m.graph.links[*i].kind).collect();
        assert_eq!(kinds, vec![LinkKind::Door, LinkKind::Stairs, LinkKind::Door], "room -> hall -> stairs -> street");
        let pw = path(&m.graph, room, street, &m.path_opts(true)).unwrap();
        assert_eq!(pw.len(), 1);
        assert_eq!(path(&m.graph, room, room, &m.path_opts(false)), Some(vec![]));
        assert_eq!(neighbors(&m.graph, room).len(), 2);
        assert_eq!(place_of_address(&m, &Address { street: 3, house: 7, flat: Some(1) }), m.get("bld.s3.h7.f1.hall"));
        assert_eq!(place_of_address(&m, &Address { street: 3, house: 7, flat: None }), m.get("bld.s3.h7.stairs"));
    }

    #[test]
    fn grid_and_determinism() {
        let cfg = SpaceConfig::default();
        let mut tiles = vec![vec![Tile::Open; GRID]; GRID];
        for row in tiles.iter_mut().take(5) {
            for t in row.iter_mut() {
                *t = Tile::Sea;
            }
        }
        we_environ::terrain::lay_out(&mut tiles, SettlementKind::Village, we_core::rng::Stream::root(WorldSeed(3)), "t");
        let b = build(HousingClass::House, TechTier::Medieval);
        let jobs = vec![
            Job { person: Some(PersonId(10)), workplace: WorkplaceRef { key: "smithy".into(), kind: PlaceKind::Work } },
            Job { person: Some(PersonId(11)), workplace: WorkplaceRef { key: "market".into(), kind: PlaceKind::Market } },
        ];
        let mut h = hh(HousingClass::House, None);
        h.workplace = Some(WorkplaceRef { key: "mill".into(), kind: PlaceKind::Work });
        let st = site(800, Some(TechTier::Medieval));
        let a = build_places(WorldSeed(3), &h, &st, Some(&tiles), &jobs, &b, &cfg);
        let c = build_places(WorldSeed(3), &h, &st, Some(&tiles), &jobs, &b, &cfg);
        assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&c).unwrap(), "I2 determinism");
        assert!(a.graph.check().is_ok(), "{:?}", a.graph.check());
        assert!(a.graph.is_connected());
        assert!(a.has("water.0"));
        assert!(a.has("pub.pier"), "medieval boats on water");
        assert_eq!(a.work_of.get(&PersonId(10)), a.get("pub.smithy").as_ref());
        assert_eq!(a.work_of.get(&PersonId(1)), a.get("work.mill").as_ref());
        assert!(a.graph.links.iter().all(|l| l.a != l.b));
        for l in &a.graph.links {
            if l.kind == LinkKind::Window {
                assert_eq!(l.length_m, Some(0.0), "I3");
            }
        }
    }

    #[test]
    fn grid_helpers() {
        let mut t = vec![vec![Tile::Open; 5]; 5];
        t[2][1] = Tile::House;
        t[2][2] = Tile::House;
        t[1][1] = Tile::Street;
        let c = components(&t, Tile::House);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].len(), 2);
        assert_eq!(front(&t, &c[0]), Some((1, 1)));
        let p = cell_path(&t, (0, 0), (1, 2), we_environ::consts::Medium::Land).unwrap();
        assert_eq!(*p.last().unwrap(), (1, 2), "target may be impassable");
        assert_eq!(cell_metres(&p), 30.0);
        assert!(cell_path(&t, (0, 0), (9, 9), we_environ::consts::Medium::Land).is_none());
    }

    #[test]
    fn wild() {
        let cfg = SpaceConfig::default();
        assert!((sky_light(0.6, 0.55, 5.0) - 0.43836).abs() < 1e-5);
        assert!((sight_path_m(60.0, 50.0) - 44.64).abs() < 0.01);
        assert!((sight_path_m(70.0, 10.0) - 9.73).abs() < 0.01);
        let b = build(HousingClass::House, TechTier::Medieval);
        let mut m = build_places(WorldSeed(1), &hh(HousingClass::House, None), &site(50, Some(TechTier::Medieval)), None, &[], &b, &cfg);
        let front = m.get("street.home").unwrap();
        let w = add_wild_places(&mut m, &BiomeKey::new("temperate_forest").unwrap(), 0.6, front, &cfg);
        assert_eq!(w.len(), 2);
        let field = m.place(m.get("field.0").unwrap()).unwrap();
        assert_eq!(field.hide_spots, Some(40));
        let forest = m.place(m.get("wild.forest").unwrap()).unwrap();
        assert_eq!(forest.hide_spots, Some(1344));
        assert!(add_wild_places(&mut m, &BiomeKey::new("ocean").unwrap(), 0.0, front, &cfg).is_empty());
        assert!(m.graph.check().is_ok());
    }
}
