//! Pure rules of the outcome of one scene moment (w3 3.12.1 - 3.12.6, 3.17 beats): move failure
//! attribution, felt contacts, tie deeds and the salience of the moment, body events as perceived,
//! the doze posture, the MET of a verb and the ambient beat. No state, no randomness.
use std::collections::{BTreeMap, BTreeSet};
use we_body::exertion::Activity;
use we_body::sleep::DozePosture;
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::{
    Feel, HearLevel, PerceptLevel, Posture, RefuseReason, SightLevel, SwimMode, VibrationLevel,
};
use we_core::id::ActorId;
use we_mind::person::ties::{DeedKind, TieRole};

/// One fight event of a moment as the stage reads it: code, actor, target (w3 3.12.1) and the fight's
/// own forced flag (`SceneEventKind::Fight.forced`); a "forced" row of the forced phase is forced too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FightRow {
    pub code: String,
    pub actor: Option<ActorId>,
    pub target: Option<ActorId>,
    pub forced: bool,
    /// Of a `no_option` row: what took the move he chose from him (a `ForcedCause` key, `pushed`, `fell`, `not_able`).
    pub why: Option<String>,
}

impl FightRow {
    pub fn new(code: &str, actor: Option<ActorId>, target: Option<ActorId>) -> FightRow {
        FightRow {
            code: code.to_string(),
            actor,
            target,
            forced: code == "forced",
            why: None,
        }
    }
    /// A row with the fight's forced flag.
    pub fn flagged(
        code: &str,
        actor: Option<ActorId>,
        target: Option<ActorId>,
        forced: bool,
    ) -> FightRow {
        FightRow {
            forced: forced || code == "forced",
            ..FightRow::new(code, actor, target)
        }
    }
}

/// The fight move of an actor in this moment (key, target after the menu, forced or chosen).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveSpec {
    pub key: String,
    pub target: Option<ActorId>,
    pub forced: bool,
}

/// Codes by which an own move failed (w3 3.12.1 MOVE_FAIL_OWN): it did not do what it was meant to do.
/// \[NEW\] `holds_ground`: he chose to flee and stood on a hold order; the dropped move has no "chosen"
/// row (we-links `society::refused_flights`).
pub const MOVE_FAIL_OWN: [&str; 17] = [
    "parried",
    "dodged",
    "no_weapon",
    "grab_failed",
    "wrest_failed",
    "kept_failed",
    "aid_failed",
    "drag_failed",
    "cover_failed",
    "breach_blocked",
    "step_lost",
    "out_of_reach",
    "miss",
    "target_bad",
    "gap",
    "no_option",
    we_links::society::HOLDS_GROUND,
];
/// Codes by which a push was held (MOVE_FAIL_HELD): the actor is who pushed, the target who stood firm.
pub const MOVE_FAIL_HELD: [&str; 1] = ["push_held"];
/// Results of an own move (OWN_RESULT): the first one after "chosen" decides.
pub const OWN_RESULT: [&str; 38] = [
    "grab_failed",
    "out_of_reach",
    "miss",
    "target_bad",
    "gap",
    "no_option",
    we_links::society::HOLDS_GROUND,
    "no_weapon",
    "hit",
    "parried",
    "dodged",
    "covered",
    "cover_failed",
    "holding",
    "afloat",
    "frozen",
    "dived",
    "surrendered",
    "signal",
    "stood_up",
    "aided",
    "aid_failed",
    "drag_moved",
    "drag_failed",
    "drag_redundant",
    "drag_assist",
    "grabbed",
    "wrested",
    "wrest_failed",
    "kept",
    "kept_failed",
    "breach",
    "breach_blocked",
    "step",
    "approach",
    "step_lost",
    "swam",
    "retreat",
];
/// Results with a target: they belong to the move only when aimed at its target (AIMED).
pub const AIMED: [&str; 7] = [
    "hit",
    "miss",
    "parried",
    "dodged",
    "out_of_reach",
    "no_weapon",
    "gap",
];
/// Codes of a free strike block at a retreating enemy (FREE_BLOCK).
pub const FREE_BLOCK: [&str; 10] = [
    "free_strike",
    "miss",
    "parried",
    "dodged",
    "wound",
    "fell",
    "cover_taken",
    "gap",
    "no_weapon",
    "out_of_reach",
];
/// Notes of the chosen block (NOTE).
pub const NOTE: [&str; 4] = ["chosen", "target_filled", "target_bad", "no_option"];

/// The push of `a` was held; several push one man as one row, which names the strongest of them. `aim`: whom he pushed.
fn held(a: ActorId, aim: Option<ActorId>, e: &FightRow) -> bool {
    MOVE_FAIL_HELD.contains(&e.code.as_str())
        && (e.actor == Some(a) || (aim.is_some() && e.target == aim))
}

/// The keys of a move that pushes somebody.
fn pushes(key: &str) -> bool {
    matches!(key, "shove" | "press")
}

/// A row of going somewhere is the result of a move that goes there, not of a blow beside which he was driven off.
fn goes_with(code: &str, key: &str) -> bool {
    match code {
        "retreat" => matches!(key, "retreat" | "withdraw" | "flee"),
        "step" | "step_lost" => matches!(key, "step" | "withdraw") || pushes(key),
        "approach" => key == "approach",
        "swam" => key == "swim",
        _ => true,
    }
}

/// Who did it and whom it befell. The row of a pushed man has him as its actor.
pub fn doer_and_target(e: &FightRow) -> Option<(ActorId, ActorId)> {
    let (a, t) = (e.actor?, e.target?);
    Some(if e.code == "pushed" { (t, a) } else { (a, t) })
}

