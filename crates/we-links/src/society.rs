//! Society in the scene (w2 3.10, link_society): orders and morale words (order, hearten, hold, charge,
//! incite, intimidate), the kin terms of the cast (read only by the query `social::address_form`, which
//! no part of the running world asks yet: OPEN in requests/we-links.md), captives, and at the end the
//! engagement tally and the law cases.

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::{ActionDecl, Engagement, LawCase, Link, LinkWorld};
use crate::scene::{ActionResult, Intent, Moves, Scene, SceneActor, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, OffenceKind};
use we_contracts::scales::{FearState, Feel, FightStatus, Posture};
use we_core::id::ActorId;


/// State of a captive.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptiveState {
    Accepted,
    Disarmed,
    Bound,
    Guarded,
}

/// A captive held by a captor. 'state' is the last step taken; what was done to the captive is
/// kept in separate flags (a guard set after a bind keeps the bonds, w2 2.9 "bound, disarmed,
/// guarded_by").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Captive {
    pub captor: ActorId,
    pub state: CaptiveState,
    pub since_min: i64,
    #[serde(default)]
    pub bound: bool,
    #[serde(default)]
    pub disarmed: bool,
    /// Who guards the captive (None = unguarded).
    #[serde(default)]
    pub guarded_by: Option<ActorId>,
}

impl Captive {
    /// Bound now (the flag, or a record saved before the flags whose last step was the bind).
    pub fn is_bound(&self) -> bool {
        self.bound || self.state == CaptiveState::Bound
    }
}

/// Holds its ground on a hold order (w2 3.9): a holder that is not panicking does not flee.
pub fn holds_ground(s: &Scene, a: ActorId) -> bool {
    s.society.holding.get(&a) == Some(&true) && s.actor(a).is_some_and(|x| x.fear != FearState::Panic)
}

/// \[NEW\] Code of the fight row of a holder whose chosen flight was refused (w2 3.9): a failure of
/// his own move (w3 3.12.1 MOVE_FAIL_OWN).
pub const HOLDS_GROUND: &str = "holds_ground";

/// The flights a fight moment refused because the fighter holds his ground: one failure row per
/// fighter who chose to flee, private to him, so that the world tells him that he stood and why. The
/// rows are for the end of the moment's fight rows: the forced phase (w3 3.12.1) is read from their
/// head. A holder the fight itself made flee this moment (its own panic) did run and has no row.
/// Called by the fight link, on the state in which `fight::fight_moves` dropped the move.
pub fn refused_flights(s: &Scene, moves: &Moves, events: &[we_contracts::fight::FightEvent]) -> Vec<SceneEvent> {
    let Some(f) = s.fight.as_ref() else { return vec![] };
    let driven = |a: ActorId| events.iter().any(|e| e.code.as_str() == "forced" && e.actor == Some(a) && e.data.get().get("verb").and_then(|v| v.as_str()) == Some("flee"));
    moves
        .iter()
        .filter(|(a, m)| m.fight.as_deref() == Some("flee") && f.sides.contains_key(*a) && holds_ground(s, **a) && !driven(**a))
        .map(|(a, _)| SceneEvent::new(SceneEventKind::Fight { code: HOLDS_GROUND.into(), forced: false, weapon: None, part: None, cause: None }, Some(*a), s.moment).private())
        .collect()
}

/// The tie event "spared" of a captive towards the captor (w2 3.9: accept and release): a debt of
/// gratitude, +1 on the debt scale \[NEW\] scale and size. Persons only.
fn spared(s: &mut Scene, captive: ActorId, captor: ActorId) {
    if let (Some(a), Some(b)) = (captive.person(), captor.person()) {
        if a != b {
            s.effects.push(Effect::Tie { a, b, scale: we_contracts::scales::TieScale::Debt, delta: 1 });
        }
    }
}

/// Society store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SocietyScene {
    pub cases: Vec<LawCase>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub captives: BTreeMap<ActorId, Captive>,
    /// Orders given this scene (w2 2.9).
    pub order_log: Vec<crate::social::OrderRec>,
    /// Social profiles of the cast.
    #[serde(with = "we_contracts::validate::pairs")]
    pub prof: BTreeMap<ActorId, crate::social::SocialProfile>,
    /// Side specs (signs) and relations of the scene.
    pub specs: Vec<we_contracts::social::SideSpec>,
    pub relations: Vec<we_contracts::social::SideRelation>,
    /// Side guesses: (observer, other) -> guess; and who was perceived at all.
    #[serde(with = "we_contracts::validate::pairs")]
    pub guess: BTreeMap<(ActorId, ActorId), crate::social::SideGuess>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub seen: BTreeMap<ActorId, std::collections::BTreeSet<ActorId>>,
    /// Fear shift points per person from addresses (0..100 scale, negative = heartened).
    #[serde(with = "we_contracts::validate::pairs")]
    pub fear: BTreeMap<ActorId, f64>,
    /// Refused addresses: (speaker, hearer, kind) -> how often this hearer refused this kind of
    /// address from this speaker (repeated addresses wear out). A refusal belongs to one topic and
    /// one speaker (p6 3.16), so other kinds and other speakers start from 0. No entry = no refusal.
    #[serde(with = "we_contracts::validate::pairs")]
    pub refusals: BTreeMap<(ActorId, ActorId, we_society::address::AddressKind), u32>,
    /// Who held position on an order (hold): until the order changes.
    #[serde(with = "we_contracts::validate::pairs")]
    pub holding: BTreeMap<ActorId, bool>,
    /// Side of every actor when he first joined the scene, at its start or later (see `join`; for the
    /// engagement tally).
    #[serde(with = "we_contracts::validate::pairs")]
    pub start_sides: BTreeMap<ActorId, we_contracts::keys::SideId>,
    /// Deeds of the fight in scene order (w2 3.9 law at scene end), recorded by the fight link.
    #[serde(default)]
    pub deeds: Vec<Deed>,
    /// (Holder, captive) -> how many deeds were recorded when the holder first choked the captive: the
    /// place of that attack in the order of the deeds. A choke itself is no law code (w2 3.9).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "we_contracts::validate::pairs")]
    pub choked_since: BTreeMap<(ActorId, ActorId), usize>,
    /// Captive -> the last choke he suffered, as the killing it is if he dies of it. The choke death of a
    /// world body has no `died` row, so it is judged from here at scene end (`note_body_deaths`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "we_contracts::validate::pairs")]
    pub last_choke: BTreeMap<ActorId, Deed>,
    /// Median (reference) monthly income of the scene's settlement for the status rule.
    #[serde(default)]
    pub median_income: Option<f64>,
    /// Land law of the state the scene's settlement belongs to, for the status rule (s04b D.1:
    /// estates exist only under feudal law). A settlement of no state has the communal law; None =
    /// unknown (a gap when a status is asked).
    #[serde(default)]
    pub land_law: Option<we_society::culture::LandLaw>,
    /// The scene's settlement is a town (`SiteState.urban`): under feudal law an occupation without
    /// an estate of its own is then a townsman's, else a peasant's.
    #[serde(default)]
    pub urban: bool,
    /// Wound ids every actor brought when he last joined the scene, at its start or later (see `join`;
    /// the tally counts only wounds gained since).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub start_wounds: BTreeMap<ActorId, std::collections::BTreeSet<we_contracts::keys::WoundId>>,
    /// Who left the scene with a wound gained in it (see `leave`). Kept as a fact, not as wound ids: he
    /// may come back with the wound healed, or not at all, and it stays a wound of this scene.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub left_wounded: std::collections::BTreeSet<ActorId>,
    /// Who is out of the scene and fled its fight (`crate::fight::leave`): he walked out while it was live
    /// or had fled it before.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub left_fled: std::collections::BTreeSet<ActorId>,
}

