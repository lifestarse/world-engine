//! Law: offence, the chain of consequences, witnesses, the captive state machine and the court
//! verdict (s04b D.3; w1 3.24 pure rules). No probabilities: every step follows from witnesses,
//! guard density and distance.

use crate::culture::{Authority, CulturePack, DeedKind, LawCode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::CodeKey;
use we_contracts::keys::SideId;
use we_contracts::scales::{CaptiveState, HearLevel};
use we_contracts::social::{CaptiveStatus, LegalCode};
use we_core::id::ActorId;
use we_core::time::Instant;

/// Comfortable adult walking speed, m/s (Bohannon 1997).
pub const WALK_M_S: f64 = 1.4;

/// A deed to be qualified.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deed {
    pub kind: DeedKind,
    pub actor: ActorId,
    pub victim: Option<ActorId>,
    #[serde(default)]
    pub at_war_with_victim: bool,
    #[serde(default)]
    pub self_defence: bool,
    /// Done under an order of a legitimate superior (command::relation_of is Commander or Senior).
    #[serde(default)]
    pub under_order: bool,
}

/// A qualified offence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offence {
    pub offence: String,
    /// 1..3.
    pub severity: u8,
    pub code: LawCode,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Offence,
    Rumour,
    Report,
    GuardArrives,
    Search,
    Trial,
    Punishment,
}

/// Who acts in a law step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LawAgent {
    Person(ActorId),
    Guard,
    Judge(String),
}

/// One step of the chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LawStep {
    pub step: StepKind,
    pub who: Vec<LawAgent>,
    /// Minutes after the deed (0.1 resolution); None = after capture.
    pub after_min: Option<f64>,
    /// Offence key, punishment key or empty.
    pub what: String,
}

/// What the law knows about the settlement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettlementLaw {
    pub guard: u64,
    pub area_km2: Option<f64>,
    pub authority: Option<Authority>,
}

/// None for kinds outside the table; none for Killed/Struck/Wounded at war or in self-defence;
/// \[NEW\] (bug D-1) none for Killed/Struck/Wounded/Confined under a legitimate order when the pack says so.
pub fn qualify(d: &Deed, code: LawCode, pack: &CulturePack) -> Option<Offence> {
    let (offence, severity) = pack.offences.get(&d.kind)?;
    let violent = matches!(d.kind, DeedKind::Killed | DeedKind::Struck | DeedKind::Wounded);
    if violent && (d.at_war_with_victim || d.self_defence) {
        return None;
    }
    if pack.orders_excuse && d.under_order && (violent || d.kind == DeedKind::Confined) {
        return None;
    }
    Some(Offence { offence: offence.clone(), severity: (*severity).clamp(1, 3), code })
}

/// Mean nearest-neighbour distance of a Poisson field of guards: 0.5 / sqrt(density) (Clark & Evans 1954).
pub fn guard_distance_m(guards: u64, area_km2: f64) -> Option<f64> {
    if guards == 0 || !(area_km2 > 0.0) {
        return None;
    }
    Some(0.5 / we_core::math::sqrt(guards as f64 / (area_km2 * 1.0e6)))
}

fn round1(x: f64) -> f64 {
    we_core::math::round_to(x, 1)
}

