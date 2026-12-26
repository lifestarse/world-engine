//! Places, links, doors, the place graph, whereabouts, materials and building choice (s01 3.11).

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::simple::SimpleMap;
use crate::validate::{is_default, is_true, yes, Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::Hash128;
use we_core::error::InvalidReason;
use we_core::geo::Xy;
use we_core::time::Instant;

/// Address of a dwelling or a building: typed data, rendered by clients. The only address type of the
/// engine (DECISIONS 61).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub street: u32,
    pub house: u32,
    /// None = the whole house or building. Always written (null when None): the world state stores it so.
    pub flat: Option<u32>,
}

impl core::fmt::Display for Address {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.flat {
            Some(fl) => write!(f, "s{}.h{}.f{}", self.street, self.house, fl),
            None => write!(f, "s{}.h{}", self.street, self.house),
        }
    }
}

impl Address {
    /// Parses the 'Display' form back; any other text (signs and leading zeros too) is None.
    pub fn parse(s: &str) -> Option<Address> {
        let mut it = s.split('.');
        let street = it.next()?.strip_prefix('s')?.parse().ok()?;
        let house = it.next()?.strip_prefix('h')?.parse().ok()?;
        let flat = match it.next() {
            Some(f) => Some(f.strip_prefix('f')?.parse().ok()?),
            None => None,
        };
        let a = Address { street, house, flat };
        (a.to_string() == s).then_some(a)
    }
    /// The building the dwelling is in (no flat).
    pub fn building(&self) -> Address {
        Address { flat: None, ..*self }
    }
    /// Place key prefix of the building: "bld.s{street % 100000}.h{house}".
    pub fn building_key(&self) -> String {
        format!("bld.s{}.h{}", self.street % 100_000, self.house)
    }
    /// Place key prefix of the dwelling: the building key plus ".f{flat}".
    pub fn base_key(&self) -> String {
        match self.flat {
            Some(f) => format!("{}.f{}", self.building_key(), f),
            None => self.building_key(),
        }
    }
}

/// A node of a settlement place graph (DECISIONS 61).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub id: PlaceId,
    /// Natural dotted key ("bld.s3.h7.f1.hall", "pub.shop"), unique in the graph; never display text.
    pub key: String,
    pub kind: PlaceKind,
    /// Display name only; None = the place has no name of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// area / standing area per person (Fruin); None if no area.
    pub capacity: Option<u32>,
    pub light: Light,
    pub medium: PlaceMedium,
    /// Scene cell; None = outside the 410 x 410 m scene plot.
    pub cell: Option<(i32, i32)>,
    pub hide_spots: Option<u32>,
    /// 0..1.
    pub cover: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_m2: Option<f64>,
    /// The place this one belongs to (DECISIONS 61). A room's parent is the entry place of its dwelling;
    /// the entry of a flat has the stairs place of its building as parent. 'PlaceGraph' checks that the
    /// parent is in the graph, that the chain of parents ends, and that a place and its parent, when both
    /// have an address, are in the same building.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<PlaceId>,
    /// Dwelling of a room, or building (no flat) of its shared places; None = not in a dwelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<Address>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<PropKey>,
    /// Share of outdoor light under canopy 0..1; None = open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky_light: Option<f64>,
    /// Wild places only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub biome: Option<BiomeKey>,
    /// Free ray length; None = no screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sight_path_m: Option<f64>,
}

impl Place {
    /// \[NEW\] Is the place inside a building (w3 3.2): light class not outdoor and not a water medium.
    pub fn is_indoors(&self) -> bool {
        self.light != Light::Outdoor && self.medium != PlaceMedium::Water
    }
}

impl Record for Place {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.non_empty("place.key", &self.key);
        e.opt_share("place.cover", self.cover);
        e.opt_positive("place.area_m2", self.area_m2);
        e.opt_share("place.sky_light", self.sky_light);
        e.opt_positive("place.sight_path_m", self.sight_path_m);
        e.rule(self.parent == Some(self.id), "place.parent", "a place inside itself");
        e.finish()
    }
}

/// A link between two places.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub a: PlaceId,
    pub b: PlaceId,
    pub kind: LinkKind,
    /// None = not derivable (area or floors not set).
    pub length_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door_id: Option<DoorId>,
}

impl Link {
    /// The other end, if 'p' is an end.
    pub fn other(&self, p: PlaceId) -> Option<PlaceId> {
        if self.a == p {
            Some(self.b)
        } else if self.b == p {
            Some(self.a)
        } else {
            None
        }
    }
}

impl Record for Link {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.a == self.b, "link.b", "no loops");
        e.opt_nonneg("link.length_m", self.length_m);
        e.finish()
    }
}

/// A bar across a door: F_break = 2 MOR b h^2 / (3 L).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorBar {
    pub mat: MaterialKey,
    pub b_m: f64,
    /// Along the direction of the blow.
    pub h_m: f64,
    /// Span between supports.
    pub span_m: f64,
}

/// Fasteners of a door (strap: D = sqrt(4A/pi)).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fastener {
    pub kind: FastenerKind,
    pub n: u32,
    pub d_m: f64,
    pub l_m: f64,
}

/// Legacy screw inputs (n, D, L); 'fastener' wins when both are set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screws(pub u32, pub f64, pub f64);

