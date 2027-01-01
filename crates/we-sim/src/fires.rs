//! \[NEW\] The fires of the world: one store that the day, the acts and the scenes read (`WorldState::fires`), and the
//! hearths that keep the homes warm out of their own pile of wood (`WorldState::hearths`).
//!
//! A fire is matter that burns: its fuel is a `Lump` like any other, and what lies on it burns by the same laws. The laws
//! that carry it on in time stay in we-world (`matter::fire`, `Engine::burn_fires`); lighting, feeding, fanning and
//! quenching only change that matter. The hearth of a home is no row here until somebody comes to it (`hearth_out`): the
//! wood it takes for warmth is reckoned day by day (`keep_hearths`).
use crate::home_goods::HouseFor;
use crate::life::PersonKind;
use crate::oracles::WorldOracles;
use crate::sky::{RoomSlice, RoomWarmth};
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::body::VisibleSign;
use we_contracts::keys::{SpecKey, SpeciesId};
use we_contracts::lump::{Bed, Lump, Shape, Stuff};
use we_contracts::makeup;
use we_contracts::scales::HearthKind;
use we_core::air::open_fire_lives;
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, Span};
use we_environ::consts::anthro::ADULT_HEIGHT_M;
use we_environ::dwelling::{build_dwelling, Build, DwellingClimate, HousingClass};
use we_environ::fire::fuel::{wood_ncv_dry_j_kg, WOOD_FSP_PCT};
use we_environ::hearth_house::{firewood_for_heat_kg, hearth_house, heat_need_j};

/// Less matter than this is nothing, kg.
pub const MASS_EPS_KG: f64 = 0.001;
/// Char hotter than this glows, K: the law `char.glows` has the same bound. // [unverified]
const EMBER_K: f64 = 700.0;
/// With less of its skin alight than this a fire is not alight any more. // [unverified]
const LEAST_ALIGHT: f64 = 1e-3;
/// Of what is left when a fire goes out, this much that can still burn, kg, or this share of it, makes no stack any
/// more: it is ash with crumbs of char in it. // [unverified]
const CRUMBS_KG: f64 = 0.05;
const CRUMBS_SHARE: f64 = 0.1;
/// Names of the laws.
const CHAR: &str = "char";
const WATER: &str = "water";
/// Wood that people lay in the hearth of a home at once, kg. // [unverified]
pub const HEARTH_LOAD_KG: f64 = 5.0;
/// Floor of a home, m2 a head, and the least of it: as the place graph draws it. // [unverified]
pub const HOME_M2_PER_HEAD: f64 = 8.0;
pub const HOME_MIN_M2: f64 = 12.0;

/// A hearth that kept nobody warm for so long is forgotten, standard days.
const FORGET_DAYS: i64 = 30;

/// The gas in a fire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Space {
    pub stuff: Stuff,
    pub kelvin: f64,
}

/// The fire of a place: a stack of fuel, lit or not, and what lies on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fire {
    /// The fuel as it is at `fuel.aged_to`, in the form of a stack. That is the clock of the fire.
    pub fuel: Lump,
    /// The things that burn on it, in the order they were laid. They lie at the place of the fire as things do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub laid_on: Vec<ItemId>,
    /// The hot gas in the stack; None: air like that around it. The ledger counts it as air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Space>,
    /// Who lit it last (who laid it, before that).
    pub by: ActorId,
    /// Heat freed in the last piece of its time, W.
    #[serde(default)]
    pub watts: f64,
    /// What most of the fuel was when it was laid. For people; no law reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<SpecKey>,
    /// Where it stands in its place, on the grid of a scene; None = nobody has seen it from near yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<Xy>,
    /// It burns in the hearth of a home; None = in the open or on the floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hearth: Option<HearthKind>,
}

/// The thickness of the sticks that a thing is when it lies in a stack.
pub fn stick_m(spec: &str, lump: &Lump) -> f64 {
    makeup::of(spec)
        .and_then(|row| row.stick_m)
        .unwrap_or(lump.shape.thick_m)
}

/// Gives a lump the form of a stack of sticks so thick.
pub fn stacked(lump: &mut Lump, stick_m: f64, inner_k: f64) {
    lump.shape = Shape::stack(lump.kg(), stick_m, inner_k);
}

/// Water in fuel beyond what its fibres hold: people call such wood wet.
pub fn too_wet(fuel: &Lump) -> bool {
    fuel.moisture() > WOOD_FSP_PCT / 100.0
}

