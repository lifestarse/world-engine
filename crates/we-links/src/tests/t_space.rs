use crate::fixtures::*;
use crate::ids::{ActionId, Target};
use crate::scene::{MoveRec, Moves, Scene, SceneEventKind};
use crate::space;
use we_contracts::scales::SceneKind;
use we_core::id::ActorId;

/// Ten people in a 4 m room (0.625 p/m2), the door mid-wall at x = 4.
fn crowd(key: &str, door_w: f64) -> (Scene, Vec<ActorId>) {
    let mut s = room(key);
    s.side_m = 4.0;
    s.door_xy = Some(we_core::geo::Xy::new(4.0, 2.0));
    s.perception.door_width_m = Some(door_w);
    let mut ids = vec![];
    for i in 0..10u64 {
        ids.push(add(&mut s, i + 1, 0.3 + 0.37 * i as f64, 2.0));
    }
    (s, ids)
}

#[test]
fn far_ones_are_held_at_the_door() {
    let (mut s, ids) = crowd("exit", 0.8);
    let held = space::exit_held(&mut s, &ids);
    let plan = s.space.exit_plan.clone().unwrap();
    let cap = plan.avail.floor() as usize;
    assert!((1..10).contains(&cap), "capacity {} persons per moment", plan.avail);
    assert_eq!(held.len(), 10 - cap);
    // the nearest to the door pass: ids are laid out by x, the door is at x = 4
    for a in &ids[10 - cap..] {
        assert!(!held.contains(a));
    }
    for a in &ids[..10 - cap] {
        assert!(held.contains(a));
    }
    // the carry is counted once per moment: asking again changes nothing
    let again = space::exit_held(&mut s, &ids);
    assert_eq!(held, again);
    assert_eq!(s.space.exit_plan.as_ref().unwrap().avail, plan.avail);
}

#[test]
fn flow_scales_with_the_door_width() {
    let (mut narrow, ids) = crowd("narrow", 0.5);
    let (mut wide, ids2) = crowd("wide", 1.5);
    let h1 = space::exit_held(&mut narrow, &ids).len();
    let h2 = space::exit_held(&mut wide, &ids2).len();
    assert!(h2 < h1, "wide door holds fewer: {h2} vs {h1}");
    let (a1, a2) = (narrow.space.exit_plan.unwrap().avail, wide.space.exit_plan.unwrap().avail);
    assert!((a2 / a1 - 3.0).abs() < 1e-9, "flow is linear in width");
}

#[test]
fn no_leavers_no_jam_and_a_single_leaver_is_never_held() {
    let (mut s, ids) = crowd("single", 0.01);
    assert!(space::exit_held(&mut s, &[]).is_empty());
    assert!(space::exit_commit(&mut s, &[]).is_empty());
    assert!(space::exit_held(&mut s, &ids[..1]).is_empty());
}

#[test]
fn late_leavers_use_the_remaining_capacity() {
    let (mut s, ids) = crowd("late", 0.8);
    let avail = {
        let mut probe = s.clone();
        space::exit_held(&mut probe, &ids);
        probe.space.exit_plan.unwrap().avail
    };
    let cap = avail.floor() as usize;
    assert!(cap >= 2);
    // the planned leavers fit: nobody is held
    let first: Vec<ActorId> = ids[10 - (cap - 1)..].to_vec();
    assert!(space::exit_held(&mut s, &first).is_empty());
    // two more flee by a fight move after the plan: one fits the remainder, the farther one is held
    let mut all = first.clone();
    all.extend([ids[0], ids[5]]);
    let held = space::exit_held(&mut s, &all);
    assert_eq!(held.into_iter().collect::<Vec<_>>(), vec![ids[0]]);
}

