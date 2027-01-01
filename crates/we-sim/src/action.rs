//! World-level action pipeline (w1 3.7, 8.7): static catalogue, typed refusal codes, pure
//! `decide`, and `run` = judge -> number -> roll -> handler -> effects -> one action event, followed
//! by the events of what it did.
//! Every action has a duration and an actor-local start time; nothing here moves the world
//! clock (w1 8.1).
use crate::effects::apply_effects;
use crate::error::{bad, SimError, SimResult};
use crate::events::SimEvent;
use crate::oracles::{RoadTime, TripUnavailable, WalkPace, WorldOracles};
use crate::state::{ControlKind, Journey, WorldState};
use serde::{Deserialize, Serialize};
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_body::params::BodyParams;
use we_body::timing::{ActionKind, TimingView};
use we_checks::body_ref::REF_REACTION_MS;
use we_checks::resolve::{act_key, CheckResult, Role};
use we_checks::senses::Signal;
use we_checks::{Actor, CheckCtx, CheckError, DiceScope, DiceSource, Tool};
use we_contracts::actions::{
    ActionRequest, CheckSpec, CodeKey, Cost, Outcome, TargetRef, Verdict, KEY_REPEAT,
};
use we_contracts::effect::{Effect, FactRef, FoodAt, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::{GoodId, SpecKey, VerbKey};
use we_contracts::scales::{PersonSlot, PlaceKind, RefuseReason, TravelMode};
use we_contracts::simple::SimpleValue;
use we_contracts::world::{SpeciesProfile, Trip};
use we_contracts::world_acts::{ActTargetKind, HookResult};
use we_core::gap::Gap;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_hazards::local as hz;
use we_mind::person::money::SitePrices;
use we_mind::person::trades;
use we_mind::person::verbs::{self, OpenCtx, ResourceLaw, VerbArgs, VerbPlan};
use we_mind::{EffectSource, MindError};

/// The verbs of care a person plans by himself (we-mind planner steps).
pub use we_mind::agency::planner::{BANDAGE, PRESS, RELEASE_TOURNIQUET, SEEK_CARE, TEND};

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
    /// \[NEW\] The actor is unconscious.
    BodySenseless,
    /// \[NEW\] The actor sleeps.
    BodyAsleep,
    BodyNeeds,
    BodyUsing,
    BodyImpossible,
    /// \[NEW\] Somebody holds him and the act leads elsewhere (`marks::held_fast`).
    BodyHeld,
    PlaceUnknown,
    PlaceNoRoad,
    /// \[NEW\] Whom he wants to talk to is not where he is.
    TargetAway,
    /// \[NEW\] Whom he wants to talk to sleeps or is unconscious.
    TargetAsleep,
    /// \[NEW\] A journey to the settlement he is in.
    AlreadyHere,
    /// \[NEW\] He is under way between two settlements.
    Travelling,
    /// \[NEW\] custody law (w1 7.8): a held person may only do restoring verbs.
    LawCustody,
    /// \[NEW\] A soldier does not leave his service for a journey.
    LawService,
    ActorEcon,
    BodyExhausted,
    ArgsValue,
    PlaceClosed,
    CostThings,
    CostMoney,
    /// \[NEW\] Nobody can dress his wound (`care::healer`).
    Care(crate::care::NoCare),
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
            RefusalCode::BodySenseless => "body.senseless",
            RefusalCode::BodyAsleep => "body.asleep",
            RefusalCode::BodyNeeds => "body.needs",
            RefusalCode::BodyUsing => "body.using",
            RefusalCode::BodyImpossible => "body.impossible",
            RefusalCode::BodyHeld => "body.held",
            RefusalCode::PlaceUnknown => "place.unknown",
            RefusalCode::PlaceNoRoad => "place.no_road",
            RefusalCode::TargetAway => "target.away",
            RefusalCode::TargetAsleep => "target.asleep",
            RefusalCode::AlreadyHere => "already_here",
            RefusalCode::Travelling => "travelling",
            RefusalCode::LawCustody => "law.custody",
            RefusalCode::LawService => "law.service",
            RefusalCode::ActorEcon => "actor.econ",
            RefusalCode::BodyExhausted => "body.exhausted",
            RefusalCode::ArgsValue => "args.value",
            RefusalCode::PlaceClosed => "place.closed",
            RefusalCode::CostThings => "cost.things",
            RefusalCode::CostMoney => "cost.money",
            RefusalCode::Care(why) => why.code(),
            RefusalCode::Hidden => "world",
        }
    }
    /// Name of the law that produced the code (w1 3.7.3 order: integrity, body, place, custody, resources).
    pub const fn law(self) -> &'static str {
        match self {
            RefusalCode::KeyRepeat => "key",
            RefusalCode::ActorUnknown
            | RefusalCode::ActorDead
            | RefusalCode::VerbUnknown
            | RefusalCode::TargetUnknown
            | RefusalCode::ActorSheet
            | RefusalCode::ArgsSkill
            | RefusalCode::ArgsDifficulty
            | RefusalCode::VersusNone
            | RefusalCode::VersusSheet => "integrity",
            RefusalCode::BodySenseless
            | RefusalCode::BodyAsleep
            | RefusalCode::BodyNeeds
            | RefusalCode::BodyUsing
            | RefusalCode::BodyImpossible
            | RefusalCode::BodyHeld
            | RefusalCode::TargetAsleep => "body",
            RefusalCode::PlaceUnknown
            | RefusalCode::PlaceNoRoad
            | RefusalCode::TargetAway
            | RefusalCode::AlreadyHere
            | RefusalCode::Travelling => "place",
            RefusalCode::LawCustody | RefusalCode::LawService => "custody",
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
        Verdict {
            ok: false,
            code: CodeKey::new(self.code()).ok(),
            law: CodeKey::new(self.law()).ok(),
            reason: None,
            cost: None,
            check: None,
        }
    }
}

