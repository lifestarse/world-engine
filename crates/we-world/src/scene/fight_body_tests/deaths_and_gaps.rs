//! Tests of death causes and gaps told to the world, bodies brought up to the scene start, fighters under water, and a saved fight.

use super::*;

/// The hours before a water scene were not lived in its water, except by who is in it already.
#[test]
pub(super) fn the_time_before_a_water_scene_is_not_spent_in_its_water() {
    let (mut e, id, _, c) = pair(SceneKind::Daily);
    let now = e.st.now;
    let mut run = e.scenes.remove(&id).unwrap();
    run.water = true;
    // Shallow: he stands in it.
    run.scene.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
        depth_m: 1.0,
        ..lake()
    });
    for wet in [false, true] {
        let p = e.st.people.get_mut(c).unwrap();
        p.cursor = now.saturating_add(Span::minutes(-10));
        let b = p.body.as_mut().unwrap();
        if wet {
            b.water.enter(Some(28.0));
        }
        e.cast_to_moment(&mut run, now);
        assert_eq!(body(&e, c).water.in_water, wet);
        assert_eq!(e.st.people.get(c).unwrap().cursor, now);
    }
}

/// A scene may be opened before it starts: the cast lives the time up to its first moment before
/// that moment is perceived.
#[test]
pub(super) fn the_cast_of_a_scene_that_starts_later_is_brought_up_to_its_first_moment() {
    let (mut e, mut spec, a, b) = two(SceneKind::Daily);
    let opened = e.st.now;
    let start = opened.saturating_add(Span::minutes(30));
    spec.start = start;
    let id = e.open_scene(spec).unwrap();
    e.attach(a, ControlMode::External).unwrap();
    assert_eq!(e.st.people.get(a).unwrap().cursor, opened);
    e.st.now = start;
    e.run_scenes().unwrap();
    let run = &e.scenes[&id];
    assert!(
        run.ready && run.scene.moment == 0,
        "moment 0 waits for its decision"
    );
    for p in [a, b] {
        assert_eq!(e.st.people.get(p).unwrap().cursor, start);
    }
}

/// Who does not live to the scene is dead in the world, with the cause of his body by the name the
/// daily tick gives it, and the scene does not open on him.
#[test]
pub(super) fn a_body_that_dies_before_the_scene_is_a_recorded_death() {
    let (mut e, spec, _, c) = two(SceneKind::Daily);
    let now = e.st.now;
    let p = e.st.people.get_mut(c).unwrap();
    p.cursor = now.saturating_add(Span::minutes(-720));
    p.body.as_mut().unwrap().wounds.push(leg_cut(600.0, now));
    assert!(matches!(e.open_scene(spec), Err(SceneError::Spec(_))));
    assert!(!alive(&e, c) && e.scenes.is_empty());
    assert_eq!(causes(&mut e, c), vec!["bloodloss".to_string()]);
    assert_eq!(cause_gaps(&e), 0);
}

/// A death the fight tells by a cause the body does not take from it is a gap, not silence.
#[test]
pub(super) fn a_fight_death_the_body_does_not_take_is_a_gap() {
    const CODE: &str = "world.scene.body_death";
    let (mut e, id, _, c) = pair(SceneKind::Fight);
    let ca = ActorId::Person(c);
    let mut run = e.scenes.remove(&id).unwrap();
    let f = run.scene.fight.as_mut().unwrap();
    f.status.entry(ca).or_default().insert(FightStatus::Dead);
    let told = |cause: &str| BTreeMap::from([(ca, cause.to_string())]);
    e.fight_deaths(&run, &told("blood_loss"));
    assert_eq!(gap_subjects(&e, CODE), vec![format!("{ca} blood_loss")]);
    assert!(body(&e, c).vit.alive, "the gap kills nobody");
    // A body that is dead already keeps its own cause.
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    assert!(b.die_from_fight(we_body::types::DeathCause::Wound, &mut Vec::new()));
    e.fight_deaths(&run, &told("asphyxia"));
    let own = Some(we_body::types::DeathCause::Wound);
    assert_eq!(body(&e, c).vit.death_cause, own);
    assert_eq!(gap_subjects(&e, CODE).len(), 1);
}

