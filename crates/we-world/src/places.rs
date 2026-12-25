//! \[NEW\] The place graph of a site as a pure function of the world state (w1 3.21.1, w3 3.2 step 2).
//!
//! `WorldState` holds no `PlaceGraph` (requests/we-sim.md item 27), so the facade derives one per
//! site from what the state stores: the addresses of the residents (`we_sim::homes`), their
//! occupations and the site record. Place ids are derived from `(site, natural key)`, so the graph
//! is identical after a reload and grows deterministically when residents materialise.
//!
//! Layout: one street; one dwelling per address behind a door; one workplace per occupation; a
//! market; a water place when the site record says there is open water; the field of the settlement,
//! where land is worked (DECISIONS 32). Areas are per-capita floor norms marked \[unverified\].
use std::collections::BTreeMap;
use we_contracts::keys::PropKey;
use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Link, Place, PlaceGraph};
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
/// The field of a settlement, m2 (one hectare) \[unverified\].
pub const FIELD_M2: f64 = 10_000.0;
/// Road from the street to the field, m \[unverified\].
pub const FIELD_ROAD_M: f64 = 300.0;

/// The derived graph of one site with its key index.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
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
    name: &str,
    light: Light,
    medium: PlaceMedium,
    area: f64,
    tags: Vec<PropKey>,
) -> Place {
    // Standing capacity at 0.5 m2 per person (Fruin level of service E) [unverified].
    let capacity = Some((area / 0.5).floor().max(1.0) as u32);
    Place {
        id,
        kind,
        name: name.to_string(),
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
    let mut add = |places: &mut Vec<Place>, key: String, p: Place| {
        keys.insert(key, p.id);
        places.push(p);
    };
    let street = place_id(seed, site, "street");
    add(
        &mut places,
        "street".into(),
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
        "market".into(),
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
            "water".into(),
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
    let mut homes: BTreeMap<String, Vec<PersonId>> = BTreeMap::new();
    let mut works: BTreeMap<String, Vec<PersonId>> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        if p.core.site != site || !p.core.alive {
            continue;
        }
        let addr = p
            .ext
            .address
            .as_ref()
            .map(|a| a.to_string())
            .unwrap_or_else(|| format!("p{}", p.core.natural));
        homes.entry(addr).or_default().push(pid);
        if let Some(job) = p.econ.job.as_ref() {
            works.entry(job.occupation.clone()).or_default().push(pid);
        }
    }
    let mut home_of = BTreeMap::new();
    let mut work_of = BTreeMap::new();
    for (addr, who) in &homes {
        let key = format!("home.{addr}");
        let id = place_id(seed, site, &key);
        let area = (HOME_M2_PER_HEAD * who.len() as f64).max(HOME_MIN_M2);
        let mut p = place(
            id,
            PlaceKind::Room,
            &key,
            we_space::graph::light_of(PlaceKind::Room),
            PlaceMedium::Land,
            area,
            tag("home"),
        );
        p.address = Some(addr.clone());
        add(&mut places, key, p);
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
            key,
            place(
                id,
                PlaceKind::Work,
                occ,
                we_space::graph::light_of(PlaceKind::Work),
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
    // Last, so that the order of the other places and links is the one they had without it.
    let field = place_id(seed, site, "field");
    add(
        &mut places,
        "field".into(),
        place(
            field,
            PlaceKind::Field,
            "field",
            we_space::graph::light_of(PlaceKind::Field),
            PlaceMedium::Land,
            FIELD_M2,
            tag("field"),
        ),
    );
    links.push(Link {
        a: street,
        b: field,
        kind: LinkKind::Road,
        length_m: Some(FIELD_ROAD_M),
        door_id: None,
    });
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
        self.place(id)
            .is_some_and(|p| p.light != Light::Outdoor && p.medium != PlaceMedium::Water)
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
        // s09 LIGHT_OF: a dwelling is lit by its windows, a workplace is an inner room.
        for home in g.home_of.values() {
            assert_eq!(g.place(*home).unwrap().light, Light::Window);
        }
        assert!(!g.work_of.is_empty());
        for work in g.work_of.values() {
            assert_eq!(g.place(*work).unwrap().light, Light::Indoor);
        }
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
        assert_eq!(empty.keys.keys().collect::<Vec<_>>(), ["field", "market", "street"]);
        assert_eq!(empty.graph.places.len(), 3);
        assert!(empty.home_of.is_empty());
    }

    #[test]
    fn every_site_has_a_field_on_a_road() {
        let st = state(3);
        for water in [false, true] {
            let g = site_graph(&st, genesis::BARE_SITE, water);
            let f = g.keys["field"];
            let p = g.place(f).unwrap();
            assert_eq!((p.kind, p.medium), (PlaceKind::Field, PlaceMedium::Land));
            assert!(!g.indoors(f));
            assert_eq!(g.neighbours(f), [(g.street, LinkKind::Road)]);
            // It comes last: the other places keep their order.
            assert_eq!(g.graph.places.last().unwrap().id, f);
        }
    }
}
