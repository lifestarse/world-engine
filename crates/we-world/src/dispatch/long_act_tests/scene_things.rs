//! Tests of things that change hands, place or state in or outside a scene that has copies of them, and of the made records of acts.

use super::*;

/// A scene of two with free hands but for a knife in the hand of `p[who]`, which the scene has a
/// copy of; the knife and a place next to that of the scene.
pub(super) fn knife_scene(
    who: usize,
) -> (
    Engine<MemStore>,
    [ControllerId; 2],
    [PersonId; 2],
    SceneId,
    we_core::id::ItemId,
    PlaceId,
) {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemSize, PersonSlot};
    let (mut e, c, p, id) = scene(63);
    empty_hands(&mut e, p);
    let holder = ActorId::Person(p[who]);
    let hand = ItemAt::Person {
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
        hand,
        None,
    );
    let mut run = e.scenes.remove(&id).unwrap();
    for a in p.map(ActorId::Person) {
        run.scene.actors.get_mut(&a).unwrap().hands.fill(None);
    }
    e.load_gear(&mut run.scene, holder);
    assert_eq!(run.scene.items[&knife].holder, Some(holder));
    let here = run.scene.place;
    e.scenes.insert(id, run);
    let away = {
        let (g, _) = e.place_of(p[0]).unwrap();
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
    (e, c, p, id, knife, away)
}

/// A heavy thing in both hands that the scene has on the ground: the hand slots of the one who
/// dropped it are free and name it no more (s11 8.4), and he walks without its weight.
#[test]
pub(super) fn a_two_handed_thing_dropped_in_a_scene_frees_both_hands() {
    let (mut e, _, p, id, thing, _) = knife_scene(1);
    let it = e.st.items.get_mut(thing).unwrap();
    (it.grips, it.mass_kg) = (2, 30.0);
    let acts = Arc::clone(&e.acts);
    let hands = |f: &we_acts::Facts| -> Vec<SlotUse> {
        f.grasp_slots()
            .into_iter()
            .filter(|s| s.kind.is_hand())
            .map(|s| s.state)
            .collect()
    };
    let key = TargetRef::Item(thing);
    let loaded = e.own_facts(p[1], &acts.catalog, None);
    assert_eq!(hands(&loaded), vec![SlotUse::Holds(key.clone()); 2]);
    assert_eq!(loaded.body.free_hands, 0);

    e.scenes
        .get_mut(&id)
        .unwrap()
        .scene
        .items
        .get_mut(&thing)
        .unwrap()
        .holder = None;
    let dropped = e.own_facts(p[1], &acts.catalog, None);
    assert!(!dropped.entities.contains_key(&key));
    assert_eq!(hands(&dropped), vec![SlotUse::Free; 2]);
    assert_eq!(dropped.body.free_hands, 2);
    let speeds = (loaded.speed().unwrap(), dropped.speed().unwrap());
    assert!(speeds.1 > speeds.0, "{speeds:?}");
}

/// `p[1]` is out of the cast; the scene keeps its copies of the things, as when one leaves it.
pub(super) fn out_of_cast(e: &mut Engine<MemStore>, p: [PersonId; 2], id: SceneId) {
    let run = e.scenes.get_mut(&id).unwrap();
    run.scene.actors.remove(&ActorId::Person(p[1])).unwrap();
    e.st.people.get_mut(p[1]).unwrap().scene_held = None;
}

/// The free act `class` of the controller on a thing.
pub(super) fn on_thing(
    e: &mut Engine<MemStore>,
    c: ControllerId,
    class: &str,
    item: we_core::id::ItemId,
) -> Frame {
    let h = we_contracts::control::Handle(e.sessions.get_mut(&c).unwrap().handle(HKey::Item(item)));
    let roles = [(Role::Patient, EntityRef::Thing(h))].into_iter().collect();
    Frame {
        class: ClassId::new(class).unwrap(),
        roles,
        amount: None,
        topic: None,
        due_days: None,
    }
}