/// The kin term of b to a from the world's households (w2 3.9 address, \[NEW\] mapping): the
/// household head is to a member what the member's relation implies (a son's head is his father
/// or mother by the head's sex), a member is to the head the relation itself, and two children of
/// one head are siblings. None for non-kin or unknown people.
pub fn kin_term(st: &we_sim::WorldState, a: we_core::id::PersonId, b: we_core::id::PersonId) -> Option<we_society::kin::KinTerm> {
    use we_sim::state::Relation as R;
    use we_society::kin::KinTerm as K;
    let pa = st.people.get(a)?;
    let pb = st.people.get(b)?;
    let male = |p: &we_sim::Person| p.core.sex == Some(we_contracts::scales::Sex::Male);
    // b is a's head: what is the head to someone of a's relation
    if pa.core.head == Some(b) && a != b {
        let m = male(pb);
        return Some(match pa.core.relation? {
            R::Son | R::Daughter => if m { K::Father } else { K::Mother },
            R::Mother | R::Father => if m { K::Son } else { K::Daughter },
            R::Brother | R::Sister => if m { K::Brother } else { K::Sister },
            R::Husband => K::Wife,
            R::Partner => K::Partner,
            R::Grandmother | R::Grandfather => if m { K::Grandson } else { K::Granddaughter },
            R::Cousin => if m { K::CousinM } else { K::CousinF },
            _ => return None,
        });
    }
    // a is b's head: b is to a its relation
    if pb.core.head == Some(a) && a != b {
        return Some(match pb.core.relation? {
            R::Son => K::Son,
            R::Daughter => K::Daughter,
            R::Mother => K::Mother,
            R::Father => K::Father,
            R::Brother => K::Brother,
            R::Sister => K::Sister,
            R::Husband => K::Husband,
            R::Partner => K::Partner,
            R::Grandmother => K::Grandmother,
            R::Grandfather => K::Grandfather,
            R::Cousin => if male(pb) { K::CousinM } else { K::CousinF },
            _ => return None,
        });
    }
    // children of one head are siblings
    if pa.core.head.is_some() && pa.core.head == pb.core.head && a != b {
        let child = |p: &we_sim::Person| matches!(p.core.relation, Some(R::Son) | Some(R::Daughter));
        if child(pa) && child(pb) {
            return Some(if pb.core.relation == Some(R::Son) { K::Brother } else { K::Sister });
        }
    }
    None
}

/// Loads the kin terms between the scene's persons, the settlement's median income, whether it is a
/// town (`urban`) and the land law of its state from the world. The society link does it at scene start, after it reset its scene
/// state, so a call before that is wasted. A host calls it only after it let a person into a running
/// scene.
pub fn load_kin(s: &mut Scene, st: &we_sim::WorldState) {
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    for a in &ids {
        let Some(pa) = a.person() else { continue };
        let mut terms = BTreeMap::new();
        for b in &ids {
            if let Some(t) = b.person().and_then(|pb| kin_term(st, pa, pb)) {
                terms.insert(*b, t);
            }
        }
        if let Some(x) = s.actor_mut(*a) {
            if !terms.is_empty() {
                x.kin = terms;
            }
        }
    }
    let site = s.site.and_then(|site| st.sites.get(site));
    s.society.median_income = site.map(|x| x.ref_income.0 as f64);
    s.society.land_law = site.and_then(|x| if x.polity.is_none() { Some(we_society::culture::LandLaw::Communal) } else { x.land_law });
    s.society.urban = site.is_some_and(|x| x.urban);
}

/// One deed of the fight that the law may judge (w2 3.9 `LAW_OF_CODE`: hit -> struck, wound ->
/// wounded, died -> killed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deed {
    pub moment: u32,
    pub minute: i64,
    /// "struck", "wounded" or "killed".
    pub offence: String,
    pub actor: ActorId,
    pub victim: ActorId,
    /// The victim had struck or choked the actor before the actor first did so to the victim in this scene.
    pub self_defence: bool,
    /// Observers who had perceived the actor by the time of the deed (alive, not actor or victim).
    pub witnesses: Vec<ActorId>,
}

/// Law code of a fight event code (w2 3.9 `LAW_OF_CODE`).
pub fn law_of_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "hit" | "free_strike" => "struck",
        "wound" => "wounded",
        "died" => KILLED,
        _ => return None,
    })
}

/// The offence of a death (w2 3.9 `LAW_OF_CODE`).
const KILLED: &str = "killed";

/// Cause of a `died` row that only a choke gives (the body port's asphyxia on land).
const ASPHYXIA: &str = "asphyxia";

/// The first attack of `by` on `on` in this scene, as its place in the order of the deeds: a deed, or
/// the first choke, which comes before the deed recorded next.
fn first_attack(so: &SocietyScene, by: ActorId, on: ActorId) -> Option<(usize, u8)> {
    let choke = so.choked_since.get(&(by, on)).map(|n| (*n, 0));
    let deed = so.deeds.iter().position(|d| d.actor == by && d.victim == on).map(|i| (i, 1));
    choke.into_iter().chain(deed).min()
}

/// The deed `offence` of `actor` on `victim` as it stands now: its self-defence flag and witnesses.
fn deed_now(s: &Scene, offence: &str, actor: ActorId, victim: ActorId) -> Deed {
    // self-defence: the victim attacked (struck or choked) the actor before the actor first
    // attacked the victim (an aggressor does not gain it by being struck back) \[NEW\] refinement
    // of "victim already struck the actor"
    let self_defence = match (first_attack(&s.society, victim, actor), first_attack(&s.society, actor, victim)) {
        (Some(v), Some(a)) => v < a,
        (Some(_), None) => true,
        _ => false,
    };
    let mut witnesses: Vec<ActorId> = s
        .society
        .seen
        .iter()
        .filter(|(o, set)| **o != actor && **o != victim && set.contains(&actor) && s.actor(**o).is_some_and(|x| x.alive))
        .map(|(o, _)| *o)
        .collect();
    witnesses.sort();
    Deed { moment: s.moment, minute: s.minute, offence: offence.to_string(), actor, victim, self_defence, witnesses }
}

