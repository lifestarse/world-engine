//! Law bridge (w1 3.24, 8.10): raw offences -> cases -> report -> guard -> court -> sentence,
//! the captive state machine and witnesses. Qualification and punishments come from
//! `we_society::law::qualify` and the default culture pack under the site's law code; the
//! consequence chain is `we_society::law::consequences`; the custody/fine/execution mechanics are this crate's.
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::life::apply_deaths;
use crate::oracles::WorldOracles;
use crate::polity::{MusterNotice, WarTally};
use crate::state::WorldState;
use crate::error::{SimError, SimResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, OffenceKind, Party};
use we_contracts::keys::PolityId;
use we_core::id::{ActorId, PersonId, SiteId};
use we_society::culture::{CulturePack, DeedKind, LawCode};
use we_society::law::{Deed, LawAgent, Offence, SettlementLaw, StepKind as SocStep};
use we_core::time::{Instant, LocalDay, Span};
use we_core::units::Money;

/// State of a captive (w1 3.24).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptiveState {
    Asked,
    Held,
    Free,
}

/// Captive record; pure state machine below. The engine never decides whether a surrender is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Captive {
    pub actor: PersonId,
    pub captor: String,
    pub side: String,
    pub since: Instant,
    /// \[NEW\] (DECISIONS 66) When the custody ended; None as long as it has not.
    pub until: Option<Instant>,
    pub state: CaptiveState,
    pub disarmed: bool,
    pub bound: bool,
    pub guarded_by: Vec<PersonId>,
    pub ended_by: String,
}

/// A person asks to surrender.
pub fn surrender(actor: PersonId, side: &str, now: Instant) -> Captive {
    Captive { actor, captor: String::new(), side: side.to_string(), since: now, until: None, state: CaptiveState::Asked, disarmed: false, bound: false, guarded_by: Vec::new(), ended_by: String::new() }
}
/// Asked -> Held.
pub fn accept(captor: &str, mut rec: Captive, now: Instant) -> SimResult<Captive> {
    if rec.state != CaptiveState::Asked {
        return Err(SimError::NotAllowed("accept needs an asked surrender"));
    }
    rec.captor = captor.to_string();
    rec.state = CaptiveState::Held;
    rec.since = now;
    Ok(rec)
}
/// Asked -> no status.
pub fn refuse(rec: Captive) -> SimResult<()> {
    if rec.state != CaptiveState::Asked { Err(SimError::NotAllowed("refuse needs an asked surrender")) } else { Ok(()) }
}
fn held(rec: &Captive, what: &'static str) -> SimResult<()> {
    if rec.state == CaptiveState::Held { Ok(()) } else { Err(SimError::NotAllowed(what)) }
}
/// Held only.
pub fn disarm(mut rec: Captive) -> SimResult<Captive> {
    held(&rec, "disarm needs a held captive")?;
    rec.disarmed = true;
    Ok(rec)
}
/// Held only.
pub fn bind(mut rec: Captive) -> SimResult<Captive> {
    held(&rec, "bind needs a held captive")?;
    rec.bound = true;
    Ok(rec)
}
/// Held only; guards sorted and unique.
pub fn guard(mut rec: Captive, guards: &[PersonId]) -> SimResult<Captive> {
    held(&rec, "guard needs a held captive")?;
    let mut g = guards.to_vec();
    g.sort();
    g.dedup();
    rec.guarded_by = g;
    Ok(rec)
}
/// Held -> Free at `now`.
pub fn release(mut rec: Captive, by: &str, now: Instant) -> SimResult<Captive> {
    held(&rec, "release needs a held captive")?;
    rec.state = CaptiveState::Free;
    rec.until = Some(now);
    rec.ended_by = format!("release:{by}");
    Ok(rec)
}
/// Held -> Free at `now`.
pub fn escape(mut rec: Captive, now: Instant) -> SimResult<Captive> {
    held(&rec, "escape needs a held captive")?;
    rec.state = CaptiveState::Free;
    rec.until = Some(now);
    rec.ended_by = "escape".to_string();
    Ok(rec)
}
pub fn is_held(rec: &Captive) -> bool {
    rec.state == CaptiveState::Held
}
/// \[NEW\] Whether the captive was held at `t`, in a custody that lasts or in one that is over.
pub fn held_at(rec: &Captive, t: Instant) -> bool {
    rec.state != CaptiveState::Asked && rec.since <= t && rec.until.is_none_or(|end| t < end)
}
pub fn can_fight(rec: &Captive) -> bool {
    !(is_held(rec) && rec.bound)
}

