//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::care;
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::{road_gaps, WalkPace, WorldOracles, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
use crate::sky::{OutsideGround, MUD_GAP, SNOW_GAP};
use crate::state::{ControlKind, Person, WorldState};
use std::borrow::Cow;
use std::cell::{Cell, RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use we_body::body::StepCtx;
use we_body::params::BodyParams;
use we_body::signs::{sickness, urges, wound_need, WoundNeed};
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::larder::{market, Larder};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::sched::Lod;
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_mind::agency::choose::{BodyNeeds, HelpNeed};
use we_mind::agency::planner::{Stall, GO_TO_PLACE, PRESS, RELEASE_TOURNIQUET};
use we_mind::agency::queue::{default_verbs, DailyWorld, Plan, PlanInputs};
use we_mind::agency::schedule::{sleep_len, Role};
use we_mind::person::money::{food_price, grams_for, main_ware, SitePrices};
use we_mind::person::ties::TieAxis;
use we_mind::person::verbs::in_store;
use we_mind::{AgentView, Econ};
use we_space::whereabouts::{MoveEventKind, Spot};

/// Default NPC turns per explicit step (w1 3.9 `STEP_LIMIT`).
pub const STEP_LIMIT: usize = 32;
/// Hard maximum of an explicit step (`STEP_MAX`).
pub const STEP_MAX: usize = 64;

/// Who acts (w1 3.14 `actors`, generalised): alive NPC persons of Active sites with a body,
/// not in a squad, not held by a scene, not in custody, not on the road to another settlement. Sorted by id.
pub fn actors(st: &WorldState, site: Option<SiteId>) -> Vec<PersonId> {
    st.people
        .iter()
        .filter(|(_, p)| site.is_none_or(|s| p.is_at(s)))
        .filter(|(_, p)| {
            st.sites
                .get(p.core.site)
                .is_some_and(|s| s.lod == Lod::Active)
        })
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
pub fn road_lead_in<'a>(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
    outside: impl FnOnce() -> &'a BodyEnv,
) -> u32 {
    if or.roads.is_none() {
        return 0;
    }
    role_road(st, pid, Role::Work, at).map_or(0, |(from, to)| {
        whole_minutes(or.road_minutes_in(st, pid, from, to, at, outside()))
    })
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
pub(crate) fn road_between(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
    at: Instant,
) -> u32 {
    road_and_ground(st, or, pid, from, to, at).0
}

/// \[NEW\] `road_between` with the open ground outside that its pace was read from, in one reading of the
/// weather, for whoever walks the road and tells what is undecided on it (`oracles::road_gaps`). None
/// when nothing outside was read (no road to walk) or without weather.
pub(crate) fn road_and_ground(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
    at: Instant,
) -> (u32, Option<OutsideGround>) {
    let Some(p) = st
        .people
        .get(pid)
        .filter(|_| from != to && or.roads.is_some())
    else {
        return (0, None);
    };
    let (outside, ground) = crate::sky::outside_body_env_ground(st, or, p.core.site, at);
    (
        whole_minutes(or.road_minutes_in(st, pid, from, to, at, &outside)),
        ground,
    )
}

/// \[NEW\] Does the known road between two places of a person's site cross open ground? The road is asked
/// for a walker who moves on floors only (`RoadOracle`: a pace that does not get there has no minutes),
/// so the rule for what lies inside stays the one of the road itself (`oracles::walk_minutes`). Only
/// such a road depends on mud and snow. True also for a road nobody knows: nothing says that it stays inside.
pub fn road_outside(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: PlaceId,
    to: PlaceId,
) -> bool {
    let floors_only = WalkPace {
        outdoors_ms: 0.0,
        indoors_ms: 1.0,
    };
    let inside = or
        .roads
        .as_ref()
        .zip(st.people.get(pid))
        .and_then(|(roads, p)| roads.road_minutes(p.core.site, from, to, &floors_only));
    !inside.is_some_and(f64::is_finite)
}

/// Road minutes a role costs before its request runs (w1 3.14, line 813: "run the chosen request
/// at pm + road") by its role alone, chosen at `at`: the commute to the workplace for work, the way home from wherever
/// the person stands for the roles done at home (`action::way_home`, the place
/// `action::commute_target` moves the person to). Drinking and talking happen where the person
/// stands; fleeing pays its own road (`flee`). The person sets out at `at`.
pub fn role_road_minutes(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    role: Role,
    at: Instant,
) -> u32 {
    role_road(st, pid, role, at).map_or(0, |(from, to)| road_between(st, or, pid, from, to, at))
}

/// The two ends of the road of `role_road_minutes`; None = the role is done where he stands (or he is
/// nowhere).
fn role_road(
    st: &WorldState,
    pid: PersonId,
    role: Role,
    at: Instant,
) -> Option<(PlaceId, PlaceId)> {
    let here = where_at(st, pid, at)?;
    let to = match role {
        Role::Work => st.people.get(pid)?.econ.job.as_ref()?.place?,
        Role::Drink | Role::Talk | Role::Flee | Role::Help | Role::Care => return None,
        _ => action::way_home(st, pid, at)?,
    };
    (to != here).then_some((here, to))
}

/// \[NEW\] The two ends of the road of a request (`action::destination`); None = it is done where he stands.
fn request_road(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    req: &ActionRequest,
    at: Instant,
) -> Option<(PlaceId, PlaceId)> {
    let here = where_at(st, pid, at)?;
    action::destination(st, or, pid, req, at)
        .filter(|to| *to != here)
        .map(|to| (here, to))
}

/// A gap of the ground of a road: code and subject (`oracles::road_gaps`).
type RoadGap = (&'static str, &'static str);

struct Daily<'a> {
    st: &'a mut WorldState,
    or: &'a WorldOracles,
    exec: &'a mut dyn ActExecutor,
    events: Vec<SimEvent>,
    actors: Vec<PersonId>,
    /// The last commute lead asked for: person, personal minute, minutes. One decision asks for it in
    /// the view, for the road of the Work role and again on every retry; an action that ran ends it.
    lead: Cell<Option<(PersonId, i64, u32)>>,
    /// The outside of each site as its roads read it. The queue pops its turns in time order, so the
    /// last minute of a site is enough.
    outside: RefCell<BTreeMap<SiteId, Outside>>,
    /// What is undecided on the road of the turn being judged (`Daily::undecided_ground`).
    ground_gaps: RefCell<Vec<RoadGap>>,
    /// Road minutes of the turn being judged: the queue asks for them just before it runs the turn (`run`).
    road: Cell<u32>,
    /// The gaps of roads the world already reported. Each is told once, so no further road is examined
    /// for it.
    told: BTreeSet<RoadGap>,
    /// Whom the turn being judged calls away from what he does, and at which personal minute.
    pulled: Vec<(PersonId, i64)>,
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
    fn new(
        st: &'a mut WorldState,
        or: &'a WorldOracles,
        exec: &'a mut dyn ActExecutor,
        actors: Vec<PersonId>,
    ) -> Daily<'a> {
        let seen = |(code, about): &RoadGap| {
            st.gaps
                .seen()
                .any(|(c, a)| c.as_str() == *code && a == Some(*about))
        };
        let told = [(MUD_GAP, ROAD_MUD_ABOUT), (SNOW_GAP, ROAD_SNOW_ABOUT)]
            .into_iter()
            .filter(seen)
            .collect();
        Daily {
            st,
            or,
            exec,
            events: Vec::new(),
            actors,
            lead: Cell::new(None),
            outside: RefCell::default(),
            ground_gaps: RefCell::default(),
            road: Cell::new(0),
            told,
            pulled: Vec::new(),
        }
    }
    /// `road_lead` of a person who sets out at personal minute `pm`.
    fn lead(&self, pid: PersonId, pm: i64) -> u32 {
        match self.lead.get() {
            Some((who, at, road)) if (who, at) == (pid, pm) => road,
            _ => {
                let road = self.road(
                    pid,
                    role_road(self.st, pid, Role::Work, Instant::at_minute(pm)),
                    pm,
                );
                self.lead.set(Some((pid, pm, road)));
                road
            }
        }
    }
    /// Minutes of the road between two places for a person who sets out at personal minute `pm`, with the outside of his
    /// site read once per minute for everybody; no ends, no road.
    fn road(&self, pid: PersonId, ends: Option<(PlaceId, PlaceId)>, pm: i64) -> u32 {
        let (Some((from, to)), Some(site)) = (ends, self.st.people.get(pid).map(|p| p.core.site))
        else {
            return 0;
        };
        let out = self.outside_at(site, pm);
        whole_minutes(self.or.road_minutes_in(
            self.st,
            pid,
            from,
            to,
            Instant::at_minute(pm),
            &out.env,
        ))
    }
    /// The outside of a site at personal minute `pm`, read when the kept one is of another minute.
    fn outside_at(&self, site: SiteId, pm: i64) -> RefMut<'_, Outside> {
        let read = |slope_deg: Option<f64>| {
            let (env, ground) = crate::sky::outside_body_env_on(
                self.st,
                self.or,
                site,
                Instant::at_minute(pm),
                slope_deg,
            );
            Outside {
                slope_deg,
                pm,
                env,
                ground,
            }
        };
        let mut out = RefMut::map(self.outside.borrow_mut(), |kept| {
            kept.entry(site)
                .or_insert_with(|| read(crate::sky::site_slope(self.st, self.or, site)))
        });
        if out.pm != pm {
            let slope_deg = out.slope_deg;
            *out = read(slope_deg);
        }
        out
    }
    /// The gaps, not told yet, of the open ground that the road between `ends` crosses at personal minute `pm`
    /// (undecided mud, s01 3.9; older snow, s09 3.16). The ground is the one his pace was read from
    /// (`outside_at`); the road is asked only when there is something to tell.
    fn undecided_ground(
        &self,
        pid: PersonId,
        ends: Option<(PlaceId, PlaceId)>,
        pm: i64,
    ) -> Vec<RoadGap> {
        let (Some((from, to)), Some(site)) = (ends, self.st.people.get(pid).map(|p| p.core.site))
        else {
            return Vec::new();
        };
        let gaps = road_gaps(self.outside_at(site, pm).ground.as_ref());
        let open: Vec<RoadGap> = gaps
            .into_iter()
            .filter(|g| !self.told.contains(g))
            .collect();
        if open.is_empty() || !road_outside(self.st, self.or, pid, from, to) {
            return Vec::new();
        }
        open
    }
}

/// \[NEW\] The sleep pressure of a person at `at` as the minutes awake that build it (s06 3.2), read off the
/// body without stepping it. Who still lies in a sleep has not slept it off: it is the pressure he went to
/// bed with. None without a body.
fn sleep_pressure(p: &Person, at: Instant) -> Option<u32> {
    let t = p.body_min(at)?;
    let s = &p.body.as_ref()?.needs.sleep;
    Some(
        we_body::needs::awake_equiv_min(if crate::contacts::abed(p, at) {
            s.s0
        } else {
            s.s_at(t)
        }) as u32,
    )
}

/// \[NEW\] \[unverified\] Illness as a need, permille: in its sick stage, and a severe one.
const ILL_PM: (u16, u16) = (400, 1000);
/// \[NEW\] \[unverified\] A healer who decides from outside and has not come is asked anew after this time, min.
const ASK_AGAIN_MIN: i64 = 60;
/// \[NEW\] \[unverified\] Age from which a person helps the wounded, years.
pub(crate) const HELP_AGE_Y: f64 = 10.0;

/// \[NEW\] What the body of a person tells him now, as its last step left it. Nothing without a living body.
pub(crate) fn body_needs(p: &Person, ctx: &StepCtx, bp: &BodyParams) -> BodyNeeds {
    let Some(b) = p.body.as_ref().filter(|b| b.vit.alive) else {
        return BodyNeeds::default();
    };
    let u = urges(b, ctx, bp);
    let pm = |x: f64| (x.clamp(0.0, 1.0) * 1000.0).round() as u16;
    let r = &b.needs.reserves;
    let day_store = r.food_cap(ctx.day_min, bp);
    let ill = match sickness(b, ctx, bp) {
        None => 0,
        Some(false) => ILL_PM.0,
        Some(true) => ILL_PM.1,
    };
    BodyNeeds {
        cold: pm(u.warmth),
        hot: pm(u.cool),
        pain: pm(u.pain_relief),
        ill,
        // From the first level of thirst to the second (`Needs::view`: 1 and 2 % of the body).
        thirst: pm(r.felt_dehydration_pct() - 1.0),
        // Whole when he owes his body the store of a day.
        hunger: if day_store > 0.0 {
            pm(r.owed_kcal() / day_store)
        } else {
            0
        },
        wound: wound_need(b),
        bleeds: b.bleeds(),
    }
}

/// \[NEW\] What `of` is worth to `who` at minute `pm`: closeness, less the grudge and the fear, plus what the memories of
/// him make him feel. Kin start from their kin base. None without a known site: how fast a tie fades goes by the local day.
pub(crate) fn regard(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    of: PersonId,
    pm: i64,
) -> Option<i16> {
    let p = st.people.get(who)?;
    let day_min = st.sites.get(p.core.site)?.day_min();
    let bases = crate::kin::pair_bases(st, who, of);
    let tie = |axis| {
        i16::from(
            st.ties
                .value(who, of, axis, pm, &bases, day_min, &or.mind.ties),
        )
    };
    Some(
        tie(TieAxis::Close) - tie(TieAxis::Grudge) - tie(TieAxis::Fear)
            + p.mind.feeling_for(of, pm, &or.mind.mood),
    )
}

