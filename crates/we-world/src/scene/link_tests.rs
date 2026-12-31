//! Tests of link actions in a scene (addresses, speech, touch, fire), of what people and scene get at the start, and of gaps of a failed start.

use super::*;
use crate::config::EngineConfig;
use crate::control::Pending;
use crate::{BodyFilter, ControlMode};
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::{ControllerId, SideId};
use we_core::event::GapReported;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_links::{LinkId, LinkWorld, SceneEventKind};

fn world(seed: u64, persons: u32) -> (Engine<MemStore>, Vec<PersonId>) {
    let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = persons;
    let e = Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new()).unwrap();
    let p = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect();
    (e, p)
}

fn spec(e: &Engine<MemStore>, kind: SceneKind, cast: &[(PersonId, Option<u64>)]) -> SceneSpec {
    SceneSpec {
        key: SceneKey::new("t.scene").unwrap(),
        kind,
        place: e
            .st
            .whereabouts
            .bound_for(ActorId::Person(cast[0].0))
            .unwrap(),
        start: e.st.now,
        step: SceneSpec::default_step(kind),
        cast: cast
            .iter()
            .map(|(p, side)| CastRole {
                actor: ActorId::Person(*p),
                tier: CastTier::Lead,
                side: side.map(SideId),
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    }
}

fn decide(e: &mut Engine<MemStore>, c: ControllerId, kind: MenuKind, say: Option<Say>) {
    e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
        kind,
        say,
        to: None,
    });
}

fn link(action: ActionId, target: Target) -> MenuKind {
    MenuKind::Link { action, target }
}

fn words(text: &str, volume: Volume) -> Option<Say> {
    Some((SpeechText(text.into()), volume, SpeechAct::Statement))
}

/// The only open scene.
fn stage_of(e: &mut Engine<MemStore>) -> &mut Scene {
    &mut e.scenes.values_mut().next().unwrap().scene
}

/// Two comrades (the first two) against one man, all controlled. The first does `kind` and says
/// `say`, the others wait; one moment is resolved.
fn fight_moment(
    kind: MenuKind,
    say: Option<Say>,
    change: impl FnOnce(&mut Engine<MemStore>, [PersonId; 3]),
) -> (Engine<MemStore>, SceneId, [ActorId; 3], [ControllerId; 3]) {
    let (mut e, p) = world(66, 5);
    let p = [p[0], p[1], p[2]];
    let c = p.map(|who| e.attach(who, ControlMode::External).unwrap());
    let cast = [(p[0], Some(1)), (p[1], Some(1)), (p[2], Some(2))];
    let sp = spec(&e, SceneKind::Fight, &cast);
    let id = e.open_scene(sp).unwrap();
    // The listeners are awake and share the language of the speaker.
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    let langs = sc.actors[&ActorId::Person(p[0])].langs.clone();
    for a in sc.actors.values_mut() {
        a.langs = langs.clone();
        a.asleep = false;
    }
    // The sides form up before the inputs of the first moment, which moves the comrades to
    // their slots. So the places are given after that, while the moment waits for decisions.
    e.run_scenes().unwrap();
    let run = e.scenes.get_mut(&id).unwrap();
    assert!(
        run.ready && run.scene.moment == 0,
        "moment 0 waits for its decisions"
    );
    let sc = &mut run.scene;
    assert!(sc.space.form.built, "the sides have formed up");
    // The comrades stand together and the enemy in the corner: no clash drowns the words.
    let mid = sc.side_m / 2.0;
    for (who, x, y) in [(p[0], mid, mid), (p[1], mid + 1.0, mid), (p[2], 0.0, 0.0)] {
        sc.set_pos(ActorId::Person(who), we_core::geo::Xy { x, y });
    }
    change(&mut e, p);
    decide(&mut e, c[0], kind, say);
    decide(&mut e, c[1], MenuKind::Wait, None);
    // The enemy means to lay hands on them and is too far off. If nobody went for anybody the fight would be over.
    let press = MenuKind::Fight {
        key: "press".into(),
        target: Some(ActorId::Person(p[0])),
    };
    decide(&mut e, c[2], press, None);
    e.run_scenes().unwrap();
    assert_eq!(e.scenes[&id].scene.moment, 1);
    (e, id, p.map(ActorId::Person), c)
}

/// [`fight_moment`] in which the first man heartens his side with the line of the action.
fn hearten(
    change: impl FnOnce(&mut Engine<MemStore>, [PersonId; 3]),
) -> (Engine<MemStore>, SceneId, [ActorId; 3], [ControllerId; 3]) {
    fight_moment(link(ActionId::Hearten, Target::All), None, change)
}