#[test]
pub(super) fn every_cause_the_fight_tells_is_a_cause_of_the_body() {
    use we_body::types::DeathCause as D;
    for wounded in [true, false] {
        assert_eq!(body_death("asphyxia", wounded), Some(D::Asphyxia));
        // The body's own to tell: a fight that tells it for a world body is a gap.
        assert_eq!(body_death("blood_loss", wounded), None);
        assert_eq!(body_death("heatstroke", wounded), Some(D::Heatstroke));
        assert_eq!(body_death("hypothermia", wounded), Some(D::Hypothermia));
        assert_eq!(body_death("lightning", wounded), None);
    }
    // A shock death is one of the wounds, or of the lost blood when no wound is left.
    assert_eq!(body_death("shock", true), Some(D::Wound));
    assert_eq!(body_death("shock", false), Some(D::BloodLoss));
}

/// A dive or a shove under in the fight is a request to the world body, which carries it out in
/// its own step (w3 3.15).
#[test]
pub(super) fn the_body_tick_takes_a_fighter_under_water_and_up_again() {
    let (mut e, id, _, c) = pair(SceneKind::Fight);
    let ca = ActorId::Person(c);
    let mut run = e.scenes.remove(&id).unwrap();
    run.water = true;
    run.scene.env.as_mut().unwrap().water = Some(lake());
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.profile.swim = 100.0;
    b.profile.apnea_trained = 1.0;
    // Up; put under; still under; up again by his own move.
    let steps = [
        ("wait", false),
        ("dive", true),
        ("wait", true),
        ("float", false),
    ];
    for (i, (key, under)) in steps.into_iter().enumerate() {
        if key == "dive" {
            let f = run.scene.fight.as_mut().unwrap();
            f.status.entry(ca).or_default().insert(FightStatus::Under);
        }
        let own = moment::MoveSpec {
            key: key.into(),
            target: None,
            forced: false,
        };
        let own = BTreeMap::from([(ca, own)]);
        let (at, t_end) = (run.time_of(i as u32), run.time_of(i as u32 + 1));
        let began = run.scene.present();
        e.body_tick(
            &mut run,
            id,
            at,
            t_end,
            &began,
            &own,
            &BTreeMap::new(),
            &Moves::new(),
            &BTreeMap::new(),
            &mut BTreeMap::new(),
        );
        let w = &e.st.people.get(c).unwrap().body.as_ref().unwrap().water;
        assert!(w.in_water, "step {i}");
        assert_eq!(w.head == we_body::types::HeadPos::Under, under, "step {i}");
        assert_eq!(w.held_s > 0.0, under, "step {i}");
        let f = run.scene.fight.as_ref().unwrap();
        assert_eq!(f.has_status(ca, FightStatus::Under), under, "step {i}");
    }
}

/// Whom the ledger names in the gaps of that save (`Fight: <actor>:<why>`), sorted.
pub(super) fn unmade_saves(e: &Engine<MemStore>) -> Vec<String> {
    let mut out: Vec<String> = gap_subjects(e, SAVE).iter().map(|s| saver(s)).collect();
    out.sort();
    out
}

pub(super) fn saver(subject: &str) -> String {
    let told = subject
        .strip_prefix("Fight: ")
        .expect("the subject leads with the link");
    told.split_once(':')
        .expect("the actor, then the reason")
        .0
        .to_string()
}

/// Darkness calls for a fear save; a shift that is no number makes the save impossible.
pub(super) fn spoil_fear_saves(e: &mut Engine<MemStore>, id: SceneId, who: &[PersonId]) {
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    sc.env.as_mut().unwrap().lux = 0.0;
    for p in who {
        sc.society.fear.insert(ActorId::Person(*p), f64::NAN);
    }
}

