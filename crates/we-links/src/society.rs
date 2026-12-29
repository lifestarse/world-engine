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
use we_contracts::keys::WoundId;
use we_contracts::scales::{FearState, Feel, FightStatus, ItemKind, Posture};
use we_core::id::ActorId;
use we_sim::law::{self, Captive, Captor};

/// Holds its ground on a hold order (w2 3.9): a holder that is not panicking does not flee.
pub fn holds_ground(s: &Scene, a: ActorId) -> bool {
    s.society.holding.get(&a) == Some(&true)
        && s.actor(a).is_some_and(|x| x.fear != FearState::Panic)
}

/// \[NEW\] Code of the fight row of a holder whose chosen flight was refused (w2 3.9): a failure of
/// his own move (w3 3.12.1 MOVE_FAIL_OWN).
pub const HOLDS_GROUND: &str = "holds_ground";

/// The flights a fight moment refused because the fighter holds his ground: one failure row per
/// fighter who chose to flee, private to him, so that the world tells him that he stood and why. The
/// rows are for the end of the moment's fight rows: the forced phase (w3 3.12.1) is read from their
/// head. A holder the fight itself made flee this moment (its own panic) did run and has no row.
/// Called by the fight link, on the state in which `fight::fight_moves` dropped the move.
pub fn refused_flights(
    s: &Scene,
    moves: &Moves,
    events: &[we_contracts::fight::FightEvent],
) -> Vec<SceneEvent> {
    let Some(f) = s.fight.as_ref() else {
        return vec![];
    };
    let driven = |a: ActorId| {
        events.iter().any(|e| {
            e.code.as_str() == "forced"
                && e.actor == Some(a)
                && e.data.get().get("verb").and_then(|v| v.as_str()) == Some("flee")
        })
    };
    moves
        .iter()
        .filter(|(a, m)| {
            m.fight.as_deref() == Some("flee")
                && f.sides.contains_key(*a)
                && holds_ground(s, **a)
                && !driven(**a)
        })
        .map(|(a, _)| {
            SceneEvent::new(
                SceneEventKind::Fight {
                    code: HOLDS_GROUND.into(),
                    forced: false,
                    weapon: None,
                    part: None,
                    cause: None,
                },
                Some(*a),
                s.moment,
            )
            .private()
        })
        .collect()
}

/// The tie event "spared" of a captive towards the captor (w2 3.9: accept and release): a debt of
/// gratitude, +1 on the debt scale \[NEW\] scale and size. Persons only.
fn spared(s: &mut Scene, captive: ActorId, captor: ActorId) {
    if let (Some(a), Some(b)) = (captive.person(), captor.person()) {
        if a != b {
            s.effects.push(Effect::Tie {
                a,
                b,
                scale: we_contracts::scales::TieScale::Debt,
                delta: 1,
            });
        }
    }
}

/// Society store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SocietyScene {
    pub cases: Vec<LawCase>,
    /// Who is a captive in this scene: the world's record, read by `join` and handed back by `leave` and the
    /// scene end. One set free here stays in it as Free.
    #[serde(with = "we_contracts::validate::pairs")]
    pub captives: BTreeMap<ActorId, Captive>,
    /// Orders given this scene (w2 2.9).
    pub order_log: Vec<crate::social::OrderRec>,
    /// What a person without a controller agreed to do and has not done yet.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub agreed: BTreeMap<ActorId, crate::social::AskedAct>,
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
    /// \[NEW\] Blows with a thing in the hand that did not land, wrongful ones only: the first of each attacker on each
    /// victim. The law judges them (`deed_cases`); they are apart from `deeds`, which tell who struck whom.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<Deed>,
    /// (Who, on whom) -> how his first attack on the other stands: he opened it, came at him armed, struck
    /// (landed or not), laid hands on him or choked him (`note_begun`). Self-defence is judged from it.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "we_contracts::validate::pairs"
    )]
    pub begun: BTreeMap<(ActorId, ActorId), Begun>,
    /// (Holder, captive) -> how many deeds were recorded when the holder first choked the captive: the
    /// place of that attack in the order of the deeds. A choke itself is no law code (w2 3.9).
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "we_contracts::validate::pairs"
    )]
    pub choked_since: BTreeMap<(ActorId, ActorId), usize>,
    /// Captive -> the last choke he suffered, as the killing it is if he dies of it. The choke death of a
    /// world body has no `died` row, so it is judged from here at scene end (`note_body_deaths`).
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "we_contracts::validate::pairs"
    )]
    pub last_choke: BTreeMap<ActorId, Deed>,
    /// Median (reference) monthly income of the scene's settlement for the status rule; None = unknown, or a
    /// settlement without money.
    #[serde(default)]
    pub median_income: Option<f64>,
    /// Land law of the state the scene's settlement belongs to, for the status rule (s04b D.1:
    /// estates exist only under feudal law). A settlement of no state has the communal law; None =
    /// unknown (a gap when a status is asked).
    #[serde(default)]
    pub land_law: Option<we_society::culture::LandLaw>,
    /// The scene's settlement is a town (`SiteState::town`): under feudal law an occupation without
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