/// Records the deeds of one fight moment (called by the fight link after each moment).
/// A hit or free strike: the striker struck the target. A wound event names the wounded as actor
/// and the striker as target (a striker's own wound, flagged `striker`, is no deed). A death is
/// a killing by the last one who struck or wounded the dead in this scene, but a death by asphyxia
/// is a killing by the one who choked the dead in this moment, whoever struck him before. A death
/// nobody caused (bleeding without a striker, drowning alone) is no deed. A person who dies in his
/// world body has no `died` row: `note_body_deaths` judges that death.
pub fn note_fight_deeds(s: &mut Scene, events: &[we_contracts::fight::FightEvent]) {
    let choker_of = |dead: ActorId| events.iter().find(|e| e.code.as_str() == we_fight::Code::Choked.key() && e.target.as_ref().and_then(|t| t.actor()) == Some(dead)).and_then(|e| e.actor);
    // a choke lasts the whole moment, so it comes before the blows of its moment, though its row
    // stands after them
    for e in events.iter().filter(|e| e.code.as_str() == we_fight::Code::Choked.key()) {
        if let (Some(h), Some(c)) = (e.actor, e.target.as_ref().and_then(|t| t.actor())) {
            let n = s.society.deeds.len();
            s.society.choked_since.entry((h, c)).or_insert(n);
            // the first holder of the moment answers for it, as for a `died` row (`choker_of`)
            if h != c && s.society.last_choke.get(&c).is_none_or(|k| k.moment != s.moment) {
                let k = deed_now(s, KILLED, h, c);
                s.society.last_choke.insert(c, k);
            }
        }
    }
    for e in events {
        let Some(off) = law_of_code(e.code.as_str()) else { continue };
        let data = e.data.get();
        let tgt = e.target.as_ref().and_then(|t| t.actor());
        let (actor, victim) = match off {
            "struck" => match (e.actor, tgt) {
                (Some(a), Some(v)) => (a, v),
                _ => continue,
            },
            "wounded" => {
                if data.get("striker").and_then(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                match (tgt, e.actor) {
                    (Some(a), Some(v)) => (a, v),
                    _ => continue,
                }
            }
            _ => {
                let Some(dead) = e.actor else { continue };
                let killer = if data.get("cause").and_then(|v| v.as_str()) == Some(ASPHYXIA) {
                    choker_of(dead)
                } else {
                    s.society.deeds.iter().rev().find(|d| d.victim == dead && d.actor != dead).map(|d| d.actor)
                };
                let Some(killer) = killer else { continue };
                (killer, dead)
            }
        };
        if actor == victim {
            continue;
        }
        let d = deed_now(s, off, actor, victim);
        s.society.deeds.push(d);
    }
}

/// The killing behind the death of `dead` in his world body, by the body's own cause: the last wound
/// a fighter gave him for a death of blood loss or of a wound (a blow that left no wound bleeds
/// nobody), the last choke for asphyxia (on land only a choke shuts a body's breath). The killing is
/// that act, so it keeps the act's time, witnesses and self-defence. None for any other cause, when no
/// fighter did it, and when the fight told the death itself.
fn body_killing(so: &SocietyScene, dead: ActorId, cause: we_body::types::DeathCause) -> Option<Deed> {
    use we_body::types::DeathCause as D;
    if so.deeds.iter().any(|d| d.offence == KILLED && d.victim == dead) {
        return None;
    }
    let act = match cause {
        D::BloodLoss | D::Wound => so.deeds.iter().rev().find(|d| d.offence == "wounded" && d.victim == dead),
        D::Asphyxia => so.last_choke.get(&dead),
        D::Drowning | D::Hypothermia | D::Heatstroke | D::Alcohol | D::Poison | D::Sepsis | D::Illness(_) | D::Thirst | D::Starvation | D::Age => None,
    }?;
    Some(Deed { offence: KILLED.to_string(), ..act.clone() })
}

/// Records the killings of the persons who died in their world bodies (scene end). The body owns the
/// blood and the breath in water (w3 3.15) and keeps its own oxygen debt of a choke, so such a death can
/// come in the body's step, where the fight has no `died` row for it.
pub fn note_body_deaths(s: &mut Scene, st: &we_sim::WorldState) {
    let killed: Vec<Deed> = s
        .actors
        .values()
        .filter(|x| !x.alive)
        .filter_map(|x| {
            let body = st.people.get(x.id.person()?)?.body.as_ref()?;
            body_killing(&s.society, x.id, body.vit.death_cause?)
        })
        .collect();
    s.society.deeds.extend(killed);
}

/// Law cases of the scene's fight deeds: one case per (actor, victim, offence), the first deed's
/// self-defence flag, the witnesses of all such deeds merged.
pub fn deed_cases(s: &Scene) -> Vec<LawCase> {
    let mut out: Vec<LawCase> = Vec::new();
    for d in &s.society.deeds {
        if let Some(c) = out.iter_mut().find(|c| c.actor == d.actor && c.victim == Some(d.victim) && c.offence == d.offence) {
            for w in &d.witnesses {
                if !c.witnesses.contains(w) {
                    c.witnesses.push(*w);
                }
            }
            c.witnesses.sort();
            continue;
        }
        out.push(LawCase { minute: d.minute, offence: d.offence.clone(), actor: d.actor, victim: Some(d.victim), witnesses: d.witnesses.clone(), self_defence: d.self_defence });
    }
    out
}

/// The world offence kind of a scene law case: the society key (the contract scale has every
/// society offence row, wounding included).
pub fn offence_kind(offence: &str) -> Option<OffenceKind> {
    offence.parse::<OffenceKind>().ok()
}

/// Hands a scene law case to the world law (w2 3.9 `law.consequences` through we-sim): a raw case
/// with the scene's witnesses and self-defence flag, the victim alive at the end, the actor gone
/// when he left the arena, war when the polities of the two are at war. Only person actors are
/// judged. Returns the raw index, None when it is no offence.
pub fn record_case(s: &Scene, st: &mut we_sim::WorldState, c: &LawCase) -> Option<usize> {
    let kind = offence_kind(&c.offence)?;
    let actor = c.actor.person()?;
    let victim = c.victim.and_then(|v| v.person());
    let victim_alive = c.victim.is_none_or(|v| s.actor(v).map_or_else(|| victim.and_then(|p| st.people.get(p)).is_some_and(|p| p.core.alive), |x| x.alive));
    let actor_left = s.actor(c.actor).is_some_and(|x| x.pos.is_none());
    let at_war = victim.is_some_and(|v| st.people.get(actor).is_some() && st.people.get(v).is_some() && we_sim::polity::stance(st, actor, v) == we_sim::polity::Stance::Enemy);
    let at = s.start + we_core::time::Span::minutes((c.minute - s.start.minute().0).max(0));
    let raw = we_sim::law::RawCase { at, kind, actor, victim, witnesses: c.witnesses.iter().filter_map(|w| w.person()).collect(), victim_alive, actor_left, self_defence: c.self_defence, at_war_with_victim: at_war };
    we_sim::law::record_offence(st, raw)
}

fn surrendered(s: &Scene, b: ActorId) -> bool {
    s.fight.as_ref().is_some_and(|f| f.has_status(b, FightStatus::Surrendered)) || s.actor(b).is_some_and(|x| x.bound)
}

fn in_reach(s: &Scene, a: ActorId, b: ActorId) -> bool {
    s.dist(a, b).is_some_and(|d| d <= geom::FIST_REACH_M + 0.5)
}

fn offer_accept(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    s.actors.keys().filter(|b| **b != a && surrendered(s, **b) && !s.society.captives.contains_key(b)).map(|b| Target::Actor(*b)).collect()
}

fn mine(s: &Scene, a: ActorId) -> Vec<Target> {
    s.society.captives.iter().filter(|(b, c)| c.captor == a && in_reach(s, a, **b)).map(|(b, _)| Target::Actor(*b)).collect()
}

fn apply_accept(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = i.target.actor().filter(|b| offer_accept(s, a).contains(&Target::Actor(*b))) else { return ActionResult::refused(PortFail::NoReach) };
    s.society.captives.insert(b, Captive { captor: a, state: CaptiveState::Accepted, since_min: s.minute, bound: false, disarmed: false, guarded_by: None });
    if let Some(f) = s.fight.as_mut() {
        f.status.entry(b).or_default().insert(FightStatus::Captive);
    }
    s.effects.push(Effect::Surrender { who: b, to: a });
    spared(s, b, a);
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::Captive { state: "accepted".into() }), target: Target::Actor(b), ..Default::default() }
}

