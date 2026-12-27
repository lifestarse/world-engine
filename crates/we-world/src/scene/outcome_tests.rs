use super::*;
use crate::config::EngineConfig;
use crate::{ControlMode, StopReason};
use we_contracts::control::Intent;
use we_contracts::scales::{FearState, MoveClass};
use we_core::event::GapReported;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_links::hazards::HazardFright;
use we_links::{Link, LinkId, LinkRegistry, LinkWorld, Point};
use we_mind::events::MindEvent;
use we_sim::SimEvent;

fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = persons;
    Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap()
}

fn people(e: &Engine<MemStore>) -> Vec<PersonId> {
    e.st.people
        .iter()
        .filter(|(_, p)| p.core.alive && p.body.is_some())
        .map(|(p, _)| p)
        .collect()
}

/// Brings the cast to `place` and describes a daily scene of 5 moments there.
fn daily(
    e: &mut Engine<MemStore>,
    place: PlaceId,
    cast: &[(PersonId, CastTier)],
    step_s: i64,
) -> SceneSpec {
    for (p, _) in cast {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(*p), place));
    }
    SceneSpec {
        key: SceneKey::new("t.daily").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(step_s),
        cast: cast
            .iter()
            .map(|(p, tier)| CastRole {
                actor: ActorId::Person(*p),
                tier: *tier,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: Vec::new(),
        max_moments: 5,
        beats: Vec::new(),
    }
}

/// spec-mind-perc:F4: a person enters a scene in the fear state of the fear a hazard left in
/// their mind, so the scene and the daily view tell the same; who has none comes in steady.
#[test]
fn a_person_enters_a_scene_with_the_stored_fear() {
    let mut e = bare(73, 4);
    let who = people(&e);
    let (scared, calm) = (who[0], who[1]);
    let site = e.st.people.get(scared).unwrap().core.site;
    let place = e.graphs[&site].home_of[&scared];
    let now = e.st.now.minute().0;
    let mind = &mut e.st.people.get_mut(scared).unwrap().mind;
    we_mind::effects::raise_fear(mind, scared, now, 90.0, &e.or.mind);
    let c = e.attach(scared, ControlMode::External).unwrap();
    let cast = [(scared, CastTier::Lead), (calm, CastTier::Second)];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    let fear = |p: PersonId| e.scenes[&id].scene.actors[&ActorId::Person(p)].fear;
    assert_eq!(
        (fear(scared), fear(calm)),
        (FearState::Panic, FearState::Steady)
    );
    assert_eq!(e.observe(c).unwrap().me.fear, FearState::Panic);
}

/// spec-mind-perc:F4: a scene that starts in an hour takes the fear of its start, for the cast
/// and for who is admitted before it: a panic of now has calmed by then, and a scene never lowers
/// a fear state.
#[test]
fn a_scene_that_starts_later_takes_the_fear_of_its_start() {
    let mut e = bare(73, 4);
    let who = people(&e);
    let (cast, admitted) = (who[0], who[1]);
    let site = e.st.people.get(cast).unwrap().core.site;
    let place = e.graphs[&site].home_of[&cast];
    let now = e.st.now;
    for p in [cast, admitted] {
        let mind = &mut e.st.people.get_mut(p).unwrap().mind;
        we_mind::effects::raise_fear(mind, p, now.minute().0, 90.0, &e.or.mind);
        let felt = we_links::population::felt_fear(e.st.people.get(p).unwrap(), &e.or, now);
        assert_eq!(felt, FearState::Panic);
    }
    let mut spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
    spec.start = now.saturating_add(Span::hours(1));
    let id = e.open_scene(spec).unwrap();
    // Who is admitted brings the state of the body and the job too, as the cast does.
    let x = e.st.people.get_mut(admitted).unwrap();
    x.core.occupation = Some("cook".to_string());
    x.body.as_mut().unwrap().pain = 50.0;
    e.admit(id, admitted).unwrap();
    for p in [cast, admitted] {
        let fear = e.scenes[&id].scene.actors[&ActorId::Person(p)].fear;
        assert_eq!(fear, FearState::Steady, "{p:?}");
    }
    let a = &e.scenes[&id].scene.actors[&ActorId::Person(admitted)];
    assert_eq!((a.pain, a.job.as_deref()), (0.5, Some("cook")));
    assert!(a.needs.is_some());
}

/// Review pass 4: who is admitted with an old grave wound and no stored fear is not frightened by
/// it as by a new one.
#[test]
fn an_admitted_person_does_not_fear_old_wounds() {
    use we_contracts::keys::WoundId;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    let mut e = bare(73, 4);
    let who = people(&e);
    let (cast, admitted) = (who[0], who[1]);
    let site = e.st.people.get(cast).unwrap().core.site;
    let place = e.graphs[&site].home_of[&cast];
    let now = e.st.now;
    let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
    let id = e.open_scene(spec).unwrap();
    let wound =
        we_body::types::Wound::new(WoundId(1), BodyPart::LeftLeg, WoundKind::Crush, 4, 0.0, now);
    e.st.people
        .get_mut(admitted)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .wounds = vec![wound];
    e.admit(id, admitted).unwrap();
    let a = ActorId::Person(admitted);
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    assert_eq!(s.actors[&a].sheet.wounds.len(), 1);
    assert_eq!(s.body.seen.get(&a), Some(&1), "the old wound is known");
    let ev = we_links::body::fear_step(s);
    assert!(ev.iter().all(|x| x.actor != Some(a)), "{ev:?}");
    assert_eq!(s.actors[&a].fear, FearState::Steady);
}

/// Review pass 4: a skill sheet the mind refuses is told with the person and the reason, for the
/// cast and for who is admitted: the scene is refused to them, they do not play as unskilled ones.
#[test]
fn a_refused_skill_sheet_is_told_for_the_cast_and_the_admitted() {
    use we_core::scale::SkillId;
    let mut e = bare(64, 5);
    let p = people(&e);
    let (cast, admitted) = (p[0], p[1]);
    let place = e.st.whereabouts.place_of(ActorId::Person(cast)).unwrap();
    let odd = SkillId(40);
    for who in [cast, admitted] {
        e.st.people
            .get_mut(who)
            .unwrap()
            .mind
            .learned
            .insert(odd, 5);
    }
    let refused = |r: Result<(), SceneError>, who: PersonId| {
        let why = we_mind::MindError::UnknownSkill(odd);
        let want = we_links::population::ActorError::Skills(who, why);
        assert!(
            matches!(&r, Err(SceneError::Actor(got)) if *got == want),
            "{who:?}: {r:?}"
        );
    };
    let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
    refused(e.open_scene(spec).map(|_| ()), cast);
    e.st.people.get_mut(cast).unwrap().mind.learned.remove(&odd);
    let spec = daily(&mut e, place, &[(cast, CastTier::Lead)], 60);
    let id = e.open_scene(spec).unwrap();
    refused(e.admit(id, admitted), admitted);
}

/// Review pass 4 (w3 3.12.1): a controlled holder who picks flee in a fight is told that he stood.
#[test]
fn a_holder_who_flees_is_told_that_the_move_failed() {
    let mut told = 0;
    for seed in 64..70 {
        let mut e = bare(seed, 4);
        e.cfg.scene.can_max = 64;
        let p = people(&e);
        let me = ActorId::Person(p[0]);
        let place = e.st.whereabouts.place_of(me).unwrap();
        let c = e.attach(p[0], ControlMode::External).unwrap();
        let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
        let mut spec = daily(&mut e, place, &cast, 3);
        spec.kind = SceneKind::Fight;
        for (role, side) in spec.cast.iter_mut().zip([1, 2]) {
            role.side = Some(we_contracts::keys::SideId(side));
        }
        let id = e.open_scene(spec).unwrap();
        assert_eq!(
            e.run_until_decision(Span::minutes(1)).unwrap().stopped,
            StopReason::NeedDecision
        );
        e.scenes
            .get_mut(&id)
            .unwrap()
            .scene
            .society
            .holding
            .insert(me, true);
        let menu = e.observe(c).unwrap().menu;
        let flee = menu
            .iter()
            .find(|x| x.verb.as_str() == "flee")
            .expect("flee is offered")
            .id;
        assert!(e.submit(c, Intent::pick(flee)).unwrap().is_empty());
        assert_eq!(
            e.run_until_decision(Span::minutes(1)).unwrap().stopped,
            StopReason::NeedDecision
        );
        let s = &e.scenes[&id].scene;
        // The fight can frighten him into a panic, which breaks the hold.
        if s.fight
            .as_ref()
            .unwrap()
            .has_status(me, we_contracts::scales::FightStatus::Panic)
        {
            continue;
        }
        assert!(s.actors[&me].pos.is_some(), "seed {seed}: he stands");
        let results = e.observe(c).unwrap().results;
        assert!(
            results
                .iter()
                .any(|r| r.verb.as_str() == "flee" && r.feel == Feel::Stopped),
            "seed {seed}: {results:?}"
        );
        let evs = e.god().events_of::<WorldEvent>().unwrap();
        let failed = evs.iter().any(|w| matches!(w, WorldEvent::MoveFailed { actor, cause, .. } if *actor == me && cause == "holds_ground"));
        assert!(failed, "seed {seed}: no MoveFailed");
        told += 1;
    }
    assert!(told > 0, "somebody holds without a panic");
}

/// A deadly hazard of the current moment threatened `who`, as `harm_step` notes it.
fn threaten(e: &mut Engine<MemStore>, id: SceneId, who: PersonId) {
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    let minute = s.minute;
    s.hazards.frights.push(HazardFright {
        person: who,
        minute,
        fear: 100.0,
        panic: false,
    });
}

fn fear_of(e: &Engine<MemStore>, who: PersonId, minute: i64) -> f64 {
    let p = e.st.people.get(who).unwrap();
    p.mind.fear.at(minute, &e.or.mind.morale)
}

fn busy_until(e: &Engine<MemStore>, who: PersonId) -> i64 {
    e.st.people.get(who).unwrap().plan.busy_until
}

/// Minutes at which `who` fled.
fn flights(e: &Engine<MemStore>, who: PersonId) -> Vec<i64> {
    let evs = e.god().events_of::<SimEvent>().unwrap();
    evs.iter()
        .filter_map(|ev| match ev {
            SimEvent::Action {
                actor,
                verb,
                done: true,
                start,
                ..
            } if *actor == ActorId::Person(who) && verb.as_str() == we_sim::action::FLEE => {
                Some(start.minute().0)
            }
            _ => None,
        })
        .collect()
}

/// Logged rises of the stored fear of `who`.
fn fear_rows(e: &Engine<MemStore>, who: PersonId) -> usize {
    let evs = e.god().events_of::<SimEvent>().unwrap();
    evs.iter()
        .filter(|ev| matches!(ev, SimEvent::Mind(MindEvent::FearChanged(f)) if f.pid == who))
        .count()
}

/// spec-mind-perc:F4: a person cast in the middle of a long action leaves the scene in panic.
/// The action does not go on until its end: the next turn is at the end of the scene, and it is
/// the flight home. Who was not threatened goes on with the old action.
#[test]
fn a_panic_of_a_scene_breaks_off_the_plan_and_the_person_flees() {
    let mut e = bare(62, 5);
    let p = people(&e);
    let site = e.st.people.get(p[0]).unwrap().core.site;
    let (street, home) = (e.graphs[&site].street, e.graphs[&site].home_of[&p[0]]);
    assert_eq!(e.st.people.get(p[0]).unwrap().ext.home, Some(home));
    let m = e.st.now.minute().0;
    for q in [p[0], p[1]] {
        e.busy(q, 480);
    }
    let spec = daily(
        &mut e,
        street,
        &[(p[0], CastTier::Lead), (p[1], CastTier::Lead)],
        6,
    );
    let id = e.open_scene(spec).unwrap();
    threaten(&mut e, id, p[0]);
    e.advance(Span::minutes(2)).unwrap();
    assert!(!e.open_scenes().contains(&id), "5 moments of 6 s are over");
    assert_eq!(
        flights(&e, p[0]),
        vec![m],
        "flees at the minute the scene ended"
    );
    assert_eq!(e.st.whereabouts.place_of(ActorId::Person(p[0])), Some(home));
    assert_eq!(
        fear_rows(&e, p[0]),
        1,
        "the rise of the fear is logged once"
    );
    assert_eq!(flights(&e, p[1]), Vec::<i64>::new());
    assert_eq!(busy_until(&e, p[1]), m + 480, "a calm person goes on");
    assert_eq!(fear_rows(&e, p[1]), 0);
}

/// Gives `who` a job whose shift is on all day, every day: they leave a scene by schedule.
fn on_shift(e: &mut Engine<MemStore>, who: PersonId) {
    let lt = e.st.clock_of(who).local(e.st.now);
    let job: we_mind::person::work::Job = serde_json::from_value(serde_json::json!({
        "person": who,
        "occupation": "clerk",
        "hirer": serde_json::to_value(we_contracts::effect::Party::World).unwrap(),
        "shift": {"start": 0, "end": lt.day_minutes - 1},
        "workdays": 127,
        "wage": 0,
        "period_days": 7,
        "paid_to": 0,
        "state": "employed"
    }))
    .unwrap();
    e.st.people.get_mut(who).unwrap().econ.job = Some(job);
}

/// Stores a fear of 90 that no hazard of a scene raised.
fn panic_outside_the_scene(e: &mut Engine<MemStore>, who: PersonId) {
    let now = e.st.now.minute().0;
    let mind = &mut e.st.people.get_mut(who).unwrap().mind;
    we_mind::effects::raise_fear(mind, who, now, 90.0, &e.or.mind);
}

/// spec-mind-perc:F4: a fear the scene did not raise cannot interrupt a person it holds. The old
/// action is broken off when the scene ends: the person gets out of the house that burnt
/// meanwhile at that minute. (The fire itself frightens nobody a scene holds, DECISIONS 63.)
#[test]
fn a_household_fire_breaks_off_the_plan_when_the_scene_ends() {
    let mut e = bare(62, 5);
    let site = e.info.home_site;
    let now = e.st.now;
    let day =
        e.st.sites
            .get(site)
            .unwrap()
            .clock(e.st.epoch)
            .local(now)
            .day;
    // The same fires on a copy of the world: the scene is that of a person who survives them.
    let mut burnt = e.st.clone();
    we_sim::wide::house_fires(&mut burnt, &e.or, site, day, now, 1.0);
    let who = people(&e)
        .into_iter()
        .find(|p| burnt.people.get(*p).unwrap().core.alive)
        .expect("a survivor");
    let home = e.graphs[&site].home_of[&who];
    let m = now.minute().0;
    e.busy(who, 480);
    let spec = daily(&mut e, home, &[(who, CastTier::Lead)], 6);
    let id = e.open_scene(spec).unwrap();
    let ev = we_sim::wide::house_fires(&mut e.st, &e.or, site, day, now, 1.0);
    e.log_sim(ev);
    assert!(e.st.people.get(who).unwrap().ext.displaced.is_some());
    // Whatever the fear save gave: the person panics.
    panic_outside_the_scene(&mut e, who);
    we_sim::hazards::break_off(&mut e.st, &e.or, now, &[who]);
    assert_eq!(busy_until(&e, who), m + 480, "the scene holds the person");
    assert!(
        e.scenes[&id].scene.hazards.frights.is_empty(),
        "no hazard of the scene"
    );
    let out = we_sim::action::flee_target(&e.st, &e.or, who, now);
    assert!(out.is_some_and(|p| p != home), "out of the burnt house");
    e.advance(Span::minutes(2)).unwrap();
    assert!(!e.open_scenes().contains(&id), "at most 5 moments of 6 s");
    assert_eq!(
        flights(&e, who),
        vec![m],
        "flees at the minute the scene ended"
    );
}

/// spec-mind-perc:F4: the same for who leaves a scene that goes on. Who stays is still held.
#[test]
fn a_fear_from_outside_the_scene_breaks_off_the_plan_of_who_leaves() {
    let mut e = bare(61, 4);
    let p = people(&e);
    let (stays, leaves) = (p[0], p[1]);
    let site = e.st.people.get(stays).unwrap().core.site;
    let place = e.graphs[&site].home_of[&stays];
    let m = e.st.now.minute().0;
    on_shift(&mut e, leaves);
    for q in [stays, leaves] {
        e.busy(q, 480);
    }
    let cast = [(stays, CastTier::Lead), (leaves, CastTier::Second)];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    for q in [stays, leaves] {
        panic_outside_the_scene(&mut e, q);
    }
    // Moment 0: the shift calls one of them away.
    e.settle().unwrap();
    let left: Vec<ActorId> = e.scenes[&id].scene.actors.keys().copied().collect();
    assert_eq!(left, vec![ActorId::Person(stays)]);
    assert_eq!(busy_until(&e, leaves), m, "the old action is broken off");
    assert_eq!(busy_until(&e, stays), m + 480, "still in the scene");
    e.advance(Span::minutes(1)).unwrap();
    assert_eq!(flights(&e, leaves), vec![m]);
    assert_eq!(flights(&e, stays), Vec::<i64>::new());
}

/// spec-mind-perc:F4: who walks out of the scene after the hazard takes the fear along at once,
/// by choice or by schedule, while the scene goes on for the others.
#[test]
fn who_leaves_the_scene_takes_the_fear_along() {
    let mut e = bare(61, 4);
    let p = people(&e);
    let (stays, scheduled, chooses) = (p[0], p[1], p[2]);
    let site = e.st.people.get(stays).unwrap().core.site;
    let place = e.graphs[&site].home_of[&stays];
    let now = e.st.now;
    let m = now.minute().0;
    on_shift(&mut e, scheduled);
    e.busy(scheduled, 480);
    let c = e.attach(chooses, ControlMode::External).unwrap();
    let cast = [
        (stays, CastTier::Lead),
        (scheduled, CastTier::Second),
        (chooses, CastTier::Second),
    ];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    // The scene perceives moment 0 and waits for the controller; the clock stands still.
    let r = e.run_until_decision(Span::minutes(1)).unwrap();
    assert_eq!((r.stopped, e.st.now), (StopReason::NeedDecision, now));
    for q in [stays, scheduled, chooses] {
        threaten(&mut e, id, q);
    }
    let leave = e
        .observe(c)
        .unwrap()
        .menu
        .iter()
        .find(|x| x.class == MoveClass::Leave && x.target.is_some())
        .expect("an exit")
        .id;
    let issues = e.submit(c, Intent::pick(leave)).unwrap();
    assert!(issues.is_empty(), "the choice is taken: {issues:?}");
    let run = e.scenes.get(&id).expect("the scene goes on for who stays");
    let left: Vec<ActorId> = run.scene.actors.keys().copied().collect();
    assert_eq!(left, vec![ActorId::Person(stays)]);
    assert_eq!(fear_of(&e, scheduled, m), 100.0, "left by schedule");
    assert_eq!(fear_of(&e, chooses, m), 100.0, "left by choice");
    assert_eq!(
        fear_of(&e, stays, m),
        0.0,
        "still in the scene: stored at its end"
    );
    assert_eq!(busy_until(&e, scheduled), m, "the old action is broken off");
    e.detach(c).unwrap();
    e.advance(Span::minutes(1)).unwrap();
    assert_eq!(flights(&e, scheduled), vec![m]);
    assert_eq!((fear_rows(&e, scheduled), fear_rows(&e, chooses)), (1, 1));
}

/// Mild days without any storm: the daily hazard pass brings no event of its own.
struct CalmDays;

impl we_sim::oracles::WeatherOracle for CalmDays {
    fn at(&self, _: f64, _: f64, _: Instant) -> Option<we_sim::WeatherSample> {
        None
    }
    fn hazard_hours(
        &self,
        _: f64,
        _: f64,
        _: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let hour = we_hazards::local::HazardHour::calm(15.0, 60.0);
        Some(vec![hour; hours as usize])
    }
    fn month_climate(&self, _: f64, _: f64, _: Instant) -> Option<we_hazards::local::MonthClimate> {
        Some(we_hazards::local::MonthClimate::default())
    }
}

/// w2 3.6: a wave strikes the scene, one person leaves, and local midnight comes while the scene
/// is still open. The daily pass settles the wave for who was elsewhere, not a second time for
/// who left: their fright is not raised again hours later.
#[test]
fn who_left_the_scene_is_not_struck_again_at_midnight() {
    use we_hazards::local::{HazardEvent, HazardKind, Site};
    let mut e = bare(61, 4);
    let p = people(&e);
    let (stays, leaves, elsewhere) = (p[0], p[1], p[2]);
    let site = e.st.people.get(stays).unwrap().core.site;
    let place = e.graphs[&site].home_of[&stays];
    let (now, epoch) = (e.st.now, e.st.epoch);
    let ss = e.st.sites.get_mut(site).unwrap();
    ss.hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    let today = ss.clock(epoch).local(now).day;
    let midnight = ss
        .clock(epoch)
        .day_start(we_core::time::LocalDay(today.0 + 1));
    let start = ss.ledger_minute(epoch, now);
    let wave = "tsunami.test";
    ss.hazards.events.push(HazardEvent {
        id: wave.to_string(),
        day: today.0,
        minute: start - today.0 * i64::from(ss.day_min),
        dur_min: 30,
        near: true,
        start,
        // Hardly deadly: a threat to everybody that all of them survive and soon forget.
        data: HazardKind::Tsunami {
            wave_m: 0.1,
            death: 0.0001,
            mw: 7.0,
        },
    });
    let cast = [(stays, CastTier::Lead), (leaves, CastTier::Second)];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    let mut run = e.scenes.remove(&id).unwrap();
    we_links::hazards::harm_step(&mut run.scene);
    assert_eq!(
        run.scene.hazards.applied[wave].len(),
        2,
        "struck in the scene"
    );
    e.leave_scene(&mut run.scene, ActorId::Person(leaves), None, now);
    e.scenes.insert(id, run);
    assert_eq!(
        e.st.sites.get(site).unwrap().hazards.applied[wave],
        BTreeSet::from([leaves]),
        "who stays is recorded at the end"
    );
    assert!(
        fear_of(&e, leaves, now.minute().0) > 0.0,
        "took the fear along"
    );
    assert_eq!(
        fear_of(&e, leaves, midnight.minute().0),
        0.0,
        "calm by midnight"
    );

    e.or.weather = Some(std::sync::Arc::new(CalmDays));
    let evs = we_sim::hazards::local_day(&mut e.st, &e.or, site, today, midnight);
    let scared: Vec<PersonId> = evs
        .iter()
        .filter_map(|ev| match ev {
            SimEvent::Mind(MindEvent::FearChanged(f)) => Some(f.pid),
            _ => None,
        })
        .collect();
    assert!(
        scared.contains(&elsewhere),
        "the pass settles the wave: {evs:?}"
    );
    assert!(!scared.contains(&leaves), "settled in the scene already");
    assert!(!scared.contains(&stays), "still held by the scene");
}

/// A link that notes a gap in every moment, and fails the scene at one point if asked to.
struct Notes {
    fails: Option<Point>,
}

impl Link for Notes {
    fn id(&self) -> LinkId {
        LinkId::Perception
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
        if self.fails == Some(Point::SceneStart) {
            s.gap(self.id(), "test.start", "door");
            return Err("no start".into());
        }
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _m: &Moves) -> Result<Vec<we_links::SceneEvent>, String> {
        s.gap(self.id(), "test.resolve", "door");
        Ok(Vec::new())
    }
    fn scene_end(
        &self,
        _s: &mut Scene,
        _w: &mut LinkWorld<'_>,
        _l: Option<&SceneLog>,
    ) -> Result<(), String> {
        if self.fails == Some(Point::SceneEnd) {
            return Err("no end".into());
        }
        Ok(())
    }
}

/// A world whose scenes run on the link `Notes` alone, and a two-person scene for it.
fn noting(fails: Option<Point>) -> (Engine<MemStore>, SceneSpec) {
    let mut e = bare(61, 4);
    let reg = LinkRegistry::build(vec![Box::new(Notes { fails })]).unwrap();
    e.set_links(Box::leak(Box::new(reg)));
    let p = people(&e);
    let place = e.st.whereabouts.place_of(ActorId::Person(p[0])).unwrap();
    let spec = daily(
        &mut e,
        place,
        &[(p[0], CastTier::Lead), (p[1], CastTier::Lead)],
        60,
    );
    (e, spec)
}

/// The gaps of the link `Notes` in the event log: code and subject (it leads with the link).
fn link_gaps(e: &Engine<MemStore>) -> Vec<(String, String)> {
    e.god()
        .events_of::<GapReported>()
        .unwrap()
        .into_iter()
        .filter(|g| g.code.starts_with("test.") || g.code == "scene_end")
        .map(|g| (g.code, g.subject.unwrap()))
        .collect()
}

fn gap_row(code: &str, subject: &str) -> (String, String) {
    (code.to_string(), subject.to_string())
}

#[test]
fn a_gap_of_a_moment_is_logged_while_the_scene_is_open() {
    let (mut e, spec) = noting(None);
    let id = e.open_scene(spec).unwrap();
    e.advance(Span::minutes(1)).unwrap();
    assert!(e.open_scenes().contains(&id));
    assert_eq!(
        link_gaps(&e),
        vec![gap_row("test.resolve", "Perception: door")]
    );
}

/// The cursor over the gaps of the links is not saved: a restored run goes through all of them
/// again, and the saved gap log of the world keeps the event log free of a second row.
#[test]
fn a_restored_scene_does_not_log_its_gaps_again() {
    let (mut e, spec) = noting(None);
    let id = e.open_scene(spec).unwrap();
    e.advance(Span::minutes(1)).unwrap();
    let run = e.scenes.remove(&id).expect("the scene is open");
    let rows = run.scene.diag.len();
    assert!(rows > 0 && run.diag_logged == rows, "all handed over");
    let bytes = canon::to_canon_bytes(&run).unwrap();
    let back: SceneRun = canon::from_json_bytes(&bytes).unwrap();
    assert_eq!((back.diag_logged, back.scene.diag.len()), (0, rows));
    e.scenes.insert(id, back);
    e.advance(Span::minutes(1)).unwrap();
    assert_eq!(
        link_gaps(&e),
        vec![gap_row("test.resolve", "Perception: door")]
    );
}

/// The deaths in the event log: who and of what.
fn deaths(e: &Engine<MemStore>) -> Vec<(PersonId, String)> {
    let evs = e.god().events_of::<SimEvent>().unwrap();
    evs.into_iter()
        .filter_map(|ev| match ev {
            SimEvent::PersonDied { who, cause, .. } => Some((who, cause)),
            _ => None,
        })
        .collect()
}

/// Who died in a scene without a known cause, by the gap log.
fn unexplained(e: &Engine<MemStore>) -> Vec<String> {
    e.god()
        .events_of::<GapReported>()
        .unwrap()
        .into_iter()
        .filter(|g| g.code == "world.scene.death_cause")
        .map(|g| g.subject.unwrap())
        .collect()
}

/// A wave that kills everybody in the scene strikes in its next moment.
fn deadly_wave(e: &mut Engine<MemStore>, id: SceneId) {
    use we_hazards::local::{HazardEvent, HazardKind};
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    let start = we_links::hazards::window(s).0;
    s.hazards.ledger.as_mut().unwrap().events.push(HazardEvent {
        id: "tsunami.test".to_string(),
        day: start.div_euclid(1440),
        minute: start.rem_euclid(1440),
        dur_min: 5,
        near: true,
        start,
        data: HazardKind::Tsunami {
            wave_m: 3.0,
            death: 1.0,
            mw: 8.5,
        },
    });
}

/// w2 2.4: a wave that kills the cast of an open scene is the cause of their deaths in the event
/// log, by the name the daily hazard pass gives it.
#[test]
fn a_hazard_death_in_a_scene_keeps_its_cause() {
    use we_hazards::local::{DeathCause, Site};
    let mut e = bare(62, 5);
    let p = people(&e);
    let site = e.st.people.get(p[0]).unwrap().core.site;
    let place = e.graphs[&site].home_of[&p[0]];
    e.st.sites.get_mut(site).unwrap().hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    deadly_wave(&mut e, id);
    e.settle().unwrap();
    e.commit(false, false).unwrap();
    let by_day = we_sim::hazards::death_code(DeathCause::SweptByWave);
    let mut want = vec![(p[0], by_day.clone()), (p[1], by_day)];
    want.sort();
    let mut got = deaths(&e);
    got.sort();
    assert_eq!(got, want);
    assert_eq!(unexplained(&e), Vec::<String>::new());
}

/// w2 3.6: a wound a hazard gives in a scene has one id, on the scene's sheet and in the world's
/// body, so whoever presses it in the scene presses it in the body too.
#[test]
fn a_press_reaches_the_wound_a_hazard_gave_in_the_scene() {
    use we_contracts::effect::Effect;
    use we_contracts::scales::AidKind;
    use we_hazards::local::{HazardEvent, HazardKind, Site};
    let mut pressed = 0;
    for k in 0..60 {
        if pressed == 3 {
            break;
        }
        let mut e = bare(62, 4);
        let p = people(&e);
        let site = e.st.people.get(p[0]).unwrap().core.site;
        let place = e.graphs[&site].home_of[&p[0]];
        e.st.sites.get_mut(site).unwrap().hazard_site =
            Some(Site::flat(we_planet::Biome::Grassland));
        let ctrl = [p[0], p[1]].map(|x| e.attach(x, ControlMode::External).unwrap());
        let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
        let spec = daily(&mut e, place, &cast, 60);
        let id = e.open_scene(spec).unwrap();
        let s = &mut e.scenes.get_mut(&id).unwrap().scene;
        let start = we_links::hazards::window(s).0;
        s.hazards.ledger.as_mut().unwrap().events.push(HazardEvent {
            id: format!("quake.test.{k}"),
            day: start.div_euclid(1440),
            minute: start.rem_euclid(1440),
            dur_min: 1,
            near: true,
            start,
            data: HazardKind::Quake {
                mw: 7.0,
                dist_km: 10.0,
                mmi: 9.0,
                collapse: 0.5,
                main: true,
                level: 3,
            },
        });
        let decide = |e: &mut Engine<MemStore>, kind: MenuKind| {
            for c in ctrl {
                e.sessions.get_mut(&c).unwrap().pending = Some(crate::control::Pending {
                    kind: kind.clone(),
                    say: None,
                    to: None,
                });
            }
        };
        decide(&mut e, MenuKind::Wait);
        e.resolve_moment(id).unwrap();
        let Some(run) = e.scenes.get(&id) else {
            continue;
        };
        for (a, x) in &run.scene.actors {
            let body =
                e.st.people
                    .get(a.person().unwrap())
                    .unwrap()
                    .body
                    .as_ref()
                    .unwrap();
            for w in x
                .sheet
                .wounds
                .iter()
                .filter(|w| w.extra.contains_key("hazard"))
            {
                assert!(
                    body.wounds.iter().any(|o| o.id == w.id),
                    "quake {k}: {a:?}, {w:?}"
                );
            }
        }
        let press = MenuKind::Link {
            action: ActionId::PressWound,
            target: Target::Myself,
        };
        decide(&mut e, press);
        e.resolve_moment(id).unwrap();
        e.commit(false, false).unwrap();
        // Whether the body took each press.
        let taken: Vec<bool> = e
            .god()
            .events_of::<SimEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|ev| {
                let (taken, effect) = match ev {
                    SimEvent::Applied { effect, .. } => (true, effect),
                    SimEvent::Routed { effect, .. } => (false, effect),
                    _ => return None,
                };
                matches!(
                    *effect,
                    Effect::Aid {
                        kind: AidKind::Press,
                        ..
                    }
                )
                .then_some(taken)
            })
            .collect();
        assert!(taken.iter().all(|x| *x), "quake {k}: {taken:?}");
        assert!(
            e.st.gaps
                .seen()
                .all(|(c, _)| c.as_str() != "sim.effects.aid"),
            "quake {k}"
        );
        pressed += usize::from(!taken.is_empty());
    }
    assert!(pressed > 0, "nobody could press a wound of the quake");
}

