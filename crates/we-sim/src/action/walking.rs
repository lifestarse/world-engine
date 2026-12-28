//! Walks and journeys: speed, distance, road time, who cannot walk, and where a person goes for work, home or a named place.

use super::*;

/// \[NEW\] The place an NPC goes to at `at` for what is done at home (sleep, meals, washing, rest),
/// wherever it stands: its roof (`roof_of`). It is the way back of who ran out of a lost or burning
/// home, once the fire is out or the place graph names the new dwelling. None = it is there already, has no
/// roof that stands (it stays where it is), never had a home place, or is not free to go.
pub(crate) fn way_home(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    let p = st.people.get(pid).filter(|p| goes_about(p) && !crate::law::in_custody(st, pid))?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    p.ext.home?;
    roof_of(st, pid, at).filter(|h| *h != here)
}

/// \[NEW\] Walking speed, m/s, that his own body (age, wounds, effort, carried gear) gives `pid` at `at` on
/// level open ground, nothing outside read. He sets out on his feet, also when he lies now. 0 = his legs
/// carry him nowhere; None = no such person, or one without a body.
pub(super) fn level_ms(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<f64> {
    let body = st.people.get(pid)?.body.as_ref()?;
    let mover = MoverView { lying: false, ..body.mover_view(crate::gear::gear_kg(st, pid), &st.step_ctx(pid, at), &or.body) };
    Some(speed_ms(&mover, Gait::Walk, &MoveEnv::default(), &or.body))
}

/// Minutes of a journey of `km` on foot at `ms` > 0 (w1 3.5.5: the walker's own speed and the share of the
/// day he walks). The slopes and the weather of a way of many days are not known, so they do not count.
pub(super) fn trip_minutes(km: f64, ms: f64) -> i64 {
    (km * 1000.0 / (ms * 60.0 * TRAVEL_DAY_SHARE)).ceil().min(9.0e15) as i64
}

/// \[NEW\] What the roads of the person's site say of the way between two places for a sound walker (1 m/s
/// everywhere): None = no roads known or no route. Nothing outside is read.
pub(super) fn sound_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, from: PlaceId, to: PlaceId) -> Option<f64> {
    or.roads.as_ref()?.road_minutes(st.people.get(pid)?.core.site, from, to, &WalkPace { outdoors_ms: 1.0, indoors_ms: 1.0 })
}

/// \[NEW\] Does nobody know the road between two different places of the person's site: no roads known, or no
/// route for a sound walker either?
pub(super) fn road_unknown(st: &WorldState, or: &WorldOracles, pid: PersonId, from: PlaceId, to: PlaceId) -> bool {
    from != to && !sound_minutes(st, or, pid, from, to).is_some_and(f64::is_finite)
}

/// \[NEW\] Is it the body that keeps `pid` from walking to `to` when he sets out at `at` (a leg that
/// carries nothing: speed 0, s09 3.5 "cannot walk")? An unknown road is no obstacle (0 minutes, w1 3.14),
/// except to a body that walks nowhere, neither outside nor on a floor. False when he is there already
/// and when his place or his speed is unknown.
pub(super) fn cannot_walk(st: &WorldState, or: &WorldOracles, pid: PersonId, to: we_core::id::PlaceId, at: Instant) -> bool {
    let Some(here) = st.whereabouts.place_of(ActorId::Person(pid)) else { return false };
    // Whose legs carry him on level ground gets on in any weather and on any terrain (they only slow him),
    // so neither the weather nor the slope is read for him. Only a configured walking speed of 0 on ice
    // stops a sound walker: then the road decides.
    if level_ms(st, or, pid, at).is_none_or(|ms| ms > 0.0 && or.body.cfg.ice_speed.walk > 0.0) {
        return false;
    }
    match or.road_time(st, pid, here, to, at) {
        RoadTime::Minutes(_) => false,
        RoadTime::CannotWalk => true,
        RoadTime::Unknown => WalkPace::of(st, or, pid, at).is_some_and(|p| p.outdoors_ms <= 0.0 && p.indoors_ms <= 0.0),
    }
}

