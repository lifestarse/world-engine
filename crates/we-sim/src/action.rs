//! World-level action pipeline (w1 3.7, 8.7): static catalogue, typed refusal codes, pure
//! `decide`, and `run` = judge -> number -> roll -> handler -> effects -> one action event, followed
//! by the events of what it did.
//! Every action has a duration and an actor-local start time; nothing here moves the world
//! clock (w1 8.1).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::oracles::{RoadTime, WalkPace, WorldOracles};
use crate::state::{ControlKind, WorldState};
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_checks::{Actor, CheckCtx, Condition, DiceScope, DiceSource, RollKey};
use we_contracts::actions::{ActionRequest, CheckSpec, CodeKey, Cost, Outcome, TargetRef, Verdict, KEY_REPEAT};
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::{GoodId, VerbKey};
use we_contracts::simple::SimpleValue;
use we_contracts::world_acts::{ActTargetKind, HookResult};
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_mind::person::verbs::{self, OpenCtx, ResourceLaw, VerbArgs, VerbPlan};
use we_mind::EffectSource;

/// Remembered idempotency keys (w1 3.7.1 `KEEP_KEYS`).
pub const KEEP_KEYS: usize = 256;
/// Share of the day spent walking on a journey (w1 3.5.5 reference: eight hours a day).
pub const TRAVEL_DAY_SHARE: f64 = 1.0 / 3.0;
/// \[NEW\] Gap of a person who was moved over a road nobody knows: it took him 0 minutes (DECISIONS.md 26).
pub const ROAD_GAP: &str = "sim.action.road";
/// Subject of `ROAD_GAP`: one for the world, so it is reported once.
pub const ROAD_ABOUT: &str = "an unknown road walked in 0 minutes";

/// Typed refusal codes; `code()` gives the string codes of w1 3.7.3.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RefusalCode {
    KeyRepeat,
    ActorUnknown,
    ActorDead,
    VerbUnknown,
    TargetUnknown,
    ActorSheet,
    ArgsSkill,
    ArgsDifficulty,
    VersusNone,
    VersusSheet,
    BodyNeeds,
    BodyUsing,
    BodyImpossible,
    PlaceUnknown,
    PlaceNoRoad,
    /// \[NEW\] custody law (w1 7.8): a held person may only do restoring verbs.
    LawCustody,
    ActorEcon,
    BodyExhausted,
    ArgsValue,
    PlaceClosed,
    CostThings,
    CostMoney,
    /// A hidden law refused: reported only as "world".
    Hidden,
}

impl RefusalCode {
    pub const fn code(self) -> &'static str {
        match self {
            RefusalCode::KeyRepeat => KEY_REPEAT,
            RefusalCode::ActorUnknown => "actor.unknown",
            RefusalCode::ActorDead => "actor.dead",
            RefusalCode::VerbUnknown => "verb.unknown",
            RefusalCode::TargetUnknown => "target.unknown",
            RefusalCode::ActorSheet => "actor.sheet",
            RefusalCode::ArgsSkill => "args.skill",
            RefusalCode::ArgsDifficulty => "args.difficulty",
            RefusalCode::VersusNone => "versus.none",
            RefusalCode::VersusSheet => "versus.sheet",
            RefusalCode::BodyNeeds => "body.needs",
            RefusalCode::BodyUsing => "body.using",
            RefusalCode::BodyImpossible => "body.impossible",
            RefusalCode::PlaceUnknown => "place.unknown",
            RefusalCode::PlaceNoRoad => "place.no_road",
            RefusalCode::LawCustody => "law.custody",
            RefusalCode::ActorEcon => "actor.econ",
            RefusalCode::BodyExhausted => "body.exhausted",
            RefusalCode::ArgsValue => "args.value",
            RefusalCode::PlaceClosed => "place.closed",
            RefusalCode::CostThings => "cost.things",
            RefusalCode::CostMoney => "cost.money",
            RefusalCode::Hidden => "world",
        }
    }
    /// Name of the law that produced the code (w1 3.7.3 order: integrity, body, place, custody, resources).
    pub const fn law(self) -> &'static str {
        match self {
            RefusalCode::KeyRepeat => "key",
            RefusalCode::ActorUnknown | RefusalCode::ActorDead | RefusalCode::VerbUnknown | RefusalCode::TargetUnknown | RefusalCode::ActorSheet | RefusalCode::ArgsSkill | RefusalCode::ArgsDifficulty | RefusalCode::VersusNone | RefusalCode::VersusSheet => "integrity",
            RefusalCode::BodyNeeds | RefusalCode::BodyUsing | RefusalCode::BodyImpossible => "body",
            RefusalCode::PlaceUnknown | RefusalCode::PlaceNoRoad => "place",
            RefusalCode::LawCustody => "custody",
            RefusalCode::Hidden => "world",
            _ => "resources",
        }
    }
    fn of(law: ResourceLaw) -> RefusalCode {
        match law {
            ResourceLaw::ActorEcon => RefusalCode::ActorEcon,
            ResourceLaw::BodyExhausted => RefusalCode::BodyExhausted,
            ResourceLaw::ArgsValue => RefusalCode::ArgsValue,
            ResourceLaw::PlaceClosed => RefusalCode::PlaceClosed,
            ResourceLaw::CostThings => RefusalCode::CostThings,
            ResourceLaw::CostMoney => RefusalCode::CostMoney,
        }
    }
    /// The refusing verdict.
    pub fn verdict(self) -> Verdict {
        Verdict { ok: false, code: CodeKey::new(self.code()).ok(), law: CodeKey::new(self.law()).ok(), reason: None, cost: None, check: None }
    }
}

impl core::fmt::Display for RefusalCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.code())
    }
}

/// Which handler executes a verb (w1 8.7: enum dispatch).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Handler {
    /// Pure check: the world is unchanged.
    None,
    Wait,
    Travel,
    GoPlace,
    Meet,
    /// The ten household verbs of we-mind.
    Household,
    /// \[NEW\] Run from fear (s07 8.5, the Flee role's step): home from wherever the person stands.
    Flee,
    /// \[NEW\] An opposed verb (w1 3.7.4 `contest_after`): the p6 contest rule of the entry decides
    /// the outcome; a loss is `done = false` with its reason and the contest's own effects.
    ContestAfter,
    /// gift | sell | buy
    Exchange(&'static str),
    /// A port owned by an upper crate: (port, fixed parameter). Executed through `ActExecutor`.
    Port(&'static str, &'static str),
}

/// Where the skill of a check comes from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SkillSpec {
    None,
    Fixed(SkillId),
    FromArgs,
}

/// Opposed checks (w1 3.7.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Contest {
    StealthVsAttention,
    LieVsInsight,
    ForceVsForce,
}

/// One catalogue entry (w1 2.1).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CatalogEntry {
    pub verb: &'static str,
    pub handler: Handler,
    pub skill: SkillSpec,
    pub difficulty: Difficulty,
    pub contest: Option<Contest>,
    pub versus_skill: Option<SkillId>,
    pub target_kind: Option<ActTargetKind>,
    pub hands: u8,
    pub duration_key: Option<&'static str>,
    /// Allowed while in custody.
    pub restore: bool,
}

const fn e(verb: &'static str, handler: Handler) -> CatalogEntry {
    CatalogEntry { verb, handler, skill: SkillSpec::None, difficulty: Difficulty::Average, contest: None, versus_skill: None, target_kind: None, hands: 0, duration_key: None, restore: false }
}
const fn port(verb: &'static str, p: &'static str, fixed: &'static str, hands: u8, target: Option<ActTargetKind>, dur: Option<&'static str>) -> CatalogEntry {
    CatalogEntry { hands, target_kind: target, duration_key: dur, ..e(verb, Handler::Port(p, fixed)) }
}
const fn contest(verb: &'static str, skill: SkillId, c: Contest, versus: SkillId) -> CatalogEntry {
    CatalogEntry { skill: SkillSpec::Fixed(skill), contest: Some(c), versus_skill: Some(versus), ..e(verb, Handler::ContestAfter) }
}
const fn house(verb: &'static str, restore: bool) -> CatalogEntry {
    CatalogEntry { restore, ..e(verb, Handler::Household) }
}
const P: Option<ActTargetKind> = Some(ActTargetKind::Person);
const D: Option<ActTargetKind> = Some(ActTargetKind::Door);

/// The verb of the Flee role (we-mind planner step "flee").
pub const FLEE: &str = "flee";
/// The verb "go to place" (w1 3.21.5): the person walks to the target place.
pub const GO_TO_PLACE: &str = "go_to_place";

/// Where a person flees to: its home, when it stands somewhere else (integration v2, F4).
pub fn flee_target(st: &WorldState, pid: PersonId) -> Option<we_core::id::PlaceId> {
    let p = st.people.get(pid)?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    p.ext.home.filter(|h| *h != here)
}