impl core::fmt::Display for RefusalCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.code())
    }
}

/// \[NEW\] Why a request came to nothing, for the actor. The reason of a handler goes before the code of
/// the verdict, which is then only "handler.<verb>". Ok(None) = it was accepted. Err = a code without a row
/// here: the caller reports it.
pub fn refuse_reason(v: &Verdict) -> Result<Option<RefuseReason>, String> {
    use RefuseReason as R;
    if v.ok {
        return Ok(None);
    }
    let Some(code) = v.reason.as_ref().or(v.code.as_ref()) else {
        return Err("no code".to_string());
    };
    Ok(Some(match code.as_str() {
        "law.custody" => R::LawCustody,
        "law.service" => R::LawService,
        "cost.money" | "actor.econ" => R::CostMoney,
        "cost.things" => R::CostThings,
        "place.closed" => R::PlaceClosed,
        "place.no_road" | "place.unknown" | "no_such_place" | "flee.nowhere" => R::PlaceNoRoad,
        "door.locked" => R::PlaceLocked,
        "body.senseless" | "body.asleep" | "body.needs" | "body.impossible" | "actor.dead"
        | "actor.sheet" => R::BodyDown,
        "body.held" => R::BodyHeld,
        "body.using" => R::BodyNoHands,
        "body.exhausted" => R::BodyTired,
        "travelling" => R::BodyPosture,
        "target.unknown" | "no_such" | "item.no_such" | "text.no_item" | "door.no_such"
        | "obligation.none" | "aid.no_patient" | "aid.no_wound" | "thing.none" | "contest.none"
        | "versus.none" | "care.no_healer" | "care.no_wound" | "care.no_bandage"
        | "search.nothing" => R::ThingNone,
        "not_here" | "item.not_here" | "target.away" | "aid.no_reach" => R::ThingNoReach,
        "item.not_held" => R::ThingNotHeld,
        "item.too_heavy" | "item.too_big" | "item.cannot_hold" => R::ThingUnfit,
        "door.no_key" => R::ThingNoTool,
        "door.holds" => R::ExitHeld,
        "already_here" | "door.already" | "door.open" | "door.not_locked" | "sated"
        | KEY_REPEAT => R::Already,
        "detected" | "overpowered" | "seen_through" | "failed" | "fight.failed" => R::ContestLost,
        "trade.no_price" => R::PriceUnknown,
        "target.asleep" | "talk.refused" | "trade.too_low" | "trade.too_high" | "trade.refused" => {
            R::OtherRefused
        }
        "text.illiterate" | "not_understood" | "price_not_named" | "obligation.deed"
        | "verb.unknown" | "actor.unknown" | "args.skill" | "args.difficulty" | "args.value"
        | "args.amount" | "args.minutes" | "args.what" | "args.ethanol_g" | "args.road_min" => {
            R::Unclear
        }
        "world" | "no_engine" | "versus.sheet" | "check.error" | "handler.error"
        | "contest.error" | "effects.refused" => R::World,
        other => return Err(other.to_string()),
    }))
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
    /// \[NEW\] His healer dresses his wound, through the port of first aid.
    SeekCare,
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
    /// \[NEW\] So many times more he can look before he decides (dice of advantage).
    pub looks: u32,
    /// \[NEW\] Needs a fine grip (manipulator >= `we_contracts::world::FINE_GRIP`).
    pub fine: bool,
    /// \[NEW\] A sleeper does it: he sleeps on, or ends his sleep by it.
    pub asleep: bool,
}

