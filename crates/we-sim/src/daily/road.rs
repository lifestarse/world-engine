//! \[NEW\] Journeys between settlements: the days on the road and the arrival.

use super::*;
use crate::action::TRAVEL_DAY_SHARE;
use crate::state::{Journey, LeftHome};
use we_core::geo::GeoPoint;
use we_mind::agency::background::feel_day;

/// The next arrival after an instant: a fixed boundary of every advance, because from it on he acts and is seen
/// there.
pub fn next_arrival(st: &WorldState, after: Instant) -> Option<Instant> {
    st.people
        .values()
        .filter(|p| p.core.alive)
        .filter_map(|p| p.ext.journey.as_ref())
        .map(|j| j.arrive)
        .filter(|t| *t > after)
        .min()
}

/// He leaves: he is in no place, what ties him to his home stays there, and he is busy until he arrives, whoever
/// drives him.
pub(crate) fn set_out(st: &mut WorldState, pid: PersonId, j: Journey) {
    let day = st.clock_of(pid).local(j.depart).day;
    st.whereabouts.depart(ActorId::Person(pid), j.depart);
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let (address, home, displaced) = (
        p.ext.address.take(),
        p.ext.home.take(),
        p.ext.displaced.take(),
    );
    // Away from home already: what he had at this place was a lodging and nothing of it is kept.
    if p.ext.left.is_none() {
        p.ext.left = Some(LeftHome {
            site: j.from,
            since: day,
            address,
            home,
            displaced,
            job: p.econ.job.take(),
            lease: p.econ.home.take(),
        });
    }
    p.ext.arrived_work = None;
    p.ext.onscreen = Some(j.depart);
    let old = std::mem::replace(&mut p.plan.busy_until, j.arrive.minute().0);
    p.ext.journey = Some(j);
    st.schedule_wake(pid, Some(old));
}

/// Where the next stretch of a journey ends: the next midnight of the settlement he left, the arrival or his natural
/// death.
fn next_stop(st: &WorldState, pid: PersonId) -> Option<Instant> {
    let p = st.people.get(pid).filter(|p| p.core.alive)?;
    let j = p.ext.journey.as_ref()?;
    let end = j.arrive.min(p.core.dies).max(j.lived);
    let stop = st
        .clock_of(pid)
        .days_between(j.lived, end)
        .next()
        .map_or(end, |(_, t)| t);
    Some(stop)
}

/// Lives every journey up to `until`, all travellers together in time order. The stretches end at fixed instants and
/// never at `until`, so it does not matter how an advance is split nor on which path the days pass.
pub fn settle(st: &mut WorldState, or: &WorldOracles, until: Instant) -> Vec<(Instant, SimEvent)> {
    let mut out = Vec::new();
    let mut due: std::collections::BTreeSet<(Instant, PersonId)> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.on_road())
        .filter_map(|(id, _)| next_stop(st, id).map(|t| (t, id)))
        .collect();
    while let Some((t, pid)) = due.pop_first() {
        if t > until {
            break;
        }
        out.extend(stretch(st, or, pid, t));
        let Some(p) = st.people.get(pid).filter(|p| p.core.alive) else {
            continue;
        };
        if p.core.dies <= t {
            let dies = p.core.dies;
            let cause = crate::life::cause_of_span(st, or, pid);
            out.extend(apply_deaths_at(st, or, &[(pid, cause, dies)]));
        } else if p.ext.journey.as_ref().is_some_and(|j| j.arrive <= t) {
            out.extend(arrive(st, or, pid));
        } else {
            due.extend(next_stop(st, pid).map(|t| (t, pid)));
        }
    }
    out
}

