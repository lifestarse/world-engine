//! Gear bridge (w1 3.20): the counter `econ.stock` is the truth about how many; this module maps
//! counters to catalogue gear, keeps a per-person carried view in sync and answers gear queries.
use crate::events::SimEvent;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::PersonId;

/// Carry slot of a catalogue item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Worn,
    Hand,
    Sheath,
    Belt,
    Back,
    Bag,
}

/// Coarse size class used by the visibility rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    Small,
    Medium,
    Large,
    Huge,
}

/// One catalogue row. Masses in kg are reference values \[unverified\] unless cited upstream.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GearSpec {
    pub key: &'static str,
    pub slot: Slot,
    pub mass_kg: f64,
    pub size: Size,
    pub grips: u8,
    pub weapon: bool,
    pub armour: bool,
}

const fn g(key: &'static str, slot: Slot, mass_kg: f64, size: Size, grips: u8, weapon: bool, armour: bool) -> GearSpec {
    GearSpec { key, slot, mass_kg, size, grips, weapon, armour }
}

/// Embedded gear catalogue (w1 3.20 alias targets). Mail 9.0 kg + helmet 2.0 kg as noted in w1 3.22.5.
pub const CATALOG: &[GearSpec] = &[
    g("knife", Slot::Belt, 0.3, Size::Small, 1, true, false),
    g("bandage", Slot::Bag, 0.1, Size::Small, 0, false, false),
    g("tourniquet", Slot::Bag, 0.15, Size::Small, 0, false, false),
    g("club", Slot::Belt, 1.2, Size::Medium, 1, true, false),
    g("sword", Slot::Sheath, 1.3, Size::Medium, 1, true, false),
    g("spear", Slot::Back, 2.0, Size::Large, 1, true, false),
    g("axe", Slot::Belt, 1.5, Size::Medium, 1, true, false),
    g("mace", Slot::Belt, 1.8, Size::Medium, 1, true, false),
    g("bow", Slot::Back, 0.9, Size::Large, 2, true, false),
    g("crossbow", Slot::Back, 3.5, Size::Large, 2, true, false),
    g("pistol", Slot::Belt, 1.0, Size::Small, 1, true, false),
    g("shield_round", Slot::Back, 4.5, Size::Large, 1, false, false),
    g("buckler", Slot::Belt, 1.5, Size::Medium, 1, false, false),
    g("oil_lamp", Slot::Bag, 0.4, Size::Small, 1, false, false),
    g("lantern", Slot::Belt, 0.9, Size::Small, 1, false, false),
    g("candle", Slot::Bag, 0.05, Size::Small, 1, false, false),
    g("torch", Slot::Belt, 0.8, Size::Medium, 1, false, false),
    g("flint_steel", Slot::Bag, 0.1, Size::Small, 1, false, false),
    g("rope", Slot::Back, 2.0, Size::Medium, 2, false, false),
    g("lifebuoy", Slot::Back, 2.5, Size::Large, 1, false, false),
    g("plank", Slot::Back, 6.0, Size::Huge, 2, false, false),
    g("leather", Slot::Worn, 4.0, Size::Large, 0, false, true),
    g("gambeson", Slot::Worn, 3.5, Size::Large, 0, false, true),
    g("mail", Slot::Worn, 9.0, Size::Large, 0, false, true),
    g("plate_2mm", Slot::Worn, 18.0, Size::Large, 0, false, true),
    g("helmet", Slot::Worn, 2.0, Size::Medium, 0, false, true),
];

/// Reference masses of non-gear things (w1 3.20 `items.MASS_KG`) \[unverified\]. A thing without a
/// reference mass is never created: its mass is not invented.
pub const MASS_KG: &[(&str, f64)] = &[("portion", 0.4), ("groceries", 1.0), ("soap", 0.1), ("water", 1.0), ("coin", 0.005), ("note", 0.005), ("letter", 0.01), ("document", 0.02), ("book", 0.6), ("key", 0.02)];

/// Counter name -> catalogue key (w1 3.20 alias table).
pub fn alias(name: &str) -> &str {
    match name {
        "documents" => "document",
        "keys" => "key",
        "notes" => "note",
        "letters" => "letter",
        "books" => "book",
        "shield" => "shield_round",
        "lamp" => "oil_lamp",
        "flint" => "flint_steel",
        "plate" => "plate_2mm",
        "bandage_cloth" => "bandage",
        "leather_armour" | "leather_armor" => "leather",
        other => other,
    }
}

