//! Homes and addresses (w1 3.18.1): drawn from seed + persons, stored only as the address mirrored on
//! the person, which stays his until it is lost. Fixes w1 7.17: relocation hosts are the person's own
//! household kin, collisions between unrelated persons are resolved, the parents' shared address
//! does not depend on processing order.
//!
//! \[NEW\] In the country an address is a lot on the plan of the village (`village_of`): it is drawn among the houses
//! that stand there, and when all are lived in the village builds on its yards along the streets (infill), the nearest to
//! the crossing first. The town has no plan yet: its flats are drawn by number.
pub mod walks;

use crate::det::{stream, D_HOME};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{Person, Relation, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_contracts::scales::PlaceKind;
use we_contracts::space::Address;
use we_core::id::{PersonId, PlaceId, SiteId, WorldSeed};
use we_core::rng::Stream;
use we_core::time::LocalDay;
use we_environ::consts::{CELL_M, GRID};
use we_environ::terrain::{read_ground, TerrainPoint};
use we_hazards::local::DISPLACE_LEVEL;
use we_mind::mind::occupations::{occupation, Workplace, OCCUPATIONS};
use we_space::graph::CellXy;
use we_space::plots::SettlementPlan;

/// Largest house number on a street of the town (w1 3.18.1 `HOUSE_MAX`).
pub const HOUSE_MAX: u64 = 120;
/// Largest flat number in a house (`FLAT_MAX`).
pub const FLAT_MAX: u64 = 80;
/// Streets of the town part used for hashing \[NEW\] \[unverified\].
pub const STREETS: u64 = 40;

/// The field of a settlement, m2 (one hectare) \[unverified\].
pub const FIELD_M2: f64 = 10_000.0;
/// From the middle of a village to the middle of its field where no plan of it is at hand, m: half the ground a village has,
/// then half the field.
pub const FIELD_ROAD_M: f64 = (GRID / 2) as f64 * CELL_M + 0.5 * (CELL_M + 100.0);

/// \[NEW\] From the last cell of a street over the edge of the built ground to the middle of a piece of land of this size, m.
pub fn into_the_country_m(m2: f64) -> f64 {
    0.5 * (CELL_M + m2.sqrt())
}

/// \[NEW\] The way from the crossing of a settlement to its field, m: so far its dead, its dung and its hay are carried.
pub fn field_road_m(st: &WorldState, site: SiteId) -> f64 {
    let out = st.villages.get(&site).and_then(|v| v.way_out());
    out.map_or(FIELD_ROAD_M, |(_, m)| m + into_the_country_m(FIELD_M2))
}

/// The plans of the villages by settlement.
type Plans = BTreeMap<SiteId, Arc<SettlementPlan>>;

/// The plans of the villages by settlement, and the roads people walk in them now (`walks`).
#[derive(Clone, Debug, Default)]
pub struct Villages {
    plans: Plans,
    walks: Arc<walks::Walks>,
}

impl std::ops::Deref for Villages {
    type Target = Plans;
    fn deref(&self) -> &Plans {
        &self.plans
    }
}

/// \[NEW\] The kind of the place an occupation is practised at, from its row in the occupation table
/// (`Workplace`): a field, the shore, the road and the wild lie in the open, everything else is a
/// building. An occupation without a row is taken to work in one, too.
pub fn work_kind(occ: &str) -> PlaceKind {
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

/// \[NEW\] The key of the workplace of an occupation.
pub fn work_key(occ: &str) -> String {
    format!("work.{occ}")
}

/// \[NEW\] The key of a stretch of street in the country, by its cell on the plan of the village. Where the village begins,
/// at the crossing, it is the one street every settlement has.
pub fn stretch_key((x, y): CellXy) -> String {
    format!("street.{x}.{y}")
}

/// \[NEW\] The cell of the village of `site` a stretch of its streets is; None = the place is none.
pub fn stretch_at(st: &WorldState, site: SiteId, place: PlaceId) -> Option<CellXy> {
    st.villages.get(&site)?.stretch(place)
}

/// \[NEW\] The village around the point of a settlement: as many people as one quarter counts (`village::QUARTER`), on the
/// ground of the planet there. The settlement counts thousands or millions; those who are followed live in this one village
/// of its country. None = the planet does not know its own ground there. Without a planet the ground is the bare plain the
/// whole world is.
fn village(
    seed: WorldSeed,
    s: &crate::state::SiteState,
    planet: Option<&we_planet::Planet>,
) -> Option<SettlementPlan> {
    // Biome and warmth are those of the bare plain; with a planet they are read from its own ground.
    let point = TerrainPoint {
        lat: s.lat,
        lon: s.lon,
        land: true,
        biome: we_planet::Biome::Grassland,
        t_mean_c: s.hazard_site.as_ref().map_or(0.0, |h| h.t_mean_c),
        local_people: we_society::village::QUARTER as i64,
    };
    let rng = Stream::root(seed);
    let ground = read_ground(&point, planet, rng, s.id);
    let mut works: Vec<String> = OCCUPATIONS
        .iter()
        .filter(|r| work_kind(r.id) == PlaceKind::Work)
        .map(|r| work_key(r.id))
        .collect();
    works.push(crate::law::GUARD_KEY.to_string());
    let works: Vec<&str> = works.iter().map(String::as_str).collect();
    (ground.real || planet.is_none()).then(|| {
        let plan = SettlementPlan::on(ground, &works, rng, s.id);
        // The planet is asked for the water only where the ground itself has none.
        let far = planet.filter(|_| plan.shore.is_none());
        let far = far.and_then(|p| crate::waterside::shore_near(p, s.lat, s.lon));
        let first = plan.crossing;
        plan.with_water_at(far).with_names(|c| {
            if Some(c) == first {
                crate::hazards::place_id(seed, s.id, "street")
            } else {
                crate::hazards::place_id(seed, s.id, &stretch_key(c))
            }
        })
    })
}

/// \[NEW\] Lays out the villages of the settlements that have none yet. To be called wherever settlements come into a
/// state: at the birth of a world and when a saved one is read, before anybody is given an address. A plan follows
/// from the seed and the planet alone, so a world read back has the same as one that was never closed.
pub fn lay_villages(st: &mut WorldState, planet: Option<&we_planet::Planet>) {
    let new: Plans = st
        .sites
        .iter()
        .filter(|(id, _)| !st.villages.contains_key(id))
        .filter_map(|(id, s)| Some((id, Arc::new(village(st.seed, s, planet)?))))
        .collect();
    if !new.is_empty() {
        Arc::make_mut(&mut st.villages).plans.extend(new);
    }
}

/// \[NEW\] The plan of the village of `site`. None = none was laid out, though the world has a planet: nobody can be given
/// an address there (`sim.homes.no_map`). A world without a planet is a bare plain, known from the seed alone, and its
/// village can be laid out at any time.
pub fn village_of(st: &WorldState, site: SiteId) -> Option<Arc<SettlementPlan>> {
    match st.villages.get(&site) {
        Some(v) => Some(Arc::clone(v)),
        None if st.planet.is_some() => None,
        None => village(st.seed, st.sites.get(site)?, None).map(Arc::new),
    }
}

fn villages_of(st: &WorldState) -> Plans {
    let ids = st.sites.keys();
    ids.filter_map(|id| Some((id, village_of(st, id)?)))
        .collect()
}

/// Kind of housing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HousingKind {
    OwnHouse,
    OwnFlat,
    RentedHouse,
    RentedFlat,
}

/// Why and when a person moved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    pub day: LocalDay,
    pub cause: String,
    pub from: Address,
}

/// Home of one person (w1 2 `HomeRec`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeRec {
    pub address: Address,
    pub housing: HousingKind,
    pub site: SiteId,
    pub with_head: bool,
    pub holders: Vec<PersonId>,
    pub moved: Option<Moved>,
}

/// One of these addresses, drawn; the first yard to be built on when no house stands there.
fn drawn(among: &[Address], v: &SettlementPlan, s: Stream) -> Option<Address> {
    let first = Address {
        street: 0,
        house: 0,
        flat: None,
    };
    let i = s.below("house", among.len() as u64) as usize;
    (among.get(i).copied()).or_else(|| v.free(&first, |_| false))
}

/// The address a person would have if nobody else lived at `site`: a flat of the town or a house of the village.
fn hashed(
    st: &WorldState,
    villages: &Plans,
    (pid, site): (PersonId, SiteId),
    urban: bool,
    salt: &str,
) -> Option<Address> {
    let s = stream(st.seed, D_HOME).sub(pid).sub(salt);
    if !urban {
        let v = villages.get(&site)?;
        return drawn(v.ready(), v, s);
    }
    Some(Address {
        street: s.below("street", STREETS) as u32,
        house: 1 + s.below("house", HOUSE_MAX) as u32,
        flat: Some(1 + s.below("flat", FLAT_MAX) as u32),
    })
}

