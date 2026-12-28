//! Tests of addresses, refusals, captives, cohesion, needs, waking, wound fear, remedies, creatures, water hearing and a fight's check rules.

use super::*;

#[test]
pub(super) fn heartening_in_a_scene_uses_the_listeners_trust_in_the_speaker() {
    let calmed = |trust: i8| {
        let mut n = 0;
        for k in 0..40 {
            let (mut s, boss, man, _) = squad("hearten_trust");
            assert!(crate::fight::open_fight(&mut s));
            s.actors
                .get_mut(&boss)
                .unwrap()
                .sheet
                .skills
                .insert(we_core::scale::SkillId::PERSUASION, 20);
            // the man's trust in the boss counts, not the boss's in the man
            s.actors
                .get_mut(&man)
                .unwrap()
                .ties
                .insert(boss, (0, trust));
            s.actors
                .get_mut(&boss)
                .unwrap()
                .ties
                .insert(man, (0, -trust));
            s.seconds = f64::from(k) * 7.0;
            reg()
                .apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All))
                .unwrap();
            if social::fear_shift(&s, man) < 0.0 {
                n += 1;
            }
        }
        n
    };
    // p6 3.16 + 3.10, status weight 1: 25 + 0.6 * 20 + 30 - 0.6 * 20 = 55, and 30 more or less by trust
    let (loyal, hostile) = (calmed(100), calmed(-100));
    assert!(
        loyal > hostile + 10,
        "trust 100: {loyal}, trust -100: {hostile} of 40"
    );
}

#[test]
pub(super) fn heartening_in_a_scene_uses_the_speakers_persuasion_skill() {
    let calmed = |skill: u8| {
        let mut n = 0;
        for k in 0..40 {
            let (mut s, boss, man, _) = squad("hearten_skill");
            assert!(crate::fight::open_fight(&mut s));
            s.actors
                .get_mut(&boss)
                .unwrap()
                .sheet
                .skills
                .insert(we_core::scale::SkillId::PERSUASION, skill);
            s.seconds = f64::from(k) * 7.0;
            assert!(reg()
                .apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All))
                .is_ok());
            if social::fear_shift(&s, man) < 0.0 {
                n += 1;
            }
        }
        n
    };
    let (good, poor) = (calmed(95), calmed(0));
    assert!(good > poor + 10, "skill 95: {good}, skill 0: {poor} of 40");
}

