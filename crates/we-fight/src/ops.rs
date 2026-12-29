//! State operations of fight events (s10 2.8 'Op') and their application ('apply').
//!
//! The internal 'Ev' carries the ops its event causes; some ops have no event (the body-environment sheet of
//! a step, the start-of-moment cleanup). The full ordered list is 'MomentResult.ops' (DECISIONS 37): 'apply'
//! of it to the start state reproduces the resolved state (except the moment counter, the clock and the
//! one-moment turn budgets, which 'resolve_moment' advances itself).

use crate::codes::{Code, Sound};
use serde::{Deserialize, Serialize};
use we_contracts::actions::TargetRef;
use we_contracts::body::Wound;
use we_contracts::fight::*;
use we_contracts::keys::{ConditionKey, ItemId};
use we_contracts::scales::{BodyPart, FightStatus, GrabWhat};
use we_contracts::simple::SimpleValue;
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::units::Compass;

/// Condition keys the fight reads and writes on sheets.
pub mod cond {
    pub const PRONE: &str = "prone";
    pub const GRABBED: &str = "grabbed";
    /// A faint on the sheet (s10 5.3 phase 5), set and cleared together with `FightStatus::Fainted`. It
    /// stays for we-world: its faint sync writes both, carries this condition over when it rebuilds the
    /// sheet (`FIGHT_CONDS`), and tells a new or ended faint by it. The body port gets the status itself
    /// in `PlaceEnv.statuses`.
    pub const FAINTED: &str = "fainted";
    /// The sheet's own unconscious flag (s10 5.1 'able').
    pub const UNCONSCIOUS: &str = "unconscious";
}

/// A condition key from a literal.
pub fn ck(s: &str) -> ConditionKey {
    ConditionKey::new(s).expect("fight condition keys are valid")
}

/// One state mutation, applied in order by 'apply'.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// Idempotent by wound id.
    Wound(ActorId, Wound),
    /// Add (true) or remove (false) a condition, level 1, optional end second.
    Cond(ActorId, ConditionKey, bool, Option<f64>),
    Sheet(ActorId, ActorSheet),
    Pos(ActorId, Xy),
    Facing(ActorId, Compass),
    Status(ActorId, FightStatus, bool),
    /// Holder, hold. Replaces the holder's previous hold, which ends as by 'Release' (a new hold on the same
    /// body ends nothing).
    Grab(ActorId, Grab),
    /// Holder, target: the holder lets go of this target; the last body hold on a target also ends its Grabbed
    /// status and condition. Nothing when the holder no longer holds the target: hits are resolved against one
    /// snapshot and applied in reaction order, so the holder may have taken somebody else by then.
    Release(ActorId, ActorId),
    /// Ward, coverer.
    Cover(ActorId, ActorId),
    Uncover(ActorId),
    /// Item into the hands of an actor, or onto the ground at a point.
    ItemTo(ItemId, Option<ActorId>, Option<Xy>),
    ItemGone(ItemId),
    Forced(ActorId, Option<ForcedMove>),
    Turn(ActorId, TurnBudget),
    Rear(ActorId, Option<RearInfo>),
    /// Carrier, carried.
    Carried(ActorId, ActorId),
}

/// An event plus the ops it applies.
#[derive(Clone, Debug, PartialEq)]
pub struct Ev {
    pub event: FightEvent,
    pub ops: Vec<Op>,
}

