//! \[NEW\] The water of a vessel is a thing like any other: a piece of matter of the spec "water" that lies in it.
use crate::state::WorldState;
use std::collections::BTreeMap;
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Lump, Sink};
use we_contracts::scales::{ItemKind, ItemSize, ItemState};
use we_core::id::ItemId;
use we_core::units::ZERO_CELSIUS_K;

/// The spec of water.
pub const WATER: &str = "water";
/// The mark of water that has boiled; fresh water poured in takes it away.
const BOILED: &str = "boiled";
/// Water below this is none, kg.
const LEAST_KG: f64 = 1e-9;

/// The water in a vessel.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WaterIn {
    /// The water itself.
    pub item: ItemId,
    pub kg: f64,
    pub temp_c: f64,
    pub boiled: bool,
}

/// How much water a thing takes, kg (a litre of water is a kilogram); None = it is no vessel, or a broken one.
pub fn holds_kg(it: &Item) -> Option<f64> {
    we_space::items::capacity_l(it.spec.as_str()).filter(|_| it.state != ItemState::Broken)
}

/// The water in a vessel; None = there is none.
pub fn water_in(st: &WorldState, vessel: ItemId) -> Option<WaterIn> {
    st.items
        .inside(vessel)
        .into_iter()
        .find(|it| it.spec.as_str() == WATER)
        .and_then(|it| {
            let lump = it.lump.as_ref()?;
            let kg = lump.kg();
            (kg > LEAST_KG).then(|| WaterIn {
                item: it.id,
                kg,
                temp_c: lump.kelvin.unwrap_or(ZERO_CELSIUS_K) - ZERO_CELSIUS_K,
                boiled: lump.has(BOILED),
            })
        })
}

/// The kg a vessel still takes: its volume less what is in it.
pub fn room_kg(st: &WorldState, vessel: ItemId) -> f64 {
    let Some(it) = st.items.get(vessel) else {
        return 0.0;
    };
    (holds_kg(it).unwrap_or(0.0) - water_in(st, vessel).map_or(0.0, |w| w.kg)).max(0.0)
}

/// Pours `kg` of water into a vessel; what it holds already mixes with it by the heat of both. The matter comes from
/// where the caller took it: from a vessel by `take_water` (`Sink::Water`), or from the open water, the rain or the snow
/// (this books it as come from the water). None = no such vessel, or no mass.
pub fn pour_in(
    st: &mut WorldState,
    vessel: ItemId,
    kg: f64,
    temp_c: f64,
    boiled: bool,
) -> Option<ItemId> {
    let owner = st.items.get(vessel)?.owner;
    let had = water_in(st, vessel);
    let at = match had {
        Some(w) => st.items.get(w.item)?.lump.as_ref()?.aged_to,
        None => st.moment(),
    };
    let kelvin = (temp_c + ZERO_CELSIUS_K).max(1.0);
    let mut fresh = Lump::of_spec(WATER, kg, Some(kelvin), at)?;
    if boiled {
        fresh.marks.insert(BOILED.to_string());
    }
    st.matter_out.came(Sink::Water, &fresh.stuff);
    if let Some(w) = had {
        let it = st.items.get_mut(w.item)?;
        let mut lump = it.lump.clone()?;
        lump.pour(fresh);
        // One part of it was never boiled: neither is the whole.
        if !(boiled && w.boiled) {
            lump.marks.remove(BOILED);
        }
        it.set_lump(lump);
        return Some(w.item);
    }
    let size = ItemSize::of_largest_m(fresh.shape.size_m).unwrap_or(ItemSize::Small);
    let id = st.items.create(
        &mut st.ids,
        ItemKind::Food,
        SpecKey::new(WATER).ok()?,
        fresh.kg(),
        size,
        ItemAt::In { container: vessel },
        owner,
    );
    st.items.get_mut(id)?.set_lump(fresh);
    Some(id)
}

/// Takes up to `kg` of the water out of a vessel and books it under `to`; the kg taken.
pub fn take_water(st: &mut WorldState, vessel: ItemId, kg: f64, to: Sink) -> f64 {
    let Some(w) = water_in(st, vessel) else {
        return 0.0;
    };
    let kg = kg.max(0.0);
    if !(kg > 0.0) {
        return 0.0;
    }
    if kg >= w.kg - LEAST_KG {
        st.use_up(w.item, None, to);
        return w.kg;
    }
    st.use_up(w.item, Some(kg), to);
    kg
}

/// Pours up to `kg` of water from one vessel into another, as much as there is and as goes in; the kg moved. The matter
/// itself goes over, nothing is booked.
pub fn pour_over(st: &mut WorldState, from: ItemId, into: ItemId, kg: f64) -> f64 {
    let Some(w) = water_in(st, from).filter(|_| from != into) else {
        return 0.0;
    };
    let kg = kg.min(w.kg).min(room_kg(st, into));
    if !(kg > LEAST_KG) {
        return 0.0;
    }
    if water_in(st, into).is_none() && kg >= w.kg - LEAST_KG {
        if let Some(it) = st.items.get_mut(w.item) {
            it.at = ItemAt::In { container: into };
        }
        return w.kg;
    }
    let part = st.items.get_mut(w.item).and_then(|it| {
        let mut lump = it.lump.clone()?;
        let part = lump.take((kg / w.kg).min(1.0), &BTreeMap::new());
        it.set_lump(lump);
        Some(part)
    });
    let Some(mut part) = part else { return 0.0 };
    if !st
        .items
        .get(w.item)
        .and_then(|it| it.lump.as_ref())
        .is_some_and(|l| l.kg() > LEAST_KG)
    {
        st.lift_item(w.item);
    }
    match water_in(st, into) {
        Some(had) => {
            if let Some(it) = st.items.get_mut(had.item) {
                if let Some(mut lump) = it.lump.clone() {
                    let stamp = part.aged_to.max(lump.aged_to);
                    part.aged_to = stamp;
                    lump.aged_to = stamp;
                    lump.pour(part);
                    if !(w.boiled && had.boiled) {
                        lump.marks.remove(BOILED);
                    }
                    it.set_lump(lump);
                }
            }
        }
        None => {
            let owner = st.items.get(into).and_then(|it| it.owner);
            let size = ItemSize::of_largest_m(part.shape.size_m).unwrap_or(ItemSize::Small);
            let Ok(spec) = SpecKey::new(WATER) else {
                return 0.0;
            };
            let id = st.items.create(
                &mut st.ids,
                ItemKind::Food,
                spec,
                part.kg(),
                size,
                ItemAt::In { container: into },
                owner,
            );
            if let Some(it) = st.items.get_mut(id) {
                it.set_lump(part);
            }
        }
    }
    kg
}

/// Heats the water of a vessel to `temp_c` after `steam_kg` of it went off as steam; `boiled`: it boiled.
pub fn heat_water(st: &mut WorldState, vessel: ItemId, temp_c: f64, boiled: bool, steam_kg: f64) {
    let Some(w) = water_in(st, vessel) else {
        return;
    };
    if let Some(it) = st.items.get_mut(w.item) {
        if let Some(mut lump) = it.lump.clone() {
            lump.kelvin = Some((temp_c + ZERO_CELSIUS_K).max(1.0));
            if boiled {
                lump.marks.insert(BOILED.to_string());
            }
            it.set_lump(lump);
        }
    }
    if steam_kg > 0.0 {
        take_water(st, vessel, steam_kg, Sink::Air);
    }
}