/// w3 3.14: who is killed in the moment they chose to leave does not walk out: they left the
/// scene once, by dying, and the body is where they were killed.
#[test]
fn who_dies_in_the_moment_of_leaving_stays_there() {
    use we_hazards::local::Site;
    let mut e = bare(61, 4);
    let p = people(&e);
    let (other, chooses) = (p[0], p[1]);
    let site = e.st.people.get(other).unwrap().core.site;
    let place = e.graphs[&site].home_of[&other];
    e.st.sites.get_mut(site).unwrap().hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    let c = e.attach(chooses, ControlMode::External).unwrap();
    let cast = [(other, CastTier::Lead), (chooses, CastTier::Second)];
    let spec = daily(&mut e, place, &cast, 60);
    let id = e.open_scene(spec).unwrap();
    let r = e.run_until_decision(Span::minutes(1)).unwrap();
    assert_eq!(r.stopped, StopReason::NeedDecision);
    deadly_wave(&mut e, id);
    let leave = e
        .observe(c)
        .unwrap()
        .menu
        .iter()
        .find(|x| x.class == MoveClass::Leave && x.target.is_some())
        .expect("an exit")
        .id;
    let issues = e.submit(c, Intent::pick(leave)).unwrap();
    assert!(issues.is_empty(), "the choice is taken: {issues:?}");
    assert!(
        !e.st.people.get(chooses).unwrap().core.alive,
        "killed by the wave"
    );
    let me = ActorId::Person(chooses);
    let left: Vec<(Option<PlaceId>, LeftReason)> = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::ActorLeft {
                actor, to, reason, ..
            } if actor == me => Some((to, reason)),
            _ => None,
        })
        .collect();
    assert_eq!(left, vec![(None, LeftReason::Died)]);
    assert_eq!(e.st.whereabouts.place_of(me), Some(place));
}