/// Puts `who` in a corner: at least 2.1 m from the middle, where a whisper (words up to about
/// 1.3 m) does not reach him and a loud voice does.
fn stand_off(e: &mut Engine<MemStore>, who: PersonId) {
    let sc = stage_of(e);
    let far = we_core::geo::Xy {
        x: sc.side_m,
        y: sc.side_m,
    };
    sc.set_pos(ActorId::Person(who), far);
}

/// Was anybody asked by an address: every listener who was has agreed (fear) or refused.
fn asked(s: &Scene) -> bool {
    !(s.society.fear.is_empty() && s.society.refusals.is_empty())
}

/// What the controller heard from `from` in the last moment.
fn heard_from(e: &Engine<MemStore>, c: ControllerId, from: ActorId) -> Option<&HeardItem> {
    let heard = &e.sessions[&c].inbox.heard;
    heard.iter().find(|h| h.from == Some(from)).map(|h| &h.item)
}

fn world_events(e: &mut Engine<MemStore>) -> Vec<WorldEvent> {
    e.save_point().unwrap();
    e.god().events_of().unwrap()
}

#[test]
fn a_group_address_is_heard_and_seen_in_the_world() {
    let (e, id, [speaker, ..], [_, listener, _]) = hearten(|_, _| {});
    let run = &e.scenes[&id];
    assert!(
        run.codes.iter().any(|c| c == "addressed"),
        "{:?}",
        run.codes
    );
    let seen: Vec<&SceneEvent> = run
        .scene
        .events
        .iter()
        .filter(|ev| matches!(ev.kind, SceneEventKind::Addressed { .. }))
        .collect();
    assert_eq!(seen.len(), 1, "logged once");
    assert_eq!(
        (seen[0].actor, &seen[0].target),
        (Some(speaker), &Target::All)
    );
    // The comrade hears the words, and the links know who spoke and how loud.
    let heard = &e.sessions[&listener].inbox.heard;
    let item = heard
        .iter()
        .find(|h| h.from == Some(speaker))
        .expect("the comrade hears him");
    assert_eq!(item.item.level, HearLevel::Words);
    assert_eq!(item.item.act, Some(SpeechAct::Statement));
    assert_eq!(item.item.volume, Some(Volume::Loud));
    assert_eq!(
        run.scene.perception.spoke.get(&speaker),
        Some(&Volume::Loud)
    );
}

/// The speech budget of the body holds for an address too: without breath no word is said, so
/// nobody is moved by it.
#[test]
fn who_has_no_breath_addresses_nobody() {
    let (e, id, [speaker, ..], [_, listener, _]) = hearten(|e, [who, ..]| {
        let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        b.airway = we_body::types::AirwayState::Held;
    });
    let run = &e.scenes[&id];
    assert!(
        !run.codes.iter().any(|c| c == "addressed"),
        "{:?}",
        run.codes
    );
    assert!(run.scene.society.fear.is_empty() && run.scene.society.refusals.is_empty());
    let heard = &e.sessions[&listener].inbox.heard;
    assert!(heard.iter().all(|h| h.from != Some(speaker)));
    assert!(run.scene.perception.spoke.is_empty());
}

/// w3 3.11: the volume is `<= budget.max_volume`, for the line of an address, for own words in
/// it and for plain speech. With a bad neck wound that is a whisper, so a comrade out of its
/// range is not asked.
#[test]
fn nobody_speaks_louder_than_his_body_lets_him() {
    let hearten = || link(ActionId::Hearten, Target::All);
    for (kind, say) in [
        (hearten(), None),
        (hearten(), words("Go!", Volume::Loud)),
        (MenuKind::Wait, words("Go!", Volume::Loud)),
    ] {
        let case = format!("{kind:?} {say:?}");
        let (e, id, [speaker, ..], [_, listener, _]) =
            fight_moment(kind, say, |e, [who, comrade, _]| {
                stand_off(e, comrade);
                let now = e.st.now;
                let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
                let mut w = we_body::types::Wound::new(
                    we_core::id::WoundId(9001),
                    we_core::scale::BodyPart::Neck,
                    we_contracts::scales::WoundKind::Cut,
                    3,
                    0.0,
                    now,
                );
                // A fifth healed: the neck wound is still severe enough (ceil(3 * 0.8) = 3) to cap at a
                // whisper, and its healing blend eases the voice factor so he has the syllables for the line.
                w.healed = 0.2;
                b.wounds.push(w);
            });
        let run = &e.scenes[&id];
        let spoke = &run.scene.perception.spoke;
        assert_eq!(spoke.get(&speaker), Some(&Volume::Whisper), "{case}");
        let intents = &run.log[0].intents;
        let mine = intents.iter().find(|i| i.actor == speaker).unwrap();
        assert_eq!(mine.volume, Some(Volume::Whisper), "{case}");
        assert!(!asked(&run.scene), "{case}");
        let heard = heard_from(&e, listener, speaker);
        assert!(heard.is_none_or(|h| h.text.is_none()), "{case}");
    }
}

