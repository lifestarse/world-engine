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
//! Layout: the streets of the village, cut where two cross and where a door opens (`SettlementPlan::streets_to`), the crossing in
//! the middle being the place "street" every settlement has; one dwelling per address behind a door; one workplace per occupation, in the
//! open where the occupation is practised outdoors (`work_kind`, DECISIONS 63), where also works whoever
//! has a job there under another occupation (DECISIONS 67); a market; a water place when the site
//! record says there is open water, and the bank of who works on it beside it; the field of the settlement, where land
//! is worked (DECISIONS 44) and its soldiers camp; the guard house, where the law holds people. The dwelling and the
//! workplace of who is away from the settlement stand empty until he comes back.
//! Areas are per-capita floor norms marked \[unverified\].
//!
//! Cells: where a stretch of street, a dwelling, a workplace under a roof, the market and the water are, the plan of the village
//! says (`we_sim::homes::village_of`). The fields, the woods and the bank have no cell of their own, a flat neither: the
//! town has no plan.
//!
//! Lengths: those of the plan, from the middle of a cell to the middle of the next. The fields and the woods lie where the
//! streets run out of the built ground, half their own side beyond it. The way to the water is the one on the ground, or to
//! the nearest water of the planet; where nobody knows it, `WATER_WITHIN_M`. A house without a lot, a flat of the town too,
//! has its door at the crossing.
//!
//! Doors: every dwelling and every workplace under a roof has one (`we_sim::marks::door_of`), and who lives or works
//! there holds its key. The state in the graph is the untouched one; the present state is that of the world
//! (`Marks::door_now`), so an opened or locked door does not make the graph differ from that of the state.
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::arena::Exit;
use we_contracts::keys::{ExitId, PropKey};
use we_contracts::scales::{DoorKind, Light, LinkKind, PlaceKind, PlaceMedium};
use we_contracts::space::{Address, Door, Link, Place, PlaceGraph};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_environ::consts::CELL_M;
use we_mind::mind::occupations::OCCUPATIONS;
use we_mind::person::work::Job;
use we_sim::hazards::{dwelling_key, home_place_id};
use we_sim::homes::into_the_country_m;
use we_sim::WorldState;
use we_space::graph::CellXy;
use we_space::plots::{Lot, SettlementPlan};

/// The stable id of a place of a site. we-sim owns it and its RNG domain, because its hazard pass
/// derives the place of a dwelling that is not in the graph yet (`we_sim::hazards::home_place_id`).
pub use we_sim::hazards::place_id;
/// Where an occupation is practised: the plan of the village gives its lots by the same rule.
pub use we_sim::homes::{stretch_key, work_key, work_kind, FIELD_M2, FIELD_ROAD_M};

/// Floor area per resident of a dwelling and the least of it: what heats a home reckons with the same.
pub use we_sim::fires::{HOME_M2_PER_HEAD, HOME_MIN_M2};
/// Workshop floor, m2 \[unverified\].
pub const WORK_M2: f64 = 60.0;
/// The ground about somebody who stands in a street, m2 (30 m x 30 m) \[unverified\]: that of two stretches near each other is
/// partly the same.
pub const STREET_M2: f64 = 900.0;
/// Market square, m2 \[unverified\].
pub const MARKET_M2: f64 = 400.0;
/// Water place (bank and shallows), m2 \[unverified\].
pub const WATER_M2: f64 = 400.0;
/// A settlement has open water when some lies within a day's walk of it (`we_society::geo::ground_at`). Where no plan and no
/// planet says how far, its people are taken to walk as far as that, m: no less is known, and water for nothing is not.
pub const WATER_WITHIN_M: f64 = we_society::geo::DAILY_WALK_KM * 1000.0;
/// From the bank or the boat of who works on the water to the open water, m \[unverified\].
pub const PIER_WATER_M: f64 = 5.0;

pub(crate) use we_sim::senses::mean_distance_m;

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

/// The lot a dwelling or a workplace under a roof has on the plan of its village; None = it has none.
pub fn lot_of<'a>(v: &'a SettlementPlan, key: &str, address: Option<&Address>) -> Option<&'a Lot> {
    address.map_or_else(|| v.work(key), |a| v.lot(a))
}

