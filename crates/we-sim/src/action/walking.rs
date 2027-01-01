//! Walks and journeys: speed, distance, road time, who cannot walk, and where a person goes for work, home or a named place.

use super::*;

/// \[NEW\] The place a person goes to at `at` for what is done at home (sleep, meals, washing, rest),
/// wherever it stands: its roof (`roof_of`). It is the way back of who ran out of a lost or burning
/// home, once the fire is out or the place graph names the new dwelling. None = it is there already, has no
/// roof that stands (it stays where it is), never had a home place, or is not free to go (in custody, or
/// somebody holds him).
pub(crate) fn way_home(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    way_home_from(st, pid, at, crate::agents::where_at(st, pid, at)?)
}

/// \[NEW\] `way_home` of somebody who stands at `here` (the off-screen day walks people through their day
/// without moving them in the registry).
pub(crate) fn way_home_from(
    st: &WorldState,
    pid: PersonId,
    at: Instant,
    here: PlaceId,
) -> Option<PlaceId> {
    let p = st.people.get(pid).filter(|p| {
        may_walk(p)
            && !crate::law::in_custody(st, pid)
            && crate::marks::held_fast(st, pid, at).is_none()
    })?;
    p.ext.home?;
    roof_of(st, pid, at).filter(|h| *h != here)
}

