//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::{road_gaps, WalkPace, WorldOracles, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
use crate::sky::{OutsideGround, MUD_GAP, SNOW_GAP};
use crate::state::WorldState;
use std::cell::{Cell, RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::ActionRequest;
use we_contracts::body::BodyEnv;
use we_contracts::keys::VerbKey;
use we_core::id::{PersonId, SiteId};
use we_core::sched::Lod;
use we_core::time::Instant;
use we_mind::agency::queue::{default_verbs, DailyWorld, Plan, PlanInputs};
use we_mind::agency::schedule::Role;
use we_mind::{AgentView, Econ};

/// Default NPC turns per explicit step (w1 3.9 `STEP_LIMIT`).
pub const STEP_LIMIT: usize = 32;
/// Hard maximum of an explicit step (`STEP_MAX`).
pub const STEP_MAX: usize = 64;

/// Who acts (w1 3.14 `actors`, generalised): alive NPC persons of Active sites with a body,
/// not in a squad, not held by a scene, not in custody. Sorted by id.
pub fn actors(st: &WorldState, site: Option<SiteId>) -> Vec<PersonId> {
    st.people
        .iter()
        .filter(|(_, p)| site.is_none_or(|s| s == p.core.site))
        .filter(|(_, p)| st.sites.get(p.core.site).is_some_and(|s| s.lod == Lod::Active))
        .filter(|(id, _)| crate::contacts::goes_about(st, *id))
        .map(|(id, _)| id)
        .collect()
}

/// Commute lead (w1 3.14 `road_lead`): minutes from where the person stands to the workplace when he
/// sets out at `at` (his own pace on the ground and in the light of that moment);
/// 0 when already at work, without a workplace, nowhere, in transit, or when the road is unknown or
/// he cannot walk it.
pub fn road_lead(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> u32 {
    role_road_minutes(st, or, pid, Role::Work, at)
}

/// \[NEW\] `road_lead` in the `outside` of his site at `at` (`sky::outside_body_env`), for a caller that
/// asks for many people of one site at one moment. `outside` is called only when there is a road to walk.
pub fn road_lead_in<'a>(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant, outside: impl FnOnce() -> &'a BodyEnv) -> u32 {
    if or.roads.is_none() {
        return 0;
    }
    role_road(st, pid, Role::Work, at).map_or(0, |(from, to)| whole_minutes(or.road_minutes_in(st, pid, from, to, at, outside())))
}

/// Road minutes as whole minutes of a plan; an unknown road is 0 (w1 3.14).
fn whole_minutes(road: Option<f64>) -> u32 {
    match road {
        Some(m) if m.is_finite() && m > 0.0 => m.ceil().min(f64::from(u32::MAX)) as u32,
        _ => 0,
    }
}

/// Road minutes between two places of a person's site when he sets out at `at`; 0 when they are the
/// same place, the road or his speed is unknown, or he cannot walk it. The 0 is only for a lead and
/// for an unknown road (w1 3.14): `action::run` moves nobody whose body does not carry him.
pub(crate) fn road_between(st: &WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId, at: Instant) -> u32 {
    road_and_ground(st, or, pid, from, to, at).0
}

/// \[NEW\] `road_between` with the open ground outside that its pace was read from, in one reading of the
/// weather, for whoever walks the road and tells what is undecided on it (`oracles::road_gaps`). None
/// when nothing outside was read (no road to walk) or without weather.
pub(crate) fn road_and_ground(st: &WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId, at: Instant) -> (u32, Option<OutsideGround>) {
    let Some(p) = st.people.get(pid).filter(|_| from != to && or.roads.is_some()) else { return (0, None) };
    let (outside, ground) = crate::sky::outside_body_env_ground(st, or, p.core.site, at);
    (whole_minutes(or.road_minutes_in(st, pid, from, to, at, &outside)), ground)
}

/// \[NEW\] Does the known road between two places of a person's site cross open ground? The road is asked
/// for a walker who moves on floors only (`RoadOracle`: a pace that does not get there has no minutes),
/// so the rule for what lies inside stays the one of the road itself (`oracles::walk_minutes`). Only
/// such a road depends on mud and snow. True also for a road nobody knows: nothing says that it stays inside.
pub fn road_outside(st: &WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId) -> bool {
    let floors_only = WalkPace { outdoors_ms: 0.0, indoors_ms: 1.0 };
    let inside = or.roads.as_ref().zip(st.people.get(pid)).and_then(|(roads, p)| roads.road_minutes(p.core.site, from, to, &floors_only));
    !inside.is_some_and(f64::is_finite)
}

/// Road minutes a role costs before its request runs (w1 3.14, line 813: "run the chosen request
/// at pm + road"), chosen at `at`: the commute to the workplace for work, the way home from wherever
/// the person stands for the roles done at home (`action::way_home`, the place
/// `action::commute_target` moves the person to). Drinking and talking happen where the person
/// stands; fleeing pays its own road (`flee`). The person sets out at `at`.
pub fn role_road_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, role: Role, at: Instant) -> u32 {
    role_road(st, pid, role, at).map_or(0, |(from, to)| road_between(st, or, pid, from, to, at))
}

/// The two ends of the road of `role_road_minutes`; None = the role is done where he stands (or he is
/// nowhere).
fn role_road(st: &WorldState, pid: PersonId, role: Role, at: Instant) -> Option<(we_core::id::PlaceId, we_core::id::PlaceId)> {
    let here = st.whereabouts.place_of(we_core::id::ActorId::Person(pid))?;
    let to = match role {
        Role::Work => st.people.get(pid)?.econ.job.as_ref()?.place?,
        Role::Drink | Role::Talk | Role::Flee => return None,
        _ => action::way_home(st, pid, at)?,
    };
    (to != here).then_some((here, to))
}

/// A gap of the ground of a road: code and subject (`oracles::road_gaps`).
type RoadGap = (&'static str, &'static str);

