//! Touch and hands (w2 3.12, link_touch / link_gear_hands / link_approach): approach a person, touch,
//! check breath, press a wound; draw, stow and drop with their own durations (bug 7.13 fixed: drop has
//! its own time, not the grab time).

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::{ActionDecl, HandMove, Link, LinkWorld};
use crate::scene::{ActionResult, Intent, Moves, Percepts, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::Effect;
use we_contracts::keys::ItemId;
use we_contracts::perception::{Percept, PerceptSource, WhatKey};
use we_contracts::scales::{
    AidKind, BearingKey, Degree, Feel, PerceptFlag, PerceptLevel, PersonSlot, TouchLevel,
};
use we_core::id::ActorId;

/// An approach has arrived inside Hall's social distance, m (Hall 1966: 3.66 m; w2 3.12).
pub const APPROACH_STOP_M: f64 = geom::HALL_SOCIAL_M;
/// Bleeding multiplier of a pressed wound (w2 3.12 PRESS_FACTOR).
pub const PRESS_FACTOR: f64 = 0.2;

/// What a breathing check finds (w2 3.12; a private feel of the checker).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreathSign {
    NotBreathing,
    Hoarse,
    Breathing,
    Holding,
    Normal,
}

/// The breathing of a person as a toucher finds it: dead or no breath -> not breathing; unconscious
/// -> hoarse (gasping, choking, coughing) or breathing; holding the breath; else normal.
pub fn breath_sign(s: &Scene, b: ActorId) -> BreathSign {
    let Some(x) = s.actor(b) else {
        return BreathSign::NotBreathing;
    };
    let holding = x.breath_held && !x.unconscious;
    if !x.alive || (x.breath == we_contracts::scales::Breath::None && !holding) {
        BreathSign::NotBreathing
    } else if x.unconscious {
        if x.hoarse || x.breath == we_contracts::scales::Breath::Gasping {
            BreathSign::Hoarse
        } else {
            BreathSign::Breathing
        }
    } else if x.breath_held {
        BreathSign::Holding
    } else if x.hoarse {
        BreathSign::Hoarse
    } else {
        BreathSign::Normal
    }
}

/// Pressure on the wounds of an actor this moment: wound -> bleeding multiplier (w2 4 press_of;
/// consumed by the body's bleeding step, valid for one moment).
pub fn press_of(s: &Scene, actor: ActorId) -> BTreeMap<we_contracts::keys::WoundId, f64> {
    s.touch.press.get(&actor).cloned().unwrap_or_default()
}

/// Touch store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct TouchState {
    /// Touches of the moment: (by, on).
    pub touches: Vec<(ActorId, ActorId)>,
    /// Approaches under way: who -> whom.
    #[serde(with = "we_contracts::validate::pairs")]
    pub approaches: BTreeMap<ActorId, ActorId>,
    /// Hand moves under way (draw / stow / drop timing).
    pub hand: BTreeMap<ItemId, HandMove>,
    /// One-moment body actions: pressed wounds per body (cleared at the start of every moment).
    #[serde(with = "we_contracts::validate::pairs")]
    pub press: BTreeMap<ActorId, BTreeMap<we_contracts::keys::WoundId, f64>>,
    /// Slot each drawn item came from (stow puts it back there, w2 3.12).
    pub origin: BTreeMap<ItemId, PersonSlot>,
    /// Last breathing check of each checker: (whom, what was found).
    #[serde(with = "we_contracts::validate::pairs")]
    pub breath: BTreeMap<ActorId, (ActorId, BreathSign)>,
}

fn reach(s: &Scene, a: ActorId, b: ActorId) -> bool {
    s.dist(a, b).is_some_and(|d| {
        d <= geom::FIST_REACH_M
            + s.actor(a).map_or(0.2, |x| x.r_body())
            + s.actor(b).map_or(0.2, |x| x.r_body())
    })
}

fn able(s: &Scene, a: ActorId) -> bool {
    s.actor(a).is_some_and(|x| x.able() && !x.bound)
}

/// Approach (no fight): people on the arena farther than Hall's social distance, when the actor can
/// walk (on the arena, not lying, not bound, walk speed > 0).
fn offer_approach(s: &Scene, a: ActorId) -> Vec<Target> {
    let Some(me) = s.actor(a) else { return vec![] };
    if s.fight_live() || !able(s, a) || me.lying() || !me.walk_ms.is_some_and(|v| v > 0.0) {
        return vec![];
    }
    s.actors
        .values()
        .filter(|o| {
            o.id != a && o.pos.is_some() && s.dist(a, o.id).is_some_and(|d| d > APPROACH_STOP_M)
        })
        .map(|o| Target::Actor(o.id))
        .collect()
}