/// The first address of the settlement not in `used`, starting at `a` itself: in the village as its plan has it
/// (`SettlementPlan::free`), in the town the next houses of its
/// street, then the following streets, then the next flat numbers. None when every address
/// is used: the caller leaves the person without one (`Plan::unhoused`), never at a used one.
fn bump(
    villages: &Plans,
    a: &Address,
    used: &BTreeSet<(SiteId, Address)>,
    site: SiteId,
) -> Option<Address> {
    let Some(first) = a.flat else {
        let v = villages.get(&site)?;
        return v.free(a, |a| used.contains(&(site, *a)));
    };
    // the `i`-th number after `n` in the ring 1..=max
    let ring = |n: u32, i: u64, max: u64| 1 + ((u64::from(n) + max - 1 + i) % max) as u32;
    for f in 0..FLAT_MAX {
        let flat = Some(ring(first, f, FLAT_MAX));
        for s in 0..STREETS {
            let street = ((u64::from(a.street) + s) % STREETS) as u32;
            for h in 0..HOUSE_MAX {
                let key = (
                    site,
                    Address {
                        street,
                        house: ring(a.house, h, HOUSE_MAX),
                        flat,
                    },
                );
                if !used.contains(&key) {
                    return Some(key.1);
                }
            }
        }
    }
    None
}

/// Does this relation live with the head (w1 3.18.1 "who lives with the head")? Partner, children and
/// grandchildren always; everybody else when it was set down that he lives in (`PersonCore::lives_in`).
pub fn lives_with_head(rel: Relation, lives_in: bool) -> bool {
    match rel {
        Relation::Husband
        | Relation::Wife
        | Relation::Spouse
        | Relation::Partner
        | Relation::Son
        | Relation::Daughter
        | Relation::Grandson
        | Relation::Granddaughter => true,
        _ => lives_in,
    }
}

/// Where the alive people live (see [`plan`]).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub homes: BTreeMap<PersonId, HomeRec>,
    /// Who has no home: their settlement has no free address left, or their heads name each other in a
    /// circle \[NEW\].
    pub unhoused: BTreeSet<PersonId>,
}

/// The home plan of every alive person who is in a settlement (w1 3.18.1): where each of them would live if
/// nobody had an address yet. Who is on the road has no row. Only [`assign`] and [`assign_new`] turn a row
/// into an address, and only for who needs one.
pub fn plan(st: &WorldState) -> Plan {
    plan_on(st, &villages_of(st))
}

