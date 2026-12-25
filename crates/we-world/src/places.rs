//! \[NEW\] The place graph of a site as a pure function of the world state (w1 3.21.1, w3 3.2 step 2).
//!
//! `WorldState` holds no `PlaceGraph` (requests/we-sim.md item 27), so the facade derives one per
//! site from what the state stores: the addresses of the residents (`we_sim::homes`), their
//! occupations and the site record. Place ids are derived from `(site, natural key)`, so a place keeps
//! its id from graph to graph, and the graph grows deterministically when residents materialise.
//! The engine derives the graphs anew at each `Engine::refresh_places` (a standard midnight, a change of
//! the watch, an attach, the end of a long skip) and uses them until the next one. The people may
//! change in between, so the snapshot stores the graphs in use (`Snapshot::places`): a reload takes
//! those and derives none. A place carries its natural key in `Place.key` and no display name
//! (DECISIONS 32); a dwelling carries the typed address of its residents. we-sim reads the graph through `WorldOracles::place_graph`.
//!
//! Layout: one street; one dwelling per address behind a door; one workplace per occupation; a
//! market; a water place when the site record says there is open water. Areas are per-capita
//! floor norms marked \[unverified\].
use std::collections::BTreeMap;
use we_contracts::keys::PropKey;
use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Address, Link, Place, PlaceGraph};
use we_core::id::{derive_id, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::rng::{Domain, Stream};
use we_sim::WorldState;

/// RNG domain of derived place ids.
pub const DOMAIN_PLACES: Domain = Domain("world.places");

/// Floor area per resident of a dwelling, m2 \[unverified\]: historical one-room houses 4-8 m2 per head.
pub const HOME_M2_PER_HEAD: f64 = 8.0;
/// Least dwelling area, m2 \[unverified\].
pub const HOME_MIN_M2: f64 = 12.0;
/// Workshop floor, m2 \[unverified\].
pub const WORK_M2: f64 = 60.0;
/// Street segment in front of the houses, m2 (30 m x 30 m) \[unverified\].
pub const STREET_M2: f64 = 900.0;
/// Market square, m2 \[unverified\].
pub const MARKET_M2: f64 = 400.0;
/// Water place (bank and shallows), m2 \[unverified\].
pub const WATER_M2: f64 = 400.0;

/// The graph of one site with its key index, as `site_graph` derived it at the last
/// `Engine::refresh_places`. It is saved in the snapshot.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SiteGraph {
    pub graph: PlaceGraph,
    pub keys: BTreeMap<String, PlaceId>,
    pub home_of: BTreeMap<PersonId, PlaceId>,
    pub work_of: BTreeMap<PersonId, PlaceId>,
    pub street: PlaceId,
}

/// Stable id of a place of a site.
pub fn place_id(seed: WorldSeed, site: SiteId, key: &str) -> PlaceId {
    derive_id(
        Stream::root(seed).domain(DOMAIN_PLACES),
        (u64::from(site.cell.0), u64::from(site.nth), key),
    )
}

fn tag(s: &str) -> Vec<PropKey> {
    PropKey::new(s).ok().into_iter().collect()
}

fn place(
    id: PlaceId,
    kind: PlaceKind,
    key: &str,
    light: Light,
    medium: PlaceMedium,
    area: f64,
    tags: Vec<PropKey>,
) -> Place {
    // Standing capacity at 0.5 m2 per person (Fruin level of service E) [unverified].
    let capacity = Some((area / 0.5).floor().max(1.0) as u32);
    Place {
        id,
        key: key.to_string(),
        kind,
        name: None,
        capacity,
        light,
        medium,
        cell: None,
        hide_spots: None,
        cover: None,
        area_m2: Some(area),
        parent: None,
        address: None,
        tags,
        sky_light: None,
        biome: None,
        sight_path_m: None,
    }
}