const fn e(verb: &'static str, handler: Handler) -> CatalogEntry {
    CatalogEntry {
        verb,
        handler,
        skill: SkillSpec::None,
        difficulty: Difficulty::Average,
        contest: None,
        versus_skill: None,
        target_kind: None,
        hands: 0,
        duration_key: None,
        restore: false,
        looks: 0,
        fine: false,
        asleep: false,
    }
}
const fn port(
    verb: &'static str,
    p: &'static str,
    fixed: &'static str,
    hands: u8,
    target: Option<ActTargetKind>,
    dur: Option<&'static str>,
) -> CatalogEntry {
    CatalogEntry {
        hands,
        target_kind: target,
        duration_key: dur,
        ..e(verb, Handler::Port(p, fixed))
    }
}
const fn contest(verb: &'static str, skill: SkillId, c: Contest, versus: SkillId) -> CatalogEntry {
    CatalogEntry {
        skill: SkillSpec::Fixed(skill),
        contest: Some(c),
        versus_skill: Some(versus),
        ..e(verb, Handler::ContestAfter)
    }
}
const fn house(verb: &'static str, restore: bool) -> CatalogEntry {
    CatalogEntry {
        restore,
        ..e(verb, Handler::Household)
    }
}
const P: Option<ActTargetKind> = Some(ActTargetKind::Person);
const D: Option<ActTargetKind> = Some(ActTargetKind::Door);
/// A thing: the target, else the arg `item` (`thing_of`), so the target can say to whom it goes.
const I: Option<ActTargetKind> = Some(ActTargetKind::Item);

/// The verb of the Flee role (we-mind planner step "flee").
pub const FLEE: &str = "flee";
/// The verb "go to place" (w1 3.21.5): the person walks to the target place.
pub const GO_TO_PLACE: &str = "go_to_place";