/// An address is made with the person's own words, and only who hears them is asked.
#[test]
fn own_words_carry_an_address_as_far_as_they_are_heard() {
    for (volume, reaches) in [(Volume::Whisper, false), (Volume::Loud, true)] {
        let (e, id, [speaker, ..], [_, listener, _]) = fight_moment(
            link(ActionId::Hearten, Target::All),
            words("Stand with me", volume),
            |e, [_, comrade, _]| stand_off(e, comrade),
        );
        let run = &e.scenes[&id];
        assert_eq!(run.scene.perception.spoke.get(&speaker), Some(&volume));
        assert_eq!(asked(&run.scene), reaches, "{volume:?}");
        let text = heard_from(&e, listener, speaker).and_then(|h| h.text.clone());
        let own = SpeechText("Stand with me".into());
        assert_eq!(text, reaches.then_some(own), "{volume:?}");
    }
}

#[test]
fn a_threat_is_addressed_to_the_man_it_is_meant_for() {
    // The same world as in `fight_moment`: its third person is the enemy.
    let enemy = ActorId::Person(world(66, 5).1[2]);
    let kind = link(ActionId::Intimidate, Target::Actor(enemy));
    let (e, _, [speaker, _, third], [_, comrade, foe]) = fight_moment(kind, None, |_, _| {});
    assert_eq!(third, enemy);
    let to_foe = heard_from(&e, foe, speaker).expect("the enemy hears him");
    assert_eq!(to_foe.act, Some(SpeechAct::Threat));
    assert!(to_foe.to_me);
    let aside = heard_from(&e, comrade, speaker).expect("the comrade hears him");
    assert!(!aside.to_me);
}

/// The links judge the speaker by his check sheet (p6 speech barrier), the budget by the world
/// body. Who fails the first says nothing even with breath and words of his own (w2 3.9).
#[test]
fn who_cannot_speak_keeps_his_own_words_to_himself() {
    let (mut e, id, [speaker, ..], [_, listener, _]) = fight_moment(
        link(ActionId::Hearten, Target::All),
        words("Stand with me", Volume::Loud),
        |e, [who, ..]| {
            let sc = stage_of(e);
            let sheet = &mut sc.actor_mut(ActorId::Person(who)).unwrap().sheet;
            sheet.age_years = 1.0;
            sheet.mass_kg = 10.0;
            sheet.height_m = 0.75;
        },
    );
    let run = &e.scenes[&id];
    assert!(
        !run.codes.iter().any(|c| c == "addressed"),
        "{:?}",
        run.codes
    );
    assert!(!asked(&run.scene));
    assert!(run.scene.perception.spoke.is_empty());
    assert_eq!(heard_from(&e, listener, speaker), None);
    let evs = world_events(&mut e);
    assert!(!evs
        .iter()
        .any(|w| matches!(w, WorldEvent::Utterance { .. })));
    assert!(evs.iter().any(|w| matches!(
        w,
        WorldEvent::MoveFailed { actor, cause, .. } if *actor == speaker && cause == "no_words"
    )));
}