/// The static catalogue (w1 3.7.4). Verb ids are English keys; rendering is a client concern.
pub static CATALOG: &[CatalogEntry] = &[
    // base
    port("go", "patch.go", "walk", 0, None, None),
    CatalogEntry { target_kind: P, ..e("meet", Handler::Meet) },
    e("travel", Handler::Travel),
    CatalogEntry { restore: true, ..e("wait", Handler::Wait) },
    CatalogEntry { skill: SkillSpec::FromArgs, ..e("check", Handler::None) },
    contest("hide", SkillId::STEALTH, Contest::StealthVsAttention, SkillId::ATTENTION),
    contest("lie", SkillId::DECEPTION, Contest::LieVsInsight, SkillId::INSIGHT),
    contest("wrestle", SkillId::WRESTLING, Contest::ForceVsForce, SkillId::WRESTLING),
    // household (we-mind verbs)
    house("eat", true),
    house("drink", true),
    house("sleep", true),
    house("wash", true),
    CatalogEntry { skill: SkillSpec::Fixed(SkillId::CRAFT), difficulty: Difficulty::Easy, ..house("cook", false) },
    house("buy", false),
    house("work", false),
    house("rest", true),
    CatalogEntry { restore: true, target_kind: P, ..house("talk", true) },
    house("pay_rent", false),
    e(FLEE, Handler::Flee),
    // body and scene verbs
    port("approach", "arena.move", "toward", 0, None, None),
    port("step_away", "arena.move", "away", 0, None, None),
    port("sidestep", "arena.move", "aside", 0, None, None),
    port("turn", "arena.posture", "turn", 0, None, None),
    port("kneel", "arena.posture", "kneel", 0, None, None),
    port("sit", "arena.posture", "sit", 0, None, None),
    port("stand", "arena.posture", "stand", 0, None, Some("stand")),
    port("lie_down", "arena.posture", "lie", 0, None, None),
    port("gesture", "signal", "gesture", 0, None, None),
    port("nod", "signal", "nod", 0, None, None),
    port("point", "signal", "point", 0, None, None),
    port("sign", "signal", "sign", 0, None, None),
    port("strike", "fight.strike", "", 0, P, Some("strike")),
    port("grab", "fight.resolve", "grab", 1, P, None),
    port("push", "fight.resolve", "push", 0, P, None),
    port("hold", "fight.resolve", "hold", 1, P, None),
    port("drag_out", "fight.resolve", "drag", 1, P, Some("drag_1m")),
    port("carry", "carry", "", 1, None, None),
    port("run", "arena.move", "run", 0, None, None),
    port("swim", "arena.move", "swim", 0, None, None),
    port("dive", "arena.move", "dive", 0, None, Some("dive")),
    port("take_cover", "arena.move", "cover", 0, None, None),
    port("pursue", "pursuit.chase", "", 0, P, None),
    port("climb_over", "arena.move", "climb", 2, None, None),
    port("break_door", "door_act", "break", 0, D, None),
    port("bandage", "aid", "bandage", 1, None, Some("bandage")),
    port("tourniquet", "aid", "tourniquet", 1, None, Some("tourniquet")),
    port("drink_alcohol", "intox.drink", "", 1, None, None),
    port("surrender", "fight.resolve", "surrender", 0, None, None),
    port("read", "text.read", "", 0, None, None),
    port("write", "text.write", "", 1, None, None),
    // space verbs
    port("open", "door_act", "open", 0, D, Some("open_door")),
    port("close", "door_act", "close", 0, D, Some("close_door")),
    port("lock", "door_act", "lock", 0, D, Some("key_in_lock")),
    port("unlock", "door_act", "unlock", 0, D, Some("key_in_lock")),
    port("knock", "door_act", "knock", 0, D, None),
    port("ring", "door_act", "ring", 0, D, Some("ring_door")),
    port("look_out", "door_act", "look_out", 0, D, None),
    port("board", "transport.ride", "board", 0, None, None),
    port("leave_transport", "transport.ride", "leave", 0, None, None),
    port("wait_transport", "transport.wait", "", 0, None, None),
    port("buy_ticket", "transport.ticket", "", 0, None, None),
    CatalogEntry { target_kind: Some(ActTargetKind::Place), ..e(GO_TO_PLACE, Handler::GoPlace) },
    // items and exchange
    port("take", "item_act", "take", 1, None, Some("take")),
    port("put", "item_act", "put", 0, None, None),
    port("hand_over", "item_act", "give", 1, None, Some("hand_over")),
    port("throw", "item_act", "throw", 0, None, None),
    port("pick_up", "item_act", "pick_up", 1, None, Some("take")),
    port("hide_item", "item_act", "hide", 0, None, None),
    port("put_on", "item_act", "wear", 1, None, None),
    port("take_off", "item_act", "take_off", 0, None, None),
    port("search", "item_act", "search", 0, None, None),
    port("draw", "item_act", "draw", 1, None, Some("draw_weapon")),
    port("stow", "item_act", "stow", 0, None, None),
    CatalogEntry { target_kind: P, ..e("give", Handler::Exchange("gift")) },
    CatalogEntry { target_kind: P, ..e("sell", Handler::Exchange("sell")) },
    CatalogEntry { target_kind: P, ..e("buy_from", Handler::Exchange("buy")) },
    port("lend", "obligations.add", "debt", 0, P, None),
    port("promise", "obligations.add", "promise", 0, P, None),
    port("repay", "obligations.pay", "", 0, P, None),
    // generic acts (s11)
    port("act", "acts.do", "", 0, None, None),
    CatalogEntry { skill: SkillSpec::FromArgs, ..port("act_skilled", "acts.do", "", 0, None, None) },
];

/// Catalogue row of a verb.
pub fn entry(verb: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|c| c.verb == verb)
}

/// Catalogue validation (w1 3.7.4): duplicate verbs, contests without a skill, bad verb keys.
pub fn catalog_errors() -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for c in CATALOG {
        if !seen.insert(c.verb) {
            out.push(format!("duplicate verb {}", c.verb));
        }
        if c.contest.is_some() && (c.skill == SkillSpec::None || c.versus_skill.is_none()) {
            out.push(format!("contest without skill {}", c.verb));
        }
        if !VerbKey::is_valid(c.verb) {
            out.push(format!("bad verb key {}", c.verb));
        }
        if c.duration_key.is_some_and(|d| duration_s(d).is_none()) {
            out.push(format!("unknown duration key {}", c.verb));
        }
    }
    out
}

/// Reference durations of short actions in seconds (w1 3.7.5 `timing.action_seconds`) \[unverified\].
pub fn duration_s(key: &str) -> Option<f64> {
    Some(match key {
        "stand" => 2.0,
        "strike" => 1.5,
        "drag_1m" => 4.0,
        "dive" => 3.0,
        "bandage" => 120.0,
        "tourniquet" => 45.0,
        "open_door" | "close_door" => 3.0,
        "key_in_lock" => 5.0,
        "ring_door" => 2.0,
        "take" => 2.0,
        "hand_over" => 3.0,
        "draw_weapon" => 1.5,
        _ => return None,
    })
}

/// Read-only world answers for the judge (w1 3.7.2).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Facts {
    pub actor_known: bool,
    pub actor_alive: bool,
    pub has_sheet: bool,
    pub custody: bool,
    pub forced: bool,
    /// None = the entry asks for no target.
    pub target_known: Option<bool>,
    pub versus_named: bool,
    pub versus_sheet: bool,
    pub skill: Option<SkillId>,
    pub difficulty: Option<Difficulty>,
    /// Physics says the check is impossible, or the body cannot walk the road the action needs.
    pub impossible: bool,
    pub hands_ok: bool,
    pub using_ok: bool,
    /// Travel pre-check: Some(code) when the place is unknown or unreachable.
    pub trip: Option<RefusalCode>,
    pub resource: Option<ResourceLaw>,
    /// A hidden law of an upper layer refused.
    pub hidden: bool,
}

/// The pure judge (w1 3.7.3): laws in fixed order, first refusal wins. Mutates nothing.
pub fn decide(entry: Option<&CatalogEntry>, f: &Facts) -> Result<Option<CheckSpec>, RefusalCode> {
    // integrity
    if !f.actor_known {
        return Err(RefusalCode::ActorUnknown);
    }
    if !f.actor_alive {
        return Err(RefusalCode::ActorDead);
    }
    let Some(entry) = entry else { return Err(RefusalCode::VerbUnknown) };
    if f.target_known == Some(false) {
        return Err(RefusalCode::TargetUnknown);
    }
    if !f.has_sheet {
        return Err(RefusalCode::ActorSheet);
    }
    if entry.skill == SkillSpec::FromArgs {
        if f.skill.is_none() {
            return Err(RefusalCode::ArgsSkill);
        }
        if f.difficulty.is_none() {
            return Err(RefusalCode::ArgsDifficulty);
        }
    }
    if entry.contest.is_some() {
        if !f.versus_named {
            return Err(RefusalCode::VersusNone);
        }
        if !f.versus_sheet {
            return Err(RefusalCode::VersusSheet);
        }
    }
    // body
    if !f.hands_ok {
        return Err(RefusalCode::BodyNeeds);
    }
    if !f.using_ok {
        return Err(RefusalCode::BodyUsing);
    }
    if f.impossible {
        return Err(RefusalCode::BodyImpossible);
    }
    // place
    if let Some(c) = f.trip {
        return Err(c);
    }
    // custody [NEW]: not a will law, so a forced move does not skip it.
    if f.custody && !entry.restore {
        return Err(RefusalCode::LawCustody);
    }
    // resources (household verbs)
    if let Some(r) = f.resource {
        return Err(RefusalCode::of(r));
    }
    if f.hidden && !f.forced {
        return Err(RefusalCode::Hidden);
    }
    Ok(match (f.skill, f.difficulty) {
        (Some(skill), Some(difficulty)) => Some(CheckSpec { difficulty, versus_skill: entry.versus_skill, ..CheckSpec::new(skill) }),
        _ => None,
    })
}

