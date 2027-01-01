//! Society glue, second part (w2 3.9): social profiles and side signs, side guesses on what was
//! noticed, orders (reach, fading), group address (hearten / hold / charge / incite / intimidate)
//! through 'we_society::address', and the queries other systems use (w2 4): side_guess,
//! orders_for, fear_shift, cohesion_of, can_fight.

use crate::attend;
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::ActionDecl;
use crate::scene::{ActionResult, Intent, Moves, Percepts, Scene, SceneActor, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::contests::{speech_barrier, Barrier};
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_checks::ids::{GroundId, TopicId};
use we_checks::social::{Ask, Attitude, PersuadeOutcome, Refusal};
use we_checks::Judge;
use we_contracts::effect::Effect;
use we_contracts::keys::{ActionKey, GroupId, PolityId, SideId, SignKey};
use we_contracts::perception::PerceptSource;
use we_contracts::scales::{Feel, HearLevel, ItemKind, PersonSlot, Sense, Volume};
use we_contracts::social::{SideSign, SideSpec};
use we_core::id::{ActorId, PlaceId};
use we_mind::mind::traits::Trait;
use we_society::address::{
    address_group, AddressKind, AddressOutcome, Ground, GroundKind, Hearer, PersuadeError,
    PersuadeVerdict, Persuader,
};
use we_society::culture::{CulturePack, LandLaw};
use we_society::scene as soc;
use we_society::sides::Stance;
use we_society::status::{self, AddressForm, Status, StatusCtx, StatusError, StatusInput};

/// Sign of a visibly carried weapon (culture pack sign table).
pub const SIGN_WEAPON: &str = "weapon_carried";
/// Sign of worn armour.
pub const SIGN_ARMOR: &str = "armor";
/// \[NEW\] Accumulated fear shift (0..100 scale) from which words alone shake or steady a fighter
/// in the morale port // [unverified]
pub const SHIFT_STEP: f64 = 25.0;

/// What an observer takes another person for (w2 2.9).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideGuess {
    Own,
    Enemy,
    Neutral,
    Unknown,
}

/// The social profile of a cast member for the scene (w2 3.9 scene_start).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SocialProfile {
    /// Gear signs: a visible weapon, worn armour.
    pub signs: Vec<SignKey>,
    pub rank: u8,
    pub literate: Option<bool>,
    pub job: Option<String>,
}

/// How an order giver stands to a recipient.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandWord {
    Commander,
    Senior,
}

/// What one is asked or ordered to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskedAct {
    /// An action of the scene menu on this target.
    Link { action: ActionId, target: Target },
    /// Go to this place.
    Leave { to: PlaceId },
}

/// One order or request given in the scene (w2 2.9 OrderRec).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderRec {
    pub by: ActorId,
    /// Recipients the order reached (heard as words and understood).
    pub reached: Vec<ActorId>,
    pub moment: u32,
    /// Scene seconds until which the order stands (None = until answered).
    pub until_s: Option<f64>,
    /// Recipients whose answering move has passed.
    pub done: BTreeSet<ActorId>,
    /// Relation word per recipient, only for recipients who identified the issuer.
    #[serde(with = "we_contracts::validate::pairs")]
    pub from: BTreeMap<ActorId, CommandWord>,
    /// \[NEW\] Recipients without a controller that obeyed (true) or balked (false).
    #[serde(with = "we_contracts::validate::pairs")]
    pub obeyed: BTreeMap<ActorId, bool>,
    /// What the words asked for; None = they named no act.
    #[serde(default)]
    pub what: Option<AskedAct>,
    /// An order of one who commands the recipient; false = a request.
    #[serde(default)]
    pub order: bool,
}

fn key(k: &str) -> Option<SignKey> {
    SignKey::new(k).ok()
}

/// Gear signs of an actor: a weapon in hand, sheath, belt or on the back; any armour worn.
pub fn gear_signs(s: &Scene, a: ActorId) -> Vec<SignKey> {
    let mut out = Vec::new();
    let Some(x) = s.actor(a) else { return out };
    let weapon = s.items.values().any(|i| {
        (i.weapon.is_some() || i.kind == ItemKind::Weapon)
            && (x.holds(i.id)
                || (i.holder == Some(a)
                    && matches!(
                        i.slot,
                        Some(
                            PersonSlot::Hand
                                | PersonSlot::Sheath
                                | PersonSlot::Belt
                                | PersonSlot::Back
                        )
                    )))
    });
    if weapon {
        out.extend(key(SIGN_WEAPON));
    }
    if s.items
        .values()
        .any(|i| i.kind == ItemKind::Armor && i.holder == Some(a) && i.worn)
    {
        out.extend(key(SIGN_ARMOR));
    }
    out
}

/// Scene start: profiles, side specs from the members' signs and native speech and the war they were called
/// to, relations (every pair hostile when the scene is a fight). Sides of countries at war are enemies and of
/// allies allies, also where nobody fights yet; the sides come from `start_sides`, so the joins run first.
pub fn start(s: &mut Scene, st: &we_sim::WorldState) {
    let pack = CulturePack::default_pack();
    let mut members: BTreeMap<SideId, Vec<Vec<SideSign>>> = BTreeMap::new();
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    for a in ids {
        let signs = gear_signs(s, a);
        let Some(x) = s.actor(a) else { continue };
        let native = x.native.and_then(|l| u32::try_from(l.0).ok());
        if let Some(side) = x.side {
            members
                .entry(side)
                .or_default()
                .push(soc::person_signs(&signs, native, pack));
        }
        let prof = SocialProfile {
            signs,
            rank: x.rank,
            literate: x.literate,
            job: x.job.clone(),
        };
        s.society.prof.insert(a, prof);
    }
    // The task of a side is the one war all its soldiers were called to (w1 3.23).
    let mut called: BTreeMap<SideId, Vec<Option<String>>> = BTreeMap::new();
    for (a, side) in &s.society.start_sides {
        if let Some(p) = a.person() {
            called
                .entry(*side)
                .or_default()
                .push(we_sim::polity::side_task(st, p));
        }
    }
    let tasks: BTreeMap<SideId, ActionKey> = called
        .into_iter()
        .filter_map(|(side, t)| {
            Some((side, ActionKey::new(we_sim::polity::common_task(&t)?).ok()?))
        })
        .collect();
    let specs = soc::side_specs(&members, &tasks, pack.side_sign_share);
    let sides: Vec<SideId> = specs.keys().copied().collect();
    let country: BTreeMap<SideId, PolityId> = sides
        .iter()
        .filter_map(|sd| Some((*sd, crate::knowledge::side_country(s, st, *sd)?)))
        .collect();
    let relations = soc::relations_of(&sides, s.fight.is_some(), &|a, b| {
        we_sim::polity::polity_relation(st, *country.get(&a)?, *country.get(&b)?)
    });
    s.society.relations = relations;
    s.society.specs = specs.into_values().collect();
}

fn spec_of(s: &Scene, side: SideId) -> Option<&SideSpec> {
    s.society.specs.iter().find(|x| x.id == side)
}