/// Breaking force of a bar in bending, N (MOR in Pa; b, h, span in m).
pub fn bar_break_n(mor_pa: f64, b_m: f64, h_m: f64, span_m: f64) -> Option<f64> {
    if [mor_pa, b_m, h_m, span_m].iter().all(|x| x.is_finite() && *x > 0.0) {
        Some(2.0 * mor_pa * b_m * h_m * h_m / (3.0 * span_m))
    } else {
        None
    }
}

/// A door, window or gate. A door with no construction inputs serialises to exactly
/// {id, kind, state, key_holders, see_through, sound_loss_db, strength_n}.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Door {
    pub id: DoorId,
    pub kind: DoorKind,
    pub state: DoorState,
    /// Who holds a key (verified against their items).
    pub key_holders: Vec<ActorId>,
    pub see_through: bool,
    /// Attenuation when closed.
    pub sound_loss_db: f64,
    /// Resistance to a blow, N; None = no inputs.
    pub strength_n: Option<f64>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub lockable: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub bell: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub peephole: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_mat: Option<MaterialKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar: Option<DoorBar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fastener: Option<Fastener>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wood_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screws: Option<Screws>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glass_m: Option<f64>,
}

impl Door {
    pub fn new(id: DoorId, kind: DoorKind, state: DoorState) -> Door {
        Door {
            id,
            kind,
            state,
            key_holders: Vec::new(),
            see_through: false,
            sound_loss_db: 0.0,
            strength_n: None,
            lockable: true,
            bell: false,
            peephole: false,
            leaf_mat: None,
            bar: None,
            fastener: None,
            thickness_m: None,
            wood_g: None,
            screws: None,
            leaf_kg: None,
            glass_m: None,
        }
    }
    /// Same door, other state; all inputs kept.
    pub fn with_state(&self, s: DoorState) -> Door {
        Door { state: s, ..self.clone() }
    }
    pub fn passable(&self) -> bool {
        self.state == DoorState::Open
    }
}

impl Record for Door {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("door.sound_loss_db", self.sound_loss_db);
        e.opt_positive("door.strength_n", self.strength_n);
        e.opt_positive("door.thickness_m", self.thickness_m);
        e.opt_positive("door.wood_g", self.wood_g);
        e.opt_positive("door.leaf_kg", self.leaf_kg);
        e.opt_positive("door.glass_m", self.glass_m);
        if let Some(b) = &self.bar {
            e.positive("door.bar.b_m", b.b_m);
            e.positive("door.bar.h_m", b.h_m);
            e.positive("door.bar.span_m", b.span_m);
        }
        if let Some(f) = &self.fastener {
            e.rule(f.n == 0, "door.fastener.n", "at least one fastener");
            e.positive("door.fastener.d_m", f.d_m);
            e.positive("door.fastener.l_m", f.l_m);
        }
        if let Some(Screws(n, d, l)) = &self.screws {
            e.rule(*n == 0, "door.screws.n", "at least one screw");
            e.positive("door.screws.d_m", *d);
            e.positive("door.screws.l_m", *l);
        }
        e.rule(self.state == DoorState::Locked && !self.lockable, "door.state", "locked but not lockable");
        e.finish()
    }
}

/// The place graph of a settlement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceGraph {
    pub seed: we_core::id::WorldSeed,
    pub settlement: SiteId,
    pub places: Vec<Place>,
    pub links: Vec<Link>,
    pub doors: Vec<Door>,
    pub home: Option<PlaceId>,
    pub work: Option<PlaceId>,
}

impl PlaceGraph {
    pub fn place(&self, id: PlaceId) -> Result<&Place, ContractError> {
        self.places.iter().find(|p| p.id == id).ok_or_else(|| ContractError::not_found("place", id))
    }
    pub fn door(&self, id: DoorId) -> Result<&Door, ContractError> {
        self.doors.iter().find(|d| d.id == id).ok_or_else(|| ContractError::not_found("door", id))
    }
    /// Replace the door with the same id.
    pub fn with_door(&self, d: Door) -> Result<PlaceGraph, ContractError> {
        let mut g = self.clone();
        let slot = g.doors.iter_mut().find(|x| x.id == d.id).ok_or_else(|| ContractError::not_found("door", d.id))?;
        *slot = d;
        Ok(g)
    }
    /// Neighbours of a place in link order, with the link.
    pub fn neighbors(&self, p: PlaceId) -> Vec<(PlaceId, &Link)> {
        self.links.iter().filter_map(|l| l.other(p).map(|o| (o, l))).collect()
    }
    /// \[NEW\] Places reachable from 'from' (through any link, doors ignored), sorted.
    pub fn reachable(&self, from: PlaceId) -> BTreeSet<PlaceId> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(p) = stack.pop() {
            if seen.insert(p) {
                for (o, _) in self.neighbors(p) {
                    if !seen.contains(&o) {
                        stack.push(o);
                    }
                }
            }
        }
        seen
    }
    /// The graph is connected (wave-3 gate: place graph connected).
    pub fn is_connected(&self) -> bool {
        match self.places.first() {
            None => true,
            Some(p) => self.reachable(p.id).len() == self.places.len(),
        }
    }
    /// Does a chain of parents come back to a place it has passed? A place that is its own parent is
    /// left out: 'Place::errors' reports it.
    fn has_parent_cycle(&self) -> bool {
        let parents: BTreeMap<PlaceId, PlaceId> = self.places.iter().filter_map(|p| p.parent.filter(|x| *x != p.id).map(|x| (p.id, x))).collect();
        // Places whose chain is known to end: each place is walked once.
        let mut ends: BTreeSet<PlaceId> = BTreeSet::new();
        for start in parents.keys() {
            let mut path = BTreeSet::new();
            let mut cur = Some(*start);
            while let Some(id) = cur.filter(|x| !ends.contains(x)) {
                if !path.insert(id) {
                    return true;
                }
                cur = parents.get(&id).copied();
            }
            ends.append(&mut path);
        }
        false
    }
}

