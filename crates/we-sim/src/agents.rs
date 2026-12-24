//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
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
        .filter(|(_, p)| p.core.alive && p.control == ControlKind::Npc && p.body.is_some() && p.ext.squad.is_none() && p.scene_held.is_none())
        .filter(|(_, p)| site.is_none_or(|s| s == p.core.site))
        .filter(|(_, p)| st.sites.get(p.core.site).is_some_and(|s| s.lod == Lod::Active))
        .filter(|(id, _)| !crate::law::in_custody(st, *id))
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
    whole_minutes(or.road_minutes(st, pid, from, to, at))
}

/// Road minutes a role costs before its request runs (w1 3.14, line 813: "run the chosen request
/// at pm + road"): the commute to the workplace for work, the way home from the workplace for the
/// roles done at home (the places `action::commute_target` moves the person to). Drinking and
/// talking happen where the person stands; fleeing pays its own road (`flee`). The person sets out at `at`.
pub fn role_road_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, role: Role, at: Instant) -> u32 {
    role_road(st, pid, role).map_or(0, |(from, to)| road_between(st, or, pid, from, to, at))
}

/// The two ends of the road of `role_road_minutes`; None = the role is done where he stands (or he is
/// nowhere).
fn role_road(st: &WorldState, pid: PersonId, role: Role) -> Option<(we_core::id::PlaceId, we_core::id::PlaceId)> {
    let p = st.people.get(pid)?;
    let here = st.whereabouts.place_of(we_core::id::ActorId::Person(pid))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    let to = match role {
        Role::Work => work?,
        Role::Drink | Role::Talk | Role::Flee => return None,
        _ => {
            if p.control != ControlKind::Npc || p.scene_held.is_some() || p.ext.squad.is_some() || work != Some(here) {
                return None;
            }
            p.ext.home?
        }
    };
    (to != here).then_some((here, to))
}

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
    /// The road of the turn being judged crosses undecided mud (`WorldOracles::road_mud_unknown`).
    mud_unknown: Cell<bool>,
}

/// The outside of a site at personal minute `pm`, and its terrain slope, which never changes.
struct Outside {
    slope_deg: Option<f64>,
    pm: i64,
    env: BodyEnv,
}

impl<'a> Daily<'a> {
    fn new(st: &'a mut WorldState, or: &'a WorldOracles, exec: &'a mut dyn ActExecutor, actors: Vec<PersonId>) -> Daily<'a> {
        let pooled = Self::pool(st, &actors);
        Daily { st, or, exec, events: Vec::new(), actors, pooled, lead: Cell::new(None), outside: RefCell::default(), mud_unknown: Cell::new(false) }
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
        let (Some((from, to)), Some(site)) = (role_road(self.st, pid, role), self.st.people.get(pid).map(|p| p.core.site)) else { return 0 };
        let at = Instant::at_minute(pm);
        let read = |slope_deg: Option<f64>| crate::sky::outside_body_env_on(self.st, self.or, site, at, slope_deg);
        let mut kept = self.outside.borrow_mut();
        let out = kept.entry(site).or_insert_with(|| {
            let slope_deg = crate::sky::site_slope(self.st, self.or, site);
            Outside { slope_deg, pm, env: read(slope_deg) }
        });
        if out.pm != pm {
            (out.pm, out.env) = (pm, read(out.slope_deg));
        }
        whole_minutes(self.or.road_minutes_in(self.st, pid, from, to, at, &out.env))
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
        // The queue asks just before it runs the turn, so the flag belongs to that turn (`run`).
        self.mud_unknown.set(road > 0 && self.or.road_mud_unknown(self.st, pid, Instant::at_minute(pm)));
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
        let mud = self.mud_unknown.take();
        let (out, ev) = action::run(self.st, self.or, self.exec, req, Some(Instant::at_minute(at)));
        self.events.extend(ev);
        if out.n > 0 {
            self.repool(pid);
            // It may have moved or hurt somebody. A refusal (n = 0) changes nothing.
            self.lead.set(None);
            // He walked a road whose mud is undecided at the minute he set out (s01 3.9).
            if mud {
                self.events.extend(self.st.gap(crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT));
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
    use crate::oracles::{GraphRoads, RoadOracle, WalkPace, WeatherOracle, WeatherSample};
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
            Some(WeatherSample { air_c: -10.0, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: snow, snow_mm_h: snow })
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

    /// Everybody of a site walks in one reading of its outside a minute, on the roads of a fresh reading.
    #[test]
    fn the_outside_of_a_site_is_read_once_a_minute() {
        struct CountedSnow(AtomicU32);
        impl WeatherOracle for CountedSnow {
            fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Some(WeatherSample { air_c: -10.0, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: 2.0, snow_mm_h: 2.0 })
            }
        }
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        // Decided, so that only the pace reads the weather.
        or.cfg.mud_rain_mm = Some(5.0);
        let (mut st, me) = commuter(66, &or, HOME);
        let other = st.people.iter().find(|(id, p)| *id != me && p.core.site == site_a() && p.econ.job.is_some()).map(|(id, _)| id).expect("a second worker");
        st.people.get_mut(other).and_then(|p| p.econ.job.as_mut()).expect("job").place = Some(WORK);
        put(&mut st, &or, other, HOME);
        let sky = Arc::new(CountedSnow(AtomicU32::new(0)));
        or.weather = Some(sky.clone());
        let pm = st.now.minute().0;
        let fresh = [me, other].map(|p| role_road_minutes(&st, &or, p, Role::Work, Instant::at_minute(pm)));
        assert!(fresh.iter().all(|m| *m > 0), "{fresh:?}");
        let mut exec = NoExecutor;
        let d = Daily::new(&mut st, &or, &mut exec, vec![me, other]);
        let before = sky.0.load(Ordering::Relaxed);
        let reads = || sky.0.load(Ordering::Relaxed) - before;
        assert_eq!(d.road_minutes(me, Role::Work, pm), fresh[0]);
        let one = reads();
        assert!(one > 0);
        assert_eq!(d.road_minutes(other, Role::Work, pm), fresh[1]);
        assert_eq!(reads(), one, "the same site at the same minute");
        d.road_minutes(other, Role::Work, pm + 1);
        assert_eq!(reads(), 2 * one, "another minute is another weather");
    }
}