#[test]
pub(super) fn refusals_are_counted_per_speaker_hearer_and_kind() {
    use we_society::address::AddressKind;
    let (mut s, boss, man, foe) = squad("refusal_key");
    s.set_pos(foe, we_core::geo::Xy::new(6.0, 5.0));
    let foe2 = add_side(&mut s, 4, 5.0, 6.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    // Every speaker here ranks below the boss and speaks to him alone: status weight 0 and no crowd,
    // so there is no ground and (trust 0) no goodwill. p6 3.16 refuses without a roll, every time.
    let say = |s: &mut Scene, who: ActorId, action: ActionId, to: Target| {
        assert!(
            !reg().apply(s, who, &Intent::new(action, to)).unwrap().done,
            "{action:?} by {who:?} is refused"
        );
    };
    say(&mut s, foe, ActionId::Intimidate, Target::Actor(boss));
    say(&mut s, foe, ActionId::Intimidate, Target::Actor(boss));
    assert_eq!(
        s.society.refusals,
        BTreeMap::from([((foe, boss, AddressKind::Intimidate), 2)]),
        "the same speaker and kind count up"
    );
    // another speaker with the same kind, and other kinds, start from 0
    say(&mut s, foe2, ActionId::Intimidate, Target::Actor(boss));
    say(&mut s, man, ActionId::Charge, Target::All);
    say(&mut s, man, ActionId::Hearten, Target::All);
    say(&mut s, man, ActionId::Charge, Target::All);
    assert_eq!(
        s.society.refusals,
        BTreeMap::from([
            ((foe, boss, AddressKind::Intimidate), 2),
            ((foe2, boss, AddressKind::Intimidate), 1),
            ((man, boss, AddressKind::Charge), 2),
            ((man, boss, AddressKind::Hearten), 1),
        ])
    );
}

#[test]
pub(super) fn only_refusals_of_the_same_address_make_it_harder() {
    use we_society::address::AddressKind;
    // The fear shift of the man after the boss heartens him, given the refusals that stand before.
    let hearten = |k: u32, before: &[(u64, AddressKind, u32)]| {
        let (mut s, boss, man, _) = squad("refusal_scope");
        assert!(crate::fight::open_fight(&mut s));
        s.actors
            .get_mut(&boss)
            .unwrap()
            .sheet
            .skills
            .insert(we_core::scale::SkillId::PERSUASION, 95);
        s.seconds = f64::from(k) * 7.0;
        for (speaker, kind, n) in before {
            s.society.refusals.insert((pid(*speaker), man, *kind), *n);
        }
        reg()
            .apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All))
            .unwrap();
        let shift = social::fear_shift(&s, man);
        // an agreement adds no count, a refusal adds one to this speaker, hearer and kind
        let had = before
            .iter()
            .find(|b| (b.0, b.1) == (1, AddressKind::Hearten))
            .map_or(0, |b| b.2);
        let want = if shift < 0.0 { had } else { had + 1 };
        assert_eq!(
            s.society
                .refusals
                .get(&(boss, man, AddressKind::Hearten))
                .copied(),
            (want > 0).then_some(want),
            "no zero counts"
        );
        shift
    };
    let (mut fresh, mut tired) = (0, 0);
    for k in 0..100 {
        let clean = hearten(k, &[]);
        // the boss's refused charge and the enemy's failed intimidation leave his heartening as it was
        assert_eq!(
            hearten(
                k,
                &[(1, AddressKind::Charge, 4), (3, AddressKind::Intimidate, 4)]
            ),
            clean,
            "k = {k}"
        );
        fresh += i32::from(clean < 0.0);
        tired += i32::from(hearten(k, &[(1, AddressKind::Hearten, 4)]) < 0.0);
    }
    // p6 3.16 + 3.10, status weight 1: 25 + 0.6 * 95 + (30 - 0.6 * 20) = 100, clamped to 99; four
    // refusals cost 4 * 8, so 68
    assert!(
        fresh > tired + 10,
        "fresh {fresh}, after four refusals {tired} of 100"
    );
}

#[test]
pub(super) fn a_speech_barrier_is_not_a_refusal() {
    use we_society::address::{address_group, AddressKind, AddressOutcome, Hearer};
    let (speaker, man) = (pid(1), pid(2));
    let answer_to = |speaker_age: f64| {
        let p = social::ChecksPersuader {
            judge: crate::fear::judge(we_checks::Rules::default()),
            dice: we_checks::DiceSource::new(
                we_core::id::WorldSeed(5),
                we_checks::DiceScope::Scene,
            ),
            speaker: we_checks::actor::sheet(speaker, speaker_age, &[], &[]).unwrap(),
            hearers: BTreeMap::from([(man, we_checks::actor::sheet(man, 30.0, &[], &[]).unwrap())]),
            key: we_checks::RollKey::new("barrier-test"),
        };
        let hearer = Hearer {
            id: man,
            trust: 0,
            conformity_t: 50.0,
            heard: true,
            understood: true,
            refusals: 2,
        };
        // status weight 0 and one hearer: no ground, so an adult is refused without a roll
        let r = address_group(0.0, &[hearer], AddressKind::Hearten, &p).unwrap();
        assert!(!r[&man].agreed);
        (r[&man].outcome, r[&man].refusals)
    };
    assert_eq!(
        answer_to(30.0),
        (AddressOutcome::Refused, 3),
        "a refusal counts"
    );
    assert_eq!(
        answer_to(1.0),
        (AddressOutcome::NoWords, 2),
        "a baby cannot put its case, so nobody refused it"
    );
}