/// The kin term of b to a (w2 3.9 address, \[NEW\] mapping): b is ... to a. First the recorded parents of
/// both, then the word one of them has in the household of the other, then what two members of one household
/// or two children of one parent are to each other. The term follows the sex of b, not the word of the
/// household. None for non-kin or unknown people.
pub fn kin_term(
    st: &we_sim::WorldState,
    a: we_core::id::PersonId,
    b: we_core::id::PersonId,
) -> Option<we_society::kin::KinTerm> {
    use we_core::id::PersonId;
    use we_sim::state::Relation as R;
    use we_society::kin::KinTerm as K;
    let pa = st.people.get(a)?;
    let pb = st.people.get(b)?;
    if a == b {
        return None;
    }
    let male = |p: &we_sim::Person| p.core.sex == Some(we_contracts::scales::Sex::Male);
    let by = |p: &we_sim::Person, m: K, f: K| if male(p) { m } else { f };
    let parent =
        |c: &we_sim::Person, p: PersonId| c.core.mother == Some(p) || c.core.father == Some(p);
    if parent(pa, b) {
        return Some(by(pb, K::Father, K::Mother));
    }
    if parent(pb, a) {
        return Some(by(pb, K::Son, K::Daughter));
    }
    // head and member: `rel` is what the member is to the head; a parent of the head whose recorded parents are
    // others is the parent of the spouse
    let in_law = |head: &we_sim::Person, member: PersonId, rel: R| {
        matches!(rel, R::Mother | R::Father)
            && (head.core.mother.is_some() || head.core.father.is_some())
            && !parent(head, member)
    };
    if pa.core.head == Some(b) {
        let rel = pa.core.relation?;
        if in_law(pb, a, rel) {
            return Some(by(pb, K::SonInLaw, K::DaughterInLaw));
        }
        return Some(match rel {
            R::Son | R::Daughter => by(pb, K::Father, K::Mother),
            R::Mother | R::Father => by(pb, K::Son, K::Daughter),
            R::Brother | R::Sister => by(pb, K::Brother, K::Sister),
            R::Husband | R::Wife | R::Spouse => by(pb, K::Husband, K::Wife),
            R::Partner => K::Partner,
            R::Grandmother | R::Grandfather => by(pb, K::Grandson, K::Granddaughter),
            R::Grandson | R::Granddaughter => by(pb, K::Grandfather, K::Grandmother),
            R::Cousin => by(pb, K::CousinM, K::CousinF),
            _ => return None,
        });
    }
    if pb.core.head == Some(a) {
        let rel = pb.core.relation?;
        if in_law(pa, b, rel) {
            return Some(match (male(pa), male(pb)) {
                (true, true) => K::WifesFather,
                (true, false) => K::WifesMother,
                (false, true) => K::HusbandsFather,
                (false, false) => K::HusbandsMother,
            });
        }
        return Some(match rel {
            R::Son | R::Daughter => by(pb, K::Son, K::Daughter),
            R::Mother | R::Father => by(pb, K::Father, K::Mother),
            R::Brother | R::Sister => by(pb, K::Brother, K::Sister),
            R::Husband | R::Wife | R::Spouse => by(pb, K::Husband, K::Wife),
            R::Partner => K::Partner,
            R::Grandmother | R::Grandfather => by(pb, K::Grandfather, K::Grandmother),
            R::Grandson | R::Granddaughter => by(pb, K::Grandson, K::Granddaughter),
            R::Cousin => by(pb, K::CousinM, K::CousinF),
            _ => return None,
        });
    }
    let same = |x: Option<PersonId>, y: Option<PersonId>| x.is_some() && x == y;
    let child = |p: &we_sim::Person| matches!(p.core.relation, Some(R::Son | R::Daughter));
    let partner = |p: &we_sim::Person| p.core.relation.is_some_and(R::is_partner);
    let sibling = |p: &we_sim::Person| matches!(p.core.relation, Some(R::Brother | R::Sister));
    if same(pa.core.head, pb.core.head) {
        if child(pa) && partner(pb) {
            return Some(by(pb, K::Father, K::Mother));
        }
        if partner(pa) && child(pb) {
            return Some(by(pb, K::Son, K::Daughter));
        }
        if (child(pa) && child(pb)) || (sibling(pa) && sibling(pb)) {
            return Some(by(pb, K::Brother, K::Sister));
        }
    }
    if same(pa.core.mother, pb.core.mother) || same(pa.core.father, pb.core.father) {
        return Some(by(pb, K::Brother, K::Sister));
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
    s.society.median_income = site.map(|x| x.ref_income.0 as f64).filter(|m| *m > 0.0);
    s.society.land_law = site.and_then(|x| {
        if x.polity.is_none() {
            Some(we_society::culture::LandLaw::Communal)
        } else {
            x.land_law
        }
    });
    s.society.urban = site.is_some_and(|x| x.town());
}

/// The first attack of one actor on another in this scene.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Begun {
    pub moment: u32,
    /// The other had wrongfully attacked him, or one of his side, before.
    pub defence: bool,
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
    /// The victim had begun the attack on the actor or his side, and had not given it up (`self_defence`).
    pub self_defence: bool,
    /// Observers who had perceived the actor by the time of the deed (alive, not actor or victim).
    pub witnesses: Vec<ActorId>,
    /// The wound the row told of (a killing keeps the wound it came from).
    #[serde(default)]
    pub wound: Option<WoundId>,
}

