//! \[NEW\] The place graph of a site as a pure function of the world state (w1 3.21.1, w3 3.2 step 2).
//!
//! `WorldState` holds no `PlaceGraph` (requests/we-sim.md item 27), so the facade derives one per
//! site from what the state stores: the addresses of the residents (`we_sim::homes`), their
//! occupations and the site record. Place ids are derived from `(site, natural key)`, so a place keeps
//! its id from graph to graph, and the graph grows deterministically when residents materialise. The
//! graphs in use are rebuilt by `Engine::refresh_places`; when the state has moved on from them they are
//! saved with the snapshot (`Snapshot.places`), so a reopened world has the graphs it was closed with. A
//! place carries its natural key in `Place.key` and no display name (DECISIONS 61); a dwelling carries the
//! typed address of its residents. we-sim reads the graph through `WorldOracles::place_graph`.
//!
//! Layout: one street; one dwelling per address behind a door; one workplace per occupation, in the
//! open where the occupation is practised outdoors (`work_kind`, DECISIONS 63), where also works whoever
//! has a job there under another occupation (DECISIONS 67); a market; a water place when the site
//! record says there is open water; the field of the settlement, where land is worked (DECISIONS 44). Areas are per-capita floor norms marked \[unverified\].
use std::collections::BTreeMap;
use we_contracts::keys::PropKey;
use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Address, Link, Place, PlaceGraph};
use we_core::id::{PersonId, PlaceId, SiteId};
use we_mind::mind::occupations::{occupation, Workplace, OCCUPATIONS};
use we_sim::hazards::{dwelling_key, home_place_id};
use we_sim::WorldState;

/// The stable id of a place of a site. we-sim owns it and its RNG domain, because its hazard pass
/// derives the place of a dwelling that is not in the graph yet (`we_sim::hazards::home_place_id`).
pub use we_sim::hazards::place_id;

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

/// The graph of one site with its key index, as `site_graph` derived it at the last
/// `Engine::refresh_places`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SiteGraph {
    pub graph: PlaceGraph,
    pub keys: BTreeMap<String, PlaceId>,
    pub home_of: BTreeMap<PersonId, PlaceId>,
    pub work_of: BTreeMap<PersonId, PlaceId>,
    pub street: PlaceId,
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

/// The kind of the place an occupation is practised at, from its row in the occupation table
/// (`Workplace`): a field, the shore, the road and the wild lie in the open, everything else is a
/// building. An occupation without a row is taken to work in one, too.
fn work_kind(occ: &str) -> PlaceKind {
    match occupation(occ).map(|r| r.workplace) {
        Some(Workplace::Field) => PlaceKind::Field,
        // The bank or the boat, not the water itself: who works there does not swim.
        Some(Workplace::Water) => PlaceKind::Pier,
        Some(Workplace::Road) => PlaceKind::Street,
        Some(Workplace::Wild) => PlaceKind::Forest,
        Some(
            Workplace::Shop
            | Workplace::Clinic
            | Workplace::School
            | Workplace::Kitchen
            | Workplace::Workshop
            | Workplace::Office
            | Workplace::Barracks
            | Workplace::Home
            | Workplace::Temple,
        )
        | None => PlaceKind::Work,
    }
}

/// The key of the workplace of an occupation.
pub fn work_key(occ: &str) -> String {
    format!("work.{occ}")
}

/// The occupation behind every workplace `site` can have: those of the table and those its people have.
fn workplaces(st: &WorldState, site: SiteId) -> BTreeMap<PlaceId, String> {
    let own = st
        .people
        .iter()
        .filter(|(_, p)| p.core.site == site)
        .filter_map(|(_, p)| p.econ.job.as_ref())
        .map(|job| job.occupation.as_str());
    OCCUPATIONS
        .iter()
        .map(|r| r.id)
        .chain(own)
        .map(|occ| (place_id(st.seed, site, &work_key(occ)), occ.to_string()))
        .collect()
}