/// Hearing level of a percept (order matters: Voice and above make a witness).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heard {
    None,
    Noise,
    Voice,
    Words,
}

/// What one observer perceived of events (ids are event numbers of the moment).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Percepts {
    pub saw: Vec<u64>,
    pub heard: BTreeMap<u64, Heard>,
}

/// How an event was witnessed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Witnessed {
    Saw,
    Heard,
}

/// Witnesses from perception only (w1 3.24): saw it, else heard at least a voice; pure noise does
/// not make a witness; the actor is never a witness.
pub fn how_witnessed(event: u64, actor: PersonId, percepts: &BTreeMap<PersonId, Percepts>) -> BTreeMap<PersonId, Witnessed> {
    let mut out = BTreeMap::new();
    for (id, p) in percepts {
        if *id == actor {
            continue;
        }
        if p.saw.contains(&event) {
            out.insert(*id, Witnessed::Saw);
        } else if p.heard.get(&event).is_some_and(|h| *h >= Heard::Voice) {
            out.insert(*id, Witnessed::Heard);
        }
    }
    out
}

/// An offence as produced at the moment it happened; both flags are kept (fixes w1 7.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCase {
    pub at: Instant,
    pub kind: OffenceKind,
    pub actor: PersonId,
    pub victim: Option<PersonId>,
    pub witnesses: Vec<PersonId>,
    pub victim_alive: bool,
    pub actor_left: bool,
    pub self_defence: bool,
    pub at_war_with_victim: bool,
}

/// Steps of a case.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LawStepKind {
    Report,
    Rumor,
    Guard,
    Search,
    Court,
    Punishment,
}

/// One scheduled step: due at `case.at + after`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LawStep {
    pub kind: LawStepKind,
    pub after: Option<Span>,
}

/// Sentences \[NEW\] (w1 7.8, 8.10): the law has an ending and teeth.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sentence {
    Fine,
    Prison,
    Death,
}

/// A case being processed (w1 2 `LawCase`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LawCase {
    pub n: u32,
    pub raw: RawCase,
    pub site: SiteId,
    pub steps: Vec<LawStep>,
    pub done: Vec<LawStepKind>,
    pub held: bool,
    pub held_day: Option<LocalDay>,
    pub sentence: Option<Sentence>,
    pub fine: Option<Money>,
    pub release_day: Option<LocalDay>,
    pub death: bool,
    pub closed: bool,
}

/// A drafted person (w1 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drafted {
    pub day: LocalDay,
    pub enemy: PolityId,
}

/// Society-side stores bridged by we-sim (w1 2 `SocietyStore` + `WorldData` law and war parts).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SocietyStore {
    pub captives: BTreeMap<PersonId, Captive>,
    pub raw: Vec<RawCase>,
    /// Cursor into `raw` (w1 `seen_law`).
    pub seen_raw: usize,
    pub cases: Vec<LawCase>,
    pub drafted: BTreeMap<PersonId, Drafted>,
    pub musters: Vec<MusterNotice>,
    pub war: BTreeMap<String, WarTally>,
}

impl SocietyStore {
    /// \[NEW\] The local day the sentences of `pid` end: the last release day of the open cases that hold him. None
    /// while one of them has none yet.
    pub(crate) fn release_day(&self, pid: PersonId) -> Option<LocalDay> {
        let holding = self.cases.iter().filter(|c| c.raw.actor == pid && c.held && !c.closed);
        holding.map(|c| c.release_day).collect::<Option<Vec<LocalDay>>>()?.into_iter().max()
    }
}

/// The deed kind of we-society's law table for an offence effect; a lie has no row (a matter of
/// ties, not of law).
pub fn deed_kind(k: OffenceKind) -> Option<DeedKind> {
    Some(match k {
        OffenceKind::Stole => DeedKind::Stole,
        OffenceKind::Arson => DeedKind::Arson,
        OffenceKind::Struck => DeedKind::Struck,
        OffenceKind::Insulted => DeedKind::Insulted,
        OffenceKind::Damaged => DeedKind::Damaged,
        OffenceKind::Tortured => DeedKind::Tortured,
        OffenceKind::Confined => DeedKind::Confined,
        OffenceKind::Killed => DeedKind::Killed,
        OffenceKind::Trespassed => DeedKind::Trespass,
        OffenceKind::Wounded => DeedKind::Wounded,
        OffenceKind::Abducted => DeedKind::Abducted,
        OffenceKind::Robbed => DeedKind::Robbed,
        OffenceKind::Disobeyed => DeedKind::Disobeyed,
        OffenceKind::Lied => return None,
    })
}

