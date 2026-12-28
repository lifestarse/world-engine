//! Tests of what a long act leaves when it ends or is broken off, of its re-check, and of which things are in reach in a scene.

use super::*;

/// Who left each stored trace with this key, one entry per record.
pub(super) fn left_by(e: &Engine<MemStore>, key: &TraceKey) -> Vec<ActorId> {
    e.st.acts
        .traces
        .by_place
        .values()
        .flatten()
        .filter(|t| t.key == *key)
        .map(|t| t.by)
        .collect()
}

#[test]
pub(super) fn a_finished_long_act_leaves_each_trace_once() {
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let key = TraceKey::new("sweepings").unwrap();
    let pid = defer_trace(&mut e, p[1], &key);
    // All the work is done but the end: the next moment finishes the act.
    let run = e.st.acts.processes.get_mut(&pid).unwrap();
    run.done_s = run.need_s;
    assert!(
        left_by(&e, &key).is_empty(),
        "the trace waits for the end of the act"
    );
    go_on(&mut e, c);
    assert_eq!(ends(&e, p[1]), vec!["done".to_string()]);
    assert_eq!(left_by(&e, &key), vec![ActorId::Person(p[1])]);
}

#[test]
pub(super) fn a_broken_off_long_act_leaves_each_trace_once() {
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let key = TraceKey::new("sweepings").unwrap();
    let pid = defer_trace(&mut e, p[1], &key);
    // Some work done on a failed roll: the trace of the mishap stands when he stops (s11 3.10).
    let run = e.st.acts.processes.get_mut(&pid).unwrap();
    run.done_s = 1.0;
    run.degree = Some(we_core::scale::Degree::Fumble);
    let (me, now) = (ActorId::Person(p[1]), e.st.now);
    assert_eq!(e.interrupt_acts_of(me, None, now), 1);
    assert_eq!(going(&e, p[1]), 0);
    assert_eq!(left_by(&e, &key), vec![me]);
}

/// A cut loaf on the ground where `p` stands; his going long act will leave it cooked and mark
/// his craft (no mark yet).
pub(super) fn defer_cooking(
    e: &mut Engine<MemStore>,
    p: PersonId,
) -> (we_core::id::ItemId, ProcessId) {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PlaceSlot};
    let me = ActorId::Person(p);
    let holder = e.st.whereabouts.place_of(me).unwrap();
    let loaf = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("bread").unwrap(),
        0.8,
        ItemSize::Small,
        ItemAt::Place {
            slot: PlaceSlot::Place,
            holder,
            pos: None,
        },
        None,
    );
    let id = TargetRef::Item(loaf);
    let cut = StateKey::new("cut").unwrap();
    e.st.entity_states.insert(id.clone(), cut.clone());
    e.st.people.get_mut(p).unwrap().mind.marks.clear();
    let pid = e.going_acts(me)[0];
    let run = e.st.acts.processes.get_mut(&pid).unwrap();
    run.plan
        .frame
        .roles
        .insert(Role::Instrument, RoleFill::Entity(id.clone()));
    run.effects.extend([
        we_acts::ActEffect::StateChange {
            entity: id,
            from: Some(cut),
            to: StateKey::new("cooked").unwrap(),
        },
        we_acts::ActEffect::SkillUsed {
            who: me,
            skill: we_core::scale::SkillId::CRAFT,
        },
    ]);
    (loaf, pid)
}

/// Two late products of one thing: the first uses it up, the second has nothing left to be made of.
#[test]
pub(super) fn one_thing_makes_one_late_product() {
    use we_contracts::effect::{Effect, ThingSpec};
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, ItemState, PlaceSlot};
    let (mut e, _, p, _) = scene(96);
    let by = ActorId::Person(p[1]);
    let at = e.st.whereabouts.place_of(by).unwrap();
    let floor = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: at,
        pos: None,
    };
    let flour = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("flour").unwrap(),
        0.4,
        ItemSize::Small,
        floor,
        None,
    );
    let count = |e: &Engine<MemStore>| {
        e.st.items
            .iter()
            .filter(|it| it.spec.as_str() == "mixture")
            .count()
    };
    let before = count(&e);
    let made = || {
        let spec = ThingSpec {
            spec: SpecKey::new("mixture").unwrap(),
            kind: ItemKind::Misc,
            mass_kg: 0.4,
            from: vec![flour],
            state: ItemState::Whole,
        };
        [Effect::ItemMade { spec, by, at }]
    };
    let now = e.st.now;
    for _ in 0..2 {
        e.apply_late_contract(&made(), false, now, "t.contract");
    }
    assert!(e.st.items.get(flour).is_none());
    assert_eq!(count(&e), before + 1, "gaps {:?}", e.st.gaps);
    let late =
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == "world.acts.late")
            .count();
    assert_eq!(late, 1, "{:?}", e.st.gaps);
    assert!(
        !e.st.gaps.seen().any(|(c, _)| c.as_str() == "t.contract"),
        "{:?}",
        e.st.gaps
    );
}