#[test]
pub(super) fn an_address_without_a_usable_sheet_is_refused_with_a_gap() {
    let (mut s, boss, man, _) = squad("address_sheet");
    let other = add_side(&mut s, 4, 6.0, 5.0, 1);
    assert!(crate::fight::open_fight(&mut s));
    // no body weighs nothing: the check sheet of one of the two hearers cannot be built
    s.actors.get_mut(&man).unwrap().sheet.mass_kg = 0.0;
    let effects = s.effects.len();
    let r = reg()
        .apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All))
        .unwrap();
    assert!(!r.done);
    assert_eq!(r.reason, Some(crate::ids::PortFail::NoBody));
    assert!(s.has_gap("society.address.sheet"));
    // nobody gets a made-up verdict, the hearer with a good sheet included
    assert_eq!(
        (social::fear_shift(&s, man), social::fear_shift(&s, other)),
        (0.0, 0.0)
    );
    assert!(s.society.refusals.is_empty());
    assert_eq!(s.effects.len(), effects);
}

#[test]
pub(super) fn the_fight_of_a_scene_uses_the_check_rules_of_its_world() {
    use we_checks::Rules;
    let (mut s, ..) = squad("fight_rules");
    for rules in [Rules::default(), Rules::python_parity()] {
        s.config.rules = rules;
        assert_eq!(crate::fight::ScenePorts::of(&s).kernel.judge.rules, rules);
    }
}

#[test]
pub(super) fn society_scene_with_refusals_round_trips() {
    use we_society::address::AddressKind;
    let c = crate::society::SocietyScene {
        refusals: BTreeMap::from([
            ((pid(1), pid(2), AddressKind::Hearten), 1),
            ((pid(1), pid(2), AddressKind::Charge), 3),
            ((pid(3), pid(2), AddressKind::Intimidate), 2),
        ]),
        ..Default::default()
    };
    let j = serde_json::to_string(&c).unwrap();
    let back: crate::society::SocietyScene = serde_json::from_str(&j).unwrap();
    assert_eq!(back, c);
}

#[test]
pub(super) fn captives_from_surrender_to_release() {
    let (mut st, mut data) = world();
    let (mut s, boss, _man, foe) = squad("captive");
    s.set_pos(foe, we_core::geo::Xy::new(5.6, 5.0));
    assert!(crate::fight::open_fight(&mut s));
    let r = begin_keep_fight(&mut s, &mut st, &mut data);
    assert!(offered(&s, boss, ActionId::CaptiveAccept).is_empty());
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(foe)
        .or_default()
        .insert(we_contracts::scales::FightStatus::Surrendered);
    assert_eq!(
        offered(&s, boss, ActionId::CaptiveAccept),
        vec![Target::Actor(foe)]
    );
    assert!(
        r.apply(
            &mut s,
            boss,
            &Intent::new(ActionId::CaptiveAccept, Target::Actor(foe))
        )
        .unwrap()
        .done
    );
    assert!(!social::can_fight(&s, foe));
    assert!(social::can_fight(&s, boss));
    assert!(
        r.apply(
            &mut s,
            boss,
            &Intent::new(ActionId::CaptiveBind, Target::Actor(foe))
        )
        .unwrap()
        .done
    );
    assert!(s.actors[&foe].bound);
    // persisted to the world at scene end, with the engagement tally
    let mut w = LinkWorld::new(&mut st, &mut data);
    r.scene_end(&mut s, &mut w, None).unwrap();
    assert!(we_sim::law::in_custody(w.state, foe.person().unwrap()));
    let e = w.data.engagements.last().unwrap();
    assert_eq!(
        e.sides[&we_contracts::keys::SideId(2)][3],
        1,
        "one captured on side 2"
    );
}

pub(super) fn begin_keep_fight(
    s: &mut Scene,
    st: &mut we_sim::WorldState,
    data: &mut crate::registry::LinkWorldData,
) -> &'static crate::registry::LinkRegistry {
    let f = s.fight.take();
    let r = begin(s, st, data);
    s.fight = f;
    crate::social::start(s, st);
    r
}

