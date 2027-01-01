//! \[NEW\] The things of a home: its pile of firewood, its vessels, blankets and cloth. A home gets them when a
//! household moves in new (`furnish_new`); after that the household keeps them up day by day (`keep_up`): it gathers
//! wood with its own hands and buys the rest from the store of the settlement (`wares`). Whatever is burnt leaves the pile
//! here (`take_fuel`), for warmth and for cooking alike.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::household::{pay_from_purse, purse_head};
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use crate::{hazards, wares};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, Party};
use we_contracts::items::{Item, ItemAt, Made};
use we_contracts::keys::SpecKey;
use we_contracts::lump::{Lump, Shape, Sink, Stuff};
use we_contracts::makeup;
use we_contracts::scales::{ItemKind, ItemSize, ItemState, PlaceSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay};
use we_core::units::Money;
use we_environ::consts::anthro::ADULT_HEIGHT_M;
use we_environ::dwelling::{build_dwelling, Build, DwellingClimate, HousingClass};
use we_environ::hearth_house::{firewood_for_heat_kg, heat_need_j};
use we_environ::stock::{cook_eff, hearth_kind, household_stock, COOK_J_PERSON_DAY, NEEDS_DAY_S};
use we_mind::person::money::{good, goods};
use we_mind::person::trades;

pub const FIREWOOD: &str = "firewood";
/// What burns to ash in wood; the rest goes into the air.
const ASH: [&str; 2] = ["bone_mineral", "salt"];
/// A pile lasts so many local days of the season: longer than the month nobody lives day by day \[unverified\].
const PILE_DAYS: f64 = 40.0;
/// Wood for the meals of so many local days nobody burns for warmth \[unverified\].
const COOK_KEPT_DAYS: f64 = 2.0;
/// A grown person gathers wood so long in 24 h, s; twice as long when the pile is half gone \[unverified\].
const GATHER_S: f64 = 7200.0;
/// Fallen wood one brings home in an hour, kg: that of the act of gathering brushwood (land_forage.json).
const GATHER_KG_H: f64 = 14.0;
/// Who is so old gathers wood, human years \[unverified\].
const GATHER_AGE_Y: f64 = 12.0;
/// The household looks through its things every so many days \[unverified\].
const MEND_DAYS: i64 = 10;
/// Bandages at hand: a healer's, another's \[unverified\].
const HEALER_BANDAGES: u32 = 5;
const OWN_BANDAGES: u32 = 1;
/// Water in the vessels of a new home, C \[unverified\].
const WATER_C: f64 = 12.0;
/// Less wood than this is no pile, kg.
const CRUMBS_KG: f64 = 0.05;

// ---------------------------------------------------------------------------------------------- the pile

fn pile(st: &WorldState, home: PlaceId) -> Option<ItemId> {
    let id = *st.piles.get(&home)?;
    st.items
        .get(id)
        .filter(|it| {
            it.spec.as_str() == FIREWOOD
                && matches!(&it.at, ItemAt::Place { holder, .. } if *holder == home)
        })
        .map(|it| it.id)
}

/// The firewood of a home, kg.
pub fn fuel_kg(st: &WorldState, home: PlaceId) -> f64 {
    pile(st, home)
        .and_then(|id| st.items.get(id))
        .map_or(0.0, |it| it.mass_kg)
}

/// Takes firewood off the pile of a home, at most what is there. It is moved out, not booked as gone: who burns it
/// books what becomes of it.
pub fn take_fuel(st: &mut WorldState, home: PlaceId, kg: f64, at: Instant) -> Option<Lump> {
    if !(kg > 0.0) {
        return None;
    }
    let id = pile(st, home)?;
    crate::effects::fill(st, id, at);
    let it = st.items.get_mut(id)?;
    if it.mass_kg - kg <= CRUMBS_KG {
        st.piles.remove(&home);
        return st.lift_item(id)?.lump;
    }
    let mut lump = it.lump.take()?;
    let past = std::mem::take(&mut lump.past);
    let part = lump.take(kg / lump.kg(), &BTreeMap::new());
    lump.past = past;
    stacked(&mut lump);
    it.set_lump(lump);
    Some(part)
}