impl Fire {
    /// A stack of this fuel (already in the form of one), not lit unless the fuel burns.
    pub fn of(fuel: Lump, what: Option<SpecKey>, by: ActorId) -> Fire {
        Fire {
            fuel: Lump {
                bed: Bed::Open,
                ..fuel
            },
            laid_on: Vec::new(),
            space: None,
            by,
            watts: 0.0,
            what,
            pos: None,
            hearth: None,
        }
    }

    /// Fuel that has not turned into char yet, kg.
    fn unburnt_kg(&self) -> f64 {
        (self.fuel.dry_kg() - self.fuel.of(CHAR)).max(0.0)
    }

    /// It burns with a flame.
    pub fn lit(&self) -> bool {
        self.fuel.alight >= makeup::fire().kindled && self.unburnt_kg() > MASS_EPS_KG
    }

    /// No flame, but it catches or glows.
    pub fn smoulder(&self) -> bool {
        let alight = self.fuel.alight > LEAST_ALIGHT;
        let glows = self.fuel.of(CHAR) > MASS_EPS_KG
            && self.fuel.kelvin.is_some_and(|k| k > EMBER_K)
            && (alight || self.space.is_some());
        !self.lit() && (glows || (alight && self.unburnt_kg() > MASS_EPS_KG))
    }

    /// Flame or embers.
    pub fn burning(&self) -> bool {
        self.lit() || self.smoulder()
    }

    /// What who stands by sees of it.
    pub fn sign(&self) -> VisibleSign {
        if self.lit() {
            VisibleSign::Burning
        } else if self.smoulder() {
            VisibleSign::Embers
        } else {
            VisibleSign::Unlit
        }
    }

    /// Heat output now, W.
    pub fn power_w(&self) -> f64 {
        if self.burning() {
            self.watts
        } else {
            0.0
        }
    }

    /// Something in it can burn and no flame does: laid, spoiled, put out, or down to its embers. Whether it takes the
    /// laws decide.
    pub fn can_be_lit(&self) -> bool {
        !self.lit() && self.fuel.dry_kg() > 0.0
    }

    /// How long the heat that is in the fuel would last at the output of now, s. A guess of who plans an act, reckoned
    /// for wood; the fire itself burns by the laws.
    pub fn outlook_s(&self) -> f64 {
        let watts = self.power_w();
        if watts > 0.0 {
            self.fuel.dry_kg() * wood_ncv_dry_j_kg(100.0 * self.fuel.moisture()) / watts
        } else {
            0.0
        }
    }

    /// The form of a stack for the mass it has now, of sticks as thick as before.
    pub fn restack(&mut self) {
        let Shape {
            thick_m, inner_k, ..
        } = self.fuel.shape;
        stacked(&mut self.fuel, thick_m, inner_k);
    }

    /// Adds fuel that has the form of a stack. It is as old as the fuel here from now on: a fire runs in whole pieces of
    /// a few minutes, and what is laid in between is there from the start of its piece.
    pub fn add(&mut self, mut more: Lump, what: Option<SpecKey>) {
        let (own, new) = (self.fuel.kg(), more.kg());
        if !(new > 0.0) {
            return;
        }
        if new > own {
            self.what = what;
        }
        more.aged_to = self.fuel.aged_to;
        more.born = more.born.min(more.aged_to);
        // As much skin as the sticks of both have.
        let per_m = own / self.fuel.shape.thick_m + new / more.shape.thick_m;
        self.fuel.join(more);
        let inner_k = self.fuel.shape.inner_k;
        stacked(&mut self.fuel, (own + new) / per_m, inner_k);
    }

    /// Water falls on the fuel: it holds as much as its fibres can and the rest runs off. What it took.
    pub fn pour(&mut self, kg: f64, kelvin: f64) -> Stuff {
        let room = self.fuel.dry_kg() * WOOD_FSP_PCT / 100.0 - self.fuel.water_kg();
        let water = Lump::of_spec(WATER, kg.min(room), Some(kelvin), self.fuel.aged_to);
        let Some(mut water) = water else {
            return Stuff::new();
        };
        water.born = self.fuel.born;
        let came = water.stuff.clone();
        let (alight, shape) = (self.fuel.alight, self.fuel.shape);
        self.fuel.join(water);
        self.fuel.alight = alight;
        self.fuel.shape = shape;
        self.restack();
        came
    }

    /// A flame is held to so much of what people light at once.
    pub fn kindle(&mut self, share: f64) {
        self.fuel.alight = self.fuel.alight.max(makeup::fire().kindled * share);
    }

    /// The flames are beaten down to this share of what people light at once.
    pub fn die_down(&mut self, share: f64) {
        self.fuel.alight = self.fuel.alight.min(makeup::fire().kindled * share);
    }