/// Catalogue row of a key (after aliasing).
pub fn spec(name: &str) -> Option<&'static GearSpec> {
    let k = alias(name);
    CATALOG.iter().find(|s| s.key == k)
}

/// Reference mass of any thing, gear or not.
pub fn mass_kg(name: &str) -> Option<f64> {
    let k = alias(name);
    spec(k).map(|s| s.mass_kg).or_else(|| MASS_KG.iter().find(|(n, _)| *n == k).map(|(_, m)| *m))
}

/// Rebuilds the carried view of every person from the counters (w1 3.20 `sync`). Things without a
/// reference mass are skipped and reported once.
pub fn sync(st: &mut WorldState) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let ids: Vec<PersonId> = st.people.keys().collect();
    for pid in ids {
        let Some(p) = st.people.get(pid) else { continue };
        let mut want: BTreeMap<String, u32> = BTreeMap::new();
        let mut missing: Vec<String> = Vec::new();
        for (good, n) in &p.econ.stock.0 {
            if *n == 0 {
                continue;
            }
            let k = alias(good.as_str());
            if mass_kg(k).is_some() {
                *want.entry(k.to_string()).or_insert(0) += *n;
            } else {
                missing.push(k.to_string());
            }
        }
        for k in missing {
            out.extend(st.gap("sim.gear.no_reference_mass", k));
        }
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.gear != want {
                p.ext.gear = want;
            }
        }
        materialize_items(st, pid);
    }
    out
}

/// Item kind of a catalogue row \[NEW\] (w1 3.20 -> we-contracts ItemKind).
pub fn item_kind(s: &GearSpec) -> we_contracts::scales::ItemKind {
    use we_contracts::scales::ItemKind as K;
    if s.weapon {
        K::Weapon
    } else if s.armour {
        K::Armor
    } else if s.key.starts_with("shield") || s.key == "buckler" {
        K::Shield
    } else {
        match s.key {
            "oil_lamp" | "lantern" | "candle" | "torch" => K::Light,
            "rope" => K::Rope,
            "lifebuoy" | "plank" => K::Float,
            _ => K::Tool,
        }
    }
}

/// Contract slot and size of a catalogue row.
pub fn item_slot(s: &GearSpec) -> (we_contracts::scales::PersonSlot, we_contracts::scales::ItemSize) {
    use we_contracts::scales::{ItemSize as Z, PersonSlot as P};
    let slot = match s.slot {
        Slot::Worn => P::Worn,
        Slot::Hand => P::Hand,
        Slot::Sheath => P::Sheath,
        Slot::Belt => P::Belt,
        Slot::Back => P::Back,
        Slot::Bag => P::Bag,
    };
    let size = match s.size {
        Size::Small => Z::Small,
        Size::Medium => Z::Medium,
        Size::Large => Z::Large,
        Size::Huge => Z::Huge,
    };
    (slot, size)
}

/// \[NEW\] (w1 3.20, requests 14) Makes the carried catalogue gear of a person real `ItemRegistry`
/// items: for every catalogue key of `ext.gear` the person carries exactly that many items of the
/// spec (missing ones are created in their carry slot, owned by the person; extras are removed,
/// newest first). Things without a catalogue row stay counters. Returns (created, removed).
pub fn materialize_items(st: &mut WorldState, pid: PersonId) -> (u32, u32) {
    use we_core::id::ActorId;
    let Some(p) = st.people.get(pid) else { return (0, 0) };
    let want: BTreeMap<String, u32> = p.ext.gear.iter().filter(|(k, _)| spec(k).is_some()).map(|(k, n)| (k.clone(), *n)).collect();
    let me = ActorId::Person(pid);
    let mut have: BTreeMap<String, Vec<we_core::id::ItemId>> = BTreeMap::new();
    for it in st.items.on(me) {
        if spec(it.spec.as_str()).is_some() {
            have.entry(it.spec.as_str().to_string()).or_default().push(it.id);
        }
    }
    let (mut made, mut gone) = (0u32, 0u32);
    let keys: std::collections::BTreeSet<String> = want.keys().chain(have.keys()).cloned().collect();
    for k in keys {
        let n = want.get(&k).copied().unwrap_or(0) as usize;
        let mut ids = have.remove(&k).unwrap_or_default();
        ids.sort();
        while ids.len() > n {
            if let Some(id) = ids.pop() {
                st.remove_item(id);
                gone += 1;
            }
        }
        let (Some(s), Ok(sk)) = (spec(&k), we_contracts::keys::SpecKey::new(k.clone())) else { continue };
        let (slot, size) = item_slot(s);
        for _ in ids.len()..n {
            let at = we_contracts::items::ItemAt::Person { slot, holder: me };
            let id = st.items.create(&mut st.ids, item_kind(s), sk.clone(), s.mass_kg, size, at, Some(me));
            if let Some(it) = st.items.get_mut(id) {
                it.grips = s.grips;
            }
            made += 1;
        }
    }
    (made, gone)
}

