//! \[NEW\] The one care of the hurt, the same in every mode of the world: who heals, who helps, whose hands press, who
//! dresses a wound and with what cloth, who is shaken awake and who hears a cry for help. The daily queue, who is driven
//! from outside, a scene and a day nobody acts out all ask here; what a day off screen adds is only that the acts follow
//! one another without a queue (`live_cared`).
use crate::agents::{people_at, regard, road_between, where_at, HELP_AGE_Y};
use crate::contacts::{awake_at, conscious, together};
use crate::events::SimEvent;
use crate::hearing::{ears, wake_by, Ear, Sound};
use crate::oracles::WorldOracles;
use crate::state::{ControlKind, Maternity, Person, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::body::Body;
use we_body::signs::{wound_need, WoundNeed};
use we_contracts::keys::WoundId;
use we_contracts::scales::{AidKind, HearLevel, Volume};
use we_core::id::{ActorId, PersonId, PlaceId};
use we_core::scale::{Degree, SkillId};
use we_core::time::{Instant, Span};
use we_mind::agency::choose::HelpNeed;
use we_mind::agency::planner;
use we_perception::senses::sound;

/// \[unverified\] What a duty to help weighs beside a tie: the whole of its scale.
const DUTY: f64 = 100.0;
/// \[unverified\] Off screen: how long until somebody looks again at who bleeds and whom nobody could help, min.
const LOOK_AGAIN_MIN: i64 = 60;
/// \[unverified\] The same for an open wound that does not bleed, min.
const LOOK_AGAIN_OPEN_MIN: i64 = 1440;
/// \[unverified\] The way to the healer in a settlement whose places nobody knows, min.
const NEAR_MIN: u32 = 10;
/// \[unverified\] A tourniquet is loosened in this time, min.
const LOOSEN_MIN: i64 = 1;

/// Why nobody can dress his wound.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoCare {
    /// He has no wound a dressing would do anything for.
    NoWound,
    /// Nobody in his settlement who knows surgery is there, conscious and free.
    NoHealer,
    /// The healer has no cloth in reach, and the hurt man has none either.
    NoBandage,
}

impl NoCare {
    pub const fn code(self) -> &'static str {
        match self {
            NoCare::NoWound => "care.no_wound",
            NoCare::NoHealer => "care.no_healer",
            NoCare::NoBandage => "care.no_bandage",
        }
    }
}

/// A healer who can dress the wound of somebody now.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Healer {
    pub who: PersonId,
    /// None: the places of his settlement are not known.
    pub place: Option<PlaceId>,
    /// He has to be woken first (`rouse`).
    pub asleep: bool,
    /// Somebody outside decides for him: he is asked, his hands are not used.
    pub driven: bool,
}

/// What somebody called another for.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Call {
    Wound,
    Labour,
    /// He is not hurt.
    Help,
}

/// The care of a hurt person on a day nobody acts out: when somebody sees to him next, and the healer on the way.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aid {
    pub till: Instant,
    /// Who comes, or to whom he goes, and when they meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healer: Option<(PersonId, Instant)>,
}

/// One dressing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Dressed {
    pub wound: WoundId,
    pub degree: Degree,
    pub time: Span,
}

/// His trade knows surgery.
pub fn is_healer(p: &Person) -> bool {
    let trade = p
        .core
        .occupation
        .as_deref()
        .or_else(|| p.econ.job.as_ref().map(|j| j.occupation.as_str()));
    we_mind::mind::occupations::occupation_skills(trade).contains(&SkillId::SURGERY)
}

/// She is giving birth.
pub fn in_labour(p: &Person) -> bool {
    matches!(p.ext.maternity, Some(Maternity::Labour { .. }))
}

fn driven(p: &Person) -> bool {
    matches!(p.control, ControlKind::External(_))
}

fn body_of(st: &WorldState, pid: PersonId) -> Option<&Body> {
    st.people.get(pid)?.body.as_ref()
}