#[test]
pub(super) fn address_goes_up_the_ranks_only() {
    let (mut s, boss, man, _) = squad("address");
    social::start(
        &mut s,
        &we_sim::WorldState::new(we_core::id::WorldSeed(1), we_core::time::Instant::ZERO),
    );
    let up = social::address_form(&mut s, man, boss);
    let down = social::address_form(&mut s, boss, man);
    assert!(up.title.is_some(), "a private titles the thousand-man");
    assert_eq!(down.title, None);
    assert!(!down.polite);
    assert_eq!(social::address_form(&mut s, man, man).title, None);
    assert_eq!(social::post_of(0), None);
}

#[test]
pub(super) fn cohesion_from_ties() {
    let mut s = scene("cohesion");
    let a = add(&mut s, 1, 1.0, 1.0);
    let b = add(&mut s, 2, 2.0, 1.0);
    let g = we_contracts::keys::GroupId(7);
    s.actors.get_mut(&a).unwrap().group = Some(g);
    assert_eq!(social::cohesion_of(&s, g), 0.5);
    s.actors.get_mut(&b).unwrap().group = Some(g);
    assert_eq!(social::cohesion_of(&s, g), 0.5);
    s.actors.get_mut(&a).unwrap().ties.insert(b, (100, 50));
    s.actors.get_mut(&b).unwrap().ties.insert(a, (100, 50));
    assert_eq!(social::cohesion_of(&s, g), 1.0);
}

// ---------------------------------------------------------------- body

#[test]
pub(super) fn needs_are_noted_or_reported_missing() {
    let (mut st, mut data) = world();
    let mut s = scene("needs");
    let a = add(&mut s, 1, 1.0, 1.0);
    let b = add(&mut s, 2, 2.0, 1.0);
    s.actors.get_mut(&a).unwrap().needs = Some(crate::scene::NeedsSnap {
        hunger: 1.0,
        thirst: 0.2,
        sleep_debt_h: 17.0,
    });
    begin(&mut s, &mut st, &mut data);
    assert!((s.actors[&a].pain - 0.3).abs() < 1e-12);
    assert_eq!(s.actors[&b].pain, 0.0);
    assert!(s.has_gap_for("body.no_needs", b));
    assert!(!s.has_gap_for("body.no_needs", a));
    assert_eq!(crate::body::sleep_level(s.actors[&a].needs.as_ref()), 2);
    assert_eq!(s.body.clock_min, 600);
}

#[test]
pub(super) fn a_woke_percept_wakes_and_loud_noise_wakes_by_roll() {
    let mut s = scene("wake");
    let a = add(&mut s, 1, 1.0, 1.0);
    s.actors.get_mut(&a).unwrap().asleep = true;
    // a whisper under the ambient noise never wakes
    assert!(!crate::body::wake_roll(&mut s, a, 30.0, Some(35.0), false));
    assert!(s.actors[&a].asleep);
    // a thunderclap does (chance ~ 1)
    assert!(crate::body::wake_roll(&mut s, a, 120.0, Some(35.0), false));
    assert!(!s.actors[&a].asleep);
    assert_eq!(s.body.wake_n, 2);
    // the perceive hook
    s.actors.get_mut(&a).unwrap().asleep = true;
    let mut p = Percepts::new();
    p.insert(
        a,
        vec![we_contracts::perception::Percept {
            src: we_contracts::perception::PerceptSource::Transient(1),
            level: we_contracts::scales::PerceptLevel::Hearing(HearLevel::Noise),
            bearing: we_contracts::scales::BearingKey::Near,
            what: vec![],
            traits: vec![],
            flags: vec![PerceptFlag::Woke],
            strength: 1.0,
            dist_m: None,
            place: None,
        }],
    );
    let ev = crate::body::wake(&mut s, &p);
    assert_eq!(ev.len(), 1);
    assert!(!s.actors[&a].asleep);
}