/// Where a person flees to at `at`: its shelter (`roof_of`), when it stands somewhere else
/// (integration v2, F4). Nobody runs into a house a hazard has just destroyed: who has no roof
/// left runs out into the nearest place in the open (`RoadOracle::nearest_outdoor`), and comes in
/// again by `way_home`. Who stands in the open already, or never had a home place, stays where it is.
pub fn flee_target(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Option<PlaceId> {
    let p = st.people.get(pid)?;
    let here = crate::agents::where_at(st, pid, at)?;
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
pub(crate) fn roof_of(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    shelter_of(st, pid, at).or_else(|| {
        let p = st.people.get(pid)?;
        let address = p.ext.address.as_ref()?;
        crate::homes::residents_of(st, p.core.site, address)
            .into_iter()
            .filter(|o| *o != pid)
            .find_map(|o| shelter_of(st, o, at))
    })
}

/// The home place of a person when it still gives shelter at `at`. It does not when the hazard
/// ledger of the site has the place burning or uninhabitable (`DISPLACE_LEVEL`), nor when it is the
/// home the person has lost (`Displaced.home`): losing a home changes `ext.address` at once, but
/// `ext.home` names the lost place until the place graph is rebuilt (we-world `refresh_places`,
/// once per standard day). The damage of a house fire is kept by place as well now; the second rule
/// stays for homes that were fled. A child born before that rebuild gets the lost place as its
/// `ext.home` and the record of the loss with it (`vital::births`), so nobody finds the lost home
/// through the child.
fn shelter_of(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    let p = st.people.get(pid)?;
    let home = p.ext.home?;
    let s = st.sites.get(p.core.site)?;
    let lost = p
        .ext
        .displaced
        .as_ref()
        .is_some_and(|d| d.home == Some(home));
    let ruined = hz::damage_of(&s.hazards, home).is_some_and(|d| d.level >= hz::DISPLACE_LEVEL);
    (!lost && !ruined && !hz::burning_at(&s.hazards, home, s.ledger_minute(st.epoch, at)))
        .then_some(home)
}

/// The static catalogue (w1 3.7.4). Verb ids are English keys; rendering is a client concern.
pub static CATALOG: &[CatalogEntry] = &[
    // base
    port("go", "patch.go", "walk", 0, None, None),
    CatalogEntry {
        target_kind: P,
        ..e("meet", Handler::Meet)
    },
    e("travel", Handler::Travel),
    CatalogEntry {
        restore: true,
        ..e("wait", Handler::Wait)
    },
    CatalogEntry {
        skill: SkillSpec::FromArgs,
        ..e("check", Handler::None)
    },
    contest(
        "hide",
        SkillId::STEALTH,
        Contest::StealthVsAttention,
        SkillId::ATTENTION,
    ),
    contest(
        "lie",
        SkillId::DECEPTION,
        Contest::LieVsInsight,
        SkillId::INSIGHT,
    ),
    contest(
        "wrestle",
        SkillId::WRESTLING,
        Contest::ForceVsForce,
        SkillId::WRESTLING,
    ),
    // household (we-mind verbs)
    house("eat", true),
    house("drink", true),
    CatalogEntry {
        asleep: true,
        ..house("sleep", true)
    },
    house("wash", true),
    CatalogEntry {
        // The daily dish (`cook`): what he makes of it hangs on his eyes, not on his fingers.
        skill: SkillSpec::Fixed(SkillId::ATTENTION),
        difficulty: Difficulty::Routine,
        // What looks done he tries before he takes it off \[A\].
        looks: 1,
        // Whoever has no hand to hold a pot is not offered it, and it is refused to him by the same rule (`facts_of`).
        hands: 1,
        ..house("cook", false)
    },
    house("buy", false),
    house("work", false),
    house("rest", true),
    CatalogEntry {
        restore: true,
        target_kind: P,
        ..house("talk", true)
    },
    house("pay_rent", false),
    e(FLEE, Handler::Flee),
    // body and scene verbs
    port("approach", "arena.move", "toward", 0, None, None),
    port("step_away", "arena.move", "away", 0, None, None),
    port("sidestep", "arena.move", "aside", 0, None, None),
    port("turn", "arena.posture", "turn", 0, None, None),
    port("kneel", "arena.posture", "kneel", 0, None, None),
    port("sit", "arena.posture", "sit", 0, None, None),
    CatalogEntry {
        asleep: true,
        ..port("stand", "arena.posture", "stand", 0, None, Some("stand"))
    },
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
    port("release", "fight.resolve", "release", 0, P, None),
    port("carry", "carry", "", 1, None, None),
    port("run", "arena.move", "run", 0, None, None),
    port("swim", "arena.move", "swim", 0, None, None),
    port("dive", "arena.move", "dive", 0, None, Some("dive")),
    port("take_cover", "arena.move", "cover", 0, None, None),
    port("pursue", "pursuit.chase", "", 0, P, None),
    port("climb_over", "arena.move", "climb", 2, None, None),
    port("break_door", "door_act", "break", 0, D, None),
    CatalogEntry {
        skill: SkillSpec::Fixed(SkillId::SURGERY),
        ..port(BANDAGE, "aid", "bandage", 1, None, Some("bandage"))
    },
    port(
        "tourniquet",
        "aid",
        "tourniquet",
        1,
        None,
        Some("tourniquet"),
    ),
    CatalogEntry {
        target_kind: P,
        ..e(SEEK_CARE, Handler::SeekCare)
    },
    // Keeps his hands on the wounds that bleed, his own or another's.
    port(PRESS, "aid", "press", 1, None, None),
    // Lays the legs of an unconscious person up and stays with him.
    port(TEND, "aid", "legs_up", 0, P, None),
    port(
        "release_tourniquet",
        "aid",
        "release_tourniquet",
        1,
        None,
        Some("tourniquet"),
    ),
    port("drink_alcohol", "intox.drink", "", 1, None, None),
    port("surrender", "fight.resolve", "surrender", 0, None, None),
    port("read", "text.read", "", 0, I, None),
    CatalogEntry {
        fine: true,
        ..port("write", "text.write", "", 1, I, None)
    },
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
    CatalogEntry {
        target_kind: Some(ActTargetKind::Place),
        ..e(GO_TO_PLACE, Handler::GoPlace)
    },
    // items and exchange
    port("take", "item_act", "take", 1, I, Some("take")),
    port("put", "item_act", "put", 0, I, None),
    port("hand_over", "item_act", "give", 1, I, Some("hand_over")),
    port("throw", "item_act", "throw", 0, I, None),
    port("pick_up", "item_act", "pick_up", 1, I, Some("take")),
    port("hide_item", "item_act", "hide", 0, I, None),
    port("put_on", "item_act", "wear", 1, I, None),
    port("take_off", "item_act", "take_off", 0, I, None),
    port(
        "search",
        "item_act",
        "search",
        0,
        None,
        Some("search:place"),
    ),
    port("draw", "item_act", "draw", 1, I, Some("draw_weapon")),
    port("stow", "item_act", "stow", 0, I, None),
    CatalogEntry {
        target_kind: P,
        ..e("give", Handler::Exchange("gift"))
    },
    CatalogEntry {
        target_kind: P,
        ..e("sell", Handler::Exchange("sell"))
    },
    CatalogEntry {
        target_kind: P,
        ..e("buy_from", Handler::Exchange("buy"))
    },
    port("lend", "obligations.add", "debt", 0, P, None),
    port("promise", "obligations.add", "promise", 0, P, None),
    port("repay", "obligations.pay", "", 0, P, None),
    // generic acts (s11)
    port("act", "acts.do", "", 0, None, None),
    CatalogEntry {
        skill: SkillSpec::FromArgs,
        ..port("act_skilled", "acts.do", "", 0, None, None)
    },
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

/// \[NEW\] Does a verb take his hands or his place, so that attended work beside him stops?
pub fn leaves_work(verb: &str) -> bool {
    use we_mind::person::verbs::verb as v;
    entry(verb).is_some_and(|e| match e.handler {
        Handler::Household => verb != v::TALK && verb != v::REST,
        Handler::Travel
        | Handler::Flee
        | Handler::GoPlace
        | Handler::Exchange(_)
        | Handler::SeekCare => true,
        Handler::Port(p, _) => {
            e.hands > 0 || p == "fight.strike" || p == "fight.resolve" || p == "item_act"
        }
        Handler::None | Handler::Wait | Handler::Meet | Handler::ContestAfter => false,
    })
}

/// \[NEW\] The request of a journey to a settlement.
pub fn travel_request(who: PersonId, to: SiteId) -> ActionRequest {
    let mut r = ActionRequest::new(
        ActorId::Person(who),
        VerbKey::new("travel").expect("a key of the catalogue"),
    );
    r.args = SimpleValue::of(&serde_json::json!({ "cell": to.cell.0, "nth": to.nth }))
        .expect("two whole numbers");
    r
}

/// \[NEW\] Every settlement `who` could set out for now, with the minutes of the way, the nearest in time first
/// (ties by id).
pub fn journeys(st: &WorldState, or: &WorldOracles, who: PersonId) -> Vec<(SiteId, u32)> {
    let Some(from) = st.people.get(who).map(|p| p.core.site) else {
        return Vec::new();
    };
    let row = entry("travel");
    let mut out: Vec<(SiteId, u32)> = st
        .sites
        .iter()
        .map(|(id, _)| id)
        .filter(|id| *id != from)
        .filter_map(|to| {
            let j = facts_of(st, or, &travel_request(who, to), row, None);
            let way = j.way.filter(|_| verdict_of(&j, row).ok)?;
            Some((to, u32::try_from(way.minutes).unwrap_or(u32::MAX)))
        })
        .collect();
    out.sort_by_key(|(id, minutes)| (*minutes, *id));
    out
}

/// Read-only world answers for the judge (w1 3.7.2).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Facts {
    pub actor_known: bool,
    pub actor_alive: bool,
    pub has_sheet: bool,
    pub custody: bool,
    /// \[NEW\] He is unconscious.
    pub senseless: bool,
    /// \[NEW\] He sleeps, and not only through the night he leaves off when he is asked (`daily::sleeps_on`).
    pub asleep: bool,
    /// \[NEW\] Somebody holds him and the act leads elsewhere.
    pub held: bool,
    /// \[NEW\] He is under way between two settlements.
    pub on_road: bool,
    /// \[NEW\] A journey asked by a soldier in a squad or a drafted man.
    pub service: bool,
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
    /// Some(code) when the place is unknown or unreachable, or when whom he wants to talk to cannot be
    /// talked to (`contacts::can_talk`).
    pub trip: Option<RefusalCode>,
    pub resource: Option<ResourceLaw>,
    /// A hidden law of an upper layer refused.
    pub hidden: bool,
}

/// Executes verbs whose mechanics live above this crate (scene, fight, doors, items, acts).
/// Implemented by we-links / we-world; `NoExecutor` answers "no_engine" (never "success without consequences").
pub trait ActExecutor {
    /// \[NEW\] What `execute` would answer, without a roll and with nothing changed. None = only the doing shows it.
    fn plan(
        &self,
        _st: &WorldState,
        _or: &WorldOracles,
        _call: &PortCall<'_>,
    ) -> Option<HookResult> {
        None
    }
    fn execute(
        &mut self,
        st: &mut WorldState,
        or: &WorldOracles,
        call: &PortCall<'_>,
    ) -> HookResult;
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
    /// The verb needs hands and the actor's species is unknown (`native_profile`), or nobody can say how to
    /// get to the settlement he wants to travel to (`way_to`): `run` reports it.
    gap: Option<Gap>,
    /// The way of a journey the judge found.
    way: Option<Way>,
}

/// Request args of a contest entry (w1 3.7.1 step 5).
#[derive(Clone, Debug, PartialEq)]
enum ContestArgs {
    /// `signal`: what the observer could perceive of the hider (none = only its attention counts);
    /// `active`: the observer searches (default false).
    Stealth {
        signal: Option<Signal>,
        active: bool,
    },
    /// `plausibility` helps the lie, `evidence` helps the listener (0 when not named; the p6 rule
    /// clamps them to -40..40 and 0..40; every lie the listener caught before adds to `evidence`).
    /// `claim`: what is said, against the speaker's own memory.
    Lie {
        plausibility: f64,
        evidence: f64,
        claim: FactRef,
    },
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
    claim: Option<FactRef>,
}

/// A state change of a handler that is not an effect of the router: it is made only after the
/// action's effects were applied, so a refused batch leaves no trace of it (integration v2, S11).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Post {
    /// The verb rule of ties (w1 3.13): both sides of a talk shift, rate-limited per gap.
    Talk(PersonId),
    /// Rent paid up to one month past the later of the paid-to day and a month before `day`.
    RentPaid(we_core::time::LocalDay),
    /// Hours of a shift, s, done on this local day: they bring forth what the trade makes, and mark the work skill once a
    /// day.
    Worked(f64),
    /// \[NEW\] So many grams of a food of the stall, paid already, come into his hand.
    InHand(FoodAt, SpecKey, u32),
    /// \[NEW\] So many pieces of a ware, paid already, leave the store. The flag: he has them with him, not at home.
    Bought(GoodId, u32, bool),
    /// \[NEW\] The healer's cloth holds from now on (`care::dress`).
    Dress(PersonId),
    /// Growth on the sleep that starts at this minute (s07 3.2, w1 3.11): of the hours of the day so much as he slept of a
    /// full night.
    Sleep { start_min: i64, minutes: u32 },
    /// The meal was bad: its course begins in his body.
    Ill(we_body::illness::FoodPoisoning),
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

/// A request the judge accepted: what `carry_out` needs to number, roll and execute it.
struct Accepted {
    pid: PersonId,
    entry: &'static CatalogEntry,
    judged: Judged,
    verdict: Verdict,
    /// Minutes he walked before `judged.start` to where the act is done (`run_after_road`).
    road: Span,
    /// What lasts is only begun (`run_after_road`).
    begins: bool,
    /// Where he walks before he begins.
    to: Option<PlaceId>,
    /// What the handler answered.
    answer: Answer,
    /// The gap of a species the biosphere does not list, met while judging.
    species_gap: Option<SimEvent>,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod contest_tests;

#[cfg(test)]
mod species_tests;

/// w1 3.7.5, s06 3.23: a short act without a time of its own takes the time of the actor's body.
#[cfg(test)]
mod duration_tests;

#[cfg(test)]
mod walk_tests;

#[cfg(test)]
mod handler_tests;

mod judging;
pub use judging::*;

mod answer;
use answer::*;

mod carry_out;
pub use carry_out::*;

pub(crate) mod doing;
pub use doing::{Doing, Doings, Lived};

mod walking;
pub use walking::*;