struct Daily<'a> {
    st: &'a mut WorldState,
    or: &'a WorldOracles,
    exec: &'a mut dyn ActExecutor,
    events: Vec<SimEvent>,
    actors: Vec<PersonId>,
    /// The economy each actor plans with: its own plus its household purse (`household`).
    pooled: BTreeMap<PersonId, Econ>,
    /// The last commute lead asked for: person, personal minute, minutes. One decision asks for it in
    /// the view, for the road of the Work role and again on every retry; an action that ran ends it.
    lead: Cell<Option<(PersonId, i64, u32)>>,
    /// The outside of each site as its roads read it. The queue pops its turns in time order, so the
    /// last minute of a site is enough.
    outside: RefCell<BTreeMap<SiteId, Outside>>,
    /// What is undecided on the road of the turn being judged (`Daily::undecided_ground`).
    ground_gaps: RefCell<Vec<RoadGap>>,
    /// The gaps of roads the world already reported. Each is told once, so no further road is examined
    /// for it.
    told: BTreeSet<RoadGap>,
}

/// The outside of a site at personal minute `pm`, and its terrain slope, which never changes.
struct Outside {
    slope_deg: Option<f64>,
    pm: i64,
    env: BodyEnv,
    /// The open ground `env` was read from; None without weather.
    ground: Option<OutsideGround>,
}

impl<'a> Daily<'a> {
    fn new(st: &'a mut WorldState, or: &'a WorldOracles, exec: &'a mut dyn ActExecutor, actors: Vec<PersonId>) -> Daily<'a> {
        let pooled = Self::pool(st, &actors);
        let seen = |(code, about): &RoadGap| st.gaps.seen().any(|(c, a)| c.as_str() == *code && a == Some(*about));
        let told = [(MUD_GAP, ROAD_MUD_ABOUT), (SNOW_GAP, ROAD_SNOW_ABOUT)].into_iter().filter(seen).collect();
        Daily { st, or, exec, events: Vec::new(), actors, pooled, lead: Cell::new(None), outside: RefCell::default(), ground_gaps: RefCell::default(), told }
    }
    /// `road_lead` of a person who sets out at personal minute `pm`.
    fn lead(&self, pid: PersonId, pm: i64) -> u32 {
        match self.lead.get() {
            Some((who, at, road)) if (who, at) == (pid, pm) => road,
            _ => {
                let road = self.road(pid, Role::Work, pm);
                self.lead.set(Some((pid, pm, road)));
                road
            }
        }
    }
    /// `role_road_minutes` of a person who sets out at personal minute `pm`, with the outside of his
    /// site read once per minute for everybody.
    fn road(&self, pid: PersonId, role: Role, pm: i64) -> u32 {
        let (Some((from, to)), Some(site)) = (role_road(self.st, pid, role, Instant::at_minute(pm)), self.st.people.get(pid).map(|p| p.core.site)) else { return 0 };
        let out = self.outside_at(site, pm);
        whole_minutes(self.or.road_minutes_in(self.st, pid, from, to, Instant::at_minute(pm), &out.env))
    }
    /// The outside of a site at personal minute `pm`, read when the kept one is of another minute.
    fn outside_at(&self, site: SiteId, pm: i64) -> RefMut<'_, Outside> {
        let read = |slope_deg: Option<f64>| {
            let (env, ground) = crate::sky::outside_body_env_on(self.st, self.or, site, Instant::at_minute(pm), slope_deg);
            Outside { slope_deg, pm, env, ground }
        };
        let mut out = RefMut::map(self.outside.borrow_mut(), |kept| kept.entry(site).or_insert_with(|| read(crate::sky::site_slope(self.st, self.or, site))));
        if out.pm != pm {
            let slope_deg = out.slope_deg;
            *out = read(slope_deg);
        }
        out
    }
    /// The gaps, not told yet, of the open ground that the road of `role` crosses at personal minute `pm`
    /// (undecided mud, s01 3.9; older snow, s09 3.16). The ground is the one his pace was read from
    /// (`outside_at`); the road is asked only when there is something to tell.
    fn undecided_ground(&self, pid: PersonId, role: Role, pm: i64) -> Vec<RoadGap> {
        let (Some((from, to)), Some(site)) = (role_road(self.st, pid, role, Instant::at_minute(pm)), self.st.people.get(pid).map(|p| p.core.site)) else { return Vec::new() };
        let gaps = road_gaps(self.outside_at(site, pm).ground.as_ref());
        let open: Vec<RoadGap> = gaps.into_iter().filter(|g| !self.told.contains(g)).collect();
        if open.is_empty() || !road_outside(self.st, self.or, pid, from, to) {
            return Vec::new();
        }
        open
    }
    fn pool(st: &WorldState, ids: &[PersonId]) -> BTreeMap<PersonId, Econ> {
        ids.iter().filter_map(|id| crate::household::pooled_econ(st, *id).map(|e| (*id, e))).collect()
    }
    /// After `pid` acted: its purse and the purse of everybody who shares it changed.
    fn repool(&mut self, pid: PersonId) {
        let head = crate::household::purse_head(self.st, pid).unwrap_or(pid);
        let touched: Vec<PersonId> = self.actors.iter().copied().filter(|o| *o == pid || *o == head || crate::household::purse_head(self.st, *o) == Some(head)).collect();
        for o in touched {
            if let Some(e) = crate::household::pooled_econ(self.st, o) {
                self.pooled.insert(o, e);
            }
        }
    }
}

/// \[NEW\] The sleep pressure of a person at `at` as the minutes awake that build it (s06 3.2), read off the
/// body without stepping it. Who still lies in a sleep has not slept it off: it is the pressure he went to
/// bed with. None without a body.
fn sleep_pressure(p: &crate::state::Person, at: Instant) -> Option<u32> {
    let b = p.body.as_ref()?;
    // On the body's own clock, which a fold leaves behind the world's.
    let t = b.now_min() + at.since(p.cursor).as_seconds_f64() / 60.0;
    let s = &b.needs.sleep;
    // Less than a minute is the rounding of the anchor: that sleep is over.
    let abed = s.asleep && s.since <= t && s.until - t >= 1.0;
    Some(we_body::needs::awake_equiv_min(if abed { s.s0 } else { s.s_at(t) }) as u32)
}

