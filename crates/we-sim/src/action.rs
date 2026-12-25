//! World-level action pipeline (w1 3.7, 8.7): static catalogue, typed refusal codes, pure
//! `decide`, and `run` = judge -> number -> roll -> handler -> effects -> one event.
//! Every action has a duration and an actor-local start time; nothing here moves the world
//! clock (w1 8.1).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, WorldState};
use we_checks::{Actor, CheckCtx, Condition, DiceScope, DiceSource, RollKey};
use we_contracts::actions::{ActionRequest, CheckSpec, CodeKey, Cost, Outcome, TargetRef, Verdict, KEY_REPEAT};
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::{GoodId, VerbKey};
use we_contracts::simple::SimpleValue;
use we_contracts::world_acts::{ActTargetKind, HookResult};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_hazards::local as hz;
use we_mind::person::verbs::{self, OpenCtx, ResourceLaw, VerbArgs, VerbPlan};
use we_mind::EffectSource;

/// Remembered idempotency keys (w1 3.7.1 `KEEP_KEYS`).
pub const KEEP_KEYS: usize = 256;
/// Walking speed on land for settlement-to-settlement travel, m/min (s10 `SPEED.land`).
pub const TRAVEL_M_MIN: f64 = 70.0;
/// Share of the day spent walking on a journey (w1 3.5.5 reference: eight hours a day).
pub const TRAVEL_DAY_SHARE: f64 = 1.0 / 3.0;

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
    /// \[NEW\] Run from fear (s07 8.5, the Flee role's step): home from wherever the person stands,
    /// to the kin that took it in when the home is lost, or out into the open (`flee_target`).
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

