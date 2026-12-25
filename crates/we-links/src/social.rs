//! Society glue, second part (w2 3.9): social profiles and side signs, side guesses on what was
//! noticed, orders (reach, fading), group address (hearten / hold / charge / incite / intimidate)
//! through 'we_society::address', and the queries other systems use (w2 4): side_guess,
//! orders_for, fear_shift, cohesion_of, can_fight.

use crate::attend;
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::ActionDecl;
use crate::scene::{ActionResult, Intent, Moves, Percepts, Scene, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::Effect;
use we_contracts::keys::{GroupId, SideId, SignKey};
use we_contracts::perception::PerceptSource;
use we_contracts::scales::{Feel, HearLevel, ItemKind, PersonSlot, Volume};
use we_contracts::social::{SideSign, SideSpec};
use we_core::id::ActorId;
use we_society::address::{address_group, AddressKind, Hearer, KeyedPersuader};
use we_society::culture::CulturePack;
use we_society::scene as soc;
use we_society::sides::Stance;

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

/// One order given in the scene (w2 2.9 OrderRec).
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
}

fn key(k: &str) -> Option<SignKey> {
    SignKey::new(k).ok()
}

/// Gear signs of an actor: a weapon in hand, sheath, belt or on the back; any armour worn.
pub fn gear_signs(s: &Scene, a: ActorId) -> Vec<SignKey> {
    let mut out = Vec::new();
    let Some(x) = s.actor(a) else { return out };
    let weapon = s.items.values().any(|i| (i.weapon.is_some() || i.kind == ItemKind::Weapon) && (x.holds(i.id) || (i.holder == Some(a) && matches!(i.slot, Some(PersonSlot::Hand | PersonSlot::Sheath | PersonSlot::Belt | PersonSlot::Back)))));
    if weapon {
        out.extend(key(SIGN_WEAPON));
    }
    if s.items.values().any(|i| i.kind == ItemKind::Armor && i.holder == Some(a) && i.worn) {
        out.extend(key(SIGN_ARMOR));
    }
    out
}