/// \[NEW\] Walking speed, m/s, that his own body (age, wounds, effort, carried gear) gives `pid` at `at` on
/// level open ground, nothing outside read. He sets out on his feet, also when he lies now. 0 = his legs
/// carry him nowhere; None = no such person, or one without a body.
pub(super) fn level_ms(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<f64> {
    let body = st.people.get(pid)?.body.as_ref()?;
    let mover = MoverView {
        lying: false,
        ..body.mover_view(
            crate::gear::gear_kg(st, pid),
            &st.step_ctx(pid, at),
            &or.body,
        )
    };
    Some(speed_ms(&mover, Gait::Walk, &MoveEnv::default(), &or.body))
}

/// Minutes of a journey of `km` on foot at `ms` > 0 (w1 3.5.5: the walker's own speed and the share of the
/// day he walks). The slopes and the weather of a way of many days are not known, so they do not count.
pub(super) fn trip_minutes(km: f64, ms: f64) -> i64 {
    (km * 1000.0 / (ms * 60.0 * TRAVEL_DAY_SHARE))
        .ceil()
        .min(9.0e15) as i64
}

/// \[NEW\] What the roads of the person's site say of the way between two places for a sound walker (1 m/s
/// everywhere): None = no roads known or no route. Nothing outside is read.
pub(super) fn sound_minutes(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> Option<f64> {
    or.roads.as_ref()?.road_minutes(
        st.people.get(pid)?.core.site,
        from,
        to,
        &WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 1.0,
        },
    )
}

/// \[NEW\] Does nobody know the road between two different places of the person's site: no roads known, or no
/// route for a sound walker either?
pub(super) fn road_unknown(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> bool {
    from != to && !sound_minutes(st, or, pid, from, to).is_some_and(f64::is_finite)
}

/// \[NEW\] Is it the body that keeps `pid` from walking to `to` when he sets out at `at` (a leg that
/// carries nothing: speed 0, s09 3.5 "cannot walk")? An unknown road is no obstacle (0 minutes, w1 3.14),
/// except to a body that walks nowhere, neither outside nor on a floor. False when he is there already
/// and when his place or his speed is unknown.
pub(crate) fn cannot_walk(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    to: we_core::id::PlaceId,
    at: Instant,
) -> bool {
    let Some(here) = crate::agents::where_at(st, pid, at) else {
        return false;
    };
    // Whose legs carry him on level ground gets on in any weather and on any terrain (they only slow him),
    // so neither the weather nor the slope is read for him. Only a configured walking speed of 0 on ice
    // or deep water stops a sound walker: then the road decides.
    let flooded = st
        .people
        .get(pid)
        .is_some_and(|p| crate::flood::any(st, p.core.site, at));
    if !flooded
        && level_ms(st, or, pid, at).is_none_or(|ms| ms > 0.0 && or.body.cfg.ice_speed.walk > 0.0)
    {
        return false;
    }
    match or.road_time(st, pid, here, to, at) {
        RoadTime::Minutes(_) => false,
        RoadTime::CannotWalk => true,
        RoadTime::Unknown => WalkPace::of(st, or, pid, at)
            .is_some_and(|p| p.outdoors_ms <= 0.0 && p.indoors_ms <= 0.0),
    }
}

/// \[NEW\] The road of a verb that is itself a walk (`flee`, "go to place"): its time at the person's own
/// pace when he sets out at `at`, and the gaps of its open ground (`oracles::road_gaps`), in one reading
/// of the outside. An unknown road takes 0 minutes and is the gap `ROAD_GAP`; `facts_of` refused whoever
/// cannot walk it.
pub(super) fn walk(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: we_core::id::PlaceId,
    to: we_core::id::PlaceId,
    at: Instant,
) -> (Span, Vec<SimEvent>) {
    let (road, ground) = crate::agents::road_and_ground(st, or, pid, from, to, at);
    let gaps = if road == 0 && road_unknown(st, or, pid, from, to) {
        vec![(ROAD_GAP, ROAD_ABOUT)]
    } else if road > 0 && crate::agents::road_outside(st, or, pid, from, to) {
        crate::oracles::road_gaps(ground.as_ref())
    } else {
        Vec::new()
    };
    let told = gaps
        .into_iter()
        .filter_map(|(code, about)| st.gap(code, about))
        .collect();
    (Span::minutes(i64::from(road)), told)
}

/// \[NEW\] Whether a verb of the daily round may lead a person elsewhere: no scene and no squad holds him. Who drives him
/// is not asked: whoever chose the verb does it where it is done.
pub(crate) fn may_walk(p: &crate::state::Person) -> bool {
    p.scene_held.is_none() && p.ext.squad.is_none()
}

/// \[NEW\] The road a request of `req.actor` begins with when he sets out at `at`: where it leads and its minutes. None =
/// the verb is done where he stands.
pub fn road_first(
    st: &WorldState,
    or: &WorldOracles,
    req: &ActionRequest,
    at: Instant,
) -> Option<(PlaceId, u32)> {
    let pid = req.actor.person()?;
    let here = crate::agents::where_at(st, pid, at)?;
    let to = destination(st, or, pid, req, at).filter(|to| *to != here)?;
    Some((to, crate::agents::road_between(st, or, pid, here, to, at)))
}

/// Where a daily verb takes its actor when it starts at `at` (w1 3.14 commute): his workplace for
/// `work` when he is elsewhere; home (`way_home`) for the other household verbs but drink and talk. Any other verb
/// of the catalogue is done where he stands, or walks its own road. None = he stays where he is (or has no such place,
/// or is not placed: travellers are not moved).
pub fn commute_target(st: &WorldState, pid: PersonId, verb: &str, at: Instant) -> Option<PlaceId> {
    commute_from(st, pid, verb, at, crate::agents::where_at(st, pid, at)?)
}

/// \[NEW\] `commute_target` of somebody who stands at `here` (the off-screen day). Nobody goes to work in a ruin.
pub(crate) fn commute_from(
    st: &WorldState,
    pid: PersonId,
    verb: &str,
    at: Instant,
    here: PlaceId,
) -> Option<PlaceId> {
    use we_mind::person::verbs::verb;
    let p = st.people.get(pid).filter(|p| may_walk(p))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    if verb == verb::WORK {
        return work.filter(|w| *w != here && !crate::hazards::place_ruined(st, p.core.site, *w));
    }
    if verb == verb::DRINK || verb == verb::TALK || verb == FLEE || verb == GO_TO_PLACE {
        return None;
    }
    // He stays by the wounded.
    if [BANDAGE, PRESS, TEND, RELEASE_TOURNIQUET].contains(&verb) {
        return None;
    }
    // What is no verb of the catalogue is a role of the off-screen day: it leads home from the workplace only.
    if entry(verb).map_or(work != Some(here), |e| e.handler != Handler::Household) {
        return None;
    }
    way_home_from(st, pid, at, here)
}

/// \[NEW\] Where a request takes its actor, whoever drives him, when he sets out at `at`: to where he looks for the healer
/// (`known::looks_for`) for `seek_care`, who opens his door to who comes for care; to the shop for `buy`, else
/// `commute_target`. Who stands in a shop or at the market buys there. In a settlement whose places have no shop he buys at
/// home, as before. Who is held buys where he is held.
pub fn destination(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    at: Instant,
) -> Option<PlaceId> {
    use we_mind::person::verbs::verb;
    let v = req.verb.as_str();
    if v != verb::BUY && v != SEEK_CARE {
        return commute_target(st, pid, v, at);
    }
    let p = st.people.get(pid)?;
    let here = crate::agents::where_at(st, pid, at)?;
    if v == SEEK_CARE {
        // Who is held or in custody is refused (`judging`).
        if !may_walk(p) {
            return None;
        }
        let healer = req.target.as_ref()?.actor()?.person()?;
        return crate::known::looks_for(st, or, pid, healer, at).filter(|to| *to != here);
    }
    if !may_walk(p) || crate::law::in_custody(st, pid) {
        return None;
    }
    if crate::marks::held_fast(st, pid, at).is_some() {
        return None;
    }
    let sells = or
        .place_graph(p.core.site)
        .and_then(|g| g.place(here).ok())
        .is_some_and(|x| matches!(x.kind, PlaceKind::Shop | PlaceKind::Market));
    if sells {
        return None;
    }
    match shop_of(st, or, pid, here) {
        Some(shop) => (shop != here).then_some(shop),
        None => commute_target(st, pid, v, at),
    }
}

/// \[NEW\] Where he walks before he begins: `destination`, unless his body does not carry him there; then he does it where
/// he stands, and somebody brings the goods (`facts_of` has refused a shift and a healer he cannot walk to).
pub(super) fn walks_to(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    at: Instant,
) -> Option<PlaceId> {
    let v = req.verb.as_str();
    destination(st, or, pid, req, at)
        .filter(|to| v == verbs::verb::WORK || v == SEEK_CARE || !cannot_walk(st, or, pid, *to, at))
}

/// \[NEW\] The nearest shop of his site, else its market. None = no such place, or no known roads.
pub(super) fn shop_of(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    here: PlaceId,
) -> Option<PlaceId> {
    let (roads, site) = (or.roads.as_ref()?, st.people.get(pid)?.core.site);
    [PlaceKind::Shop, PlaceKind::Market]
        .into_iter()
        .find_map(|k| roads.nearest_kind(site, here, k))
}

/// \[NEW\] Can he set out for `place` at `at` ("go to place", w1 3.21.5)? Not who is under way or there already, and not by a
/// road known to lead nowhere (infinite, `RoadOracle::road_minutes`) or through a door that he knows is locked to him
/// (`known::thinks_barred`).
pub(super) fn can_go(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    place: PlaceId,
    at: Instant,
) -> Result<(), &'static str> {
    let row = st.whereabouts.where_is(ActorId::Person(pid));
    if row.is_some_and(|w| w.transit.is_some()) {
        // The router moves nobody who is on the way (`effects::precheck`).
        return Err("travelling");
    }
    let here = crate::agents::where_at(st, pid, at);
    if here == Some(place) {
        return Err("already_here");
    }
    let named = road_named(req)?;
    let Some(from) = here else {
        return Ok(());
    };
    if crate::known::thinks_barred(st, or, pid, from, place, at) {
        return Err("door.locked");
    }
    if named.is_none() && sound_minutes(st, or, pid, from, place) == Some(f64::INFINITY) {
        return Err("place.no_road");
    }
    Ok(())
}

/// The minutes of the road the request itself names.
pub(super) fn road_named(req: &ActionRequest) -> Result<Option<u32>, &'static str> {
    optional_arg(req, "road_min", "args.road_min", |v| {
        v.as_u64().and_then(|m| u32::try_from(m).ok())
    })
}