/// Executes verbs whose mechanics live above this crate (scene, fight, doors, items, acts).
/// Implemented by we-links / we-world; `NoExecutor` answers "no_engine" (never "success without consequences").
pub trait ActExecutor {
    fn execute(&mut self, st: &mut WorldState, or: &WorldOracles, call: &PortCall<'_>) -> HookResult;
}

/// One call through a port.
#[derive(Clone, Debug)]
pub struct PortCall<'a> {
    pub req: &'a ActionRequest,
    pub entry: &'a CatalogEntry,
    pub port: &'a str,
    pub fixed: &'a str,
    pub degree: Option<Degree>,
    pub start: Instant,
}

/// The executor of a world without scenes.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoExecutor;

impl ActExecutor for NoExecutor {
    fn execute(&mut self, _st: &mut WorldState, _or: &WorldOracles, _call: &PortCall<'_>) -> HookResult {
        HookResult::no_engine()
    }
}

/// Character sheet of a person (w1 3.7.6): age, the 17 skill levels, exhaustion. None without a body.
pub fn sheet_of(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<Actor> {
    let p = st.people.get(pid)?;
    let body = p.body.as_ref()?;
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let sheet = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), years, &p.mind.learned).ok()?;
    let ctx = st.step_ctx(pid, at);
    let lvl = body.exhausted_level(&ctx, &or.body);
    let conds: Vec<(Condition, i32)> = if lvl > 0 { vec![(Condition::Exhausted, i32::from(lvl))] } else { Vec::new() };
    we_checks::actor::sheet(ActorId::Person(pid), p.core.age_years(at).min(120.0), &sheet.pairs(), &conds).ok()
}

fn arg<'a>(req: &'a ActionRequest, key: &str) -> Option<&'a serde_json::Value> {
    req.args.get().get(key)
}

fn person_of(a: Option<ActorId>) -> Option<PersonId> {
    a.and_then(|x| x.person())
}

struct Judged {
    facts: Facts,
    plan: Option<VerbPlan>,
    sheet: Option<Actor>,
    start: Instant,
}

fn open_ctx<'a>(st: &WorldState, pid: PersonId, at: Instant, cal: &'a we_mind::person::work::WeekCalendar) -> OpenCtx<'a> {
    let lt = st.clock_of(pid).local(at);
    let ref_income = st.people.get(pid).and_then(|p| st.sites.get(p.core.site)).map(|s| s.ref_income).unwrap_or(Money::ZERO);
    OpenCtx { minute: lt.minute, day_minutes: lt.day_minutes, day: lt.day, cal, ref_income }
}

/// Distance between two sites in km on the planet (Earth radius only when no model is attached).
fn site_km(st: &WorldState, or: &WorldOracles, a: SiteId, b: SiteId) -> Option<f64> {
    let (x, y) = (st.sites.get(a)?, st.sites.get(b)?);
    let r = or.model.as_ref().map(|m| m.planet.card().body.radius_km * 1000.0).unwrap_or(we_core::units::R_EARTH_M);
    let (p, q) = (we_core::geo::GeoPoint::new(x.lat, x.lon).ok()?, we_core::geo::GeoPoint::new(y.lat, y.lon).ok()?);
    Some(p.distance_m(q, r) / 1000.0)
}

fn target_site(req: &ActionRequest) -> Option<SiteId> {
    let cell = arg(req, "cell")?.as_u64()?;
    let nth = arg(req, "nth")?.as_u64()?;
    Some(SiteId { cell: we_core::id::CellId(cell as u32), nth: nth as u16 })
}

fn facts_of(st: &WorldState, or: &WorldOracles, req: &ActionRequest, entry: Option<&CatalogEntry>, at: Option<Instant>) -> Judged {
    let mut f = Facts { hands_ok: true, using_ok: true, forced: req.forced, ..Facts::default() };
    let pid = req.actor.person();
    let person = pid.and_then(|p| st.people.get(p));
    f.actor_known = person.is_some();
    f.actor_alive = person.is_some_and(|p| p.core.alive);
    let start = match (at, person) {
        (Some(t), _) => t,
        (None, Some(p)) => st.now.max(Instant::at_minute(p.plan.busy_until)),
        (None, None) => st.now,
    };
    let (Some(pid), Some(person), Some(entry)) = (pid, person, entry) else { return Judged { facts: f, plan: None, sheet: None, start } };
    if !f.actor_alive {
        return Judged { facts: f, plan: None, sheet: None, start };
    }
    let sheet = sheet_of(st, or, pid, start);
    f.has_sheet = sheet.is_some();
    f.custody = crate::law::in_custody(st, pid);
    f.target_known = entry.target_kind.map(|k| match (&req.target, k) {
        (Some(TargetRef::Actor(ActorId::Person(t))), ActTargetKind::Person) => *t != pid && st.people.contains(*t),
        (Some(TargetRef::Actor(ActorId::Creature(c))), ActTargetKind::Person) => st.creatures.get(*c).is_some_and(|c| c.alive),
        (Some(TargetRef::Place(_)), ActTargetKind::Place) | (Some(TargetRef::Door(_)), ActTargetKind::Door) | (Some(TargetRef::Item(_)), ActTargetKind::Item) => true,
        _ => false,
    });
    match entry.skill {
        SkillSpec::None => {}
        SkillSpec::Fixed(s) => {
            f.skill = Some(s);
            f.difficulty = Some(entry.difficulty);
        }
        SkillSpec::FromArgs => {
            f.skill = arg(req, "skill").and_then(|v| v.as_str()).and_then(SkillId::builtin_by_name);
            f.difficulty = match arg(req, "difficulty") {
                None => Some(entry.difficulty),
                Some(v) => serde_json::from_value::<Difficulty>(v.clone()).ok(),
            };
        }
    }
    if entry.contest.is_some() {
        f.versus_named = req.versus.is_some() && req.versus != Some(req.actor);
        f.versus_sheet = person_of(req.versus).is_some_and(|v| sheet_of(st, or, v, start).is_some());
    }
    if let (Some(skill), Some(difficulty), Some(sh)) = (f.skill, f.difficulty, sheet.as_ref()) {
        let ctx = CheckCtx { difficulty, ..CheckCtx::default() };
        f.impossible = or.judge.compute_target(sh, skill, &ctx).map(|p| !p.possible).unwrap_or(true);
    }
    if entry.hands > 0 {
        f.hands_ok = crate::gear::hands_free(st, pid, 2) >= entry.hands.min(2) || entry.hands <= 2 && crate::gear::fight_gear(st, pid).hands.iter().all(|h| h.is_none());
    }
    if entry.handler == Handler::Travel {
        f.trip = match target_site(req) {
            Some(t) if st.sites.contains(t) => match site_km(st, or, person.core.site, t) {
                Some(km) if km.is_finite() => None,
                _ => Some(RefusalCode::PlaceNoRoad),
            },
            _ => Some(RefusalCode::PlaceUnknown),
        };
        f.impossible |= level_ms(st, or, pid, start).is_some_and(|ms| ms <= 0.0);
    }
    if entry.handler == Handler::Flee {
        match flee_target(st, pid) {
            None => f.trip = Some(RefusalCode::PlaceUnknown),
            Some(home) => f.impossible |= cannot_walk(st, or, pid, home, start),
        }
    }
    if let (Handler::GoPlace, Some(TargetRef::Place(place))) = (entry.handler, &req.target) {
        f.impossible |= cannot_walk(st, or, pid, *place, start);
    }
    // A shift is worked at the workplace: whoever cannot walk there does not work.
    if entry.verb == verbs::verb::WORK {
        f.impossible |= commute_target(st, pid, entry.verb).is_some_and(|to| cannot_walk(st, or, pid, to, start));
    }
    let mut plan = None;
    if entry.handler == Handler::Household {
        let cal = crate::time::week_calendar(st.seed);
        let ctx = open_ctx(st, pid, start, &cal);
        let exhausted = person.body.as_ref().map(|b| b.exhausted_level(&st.step_ctx(pid, start), &or.body)).unwrap_or(0);
        match VerbArgs::from_simple(&req.args) {
            Err(_) => f.resource = Some(ResourceLaw::ArgsValue),
            // The household purse: a member plans with its own cash and goods plus the head's.
            Ok(args) => match verbs::precheck(&verbs::vkey(entry.verb), &args, crate::household::pooled_econ(st, pid).as_ref(), exhausted, &ctx) {
                Ok(p) => plan = Some(p),
                Err(law) => f.resource = Some(law),
            },
        }
    }
    Judged { facts: f, plan, sheet, start }
}

