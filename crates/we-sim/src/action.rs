//! World-level action pipeline (w1 3.7, 8.7): static catalogue, typed refusal codes, pure
//! `decide`, and `run` = judge -> number -> roll -> handler -> effects -> one action event, followed
//! by the events of what it did.
//! Every action has a duration and an actor-local start time; nothing here moves the world
//! clock (w1 8.1).
use crate::effects::apply_effects;
use crate::error::{bad, SimError, SimResult};
use crate::events::SimEvent;
use crate::oracles::{RoadTime, WalkPace, WorldOracles};
use crate::state::{ControlKind, WorldState};
use serde::Deserialize;
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_body::params::BodyParams;
use we_body::timing::{ActionKind, TimingView};
use we_checks::body_ref::REF_REACTION_MS;
use we_checks::resolve::{act_key, Role};
use we_checks::senses::Signal;
use we_checks::{Actor, CheckCtx, CheckError, Condition, DiceScope, DiceSource, Tool};
use we_contracts::actions::{ActionRequest, CheckSpec, CodeKey, Cost, Outcome, TargetRef, Verdict, KEY_REPEAT};
use we_contracts::effect::{Effect, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::{GoodId, VerbKey, HUMAN_SPECIES};
use we_contracts::scales::PersonSlot;
use we_contracts::simple::SimpleValue;
use we_contracts::world::SpeciesProfile;
use we_contracts::world_acts::{ActTargetKind, HookResult};
use we_core::gap::Gap;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_hazards::local as hz;
use we_mind::person::verbs::{self, OpenCtx, ResourceLaw, VerbArgs, VerbPlan};
use we_mind::{EffectSource, MindError};

/// Remembered idempotency keys (w1 3.7.1 `KEEP_KEYS`).
pub const KEEP_KEYS: usize = 256;
/// Share of the day spent walking on a journey (w1 3.5.5 reference: eight hours a day).
pub const TRAVEL_DAY_SHARE: f64 = 1.0 / 3.0;
/// \[NEW\] Gap of a person who was moved over a road nobody knows: it took him 0 minutes (DECISIONS.md 54).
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
/// The verb "go to place" (w1 3.21.5): the person walks to the target place.
pub const GO_TO_PLACE: &str = "go_to_place";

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

/// Catalogue validation (w1 3.7.4): duplicate verbs, contests without a skill or
/// without the contest handler (and the reverse), bad verb keys.
pub fn catalog_errors() -> Vec<String> {
    errors_in(CATALOG)
}

fn errors_in(entries: &[CatalogEntry]) -> Vec<String> {
    let mut out = Vec::new();
    let params = BodyParams::default();
    let view = TimingView::reference(&params);
    let mut seen = std::collections::BTreeSet::new();
    for c in entries {
        if !seen.insert(c.verb) {
            out.push(format!("duplicate verb {}", c.verb));
        }
        if c.contest.is_some() && (c.skill == SkillSpec::None || c.versus_skill.is_none()) {
            out.push(format!("contest without skill {}", c.verb));
        }
        if c.contest.is_some() != (c.handler == Handler::ContestAfter) {
            out.push(format!("contest and handler disagree {}", c.verb));
        }
        if !VerbKey::is_valid(c.verb) {
            out.push(format!("bad verb key {}", c.verb));
        }
        if c.duration_key.is_some_and(|d| key_seconds(d, Some(PersonSlot::Belt), &view, &params).is_none()) {
            out.push(format!("unknown duration key {}", c.verb));
        }
    }
    out
}

/// Seconds of the short action behind a duration key for the body of `v` (w1 3.7.5
/// `timing.action_seconds(actor, duration_key, item)`, s06 3.23). A draw takes the time of `slot`, the slot the
/// thing is in. None = a key nobody knows, or a draw of a thing in no carry slot; infinite = the body cannot do it.
fn key_seconds(key: &str, slot: Option<PersonSlot>, v: &TimingView, p: &BodyParams) -> Option<f64> {
    let kind = match key {
        "stand" => ActionKind::Rise,
        "strike" => ActionKind::Strike,
        "drag_1m" => ActionKind::Drag1m,
        "dive" => ActionKind::Dive,
        "bandage" => ActionKind::Bandage,
        "tourniquet" => ActionKind::Tourniquet,
        "open_door" => ActionKind::DoorOpen,
        "close_door" => ActionKind::DoorClose,
        "key_in_lock" => ActionKind::KeyInLock,
        "ring_door" => ActionKind::Ring,
        "take" => ActionKind::Take,
        "hand_over" => ActionKind::HandOver,
        "draw_weapon" => return we_body::timing::item_seconds(&format!("draw:{}", slot?), v, p),
        _ => return None,
    };
    Some(we_body::timing::action_seconds(&kind, v, p))
}

/// `key_seconds` for a person of the world as he is at `at`, with the gear he carries. Nobody knows how fast
/// a person without a body is: he takes the time of the reference body.
fn person_seconds(st: &WorldState, or: &WorldOracles, pid: PersonId, req: &ActionRequest, key: &str, at: Instant) -> Option<f64> {
    let p = &or.body;
    let person = st.people.get(pid);
    let mut view = match person.and_then(|x| x.body.as_ref()) {
        Some(b) => {
            let ctx = st.step_ctx(pid, at);
            let reaction_ms = REF_REACTION_MS / b.caps(&ctx, p).reaction.max(0.01);
            // None of these actions is a walk, so the ground under him does not matter.
            b.timing_view(crate::gear::gear_kg(st, pid), &MoveEnv::default(), reaction_ms, &ctx, p)
        }
        None => TimingView::reference(p),
    };
    // An act that laid him down is not told to the body (`PersonExt.posture`).
    view.mover.lying |= person.and_then(|x| x.ext.posture).is_some_and(|to| to.is_lying());
    let slot = thing_of(req).and_then(|i| st.items.get(i)).and_then(|it| match &it.at {
        ItemAt::Person { slot, holder } if *holder == ActorId::Person(pid) => Some(*slot),
        _ => None,
    });
    key_seconds(key, slot, &view, p)
}

/// The thing an item verb is about: the target, else the arg `item`.
pub(crate) fn thing_of(req: &ActionRequest) -> Option<ItemId> {
    match &req.target {
        Some(TargetRef::Item(i)) => Some(*i),
        _ => arg(req, "item").and_then(|v| serde_json::from_value(v.clone()).ok()),
    }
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
    // resources (household verbs; for a contest only its args, DECISIONS.md 32)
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

/// Character sheet of a person (w1 3.7.6): age, the 17 skill levels, exhaustion. None for nobody and
/// without a body; an error = the stored data of the person make no sheet (report it: `sheet_gap`).
pub fn sheet_of(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> SimResult<Option<Actor>> {
    let Some(p) = st.people.get(pid) else { return Ok(None) };
    let Some(body) = p.body.as_ref() else { return Ok(None) };
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let sheet = we_mind::mind::skills::skill_sheet(st.seed, pid, p.core.occupation.as_deref(), years, &p.mind.learned).map_err(|e| SimError::Lower(e.to_string()))?;
    let ctx = st.step_ctx(pid, at);
    let lvl = body.exhausted_level(&ctx, &or.body);
    let conds: Vec<(Condition, i32)> = if lvl > 0 { vec![(Condition::Exhausted, i32::from(lvl))] } else { Vec::new() };
    we_checks::actor::sheet(ActorId::Person(pid), p.core.age_years(at).min(120.0), &sheet.pairs(), &conds).map(Some).map_err(check_failed)
}

/// Sheet of a contest's opponent. A dead person keeps its body (`life::apply_deaths`), and a sheet is
/// made from the age alone, so it would resist like a healthy one: the dead are no opponent.
fn opponent_sheet(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> SimResult<Option<Actor>> {
    if !st.people.get(pid).is_some_and(|p| p.core.alive) {
        return Ok(None);
    }
    sheet_of(st, or, pid, at)
}

fn arg<'a>(req: &'a ActionRequest, key: &str) -> Option<&'a serde_json::Value> {
    req.args.get().get(key)
}

/// An arg that may be left out: a missing key or null is `Ok(None)`, and only then may the caller use
/// a default. A value `read` does not take, or args that are no object, are refused with `reason`.
fn optional_arg<'a, T>(req: &'a ActionRequest, key: &str, reason: &'static str, read: impl FnOnce(&'a serde_json::Value) -> Option<T>) -> Result<Option<T>, &'static str> {
    use serde_json::Value;
    match req.args.get() {
        Value::Null => Ok(None),
        Value::Object(m) => match m.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => read(v).map(Some).ok_or(reason),
        },
        _ => Err(reason),
    }
}

fn person_of(a: Option<ActorId>) -> Option<PersonId> {
    a.and_then(|x| x.person())
}

/// Hands of a species \[NEW\]. The profile has no hand count (requests/we-links.md item 8): a body
/// that grips (`GRIP_MIN`) has two like the human, one that does not has none, as the only such body
/// plan of s03 3.30 (Cetacean: grip 0.12, 0 hands). The one rule for the world verbs, the free acts
/// and the scenes.
pub fn hands_of(p: &SpeciesProfile) -> u8 {
    if p.manipulator >= we_contracts::acts::SpeciesCaps::GRIP_MIN {
        we_acts::human_caps().hands
    } else {
        0
    }
}

/// The profile of a person's native species, from the biosphere of the world's planet. Ok(None) =
/// the human card applies: the template human, a person without a species, an unknown person or a
/// bare world (no planet model). Err = the biosphere does not list the species: the caller
/// reports the gap and the person has human hands.
pub fn native_profile<'a>(st: &WorldState, or: &'a WorldOracles, pid: PersonId) -> Result<Option<&'a SpeciesProfile>, Gap> {
    let Some(id) = st.people.get(pid).and_then(|p| p.core.species).filter(|id| *id != HUMAN_SPECIES) else { return Ok(None) };
    let Some(model) = or.model.as_ref() else { return Ok(None) };
    match model.biosphere.as_ref().and_then(|b| b.species(id)) {
        Some(p) => Ok(Some(p)),
        None => Err(Gap::new("world.dispatch.species").about(format!("{id:?}: not in the biosphere, acts with human hands"))),
    }
}