/// The NPC's view at personal minute `pm` (w1 3.14, s07 8): needs, shift, mood, personality, fear,
/// talk partners among `actors` and the closeness to each of them. The shift is the bare one of the
/// job: the queue's view (`Daily::view`) starts it earlier by the commute.
pub(crate) fn agent_view(st: &WorldState, or: &WorldOracles, actors: &[PersonId], pid: PersonId, pm: i64) -> AgentView {
    let at = Instant::at_minute(pm);
    let lt = st.clock_of(pid).local(at);
    let cal = crate::time::week_calendar(st.seed);
    let p = st.people.get(pid);
    let job = p.and_then(|p| p.econ.job.as_ref()).filter(|j| j.employed());
    let since = |m: i64| Some((pm - m).clamp(0, i64::from(u32::MAX)) as u32);
    let cfg = &or.mind;
    let site = p.map(|p| p.core.site);
    let rent_overdue = p.and_then(|p| p.econ.home.as_ref()).filter(|h| h.rent.0 > 0 && lt.day >= h.paid_to).map(|h| ((lt.day.0 - h.paid_to.0).max(0) as u64 * u64::from(lt.day_minutes)).min(u64::from(u32::MAX)) as u32);
    AgentView {
        id: pid,
        seed: st.seed,
        pm,
        day_minutes: lt.day_minutes,
        workday: job.is_some_and(|j| cal.is_workday(lt.day, j.workdays)),
        shift_std: job.and_then(|j| j.shift.as_ref()).map(|s| s.to_std(lt.day_minutes)),
        awake_min: p.and_then(|p| since(p.ext.woke)),
        food_min: p.and_then(|p| since(p.ext.last_meal)),
        drink_min: p.and_then(|p| since(p.ext.last_drink)),
        mood_p: p.map(|p| p.mind.mood_at(we_mind::mind::mood::temper(st.seed, pid), pm, &cfg.mood).0).unwrap_or(0),
        // Filled by the queue from the live plan (the stored plan is stale inside a step).
        last: None,
        partners: actors.iter().copied().filter(|o| *o != pid && st.people.get(*o).map(|x| x.core.site) == site).collect(),
        refused: Default::default(),
        // Personality (s07 8.4) and the trait-scaled social need (8.3), on by default.
        traits: Some(we_mind::mind::traits::traits_of(st.seed, pid)),
        stress: p.map(|p| p.mind.stress_at(pm, &cfg.mood)).unwrap_or(0),
        sleep_pressure_min: p.and_then(|p| sleep_pressure(p, at)),
        wash_min: p.and_then(|p| since(p.ext.last_wash)),
        talk_min: p.and_then(|p| since(p.ext.last_talk)),
        rent_overdue_min: rent_overdue,
        // The stored anchor decays with FEAR_HALF_MIN (s07 8.5).
        fear: p.map(|p| p.mind.fear.at(pm, &cfg.morale)).unwrap_or(0.0),
        partner_close: partner_close(st, or, actors, pid, pm),
    }
}

/// Closeness to each talk partner (s07 8.4 partner choice), kin read from their kin base.
fn partner_close(st: &WorldState, or: &WorldOracles, actors: &[PersonId], pid: PersonId, pm: i64) -> BTreeMap<PersonId, i8> {
    let Some(p) = st.people.get(pid) else { return BTreeMap::new() };
    let day_min = st.sites.get(p.core.site).map(|s| s.day_min).unwrap_or(1440);
    actors
        .iter()
        .copied()
        .filter(|o| *o != pid && st.people.get(*o).map(|x| x.core.site) == Some(p.core.site))
        .map(|o| {
            let bases = crate::kin::pair_bases(st, pid, o);
            (o, st.ties.value(pid, o, we_mind::person::ties::TieAxis::Close, pm, &bases, day_min, &or.mind.ties))
        })
        .collect()
}

impl DailyWorld for Daily<'_> {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        let mut v = agent_view(self.st, self.or, &self.actors, pid, pm);
        if v.shift_std.is_some() {
            v.shift_std = crate::time::shift_with_road(v.shift_std, self.lead(pid, pm), v.day_minutes);
        }
        v
    }
    fn road_minutes(&self, pid: PersonId, role: Role, pm: i64) -> u32 {
        let road = match role {
            Role::Work => self.lead(pid, pm),
            _ => self.road(pid, role, pm),
        };
        // The queue asks just before it runs the turn, so the gaps belong to that turn (`run`).
        *self.ground_gaps.borrow_mut() = if road > 0 { self.undecided_ground(pid, role, pm) } else { Vec::new() };
        road
    }
    fn local_minute(&self, pid: PersonId, pm: i64) -> u32 {
        self.st.clock_of(pid).local(Instant::at_minute(pm)).minute
    }
    fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
        let mut m = default_verbs(self.or.mind.agency.planner);
        // The Flee role's step (we-mind planner: "flee") is a catalogue verb of this crate.
        if let Ok(k) = VerbKey::new(crate::action::FLEE) {
            m.insert(k, Role::Flee);
        }
        m
    }
    fn econ(&self, pid: PersonId) -> Option<&Econ> {
        self.pooled.get(&pid).or_else(|| self.st.people.get(pid).map(|p| &p.econ))
    }
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs {
        let lt = self.st.clock_of(pid).local(Instant::at_minute(pm));
        let ref_income = self.st.people.get(pid).and_then(|p| self.st.sites.get(p.core.site)).map(|s| s.ref_income).unwrap_or_default();
        PlanInputs { ref_income, cal: crate::time::week_calendar(self.st.seed), day: lt.day, minute: lt.minute, day_minutes: lt.day_minutes, to_wake: None, to_shift_end: None }
    }
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let undecided = self.ground_gaps.take();
        let (out, ev) = action::run(self.st, self.or, self.exec, req, Some(Instant::at_minute(at)));
        self.events.extend(ev);
        if out.n > 0 {
            self.repool(pid);
            // It may have moved or hurt somebody. A refusal (n = 0) changes nothing.
            self.lead.set(None);
            // He walked a road whose ground was undecided at the minute he set out.
            for (code, about) in undecided {
                self.events.extend(self.st.gap(code, about));
                self.told.insert((code, about));
            }
        }
        if out.n > 0 {
            Ok(out.cost.minutes)
        } else {
            Err(out.code().map(|c| c.as_str().to_string()).unwrap_or_else(|| "refused".to_string()))
        }
    }
}