    pub fn put_out(&mut self) {
        self.fuel.alight = 0.0;
        self.space = None;
        self.watts = 0.0;
    }

    /// Too little is left that could burn: this is ash.
    pub fn burnt_down(&self) -> bool {
        self.fuel.dry_kg() <= CRUMBS_KG.max(CRUMBS_SHARE * self.fuel.kg())
    }
}

/// The fires of the world by place: a place has one, which a frame names by the place. Who lays fuel where one stands
/// feeds it.
pub type Fires = BTreeMap<PlaceId, Fire>;

/// The fire or the stack of a place.
pub fn fire_at(st: &WorldState, place: PlaceId) -> Option<&Fire> {
    st.fires.get(&place)
}

pub fn fire_at_mut(st: &mut WorldState, place: PlaceId) -> Option<&mut Fire> {
    st.fires.get_mut(&place)
}

/// The light of the flame at a place, cd; None = none burns there.
pub fn flame_cd(st: &WorldState, place: PlaceId) -> Option<f64> {
    let f = fire_at(st, place).filter(|f| f.lit() && f.watts > 0.0)?;
    let lm = we_environ::fire::radiant::FLAME_LM_PER_W * f.watts;
    Some(lm / (2.0 * we_core::math::TAU))
}

/// Whether this thing lies in a fire that burns: then the fire brings it on, and nothing else does.
pub fn burns(st: &WorldState, item: ItemId) -> bool {
    st.fires
        .values()
        .any(|f| f.laid_on.contains(&item) && f.burning())
}

/// Drops the stacks without anything in them.
pub fn settle(fires: &mut Fires) {
    fires.retain(|_, f| !f.fuel.stuff.is_empty());
}

/// Whether the people of a site make fire: most of them are of a species that does, and a flame lives in their air. An
/// unknown air hinders nobody.
pub fn makes_fire(st: &WorldState, or: &WorldOracles, site: SiteId) -> bool {
    let Some(s) = st.sites.get(site) else {
        return false;
    };
    or.place_at(s.lat, s.lon, st.moment())
        .is_none_or(|p| open_fire_lives(p.o2_bar, p.pressure_bar))
        && most_kind(s, or).fire
}

/// The kind of the commonest species of a site.
fn most_kind(s: &crate::state::SiteState, or: &WorldOracles) -> PersonKind {
    let most = s.species.iter().max_by_key(|c| c.people);
    let who: Option<SpeciesId> = match most {
        Some(c) => Some(c.species_id),
        None => or.species,
    };
    crate::life::kind_or_human(or, who)
}

/// How the people of a site keep a room that is nobody's home: as most of them want it.
pub fn site_warmth(st: &WorldState, or: &WorldOracles, site: SiteId) -> RoomWarmth {
    let human = PersonKind::human();
    let kind = st.sites.get(site).map_or(human, |s| most_kind(s, or));
    RoomWarmth {
        fire: makes_fire(st, or, site),
        ..kind.warmth()
    }
}

/// The hearth of a home over the last day: the share of the warmth people want in it that its wood gave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hearth {
    /// Up to where its wood is burnt.
    pub till: Instant,
    /// From when on it gave which share, 0..=1; ascending, the last one up to `till`.
    pub gave: Vec<(Instant, f64)>,
}

/// How a home loses the warmth of its hearth.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HomeHeat {
    pub hearth: HearthKind,
    /// W/K.
    pub loss_w_k: f64,
    /// Share of the heat of the fire that stays in the room.
    pub share: f64,
    /// What its people keep it at, C (`Dwellers::keep_c`).
    pub keep_c: f64,
}

/// Who lives in a home.
#[derive(Clone, Debug, PartialEq)]
pub struct Dwellers {
    /// In id order.
    pub people: Vec<PersonId>,
    /// The air they keep it at, C: as warm as the one of them wants it who needs it warmest.
    pub keep_c: f64,
}

/// The heat of a home by its place (`heat_of`).
pub fn home_heat(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    home: PlaceId,
) -> Option<HomeHeat> {
    let lives = |p: &crate::state::Person| p.core.alive && p.ext.home == Some(home);
    let here = st.people.iter().filter(|(_, p)| lives(p));
    let people: Vec<PersonId> = here.map(|(id, _)| id).collect();
    let keep_c = keep_c(st, or, &people).unwrap_or_else(|| site_warmth(st, or, site).keep_c);
    heat_of(st, or, site, &Dwellers { people, keep_c })
}