fn verdict_of(j: &Judged, entry: Option<&CatalogEntry>) -> Verdict {
    match decide(entry, &j.facts) {
        Err(code) => code.verdict(),
        Ok(check) => {
            let cost = j.plan.as_ref().map(|p| Cost { minutes: p.minutes, money: p.money, things: p.uses.iter().map(|(g, _)| g.clone()).collect(), ..Cost::default() });
            Verdict::accept(cost, check)
        }
    }
}

/// Pure probe (w1 3.7): never changes the world.
pub fn judge(st: &WorldState, or: &WorldOracles, req: &ActionRequest) -> Verdict {
    if !req.key.is_empty() && st.act.keys.contains_key(&req.key) {
        return RefusalCode::KeyRepeat.verdict();
    }
    let entry = entry(req.verb.as_str());
    verdict_of(&facts_of(st, or, req, entry, None), entry)
}

/// The judged catalogue for one actor (w1 4.1 `menu`): every verb with its verdict.
pub fn menu(st: &WorldState, or: &WorldOracles, actor: PersonId) -> Vec<(&'static str, Verdict)> {
    CATALOG
        .iter()
        .filter_map(|c| VerbKey::new(c.verb).ok().map(|v| (c.verb, judge(st, or, &ActionRequest::new(ActorId::Person(actor), v)))))
        .collect()
}

/// A state change of a handler that is not an effect of the router: it is made only after the
/// action's effects were applied, so a refused batch leaves no trace of it (integration v2, S11).
#[derive(Clone, Debug, PartialEq)]
enum Post {
    /// The verb rule of ties (w1 3.13): both sides of a talk shift, rate-limited per gap.
    Talk(PersonId),
    /// Rent paid up to one month past the later of the paid-to day and a month before `day`.
    RentPaid(we_core::time::LocalDay),
    /// Growth on sleep (s07 3.2, w1 3.11): the day's success marks are rolled and cleared.
    Sleep(we_core::time::LocalDay),
}

struct Done {
    ok: bool,
    effects: Vec<Effect>,
    time: Span,
    reason: Option<String>,
    things: Vec<GoodId>,
    money: Money,
    /// Effects are applied even though the action failed (a lost contest has consequences).
    keep: bool,
    post: Vec<Post>,
}

impl Done {
    fn fail(reason: &str) -> Done {
        Done { ok: false, effects: Vec::new(), time: Span::ZERO, reason: Some(reason.to_string()), things: Vec::new(), money: Money::ZERO, keep: false, post: Vec::new() }
    }
    fn ok(effects: Vec<Effect>, time: Span) -> Done {
        Done { ok: true, effects, time, reason: None, things: Vec::new(), money: Money::ZERO, keep: false, post: Vec::new() }
    }
    /// A lost contest: `done = false` with `reason`, and its effects still happen.
    fn lost(reason: &str, effects: Vec<Effect>) -> Done {
        Done { ok: false, effects, time: Span::ZERO, reason: Some(reason.to_string()), things: Vec::new(), money: Money::ZERO, keep: true, post: Vec::new() }
    }
}

/// Plausibility of a lie (p6 3.13, -40..40) and the listener's evidence (0..40) from the request
/// args `plausibility` / `evidence`; 0 when not named.
fn lie_inputs(req: &ActionRequest) -> (f64, f64) {
    let num = |k: &str| arg(req, k).and_then(|v| v.as_f64()).filter(|v| v.is_finite()).unwrap_or(0.0);
    (num("plausibility").clamp(-40.0, 40.0), num("evidence").clamp(0.0, 40.0))
}

/// `contest_after` (w1 3.7.4) through the p6 contest rules of we-checks: hide = stealth vs the
/// versus side's attention (detected -> lost), lie = deception vs insight with plausibility and
/// evidence (seen through -> lost, and the listener knows it was lied to), wrestle = force vs force
/// (a win holds the other side, a loss is `overpowered`).
fn contest_after(st: &WorldState, or: &WorldOracles, n: u64, entry: &CatalogEntry, req: &ActionRequest, j: &Judged) -> Done {
    let (Some(c), Some(mine)) = (entry.contest, j.sheet.as_ref()) else { return Done::fail("versus.sheet") };
    let Some(vs) = person_of(req.versus) else { return Done::fail("versus.none") };
    let Some(theirs) = sheet_of(st, or, vs, j.start) else { return Done::fail("versus.sheet") };
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = RollKey::new("a").sub(n).sub("contest");
    let me = req.actor;
    let other = ActorId::Person(vs);
    match c {
        Contest::StealthVsAttention => match or.judge.stealth_vs_attention(mine, &theirs, &dice, &key, None, false, None, None) {
            Ok(r) if r.detected => Done::lost("detected", Vec::new()),
            Ok(_) => Done::ok(vec![Effect::Hidden { who: me, from: Some(other), hidden: true }], Span::ZERO),
            Err(e) => Done::fail(&format!("contest.{e}")),
        },
        Contest::LieVsInsight => {
            let (plaus, evid) = lie_inputs(req);
            match or.judge.lie_vs_insight(mine, &theirs, &dice, &key, plaus, evid) {
                Ok(r) if r.barrier.is_some() => Done::fail("not_understood"),
                Ok(r) if r.believed => Done::ok(vec![Effect::Lie { speaker: me, listener: other, believed: true }], Span::ZERO),
                Ok(_) => Done::lost("seen_through", vec![Effect::Lie { speaker: me, listener: other, believed: false }]),
                Err(e) => Done::fail(&format!("contest.{e}")),
            }
        }
        Contest::ForceVsForce => match or.judge.force_vs_force(mine, &theirs, &dice, &key) {
            Ok(r) if r.a_wins => Done::ok(vec![Effect::Grab { who: me, target: other, on: true }], Span::ZERO),
            Ok(_) => Done::lost("overpowered", Vec::new()),
            Err(e) => Done::fail(&format!("contest.{e}")),
        },
    }
}

fn roll_full(st: &WorldState, or: &WorldOracles, n: u64, sheet: &Actor, spec: &CheckSpec, tag: &str) -> Option<we_checks::resolve::CheckResult> {
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = RollKey::new("a").sub(n).sub(tag);
    let ctx = CheckCtx { difficulty: spec.difficulty, advantage: spec.advantage, disadvantage: spec.disadvantage, modifier: f64::from(spec.modifier), ..CheckCtx::default() };
    or.judge.check(sheet, spec.skill, &dice, &key, &ctx).ok()
}

/// Contest of two rolled checks (p6 3.12 via `we_checks::opposed`): the active side must succeed and
/// beat the passive side on (degree, margin); a tie keeps the status quo (the defender).
pub fn contest_won(active: &dyn we_checks::resolve::Rolled, passive: &dyn we_checks::resolve::Rolled) -> bool {
    we_checks::resolve::opposed(active, passive, true).active_won
}