/// Indices of the forced phase: after the leading notes, gaps without a target and forced rows,
/// one per actor (a repeated actor ends the phase).
pub fn forced_phase(ev: &[FightRow]) -> BTreeSet<usize> {
    let mut i = 0;
    while i < ev.len() && NOTE.contains(&ev[i].code.as_str()) {
        i += 1;
    }
    let mut out = BTreeSet::new();
    let mut seen: BTreeSet<Option<ActorId>> = BTreeSet::new();
    while i < ev.len()
        && ((ev[i].code == "gap" && ev[i].target.is_none()) || ev[i].code == "forced")
        && !seen.contains(&ev[i].actor)
    {
        seen.insert(ev[i].actor);
        out.insert(i);
        i += 1;
    }
    out
}

/// Row j is a free strike at someone retreating: only free-strike rows follow up to the retreat,
/// and the one retreating is the target of j or a ward the target covered.
pub fn free_strike(ev: &[FightRow], j: usize) -> bool {
    let tgt = ev[j].target;
    let mut wards: BTreeSet<Option<ActorId>> = BTreeSet::from([tgt]);
    for e in &ev[j + 1..] {
        if e.code == "cover_taken" && e.actor == tgt {
            wards.insert(e.target);
        }
        // He got away, or the blow itself ended his leaving.
        if e.code == "retreat" || (e.code == "no_option" && e.why.is_some()) {
            return wards.contains(&e.actor);
        }
        if !FREE_BLOCK.contains(&e.code.as_str()) {
            return false;
        }
    }
    false
}

/// The row that tells how the own move of `a` came out.
fn own_row(a: ActorId, ev: &[FightRow], start: usize, mv: &MoveSpec) -> Option<usize> {
    let aim = ev[start].target.or(mv.target);
    let early = forced_phase(ev);
    let mut wards: BTreeSet<ActorId> = BTreeSet::new();
    for (j, e) in ev.iter().enumerate().skip(start + 1) {
        let code = e.code.as_str();
        if code == "cover_taken" && aim.is_some() && e.target == aim {
            if let Some(x) = e.actor {
                wards.insert(x);
            }
        }
        if e.actor != Some(a) || !OWN_RESULT.contains(&code) || early.contains(&j) {
            continue;
        }
        if (e.forced && !mv.forced) || !goes_with(code, &mv.key) {
            continue;
        }
        // His flight in panic is the flight he chose.
        if mv.key == "flee" && e.why.as_deref() == Some("panic") {
            continue;
        }
        let aimed = AIMED.contains(&code);
        if aimed && e.target != aim && !e.target.is_some_and(|t| wards.contains(&t)) {
            continue;
        }
        if aimed && code != "gap" && mv.key != "strike" && free_strike(ev, j) {
            continue;
        }
        return Some(j);
    }
    None
}

/// The fight row that made the move of a fail, as an index into ev (w3 3.12.1 move_fail).
pub fn move_fail(a: ActorId, ev: &[FightRow], mv: Option<&MoveSpec>) -> Option<usize> {
    if let Some(m) = mv {
        if let Some(start) = ev
            .iter()
            .position(|e| e.code == "chosen" && e.actor == Some(a))
        {
            if pushes(&m.key) {
                let aim = ev[start].target.or(m.target);
                if let Some(j) = ev.iter().position(|e| held(a, aim, e)) {
                    return Some(j);
                }
            }
            return own_row(a, ev, start, m)
                .filter(|j| MOVE_FAIL_OWN.contains(&ev[*j].code.as_str()));
        }
    }
    ev.iter().position(|e| {
        (MOVE_FAIL_OWN.contains(&e.code.as_str()) && e.actor == Some(a)) || held(a, None, e)
    })
}

/// How a chosen move that did not come off is told to who made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    /// What became of it; the view names it after the move: "strike.dodged".
    pub word: &'static str,
    pub why: Option<RefuseReason>,
    /// What his body did instead, as the verb of its effort.
    pub instead: Option<&'static str>,
}

/// The causes that take the whole body: nothing he chose is done beside them.
pub fn takes_body(cause: &str) -> bool {
    matches!(cause, "panic" | "swept" | "shock" | "unconscious")
}

/// What drove the move out, by the cause of the forced one (`ForcedCause`).
pub fn driven_out(cause: &str) -> Told {
    let (word, why, instead) = match cause {
        "panic" => ("lost_to_panic", None, Some("flee")),
        "grabbed" => (
            "prevented_by_hold",
            Some(RefuseReason::BodyHeld),
            Some("escape"),
        ),
        "pushed" => ("prevented_by_push", None, None),
        "swept" => ("swept_away", None, Some("swim")),
        "shock" => ("collapsed", Some(RefuseReason::BodyDown), Some("lie")),
        "unconscious" => ("senseless", Some(RefuseReason::BodyDown), Some("lie")),
        "fell" => ("fell", Some(RefuseReason::BodyDown), None),
        "cornered" => ("no_way_out", Some(RefuseReason::PlaceNoRoad), None),
        "not_able" => ("body_gave_out", Some(RefuseReason::BodyDown), None),
        _ => ("prevented", None, None),
    };
    Told { word, why, instead }
}

/// How a failure row reads to who made the move. `sees`: he perceives whom he aimed at. Who strikes into the dark knows
/// only that nothing was there; a parry he feels in his hand.
fn fail_word(code: &str, sees: bool) -> Told {
    use RefuseReason as R;
    let (word, why) = match code {
        "miss" => ("missed", None),
        "dodged" if sees => ("dodged", Some(R::ContestLost)),
        "dodged" => ("missed", None),
        "parried" => ("parried", Some(R::ContestLost)),
        "out_of_reach" => ("out_of_reach", Some(R::ThingNoReach)),
        "no_weapon" => ("no_weapon", Some(R::ThingNoTool)),
        "push_held" => ("held_firm", Some(R::ContestLost)),
        "grab_failed" | "wrest_failed" | "kept_failed" => ("failed", Some(R::ContestLost)),
        "breach_blocked" => ("blocked", None),
        "step_lost" => ("place_taken", None),
        "target_bad" => ("no_target", Some(R::ThingNoReach)),
        "no_option" => ("not_possible", None),
        "gap" => ("not_possible", Some(R::World)),
        we_links::society::HOLDS_GROUND => ("held_by_order", None),
        _ => ("failed", None),
    };
    Told {
        word,
        why,
        instead: None,
    }
}

