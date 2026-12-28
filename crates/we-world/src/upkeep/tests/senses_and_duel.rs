//! Tests of sight, hearing and smell under wounds, blood loss, drink, sleep and water, one test of a fight faint, and the shared duel setup.

use super::*;

#[test]
pub(super) fn a_head_wound_lowers_the_sight_for_the_seating() {
    use we_core::scale::BodyPart;
    let mut e = bare(7, 4, |_| {});
    let p = people(&e);
    let id = open(&mut e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let spec = e.scenes[&id].spec.clone();
    let now = e.st.now;
    let ctx = e.st.step_ctx(p[0], now);
    let set = |e: &mut Engine<MemStore>, wounds: Vec<we_body::types::Wound>| {
        let b = e.st.people.get_mut(p[0]).unwrap().body.as_mut().unwrap();
        b.wake(
            we_body::types::Cause::Sound,
            &ctx,
            &e.or.body,
            &mut Vec::new(),
        );
        assert!(!b.asleep());
        b.wounds = wounds;
    };
    let gaps = |e: &Engine<MemStore>| {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == "seat.wound")
            .map(|(_, about)| about.unwrap_or("").to_string())
            .collect::<Vec<_>>()
    };
    set(&mut e, Vec::new());
    let healthy = e.seat_sight(p[0]).unwrap();
    assert!(healthy > 0.0);
    set(&mut e, vec![wound(1, BodyPart::Head, 4, now)]);
    let hurt = e.seat_sight(p[0]).unwrap();
    assert!(
        (hurt - 0.2 * healthy).abs() < 1e-12,
        "healthy {healthy}, hurt {hurt}"
    );
    e.seat_cast(&spec, None, 30.0);
    assert!(gaps(&e).is_empty(), "a well-formed wound is no gap");
    // A stored row outside the schema does not blind him; the seating reports it.
    let mut bad = wound(2, BodyPart::Head, 1, now);
    bad.severity = 9;
    set(&mut e, vec![bad.clone()]);
    assert_eq!(e.seat_sight(p[0]), Some(healthy));
    e.seat_cast(&spec, None, 30.0);
    let one = gaps(&e);
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(one[0].contains(&format!("{:?}", p[0])), "{one:?}");
    // A second person hurt the same way is reported too, by his own id; the first is not
    // repeated.
    let b = e.st.people.get_mut(p[1]).unwrap().body.as_mut().unwrap();
    b.wounds = vec![bad];
    e.seat_cast(&spec, None, 30.0);
    let two = gaps(&e);
    assert_eq!(two.len(), 2, "{two:?}");
    for who in &p[..2] {
        let id = format!("{who:?}");
        assert!(two.iter().any(|g| g.contains(&id)), "{id}: {two:?}");
    }
}

/// The seating takes its acuity from the same senses the observation uses: a drunk sees worse,
/// a sleeper sees nothing, and without a body both are unknown.
#[test]
pub(super) fn the_seat_sight_is_the_sight_of_the_persons_senses() {
    let mut e = bare(61, 2, |_| {});
    let p = people(&e)[0];
    let sober = e.person_senses(p).unwrap();
    assert!(sober.sight > 0.0 && sober.smell > 0.0);
    assert_eq!(e.seat_sight(p), Some(sober.sight));

    e.st.people
        .get_mut(p)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .intox
        .bac_g_l = 2.0;
    let drunk = e.seat_sight(p).unwrap();
    assert!(drunk < sober.sight, "{drunk} < {}", sober.sight);

    let ctx = e.st.step_ctx(p, e.st.now);
    let mut ev = Vec::new();
    let body = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
    body.fall_asleep(Some(60.0), None, &ctx, &mut ev);
    assert_eq!(e.seat_sight(p), Some(0.0));

    e.st.people.get_mut(p).unwrap().body = None;
    assert!(e.person_senses(p).is_none());
    assert_eq!(e.seat_sight(p), None);
}