/// Approach: walk toward the person by walk_speed x step_s, stopping at body contact (the two body
/// radii); arrived iff the distance is within Hall's social distance, else still going.
fn apply_approach(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = i.target.actor() else {
        return ActionResult::refused(PortFail::NoReach);
    };
    if s.fight_live() || s.actor(a).is_some_and(|x| x.lying() || x.bound) {
        return ActionResult::refused(PortFail::NoBody);
    }
    let (Some(p), Some(q)) = (s.pos(a), s.pos(b)) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    let Some(v) = s.actor(a).and_then(|x| x.walk_ms).filter(|v| *v > 0.0) else {
        s.gap(LinkId::Approach, "approach.walk", a.to_string());
        return ActionResult::refused(PortFail::NoBody);
    };
    let contact = s.actor(a).map_or(0.2, |x| x.r_body()) + s.actor(b).map_or(0.2, |x| x.r_body());
    let d = p.dist(q);
    let step = (v * s.step_s).min((d - contact).max(0.0));
    s.set_pos(a, geom::toward(p, q, step));
    let arrived = s.dist(a, b).is_some_and(|d| d <= APPROACH_STOP_M + 1e-6);
    if arrived {
        s.touch.approaches.remove(&a);
        ActionResult::done(Feel::Done).on(Target::Actor(b))
    } else {
        s.touch.approaches.insert(a, b);
        ActionResult::going().on(Target::Actor(b))
    }
}

/// Touch needs a free hand of who has hands by nature (a lost one counts as none); a beast touches without.
fn offer_touch(s: &Scene, a: ActorId) -> Vec<Target> {
    if !able(s, a)
        || s.actor(a)
            .is_some_and(|x| x.free_hands() == 0 && !x.lost_hands.is_empty())
    {
        return vec![];
    }
    s.actors
        .keys()
        .filter(|b| **b != a && reach(s, a, **b))
        .map(|b| Target::Actor(*b))
        .collect()
}

/// The person a touch verb is meant for (w2 3.12 target resolution): a named person is that
/// person; no name (a pronoun, Target::None) is the single other person on the arena, else the
/// nearest one (ties by id).
pub fn resolve_person(s: &Scene, a: ActorId, t: &Target) -> Option<ActorId> {
    if let Some(b) = t.actor() {
        return Some(b);
    }
    if !matches!(t, Target::None) {
        return None;
    }
    let others: Vec<ActorId> = s
        .actors
        .values()
        .filter(|o| o.id != a && o.pos.is_some() && o.beast.is_none())
        .map(|o| o.id)
        .collect();
    match others.as_slice() {
        [] => None,
        [one] => Some(*one),
        _ => s
            .nearest_where(a, |o| o.pos.is_some() && o.beast.is_none())
            .map(|(b, _)| b),
    }
}

fn apply_touch(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = resolve_person(s, a, &i.target).filter(|b| reach(s, a, *b)) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    s.touch.touches.push((a, b));
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::Touch),
        target: Target::Actor(b),
        ..Default::default()
    }
}

/// Check breathing: the toucher learns how the person breathes (private: recorded for the checker).
fn apply_breath(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(b) = resolve_person(s, a, &i.target).filter(|b| reach(s, a, *b)) else {
        return ActionResult::refused(PortFail::NoReach);
    };
    s.touch.touches.push((a, b));
    let sign = breath_sign(s, b);
    s.touch.breath.insert(a, (b, sign));
    ActionResult {
        done: true,
        feel: Some(if sign == BreathSign::NotBreathing {
            Feel::Partial
        } else {
            Feel::Done
        }),
        target: Target::Actor(b),
        ..Default::default()
    }
}

/// The strongest bleeding wound of a body (bleed_ml_min > 0 and finite; ties by id). A wound whose
/// bleeding is not a valid number is skipped.
fn bleeding(s: &Scene, b: ActorId) -> Option<we_contracts::keys::WoundId> {
    s.actor(b)?
        .sheet
        .wounds
        .iter()
        .filter(|w| w.bleed_ml_min.is_finite() && w.bleed_ml_min > 0.0)
        .max_by(|x, y| {
            x.bleed_ml_min
                .total_cmp(&y.bleed_ml_min)
                .then(y.id.cmp(&x.id))
        })
        .map(|w| w.id)
}