/// Scene start: profiles, side specs from the members' signs and native speech, relations
/// (every pair hostile when the scene is a fight).
pub fn start(s: &mut Scene) {
    let pack = CulturePack::default_pack();
    let mut members: BTreeMap<SideId, Vec<Vec<SideSign>>> = BTreeMap::new();
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    for a in ids {
        let signs = gear_signs(s, a);
        let Some(x) = s.actor(a) else { continue };
        let native = x.native.and_then(|l| u32::try_from(l.0).ok());
        if let Some(side) = x.side {
            members.entry(side).or_default().push(soc::person_signs(&signs, native, pack));
        }
        let prof = SocialProfile { signs, rank: x.rank, literate: x.literate, job: x.job.clone() };
        s.society.prof.insert(a, prof);
    }
    let specs = soc::side_specs(&members, &BTreeMap::new(), pack.side_sign_share);
    let sides: Vec<SideId> = specs.keys().copied().collect();
    s.society.relations = soc::relations_of(&sides, s.fight.is_some(), &|_, _| None);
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
        let srcs: BTreeSet<ActorId> = list.iter().filter_map(|x| if let PerceptSource::Actor(a) = x.src { Some(a) } else { None }).collect();
        for o in srcs {
            let Some(other) = s.actor(o) else { continue };
            let (sight, heard) = attend::best_levels(list, o);
            let g = match other.side.and_then(|sd| spec_of(s, sd)) {
                Some(spec) => match soc::guess(me.side, spec, sight, heard, &s.society.specs, &s.society.relations) {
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
    s.society.guess.get(&(obs, other)).copied().unwrap_or(SideGuess::Unknown)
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
    let top = s.actors.values().filter(|o| (same_group && o.group == x.group) || (!same_group && o.side == x.side)).map(|o| o.rank).max().unwrap_or(0);
    Some(if x.rank >= top { CommandWord::Commander } else { CommandWord::Senior })
}

fn under_command(s: &Scene, a: ActorId) -> Vec<ActorId> {
    s.actors.values().filter(|o| o.pos.is_some() && commands(s, a, o.id).is_some()).map(|o| o.id).collect()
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
    let reached = we_society::command::reaches(&recipients, &heard, &|p| ok.contains(&p), &BTreeSet::new());
    let mut from = BTreeMap::new();
    for r in &reached {
        if s.actor(*r).is_some_and(|x| x.known.contains_key(&a)) {
            if let Some(w) = commands(s, a, *r) {
                from.insert(*r, w);
            }
        }
    }
    let done = !reached.is_empty();
    s.society.order_log.push(OrderRec { by: a, reached, moment: s.moment, until_s: i.amount.map(|d| s.seconds + d.max(0.0)), done: BTreeSet::new(), from, obeyed: BTreeMap::new() });
    ActionResult { done, feel: Some(if done { Feel::Done } else { Feel::Partial }), public: Some(SceneEventKind::OrderGiven), target: i.target.clone(), delegate: Some(crate::scene::Delegate::Speech { volume: i.volume.unwrap_or(Volume::Normal) }), ..Default::default() }
}

/// Orders standing for a recipient: reached, not past 'until', not yet answered.
pub fn orders_for(s: &Scene, pid: ActorId) -> Vec<&OrderRec> {
    s.society.order_log.iter().filter(|o| o.reached.contains(&pid) && !o.done.contains(&pid) && o.until_s.is_none_or(|u| s.seconds < u)).collect()
}

/// Marks the newest standing order of a recipient as obeyed or balked (the utility policy).
pub fn mark_order(s: &mut Scene, pid: ActorId, obeyed: bool) {
    let now = s.seconds;
    if let Some(o) = s.society.order_log.iter_mut().rev().find(|o| o.reached.contains(&pid) && !o.done.contains(&pid) && o.until_s.is_none_or(|u| now < u)) {
        o.obeyed.insert(pid, obeyed);
    }
}

/// Resolve: an order fades for a recipient after that recipient's next move (w2 3.9).
pub fn fade_orders(s: &mut Scene, moves: &Moves) {
    let m = s.moment;
    for o in s.society.order_log.iter_mut().filter(|o| o.moment < m) {
        for a in &o.reached {
            if moves.get(a).is_some_and(|mv| mv.action.is_some() || mv.fight.is_some() || mv.verb.is_some()) {
                o.done.insert(*a);
            }
        }
    }
}

/// Fear shift of a person from the words addressed to them (points on the 0..100 fear scale;
/// negative = heartened). Consumed by the fight morale port.
pub fn fear_shift(s: &Scene, pid: ActorId) -> f64 {
    s.society.fear.get(&pid).copied().unwrap_or(0.0)
}

/// \[NEW\] Cohesion of a group, 0..1: the mean mutual closeness of its present members (ties
/// -100..100 mapped to 0..1; no tie = neutral 0.5; one member = 0.5).
pub fn cohesion_of(s: &Scene, gid: GroupId) -> f64 {
    let m: Vec<&crate::scene::SceneActor> = s.actors.values().filter(|a| a.group == Some(gid)).collect();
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
    s.actor(pid).is_some_and(|x| x.alive && !x.bound) && !s.society.captives.contains_key(&pid)
}

fn enemies(s: &Scene, a: ActorId) -> Vec<ActorId> {
    let side = s.actor(a).and_then(|x| x.side);
    s.actors.values().filter(|o| o.id != a && o.alive && o.pos.is_some() && o.beast.is_none() && side.is_some() && o.side.is_some() && o.side != side).map(|o| o.id).collect()
}

fn own(s: &Scene, a: ActorId) -> Vec<ActorId> {
    let side = s.actor(a).and_then(|x| x.side);
    s.actors.values().filter(|o| o.id != a && o.alive && o.pos.is_some() && side.is_some() && o.side == side).map(|o| o.id).collect()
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

/// \[NEW\] Status weight of a speaker among hearers from rank: the share of hearers of lower rank
/// (equal rank counts half), the shape of 'we_society::status::weight'.
fn weight(s: &Scene, a: ActorId, hearers: &[ActorId]) -> f64 {
    if hearers.is_empty() {
        return 0.5;
    }
    let r = s.actor(a).map_or(0, |x| x.rank);
    let mut w = 0.0;
    for h in hearers {
        let hr = s.actor(*h).map_or(0, |x| x.rank);
        w += if hr < r {
            1.0
        } else if hr == r {
            0.5
        } else {
            0.0
        };
    }
    w / hearers.len() as f64
}

/// Group address (w2 3.9): hearers = the own side (or the single target of an intimidation), with
/// trust from their ties, heard as words and understood; per hearer a fear delta (accumulated,
/// the fight morale reads it as a shift) and tie shifts. Key "society:{seconds}:{actor}:{kind}".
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
        let lvl = heard.get(h).copied().unwrap_or(HearLevel::None);
        let understood = attend::follows(s, a, *h, lvl);
        let trust = s.actor(*h).and_then(|x| x.ties.get(&a)).map_or(0, |t| i32::from(t.1));
        hearers.push(Hearer { id: *h, trust, conformity_t: 50.0, heard: lvl == HearLevel::Words, understood, refusals: s.society.refusals.get(h).copied().unwrap_or(0) });
    }
    let w = weight(s, a, &hearers_ids);
    let st = s.key_stream(("society", s.seconds.floor() as i64, a, name));
    let persuader = KeyedPersuader { seed: st.u64("seed"), nonce: st.u64("nonce") };
    let res = address_group(w, &hearers, kind, &persuader);
    let mut any = false;
    for (h, r) in &res {
        if r.agreed {
            any = true;
        }
        s.society.refusals.insert(*h, r.refusals);
        if r.fear != 0.0 {
            let e = s.society.fear.entry(*h).or_insert(0.0);
            *e = (*e + r.fear).clamp(-100.0, 100.0);
        }
        if let (Some(hp), Some(ap)) = (h.person(), a.person()) {
            for (scale, d) in &r.ties {
                if *d != 0 {
                    s.effects.push(Effect::Tie { a: hp, b: ap, scale: *scale, delta: (*d).clamp(-100, 100) as i8 });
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
    ActionResult { done: any, feel: Some(if any { Feel::Done } else { Feel::Partial }), public: Some(SceneEventKind::Addressed { kind: name.to_string() }), target: i.target.clone(), delegate: Some(crate::scene::Delegate::Speech { volume: i.volume.unwrap_or(Volume::Loud) }), ..Default::default() }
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
        ActionDecl { id: ActionId::Order, offer: Some(offer_order), apply: apply_order, hidden: false },
        ActionDecl { id: ActionId::Hearten, offer: Some(offer_own), apply: apply_hearten, hidden: false },
        ActionDecl { id: ActionId::Hold, offer: Some(offer_own), apply: apply_hold, hidden: false },
        ActionDecl { id: ActionId::Charge, offer: Some(offer_own), apply: apply_charge, hidden: false },
        ActionDecl { id: ActionId::Incite, offer: Some(offer_own), apply: apply_incite, hidden: false },
        ActionDecl { id: ActionId::Intimidate, offer: Some(offer_intimidate), apply: apply_intimidate, hidden: false },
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
/// urban place), then the culture's rule: polite and titled only upward and never between kin
/// (the kin term comes from the world at scene start, `society::load_kin`). A status that
/// cannot be derived is a gap and the plain form.
pub fn address_form(s: &mut Scene, a: ActorId, b: ActorId) -> we_society::status::AddressForm {
    use we_society::status::{self, AddressForm, StatusCtx, StatusInput};
    let pack = we_society::culture::CulturePack::default_pack();
    let input = |s: &Scene, x: ActorId| -> StatusInput {
        let me = s.actor(x);
        let rank = me.map_or(0, |p| p.rank);
        let job = s.society.prof.get(&x).and_then(|p| p.job.clone()).or_else(|| me.and_then(|p| p.job.clone()));
        StatusInput { occupation: job, post: post_of(rank), income: me.and_then(|p| p.income), age_y: me.map(|p| p.sheet.age_years), sex: me.and_then(|p| p.sheet.sex), ..Default::default() }
    };
    // the place: estates exist under the default (customary) land law; a town scene is urban
    let ctx = StatusCtx { urban: s.place_tags.contains("urban"), median_income: s.society.median_income, ..StatusCtx::default() };
    // what b is to a (the kin term silences titles between kin)
    let kin = s.actor(a).and_then(|x| x.kin.get(&b).copied());
    match (status::status_of(&input(s, a), &ctx, pack), status::status_of(&input(s, b), &ctx, pack)) {
        (Ok(sa), Ok(sb)) => status::address_form(&sa, &sb, None, kin, pack),
        _ => {
            s.gap(LinkId::Society, "society.no_status", a);
            AddressForm { polite: false, title: None }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add_side, scene};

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
        let r = crate::registry::standard().apply(&mut s, boss, &order).unwrap();
        assert!(!r.done);
        // not `NoReach`: the man is under command, he only hears nothing
        assert_eq!(r.reason, Some(PortFail::NoAir));
        assert!(s.society.order_log.is_empty());
        assert!(orders_for(&s, man).is_empty());
        assert!(s.diag.is_empty(), "{:?}", s.diag);
    }
}
