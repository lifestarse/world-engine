//! Grapple (s10 5.9): grab, wrest, escape, keep, and dropping holds that movement pulled apart.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{ck, cond, Ev, Op};
use crate::predicates::*;
use crate::shove::contest;
use crate::strike::pulled_apart;
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::ItemId;
use we_contracts::scales::{FightStatus, GrabWhat, TargetKind};
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;

/// Gripping force: grip_n = hold(sheet, {kind, mass}); whole body -> min(effective force, grip), else grip.
pub fn gripping(
    cx: &Cx,
    st: &FightState,
    a: ActorId,
    what: GrabWhat,
    mass_kg: f64,
    whole: bool,
) -> Known<f64> {
    let Some(s) = st.bodies.get(&a) else {
        return Known::Gap(Gap::new("fight.no_sheet").about(a));
    };
    let grip = match cx.p.hold(
        s,
        &HoldWhat {
            kind: what,
            mass_kg,
        },
    ) {
        Known::Value(g) => g,
        Known::Gap(g) => return Known::Gap(g),
    };
    if whole {
        cx.p.effective_force_n(s).map(|f| f.min(grip))
    } else {
        Known::Value(grip)
    }
}

fn own_force(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    match st.bodies.get(&a) {
        Some(s) => cx.p.effective_force_n(s),
        None => Known::Gap(Gap::new("fight.no_sheet").about(a)),
    }
}

fn mass(st: &FightState, a: ActorId) -> f64 {
    st.bodies.get(&a).map_or(0.0, |s| s.mass_kg)
}

fn grab_body_ops(holder: ActorId, target: ActorId) -> Vec<Op> {
    vec![
        Op::Grab(
            holder,
            Grab {
                target,
                what: GrabWhat::Body,
                item: None,
            },
        ),
        Op::Cond(target, ck(cond::GRABBED), true, None),
        Op::Status(target, FightStatus::Grabbed, true),
    ]
}

/// Grab a body or an item.
pub fn grab(cx: &Cx, st: &FightState, a: ActorId, t: &TargetRef, kind: TargetKind) -> Vec<Ev> {
    let m = cx.m;
    let snd = Some(Sound::Scuffle);
    match t {
        TargetRef::Item(i) => {
            if let Some(h) = holder_of(st, *i) {
                if h != a {
                    return wrest(cx, st, a, *i);
                }
                return vec![Ev::new(Code::Kept, m).actor(a).target(Some(t.clone()))];
            }
            vec![Ev::new(Code::Grabbed, m)
                .actor(a)
                .target(Some(t.clone()))
                .sound(snd)
                .data(json!({"what": "item"}))
                .op(Op::ItemTo(*i, Some(a), None))]
        }
        TargetRef::Actor(b) => {
            let b = *b;
            if !able(cx, st, b) || kind == TargetKind::AllyDown {
                return vec![Ev::new(Code::Grabbed, m)
                    .actor(a)
                    .on(b)
                    .sound(snd)
                    .data(json!({"what": "body", "contest": false}))
                    .ops(grab_body_ops(a, b))];
            }
            let (fa, fb) = match gripping(cx, st, a, GrabWhat::Body, mass(st, b), true)
                .zip(own_force(cx, st, b))
            {
                Known::Value(x) => x,
                Known::Gap(g) => return vec![gap_ev(cx, &g, Some(a))],
            };
            match contest(cx, st, a, fa, b, fb, cx.key(("grab", m, a, b))) {
                Known::Value(true) => vec![Ev::new(Code::Grabbed, m)
                    .actor(a)
                    .on(b)
                    .sound(snd)
                    .data(json!({"what": "body", "contest": true, "force_n": fa, "against_n": fb}))
                    .ops(grab_body_ops(a, b))],
                Known::Value(false) => vec![Ev::new(Code::GrabFailed, m)
                    .actor(a)
                    .on(b)
                    .sound(snd)
                    .data(json!({"force_n": fa, "against_n": fb}))],
                Known::Gap(g) => vec![gap_ev(cx, &g, Some(a))],
            }
        }
        _ => vec![Ev::new(Code::NoOption, m)
            .actor(a)
            .target(Some(t.clone()))
            .data(json!({"key": "grab", "why": "target"}))],
    }
}

