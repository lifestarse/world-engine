//! Tests of free and long acts on things in a scene: how a failed act is told and how the scene copy of a thing follows its record.

use super::*;
use crate::control::{ControlMode, HKey, Pending};
use we_contracts::control::{EntityRef, Frame, Handle};
use we_contracts::effect::Effect;
use we_contracts::keys::{ClassId, ControllerId, SpecKey};
use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot, Role};
use we_core::geo::Xy;
use we_core::id::WorldSeed;
use we_core::record::MemStore;

struct Stage {
    e: Engine<MemStore>,
    c: [ControllerId; 2],
    a: [ActorId; 2],
    id: SceneId,
    cloak: ItemId,
    loaf: ItemId,
}

impl Stage {
    /// A daily scene of two controlled persons within arm's reach, with a step of `step_s`
    /// seconds; the first has a cloak and a loaf in his hands, the second has empty hands.
    fn new(step_s: i64) -> Stage {
        let mut g: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        g.persons = 4;
        let mut e = Engine::genesis(
            WorldSeed(63),
            &g,
            crate::config::EngineConfig::bare(),
            MemStore::new(),
        )
        .unwrap();
        let p: Vec<PersonId> =
            e.st.people
                .iter()
                .filter(|(_, x)| x.core.alive && x.body.is_some())
                .map(|(p, _)| p)
                .take(2)
                .collect();
        let a = [ActorId::Person(p[0]), ActorId::Person(p[1])];
        let place = e.st.whereabouts.bound_for(a[0]).unwrap();
        crate::engine::put(&mut e.st, a[1], place);
        // Free hands: whatever genesis put in them goes to the bag.
        for holder in a {
            let ids: Vec<ItemId> = e.st.items.on(holder).iter().map(|it| it.id).collect();
            for i in ids {
                let it = e.st.items.get_mut(i).unwrap();
                if it.at.in_hand_of(holder) {
                    it.at = ItemAt::Person {
                        slot: PersonSlot::Bag,
                        holder,
                    };
                }
            }
        }
        let mut give = |kind, spec: &str, mass_kg| {
            e.st.items.create(
                &mut e.st.ids,
                kind,
                SpecKey::new(spec).unwrap(),
                mass_kg,
                ItemSize::Small,
                ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder: a[0],
                },
                Some(a[0]),
            )
        };
        let cloak = give(ItemKind::Clothing, "cloak", 1.5);
        let loaf = give(ItemKind::Food, "bread", 0.5);
        let c = [
            e.attach(p[0], ControlMode::External).unwrap(),
            e.attach(p[1], ControlMode::External).unwrap(),
        ];
        let role = |actor, x| CastRole {
            actor,
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: Some(Xy::new(x, 1.0)),
            face_deg: None,
        };
        let spec = SceneSpec {
            key: SceneKey::new("t.gear").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(step_s),
            cast: vec![role(a[0], 1.0), role(a[1], 1.5)],
            ends: vec![],
            max_moments: 40,
            beats: vec![],
        };
        let id = e.open_scene(spec).unwrap();
        assert_eq!(
            e.run_until_decision(Span::minutes(5))
                .unwrap()
                .waiting
                .len(),
            2
        );
        let s = Stage {
            e,
            c,
            a,
            id,
            cloak,
            loaf,
        };
        assert!(s.holds(0, cloak) && s.holds(0, loaf));
        s
    }

    fn scene(&self) -> &Scene {
        &self.e.scenes[&self.id].scene
    }

    fn holds(&self, who: usize, i: ItemId) -> bool {
        self.scene().actors[&self.a[who]].holds(i)
    }

    fn going(&self) -> bool {
        !self.e.going_acts(self.a[0]).is_empty()
    }

    /// One moment: the first does `kind`, the second waits.
    fn moment(&mut self, kind: MenuKind) {
        for (c, kind) in [(self.c[0], kind), (self.c[1], MenuKind::Wait)] {
            self.e.sessions.get_mut(&c).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
        }
        self.e.settle().unwrap();
        let waiting = self.e.run_until_decision(Span::minutes(5)).unwrap().waiting;
        assert_eq!(waiting.len(), 2, "gaps {:?}", self.e.st.gaps);
    }

    fn handle(&mut self, k: HKey) -> Handle {
        Handle(self.e.sessions.get_mut(&self.c[0]).unwrap().handle(k))
    }

    /// The free act `class` of the first on a thing.
    fn act(&mut self, class: &str, on: ItemId, to: Option<ActorId>) -> MenuKind {
        let mut roles = BTreeMap::new();
        roles.insert(Role::Patient, EntityRef::Thing(self.handle(HKey::Item(on))));
        if let Some(to) = to {
            roles.insert(
                Role::Recipient,
                EntityRef::Stranger(self.handle(HKey::Actor(to))),
            );
        }
        MenuKind::Free {
            frame: Frame {
                class: ClassId::new(class).unwrap(),
                roles,
                amount: None,
                topic: None,
                due_days: None,
            },
        }
    }
}