struct Judged {
    facts: Facts,
    plan: Option<VerbPlan>,
    sheet: Option<Actor>,
    /// Args of a contest entry; None for any other entry and for malformed args (`args.value`).
    contest: Option<ContestArgs>,
    /// The actor or the opponent has a body, but its stored data make no sheet: the request is refused
    /// and `run` reports the person.
    sheet_errors: Vec<(PersonId, SimError)>,
    start: Instant,
    /// The verb needs hands and the actor's species is unknown (`native_profile`): `run` reports it.
    gap: Option<Gap>,
}

/// Request args of a contest entry (w1 3.7.1 step 5).
#[derive(Clone, Debug, PartialEq)]
enum ContestArgs {
    /// `signal`: what the observer could perceive of the hider (none = only its attention counts);
    /// `active`: the observer searches (default false).
    Stealth { signal: Option<Signal>, active: bool },
    /// `plausibility` helps the lie, `evidence` helps the listener (0 when not named; the p6 rule
    /// clamps them to -40..40 and 0..40).
    Lie { plausibility: f64, evidence: f64 },
    Force,
}

/// Args of a stealth contest as the request names them.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct StealthArgs {
    signal: Option<Signal>,
    active: Option<bool>,
}

/// Args of a lie as the request names them.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LieArgs {
    plausibility: Option<f64>,
    evidence: Option<f64>,
}