impl Record for PlaceGraph {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.unique("graph.places", &self.places, |p| p.id);
        e.unique("graph.doors", &self.doors, |d| d.id);
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        if !self.places.iter().all(|p| keys.insert(p.key.as_str())) {
            e.bad("place.key", InvalidReason::Duplicate);
        }
        let by_id: BTreeMap<PlaceId, &Place> = self.places.iter().map(|p| (p.id, p)).collect();
        let doors: BTreeSet<DoorId> = self.doors.iter().map(|d| d.id).collect();
        for p in &self.places {
            e.nested(p);
            let Some(parent) = p.parent else { continue };
            match by_id.get(&parent) {
                None => e.rule(true, "place.parent", "parent not in graph"),
                Some(q) => {
                    let elsewhere = matches!((p.address, q.address), (Some(a), Some(b)) if a.building() != b.building());
                    e.rule(elsewhere, "place.parent", "parent in another building");
                }
            }
        }
        e.rule(self.has_parent_cycle(), "place.parent", "a cycle of parents");
        for l in &self.links {
            e.nested(l);
            e.rule(!by_id.contains_key(&l.a) || !by_id.contains_key(&l.b), "link", "end not in graph");
            e.rule(l.door_id.is_some_and(|d| !doors.contains(&d)), "link.door_id", "door not in graph");
        }
        for d in &self.doors {
            e.nested(d);
        }
        e.rule(self.home.is_some_and(|h| !by_id.contains_key(&h)), "graph.home", "not in graph");
        e.rule(self.work.is_some_and(|h| !by_id.contains_key(&h)), "graph.work", "not in graph");
        e.finish()
    }
}

/// A journey in progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transit {
    pub frm: PlaceId,
    pub to: PlaceId,
    pub depart: Instant,
    pub arrive: Instant,
    #[serde(default, skip_serializing_if = "is_default")]
    pub mode: TravelMode,
}

impl Transit {
    /// \[NEW\] Share of the way done at 'now' (0 before departure, 1 after arrival).
    pub fn progress(&self, now: Instant) -> f64 {
        let total = self.arrive.since(self.depart).as_ms();
        if total <= 0 {
            return 1.0;
        }
        let done = now.since(self.depart).as_ms();
        (done as f64 / total as f64).clamp(0.0, 1.0)
    }
}

impl Record for Transit {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.arrive < self.depart, "transit.arrive", "arrives before departing");
        e.rule(self.frm == self.to, "transit.to", "a trip to the same place");
        e.finish()
    }
}

/// Where a person is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Whereabout {
    pub person: ActorId,
    /// Origin when in transit.
    pub place: PlaceId,
    pub pos: Option<Xy>,
    pub transit: Option<Transit>,
}

impl Record for Whereabout {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        if let Some(t) = &self.transit {
            e.nested(t);
            e.rule(t.frm != self.place, "whereabout.place", "in transit the place is the origin");
        }
        e.finish()
    }
}

// ---------------------------------------------------------------- materials

/// A material property value: none, a number, or a source range kept as a pair (never the midpoint).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropValue {
    None,
    Num(f64),
    Range(f64, f64),
}

impl PropValue {
    pub fn is_none(&self) -> bool {
        matches!(self, PropValue::None)
    }
    /// (lo, hi): a number gives (x, x).
    pub fn bounds(&self) -> Option<(f64, f64)> {
        match self {
            PropValue::None => None,
            PropValue::Num(x) => Some((*x, *x)),
            PropValue::Range(a, b) => Some((*a, *b)),
        }
    }
}

/// One cell of the material table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCell {
    pub v: PropValue,
    /// Source marks; at least one when v is not None.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<SourceMark>,
    /// Citation text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub src: String,
}

impl Record for MaterialCell {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        match self.v {
            PropValue::None => {}
            PropValue::Num(x) => e.finite("material.v", x),
            PropValue::Range(a, b) => {
                e.finite("material.v", a);
                e.finite("material.v", b);
                e.rule(a > b, "material.v", "range lo > hi");
            }
        }
        e.rule(!self.v.is_none() && self.marks.is_empty(), "material.marks", "a value needs a source mark");
        e.finish()
    }
}

/// Port: material properties (SI units).
pub trait Materials {
    fn prop(&self, mat: &MaterialKey, key: &PropKey) -> PropValue;
    /// Citation; "" if absent.
    fn source(&self, mat: &MaterialKey, key: &PropKey) -> String;
}

/// The material table, loaded at world creation (one key = one substance everywhere).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaterialTable(pub BTreeMap<MaterialKey, BTreeMap<PropKey, MaterialCell>>);

impl Materials for MaterialTable {
    fn prop(&self, mat: &MaterialKey, key: &PropKey) -> PropValue {
        self.0.get(mat).and_then(|r| r.get(key)).map_or(PropValue::None, |c| c.v.clone())
    }
    fn source(&self, mat: &MaterialKey, key: &PropKey) -> String {
        self.0.get(mat).and_then(|r| r.get(key)).map_or_else(String::new, |c| c.src.clone())
    }
}