/// A free act that was tried and failed is no refusal: its view says how it went, nothing is told of
/// a failed move, and the scene log has it as not done. So for an act done within the moment and for
/// one that ends as a long act.
#[test]
fn a_failed_free_act_in_a_scene_is_not_refused() {
    for (class, step_s, long) in [("look", 120, false), ("search", 10, true)] {
        let mut s = Stage::new(step_s);
        // Hardly an eye for things: many of his tries fail.
        let me = s.a[0].person().unwrap();
        let now = s.e.st.now.minute().0;
        let mind = &mut s.e.st.people.get_mut(me).unwrap().mind;
        mind.set_level(we_core::scale::SkillId::ATTENTION, 5, now);
        let mut failed = 0;
        for _ in 0..36 {
            let kind = if s.going() {
                MenuKind::Continue
            } else {
                s.act(class, s.loaf, None)
            };
            s.moment(kind);
            let view = s.e.sessions[&s.c[0]]
                .inbox
                .results
                .last()
                .expect("a view")
                .clone();
            assert_eq!(
                (view.verb.as_str(), view.refusal),
                (class, None),
                "gaps {:?}",
                s.e.st.gaps
            );
            let done = match view.feel {
                Feel::Going => {
                    assert!(long, "{view:?}");
                    true
                }
                Feel::Done | Feel::DoneSlow => true,
                Feel::Partial | Feel::Spoiled => false,
                other => panic!("{class}: {other:?}"),
            };
            let row = s.e.scenes[&s.id].log.last().expect("a moment in the log");
            assert_eq!(
                row.outcomes.iter().map(|o| o.done).collect::<Vec<_>>(),
                [done],
                "{class}: {view:?}"
            );
            failed += usize::from(!done);
        }
        assert!(failed > 0, "{class}: no try failed: {:?}", s.e.st.acts.log);
        let causes: Vec<String> =
            s.e.god()
                .events_of::<WorldEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|w| {
                    if let WorldEvent::MoveFailed { cause, .. } = w {
                        Some(cause)
                    } else {
                        None
                    }
                })
                .collect();
        assert_eq!(causes, Vec::<String>::new(), "{class}");
    }
}

/// The links read the scene's copy of a thing: what a free act does to the record is there in
/// the same moment, also when the act ends as a long act of a later one.
#[test]
fn a_cloak_put_on_in_a_scene_is_worn_there() {
    for (step_s, long) in [(120, false), (5, true)] {
        let mut s = Stage::new(step_s);
        let (me, cloak) = (s.a[0], s.cloak);
        let wear = s.act("wear", cloak, None);
        s.moment(wear);
        assert_eq!(s.going(), long, "step {step_s} s, gaps {:?}", s.e.st.gaps);
        if long {
            assert!(s.holds(0, cloak), "not on yet");
        }
        for _ in 0..30 {
            if s.going() {
                s.moment(MenuKind::Continue);
            }
        }
        let worn = ItemAt::Person {
            slot: PersonSlot::Worn,
            holder: me,
        };
        assert_eq!(
            s.e.st.items.get(cloak).unwrap().at,
            worn,
            "gaps {:?}",
            s.e.st.gaps
        );
        let x = &s.scene().items[&cloak];
        assert_eq!(
            (x.holder, x.slot, x.worn),
            (Some(me), Some(PersonSlot::Worn), true)
        );
        assert!(!s.holds(0, cloak), "step {step_s} s");
        assert!(s.holds(0, s.loaf), "the other hand keeps its thing");
        assert_eq!(s.scene().actors[&me].free_hands(), 1);
    }
}