/// A `grasp` from inside the scene is refused for want of reach and leaves the thing where it is.
pub(super) fn grasp_is_out_of_reach(
    e: &mut Engine<MemStore>,
    c: ControllerId,
    who: PersonId,
    id: SceneId,
    item: we_core::id::ItemId,
) {
    let grasp = on_thing(e, c, "grasp", item);
    let at = e.st.items.get(item).unwrap().at.clone();
    let run = e.scenes.remove(&id).unwrap();
    let done = e.dispatch_free_in(c, who, &grasp, Some(&run), None).done;
    e.scenes.insert(id, run);
    assert!(!done, "taken from {at:?}");
    let refused =
        e.st.acts
            .log
            .last()
            .unwrap()
            .refusal
            .as_ref()
            .map(|r| r.reason);
    assert_eq!(
        refused,
        Some(we_contracts::scales::RefuseReason::ThingNoReach)
    );
    assert_eq!(e.st.items.get(item).unwrap().at, at);
}

/// One who is not in the scene takes a thing off its floor in the daily mode and goes away: it is
/// gone from the scene, and nobody there reaches it any more.
#[test]
pub(super) fn a_thing_an_outsider_carried_off_is_out_of_reach_of_the_scene() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{PersonSlot, PlaceSlot};
    let (mut e, c, p, id, knife, away) = knife_scene(0);
    let b = ActorId::Person(p[1]);
    let floor = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: e.scenes[&id].scene.place,
        pos: None,
    };
    let now = e.st.now;
    let laid = [Effect::ItemMoved {
        item: knife,
        to: floor,
    }];
    e.with_open_gear(|e| e.apply_act_contract(&laid, false, now, "t.contract"));
    assert_eq!(
        e.scenes[&id].scene.items[&knife].holder, None,
        "on the floor of the scene"
    );
    out_of_cast(&mut e, p, id);
    let grasp = on_thing(&mut e, c[1], "grasp", knife);
    assert!(
        e.dispatch_free(c[1], p[1], &grasp, None).done,
        "gaps {:?}",
        e.st.gaps
    );
    let theirs = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: b,
    };
    assert_eq!(e.st.items.get(knife).unwrap().at, theirs);
    assert!(
        !e.scenes[&id].scene.items.contains_key(&knife),
        "the scene has it no more"
    );
    assert!(crate::engine::put(&mut e.st, b, away));
    grasp_is_out_of_reach(&mut e, c[0], p[0], id, knife);
}

/// One who left the scene with a thing, laid it down elsewhere in the daily mode and came back
/// does not have it in his hand again.
#[test]
pub(super) fn a_thing_laid_down_elsewhere_does_not_come_back_with_its_bearer() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PlaceSlot;
    let (mut e, c, p, id, knife, away) = knife_scene(1);
    let b = ActorId::Person(p[1]);
    out_of_cast(&mut e, p, id);
    assert!(crate::engine::put(&mut e.st, b, away));
    let release = on_thing(&mut e, c[1], "release", knife);
    assert!(
        e.dispatch_free(c[1], p[1], &release, None).done,
        "gaps {:?}",
        e.st.gaps
    );
    let there = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: away,
        pos: None,
    };
    assert_eq!(e.st.items.get(knife).unwrap().at, there);
    e.admit(id, p[1]).unwrap();
    assert!(!e.scenes[&id].scene.actors[&b].holds(knife));
    grasp_is_out_of_reach(&mut e, c[1], p[1], id, knife);
}

/// One who left the scene `id` is alone in a second one at `place`, with what he has on him.
pub(super) fn second_scene(
    e: &mut Engine<MemStore>,
    p: [PersonId; 2],
    id: SceneId,
    place: PlaceId,
) -> SceneId {
    let b = ActorId::Person(p[1]);
    out_of_cast(e, p, id);
    assert!(crate::engine::put(&mut e.st, b, place));
    let role = CastRole {
        actor: b,
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    };
    let spec = SceneSpec {
        key: SceneKey::new("t.elsewhere").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(20),
        cast: vec![role],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    };
    e.open_scene(spec).unwrap()
}