fn set_state(s: &mut Scene, a: ActorId, i: &Intent, st: CaptiveState, name: &str) -> ActionResult {
    let Some(b) = i.target.actor().filter(|b| mine(s, a).contains(&Target::Actor(*b))) else { return ActionResult::refused(PortFail::NoReach) };
    match st {
        CaptiveState::Disarmed => {
            let at = s.pos(b);
            for it in s.held_items(b) {
                if let Some(x) = s.items.get_mut(&it) {
                    x.holder = None;
                    x.slot = None;
                    x.at = at;
                }
            }
            if let Some(x) = s.actor_mut(b) {
                for h in x.hands.iter_mut() {
                    *h = None;
                }
            }
        }
        CaptiveState::Bound => {
            if let Some(x) = s.actor_mut(b) {
                x.bound = true;
                if x.posture == Posture::Stand {
                    x.posture = Posture::Sit;
                }
            }
        }
        _ => {}
    }
    if let Some(c) = s.society.captives.get_mut(&b) {
        c.state = st;
        match st {
            CaptiveState::Disarmed => c.disarmed = true,
            CaptiveState::Bound => c.bound = true,
            CaptiveState::Guarded => c.guarded_by = Some(a),
            CaptiveState::Accepted => {}
        }
    }
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::Captive { state: name.into() }), target: Target::Actor(b), ..Default::default() }
}

fn offer_mine(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.actor(a).is_some_and(|x| x.able()) {
        mine(s, a)
    } else {
        vec![]
    }
}

fn apply_disarm(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    set_state(s, a, i, CaptiveState::Disarmed, "disarmed")
}
fn apply_bind(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    set_state(s, a, i, CaptiveState::Bound, "bound")
}
fn apply_guard(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    set_state(s, a, i, CaptiveState::Guarded, "guarded")
}
fn apply_release(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = i.target.actor().filter(|b| mine(s, a).contains(&Target::Actor(*b))) else { return ActionResult::refused(PortFail::NoReach) };
    s.society.captives.remove(&b);
    spared(s, b, a);
    if let Some(x) = s.actor_mut(b) {
        x.bound = false;
    }
    if let Some(f) = s.fight.as_mut() {
        if let Some(st) = f.status.get_mut(&b) {
            st.remove(&FightStatus::Captive);
        }
    }
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::Captive { state: "released".into() }), target: Target::Actor(b), ..Default::default() }
}

/// Gained a wound in this scene: a wound id not on the sheet when he joined it (at its start or later,
/// see `join`), or he had left it wounded and came back.
fn wounded_here(s: &Scene, x: &SceneActor) -> bool {
    let old = s.society.start_wounds.get(&x.id);
    s.society.left_wounded.contains(&x.id) || x.sheet.wounds.iter().any(|w| old.is_none_or(|o| !o.contains(&w.id)))
}

/// Engagement tally per side: dead, wounded, fled, captured. Wounded = a wound gained in this
/// scene (`wounded_here`); a wound he brought when he joined it is no battle wound. Who left the scene
/// counts as he left it: wounded here (`left_wounded`), fled (`left_fled`). His captivity went to the
/// world with him (`leave`).
pub fn tally(s: &Scene) -> Engagement {
    let mut e = Engagement { scene: s.key.clone(), minute: s.minute, sides: BTreeMap::new() };
    for (a, side) in &s.society.start_sides {
        let row = e.sides.entry(*side).or_insert([0; 4]);
        let Some(x) = s.actor(*a) else {
            row[1] += u32::from(s.society.left_wounded.contains(a));
            row[2] += u32::from(s.society.left_fled.contains(a));
            continue;
        };
        if !x.alive {
            row[0] += 1;
        } else if wounded_here(s, x) {
            row[1] += 1;
        }
        if x.alive && x.pos.is_none() {
            row[2] += 1;
        }
        if s.society.captives.contains_key(a) {
            row[3] += 1;
        }
    }
    e
}

