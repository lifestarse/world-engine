//! The default 'FightController' rules for fighters nobody controls (s10 10 \[NEW\] NPC autonomy,
//! ARCHITECTURE.md 9.5): flee on panic or shock, surrender when alone and beaten, stand up, keep the head
//! above water, aid or drag downed allies when no enemy is in reach, strike the nearest enemy in reach,
//! approach otherwise, else hold. A beast does not approach: it closes in only on prey it wants (s10 5.11).
//! Every choice is taken from 'options', so it always passes the gate.
//! \[NEW\] A foe is whom he has a quarrel with (`Bonds::foe`), not everybody of another side. Whom he is close to, and who
//! cannot harm him, he holds back instead of striking; who can do nothing to his foes keeps away from them and
//! strikes only with no way out; nobody but an attacker goes after one who runs.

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
use we_contracts::scales::{
    AidKind, FightPlaceKind, FightStatus, GrabWhat, TargetKind, VitalStatus,
};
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

/// Whom an option is aimed at.
fn aim(o: &MoveOption) -> Option<ActorId> {
    o.target.as_ref().and_then(TargetRef::actor)
}

/// He has laid hands on somebody who had done him nothing.
fn attacker(cx: &Cx, a: ActorId) -> bool {
    cx.ctx.bonds.wrongs.iter().any(|(by, _)| *by == a)
}

/// He has done with the fight or runs from it: in panic, or fled.
fn runs(st: &FightState, a: ActorId) -> bool {
    st.has_status(a, FightStatus::Panic) || fear_state(st, a).is_some()
}