/// Request args as a record: null = nothing named; None = not an object, an unknown key or a value
/// of the wrong kind.
fn named_args<T: Default + serde::de::DeserializeOwned>(args: &SimpleValue) -> Option<T> {
    match args.get() {
        serde_json::Value::Null => Some(T::default()),
        v @ serde_json::Value::Object(_) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
}

/// Reads the args of a contest; a null field counts as not named, None = the args are malformed or
/// name something the contest does not have. The judge refuses those with `args.value` instead of
/// rolling with a default in their place (DECISIONS.md 32). `forced` is no contest arg: a forced
/// request says so in `ActionRequest::forced`.
fn contest_args(req: &ActionRequest, c: Contest) -> Option<ContestArgs> {
    match c {
        Contest::StealthVsAttention => {
            let a: StealthArgs = named_args(&req.args)?;
            if a.signal.as_ref().is_some_and(|s| s.validate().is_err()) {
                return None;
            }
            Some(ContestArgs::Stealth { signal: a.signal, active: a.active.unwrap_or(false) })
        }
        Contest::LieVsInsight => {
            let a: LieArgs = named_args(&req.args)?;
            Some(ContestArgs::Lie { plausibility: a.plausibility.unwrap_or(0.0), evidence: a.evidence.unwrap_or(0.0) })
        }
        // A force contest has no args.
        Contest::ForceVsForce => {
            let a: serde_json::Map<String, serde_json::Value> = named_args(&req.args)?;
            a.is_empty().then_some(ContestArgs::Force)
        }
    }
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
    // An id out of range names no site: wrapped, it would name another one.
    Some(SiteId { cell: we_core::id::CellId(u32::try_from(cell).ok()?), nth: u16::try_from(nth).ok()? })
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
    let (Some(pid), Some(person), Some(entry)) = (pid, person, entry) else { return Judged { facts: f, plan: None, sheet: None, contest: None, sheet_errors: Vec::new(), start, gap: None } };
    if !f.actor_alive {
        return Judged { facts: f, plan: None, sheet: None, contest: None, sheet_errors: Vec::new(), start, gap: None };
    }
    let mut sheet_errors = Vec::new();
    let mut readable = |who: PersonId, sheet: SimResult<Option<Actor>>| {
        sheet.unwrap_or_else(|e| {
            sheet_errors.push((who, e));
            None
        })
    };
    let sheet = readable(pid, sheet_of(st, or, pid, start));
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
    let mut contest = None;
    if let Some(c) = entry.contest {
        f.versus_named = req.versus.is_some() && req.versus != Some(req.actor);
        f.versus_sheet = person_of(req.versus).is_some_and(|v| readable(v, opponent_sheet(st, or, v, start)).is_some());
        contest = contest_args(req, c);
        if contest.is_none() {
            f.resource = Some(ResourceLaw::ArgsValue);
        }
    }
    if let (Some(skill), Some(difficulty), Some(sh)) = (f.skill, f.difficulty, sheet.as_ref()) {
        let ctx = CheckCtx { difficulty, ..CheckCtx::default() };
        f.impossible = or.judge.compute_target(sh, skill, &ctx).map(|p| !p.possible).unwrap_or(true);
    }
    // `needs_ok` (w1 3.7.2): the hands of the species, less those the gear keeps busy.
    let mut gap = None;
    if entry.hands > 0 {
        let hands = match native_profile(st, or, pid) {
            Ok(Some(p)) => hands_of(p),
            Ok(None) => we_acts::human_caps().hands,
            Err(g) => {
                gap = Some(g);
                we_acts::human_caps().hands
            }
        };
        f.hands_ok = crate::gear::hands_free(st, pid, hands) >= entry.hands;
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
        match flee_target(st, or, pid, start) {
            None => f.trip = Some(RefusalCode::PlaceUnknown),
            Some(home) => f.impossible |= cannot_walk(st, or, pid, home, start),
        }
    }
    if let (Handler::GoPlace, Some(TargetRef::Place(place))) = (entry.handler, &req.target) {
        f.impossible |= cannot_walk(st, or, pid, *place, start);
    }
    // A shift is worked at the workplace: whoever cannot walk there does not work.
    if entry.verb == verbs::verb::WORK {
        f.impossible |= commute_target(st, pid, entry.verb, start).is_some_and(|to| cannot_walk(st, or, pid, to, start));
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
    Judged { facts: f, plan, sheet, contest, sheet_errors, start, gap }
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
    reason: Option<CodeKey>,
    /// Full text of an engine error behind `reason`; `run` reports it as a gap.
    error: Option<String>,
    things: Vec<GoodId>,
    money: Money,
    /// Effects are applied even though the action failed (a lost contest has consequences).
    keep: bool,
    post: Vec<Post>,
}

impl Done {
    fn fail(reason: &'static str) -> Done {
        Done { ok: false, effects: Vec::new(), time: Span::ZERO, reason: CodeKey::new(reason).ok(), error: None, things: Vec::new(), money: Money::ZERO, keep: false, post: Vec::new() }
    }
    /// A failure caused by an engine error: a stable code for the verdict, the text for the gap list.
    fn error(reason: &'static str, e: &impl core::fmt::Display) -> Done {
        Done { error: Some(e.to_string()), ..Done::fail(reason) }
    }
    fn ok(effects: Vec<Effect>, time: Span) -> Done {
        Done { ok: true, effects, time, reason: None, error: None, things: Vec::new(), money: Money::ZERO, keep: false, post: Vec::new() }
    }
    /// A lost contest: `done = false` with `reason`, and its effects still happen.
    fn lost(reason: &'static str, effects: Vec<Effect>) -> Done {
        Done { ok: false, effects, time: Span::ZERO, reason: CodeKey::new(reason).ok(), error: None, things: Vec::new(), money: Money::ZERO, keep: true, post: Vec::new() }
    }
}

/// The contest of a contest entry (w1 3.7.1 step 5): one p6 contest decides the outcome and is the
/// check record of the action.
struct ContestRoll {
    done: Done,
    /// Degree of the actor's own check (`hide` / `lie` / `a_check`); None when it did not roll.
    degree: Option<Degree>,
    /// Degree of the versus side's check (`seek` / `probe` / `b_check`); None when it did not roll.
    versus_degree: Option<Degree>,
    /// Result of the contest for the actor; None when no contest took place.
    won: Option<bool>,
}

impl ContestRoll {
    /// No contest took place: the action fails as `done` says and there is nothing to record.
    fn none(done: Done) -> ContestRoll {
        ContestRoll { done, degree: None, versus_degree: None, won: None }
    }
}

fn check_failed(e: CheckError) -> SimError {
    SimError::Lower(e.to_string())
}

/// The p6 check context of a verdict's CheckSpec, through the bridge type of we-checks (p6 2.8). The
/// contracts record carries the tool as simple data: a value that is no `Tool` is an error.
fn check_ctx(spec: &CheckSpec) -> SimResult<CheckCtx> {
    let tool = if spec.tool.is_null() { None } else { Some(serde_json::from_value::<Tool>(spec.tool.get().clone()).map_err(|e| bad("check.tool", e.to_string()))?) };
    let bridge = we_checks::CheckSpec {
        skill: spec.skill,
        difficulty: spec.difficulty,
        modifier: spec.modifier,
        advantage: spec.advantage,
        disadvantage: spec.disadvantage,
        tool,
        versus_skill: spec.versus_skill,
    };
    Ok(bridge.ctx(None))
}

/// The ordinary refusal behind a refused batch: a side of its transfers has too little money or too few
/// things. None = the batch was refused for another reason, which is an engine error.
fn shortage_of(e: &SimError) -> Option<RefusalCode> {
    match e {
        SimError::Mind(MindError::Overdraft { .. }) => Some(RefusalCode::CostMoney),
        SimError::Mind(MindError::StockNegative { .. }) => Some(RefusalCode::CostThings),
        _ => None,
    }
}

/// Reports an engine error of an action once per `about` (person, verb, reason). The error text goes
/// to the event only: in the saved key every different amount or id would be a new gap.
fn engine_gap(st: &mut WorldState, code: &'static str, about: &str, text: &str) -> Option<SimEvent> {
    st.gaps.report(Gap::new(code).about(about)).then(|| SimEvent::Gap { code: format!("{code}:{about}:{text}") })
}

/// Reports a person whose stored data make no character sheet (an error of `sheet_of`), once per
/// person whoever asked for the sheet.
pub fn sheet_gap(st: &mut WorldState, pid: PersonId, e: &SimError) -> Option<SimEvent> {
    engine_gap(st, "sim.action.sheet", &format!("{pid:?}"), &e.to_string())
}

/// The road of "go to place" (w1 3.21.5) from `from` to `place` when the person sets out at `at`: the
/// `road_min` the request names, else the road the world knows at his own pace (`walk`). A road known to
/// lead nowhere (infinite, `RoadOracle::road_minutes`) is a failure; an unknown one takes no time and is
/// the gap `ROAD_GAP`. Whoever stands nowhere yet (`from` None) is placed: no road leads from there.
fn go_there(st: &mut WorldState, or: &WorldOracles, pid: PersonId, req: &ActionRequest, from: Option<PlaceId>, place: PlaceId, at: Instant, events: &mut Vec<SimEvent>) -> Done {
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

/// `contest_after` (w1 3.7.4) through the p6 contest rules of we-checks: hide = stealth vs the
/// versus side's attention (detected -> lost, and the actor is not hidden from it any more), lie =
/// deception vs insight with plausibility and evidence (seen through -> lost, and the listener knows
/// it was lied to), wrestle = force vs force (a win holds the other side, a loss is `overpowered`).
/// The verdict's CheckSpec applies to the actor's own check (w1 8.7; fixes w1 7.10), on top of the
/// plausibility or the force shift.
fn contest_after(st: &WorldState, or: &WorldOracles, n: u64, args: &ContestArgs, spec: &CheckSpec, req: &ActionRequest, j: &Judged) -> SimResult<ContestRoll> {
    let Some(mine) = j.sheet.as_ref() else { return Ok(ContestRoll::none(Done::fail("actor.sheet"))) };
    let Some(vs) = person_of(req.versus) else { return Ok(ContestRoll::none(Done::fail("versus.none"))) };
    let Some(theirs) = opponent_sheet(st, or, vs, j.start)? else { return Ok(ContestRoll::none(Done::fail("versus.sheet"))) };
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = act_key(n, Role::Actor).map_err(check_failed)?;
    let own = check_ctx(spec)?;
    let me = req.actor;
    let other = ActorId::Person(vs);
    Ok(match args {
        ContestArgs::Stealth { signal, active } => {
            let r = or.judge.stealth_vs_attention_with(mine, &theirs, &dice, &key, signal.as_ref(), *active, None, &own).map_err(check_failed)?;
            // Both outcomes set the mark: a detected actor may still be marked from an earlier hide.
            let fx = vec![Effect::Hidden { who: me, from: Some(other), hidden: !r.detected }];
            ContestRoll {
                done: if r.detected { Done::lost("detected", fx) } else { Done::ok(fx, Span::ZERO) },
                degree: Some(r.hide.degree()),
                versus_degree: r.seek.as_ref().map(|s| s.degree()),
                won: Some(!r.detected),
            }
        }
        ContestArgs::Lie { plausibility, evidence } => {
            let r = or.judge.lie_vs_insight_with(mine, &theirs, &dice, &key, *plausibility, *evidence, &own).map_err(check_failed)?;
            if r.barrier.is_some() {
                return Ok(ContestRoll::none(Done::fail("not_understood")));
            }
            let fx = vec![Effect::Lie { speaker: me, listener: other, believed: r.believed }];
            ContestRoll {
                done: if r.believed { Done::ok(fx, Span::ZERO) } else { Done::lost("seen_through", fx) },
                degree: r.lie.as_ref().map(|l| l.degree()),
                versus_degree: r.probe.as_ref().map(|p| p.degree()),
                won: Some(r.believed),
            }
        }
        // Physics can decide without dice (`auto`): then neither side has a degree.
        ContestArgs::Force => {
            let r = or.judge.force_vs_force_with(mine, &theirs, &dice, &key, &own).map_err(check_failed)?;
            ContestRoll {
                done: if r.a_wins { Done::ok(vec![Effect::Grab { who: me, target: other, on: true }], Span::ZERO) } else { Done::lost("overpowered", Vec::new()) },
                degree: r.a_check.as_ref().map(|c| c.degree()),
                versus_degree: r.b_check.as_ref().map(|c| c.degree()),
                won: Some(r.a_wins),
            }
        }
    })
}

/// The degree of a plain check (w1 3.7.1 step 5), keyed by the action number.
fn plain_check(st: &WorldState, or: &WorldOracles, n: u64, sheet: &Actor, spec: &CheckSpec) -> SimResult<Degree> {
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let key = act_key(n, Role::Actor).map_err(check_failed)?;
    or.judge.check(sheet, spec.skill, &dice, &key, &check_ctx(spec)?).map(|r| r.degree()).map_err(check_failed)
}

/// Runs one action (w1 3.7.1). `at` is the actor-local start minute given by the scheduler; None =
/// `max(now, busy_until)`. Refusals are not logged and consume no number (a refusal because a person's
/// data make no sheet is reported as a gap); a handler failure does consume the number and is logged
/// with `done = false`.
pub fn run(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, req: &ActionRequest, at: Option<Instant>) -> (Outcome, Vec<SimEvent>) {
    if !req.key.is_empty() {
        if let Some(n) = st.act.keys.get(&req.key) {
            return (Outcome::refused(*n, RefusalCode::KeyRepeat.verdict()), Vec::new());
        }
    }
    let entry = entry(req.verb.as_str());
    let j = facts_of(st, or, req, entry, at);
    let verdict = verdict_of(&j, entry);
    let species_gap = j.gap.clone().and_then(|g| st.report_gap(g));
    let (Some(entry), true, Some(pid)) = (entry, verdict.ok, req.actor.person()) else {
        let mut gaps: Vec<SimEvent> = species_gap.into_iter().collect();
        gaps.extend(j.sheet_errors.iter().filter_map(|(who, e)| sheet_gap(st, *who, e)));
        return (Outcome::refused(0, verdict), gaps);
    };
    carry_out(st, or, exec, req, Accepted { pid, entry, judged: j, verdict, species_gap })
}

/// A request the judge accepted: what `carry_out` needs to number, roll and execute it.
struct Accepted {
    pid: PersonId,
    entry: &'static CatalogEntry,
    judged: Judged,
    verdict: Verdict,
    /// The gap of a species the biosphere does not list, met while judging.
    species_gap: Option<SimEvent>,
}

/// Steps 4-11 of w1 3.7.1 for an accepted request.
fn carry_out(st: &mut WorldState, or: &WorldOracles, exec: &mut dyn ActExecutor, req: &ActionRequest, accepted: Accepted) -> (Outcome, Vec<SimEvent>) {
    let Accepted { pid, entry, judged: j, verdict, species_gap } = accepted;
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
    // Roll (w1 3.7.1 step 5): for a contest entry the p6 contest is the roll, and its handler only
    // carries out what it decided; any other checked entry makes one plain check. The judge refuses
    // what it knows cannot be rolled (`body.impossible`, `args.value`), so an error here is an engine
    // error: the action is not done, and the text goes to the gap list.
    let contest = match (j.contest.as_ref(), verdict.check.as_ref()) {
        (Some(args), Some(spec)) => Some(contest_after(st, or, n, args, spec, req, &j).unwrap_or_else(|e| ContestRoll::none(Done::error("contest.error", &e)))),
        _ => None,
    };
    // Set when a plain check could not be rolled: the handler does not run without its roll.
    let mut unrolled = None;
    let degree = match (&contest, verdict.check.as_ref(), j.sheet.as_ref()) {
        (Some(c), _, _) => c.degree,
        (None, Some(spec), Some(sheet)) => match plain_check(st, or, n, sheet, spec) {
            Ok(d) => Some(d),
            Err(e) => {
                unrolled = Some(Done::error("check.error", &e));
                None
            }
        },
        _ => None,
    };
    let check = verdict.check.as_ref().map(|spec| {
        let mut m = we_contracts::simple::SimpleMap::new();
        m.insert("skill".to_string(), SimpleValue::int(i64::from(spec.skill.0)));
        if let Some(d) = degree {
            m.insert("degree".to_string(), SimpleValue::int(i64::from(d.value())));
        }
        if let Some(d) = contest.as_ref().and_then(|c| c.versus_degree) {
            m.insert("versus_degree".to_string(), SimpleValue::int(i64::from(d.value())));
        }
        if let Some(won) = contest.as_ref().and_then(|c| c.won) {
            m.insert("won".to_string(), SimpleValue::flag(won));
        }
        m
    });
    // Daily commute (w1 3.14): an NPC walks to its workplace for a shift of work and home for the
    // household verbs done there (`commute_target`). The queue runs the request at `pm + road`
    // (`agents::role_road_minutes`, the agency's `DailyWorld::road_minutes`), so `start` is the
    // arrival. Arriving at the workplace is the attendance record. Whoever cannot walk home does the
    // verb where it stands (`facts_of` already refused a shift it cannot walk to).
    // The gaps of undecided mud or snow on this road are the queue's: it knows the minute he set out.
    let mut road_events = Vec::new();
    if let Some(to) = commute_target(st, pid, req.verb.as_str(), start).filter(|to| entry.verb == verbs::verb::WORK || !cannot_walk(st, or, pid, *to, start)) {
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
    let done = unrolled.unwrap_or_else(|| match entry.handler {
        Handler::None => Done::ok(Vec::new(), Span::ZERO),
        Handler::Wait => match arg(req, "minutes").and_then(|v| v.as_i64()) {
            Some(m) if (0..=i64::from(u32::MAX)).contains(&m) => Done::ok(Vec::new(), Span::minutes(m)),
            _ => Done::fail("args.minutes"),
        },
        Handler::Travel => match (target_site(req).and_then(|t| site_km(st, or, st.people.get(pid).map(|p| p.core.site)?, t).map(|km| (t, km))), level_ms(st, or, pid, start).filter(|ms| *ms > 0.0)) {
            (Some((t, km)), Some(ms)) => {
                let minutes = trip_minutes(km, ms);
                st.whereabouts.depart(ActorId::Person(pid), start);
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
            (None, _) => Done::fail("place.unknown"),
            (_, None) => Done::fail("body.impossible"),
        },
        Handler::GoPlace => match &req.target {
            Some(TargetRef::Place(place)) => {
                let here = st.whereabouts.where_is(ActorId::Person(pid));
                if here.is_some_and(|w| w.transit.is_some()) {
                    // The router moves nobody who is on the way (`effects::precheck`).
                    Done::fail("travelling")
                } else if here.is_some_and(|w| w.place == *place) {
                    Done::fail("already_here")
                } else {
                    let from = here.map(|w| w.place);
                    go_there(st, or, pid, req, from, *place, start, &mut road_events)
                }
            }
            _ => Done::fail("no_such_place"),
        },
        Handler::Meet => match target_person {
            Some(t) if st.people.get(t).is_some_and(|p| p.core.alive) => Done::ok(vec![Effect::Known { who: pid, whom: t }, Effect::Known { who: t, whom: pid }], Span::minutes(1)),
            _ => Done::fail("no_such"),
        },
        Handler::Household => household(st, pid, req, &j, degree, target_person, start),
        Handler::ContestAfter => match contest {
            Some(c) => c.done,
            None => Done::fail("contest.none"),
        },
        Handler::Flee => match (flee_target(st, or, pid, start), st.whereabouts.place_of(ActorId::Person(pid))) {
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
            // The port's own time, else that of his body (w1 3.7.5). What the body cannot do is not done;
            // a port that already refused keeps its reason.
            let time = match (r.time, entry.duration_key) {
                (Some(t), _) => t,
                (None, None) => Span::ZERO,
                (None, Some(key)) => match person_seconds(st, or, pid, req, key, start).map(Span::from_seconds_f64) {
                    Some(Ok(t)) => t,
                    Some(Err(_)) if r.ok => return Done::fail("body.impossible"),
                    None if r.ok => {
                        road_events.extend(st.gap("sim.action.no_seconds", format!("{pid:?}:{}", req.verb.as_str())));
                        Span::ZERO
                    }
                    Some(Err(_)) | None => Span::ZERO,
                },
            };
            Done { ok: r.ok, effects: r.effects, time, reason: r.reason, error: None, things: r.things, money: r.money, keep: false, post: Vec::new() }
        }
    });
    let end = start.saturating_add(done.time);
    let mut events: Vec<SimEvent> = species_gap.into_iter().collect();
    events.extend(road_events);
    let mut ok = done.ok;
    let mut reason = done.reason;
    if let (Some(e), Some(code)) = (&done.error, &reason) {
        events.extend(engine_gap(st, "sim.action.handler", &format!("{pid:?}:{}:{}", req.verb.as_str(), code.as_str()), e));
    }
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
                let short = shortage_of(&e);
                reason = CodeKey::new(short.map_or("effects.refused", RefusalCode::code)).ok();
                if short.is_none() {
                    events.extend(engine_gap(st, "sim.action.effects", &format!("{pid:?}:{}", req.verb.as_str()), &e.to_string()));
                }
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
    let fail_verdict = || Verdict { ok: false, code: CodeKey::new(format!("handler.{}", req.verb.as_str())).ok(), law: None, reason: reason.clone().or_else(|| CodeKey::new("failed").ok()), cost: None, check: None };
    let out_verdict = if ok { verdict } else { fail_verdict() };
    // The action comes first, then what happened on the way and what it did. An event without a time of
    // its own (a gap, a tie) is logged at the instant of the event before it (`daily::advance_timed`), so
    // it gets the time of this action, not of an unrelated earlier event; and an arrival at the end of the
    // action does not come before its start.
    events.insert(0, SimEvent::Action { n, actor: req.actor, verb: req.verb.clone(), target: req.target.clone(), versus: entry.contest.and(req.versus), key: req.key.clone(), done: ok, code: out_verdict.code.as_ref().map(|c| c.as_str().to_string()), cost: cost.clone(), check: check.clone(), degree, start, end, forced: req.forced });
    (Outcome { done: ok, n, verdict: out_verdict, check, degree, cost, effects, event: SimpleValue::NULL, seq: None }, events)
}

fn household(st: &mut WorldState, pid: PersonId, req: &ActionRequest, j: &Judged, degree: Option<Degree>, target: Option<PersonId>, start: Instant) -> Done {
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
        // Only a degree without a time factor (0) is refused, and no `Degree` has that value.
        Err(e) => return Done::error("handler.error", &e),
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
    let mut d = Done::ok(fx, Span::minutes(i64::from(out.minutes)));
    d.post = post;
    d.things = out.uses.iter().map(|(g, _)| g.clone()).collect();
    d.money = out.money;
    d
}

/// Applies the post-batch state changes of an action at `at` and reports them.
fn apply_posts(st: &mut WorldState, or: &WorldOracles, pid: PersonId, posts: &[Post], at: Instant) -> Vec<SimEvent> {
    use we_mind::events::{MindEvent, SkillGained};
    let mut out = Vec::new();
    for p in posts {
        match p {
            Post::Talk(t) => out.extend(crate::contacts::talk(st, or, pid, *t, at.minute().0)),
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
    // Only an amount or a thing that is not named has a default (w1 3.29).
    let qty = match optional_arg(req, "amount", "args.amount", serde_json::Value::as_i64) {
        Ok(n) => n.unwrap_or(1),
        Err(reason) => return Done::fail(reason),
    };
    if qty <= 0 || qty > i64::from(i32::MAX) {
        return Done::fail("args.amount");
    }
    let what = match optional_arg(req, "what", "args.what", serde_json::Value::as_str) {
        Ok(w) => w.unwrap_or("money"),
        Err(reason) => return Done::fail(reason),
    };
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

/// \[NEW\] What the roads of the person's site say of the way between two places for a sound walker (1 m/s
/// everywhere): None = no roads known or no route. Nothing outside is read.
fn sound_minutes(st: &WorldState, or: &WorldOracles, pid: PersonId, from: PlaceId, to: PlaceId) -> Option<f64> {
    or.roads.as_ref()?.road_minutes(st.people.get(pid)?.core.site, from, to, &WalkPace { outdoors_ms: 1.0, indoors_ms: 1.0 })
}

/// \[NEW\] Does nobody know the road between two different places of the person's site: no roads known, or no
/// route for a sound walker either?
fn road_unknown(st: &WorldState, or: &WorldOracles, pid: PersonId, from: PlaceId, to: PlaceId) -> bool {
    from != to && !sound_minutes(st, or, pid, from, to).is_some_and(f64::is_finite)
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

/// Whether the daily round may move a person: an NPC no scene and no squad holds.
fn goes_about(p: &crate::state::Person) -> bool {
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
        fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &WalkPace) -> Option<f64> {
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
        let addr = |st: &WorldState, p: PersonId| st.people.get(p).and_then(|p| p.ext.address).expect("address");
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
        let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address);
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
        let released = crate::law::release(held.clone(), "law", now).expect("released");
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
        let (mut base, ids) = on_the_street(31, &or);
        // The fire frightens only who is inside the burning home when it breaks out, up to a day before the
        // pass (DECISIONS 65): everybody has been at home since days before.
        let since = base.now.saturating_add(Span::std_days(-3));
        for pid in &ids {
            let inside = home(&base, *pid);
            base.whereabouts.relocate(ActorId::Person(*pid), inside, None, since);
        }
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
        let from = st.people.get(me).and_then(|p| p.ext.address).expect("address");
        let lost = Some(home(&st, me));
        st.people.get_mut(me).expect("me").ext.displaced = Some(crate::wide::Displaced { day: LocalDay(day.0 - 1), cause: "house_fire".to_string(), from, home: lost });
        crate::homes::assign(&mut st);
        let address = |p: PersonId| st.people.get(p).and_then(|p| p.ext.address);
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

#[cfg(test)]
mod contest_tests {
    use super::*;
    use crate::tests::{oracles, req, with_args, world};

    /// A contest request of `me` against `other` with the given args.
    fn against(me: PersonId, other: PersonId, verb: &str, args: serde_json::Value) -> ActionRequest {
        let mut r = with_args(req(me, verb), args);
        r.versus = Some(ActorId::Person(other));
        r
    }

    fn contest_world(seed: u64, or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
        let (mut st, ids) = world(seed, or);
        let (me, other) = (ids[2], ids[1]);
        st.people.get_mut(me).expect("me").mind.learned.extend([(SkillId::STEALTH, 60), (SkillId::DECEPTION, 60), (SkillId::WRESTLING, 50)]);
        st.people.get_mut(other).expect("other").mind.learned.extend([(SkillId::ATTENTION, 40), (SkillId::INSIGHT, 40), (SkillId::WRESTLING, 50)]);
        (st, me, other)
    }

    /// w1 3.7.4: a contest without the contest handler, and that handler without a contest, are
    /// catalogue errors.
    #[test]
    fn a_contest_and_its_handler_go_together() {
        let unhandled = CatalogEntry { handler: Handler::None, ..contest("hide", SkillId::STEALTH, Contest::StealthVsAttention, SkillId::ATTENTION) };
        let uncontested = e("lie", Handler::ContestAfter);
        assert_eq!(errors_in(&[unhandled, uncontested]), ["contest and handler disagree hide", "contest and handler disagree lie"]);
    }

    /// w1 7.10 / 8.7: difficulty, modifier, advantages and tool of the verdict's CheckSpec reach the
    /// actor's own check of every contest.
    #[test]
    fn a_contest_rolls_under_the_check_spec_of_its_verdict() {
        let or = oracles(false);
        let (st, me, other) = contest_world(41, &or);
        for verb in ["hide", "lie", "wrestle"] {
            let r = against(me, other, verb, serde_json::json!({}));
            let row = entry(verb).expect("row");
            let j = facts_of(&st, &or, &r, Some(row), None);
            let base = verdict_of(&j, Some(row)).check.expect("spec");
            let args = j.contest.clone().expect("args");
            let tool = |quality: f64| SimpleValue::of(&Tool::new(quality, &[base.skill])).expect("tool");
            let wins = |spec: &CheckSpec| (1..=60).filter(|n| contest_after(&st, &or, *n, &args, spec, &r, &j).expect("contest").won == Some(true)).count();
            let pairs = [
                ("difficulty", CheckSpec { difficulty: Difficulty::Routine, ..base.clone() }, CheckSpec { difficulty: Difficulty::Extreme, ..base.clone() }),
                ("modifier", CheckSpec { modifier: 40, ..base.clone() }, CheckSpec { modifier: -40, ..base.clone() }),
                ("advantage", CheckSpec { advantage: 2, ..base.clone() }, CheckSpec { disadvantage: 2, ..base.clone() }),
                ("tool", CheckSpec { tool: tool(25.0), ..base.clone() }, CheckSpec { tool: tool(-25.0), ..base.clone() }),
            ];
            for (what, easy, hard) in pairs {
                let (e, h) = (wins(&easy), wins(&hard));
                assert!(e > h, "{verb}: {what} does not reach the contest ({e} and {h} of 60 won)");
            }
        }
    }

    /// A tool that is no `Tool` record is an error, not a check without a tool.
    #[test]
    fn a_malformed_tool_of_a_check_spec_is_an_error() {
        let spec = CheckSpec::new(SkillId::CRAFT);
        assert_eq!(check_ctx(&spec).expect("no tool").tool, None);
        let good = Tool::new(15.0, &[SkillId::CRAFT]);
        let named = CheckSpec { tool: SimpleValue::of(&good).expect("tool"), ..spec.clone() };
        assert_eq!(check_ctx(&named).expect("a tool").tool, Some(good));
        for broken in [SimpleValue::text("a good knife"), SimpleValue::of(&serde_json::json!({"quality": 15.0})).expect("simple")] {
            let r = check_ctx(&CheckSpec { tool: broken, ..spec.clone() });
            assert!(matches!(r, Err(SimError::BadInput { what: "check.tool", .. })), "{r:?}");
        }
    }

    /// w1 3.7.1 step 5: `active` makes the observer search, and the record carries its roll.
    #[test]
    fn an_active_observer_rolls_its_search() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(42, &or);
        for _ in 0..20 {
            let r = against(me, other, "hide", serde_json::json!({"active": true}));
            let j = facts_of(&st, &or, &r, entry("hide"), None);
            let (mine, theirs) = (j.sheet.expect("mine"), sheet_of(&st, &or, other, j.start).expect("theirs").expect("a body"));
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
            let key = act_key(out.n, Role::Actor).expect("key");
            let c = or.judge.stealth_vs_attention(&mine, &theirs, &DiceSource::new(st.seed, DiceScope::Act), &key, None, true, None, None).expect("contest");
            let seek = c.seek.expect("an active search rolls").degree();
            let check = out.check.clone().expect("record");
            assert_eq!(check.get("versus_degree").and_then(|v| v.get().as_i64()), Some(i64::from(seek.value())));
            assert_eq!(out.done, !c.detected);
            // The logged row carries the same record (w1 3.7.1 step 10).
            assert!(matches!(ev.first(), Some(SimEvent::Action { check: Some(logged), versus, .. }) if *logged == check && *versus == r.versus), "{ev:?}");
        }
    }

    /// w1 3.7.1 step 5: `plausibility` reaches the liar's check and `evidence` the listener's.
    #[test]
    fn the_args_of_a_lie_reach_the_contest() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(46, &or);
        for (plausibility, evidence) in [(15.0, 0.0), (0.0, 30.0)] {
            let mut changed = 0;
            for _ in 0..40 {
                let r = against(me, other, "lie", serde_json::json!({"plausibility": plausibility, "evidence": evidence}));
                let j = facts_of(&st, &or, &r, entry("lie"), None);
                let (mine, theirs) = (j.sheet.expect("mine"), sheet_of(&st, &or, other, j.start).expect("theirs").expect("a body"));
                let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
                let key = act_key(out.n, Role::Actor).expect("key");
                let dice = DiceSource::new(st.seed, DiceScope::Act);
                let degrees = |p: f64, e: f64| {
                    let c = or.judge.lie_vs_insight(&mine, &theirs, &dice, &key, p, e).expect("contest");
                    (c.lie.expect("the liar rolls").degree(), c.probe.expect("the listener rolls").degree(), c.believed)
                };
                let (lie, probe, believed) = degrees(plausibility, evidence);
                let check = out.check.as_ref().expect("record");
                assert_eq!(out.degree, Some(lie));
                assert_eq!(check.get("versus_degree").and_then(|v| v.get().as_i64()), Some(i64::from(probe.value())));
                assert_eq!(check.get("won").and_then(|v| v.get().as_bool()), Some(believed));
                let plain = degrees(0.0, 0.0);
                changed += usize::from((plain.0, plain.1) != (lie, probe));
            }
            assert!(changed > 0, "plausibility {plausibility}, evidence {evidence}: no roll of 40 shows them");
        }
    }

    /// The hidden mark follows the last contest: an observer that detects the hider ends the mark an
    /// earlier hide left.
    #[test]
    fn a_detected_hider_is_not_hidden_any_more() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(47, &or);
        let (a, b) = (ActorId::Person(me), ActorId::Person(other));
        let mut found_again = 0;
        for _ in 0..60 {
            let before = st.marks.hidden_from(a, b);
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &against(me, other, "hide", serde_json::json!({})), None);
            assert!(out.n > 0, "{:?}", out.verdict);
            assert_eq!(st.marks.hidden_from(a, b), out.done, "action {}", out.n);
            found_again += usize::from(before && !out.done);
        }
        assert!(found_again > 0, "a hidden actor was detected at least once");
    }

    /// The same for an actor hidden from everyone: the observer that detects it sees it.
    #[test]
    fn a_detected_hider_is_not_hidden_from_its_finder_by_a_mark_for_everyone() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(47, &or);
        let (a, b) = (ActorId::Person(me), ActorId::Person(other));
        let mut found = 0;
        for _ in 0..60 {
            let at = st.now;
            apply_effects(&mut st, &or, &[Effect::Hidden { who: a, from: None, hidden: true }], None, at).expect("hide from everyone");
            assert!(st.marks.hidden_from(a, b));
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &against(me, other, "hide", serde_json::json!({})), None);
            assert!(out.n > 0, "{:?}", out.verdict);
            assert_eq!(st.marks.hidden_from(a, b), out.done, "action {}", out.n);
            found += usize::from(!out.done);
        }
        assert!(found > 0, "the actor was detected at least once");
    }

    /// Going somewhere while on the way is an ordinary failure with its own reason, not an engine
    /// error: no gap, and the journey goes on.
    #[test]
    fn a_traveller_cannot_go_to_a_place_and_that_is_no_gap() {
        use we_contracts::scales::TravelMode;
        use we_contracts::space::Transit;
        use we_core::id::PlaceId;
        let or = oracles(false);
        let (mut st, ids) = world(50, &or);
        let me = ids[2];
        let who = ActorId::Person(me);
        let (from, to, elsewhere) = (PlaceId(9001), PlaceId(9002), PlaceId(9003));
        st.whereabouts.remove(who);
        st.whereabouts.place(who, from, None, None).expect("placed");
        let depart = st.now;
        let arrive = depart.saturating_add(Span::minutes(30));
        apply_effects(&mut st, &or, &[Effect::Transit { who, transit: Transit { frm: from, to, depart, arrive, mode: TravelMode::Foot } }], None, depart).expect("transit");
        let gaps = st.gaps.len();
        let go = |place: PlaceId| {
            let mut r = req(me, "go_to_place");
            r.target = Some(TargetRef::Place(place));
            r
        };
        for place in [elsewhere, from, to] {
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &go(place), None);
            assert!(!out.done && out.n > 0 && out.effects.is_empty(), "{place:?}: {out:?}");
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("travelling"), "{place:?}");
            assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{place:?}: {ev:?}");
        }
        assert_eq!(st.gaps.len(), gaps);
        assert_eq!(st.whereabouts.where_is(who).and_then(|w| w.transit.as_ref()).map(|t| t.to), Some(to));
        // Arrived: the same request works again.
        st.whereabouts.settle(arrive);
        let (here, _) = run(&mut st, &or, &mut NoExecutor, &go(to), None);
        assert_eq!(here.verdict.reason.as_ref().map(|c| c.as_str()), Some("already_here"));
        let (gone, _) = run(&mut st, &or, &mut NoExecutor, &go(elsewhere), None);
        assert!(gone.done, "{:?}", gone.verdict);
        assert_eq!(st.whereabouts.place_of(who), Some(elsewhere));
    }

    /// The dead keep their body but are no opponent: the judge refuses the contest, nothing is rolled
    /// and no trace is left on them.
    #[test]
    fn a_dead_person_is_no_opponent() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(48, &or);
        let at = st.now;
        crate::life::apply_deaths(&mut st, &[(other, "test".to_string())], at);
        assert!(st.people.get(other).is_some_and(|p| !p.core.alive && p.body.is_some()));
        for verb in ["hide", "lie", "wrestle"] {
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &against(me, other, verb, serde_json::json!({})), None);
            assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("versus.sheet"), "{verb}");
            assert!(!out.done && out.n == 0 && out.check.is_none() && ev.is_empty(), "{verb}: {ev:?}");
        }
        assert_eq!(st.act.n, 0);
        assert!(st.marks.lies.is_empty() && st.marks.grabs.is_empty() && st.marks.hidden.is_empty());
    }

    /// An accepted action whose check or contest cannot be rolled is not done: a stable reason, no
    /// degree, no effects, and the text of the error as a gap. The judge lets no such request through,
    /// so the tool of an accepted verdict is broken here.
    #[test]
    fn an_action_that_cannot_be_rolled_is_not_done() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(49, &or);
        let cases = [
            ("check", serde_json::json!({"skill": "attention"}), "check.error"),
            ("hide", serde_json::json!({}), "contest.error"),
            ("lie", serde_json::json!({}), "contest.error"),
            ("wrestle", serde_json::json!({}), "contest.error"),
        ];
        for (verb, args, reason) in cases {
            let mut r = with_args(req(me, verb), args);
            r.versus = (verb != "check").then_some(ActorId::Person(other));
            let row = entry(verb).expect("row");
            let judged = facts_of(&st, &or, &r, Some(row), None);
            let mut verdict = verdict_of(&judged, Some(row));
            assert!(verdict.ok, "{verb}: {verdict:?}");
            verdict.check.as_mut().expect("spec").tool = SimpleValue::of(&serde_json::json!({"quality": "x"})).expect("tool");
            let (out, ev) = carry_out(&mut st, &or, &mut NoExecutor, &r, Accepted { pid: me, entry: row, judged, verdict, species_gap: None });
            assert!(!out.done && out.n > 0, "{verb}");
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some(reason), "{verb}");
            assert_eq!(out.degree, None, "{verb}");
            assert_eq!(out.check.as_ref().map(|c| c.keys().map(String::as_str).collect::<Vec<_>>()), Some(vec!["skill"]), "{verb}");
            assert!(out.effects.is_empty(), "{verb}: {:?}", out.effects);
            assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.handler:") && code.contains(reason))), "{verb}: {ev:?}");
        }
        assert!(st.marks.lies.is_empty() && st.marks.grabs.is_empty() && st.marks.hidden.is_empty());
    }

    /// w1 3.7.1 step 5: a hider that gives no signal cannot be noticed; without `signal` the
    /// observer's attention alone counts.
    #[test]
    fn the_signal_of_a_hider_reaches_the_contest() {
        let or = oracles(false);
        let (st, me, other) = contest_world(43, &or);
        let lost = |args: serde_json::Value| {
            let r = against(me, other, "hide", args);
            let j = facts_of(&st, &or, &r, entry("hide"), None);
            let spec = verdict_of(&j, entry("hide")).check.expect("spec");
            let args = j.contest.clone().expect("args");
            (1..=60).filter(|n| contest_after(&st, &or, *n, &args, &spec, &r, &j).expect("contest").won == Some(false)).count()
        };
        assert_eq!(lost(serde_json::json!({"signal": {"distance_m": 5.0, "size_m": 1.7, "occluded": true}})), 0);
        assert!(lost(serde_json::json!({})) > 0);
    }

    /// Malformed contest args are refused by the judge: no number, no roll, no default in their place
    /// (DECISIONS.md 32).
    #[test]
    fn malformed_contest_args_are_refused() {
        let or = oracles(false);
        let (mut st, me, other) = contest_world(44, &or);
        let cases = [
            ("hide", serde_json::json!({"active": "yes"})),
            ("hide", serde_json::json!({"signal": 5})),
            ("hide", serde_json::json!({"signal": {"distance_m": -1.0}})),
            ("lie", serde_json::json!({"plausibility": "high"})),
            ("lie", serde_json::json!({"evidence": [1]})),
            // Not an object.
            ("lie", serde_json::json!("plausibility=30")),
            ("lie", serde_json::json!([30, 0])),
            ("hide", serde_json::json!(true)),
            ("wrestle", serde_json::json!(5)),
            // A key the contest does not have.
            ("lie", serde_json::json!({"plausability": 30})),
            ("hide", serde_json::json!({"plausibility": 30})),
            ("wrestle", serde_json::json!({"active": true})),
            // A forced move is named by the request, not by its args.
            ("wrestle", serde_json::json!({"forced": true})),
        ];
        for (verb, args) in cases {
            let r = against(me, other, verb, args);
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
            assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("args.value"), "{verb}: {:?}", r.args);
            assert!(!out.done && out.n == 0 && ev.is_empty());
        }
        assert_eq!(st.act.n, 0);
    }

    /// p6 3.18 / w1 3.7.1 step 5: a plain check rolls under `key_of(n, "a")`.
    #[test]
    fn a_plain_check_rolls_under_the_act_key() {
        let or = oracles(false);
        let (mut st, ids) = world(45, &or);
        let me = ids[0];
        for _ in 0..12 {
            let mut r = with_args(req(me, "check"), serde_json::json!({"skill": "attention"}));
            r.target = Some(TargetRef::Actor(ActorId::Person(ids[1])));
            r.versus = Some(ActorId::Person(ids[1]));
            let sheet = facts_of(&st, &or, &r, entry("check"), None).sheet.expect("sheet");
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
            // The row names the target of the request, and an opponent only for a contest.
            assert!(matches!(ev.first(), Some(SimEvent::Action { target, versus: None, .. }) if *target == r.target), "{ev:?}");
            let key = act_key(out.n, Role::Actor).expect("key");
            let want = or.judge.check(&sheet, SkillId::ATTENTION, &DiceSource::new(st.seed, DiceScope::Act), &key, &CheckCtx::default()).expect("check");
            assert_eq!(out.degree, Some(want.degree()));
        }
    }

    /// w1 3.7.1 step 6: a refused effect batch says so in the verdict, and its text is a gap.
    #[test]
    fn a_refused_batch_names_its_reason_and_reports_the_text() {
        use we_mind::person::money::{Home, Housing};
        let or = oracles(false);
        let (mut st, ids) = world(22, &or);
        let me = ids[2];
        let today = st.clock_of(me).local(st.now).day;
        {
            let p = st.people.get_mut(me).expect("me");
            p.econ.wallet.cash = Money(10_000);
            // A landlord no store knows: the router refuses the payment.
            p.econ.home = Some(Home { place: None, housing: Housing::Rented, rent: Money(50), paid_to: we_core::time::LocalDay(today.0 - 3), landlord: Party::Person(PersonId(987_654_321)) });
        }
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
        assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("handler.pay_rent"));
        assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("effects.refused"));
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.effects:"))), "{ev:?}");
        // The same failure with another text (another landlord) is the same gap: the saved list of
        // gaps does not grow with every new id or amount.
        let gaps = st.gaps.len();
        if let Some(h) = st.people.get_mut(me).and_then(|p| p.econ.home.as_mut()) {
            h.landlord = Party::Person(PersonId(987_654_322));
        }
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(me, "pay_rent"), None);
        assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("effects.refused"));
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{ev:?}");
        assert_eq!(st.gaps.len(), gaps);
    }

    /// Too little money or too few things is an ordinary refusal with its own reason, not a gap.
    #[test]
    fn a_shortage_is_a_refusal_and_not_a_gap() {
        use we_mind::person::money::{goods, Stock};
        let or = oracles(false);
        let (mut st, ids) = world(23, &or);
        let (me, other) = (ids[2], ids[1]);
        for pid in [me, other] {
            // Nobody is placed, so the pair counts as being together (w1 3.29).
            st.whereabouts.remove(ActorId::Person(pid));
        }
        {
            let p = st.people.get_mut(me).expect("me");
            p.econ.wallet.cash = Money(37);
            p.econ.stock = Stock::default();
        }
        let gaps = st.gaps.len();
        let cases = [("money", 500, "cost.money"), ("money", 501, "cost.money"), ("money", 502, "cost.money"), (goods::GROCERIES, 3, "cost.things")];
        for (what, amount, reason) in cases {
            let mut r = with_args(req(me, "give"), serde_json::json!({"what": what, "amount": amount}));
            r.target = Some(TargetRef::Actor(ActorId::Person(other)));
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
            assert!(!out.done && out.n > 0 && out.effects.is_empty(), "{what} {amount}: {out:?}");
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some(reason), "{what} {amount}");
            assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{what} {amount}: {ev:?}");
        }
        assert_eq!(st.gaps.len(), gaps);
        assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(37));
    }

    /// The reason of a refused batch is the error the router gave: a batch refused for its item is an
    /// engine error, also when its transfer could not be paid either.
    #[test]
    fn a_batch_refused_for_its_item_is_no_shortage_of_money() {
        struct Batch(Vec<Effect>);
        impl ActExecutor for Batch {
            fn execute(&mut self, _st: &mut WorldState, _or: &WorldOracles, _call: &PortCall<'_>) -> HookResult {
                HookResult { ok: true, effects: self.0.clone(), time: None, event: SimpleValue::NULL, reason: None, money: Money::ZERO, things: Vec::new() }
            }
        }
        let or = oracles(false);
        let (mut st, ids) = world(51, &or);
        let me = ids[2];
        st.people.get_mut(me).expect("me").econ.wallet.cash = Money(37);
        let unpaid = Effect::Money { from: Party::Person(me), to: Party::Person(ids[1]), amount: Money(500) };
        let stale = Effect::ItemHidden { item: we_core::id::ItemId(987_654_321), hidden: true };
        let is_gap = |e: &SimEvent| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.effects:") && code.contains("no item"));
        for (effects, reason, gap) in [(vec![unpaid.clone(), stale], "effects.refused", true), (vec![unpaid], "cost.money", false)] {
            let (out, ev) = run(&mut st, &or, &mut Batch(effects), &req(me, "kneel"), None);
            assert!(!out.done && out.n > 0 && out.effects.is_empty(), "{out:?}");
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some(reason));
            assert_eq!(ev.iter().any(is_gap), gap, "{reason}: {ev:?}");
        }
        assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(37));
    }

    /// w1 3.29: only a missing amount is 1 (and a missing thing money); a malformed one moves nothing.
    #[test]
    fn malformed_args_of_an_exchange_move_nothing() {
        let or = oracles(false);
        let (mut st, ids) = world(52, &or);
        let (me, other) = (ids[2], ids[1]);
        for pid in [me, other] {
            st.whereabouts.remove(ActorId::Person(pid));
            let econ = &mut st.people.get_mut(pid).expect("person").econ;
            econ.wallet.cash = Money(1000);
            econ.stock = we_mind::person::money::Stock::start();
        }
        let groceries = we_mind::person::money::goods::GROCERIES;
        let deal = |verb: &str, args: serde_json::Value| {
            let mut r = with_args(req(me, verb), args);
            r.target = Some(TargetRef::Actor(ActorId::Person(other)));
            r
        };
        let econs = |st: &WorldState| [me, other].map(|p| st.people.get(p).expect("person").econ.clone());
        let before = econs(&st);
        let cases = [
            ("give", serde_json::json!({"what": "money", "amount": "500"}), "args.amount"),
            ("give", serde_json::json!({"what": "money", "amount": 2.5}), "args.amount"),
            ("give", serde_json::json!({"what": 5, "amount": 3}), "args.what"),
            ("give", serde_json::json!(500), "args.amount"),
            ("sell", serde_json::json!({"what": groceries, "amount": "2", "price": 5}), "args.amount"),
            ("buy_from", serde_json::json!({"what": groceries, "amount": [2], "price": 5}), "args.amount"),
        ];
        for (verb, args, reason) in cases {
            let r = deal(verb, args);
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
            assert!(!out.done && out.effects.is_empty(), "{verb} {:?}: {out:?}", r.args);
            assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some(reason), "{verb} {:?}", r.args);
            assert_eq!(econs(&st), before, "{verb} {:?}", r.args);
        }
        // Not named (or null): one coin.
        for (args, left) in [(serde_json::json!({}), 999), (serde_json::json!({"what": null, "amount": null}), 998)] {
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &deal("give", args), None);
            assert!(out.done, "{:?}", out.verdict);
            assert_eq!(st.people.get(me).expect("me").econ.wallet.cash, Money(left));
        }
    }

    /// A site id out of range is an unknown place, not the site its low bits name.
    #[test]
    fn a_site_id_out_of_range_is_an_unknown_place() {
        let or = oracles(false);
        let (mut st, ids) = world(53, &or);
        let me = ids[2];
        let (home, there) = (crate::tests::site_a(), crate::tests::site_b());
        let (cell, nth) = (u64::from(there.cell.0), u64::from(there.nth));
        for (cell, nth) in [((1 << 32) + cell, nth), (cell, (1 << 16) + nth)] {
            let r = with_args(req(me, "travel"), serde_json::json!({"cell": cell, "nth": nth}));
            let (out, _) = run(&mut st, &or, &mut NoExecutor, &r, None);
            assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("place.unknown"), "{cell} {nth}");
            assert_eq!(st.people.get(me).expect("me").core.site, home, "{cell} {nth}");
        }
    }

    /// w1 3.21.5: a malformed or negative road is an error and no route a refusal; a road that is not
    /// named comes from the world, and an unknown one is reported.
    #[test]
    fn going_to_a_place_takes_a_real_road() {
        use we_core::id::PlaceId;
        struct Road(Option<f64>);
        impl crate::oracles::RoadOracle for Road {
            fn road_minutes(&self, _site: SiteId, _from: PlaceId, _to: PlaceId, _pace: &WalkPace) -> Option<f64> {
                self.0
            }
        }
        let (from, to) = (PlaceId(9001), PlaceId(9002));
        // The road the world knows, the args, and the minutes taken or the reason of the failure.
        let cases = [
            (Some(17.4), serde_json::json!({"road_min": 12.5}), Err("args.road_min")),
            (Some(17.4), serde_json::json!({"road_min": "40"}), Err("args.road_min")),
            (Some(17.4), serde_json::json!({"road_min": -30}), Err("args.road_min")),
            (Some(17.4), serde_json::json!({"road_min": 40}), Ok(40)),
            (Some(17.4), serde_json::json!({}), Ok(18)),
            (Some(17.4), serde_json::json!({"road_min": null}), Ok(18)),
            (Some(f64::INFINITY), serde_json::json!({}), Err("place.no_road")),
            (None, serde_json::json!({}), Ok(0)),
        ];
        for (road, args, want) in cases {
            let mut or = oracles(false);
            or.roads = Some(std::sync::Arc::new(Road(road)));
            let (mut st, ids) = world(54, &or);
            let who = ActorId::Person(ids[2]);
            st.whereabouts.remove(who);
            st.whereabouts.place(who, from, None, None).expect("placed");
            let mut r = with_args(req(ids[2], "go_to_place"), args);
            r.target = Some(TargetRef::Place(to));
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &r, None);
            let got = if out.done { Ok(out.cost.minutes) } else { Err(out.verdict.reason.as_ref().map_or("", |c| c.as_str())) };
            assert_eq!(got, want, "{road:?} {:?}", r.args);
            assert_eq!(st.whereabouts.place_of(who), Some(if want.is_ok() { to } else { from }), "{road:?} {:?}", r.args);
            let unknown = ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.road:")));
            assert_eq!(unknown, road.is_none(), "{road:?} {:?}: {ev:?}", r.args);
        }
    }

    /// A person whose stored data make no sheet is refused, and the reason is reported once with its
    /// name: as the actor, as the opponent and in the turns of the scheduler. A person without a body is
    /// refused too, but that is no fault to report.
    #[test]
    fn a_person_whose_sheet_cannot_be_made_is_a_gap() {
        let or = oracles(false);
        let bad_world = || {
            let (mut st, ids) = world(55, &or);
            st.people.get_mut(ids[0]).expect("bad").econ.job.as_mut().expect("a cook has a job").years = Some(-1.0);
            (st, ids[0], ids[2])
        };
        let gaps = |ev: &[SimEvent], who: PersonId| ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with(&format!("sim.action.sheet:{who:?}:")))).count();
        let (mut st, bad, good) = bad_world();
        for (verb, news) in [("eat", 1), ("sleep", 0)] {
            let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(bad, verb), None);
            assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("actor.sheet"), "{verb}");
            assert_eq!((out.n, gaps(&ev, bad), ev.len()), (0, news, news), "{verb}: {ev:?}");
        }
        let (mut st, ..) = bad_world();
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &against(good, bad, "hide", serde_json::json!({})), None);
        assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("versus.sheet"));
        assert_eq!((gaps(&ev, bad), ev.len()), (1, 1), "{ev:?}");
        let (mut st, ..) = bad_world();
        let clock = st.now.saturating_add(Span::minutes(1440));
        let (_, ev) = crate::agents::run_npcs(&mut st, &or, &mut NoExecutor, clock, 1000);
        assert_eq!(gaps(&ev, bad), 1, "{ev:?}");
        // No body: refused without a gap.
        st.people.get_mut(good).expect("good").body = None;
        let (out, ev) = run(&mut st, &or, &mut NoExecutor, &req(good, "wait"), None);
        assert_eq!(out.verdict.code.as_ref().map(|c| c.as_str()), Some("actor.sheet"));
        assert!(ev.is_empty(), "{ev:?}");
    }
}

