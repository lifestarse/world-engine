//! NPC scheduler (w1 3.14, 8.1, 8.4): every materialised, NPC-driven person of an Active site is
//! scheduled (fixes w1 7.2). The queue discipline and the means-end planner are we-mind's
//! `step_people`; this module is its `DailyWorld` and mirrors `busy_until` on the agenda.
use crate::action::{self, ActExecutor};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::{road_gaps, WalkPace, WorldOracles, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
use crate::sky::{OutsideGround, MUD_GAP, SNOW_GAP};
use crate::state::{ControlKind, Person, WorldState};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use we_body::body::StepCtx;
use we_body::params::BodyParams;
use we_body::signs::{sickness, urges, wound_need, WoundNeed};
use we_checks::ids::WoundId as BodyWoundId;
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::body::BodyEnv;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::larder::{market, Larder};
use we_contracts::scales::{AidKind, HearLevel, Volume};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::scale::{Degree, SkillId};
use we_core::sched::Lod;
use we_core::time::Instant;
use we_core::units::Money;
use we_mind::agency::background::MEALS_PER_DAY;
use we_mind::agency::choose::{BodyNeeds, HelpNeed};
use we_mind::agency::planner::{Stall, GO_TO_PLACE, PRESS};
use we_mind::agency::queue::{default_verbs, DailyWorld, Plan, PlanInputs};
use we_mind::agency::schedule::Role;
use we_mind::person::money::{food_price, grams_for, main_ware, SitePrices};
use we_mind::person::ties::TieAxis;
use we_mind::person::verbs::{in_store, verb};
use we_mind::{AgentView, Econ};
use we_perception::senses::sound;
use we_space::whereabouts::Spot;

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
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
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
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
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
    /// The economy each actor plans with: its own plus the purse and the larder of its household (`household`).
    pooled: BTreeMap<PersonId, Econ>,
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
        let pooled = Self::pool(st, &actors);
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
            pooled,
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
    fn pool(st: &WorldState, ids: &[PersonId]) -> BTreeMap<PersonId, Econ> {
        ids.iter()
            .filter_map(|id| crate::household::pooled_econ(st, *id).map(|e| (*id, e)))
            .collect()
    }
    /// After `pid` acted: its purse and the purse of everybody who shares it changed.
    fn repool(&mut self, pid: PersonId) {
        let head = crate::household::purse_head(self.st, pid).unwrap_or(pid);
        let touched: Vec<PersonId> = self
            .actors
            .iter()
            .copied()
            .filter(|o| {
                *o == pid || *o == head || crate::household::purse_head(self.st, *o) == Some(head)
            })
            .collect();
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
/// \[NEW\] \[unverified\] Age from which a person helps the wounded, years.
const HELP_AGE_Y: f64 = 10.0;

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

/// \[NEW\] The healer of his settlement a hurt person can go to at `at`: awake, at a known place, of a trade that knows
/// surgery. One at his own place first, else the lowest id.
pub fn healer_for(st: &WorldState, pid: PersonId, at: Instant) -> Option<PersonId> {
    healer_among(st, pid, at, |p| p.ext.woke <= at.minute().0)
}

/// \[NEW\] The healer of his settlement nearest to `pid` of those for whom `up` holds.
fn healer_among(
    st: &WorldState,
    pid: PersonId,
    at: Instant,
    up: impl Fn(&Person) -> bool,
) -> Option<PersonId> {
    let place = |p: PersonId| place_at(st, p, at);
    let site = st.people.get(pid)?.core.site;
    let here = place(pid);
    let heals = |id: &PersonId| {
        *id != pid
            && crate::contacts::goes_about(st, *id)
            && crate::contacts::conscious(st, *id)
            && place(*id).is_some()
            && st.people.get(*id).is_some_and(|p| up(p) && is_healer(p))
    };
    st.residents(site)
        .into_iter()
        .filter(heals)
        .min_by_key(|id| (place(*id) != here, *id))
}

/// \[NEW\] Who beside him needs help. A grudge refuses a favour, not a life: whom he cannot stand he still helps when that
/// one bleeds or lies unconscious. Small children do not help.
fn beside(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    pm: i64,
) -> BTreeMap<PersonId, HelpNeed> {
    let Some(p) = st
        .people
        .get(pid)
        .filter(|p| p.core.age_years(Instant::at_minute(pm)) >= HELP_AGE_Y)
    else {
        return BTreeMap::new();
    };
    // Who has only set out for a place, he or the other, is not there yet.
    let at = Instant::at_minute(pm);
    let Some(place) = place_at(st, pid, at) else {
        return BTreeMap::new();
    };
    let need_of = |o: PersonId| {
        // A scene is a place of its own.
        let b = st
            .people
            .get(o)
            .filter(|x| x.core.alive && x.scene_held == p.scene_held)?
            .body
            .as_ref()?;
        let need = match wound_need(b) {
            WoundNeed::Bleeding => HelpNeed::Bleeding,
            // A dressed wound that bleeds on and that nobody presses.
            _ if b.bleeds() && b.hands.is_empty() => HelpNeed::Bleeding,
            _ if b.vit.unconscious() => HelpNeed::Down,
            WoundNeed::Open => HelpNeed::Open,
            WoundNeed::None => return None,
        };
        let favour = need == HelpNeed::Open
            && regard(st, or, pid, o, pm).is_some_and(|v| v < or.mind.agency.partner_floor);
        (!favour).then_some((o, need))
    };
    st.whereabouts
        .who_at(place)
        .into_iter()
        .filter_map(|a| a.person())
        .filter(|o| *o != pid && place_at(st, *o, at) == Some(place))
        .filter_map(need_of)
        .collect()
}

/// \[NEW\] \[unverified\] What a duty to help weighs beside a tie: the whole of its scale.
const DUTY: f64 = 100.0;

/// \[NEW\] Where a person is at `at`; None on the way.
fn place_at(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    match st.whereabouts.spot_at(ActorId::Person(pid), at)? {
        Spot::At(place) => Some(place),
        _ => None,
    }
}

/// \[NEW\] His trade knows surgery.
fn is_healer(p: &Person) -> bool {
    p.core.occupation.as_deref().is_some_and(|o| {
        we_mind::mind::occupations::occupation_skills(Some(o)).contains(&SkillId::SURGERY)
    })
}

/// \[NEW\] Does `h` leave what he does for `of`, who bleeds? What that one is worth to him (kin start from their kin
/// base) and the duty of a healer or a guard, against his own fear. Who bleeds himself sees to himself.
fn heeds(st: &WorldState, or: &WorldOracles, h: PersonId, of: PersonId, pm: i64) -> bool {
    crate::contacts::awake_at(st, h, Instant::at_minute(pm)) && would_heed(st, or, h, of, pm)
}

/// \[NEW\] `heeds` of one who is conscious, were he awake.
fn would_heed(st: &WorldState, or: &WorldOracles, h: PersonId, of: PersonId, pm: i64) -> bool {
    let at = Instant::at_minute(pm);
    let Some(p) = st.people.get(h).filter(|p| {
        h != of
            && p.core.age_years(at) >= HELP_AGE_Y
            && p.body.as_ref().is_some_and(|b| !b.bleeds())
            && crate::contacts::conscious(st, h)
    }) else {
        return false;
    };
    let duty = if is_healer(p) || p.core.occupation.as_deref() == Some(crate::law::GUARD_KEY) {
        DUTY
    } else {
        0.0
    };
    let worth = f64::from(regard(st, or, h, of, pm).unwrap_or(0));
    worth + duty - p.mind.fear.at(pm, &or.mind.morale) >= f64::from(or.mind.agency.partner_floor)
}

/// \[NEW\] The level at which a cry of `from`, who stands at `here`, reaches somebody at `there` as a voice, dB. As loud as
/// his breath and his wounds let him, along the way between the two places and through its doors. None = no voice
/// reaches him; a road nobody knows carries nothing.
fn cry_db(
    st: &WorldState,
    or: &WorldOracles,
    from: PersonId,
    here: PlaceId,
    there: PlaceId,
    at: Instant,
) -> Option<f64> {
    let p = st.people.get(from)?;
    let b = p.body.as_ref()?;
    let voice = b.speech_budget(10.0, Volume::Shout, &st.step_ctx(from, at), &or.body);
    let volume = voice.max_volume?;
    if here == there {
        return Some(sound::voice_db(volume));
    }
    let g = or.place_graph(p.core.site)?;
    let way = we_space::route::route(g, here, there, &we_space::graph::PathOpts::default());
    let metres = way.metres_hi.or(way.metres).filter(|_| way.ok)?;
    let losses: f64 = way
        .links
        .iter()
        .filter_map(|i| g.links.get(*i))
        .map(|l| {
            let door = l.door_id.and_then(|d| g.door(d).ok());
            we_space::doors::sound_loss_db(l, door, false, None).0
        })
        .sum();
    let db = sound::level_at(
        sound::voice_db(volume),
        metres.max(1.0),
        losses,
        sound::AIR_ABSORPTION_DB_M,
    );
    (sound::hear_level(db, sound::AMBIENT_DEFAULT_DB, 0.0, true) >= HearLevel::Voice).then_some(db)
}

/// \[NEW\] Does a cry that reaches the sleeper `pid` at `db` wake him at `at`? By the wake roll of his body
/// (`Body::hear_sound`), as words said beside him do. Who wakes is up from that minute.
fn woken_by_cry(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    db: f64,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    out.extend(crate::daily::catch_up_person(st, or, pid, at));
    let ctx = st.step_ctx(pid, at);
    let Some(p) = st.people.get_mut(pid).filter(|p| p.core.alive) else {
        return false;
    };
    let woke = p.body.as_mut().is_some_and(|b| {
        let quiet = Some(sound::AMBIENT_DEFAULT_DB);
        // The event of the body is his own waking: nobody is told of it here.
        b.hear_sound(db, true, quiet, &ctx, &or.body, &mut Vec::new())
    });
    if woke {
        p.ext.woke = p.ext.woke.min(at.minute().0);
    }
    woke
}

/// \[NEW\] He who bleeds cries for help at `at`: those of `actors` who hear him, or see him at his place, and heed it
/// know from now on who needs them and where (`MindState::alarm`). Who knows it already is not called again to the same
/// place. In id order. `voice`: he does cry out; else he is only seen. `wake`: his cry may wake sleepers, and the rows
/// of that go there.
fn cry(
    st: &mut WorldState,
    or: &WorldOracles,
    actors: &[PersonId],
    who: PersonId,
    at: Instant,
    voice: bool,
    mut wake: Option<&mut Vec<SimEvent>>,
) -> Vec<PersonId> {
    let (Some(here), Some(site)) = (
        place_at(st, who, at),
        st.people.get(who).map(|p| p.core.site),
    ) else {
        return Vec::new();
    };
    let aloud = voice && crate::contacts::awake_at(st, who, at);
    let wakes = wake.is_some();
    let hiding = |o: PersonId| st.hidden_from(ActorId::Person(who), ActorId::Person(o));
    // Who comes, whether he is at the same place, and for a sleeper how loud the cry is to him.
    let near: Vec<(PersonId, bool, Option<f64>)> = actors
        .iter()
        .copied()
        .filter(|o| *o != who)
        .filter_map(|o| {
            let p = st.people.get(o).filter(|p| p.core.site == site)?;
            let there = place_at(st, o, at)?;
            let alarm = p.mind.alarm;
            let same = there == here;
            let knows = alarm.who == Some(who) && (same || alarm.place == Some(here));
            // Who already sees to another that bleeds, or is on his way to him, stays with that one.
            let engaged = alarm.who.is_some_and(|w| {
                w != who
                    && st
                        .people
                        .get(w)
                        .and_then(|p| p.body.as_ref())
                        .is_some_and(|b| b.bleeds())
                    && (alarm.place.is_some() || place_at(st, w, at) == Some(there))
            });
            if knows || engaged || !would_heed(st, or, o, who, at.minute().0) {
                return None;
            }
            let heard = || {
                aloud
                    .then(|| cry_db(st, or, who, here, there, at))
                    .flatten()
            };
            if crate::contacts::awake_at(st, o, at) {
                ((same && !hiding(o)) || heard().is_some()).then_some((o, same, None))
            } else {
                heard().filter(|_| wakes).map(|db| (o, same, Some(db)))
            }
        })
        .collect();
    let mut come: Vec<(PersonId, bool)> = Vec::new();
    for (o, same, asleep) in near {
        let up = match (asleep, wake.as_deref_mut()) {
            (None, _) => true,
            (Some(db), Some(out)) => woken_by_cry(st, or, o, db, at, out),
            (Some(_), None) => false,
        };
        if up {
            come.push((o, same));
        }
    }
    for (o, same) in &come {
        if let Some(p) = st.people.get_mut(*o) {
            p.mind.alarm.who = Some(who);
            p.mind.alarm.place = (!same).then_some(here);
            p.mind.alarm.since = at.minute().0;
        }
    }
    come.into_iter().map(|(o, _)| o).collect()
}

/// \[NEW\] `cry` of a person driven from outside, who cries out when he chooses to: whoever hears it and heeds it breaks
/// off what he does. Who comes, in id order. Sleepers are left asleep: `cry_for_help_rows` wakes them.
pub fn cry_for_help(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> Vec<PersonId> {
    let ids = actors(st, None);
    let come = cry(st, or, &ids, who, at, true, None);
    break_off_for(st, &come, at);
    come
}

/// \[NEW\] `cry_for_help` that wakes the sleepers it is loud enough for, with the rows of the bodies it brought to `at`.
pub fn cry_for_help_rows(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> (Vec<PersonId>, Vec<SimEvent>) {
    let ids = actors(st, None);
    let mut rows = Vec::new();
    let come = cry(st, or, &ids, who, at, true, Some(&mut rows));
    break_off_for(st, &come, at);
    (come, rows)
}

/// \[NEW\] Those who heeded a cry are free from `at` on.
fn break_off_for(st: &mut WorldState, come: &[PersonId], at: Instant) {
    for o in come {
        if let Some(p) = st.people.get_mut(*o) {
            let old = p.plan.busy_until;
            p.plan.busy_until = old.min(at.minute().0);
            st.schedule_wake(*o, Some(old));
        }
    }
}

/// \[NEW\] The food of a larder or a stall that is not rotten: grams of each kind, and the energy of it all.
fn sound(larder: &Larder) -> (BTreeMap<SpecKey, u32>, f64) {
    let mut kg: BTreeMap<SpecKey, f64> = BTreeMap::new();
    let mut kcal = 0.0;
    for lot in &larder.0 {
        if lot.lump.rot() < market().throw_at {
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

/// \[NEW\] Energy of the meals of a day for so many people, kcal.
fn day_kcal(people: usize) -> f64 {
    people as f64 * f64::from(MEALS_PER_DAY) * market().meal_kcal
}

/// \[NEW\] How many eat out of the larder that feeds `pid`.
fn mouths(st: &WorldState, pid: PersonId) -> usize {
    let head = crate::household::purse_head(st, pid).unwrap_or(pid);
    let site = st.people.get(pid).map(|p| p.core.site);
    st.people
        .iter()
        .filter(|(id, p)| {
            p.core.alive
                && Some(p.core.site) == site
                && (*id == head || crate::household::purse_head(st, *id) == Some(head))
        })
        .count()
        .max(1)
}

/// \[NEW\] What `pid` finds on the stall of his settlement. While it holds less than a day's food for all, nobody takes
/// more than the part of his household, as off screen (`larder::shop_for`).
fn stall_for(st: &WorldState, pid: PersonId) -> Option<Stall> {
    let site = st.people.get(pid)?.core.site;
    let (grams, kcal) = sound(&st.sites.get(site)?.market.larder);
    let all = st.residents(site).len().max(1);
    let share_kcal = (kcal < day_kcal(all)).then(|| kcal * mouths(st, pid) as f64 / all as f64);
    Some(Stall {
        grams,
        kcal,
        share_kcal,
    })
}

/// \[NEW\] Who is hungry, has nothing to eat and cannot buy a meal asks those of his settlement who have more than they
/// need (`larder::helpers`), as off screen: the first who can gives him the food of a day out of his larder, else the
/// money for it. Who gave, and the rows of it. None = he does not ask, or nobody gives.
fn ask_for_food(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<(PersonId, Vec<SimEvent>)> {
    let p = st.people.get(pid)?;
    let site = p.core.site;
    if body_needs(p, &st.step_ctx(pid, at), &or.body).hunger == 0 {
        return None;
    }
    let econ = crate::household::pooled_econ(st, pid)?;
    let meal = market().meal_kcal;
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
    let day = day_kcal(1);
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
        let keeps = day_kcal(mouths(st, helper)) * market().shop_days;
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
            return Some((helper, ev));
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
    let cal = crate::time::week_calendar(st.seed);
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
        workday: job.is_some_and(|j| cal.is_workday(lt.day, j.workdays)),
        shift_std: job
            .and_then(|j| j.shift.as_ref())
            .map(|s| s.to_std(lt.day_minutes)),
        awake_min: p.and_then(|p| since(p.ext.woke)),
        food_min: p.and_then(|p| since(p.ext.last_meal)),
        drink_min: p.and_then(|p| since(p.ext.last_drink)),
        mood_p: p
            .map(|p| {
                p.mind
                    .mood_at(we_mind::mind::mood::temper(st.seed, pid), pm, &cfg.mood)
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
        traits: Some(we_mind::mind::traits::traits_of(st.seed, pid)),
        stress: p.map(|p| p.mind.stress_at(pm, &cfg.mood)).unwrap_or(0),
        sleep_pressure_min: p.and_then(|p| sleep_pressure(p, at)),
        wash_min: p.and_then(|p| since(p.ext.last_wash)),
        talk_min: p.and_then(|p| since(p.ext.last_talk)),
        rent_overdue_min: rent_overdue,
        // The stored anchor decays with FEAR_HALF_MIN (s07 8.5).
        fear: p.map(|p| p.mind.fear.at(pm, &cfg.morale)).unwrap_or(0.0),
        body,
        exhausted: p
            .and_then(|p| p.body.as_ref())
            .map_or(0, |b| b.exhausted_level(&st.step_ctx(pid, at), &or.body)),
        beside: beside(st, or, pid, pm),
        // Who bleeds goes only to one he reaches before he faints, his hands on the wounds.
        healer: if body.wound == WoundNeed::None {
            None
        } else {
            healer_for(st, pid, at).filter(|h| {
                !body.bleeds || {
                    let place = |p: PersonId| st.whereabouts.place_of(ActorId::Person(p));
                    let road = match (place(pid), place(*h)) {
                        (Some(from), Some(to)) => road_between(st, or, pid, from, to, at),
                        _ => 0,
                    };
                    p.and_then(|p| p.body.as_ref())
                        .is_some_and(|b| b.keeps_conscious_for(f64::from(road) * 60.0))
                }
            })
        },
        // Of the live turn only (`Daily::view`).
        called: None,
        fetch: None,
    }
}

impl DailyWorld for Daily<'_> {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        let partners = crate::contacts::partners(self.st, &self.actors, pid, pm);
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
                        && beside(self.st, self.or, pid, pm)
                            .values()
                            .any(|n| *n == HelpNeed::Bleeding))
            })
    }
    fn roused(&mut self) -> Vec<(PersonId, i64)> {
        std::mem::take(&mut self.pulled)
    }
    fn road_minutes(&self, pid: PersonId, req: &ActionRequest, pm: i64) -> u32 {
        // Hands are laid on a wound where he stands.
        if req.verb.as_str() == PRESS {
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
            if crate::ports::has_bandage_in_reach(self.st, ActorId::Person(pid)) {
                m.insert(we_mind::person::verbs::vkey("bandage"), Role::Care);
            }
            m.insert(we_mind::person::verbs::vkey(PRESS), Role::Care);
            m.insert(we_mind::person::verbs::vkey(action::TEND), Role::Help);
            if agency.planner {
                m.insert(we_mind::person::verbs::vkey(action::SEEK_CARE), Role::Care);
            }
        }
        m
    }
    fn econ(&self, pid: PersonId) -> Option<&Econ> {
        self.pooled
            .get(&pid)
            .or_else(|| self.st.people.get(pid).map(|p| &p.econ))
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
        PlanInputs {
            prices,
            cal: crate::time::week_calendar(self.st.seed),
            day: lt.day,
            minute: lt.minute,
            day_minutes: lt.day_minutes,
            to_wake: None,
            to_shift_end: None,
            // Who has a meal at home does not ask what the stall has.
            stall: self
                .econ(pid)
                .filter(|e| {
                    in_store(&e.larder, false, false) + in_store(&e.larder, true, false)
                        < market().meal_kcal
                })
                .and_then(|_| stall_for(self.st, pid)),
        }
    }
    /// A body is stepped once a day: who is hurt, ill, cold or down decides by the body he has at his own minute, so the
    /// answer does not depend on how an advance is cut. Who lies unconscious waits, and is asked again; who is still on
    /// his way decides when he has arrived. A small child decides nothing: it only cries when it bleeds.
    fn hold(&mut self, pid: PersonId, pm: i64) -> Option<u32> {
        let at = Instant::at_minute(pm);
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
        let tended = crate::life::tended(or, &p.core, at);
        if p.body.as_ref().is_some_and(|b| !b.vit.conscious()) {
            return Some(if p.body.as_ref().is_some_and(|b| b.bleeds()) {
                agency.press_minutes
            } else {
                agency.min_minutes
            });
        }
        let me = ActorId::Person(pid);
        if self.st.whereabouts.spot_at(me, at) == Some(Spot::OnTheWay) {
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
        }
        if agency.body_needs {
            self.heed_alarm(pid, at);
        }
        if tended {
            return Some(agency.press_minutes.max(1));
        }
        if let Some((helper, ev)) = ask_for_food(self.st, self.or, pid, at) {
            self.events.extend(ev);
            self.repool(pid);
            self.repool(helper);
        }
        None
    }
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let undecided = self.ground_gaps.take();
        let road = self.road.take();
        let v = req.verb.as_str();
        if v == PRESS {
            return self.press(pid, req, at);
        }
        let goal = match req.target {
            Some(TargetRef::Place(place)) if v == GO_TO_PLACE => Some(place),
            _ => None,
        };
        // Whom he fetches the healer for; the walk to who cried is no such errand.
        let errand = goal.and_then(|goal| {
            let pm = at - i64::from(road);
            let near = beside(self.st, self.or, pid, pm);
            self.healer_to_fetch(pid, &near, pm)
                .filter(|(_, _, place)| *place == goal)
        });
        let (out, ev) = go_and_act(self.st, self.or, self.exec, pid, req, at, road);
        // Who is refused at the end of his road has lived the way there: then there are events.
        let changed = out.n > 0 || !ev.is_empty();
        self.events.extend(ev);
        if changed {
            self.repool(pid);
            // It may have moved or hurt somebody.
            self.lead.set(None);
            // He walked a road whose ground was undecided at the minute he set out.
            for (code, about) in undecided {
                self.events.extend(self.st.gap(code, about));
                self.told.insert((code, about));
            }
        }
        // A talk, a meal or an act of care that began but was not done: the same turn goes on to the next choice.
        let failed = !out.done
            && matches!(
                req.verb.as_str(),
                "talk"
                    | "bandage"
                    | action::TEND
                    | action::SEEK_CARE
                    | verb::EAT
                    | verb::COOK
                    | verb::BUY
            );
        if goal.is_some() && (out.n == 0 || !out.done) {
            // He cannot get there: he does not try for ever.
            if let Some(p) = self.st.people.get_mut(pid) {
                p.mind.alarm.place = None;
            }
        }
        if out.n > 0 && !failed && (goal.is_none() || out.done) {
            if let Some((healer, patient, _)) = errand {
                self.tell_healer(healer, patient, at + i64::from(out.cost.minutes));
            }
            Ok(out.cost.minutes)
        } else {
            Err(out
                .code()
                .map(|c| c.as_str().to_string())
                .unwrap_or_else(|| "refused".to_string()))
        }
    }
}

/// \[NEW\] `action::run` for `pid`, who walks `road` minutes and arrives at minute `at`: the one way of the queue and of who
/// is driven from outside. On the way to care, away from danger or to a named place he keeps his hands on his
/// wounds, and before an act of care both bodies live up to its minute.
fn go_and_act(
    st: &mut WorldState,
    or: &WorldOracles,
    exec: &mut dyn ActExecutor,
    pid: PersonId,
    req: &ActionRequest,
    at: i64,
    road: u32,
) -> (we_contracts::actions::Outcome, Vec<SimEvent>) {
    let v = req.verb.as_str();
    let goes = v == GO_TO_PLACE && matches!(req.target, Some(TargetRef::Place(_)));
    if v == action::SEEK_CARE || v == action::FLEE || goes {
        let minutes = road.saturating_add(or.mind.agency.press_minutes);
        if let Some(b) = st
            .people
            .get_mut(pid)
            .and_then(|p| p.body.as_mut())
            .filter(|b| b.bleeds())
        {
            b.hold_pressure(b.hands_work(), true, f64::from(minutes) * 60.0);
        }
    }
    let mut events = Vec::new();
    // A dressing works from now on, not for the time his body has not lived yet.
    if [action::BANDAGE, action::SEEK_CARE].contains(&v) {
        let patient = person_of(req).unwrap_or(pid);
        for who in [pid, patient] {
            events.extend(crate::daily::catch_up_person(
                st,
                or,
                who,
                Instant::at_minute(at),
            ));
        }
    }
    let (out, ev) = action::run_after_road(st, or, exec, req, Some(Instant::at_minute(at)), road);
    events.extend(ev);
    (out, events)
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
        let (out, ev) = action::run(st, or, exec, req, Some(now));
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
    let (out, ev) = go_and_act(st, or, exec, pid, req, at, road);
    events.extend(ev);
    (out, events, road)
}

/// \[NEW\] The wounds of a body that bleed and that nobody has dressed.
pub(crate) fn bare_wounds(b: &we_body::body::Body) -> impl Iterator<Item = &we_body::types::Wound> {
    b.wounds.iter().filter(|w| {
        w.treated == we_contracts::scales::Treatment::None && we_body::bleeding::bleeding_active(w)
    })
}

/// \[NEW\] Who beside `pid` sees to his wounds at `at` on a day nobody acts out. A cry wakes a sleeper, so only their
/// consciousness counts.
pub(crate) fn helper_beside(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<PersonId> {
    let site = st.people.get(pid)?.core.site;
    st.residents(site)
        .into_iter()
        .filter(|h| crate::contacts::together(st, *h, pid, at))
        .filter(|h| st.people.get(*h).is_some_and(|x| x.scene_held.is_none()))
        .find(|h| would_heed(st, or, *h, pid, at.minute().0))
}

/// \[NEW\] The healer who sees to the bare wounds of `pid`, whose body stands at `from`, on a day nobody acts out, and when:
/// as on screen, who is conscious and can walk goes to him; else one beside him fetches the healer, who has to
/// heed him. Counted from the wound, so a day lived in pieces has the same care. Who lies senseless and alone
/// is found by nobody.
pub(crate) fn healer_off_screen(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    from: Instant,
    helped: bool,
) -> Option<(PersonId, Instant)> {
    let b = st.people.get(pid)?.body.as_ref()?;
    let hurt = bare_wounds(b).map(|w| w.since).min()?;
    // Who comes for care at night wakes him, and what a day that nobody acted out says of his sleep is already the
    // night after it.
    let h = healer_among(st, pid, from, |_| true)?;
    // Who is on his way somewhere goes on from there, as in `action::destination`.
    let place = |p: PersonId| st.whereabouts.place_of(ActorId::Person(p));
    let (his, mine) = (place(h)?, place(pid)?);
    let road = if his == mine {
        0
    } else if b.vit.conscious() && !action::cannot_walk(st, or, pid, his, from) {
        road_between(st, or, pid, mine, his, from)
    } else if helped
        && would_heed(st, or, h, pid, from.minute().0)
        && !action::cannot_walk(st, or, h, mine, from)
    {
        // The messenger's way there and the healer's way back.
        road_between(st, or, h, his, mine, from).saturating_mul(2)
    } else {
        return None;
    };
    let comes = hurt.saturating_add(we_core::time::Span::minutes(i64::from(road)));
    Some((h, comes.max(from)))
}

/// The person a request is about.
fn person_of(req: &ActionRequest) -> Option<PersonId> {
    req.target.as_ref()?.actor()?.person()
}

impl Daily<'_> {
    /// \[NEW\] What he knows now of his own bleeding and of who called him; who bleeds cries for help.
    fn heed_alarm(&mut self, pid: PersonId, at: Instant) {
        let here = place_at(self.st, pid, at);
        let Some(p) = self.st.people.get(pid) else {
            return;
        };
        let bleeds = p.body.as_ref().is_some_and(|b| b.bleeds());
        let mut alarm = p.mind.alarm;
        alarm.own = bleeds;
        if alarm.place.is_some() && alarm.place == here {
            alarm.place = None;
        }
        let over = |who: PersonId| {
            !self
                .st
                .people
                .get(who)
                .and_then(|p| p.body.as_ref())
                .is_some_and(|b| b.bleeds())
        };
        // Who is still on his way does not know that it is over.
        if alarm.place.is_none() && alarm.who.is_some_and(over) {
            alarm.who = None;
        }
        if alarm != p.mind.alarm {
            if let Some(p) = self.st.people.get_mut(pid) {
                p.mind.alarm = alarm;
            }
        }
        if bleeds {
            let rows = Some(&mut self.events);
            let come = cry(self.st, self.or, &self.actors, pid, at, true, rows);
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
        if is_healer(self.st.people.get(pid)?) {
            return None;
        }
        let place = place_at(self.st, pid, at)?;
        let b = self.st.people.get(patient)?.body.as_ref()?;
        if !b.vit.conscious() && b.hands.is_empty() {
            return None;
        }
        let healer = healer_for(self.st, patient, at)?;
        let there = place_at(self.st, healer, at).filter(|p| *p != place)?;
        let knows = self.st.people.get(healer)?.mind.alarm.who == Some(patient);
        (!knows && heeds(self.st, self.or, healer, patient, pm)).then_some((healer, patient, there))
    }
    /// \[NEW\] The messenger stands before the healer at personal minute `pm` and tells him who bleeds and where.
    fn tell_healer(&mut self, healer: PersonId, patient: PersonId, pm: i64) {
        let at = Instant::at_minute(pm);
        let Some(place) = place_at(self.st, patient, at) else {
            return;
        };
        if !heeds(self.st, self.or, healer, patient, pm) {
            return;
        }
        if let Some(p) = self.st.people.get_mut(healer) {
            p.mind.alarm.who = Some(patient);
            p.mind.alarm.place = Some(place);
            p.mind.alarm.since = pm;
            self.pulled.push((healer, pm));
        }
    }
    /// \[NEW\] Hands on the worst wounds of the one the request is about, or on his own, for `press_minutes`. While others'
    /// hands hold every wound there is nothing for a helper to press, and the hurt man himself lies still.
    fn press(&mut self, pid: PersonId, req: &ActionRequest, pm: i64) -> Result<u32, String> {
        let at = Instant::at_minute(pm);
        let who = person_of(req).unwrap_or(pid);
        if who != pid && !crate::contacts::together(self.st, who, pid, at) {
            return Err("aid.no_reach".to_string());
        }
        for p in [pid, who] {
            let ev = crate::daily::catch_up_person(self.st, self.or, p, at);
            self.events.extend(ev);
        }
        let hands = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.body.as_ref())
            .filter(|b| b.vit.conscious())
            .map_or([false; 2], |b| b.hands_work());
        let minutes = self.or.mind.agency.press_minutes;
        let stay = self
            .st
            .people
            .get(who)
            .and_then(|p| p.body.as_ref())
            .and_then(|b| b.hands_stay_s(hands, who == pid));
        match stay {
            Some(s) if who == pid => return Ok(((s / 60.0).ceil() as u32).max(1)),
            Some(_) => return Err("aid.wound_held".to_string()),
            None => {}
        }
        let pressed: Option<BodyWoundId> = self
            .st
            .people
            .get_mut(who)
            .and_then(|p| p.body.as_mut())
            .and_then(|b| {
                b.hold_pressure(hands, who == pid, f64::from(minutes) * 60.0)
                    .then(|| b.press.keys().next().copied())
                    .flatten()
            });
        let Some(wound) = pressed else {
            return Err("aid.no_wound".to_string());
        };
        self.lead.set(None);
        self.events.push(SimEvent::Applied {
            owner: "body".to_string(),
            effect: Box::new(Effect::Aid {
                who: ActorId::Person(who),
                wound: we_contracts::keys::WoundId(wound.0),
                kind: AidKind::Press,
                degree: Degree::Success,
            }),
        });
        Ok(minutes)
    }
}

/// \[NEW\] Whom a wound breaks into at `now`, before the turns: who began to bleed since he last decided, and those who
/// see somebody bleed who cannot cry for himself or is driven from outside.
fn break_in(
    st: &mut WorldState,
    or: &WorldOracles,
    ids: &[PersonId],
    now: Instant,
) -> BTreeSet<PersonId> {
    let bleeding: Vec<(PersonId, bool)> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.scene_held.is_none() && !p.on_road())
        .filter_map(|(id, p)| {
            let b = p.body.as_ref().filter(|b| b.bleeds())?;
            Some((
                id,
                !b.vit.conscious() || matches!(p.control, ControlKind::External(_)),
            ))
        })
        .collect();
    let mut out = BTreeSet::new();
    for (who, seen_only) in bleeding {
        if ids.binary_search(&who).is_ok()
            && crate::contacts::awake_at(st, who, now)
            && st.people.get(who).is_some_and(|p| !p.mind.alarm.own)
        {
            out.insert(who);
        }
        if seen_only {
            let here = place_at(st, who, now);
            let by: Vec<PersonId> = ids
                .iter()
                .copied()
                .filter(|o| here.is_some() && place_at(st, *o, now) == here)
                .collect();
            out.extend(cry(st, or, &by, who, now, false, None));
        }
    }
    out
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
    let down = |st: &WorldState, id: PersonId| {
        st.people
            .get(id)
            .and_then(|p| p.body.as_ref())
            .is_some_and(|b| !b.vit.conscious())
    };
    let (children, ids): (Vec<PersonId>, Vec<PersonId>) =
        actors(st, None).into_iter().partition(|id| child(st, *id));
    let mut plans: BTreeMap<PersonId, Plan> = ids
        .iter()
        .filter_map(|id| st.people.get(*id).map(|p| (*id, p.plan.clone())))
        .collect();
    let before: BTreeMap<PersonId, i64> = plans.iter().map(|(id, p)| (*id, p.busy_until)).collect();
    if or.mind.agency.body_needs {
        let now = st.now;
        for id in break_in(st, or, &ids, now) {
            if let Some(plan) = plans.get_mut(&id) {
                plan.busy_until = plan.busy_until.min(now.minute().0);
            }
        }
    }
    // Who lies unconscious lives these minutes in his turns, beside those who help him.
    let start = st.now.minute().0;
    for (id, plan) in &mut plans {
        if down(st, *id) {
            plan.busy_until = plan.busy_until.min(start);
        }
    }
    let press = i64::from(or.mind.agency.press_minutes.max(1));
    let mut hurt: BTreeSet<PersonId> = children
        .into_iter()
        .filter(|id| {
            down(st, *id)
                || st
                    .people
                    .get(*id)
                    .and_then(|p| p.body.as_ref())
                    .is_some_and(|b| b.bleeds())
        })
        .collect();
    for id in &hurt {
        let Some(p) = st.people.get(*id) else {
            continue;
        };
        // One that has cried already is asked at the same minutes however the advance is cut.
        let first = if p.mind.alarm.own {
            start + (-start).rem_euclid(press)
        } else {
            start
        };
        let mut plan = p.plan.clone();
        plan.busy_until = first;
        plans.insert(*id, plan);
    }
    let (turns, events) = {
        let mut w = Daily::new(st, or, exec, ids);
        let rep = we_mind::step_people(&mut w, &mut plans, clock.minute().0, limit, &or.mind);
        (rep.turns, w.events)
    };
    for (id, plan) in plans {
        if hurt.contains(&id) {
            continue;
        }
        let old = before.get(&id).copied();
        let Some(p) = st.people.get_mut(id) else {
            continue;
        };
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
    // Who lies unconscious is brought to the clock after the turns: he may have come to, or died of it.
    let mut events = events;
    for id in actors(st, None) {
        if down(st, id) {
            events.extend(crate::daily::catch_up_person(st, or, id, clock));
            hurt.insert(id);
        }
    }
    for id in hurt {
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
        let cal = crate::time::week_calendar(st.seed);
        let job = st
            .people
            .get(pid)
            .and_then(|p| p.econ.job.as_ref())
            .expect("job");
        let works = |m: i64| {
            let lt = st.clock_of(pid).local(Instant::at_minute(m));
            we_mind::person::work::on_shift(job, &cal, lt.day, lt.minute, lt.day_minutes)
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
                d.road_minutes(me, &req(me, "work"), pm),
                0,
                "he is at work now"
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
            assert!(d.road_minutes(me, &req(me, "sleep"), pm) > 0);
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
    use we_mind::agency::choose::{RESTED_MIN, WAKING_DAY};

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
                assert!(
                    (6.5..=9.5).contains(&hours),
                    "seed {seed} {me:?}: {hours} h a day"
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
            let a_day = sleeps.iter().map(|(_, m, _)| *m).sum::<i64>() as f64 / 8.0;
            assert!(
                (720.0..=880.0).contains(&a_day),
                "{me:?}: {a_day} min a local day"
            );
            let near = |m: i64, to: i64| ((m - to + DAY / 2).rem_euclid(DAY) - DAY / 2).abs() <= 60;
            assert!(
                sleeps.iter().all(|(m, _, before)| [250, 1450]
                    .into_iter()
                    .any(|w| near(*m, w) || near(*before, w))),
                "{me:?}: {sleeps:?}"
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
        assert!(evening > RESTED_MIN && evening <= WAKING_DAY, "{evening}");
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
        job.shift = Shift::new(
            lt.minute + to_shift,
            lt.minute + to_shift + 480,
            lt.day_minutes,
        );
        job.workdays = WeekMask(0x7f);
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
            place: st.whereabouts.place_of(ActorId::Person(me)),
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
            assert_eq!(
                take_turn(&mut st, &or, me),
                turn("work", paid, paid + 240, paid + 240, WORK),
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
        assert_eq!(
            take_turn(&mut st, &or, me),
            turn("work", PAID, PAID + 240, PAID + 240, WORK)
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
            assert_eq!(
                take_turn(&mut st, &or, me),
                turn("sleep", paid, paid + 480, paid + 480, HOME)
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
                    minutes: paid + 240
                }],
                "road {road}"
            );
            assert_eq!(
                plans[&me].busy_until,
                pm + i64::from(paid) + 240,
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
        assert!(crate::contacts::partners(&st, &[me, other], other, now.minute().0).is_empty());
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
            assert_eq!(healer_for(&st, me, now), healer.then_some(other));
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
                st.whereabouts.place_of(ActorId::Person(me)),
                Some(if healer { WORK } else { HOME })
            );
        }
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
                v.workday
            ),
            (vec![other], vec![other], true)
        );
        st.marks.set_hidden(ActorId::Person(other), None, true);
        st.marks.hidden_since.insert(ActorId::Person(other), st.now);
        let v = view(&st);
        assert!(v.partners.is_empty() && v.partner_value.is_empty());
    }
}
