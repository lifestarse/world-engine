use super::*;
use crate::fixtures::*;
use crate::registry::LinkWorldData;
use crate::scene::MoveRec;
use we_contracts::actions::{CodeKey, TargetRef};
use we_contracts::fight::{FightEvent, Grab, SheetCondition};
use we_contracts::keys::{ConditionKey, SideId, WoundId};
use we_contracts::scales::GrabWhat;
use we_contracts::simple::SimpleValue;

fn row(code: &str, actor: ActorId, target: Option<ActorId>, data: serde_json::Value) -> FightEvent {
    FightEvent {
        code: CodeKey::new(code).unwrap(),
        actor: Some(actor),
        target: target.map(TargetRef::Actor),
        forced: false,
        part: None,
        sound: None,
        moment: 0,
        data: SimpleValue::new(data).unwrap(),
    }
}
fn hit(by: ActorId, on: ActorId) -> FightEvent {
    row("hit", by, Some(on), serde_json::json!({}))
}
fn choked(by: ActorId, on: ActorId) -> FightEvent {
    row(
        we_fight::Code::Choked.key(),
        by,
        Some(on),
        serde_json::json!({"why": "down"}),
    )
}
fn died(who: ActorId, cause: &str) -> FightEvent {
    row("died", who, None, serde_json::json!({ "cause": cause }))
}

/// Holder, captive and a third person in one scene.
fn three() -> (Scene, ActorId, ActorId, ActorId) {
    let mut s = scene("choke-law");
    let h = add_side(&mut s, 1, 5.0, 5.0, 1);
    let c = add_side(&mut s, 2, 5.5, 5.0, 2);
    let x = add_side(&mut s, 3, 15.0, 15.0, 1);
    (s, h, c, x)
}

fn deeds(s: &Scene) -> Vec<(&str, ActorId, ActorId, bool)> {
    s.society
        .deeds
        .iter()
        .map(|d| (d.offence.as_str(), d.actor, d.victim, d.self_defence))
        .collect()
}