/// The street of a site: the one place its ways lead over.
pub fn street_of(st: &WorldState, site: SiteId) -> PlaceId {
    crate::hazards::place_id(st.seed, site, "street")
}

/// \[NEW\] THE answer to where a person is at `at`. Who is on the way between two places is in the street, on the stretch of
/// it he has come to by then (`homes::walks`), and at the crossing where nobody knows his road; who is on a
/// journey, or has no place, is nowhere (None). The row of the registry (`bound_for`) names only where his own acts leave
/// him.
pub fn where_at(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    match st.whereabouts.spot_at(ActorId::Person(pid), at)? {
        Spot::At(place) => Some(place),
        Spot::OnTheWay => {
            let p = st.people.get(pid).filter(|p| !p.on_road())?;
            let site = p.core.site;
            let on = crate::homes::walks::stretch_on(st, site, pid, at);
            Some(on.unwrap_or_else(|| street_of(st, site)))
        }
        Spot::Away => None,
    }
}

/// \[NEW\] `where_at` of anybody: an animal has no ways between places.
pub fn actor_at(st: &WorldState, a: ActorId, at: Instant) -> Option<PlaceId> {
    match a {
        ActorId::Person(p) => where_at(st, p, at),
        ActorId::Creature(_) => st.whereabouts.place_at(a, at),
    }
}

/// \[NEW\] Everybody who is at a place at `at`, by id: in a street also those who walk through it.
pub fn people_at(st: &WorldState, place: PlaceId, at: Instant) -> Vec<PersonId> {
    st.whereabouts
        .rows()
        .filter_map(|w| w.person.person())
        .filter(|p| where_at(st, *p, at) == Some(place))
        .collect()
}

/// \[NEW\] The workplace of a person whose hours of work these are, and where he is else: under his roof, or in the street.
pub(crate) fn by_hours(
    st: &WorldState,
    pid: PersonId,
    at: Instant,
) -> Option<(Option<PlaceId>, PlaceId)> {
    let p = st.people.get(pid)?;
    let lt = st.clock_of(pid).local(at);
    let work = p
        .econ
        .job
        .as_ref()
        .filter(|j| we_mind::person::work::on_shift(j, lt.minute, lt.day_minutes))
        .and_then(|j| j.place)
        .filter(|w| !crate::hazards::place_ruined(st, p.core.site, *w));
    let home = action::roof_of(st, pid, at).unwrap_or_else(|| street_of(st, p.core.site));
    Some((work, home))
}