/// Ends the going act of p1: finished at the next moment, or broken off after some work.
pub(super) fn end_act(
    e: &mut Engine<MemStore>,
    c: [ControllerId; 2],
    p: [PersonId; 2],
    pid: ProcessId,
    finish: bool,
) {
    let run = e.st.acts.processes.get_mut(&pid).unwrap();
    if finish {
        run.done_s = run.need_s;
        go_on(e, c);
    } else {
        run.done_s = 1.0;
        let now = e.st.now;
        assert_eq!(e.interrupt_acts_of(ActorId::Person(p[1]), None, now), 1);
    }
    assert_eq!(going(e, p[1]), 0);
}

/// The open state of an entity, as text.
pub(super) fn state_of(e: &Engine<MemStore>, id: TargetRef) -> Option<&str> {
    e.st.entity_states.get(&id).map(|k| k.as_str())
}

/// The rest of the contract was applied: the skill mark and the state of p1 himself (swept).
pub(super) fn rest_applied(e: &Engine<MemStore>, p: PersonId, finish: bool) {
    assert_eq!(
        gaps(e, "world.acts.process") + gaps(e, "world.acts.interrupt"),
        0,
        "{:?}",
        e.st.gaps
    );
    assert!(e
        .st
        .people
        .get(p)
        .unwrap()
        .mind
        .marks
        .contains(&we_core::scale::SkillId::CRAFT));
    let left = if finish { "clean" } else { "half" };
    assert_eq!(
        state_of(e, TargetRef::Actor(ActorId::Person(p))),
        Some(left)
    );
}

#[test]
pub(super) fn a_long_act_whose_thing_is_gone_loses_only_that_change() {
    for finish in [true, false] {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let (loaf, pid) = defer_cooking(&mut e, p[1]);
        // Another ate it meanwhile.
        e.st.remove_item(loaf);
        end_act(&mut e, c, p, pid, finish);
        rest_applied(&e, p[1], finish);
        assert_eq!(state_of(&e, TargetRef::Item(loaf)), None);
        assert_eq!(
            gaps(&e, "world.acts.late"),
            1,
            "the lost change is reported: {:?}",
            e.st.gaps
        );
    }
}

#[test]
pub(super) fn a_long_act_whose_thing_was_changed_by_another_is_applied() {
    for finish in [true, false] {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let (loaf, pid) = defer_cooking(&mut e, p[1]);
        // Another coated it meanwhile: it is no longer in the state the act found it in.
        let id = TargetRef::Item(loaf);
        e.st.entity_states
            .insert(id.clone(), StateKey::new("coated").unwrap());
        end_act(&mut e, c, p, pid, finish);
        rest_applied(&e, p[1], finish);
        assert_eq!(
            state_of(&e, id),
            Some(if finish { "cooked" } else { "half" })
        );
        assert_eq!(gaps(&e, "world.acts.late"), 0, "{:?}", e.st.gaps);
    }
}

/// The core `heat` step leaves the state `cooked` also at the end of a long act that only thaws,
/// or whose food engine has the word (staged): there the meat stays raw. Boiled on the core path
/// it is cooked.
#[test]
pub(super) fn only_a_long_act_that_cooks_leaves_food_cooked() {
    use we_acts_material::food::FoodLabel;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PlaceSlot};
    for (cls, staged, cooked) in [
        ("food.thaw", false, false),
        ("food.boil", true, false),
        ("food.boil", false, true),
    ] {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let me = ActorId::Person(p[1]);
        let floor = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: e.st.whereabouts.place_of(me).unwrap(),
            pos: None,
        };
        let meat = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Food,
            SpecKey::new("meat").unwrap(),
            0.5,
            ItemSize::Small,
            floor,
            None,
        );
        let id = TargetRef::Item(meat);
        let pid = e.going_acts(me)[0];
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.plan.frame.cls = ClassId::new(cls).unwrap();
        run.effects.push(we_acts::ActEffect::StateChange {
            entity: id.clone(),
            from: None,
            to: StateKey::new("cooked").unwrap(),
        });
        if staged {
            e.acts_ext.staged_procs.insert(pid);
        }
        end_act(&mut e, c, p, pid, true);
        assert_eq!(ends(&e, p[1]), ["done"], "{cls}, staged {staged}");
        assert_eq!(
            state_of(&e, id),
            cooked.then_some("cooked"),
            "{cls}, staged {staged}"
        );
        let food = e.food_of(e.st.items.get(meat).unwrap()).unwrap();
        assert_eq!(
            (food.has(FoodLabel::Raw), food.has(FoodLabel::Cooked)),
            (!cooked, cooked),
            "{cls}, staged {staged}: {food:?}"
        );
    }
}