/// A head wound takes the eyes and ears by its severity (s06 3.12: 4 leaves a fifth, 5 nothing),
/// for the seating and for the traces alike; a wound elsewhere takes neither.
#[test]
pub(super) fn a_head_wound_takes_the_sight_and_hearing_of_the_persons_senses() {
    use we_body::types::Wound;
    use we_contracts::scales::{Channel, WoundKind};
    use we_core::id::WoundId;
    use we_core::scale::BodyPart;
    use we_perception::senses::{perceive_traces, TraceAt};
    let mut e = bare(61, 2, |_| {});
    let p = people(&e)[0];
    let now = e.st.now;
    let mark = [TraceAt {
        key: we_contracts::keys::TraceKey::new("lock_scratches").unwrap(),
        channel: Channel::Sight,
        fresh: 1.0,
    }];
    let sees_mark = |s: &we_contracts::perception::Senses| {
        !perceive_traces(s, Some(10_000.0), &mark).is_empty()
    };
    let whole = e.person_senses(p).unwrap();
    assert!(whole.sight > 0.0 && whole.hearing > 0.0 && sees_mark(&whole));

    let mut wounded = |part: BodyPart, severity: u8| {
        let w = Wound::new(WoundId(1), part, WoundKind::Blunt, severity, 0.0, now);
        e.st.people
            .get_mut(p)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds = vec![w];
        let s = e.person_senses(p).unwrap();
        assert_eq!(e.seat_sight(p), Some(s.sight));
        s
    };
    let leg = wounded(BodyPart::LeftLeg, 4);
    assert_eq!((leg.sight, leg.hearing), (whole.sight, whole.hearing));
    let hurt = wounded(BodyPart::Head, 4);
    assert!(
        (hurt.sight - whole.sight * 0.2).abs() < 1e-12,
        "{} of {}",
        hurt.sight,
        whole.sight
    );
    assert!(hurt.hearing < whole.hearing);
    let blind = wounded(BodyPart::Head, 5);
    assert_eq!((blind.sight, blind.hearing), (0.0, 0.0));
    assert!(!sees_mark(&blind));
}

/// Two people of one age do not see alike: each has the acuity he was born with, in the seating and in the
/// traces.
#[test]
pub(super) fn each_sees_with_his_own_eyes() {
    let mut e = bare(61, 2, |_| {});
    let p = people(&e)[0];
    let mut with = |acuity: f64| {
        e.st.people
            .get_mut(p)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .profile
            .sight = acuity;
        let s = e.person_senses(p).unwrap().sight;
        assert_eq!(e.seat_sight(p), Some(s));
        s
    };
    let (dull, sharp) = (with(0.84), with(1.0));
    assert!((dull / sharp - 0.84).abs() < 1e-12, "{dull} of {sharp}");
}

/// w3 3.6.3: a person in blood-loss shock sees half as sharply and hears 10 dB worse, for the
/// seating and for the traces alike; a loss below the shock share takes neither.
#[test]
pub(super) fn blood_loss_shock_halves_the_sight_and_dulls_the_hearing_of_the_persons_senses() {
    use we_perception::senses::observer::{SHOCK_LOSS_DB, SHOCK_SIGHT};
    let mut e = bare(61, 2, |_| {});
    let p = people(&e)[0];
    let whole = e.person_senses(p).unwrap();
    let whole_loss = whole.hearing_loss_db.unwrap();
    assert!(whole.sight > 0.0);

    let mut bled = |share: f64| {
        let b = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
        b.blood.lost_l = share * b.blood_volume_l();
        let s = e.person_senses(p).unwrap();
        assert_eq!(e.seat_sight(p), Some(s.sight));
        s
    };
    assert_eq!(bled(0.1), whole);
    // Shock (0.2) and the unconscious share (0.4) alike.
    for share in [0.2, 0.42] {
        let s = bled(share);
        assert!(
            (s.sight - whole.sight * SHOCK_SIGHT).abs() < 1e-12,
            "{share}: {} of {}",
            s.sight,
            whole.sight
        );
        let loss = s.hearing_loss_db.unwrap();
        assert!(
            (loss - whole_loss - SHOCK_LOSS_DB).abs() < 1e-9,
            "{share}: {loss} dB of {whole_loss} dB"
        );
    }
}