#[cfg(test)]
mod species_tests {
    use super::*;
    use crate::ports::LocalExecutor;
    use crate::state::{PersonInit, SiteState};
    use std::sync::Arc;
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::SpeciesId;
    use we_contracts::world::{Biosphere, CosmicYear};
    use we_core::id::{CellId, WorldSeed};
    use we_cosmos::service::{CosmosConfig, PlanetCosmosService};

    /// A world with one adult, on a planet with two native species: 78 just grips, 79 does not.
    fn native_world() -> (WorldState, WorldOracles, PersonId) {
        let mut or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let mut st = WorldState::new(WorldSeed(3), now);
        let site = SiteId { cell: CellId(9), nth: 1 };
        st.add_site(SiteState::new(site, 45.0, 10.0, now));
        let init = PersonInit { age: Some(30.0), occupation: Some("cook".into()), ..PersonInit::new("action.native", site) };
        let who = st.add_person(&or, init).unwrap().0;
        let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, ..CosmosConfig::default() }).unwrap();
        let planet = cosmos.try_genesis_world(WorldSeed(1), &GenesisSpec::default()).unwrap();
        let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
        let native = |id, manipulator| SpeciesProfile { species_id: SpeciesId(id), is_human: false, manipulator, ..we_cosmos::life::species::human_profile() };
        model.biosphere = Some(Biosphere {
            planet: model.refs.clone(),
            epoch: 0,
            year: CosmicYear(0.0),
            species: vec![native(78, we_contracts::acts::SpeciesCaps::GRIP_MIN), native(79, 0.12)],
            shares: vec![0.5, 0.5],
            genesis: true,
        });
        or.model = Some(Arc::new(model));
        (st, or, who)
    }

    /// The person becomes one of `species` with `gear` as the only gear.
    fn become_native(st: &mut WorldState, who: PersonId, species: Option<SpeciesId>, gear: Option<&str>) {
        let p = st.people.get_mut(who).unwrap();
        p.core.species = species;
        p.ext.gear = gear.map(|g| (g.to_string(), 1)).into_iter().collect();
    }

    fn req(who: PersonId, verb: &str) -> ActionRequest {
        ActionRequest::new(ActorId::Person(who), VerbKey::new(verb).unwrap())
    }

    /// w1 3.7.2 `needs_ok`: the hands are those of the species, less the busy ones. With the human
    /// two for everybody species 79 bandages, drinks and climbs.
    #[test]
    fn the_hands_of_the_species_gate_the_hand_verbs() {
        let (mut st, mut or, who) = native_world();
        let needs = Some(RefusalCode::BodyNeeds.code().to_string());
        let mut refusal = |or: &WorldOracles, species: Option<u64>, gear: Option<&str>, verb: &str| {
            become_native(&mut st, who, species.map(SpeciesId), gear);
            let v = judge(&st, or, &req(who, verb));
            v.code.filter(|_| !v.ok).map(|c| c.as_str().to_string())
        };
        // One-handed and two-handed verbs of a species that grips, then of the human card.
        for species in [Some(78), Some(HUMAN_SPECIES.0), None, Some(99)] {
            assert_eq!(refusal(&or, species, None, "bandage"), None, "{species:?}");
            assert_eq!(refusal(&or, species, None, "climb_over"), None, "{species:?}");
            assert_eq!(refusal(&or, species, Some("sword"), "bandage"), None, "{species:?}: one hand is free");
            assert_eq!(refusal(&or, species, Some("sword"), "climb_over"), needs, "{species:?}: a sword in one hand");
            assert_eq!(refusal(&or, species, Some("bow"), "bandage"), needs, "{species:?}: a bow in both");
        }
        for verb in ["bandage", "tourniquet", "drink_alcohol", "climb_over"] {
            assert_eq!(refusal(&or, Some(79), None, verb), needs, "{verb} without hands");
        }
        assert_eq!(refusal(&or, Some(79), None, "kneel"), None, "no hands needed");
        // A bare world has no biosphere to read: the human card.
        or.model = None;
        assert_eq!(refusal(&or, Some(79), None, "bandage"), None);
    }

    #[test]
    fn a_body_without_hands_is_offered_no_hand_verb_and_runs_none() {
        let (mut st, or, who) = native_world();
        become_native(&mut st, who, Some(SpeciesId(79)), None);
        for (verb, v) in menu(&st, &or, who) {
            assert!(!v.ok || entry(verb).unwrap().hands == 0, "{verb} is on the menu of a body without hands");
        }
        let body = |st: &WorldState| serde_json::to_string(st.people.get(who).unwrap().body.as_ref().unwrap()).unwrap();
        let before = body(&st);
        let (out, _) = run(&mut st, &or, &mut LocalExecutor, &req(who, "drink_alcohol"), None);
        assert!(!out.done, "{:?}", out.verdict);
        assert_eq!(body(&st), before);
        become_native(&mut st, who, Some(SpeciesId(78)), None);
        let (out, _) = run(&mut st, &or, &mut LocalExecutor, &req(who, "drink_alcohol"), None);
        assert!(out.done, "{:?}", out.verdict);
        assert_ne!(body(&st), before);
        assert!(st.gaps.seen().all(|(c, _)| c.as_str() != "world.dispatch.species"), "both species are listed: {:?}", st.gaps);
    }

    /// A species the biosphere does not list has human hands and is reported once, by `run`, and
    /// only for a verb that needs hands; a refused run reports it too.
    #[test]
    fn a_species_missing_from_the_biosphere_is_a_gap() {
        let gaps = |ev: &[SimEvent]| ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("world.dispatch.species"))).count();
        for (gear, done) in [(None, true), (Some("bow"), false)] {
            let (mut st, or, who) = native_world();
            become_native(&mut st, who, Some(SpeciesId(99)), gear);
            let (_, ev) = run(&mut st, &or, &mut LocalExecutor, &req(who, "kneel"), None);
            assert_eq!(gaps(&ev), 0);
            let (out, ev) = run(&mut st, &or, &mut LocalExecutor, &req(who, "drink_alcohol"), None);
            assert_eq!((out.done, gaps(&ev)), (done, 1), "{:?}", out.verdict);
            let (_, ev) = run(&mut st, &or, &mut LocalExecutor, &req(who, "drink_alcohol"), None);
            assert_eq!(gaps(&ev), 0, "once");
        }
    }
}