/// Can `healer` dress the wound of `patient` at `at`? Conscious, asleep or awake, not hurt himself, free to go, with
/// nobody else under his hands, and with cloth in his reach or in that of the hurt man.
pub fn healer(
    st: &WorldState,
    healer: PersonId,
    patient: PersonId,
    at: Instant,
) -> Result<Healer, NoCare> {
    let p = st.people.get(patient).ok_or(NoCare::NoWound)?;
    let wound = p
        .body
        .as_ref()
        .and_then(|b| b.aid_target(AidKind::Bandage, None));
    if wound.is_none() {
        return Err(NoCare::NoWound);
    }
    let h = st
        .people
        .get(healer)
        .filter(|h| {
            healer != patient
                && h.core.alive
                && h.core.site == p.core.site
                && is_healer(h)
                && h.ext.squad.is_none()
                && !h.on_road()
                && (h.scene_held.is_none() || h.scene_held == p.scene_held)
                && h.body.as_ref().is_some_and(|b| {
                    b.vit.conscious() && !b.bleeds() && b.hands_work().contains(&true)
                })
                && !crate::law::in_custody(st, healer)
                && (st.doings.in_hand(healer, at)).is_none_or(|(who, ..)| who == patient)
        })
        .ok_or(NoCare::NoHealer)?;
    let place = where_at(st, healer, at);
    if place.is_none() && where_at(st, patient, at).is_some() {
        return Err(NoCare::NoHealer);
    }
    if !crate::ports::bandage_for(st, ActorId::Person(healer), ActorId::Person(patient), at) {
        return Err(NoCare::NoBandage);
    }
    Ok(Healer {
        who: healer,
        place,
        asleep: !awake_at(st, healer, at),
        driven: driven(h),
    })
}

/// \[NEW\] The healer `h` as `seeker` has him in mind for `patient`: whom he sees beside him as he is (`healer`), of anybody
/// else only his trade, where he would look for him and what he remembers of him (`known`). Whether he is there, awake, with
/// two hands and with cloth, the way shows.
pub fn healer_in_mind(
    st: &WorldState,
    or: &WorldOracles,
    seeker: PersonId,
    h: PersonId,
    patient: PersonId,
    at: Instant,
) -> Result<Healer, NoCare> {
    if seeker == h || together(st, seeker, h, at) {
        return healer(st, h, patient, at);
    }
    let p = st.people.get(patient).ok_or(NoCare::NoWound)?;
    let wound = (p.body.as_ref()).and_then(|b| b.aid_target(AidKind::Bandage, None));
    wound.ok_or(NoCare::NoWound)?;
    let x = (st.people.get(h))
        .filter(|x| h != patient && x.core.alive && x.core.site == p.core.site && is_healer(x))
        .ok_or(NoCare::NoHealer)?;
    let place = crate::known::looks_for(st, or, seeker, h, at).ok_or(NoCare::NoHealer)?;
    if let Some(why) = crate::known::no_care(st, or, seeker, h, at) {
        if why != NoCare::NoBandage.code() {
            return Err(NoCare::NoHealer);
        }
        // His own cloth he knows of.
        if !crate::ports::has_bandage_in_reach(st, ActorId::Person(patient), at) {
            return Err(NoCare::NoBandage);
        }
    }
    let day = crate::lacks::waking(st, or, h, at);
    let minute = i32::from(st.clock_of(h).local(at).to_std());
    let up = we_mind::agency::schedule::in_window(minute, day.wake.into(), day.bed.into());
    Ok(Healer {
        who: h,
        place: Some(place),
        asleep: !up,
        driven: driven(x),
    })
}

/// The healer of his settlement whom `seeker` would go to for `patient` at `at`, as he knows them: one at his own place
/// first, then who is awake, then who decides for himself, then the lowest id. The offer, the choice and the messenger ask
/// this.
pub fn healer_for(
    st: &WorldState,
    or: &WorldOracles,
    seeker: PersonId,
    patient: PersonId,
    at: Instant,
) -> Result<Healer, NoCare> {
    first_healer(st, patient, where_at(st, seeker, at), |h| {
        healer_in_mind(st, or, seeker, h, patient, at)
    })
}

/// The first healer of the settlement of `patient` by the order of `healer_for`, of those `can` lets pass.
fn first_healer(
    st: &WorldState,
    patient: PersonId,
    here: Option<PlaceId>,
    can: impl Fn(PersonId) -> Result<Healer, NoCare>,
) -> Result<Healer, NoCare> {
    let site = st.people.get(patient).ok_or(NoCare::NoWound)?.core.site;
    let mut best: Option<((bool, bool, bool, PersonId), Healer)> = None;
    let mut why = NoCare::NoHealer;
    for id in st.residents(site) {
        match can(id) {
            Ok(h) => {
                let key = (h.place != here, h.asleep, h.driven, id);
                if best.as_ref().is_none_or(|(k, _)| key < *k) {
                    best = Some((key, h));
                }
            }
            Err(NoCare::NoWound) if id != patient => return Err(NoCare::NoWound),
            Err(NoCare::NoBandage) => why = NoCare::NoBandage,
            Err(_) => {}
        }
    }
    best.map(|(_, h)| h).ok_or(why)
}