/// Who is choked to death in a fight died of that, though the body in the world had no such
/// injury: the fight link gives the cause.
#[test]
fn a_death_in_a_fight_keeps_the_cause_of_the_fight() {
    use we_contracts::fight::{Grab, SheetCondition};
    use we_contracts::keys::{ConditionKey, SideId};
    use we_contracts::scales::GrabWhat;
    use we_fight::{kernel::CHOKE_DEATH_S, ops::cond, MoveKind};
    let mut e = bare(64, 4);
    let p = people(&e);
    let (holder, held) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let place = e.st.whereabouts.place_of(holder).unwrap();
    let c = e.attach(p[0], ControlMode::External).unwrap();
    // One moment is longer than the choke needs to kill.
    let step_s = CHOKE_DEATH_S as i64 + 60;
    let cast = [(p[0], CastTier::Lead), (p[1], CastTier::Lead)];
    let mut spec = daily(&mut e, place, &cast, step_s);
    spec.kind = SceneKind::Fight;
    for (role, side) in spec.cast.iter_mut().zip([1, 2]) {
        role.side = Some(SideId(side));
    }
    let id = e.open_scene(spec).unwrap();
    // The held one lies fainted in the arms of the other, half a metre from him.
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    let mid = s.side_m / 2.0;
    for (a, x) in [(holder, mid), (held, mid + 0.5)] {
        s.actors.get_mut(&a).unwrap().pos = Some(we_core::geo::Xy { x, y: mid });
    }
    let sheet = &mut s.actors.get_mut(&held).unwrap().sheet;
    for k in [cond::GRABBED, cond::PRONE, cond::FAINTED] {
        let on = SheetCondition {
            level: 1,
            until_s: None,
        };
        sheet.conditions.insert(ConditionKey::new(k).unwrap(), on);
    }
    let grab = Grab {
        target: held,
        what: GrabWhat::Body,
        item: None,
    };
    s.fight.as_mut().unwrap().grabbed.insert(holder, grab);
    e.sessions.get_mut(&c).unwrap().pending = Some(crate::control::Pending {
        kind: MenuKind::Fight {
            key: MoveKind::Keep.move_key().as_str().to_string(),
            target: Some(held),
        },
        say: None,
        to: None,
    });
    e.settle().unwrap();
    e.commit(false, false).unwrap();
    assert_eq!(deaths(&e), vec![(p[1], "asphyxia".to_string())]);
    assert_eq!(unexplained(&e), Vec::<String>::new());
}