/// \[NEW\] Where his schedule has a person at `at`: at work inside a shift, else under his roof, else in the street. Who
/// cannot walk is brought home by the people he lives with. None = he is not free to go: dead, in a scene, a squad or
/// custody, held fast, on a journey, still at an act, or he cannot walk and nobody brings him.
pub fn by_schedule(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<PlaceId> {
    let p = st.people.get(pid).filter(|p| {
        p.core.alive
            && p.scene_held.is_none()
            && p.ext.squad.is_none()
            && !p.on_road()
            && Instant::at_minute(p.plan.busy_until) <= at
    })?;
    if crate::law::in_custody(st, pid) || crate::marks::held_fast(st, pid, at).is_some() {
        return None;
    }
    let conscious = |p: &Person| p.body.as_ref().is_none_or(|b| b.vit.conscious());
    let here = where_at(st, pid, at);
    let fit = |to: PlaceId| {
        here == Some(to) || (conscious(p) && !action::cannot_walk(st, or, pid, to, at))
    };
    let (work, home) = by_hours(st, pid, at)?;
    let work = work.filter(|w| fit(*w));
    if work.is_some() {
        return work;
    }
    if fit(home) {
        return Some(home);
    }
    let brings = |(id, o): (PersonId, &Person)| {
        id != pid
            && p.ext.home.is_some()
            && o.ext.home == p.ext.home
            && o.core.alive
            && o.core.age_years(at) >= HELP_AGE_Y
            && conscious(o)
    };
    st.people.iter().any(brings).then_some(home)
}

/// \[NEW\] When somebody can next do something to `pid` after `after`: the first turn of anybody in his settlement, or the
/// first arrival at his place that is already on its way. The loop stops there for who only waits, so that a word, a
/// touch and a visitor meet him at their own minute. None = nobody will.
pub fn next_call(st: &WorldState, pid: PersonId, after: Instant) -> Option<Instant> {
    let site = st.people.get(pid)?.core.site;
    let turn = st
        .people
        .living()
        .filter(|(id, p)| *id != pid && p.core.alive && p.is_at(site) && p.scene_held.is_none())
        .map(|(_, p)| Instant::at_minute(p.plan.busy_until))
        .filter(|t| *t > after)
        .min();
    let comes = where_at(st, pid, after)
        .into_iter()
        .flat_map(|here| st.whereabouts.moves_at(here, after, Instant::MAX))
        .filter(|e| e.kind != MoveEventKind::Left && e.person != ActorId::Person(pid))
        .map(|e| e.t)
        .min();
    turn.into_iter().chain(comes).min()
}

/// \[NEW\] The food of a larder or a stall that is not rotten: grams of each kind, and the energy of it all.
fn sound(larder: &Larder) -> (BTreeMap<SpecKey, u32>, f64) {
    let mut kg: BTreeMap<SpecKey, f64> = BTreeMap::new();
    let mut kcal = 0.0;
    for lot in &larder.0 {
        if crate::larder::good(lot) {
            *kg.entry(lot.spec.clone()).or_default() += lot.lump.kg();
            kcal += lot.lump.kcal();
        }
    }
    let grams = kg
        .into_iter()
        .map(|(spec, kg)| (spec, (kg * 1000.0).floor() as u32))
        .filter(|(_, g)| *g > 0)
        .collect();
    (grams, kcal)
}

/// \[NEW\] What the bodies of the household of `pid` need for a local day, kcal: the need the larders go by.
fn day_kcal(st: &WorldState, pid: PersonId) -> f64 {
    crate::larder::need_of(st, crate::larder::holder(st, pid))
}

/// \[NEW\] What `pid` finds on the stall of his settlement. While it and the larders hold less than a day's food for all,
/// nobody takes more than the part of his household, by the rule of the days off screen (`larder::shares`).
fn stall_for(st: &WorldState, pid: PersonId) -> Option<Stall> {
    let site = st.people.get(pid)?.core.site;
    let (grams, kcal) = sound(&st.sites.get(site)?.market.larder);
    let days = crate::larder::shares(st, site, kcal, st.now).days;
    let share_kcal = (days < 1.0).then(|| day_kcal(st, pid) * days);
    Some(Stall {
        grams,
        kcal,
        share_kcal,
    })
}

/// \[NEW\] Who is hungry, has nothing to eat and no coin for a meal buys it against the work the till owes him, else asks those of his settlement who have more than they
/// need (`larder::helpers`), as off screen: the first who can gives him the food of a day out of his larder, else the
/// money for it. The rows of it. None = he does not ask, or nobody gives.
fn ask_for_food(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<Vec<SimEvent>> {
    let p = st.people.get(pid)?;
    let site = p.core.site;
    if body_needs(p, &st.step_ctx(pid, at), &or.body).hunger == 0 {
        return None;
    }
    let econ = crate::household::pooled_econ(st, pid)?;
    let meal = crate::larder::meal_of(p);
    if in_store(&econ.larder, false, false) + in_store(&econ.larder, true, false) >= meal {
        return None;
    }
    let ware = main_ware()?;
    let prices = crate::prices::site_prices(st, or, site, at)?;
    let price = |kcal: f64| food_price(ware, grams_for(ware, kcal)?, prices).ok();
    let sold = sound(&st.sites.get(site)?.market.larder).1 >= meal;
    if sold && econ.wallet.cash >= price(meal)? {
        return None;
    }
    let me = Party::Person(pid);
    let day = crate::larder::need_day(p, st.sites.get(site)?.day_min());
    if sold {
        let share = day
            * stall_for(st, pid)?
                .share_kcal
                .map_or(1.0, |k| k / day_kcal(st, pid));
        let mut ev = Vec::new();
        if crate::larder::shop_for(st, or, pid, site, share.max(1.0), (at, at), &mut ev) >= 1.0 {
            return Some(ev);
        }
    }
    for helper in crate::larder::helpers(st, or, site, pid) {
        // Who is driven from outside gives when he chooses to.
        let Some(h) = st
            .people
            .get(helper)
            .filter(|h| !matches!(h.control, ControlKind::External(_)))
        else {
            continue;
        };
        let from = Party::Person(helper);
        let keeps = day_kcal(st, helper) * market().shop_days;
        let (grams, kcal) = sound(&h.econ.larder);
        let spare = (kcal - keeps).min(day);
        let most = grams.iter().max_by_key(|(_, g)| **g);
        let gift = match most {
            Some((spec, there)) if spare >= meal => grams_for(spec, spare).map(|g| Effect::Food {
                from: FoodAt::Of(from),
                to: FoodAt::Of(me),
                spec: spec.clone(),
                grams: g.min(*there),
            }),
            _ if sold => price(day)
                .filter(|m| {
                    price(keeps).is_some_and(|k| h.econ.wallet.cash.0 >= k.0.saturating_add(m.0))
                })
                .map(|amount| Effect::Money {
                    from,
                    to: me,
                    amount,
                }),
            _ => None,
        };
        let Some(gift) = gift else { continue };
        if let Ok(ev) = crate::effects::apply_effects(st, or, &[gift], None, at) {
            return Some(ev);
        }
    }
    None
}

/// The NPC's view at personal minute `pm` (w1 3.14, s07 8): needs, shift, mood, personality, fear,
/// talk partners among `actors` (whom it can talk to), what each of them is worth to it, its body and who beside it
/// needs help. The shift is the bare one of the
/// job: the queue's view (`Daily::view`) starts it earlier by the commute. A workplace in ruins gives no shift.
pub(crate) fn agent_view(
    st: &WorldState,
    or: &WorldOracles,
    actors: &[PersonId],
    pid: PersonId,
    pm: i64,
) -> AgentView {
    let at = Instant::at_minute(pm);
    let lt = st.clock_of(pid).local(at);
    let p = st.people.get(pid);
    let site = p.map(|p| p.core.site);
    let ruined = |place: PlaceId| site.is_some_and(|s| crate::hazards::place_ruined(st, s, place));
    let job = p
        .and_then(|p| p.econ.job.as_ref())
        .filter(|j| j.employed() && !j.place.is_some_and(ruined));
    let body = p
        .map(|p| body_needs(p, &st.step_ctx(pid, at), &or.body))
        .unwrap_or_default();
    let since = |m: i64| Some((pm - m).clamp(0, i64::from(u32::MAX)) as u32);
    let cfg = &or.mind;
    // The one filter of the partners and of their worth.
    let near: Vec<PersonId> = actors
        .iter()
        .copied()
        .filter(|o| *o != pid && st.people.get(*o).map(|x| x.core.site) == site)
        .filter(|o| {
            crate::contacts::conscious(st, *o)
                && !st.hidden_from(ActorId::Person(*o), ActorId::Person(pid))
        })
        .collect();
    let rent_overdue = p
        .and_then(|p| p.econ.home.as_ref())
        .filter(|h| h.rent.0 > 0 && lt.day >= h.paid_to)
        .map(|h| {
            ((lt.day.0 - h.paid_to.0).max(0) as u64 * u64::from(lt.day_minutes))
                .min(u64::from(u32::MAX)) as u32
        });
    AgentView {
        id: pid,
        seed: st.seed,
        pm,
        day_minutes: lt.day_minutes,
        waking: crate::lacks::waking(st, or, pid, at),
        shift_std: job
            .and_then(|j| j.shift.as_ref())
            .map(|s| s.to_std(lt.day_minutes)),
        awake_min: p.and_then(|p| since(p.ext.woke)),
        food_min: p.and_then(|p| since(p.ext.last_meal)),
        drink_min: p.and_then(|p| since(p.ext.last_drink)),
        mood_p: p
            .map(|p| {
                p.mind
                    .mood_at(we_mind::mind::mood::temper(&p.mind.nature), pm, &cfg.mood)
                    .0
            })
            .unwrap_or(0),
        // Filled by the queue from the live plan (the stored plan is stale inside a step).
        last: None,
        partner_value: near
            .iter()
            .filter_map(|o| Some((*o, regard(st, or, pid, *o, pm)?)))
            .collect(),
        partners: near,
        refused: Default::default(),
        // Personality (s07 8.4) and the trait-scaled social need (8.3), on by default.
        traits: Some(st.traits(pid)),
        stress: p.map(|p| p.mind.stress_at(pm, &cfg.mood)).unwrap_or(0),
        sleep_pressure_min: p.and_then(|p| sleep_pressure(p, at)),
        wash_min: p.and_then(|p| since(p.ext.last_wash)),
        // Who is talked to has company already.
        talk_min: if st.talked_with(pid) {
            Some(0)
        } else {
            p.and_then(|p| since(p.ext.last_talk))
        },
        rent_overdue_min: rent_overdue,
        // The stored anchor decays with FEAR_HALF_MIN (s07 8.5).
        fear: p.map(|p| p.mind.fear.at(pm, &cfg.morale)).unwrap_or(0.0),
        body,
        exhausted: p
            .and_then(|p| p.body.as_ref())
            .map_or(0, |b| b.exhausted_level(&st.step_ctx(pid, at), &or.body)),
        beside: care::beside(st, or, pid, at),
        // Who bleeds goes only to one he reaches before he faints, his hands on the wounds.
        healer: if body.wound == WoundNeed::None {
            None
        } else {
            care::healer_for(st, or, pid, pid, at)
                .ok()
                .filter(|h| {
                    // Who is driven from outside and knows of it already is not asked again and again.
                    let asked = |x: &Person| {
                        let a = x.mind.alarm;
                        a.who == Some(pid) && pm - a.since < ASK_AGAIN_MIN
                    };
                    !(h.driven && st.people.get(h.who).is_some_and(asked))
                })
                .filter(|h| {
                    !body.bleeds || {
                        let road = match (where_at(st, pid, at), h.place) {
                            (Some(from), Some(to)) => road_between(st, or, pid, from, to, at),
                            _ => 0,
                        };
                        p.and_then(|p| p.body.as_ref())
                            .is_some_and(|b| b.keeps_conscious_for(f64::from(road) * 60.0))
                    }
                })
                .map(|h| h.who)
        },
        // Of the live turn only (`Daily::view`).
        called: None,
        fetch: None,
    }
}

impl DailyWorld for Daily<'_> {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        let partners = crate::contacts::partners(self.st, self.or, &self.actors, pid, pm);
        let mut v = agent_view(self.st, self.or, &partners, pid, pm);
        if v.shift_std.is_some() {
            v.shift_std =
                crate::time::shift_with_road(v.shift_std, self.lead(pid, pm), v.day_minutes);
        }
        if self.or.mind.agency.body_needs {
            let alarm = self.st.people.get(pid).map(|p| p.mind.alarm);
            v.called = alarm
                .filter(|a| a.since <= pm)
                .and_then(|a| a.who.zip(a.place));
            v.fetch = self
                .healer_to_fetch(pid, &v.beside, pm)
                .map(|(_, _, place)| place);
        }
        v
    }
    /// Who bleeds, or knows of somebody who does and comes to him or stands by him.
    fn urgent(&self, pid: PersonId, pm: i64) -> bool {
        self.or.mind.agency.body_needs
            && crate::contacts::conscious(self.st, pid)
            && self.st.people.get(pid).is_some_and(|p| {
                p.body.as_ref().is_some_and(|b| b.bleeds())
                    || (p.mind.alarm.place.is_some() && p.mind.alarm.since <= pm)
                    || (p.mind.alarm.who.is_some()
                        && care::beside(self.st, self.or, pid, Instant::at_minute(pm))
                            .values()
                            .any(|n| matches!(n, HelpNeed::Bleeding | HelpNeed::Labour)))
            })
    }
    fn roused(&mut self) -> Vec<(PersonId, i64)> {
        let fallen = std::mem::take(&mut self.st.fallen);
        self.pulled
            .extend(fallen.into_iter().map(|(who, at)| (who, at.minute().0)));
        std::mem::take(&mut self.pulled)
    }
    fn road_minutes(&self, pid: PersonId, req: &ActionRequest, pm: i64) -> u32 {
        // Hands are laid on a wound where he stands.
        if [PRESS, RELEASE_TOURNIQUET].contains(&req.verb.as_str()) {
            self.road.set(0);
            self.ground_gaps.borrow_mut().clear();
            return 0;
        }
        let at = Instant::at_minute(pm);
        let work = req.verb.as_str() == we_mind::person::verbs::verb::WORK;
        let ends = || {
            if work {
                role_road(self.st, pid, Role::Work, at)
            } else {
                request_road(self.st, self.or, pid, req, at)
            }
        };
        let road = if work {
            self.lead(pid, pm)
        } else {
            self.road(pid, ends(), pm)
        };
        // The queue asks just before it runs the turn, so the road and its gaps belong to that turn (`run`).
        *self.ground_gaps.borrow_mut() = if road > 0 {
            self.undecided_ground(pid, ends(), pm)
        } else {
            Vec::new()
        };
        self.road.set(road);
        road
    }
    fn local_minute(&self, pid: PersonId, pm: i64) -> u32 {
        self.st.clock_of(pid).local(Instant::at_minute(pm)).minute
    }
    fn verbs(&self, pid: PersonId) -> BTreeMap<VerbKey, Role> {
        let mut m = default_verbs(self.or.mind.agency.planner);
        // The Flee role's step (we-mind planner: "flee") is a catalogue verb of this crate.
        if let Ok(k) = VerbKey::new(crate::action::FLEE) {
            m.insert(k, Role::Flee);
        }
        // Care for the wounded. The queue only asks whether a verb is there, so `bandage` serves Help too. Who has no
        // bandage in reach does not think of it: he tends the wounded or seeks care.
        let agency = &self.or.mind.agency;
        if agency.body_needs {
            if crate::ports::has_bandage_in_reach(self.st, ActorId::Person(pid), self.st.moment()) {
                m.insert(we_mind::person::verbs::vkey("bandage"), Role::Care);
            }
            m.insert(we_mind::person::verbs::vkey(PRESS), Role::Care);
            m.insert(we_mind::person::verbs::vkey(RELEASE_TOURNIQUET), Role::Care);
            m.insert(we_mind::person::verbs::vkey(action::TEND), Role::Help);
            if agency.planner {
                m.insert(we_mind::person::verbs::vkey(action::SEEK_CARE), Role::Care);
            }
        }
        m
    }
    /// His own plus the purse and the larder of his household. Nothing of it is kept from one question to the next: his body
    /// eats when it lives on (`hold`, `go_and_act`), and so do those who share the larder.
    fn econ(&self, pid: PersonId) -> Option<Cow<'_, Econ>> {
        crate::household::planned_econ(self.st, pid)
    }
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs {
        let at = Instant::at_minute(pm);
        let lt = self.st.clock_of(pid).local(at);
        // The prices the judge will ask.
        let prices = self
            .st
            .people
            .get(pid)
            .and_then(|p| crate::prices::site_prices(self.st, self.or, p.core.site, at))
            .unwrap_or(SitePrices::normal(Money::ZERO));
        let econ = self.econ(pid);
        let meal_kcal = (self.st.people.get(pid))
            .map_or_else(we_body::needs::plate_kcal, crate::larder::meal_of);
        PlanInputs {
            prices,
            meal_kcal,
            light: crate::lacks::light_at(self.st, pid),
            raw: crate::action::eats_raw(self.st, self.or, pid),
            day: lt.day,
            minute: lt.minute,
            day_minutes: lt.day_minutes,
            to_wake: None,
            // From the minute he is there: the road comes first.
            to_shift_end: econ.as_ref().and_then(|e| e.job.as_ref()?.shift).map(|s| {
                let there = Instant::at_minute(pm + i64::from(self.lead(pid, pm)));
                let minute = self.st.clock_of(pid).local(there).minute;
                let waking = crate::lacks::waking(self.st, self.or, pid, at);
                let hours = s.to_std(lt.day_minutes);
                crate::lacks::work_left(&waking, hours, minute, lt.day_minutes)
            }),
            sleep_min: self.st.people.get(pid).map_or(0, |p| {
                sleep_len(lt.day_minutes, crate::life::human_age(self.or, &p.core, at))
            }),
            // Who has a meal at home does not ask what the stall has.
            stall: econ
                .filter(|e| {
                    in_store(&e.larder, false, false) + in_store(&e.larder, true, false) < meal_kcal
                })
                .and_then(|_| stall_for(self.st, pid)),
            coming: self.st.food_is_coming(pid),
        }
    }
    /// A body is stepped once a day: who is hurt, ill, cold or down decides by the body he has at his own minute, so the
    /// answer does not depend on how an advance is cut. Who lies unconscious waits, and is asked again; who is still on
    /// his way decides when he has arrived. A small child decides nothing: it only cries when it bleeds.
    /// It is the first question of every turn, so here the turn gets its instant (`WorldState::moment`): the world clock
    /// stands still while the turns run.
    fn hold(&mut self, pid: PersonId, pm: i64) -> Option<u32> {
        let at = Instant::at_minute(pm);
        crate::known::looks(self.st, pid, at);
        self.st.worked = Some(at);
        let driven = self.st.people.get(pid)?.control != ControlKind::Npc;
        if !driven {
            if let Some((patient, from, till)) = self.st.doings.in_hand(pid, at) {
                if from > at {
                    // Somebody is on his way to him: whatever he begins now he leaves then.
                    self.pulled.push((pid, from.minute().0));
                } else if care::stays(self.st, pid, patient, self.urgent(pid, pm)) {
                    self.settle(at);
                    return Some(till.since(at).as_minutes_ceil().max(1) as u32);
                } else {
                    self.st.lets_go(pid, at);
                }
            }
            // Whoever is asked anew has left off what he was at.
            self.st.break_off(pid, at);
        }
        self.settle(at);
        let agency = &self.or.mind.agency;
        if driven {
            self.seen_in_need(pid, at);
            let needs = self.st.people.get(pid).is_some_and(care::needs_help);
            return Some(if needs {
                to_next(pm, agency.press_minutes)
            } else {
                u32::MAX
            });
        }
        let ctx = self.st.step_ctx(pid, at);
        let stale = self.st.people.get(pid).is_some_and(|p| {
            crate::daily::is_unwell(p, self.or)
                || p.body.as_ref().is_some_and(|b| !b.vit.conscious())
                || body_needs(p, &ctx, &self.or.body).worst() > 0
        });
        if stale {
            let ev = crate::daily::catch_up_person(self.st, self.or, pid, at);
            self.events.extend(ev);
            self.lead.set(None);
        }
        let p = self.st.people.get(pid)?;
        if !p.core.alive {
            // He died of it; his plan is not written back.
            return Some(u32::MAX);
        }
        let or = self.or;
        let agency = &or.mind.agency;
        // Who gives birth stays where she is, as a small child does.
        let tended = crate::life::tended(or, &p.core, at) || care::in_labour(p);
        if p.body.as_ref().is_some_and(|b| !b.vit.conscious()) {
            let wait = if p.body.as_ref().is_some_and(|b| b.bleeds()) {
                agency.press_minutes
            } else {
                agency.min_minutes
            };
            let small = crate::life::tended(or, &p.core, at);
            self.st.left_alone(pid, at);
            if agency.body_needs {
                self.seen_in_need(pid, at);
            }
            return Some(if small { to_next(pm, wait) } else { wait });
        }
        let me = ActorId::Person(pid);
        // Also who sets out or is put somewhere within this very minute.
        let next = self
            .st
            .whereabouts
            .moves_between(me, at, Instant::MAX)
            .first()
            .copied();
        if let Some(t) = next {
            let minutes = (t.since(at).as_seconds_f64() / 60.0).ceil();
            return Some(minutes.max(1.0) as u32);
        }
        if agency.body_needs {
            self.heed_alarm(pid, at);
        }
        if tended {
            // The clock of a small child is not its own (`run_npcs`): it is looked at at the same minutes in every slice,
            // and no more once nothing ails it.
            let p = self.st.people.get(pid)?;
            return Some(if !crate::life::tended(or, &p.core, at) {
                agency.press_minutes.max(1)
            } else if p.body.as_ref().is_some_and(|b| b.bleeds()) {
                to_next(pm, agency.press_minutes)
            } else {
                u32::MAX
            });
        }
        let p = self.st.people.get(pid)?;
        if crate::daily::sleeps_on(p, at) {
            // A sleeper decides nothing: what calls for him wakes him, and so does his own fear; else he sleeps on.
            let left = p.body.as_ref()?.needs.sleep.until - p.body_min(at)?;
            let scared = crate::hazards::runs_scared(p, or, pm);
            if !(scared && care::rouse(self.st, or, pid, at, &mut self.events)) {
                return Some((left.ceil() as u32).max(1));
            }
        }
        if let Some(ev) = ask_for_food(self.st, self.or, pid, at) {
            self.events.extend(ev);
        }
        None
    }
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let undecided = self.ground_gaps.take();
        let road = self.road.take();
        let v = req.verb.as_str();
        if v == PRESS {
            let (on, minutes) = (
                person_of(req).unwrap_or(pid),
                self.or.mind.agency.press_minutes,
            );
            self.lead.set(None);
            return care::press(
                self.st,
                self.or,
                pid,
                on,
                None,
                Instant::at_minute(at),
                f64::from(minutes) * 60.0,
                &mut self.events,
            )
            .map(|_| minutes)
            .map_err(str::to_string);
        }
        let goal = match req.target {
            Some(TargetRef::Place(place)) if v == GO_TO_PLACE => Some(place),
            _ => None,
        };
        // Whom he fetches the healer for; the walk to who cried is no such errand.
        let errand = goal.and_then(|goal| {
            let pm = at - i64::from(road);
            let near = care::beside(self.st, self.or, pid, Instant::at_minute(pm));
            self.healer_to_fetch(pid, &near, pm)
                .filter(|(_, _, place)| *place == goal)
        });
        let (out, ev, walked) = go_and_act(self.st, self.or, self.exec, pid, req, at, road);
        // Who is refused at the end of his road has lived the way there.
        let changed = out.n > 0 || walked > 0 || !ev.is_empty();
        self.events.extend(ev);
        if changed {
            // It may have moved or hurt somebody.
            self.lead.set(None);
            // He walked a road whose ground was undecided at the minute he set out.
            for (code, about) in undecided {
                self.events.extend(self.st.gap(code, about));
                self.told.insert((code, about));
            }
        }
        if goal.is_some() && !out.done {
            // He cannot get there: he does not try for ever.
            if let Some(p) = self.st.people.get_mut(pid) {
                p.mind.alarm.place = None;
            }
        }
        if let (true, Some((healer, patient, _))) = (out.done, errand) {
            self.tell_healer(pid, healer, patient, at + i64::from(out.cost.minutes));
        }
        if !out.done && walked > 0 && walked < road {
            // He stands before a locked door and decides anew there.
            let came = at - i64::from(road) + i64::from(walked);
            self.pulled.push((pid, came));
        }
        spent_on(&out, walked)
    }
}