/// The road of "go to place" of who can go (`can_go`) and sets out at `at`: the minutes the request names, else those the
/// world knows at his own pace (`walk`). An unknown road takes no time and is the gap `ROAD_GAP`. Whoever stands nowhere
/// yet is placed: no road leads from there.
pub(super) fn go_there(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    place: PlaceId,
    at: Instant,
    events: &mut Vec<SimEvent>,
) -> Done {
    let named = match road_named(req) {
        Ok(m) => m,
        Err(reason) => return Done::fail(reason),
    };
    let time = match (named, crate::agents::where_at(st, pid, at)) {
        (Some(m), _) => Span::minutes(i64::from(m)),
        (None, None) => Span::ZERO,
        (None, Some(from)) => {
            let (road, told) = walk(st, or, pid, from, place, at);
            events.extend(told);
            road
        }
    };
    Done::ok(
        vec![Effect::Move {
            who: req.actor,
            to: we_contracts::effect::Location { place, pos: None },
        }],
        time,
    )
}

/// Distance between two sites in km on the planet (the radius of the bare world without a model).
pub(super) fn site_km(st: &WorldState, or: &WorldOracles, a: SiteId, b: SiteId) -> Option<f64> {
    let (x, y) = (st.sites.get(a)?, st.sites.get(b)?);
    let r = or
        .model
        .as_ref()
        .map(|m| m.planet.card().body.radius_km * 1000.0)
        .unwrap_or(or.bare.radius_m);
    let (p, q) = (
        we_core::geo::GeoPoint::new(x.lat, x.lon).ok()?,
        we_core::geo::GeoPoint::new(y.lat, y.lon).ok()?,
    );
    Some(p.distance_m(q, r) / 1000.0)
}

