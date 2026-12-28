//! \[NEW\] What the dead leave: matter like any other (`we_contracts::lump`). `lay` is the one gate for a dead person,
//! `lay_animal` for any other animal. From then on the remains are a thing at a place, or a row of
//! `WorldState::strays` where nobody knows the place, and what becomes of them is a matter of the laws alone.
use crate::events::SimEvent;
use crate::state::{Stray, WorldState};
use std::collections::BTreeMap;
use we_contracts::animals::animals;
use we_contracts::items::ItemAt;
use we_contracts::keys::{SpecKey, SpeciesId};
use we_contracts::lump::{Lump, Sink, Was};
use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::time::Instant;

/// Spec of the remains of a person.
pub const BODY: &str = "body";
/// Spec of the remains of any other animal.
pub const CARCASS: &str = "carcass";
/// 0 C in kelvin: a living body keeps its heat in C.
pub(crate) const ZERO_C_K: f64 = 273.15;

/// An animal that died, as far as its matter goes.
#[derive(Clone, Debug, PartialEq)]
pub struct BeastDead {
    pub species: String,
    /// Mass at death, before anybody ate of it.
    pub kg: f64,
    /// Fat in it; None = the usual share of a beast (`Bodies.beast_fat`).
    pub fat_kg: Option<f64>,
    /// Of it, swallowed by who killed it.
    pub eaten_kg: f64,
    /// Temperature at death; None = not told, it takes that of its place.
    pub kelvin: Option<f64>,
    pub owner: Option<ActorId>,
    pub died: Instant,
}

/// Where an animal fell.
#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    At(ItemAt),
    /// Somewhere around this settlement.
    Site(SiteId),
}

/// Lays the body of a dead person down as matter, once. Nothing happens while he lives, while a scene holds him, or when
/// it was done. Returns the item, None for a stray.
pub fn lay(st: &mut WorldState, who: PersonId, at: Instant) -> Option<ItemId> {
    lay_down(st, who, at, &mut Vec::new())
}

/// `lay` for who keeps a list of events: the row of the remains, or the gap of a person without a body, goes to `out`.
/// He lies where he stood; at home when nobody ever placed him; whoever was under way or had left lies at no known
/// place.
pub(crate) fn lay_down(
    st: &mut WorldState,
    who: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Option<ItemId> {
    let me = ActorId::Person(who);
    let p = st.people.get(who)?;
    if p.core.alive || p.scene_held.is_some() {
        return None;
    }
    if p.ext.remains.is_some() || stray_of(st, who).is_some() {
        return remains_of(st, who);
    }
    let (site, home) = (p.core.site, p.ext.home);
    let road_to = p.ext.journey.as_ref().map(|j| j.to);
    let was = Was {
        species: p.core.species.map(|s| s.to_string()),
        person: Some(who),
    };
    let place = if road_to.is_some() {
        None
    } else {
        st.whereabouts
            .place_of(me)
            .or_else(|| home.filter(|_| st.whereabouts.spot_at(me, at).is_none()))
    };
    // The dead are no people of any place or road any more, also he whose body was never known.
    st.whereabouts.remove(me);
    let body = st.people.get_mut(who).and_then(|p| {
        p.ext.journey = None;
        p.body.take()
    });
    let Some(b) = body else {
        out.extend(st.gap("sim.remains.no_body", format!("{who:?}")));
        return None;
    };
    let r = &b.needs.reserves;
    let Some(mut lump) = Lump::of_body(
        r.kg,
        r.fat_kg,
        r.water_def_ml / 1000.0,
        Some(b.thermal.core_c + ZERO_C_K),
        at,
        was,
    ) else {
        out.extend(st.gap("sim.remains.matter", format!("{who:?}:{} kg", r.kg)));
        return None;
    };
    // He lies in what he wore.
    lump.shape.cover = we_body::thermal::CLO_R * b.clothing.clo.max(0.0);
    st.matter_out.came(Sink::Body, &lump.stuff);
    let item = match place {
        Some(holder) => put(
            st,
            lump,
            (ItemKind::Misc, BODY, ItemSize::Huge),
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder,
                pos: None,
            },
            None,
        ),
        None => {
            st.strays.push(Stray {
                site,
                road_to,
                lump,
            });
            None
        }
    };
    if let Some(p) = st.people.get_mut(who) {
        p.ext.remains = item;
    }
    out.push(SimEvent::Remains {
        who: Some(who),
        species: None,
        item,
        at,
    });
    item
}

/// Moves the body of a dead person, laid down where he was registered, to the open country of a settlement, where he
/// really fell. `evs`: the events of his death; their rows of the remains name no thing any more.
pub(crate) fn into_open(st: &mut WorldState, who: PersonId, site: SiteId, evs: &mut [SimEvent]) {
    let Some(id) = remains_of(st, who) else {
        return;
    };
    let Some(lump) = st.lift_item(id).and_then(|it| it.lump) else {
        return;
    };
    st.strays.push(Stray {
        site,
        road_to: None,
        lump,
    });
    if let Some(p) = st.people.get_mut(who) {
        p.ext.remains = None;
    }
    for e in evs {
        if let SimEvent::Remains {
            who: Some(w), item, ..
        } = e
        {
            if *w == who {
                *item = None;
            }
        }
    }
}