/// An actor joins the scene, at its start or later: his side (the first one stays), the wounds he
/// brings (the tally counts only wounds gained since) and, for a captive of the world, his captivity;
/// one still bound is bound here. The world's record alone decides who is a captive, also for one who
/// comes back: `leave` handed it over when he left, and another scene may have changed it since. The
/// captive mark of a fight he was in follows it.
pub fn join(s: &mut Scene, data: &crate::registry::LinkWorldData, a: ActorId) {
    let Some(x) = s.actor(a) else { return };
    let side = x.side;
    let wounds = x.sheet.wounds.iter().map(|w| w.id).collect();
    let back = s.society.start_wounds.insert(a, wounds).is_some();
    s.society.left_fled.remove(&a);
    if let Some(sd) = side {
        s.society.start_sides.entry(a).or_insert(sd);
    }
    let held = data.captives.get(&a);
    if back {
        if let Some(f) = s.fight.as_mut().filter(|f| f.sides.contains_key(&a)) {
            let marks = f.status.entry(a).or_default();
            if held.is_some() {
                marks.insert(FightStatus::Captive);
            } else {
                marks.remove(&FightStatus::Captive);
            }
        }
    }
    if let Some(c) = held {
        s.society.captives.insert(a, c.clone());
    } else {
        s.society.captives.remove(&a);
    }
    if held.is_some_and(Captive::is_bound) {
        if let Some(x) = s.actor_mut(a) {
            x.bound = true;
            if x.posture == Posture::Stand {
                x.posture = Posture::Sit;
            }
        }
    }
}

/// An actor leaves the scene before it ends; called while he is still among its actors. His
/// captivity as it stands now (none when he was released here) goes to the world at once and out of
/// the scene, so the scene end cannot overwrite what happens to him elsewhere. That he was wounded
/// here is kept for the tally, also should he come back.
pub fn leave(s: &mut Scene, data: &mut crate::registry::LinkWorldData, a: ActorId) {
    let Some(x) = s.actor(a) else { return };
    if wounded_here(s, x) {
        s.society.left_wounded.insert(a);
    }
    if let Some(c) = s.society.captives.remove(&a) {
        data.captives.insert(a, c);
    } else {
        data.captives.remove(&a);
    }
}

/// The society link.
pub struct SocietyLink;