/// In a scene nobody dresses by himself: the menu has a row for the cloak, first to put it on and then to take it off,
/// and what is chosen there is done.
#[test]
fn a_scene_offers_to_put_a_garment_on_and_to_take_it_off() {
    let mut s = Stage::new(120);
    let (me, cloak, c) = (s.a[0], s.cloak, s.c[0]);
    // Room for a row of everything he has on him.
    s.e.cfg.scene.can_max = 60;
    for (verb, other, slot) in [
        ("put_on", "take_off", PersonSlot::Worn),
        ("take_off", "put_on", PersonSlot::Hand),
    ] {
        let menu = s.e.observe(c).unwrap().menu;
        let target = Some(EntityRef::Thing(s.handle(HKey::Item(cloak))));
        let row = |v: &str| {
            let of_cloak = menu.iter().filter(|m| m.target == target);
            let ids: Vec<_> = of_cloak
                .filter(|m| m.verb.as_str() == v)
                .map(|m| m.id)
                .collect();
            ids
        };
        assert_eq!((row(verb).len(), row(other).len()), (1, 0), "{menu:?}");
        let id = row(verb)[0];
        let rows = &s.e.sessions.get(&c).unwrap().menu;
        let kind = rows.iter().find(|m| m.id == id).unwrap().kind.clone();
        s.moment(kind);
        assert_eq!(
            s.e.st.items.get(cloak).unwrap().at,
            ItemAt::Person { slot, holder: me },
            "{verb}: gaps {:?}",
            s.e.st.gaps
        );
    }
}

/// A long `wear` puts the thing on the one who dressed, whoever has it when the act ends
/// (DECISIONS.md 28).
#[test]
fn a_cloak_taken_while_dressing_is_not_worn_by_the_taker() {
    for taken in [true, false] {
        let mut s = Stage::new(5);
        let ([me, other], cloak) = (s.a, s.cloak);
        let place = s.e.scenes[&s.id].spec.place;
        let wear = s.act("wear", cloak, None);
        s.moment(wear);
        assert!(s.going(), "gaps {:?}", s.e.st.gaps);
        let to = if taken {
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: other,
            }
        } else {
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: place,
                pos: None,
            }
        };
        let now = s.e.st.now;
        let moved = [Effect::ItemMoved {
            item: cloak,
            to: to.clone(),
        }];
        s.e.with_open_gear(|e| e.apply_act_contract(&moved, now, "t.contract"));
        assert_eq!(s.e.st.items.get(cloak).unwrap().at, to);
        for _ in 0..30 {
            if s.going() {
                s.moment(MenuKind::Continue);
            }
            let at = &s.e.st.items.get(cloak).unwrap().at;
            assert_ne!(
                *at,
                ItemAt::Person {
                    slot: PersonSlot::Worn,
                    holder: other
                }
            );
        }
        assert!(!s.going());
        let worn = ItemAt::Person {
            slot: PersonSlot::Worn,
            holder: me,
        };
        assert_eq!(
            s.e.st.items.get(cloak).unwrap().at,
            worn,
            "taken {taken}: gaps {:?}",
            s.e.st.gaps
        );
        assert!(!s.holds(1, cloak));
        let late =
            s.e.st
                .gaps
                .seen()
                .any(|(c, _)| c.as_str() == "world.acts.late");
        assert!(!late, "{:?}", s.e.st.gaps);
    }
}