/// What truly became of the move `mv` of `a`; None = it was done. `forced`: the cause of the forced move of his body in
/// this moment.
pub fn told_of(
    a: ActorId,
    ev: &[FightRow],
    mv: &MoveSpec,
    forced: Option<&str>,
    sees: bool,
) -> Option<Told> {
    let fail = move_fail(a, ev, Some(mv));
    let start = ev
        .iter()
        .position(|e| e.code == "chosen" && e.actor == Some(a));
    let aim = start.and_then(|i| ev[i].target).or(mv.target);
    let own = start.and_then(|i| own_row(a, ev, i, mv)).or(fail);
    // His flight in panic is the flight he chose.
    let fled = mv.key == "flee" && forced == Some("panic");
    if let Some(c) = forced.filter(|c| takes_body(c) && !fled) {
        if own.is_none() || fail.is_some_and(|j| NOTE.contains(&ev[j].code.as_str())) {
            return Some(driven_out(c));
        }
    }
    if let Some(j) = fail {
        return Some(match &ev[j].why {
            Some(c) => driven_out(c),
            None => fail_word(&ev[j].code, sees),
        });
    }
    let came_off = own.is_some()
        || ev.iter().any(|e| match e.code.as_str() {
            "pushed" => pushes(&mv.key) && aim.is_some() && e.actor == aim,
            "released" => mv.key == "escape" && e.actor == Some(a),
            _ => false,
        });
    if came_off || fled {
        return None;
    }
    if let Some(c) = forced {
        return Some(driven_out(c));
    }
    // A blow or a hold always leaves a row: without one it never came to it.
    matches!(
        mv.key.as_str(),
        "strike" | "shove" | "press" | "grab" | "wrest" | "keep"
    )
    .then_some(Told {
        word: "came_to_nothing",
        why: None,
        instead: None,
    })
}

/// What a fight row tells a person beside the result of his own move: verb and feel. `sees`: he perceives the other one
/// of the row.
pub fn tidings(me: ActorId, e: &FightRow, sees: bool) -> Option<(&'static str, Feel)> {
    let mine = e.actor == Some(me);
    let at_me = !mine && e.target == Some(me);
    Some(match e.code.as_str() {
        // From now on his legs run, whatever he chooses.
        "panic" if mine => ("panic.flight", Feel::Going),
        "steady" if mine => ("panic.over", Feel::Done),
        "released" if mine => ("hold.broken", Feel::Done),
        "released" if at_me => ("hold.lost", Feel::Stopped),
        "free_strike" if mine => ("free_strike.hit", Feel::Done),
        "parried" if at_me => ("defence.parried", Feel::Done),
        "dodged" if at_me => ("defence.dodged", Feel::Done),
        "push_held" if at_me => ("defence.stood_firm", Feel::Done),
        "miss" if at_me && sees => ("foe.missed", Feel::Done),
        "fell" if mine => ("body.fell", Feel::Stopped),
        _ => return None,
    })
}

/// A verb or fight key that stands a lying person up (POSTURE_OF_VERB -> stand).
pub fn is_rise_verb(v: &str) -> bool {
    matches!(v, "stand" | "rise" | "stand_up" | "get_up")
}

/// How the row of a fought move ends (w3 3.12.1 settle).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Settled {
    pub failed: bool,
    /// The fight row that caused it (None for a failed rise without a cause row).
    pub fail: Option<usize>,
}

/// settle(row, a, fought, events, prone0, move): a fought move fails by its own failure row; a
/// rise of someone who lay before the packet fails without a stood_up row of his.
pub fn settle(
    a: ActorId,
    fought: bool,
    ev: &[FightRow],
    prone0: &BTreeSet<ActorId>,
    verb: &str,
    mv: Option<&MoveSpec>,
) -> Settled {
    let fail = if fought { move_fail(a, ev, mv) } else { None };
    let rise_failed = prone0.contains(&a)
        && is_rise_verb(verb)
        && !ev
            .iter()
            .any(|e| e.code == "stood_up" && e.actor == Some(a));
    Settled {
        failed: fail.is_some() || rise_failed,
        fail,
    }
}

/// The fight code that tells the same deed as a successful bare move (w3 3.12.1 one deed = one
/// line): strike:hit, grab:grabbed, keep:kept, drag:dragged, bandage|tourniquet:aided,
/// cover:covered, retreat:retreat, rise:stood_up.
pub fn deed_code(key: &str) -> Option<&'static str> {
    Some(match key {
        "strike" => "hit",
        "grab" => "grabbed",
        "keep" => "kept",
        "drag" => "dragged",
        "bandage" | "tourniquet" => "aided",
        "cover" => "covered",
        "retreat" => "retreat",
        "rise" | "stand" | "stand_up" => "stood_up",
        _ => return None,
    })
}

/// The richer row replacing a successful bare move: same actor, same target, the deed code.
pub fn deed_row(a: ActorId, mv: &MoveSpec, ev: &[FightRow]) -> Option<usize> {
    let code = deed_code(&mv.key)?;
    ev.iter().position(|e| {
        e.code == code
            && e.actor == Some(a)
            && !e.forced
            && (mv.target.is_none() || e.target == mv.target || e.target.is_none())
    })
}

/// Fight codes where the actor's body touches the target (w3 3.12.2 CONTACT_CODES).
pub const CONTACT_CODES: [&str; 11] = [
    "grabbed",
    "hit",
    "free_strike",
    "pushed",
    "dragged",
    "drag_moved",
    "wrested",
    "beast_attack",
    "kept",
    "kept_failed",
    "released",
];