fn plan_on(st: &WorldState, villages: &Plans) -> Plan {
    // The own address of a person who shares nobody's: the drawn one, or the next that is free.
    let own = |who: PersonId, site: SiteId, urban: bool, salt: &str, used: &BTreeSet<_>| {
        let first = hashed(st, villages, (who, site), urban, salt)?;
        bump(villages, &first, used, site)
    };
    let lost = lost_addresses(st);
    let mut out: BTreeMap<PersonId, HomeRec> = BTreeMap::new();
    let mut unhoused: BTreeSet<PersonId> = BTreeSet::new();
    // Nobody moves into the home of who is only away.
    let mut used: BTreeSet<(SiteId, Address)> = left_addresses(st).collect();
    let here = |p: &Person| p.core.alive && !p.on_road();
    let housing = |urban: bool, rented: bool| match (urban, rented) {
        (true, true) => HousingKind::RentedFlat,
        (true, false) => HousingKind::OwnFlat,
        (false, true) => HousingKind::RentedHouse,
        (false, false) => HousingKind::OwnHouse,
    };
    // The home a household keeps while its head is away from it: the members are placed by it.
    let mut away: BTreeMap<PersonId, HomeRec> = BTreeMap::new();
    for (pid, p) in st.people.living().filter(|(_, p)| p.core.alive) {
        let Some(l) = p.ext.left.as_ref() else {
            continue;
        };
        let address = l
            .address
            .filter(|a| !lost.contains(&(l.site, *a)))
            .or_else(|| own(pid, l.site, p.core.in_town, "own", &used));
        if let Some(address) = address {
            used.insert((l.site, address));
            let rented = l.lease.as_ref().is_some_and(|h| h.rent.0 > 0);
            away.insert(
                pid,
                HomeRec {
                    address,
                    housing: housing(p.core.in_town, rented),
                    site: l.site,
                    with_head: false,
                    holders: vec![pid],
                    moved: None,
                },
            );
        }
    }
    // Pass 1: heads and loners (everyone who is not placed relative to a head), in id order. A head who
    // is only away still is one.
    for (pid, p) in st.people.iter() {
        if !here(p) {
            continue;
        }
        let head = p.core.head.filter(|h| {
            *h != pid
                && st.people.get(*h).is_some_and(|x| {
                    x.core.alive && (x.is_at(p.core.site) || x.home_site() == p.core.site)
                })
        });
        if head.is_some() {
            continue;
        }
        let urban = p.core.in_town;
        let Some(a) = own(pid, p.core.site, urban, "own", &used) else {
            unhoused.insert(pid);
            continue;
        };
        used.insert((p.core.site, a));
        let rented = p.econ.home.as_ref().is_some_and(|h| h.rent.0 > 0);
        out.insert(
            pid,
            HomeRec {
                address: a,
                housing: housing(urban, rented),
                site: p.core.site,
                with_head: false,
                holders: vec![pid],
                moved: None,
            },
        );
    }
    // Pass 2: members of a household, repeated until it places nobody: the head of a member can himself be a
    // member with a higher id.
    let mut parents_home: BTreeMap<PersonId, Option<Address>> = BTreeMap::new();
    // The neighbours of a head in the village are one household on the next free lot.
    let mut next_door: BTreeMap<PersonId, Option<Address>> = BTreeMap::new();
    let mut members: Vec<PersonId> = st
        .people
        .iter()
        .filter(|(id, p)| here(p) && !out.contains_key(id) && !unhoused.contains(id))
        .map(|(id, _)| id)
        .collect();
    loop {
        let before = members.len();
        members.retain(|pid| {
            let pid = *pid;
            let Some(p) = st.people.get(pid) else {
                return false;
            };
            let Some(head) = p.core.head else { return true };
            if unhoused.contains(&head) {
                // no address was free for the head, so none is for the members either
                unhoused.insert(pid);
                return false;
            }
            let row = |m: &BTreeMap<PersonId, HomeRec>| {
                m.get(&head).filter(|r| r.site == p.core.site).cloned()
            };
            let Some(hrec) = row(&out).or_else(|| row(&away)) else {
                return true;
            };
            let rel = p.core.relation.unwrap_or(Relation::Acquaintance);
            let urban = hrec.address.flat.is_some();
            let rented = p.econ.home.as_ref().is_some_and(|h| h.rent.0 > 0);
            let rec = if lives_with_head(rel, p.core.lives_in) {
                HomeRec {
                    address: hrec.address,
                    housing: hrec.housing,
                    site: hrec.site,
                    with_head: true,
                    holders: vec![pid, head],
                    moved: None,
                }
            } else if rel == Relation::Neighbor {
                let a = match hrec.address.flat {
                    Some(hf) => {
                        let mut f =
                            1 + stream(st.seed, D_HOME).sub(pid).below("flat", FLAT_MAX) as u32;
                        if f == hf {
                            f = 1 + (u64::from(f) % FLAT_MAX) as u32;
                        }
                        Some(Address {
                            flat: Some(f),
                            ..hrec.address
                        })
                    }
                    None => *next_door
                        .entry(head)
                        .or_insert_with(|| bump(villages, &hrec.address, &used, hrec.site)),
                };
                let Some(a) = a else {
                    unhoused.insert(pid);
                    return false;
                };
                used.insert((hrec.site, a));
                HomeRec {
                    address: a,
                    housing: housing(urban, rented),
                    site: hrec.site,
                    with_head: false,
                    holders: vec![pid],
                    moved: None,
                }
            } else if matches!(rel, Relation::Mother | Relation::Father) {
                // Both parents share one address keyed by the head, whoever is processed first.
                let Some(a) = *parents_home
                    .entry(head)
                    .or_insert_with(|| own(head, hrec.site, urban, "parents", &used))
                else {
                    unhoused.insert(pid);
                    return false;
                };
                used.insert((hrec.site, a));
                HomeRec {
                    address: a,
                    housing: housing(urban, rented),
                    site: hrec.site,
                    with_head: false,
                    holders: vec![pid],
                    moved: None,
                }
            } else {
                let urban = p.core.in_town;
                let Some(a) = own(pid, hrec.site, urban, "own", &used) else {
                    unhoused.insert(pid);
                    return false;
                };
                used.insert((hrec.site, a));
                HomeRec {
                    address: a,
                    housing: housing(urban, rented),
                    site: hrec.site,
                    with_head: false,
                    holders: vec![pid],
                    moved: None,
                }
            };
            out.insert(pid, rec);
            false
        });
        if members.len() == before {
            break;
        }
    }
    // Heads that name each other in a circle give nobody a home.
    unhoused.extend(members);
    // Key holders: everyone at an address holds its keys; a landlord holds the head's keys.
    let mut by_addr: BTreeMap<(SiteId, Address), Vec<PersonId>> = BTreeMap::new();
    for (pid, r) in &out {
        by_addr.entry((r.site, r.address)).or_default().push(*pid);
    }
    for (pid, p) in st.people.iter() {
        if p.core.relation == Some(Relation::Landlord) {
            if let Some(h) = p
                .core
                .head
                .and_then(|h| out.get(&h))
                .map(|r| (r.site, r.address))
            {
                if p.is_at(h.0) {
                    by_addr.entry(h).or_default().push(pid);
                }
            }
        }
    }
    for r in out.values_mut() {
        if let Some(v) = by_addr.get(&(r.site, r.address)) {
            let mut h = v.clone();
            h.sort();
            h.dedup();
            r.holders = h;
        }
    }
    // Relocation of the displaced (w1 3.18.1): move in with own household kin whose home is not lost, else rent.
    // Who has a home that is not lost was rehoused before and is not drawn again.
    let stays = |p: &Person| p.ext.address.filter(|a| !lost.contains(&(p.core.site, *a)));
    // Heads come before the members who live with them: the head decides where the household goes, not
    // whoever has the lowest id (a newborn that inherited the record of the loss, `vital::births`).
    let mut displaced: Vec<(bool, PersonId)> = st
        .people
        .iter()
        .filter(|(_, p)| here(p) && p.ext.displaced.is_some())
        .map(|(id, _)| (out.get(&id).is_some_and(|r| r.with_head), id))
        .collect();
    displaced.sort_unstable();
    // Until its turn comes, a displaced person's record above is the home it had before any loss, not
    // where it lives now: it hosts nobody.
    let mut waiting: BTreeSet<PersonId> = displaced.iter().map(|(_, id)| *id).collect();
    let handled = waiting.clone();
    // A dwelling to rent is one where nobody lives.
    let mut taken: BTreeSet<(SiteId, Address)> = lost.clone();
    taken.extend(left_addresses(st));
    taken.extend(
        st.people
            .iter()
            .filter(|(_, p)| here(p))
            .filter_map(|(_, p)| p.ext.address.map(|a| (p.core.site, a))),
    );
    for (_, pid) in displaced {
        let Some(p) = st.people.get(pid) else {
            continue;
        };
        let Some(d) = p.ext.displaced.clone() else {
            continue;
        };
        let moved = Some(Moved {
            day: d.day,
            cause: d.cause.clone(),
            from: d.from,
        });
        let kept = stays(p);
        let host = if kept.is_some() {
            None
        } else {
            host_home(st, &out, &lost, &waiting, pid)
        };
        let rec = match (kept, host) {
            (Some(address), _) => Some(HomeRec {
                address,
                housing: housing(address.flat.is_some(), true),
                site: p.core.site,
                with_head: false,
                holders: vec![pid],
                moved,
            }),
            (None, Some(r)) => Some(HomeRec {
                with_head: false,
                moved,
                ..joined(r, pid)
            }),
            (None, None) => {
                let urban = d.from.flat.is_some();
                let s = stream(st.seed, D_HOME).sub(pid).sub("moved").sub(d.day);
                let a = if urban {
                    Some(Address {
                        street: d.from.street,
                        house: 1 + s.below("house", HOUSE_MAX) as u32,
                        flat: Some(1 + s.below("flat", FLAT_MAX) as u32),
                    })
                } else {
                    villages.get(&p.core.site).and_then(|v| {
                        let street = v.ready_on(d.from.street);
                        drawn(if street.is_empty() { v.ready() } else { street }, v, s)
                    })
                };
                let a = a.and_then(|a| bump(villages, &a, &taken, p.core.site));
                a.map(|a| HomeRec {
                    address: a,
                    housing: housing(urban, true),
                    site: p.core.site,
                    with_head: false,
                    holders: vec![pid],
                    moved,
                })
            }
        };
        taken.extend(rec.iter().map(|r| (r.site, r.address)));
        settle(&mut out, &mut unhoused, pid, rec);
        waiting.remove(&pid);
    }
    // Who lost no home themselves can still be planned at a lost address: a child born after the loss,
    // a newcomer hashed onto a ruin. They live where the head they live with does now, else with the
    // household as above, else at the next address nobody is planned at. So does who lives with a head
    // that was rehoused above. Heads come before the members who live with them.
    let follows = |pid: &PersonId, r: &HomeRec| {
        r.with_head
            && st
                .people
                .get(*pid)
                .and_then(|p| p.core.head)
                .is_some_and(|h| handled.contains(&h))
    };
    let mut astray: Vec<(bool, PersonId)> = out
        .iter()
        .filter(|(pid, r)| lost.contains(&(r.site, r.address)) || follows(pid, r))
        .map(|(pid, r)| (r.with_head, *pid))
        .collect();
    astray.retain(|(_, pid)| !handled.contains(pid));
    astray.sort_unstable();
    taken.extend(out.values().map(|r| (r.site, r.address)));
    for (with_head, pid) in astray {
        let Some(old) = out.get(&pid).cloned() else {
            continue;
        };
        let head = st
            .people
            .get(pid)
            .and_then(|p| p.core.head)
            .filter(|_| with_head)
            .and_then(|h| out.get(&h))
            .filter(|r| !lost.contains(&(r.site, r.address)))
            .cloned();
        let rec = match head.or_else(|| host_home(st, &out, &lost, &waiting, pid)) {
            Some(r) => Some(HomeRec {
                with_head,
                moved: None,
                ..joined(r, pid)
            }),
            None => bump(villages, &old.address, &taken, old.site).map(|address| HomeRec {
                address,
                holders: vec![pid],
                ..old
            }),
        };
        taken.extend(rec.iter().map(|r| (r.site, r.address)));
        settle(&mut out, &mut unhoused, pid, rec);
    }
    Plan {
        homes: out,
        unhoused,
    }
}

/// Replaces the planned home of `pid`; None leaves the person without a home.
fn settle(
    homes: &mut BTreeMap<PersonId, HomeRec>,
    unhoused: &mut BTreeSet<PersonId>,
    pid: PersonId,
    rec: Option<HomeRec>,
) {
    match rec {
        Some(r) => {
            homes.insert(pid, r);
            unhoused.remove(&pid);
        }
        None => {
            homes.remove(&pid);
            unhoused.insert(pid);
        }
    }
}

/// The home of the first member of a person's household (its head and whoever is placed by that head)
/// at the person's site whose planned address is not lost. Who is `waiting` to be rehoused hosts nobody.
fn host_home(
    st: &WorldState,
    out: &BTreeMap<PersonId, HomeRec>,
    lost: &BTreeSet<(SiteId, Address)>,
    waiting: &BTreeSet<PersonId>,
    pid: PersonId,
) -> Option<HomeRec> {
    let p = st.people.get(pid)?;
    let fam = p.core.head.unwrap_or(pid);
    st.people
        .living()
        .filter(|(id, x)| {
            !waiting.contains(id)
                && x.core.alive
                && x.is_at(p.core.site)
                && (x.core.head == Some(fam) || *id == fam)
        })
        .filter_map(|(id, _)| out.get(&id))
        .find(|r| !lost.contains(&(r.site, r.address)))
        .cloned()
}

/// The home record `r` of a host with `pid` among the holders of its keys.
fn joined(mut r: HomeRec, pid: PersonId) -> HomeRec {
    r.holders.push(pid);
    r.holders.sort();
    r.holders.dedup();
    r
}

/// Addresses nobody can move to: the home a displaced person lost, while he still has it, and every address
/// whose damage row (`wide.damage`) has it uninhabitable (`DISPLACE_LEVEL`). Once he has moved on, only the row of the
/// ruin blocks the address, so a repaired house returns to use. The record names no site: it is always one of
/// the person's present site, because who travels away has it in `ext.left` meanwhile (`daily::road::set_out`), while the
/// rows of the old site keep the ruin there.
fn lost_addresses(st: &WorldState) -> BTreeSet<(SiteId, Address)> {
    let last = st.people.iter().filter_map(|(_, p)| {
        p.ext
            .displaced
            .as_ref()
            .filter(|d| p.ext.address == Some(d.from))
            .map(|d| (p.core.site, d.from))
    });
    let ruins = st.sites.iter().flat_map(|(site, s)| {
        s.wide
            .damage
            .iter()
            .filter(|(_, d)| d.level >= DISPLACE_LEVEL)
            .filter_map(move |(a, _)| Address::parse(a).map(|a| (site, a)))
    });
    last.chain(ruins).collect()
}