/// Two lots of wood are poured together at one instant. What the air did to a pile since it was last looked at is left out,
/// and the fuel of a fire it lay in stays on the ground.
fn brought_to(st: &mut WorldState, home: PlaceId, lump: &mut Lump, at: Instant) {
    for fuel in lump.fuel_in_stays() {
        st.to_ground(Some(home), &fuel.stuff);
    }
    lump.past.clear();
    lump.aged_to = at;
}

/// Lays firewood on the pile of a home; a new pile belongs to `owner`.
pub fn give_fuel(
    st: &mut WorldState,
    home: PlaceId,
    owner: Option<ActorId>,
    mut left: Lump,
    at: Instant,
) {
    if !(left.kg() > 0.0) {
        return;
    }
    if let Some(id) = pile(st, home) {
        crate::effects::fill(st, id, at);
        let there = st.items.get(id).and_then(|it| it.lump.clone());
        if let Some(mut lump) = there {
            let to = at.max(lump.aged_to).max(left.aged_to);
            brought_to(st, home, &mut lump, to);
            brought_to(st, home, &mut left, to);
            lump.pour(left);
            stacked(&mut lump);
            if let Some(it) = st.items.get_mut(id) {
                it.set_lump(lump);
                it.size = pile_size(it.mass_kg);
            }
            return;
        }
    }
    let Ok(spec) = SpecKey::new(FIREWOOD) else {
        st.to_ground(Some(home), &left.stuff);
        return;
    };
    let id = st.items.create(
        &mut st.ids,
        ItemKind::Misc,
        spec,
        left.kg(),
        pile_size(left.kg()),
        at_home(home),
        owner,
    );
    if let Some(it) = st.items.get_mut(id) {
        let mut lump = left;
        stacked(&mut lump);
        it.set_lump(lump);
    }
    st.piles.insert(home, id);
}

/// Books what burnt at a place: the ash falls to the ground, the rest goes into the air.
pub fn to_ash(st: &mut WorldState, place: Option<PlaceId>, stuff: &Stuff) {
    let (ash, air): (Stuff, Stuff) = stuff
        .iter()
        .map(|(k, g)| (k.clone(), *g))
        .partition(|(k, _)| ASH.contains(&k.as_str()));
    st.to_ground(place, &ash);
    st.matter_out.out(Sink::Air, &air);
}

/// Wood out of the woods around a site: as much as stands there, at most so much.
pub(crate) fn gather(st: &mut WorldState, site: SiteId, kg: f64, at: Instant) -> Option<Lump> {
    let got = crate::woods::fell(st, site, kg);
    grown_wood(st, got, at).filter(|_| got > 0.0)
}

/// Wood that was felled already (`woods::fell`) becomes matter, booked.
pub(crate) fn grown_wood(st: &mut WorldState, kg: f64, at: Instant) -> Option<Lump> {
    let lump = Lump::of_spec(FIREWOOD, kg, None, at)?;
    st.matter_out.came(Sink::Grown, &lump.stuff);
    Some(lump)
}

fn stacked(lump: &mut Lump) {
    if let Some(row) = makeup::of(FIREWOOD) {
        if let Some(stick) = row.stick_m {
            lump.shape = Shape::stack(lump.kg(), stick, row.inner_k);
        }
    }
}

fn pile_size(kg: f64) -> ItemSize {
    if kg >= 20.0 {
        ItemSize::Huge
    } else {
        ItemSize::Large
    }
}

fn at_home(home: PlaceId) -> ItemAt {
    ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: home,
        pos: None,
    }
}

// ---------------------------------------------------------------------------------------------- how much wood

/// Firewood that cooks food of so many kcal on the hearth of a site, kg: the cooking need of a day goes with the food of
/// a day. None = no wood is burnt here (gas).
pub(crate) fn cook_fuel_kg(st: &WorldState, site: SiteId, kcal: f64) -> Option<f64> {
    let hearth = hearth_kind(st.sites.get(site)?.tech)?;
    let days = kcal
        / we_body::needs::plate_kcal()
        / we_body::needs::plates_in(we_body::needs::EARTH_DAY_MIN);
    firewood_for_heat_kg(COOK_J_PERSON_DAY * days.max(0.0), cook_eff(hearth)).ok()
}