/// From the crossing to the middle of the market beside it, m: two cells by two at its corner. Where water leaves no room for
/// one, people trade on the crossing itself.
fn market_m(v: Option<&SettlementPlan>) -> f64 {
    let Some((v, (x, y))) = v.and_then(|v| Some((v, v.crossing?))) else {
        return we_core::math::hypot(1.5 * CELL_M, 1.5 * CELL_M);
    };
    let n = v.market.len().max(1) as f64;
    let mean = |own: usize, of: fn(&CellXy) -> usize| {
        let off = v.market.iter().map(|c| of(c) as f64 - own as f64);
        off.sum::<f64>() / n * CELL_M
    };
    we_core::math::hypot(mean(x, |c| c.0), mean(y, |c| c.1))
}

/// The occupation behind every workplace `site` can have: those of the table and those its people have.
fn workplaces(st: &WorldState, site: SiteId) -> BTreeMap<PlaceId, String> {
    let own = st
        .people
        .iter()
        .filter_map(|(_, p)| {
            if p.is_at(site) {
                p.econ.job.as_ref()
            } else {
                left_at(p, site)?.job.as_ref()
            }
        })
        .map(|job| job.occupation.as_str());
    OCCUPATIONS
        .iter()
        .map(|r| r.id)
        .chain(own)
        .map(|occ| (place_id(st.seed, site, &work_key(occ)), occ.to_string()))
        .collect()
}

/// What a living person who is away from `site` has left there: its home and its workplace wait for him.
fn left_at(p: &we_sim::state::Person, site: SiteId) -> Option<&we_sim::state::LeftHome> {
    p.ext
        .left
        .as_ref()
        .filter(|l| p.core.alive && l.site == site)
}

/// The keys of the workplaces in the woods around a settlement.
pub fn wood_keys() -> impl Iterator<Item = String> {
    let works = OCCUPATIONS.iter().map(|r| r.id);
    works
        .filter(|id| work_kind(id) == PlaceKind::Forest)
        .map(work_key)
}

/// The keys of every open-air place `site_graph` can give a site; its other places (dwellings and
/// buildings people work in) are under a roof.
pub fn open_keys() -> impl Iterator<Item = String> {
    let works = OCCUPATIONS
        .iter()
        .filter(|r| we_space::graph::light_of(work_kind(r.id)) == Light::Outdoor)
        .map(|r| work_key(r.id));
    ["street", "market", "water", "field", we_sim::soil::WILD]
        .into_iter()
        .map(String::from)
        .chain(works)
}

/// Who lives at a place of `site` by its map (`SiteGraph::home_of`) as the state is now, without the rest of the map.
pub(crate) fn dwellers(st: &WorldState, site: SiteId, place: PlaceId) -> Vec<PersonId> {
    let home = |p: &we_sim::state::Person| home_place_id(st.seed, site, &dwelling_key(p));
    let mut all = st.residents(site);
    all.retain(|id| st.people.get(*id).is_some_and(|p| home(p) == place));
    all
}