/// w1 3.7.5, s06 3.23: a short act without a time of its own takes the time of the actor's body.
#[cfg(test)]
mod duration_tests {
    use super::*;
    use crate::ports::LocalExecutor;
    use crate::tests::{oracles, req, with_args, world};
    use we_body::types::Wound;
    use we_contracts::keys::SpecKey;
    use we_contracts::scales::{ItemKind, ItemSize, Posture, WoundKind};
    use we_core::id::WoundId;
    use we_core::scale::BodyPart;

    /// The postman of the shared world (27 years), his hands covered (0) or bare (1).
    fn postman(or: &WorldOracles, hand_exposure: f64) -> (WorldState, PersonId) {
        let (mut st, ids) = world(91, or);
        body(&mut st, ids[2]).thermal.hand_exposure = hand_exposure;
        (st, ids[2])
    }

    fn body(st: &mut WorldState, who: PersonId) -> &mut we_body::body::Body {
        st.people.get_mut(who).and_then(|p| p.body.as_mut()).expect("body")
    }

    fn wounded(st: &mut WorldState, who: PersonId, severity: u8) {
        let w = Wound::new(WoundId(1), BodyPart::LeftLeg, WoundKind::Cut, severity, 5.0, st.now);
        body(st, who).wounds.push(w);
    }