/// The viewer sees the actor at Figure or better in these percepts.
pub fn sees_figure(ps: &[Percept], a: ActorId) -> bool {
    ps.iter().any(|p| {
        p.src == PerceptSource::Actor(a)
            && matches!(p.level, PerceptLevel::Sight(l) if l >= SightLevel::Figure)
    })
}

/// The viewer hears the actor at all.
pub fn hears_any(ps: &[Percept], a: ActorId) -> bool {
    ps.iter().any(|p| {
        p.src == PerceptSource::Actor(a)
            && matches!(p.level, PerceptLevel::Hearing(l) if l > HearLevel::None)
    })
}

/// Any percept of the viewer on the actor (level != none).
pub fn any_percept(ps: &[Percept], a: ActorId) -> bool {
    ps.iter()
        .any(|p| p.src == PerceptSource::Actor(a) && !p.level.is_none())
}

/// Percepts and heard utterances of one moment, by viewer (perceive_rows).
#[derive(Clone, Debug, Default)]
pub struct Sensed<'a> {
    /// None = no arena: everyone perceives everyone.
    pub percepts: Option<&'a BTreeMap<ActorId, Vec<Percept>>>,
    /// Who heard whose utterance above None this moment.
    pub heard: BTreeMap<ActorId, BTreeSet<ActorId>>,
}

impl Sensed<'_> {
    /// The viewer perceives the outcome of the actor's move: it is his own, or he sees the actor
    /// at Figure or better, or he felt the actor through the ground, or he heard the actor's utterance
    /// (w3 3.12 perceive_rows).
    pub fn perceives(&self, viewer: ActorId, actor: ActorId) -> bool {
        if viewer == actor {
            return true;
        }
        let Some(p) = self.percepts else { return true };
        let seen = p.get(&viewer).is_some_and(|ps| sees_figure(ps, actor));
        let felt = p.get(&viewer).is_some_and(|ps| {
            ps.iter().any(|x| {
                x.src == PerceptSource::Actor(actor)
                    && x.level == PerceptLevel::Vibration(VibrationLevel::Felt)
            })
        });
        seen || felt || self.heard.get(&viewer).is_some_and(|h| h.contains(&actor))
    }
}

/// Contacts felt by a target who does not perceive the actor's outcome (w3 3.12.2): pairs of
/// (target, index of the fight row). No percepts -> nothing; never the same row twice.
pub fn felt_contacts(ev: &[FightRow], sensed: &Sensed<'_>) -> Vec<(ActorId, usize)> {
    if sensed.percepts.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (j, e) in ev.iter().enumerate() {
        let Some((a, t)) = doer_and_target(e) else {
            continue;
        };
        if a == t || !CONTACT_CODES.contains(&e.code.as_str()) {
            continue;
        }
        if sensed.perceives(t, a) {
            continue;
        }
        if !out.contains(&(t, j)) {
            out.push((t, j));
        }
    }
    out
}

/// Deed and role of the target for a fight code (w3 3.12.5 table).
pub fn deed_of(code: &str) -> Option<(DeedKind, TieRole)> {
    Some(match code {
        "hit" | "free_strike" | "pushed" | "grabbed" => (DeedKind::Struck, TieRole::Victim),
        "miss" | "parried" | "dodged" => (DeedKind::Threatened, TieRole::Victim),
        "aided" | "drag_assist" => (DeedKind::Helped, TieRole::Beneficiary),
        "dragged" => (DeedKind::PulledOut, TieRole::Beneficiary),
        "covered" => (DeedKind::Saved, TieRole::Beneficiary),
        _ => return None,
    })
}

/// A perceived deed of a moment: who did what to whom, and who perceived it in which role.
#[derive(Clone, Debug, PartialEq)]
pub struct TieDeed {
    pub deed: DeedKind,
    pub actor: ActorId,
    pub target: ActorId,
    /// Perceivers in id order with their role (the target in his role, others witnesses).
    pub perceivers: Vec<(ActorId, TieRole)>,
}

/// Tie deeds of a moment (w3 3.12.5): perceivers are the target plus every present viewer with
/// any percept on the actor or the target, minus the actor. No percepts -> all present perceive.
pub fn tie_deeds(
    ev: &[FightRow],
    percepts: Option<&BTreeMap<ActorId, Vec<Percept>>>,
    present: &[ActorId],
) -> Vec<TieDeed> {
    let mut out = Vec::new();
    for e in ev {
        let Some((a, t)) = doer_and_target(e) else {
            continue;
        };
        if a == t {
            continue;
        }
        let Some((deed, role)) = deed_of(&e.code) else {
            continue;
        };
        let mut who: BTreeMap<ActorId, TieRole> = BTreeMap::new();
        who.insert(t, role);
        for v in present {
            if *v == a || *v == t {
                continue;
            }
            let sees = match percepts {
                None => true,
                Some(p) => p
                    .get(v)
                    .is_some_and(|ps| any_percept(ps, a) || any_percept(ps, t)),
            };
            if sees {
                who.insert(*v, TieRole::Witness);
            }
        }
        out.push(TieDeed {
            deed,
            actor: a,
            target: t,
            perceivers: who.into_iter().collect(),
        });
    }
    out
}

/// Emotion of an event touching an actor, with strength 1..10 (w3 3.12.5 salience table)
/// [owner-proposed, kept as a table].
pub fn salience_of(code: &str) -> Option<(&'static str, u8)> {
    Some(match code {
        "hit" | "free_strike" => ("fear", 7),
        "pushed" => ("anger", 4),
        "grabbed" => ("fear", 5),
        "miss" => ("fear", 4),
        "parried" | "dodged" => ("fear", 3),
        "aided" | "drag_assist" => ("gratitude", 5),
        "dragged" => ("relief", 6),
        "covered" => ("gratitude", 7),
        _ => return None,
    })
}