/// The same when he laid it down in another scene, by a free act there or by an effect of its
/// links (put, throw), at a moment or at the end of that scene: the first scene is brought in step.
#[test]
pub(super) fn a_thing_laid_down_in_another_scene_does_not_come_back_with_its_bearer() {
    use crate::control::{MenuKind, Pending};
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PlaceSlot;
    for way in ["free act", "link at a moment", "link at the end"] {
        let (mut e, c, p, id, knife, away) = knife_scene(1);
        let b = ActorId::Person(p[1]);
        let other = second_scene(&mut e, p, id, away);
        assert!(e.scenes[&other].scene.actors[&b].holds(knife));
        assert_eq!(
            e.scenes[&id].scene.items[&knife].holder,
            Some(b),
            "the first scene keeps its copy"
        );
        let there = ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: away,
            pos: None,
        };
        let kind = if way == "free act" {
            MenuKind::Free {
                frame: on_thing(&mut e, c[1], "release", knife),
            }
        } else {
            let put = Effect::ItemMoved {
                item: knife,
                to: there.clone(),
            };
            // As the links do it (`put`): the scene's own copy leaves the hand with the effect.
            let s = &mut e.scenes.get_mut(&other).unwrap().scene;
            let feet = s.pos(b);
            for h in s.actors.get_mut(&b).unwrap().hands.iter_mut() {
                if *h == Some(knife) {
                    *h = None;
                }
            }
            let x = s.items.get_mut(&knife).unwrap();
            (x.holder, x.slot, x.at) = (None, None, feet);
            s.effects.push(put);
            MenuKind::Wait
        };
        if way != "link at the end" {
            e.sessions.get_mut(&c[1]).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
            e.settle().unwrap();
            assert_eq!(
                e.st.items.get(knife).unwrap().at,
                there,
                "{way}: gaps {:?}",
                e.st.gaps
            );
            assert!(
                !e.scenes[&id].scene.items.contains_key(&knife),
                "{way}: the first scene has it no more"
            );
        }
        e.close_scene(other, "t.end", None).unwrap();
        assert_eq!(
            e.st.items.get(knife).unwrap().at,
            there,
            "{way}: gaps {:?}",
            e.st.gaps
        );
        assert!(!e.scenes[&id].scene.items.contains_key(&knife), "{way}");
        e.admit(id, p[1]).unwrap();
        assert!(!e.scenes[&id].scene.actors[&b].holds(knife), "{way}");
        grasp_is_out_of_reach(&mut e, c[1], p[1], id, knife);
    }
}