/// The air people who share a home keep it at, C. None: there is nobody.
fn keep_c(st: &WorldState, or: &WorldOracles, people: &[PersonId]) -> Option<f64> {
    let own = people.iter().filter_map(|p| st.people.get(*p)).map(|p| {
        crate::life::kind_or_human(or, p.core.species)
            .warmth()
            .keep_c
    });
    own.reduce(f64::max)
}

/// The heat of the home of such people: of the house they live in (`home_goods::build_of`). None: the ground of the site is
/// not known, or the people heat without wood.
fn heat_of(st: &WorldState, or: &WorldOracles, site: SiteId, who: &Dwellers) -> Option<HomeHeat> {
    let s = st.sites.get(site).filter(|s| s.hazard_site.is_some())?;
    let air = or.place_at(s.lat, s.lon, st.moment())?;
    let house = crate::home_goods::build_of(st, site, &who.people)?;
    let country = crate::home_goods::country_of(s);
    heat_in(&house, &country, who.people.len(), &air, who.keep_c)
}

/// \[NEW\] The heat of a home of so many heads as humans build it in this climate and air, kept at `keep_c`.
pub(crate) fn heat_of_house(
    town: bool,
    tech: we_contracts::genesis::TechTier,
    climate: &DwellingClimate,
    heads: usize,
    people: Option<u32>,
    air: &we_contracts::env::PlacePhysics,
    keep_c: f64,
) -> Option<HomeHeat> {
    let class = if town {
        HousingClass::Flat
    } else {
        HousingClass::House
    };
    let heads = heads.max(1);
    let b = build_dwelling(class, tech, climate, heads as u32, people, ADULT_HEIGHT_M);
    heat_in(&b, climate, heads, air, keep_c)
}

/// \[NEW\] The heat of this house with so many heads in it.
fn heat_in(
    b: &Build,
    climate: &DwellingClimate,
    heads: usize,
    air: &we_contracts::env::PlacePhysics,
    keep_c: f64,
) -> Option<HomeHeat> {
    let hearth = we_environ::stock::hearth_kind(b.tech)?;
    let floor = (HOME_M2_PER_HEAD * heads.max(1) as f64).max(HOME_MIN_M2);
    let lag_s = crate::sky::DWELLING_TAU_H * 3600.0;
    let house = hearth_house(b, climate, floor, Some(hearth), air, keep_c, lag_s);
    let house = house.ok().flatten()?;
    Some(HomeHeat {
        hearth,
        loss_w_k: house.loss_w_k,
        share: house.share,
        keep_c,
    })
}

/// The living people of a site by the home they have there.
pub fn homes_at(st: &WorldState, or: &WorldOracles, site: SiteId) -> BTreeMap<PlaceId, Dwellers> {
    crate::home_goods::homes(st, site)
        .into_iter()
        .filter_map(|(h, people)| {
            let keep_c = keep_c(st, or, &people)?;
            Some((h, Dwellers { people, keep_c }))
        })
        .collect()
}

/// Whether the homes of a site are warmed out of their own piles of wood. Not where nobody keeps a pile: on a site lived
/// in years the wood comes out of the country, as the food does; later than the hearth no model says what heats a
/// house, and where the ground of a site is not known nobody can say what a house loses. There a room is warm.
pub fn by_wood(st: &WorldState, site: SiteId) -> bool {
    st.sites.get(site).is_some_and(|s| {
        s.lod != we_core::sched::Lod::Statistical
            && s.hazard_site.is_some()
            && we_environ::stock::hearth_kind(s.tech).is_some()
    })
}

/// The share of the wanted warmth the hearth of `home` gives at `at`, for a site whose homes burn wood: what it gave, and
/// after the last reckoning what it will give while there is wood on the pile.
pub fn hearth_share(st: &WorldState, home: PlaceId, at: Instant) -> f64 {
    let gave = st.hearths.get(&home).filter(|h| at < h.till);
    let row = gave.and_then(|h| h.gave.iter().rev().find(|(from, _)| *from <= at));
    match row {
        Some((_, share)) => *share,
        None if crate::home_goods::fuel_kg(st, home) > 0.0 => 1.0,
        None => 0.0,
    }
}