/// Perceive (w2 3.9): for each observer and each perceived present person, the best sight step and
/// hearing level give a side guess. Percepts are not changed.
pub fn guess_step(s: &mut Scene, p: &Percepts) {
    let mut out: Vec<(ActorId, ActorId, SideGuess)> = Vec::new();
    for (obs, list) in p {
        let Some(me) = s.actor(*obs) else { continue };
        let srcs: BTreeSet<ActorId> = list
            .iter()
            .filter_map(|x| {
                if let PerceptSource::Actor(a) = x.src {
                    Some(a)
                } else {
                    None
                }
            })
            .collect();
        for o in srcs {
            let Some(other) = s.actor(o) else { continue };
            let (sight, heard) = attend::best_levels(list, o);
            let g = match other.side.and_then(|sd| spec_of(s, sd)) {
                Some(spec) => match soc::guess(
                    me.side,
                    spec,
                    sight,
                    heard,
                    &s.society.specs,
                    &s.society.relations,
                ) {
                    Stance::Own => SideGuess::Own,
                    Stance::Enemy => SideGuess::Enemy,
                    Stance::Neutral => SideGuess::Neutral,
                    Stance::Unknown => SideGuess::Unknown,
                },
                None => SideGuess::Unknown,
            };
            out.push((*obs, o, g));
        }
    }
    for (a, b, g) in out {
        s.society.guess.insert((a, b), g);
        s.society.seen.entry(a).or_default().insert(b);
    }
}

/// What 'obs' takes 'other' for (Unknown until perceived).
pub fn side_guess(s: &Scene, obs: ActorId, other: ActorId) -> SideGuess {
    s.society
        .guess
        .get(&(obs, other))
        .copied()
        .unwrap_or(SideGuess::Unknown)
}

/// Is 'b' under the command of 'a': same group or side, a commands (command_power > 0) and outranks.
pub fn commands(s: &Scene, a: ActorId, b: ActorId) -> Option<CommandWord> {
    let (x, y) = (s.actor(a)?, s.actor(b)?);
    if a == b || x.command_power <= 0.0 || !y.alive {
        return None;
    }
    let same_group = x.group.is_some() && x.group == y.group;
    let same_side = x.side.is_some() && x.side == y.side;
    if !(same_group || same_side) || x.rank <= y.rank {
        return None;
    }
    let top = s
        .actors
        .values()
        .filter(|o| (same_group && o.group == x.group) || (!same_group && o.side == x.side))
        .map(|o| o.rank)
        .max()
        .unwrap_or(0);
    Some(if x.rank >= top {
        CommandWord::Commander
    } else {
        CommandWord::Senior
    })
}

fn under_command(s: &Scene, a: ActorId) -> Vec<ActorId> {
    s.actors
        .values()
        .filter(|o| o.pos.is_some() && commands(s, a, o.id).is_some())
        .map(|o| o.id)
        .collect()
}

fn offer_order(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    let mut t: Vec<Target> = under_command(s, a).into_iter().map(Target::Actor).collect();
    if !t.is_empty() {
        t.push(Target::All);
    }
    t
}

/// Order (w2 3.9): needs speech; the addressee by id or all under command; heard as words and
/// understood in full -> reached. An order nobody hears is refused (`PortFail::NoAir`): an outcome of
/// distance and noise, not a missing input, so it is no gap (DECISIONS 29). 'amount' is how long the
/// order stands, s (None = until the recipient's next move).
fn apply_order(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let recipients: Vec<ActorId> = match &i.target {
        Target::Actor(b) if commands(s, a, *b).is_some() => vec![*b],
        Target::All => under_command(s, a),
        _ => vec![],
    };
    if recipients.is_empty() {
        return ActionResult::refused(PortFail::NoReach);
    }
    let heard = attend::hears(s, a, i.volume.unwrap_or(Volume::Normal), &[]);
    if !heard.values().any(|h| *h != HearLevel::None) {
        return ActionResult::refused(PortFail::NoAir);
    }
    let mut ok: BTreeSet<ActorId> = BTreeSet::new();
    for r in &recipients {
        let lvl = heard.get(r).copied().unwrap_or(HearLevel::None);
        if attend::follows(s, a, *r, lvl) {
            ok.insert(*r);
        }
    }
    let reached =
        we_society::command::reaches(&recipients, &heard, &|p| ok.contains(&p), &BTreeSet::new());
    let mut from = BTreeMap::new();
    for r in &reached {
        if s.actor(*r).is_some_and(|x| x.known.contains_key(&a)) {
            if let Some(w) = commands(s, a, *r) {
                from.insert(*r, w);
            }
        }
    }
    let done = !reached.is_empty();
    s.society.order_log.push(OrderRec {
        by: a,
        reached,
        moment: s.moment,
        until_s: i.amount.map(|d| s.seconds + d.max(0.0)),
        done: BTreeSet::new(),
        from,
        obeyed: BTreeMap::new(),
        what: i.ask.clone(),
        order: true,
    });
    ActionResult {
        done,
        feel: Some(if done { Feel::Done } else { Feel::Partial }),
        public: Some(SceneEventKind::OrderGiven),
        target: i.target.clone(),
        delegate: Some(crate::scene::Delegate::Speech {
            volume: i.volume.unwrap_or(Volume::Normal),
        }),
        ..Default::default()
    }
}

/// Orders standing for a recipient: reached, not past 'until', not yet answered.
pub fn orders_for(s: &Scene, pid: ActorId) -> Vec<&OrderRec> {
    s.society
        .order_log
        .iter()
        .filter(|o| {
            o.reached.contains(&pid)
                && !o.done.contains(&pid)
                && o.until_s.is_none_or(|u| s.seconds < u)
        })
        .collect()
}

/// Decides the newest standing order of a recipient (obeyed or balked, the utility policy); the older ones
/// lapse with it. One decision for one order.
pub fn mark_order(s: &mut Scene, pid: ActorId, obeyed: bool) {
    let now = s.seconds;
    let standing = s.society.order_log.iter_mut().rev().filter(|o| {
        o.reached.contains(&pid) && !o.done.contains(&pid) && o.until_s.is_none_or(|u| now < u)
    });
    for (i, o) in standing.enumerate() {
        if i == 0 {
            o.obeyed.insert(pid, obeyed);
        }
        o.done.insert(pid);
    }
}

/// Resolve: an order fades for a recipient after that recipient's next move (w2 3.9).
pub fn fade_orders(s: &mut Scene, moves: &Moves) {
    let m = s.moment;
    for o in s.society.order_log.iter_mut().filter(|o| o.moment < m) {
        for a in &o.reached {
            if moves
                .get(a)
                .is_some_and(|mv| mv.action.is_some() || mv.fight.is_some() || mv.verb.is_some())
            {
                o.done.insert(*a);
            }
        }
    }
}

/// Words asked 'to' for an act and reached him (the host calls this only for one who heard words).
/// 'order' = the words were an order and the speaker commands him.
pub fn ask(s: &mut Scene, by: ActorId, to: ActorId, order: bool, what: AskedAct) {
    if !attend::follows(s, by, to, HearLevel::Words) {
        return;
    }
    let word = commands(s, by, to);
    let from = word
        .filter(|_| s.actor(to).is_some_and(|x| x.known.contains_key(&by)))
        .map(|w| (to, w))
        .into_iter()
        .collect();
    s.society.order_log.push(OrderRec {
        by,
        reached: vec![to],
        moment: s.moment,
        until_s: None,
        done: BTreeSet::new(),
        from,
        obeyed: BTreeMap::new(),
        what: Some(what),
        order: order && word.is_some(),
    });
}

/// How 'a' decided the last thing 'by' asked of him. None = nothing he could understand was asked.
pub fn answer_to(s: &Scene, a: ActorId, by: ActorId) -> Option<bool> {
    s.society
        .order_log
        .iter()
        .rev()
        .find(|o| o.by == by && o.reached.contains(&a) && o.what.is_some())?
        .obeyed
        .get(&a)
        .copied()
}