/// Press: an own bleeding wound (or of a person in reach) and at least one free hand.
fn offer_press(s: &Scene, a: ActorId) -> Vec<Target> {
    if !able(s, a) || s.actor(a).is_some_and(|x| x.free_hands() == 0) {
        return vec![];
    }
    s.actors
        .keys()
        .filter(|b| (**b == a || reach(s, a, **b)) && bleeding(s, **b).is_some())
        .map(|b| {
            if *b == a {
                Target::Myself
            } else {
                Target::Actor(*b)
            }
        })
        .collect()
}

/// Press a wound: the strongest bleeding wound bleeds at PRESS_FACTOR for this moment only (a
/// one-moment body action read by the bleeding step through 'press_of'), plus an Aid effect.
fn apply_press(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    // a named person; Myself; no name: oneself when bleeding, else the nearest person (w2 3.12)
    let b = match &i.target {
        Target::Actor(b) => *b,
        Target::None if bleeding(s, a).is_none() => {
            resolve_person(s, a, &Target::None).unwrap_or(a)
        }
        _ => a,
    };
    let offered = offer_press(s, a);
    if !(offered.contains(&Target::Actor(b)) || (b == a && offered.contains(&Target::Myself))) {
        return ActionResult::refused(PortFail::NoReach);
    }
    let Some(w) = bleeding(s, b) else {
        return ActionResult::refused(PortFail::NoBody);
    };
    s.touch.press.entry(b).or_default().insert(w, PRESS_FACTOR);
    s.effects.push(Effect::Aid {
        who: b,
        wound: w,
        kind: AidKind::Press,
        degree: Degree::Success,
    });
    ActionResult::done(Feel::Done).on(Target::Actor(b))
}

/// Touch percepts of the moment go to the touched person (and wake a sleeper).
fn touch_percepts(s: &mut Scene, p: &mut Percepts) {
    let t = std::mem::take(&mut s.touch.touches);
    for (by, on) in t {
        let asleep = s.actor(on).is_some_and(|x| x.asleep);
        let mut flags = vec![];
        if asleep {
            flags.push(PerceptFlag::Woke);
        }
        let what = WhatKey::new("touched").map(|w| vec![w]).unwrap_or_default();
        let dist_m = s.pos(by).zip(s.pos(on)).map(|(q, me)| me.dist(q));
        p.entry(on).or_default().push(Percept {
            src: PerceptSource::Actor(by),
            level: PerceptLevel::Touch(TouchLevel::Touch),
            bearing: BearingKey::Near,
            what,
            traits: vec![],
            flags,
            strength: 1.0,
            dist_m,
            place: Some(s.place),
        });
    }
}

/// The touch link.
pub struct TouchLink;

impl Link for TouchLink {
    fn id(&self) -> LinkId {
        LinkId::Touch
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.touch = TouchState::default();
        // moves carried from the last scene: one whose ready time was dropped at that scene's end
        // is complete in the world (w2 2.10) and is finished now (the item ends in the hand or the
        // slot); one still timed goes on from its remaining time
        let moves: Vec<(ItemId, HandMove)> = w
            .data
            .hand_moves
            .iter()
            .filter(|(i, _)| s.items.contains_key(i))
            .map(|(i, m)| (*i, m.clone()))
            .collect();
        for (i, m) in moves {
            match m.ready_s {
                Some(r) if r > 0.0 => {
                    s.touch.hand.insert(i, m);
                }
                _ => {
                    let held = s.actor(m.actor).is_some_and(|x| x.holds(i));
                    if m.draw != held {
                        finish_hand(s, i, &m);
                    }
                }
            }
        }
        Ok(())
    }
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        // one-moment body actions end with their moment (w2 3.1)
        s.touch.press.clear();
        // finished hand moves
        let dt = s.step_s;
        let mut done = Vec::new();
        for (i, m) in s.touch.hand.iter_mut() {
            if let Some(r) = m.ready_s.as_mut() {
                *r -= dt;
                if *r <= 0.0 {
                    done.push(*i);
                }
            }
        }
        for i in done {
            if let Some(m) = s.touch.hand.remove(&i) {
                finish_hand(s, i, &m);
            }
        }
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        let mut p: Percepts = BTreeMap::new();
        touch_percepts(s, &mut p);
        let mut out = Vec::new();
        for (on, list) in p {
            if list.iter().any(|x| x.flags.contains(&PerceptFlag::Woke)) {
                if let Some(x) = s.actor_mut(on) {
                    x.asleep = false;
                    out.push(SceneEvent::new(SceneEventKind::Woke, Some(on), s.moment).private());
                }
            }
            s.perception.last.entry(on).or_default().extend(list);
        }
        Ok(out)
    }
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        let keep: Vec<ItemId> = w
            .data
            .hand_moves
            .keys()
            .copied()
            .filter(|i| s.items.contains_key(i))
            .collect();
        for i in keep {
            w.data.hand_moves.remove(&i);
        }
        // the scene end drops 'ready': the move is complete in the world (w2 2.10)
        for (i, mut m) in std::mem::take(&mut s.touch.hand) {
            m.ready_s = None;
            finish_hand(s, i, &m);
            w.data.hand_moves.insert(i, m);
        }
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![
            ActionDecl {
                id: ActionId::Touch,
                offer: Some(offer_touch),
                apply: apply_touch,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::CheckBreath,
                offer: Some(offer_touch),
                apply: apply_breath,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::PressWound,
                offer: Some(offer_press),
                apply: apply_press,
                hidden: false,
            },
        ]
    }
}