/// Whoever takes the thing and leaves with it keeps it: the re-check of the next moment finds it out
/// of reach and breaks the dressing off, which leaves the condition of the thing as it was
/// (DECISIONS.md 28).
#[test]
fn a_cloak_carried_out_while_dressing_stays_with_the_taker() {
    for open in [
        None,
        Some(we_contracts::keys::StateKey::new("cut").unwrap()),
    ] {
        let mut s = Stage::new(5);
        let ([me, other], cloak) = (s.a, s.cloak);
        let thing = we_contracts::actions::EntityId::Item(cloak);
        if let Some(key) = &open {
            s.e.st.entity_states.insert(thing.clone(), key.clone());
        }
        let wear = s.act("wear", cloak, None);
        s.moment(wear);
        assert!(s.going(), "gaps {:?}", s.e.st.gaps);
        let theirs = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: other,
        };
        let now = s.e.st.now;
        let moved = [Effect::ItemMoved {
            item: cloak,
            to: theirs.clone(),
        }];
        s.e.with_open_gear(|e| e.apply_act_contract(&moved, now, "t.contract"));
        assert_eq!(s.e.st.items.get(cloak).unwrap().at, theirs);
        let away = {
            let (g, here) = s.e.place_of(me.person().unwrap()).unwrap();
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
        let decide = |s: &mut Stage, who: usize, kind: MenuKind| {
            s.e.sessions.get_mut(&s.c[who]).unwrap().pending = Some(Pending {
                kind,
                say: None,
                to: None,
            });
        };
        decide(&mut s, 0, MenuKind::Continue);
        decide(&mut s, 1, MenuKind::Go { to: away });
        s.e.settle().unwrap();
        assert!(!s.scene().actors.contains_key(&other), "he left");
        assert_eq!(s.e.st.whereabouts.bound_for(other), Some(away));
        assert!(s.going(), "still dressing when the other leaves");
        // Outside the scene he has a decision of his own to make: he waits, and the scene goes on.
        s.e.wait_inner(s.c[1], Span::hours(1));
        for _ in 0..30 {
            if !s.going() {
                break;
            }
            decide(&mut s, 0, MenuKind::Continue);
            s.e.settle().unwrap();
            s.e.run_until_decision(Span::minutes(5)).unwrap();
            assert_eq!(
                s.e.st.items.get(cloak).unwrap().at,
                theirs,
                "gaps {:?}",
                s.e.st.gaps
            );
        }
        assert!(!s.going());
        assert_eq!(s.e.st.items.get(cloak).unwrap().at, theirs);
        assert_eq!(
            s.e.st.entity_states.get(&thing),
            open.as_ref(),
            "a broken-off dressing leaves the condition of the cloak alone"
        );
        assert!(
            s.e.scenes.contains_key(&s.id),
            "the re-check stopped the act, not the end of the scene"
        );
        let ends: Vec<String> =
            s.e.god()
                .events_of::<WorldEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|w| match w {
                    WorldEvent::LongAct { actor, end, .. } if actor == me => Some(end),
                    _ => None,
                })
                .collect();
        assert_eq!(ends, ["stopped"]);
    }
}

/// What a staged long act does to its things is held until its work time is over and lands
/// between two moments: the eaten loaf leaves the scene and the hand there, too.
#[test]
fn a_loaf_eaten_by_a_staged_long_act_leaves_the_scene() {
    let mut s = Stage::new(5);
    let (me, cloak, loaf) = (s.a[0], s.cloak, s.loaf);
    // A crust: a minute of eating (the food table: 1200 s per kg), within the scene's moments.
    s.e.st.items.get_mut(loaf).unwrap().mass_kg = 0.05;
    crate::dispatch::tests::with_matter(&mut s.e, loaf);
    let eat = s.act("food.eat", loaf, None);
    s.moment(eat);
    assert!(s.going(), "gaps {:?}", s.e.st.gaps);
    assert_eq!(
        s.e.acts_ext.router.pending(),
        1,
        "staged, its rows wait: {:?}",
        s.e.st.gaps
    );
    assert!(
        s.e.st.items.get(loaf).is_some() && s.holds(0, loaf),
        "not eaten yet"
    );
    for _ in 0..30 {
        if s.e.acts_ext.router.pending() > 0 {
            s.moment(MenuKind::Continue);
        }
    }
    assert!(s.e.st.items.get(loaf).is_none(), "gaps {:?}", s.e.st.gaps);
    assert!(!s.scene().items.contains_key(&loaf));
    assert!(!s.holds(0, loaf) && s.holds(0, cloak));
    assert_eq!(s.scene().actors[&me].free_hands(), 1);
}

#[test]
fn a_thing_handed_over_in_a_scene_is_in_the_others_hand_there() {
    let mut s = Stage::new(120);
    let (other, loaf) = (s.a[1], s.loaf);
    let give = s.act("transfer_possession", loaf, Some(other));
    s.moment(give);
    assert!(
        s.e.st.items.get(loaf).unwrap().at.in_hand_of(other),
        "gaps {:?}",
        s.e.st.gaps
    );
    let x = &s.scene().items[&loaf];
    assert_eq!((x.holder, x.slot), (Some(other), Some(PersonSlot::Hand)));
    assert!(!s.holds(0, loaf) && s.holds(1, loaf));
}