/// Runs NPC turns due at or before `clock`, at most `limit`, in `(busy_until, id)` order. The
/// world clock never moves here. Returns the number of turns taken.
pub fn run_npcs(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, clock: Instant, limit: usize) -> (usize, Vec<SimEvent>) {
    let ids = actors(st, None);
    let mut plans: BTreeMap<PersonId, Plan> = ids.iter().filter_map(|id| st.people.get(*id).map(|p| (*id, p.plan.clone()))).collect();
    let before: BTreeMap<PersonId, i64> = plans.iter().map(|(id, p)| (*id, p.busy_until)).collect();
    let (turns, events) = {
        let mut w = Daily::new(st, or, exec, ids);
        let rep = we_mind::step_people(&mut w, &mut plans, clock.minute().0, limit, &or.mind);
        (rep.turns, w.events)
    };
    for (id, plan) in plans {
        let old = before.get(&id).copied();
        let Some(p) = st.people.get_mut(id) else { continue };
        if !p.core.alive {
            continue;
        }
        let changed = old != Some(plan.busy_until);
        // A squad or custody assigned during the step wins over the scheduler's label.
        let keep_where = p.ext.squad.is_some();
        let where_ = p.plan.where_;
        p.plan = plan;
        if keep_where {
            p.plan.where_ = where_;
        }
        if changed {
            st.schedule_wake(id, old);
        }
    }
    (turns, events)
}