/// Law code of a fight event code (w2 3.9 `LAW_OF_CODE`).
pub fn law_of_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "hit" | "free_strike" => STRUCK,
        "wound" => "wounded",
        "died" => KILLED,
        _ => return None,
    })
}

/// The offence of a blow (w2 3.9 `LAW_OF_CODE`), and of an armed one that was meant to land (`SocietyScene.attempts`):
/// the law has no lighter row for raising a hand against somebody.
const STRUCK: &str = "struck";

/// The offence of a death (w2 3.9 `LAW_OF_CODE`).
const KILLED: &str = "killed";

/// Cause of a `died` row that only a choke gives (the body port's asphyxia on land).
const ASPHYXIA: &str = "asphyxia";

/// Nothing more is to be feared of him: he surrendered, is bound or out cold. Who died of the blow being judged was
/// to be feared until then.
fn gave_up(s: &Scene, b: ActorId) -> bool {
    surrendered(s, b) || s.actor(b).is_some_and(|x| x.unconscious)
}

/// `on` has wrongfully begun an attack on `by` or on somebody of his side.
fn attacked_by(s: &Scene, by: ActorId, on: ActorId) -> bool {
    let side = |a: ActorId| s.actor(a).and_then(|x| x.side);
    let mine = side(by);
    s.society.begun.iter().any(|((a, v), b)| {
        *a == on && !b.defence && (*v == by || (mine.is_some() && side(*v) == mine))
    })
}

/// \[NEW\] `by` attacks `on` from now on. Only the first time counts: who began is not changed by what follows. The
/// host calls it for an attack opened by a free act; what the fight tells is noted by `note_fight_deeds`.
pub fn note_begun(s: &mut Scene, by: ActorId, on: ActorId) {
    if by == on || s.society.begun.contains_key(&(by, on)) {
        return;
    }
    let begun = Begun {
        moment: s.moment,
        defence: attacked_by(s, by, on) && !gave_up(s, on),
    };
    s.society.begun.insert((by, on), begun);
}

/// \[NEW\] The wrongful attacks of the scene: who, on whom, since which moment.
pub fn aggressions(s: &Scene) -> Vec<(ActorId, ActorId, u32)> {
    s.society
        .begun
        .iter()
        .filter(|(_, b)| !b.defence)
        .map(|((a, v), b)| (*a, *v, b.moment))
        .collect()
}

/// Self-defence: the victim began the attack, on the actor or on somebody of his side (the opening of the
/// attack, coming armed, the first blow, landed or not), and has not given it up. An aggressor does not gain it by
/// being struck back.
pub fn self_defence(s: &Scene, actor: ActorId, victim: ActorId) -> bool {
    let answers = s
        .society
        .begun
        .get(&(actor, victim))
        .map_or_else(|| attacked_by(s, actor, victim), |b| b.defence);
    answers && !gave_up(s, victim)
}

/// \[NEW\] He holds a weapon in his hand. A tool of work makes nobody an armed man to look at (`fight::strike_key`).
pub fn armed(s: &Scene, a: ActorId) -> bool {
    s.held_items(a)
        .iter()
        .any(|i| s.items.get(i).is_some_and(|x| x.kind == ItemKind::Weapon))
}