/// Builds the graph of `site` from the state. `water` adds a water place (river bank or shore).
pub fn site_graph(st: &WorldState, site: SiteId, water: bool) -> SiteGraph {
    let seed = st.seed;
    let mut places: Vec<Place> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    let mut keys: BTreeMap<String, PlaceId> = BTreeMap::new();
    let mut add = |places: &mut Vec<Place>, p: Place| {
        keys.insert(p.key.clone(), p.id);
        places.push(p);
    };
    let street = place_id(seed, site, "street");
    add(
        &mut places,
        place(
            street,
            PlaceKind::Street,
            "street",
            Light::Outdoor,
            PlaceMedium::Land,
            STREET_M2,
            tag("street"),
        ),
    );
    let market = place_id(seed, site, "market");
    add(
        &mut places,
        place(
            market,
            PlaceKind::Market,
            "market",
            Light::Outdoor,
            PlaceMedium::Land,
            MARKET_M2,
            tag("market"),
        ),
    );
    links.push(Link {
        a: street,
        b: market,
        kind: LinkKind::Street,
        length_m: Some(60.0),
        door_id: None,
    });
    if water {
        let w = place_id(seed, site, "water");
        add(
            &mut places,
            place(
                w,
                PlaceKind::Water,
                "water",
                Light::Outdoor,
                PlaceMedium::Water,
                WATER_M2,
                tag("water"),
            ),
        );
        links.push(Link {
            a: street,
            b: w,
            kind: LinkKind::Water,
            length_m: Some(120.0),
            door_id: None,
        });
    }
    // Dwellings by address, workplaces by occupation: both in sorted order.
    let mut homes: BTreeMap<String, (Option<Address>, Vec<PersonId>)> = BTreeMap::new();
    let mut works: BTreeMap<String, Vec<PersonId>> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        if p.core.site != site || !p.core.alive {
            continue;
        }
        // Who has no address yet lives alone in a dwelling keyed by himself, and it has no address.
        let addr = p.ext.address;
        let label = addr.map_or_else(|| format!("p{}", p.core.natural), |a| a.to_string());
        homes
            .entry(label)
            .or_insert_with(|| (addr, Vec::new()))
            .1
            .push(pid);
        if let Some(job) = p.econ.job.as_ref() {
            works.entry(job.occupation.clone()).or_default().push(pid);
        }
    }
    let mut home_of = BTreeMap::new();
    let mut work_of = BTreeMap::new();
    for (label, (addr, who)) in &homes {
        let key = format!("home.{label}");
        let id = place_id(seed, site, &key);
        let area = (HOME_M2_PER_HEAD * who.len() as f64).max(HOME_MIN_M2);
        let mut p = place(
            id,
            PlaceKind::Room,
            &key,
            Light::Indoor,
            PlaceMedium::Land,
            area,
            tag("home"),
        );
        p.address = *addr;
        add(&mut places, p);
        links.push(Link {
            a: street,
            b: id,
            kind: LinkKind::Door,
            length_m: Some(10.0),
            door_id: None,
        });
        for pid in who {
            home_of.insert(*pid, id);
        }
    }
    for (occ, who) in &works {
        let key = format!("work.{occ}");
        let id = place_id(seed, site, &key);
        add(
            &mut places,
            place(
                id,
                PlaceKind::Work,
                &key,
                Light::Indoor,
                PlaceMedium::Land,
                WORK_M2,
                tag("work"),
            ),
        );
        links.push(Link {
            a: street,
            b: id,
            kind: LinkKind::Door,
            length_m: Some(40.0),
            door_id: None,
        });
        for pid in who {
            work_of.insert(*pid, id);
        }
    }
    let graph = PlaceGraph {
        seed,
        settlement: site,
        places,
        links,
        doors: Vec::new(),
        home: None,
        work: None,
    };
    SiteGraph {
        graph,
        keys,
        home_of,
        work_of,
        street,
    }
}

