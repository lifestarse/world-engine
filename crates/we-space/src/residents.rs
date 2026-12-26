//! Residents of a building (s09 3.9): how many flats, who lives there (ids derived from the natural key
//! "res.<building>.<flat>.<n>"), and who the neighbours are.

use crate::consts::SettlementKind;
use crate::ids::Keyer;
use serde::{Deserialize, Serialize};
use we_contracts::config::SpaceConfig;
use we_contracts::scales::Sex;
use we_contracts::space::Address;
use we_core::id::PersonId;
use we_core::ledger::{person_formula_id, Natural};
use we_core::rng::Domain;
use we_environ::dwelling::HousingClass;

/// RNG domain of resident draws (sex, household size).
pub const DOMAIN_RESIDENTS: Domain = Domain("space.residents");

/// Storeys of a settlement kind: town and big city from config; \[NEW\] village 2, hamlet and wild 1.
pub fn floors_of(kind: SettlementKind, cfg: &SpaceConfig) -> Option<u32> {
    match kind {
        SettlementKind::Town => cfg.layout.floors_town,
        SettlementKind::BigCity => cfg.layout.floors_big_city,
        SettlementKind::Village => Some(2),
        SettlementKind::Hamlet | SettlementKind::Wild => Some(1),
    }
}

/// Flats of the building of a dwelling: not in a building -> 1 (room in a house: 2, tenants + owners);
/// known -> that; else max(min_flat, flats_per_floor x floors) when configured; else min_flat (the known flat
/// number is a lower bound).
pub fn flats_in(class: HousingClass, known: Option<u32>, kind: SettlementKind, min_flat: u32, cfg: &SpaceConfig) -> u32 {
    if !class.in_building() {
        return if class == HousingClass::RoomInHouse { 2 } else { 1 };
    }
    if let Some(k) = known {
        return k.max(1);
    }
    match (cfg.residents.flats_per_floor, floors_of(kind, cfg)) {
        (Some(per), Some(fl)) => min_flat.max(per * fl).max(1),
        _ => min_flat.max(1),
    }
}

/// One generated resident.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Resident {
    pub id: PersonId,
    /// "res.<building>.<flat>.<n>".
    pub key: String,
    pub flat: u32,
    pub n: u32,
    pub sex: Sex,
}

/// Natural key text of a resident.
pub fn resident_key(building: &str, flat: u32, n: u32) -> String {
    format!("res.{building}.{flat}.{n}")
}

/// Derived id of a resident (ledger formula, kind Person) from the site and natural key.
pub fn resident_id(k: &Keyer, building: &str, flat: u32, n: u32) -> PersonId {
    let nat = Natural::List(vec![Natural::Int(i64::from(k.site.cell.0)), Natural::Int(i64::from(k.site.nth)), Natural::Str(resident_key(building, flat, n))]);
    person_formula_id(k.root(), &nat, k.planet)
}

/// \[NEW\] People in one flat: 1 + Poisson(mean - 1) keyed by the flat (mean = config per_flat_mean, 2.5).
pub fn people_in_flat(k: &Keyer, building: &str, flat: u32, cfg: &SpaceConfig) -> u32 {
    let mean = cfg.residents.per_flat_mean.filter(|m| m.is_finite() && *m >= 1.0).unwrap_or(1.0);
    let mut s = k.root().domain(DOMAIN_RESIDENTS).sub((k.site, building, u64::from(flat), "size")).seq();
    1 + s.poisson(mean - 1.0).min(12) as u32
}

/// Residents of every flat 1..=flats except 'own_flat'; 'per_flat' overrides the drawn household size.
pub fn residents_of(k: &Keyer, building: &Address, flats: u32, own_flat: Option<u32>, per_flat: Option<u32>, cfg: &SpaceConfig) -> Vec<Resident> {
    let b = building.building_key();
    let mut out = Vec::new();
    for flat in 1..=flats {
        if Some(flat) == own_flat {
            continue;
        }
        let n_here = per_flat.unwrap_or_else(|| people_in_flat(k, &b, flat, cfg));
        for n in 0..n_here {
            let key = resident_key(&b, flat, n);
            let sex = if k.root().domain(DOMAIN_RESIDENTS).unit((k.site, key.as_str(), "colleague")) < 0.5 { Sex::Female } else { Sex::Male };
            out.push(Resident { id: resident_id(k, &b, flat, n), key, flat, n, sex });
        }
    }
    out
}