/// A staged long meal whose loaf is gone is stopped by the re-check of the next moment. What the
/// food engine held for its end goes with it: nobody is fed by a loaf he did not eat.
#[test]
pub(super) fn a_staged_long_act_stopped_by_the_re_check_leaves_no_residue() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PersonSlot};
    let (mut e, c, p, _) = scene(63);
    let me = ActorId::Person(p[1]);
    // Free hands: whatever genesis put in them goes to the bag.
    let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let loaf = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("bread").unwrap(),
        0.8,
        ItemSize::Small,
        hand,
        Some(me),
    );
    // No role: the food engine takes what is in his hand.
    let eat = Intent {
        choice: Choice::Free(Frame {
            class: ClassId::new("food.eat").unwrap(),
            roles: BTreeMap::new(),
            amount: None,
            topic: None,
            due_days: None,
        }),
        ..Intent::wait()
    };
    start_with(&mut e, c, p, eat);
    let pid = e.going_acts(me)[0];
    assert!(
        e.acts_ext.staged_procs.contains(&pid),
        "staged: {:?}",
        e.st.gaps
    );
    assert_eq!(e.acts_ext.router.pending(), 1, "the meal waits for its end");
    let due = e.acts_ext.router.next_due().unwrap();
    assert!(due > clock_s(e.st.now));
    // Another took the loaf away.
    e.st.remove_item(loaf);
    go_on(&mut e, c);
    assert_eq!(ends(&e, p[1]), ["stopped"]);
    assert_eq!(
        e.acts_ext.router.pending(),
        0,
        "the held residue is dropped"
    );
    // Nothing lands when the meal would have been over: no row is applied, and none is left out
    // as late (a held row on the loaf that is gone would be such a gap).
    let fed = |e: &Engine<MemStore>| {
        let x = e.st.people.get(p[1]).unwrap();
        (
            x.body.as_ref().unwrap().needs.reserves.gut_kcal,
            x.mind.events.len(),
            e.st.items.iter().count(),
            gaps(e, "world.acts.late"),
        )
    };
    let before = fed(&e);
    e.st.now = due_instant(due);
    e.residue_due();
    assert_eq!(fed(&e), before);
}

/// The details of the distinct `world.acts.effect` gaps.
pub(super) fn effect_gaps(e: &Engine<MemStore>) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == "world.acts.effect")
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

/// What an act teaches has no contract variant: it is learned when the long act is done, not
/// when it starts and not when it is broken off.
#[test]
pub(super) fn a_finished_long_act_teaches_what_it_learned() {
    for finish in [true, false] {
        let (mut e, c, p, _) = scene(63);
        start(&mut e, c, p);
        let me = ActorId::Person(p[1]);
        let pid = e.going_acts(me)[0];
        let about = we_acts::outcome::KnowRef::Topic("song.harvest".into());
        let run = e.st.acts.processes.get_mut(&pid).unwrap();
        run.effects
            .push(we_acts::ActEffect::Learn { who: me, about });
        let fact = fact_key("song.harvest").unwrap();
        let knows = |e: &Engine<MemStore>| {
            e.st.knowledge
                .ever_learned(me, &fact, e.st.now.saturating_add(Span::hours(1)))
        };
        assert!(!knows(&e), "still at it");
        end_act(&mut e, c, p, pid, finish);
        assert_eq!(knows(&e), finish, "{:?}", e.st.gaps);
        assert_eq!(effect_gaps(&e), Vec::<String>::new());
    }
}