#[test]
fn a_choke_held_to_the_death_is_a_killing_by_the_holder() {
    // through the resolver: the captive lies choked out in the grip, a second short of the choke
    // death; once nobody has struck him, once a third person has
    for struck_before in [false, true] {
        let (mut s, h, c, x) = three();
        assert!(crate::fight::open_fight(&mut s));
        if struck_before {
            note_fight_deeds(&mut s, &[hit(x, c)]);
        }
        let sheet = &mut s.actors.get_mut(&c).unwrap().sheet;
        for k in [
            we_fight::ops::cond::GRABBED,
            we_fight::ops::cond::PRONE,
            we_fight::ops::cond::FAINTED,
        ] {
            sheet.conditions.insert(
                ConditionKey::new(k).unwrap(),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
        sheet.body.breath_held_s = Some(we_fight::kernel::CHOKE_DEATH_S - 1.0);
        sheet.body.choke_out_s = Some(0.0);
        let f = s.fight.as_mut().unwrap();
        f.status
            .entry(c)
            .or_default()
            .extend([FightStatus::Fainted, FightStatus::Grabbed]);
        f.grabbed.insert(
            h,
            Grab {
                target: c,
                what: GrabWhat::Body,
                item: None,
            },
        );
        let keep: Moves = [(
            h,
            MoveRec {
                fight: Some("keep".into()),
                target: Target::Actor(c),
                ..MoveRec::default()
            },
        )]
        .into();
        let ev = crate::fight::run_moment(&mut s, &keep);
        let by_choke = |e: &SceneEvent| {
            e.actor == Some(c)
                && matches!(&e.kind, SceneEventKind::Fight { code, cause: Some(k), .. } if code == "died" && k == ASPHYXIA)
        };
        assert!(ev.iter().any(by_choke), "{ev:?}");
        let killed: Vec<_> = deed_cases(&s)
            .into_iter()
            .filter(|k| k.offence == "killed")
            .map(|k| (k.actor, k.victim, k.self_defence))
            .collect();
        assert_eq!(
            killed,
            vec![(h, Some(c), false)],
            "struck before: {struck_before}"
        );
    }
}

#[test]
fn a_death_of_another_cause_stays_with_the_last_striker() {
    let (mut s, h, c, x) = three();
    note_fight_deeds(&mut s, &[hit(x, c), choked(h, c), died(c, "blood_loss")]);
    assert_eq!(
        deeds(&s),
        vec![("struck", x, c, false), ("killed", x, c, false)]
    );
}

#[test]
fn a_choker_gains_no_self_defence_from_the_blows_of_his_captive() {
    // the captive strikes back in the very moment the choke begins: his row stands first
    let (mut s, h, c, _) = three();
    note_fight_deeds(&mut s, &[hit(c, h), choked(h, c)]);
    note_fight_deeds(&mut s, &[choked(h, c), died(c, ASPHYXIA)]);
    assert_eq!(
        deeds(&s),
        vec![("struck", c, h, true), ("killed", h, c, false)]
    );
    // who was struck first and then chokes the striker defends himself
    let (mut s, h, c, _) = three();
    note_fight_deeds(&mut s, &[hit(c, h)]);
    note_fight_deeds(&mut s, &[choked(h, c), died(c, ASPHYXIA)]);
    assert_eq!(
        deeds(&s),
        vec![("struck", c, h, false), ("killed", h, c, true)]
    );
}

#[test]
fn the_order_of_the_first_choke_survives_a_save() {
    let (mut s, h, c, _) = three();
    let empty = serde_json::to_string(&s.society).unwrap();
    assert!(
        !empty.contains("choked_since") && !empty.contains("last_choke"),
        "no choke, no field"
    );
    note_fight_deeds(&mut s, &[choked(h, c)]);
    let back: SocietyScene =
        serde_json::from_str(&serde_json::to_string(&s.society).unwrap()).unwrap();
    assert_eq!(back, s.society);
    assert_eq!(back.choked_since, BTreeMap::from([((h, c), 0)]));
    assert_eq!(back.last_choke[&c].actor, h);
}

fn wound(on: ActorId, by: ActorId) -> FightEvent {
    row("wound", on, Some(by), serde_json::json!({"severity": 4}))
}

/// Two fighters and a bystander who are persons of a world, with their world bodies.
fn embodied() -> (
    Scene,
    we_sim::WorldState,
    crate::registry::LinkWorldData,
    [ActorId; 3],
) {
    let (mut st, data) = world();
    let site = we_core::id::SiteId {
        cell: we_core::id::CellId(1),
        nth: 0,
    };
    st.add_site(we_sim::SiteState::new(site, 50.0, 10.0, st.now));
    let mut s = scene("body-death-law");
    s.site = Some(site);
    let ids = [("law.a", 5.0), ("law.b", 5.5), ("law.c", 15.0)].map(|(key, x)| {
        let p = st
            .add_person(
                &we_sim::WorldOracles::bare(),
                we_sim::PersonInit::new(key, site),
            )
            .unwrap()
            .0;
        let a = ActorId::Person(p);
        s.actors.insert(
            a,
            crate::scene::SceneActor::person(a, we_core::geo::Xy::new(x, 5.0)),
        );
        a
    });
    (s, st, data, ids)
}

/// The body tick of the world: the person dies in his own body, and the scene copy follows.
fn dies_in_the_body(
    s: &mut Scene,
    st: &mut we_sim::WorldState,
    who: ActorId,
    cause: we_body::types::DeathCause,
) {
    let b = st
        .people
        .get_mut(who.person().unwrap())
        .unwrap()
        .body
        .as_mut()
        .expect("a body");
    assert!(b.die_from_fight(cause, &mut Vec::new()));
    s.actor_mut(who).unwrap().alive = false;
}

#[test]
fn who_bleeds_to_death_in_his_world_body_was_killed_by_the_one_who_wounded_him() {
    let (mut s, mut st, mut data, [a, b, c]) = embodied();
    let reg = begin(&mut s, &mut st, &mut data);
    s.society.seen.entry(c).or_default().insert(a);
    note_fight_deeds(&mut s, &[hit(a, b), wound(b, a)]);
    let cut_at = s.minute;
    // a blow without a wound does not make its striker the killer
    note_fight_deeds(&mut s, &[hit(c, b)]);
    // he dies a minute later: the killing keeps the time and the witnesses of the wound
    for _ in 0..10 {
        s.advance_clock();
    }
    assert!(s.minute > cut_at);
    dies_in_the_body(&mut s, &mut st, b, we_body::types::DeathCause::BloodLoss);
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let killed: Vec<&LawCase> = data
        .law_queue
        .iter()
        .filter(|k| k.offence == KILLED)
        .collect();
    assert_eq!(
        killed,
        vec![&LawCase {
            minute: cut_at,
            offence: KILLED.into(),
            actor: a,
            victim: Some(b),
            witnesses: vec![c],
            self_defence: false
        }]
    );
    let raw: Vec<_> = st
        .society
        .raw
        .iter()
        .filter(|r| r.kind == OffenceKind::Killed)
        .map(|r| (r.actor, r.victim, r.victim_alive))
        .collect();
    assert_eq!(raw, vec![(a.person().unwrap(), b.person(), false)]);
}

#[test]
fn a_choke_death_in_the_world_body_is_a_killing_by_the_last_holder() {
    let (mut s, mut st, _, [a, b, c]) = embodied();
    note_fight_deeds(&mut s, &[choked(c, b)]);
    s.advance_clock();
    // b had struck a before a took him by the neck
    note_fight_deeds(&mut s, &[hit(b, a)]);
    note_fight_deeds(&mut s, &[choked(a, b)]);
    assert_eq!(
        deeds(&s),
        vec![("struck", b, a, false)],
        "a choke alone is no deed"
    );
    // who sees the holder only afterwards is no witness of the choke
    s.society.seen.entry(c).or_default().insert(a);
    dies_in_the_body(&mut s, &mut st, b, we_body::types::DeathCause::Asphyxia);
    note_body_deaths(&mut s, &st);
    assert_eq!(
        deeds(&s),
        vec![("struck", b, a, false), (KILLED, a, b, true)]
    );
    assert!(s.society.deeds[1].witnesses.is_empty());
}

#[test]
fn a_body_death_is_one_killing_and_only_by_what_the_fight_did() {
    use we_body::types::DeathCause as D;
    // the fight told the death itself (a shock death): no second killing
    let (mut s, mut st, _, [a, b, _]) = embodied();
    note_fight_deeds(&mut s, &[hit(a, b), wound(b, a), died(b, "shock")]);
    dies_in_the_body(&mut s, &mut st, b, D::Wound);
    note_body_deaths(&mut s, &st);
    assert_eq!(deeds(&s).iter().filter(|d| d.0 == KILLED).count(), 1);
    // a cause the fight did not bring, and a death nobody had a hand in, are no killings
    for (rows, cause) in [
        (true, D::Drowning),
        (true, D::Asphyxia),
        (false, D::BloodLoss),
    ] {
        let (mut s, mut st, _, [a, b, _]) = embodied();
        if rows {
            note_fight_deeds(&mut s, &[hit(a, b), wound(b, a)]);
        }
        dies_in_the_body(&mut s, &mut st, b, cause);
        note_body_deaths(&mut s, &st);
        assert!(
            deeds(&s).iter().all(|d| d.0 != KILLED),
            "{cause:?}: {:?}",
            s.society.deeds
        );
    }
}

#[test]
fn a_flight_refused_by_a_hold_order_is_no_gap() {
    let (mut s, h, ..) = three();
    s.society.holding.insert(h, true);
    for m in [
        MoveRec {
            verb: Some("flee".into()),
            ..MoveRec::default()
        },
        MoveRec {
            fight: Some("flee".into()),
            ..MoveRec::default()
        },
    ] {
        let moves: Moves = [(h, m)].into();
        SocietyLink.resolve(&mut s, &moves).unwrap();
        assert!(holds_ground(&s, h));
        assert!(s.diag.is_empty(), "{:?}", s.diag);
    }
}

fn bound_by(captor: ActorId) -> Captive {
    Captive {
        captor,
        state: CaptiveState::Bound,
        since_min: 0,
        bound: true,
        disarmed: false,
        guarded_by: None,
    }
}
/// What the host does with a leaver: settle him, then take him out of the scene.
fn walk_out(s: &mut Scene, data: &mut LinkWorldData, a: ActorId) {
    leave(s, data, a);
    s.actors.remove(&a).expect("was in the scene");
}
/// What the host does with a returner: a fresh actor from the world with these wounds.
fn come_back(s: &mut Scene, data: &LinkWorldData, n: u64, wounds: &[u64]) {
    let a = crate::fixtures::add(s, n, 5.6, 5.0);
    for id in wounds {
        hurt(s, a, *id);
    }
    join(s, data, a);
}
fn hurt(s: &mut Scene, a: ActorId, id: u64) {
    let w = we_contracts::body::Wound::new(
        WoundId(id),
        Some(we_core::scale::BodyPart::Chest),
        we_contracts::scales::WoundKind::Cut,
        2,
        start(),
    );
    s.actor_mut(a).expect("in the scene").sheet.wounds.push(w);
}
fn close(s: &mut Scene, st: &mut we_sim::WorldState, data: &mut LinkWorldData) {
    SocietyLink
        .scene_end(s, &mut LinkWorld::new(st, data), None)
        .unwrap();
}

#[test]
fn a_captive_released_in_the_scene_who_walks_out_is_free_in_the_world() {
    let (mut st, mut data) = world();
    let mut s = scene("release-leave");
    let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
    let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
    data.captives.insert(foe, bound_by(boss));
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(s.actors[&foe].bound);
    assert!(
        reg.apply(
            &mut s,
            boss,
            &Intent::new(ActionId::CaptiveRelease, Target::Actor(foe))
        )
        .unwrap()
        .done
    );
    walk_out(&mut s, &mut data, foe);
    assert!(
        !data.captives.contains_key(&foe),
        "free as soon as he is out"
    );
    come_back(&mut s, &data, 3, &[]);
    assert!(!s.actors[&foe].bound, "not bound again");
    assert!(!s.society.captives.contains_key(&foe));
    walk_out(&mut s, &mut data, foe);
    close(&mut s, &mut st, &mut data);
    assert!(!data.captives.contains_key(&foe));
}

#[test]
fn one_captured_elsewhere_comes_back_a_captive() {
    let (mut st, mut data) = world();
    let mut s = scene("captured-elsewhere");
    let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
    let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
    begin(&mut s, &mut st, &mut data);
    assert!(crate::fight::open_fight(&mut s));
    walk_out(&mut s, &mut data, foe);
    let held = bound_by(pid(9));
    data.captives.insert(foe, held.clone());
    come_back(&mut s, &data, 3, &[]);
    assert!(s.actors[&foe].bound);
    assert!(s
        .fight
        .as_ref()
        .unwrap()
        .has_status(foe, FightStatus::Captive));
    assert!(!s
        .fight
        .as_ref()
        .unwrap()
        .has_status(boss, FightStatus::Captive));
    assert_eq!(
        s.society.start_sides[&foe],
        SideId(2),
        "the first side stays"
    );
    close(&mut s, &mut st, &mut data);
    assert_eq!(
        data.captives.get(&foe),
        Some(&held),
        "the end of the scene keeps him a captive"
    );
}

#[test]
fn one_released_elsewhere_comes_back_free() {
    let (mut st, mut data) = world();
    let mut s = scene("released-elsewhere");
    let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
    let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
    begin(&mut s, &mut st, &mut data);
    assert!(crate::fight::open_fight(&mut s));
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(foe)
        .or_default()
        .insert(FightStatus::Surrendered);
    let reg = crate::registry::standard();
    for act in [ActionId::CaptiveAccept, ActionId::CaptiveBind] {
        assert!(
            reg.apply(&mut s, boss, &Intent::new(act, Target::Actor(foe)))
                .unwrap()
                .done
        );
    }
    walk_out(&mut s, &mut data, foe);
    assert!(
        data.captives[&foe].is_bound(),
        "his captivity goes with him"
    );
    data.captives.remove(&foe);
    come_back(&mut s, &data, 3, &[]);
    assert!(!s.actors[&foe].bound);
    assert!(!s
        .fight
        .as_ref()
        .unwrap()
        .has_status(foe, FightStatus::Captive));
    close(&mut s, &mut st, &mut data);
    assert!(
        !data.captives.contains_key(&foe),
        "the scene does not write the old captivity back"
    );
}

/// The dead, wounded, fled and captured of a side.
fn counts(s: &Scene, side: u64) -> [u32; 4] {
    tally(s).sides[&SideId(side)]
}

#[test]
fn who_left_the_scene_is_counted_as_he_left_it() {
    let (mut st, mut data) = world();
    let mut s = scene("leavers");
    let stays = add_side(&mut s, 1, 5.0, 5.0, 1);
    let hurt_one = add_side(&mut s, 3, 5.6, 5.0, 2);
    let whole = add_side(&mut s, 4, 6.0, 5.0, 3);
    begin(&mut s, &mut st, &mut data);
    assert!(crate::fight::open_fight(&mut s));
    hurt(&mut s, hurt_one, 9_001);
    crate::fight::leave(&mut s, &[hurt_one]);
    walk_out(&mut s, &mut data, hurt_one);
    assert_eq!(
        counts(&s, 2),
        [0, 1, 1, 0],
        "wounded, and he fled a live fight"
    );
    // sides 1 and 3 still fight: whoever leaves now flees too, unhurt
    crate::fight::leave(&mut s, &[whole]);
    walk_out(&mut s, &mut data, whole);
    assert_eq!(counts(&s, 3), [0, 0, 1, 0]);
    assert!(!s.fight_live());
    // the last one leaves a fight that is over
    crate::fight::leave(&mut s, &[stays]);
    walk_out(&mut s, &mut data, stays);
    assert_eq!(counts(&s, 1), [0; 4]);
    close(&mut s, &mut st, &mut data);
    assert_eq!(data.engagements.last().unwrap().sides, tally(&s).sides);
    // back in the scene he has not fled any more; his wound of it stays
    come_back(&mut s, &data, 3, &[]);
    assert_eq!(counts(&s, 2), [0, 1, 0, 0]);
}

/// Both sides walk out in one moment: each of them left a live fight, whoever is named first.
#[test]
fn those_who_leave_a_fight_in_one_moment_all_fled_it() {
    for turned in [false, true] {
        let (mut st, mut data) = world();
        let mut s = scene("leave-together");
        let mut who = [
            add_side(&mut s, 1, 5.0, 5.0, 1),
            add_side(&mut s, 3, 5.6, 5.0, 2),
        ];
        begin(&mut s, &mut st, &mut data);
        assert!(crate::fight::open_fight(&mut s));
        if turned {
            who.reverse();
        }
        crate::fight::leave(&mut s, &who);
        for a in who {
            walk_out(&mut s, &mut data, a);
        }
        assert_eq!((counts(&s, 1), counts(&s, 2)), ([0, 0, 1, 0], [0, 0, 1, 0]));
    }
}

#[test]
fn a_returner_counts_as_wounded_only_for_wounds_of_this_scene() {
    let (mut st, mut data) = world();
    let mut s = scene("wounds-return");
    add_side(&mut s, 1, 5.0, 5.0, 1);
    let here = add_side(&mut s, 3, 5.6, 5.0, 2);
    let there = add_side(&mut s, 4, 6.0, 5.0, 3);
    begin(&mut s, &mut st, &mut data);
    // wounded in the scene, and back without that wound
    hurt(&mut s, here, 9_001);
    walk_out(&mut s, &mut data, here);
    come_back(&mut s, &data, 3, &[1]);
    // left whole and was wounded elsewhere
    walk_out(&mut s, &mut data, there);
    come_back(&mut s, &data, 4, &[1]);
    let t = tally(&s);
    assert_eq!(t.sides[&SideId(2)][1], 1, "wounded here");
    assert_eq!(t.sides[&SideId(3)][1], 0, "wounded elsewhere");
    hurt(&mut s, there, 9_002);
    assert_eq!(
        tally(&s).sides[&SideId(3)][1],
        1,
        "a wound gained after the return counts"
    );
}

fn forced(who: ActorId, verb: &str) -> FightEvent {
    FightEvent {
        code: we_contracts::actions::CodeKey::new("forced").unwrap(),
        actor: Some(who),
        target: None,
        forced: true,
        part: None,
        sound: None,
        moment: 0,
        data: SimpleValue::new(serde_json::json!({ "verb": verb })).unwrap(),
    }
}

/// Review pass 4: a holder whose flight the fight refuses gets a failure row of his own, not a
/// gap; nobody gets one for a flight that was not refused.
#[test]
fn a_refused_flight_of_a_holder_is_a_failure_row() {
    let mut s = scene("refused_flight");
    let holder = add_side(&mut s, 1, 5.0, 5.0, 1);
    let free = add_side(&mut s, 2, 5.0, 7.0, 1);
    let striker = add_side(&mut s, 3, 7.0, 5.0, 2);
    s.society.holding.insert(holder, true);
    s.society.holding.insert(striker, true);
    let mut m = Moves::new();
    for (a, key) in [(holder, "flee"), (free, "flee"), (striker, "strike")] {
        m.insert(
            a,
            MoveRec {
                fight: Some(key.into()),
                ..Default::default()
            },
        );
    }
    assert!(
        refused_flights(&s, &m, &[]).is_empty(),
        "no fight, no fight move to refuse"
    );
    assert!(crate::fight::open_fight(&mut s));

    let rows = refused_flights(&s, &m, &[]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].actor, Some(holder));
    assert!(
        matches!(&rows[0].kind, SceneEventKind::Fight { code, forced: false, .. } if code == HOLDS_GROUND),
        "{rows:?}"
    );
    assert!(!rows[0].public, "the others see only that he stands");
    assert!(
        !crate::fight::fight_moves(&s, &m).contains_key(&holder),
        "the row is for the move the fight drops"
    );
    assert!(s.diag.is_empty(), "{:?}", s.diag);

    // the fight's own panic made him run: his flight was not refused; a push refuses it still
    assert!(refused_flights(&s, &m, &[forced(holder, "flee")]).is_empty());
    assert_eq!(
        refused_flights(&s, &m, &[forced(free, "flee"), forced(holder, "pushed")]).len(),
        1
    );
    // a holder in panic flees by his own move
    s.actor_mut(holder).unwrap().fear = FearState::Panic;
    assert!(refused_flights(&s, &m, &[]).is_empty());
    assert!(crate::fight::fight_moves(&s, &m).contains_key(&holder));
}