/// \[NEW\] The homes of those who are away from the settlement they belong to: not free, though nobody may be in them.
fn left_addresses(st: &WorldState) -> impl Iterator<Item = (SiteId, Address)> + '_ {
    st.people
        .living()
        .filter(|(_, p)| p.core.alive)
        .filter_map(|(_, p)| {
            p.ext
                .left
                .as_ref()
                .and_then(|l| l.address.map(|a| (l.site, a)))
        })
}

/// Addresses for the living who have none or whose address is lost. Everybody else keeps his: a move without a
/// loss is an act of the person, never of this function. Afterwards every address has one lease. Who finds no
/// free address has none; returns the gaps not reported before (`no_address`).
pub fn assign(st: &mut WorldState) -> Vec<SimEvent> {
    let lost = lost_addresses(st);
    let movers: BTreeSet<PersonId> = st
        .people
        .living()
        .filter(|(_, p)| {
            p.core.alive
                && !p.on_road()
                && p.ext
                    .address
                    .is_none_or(|a| lost.contains(&(p.core.site, a)))
        })
        .map(|(id, _)| id)
        .collect();
    let out = assign_new(st, &movers);
    one_lease(st, None);
    out
}

/// Leaves `who` without an address: the streets of their settlement have no free one left. That is the
/// gap `sim.homes.no_address`, once per site; `sim.homes.no_map` where the village has no plan to live on.
fn no_address(st: &mut WorldState, villages: &Plans, who: &BTreeSet<PersonId>) -> Vec<SimEvent> {
    let mut sites: BTreeSet<(SiteId, &str)> = BTreeSet::new();
    for pid in who {
        if let Some(x) = st.people.get_mut(*pid) {
            x.ext.address = None;
            let known = x.core.in_town || villages.contains_key(&x.core.site);
            let code = ["sim.homes.no_map", "sim.homes.no_address"][usize::from(known)];
            sites.insert((x.core.site, code));
        }
    }
    sites
        .into_iter()
        .filter_map(|(site, code)| st.gap(code, format!("{site:?}")))
        .collect()
}

/// The address `who` has at `site`, also while he is away from it. None = no home there, a lost one, or one he is only
/// about to get (`waiting`).
fn stored(
    st: &WorldState,
    who: PersonId,
    site: SiteId,
    lost: &BTreeSet<(SiteId, Address)>,
    waiting: &BTreeSet<PersonId>,
) -> Option<Address> {
    let p = st.people.get(who).filter(|p| p.core.alive)?;
    let a = match p.ext.left.as_ref().filter(|l| l.site == site) {
        Some(l) => l.address,
        None if p.is_at(site) && !waiting.contains(&who) => p.ext.address,
        None => None,
    };
    a.filter(|a| !lost.contains(&(site, *a)))
}

/// Addresses for newly materialised persons (w1 8.5 lazy residents) and for the movers of [`assign`] \[NEW\]:
/// everybody else keeps the address already stored, and those addresses are taken, as are the lost ones and
/// those of who is only away. Heads come first. Who lives with a head gets the address the head has now, who lost
/// his home the one his household has; else a new person gets its planned address, moved off a taken one, and the
/// members of one planned home stay together. Adding people never moves anybody who already lives somewhere. A new
/// person who finds no free address has none; returns the gaps not reported before (`no_address`).
pub fn assign_new(st: &mut WorldState, new: &BTreeSet<PersonId>) -> Vec<SimEvent> {
    if new.is_empty() {
        return Vec::new();
    }
    let villages = villages_of(st);
    let Plan { homes, unhoused } = plan_on(st, &villages);
    let lost = lost_addresses(st);
    let mut unhoused: BTreeSet<PersonId> = unhoused.intersection(new).copied().collect();
    let mut used: BTreeSet<(SiteId, Address)> = st
        .people
        .iter()
        .filter(|(id, _)| !new.contains(id))
        .filter_map(|(_, p)| p.ext.address.map(|a| (p.core.site, a)))
        .collect();
    used.extend(left_addresses(st));
    used.extend(lost.iter().copied());
    let mut rows: Vec<(bool, PersonId, HomeRec)> = homes
        .into_iter()
        .filter(|(pid, _)| new.contains(pid))
        .map(|(pid, r)| (r.with_head, pid, r))
        .collect();
    let mut waiting: BTreeSet<PersonId> = rows.iter().map(|(_, pid, _)| *pid).collect();
    // A head comes before his members, also when he is himself the member of another newcomer: how many newcomers stand
    // above him. Circles of heads are in `unhoused` already; the bound is only a guard.
    let depth = |pid: PersonId| {
        let head = |of: PersonId| {
            let h = st.people.get(of).and_then(|p| p.core.head);
            h.filter(|h| *h != of && waiting.contains(h))
        };
        std::iter::successors(head(pid), |h| head(*h))
            .take(waiting.len())
            .count()
    };
    rows.sort_by_cached_key(|(with_head, pid, _)| (*with_head, depth(*pid), *pid));
    let mut moved: BTreeMap<(SiteId, Address), Option<Address>> = BTreeMap::new();
    for (_, pid, rec) in rows {
        let head = st.people.get(pid).and_then(|p| p.core.head);
        let of_head = head.and_then(|h| stored(st, h, rec.site, &lost, &waiting));
        let kin = if rec.with_head {
            of_head
        } else if rec.moved.is_some() {
            let fam = head.unwrap_or(pid);
            of_head.or_else(|| {
                st.people
                    .iter()
                    .filter(|(id, p)| *id != pid && (*id == fam || p.core.head == Some(fam)))
                    .find_map(|(id, _)| stored(st, id, rec.site, &lost, &waiting))
            })
        } else {
            None
        };
        let key = (rec.site, rec.address);
        let a = match kin.or_else(|| moved.get(&key).copied().flatten()) {
            Some(a) => Some(a),
            None if moved.contains_key(&key) => None,
            None => {
                let a = bump(&villages, &rec.address, &used, rec.site);
                used.extend(a.map(|a| (rec.site, a)));
                a
            }
        };
        moved.entry(key).or_insert(a);
        waiting.remove(&pid);
        if a.is_none() {
            unhoused.insert(pid);
        } else if let Some(x) = st.people.get_mut(pid) {
            // written at once: the next one of the household finds it
            x.ext.address = a;
        }
    }
    let out = no_address(st, &villages, &unhoused);
    one_lease(st, Some(new));
    out
}

/// \[NEW\] One lease per address: whoever is the head of another resident there keeps it, else the eldest with a
/// `Home` (equal birth: the lowest id). The others live by it and owe nothing of their own. `only`: the addresses where one of
/// these lives; None = every address.
fn one_lease(st: &mut WorldState, only: Option<&BTreeSet<PersonId>>) {
    let mut by_addr: BTreeMap<(SiteId, Address), Vec<PersonId>> = BTreeMap::new();
    for (pid, p) in st
        .people
        .living()
        .filter(|(_, p)| p.core.alive && !p.on_road())
    {
        if let Some(a) = p.ext.address {
            by_addr.entry((p.core.site, a)).or_default().push(pid);
        }
    }
    for group in by_addr
        .into_values()
        .filter(|g| g.len() > 1 && only.is_none_or(|o| g.iter().any(|p| o.contains(p))))
    {
        let leads = |who: PersonId| {
            group
                .iter()
                .any(|p| *p != who && st.people.get(*p).is_some_and(|x| x.core.head == Some(who)))
        };
        let keeper = group
            .iter()
            .filter_map(|id| {
                st.people
                    .get(*id)
                    .filter(|p| p.econ.home.is_some())
                    .map(|p| (*id, p.core.born))
            })
            .min_by_key(|(id, born)| (!leads(*id), *born, *id));
        let Some((keeper, _)) = keeper else { continue };
        for pid in group.into_iter().filter(|p| *p != keeper) {
            if let Some(p) = st.people.get_mut(pid) {
                p.econ.home = None;
            }
        }
    }
}