impl Record for MaterialTable {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        for row in self.0.values() {
            for c in row.values() {
                e.nested(c);
            }
        }
        e.finish()
    }
}

/// Thickness at or below which a wood panel is a "board", m.
pub const CHAR_BOARD_M: f64 = 0.020;
/// Board lining charring: 0.9 mm/min (White pp. 4-351..4-352: 20 mm panel, rho 450) [primary]. = 1.5e-5 m/s.
pub const CHAR_BOARD_M_S: f64 = 0.9e-3 / 60.0;
/// One-dimensional beta0 softwood 0.65 mm/min (Eurocode 5 as summarised by White) [secondary; verify
/// EN 1995-1-2 Table 3.1]. ~1.0833e-5 m/s.
pub const CHAR_THICK_M_S: f64 = 0.65e-3 / 60.0;

/// Charring rate of a wood member, m/s; None for non-wood or a bad thickness (caller logs gap "char_rate_m_s").
pub fn char_rate_m_s(thickness_m: f64, is_wood: bool) -> Option<f64> {
    if !(thickness_m.is_finite() && thickness_m > 0.0) || !is_wood {
        return None;
    }
    Some(if thickness_m <= CHAR_BOARD_M { CHAR_BOARD_M_S } else { CHAR_THICK_M_S })
}

/// Burn-through time, s = thickness / rate.
pub fn burn_through_s(thickness_m: f64, is_wood: bool) -> Option<f64> {
    char_rate_m_s(thickness_m, is_wood).map(|r| thickness_m / r)
}

// ---------------------------------------------------------------- building choice

/// Household economy of building choice.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltEcon {
    /// Currency per person-hour > 0.
    pub income_h: Option<f64>,
    /// >= 0.
    pub cash: Option<f64>,
    /// Household free person-hours per world year.
    pub free_h: Option<f64>,
}

/// Climate of a site.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Climate {
    pub t_mean_c: Option<f64>,
    pub t_cold_c: Option<f64>,
    /// Per year.
    pub precip_mm: Option<f64>,
    pub biome: Option<BiomeKey>,
}

impl Climate {
    pub fn is_empty(&self) -> bool {
        *self == Climate::default()
    }
}

/// A tool available to a household.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltTool {
    pub kind: SpecKey,
    /// 0..3.
    pub hardness: u8,
    /// saw, hew, ...
    pub capability: PropKey,
}

/// A resident body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltBody {
    pub age_y: f64,
    pub species: SpeciesId,
    pub kg: f64,
    pub m: f64,
}

/// Facts a household building choice depends on. 'built_key' is insertion-order independent.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltFacts {
    /// Raw material available on site.
    pub raw: BTreeMap<MaterialKey, bool>,
    /// Available tech nodes, sorted.
    pub tech: Vec<PropKey>,
    pub tools: Vec<BuiltTool>,
    pub market: Option<Market>,
    pub bodies: Vec<BuiltBody>,
    /// None = "econ" in gaps.
    pub econ: Option<BuiltEcon>,
    /// 0..90.
    pub slope_deg: Option<f64>,
    pub climate: Climate,
    /// Sorted names of missing inputs (econ keys without "econ.").
    pub gaps: Vec<PropKey>,
    /// Settlement crafts; empty + "crafts" in gaps = no settlement record.
    pub crafts: Vec<PropKey>,
    /// Relative prices (grain = 1) > 0.
    pub prices: BTreeMap<PriceGood, f64>,
    /// Currency per relative price unit; None = bought options dropped.
    pub price_unit: Option<f64>,
    /// None = modern heating (a value, not a gap).
    pub hearth: Option<HearthKind>,
    /// Planet year in s = year_days * 86400; None = yearly terms dropped.
    pub year_s: Option<f64>,
}

impl BuiltFacts {
    /// Sort the list fields so equal facts have equal canonical forms.
    pub fn normalized(&self) -> BuiltFacts {
        let mut f = self.clone();
        f.tech.sort();
        f.tech.dedup();
        f.tools.sort();
        f.gaps.sort();
        f.gaps.dedup();
        f.crafts.sort();
        f.crafts.dedup();
        f.bodies.sort_by(|a, b| a.age_y.total_cmp(&b.age_y).then(a.species.cmp(&b.species)).then(a.kg.total_cmp(&b.kg)).then(a.m.total_cmp(&b.m)));
        f
    }
}

impl Record for BuiltFacts {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_range("built.slope_deg", self.slope_deg, 0.0, 90.0);
        for t in &self.tools {
            e.rule(t.hardness > 3, "built.tools.hardness", "0..3");
        }
        for p in self.prices.values() {
            e.positive("built.prices", *p);
        }
        e.opt_positive("built.price_unit", self.price_unit);
        e.opt_positive("built.year_s", self.year_s);
        if let Some(x) = &self.econ {
            e.opt_positive("built.econ.income_h", x.income_h);
            e.opt_nonneg("built.econ.cash", x.cash);
            e.opt_nonneg("built.econ.free_h", x.free_h);
        }
        e.finish()
    }
}

/// Canonical key of building facts: dicts sorted, lists normalised, hashed. Two facts differing
/// only in insertion order have equal keys; changing any field changes the key.
pub fn built_key(facts: &BuiltFacts) -> Hash128 {
    use we_core::canon::Fingerprint;
    facts.normalized().fingerprint()
}