/// Whether a row of the fight is an attack of its actor on its target: a blow however it ended, a grab, a choke, and
/// coming armed at somebody of another side.
fn attacks(s: &Scene, code: &str, a: ActorId, t: ActorId) -> bool {
    use we_fight::Code as C;
    match C::from_key(code) {
        Some(
            C::Hit
            | C::FreeStrike
            | C::Miss
            | C::Parried
            | C::Dodged
            | C::Grabbed
            | C::GrabFailed
            | C::BeastAttack
            | C::Choked,
        ) => true,
        Some(C::Approach) => {
            let side = |x: ActorId| s.actor(x).and_then(|y| y.side);
            armed(s, a)
                && side(a).is_some()
                && side(t).is_some()
                && side(a) != side(t)
                && !gave_up(s, t)
        }
        _ => false,
    }
}

/// The deed `offence` of `actor` on `victim` as it stands now: its self-defence flag and witnesses.
fn deed_now(s: &Scene, offence: &str, actor: ActorId, victim: ActorId) -> Deed {
    let self_defence = self_defence(s, actor, victim);
    let mut witnesses: Vec<ActorId> = s
        .society
        .seen
        .iter()
        .filter(|(o, set)| {
            **o != actor
                && **o != victim
                && set.contains(&actor)
                && s.actor(**o).is_some_and(|x| x.alive)
        })
        .map(|(o, _)| *o)
        .collect();
    witnesses.sort();
    Deed {
        moment: s.moment,
        minute: s.minute,
        offence: offence.to_string(),
        actor,
        victim,
        self_defence,
        witnesses,
        wound: None,
    }
}

/// Records the deeds of one fight moment (called by the fight link after each moment).
/// A hit or free strike: the striker struck the target. A wound event names the wounded as actor
/// and the striker as target (a striker's own wound, flagged `striker`, is no deed). A death is
/// a killing by the last one who struck or wounded the dead in this scene, but a death by asphyxia
/// is a killing by the one who choked the dead in this moment, whoever struck him before. A death
/// nobody caused (bleeding without a striker, drowning alone) is no deed. A person who dies in his
/// world body has no `died` row: `note_body_deaths` judges that death.
pub fn note_fight_deeds(s: &mut Scene, events: &[we_contracts::fight::FightEvent]) {
    let choker_of = |dead: ActorId| {
        events
            .iter()
            .find(|e| {
                e.code.as_str() == we_fight::Code::Choked.key()
                    && e.target.as_ref().and_then(|t| t.actor()) == Some(dead)
            })
            .and_then(|e| e.actor)
    };
    // who began comes before what was done: a deed is judged from it. A choke was begun earlier than any blow of its
    // moment (below)
    let first = |c: &str| c != we_fight::Code::Choked.key();
    let mut rows: Vec<&we_contracts::fight::FightEvent> = events.iter().collect();
    rows.sort_by_key(|e| first(e.code.as_str()));
    for e in rows {
        if let (Some(a), Some(t)) = (e.actor, e.target.as_ref().and_then(|t| t.actor())) {
            // The row of a man pushed away has him as its actor, that of a push that was held the pusher.
            match we_fight::Code::from_key(e.code.as_str()) {
                Some(we_fight::Code::Pushed) => note_begun(s, t, a),
                Some(we_fight::Code::PushHeld) => note_begun(s, a, t),
                _ if attacks(s, e.code.as_str(), a, t) => note_begun(s, a, t),
                _ => {}
            }
        }
    }
    for e in events {
        use we_fight::Code as C;
        if !matches!(
            C::from_key(e.code.as_str()),
            Some(C::Miss | C::Parried | C::Dodged)
        ) {
            continue;
        }
        let (Some(a), Some(t)) = (e.actor, e.target.as_ref().and_then(|t| t.actor())) else {
            continue;
        };
        let told = |d: &Deed| (d.actor, d.victim) == (a, t);
        if a == t || s.held_items(a).is_empty() || s.society.attempts.iter().any(told) {
            continue;
        }
        let d = deed_now(s, STRUCK, a, t);
        if !d.self_defence {
            s.society.attempts.push(d);
        }
    }
    // a choke lasts the whole moment, so it comes before the blows of its moment, though its row
    // stands after them
    for e in events
        .iter()
        .filter(|e| e.code.as_str() == we_fight::Code::Choked.key())
    {
        if let (Some(h), Some(c)) = (e.actor, e.target.as_ref().and_then(|t| t.actor())) {
            let n = s.society.deeds.len();
            s.society.choked_since.entry((h, c)).or_insert(n);
            // the first holder of the moment answers for it, as for a `died` row (`choker_of`)
            if h != c
                && s.society
                    .last_choke
                    .get(&c)
                    .is_none_or(|k| k.moment != s.moment)
            {
                let k = deed_now(s, KILLED, h, c);
                s.society.last_choke.insert(c, k);
            }
        }
    }
    for e in events {
        let Some(off) = law_of_code(e.code.as_str()) else {
            continue;
        };
        let data = e.data.get();
        let tgt = e.target.as_ref().and_then(|t| t.actor());
        let (actor, victim) = match off {
            STRUCK => match (e.actor, tgt) {
                (Some(a), Some(v)) => (a, v),
                _ => continue,
            },
            "wounded" => {
                if data
                    .get("striker")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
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
                    s.society
                        .deeds
                        .iter()
                        .rev()
                        .find(|d| d.victim == dead && d.actor != dead)
                        .map(|d| d.actor)
                };
                let Some(killer) = killer else { continue };
                (killer, dead)
            }
        };
        if actor == victim {
            continue;
        }
        let mut d = deed_now(s, off, actor, victim);
        if off == "wounded" {
            d.wound = data.get("id").and_then(|v| v.as_u64()).map(WoundId);
        }
        s.society.deeds.push(d);
    }
}

