//! \[NEW\] THE air around a person: one answer by place and time for the daily step, the acts, the roads and the scenes.
//!
//! In the open it is the weather of the hour. Under a roof it is the room that follows the outside with a lag of a day
//! (`sky::shelter_slices`), warmed by what the hearth of that home gives out of its pile of wood
//! (`fires::hearth_share`). A place on fire has the air of its fire.
use crate::clothes::Skin;
use crate::fires;
pub use crate::fires::{home_heat, HomeHeat};
use crate::oracles::{RoomAir, WorldOracles};
use crate::sky::{RawAir, RoomSlice, RoomWarmth, INDOOR_WIND_M_S, SLICE_MIN};
use crate::state::WorldState;
use std::cell::RefCell;
use std::collections::BTreeMap;
use we_contracts::body::BodyEnv;
use we_contracts::env::PlacePhysics;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, Span};
use we_core::units::ZERO_CELSIUS_K;
use we_environ::fire::radiant;

/// The strongest heat of a fire that skin bears for good, W/m2: who warms himself keeps so far away from it.
pub const SAFE_W_M2: f64 = 1000.0 * radiant::PAIN_NONE_KW_M2;
/// Who warms himself sits no nearer to a fire than this, m. // [unverified]
const BY_FIRE_M: f64 = 0.5;

/// The air of a site over a stretch of a day.
pub struct SiteAir {
    site: SiteId,
    /// `env`: a room with the full warmth of a hearth, where people make fire; `raw`: the same without; `other`: the open.
    pub rows: Vec<RoomSlice>,
    /// Whether the people make fire, and what they keep a room at that is nobody's home.
    warm: RoomWarmth,
    /// Their homes are warmed out of their own piles of wood.
    wood: bool,
    /// What the people of each home keep it at, C.
    homes: BTreeMap<PlaceId, f64>,
}

/// The air of a site from `from`, the start of a local day, to `to`. None: the site or its weather is not known.
pub fn site_air(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Option<SiteAir> {
    let s = st.sites.get(site)?;
    let warm = fires::site_warmth(st, or, site);
    let rows = crate::sky::shelter_slices(or, s.lat, s.lon, s.local_day.len, from, to, warm)?;
    let wood = warm.fire && fires::by_wood(st, site);
    let homes = fires::homes_at(st, or, site)
        .into_iter()
        .map(|(home, who)| (home, who.keep_c))
        .collect();
    Some(SiteAir {
        site,
        rows,
        warm,
        wood,
        homes,
    })
}

/// The start of the local day of a site and the end of its hour that holds `at`.
fn hour_of(st: &WorldState, site: SiteId, at: Instant) -> Option<(Instant, Instant)> {
    let s = st.sites.get(site)?;
    let clock = s.clock(st.epoch);
    let from = clock.day_start(clock.local(at).day);
    let hours = at.since(from).as_minutes_floor().div_euclid(SLICE_MIN) + 1;
    let to = from.saturating_add(Span::minutes(hours * SLICE_MIN));
    Some((from, to.min(from.saturating_add(s.local_day.len))))
}

/// `site_air` of the hour that holds `at`, whose row the daily step has too.
fn hour_air(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<SiteAir> {
    let (from, to) = hour_of(st, site, at)?;
    site_air(st, or, site, from, to)
}

/// \[NEW\] The air of rooms for who asks for many of them at once (`sky::room_air`): all rooms of a settlement have one air outside
/// in an hour, and it is worked out once. It holds the state, so nothing changes while it is there.
pub struct RoomAirs<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    /// By the end of the hour.
    hours: RefCell<BTreeMap<(SiteId, Instant), Option<SiteAir>>>,
    places: RefCell<BTreeMap<(SiteId, Instant), Option<PlacePhysics>>>,
}

impl<'a> RoomAirs<'a> {
    pub fn new(st: &'a WorldState, or: &'a WorldOracles) -> RoomAirs<'a> {
        RoomAirs {
            st,
            or,
            hours: RefCell::default(),
            places: RefCell::default(),
        }
    }

    /// The air at a place under a roof at `at`, for the things that lie there: that of `air_at`, still. None as the place = a
    /// room of the settlement that is no home (a stall, a store). None when the weather or the pressure is unknown.
    pub fn at(&self, site: SiteId, room: Option<PlaceId>, at: Instant) -> Option<RoomAir> {
        let (st, or) = (self.st, self.or);
        let s = st.sites.get(site)?;
        let mut places = self.places.borrow_mut();
        let place = places.entry((site, at));
        let place = (*place.or_insert_with(|| or.place(st, s.lat, s.lon, at)))?;
        let (from, to) = hour_of(st, site, at)?;
        let mut hours = self.hours.borrow_mut();
        let hour = hours.entry((site, to));
        let hour = hour.or_insert_with(|| site_air(st, or, site, from, to));
        let env = hour.as_ref()?.at(st, or, room, at)?;
        let (air_c, rh) = (env.air_c?, env.rh?);
        let vapour_kpa = rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(air_c);
        let kelvin = air_c + ZERO_CELSIUS_K;
        // Whether anything lives here whose germs could be in the air.
        let planet = or.model.as_ref();
        let life = s.population > 0
            || planet.is_some_and(|m| m.biosphere.is_some() || m.conditions.has_life);
        (kelvin.is_finite() && vapour_kpa.is_finite()).then_some(RoomAir {
            kelvin,
            vapour_kpa,
            wind: INDOOR_WIND_M_S,
            place,
            life,
        })
    }
}