/// Both sides are known and differ.
pub fn hostile(s: &Scene, a: ActorId, b: ActorId) -> bool {
    matches!((s.actor(a).and_then(|x| x.side), s.actor(b).and_then(|x| x.side)), (Some(x), Some(y)) if x != y)
}

/// The place he agreed to leave for, taken out of the store.
pub fn leave_agreed(s: &mut Scene, a: ActorId) -> Option<PlaceId> {
    let Some(AskedAct::Leave { to }) = s.society.agreed.get(&a) else {
        return None;
    };
    let to = *to;
    s.society.agreed.remove(&a);
    Some(to)
}

/// \[NEW\] What a stranger does for the asking: acts that harm nobody and cost nothing. Everything
/// else is done on an order only.
pub fn plain_favour(action: ActionId) -> bool {
    use ActionId as A;
    matches!(
        action,
        A::Approach
            | A::FireStepAway
            | A::FireFlee
            | A::FireQuench
            | A::FireFeed
            | A::CheckBreath
            | A::PressWound
            | A::Stow
            | A::Drop
            | A::ShowPalm
    )
}

/// Fear shift of a person from the words addressed to them (points on the 0..100 fear scale;
/// negative = heartened). Consumed by the fight morale port.
pub fn fear_shift(s: &Scene, pid: ActorId) -> f64 {
    s.society.fear.get(&pid).copied().unwrap_or(0.0)
}

/// \[NEW\] Cohesion of a group, 0..1: the mean mutual closeness of its present members (ties
/// -100..100 mapped to 0..1; no tie = neutral 0.5; one member = 0.5).
pub fn cohesion_of(s: &Scene, gid: GroupId) -> f64 {
    let m: Vec<&SceneActor> = s.actors.values().filter(|a| a.group == Some(gid)).collect();
    let mut sum = 0.0;
    let mut n = 0.0;
    for a in &m {
        for b in &m {
            if a.id != b.id {
                sum += (f64::from(a.ties.get(&b.id).map_or(0, |t| t.0)) + 100.0) / 200.0;
                n += 1.0;
            }
        }
    }
    if n > 0.0 {
        sum / n
    } else {
        0.5
    }
}

/// Can the person fight: alive, not bound, not a held captive.
pub fn can_fight(s: &Scene, pid: ActorId) -> bool {
    s.actor(pid).is_some_and(|x| x.alive && !x.bound) && !crate::society::is_captive(s, pid)
}

fn enemies(s: &Scene, a: ActorId) -> Vec<ActorId> {
    let side = s.actor(a).and_then(|x| x.side);
    s.actors
        .values()
        .filter(|o| {
            o.id != a
                && o.alive
                && o.pos.is_some()
                && o.beast.is_none()
                && side.is_some()
                && o.side.is_some()
                && o.side != side
        })
        .map(|o| o.id)
        .collect()
}

fn own(s: &Scene, a: ActorId) -> Vec<ActorId> {
    let side = s.actor(a).and_then(|x| x.side);
    s.actors
        .values()
        .filter(|o| o.id != a && o.alive && o.pos.is_some() && side.is_some() && o.side == side)
        .map(|o| o.id)
        .collect()
}

fn offer_own(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.fight.is_some() && s.actor(a).is_some_and(|x| x.able()) && !own(s, a).is_empty() {
        vec![Target::All]
    } else {
        vec![]
    }
}

/// Intimidate: one row per enemy, only in a fight.
fn offer_intimidate(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.fight.is_some() && s.actor(a).is_some_and(|x| x.able()) {
        enemies(s, a).into_iter().map(Target::Actor).collect()
    } else {
        vec![]
    }
}

/// The land law the statuses of the scene are judged by. An unknown one is a gap, and then the
/// customary (communal) law stands in, under which nobody has an estate.
fn land_law(s: &mut Scene) -> LandLaw {
    if s.society.land_law.is_none() {
        s.gap(
            LinkId::Society,
            "society.no_land_law",
            format!("{:?}", s.site),
        );
    }
    s.society.land_law.unwrap_or_default()
}

/// Status of an actor by the society rules, from what the scene knows: job, post (the rank), income
/// against the settlement median, age, sex. Estates (and the scores of clergy and nobility) exist
/// only under a feudal land law (s04b D.1). Before the industrial level the estate follows from what his house holds and
/// owes (`Standing`); else from his occupation, and one without an estate of its own is a townsman's in an urban
/// settlement and a peasant's elsewhere: where the actor himself lives, and for one
/// without a world person where the scene is (`SocietyScene.urban`).
fn status_in(s: &Scene, x: ActorId, land_law: LandLaw) -> Result<Status, StatusError> {
    let me = s.actor(x);
    let job = s
        .society
        .prof
        .get(&x)
        .and_then(|p| p.job.clone())
        .or_else(|| me.and_then(|p| p.job.clone()));
    let input = StatusInput {
        occupation: job,
        post: me.and_then(|p| post_of(p.rank)),
        income: me.and_then(|p| p.income),
        age_y: me.map(|p| p.sheet.age_years),
        sex: me.and_then(|p| p.sheet.sex),
        standing: me.and_then(|p| p.standing),
        ..Default::default()
    };
    let ctx = StatusCtx {
        land_law,
        urban: me.and_then(|p| p.in_town).unwrap_or(s.society.urban),
        median_income: s.society.median_income,
        ..StatusCtx::default()
    };
    status::status_of(&input, &ctx, CulturePack::default_pack())
}

/// Status weight of a speaker among those addressed (w2 3.9 `status.weight(speaker, hearers)`).
fn weight(
    s: &Scene,
    a: ActorId,
    hearers: &[ActorId],
    land_law: LandLaw,
) -> Result<f64, StatusError> {
    let others = hearers
        .iter()
        .map(|h| status_in(s, *h, land_law))
        .collect::<Result<Vec<Status>, StatusError>>()?;
    Ok(status::weight(&status_in(s, a, land_law)?, &others))
}

/// The persuasion check of a group address (s04b E.4): p6 `persuade` of we-checks per listener,
/// with the speaker's and the listener's check sheets, the listener's trust as the attitude and its
/// earlier refusals of the same kind of address from the same speaker as the standing refusal.
///
/// \[NEW\] (bug E-5, DECISIONS.md 41) The standing refusal is a count of attempts only: each earlier
/// refusal costs the repeat penalty, but the rejected grounds are not remembered, so the same grounds
/// (status, crowd) may be tried again.
pub struct ChecksPersuader {
    /// The check rules of the world the scene belongs to (`LinkConfig.rules`).
    pub judge: std::borrow::Cow<'static, Judge>,
    pub dice: DiceSource,
    pub speaker: we_checks::Actor,
    pub hearers: BTreeMap<ActorId, we_checks::Actor>,
    /// Key of this address; each listener's roll is keyed under it.
    pub key: RollKey,
}

impl ChecksPersuader {
    /// The persuader of a scene address: sheets of the speaker and the reached listeners, scene dice,
    /// the check rules the world gave the scene.
    pub fn of_scene(
        s: &Scene,
        speaker: ActorId,
        hearers: &[ActorId],
        key: RollKey,
    ) -> Result<ChecksPersuader, PersuadeError> {
        let sheet = |id: ActorId| -> Result<we_checks::Actor, PersuadeError> {
            let a = s.actors.get(&id).ok_or(PersuadeError::NoSheet(id))?;
            we_fight::kernel::actor_of(&a.sheet)
                .map_err(|e| PersuadeError::Check(format!("{id:?}: {e}")))
        };
        let mut sheets = BTreeMap::new();
        for h in hearers {
            sheets.insert(*h, sheet(*h)?);
        }
        Ok(ChecksPersuader {
            judge: crate::fear::judge(s.config.rules),
            dice: DiceSource::from_root(s.rng, DiceScope::Scene),
            speaker: sheet(speaker)?,
            hearers: sheets,
            key,
        })
    }
}