#[test]
fn commit_moves_the_passed_out_and_carries_capacity_only_while_held() {
    let (mut s, ids) = crowd("commit", 0.8);
    let mut moves = Moves::new();
    for a in &ids {
        moves.insert(*a, MoveRec { verb: Some("leave".into()), ..Default::default() });
    }
    let reg = crate::registry::standard();
    let ev = reg.resolve(&mut s, &moves).unwrap();
    let jams = ev.iter().filter(|e| e.kind == SceneEventKind::DoorJam).count();
    assert_eq!(jams, s.space.held_at_exit.len());
    assert!(jams > 0);
    assert_eq!(s.present().len(), jams);
    let plan = s.space.exit_plan.clone().unwrap();
    assert!((s.space.exit_carry - (plan.avail - plan.passed)).abs() < 1e-12);
    assert!(s.space.exit_carry < 1.0);
    // an idle door carries nothing to the next moment
    s.advance_clock();
    reg.resolve(&mut s, &Moves::new()).unwrap();
    assert_eq!(s.space.exit_carry, 0.0);
}

#[test]
fn the_dead_do_not_leave_and_use_no_door() {
    let (mut s, ids) = crowd("dead", 0.8);
    let dead = ids[9];
    s.actor_mut(dead).unwrap().alive = false;
    let mut moves = Moves::new();
    for a in &ids {
        moves.insert(*a, MoveRec { verb: Some("leave".into()), ..Default::default() });
    }
    crate::registry::standard().resolve(&mut s, &moves).unwrap();
    assert!(s.pos(dead).is_some(), "the body stays where it is");
    assert!(!s.space.exited.contains(&dead));
    assert!(!s.space.exit_plan.as_ref().unwrap().leaving.contains(&dead));
}

#[test]
fn space_resolve_is_deterministic() {
    let run = || {
        let (mut s, ids) = crowd("det", 0.8);
        let mut moves = Moves::new();
        for a in &ids[..6] {
            moves.insert(*a, MoveRec { verb: Some("leave".into()), ..Default::default() });
        }
        let reg = crate::registry::standard();
        let ev = reg.resolve(&mut s, &moves).unwrap();
        serde_json::to_string(&(ev, &s.space)).unwrap()
    };
    assert_eq!(run(), run());
}

#[test]
fn chase_is_offered_only_in_fights_and_chase_scenes() {
    let mut s = scene("chase");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    let b = add_side(&mut s, 2, 12.0, 2.0, 2);
    let reg = crate::registry::standard();
    assert!(!reg.offers(&s, a).iter().any(|r| r.action == ActionId::Chase));
    s.kind = SceneKind::Chase;
    assert!(reg.offers(&s, a).contains(&crate::scene::OfferRow { action: ActionId::Chase, target: Target::Actor(b) }));
    s.kind = SceneKind::Daily;
    assert!(crate::fight::open_fight(&mut s));
    assert!(reg.offers(&s, a).iter().any(|r| r.action == ActionId::Chase));
    // the chaser closes in and catches
    reg.apply(&mut s, a, &crate::scene::Intent::new(ActionId::Chase, Target::Actor(b))).unwrap();
    s.fight = None;
    let mut caught = false;
    for _ in 0..10 {
        for e in space::chase_step(&mut s, &Moves::new()) {
            if e.kind == SceneEventKind::Caught {
                caught = true;
            }
        }
        if caught {
            break;
        }
    }
    assert!(caught, "a runner catches a standing target 10 m away");
}

/// A chase chosen before the chaser fell does not carry him on: he stays where he is and catches
/// nobody, whether the quarry stands a step away or still runs. An able chaser does catch.
#[test]
fn a_chaser_who_can_no_longer_act_neither_runs_nor_catches() {
    use crate::scene::SceneActor;
    let fallen: [(&str, fn(&mut SceneActor)); 5] = [("able", |_| {}), ("dead", |x| x.alive = false), ("senseless", |x| x.unconscious = true), ("asleep", |x| x.asleep = true), ("bound", |x| x.bound = true)];
    for (name, change) in fallen {
        for flees in [false, true] {
            let mut s = scene("chase-fallen");
            let a = add_side(&mut s, 1, 5.0, 5.0, 1);
            let b = add_side(&mut s, 2, 8.0, 5.0, 2);
            s.kind = SceneKind::Chase;
            crate::registry::standard().apply(&mut s, a, &crate::scene::Intent::new(ActionId::Chase, Target::Actor(b))).unwrap();
            assert_eq!(s.space.chases.get(&a), Some(&b));
            change(s.actor_mut(a).unwrap());
            let from = s.pos(a).unwrap();
            let mut moves = Moves::new();
            if flees {
                moves.insert(b, MoveRec { verb: Some("flee".into()), ..Default::default() });
            }
            let ev = space::chase_step(&mut s, &moves);
            if name == "able" {
                assert!(s.pos(a).unwrap().dist(from) > 0.0, "flees {flees}");
                assert!(flees || ev.iter().any(|e| e.kind == SceneEventKind::Caught), "{ev:?}");
                continue;
            }
            assert_eq!(s.pos(a), Some(from), "{name}, flees {flees}");
            assert!(ev.is_empty(), "{name}, flees {flees}: {ev:?}");
            assert!(s.space.chases.is_empty() && !s.space.chase_moved.contains(&a), "{name}, flees {flees}");
        }
    }
}