/// \[NEW\] What an act took of the turn besides the road, in minutes; Err = nothing was done and nothing spent, and the same
/// turn goes on to the next choice. Who has walked `walked` minutes for what then came to nothing has walked them: he
/// decides anew when they are over, from where he stands.
fn spent_on(out: &we_contracts::actions::Outcome, walked: u32) -> Result<u32, String> {
    if out.done || walked > 0 || out.cost.minutes > 0 {
        return Ok(out.cost.minutes);
    }
    let code = out.code().map(|c| c.as_str().to_string());
    Err(code.unwrap_or_else(|| "refused".to_string()))
}

/// \[NEW\] `action::run` for `pid`, who walks `road` minutes and arrives at minute `at`: the one way of the queue and of who
/// is driven from outside. Also the minutes he walked: none when he was refused before he set out. Before an act of care
/// both bodies live up to its minute, so there he sets out by what he knows then, and what became of him and of the other
/// on the way, and whether the healer is there at all, he learns when he comes.
fn go_and_act(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    pid: PersonId,
    req: &ActionRequest,
    at: i64,
    road: u32,
) -> (we_contracts::actions::Outcome, Vec<SimEvent>, u32) {
    let v = req.verb.as_str();
    let (mut events, mut walked) = (Vec::new(), 0);
    let there = Instant::at_minute(at);
    // A dressing works from now on, not for the time his body has not lived yet.
    let aid = |e: &action::CatalogEntry| matches!(e.handler, action::Handler::Port("aid", _));
    let cares = v == action::SEEK_CARE || action::entry(v).is_some_and(aid);
    if cares {
        let leaves = Instant::at_minute(at - i64::from(road));
        let to = action::destination(st, or, pid, req, leaves);
        if to.is_some() || road > 0 {
            let may = action::may_begin(st, or, exec, req, leaves);
            if !may.ok {
                let no = we_contracts::actions::Outcome::refused(0, may);
                return (no, events, 0);
            }
        }
        let goal = person_of(req).zip(to);
        if let Some((h, to)) = goal {
            let way = (Span::minutes(i64::from(road)), there);
            let (m, ev) = action::walk_to_healer(st, or, pid, h, to, way);
            events.extend(ev);
            walked = m;
        }
        let other = person_of(req).filter(|o| crate::contacts::together(st, pid, *o, there));
        for who in [pid, other.unwrap_or(pid)] {
            events.extend(crate::daily::catch_up_person(st, or, who, there));
        }
        if road > 0 && !crate::contacts::conscious(st, pid) {
            // He fell on the way, and lies where he had come to.
            let last = there.saturating_add(Span::ms(-1));
            if let Some(place) = where_at(st, pid, last) {
                (st.whereabouts).relocate(ActorId::Person(pid), place, None, there);
            }
        } else if let Some((h, to)) = goal {
            let found = crate::known::comes_for(st, pid, h, to, there);
            if !found {
                let no = action::RefusalCode::Care(care::NoCare::NoHealer).verdict();
                let out = we_contracts::actions::Outcome::refused(0, no);
                return (out, events, walked);
            }
        }
    }
    let (mut out, ev) = action::run_after_road(st, or, exec, req, Some(there), road, true);
    events.extend(ev);
    if out.n > 0 {
        walked = road;
    } else if !cares && road > 0 {
        // He came as far as a locked door.
        walked = std::mem::take(&mut out.cost.minutes);
    }
    (out, events, walked)
}

/// \[NEW\] A request of somebody driven from outside, who sets out at `now`: he walks the road the same request would take
/// an NPC (`action::destination`), and the act begins where it ends. Also the minutes of that road. Who is
/// refused before he sets out has walked none.
pub fn set_out_and_act(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    req: &ActionRequest,
    now: Instant,
) -> (we_contracts::actions::Outcome, Vec<SimEvent>, u32) {
    let ends = req
        .actor
        .person()
        .and_then(|pid| Some((pid, request_road(st, or, pid, req, now)?)))
        .filter(|_| action::judge(st, or, req).ok);
    let Some((pid, (from, to))) = ends else {
        let (out, ev) = action::run_after_road(st, or, exec, req, Some(now), 0, true);
        return (out, ev, 0);
    };
    let (road, ground) = road_and_ground(st, or, pid, from, to, now);
    let mut events: Vec<SimEvent> = if road > 0 && road_outside(st, or, pid, from, to) {
        road_gaps(ground.as_ref())
            .into_iter()
            .filter_map(|(code, about)| st.gap(code, about))
            .collect()
    } else {
        Vec::new()
    };
    let at = now.minute().0.saturating_add(i64::from(road));
    let (out, ev, walked) = go_and_act(st, or, exec, pid, req, at, road);
    events.extend(ev);
    (out, events, walked)
}

/// The person a request is about.
fn person_of(req: &ActionRequest) -> Option<PersonId> {
    req.target.as_ref()?.actor()?.person()
}

/// Minutes from `pm` to the next minute of the fixed round of `every` minutes.
fn to_next(pm: i64, every: u32) -> u32 {
    let every = every.max(1);
    every - pm.rem_euclid(i64::from(every)) as u32
}

impl Daily<'_> {
    /// Ends the acts that are over by `at` (`action::doing`).
    fn settle(&mut self, at: Instant) {
        for s in action::doing::settle(self.st, self.or, at) {
            self.events.extend(s.events);
            self.lead.set(None);
        }
    }
    /// Who cannot cry for himself, or is driven from outside, is seen by those beside him at `at`, and they come.
    fn seen_in_need(&mut self, pid: PersonId, at: Instant) {
        let Some(p) = self.st.people.get_mut(pid) else {
            return;
        };
        p.mind.alarm.own = care::needs_help(p);
        if !p.mind.alarm.own {
            return;
        }
        let here = where_at(self.st, pid, at);
        let beside = |o: &PersonId| here.is_some() && where_at(self.st, *o, at) == here;
        let by: Vec<PersonId> = self.actors.iter().copied().filter(beside).collect();
        let come = care::cry(self.st, self.or, &by, pid, at, false, &mut self.events);
        self.pulled
            .extend(come.into_iter().map(|o| (o, at.minute().0)));
    }
    /// \[NEW\] What he knows now of his own need and of who called him; who bleeds or gives birth cries for help.
    fn heed_alarm(&mut self, pid: PersonId, at: Instant) {
        let here = where_at(self.st, pid, at);
        let Some(p) = self.st.people.get(pid) else {
            return;
        };
        let needs = care::needs_help(p);
        let mut alarm = p.mind.alarm;
        alarm.own = needs;
        if alarm.place.is_some() && alarm.place == here {
            alarm.place = None;
        }
        let over = |who: PersonId| !self.st.people.get(who).is_some_and(care::needs_help);
        // Who is still on his way does not know that it is over.
        if alarm.place.is_none() && alarm.who.is_some_and(over) {
            alarm.who = None;
        }
        if alarm != p.mind.alarm {
            if let Some(p) = self.st.people.get_mut(pid) {
                p.mind.alarm = alarm;
            }
        }
        if needs {
            let come = care::cry(
                self.st,
                self.or,
                &self.actors,
                pid,
                at,
                true,
                &mut self.events,
            );
            self.pulled
                .extend(come.into_iter().map(|o| (o, at.minute().0)));
        }
    }
    /// \[NEW\] The healer whom `pid` can fetch for the most urgent of those who bleed beside him, that one, and where the
    /// healer is. Nobody leaves an unconscious man alone for it, a healer sees to him himself, and a healer who knows of
    /// it needs no messenger.
    fn healer_to_fetch(
        &self,
        pid: PersonId,
        near: &BTreeMap<PersonId, HelpNeed>,
        pm: i64,
    ) -> Option<(PersonId, PersonId, PlaceId)> {
        let at = Instant::at_minute(pm);
        let patient = near
            .iter()
            .find(|(_, need)| **need == HelpNeed::Bleeding)
            .map(|(who, _)| *who)?;
        if care::is_healer(self.st.people.get(pid)?) {
            return None;
        }
        let place = where_at(self.st, pid, at)?;
        let b = self.st.people.get(patient)?.body.as_ref()?;
        if !b.vit.conscious() && b.pressed().is_empty() {
            return None;
        }
        let healer = care::healer_for(self.st, self.or, pid, patient, at).ok()?;
        let there = healer.place.filter(|p| *p != place)?;
        let knows = self.st.people.get(healer.who)?.mind.alarm.who == Some(patient);
        // One who sleeps is woken by the messenger.
        (!knows && care::would_heed(self.st, self.or, healer.who, patient, at))
            .then_some((healer.who, patient, there))
    }
    /// \[NEW\] The messenger `by` stands before the healer at personal minute `pm`, if he finds him, wakes him if he sleeps
    /// and tells him who bleeds and where.
    fn tell_healer(&mut self, by: PersonId, healer: PersonId, patient: PersonId, pm: i64) {
        let at = Instant::at_minute(pm);
        // He went where he thought the healer was.
        let Some(here) = where_at(self.st, by, at) else {
            return;
        };
        if !crate::known::comes_for(self.st, by, healer, here, at) {
            return;
        }
        let Some(place) = where_at(self.st, patient, at) else {
            return;
        };
        if !care::rouse(self.st, self.or, healer, at, &mut self.events)
            || !care::would_heed(self.st, self.or, healer, patient, at)
        {
            return;
        }
        care::call(self.st, healer, patient, Some(place), at, &mut self.events);
        self.pulled.push((healer, pm));
    }
}

/// \[NEW\] Whether the start of a slice breaks into what somebody does: a wound he has not felt yet, awake or
/// senseless, and a faint that finds him busy for longer than the senseless are left alone. Who is looked at already
/// (`Daily::hold`) keeps the minutes of his turns, so they do not depend on where the slices begin.
fn breaks_in(st: &WorldState, or: &WorldOracles, who: PersonId, busy_until: i64) -> bool {
    let Some(p) = st.people.get(who) else {
        return false;
    };
    let agency = &or.mind.agency;
    let down = p.body.as_ref().is_some_and(|b| !b.vit.conscious());
    let hurt = agency.body_needs
        && !p.mind.alarm.own
        && care::needs_help(p)
        && (down || crate::contacts::awake_at(st, who, st.now));
    hurt || (down && busy_until > st.now.minute().0 + i64::from(agency.min_minutes))
}