impl FightController for DefaultController {
    fn choose(&self, cx: &Cx, st: &FightState, who: ActorId) -> Option<Move> {
        if !able(cx, st, who) || out_of_it(st, who) {
            return None;
        }
        let opts = options(cx, st, who);
        let mv = |o: &MoveOption| Some(o.to_move(who));
        let bonds = &cx.ctx.bonds;
        let foes: Vec<ActorId> = enemies(st, who)
            .into_iter()
            .filter(|e| bonds.foe(st, who, *e) && able(cx, st, *e) && !out_of_it(st, *e))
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
        let body_hold = |h: ActorId| {
            st.grabbed
                .get(&h)
                .filter(|g| g.what == GrabWhat::Body)
                .map(|g| g.target)
        };
        // held fast by more strength than his own with nobody to help: he gives in
        let force = |a: ActorId| {
            st.bodies
                .get(&a)
                .and_then(|s| cx.p.effective_force_n(s).value())
        };
        let grip: f64 = foes
            .iter()
            .filter(|h| body_hold(**h) == Some(who))
            .filter_map(|h| force(*h))
            .sum();
        if friends.is_empty() && !is_beast(st, who) {
            if force(who).is_some_and(|mine| grip > mine) {
                if let Some(o) = pick(&opts, MoveKind::Surrender) {
                    return mv(o);
                }
            }
        }
        // who can do nothing to any of his foes, while they can harm him, keeps away from them
        let weak = !is_beast(st, who)
            && !foes.is_empty()
            && foes
                .iter()
                .all(|e| harmless(cx, st, who, *e) && !harmless(cx, st, *e, who));
        let threatened = menaced(cx, st, who);
        let legs = !legs_fail(st, who);
        // flee on panic or shock
        let shock = matches!(vital(cx, st, who), Some(VitalStatus::Shock));
        let away = crate::movement::can_get_away(cx, st, who);
        if (fear_state(st, who).is_some() || shock || (weak && threatened)) && away {
            let way = crate::movement::nearest_exit(cx, st, who).map(TargetRef::Zone);
            let exit = opts
                .iter()
                .find(|o| o.key == MoveKind::Flee && way.is_some() && o.target == way);
            if let Some(o) = exit.or_else(|| {
                opts.iter()
                    .find(|o| o.key == MoveKind::Flee && o.kind == TargetKind::None)
            }) {
                return mv(o);
            }
        }
        if legs {
            if let Some(o) = pick(&opts, MoveKind::Stand) {
                return mv(o);
            }
        }
        // he can neither run from people nor stand to them: he gives himself up
        if threatened
            && !away
            && (weak || !legs)
            && friends.is_empty()
            && !is_beast(st, who)
            && foes.iter().all(|e| !is_beast(st, *e))
        {
            if let Some(o) = pick(&opts, MoveKind::Surrender) {
                return mv(o);
            }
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
        // one who runs is left alone, but for the attacker who is after him, and he too lets go of one he cannot catch:
        // out of his reach and no slower than he
        let run_ms = |a: ActorId| {
            st.bodies.get(&a).and_then(|s| {
                cx.p.move_speed_m_s(s, we_contracts::scales::MoveMode::Run)
                    .value()
            })
        };
        let gains = |e: ActorId| {
            can_get_at(cx, st, who, e)
                || !matches!((run_ms(who), run_ms(e)), (Some(mine), Some(his)) if mine <= his)
        };
        let after = |e: ActorId| !runs(st, e) || (bonds.wrongs.contains(&(who, e)) && gains(e));
        let quarrel = |o: &&MoveOption| {
            aim(o).is_some_and(|e| foes.contains(&e) && (after(e) || body_hold(e) == Some(who)))
        };
        let blow = |o: &&MoveOption| quarrel(o) && aim(o).is_some_and(|e| !spares(cx, st, who, e));
        // He holds one he will not strike: he goes on holding as long as that one struggles, and strikes nobody. Who gives
        // in or keeps quiet is a captive and no foe any more (`resolve_moment`): then the hold has reached its aim.
        if body_hold(who).is_some_and(|t| foes.contains(&t) && spares(cx, st, who, t)) {
            return pick(&opts, MoveKind::Hold).and_then(mv);
        }
        let beast = is_beast(st, who);
        let in_reach = nearest(
            cx,
            st,
            who,
            opts.iter()
                .filter(|o| o.key == MoveKind::Strike)
                .filter(|o| beast || blow(o)),
        );
        // whom he will not strike he takes hold of, as long as that one is a danger: he has laid hands on somebody
        let held_back = nearest(
            cx,
            st,
            who,
            opts.iter()
                .filter(|o| o.key == MoveKind::Grab && !weak && in_reach.is_none())
                .filter(|o| quarrel(o) && aim(o).is_some_and(|e| attacker(cx, e))),
        );
        if let Some(o) = held_back {
            return mv(o);
        }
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
            // out of whose reach, when no foe is left?
            let away = |o: &&MoveOption| o.key == MoveKind::Drag && !foes.is_empty();
            if let Some(o) = opts.iter().filter(downed).find(away) {
                return mv(o);
            }
        }
        if let Some(o) = in_reach {
            return mv(o);
        }
        // a weak one close to him whom a foe can get at: he stands before him
        if !weak && !beast {
            let ward = |o: &&MoveOption| {
                o.key == MoveKind::Cover
                    && aim(o).is_some_and(|w| {
                        bonds.closeness(who, w) > 0.0
                            && st.covers.get(&w).is_none_or(|c| *c == who)
                            && foes.iter().any(|e| {
                                harmless(cx, st, w, *e)
                                    && bonds.begun.contains(&(*e, w))
                                    && can_get_at(cx, st, *e, w)
                            })
                    })
            };
            if let Some(o) = nearest(cx, st, who, opts.iter().filter(ward)) {
                return mv(o);
            }
        }
        // a beast closes in only on prey it wants (above, s10 5.11); it approaches no other enemy
        if !beast && !weak {
            let goes = |o: &&MoveOption| {
                quarrel(o) && aim(o).is_some_and(|e| !spares(cx, st, who, e) || attacker(cx, e))
            };
            if let Some(o) = nearest(
                cx,
                st,
                who,
                opts.iter()
                    .filter(|o| o.key == MoveKind::Approach)
                    .filter(goes),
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
