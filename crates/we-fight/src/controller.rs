//! The default 'FightController' rules for fighters nobody controls (s10 10 \[NEW\] NPC autonomy,
//! ARCHITECTURE.md 9.5): flee on panic or shock, surrender when alone and beaten, stand up, keep the head
//! above water, aid or drag downed allies when no enemy is in reach, strike the nearest enemy in reach,
//! approach otherwise, else hold. A beast does not approach: it closes in only on prey it wants (s10 5.11).
//! Every choice is taken from 'options', so it always passes the gate.

use crate::catalog::MoveKind;
use crate::ctx::Cx;
use crate::forced::fear_state;
use crate::options::{options, MoveOption};
use crate::predicates::*;
use crate::rescue::aid_target;
use crate::strike::choose_prey;
use std::collections::BTreeMap;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::scales::{AidKind, FightPlaceKind, TargetKind, VitalStatus};
use we_core::id::ActorId;

/// Chooses a move for a fighter. External controllers override per fighter.
pub trait FightController {
    fn choose(&self, cx: &Cx, st: &FightState, who: ActorId) -> Option<Move>;
}

/// The default rules.
#[derive(Copy, Clone, Debug, Default)]
pub struct DefaultController;

fn pick(opts: &[MoveOption], k: MoveKind) -> Option<&MoveOption> {
    opts.iter().find(|o| o.key == k)
}

fn nearest<'o>(
    cx: &Cx,
    st: &FightState,
    who: ActorId,
    opts: impl Iterator<Item = &'o MoveOption>,
) -> Option<&'o MoveOption> {
    let mut best: Option<(f64, &MoveOption)> = None;
    for o in opts {
        let Some(t) = &o.target else { continue };
        let Some(d) = dist_to(cx, st, who, t).value() else {
            continue;
        };
        if best.is_none_or(|(bd, bo)| d < bd || (d == bd && o.target < bo.target)) {
            best = Some((d, o));
        }
    }
    best.map(|b| b.1)
}

/// The aid has a wound of this fighter to treat (`rescue::aid_target`).
fn treatable(st: &FightState, a: ActorId, kind: AidKind) -> bool {
    st.bodies
        .get(&a)
        .is_some_and(|s| aid_target(s, kind).is_some())
}

impl FightController for DefaultController {
    fn choose(&self, cx: &Cx, st: &FightState, who: ActorId) -> Option<Move> {
        if !able(cx, st, who) || out_of_it(st, who) {
            return None;
        }
        let opts = options(cx, st, who);
        let mv = |o: &MoveOption| Some(o.to_move(who));
        let foes: Vec<ActorId> = enemies(st, who)
            .into_iter()
            .filter(|e| able(cx, st, *e) && !out_of_it(st, *e))
            .collect();
        let friends: Vec<ActorId> = allies(st, who)
            .into_iter()
            .filter(|a| able(cx, st, *a) && !out_of_it(st, *a))
            .collect();
        let hurt = st.bodies.get(&who).is_some_and(|s| !s.wounds.is_empty());
        // surrender when alone, wounded and outnumbered
        if friends.is_empty()
            && hurt
            && foes.len() >= cx.ctx.params.surrender_enemies
            && !is_beast(st, who)
        {
            if let Some(o) = pick(&opts, MoveKind::Surrender) {
                return mv(o);
            }
        }
        // flee on panic or shock
        let shock = matches!(vital(cx, st, who), Some(VitalStatus::Shock));
        if (fear_state(st, who).is_some() || shock) && !crate::movement::cornered(cx, st, who) {
            let exit = nearest(cx, st, who, opts.iter().filter(|o| o.key == MoveKind::Flee && matches!(&o.target, Some(TargetRef::Zone(z)) if st.arena.places.get(z).is_some_and(|p| p.kind == FightPlaceKind::Exit))));
            if let Some(o) = exit.or_else(|| {
                opts.iter()
                    .find(|o| o.key == MoveKind::Flee && o.kind == TargetKind::None)
            }) {
                return mv(o);
            }
        }
        if let Some(o) = pick(&opts, MoveKind::Stand) {
            return mv(o);
        }
        // water: swim to the nearest dry place, else float
        if crate::options::in_water(cx, st, who).is_some() {
            let dry = nearest(cx, st, who, opts.iter().filter(|o| o.key == MoveKind::Swim && matches!(&o.target, Some(TargetRef::Zone(z)) if st.arena.places.get(z).is_some_and(|p| p.kind != FightPlaceKind::Water))));
            if let Some(o) = dry.or_else(|| pick(&opts, MoveKind::Float)) {
                return mv(o);
            }
        }
        // beasts hunt
        if is_beast(st, who) {
            if let Some(prey) = choose_prey(cx, st, who) {
                return Some(Move {
                    actor: who,
                    key: MoveKind::Strike.move_key(),
                    target: Some(TargetRef::Actor(prey)),
                    target_kind: TargetKind::Enemy,
                });
            }
        }
        let in_reach = nearest(
            cx,
            st,
            who,
            opts.iter().filter(|o| o.key == MoveKind::Strike),
        );
        // aid downed allies when no enemy is in reach
        if in_reach.is_none() {
            let downed = |o: &&MoveOption| o.kind == TargetKind::AllyDown;
            if let Some(o) = opts.iter().filter(downed).find(|o| {
                o.key == MoveKind::Tourniquet
                    && o.target
                        .as_ref()
                        .and_then(TargetRef::actor)
                        .is_some_and(|a| treatable(st, a, AidKind::Tourniquet))
            }) {
                return mv(o);
            }
            if let Some(o) = opts.iter().filter(downed).find(|o| {
                o.key == MoveKind::Bandage
                    && o.target
                        .as_ref()
                        .and_then(TargetRef::actor)
                        .is_some_and(|a| treatable(st, a, AidKind::Bandage))
            }) {
                return mv(o);
            }
            if let Some(o) = opts.iter().filter(downed).find(|o| o.key == MoveKind::Drag) {
                return mv(o);
            }
        }
        if let Some(o) = in_reach {
            return mv(o);
        }
        // a beast closes in only on prey it wants (above, s10 5.11); it approaches no other enemy
        if !is_beast(st, who) {
            if let Some(o) = nearest(
                cx,
                st,
                who,
                opts.iter().filter(|o| o.key == MoveKind::Approach),
            ) {
                return mv(o);
            }
        }
        pick(&opts, MoveKind::Hold).and_then(mv)
    }
}

/// Moves of every fighter: the override controller where given, else the default rules.
pub fn choose_moves(
    cx: &Cx,
    st: &FightState,
    overrides: &BTreeMap<ActorId, &dyn FightController>,
) -> BTreeMap<ActorId, Move> {
    let mut out = BTreeMap::new();
    for a in st.bodies.keys() {
        let c: &dyn FightController = overrides.get(a).copied().unwrap_or(&DefaultController);
        if let Some(m) = c.choose(cx, st, *a) {
            out.insert(*a, m);
        }
    }
    out
}