impl Ev {
    pub fn new(code: Code, moment: u32) -> Ev {
        Ev {
            event: FightEvent {
                code: code.code_key(),
                actor: None,
                target: None,
                forced: false,
                part: None,
                sound: None,
                moment,
                data: SimpleValue::NULL,
            },
            ops: Vec::new(),
        }
    }
    pub fn code(&self) -> Option<Code> {
        Code::from_key(self.event.code.as_str())
    }
    pub fn actor(mut self, a: ActorId) -> Ev {
        self.event.actor = Some(a);
        self
    }
    pub fn target(mut self, t: Option<TargetRef>) -> Ev {
        self.event.target = t;
        self
    }
    pub fn on(self, a: ActorId) -> Ev {
        self.target(Some(TargetRef::Actor(a)))
    }
    pub fn forced(mut self) -> Ev {
        self.event.forced = true;
        self
    }
    pub fn part(mut self, p: Option<BodyPart>) -> Ev {
        self.event.part = p;
        self
    }
    pub fn sound(mut self, s: Option<Sound>) -> Ev {
        self.event.sound = s.map(Sound::kind);
        self
    }
    /// Engine data (a JSON object); a non-simple value (NaN) is dropped to null.
    pub fn data(mut self, v: serde_json::Value) -> Ev {
        self.event.data = SimpleValue::new(v).unwrap_or(SimpleValue::NULL);
        self
    }
    pub fn op(mut self, o: Op) -> Ev {
        self.ops.push(o);
        self
    }
    pub fn ops(mut self, o: impl IntoIterator<Item = Op>) -> Ev {
        self.ops.extend(o);
        self
    }
    /// The target actor, if the target is an actor.
    pub fn target_actor(&self) -> Option<ActorId> {
        self.event.target.as_ref().and_then(TargetRef::actor)
    }
}

/// Apply ops in order (s10 6.3 'apply'): replays 'MomentResult.ops'.
pub fn apply(st: &mut FightState, ops: &[Op], p: &dyn FightPorts) {
    for o in ops {
        apply_op(st, o, p);
    }
}

fn status_set(st: &mut FightState, a: ActorId, s: FightStatus, on: bool) {
    if on {
        st.status.entry(a).or_default().insert(s);
    } else if let Some(set) = st.status.get_mut(&a) {
        set.remove(&s);
        if set.is_empty() {
            st.status.remove(&a);
        }
    }
}

/// A hold that is no longer in 'st.grabbed' ends: with no other body hold left on its target, the target
/// loses the Grabbed and Captive status (requests/we-fight.md 1) and the sheet condition with them.
fn hold_ended(st: &mut FightState, g: &Grab, p: &dyn FightPorts) {
    if g.what != GrabWhat::Body
        || st
            .grabbed
            .values()
            .any(|o| o.target == g.target && o.what == GrabWhat::Body)
    {
        return;
    }
    status_set(st, g.target, FightStatus::Grabbed, false);
    // whom nobody holds is nobody's captive
    status_set(st, g.target, FightStatus::Captive, false);
    if let Some(s) = st.bodies.get_mut(&g.target) {
        p.remove_condition(s, &ck(cond::GRABBED));
    }
}

fn take_item_from_everyone(st: &mut FightState, item: ItemId) {
    for g in st.gear.values_mut() {
        for h in g.hands.iter_mut() {
            if *h == Some(item) {
                *h = None;
            }
        }
        g.carried.retain(|c| *c != item);
    }
}