/// Where a person flees to at `at`: its shelter (`roof_of`), when it stands somewhere else
/// (integration v2, F4). Nobody runs into a house a hazard has just destroyed: who has no roof
/// left runs out into the nearest place in the open (`RoadOracle::nearest_outdoor`), and comes in
/// again by `way_home`. Who stands in the open already, or never had a home place, stays where it is.
pub fn flee_target(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<PlaceId> {
    let p = st.people.get(pid)?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    match roof_of(st, pid, at) {
        Some(roof) => Some(roof).filter(|h| *h != here),
        None => {
            p.ext.home?;
            or.roads.as_ref()?.nearest_outdoor(pid, p.core.site, here)
        }
    }
}

/// The roof a person has at `at`: its own home when that gives shelter (`shelter_of`), else the home
/// of the people it moved in with. `homes::assign` moves a displaced person to a new address at
/// once; the place of that address is known from whoever already lives there.
fn roof_of(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    shelter_of(st, pid, at).or_else(|| {
        let p = st.people.get(pid)?;
        let address = p.ext.address.as_ref()?;
        crate::homes::residents_of(st, p.core.site, address).into_iter().filter(|o| *o != pid).find_map(|o| shelter_of(st, o, at))
    })
}

/// The home place of a person when it still gives shelter at `at`. It does not when the hazard
/// ledger of the site has the place burning or uninhabitable (`DISPLACE_LEVEL`), nor when it is the
/// home the person has lost (`Displaced.home`): losing a home changes `ext.address` at once, but
/// `ext.home` names the lost place until the place graph is rebuilt (we-world `refresh_places`,
/// once per standard day). The damage of a household fire is kept by address, not by place, so
/// this second rule is what covers it. A child born before that rebuild gets the lost place as its
/// `ext.home` and the record of the loss with it (`vital::births`), so nobody finds the lost home
/// through the child.
fn shelter_of(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    let p = st.people.get(pid)?;
    let home = p.ext.home?;
    let s = st.sites.get(p.core.site)?;
    let lost = p.ext.displaced.as_ref().is_some_and(|d| d.home == Some(home));
    let ruined = hz::damage_of(&s.hazards, home).is_some_and(|d| d.level >= hz::DISPLACE_LEVEL);
    (!lost && !ruined && !hz::burning_at(&s.hazards, home, s.ledger_minute(st.epoch, at))).then_some(home)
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
    CatalogEntry { target_kind: Some(ActTargetKind::Place), ..e("go_to_place", Handler::GoPlace) },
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
    /// Physics says the check is impossible.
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
    }
    if entry.handler == Handler::Flee && flee_target(st, or, pid, start).is_none() {
        f.trip = Some(RefusalCode::PlaceUnknown);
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
    // Daily commute (w1 3.14): an NPC walks to its workplace for a shift of work and home for the
    // household verbs done there (`commute_target`). The queue runs the request at `pm + road`
    // (`agents::role_road_minutes`, the agency's `DailyWorld::road_minutes`), so `start` is the
    // arrival. Arriving at the workplace is the attendance record.
    let mut commute_events = Vec::new();
    if let Some(to) = commute_target(st, pid, req.verb.as_str(), start) {
        let mv = [Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: to, pos: None } }];
        match apply_effects(st, or, &mv, None, start) {
            Ok(ev) => commute_events = ev,
            Err(e) => commute_events.extend(st.gap("sim.action.commute", format!("{pid:?}:{e}"))),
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
        Handler::Travel => match target_site(req).and_then(|t| site_km(st, or, st.people.get(pid).map(|p| p.core.site)?, t).map(|km| (t, km))) {
            Some((t, km)) => {
                let minutes = (km * 1000.0 / (TRAVEL_M_MIN * TRAVEL_DAY_SHARE)).ceil().min(9.0e15) as i64;
                st.whereabouts.remove(ActorId::Person(pid));
                if let Some(p) = st.people.get_mut(pid) {
                    p.core.site = t;
                    // The dwelling stays behind, and the record of a lost one with it: both name places
                    // of the old site (`homes::lost_addresses` reads the record at the present site). A
                    // ruin there is kept by the `wide.damage` row of that site.
                    p.ext.address = None;
                    p.ext.home = None;
                    p.ext.displaced = None;
                }
                let lod = st.sites.get(t).map(|s| s.lod);
                if let Some(l) = lod {
                    st.lod.insert(pid, l);
                }
                Done::ok(Vec::new(), Span::minutes(minutes))
            }
            None => Done::fail("place.unknown"),
        },
        Handler::GoPlace => match &req.target {
            Some(TargetRef::Place(place)) => {
                if st.whereabouts.place_of(ActorId::Person(pid)) == Some(*place) {
                    Done::fail("already_here")
                } else {
                    let road = arg(req, "road_min").and_then(|v| v.as_i64()).unwrap_or(0).max(0);
                    Done::ok(vec![Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: *place, pos: None } }], Span::minutes(road))
                }
            }
            _ => Done::fail("no_such_place"),
        },
        Handler::Meet => match target_person {
            Some(t) if st.people.get(t).is_some_and(|p| p.core.alive) => Done::ok(vec![Effect::Known { who: pid, whom: t }, Effect::Known { who: t, whom: pid }], Span::minutes(1)),
            _ => Done::fail("no_such"),
        },
        Handler::Household => household(st, or, pid, req, &j, degree, target_person, start),
        Handler::ContestAfter => contest_after(st, or, n, entry, req, &j),
        Handler::Flee => match (flee_target(st, or, pid, start), st.whereabouts.place_of(ActorId::Person(pid))) {
            (Some(home), Some(here)) => {
                let road = crate::agents::road_between(st, or, pid, here, home);
                Done::ok(vec![Effect::Move { who: req.actor, to: we_contracts::effect::Location { place: home, pos: None } }], Span::minutes(i64::from(road)))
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
    let mut events = commute_events;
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
    events.push(SimEvent::Action { n, actor: req.actor, verb: req.verb.clone(), key: req.key.clone(), done: ok, code: out_verdict.code.as_ref().map(|c| c.as_str().to_string()), cost: cost.clone(), degree, start, end, forced: req.forced });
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

/// Whether the daily round may move a person: an NPC no scene and no squad holds.
fn goes_about(p: &crate::state::Person) -> bool {
    p.control == ControlKind::Npc && p.scene_held.is_none() && p.ext.squad.is_none()
}

/// Where an NPC's daily verb takes it when it starts at `at` (w1 3.14 commute): its workplace for
/// `work` when it is elsewhere; home (`way_home`) for the other household verbs but drink and talk,
/// and from the workplace for any verb but those and flee. None = it stays where it is (or it is
/// not an NPC, has no such place, or is not placed: travellers are not moved).
pub fn commute_target(st: &WorldState, pid: PersonId, verb: &str, at: Instant) -> Option<PlaceId> {
    use we_mind::person::verbs::verb;
    let p = st.people.get(pid).filter(|p| goes_about(p))?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    let work = p.econ.job.as_ref().and_then(|j| j.place);
    if verb == verb::WORK {
        return work.filter(|w| *w != here);
    }
    if verb == verb::DRINK || verb == verb::TALK || verb == FLEE {
        return None;
    }
    if work != Some(here) && entry(verb).is_none_or(|e| e.handler != Handler::Household) {
        return None;
    }
    way_home(st, pid, at)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, req, site_a, world};
    use std::sync::Arc;
    use we_contracts::effect::Location;
    use we_core::time::LocalDay;

    const STREET: PlaceId = PlaceId(80);
    /// Minutes of every walk of `OneStreet`.
    const WALK: u32 = 5;

    /// The roads of a one-street site: every other place is a building with its door on `STREET`.
    struct OneStreet;
    impl crate::oracles::RoadOracle for OneStreet {
        fn road_minutes(&self, _: PersonId, _: SiteId, _: PlaceId, _: PlaceId) -> Option<f64> {
            Some(f64::from(WALK))
        }
        fn nearest_outdoor(&self, _: PersonId, _: SiteId, from: PlaceId) -> Option<PlaceId> {
            (from != STREET).then_some(STREET)
        }
    }

    fn street_oracles() -> WorldOracles {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(OneStreet));
        or
    }

    fn put(st: &mut WorldState, or: &WorldOracles, pid: PersonId, place: PlaceId) {
        let now = st.now;
        apply_effects(st, or, &[Effect::Move { who: ActorId::Person(pid), to: Location { place, pos: None } }], None, now).expect("move");
    }

    /// A world with one home place per address at site a and everybody of the site on the street.
    fn on_the_street(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
        let (mut st, mut ids) = world(seed, or);
        // the household of the head (first), in creation order
        ids.retain(|p| st.people.get(*p).is_some_and(|p| p.core.site == site_a()));
        let addr = |st: &WorldState, p: PersonId| st.people.get(p).and_then(|p| p.ext.address.clone()).expect("address");
        let mut addrs: Vec<_> = ids.iter().map(|p| addr(&st, *p)).collect();
        addrs.sort();
        addrs.dedup();
        for pid in &ids {
            let n = addrs.binary_search(&addr(&st, *pid)).expect("listed") as u64;
            st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + n));
            put(&mut st, or, *pid, STREET);
        }
        (st, ids)
    }

    fn today(st: &WorldState) -> LocalDay {
        st.sites.get(site_a()).expect("site").clock(st.epoch).local(st.now).day
    }

    fn home(st: &WorldState, pid: PersonId) -> PlaceId {
        st.people.get(pid).and_then(|p| p.ext.home).expect("home")
    }

    fn here(st: &WorldState, pid: PersonId) -> Option<PlaceId> {
        st.whereabouts.place_of(ActorId::Person(pid))
    }

    /// Review pass 1: a home the hazard ledger has in ruins or on fire is no place to flee to.
    #[test]
    fn nobody_flees_into_a_ruined_or_burning_home() {
        let or = oracles(false);
        let (mut st, ids) = on_the_street(29, &or);
        // the head lives alone at its address
        let me = ids[0];
        let (h, now, day) = (home(&st, me), st.now, today(&st));
        assert_eq!(flee_target(&st, &or, me, now), Some(h), "an intact home");
        let damage = |level: u8| hz::PlaceDamage { level, cause: hz::HazardCause::Quake, day: day.0 };
        let set = |st: &mut WorldState, level: u8| st.sites.get_mut(site_a()).expect("site").hazards.damage.insert(h, damage(level));
        set(&mut st, hz::DISPLACE_LEVEL - 1);
        assert_eq!(flee_target(&st, &or, me, now), Some(h), "damaged but habitable");
        set(&mut st, 4);
        assert_eq!(flee_target(&st, &or, me, now), None, "collapsed");
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
        assert!(!out.done);
        assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some(RefusalCode::PlaceUnknown.code()));
        assert_eq!(here(&st, me), Some(STREET), "stays in the open");
        // on fire for ten more minutes
        let until = st.sites.get(site_a()).expect("site").ledger_minute(st.epoch, now) + 10;
        let ledger = &mut st.sites.get_mut(site_a()).expect("site").hazards;
        ledger.damage.clear();
        ledger.burning.insert(h, hz::BurningPlace { fuel: we_hazards::physics::sky::Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: day.0, until });
        assert_eq!(flee_target(&st, &or, me, now), None, "burning");
        assert_eq!(flee_target(&st, &or, me, now.saturating_add(Span::minutes(11))), Some(h), "the fire is out");
    }

    /// Review pass 1: a household fire changes the address at once but `ext.home` only when the place
    /// graph is rebuilt; until then the survivors do not run into the burnt house.
    #[test]
    fn nobody_flees_into_the_house_that_burnt_in_the_daily_pass() {
        let or = oracles(false);
        let (mut st, ids) = on_the_street(43, &or);
        let (now, day) = (st.now, today(&st));
        crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
        let alive: Vec<PersonId> = ids.into_iter().filter(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).collect();
        assert!(!alive.is_empty());
        for me in &alive {
            assert_eq!(flee_target(&st, &or, *me, now), None, "{me:?}: every house of the site burnt");
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(*me, FLEE), Some(now));
            assert!(!out.done);
            assert_eq!(here(&st, *me), Some(STREET));
        }
    }

    /// Review pass 2: `Hazards` runs before `Vital` in the daily pass, so a child can be born at the
    /// midnight its mother's house burnt. It gets her new address and the burnt place as its home,
    /// and must not make that place a shelter for itself or for the people it lives with.
    #[test]
    fn a_child_born_at_the_midnight_of_the_fire_makes_the_burnt_house_no_shelter() {
        use we_contracts::scales::Sex;
        let or = street_oracles();
        let (mut base, ids) = on_the_street(43, &or);
        let (father, mother) = (ids[0], ids[1]);
        for (pid, sex, rel, head) in [(father, Sex::Male, crate::state::Relation::Head, None), (mother, Sex::Female, crate::state::Relation::Wife, Some(father))] {
            let core = &mut base.people.get_mut(pid).expect("p").core;
            (core.sex, core.relation, core.head) = (Some(sex), Some(rel), head);
        }
        let (now, from, burnt) = (base.now, today(&base).0, home(&base, mother));
        let p_day = crate::vital::BIRTHS_PER_WOMAN_YEAR * f64::from(base.sites.get(site_a()).expect("site").day_min) / we_core::time::MINUTES_PER_YEAR as f64;
        let dice = crate::det::stream(base.seed, crate::det::D_VITAL).sub(mother);
        // a day on which the mother draws a birth and both parents survive the fire
        let (mut st, day) = (from..from + 200_000)
            .filter(|d| dice.sub(*d).unit("birth") < p_day)
            .find_map(|d| {
                let mut st = base.clone();
                crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(d), now, 1.0);
                [father, mother].iter().all(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).then_some((st, LocalDay(d)))
            })
            .expect("a birth on the day of a fire");
        assert_eq!((home(&st, mother), way_home(&st, mother, now)), (burnt, None), "every house of the site burnt");
        let ev = crate::vital::births(&mut st, &or, site_a(), day, now);
        let child = ev.iter().find_map(|e| match e { SimEvent::PersonBorn { who, mother: m, .. } if *m == mother => Some(*who), _ => None }).expect("a birth");
        let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address.clone());
        assert!(address(child).is_some() && address(child) == address(mother), "the child lives at the new address");
        for pid in [mother, child] {
            put(&mut st, &or, pid, STREET);
            assert_eq!((flee_target(&st, &or, pid, now), way_home(&st, pid, now)), (None, None), "{pid:?} on the street");
            put(&mut st, &or, pid, burnt);
            assert_eq!((flee_target(&st, &or, pid, now), way_home(&st, pid, now)), (Some(STREET), None), "{pid:?} in the burnt house");
        }
        // the rebuilt graph names the place of the new address: the loss stands in nobody's way
        let new = PlaceId(950);
        for pid in [mother, child] {
            st.people.get_mut(pid).expect("p").ext.home = Some(new);
            assert_eq!(way_home(&st, pid, now), Some(new), "{pid:?}");
        }
    }

    /// Review pass 1: only the lost place is refused, not any home for a day. The place graph may be
    /// rebuilt at the very minute of the fire: the new home gives shelter from then on.
    #[test]
    fn the_new_home_is_a_shelter_as_soon_as_the_graph_names_it() {
        let or = street_oracles();
        let (mut st, ids) = on_the_street(43, &or);
        let (now, day) = (st.now, today(&st));
        crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
        let me = ids.into_iter().find(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).expect("a survivor");
        let (old, new) = (home(&st, me), PlaceId(950));
        put(&mut st, &or, me, old);
        assert_eq!(flee_target(&st, &or, me, now), Some(STREET), "out of the burnt house");
        // the rebuilt graph names the place of the new address
        st.people.get_mut(me).expect("me").ext.home = Some(new);
        assert_eq!(flee_target(&st, &or, me, now), Some(new));
        put(&mut st, &or, me, new);
        assert_eq!(flee_target(&st, &or, me, now), None, "nobody runs out of the intact new home");
    }

    /// Review pass 1: who never had a home place stays where it is, also when the street is near.
    #[test]
    fn nobody_without_a_home_place_runs_into_the_street() {
        let or = street_oracles();
        let (mut st, ids) = on_the_street(29, &or);
        // the head lives alone at its address: nobody else's home is its shelter
        let me = ids[0];
        let (h, now, day) = (home(&st, me), st.now, today(&st));
        put(&mut st, &or, me, PlaceId(81));
        st.sites.get_mut(site_a()).expect("site").hazards.damage.insert(h, hz::PlaceDamage { level: 4, cause: hz::HazardCause::Quake, day: day.0 });
        assert_eq!(flee_target(&st, &or, me, now), Some(STREET), "the home is in ruins");
        st.people.get_mut(me).expect("me").ext.home = None;
        assert_eq!(flee_target(&st, &or, me, now), None);
    }

    /// Review pass 1: what is done at home brings an NPC home from wherever it stands, and the road is
    /// paid; not into a burning home, and no other verb moves it.
    #[test]
    fn household_verbs_lead_home_from_the_street() {
        use we_mind::agency::schedule::Role;
        let or = street_oracles();
        let (mut st, ids) = on_the_street(29, &or);
        // the head lives alone at its address
        let me = ids[0];
        let (h, now, day) = (home(&st, me), st.now, today(&st));
        let road = |st: &WorldState, role: Role, at: Instant| crate::agents::role_road_minutes(st, &or, me, role, at);
        for verb in ["sleep", "eat", "cook", "buy", "wash", "rest", "pay_rent"] {
            assert_eq!(commute_target(&st, me, verb, now), Some(h), "{verb}");
        }
        for verb in ["drink", "talk", FLEE, "give", "wait", "check"] {
            assert_eq!(commute_target(&st, me, verb, now), None, "{verb}");
        }
        assert_eq!((road(&st, Role::Sleep, now), road(&st, Role::Drink, now)), (WALK, 0));
        // custody lets a person sleep (a restoring verb), but where it is held; once released it goes home
        let held = crate::law::accept("guard", crate::law::surrender(me, "", now), now).expect("held");
        let released = crate::law::release(held.clone(), "law").expect("released");
        for (rec, to, minutes, place) in [(held, None, 0, STREET), (released, Some(h), WALK, h)] {
            let mut st = st.clone();
            let state = rec.state;
            st.society.captives.insert(me, rec);
            assert_eq!((commute_target(&st, me, "sleep", now), road(&st, Role::Sleep, now)), (to, minutes), "{state:?}");
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), Some(now));
            assert!(out.done, "{state:?}: {:?}", out.verdict);
            assert_eq!(here(&st, me), Some(place), "{state:?}");
        }
        // the home burns for ten more minutes
        let site = st.sites.get(site_a()).expect("site");
        let until = site.ledger_minute(st.epoch, now) + 10;
        st.sites.get_mut(site_a()).expect("site").hazards.burning.insert(h, hz::BurningPlace { fuel: we_hazards::physics::sky::Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: day.0, until });
        let out = now.saturating_add(Span::minutes(11));
        assert_eq!((commute_target(&st, me, "sleep", now), road(&st, Role::Sleep, now)), (None, 0), "burning");
        assert_eq!((commute_target(&st, me, "sleep", out), road(&st, Role::Sleep, out)), (Some(h), WALK), "the fire is out");
        let work = PlaceId(70);
        st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("a cook has a job").place = Some(work);
        put(&mut st, &or, me, work);
        assert_eq!((commute_target(&st, me, "sleep", now), commute_target(&st, me, "sleep", out)), (None, Some(h)), "nor from work into the fire");
        put(&mut st, &or, me, h);
        assert_eq!((commute_target(&st, me, "sleep", out), road(&st, Role::Sleep, out)), (None, 0), "at home");
        put(&mut st, &or, me, STREET);
        st.people.get_mut(me).expect("me").control = ControlKind::External(we_contracts::keys::ControllerId(1));
        assert_eq!((commute_target(&st, me, "sleep", out), road(&st, Role::Sleep, out)), (None, 0), "a controlled person goes where the controller says");
    }

    /// Review pass 1: after the shift nobody walks from work into a home that is in ruins.
    #[test]
    fn a_worker_is_not_moved_into_a_ruined_home() {
        let or = street_oracles();
        let (base, ids) = on_the_street(29, &or);
        // the head lives alone at its address
        let (me, work) = (ids[0], PlaceId(70));
        let (h, now, day) = (home(&base, me), base.now, today(&base));
        for (level, place) in [(hz::DISPLACE_LEVEL - 1, h), (4, work)] {
            let mut st = base.clone();
            st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("a cook has a job").place = Some(work);
            put(&mut st, &or, me, work);
            st.sites.get_mut(site_a()).expect("site").hazards.damage.insert(h, hz::PlaceDamage { level, cause: hz::HazardCause::Quake, day: day.0 });
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, "sleep"), Some(now));
            assert!(out.done, "{:?}", out.verdict);
            assert_eq!(here(&st, me), Some(place), "damage level {level}");
        }
    }

    /// Review pass 1: who ran out of a lost home lives on the street only until the place graph names
    /// the new dwelling. Without a job nothing else moves the person: the next night's sleep does.
    #[test]
    fn who_fled_a_lost_home_sleeps_in_the_new_one() {
        let or = street_oracles();
        let (mut st, ids) = on_the_street(43, &or);
        let (now, day) = (st.now, today(&st));
        crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 - 1), now, 1.0);
        let me = ids.into_iter().find(|p| st.people.get(*p).is_some_and(|p| p.core.alive)).expect("a survivor");
        st.people.get_mut(me).expect("me").econ.job = None;
        let old = home(&st, me);
        put(&mut st, &or, me, old);
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(here(&st, me), Some(STREET));
        // ten hours: the fear is gone, every house of the site is burnt and the graph is the old one
        crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 600).expect("advance");
        assert!(st.people.get(me).expect("me").mind.fear.at(st.now.minute().0, &or.mind.morale) < 1.0);
        assert_eq!(here(&st, me), Some(STREET), "no roof yet");
        // the rebuilt graph names the place of the new address
        let new = PlaceId(950);
        st.people.get_mut(me).expect("me").ext.home = Some(new);
        let ev = crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 2 * we_core::time::STD_DAY_MINUTES).expect("advance");
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep")), "never slept");
        assert_eq!(here(&st, me), Some(new));
    }

    /// Review fix (spec-mind-perc:F4): the survivors of a household fire are frightened after they got
    /// their new addresses, so who panics breaks off its action at once when the hosts' house stands.
    #[test]
    fn a_panic_after_a_household_fire_breaks_off_for_the_hosts() {
        let or = oracles(false);
        let (base, ids) = on_the_street(31, &or);
        let day = today(&base);
        let mut to_hosts = 0;
        for k in 0..200 {
            let mut st = base.clone();
            // the dice are keyed by the day (which houses burn) and the minute (who panics)
            let at = st.now.saturating_add(Span::minutes(k));
            let late = at.minute().0 + 600;
            for pid in &ids {
                st.people.get_mut(*pid).expect("p").plan.busy_until = late;
            }
            crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(day.0 + k), at, 0.4);
            let acting = crate::agents::actors(&st, Some(site_a()));
            for me in ids.iter().filter(|p| acting.contains(p)) {
                let p = st.people.get(*me).expect("p");
                let runs = p.mind.fear.at(at.minute().0, &or.mind.morale) >= or.mind.morale.flee_threshold && flee_target(&st, &or, *me, at).is_some();
                assert_eq!(p.plan.busy_until, if runs { at.minute().0 } else { late }, "{me:?} on try {k}");
                to_hosts += usize::from(runs);
            }
        }
        assert!(to_hosts > 0, "nobody panicked whose hosts' house stands");
    }

    /// Review pass 1: a person whose home is lost flees to the household members that took it in,
    /// unless their house is lost too.
    #[test]
    fn a_person_who_lost_its_home_flees_to_its_hosts() {
        let or = oracles(false);
        let (mut st, ids) = on_the_street(31, &or);
        let me = ids[0];
        let (now, day) = (st.now, today(&st));
        let from = st.people.get(me).and_then(|p| p.ext.address.clone()).expect("address");
        let lost = Some(home(&st, me));
        st.people.get_mut(me).expect("me").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(day.0 - 1), cause: "house_fire".to_string(), from, home: lost });
        crate::homes::assign(&mut st);
        let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address.clone());
        let host = ids.iter().copied().find(|p| *p != me && address(*p) == address(me)).expect("moved in with its household");
        let roof = home(&st, host);
        assert_ne!(roof, home(&st, me));
        assert_eq!(commute_target(&st, me, "sleep", now), Some(roof), "the night is spent there too");
        let mut lost_too = st.clone();
        let (out, _) = run(&mut st, &or, &mut NoExecutor, &req(me, FLEE), Some(now));
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(here(&st, me), Some(roof));
        lost_too.sites.get_mut(site_a()).expect("site").hazards.damage.insert(roof, hz::PlaceDamage { level: 4, cause: hz::HazardCause::Quake, day: day.0 });
        assert_eq!(flee_target(&lost_too, &or, me, now), None);
    }
}