/// The links drop and wrest a thing in the scene's copy only, so until the close or the leave its record
/// still names the one who lost it. When he takes it back by a free act the record does not change, but the scene has the
/// thing in his hand again, and nobody else has it there.
#[test]
fn a_thing_lost_in_a_scene_and_taken_back_is_in_the_hand_there() {
    for wrested in [false, true] {
        let mut s = Stage::new(120);
        let ([me, other], loaf) = (s.a, s.loaf);
        if wrested {
            // What the fight link leaves of a wrest: the scene's copy and the hands there.
            let scene = &mut s.e.scenes.get_mut(&s.id).unwrap().scene;
            scene.items.get_mut(&loaf).unwrap().holder = Some(other);
            for h in scene.actors.get_mut(&me).unwrap().hands.iter_mut() {
                if *h == Some(loaf) {
                    *h = None;
                }
            }
            scene.actors.get_mut(&other).unwrap().hands[0] = Some(loaf);
        } else {
            let action = we_links::ActionId::Drop;
            s.moment(MenuKind::Link {
                action,
                target: Target::Item(loaf),
            });
        }
        assert_eq!(s.scene().items[&loaf].holder, wrested.then_some(other));
        assert!(!s.holds(0, loaf), "wrested {wrested}");
        let recorded = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        assert_eq!(
            s.e.st.items.get(loaf).unwrap().at,
            recorded,
            "the links leave the record alone"
        );
        let grasp = s.act("grasp", loaf, None);
        s.moment(grasp);
        assert_eq!(s.e.st.items.get(loaf).unwrap().at, recorded);
        let x = &s.scene().items[&loaf];
        let has = (x.holder, x.slot, x.at);
        assert_eq!(
            has,
            (Some(me), Some(PersonSlot::Hand), None),
            "wrested {wrested}: gaps {:?}",
            s.e.st.gaps
        );
        assert!(s.holds(0, loaf) && s.holds(0, s.cloak), "wrested {wrested}");
        assert!(!s.holds(1, loaf), "wrested {wrested}");
        let run = &s.e.scenes[&s.id];
        assert!(
            s.e.moved_copy(s.e.st.items.get(loaf).unwrap(), Some(run))
                .is_none(),
            "his again"
        );
    }
}

/// The same when he left the scene and picks the thing up from its floor in the daily mode: he has
/// it with him, so the scene has it no more.
#[test]
fn a_thing_dropped_in_a_scene_and_picked_up_from_outside_leaves_the_scene() {
    let mut s = Stage::new(120);
    let (me, loaf) = (s.a[0], s.loaf);
    s.moment(MenuKind::Link {
        action: we_links::ActionId::Drop,
        target: Target::Item(loaf),
    });
    assert_eq!(s.scene().items[&loaf].holder, None);
    let p = me.person().unwrap();
    s.e.scenes
        .get_mut(&s.id)
        .unwrap()
        .scene
        .actors
        .remove(&me)
        .unwrap();
    s.e.st.people.get_mut(p).unwrap().scene_held = None;
    let MenuKind::Free { frame } = s.act("grasp", loaf, None) else {
        unreachable!()
    };
    assert!(
        s.e.act_through(s.c[0], p, &frame).done,
        "gaps {:?}",
        s.e.st.gaps
    );
    assert!(s.e.st.items.get(loaf).unwrap().at.in_hand_of(me));
    assert!(!s.scene().items.contains_key(&loaf));
    assert!(
        s.e.moved_copy(s.e.st.items.get(loaf).unwrap(), None)
            .is_none(),
        "his again"
    );
}