/// Who cannot run is offered no chase, and his refused flight from a fire is not a flight.
#[test]
fn who_cannot_run_neither_chases_nor_flees_a_fire() {
    let mut s = scene("chase-lame");
    s.kind = SceneKind::Chase;
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 12.0, 2.0, 2);
    let reg = crate::registry::standard();
    let moves = Moves::from([(a, MoveRec { action: Some(ActionId::FireFlee), ..Default::default() })]);
    for (run_ms, runs) in [(Some(4.0), true), (Some(0.0), false), (None, false)] {
        s.actors.get_mut(&a).unwrap().run_ms = run_ms;
        assert_eq!(reg.offers(&s, a).iter().any(|r| r.action == ActionId::Chase), runs, "{run_ms:?}");
        assert_eq!(space::fleeing(&s, &moves).contains(&a), runs, "{run_ms:?}");
    }
}

#[test]
fn flight_is_seen_by_the_own_side_only() {
    let mut s = scene("contagion");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 6.0, 5.0, 1);
    let c = add_side(&mut s, 3, 7.0, 5.0, 1);
    let e = add_side(&mut s, 4, 8.0, 5.0, 2);
    let mut moves = Moves::new();
    moves.insert(b, MoveRec { verb: Some("flee".into()), ..Default::default() });
    space::contagion(&mut s, &moves);
    assert_eq!(s.space.fleeing_seen.get(&a), Some(&(1, 2)));
    assert_eq!(s.space.fleeing_seen.get(&c), Some(&(1, 2)));
    assert!(!s.space.fleeing_seen.contains_key(&e), "the enemy's flight is no contagion");
    assert!(!s.space.fleeing_seen.contains_key(&b), "the runner does not count himself");
    assert!(s.space.fled.contains(&b));
    // nobody flees: nothing is carried to the next moment
    space::contagion(&mut s, &Moves::new());
    assert!(s.space.fleeing_seen.is_empty());
}

// ---------------------------------------------------------------- formations

/// Two sides of six spearmen in a 2 m lane: too narrow for six abreast, so they stand in ranks.
fn lines(key: &str) -> Scene {
    let mut s = scene(key);
    s.side_m = 2.0;
    for i in 0..6u64 {
        let a = add_side(&mut s, i + 1, 0.2 + 0.3 * i as f64, 0.2, 1);
        let b = add_side(&mut s, i + 11, 0.2 + 0.3 * i as f64, 1.8, 2);
        give(&mut s, 100 + i, "spear", we_contracts::scales::ItemKind::Weapon, 2.0, a);
        give(&mut s, 200 + i, "spear", we_contracts::scales::ItemKind::Weapon, 2.0, b);
    }
    s
}