/// What no store takes at the end of a long act is a gap, not lost in silence. Sleep is one:
/// its time is over, so the person is not put to sleep for it again.
#[test]
pub(super) fn a_finished_long_act_records_the_effects_it_cannot_route() {
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let me = ActorId::Person(p[1]);
    let pid = e.going_acts(me)[0];
    e.st.acts.processes.get_mut(&pid).unwrap().effects.extend([
        we_acts::ActEffect::Need {
            who: me,
            need: we_acts::BodyNeed::Sleep,
            seconds: 600.0,
            source: None,
        },
        we_acts::ActEffect::Practice {
            who: me,
            topic: None,
            seconds: 600.0,
        },
    ]);
    let woke = e.st.people.get(p[1]).unwrap().ext.woke;
    end_act(&mut e, c, p, pid, true);
    assert_eq!(
        e.st.people.get(p[1]).unwrap().ext.woke,
        woke,
        "no second sleep"
    );
    let got = effect_gaps(&e);
    assert!(
        got.iter().any(|g| g.starts_with("sweep:need:sleep")),
        "{got:?}"
    );
    assert!(got.iter().any(|g| g == "sweep:practice"), "{got:?}");
}

/// The residue of a staged food act carries what was eaten, also when the act was long: the
/// generic need of its end is no gap. Without a staging it is one.
#[test]
pub(super) fn the_need_of_a_staged_long_meal_is_carried_by_its_residue() {
    let (mut e, c, p, _) = scene(63);
    start(&mut e, c, p);
    let me = ActorId::Person(p[1]);
    let pid = e.going_acts(me)[0];
    e.st.acts.processes.get_mut(&pid).unwrap().family = FamilyId::new("food").unwrap();
    let rep = ProcessReport {
        id: pid,
        actor: me,
        state: ProcState::Done,
        refused: None,
        feel: we_contracts::scales::Feel::Done,
        effects: vec![we_acts::ActEffect::Need {
            who: me,
            need: we_acts::BodyNeed::Food,
            seconds: 60.0,
            source: None,
        }],
        contract: Vec::new(),
        events: Vec::new(),
        noticed: Vec::new(),
    };
    let now = e.st.now;
    e.acts_ext.staged_procs.insert(pid);
    e.settle_long_act(&rep, None, now, "t.contract");
    assert_eq!(effect_gaps(&e), Vec::<String>::new());
    // The staging is forgotten with the end of the act.
    e.settle_long_act(&rep, None, now, "t.contract");
    assert_eq!(effect_gaps(&e), ["need:food"]);
}

/// Free hands: whatever the two carry goes to the bag.
pub(super) fn empty_hands(e: &mut Engine<MemStore>, p: [PersonId; 2]) {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PersonSlot;
    for holder in p.map(ActorId::Person) {
        let ids: Vec<_> = e.st.items.on(holder).iter().map(|it| it.id).collect();
        for i in ids {
            e.st.items.get_mut(i).unwrap().at = ItemAt::Person {
                slot: PersonSlot::Bag,
                holder,
            };
        }
    }
}

/// The re-check of a long `fetch` (s11 8.6): the act goes on while the thing lies at the place of
/// the scene and stops once it was carried off to another. (A `fetch` from another place does not
/// start in a scene, DECISIONS.md 54.)
#[test]
pub(super) fn a_long_fetch_stops_once_the_thing_is_carried_off() {
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PlaceSlot};
    for carried_off in [false, true] {
        let (mut e, c, p, id) = scene_of(63, 1);
        let me = ActorId::Person(p[1]);
        empty_hands(&mut e, p);
        let run = e.scenes.remove(&id).unwrap();
        let here = run.scene.place;
        let away = {
            let (g, _) = e.place_of(p[1]).unwrap();
            let l = g
                .graph
                .links
                .iter()
                .find(|l| l.a == here || l.b == here)
                .unwrap();
            if l.a == here {
                l.b
            } else {
                l.a
            }
        };
        let lying = |holder| ItemAt::Place {
            slot: PlaceSlot::Place,
            holder,
            pos: None,
        };
        let bread = SpecKey::new("bread").unwrap();
        let loaf = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Food,
            bread,
            0.5,
            ItemSize::Small,
            lying(here),
            None,
        );
        let s = e.sessions.get_mut(&c[1]).unwrap();
        let roles = [
            (
                Role::Patient,
                EntityRef::Thing(Handle(s.handle(HKey::Item(loaf)))),
            ),
            (
                Role::Source,
                EntityRef::Place(Handle(s.handle(HKey::Place(here)))),
            ),
        ];
        let fetch = Frame {
            class: ClassId::new("fetch").unwrap(),
            roles: roles.into_iter().collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        assert!(
            e.dispatch_free_in(c[1], p[1], &fetch, Some(&run), None)
                .going,
            "gaps {:?}",
            e.st.gaps
        );
        if carried_off {
            e.st.items.get_mut(loaf).unwrap().at = lying(away);
        }
        let now = e.st.now;
        let mut last = None;
        for _ in 0..10 {
            last = e.advance_acts(&run, now).pop().or(last);
        }
        assert!(e.going_acts(me).is_empty());
        let last = last.unwrap();
        let end = if carried_off {
            (ProcState::Stopped, Some(RefuseReason::ThingNoReach))
        } else {
            (ProcState::Done, None)
        };
        assert_eq!((last.state, last.refused.map(|r| r.reason)), end);
    }
}