/// A torch burns by one clock: the scene action lights the record in the same moment, and 45 minutes after that it
/// is used up, whether the scene is open or not. So it is when a free act lights it and no scene is open.
#[test]
fn a_torch_burns_down_by_its_record_in_a_scene_and_out_of_it() {
    use we_links::fire::{acts, FireBody, FireLabel, PlaceFire};
    for in_scene in [true, false] {
        let mut s = Stage::new(20);
        let (me, cloak, loaf) = (s.a[0], s.cloak, s.loaf);
        let hand = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        let bag = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
        let now = s.e.st.now;
        // Both hands are free for the torch and what lights it.
        let away = [cloak, loaf].map(|item| Effect::ItemMoved {
            item,
            to: bag.clone(),
        });
        s.e.with_open_gear(|e| e.apply_act_contract(&away, now, "t.contract"));
        let make = |s: &mut Stage, spec: &str, kg: f64| {
            s.e.with_open_gear(|e| {
                let key = SpecKey::new(spec).unwrap();
                e.st.items.create(
                    &mut e.st.ids,
                    ItemKind::Tool,
                    key,
                    kg,
                    ItemSize::Small,
                    hand.clone(),
                    Some(me),
                )
            })
        };
        let torch = make(&mut s, "torch", 0.8);
        let state = |s: &Stage| s.e.st.items.get(torch).unwrap().state;
        if in_scene {
            let run = s.e.scenes.get_mut(&s.id).unwrap();
            let (at, sc) = (run.next_time(), &mut run.scene);
            let candle = PlaceFire {
                body: FireBody::Source(acts::new_source(
                    we_environ::fire::sources::SourceKind::Candle,
                    0.05,
                    0.0,
                    true,
                )),
                at: sc.pos(me).unwrap(),
                label: FireLabel::Candle,
                radius_m: 0.0,
            };
            sc.fire.fires.insert(we_links::FireId::World(9001), candle);
            let action = we_links::ActionId::FireTorch;
            s.moment(MenuKind::Link {
                action,
                target: Target::Item(torch),
            });
            assert_eq!(
                state(&s),
                ItemState::Lit,
                "in the same moment: gaps {:?}",
                s.e.st.gaps
            );
            assert_eq!(s.e.st.items.get(torch).unwrap().lit_since, Some(at));
            assert!(s.scene().items[&torch].lit());
            s.e.close_scene(s.id, "test", None).unwrap();
            let it = s.e.st.items.get(torch).unwrap();
            assert_eq!(
                (it.state, it.lit_since),
                (ItemState::Lit, Some(at)),
                "the close leaves it burning"
            );
        } else {
            s.e.close_scene(s.id, "test", None).unwrap();
            let p = me.person().unwrap();
            let street = s.e.graphs[&s.e.st.people.get(p).unwrap().core.site].street;
            assert!(crate::engine::put(&mut s.e.st, me, street));
            make(&mut s, "flint_steel", 0.1);
            let MenuKind::Free { frame } = s.act("el.kindle", torch, None) else {
                unreachable!()
            };
            for tries in 0.. {
                assert!(
                    tries < 40,
                    "the torch does not burn: {:?}",
                    s.e.st.acts.log.last()
                );
                s.e.act_through(s.c[0], p, &frame);
                if state(&s) == ItemState::Lit {
                    break;
                }
                // A bad roll may burn the hand, and a hurt hand does not work.
                s.e.st
                    .people
                    .get_mut(p)
                    .unwrap()
                    .body
                    .as_mut()
                    .unwrap()
                    .wounds
                    .clear();
            }
        }
        let since =
            s.e.st
                .items
                .get(torch)
                .unwrap()
                .lit_since
                .expect("the moment of lighting");
        let out = since.saturating_add(Span::minutes(45));
        assert_eq!(
            we_sim::lights::out_at(s.e.st.items.get(torch).unwrap()),
            Some(out)
        );
        s.e.advance(Span::minutes(40)).unwrap();
        assert_eq!(state(&s), ItemState::Lit, "scene {in_scene}: 40 minutes");
        s.e.advance(Span::minutes(10)).unwrap();
        let it = s.e.st.items.get(torch).unwrap();
        assert_eq!(
            (it.state, it.lit_since),
            (ItemState::Broken, None),
            "scene {in_scene}: 50 minutes"
        );
    }
}