/// Residents of flats within +-reach of 'flat' (own flat included).
pub fn neighbor_ids(list: &[Resident], flat: u32, reach: u32) -> Vec<&Resident> {
    let lo = flat.saturating_sub(reach);
    let hi = flat.saturating_add(reach);
    let mut v: Vec<&Resident> = list.iter().filter(|r| r.flat >= lo && r.flat <= hi).collect();
    v.sort_by_key(|r| (r.flat, r.n));
    v
}

/// Neighbours of a resident key (self excluded); without a list, the n = 0 keys of flats flat +- reach (>= 1).
pub fn neighbors_of(list: Option<&[Resident]>, key: &str, reach: u32) -> Vec<String> {
    let parts: Vec<&str> = key.rsplitn(3, '.').collect();
    let (Some(nstr), Some(fstr), Some(head)) = (parts.first(), parts.get(1), parts.get(2)) else { return vec![] };
    let (Ok(_n), Ok(flat)) = (nstr.parse::<u32>(), fstr.parse::<u32>()) else { return vec![] };
    let building = head.strip_prefix("res.").unwrap_or(head);
    match list {
        Some(l) => neighbor_ids(l, flat, reach).into_iter().filter(|r| r.key != key).map(|r| r.key.clone()).collect(),
        None => {
            let lo = flat.saturating_sub(reach).max(1);
            (lo..=flat + reach).filter(|f| *f != flat).map(|f| resident_key(building, f, 0)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{CellId, SiteId, WorldSeed};

    #[test]
    fn flats_and_neighbours() {
        let cfg = SpaceConfig::default();
        assert_eq!(flats_in(HousingClass::House, None, SettlementKind::Town, 1, &cfg), 1);
        assert_eq!(flats_in(HousingClass::RoomInHouse, None, SettlementKind::Town, 1, &cfg), 2);
        assert_eq!(flats_in(HousingClass::Flat, None, SettlementKind::Town, 3, &cfg), 20);
        assert_eq!(flats_in(HousingClass::Flat, None, SettlementKind::Town, 33, &cfg), 33);
        assert_eq!(flats_in(HousingClass::Flat, Some(8), SettlementKind::Town, 33, &cfg), 8);
        assert_eq!(neighbors_of(None, "res.b.3.0", 1), vec!["res.b.2.0".to_string(), "res.b.4.0".to_string()]);
        let k = Keyer::new(WorldSeed(2), SiteId { cell: CellId(1), nth: 0 }, None);
        let addr = Address { street: 1, house: 2, flat: None };
        let rs = residents_of(&k, &addr, 5, Some(1), Some(1), &cfg);
        assert_eq!(rs.len(), 4);
        // the literal key text, not the text form of the address: resident ids are derived from it
        assert_eq!(rs[0].key, "res.bld.s1.h2.2.0");
        assert_eq!(rs[0].id, resident_id(&k, "bld.s1.h2", 2, 0));
        let key3 = resident_key(&addr.building_key(), 3, 0);
        let nb = neighbors_of(Some(&rs), &key3, 1);
        assert_eq!(nb, vec![resident_key(&addr.building_key(), 2, 0), resident_key(&addr.building_key(), 4, 0)]);
        let again = residents_of(&k, &addr, 5, Some(1), None, &cfg);
        assert_eq!(again, residents_of(&k, &addr, 5, Some(1), None, &cfg), "deterministic");
        assert!(again.len() >= 4);
        assert_eq!(resident_id(&k, "b", 1, 0), resident_id(&k, "b", 1, 0));
        assert_ne!(resident_id(&k, "b", 1, 0), resident_id(&k, "b", 1, 1));
    }

    /// DECISIONS 22: an unset key has the fallback of s09, the known flat number and one person per flat.
    #[test]
    fn unset_keys_give_the_fewest_flats_and_people() {
        let mut cfg = SpaceConfig::default();
        cfg.residents.flats_per_floor = None;
        cfg.residents.per_flat_mean = None;
        assert_eq!(flats_in(HousingClass::Flat, None, SettlementKind::Town, 3, &cfg), 3);
        assert_eq!(flats_in(HousingClass::Flat, None, SettlementKind::Town, 0, &cfg), 1);
        let k = Keyer::new(WorldSeed(2), SiteId { cell: CellId(1), nth: 0 }, None);
        assert!((1..=20).all(|flat| people_in_flat(&k, "bld.s1.h2", flat, &cfg) == 1));
    }
}