/// The strongest emotion of the moment for a among the events aimed at him; ties keep the first.
pub fn moment_salience(a: ActorId, ev: &[FightRow]) -> Option<(&'static str, u8)> {
    let mut best: Option<(&'static str, u8)> = None;
    for e in ev {
        if doer_and_target(e).is_none_or(|(by, t)| t != a || by == a) {
            continue;
        }
        if let Some(s) = salience_of(&e.code) {
            if best.is_none_or(|b| s.1 > b.1) {
                best = Some(s);
            }
        }
    }
    best
}

/// The strongest emotion of the moment for `a` toward each one who did something to him: fight code,
/// emotion, strength; ties keep the first.
pub fn salience_by(a: ActorId, ev: &[FightRow]) -> BTreeMap<ActorId, (String, &'static str, u8)> {
    let mut out: BTreeMap<ActorId, (String, &'static str, u8)> = BTreeMap::new();
    for e in ev {
        let Some((by, t)) = doer_and_target(e) else {
            continue;
        };
        if t != a || by == a {
            continue;
        }
        let Some((emotion, strength)) = salience_of(&e.code) else {
            continue;
        };
        if out.get(&by).is_none_or(|b| strength > b.2) {
            out.insert(by, (e.code.clone(), emotion, strength));
        }
    }
    out
}

/// A body event as others can perceive it (w3 3.12.6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BodyCue {
    Vomit,
    Seizure,
    Faint,
    /// "woke" after a loss of consciousness: comes to.
    ComesTo,
    /// "woke" from sleep.
    WokeSleep,
    FellAsleep,
}

/// Causes of a "woke" that mean coming to (w3 3.12.6).
pub const COMES_TO_CAUSES: [&str; 10] = [
    "recovered",
    "breathing",
    "blood_loss",
    "alcohol",
    "drowning",
    "hypothermia",
    "heatstroke",
    "shock",
    "substance",
    "asphyxia",
];

/// Cue of a body event kind code (with the cause code for "woke").
pub fn body_cue(kind: &str, cause: Option<&str>) -> Option<BodyCue> {
    Some(match kind {
        "vomit" => BodyCue::Vomit,
        "seizure" => BodyCue::Seizure,
        "faint" => BodyCue::Faint,
        "fell_asleep" => BodyCue::FellAsleep,
        "woke" if cause.is_some_and(|c| COMES_TO_CAUSES.contains(&c)) => BodyCue::ComesTo,
        "woke" => BodyCue::WokeSleep,
        _ => return None,
    })
}

/// How a viewer perceives a body cue.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CueSeen {
    Own,
    Seen,
    /// A sound of unknown source.
    Heard,
    Not,
}

/// The subject perceives his own event except faint and fell_asleep; a viewer seeing him at Figure
/// or better perceives it; a viewer only hearing him perceives vomit / seizure / faint as a
/// sound; waking and falling asleep are silent.
pub fn cue_seen(cue: BodyCue, own: bool, sees: bool, hears: bool) -> CueSeen {
    if own {
        return if matches!(cue, BodyCue::Faint | BodyCue::FellAsleep) {
            CueSeen::Not
        } else {
            CueSeen::Own
        };
    }
    if sees {
        return CueSeen::Seen;
    }
    if hears && matches!(cue, BodyCue::Vomit | BodyCue::Seizure | BodyCue::Faint) {
        return CueSeen::Heard;
    }
    CueSeen::Not
}

/// Verbs in motion for involuntary sleep (w3 3.12.3 MOVING_VERBS).
pub const MOVING_VERBS: [&str; 5] = ["go", "run", "leave", "flee", "swim"];

/// Posture class of the doze roll (w3 3.12.4): in motion for a moving verb, else by the body
/// posture; kneeling counts as sitting.
pub fn doze_posture(verb: Option<&str>, posture: Posture) -> DozePosture {
    if verb.is_some_and(|v| MOVING_VERBS.contains(&v)) {
        return DozePosture::Moving;
    }
    match posture {
        Posture::LieDown | Posture::LieUp => DozePosture::Lying,
        Posture::Sit | Posture::Kneel => DozePosture::Sitting,
        Posture::Stand | Posture::Swim => DozePosture::Standing,
    }
}

/// Posture a verb sets on land (w3 3.12.3).
pub fn posture_of_verb(v: &str) -> Option<Posture> {
    Some(match v {
        "sit" => Posture::Sit,
        "lie" => Posture::LieUp,
        "stand" | "rise" | "stand_up" => Posture::Stand,
        "kneel" => Posture::Kneel,
        _ => return None,
    })
}

/// Swim mode a verb sets in water (w3 3.12.3).
pub fn swim_of_verb(v: &str) -> Option<SwimMode> {
    Some(match v {
        "swim" => SwimMode::Swim,
        "tread" => SwimMode::Tread,
        "hold_on_water" | "tow_to_shore" | "hold" | "drag" => SwimMode::HoldOther,
        _ => return None,
    })
}

/// MET of a verb or fight key (w3 3.12.3 exertion.met_of, Ainsworth Compendium via the we-body
/// Activity table). Unknown verb -> None: the body assumes rest, never a guess.
pub fn met_of_verb(v: &str) -> Option<f64> {
    // Who only stands on his guard does no more than the fight itself counts for it.
    if matches!(v, "hold" | "cover" | "signal" | "surrender") {
        return Some(we_fight::ctx::FightParams::default().met_guard);
    }
    let a = match v {
        "sit" | "be_silent" => Activity::Sit,
        "freeze"
        | "look_around"
        | "order"
        | "hearten"
        | "intimidate"
        | "incite"
        | crate::observe::CALL_CLASS => Activity::Stand,
        "lie" | "sleep" => Activity::Lie,
        "stand" | "rise" | "stand_up" | "wait" | "look" | "listen" | "speak" | "say" => {
            Activity::Stand
        }
        "go" | "walk" | "leave" | "approach" | "withdraw" | "step" => Activity::Walk,
        "run" | "flee" | "chase" => Activity::Dash,
        "strike" | "grab" | "push" | "wrest" | "keep" | "breach" | "shove" | "press" | "escape" => {
            Activity::Fight
        }
        "parry" | "dodge" | "retreat" => Activity::FightSlow,
        "drag" | "tow_to_shore" => Activity::Drag,
        "swim" | "dive" => Activity::SwimLeisure,
        "tread" | "hold_on_water" | "float" => Activity::Tread,
        "bandage" | "tourniquet" | "aid" | "press_wound" | "draw" | "stow" | "drop" | "touch"
        | "check_breath" | "show_palm" => Activity::HandWork,
        "cook" | "food.cook" => Activity::Cooking,
        "carry" => Activity::Carry7Level,
        _ => return None,
    };
    Some(a.met())
}