/// The killing behind the death of `dead` in his world body, by the body's own cause: the wound `fatal` the body
/// died of for a death of blood loss or of a wound (the last wound of the fight when no row names it; a blow that
/// left no wound bleeds nobody), the last choke for asphyxia (on land only a choke shuts a body's breath). The killing is
/// that act, so it keeps the act's time, witnesses and self-defence. None for any other cause, when no
/// fighter did it, and when the fight told the death itself.
fn body_killing(
    so: &SocietyScene,
    dead: ActorId,
    cause: we_body::types::DeathCause,
    fatal: Option<WoundId>,
) -> Option<Deed> {
    use we_body::types::DeathCause as D;
    if so
        .deeds
        .iter()
        .any(|d| d.offence == KILLED && d.victim == dead)
    {
        return None;
    }
    let act = match cause {
        D::BloodLoss | D::Wound => {
            let gave = |d: &&Deed| d.offence == "wounded" && d.victim == dead;
            let made = |d: &&Deed| gave(d) && d.wound.is_some() && d.wound == fatal;
            let mut rows = so.deeds.iter().rev();
            rows.clone().find(made).or_else(|| rows.find(gave))
        }
        D::Asphyxia => so.last_choke.get(&dead),
        D::Drowning
        | D::Hypothermia
        | D::Heatstroke
        | D::Alcohol
        | D::Poison
        | D::Sepsis
        | D::Illness(_)
        | D::Thirst
        | D::Starvation
        | D::Age => None,
    }?;
    Some(Deed {
        offence: KILLED.to_string(),
        ..act.clone()
    })
}

/// The killings that no row of the fight told: who died in his world body of a fighter's act.
pub(crate) fn body_killings(s: &Scene, st: &we_sim::WorldState) -> Vec<Deed> {
    s.actors
        .values()
        .filter(|x| !x.alive)
        .filter_map(|x| {
            let pid = x.id.person()?;
            let cause = st.people.get(pid)?.body.as_ref()?.vit.death_cause?;
            body_killing(&s.society, x.id, cause, law::fatal_wound(st, pid))
        })
        .collect()
}

/// Records the killings of the persons who died in their world bodies (scene end). The body owns the
/// blood and the breath in water (w3 3.15) and keeps its own oxygen debt of a choke, so such a death can
/// come in the body's step, where the fight has no `died` row for it.
pub fn note_body_deaths(s: &mut Scene, st: &we_sim::WorldState) {
    let killed = body_killings(s, st);
    s.society.deeds.extend(killed);
}

/// How grave a deed of the fight is: the blow, the wound it made, the death it brought.
fn gravity(offence: &str) -> u8 {
    match offence {
        KILLED => 3,
        "wounded" => 2,
        _ => 1,
    }
}