/// Explicit NPC step (w1 3.9 `step_people`): `limit` outside 1..=64 is an error.
pub fn step_people(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, limit: usize) -> SimResult<(usize, Vec<SimEvent>)> {
    if !(1..=STEP_MAX).contains(&limit) {
        return Err(bad("limit", "1..=64"));
    }
    let now = st.now;
    Ok(run_npcs(st, or, exec, now, limit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::daily::advance_minutes;
    use crate::oracles::{GraphRoads, RoadOracle, WeatherOracle, WeatherSample};
    use crate::tests::{oracles, req, site_a, world};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, Location};
    use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium, WoundKind};
    use we_contracts::space::{Link, Place, PlaceGraph};
    use we_core::id::{ActorId, PlaceId, WorldSeed};

    const HOME: PlaceId = PlaceId(1);
    const STREET: PlaceId = PlaceId(2);
    const WORK: PlaceId = PlaceId(3);

    /// home - street - work, 600 m each under the open sky.
    fn roads() -> GraphRoads {
        let spot = |id: PlaceId, kind: PlaceKind, light: Light| Place { id, kind, name: String::new(), capacity: None, light, medium: PlaceMedium::Land, cell: None, hide_spots: None, cover: None, area_m2: None, parent: None, address: None, tags: Vec::new(), sky_light: None, biome: None, sight_path_m: None };
        let link = |a: PlaceId, b: PlaceId, kind: LinkKind| Link { a, b, kind, length_m: Some(600.0), door_id: None };
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places: vec![spot(HOME, PlaceKind::Room, Light::Indoor), spot(STREET, PlaceKind::Street, Light::Outdoor), spot(WORK, PlaceKind::Market, Light::Outdoor)],
            links: vec![link(HOME, STREET, LinkKind::Door), link(STREET, WORK, LinkKind::Street)],
            doors: Vec::new(),
            home: None,
            work: None,
        };
        GraphRoads { graphs: [(site_a(), graph)].into_iter().collect(), opts: Default::default() }
    }

    fn put(st: &mut WorldState, or: &WorldOracles, pid: PersonId, place: PlaceId) {
        let now = st.now;
        crate::effects::apply_effects(st, or, &[Effect::Move { who: ActorId::Person(pid), to: Location { place, pos: None } }], None, now).expect("move");
    }

    fn place_of(st: &WorldState, pid: PersonId) -> Option<PlaceId> {
        st.whereabouts.place_of(ActorId::Person(pid))
    }

    /// The shared world with its postman living at HOME, working at WORK and standing at `here`.
    fn commuter(seed: u64, or: &WorldOracles, here: PlaceId) -> (WorldState, PersonId) {
        let (mut st, ids) = world(seed, or);
        let me = ids[2];
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(HOME);
        p.econ.job.as_mut().expect("a postman has a job").place = Some(WORK);
        put(&mut st, or, me, here);
        (st, me)
    }

    fn tie_the_leg(st: &mut WorldState, pid: PersonId) {
        let mut w = we_body::types::Wound::new(we_checks::WoundId(1), we_core::scale::BodyPart::LeftLeg, WoundKind::Cut, 1, 0.0, st.now);
        w.tourniquet_s = Some(0.0);
        st.people.get_mut(pid).and_then(|p| p.body.as_mut()).expect("body").wounds.push(w);
    }

    /// The first minute from now on at which the person is on shift, and still is two hours later.
    fn on_shift(st: &WorldState, pid: PersonId) -> i64 {
        let cal = crate::time::week_calendar(st.seed);
        let job = st.people.get(pid).and_then(|p| p.econ.job.as_ref()).expect("job");
        let works = |m: i64| {
            let lt = st.clock_of(pid).local(Instant::at_minute(m));
            we_mind::person::work::on_shift(job, &cal, lt.day, lt.minute, lt.day_minutes)
        };
        let now = st.now.minute().0;
        (now..now + 8 * 1440).find(|m| works(*m) && works(*m + 120)).expect("a shift within a week")
    }

    /// Dry and snowy spells of `spell` minutes, the first one from minute `from` on being dry.
    struct Spells {
        from: i64,
        spell: i64,
    }
    impl WeatherOracle for Spells {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let snow = if (at.minute().0 - self.from).div_euclid(self.spell).rem_euclid(2) == 1 { 2.0 } else { 0.0 };
            Some(WeatherSample { air_c: -10.0, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: snow, snow_mm_h: snow, fog: false })
        }
    }

    /// A leg under a tourniquet carries nobody: the queue neither brings him home from fear nor to work.
    #[test]
    fn who_cannot_walk_neither_flees_nor_commutes() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        for tied in [false, true] {
            let start = |here: PlaceId| {
                let (mut st, me) = commuter(62, &or, here);
                if tied {
                    tie_the_leg(&mut st, me);
                }
                (st, me)
            };
            let (mut st, me) = start(STREET);
            let now = st.now;
            let p = st.people.get_mut(me).expect("me");
            p.mind.fear = we_mind::mind::morale::FearAnchor { m: now.minute().0, v: 90.0 };
            p.plan.busy_until = now.minute().0;
            let (_, ev) = run_npcs(&mut st, &or, &mut NoExecutor, now, STEP_LIMIT);
            let fled = ev.iter().find_map(|e| match e {
                SimEvent::Action { actor, verb, done: true, cost, .. } if *actor == ActorId::Person(me) && verb.as_str() == action::FLEE => Some(cost.minutes),
                _ => None,
            });
            if tied {
                assert_eq!((fled, place_of(&st, me)), (None, Some(STREET)), "{ev:?}");
            } else {
                assert!(fled.is_some_and(|m| m > 0), "{ev:?}");
                assert_eq!(place_of(&st, me), Some(HOME));
            }

            let (mut st, me) = start(HOME);
            let pm = on_shift(&st, me);
            let mut exec = NoExecutor;
            let mut d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            let road = d.road_minutes(me, Role::Work, pm);
            assert_eq!(road == 0, tied, "{road} minutes");
            let worked = d.run(me, &req(me, "work"), pm + i64::from(road));
            assert_eq!(worked.is_ok(), !tied, "{worked:?}");
            assert_eq!(place_of(&st, me), Some(if tied { HOME } else { WORK }));
        }
    }

    /// The scheduler reads the road at the personal minute of the turn, not at the world clock.
    #[test]
    fn the_queue_reads_the_commute_at_the_personal_minute() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        let (mut st, me) = commuter(63, &or, HOME);
        let dry = st.now.minute().0;
        let snow = dry + 600;
        or.weather = Some(Arc::new(Spells { from: dry - 300, spell: 600 }));
        let mut exec = NoExecutor;
        let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
        let roads = [dry, snow].map(|pm| d.road_minutes(me, Role::Work, pm));
        assert!(roads[0] > 0 && roads[1] > roads[0], "dry and snow: {roads:?}");
        for (pm, road) in [dry, snow].into_iter().zip(roads) {
            let bare = agent_view(d.st, &or, &d.actors, me, pm).shift_std.expect("shift").0;
            let led = d.view(me, pm).shift_std.expect("shift").0;
            assert_eq!((i64::from(bare) - i64::from(led)).rem_euclid(1440), i64::from(road), "minute {pm}");
        }
        drop(d);
        // The way home from work is another arm of `road_minutes`.
        put(&mut st, &or, me, WORK);
        let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
        let home = [dry, snow].map(|pm| d.road_minutes(me, Role::Sleep, pm));
        assert!(home[0] > 0 && home[1] > home[0], "home in dry and snow: {home:?}");
    }

    /// Commutes in changing weather do not depend on how an advance is cut into calls.
    #[test]
    fn commutes_in_changing_weather_are_step_size_independent() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        // Spells of 5 hours: a commute rarely has the weather of the midnight an advance step starts at.
        or.weather = Some(Arc::new(Spells { from: 0, spell: 300 }));
        let total = 8 * 1440;
        let go = |steps: &[i64]| {
            let (mut st, me) = commuter(64, &or, HOME);
            let ev: Vec<SimEvent> = steps.iter().flat_map(|s| advance_minutes(&mut st, &or, &mut NoExecutor, *s).expect("advance")).collect();
            let arrivals: Vec<Instant> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Arrived { who, place: WORK, at } if *who == ActorId::Person(me) => Some(*at),
                    _ => None,
                })
                .collect();
            (st.fingerprint().expect("fp"), arrivals)
        };
        let one = go(&[total]);
        assert!(one.1.len() > 1, "he walked to work: {:?}", one.1);
        let mut small = vec![97; (total / 97) as usize];
        small.push(total % 97);
        assert_eq!(one, go(&small));
        assert_eq!(one, go(&[1000, 1777, total - 2777]));
    }

    struct Counted(AtomicU32);
    impl RoadOracle for Counted {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(13.0)
        }
    }

    /// One decision asks for its commute once, a person without a shift never, and an action that ran
    /// ends the remembered answer.
    #[test]
    fn a_decision_reads_its_commute_once() {
        let mut or = oracles(false);
        let asked = Arc::new(Counted(AtomicU32::new(0)));
        or.roads = Some(asked.clone());
        let count = || asked.0.load(Ordering::Relaxed);
        let (mut st, me) = commuter(65, &or, HOME);
        let pm = on_shift(&st, me);
        let mut exec = NoExecutor;
        {
            let mut d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            for _ in 0..3 {
                d.view(me, pm);
                assert_eq!(d.road_minutes(me, Role::Work, pm), 13);
            }
            assert_eq!(count(), 1);
            assert_eq!(d.road_minutes(me, Role::Work, pm + 1), 13);
            assert_eq!(count(), 2, "another minute is another road");
            assert_eq!(d.road_minutes(me, Role::Work, pm), 13);
            d.run(me, &req(me, "work"), pm + 13).expect("work");
            assert_eq!(d.road_minutes(me, Role::Work, pm), 0, "he is at work now");
        }
        put(&mut st, &or, me, HOME);
        st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("job").shift = None;
        let before = count();
        assert_eq!(Daily::new(&mut st, &or, &mut exec, vec![me]).view(me, pm).shift_std, None);
        assert_eq!(count(), before, "no shift, no commute");
    }

    /// The same precipitation every hour, snow in frost and else rain, with a count of the readings.
    struct Wet {
        air_c: f64,
        mm_h: f64,
        asked: AtomicU32,
    }
    impl Wet {
        fn new(air_c: f64, mm_h: f64) -> Arc<Wet> {
            Arc::new(Wet { air_c, mm_h, asked: AtomicU32::new(0) })
        }
    }
    impl WeatherOracle for Wet {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            Some(WeatherSample { air_c: self.air_c, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: self.mm_h, snow_mm_h: if self.air_c < 0.0 { self.mm_h } else { 0.0 }, fog: false })
        }
    }

    /// s01 3.9, s09 3.16: only the open ground of a road can be mud or lie under snow. A way to work inside
    /// one building tells no gap; one over the street tells it, and no road is asked about it again.
    #[test]
    fn only_a_commute_over_open_ground_tells_its_undecided_state() {
        let mut inner = roads();
        for g in inner.graphs.values_mut() {
            g.places.iter_mut().for_each(|p| p.light = Light::Indoor);
            g.links.iter_mut().for_each(|l| l.kind = LinkKind::Door);
        }
        let (mud, snow) = ((MUD_GAP, ROAD_MUD_ABOUT), (SNOW_GAP, ROAD_SNOW_ABOUT));
        let cases = [(roads(), true, 10.0, 2.0, mud), (inner.clone(), false, 10.0, 2.0, mud), (roads(), true, -10.0, 0.0, snow), (inner, false, -10.0, 0.0, snow)];
        for (graph, outside, air_c, mm_h, gap) in cases {
            let mut or = oracles(false);
            or.roads = Some(Arc::new(graph));
            let (mut st, me) = commuter(67, &or, HOME);
            or.weather = Some(Wet::new(air_c, mm_h));
            assert_eq!(road_outside(&st, &or, me, HOME, WORK), outside);
            let pm = on_shift(&st, me);
            assert_eq!(or.road_ground_gaps(&st, me, Instant::at_minute(pm)), [gap], "the open ground of the site is undecided");
            let mut exec = NoExecutor;
            let mut d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            assert!(d.told.is_empty());
            let road = d.road_minutes(me, Role::Work, pm);
            assert!(road > 0, "a road of 1200 m");
            d.run(me, &req(me, "work"), pm + i64::from(road)).expect("work");
            let text = format!("{}:{}", gap.0, gap.1);
            let told = d.events.iter().filter(|e| matches!(e, SimEvent::Gap { code } if *code == text)).count();
            let want: BTreeSet<RoadGap> = outside.then_some(gap).into_iter().collect();
            assert_eq!((told, &d.told), (want.len(), &want), "{:?}", d.events);
            drop(d);
            // Home again on the same ground: the world remembers what it told.
            let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            assert_eq!(d.told, want);
            assert!(d.road_minutes(me, Role::Sleep, pm) > 0);
            assert!(d.ground_gaps.borrow().is_empty());
        }
    }

    /// Everybody of a site walks in one reading of its outside a minute, on the roads of a fresh reading;
    /// what is undecided about its ground comes out of that same reading.
    #[test]
    fn the_outside_of_a_site_is_read_once_a_minute() {
        for (mud_rain_mm, air_c) in [(Some(5.0), -10.0), (None, -10.0), (None, 10.0)] {
            outside_is_read_once(mud_rain_mm, air_c);
        }
    }

    /// The lead in an outside read before is the lead, and without a road to walk nothing is read.
    #[test]
    fn a_road_lead_in_a_known_outside_is_the_road_lead() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        let (mut st, me) = commuter(68, &or, HOME);
        let now = st.now;
        let dry = road_lead(&st, &or, me, now);
        or.weather = Some(Wet::new(-10.0, 2.0));
        let snow = crate::sky::outside_body_env(&st, &or, site_a(), now);
        let lead = road_lead(&st, &or, me, now);
        assert!(lead > dry && dry > 0, "snow {lead} vs dry {dry}");
        assert_eq!(road_lead_in(&st, &or, me, now, || &snow), lead);
        put(&mut st, &or, me, WORK);
        assert_eq!(road_lead_in(&st, &or, me, now, || panic!("he is at work")), 0);
        put(&mut st, &or, me, HOME);
        or.roads = None;
        assert_eq!(road_lead_in(&st, &or, me, now, || panic!("no roads known")), 0);
    }

    fn outside_is_read_once(mud_rain_mm: Option<f64>, air_c: f64) {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        or.cfg.mud_rain_mm = mud_rain_mm;
        let (mut st, me) = commuter(66, &or, HOME);
        let other = st.people.iter().find(|(id, p)| *id != me && p.core.site == site_a() && p.econ.job.is_some()).map(|(id, _)| id).expect("a second worker");
        st.people.get_mut(other).and_then(|p| p.econ.job.as_mut()).expect("job").place = Some(WORK);
        put(&mut st, &or, other, HOME);
        let sky = Wet::new(air_c, 2.0);
        or.weather = Some(sky.clone());
        let pm = st.now.minute().0;
        let fresh = [me, other].map(|p| role_road_minutes(&st, &or, p, Role::Work, Instant::at_minute(pm)));
        assert!(fresh.iter().all(|m| *m > 0), "{fresh:?}");
        let mut exec = NoExecutor;
        let d = Daily::new(&mut st, &or, &mut exec, vec![me, other]);
        // The readings since the last call.
        let reads = || sky.asked.swap(0, Ordering::Relaxed);
        reads();
        crate::sky::outside_body_env(d.st, &or, site_a(), Instant::at_minute(pm));
        let single = reads();
        assert!(single > 0);
        assert_eq!(d.road_minutes(me, Role::Work, pm), fresh[0]);
        assert_eq!(reads(), single, "the pace and the gaps of the ground come from one reading");
        let undecided = or.road_ground_gaps(d.st, me, Instant::at_minute(pm));
        assert_eq!(undecided.is_empty(), mud_rain_mm.is_some() || air_c < 0.0, "{undecided:?}");
        assert_eq!(*d.ground_gaps.borrow(), undecided);
        reads();
        let (road, ground) = road_and_ground(d.st, &or, me, HOME, WORK, Instant::at_minute(pm));
        assert_eq!((road, road_gaps(ground.as_ref())), (fresh[0], undecided));
        assert_eq!(reads(), single, "a single road too");
        assert_eq!(d.road_minutes(other, Role::Work, pm), fresh[1]);
        assert_eq!(reads(), 0, "the same site at the same minute");
        d.road_minutes(other, Role::Work, pm + 1);
        assert_eq!(reads(), single, "another minute is another weather");
    }
}