/// The we-society deed of a raw case.
pub fn deed_of(raw: &RawCase) -> Option<Deed> {
    Some(Deed { kind: deed_kind(raw.kind)?, actor: ActorId::Person(raw.actor), victim: raw.victim.map(ActorId::Person), at_war_with_victim: raw.at_war_with_victim, self_defence: raw.self_defence, under_order: false })
}

/// The qualified offence of a raw case under a law code (w1 3.24 `qualify` through
/// `we_society::law::qualify` and the default culture pack): None = no offence (self-defence,
/// enemy at war, a deed outside the table).
pub fn offence_of(raw: &RawCase, code: LawCode) -> Option<Offence> {
    we_society::law::qualify(&deed_of(raw)?, code, CulturePack::default_pack())
}

/// Is the deed an offence at all under the customary code (the code only changes punishments).
pub fn qualify(raw: &RawCase) -> bool {
    offence_of(raw, LawCode::default()).is_some()
}

/// Law code of a site; unknown -> the default (customary) code \[NEW\].
pub fn code_of(st: &WorldState, site: SiteId) -> LawCode {
    st.sites.get(site).and_then(|s| s.law_code).unwrap_or_default()
}

/// Sentence class of a we-society punishment key \[NEW\]: execution or blood feud -> death; prison,
/// penal labour or exile -> prison (custody); wergild, fines and beatings -> fine.
pub fn sentence_of_key(key: &str) -> Sentence {
    if key.contains("execution") || key.contains("blood_feud") {
        Sentence::Death
    } else if key.contains("prison") || key.contains("penal_labour") || key.contains("exile") {
        Sentence::Prison
    } else {
        Sentence::Fine
    }
}

/// Sentence of a case: the culture pack's punishment for the offence's severity under the code.
pub fn sentence_for(raw: &RawCase, code: LawCode) -> Sentence {
    let Some(off) = offence_of(raw, code) else { return Sentence::Fine };
    let key = CulturePack::default_pack().punish.get(&code).map(|p| p[usize::from(off.severity.clamp(1, 3) - 1)].clone()).unwrap_or_default();
    sentence_of_key(&key)
}

/// What the law knows about a settlement (w1 3.24 `settlement_ctx`): the guards of the settlement
/// (`polity_now.guard`, 0 while no facts are known), the settled area of the site's living local people
/// (`we_environ::consts::settlement_area_km2`, the s09 6 rule) and no authority record (the pack's
/// default judge).
pub fn settlement_law(st: &WorldState, site: SiteId) -> SettlementLaw {
    let guard = st.sites.get(site).and_then(|s| s.polity_now.as_ref()).map(|p| u64::from(p.guard)).unwrap_or(0);
    let people = st.residents(site).len();
    let area_km2 = (people > 0).then(|| we_environ::consts::settlement_area_km2(people as f64));
    SettlementLaw { guard, area_km2, authority: None }
}

/// The society chain (s04b D.3, `we_society::law::consequences`) of a raw case told by `witnesses`.
fn society_steps(raw: &RawCase, witnesses: &[PersonId], ctx: &SettlementLaw, code: LawCode, victim_alive: bool, actor_left: bool) -> Vec<we_society::law::LawStep> {
    let Some(d) = deed_of(raw) else { return Vec::new() };
    let w: Vec<ActorId> = witnesses.iter().copied().map(ActorId::Person).collect();
    we_society::law::consequences(&d, &w, None, ctx, code, victim_alive, actor_left, CulturePack::default_pack())
}