#[test]
fn sides_form_up_when_the_fight_opens() {
    let mut s = lines("form");
    assert!(!crate::formations::build(&mut s), "no fight, no formation");
    assert!(crate::fight::open_fight(&mut s));
    assert!(crate::formations::build(&mut s));
    assert!(!crate::formations::build(&mut s), "once per fight");
    let forms = s.space.form.forms.clone();
    assert_eq!(forms.len(), 2);
    for (side, f) in &forms {
        assert_eq!(f.slots.len(), 6);
        assert!(f.ranks.len() >= 2, "a 2 m lane does not hold six spearmen abreast: {} ranks, step {}", f.ranks.len(), f.step);
        // everybody stands in his slot, inside the arena, and the fight knows the positions and the ranks
        for (id, slot) in &f.slots {
            let p = s.pos(*id).unwrap();
            assert!((p.x - slot.x).abs() < 1e-9 && (p.y - slot.y).abs() < 1e-9);
            assert!(p.x >= 0.0 && p.x <= 2.0 && p.y >= 0.0 && p.y <= 2.0);
            assert_eq!(s.fight.as_ref().unwrap().arena.pos[id], p);
        }
        let fr = &s.fight.as_ref().unwrap().formations[side];
        assert_eq!(fr.ranks.iter().map(Vec::len).sum::<usize>(), 6);
    }
    // the sides face each other
    let d = (forms[&we_contracts::keys::SideId(1)].facing - forms[&we_contracts::keys::SideId(2)].facing).abs();
    assert!((d - 180.0).abs() < 1.0, "facing difference {d}");
    // a lone fighter and a beast form nothing
    let mut solo = scene("solo");
    add_side(&mut solo, 1, 5.0, 5.0, 1);
    add_side(&mut solo, 2, 6.0, 5.0, 2);
    crate::fight::open_fight(&mut solo);
    crate::formations::build(&mut solo);
    assert!(solo.space.form.forms.is_empty());
}

#[test]
fn a_fallen_front_man_is_replaced_from_behind_on_foot() {
    let mut s = lines("gap");
    crate::fight::open_fight(&mut s);
    let reg = crate::registry::standard();
    reg.before_inputs(&mut s).unwrap();
    assert!(reg.resolve(&mut s, &Moves::new()).unwrap().iter().all(|e| !matches!(e.kind, SceneEventKind::RankLeft { .. })));
    let side = we_contracts::keys::SideId(1);
    let f = s.space.form.forms[&side].clone();
    let front = f.ranks[0].iter().flatten().copied().next().unwrap();
    let slot = f.slots[&front];
    s.actors.get_mut(&front).unwrap().alive = false;
    s.advance_clock();
    reg.before_inputs(&mut s).unwrap();
    let ev = reg.resolve(&mut s, &Moves::new()).unwrap();
    let left: Vec<_> = ev.iter().filter(|e| matches!(e.kind, SceneEventKind::RankLeft { .. })).collect();
    let filled: Vec<_> = ev.iter().filter(|e| matches!(e.kind, SceneEventKind::GapFilled { .. })).collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].actor, Some(front));
    assert_eq!(filled.len(), 1, "the hole in the front rank is taken from behind");
    let filler = filled[0].actor.unwrap();
    assert_ne!(filler, front);
    let f2 = &s.space.form.forms[&side];
    assert!(!f2.slots.contains_key(&front));
    assert_eq!((f2.slots[&filler].rank, f2.slots[&filler].file), (slot.rank, slot.file));
    // he walked (at most walk speed x moment), he did not teleport farther than that
    let p = s.pos(filler).unwrap();
    assert!(p.dist(we_core::geo::Xy::new(f.slots[&filler].x, f.slots[&filler].y)) <= 1.4 * 6.0 + 1e-9);
    assert!(p.dist(we_core::geo::Xy::new(f2.slots[&filler].x, f2.slots[&filler].y)) < 1e-6, "a slot one rank ahead is reached within the moment");
    // the events are told once
    s.advance_clock();
    reg.before_inputs(&mut s).unwrap();
    let again = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(again.iter().all(|e| !(matches!(e.kind, SceneEventKind::RankLeft { .. }) && e.actor == Some(front))));
    assert!(again.iter().all(|e| !(matches!(e.kind, SceneEventKind::GapFilled { .. }) && e.actor == Some(filler))));
}