/// Firewood that cooks the meals of so many people for a local day of a site, kg. None = no wood is burnt here.
fn cook_day_kg(st: &WorldState, site: SiteId, people: usize) -> Option<f64> {
    let s = st.sites.get(site)?;
    let cook = COOK_J_PERSON_DAY * (s.local_day.len.as_seconds_f64() / NEEDS_DAY_S) * people as f64;
    firewood_for_heat_kg(cook, cook_eff(hearth_kind(s.tech)?)).ok()
}

/// What a home of so many people burns for warmth of its pile at most, kg: the wood of the next meals stays.
pub(crate) fn spare_fuel_kg(st: &WorldState, site: SiteId, home: PlaceId, people: usize) -> f64 {
    let kept = cook_day_kg(st, site, people).unwrap_or(0.0) * COOK_KEPT_DAYS;
    (fuel_kg(st, home) - kept).max(0.0)
}

/// Firewood a home needs for a local day at the air of its season, kg: for warmth and for cooking. The season is told
/// by the day itself and by how cold it gets here: who has a mild autumn still lays in for the winter. None = no hearth.
fn need_day_kg(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    home: PlaceId,
    people: usize,
    at: Instant,
) -> Option<f64> {
    let s = st.sites.get(site)?;
    let day_s = s.local_day.len.as_seconds_f64();
    let cook = cook_day_kg(st, site, people)?;
    let today = crate::sky::day_air(or, s.lat, s.lon, s.day_min(), at);
    let cold = s.hazard_site.as_ref().map(|h| h.t_cold_c);
    let air = match (today, cold) {
        (Some(t), Some(c)) => Some(t.min(0.5 * (t + c))),
        (t, c) => t.or(c),
    };
    let warm = air
        .zip(crate::air::home_heat(st, or, site, home))
        .and_then(|(air, h)| {
            let heat = heat_need_j(h.loss_w_k, h.keep_c, air, day_s).ok()?;
            firewood_for_heat_kg(heat, h.share).ok()
        })
        .unwrap_or(0.0);
    Some(cook + warm)
}

// ---------------------------------------------------------------------------------------------- the household

/// The homes of a site with who lives in them, in id order.
pub(crate) fn homes(st: &WorldState, site: SiteId) -> BTreeMap<PlaceId, Vec<PersonId>> {
    let mut out: BTreeMap<PlaceId, Vec<PersonId>> = BTreeMap::new();
    for (id, p) in st.people.living() {
        if let Some(home) = p.ext.home.filter(|_| p.core.alive && p.is_at(site)) {
            out.entry(home).or_default().push(id);
        }
    }
    out
}

/// Who keeps the purse of a home.
fn head_of(st: &WorldState, people: &[PersonId]) -> Option<PersonId> {
    let first = *people.first()?;
    people
        .iter()
        .copied()
        .find(|p| purse_head(st, *p).is_none())
        .or_else(|| purse_head(st, first))
        .or(Some(first))
}

/// \[NEW\] The height of a grown one of the people who live here, m: that of his kind, by what his body grows to. The mean
/// human where nobody has a body.
fn grown_m(st: &WorldState, people: &[PersonId]) -> f64 {
    let bodies = people
        .iter()
        .filter_map(|p| st.people.get(*p)?.body.as_ref());
    let grown = bodies.map(|b| {
        let pop = &b.profile.pop;
        ADULT_HEIGHT_M * pop.height_k * we_core::math::cbrt(pop.mass_k)
    });
    grown.reduce(f64::max).unwrap_or(ADULT_HEIGHT_M)
}

/// \[NEW\] The country the houses of a site are built for.
pub(crate) fn country_of(s: &crate::state::SiteState) -> DwellingClimate {
    s.hazard_site
        .as_ref()
        .map_or_else(DwellingClimate::default, |h| DwellingClimate {
            t_mean_c: Some(h.t_mean_c),
            t_cold_c: Some(h.t_cold_c),
            precip_mm: Some(h.precip_mm),
            biome: Some(h.biome),
            slope_deg: Some(h.slope_deg),
        })
}

/// \[NEW\] What tells the house of these people from another house of their site.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct HouseFor {
    flat: bool,
    heads: usize,
    grown_m: f64,
}

/// \[NEW\] The house these people ask for. None: nobody knows the site.
pub(crate) fn house_for(st: &WorldState, site: SiteId, people: &[PersonId]) -> Option<HouseFor> {
    let s = st.sites.get(site)?;
    let first = people.first().and_then(|p| st.people.get(*p));
    Some(HouseFor {
        flat: first
            .and_then(|p| p.ext.address.as_ref())
            .map_or(s.town(), |a| a.flat.is_some()),
        heads: people.len(),
        grown_m: grown_m(st, people),
    })
}