/// The approach link.
pub struct ApproachLink;

impl Link for ApproachLink {
    fn id(&self) -> LinkId {
        LinkId::Approach
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl {
            id: ActionId::Approach,
            offer: Some(offer_approach),
            apply: apply_approach,
            hidden: false,
        }]
    }
}

fn finish_hand(s: &mut Scene, i: ItemId, m: &HandMove) {
    if m.draw {
        // an item of n grips fills n free hands (a two-handed weapon takes both)
        if !s.take_in_hands(m.actor, i) {
            return;
        }
        if let Some(it) = s.items.get_mut(&i) {
            it.slot = Some(PersonSlot::Hand);
        }
    } else {
        // stow: out of the hand into the slot
        if let Some(x) = s.actor_mut(m.actor) {
            for h in x.hands.iter_mut() {
                if *h == Some(i) {
                    *h = None;
                }
            }
        }
        if let Some(it) = s.items.get_mut(&i) {
            it.slot = m
                .from
                .or_else(|| we_sim::gear::stow_slot(&it.spec, it.kind))
                .or(Some(PersonSlot::Bag));
        }
    }
}

/// Where he puts a thing out of the hand: back to the slot it was drawn from in this scene, unless that was a bag it does
/// not fit in, else where its kind is carried (`we_sim::gear::stow_slot`). None = nowhere, he can only lay it down.
pub(crate) fn stow_to(s: &Scene, i: ItemId) -> Option<PersonSlot> {
    let it = s.items.get(&i)?;
    let from = s.touch.origin.get(&i).copied();
    from.filter(|sl| *sl != PersonSlot::Bag || !we_sim::gear::too_big_for_bag(&it.spec))
        .or_else(|| we_sim::gear::stow_slot(&it.spec, it.kind))
}

/// What is in his hands, has a place on him and is not on its way there already.
fn offer_stow(s: &Scene, a: ActorId) -> Vec<Target> {
    offer_held(s, a)
        .into_iter()
        .filter(|t| {
            t.item()
                .is_some_and(|i| !s.touch.hand.contains_key(&i) && stow_to(s, i).is_some())
        })
        .collect()
}

/// The carried things he can draw now: as many hands free as the thing needs.
pub(crate) fn offer_draw(s: &Scene, a: ActorId) -> Vec<Target> {
    let free = s.actor(a).map_or(0, |x| x.free_hands());
    if !able(s, a) || free == 0 {
        return vec![];
    }
    s.carried_items(a)
        .into_iter()
        .filter(|i| {
            s.items.get(i).is_some_and(|x| {
                !x.worn
                    && usize::from(x.grips.max(1)) <= free
                    && x.slot
                        .is_some_and(|sl| sl != PersonSlot::Hand && sl != PersonSlot::Worn)
            }) && !s.touch.hand.contains_key(i)
        })
        .map(Target::Item)
        .collect()
}

/// Draw: from the slot into a free hand after the time his hands need for the slot (`Intent.hands`).
/// Without that time (the host knows no body of his) nothing is drawn: a gap, never a stand-in time.
fn apply_draw(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i
        .target
        .item()
        .filter(|x| offer_draw(s, a).contains(&Target::Item(*x)))
    else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let from = s.items.get(&it).and_then(|x| x.slot);
    let Some(t) = from.and_then(|sl| i.hands.as_ref()?.draw.get(&sl).copied()) else {
        s.gap(LinkId::GearHands, "hands.draw_s", it.to_string());
        return ActionResult::refused(PortFail::NoItem);
    };
    let grips = s.items.get(&it).map_or(1, |x| usize::from(x.grips.max(1)));
    if s.actor(a).is_some_and(|x| x.free_hands() < grips) {
        return ActionResult::refused(PortFail::NoBody);
    }
    if let Some(sl) = from {
        s.touch.origin.insert(it, sl);
    }
    let m = HandMove {
        actor: a,
        draw: true,
        ready_s: Some(t),
        from,
    };
    if t <= s.step_s {
        finish_hand(s, it, &m);
        return ActionResult {
            done: true,
            feel: Some(Feel::Done),
            seconds: Some(t),
            target: Target::Item(it),
            ..Default::default()
        };
    }
    s.touch.hand.insert(
        it,
        HandMove {
            ready_s: Some(t - s.step_s),
            ..m
        },
    );
    ActionResult {
        done: false,
        feel: Some(Feel::Going),
        seconds: Some(t),
        target: Target::Item(it),
        ..Default::default()
    }
}