/// Not every "no" is missing data (ARCHITECTURE 5.6): a hold order keeps a man from fleeing by
/// the rules, so his flight tells the world no more gaps than his waiting does.
#[test]
pub(super) fn a_flight_refused_by_a_hold_order_is_no_gap_of_the_world() {
    let moment = |kind: MenuKind| {
        let (mut e, id, a, b) = pair(SceneKind::Fight);
        // The other goes for him, else the fight is over with this moment.
        fights(&mut e, b, "press", a);
        let ctrl = e.attach(a, ControlMode::External).unwrap();
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind,
            say: None,
            to: None,
        });
        spoil_fear_saves(&mut e, id, &[a, b]);
        let ha = ActorId::Person(a);
        let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
        sc.society.holding.insert(ha, true);
        e.resolve_moment(id).unwrap();
        let sc = &e.scenes[&id].scene;
        assert!(we_links::society::holds_ground(sc, ha), "the order stands");
        // The gaps of the same moment still arrive.
        assert!(unmade_saves(&e).contains(&ha.to_string()));
        assert_eq!(gap_subjects(&e, "hold.no_flee"), Vec::<String>::new());
        sc.diag.clone()
    };
    let waits = moment(MenuKind::Wait);
    let by_fight = moment(MenuKind::Fight {
        key: "flee".into(),
        target: None,
    });
    let by_verb = moment(MenuKind::World {
        verb: "flee".into(),
        target: None,
    });
    assert_eq!(by_fight, waits);
    assert_eq!(by_verb, waits);
}

#[test]
pub(super) fn a_refused_fear_save_reaches_the_world_and_outlives_the_scene() {
    let (mut e, id, a, b) = pair(SceneKind::Fight);
    all_wait(&mut e, &[a, b]);
    spoil_fear_saves(&mut e, id, &[a, b]);
    let mut want = vec![
        ActorId::Person(a).to_string(),
        ActorId::Person(b).to_string(),
    ];
    want.sort();
    assert_eq!(gap_subjects(&e, SAVE), Vec::<String>::new());
    e.resolve_moment(id).unwrap();
    assert_eq!(unmade_saves(&e), want, "told in the moment it happened");
    e.close_scene(id, "skip", None).unwrap();
    assert!(e.scenes.is_empty());
    assert_eq!(unmade_saves(&e), want);
    // The log has each of them once, though the close read the scene again.
    e.commit(false, false).unwrap();
    let mut logged: Vec<String> = e
        .god()
        .events_of::<GapReported>()
        .unwrap()
        .into_iter()
        .filter(|g| g.code == SAVE)
        .filter_map(|g| g.subject)
        .map(|s| saver(&s))
        .collect();
    logged.sort();
    assert_eq!(logged, want);
}

impl we_links::Link for RefusesStart {
    fn id(&self) -> we_links::LinkId {
        we_links::LinkId::Perception
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut we_links::LinkWorld<'_>) -> Result<(), String> {
        s.gap(we_links::LinkId::Perception, "t.start", "x");
        Err("refused".into())
    }
}

#[test]
pub(super) fn a_refused_start_still_tells_its_gaps() {
    let (mut e, spec, _, _) = two(SceneKind::Daily);
    let reg = we_links::LinkRegistry::build(vec![Box::new(RefusesStart)]).unwrap();
    e.set_links(Box::leak(Box::new(reg)));
    assert!(matches!(e.open_scene(spec), Err(SceneError::Link(_))));
    assert!(e.scenes.is_empty());
    assert_eq!(
        gap_subjects(&e, "t.start"),
        vec!["Perception: x".to_string()]
    );
    e.commit(false, false).unwrap();
    let logged = e.god().events_of::<GapReported>().unwrap();
    let logged: Vec<Option<String>> = logged
        .into_iter()
        .filter(|g| g.code == "t.start")
        .map(|g| g.subject)
        .collect();
    assert_eq!(logged, vec![Some("Perception: x".to_string())]);
}

#[test]
pub(super) fn a_gap_noted_after_the_last_moment_is_told_at_the_close() {
    let (mut e, id, _, _) = pair(SceneKind::Daily);
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    sc.gap(we_links::LinkId::Fight, "t.late", "x");
    e.close_scene(id, "skip", None).unwrap();
    assert_eq!(gap_subjects(&e, "t.late"), vec!["Fight: x".to_string()]);
}

#[test]
pub(super) fn the_body_state_of_an_open_fight_survives_a_save() {
    let (mut e, id, _, c) = pair(SceneKind::Fight);
    let ca = ActorId::Person(c);
    let body = we_contracts::fight::BodyState {
        core_c: Some(34.5),
        shiver_reserve: Some(0.4),
        immersed_s: Some(12.0),
        breath_held_s: Some(9.0),
        hands_numb_at_s: Some(10.0),
        aspirated: true,
        choke_out_s: Some(3.0),
        sank_unconscious: true,
    };
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    sc.actors.get_mut(&ca).unwrap().sheet.body = body.clone();
    let f = sc.fight.as_mut().unwrap();
    f.bodies.get_mut(&ca).unwrap().body = body.clone();
    e.close().unwrap();
    let print = e.fingerprint().unwrap();
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(again.fingerprint().unwrap(), print);
    let sc = &again.scenes[&id].scene;
    assert_eq!(sc.actors[&ca].sheet.body, body);
    assert_eq!(sc.fight.as_ref().unwrap().bodies[&ca].body, body);
    assert!(
        sc.actors[&ca].world_body,
        "his breath stays the world body's"
    );
}