/// Runs one action (w1 3.7.1). `at` is the actor-local start minute given by the scheduler; None =
/// `max(now, busy_until)`. Refusals are not logged and consume no number; a handler failure does
/// consume the number and is logged with `done = false`.
pub fn run(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, req: &ActionRequest, at: Option<Instant>) -> (Outcome, Vec<SimEvent>) {
    if !req.key.is_empty() {
        if let Some(n) = st.act.keys.get(&req.key) {
            return (Outcome::refused(*n, RefusalCode::KeyRepeat.verdict()), Vec::new());
        }
    }
    let entry = entry(req.verb.as_str());
    let j = facts_of(st, or, req, entry, at);
    let verdict = verdict_of(&j, entry);
    let (Some(entry), true, Some(pid)) = (entry, verdict.ok, req.actor.person()) else { return (Outcome::refused(0, verdict), Vec::new()) };
    st.act.n += 1;
    let n = st.act.n;
    if !req.key.is_empty() {
        st.act.keys.insert(req.key.clone(), n);
        while st.act.keys.len() > KEEP_KEYS {
            let oldest = st.act.keys.iter().min_by_key(|(_, v)| **v).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => st.act.keys.remove(&k),
                None => break,
            };
        }
    }
    let start = j.start;
    // Roll. Contests receive the CheckSpec (fixes w1 7.10): both sides roll, the higher degree wins, ties go to the defender.
    let mut degree = None;
    let mut check = None;
    let mut won = None;
    if let (Some(spec), Some(sheet)) = (verdict.check.as_ref(), j.sheet.as_ref()) {
        let mine = roll_full(st, or, n, sheet, spec, "a");
        degree = mine.as_ref().map(|r| r.degree());
        let mut m = we_contracts::simple::SimpleMap::new();
        m.insert("skill".to_string(), SimpleValue::int(i64::from(spec.skill.0)));
        if let Some(d) = degree {
            m.insert("degree".to_string(), SimpleValue::int(i64::from(d.value())));
        }
        if let (Some(_), Some(vs), Some(other)) = (entry.contest, entry.versus_skill, person_of(req.versus).and_then(|v| sheet_of(st, or, v, start))) {
            let theirs = roll_full(st, or, n, &other, &CheckSpec::new(vs), "b");
            if let (Some(a), Some(b)) = (mine.as_ref(), theirs.as_ref()) {
                won = Some(contest_won(a, b));
                m.insert("versus_degree".to_string(), SimpleValue::int(i64::from(b.degree().value())));
                m.insert("won".to_string(), SimpleValue::flag(won == Some(true)));
            }
        }
        check = Some(m);
    }
    // Daily commute (w1 3.14): an NPC walks to its workplace for a shift of work and back home from it
    // for any other verb but drink, talk, flee and "go to place". The queue runs the request at `pm + road`
    // (`agents::role_road_minutes`, the agency's `DailyWorld::road_minutes`), so `start` is the
    // arrival. Arriving at the workplace is the attendance record. Whoever cannot walk home does the
    // verb where it stands (`facts_of` already refused a shift it cannot walk to).
    // The gaps of undecided mud or snow on this road are the queue's: it knows the minute he set out.
    let mut road_events = Vec::new();
    if let Some(to) = commute_target(st, pid, req.verb.as_str()).filter(|to| entry.verb == verbs::verb::WORK || !cannot_walk(st, or, pid, *to, start)) {
        let mv = [Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: to, pos: None } }];
        let unknown = st.whereabouts.place_of(req.actor).is_some_and(|here| road_unknown(st, or, pid, here, to));
        match apply_effects(st, or, &mv, None, start) {
            Ok(ev) => {
                road_events = ev;
                // An unknown road has no minutes in the queue either, so he set out at `start`.
                if unknown {
                    road_events.extend(st.gap(ROAD_GAP, ROAD_ABOUT));
                }
            }
            Err(e) => road_events.extend(st.gap("sim.action.commute", format!("{pid:?}:{e}"))),
        }
    }
    // Handler.
    let target_person = req.target.as_ref().and_then(|t| t.actor()).and_then(|a| a.person());
    let done = match entry.handler {
        Handler::None => Done::ok(Vec::new(), Span::ZERO),
        Handler::Wait => match arg(req, "minutes").and_then(|v| v.as_i64()) {
            Some(m) if (0..=i64::from(u32::MAX)).contains(&m) => Done::ok(Vec::new(), Span::minutes(m)),
            _ => Done::fail("args.minutes"),
        },
        Handler::Travel => match (target_site(req).and_then(|t| site_km(st, or, st.people.get(pid).map(|p| p.core.site)?, t).map(|km| (t, km))), level_ms(st, or, pid, start).filter(|ms| *ms > 0.0)) {
            (Some((t, km)), Some(ms)) => {
                let minutes = trip_minutes(km, ms);
                st.whereabouts.remove(ActorId::Person(pid));
                if let Some(p) = st.people.get_mut(pid) {
                    p.core.site = t;
                    p.ext.address = None;
                }
                let lod = st.sites.get(t).map(|s| s.lod);
                if let Some(l) = lod {
                    st.lod.insert(pid, l);
                }
                Done::ok(Vec::new(), Span::minutes(minutes))
            }
            (None, _) => Done::fail("place.unknown"),
            (_, None) => Done::fail("body.impossible"),
        },
        Handler::GoPlace => match (&req.target, st.whereabouts.place_of(ActorId::Person(pid))) {
            (Some(TargetRef::Place(place)), Some(here)) if here == *place => Done::fail("already_here"),
            (Some(TargetRef::Place(place)), here) => {
                // Whoever stands nowhere yet is placed: no road leads from there.
                let (road, told) = here.map_or((Span::ZERO, Vec::new()), |here| walk(st, or, pid, here, *place, start));
                road_events.extend(told);
                Done::ok(vec![Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: *place, pos: None } }], road)
            }
            _ => Done::fail("no_such_place"),
        },
        Handler::Meet => match target_person {
            Some(t) if st.people.get(t).is_some_and(|p| p.core.alive) => Done::ok(vec![Effect::Known { who: pid, whom: t }, Effect::Known { who: t, whom: pid }], Span::minutes(1)),
            _ => Done::fail("no_such"),
        },
        Handler::Household => household(st, or, pid, req, &j, degree, target_person, start),
        Handler::ContestAfter => contest_after(st, or, n, entry, req, &j),
        Handler::Flee => match (flee_target(st, pid), st.whereabouts.place_of(ActorId::Person(pid))) {
            (Some(home), Some(here)) => {
                let (road, told) = walk(st, or, pid, here, home, start);
                road_events.extend(told);
                Done::ok(vec![Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: home, pos: None } }], road)
            }
            _ => Done::fail("flee.nowhere"),
        },
        Handler::Exchange(deal) => exchange(st, pid, target_person, req, deal),
        Handler::Port(p, fixed) => {
            let r = exec.execute(st, or, &PortCall { req, entry, port: p, fixed, degree, start });
            let time = r.time.or_else(|| entry.duration_key.and_then(duration_s).and_then(|s| Span::from_seconds_f64(s).ok())).unwrap_or(Span::ZERO);
            Done { ok: r.ok, effects: r.effects, time, reason: r.reason.map(|c| c.as_str().to_string()), things: r.things, money: r.money, keep: false, post: Vec::new() }
        }
    };
    let end = start.saturating_add(done.time);
    let mut events = road_events;
    let mut ok = done.ok;
    let mut reason = done.reason.clone();
    let mut effects = done.effects;
    let mut posts = done.post;
    // A lost contest is a failed action whose consequences still happen (`Done::lost`).
    if ok || done.keep {
        effects.push(Effect::Time { who: req.actor, spent: done.time });
        let src = EffectSource { verb: req.verb.clone(), actor: pid, target: target_person };
        match apply_effects(st, or, &effects, Some(&src), end) {
            Ok(ev) => events.extend(ev),
            Err(e) => {
                ok = false;
                reason = Some(e.to_string());
                effects.clear();
                posts.clear();
            }
        }
    } else {
        effects.clear();
    }
    // State changes of the handler that are not router effects, made only once the batch applied
    // (integration v2, stubs:S11: a refused batch used to keep the talk's tie shift).
    if ok {
        events.extend(apply_posts(st, or, pid, &posts, end));
    }
    // Effort of the action (integration v2, life:WB-01): the MET minutes it reported, as kcal of
    // the actor's body (we-body `effort_kcal`).
    let met_min: i64 = effects.iter().map(|e| match e {
        Effect::Need { who, need: we_contracts::scales::NeedKey::Fatigue, delta } if *who == pid => i64::from((*delta).max(0)),
        _ => 0,
    }).sum();
    let kg = st.people.get(pid).and_then(|p| p.body.as_ref()).map(|b| b.needs.reserves.kg).unwrap_or(0.0);
    let effort_kcal = we_body::needs::effort_kcal(met_min as f64, kg).clamp(0.0, f64::from(u32::MAX)) as u32;
    // A job without a workplace has no arrival to record: its attendance is not judged
    // (`work::judge_day`, w1 3.25 "unknown"; integration v2, WSPEC-10).
    // Personal clock: an externally driven person is busy until the end (w1 8.1); NPCs are advanced by the scheduler.
    if let Some(p) = st.people.get_mut(pid) {
        if matches!(p.control, ControlKind::External(_)) && ok {
            let old = p.plan.busy_until;
            p.plan.busy_until = old.max(start.saturating_add(Span::minutes(done.time.as_minutes_ceil())).minute().0);
            st.schedule_wake(pid, Some(old));
        }
    }
    let cost = Cost { minutes: done.time.as_minutes_ceil().clamp(0, i64::from(u32::MAX)) as u32, effort_kcal, things: done.things, money: done.money, seconds: done.time.as_seconds_f64() };
    let fail_verdict = || Verdict { ok: false, code: CodeKey::new(format!("handler.{}", req.verb.as_str())).ok(), law: None, reason: reason.as_deref().and_then(|r| CodeKey::new(r).ok()).or_else(|| CodeKey::new("failed").ok()), cost: None, check: None };
    let out_verdict = if ok { verdict } else { fail_verdict() };
    // The generic opposed roll is the check record; the outcome of a contest verb is its own p6
    // contest rule (`contest_after`).
    let _ = won;
    // The action comes first, then what happened on the way and what it did. An event without a time of
    // its own (a gap, a tie) is logged at the instant of the event before it (`daily::advance_timed`), so
    // it gets the time of this action, not of an unrelated earlier event; and an arrival at the end of the
    // action does not come before its start.
    events.insert(0, SimEvent::Action { n, actor: req.actor, verb: req.verb.clone(), key: req.key.clone(), done: ok, code: out_verdict.code.as_ref().map(|c| c.as_str().to_string()), cost: cost.clone(), degree, start, end, forced: req.forced });
    (Outcome { done: ok, n, verdict: out_verdict, check, degree, cost, effects, event: SimpleValue::NULL, seq: None }, events)
}