/// Law cases of the scene's fight deeds: one per actor and victim, for the gravest deed (its first, if there are
/// several), with the witnesses and the wounds of all of them. The blow, the wound and the death are rows of one
/// attack and are judged once; what he did in self-defence and what he did after the other had given up are two.
/// `SocietyScene.deeds` keeps every row: `body_killing` reads them. An armed attack that never landed
/// (`SocietyScene.attempts`) is a case as a blow is; beside a blow it only adds its witnesses.
pub fn deed_cases(s: &Scene) -> Vec<LawCase> {
    let mut out: Vec<LawCase> = Vec::new();
    for d in s.society.deeds.iter().chain(&s.society.attempts) {
        if let Some(c) = out.iter_mut().find(|c| {
            c.actor == d.actor && c.victim == Some(d.victim) && c.self_defence == d.self_defence
        }) {
            if gravity(&d.offence) > gravity(&c.offence) {
                c.offence = d.offence.clone();
                c.minute = d.minute;
            }
            for w in &d.witnesses {
                if !c.witnesses.contains(w) {
                    c.witnesses.push(*w);
                }
            }
            c.witnesses.sort();
            if let Some(w) = d.wound.filter(|w| !c.wounds.contains(w)) {
                c.wounds.push(w);
            }
            continue;
        }
        out.push(LawCase {
            minute: d.minute,
            offence: d.offence.clone(),
            actor: d.actor,
            victim: Some(d.victim),
            witnesses: d.witnesses.clone(),
            self_defence: d.self_defence,
            taken: vec![],
            wounds: d.wound.into_iter().collect(),
            victim_perceived: s
                .society
                .seen
                .get(&d.victim)
                .is_some_and(|x| x.contains(&d.actor)),
        });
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
/// when he left the arena, war when the polities of the two are at war; the settlement is that of the scene,
/// and without one the actor's own. Only person actors are judged. Returns the raw index, None when it is no
/// offence or nobody knows where it was done.
pub fn record_case(s: &Scene, st: &mut we_sim::WorldState, c: &LawCase) -> Option<usize> {
    let kind = offence_kind(&c.offence)?;
    let actor = c.actor.person()?;
    let victim = c.victim.and_then(|v| v.person());
    let victim_alive = c.victim.is_none_or(|v| {
        s.actor(v).map_or_else(
            || {
                victim
                    .and_then(|p| st.people.get(p))
                    .is_some_and(|p| p.core.alive)
            },
            |x| x.alive,
        )
    });
    let actor_left = s.actor(c.actor).is_some_and(|x| x.pos.is_none());
    let at_war = victim.is_some_and(|v| {
        st.people.get(actor).is_some()
            && st.people.get(v).is_some()
            && we_sim::polity::stance(st, actor, v) == we_sim::polity::Stance::Enemy
    });
    let at = s.start + we_core::time::Span::minutes((c.minute - s.start.minute().0).max(0));
    let site = s
        .site
        .or_else(|| st.people.get(actor).map(|p| p.core.site))?;
    let raw = law::RawCase {
        witnesses: c.witnesses.iter().filter_map(|w| w.person()).collect(),
        victim_alive,
        victim_perceived: c.victim_perceived,
        actor_left,
        self_defence: c.self_defence,
        at_war_with_victim: at_war,
        taken: c.taken.clone(),
        wounds: c.wounds.clone(),
        ..law::RawCase::new(at, kind, actor, victim, site)
    };
    law::record_offence(st, raw)
}

fn surrendered(s: &Scene, b: ActorId) -> bool {
    s.fight
        .as_ref()
        .is_some_and(|f| f.has_status(b, FightStatus::Surrendered))
        || s.actor(b).is_some_and(|x| x.bound)
}

fn in_reach(s: &Scene, a: ActorId, b: ActorId) -> bool {
    s.dist(a, b).is_some_and(|d| d <= geom::FIST_REACH_M + 0.5)
}

/// The world instant of the present moment of the scene.
fn now_of(s: &Scene) -> we_core::time::Instant {
    s.start + we_core::time::Span::seconds(s.seconds.floor() as i64)
}

/// \[NEW\] Is this actor held now, by the law or by a captor.
pub fn is_captive(s: &Scene, a: ActorId) -> bool {
    s.society.captives.get(&a).is_some_and(law::is_held)
}

/// Only a person has a captive record in the world.
fn offer_accept(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    s.actors
        .keys()
        .filter(|b| **b != a && b.person().is_some() && surrendered(s, **b) && !is_captive(s, **b))
        .map(|b| Target::Actor(*b))
        .collect()
}

/// The captives of `a` in his reach. A prisoner of the guard is nobody's in a scene.
fn mine(s: &Scene, a: ActorId) -> Vec<Target> {
    s.society
        .captives
        .iter()
        .filter(|(b, c)| law::is_held(c) && c.captor == Captor::Actor(a) && in_reach(s, a, **b))
        .map(|(b, _)| Target::Actor(*b))
        .collect()
}

fn told(b: ActorId, state: &str) -> ActionResult {
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::Captive {
            state: state.into(),
        }),
        target: Target::Actor(b),
        ..Default::default()
    }
}

