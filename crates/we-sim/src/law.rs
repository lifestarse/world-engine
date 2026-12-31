//! Law bridge (w1 3.24, 8.10): raw offences -> cases -> report -> guard -> court -> sentence,
//! the captive state machine and witnesses. Qualification and punishments come from
//! `we_society::law::qualify` and the default culture pack under the site's law code; the
//! consequence chain is `we_society::law::consequences`; the custody/fine/execution mechanics are this crate's.
//! A case follows its deed: it keeps the site, the wounds and the things of the deed, turns into a killing when
//! the victim dies of such a wound, is told by who perceived it, and gives back what was taken.
use crate::effects::apply_effects;
use crate::error::{SimError, SimResult};
use crate::events::SimEvent;
use crate::life::apply_deaths;
use crate::oracles::WorldOracles;
use crate::polity::MusterNotice;
use crate::state::{Person, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::control::CustodyView;
use we_contracts::effect::{Effect, FoodAt, ObligationOp, OffenceKind, Party, Taken};
use we_contracts::items::ItemAt;
use we_contracts::keys::{FactId, GoodId, ObligationId, PolityId, SpecKey, SpeciesId};
use we_contracts::scales::{
    ItemState, MemorySource, PersonSlot, PlaceSlot, SentenceKind, TieScale,
};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId, WorldSeed, WoundId};
use we_core::time::{Instant, LocalDay, Span};
use we_core::units::Money;
use we_mind::person::ties::TieAxis;
use we_mind::EffectSource;
use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};
use we_society::culture::{CulturePack, DeedKind, LawCode};
use we_society::law::{
    Deed, LawAgent, Offence, PunishmentKind, SettlementLaw, StepKind as SocStep,
};

/// \[NEW\] \[unverified\] An offender who was not caught is wanted this long, standard days: a year and a day, the term of
/// the old appeals.
pub const LIMITATION_DAYS: i64 = 366;
/// \[NEW\] \[unverified\] Within this time a wound still belongs to the last offence of its maker against the same person (a
/// long act tags its offence at the start and wounds at the end), minutes.
const ACT_WOUND_MIN: i64 = 60;
/// \[NEW\] \[unverified\] Importance of law news in a mind, and how sure of it is who only hears it.
const LAW_IMP: f64 = 0.5;
const LAW_NEWS_CONF: f64 = 0.8;

/// \[NEW\] The key of the place where the guard of a settlement keeps its prisoners (`we_world::places::site_graph`).
pub const GUARD_KEY: &str = "guard";

/// \[NEW\] The guard house of a settlement.
pub fn guard_place(seed: WorldSeed, site: SiteId) -> PlaceId {
    crate::hazards::place_id(seed, site, GUARD_KEY)
}

/// State of a captive (w1 3.24).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptiveState {
    Asked,
    Held,
    Free,
}

/// \[NEW\] Who holds a captive, or whom he surrendered to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Captor {
    /// The guard of the settlement, for a law case.
    Law,
    /// Whoever took him.
    Actor(ActorId),
}

/// Captive record, the only one there is: a scene works on a copy of it (we-links `society::join`). Pure state
/// machine below. The engine never decides whether a surrender is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Captive {
    pub actor: PersonId,
    pub captor: Captor,
    pub since: Instant,
    /// \[NEW\] (DECISIONS 66) When the custody ended; None as long as it has not.
    pub until: Option<Instant>,
    pub state: CaptiveState,
    pub disarmed: bool,
    pub bound: bool,
    pub guarded_by: Vec<PersonId>,
    pub ended_by: String,
}

/// A person asks to surrender to `to`.
pub fn surrender(actor: PersonId, to: Captor, now: Instant) -> Captive {
    Captive {
        actor,
        captor: to,
        since: now,
        until: None,
        state: CaptiveState::Asked,
        disarmed: false,
        bound: false,
        guarded_by: Vec::new(),
        ended_by: String::new(),
    }
}
/// Asked -> Held.
pub fn accept(captor: Captor, mut rec: Captive, now: Instant) -> SimResult<Captive> {
    if rec.state != CaptiveState::Asked {
        return Err(SimError::NotAllowed("accept needs an asked surrender"));
    }
    rec.captor = captor;
    rec.state = CaptiveState::Held;
    rec.since = now;
    Ok(rec)
}
/// \[NEW\] The record of a person the guard holds since `now`.
pub fn law_custody(actor: PersonId, now: Instant) -> Captive {
    Captive {
        state: CaptiveState::Held,
        ..surrender(actor, Captor::Law, now)
    }
}
/// Asked -> no status.
pub fn refuse(rec: Captive) -> SimResult<()> {
    if rec.state != CaptiveState::Asked {
        Err(SimError::NotAllowed("refuse needs an asked surrender"))
    } else {
        Ok(())
    }
}
fn held(rec: &Captive, what: &'static str) -> SimResult<()> {
    if rec.state == CaptiveState::Held {
        Ok(())
    } else {
        Err(SimError::NotAllowed(what))
    }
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
pub fn how_witnessed(
    event: u64,
    actor: PersonId,
    percepts: &BTreeMap<PersonId, Percepts>,
) -> BTreeMap<PersonId, Witnessed> {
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

/// \[NEW\] The word for an armed attack that never landed. The scale of offences has no row of it yet.
pub const ATTACKED: &str = "attacked";

/// An offence as produced at the moment it happened; both flags are kept (fixes w1 7.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCase {
    pub at: Instant,
    pub kind: OffenceKind,
    pub actor: PersonId,
    pub victim: Option<PersonId>,
    /// \[NEW\] The settlement of the deed.
    pub site: SiteId,
    pub witnesses: Vec<PersonId>,
    pub victim_alive: bool,
    /// \[NEW\] The victim perceived who did it.
    pub victim_perceived: bool,
    pub actor_left: bool,
    pub self_defence: bool,
    pub at_war_with_victim: bool,
    /// \[NEW\] What was taken.
    pub taken: Vec<Taken>,
    /// \[NEW\] The wounds of the victim's body the actor made by this deed.
    pub wounds: Vec<WoundId>,
    /// \[NEW\] The armed blow did not land: he attacked and struck nobody. It is judged as the lightest deed of its kind
    /// and told by its own word (`word`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missed: bool,
}

impl RawCase {
    /// \[NEW\] What was done, as it is told and remembered.
    pub fn word(&self) -> &'static str {
        if self.missed {
            ATTACKED
        } else {
            self.kind.key()
        }
    }

    /// \[NEW\] A deed nobody but its victim saw, who lives and knows who did it; nothing taken, no wound told of.
    pub fn new(
        at: Instant,
        kind: OffenceKind,
        actor: PersonId,
        victim: Option<PersonId>,
        site: SiteId,
    ) -> RawCase {
        RawCase {
            at,
            kind,
            actor,
            victim,
            site,
            witnesses: Vec::new(),
            victim_alive: victim.is_some(),
            victim_perceived: victim.is_some(),
            actor_left: false,
            self_defence: false,
            at_war_with_victim: false,
            taken: Vec::new(),
            wounds: Vec::new(),
            missed: false,
        }
    }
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

impl Sentence {
    /// \[NEW\] The sentence as the condemned is told it.
    pub fn view(self) -> SentenceKind {
        match self {
            Sentence::Fine => SentenceKind::Fine,
            Sentence::Prison => SentenceKind::Prison,
            Sentence::Death => SentenceKind::Death,
        }
    }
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
    /// \[NEW\] The deed became a killing, and the tellers have not told that yet.
    pub untold: bool,
    /// \[NEW\] Kin of the killed whose tie to the killer has already changed.
    pub grudged: Vec<PersonId>,
}

impl LawCase {
    /// \[NEW\] A case that begins, at the site of its deed.
    pub fn new(n: u32, raw: RawCase, steps: Vec<LawStep>) -> LawCase {
        LawCase {
            n,
            site: raw.site,
            raw,
            steps,
            done: Vec::new(),
            held: false,
            held_day: None,
            sentence: None,
            fine: None,
            release_day: None,
            death: false,
            closed: false,
            untold: false,
            grudged: Vec::new(),
        }
    }
}

/// A drafted person (w1 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drafted {
    pub day: LocalDay,
    pub enemy: PolityId,
    /// \[NEW\] The country he serves; when the settlement gets another one he is released.
    pub country: PolityId,
    /// \[NEW\] The settlement that mustered him: its refresh moves and discharges him, wherever he is.
    pub site: SiteId,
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
    /// \[NEW\] The battles and fines of the running world by calendar year: what the countries hear of it.
    pub outside: BTreeMap<i64, crate::polity::OutsideYear>,
}