#[test]
pub(super) fn new_wounds_and_near_misses_are_feared_once() {
    let (mut st, mut data) = world();
    let mut s = scene("fear");
    let mut ids = vec![];
    for i in 0..30u64 {
        let a = add(&mut s, i + 1, 1.0 + (i % 10) as f64, 1.0 + (i / 10) as f64);
        // trained nerves: the save of an untrained man is at its floor from intensity 50 up, so it
        // could not tell a mortal wound from a grave one
        s.actors
            .get_mut(&a)
            .unwrap()
            .sheet
            .skills
            .insert(SkillId::COMPOSURE, 50);
        ids.push(a);
    }
    begin(&mut s, &mut st, &mut data);
    assert!(
        crate::body::fear_step(&mut s).is_empty(),
        "no new wound, no fear"
    );
    for a in &ids {
        wound(&mut s, *a, 100, 4, 800.0);
    }
    let ev = crate::body::fear_step(&mut s);
    let afraid = ev
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                SceneEventKind::FearShaken | SceneEventKind::FearPanic
            )
        })
        .count();
    assert!(
        afraid > 25,
        "a mortal wound frightens nearly all: {afraid}/30"
    );
    // the strength of the fear: everybody made the save of intensity 100, keyed by actor and moment
    let saves = |s: &Scene, x: f64| -> Vec<FearState> {
        ids.iter()
            .map(|a| {
                crate::fear::save(s, &s.actors[a].sheet, x, ("fear", *a, u64::from(s.moment)))
                    .expect("a sound sheet")
            })
            .collect()
    };
    let felt: Vec<FearState> = ids.iter().map(|a| s.actors[a].fear).collect();
    assert_eq!(felt, saves(&s, 100.0));
    assert_ne!(
        felt,
        saves(&s, 60.0),
        "these people tell a mortal wound from a grave one"
    );
    assert_eq!(
        afraid,
        s.actors
            .values()
            .filter(|a| a.fear != FearState::Steady)
            .count()
    );
    // the same wounds are not feared again
    assert!(crate::body::fear_step(&mut s).is_empty());
    // raw fight facts: an unaware target does not fear a miss; a wounded-this-moment one is not asked twice
    let t = ids[0];
    s.fight_facts.push(crate::scene::RawFightFact {
        code: "miss".into(),
        actor: Some(ids[1]),
        target: Some(t),
        weapon: None,
        p_hit: Some(0.9),
        depth_m: None,
        flow_ms: None,
        aware: false,
    });
    assert!(crate::body::fear_step(&mut s).is_empty());
    assert!(s.fight_facts.is_empty(), "facts are consumed");
}

#[test]
pub(super) fn drink_and_remedies_need_the_substance_table() {
    let mut s = scene("drink");
    let a = add(&mut s, 1, 1.0, 1.0);
    let wine = give(&mut s, 1, "wine", ItemKind::Food, 0.5, a);
    s.items.get_mut(&wine).unwrap().substance = Some("unknown_wine".into());
    assert!(
        offered(&s, a, ActionId::Drink).is_empty(),
        "unknown substance: nothing offered"
    );
    let g = crate::config::ethanol_g(150.0, 0.12);
    assert!((g - 150.0 * 0.12 * 0.789).abs() < 1e-12);
    s.config.substances.insert(
        "unknown_wine".into(),
        crate::config::Substance::Drink {
            ethanol_g: g,
            fed: false,
        },
    );
    s.config.substances.insert(
        "bark".into(),
        crate::config::Substance::Drug {
            substance: "salicin".into(),
            dose_mg: 240.0,
            spec: None,
        },
    );
    assert_eq!(offered(&s, a, ActionId::Drink), vec![Target::Item(wine)]);
    assert!(offered(&s, a, ActionId::TakeSubstance).is_empty());
    assert!(
        reg()
            .apply(&mut s, a, &Intent::new(ActionId::Drink, Target::Item(wine)))
            .unwrap()
            .done
    );
    assert_eq!(
        s.actors[&a].bac_g_l, 0.0,
        "no instant scene BAC: the body absorbs through Effect::Intox"
    );
    assert!(s.effects.iter().any(|e| matches!(e, we_contracts::effect::Effect::Intox { ethanol_g, .. } if (*ethanol_g - g).abs() < 1e-12)));
    let bark = give(&mut s, 2, "bark", ItemKind::Misc, 0.01, a);
    s.items.get_mut(&bark).unwrap().substance = Some("bark".into());
    assert_eq!(
        offered(&s, a, ActionId::TakeSubstance),
        vec![Target::Item(bark)]
    );
    assert!(
        reg()
            .apply(
                &mut s,
                a,
                &Intent::new(ActionId::TakeSubstance, Target::Item(bark))
            )
            .unwrap()
            .done
    );
    assert_eq!(s.actors[&a].doses["salicin"], 240.0);
    assert!(!s.items.contains_key(&bark), "one unit consumed");
}