/// Does `h` leave what he does for `of`, who needs help? What that one is worth to him (kin start from their kin
/// base) and the duty of a healer or a guard, against his own fear. Who bleeds himself sees to himself. He is conscious;
/// a sleeper would, once awake.
pub fn would_heed(
    st: &WorldState,
    or: &WorldOracles,
    h: PersonId,
    of: PersonId,
    at: Instant,
) -> bool {
    let Some(p) = st.people.get(h).filter(|p| {
        h != of
            && p.core.alive
            && p.core.age_years(at) >= HELP_AGE_Y
            && p.body.as_ref().is_some_and(|b| !b.bleeds())
            && conscious(st, h)
            && !in_labour(p)
    }) else {
        return false;
    };
    let duty = if is_healer(p) || p.core.occupation.as_deref() == Some(crate::law::GUARD_KEY) {
        DUTY
    } else {
        0.0
    };
    let pm = at.minute().0;
    let worth = f64::from(regard(st, or, h, of, pm).unwrap_or(0));
    worth + duty - p.mind.fear.at(pm, &or.mind.morale) >= f64::from(or.mind.agency.partner_floor)
}

/// Whether the healer `h` stays with `patient` until the cloth holds: not when he bleeds or faints himself, nor when
/// somebody else calls him (`called`) and this one does not bleed.
pub(crate) fn stays(st: &WorldState, h: PersonId, patient: PersonId, called: bool) -> bool {
    let bleeds = |p| body_of(st, p).is_some_and(Body::bleeds);
    let other = (st.people.get(h)).is_some_and(|p| p.mind.alarm.who.is_some_and(|w| w != patient));
    conscious(st, h) && !bleeds(h) && (bleeds(patient) || !(called && other))
}

/// Is he in need that a cry calls people for: he bleeds, or she is giving birth.
pub fn needs_help(p: &Person) -> bool {
    p.core.alive && (in_labour(p) || p.body.as_ref().is_some_and(|b| b.bleeds()))
}

/// What `x` needs of somebody beside him; None = nothing.
fn need_of(x: &Person) -> Option<HelpNeed> {
    let b = x.body.as_ref().filter(|_| x.core.alive)?;
    Some(match wound_need(b) {
        WoundNeed::Bleeding => HelpNeed::Bleeding,
        // A dressed wound that bleeds on and that nobody presses.
        _ if b.bleeds() && b.pressed().is_empty() => HelpNeed::Bleeding,
        _ if b.vit.unconscious() => HelpNeed::Down,
        _ if in_labour(x) => HelpNeed::Labour,
        WoundNeed::Open => HelpNeed::Open,
        WoundNeed::Tourniquet => HelpNeed::Tourniquet,
        WoundNeed::None => return None,
    })
}

/// The verb by which `by` does for `on` what his state asks for now, with what is at hand: the rule by which anybody
/// helps. Who needs nothing is laid well and watched.
pub fn help_verb(st: &WorldState, by: PersonId, on: PersonId, at: Instant) -> &'static str {
    let verbs = st
        .people
        .get(on)
        .and_then(need_of)
        .map_or(&[][..], planner::help_verbs);
    let (me, patient) = (ActorId::Person(by), ActorId::Person(on));
    let can = |v: &&&'static str| {
        **v != planner::BANDAGE || crate::ports::bandage_for(st, me, patient, at)
    };
    verbs.iter().find(can).copied().unwrap_or(planner::TEND)
}