/// A [lo, hi] range whose upper end may be open (infinite): hi None = open. Never divide by an open
/// end, never take a midpoint with it.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRange {
    pub lo: f64,
    pub hi: Option<f64>,
}

impl OpenRange {
    pub fn closed(lo: f64, hi: f64) -> OpenRange {
        OpenRange { lo, hi: Some(hi) }
    }
    pub fn open(lo: f64) -> OpenRange {
        OpenRange { lo, hi: None }
    }
    pub fn errors(&self, field: &'static str) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg(field, self.lo);
        if let Some(h) = self.hi {
            e.finite(field, h);
            e.rule(h < self.lo, field, "hi < lo");
        }
        e.finish()
    }
}

/// Construction spec of a door choice.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorSpec {
    pub leaf_mat: Option<MaterialKey>,
    pub thickness_m: Option<f64>,
    pub width_m: Option<f64>,
    pub height_m: Option<f64>,
    pub leaf_kg: Option<f64>,
    pub wood_g: Option<f64>,
    pub fastener: Option<Fastener>,
    pub bar: Option<DoorBar>,
    pub glass_m: Option<f64>,
}

/// Spec of a chosen building part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartSpec {
    Door(DoorSpec),
    /// Other parts (walls, roof, hearth): owned by the space crate's layout.
    Other { kind: PropKey, params: SimpleMap },
}

/// Which option was chosen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltChoice {
    /// None = no choice.
    pub key: Option<PropKey>,
    pub life_y: OpenRange,
    pub life_src: LifeSource,
    pub tie: bool,
    /// Works whose hours come from craft data [estimate], sorted.
    pub estimated: Vec<PropKey>,
    /// Pareto front keys, sorted.
    pub front: Vec<PropKey>,
}

/// A dropped option or input and why.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dropped {
    pub what: PropKey,
    pub why: PropKey,
}

/// Result of a building choice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltResult {
    pub spec: Option<PartSpec>,
    /// Person-hours per world year; hi may be open.
    pub hours: OpenRange,
    pub dropped: Vec<Dropped>,
    pub choice: BuiltChoice,
}

impl BuiltResult {
    /// No option passes, or a tie without a deciding need (s01 3.11 result rules): no spec, hours (0,0),
    /// key None, life (0,0), life source Resident, nothing estimated; a tie lists the front and drops
    /// ("built.choice", "trade_off").
    pub fn none(mut front: Vec<PropKey>, tie: bool, mut dropped: Vec<Dropped>) -> BuiltResult {
        front.sort();
        if tie {
            if let (Ok(w), Ok(y)) = (PropKey::new("built.choice"), PropKey::new("trade_off")) {
                dropped.push(Dropped { what: w, why: y });
            }
        } else {
            front.clear();
        }
        BuiltResult {
            spec: None,
            hours: OpenRange::closed(0.0, 0.0),
            dropped,
            choice: BuiltChoice { key: None, life_y: OpenRange::closed(0.0, 0.0), life_src: LifeSource::Resident, tie, estimated: Vec::new(), front },
        }
    }
}

impl Record for BuiltResult {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.0.extend(self.hours.errors("built.hours"));
        e.0.extend(self.choice.life_y.errors("built.life_y"));
        e.rule(self.spec.is_none() && self.choice.key.is_some(), "built.choice.key", "a key without a spec");
        e.rule(self.choice.tie && self.spec.is_some(), "built.choice.tie", "a tie has no spec");
        e.rule(self.choice.front.windows(2).any(|w| w[0] > w[1]), "built.choice.front", "sorted");
        e.finish()
    }
}

/// Port: what a household builds. Pure: no dice, no seed, no state.
pub trait Built {
    fn choose(&self, kind: &PropKey, facts: &BuiltFacts) -> BuiltResult;
}

/// Person-hours for the whole size; None = no source.
pub type HoursWork = fn(size_si: f64, facts: &BuiltFacts) -> Option<OpenRange>;

/// Geometry of an item used as material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemGeometry {
    pub length_m: Option<f64>,
    pub width_m: Option<f64>,
    pub thickness_m: Option<f64>,
    /// Round items; then width and thickness are None.
    pub d_m: Option<f64>,
    /// = Item.mass_kg.
    pub mass_kg: f64,
    /// Never guessed from the item's name.
    pub mat: Option<MaterialKey>,
}

impl Record for ItemGeometry {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_positive("geometry.length_m", self.length_m);
        e.opt_positive("geometry.width_m", self.width_m);
        e.opt_positive("geometry.thickness_m", self.thickness_m);
        e.opt_positive("geometry.d_m", self.d_m);
        e.positive("geometry.mass_kg", self.mass_kg);
        e.rule(self.d_m.is_some() && (self.width_m.is_some() || self.thickness_m.is_some()), "geometry.d_m", "round items have no width or thickness");
        e.finish()
    }
}

/// World edits of built things, re-applied after every graph build; a patch for a door or address
/// not in the graph is kept and waits.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BuiltEdits {
    /// Door id -> any subset of the sparse door fields; a null value removes that input.
    pub doors: BTreeMap<DoorId, SimpleMap>,
    /// Address -> dict merged key-wise into the building layout.
    pub builds: BTreeMap<String, SimpleMap>,
    pub items: BTreeMap<ItemId, ItemGeometry>,
}

/// Door fields a patch may set (the sparse construction inputs).
pub const DOOR_PATCH_FIELDS: &[&str] = &["lockable", "bell", "peephole", "leaf_mat", "bar", "fastener", "thickness_m", "wood_g", "screws", "leaf_kg", "glass_m"];