// ---------------------------------------------------------------- creatures

pub(super) fn beast(
    s: &mut Scene,
    n: u64,
    x: f64,
    y: f64,
    f: impl FnOnce(&mut BeastInfo),
) -> ActorId {
    let id = ActorId::Creature(we_core::id::CreatureId(n));
    let mut a = crate::scene::SceneActor::person(id, we_core::geo::Xy::new(x, y));
    let mut info = BeastInfo {
        flee_m: 5.0,
        speed_m_min: 300.0,
        full_min: i64::MAX,
        ..Default::default()
    };
    f(&mut info);
    a.beast = Some(info);
    a.hands = vec![];
    a.lost_hands = vec![];
    s.actors.insert(id, a);
    id
}

#[test]
pub(super) fn creature_reactions_follow_the_rule_order() {
    let mut s = scene("beasts");
    let man = add(&mut s, 1, 10.0, 10.0);
    let deer = beast(&mut s, 1, 13.0, 10.0, |_| {});
    let far_deer = beast(&mut s, 2, 19.0, 19.0, |_| {});
    let dog = beast(&mut s, 3, 11.0, 10.0, |i| i.tame = true);
    let wolf = beast(&mut s, 4, 18.0, 10.0, |i| {
        i.carnivore = true;
        i.eats_humans = true;
        i.full_min = 0;
    });
    let fed_wolf = beast(&mut s, 5, 18.0, 12.0, |i| {
        i.carnivore = true;
        i.eats_humans = true;
    });
    assert_eq!(
        creatures::react(&s, deer, man, None),
        Some(Reaction::Flee),
        "inside the flight distance"
    );
    assert_eq!(
        creatures::react(&s, far_deer, man, None),
        Some(Reaction::Stay)
    );
    assert_eq!(
        creatures::react(&s, far_deer, man, Some("throw")),
        Some(Reaction::Flee),
        "touched"
    );
    assert_eq!(creatures::react(&s, dog, man, None), Some(Reaction::Stay));
    assert_eq!(
        creatures::react(&s, dog, man, Some("ingest")),
        Some(Reaction::Eat),
        "a tame one eats what it is given"
    );
    assert_eq!(
        creatures::react(&s, wolf, man, None),
        Some(Reaction::Attack)
    );
    assert_eq!(
        creatures::react(&s, wolf, man, Some("place")),
        Some(Reaction::Eat),
        "a hungry one takes the food"
    );
    assert_eq!(
        creatures::react(&s, fed_wolf, man, None),
        Some(Reaction::Stay)
    );
    assert_eq!(creatures::react(&s, man, man, None), None);
    // the port moves a fleeing creature by speed x step and marks it
    let call = PortCall {
        patient: Target::Actor(deer),
        primitive: Primitive::Prim("grasp".into()),
        ..Default::default()
    };
    let r = reg().call_port(&mut s, man, PortId::CreatureReact, &call);
    assert!(r.ok);
    assert_eq!(r.data["reaction"], Reaction::Flee.code());
    let d = s.dist(deer, man).unwrap();
    assert!(
        d > 3.0 && s.pos(deer).unwrap().x <= s.side_m,
        "moved away and clamped: {d}"
    );
    assert!(s.actors[&deer].beast.as_ref().unwrap().fled);
    assert_eq!(
        creatures::creatures_near(&s, man).first().map(|x| x.0),
        Some(dog)
    );
    assert!(creatures::set_creature(&mut s, wolf, |i| i.full_min = i64::MAX));
    assert_eq!(creatures::react(&s, wolf, man, None), Some(Reaction::Stay));
    assert!(!creatures::set_creature(&mut s, man, |_| {}));
    // the hungry wolf is reported once to the host
    creatures::set_creature(&mut s, wolf, |i| i.full_min = 0);
    let e1 = reg().resolve(&mut s, &Moves::new()).unwrap();
    let e2 = reg().resolve(&mut s, &Moves::new()).unwrap();
    let n = |e: &[crate::scene::SceneEvent]| {
        e.iter().filter(|x| matches!(&x.kind, SceneEventKind::Fight { code, .. } if code == "beast_attacks")).count()
    };
    assert_eq!((n(&e1), n(&e2)), (1, 0));
    assert!(
        !s.diag.iter().any(|d| d.link == LinkId::Creatures),
        "an attack is an event, not a gap: {:?}",
        s.diag
    );
}