/// \[NEW\] The road of a verb that is itself a walk (`flee`, "go to place"): its time at the person's own
/// pace when he sets out at `at`, and the gaps of its open ground (`oracles::road_gaps`), in one reading
/// of the outside. An unknown road takes 0 minutes and is the gap `ROAD_GAP`; `facts_of` refused whoever
/// cannot walk it.
pub(super) fn walk(st: &mut WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId, at: Instant) -> (Span, Vec<SimEvent>) {
    let (road, ground) = crate::agents::road_and_ground(st, or, pid, from, to, at);
    let gaps = if road == 0 && road_unknown(st, or, pid, from, to) {
        vec![(ROAD_GAP, ROAD_ABOUT)]
    } else if road > 0 && crate::agents::road_outside(st, or, pid, from, to) {
        crate::oracles::road_gaps(ground.as_ref())
    } else {
        Vec::new()
    };
    let told = gaps.into_iter().filter_map(|(code, about)| st.gap(code, about)).collect();
    (Span::minutes(i64::from(road)), told)
}

/// Whether the daily round may move a person: an NPC no scene and no squad holds.
pub(super) fn goes_about(p: &crate::state::Person) -> bool {
    p.control == ControlKind::Npc && p.scene_held.is_none() && p.ext.squad.is_none()
}

/// Where an NPC's daily verb takes it when it starts at `at` (w1 3.14 commute): its workplace for
/// `work` when it is elsewhere; home (`way_home`) for the other household verbs but drink and talk,
/// and from the workplace for any verb but those, `flee` and "go to place", which walk their own
/// road from where the person stands. None = it stays where it is (or it is
/// not an NPC, has no such place, or is not placed: travellers are not moved).
pub fn commute_target(st: &WorldState, pid: PersonId, verb: &str, at: Instant) -> Option<PlaceId> {
    use we_mind::person::verbs::verb;
    let p = st.people.get(pid).filter(|p| goes_about(p))?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    if verb == verb::WORK {
        return work.filter(|w| *w != here);
    }
    if verb == verb::DRINK || verb == verb::TALK || verb == FLEE || verb == GO_TO_PLACE {
        return None;
    }
    if work != Some(here) && entry(verb).is_none_or(|e| e.handler != Handler::Household) {
        return None;
    }
    way_home(st, pid, at)
}

/// The road of "go to place" (w1 3.21.5) from `from` to `place` when the person sets out at `at`: the
/// `road_min` the request names, else the road the world knows at his own pace (`walk`). A road known to
/// lead nowhere (infinite, `RoadOracle::road_minutes`) is a failure; an unknown one takes no time and is
/// the gap `ROAD_GAP`. Whoever stands nowhere yet (`from` None) is placed: no road leads from there.
pub(super) fn go_there(st: &mut WorldState, or: &WorldOracles, pid: PersonId, req: &ActionRequest, from: Option<PlaceId>, place: PlaceId, at: Instant, events: &mut Vec<SimEvent>) -> Done {
    let named = match optional_arg(req, "road_min", "args.road_min", |v| v.as_u64().and_then(|m| u32::try_from(m).ok())) {
        Ok(m) => m,
        Err(reason) => return Done::fail(reason),
    };
    let time = match (named, from) {
        (Some(m), _) => Span::minutes(i64::from(m)),
        (None, None) => Span::ZERO,
        (None, Some(from)) if sound_minutes(st, or, pid, from, place) == Some(f64::INFINITY) => return Done::fail("place.no_road"),
        (None, Some(from)) => {
            let (road, told) = walk(st, or, pid, from, place, at);
            events.extend(told);
            road
        }
    };
    Done::ok(vec![Effect::Move { who: req.actor, to: we_contracts::effect::Location { place, pos: None } }], time)
}

/// Distance between two sites in km on the planet (Earth radius only when no model is attached).
pub(super) fn site_km(st: &WorldState, or: &WorldOracles, a: SiteId, b: SiteId) -> Option<f64> {
    let (x, y) = (st.sites.get(a)?, st.sites.get(b)?);
    let r = or.model.as_ref().map(|m| m.planet.card().body.radius_km * 1000.0).unwrap_or(we_core::units::R_EARTH_M);
    let (p, q) = (we_core::geo::GeoPoint::new(x.lat, x.lon).ok()?, we_core::geo::GeoPoint::new(y.lat, y.lon).ok()?);
    Some(p.distance_m(q, r) / 1000.0)
}