impl Persuader for ChecksPersuader {
    fn persuade(
        &self,
        h: &Hearer,
        grounds: &[Ground],
        topic: &str,
        cost: u32,
    ) -> Result<PersuadeVerdict, PersuadeError> {
        let target = self
            .hearers
            .get(&h.id)
            .ok_or(PersuadeError::NoSheet(h.id))?;
        let topic = TopicId::named(topic);
        let mut attitude = Attitude::new(h.trust);
        if h.refusals > 0 {
            attitude.refusals.insert(
                topic,
                Refusal {
                    attempts: h.refusals,
                    ..Refusal::default()
                },
            );
        }
        let grounds: Vec<we_checks::social::Ground> = grounds
            .iter()
            .map(|g| we_checks::social::Ground {
                kind: match g.kind {
                    GroundKind::Argument => we_checks::social::GroundKind::Argument,
                    GroundKind::Pressure => we_checks::social::GroundKind::Pressure,
                },
                id: GroundId::named(g.source),
                weight: g.strength,
            })
            .collect();
        let ask = Ask {
            topic,
            cost: f64::from(cost),
        };
        let (r, _) = self
            .judge
            .persuade(
                &self.speaker,
                target,
                &attitude,
                &ask,
                &grounds,
                &self.dice,
                &self.key.sub(h.id),
            )
            .map_err(|e| PersuadeError::Check(e.to_string()))?;
        // Degrees of success of the roll; an agreement without a roll (goodwill) has degree 0.
        let degree = r
            .check
            .as_ref()
            .filter(|c| c.success())
            .map_or(0, |c| i32::from(c.degree().value()));
        // Words that could not pass (CannotCommunicate) are no refusal (p6 3.16).
        let refused = matches!(
            r.outcome,
            PersuadeOutcome::Refused | PersuadeOutcome::RefusedNoNewGrounds
        );
        Ok(PersuadeVerdict {
            agreed: r.agreed(),
            refused,
            degree,
        })
    }
}

/// Conformity T-score of a listener (s07 3.1), the crowd ground of s04b E.4. Only persons have
/// traits: a creature counts as the average listener (T 50, crowd weight 0.5).
fn conformity_t(s: &Scene, a: ActorId) -> f64 {
    let traits = s.actor(a).and_then(|x| x.traits).unwrap_or_default();
    f64::from(traits.get(Trait::Conformity))
}

/// Can the speaker put anything into words: the speaker's half of the p6 speech barrier. The barrier
/// is asked of the speaker against itself, so no listener's state can hide the speaker's own. A people whose
/// words are no sound needs no voice, only a mind that forms words.
fn can_speak(speaker: &SceneActor, sheet: &we_checks::Actor) -> bool {
    match speech_barrier(sheet, sheet) {
        Some(Barrier::SpeakerDown) => false,
        Some(Barrier::SpeakerCannotSpeak) => {
            speaker.signal().sense() != Sense::Hearing
                && we_checks::actor::capacities(sheet).cognition >= we_checks::senses::MIN_COGNITION
        }
        _ => true,
    }
}

/// Group address (w2 3.9): hearers = the own side (or the single target of an intimidation), with
/// trust from their ties, heard as words and understood (a sleeper takes in no words: waking belongs
/// to the perceive step); per hearer a fear delta (accumulated,
/// the fight morale reads it as a shift) and tie shifts. Refusals are counted per speaker, hearer and
/// kind. Key "society:{seconds}:{actor}:{kind}".
///
/// No words, no refusal: a speaker who cannot speak says nothing (refused, no public event, no
/// speech), and words that no listener could take in were said but answered by nobody. Both give the
/// reason `NoWords`; a listener's own refusal gives none.
///
/// The event and the speech are only returned here (`public`, `delegate`): the caller of
/// `LinkRegistry::apply` brings them to the others in the scene (we-world `Engine::apply_link`).
fn address(s: &mut Scene, a: ActorId, i: &Intent, kind: AddressKind, name: &str) -> ActionResult {
    let hearers_ids: Vec<ActorId> = match kind {
        AddressKind::Intimidate => match i.target.actor().filter(|t| enemies(s, a).contains(t)) {
            Some(t) => vec![t],
            None => return ActionResult::refused(PortFail::NoReach),
        },
        _ => own(s, a),
    };
    if hearers_ids.is_empty() || s.fight.is_none() {
        return ActionResult::refused(PortFail::NoReach);
    }
    let heard = attend::hears(s, a, i.volume.unwrap_or(Volume::Loud), &[]);
    let mut hearers = Vec::new();
    for h in &hearers_ids {
        let asleep = s.actor(*h).is_some_and(|x| x.asleep);
        let lvl = heard
            .get(h)
            .copied()
            .filter(|_| !asleep)
            .unwrap_or(HearLevel::None);
        let understood = attend::follows(s, a, *h, lvl);
        if understood && h.person().is_none() {
            // no traits: the average conformity of 'conformity_t' is an assumption
            s.gap(LinkId::Society, "society.address.no_traits", h);
        }
        let trust = s
            .actor(*h)
            .and_then(|x| x.ties.get(&a))
            .map_or(0, |t| i32::from(t.1));
        hearers.push(Hearer {
            id: *h,
            trust,
            conformity_t: conformity_t(s, *h),
            heard: lvl == HearLevel::Words,
            understood,
            refusals: s.society.refusals.get(&(a, *h, kind)).copied().unwrap_or(0),
        });
    }
    let law = land_law(s);
    let w = match weight(s, a, &hearers_ids, law) {
        Ok(w) => w,
        Err(e) => {
            s.gap(LinkId::Society, "society.address.status", e);
            return ActionResult::refused(PortFail::NoBody);
        }
    };
    // Only the reached listeners are asked (s04b E.4), so only they need a check sheet.
    let reached: Vec<ActorId> = hearers
        .iter()
        .filter(|h| h.heard && h.understood)
        .map(|h| h.id)
        .collect();
    let persuader = match ChecksPersuader::of_scene(
        s,
        a,
        &reached,
        RollKey::new(("society", s.seconds.floor() as i64, a, name)),
    ) {
        Ok(p) => p,
        Err(e) => {
            s.gap(LinkId::Society, "society.address.sheet", e);
            return ActionResult::refused(PortFail::NoBody);
        }
    };
    let mute = !s.actor(a).is_some_and(|x| can_speak(x, &persuader.speaker));
    if mute {
        return ActionResult::refused(PortFail::NoWords);
    }
    let res = match address_group(w, &hearers, kind, &persuader) {
        Ok(r) => r,
        Err(e) => {
            s.gap(LinkId::Society, "society.address.check", e);
            return ActionResult::refused(PortFail::NoBody);
        }
    };
    let mut any = false;
    for (h, r) in &res {
        if r.agreed {
            any = true;
        }
        if r.refusals > 0 {
            s.society.refusals.insert((a, *h, kind), r.refusals);
        }
        if r.fear != 0.0 {
            let e = s.society.fear.entry(*h).or_insert(0.0);
            *e = (*e + r.fear).clamp(-100.0, 100.0);
        }
        if let (Some(hp), Some(ap)) = (h.person(), a.person()) {
            for (scale, d) in &r.ties {
                if *d != 0 {
                    s.effects.push(Effect::Tie {
                        a: hp,
                        b: ap,
                        scale: *scale,
                        delta: (*d).clamp(-100, 100) as i8,
                    });
                }
            }
        }
        match kind {
            AddressKind::Hold if r.agreed => {
                s.society.holding.insert(*h, true);
            }
            AddressKind::Charge if r.agreed => {
                s.society.holding.remove(h);
            }
            _ => {}
        }
    }
    let answered = res
        .values()
        .any(|r| matches!(r.outcome, AddressOutcome::Agreed | AddressOutcome::Refused));
    let reason = (!answered).then_some(PortFail::NoWords);
    ActionResult {
        done: any,
        feel: Some(if any { Feel::Done } else { Feel::Partial }),
        reason,
        public: Some(SceneEventKind::Addressed {
            kind: name.to_string(),
        }),
        target: i.target.clone(),
        delegate: Some(crate::scene::Delegate::Speech {
            volume: i.volume.unwrap_or(Volume::Loud),
        }),
        ..Default::default()
    }
}