/// \[NEW\] The house these people live in. The grown build it for the grown of their kind, so a child lowers no ceiling, and
/// the house is as high as before when the tallest of them moves out or dies.
pub fn build_of(st: &WorldState, site: SiteId, people: &[PersonId]) -> Option<Build> {
    let s = st.sites.get(site)?;
    let house = house_for(st, site, people)?;
    Some(build_dwelling(
        if house.flat {
            HousingClass::Flat
        } else {
            HousingClass::House
        },
        s.tech,
        &country_of(s),
        house.heads as u32,
        Some(u32::try_from(s.population).unwrap_or(u32::MAX)),
        house.grown_m,
    ))
}

/// \[NEW\] Whether a thing still counts as one somebody has: what is broken or used up serves nobody, and he needs another.
fn serves(it: &Item) -> bool {
    it.state != ItemState::Broken
}

/// How many things of each spec that still serve lie at each of these homes, and the wood that lies there.
fn lying(
    st: &WorldState,
    homes: &BTreeMap<PlaceId, Vec<PersonId>>,
) -> (BTreeMap<(PlaceId, SpecKey), u32>, Vec<(PlaceId, ItemId)>) {
    let (mut count, mut wood) = (BTreeMap::new(), Vec::new());
    for it in st.items.iter() {
        let ItemAt::Place { holder, .. } = &it.at else {
            continue;
        };
        let Some(people) = homes.get(holder) else {
            continue;
        };
        *count.entry((*holder, it.spec.clone())).or_default() += u32::from(serves(it));
        let own = it
            .owner
            .is_none_or(|o| o.person().is_some_and(|p| people.contains(&p)));
        // Wood that burns, or whose stays in a fire nobody worked out yet, is left where it is.
        let still = it
            .lump
            .as_ref()
            .is_none_or(|l| l.alight == 0.0 && l.past.is_empty());
        if it.spec.as_str() == FIREWOOD && own && still {
            wood.push((*holder, it.id));
        }
    }
    (count, wood)
}

/// Wood that was laid down at a home goes on its pile.
fn heap_up(st: &mut WorldState, wood: &[(PlaceId, ItemId)], at: Instant) {
    for (home, id) in wood {
        match pile(st, *home) {
            None => {
                st.piles.insert(*home, *id);
            }
            Some(p) if p != *id => {
                crate::effects::fill(st, *id, at);
                if let Some(lump) = st.lift_item(*id).and_then(|it| it.lump) {
                    give_fuel(st, *home, None, lump, at);
                }
            }
            Some(_) => {}
        }
    }
}

/// A new thing at a home, with its matter when its spec has any.
fn lay(
    st: &mut WorldState,
    home: PlaceId,
    spec: &SpecKey,
    (kind, mass_kg, size): (ItemKind, f64, ItemSize),
    owner: Option<ActorId>,
    at: Instant,
) -> ItemId {
    let id = st.items.create(
        &mut st.ids,
        kind,
        spec.clone(),
        mass_kg,
        size,
        at_home(home),
        owner,
    );
    crate::effects::fill(st, id, at);
    id
}

/// Lays pieces of a ware that was bought at the home of who paid, or where he stands when he has them with him
/// (`with_him`) or has no home. Firewood goes on a pile.
pub(crate) fn bring_home(
    st: &mut WorldState,
    who: PersonId,
    spec: &str,
    (count, made): (u32, Vec<Option<Made>>),
    with_him: bool,
    at: Instant,
) -> bool {
    let (Some(row), Ok(key)) = (trades::ware(spec), SpecKey::new(spec)) else {
        return false;
    };
    let Some(place) = st
        .people
        .get(who)
        .and_then(|p| p.ext.home)
        .filter(|_| !with_him)
        .or_else(|| crate::agents::where_at(st, who, at))
    else {
        return false;
    };
    let owner = Some(ActorId::Person(purse_head(st, who).unwrap_or(who)));
    if spec == FIREWOOD {
        if let Some(lump) = grown_wood(st, row.unit_kg * f64::from(count), at) {
            give_fuel(st, place, owner, lump, at);
        }
        return true;
    }
    let vessel = we_space::items::capacity_l(spec).is_some() || spec == "sack";
    let kind = if vessel {
        ItemKind::Container
    } else {
        ItemKind::Misc
    };
    let size = if row.unit_kg >= 3.0 {
        ItemSize::Large
    } else {
        ItemSize::Medium
    };
    let mut made = made.into_iter();
    for _ in 0..count {
        let id = lay(st, place, &key, (kind, row.unit_kg, size), owner, at);
        if let Some(it) = st.items.get_mut(id) {
            it.made = made.next().flatten();
        }
    }
    true
}