impl SiteGraph {
    pub fn place(&self, id: PlaceId) -> Option<&Place> {
        self.graph.places.iter().find(|p| p.id == id)
    }
    /// Neighbouring places with the link kind, in link order.
    pub fn neighbours(&self, id: PlaceId) -> Vec<(PlaceId, LinkKind)> {
        self.graph
            .links
            .iter()
            .filter_map(|l| {
                if l.a == id {
                    Some((l.b, l.kind))
                } else if l.b == id {
                    Some((l.a, l.kind))
                } else {
                    None
                }
            })
            .collect()
    }
    /// Is the place indoors (w3 3.2): light class not outdoor and not a water medium.
    pub fn indoors(&self, id: PlaceId) -> bool {
        self.place(id).is_some_and(Place::is_indoors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::genesis;
    use we_core::time::Epoch;

    fn state(persons: u32) -> WorldState {
        let cfg = EngineConfig::bare();
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = persons;
        let seed = WorldSeed(9);
        let d = genesis::derive(seed, &spec, &cfg).unwrap();
        let (or, _) = genesis::oracles(seed, &spec, &cfg, &d, Epoch::new(d.start()));
        genesis::populate(seed, &spec, &cfg, &d, &or).unwrap().0
    }

    #[test]
    fn the_graph_is_a_pure_function_of_the_state() {
        let st = state(12);
        let g = site_graph(&st, genesis::BARE_SITE, false);
        assert_eq!(g, site_graph(&st, genesis::BARE_SITE, false));
        // Everybody has a home; every home hangs on the street by a door.
        assert_eq!(g.home_of.len(), 12);
        for home in g.home_of.values() {
            assert!(g.indoors(*home));
            assert!(g.neighbours(*home).contains(&(g.street, LinkKind::Door)));
        }
        assert!(!g.indoors(g.street));
        assert!(g.keys.contains_key("market") && !g.keys.contains_key("water"));
        // Ids are unique and stable.
        let mut ids: Vec<PlaceId> = g.graph.places.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), g.graph.places.len());
        assert_eq!(g.street, place_id(st.seed, genesis::BARE_SITE, "street"));
        assert_ne!(
            place_id(st.seed, genesis::BARE_SITE, "street"),
            place_id(WorldSeed(10), genesis::BARE_SITE, "street")
        );
        // Dwellings are sized by their residents.
        for p in g.graph.places.iter().filter(|p| p.kind == PlaceKind::Room) {
            assert!(p.area_m2.is_some_and(|a| a >= HOME_MIN_M2));
        }
    }

    /// REQ-WORLD-5 (DECISIONS 32): the graph passes the contract check, a place carries its key and no
    /// display name, and a dwelling the typed address of who lives there, or none.
    #[test]
    fn places_carry_their_key_and_typed_address() {
        use we_contracts::validate::Record;
        let mut st = state(12);
        let lost = st.people.iter().map(|(id, _)| id).next().unwrap();
        st.people.get_mut(lost).unwrap().ext.address = None;
        let g = site_graph(&st, genesis::BARE_SITE, true);
        assert!(g.graph.check().is_ok(), "{:?}", g.graph.check());
        for p in &g.graph.places {
            assert_eq!(g.keys.get(&p.key), Some(&p.id), "{}", p.key);
            // The id is that of the key, so the key in the place cannot drift from the saved ids.
            assert_eq!(p.id, place_id(st.seed, genesis::BARE_SITE, &p.key), "{}", p.key);
            assert_eq!(p.name, None);
        }
        assert_eq!(g.keys.len(), g.graph.places.len());
        for (pid, home) in &g.home_of {
            let addr = st.people.get(*pid).unwrap().ext.address;
            assert_eq!(addr.is_none(), *pid == lost);
            let p = g.place(*home).unwrap();
            assert_eq!(p.address, addr);
            let label = match addr {
                Some(a) => a.to_string(),
                None => format!("p{}", st.people.get(*pid).unwrap().core.natural),
            };
            assert_eq!(p.key, format!("home.{label}"));
        }
        assert_eq!(g.place(g.street).unwrap().key, "street");
        assert_eq!(g.place(g.street).unwrap().address, None);
        assert!(!g.work_of.is_empty());
        for (pid, work) in &g.work_of {
            let job = st.people.get(*pid).unwrap().econ.job.as_ref().unwrap();
            let p = g.place(*work).unwrap();
            assert_eq!(p.key, format!("work.{}", job.occupation));
            assert_eq!(p.address, None);
        }
    }

    #[test]
    fn water_adds_a_water_place() {
        let st = state(3);
        let g = site_graph(&st, genesis::BARE_SITE, true);
        let w = g.keys["water"];
        assert!(g
            .place(w)
            .is_some_and(|p| p.medium == PlaceMedium::Water && p.kind == PlaceKind::Water));
        assert!(g.neighbours(g.street).contains(&(w, LinkKind::Water)));
        assert!(!g.indoors(w));
        // A site without people still has its public places.
        let other = SiteId {
            cell: we_core::id::CellId(77),
            nth: 0,
        };
        let empty = site_graph(&st, other, false);
        assert_eq!(empty.graph.places.len(), 2);
        assert!(empty.home_of.is_empty());
    }
}