fn offer_held(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.alive && x.pos.is_some()) {
        return vec![];
    }
    s.held_items(a).into_iter().map(Target::Item).collect()
}

/// Stow: back into its slot, after the time his hands need for that (`Intent.hands`, as for a draw).
fn apply_stow(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i.target.item().filter(|x| s.held_items(a).contains(x)) else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let Some(to) = stow_to(s, it) else {
        return ActionResult::refused(PortFail::NoBody);
    };
    let Some(t) = i.hands.as_ref().and_then(|h| h.stow.get(&to).copied()) else {
        s.gap(LinkId::GearHands, "hands.stow_s", it.to_string());
        return ActionResult::refused(PortFail::NoItem);
    };
    let m = HandMove {
        actor: a,
        draw: false,
        ready_s: Some(t),
        from: Some(to),
    };
    if t <= s.step_s {
        finish_hand(s, it, &m);
        return ActionResult {
            done: true,
            feel: Some(Feel::Done),
            seconds: Some(t),
            target: Target::Item(it),
            ..Default::default()
        };
    }
    s.touch.hand.insert(
        it,
        HandMove {
            ready_s: Some(t - s.step_s),
            ..m
        },
    );
    ActionResult {
        done: false,
        feel: Some(Feel::Going),
        seconds: Some(t),
        target: Target::Item(it),
        ..Default::default()
    }
}

/// Drop: to the ground at the feet; its own duration (config.drop_s, fix 7.13), always inside a moment.
fn apply_drop(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(it) = i.target.item().filter(|x| s.held_items(a).contains(x)) else {
        return ActionResult::refused(PortFail::NoItem);
    };
    let at = s.pos(a);
    if let Some(x) = s.actor_mut(a) {
        for h in x.hands.iter_mut() {
            if *h == Some(it) {
                *h = None;
            }
        }
    }
    if let Some(x) = s.items.get_mut(&it) {
        x.holder = None;
        x.slot = None;
        x.at = at;
    }
    s.touch.hand.remove(&it);
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        seconds: Some(s.config.drop_s),
        target: Target::Item(it),
        ..Default::default()
    }
}

/// The gear-and-hands link.
pub struct GearHandsLink;

impl Link for GearHandsLink {
    fn id(&self) -> LinkId {
        LinkId::GearHands
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![
            ActionDecl {
                id: ActionId::Draw,
                offer: Some(offer_draw),
                apply: apply_draw,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::Stow,
                offer: Some(offer_stow),
                apply: apply_stow,
                hidden: false,
            },
            ActionDecl {
                id: ActionId::Drop,
                offer: Some(offer_held),
                apply: apply_drop,
                hidden: false,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, scene, start};
    use we_contracts::body::Wound;
    use we_contracts::keys::WoundId;
    use we_contracts::scales::{BodyPart, WoundKind};

    /// REQ-BODY-10: pressing needs no check, so its aid is a plain success, on the wound that is pressed.
    #[test]
    fn a_press_sends_the_aid_of_its_wound_as_a_success() {
        for own in [true, false] {
            let mut s = scene("press_aid");
            let a = add(&mut s, 1, 5.0, 5.0);
            let b = add(&mut s, 2, 5.8, 5.0);
            let (who, target) = if own {
                (a, Target::Myself)
            } else {
                (b, Target::Actor(b))
            };
            for (id, bleed) in [(7, 20.0), (8, 60.0)] {
                let mut w = Wound::new(
                    WoundId(id),
                    Some(BodyPart::Chest),
                    WoundKind::Cut,
                    3,
                    start(),
                );
                w.bleed_ml_min = bleed;
                s.actors.get_mut(&who).unwrap().sheet.wounds.push(w);
            }
            let r = apply_press(&mut s, a, &Intent::new(ActionId::PressWound, target));
            assert!(r.done, "{r:?}");
            assert_eq!(
                s.effects,
                vec![Effect::Aid {
                    who,
                    wound: WoundId(8),
                    kind: AidKind::Press,
                    degree: Degree::Success
                }]
            );
        }
    }
}