/// The beat is due (w3 3.17): at most one per scene, right after the first two consecutive still
/// moments, or at late_point = max(2, max_moments div 3) moments if the scene never stalled.
pub fn beat_due(fired: bool, still_run: u32, moments: u32, max_moments: u32) -> bool {
    if fired {
        return false;
    }
    still_run >= 2 || moments >= (max_moments / 3).max(2)
}

/// [NEW] A beat key fits the setting: a dotted segment "indoor" / "outdoor" needs that setting,
/// "day" / "night" needs daylight / darkness; keys without such a segment always fit.
pub fn beat_fits(key: &str, indoors: bool, daylight: bool) -> bool {
    key.split('.').all(|seg| match seg {
        "indoor" => indoors,
        "outdoor" => !indoors,
        "day" => daylight,
        "night" => !daylight,
        _ => true,
    })
}

/// The beat of a scene: of the fitting keys sorted, the one at index mod len (w3 3.17).
pub fn beat_pick(keys: &[String], index: u64, indoors: bool, daylight: bool) -> Option<String> {
    let mut fit: Vec<&String> = keys
        .iter()
        .filter(|k| beat_fits(k, indoors, daylight))
        .collect();
    fit.sort();
    fit.dedup();
    if fit.is_empty() {
        return None;
    }
    let i = (index % fit.len() as u64) as usize;
    Some(fit[i].clone())
}

/// Perception groups of a moment (w3 3.12 crowd batching): the key of a viewer is the sorted
/// set of himself plus every source he perceives at a level other than none; viewers with equal
/// keys perceive the same set and can share one NPC evaluation. Groups in key order, members in
/// id order. The key is the set itself (no hash, so no collisions).
pub fn perception_groups(
    percepts: &BTreeMap<ActorId, Vec<Percept>>,
) -> Vec<(BTreeSet<PerceptSource>, Vec<ActorId>)> {
    let mut groups: BTreeMap<BTreeSet<PerceptSource>, Vec<ActorId>> = BTreeMap::new();
    for (viewer, ps) in percepts {
        let mut key: BTreeSet<PerceptSource> = BTreeSet::from([PerceptSource::Actor(*viewer)]);
        key.extend(ps.iter().filter(|p| !p.level.is_none()).map(|p| p.src));
        groups.entry(key).or_default().push(*viewer);
    }
    groups.into_iter().collect()
}

/// Severity from which a fresh bleeding wound is a death risk (0..=5 combat scale; 3 = a wound
/// that bleeds into shock without care) \[NEW\] \[unverified\].
pub const RISK_SEVERITY: u8 = 3;
/// A wound younger than this is fresh, s (\[NEW\]: the first hour, the "golden hour" of trauma care).
pub const RISK_FRESH_S: f64 = 3600.0;