/// Overlay a door patch: door JSON merged with the patch (null removes an input), then re-validated.
pub fn apply_door_patch(door: &Door, patch: &SimpleMap) -> Result<Door, ContractError> {
    let mut v = serde_json::to_value(door).map_err(|e| ContractError::Parse { what: "door", reason: e.to_string() })?;
    let obj = v.as_object_mut().ok_or(ContractError::Parse { what: "door", reason: "not an object".into() })?;
    for (k, val) in patch {
        if !DOOR_PATCH_FIELDS.contains(&k.as_str()) {
            return Err(ContractError::invalid("door_patch", InvalidReason::Unknown));
        }
        if val.is_null() {
            obj.remove(k);
        } else {
            obj.insert(k.clone(), val.get().clone());
        }
    }
    crate::validate::from_value::<Door>(v)
}

/// Keys of a building layout merged key-wise (nested dicts); other values are replaced.
pub const LAYOUT_MERGE_KEYS: &[&str] = &["walls", "roof", "area_m2", "windows"];

/// Merge build edits into a layout dict.
pub fn merge_build_edits(layout: &mut serde_json::Map<String, serde_json::Value>, edits: &SimpleMap) {
    for (k, v) in edits {
        let v = v.get();
        match (LAYOUT_MERGE_KEYS.contains(&k.as_str()), layout.get_mut(k), v.as_object()) {
            (true, Some(serde_json::Value::Object(old)), Some(new)) => {
                for (nk, nv) in new {
                    old.insert(nk.clone(), nv.clone());
                }
            }
            _ => {
                layout.insert(k.clone(), v.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simple::SimpleValue;
    use crate::validate::{parse, to_json};

    fn forest() -> Place {
        Place {
            id: PlaceId(1),
            key: "wild.forest".into(),
            kind: PlaceKind::Forest,
            name: None,
            capacity: None,
            light: Light::Outdoor,
            medium: PlaceMedium::Land,
            cell: None,
            hide_spots: None,
            cover: None,
            area_m2: Some(250000.0),
            parent: None,
            address: None,
            tags: vec![],
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    #[test]
    fn place_round_trip() {
        let p = forest();
        assert_eq!(parse::<Place>(&to_json(&p).unwrap()).unwrap(), p);
        let j = to_json(&p).unwrap().replace("\"forest\",\"light\"", "\"woods\",\"light\"");
        assert!(parse::<Place>(&j).is_err());
    }

    #[test]
    fn place_key_is_required_and_name_and_address_are_sparse() {
        let plain = to_json(&forest()).unwrap();
        assert!(plain.contains(r#""key":"wild.forest""#));
        assert!(!plain.contains(r#""name""#) && !plain.contains(r#""address""#), "{plain}");
        assert!(parse::<Place>(&plain.replace(r#""key":"wild.forest","#, "")).is_err());
        assert_eq!(Place { key: String::new(), ..forest() }.errors(), vec![ContractError::invalid("place.key", InvalidReason::Empty)]);
        let full = Place { name: Some("Old Wood".into()), address: Some(FLAT_80), ..forest() };
        let j = to_json(&full).unwrap();
        assert!(j.contains(r#""address":{"flat":80,"house":17,"street":3}"#) && j.contains(r#""name":"Old Wood""#), "{j}");
        assert_eq!(parse::<Place>(&j).unwrap(), full);
    }

    const FLAT_80: Address = Address { street: 3, house: 17, flat: Some(80) };

    #[test]
    fn address_text_round_trip() {
        assert_eq!(FLAT_80.to_string(), "s3.h17.f80");
        assert_eq!(FLAT_80.building().to_string(), "s3.h17");
        for a in [FLAT_80, FLAT_80.building(), Address { street: u32::MAX, house: 0, flat: Some(u32::MAX) }] {
            assert_eq!(Address::parse(&a.to_string()), Some(a));
        }
        for bad in ["", "s3", "s3.", "s3.h", "s3.h17.", "s3.h17.f", "s3.h17.80", "h17.s3", "s3.h17.f80.r1", "bld.s3.h17", "s-3.h17", "s+3.h17", "s03.h17", "s3.h17.f080", " s3.h17", "s4294967296.h1"] {
            assert_eq!(Address::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn address_json_is_the_saved_form() {
        let house = FLAT_80.building();
        assert_eq!(serde_json::to_string(&FLAT_80).unwrap(), r#"{"street":3,"house":17,"flat":80}"#);
        assert_eq!(serde_json::to_string(&house).unwrap(), r#"{"street":3,"house":17,"flat":null}"#);
        assert_eq!(we_core::canon::to_canon_string(&house).unwrap(), r#"{"flat":null,"house":17,"street":3}"#);
        for a in [FLAT_80, house] {
            assert_eq!(serde_json::from_str::<Address>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
        }
    }

    #[test]
    fn address_place_keys() {
        assert_eq!(FLAT_80.base_key(), "bld.s3.h17.f80");
        assert_eq!(FLAT_80.building_key(), "bld.s3.h17");
        assert_eq!(FLAT_80.building().base_key(), "bld.s3.h17");
        assert_eq!(Address { street: 100_003, ..FLAT_80 }.building_key(), "bld.s3.h17");
    }

    /// room -> hall -> stairs of flat 80.
    fn flat_graph() -> PlaceGraph {
        let place = |id: u64, key: String, kind: PlaceKind, address: Address, parent: Option<u64>| Place {
            id: PlaceId(id),
            key,
            kind,
            light: Light::Indoor,
            address: Some(address),
            parent: parent.map(PlaceId),
            ..forest()
        };
        PlaceGraph {
            seed: we_core::id::WorldSeed(1),
            settlement: SiteId { cell: CellId(0), nth: 0 },
            places: vec![
                place(1, format!("{}.room0", FLAT_80.base_key()), PlaceKind::Room, FLAT_80, Some(2)),
                place(2, format!("{}.hall", FLAT_80.base_key()), PlaceKind::Hall, FLAT_80, Some(3)),
                place(3, format!("{}.stairs", FLAT_80.building_key()), PlaceKind::Stairs, FLAT_80.building(), None),
            ],
            links: vec![],
            doors: vec![],
            home: None,
            work: None,
        }
    }

    #[test]
    fn a_room_belongs_to_its_hall_and_the_hall_to_the_stairs() {
        assert_eq!(flat_graph().errors(), vec![]);
    }

    #[test]
    fn place_keys_are_unique_in_a_graph() {
        let mut g = flat_graph();
        g.places[1].key = g.places[0].key.clone();
        assert_eq!(g.errors(), vec![ContractError::invalid("place.key", InvalidReason::Duplicate)]);
    }

    #[test]
    fn parents_never_form_a_cycle() {
        let cycle = ContractError::rule("place.parent", "a cycle of parents");
        let mut g = flat_graph();
        g.places[2].parent = Some(PlaceId(1));
        assert_eq!(g.errors(), vec![cycle.clone()]);
        // A place that only leads into a cycle: hall <-> stairs, room outside it.
        g.places[2].parent = Some(PlaceId(2));
        assert_eq!(g.errors(), vec![cycle]);
        g.places[2].parent = Some(PlaceId(3));
        assert_eq!(g.errors(), vec![ContractError::rule("place.parent", "a place inside itself")]);
        g.places[2].parent = Some(PlaceId(9));
        assert_eq!(g.errors(), vec![ContractError::rule("place.parent", "parent not in graph")]);
    }

    #[test]
    fn a_parent_is_in_the_same_building() {
        let mut g = flat_graph();
        g.places[2].address = Some(Address { house: 18, ..FLAT_80.building() });
        assert_eq!(g.errors(), vec![ContractError::rule("place.parent", "parent in another building")]);
        g.places[2].address = None;
        assert_eq!(g.errors(), vec![], "a parent without an address says nothing of the building");
    }

    #[test]
    fn indoors_is_a_roof_over_dry_land() {
        assert!(!forest().is_indoors());
        assert!(Place { light: Light::Indoor, ..forest() }.is_indoors());
        assert!(Place { light: Light::Window, ..forest() }.is_indoors());
        assert!(!Place { light: Light::Indoor, medium: PlaceMedium::Water, ..forest() }.is_indoors());
    }

    #[test]
    fn door_plain_form_and_bounds() {
        let d = Door::new(DoorId(1), DoorKind::Door, DoorState::Closed);
        let v: serde_json::Value = serde_json::from_str(&to_json(&d).unwrap()).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["id", "key_holders", "kind", "see_through", "sound_loss_db", "state", "strength_n"]);
        for bad in [0.0, -0.01, f64::NAN, f64::INFINITY] {
            assert!(Door { thickness_m: Some(bad), ..d.clone() }.check().is_err(), "{bad}");
        }
        assert!(Door { thickness_m: Some(1e-6), ..d.clone() }.check().is_ok());
        assert!(parse::<Door>(&to_json(&d).unwrap().replace("\"strength_n\":null", "\"strength_n\":null,\"thickness_m\":\"0.04\"")).is_err());
        for s in [Screws(0, 0.004, 0.05), Screws(2, 0.0, 0.05), Screws(2, 0.004, 0.0), Screws(2, 0.004, f64::INFINITY)] {
            assert!(Door { screws: Some(s.clone()), ..d.clone() }.check().is_err(), "{s:?}");
        }
        assert!(parse::<Door>(&to_json(&d).unwrap().replace("\"strength_n\":null", "\"strength_n\":null,\"screws\":[1.0,0.004,0.05]")).is_err());
        assert!(parse::<Door>(&to_json(&d).unwrap().replace("\"strength_n\":null", "\"strength_n\":null,\"screws\":[2,0.004]")).is_err());
        let full = Door { screws: Some(Screws(2, 0.004, 0.05)), bar: Some(DoorBar { mat: MaterialKey::new("wood_oak").unwrap(), b_m: 0.05, h_m: 0.08, span_m: 1.0 }), lockable: false, state: DoorState::Open, ..d.clone() };
        let back: Door = parse(&to_json(&full).unwrap()).unwrap();
        assert_eq!(back, full);
        assert_eq!(full.with_state(DoorState::Closed).screws, full.screws);
    }

    #[test]
    fn bar_and_char() {
        let f = bar_break_n(50e6, 0.05, 0.08, 1.0).unwrap();
        assert!((f - 2.0 * 50e6 * 0.05 * 0.0064 / 3.0).abs() < 1e-6);
        assert!(bar_break_n(50e6, 0.0, 0.08, 1.0).is_none());
        assert_eq!(char_rate_m_s(0.02, true), Some(CHAR_BOARD_M_S));
        assert_eq!(char_rate_m_s(0.05, true), Some(CHAR_THICK_M_S));
        assert_eq!(char_rate_m_s(0.05, false), None);
        assert_eq!(char_rate_m_s(0.0, true), None);
        assert!((CHAR_BOARD_M_S - 1.5e-5).abs() < 1e-12);
        assert!((burn_through_s(0.02, true).unwrap() - 0.02 / 1.5e-5).abs() < 1e-6);
    }

    #[test]
    fn graph_lookups() {
        let mut room = forest();
        room.id = PlaceId(2);
        room.key = "home.room0".into();
        room.kind = PlaceKind::Room;
        let d = Door::new(DoorId(7), DoorKind::Door, DoorState::Closed);
        let g = PlaceGraph {
            seed: we_core::id::WorldSeed(1),
            settlement: SiteId { cell: CellId(0), nth: 0 },
            places: vec![forest(), room],
            links: vec![Link { a: PlaceId(1), b: PlaceId(2), kind: LinkKind::Door, length_m: Some(3.0), door_id: Some(DoorId(7)) }],
            doors: vec![d.clone()],
            home: Some(PlaceId(2)),
            work: None,
        };
        assert!(g.check().is_ok());
        assert!(g.is_connected());
        assert!(g.place(PlaceId(9)).is_err());
        assert!(g.with_door(Door::new(DoorId(8), DoorKind::Door, DoorState::Open)).is_err());
        let g2 = g.with_door(d.with_state(DoorState::Open)).unwrap();
        assert!(g2.door(DoorId(7)).unwrap().passable());
        assert!(Link { a: PlaceId(1), b: PlaceId(1), kind: LinkKind::Street, length_m: None, door_id: None }.check().is_err());
    }

    #[test]
    fn built_key_order_independent() {
        let mut a = BuiltFacts::default();
        a.raw.insert(MaterialKey::new("wood").unwrap(), true);
        a.raw.insert(MaterialKey::new("clay").unwrap(), false);
        a.tech = vec![PropKey::new("saw").unwrap(), PropKey::new("axe").unwrap()];
        let mut b = BuiltFacts::default();
        b.raw.insert(MaterialKey::new("clay").unwrap(), false);
        b.raw.insert(MaterialKey::new("wood").unwrap(), true);
        b.tech = vec![PropKey::new("axe").unwrap(), PropKey::new("saw").unwrap()];
        assert_eq!(built_key(&a), built_key(&b));
        b.slope_deg = Some(5.0);
        assert_ne!(built_key(&a), built_key(&b));
    }

    #[test]
    fn built_result_rules() {
        let k = |s: &str| PropKey::new(s).unwrap();
        let r = BuiltResult::none(vec![k("b"), k("a")], true, vec![]);
        assert!(r.choice.tie && r.choice.front == vec![k("a"), k("b")]);
        assert_eq!(r.dropped[0].what.as_str(), "built.choice");
        assert!(r.check().is_ok());
        let n = BuiltResult::none(vec![k("a")], false, vec![]);
        assert!(n.choice.front.is_empty() && !n.choice.tie);
        assert_eq!(n.choice.life_src, LifeSource::Resident);
        let open = OpenRange::open(10.0);
        assert!(open.errors("x").is_empty());
        assert!(serde_json::to_string(&open).unwrap().contains("null"));
    }

    #[test]
    fn door_patches() {
        let d = Door { glass_m: Some(0.004), ..Door::new(DoorId(1), DoorKind::Door, DoorState::Closed) };
        let mut p = SimpleMap::new();
        p.insert("glass_m".into(), SimpleValue::NULL);
        p.insert("thickness_m".into(), SimpleValue::number(0.04).unwrap());
        let d2 = apply_door_patch(&d, &p).unwrap();
        assert_eq!(d2.glass_m, None);
        assert_eq!(d2.thickness_m, Some(0.04));
        let mut bad = SimpleMap::new();
        bad.insert("state".into(), SimpleValue::text("open"));
        assert!(apply_door_patch(&d, &bad).is_err());
        let mut layout = serde_json::Map::new();
        layout.insert("walls".into(), serde_json::json!({"mat": "wood", "m": 0.1}));
        layout.insert("floors".into(), serde_json::json!(1));
        let mut edits = SimpleMap::new();
        edits.insert("walls".into(), SimpleValue::new(serde_json::json!({"m": 0.2})).unwrap());
        edits.insert("floors".into(), SimpleValue::int(2));
        merge_build_edits(&mut layout, &edits);
        assert_eq!(layout["walls"], serde_json::json!({"mat": "wood", "m": 0.2}));
        assert_eq!(layout["floors"], serde_json::json!(2));
    }

    #[test]
    fn material_table() {
        let mut t = MaterialTable::default();
        let wood = MaterialKey::new("wood").unwrap();
        let rho = PropKey::new("rho").unwrap();
        t.0.entry(wood.clone()).or_default().insert(rho.clone(), MaterialCell { v: PropValue::Range(400.0, 700.0), marks: vec![SourceMark::Primary], src: "x".into() });
        assert_eq!(t.prop(&wood, &rho).bounds(), Some((400.0, 700.0)));
        assert!(t.prop(&wood, &PropKey::new("mor").unwrap()).is_none());
        assert_eq!(t.source(&wood, &PropKey::new("mor").unwrap()), "");
        assert!(t.check().is_ok());
        assert!(MaterialCell { v: PropValue::Num(1.0), marks: vec![], src: String::new() }.check().is_err());
    }
}