/// One step of the captive machine (`we_sim::law`) on a captive of `a` in reach. None: there is none, or the machine
/// refuses the step; nothing changed.
fn change(
    s: &mut Scene,
    a: ActorId,
    i: &Intent,
    step: impl FnOnce(Captive) -> we_sim::SimResult<Captive>,
) -> Option<ActorId> {
    let b = i
        .target
        .actor()
        .filter(|b| mine(s, a).contains(&Target::Actor(*b)))?;
    let rec = step(s.society.captives.get(&b)?.clone()).ok()?;
    s.society.captives.insert(b, rec);
    Some(b)
}

fn apply_accept(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = i
        .target
        .actor()
        .filter(|b| offer_accept(s, a).contains(&Target::Actor(*b)))
    else {
        return ActionResult::refused(PortFail::NoReach);
    };
    let (at, by) = (now_of(s), Captor::Actor(a));
    let Some(Ok(rec)) = b
        .person()
        .map(|p| law::accept(by, law::surrender(p, by, at), at))
    else {
        return ActionResult::refused(PortFail::NoReach);
    };
    s.society.captives.insert(b, rec);
    if let Some(f) = s.fight.as_mut() {
        f.status.entry(b).or_default().insert(FightStatus::Captive);
    }
    spared(s, b, a);
    told(b, "accepted")
}

/// The bonds on the scene body: he does not stand.
fn tie_up(s: &mut Scene, b: ActorId) {
    if let Some(x) = s.actor_mut(b) {
        x.bound = true;
        if x.posture == Posture::Stand {
            x.posture = Posture::Sit;
        }
    }
}

fn offer_mine(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.actor(a).is_some_and(|x| x.able()) {
        mine(s, a)
    } else {
        vec![]
    }
}

/// Everything in his hands and every weapon and shield he carries comes to lie where he is. No effect is sent:
/// the gear of the scene is folded into the world at its end, and a move told here could overwrite a free act
/// of the same moment.
fn apply_disarm(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = change(s, a, i, law::disarm) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    let at = s.pos(b);
    let mut arms: std::collections::BTreeSet<we_contracts::keys::ItemId> =
        s.held_items(b).into_iter().collect();
    arms.extend(
        s.items
            .values()
            .filter(|x| {
                x.holder == Some(b) && matches!(x.kind, ItemKind::Weapon | ItemKind::Shield)
            })
            .map(|x| x.id),
    );
    for it in arms {
        if let Some(x) = s.items.get_mut(&it) {
            x.holder = None;
            x.slot = None;
            x.worn = false;
            x.at = at;
        }
        s.touch.hand.remove(&it);
        s.touch.origin.remove(&it);
    }
    if let Some(x) = s.actor_mut(b) {
        for h in x.hands.iter_mut() {
            *h = None;
        }
    }
    told(b, "disarmed")
}
fn apply_bind(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = change(s, a, i, law::bind) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    tie_up(s, b);
    told(b, "bound")
}
fn apply_guard(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    // Only a person can be named as a guard in the world's record.
    let Some(b) = a
        .person()
        .and_then(|g| change(s, a, i, |c| law::guard(c, &[g])))
    else {
        return ActionResult::refused(PortFail::NoReach);
    };
    told(b, "guarded")
}
fn apply_release(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let at = now_of(s);
    let Some(b) = change(s, a, i, |c| law::release(c, "captor", at)) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    spared(s, b, a);
    if let Some(x) = s.actor_mut(b) {
        x.bound = false;
    }
    if let Some(f) = s.fight.as_mut() {
        if let Some(st) = f.status.get_mut(&b) {
            st.remove(&FightStatus::Captive);
        }
    }
    told(b, "released")
}

/// Gained a wound in this scene: a wound id not on the sheet when he joined it (at its start or later,
/// see `join`), or he had left it wounded and came back.
fn wounded_here(s: &Scene, x: &SceneActor) -> bool {
    let old = s.society.start_wounds.get(&x.id);
    s.society.left_wounded.contains(&x.id)
        || x.sheet
            .wounds
            .iter()
            .any(|w| old.is_none_or(|o| !o.contains(&w.id)))
}

/// Engagement tally per side: dead, wounded, fled, captured. Wounded = a wound gained in this
/// scene (`wounded_here`); a wound he brought when he joined it is no battle wound. Who left the scene
/// counts as he left it: wounded here (`left_wounded`), fled (`left_fled`). His captivity went to the
/// world with him (`leave`). A prisoner of the guard who was in the scene is not one captured in the fight.
pub fn tally(s: &Scene) -> Engagement {
    let mut e = Engagement {
        scene: s.key.clone(),
        minute: s.minute,
        sides: BTreeMap::new(),
    };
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
        if s.society
            .captives
            .get(a)
            .is_some_and(|c| law::is_held(c) && c.captor != Captor::Law)
        {
            row[3] += 1;
        }
    }
    e
}