/// Wrest an item from its holder: whole-body grip against whole-body grip.
pub fn wrest(cx: &Cx, st: &FightState, a: ActorId, i: ItemId) -> Vec<Ev> {
    let m = cx.m;
    let t = Some(TargetRef::Item(i));
    let Some(h) = holder_of(st, i) else {
        return vec![Ev::new(Code::NoOption, m)
            .actor(a)
            .target(t)
            .data(json!({"key": "wrest", "why": "not_held"}))];
    };
    let im = st.items.get(&i).map_or(0.0, |x| x.mass_kg);
    let (fa, fh) = match gripping(cx, st, a, GrabWhat::Item, im, true).zip(gripping(
        cx,
        st,
        h,
        GrabWhat::Item,
        im,
        true,
    )) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(a))],
    };
    match contest(cx, st, a, fa, h, fh, cx.key(("wrest", m, a, h, i))) {
        Known::Value(true) => vec![Ev::new(Code::Wrested, m)
            .actor(a)
            .target(t)
            .sound(Some(Sound::Scuffle))
            .data(json!({"from": serde_json::to_value(h).unwrap_or_default()}))
            .op(Op::ItemTo(i, Some(a), None))],
        Known::Value(false) => vec![Ev::new(Code::WrestFailed, m)
            .actor(a)
            .target(t)
            .sound(Some(Sound::Scuffle))],
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(a))],
    }
}

/// A captive tries to break free. 'kept' = the holder chose keep on the captive (whole-body hold).
pub fn escape(cx: &Cx, st: &FightState, captive: ActorId, holder: ActorId, kept: bool) -> Vec<Ev> {
    let m = cx.m;
    if !st.grabbed.get(&holder).is_some_and(|g| g.target == captive) {
        return vec![];
    }
    if !able(cx, st, holder) {
        return vec![Ev::new(Code::Released, m)
            .actor(captive)
            .on(holder)
            .forced()
            .data(json!({"why": "holder_down"}))
            .op(Op::Release(holder, captive))];
    }
    let (fc, fh) = match own_force(cx, st, captive).zip(gripping(
        cx,
        st,
        holder,
        GrabWhat::Body,
        mass(st, captive),
        kept,
    )) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(captive))],
    };
    match contest(
        cx,
        st,
        captive,
        fc,
        holder,
        fh,
        cx.key(("escape", m, captive, holder)),
    ) {
        Known::Value(true) => {
            let mut out = vec![Ev::new(Code::Released, m)
                .actor(captive)
                .on(holder)
                .forced()
                .sound(Some(Sound::Scuffle))
                .data(json!({"force_n": fc, "against_n": fh}))
                .op(Op::Release(holder, captive))];
            if kept {
                out.push(Ev::new(Code::KeptFailed, m).actor(holder).on(captive));
            }
            out
        }
        Known::Value(false) => {
            let mut e = Ev::new(Code::Kept, m)
                .actor(holder)
                .on(captive)
                .sound(Some(Sound::Scuffle))
                .data(json!({"force_n": fh, "against_n": fc, "whole": kept}));
            if !kept {
                // the hold stood while he did something else: no result of the move he chose
                e = e.forced();
            }
            vec![e]
        }
        Known::Gap(g) => vec![gap_ev(cx, &g, Some(captive))],
    }
}

/// Keep what one holds.
pub fn keep(cx: &Cx, st: &FightState, a: ActorId, t: &TargetRef) -> Vec<Ev> {
    let m = cx.m;
    match t {
        TargetRef::Item(_) => vec![Ev::new(Code::Kept, m)
            .actor(a)
            .target(Some(t.clone()))
            .data(json!({"what": "item"}))],
        TargetRef::Actor(b) => {
            if st.grabbed.get(&a).is_some_and(|g| g.target == *b) {
                vec![Ev::new(Code::Kept, m)
                    .actor(a)
                    .on(*b)
                    .data(json!({"what": "body", "whole": true}))]
            } else {
                vec![Ev::new(Code::NoOption, m)
                    .actor(a)
                    .on(*b)
                    .data(json!({"key": "keep", "why": "not_held"}))]
            }
        }
        _ => vec![],
    }
}