/// A thing wrested from one or dropped by him in a scene is no longer his to act on, though the
/// record still names him: neither in that scene, nor elsewhere once he left it, in the daily mode
/// or in a second scene. It stays with the one who has it now, or on the floor; unless the one who has it
/// now is within arm's reach (s11 3.3, the next test).
#[test]
pub(super) fn one_who_lost_a_thing_in_a_scene_cannot_lay_it_down() {
    use crate::control::{MenuKind, Pending};
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PersonSlot;
    use we_core::geo::Xy;
    for (wrested, from) in [
        (true, "the scene"),
        (true, "the daily mode"),
        (true, "a second scene"),
        (false, "the daily mode"),
        (false, "a second scene"),
    ] {
        let case = format!("wrested {wrested}, from {from}");
        let (mut e, c, p, id, knife, away) = knife_scene(1);
        let [a, b] = p.map(ActorId::Person);
        let decide = |e: &mut Engine<MemStore>, c: ControllerId, kind: MenuKind| {
            e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
        };
        if wrested {
            // What the fight link leaves of a wrest: the scene's copy and the hands there.
            let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
            scene.items.get_mut(&knife).unwrap().holder = Some(a);
            for (who, x, has) in [(a, 6.0, Some(knife)), (b, 1.0, None)] {
                let actor = scene.actors.get_mut(&who).unwrap();
                actor.hands[0] = has;
                actor.hands[1] = None;
                actor.pos = Some(Xy::new(x, 1.0));
            }
        } else {
            decide(&mut e, c[0], MenuKind::Wait);
            decide(
                &mut e,
                c[1],
                MenuKind::Link {
                    action: we_links::ActionId::Drop,
                    target: we_links::Target::Item(knife),
                },
            );
            e.settle().unwrap();
        }
        let has = wrested.then_some(a);
        assert_eq!(e.scenes[&id].scene.items[&knife].holder, has, "{case}");
        let recorded = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: b,
        };
        assert_eq!(
            e.st.items.get(knife).unwrap().at,
            recorded,
            "{case}: the links leave the record alone"
        );
        let cat = Arc::clone(&e.acts);
        let facts = e.own_facts(p[1], &cat.catalog, None);
        assert!(
            !facts.entities.contains_key(&TargetRef::Item(knife)),
            "{case}"
        );
        assert_eq!(facts.body.free_hands, 2, "{case}");
        let release = on_thing(&mut e, c[1], "release", knife);
        match from {
            "the scene" => {
                decide(&mut e, c[0], MenuKind::Wait);
                decide(&mut e, c[1], MenuKind::Free { frame: release });
                e.settle().unwrap();
            }
            "the daily mode" => {
                out_of_cast(&mut e, p, id);
                assert!(crate::engine::put(&mut e.st, b, away));
                assert!(!e.dispatch_free(c[1], p[1], &release, None).done, "{case}");
            }
            _ => {
                second_scene(&mut e, p, id, away);
                decide(&mut e, c[1], MenuKind::Free { frame: release });
                e.settle().unwrap();
            }
        }
        let last = e.st.acts.log.last().unwrap();
        assert_eq!(last.actor, b, "{case}");
        let why = last.refusal.as_ref().map(|r| r.reason);
        assert_eq!(
            why,
            Some(we_contracts::scales::RefuseReason::ThingNotHeld),
            "{case}"
        );
        assert_eq!(e.st.items.get(knife).unwrap().at, recorded, "{case}");
        let scene = &e.scenes[&id].scene;
        assert_eq!(
            scene.items.get(&knife).map(|x| x.holder),
            Some(has),
            "{case}: it stays where the scene has it"
        );
        assert_eq!(scene.actors[&a].holds(knife), wrested, "{case}");
    }
}

/// A thing in the hand of somebody within arm's reach can be grasped (s11 3.3: held, or in reach and
/// grabbable), so the one it was wrested from can lay it down out of that hand: it is on the floor of
/// the scene, in the record and in the scene's copy, and the hand is empty.
#[test]
pub(super) fn one_who_lost_a_thing_lays_it_down_out_of_a_hand_in_reach() {
    use crate::control::{MenuKind, Pending};
    use we_contracts::items::ItemAt;
    use we_contracts::scales::PlaceSlot;
    use we_core::geo::Xy;
    let (mut e, c, p, id, knife, _) = knife_scene(1);
    let [a, b] = p.map(ActorId::Person);
    let here = {
        let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
        scene.items.get_mut(&knife).unwrap().holder = Some(a);
        for (who, x, has) in [(a, 6.0, Some(knife)), (b, 6.5, None)] {
            let actor = scene.actors.get_mut(&who).unwrap();
            actor.hands[0] = has;
            actor.hands[1] = None;
            actor.pos = Some(Xy::new(x, 1.0));
        }
        scene.place
    };
    let release = on_thing(&mut e, c[1], "release", knife);
    for (who, kind) in [
        (c[0], MenuKind::Wait),
        (c[1], MenuKind::Free { frame: release }),
    ] {
        e.sessions.get_mut(&who).unwrap().pending = Some(Pending {
            kind,
            say: None,
            to: None,
        });
    }
    e.settle().unwrap();
    let last = e.st.acts.log.last().unwrap();
    assert_eq!((last.actor, last.ok, &last.refusal), (b, true, &None));
    let at = &e.st.items.get(knife).unwrap().at;
    assert!(
        matches!(at, ItemAt::Place { slot: PlaceSlot::Place, holder, .. } if *holder == here),
        "{at:?}"
    );
    let scene = &e.scenes[&id].scene;
    assert_eq!(scene.items[&knife].holder, None);
    assert!(!scene.actors[&a].holds(knife) && !scene.actors[&b].holds(knife));
}