#[test]
pub(super) fn a_scene_death_without_a_cause_is_a_gap() {
    let (mut e, id, _, c) = pair(SceneKind::Daily);
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    sc.actors.get_mut(&ActorId::Person(c)).unwrap().alive = false;
    e.resolve_moment(id).unwrap();
    assert!(!alive(&e, c));
    assert_eq!(causes(&mut e, c), vec![DEATH_CAUSE_UNKNOWN.to_string()]);
    assert_eq!(cause_gaps(&e), 1);
}

#[test]
pub(super) fn the_fight_rows_of_a_moment_tell_the_causes_of_its_deaths() {
    let a = |n: u64| ActorId::Person(PersonId(n));
    let row = |code: &str, cause: Option<&str>, who: u64| {
        let kind = SceneEventKind::Fight {
            code: code.into(),
            forced: true,
            weapon: None,
            part: None,
            cause: cause.map(str::to_string),
        };
        SceneEvent::new(kind, Some(a(who)), 0)
    };
    let hazard = |cause: DeathCause, who: u64| {
        SceneEvent::new(SceneEventKind::Death { cause }, Some(a(who)), 0)
    };
    let told = fight_causes(&[
        // A faint has a cause too, but it is not a death.
        row("fainted", Some("heatstroke"), 1),
        row("died", Some("shock"), 2),
        row("drowned", None, 3),
        row("died", None, 4),
        // A hazard death is not the fight's: the `Death` event names it (`link_death_code`).
        hazard(DeathCause::Lightning, 5),
        hazard(DeathCause::Rubble, 2),
        // The first cause told stands.
        row("died", Some("asphyxia"), 2),
    ]);
    let want = [(2, "shock"), (3, "drowning")];
    let want: BTreeMap<ActorId, String> = want
        .into_iter()
        .map(|(n, c)| (a(n), c.to_string()))
        .collect();
    assert_eq!(told, want);
    assert_eq!(link_death_code(&DeathCause::Other("fall".into())), "fall");
}

impl we_links::Link for KillsByShock {
    fn id(&self) -> we_links::LinkId {
        we_links::LinkId::Perception
    }
    fn resolve(&self, s: &mut Scene, _m: &Moves) -> Result<Vec<SceneEvent>, String> {
        let f = s.fight.as_mut().ok_or("no fight")?;
        f.status
            .entry(self.0)
            .or_default()
            .insert(FightStatus::Dead);
        s.actors.get_mut(&self.0).ok_or("nobody")?.alive = false;
        let died = SceneEventKind::Fight {
            code: we_fight::Code::Died.key().into(),
            forced: true,
            weapon: None,
            part: None,
            cause: Some("shock".into()),
        };
        let death = SceneEventKind::Death {
            cause: DeathCause::Other("shock".into()),
        };
        Ok([died, death]
            .into_iter()
            .map(|k| SceneEvent::new(k, Some(self.0), s.moment))
            .collect())
    }
}

/// The log names what the body of the killed died of, not the word of the fight.
#[test]
pub(super) fn a_shock_death_is_recorded_by_the_cause_of_the_body() {
    let (mut e, id, a, c) = pair(SceneKind::Fight);
    // Nobody acts: the only link of this test has no actions.
    all_wait(&mut e, &[a, c]);
    let kills = KillsByShock(ActorId::Person(c));
    let reg = we_links::LinkRegistry::build(vec![Box::new(kills)]).unwrap();
    e.set_links(Box::leak(Box::new(reg)));
    // No wound on the body: the shock was one of its lost blood.
    e.st.people
        .get_mut(c)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .wounds
        .clear();
    e.resolve_moment(id).unwrap();
    assert!(is_remains(&e, c));
    assert_eq!(causes(&mut e, c), vec!["blood_loss".to_string()]);
    assert_eq!(cause_gaps(&e), 0);
}