pub(super) fn waist_water(s: &mut Scene, depth_m: f64) {
    s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
        depth_m,
        flow_ms: 0.0,
        flow_to: None,
        temp_c: Some(15.0),
        temp_gap: None,
        temp_hours_needed: None,
        bottom: we_contracts::keys::PropKey::new("sand").unwrap(),
        kind: we_contracts::keys::PropKey::new("lake").unwrap(),
        wade: we_contracts::scales::WadeLevel::Waist,
        lake_depth_m: None,
        temp_window_full: true,
    });
}

#[test]
pub(super) fn a_head_under_water_is_heard_across_the_surface_loss() {
    // spec-mind-perc:F13: s08 3.11 medium_loss (30 dB) once on the path between a submerged and an
    // airborne head; both heads in air (or both under) carry none
    use we_contracts::scales::{Medium, Posture};
    let mut s = scene("under_water");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    waist_water(&mut s, 0.6);
    assert_eq!(
        (attend::head_medium(&s, a), attend::head_medium(&s, b)),
        (Medium::Air, Medium::Air)
    );
    let air = attend::hears(&s, a, Volume::Normal, &[]);
    assert_eq!(
        air[&b],
        HearLevel::Words,
        "a normal voice at 1 m over waist-deep water"
    );
    s.actors.get_mut(&a).unwrap().posture = Posture::LieDown;
    assert_eq!(attend::head_medium(&s, a), Medium::Water);
    assert_eq!(
        attend::medium_loss_db(&s, a, b),
        we_perception::senses::sound::medium_loss(Medium::Water, Medium::Air)
    );
    let under = attend::hears(&s, a, Volume::Normal, &[]);
    assert!(
        under[&b] < HearLevel::Words,
        "the surface takes 30 dB: {:?}",
        under[&b]
    );
    // both under: no surface on the path
    s.actors.get_mut(&b).unwrap().posture = Posture::LieUp;
    assert_eq!(attend::medium_loss_db(&s, a, b), 0.0);
    // the base hearing of the perception pass uses the same path loss
    s.actors.get_mut(&b).unwrap().posture = Posture::Stand;
    s.perception.spoke.insert(a, Volume::Normal);
    let heard_by_b = |s: &mut Scene| {
        let p = crate::perception::pass(s);
        p.get(&b).and_then(|l| {
            l.iter().find_map(|x| match x.level {
                we_contracts::scales::PerceptLevel::Hearing(h)
                    if x.src == we_contracts::perception::PerceptSource::Actor(a) =>
                {
                    Some(h)
                }
                _ => None,
            })
        })
    };
    let lying_under = heard_by_b(&mut s);
    s.actors.get_mut(&a).unwrap().posture = Posture::Stand;
    let standing = heard_by_b(&mut s);
    assert!(
        standing.is_some_and(|h| h >= HearLevel::Voice),
        "{standing:?}"
    );
    assert!(
        lying_under.is_none_or(|h| Some(h) < standing),
        "{lying_under:?} vs {standing:?}"
    );
}