/// s08 3.9: with the head under water nothing is smelled and the acuity is a tenth. The mouth in
/// the water is not the head under it, and out of the water the head position says nothing.
#[test]
pub(super) fn a_head_under_water_smells_nothing_and_sees_a_tenth() {
    use we_body::types::HeadPos;
    use we_contracts::scales::Channel;
    use we_perception::senses::{perceive_traces, TraceAt};
    let mut e = bare(61, 2, |_| {});
    let p = people(&e)[0];
    let smoke = [TraceAt {
        key: we_contracts::keys::TraceKey::new("smoke_smell").unwrap(),
        channel: Channel::Smell,
        fresh: 1.0,
    }];
    let dry = e.person_senses(p).unwrap();
    assert!(dry.sight > 0.0 && dry.smell > 0.0);
    assert_eq!(perceive_traces(&dry, None, &smoke).len(), 1);

    let mut senses = |in_water: bool, head: HeadPos| {
        let b = e.st.people.get_mut(p).unwrap().body.as_mut().unwrap();
        b.water.in_water = in_water;
        b.water.head = head;
        e.person_senses(p).unwrap()
    };
    assert_eq!(senses(true, HeadPos::Above), dry);
    assert_eq!(senses(true, HeadPos::MouthIn), dry);
    assert_eq!(senses(false, HeadPos::Under), dry);

    let under = senses(true, HeadPos::Under);
    assert_eq!(under.smell, 0.0);
    assert!(perceive_traces(&under, None, &smoke).is_empty());
    assert!(
        (under.sight - dry.sight * 0.1).abs() < 1e-12,
        "{} of {}",
        under.sight,
        dry.sight
    );
}

#[test]
pub(super) fn a_fight_faint_reaches_the_body_and_the_sheet() {
    let mut e = bare(7, 4, |_| {});
    let p = people(&e);
    let id = open(
        &mut e,
        SceneKind::Fight,
        &[(p[0], Some(1)), (p[1], Some(2))],
    );
    let mut run = e.scenes.remove(&id).unwrap();
    assert!(run.scene.fight.is_some());
    let a = ActorId::Person(p[1]);
    let rows = vec![FightRow::new("fainted", Some(a), None)];
    e.body_faint(&mut run, id, &rows, &BTreeSet::new());
    let b = e.st.people.get(p[1]).unwrap().body.as_ref().unwrap();
    assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
    assert!(run.scene.actors[&a].unconscious);
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    let f = run.scene.fight.as_ref().unwrap();
    let keys: Vec<&str> = f.bodies[&a].conditions.keys().map(|k| k.as_str()).collect();
    assert!(
        keys.contains(&"fainted") && keys.contains(&"unconscious"),
        "{keys:?}"
    );
    assert_eq!(run.scene.actors[&a].sheet, f.bodies[&a]);
    // A shock row that cleared the faint wakes a shock faint.
    let fainted0: BTreeSet<ActorId> = [a].into();
    if let Some(f) = run.scene.fight.as_mut() {
        f.bodies
            .get_mut(&a)
            .unwrap()
            .conditions
            .retain(|k, _| k.as_str() != "fainted");
    }
    e.body_faint(
        &mut run,
        id,
        &[FightRow::new("shock", Some(a), None)],
        &fainted0,
    );
    assert!(e
        .st
        .people
        .get(p[1])
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .vit
        .loc_cause
        .is_none());
    // The breath of the fight is not the world body's: the sync keeps it, in water too, where the
    // fight's port alone rules its clock. The core is the body's.
    let state = we_contracts::fight::BodyState {
        core_c: Some(34.5),
        breath_held_s: Some(14.0),
        sank_unconscious: true,
        ..Default::default()
    };
    if let Some(f) = run.scene.fight.as_mut() {
        f.bodies.get_mut(&a).unwrap().body = state.clone();
    }
    // Head under water: the fight status says so.
    if let Some(b) = e.st.people.get_mut(p[1]).and_then(|x| x.body.as_mut()) {
        b.water.in_water = true;
        b.water.head = HeadPos::Under;
    }
    e.sync_fight_sheets(&mut run, at);
    assert!(run
        .scene
        .fight
        .as_ref()
        .unwrap()
        .has_status(a, FightStatus::Under));
    let got = &run.scene.actors[&a].sheet.body;
    assert_eq!(
        (got.breath_held_s, got.sank_unconscious),
        (state.breath_held_s, true)
    );
    assert_ne!(
        got.core_c,
        Some(34.5),
        "the core is that of the body, not of the fight"
    );
    e.scenes.insert(id, run);
}