/// The one gate for the death of any animal: its matter comes into the world, less what its hunter swallowed, and lies
/// there from the hour of its death. Returns the item; None for a stray, for an animal without a mass, and when nothing
/// of it is left.
pub fn lay_animal(st: &mut WorldState, b: BeastDead, spot: Spot) -> Option<ItemId> {
    let fat_kg = b
        .fat_kg
        .unwrap_or_else(|| we_contracts::makeup::data().bodies.beast_fat * b.kg);
    let was = Was {
        species: Some(b.species),
        person: None,
    };
    let mut lump = Lump::of_body(b.kg, fat_kg, 0.0, b.kelvin, b.died, was)?;
    st.matter_out.came(Sink::Body, &lump.stuff);
    let size = size_of(&lump);
    if b.eaten_kg > 0.0 {
        let eaten = lump.take(share(b.eaten_kg, lump.kg()), &BTreeMap::new());
        st.matter_out.out(Sink::Eaten, &eaten.stuff);
    }
    if !(lump.kg() > 0.0) {
        return None;
    }
    match spot {
        Spot::At(at) => put(st, lump, (ItemKind::Food, CARCASS, size), at, b.owner),
        Spot::Site(site) => {
            st.strays.push(Stray {
                site,
                road_to: None,
                lump,
            });
            None
        }
    }
}

/// A new thing of this matter. The caller has booked the matter.
fn put(
    st: &mut WorldState,
    lump: Lump,
    (kind, spec, size): (ItemKind, &'static str, ItemSize),
    at: ItemAt,
    owner: Option<ActorId>,
) -> Option<ItemId> {
    // Both specs are fixed words that fit the grammar of a key.
    let key = SpecKey::new(spec).ok()?;
    let id = st
        .items
        .create(&mut st.ids, kind, key, lump.kg(), size, at, owner);
    if let Some(it) = st.items.get_mut(id) {
        it.grips = if matches!(size, ItemSize::Tiny | ItemSize::Small) {
            1
        } else {
            2
        };
        it.set_lump(lump);
    }
    Some(id)
}

/// The size class of a whole body: its length is what its volume (of the density of water) leaves to its width and
/// thickness.
fn size_of(l: &Lump) -> ItemSize {
    let s = &l.shape;
    let long = l.kg() / 1000.0 / (s.size_m * s.thick_m);
    ItemSize::of_largest_m(long.max(s.size_m)).unwrap_or(ItemSize::Huge)
}

/// `kg` of `whole` as a share of it, 0..=1.
fn share(kg: f64, whole: f64) -> f64 {
    if whole > 0.0 {
        (kg / whole).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// What a hunter swallowed of a dead person whose body is laid down.
pub(crate) fn eaten_of(st: &mut WorldState, who: PersonId, kg: f64) {
    if !(kg > 0.0) {
        return;
    }
    if let Some(item) = remains_of(st, who) {
        st.use_up(item, Some(kg), Sink::Eaten);
    } else if let Some(i) = stray_of(st, who) {
        let lump = &mut st.strays[i].lump;
        let eaten = lump.take(share(kg, lump.kg()), &BTreeMap::new());
        let gone = !(lump.kg() > 0.0);
        st.matter_out.out(Sink::Eaten, &eaten.stuff);
        if gone {
            st.strays.remove(i);
        }
    }
}

fn stray_of(st: &WorldState, who: PersonId) -> Option<usize> {
    st.strays
        .iter()
        .position(|s| s.lump.was.as_ref().is_some_and(|w| w.person == Some(who)))
}

/// The dead persons whose remains lie at a place, by id.
pub fn dead_at(st: &WorldState, place: PlaceId) -> Vec<(PersonId, ItemId)> {
    let mut out: Vec<(PersonId, ItemId)> = st
        .items
        .at_place(place)
        .into_iter()
        .filter_map(|it| {
            // A piece cut from a body names him too: the body is the thing he has as his remains.
            let who = it.lump.as_ref()?.was.as_ref()?.person?;
            (st.people.get(who)?.ext.remains == Some(it.id)).then_some((who, it.id))
        })
        .collect();
    out.sort();
    out
}

/// The thing the body of a dead person became, while there is something left of it.
pub fn remains_of(st: &WorldState, who: PersonId) -> Option<ItemId> {
    st.people
        .get(who)?
        .ext
        .remains
        .filter(|id| st.items.get(*id).is_some())
}

/// The name of a species in the table of animals, else its id as text.
pub(crate) fn species_name(seed: WorldSeed, id: Option<SpeciesId>) -> String {
    let Some(id) = id else {
        return "unknown".to_string();
    };
    animals()
        .keys()
        .find(|name| SpeciesId::of_fauna(seed, name.as_str()) == id)
        .cloned()
        .unwrap_or_else(|| id.to_string())
}