/// Who beside him needs help. A grudge refuses a favour, not a life: whom he cannot stand he still helps when that
/// one bleeds, gives birth or lies unconscious. Small children do not help.
pub(crate) fn beside(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> BTreeMap<PersonId, HelpNeed> {
    let Some(p) = st
        .people
        .get(pid)
        .filter(|p| p.core.age_years(at) >= HELP_AGE_Y)
    else {
        return BTreeMap::new();
    };
    // Who has only set out for a place, he or the other, is not there yet.
    let Some(place) = where_at(st, pid, at) else {
        return BTreeMap::new();
    };
    let needs = |o: PersonId| {
        // A scene is a place of its own.
        let x = st.people.get(o).filter(|x| x.scene_held == p.scene_held)?;
        let need = need_of(x)?;
        let favour = matches!(need, HelpNeed::Open | HelpNeed::Tourniquet)
            && crate::contacts::turns_away(st, or, pid, o, at.minute().0);
        (!favour).then_some((o, need))
    };
    people_at(st, place, at)
        .into_iter()
        .filter(|o| *o != pid)
        .filter_map(needs)
        .collect()
}

/// Somebody beside him shakes him awake at `at`. Gives whether he is awake now: the senseless are not woken so. Who
/// wakes is free from this minute; the sleep of who is held by a scene is the scene's.
pub fn rouse(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    if st.people.get(who).is_none_or(|p| p.scene_held.is_some()) {
        return awake_at(st, who, at);
    }
    out.extend(crate::daily::catch_up_person(st, or, who, at));
    let (ctx, clock) = (st.step_ctx(who, at), st.now);
    let Some(p) = st.people.get_mut(who).filter(|p| p.core.alive) else {
        return false;
    };
    let Some(b) = p.body.as_mut().filter(|b| b.vit.conscious()) else {
        return false;
    };
    if !b.asleep() && p.ext.woke <= at.max(clock).max(p.ext.acts_from).minute().0 {
        return true;
    }
    // The event of the body is his own waking: nobody is told of it here.
    b.wake(
        we_body::types::Cause::Forced,
        &ctx,
        &or.body,
        &mut Vec::new(),
    );
    st.free_from(who, at);
    true
}

/// Brings the body of who is in no scene to `at`: what hands do to it works from now on.
fn bring(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    if st.people.get(who).is_some_and(|p| p.scene_held.is_none()) {
        out.extend(crate::daily::catch_up_person(st, or, who, at));
    }
}

/// \[NEW\] Whether `by` has hands for a wound of `on` beside him that wants pressing, as both are now: his hands, and the
/// worst wound.
pub(crate) fn can_press(
    st: &WorldState,
    by: PersonId,
    on: PersonId,
    at: Instant,
) -> Result<([bool; 2], WoundId), &'static str> {
    if by != on && !together(st, by, on, at) {
        return Err("aid.no_reach");
    }
    let hands = body_of(st, by)
        .filter(|b| b.vit.conscious() && !b.asleep())
        .map_or([false; 2], |b| b.hands_work());
    if hands == [false; 2] {
        return Err("body.needs");
    }
    let b = body_of(st, on)
        .filter(|b| b.vit.alive)
        .ok_or("aid.no_patient")?;
    // His own hands are on his wounds while they bleed; who bleeds no more has nothing to press.
    let worst = b
        .aid_target(AidKind::Press, None)
        .filter(|_| by != on || b.bleeds())
        .ok_or("aid.no_wound")?;
    Ok((hands, worst))
}

/// The hands of `by` lie on a wound of `on` from `at` for `seconds`: the one named, else the worst nobody holds. The
/// one pressing, whoever presses and in whatever mode; Err = the code of the refusal, and nothing is done. His own hands
/// lie on his wounds by themselves whenever they are free (`Body::step`), so pressing his own only asks whether they do.
/// Somebody else's stay until the time is over, or he does something else or goes (`WorldState::acted`).
#[allow(clippy::too_many_arguments)]
pub fn press(
    st: &mut WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    wound: Option<WoundId>,
    at: Instant,
    seconds: f64,
    out: &mut Vec<SimEvent>,
) -> Result<WoundId, &'static str> {
    if by != on && !together(st, by, on, at) {
        return Err("aid.no_reach");
    }
    bring(st, or, by, at, out);
    bring(st, or, on, at, out);
    let (hands, worst) = can_press(st, by, on, at)?;
    let held = if by == on {
        let b = body_of(st, on).ok_or("aid.no_patient")?;
        b.pressed().first().map(|first| {
            if b.pressed().contains(&worst) {
                worst
            } else {
                *first
            }
        })
    } else {
        let me = ActorId::Person(by);
        let held = st
            .people
            .get_mut(on)
            .and_then(|p| p.body.as_mut())
            .and_then(|b| b.hold_pressure(me, hands, wound, seconds));
        if held.is_some() {
            st.marks.pressing.insert(me, on);
        }
        held
    };
    let id = held.ok_or("body.needs")?;
    out.push(SimEvent::Care {
        by,
        whom: on,
        kind: AidKind::Press,
        wound: id,
        degree: Degree::Success,
        at,
    });
    Ok(id)
}

/// `by`, awake and beside him, dresses the wound of `on` that needs it most, from `at`: his hand rolls, and the cloth of
/// one of the two is used up. The one dressing of the healer, on screen and off. Err = the code of the refusal, and
/// nothing is done.
pub fn dress(
    st: &mut WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Result<Dressed, &'static str> {
    if by != on && !together(st, by, on, at) {
        return Err("aid.no_reach");
    }
    dress_beside(st, or, by, on, at, out)
}