/// One who left the scene where a thing was wrested from him or dropped by him does not bring it
/// along, though the record still names him: not into a second scene, and not back into the first,
/// where it stays with the one who has it, or on the floor.
#[test]
pub(super) fn one_who_lost_a_thing_in_a_scene_does_not_bring_it_along() {
    for wrested in [true, false] {
        for back in [false, true] {
            let case = format!("wrested {wrested}, back {back}");
            let (mut e, _, p, id, knife, away) = knife_scene(1);
            let [a, b] = p.map(ActorId::Person);
            let has = wrested.then_some(a);
            // What the links leave of a wrest or a drop: the scene's copy and the hands there.
            let scene = &mut e.scenes.get_mut(&id).unwrap().scene;
            scene.items.get_mut(&knife).unwrap().holder = has;
            scene.actors.get_mut(&a).unwrap().hands[0] = has.map(|_| knife);
            let now_in = if back {
                out_of_cast(&mut e, p, id);
                e.admit(id, p[1]).unwrap();
                id
            } else {
                let other = second_scene(&mut e, p, id, away);
                assert!(!e.scenes[&other].scene.items.contains_key(&knife), "{case}");
                other
            };
            assert!(!e.scenes[&now_in].scene.actors[&b].holds(knife), "{case}");
            assert_eq!(
                e.st.items.get(knife).unwrap().at.holder_actor(),
                Some(b),
                "{case}: the record"
            );
            let first = &e.scenes[&id].scene;
            assert_eq!(first.items[&knife].holder, has, "{case}");
            assert_eq!(first.actors[&a].holds(knife), wrested, "{case}");
        }
    }
}

/// A long act broken off by the end of its scene can still change a thing another open scene has a
/// copy of: the mishap of a failed one stands (s11 3.10), and that scene sees it.
#[test]
pub(super) fn a_long_act_broken_off_by_the_end_of_its_scene_reaches_the_other_scenes() {
    use we_contracts::scales::{FrameSource, ItemState};
    let (mut e, _, p, id, knife, away) = knife_scene(1);
    let b = ActorId::Person(p[1]);
    let other = second_scene(&mut e, p, id, away);
    let frame = ActFrame {
        cls: ClassId::new("sweep").unwrap(),
        lemma: None,
        roles: BTreeMap::new(),
        unbound: vec![],
        source: FrameSource::Free,
    };
    let plan = we_acts::Plan {
        frame,
        steps: vec![],
    };
    let breaks = we_acts::ActEffect::StateChange {
        entity: TargetRef::Item(knife),
        from: None,
        to: StateKey::new("apart").unwrap(),
    };
    let now = e.st.now;
    let pid = e.st.acts.start_process(
        &mut e.st.ids,
        b,
        plan,
        90.0,
        Some(away),
        vec![breaks],
        FamilyId::core(),
        we_contracts::simple::SimpleValue::NULL,
        now,
    );
    let run = e.st.acts.processes.get_mut(&pid).unwrap();
    run.done_s = 1.0;
    run.degree = Some(we_core::scale::Degree::Fumble);
    assert_eq!(e.scenes[&id].scene.items[&knife].state, ItemState::Whole);
    e.close_scene(other, "t.end", None).unwrap();
    assert_eq!(going(&e, p[1]), 0);
    assert_eq!(
        e.st.items.get(knife).unwrap().state,
        ItemState::Broken,
        "gaps {:?}",
        e.st.gaps
    );
    assert_eq!(e.scenes[&id].scene.items[&knife].state, ItemState::Broken);
}

/// How many distinct gaps of a code the world state has seen.
pub(super) fn gaps(e: &Engine<MemStore>, code: &str) -> usize {
    e.st.gaps.seen().filter(|(c, _)| c.as_str() == code).count()
}