/// Drop holds whose ends are farther apart than the hold spans (`strike::pulled_apart`; a gap leaves the hold untouched).
pub fn release_far(cx: &Cx, st: &FightState) -> Vec<Ev> {
    let mut out = Vec::new();
    for (h, g) in &st.grabbed {
        if g.what != GrabWhat::Body {
            continue;
        }
        if let Some(d) = pulled_apart(cx, st, *h, g.target) {
            out.push(
                Ev::new(Code::Released, cx.m)
                    .actor(g.target)
                    .on(*h)
                    .data(json!({"why": "far", "distance_m": d}))
                    .op(Op::Release(*h, g.target)),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::ctx::FightCtx;
    use crate::ops::apply;
    use crate::resolve::{resolve_moment, MomentResult};
    use crate::stub::{fight_state, StubPorts};
    use std::collections::BTreeMap;
    use we_contracts::keys::SideId;
    use we_core::geo::Xy;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Person 2 stands between 1 and 3, within reach of both, and is held by 1.
    fn held_by_first(ports: &StubPorts) -> FightState {
        let mut st = fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(0.5, 0.0), SideId(2)),
            (p(3), Xy::new(1.0, 0.0), SideId(1)),
        ]);
        apply(&mut st, &grab_body_ops(p(1), p(2)), ports);
        assert_eq!(marks(&st), (true, true));
        st
    }

    /// Whether person 2 is marked as held: (status, sheet condition).
    fn marks(st: &FightState) -> (bool, bool) {
        (
            st.has_status(p(2), FightStatus::Grabbed),
            st.bodies[&p(2)].conditions.contains_key(&ck(cond::GRABBED)),
        )
    }

    fn at(r: &MomentResult, code: Code) -> Option<usize> {
        r.events.iter().position(|e| e.code.as_str() == code.key())
    }

    /// Without dice in the stub: 2 is stronger than its holder 1 and weaker than 3.
    fn ports() -> StubPorts {
        StubPorts {
            grip_kg: BTreeMap::from([(p(1), 20.0), (p(2), 40.0), (p(3), 60.0)]),
            ..StubPorts::default()
        }
    }

    #[test]
    fn an_escape_from_the_only_holder_ends_the_status_and_the_condition() {
        let ports = ports();
        let st = held_by_first(&ports);
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let r = resolve_moment(&st, &BTreeMap::new(), &ctx, &ports).expect("resolves");
        assert!(at(&r, Code::Released).is_some(), "{:?}", r.events);
        assert!(r.state.grabbed.is_empty());
        assert_eq!(marks(&r.state), (false, false));
    }

    #[test]
    fn who_is_held_and_keeps_quiet_is_a_captive_until_he_struggles() {
        let ports = ports();
        let st = held_by_first(&ports);
        let mut ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        ctx.still.insert(p(2));
        let r = resolve_moment(&st, &BTreeMap::new(), &ctx, &ports).expect("resolves");
        assert!(at(&r, Code::Released).is_none(), "{:?}", r.events);
        assert!(r.quiet && r.state.has_status(p(2), FightStatus::Captive));
        // he struggles: free of the hold he is nobody's captive
        ctx.still.clear();
        let r = resolve_moment(&r.state, &BTreeMap::new(), &ctx, &ports).expect("resolves");
        assert!(at(&r, Code::Released).is_some(), "{:?}", r.events);
        assert!(!r.quiet && !r.state.has_status(p(2), FightStatus::Captive));
    }

    #[test]
    fn a_captive_grabbed_by_another_while_escaping_stays_marked() {
        let ports = ports();
        let st = held_by_first(&ports);
        let grab = Move {
            actor: p(3),
            key: MoveKind::Grab.move_key(),
            target: Some(TargetRef::Actor(p(2))),
            target_kind: TargetKind::Enemy,
        };
        let moves = BTreeMap::from([(p(3), grab)]);
        // The dice order the strike phase: the seeds must show the new hold both before and after the escape.
        let (mut grab_first, mut escape_first) = (0, 0);
        for seed in 0..32 {
            let ctx = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
            let r = resolve_moment(&st, &moves, &ctx, &ports).expect("resolves");
            let (Some(g), Some(e)) = (at(&r, Code::Grabbed), at(&r, Code::Released)) else {
                panic!("seed {seed}: a grab and an escape: {:?}", r.events)
            };
            if g < e {
                grab_first += 1;
            } else {
                escape_first += 1;
            }
            assert_eq!(
                r.state
                    .grabbed
                    .iter()
                    .map(|(h, g)| (*h, g.target))
                    .collect::<Vec<_>>(),
                vec![(p(3), p(2))],
                "seed {seed}"
            );
            assert_eq!(
                marks(&r.state),
                (true, true),
                "seed {seed}, grab at {g}, escape at {e}"
            );
        }
        assert!(
            grab_first > 0 && escape_first > 0,
            "{grab_first} grabs first, {escape_first} escapes first"
        );
    }
}