/// `dress` of two who have met: off screen nobody writes down the way they went.
fn dress_beside(
    st: &mut WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Result<Dressed, &'static str> {
    let Ready {
        wound,
        cloth,
        sheet,
        time,
    } = ready_to_dress(st, or, by, on, at, out)?;
    let ctx = st.step_ctx(on, at);
    let Some(b) = st.people.get_mut(on).and_then(|p| p.body.as_mut()) else {
        return Err("aid.no_patient");
    };
    // The time of the work is that of the act: the body lives it with the rest of its hours.
    let r = b.aid_by(
        AidKind::Bandage,
        Some(wound),
        &sheet,
        None,
        Some(0.0),
        &we_contracts::body::BodyEnv::default(),
        &ctx,
        &or.body,
        &mut Vec::new(),
    );
    let Some(degree) = r.degree.filter(|_| r.possible) else {
        return Err("body.impossible");
    };
    crate::effects::consume_item_now(st, cloth, None);
    out.push(SimEvent::Care {
        by,
        whom: on,
        kind: AidKind::Bandage,
        wound,
        degree,
        at,
    });
    Ok(Dressed {
        wound,
        degree,
        time,
    })
}

/// \[NEW\] What a dressing needs: the wound, the cloth, the hand that lays it and how long that takes.
struct Ready {
    wound: WoundId,
    cloth: we_core::id::ItemId,
    sheet: we_checks::Actor,
    time: Span,
}

/// Whether `by` can dress a wound of `on` at `at`; both bodies are lived up to it.
fn ready_to_dress(
    st: &mut WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Result<Ready, &'static str> {
    bring(st, or, by, at, out);
    bring(st, or, on, at, out);
    if body_of(st, by).is_some_and(Body::asleep) {
        return Err("body.needs");
    }
    can_dress(st, or, by, on, at)
}

/// \[NEW\] `ready_to_dress` of `by` when he is awake, with both bodies as they are now.
fn can_dress(
    st: &WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    at: Instant,
) -> Result<Ready, &'static str> {
    if !body_of(st, by).is_some_and(|b| b.vit.conscious() && b.hands_work().contains(&true)) {
        return Err("body.needs");
    }
    let (me, patient) = (ActorId::Person(by), ActorId::Person(on));
    let wound = body_of(st, on)
        .filter(|b| b.vit.alive)
        .ok_or("aid.no_patient")?
        .aid_target(AidKind::Bandage, None)
        .ok_or(NoCare::NoWound.code())?;
    let cloth =
        crate::ports::bandage_item_in_reach(st, me, patient, at).ok_or(NoCare::NoBandage.code())?;
    let Ok(Some(sheet)) = crate::action::sheet_of(st, or, by, at) else {
        return Err("actor.sheet");
    };
    let time = crate::action::bandage_time(st, or, by, at).ok_or("body.impossible")?;
    Ok(Ready {
        wound,
        cloth,
        sheet,
        time,
    })
}

/// \[NEW\] Whether `h`, whom `patient` comes to and meets at `there`, sees to him, as both are at `at`. Who is driven from
/// outside is asked, and only he knows what he will say.
pub(crate) fn can_seek(
    st: &WorldState,
    or: &WorldOracles,
    patient: PersonId,
    h: PersonId,
    there: Option<PlaceId>,
    at: Instant,
) -> Result<(), &'static str> {
    // Whom he goes to he sees when he is there.
    if !together(st, patient, h, at) {
        let mind = healer_in_mind(st, or, patient, h, patient, at).map_err(NoCare::code)?;
        let goes = mind.place == there && there != where_at(st, patient, at);
        return goes.then_some(()).ok_or(NoCare::NoHealer.code());
    }
    let found = healer(st, h, patient, at).map_err(NoCare::code)?;
    let held = st.people.get(h).is_some_and(|p| p.scene_held.is_some());
    if found.place != there || found.asleep && held {
        return Err(NoCare::NoHealer.code());
    }
    if found.driven {
        return Ok(());
    }
    can_dress(st, or, h, patient, at).map(drop)
}