/// Apply one op.
pub fn apply_op(st: &mut FightState, o: &Op, p: &dyn FightPorts) {
    match o {
        Op::Wound(a, w) => {
            if let Some(s) = st.bodies.get_mut(a) {
                if !s.wounds.iter().any(|x| x.id == w.id) {
                    s.wounds.push(w.clone());
                }
            }
        }
        Op::Cond(a, c, on, until) => {
            if let Some(s) = st.bodies.get_mut(a) {
                if *on {
                    p.add_condition(s, c, *until, 1);
                } else {
                    p.remove_condition(s, c);
                }
            }
        }
        Op::Sheet(a, s) => {
            st.bodies.insert(*a, s.clone());
        }
        Op::Pos(a, x) => {
            st.arena.pos.insert(*a, *x);
        }
        Op::Facing(a, c) => {
            st.arena.facing.insert(*a, *c);
        }
        Op::Status(a, s, on) => status_set(st, *a, *s, *on),
        Op::Grab(a, g) => {
            if let Some(old) = st.grabbed.insert(*a, g.clone()) {
                hold_ended(st, &old, p);
            }
        }
        Op::Release(a, t) => {
            if st.grabbed.get(a).is_some_and(|g| g.target == *t) {
                if let Some(g) = st.grabbed.remove(a) {
                    hold_ended(st, &g, p);
                }
            }
        }
        Op::Cover(w, c) => {
            st.covers.insert(*w, *c);
        }
        Op::Uncover(w) => {
            st.covers.remove(w);
        }
        Op::ItemTo(i, holder, at) => {
            take_item_from_everyone(st, *i);
            match holder {
                Some(h) => {
                    let g = st.gear.entry(*h).or_insert_with(|| Gear {
                        hands: vec![None, None],
                        worn: vec![],
                        carried: vec![],
                    });
                    if let Some(slot) = g.hands.iter_mut().find(|s| s.is_none()) {
                        *slot = Some(*i);
                    } else {
                        g.carried.push(*i);
                    }
                    if let Some(it) = st.items.get_mut(i) {
                        it.pos = None;
                    }
                }
                None => {
                    if let Some(it) = st.items.get_mut(i) {
                        it.pos = *at;
                    }
                }
            }
        }
        Op::ItemGone(i) => {
            take_item_from_everyone(st, *i);
            st.items.remove(i);
        }
        Op::Forced(a, f) => match f {
            Some(f) => {
                st.forced.insert(*a, f.clone());
            }
            None => {
                st.forced.remove(a);
            }
        },
        Op::Turn(a, t) => {
            st.turns.insert(*a, t.clone());
        }
        Op::Rear(a, r) => match r {
            Some(r) => {
                st.rear.insert(*a, r.clone());
            }
            None => {
                st.rear.remove(a);
            }
        },
        Op::Carried(c, b) => {
            if !st.carried.contains(&(*c, *b)) {
                st.carried.push((*c, *b));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::ctx::FightCtx;
    use crate::predicates::held;
    use crate::resolve::resolve_moment;
    use crate::stub::{fight_state, StubPorts};
    use std::collections::BTreeMap;
    use we_contracts::effect::Effect;
    use we_contracts::keys::SideId;
    use we_contracts::scales::{BodyEnvEventKind, TargetKind};
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Persons 1, 2 and 3 within reach of each other: 1 on one side, 2 and 3 on the other.
    fn three() -> FightState {
        fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(0.5, 0.0), SideId(2)),
            (p(3), Xy::new(0.0, 0.5), SideId(2)),
        ])
    }

    /// The ops of a body grab, as the grapple makes them.
    fn grab(holder: u64, target: u64) -> [Op; 3] {
        [
            Op::Grab(
                p(holder),
                Grab {
                    target: p(target),
                    what: GrabWhat::Body,
                    item: None,
                },
            ),
            Op::Cond(p(target), ck(cond::GRABBED), true, None),
            Op::Status(p(target), FightStatus::Grabbed, true),
        ]
    }

    /// Whether the target is marked as held: (status, sheet condition).
    fn marks(st: &FightState, n: u64) -> (bool, bool) {
        (
            st.has_status(p(n), FightStatus::Grabbed),
            st.bodies[&p(n)].conditions.contains_key(&ck(cond::GRABBED)),
        )
    }

    #[test]
    fn the_last_release_ends_the_status_and_the_condition() {
        let ports = StubPorts::default();
        let mut st = three();
        apply(&mut st, &grab(1, 2), &ports);
        apply(&mut st, &grab(3, 2), &ports);
        apply(&mut st, &[Op::Release(p(1), p(2))], &ports);
        assert_eq!(marks(&st, 2), (true, true), "the other holder still holds");
        apply(&mut st, &[Op::Release(p(3), p(2))], &ports);
        assert_eq!(marks(&st, 2), (false, false));
        assert!(!held(&st, p(2)));
    }

    #[test]
    fn a_new_grab_frees_the_previous_target() {
        let ports = StubPorts::default();
        let mut st = three();
        apply(&mut st, &grab(1, 2), &ports);
        apply(&mut st, &grab(1, 3), &ports);
        assert_eq!(st.grabbed[&p(1)].target, p(3));
        assert_eq!(
            (marks(&st, 2), marks(&st, 3)),
            ((false, false), (true, true))
        );
        assert!(!held(&st, p(2)) && held(&st, p(3)));
        // grabbing the same body again frees nobody, whatever ops follow
        apply(&mut st, &grab(1, 3)[..1], &ports);
        assert_eq!(marks(&st, 3), (true, true));
    }

    #[test]
    fn a_release_of_a_former_captive_keeps_the_new_hold() {
        let ports = StubPorts::default();
        let mut st = three();
        apply(&mut st, &grab(1, 2), &ports);
        apply(&mut st, &grab(1, 3), &ports);
        apply(&mut st, &[Op::Release(p(1), p(2))], &ports);
        assert_eq!(st.grabbed.get(&p(1)).map(|g| g.target), Some(p(3)));
        assert_eq!(
            (marks(&st, 2), marks(&st, 3)),
            ((false, false), (true, true))
        );
    }

    #[test]
    fn an_escape_does_not_undo_the_holders_new_grab_in_either_order() {
        // 1 holds 2 and grabs 3 while 2 breaks free (the stub lets the active side win a tie of forces);
        // the keyed dice decide who of 1 and 2 comes first
        let ports = StubPorts::default();
        let mut st = three();
        apply(&mut st, &grab(1, 2), &ports);
        let mv = Move {
            actor: p(1),
            key: MoveKind::Grab.move_key(),
            target: Some(TargetRef::Actor(p(3))),
            target_kind: TargetKind::Enemy,
        };
        let moves: BTreeMap<ActorId, Move> = [(p(1), mv)].into_iter().collect();
        let (mut grab_first, mut escape_first) = (0, 0);
        for seed in 0..64 {
            let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let r = resolve_moment(&st, &moves, &ctx, &ports).expect("resolves");
            let at = |c: Code| r.events.iter().position(|e| e.code.as_str() == c.key());
            let (Some(g), Some(f)) = (at(Code::Grabbed), at(Code::Released)) else {
                panic!("seed {seed}: {:?}", r.events)
            };
            if g < f {
                grab_first += 1;
            } else {
                escape_first += 1;
            }
            assert_eq!(
                r.state.grabbed.get(&p(1)).map(|g| g.target),
                Some(p(3)),
                "seed {seed}"
            );
            assert_eq!(
                (marks(&r.state, 2), marks(&r.state, 3)),
                ((false, false), (true, true)),
                "seed {seed}"
            );
            assert!(
                r.effects.contains(&Effect::Grab {
                    who: p(1),
                    target: p(3),
                    on: true
                }),
                "seed {seed}"
            );
            // the world hears once that 2 is free, and never that 3 is
            let freed: Vec<ActorId> = r
                .effects
                .iter()
                .filter_map(|e| {
                    if let Effect::Grab {
                        target, on: false, ..
                    } = e
                    {
                        Some(*target)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(freed, vec![p(2)], "seed {seed}: {:?}", r.effects);
        }
        assert!(
            grab_first > 0 && escape_first > 0,
            "both orders: {grab_first} and {escape_first}"
        );
    }

    #[test]
    fn numb_hands_free_the_captive() {
        let mut ports = StubPorts::default();
        ports
            .env_events
            .insert(p(1), vec![BodyEnvEventKind::HandsNumb]);
        // the captive has no strength to break free by itself
        ports.grip_kg.insert(p(2), 0.0);
        let mut st = three();
        apply(&mut st, &grab(1, 2), &ports);
        let keep = Move {
            actor: p(1),
            key: MoveKind::Keep.move_key(),
            target: Some(TargetRef::Actor(p(2))),
            target_kind: TargetKind::Enemy,
        };
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let r = resolve_moment(&st, &[(p(1), keep)].into_iter().collect(), &ctx, &ports)
            .expect("resolves");
        let codes: Vec<&str> = r.events.iter().map(|e| e.code.as_str()).collect();
        assert!(
            codes.contains(&Code::HandsNumb.key()) && !codes.contains(&Code::Released.key()),
            "numb hands let go, not an escape: {codes:?}"
        );
        assert!(r.state.grabbed.is_empty());
        assert_eq!(marks(&r.state, 2), (false, false));
        assert!(!held(&r.state, p(2)));
    }
}
