//! Homes and addresses (w1 3.18.1): recomputed from seed + persons, never stored except the
//! address mirrored on the person. Fixes w1 7.17: relocation hosts are the person's own
//! household kin, collisions between unrelated persons are resolved, the parents' shared address
//! does not depend on processing order.
use crate::det::{stream, D_HOME};
use crate::state::{Relation, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::space::Address;
use we_core::id::{PersonId, SiteId};
use we_core::time::LocalDay;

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

fn bump(mut a: Address, used: &BTreeSet<(SiteId, Address)>, site: SiteId) -> Address {
    let mut guard = 0;
    while used.contains(&(site, a)) && guard < HOUSE_MAX {
        a.house = 1 + (u64::from(a.house) % HOUSE_MAX) as u32;
        guard += 1;
    }
    a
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

/// The home plan of every alive person (w1 3.18.1).
pub fn plan(st: &WorldState) -> BTreeMap<PersonId, HomeRec> {
    let mut out: BTreeMap<PersonId, HomeRec> = BTreeMap::new();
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
        let a = bump(hashed(st, pid, urban, "own"), &used, p.core.site);
        used.insert((p.core.site, a));
        let rented = p.econ.home.as_ref().is_some_and(|h| h.rent.0 > 0);
        out.insert(pid, HomeRec { address: a, housing: housing(urban, rented), site: p.core.site, with_head: false, holders: vec![pid], moved: None });
    }
    // Pass 2: members of a household.
    let mut parents_home: BTreeMap<PersonId, Address> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        if !p.core.alive || out.contains_key(&pid) {
            continue;
        }
        let Some(head) = p.core.head else { continue };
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
            let a = *parents_home.entry(head).or_insert_with(|| bump(hashed(st, head, urban, "parents"), &used, hrec.site));
            used.insert((hrec.site, a));
            HomeRec { address: a, housing: housing(urban, rented), site: hrec.site, with_head: false, holders: vec![pid], moved: None }
        } else {
            let a = bump(hashed(st, pid, urban, "own"), &used, hrec.site);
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
    let lost: BTreeSet<(SiteId, Address)> = st.people.iter().filter_map(|(_, p)| p.ext.displaced.as_ref().map(|d| (p.core.site, d.from))).collect();
    let displaced: Vec<PersonId> = st.people.iter().filter(|(_, p)| p.core.alive && p.ext.displaced.is_some()).map(|(id, _)| id).collect();
    for pid in displaced {
        let Some(p) = st.people.get(pid) else { continue };
        let Some(d) = p.ext.displaced.clone() else { continue };
        let fam = p.core.head.unwrap_or(pid);
        let host = st
            .people
            .iter()
            .filter(|(id, x)| *id != pid && x.core.alive && x.core.site == p.core.site && (x.core.head == Some(fam) || *id == fam))
            .filter_map(|(id, _)| out.get(&id).map(|r| (id, r.clone())))
            .find(|(_, r)| !lost.contains(&(r.site, r.address)));
        let rec = match host {
            Some((_, r)) => {
                let mut holders = r.holders.clone();
                holders.push(pid);
                holders.sort();
                holders.dedup();
                HomeRec { holders, with_head: false, moved: Some(Moved { day: d.day, cause: d.cause.clone(), from: d.from }), ..r }
            }
            None => {
                let urban = d.from.flat.is_some();
                let s = stream(st.seed, D_HOME).sub(pid).sub("moved").sub(d.day);
                let a = Address { street: d.from.street, house: 1 + s.below("house", HOUSE_MAX) as u32, flat: if urban { Some(1 + s.below("flat", FLAT_MAX) as u32) } else { None } };
                let a = bump(a, &lost, p.core.site);
                HomeRec { address: a, housing: housing(urban, true), site: p.core.site, with_head: false, holders: vec![pid], moved: Some(Moved { day: d.day, cause: d.cause.clone(), from: d.from }) }
            }
        };
        out.insert(pid, rec);
    }
    out
}

/// Mirrors the planned address onto every person (kept in the snapshot so readers need no recompute).
pub fn assign(st: &mut WorldState) {
    let p = plan(st);
    for (pid, rec) in p {
        if let Some(x) = st.people.get_mut(pid) {
            x.ext.address = Some(rec.address);
        }
    }
}

/// Addresses for newly materialised persons only (w1 8.5 lazy residents) \[NEW\]: everybody else
/// keeps the address already stored, and those addresses are taken. A new person gets its
/// planned address, moved off a taken one; the members of one planned home stay together.
/// Unlike [`assign`], adding people never moves anybody who already lives somewhere.
pub fn assign_new(st: &mut WorldState, new: &BTreeSet<PersonId>) {
    let planned = plan(st);
    let mut used: BTreeSet<(SiteId, Address)> = st
        .people
        .iter()
        .filter(|(id, _)| !new.contains(id))
        .filter_map(|(_, p)| p.ext.address.map(|a| (p.core.site, a)))
        .collect();
    let mut moved: BTreeMap<(SiteId, Address), Address> = BTreeMap::new();
    for (pid, rec) in planned {
        if !new.contains(&pid) {
            continue;
        }
        let key = (rec.site, rec.address);
        let a = match moved.get(&key) {
            Some(a) => *a,
            None => {
                let a = bump(rec.address, &used, rec.site);
                used.insert((rec.site, a));
                moved.insert(key, a);
                a
            }
        };
        if let Some(x) = st.people.get_mut(pid) {
            x.ext.address = Some(a);
        }
    }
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
        let planned = plan(&st).get(&head).expect("planned").address;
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
        let homes = plan(&st);
        assert_eq!(homes.len(), want.len());
        for (pid, a) in want {
            assert_eq!(homes.get(&pid).expect("planned").address, a, "{pid:?}");
        }
        // Who lost a home and has no kin rents another one in the same street.
        st.people.get_mut(ids[6]).expect("b1").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(7), cause: "house_fire".to_string(), from: lost });
        assert_eq!(plan(&st).get(&ids[6]).expect("moved").address, Address { street: 34, house: 76, flat: Some(51) });
    }

    /// The address and the lost home of a person as worlds saved them before the address type moved to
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
        check(&plain, r#"{"street":3,"house":17,"flat":80}"#, r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":80}}"#, flat);
        check(&plain, r#"{"street":3,"house":17,"flat":null}"#, r#"{"day":7,"cause":"house_fire","from":{"street":3,"house":17,"flat":null}}"#, flat.building());
        check(&canon, r#"{"flat":80,"house":17,"street":3}"#, r#"{"cause":"house_fire","day":7,"from":{"flat":80,"house":17,"street":3}}"#, flat);
        check(&canon, r#"{"flat":null,"house":17,"street":3}"#, r#"{"cause":"house_fire","day":7,"from":{"flat":null,"house":17,"street":3}}"#, flat.building());
    }

    #[test]
    fn who_lives_with_head() {
        assert!(lives_with_head(Relation::Son, 40.0));
        assert!(lives_with_head(Relation::Mother, 20.0));
        assert!(!lives_with_head(Relation::Mother, 40.0));
        assert!(!lives_with_head(Relation::Neighbor, 20.0));
    }
}