/// `patient` stands before the healer `h` at `at` and asks for care: a sleeper is woken, then the healer dresses the worst
/// wound. A healer who is driven from outside is only asked: he knows of it now, and whether he does it is his own
/// choice; the minute is that of the asking. `begins`: he only lays his hand on the wound now, and the cloth holds when the time is over (`action::doing`).
/// Err = the code of the refusal.
pub(crate) fn seek(
    st: &mut WorldState,
    or: &WorldOracles,
    patient: PersonId,
    h: PersonId,
    at: Instant,
    begins: bool,
    out: &mut Vec<SimEvent>,
) -> Result<Span, &'static str> {
    let found = healer(st, h, patient, at).map_err(NoCare::code)?;
    if !together(st, h, patient, at) {
        return Err(NoCare::NoHealer.code());
    }
    if found.driven {
        call(st, h, patient, None, at, out);
        return Ok(Span::minutes(1));
    }
    if found.asleep && !rouse(st, or, h, at, out) {
        return Err(NoCare::NoHealer.code());
    }
    if begins {
        let time = ready_to_dress(st, or, h, patient, at, out)?.time;
        hand_on(st, or, h, patient, at, time, out);
        return Ok(time);
    }
    dress(st, or, h, patient, at, out).map(|d| d.time)
}

/// \[NEW\] While `by` winds the cloth his hand lies on the wound of `on`, if it bleeds.
pub(crate) fn hand_on(
    st: &mut WorldState,
    or: &WorldOracles,
    by: PersonId,
    on: PersonId,
    at: Instant,
    time: Span,
    out: &mut Vec<SimEvent>,
) {
    let _ = press(st, or, by, on, None, at, time.as_seconds_f64(), out);
}

/// `who` knows from `at` on that `of` needs him, and where (None = beside him). Who is driven from outside is told of it.
pub(crate) fn call(
    st: &mut WorldState,
    who: PersonId,
    of: PersonId,
    place: Option<PlaceId>,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    let what = match st.people.get(of) {
        Some(p) if in_labour(p) => Call::Labour,
        Some(p)
            if p.body
                .as_ref()
                .is_some_and(|b| wound_need(b) != WoundNeed::None) =>
        {
            Call::Wound
        }
        _ => Call::Help,
    };
    let Some(p) = st.people.get_mut(who) else {
        return;
    };
    p.mind.alarm.who = Some(of);
    p.mind.alarm.place = place;
    p.mind.alarm.since = at.minute().0;
    if driven(p) {
        out.push(SimEvent::Called {
            who,
            by: of,
            place,
            what,
            at,
        });
    }
}

/// The cry of `who` as his breath and his wounds let it out. None = he has no voice for it.
fn voice(st: &WorldState, or: &WorldOracles, who: PersonId, at: Instant) -> Option<Sound> {
    let b = body_of(st, who)?;
    let budget = b.speech_budget(10.0, Volume::Shout, &st.step_ctx(who, at), &or.body);
    Some(Sound {
        db_1m: sound::voice_db(budget.max_volume?),
        speech: true,
        absorption_db_m: sound::AIR_ABSORPTION_DB_M,
    })
}

/// He who needs help cries for it at `at`: those of `actors` (in id order) who make out his words, or see him at his
/// place, and heed it know from now on who needs them and where (`MindState::alarm`). Who knows it already is not called
/// again to the same place. `aloud`: he does cry out, and that may wake sleepers; else he is only seen.
pub(crate) fn cry(
    st: &mut WorldState,
    or: &WorldOracles,
    actors: &[PersonId],
    who: PersonId,
    at: Instant,
    aloud: bool,
    out: &mut Vec<SimEvent>,
) -> Vec<PersonId> {
    let (Some(here), Some(site)) = (
        where_at(st, who, at),
        st.people.get(who).map(|p| p.core.site),
    ) else {
        return Vec::new();
    };
    let heard: BTreeMap<PersonId, Ear> = Some(())
        .filter(|_| aloud && awake_at(st, who, at))
        .and_then(|_| voice(st, or, who, at))
        .map(|s| ears(st, or, site, here, Some(who), &s, None, at))
        .into_iter()
        .flatten()
        .filter(|e| e.level >= HearLevel::Voice)
        .map(|e| (e.who, e))
        .collect();
    let near: Vec<(PersonId, bool, Option<Ear>)> = actors
        .iter()
        .copied()
        .filter(|o| *o != who)
        .filter_map(|o| {
            let p = st.people.get(o).filter(|p| p.core.site == site)?;
            let there = where_at(st, o, at)?;
            let same = there == here;
            let ear = heard.get(&o).copied();
            let awake = awake_at(st, o, at);
            let sees = same && awake && !st.hidden_from(ActorId::Person(who), ActorId::Person(o));
            if !sees && ear.is_none() {
                return None;
            }
            let alarm = p.mind.alarm;
            let knows = alarm.who == Some(who) && (same || alarm.place == Some(here));
            // Who already sees to another in need, or is on his way to him, stays with that one.
            let engaged = alarm.who.is_some_and(|w| {
                w != who
                    && st.people.get(w).is_some_and(needs_help)
                    && (alarm.place.is_some() || where_at(st, w, at) == Some(there))
            });
            (!knows && !engaged && would_heed(st, or, o, who, at)).then_some((
                o,
                same,
                ear.filter(|_| !awake),
            ))
        })
        .collect();
    let mut come = Vec::new();
    for (o, same, asleep) in near {
        if asleep.is_none_or(|ear| wake_by(st, or, &ear, true, at, out)) {
            call(st, o, who, (!same).then_some(here), at, out);
            come.push(o);
        }
    }
    come
}