/// The homes of new households (`PlanExt::furnish`) get what a household has, and the pile of their season: the
/// matter comes out of the stores of the country. Once for a household; what lies there already is not laid twice.
pub fn furnish_new(st: &mut WorldState, or: &WorldOracles, at: Instant) {
    let new: Vec<(PersonId, SiteId, PlaceId)> = st
        .people
        .living()
        .filter(|(_, p)| p.ext.furnish && p.core.alive && !p.on_road())
        .filter_map(|(id, p)| Some((id, p.core.site, p.ext.home?)))
        .collect();
    let sites: BTreeSet<SiteId> = new.iter().map(|n| n.1).collect();
    for site in sites {
        let homes = homes(st, site);
        let (have, wood) = lying(st, &homes);
        heap_up(st, &wood, at);
        crate::woods::grow(st, site, at);
        let fire = wares::fire_burns(st, or, site, at);
        let mut seen = BTreeSet::new();
        for (head, _, home) in new.iter().filter(|n| n.1 == site) {
            if let Some(p) = st.people.get_mut(*head) {
                p.ext.furnish = false;
            }
            let Some(people) = homes.get(home).filter(|_| seen.insert(*home)) else {
                continue;
            };
            let owner = Some(ActorId::Person(*head));
            let build = build_of(st, site, people);
            if let Some(b) = &build {
                stands_there(st, site, *home, b, at);
            }
            let stock =
                build.and_then(|b| household_stock(&b, people.len() as u32, Some(*head)).ok());
            for row in stock.into_iter().flatten() {
                let had = have.get(&(*home, row.spec.clone())).copied().unwrap_or(0);
                for _ in had..row.count {
                    // What the country has no wood or fuel for the home does without.
                    // What a trade makes was made by the masters of the settlement.
                    let masters = crate::trade::known(st, site)
                        && trades::ware(row.spec.as_str())
                            .is_some_and(|_| row.spec.as_str() != FIREWOOD);
                    let won = if masters {
                        crate::trade::take_ware(st, site, &row.spec, row.mass_kg, false)
                    } else {
                        let from = crate::raw::Inputs::Country;
                        crate::raw::win(st, site, &row.spec, row.mass_kg, from, at)
                    };
                    if won < 0.5 * row.mass_kg {
                        break;
                    }
                    let as_made = (row.kind, row.mass_kg, row.size);
                    let id = lay(st, *home, &row.spec, as_made, owner, at);
                    if let Some(l) = row.water_l.filter(|l| *l > 0.0) {
                        let _ = crate::vessel::pour_in(st, id, l, WATER_C, false);
                    }
                }
            }
            if fire {
                let need = need_day_kg(st, or, site, *home, people.len(), at).unwrap_or(0.0);
                let lack = need * PILE_DAYS - fuel_kg(st, *home);
                if let Some(lump) = Some(lack).filter(|k| *k > 0.0) {
                    if let Some(lump) = gather(st, site, lump, at) {
                        give_fuel(st, *home, owner, lump, at);
                    }
                }
            }
        }
    }
}