/// The chain of consequences of a deed (s04b D.3).
#[allow(clippy::too_many_arguments)]
pub fn consequences(d: &Deed, witnesses: &[ActorId], guard_density_per_km2: Option<f64>, s: &SettlementLaw, code: LawCode, victim_alive: bool, actor_left: bool, pack: &CulturePack) -> Vec<LawStep> {
    let Some(off) = qualify(d, code, pack) else { return Vec::new() };
    let mut steps = vec![LawStep { step: StepKind::Offence, who: vec![LawAgent::Person(d.actor)], after_min: Some(0.0), what: off.offence.clone() }];
    let mut tellers: BTreeSet<ActorId> = witnesses.iter().copied().filter(|w| *w != d.actor).collect();
    if victim_alive {
        if let Some(v) = d.victim.filter(|v| *v != d.actor) {
            tellers.insert(v);
        }
    }
    if tellers.is_empty() {
        return steps; // impunity is the absence of the next step
    }
    let who: Vec<LawAgent> = tellers.into_iter().map(LawAgent::Person).collect();
    let dist = match guard_density_per_km2 {
        Some(rho) if rho > 0.0 => Some(0.5 / we_core::math::sqrt(rho / 1.0e6)),
        _ => s.area_km2.and_then(|a| guard_distance_m(s.guard, a)),
    };
    let Some(dist) = dist else {
        steps.push(LawStep { step: StepKind::Rumour, who, after_min: Some(0.0), what: off.offence });
        return steps;
    };
    let to_guard = dist / WALK_M_S / 60.0;
    let judge = LawAgent::Judge(pack.judges.get(&s.authority.unwrap_or_default()).cloned().unwrap_or_else(|| "council_of_elders".to_string()));
    steps.push(LawStep { step: StepKind::Report, who, after_min: Some(round1(to_guard)), what: off.offence.clone() });
    steps.push(LawStep { step: StepKind::GuardArrives, who: vec![LawAgent::Guard], after_min: Some(round1(2.0 * to_guard)), what: String::new() });
    if actor_left {
        steps.push(LawStep { step: StepKind::Search, who: vec![LawAgent::Guard], after_min: Some(round1(2.0 * to_guard)), what: String::new() });
    }
    steps.push(LawStep { step: StepKind::Trial, who: vec![judge.clone()], after_min: None, what: off.offence });
    let punish = pack.punish.get(&code).map(|p| p[usize::from(off.severity - 1)].clone()).unwrap_or_default();
    steps.push(LawStep { step: StepKind::Punishment, who: vec![judge], after_min: None, what: punish });
    steps
}

// ---------------------------------------------------------------- witnesses (w1 3.24)

/// How somebody witnessed an event.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Witnessed {
    Saw,
    Heard,
}

/// What one person perceived of events (by event id).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Percepts {
    pub saw: BTreeSet<u64>,
    pub heard: BTreeMap<u64, HearLevel>,
}

/// Saw if the id saw it; else Heard if the hear level >= Voice (pure noise does not make a witness);
/// the actor is never a witness.
pub fn how_witnessed(event: u64, actor: ActorId, percepts: &BTreeMap<ActorId, Percepts>) -> BTreeMap<ActorId, Witnessed> {
    let mut out = BTreeMap::new();
    for (id, p) in percepts {
        if *id == actor {
            continue;
        }
        if p.saw.contains(&event) {
            out.insert(*id, Witnessed::Saw);
        } else if p.heard.get(&event).is_some_and(|h| *h >= HearLevel::Voice) {
            out.insert(*id, Witnessed::Heard);
        }
    }
    out
}

// ---------------------------------------------------------------- captive state machine (w1 3.24)

/// A captive transition that the current state does not allow.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("captive transition {what} needs state {needs:?}, got {got:?}")]
pub struct CaptiveError {
    pub what: &'static str,
    pub needs: CaptiveState,
    pub got: CaptiveState,
}

fn need(rec: &CaptiveStatus, what: &'static str, needs: CaptiveState) -> Result<(), CaptiveError> {
    if rec.state == needs { Ok(()) } else { Err(CaptiveError { what, needs, got: rec.state }) }
}

fn code(s: &str) -> Option<CodeKey> {
    CodeKey::new(s).ok()
}

/// surrender: Asked. The engine never decides whether it is accepted - that is the opponent's move.
pub fn surrender(actor: ActorId, side: SideId, now: Instant, to: ActorId) -> CaptiveStatus {
    CaptiveStatus { actor, captor: to, side, since: now, state: CaptiveState::Asked, disarmed: false, bound: false, guarded_by: Vec::new(), ended_by: None }
}

/// accept: Asked -> Held.
pub fn accept(captor: ActorId, mut rec: CaptiveStatus, now: Instant) -> Result<CaptiveStatus, CaptiveError> {
    need(&rec, "accept", CaptiveState::Asked)?;
    rec.captor = captor;
    rec.since = now;
    rec.state = CaptiveState::Held;
    Ok(rec)
}

/// refuse: Asked -> no status.
pub fn refuse(rec: CaptiveStatus) -> Result<(), CaptiveError> {
    need(&rec, "refuse", CaptiveState::Asked)
}

pub fn disarm(mut rec: CaptiveStatus) -> Result<CaptiveStatus, CaptiveError> {
    need(&rec, "disarm", CaptiveState::Held)?;
    rec.disarmed = true;
    Ok(rec)
}

pub fn bind(mut rec: CaptiveStatus) -> Result<CaptiveStatus, CaptiveError> {
    need(&rec, "bind", CaptiveState::Held)?;
    rec.bound = true;
    Ok(rec)
}