/// The public event of a link action reaches the world with the target the link resolved.
#[test]
fn a_touch_is_felt_by_the_person_next_to_him() {
    let (mut e, p) = world(61, 4);
    let ca = e.attach(p[0], ControlMode::External).unwrap();
    let cb = e.attach(p[1], ControlMode::External).unwrap();
    let sp = spec(
        &e,
        SceneKind::Daily,
        &[(p[0], None), (p[1], None), (p[2], None)],
    );
    let id = e.open_scene(sp).unwrap();
    let sc = stage_of(&mut e);
    let mid = sc.side_m / 2.0;
    for (who, x, y) in [(p[0], mid, mid), (p[1], mid + 0.5, mid), (p[2], 0.0, 0.0)] {
        sc.set_pos(ActorId::Person(who), we_core::geo::Xy { x, y });
    }
    decide(&mut e, ca, link(ActionId::Touch, Target::None), None);
    decide(&mut e, cb, MenuKind::Wait, None);
    e.run_scenes().unwrap();
    let (by, on) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let run = &e.scenes[&id];
    let touches: Vec<_> = run
        .scene
        .events
        .iter()
        .filter(|ev| ev.kind == SceneEventKind::Touch)
        .map(|ev| (ev.actor, ev.target.clone()))
        .collect();
    assert_eq!(touches, [(Some(by), Target::Actor(on))]);
    assert!(run.codes.iter().any(|c| c == "touch"), "{:?}", run.codes);
    let felt = |c: ControllerId| {
        let felt = &e.sessions[&c].inbox.felt;
        felt.iter().filter(|f| f.kind == FeltKind::Touch).count()
    };
    // Skin on skin is felt by both.
    assert_eq!((felt(ca), felt(cb)), (1, 1));
    let rows: Vec<ActorId> = world_events(&mut e)
        .into_iter()
        .filter_map(|w| match w {
            WorldEvent::Felt { target, code, .. } if code == "touch" => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(rows, [on]);
}

/// The action reports the ignition with who did it; the fire link does not report it again when
/// it steps the room in the same moment.
#[test]
fn a_house_set_on_fire_is_reported_once() {
    use we_links::fire::{acts, FireBody, FireLabel, PlaceFire};
    use we_links::FireId;
    let (mut e, p) = world(61, 4);
    let c = e.attach(p[0], ControlMode::External).unwrap();
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
    let id = e.open_scene(sp).unwrap();
    let who = ActorId::Person(p[0]);
    let sc = stage_of(&mut e);
    // A room with a lit candle at hand.
    sc.place_kind = Some(we_contracts::scales::PlaceKind::Room);
    sc.fire.fire_ok = true;
    sc.indoors = true;
    acts::build_room_fire(sc);
    // He stands at the wall.
    let mid = sc.side_m / 2.0;
    sc.set_pos(who, we_core::geo::Xy::new(0.5, mid));
    let kind = we_environ::fire::sources::SourceKind::Candle;
    let mut at = sc.pos(who).unwrap();
    at.x += 0.6;
    let candle = PlaceFire {
        body: FireBody::Source(acts::new_source(kind, 0.05, 0.0, true)),
        at,
        label: FireLabel::Candle,
        radius_m: 0.0,
    };
    sc.fire.fires.insert(FireId::World(9001), candle);
    decide(&mut e, c, link(ActionId::FireSet, Target::House), None);
    e.run_scenes().unwrap();
    let lit: Vec<_> = e.scenes[&id]
        .scene
        .events
        .iter()
        .filter(|ev| ev.kind == SceneEventKind::FireLit { fire: FireId::Room })
        .map(|ev| (ev.actor, ev.target.clone()))
        .collect();
    assert_eq!(lit, [(Some(who), Target::House)]);
}

#[test]
fn a_person_let_in_brings_pain_and_needs_like_the_cast() {
    let (mut e, p) = world(61, 4);
    for who in [p[0], p[1]] {
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .pain = 50.0;
    }
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
    let id = e.open_scene(sp).unwrap();
    e.admit(id, p[1]).unwrap();
    for who in [p[0], p[1]] {
        let a = &e.scenes[&id].scene.actors[&ActorId::Person(who)];
        assert_eq!(a.pain, 0.5, "{who:?}");
        assert!(a.needs.is_some(), "{who:?}");
    }
}

/// The hand slots of a scene actor are those of the species: a body that cannot grip holds
/// nothing, also when an item record says that a thing is in its hand.
#[test]
fn a_cast_member_has_the_hands_of_the_species() {
    use we_contracts::items::ItemAt;
    use we_contracts::keys::{SpecKey, SpeciesId};
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
    let model = crate::dispatch::tests::native_model(&[(78, 0.4), (79, 0.12)]);
    for (species, slots, holds) in [(78, 2, true), (79, 0, false)] {
        let (mut e, p) = world(61, 4);
        e.or.model = Some(std::sync::Arc::clone(&model));
        e.st.people.get_mut(p[0]).unwrap().core.species = Some(SpeciesId(species));
        let me = ActorId::Person(p[0]);
        let knife = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Weapon,
            SpecKey::new("knife").unwrap(),
            0.2,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: me,
            },
            Some(me),
        );
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        let id = e.open_scene(sp).unwrap();
        let sc = &e.scenes[&id].scene;
        assert!(sc.items.contains_key(&knife), "species {species}");
        assert_eq!(sc.actors[&me].hands.len(), slots, "species {species}");
        assert_eq!(sc.actors[&me].holds(knife), holds, "species {species}");
    }
}