/// Hearing and the fight ask one water: the zones and the env water over the whole arena, the deepest wins.
#[test]
pub(super) fn the_deepest_water_wins_for_hearing_and_the_fight_alike() {
    use we_contracts::arena::{Rect, Zone};
    use we_core::geo::Xy;
    let pool = |id: u64, x0: f64, depth_m: f64| Zone {
        id: we_contracts::keys::ZoneId(id),
        kind: we_contracts::scales::ZoneKind::Ford,
        rect: Some(Rect {
            x0,
            y0: 0.0,
            x1: 12.0,
            y1: 20.0,
        }),
        polygon: vec![],
        crossing_m: 4.0,
        depth_m,
        beyond: None,
    };
    let (deep, shallow, bank) = (Xy::new(11.0, 5.0), Xy::new(9.0, 5.0), Xy::new(2.0, 5.0));
    for (env_m, want) in [
        (None, [1.5, 0.4, 0.0]),
        (Some(0.9), [1.5, 0.9, 0.9]),
        (Some(2.0), [2.0, 2.0, 2.0]),
    ] {
        let mut s = scene("one_water");
        s.space.water = vec![pool(1, 8.0, 0.4), pool(2, 10.0, 1.5)];
        if let Some(m) = env_m {
            waist_water(&mut s, m);
        }
        let ports = crate::fight::ScenePorts::of(&s);
        for (p, m) in [deep, shallow, bank].into_iter().zip(want) {
            assert_eq!(
                attend::water_depth_at(&s, p),
                m,
                "hearing at {p:?}, env water {env_m:?}"
            );
            assert_eq!(
                ports.water.at(p).map_or(0.0, |w| w.depth_m),
                m,
                "the fight at {p:?}, env water {env_m:?}"
            );
        }
    }
}

#[test]
pub(super) fn head_medium_follows_the_fight_kernel_head_under_rule() {
    use we_contracts::fight::{FightPorts, FightWater};
    use we_contracts::scales::{Medium, Posture};
    let k = we_fight::kernel::KernelPorts::new();
    for posture in [
        Posture::Stand,
        Posture::Kneel,
        Posture::Sit,
        Posture::LieDown,
        Posture::LieUp,
        Posture::Swim,
    ] {
        for depth in [0.1, 0.29, 0.31, 0.8, 1.2, 1.6, 2.5] {
            for h in [1.1, 1.75] {
                let mut s = scene("head_rule");
                let a = add(&mut s, 1, 5.0, 5.0);
                s.actors.get_mut(&a).unwrap().posture = posture;
                s.actors.get_mut(&a).unwrap().sheet.height_m = h;
                waist_water(&mut s, depth);
                let x = &s.actors[&a];
                let under = k.head_under(
                    &x.sheet,
                    &FightWater {
                        depth_m: depth,
                        flow_m_s: we_core::geo::Xy::new(0.0, 0.0),
                        undirected_ms: None,
                    },
                    posture,
                );
                let want = if matches!(under, we_core::gap::Known::Value(true)) {
                    Medium::Water
                } else {
                    Medium::Air
                };
                assert_eq!(
                    attend::head_medium(&s, a),
                    want,
                    "{posture:?} {depth} m, {h} m tall"
                );
            }
        }
    }
}

#[test]
pub(super) fn a_fighter_held_under_hears_through_water() {
    // the fight's Under status puts the head in water even where the depth alone would not
    use we_contracts::scales::{FightStatus, Medium};
    let mut s = scene("held_under");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    s.actors.get_mut(&a).unwrap().side = Some(we_contracts::keys::SideId(1));
    s.actors.get_mut(&b).unwrap().side = Some(we_contracts::keys::SideId(2));
    waist_water(&mut s, 0.6);
    assert!(crate::fight::open_fight(&mut s));
    assert_eq!(
        attend::head_medium(&s, a),
        Medium::Air,
        "standing in waist-deep water"
    );
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(a)
        .or_default()
        .insert(FightStatus::Under);
    assert_eq!(
        attend::head_medium(&s, a),
        Medium::Water,
        "held under by the fight"
    );
}