/// An actor joins the scene, at its start or later: his side (the first one stays), the wounds he
/// brings (the tally counts only wounds gained since) and, for a captive of the world, his captivity;
/// one still bound is bound here. The world's record alone decides who is a captive, of a captor or of the guard,
/// also for one who
/// comes back: `leave` handed it over when he left, and another scene may have changed it since. The
/// captive mark of a fight he was in follows it.
pub fn join(s: &mut Scene, st: &we_sim::WorldState, a: ActorId) {
    let Some(x) = s.actor(a) else { return };
    let side = x.side;
    let wounds = x.sheet.wounds.iter().map(|w| w.id).collect();
    let back = s.society.start_wounds.insert(a, wounds).is_some();
    s.society.left_fled.remove(&a);
    if let Some(sd) = side {
        s.society.start_sides.entry(a).or_insert(sd);
    }
    let held = a
        .person()
        .and_then(|p| st.society.captives.get(&p))
        .filter(|c| law::is_held(c))
        .cloned();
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
    let bound = held.as_ref().is_some_and(|c| c.bound);
    match held {
        Some(c) => s.society.captives.insert(a, c),
        None => s.society.captives.remove(&a),
    };
    if bound {
        tie_up(s, a);
    }
}

/// An actor leaves the scene before it ends; called while he is still among its actors. His
/// captivity as it stands now (Free, with the hour, when he was released here) goes to the world at once and
/// out of the scene, so the scene end cannot overwrite what happens to him elsewhere. That he was wounded
/// here is kept for the tally, also should he come back.
pub fn leave(s: &mut Scene, st: &mut we_sim::WorldState, a: ActorId) {
    s.society.agreed.remove(&a);
    let Some(x) = s.actor(a) else { return };
    if wounded_here(s, x) {
        s.society.left_wounded.insert(a);
    }
    if let Some(c) = s.society.captives.remove(&a) {
        law::keep_captive(st, c);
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
        let ids: Vec<ActorId> = s.actors.keys().copied().collect();
        for a in ids {
            join(s, w.state, a);
        }
        crate::social::start(s, w.state);
        Ok(())
    }
    /// Addressed flags: a percept of someone speaking to me (focus on me) gets the Addressed flag.
    fn perceive(&self, s: &mut Scene, p: &mut crate::scene::Percepts) -> LinkResult<()> {
        crate::social::guess_step(s, p);
        for (obs, list) in p.iter_mut() {
            for x in list.iter_mut() {
                if let we_contracts::perception::PerceptSource::Actor(src) = x.src {
                    if s.perception.focus.get(&src) == Some(obs)
                        && matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_))
                        && !x
                            .flags
                            .contains(&we_contracts::scales::PerceptFlag::Addressed)
                    {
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
                out.push(SceneEvent::new(
                    SceneEventKind::Captive {
                        state: "surrendered".into(),
                    },
                    Some(*a),
                    s.moment,
                ));
            }
        }
        Ok(out)
    }
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        if !s.society.start_sides.is_empty() && s.fight.is_some() {
            w.data.engagements.push(tally(s));
        }
        // law (w2 3.9): fight deeds and the cases of the item ports go to the world law directly
        // (with the scene's witnesses), then become cases at once (we-sim take_new is idempotent)
        note_body_deaths(s, w.state);
        crate::knowledge::learn_deeds(&mut w.state.knowledge, s, &s.society.deeds, None)?;
        let mut cases = deed_cases(s);
        cases.extend(std::mem::take(&mut s.society.cases));
        let mut recorded = false;
        for c in cases {
            recorded |= record_case(s, w.state, &c).is_some();
        }
        if recorded {
            we_sim::law::take_new(w.state);
        }
        // who left earlier was settled by `leave`; here only those still in the scene
        for c in s.society.captives.values() {
            law::keep_captive(w.state, c.clone());
        }
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        let mut v = crate::social::actions();
        v.extend(vec![
            ActionDecl {
                id: ActionId::CaptiveAccept,
                offer: Some(offer_accept),
                apply: apply_accept,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::CaptiveDisarm,
                offer: Some(offer_mine),
                apply: apply_disarm,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::CaptiveBind,
                offer: Some(offer_mine),
                apply: apply_bind,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::CaptiveGuard,
                offer: Some(offer_mine),
                apply: apply_guard,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::CaptiveRelease,
                offer: Some(offer_mine),
                apply: apply_release,
                hidden: false,
            },
        ]);
        v
    }
}

#[cfg(test)]
mod tests;