/// Runs NPC turns due at or before `clock`, at most `limit`, in `(busy_until, id)` order. The
/// world clock never moves here. Returns the number of turns taken.
pub fn run_npcs(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    clock: Instant,
    limit: usize,
) -> (usize, Vec<SimEvent>) {
    // A small child has no turns of its own: others tend it (`daily::pass_unwatched`). One that bleeds or lies
    // unconscious is asked all the same: its body lives these minutes, and it cries. Its clock stays with the other pass.
    let child = |st: &WorldState, id: PersonId| {
        st.people
            .get(id)
            .is_some_and(|p| crate::life::tended(or, &p.core, st.now))
    };
    let (children, ids): (Vec<PersonId>, Vec<PersonId>) =
        actors(st, None).into_iter().partition(|id| child(st, *id));
    let mut plans: BTreeMap<PersonId, Plan> = ids
        .iter()
        .filter_map(|id| st.people.get(*id).map(|p| (*id, p.plan.clone())))
        .collect();
    // Who lies unconscious lives these minutes in his turns, beside those who help him.
    let start = st.now.minute().0;
    st.fallen.clear();
    action::doing::heed(st);
    for (id, plan) in &mut plans {
        if breaks_in(st, or, *id, plan.busy_until) {
            plan.busy_until = plan.busy_until.min(start);
        }
    }
    let agency = &or.mind.agency;
    let mut looked_at: BTreeSet<PersonId> = children.into_iter().collect();
    // Who is driven from outside decides for himself, but who sees him bleed comes.
    for (id, p) in st.people.iter_mut() {
        let free = p.core.alive && p.scene_held.is_none() && !p.on_road();
        if p.control == ControlKind::Npc || !free || !agency.body_needs {
            continue;
        }
        if !care::needs_help(p) {
            p.mind.alarm.own = false;
        }
        looked_at.insert(id);
    }
    for id in &looked_at {
        let Some(p) = st.people.get(*id) else {
            continue;
        };
        let mut plan = p.plan.clone();
        let child = p.control == ControlKind::Npc;
        let ails = |b: &we_body::body::Body| b.bleeds() || !b.vit.conscious();
        if !(care::needs_help(p) || child && p.body.as_ref().is_some_and(ails)) {
            // Nothing ails him: he is asked only when that begins (`WorldState::fallen`).
            plan.busy_until = i64::MAX;
            plans.insert(*id, plan);
            continue;
        }
        // One that is looked at already, or only lies there, is asked at the same minutes however the advance is cut.
        let bleeds = care::needs_help(p);
        let every = if bleeds {
            agency.press_minutes
        } else {
            agency.min_minutes
        };
        let first = if p.mind.alarm.own || !bleeds {
            start + (-start).rem_euclid(i64::from(every.max(1)))
        } else {
            start
        };
        plan.busy_until = first;
        plans.insert(*id, plan);
    }
    let (turns, events) = st.at_moment(st.moment(), |st| {
        let mut w = Daily::new(st, or, exec, ids);
        let rep = we_mind::step_people(&mut w, &mut plans, clock.minute().0, limit, &or.mind);
        // Whoever still has a turn before the clock may be broken off in it.
        if rep.turns < limit {
            w.settle(clock);
        }
        crate::known::all_look(w.st, clock);
        (rep.turns, w.events)
    });
    for (id, plan) in plans {
        if looked_at.contains(&id) {
            continue;
        }
        let Some(p) = st.people.get_mut(id) else {
            continue;
        };
        // The agenda holds the clock as the state has it: a cry in this very step may have moved it since the step began.
        let old = Some(p.plan.busy_until);
        if !p.core.alive {
            // His clock stops at his death, however the advance was cut.
            let where_ = p.plan.where_;
            p.plan = plan;
            p.plan.busy_until = p.core.dies.minute().0;
            if p.ext.squad.is_some() {
                p.plan.where_ = where_;
            }
            st.schedule_wake(id, old);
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
    for id in looked_at {
        if let Some(p) = st.people.get_mut(id).filter(|p| !p.core.alive) {
            let old = p.plan.busy_until;
            p.plan.busy_until = p.core.dies.minute().0;
            st.schedule_wake(id, Some(old));
        }
    }
    (turns, events)
}

/// Explicit NPC step (w1 3.9 `step_people`): `limit` outside 1..=64 is an error.
pub fn step_people(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    limit: usize,
) -> SimResult<(usize, Vec<SimEvent>)> {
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
    use crate::tests::{oracles, req, site_a, spot, world};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, Location};
    use we_contracts::scales::{Light, LinkKind, PlaceKind, WoundKind};
    use we_contracts::space::{Link, PlaceGraph};
    use we_core::id::{ActorId, PlaceId, WorldSeed};

    const HOME: PlaceId = PlaceId(1);
    const STREET: PlaceId = PlaceId(2);
    const WORK: PlaceId = PlaceId(3);

    /// The planner goes by the same steps whether the goods and the dues are in the purse or not, and the rest of it is
    /// the same to the last gram.
    #[test]
    fn the_planner_misses_nothing_in_a_purse_without_goods() {
        use crate::household::{planned_econ, pooled_econ, purse_head};
        use we_contracts::keys::GoodId;
        use we_core::time::LocalDay;
        use we_mind::agency::planner::{expand, PlanCtx};
        use we_mind::person::money::{Due, IncomeKind};
        let or = oracles(false);
        let (mut st, ids) = world(21, &or);
        let (head, member) = (ids[0], ids[1]);
        let now = st.now;
        for (pid, n) in [(head, 3), (member, 2)] {
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(PlaceId(501));
            for good in ["rope", "soap"] {
                p.econ.stock.0.insert(GoodId::new(good).expect("good"), n);
            }
            p.econ.dues.push(Due {
                kind: IncomeKind::Wage,
                day: LocalDay(3),
                amount: Money(70),
                payer: Party::World,
            });
        }
        assert_eq!(purse_head(&st, member), Some(head));
        let mut steps = 0;
        for (his, hers) in [(1000, 200), (-50, 30_000), (40_000, -7), (0, 0)] {
            st.people.get_mut(head).expect("p").econ.wallet.cash = Money(his);
            st.people.get_mut(member).expect("p").econ.wallet.cash = Money(hers);
            for pid in ids.iter().copied() {
                let full = pooled_econ(&st, pid).expect("econ");
                let lean = planned_econ(&st, pid).expect("econ").into_owned();
                let bare = Econ {
                    stock: Default::default(),
                    dues: Vec::new(),
                    ..full.clone()
                };
                // Who shares no purse plans with his own as it is.
                assert_eq!(lean, if pid == member { bare } else { full.clone() });
                let both = if pid == member {
                    his.max(0) + hers.max(0)
                } else {
                    st.people.get(pid).expect("p").econ.wallet.cash.0
                };
                assert_eq!(lean.wallet.cash, Money(both));
                let mut exec = NoExecutor;
                let d = Daily::new(&mut st, &or, &mut exec, ids.clone());
                let inp = d.plan_inputs(pid, now.minute().0);
                let ctx = |econ, minute| PlanCtx {
                    econ,
                    prices: inp.prices,
                    day: inp.day,
                    minute,
                    day_minutes: inp.day_minutes,
                    light: inp.light,
                    raw: inp.raw,
                    to_wake: None,
                    to_shift_end: inp.to_shift_end,
                    wound: WoundNeed::None,
                    bleeds: false,
                    healer: false,
                    help: None,
                    sleep_min: inp.sleep_min,
                    stall: inp.stall.as_ref(),
                    meal_kcal: inp.meal_kcal,
                    coming: false,
                };
                for role in Role::ALL {
                    for minute in (0..inp.day_minutes).step_by(60) {
                        let none = BTreeSet::new();
                        let way = expand(role, &ctx(&lean, minute), &none);
                        assert_eq!(way, expand(role, &ctx(&full, minute), &none));
                        steps += way.len();
                    }
                }
            }
        }
        let full = pooled_econ(&st, member).expect("econ");
        let own = |pid| &st.people.get(pid).expect("p").econ;
        let kcal = |e: &Econ| in_store(&e.larder, false, false) + in_store(&e.larder, true, false);
        let (a, b) = (kcal(own(head)), kcal(own(member)));
        assert!(a > 0.0 && (kcal(&full) - a - b).abs() < 1e-6 * a);
        assert!(full.stock.0.values().filter(|n| **n == 5).count() == 2 && full.dues.len() == 1);
        assert!(steps > 0);
    }

    /// The energy of the sound food in a larder.
    fn in_larder(e: &Econ) -> f64 {
        in_store(&e.larder, false, false) + in_store(&e.larder, true, false)
    }

    /// A head and a member of one household at the end of a day nobody acted on, with food for `meals` meals; one of the
    /// two is hurt, so that his body lives the day, and eats, when his turn begins.
    fn table_for_two(hurt: usize, meals: f64) -> (WorldState, WorldOracles, [PersonId; 2], i64) {
        let or = oracles(false);
        let (mut st, ids) = world(27, &or);
        let two = [ids[0], ids[1]];
        for pid in two {
            st.people.get_mut(pid).expect("p").ext.home = Some(HOME);
        }
        assert_eq!(crate::household::purse_head(&st, two[1]), Some(two[0]));
        tie_the_leg(&mut st, two[hurt]);
        let meal = crate::larder::meal_of(st.person(two[hurt]).expect("p"));
        let head = st.people.get_mut(two[0]).expect("head");
        let too_much = 1.0 - meals * meal / in_larder(&head.econ);
        assert!(too_much > 0.0);
        for lot in head.econ.larder.0.clone() {
            (head.econ.larder).take(&lot.spec, lot.lump.kg() * too_much);
        }
        // Later he would be asleep from want of sleep, and a sleeper chooses nothing.
        let evening = st.now.minute().0 + 15 * 60;
        (st, or, two, evening)
    }

    /// His body may eat when his turn begins: he chooses by the larder as it is then, and who finds no meal in it looks at
    /// the stall.
    #[test]
    fn who_ate_before_he_chose_chooses_by_what_is_left() {
        let (mut st, or, [_, me], pm) = table_for_two(1, 1.5);
        let mut exec = NoExecutor;
        let ids = actors(&st, None);
        let mut d = Daily::new(&mut st, &or, &mut exec, ids);
        let before = in_larder(&d.econ(me).expect("econ"));
        assert!(d.plan_inputs(me, pm).stall.is_none(), "a meal is there");
        assert_eq!(d.hold(me, pm), None, "he chooses now");
        let left = in_larder(&crate::household::pooled_econ(d.st, me).expect("econ"));
        assert!(left < before, "he ate nothing: {left} of {before}");
        assert_eq!(in_larder(&d.econ(me).expect("econ")), left);
        let inp = d.plan_inputs(me, pm);
        assert!(
            left < inp.meal_kcal && inp.stall.is_some(),
            "{left} {inp:?}"
        );
    }

    /// Whoever of a household eats, the other, who has his turn in the same slice, chooses by what he left.
    #[test]
    fn who_shares_the_larder_chooses_by_what_the_other_left() {
        for hurt in [0, 1] {
            let (mut st, or, two, pm) = table_for_two(hurt, 1.5);
            let other = two[1 - hurt];
            let mut exec = NoExecutor;
            let ids = actors(&st, None);
            let mut d = Daily::new(&mut st, &or, &mut exec, ids);
            d.hold(two[hurt], pm);
            let now = |d: &Daily<'_>| {
                in_larder(&crate::household::pooled_econ(d.st, other).expect("econ"))
            };
            let left = now(&d);
            assert_eq!(d.hold(other, pm), None, "he chooses now");
            assert_eq!(now(&d), left, "the other has eaten nothing");
            assert_eq!(in_larder(&d.econ(other).expect("econ")), left);
            let inp = d.plan_inputs(other, pm);
            assert!(
                left < inp.meal_kcal && inp.stall.is_some(),
                "{left} {inp:?}"
            );
        }
    }

    /// home - street - work, 600 m each under the open sky.
    fn roads() -> GraphRoads {
        let link = |a: PlaceId, b: PlaceId, kind: LinkKind| Link {
            a,
            b,
            kind,
            length_m: Some(600.0),
            door_id: None,
        };
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places: vec![
                spot(HOME, PlaceKind::Room, Light::Indoor),
                spot(STREET, PlaceKind::Street, Light::Outdoor),
                spot(WORK, PlaceKind::Market, Light::Outdoor),
            ],
            links: vec![
                link(HOME, STREET, LinkKind::Door),
                link(STREET, WORK, LinkKind::Street),
            ],
            doors: Vec::new(),
            home: None,
            work: None,
        };
        GraphRoads {
            graphs: [(site_a(), graph)].into_iter().collect(),
            opts: Default::default(),
        }
    }

    fn put(st: &mut WorldState, or: &WorldOracles, pid: PersonId, place: PlaceId) {
        let now = st.now;
        crate::effects::apply_effects(
            st,
            or,
            &[Effect::Move {
                who: ActorId::Person(pid),
                to: Location { place, pos: None },
            }],
            None,
            now,
        )
        .expect("move");
    }

    fn place_of(st: &WorldState, pid: PersonId) -> Option<PlaceId> {
        st.whereabouts.bound_for(ActorId::Person(pid))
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
        let mut w = we_body::types::Wound::new(
            we_checks::WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            WoundKind::Cut,
            1,
            0.0,
            st.now,
        );
        w.tourniquet_s = Some(0.0);
        st.people
            .get_mut(pid)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .wounds
            .push(w);
    }

    /// The first minute from now on at which the person is on shift, and still is two hours later.
    fn on_shift(st: &WorldState, pid: PersonId) -> i64 {
        let job = st
            .people
            .get(pid)
            .and_then(|p| p.econ.job.as_ref())
            .expect("job");
        let works = |m: i64| {
            let lt = st.clock_of(pid).local(Instant::at_minute(m));
            we_mind::person::work::on_shift(job, lt.minute, lt.day_minutes)
        };
        let now = st.now.minute().0;
        (now..now + 8 * 1440)
            .find(|m| works(*m) && works(*m + 120))
            .expect("a shift within a week")
    }

    /// Dry and snowy spells of `spell` minutes, the first one from minute `from` on being dry.
    struct Spells {
        from: i64,
        spell: i64,
    }
    impl WeatherOracle for Spells {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let snow = if (at.minute().0 - self.from)
                .div_euclid(self.spell)
                .rem_euclid(2)
                == 1
            {
                2.0
            } else {
                0.0
            };
            Some(WeatherSample {
                air_c: -10.0,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: snow,
                snow_mm_h: snow,
                fog: false,
            })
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
            p.mind.fear = we_mind::mind::morale::FearAnchor {
                m: now.minute().0,
                v: 90.0,
            };
            p.plan.busy_until = now.minute().0;
            let (_, ev) = run_npcs(&mut st, &or, &mut NoExecutor, now, STEP_LIMIT);
            let fled = ev.iter().find_map(|e| match e {
                SimEvent::Action {
                    actor,
                    verb,
                    done: true,
                    cost,
                    ..
                } if *actor == ActorId::Person(me) && verb.as_str() == action::FLEE => {
                    Some(cost.minutes)
                }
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
            let road = d.road_minutes(me, &req(me, "work"), pm);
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
        or.weather = Some(Arc::new(Spells {
            from: dry - 300,
            spell: 600,
        }));
        let mut exec = NoExecutor;
        let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
        let roads = [dry, snow].map(|pm| d.road_minutes(me, &req(me, "work"), pm));
        assert!(
            roads[0] > 0 && roads[1] > roads[0],
            "dry and snow: {roads:?}"
        );
        for (pm, road) in [dry, snow].into_iter().zip(roads) {
            let bare = agent_view(d.st, &or, &d.actors, me, pm)
                .shift_std
                .expect("shift")
                .0;
            let led = d.view(me, pm).shift_std.expect("shift").0;
            assert_eq!(
                (i64::from(bare) - i64::from(led)).rem_euclid(1440),
                i64::from(road),
                "minute {pm}"
            );
        }
        drop(d);
        // The way home from work is another arm of `road_minutes`.
        put(&mut st, &or, me, WORK);
        let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
        let home = [dry, snow].map(|pm| d.road_minutes(me, &req(me, "sleep"), pm));
        assert!(
            home[0] > 0 && home[1] > home[0],
            "home in dry and snow: {home:?}"
        );
    }

    /// Commutes in changing weather do not depend on how an advance is cut into calls.
    #[test]
    fn commutes_in_changing_weather_are_step_size_independent() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        // Spells of 5 hours: a commute rarely has the weather of the midnight an advance step starts at.
        or.weather = Some(Arc::new(Spells {
            from: 0,
            spell: 300,
        }));
        let total = 8 * 1440;
        let go = |steps: &[i64]| {
            let (mut st, me) = commuter(64, &or, HOME);
            let ev: Vec<SimEvent> = steps
                .iter()
                .flat_map(|s| advance_minutes(&mut st, &or, &mut NoExecutor, *s).expect("advance"))
                .collect();
            let arrivals: Vec<Instant> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Arrived {
                        who,
                        place: WORK,
                        at,
                    } if *who == ActorId::Person(me) => Some(*at),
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
                assert_eq!(d.road_minutes(me, &req(me, "work"), pm), 13);
            }
            assert_eq!(count(), 1);
            assert_eq!(d.road_minutes(me, &req(me, "work"), pm + 1), 13);
            assert_eq!(count(), 2, "another minute is another road");
            assert_eq!(d.road_minutes(me, &req(me, "work"), pm), 13);
            d.run(me, &req(me, "work"), pm + 13).expect("work");
            assert_eq!(
                d.road_minutes(me, &req(me, "work"), pm + 13),
                0,
                "he is at work then"
            );
        }
        put(&mut st, &or, me, HOME);
        st.people
            .get_mut(me)
            .and_then(|p| p.econ.job.as_mut())
            .expect("job")
            .shift = None;
        let before = count();
        assert_eq!(
            Daily::new(&mut st, &or, &mut exec, vec![me])
                .view(me, pm)
                .shift_std,
            None
        );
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
            Arc::new(Wet {
                air_c,
                mm_h,
                asked: AtomicU32::new(0),
            })
        }
    }
    impl WeatherOracle for Wet {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            Some(WeatherSample {
                air_c: self.air_c,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: self.mm_h,
                snow_mm_h: if self.air_c < 0.0 { self.mm_h } else { 0.0 },
                fog: false,
            })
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
        let cases = [
            (roads(), true, 10.0, 2.0, mud),
            (inner.clone(), false, 10.0, 2.0, mud),
            (roads(), true, -10.0, 0.0, snow),
            (inner, false, -10.0, 0.0, snow),
        ];
        for (graph, outside, air_c, mm_h, gap) in cases {
            let mut or = oracles(false);
            or.roads = Some(Arc::new(graph));
            let (mut st, me) = commuter(67, &or, HOME);
            or.weather = Some(Wet::new(air_c, mm_h));
            assert_eq!(road_outside(&st, &or, me, HOME, WORK), outside);
            let pm = on_shift(&st, me);
            assert_eq!(
                or.road_ground_gaps(&st, me, Instant::at_minute(pm)),
                [gap],
                "the open ground of the site is undecided"
            );
            let mut exec = NoExecutor;
            let mut d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            assert!(d.told.is_empty());
            let road = d.road_minutes(me, &req(me, "work"), pm);
            assert!(road > 0, "a road of 1200 m");
            d.run(me, &req(me, "work"), pm + i64::from(road))
                .expect("work");
            let text = format!("{}:{}", gap.0, gap.1);
            let told = d
                .events
                .iter()
                .filter(|e| matches!(e, SimEvent::Gap { code } if *code == text))
                .count();
            let want: BTreeSet<RoadGap> = outside.then_some(gap).into_iter().collect();
            assert_eq!((told, &d.told), (want.len(), &want), "{:?}", d.events);
            drop(d);
            // Home again on the same ground: the world remembers what it told.
            let d = Daily::new(&mut st, &or, &mut exec, vec![me]);
            assert_eq!(d.told, want);
            // Once he is at work the way home is before him.
            let later = pm + i64::from(road);
            assert!(d.road_minutes(me, &req(me, "sleep"), later) > 0);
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
        assert_eq!(
            road_lead_in(&st, &or, me, now, || panic!("he is at work")),
            0
        );
        put(&mut st, &or, me, HOME);
        or.roads = None;
        assert_eq!(
            road_lead_in(&st, &or, me, now, || panic!("no roads known")),
            0
        );
    }

    fn outside_is_read_once(mud_rain_mm: Option<f64>, air_c: f64) {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        or.cfg.mud_rain_mm = mud_rain_mm;
        let (mut st, me) = commuter(66, &or, HOME);
        let other = st
            .people
            .iter()
            .find(|(id, p)| *id != me && p.core.site == site_a() && p.econ.job.is_some())
            .map(|(id, _)| id)
            .expect("a second worker");
        st.people
            .get_mut(other)
            .and_then(|p| p.econ.job.as_mut())
            .expect("job")
            .place = Some(WORK);
        put(&mut st, &or, other, HOME);
        let sky = Wet::new(air_c, 2.0);
        or.weather = Some(sky.clone());
        let pm = st.now.minute().0;
        let fresh =
            [me, other].map(|p| role_road_minutes(&st, &or, p, Role::Work, Instant::at_minute(pm)));
        assert!(fresh.iter().all(|m| *m > 0), "{fresh:?}");
        let mut exec = NoExecutor;
        let d = Daily::new(&mut st, &or, &mut exec, vec![me, other]);
        // The readings since the last call.
        let reads = || sky.asked.swap(0, Ordering::Relaxed);
        reads();
        crate::sky::outside_body_env(d.st, &or, site_a(), Instant::at_minute(pm));
        let single = reads();
        assert!(single > 0);
        assert_eq!(d.road_minutes(me, &req(me, "work"), pm), fresh[0]);
        assert_eq!(
            reads(),
            single,
            "the pace and the gaps of the ground come from one reading"
        );
        let undecided = or.road_ground_gaps(d.st, me, Instant::at_minute(pm));
        assert_eq!(
            undecided.is_empty(),
            mud_rain_mm.is_some() || air_c < 0.0,
            "{undecided:?}"
        );
        assert_eq!(*d.ground_gaps.borrow(), undecided);
        reads();
        let (road, ground) = road_and_ground(d.st, &or, me, HOME, WORK, Instant::at_minute(pm));
        assert_eq!((road, road_gaps(ground.as_ref())), (fresh[0], undecided));
        assert_eq!(reads(), single, "a single road too");
        assert_eq!(d.road_minutes(other, &req(other, "work"), pm), fresh[1]);
        assert_eq!(reads(), 0, "the same site at the same minute");
        d.road_minutes(other, &req(other, "work"), pm + 1);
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
    use we_mind::agency::schedule::{rested_min, sleep_len};

    /// People who decide for themselves sleep one night a day (s07 3.10), not a second one because
    /// they woke before the night window closed.
    #[test]
    fn people_sleep_about_eight_hours_a_day() {
        const DAYS: i64 = 10;
        let or = oracles(true);
        for seed in [44, 45, 46] {
            let (mut st, _) = world(seed, &or);
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, DAYS * 1440)
                .expect("advance");
            let people: Vec<PersonId> = st
                .residents(site_a())
                .into_iter()
                .filter(|pid| {
                    st.people
                        .get(*pid)
                        .is_some_and(|p| p.core.alive && p.core.born < Instant::at_minute(10_000))
                })
                .collect();
            assert!(!people.is_empty(), "seed {seed}");
            for me in people {
                let slept: i64 = ev
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action {
                            actor,
                            verb,
                            done: true,
                            cost,
                            ..
                        } if *actor == ActorId::Person(me) && verb.as_str() == "sleep" => {
                            Some(i64::from(cost.minutes))
                        }
                        _ => None,
                    })
                    .sum();
                let hours = slept as f64 / 60.0 / DAYS as f64;
                // Eight hours are the night of a grown body: a child sleeps longer, the old less.
                let age = st.people.get(me).expect("me").core.age_years(st.now);
                let need = we_body::sleep::sleep_need_min(age, 1440.0) / 60.0;
                assert!(
                    (need - 1.5..=need + 1.5).contains(&hours),
                    "seed {seed} {me:?}, {age} years: {hours} h a day of {need}"
                );
            }
        }
    }

    /// On a day of forty hours he sleeps twice, in the two windows of the day, a third of the time in all.
    #[test]
    fn two_sleeps_on_a_day_of_forty_hours() {
        const DAY: i64 = 2400;
        let or = oracles(true);
        let (mut st, ids) = world(44, &or);
        let s = st.sites.get_mut(site_a()).expect("site");
        s.local_day = crate::time::SiteDay::unit(DAY as u32, s.lon);
        for id in &ids {
            let p = st.people.get_mut(*id).expect("p");
            p.econ.job = None;
            p.core.dies = Instant::MAX;
        }
        let clock = st.sites.get(site_a()).expect("site").clock(st.epoch);
        // From midnight to midnight, after two days to settle in.
        let first = clock.local(st.now).day.0 + 3;
        let day = |n: i64| clock.day_start(we_core::time::LocalDay(first + n));
        crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, day(0)).expect("advance");
        let ev =
            crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, day(8)).expect("advance");
        for me in &ids[..5] {
            // Each sleep with the minute the act before it began: an act under way is finished first.
            let mut sleeps: Vec<(i64, i64, i64)> = Vec::new();
            let mut last = day(0);
            for (_, e) in &ev {
                if let SimEvent::Action {
                    actor,
                    verb,
                    done: true,
                    start,
                    cost,
                    ..
                } = e
                {
                    if *actor != ActorId::Person(*me) {
                        continue;
                    }
                    if verb.as_str() == "sleep" {
                        let of_day = |t: Instant| i64::from(clock.local(t).minute);
                        sleeps.push((of_day(*start), i64::from(cost.minutes), of_day(last)));
                    }
                    last = *start;
                }
            }
            // As long as somebody of his age sleeps, a third of the time a grown one.
            let age = st.people.get(*me).expect("me").core.age_years(st.now);
            let len = i64::from(sleep_len(DAY as u32, age));
            let a_day = sleeps.iter().map(|(_, m, _)| *m).sum::<i64>() as f64 / 8.0;
            assert!(
                (a_day - 2.0 * len as f64).abs() <= 80.0,
                "{me:?}: {a_day} min a local day, {len} a sleep"
            );
            // The last sleep of the day ends when his body wakes in the dark of his place, the other a cycle before.
            let wake = i64::from(crate::lacks::waking(&st, &or, *me, day(0)).wake) * DAY / 1440;
            let windows = [wake - len, wake - len + DAY / 2];
            let near = |m: i64, to: i64| ((m - to + DAY / 2).rem_euclid(DAY) - DAY / 2).abs() <= 60;
            assert!(
                sleeps.iter().all(|(m, _, before)| windows
                    .into_iter()
                    .any(|w| near(*m, w) || near(*before, w))),
                "{me:?}: {sleeps:?}, windows {windows:?}"
            );
        }
    }

    /// The queue asks the talk who can be talked to: everybody alone at home talks to nobody and is refused nothing.
    #[test]
    fn talks_need_company() {
        let or = oracles(true);
        for one_home in [false, true] {
            let (mut st, ids) = world(45, &or);
            for (n, id) in ids[..5].iter().enumerate() {
                let place = we_core::id::PlaceId(if one_home { 90 } else { 90 + n as u64 });
                let now = st.now;
                st.whereabouts
                    .relocate(ActorId::Person(*id), place, None, now);
                let p = st.people.get_mut(*id).expect("p");
                p.econ.job = None;
                p.ext.home = Some(place);
            }
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 2 * 1440)
                .expect("advance");
            let talks: Vec<bool> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Action { verb, done, .. } if verb.as_str() == "talk" => Some(*done),
                    _ => None,
                })
                .collect();
            assert_eq!(!talks.is_empty(), one_home);
            assert!(
                talks.iter().all(|done| *done),
                "nobody he turns to is away or asleep"
            );
        }
    }

    /// The view tells a night slept off from one that was broken off, though both have just ended.
    #[test]
    fn the_view_knows_whether_the_night_was_slept_off() {
        let or = oracles(true);
        let (mut st, ids) = world(41, &or);
        let me = ids[3];
        let bed = st.now;
        let pressure = |st: &WorldState, at: Instant| {
            agent_view(st, &or, &ids, me, at.minute().0)
                .sleep_pressure_min
                .expect("a body")
        };
        let evening = pressure(&st, bed);
        let need = crate::lacks::waking(&st, &or, me, bed).awake_min(1440);
        assert!(evening > rested_min(1440) && evening <= need, "{evening}");
        let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), None);
        assert!(out.done, "{:?}", out.verdict);
        let woken = bed.saturating_add(Span::hours(1));
        assert_eq!(pressure(&st, woken), evening, "he still sleeps");
        assert!(
            pressure(
                &st,
                bed.saturating_add(Span::minutes(i64::from(out.cost.minutes)))
            ) < 60
        );
        crate::daily::catch_up_person(&mut st, &or, me, woken);
        let ctx = st.step_ctx(me, woken);
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .wake(
                we_body::types::Cause::Forced,
                &ctx,
                &or.body,
                &mut Vec::new(),
            );
        let left = pressure(&st, woken);
        assert!(left >= rested_min(1440) && left < evening, "{left}");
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
    use crate::tests::{oracles, site_a, world};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, Location};
    use we_core::id::{ActorId, PlaceId};
    use we_mind::agency::queue::AgencyEvent;
    use we_mind::person::work::Shift;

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
    /// in `to_shift` minutes, and nobody else has a turn for a day.
    fn worker(road: f64, to_shift: u32, stands: PlaceId) -> (WorldState, WorldOracles, PersonId) {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(Road(road)));
        let (mut st, ids) = world(27, &or);
        let me = ids[0];
        // The world begins at midnight here, when who is not tired goes to bed all the same: he works by day.
        let s = st.sites.get_mut(site_a()).expect("site");
        s.lon = 160.0;
        s.local_day = crate::time::SiteDay::unit(1440, s.lon);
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
        job.shift = Shift::new(
            lt.minute + to_shift,
            lt.minute + to_shift + 480,
            lt.day_minutes,
        );
        let stand = [Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: stands,
                pos: None,
            },
        }];
        crate::effects::apply_effects(&mut st, &or, &stand, None, now).expect("move");
        (st, or, me)
    }

    /// Minutes until the next meal of a person: work goes from meal to meal.
    fn to_meal(st: &WorldState, or: &WorldOracles, me: PersonId) -> i64 {
        let lt = st.clock_of(me).local(st.now);
        assert_eq!(lt.day_minutes, 1440);
        let waking = crate::lacks::waking(st, or, me, st.now);
        let left = |m: i32| (i64::from(m) - i64::from(lt.minute)).rem_euclid(1440);
        waking.meals_at().map(left).min().expect("a meal")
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
        Turn {
            verb: verb.to_string(),
            start,
            end,
            busy,
            place: Some(place),
        }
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
                SimEvent::Action {
                    actor,
                    verb,
                    done: true,
                    start,
                    end,
                    ..
                } if *actor == ActorId::Person(me) => Some((
                    verb.as_str().to_string(),
                    start.minute().0 - pm,
                    end.minute().0 - pm,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(acts.len(), 1, "{ev:?}");
        let (verb, start, end) = acts.into_iter().next().expect("one action");
        let busy = st.people.get(me).expect("me").plan.busy_until - pm;
        Turn {
            verb,
            start,
            end,
            busy,
            place: st.whereabouts.bound_for(ActorId::Person(me)),
        }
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
        b.needs.sleep =
            we_body::needs::SleepAnchor::awake(t - AWAKE as f64, we_body::needs::s_norm());
    }

    /// A worker at home whose shift runs already: the work starts at the decision minute plus the
    /// road, and the slot covers both. With a road of 0 the same world starts the work at once, so the
    /// 18 minutes come from the road alone. Without the override both runs start at 0.
    #[test]
    fn wspec06_the_queue_runs_work_at_pm_plus_road() {
        for (road, paid) in [(ROAD, PAID), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            let meal = to_meal(&st, &or, me);
            assert_eq!(
                take_turn(&mut st, &or, me),
                turn("work", paid, meal, meal, WORK),
                "road {road}"
            );
        }
    }

    /// The shift begins in 18 minutes and the road takes 18: the person leaves now and arrives in the
    /// first minute of the shift. Without the override the work is asked for before the shift, is
    /// refused (`place.closed`), and the person does something else.
    #[test]
    fn wspec06_who_leaves_in_time_starts_with_the_shift() {
        let (mut st, or, me) = worker(ROAD, PAID as u32, HOME);
        let today = st.clock_of(me).local(st.now).day;
        let meal = to_meal(&st, &or, me);
        assert_eq!(
            take_turn(&mut st, &or, me),
            turn("work", PAID, meal, meal, WORK)
        );
        let p = st.people.get(me).expect("me");
        let begins = p
            .econ
            .job
            .as_ref()
            .and_then(|j| j.shift)
            .expect("shift")
            .start;
        assert_eq!(
            p.ext.arrived_work,
            Some((today, begins)),
            "the attendance record is the arrival"
        );
    }

    /// The way home is paid like the way to work, and a role done where the person stands starts at
    /// the decision minute although every way takes 18 minutes.
    #[test]
    fn wspec06_only_a_role_done_elsewhere_waits_for_the_road() {
        // at work already
        let (mut st, or, me) = worker(ROAD, 0, WORK);
        let meal = to_meal(&st, &or, me);
        assert!(meal < 480, "it lies in his hours");
        assert_eq!(
            take_turn(&mut st, &or, me),
            turn("work", 0, meal, meal, WORK)
        );
        // His hours end before the meal, and so does his work.
        let (mut st, or, me) = worker(ROAD, 0, WORK);
        let lt = st.clock_of(me).local(st.now);
        let job = st.people.get_mut(me).expect("me").econ.job.as_mut();
        job.expect("job").shift = Shift::new(lt.minute - 400, lt.minute + 50, lt.day_minutes);
        assert_eq!(take_turn(&mut st, &or, me), turn("work", 0, 50, 50, WORK));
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
            // What a day asks of a cook of his age, to the whole minute the planner counts in.
            let age = st.people.get(me).expect("me").core.age_years(st.now);
            let night = we_body::sleep::sleep_need_min(age, 1440.0).round() as i64;
            assert_eq!(
                take_turn(&mut st, &or, me),
                turn("sleep", paid, paid + night, paid + night, HOME)
            );
        }
    }

    /// The queue's own report over the `Daily` world: `Chosen` keeps the decision minute, and its
    /// minutes are the road plus the work.
    #[test]
    fn wspec06_the_chosen_minutes_include_the_road() {
        for (road, paid) in [(ROAD, 18), (0.0, 0)] {
            let (mut st, or, me) = worker(road, 0, HOME);
            let pm = st.now.minute().0;
            // His hours are over soon after he comes: he does the least there is, whatever the road was.
            let lt = st.clock_of(me).local(st.now);
            let job = st.people.get_mut(me).expect("me").econ.job.as_mut();
            job.expect("job").shift = Shift::new(lt.minute - 400, lt.minute + 20, lt.day_minutes);
            let ids = actors(&st, None);
            let mut plans = BTreeMap::from([(me, st.people.get(me).expect("me").plan.clone())]);
            let mut exec = NoExecutor;
            let mut w = Daily::new(&mut st, &or, &mut exec, ids);
            let rep = we_mind::step_people(&mut w, &mut plans, pm, 8, &or.mind);
            let verb = VerbKey::new("work").expect("verb");
            assert_eq!(
                rep.events,
                vec![AgencyEvent::Chosen {
                    pid: me,
                    verb,
                    role: Some(Role::Work),
                    target: None,
                    pm,
                    minutes: paid + 30
                }],
                "road {road}"
            );
            assert_eq!(
                plans[&me].busy_until,
                pm + i64::from(paid) + 30,
                "road {road}"
            );
        }
    }
    fn acts_of(ev: &[SimEvent], me: PersonId) -> Vec<(&str, i64, bool)> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Action {
                    actor,
                    verb,
                    done,
                    start,
                    ..
                } if *actor == ActorId::Person(me) => {
                    Some((verb.as_str(), start.minute().0, *done))
                }
                _ => None,
            })
            .collect()
    }

    fn stand(st: &mut WorldState, who: PersonId, place: PlaceId) {
        let now = st.now;
        st.whereabouts
            .relocate(ActorId::Person(who), place, None, now);
        st.people.get_mut(who).expect("who").ext.home = Some(place);
    }

    fn cut(st: &mut WorldState, who: PersonId, severity: u8, bleed_ml_min: f64) {
        let w = we_body::types::Wound::new(
            we_core::id::WoundId(5),
            we_core::scale::BodyPart::LeftArm,
            we_contracts::scales::WoundKind::Cut,
            severity,
            bleed_ml_min,
            st.now,
        );
        st.people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .add_wound(w, &mut Vec::new());
    }

    fn faint(st: &mut WorldState, who: PersonId) {
        st.people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .vit
            .loc_cause = Some(we_body::types::LocCause::Alcohol);
    }

    /// Whoever sets out is on the way, and nowhere, until he arrives.
    #[test]
    fn he_is_on_the_way_until_he_arrives() {
        use we_space::whereabouts::Spot;
        let (mut st, or, me) = worker(ROAD, PAID as u32, HOME);
        let now = st.now;
        assert_eq!(take_turn(&mut st, &or, me).start, PAID);
        let spot = |m: i64| {
            st.whereabouts.spot_at(
                ActorId::Person(me),
                now.saturating_add(we_core::time::Span::minutes(m)),
            )
        };
        assert_eq!(
            [spot(0), spot(PAID - 1), spot(PAID)],
            [
                Some(Spot::OnTheWay),
                Some(Spot::OnTheWay),
                Some(Spot::At(WORK))
            ]
        );
    }

    /// Who is ill stays at home, and it is no fault of his.
    #[test]
    fn fever_keeps_him_home_and_costs_no_strike() {
        for ill in [true, false] {
            let (mut st, or, me) = worker(0.0, 30, HOME);
            let now = st.now;
            if ill {
                let id = we_body::types::IllnessId::named("common_cold");
                assert_eq!(
                    crate::illness::give(&mut st, &or, me, id, Some(true), now).len(),
                    1
                );
                // He caught it three days ago.
                st.people
                    .get_mut(me)
                    .and_then(|p| p.body.as_mut())
                    .expect("a body")
                    .illnesses[0]
                    .since -= 3.0 * 1440.0;
            }
            let strikes = |st: &WorldState| {
                st.person(me)
                    .expect("me")
                    .econ
                    .job
                    .as_ref()
                    .expect("job")
                    .strikes
            };
            let (before, want) = (strikes(&st), if ill { 1000 } else { 0 });
            assert_eq!(agent_view(&st, &or, &[], me, now.minute().0).body.ill, want);
            let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1440)
                .expect("advance");
            assert_eq!(
                acts_of(&ev, me)
                    .iter()
                    .any(|(v, _, done)| *v == "work" && *done),
                !ill,
                "{ill}"
            );
            let judged: Vec<(bool, bool)> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Attendance {
                        who, sick, fired, ..
                    } if *who == me => Some((*sick, *fired)),
                    _ => None,
                })
                .collect();
            assert!(
                !judged.is_empty() && judged.iter().all(|x| *x == (ill, false)),
                "{judged:?}"
            );
            assert_eq!(strikes(&st), before);
        }
    }

    /// The unconscious wait: nothing is done, and nobody talks to them; the first turn after they came to is theirs.
    #[test]
    fn an_unconscious_npc_does_nothing_until_he_comes_to() {
        let (mut st, or, me) = worker(0.0, 0, HOME);
        let now = st.now;
        let other = st
            .residents(st.person(me).expect("me").core.site)
            .into_iter()
            .find(|o| *o != me)
            .expect("a neighbour");
        stand(&mut st, other, HOME);
        faint(&mut st, me);
        assert!(
            crate::contacts::partners(&st, &or, &[me, other], other, now.minute().0).is_empty()
        );
        let (turns, ev) = run_npcs(&mut st, &or, &mut NoExecutor, now, 8);
        assert_eq!((turns, acts_of(&ev, me)), (1, Vec::new()));
        assert_eq!(
            st.person(me).expect("me").plan.busy_until,
            now.minute().0 + i64::from(or.mind.agency.min_minutes)
        );
        // Without a drop of alcohol in the blood he comes to by himself, and takes a turn the same day.
        let ev =
            crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
        assert!(crate::contacts::conscious(&st, me));
        assert!(!acts_of(&ev, me).is_empty());
    }

    /// Who lies unconscious beside her comes before her shift.
    #[test]
    fn she_stays_with_him_who_fainted() {
        let (mut st, or, me) = worker(0.0, 30, HOME);
        let now = st.now;
        let him = st
            .residents(st.person(me).expect("me").core.site)
            .into_iter()
            .find(|o| *o != me)
            .expect("the other of the household");
        stand(&mut st, him, HOME);
        faint(&mut st, him);
        let view = agent_view(&st, &or, &[], me, now.minute().0);
        assert_eq!(view.beside, BTreeMap::from([(him, HelpNeed::Down)]));
        let (_, ev) = run_npcs(&mut st, &or, &mut crate::ports::LocalExecutor, now, 8);
        let acts: Vec<(&str, bool)> = acts_of(&ev, me)
            .into_iter()
            .map(|(v, _, done)| (v, done))
            .collect();
        assert_eq!(acts, [(action::TEND, true)]);
        assert!(
            st.person(him)
                .expect("him")
                .body
                .as_ref()
                .expect("a body")
                .blood
                .legs_up
        );
        // A child does not nurse, and what lies in another place is not beside anybody.
        st.people.get_mut(me).expect("me").core.born =
            now.saturating_add(we_core::time::Span::std_days(-5 * 365));
        assert!(agent_view(&st, &or, &[], me, now.minute().0)
            .beside
            .is_empty());
        st.people.get_mut(me).expect("me").core.born =
            now.saturating_add(we_core::time::Span::std_days(-30 * 365));
        stand(&mut st, him, WORK);
        assert!(agent_view(&st, &or, &[], me, now.minute().0)
            .beside
            .is_empty());
    }

    /// A grudge refuses a favour, not a life.
    #[test]
    fn who_bleeds_is_helped_by_whom_he_wronged() {
        let (start, or, me) = worker(0.0, 0, HOME);
        let now = start.now.minute().0;
        // No kin: a grudge alone decides.
        let him = start
            .residents(start.person(me).expect("me").core.site)
            .into_iter()
            .find(|o| {
                *o != me
                    && start.person(*o).expect("o").core.occupation.as_deref() == Some("postman")
            })
            .expect("the postman");
        let hurt = |bleed: f64, grudge: i32| {
            let mut st = start.clone();
            stand(&mut st, him, HOME);
            cut(&mut st, him, 2, bleed);
            for _ in 0..6 {
                st.ties.shift_scale(
                    me,
                    him,
                    TieAxis::Grudge,
                    grudge,
                    now,
                    &we_mind::person::ties::NoBases,
                    1440,
                    &or.mind.ties,
                );
            }
            st
        };
        let need = |st: &WorldState| agent_view(st, &or, &[], me, now).beside.get(&him).copied();
        assert_eq!(
            (need(&hurt(30.0, 0)), need(&hurt(0.0, 0))),
            (Some(HelpNeed::Bleeding), Some(HelpNeed::Open))
        );
        let hated = hurt(0.0, 15);
        assert!(regard(&hated, &or, me, him, now).is_some_and(|v| v < or.mind.agency.partner_floor));
        assert_eq!(
            (need(&hated), need(&hurt(30.0, 15))),
            (None, Some(HelpNeed::Bleeding))
        );
        // The first thing he does is to see to him.
        let mut st = hurt(30.0, 15);
        let at = st.now;
        let (_, ev) = run_npcs(&mut st, &or, &mut crate::ports::LocalExecutor, at, 8);
        assert_eq!(
            acts_of(&ev, me).first().map(|(v, ..)| *v),
            Some("bandage"),
            "{ev:?}"
        );
    }

    /// A hurt man walks to the healer; where there is none he binds it himself.
    #[test]
    fn the_hurt_man_goes_to_the_healer() {
        for healer in [true, false] {
            let (mut st, or, me) = worker(ROAD, 0, HOME);
            let now = st.now;
            cut(&mut st, me, 2, 0.0);
            let other = st
                .residents(st.person(me).expect("me").core.site)
                .into_iter()
                .find(|o| *o != me)
                .expect("a neighbour");
            if healer {
                stand(&mut st, other, WORK);
                st.people.get_mut(other).expect("other").core.occupation =
                    Some("healer".to_string());
            }
            assert_eq!(
                care::healer_for(&st, &or, me, me, now).ok().map(|h| h.who),
                healer.then_some(other)
            );
            assert_eq!(
                agent_view(&st, &or, &[], me, now.minute().0).healer,
                healer.then_some(other)
            );
            let (_, ev) = run_npcs(&mut st, &or, &mut crate::ports::LocalExecutor, now, 8);
            let first = acts_of(&ev, me)
                .first()
                .map(|(v, m, _)| (v.to_string(), *m - now.minute().0));
            let want = if healer {
                (action::SEEK_CARE.to_string(), PAID)
            } else {
                ("bandage".to_string(), 0)
            };
            assert_eq!(first, Some(want), "{ev:?}");
            assert_eq!(
                st.whereabouts.bound_for(ActorId::Person(me)),
                Some(if healer { WORK } else { HOME })
            );
        }
    }

    /// Who sets out and then cannot do what he went for has gone: the minutes are over, and he is where his feet had carried
    /// him. That the healer bleeds himself he sees when he is there, and does not go to him again at once.
    #[test]
    fn a_way_gone_for_nothing_is_gone() {
        for (bleeds, healer_bleeds) in [(2000.0, false), (0.0, true)] {
            let (mut st, or, me) = worker(ROAD, 300, HOME);
            let now = st.now;
            let site = st.person(me).expect("me").core.site;
            let others = st.residents(site);
            let healer = others.into_iter().find(|o| *o != me).expect("one more");
            stand(&mut st, healer, WORK);
            st.people.get_mut(healer).expect("healer").core.occupation = Some("healer".to_string());
            cut(&mut st, me, 2, bleeds);
            if healer_bleeds {
                cut(&mut st, healer, 2, 60.0);
            }
            let mut ask = crate::tests::req(me, action::SEEK_CARE);
            ask.target = Some(TargetRef::Actor(ActorId::Person(healer)));
            let pm = now.minute().0;
            let mut exec = crate::ports::LocalExecutor;
            let mut d = Daily::new(&mut st, &or, &mut exec, vec![me, healer]);
            let road = d.road_minutes(me, &ask, pm);
            assert!(road > 0);
            let there = pm + i64::from(road);
            let took = d.run(me, &ask, there);
            let lived = st.person(me).expect("me").body.as_ref().map(|b| b.t_s);
            let is_at = where_at(&st, me, Instant::at_minute(there));
            if healer_bleeds {
                assert_eq!(
                    (took, is_at),
                    (Ok(0), Some(WORK)),
                    "the queue adds the road"
                );
                assert_eq!(st.act.n, 0);
                st.whereabouts
                    .relocate(ActorId::Person(me), HOME, None, Instant::at_minute(there));
                let mind = |h: i64| {
                    let at = Instant::at_minute(there).saturating_add(Span::hours(h));
                    care::healer_for(&st, &or, me, me, at).ok().map(|h| h.who)
                };
                assert_eq!((mind(1), mind(24)), (None, Some(healer)));
            } else {
                assert_eq!(took, Ok(0), "the queue adds the road");
                let senseless = !crate::contacts::conscious(&st, me);
                assert!(senseless && lived > Some(0.0), "{senseless} {lived:?}");
                assert_eq!(is_at, Some(street_of(&st, site)), "he fell on the way");
            }
        }
    }

    /// A healer with a hurt man beside him, who begins to be dressed now, and what he was at for the next hours.
    fn healer_at(verb: &str) -> (WorldState, WorldOracles, [PersonId; 3]) {
        let (mut st, or, me) = worker(0.0, 300, HOME);
        let now = st.now;
        let site = st.person(me).expect("me").core.site;
        let others = st.residents(site).into_iter().filter(|o| *o != me);
        let grown = |o: &PersonId| st.person(*o).expect("o").core.age_years(now) > 20.0;
        let [healer, other] = others.filter(grown).collect::<Vec<_>>()[..2] else {
            panic!("two neighbours")
        };
        for who in [healer, other] {
            stand(&mut st, who, HOME);
        }
        st.people.get_mut(healer).expect("healer").core.occupation = Some("healer".to_string());
        cut(&mut st, me, 2, 0.0);
        let r = crate::tests::req(healer, verb);
        let r = crate::tests::with_args(r, serde_json::json!({ "minutes": 120 }));
        let (out, ..) = go_and_act(
            &mut st,
            &or,
            &mut crate::ports::LocalExecutor,
            healer,
            &r,
            now.minute().0,
            0,
        );
        assert!(out.done, "{verb}: {:?}", out.verdict);
        st.people.get_mut(healer).expect("healer").plan.busy_until = now.minute().0 + 120;
        (st, or, [me, healer, other])
    }

    fn seeks(st: &mut WorldState, or: &WorldOracles, who: PersonId, of: PersonId) -> (bool, i64) {
        let mut ask = crate::tests::req(who, action::SEEK_CARE);
        ask.target = Some(TargetRef::Actor(ActorId::Person(of)));
        let at = st.now.minute().0;
        let exec = &mut crate::ports::LocalExecutor;
        let (out, ..) = go_and_act(st, or, exec, who, &ask, at, 0);
        (out.done, i64::from(out.cost.minutes))
    }

    /// The minutes of a dressing are the healer's too: he leaves off his rest, sees to nobody else, and is free when it holds.
    #[test]
    fn the_healer_is_at_it_as_long_as_the_hurt_man() {
        let (mut st, or, [me, healer, other]) = healer_at("rest");
        let now = st.now;
        cut(&mut st, other, 2, 0.0);
        let (done, minutes) = seeks(&mut st, &or, me, healer);
        assert!(done && minutes > 1, "{minutes}");
        assert!(!seeks(&mut st, &or, other, healer).0, "he has two hands");
        let end = now.saturating_add(we_core::time::Span::minutes(minutes));
        for who in [me, other] {
            st.people.get_mut(who).expect("who").plan.busy_until = end.minute().0;
        }
        let (_, ev) = run_npcs(&mut st, &or, &mut crate::ports::LocalExecutor, end, 64);
        let of_him = acts_of(&ev, healer);
        assert!(
            of_him.iter().all(|(_, m, _)| *m >= end.minute().0),
            "{of_him:?}"
        );
        let rest = ev.iter().find_map(|e| match e {
            SimEvent::LeftOff { who, at, .. } if *who == healer => Some(*at),
            _ => None,
        });
        assert_eq!(rest, Some(now), "{ev:?}");
        let dressed = |e: &SimEvent| matches!(e, SimEvent::Care { by, whom, .. } if (*by, *whom) == (healer, me));
        assert_eq!(ev.iter().filter(|e| dressed(e)).count(), 1, "{ev:?}");
    }

    /// Care is the work of a healer: his shift goes on.
    #[test]
    fn a_healer_at_work_stays_at_work() {
        let (mut st, or, [me, healer, _]) = healer_at("rest");
        let now = st.now;
        let busy = |st: &WorldState| st.person(healer).expect("healer").plan.busy_until;
        st.doings.rename(healer, we_mind::person::verbs::verb::WORK);
        let before = busy(&st);
        assert!(seeks(&mut st, &or, me, healer).0);
        assert_eq!(busy(&st), before);
        assert!(before > now.minute().0);
        assert!(st.fallen.is_empty());
    }

    /// Who is called away from him leaves him undressed, and he whom nobody dresses turns to something else; and the healer
    /// whose patient goes is free.
    #[test]
    fn a_dressing_takes_two_to_its_end() {
        let (start, or, [me, healer, _]) = healer_at("rest");
        let busy = |st: &WorldState, who| st.person(who).expect("who").plan.busy_until;
        for (goes, stays) in [(me, healer), (healer, me)] {
            let mut st = start.clone();
            let (_, minutes) = seeks(&mut st, &or, me, healer);
            assert!(minutes > 1);
            for who in [me, healer] {
                let m = st.now.minute().0 + minutes;
                st.people.get_mut(who).expect("who").plan.busy_until = m;
            }
            let at = st.now.saturating_add(we_core::time::Span::minutes(1));
            st.now = at;
            st.fallen.clear();
            if goes == me {
                st.break_off(me, at);
            } else {
                st.end_contacts(ActorId::Person(healer), at);
            }
            assert_eq!(busy(&st, stays), at.minute().0);
            assert_eq!(st.fallen, [(stays, at)]);
            let over = action::doing::settle(
                &mut st,
                &or,
                at.saturating_add(we_core::time::Span::minutes(90)),
            );
            let cared = |e: &SimEvent| matches!(e, SimEvent::Care { kind, .. } if *kind == we_contracts::scales::AidKind::Bandage);
            assert!(!over.iter().flat_map(|s| &s.events).any(cared));
        }
    }

    /// The legs are laid up at the minute he does it, whenever the body of the senseless was lived last.
    #[test]
    fn raised_legs_count_from_the_minute_they_are_raised() {
        let (mut st, or, me) = worker(0.0, 300, HOME);
        let site = st.person(me).expect("me").core.site;
        let him = (st.residents(site).into_iter())
            .find(|o| *o != me)
            .expect("the other");
        stand(&mut st, him, HOME);
        faint(&mut st, him);
        let at = st.now.saturating_add(we_core::time::Span::minutes(50));
        let mut r = crate::tests::req(me, action::TEND);
        r.target = Some(TargetRef::Actor(ActorId::Person(him)));
        let exec = &mut crate::ports::LocalExecutor;
        let (out, ..) = go_and_act(&mut st, &or, exec, me, &r, at.minute().0, 0);
        assert!(out.done);
        let p = st.person(him).expect("him");
        let from_s = p.body_s(at).expect("a clock");
        let till_s = p.body.as_ref().expect("a body").legs_till_s;
        assert!(
            (till_s - from_s - we_body::care::LEGS_UP_S).abs() < 1.0,
            "{till_s} {from_s}"
        );
    }

    /// Hands that worked are free again when the work is over, and hands taken off a wound are off it, by the clock of the
    /// body: it began with the body and not with the world.
    #[test]
    fn hands_are_busy_as_long_as_the_work() {
        let (mut st, _, me) = worker(0.0, 300, HOME);
        let now = st.now;
        assert!(now.minute().0 > 0, "both clocks begin together");
        let other = (st
            .residents(st.person(me).expect("me").core.site)
            .into_iter())
        .find(|o| *o != me)
        .expect("the other");
        cut(&mut st, me, 2, 30.0);
        let t_s = |st: &WorldState| st.person(me).expect("me").body.as_ref().expect("body").t_s;
        st.acted(ActorId::Person(me), "wash", now, 600.0);
        let b = |st: &WorldState| st.person(me).expect("me").body.clone().expect("body");
        assert_eq!(b(&st).hands_busy_till_s, t_s(&st) + 600.0);
        let mut body = b(&st);
        let held = body.hold_pressure(ActorId::Person(other), [true; 2], None, 900.0);
        assert!(held.is_some());
        st.people.get_mut(me).expect("me").body = Some(body);
        st.marks.pressing.insert(ActorId::Person(other), me);
        let later = now.saturating_add(we_core::time::Span::minutes(2));
        st.hands_off(ActorId::Person(other), later);
        let till: Vec<f64> = b(&st).hands.values().map(|h| h.till_s).collect();
        assert!(
            !till.is_empty() && till.iter().all(|t| *t == t_s(&st) + 120.0),
            "{till:?}"
        );
    }

    /// Nobody plans a shift in a ruin or talks to one who hides from him.
    #[test]
    fn the_view_leaves_out_ruins_and_the_hidden() {
        let (mut st, or, me) = worker(0.0, 0, HOME);
        let pm = st.now.minute().0;
        let other = st
            .residents(st.person(me).expect("me").core.site)
            .into_iter()
            .find(|o| *o != me)
            .expect("a neighbour");
        stand(&mut st, other, HOME);
        let view = |st: &WorldState| agent_view(st, &or, &[me, other], me, pm);
        let v = view(&st);
        assert_eq!(
            (
                v.partners.clone(),
                v.partner_value.keys().copied().collect::<Vec<_>>(),
                v.shift_std.is_some()
            ),
            (vec![other], vec![other], true)
        );
        st.marks.set_hidden(ActorId::Person(other), None, true);
        st.marks.hidden_since.insert(ActorId::Person(other), st.now);
        let v = view(&st);
        assert!(v.partners.is_empty() && v.partner_value.is_empty());
    }
}
