//! Homes and addresses (w1 3.18.1): recomputed from seed + persons, never stored except the
//! address mirrored on the person. Fixes w1 7.17: relocation hosts are the person's own
//! household kin, collisions between unrelated persons are resolved, the parents' shared address
//! does not depend on processing order.
use crate::det::{stream, D_HOME};
use crate::events::SimEvent;
use crate::state::{Relation, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::space::Address;
use we_core::id::{PersonId, SiteId};
use we_core::time::LocalDay;
use we_hazards::local::DISPLACE_LEVEL;

/// Largest house number on a street (w1 3.18.1 `HOUSE_MAX`).
pub const HOUSE_MAX: u64 = 120;
/// Largest flat number in a house (`FLAT_MAX`).
pub const FLAT_MAX: u64 = 80;
/// Streets per settlement used for hashing \[NEW\] \[unverified\].
pub const STREETS: u64 = 40;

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

fn hashed(st: &WorldState, pid: PersonId, urban: bool, salt: &str) -> Address {
    let s = stream(st.seed, D_HOME).sub(pid).sub(salt);
    Address { street: s.below("street", STREETS) as u32, house: 1 + s.below("house", HOUSE_MAX) as u32, flat: if urban { Some(1 + s.below("flat", FLAT_MAX) as u32) } else { None } }
}

/// The first address of the settlement not in `used`, starting at `a` itself: the next houses of its
/// street, then the following streets, then (for a flat) the next flat numbers. None when every address
/// is used: the caller leaves the person without one (`Plan::unhoused`), never at a used one.
fn bump(a: &Address, used: &BTreeSet<(SiteId, Address)>, site: SiteId) -> Option<Address> {
    // the `i`-th number after `n` in the ring 1..=max
    let ring = |n: u32, i: u64, max: u64| 1 + ((u64::from(n) + max - 1 + i) % max) as u32;
    for f in 0..a.flat.map_or(1, |_| FLAT_MAX) {
        let flat = a.flat.map(|n| ring(n, f, FLAT_MAX));
        for s in 0..STREETS {
            let street = ((u64::from(a.street) + s) % STREETS) as u32;
            for h in 0..HOUSE_MAX {
                let key = (site, Address { street, house: ring(a.house, h, HOUSE_MAX), flat });
                if !used.contains(&key) {
                    return Some(key.1);
                }
            }
        }
    }
    None
}

/// Does this relation live with the head (w1 3.18.1 "who lives with the head")? Partner and
/// children always; parents while the head is younger than 25 years \[NEW rule replacing the housing string\].
pub fn lives_with_head(rel: Relation, head_age: f64) -> bool {
    match rel {
        Relation::Husband | Relation::Wife | Relation::Spouse | Relation::Partner | Relation::Son | Relation::Daughter => true,
        Relation::Mother | Relation::Father => head_age < 25.0,
        _ => false,
    }
}

/// Where the alive people live (see [`plan`]).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub homes: BTreeMap<PersonId, HomeRec>,
    /// Who has no home because their settlement has no free address left \[NEW\].
    pub unhoused: BTreeSet<PersonId>,
}

