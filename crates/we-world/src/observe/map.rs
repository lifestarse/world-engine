//! \[NEW\] The map of the village of the driven person, for a client that builds it once and then draws frames in it: the
//! ground by cells, the streets, and for every place its cell, the side of its door and the house on it. It is read from the
//! plan the addresses are drawn from (`we_sim::homes::village_of`) and changes nothing.
//!
//! What the engine does not know is said, not filled in: `MapView.unknown` for the whole map, `MapPlace.off` for a place
//! without a cell, `MapRoad.at_most` for a way nobody has measured.

use super::*;
use we_contracts::scales::{LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::Address;
use we_environ::built::{house_outside, HouseOutside};
use we_environ::consts::{Tile, CELL_M};
use we_environ::dwelling::{AreaKey, Roof, Walls, Window};
use we_planet::Biome;
use we_space::graph::CellXy;
use we_space::plots::SettlementPlan;

/// What nobody in the engine knows about any of it.
const UNKNOWN: [&str; 6] = [
    "where on its lot a house stands, and how its rooms lie",
    "whose the houses on the ground are that no place of the list stands on: the people there are only counted",
    "the houses of the town: its flats have numbers and no ground",
    "the walls, the roof, the windows and the storeys of a workplace: only its floor is known",
    "a house where nobody is now: a dwelling is measured by those who live in it",
    "the ground between the middles of two cells",
];

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MapView {
    pub site: SiteId,
    /// None = the village has no plan (`sim.homes.no_map`).
    pub ground: Option<MapGround>,
    pub places: Vec<MapPlace>,
    /// The roads people walk by.
    pub roads: Vec<MapRoad>,
    pub unknown: Vec<&'static str>,
}

/// The ground by cells. A cell is [x to the east, y to the north] from the south-west corner; the rows below go from the
/// south to the north.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MapGround {
    pub cell_m: f64,
    /// Height over the sea at the middle of a cell, m. None = a world without a planet: a plain of no known height.
    pub elev_m: Option<Vec<Vec<f64>>>,
    /// One letter a cell, by `legend`.
    pub tiles: Vec<String>,
    pub legend: BTreeMap<char, Tile>,
    /// The kind of land of each cell, as its number in `biomes`.
    pub land: Vec<Vec<usize>>,
    pub biomes: Vec<Biome>,
    pub streets: Vec<MapStreet>,
    pub crossing: Option<[usize; 2]>,
    pub market: Vec<[usize; 2]>,
    /// The nearest water; None = none on this ground.
    pub water: Option<[usize; 2]>,
}

/// A street: a line of cells right across the ground, where that is land.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MapStreet {
    /// The number in the addresses.
    pub number: u32,
    /// It runs from west to east; else from south to north.
    pub eastward: bool,
    /// Its row, or its column.
    pub line: usize,
}

/// A road between two places next to each other. Every walk of the settlement is made of them.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MapRoad {
    /// The numbers of the two in `MapView.places`, from 0.
    pub between: [usize; 2],
    pub kind: LinkKind,
    /// From the middle of the one to the middle of the other. None = nobody knows it.
    pub length_m: Option<f64>,
    /// It is no longer than that, and how long nobody knows: people have water within a day's walk, and no planet shows where.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub at_most: bool,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct MapPlace {
    /// None = the driven person has no handle for it yet: ask again after an observation that names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<EntityRef>,
    pub kind: Option<PlaceKind>,
    /// What is done there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trade: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<Address>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<[usize; 2]>,
    /// Why it has no cell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off: Option<&'static str>,
    /// The side of the lot its door is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub door: Option<&'static str>,
    /// The house over its walls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outside: Option<HouseOutside>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_m2: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walls: Option<Walls>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roof: Option<Roof>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub windows: BTreeMap<AreaKey, Window>,
    /// How badly the house is damaged (`Damage.level`); None = not at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage: Option<u8>,
}

fn at((x, y): CellXy) -> [usize; 2] {
    [x, y]
}

/// The side of `cell` its neighbour `door` is on.
fn side((x, y): CellXy, door: CellXy) -> &'static str {
    if door.1 != y {
        ["south", "north"][usize::from(door.1 > y)]
    } else {
        ["west", "east"][usize::from(door.0 > x)]
    }
}

fn ground(v: &SettlementPlan) -> MapGround {
    let g = &v.ground;
    let mut biomes: Vec<Biome> = Vec::new();
    let mut number = |b: &Biome| {
        biomes.iter().position(|x| x == b).unwrap_or_else(|| {
            biomes.push(*b);
            biomes.len() - 1
        })
    };
    let land = g.biomes.iter().map(|r| r.iter().map(&mut number).collect());
    let land = land.collect();
    let lines = g.streets.into_iter().flat_map(|s| {
        let rows = (0..g.tiles.len()).filter(move |y| s.on_row(*y));
        let columns = (0..g.tiles.len()).filter(move |x| s.on_column(*x));
        rows.map(|y| (true, y)).chain(columns.map(|x| (false, x)))
    });
    let tenth = |r: &Vec<f64>| r.iter().map(|m| (m * 100.0).round() / 100.0).collect();
    MapGround {
        cell_m: CELL_M,
        elev_m: g.elev_m.as_ref().map(|e| e.iter().map(tenth).collect()),
        tiles: g
            .tiles
            .iter()
            .map(|r| r.iter().map(|t| t.code()).collect())
            .collect(),
        legend: Tile::ALL.iter().map(|t| (t.code(), *t)).collect(),
        land,
        biomes,
        streets: lines
            .zip(0..)
            .map(|((eastward, line), number)| MapStreet {
                number,
                eastward,
                line,
            })
            .collect(),
        crossing: v.crossing.map(at),
        market: v.market.iter().copied().map(at).collect(),
        water: v.water.map(at),
    }
}