/// Carried mass of a person, kg.
pub fn gear_kg(st: &WorldState, pid: PersonId) -> f64 {
    st.people.get(pid).map(|p| p.ext.gear.iter().map(|(k, n)| mass_kg(k).unwrap_or(0.0) * f64::from(*n)).sum()).unwrap_or(0.0)
}

/// Fight gear summary (w1 3.20 `fight_gear`): what is in the hands, what is worn, what is carried.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FightGear {
    pub hands: [Option<String>; 2],
    pub worn: Vec<String>,
    pub carried: Vec<String>,
}

/// A two-grip item takes both hands; one-grip weapons fill the hands first, then shields; the rest is carried.
pub fn fight_gear(st: &WorldState, pid: PersonId) -> FightGear {
    let mut fg = FightGear::default();
    let Some(p) = st.people.get(pid) else { return fg };
    let mut free = 2u8;
    let mut order: Vec<&'static GearSpec> = p.ext.gear.keys().filter_map(|k| spec(k)).collect();
    order.sort_by_key(|s| (!s.weapon, s.key));
    for s in order {
        if s.armour {
            fg.worn.push(s.key.to_string());
        } else if (s.weapon || s.key.starts_with("shield") || s.key == "buckler") && s.grips > 0 && s.grips <= free {
            if s.grips == 2 {
                fg.hands = [Some(s.key.to_string()), Some(s.key.to_string())];
            } else {
                fg.hands[usize::from(2 - free)] = Some(s.key.to_string());
            }
            free -= s.grips;
        } else {
            fg.carried.push(s.key.to_string());
        }
    }
    fg
}

/// Free hands (w1 3.20 `hands_free`).
pub fn hands_free(st: &WorldState, pid: PersonId, hands: u8) -> u8 {
    let busy = fight_gear(st, pid).hands.iter().filter(|h| h.is_some()).count() as u8;
    hands.saturating_sub(busy)
}

/// Sight level of the observer for the gear visibility rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GearSight {
    None,
    Motion,
    Silhouette,
    Figure,
}

/// Minimum illuminance to notice an item by size, lux (w1 3.20 `LUX_TO_NOTICE`) \[unverified\].
pub fn lux_to_notice(size: Size) -> f64 {
    match size {
        Size::Small => 10.0,
        Size::Medium => 1.0,
        Size::Large => 0.1,
        Size::Huge => 0.01,
    }
}

/// Another person's gear that an observer notices (w1 3.20): light threshold by size; at
/// silhouette or motion only large and huge items; the bag is never listed; slot order worn, hand, sheath, belt, back.
pub fn visible_of(st: &WorldState, pid: PersonId, lux: f64, sight: GearSight) -> Vec<String> {
    let Some(p) = st.people.get(pid) else { return Vec::new() };
    if sight == GearSight::None {
        return Vec::new();
    }
    let mut rows: Vec<&'static GearSpec> = p.ext.gear.keys().filter_map(|k| spec(k)).filter(|s| s.slot != Slot::Bag).filter(|s| lux >= lux_to_notice(s.size)).filter(|s| sight >= GearSight::Figure || s.size >= Size::Large).collect();
    rows.sort_by_key(|s| (s.slot, s.key));
    rows.into_iter().map(|s| s.key.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_masses() {
        assert_eq!(alias("shield"), "shield_round");
        assert_eq!(spec("plate").map(|s| s.key), Some("plate_2mm"));
        assert!(mass_kg("unobtainium").is_none());
        assert!((mass_kg("mail").unwrap_or(0.0) + mass_kg("helmet").unwrap_or(0.0) - 11.0).abs() < 1e-9);
    }

    #[test]
    fn notice_thresholds_grow_with_smallness() {
        assert!(lux_to_notice(Size::Small) > lux_to_notice(Size::Huge));
    }
}