#[cfg(test)]
mod sleep_tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::tests::{oracles, req, site_a, world};
    use we_core::id::ActorId;
    use we_core::time::Span;
    use we_mind::agency::choose::{RESTED_MIN, WAKING_DAY};

    /// People who decide for themselves sleep one night a day (s07 3.10), not a second one because
    /// they woke before the night window closed.
    #[test]
    fn people_sleep_about_eight_hours_a_day() {
        const DAYS: i64 = 10;
        let or = oracles(true);
        for seed in [44, 45, 46] {
            let (mut st, _) = world(seed, &or);
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, DAYS * 1440).expect("advance");
            let people: Vec<PersonId> = st.residents(site_a()).into_iter().filter(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive && p.core.born < Instant::at_minute(10_000))).collect();
            assert!(!people.is_empty(), "seed {seed}");
            for me in people {
                let slept: i64 = ev
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action { actor, verb, done: true, cost, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep" => Some(i64::from(cost.minutes)),
                        _ => None,
                    })
                    .sum();
                let hours = slept as f64 / 60.0 / DAYS as f64;
                assert!((6.5..=9.5).contains(&hours), "seed {seed} {me:?}: {hours} h a day");
            }
        }
    }

    /// The view tells a night slept off from one that was broken off, though both have just ended.
    #[test]
    fn the_view_knows_whether_the_night_was_slept_off() {
        let or = oracles(true);
        let (mut st, ids) = world(41, &or);
        let me = ids[3];
        let bed = st.now;
        let pressure = |st: &WorldState, at: Instant| agent_view(st, &or, &ids, me, at.minute().0).sleep_pressure_min.expect("a body");
        let evening = pressure(&st, bed);
        assert!(evening > RESTED_MIN && evening <= WAKING_DAY, "{evening}");
        let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
        assert!(out.done, "{:?}", out.verdict);
        let woken = bed.saturating_add(Span::hours(1));
        assert_eq!(pressure(&st, woken), evening, "he still sleeps");
        assert!(pressure(&st, bed.saturating_add(Span::minutes(i64::from(out.cost.minutes)))) < 60);
        crate::daily::catch_up_person(&mut st, &or, me, woken);
        let ctx = st.step_ctx(me, woken);
        st.people.get_mut(me).and_then(|p| p.body.as_mut()).expect("a body").wake(we_body::types::Cause::Forced, &ctx, &or.body, &mut Vec::new());
        let left = pressure(&st, woken);
        assert!(left >= RESTED_MIN && left < evening, "{left}");
    }
}