/// The air at a place at an instant. No place = a room that is no home. None = the weather is not known.
pub fn air_at(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: Option<PlaceId>,
    at: Instant,
) -> Option<BodyEnv> {
    hour_air(st, or, site, at)?.at(st, or, place, at)
}

/// The air a room without a fire has at an instant.
pub fn raw_at(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<RawAir> {
    let air = hour_air(st, or, site, at)?;
    air.rows.last().map(|r| r.raw)
}

/// Whether a place lies in the open. A place no graph knows is taken for a room.
pub fn in_open(or: &WorldOracles, site: SiteId, place: PlaceId) -> bool {
    or.place_graph(site)
        .and_then(|g| g.place(place).ok())
        .is_some_and(|p| !p.is_indoors())
}

impl SiteAir {
    /// The home a room belongs to: itself or the nearest of its parents where somebody lives.
    fn home_of(&self, or: &WorldOracles, place: PlaceId) -> Option<PlaceId> {
        if self.homes.contains_key(&place) {
            return Some(place);
        }
        let g = or.place_graph(self.site)?;
        let mut cur = g.place(place).ok()?.parent?;
        // A checked graph has no cycle of parents; a dwelling is never this deep.
        for _ in 0..8 {
            if self.homes.contains_key(&cur) {
                return Some(cur);
            }
            cur = g.place(cur).ok()?.parent?;
        }
        None
    }

    /// What the people of a room keep it at, C.
    fn keep_c(&self, or: &WorldOracles, place: Option<PlaceId>) -> f64 {
        place
            .and_then(|p| self.homes.get(&self.home_of(or, p)?))
            .copied()
            .unwrap_or(self.warm.keep_c)
    }

    /// The share of the wanted warmth there is in a room. A room that is no home has no pile of its own yet: who works
    /// there keeps it warm. // [unverified]
    fn share(
        &self,
        st: &WorldState,
        or: &WorldOracles,
        place: Option<PlaceId>,
        at: Instant,
    ) -> f64 {
        if !self.warm.fire {
            return 0.0;
        }
        if !self.wood {
            return 1.0;
        }
        match place.and_then(|p| self.home_of(or, p)) {
            Some(home) => fires::hearth_share(st, home, at),
            None => 1.0,
        }
    }

    /// What a fire that burns at the place now adds to a room that lacks warmth.
    fn by_fire(&self, st: &WorldState, or: &WorldOracles, place: PlaceId, raw: &RawAir) -> f64 {
        let gap = self.keep_c(or, Some(place)) - raw.air_c;
        let watts = fires::fire_at(st, place).map_or(0.0, |f| f.power_w());
        if !(watts > 0.0 && gap > 0.0) {
            return 0.0;
        }
        home_heat(st, or, self.site, place)
            .map_or(0.0, |h| (watts * h.share / (h.loss_w_k * gap)).min(1.0))
    }

    /// The row of an instant.
    fn row(&self, at: Instant) -> Option<&RoomSlice> {
        let i = self.rows.partition_point(|r| r.to <= at);
        self.rows.get(i).or(self.rows.last())
    }

    /// The air at a place at an instant of the stretch.
    pub fn at(
        &self,
        st: &WorldState,
        or: &WorldOracles,
        place: Option<PlaceId>,
        at: Instant,
    ) -> Option<BodyEnv> {
        let row = self.row(at)?;
        if let Some(p) = place {
            // The flood water of an open place comes with `sky::outside_body_env_at`.
            if in_open(or, self.site, p) {
                return row.other.clone();
            }
            if let Some(room) = crate::hazards::burning_room(st, or, self.site, p, at) {
                let mut env = row.env.clone();
                env.air_c = Some(room.kelvin - ZERO_CELSIUS_K);
                env.o2_hpa = env.pressure_hpa.map(|x| x * room.o2_share);
                return Some(env);
            }
        }
        let mut share = self.share(st, or, place, at);
        if let Some(p) = place.filter(|_| share < 1.0) {
            share = share.max(self.by_fire(st, or, p, &row.raw));
        }
        Some(row.raw.room(share, self.keep_c(or, place)))
    }

    /// The day of a person from his cursor to `to`, piece by piece: at each place he was at the air of that place, in a
    /// place on fire the air of the fire and no other place to go to but by an act of his own, and the heat of the fires
    /// he warmed himself at. `moved`: his own acts brought him there; else he was at home. None = he was all the time in
    /// his warm home, which is `rows` itself.
    pub fn day_of(
        &self,
        st: &WorldState,
        or: &WorldOracles,
        pid: PersonId,
        to: Instant,
        moved: bool,
    ) -> Option<Vec<RoomSlice>> {
        let p = st.people.get(pid)?;
        let (who, from) = (ActorId::Person(pid), p.cursor);
        let home = p.ext.home;
        let best = if self.warm.fire { 1.0 } else { 0.0 };
        let mut fires: Vec<(PlaceId, Instant, Instant)> = Vec::new();
        let mut cuts: Vec<Instant> = Vec::new();
        if moved {
            fires = burning_spans(st, self.site, from, to);
            cuts = st.whereabouts.moves_between(who, from, to);
        }
        let first = if moved {
            crate::agents::where_at(st, pid, from)
        } else {
            home
        };
        let warm = |r: &RoomSlice| r.to <= from || self.share(st, or, home, r.from) >= best;
        if cuts.is_empty()
            && fires.is_empty()
            && p.ext.by_fire.is_empty()
            && first == home
            && self.keep_c(or, home) == self.warm.keep_c
            && self.rows.iter().all(warm)
        {
            return None;
        }
        cuts.extend(fires.iter().flat_map(|(_, a, z)| [*a, *z]));
        cuts.extend(p.ext.by_fire.iter().flat_map(|(a, z, _)| [*a, *z]));
        cuts.sort();
        cuts.dedup();
        let mut out = Vec::with_capacity(self.rows.len() + cuts.len());
        // The air of a place over one row is asked for once.
        let mut known: BTreeMap<Option<PlaceId>, Option<BodyEnv>> = BTreeMap::new();
        for row in self.rows.iter().filter(|r| r.to > from && r.from < to) {
            known.clear();
            let inside = cuts.iter().filter(|t| **t > row.from && **t < row.to);
            let mut a = row.from;
            for z in inside.copied().chain([row.to]) {
                if z <= a {
                    continue;
                }
                let place = if moved {
                    crate::agents::where_at(st, pid, a.max(from))
                } else {
                    home
                };
                let burns = place
                    .is_some_and(|h| fires.iter().any(|(f, x, y)| *f == h && *x <= a && z <= *y));
                let mut air = |at: Option<PlaceId>| {
                    known
                        .entry(at)
                        .or_insert_with(|| self.at(st, or, at, row.from))
                        .clone()
                };
                let (env, other) = if burns {
                    (self.at(st, or, place, a), None)
                } else if place.is_some_and(|h| in_open(or, self.site, h)) {
                    (air(place), air(home))
                } else {
                    (air(place), row.other.clone())
                };
                let mut env = env.unwrap_or_else(|| row.env.clone());
                let near = p.ext.by_fire.iter().find(|(x, y, _)| *x <= a && z <= *y);
                env.heat_w_m2 = near.map(|(_, _, w)| *w).or(env.heat_w_m2);
                out.push(RoomSlice {
                    from: a,
                    to: z,
                    env,
                    raw: row.raw,
                    other,
                    walks: false,
                });
                a = z;
            }
        }
        Some(out)
    }
}

/// From when to when each place of a site burns between two instants, by the event that set it on fire.
fn burning_spans(
    st: &WorldState,
    site: SiteId,
    from: Instant,
    to: Instant,
) -> Vec<(PlaceId, Instant, Instant)> {
    let Some(s) = st.sites.get(site) else {
        return Vec::new();
    };
    let clock = s.clock(st.epoch);
    s.hazards
        .burning
        .iter()
        .filter_map(|(place, b)| {
            let set = s.hazards.events.iter().filter(|e| e.end() == b.until);
            let start = clock.ledger_instant(set.map(|e| e.start).min()?);
            let end = clock.ledger_instant(b.until);
            (start < to && end > from).then_some((*place, start, end))
        })
        .collect()
}

/// The heat of a fire that a body takes, W/m2 of its skin: as much as closes its own balance in this air at rest in
/// what it wears, for who is warm moves back; never more than skin bears on the side that is turned to it.
pub fn cosy_w_m2(env: &BodyEnv, clo: f64, skin: &Skin) -> f64 {
    use we_checks::cold::CLO_R;
    let Some(air) = env.air_c.filter(|t| t.is_finite()) else {
        return 0.0;
    };
    let h = we_body::thermal::air_h(env.wind_m_s.unwrap_or(0.0), crate::sky::p_rel_of(env));
    let r = skin.shell.tissue_r + CLO_R * (clo.max(0.0) + skin.shell.coat_clo) + 1.0 / h;
    let lost = (37.0 - (air - skin.shift_c)) / r;
    // Heat that falls on the outside of the clothes goes in against the air layer alone.
    ((lost - skin.shell.steady_w_m2()).max(0.0) * r * h).min(on_skin(SAFE_W_M2))
}

/// The heat that the whole skin takes on the mean from a flame that shines on one side of it, W/m2.
fn on_skin(flux_w_m2: f64) -> f64 {
    radiant::heat_absorbed_w(flux_w_m2 / 1000.0, 1.0)
}

/// \[NEW\] He warms himself at the fire of a place for so many seconds from `at` on, as long as its fuel lasts: his body takes
/// the heat when it is stepped (`PlanExt::by_fire`). False: nothing burns there, or nobody knows how cold it is.
pub fn warm_up(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    place: PlaceId,
    at: Instant,
    seconds: f64,
) -> bool {
    let Some(p) = st.people.get(pid) else {
        return false;
    };
    let fire = fires::fire_at(st, place).filter(|f| f.burning());
    let Some((watts, lasts_s)) = fire.map(|f| (f.power_w(), f.outlook_s())) else {
        return false;
    };
    let Some(env) = air_at(st, or, p.core.site, Some(place), at) else {
        return false;
    };
    let near = 1000.0 * radiant::radiant_flux_kw_m2(watts, BY_FIRE_M);
    let heat = p.body.as_ref().map_or(0.0, |b| {
        cosy_w_m2(&env, b.clothing.clo, &Skin::of(b, &env)).min(on_skin(near))
    });
    let long = Span::from_seconds_f64(seconds.min(lasts_s)).unwrap_or(Span::ZERO);
    if long <= Span::ZERO {
        return true;
    }
    leave_fire(st, pid, at);
    if let Some(p) = st.people.get_mut(pid) {
        p.ext.by_fire.push((at, at.saturating_add(long), heat));
    }
    true
}

/// He goes away from the fire at which he warmed himself.
pub fn leave_fire(st: &mut WorldState, pid: PersonId, at: Instant) {
    if let Some(p) = st.people.get_mut(pid) {
        for (_, to, _) in &mut p.ext.by_fire {
            *to = (*to).min(at);
        }
        p.ext.by_fire.retain(|(from, to, _)| from < to);
    }
}