/// Guards: sorted and unique, never the captive.
pub fn guard(mut rec: CaptiveStatus, guards: &[ActorId]) -> Result<CaptiveStatus, CaptiveError> {
    need(&rec, "guard", CaptiveState::Held)?;
    rec.guarded_by = guards.iter().copied().filter(|g| *g != rec.actor).collect::<BTreeSet<_>>().into_iter().collect();
    Ok(rec)
}

fn end(mut rec: CaptiveStatus, what: &'static str, by: &str) -> Result<CaptiveStatus, CaptiveError> {
    need(&rec, what, CaptiveState::Held)?;
    rec.state = CaptiveState::Free;
    rec.bound = false;
    rec.guarded_by.clear();
    rec.ended_by = code(by);
    Ok(rec)
}

/// release(by): Held -> Free with ended_by "release:<by>".
pub fn release(rec: CaptiveStatus, by: &str) -> Result<CaptiveStatus, CaptiveError> {
    end(rec, "release", &format!("release:{by}"))
}

/// escape: Held -> Free with ended_by "escape".
pub fn escape(rec: CaptiveStatus) -> Result<CaptiveStatus, CaptiveError> {
    end(rec, "escape", "escape")
}

/// A held and bound captive cannot fight.
pub fn can_fight(rec: &CaptiveStatus) -> bool {
    !(rec.state == CaptiveState::Held && rec.bound)
}

// ---------------------------------------------------------------- law case as a process (w1 3.24, 8b-D3)

/// How a sentence ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sentence {
    /// A share of cash is taken and the captive released.
    Fine { cut: u64 },
    /// The execution is to be carried out (the death itself is applied by the caller).
    Execution,
    /// \[NEW\] (w1 8.10) custody with a duration in days.
    Custody { days: u32 },
    /// The law is undecided (a gap): the person stays held.
    Undecided { gap: String },
}

/// What a case step asks the world to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseEvent {
    /// Tellers learn that the case was reported.
    Reported { tellers: Vec<ActorId>, offence: String },
    /// The guard arrives; the offender is detained if still in the settlement.
    Detained { actor: ActorId },
    GuardFoundNobody,
    SearchStarted,
    Sentenced(Sentence),
    /// Closed without a sentence: the offender fled the settlement.
    FugitiveClosed,
    Released,
}

/// An open case: the closed-form timings of 'consequences' turned into a schedule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LawCase {
    pub n: u32,
    /// Minute of the deed.
    pub minute: i64,
    pub deed: Deed,
    pub steps: Vec<LawStep>,
    /// Indices of steps already carried out.
    pub done: BTreeSet<usize>,
    pub held: bool,
    pub held_day: Option<i64>,
    pub sentence: Option<Sentence>,
    pub release_day: Option<i64>,
    pub closed: bool,
}

/// \[NEW\] custody days by severity for prison-like punishments \[unverified\].
pub const CUSTODY_DAYS: [u32; 3] = [30, 365, 3650];