#[test]
fn a_species_missing_from_the_biosphere_is_a_gap_of_the_world_once() {
    use we_contracts::keys::SpeciesId;
    let (mut e, p) = world(61, 4);
    e.or.model = Some(crate::dispatch::tests::native_model(&[(78, 0.4)]));
    for who in [p[0], p[1], p[2]] {
        e.st.people.get_mut(who).unwrap().core.species = Some(SpeciesId(99));
    }
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let id = e.open_scene(sp).unwrap();
    e.admit(id, p[2]).unwrap();
    let hands = |who: PersonId| {
        e.scenes[&id].scene.actors[&ActorId::Person(who)]
            .hands
            .len()
    };
    assert_eq!([p[0], p[1], p[2]].map(hands), [2, 2, 2]);
    e.save_point().unwrap();
    let gaps: Vec<GapReported> = e.god().events_of().unwrap();
    let told = gaps.iter().filter(|g| g.code == "world.dispatch.species");
    assert_eq!(told.count(), 1, "{gaps:?}");
}

/// The check rules of the world reach its scenes.
#[test]
fn a_scene_has_the_check_rules_of_its_world() {
    use we_checks::Rules;
    for (python_parity, want) in [(true, Rules::python_parity()), (false, Rules::default())] {
        let mut g: GenesisSpec = serde_json::from_str("{}").unwrap();
        g.persons = 4;
        let cfg = EngineConfig {
            python_parity,
            ..EngineConfig::bare()
        };
        let mut e = Engine::genesis(WorldSeed(61), &g, cfg, MemStore::new()).unwrap();
        let who = e.candidates(&BodyFilter::default())[0].person;
        let sp = spec(&e, SceneKind::Daily, &[(who, None)]);
        let id = e.open_scene(sp).unwrap();
        assert_eq!(
            e.scenes[&id].scene.config.rules, want,
            "parity {python_parity}"
        );
    }
}

/// A scene stands in the gravity and the air of its world.
#[test]
fn a_scene_has_the_physics_of_its_place() {
    let mut g: GenesisSpec = serde_json::from_str("{}").unwrap();
    g.persons = 4;
    let mut cfg = EngineConfig::bare();
    cfg.bare_place.physics.gravity_ms2 = 3.71;
    cfg.bare_place.physics = cfg.bare_place.physics.at_pressure(0.6);
    let place = cfg.bare_place;
    let mut e = Engine::genesis(WorldSeed(61), &g, cfg, MemStore::new()).unwrap();
    let who = e.candidates(&BodyFilter::default())[0].person;
    let sp = spec(&e, SceneKind::Daily, &[(who, None)]);
    let id = e.open_scene(sp).unwrap();
    let s = &e.scenes[&id].scene;
    assert_eq!(s.physics(), Some(place.physics));
}

/// Takes every tie of blood, house and acquaintance from the people of `e`.
fn unrelated(e: &mut Engine<MemStore>) {
    e.st.ties.0.clear();
    e.st.acquainted = Default::default();
    let ids: Vec<PersonId> = e.st.people.iter().map(|(p, _)| p).collect();
    for q in ids {
        let core = &mut e.st.people.get_mut(q).unwrap().core;
        (core.relation, core.head, core.mother, core.father) = (None, None, None, None);
        core.succeeded = None;
    }
}