/// The home plan of every alive person (w1 3.18.1).
pub fn plan(st: &WorldState) -> Plan {
    let mut out: BTreeMap<PersonId, HomeRec> = BTreeMap::new();
    let mut unhoused: BTreeSet<PersonId> = BTreeSet::new();
    let mut used: BTreeSet<(SiteId, Address)> = BTreeSet::new();
    let at = st.now;
    let housing = |urban: bool, rented: bool| match (urban, rented) {
        (true, true) => HousingKind::RentedFlat,
        (true, false) => HousingKind::OwnFlat,
        (false, true) => HousingKind::RentedHouse,
        (false, false) => HousingKind::OwnHouse,
    };
    // Pass 1: heads and loners (everyone who is not placed relative to a head), in id order.
    for (pid, p) in st.people.iter() {
        if !p.core.alive {
            continue;
        }
        let head = p.core.head.filter(|h| *h != pid && st.people.get(*h).is_some_and(|x| x.core.alive && x.core.site == p.core.site));
        if head.is_some() {
            continue;
        }
        let urban = st.sites.get(p.core.site).is_some_and(|s| s.urban);
        let Some(a) = bump(&hashed(st, pid, urban, "own"), &used, p.core.site) else {
            unhoused.insert(pid);
            continue;
        };
        used.insert((p.core.site, a));
        let rented = p.econ.home.as_ref().is_some_and(|h| h.rent.0 > 0);
        out.insert(pid, HomeRec { address: a, housing: housing(urban, rented), site: p.core.site, with_head: false, holders: vec![pid], moved: None });
    }
    // Pass 2: members of a household.
    let mut parents_home: BTreeMap<PersonId, Option<Address>> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        if !p.core.alive || out.contains_key(&pid) || unhoused.contains(&pid) {
            continue;
        }
        let Some(head) = p.core.head else { continue };
        if unhoused.contains(&head) {
            // no address was free for the head, so none is for the members either
            unhoused.insert(pid);
            continue;
        }
        let Some(hrec) = out.get(&head).cloned() else { continue };
        let head_age = st.people.get(head).map(|h| h.core.age_years(at)).unwrap_or(30.0);
        let rel = p.core.relation.unwrap_or(Relation::Acquaintance);
        let urban = hrec.address.flat.is_some();
        let rented = p.econ.home.as_ref().is_some_and(|h| h.rent.0 > 0);
        let rec = if lives_with_head(rel, head_age) {
            HomeRec { address: hrec.address, housing: hrec.housing, site: hrec.site, with_head: true, holders: vec![pid, head], moved: None }
        } else if rel == Relation::Neighbor {
            let a = match hrec.address.flat {
                Some(hf) => {
                    let mut f = 1 + stream(st.seed, D_HOME).sub(pid).below("flat", FLAT_MAX) as u32;
                    if f == hf {
                        f = 1 + (u64::from(f) % FLAT_MAX) as u32;
                    }
                    Address { flat: Some(f), ..hrec.address }
                }
                None => Address { house: 1 + (u64::from(hrec.address.house) % HOUSE_MAX) as u32, ..hrec.address },
            };
            used.insert((hrec.site, a));
            HomeRec { address: a, housing: housing(urban, rented), site: hrec.site, with_head: false, holders: vec![pid], moved: None }
        } else if matches!(rel, Relation::Mother | Relation::Father) {
            // Both parents share one address keyed by the head, whoever is processed first.
            let Some(a) = *parents_home.entry(head).or_insert_with(|| bump(&hashed(st, head, urban, "parents"), &used, hrec.site)) else {
                unhoused.insert(pid);
                continue;
            };
            used.insert((hrec.site, a));
            HomeRec { address: a, housing: housing(urban, rented), site: hrec.site, with_head: false, holders: vec![pid], moved: None }
        } else {
            let Some(a) = bump(&hashed(st, pid, urban, "own"), &used, hrec.site) else {
                unhoused.insert(pid);
                continue;
            };
            used.insert((hrec.site, a));
            HomeRec { address: a, housing: housing(urban, rented), site: hrec.site, with_head: false, holders: vec![pid], moved: None }
        };
        out.insert(pid, rec);
    }
    // Key holders: everyone at an address holds its keys; a landlord holds the head's keys.
    let mut by_addr: BTreeMap<(SiteId, Address), Vec<PersonId>> = BTreeMap::new();
    for (pid, r) in &out {
        by_addr.entry((r.site, r.address)).or_default().push(*pid);
    }
    for (pid, p) in st.people.iter() {
        if p.core.relation == Some(Relation::Landlord) {
            if let Some(h) = p.core.head.and_then(|h| out.get(&h)).map(|r| (r.site, r.address)) {
                if p.core.site == h.0 {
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
    let lost = lost_addresses(st);
    // Heads come before the members who live with them: the head decides where the household goes, not
    // whoever has the lowest id (a newborn that inherited the record of the loss, `vital::births`).
    let mut displaced: Vec<(bool, PersonId)> = st.people.iter().filter(|(_, p)| p.core.alive && p.ext.displaced.is_some()).map(|(id, _)| (out.get(&id).is_some_and(|r| r.with_head), id)).collect();
    displaced.sort_unstable();
    // Until its turn comes, a displaced person's record above is the home it had before any loss, not
    // where it lives now: it hosts nobody.
    let mut waiting: BTreeSet<PersonId> = displaced.iter().map(|(_, id)| *id).collect();
    for (_, pid) in displaced {
        let Some(p) = st.people.get(pid) else { continue };
        let Some(d) = p.ext.displaced.clone() else { continue };
        let rec = match host_home(st, &out, &lost, &waiting, pid) {
            Some(r) => Some(HomeRec { with_head: false, moved: Some(Moved { day: d.day, cause: d.cause.clone(), from: d.from }), ..joined(r, pid) }),
            None => {
                let urban = d.from.flat.is_some();
                let s = stream(st.seed, D_HOME).sub(pid).sub("moved").sub(d.day);
                let a = Address { street: d.from.street, house: 1 + s.below("house", HOUSE_MAX) as u32, flat: if urban { Some(1 + s.below("flat", FLAT_MAX) as u32) } else { None } };
                bump(&a, &lost, p.core.site).map(|a| HomeRec {
                    address: a,
                    housing: housing(urban, true),
                    site: p.core.site,
                    with_head: false,
                    holders: vec![pid],
                    moved: Some(Moved { day: d.day, cause: d.cause.clone(), from: d.from }),
                })
            }
        };
        settle(&mut out, &mut unhoused, pid, rec);
        waiting.remove(&pid);
    }
    // Who lost no home themselves can still be planned at a lost address: a child born after the loss,
    // a newcomer hashed onto a ruin. They live where the head they live with does now, else with the
    // household as above, else at the next address nobody is planned at. Heads come before the members
    // who live with them.
    let mut astray: Vec<(bool, PersonId)> = out.iter().filter(|(_, r)| lost.contains(&(r.site, r.address))).map(|(pid, r)| (r.with_head, *pid)).collect();
    astray.retain(|(_, pid)| st.people.get(*pid).is_some_and(|p| p.ext.displaced.is_none()));
    astray.sort_unstable();
    let mut taken: BTreeSet<(SiteId, Address)> = lost.clone();
    taken.extend(out.values().map(|r| (r.site, r.address)));
    for (with_head, pid) in astray {
        let Some(old) = out.get(&pid).cloned() else { continue };
        let head = st.people.get(pid).and_then(|p| p.core.head).filter(|_| with_head).and_then(|h| out.get(&h)).filter(|r| !lost.contains(&(r.site, r.address))).cloned();
        let rec = match head.or_else(|| host_home(st, &out, &lost, &waiting, pid)) {
            Some(r) => Some(HomeRec { with_head, moved: None, ..joined(r, pid) }),
            None => bump(&old.address, &taken, old.site).map(|address| HomeRec { address, holders: vec![pid], ..old }),
        };
        taken.extend(rec.iter().map(|r| (r.site, r.address)));
        settle(&mut out, &mut unhoused, pid, rec);
    }
    Plan { homes: out, unhoused }
}

/// Replaces the planned home of `pid`; None leaves the person without a home.
fn settle(homes: &mut BTreeMap<PersonId, HomeRec>, unhoused: &mut BTreeSet<PersonId>, pid: PersonId, rec: Option<HomeRec>) {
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
fn host_home(st: &WorldState, out: &BTreeMap<PersonId, HomeRec>, lost: &BTreeSet<(SiteId, Address)>, waiting: &BTreeSet<PersonId>, pid: PersonId) -> Option<HomeRec> {
    let p = st.people.get(pid)?;
    let fam = p.core.head.unwrap_or(pid);
    st.people
        .iter()
        .filter(|(id, x)| !waiting.contains(id) && x.core.alive && x.core.site == p.core.site && (x.core.head == Some(fam) || *id == fam))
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

/// Addresses nobody can move to: the last home each displaced person lost, and every address whose
/// damage row (`wide.damage`) has it uninhabitable (`DISPLACE_LEVEL`). `ext.displaced` keeps only the
/// latest loss of a person; the rows keep the ruins of the earlier ones. The record names no site: it
/// is always one of the person's present site, because who travels away leaves it behind
/// (`Handler::Travel`), while the rows of the old site keep the ruin there.
fn lost_addresses(st: &WorldState) -> BTreeSet<(SiteId, Address)> {
    let last = st.people.iter().filter_map(|(_, p)| p.ext.displaced.as_ref().map(|d| (p.core.site, d.from)));
    let ruins = st.sites.iter().flat_map(|(site, s)| s.wide.damage.iter().filter(|(_, d)| d.level >= DISPLACE_LEVEL).filter_map(move |(a, _)| Address::parse(a).map(|a| (site, a))));
    last.chain(ruins).collect()
}

/// Mirrors the planned address onto every person (kept in the snapshot so readers need no recompute).
/// Who finds no free address has none; returns the gaps not reported before (`no_address`).
pub fn assign(st: &mut WorldState) -> Vec<SimEvent> {
    let p = plan(st);
    for (pid, rec) in p.homes {
        if let Some(x) = st.people.get_mut(pid) {
            x.ext.address = Some(rec.address);
        }
    }
    no_address(st, &p.unhoused)
}

/// Leaves `who` without an address: the streets of their settlement have no free one left. That is the
/// gap `sim.homes.no_address`, once per site.
fn no_address(st: &mut WorldState, who: &BTreeSet<PersonId>) -> Vec<SimEvent> {
    let mut sites: BTreeSet<SiteId> = BTreeSet::new();
    for pid in who {
        if let Some(x) = st.people.get_mut(*pid) {
            x.ext.address = None;
            sites.insert(x.core.site);
        }
    }
    sites.into_iter().filter_map(|site| st.gap("sim.homes.no_address", format!("{site:?}"))).collect()
}

/// Addresses for newly materialised persons only (w1 8.5 lazy residents) \[NEW\]: everybody else
/// keeps the address already stored, and those addresses are taken, as are the lost ones. A new
/// person gets its planned address, moved off a taken one; the members of one planned home stay together.
/// Unlike [`assign`], adding people never moves anybody who already lives somewhere. A new person who
/// finds no free address has none; returns the gaps not reported before (`no_address`).
pub fn assign_new(st: &mut WorldState, new: &BTreeSet<PersonId>) -> Vec<SimEvent> {
    let planned = plan(st);
    let mut unhoused: BTreeSet<PersonId> = planned.unhoused.intersection(new).copied().collect();
    let mut used: BTreeSet<(SiteId, Address)> = st
        .people
        .iter()
        .filter(|(id, _)| !new.contains(id))
        .filter_map(|(_, p)| p.ext.address.map(|a| (p.core.site, a)))
        .collect();
    used.extend(lost_addresses(st));
    let mut moved: BTreeMap<(SiteId, Address), Option<Address>> = BTreeMap::new();
    for (pid, rec) in planned.homes {
        if !new.contains(&pid) {
            continue;
        }
        let key = (rec.site, rec.address);
        let a = match moved.get(&key) {
            Some(a) => *a,
            None => {
                let a = bump(&rec.address, &used, rec.site);
                used.extend(a.map(|a| (rec.site, a)));
                moved.insert(key, a);
                a
            }
        };
        if a.is_none() {
            unhoused.insert(pid);
        } else if let Some(x) = st.people.get_mut(pid) {
            x.ext.address = a;
        }
    }
    no_address(st, &unhoused)
}

/// Same address = one household.
pub fn residents_of(st: &WorldState, site: SiteId, address: &Address) -> Vec<PersonId> {
    st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site && p.ext.address.as_ref() == Some(address)).map(|(id, _)| id).collect()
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
        let before: Vec<(PersonId, Option<Address>)> = ids.iter().map(|id| (*id, st.people.get(*id).expect("p").ext.address)).collect();
        let new: BTreeSet<PersonId> = [head, partner].into_iter().collect();
        assign_new(&mut st, &new);
        for (id, a) in &before {
            assert_eq!(&st.people.get(*id).expect("p").ext.address, a, "{id:?} moved");
        }
        let got = st.people.get(head).expect("head").ext.address.expect("address");
        assert_ne!(got, planned, "the new head is moved off the taken address");
        assert_eq!(st.people.get(partner).expect("partner").ext.address.as_ref(), Some(&got), "the household stays together");
        // The full recompute would have moved the old resident instead.
        assign(&mut st);
        assert_ne!(st.people.get(old).expect("old").ext.address.as_ref(), Some(&planned));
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

    /// `who` lose the home they live in on local day `day`.
    fn lose_home(st: &mut WorldState, who: &[PersonId], day: i64) {
        for pid in who {
            let from = address(st, *pid);
            st.people.get_mut(*pid).expect("p").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(day), cause: "quake".to_string(), from, home: None });
        }
        assign(st);
    }

    fn damage(st: &mut WorldState, a: &Address, level: u8) {
        let row = crate::wide::Damage { level, day: LocalDay(3), cause: "quake".to_string() };
        st.sites.get_mut(crate::tests::site_a()).expect("site").wide.damage.insert(a.to_string(), row);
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
                assert_eq!(plan(&st).homes[&first].holders, vec![first], "seed {seed} day {day}");
                damage(&mut st, &ruin, 4);
                assign(&mut st);
                let next = address(&st, both[0]);
                assert_eq!(address(&st, both[1]), next, "seed {seed} day {day}: the household stays together");
                assert!(!homes.contains(&next), "seed {seed} day {day}: back in {next} of {homes:?}");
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
        st.people.get_mut(head).expect("head").ext.address = Some(Address { house: 1 + first.house % HOUSE_MAX as u32, ..first });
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
        assert_eq!(address(&st, child), address(&st, head), "the child lives with its parents");
        // a newcomer whose planned address is a ruin is planned at the next one
        let (mut st, [head, _]) = couple(5);
        let mut init = crate::state::PersonInit::new("newcomer", site);
        init.age = Some(30.0);
        let (who, _) = st.add_person(&or, init).expect("newcomer");
        let next = |a: &Address| Address { house: 1 + a.house % HOUSE_MAX as u32, ..*a };
        let first = plan(&st).homes[&who].address;
        damage(&mut st, &first, DISPLACE_LEVEL);
        let second = plan(&st).homes[&who].address;
        assert_ne!(second, first);
        // somebody lives there already, and the house behind it is a ruin too
        st.people.get_mut(head).expect("head").ext.address = Some(second);
        damage(&mut st, &next(&second), DISPLACE_LEVEL);
        assign_new(&mut st, &BTreeSet::from([who]));
        let got = address(&st, who);
        assert!(got != first && got != second && got != next(&second), "{got} with ruins at {first} and {}", next(&second));
    }

    /// Every house of `street` at site A is a ruin.
    fn ruin_street(st: &mut WorldState, street: u32) {
        for house in 1..=HOUSE_MAX as u32 {
            damage(st, &Address { street, house, flat: None }, DISPLACE_LEVEL);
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
        assert!(!lost_addresses(&st).contains(&(crate::tests::site_a(), got)), "{got} is a ruin");
        assert_eq!(u64::from(got.street), (u64::from(street) + 1) % STREETS);
        assert_eq!(address(&st, both[1]), got, "the household stays together");
        // a newcomer hashed onto a street of ruins
        let (mut st, _) = couple(5);
        let mut init = crate::state::PersonInit::new("newcomer", crate::tests::site_a());
        init.age = Some(30.0);
        let (who, _) = st.add_person(&or, init).expect("newcomer");
        let street = plan(&st).homes[&who].address.street;
        ruin_street(&mut st, street);
        assert_eq!(assign_new(&mut st, &BTreeSet::from([who])), vec![]);
        assert_eq!(u64::from(address(&st, who).street), (u64::from(street) + 1) % STREETS);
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
        let gap = vec![SimEvent::Gap { code: format!("sim.homes.no_address:{site:?}") }];
        // only the newcomer is looked at: the others keep the address they have
        let mut only_new = st.clone();
        assert_eq!(assign_new(&mut only_new, &BTreeSet::from([who])), gap);
        assert_eq!(only_new.people.get(who).expect("p").ext.address, None);
        assert_eq!(address(&only_new, both[0]), address(&st, both[0]));
        // everybody of the site, displaced or not; the other site is not touched
        let from = address(&st, both[0]);
        for pid in both {
            st.people.get_mut(pid).expect("p").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(3), cause: "quake".to_string(), from, home: None });
        }
        assert_eq!(assign(&mut st), gap);
        for (pid, p) in st.people.iter() {
            assert_eq!(p.ext.address.is_none(), p.core.site == site, "{pid:?}");
        }
        assert_eq!(assign(&mut st), vec![], "reported once");
        // one house stands again: they live there
        let free = Address { street: 7, house: 9, flat: None };
        st.sites.get_mut(site).expect("site").wide.damage.remove(&free.to_string());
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
        let me = ids[2];
        let there: Vec<(PersonId, Address)> = st.people.iter().filter(|(_, p)| p.core.site == site_b).map(|(id, p)| (id, p.ext.address.expect("address"))).collect();
        let ruin = there.first().expect("a resident of site B").1;
        // the home lost at site A has the same address as a standing home at site B
        let x = st.people.get_mut(me).expect("me");
        x.ext.address = Some(ruin);
        x.ext.home = Some(we_core::id::PlaceId(900));
        lose_home(&mut st, &[me], 3);
        damage(&mut st, &ruin, DISPLACE_LEVEL);
        st.set_control(me, crate::state::ControlKind::External(we_contracts::keys::ControllerId(7))).expect("control");
        let trip = crate::tests::with_args(crate::tests::req(me, "travel"), serde_json::json!({"cell": 2, "nth": 0}));
        let (out, _) = crate::action::run(&mut st, &or, &mut crate::action::NoExecutor, &trip, None);
        assert!(out.done, "{:?}", out.verdict);
        let p = st.people.get(me).expect("me");
        assert_eq!((p.core.site, &p.ext.displaced, p.ext.home), (site_b, &None, None), "the lost home stays behind");
        let lost = lost_addresses(&st);
        assert!(lost.contains(&(site_a, ruin)), "the ruin at site A is still one");
        assert!(!lost.contains(&(site_b, ruin)), "nobody lost a home at site B");
        assign(&mut st);
        for (pid, a) in &there {
            assert_eq!(&address(&st, *pid), a, "{pid:?} was moved out of a standing home");
        }
        assert!(there.iter().all(|(_, a)| *a != address(&st, me)), "the traveller gets an address of its own");
    }

    #[test]
    fn the_search_for_a_free_flat_goes_through_houses_streets_and_flats() {
        let site = crate::tests::site_b();
        let a = Address { street: STREETS as u32 - 1, house: HOUSE_MAX as u32, flat: Some(FLAT_MAX as u32) };
        let mut used: BTreeSet<(SiteId, Address)> = BTreeSet::new();
        assert_eq!(bump(&a, &used, site), Some(a));
        used.insert((site, a));
        assert_eq!(bump(&a, &used, site), Some(Address { house: 1, ..a }));
        used.extend((1..=HOUSE_MAX as u32).map(|house| (site, Address { house, ..a })));
        assert_eq!(bump(&a, &used, site), Some(Address { street: 0, ..a }));
        used.extend((0..STREETS as u32).flat_map(|street| (1..=HOUSE_MAX as u32).map(move |house| (site, Address { street, house, flat: Some(FLAT_MAX as u32) }))));
        assert_eq!(bump(&a, &used, site), Some(Address { flat: Some(1), ..a }));
    }

    /// The addresses of seed 11, computed outside this crate from the key encoding and the draws frozen in
    /// we-core `tests/vectors.rs`: a saved world and a new one of the same seed have the same homes.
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
        let lost = Address { street: 34, house: 34, flat: Some(25) };
        let want = [
            (ids[0], Address { street: 4, house: 8, flat: None }),
            // The parents of the head, then his neighbours in the next house.
            (ids[1], Address { street: 3, house: 39, flat: None }),
            (ids[2], Address { street: 4, house: 9, flat: None }),
            (ids[3], Address { street: 4, house: 9, flat: None }),
            (ids[4], Address { street: 4, house: 9, flat: None }),
            (ids[5], Address { street: 11, house: 69, flat: Some(76) }),
            (ids[6], lost),
            (ids[7], Address { street: 1, house: 86, flat: Some(48) }),
            (near, Address { street: 11, house: 69, flat: Some(33) }),
        ];
        let homes = plan(&st).homes;
        assert_eq!(homes.len(), want.len());
        for (pid, a) in want {
            assert_eq!(homes.get(&pid).expect("planned").address, a, "{pid:?}");
        }
        // Who lost a home and has no kin rents another one in the same street.
        st.people.get_mut(ids[6]).expect("b1").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(7), cause: "house_fire".to_string(), from: lost, home: None });
        assert_eq!(plan(&st).homes.get(&ids[6]).expect("moved").address, Address { street: 34, house: 76, flat: Some(51) });
    }

    /// The address and the lost home of a person as worlds save them, unchanged since the address type moved to
    /// we-contracts: plain JSON has the fields in this order, a snapshot (canonical JSON) sorts them.
    #[test]
    fn a_saved_address_reads_and_writes_back_byte_for_byte() {
        use crate::state::PlanExt;
        let flat = Address { street: 3, house: 17, flat: Some(80) };
        let plain = |e: &PlanExt| serde_json::to_string(e).expect("json");
        let canon = |e: &PlanExt| we_core::canon::to_canon_string(e).expect("canonical json");
        let check = |write: &dyn Fn(&PlanExt) -> String, saved: &str, lost: &str, want: Address| {
            let text = write(&PlanExt::default()).replace(r#""address":null"#, &format!(r#""address":{saved}"#)).replace(r#""displaced":null"#, &format!(r#""displaced":{lost}"#));
            let read: PlanExt = serde_json::from_str(&text).expect("a saved person");
            assert_eq!(read.address, Some(want), "{text}");
            assert_eq!(read.displaced.as_ref().map(|d| d.from), Some(want), "{text}");
            assert_eq!(write(&read), text);
        };
        check(&plain, r#"{"street":3,"house":17,"flat":80}"#, r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":80},"home":null}"#, flat);
        check(&plain, r#"{"street":3,"house":17,"flat":null}"#, r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":null},"home":null}"#, flat.building());
        check(&canon, r#"{"flat":80,"house":17,"street":3}"#, r#"{"cause":"house_fire","day":7,"from":{"flat":80,"house":17,"street":3},"home":null}"#, flat);
        check(&canon, r#"{"flat":null,"house":17,"street":3}"#, r#"{"cause":"house_fire","day":7,"from":{"flat":null,"house":17,"street":3},"home":null}"#, flat.building());
    }

    #[test]
    fn who_lives_with_head() {
        assert!(lives_with_head(Relation::Son, 40.0));
        assert!(lives_with_head(Relation::Mother, 20.0));
        assert!(!lives_with_head(Relation::Mother, 40.0));
        assert!(!lives_with_head(Relation::Neighbor, 20.0));
    }
}