impl SocietyStore {
    /// \[NEW\] The local day the sentences of `pid` end: the last release day of the open cases that hold him. None
    /// while one of them has none yet.
    pub(crate) fn release_day(&self, pid: PersonId) -> Option<LocalDay> {
        let holding = self
            .cases
            .iter()
            .filter(|c| c.raw.actor == pid && c.held && !c.closed);
        holding
            .map(|c| c.release_day)
            .collect::<Option<Vec<LocalDay>>>()?
            .into_iter()
            .max()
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
    Some(Deed {
        kind: deed_kind(raw.kind)?,
        actor: ActorId::Person(raw.actor),
        victim: raw.victim.map(ActorId::Person),
        at_war_with_victim: raw.at_war_with_victim,
        self_defence: raw.self_defence,
        under_order: false,
    })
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
    st.sites
        .get(site)
        .and_then(|s| s.law_code)
        .unwrap_or_default()
}

/// \[NEW\] What the law does to the offender of a raw case: the kind of the punishment of the culture pack. None: no
/// offence, or a key the table of we-society does not know.
pub fn punishment_for(raw: &RawCase, code: LawCode) -> Option<PunishmentKind> {
    we_society::law::punishment_of(&offence_of(raw, code)?, CulturePack::default_pack())?.1
}

/// Sentence class of a case under its code. A feud is the kin's affair: the court awards the wergild. None: no
/// offence, or a punishment key we-society does not know.
pub fn sentence_for(raw: &RawCase, code: LawCode) -> Option<Sentence> {
    Some(match punishment_for(raw, code)? {
        k if k.is_fine() => Sentence::Fine,
        PunishmentKind::Custody => Sentence::Prison,
        _ => Sentence::Death,
    })
}

/// What the law knows about a settlement (w1 3.24 `settlement_ctx`): the guards of the settlement
/// (`polity_now.guard`, 0 while no facts are known), the settled area of all its people, whom the guards watch over,
/// not only of those the world knows by name (`we_environ::consts::settlement_area_km2`, the s09 6 rule), and no
/// authority record (the pack's default judge).
pub fn settlement_law(st: &WorldState, site: SiteId) -> SettlementLaw {
    let guard = st
        .sites
        .get(site)
        .and_then(|s| s.polity_now.as_ref())
        .map(|p| u64::from(p.guard))
        .unwrap_or(0);
    let named = st.residents(site).len() as u64;
    let people = st.sites.get(site).map_or(0, |s| s.population).max(named);
    let area_km2 = (people > 0).then(|| we_environ::consts::settlement_area_km2(people as f64));
    SettlementLaw {
        guard,
        area_km2,
        authority: None,
    }
}

/// \[NEW\] How long after somebody sets out for the guard of `site` the guard is where the deed was: the walk to the
/// nearest guard and back, as in the chain of a case (`we_society::law::consequences`). None: no guard there.
pub fn guard_comes_after(st: &WorldState, site: SiteId) -> Option<Span> {
    let law = settlement_law(st, site);
    let metres = we_society::law::guard_distance_m(law.guard, law.area_km2?)?;
    let seconds = we_core::math::round_to(2.0 * metres / we_society::law::WALK_M_S, 0);
    Some(Span::seconds(seconds as i64))
}

/// \[NEW\] The guards of `site` who can come at `at`, in id order: awake, on no road, in no scene, nobody's captives.
pub fn guards_on_watch(st: &WorldState, site: SiteId, at: Instant) -> Vec<PersonId> {
    st.people
        .iter()
        .filter(|(id, p)| {
            p.core.occupation.as_deref() == Some(GUARD_KEY)
                && to_be_found(p) == Some(site)
                && !in_custody(st, *id)
                && crate::contacts::awake_at(st, *id, at)
        })
        .map(|(id, _)| id)
        .collect()
}

/// \[NEW\] When the next step of an open case of `site` is due that can be done now: a report, a rumour, or the guard for
/// somebody he can reach; only what falls due later than `after`. The court sits and a term ends at a midnight, which the daily
/// pipeline keeps. None: nothing to wait for. Who drives the clock calls `step` then, else the guard comes only at
/// the next midnight or the end of the next scene.
pub fn next_due(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    after: Instant,
) -> Option<Instant> {
    st.society
        .cases
        .iter()
        .filter(|c| !c.closed && c.site == site)
        .flat_map(|c| {
            let way =
                to_be_taken(st, c.raw.actor).and_then(|there| guard_delay(st, or, site, there));
            c.steps
                .iter()
                .filter(|s| !c.done.contains(&s.kind))
                .filter_map(move |s| {
                    let due = c.raw.at.saturating_add(s.after?);
                    if s.kind == LawStepKind::Guard && !c.held {
                        way.map(|d| due.saturating_add(d))
                    } else {
                        Some(due)
                    }
                })
        })
        .filter(|due| *due > after)
        .min()
}

/// The society chain (s04b D.3, `we_society::law::consequences`) of a raw case told by `witnesses`.
fn society_steps(
    raw: &RawCase,
    witnesses: &[PersonId],
    ctx: &SettlementLaw,
    code: LawCode,
    victim_alive: bool,
    actor_left: bool,
) -> Vec<we_society::law::LawStep> {
    let Some(d) = deed_of(raw) else {
        return Vec::new();
    };
    let w: Vec<ActorId> = witnesses.iter().copied().map(ActorId::Person).collect();
    we_society::law::consequences(
        &d,
        &w,
        None,
        ctx,
        code,
        victim_alive,
        actor_left,
        CulturePack::default_pack(),
    )
}

/// Tellers of a case (w1 3.24 take_new): the union of `who` of the report and rumour steps of the
/// chain computed when the offence was recorded (`consequences(event, witnesses, None, {}, laws,
/// victim_alive, actor_left)`): the witnesses, and the victim while alive if he perceived who did it.
pub fn tellers(raw: &RawCase, code: LawCode) -> Vec<PersonId> {
    let mut out = std::collections::BTreeSet::new();
    for s in society_steps(
        raw,
        &raw.witnesses,
        &SettlementLaw::default(),
        code,
        raw.victim_alive && raw.victim_perceived,
        raw.actor_left,
    ) {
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

/// \[NEW\] Who can tell of the deed now: the witnesses, and the victim if he perceived it, as far as they live.
pub fn tellers_now(st: &WorldState, raw: &RawCase) -> Vec<PersonId> {
    let mut who = raw.witnesses.clone();
    who.extend(raw.victim.filter(|_| raw.victim_perceived));
    who.retain(|p| *p != raw.actor && st.people.get(*p).is_some_and(|x| x.core.alive));
    who.sort();
    who.dedup();
    who
}

/// \[NEW\] Whether somebody lived to tell the guard at `due`, also when the day of the case is settled after his death.
fn told_by(st: &WorldState, raw: &RawCase, due: Instant) -> bool {
    let victim = raw.victim.filter(|_| raw.victim_perceived);
    let mut who = raw.witnesses.iter().copied().chain(victim);
    who.any(|p| {
        p != raw.actor
            && st
                .people
                .get(p)
                .is_some_and(|x| x.core.alive || x.core.dies > due)
    })
}

/// Consequence chain of a case being taken (w1 3.24 take_new): `we_society::law::consequences`
/// recomputed with the tellers and the settlement, `victim_alive = false, actor_left = true`
/// [PY-BUG 7.7]. Delays come from the guard distance (Clark & Evans 1954, walking 1.4 m/s): the
/// report reaches the guard after the walk, the guard comes after twice that, and the search
/// starts with it; without a guard or an area only a rumour spreads (no report, no detention). The
/// offence row itself is not a step of the case.
pub fn consequences(
    raw: &RawCase,
    tellers: &[PersonId],
    ctx: &SettlementLaw,
    code: LawCode,
) -> Vec<LawStep> {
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
            let after = s
                .after_min
                .map(|m| Span::seconds(we_core::math::round_to(m * 60.0, 0) as i64));
            Some(LawStep { kind, after })
        })
        .collect()
}

/// Changes raw case `i` and the case made of it.
fn amend(st: &mut WorldState, i: usize, f: impl FnOnce(&mut RawCase)) {
    let old = st.society.raw[i].clone();
    f(&mut st.society.raw[i]);
    let new = st.society.raw[i].clone();
    if let Some(c) = st.society.cases.iter_mut().find(|c| c.raw == old) {
        c.raw = new;
    }
}

/// Records an offence (w1 3.24 `law_case`). Returns the raw index, or None when it is no offence. It comes before
/// the other effects of its act: a wound that follows finds it (`note_wound`).
pub fn record_offence(st: &mut WorldState, mut raw: RawCase) -> Option<usize> {
    if !qualify(&raw) {
        return None;
    }
    raw.witnesses.retain(|w| *w != raw.actor);
    raw.witnesses.sort();
    raw.witnesses.dedup();
    // One theft told thing by thing, or tagged by two families, is one deed.
    if !raw.taken.is_empty() {
        let same = |r: &RawCase| {
            (r.at, r.kind, r.actor, r.victim) == (raw.at, raw.kind, raw.actor, raw.victim)
                && !r.taken.is_empty()
        };
        if let Some(i) = st.society.raw.iter().rposition(same) {
            let more = std::mem::take(&mut raw.taken);
            amend(st, i, |r| {
                for t in more {
                    if !r.taken.contains(&t) {
                        r.taken.push(t);
                    }
                }
            });
            return Some(i);
        }
    }
    let dead = raw
        .victim
        .filter(|v| st.people.get(*v).is_some_and(|p| !p.core.alive));
    st.society.raw.push(raw);
    let i = st.society.raw.len() - 1;
    // A victim who died before his scene was over: the death came before the case. No case exists yet, so
    // there is no event either.
    if let Some(v) = dead {
        requalify(st, v);
    }
    Some(i)
}

/// \[NEW\] Notes that `actor` made this wound: it belongs to his last bodily offence against `victim`, of the same act.
/// Without one (self-defence, a surgeon's cut with consent, an accident) the wound is nobody's.
pub fn note_wound(
    st: &mut WorldState,
    actor: PersonId,
    victim: PersonId,
    wound: WoundId,
    at: Instant,
) {
    use OffenceKind as K;
    let of_act = |r: &RawCase| {
        r.actor == actor
            && r.victim == Some(victim)
            && r.at <= at
            && at <= r.at.saturating_add(Span::minutes(ACT_WOUND_MIN))
            && matches!(
                r.kind,
                K::Struck
                    | K::Wounded
                    | K::Tortured
                    | K::Confined
                    | K::Abducted
                    | K::Robbed
                    | K::Killed
            )
    };
    if let Some(i) = st.society.raw.iter().rposition(of_act) {
        amend(st, i, |r| {
            if !r.wounds.contains(&wound) {
                r.wounds.push(wound);
            }
        });
    }
}

/// \[NEW\] What a dead person died of, by his own body, also when it is matter by now.
pub fn died_of(
    st: &WorldState,
    dead: PersonId,
) -> Option<(we_body::types::DeathCause, Option<WoundId>)> {
    let p = st.people.get(dead)?;
    match p.body.as_ref() {
        Some(b) => Some((b.vit.death_cause?, wound_of_death(b))),
        None => p.ext.died_of,
    }
}

/// The wound a body died of: of blood loss the one that bled most, of a wound the
/// gravest, of sepsis the gravest septic one; the later one of two alike. None for every other cause.
fn wound_of_death(b: &we_body::body::Body) -> Option<WoundId> {
    use we_body::types::{DeathCause as D, Wound};
    fn grave(w: &Wound) -> (u8, Instant, WoundId) {
        (w.severity, w.since, w.id)
    }
    match b.vit.death_cause? {
        D::BloodLoss => b.wounds.iter().max_by(|x, y| {
            x.bleed_ml_min
                .total_cmp(&y.bleed_ml_min)
                .then_with(|| grave(x).cmp(&grave(y)))
        }),
        D::Wound => b.wounds.iter().max_by_key(|w| grave(w)),
        D::Sepsis => b
            .wounds
            .iter()
            .filter(|w| w.sepsis)
            .max_by_key(|w| grave(w)),
        _ => None,
    }
    .map(|w| w.id)
}

/// \[NEW\] (DECISIONS 207) Whoever made the wound `dead` died of has killed him. The deed keeps its time, its witnesses
/// and its site. A case with a sentence stays as it was judged; a killing recorded already is not recorded
/// twice.
pub(crate) fn requalify(st: &mut WorldState, dead: PersonId) -> Vec<SimEvent> {
    let Some((_, Some(wound))) = died_of(st, dead) else {
        return Vec::new();
    };
    let raws = &st.society.raw;
    if raws
        .iter()
        .any(|r| r.kind == OffenceKind::Killed && r.victim == Some(dead))
    {
        return Vec::new();
    }
    let Some(i) = raws
        .iter()
        .rposition(|r| r.victim == Some(dead) && r.wounds.contains(&wound))
    else {
        return Vec::new();
    };
    let case = st.society.cases.iter().position(|c| c.raw == raws[i]);
    if case.is_some_and(|c| st.society.cases[c].sentence.is_some()) {
        return Vec::new();
    }
    amend(st, i, |r| {
        r.kind = OffenceKind::Killed;
        r.victim_alive = false;
    });
    let Some(c) = case else { return Vec::new() };
    let c = &mut st.society.cases[c];
    c.untold = true;
    c.closed = false;
    vec![SimEvent::Law {
        case: c.n,
        step: "killed".to_string(),
    }]
}

/// The tie deeds of an offence outside a fight (s07 3.11 has the shifts; this only names the rows). Force on the
/// body counts as a blow does in a scene; what is taken or spoilt is a breach of trust, by the severity 1..3
/// of the offence \[NEW\]. A lie has its own grudge in the router.
fn tie_deeds(kind: OffenceKind, severity: u8) -> Vec<(we_mind::person::ties::DeedKind, f64)> {
    use we_mind::person::ties::DeedKind as T;
    use OffenceKind as K;
    let share = f64::from(severity.clamp(1, 3)) / 3.0;
    match kind {
        K::Struck | K::Wounded | K::Tortured | K::Confined | K::Abducted | K::Killed => {
            vec![(T::Struck, 1.0)]
        }
        K::Stole | K::Damaged | K::Arson | K::Trespassed => vec![(T::Betrayed, share)],
        K::Robbed => vec![(T::Threatened, 1.0), (T::Betrayed, share)],
        K::Insulted => vec![(T::Insulted, 1.0)],
        K::Disobeyed => vec![(T::IgnoredRequest, 1.0)],
        K::Lied => Vec::new(),
    }
}

/// Force on the body: the victim feels it even when he cannot tell who did it.
fn on_the_body(kind: OffenceKind) -> bool {
    use OffenceKind as K;
    matches!(
        kind,
        K::Struck | K::Wounded | K::Tortured | K::Confined | K::Abducted | K::Killed | K::Robbed
    )
}

/// \[NEW\] Ties and felt events of the offences of one effect batch, for the victim and the witnesses. Who perceived the
/// offender was settled when the deed was recorded (`witness::perceivers`). A victim who was elsewhere or
/// asleep during a theft feels nothing now; he learns of it through the case.
pub(crate) fn feel_deeds(
    st: &mut WorldState,
    or: &WorldOracles,
    deeds: &[RawCase],
    src: Option<&EffectSource>,
) -> Vec<SimEvent> {
    use we_mind::events::{MindEvent, TieChanged};
    use we_mind::mind::mood::Emotion;
    use we_mind::person::ties::{apply_perceived, PerceivedDeed, TieRole};
    // The typed talk classes write their own ties and moods (we-acts-social talk/pipeline.rs), and only a
    // typed outcome names its source.
    let told = src.is_some_and(|s| s.verb.as_str().starts_with("talk_society."));
    // One act can be several offences (struck and wounded): the gravest is felt, the first of equals.
    let mut worst: BTreeMap<(PersonId, Option<PersonId>), (u8, &RawCase)> = BTreeMap::new();
    for raw in deeds {
        if raw.self_defence
            || (told && matches!(raw.kind, OffenceKind::Insulted | OffenceKind::Disobeyed))
        {
            continue;
        }
        // An enemy's deed is no case for the law, but it is felt.
        let peace = RawCase {
            at_war_with_victim: false,
            ..raw.clone()
        };
        let Some(off) = offence_of(&peace, LawCode::default()) else {
            continue;
        };
        let e = worst
            .entry((raw.actor, raw.victim))
            .or_insert((off.severity, raw));
        if off.severity > e.0 {
            *e = (off.severity, raw);
        }
    }
    let mut out = Vec::new();
    for ((actor, victim), (severity, raw)) in worst {
        let (at, now) = (raw.at, raw.at.minute().0);
        let alive = |p: PersonId| st.people.get(p).is_some_and(|x| x.core.alive);
        let mut who: Vec<(PersonId, TieRole, bool)> = Vec::new();
        if let Some(v) = victim.filter(|v| *v != actor && alive(*v)) {
            let conscious = st
                .people
                .get(v)
                .is_some_and(|p| p.body.as_ref().is_none_or(|b| b.vit.conscious()));
            if raw.victim_perceived || (on_the_body(raw.kind) && conscious) {
                who.push((v, TieRole::Victim, raw.victim_perceived));
            }
        }
        who.extend(
            raw.witnesses
                .iter()
                .copied()
                .filter(|w| *w != actor && Some(*w) != victim && alive(*w))
                .map(|w| (w, TieRole::Witness, true)),
        );
        for (pid, role, known) in who {
            if known {
                let bases = crate::kin::pair_bases(st, pid, actor);
                let day_min = st.clock_of(pid).local(at).day_minutes;
                for (kind, scale) in tie_deeds(raw.kind, severity) {
                    let deed = PerceivedDeed {
                        kind,
                        actor: Some(actor),
                        perceived_by: vec![pid],
                        with: None,
                        scale,
                    };
                    let changes = apply_perceived(
                        &mut st.ties,
                        pid,
                        &deed,
                        role,
                        now,
                        &bases,
                        day_min,
                        &or.mind.ties,
                    );
                    out.extend(changes.into_iter().map(|change| {
                        SimEvent::Mind(MindEvent::TieChanged(TieChanged {
                            change,
                            cause: raw.word().to_string(),
                        }))
                    }));
                }
            }
            // [NEW] The strengths of the scene table (we-world moment.rs salience_of): a blow that landed 7,
            // one that did not 3, a push 4.
            let (emotion, strength) = match (role, on_the_body(raw.kind)) {
                (TieRole::Victim, true) if raw.missed => (Emotion::Fear, 3),
                (TieRole::Victim, true) => (Emotion::Fear, 7),
                (_, true) if raw.kind == OffenceKind::Killed => (Emotion::Fear, 7),
                (_, true) => (Emotion::Fear, 3),
                (TieRole::Victim, false) => (Emotion::Anger, 4),
                (_, false) => (Emotion::Anger, 3),
            };
            out.extend(crate::effects::feel_event(
                st,
                or,
                pid,
                raw.word(),
                known.then_some(actor),
                emotion,
                strength,
                now,
            ));
        }
    }
    out
}

/// Turns new raw cases into cases (w1 3.24 `take_new`), each at the settlement of its deed.
pub fn take_new(st: &mut WorldState) -> Vec<SimEvent> {
    let mut out = Vec::new();
    while st.society.seen_raw < st.society.raw.len() {
        let raw = st.society.raw[st.society.seen_raw].clone();
        st.society.seen_raw += 1;
        let site = raw.site;
        let code = code_of(st, site);
        let told = tellers(&raw, code);
        let steps = consequences(&raw, &told, &settlement_law(st, site), code);
        let n = st.society.cases.len() as u32 + 1;
        out.push(SimEvent::Offence {
            case: n,
            actor: raw.actor,
        });
        st.society.cases.push(LawCase::new(n, raw, steps));
    }
    out
}

/// Custody: is this person held right now (the judge's custody law reads it, w1 7.8).
pub fn in_custody(st: &WorldState, pid: PersonId) -> bool {
    held_since(st, pid).is_some()
}

/// The instant of the arrest of a person who is held right now; None for who is free.
pub fn held_since(st: &WorldState, pid: PersonId) -> Option<Instant> {
    st.society
        .captives
        .get(&pid)
        .filter(|c| is_held(c))
        .map(|c| c.since)
}

/// \[NEW\] The custody of a person as he knows it: the offences of the open cases that hold him, the gravest sentence
/// and the days to his release. None: he is free. Who is held without a case (a private captor) has no
/// offences.
pub fn custody_of(st: &WorldState, pid: PersonId, today: LocalDay) -> Option<CustodyView> {
    if !in_custody(st, pid) {
        return None;
    }
    let open: Vec<&LawCase> = st
        .society
        .cases
        .iter()
        .filter(|c| c.raw.actor == pid && c.held && !c.closed)
        .collect();
    let mut offences: Vec<OffenceKind> = Vec::new();
    for c in &open {
        if !offences.contains(&c.raw.kind) {
            offences.push(c.raw.kind);
        }
    }
    let sentence = open
        .iter()
        .filter_map(|c| c.sentence)
        .map(Sentence::view)
        .max();
    let days_left = st
        .society
        .release_day(pid)
        .map(|d| u32::try_from((d.0 - today.0).max(0)).unwrap_or(u32::MAX));
    Some(CustodyView {
        offences,
        sentence,
        days_left,
    })
}

/// \[NEW\] The guard takes `actor` into the custody of the law. Whom the law holds already stays held since that arrest
/// (DECISIONS 66) and where he is. Whom a private captor holds is taken over from him: he was not free in
/// between, so the hours go on, without the bonds. He is brought to the guard house of the settlement he is
/// in, and a soldier leaves the army.
pub fn arrest(
    st: &mut WorldState,
    or: &WorldOracles,
    actor: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let rec = match st
        .society
        .captives
        .get(&actor)
        .filter(|c| is_held(c))
        .cloned()
    {
        Some(c) if c.captor == Captor::Law => return Vec::new(),
        Some(c) => Captive {
            captor: Captor::Law,
            bound: false,
            guarded_by: Vec::new(),
            ..c
        },
        None => law_custody(actor, at),
    };
    st.society.captives.insert(actor, rec);
    if let Some(site) = st.people.get(actor).map(|p| p.core.site) {
        st.whereabouts
            .relocate(ActorId::Person(actor), guard_place(st.seed, site), None, at);
    }
    crate::polity::leave_service(st, or, actor, at)
}

/// \[NEW\] Takes over the record of a captive as a scene leaves it: taken, bound, guarded or set free there. The
/// custody of the law is the world's own: no scene changes it, and an arrest made while the scene was open
/// stands. The dead are nobody's captives.
pub fn keep_captive(st: &mut WorldState, rec: Captive) {
    let law_holds = st
        .society
        .captives
        .get(&rec.actor)
        .is_some_and(|c| is_held(c) && c.captor == Captor::Law);
    if rec.captor == Captor::Law || law_holds {
        return;
    }
    if st.people.get(rec.actor).is_some_and(|p| !p.core.alive) {
        st.society.captives.remove(&rec.actor);
        return;
    }
    st.society.captives.insert(rec.actor, rec);
}

/// \[NEW\] Whether `holder` keeps `captive` over this midnight: he lives, is free himself, and is with his unit in the
/// field, which keeps its prisoners, or spends the night where the captive is. The night is spent at home; a
/// person driven by a controller on an Active site spends it where the controller left him. The registry
/// place of anybody else is not asked: off screen nobody moves, so the answer would depend on who looks.
fn keeps(st: &WorldState, holder: PersonId, captive: PersonId, at: Instant) -> bool {
    let Some(h) = st.people.get(holder).filter(|h| h.core.alive) else {
        return false;
    };
    if in_custody(st, holder) {
        return false;
    }
    if h.ext.squad.is_some() {
        return true;
    }
    let Some(place) = crate::agents::where_at(st, captive, at) else {
        return false;
    };
    let active = st
        .sites
        .get(h.core.site)
        .is_some_and(|s| s.lod >= we_core::sched::Lod::Active);
    if active && matches!(h.control, crate::state::ControlKind::External(_)) {
        crate::agents::where_at(st, holder, at) == Some(place)
    } else {
        h.ext.home == Some(place)
    }
}

/// \[NEW\] The captivities of the people of `site` at the local midnight `at`. A surrender nobody accepted lapses. Whom
/// neither his captor nor a guard keeps over the night (`keeps`) goes free: released if the captor is dead,
/// else he escapes, bound or not. The custody before it goes by off screen, as at a release by the law. Who
/// is in an open scene is that scene's; whom the law holds is freed by his case (`step`).
pub fn end_captivities(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let rows: Vec<Captive> = st
        .society
        .captives
        .values()
        .filter(|c| {
            c.state != CaptiveState::Free
                && st.people.get(c.actor).is_some_and(|p| p.core.site == site)
        })
        .cloned()
        .collect();
    for rec in rows {
        let who = rec.actor;
        let Some((alive, in_scene)) = st
            .people
            .get(who)
            .map(|p| (p.core.alive, p.scene_held.is_some()))
        else {
            continue;
        };
        if !alive {
            st.society.captives.remove(&who);
            continue;
        }
        if in_scene {
            continue;
        }
        if rec.state == CaptiveState::Asked {
            st.society.captives.remove(&who);
            continue;
        }
        let Captor::Actor(captor) = rec.captor else {
            continue;
        };
        if captor
            .person()
            .into_iter()
            .chain(rec.guarded_by.iter().copied())
            .any(|h| keeps(st, h, who, at))
        {
            continue;
        }
        let dead = captor
            .person()
            .is_some_and(|c| !st.people.get(c).is_some_and(|p| p.core.alive));
        let freed = if dead {
            release(rec, "captor_dead", at)
        } else {
            escape(rec, at)
        };
        let Ok(freed) = freed else { continue };
        pass_custody(st, who, at);
        out.push(SimEvent::CaptivityEnded {
            who,
            by: freed.ended_by.clone(),
        });
        st.society.captives.insert(who, freed);
    }
    out
}

/// \[NEW\] Who gets the money of a sentence: of a compensation (small wergild, wergild) the victim, or his next of kin
/// if he is dead; of a fine, and where the victim is unknown or left nobody, the state of the settlement, or
/// the world outside where there is none.
fn payee(st: &WorldState, raw: &RawCase, code: LawCode, site: SiteId) -> Party {
    let to_kin = matches!(
        punishment_for(raw, code),
        Some(PunishmentKind::Compensation | PunishmentKind::FeudOrCompensation)
    );
    let victim = raw.victim.filter(|v| to_kin && *v != raw.actor);
    let person = victim.and_then(|v| match st.people.get(v) {
        Some(p) if p.core.alive => Some(v),
        _ => crate::kin::next_of_kin(st, v, Some(raw.actor)),
    });
    let state = || {
        st.sites
            .get(site)
            .and_then(|s| s.polity)
            .map_or(Party::World, Party::Polity)
    };
    person.map_or_else(state, Party::Person)
}

/// \[NEW\] What the offender can pay to `to`: the purse he lives from (`household`: his own cash and that of the head he
/// shares a purse with). If the head himself is paid, only the offender's own cash counts: nobody pays
/// himself.
fn purse_for(st: &WorldState, actor: PersonId, to: Party) -> i64 {
    let own = st
        .people
        .get(actor)
        .map_or(0, |p| p.econ.wallet.cash.0.max(0));
    if crate::household::purse_head(st, actor).is_some_and(|h| to != Party::Person(h)) {
        crate::household::pooled_econ(st, actor).map_or(own, |e| e.wallet.cash.0)
    } else {
        own
    }
}

/// \[NEW\] Pays `amount` (at most `purse_for`) from the purse for a deed at `site`; returns what was paid. What a country
/// gets is booked for its treasury.
fn pay(
    st: &mut WorldState,
    or: &WorldOracles,
    actor: PersonId,
    to: Party,
    site: SiteId,
    amount: i64,
    at: Instant,
) -> (Money, Vec<SimEvent>) {
    if amount <= 0 {
        return (Money(0), Vec::new());
    }
    let fx = crate::household::pay_from_purse(
        st,
        actor,
        vec![Effect::Money {
            from: Party::Person(actor),
            to,
            amount: Money(amount),
        }],
    );
    match apply_effects(st, or, &fx, None, at) {
        Ok(mut ev) => {
            ev.extend(crate::polity::book_fine(st, to, site, Money(amount), at));
            (Money(amount), ev)
        }
        Err(e) => (
            Money(0),
            st.gap("sim.law.fine_failed", e).into_iter().collect(),
        ),
    }
}

/// \[NEW\] Takes `share` permille of the purse and pays it to `to`.
fn pay_fine(
    st: &mut WorldState,
    or: &WorldOracles,
    actor: PersonId,
    to: Party,
    site: SiteId,
    share: u16,
    at: Instant,
) -> (Money, Vec<SimEvent>) {
    let cut = purse_for(st, actor, to).saturating_mul(i64::from(share.min(1000))) / 1000;
    pay(st, or, actor, to, site, cut, at)
}

/// \[NEW\] The court gives back what was taken: the thing itself if the offender still has it, on him or at home; goods
/// in kind from his stock; else the price, from the purse, and what the purse lacks as a debt. It goes to the
/// victim, or to his next of kin if he is dead.
fn restore(st: &mut WorldState, or: &WorldOracles, raw: &RawCase, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(v) = raw.victim.filter(|v| *v != raw.actor) else {
        return out;
    };
    if raw.taken.is_empty() {
        if matches!(raw.kind, OffenceKind::Stole | OffenceKind::Robbed) {
            out.extend(st.gap("sim.law.thing_unknown", raw.kind.key()));
        }
        return out;
    }
    let heir = if st.people.get(v).is_some_and(|p| p.core.alive) {
        Some(v)
    } else {
        crate::kin::next_of_kin(st, v, Some(raw.actor))
    };
    let Some(to) = heir else {
        out.extend(st.gap("sim.law.nobody_to_restore_to", format!("{v:?}")));
        return out;
    };
    let (me, him) = (ActorId::Person(raw.actor), ActorId::Person(to));
    let home = |p: PersonId| st.people.get(p).and_then(|x| x.ext.home);
    let (my_home, his_home) = (home(raw.actor), home(to));
    // A thing in a chest or a bag is where the chest or the bag is.
    let with = |items: &we_space::items::ItemRegistry,
                place: &ItemAt,
                who: ActorId,
                home: Option<PlaceId>| match items.root(place) {
        Some(ItemAt::Person { holder, .. }) => *holder == who,
        Some(ItemAt::Place { holder, .. }) => Some(*holder) == home,
        _ => false,
    };
    let prices = crate::prices::site_prices(st, or, raw.site, at);
    let price =
        |good: &GoodId| prices.and_then(|p| we_mind::person::money::unit_price(good, p).ok());
    let food_price = |spec: &we_contracts::keys::SpecKey, grams: u32| {
        prices.and_then(|p| we_mind::person::money::food_price(spec, grams, p).ok())
    };
    // The grams of each food the offender's household still has.
    let mut larder: BTreeMap<we_contracts::keys::SpecKey, u32> = BTreeMap::new();
    let mut fx: Vec<Effect> = Vec::new();
    let mut owed = 0i64;
    let mut unpriced: Vec<String> = Vec::new();
    for t in &raw.taken {
        match t {
            Taken::Money(m) => owed = owed.saturating_add(m.0),
            Taken::Food { spec, grams } => {
                let grams = *grams;
                let left = larder.entry(spec.clone()).or_insert_with(|| {
                    crate::household::pooled_econ(st, raw.actor).map_or(0, |e| e.larder.grams(spec))
                });
                let have = grams.min(*left);
                *left -= have;
                if have > 0 {
                    fx.push(Effect::Food {
                        from: FoodAt::Of(Party::Person(raw.actor)),
                        to: FoodAt::Of(Party::Person(to)),
                        spec: spec.clone(),
                        grams: have,
                    });
                }
                if grams > have {
                    match food_price(spec, grams - have) {
                        Some(p) => owed = owed.saturating_add(p.0),
                        None => unpriced.push(spec.to_string()),
                    }
                }
            }
            Taken::Good { good, count } => {
                let stock = st.people.get(raw.actor).map_or(0, |p| {
                    i32::try_from(p.econ.stock.count(good)).unwrap_or(i32::MAX)
                });
                let have = stock.min(*count).max(0);
                if have > 0 {
                    fx.push(Effect::Thing {
                        from: Party::Person(raw.actor),
                        to: Party::Person(to),
                        good: good.clone(),
                        count: have,
                    });
                }
                if *count > have {
                    match price(good) {
                        Some(p) => {
                            owed = owed.saturating_add(p.0.saturating_mul(i64::from(*count - have)))
                        }
                        None => unpriced.push(good.to_string()),
                    }
                }
            }
            Taken::Item(id) => {
                let it = st.items.get(*id).filter(|it| it.state != ItemState::Broken);
                if it.is_some_and(|it| with(&st.items, &it.at, him, his_home)) {
                    continue; // he has it back already
                }
                if it.is_some_and(|it| with(&st.items, &it.at, me, my_home)) {
                    let back = match his_home {
                        Some(holder) => ItemAt::Place {
                            slot: PlaceSlot::Place,
                            holder,
                            pos: None,
                        },
                        None => ItemAt::Person {
                            slot: PersonSlot::Bag,
                            holder: him,
                        },
                    };
                    fx.push(Effect::ItemOwner {
                        item: *id,
                        to: Some(him),
                    });
                    fx.push(Effect::ItemMoved {
                        item: *id,
                        to: back,
                    });
                    continue;
                }
                // Food by its weight, everything else by the piece.
                let worth = st.items.get(*id).and_then(|it| {
                    if crate::larder::food_piece(it.spec.as_str()).is_some() {
                        let grams = (it.mass_kg * 1000.0)
                            .round()
                            .clamp(1.0, f64::from(u32::MAX));
                        food_price(&it.spec, grams as u32)
                    } else {
                        GoodId::new(it.spec.as_str()).ok().and_then(|g| price(&g))
                    }
                });
                match worth {
                    Some(p) => owed = owed.saturating_add(p.0),
                    None => unpriced.push(format!("{id:?}")),
                }
            }
        }
    }
    // The gap first: nothing is lost in silence.
    for what in unpriced {
        out.extend(st.gap("sim.law.thing_without_price", what));
    }
    if !fx.is_empty() {
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => out.extend(st.gap("sim.law.restore_failed", e)),
        }
    }
    if owed > 0 {
        let to = Party::Person(to);
        let can = purse_for(st, raw.actor, to).min(owed);
        let (paid, ev) = pay(st, or, raw.actor, to, raw.site, can, at);
        out.extend(ev);
        if owed > paid.0 {
            let id = ObligationId(st.obligations.next.max(1));
            let debt = Effect::Obligation {
                op: ObligationOp::Create {
                    id,
                    debtor: Party::Person(raw.actor),
                    creditor: to,
                    amount: Money(owed - paid.0),
                    due: None,
                },
            };
            match apply_effects(st, or, &[debt], None, at) {
                Ok(ev) => out.extend(ev),
                Err(e) => out.extend(st.gap("sim.law.restore_failed", e)),
            }
        }
    }
    out
}