/// A fight scene of two persons at arm's length, taken out of the engine. The scene has no
/// light reading, so nobody makes a fear save for the dark and the moves given are the moves
/// made.
pub(super) fn duel(seed: u64) -> (Engine<MemStore>, SceneRun, PersonId, PersonId) {
    let mut e = bare(seed, 4, |_| {});
    let p = people(&e);
    let id = open(
        &mut e,
        SceneKind::Fight,
        &[(p[0], Some(1)), (p[1], Some(2))],
    );
    let mut run = e.scenes.remove(&id).unwrap();
    run.scene.env = None;
    let mid = run.scene.side_m / 2.0;
    for (q, dx) in [(p[0], 0.0), (p[1], 0.5)] {
        let a = ActorId::Person(q);
        let at = Xy {
            x: mid + dx,
            y: mid,
        };
        run.scene.actors.get_mut(&a).unwrap().pos = Some(at);
        let f = run.scene.fight.as_mut().unwrap();
        f.arena.pos.insert(a, at);
    }
    (e, run, p[0], p[1])
}

/// One fight moment as the stage runs it: the fight, its faint rows to the bodies, the step of
/// `who`'s body in `env`, the sync. Returns the rows of the fight.
pub(super) fn fight_moment(
    e: &mut Engine<MemStore>,
    run: &mut SceneRun,
    moves: &we_links::Moves,
    who: PersonId,
    env: &we_contracts::body::BodyEnv,
) -> Vec<FightRow> {
    let fainted0: BTreeSet<ActorId> = run
        .scene
        .fight
        .as_ref()
        .unwrap()
        .bodies
        .iter()
        .filter(|(_, s)| s.conditions.keys().any(|k| k.as_str() == faint::FAINTED))
        .map(|(a, _)| *a)
        .collect();
    let rows: Vec<FightRow> = we_links::fight::run_moment(&mut run.scene, moves)
        .iter()
        .filter_map(|ev| match &ev.kind {
            we_links::SceneEventKind::Fight { code, .. } => {
                let target = match &ev.target {
                    we_links::Target::Actor(t) => Some(*t),
                    _ => None,
                };
                Some(FightRow::new(code, ev.actor, target))
            }
            _ => None,
        })
        .collect();
    let id = run.id;
    e.body_faint(run, id, &rows, &fainted0);
    let own = moves.get(&ActorId::Person(who));
    let own = own.and_then(|m| m.fight.as_deref());
    step_body(e, run, who, env, run.scene.step_s, own);
    run.scene.advance_clock();
    let at = run.next_time();
    e.sync_fight_sheets(run, at);
    rows
}

pub(super) fn step_body(
    e: &mut Engine<MemStore>,
    run: &SceneRun,
    who: PersonId,
    env: &we_contracts::body::BodyEnv,
    seconds: f64,
    fight_move: Option<&str>,
) {
    let ctx = e.st.step_ctx(who, run.next_time());
    let params = e.or.body.clone();
    let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
    let act = we_body::body::BodyAction {
        head_under: put_under(&run.scene, ActorId::Person(who), b, fight_move),
        ..Default::default()
    };
    b.step(seconds, env, &act, &ctx, &params, &mut Vec::new());
}

pub(super) fn land() -> we_contracts::body::BodyEnv {
    we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        rh: Some(0.5),
        depth_m: Some(0.0),
        ..Default::default()
    }
}

pub(super) fn vit(e: &Engine<MemStore>, p: PersonId) -> &we_body::types::Vitals {
    &e.st.people.get(p).unwrap().body.as_ref().unwrap().vit
}

pub(super) fn status(run: &SceneRun, a: ActorId, s: FightStatus) -> bool {
    run.scene.fight.as_ref().unwrap().has_status(a, s)
}

pub(super) fn has_row(rows: &[FightRow], code: Code, a: ActorId) -> bool {
    rows.iter()
        .any(|r| r.code == code.key() && r.actor == Some(a))
}

/// The holder keeps a body hold on the captive, who lies.
pub(super) fn choke_moves(h: ActorId, c: ActorId) -> we_links::Moves {
    let keep = we_links::MoveRec {
        fight: Some("keep".into()),
        target: we_links::Target::Actor(c),
        ..Default::default()
    };
    [(h, keep)].into()
}
