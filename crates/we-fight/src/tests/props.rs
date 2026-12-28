//! Property tests that random moments repeat for the same seed, in any move order and on replay, with valid positions and blood loss.

use super::*;
use proptest::prelude::*;

fn moves_for(st: &FightState, kinds: &[u8]) -> Vec<(ActorId, Move)> {
    let ids: Vec<ActorId> = st.bodies.keys().copied().collect();
    ids.iter()
        .zip(kinds)
        .map(|(a, k)| {
            let foe = ids.iter().copied().find(|b| st.sides.get(b) != st.sides.get(a)).unwrap();
            match k % 5 {
                0 => mv(*a, MoveKind::Strike, at(foe), TargetKind::Enemy),
                1 => mv(*a, MoveKind::Shove, at(foe), TargetKind::Enemy),
                2 => mv(*a, MoveKind::Grab, at(foe), TargetKind::Enemy),
                3 => mv(*a, MoveKind::Approach, at(foe), TargetKind::Enemy),
                _ => mv(*a, MoveKind::Hold, None, TargetKind::None),
            }
        })
        .collect()
}

fn arena(xs: &[(f64, f64)]) -> FightState {
    let rows: Vec<(u64, f64, f64, u64)> = xs.iter().enumerate().map(|(i, (x, y))| (i as u64 + 1, *x, *y, (i % 2) as u64 + 1)).collect();
    state(&rows)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, .. ProptestConfig::default() })]

    /// Same seed and inputs give the same moment; input order of moves never matters; replaying the
    /// ops on the start state reproduces the end state; positions stay finite.
    #[test]
    fn moment_is_deterministic_order_free_and_replayable(
        seed in 0u64..1000,
        xs in proptest::collection::vec((-3.0f64..3.0, -3.0f64..3.0), 2..5),
        kinds in proptest::collection::vec(0u8..5, 4),
    ) {
        let st = with_r(arena(&xs));
        let ports = StubPorts::default();
        let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        let moves = moves_for(&st, &kinds);
        let a = run(&st, moves.clone(), &ports, &c);
        let mut rev = moves.clone();
        rev.reverse();
        let b = run(&st, rev, &ports, &c);
        prop_assert_eq!(&a.events, &b.events);
        prop_assert_eq!(&a.state, &b.state);
        prop_assert_eq!(&a.effects, &b.effects);
        for p in a.state.arena.pos.values() {
            prop_assert!(p.x.is_finite() && p.y.is_finite());
        }
        let mut replay = st.clone();
        apply(&mut replay, &a.ops, &ports);
        replay.moment = a.state.moment;
        replay.time_s = a.state.time_s;
        replay.turns.clone_from(&a.state.turns);
        prop_assert_eq!(replay, a.state.clone());
        prop_assert_eq!(a.state.moment, st.moment + 1);
    }

    /// Kernel-backed fights are deterministic per seed and never leave negative blood loss.
    #[test]
    fn kernel_moment_deterministic(seed in 0u64..500, d in 0.3f64..3.0) {
        let ports = KernelPorts::new();
        let st = arena(&[(0.0, 0.0), (d, 0.0)]);
        let c = FightCtx::new(Stream::root(WorldSeed(seed)), 3.0);
        let cxx = Cx { p: &ports, ctx: &c, m: 0 };
        let moves = choose_moves(&cxx, &st, &BTreeMap::new());
        let a = resolve_moment(&st, &moves, &c, &ports).unwrap();
        let b = resolve_moment(&st, &moves, &c, &ports).unwrap();
        prop_assert_eq!(&a.events, &b.events);
        prop_assert_eq!(&a.state, &b.state);
        for s in a.state.bodies.values() {
            prop_assert!(s.blood_lost_l >= 0.0 && s.blood_lost_l.is_finite());
        }
    }
}