/// A body at risk of death that someone at the place could change (w3 8.10 death-risk trigger,
/// \[NEW\]): unconscious, or a fresh wound of at least RISK_SEVERITY that still bleeds.
/// Rows of wounds are (severity, bleeding, age_s).
pub fn death_risk(alive: bool, unconscious: bool, wounds: &[(u8, bool, f64)]) -> bool {
    alive
        && (unconscious
            || wounds.iter().any(|(sev, bleeding, age)| {
                *sev >= RISK_SEVERITY && *bleeding && *age < RISK_FRESH_S
            }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn r(code: &str, a: Option<u64>, t: Option<u64>) -> FightRow {
        FightRow::new(code, a.map(p), t.map(p))
    }
    fn mv(key: &str, t: Option<u64>) -> MoveSpec {
        MoveSpec {
            key: key.into(),
            target: t.map(p),
            forced: false,
        }
    }
    fn sight(src: ActorId, l: SightLevel) -> Percept {
        Percept {
            src: PerceptSource::Actor(src),
            level: PerceptLevel::Sight(l),
            bearing: we_contracts::scales::BearingKey::Ahead,
            what: vec![],
            traits: vec![],
            flags: vec![],
            strength: 1.0,
            dist_m: None,
            place: None,
        }
    }

    #[test]
    fn each_doer_is_felt_at_his_strongest() {
        let ev = vec![
            r("miss", Some(2), Some(1)),
            r("hit", Some(2), Some(1)),
            r("pushed", Some(3), Some(1)),
            r("hit", Some(1), Some(2)),
            r("hit", Some(1), Some(1)),
            r("hit", None, Some(1)),
            r("chosen", Some(4), Some(1)),
        ];
        assert_eq!(
            salience_by(p(1), &ev),
            BTreeMap::from([
                (p(2), ("hit".to_string(), "fear", 7)),
                (p(3), ("pushed".to_string(), "anger", 4)),
            ])
        );
        // Equal strength: the first row stands.
        let ev = vec![
            r("free_strike", Some(2), Some(1)),
            r("hit", Some(2), Some(1)),
        ];
        assert_eq!(salience_by(p(1), &ev)[&p(2)].0, "free_strike");
        assert!(salience_by(p(3), &ev).is_empty());
    }

    #[test]
    fn who_feels_the_actor_through_the_ground_perceives_his_outcome() {
        let felt = |l: VibrationLevel| {
            let mut x = sight(p(2), SightLevel::Figure);
            x.level = PerceptLevel::Vibration(l);
            BTreeMap::from([(p(1), vec![x])])
        };
        let near = felt(VibrationLevel::Felt);
        let s = Sensed {
            percepts: Some(&near),
            heard: BTreeMap::new(),
        };
        assert!(s.perceives(p(1), p(2)));
        assert!(!s.perceives(p(1), p(3)));
        assert!(!s.perceives(p(2), p(1)));
    }

    #[test]
    fn own_miss_and_out_of_reach_fail_the_move() {
        let ev = vec![r("chosen", Some(1), Some(2)), r("miss", Some(1), Some(2))];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), Some(1));
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("out_of_reach", Some(1), Some(2)),
        ];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), Some(1));
        let ev = vec![r("chosen", Some(1), Some(2)), r("hit", Some(1), Some(2))];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), None);
    }

    #[test]
    fn a_cover_intercept_gap_is_not_the_strikers_failure() {
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("gap", Some(3), Some(2)),
            r("hit", Some(1), Some(2)),
        ];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), None);
    }

    #[test]
    fn forced_phase_and_fear_gaps_are_not_failures() {
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("gap", Some(1), None),
            r("hit", Some(1), Some(2)),
        ];
        assert_eq!(forced_phase(&ev), BTreeSet::from([1]));
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), None);
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("chosen", Some(2), Some(1)),
            r("hit", Some(2), Some(1)),
            r("gap", Some(1), None),
        ];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), None);
    }

    #[test]
    fn a_free_strike_miss_is_not_the_failure_of_a_non_strike_move() {
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("miss", Some(1), Some(2)),
            r("retreat", Some(2), None),
            r("pushed", Some(1), Some(2)),
        ];
        assert!(free_strike(&ev, 1));
        assert_eq!(move_fail(p(1), &ev, Some(&mv("push", Some(2)))), None);
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), Some(1));
    }

    #[test]
    fn a_forced_row_is_not_the_result_of_a_chosen_move() {
        let mut row = r("miss", Some(1), Some(2));
        row.forced = true;
        let ev = vec![r("chosen", Some(1), Some(2)), row];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), None);
        let forced = MoveSpec {
            forced: true,
            ..mv("strike", Some(2))
        };
        assert_eq!(move_fail(p(1), &ev, Some(&forced)), Some(1));
    }

    #[test]
    fn a_miss_on_the_coverer_of_the_target_is_a_failure() {
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("cover_taken", Some(3), Some(2)),
            r("miss", Some(1), Some(3)),
        ];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", Some(2)))), Some(2));
    }

    #[test]
    fn the_catalogue_filled_target_is_honoured_and_push_held_fails_the_pusher() {
        let ev = vec![r("chosen", Some(1), Some(2)), r("miss", Some(1), Some(2))];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("strike", None))), Some(1));
        let ev = vec![
            r("chosen", Some(1), Some(2)),
            r("push_held", Some(2), Some(1)),
        ];
        assert_eq!(move_fail(p(1), &ev, Some(&mv("push", Some(2)))), Some(1));
        let ev = vec![r("no_option", Some(1), None)];
        assert_eq!(move_fail(p(1), &ev, None), Some(0));
    }

    /// Review pass 4: a holder whose flight was dropped has no "chosen" row; his own row fails the
    /// move, and nobody else's.
    #[test]
    fn a_refused_flight_fails_the_move_of_the_holder() {
        let ev = vec![
            r("chosen", Some(2), Some(1)),
            r("holds_ground", Some(1), None),
        ];
        let flee = mv("flee", None);
        assert_eq!(move_fail(p(1), &ev, Some(&flee)), Some(1));
        assert!(settle(p(1), true, &ev, &BTreeSet::new(), "flee", Some(&flee)).failed);
        assert_eq!(move_fail(p(2), &ev, Some(&mv("strike", Some(1)))), None);
    }

    #[test]
    fn a_rise_without_stood_up_fails() {
        let prone = BTreeSet::from([p(1)]);
        let ev0 = vec![r("chosen", Some(1), None)];
        let s = settle(p(1), true, &ev0, &prone, "stand", Some(&mv("stand", None)));
        assert!(s.failed && s.fail.is_none());
        let ev = vec![r("chosen", Some(1), None), r("stood_up", Some(1), None)];
        assert!(!settle(p(1), true, &ev, &prone, "stand", Some(&mv("stand", None))).failed);
        assert_eq!(deed_row(p(1), &mv("stand", None), &ev), Some(1));
        // a row the fight flagged as forced is no deed of a chosen move
        let forced = vec![
            r("chosen", Some(1), None),
            FightRow::flagged(
                "stood_up",
                Some(ActorId::Person(we_core::id::PersonId(1))),
                None,
                true,
            ),
        ];
        assert!(forced[1].forced && !FightRow::flagged("stood_up", None, None, false).forced);
        assert_eq!(deed_row(p(1), &mv("stand", None), &forced), None);
    }

    #[test]
    fn contacts_in_the_dark_are_felt_and_seen_ones_are_not() {
        let ev = vec![r("grabbed", Some(1), Some(2)), r("miss", Some(1), Some(2))];
        let dark: BTreeMap<ActorId, Vec<Percept>> = BTreeMap::new();
        let s = Sensed {
            percepts: Some(&dark),
            heard: BTreeMap::new(),
        };
        assert_eq!(felt_contacts(&ev, &s), vec![(p(2), 0)]);
        let lit = BTreeMap::from([(p(2), vec![sight(p(1), SightLevel::Face)])]);
        let s = Sensed {
            percepts: Some(&lit),
            heard: BTreeMap::new(),
        };
        assert!(felt_contacts(&ev, &s).is_empty());
        let s = Sensed {
            percepts: Some(&dark),
            heard: BTreeMap::from([(p(2), BTreeSet::from([p(1)]))]),
        };
        assert!(felt_contacts(&ev, &s).is_empty());
        assert!(felt_contacts(&ev, &Sensed::default()).is_empty());
        let ev = vec![r("kept", Some(1), Some(2)), r("released", Some(1), Some(2))];
        let dim = BTreeMap::from([(p(2), vec![sight(p(1), SightLevel::Silhouette)])]);
        let s = Sensed {
            percepts: Some(&dim),
            heard: BTreeMap::new(),
        };
        assert_eq!(felt_contacts(&ev, &s), vec![(p(2), 0), (p(2), 1)]);
    }

    #[test]
    fn tie_deeds_follow_the_table_and_the_percepts() {
        let ev = vec![
            r("hit", Some(1), Some(2)),
            r("covered", Some(3), Some(2)),
            r("step", Some(4), None),
        ];
        let ps = BTreeMap::from([
            (p(3), vec![sight(p(1), SightLevel::Motion)]),
            (p(4), vec![]),
        ]);
        let d = tie_deeds(&ev, Some(&ps), &[p(1), p(2), p(3), p(4)]);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].deed, DeedKind::Struck);
        assert_eq!(
            d[0].perceivers,
            vec![(p(2), TieRole::Victim), (p(3), TieRole::Witness)]
        );
        assert_eq!(d[1].deed, DeedKind::Saved);
        assert_eq!(d[1].perceivers, vec![(p(2), TieRole::Beneficiary)]);
        let all = tie_deeds(&ev, None, &[p(1), p(2), p(3), p(4)]);
        assert_eq!(all[0].perceivers.len(), 3);
        assert_eq!(moment_salience(p(2), &ev), Some(("fear", 7)));
        assert_eq!(moment_salience(p(1), &ev), None);
    }

    #[test]
    fn body_cues_are_perceived_by_the_rules() {
        assert_eq!(body_cue("woke", Some("drowning")), Some(BodyCue::ComesTo));
        assert_eq!(body_cue("woke", Some("noise")), Some(BodyCue::WokeSleep));
        assert_eq!(body_cue("hit", None), None);
        assert_eq!(cue_seen(BodyCue::Faint, true, true, true), CueSeen::Not);
        assert_eq!(cue_seen(BodyCue::Vomit, true, false, false), CueSeen::Own);
        assert_eq!(
            cue_seen(BodyCue::FellAsleep, false, true, false),
            CueSeen::Seen
        );
        assert_eq!(
            cue_seen(BodyCue::Seizure, false, false, true),
            CueSeen::Heard
        );
        assert_eq!(cue_seen(BodyCue::ComesTo, false, false, true), CueSeen::Not);
    }

    #[test]
    fn perception_groups_batch_viewers_with_the_same_view() {
        // 1 and 2 see each other: {1,2} for both; 3 sees 1 only: {1,3}; 4 sees nothing but a
        // none-level percept of 1: {4}.
        let mut none = sight(p(1), SightLevel::None);
        none.level = PerceptLevel::Sight(SightLevel::None);
        let ps = BTreeMap::from([
            (p(1), vec![sight(p(2), SightLevel::Face)]),
            (p(2), vec![sight(p(1), SightLevel::Figure)]),
            (p(3), vec![sight(p(1), SightLevel::Motion)]),
            (p(4), vec![none]),
        ]);
        let g = perception_groups(&ps);
        assert_eq!(g.len(), 3);
        let pair = g.iter().find(|(_, m)| m.len() == 2).expect("pair");
        assert_eq!(pair.1, vec![p(1), p(2)]);
        assert!(g.iter().any(|(k, m)| m == &vec![p(4)] && k.len() == 1));
        assert_eq!(perception_groups(&ps), g);
    }

    #[test]
    fn death_risk_needs_a_fresh_bleeding_wound_or_unconsciousness() {
        assert!(!death_risk(true, false, &[]));
        assert!(death_risk(true, true, &[]));
        assert!(!death_risk(false, true, &[]));
        assert!(death_risk(true, false, &[(3, true, 10.0)]));
        assert!(!death_risk(true, false, &[(3, false, 10.0)]));
        assert!(!death_risk(true, false, &[(2, true, 10.0)]));
        assert!(!death_risk(true, false, &[(5, true, 4000.0)]));
    }

    #[test]
    fn doze_posture_met_and_beats() {
        assert_eq!(
            doze_posture(Some("run"), Posture::Stand),
            DozePosture::Moving
        );
        assert_eq!(doze_posture(None, Posture::Kneel), DozePosture::Sitting);
        assert_eq!(
            doze_posture(Some("wait"), Posture::LieUp),
            DozePosture::Lying
        );
        assert_eq!(met_of_verb("walk"), Some(3.5));
        assert_eq!(met_of_verb("juggle"), None);
        assert!(!beat_due(false, 1, 1, 30));
        assert!(beat_due(false, 2, 2, 30));
        assert!(beat_due(false, 0, 10, 30));
        assert!(!beat_due(true, 5, 20, 30));
        assert!(beat_due(false, 0, 2, 3));
        let keys: Vec<String> = ["rain.outdoor", "knock.indoor", "kettle.indoor", "bird.day"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            beat_pick(&keys, 0, true, false).as_deref(),
            Some("kettle.indoor")
        );
        assert_eq!(
            beat_pick(&keys, 1, true, false).as_deref(),
            Some("knock.indoor")
        );
        assert_eq!(
            beat_pick(&keys, 0, false, true).as_deref(),
            Some("bird.day")
        );
        assert_eq!(
            beat_pick(&keys, 3, false, false).as_deref(),
            Some("rain.outdoor")
        );
        assert_eq!(beat_pick(&[], 3, false, false), None);
    }
}