/// One stretch of a journey, from where it is lived to `t`, within one day of the settlement he left: the effort of
/// the road, the meals out of his own purse, the air he walks in, his body, and at a midnight what falls due to him
/// and how he feels. The rows come in time order.
fn stretch(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    t: Instant,
) -> Vec<(Instant, SimEvent)> {
    let Some(j) = st
        .people
        .get(pid)
        .and_then(|p| p.ext.journey.clone())
        .filter(|j| t > j.lived)
    else {
        return Vec::new();
    };
    let span = t.since(j.lived).as_minutes_floor();
    let clock = st.clock_of(pid);
    let today = clock.local(t.saturating_add(Span::ms(-1))).day;
    let midnight = clock.day_start(today);
    let mut ev: Vec<SimEvent> = Vec::new();
    if let Some(ms) = j.walk_ms {
        match we_acts::walk_met(ms) {
            Some(met) => {
                // What he carries walks with him.
                let load_kg = crate::gear::gear_kg(st, pid);
                let body_kg = (st.people.get(pid).and_then(|p| p.body.as_ref()))
                    .map_or(0.0, |b| b.needs.reserves.kg);
                let met = we_body::locomotion::laden_met(met, body_kg, load_kg, ms);
                let walked = (span as f64 * TRAVEL_DAY_SHARE).round() as i64;
                if let Some(p) = st.people.get_mut(pid) {
                    p.ext.met_min += (met * 10.0 * walked as f64).round() as i64;
                    p.ext.met_cover_min += walked;
                }
            }
            None => ev.extend(st.gap("sim.travel.pace", format!("{pid:?}"))),
        }
    }
    // He buys at the nearer settlement. His purse is his own: his household is not with him.
    let shop = if t.since(j.depart) <= j.arrive.since(t) {
        j.from
    } else {
        j.to
    };
    ev.extend(sit_down(st, or, pid, shop, today, t, DayMode::OffScreen));
    let d = road_air(st, or, pid, &j, t, midnight, &mut ev);
    let has = crate::clothes::wardrobe(st, pid);
    let mut death = None;
    let mut gaps: Vec<(&'static str, String)> = Vec::new();
    let mut hands = None;
    if let Some(p) = st.people.get_mut(pid) {
        let before = p.body.as_ref().map(|b| b.hands_work());
        let lived = live_until(p, BodyRules::of(or), &d, &has, pid, t, true, true);
        ev.extend(lived.events);
        gaps.extend(
            p.body
                .as_ref()
                .and_then(|b| wound_row_gap(ActorId::Person(pid), b))
                .map(|about| (WOUND_ROW_GAP, about)),
        );
        gaps.extend(age_body(p, or, t).err().map(|about| (BODY_AGE_GAP, about)));
        // Who has no body lives the road all the same.
        p.cursor = p.cursor.max(t);
        let born = p.core.born;
        let (a, b) = (
            crate::vital::whole_years(born, midnight),
            crate::vital::whole_years(born, t),
        );
        if b > a && born <= midnight {
            ev.push(SimEvent::Birthday {
                who: pid,
                age: u32::try_from(b).unwrap_or(u32::MAX),
            });
        }
        if let Some(j) = p.ext.journey.as_mut() {
            j.lived = t;
        }
        death = lived.death;
        if death.is_none() {
            hands = before;
        }
    }
    for (code, about) in gaps {
        ev.extend(st.gap(code, about));
    }
    if let Some(before) = hands {
        ev.extend(crate::gear::let_go_of_lost(st, or, pid, before, t));
    }
    if clock.day_start(clock.local(t).day) == t {
        ev.extend(midnight_of(st, or, pid, clock.local(t).day, t));
    }
    let mut out = own_instants(ev, t);
    if let Some((cause, died)) = death {
        out.extend(apply_deaths_at(st, or, &[(pid, cause, died)]));
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

/// A midnight on the road, which starts `day` on the clock of the settlement he left: the pensions and other incomes
/// due are paid (his job and his lease wait at home), he feels the day, and its hours are settled.
fn midnight_of(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let temper = we_mind::mind::mood::temper(st.seed, pid);
    let Some(p) = st.people.get_mut(pid) else {
        return out;
    };
    let (had, missed) = (p.ext.off.had, p.ext.off.missed);
    feel_day(
        &mut p.mind,
        temper,
        at.minute().0,
        had,
        missed,
        false,
        &or.mind.mood,
    );
    p.ext.off.settle(at.minute().0);
    let econ0 = p.econ.clone();
    let shop = FoodAt::Market(p.core.site);
    let (fx, ev) = we_mind::effects::econ_day(&mut p.econ, pid, day, shop);
    if fx.is_empty() {
        return out;
    }
    match apply_effects(st, or, &fx, None, at) {
        Ok(rows) => {
            out.extend(ev.into_iter().map(SimEvent::Mind));
            out.extend(rows);
        }
        Err(e) => {
            if let Some(p) = st.people.get_mut(pid) {
                p.econ = econ0;
            }
            out.extend(st.gap("sim.daily.economy", format!("{pid:?}:{e}")));
        }
    }
    out
}

/// The point of the way between two others at the share `f` of it, on the great circle; the first one when they are
/// opposite points of the globe.
fn point_between(a: GeoPoint, b: GeoPoint, f: f64) -> GeoPoint {
    let (x, y) = (a.to_xyz(), b.to_xyz());
    let mix = [0, 1, 2].map(|i| x[i] * (1.0 - f) + y[i] * f);
    if mix.iter().map(|v| v * v).sum::<f64>() < 1e-18 {
        return a;
    }
    GeoPoint::from_xyz(mix)
}

/// The air of a stretch of the road that ends at `t`. On foot he walks in the open in the third of the day after the
/// night's sleep, as far as the heat lets him (`step_sheltered`), and is sheltered by a fire as at home the rest of it; who is carried is sheltered all the time. He wears
/// what he has with him.
fn road_air(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    j: &Journey,
    t: Instant,
    midnight: Instant,
    out: &mut Vec<SimEvent>,
) -> Dwelling {
    let of = |id: SiteId| {
        st.sites.get(id).map(|s| GeoPoint {
            lat_deg: s.lat,
            lon_deg: s.lon,
        })
    };
    let (from, to) = (of(j.from), of(j.to));
    // Both ends are sites of the world (`carry_out` refuses others); without one he is where the other is.
    let (a, b) = (
        from.or(to).unwrap_or(GeoPoint {
            lat_deg: 0.0,
            lon_deg: 0.0,
        }),
        to.or(from).unwrap_or(GeoPoint {
            lat_deg: 0.0,
            lon_deg: 0.0,
        }),
    );
    let whole = j.arrive.since(j.depart).as_seconds_f64();
    let gone =
        (j.lived.since(j.depart).as_seconds_f64() + t.since(j.depart).as_seconds_f64()) / 2.0;
    let here = point_between(
        a,
        b,
        if whole > 0.0 {
            (gone / whole).clamp(0.0, 1.0)
        } else {
            1.0
        },
    );
    let (lat, lon) = (here.lat_deg, here.lon_deg);
    let day_min = st.step_ctx(pid, t).day_min;
    let len = st
        .sites
        .get(j.from)
        .map_or(Span::minutes(day_min.round() as i64), |s| s.local_day.len);
    // Along a road there is wood, where a flame lives at all.
    let who = st.people.get(pid).and_then(|p| p.core.species);
    let warm = crate::sky::RoomWarmth {
        fire: crate::fires::makes_fire(st, or, j.from),
        ..crate::life::kind_or_human(or, who).warmth()
    };
    let since = t.saturating_add(-len);
    let mut slices = match crate::sky::shelter_slices(or, lat, lon, len, since, t, warm) {
        Some(s) => s,
        None => {
            out.extend(st.gap("sim.daily.no_weather", "road"));
            Vec::new()
        }
    };
    if let (Some(_), Some(wx)) = (j.walk_ms, or.weather.as_ref()) {
        let (sleep, stop) = (day_min / 3.0, 2.0 * day_min / 3.0);
        for s in &mut slices {
            let mid = s.from.saturating_add(Span::seconds(
                (s.to.since(s.from).as_seconds_f64() / 2.0) as i64,
            ));
            // Before the midnight lies the day before it.
            let m = (mid.since(midnight).as_seconds_f64() / 60.0).rem_euclid(day_min.max(1.0));
            if m < sleep || m >= stop {
                continue;
            }
            if let Some(w) = wx.at(lat, lon, mid) {
                let open = crate::sky::body_env(&w, or.place_at(lat, lon, mid), None, None, None);
                // When it is too hot to walk he rests in the shelter.
                s.other = Some(core::mem::replace(&mut s.env, open));
                s.walks = true;
            }
        }
    }
    let env = crate::sky::shelter_at(or, lat, lon, len, t, warm)
        .unwrap_or_else(|| crate::sky::place_env(or.place_at(lat, lon, t)));
    Dwelling {
        env,
        slices,
        ctx: StepCtx {
            day_min,
            local_min: 0.0,
        },
        active: false,
        since,
        midnight,
        day: st.clock_of(pid).local(midnight).day,
        foul: None,
    }
}

/// He arrives. First the settlement settles what it missed up to now, by the people who lived it; then he is present
/// there.
fn arrive(st: &mut WorldState, or: &WorldOracles, pid: PersonId) -> Vec<(Instant, SimEvent)> {
    let Some(j) = st.people.get(pid).and_then(|p| p.ext.journey.clone()) else {
        return Vec::new();
    };
    let (to, t) = (j.to, j.arrive);
    let mut out = Vec::new();
    if is_statistical(st, to) {
        if let Some((clock, done)) = st.sites.get(to).map(|s| (s.clock(st.epoch), s.daily_done)) {
            let day = clock.local(t).day;
            let at = clock.day_start(day);
            if at > done {
                out.extend(statistical_year(st, or, to, day, at));
            }
            out.extend(hazards_to_cursor(st, or, to));
        }
    }
    let lod = st.sites.get(to).map(|s| s.lod);
    let today = st.sites.get(to).map(|s| s.clock(st.epoch).local(t).day);
    let away = t.since(j.depart).as_minutes_floor();
    let mut lodge = false;
    if let Some(p) = st.people.get_mut(pid) {
        p.ext.journey = None;
        p.core.site = to;
        p.ext.trail.push((to, t));
        p.ext.acts_from = t;
        p.ext.onscreen = Some(t);
        // On the road he ate, drank, slept and washed as he lived it: the needs go along (as `pass_off_screen`).
        let x = &mut p.ext;
        for a in [
            &mut x.last_meal,
            &mut x.last_drink,
            &mut x.woke,
            &mut x.last_wash,
            &mut x.last_talk,
        ] {
            *a += away;
        }
        match p.ext.left.take_if(|l| l.site == to) {
            Some(l) => {
                (p.ext.address, p.ext.home, p.ext.displaced) = (l.address, l.home, l.displaced);
                // The rent of these months fell due and is owed.
                p.econ.home = l.lease;
                p.econ.job = l.job.map(|mut job| {
                    // No work, no wage: the payday comes that many days later (as in custody).
                    job.paid_to.0 += today.map_or(0, |d| (d.0 - l.since.0).max(0));
                    job
                });
                lodge = p.ext.address.is_none();
            }
            None => lodge = true,
        }
    }
    if let Some(l) = lod {
        st.lod.insert(pid, l);
    }
    // His home may have become a ruin meanwhile.
    let ruin = st
        .people
        .get(pid)
        .and_then(|p| p.ext.address)
        .is_some_and(|a| {
            st.sites
                .get(to)
                .and_then(|s| s.wide.damage.get(&a.to_string()))
                .is_some_and(|d| d.level >= we_hazards::local::DISPLACE_LEVEL)
        });
    if ruin || lodge {
        if let Some(p) = st.people.get_mut(pid) {
            (p.ext.address, p.ext.home) = (None, None);
        }
        out.extend(
            crate::homes::assign_new(st, &[pid].into_iter().collect())
                .into_iter()
                .map(|e| (t, e)),
        );
    }
    out.push((
        t,
        SimEvent::JourneyEnded {
            who: pid,
            site: to,
            at: t,
        },
    ));
    out
}