#[allow(clippy::too_many_arguments)]
fn household(st: &mut WorldState, or: &WorldOracles, pid: PersonId, req: &ActionRequest, j: &Judged, degree: Option<Degree>, target: Option<PersonId>, start: Instant) -> Done {
    let Some(plan) = j.plan.as_ref() else { return Done::fail("args.value") };
    let Some(p) = st.people.get(pid) else { return Done::fail("no_such") };
    if plan.needs_target {
        match target {
            Some(t) if t != pid && st.people.get(t).is_some_and(|x| x.core.alive) => {}
            _ => return Done::fail("no_such"),
        }
    }
    // The household purse (integration v2, life:WB-02): a member uses its own goods and cash first,
    // then the head's.
    let pooled = crate::household::pooled_econ(st, pid).unwrap_or_else(|| p.econ.clone());
    let out = match verbs::finish_verb(plan, degree.map(|d| d.value()), &pooled.stock) {
        Ok(o) => o,
        Err(e) => return Done::fail(&e.to_string()),
    };
    let rent = req.verb.as_str() == verbs::verb::PAY_RENT;
    let payee = if rent { p.econ.home.as_ref().map(|h| h.landlord).unwrap_or(Party::World) } else { Party::World };
    let mut fx = crate::household::pay_from_purse(st, pid, verbs::outcome_effects(pid, plan, &out, Party::World, payee));
    // The pipeline adds one Time effect for every action.
    fx.retain(|e| !matches!(e, Effect::Time { .. }));
    let mut post = Vec::new();
    if req.verb.as_str() == verbs::verb::WASH {
        fx.push(Effect::Need { who: pid, need: we_contracts::scales::NeedKey::Hygiene, delta: 1 });
    }
    if req.verb.as_str() == verbs::verb::TALK {
        fx.push(Effect::Need { who: pid, need: we_contracts::scales::NeedKey::Social, delta: 1 });
        if let Some(t) = target {
            // Verb rule of ties (w1 3.13): both sides shift, rate-limited per gap; applied and
            // logged after the batch (`Post::Talk`).
            post.push(Post::Talk(t));
        }
    }
    let day = st.clock_of(pid).local(start).day;
    if rent && out.money.0 > 0 {
        post.push(Post::RentPaid(day));
    }
    if req.verb.as_str() == verbs::verb::SLEEP && out.started {
        post.push(Post::Sleep(day));
    }
    let _ = or;
    let mut d = Done::ok(fx, Span::minutes(i64::from(out.minutes)));
    d.post = post;
    d.things = out.uses.iter().map(|(g, _)| g.clone()).collect();
    d.money = out.money;
    d
}

/// Applies the post-batch state changes of an action at `at` and reports them.
fn apply_posts(st: &mut WorldState, or: &WorldOracles, pid: PersonId, posts: &[Post], at: Instant) -> Vec<SimEvent> {
    use we_mind::events::{MindEvent, SkillGained, TieChanged};
    let mut out = Vec::new();
    for p in posts {
        match p {
            Post::Talk(t) => {
                // Kin start from their kin base, not from 0 (s07 ties, w1 3.18; integration v2, F12).
                let bases = crate::kin::pair_bases(st, pid, *t);
                for change in st.ties.talk(pid, *t, at.minute().0, &bases, &or.mind.ties) {
                    out.push(SimEvent::Mind(MindEvent::TieChanged(TieChanged { change, cause: verbs::verb::TALK.to_string() })));
                }
            }
            Post::RentPaid(day) => {
                if let Some(h) = st.people.get_mut(pid).and_then(|p| p.econ.home.as_mut()) {
                    h.paid_to = we_core::time::LocalDay(h.paid_to.0.max(day.0 - we_mind::person::money::MONTH_DAYS) + we_mind::person::money::MONTH_DAYS);
                }
            }
            Post::Sleep(day) => {
                let seed = st.seed;
                let Some(person) = st.people.get_mut(pid) else { continue };
                let years = person.econ.job.as_ref().and_then(|j| j.years);
                let sheet = match we_mind::mind::skills::skill_sheet(seed, pid, person.core.occupation.as_deref(), years, &person.mind.learned) {
                    Ok(s) => s,
                    Err(e) => {
                        out.extend(st.gap("sim.action.sleep_growth", format!("{pid:?}:{e}")));
                        continue;
                    }
                };
                let dice = DiceSource::new(seed, DiceScope::Daily);
                let m = &mut person.mind;
                for (skill, gain) in we_mind::mind::skills::grow_on_sleep_keyed(&mut m.marks, &mut m.learned, &sheet, &dice, pid, *day) {
                    out.push(SimEvent::Mind(MindEvent::SkillGained(SkillGained { pid, skill, gain })));
                }
            }
        }
    }
    out
}

fn exchange(st: &WorldState, me: PersonId, other: Option<PersonId>, req: &ActionRequest, deal: &str) -> Done {
    let Some(other) = other.filter(|o| *o != me && st.people.get(*o).is_some_and(|p| p.core.alive)) else { return Done::fail("no_such") };
    // Both must stand in the same place when places are known (w1 3.29).
    let (pa, pb) = (st.whereabouts.place_of(ActorId::Person(me)), st.whereabouts.place_of(ActorId::Person(other)));
    if pa.is_some() && pb.is_some() && pa != pb {
        return Done::fail("not_here");
    }
    let qty = arg(req, "amount").and_then(|v| v.as_i64()).unwrap_or(1);
    if qty <= 0 || qty > i64::from(i32::MAX) {
        return Done::fail("args.amount");
    }
    let what = arg(req, "what").and_then(|v| v.as_str()).unwrap_or("money");
    let (a, b) = (Party::Person(me), Party::Person(other));
    let thing = |from: Party, to: Party| -> Option<Effect> {
        if what == "money" { Some(Effect::Money { from, to, amount: Money(qty) }) } else { GoodId::new(what).ok().map(|good| Effect::Thing { from, to, good, count: qty as i32 }) }
    };
    let fx = match deal {
        "gift" => thing(a, b).map(|e| vec![e]),
        "sell" | "buy" => match arg(req, "price").and_then(|v| v.as_i64()) {
            Some(price) if price > 0 && what != "money" => {
                let (seller, buyer) = if deal == "sell" { (a, b) } else { (b, a) };
                thing(seller, buyer).map(|t| vec![Effect::Money { from: buyer, to: seller, amount: Money(price) }, t])
            }
            _ => return Done::fail("price_not_named"),
        },
        _ => None,
    };
    match fx {
        Some(fx) => Done::ok(fx, Span::minutes(1)),
        None => Done::fail("args.what"),
    }
}