/// Builds the graph of `site` from the state. `water` adds a water place (river bank or shore): whether the ground
/// of the site has open water (`SiteState.ground`).
pub fn site_graph(st: &WorldState, site: SiteId, water: bool) -> SiteGraph {
    let seed = st.seed;
    let mut places: Vec<Place> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    let mut doors: Vec<Door> = Vec::new();
    let mut keys: BTreeMap<String, PlaceId> = BTreeMap::new();
    let village = we_sim::homes::village_of(st, site);
    let cell_at = |p: &Place| -> Option<CellXy> {
        let v = village.as_ref()?;
        match p.kind {
            PlaceKind::Market => v.market.first().copied(),
            PlaceKind::Water => v.water,
            PlaceKind::Street => v.stretch(p.id),
            _ => lot_of(v, &p.key, p.address.as_ref()).map(|l| l.cell),
        }
    };
    let mut add = |places: &mut Vec<Place>, mut p: Place| {
        p.cell = cell_at(&p).map(|(x, y)| (x as i32, y as i32));
        keys.insert(p.key.clone(), p.id);
        places.push(p);
    };
    let street = place_id(seed, site, "street");
    // The cells of the streets somebody needs, and the place each of them is.
    let mut doors_at: BTreeSet<CellXy> = BTreeSet::new();
    let crossing = village.as_ref().and_then(|v| v.crossing);
    let mut stretch = |cell: Option<CellXy>| match cell {
        Some(c) if cell != crossing => {
            doors_at.insert(c);
            place_id(seed, site, &stretch_key(c))
        }
        _ => street,
    };
    let way_out = village.as_ref().and_then(|v| v.way_out()).map(|(c, _)| c);
    // No plan: the whole way out of the village is still to be walked.
    let to_edge =
        [FIELD_ROAD_M - into_the_country_m(FIELD_M2), 0.0][usize::from(way_out.is_some())];
    let beyond = |m2: f64| Some(to_edge + into_the_country_m(m2));
    let shore = village.as_ref().and_then(|v| v.shore);
    let shore_m = Some(shore.map_or(WATER_WITHIN_M, |s| s.m));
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
        length_m: Some(market_m(village.as_deref())),
        door_id: None,
    });
    let open_water = water.then(|| place_id(seed, site, "water"));
    if let Some(w) = open_water {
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
            a: stretch(shore.map(|s| s.from)),
            b: w,
            kind: LinkKind::Water,
            length_m: shore_m,
            door_id: None,
        });
    }
    // Dwellings by address, workplaces by occupation: both in sorted order. Whose job has a place already
    // works there, whatever the occupation: a workplace stands while somebody works in it.
    let mut known: Option<BTreeMap<PlaceId, String>> = None;
    let mut homes: BTreeMap<String, (Option<Address>, Vec<PersonId>)> = BTreeMap::new();
    let mut works: BTreeMap<String, Vec<PersonId>> = BTreeMap::new();
    let mut occupation_at = |job: &Job| {
        let own = place_id(seed, site, &work_key(&job.occupation));
        let elsewhere = job.place.filter(|at| *at != own).and_then(|at| {
            known
                .get_or_insert_with(|| workplaces(st, site))
                .get(&at)
                .cloned()
        });
        elsewhere.unwrap_or_else(|| job.occupation.clone())
    };
    for (pid, p) in st.people.iter() {
        if !p.is_at(site) || !p.core.alive {
            // The home and the workplace of who is away stand without him, else he has nothing to come back to and what
            // lies there lies nowhere.
            if let Some(left) = left_at(p, site) {
                if let Some(a) = left.address {
                    homes
                        .entry(a.to_string())
                        .or_insert_with(|| (Some(a), Vec::new()));
                }
                if let Some(job) = left.job.as_ref() {
                    works.entry(occupation_at(job)).or_default();
                }
            }
            continue;
        }
        // Who has no address yet lives alone in a dwelling keyed by himself, and it has no address.
        homes
            .entry(dwelling_key(p))
            .or_insert_with(|| (p.ext.address, Vec::new()))
            .1
            .push(pid);
        if let Some(job) = p.econ.job.as_ref() {
            works.entry(occupation_at(job)).or_default().push(pid);
        }
    }
    // A house does not go with who lived or worked in it: while a thing lies there, a dead body too, it stands. The
    // settlement knows its houses by their places (`SiteState.houses`).
    let laid: BTreeSet<PlaceId> = st
        .items
        .iter()
        .filter_map(|it| match &it.at {
            we_contracts::items::ItemAt::Place { holder, .. } => Some(*holder),
            _ => None,
        })
        .collect();
    if !laid.is_empty() {
        let houses = st.sites.get(site).into_iter().flat_map(|s| &s.houses);
        for (_, house) in houses.filter(|(id, _)| laid.contains(*id)) {
            homes
                .entry(house.label.clone())
                .or_insert_with(|| (house.address, Vec::new()));
        }
        for (id, occ) in workplaces(st, site) {
            if laid.contains(&id) {
                works.entry(occ).or_default();
            }
        }
    }
    // The untouched door of a place under a roof, with the keys of who lives or works there.
    let mut door_to = |id: PlaceId, who: &[PersonId]| {
        let d = we_sim::marks::door_of(id);
        doors.push(Door {
            key_holders: who.iter().map(|p| ActorId::Person(*p)).collect(),
            // What its leaf takes of a sound when it is shut, as in a scene.
            sound_loss_db: we_links::perception::DOOR_LOSS_DB,
            ..Door::new(d, DoorKind::Door, we_sim::marks::UNTOUCHED_DOOR)
        });
        d
    };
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
        let lot = (village.as_ref()).and_then(|v| lot_of(v, &key, addr.as_ref()));
        add(&mut places, p);
        links.push(Link {
            a: stretch(lot.map(|l| l.door)),
            b: id,
            kind: LinkKind::Door,
            length_m: Some(CELL_M),
            door_id: Some(door_to(id, who)),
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
        let (area, way, from, length_m) = match kind {
            PlaceKind::Field | PlaceKind::Forest => {
                (FIELD_M2, LinkKind::Road, way_out, beyond(FIELD_M2))
            }
            PlaceKind::Pier => (WATER_M2, LinkKind::Road, shore.map(|s| s.from), shore_m),
            PlaceKind::Street => (STREET_M2, LinkKind::Road, way_out, beyond(STREET_M2)),
            _ => {
                let lot = village.as_ref().and_then(|v| lot_of(v, &key, None));
                let door = lot.map(|l| l.door);
                (WORK_M2, LinkKind::Door, door, Some(CELL_M))
            }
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
            a: stretch(from),
            b: id,
            kind: way,
            length_m,
            door_id: (way == LinkKind::Door).then(|| door_to(id, who)),
        });
        for pid in who {
            work_of.insert(*pid, id);
        }
    }
    // Last, so that the order of the other places and links is the one they had without it. It is also the camp of the
    // soldiers of the settlement (`we_sim::polity::MUSTER_PLACE_KEY`).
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
        a: stretch(way_out),
        b: field,
        kind: LinkKind::Road,
        length_m: beyond(FIELD_M2),
        door_id: None,
    });
    // Who works on the water stands beside it.
    if let Some(w) = open_water {
        for pier in places.iter().filter(|p| p.kind == PlaceKind::Pier) {
            links.push(Link {
                a: pier.id,
                b: w,
                kind: LinkKind::Water,
                length_m: Some(PIER_WATER_M),
                door_id: None,
            });
        }
    }
    // The guard house: where the law holds people. That it is a prison the prisoner reads in his custody.
    let guard = place_id(seed, site, we_sim::law::GUARD_KEY);
    add(
        &mut places,
        place(
            guard,
            PlaceKind::Work,
            we_sim::law::GUARD_KEY,
            we_space::graph::light_of(PlaceKind::Work),
            PlaceMedium::Land,
            WORK_M2,
            tag("guard"),
        ),
    );
    let lot = (village.as_ref()).and_then(|v| v.work(we_sim::law::GUARD_KEY));
    links.push(Link {
        a: stretch(lot.map(|l| l.door)),
        b: guard,
        kind: LinkKind::Door,
        length_m: Some(CELL_M),
        door_id: None,
    });
    // The streets, last of all: as far as the doors need them, and where somebody stands or something lies.
    if let Some(v) = &village {
        let lie = laid.iter().copied();
        let stand = st.whereabouts.rows().flat_map(|w| {
            let bound = w.transit.as_ref().map(|t| t.to);
            [Some(w.place), bound].into_iter().flatten()
        });
        let used = lie.chain(stand).filter_map(|p| v.stretch(p));
        doors_at.extend(used.filter(|c| Some(*c) != crossing));
        let net = v.streets_to(&doors_at);
        let id = |c: CellXy| {
            let own = Some(c) != crossing;
            own.then(|| place_id(seed, site, &stretch_key(c)))
                .unwrap_or(street)
        };
        for c in net.cells.iter().filter(|c| Some(**c) != crossing) {
            add(
                &mut places,
                place(
                    id(*c),
                    PlaceKind::Street,
                    &stretch_key(*c),
                    Light::Outdoor,
                    PlaceMedium::Land,
                    STREET_M2,
                    tag("street"),
                ),
            );
        }
        links.extend(net.ways.iter().map(|w| Link {
            a: id(w.a),
            b: id(w.b),
            kind: [LinkKind::Road, LinkKind::Street][usize::from(w.street)],
            length_m: Some(w.m),
            door_id: None,
        }));
    }
    let graph = PlaceGraph {
        seed,
        settlement: site,
        places,
        links,
        doors,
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

    /// How far apart two people at a place are; None = no such place, or its area is unknown.
    pub(crate) fn apart_m(&self, id: PlaceId) -> Option<f64> {
        self.place(id)?.area_m2.map(mean_distance_m)
    }

    /// The links of a place: the place at the other end and the link, in link order.
    fn links_of(&self, id: PlaceId) -> impl Iterator<Item = (PlaceId, &Link)> + '_ {
        self.graph.links.iter().filter_map(move |l| {
            if l.a == id {
                Some((l.b, l))
            } else if l.b == id {
                Some((l.a, l))
            } else {
                None
            }
        })
    }

    /// \[NEW\] Where somebody ends who runs out of a place: from a house into the street before it, from open ground to the
    /// nearest other on land (ties by id). None = no way leads out.
    pub fn way_off(&self, from: PlaceId) -> Option<PlaceId> {
        let far = |l: &Link| l.length_m.unwrap_or(f64::INFINITY);
        self.links_of(from)
            .filter(|(to, _)| {
                self.place(*to)
                    .is_some_and(|p| p.light == Light::Outdoor && p.medium != PlaceMedium::Water)
            })
            .min_by(|(a, x), (b, y)| far(x).total_cmp(&far(y)).then(a.cmp(b)))
            .map(|(to, _)| to)
    }

    /// \[NEW\] The other rooms of the building a place is in: id, kind, area and whether the doors of both stand open.
    /// `open` tells the present state of the door of a place.
    pub fn siblings_of(
        &self,
        place: PlaceId,
        open: impl Fn(PlaceId) -> bool,
    ) -> Vec<(PlaceId, PlaceKind, Option<f64>, bool)> {
        let Some(here) = self.place(place) else {
            return Vec::new();
        };
        let same = |p: &Place| {
            let parent = here.parent.is_some() && here.parent == p.parent;
            let flats = here
                .address
                .zip(p.address)
                .is_some_and(|(a, b)| a.building() == b.building());
            parent || flats
        };
        self.graph
            .places
            .iter()
            .filter(|p| p.id != place && p.is_indoors() && same(p))
            .map(|p| (p.id, p.kind, p.area_m2, open(place) && open(p.id)))
            .collect()
    }

    /// \[NEW\] The exits of a square arena of side `side_m` at a place, besides the way out (`way_off`, the exit 1): the
    /// neighbouring open ground on land, spread evenly round the wall from the way out. The doors of the houses along a
    /// street are no exits: nobody runs into a stranger's room.
    pub fn exits_from(&self, place: PlaceId, side_m: f64) -> Vec<Exit> {
        let off = self.way_off(place);
        let ways: Vec<(PlaceId, LinkKind)> = self
            .links_of(place)
            .filter(|(to, l)| l.door_id.is_none() && l.kind != LinkKind::Door && Some(*to) != off)
            .filter(|(to, _)| {
                self.place(*to)
                    .is_some_and(|p| p.medium != PlaceMedium::Water)
            })
            .map(|(to, l)| (to, l.kind))
            .collect();
        let n = ways.len();
        ways.into_iter()
            .enumerate()
            .map(|(k, (to, kind))| {
                let (x, y) = wall_point(side_m, (k + 1) as f64 / (n + 1) as f64);
                Exit {
                    id: ExitId(2 + k as u64),
                    x,
                    y,
                    to_place: Some(to),
                    open: true,
                    kind,
                }
            })
            .collect()
    }
}