fn slug(p: PersonId) -> String {
    PersonRef::actor(ActorId::Person(p)).slug()
}

/// \[NEW\] The fact "he did that to him", the key a scene teaches its witnesses too (we-links `knowledge::learn_deeds`).
pub fn deed_key(raw: &RawCase) -> String {
    let deed = format!("about.{}.{}", slug(raw.actor), raw.word());
    match raw.victim {
        Some(v) => format!("{deed}.{}", slug(v)),
        None => deed,
    }
}

fn custody_key(actor: PersonId) -> String {
    format!("about.{}.custody", slug(actor))
}

/// Teaches `who` one fact of the law; who holds it with this value already learns nothing new.
fn tell(
    st: &mut WorldState,
    out: &mut Vec<SimEvent>,
    who: PersonId,
    key: &str,
    value: Value,
    seen: bool,
    at: Instant,
) {
    let me = ActorId::Person(who);
    let Ok(fact) = FactId::new(key) else {
        out.extend(st.gap("sim.law.fact_key", key));
        return;
    };
    if st
        .knowledge
        .belief(me, &fact, at)
        .is_some_and(|b| b.value == value)
    {
        return;
    }
    let l = Learn::new(fact, value, at).with_imp(LAW_IMP);
    // The guard who brings the news is nobody the hearer can name.
    let l = if seen {
        l
    } else {
        l.with_source(MemorySource::Heard)
            .with_from(Provenance::One(TellerRef::known(PersonRef::Someone)))
            .with_conf(LAW_NEWS_CONF)
    };
    match st.knowledge.learn(me, l) {
        Ok(_) | Err(we_perception::KnowledgeError::Dead) => {}
        Err(e) => out.extend(st.gap("sim.law.not_learned", e)),
    }
}