/// \[NEW\] The leases of who moved after a loss. The old rent ends with the old home, and so do its unpaid months.
/// Who joins a household pays none; at a new address one of the movers of working age takes the lease, the head
/// first. Nobody modelled owns the new dwelling: its rent goes into the till of the settlement.
pub(crate) fn relet(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    moved: &BTreeSet<PersonId>,
    day: LocalDay,
) -> Vec<SimEvent> {
    let Some((median, tech)) = st.sites.get(site).map(|s| (s.ref_income, s.tech)) else {
        return Vec::new();
    };
    let mut by_addr: BTreeMap<Address, Vec<PersonId>> = BTreeMap::new();
    for pid in moved {
        let Some(p) = st.people.get_mut(*pid) else {
            continue;
        };
        p.econ.home = None;
        if let Some(a) = p.ext.address.filter(|_| p.is_at(site)) {
            by_addr.entry(a).or_default().push(*pid);
        }
    }
    let work_age = crate::life::work_age_y(tech);
    let mut out = Vec::new();
    for (a, movers) in by_addr {
        // taken in by kin
        if residents_of(st, site, &a)
            .iter()
            .any(|p| !moved.contains(p))
        {
            continue;
        }
        let holder = movers
            .iter()
            .copied()
            .filter(|id| {
                st.people
                    .get(*id)
                    .is_some_and(|p| crate::life::human_age(or, &p.core, st.moment()) >= work_age)
            })
            .min_by_key(|id| {
                (
                    st.people
                        .get(*id)
                        .and_then(|p| p.core.head)
                        .is_some_and(|h| h != *id && movers.contains(&h)),
                    *id,
                )
            });
        let Some(holder) = holder else { continue };
        let place = crate::hazards::home_place_id(st.seed, site, &a.to_string());
        let till = crate::prices::till(st, site);
        match we_mind::person::work::new_lease(median, Some(place), day, till) {
            Ok(h) => {
                if let Some(p) = st.people.get_mut(holder) {
                    p.econ.home = Some(h);
                }
            }
            Err(e) => out.extend(st.gap("sim.homes.lease", format!("{holder:?}:{e}"))),
        }
    }
    out
}