/// Burns the wood of the homes of a site over `rows`, the slices of their room without a fire (`RoomSlice::raw`): each
/// home takes from its own pile what keeps it as warm as its people want it (`Dwellers::keep_c`), but for the wood of
/// their next meals, and when the pile is empty it goes cold. The gas goes into the air and the ash on the ground.
pub fn keep_hearths(st: &mut WorldState, or: &WorldOracles, site: SiteId, rows: &[RoomSlice]) {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return;
    };
    if !by_wood(st, site) || !makes_fire(st, or, site) {
        return;
    }
    let (start, end) = (first.from, last.to);
    // Houses of one kind kept as warm lose the same.
    let mut heats: Vec<((HouseFor, f64), Option<HomeHeat>)> = Vec::new();
    for (home, who) in homes_at(st, or, site) {
        let Some(house) = crate::home_goods::house_for(st, site, &who.people) else {
            continue;
        };
        let kind = (house, who.keep_c);
        let known = heats.iter().find(|(k, _)| *k == kind).map(|(_, h)| *h);
        let heat = known.unwrap_or_else(|| {
            let heat = heat_of(st, or, site, &who);
            heats.push((kind, heat));
            heat
        });
        let Some(heat) = heat else { continue };
        let done = st.hearths.get(&home).map_or(start, |h| h.till.max(start));
        if done >= end {
            continue;
        }
        // Wood each slice asks for.
        let needs: Vec<(Instant, f64)> = rows
            .iter()
            .filter(|r| r.to > done)
            .map(|r| {
                let from = r.from.max(done);
                let secs = r.to.since(from).as_seconds_f64();
                let kg = heat_need_j(heat.loss_w_k, heat.keep_c, r.raw.air_c, secs)
                    .and_then(|j| firewood_for_heat_kg(j, heat.share));
                (from, kg.unwrap_or(0.0))
            })
            .collect();
        let want: f64 = needs.iter().map(|(_, kg)| kg).sum();
        let mut left = 0.0;
        let spare = crate::home_goods::spare_fuel_kg(st, site, home, who.people.len());
        if want > 0.0 {
            if let Some(wood) = crate::home_goods::take_fuel(st, home, want.min(spare), end) {
                left = wood.kg();
                crate::home_goods::to_ash(st, Some(home), &wood.stuff);
            }
        }
        // What is missing by rounding alone is there.
        left += want * 1e-9;
        let hearth = st.hearths.entry(home).or_insert_with(|| Hearth {
            till: done,
            gave: Vec::new(),
        });
        for (from, kg) in needs {
            let share = if kg > 0.0 { (left / kg).min(1.0) } else { 1.0 };
            left = (left - kg).max(0.0);
            if hearth.gave.last().is_none_or(|(_, was)| *was != share) {
                hearth.gave.push((from, share));
            }
        }
        hearth.till = end;
        // The row that holds at the start of these slices stays.
        let old = hearth.gave.partition_point(|(from, _)| *from <= start);
        hearth.gave.drain(..old.saturating_sub(1));
    }
    // Homes nobody was warmed in for so long are gone or empty.
    let forget = start.saturating_add(Span::std_days(-FORGET_DAYS));
    st.hearths.retain(|_, h| h.till >= forget);
}

/// Somebody comes to the hearth of a home: a load of its pile lies in it and burns, as a real fire he can feed, cook on
/// and put out. True: there is a fire. False: nobody has wood there, nobody makes fire, or none is needed at this hour.
pub fn hearth_out(st: &mut WorldState, or: &WorldOracles, home: PlaceId, at: Instant) -> bool {
    if fire_at(st, home).is_some() {
        return true;
    }
    let lives = |p: &crate::state::Person| p.core.alive && p.ext.home == Some(home) && !p.on_road();
    let keeper = st.people.iter().find(|(_, p)| lives(p));
    let Some((by, site)) = keeper.map(|(id, p)| (ActorId::Person(id), p.core.site)) else {
        return false;
    };
    if !by_wood(st, site) || !makes_fire(st, or, site) {
        return false;
    }
    let Some(heat) = home_heat(st, or, site, home) else {
        return false;
    };
    let raw = crate::air::raw_at(st, or, site, at);
    if raw.is_none_or(|r| r.air_c >= heat.keep_c) {
        return false;
    }
    let Some(mut wood) = crate::home_goods::take_fuel(st, home, HEARTH_LOAD_KG, at) else {
        return false;
    };
    let spec = makeup::fire().stack_spec.as_str();
    let (thick, inner_k) = (stick_m(spec, &wood), wood.shape.inner_k);
    stacked(&mut wood, thick, inner_k);
    wood.aged_to = wood.aged_to.max(at);
    // It has burnt for a while: it is lit on all sides.
    wood.alight = makeup::fire().laid_alight;
    let mut fire = Fire::of(wood, SpecKey::new(spec).ok(), by);
    fire.hearth = Some(heat.hearth);
    // What such a room asks of its fire; the laws say it better from the next piece of its time on.
    fire.watts = raw.map_or(0.0, |r| {
        heat.loss_w_k * (heat.keep_c - r.air_c).max(0.0) / heat.share
    });
    st.fires.insert(home, fire);
    true
}