    fn thing_in(st: &mut WorldState, who: PersonId, slot: PersonSlot) -> ItemId {
        let (key, me) = (SpecKey::new("knife").expect("key"), ActorId::Person(who));
        st.items.create(&mut st.ids, ItemKind::Weapon, key, 0.3, ItemSize::Small, ItemAt::Person { slot, holder: me }, Some(me))
    }

    /// Seconds of the act, which has to succeed.
    fn seconds(mut st: WorldState, or: &WorldOracles, r: &ActionRequest) -> f64 {
        let (out, ev) = run(&mut st, or, &mut LocalExecutor, r, None);
        assert!(out.done, "{:?}", out.verdict);
        assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action"))), "{ev:?}");
        out.cost.seconds
    }

    #[test]
    fn cold_hands_bandage_and_draw_slower() {
        let or = oracles(false);
        for verb in ["bandage", "draw"] {
            let [warm, cold] = [0.0, 1.0].map(|exposure| {
                let (mut st, me) = postman(&or, exposure);
                wounded(&mut st, me, 2);
                let knife = thing_in(&mut st, me, PersonSlot::Belt);
                let r = if verb == "draw" { with_args(req(me, verb), serde_json::json!({ "item": knife })) } else { req(me, verb) };
                seconds(st, &or, &r)
            });
            let table = if verb == "draw" { 1.0 } else { or.body.cfg.action_s.pressure_bandage };
            assert!(warm >= table && warm < 1.5 * table, "{verb}: {warm}");
            assert!(cold > 1.5 * warm && cold.is_finite(), "{verb}: {warm} -> {cold}");
        }
    }