/// Same address = one household. Who is away from it is not among them.
pub fn residents_of(st: &WorldState, site: SiteId, address: &Address) -> Vec<PersonId> {
    st.people
        .living()
        .filter(|(_, p)| p.core.alive && p.is_at(site) && p.ext.address.as_ref() == Some(address))
        .map(|(id, _)| id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assign_new_never_moves_anybody_who_already_has_an_address() {
        let or = crate::tests::oracles(false);
        let (mut st, ids) = crate::tests::world(5, &or);
        let site = crate::tests::site_a();
        // A new household: a head and a partner who lives with the head.
        let mut init = crate::state::PersonInit::new("new.head", site);
        init.relation = Some(Relation::Head);
        init.age = Some(40.0);
        let (head, _) = st.add_person(&or, init).expect("head");
        let mut init = crate::state::PersonInit::new("new.partner", site);
        init.relation = Some(Relation::Wife);
        init.head = Some(head);
        init.age = Some(38.0);
        let (partner, _) = st.add_person(&or, init).expect("partner");
        // An old resident already lives exactly where the plan would put the new household.
        let planned = plan(&st).homes.get(&head).expect("planned").address;
        let old = ids[2];
        st.people.get_mut(old).expect("old").ext.address = Some(planned);
        let before: Vec<(PersonId, Option<Address>)> = ids
            .iter()
            .map(|id| (*id, st.people.get(*id).expect("p").ext.address))
            .collect();
        let new: BTreeSet<PersonId> = [head, partner].into_iter().collect();
        assign_new(&mut st, &new);
        for (id, a) in &before {
            assert_eq!(
                &st.people.get(*id).expect("p").ext.address,
                a,
                "{id:?} moved"
            );
        }
        let got = st
            .people
            .get(head)
            .expect("head")
            .ext
            .address
            .expect("address");
        assert_ne!(got, planned, "the new head is moved off the taken address");
        assert_eq!(
            st.people
                .get(partner)
                .expect("partner")
                .ext
                .address
                .as_ref(),
            Some(&got),
            "the household stays together"
        );
        // The full recompute moves nobody who has a home either.
        assign(&mut st);
        assert_eq!(
            st.people.get(old).expect("old").ext.address.as_ref(),
            Some(&planned)
        );
    }

    /// A head and a partner who lives with the head, both at one address, in the world of `seed`.
    fn couple(seed: u64) -> (WorldState, [PersonId; 2]) {
        let or = crate::tests::oracles(false);
        let (mut st, _) = crate::tests::world(seed, &or);
        let site = crate::tests::site_a();
        let mut init = crate::state::PersonInit::new("couple.head", site);
        init.relation = Some(Relation::Head);
        init.age = Some(40.0);
        let (head, _) = st.add_person(&or, init).expect("head");
        let mut init = crate::state::PersonInit::new("couple.partner", site);
        init.relation = Some(Relation::Wife);
        init.head = Some(head);
        init.age = Some(38.0);
        let (partner, _) = st.add_person(&or, init).expect("partner");
        assign(&mut st);
        (st, [head, partner])
    }

    fn address(st: &WorldState, pid: PersonId) -> Address {
        st.people.get(pid).expect("p").ext.address.expect("address")
    }

    /// The start of local day `day` at site A: the instant the losses of the tests are dated with.
    fn start_of(st: &WorldState, day: i64) -> we_core::time::Instant {
        st.sites
            .get(crate::tests::site_a())
            .expect("site")
            .clock(st.epoch)
            .day_start(LocalDay(day))
    }

    /// `who` lose the home they live in on local day `day`.
    fn lose_home(st: &mut WorldState, who: &[PersonId], day: i64) {
        let at = start_of(st, day);
        for pid in who {
            let from = address(st, *pid);
            st.people.get_mut(*pid).expect("p").ext.displaced = Some(crate::wide::Displaced {
                day: LocalDay(day),
                cause: "quake".to_string(),
                from,
                home: None,
                at,
            });
        }
        assign(st);
    }

    fn damage(st: &mut WorldState, a: &Address, level: u8) {
        let row = crate::wide::Damage {
            level,
            day: LocalDay(3),
            cause: "quake".to_string(),
            at: start_of(st, 3),
        };
        st.sites
            .get_mut(crate::tests::site_a())
            .expect("site")
            .wide
            .damage
            .insert(a.to_string(), row);
    }

    /// Review pass 2: the base plan of a relative still to be rehoused names the home before the first
    /// loss; it used to be taken for a standing home, so a second loss led back into the first ruin.
    #[test]
    fn a_household_that_loses_its_second_home_does_not_return_to_the_first() {
        for seed in 1..20 {
            let (mut st, both) = couple(seed);
            let mut homes = vec![address(&st, both[0])];
            assert_eq!(address(&st, both[1]), homes[0], "seed {seed}: one home");
            let first = both[0];
            for day in [3, 9] {
                let ruin = address(&st, first);
                lose_home(&mut st, &both, day);
                // nobody took them in: the head rents, the partner joins
                assert_eq!(
                    plan(&st).homes[&first].holders,
                    vec![first],
                    "seed {seed} day {day}"
                );
                damage(&mut st, &ruin, 4);
                assign(&mut st);
                let next = address(&st, both[0]);
                assert_eq!(
                    address(&st, both[1]),
                    next,
                    "seed {seed} day {day}: the household stays together"
                );
                assert!(
                    !homes.contains(&next),
                    "seed {seed} day {day}: back in {next} of {homes:?}"
                );
                homes.push(next);
            }
        }
    }

    /// Review pass 2: an address with an uninhabitable damage row is neither rented nor a host's home,
    /// also when it is nobody's latest loss; a lighter damage leaves it a home.
    #[test]
    fn nobody_is_rehoused_at_a_ruined_address() {
        // rented: both lost the home, and the dwelling they would rent is an older ruin
        let (mut st, both) = couple(5);
        lose_home(&mut st, &both, 3);
        let rented = address(&st, both[0]);
        damage(&mut st, &rented, DISPLACE_LEVEL - 1);
        assign(&mut st);
        assert_eq!(address(&st, both[0]), rented);
        damage(&mut st, &rented, DISPLACE_LEVEL);
        assign(&mut st);
        assert_ne!(address(&st, both[0]), rented);
        assert_eq!(address(&st, both[0]), address(&st, both[1]));
        // hosted: the head lost another home, the partner is registered at the first one
        let (mut st, [head, partner]) = couple(5);
        let first = address(&st, partner);
        st.people.get_mut(head).expect("head").ext.address = Some(Address {
            house: 1 + first.house % HOUSE_MAX as u32,
            ..first
        });
        lose_home(&mut st, &[head], 3);
        assert_eq!(address(&st, head), first, "the partner's home stands");
        damage(&mut st, &first, DISPLACE_LEVEL);
        assign(&mut st);
        assert_ne!(address(&st, head), first);
    }

    /// Review pass 2: who lost no home themselves gets no lost address either: a child born after the loss
    /// lives where its head lives now, a newcomer hashed onto a ruin moves on past it.
    #[test]
    fn nobody_new_lives_at_a_lost_address() {
        let or = crate::tests::oracles(false);
        let site = crate::tests::site_a();
        let (mut st, [head, partner]) = couple(5);
        let ruin = address(&st, head);
        lose_home(&mut st, &[head, partner], 3);
        let mut init = crate::state::PersonInit::new("couple.child", site);
        init.relation = Some(Relation::Son);
        init.head = Some(head);
        init.age = Some(0.0);
        let (child, _) = st.add_person(&or, init).expect("child");
        assign(&mut st);
        assert_ne!(address(&st, head), ruin);
        assert_eq!(
            address(&st, child),
            address(&st, head),
            "the child lives with its parents"
        );
        // a newcomer whose planned address is a ruin is planned at the next one
        let (mut st, [head, _]) = couple(5);
        let mut init = crate::state::PersonInit::new("newcomer", site);
        init.age = Some(30.0);
        let (who, _) = st.add_person(&or, init).expect("newcomer");
        let next = |a: &Address| Address {
            house: 1 + a.house % HOUSE_MAX as u32,
            ..*a
        };
        let first = plan(&st).homes[&who].address;
        damage(&mut st, &first, DISPLACE_LEVEL);
        let second = plan(&st).homes[&who].address;
        assert_ne!(second, first);
        // somebody lives there already, and the house behind it is a ruin too
        st.people.get_mut(head).expect("head").ext.address = Some(second);
        damage(&mut st, &next(&second), DISPLACE_LEVEL);
        assign_new(&mut st, &BTreeSet::from([who]));
        let got = address(&st, who);
        assert!(
            got != first && got != second && got != next(&second),
            "{got} with ruins at {first} and {}",
            next(&second)
        );
    }

    fn village_a(st: &WorldState) -> Arc<SettlementPlan> {
        village_of(st, crate::tests::site_a()).expect("the village of site A")
    }

    /// The street after `street` on which a house stands, all around.
    fn next_street(st: &WorldState, street: u32) -> u32 {
        let v = village_a(st);
        let after = v.ready().iter().find(|a| a.street > street);
        after.unwrap_or(&v.ready()[0]).street
    }

    /// Every house of `street` at site A is a ruin.
    fn ruin_street(st: &mut WorldState, street: u32) {
        for house in 1..=HOUSE_MAX as u32 {
            damage(
                st,
                &Address {
                    street,
                    house,
                    flat: None,
                },
                DISPLACE_LEVEL,
            );
        }
    }

    /// Review pass 3: the search for a free address stopped after one street and gave the ruin back.
    #[test]
    fn a_street_of_ruins_sends_people_to_the_next_street() {
        let or = crate::tests::oracles(false);
        // displaced: the dwelling to rent is on the street of the lost home
        let (mut st, both) = couple(5);
        let street = address(&st, both[0]).street;
        ruin_street(&mut st, street);
        lose_home(&mut st, &both, 3);
        let got = address(&st, both[0]);
        assert!(
            !lost_addresses(&st).contains(&(crate::tests::site_a(), got)),
            "{got} is a ruin"
        );
        assert_eq!(got.street, next_street(&st, street));
        assert_eq!(address(&st, both[1]), got, "the household stays together");
        // a newcomer hashed onto a street of ruins
        let (mut st, _) = couple(5);
        let mut init = crate::state::PersonInit::new("newcomer", crate::tests::site_a());
        init.age = Some(30.0);
        let (who, _) = st.add_person(&or, init).expect("newcomer");
        let street = plan(&st).homes[&who].address.street;
        ruin_street(&mut st, street);
        assert_eq!(assign_new(&mut st, &BTreeSet::from([who])), vec![]);
        assert_eq!(address(&st, who).street, next_street(&st, street));
    }

    /// Review pass 3: with no free address in the whole settlement people have none, and that is a gap.
    #[test]
    fn a_settlement_without_a_free_address_leaves_people_unhoused_with_a_gap() {
        let or = crate::tests::oracles(false);
        let site = crate::tests::site_a();
        let (mut st, both) = couple(5);
        let mut init = crate::state::PersonInit::new("newcomer", site);
        init.age = Some(30.0);
        let (who, _) = st.add_person(&or, init).expect("newcomer");
        for street in 0..STREETS as u32 {
            ruin_street(&mut st, street);
        }
        let gap = vec![SimEvent::Gap {
            code: format!("sim.homes.no_address:{site:?}"),
        }];
        // only the newcomer is looked at: the others keep the address they have
        let mut only_new = st.clone();
        assert_eq!(assign_new(&mut only_new, &BTreeSet::from([who])), gap);
        assert_eq!(only_new.people.get(who).expect("p").ext.address, None);
        assert_eq!(address(&only_new, both[0]), address(&st, both[0]));
        // everybody of the site, displaced or not; the other site is not touched
        let from = address(&st, both[0]);
        let at = start_of(&st, 3);
        for pid in both {
            st.people.get_mut(pid).expect("p").ext.displaced = Some(crate::wide::Displaced {
                day: LocalDay(3),
                cause: "quake".to_string(),
                from,
                home: None,
                at,
            });
        }
        assert_eq!(assign(&mut st), gap);
        for (pid, p) in st.people.iter() {
            assert_eq!(p.ext.address.is_none(), p.core.site == site, "{pid:?}");
        }
        assert_eq!(assign(&mut st), vec![], "reported once");
        // one house stands again: they live there
        let free = village_a(&st).ready()[9];
        st.sites
            .get_mut(site)
            .expect("site")
            .wide
            .damage
            .remove(&free.to_string());
        assign(&mut st);
        assert_eq!(address(&st, both[0]), free);
        assert_eq!(address(&st, both[1]), free);
    }

    /// Review pass 4: the record of a home lost at site A travelled along with the person, so the same
    /// street, house and flat at site B counted as lost and the people living there were moved out.
    #[test]
    fn a_home_lost_at_one_site_is_not_lost_at_the_site_the_person_travels_to() {
        let (site_a, site_b) = (crate::tests::site_a(), crate::tests::site_b());
        let or = crate::tests::oracles(false);
        let (mut st, ids) = crate::tests::world(9, &or);
        // a way of some days that he can pay for
        let b = st.sites.get_mut(site_b).expect("site b");
        (b.lat, b.lon) = (45.0, 11.0);
        let me = ids[2];
        st.people.get_mut(me).expect("me").econ.wallet.cash = we_core::units::Money(100_000);
        let there: Vec<(PersonId, Address)> = st
            .people
            .iter()
            .filter(|(_, p)| p.core.site == site_b)
            .map(|(id, p)| (id, p.ext.address.expect("address")))
            .collect();
        let ruin = there.first().expect("a resident of site B").1;
        // the home lost at site A has the same address as a standing home at site B
        let x = st.people.get_mut(me).expect("me");
        x.ext.address = Some(ruin);
        x.ext.home = Some(we_core::id::PlaceId(900));
        lose_home(&mut st, &[me], 3);
        damage(&mut st, &ruin, DISPLACE_LEVEL);
        st.set_control(
            me,
            crate::state::ControlKind::External(we_contracts::keys::ControllerId(7)),
        )
        .expect("control");
        let trip = crate::tests::with_args(
            crate::tests::req(me, "travel"),
            serde_json::json!({"cell": 2, "nth": 0}),
        );
        let (out, _) =
            crate::action::run(&mut st, &or, &mut crate::action::NoExecutor, &trip, None);
        assert!(out.done, "{:?}", out.verdict);
        // On the road the record of the loss is with what he left behind; he comes to site B without it.
        let p = st.people.get(me).expect("me");
        assert_eq!(
            (p.on_road(), &p.ext.displaced, p.ext.home),
            (true, &None, None),
            "the lost home stays behind"
        );
        assert_eq!(
            p.ext
                .left
                .as_ref()
                .and_then(|l| l.displaced.as_ref())
                .map(|d| d.from),
            Some(ruin)
        );
        let arrive = p.ext.journey.as_ref().expect("a journey").arrive;
        crate::daily::road::settle(&mut st, &or, arrive);
        let p = st.people.get(me).expect("me");
        assert_eq!((p.core.site, &p.ext.displaced), (site_b, &None));
        assert_eq!(
            p.ext
                .left
                .as_ref()
                .and_then(|l| l.displaced.as_ref())
                .map(|d| d.from),
            Some(ruin),
            "it waits for him at site A"
        );
        let lost = lost_addresses(&st);
        assert!(
            lost.contains(&(site_a, ruin)),
            "the ruin at site A is still one"
        );
        assert!(
            !lost.contains(&(site_b, ruin)),
            "nobody lost a home at site B"
        );
        assign(&mut st);
        for (pid, a) in &there {
            assert_eq!(
                &address(&st, *pid),
                a,
                "{pid:?} was moved out of a standing home"
            );
        }
        assert!(
            there.iter().all(|(_, a)| *a != address(&st, me)),
            "the traveller gets an address of its own"
        );
    }

    /// \[NEW\] `n` families of the country, each a head and a partner, put down in the order `turn` gives them.
    fn families(n: usize, turn: impl Fn(usize) -> usize) -> (WorldState, Vec<PersonId>) {
        let or = crate::tests::oracles(false);
        let (mut st, _) = crate::tests::world(5, &or);
        let mut heads = vec![None; n];
        for i in (0..n).map(turn) {
            let mut init =
                crate::state::PersonInit::new(format!("family.{i}"), crate::tests::site_a());
            init.age = Some(40.0);
            init.in_town = Some(false);
            let mut with = crate::state::PersonInit {
                natural: format!("family.{i}.partner"),
                relation: Some(Relation::Wife),
                ..init.clone()
            };
            let (head, _) = st.add_person(&or, init).expect("head");
            with.head = Some(head);
            st.add_person(&or, with).expect("partner");
            heads[i] = Some(head);
        }
        (st, heads.into_iter().flatten().collect())
    }

    /// \[NEW\] Where a family lives does not hang on the order in which the families were put down, no two live on one lot, and
    /// every lot is land with a door to a street. Who comes later moves nobody, also when all houses are lived in and the
    /// yards are built on.
    #[test]
    fn a_family_has_its_lot_whoever_was_there_first() {
        let n = 60;
        let (mut st, heads) = families(n, |i| i);
        let (mut other, same) = families(n, |i| (i * 7 + 3) % n);
        assert_eq!(heads, same);
        assign(&mut st);
        assign(&mut other);
        let v = village_a(&st);
        let mut lots = BTreeSet::new();
        for h in &heads {
            let a = address(&st, *h);
            assert_eq!(a, address(&other, *h));
            assert!(lots.insert(v.lot(&a).expect("a lot of the plan").cell));
        }
        let before: Vec<_> = (st.people.iter().map(|(id, p)| (id, p.ext.address))).collect();
        let or = crate::tests::oracles(false);
        for i in 0..v.ready().len() {
            let mut init =
                crate::state::PersonInit::new(format!("later.{i}"), crate::tests::site_a());
            init.age = Some(30.0);
            init.in_town = Some(false);
            let (who, _) = st.add_person(&or, init).expect("later");
            assert_eq!(assign_new(&mut st, &BTreeSet::from([who])), vec![]);
            let lot = v.lot(&address(&st, who)).expect("a lot of the plan");
            assert!(lots.insert(lot.cell), "two on one lot");
        }
        for (id, a) in before {
            assert_eq!(st.people.get(id).expect("p").ext.address, a, "{id:?} moved");
        }
    }

    /// \[NEW\] A world with a planet whose village was not laid out gives nobody a home there and says so: neither a number
    /// nor a lot is made up. When it is laid out, they get their lots.
    #[test]
    fn without_a_plan_of_its_village_a_planet_gives_no_address() {
        let (mut st, heads) = families(3, |i| i);
        st.planet = Some(we_contracts::world::PlanetRef {
            seed: st.seed,
            path: [0; 5],
            planet_id: we_core::id::PlanetId(1),
        });
        let gap = SimEvent::Gap {
            code: format!("sim.homes.no_map:{:?}", crate::tests::site_a()),
        };
        assert!(assign(&mut st).contains(&gap));
        for h in &heads {
            assert_eq!(st.people.get(*h).expect("head").ext.address, None);
        }
        lay_villages(&mut st, None);
        assert_eq!(assign(&mut st), vec![]);
        for h in &heads {
            assert!(village_a(&st).lot(&address(&st, *h)).is_some());
        }
    }

    #[test]
    fn the_search_for_a_free_flat_goes_through_houses_streets_and_flats() {
        let site = crate::tests::site_b();
        let a = Address {
            street: STREETS as u32 - 1,
            house: HOUSE_MAX as u32,
            flat: Some(FLAT_MAX as u32),
        };
        let mut used: BTreeSet<(SiteId, Address)> = BTreeSet::new();
        // The town needs no plan of the village.
        let bump = |a: &Address, used: &_, site| bump(&Plans::new(), a, used, site);
        assert_eq!(bump(&a, &used, site), Some(a));
        used.insert((site, a));
        assert_eq!(bump(&a, &used, site), Some(Address { house: 1, ..a }));
        used.extend((1..=HOUSE_MAX as u32).map(|house| (site, Address { house, ..a })));
        assert_eq!(bump(&a, &used, site), Some(Address { street: 0, ..a }));
        used.extend((0..STREETS as u32).flat_map(|street| {
            (1..=HOUSE_MAX as u32).map(move |house| {
                (
                    site,
                    Address {
                        street,
                        house,
                        flat: Some(FLAT_MAX as u32),
                    },
                )
            })
        }));
        assert_eq!(bump(&a, &used, site), Some(Address { flat: Some(1), ..a }));
    }

    /// The addresses of seed 11: a saved world and a new one of the same seed have the same homes. The flats were computed
    /// outside this crate from the key encoding and the draws frozen in we-core `tests/vectors.rs`; the houses are lots of
    /// the bare plain of this seed.
    #[test]
    fn the_addresses_drawn_for_a_seed_are_frozen() {
        let or = crate::tests::oracles(false);
        let (mut st, ids) = crate::tests::world(11, &or);
        // A neighbour in a town draws a flat in the house of the head.
        let mut init = crate::state::PersonInit::new("b.near", crate::tests::site_b());
        init.relation = Some(Relation::Neighbor);
        init.head = Some(ids[5]);
        init.age = Some(35.0);
        let (near, _) = st.add_person(&or, init).expect("near");
        let lost = Address {
            street: 34,
            house: 34,
            flat: Some(25),
        };
        let want = [
            (
                ids[0],
                Address {
                    street: 0,
                    house: 33,
                    flat: None,
                },
            ),
            // The parents of the head, then his neighbours in the next house, across the street.
            (
                ids[1],
                Address {
                    street: 6,
                    house: 34,
                    flat: None,
                },
            ),
            (
                ids[2],
                Address {
                    street: 0,
                    house: 34,
                    flat: None,
                },
            ),
            (
                ids[3],
                Address {
                    street: 0,
                    house: 34,
                    flat: None,
                },
            ),
            (
                ids[4],
                Address {
                    street: 0,
                    house: 34,
                    flat: None,
                },
            ),
            (
                ids[5],
                Address {
                    street: 11,
                    house: 69,
                    flat: Some(76),
                },
            ),
            (ids[6], lost),
            (
                ids[7],
                Address {
                    street: 1,
                    house: 86,
                    flat: Some(48),
                },
            ),
            (
                near,
                Address {
                    street: 11,
                    house: 69,
                    flat: Some(33),
                },
            ),
        ];
        let homes = plan(&st).homes;
        assert_eq!(homes.len(), want.len());
        let got = want.map(|(pid, _)| (pid, homes.get(&pid).expect("planned").address));
        assert_eq!(got, want);
        // Who lost a home and has no kin rents another one in the same street.
        st.people.get_mut(ids[6]).expect("b1").ext.displaced = Some(crate::wide::Displaced {
            day: LocalDay(7),
            cause: "house_fire".to_string(),
            from: lost,
            home: None,
            at: we_core::time::Instant::at_minute(10_080),
        });
        assert_eq!(
            plan(&st).homes.get(&ids[6]).expect("moved").address,
            Address {
                street: 34,
                house: 76,
                flat: Some(51)
            }
        );
    }

    /// The address and the lost home of a person as worlds save them: plain JSON has the fields in this order, a snapshot (canonical JSON) sorts them.
    #[test]
    fn a_saved_address_reads_and_writes_back_byte_for_byte() {
        use crate::state::PlanExt;
        let flat = Address {
            street: 3,
            house: 17,
            flat: Some(80),
        };
        let plain = |e: &PlanExt| serde_json::to_string(e).expect("json");
        let canon = |e: &PlanExt| we_core::canon::to_canon_string(e).expect("canonical json");
        let check = |write: &dyn Fn(&PlanExt) -> String, saved: &str, lost: &str, want: Address| {
            let text = write(&PlanExt::default())
                .replace(r#""address":null"#, &format!(r#""address":{saved}"#))
                .replace(r#""displaced":null"#, &format!(r#""displaced":{lost}"#));
            let read: PlanExt = serde_json::from_str(&text).expect("a saved person");
            assert_eq!(read.address, Some(want), "{text}");
            assert_eq!(
                read.displaced.as_ref().map(|d| d.from),
                Some(want),
                "{text}"
            );
            assert_eq!(write(&read), text);
        };
        check(
            &plain,
            r#"{"street":3,"house":17,"flat":80}"#,
            r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":80},"home":null,"at":{"minute":10080}}"#,
            flat,
        );
        check(
            &plain,
            r#"{"street":3,"house":17,"flat":null}"#,
            r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":null},"home":null,"at":{"minute":10080}}"#,
            flat.building(),
        );
        check(
            &canon,
            r#"{"flat":80,"house":17,"street":3}"#,
            r#"{"at":{"minute":10080},"cause":"house_fire","day":7,"from":{"flat":80,"house":17,"street":3},"home":null}"#,
            flat,
        );
        check(
            &canon,
            r#"{"flat":null,"house":17,"street":3}"#,
            r#"{"at":{"minute":10080},"cause":"house_fire","day":7,"from":{"flat":null,"house":17,"street":3},"home":null}"#,
            flat.building(),
        );
    }

    #[test]
    fn who_lives_with_head() {
        assert!(lives_with_head(Relation::Son, false));
        assert!(lives_with_head(Relation::Granddaughter, false));
        assert!(lives_with_head(Relation::Mother, true));
        assert!(!lives_with_head(Relation::Mother, false));
        assert!(!lives_with_head(Relation::Neighbor, false));
        assert!(lives_with_head(Relation::Brother, true));
    }

    fn rented(rent: i64) -> we_mind::person::money::Home {
        we_mind::person::money::Home {
            place: None,
            housing: we_mind::person::money::Housing::Rented,
            rent: we_core::units::Money(rent),
            paid_to: LocalDay(0),
            landlord: we_contracts::effect::Party::World,
        }
    }

    fn rent(st: &WorldState, pid: PersonId) -> Option<i64> {
        st.people
            .get(pid)
            .expect("p")
            .econ
            .home
            .as_ref()
            .map(|h| h.rent.0)
    }

    /// Everybody brings a lease of his own; a home pays one, that of its head.
    #[test]
    fn a_home_pays_one_rent() {
        let or = crate::tests::oracles(false);
        let (mut st, [head, wife]) = couple(5);
        let mut init = crate::state::PersonInit::new("couple.son", crate::tests::site_a());
        init.relation = Some(Relation::Son);
        init.head = Some(head);
        init.age = Some(20.0);
        let (son, _) = st.add_person(&or, init).expect("son");
        for (pid, r) in [(head, 400), (wife, 300), (son, 200)] {
            st.people.get_mut(pid).expect("p").econ.home = Some(rented(r));
        }
        assign(&mut st);
        assert_eq!(address(&st, son), address(&st, head));
        assert_eq!(
            [head, wife, son].map(|p| rent(&st, p)),
            [Some(400), None, None]
        );
        // a home without a lease of its head: the eldest who has one keeps it, and a second run changes nothing
        st.people.get_mut(head).expect("head").econ.home = None;
        for (pid, r) in [(wife, 300), (son, 200)] {
            st.people.get_mut(pid).expect("p").econ.home = Some(rented(r));
        }
        for _ in 0..2 {
            assign(&mut st);
            assert_eq!(
                [head, wife, son].map(|p| rent(&st, p)),
                [None, Some(300), None]
            );
        }
    }

    /// The rent follows the move: at the new address the head takes a lease of today, the partner owes nothing.
    #[test]
    fn a_household_that_rents_anew_has_one_new_lease() {
        let or = crate::tests::oracles(false);
        let site = crate::tests::site_a();
        let (mut st, both) = couple(5);
        for pid in both {
            st.people.get_mut(pid).expect("p").econ.home = Some(rented(500));
        }
        lose_home(&mut st, &both, 3);
        let median = st.sites.get(site).expect("site").ref_income;
        assert_eq!(
            relet(&mut st, &or, site, &both.into_iter().collect(), LocalDay(3)),
            vec![]
        );
        let place =
            crate::hazards::home_place_id(st.seed, site, &address(&st, both[0]).to_string());
        let till = crate::prices::till(&st, site);
        let want = we_mind::person::work::new_lease(median, Some(place), LocalDay(3), till)
            .expect("lease");
        assert_eq!(
            st.people.get(both[0]).expect("head").econ.home.as_ref(),
            Some(&want)
        );
        assert_eq!(rent(&st, both[1]), None);
        // taken in by kin who lost nothing: no lease of their own
        let (mut st, [head, partner]) = couple(5);
        let first = address(&st, partner);
        st.people.get_mut(partner).expect("partner").econ.home = Some(rented(300));
        st.people.get_mut(head).expect("head").ext.address = Some(Address {
            house: 1 + first.house % HOUSE_MAX as u32,
            ..first
        });
        lose_home(&mut st, &[head], 3);
        assert_eq!(address(&st, head), first);
        relet(&mut st, &or, site, &BTreeSet::from([head]), LocalDay(3));
        assert_eq!(rent(&st, head), None);
    }

    /// A repaired house is a home again: the loss alone does not keep its address closed.
    #[test]
    fn a_lost_address_is_free_again_when_its_ruin_is_gone() {
        let (mut st, both) = couple(5);
        let ruin = address(&st, both[0]);
        let key = (crate::tests::site_a(), ruin);
        damage(&mut st, &ruin, 4);
        lose_home(&mut st, &both, 3);
        assert!(lost_addresses(&st).contains(&key));
        st.sites.get_mut(key.0).expect("site").wide.damage.clear();
        assert!(!lost_addresses(&st).contains(&key));
        // nobody goes back by himself
        let now = address(&st, both[0]);
        assign(&mut st);
        assert_eq!((address(&st, both[0]), address(&st, both[1])), (now, now));
    }

    /// Whoever is only away keeps his home: no newcomer gets it, and a child born meanwhile lives in it.
    #[test]
    fn the_home_of_who_is_away_is_not_free() {
        let or = crate::tests::oracles(false);
        let site = crate::tests::site_a();
        let (mut st, [head, partner]) = couple(5);
        let home = address(&st, head);
        let x = st.people.get_mut(head).expect("head");
        x.core.site = crate::tests::site_b();
        x.ext.address = None;
        x.ext.left = Some(crate::state::LeftHome {
            site,
            since: LocalDay(3),
            address: Some(home),
            home: None,
            displaced: None,
            job: None,
            lease: None,
        });
        assert!(left_addresses(&st).any(|a| a == (site, home)));
        let next = bump(
            &villages_of(&st),
            &home,
            &left_addresses(&st).collect(),
            site,
        );
        assert!(next.is_some_and(|a| a != home), "{next:?} after {home}");
        let mut init = crate::state::PersonInit::new("couple.child", site);
        init.relation = Some(Relation::Son);
        init.head = Some(head);
        init.age = Some(0.0);
        let (child, _) = st.add_person(&or, init).expect("child");
        assign(&mut st);
        assert_eq!((address(&st, partner), address(&st, child)), (home, home));
        assert_ne!(
            (
                st.people.get(head).expect("head").core.site,
                address(&st, head)
            ),
            (site, home)
        );
    }

    /// A member whose head is himself a member with a higher id is placed too; heads in a circle are nobody's.
    #[test]
    fn the_order_of_the_ids_leaves_no_member_without_a_home() {
        let or = crate::tests::oracles(false);
        let site = crate::tests::site_a();
        let (mut st, [head, partner]) = couple(5);
        let mut more = Vec::new();
        for i in 0..6 {
            let mut init = crate::state::PersonInit::new(format!("chain.{i}"), site);
            init.relation = Some(Relation::Son);
            init.age = Some(20.0);
            more.push(st.add_person(&or, init).expect("member").0);
        }
        more.sort_unstable();
        // each has the next higher id as his head, the last one the couple's head
        for (i, pid) in more.iter().enumerate() {
            st.people.get_mut(*pid).expect("p").core.head =
                Some(more.get(i + 1).copied().unwrap_or(head));
        }
        assert_eq!(assign(&mut st), vec![]);
        for pid in &more {
            assert_eq!(address(&st, *pid), address(&st, partner), "{pid:?}");
        }
        st.people.get_mut(more[5]).expect("p").core.head = Some(more[0]);
        let p = plan(&st);
        assert_eq!(p.unhoused, more.into_iter().collect());
    }
}