/// The keys of every open-air place `site_graph` can give a site; its other places (dwellings and
/// buildings people work in) are under a roof.
pub fn open_keys() -> impl Iterator<Item = String> {
    let works = OCCUPATIONS
        .iter()
        .filter(|r| we_space::graph::light_of(work_kind(r.id)) == Light::Outdoor)
        .map(|r| work_key(r.id));
    ["street", "market", "water", "field"]
        .into_iter()
        .map(String::from)
        .chain(works)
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
    // Dwellings by address, workplaces by occupation: both in sorted order. Whose job has a place already
    // works there, whatever the occupation: a workplace stands while somebody works in it.
    let mut known: Option<BTreeMap<PlaceId, String>> = None;
    let mut homes: BTreeMap<String, (Option<Address>, Vec<PersonId>)> = BTreeMap::new();
    let mut works: BTreeMap<String, Vec<PersonId>> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        if p.core.site != site || !p.core.alive {
            continue;
        }
        // Who has no address yet lives alone in a dwelling keyed by himself, and it has no address.
        homes
            .entry(dwelling_key(p))
            .or_insert_with(|| (p.ext.address, Vec::new()))
            .1
            .push(pid);
        if let Some(job) = p.econ.job.as_ref() {
            let own = place_id(seed, site, &work_key(&job.occupation));
            let elsewhere = job
                .place
                .filter(|at| *at != own)
                .and_then(|at| known.get_or_insert_with(|| workplaces(st, site)).get(&at).cloned());
            let occ = elsewhere.unwrap_or_else(|| job.occupation.clone());
            works.entry(occ).or_default().push(pid);
        }
    }
    let mut home_of = BTreeMap::new();
    let mut work_of = BTreeMap::new();
    for (label, (addr, who)) in &homes {
        let key = format!("home.{label}");
        // the one source of dwelling keys and ids: the hazard pass and the graph name the same place
        let id = home_place_id(seed, site, label);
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
        let key = work_key(occ);
        let id = place_id(seed, site, &key);
        let kind = work_kind(occ);
        // Open ground is as large as the public place of its sort, and no door leads to it.
        let (area, way) = match kind {
            PlaceKind::Field | PlaceKind::Forest => (FIELD_M2, LinkKind::Road),
            PlaceKind::Pier => (WATER_M2, LinkKind::Road),
            PlaceKind::Street => (STREET_M2, LinkKind::Road),
            _ => (WORK_M2, LinkKind::Door),
        };
        add(
            &mut places,
            place(
                id,
                kind,
                &key,
                we_space::graph::light_of(kind),
                PlaceMedium::Land,
                area,
                tag("work"),
            ),
        );
        links.push(Link {
            a: street,
            b: id,
            kind: way,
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
        self.place(id).is_some_and(Place::is_indoors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::genesis;
    use std::collections::BTreeSet;
    use we_core::id::WorldSeed;
    use we_core::time::{Epoch, LocalDay};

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
        // s09 LIGHT_OF: a dwelling is lit by its windows, a workplace by its kind.
        for home in g.home_of.values() {
            assert_eq!(g.place(*home).unwrap().light, Light::Window);
        }
        assert!(!g.work_of.is_empty());
        for (pid, work) in &g.work_of {
            let job = st.people.get(*pid).unwrap().econ.job.as_ref().unwrap();
            let (p, kind) = (g.place(*work).unwrap(), work_kind(&job.occupation));
            assert_eq!((p.kind, p.light), (kind, we_space::graph::light_of(kind)));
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

    /// The hazard pass of we-sim names the dwelling of whoever lost a home on an earlier day before the
    /// graph is rebuilt (`we_sim::hazards::home_places`): it must be the place the graph then has for it.
    #[test]
    fn the_graph_and_the_hazard_pass_give_a_dwelling_one_id() {
        let mut st = state(12);
        // One of them has no address and is housed under their own key.
        let unaddressed = st.people.keys().next().unwrap();
        let from = st
            .people
            .get_mut(unaddressed)
            .unwrap()
            .ext
            .address
            .take()
            .unwrap();
        let site = genesis::BARE_SITE;
        let g = site_graph(&st, site, false);
        for (pid, p) in st.people.iter() {
            if pid == unaddressed {
                assert_eq!(dwelling_key(p), format!("p{}", p.core.natural));
            }
            let key = format!("home.{}", dwelling_key(p));
            assert_eq!(g.keys[&key], g.home_of[&pid], "{pid:?}");
        }
        // Everybody lost another home the day before, and `ext.home` still names it.
        let ss = st.sites.get(site).unwrap();
        let (tech, today) = (ss.tech, ss.clock(st.epoch).local(st.now).day);
        let ruin = PlaceId(900);
        for pid in st.people.keys().collect::<Vec<_>>() {
            let p = st.people.get_mut(pid).unwrap();
            p.ext.home = Some(ruin);
            p.ext.displaced = Some(we_sim::wide::Displaced {
                day: LocalDay(today.0 - 1),
                cause: "house_fire".into(),
                from,
                home: Some(ruin),
            });
        }
        let hsite = we_hazards::local::Site::flat(we_planet::Biome::Grassland);
        let met: BTreeSet<PlaceId> = we_sim::hazards::home_places(&st, None, site, tech, &hsite)
            .iter()
            .map(|p| p.id)
            .collect();
        assert!(
            met.contains(&g.home_of[&unaddressed]),
            "the dwelling without an address"
        );
        assert_eq!(met, g.home_of.values().copied().collect::<BTreeSet<_>>());
    }

    /// REQ-WORLD-5 (DECISIONS 61): the graph passes the contract check, a place carries its key and no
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

    /// stubs:S12 (DECISIONS 63): who works in a field, on the water, on the road or in the wild is
    /// outdoors at work in the graph we-sim reads for its hazards; a smith is under a roof.
    #[test]
    fn an_outdoor_occupation_is_practised_in_the_open() {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 12;
        let store = we_core::record::MemStore::new();
        let mut e =
            crate::Engine::genesis(WorldSeed(9), &spec, EngineConfig::bare(), store).unwrap();
        let site = e.info().home_site;
        let job = e.st.people.iter().find_map(|(_, p)| p.econ.job.clone());
        let job = job.expect("somebody has a job");
        let cases = [
            ("farmer", PlaceKind::Field, LinkKind::Road),
            ("fisher", PlaceKind::Pier, LinkKind::Road),
            ("carter", PlaceKind::Street, LinkKind::Road),
            ("woodcutter", PlaceKind::Forest, LinkKind::Road),
            ("smith", PlaceKind::Work, LinkKind::Door),
            ("no_such_trade", PlaceKind::Work, LinkKind::Door),
        ];
        let who: Vec<PersonId> = e.st.people.keys().take(cases.len()).collect();
        assert_eq!(who.len(), cases.len());
        for (pid, (occ, _, _)) in who.iter().zip(&cases) {
            let mut own = job.clone();
            (own.person, own.occupation, own.place) = (*pid, occ.to_string(), None);
            e.st.people.get_mut(*pid).unwrap().econ.job = Some(own);
        }
        e.refresh_places();
        let g = &e.graphs[&site];
        let seen = e.or.place_graph(site).expect("the graph we-sim reads");
        for (pid, (occ, kind, way)) in who.iter().zip(&cases) {
            let work = g.work_of[pid];
            assert_eq!(work, place_id(e.st.seed, site, &format!("work.{occ}")), "{occ}");
            let p = seen.places.iter().find(|p| p.id == work).unwrap();
            assert_eq!((p.kind, p.medium), (*kind, PlaceMedium::Land), "{occ}");
            assert_eq!(p.is_indoors(), *kind == PlaceKind::Work, "{occ}");
            assert_eq!(g.neighbours(work), [(g.street, *way)], "{occ}");
        }
        // `open_keys` names the open-air places and no other.
        let open: BTreeSet<String> = open_keys().collect();
        let g = site_graph(&e.st, site, true);
        for (key, id) in &g.keys {
            assert_eq!(open.contains(key), !g.indoors(*id), "{key}");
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