/// Who perceived the deed knows from now on who did what to whom; talks carry it on.
fn tell_deed(st: &mut WorldState, out: &mut Vec<SimEvent>, raw: &RawCase, at: Instant) {
    let key = deed_key(raw);
    for w in tellers_now(st, raw) {
        tell(st, out, w, &key, Value::Bool(true), true, at);
    }
}

/// \[NEW\] Tells what the law did with the offender: he lives it himself; his household where he is and the tellers
/// hear it.
fn news(
    st: &mut WorldState,
    out: &mut Vec<SimEvent>,
    raw: &RawCase,
    key: &str,
    value: Value,
    at: Instant,
) {
    fn head(p: &Person, id: PersonId) -> PersonId {
        p.core.head.unwrap_or(id)
    }
    let mut hear = tellers_now(st, raw);
    if let Some((h, site)) = st
        .people
        .get(raw.actor)
        .map(|p| (head(p, raw.actor), p.core.site))
    {
        hear.extend(
            st.people
                .living()
                .filter(|(id, p)| p.core.alive && p.is_at(site) && head(p, *id) == h)
                .map(|(id, _)| id),
        );
    }
    hear.retain(|p| *p != raw.actor);
    hear.sort();
    hear.dedup();
    tell(st, out, raw.actor, key, value.clone(), true, at);
    for w in hear {
        tell(st, out, w, key, value.clone(), false, at);
    }
}

/// \[NEW\] Whether a guard of the law of `home` can take somebody in `there`: at home always (the step exists only where
/// there is a guard), else in another settlement of the same state that has guards.
fn guards_serve(st: &WorldState, home: SiteId, there: SiteId) -> bool {
    if home == there {
        return true;
    }
    let (Some(a), Some(b)) = (st.sites.get(home), st.sites.get(there)) else {
        return false;
    };
    a.polity.is_some() && a.polity == b.polity && b.polity_now.as_ref().is_some_and(|n| n.guard > 0)
}

/// \[NEW\] How much later than at home the guard comes for an offender in `there`: word goes on foot to the guards of the
/// other settlement. None: no guard of this law can take him there.
fn guard_delay(st: &WorldState, or: &WorldOracles, home: SiteId, there: SiteId) -> Option<Span> {
    if home == there {
        return Some(Span::ZERO);
    }
    if !guards_serve(st, home, there) {
        return None;
    }
    crate::action::word_minutes(st, or, home, there).map(Span::minutes)
}

/// \[NEW\] The settlement where a guard finds this person. None: he is dead, under way between two settlements, or in an
/// open scene, which has to let him go first.
fn to_be_found(p: &Person) -> Option<SiteId> {
    (p.core.alive && !p.on_road() && p.scene_held.is_none()).then_some(p.core.site)
}

/// \[NEW\] The guards of a settlement whose law is as strong as they are (`we_society::power`). None: machines keep the law
/// there, or nobody knows how many guards there are.
fn guards_by_force(st: &WorldState, site: SiteId) -> Option<f64> {
    let s = st.sites.get(site)?;
    let guard = f64::from(s.polity_now.as_ref()?.guard);
    we_society::power::holds_in(s.tech.index()).then_some(guard)
}

/// \[NEW\] The settlement where the guards can take this person: where they find him and outweigh him with the grown people
/// of his house who are at home. Else he stays wanted.
fn to_be_taken(st: &WorldState, actor: PersonId) -> Option<SiteId> {
    let there = to_be_found(st.people.get(actor)?)?;
    let Some(guards) = guards_by_force(st, there) else {
        return Some(there);
    };
    let head = crate::household::purse_head(st, actor).unwrap_or(actor);
    let stands = st.people.iter().filter(|(id, p)| {
        *id != actor
            && (*id == head || p.core.head == Some(head))
            && p.core.age_years(st.moment()) >= we_society::people::GROWN_Y
            && to_be_found(p) == Some(there)
            && !in_custody(st, *id)
    });
    let against = 1.0 + stands.count() as f64;
    (guards * we_society::power::rules().worth >= against).then_some(there)
}

/// \[NEW\] Whether the guards let the prisoner of a case go before his day: each of them can watch no more prisoners than he
/// outweighs, and those go first whose day comes first.
fn too_many_held(st: &WorldState, case: &LawCase) -> bool {
    let Some(mine) = case.release_day.filter(|_| case.held && !case.closed) else {
        return false;
    };
    let Some(guards) = guards_by_force(st, case.site) else {
        return false;
    };
    let later = st.society.cases.iter().filter(|c| {
        c.site == case.site
            && c.held
            && !c.closed
            && c.release_day.is_some_and(|d| (d, c.n) > (mine, case.n))
    });
    later.count() as f64 >= (guards * we_society::power::rules().worth).max(1.0)
}

/// \[NEW\] What a grown person is worth to his kin, in coin: the bread for the years in which another grows up.
fn blood_price(or: &WorldOracles, species: Option<SpeciesId>) -> f64 {
    let grain = SpecKey::new("grain").ok();
    let work_s = grain.and_then(|k| we_mind::person::trades::work_in_kg(&k));
    let kcal_kg = we_contracts::makeup::kcal_per_kg("grain").max(1.0);
    let mass_kg = crate::life::kind_or_human(or, species).mass_kg();
    let kg = crate::trade::head_kcal_day(mass_kg) * 365.0 / kcal_kg;
    let market = we_contracts::larder::market();
    let years = we_society::power::rules().raising_y;
    kg * years * work_s.unwrap_or(0.0) / market.month_work_s * market.month_pay().0 as f64
}