/// spec-world:WSPEC-06 through the real queue. `role_road_minutes` has its own test
/// (`tests_v2::wspec06_roles_pay_their_road`), which passes whether or not the queue asks for the
/// road. These tests fail without the `road_minutes` override of `impl DailyWorld for Daily`: the
/// default of the trait is 0, so every request would run at the decision minute.
#[cfg(test)]
mod wspec06_tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::tests::{oracles, world};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, Location};
    use we_core::id::{ActorId, PlaceId};
    use we_mind::agency::queue::AgencyEvent;
    use we_mind::person::work::{Shift, WeekMask};

    const HOME: PlaceId = PlaceId(71);
    const WORK: PlaceId = PlaceId(70);
    /// Every way of the site in minutes, and the whole minutes a walker pays for it.
    const ROAD: f64 = 17.4;
    const PAID: i64 = 18;

    /// Every way of the site takes the same time.
    struct Road(f64);
    impl crate::oracles::RoadOracle for Road {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
            Some(self.0)
        }
    }

    /// A cook who decides now, with no need and nothing owed, standing at `stands`; the shift begins
    /// in `to_shift` minutes, today is a workday, and nobody else has a turn for a day.
    fn worker(road: f64, to_shift: u32, stands: PlaceId) -> (WorldState, WorldOracles, PersonId) {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(Road(road)));
        let (mut st, ids) = world(27, &or);
        let me = ids[0];
        let now = st.now;
        let lt = st.clock_of(me).local(now);
        for id in ids.iter().filter(|id| **id != me) {
            st.people.get_mut(*id).expect("neighbour").plan.busy_until = now.minute().0 + 1440;
        }
        let p = st.people.get_mut(me).expect("me");
        assert_eq!(p.plan.busy_until, now.minute().0, "the turn is due now");
        p.ext.home = Some(HOME);
        let job = p.econ.job.as_mut().expect("a cook has a job");
        job.place = Some(WORK);
        job.shift = Shift::new(lt.minute + to_shift, lt.minute + to_shift + 480, lt.day_minutes);
        job.workdays = WeekMask(0x7f);
        let stand = [Effect::Move { who: ActorId::Person(me), to: Location { place: stands, pos: None } }];
        crate::effects::apply_effects(&mut st, &or, &stand, None, now).expect("move");
        (st, or, me)
    }

    /// What one turn did; all minutes count from the decision.
    #[derive(Debug, PartialEq)]
    struct Turn {
        verb: String,
        start: i64,
        end: i64,
        busy: i64,
        place: Option<PlaceId>,
    }

    fn turn(verb: &str, start: i64, end: i64, busy: i64, place: PlaceId) -> Turn {
        Turn { verb: verb.to_string(), start, end, busy, place: Some(place) }
    }

    /// The one turn of `me` that `run_npcs` takes at the present minute.
    fn take_turn(st: &mut WorldState, or: &WorldOracles, me: PersonId) -> Turn {
        let now = st.now;
        let pm = now.minute().0;
        let (turns, ev) = run_npcs(st, or, &mut NoExecutor, now, 8);
        assert_eq!(turns, 1, "only this person is due");
        let acts: Vec<(String, i64, i64)> = ev
            .iter()
            .filter_map(|e| match e {
                SimEvent::Action { actor, verb, done: true, start, end, .. } if *actor == ActorId::Person(me) => Some((verb.as_str().to_string(), start.minute().0 - pm, end.minute().0 - pm)),
                _ => None,
            })
            .collect();
        assert_eq!(acts.len(), 1, "{ev:?}");
        let (verb, start, end) = acts.into_iter().next().expect("one action");
        let busy = st.people.get(me).expect("me").plan.busy_until - pm;
        Turn { verb, start, end, busy, place: st.whereabouts.place_of(ActorId::Person(me)) }
    }

    /// A day awake that calls for sleep at once: the minutes since the person woke and the pressure of the
    /// body, which are the two sides of the need (we-mind `scores`).
    fn tire(st: &mut WorldState, pid: PersonId) {
        const AWAKE: i64 = 1190;
        let now = st.now;
        let p = st.people.get_mut(pid).expect("me");
        p.ext.woke = now.minute().0 - AWAKE;
        let b = p.body.as_mut().expect("a body");
        let t = b.now_min() + now.since(p.cursor).as_seconds_f64() / 60.0;
        b.needs.sleep = we_body::needs::SleepAnchor::awake(t - AWAKE as f64, we_body::needs::s_norm());
    }

    /// A worker at home whose shift runs already: the work starts at the decision minute plus the
    /// road, and the slot covers both. With a road of 0 the same world starts the work at once, so the
    /// 18 minutes come from the road alone. Without the override both runs start at 0.
    #[test]
    fn wspec06_the_queue_runs_work_at_pm_plus_road() {
        for (road, paid) in [(ROAD, PAID), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            assert_eq!(take_turn(&mut st, &or, me), turn("work", paid, paid + 240, paid + 240, WORK), "road {road}");
        }
    }

    /// The shift begins in 18 minutes and the road takes 18: the person leaves now and arrives in the
    /// first minute of the shift. Without the override the work is asked for before the shift, is
    /// refused (`place.closed`), and the person does something else.
    #[test]
    fn wspec06_who_leaves_in_time_starts_with_the_shift() {
        let (mut st, or, me) = worker(ROAD, PAID as u32, HOME);
        let today = st.clock_of(me).local(st.now).day;
        assert_eq!(take_turn(&mut st, &or, me), turn("work", PAID, PAID + 240, PAID + 240, WORK));
        let p = st.people.get(me).expect("me");
        let begins = p.econ.job.as_ref().and_then(|j| j.shift).expect("shift").start;
        assert_eq!(p.ext.arrived_work, Some((today, begins)), "the attendance record is the arrival");
    }

    /// The way home is paid like the way to work, and a role done where the person stands starts at
    /// the decision minute although every way takes 18 minutes.
    #[test]
    fn wspec06_only_a_role_done_elsewhere_waits_for_the_road() {
        // at work already
        let (mut st, or, me) = worker(ROAD, 0, WORK);
        assert_eq!(take_turn(&mut st, &or, me), turn("work", 0, 240, 240, WORK));
        // thirst is met on the spot (a slot is at least 30 minutes)
        for stands in [HOME, WORK] {
            let (mut st, or, me) = worker(ROAD, 0, stands);
            let pm = st.now.minute().0;
            st.people.get_mut(me).expect("me").ext.last_drink = pm - 1000;
            assert_eq!(take_turn(&mut st, &or, me), turn("drink", 0, 5, 30, stands));
        }
        // sleep is at home
        for (stands, paid) in [(HOME, 0), (WORK, PAID)] {
            let (mut st, or, me) = worker(ROAD, 0, stands);
            tire(&mut st, me);
            assert_eq!(take_turn(&mut st, &or, me), turn("sleep", paid, paid + 480, paid + 480, HOME));
        }
    }

    /// The queue's own report over the `Daily` world: `Chosen` keeps the decision minute, and its
    /// minutes are the road plus the work.
    #[test]
    fn wspec06_the_chosen_minutes_include_the_road() {
        for (road, paid) in [(ROAD, 18), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            let pm = st.now.minute().0;
            let ids = actors(&st, None);
            let mut plans = BTreeMap::from([(me, st.people.get(me).expect("me").plan.clone())]);
            let mut exec = NoExecutor;
            let mut w = Daily::new(&mut st, &or, &mut exec, ids);
            let rep = we_mind::step_people(&mut w, &mut plans, pm, 8, &or.mind);
            let verb = VerbKey::new("work").expect("verb");
            assert_eq!(rep.events, vec![AgencyEvent::Chosen { pid: me, verb, role: Some(Role::Work), target: None, pm, minutes: paid + 240 }], "road {road}");
            assert_eq!(plans[&me].busy_until, pm + i64::from(paid) + 240, "road {road}");
        }
    }
}