impl Link for SocietyLink {
    fn id(&self) -> LinkId {
        LinkId::Society
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.society = SocietyScene::default();
        load_kin(s, w.state);
        crate::social::start(s);
        let ids: Vec<ActorId> = s.actors.keys().copied().collect();
        for a in ids {
            join(s, w.data, a);
        }
        Ok(())
    }
    /// Addressed flags: a percept of someone speaking to me (focus on me) gets the Addressed flag.
    fn perceive(&self, s: &mut Scene, p: &mut crate::scene::Percepts) -> LinkResult<()> {
        crate::social::guess_step(s, p);
        for (obs, list) in p.iter_mut() {
            for x in list.iter_mut() {
                if let we_contracts::perception::PerceptSource::Actor(src) = x.src {
                    if s.perception.focus.get(&src) == Some(obs) && matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_)) && !x.flags.contains(&we_contracts::scales::PerceptFlag::Addressed) {
                        x.flags.push(we_contracts::scales::PerceptFlag::Addressed);
                    }
                }
            }
        }
        Ok(())
    }
    /// Fades the orders and announces who surrenders. That a holder does not flee is the rule of the
    /// space and fight links (`holds_ground`): an outcome of the scene, not a gap. The fight link
    /// reports it with the rows of its moment (`refused_flights`), where the move is dropped: the
    /// links between it and this one can still change the fear the rule reads.
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        let mut out = Vec::new();
        crate::social::fade_orders(s, moves);
        for (a, m) in moves {
            if m.verb.as_deref() == Some("surrender") {
                out.push(SceneEvent::new(SceneEventKind::Captive { state: "surrendered".into() }, Some(*a), s.moment));
            }
        }
        Ok(out)
    }
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        if !s.society.start_sides.is_empty() && s.fight.is_some() {
            w.data.engagements.push(tally(s));
        }
        // law (w2 3.9): fight deeds and the cases of the item ports go to the world law directly
        // (with the scene's witnesses), then become cases at once (we-sim take_new is idempotent)
        note_body_deaths(s, w.state);
        let mut cases = deed_cases(s);
        cases.extend(std::mem::take(&mut s.society.cases));
        let mut recorded = false;
        for c in cases {
            recorded |= record_case(s, w.state, &c).is_some();
            w.data.law_queue.push(c);
        }
        if recorded {
            we_sim::law::take_new(w.state);
        }
        // who left earlier was settled by `leave`; here only those still in the scene
        for (a, c) in &s.society.captives {
            w.data.captives.insert(*a, c.clone());
        }
        let released: Vec<ActorId> = w.data.captives.keys().copied().filter(|a| s.actors.contains_key(a) && !s.society.captives.contains_key(a)).collect();
        for a in released {
            w.data.captives.remove(&a);
        }
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        let mut v = crate::social::actions();
        v.extend(vec![
            ActionDecl { id: ActionId::CaptiveAccept, offer: Some(offer_accept), apply: apply_accept, hidden: false },
            ActionDecl { id: ActionId::CaptiveDisarm, offer: Some(offer_mine), apply: apply_disarm, hidden: false },
            ActionDecl { id: ActionId::CaptiveBind, offer: Some(offer_mine), apply: apply_bind, hidden: false },
            ActionDecl { id: ActionId::CaptiveGuard, offer: Some(offer_mine), apply: apply_guard, hidden: false },
            ActionDecl { id: ActionId::CaptiveRelease, offer: Some(offer_mine), apply: apply_release, hidden: false },
        ]);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::*;
    use crate::registry::LinkWorldData;
    use crate::scene::MoveRec;
    use we_contracts::actions::{CodeKey, TargetRef};
    use we_contracts::fight::{FightEvent, Grab, SheetCondition};
    use we_contracts::keys::{ConditionKey, SideId, WoundId};
    use we_contracts::scales::GrabWhat;
    use we_contracts::simple::SimpleValue;

    fn row(code: &str, actor: ActorId, target: Option<ActorId>, data: serde_json::Value) -> FightEvent {
        FightEvent { code: CodeKey::new(code).unwrap(), actor: Some(actor), target: target.map(TargetRef::Actor), forced: false, part: None, sound: None, moment: 0, data: SimpleValue::new(data).unwrap() }
    }
    fn hit(by: ActorId, on: ActorId) -> FightEvent {
        row("hit", by, Some(on), serde_json::json!({}))
    }
    fn choked(by: ActorId, on: ActorId) -> FightEvent {
        row(we_fight::Code::Choked.key(), by, Some(on), serde_json::json!({"why": "down"}))
    }
    fn died(who: ActorId, cause: &str) -> FightEvent {
        row("died", who, None, serde_json::json!({ "cause": cause }))
    }

    /// Holder, captive and a third person in one scene.
    fn three() -> (Scene, ActorId, ActorId, ActorId) {
        let mut s = scene("choke-law");
        let h = add_side(&mut s, 1, 5.0, 5.0, 1);
        let c = add_side(&mut s, 2, 5.5, 5.0, 2);
        let x = add_side(&mut s, 3, 15.0, 15.0, 1);
        (s, h, c, x)
    }

    fn deeds(s: &Scene) -> Vec<(&str, ActorId, ActorId, bool)> {
        s.society.deeds.iter().map(|d| (d.offence.as_str(), d.actor, d.victim, d.self_defence)).collect()
    }

    #[test]
    fn a_choke_held_to_the_death_is_a_killing_by_the_holder() {
        // through the resolver: the captive lies choked out in the grip, a second short of the choke
        // death; once nobody has struck him, once a third person has
        for struck_before in [false, true] {
            let (mut s, h, c, x) = three();
            assert!(crate::fight::open_fight(&mut s));
            if struck_before {
                note_fight_deeds(&mut s, &[hit(x, c)]);
            }
            let sheet = &mut s.actors.get_mut(&c).unwrap().sheet;
            for k in [we_fight::ops::cond::GRABBED, we_fight::ops::cond::PRONE, we_fight::ops::cond::FAINTED] {
                sheet.conditions.insert(ConditionKey::new(k).unwrap(), SheetCondition { level: 1, until_s: None });
            }
            sheet.body.breath_held_s = Some(we_fight::kernel::CHOKE_DEATH_S - 1.0);
            sheet.body.choke_out_s = Some(0.0);
            let f = s.fight.as_mut().unwrap();
            f.status.entry(c).or_default().extend([FightStatus::Fainted, FightStatus::Grabbed]);
            f.grabbed.insert(h, Grab { target: c, what: GrabWhat::Body, item: None });
            let keep: Moves = [(h, MoveRec { fight: Some("keep".into()), target: Target::Actor(c), ..MoveRec::default() })].into();
            let ev = crate::fight::run_moment(&mut s, &keep);
            let by_choke = |e: &SceneEvent| e.actor == Some(c) && matches!(&e.kind, SceneEventKind::Fight { code, cause: Some(k), .. } if code == "died" && k == ASPHYXIA);
            assert!(ev.iter().any(by_choke), "{ev:?}");
            let killed: Vec<_> = deed_cases(&s).into_iter().filter(|k| k.offence == "killed").map(|k| (k.actor, k.victim, k.self_defence)).collect();
            assert_eq!(killed, vec![(h, Some(c), false)], "struck before: {struck_before}");
        }
    }

    #[test]
    fn a_death_of_another_cause_stays_with_the_last_striker() {
        let (mut s, h, c, x) = three();
        note_fight_deeds(&mut s, &[hit(x, c), choked(h, c), died(c, "blood_loss")]);
        assert_eq!(deeds(&s), vec![("struck", x, c, false), ("killed", x, c, false)]);
    }

    #[test]
    fn a_choker_gains_no_self_defence_from_the_blows_of_his_captive() {
        // the captive strikes back in the very moment the choke begins: his row stands first
        let (mut s, h, c, _) = three();
        note_fight_deeds(&mut s, &[hit(c, h), choked(h, c)]);
        note_fight_deeds(&mut s, &[choked(h, c), died(c, ASPHYXIA)]);
        assert_eq!(deeds(&s), vec![("struck", c, h, true), ("killed", h, c, false)]);
        // who was struck first and then chokes the striker defends himself
        let (mut s, h, c, _) = three();
        note_fight_deeds(&mut s, &[hit(c, h)]);
        note_fight_deeds(&mut s, &[choked(h, c), died(c, ASPHYXIA)]);
        assert_eq!(deeds(&s), vec![("struck", c, h, false), ("killed", h, c, true)]);
    }

    #[test]
    fn the_order_of_the_first_choke_survives_a_save() {
        let (mut s, h, c, _) = three();
        let empty = serde_json::to_string(&s.society).unwrap();
        assert!(!empty.contains("choked_since") && !empty.contains("last_choke"), "no choke, no field");
        note_fight_deeds(&mut s, &[choked(h, c)]);
        let back: SocietyScene = serde_json::from_str(&serde_json::to_string(&s.society).unwrap()).unwrap();
        assert_eq!(back, s.society);
        assert_eq!(back.choked_since, BTreeMap::from([((h, c), 0)]));
        assert_eq!(back.last_choke[&c].actor, h);
    }

    fn wound(on: ActorId, by: ActorId) -> FightEvent {
        row("wound", on, Some(by), serde_json::json!({"severity": 4}))
    }

    /// Two fighters and a bystander who are persons of a world, with their world bodies.
    fn embodied() -> (Scene, we_sim::WorldState, crate::registry::LinkWorldData, [ActorId; 3]) {
        let (mut st, data) = world();
        let site = we_core::id::SiteId { cell: we_core::id::CellId(1), nth: 0 };
        st.add_site(we_sim::SiteState::new(site, 50.0, 10.0, st.now));
        let mut s = scene("body-death-law");
        s.site = Some(site);
        let ids = [("law.a", 5.0), ("law.b", 5.5), ("law.c", 15.0)].map(|(key, x)| {
            let p = st.add_person(&we_sim::WorldOracles::bare(), we_sim::PersonInit::new(key, site)).unwrap().0;
            let a = ActorId::Person(p);
            s.actors.insert(a, crate::scene::SceneActor::person(a, we_core::geo::Xy::new(x, 5.0)));
            a
        });
        (s, st, data, ids)
    }

    /// The body tick of the world: the person dies in his own body, and the scene copy follows.
    fn dies_in_the_body(s: &mut Scene, st: &mut we_sim::WorldState, who: ActorId, cause: we_body::types::DeathCause) {
        let b = st.people.get_mut(who.person().unwrap()).unwrap().body.as_mut().expect("a body");
        assert!(b.die_from_fight(cause, &mut Vec::new()));
        s.actor_mut(who).unwrap().alive = false;
    }

    #[test]
    fn who_bleeds_to_death_in_his_world_body_was_killed_by_the_one_who_wounded_him() {
        let (mut s, mut st, mut data, [a, b, c]) = embodied();
        let reg = begin(&mut s, &mut st, &mut data);
        s.society.seen.entry(c).or_default().insert(a);
        note_fight_deeds(&mut s, &[hit(a, b), wound(b, a)]);
        let cut_at = s.minute;
        // a blow without a wound does not make its striker the killer
        note_fight_deeds(&mut s, &[hit(c, b)]);
        // he dies a minute later: the killing keeps the time and the witnesses of the wound
        for _ in 0..10 {
            s.advance_clock();
        }
        assert!(s.minute > cut_at);
        dies_in_the_body(&mut s, &mut st, b, we_body::types::DeathCause::BloodLoss);
        let mut w = LinkWorld::new(&mut st, &mut data);
        reg.scene_end(&mut s, &mut w, None).unwrap();
        let killed: Vec<&LawCase> = data.law_queue.iter().filter(|k| k.offence == KILLED).collect();
        assert_eq!(killed, vec![&LawCase { minute: cut_at, offence: KILLED.into(), actor: a, victim: Some(b), witnesses: vec![c], self_defence: false }]);
        let raw: Vec<_> = st.society.raw.iter().filter(|r| r.kind == OffenceKind::Killed).map(|r| (r.actor, r.victim, r.victim_alive)).collect();
        assert_eq!(raw, vec![(a.person().unwrap(), b.person(), false)]);
    }

    #[test]
    fn a_choke_death_in_the_world_body_is_a_killing_by_the_last_holder() {
        let (mut s, mut st, _, [a, b, c]) = embodied();
        note_fight_deeds(&mut s, &[choked(c, b)]);
        s.advance_clock();
        // b had struck a before a took him by the neck
        note_fight_deeds(&mut s, &[hit(b, a)]);
        note_fight_deeds(&mut s, &[choked(a, b)]);
        assert_eq!(deeds(&s), vec![("struck", b, a, false)], "a choke alone is no deed");
        // who sees the holder only afterwards is no witness of the choke
        s.society.seen.entry(c).or_default().insert(a);
        dies_in_the_body(&mut s, &mut st, b, we_body::types::DeathCause::Asphyxia);
        note_body_deaths(&mut s, &st);
        assert_eq!(deeds(&s), vec![("struck", b, a, false), (KILLED, a, b, true)]);
        assert!(s.society.deeds[1].witnesses.is_empty());
    }

    #[test]
    fn a_body_death_is_one_killing_and_only_by_what_the_fight_did() {
        use we_body::types::DeathCause as D;
        // the fight told the death itself (a shock death): no second killing
        let (mut s, mut st, _, [a, b, _]) = embodied();
        note_fight_deeds(&mut s, &[hit(a, b), wound(b, a), died(b, "shock")]);
        dies_in_the_body(&mut s, &mut st, b, D::Wound);
        note_body_deaths(&mut s, &st);
        assert_eq!(deeds(&s).iter().filter(|d| d.0 == KILLED).count(), 1);
        // a cause the fight did not bring, and a death nobody had a hand in, are no killings
        for (rows, cause) in [(true, D::Drowning), (true, D::Asphyxia), (false, D::BloodLoss)] {
            let (mut s, mut st, _, [a, b, _]) = embodied();
            if rows {
                note_fight_deeds(&mut s, &[hit(a, b), wound(b, a)]);
            }
            dies_in_the_body(&mut s, &mut st, b, cause);
            note_body_deaths(&mut s, &st);
            assert!(deeds(&s).iter().all(|d| d.0 != KILLED), "{cause:?}: {:?}", s.society.deeds);
        }
    }

    #[test]
    fn a_flight_refused_by_a_hold_order_is_no_gap() {
        let (mut s, h, ..) = three();
        s.society.holding.insert(h, true);
        for m in [MoveRec { verb: Some("flee".into()), ..MoveRec::default() }, MoveRec { fight: Some("flee".into()), ..MoveRec::default() }] {
            let moves: Moves = [(h, m)].into();
            SocietyLink.resolve(&mut s, &moves).unwrap();
            assert!(holds_ground(&s, h));
            assert!(s.diag.is_empty(), "{:?}", s.diag);
        }
    }

    fn bound_by(captor: ActorId) -> Captive {
        Captive { captor, state: CaptiveState::Bound, since_min: 0, bound: true, disarmed: false, guarded_by: None }
    }
    /// What the host does with a leaver: settle him, then take him out of the scene.
    fn walk_out(s: &mut Scene, data: &mut LinkWorldData, a: ActorId) {
        leave(s, data, a);
        s.actors.remove(&a).expect("was in the scene");
    }
    /// What the host does with a returner: a fresh actor from the world with these wounds.
    fn come_back(s: &mut Scene, data: &LinkWorldData, n: u64, wounds: &[u64]) {
        let a = crate::fixtures::add(s, n, 5.6, 5.0);
        for id in wounds {
            hurt(s, a, *id);
        }
        join(s, data, a);
    }
    fn hurt(s: &mut Scene, a: ActorId, id: u64) {
        let w = we_contracts::body::Wound::new(WoundId(id), Some(we_core::scale::BodyPart::Chest), we_contracts::scales::WoundKind::Cut, 2, start());
        s.actor_mut(a).expect("in the scene").sheet.wounds.push(w);
    }
    fn close(s: &mut Scene, st: &mut we_sim::WorldState, data: &mut LinkWorldData) {
        SocietyLink.scene_end(s, &mut LinkWorld::new(st, data), None).unwrap();
    }

    #[test]
    fn a_captive_released_in_the_scene_who_walks_out_is_free_in_the_world() {
        let (mut st, mut data) = world();
        let mut s = scene("release-leave");
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
        data.captives.insert(foe, bound_by(boss));
        let reg = begin(&mut s, &mut st, &mut data);
        assert!(s.actors[&foe].bound);
        assert!(reg.apply(&mut s, boss, &Intent::new(ActionId::CaptiveRelease, Target::Actor(foe))).unwrap().done);
        walk_out(&mut s, &mut data, foe);
        assert!(!data.captives.contains_key(&foe), "free as soon as he is out");
        come_back(&mut s, &data, 3, &[]);
        assert!(!s.actors[&foe].bound, "not bound again");
        assert!(!s.society.captives.contains_key(&foe));
        walk_out(&mut s, &mut data, foe);
        close(&mut s, &mut st, &mut data);
        assert!(!data.captives.contains_key(&foe));
    }

    #[test]
    fn one_captured_elsewhere_comes_back_a_captive() {
        let (mut st, mut data) = world();
        let mut s = scene("captured-elsewhere");
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
        begin(&mut s, &mut st, &mut data);
        assert!(crate::fight::open_fight(&mut s));
        walk_out(&mut s, &mut data, foe);
        let held = bound_by(pid(9));
        data.captives.insert(foe, held.clone());
        come_back(&mut s, &data, 3, &[]);
        assert!(s.actors[&foe].bound);
        assert!(s.fight.as_ref().unwrap().has_status(foe, FightStatus::Captive));
        assert!(!s.fight.as_ref().unwrap().has_status(boss, FightStatus::Captive));
        assert_eq!(s.society.start_sides[&foe], SideId(2), "the first side stays");
        close(&mut s, &mut st, &mut data);
        assert_eq!(data.captives.get(&foe), Some(&held), "the end of the scene keeps him a captive");
    }

    #[test]
    fn one_released_elsewhere_comes_back_free() {
        let (mut st, mut data) = world();
        let mut s = scene("released-elsewhere");
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
        begin(&mut s, &mut st, &mut data);
        assert!(crate::fight::open_fight(&mut s));
        s.fight.as_mut().unwrap().status.entry(foe).or_default().insert(FightStatus::Surrendered);
        let reg = crate::registry::standard();
        for act in [ActionId::CaptiveAccept, ActionId::CaptiveBind] {
            assert!(reg.apply(&mut s, boss, &Intent::new(act, Target::Actor(foe))).unwrap().done);
        }
        walk_out(&mut s, &mut data, foe);
        assert!(data.captives[&foe].is_bound(), "his captivity goes with him");
        data.captives.remove(&foe);
        come_back(&mut s, &data, 3, &[]);
        assert!(!s.actors[&foe].bound);
        assert!(!s.fight.as_ref().unwrap().has_status(foe, FightStatus::Captive));
        close(&mut s, &mut st, &mut data);
        assert!(!data.captives.contains_key(&foe), "the scene does not write the old captivity back");
    }

    /// The dead, wounded, fled and captured of a side.
    fn counts(s: &Scene, side: u64) -> [u32; 4] {
        tally(s).sides[&SideId(side)]
    }

    #[test]
    fn who_left_the_scene_is_counted_as_he_left_it() {
        let (mut st, mut data) = world();
        let mut s = scene("leavers");
        let stays = add_side(&mut s, 1, 5.0, 5.0, 1);
        let hurt_one = add_side(&mut s, 3, 5.6, 5.0, 2);
        let whole = add_side(&mut s, 4, 6.0, 5.0, 3);
        begin(&mut s, &mut st, &mut data);
        assert!(crate::fight::open_fight(&mut s));
        hurt(&mut s, hurt_one, 9_001);
        crate::fight::leave(&mut s, &[hurt_one]);
        walk_out(&mut s, &mut data, hurt_one);
        assert_eq!(counts(&s, 2), [0, 1, 1, 0], "wounded, and he fled a live fight");
        // sides 1 and 3 still fight: whoever leaves now flees too, unhurt
        crate::fight::leave(&mut s, &[whole]);
        walk_out(&mut s, &mut data, whole);
        assert_eq!(counts(&s, 3), [0, 0, 1, 0]);
        assert!(!s.fight_live());
        // the last one leaves a fight that is over
        crate::fight::leave(&mut s, &[stays]);
        walk_out(&mut s, &mut data, stays);
        assert_eq!(counts(&s, 1), [0; 4]);
        close(&mut s, &mut st, &mut data);
        assert_eq!(data.engagements.last().unwrap().sides, tally(&s).sides);
        // back in the scene he has not fled any more; his wound of it stays
        come_back(&mut s, &data, 3, &[]);
        assert_eq!(counts(&s, 2), [0, 1, 0, 0]);
    }

    /// Both sides walk out in one moment: each of them left a live fight, whoever is named first.
    #[test]
    fn those_who_leave_a_fight_in_one_moment_all_fled_it() {
        for turned in [false, true] {
            let (mut st, mut data) = world();
            let mut s = scene("leave-together");
            let mut who = [add_side(&mut s, 1, 5.0, 5.0, 1), add_side(&mut s, 3, 5.6, 5.0, 2)];
            begin(&mut s, &mut st, &mut data);
            assert!(crate::fight::open_fight(&mut s));
            if turned {
                who.reverse();
            }
            crate::fight::leave(&mut s, &who);
            for a in who {
                walk_out(&mut s, &mut data, a);
            }
            assert_eq!((counts(&s, 1), counts(&s, 2)), ([0, 0, 1, 0], [0, 0, 1, 0]));
        }
    }

    #[test]
    fn a_returner_counts_as_wounded_only_for_wounds_of_this_scene() {
        let (mut st, mut data) = world();
        let mut s = scene("wounds-return");
        add_side(&mut s, 1, 5.0, 5.0, 1);
        let here = add_side(&mut s, 3, 5.6, 5.0, 2);
        let there = add_side(&mut s, 4, 6.0, 5.0, 3);
        begin(&mut s, &mut st, &mut data);
        // wounded in the scene, and back without that wound
        hurt(&mut s, here, 9_001);
        walk_out(&mut s, &mut data, here);
        come_back(&mut s, &data, 3, &[1]);
        // left whole and was wounded elsewhere
        walk_out(&mut s, &mut data, there);
        come_back(&mut s, &data, 4, &[1]);
        let t = tally(&s);
        assert_eq!(t.sides[&SideId(2)][1], 1, "wounded here");
        assert_eq!(t.sides[&SideId(3)][1], 0, "wounded elsewhere");
        hurt(&mut s, there, 9_002);
        assert_eq!(tally(&s).sides[&SideId(3)][1], 1, "a wound gained after the return counts");
    }

    fn forced(who: ActorId, verb: &str) -> FightEvent {
        FightEvent {
            code: we_contracts::actions::CodeKey::new("forced").unwrap(),
            actor: Some(who),
            target: None,
            forced: true,
            part: None,
            sound: None,
            moment: 0,
            data: SimpleValue::new(serde_json::json!({ "verb": verb })).unwrap(),
        }
    }

    /// Review pass 4: a holder whose flight the fight refuses gets a failure row of his own, not a
    /// gap; nobody gets one for a flight that was not refused.
    #[test]
    fn a_refused_flight_of_a_holder_is_a_failure_row() {
        let mut s = scene("refused_flight");
        let holder = add_side(&mut s, 1, 5.0, 5.0, 1);
        let free = add_side(&mut s, 2, 5.0, 7.0, 1);
        let striker = add_side(&mut s, 3, 7.0, 5.0, 2);
        s.society.holding.insert(holder, true);
        s.society.holding.insert(striker, true);
        let mut m = Moves::new();
        for (a, key) in [(holder, "flee"), (free, "flee"), (striker, "strike")] {
            m.insert(a, MoveRec { fight: Some(key.into()), ..Default::default() });
        }
        assert!(refused_flights(&s, &m, &[]).is_empty(), "no fight, no fight move to refuse");
        assert!(crate::fight::open_fight(&mut s));

        let rows = refused_flights(&s, &m, &[]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].actor, Some(holder));
        assert!(matches!(&rows[0].kind, SceneEventKind::Fight { code, forced: false, .. } if code == HOLDS_GROUND), "{rows:?}");
        assert!(!rows[0].public, "the others see only that he stands");
        assert!(!crate::fight::fight_moves(&s, &m).contains_key(&holder), "the row is for the move the fight drops");
        assert!(s.diag.is_empty(), "{:?}", s.diag);

        // the fight's own panic made him run: his flight was not refused; a push refuses it still
        assert!(refused_flights(&s, &m, &[forced(holder, "flee")]).is_empty());
        assert_eq!(refused_flights(&s, &m, &[forced(free, "flee"), forced(holder, "pushed")]).len(), 1);
        // a holder in panic flees by his own move
        s.actor_mut(holder).unwrap().fear = FearState::Panic;
        assert!(refused_flights(&s, &m, &[]).is_empty());
        assert!(crate::fight::fight_moves(&s, &m).contains_key(&holder));
    }
}