impl<S: EventStore> Engine<S> {
    /// The map of the settlement the driven person is in. Refused where `observe` is. The ground, the streets and the lots
    /// stay as they are as long as the world lives; a house is as large as those who live in it now need.
    pub fn map(&self, c: ControllerId) -> Result<MapView, ControlError> {
        let s = self.sessions.get(&c).ok_or(ControlError::NotAttached(c))?;
        let alive = self.st.people.get(s.person).filter(|p| p.core.alive);
        let p = alive.filter(|_| !s.died).ok_or(ControlError::Died(c))?;
        let site = p.core.site;
        let Some(g) = self.graphs.get(&site).filter(|_| !p.on_road()) else {
            return Err(ControlError::Observation(
                "the person is in no settlement".into(),
            ));
        };
        let village = we_sim::homes::village_of(&self.st, site);
        let mut homes: BTreeMap<PlaceId, Vec<PersonId>> = BTreeMap::new();
        for (who, home) in &g.home_of {
            homes.entry(*home).or_default().push(*who);
        }
        let places = g.graph.places.iter().map(|x| {
            let here = s.handle_of(&HKey::Place(x.id));
            let mut out = MapPlace {
                place: here.map(|h| EntityRef::Place(Handle(h))),
                kind: Some(x.kind),
                trade: x.key.strip_prefix("work.").map(str::to_string),
                address: x.address,
                ..MapPlace::default()
            };
            let open = !x.is_indoors();
            let lot = village
                .as_deref()
                .and_then(|v| crate::places::lot_of(v, &x.key, x.address.as_ref()));
            let stretch = village.as_ref().and_then(|v| v.stretch(x.id));
            let cell = match (x.kind, &village) {
                (_, None) => Err("the village has no plan"),
                _ if stretch.is_some() => stretch.ok_or("a stretch of street"),
                (PlaceKind::Market, Some(v)) => v
                    .market
                    .first()
                    .copied()
                    .ok_or("water leaves no room for a market at the crossing"),
                (PlaceKind::Water, Some(v)) => v.water.ok_or("the water is beyond this ground"),
                _ if open => Err("open land: it is no single spot of this ground"),
                (PlaceKind::Room, _) => match x.address {
                    None => Err("who lives there has no address"),
                    Some(a) if a.flat.is_some() => Err("a flat of the town, which has no plan"),
                    Some(_) => lot
                        .map(|l| l.cell)
                        .ok_or("the address is of no lot of this ground: it was given before the village had a plan"),
                },
                _ => lot.map(|l| l.cell).ok_or("no lot was left for this trade"),
            };
            match cell {
                Ok(c) => out.cell = Some(at(c)),
                Err(why) => out.off = Some(why),
            }
            out.door = lot.map(|l| side(l.cell, l.door));
            if x.kind != PlaceKind::Room {
                out.floor_m2 = x.area_m2.filter(|_| !open);
                return out;
            }
            let label = x.key.strip_prefix("home.").unwrap_or_default();
            let sites = self.st.sites.get(site);
            let hurt = sites.and_then(|s| s.wide.damage.get(label));
            out.damage = hurt.map(|d| d.level).filter(|l| *l > 0);
            let build = homes
                .get(&x.id)
                .and_then(|who| we_sim::home_goods::build_of(&self.st, site, who));
            if let Some(b) = build.filter(|_| x.address.is_some_and(|a| a.flat.is_none())) {
                out.outside = house_outside(&b, CELL_M);
                (out.walls, out.roof, out.windows) = (Some(b.walls), Some(b.roof), b.windows);
                // A house of its own has no room in a dormitory.
                out.windows.remove(&AreaKey::DormRoom);
            }
            out
        });
        let all = &g.graph.places;
        let number: BTreeMap<PlaceId, usize> = all.iter().map(|x| x.id).zip(0..).collect();
        // The shore is what nobody may know: the way to the water, and to the bank of who works on it.
        let nowhere = village.as_ref().is_none_or(|v| v.shore.is_none());
        let bank = |i: usize| all[i].kind == PlaceKind::Pier;
        let wet = |i: usize| all[i].medium == PlaceMedium::Water;
        let roads = g.graph.links.iter().filter_map(|l| {
            let between = [*number.get(&l.a)?, *number.get(&l.b)?];
            let [a, b] = between;
            let to_shore = (bank(a) || wet(a)) != (bank(b) || wet(b));
            Some(MapRoad {
                between,
                kind: l.kind,
                length_m: l.length_m,
                at_most: nowhere && to_shore,
            })
        });
        Ok(MapView {
            site,
            roads: roads.collect(),
            places: places.collect(),
            ground: village.as_deref().map(ground),
            unknown: UNKNOWN.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests;