fn apply_hearten(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    address(s, a, i, AddressKind::Hearten, "hearten")
}
fn apply_hold(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    address(s, a, i, AddressKind::Hold, "hold")
}
fn apply_charge(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    address(s, a, i, AddressKind::Charge, "charge")
}
fn apply_incite(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    address(s, a, i, AddressKind::Incite, "incite")
}
fn apply_intimidate(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    address(s, a, i, AddressKind::Intimidate, "intimidate")
}

/// The speech actions of the society link.
pub fn actions() -> Vec<ActionDecl> {
    vec![
        ActionDecl {
            id: ActionId::Order,
            offer: Some(offer_order),
            apply: apply_order,
            hidden: false,
        },
        ActionDecl {
            id: ActionId::Hearten,
            offer: Some(offer_own),
            apply: apply_hearten,
            hidden: false,
        },
        ActionDecl {
            id: ActionId::Hold,
            offer: Some(offer_own),
            apply: apply_hold,
            hidden: false,
        },
        ActionDecl {
            id: ActionId::Charge,
            offer: Some(offer_own),
            apply: apply_charge,
            hidden: false,
        },
        ActionDecl {
            id: ActionId::Incite,
            offer: Some(offer_own),
            apply: apply_incite,
            hidden: false,
        },
        ActionDecl {
            id: ActionId::Intimidate,
            offer: Some(offer_intimidate),
            apply: apply_intimidate,
            hidden: false,
        },
    ]
}

/// \[NEW\] The post of a scene rank number: 0 = no post, 1..5 = ten-man .. prince (the scene carries
/// the rank as a number, the status rules want the post).
pub fn post_of(rank: u8) -> Option<we_society::culture::Rank> {
    use we_society::culture::Rank;
    match rank {
        0 => None,
        1 => Some(Rank::Ten),
        2 => Some(Rank::Hundred),
        3 => Some(Rank::Thousand),
        4 => Some(Rank::Voivode),
        _ => Some(Rank::Prince),
    }
}