/// `cry` of who calls for help by his own choice, hurt or not: whoever hears it and heeds it breaks off what he does,
/// and who sleeps may wake of it. Who comes, in id order, and the rows of the bodies it brought to `at`.
pub fn cry_for_help(
    st: &mut WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> (Vec<PersonId>, Vec<SimEvent>) {
    // In a day settled later nobody can break off what he did since.
    if at < st.now {
        return (Vec::new(), Vec::new());
    }
    let ids = crate::agents::actors(st, None);
    let mut rows = Vec::new();
    let come = cry(st, or, &ids, who, at, true, &mut rows);
    for o in &come {
        if let Some(p) = st.people.get_mut(*o) {
            let old = p.plan.busy_until;
            p.plan.busy_until = old.min(at.minute().0);
            st.schedule_wake(*o, Some(old));
        }
    }
    (come, rows)
}

/// The two hands beside who needs help on a day nobody acts out, awake: whoever is with him and heeds him. A sleeper
/// is woken by the hurt man, if that one is awake to do it.
fn helpers(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Vec<PersonId> {
    let Some(site) = st.people.get(pid).map(|p| p.core.site) else {
        return Vec::new();
    };
    let calls = awake_at(st, pid, at);
    let near: Vec<PersonId> = st
        .residents(site)
        .into_iter()
        .filter(|h| {
            *h != pid
                && st
                    .people
                    .get(*h)
                    .is_some_and(|x| x.scene_held.is_none() && !driven(x) && !x.on_road())
                && together(st, *h, pid, at)
                && would_heed(st, or, *h, pid, at)
        })
        .collect();
    let mut up = Vec::new();
    for h in near {
        bring(st, or, h, at, out);
        let ready = awake_at(st, h, at) || (calls && rouse(st, or, h, at, out));
        if ready && would_heed(st, or, h, pid, at) {
            up.push(h);
        }
        if up.len() == 2 {
            break;
        }
    }
    up
}

/// The minutes until the healer and the hurt man meet: who can walk and stays conscious on the way goes to him; else, if
/// `sent`, one beside him fetches the healer, who has to heed him: there and back. None = nobody finds him.
fn meet_in(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    h: &Healer,
    at: Instant,
    sent: bool,
) -> Option<u32> {
    let b = body_of(st, pid)?;
    let (mine, his) = match (where_at(st, pid, at), h.place) {
        (Some(a), Some(b)) => (a, b),
        _ => return (b.vit.conscious() || sent).then_some(NEAR_MIN),
    };
    if mine == his {
        return Some(0);
    }
    if b.vit.conscious() && !crate::action::cannot_walk(st, or, pid, his, at) {
        let road = road_between(st, or, pid, mine, his, at);
        if !b.bleeds() || b.keeps_conscious_for(f64::from(road) * 60.0) {
            return Some(road);
        }
    }
    (sent
        && would_heed(st, or, h.who, pid, at)
        && !crate::action::cannot_walk(st, or, h.who, mine, at))
    .then(|| road_between(st, or, h.who, his, mine, at).saturating_mul(2))
}

/// What is done for him at `at`, in the order of a day on screen, and when somebody sees to him next.
fn see_to(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> Aid {
    let after = |min: i64| at.saturating_add(Span::minutes(min.max(1)));
    let took = |t: Span| at.saturating_add(t.max(Span::minutes(1)));
    let mut healer = st.people.get(pid).and_then(|p| p.ext.aid?.healer);
    if let Some((h, _)) = healer.filter(|(_, when)| *when <= at) {
        let able = self::healer(st, h, pid, at).is_ok() && rouse(st, or, h, at, out);
        let done = able.then(|| dress_beside(st, or, h, pid, at, out));
        if let Some(Ok(d)) = done {
            return Aid {
                till: took(d.time),
                healer: Some((h, at)),
            };
        }
        healer = None;
    }
    let mine = body_of(st, pid).is_some_and(|b| b.cares_for_himself());
    let helped = helpers(st, or, pid, at, out);
    let hands: Vec<PersonId> = mine
        .then_some(pid)
        .into_iter()
        .chain(helped.clone())
        .collect();
    if let (Some(by), Some(wound)) = (
        hands.first(),
        body_of(st, pid).and_then(|b| b.idle_tourniquet()),
    ) {
        if loosen(st, *by, pid, wound, at, out) {
            return Aid {
                till: after(LOOSEN_MIN),
                healer,
            };
        }
    }
    for by in &hands {
        if let Ok(d) = dress_beside(st, or, *by, pid, at, out) {
            return Aid {
                till: took(d.time),
                healer,
            };
        }
    }
    let bleeds = body_of(st, pid).is_some_and(|b| b.bleeds());
    // Nobody leaves an unconscious man alone to fetch the healer.
    let down = !conscious(st, pid);
    let messenger = helped.len() > usize::from(down);
    let mut sent = false;
    if healer.is_none() {
        // On a day nobody acts out nobody is anywhere: the one way he goes is the one that finds somebody.
        let able = |h| self::healer(st, h, pid, at);
        let found = first_healer(st, pid, where_at(st, pid, at), able).ok();
        healer = found.and_then(|h| {
            let road = meet_in(st, or, pid, &h, at, false);
            sent = road.is_none() && messenger;
            let road = road.or_else(|| meet_in(st, or, pid, &h, at, sent))?;
            Some((h.who, at.saturating_add(Span::minutes(i64::from(road)))))
        });
        sent &= healer.is_some();
    }
    let stays = if sent && helped.len() == 1 {
        None
    } else {
        helped.last().copied()
    };
    let press_min = i64::from(or.mind.agency.press_minutes.max(1));
    let mut till = if !bleeds {
        after(LOOK_AGAIN_OPEN_MIN)
    } else if stays
        .is_some_and(|by| press(st, or, by, pid, None, at, press_min as f64 * 60.0, out).is_ok())
    {
        after(press_min)
    } else {
        after(LOOK_AGAIN_MIN)
    };
    if let Some((_, when)) = healer {
        till = till.min(when.max(after(1)));
    }
    Aid { till, healer }
}

/// `by` takes the tourniquet off a limb that no longer needs it.
fn loosen(
    st: &mut WorldState,
    by: PersonId,
    on: PersonId,
    wound: WoundId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let Some(b) = st.people.get_mut(on).and_then(|p| p.body.as_mut()) else {
        return false;
    };
    let done = b.aid(AidKind::ReleaseTourniquet, Some(wound), Degree::Success);
    if done {
        out.push(SimEvent::Care {
            by,
            whom: on,
            kind: AidKind::ReleaseTourniquet,
            wound,
            degree: Degree::Success,
            at,
        });
    }
    done
}

/// The body of a hurt person lives up to `until` on a day nobody acts out, off screen, folded or statistical: the acts
/// of care follow one another in the order of time, each at its own instant, as the queue would have them on screen. Who
/// needs none is left where he stands, for the common step of the day. The cause and the instant when he died of it; the
/// death is in the body only, as in `daily::live_to`.
pub(crate) fn live_cared(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    until: Instant,
    out: &mut Vec<SimEvent>,
) -> Option<(String, Instant)> {
    loop {
        let p = st
            .people
            .get_mut(pid)
            .filter(|p| p.core.alive && p.scene_held.is_none() && !p.on_road())?;
        let (now, aid) = (p.cursor, p.ext.aid);
        let needs = p
            .body
            .as_ref()
            .is_some_and(|b| b.bleeds() || wound_need(b) != WoundNeed::None);
        if !needs {
            p.ext.aid = None;
            return None;
        }
        if now >= until {
            return None;
        }
        let till = match aid.filter(|a| a.till > now) {
            Some(a) => a.till,
            None => {
                let a = see_to(st, or, pid, now, out);
                st.people.get_mut(pid)?.ext.aid = Some(a);
                a.till
            }
        };
        let (ev, died) = crate::daily::live_on(st, or, pid, till.min(until));
        out.extend(ev);
        if died.is_some() {
            return died;
        }
        // A site nobody can build a day for: the common step reports it.
        if st.people.get(pid)?.cursor <= now {
            return None;
        }
    }
}
