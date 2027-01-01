//! \[NEW\] What the dead leave: matter like any other (`we_contracts::lump`). `lay` is the one gate for a dead person,
//! `lay_animal` for any other animal. From then on the remains are a thing at a place, or a row of
//! `WorldState::strays` where nobody knows the place, and what becomes of them is a matter of the laws alone.
use crate::events::SimEvent;
use crate::state::{Stray, WorldState};
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Bed, Blaze, Lump, Sink, Stay, Was};
use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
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
    /// Mass at death.
    pub kg: f64,
    /// Fat in it; None = that of a mean one of its kind (`AnimalCard::fat_part`).
    pub fat_kg: Option<f64>,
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
/// He waits for his rite from then on (`burial::due`).
pub fn lay(st: &mut WorldState, who: PersonId, at: Instant) -> Option<ItemId> {
    let known = remains_of(st, who).is_some();
    let item = lay_down(st, who, at, &mut Vec::new());
    if !known {
        crate::burial::due(st, who, at);
    }
    item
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
        crate::agents::where_at(st, who, at)
            .or_else(|| home.filter(|_| st.whereabouts.spot_at(me, at).is_none()))
    };
    // The dead are no people of any place or road any more, also he whose body was never known.
    st.whereabouts.remove(me);
    let died_of = crate::law::died_of(st, who);
    let body = st.people.get_mut(who).and_then(|p| {
        p.ext.died_of = died_of;
        p.ext.journey = None;
        p.body.take()
    });
    let Some(mut b) = body else {
        out.extend(st.gap("sim.remains.no_body", format!("{who:?}")));
        return None;
    };
    // The last he breathed and passed.
    let last = b.needs.reserves.take_book();
    crate::daily::give_back(st, &last, place, at);
    let (kg, fat_kg, dry_kg) = b.needs.reserves.dead_matter();
    let Some(mut lump) = Lump::of_body(
        kg,
        fat_kg,
        dry_kg,
        Some(b.thermal.core_c + ZERO_C_K),
        at,
        was,
    ) else {
        out.extend(st.gap("sim.remains.matter", format!("{who:?}:{kg} kg")));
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
            lie_astray(
                st,
                Stray {
                    site,
                    road_to,
                    lump,
                },
            );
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

/// The one gate for the death of any animal: its matter comes into the world and lies there from the
/// hour of its death. Returns the item; None for a stray and for an animal without a mass.
pub fn lay_animal(st: &mut WorldState, b: BeastDead, spot: Spot) -> Option<ItemId> {
    // What it was made of its card tells: every country of its planet that has the kind has the same one.
    let card = {
        let mut wild = st.sites.iter().filter_map(|(_, s)| s.wild.as_ref());
        wild.find_map(|w| w.fauna.get(&b.species)).map(|s| s.card)
    };
    let bodies = &we_contracts::makeup::data().bodies;
    let fat_kg = b
        .fat_kg
        .unwrap_or_else(|| card.map_or(bodies.beast_fat, |c| c.fat_part()) * b.kg);
    let lean = card.map_or_else(|| bodies.lean.clone(), |c| c.lean());
    let was = Was {
        species: Some(b.species),
        person: None,
    };
    let lump = Lump::of_lean(&lean, (b.kg, fat_kg, 0.0), b.kelvin, b.died, was)?;
    st.matter_out.came(Sink::Body, &lump.stuff);
    let size = size_of(&lump);
    match spot {
        Spot::At(at) => put(st, lump, (ItemKind::Food, CARCASS, size), at, b.owner),
        Spot::Site(site) => {
            lie_astray(
                st,
                Stray {
                    site,
                    road_to: None,
                    lump,
                },
            );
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

/// Remains at no known place, in the order of the deaths (then of the settlements and the dead): a fold comes to the deaths
/// of two settlements in the order of their midnights, the slices of an advance in that of the deaths.
fn lie_astray(st: &mut WorldState, s: Stray) {
    let key = |s: &Stray| {
        (
            s.lump.born,
            s.site,
            s.lump.was.as_ref().and_then(|w| w.person),
        )
    };
    let at = st.strays.partition_point(|x| key(x) <= key(&s));
    st.strays.insert(at, s);
}

fn stray_of(st: &WorldState, who: PersonId) -> Option<usize> {
    st.strays
        .iter()
        .position(|s| s.lump.was.as_ref().is_some_and(|w| w.person == Some(who)))
}

/// \[NEW\] A place of a settlement as far as matter goes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct KnownPlace {
    pub site: SiteId,
    pub indoors: bool,
    pub wet: bool,
}

/// The places every settlement has, by key: whether under a roof, whether in water.
const FIXED: [(&str, bool, bool); 6] = [
    ("street", false, false),
    ("market", false, false),
    ("field", false, false),
    ("water", false, true),
    (crate::soil::WILD, false, false),
    (crate::law::GUARD_KEY, true, false),
];

/// Whether people of this trade work under a roof. An unknown trade does.
fn roofed(occupation: &str) -> bool {
    use we_mind::mind::occupations::{occupation as row, Workplace};
    !matches!(
        row(occupation).map(|r| r.workplace),
        Some(Workplace::Field | Workplace::Water | Workplace::Road | Workplace::Wild)
    )
}

/// \[NEW\] What a place is when no place graph is at hand: a house of the register, one of the places every settlement
/// has, a workplace, or somebody's home. None: no settlement has it.
pub fn place_kind(st: &WorldState, place: PlaceId) -> Option<KnownPlace> {
    let known = |site, indoors, wet| KnownPlace { site, indoors, wet };
    let house = st.sites.iter().find(|(_, s)| s.houses.contains_key(&place));
    if let Some((site, _)) = house {
        return Some(known(site, true, false));
    }
    for (site, _) in st.sites.iter() {
        for (key, indoors, wet) in FIXED {
            if crate::hazards::place_id(st.seed, site, key) == place {
                return Some(known(site, indoors, wet));
            }
        }
    }
    let on_street = |s: &SiteId| crate::homes::stretch_at(st, *s, place).is_some();
    if let Some(site) = st.sites.keys().find(on_street) {
        return Some(known(site, false, false));
    }
    for (_, p) in st.people.iter() {
        let left = p.ext.left.as_ref();
        if p.ext.home == Some(place) {
            return Some(known(p.core.site, true, false));
        }
        if left.is_some_and(|l| l.home == Some(place)) {
            return Some(known(p.home_site(), true, false));
        }
        let jobs = [
            p.econ.job.as_ref().map(|j| (p.core.site, j)),
            left.and_then(|l| Some((l.site, l.job.as_ref()?))),
        ];
        for (site, job) in jobs.into_iter().flatten() {
            if job.place == Some(place) {
                return Some(known(site, roofed(&job.occupation), false));
            }
        }
    }
    for (site, _) in st.sites.iter() {
        for row in we_mind::mind::occupations::OCCUPATIONS {
            if crate::hazards::place_id(st.seed, site, &format!("work.{}", row.id)) == place {
                return Some(known(site, roofed(row.id), false));
            }
        }
    }
    None
}

/// Where a thing lies at `at`. What somebody carries lies where he is, and in the open while he is under way.
pub(crate) fn lies(st: &WorldState, item: ItemId, at: Instant) -> Option<KnownPlace> {
    let holder = match st.items.root(&st.items.get(item)?.at)? {
        ItemAt::Place { holder, .. } => return place_kind(st, *holder),
        ItemAt::Person { holder, .. } => *holder,
        ItemAt::In { .. } => return None,
    };
    if let Some(place) = crate::agents::actor_at(st, holder, at) {
        return place_kind(st, place);
    }
    let site = match holder {
        ActorId::Person(p) => st.people.get(p)?.core.site,
        ActorId::Creature(c) => st.creatures.get(c)?.site,
    };
    Some(KnownPlace {
        site,
        indoors: false,
        wet: false,
    })
}

/// A thing and all that is in it, from the outside in.
pub(crate) fn with_contents(st: &WorldState, item: ItemId) -> Vec<ItemId> {
    let mut out = vec![item];
    let mut k = 0;
    while let Some(id) = out.get(k).copied() {
        for i in st.items.inside(id) {
            if !out.contains(&i.id) {
                out.push(i.id);
            }
        }
        k += 1;
    }
    out
}

/// Writes into the matter of a thing that is moved or bedded otherwise at `at`, and of all that is in it, where it lay
/// until then (`was`, from `lies`). Nobody worked out what became of it there; the laws do that when it is next asked for.
/// What was brought to `at` before needs no such row, nor (`moved`: it lies at its new place already) what lies as it lay.
/// It is also what ends a stay in a fire.
pub(crate) fn note_stay(
    st: &mut WorldState,
    item: ItemId,
    was: Option<KnownPlace>,
    moved: bool,
    at: Instant,
) -> Option<SimEvent> {
    let as_it_lay = moved && was == lies(st, item, at);
    let mut unknown = false;
    for id in with_contents(st, item) {
        let Some(l) = st.items.get_mut(id).and_then(|it| it.lump.as_mut()) else {
            continue;
        };
        // Taken out of a fire that was still to burn, it lay there up to now and no longer, wherever that is.
        if let Some(mut fire) = l.past.iter().find(|s| s.until > at).cloned() {
            fire.until = at;
            l.stayed(fire);
            continue;
        }
        if l.aged_to >= at || (as_it_lay && l.bed == Bed::Open) {
            continue;
        }
        match was {
            Some(k) => l.stayed(Stay {
                until: at,
                site: k.site,
                indoors: k.indoors,
                wet: k.wet,
                bed: l.bed,
                fire: None,
            }),
            None => unknown = true,
        }
    }
    if unknown {
        st.gap("sim.remains.no_spot", format!("{item:?}"))
    } else {
        None
    }
}

/// The same for what is about to be moved or bedded otherwise: up to `at` it lay where it lies.
fn note_here(st: &mut WorldState, item: ItemId, at: Instant) {
    let here = lies(st, item, at);
    note_stay(st, item, here, false, at);
}

/// Writes a stay in a fire. The fuel of one that the matter does not take stays on the ground.
fn note_fire(st: &mut WorldState, item: ItemId, stay: Stay) {
    let fuel = match &stay.fire {
        Some(Blaze::Pyre { fuel }) => Some(fuel.stuff.clone()),
        Some(Blaze::Room) | None => None,
    };
    let Some(l) = st.items.get_mut(item).and_then(|it| it.lump.as_mut()) else {
        return;
    };
    let before = l.fuel_in_stays().count();
    l.stayed(stay);
    let taken = l.fuel_in_stays().count() > before;
    if let Some(fuel) = fuel.filter(|_| !taken) {
        let place = st.place_of_item(item);
        st.to_ground(place, &fuel);
    }
}

/// \[NEW\] Moves matter without the laws: the thing lay where it is up to `at`, and lies in `bed` at `to` from then on.
/// What became of it on the way is worked out when somebody asks. `fire`: what it lies in from `at` on, up to that instant;
/// the caller has booked its fuel. False, and nothing is done, for an unknown thing or place.
pub fn shift(
    st: &mut WorldState,
    item: ItemId,
    to: PlaceId,
    bed: Bed,
    fire: Option<(Blaze, Instant)>,
    at: Instant,
) -> bool {
    let Some(new) = place_kind(st, to).filter(|_| st.items.get(item).is_some()) else {
        return false;
    };
    note_here(st, item, at);
    if let Some(it) = st.items.get_mut(item) {
        it.at = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: to,
            pos: None,
        };
        it.hidden = bed != Bed::Open;
        if let Some(l) = it.lump.as_mut() {
            l.bed = bed;
        }
    }
    if let Some((blaze, until)) = fire {
        let stay = Stay {
            until,
            site: new.site,
            indoors: new.indoors,
            wet: new.wet,
            bed,
            fire: Some(blaze),
        };
        note_fire(st, item, stay);
    }
    true
}

/// \[NEW\] The room burns from `from` to `until`: everything there that is matter, also inside another thing, lies in that
/// fire. What is under the ground or under stones does not. `known`: what the place graph says of the place, for the rooms
/// of a home that stand in no register (`place_kind`). Returns what burns.
pub(crate) fn in_fire(
    st: &mut WorldState,
    place: PlaceId,
    known: Option<KnownPlace>,
    from: Instant,
    until: Instant,
) -> Vec<ItemId> {
    let covered = |it: &we_contracts::items::Item| {
        it.hidden && it.lump.as_ref().is_some_and(|l| l.bed != Bed::Open)
    };
    let tops: Vec<ItemId> = st
        .items
        .at_place(place)
        .into_iter()
        .filter(|it| !covered(it))
        .map(|it| it.id)
        .collect();
    let mut out = Vec::new();
    // The houses of the townspeople without a name are in no register, and nothing that is followed lies in them.
    if tops.is_empty() {
        return out;
    }
    let Some(k) = place_kind(st, place).or(known) else {
        st.gap("sim.remains.no_spot", format!("{place:?}"));
        return out;
    };
    for top in tops {
        note_here(st, top, from);
        for id in with_contents(st, top) {
            let Some(bed) = st
                .items
                .get(id)
                .and_then(|it| it.lump.as_ref())
                .map(|l| l.bed)
            else {
                continue;
            };
            let stay = Stay {
                until,
                site: k.site,
                indoors: k.indoors,
                wet: k.wet,
                bed,
                fire: Some(Blaze::Room),
            };
            note_fire(st, id, stay);
            out.push(id);
        }
    }
    out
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