/// \[NEW\] Minutes until word from `a` has come to `b` on foot. None = a place not known.
pub(crate) fn word_minutes(
    st: &WorldState,
    or: &WorldOracles,
    a: SiteId,
    b: SiteId,
) -> Option<i64> {
    /// The pace of the law chain (we-society `WALK_M_S`).
    const WORD_MS: f64 = 1.4;
    if a == b {
        Some(0)
    } else {
        Some(trip_minutes(site_km(st, or, a, b)?, WORD_MS))
    }
}

/// \[NEW\] A way to another settlement for one person who sets out now.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Way {
    pub to: SiteId,
    pub km: f64,
    pub minutes: i64,
    pub mode: TravelMode,
    /// His own pace, m/s; None = he is carried.
    pub walk_ms: Option<f64>,
}

/// \[NEW\] The one source of a journey, for the judge and for the handler. The world's trips know the land, the
/// detour of the roads and the railway; on foot the time is the walker's own (`trip_minutes`). A world without a
/// planet has no ground and no water: there the way is the straight line. A planet without trips is a gap and a
/// refusal, never a straight line.
pub(super) fn way_to(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    to: SiteId,
    at: Instant,
) -> Result<Way, (RefusalCode, Option<Gap>)> {
    let Some(p) = st.people.get(pid).filter(|_| st.sites.contains(to)) else {
        return Err((RefusalCode::PlaceUnknown, None));
    };
    let from = p.core.site;
    if from == to {
        return Err((RefusalCode::AlreadyHere, None));
    }
    let unknown = |why: String| {
        (
            RefusalCode::PlaceNoRoad,
            Some(Gap::new("sim.travel.no_trip").about(why)),
        )
    };
    let trip = match (or.trips.as_ref(), or.model.is_some()) {
        (Some(t), _) => match t.trip(from, to, at.year()) {
            Ok(t) => t,
            Err(TripUnavailable::NoRoute) => return Err((RefusalCode::PlaceNoRoad, None)),
            Err(TripUnavailable::Unknown(why)) => {
                return Err(unknown(format!("{from:?}:{to:?}:{why}")))
            }
        },
        (None, true) => return Err(unknown("no trips".to_string())),
        (None, false) => match site_km(st, or, from, to).filter(|km| km.is_finite()) {
            Some(km) => Trip {
                km,
                minutes: 0,
                mode: TravelMode::Foot,
            },
            None => return Err((RefusalCode::PlaceNoRoad, None)),
        },
    };
    if trip.mode != TravelMode::Foot {
        return Ok(Way {
            to,
            km: trip.km,
            minutes: i64::from(trip.minutes),
            mode: trip.mode,
            walk_ms: None,
        });
    }
    match level_ms(st, or, pid, at).filter(|ms| *ms > 0.0) {
        Some(ms) => Ok(Way {
            to,
            km: trip.km,
            minutes: trip_minutes(trip.km, ms),
            mode: trip.mode,
            walk_ms: Some(ms),
        }),
        None => Err((RefusalCode::BodyImpossible, None)),
    }
}