/// A death that neither a link nor the body explains is logged as unknown, with a gap.
#[test]
fn a_scene_death_without_a_cause_is_a_gap() {
    let (mut e, spec) = noting(None);
    let id = e.open_scene(spec).unwrap();
    let who = people(&e)[0];
    let s = &mut e.scenes.get_mut(&id).unwrap().scene;
    s.actors.get_mut(&ActorId::Person(who)).unwrap().alive = false;
    e.settle().unwrap();
    e.commit(false, false).unwrap();
    assert_eq!(deaths(&e), vec![(who, DEATH_CAUSE_UNKNOWN.to_string())]);
    assert_eq!(unexplained(&e), vec![format!("{who:?}")]);
}

#[test]
fn a_gap_of_the_scene_end_is_logged() {
    let (mut e, spec) = noting(Some(Point::SceneEnd));
    let id = e.open_scene(spec).unwrap();
    e.advance(Span::minutes(10)).unwrap();
    assert!(!e.open_scenes().contains(&id));
    let want = vec![
        gap_row("test.resolve", "Perception: door"),
        gap_row("scene_end", "Perception: no end"),
    ];
    assert_eq!(link_gaps(&e), want);
}

#[test]
fn a_gap_of_a_scene_that_did_not_start_is_logged() {
    let (mut e, spec) = noting(Some(Point::SceneStart));
    assert!(matches!(e.open_scene(spec), Err(SceneError::Link(_))));
    e.advance(Span::minutes(1)).unwrap();
    assert!(e.open_scenes().is_empty());
    assert_eq!(
        link_gaps(&e),
        vec![gap_row("test.start", "Perception: door")]
    );
}