/// The housekeeping of the homes of a site up to the day `ended`: the pile grows towards that of the season, and what
/// was lost is bought again. `watched`: on that day people acted, so who is driven from outside looks after himself. Once
/// for a day, whatever way the days go by: it counts the days since the last call, so a site that comes back from the
/// Statistical tier has the pile of its season again. What was burnt in that time was gathered in it too: neither is told.
pub(crate) fn keep_up(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    ended: LocalDay,
    at: Instant,
    watched: bool,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(s) = st.sites.get(site).filter(|s| s.lod != Lod::Statistical) else {
        return out;
    };
    let days = match s.wares.kept {
        Some(d) if d >= ended => return out,
        Some(d) => ended.0 - d.0,
        None => 1,
    };
    let homes: BTreeMap<PlaceId, Vec<PersonId>> = homes(st, site)
        .into_iter()
        .filter(|(home, _)| !hazards::place_ruined(st, site, *home))
        .collect();
    let (have, wood) = lying(st, &homes);
    heap_up(st, &wood, at);
    let fire = wares::fire_burns(st, or, site, at);
    let look = days >= MEND_DAYS || ended.0.rem_euclid(MEND_DAYS) == 0;
    for home in crate::fabric::homes_of(st, site) {
        if look || homes.contains_key(&home) {
            crate::fabric::rot(st, home, at);
        }
    }
    for (home, people) in &homes {
        // Who moved here lives in a house that stood here before.
        if !st.fabrics.contains_key(home) {
            if let Some(b) = build_of(st, site, people) {
                stands_there(st, site, *home, &b, at);
            }
        }
        let hours = hand_hours(st, or, site, people, days as f64, at, watched);
        // The roof over them comes first, but no more than half of their time.
        let mended = crate::fabric::mend(st, *home, 0.5 * hours, at);
        if fire {
            lay_in_wood(st, or, site, *home, people, (hours, mended), at, &mut out);
        }
        let own = watched && people.iter().any(|p| driven(st, *p));
        if look && !own {
            buy_again(st, or, site, *home, people, &have, at, &mut out);
        }
    }
    if let Some(s) = st.sites.get_mut(site) {
        s.wares.kept = Some(ended);
    }
    for home in crate::fabric::falling(st, site) {
        out.extend(hazards::rotten_falls(st, or, site, home, ended, at));
    }
    out
}

/// A home comes into sight with its matter (`fabric::raise`); what its country had too little of is a gap.
fn stands_there(st: &mut WorldState, site: SiteId, home: PlaceId, b: &Build, at: Instant) {
    for (part, kg) in crate::fabric::raise(st, site, home, b, at) {
        let about = format!("{home:?}: {kg:.0} kg of {part:?} too little for the house");
        let _ = st.gap("sim.home.land", about);
    }
}

/// The hours the hands of a home have in so many days to bring in what it burns and to mend it.
fn hand_hours(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    people: &[PersonId],
    days: f64,
    at: Instant,
    watched: bool,
) -> f64 {
    let hands = people
        .iter()
        .filter(|p| !(watched && driven(st, **p)))
        .filter_map(|p| st.people.get(*p))
        .filter(|p| crate::life::human_age(or, &p.core, at) >= GATHER_AGE_Y)
        .count();
    let day_s = st
        .sites
        .get(site)
        .map_or(NEEDS_DAY_S, |s| s.local_day.len.as_seconds_f64());
    hands as f64 * GATHER_S * (day_s / NEEDS_DAY_S) * days / 3600.0
}

/// A settlement that came back from the Statistical tier: its store and its homes are seen to up to the last day that has
/// ended, when no day was left to live for it.
pub fn come_back(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let clock = st.sites.get(site).map(|s| s.clock(st.epoch));
    let Some(today) = clock.map(|c| c.local(at).day) else {
        return Vec::new();
    };
    let ended = LocalDay(today.0 - 1);
    wares::fill(st, or, site, ended, at);
    keep_up(st, or, site, ended, at, false)
}

pub(crate) fn driven(st: &WorldState, who: PersonId) -> bool {
    st.people
        .get(who)
        .is_some_and(|p| matches!(p.control, ControlKind::External(_)))
}

fn lay_in_wood(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    home: PlaceId,
    people: &[PersonId],
    (hours, spent): (f64, f64),
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    let (Some(need), Some(head)) = (
        need_day_kg(st, or, site, home, people.len(), at),
        head_of(st, people),
    ) else {
        return;
    };
    let (goal, have) = (need * PILE_DAYS, fuel_kg(st, home));
    if have >= goal {
        return;
    }
    let long = if have < 0.5 * goal { 2.0 } else { 1.0 };
    let hours = (hours * long - spent).max(0.0);
    let owner = Some(ActorId::Person(head));
    let kg = (hours * GATHER_KG_H).min(goal - have);
    if let Some(lump) = Some(kg).filter(|k| *k > 0.0) {
        if let Some(lump) = gather(st, site, lump, at) {
            give_fuel(st, home, owner, lump, at);
        }
    }
    let lack = 0.5 * goal - fuel_kg(st, home);
    if let Some(row) = trades::ware(FIREWOOD).filter(|_| lack > 0.0) {
        let n = (lack / row.unit_kg).ceil().min(f64::from(u32::MAX)) as u32;
        buy(st, or, site, head, FIREWOOD, n, at, out);
    }
}