    #[test]
    fn a_draw_takes_the_time_of_the_slot_the_thing_is_in() {
        let or = oracles(false);
        let from = |slot: PersonSlot| {
            let (mut st, me) = postman(&or, 0.0);
            let knife = thing_in(&mut st, me, slot);
            seconds(st, &or, &with_args(req(me, "draw"), serde_json::json!({ "item": knife })))
        };
        let (belt, bag) = (from(PersonSlot::Belt), from(PersonSlot::Bag));
        // whole milliseconds
        assert!((bag - 8.0 * belt).abs() < 0.01, "{belt}, {bag}");
        // a thing in no carry slot has no time: that is told
        let (mut st, me) = postman(&or, 0.0);
        let worn = thing_in(&mut st, me, PersonSlot::Worn);
        let (out, ev) = run(&mut st, &or, &mut LocalExecutor, &with_args(req(me, "draw"), serde_json::json!({ "item": worn })), None);
        assert!(out.done && out.cost.seconds == 0.0, "{out:?}");
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.action.no_seconds"))), "{ev:?}");
    }

    /// Who lies takes time to stand up, who does not needs none, and who has no leg to stand on stays down.
    #[test]
    fn who_cannot_rise_stays_down() {
        let or = oracles(false);
        let lying = |severity: Option<u8>| {
            let (mut st, me) = postman(&or, 0.0);
            body(&mut st, me).posture = Posture::LieDown;
            if let Some(s) = severity {
                wounded(&mut st, me, s);
            }
            (st, me)
        };
        let (st, me) = lying(None);
        assert!(seconds(st, &or, &req(me, "stand")) > 0.0);
        // laid down by an act of the world
        let (mut st, me) = postman(&or, 0.0);
        assert!(run(&mut st, &or, &mut LocalExecutor, &req(me, "lie_down"), None).0.done);
        assert!(seconds(st, &or, &req(me, "stand")) > 0.0);
        let (st, me) = postman(&or, 0.0);
        assert_eq!(seconds(st, &or, &req(me, "stand")), 0.0);
        let (mut st, me) = lying(Some(5));
        let (out, _) = run(&mut st, &or, &mut LocalExecutor, &req(me, "stand"), None);
        assert!(!out.done && out.effects.is_empty(), "{out:?}");
        assert_eq!(out.verdict.reason.as_ref().map(|c| c.as_str()), Some("body.impossible"));
        assert_ne!(st.people.get(me).and_then(|p| p.ext.posture), Some(Posture::Stand));
    }

    #[test]
    fn a_person_without_a_body_takes_the_time_of_the_reference_body() {
        let or = oracles(false);
        let (mut st, me) = postman(&or, 1.0);
        let r = req(me, "take");
        let own = person_seconds(&st, &or, me, &r, "take", st.now).expect("a known key");
        st.people.get_mut(me).expect("postman").body = None;
        let reference = person_seconds(&st, &or, me, &r, "take", st.now);
        assert_eq!(reference, Some(or.body.cfg.action_s.take));
        assert!(own > or.body.cfg.action_s.take, "cold hands of his own: {own}");
        assert_eq!(person_seconds(&st, &or, me, &r, "no_such_key", st.now), None);
    }
}

#[cfg(test)]
mod walk_tests {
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

    /// DECISIONS.md 54: an unknown road takes 0 minutes in daily life, and the world says so, once.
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
            Some(WeatherSample { air_c: 10.0, rh: 0.8, wind_m_s: 1.0, cloud: 0.9, precip_mm_h: 4.0, snow_mm_h: 0.0, fog: false })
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