/// The point of the wall of a square of side `side` at the share `f` of its perimeter from the way out, which is in the
/// middle of the side x = side.
fn wall_point(side: f64, f: f64) -> (f64, f64) {
    let d = (side / 2.0 + f * 4.0 * side) % (4.0 * side);
    if d < side {
        (side, d)
    } else if d < 2.0 * side {
        (2.0 * side - d, side)
    } else if d < 3.0 * side {
        (0.0, 3.0 * side - d)
    } else {
        (d - 3.0 * side, 0.0)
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

    /// The stretch of street a place opens to, the kind of the way and its length, m.
    fn front(g: &SiteGraph, of: PlaceId) -> (PlaceId, LinkKind, f64) {
        let street = |p: &PlaceId| g.place(*p).is_some_and(|x| x.key.starts_with("street"));
        let (to, l) = g.links_of(of).find(|(to, _)| street(to)).expect("a street");
        (to, l.kind, l.length_m.expect("a length"))
    }

    #[test]
    fn the_graph_is_a_pure_function_of_the_state() {
        let st = state(12);
        let g = site_graph(&st, genesis::BARE_SITE, false);
        assert_eq!(g, site_graph(&st, genesis::BARE_SITE, false));
        // Everybody has a home; every home hangs on its street by a door.
        assert_eq!(g.home_of.len(), 12);
        for home in g.home_of.values() {
            assert!(g.indoors(*home));
            assert_eq!(g.neighbours(*home).len(), 1);
            let (_, way, m) = front(&g, *home);
            assert_eq!((way, m), (LinkKind::Door, CELL_M));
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
        // A door for every dwelling and every workplace under a roof; who lives or works there has the key.
        let homes: BTreeSet<PlaceId> = g.home_of.values().copied().collect();
        let shops: BTreeSet<PlaceId> = g
            .work_of
            .values()
            .copied()
            .filter(|w| g.indoors(*w))
            .collect();
        assert_eq!(g.graph.doors.len(), homes.len() + shops.len());
        for (pid, at) in g
            .home_of
            .iter()
            .chain(g.work_of.iter().filter(|(_, w)| g.indoors(**w)))
        {
            let door = we_sim::marks::door_of(*at);
            let d = g.graph.doors.iter().find(|d| d.id == door).unwrap();
            assert_eq!(d.state, we_sim::marks::UNTOUCHED_DOOR);
            assert!(d.key_holders.contains(&ActorId::Person(*pid)));
            let way = g.graph.links.iter().find(|l| l.b == *at).unwrap();
            assert_eq!(way.door_id, Some(door));
        }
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
        for home in g.home_of.values() {
            let there = g.home_of.iter().filter(|(_, h)| *h == home);
            let there: Vec<PersonId> = there.map(|(who, _)| *who).collect();
            assert_eq!(dwellers(&st, site, *home), there);
        }
        // Everybody lost another home the day before, and `ext.home` still names it.
        let ss = st.sites.get(site).unwrap();
        let (tech, today) = (ss.tech, ss.clock(st.epoch).local(st.now).day);
        let day_start = ss.clock(st.epoch).day_start(today);
        let ruin = PlaceId(900);
        for pid in st.people.keys().collect::<Vec<_>>() {
            let p = st.people.get_mut(pid).unwrap();
            p.ext.home = Some(ruin);
            p.ext.displaced = Some(we_sim::wide::Displaced {
                at: day_start,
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
            assert_eq!(
                p.id,
                place_id(st.seed, genesis::BARE_SITE, &p.key),
                "{}",
                p.key
            );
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
            ("docker", PlaceKind::Pier, LinkKind::Road),
            ("driver", PlaceKind::Street, LinkKind::Road),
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
            assert_eq!(
                work,
                place_id(e.st.seed, site, &format!("work.{occ}")),
                "{occ}"
            );
            let p = seen.places.iter().find(|p| p.id == work).unwrap();
            assert_eq!((p.kind, p.medium), (*kind, PlaceMedium::Land), "{occ}");
            assert_eq!(p.is_indoors(), *kind == PlaceKind::Work, "{occ}");
            assert_eq!(g.neighbours(work)[0], (front(g, work).0, *way), "{occ}");
            // The bank lies on the water where the settlement has any.
            let wet = g
                .keys
                .get("water")
                .filter(|_| *kind == PlaceKind::Pier)
                .map(|w| (*w, LinkKind::Water));
            assert_eq!(g.neighbours(work).get(1).copied(), wet, "{occ}");
        }
        assert_eq!(work_kind("lock_keeper"), PlaceKind::Pier);
        // `open_keys` names the open-air places and no other.
        let open: BTreeSet<String> = open_keys().collect();
        let g = site_graph(&e.st, site, true);
        for (key, id) in &g.keys {
            let stretch = key.starts_with("street.");
            assert_eq!(open.contains(key) || stretch, !g.indoors(*id), "{key}");
        }
        // With water every bank is five metres from it, and nobody else is.
        let w = g.keys["water"];
        let banks: BTreeSet<PlaceId> = g
            .graph
            .places
            .iter()
            .filter(|p| p.kind == PlaceKind::Pier)
            .map(|p| p.id)
            .collect();
        assert!(banks.len() >= 2);
        let beside: BTreeSet<PlaceId> = g
            .graph
            .links
            .iter()
            .filter(|l| l.b == w && l.length_m == Some(PIER_WATER_M))
            .map(|l| {
                assert_eq!(l.kind, LinkKind::Water);
                l.a
            })
            .collect();
        assert_eq!(beside, banks);
    }

    #[test]
    fn water_adds_a_water_place() {
        let st = state(3);
        let g = site_graph(&st, genesis::BARE_SITE, true);
        let w = g.keys["water"];
        assert!(g
            .place(w)
            .is_some_and(|p| p.medium == PlaceMedium::Water && p.kind == PlaceKind::Water));
        // The bare plain shows no water: it is as far as a settlement with water can have it, and not at the door.
        let (_, way, m) = front(&g, w);
        assert_eq!((way, m), (LinkKind::Water, WATER_WITHIN_M));
        assert!(!g.indoors(w));
        // A site without people still has its public places.
        let other = SiteId {
            cell: we_core::id::CellId(77),
            nth: 0,
        };
        let empty = site_graph(&st, other, false);
        assert_eq!(
            empty.keys.keys().collect::<Vec<_>>(),
            ["field", "guard", "market", "street"]
        );
        assert_eq!(empty.graph.places.len(), 4);
        assert!(empty.graph.doors.is_empty());
        // From the street one runs to the market, the nearest open ground; the field is the second way, opposite to it.
        let (market, field) = (empty.keys["market"], empty.keys["field"]);
        assert_eq!(empty.way_off(empty.street), Some(market));
        assert_eq!(empty.way_off(field), Some(empty.street));
        let exits = empty.exits_from(empty.street, 30.0);
        assert_eq!(
            exits,
            [Exit {
                id: ExitId(2),
                x: 0.0,
                y: 15.0,
                to_place: Some(field),
                open: true,
                kind: LinkKind::Road
            }]
        );
        assert!(empty.exits_from(field, 30.0).is_empty());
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
            // It lies beyond the end of a street, and the way to it is the one its dead and its dung are brought.
            assert_eq!(g.neighbours(f).len(), 1);
            let (_, way, _) = front(&g, f);
            assert_eq!(way, LinkKind::Road);
            let all = we_space::route::route(&g.graph, g.street, f, &Default::default());
            let road_m = we_sim::homes::field_road_m(&st, genesis::BARE_SITE);
            assert_eq!(all.metres, Some(road_m));
            // It comes after the others, which keep their order; only the guard house and the streets stand behind it.
            let mut after = g.graph.places.iter().skip_while(|p| p.id != f).skip(1);
            assert_eq!(after.next().unwrap().key, we_sim::law::GUARD_KEY);
            assert!(after.all(|p| p.key.starts_with("street.")));
        }
    }

    /// The camp of the soldiers is the field of the settlement (`we_sim::polity`), in every graph.
    #[test]
    fn every_site_has_a_camp() {
        let st = state(3);
        for water in [false, true] {
            let g = site_graph(&st, genesis::BARE_SITE, water);
            let camp = we_sim::polity::muster_place(Some(&g.graph));
            assert!(camp.is_some());
            assert_eq!(camp, g.keys.get("field").copied());
        }
    }

    /// The law holds people under a roof of the settlement, at the place `we_sim::law` moves them to.
    #[test]
    fn every_site_has_a_guard_house() {
        let st = state(3);
        let g = site_graph(&st, genesis::BARE_SITE, false);
        let guard = we_sim::law::guard_place(st.seed, genesis::BARE_SITE);
        assert_eq!(g.keys.get(we_sim::law::GUARD_KEY), Some(&guard));
        assert!(g.indoors(guard));
        assert_eq!(g.neighbours(guard), [(front(&g, guard).0, LinkKind::Door)]);
        assert!(!open_keys().any(|k| k == we_sim::law::GUARD_KEY));
    }

    /// Two people on a square: 0.5214 of its side apart on average (the street is 30 m by 30 m).
    #[test]
    fn people_at_a_place_are_apart_by_its_size() {
        let g = site_graph(&state(3), genesis::BARE_SITE, false);
        assert!((g.apart_m(g.street).unwrap() - 15.642).abs() < 1e-9);
        assert_eq!(g.apart_m(PlaceId(1)), None);
        assert_eq!(mean_distance_m(0.0), 0.0);
    }

    /// Who lives next door is next door: a cry out of one house is heard in the next and not at the other end of the village,
    /// so is the light of its fire seen before the two, and the way there is as long as the ground between.
    #[test]
    fn the_house_next_door_is_near_and_the_end_of_the_village_far() {
        use we_contracts::scales::HearLevel;
        use we_sim::hearing::{ears, Sound};
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 12;
        let store = we_core::record::MemStore::new();
        let mut e =
            crate::Engine::genesis(WorldSeed(9), &spec, EngineConfig::bare(), store).unwrap();
        let site = e.info().home_site;
        let v = we_sim::homes::village_of(&e.st, site).expect("a plan");
        let gap = |a: &Lot, b: &Lot| a.door.0.abs_diff(b.door.0) + a.door.1.abs_diff(b.door.1);
        let next = |a: &Address| {
            let house = a.house + 2;
            v.lot(&Address { house, ..*a }).copied()
        };
        let (own, beside) = (v.ready().iter())
            .find_map(|a| Some((*v.lot(a)?, next(a)?)))
            .expect("two houses wall to wall");
        assert_eq!(gap(&own, &beside), 1);
        let off = |a: &Address| gap(&own, v.lot(a).expect("a lot"));
        let end = *v.ready().iter().max_by_key(|a| off(a)).unwrap();
        assert!(off(&end) >= 20, "{}", off(&end));
        // Three who live alone.
        let who: Vec<PersonId> = e.st.people.keys().collect();
        for (pid, a) in who.iter().zip([own.address, beside.address, end]) {
            let home = home_place_id(e.st.seed, site, &a.to_string());
            let p = e.st.people.get_mut(*pid).unwrap();
            (p.ext.address, p.ext.home) = (Some(a), Some(home));
        }
        e.refresh_places();
        let g = &e.graphs[&site];
        let home = [0, 1, 2].map(|i| g.home_of[&who[i]]);
        let far = |a: PlaceId, b: PlaceId| {
            let r = we_space::route::route(&g.graph, a, b, &Default::default());
            r.metres.expect("a way")
        };
        assert_eq!(far(home[0], home[1]), 3.0 * CELL_M);
        assert!(far(home[0], home[2]) >= 22.0 * CELL_M);
        let fronts = home.map(|h| front(g, h).0);
        for (h, f) in home.iter().zip(fronts) {
            let roads = e.or.roads.as_ref().expect("roads");
            assert_eq!(roads.nearest_outdoor(who[0], site, *h), Some(f));
        }
        let now = e.st.now;
        let site_now = e.st.sites.get_mut(site).expect("the site");
        let fire = we_hazards::local::BurningPlace {
            fuel: we_hazards::physics::sky::Fuel::Timber,
            moisture_pct: 5.0,
            day: site_now.clock(e.st.epoch).local(now).day.0,
            until: site_now.ledger_minute(e.st.epoch, now) + 60,
        };
        let lit = |e: &crate::Engine<we_core::record::MemStore>, at: PlaceId| {
            we_sim::sky::light_in(&e.st, &e.or, site, Some(at), now).expect("light")
        };
        let dark = fronts.map(|f| lit(&e, f));
        for (pid, h) in who.iter().zip(home) {
            e.st.whereabouts
                .relocate(ActorId::Person(*pid), h, None, now);
        }
        let cry = Sound {
            db_1m: 88.0,
            speech: true,
            absorption_db_m: 0.005,
        };
        let heard = ears(&e.st, &e.or, site, home[0], Some(who[0]), &cry, None, now);
        // The doors stand open: next door the words are made out, at the end only that somebody calls, if at all.
        let hears = |p: PersonId| heard.iter().find(|x| x.who == p);
        let near = hears(who[1]).expect("the neighbour hears");
        assert_eq!((near.dist_m, near.level), (3.0 * CELL_M, HearLevel::Words));
        assert!(hears(who[2]).is_none_or(|x| x.level < HearLevel::Words && x.db < near.db - 20.0));
        let s = e.st.sites.get_mut(site).expect("the site");
        s.hazards.burning.insert(home[0], fire);
        let more: Vec<f64> = (fronts.iter().zip(dark))
            .map(|(f, d)| lit(&e, *f) - d)
            .collect();
        assert!(more[0] > more[1] && more[1] > 100.0 * more[2], "{more:?}");
        assert!(more[2] > 0.0, "{more:?}");
    }

    /// The flats of one house are its rooms; the house next door is not. Both doors must stand open for the smoke.
    #[test]
    fn flats_of_one_building_are_siblings() {
        let mut st = state(12);
        let who: Vec<PersonId> = st.people.keys().take(3).collect();
        let at = |street: u32, house: u32, flat: u32| Address {
            street,
            house,
            flat: Some(flat),
        };
        for (pid, a) in who.iter().zip([at(1, 2, 1), at(1, 2, 2), at(1, 4, 1)]) {
            st.people.get_mut(*pid).unwrap().ext.address = Some(a);
        }
        let g = site_graph(&st, genesis::BARE_SITE, false);
        let [a, b, c] = [0, 1, 2].map(|i| g.home_of[&who[i]]);
        let all: Vec<_> = g
            .siblings_of(a, |_| true)
            .into_iter()
            .map(|s| (s.0, s.3))
            .collect();
        assert_eq!(all, [(b, true)]);
        assert!(!g.siblings_of(a, |p| p != b)[0].3);
        assert!(g.siblings_of(c, |_| true).is_empty());
        assert!(g.siblings_of(g.street, |_| true).is_empty());
    }

    /// Who travels leaves his house and his workplace standing, without him in them.
    #[test]
    fn the_home_of_who_is_away_stands() {
        let mut st = state(12);
        let site = genesis::BARE_SITE;
        let g = site_graph(&st, site, false);
        let (pid, work) = g.work_of.iter().map(|(p, w)| (*p, *w)).next().unwrap();
        let home = g.home_of[&pid];
        let p = st.people.get_mut(pid).unwrap();
        p.ext.left = Some(we_sim::state::LeftHome {
            site,
            since: LocalDay(0),
            address: p.ext.address.take(),
            home: p.ext.home.take(),
            displaced: None,
            job: p.econ.job.take(),
            lease: None,
        });
        p.core.site = SiteId {
            cell: we_core::id::CellId(77),
            nth: 0,
        };
        let away = site_graph(&st, site, false);
        assert!(!away.home_of.contains_key(&pid) && !away.work_of.contains_key(&pid));
        assert!(away.place(home).is_some() && away.place(work).is_some());
    }
}