#[test]
fn an_enemy_behind_the_line_is_a_morale_event() {
    use we_mind::mind::morale::MoraleEventKind;
    let mut s = lines("rear");
    crate::fight::open_fight(&mut s);
    crate::formations::upkeep(&mut s);
    assert!(s.space.form.threats.values().flatten().all(|k| !matches!(k, MoraleEventKind::EnemyRear)));
    // one of side 2 gets behind the last rank of side 1
    let f = s.space.form.forms[&we_contracts::keys::SideId(1)].clone();
    let last = f.ranks.last().unwrap().iter().flatten().copied().next().unwrap();
    let lp = s.pos(last).unwrap();
    let raider = pid(11);
    // straight away from the enemy line: behind the last rank
    let foes: Vec<we_core::geo::Xy> = (11..17).filter_map(|i| s.pos(pid(i))).collect();
    let (ex, ey) = (foes.iter().map(|p| p.x).sum::<f64>() / foes.len() as f64, foes.iter().map(|p| p.y).sum::<f64>() / foes.len() as f64);
    let d = lp.dist(we_core::geo::Xy::new(ex, ey)).max(1e-9);
    let behind = we_core::geo::Xy::new((lp.x + 0.5 * (lp.x - ex) / d).clamp(0.0, 2.0), (lp.y + 0.5 * (lp.y - ey) / d).clamp(0.0, 2.0));
    s.set_pos(raider, behind);
    crate::formations::upkeep(&mut s);
    let rear: Vec<_> = s.space.form.threats.iter().filter(|(_, l)| l.contains(&MoraleEventKind::EnemyRear)).map(|(a, _)| *a).collect();
    assert!(!rear.is_empty(), "somebody of the line has an enemy at his back");
    assert!(rear.iter().all(|a| s.actors[a].side == Some(we_contracts::keys::SideId(1))), "only the line that was got behind: {rear:?}");
    // and the fight's morale port gets it as an extra event
    let ports = crate::fight::ScenePorts::of(&s);
    assert!(ports.extras[&rear[0]].contains(&MoraleEventKind::EnemyRear));
}

#[test]
fn a_quarry_gets_away_when_neither_seen_nor_heard() {
    let mk = |key: &str| {
        let mut s = scene(key);
        s.side_m = 200.0;
        let hunter = add_side(&mut s, 1, 10.0, 100.0, 1);
        let quarry = add_side(&mut s, 2, 190.0, 100.0, 2);
        s.actors.get_mut(&hunter).unwrap().run_ms = Some(1.0);
        s.space.chases.insert(hunter, quarry);
        (s, hunter, quarry)
    };
    // by day on open ground he is seen 180 m away
    let (mut s, hunter, quarry) = mk("seen");
    assert!(space::chase_sees(&mut s, hunter, quarry));
    assert!(!space::escaped(&mut s, hunter, quarry));
    assert!(space::chase_step(&mut s, &Moves::new()).is_empty());
    assert!(s.space.chases.contains_key(&hunter));
    // in a thick wood (sight path 20 m) he is neither seen nor heard at that distance
    let (mut s, hunter, quarry) = mk("wood");
    s.config.sight_path_m = Some(20.0);
    assert!(!space::chase_sees(&mut s, hunter, quarry));
    assert!(!space::chase_hears(&s, hunter, quarry), "a runner is not heard 170 m away");
    let ev = space::chase_step(&mut s, &Moves::new());
    assert_eq!(ev.len(), 1);
    assert_eq!((ev[0].kind.clone(), ev[0].actor), (SceneEventKind::GotAway, Some(quarry)));
    assert!(s.space.chases.is_empty());
    // close by he is heard even in the wood
    s.set_pos(quarry, we_core::geo::Xy::new(14.0, 100.0));
    assert!(space::chase_hears(&s, hunter, quarry));
    // the wood also hides people from plain sight
    let mut p = crate::scene::Percepts::new();
    s.set_pos(quarry, we_core::geo::Xy::new(190.0, 100.0));
    crate::registry::standard().perceive(&mut s, &mut p).unwrap();
    assert!(!p.get(&hunter).is_some_and(|l| l.iter().any(|x| x.src == we_contracts::perception::PerceptSource::Actor(quarry))));
}