/// A household buys up to so many pieces of a ware, as far as the shop and half its means go (`prices::Counter`); where
/// there is no coin, all the work it is not paid for yet. The things come home.
fn buy(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    payer: PersonId,
    spec: &str,
    count: u32,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    let there = wares::on_sale(st, site, spec).min(count);
    let counter = crate::prices::Counter::of(st, or, site, payer, at).filter(|_| there > 0);
    let Some(counter) = counter else {
        return;
    };
    let prices = counter.prices;
    let cash = if counter.coinless {
        counter.means()
    } else {
        counter.means() / 2
    };
    let price = |n: u32| trades::ware_price(spec, n, prices).map_or(i64::MAX, |m| m.0);
    // The price goes up with the count: the most he can pay for.
    let (mut low, mut high) = (0u32, there);
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        if price(mid) <= cash {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == 0 {
        return;
    }
    let me = Party::Person(payer);
    let (mut fx, worked) = counter.pay(st, payer, &[Money(price(low))]);
    let at_home = trades::ware(spec).is_some_and(|w| w.at_home);
    if !at_home {
        fx.push(Effect::Thing {
            from: Party::World,
            to: me,
            good: good(spec),
            count: low as i32,
        });
    }
    let fx = pay_from_purse(st, payer, fx);
    match apply_effects(st, or, &fx, None, at) {
        Ok(ev) => {
            out.extend(ev);
            crate::prices::settle(st, &worked);
            let made = wares::take_made(st, site, spec, low);
            if at_home {
                bring_home(st, payer, spec, (low, made), false, at);
            } else {
                crate::gear::sign(st, payer, spec, made);
            }
        }
        Err(e) => out.extend(st.gap("sim.home.purchase", format!("{payer:?}:{e}"))),
    }
}

/// What a household lost of its things, or never had for a new member, it buys; and the bandages it used up.
fn buy_again(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    home: PlaceId,
    people: &[PersonId],
    have: &BTreeMap<(PlaceId, SpecKey), u32>,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    let Some(head) = head_of(st, people) else {
        return;
    };
    let stock = build_of(st, site, people)
        .and_then(|b| household_stock(&b, people.len() as u32, None).ok());
    for row in stock.into_iter().flatten() {
        let had = have.get(&(home, row.spec.clone())).copied().unwrap_or(0);
        if had < row.count && trades::ware(row.spec.as_str()).is_some() {
            buy(
                st,
                or,
                site,
                head,
                row.spec.as_str(),
                row.count - had,
                at,
                out,
            );
        }
    }
    for pid in people {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        if crate::life::human_age(or, &p.core, at) < GATHER_AGE_Y {
            continue;
        }
        let healer = we_mind::mind::occupations::occupation_skills(p.core.occupation.as_deref())
            .contains(&we_core::scale::SkillId::SURGERY);
        let want = if healer {
            HEALER_BANDAGES
        } else {
            OWN_BANDAGES
        };
        // The counter of his goods counts what is used up too, for he still has it on him.
        let on_him = st.items.carried(ActorId::Person(*pid)).into_iter();
        let has = on_him
            .filter(|it| it.spec.as_str() == goods::BANDAGE && serves(it))
            .count() as u32;
        if has < want {
            buy(st, or, site, *pid, goods::BANDAGE, want - has, at, out);
        }
    }
}

/// A household has moved out of a home that still stands: its things go with it when nobody lives there any more.
pub fn move_house(st: &mut WorldState, site: SiteId, from: PlaceId, to: PlaceId, at: Instant) {
    if from == to
        || hazards::place_ruined(st, site, from)
        || st
            .people
            .living()
            .any(|(_, p)| p.core.alive && p.ext.home == Some(from))
    {
        return;
    }
    let ours: BTreeSet<PersonId> = st
        .people
        .iter()
        .filter(|(_, p)| p.ext.home == Some(to))
        .map(|(id, _)| id)
        .collect();
    let old = pile(st, from);
    let things: Vec<ItemId> = st
        .items
        .at_place(from)
        .into_iter()
        .filter(|it| Some(it.id) != old)
        .filter(|it| {
            it.owner
                .and_then(|o| o.person())
                .is_some_and(|p| ours.contains(&p))
        })
        .map(|it| it.id)
        .collect();
    for id in things {
        if let Some(it) = st.items.get_mut(id) {
            it.at = at_home(to);
        }
    }
    let owner = old.and_then(|id| st.items.get(id)).and_then(|it| it.owner);
    if let Some(lump) = take_fuel(st, from, f64::INFINITY, at) {
        give_fuel(st, to, owner, lump, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn a_broken_thing_is_none_a_home_has() {
        let (now, home) = (Instant::at_minute(0), PlaceId(7));
        let mut st = WorldState::new(WorldSeed(1), now);
        let pot = SpecKey::new("clay_pot").unwrap();
        let as_made = (ItemKind::Container, 1.3, ItemSize::Medium);
        let first = lay(&mut st, home, &pot, as_made, None, now);
        lay(&mut st, home, &pot, as_made, None, now);
        let homes = BTreeMap::from([(home, Vec::new())]);
        let had = |st: &WorldState| lying(st, &homes).0[&(home, pot.clone())];
        assert_eq!(had(&st), 2);
        st.items.get_mut(first).unwrap().state = ItemState::Broken;
        assert_eq!(had(&st), 1);
    }

    /// \[NEW\] A baby with the lowest id of the house, an orphan alone in it and the death of the tallest leave the ceiling where
    /// the grown of their kind need it; a kind half as heavy builds lower by the cube root.
    #[test]
    fn a_ceiling_is_as_high_as_the_grown_need_it() {
        let or = crate::tests::oracles(false);
        let (mut st, _) = crate::tests::world(5, &or);
        let site = crate::tests::site_a();
        let mut come = |name: String, age: f64| {
            let mut init = crate::state::PersonInit::new(name, site);
            init.age = Some(age);
            init.in_town = Some(false);
            st.add_person(&or, init).expect("a resident").0
        };
        let grown = [come("grown.0".into(), 30.0), come("grown.1".into(), 35.0)];
        let least = grown[0].min(grown[1]);
        let baby = (0..64)
            .map(|i| come(format!("baby.{i}"), 0.5))
            .find(|b| *b < least)
            .expect("a baby whose id comes first");
        let high =
            |st: &WorldState, who: &[PersonId]| build_of(st, site, who).expect("a house").ceiling_m;
        let both = high(&st, &grown);
        assert!(both >= ADULT_HEIGHT_M, "{both}");
        assert_eq!(high(&st, &[baby, grown[0], grown[1]]), both);
        assert_eq!(high(&st, &[baby]), both);
        assert_eq!(high(&st, &grown[..1]), high(&st, &grown[1..]));
        let of = st.people.get_mut(baby).and_then(|p| p.body.as_mut());
        of.expect("a body").profile.pop.mass_k = 0.5;
        let small = high(&st, &[baby]);
        assert!(
            (small / both - 0.5_f64.cbrt()).abs() < 0.01,
            "{small} of {both}"
        );
    }

    #[test]
    fn a_pile_keeps_every_grain() {
        let (now, home) = (Instant::at_minute(0), PlaceId(7));
        let mut st = WorldState::new(WorldSeed(1), now);
        assert!(take_fuel(&mut st, home, 1.0, now).is_none());
        let lump = grown_wood(&mut st, 100.0, now).unwrap();
        give_fuel(&mut st, home, None, lump, now);
        let all = |st: &WorldState| fuel_kg(st, home) + st.matter_out.kg();
        assert!((fuel_kg(&st, home) - 100.0).abs() < 1e-9 && all(&st).abs() < 1e-9);
        let part = take_fuel(&mut st, home, 30.0, now).unwrap();
        to_ash(&mut st, Some(home), &part.stuff);
        assert!((fuel_kg(&st, home) - 70.0).abs() < 1e-6 && all(&st).abs() < 1e-9);
        // At most what there is.
        let part = take_fuel(&mut st, home, 80.0, now).unwrap();
        assert!((part.kg() - 70.0).abs() < 1e-6 && fuel_kg(&st, home) == 0.0);
    }
}