/// An open daily scene of the first two of `p`, `apart_m` metres from each other, awake and with one language.
fn two_apart(e: &mut Engine<MemStore>, p: &[PersonId], apart_m: f64) -> SceneId {
    let mut sp = spec(e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    sp.step = Span::seconds(60);
    let id = e.open_scene(sp).unwrap();
    let sc = stage_of(e);
    let mid = sc.side_m / 2.0;
    let (a, b) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
    let langs = sc.actors[&a].langs.clone();
    for (who, x) in [(a, mid - apart_m / 2.0), (b, mid + apart_m / 2.0)] {
        sc.set_pos(who, we_core::geo::Xy { x, y: mid });
        let x = sc.actors.get_mut(&who).unwrap();
        (x.langs, x.asleep) = (langs.clone(), false);
    }
    id
}

/// A greeting beside a sleeper: he has it when the perceive point after it wakes him by a sound, and then he
/// knows the speaker; else he never hears of it.
#[test]
fn a_greeting_reaches_a_sleeper_only_when_it_wakes_him() {
    for seed in 0..40 {
        let (mut e, p) = world(seed, 4);
        unrelated(&mut e);
        let [ca, cb] = [p[0], p[1]].map(|q| e.attach(q, ControlMode::External).unwrap());
        let id = two_apart(&mut e, &p, 2.0);
        let ctx = e.st.step_ctx(p[1], e.st.now);
        let body = e.st.people.get_mut(p[1]).unwrap().body.as_mut().unwrap();
        body.fall_asleep(None, None, &ctx, &mut Vec::new());
        let (a, b) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
        stage_of(&mut e).actors.get_mut(&b).unwrap().asleep = true;
        let hello = (
            SpeechText("Good day".into()),
            Volume::Normal,
            SpeechAct::Greeting,
        );
        decide(&mut e, ca, MenuKind::Wait, Some(hello));
        e.run_scenes().unwrap();
        assert_eq!(e.scenes[&id].scene.moment, 1, "seed {seed}");
        let greeted = |e: &Engine<MemStore>| {
            let heard = &e.sessions[&cb].inbox.heard;
            heard.iter().filter(|h| h.from == Some(a)).count()
        };
        assert_eq!(greeted(&e), 0, "seed {seed}: asleep when it was said");
        assert_eq!(e.scenes[&id].unheard[&b].len(), 1, "seed {seed}");
        if seed == 0 {
            // The line waits for his ear in a saved world too.
            let print = e.fingerprint().unwrap();
            e.close().unwrap();
            e = Engine::open(e.into_store(), None).unwrap();
            assert_eq!(e.fingerprint().unwrap(), print);
            assert_eq!(e.scenes[&id].unheard[&b].len(), 1);
        }
        e.run_until_decision(Span::minutes(2)).unwrap();
        let woken = world_events(&mut e).into_iter().any(|w| {
            matches!(w, WorldEvent::BodyEvent { actor, kind, cause, .. }
                if actor == b && kind == "woke" && cause.as_deref() == Some("sound"))
        });
        assert_eq!(greeted(&e), usize::from(woken), "seed {seed}");
        assert_eq!(
            e.st.acquainted.last_met(p[1], p[0]).is_some(),
            woken,
            "seed {seed}"
        );
        assert!(
            e.scenes[&id].unheard.is_empty(),
            "seed {seed}: lost or heard"
        );
    }
}

/// What a stranger calls out is remembered as heard from him, and nothing that he only knows comes with it:
/// a controlled person tells what his controller says and no more.
#[test]
fn a_call_gives_nothing_away() {
    use we_perception::knowledge::{PersonRef, Value};
    for act in [SpeechAct::Call, SpeechAct::Statement] {
        for seed in 0..40 {
            let case = format!("{act:?}, seed {seed}");
            let (mut e, p) = world(seed, 4);
            unrelated(&mut e);
            let c = e.attach(p[0], ControlMode::External).unwrap();
            let id = two_apart(&mut e, &p, 1.0);
            let (a, b) = (ActorId::Person(p[0]), ActorId::Person(p[1]));
            e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
                kind: MenuKind::Wait,
                say: Some((SpeechText("Stop!".into()), Volume::Normal, act)),
                to: Some(b),
            });
            e.run_scenes().unwrap();
            e.close_scene(id, "test", None).unwrap();
            let keys = |who: ActorId, start: &str| -> Vec<we_contracts::keys::FactId> {
                let rows = e.st.knowledge.memory(who).map(|m| m.records.keys());
                let rows = rows.into_iter().flatten();
                rows.filter(|k| k.as_str().starts_with(start))
                    .cloned()
                    .collect()
            };
            let him = PersonRef::actor(a).slug();
            let heard = keys(b, &format!("heard.{him}."));
            assert_eq!(heard.len(), 1, "{case}: {heard:?}");
            let row = &e.st.knowledge.memory(b).unwrap().records[&heard[0]][0];
            assert_eq!(row.value, Value::text("Stop!"), "{case}");
            assert!((row.conf - 0.35).abs() < 1e-9, "{case}: {}", row.conf);
            assert!((row.imp - 0.64).abs() < 1e-9, "{case}: {}", row.imp);
            for what in ["home", "work"] {
                let told = keys(b, &format!("about.{him}.{what}"));
                assert!(told.is_empty(), "{case}: {told:?}");
            }
            assert!(keys(a, "told.").is_empty(), "{case}");
        }
    }
}