/// Only what the act changed is carried over: a thing the links moved in the scene alone stays
/// as they left it, a thing used up leaves the scene, one laid down lies where its holder stood.
#[test]
fn the_scene_takes_over_only_what_the_records_changed() {
    let mut s = Stage::new(20);
    let ([me, other], cloak, loaf) = (s.a, s.cloak, s.loaf);
    let mut run = s.e.scenes.remove(&s.id).unwrap();
    let (now, place) = (s.e.st.now, run.spec.place);
    // Stowed by the hand link: the record still says in the hand.
    run.scene.items.get_mut(&loaf).unwrap().slot = Some(PersonSlot::Bag);
    for h in run.scene.actors.get_mut(&me).unwrap().hands.iter_mut() {
        if *h == Some(loaf) {
            *h = None;
        }
    }
    let floor = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: place,
        pos: None,
    };
    let fx = [
        Effect::ItemState {
            item: cloak,
            from: None,
            to: ItemState::Wet,
        },
        Effect::ItemMoved {
            item: cloak,
            to: floor,
        },
    ];
    s.e.with_gear(&mut run, |e, _| {
        e.apply_act_contract(&fx, now, "t.contract")
    });
    let x = &run.scene.items[&cloak];
    assert_eq!(
        (x.holder, x.slot, x.state, x.wet),
        (None, None, ItemState::Wet, true)
    );
    assert!(x.at.is_some() && x.at == run.scene.pos(me));
    assert_eq!(run.scene.items[&loaf].slot, Some(PersonSlot::Bag));
    assert_eq!(run.scene.actors[&me].free_hands(), 2);

    let take = [Effect::ItemMoved {
        item: cloak,
        to: ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: other,
        },
    }];
    s.e.with_gear(&mut run, |e, _| {
        e.apply_act_contract(&take, now, "t.contract");
        e.st.remove_item(loaf);
    });
    let x = &run.scene.items[&cloak];
    assert_eq!(
        (x.holder, x.slot, x.at),
        (Some(other), Some(PersonSlot::Hand), None)
    );
    assert!(run.scene.actors[&other].holds(cloak));
    assert!(!run.scene.items.contains_key(&loaf));
    assert!(
        run.scene.consumed.is_empty(),
        "nothing left to break at the end of the scene"
    );
}

/// How wet a thing is comes into the scene with it and follows its record there, also when the thing is
/// wet before and after the change; a wet record that does not say how much makes it unknown there.
#[test]
fn the_water_in_a_thing_follows_its_record_into_the_scene() {
    let mut s = Stage::new(20);
    let (me, cloak) = (s.a[0], s.cloak);
    let water = |s: &Stage, i: ItemId| {
        let (x, it) = (&s.scene().items[&i], s.e.st.items.get(i).unwrap());
        assert_eq!(
            (x.state, x.wet, x.soak_kg),
            (it.state, it.state == ItemState::Wet, it.soak)
        );
        (x.wet, x.soak_kg)
    };
    // One that comes to the cast while the scene is open.
    let shirt = s.e.with_open_gear(|e| {
        let bag = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
        let i = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Clothing,
            SpecKey::new("shirt").unwrap(),
            0.3,
            ItemSize::Small,
            bag,
            Some(me),
        );
        let it = e.st.items.get_mut(i).unwrap();
        (it.state, it.soak) = (ItemState::Wet, Some(0.2));
        i
    });
    assert_eq!(water(&s, shirt), (true, Some(0.2)));
    // Wetted, wetted more, half dried.
    for kg in [0.1, 0.25, 0.05] {
        s.e.with_open_gear(|e| {
            let it = e.st.items.get_mut(cloak).unwrap();
            (it.state, it.soak) = (ItemState::Wet, Some(kg));
        });
        assert_eq!(water(&s, cloak), (true, Some(kg)));
    }
    let now = s.e.st.now;
    for (to, wet) in [(ItemState::Whole, false), (ItemState::Wet, true)] {
        let fx = [Effect::ItemState {
            item: cloak,
            from: None,
            to,
        }];
        s.e.with_open_gear(|e| e.apply_act_contract(&fx, now, "t.contract"));
        assert_eq!(water(&s, cloak), (wet, None));
    }
}

/// The record of a thing used up in the scene stands until the close. An act that moves the record
/// to another of the cast meanwhile does not bring the thing back into the scene.
#[test]
fn a_thing_used_up_in_the_scene_does_not_come_back_with_its_record() {
    let mut s = Stage::new(20);
    let (other, loaf) = (s.a[1], s.loaf);
    let mut run = s.e.scenes.remove(&s.id).unwrap();
    let now = s.e.st.now;
    run.scene.consume(loaf);
    let take = [Effect::ItemMoved {
        item: loaf,
        to: ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: other,
        },
    }];
    s.e.with_gear(&mut run, |e, _| {
        e.apply_act_contract(&take, now, "t.contract")
    });
    assert_eq!(
        s.e.st.items.get(loaf).unwrap().at.holder_actor(),
        Some(other),
        "the record moved"
    );
    assert!(!run.scene.items.contains_key(&loaf));
    assert_eq!(run.scene.actors[&other].free_hands(), 2);
    assert_eq!(
        run.scene.consumed,
        vec![loaf],
        "broken once, at the end of the scene"
    );
}