/// How a addresses b in the scene (w2 4 address_form): both statuses are derived by the society
/// rules from what the scene knows (job, post, income against the settlement median, age, sex,
/// urban settlement, land law), then the culture's rule: polite and titled only upward and never between kin
/// (the kin term comes from the world at scene start, `society::load_kin`). A status that
/// cannot be derived is a gap and the plain form.
pub fn address_form(s: &mut Scene, a: ActorId, b: ActorId) -> AddressForm {
    // what b is to a (the kin term silences titles between kin)
    let kin = s.actor(a).and_then(|x| x.kin.get(&b).copied());
    let law = land_law(s);
    match (status_in(s, a, law), status_in(s, b, law)) {
        (Ok(sa), Ok(sb)) => status::address_form(&sa, &sb, None, kin, CulturePack::default_pack()),
        _ => {
            s.gap(LinkId::Society, "society.no_status", a);
            AddressForm {
                polite: false,
                title: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add_side, pid, scene, SEED};
    use we_contracts::body::Wound;
    use we_contracts::keys::WoundId;
    use we_contracts::scales::{TieScale, WoundKind};
    use we_core::id::{CreatureId, PersonId, WorldSeed};
    use we_core::scale::{BodyPart, SkillId};
    use we_society::culture::Estate;

    fn traits_of(seed: WorldSeed, p: PersonId) -> we_mind::Traits {
        we_mind::Nature::born(seed, p, None, 0, [None; 2]).traits(seed, p)
    }

    /// The first person of the fixture world whose conformity T-score passes the test.
    fn person_with(ok: impl Fn(u8) -> bool) -> u64 {
        (10..10_000)
            .find(|n| ok(traits_of(SEED, PersonId(*n)).get(Trait::Conformity)))
            .expect("a person with such a trait")
    }

    /// A speaker (person 1, side 1) and an enemy (person 3) in a fight, with the given men of side 1.
    fn fight_with(key: &str, men: &[u64]) -> (Scene, ActorId) {
        let mut s = scene(key);
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        for (i, n) in men.iter().enumerate() {
            let man = add_side(&mut s, *n, 6.0, 5.0 + i as f64, 1);
            s.actor_mut(man).unwrap().traits = Some(traits_of(SEED, PersonId(*n)));
        }
        add_side(&mut s, 3, 12.0, 5.0, 2);
        assert!(crate::fight::open_fight(&mut s));
        (s, boss)
    }

    fn infant(s: &mut Scene, a: ActorId) {
        let sheet = &mut s.actor_mut(a).unwrap().sheet;
        sheet.age_years = 1.0;
        sheet.mass_kg = 10.0;
        sheet.height_m = 0.75;
    }

    #[test]
    fn the_crowd_moves_each_listener_by_its_own_conformity() {
        let (high, low) = (person_with(|t| t >= 68), person_with(|t| t <= 32));
        let (mut n_high, mut n_low) = (0, 0);
        for k in 0..40 {
            let (mut s, boss) = fight_with("crowd_conformity", &[high, low]);
            assert_eq!(
                conformity_t(&s, pid(high)),
                f64::from(traits_of(SEED, PersonId(high)).get(Trait::Conformity))
            );
            s.actor_mut(boss)
                .unwrap()
                .sheet
                .skills
                .insert(SkillId::PERSUASION, 60);
            // both men outrank the speaker: status weight 0, so the crowd is the only ground
            for m in [high, low] {
                s.actor_mut(pid(m)).unwrap().rank = 1;
            }
            s.seconds = f64::from(k) * 7.0;
            apply_hearten(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All));
            n_high += i32::from(fear_shift(&s, pid(high)) < 0.0);
            n_low += i32::from(fear_shift(&s, pid(low)) < 0.0);
        }
        // T <= 32 gives a weight below 0.1, which p6 does not take for a reason: refused without a
        // roll. T >= 68 gives the full argument (target about 25 + 0.6 * 60 + 30 - 12 = 79).
        assert_eq!(
            n_low, 0,
            "nothing speaks to the man who does not follow the crowd"
        );
        assert!(n_high > 20, "the conformist agreed {n_high} times of 40");
    }

    #[test]
    fn a_creature_is_an_average_listener() {
        assert_eq!(
            conformity_t(&scene("crowd_creature"), ActorId::Creature(CreatureId(1))),
            50.0
        );
    }

    #[test]
    fn an_agreed_incitement_raises_trust_in_the_speaker() {
        let mut agreed = 0;
        for k in 0..20 {
            let (mut s, boss) = fight_with("incite_trust", &[2]);
            s.actor_mut(boss)
                .unwrap()
                .sheet
                .skills
                .insert(SkillId::PERSUASION, 95);
            s.actor_mut(boss).unwrap().rank = 3;
            s.seconds = f64::from(k) * 7.0;
            let before = s.effects.len();
            let r = apply_incite(&mut s, boss, &Intent::new(ActionId::Incite, Target::All));
            let trust = Effect::Tie {
                a: PersonId(2),
                b: PersonId(1),
                scale: TieScale::Trust,
                delta: 2,
            };
            let want = if r.done { vec![trust] } else { vec![] };
            assert_eq!(s.effects[before..], want[..], "k = {k}");
            agreed += i32::from(r.done);
        }
        assert!(agreed > 0, "somebody was incited");
    }

    /// The scene after the speaker (persuasion 95) addressed its side, dice keyed by the time of 'k'.
    fn said(s: &Scene, who: ActorId, action: ActionId, k: u32) -> (Scene, ActionResult) {
        let mut s = s.clone();
        s.actor_mut(who)
            .unwrap()
            .sheet
            .skills
            .insert(SkillId::PERSUASION, 95);
        s.seconds = f64::from(k) * 7.0;
        let r = crate::registry::standard()
            .apply(&mut s, who, &Intent::new(action, Target::All))
            .unwrap();
        (s, r)
    }

    /// The hearer gave a verdict on a heartening: an agreement calms, a refusal is counted.
    fn asked(s: &Scene, by: ActorId, h: ActorId) -> bool {
        s.society.fear.contains_key(&h)
            || s.society
                .refusals
                .contains_key(&(by, h, AddressKind::Hearten))
    }

    #[test]
    fn an_unreached_ally_needs_no_sheet() {
        let (mut s, boss) = fight_with("deaf_ally", &[2, 4, 5]);
        let deaf = pid(5);
        s.actor_mut(deaf).unwrap().hearing_loss_db = f64::INFINITY;
        // no body weighs nothing: his check sheet cannot be built
        s.actor_mut(deaf).unwrap().sheet.mass_kg = 0.0;
        let (after, r) = said(&s, boss, ActionId::Hearten, 0);
        assert_eq!(r.reason, None);
        assert!(!after.has_gap("society.address.sheet") && !after.has_gap("society.address.check"));
        assert!(asked(&after, boss, pid(2)) && asked(&after, boss, pid(4)));
        assert!(!asked(&after, boss, deaf));
        // with good ears he is asked, and then the sheet is needed
        s.actor_mut(deaf).unwrap().hearing_loss_db = 0.0;
        let (after, r) = said(&s, boss, ActionId::Hearten, 0);
        assert_eq!(r.reason, Some(PortFail::NoBody));
        assert!(after.has_gap("society.address.sheet"));
    }

    #[test]
    fn a_sleeping_ally_is_not_reached_and_makes_no_crowd() {
        let man = person_with(|t| t >= 60);
        let (mut s, boss) = fight_with("sleeping_ally", &[man, 4]);
        // both outrank the speaker: status weight 0, so only a crowd gives a ground
        for h in [pid(man), pid(4)] {
            s.actor_mut(h).unwrap().rank = 3;
        }
        assert!(
            (0..20).any(|k| said(&s, boss, ActionId::Hold, k).1.done),
            "two awake listeners are a crowd"
        );
        s.actor_mut(pid(4)).unwrap().asleep = true;
        for k in 0..20 {
            let (after, r) = said(&s, boss, ActionId::Hold, k);
            assert!(!r.done, "k = {k}: one listener is no crowd");
            assert_eq!(
                after.society.refusals,
                BTreeMap::from([((boss, pid(man), AddressKind::Hold), 1)])
            );
            assert!(after.society.fear.is_empty() && after.society.holding.is_empty());
            assert_eq!(after.effects.len(), s.effects.len());
        }
    }

    #[test]
    fn the_average_conformity_of_a_creature_listener_is_a_gap() {
        let (mut s, boss) = fight_with("creature_ally", &[2]);
        assert!(!said(&s, boss, ActionId::Hearten, 0)
            .0
            .has_gap("society.address.no_traits"));
        let c = ActorId::Creature(CreatureId(7));
        let mut x = crate::scene::SceneActor::person(c, we_core::geo::Xy::new(6.0, 6.0));
        x.side = Some(SideId(1));
        s.actors.insert(c, x);
        assert!(said(&s, boss, ActionId::Hearten, 0)
            .0
            .has_gap_for("society.address.no_traits", c));
    }

    #[test]
    fn job_and_income_give_the_status_ground() {
        let (base, boss) = fight_with("status_ground", &[2]);
        let man = pid(2);
        // by job, with no scene rank on either
        let mut s = base.clone();
        s.actor_mut(boss).unwrap().job = Some("hundred_leader".into());
        s.actor_mut(man).unwrap().job = Some("farmer".into());
        assert_eq!(
            (
                weight(&s, boss, &[man], LandLaw::Communal),
                weight(&s, man, &[boss], LandLaw::Communal)
            ),
            (Ok(1.0), Ok(0.0))
        );
        // the farmer has no ground before the leader, however well he speaks
        let agreed = |who: ActorId| {
            (0..20)
                .filter(|k| said(&s, who, ActionId::Hearten, *k).1.done)
                .count()
        };
        assert_eq!(agreed(man), 0);
        assert!(agreed(boss) > 10);
        // by income against the settlement median
        let mut s = base.clone();
        s.society.median_income = Some(100.0);
        s.actor_mut(boss).unwrap().income = Some(800.0);
        s.actor_mut(man).unwrap().income = Some(50.0);
        assert_eq!(
            (
                weight(&s, boss, &[man], LandLaw::Communal),
                weight(&s, man, &[boss], LandLaw::Communal)
            ),
            (Ok(1.0), Ok(0.0))
        );
        // a status that cannot be derived is a gap and no address, not a middling weight
        s.actor_mut(man).unwrap().income = Some(f64::NAN);
        let (after, r) = said(&s, boss, ActionId::Hearten, 0);
        assert_eq!(r.reason, Some(PortFail::NoBody));
        assert!(after.has_gap("society.address.status") && !asked(&after, boss, man));
    }

    #[test]
    fn a_priest_stands_above_farmers_only_under_feudal_land_law() {
        let (mut s, priest) = fight_with("land_law", &[2, 4]);
        let farmers = [pid(2), pid(4)];
        s.actor_mut(priest).unwrap().job = Some("priest".into());
        for f in farmers {
            s.actor_mut(f).unwrap().job = Some("farmer".into());
        }
        for (law, w, title) in [
            (LandLaw::Feudal, 1.0, Some("father")),
            (LandLaw::Communal, 0.5, None),
            (LandLaw::Private, 0.5, None),
        ] {
            s.society.land_law = Some(law);
            let of_scene = land_law(&mut s);
            assert_eq!(weight(&s, priest, &farmers, of_scene), Ok(w), "{law:?}");
            assert_eq!(
                address_form(&mut s, farmers[0], priest).title.as_deref(),
                title,
                "{law:?}"
            );
            assert!(
                !said(&s, priest, ActionId::Hearten, 0)
                    .0
                    .has_gap("society.no_land_law"),
                "{law:?}"
            );
        }
        // an unknown land law is a gap, for the ground of an address and for the form of address
        s.society.land_law = None;
        assert!(said(&s, priest, ActionId::Hearten, 0)
            .0
            .has_gap("society.no_land_law"));
        assert!(!s.has_gap("society.no_land_law"));
        assert_eq!(address_form(&mut s, farmers[0], priest).title, None);
        assert!(s.has_gap("society.no_land_law"));
    }

    #[test]
    fn an_unlisted_occupation_is_a_townsmans_in_a_feudal_town_and_a_peasants_outside() {
        let mut s = scene("urban_estate");
        let man = crate::fixtures::add(&mut s, 1, 5.0, 5.0);
        for job in [None, Some("no_such_job")] {
            s.actor_mut(man).unwrap().job = job.map(String::from);
            for (urban, law, estate, sign) in [
                (
                    true,
                    LandLaw::Feudal,
                    Estate::Townsfolk,
                    Some("town_clothes"),
                ),
                (
                    false,
                    LandLaw::Feudal,
                    Estate::Peasants,
                    Some("homespun_clothes"),
                ),
                (true, LandLaw::Communal, Estate::Free, None),
            ] {
                s.society.urban = urban;
                let st = status_in(&s, man, law).unwrap();
                assert_eq!(st.estate, estate, "{job:?} {urban} {law:?}");
                if let Some(k) = sign {
                    assert!(st.signs.iter().any(|x| x.as_str() == k), "{:?}", st.signs);
                }
            }
        }
    }

    /// p6 7.7: under the improved rules a concussed listener resists less, under the Python-parity
    /// rules the raw insight counts. The persuader of a scene follows the rules of its world.
    #[test]
    fn the_persuader_of_a_scene_uses_the_check_rules_of_its_world() {
        use we_checks::Rules;
        let (mut s, boss) = fight_with("check_rules", &[2]);
        let man = pid(2);
        s.actor_mut(boss)
            .unwrap()
            .sheet
            .skills
            .insert(SkillId::PERSUASION, 50);
        s.actor_mut(man)
            .unwrap()
            .sheet
            .skills
            .insert(SkillId::INSIGHT, 100);
        let mut dazed = s.clone();
        let wound = Wound::new(
            WoundId(9),
            Some(BodyPart::Head),
            WoundKind::Blunt,
            3,
            crate::fixtures::start(),
        );
        dazed.actor_mut(man).unwrap().sheet.wounds.push(wound);
        let target = |s: &Scene, rules: Rules| {
            let mut s = s.clone();
            s.config.rules = rules;
            let p =
                ChecksPersuader::of_scene(&s, boss, &[man], RollKey::new("check_rules")).unwrap();
            let ground = we_checks::social::Ground {
                kind: we_checks::social::GroundKind::Argument,
                id: GroundId::named("status"),
                weight: 0.5,
            };
            let ask = Ask {
                topic: TopicId::named("hearten"),
                cost: 20.0,
            };
            let (r, _) = p
                .judge
                .persuade(
                    &p.speaker,
                    &p.hearers[&man],
                    &Attitude::new(0),
                    &ask,
                    &[ground],
                    &p.dice,
                    &p.key,
                )
                .unwrap();
            r.check.expect("a ground gives a roll").plan.target
        };
        assert!(target(&dazed, Rules::default()) > target(&s, Rules::default()));
        assert_eq!(
            target(&dazed, Rules::python_parity()),
            target(&s, Rules::python_parity())
        );
    }

    /// The land law makes the status argument worth 30 points or 15 (s04b E.4), so with the same dice
    /// it changes who is heartened.
    #[test]
    fn the_land_law_of_the_scene_moves_the_verdicts_of_an_address() {
        let (mut s, priest) = fight_with("land_law_verdict", &[2]);
        s.actor_mut(priest).unwrap().job = Some("priest".into());
        s.actor_mut(pid(2)).unwrap().job = Some("farmer".into());
        // a middling speaker: at a high skill both targets would lie near the ceiling of the check
        s.actor_mut(priest)
            .unwrap()
            .sheet
            .skills
            .insert(SkillId::PERSUASION, 40);
        let agreed = |law: LandLaw| -> BTreeSet<u32> {
            let heartened = |k: u32| {
                let mut s = s.clone();
                s.society.land_law = Some(law);
                s.seconds = f64::from(k) * 7.0;
                apply_hearten(&mut s, priest, &Intent::new(ActionId::Hearten, Target::All)).done
            };
            (0..100).filter(|k| heartened(*k)).collect()
        };
        let (feudal, communal) = (agreed(LandLaw::Feudal), agreed(LandLaw::Communal));
        assert!(communal.is_subset(&feudal), "{communal:?} {feudal:?}");
        assert!(communal.len() < feudal.len(), "{communal:?} {feudal:?}");
    }

    #[test]
    fn a_speaker_who_cannot_speak_says_nothing() {
        let (mut s, boss) = fight_with("mute_speaker", &[2]);
        infant(&mut s, boss);
        let r = apply_hearten(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All));
        assert_eq!(r, ActionResult::refused(PortFail::NoWords));
        assert!(s.society.refusals.is_empty() && s.society.fear.is_empty());
    }

    #[test]
    fn words_nobody_can_take_in_are_no_refusal() {
        let say = |baby: bool| {
            let (mut s, boss) = fight_with("infant_listener", &[2]);
            if baby {
                infant(&mut s, pid(2));
            }
            // the man outranks the speaker: no ground, so an adult refuses without a roll
            s.actor_mut(pid(2)).unwrap().rank = 1;
            let r = apply_hearten(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All));
            assert!(!r.done);
            assert!(
                r.public.is_some() && r.delegate.is_some(),
                "the words were said aloud"
            );
            (r.reason, s.society.refusals.len())
        };
        assert_eq!(say(true), (Some(PortFail::NoWords), 0));
        assert_eq!(say(false), (None, 1), "a real refusal has no port failure");
    }

    /// Review pass 2 (DECISIONS 29): an order drowned by the noise of a battle is refused and stands
    /// for nobody; it is an outcome of the scene, so `Scene.diag` gets no row.
    #[test]
    fn an_unheard_order_is_refused_without_a_gap() {
        let mut s = scene("order_unheard");
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        let man = add_side(&mut s, 2, 7.0, 5.0, 1);
        {
            let x = s.actor_mut(boss).unwrap();
            x.rank = 3;
            x.command_power = 1.0;
        }
        s.perception.battle_db = Some(110.0);
        let order = Intent::new(ActionId::Order, Target::Actor(man));
        let r = crate::registry::standard()
            .apply(&mut s, boss, &order)
            .unwrap();
        assert!(!r.done);
        // not `NoReach`: the man is under command, he only hears nothing
        assert_eq!(r.reason, Some(PortFail::NoAir));
        assert!(s.society.order_log.is_empty());
        assert!(orders_for(&s, man).is_empty());
        assert!(s.diag.is_empty(), "{:?}", s.diag);
    }

    /// Two sites of countries 1 and 2, whose facts the test gives, with a person of each side.
    fn of_two_countries(
        wars: &[u32],
        allies: &[u32],
        people: &[(u32, SideId)],
    ) -> (
        we_sim::WorldState,
        crate::registry::LinkWorldData,
        Scene,
        Vec<ActorId>,
    ) {
        let (mut st, data) = crate::fixtures::world();
        let set = |v: &[u32]| {
            v.iter()
                .map(|x| PolityId(*x))
                .collect::<BTreeSet<PolityId>>()
        };
        for n in [1u32, 2] {
            let id = we_core::id::SiteId {
                cell: we_core::id::CellId(n),
                nth: 0,
            };
            let mut site = we_sim::SiteState::new(id, 50.0, 10.0, st.now, 1440);
            let country = PolityId(n);
            site.polity = Some(country);
            // only the first country knows of the war or the alliance
            site.polity_now = Some(we_sim::polity::PolityNow {
                year: 1,
                polity: country,
                wars: if n == 1 { set(wars) } else { BTreeSet::new() },
                allies: if n == 1 { set(allies) } else { BTreeSet::new() },
                army: 100,
                conscription: we_contracts::world_acts::LevyWay::Levy,
                guard: 0,
                since: BTreeMap::new(),
                war_year: None,
                food_months: None,
                state: None,
            });
            st.add_site(site);
        }
        let mut s = scene("countries");
        let mut ids = Vec::new();
        for (i, (cell, side)) in people.iter().enumerate() {
            let site = we_core::id::SiteId {
                cell: we_core::id::CellId(*cell),
                nth: 0,
            };
            let p = st
                .add_person(
                    &we_sim::WorldOracles::bare(),
                    we_sim::PersonInit::new(format!("country.{i}"), site),
                )
                .unwrap()
                .0;
            let a = ActorId::Person(p);
            let mut x = SceneActor::person(a, we_core::geo::Xy::new(5.0 + i as f64, 5.0));
            x.side = Some(*side);
            s.actors.insert(a, x);
            ids.push(a);
        }
        (st, data, s, ids)
    }

    /// The people of two countries at war are enemies before anybody strikes; allies and strangers are not.
    #[test]
    fn sides_of_countries_at_war_are_enemies_without_a_fight() {
        use we_contracts::scales::SideRelationKind as K;
        for (wars, allies, want) in [
            (&[2][..], &[][..], Some(K::Enemy)),
            (&[], &[2], Some(K::Ally)),
            (&[], &[], None),
        ] {
            let (mut st, mut data, mut s, who) =
                of_two_countries(wars, allies, &[(1, SideId(1)), (2, SideId(2))]);
            crate::fixtures::give(&mut s, 50, "spear", ItemKind::Weapon, 2.0, who[1]);
            let reg = crate::fixtures::begin(&mut s, &mut st, &mut data);
            assert!(s.fight.is_none());
            assert_eq!(
                s.society
                    .relations
                    .iter()
                    .map(|r| (r.a, r.b, r.kind))
                    .collect::<Vec<_>>(),
                want.map(|k| (SideId(1), SideId(2), k))
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            reg.perceive(&mut s, &mut Percepts::new()).unwrap();
            assert_eq!(
                side_guess(&s, who[0], who[1]) == SideGuess::Enemy,
                want == Some(K::Enemy),
                "{want:?}"
            );
        }
    }

    #[test]
    fn a_side_of_soldiers_has_the_task_of_its_war() {
        let (side, other) = (SideId(1), SideId(2));
        let (mut st, mut data, mut s, who) =
            of_two_countries(&[2], &[], &[(1, side), (1, side), (1, other), (1, other)]);
        for (a, enemy) in who.iter().zip([2u32, 2, 2, 3]) {
            let p = a.person().unwrap();
            st.people.get_mut(p).unwrap().ext.squad = Some(we_sim::polity::SquadMembership {
                unit: format!("{enemy}:0"),
                rank: we_sim::polity::Rank::Private,
                leader: p,
                enemy: PolityId(enemy),
                kit: false,
            });
        }
        crate::fixtures::begin(&mut s, &mut st, &mut data);
        let task = |sd: SideId| spec_of(&s, sd).unwrap().task.as_str().to_string();
        assert_eq!(
            (task(side), task(other)),
            ("war:2".to_string(), "none".to_string())
        );
    }

    /// A newer word replaces the older ones, and one decision closes them all.
    #[test]
    fn one_decision_answers_every_standing_word() {
        let mut s = scene("asked");
        let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
        let man = add_side(&mut s, 2, 6.0, 5.0, 1);
        {
            let x = s.actor_mut(boss).unwrap();
            (x.rank, x.command_power) = (3, 1.0);
        }
        let come = AskedAct::Link {
            action: ActionId::Approach,
            target: Target::Actor(boss),
        };
        let go = AskedAct::Leave { to: PlaceId(7) };
        ask(&mut s, boss, man, true, come.clone());
        ask(&mut s, boss, man, true, go.clone());
        assert_eq!(orders_for(&s, man).len(), 2);
        assert_eq!(answer_to(&s, man, boss), None, "not decided yet");
        assert!(s.society.order_log.iter().all(|o| o.order));
        mark_order(&mut s, man, true);
        assert!(orders_for(&s, man).is_empty());
        assert_eq!(answer_to(&s, man, boss), Some(true));
        assert!(
            s.society.order_log[0].obeyed.is_empty(),
            "the older word lapsed unanswered"
        );
        // whom he does not command he only asks
        ask(&mut s, man, boss, true, come);
        assert!(!s.society.order_log.last().unwrap().order);
        // who cannot take in the words is asked nothing
        for (who, lang) in [(boss, 1), (man, 2)] {
            s.actor_mut(who).unwrap().langs = vec![(
                we_contracts::keys::LangId(lang),
                we_contracts::scales::LangLevel::Native,
            )];
        }
        let n = s.society.order_log.len();
        ask(&mut s, boss, man, true, go.clone());
        assert_eq!(s.society.order_log.len(), n);
        // what he agreed to is taken once
        s.society.agreed.insert(man, go);
        assert_eq!(
            (leave_agreed(&mut s, man), leave_agreed(&mut s, man)),
            (Some(PlaceId(7)), None)
        );
        s.society.agreed.insert(
            man,
            AskedAct::Link {
                action: ActionId::Drop,
                target: Target::None,
            },
        );
        assert_eq!(leave_agreed(&mut s, man), None);
        assert!(
            s.society.agreed.contains_key(&man),
            "another act stays agreed"
        );
    }

    #[test]
    fn a_stranger_does_only_what_costs_nothing() {
        assert!([
            ActionId::Approach,
            ActionId::FireQuench,
            ActionId::PressWound,
            ActionId::Drop
        ]
        .into_iter()
        .all(plain_favour));
        assert!(![ActionId::Order, ActionId::Hearten, ActionId::CaptiveBind]
            .into_iter()
            .any(plain_favour));
        let mut s = scene("hostile");
        let (a, b, c) = (
            add_side(&mut s, 1, 5.0, 5.0, 1),
            add_side(&mut s, 2, 6.0, 5.0, 2),
            crate::fixtures::add(&mut s, 3, 7.0, 5.0),
        );
        assert!(hostile(&s, a, b) && !hostile(&s, a, a) && !hostile(&s, a, c));
    }

    /// A people that speaks by scent needs no voice; a mind that forms no words has none in any channel.
    #[test]
    fn a_people_without_a_voice_can_still_speak() {
        let mut s = scene("scent-speech");
        let a = crate::fixtures::add(&mut s, 1, 5.0, 5.0);
        let sheet = |s: &Scene| we_fight::kernel::actor_of(&s.actors[&a].sheet).unwrap();
        assert!(can_speak(&s.actors[&a], &sheet(&s)));
        // the voice is gone, the mind is not
        let voiceless = we_contracts::fight::SheetState {
            strength: 1.0,
            speed: 1.0,
            reaction: 1.0,
            agility: 1.0,
            fine: 1.0,
            endurance: 1.0,
            speech: 0.0,
            cognition: 1.0,
            vision: 1.0,
            hearing: 1.0,
            fatigue: 0.0,
        };
        s.actor_mut(a).unwrap().sheet.state = Some(voiceless);
        assert!(!can_speak(&s.actors[&a], &sheet(&s)));
        crate::fixtures::make_native(&mut s, a, 7, "many_legged");
        assert!(can_speak(&s.actors[&a], &sheet(&s)));
        s.actor_mut(a).unwrap().sheet.state = Some(we_contracts::fight::SheetState {
            cognition: 0.0,
            ..voiceless
        });
        assert!(!can_speak(&s.actors[&a], &sheet(&s)));
    }
}