/// The numbers of the rumours have one source: a scene and a daily talk read the same.
#[test]
fn the_scenes_and_the_daily_talks_pass_rumours_by_one_config() {
    use we_perception::knowledge::{Learn, Value};
    let mut g: GenesisSpec = serde_json::from_str("{}").unwrap();
    g.persons = 5;
    let mut cfg = EngineConfig::bare();
    cfg.sim.rumor.per_meeting = 0;
    let mut e = Engine::genesis(WorldSeed(61), &g, cfg, MemStore::new()).unwrap();
    let p: Vec<PersonId> = e
        .candidates(&BodyFilter::default())
        .into_iter()
        .map(|c| c.person)
        .collect();
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let id = e.open_scene(sp).unwrap();
    assert_eq!(e.scenes[&id].scene.config.rumor.per_meeting, 0);
    e.close_scene(id, "test", None).unwrap();
    let key = we_contracts::keys::FactId::new("town.bridge").unwrap();
    let l = Learn::new(key, Value::text("broken"), e.st.now).with_imp(1.0);
    e.st.knowledge.learn(ActorId::Person(p[0]), l).unwrap();
    e.advance(Span::std_days(5)).unwrap();
    for q in &p[1..] {
        let mind = e.st.knowledge.memory(ActorId::Person(*q));
        let passed = mind.is_some_and(|m| {
            m.records
                .keys()
                .any(|k| k.as_str().ends_with("town.bridge"))
        });
        assert!(!passed, "{q:?} heard of it");
    }
}

/// Words of scent go to who has the nose for them and the language of it, and need no breath: a head under
/// water does not silence him, while a human there says nothing.
#[test]
fn a_scent_word_reaches_the_controller_of_its_own_kind() {
    use crate::dispatch::tests::{native_planet, people_of};
    use we_contracts::keys::SpeciesId;
    use we_contracts::scales::Channel;
    for (scent, under) in [(true, false), (true, true), (false, true)] {
        let (mut e, p) = world(61, 4);
        e.or.model = Some(native_planet(vec![people_of(82, "many_legged")]));
        if scent {
            for q in [p[0], p[1]] {
                e.st.people.get_mut(q).unwrap().core.species = Some(SpeciesId(82));
            }
        }
        let c = [p[0], p[1], p[2]].map(|q| e.attach(q, ControlMode::External).unwrap());
        let cast = [(p[0], None), (p[1], None), (p[2], None)];
        let sp = spec(&e, SceneKind::Daily, &cast);
        let id = e.open_scene(sp).unwrap();
        let sc = stage_of(&mut e);
        let mid = sc.side_m / 2.0;
        let langs = sc.actors[&ActorId::Person(p[0])].langs.clone();
        for (who, x, y) in [
            (p[0], mid, mid),
            (p[1], mid + 1.0, mid),
            (p[2], mid, mid + 1.5),
        ] {
            let who = ActorId::Person(who);
            sc.set_pos(who, we_core::geo::Xy { x, y });
            let x = sc.actors.get_mut(&who).unwrap();
            (x.langs, x.asleep) = (langs.clone(), false);
        }
        if under {
            let body = e.st.people.get_mut(p[0]).unwrap().body.as_mut().unwrap();
            body.water.in_water = true;
            body.water.head = we_body::types::HeadPos::Under;
        }
        let me = ActorId::Person(p[0]);
        decide(
            &mut e,
            c[0],
            MenuKind::Wait,
            words("Stand with me", Volume::Normal),
        );
        decide(&mut e, c[1], MenuKind::Wait, None);
        decide(&mut e, c[2], MenuKind::Wait, None);
        e.run_scenes().unwrap();
        assert_eq!(e.scenes[&id].scene.moment, 1);
        let evs = world_events(&mut e);
        let said = evs
            .iter()
            .any(|w| matches!(w, WorldEvent::Utterance { speaker, .. } if *speaker == me));
        let breathless = evs.iter().any(|w| {
            matches!(w, WorldEvent::MoveFailed { actor, cause, .. }
                if *actor == me && cause == "speech.no_breath")
        });
        assert_eq!(
            (said, breathless),
            (scent, !scent),
            "scent {scent}, under {under}"
        );
        if !scent {
            continue;
        }
        let own = heard_from(&e, c[1], me).expect("his own kind smells the words");
        assert_eq!(
            (own.level, own.channel),
            (HearLevel::Words, Some(Channel::Smell))
        );
        assert!(own.text.is_some());
        let human = heard_from(&e, c[2], me);
        assert!(human.is_none_or(|h| h.level <= HearLevel::Voice && h.text.is_none()));
    }
}