impl LawCase {
    pub fn open(n: u32, minute: i64, deed: Deed, steps: Vec<LawStep>) -> LawCase {
        LawCase { n, minute, deed, steps, done: BTreeSet::new(), held: false, held_day: None, sentence: None, release_day: None, closed: false }
    }
    fn offence(&self) -> String {
        self.steps.first().map(|s| s.what.clone()).unwrap_or_default()
    }
    fn severity(&self, pack: &CulturePack) -> u8 {
        pack.offences.get(&self.deed.kind).map_or(1, |x| x.1)
    }
    /// Advance to 'now_minute' on local day 'day'. 'in_settlement' = the offender is alive and still
    /// there; 'cash' = the offender's cash; 'code' = the polity's legal code (a Gap leaves the sentence
    /// undecided). Each timed step fires once.
    pub fn step(&mut self, now_minute: i64, day: i64, in_settlement: bool, cash: u64, code: &we_core::gap::Known<LegalCode>, pack: &CulturePack) -> Vec<CaseEvent> {
        let mut out = Vec::new();
        if self.closed {
            return out;
        }
        for i in 0..self.steps.len() {
            let st = &self.steps[i];
            let Some(after) = st.after_min else { continue };
            if self.done.contains(&i) || (now_minute as f64) < self.minute as f64 + after {
                continue;
            }
            self.done.insert(i);
            match st.step {
                StepKind::Report => {
                    let tellers = st.who.iter().filter_map(|w| if let LawAgent::Person(p) = w { Some(*p) } else { None }).collect();
                    out.push(CaseEvent::Reported { tellers, offence: self.offence() });
                }
                StepKind::GuardArrives => {
                    if in_settlement {
                        self.held = true;
                        self.held_day = Some(day);
                        out.push(CaseEvent::Detained { actor: self.deed.actor });
                    } else {
                        out.push(CaseEvent::GuardFoundNobody);
                    }
                }
                StepKind::Search => out.push(CaseEvent::SearchStarted),
                _ => {}
            }
        }
        if self.held && self.sentence.is_none() && self.held_day.is_some_and(|d| day > d) {
            let word = self.steps.last().filter(|s| s.step == StepKind::Punishment).map(|s| s.what.clone()).unwrap_or_default();
            let fine = ["wergild", "fine", "penalty"].iter().any(|w| word.contains(w));
            let custody = ["prison", "labour", "exile", "beating", "feud"].iter().any(|w| word.contains(w));
            let sentence = if fine && !custody && !word.contains("execution") {
                match code.as_ref().value() {
                    Some(c) => Sentence::Fine { cut: c.fine_cut(cash) },
                    None => Sentence::Undecided { gap: we_contracts::social::GAP_LAW_FINE.to_string() },
                }
            } else if word.contains("execution") {
                match code.as_ref().value() {
                    Some(c) if c.executes() => Sentence::Execution,
                    Some(_) => Sentence::Custody { days: CUSTODY_DAYS[2] },
                    None => Sentence::Undecided { gap: we_contracts::social::GAP_LAW_DEATH.to_string() },
                }
            } else {
                Sentence::Custody { days: CUSTODY_DAYS[usize::from(self.severity(pack).clamp(1, 3) - 1)] }
            };
            match &sentence {
                Sentence::Fine { .. } => {
                    self.held = false;
                    self.closed = true;
                    out.push(CaseEvent::Sentenced(sentence.clone()));
                    out.push(CaseEvent::Released);
                }
                Sentence::Execution => {
                    self.closed = true;
                    out.push(CaseEvent::Sentenced(sentence.clone()));
                }
                Sentence::Custody { days } => {
                    self.release_day = Some(day + i64::from(*days));
                    out.push(CaseEvent::Sentenced(sentence.clone()));
                }
                Sentence::Undecided { .. } => out.push(CaseEvent::Sentenced(sentence.clone())),
            }
            self.sentence = Some(sentence);
        }
        if self.held && self.release_day.is_some_and(|d| day >= d) {
            self.held = false;
            self.closed = true;
            out.push(CaseEvent::Released);
        }
        let searched = self.steps.iter().enumerate().any(|(i, s)| s.step == StepKind::Search && self.done.contains(&i));
        if !self.held && !self.closed && searched && !in_settlement {
            self.closed = true;
            out.push(CaseEvent::FugitiveClosed);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::gap::Known;
    use we_core::id::PersonId;

    fn a(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn pack() -> &'static CulturePack {
        CulturePack::default_pack()
    }
    fn deed(kind: DeedKind) -> Deed {
        Deed { kind, actor: a(1), victim: Some(a(2)), at_war_with_victim: false, self_defence: false, under_order: false }
    }

    #[test]
    fn qualification() {
        assert_eq!(qualify(&deed(DeedKind::Stole), LawCode::Written, pack()).unwrap().offence, "theft");
        assert!(qualify(&Deed { at_war_with_victim: true, ..deed(DeedKind::Killed) }, LawCode::Written, pack()).is_none());
        assert!(qualify(&deed(DeedKind::Other), LawCode::Written, pack()).is_none());
        assert!(qualify(&Deed { under_order: true, ..deed(DeedKind::Struck) }, LawCode::Custom, pack()).is_none());
        assert!(qualify(&Deed { under_order: true, ..deed(DeedKind::Stole) }, LawCode::Custom, pack()).is_some());
        assert_eq!(guard_distance_m(1, 1.0), Some(500.0));
        assert_eq!(guard_distance_m(0, 1.0), None);
    }

    #[test]
    fn chain() {
        let town = SettlementLaw { guard: 30, area_km2: Some(1.0), authority: Some(Authority::TownCouncil) };
        let steps = consequences(&deed(DeedKind::Stole), &[a(3)], None, &town, LawCode::Written, false, true, pack());
        let kinds: Vec<StepKind> = steps.iter().map(|s| s.step).collect();
        assert_eq!(kinds, vec![StepKind::Offence, StepKind::Report, StepKind::GuardArrives, StepKind::Search, StepKind::Trial, StepKind::Punishment]);
        assert_eq!(steps.last().unwrap().what, "fine");
        assert_eq!(steps[4].who, vec![LawAgent::Judge("town_court".into())]);
        assert!(steps[2].after_min.unwrap() > steps[1].after_min.unwrap());
        let none = consequences(&deed(DeedKind::Stole), &[], None, &town, LawCode::Written, false, true, pack());
        assert_eq!(none.len(), 1);
        let rumour = consequences(&deed(DeedKind::Stole), &[a(3)], None, &SettlementLaw::default(), LawCode::Written, false, true, pack());
        assert_eq!(rumour.last().unwrap().step, StepKind::Rumour);
        // The actor is never a teller; a living victim is.
        let v = consequences(&deed(DeedKind::Struck), &[a(1)], Some(100.0), &SettlementLaw::default(), LawCode::Custom, true, false, pack());
        assert_eq!(v[1].who, vec![LawAgent::Person(a(2))]);
    }

    #[test]
    fn witnesses() {
        let mut p: BTreeMap<ActorId, Percepts> = BTreeMap::new();
        p.entry(a(1)).or_default().saw.insert(7);
        p.entry(a(10)).or_default().saw.insert(7);
        p.entry(a(11)).or_default().heard.insert(7, HearLevel::Voice);
        p.entry(a(12)).or_default().heard.insert(7, HearLevel::Noise);
        p.entry(a(13)).or_default();
        let w = how_witnessed(7, a(1), &p);
        assert_eq!(w, [(a(10), Witnessed::Saw), (a(11), Witnessed::Heard)].into_iter().collect());
    }

    #[test]
    fn captive_machine() {
        let rec = surrender(a(1), SideId(1), Instant::ZERO, a(2));
        assert!(bind(rec.clone()).is_err());
        let rec = accept(a(2), rec, Instant::at_minute(1)).unwrap();
        let rec = bind(disarm(rec).unwrap()).unwrap();
        assert!(!can_fight(&rec));
        let rec = guard(rec, &[a(5), a(4), a(5)]).unwrap();
        assert_eq!(rec.guarded_by, vec![a(4), a(5)]);
        let free = escape(rec.clone()).unwrap();
        assert_eq!((free.state, free.ended_by.as_ref().map(|c| c.as_str().to_string())), (CaptiveState::Free, Some("escape".to_string())));
        assert!(can_fight(&free));
        assert_eq!(release(rec, "law").unwrap().ended_by.unwrap().as_str(), "release:law");
        assert!(refuse(surrender(a(1), SideId(1), Instant::ZERO, a(2))).is_ok());
    }

    #[test]
    fn case_process() {
        let town = SettlementLaw { guard: 30, area_km2: Some(1.0), authority: Some(Authority::TownCouncil) };
        let d = deed(DeedKind::Stole);
        let steps = consequences(&d, &[a(3)], None, &town, LawCode::Written, false, true, pack());
        let code = Known::Value(LegalCode { death_penalty: false, fine_share: 0.25 });
        let mut c = LawCase::open(1, 1000, d.clone(), steps.clone());
        assert!(c.step(1000, 0, true, 400, &code, pack()).is_empty());
        let ev = c.step(1010, 0, true, 400, &code, pack());
        assert!(ev.iter().any(|e| matches!(e, CaseEvent::Reported { .. })) && ev.contains(&CaseEvent::Detained { actor: a(1) }));
        assert!(c.step(1020, 0, true, 400, &code, pack()).is_empty(), "court sits the next day; steps fire once");
        let ev = c.step(2500, 1, true, 400, &code, pack());
        assert_eq!(ev, vec![CaseEvent::Sentenced(Sentence::Fine { cut: 100 }), CaseEvent::Released]);
        assert!(c.closed && !c.held);
        // A fugitive: the guard finds nobody, the search runs, the case closes.
        let mut f = LawCase::open(2, 0, d.clone(), steps.clone());
        let ev = f.step(60, 0, false, 0, &code, pack());
        assert!(ev.contains(&CaseEvent::GuardFoundNobody) && ev.contains(&CaseEvent::FugitiveClosed));
        // An undecided law is a gap, the person stays held.
        let gap: Known<LegalCode> = Known::Gap(we_core::gap::Gap::new("contracts.law.fine_share"));
        let mut g = LawCase::open(3, 0, d, steps);
        g.step(60, 0, true, 10, &gap, pack());
        let ev = g.step(3000, 2, true, 10, &gap, pack());
        assert!(matches!(ev.as_slice(), [CaseEvent::Sentenced(Sentence::Undecided { .. })]));
        assert!(g.held && !g.closed);
    }
}