#[test]
pub(super) fn a_made_record_without_its_item_is_a_gap_and_leaves_the_store() {
    let (mut e, _, p, _) = scene(63);
    let by = ActorId::Person(p[0]);
    let place = e.st.whereabouts.place_of(by).unwrap();
    let kind = SpecKey::new("food.bread").unwrap();
    let rec = |n: u64| we_acts::system::MadeRec {
        by,
        key: we_acts::outcome::MadeKey { n, k: 0 },
        kind: kind.clone(),
        at: Some(place),
    };
    // Made with its item in the same contract: no gap.
    e.st.acts.made.push(rec(1));
    let item = Effect::ItemMade {
        spec: ThingSpec {
            spec: kind.clone(),
            kind: ItemKind::Food,
            mass_kg: 0.5,
            from: vec![],
            state: Default::default(),
        },
        by,
        at: place,
    };
    let now = e.st.now;
    let breads = |e: &Engine<MemStore>| e.st.items.iter().filter(|it| it.spec == kind).count();
    e.apply_act_contract(std::slice::from_ref(&item), false, now, "t.contract");
    assert_eq!(gaps(&e, "t.contract"), 0);
    assert_eq!(gaps(&e, "world.acts.made_lost"), 0);
    assert!(e.st.acts.made.is_empty());
    assert_eq!(breads(&e), 1, "the contract made the bread");
    // Staged on a material family: the residue makes the thing and the contract does not make
    // it again. No thing is lost, also when the contract has no ItemMade (reaped sheaves are
    // made of no thing with a mass).
    for contract in [&[item][..], &[]] {
        e.st.acts.made.push(rec(3));
        e.apply_act_contract(contract, true, now, "t.contract");
        assert_eq!(breads(&e), 1, "no second bread from the contract");
        assert_eq!(gaps(&e, "world.acts.made_lost"), 0);
        assert!(e.st.acts.made.is_empty());
    }
    // Made with no item (no mass known): a recorded gap, and the record does not pile up.
    e.st.acts.made.push(rec(2));
    e.apply_act_contract(&[], false, now, "t.contract");
    assert_eq!(gaps(&e, "world.acts.made_lost"), 1);
    assert!(e.st.acts.made.is_empty());
}

/// Two long acts end in one moment: the acts store has the made records of both before the first
/// is settled. The one whose residue makes its thing hides no loss of the other, whichever is first.
#[test]
pub(super) fn long_acts_that_end_together_settle_their_own_made_records() {
    use we_contracts::scales::FrameSource;
    for staged_first in [true, false] {
        let (mut e, _, p, _) = scene(63);
        let now = e.st.now;
        let mut reports = Vec::new();
        for (k, who) in p.into_iter().enumerate() {
            let by = ActorId::Person(who);
            let n = 900 + k as u64;
            let staged = (k == 0) == staged_first;
            let frame = ActFrame {
                cls: ClassId::new("sweep").unwrap(),
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: FrameSource::Free,
            };
            let plan = we_acts::Plan {
                frame,
                steps: vec![],
            };
            let pid = e.st.acts.start_process(
                &mut e.st.ids,
                by,
                plan,
                90.0,
                None,
                Vec::new(),
                FamilyId::core(),
                we_contracts::simple::SimpleValue::NULL,
                now,
            );
            let run = e.st.acts.processes.get_mut(&pid).unwrap();
            (run.n, run.state) = (n, ProcState::Done);
            if staged {
                e.acts_ext.staged_procs.insert(pid);
            }
            e.st.acts.made.push(we_acts::system::MadeRec {
                by,
                key: we_acts::outcome::MadeKey { n, k: 0 },
                kind: SpecKey::new(if staged { "sheaves" } else { "mixture" }).unwrap(),
                at: None,
            });
            reports.push(ProcessReport {
                id: pid,
                actor: by,
                state: ProcState::Done,
                refused: None,
                feel: we_contracts::scales::Feel::Done,
                effects: Vec::new(),
                contract: Vec::new(),
                events: Vec::new(),
                noticed: Vec::new(),
            });
        }
        for rep in &reports {
            e.settle_long_act(rep, None, now, "t.contract");
        }
        let lost: Vec<&str> =
            e.st.gaps
                .seen()
                .filter(|(c, _)| c.as_str() == "world.acts.made_lost")
                .filter_map(|(_, s)| s)
                .collect();
        assert!(
            matches!(lost[..], [one] if one.contains("made mixture")),
            "staged first {staged_first}: {lost:?}"
        );
        assert!(e.st.acts.made.is_empty());
    }
}