/// A scene of humans has no word of species in it.
#[test]
fn the_people_of_a_bare_world_have_no_species_in_a_scene() {
    let (mut e, p) = world(61, 4);
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None), (p[1], None)]);
    let id = e.open_scene(sp).unwrap();
    for x in e.scenes[&id].scene.actors.values() {
        assert!(x.species.is_none());
        let json = serde_json::to_value(x).unwrap();
        assert!(json.get("species").is_none(), "{json}");
    }
}

/// A fire in the room is heard and smelt by who is asked there. Without the level of its crackle it is silent,
/// and that is a gap.
#[test]
fn a_fire_in_the_room_reaches_the_observation() {
    use we_links::fire::{acts, FireBody, FireLabel, PlaceFire};
    use we_links::FireId;
    for level in [Some(50.0), None] {
        let (mut e, p) = world(61, 4);
        let c = e.attach(p[0], ControlMode::External).unwrap();
        let home = e.st.people.get(p[0]).unwrap().ext.home.expect("a home");
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p[0]), home));
        let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
        let id = e.open_scene(sp).unwrap();
        let sc = stage_of(&mut e);
        sc.config.crackle_db_1m = level;
        let who = ActorId::Person(p[0]);
        sc.actors.get_mut(&who).unwrap().asleep = false;
        let mut at = sc.pos(who).unwrap();
        at.x += if at.x > sc.side_m / 2.0 { -1.5 } else { 1.5 };
        let kind = we_environ::fire::sources::SourceKind::Campfire;
        let fire = PlaceFire {
            body: FireBody::Source(acts::new_source(kind, 5.0, 10.0, true)),
            at,
            label: FireLabel::Hearth,
            radius_m: 0.3,
        };
        sc.fire.fires.insert(FireId::World(9001), fire);
        let r = e.run_until_decision(Span::minutes(1)).unwrap();
        assert_eq!(r.waiting, vec![c]);
        let obs = e.observe(c).unwrap();
        let heard = obs.heard.iter().any(|h| h.sound == Some(SoundKind::Fire));
        let smelt = obs.felt.iter().any(|f| f.kind == FeltKind::Smoke);
        assert_eq!((heard, smelt), (level.is_some(), true));
        let gaps = &e.scenes[&id].scene.diag;
        let told = gaps
            .iter()
            .any(|g| format!("{g:?}").contains("crackle_db_1m"));
        assert_eq!(told, level.is_none(), "{gaps:?}");
    }
}

/// A link that starts with a missing input and cannot be rolled back.
struct Stuck;
impl we_links::Link for Stuck {
    fn id(&self) -> LinkId {
        LinkId::Perception
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
        s.gap(self.id(), "test.start", "x");
        Ok(())
    }
    fn scene_end(
        &self,
        _s: &mut Scene,
        _w: &mut LinkWorld<'_>,
        _l: Option<&SceneLog>,
    ) -> Result<(), String> {
        Err("stuck".into())
    }
}

/// A link that refuses every scene; it starts after `Stuck`.
struct Refuses;
impl we_links::Link for Refuses {
    fn id(&self) -> LinkId {
        LinkId::Touch
    }
    fn scene_start(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>) -> Result<(), String> {
        Err("no start".into())
    }
}

#[test]
fn a_scene_that_does_not_open_leaves_its_gaps_to_the_world() {
    let (mut e, p) = world(61, 4);
    let reg = we_links::LinkRegistry::build(vec![Box::new(Stuck), Box::new(Refuses)]).unwrap();
    e.set_links(Box::leak(Box::new(reg)));
    let sp = spec(&e, SceneKind::Daily, &[(p[0], None)]);
    match e.open_scene(sp) {
        Err(SceneError::Link(why)) => assert!(why.contains("no start"), "{why}"),
        other => panic!("the scene must not open: {other:?}"),
    }
    assert!(e.scenes.is_empty());
    e.save_point().unwrap();
    let gaps: Vec<GapReported> = e.god().events_of().unwrap();
    let of = |code: &str| -> Vec<&str> {
        gaps.iter()
            .filter(|g| g.code == code)
            .filter_map(|g| g.subject.as_deref())
            .collect()
    };
    assert_eq!(of("test.start"), ["Perception: x"]);
    assert_eq!(of("scene_end"), ["Perception: stuck"]);
}