/// \[NEW\] The part of their grudge that the kin of a killed person give up for what his killer paid them.
fn atoned(st: &WorldState, or: &WorldOracles, case: &LawCase, code: LawCode) -> f64 {
    let dead = case.raw.victim.and_then(|v| st.people.get(v));
    let to_kin = case.raw.kind == OffenceKind::Killed
        && matches!(
            punishment_for(&case.raw, code),
            Some(PunishmentKind::Compensation | PunishmentKind::FeudOrCompensation)
        );
    match case.fine {
        Some(paid) if to_kin && paid.0 > 0 => (paid.0 as f64
            / blood_price(or, dead.and_then(|p| p.core.species)).max(1.0))
        .clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Whether nothing is left to be told of the deed.
fn all_told(case: &LawCase) -> bool {
    case.steps
        .iter()
        .filter(|s| matches!(s.kind, LawStepKind::Report | LawStepKind::Rumor))
        .all(|s| s.after.is_none() || case.done.contains(&s.kind))
}

/// Whether nobody comes for the offender: a deed nobody tells of, or one that was told and has no guard.
fn ends_as_told(case: &LawCase) -> bool {
    case.steps.iter().all(|s| {
        matches!(s.kind, LawStepKind::Report | LawStepKind::Rumor) && case.done.contains(&s.kind)
    })
}

/// When the offence of a raw case lapses.
fn lapses(raw: &RawCase) -> Instant {
    raw.at.saturating_add(Span::std_days(LIMITATION_DAYS))
}

/// Local days of a term given in standard days (we-society `local_days`): a term is a share of a human life.
fn custody_days(std_days: i64, day_min: u32) -> i64 {
    we_society::law::local_days(u32::try_from(std_days).unwrap_or(u32::MAX), day_min)
}

/// \[NEW\] Whether `take_new` or `step` at `at`, the start of `day`, has something to do. Keep in step with `step`: every
/// branch is ended by the step it announces, but for a guard who is still on his way to another settlement.
pub(crate) fn is_due(st: &WorldState, site: SiteId, day: LocalDay, at: Instant) -> bool {
    if st.society.seen_raw < st.society.raw.len() {
        return true;
    }
    let due = |c: &LawCase| {
        let actor = st.people.get(c.raw.actor);
        let dead = !actor.is_some_and(|p| p.core.alive);
        let found = to_be_taken(st, c.raw.actor).is_some_and(|there| guards_serve(st, site, there));
        let step_due = c.steps.iter().any(|s| {
            let waits = s.kind == LawStepKind::Guard && !c.held && !found;
            !waits
                && !c.done.contains(&s.kind)
                && s.after.is_some_and(|a| c.raw.at.saturating_add(a) <= at)
        });
        c.untold
            || step_due
            || (dead && (c.held || all_told(c)))
            || (c.held && c.sentence.is_none() && c.held_day.is_some_and(|d| day > d))
            || (c.held && c.release_day.is_some_and(|d| day >= d))
            || too_many_held(st, c)
            || (!c.held && (ends_as_told(c) || at >= lapses(&c.raw)))
    };
    st.society
        .cases
        .iter()
        .any(|c| !c.closed && c.site == site && due(c))
        || (0..st.society.cases.len()).any(|i| !new_mourners(st, i, site, at).is_empty())
}

/// Advances the open cases of one site (w1 3.24 `step`) at `at`, an instant of local day `day`: at the start of
/// the day (daily pipeline) and at the end of every scene of the site. An offender out of reach stays wanted
/// for `LIMITATION_DAYS`; one who is taken in another settlement of the state stays there, and his case is
/// judged under the code of the deed. A new dated step or closing rule gets its line in `is_due` too.
pub fn step(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    use LawStepKind as S;
    let mut out = Vec::new();
    let code = code_of(st, site);
    let day_min = st.sites.get(site).map_or(or.bare.day_min, |s| s.day_min());
    let term = |std_days: i64| LocalDay(day.0 + custody_days(std_days.max(1), day_min));
    for i in 0..st.society.cases.len() {
        let mut case = st.society.cases[i].clone();
        if case.closed || case.site != site {
            continue;
        }
        let actor = case.raw.actor;
        let alive = st.people.get(actor).is_some_and(|p| p.core.alive);
        let reach = to_be_taken(st, actor).and_then(|there| guard_delay(st, or, site, there));
        if std::mem::take(&mut case.untold) {
            tell_deed(st, &mut out, &case.raw, at);
        }
        for s in case.steps.clone() {
            let Some(due) = s.after.map(|a| case.raw.at.saturating_add(a)) else {
                continue;
            };
            if case.done.contains(&s.kind) || due > at {
                continue;
            }
            // Whom no guard can take yet stays wanted: the step is not used up.
            if s.kind == S::Guard
                && !case.held
                && !reach.is_some_and(|d| due.saturating_add(d) <= at)
            {
                continue;
            }
            if s.kind == S::Report && !told_by(st, &case.raw, due) {
                // Who could tell died on the way: no guard ever hears of it.
                case.closed = true;
                break;
            }
            case.done.push(s.kind);
            out.push(SimEvent::Law {
                case: case.n,
                step: format!("{:?}", s.kind).to_lowercase(),
            });
            match s.kind {
                S::Report | S::Rumor => tell_deed(st, &mut out, &case.raw, at),
                S::Guard if !case.held => {
                    out.extend(arrest(st, or, actor, at));
                    case.held = true;
                    case.held_day = Some(day);
                    news(
                        st,
                        &mut out,
                        &case.raw,
                        &deed_key(&case.raw),
                        Value::Bool(true),
                        at,
                    );
                    news(
                        st,
                        &mut out,
                        &case.raw,
                        &custody_key(actor),
                        Value::text("held"),
                        at,
                    );
                }
                _ => {}
            }
        }
        // The dead are not tried and not held. What is still to be told of the deed goes its way.
        if !alive {
            st.society.captives.remove(&actor);
            case.held = false;
            case.closed |= all_told(&case);
        }
        if case.closed || !alive {
            st.society.cases[i] = case;
            continue;
        }
        // Court on the local day after detention.
        if case.held && case.sentence.is_none() && case.held_day.is_some_and(|d| day > d) {
            case.done.push(S::Court);
            case.done.push(S::Punishment);
            let sentence = match sentence_for(&case.raw, code) {
                // The law names another end beside the execution (exile, penal labour): where nobody is executed
                // that is the sentence, and it is told as what it is.
                Some(Sentence::Death) if or.cfg.death_penalty != Some(true) => {
                    if or.cfg.death_penalty.is_none() {
                        out.extend(st.gap("sim.law.death_undecided", "world.law.death"));
                    }
                    case.release_day = Some(term(or.cfg.prison_days.max(1) * 10));
                    Sentence::Prison
                }
                // Nobody decided the share, so no fine can be paid. The lightest sentence still ends: he sits it out, no
                // longer than a prison sentence, and that is what is told.
                Some(Sentence::Fine) if or.cfg.fine_permille.is_none() => {
                    out.extend(st.gap("sim.law.fine_share_undecided", "world.law.fine_share"));
                    Sentence::Prison
                }
                Some(s) => s,
                None => {
                    // The court knows no punishment for it: the shortest custody, told as a gap.
                    out.extend(st.gap(we_society::law::GAP_LAW_PUNISH, case.raw.kind.key()));
                    Sentence::Prison
                }
            };
            case.sentence = Some(sentence);
            let word = format!("{sentence:?}").to_lowercase();
            out.push(SimEvent::Law {
                case: case.n,
                step: format!("sentence:{word}"),
            });
            let law_key = format!("about.{}.law.{}", slug(actor), case.raw.word());
            news(st, &mut out, &case.raw, &law_key, Value::text(word), at);
            // The victim gets his own back before anybody takes a share of the purse.
            out.extend(restore(st, or, &case.raw, at));
            match sentence {
                // A fine is a sentence only where its share is decided (above).
                Sentence::Fine => {
                    if let Some(share) = or.cfg.fine_permille {
                        let to = payee(st, &case.raw, code, site);
                        let (paid, ev) = pay_fine(st, or, actor, to, site, share, at);
                        out.extend(ev);
                        case.fine = Some(paid);
                        case.closed = true;
                        let part = atoned(st, or, &case, code);
                        if let Some(dead) = case.raw.victim.filter(|_| part > 0.0) {
                            let kin = case.grudged.iter();
                            let kin: Vec<_> = kin
                                .filter(|k| st.people.get(**k).is_some_and(|p| p.core.alive))
                                .map(|k| (*k, crate::kin::pair_bases(st, *k, dead)))
                                .collect();
                            bear_grudge(
                                st,
                                or,
                                (dead, actor),
                                &kin,
                                -part,
                                (day_min, at),
                                &mut out,
                            );
                        }
                        if free(st, i, at) {
                            news(
                                st,
                                &mut out,
                                &case.raw,
                                &custody_key(actor),
                                Value::text("free"),
                                at,
                            );
                        }
                    }
                }
                Sentence::Death => {
                    case.death = true;
                    case.closed = true;
                    out.extend(apply_deaths(
                        st,
                        or,
                        &[(actor, "execution".to_string())],
                        at,
                    ));
                    st.society.captives.remove(&actor);
                }
                // The term that stands for an execution is set already.
                Sentence::Prison => {
                    let days = term(or.cfg.prison_days);
                    case.release_day.get_or_insert(days);
                }
            }
            if let Some(d) = case.release_day {
                news(
                    st,
                    &mut out,
                    &case.raw,
                    &format!("{law_key}.release_day"),
                    Value::Int(d.0),
                    at,
                );
            }
        }
        // Custody has a duration [NEW], and it takes guards.
        let ends = case.release_day.is_some_and(|d| day >= d) || too_many_held(st, &case);
        if case.held && !case.closed && ends {
            case.closed = true;
            if free(st, i, at) {
                out.push(SimEvent::Law {
                    case: case.n,
                    step: "released".to_string(),
                });
                news(
                    st,
                    &mut out,
                    &case.raw,
                    &custody_key(actor),
                    Value::text("free"),
                    at,
                );
            }
        }
        if !case.held && !case.closed {
            if ends_as_told(&case) {
                case.closed = true;
            } else if at >= lapses(&case.raw) {
                case.closed = true;
                out.push(SimEvent::Law {
                    case: case.n,
                    step: "lapsed".to_string(),
                });
            }
        }
        st.society.cases[i] = case;
    }
    kin_of_the_killed(st, or, site, day_min, at, &mut out);
    out
}

/// Kin bases of one pair, both directions (`kin::pair_bases`).
type Bases = BTreeMap<(PersonId, PersonId), (i8, i8)>;

/// The kin of the killed of case `i` of `site` who know by `at` who did it and have not turned against him yet, with
/// their kin bases towards the dead. Empty for every other case and after the term of limitation.
fn new_mourners(st: &WorldState, i: usize, site: SiteId, at: Instant) -> Vec<(PersonId, Bases)> {
    let c = &st.society.cases[i];
    let Some(dead) = c
        .raw
        .victim
        .filter(|_| c.site == site && c.raw.kind == OffenceKind::Killed && at < lapses(&c.raw))
    else {
        return Vec::new();
    };
    let Ok(fact) = FactId::new(deed_key(&c.raw)) else {
        return Vec::new();
    };
    let known = |p: PersonId| {
        st.knowledge
            .belief(ActorId::Person(p), &fact, at)
            .is_some_and(|b| b.value == Value::Bool(true))
    };
    let others = st
        .people
        .living()
        .filter(|(k, p)| p.core.alive && *k != c.raw.actor && *k != dead && !c.grudged.contains(k))
        .map(|(k, _)| k);
    others
        .filter(|k| known(*k))
        .map(|k| (k, crate::kin::pair_bases(st, k, dead)))
        .filter(|(_, bases)| !bases.is_empty())
        .collect()
}

/// \[NEW\] \[unverified\] The kin of a killed person who know who did it bear him a grudge: half of their closeness to
/// the dead (at most one step of a tie, `TieConfig.max_step`). Once per kin and case, whenever they learn it: at
/// the scene, at the report or from a talk, also after the case is closed, within the term of limitation.
/// Grief is not here (`estate`).
fn kin_of_the_killed(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day_min: u32,
    at: Instant,
    out: &mut Vec<SimEvent>,
) {
    for i in 0..st.society.cases.len() {
        let new = new_mourners(st, i, site, at);
        let killer = st.society.cases[i].raw.actor;
        let Some(dead) = st.society.cases[i].raw.victim.filter(|_| !new.is_empty()) else {
            continue;
        };
        st.society.cases[i]
            .grudged
            .extend(new.iter().map(|(k, _)| *k));
        let left = 1.0 - atoned(st, or, &st.society.cases[i], code_of(st, site));
        bear_grudge(st, or, (dead, killer), &new, left, (day_min, at), out);
    }
}

/// \[NEW\] The grudge of the kin of `pair.0` against `pair.1` changes by so much of half their closeness to the dead: it grows
/// when they learn of the deed, and falls when the killer pays them.
fn bear_grudge(
    st: &mut WorldState,
    or: &WorldOracles,
    (dead, killer): (PersonId, PersonId),
    kin: &[(PersonId, Bases)],
    part: f64,
    (day_min, at): (u32, Instant),
    out: &mut Vec<SimEvent>,
) {
    let mut fx = Vec::new();
    for (k, bases) in kin {
        let now = at.minute().0;
        let ties = &or.mind.ties;
        let close = st
            .ties
            .value(*k, dead, TieAxis::Close, now, bases, day_min, ties);
        let half = f64::from(close.max(0) / 2).min(f64::from(ties.max_step));
        let delta = we_core::math::round_to(half * part, 0) as i8;
        if delta != 0 {
            fx.push(Effect::Tie {
                a: *k,
                b: killer,
                scale: TieScale::Grudge,
                delta,
            });
        }
    }
    if !fx.is_empty() {
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => out.extend(st.gap("sim.law.kin_grudge", e)),
        }
    }
}

/// Ends the custody of the prisoner of case `i` at `at`, unless another open case still holds him: the case
/// that ends last frees him. Returns whether he went free. The end stays on his record (`Captive.until`), so a
/// day judged later knows which hours he was held (`held_at`). He goes home from the guard house.
fn free(st: &mut WorldState, i: usize, at: Instant) -> bool {
    let actor = st.society.cases[i].raw.actor;
    if st
        .society
        .cases
        .iter()
        .enumerate()
        .any(|(j, c)| j != i && c.raw.actor == actor && c.held && !c.closed)
    {
        return false;
    }
    let Some(Ok(freed)) = st
        .society
        .captives
        .get(&actor)
        .cloned()
        .map(|c| release(c, "law", at))
    else {
        return false;
    };
    pass_custody(st, actor, at);
    st.society.captives.insert(actor, freed);
    // Out of the guard house. Who is in a scene leaves it by himself.
    if let Some((home, site)) = st
        .people
        .get(actor)
        .filter(|p| p.scene_held.is_none())
        .map(|p| (p.ext.home, p.core.site))
    {
        let to = home.unwrap_or_else(|| crate::hazards::place_id(st.seed, site, "street"));
        st.whereabouts
            .relocate(ActorId::Person(actor), to, None, at);
    }
    true
}

/// \[NEW\] (DECISIONS 66) The custody of a prisoner up to `at` goes by off screen; nothing for who is free. The NPC loop
/// leaves out who is in custody, so his personal clock stands at the arrest: he was fed and slept in prison, and
/// the clock and the needs go to `at` with him (`daily::pass_off_screen`). The clock of a person driven by a
/// controller on an Active site is his controller's. From when on he decides for himself (`PlanExt::acts_from`)
/// stays: he did so up to the arrest, and which hours he was held is on his record.
pub fn pass_custody(st: &mut WorldState, actor: PersonId, at: Instant) {
    let Some(p) = st.people.get(actor).filter(|_| in_custody(st, actor)) else {
        return;
    };
    let active = st
        .sites
        .get(p.core.site)
        .is_some_and(|s| s.lod >= we_core::sched::Lod::Active);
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
        let boss = Captor::Actor(ActorId::Person(PersonId(2)));
        let c = surrender(PersonId(1), boss, t);
        assert!(bind(c.clone()).is_err());
        let c = accept(boss, c, t).unwrap();
        let c = bind(disarm(c).unwrap()).unwrap();
        assert!(!can_fight(&c));
        let c = guard(c, &[PersonId(9), PersonId(3), PersonId(9)]).unwrap();
        assert_eq!(c.guarded_by, vec![PersonId(3), PersonId(9)]);
        let (before, end) = (Instant::at_minute(4), Instant::at_minute(9));
        assert_eq!(
            [before, t, end].map(|x| held_at(&c, x)),
            [false, true, true]
        );
        let c = escape(c, end).unwrap();
        assert_eq!(
            (c.state, c.ended_by.as_str()),
            (CaptiveState::Free, "escape")
        );
        assert!(can_fight(&c));
        assert_eq!(
            [before, t, end].map(|x| held_at(&c, x)),
            [false, true, false],
            "the record keeps the hours he was held"
        );
        assert!(
            !held_at(&surrender(PersonId(1), boss, t), t),
            "who only asks is not held"
        );
    }

    #[test]
    fn witnesses_from_percepts() {
        // w1 3.24 test: x actor, a saw, b heard voice, c heard noise, d nothing -> {a: Saw, b: Heard}.
        let mut m = BTreeMap::new();
        m.insert(
            PersonId(0),
            Percepts {
                saw: vec![7],
                heard: BTreeMap::new(),
            },
        );
        m.insert(
            PersonId(1),
            Percepts {
                saw: vec![7],
                heard: BTreeMap::new(),
            },
        );
        m.insert(
            PersonId(2),
            Percepts {
                saw: vec![],
                heard: [(7, Heard::Voice)].into(),
            },
        );
        m.insert(
            PersonId(3),
            Percepts {
                saw: vec![],
                heard: [(7, Heard::Noise)].into(),
            },
        );
        m.insert(PersonId(4), Percepts::default());
        let w = how_witnessed(7, PersonId(0), &m);
        assert_eq!(
            w,
            [
                (PersonId(1), Witnessed::Saw),
                (PersonId(2), Witnessed::Heard)
            ]
            .into()
        );
    }

    #[test]
    fn self_defence_is_no_offence() {
        let raw = RawCase {
            self_defence: true,
            ..RawCase::new(
                Instant::ZERO,
                OffenceKind::Struck,
                PersonId(1),
                Some(PersonId(2)),
                crate::tests::site_a(),
            )
        };
        assert!(!qualify(&raw));
        assert!(qualify(&RawCase {
            self_defence: false,
            ..raw.clone()
        }));
        // No witness and a dead victim: nobody tells, so the chain has no step even with a guard.
        let silent = RawCase {
            self_defence: false,
            victim_alive: false,
            ..raw
        };
        assert!(tellers(&silent, LawCode::default()).is_empty());
        let ctx = SettlementLaw {
            guard: 2,
            area_km2: Some(1.0),
            authority: None,
        };
        assert!(consequences(
            &silent,
            &tellers(&silent, LawCode::default()),
            &ctx,
            LawCode::default()
        )
        .is_empty());
        // Nor does a victim who lives and did not perceive it.
        let unseen = RawCase {
            victim_alive: true,
            victim_perceived: false,
            ..silent
        };
        assert!(tellers(&unseen, LawCode::default()).is_empty());
    }

    #[test]
    fn sentences_follow_the_culture_pack_by_code_and_severity() {
        let raw = |kind| {
            RawCase::new(
                Instant::ZERO,
                kind,
                PersonId(1),
                Some(PersonId(2)),
                crate::tests::site_a(),
            )
        };
        assert!(!qualify(&raw(OffenceKind::Lied)));
        assert!(!qualify(&RawCase {
            at_war_with_victim: true,
            ..raw(OffenceKind::Killed)
        }));
        assert_eq!(
            sentence_for(&raw(OffenceKind::Killed), LawCode::Codified),
            Some(Sentence::Death)
        );
        assert_eq!(
            sentence_for(&raw(OffenceKind::Tortured), LawCode::Codified),
            Some(Sentence::Prison)
        );
        assert_eq!(
            sentence_for(&raw(OffenceKind::Stole), LawCode::Codified),
            Some(Sentence::Fine)
        );
        assert_eq!(
            sentence_for(&raw(OffenceKind::Tortured), LawCode::Written),
            Some(Sentence::Fine)
        );
        assert_eq!(
            sentence_for(&raw(OffenceKind::Killed), LawCode::Custom),
            Some(Sentence::Fine)
        );
        assert_eq!(
            sentence_for(&raw(OffenceKind::Lied), LawCode::Custom),
            None,
            "no offence, no sentence"
        );
        assert_eq!(
            offence_of(&raw(OffenceKind::Trespassed), LawCode::Custom).map(|o| o.offence),
            Some("trespass".to_string())
        );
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
            let raw = RawCase::new(at, OffenceKind::Stole, me, Some(ids[0]), site_a());
            let steps = vec![LawStep {
                kind: LawStepKind::Guard,
                after: Some(Span::ZERO),
            }];
            st.society.cases.push(LawCase::new(n, raw, steps));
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
        for (deeds, freed) in [
            ([(fine, 0), (prison, 0)], 4),
            ([(prison, 0), (fine, 0)], 4),
            ([(prison, 0), (prison, 1)], 5),
            ([(prison, 1), (prison, 0)], 5),
        ] {
            let (mut st, ids) = world(51, &or);
            let me = ids[2];
            st.sites.get_mut(site_a()).expect("site").law_code = Some(LawCode::Codified);
            let (now, clock) = (st.now, st.clock_of(me));
            let today = clock.local(now).day.0;
            for (n, (kind, later)) in (1..).zip(deeds) {
                let raw = RawCase::new(now, kind, me, Some(ids[0]), site_a());
                let steps = vec![LawStep {
                    kind: LawStepKind::Rumor,
                    after: None,
                }];
                st.society.cases.push(LawCase {
                    held: true,
                    held_day: Some(LocalDay(today + later)),
                    ..LawCase::new(n, raw, steps)
                });
            }
            st.society.captives.insert(me, law_custody(me, now));
            let mut released = Vec::new();
            for d in 1..=6 {
                let day = LocalDay(today + d);
                let ev = step(&mut st, &or, site_a(), day, clock.day_start(day));
                released.extend(
                    ev.iter()
                        .filter(|e| matches!(e, SimEvent::Law { step, .. } if step == "released"))
                        .map(|_| d),
                );
                assert_eq!(
                    held_since(&st, me),
                    (d < freed).then_some(now),
                    "{deeds:?}: day {d}"
                );
            }
            assert_eq!(released, [freed], "{deeds:?}");
            assert!(st.society.cases.iter().all(|c| c.closed), "{deeds:?}");
        }
    }

    /// A term is given in standard days: a planet with half the day keeps a prisoner twice as many of its days.
    #[test]
    fn a_term_of_custody_is_counted_in_the_days_of_the_place() {
        assert_eq!(
            [720, 1440, 2880].map(|day_min| custody_days(30, day_min)),
            [60, 30, 15]
        );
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
        for (kind, midnights, control) in [
            (OffenceKind::Stole, 1, ControlKind::Npc),
            (OffenceKind::Tortured, 4, ControlKind::Npc),
            (OffenceKind::Tortured, 4, driver),
        ] {
            let (mut st, ids) = world(51, &or);
            let me = ids[2];
            for (_, p) in st.people.iter_mut() {
                p.core.dies = Instant::MAX;
            }
            st.set_control(me, control).expect("control");
            st.sites.get_mut(site_a()).expect("site").law_code = Some(LawCode::Codified);
            let (now, clock) = (st.now, st.clock_of(me));
            let raw = RawCase::new(now, kind, me, Some(ids[0]), site_a());
            let steps = vec![LawStep {
                kind: LawStepKind::Rumor,
                after: None,
            }];
            st.society.cases.push(LawCase {
                held: true,
                held_day: Some(clock.local(now).day),
                ..LawCase::new(1, raw, steps)
            });
            st.society.captives.insert(me, law_custody(me, now));
            let needs = |st: &WorldState| {
                let p = st.people.get(me).expect("me");
                [
                    p.ext.last_meal,
                    p.ext.last_drink,
                    p.ext.woke,
                    p.ext.last_wash,
                    p.ext.last_talk,
                ]
                .map(|m| p.plan.busy_until - m)
            };
            let hungry = needs(&st);
            let free_at = clock.day_start(LocalDay(clock.local(now).day.0 + midnights));
            let run = |st: &mut WorldState, until: Instant| {
                crate::daily::advance(st, &or, &mut NoExecutor, until).expect("advance")
            };
            let acts = |ev: &[SimEvent]| -> Vec<Instant> {
                ev.iter()
                    .filter_map(|e| match e {
                        SimEvent::Action { actor, start, .. } if *actor == ActorId::Person(me) => {
                            Some(*start)
                        }
                        _ => None,
                    })
                    .collect()
            };
            let ev = run(&mut st, free_at);
            assert!(
                !in_custody(&st, me) && st.society.cases[0].closed,
                "{kind:?}: released"
            );
            assert_eq!(
                acts(&ev),
                Vec::<Instant>::new(),
                "{kind:?}: nobody acts in custody"
            );
            let clock_at = st.people.get(me).expect("me").plan.busy_until;
            if control != ControlKind::Npc {
                assert_eq!(clock_at, now.minute().0, "the controller owns the clock");
                continue;
            }
            assert_eq!(clock_at, free_at.minute().0, "{kind:?}");
            assert_eq!(
                needs(&st),
                hungry,
                "{kind:?}: he was fed and slept in prison"
            );
            let starts = acts(&run(&mut st, free_at.saturating_add(Span::std_days(1))));
            assert!(!starts.is_empty(), "{kind:?}: he lives on");
            assert!(
                starts.iter().all(|t| *t >= free_at),
                "{kind:?}: {starts:?} before {free_at:?}"
            );
        }
    }

    // ---- the consequence at its end ----

    use crate::tests::{oracles, site_a, site_b, world};

    const CLOAK_LOST: we_core::id::ItemId = we_core::id::ItemId(987_654);

    /// The test world with one code at site A, which belongs to a country, and the local day of now.
    fn kit(or: &WorldOracles, code: LawCode) -> (WorldState, Vec<PersonId>, i64) {
        let (mut st, ids) = world(51, or);
        let s = st.sites.get_mut(site_a()).expect("site");
        s.law_code = Some(code);
        s.polity = Some(PolityId(1));
        let today = st.clock_of(ids[0]).local(st.now).day.0;
        (st, ids, today)
    }
    /// A person outside every household of the site.
    fn stranger(st: &mut WorldState, who: PersonId) {
        let p = st.people.get_mut(who).expect("person");
        (p.core.head, p.core.relation) = (None, None);
    }
    fn cash(st: &WorldState, who: PersonId) -> i64 {
        st.people.get(who).expect("person").econ.wallet.cash.0
    }
    fn set_cash(st: &mut WorldState, who: PersonId, coins: i64) {
        st.people.get_mut(who).expect("person").econ.wallet.cash = Money(coins);
    }
    fn due(kind: LawStepKind, after_min: i64) -> LawStep {
        LawStep {
            kind,
            after: Some(Span::minutes(after_min)),
        }
    }
    /// A case whose offender the guard of site A holds since today.
    fn held_case(st: &mut WorldState, raw: RawCase, today: i64) {
        let (me, now) = (raw.actor, st.now);
        st.society.cases.push(LawCase {
            held: true,
            held_day: Some(LocalDay(today)),
            ..LawCase::new(1, raw, Vec::new())
        });
        st.society.captives.insert(me, law_custody(me, now));
    }
    /// The step of site A at the start of local day `d`. Where `is_due` says no, the step changes nothing.
    fn midnight(st: &mut WorldState, or: &WorldOracles, d: i64) -> Vec<SimEvent> {
        let day = LocalDay(d);
        let who = st
            .people
            .iter()
            .find(|(_, p)| p.core.site == site_a())
            .map(|(id, _)| id)
            .expect("somebody at home");
        let at = st.clock_of(who).day_start(day);
        step_at(st, or, day, at)
    }
    fn step_at(
        st: &mut WorldState,
        or: &WorldOracles,
        day: LocalDay,
        at: Instant,
    ) -> Vec<SimEvent> {
        let (needed, before) = (is_due(st, site_a(), day, at), st.society.cases.clone());
        let ev = step(st, or, site_a(), day, at);
        if !needed {
            assert!(ev.is_empty(), "{day:?}: not due, but {ev:?}");
            assert_eq!(
                st.society.cases, before,
                "{day:?}: not due, but a case changed"
            );
        }
        ev
    }
    fn told(ev: &[SimEvent], word: &str) -> usize {
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Law { step, .. } if step == word))
            .count()
    }
    fn gap(ev: &[SimEvent], code: &str) -> bool {
        ev.iter()
            .any(|e| matches!(e, SimEvent::Gap { code: c } if c.starts_with(code)))
    }
    fn holds(st: &WorldState, who: PersonId, key: &str, at: Instant) -> Option<Value> {
        st.knowledge
            .belief(ActorId::Person(who), &FactId::new(key).expect("key"), at)
            .map(|b| b.value.clone())
    }

    /// DECISIONS 207: a case follows the wound. Who bleeds to death or dies of the sepsis of the wound was killed by its
    /// maker; who dies of something else was wounded.
    #[test]
    fn who_dies_of_the_wound_later_was_killed() {
        use we_body::types::{DeathCause as D, Wound};
        use we_contracts::scales::WoundKind;
        use we_core::scale::BodyPart;
        let mut or = oracles(true);
        or.cfg.death_penalty = Some(true);
        for (cause, sepsis, killed) in [
            (D::BloodLoss, false, true),
            (D::Wound, false, true),
            (D::Sepsis, true, true),
            (D::Sepsis, false, false),
            (D::Hypothermia, false, false),
        ] {
            for late in [false, true] {
                let what = format!("{cause:?}, sepsis {sepsis}, after the sentence {late}");
                let (mut st, ids, today) = kit(&or, LawCode::Codified);
                let (me, victim, witness, now) = (ids[2], ids[3], ids[4], st.now);
                stranger(&mut st, me);
                let raw = RawCase {
                    witnesses: vec![witness, me],
                    ..RawCase::new(now, OffenceKind::Wounded, me, Some(victim), site_a())
                };
                assert_eq!(record_offence(&mut st, raw), Some(0), "{what}");
                let id = WoundId(7);
                st.people
                    .get_mut(victim)
                    .and_then(|p| p.body.as_mut())
                    .expect("body")
                    .wounds
                    .push(Wound {
                        sepsis,
                        ..Wound::new(id, BodyPart::Chest, WoundKind::Cut, 3, 50.0, now)
                    });
                note_wound(&mut st, me, victim, id, now);
                note_wound(&mut st, me, victim, id, now);
                note_wound(&mut st, ids[0], victim, WoundId(8), now); // no offence of his: nobody's wound
                assert_eq!(st.society.raw[0].wounds, [id], "{what}");
                assert_eq!(
                    st.society.raw[0].witnesses,
                    [witness],
                    "{what}: the offender is no witness"
                );
                take_new(&mut st);
                st.society.cases[0].steps =
                    vec![due(LawStepKind::Report, 0), due(LawStepKind::Guard, 0)];
                step_at(&mut st, &or, LocalDay(today), now);
                assert!(st.society.cases[0].held, "{what}");
                if late {
                    midnight(&mut st, &or, today + 1);
                    assert_eq!(
                        st.society.cases[0].sentence,
                        Some(Sentence::Prison),
                        "{what}"
                    );
                }
                let vit = &mut st
                    .people
                    .get_mut(victim)
                    .and_then(|p| p.body.as_mut())
                    .expect("body")
                    .vit;
                (vit.alive, vit.death_cause) = (false, Some(cause.clone()));
                let ev = apply_deaths(&mut st, &or, &[(victim, "wound".to_string())], now);
                let turned = killed && !late;
                assert_eq!(told(&ev, "killed"), usize::from(turned), "{what}");
                let raw = st.society.raw[0].clone();
                assert_eq!(
                    (raw.kind, raw.victim_alive),
                    if turned {
                        (OffenceKind::Killed, false)
                    } else {
                        (OffenceKind::Wounded, true)
                    },
                    "{what}"
                );
                assert_eq!(
                    (raw.at, &raw),
                    (now, &st.society.cases[0].raw),
                    "{what}: the case and its deed are one"
                );
                midnight(&mut st, &or, today + if late { 2 } else { 1 });
                assert_eq!(
                    st.society.cases[0].sentence,
                    Some(if turned {
                        Sentence::Death
                    } else {
                        Sentence::Prison
                    }),
                    "{what}"
                );
                assert_eq!(st.people.get(me).expect("me").core.alive, !turned, "{what}");
                let at = st.clock_of(witness).day_start(LocalDay(today + 2));
                assert_eq!(
                    holds(&st, witness, &deed_key(&raw), at),
                    Some(Value::Bool(true)),
                    "{what}"
                );
            }
        }
    }

    /// The victim died before his scene was over: the raw case that comes after it is a killing at once, and once only.
    #[test]
    fn a_death_before_the_case_makes_one_killing() {
        use we_body::types::{DeathCause, Wound};
        let or = oracles(true);
        let (mut st, ids, _) = kit(&or, LawCode::Codified);
        let now = st.now;
        let b = st
            .people
            .get_mut(ids[3])
            .and_then(|p| p.body.as_mut())
            .expect("body");
        b.wounds.push(Wound::new(
            WoundId(7),
            we_core::scale::BodyPart::Chest,
            we_contracts::scales::WoundKind::Cut,
            4,
            90.0,
            now,
        ));
        (b.vit.alive, b.vit.death_cause) = (false, Some(DeathCause::BloodLoss));
        apply_deaths(&mut st, &or, &[(ids[3], "wound".to_string())], now);
        let raw = RawCase {
            wounds: vec![WoundId(7)],
            witnesses: vec![ids[4]],
            ..RawCase::new(now, OffenceKind::Wounded, ids[2], Some(ids[3]), site_a())
        };
        record_offence(&mut st, raw);
        assert_eq!(
            st.society.raw.iter().map(|r| r.kind).collect::<Vec<_>>(),
            [OffenceKind::Killed]
        );
        assert_eq!(requalify(&mut st, ids[3]), Vec::<SimEvent>::new());
    }

    /// One theft told thing by thing, or by two families, is one deed with all its things.
    #[test]
    fn one_theft_is_one_case() {
        let or = oracles(true);
        let (mut st, ids, _) = kit(&or, LawCode::Codified);
        let theft = |taken| RawCase {
            taken,
            ..RawCase::new(
                Instant::at_minute(10_000),
                OffenceKind::Stole,
                ids[2],
                Some(ids[3]),
                site_a(),
            )
        };
        let (coins, cloak) = (Taken::Money(Money(5)), Taken::Item(CLOAK_LOST));
        assert_eq!(record_offence(&mut st, theft(vec![coins.clone()])), Some(0));
        take_new(&mut st);
        assert_eq!(record_offence(&mut st, theft(vec![cloak.clone()])), Some(0));
        assert_eq!(record_offence(&mut st, theft(vec![cloak.clone()])), Some(0));
        assert_eq!(st.society.raw[0].taken, [coins, cloak]);
        assert_eq!(st.society.cases[0].raw, st.society.raw[0]);
        assert!(take_new(&mut st).is_empty());
        assert_eq!(
            record_offence(&mut st, theft(Vec::new())),
            Some(1),
            "a deed that took nothing is its own"
        );
    }

    #[test]
    fn the_case_stays_where_the_deed_was() {
        let or = oracles(true);
        let (mut st, ids, today) = kit(&or, LawCode::Custom);
        let (me, now) = (ids[2], st.now);
        let b = st.sites.get_mut(site_b()).expect("site");
        (b.law_code, b.polity) = (Some(LawCode::Codified), Some(PolityId(2)));
        record_offence(
            &mut st,
            RawCase::new(now, OffenceKind::Stole, me, Some(ids[0]), site_a()),
        );
        st.people.get_mut(me).expect("me").core.site = site_b();
        take_new(&mut st);
        assert_eq!(st.society.cases[0].site, site_a());
        st.society.cases[0].steps = vec![due(LawStepKind::Guard, 0)];
        for s in [site_a(), site_b()] {
            step(
                &mut st,
                &or,
                s,
                LocalDay(today + 1),
                now.saturating_add(Span::std_days(1)),
            );
        }
        assert!(!in_custody(&st, me) && !st.society.cases[0].held && !st.society.cases[0].closed);
    }

    /// Whom no guard of the law can reach stays wanted: he is taken when he comes back, or by the guards of another
    /// settlement of the state once word has reached them, or the deed lapses.
    #[test]
    fn a_wanted_man_is_taken_when_he_returns() {
        let or = oracles(true);
        let start = |polity: u32, guard: u32| {
            let (mut st, ids, today) = kit(&or, LawCode::Codified);
            let b = st.sites.get_mut(site_b()).expect("site");
            (b.lat, b.lon) = (45.0, 11.0);
            b.polity = Some(PolityId(polity));
            b.polity_now = Some(polity_now(PolityId(polity), guard));
            let (me, now) = (ids[2], st.now);
            stranger(&mut st, me);
            let raw = RawCase::new(now, OffenceKind::Tortured, me, Some(ids[0]), site_a());
            st.society
                .cases
                .push(LawCase::new(1, raw, vec![due(LawStepKind::Guard, 10)]));
            st.people.get_mut(me).expect("me").core.site = site_b();
            (st, me, today)
        };
        for (polity, guard) in [(2, 4), (1, 0)] {
            let (mut st, me, today) = start(polity, guard);
            for d in 1..5 {
                midnight(&mut st, &or, today + d);
                let c = &st.society.cases[0];
                assert!(
                    !c.held && !c.closed && !c.done.contains(&LawStepKind::Guard),
                    "country {polity}, {guard} guards, day {d}"
                );
            }
            st.people.get_mut(me).expect("me").core.site = site_a();
            midnight(&mut st, &or, today + 5);
            assert_eq!(st.society.cases[0].held_day, Some(LocalDay(today + 5)));
            assert_eq!(st.society.cases[0].sentence, None);
            midnight(&mut st, &or, today + 6);
            assert_eq!(st.society.cases[0].sentence, Some(Sentence::Prison));
        }
        // The same state with guards there: they have to hear of it first.
        let (mut st, me, today) = start(1, 4);
        let word = crate::action::word_minutes(&st, &or, site_a(), site_b()).expect("a way");
        assert!(word > 0);
        let heard = st.now.saturating_add(Span::minutes(9 + word));
        step_at(&mut st, &or, LocalDay(today + 1), heard);
        assert!(!st.society.cases[0].held, "word is still on its way");
        step_at(
            &mut st,
            &or,
            LocalDay(today + 1),
            heard.saturating_add(Span::minutes(1)),
        );
        assert!(st.society.cases[0].held);
        assert_eq!(
            st.whereabouts.bound_for(ActorId::Person(me)),
            Some(guard_place(st.seed, site_b())),
            "he is held where he was found"
        );
        // A year and a day.
        let (mut st, me, today) = start(2, 4);
        assert_eq!(
            told(&midnight(&mut st, &or, today + LIMITATION_DAYS), "lapsed"),
            0
        );
        assert_eq!(
            told(
                &midnight(&mut st, &or, today + LIMITATION_DAYS + 1),
                "lapsed"
            ),
            1
        );
        assert!(st.society.cases[0].closed);
        st.people.get_mut(me).expect("me").core.site = site_a();
        midnight(&mut st, &or, today + LIMITATION_DAYS + 2);
        assert!(!in_custody(&st, me));
    }

    /// What a site knows of a country at peace.
    fn polity_now(polity: PolityId, guard: u32) -> crate::polity::PolityNow {
        crate::polity::PolityNow {
            year: 0,
            polity,
            wars: Default::default(),
            allies: Default::default(),
            army: 0,
            conscription: we_contracts::world_acts::LevyWay::Levy,
            guard,
            since: Default::default(),
            food_months: None,
            state: None,
            war_year: None,
        }
    }

    /// The guard cannot take a man out of a scene, nor on the road; the step waits for him.
    #[test]
    fn the_guard_waits_for_the_end_of_a_scene_and_brings_him_to_the_guard_house() {
        let or = oracles(true);
        let (mut st, ids, today) = kit(&or, LawCode::Codified);
        let (me, now, home) = (ids[2], st.now, PlaceId(900));
        stranger(&mut st, me);
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(home);
        (p.scene_held, p.held_since) = (Some(we_core::id::SceneId(1)), Some(now));
        let raw = RawCase::new(now, OffenceKind::Stole, me, Some(ids[0]), site_a());
        st.society
            .cases
            .push(LawCase::new(1, raw, vec![due(LawStepKind::Guard, 0)]));
        midnight(&mut st, &or, today + 1);
        assert!(!in_custody(&st, me) && st.society.cases[0].done.is_empty());
        let p = st.people.get_mut(me).expect("me");
        (p.scene_held, p.held_since) = (None, None);
        midnight(&mut st, &or, today + 2);
        let at = |st: &WorldState| st.whereabouts.bound_for(ActorId::Person(me));
        assert_eq!(
            (in_custody(&st, me), at(&st)),
            (true, Some(guard_place(st.seed, site_a())))
        );
        let held = CustodyView {
            offences: vec![OffenceKind::Stole],
            sentence: None,
            days_left: None,
        };
        assert_eq!(custody_of(&st, me, LocalDay(today + 2)), Some(held.clone()));
        // Nobody decided the share of a fine: he sits it out, and is told so.
        midnight(&mut st, &or, today + 3);
        let term = u32::try_from(custody_days(or.cfg.prison_days.max(1), 1440)).expect("days");
        assert_eq!(
            custody_of(&st, me, LocalDay(today + 3)),
            Some(CustodyView {
                sentence: Some(SentenceKind::Prison),
                days_left: Some(term),
                ..held
            })
        );
        midnight(&mut st, &or, today + 3 + i64::from(term));
        assert_eq!(
            (custody_of(&st, me, LocalDay(today)), at(&st)),
            (None, Some(home)),
            "free, he goes home"
        );
    }

    /// The guard takes over the prisoner of a private man, with the hours he has sat; a second arrest changes nothing.
    #[test]
    fn an_arrest_takes_over_a_private_captive() {
        let or = oracles(true);
        let (mut st, ids, _) = kit(&or, LawCode::Codified);
        let (me, now) = (ids[2], st.now);
        let boss = Captor::Actor(ActorId::Person(ids[0]));
        let rec = guard(
            bind(accept(boss, surrender(me, boss, now), now).unwrap()).unwrap(),
            &[ids[3]],
        )
        .unwrap();
        keep_captive(&mut st, rec.clone());
        assert_eq!(st.society.captives.get(&me), Some(&rec));
        assert_eq!(
            custody_of(&st, me, LocalDay(0)),
            Some(CustodyView {
                offences: Vec::new(),
                sentence: None,
                days_left: None
            })
        );
        let later = now.saturating_add(Span::minutes(5));
        arrest(&mut st, &or, me, later);
        let law = Captive {
            captor: Captor::Law,
            bound: false,
            guarded_by: Vec::new(),
            ..rec.clone()
        };
        assert_eq!(st.society.captives.get(&me), Some(&law));
        arrest(&mut st, &or, me, later.saturating_add(Span::minutes(5)));
        keep_captive(&mut st, escape(rec, later).unwrap()); // no scene frees a prisoner of the law
        assert_eq!(st.society.captives.get(&me), Some(&law));
    }

    /// The court gives back the thing, the goods or the price before anybody takes a share of the purse.
    #[test]
    fn the_sentence_gives_back_what_was_taken() {
        use we_contracts::keys::SpecKey;
        use we_contracts::scales::{ItemKind, ItemSize};
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        // Food goes by weight (Taken::Food); a counted good is soap.
        let food = GoodId::new("soap").expect("good");
        let price = {
            let (st, _, _) = kit(&or, LawCode::Codified);
            let p = crate::prices::site_prices(&st, &or, site_a(), st.now).expect("prices");
            we_mind::person::money::unit_price(&food, p)
                .expect("price")
                .0
        };
        assert!(price > 0);
        let two = Taken::Good {
            good: food.clone(),
            count: 2,
        };
        let cut = |left: i64| left - left / 10;
        // (taken, coins and soap of the thief, coins of both after, soap of the victim after, debt)
        let rows = [
            (Taken::Item(we_core::id::ItemId(0)), 1000, 0, 900, 300, 0, 0),
            (Taken::Money(Money(200)), 1000, 0, 720, 500, 0, 0),
            (Taken::Money(Money(200)), 50, 0, 0, 350, 0, 150),
            (two.clone(), 1000, 2, 900, 300, 2, 0),
            (two, 1000, 0, cut(1000 - 2 * price), 300 + 2 * price, 0, 0),
            (Taken::Item(CLOAK_LOST), 1000, 0, 900, 300, 0, 0),
        ];
        for (n, (taken, coins, stock, thief_after, victim_after, food_after, debt)) in
            rows.into_iter().enumerate()
        {
            let (mut st, ids, today) = kit(&or, LawCode::Codified);
            let (me, victim, now, home) = (ids[2], ids[3], st.now, PlaceId(900));
            for (who, coins, stock) in [(me, coins, stock), (victim, 300, 0)] {
                stranger(&mut st, who);
                set_cash(&mut st, who, coins);
                let p = st.people.get_mut(who).expect("person");
                p.econ.stock.0.clear();
                if stock > 0 {
                    p.econ.stock.0.insert(food.clone(), stock);
                }
            }
            st.people.get_mut(victim).expect("victim").ext.home = Some(home);
            let in_bag = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: ActorId::Person(me),
            };
            let cloak = st.items.create(
                &mut st.ids,
                ItemKind::Misc,
                SpecKey::new("keepsake").expect("key"),
                0.4,
                ItemSize::Small,
                in_bag,
                Some(ActorId::Person(victim)),
            );
            let taken = if n == 0 { Taken::Item(cloak) } else { taken };
            let raw = RawCase {
                taken: vec![taken],
                ..RawCase::new(now, OffenceKind::Stole, me, Some(victim), site_a())
            };
            held_case(&mut st, raw, today);
            let ev = midnight(&mut st, &or, today + 1);
            assert_eq!(
                (cash(&st, me), cash(&st, victim)),
                (thief_after, victim_after),
                "row {n}"
            );
            assert_eq!(
                st.people
                    .get(victim)
                    .expect("victim")
                    .econ
                    .stock
                    .count(&food),
                food_after,
                "row {n}"
            );
            assert_eq!(gap(&ev, "sim.law.thing_without_price"), n == 5, "row {n}");
            let owed: Vec<_> = st
                .obligations
                .items
                .values()
                .map(|o| (o.debtor, o.creditor, o.amount))
                .collect();
            assert_eq!(
                owed,
                if debt > 0 {
                    vec![(me, victim, debt)]
                } else {
                    Vec::new()
                },
                "row {n}"
            );
            let it = st.items.get(cloak).expect("cloak");
            assert_eq!(it.owner, Some(ActorId::Person(victim)), "row {n}");
            assert_eq!(
                matches!(&it.at, ItemAt::Place { holder, .. } if *holder == home),
                n == 0,
                "row {n}: {:?}",
                it.at
            );
            assert!(
                st.society.cases[0].closed && !in_custody(&st, me),
                "row {n}"
            );
        }
    }

    /// Without a guard nobody comes, but the deed is known to who perceived it, and the case ends.
    #[test]
    fn without_a_guard_the_deed_is_known_and_the_case_ends() {
        let or = oracles(true);
        let (mut st, ids, today) = kit(&or, LawCode::Codified);
        let (me, now) = (ids[2], st.now);
        let raw = RawCase {
            witnesses: vec![ids[4]],
            ..RawCase::new(now, OffenceKind::Wounded, me, Some(ids[3]), site_a())
        };
        let key = deed_key(&raw);
        st.society.cases.push(LawCase::new(
            1,
            raw,
            vec![due(LawStepKind::Report, 0), due(LawStepKind::Rumor, 0)],
        ));
        step_at(&mut st, &or, LocalDay(today), now);
        for (who, knows) in [(ids[3], true), (ids[4], true), (ids[0], false)] {
            assert_eq!(
                holds(&st, who, &key, now),
                knows.then_some(Value::Bool(true)),
                "{who:?}"
            );
        }
        let source = st
            .knowledge
            .belief(
                ActorId::Person(ids[4]),
                &FactId::new(&key).expect("key"),
                now,
            )
            .map(|b| b.record.source);
        assert_eq!(source, Some(MemorySource::Seen));
        assert!(st.society.cases[0].closed && !in_custody(&st, me));
        assert!(!is_due(
            &st,
            site_a(),
            LocalDay(today + 1),
            now.saturating_add(Span::std_days(1))
        ));
    }

    /// The accused lives through his case, and his household hears of it.
    #[test]
    fn the_household_hears_what_the_law_does() {
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        let (mut st, ids, today) = kit(&or, LawCode::Codified);
        let (me, mother, now) = (ids[0], ids[1], st.now);
        let raw = RawCase::new(now, OffenceKind::Stole, me, Some(ids[2]), site_a());
        let (deed, custody, law) = (
            deed_key(&raw),
            custody_key(me),
            format!("about.{}.law.stole", slug(me)),
        );
        st.society
            .cases
            .push(LawCase::new(1, raw, vec![due(LawStepKind::Guard, 0)]));
        step_at(&mut st, &or, LocalDay(today), now);
        let next = st.clock_of(me).day_start(LocalDay(today + 1));
        for who in [me, mother] {
            assert_eq!(holds(&st, who, &deed, now), Some(Value::Bool(true)));
            assert_eq!(holds(&st, who, &custody, now), Some(Value::text("held")));
        }
        midnight(&mut st, &or, today + 1);
        for who in [me, mother] {
            assert_eq!(holds(&st, who, &law, next), Some(Value::text("fine")));
            assert_eq!(holds(&st, who, &custody, next), Some(Value::text("free")));
        }
    }

    /// The kin who know who did it bear a grudge, once, whenever they learn it; under custom law the court awards the
    /// wergild to the next of kin and the killer lives.
    #[test]
    fn the_kin_bear_a_grudge_and_the_court_awards_a_wergild() {
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        for late in [false, true] {
            let (mut st, ids, today) = kit(&or, LawCode::Custom);
            let (son, dead, me, witness, now) = (ids[0], ids[1], ids[2], ids[4], st.now);
            stranger(&mut st, me);
            st.people.get_mut(son).expect("son").core.mother = Some(dead);
            let raw = RawCase {
                victim_alive: false,
                victim_perceived: false,
                witnesses: vec![witness],
                ..RawCase::new(now, OffenceKind::Killed, me, Some(dead), site_a())
            };
            let key = FactId::new(deed_key(&raw)).expect("key");
            st.society.cases.push(LawCase::new(
                1,
                raw,
                vec![due(LawStepKind::Report, 0), due(LawStepKind::Guard, 0)],
            ));
            apply_deaths(&mut st, &or, &[(dead, "wound".to_string())], now);
            set_cash(&mut st, me, 1000);
            set_cash(&mut st, son, 0);
            let tie = |st: &WorldState, a, b, axis, at: Instant| {
                st.ties.value(
                    a,
                    b,
                    axis,
                    at.minute().0,
                    &crate::kin::pair_bases(st, a, b),
                    1440,
                    &or.mind.ties,
                )
            };
            let grudge = |st: &WorldState, who, at| tie(st, who, me, TieAxis::Grudge, at);
            let cold = (grudge(&st, son, now), grudge(&st, witness, now));
            step_at(&mut st, &or, LocalDay(today), now);
            assert!(st.society.cases[0].held);
            assert_eq!(
                (grudge(&st, son, now), grudge(&st, witness, now)),
                cold,
                "he does not know yet, and the witness is no kin"
            );
            let clock = st.clock_of(son);
            let (tomorrow, after) = (
                clock.day_start(LocalDay(today + 1)),
                clock.day_start(LocalDay(today + 2)),
            );
            let at = if late { after } else { now };
            if late {
                midnight(&mut st, &or, today + 1);
                assert!(st.society.cases[0].closed);
            }
            st.knowledge
                .learn(ActorId::Person(son), Learn::new(key, Value::Bool(true), at))
                .expect("learn");
            let day = LocalDay(if late { today + 2 } else { today });
            assert!(
                is_due(&st, site_a(), day, at),
                "the news alone makes the step due"
            );
            let (before, close) = (
                grudge(&st, son, at),
                tie(&st, son, dead, TieAxis::Close, at),
            );
            assert!(close > 1, "{close}");
            step_at(&mut st, &or, day, at);
            let want = before + (close / 2).min(30);
            assert_eq!(grudge(&st, son, at), want, "late {late}");
            step_at(&mut st, &or, day, at);
            assert_eq!(grudge(&st, son, at), want, "late {late}: once");
            if !late {
                midnight(&mut st, &or, today + 1);
            }
            assert_eq!(st.society.cases[0].sentence, Some(Sentence::Fine));
            assert_eq!(
                (cash(&st, me), cash(&st, son)),
                (900, 100),
                "the wergild goes to the next of kin"
            );
            assert!(st.people.get(me).expect("me").core.alive && !in_custody(&st, me));
            assert!(held_at(st.society.captives.get(&me).expect("record"), now) && tomorrow > now);
        }
    }

    /// A surrender to somebody does not end the custody of the law, and the sentence runs its days.
    #[test]
    fn a_surrender_does_not_end_a_sentence() {
        let mut or = oracles(true);
        or.cfg.prison_days = 3;
        let (mut st, ids, today) = kit(&or, LawCode::Codified);
        let (me, now) = (ids[2], st.now);
        held_case(
            &mut st,
            RawCase::new(now, OffenceKind::Tortured, me, Some(ids[0]), site_a()),
            today,
        );
        let fx = [Effect::Surrender {
            who: ActorId::Person(me),
            to: ActorId::Person(ids[0]),
        }];
        apply_effects(&mut st, &or, &fx, None, now).expect("surrender");
        assert_eq!(held_since(&st, me), Some(now));
        for d in 1..=4 {
            let ev = midnight(&mut st, &or, today + d);
            assert_eq!(told(&ev, "released"), usize::from(d == 4), "day {d}");
            assert_eq!(in_custody(&st, me), d < 4, "day {d}");
            assert_eq!(
                st.society.cases[0].release_day,
                Some(LocalDay(today + 4)),
                "day {d}"
            );
        }
    }

    /// A private captive nobody keeps over the night is free, the same in and out of focus.
    #[test]
    fn a_captivity_ends_when_nobody_keeps_the_captive() {
        use we_core::sched::Lod;
        let or = oracles(true);
        #[derive(Copy, Clone, Debug, PartialEq)]
        enum Boss {
            Home,
            Elsewhere,
            Dead,
            Prisoner,
        }
        for lod in [Lod::Active, Lod::Background] {
            for (boss, ended) in [
                (Boss::Home, None),
                (Boss::Elsewhere, Some("escape")),
                (Boss::Dead, Some("release:captor_dead")),
                (Boss::Prisoner, Some("escape")),
            ] {
                let what = format!("{lod:?}, {boss:?}");
                let (mut st, ids, today) = kit(&or, LawCode::Codified);
                st.set_site_lod(site_a(), lod).expect("lod");
                let (me, captor, now, cell) = (ids[2], ids[0], st.now, PlaceId(900));
                st.whereabouts
                    .relocate(ActorId::Person(me), cell, None, now);
                let by = Captor::Actor(ActorId::Person(captor));
                keep_captive(
                    &mut st,
                    bind(accept(by, surrender(me, by, now), now).unwrap()).unwrap(),
                );
                let p = st.people.get_mut(captor).expect("captor");
                p.ext.home = Some(if boss == Boss::Elsewhere {
                    PlaceId(901)
                } else {
                    cell
                });
                p.core.alive = boss != Boss::Dead;
                if boss == Boss::Prisoner {
                    st.society.captives.insert(captor, law_custody(captor, now));
                }
                // Somebody else asked to surrender, and nobody took him.
                st.society
                    .captives
                    .insert(ids[3], surrender(ids[3], by, now));
                let clock = st.clock_of(me);
                let at = clock.day_start(LocalDay(today + 1));
                let ev = end_captivities(&mut st, site_a(), at);
                let want: Vec<SimEvent> = ended
                    .iter()
                    .map(|by| SimEvent::CaptivityEnded {
                        who: me,
                        by: by.to_string(),
                    })
                    .collect();
                assert_eq!(ev, want, "{what}");
                assert_eq!(in_custody(&st, me), ended.is_none(), "{what}");
                assert_eq!(
                    st.society.captives.get(&me).expect("record").until,
                    ended.map(|_| at),
                    "{what}"
                );
                assert!(
                    !st.society.captives.contains_key(&ids[3]),
                    "{what}: the surrender lapsed"
                );
                if ended.is_some() {
                    assert_eq!(
                        st.people.get(me).expect("me").plan.busy_until,
                        at.minute().0,
                        "{what}"
                    );
                }
                assert!(
                    end_captivities(&mut st, site_a(), clock.day_start(LocalDay(today + 2)))
                        .is_empty(),
                    "{what}"
                );
            }
        }
    }

    #[test]
    fn the_dead_are_not_tried() {
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        for report in [false, true] {
            let (mut st, ids, today) = kit(&or, LawCode::Codified);
            let (me, now) = (ids[2], st.now);
            held_case(
                &mut st,
                RawCase::new(now, OffenceKind::Stole, me, Some(ids[0]), site_a()),
                today,
            );
            if report {
                st.society.cases[0].steps = vec![due(LawStepKind::Report, 1440)];
            }
            apply_deaths(&mut st, &or, &[(me, "illness".to_string())], now);
            let ev = midnight(&mut st, &or, today + 1);
            let c = &st.society.cases[0];
            assert_eq!(
                (c.closed, c.held, c.sentence, c.fine),
                (!report, false, None, None)
            );
            assert!(!st.society.captives.contains_key(&me));
            assert_eq!(told(&ev, "released"), 0);
            if report {
                let ev = midnight(&mut st, &or, today + 2);
                assert_eq!(told(&ev, "report"), 1);
                assert!(st.society.cases[0].closed);
            }
        }
    }

    #[test]
    fn a_fine_without_a_share_ends() {
        let mut or = oracles(true);
        (or.cfg.fine_permille, or.cfg.prison_days) = (None, 3);
        let (mut st, ids, today) = kit(&or, LawCode::Codified);
        let (me, now) = (ids[2], st.now);
        set_cash(&mut st, me, 1000);
        held_case(
            &mut st,
            RawCase::new(now, OffenceKind::Trespassed, me, Some(ids[0]), site_a()),
            today,
        );
        for d in 1..=4 {
            let ev = midnight(&mut st, &or, today + d);
            assert_eq!(gap(&ev, "sim.law.fine_share_undecided"), d == 1, "day {d}");
            assert_eq!(told(&ev, "released"), usize::from(d == 4), "day {d}");
            let c = &st.society.cases[0];
            assert_eq!(
                (c.sentence, c.release_day, c.closed),
                (Some(Sentence::Prison), Some(LocalDay(today + 4)), d == 4),
                "day {d}"
            );
            assert_eq!(
                (in_custody(&st, me), cash(&st, me)),
                (d < 4, 1000),
                "day {d}"
            );
        }
    }

    /// A fine is the country's: it is booked for its treasury. What a private person gets is not.
    #[test]
    fn a_fine_is_booked_for_the_country() {
        let mut or = oracles(true);
        or.cfg.fine_permille = Some(100);
        for (code, kind, booked) in [
            (LawCode::Codified, OffenceKind::Stole, true),
            (LawCode::Custom, OffenceKind::Wounded, false),
        ] {
            let (mut st, ids, today) = kit(&or, code);
            let me = ids[2];
            stranger(&mut st, me);
            set_cash(&mut st, me, 100_000);
            set_cash(&mut st, ids[3], 0);
            let raw = RawCase::new(st.now, kind, me, Some(ids[3]), site_a());
            held_case(&mut st, raw, today);
            midnight(&mut st, &or, today + 1);
            assert_eq!(st.society.cases[0].fine, Some(Money(10_000)), "{kind:?}");
            assert_eq!(
                cash(&st, ids[3]),
                if booked { 0 } else { 10_000 },
                "{kind:?}"
            );
            let fines = st
                .society
                .outside
                .values()
                .any(|y| y.fines_milli.get(&PolityId(1)).is_some_and(|f| *f > 0));
            assert_eq!(fines, booked, "{kind:?}");
        }
    }

    /// deeds-change-ties: who perceived the deed turns against its maker; who did not only feels the blow.
    #[test]
    fn a_deed_is_felt_by_who_perceived_it() {
        let or = oracles(true);
        for (kind, known) in [
            (OffenceKind::Struck, true),
            (OffenceKind::Struck, false),
            (OffenceKind::Stole, true),
            (OffenceKind::Stole, false),
        ] {
            let (mut st, ids, _) = kit(&or, LawCode::Codified);
            let (me, victim, witness, other, now) = (ids[2], ids[3], ids[4], ids[0], st.now);
            let raw = RawCase {
                victim_perceived: known,
                witnesses: vec![witness],
                ..RawCase::new(now, kind, me, Some(victim), site_a())
            };
            let row = |st: &WorldState, who| st.ties.get(who, me).cloned();
            let old = [victim, witness, other].map(|w| row(&st, w));
            feel_deeds(&mut st, &or, &[raw], None);
            let new = [victim, witness, other].map(|w| row(&st, w));
            assert_eq!(
                new[0] != old[0],
                known,
                "{kind:?}, known {known}: the victim"
            );
            assert_ne!(new[1], old[1], "{kind:?}: the witness");
            assert_eq!(new[2], old[2], "{kind:?}: who was not there");
        }
        // Self-defence and a lie are no deeds of this table.
        let (mut st, ids, _) = kit(&or, LawCode::Codified);
        let raw = |kind| {
            RawCase::new(
                Instant::at_minute(10_000),
                kind,
                ids[2],
                Some(ids[3]),
                site_a(),
            )
        };
        let none = [
            RawCase {
                self_defence: true,
                ..raw(OffenceKind::Struck)
            },
            raw(OffenceKind::Lied),
        ];
        assert_eq!(
            feel_deeds(&mut st, &or, &none, None),
            Vec::<SimEvent>::new()
        );
    }
}