/// Tellers of a case (w1 3.24 take_new): the union of `who` of the report and rumour steps of the
/// chain computed when the offence was recorded (`consequences(event, witnesses, None, {}, laws,
/// victim_alive, actor_left)`): the witnesses, and the victim while alive.
pub fn tellers(raw: &RawCase, code: LawCode) -> Vec<PersonId> {
    let mut out = std::collections::BTreeSet::new();
    for s in society_steps(raw, &raw.witnesses, &SettlementLaw::default(), code, raw.victim_alive, raw.actor_left) {
        if matches!(s.step, SocStep::Report | SocStep::Rumour) {
            for a in s.who {
                if let LawAgent::Person(ActorId::Person(p)) = a {
                    out.insert(p);
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Consequence chain of a case being taken (w1 3.24 take_new): `we_society::law::consequences`
/// recomputed with the tellers and the settlement, `victim_alive = false, actor_left = true`
/// [PY-BUG 7.7]. Delays come from the guard distance (Clark & Evans 1954, walking 1.4 m/s): the
/// report reaches the guard after the walk, the guard comes after twice that, and the search
/// starts with it; without a guard or an area only a rumour spreads (no report, no detention). The
/// offence row itself is not a step of the case.
pub fn consequences(raw: &RawCase, tellers: &[PersonId], ctx: &SettlementLaw, code: LawCode) -> Vec<LawStep> {
    society_steps(raw, tellers, ctx, code, false, true)
        .into_iter()
        .filter_map(|s| {
            let kind = match s.step {
                SocStep::Offence => return None,
                SocStep::Rumour => LawStepKind::Rumor,
                SocStep::Report => LawStepKind::Report,
                SocStep::GuardArrives => LawStepKind::Guard,
                SocStep::Search => LawStepKind::Search,
                SocStep::Trial => LawStepKind::Court,
                SocStep::Punishment => LawStepKind::Punishment,
            };
            // after_min has 0.1 min resolution: whole seconds are exact.
            let after = s.after_min.map(|m| Span::seconds(we_core::math::round_to(m * 60.0, 0) as i64));
            Some(LawStep { kind, after })
        })
        .collect()
}

/// Records an offence (w1 3.24 `law_case`). Returns the raw index, or None when it is no offence.
pub fn record_offence(st: &mut WorldState, mut raw: RawCase) -> Option<usize> {
    if !qualify(&raw) {
        return None;
    }
    raw.witnesses.retain(|w| *w != raw.actor);
    raw.witnesses.sort();
    raw.witnesses.dedup();
    st.society.raw.push(raw);
    Some(st.society.raw.len() - 1)
}

/// Turns new raw cases into cases (w1 3.24 `take_new`).
pub fn take_new(st: &mut WorldState) -> Vec<SimEvent> {
    let mut out = Vec::new();
    while st.society.seen_raw < st.society.raw.len() {
        let raw = st.society.raw[st.society.seen_raw].clone();
        st.society.seen_raw += 1;
        let Some(site) = st.people.get(raw.actor).map(|p| p.core.site) else { continue };
        let code = code_of(st, site);
        let told = tellers(&raw, code);
        let steps = consequences(&raw, &told, &settlement_law(st, site), code);
        let n = st.society.cases.len() as u32 + 1;
        out.push(SimEvent::Offence { case: n, actor: raw.actor });
        st.society.cases.push(LawCase { n, raw, site, steps, done: Vec::new(), held: false, held_day: None, sentence: None, fine: None, release_day: None, death: false, closed: false });
    }
    out
}

/// Custody: is this person held right now (the judge's custody law reads it, w1 7.8).
pub fn in_custody(st: &WorldState, pid: PersonId) -> bool {
    held_since(st, pid).is_some()
}

/// The instant of the arrest of a person who is held right now; None for who is free.
pub fn held_since(st: &WorldState, pid: PersonId) -> Option<Instant> {
    st.society.captives.get(&pid).filter(|c| is_held(c)).map(|c| c.since)
}

/// Local days of a term given in standard days (we-society `local_days`): a term is a share of a human life.
fn custody_days(std_days: i64, day_min: u32) -> i64 {
    we_society::law::local_days(u32::try_from(std_days).unwrap_or(u32::MAX), day_min)
}

/// Advances the open cases of one site (w1 3.24 `step`) at `at`, an instant of local day `day`: at the start of
/// the day (daily pipeline) and at the end of every scene of the site.
pub fn step(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let code = code_of(st, site);
    let day_min = st.sites.get(site).map_or(or.bare.day_min, |s| s.day_min);
    for i in 0..st.society.cases.len() {
        let mut case = st.society.cases[i].clone();
        if case.closed || case.site != site {
            continue;
        }
        let actor = case.raw.actor;
        let here = st.people.get(actor).is_some_and(|p| p.core.alive && p.core.site == site);
        for s in case.steps.clone() {
            let Some(after) = s.after else { continue };
            if case.done.contains(&s.kind) || case.raw.at.saturating_add(after) > at {
                continue;
            }
            case.done.push(s.kind);
            out.push(SimEvent::Law { case: case.n, step: format!("{:?}", s.kind).to_lowercase() });
            match s.kind {
                LawStepKind::Report => {
                    for w in &tellers(&case.raw, code) {
                        if let Ok(fact) = we_contracts::keys::FactId::new(format!("law.case{}.reported", case.n)) {
                            let l = we_perception::knowledge::Learn { conf: 1.0, imp: 0.5, ..we_perception::knowledge::Learn::new(fact, we_perception::knowledge::Value::text(case.raw.kind.key()), at) };
                            if st.knowledge.learn(we_core::id::ActorId::Person(*w), l).is_err() {
                                out.extend(st.gap("sim.law.report_not_learned", case.n));
                            }
                        }
                    }
                }
                LawStepKind::Guard if here && !case.held => {
                    // Who is in custody for another case already stays held since that arrest.
                    if !in_custody(st, actor) {
                        if let Ok(c) = accept("guard", surrender(actor, "", at), at) {
                            st.society.captives.insert(actor, c);
                        }
                    }
                    if in_custody(st, actor) {
                        case.held = true;
                        case.held_day = Some(day);
                    }
                }
                _ => {}
            }
        }
        // Court on the local day after detention.
        if case.held && case.sentence.is_none() && case.held_day.is_some_and(|d| day > d) {
            case.done.push(LawStepKind::Court);
            case.done.push(LawStepKind::Punishment);
            let sentence = sentence_for(&case.raw, code);
            case.sentence = Some(sentence);
            out.push(SimEvent::Law { case: case.n, step: format!("sentence:{sentence:?}").to_lowercase() });
            match sentence {
                Sentence::Fine => match or.cfg.fine_permille {
                    Some(share) => {
                        let cash = st.people.get(actor).map(|p| p.econ.wallet.cash.0).unwrap_or(0).max(0);
                        let cut = cash * i64::from(share.min(1000)) / 1000;
                        if cut > 0 {
                            let to = st.sites.get(site).and_then(|s| s.polity).map(Party::Polity).unwrap_or(Party::World);
                            match apply_effects(st, or, &[Effect::Money { from: Party::Person(actor), to, amount: Money(cut) }], None, at) {
                                Ok(ev) => out.extend(ev),
                                Err(e) => out.extend(st.gap("sim.law.fine_failed", e)),
                            }
                        }
                        case.fine = Some(Money(cut));
                        free(st, i, at);
                        case.closed = true;
                    }
                    None => out.extend(st.gap("sim.law.fine_share_undecided", "world.law.fine_share")),
                },
                Sentence::Death => match or.cfg.death_penalty {
                    Some(true) => {
                        case.death = true;
                        case.closed = true;
                        out.extend(apply_deaths(st, &[(actor, "execution".to_string())], at));
                        st.society.captives.remove(&actor);
                    }
                    _ => {
                        out.extend(st.gap("sim.law.death_undecided", "world.law.death"));
                        case.release_day = Some(LocalDay(day.0 + custody_days(or.cfg.prison_days.max(1) * 10, day_min)));
                    }
                },
                Sentence::Prison => case.release_day = Some(LocalDay(day.0 + custody_days(or.cfg.prison_days.max(1), day_min))),
            }
        }
        // Custody has a duration [NEW].
        if case.held && !case.closed && case.release_day.is_some_and(|d| day >= d) {
            case.closed = true;
            if free(st, i, at) {
                out.push(SimEvent::Law { case: case.n, step: "released".to_string() });
            }
        }
        // Fugitive: searched for and gone -> closed.
        if !case.held && !case.closed && case.done.contains(&LawStepKind::Search) && !here {
            case.closed = true;
        }
        // Nobody knows: a case without steps closes at once.
        if case.steps.is_empty() {
            case.closed = true;
        }
        st.society.cases[i] = case;
    }
    out
}

/// Ends the custody of the prisoner of case `i` at `at`, unless another open case still holds him: the case
/// that ends last frees him. Returns whether he went free. The end stays on his record (`Captive.until`), so a
/// day judged later knows which hours he was held (`held_at`).
fn free(st: &mut WorldState, i: usize, at: Instant) -> bool {
    let actor = st.society.cases[i].raw.actor;
    if st.society.cases.iter().enumerate().any(|(j, c)| j != i && c.raw.actor == actor && c.held && !c.closed) {
        return false;
    }
    let Some(Ok(freed)) = st.society.captives.get(&actor).cloned().map(|c| release(c, "law", at)) else { return false };
    pass_custody(st, actor, at);
    st.society.captives.insert(actor, freed);
    true
}

/// \[NEW\] (DECISIONS 66) The custody of a prisoner up to `at` goes by off screen; nothing for who is free. The NPC loop
/// leaves out who is in custody, so his personal clock stands at the arrest: he was fed and slept in prison, and
/// the clock and the needs go to `at` with him (`daily::pass_off_screen`). The clock of a person driven by a
/// controller on an Active site is his controller's. From when on he decides for himself (`PlanExt::acts_from`)
/// stays: he did so up to the arrest, and which hours he was held is on his record.
pub fn pass_custody(st: &mut WorldState, actor: PersonId, at: Instant) {
    let Some(p) = st.people.get(actor).filter(|_| in_custody(st, actor)) else { return };
    let active = st.sites.get(p.core.site).is_some_and(|s| s.lod >= we_core::sched::Lod::Active);
    if active && matches!(p.control, crate::state::ControlKind::External(_)) {
        return;
    }
    let acts_from = p.ext.acts_from;
    crate::daily::pass_off_screen(st, actor, at);
    if let Some(p) = st.people.get_mut(actor) {
        p.ext.acts_from = acts_from;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captive_machine() {
        // w1 3.24 test: surrender -> accept -> disarm -> bind -> guard(["c","b"]) -> escape.
        let t = Instant::at_minute(5);
        let c = surrender(PersonId(1), "s", t);
        assert!(bind(c.clone()).is_err());
        let c = accept("x", c, t).unwrap();
        let c = bind(disarm(c).unwrap()).unwrap();
        assert!(!can_fight(&c));
        let c = guard(c, &[PersonId(9), PersonId(3), PersonId(9)]).unwrap();
        assert_eq!(c.guarded_by, vec![PersonId(3), PersonId(9)]);
        let (before, end) = (Instant::at_minute(4), Instant::at_minute(9));
        assert_eq!([before, t, end].map(|x| held_at(&c, x)), [false, true, true]);
        let c = escape(c, end).unwrap();
        assert_eq!((c.state, c.ended_by.as_str()), (CaptiveState::Free, "escape"));
        assert!(can_fight(&c));
        assert_eq!([before, t, end].map(|x| held_at(&c, x)), [false, true, false], "the record keeps the hours he was held");
        assert!(!held_at(&surrender(PersonId(1), "s", t), t), "who only asks is not held");
    }

    #[test]
    fn witnesses_from_percepts() {
        // w1 3.24 test: x actor, a saw, b heard voice, c heard noise, d nothing -> {a: Saw, b: Heard}.
        let mut m = BTreeMap::new();
        m.insert(PersonId(0), Percepts { saw: vec![7], heard: BTreeMap::new() });
        m.insert(PersonId(1), Percepts { saw: vec![7], heard: BTreeMap::new() });
        m.insert(PersonId(2), Percepts { saw: vec![], heard: [(7, Heard::Voice)].into() });
        m.insert(PersonId(3), Percepts { saw: vec![], heard: [(7, Heard::Noise)].into() });
        m.insert(PersonId(4), Percepts::default());
        let w = how_witnessed(7, PersonId(0), &m);
        assert_eq!(w, [(PersonId(1), Witnessed::Saw), (PersonId(2), Witnessed::Heard)].into());
    }

    #[test]
    fn self_defence_is_no_offence() {
        let raw = RawCase { at: Instant::ZERO, kind: OffenceKind::Struck, actor: PersonId(1), victim: Some(PersonId(2)), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: true, at_war_with_victim: false };
        assert!(!qualify(&raw));
        assert!(qualify(&RawCase { self_defence: false, ..raw.clone() }));
        // No witness and a dead victim: nobody tells, so the chain has no step even with a guard.
        let silent = RawCase { self_defence: false, victim_alive: false, ..raw };
        assert!(tellers(&silent, LawCode::default()).is_empty());
        let ctx = SettlementLaw { guard: 2, area_km2: Some(1.0), authority: None };
        assert!(consequences(&silent, &tellers(&silent, LawCode::default()), &ctx, LawCode::default()).is_empty());
    }

    #[test]
    fn sentences_follow_the_culture_pack_by_code_and_severity() {
        let raw = |kind| RawCase { at: Instant::ZERO, kind, actor: PersonId(1), victim: Some(PersonId(2)), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
        assert!(!qualify(&raw(OffenceKind::Lied)));
        assert!(!qualify(&RawCase { at_war_with_victim: true, ..raw(OffenceKind::Killed) }));
        assert_eq!(sentence_for(&raw(OffenceKind::Killed), LawCode::Codified), Sentence::Death);
        assert_eq!(sentence_for(&raw(OffenceKind::Tortured), LawCode::Codified), Sentence::Prison);
        assert_eq!(sentence_for(&raw(OffenceKind::Stole), LawCode::Codified), Sentence::Fine);
        assert_eq!(sentence_for(&raw(OffenceKind::Tortured), LawCode::Written), Sentence::Fine);
        assert_eq!(sentence_for(&raw(OffenceKind::Killed), LawCode::Custom), Sentence::Death);
        assert_eq!(offence_of(&raw(OffenceKind::Trespassed), LawCode::Custom).map(|o| o.offence), Some("trespass".to_string()));
    }

    /// DECISIONS 66: a guard who comes for a second deed of a prisoner does not make the custody begin anew.
    #[test]
    fn a_second_case_leaves_the_arrest_where_it_was() {
        use crate::tests::{oracles, site_a, world};
        let or = oracles(true);
        let (mut st, ids) = world(51, &or);
        let me = ids[2];
        let (first, second) = (st.now, st.now.saturating_add(Span::minutes(1)));
        let day = st.clock_of(me).local(first).day;
        for (n, at) in [(1, first), (2, second)] {
            let raw = RawCase { at, kind: OffenceKind::Stole, actor: me, victim: Some(ids[0]), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
            let steps = vec![LawStep { kind: LawStepKind::Guard, after: Some(Span::ZERO) }];
            st.society.cases.push(LawCase { n, raw, site: site_a(), steps, done: Vec::new(), held: false, held_day: None, sentence: None, fine: None, release_day: None, death: false, closed: false });
            step(&mut st, &or, site_a(), day, at);
            assert_eq!(held_since(&st, me), Some(first), "case {n}");
            assert!(st.society.cases.iter().all(|c| c.held), "case {n}");
        }
    }

    /// DECISIONS 66: two cases hold one prisoner. The one that ends first closes without freeing him; he goes free
    /// once, on the last release day.
    #[test]
    fn a_prisoner_of_two_cases_is_freed_by_the_last_to_end() {
        use crate::tests::{oracles, site_a, world};
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        or.cfg.prison_days = 3;
        let (fine, prison) = (OffenceKind::Stole, OffenceKind::Tortured);
        // (deed, days from the arrest to the day the guard came for it), and the day he goes free.
        for (deeds, freed) in [([(fine, 0), (prison, 0)], 4), ([(prison, 0), (fine, 0)], 4), ([(prison, 0), (prison, 1)], 5), ([(prison, 1), (prison, 0)], 5)] {
            let (mut st, ids) = world(51, &or);
            let me = ids[2];
            st.sites.get_mut(site_a()).expect("site").law_code = Some(LawCode::Codified);
            let (now, clock) = (st.now, st.clock_of(me));
            let today = clock.local(now).day.0;
            for (n, (kind, later)) in (1..).zip(deeds) {
                let raw = RawCase { at: now, kind, actor: me, victim: Some(ids[0]), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
                let steps = vec![LawStep { kind: LawStepKind::Rumor, after: None }];
                st.society.cases.push(LawCase { n, raw, site: site_a(), steps, done: Vec::new(), held: true, held_day: Some(LocalDay(today + later)), sentence: None, fine: None, release_day: None, death: false, closed: false });
            }
            st.society.captives.insert(me, accept("guard", surrender(me, "", now), now).expect("held"));
            let mut released = Vec::new();
            for d in 1..=6 {
                let day = LocalDay(today + d);
                let ev = step(&mut st, &or, site_a(), day, clock.day_start(day));
                released.extend(ev.iter().filter(|e| matches!(e, SimEvent::Law { step, .. } if step == "released")).map(|_| d));
                assert_eq!(held_since(&st, me), (d < freed).then_some(now), "{deeds:?}: day {d}");
            }
            assert_eq!(released, [freed], "{deeds:?}");
            assert!(st.society.cases.iter().all(|c| c.closed), "{deeds:?}");
        }
    }

    /// A term is given in standard days: a planet with half the day keeps a prisoner twice as many of its days.
    #[test]
    fn a_term_of_custody_is_counted_in_the_days_of_the_place() {
        assert_eq!([720, 1440, 2880].map(|day_min| custody_days(30, day_min)), [60, 30, 15]);
        assert_eq!(custody_days(1, 2880), 1, "a begun day counts");
    }

    /// hazards-places#13, #14: who comes out of prison on an Active site was fed and slept there. He goes on
    /// from the release, after a fine as after a prison sentence, and does not act out the days in custody.
    #[test]
    fn a_released_prisoner_does_not_live_the_custody_again() {
        use crate::action::NoExecutor;
        use crate::state::ControlKind;
        use crate::tests::{oracles, site_a, world};
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        or.cfg.prison_days = 3;
        let driver = ControlKind::External(we_contracts::keys::ControllerId(1));
        // The court sits at the first midnight after the arrest; a prison sentence ends three days later.
        for (kind, midnights, control) in [(OffenceKind::Stole, 1, ControlKind::Npc), (OffenceKind::Tortured, 4, ControlKind::Npc), (OffenceKind::Tortured, 4, driver)] {
            let (mut st, ids) = world(51, &or);
            let me = ids[2];
            for (_, p) in st.people.iter_mut() {
                p.core.dies = Instant::MAX;
            }
            st.set_control(me, control).expect("control");
            st.sites.get_mut(site_a()).expect("site").law_code = Some(LawCode::Codified);
            let (now, clock) = (st.now, st.clock_of(me));
            let raw = RawCase { at: now, kind, actor: me, victim: Some(ids[0]), witnesses: vec![], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
            let steps = vec![LawStep { kind: LawStepKind::Rumor, after: None }];
            st.society.cases.push(LawCase { n: 1, raw, site: site_a(), steps, done: Vec::new(), held: true, held_day: Some(clock.local(now).day), sentence: None, fine: None, release_day: None, death: false, closed: false });
            st.society.captives.insert(me, accept("guard", surrender(me, "", now), now).expect("held"));
            let needs = |st: &WorldState| {
                let p = st.people.get(me).expect("me");
                [p.ext.last_meal, p.ext.last_drink, p.ext.woke, p.ext.last_wash, p.ext.last_talk].map(|m| p.plan.busy_until - m)
            };
            let hungry = needs(&st);
            let free_at = clock.day_start(LocalDay(clock.local(now).day.0 + midnights));
            let run = |st: &mut WorldState, until: Instant| crate::daily::advance(st, &or, &mut NoExecutor, until).expect("advance");
            let acts = |ev: &[SimEvent]| -> Vec<Instant> {
                ev.iter().filter_map(|e| match e {
                    SimEvent::Action { actor, start, .. } if *actor == ActorId::Person(me) => Some(*start),
                    _ => None,
                }).collect()
            };
            let ev = run(&mut st, free_at);
            assert!(!in_custody(&st, me) && st.society.cases[0].closed, "{kind:?}: released");
            assert_eq!(acts(&ev), Vec::<Instant>::new(), "{kind:?}: nobody acts in custody");
            let clock_at = st.people.get(me).expect("me").plan.busy_until;
            if control != ControlKind::Npc {
                assert_eq!(clock_at, now.minute().0, "the controller owns the clock");
                continue;
            }
            assert_eq!(clock_at, free_at.minute().0, "{kind:?}");
            assert_eq!(needs(&st), hungry, "{kind:?}: he was fed and slept in prison");
            let starts = acts(&run(&mut st, free_at.saturating_add(Span::std_days(1))));
            assert!(!starts.is_empty(), "{kind:?}: he lives on");
            assert!(starts.iter().all(|t| *t >= free_at), "{kind:?}: {starts:?} before {free_at:?}");
        }
    }
}