/// The links drop and wrest things in the scene's copy only. A thing dropped there is in reach of
/// those who are there, wherever the one who dropped it stands or if he left; a wrested one is in
/// reach of the one who has it now.
#[test]
pub(super) fn a_thing_is_in_reach_where_the_scene_has_it() {
    use crate::control::{MenuKind, Pending};
    use we_contracts::control::Handle;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PersonSlot};
    use we_core::geo::Xy;
    let (mut e, c, p, id) = scene(63);
    let [a, b] = p.map(ActorId::Person);
    empty_hands(&mut e, p);
    let hand = |holder| ItemAt::Person {
        slot: PersonSlot::Hand,
        holder,
    };
    let spec = SpecKey::new("knife").unwrap();
    let knife = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Weapon,
        spec,
        0.3,
        ItemSize::Small,
        hand(a),
        None,
    );
    let mut run = e.scenes.remove(&id).unwrap();
    for (x, who) in [(6.0, a), (1.0, b)] {
        let actor = run.scene.actors.get_mut(&who).unwrap();
        actor.hands.fill(None);
        actor.pos = Some(Xy::new(x, 1.0));
    }
    e.load_gear(&mut run.scene, a);
    assert!(run.scene.actors[&a].holds(knife));
    let reach = |e: &Engine<MemStore>, run: &crate::scene::SceneRun, who: ActorId| {
        e.item_reach(
            who,
            e.st.items.get(knife).unwrap(),
            Some(run),
            Some(run.scene.place),
        )
    };
    assert!(
        reach(&e, &run, a) && !reach(&e, &run, b),
        "in the hand of one who stands far off"
    );
    // The other has wrested it from him; the record still names him.
    let wrested = run.scene.items.get_mut(&knife).unwrap();
    wrested.holder = Some(b);
    assert!(reach(&e, &run, b) && !reach(&e, &run, a));
    run.scene.items.get_mut(&knife).unwrap().holder = Some(a);
    e.scenes.insert(id, run);
    let drop = MenuKind::Link {
        action: we_links::ActionId::Drop,
        target: we_links::Target::Item(knife),
    };
    for (c, kind) in [(c[0], drop), (c[1], MenuKind::Wait)] {
        e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
            kind,
            say: None,
            to: None,
        });
    }
    e.settle().unwrap();
    let mut run = e.scenes.remove(&id).unwrap();
    assert_eq!(run.scene.items[&knife].holder, None, "dropped");
    run.scene.actors.get_mut(&a).unwrap().pos = Some(Xy::new(6.0, 1.0));
    run.scene.actors.get_mut(&b).unwrap().pos = Some(Xy::new(1.0, 1.0));
    let h = Handle(e.sessions.get_mut(&c[1]).unwrap().handle(HKey::Item(knife)));
    let roles = [(Role::Patient, EntityRef::Thing(h))].into_iter().collect();
    let grasp = Frame {
        class: ClassId::new("grasp").unwrap(),
        roles,
        amount: None,
        topic: None,
        due_days: None,
    };
    for left in [false, true] {
        if left {
            run.scene.actors.remove(&a);
        }
        // The record of a thing dropped by the link: still in his hand.
        e.st.items.get_mut(knife).unwrap().at = hand(a);
        assert!(
            e.dispatch_free_in(c[1], p[1], &grasp, Some(&run), None)
                .done,
            "left {left}: gaps {:?}",
            e.st.gaps
        );
        assert_eq!(e.st.items.get(knife).unwrap().at, hand(b), "left {left}");
    }
}