/// \[NEW\] Walking speed, m/s, that his own body (age, wounds, effort, carried gear) gives `pid` at `at` on
/// level open ground, nothing outside read. He sets out on his feet, also when he lies now. 0 = his legs
/// carry him nowhere; None = no such person, or one without a body.
fn level_ms(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<f64> {
    let body = st.people.get(pid)?.body.as_ref()?;
    let mover = MoverView { lying: false, ..body.mover_view(crate::gear::gear_kg(st, pid), &st.step_ctx(pid, at), &or.body) };
    Some(speed_ms(&mover, Gait::Walk, &MoveEnv::default(), &or.body))
}

/// Minutes of a journey of `km` on foot at `ms` > 0 (w1 3.5.5: the walker's own speed and the share of the
/// day he walks). The slopes and the weather of a way of many days are not known, so they do not count.
fn trip_minutes(km: f64, ms: f64) -> i64 {
    (km * 1000.0 / (ms * 60.0 * TRAVEL_DAY_SHARE)).ceil().min(9.0e15) as i64
}

/// \[NEW\] Does nobody know the road between two different places of the person's site: no roads known, or no
/// route for a sound walker either? Nothing outside is read.
fn road_unknown(st: &WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId) -> bool {
    let sound = WalkPace { outdoors_ms: 1.0, indoors_ms: 1.0 };
    let known = or.roads.as_ref().zip(st.people.get(pid)).and_then(|(roads, p)| roads.road_minutes(p.core.site, from, to, &sound));
    from != to && !known.is_some_and(f64::is_finite)
}

/// \[NEW\] Is it the body that keeps `pid` from walking to `to` when he sets out at `at` (a leg that
/// carries nothing: speed 0, s09 3.5 "cannot walk")? An unknown road is no obstacle (0 minutes, w1 3.14),
/// except to a body that walks nowhere, neither outside nor on a floor. False when he is there already
/// and when his place or his speed is unknown.
fn cannot_walk(st: &WorldState, or: &WorldOracles, pid: PersonId, to: we_core::id::PlaceId, at: Instant) -> bool {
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
fn walk(st: &mut WorldState, or: &WorldOracles, pid: PersonId, from: we_core::id::PlaceId, to: we_core::id::PlaceId, at: Instant) -> (Span, Vec<SimEvent>) {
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

/// Where an NPC's daily verb takes it (w1 3.14 commute): its workplace for `work` when it is elsewhere;
/// home from the workplace for any other verb but drink and talk, and but `flee` and "go to place",
/// which walk their own road from where the person stands. None = it stays where it is (or it is
/// not an NPC, has no such place, or is not placed: travellers are not moved).
pub fn commute_target(st: &WorldState, pid: PersonId, verb: &str) -> Option<we_core::id::PlaceId> {
    use we_mind::person::verbs::verb;
    let p = st.people.get(pid)?;
    if p.control != ControlKind::Npc || p.scene_held.is_some() || p.ext.squad.is_some() {
        return None;
    }
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    if verb == verb::WORK {
        return work.filter(|w| *w != here);
    }
    if verb == verb::DRINK || verb == verb::TALK || verb == FLEE || verb == GO_TO_PLACE {
        return None;
    }
    let home = p.ext.home?;
    (work == Some(here) && home != here).then_some(home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracles::{RoadOracle, WeatherOracle, WeatherSample};
    use crate::tests::{oracles, req, site_a, site_b, with_args, world};
    use std::sync::atomic::{AtomicU32, Ordering};
    use we_body::types::Wound;
    use we_contracts::effect::Location;
    use we_contracts::scales::WoundKind;
    use we_core::id::{PlaceId, WoundId};
    use we_core::scale::BodyPart;
    use we_mind::person::work::{Shift, WeekMask};

    const HOME: PlaceId = PlaceId(91);
    const WORK: PlaceId = PlaceId(92);
    const MARKET: PlaceId = PlaceId(93);

    /// 600 m of street between any two places; nobody arrives without a speed.
    struct Street;
    impl RoadOracle for Street {
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, pace: &WalkPace) -> Option<f64> {
            (pace.outdoors_ms > 0.0).then(|| 600.0 / pace.outdoors_ms / 60.0)
        }
    }

    /// The postman of the shared world with a home and a workplace, on shift now, standing at `here`.
    fn postman(or: &WorldOracles, here: PlaceId) -> (WorldState, PersonId) {
        let (mut st, ids) = world(91, or);
        let me = ids[2];
        let local = st.clock_of(me).local(st.now);
        let p = st.people.get_mut(me).expect("postman");
        p.ext.home = Some(HOME);
        let job = p.econ.job.as_mut().expect("a postman has a job");
        job.place = Some(WORK);
        job.workdays = WeekMask(0x7f);
        job.shift = Shift::new(local.minute, local.minute + local.day_minutes / 3, local.day_minutes);
        let now = st.now;
        let to = Effect::Move { who: ActorId::Person(me), to: Location { place: here, pos: None } };
        apply_effects(&mut st, or, &[to], None, now).expect("move");
        (st, me)
    }

    /// The same world with a leg that carries nothing: a wound of severity 5, or a tourniquet.
    fn lamed(st: &WorldState, me: PersonId) -> [WorldState; 2] {
        let leg = |severity: u8, tourniquet_s: Option<f64>| {
            let mut st = st.clone();
            let mut w = Wound::new(WoundId(1), BodyPart::LeftLeg, WoundKind::Cut, severity, 0.0, st.now);
            w.tourniquet_s = tourniquet_s;
            st.people.get_mut(me).and_then(|p| p.body.as_mut()).expect("body").wounds.push(w);
            st
        };
        [leg(5, None), leg(2, Some(60.0))]
    }

    fn place_of(st: &WorldState, who: PersonId) -> Option<PlaceId> {
        st.whereabouts.place_of(ActorId::Person(who))
    }

    fn with_roads() -> WorldOracles {
        let mut or = oracles(false);
        or.roads = Some(std::sync::Arc::new(Street));
        or
    }

    #[test]
    fn whoever_cannot_walk_does_not_flee() {
        // Without known roads too: the healthy flee in 0 minutes (unknown road), the lame stay.
        for (or, known) in [(with_roads(), true), (oracles(false), false)] {
            let (st, me) = postman(&or, MARKET);
            for mut hurt in lamed(&st, me) {
                let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &req(me, FLEE), None);
                assert!(!out.done && out.n == 0, "{out:?}");
                assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
                assert_eq!(place_of(&hurt, me), Some(MARKET));
            }
            let mut well = st;
            let (out, _) = run(&mut well, &or, &mut NoExecutor, &req(me, FLEE), None);
            assert!(out.done, "{out:?}");
            assert_eq!(out.cost.minutes > 1, known, "{:?}", out.cost);
            assert_eq!(place_of(&well, me), Some(HOME));
        }
    }

    fn go_to(me: PersonId, place: PlaceId) -> ActionRequest {
        ActionRequest { target: Some(TargetRef::Place(place)), ..req(me, GO_TO_PLACE) }
    }

    #[test]
    fn whoever_cannot_walk_does_not_go_to_a_place() {
        for (or, known) in [(with_roads(), true), (oracles(false), false)] {
            let (st, me) = postman(&or, HOME);
            for mut hurt in lamed(&st, me) {
                let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &go_to(me, MARKET), None);
                assert!(!out.done && out.n == 0, "{out:?}");
                assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
                assert_eq!(place_of(&hurt, me), Some(HOME));
            }
            let mut well = st;
            let now = well.now;
            let road = crate::agents::road_between(&well, &or, me, HOME, MARKET, now);
            assert_eq!(road > 0, known);
            let (out, _) = run(&mut well, &or, &mut NoExecutor, &go_to(me, MARKET), Some(now));
            assert!(out.done, "{out:?}");
            assert_eq!(out.cost.minutes, road, "the road at his own pace");
            assert_eq!(place_of(&well, me), Some(MARKET));
        }
    }

    /// DECISIONS.md 26: an unknown road takes 0 minutes in daily life, and the world says so, once.
    #[test]
    fn a_walk_over_an_unknown_road_is_told_once() {
        /// Roads that lead nowhere.
        struct NoRoute;
        impl RoadOracle for NoRoute {
            fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
                None
            }
        }
        let want = format!("{ROAD_GAP}:{ROAD_ABOUT}");
        let told = |ev: &[SimEvent]| ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if *code == want)).count();
        let mut nowhere = oracles(false);
        nowhere.roads = Some(std::sync::Arc::new(NoRoute));
        for (or, gaps) in [(oracles(false), 1), (nowhere, 1), (with_roads(), 0)] {
            // A flight, a walk, a commute to work and one home from it.
            for (here, verb, to) in [(MARKET, FLEE, HOME), (HOME, GO_TO_PLACE, MARKET), (HOME, verbs::verb::WORK, WORK), (WORK, verbs::verb::REST, HOME)] {
                let (mut st, me) = postman(&or, here);
                let request = if verb == GO_TO_PLACE { go_to(me, to) } else { req(me, verb) };
                let (out, ev) = run(&mut st, &or, &mut NoExecutor, &request, None);
                assert!(out.done, "{verb}: {out:?}");
                assert_eq!(place_of(&st, me), Some(to), "{verb}");
                assert_eq!(told(&ev), gaps, "{verb}: {ev:?}");
                assert_eq!(st.gaps.seen().filter(|(c, _)| c.as_str() == ROAD_GAP).count(), gaps, "{verb}");
                // The next walk does not tell it again.
                let (again, ev) = run(&mut st, &or, &mut NoExecutor, &go_to(me, if to == MARKET { HOME } else { MARKET }), None);
                assert!(again.done, "{verb}: {again:?}");
                assert_eq!(told(&ev), 0, "{verb}: {ev:?}");
            }
            // Whoever stays has walked no road.
            let (st, me) = postman(&or, MARKET);
            for mut hurt in lamed(&st, me) {
                let (_, ev) = run(&mut hurt, &or, &mut NoExecutor, &req(me, FLEE), None);
                assert_eq!(told(&ev), 0, "{ev:?}");
            }
        }
    }

    /// The longest walk of the catalogue follows the body too: no legs, no journey, and the slower the
    /// walker the longer it takes (w1 3.5.5).
    #[test]
    fn whoever_cannot_walk_does_not_travel() {
        let or = oracles(false);
        let trip = |who: PersonId| with_args(req(who, "travel"), serde_json::json!({"cell": site_b().cell.0, "nth": site_b().nth}));
        let (st, me) = postman(&or, MARKET);
        for mut hurt in lamed(&st, me) {
            let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &trip(me), None);
            assert!(!out.done && out.n == 0, "{out:?}");
            assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
            assert_eq!(hurt.people.get(me).expect("me").core.site, site_a());
            assert_eq!(place_of(&hurt, me), Some(MARKET));
        }
        let old = st.people.iter().find(|(_, p)| p.core.site == site_a() && p.core.age_years(st.now) > 60.0).map(|(id, _)| id).expect("an old neighbour");
        let km = site_km(&st, &or, site_a(), site_b()).expect("a distance");
        let [mine, slower] = [me, old].map(|who| {
            let mut st = st.clone();
            let ms = level_ms(&st, &or, who, st.now).expect("a body");
            let now = st.now;
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &trip(who), Some(now));
            assert!(out.done, "{out:?}");
            assert_eq!(st.people.get(who).expect("person").core.site, site_b());
            assert_eq!(i64::from(out.cost.minutes), trip_minutes(km, ms));
            out.cost.minutes
        });
        assert!(slower > mine, "{slower} > {mine}");
    }

    /// The walk starts where the person stands: no free commute home from the workplace comes first.
    #[test]
    fn going_to_a_place_from_work_takes_its_own_road() {
        let or = with_roads();
        for to in [HOME, MARKET] {
            let (mut st, me) = postman(&or, WORK);
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &go_to(me, to), None);
            assert!(out.done && out.cost.minutes > 1, "{out:?}");
            let arrived: Vec<PlaceId> = ev.iter().filter_map(|e| match e {
                SimEvent::Arrived { place, .. } => Some(*place),
                _ => None,
            }).collect();
            assert_eq!(arrived, [to]);
            assert_eq!(place_of(&st, me), Some(to));
        }
    }

    /// Warm rain at every place and time.
    struct Rain;
    impl WeatherOracle for Rain {
        fn at(&self, _: f64, _: f64, _: Instant) -> Option<WeatherSample> {
            Some(WeatherSample { air_c: 10.0, rh: 0.8, wind_m_s: 1.0, cloud: 0.9, precip_mm_h: 4.0, snow_mm_h: 0.0 })
        }
    }

    /// The undecided mud of a flight is logged at the minute he set out, however the advance is cut:
    /// not at the start of the slice, and not at his arrival.
    #[test]
    fn the_mud_gap_of_a_flight_has_the_time_of_the_flight() {
        let mut or = with_roads();
        or.weather = Some(std::sync::Arc::new(Rain));
        let mud = format!("{}:{}", crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT);
        // One call; a cut before the flight; a cut while he is on the road.
        for steps in [&[120][..], &[10, 110], &[23, 97]] {
            let (mut st, me) = postman(&or, MARKET);
            let flight = st.now.saturating_add(Span::minutes(20));
            // Only he acts, and only out of fear.
            let everybody: Vec<PersonId> = st.people.iter().map(|(id, _)| id).collect();
            for id in everybody {
                let p = st.people.get_mut(id).expect("person");
                p.plan.busy_until = flight.minute().0 + if id == me { 0 } else { 10_000 };
            }
            let p = st.people.get_mut(me).expect("me");
            p.econ.job = None;
            p.mind.fear = we_mind::mind::morale::FearAnchor { m: flight.minute().0, v: 100.0 };
            let mut log = Vec::new();
            for m in steps {
                let until = st.now.saturating_add(Span::minutes(*m));
                log.extend(crate::daily::advance_timed(&mut st, &or, &mut NoExecutor, until).expect("advance"));
            }
            let fled: Vec<(Instant, Instant, Instant)> = log
                .iter()
                .filter_map(|(t, e)| match e {
                    SimEvent::Action { actor, verb, done: true, start, end, .. } if *actor == ActorId::Person(me) && verb.as_str() == FLEE => Some((*t, *start, *end)),
                    _ => None,
                })
                .collect();
            let [(logged, start, end)] = fled[..] else { panic!("{steps:?}: one flight, not {fled:?}") };
            assert_eq!((logged, start), (flight, flight), "{steps:?}");
            assert!(end > flight.saturating_add(Span::minutes(3)), "the last cut finds him on the road: {end:?}");
            let told: Vec<Instant> = log.iter().filter(|(_, e)| matches!(e, SimEvent::Gap { code } if *code == mud)).map(|(t, _)| *t).collect();
            assert_eq!(told, [flight], "{steps:?}");
        }
    }

    /// s01 3.9: a walk in the rain tells the undecided mud when its road crosses open ground, and only then.
    #[test]
    fn a_walk_tells_the_undecided_mud_of_open_ground_only() {
        /// 60 m of floor between any two places.
        struct Corridor;
        impl RoadOracle for Corridor {
            fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, pace: &WalkPace) -> Option<f64> {
                (pace.indoors_ms > 0.0).then(|| 60.0 / pace.indoors_ms / 60.0)
            }
        }
        let want = format!("{}:{}", crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT);
        let roads: [(std::sync::Arc<dyn RoadOracle>, usize); 2] = [(std::sync::Arc::new(Street), 1), (std::sync::Arc::new(Corridor), 0)];
        for (road, told) in roads {
            let mut or = oracles(false);
            or.roads = Some(road);
            let (st, me) = postman(&or, MARKET);
            or.weather = Some(std::sync::Arc::new(Rain));
            for request in [go_to(me, HOME), req(me, FLEE)] {
                let mut st = st.clone();
                let (out, ev) = run(&mut st, &or, &mut NoExecutor, &request, None);
                assert!(out.done && out.cost.minutes > 0, "{out:?}");
                let gaps = ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if *code == want)).count();
                assert_eq!(gaps, told, "{:?}: {ev:?}", request.verb);
            }
        }
    }

    #[test]
    fn whoever_cannot_walk_does_not_commute_to_work() {
        let or = with_roads();
        let (st, me) = postman(&or, HOME);
        for mut hurt in lamed(&st, me) {
            let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &req(me, verbs::verb::WORK), None);
            assert!(!out.done && out.n == 0, "{out:?}");
            assert_eq!(out.code().map(|c| c.as_str()), Some("body.impossible"));
            assert_eq!(place_of(&hurt, me), Some(HOME));
            assert_eq!(hurt.people.get(me).expect("me").ext.arrived_work, None, "no attendance without an arrival");
        }
        let mut well = st;
        assert!(run(&mut well, &or, &mut NoExecutor, &req(me, verbs::verb::WORK), None).0.done);
        assert_eq!(place_of(&well, me), Some(WORK));
    }

    /// `Rain` that counts how often it is asked.
    struct Counted(AtomicU32);
    impl WeatherOracle for Counted {
        fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Rain.at(lat, lon, at)
        }
    }

    /// The minutes of a walk and the undecided mud on it come from one reading of the outside.
    #[test]
    fn a_walk_reads_the_outside_once() {
        let mut or = with_roads();
        let (mut st, me) = postman(&or, HOME);
        let sky = std::sync::Arc::new(Counted(AtomicU32::new(0)));
        or.weather = Some(sky.clone());
        let (site, now) = (st.people.get(me).expect("me").core.site, st.now);
        crate::sky::outside_body_env(&st, &or, site, now);
        let once = sky.0.swap(0, Ordering::Relaxed);
        assert!(once > 0);
        let (road, told) = walk(&mut st, &or, me, HOME, MARKET, now);
        assert!(road > Span::minutes(0) && told.len() == 1, "{road:?}, {told:?}");
        assert_eq!(sky.0.load(Ordering::Relaxed), once);
    }

    /// Everybody's shift asks whether he can walk to it: the weather outside is read only for a leg that
    /// does not carry him, and for nobody else.
    #[test]
    fn the_weather_is_not_read_for_who_can_walk() {
        let mut or = with_roads();
        let (st, me) = postman(&or, HOME);
        let sky = std::sync::Arc::new(Counted(AtomicU32::new(0)));
        or.weather = Some(sky.clone());
        assert!(!cannot_walk(&st, &or, me, WORK, st.now));
        assert_eq!(sky.0.load(Ordering::Relaxed), 0);
        for hurt in lamed(&st, me) {
            assert!(cannot_walk(&hurt, &or, me, WORK, hurt.now));
        }
        // A configured walking speed of 0 on ice may stop a sound walker: the road is asked.
        or.body.cfg.ice_speed.walk = 0.0;
        let before = sky.0.load(Ordering::Relaxed);
        assert!(!cannot_walk(&st, &or, me, WORK, st.now), "no ice in warm rain");
        assert!(sky.0.load(Ordering::Relaxed) > before);
    }

    #[test]
    fn whoever_cannot_walk_home_from_work_rests_there() {
        let or = with_roads();
        let (st, me) = postman(&or, WORK);
        for mut hurt in lamed(&st, me) {
            let (out, _) = run(&mut hurt, &or, &mut NoExecutor, &req(me, verbs::verb::REST), None);
            assert!(out.done, "{out:?}");
            assert_eq!(place_of(&hurt, me), Some(WORK));
        }
        let mut well = st;
        assert!(run(&mut well, &or, &mut NoExecutor, &req(me, verbs::verb::REST), None).0.done);
        assert_eq!(place_of(&well, me), Some(HOME));
    }
}
