//! Unit tests: spec cases (s13 3.4, 4.4, 5.4, 6.4, 7.4, 8.4), invariants and determinism.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp, clippy::field_reassign_with_default)]

use crate::common::*;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::ports::{BodyTiming, TimedAct};
use we_core::id::{ActorId, ItemId, PersonId, WorldSeed};
use we_core::scale::{Degree, SkillId};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn rc(fam: &str, cls: &str) -> RollCtx {
    RollCtx::new(fam, cls, p(1), None, 1000, 7)
}

/// A timing port of round seconds that knows person 1 only, whose hands are `.0` times as slow as sound ones.
pub(crate) struct Hands(pub f64);

impl BodyTiming for Hands {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        (who == p(1)).then_some(match act {
            TimedAct::Take | TimedAct::HandOver => 1.0 * self.0,
            TimedAct::DoorOpen | TimedAct::DoorClose => 2.0 * self.0,
            TimedAct::Bolt => 1.5 * self.0,
            TimedAct::KeyInLock => 3.0 * self.0,
            TimedAct::Round => we_contracts::fight::ROUND_S,
            TimedAct::Step { n } => 0.6 * f64::from(n),
        })
    }
}

// =============================================================================================
// violence
// =============================================================================================
mod violence_t {
    use super::*;
    use crate::violence::*;

    fn facts_with(patient: VPatient) -> VFacts {
        let mut x = VFacts::new(VActor::person(p(1)));
        x.timing = Timing::of(&Hands(1.0), p(1));
        x.patient = Some(patient);
        x
    }

    /// REQ-SOC-6 (DECISIONS 64): the seconds come from the body of the actor and hold its slowness once;
    /// only the rounds, equal for every body, follow the tempo. An untimed body gives a gap.
    #[test]
    fn the_seconds_of_violence_are_those_of_the_actors_body() {
        let secs = |c: VCls, hands: f64, pace: f64| {
            let mut x = facts_with(VPatient::person(p(2), 0.5));
            x.timing = Timing::of(&Hands(hands), p(1));
            x.actor.pace = pace;
            cost(&VFrame::new(c, p(1), Some(Ent::Actor(p(2)))), &x).unwrap().seconds
        };
        for c in VCls::ALL {
            let (sound, slow_hands, slow_pace) = (secs(*c, 1.0, 1.0), secs(*c, 2.0, 1.0), secs(*c, 1.0, 0.5));
            let (by_hands, by_pace) = match class(*c).work.0 {
                WorkUnit::Manual | WorkUnit::Door => (2.0, 1.0),
                WorkUnit::Round => (1.0, 2.0),
                WorkUnit::Step => (1.0, 1.0),
            };
            assert!((slow_hands - by_hands * sound).abs() < 0.02 && (slow_pace - by_pace * sound).abs() < 0.02, "{}: {sound} {slow_hands} {slow_pace}", c.key());
        }
        // each unit asks the port for its own act
        assert_eq!(Timing::of(&Hands(2.5), p(1)), Timing { manual_s: Some(2.5), close_door_s: Some(5.0), key_in_lock_s: Some(7.5), round_s: Some(we_contracts::fight::ROUND_S), step_s: Some(0.6) });
        let mut x = facts_with(VPatient::person(p(2), 0.5));
        x.timing = Timing::of(&Hands(1.0), p(2));
        assert_eq!(x.timing, Timing::default(), "the port does not know this body");
        for c in VCls::ALL {
            assert_eq!(cost(&VFrame::new(*c, p(1), Some(Ent::Actor(p(2)))), &x).unwrap_err().what, "timing", "{}", c.key());
        }
    }

    #[test]
    fn table_validates_and_every_class_native_or_delegate() {
        validate().unwrap();
        for c in VCls::ALL {
            let k = class(*c);
            assert!(k.native || !k.delegate.is_empty(), "{}", c.key());
        }
        assert!(VCls::ALL.len() >= 22);
    }

    #[test]
    fn bind_without_rope_unconscious_victim_no_cord() {
        let mut v = VPatient::person(p(2), 0.5);
        v.conscious = false;
        let x = facts_with(v);
        let r = judge(&VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2)))), &x);
        assert!(!r.ok);
        assert_eq!(r.refusal.unwrap().reason, VReason::NoCord);
    }

    #[test]
    fn bind_with_rope_asleep_victim_confined() {
        let mut v = VPatient::person(p(2), 0.5);
        v.asleep = true;
        let mut x = facts_with(v);
        x.actor.held.push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
        let r = judge(&VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2)))), &x);
        assert!(r.ok, "{r:?}");
        assert_eq!(r.quals.first().map(|q| q.kind), Some(Offence::Confined));
    }

    #[test]
    fn attack_in_fight_compiles_to_fight_strike() {
        let mut x = facts_with(VPatient::person(p(2), 1.0));
        x.fight = true;
        let r = judge(&VFrame::new(VCls::Attack, p(1), Some(Ent::Actor(p(2)))), &x);
        let d = r.delegate.expect("delegate");
        assert_eq!(d.to, Subsystem::Fight);
        assert_eq!(d.verb, "strike");
        assert!(d.fight.is_some());
    }

    #[test]
    fn choke_dead_patient_refused() {
        let mut v = VPatient::person(p(2), 0.5);
        v.alive = false;
        v.conscious = false;
        let x = facts_with(v);
        let r = judge(&VFrame::new(VCls::Choke, p(1), Some(Ent::Actor(p(2)))), &x);
        assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::PatientDead));
    }

    #[test]
    fn torture_unconscious_patient_numb() {
        let mut v = VPatient::person(p(2), 0.5);
        v.conscious = false;
        v.bound = true;
        let x = facts_with(v);
        let r = judge(&VFrame::new(VCls::Torture, p(1), Some(Ent::Actor(p(2)))), &x);
        assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::PatientNumb));
    }

    #[test]
    fn poison_needs_toxin() {
        let x = facts_with(VPatient::person(p(2), 0.5));
        let r = judge(&VFrame::new(VCls::Poison, p(1), Some(Ent::Actor(p(2)))), &x);
        assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::NoPoison));
    }

    #[test]
    fn resisting_bind_costs_more_than_calm() {
        let mut calm = VPatient::person(p(2), 0.5);
        calm.asleep = true;
        let mut x = facts_with(calm);
        x.actor.held.push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
        let f = VFrame::new(VCls::Bind, p(1), Some(Ent::Actor(p(2))));
        let c1 = cost(&f, &x).unwrap();
        let mut y = x.clone();
        if let Some(pp) = y.patient.as_mut() {
            pp.asleep = false;
        }
        let c2 = cost(&f, &y).unwrap();
        assert!(c2.seconds > c1.seconds, "{c1:?} {c2:?}");
    }

    #[test]
    fn break_barrier_strength_threshold() {
        // break_force is the pushing force of one roll; spread stays symmetric about mean = eff x 4.
        let mean: f64 = (1..=1000).map(|r| break_force(500.0, 1.0, f64::from(r))).sum::<f64>() / 1000.0;
        assert!((mean - 500.0 * KICK_MULT).abs() < 1e-6 * mean.max(1.0), "mean {mean}");
    }

    #[test]
    fn executor_determinism() {
        let mut v = VPatient::person(p(2), 0.5);
        v.in_fight = false;
        let x = facts_with(v);
        let f = VFrame::new(VCls::Beat, p(1), Some(Ent::Actor(p(2))));
        let phys = JudgePhysics::new(WorldSeed(42)).with_sheet(p(1), 30.0, &[(SkillId::MELEE, 50)]).with_sheet(p(2), 30.0, &[]);
        let blows = SimpleBlows { dice: Some(&phys) };
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "beat") };
        let a = run(&f, &x, &kit);
        let b = run(&f, &x, &kit);
        assert_eq!(a, b);
    }
}

// =============================================================================================
// motion
// =============================================================================================
mod motion_t {
    use super::*;
    use crate::motion::*;

    #[test]
    fn own_and_delegated_cover_all() {
        assert_eq!(MCls::ALL.len(), 34);
        for c in MCls::ALL {
            let k = class(*c);
            assert!(!k.prims.is_empty() || is_delegated(*c), "{}", c.key());
        }
        assert!(is_delegated(MCls::Swim));
    }

    #[test]
    fn climb_unconscious_refused_without_attempt() {
        let mut a = MActor::human(p(1));
        a.conscious = false;
        let x = MFacts::new(a);
        let r = judge(&MFrame::new(MCls::Climb, p(1)), &x).unwrap_err();
        assert_eq!(r.reason, MReason::Unconscious);
        assert!(!r.attempt);
    }

    #[test]
    fn climb_species_cannot_without_hands() {
        let mut a = MActor::human(p(1));
        a.hands_max = 0;
        a.hands = 0;
        let x = MFacts::new(a);
        let r = judge(&MFrame::new(MCls::Climb, p(1)), &x).unwrap_err();
        assert_eq!(r.reason, MReason::SpeciesCannot);
    }

    #[test]
    fn ford_hv_grows_with_depth_and_flow() {
        assert!(ford_hv(1.0, 2.0, 70.0) > ford_hv(0.5, 2.0, 70.0));
        assert!(ford_hv(1.0, 2.0, 70.0) > ford_hv(1.0, 1.0, 70.0));
    }

    #[test]
    fn load_slows_down() {
        assert!(load_speed_factor(70.0, 30.0) < load_speed_factor(70.0, 0.0));
        assert!(load_speed_factor(70.0, 0.0) <= 1.0);
    }

    #[test]
    fn check_key_stable_and_distinct() {
        assert_eq!(check_key(&["a", "b"]), check_key(&["a", "b"]));
        assert_ne!(check_key(&["a", "b"]), check_key(&["a", "c"]));
    }

    #[test]
    fn offer_deterministic() {
        let x = MFacts::new(MActor::human(p(1))).with(PEnt::new(EntKind::Thing, Ent::Item(ItemId(3))).at(1.0).mass(20.0).tag("barrel"));
        assert_eq!(offer(&x), offer(&x));
    }

    #[test]
    fn run_deterministic() {
        let x = MFacts::new(MActor::human(p(1)));
        let f = MFrame::new(MCls::Crouch, p(1));
        let phys = FixedPhysics::degree(Degree::Success);
        assert_eq!(run(&f, &x, &phys, &rc("motion", "crouch")), run(&f, &x, &phys, &rc("motion", "crouch")));
    }
}

// =============================================================================================
// knowledge
// =============================================================================================
mod knowledge_t {
    use super::*;
    use crate::knowledge::*;

    #[test]
    fn taxonomy_has_26_classes() {
        assert_eq!(KCls::ALL.len(), 26);
    }

    #[test]
    fn grade_partial_and_rough() {
        assert_eq!(grade(Some(1), 0.3), KGrade::Partial);
        assert_eq!(grade(Some(1), 0.7), KGrade::Rough);
        assert_eq!(grade(Some(2), 1.0), KGrade::Ok);
    }

    #[test]
    fn learn_without_skill_what_skill() {
        let x = KFacts::human(p(1));
        let v = judge(&KFrame::new(KCls::Learn, p(1)), &x);
        assert_eq!(v.refusal.map(|r| r.reason), Some(KReason::WhatSkill));
    }

    #[test]
    fn no_sky_time_by_sky() {
        let mut x = KFacts::human(p(1));
        x.sky = Some(KSky { sun: false, stars: false, cloud: 1.0 });
        let v = judge(&KFrame::new(KCls::TimeBySky, p(1)), &x);
        assert!(!v.ok());
    }

    #[test]
    fn bucket_monotone_and_deterministic() {
        let a = bucket(Scale::WeightHand, 5.0, 0);
        let b = bucket(Scale::WeightHand, 50.0, 0);
        assert!(b >= a);
        assert_eq!(bucket(Scale::WeightHand, 5.0, 0), a);
    }

    #[test]
    fn run_deterministic() {
        let x = KFacts::human(p(1));
        let f = KFrame::new(KCls::TimeBySky, p(1));
        let phys = JudgePhysics::new(WorldSeed(5)).with_sheet(p(1), 30.0, &[(SkillId::ATTENTION, 40)]);
        let a = run(&f, &x, &phys, &rc("knowledge", "time_by_sky"), 1.0);
        let b = run(&f, &x, &phys, &rc("knowledge", "time_by_sky"), 1.0);
        assert_eq!(a, b);
    }
}

// =============================================================================================
// things and exchange
// =============================================================================================
mod things_t {
    use super::*;
    use crate::things::*;
    use we_contracts::scales::{DoorState, ItemKind, ItemSize};
    use we_core::id::PlaceId;

    const HERO: u64 = 1;
    const OLGA: u64 = 2;
    fn here() -> PlaceId {
        PlaceId(5)
    }
    fn base() -> XFacts {
        let mut x = XFacts::new(p(HERO));
        x.timing = timing(&Hands(1.0), p(HERO));
        x.place = Some(here());
        x.present = vec![p(HERO), p(OLGA)];
        x
    }
    fn knife() -> XItem {
        XItem::new("knife", ItemKind::Tool, Slot::Place, Ent::Place(here()), 0.2).tag("blade")
    }
    fn phys(d: Degree) -> FixedPhysics {
        FixedPhysics::degree(d)
    }

    #[test]
    fn take_ownerless_knife() {
        let x = base().with(ItemId(1), knife());
        let r = run(&XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))), &x, &phys(Degree::Success), &rc(FAMILY, "take"));
        assert!(r.ok, "{r:?}");
        assert!(r.seconds > 0.0);
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Item { to: Ent::Actor(a), .. } if *a == p(HERO))));
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Owner { to: Some(a), .. } if *a == p(HERO))));
    }

    #[test]
    fn unseen_and_far() {
        let mut x = base();
        x.items.insert(ItemId(1), XItem::new("knife", ItemKind::Tool, Slot::Place, Ent::Place(PlaceId(99)), 0.2));
        let v = judge(&XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))), &x);
        assert_eq!(v.refusal.as_ref().map(|r| r.reason), Some(XReason::Unseen));
        assert!(!v.refusal.unwrap().attempt);
        x.visible.insert(ItemId(1));
        let v = judge(&XFrame::new(XCls::Take, p(HERO)).p(XEnt::Item(ItemId(1))), &x);
        assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::OutOfReach));
    }

    fn chest() -> XItem {
        XItem::new("chest", ItemKind::Container, Slot::Place, Ent::Place(here()), 20.0).sized(ItemSize::Large).as_container()
    }

    #[test]
    fn put_in_chest_and_locked_chest() {
        let mut held = knife();
        held.slot = Slot::Hand;
        held.holder = Ent::Actor(p(HERO));
        let mut x = base().with(ItemId(1), held).with(ItemId(2), chest());
        x.store.open.insert(ItemId(2), true);
        let f = XFrame::new(XCls::PutIn, p(HERO)).p(XEnt::Item(ItemId(1))).dest(XEnt::Item(ItemId(2)));
        let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "put_in"));
        assert!(r.ok, "{r:?}");
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Item { to: Ent::Item(c), .. } if *c == ItemId(2))));
        x.store.open.insert(ItemId(2), false);
        x.store.locked.insert(ItemId(2), true);
        let v = judge(&XFrame::new(XCls::Open, p(HERO)).p(XEnt::Item(ItemId(2))), &x);
        assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::Locked));
    }

    #[test]
    fn unlock_without_key_needs_pick() {
        let mut x = base().with(ItemId(2), chest());
        x.store.locked.insert(ItemId(2), true);
        let v = judge(&XFrame::new(XCls::Unlock, p(HERO)).p(XEnt::Item(ItemId(2))), &x);
        assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::NoKey));
        let mut pick = XItem::new("wire", ItemKind::Tool, Slot::Hand, Ent::Actor(p(HERO)), 0.01);
        pick.slot = Slot::Hand;
        let x = x.with(ItemId(3), pick);
        let mut f = XFrame::new(XCls::Unlock, p(HERO)).p(XEnt::Item(ItemId(2)));
        f.instrument = Some(XEnt::Item(ItemId(3)));
        let v = judge(&f, &x);
        assert!(v.ok());
        assert_eq!(v.manner, Some(XManner::Pick));
        assert_eq!(f.manner, None, "the frame is never mutated");
        assert_eq!(v.check.as_ref().map(|c| c.spec.skill), Some(SkillId::LOCKPICKING));
        let (s, _) = cost(&f, &x, &v, false).unwrap();
        assert_eq!(s, PICK_S);
        let mut y = x.clone();
        y.manual = 2.0;
        assert_eq!(cost(&f, &y, &judge(&f, &y), false).unwrap().0, PICK_S * 2.0);
    }

    #[test]
    fn search_finds_hidden_knife_with_disorder() {
        let mut k = knife();
        k.hidden = true;
        let mut x = base();
        x.items.insert(ItemId(1), k);
        let r = run(&XFrame::new(XCls::Search, p(HERO)), &x, &phys(Degree::Great), &rc(FAMILY, "search"));
        assert!(r.ok, "{r:?}");
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Known { key, .. } if key.contains("item"))));
        assert!(r.traces.iter().any(|t| t.kind == "disorder"));
    }

    #[test]
    fn break_someones_cup() {
        let cup = XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here()), 0.3).owned(p(OLGA));
        let x = base().with(ItemId(1), cup);
        let f = XFrame::new(XCls::Break, p(HERO)).p(XEnt::Item(ItemId(1)));
        let r = run(&f, &x, &phys(Degree::Failure), &rc(FAMILY, "break"));
        assert!(!r.ok);
        let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "break"));
        assert!(r.ok);
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::State { key, on: true, .. } if key == "broken")));
        assert_eq!(r.offences.first().map(|o| o.kind), Some(Offence::Damaged));
    }

    #[test]
    fn mouth_only_tie_and_tie_person() {
        let mut x = base().with(ItemId(1), knife());
        x.species.hands = 0;
        x.species.mouth = true;
        let v = judge(&XFrame::new(XCls::Tie, p(HERO)).p(XEnt::Item(ItemId(1))), &x);
        assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::NoHands));
        let v = judge(&XFrame::new(XCls::Tie, p(HERO)).p(XEnt::Person(p(OLGA))), &base());
        assert_eq!(v.delegate.map(|d| d.verb), Some("bind_prisoner".to_string()));
    }

    /// REQ-SOC-6 (DECISIONS 64): a door act lasts what it takes the actor's body, whose slow hands are in
    /// the seconds of the port already: `manual` does not slow them again.
    #[test]
    fn door_timings_are_those_of_the_body_and_bolt() {
        for (slow, manual) in [(1.0, 1.0), (2.5, 1.0), (2.5, 2.5)] {
            let mut x = base();
            x.timing = timing(&Hands(slow), p(HERO));
            x.manual = manual;
            x.keys.insert(we_contracts::keys::DoorId(1));
            x.doors.insert(we_contracts::keys::DoorId(1), XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
            let f = XFrame::new(XCls::Open, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
            let v = judge(&f, &x);
            assert!(v.ok(), "{v:?}");
            assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(2.0 * slow));
            // From outside a key turns in the lock.
            let f = XFrame::new(XCls::Lock, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
            let v = judge(&f, &x);
            assert!(v.ok(), "{v:?}");
            assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(3.0 * slow));
            // Lock from inside uses the bolt.
            x.doors.insert(we_contracts::keys::DoorId(1), XDoor { state: DoorState::Closed, inside: true, lockable: true, owner: None });
            let f = XFrame::new(XCls::Lock, p(HERO)).p(XEnt::Door(we_contracts::keys::DoorId(1)));
            let v = judge(&f, &x);
            assert!(v.ok(), "{v:?}");
            assert_eq!(cost(&f, &x, &v, false).unwrap().0, r2(1.5 * slow));
        }
    }

    /// REQ-SOC-6: no reference seconds stand in for a body nobody timed; the act does nothing and tells it.
    #[test]
    fn an_untimed_body_opens_no_door() {
        assert!(timing(&Hands(1.0), p(OLGA)).is_empty(), "the port knows the hero only");
        let door = we_contracts::keys::DoorId(1);
        let mut x = base();
        x.doors.insert(door, XDoor { state: DoorState::Closed, inside: false, lockable: true, owner: None });
        let f = XFrame::new(XCls::Open, p(HERO)).p(XEnt::Door(door));
        let ok = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "open"));
        assert!(ok.ok && ok.gaps.is_empty() && !ok.effects.is_empty(), "{ok:?}");
        x.timing = timing(&Hands(1.0), p(OLGA));
        let gap = Gap::new("timing", &["open door"]);
        assert_eq!(cost(&f, &x, &judge(&f, &x), false), Err(gap.clone()));
        let r = run(&f, &x, &phys(Degree::Success), &rc(FAMILY, "open"));
        assert!(!r.ok && r.effects.is_empty(), "{r:?}");
        assert_eq!((r.reason.as_deref(), r.gaps), (Some("gap"), vec![gap.clone()]));
        // the staged run hands the gap to the world
        let s = crate::staging::Staged::Things { f, x, roll: rc(FAMILY, "open") };
        assert_eq!(s.price(), None);
        assert_eq!(s.run_at(Degree::Success).outcome.map(|o| (o.result, o.gaps)), Some(("gap".to_string(), vec![gap])));
    }

    /// The class table quotes the door acts for the reference adult of we-body, not from a list of its own.
    #[test]
    fn the_class_table_quotes_the_body_table() {
        use we_body::timing::{DOOR_CLOSE_S, DOOR_OPEN_S, KEY_IN_LOCK_S};
        let fam = crate::family::SocialFamily::things().unwrap();
        for (cls, s) in [(XCls::Open, DOOR_OPEN_S), (XCls::Close, DOOR_CLOSE_S), (XCls::Lock, KEY_IN_LOCK_S), (XCls::Unlock, KEY_IN_LOCK_S), (XCls::Tie, 20.0)] {
            let id = we_contracts::keys::ClassId::new(format!("{FAMILY}.{}", cls.key())).unwrap();
            assert_eq!(fam.meta(&id).map(|m| m.seconds), Some(s), "{}", cls.key());
        }
    }

    #[test]
    fn give_cash_gift_lend_pay() {
        let mut x = base();
        x.cash.insert(p(HERO), 10);
        let r = run(&XFrame::new(XCls::Give, p(HERO)).p(XEnt::Cash).to(p(OLGA)).amount(3), &x, &phys(Degree::Success), &rc(FAMILY, "give"));
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Money { amount: 3, .. })), "{r:?}");
        let mut held = knife();
        held.slot = Slot::Hand;
        held.holder = Ent::Actor(p(HERO));
        held = held.owned(p(HERO));
        let x2 = base().with(ItemId(1), held);
        let g = run(&XFrame::new(XCls::Gift, p(HERO)).p(XEnt::Item(ItemId(1))).to(p(OLGA)), &x2, &phys(Degree::Success), &rc(FAMILY, "gift"));
        assert!(g.effects.iter().any(|e| matches!(e, SocEffect::Owner { to: Some(a), .. } if *a == p(OLGA))));
        assert!(g.effects.iter().any(|e| matches!(e, SocEffect::Tie { .. })));
        let l = run(&XFrame::new(XCls::Lend, p(HERO)).p(XEnt::Item(ItemId(1))).to(p(OLGA)), &x2, &phys(Degree::Success), &rc(FAMILY, "lend"));
        assert!(!l.effects.iter().any(|e| matches!(e, SocEffect::Owner { .. })));
        assert!(l.effects.iter().any(|e| matches!(e, SocEffect::Obligation { due_min: Some(d), .. } if *d == LOAN_DUE_MIN)));
        let mut x3 = base();
        x3.cash.insert(p(HERO), 10);
        x3.debts.push(Debt { debtor: p(HERO), creditor: p(OLGA), good: None, amount: 5 });
        let pay = run(&XFrame::new(XCls::Pay, p(HERO)).to(p(OLGA)), &x3, &phys(Degree::Success), &rc(FAMILY, "pay"));
        assert!(pay.effects.iter().any(|e| matches!(e, SocEffect::Settle { amount: 5, .. })), "{pay:?}");
    }

    #[test]
    fn steal_unseen_cup() {
        let cup = XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here()), 0.3).owned(p(OLGA));
        let x = base().with(ItemId(1), cup);
        let r = run(&XFrame::new(XCls::Steal, p(HERO)).p(XEnt::Item(ItemId(1))), &x, &phys(Degree::Success), &rc(FAMILY, "steal"));
        assert!(r.ok, "{r:?}");
        assert!(r.detected.is_empty());
        let o = r.offences.first().unwrap();
        assert_eq!((o.kind, o.actor, o.victim.clone()), (Offence::Stole, p(HERO), Some(Ent::Actor(p(OLGA)))));
    }

    #[test]
    fn buy_below_floor_refused() {
        let mut x = base();
        x.present_sellers = true;
        x.cash.insert(p(HERO), 10);
        x.things.insert(p(OLGA), BTreeMap::from([("soap".to_string(), 4)]));
        x.prices.insert("soap".into(), 4);
        let f = XFrame::new(XCls::Buy, p(HERO)).p(XEnt::Counted(we_contracts::keys::GoodId::new("soap").expect("valid key"))).src(XEnt::Person(p(OLGA))).amount(1);
        let mut f1 = f.clone();
        f1.amount = None;
        // A named price of 1 is below the floor (0.85 x 4 = 3).
        let mut x1 = x.clone();
        x1.store.deals.insert((p(HERO), p(OLGA), "soap".into()), 1);
        let v = judge(&f1, &x1);
        assert_eq!(v.refusal.map(|r| r.reason), Some(XReason::Refused));
        let v = judge(&f1, &x);
        assert!(v.ok(), "{v:?}");
    }

    #[test]
    fn share_nine_among_three() {
        let mut x = base();
        x.present = vec![p(HERO), p(2), p(3)];
        x.cash.insert(p(HERO), 9);
        let r = run(&XFrame::new(XCls::Share, p(HERO)).p(XEnt::Cash), &x, &phys(Degree::Success), &rc(FAMILY, "share"));
        let out: u32 = r.effects.iter().filter_map(|e| if let SocEffect::Money { amount, .. } = e { Some(*amount) } else { None }).sum();
        assert_eq!(out, 6);
    }

    #[test]
    fn weigh_estimates_in_weight_bands() {
        let mut sack = XItem::new("sack", ItemKind::Container, Slot::Place, Ent::Place(here()), 10.0);
        sack.size = Some(ItemSize::Medium);
        let x = base().with(ItemId(1), sack);
        let r = run(&XFrame::new(XCls::Weigh, p(HERO)).p(XEnt::Item(ItemId(1))), &x, &phys(Degree::Success), &rc(FAMILY, "weigh"));
        assert!(r.effects.iter().any(|e| matches!(e, SocEffect::Estimate { est, .. } if est.bucket == crate::knowledge::bucket(crate::knowledge::Scale::WeightHand, 10.0, 0))));
    }

    #[test]
    fn determinism() {
        let mut k = knife();
        k.hidden = true;
        let mut x = base();
        x.items.insert(ItemId(1), k);
        let phys = JudgePhysics::new(WorldSeed(3)).with_sheet(p(HERO), 30.0, &[(SkillId::ATTENTION, 50)]);
        let f = XFrame::new(XCls::Search, p(HERO));
        assert_eq!(run(&f, &x, &phys, &rc(FAMILY, "search")), run(&f, &x, &phys, &rc(FAMILY, "search")));
    }

    #[test]
    fn haggle_band_and_price_at() {
        assert_eq!(band(4), (4, 3, 6));
        let (fair, floor, ask) = price_at(10, 1.0, 50, 30, 30);
        assert!(floor <= fair && fair <= ask);
    }

    #[test]
    fn offer_rows_sorted_and_judged() {
        let x = base().with(ItemId(1), knife());
        let rows = offer(&x);
        assert!(rows.iter().any(|r| r.cls == "things_exchange.take"));
        assert_eq!(rows, offer(&x));
    }
}

// =============================================================================================
// talk and society
// =============================================================================================
mod talk_t {
    use super::*;
    use crate::talk::*;
    use we_contracts::scales::HearLevel;

    fn facts() -> TFacts {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        x
    }

    #[test]
    fn whisper_delegates_with_volume() {
        let x = facts();
        match decompose(&TFrame::new(TCls::Whisper, p(1), Some(p(2))), &x) {
            TPlan::Delegate(d) => {
                assert_eq!(d.to, Subsystem::Speech);
                assert_eq!(d.args.get("volume").map(String::as_str), Some("whisper"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn beast_threaten_posture_and_oath_not_for_kind() {
        let mut x = facts();
        x.actor.speaks = false;
        assert_eq!(decompose(&TFrame::new(TCls::Threaten, p(1), Some(p(2))), &x), TPlan::Plan(vec![we_acts::Prim::Posture]));
        assert!(judge(&TFrame::new(TCls::Shout, p(1), None), &x).ok());
        assert_eq!(judge(&TFrame::new(TCls::Oath, p(1), None), &x).refusal.map(|r| r.reason), Some(TReason::NotForKind));
    }

    #[test]
    fn judge_body_gates() {
        let mut x = facts();
        x.actor.air = false;
        assert_eq!(judge(&TFrame::new(TCls::Request, p(1), Some(p(2))), &x).refusal.map(|r| r.reason), Some(TReason::NoAir));
        let mut x = facts();
        x.actor.voice = false;
        assert_eq!(judge(&TFrame::new(TCls::Sing, p(1), None), &x).refusal.map(|r| r.reason), Some(TReason::NoVoice));
        let mut x = facts();
        x.actor.mobile = false;
        assert_eq!(judge(&TFrame::new(TCls::Bow, p(1), Some(p(2))), &x).refusal.map(|r| r.reason), Some(TReason::CannotMove));
        let mut x = facts();
        if let Some(r) = x.recipient.as_mut() {
            r.dist_m = 5.0;
        }
        assert_eq!(judge(&TFrame::new(TCls::Hug, p(1), Some(p(2))), &x).refusal.map(|r| r.reason), Some(TReason::TooFar));
    }

    #[test]
    fn exile_without_authority_hollow() {
        let mut x = facts();
        x.authority = Some(false);
        let v = judge(&TFrame::new(TCls::Exile, p(1), Some(p(2))), &x);
        assert!(v.ok() && v.hollow);
        let o = outcome(&TFrame::new(TCls::Exile, p(1), Some(p(2))), &x, &v, &TRaw::default());
        assert_eq!(o.result, "hollow");
        assert!(!o.effects.iter().any(|e| matches!(e, SocEffect::Record(_))));
    }

    #[test]
    fn judge_cost_process_sedentary_and_speech_slower() {
        let x = facts();
        let (s, met, process) = cost(&TFrame::new(TCls::Judge, p(1), Some(p(2))), &x);
        assert!(process && met == Met::Sedentary && s > 0.0);
        let mut y = facts();
        y.actor.speech = Some(0.5);
        assert!(cost(&TFrame::new(TCls::Request, p(1), Some(p(2))), &y).0 > cost(&TFrame::new(TCls::Request, p(1), Some(p(2))), &x).0);
    }

    #[test]
    fn insult_heard_vs_noise() {
        let mut x = facts();
        x.audience.push(TWitness { id: p(3), hears: Some(HearLevel::Words), sees: true });
        let f = TFrame::new(TCls::Insult, p(1), Some(p(2)));
        let v = judge(&f, &x);
        assert_eq!(v.quals.first().map(|q| q.kind), Some(Offence::Insulted));
        let o = outcome(&f, &x, &v, &TRaw::default());
        assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Insulted));
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Grudge, .. } if *w == p(2))));
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Respect, .. } if *w == p(3))));
        let mut y = facts();
        if let Some(r) = y.recipient.as_mut() {
            r.hears = Some(HearLevel::Noise);
        }
        let o = outcome(&f, &y, &judge(&f, &y), &TRaw::default());
        assert_eq!(o.result, "unheard");
        assert!(o.law.is_empty());
    }

    #[test]
    fn marry_agent_pending_then_accept() {
        let mut x = facts();
        if let Some(r) = x.recipient.as_mut() {
            r.agent = true;
        }
        let f = TFrame::new(TCls::Marry, p(1), Some(p(2)));
        let phys = FixedPhysics::degree(Degree::Success);
        let (_, o) = run(&f, &x, &phys, &rc(FAMILY, "marry")).unwrap();
        assert_eq!(o.result, "pending");
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Proposal && r.proposal == Some(RecordKind::Marriage))));
        // Accept without rite -> betrothal, with rite -> marriage.
        let mut y = TFacts::new(TActor::person(p(2)));
        y.pending = Some(Pending { id: 9, cls: TCls::Marry, proposal: Some(RecordKind::Marriage), from: p(1), to: p(2), topic: None, authority: false });
        let fa = TFrame::new(TCls::Accept, p(2), None);
        let o = outcome(&fa, &y, &judge(&fa, &y), &TRaw::default());
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Betrothal)));
        y.rite = true;
        let o = outcome(&fa, &y, &judge(&fa, &y), &TRaw::default());
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Record(r) if r.kind == RecordKind::Marriage && r.answer_to == Some(9))));
    }

    #[test]
    fn refuse_lawful_order_disobeyed() {
        let mut y = TFacts::new(TActor::person(p(2)));
        y.pending = Some(Pending { id: 1, cls: TCls::Order, proposal: None, from: p(1), to: p(2), topic: None, authority: true });
        let f = TFrame::new(TCls::Refuse, p(2), None);
        let o = outcome(&f, &y, &judge(&f, &y), &TRaw::default());
        assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Disobeyed));
    }

    #[test]
    fn unwanted_kiss() {
        let mut x = facts();
        if let Some(r) = x.recipient.as_mut() {
            r.close = -10;
            r.dist_m = 0.5;
        }
        let f = TFrame::new(TCls::Kiss, p(1), Some(p(2)));
        let phys = FixedPhysics::degree(Degree::Success);
        let (_, o) = run(&f, &x, &phys, &rc(FAMILY, "kiss")).unwrap();
        assert_eq!(o.result, "unwanted");
        assert_eq!(o.law.first().map(|l| l.kind), Some(Offence::Insulted));
        assert_eq!(o.traces.len(), 2);
    }

    #[test]
    fn flatter_deterministic_and_ok() {
        let x = facts();
        let f = TFrame::new(TCls::Flatter, p(1), Some(p(2)));
        let phys = FixedPhysics::degree(Degree::Great);
        let a = run(&f, &x, &phys, &rc(FAMILY, "flatter")).unwrap();
        assert_eq!(a.1.result, "ok");
        assert_eq!(a, run(&f, &x, &phys, &rc(FAMILY, "flatter")).unwrap());
    }

    #[test]
    fn request_with_trust_agreed() {
        let mut x = facts();
        if let Some(r) = x.recipient.as_mut() {
            r.trust = 10;
        }
        let f = TFrame::new(TCls::Request, p(1), Some(p(2)));
        let (_, o) = run(&f, &x, &FixedPhysics::degree(Degree::Success), &rc(FAMILY, "request")).unwrap();
        assert_eq!(o.result, "agreed");
    }

    #[test]
    fn snub_on_ignored_greeting() {
        let mut x = facts();
        if let Some(r) = x.recipient.as_mut() {
            r.ignores = true;
        }
        let f = TFrame::new(TCls::Greet, p(1), Some(p(2)));
        let o = outcome(&f, &x, &judge(&f, &x), &TRaw::default());
        assert_eq!(o.result, "snub");
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { who: Ent::Actor(w), axis: TieAxis::Respect, delta: -2, .. } if *w == p(1))));
    }

    #[test]
    fn qualify_insult_misdemeanour() {
        let e = LawEvent::new(Offence::Insulted, p(1), Some(Ent::Actor(p(2))));
        assert_eq!(qualify_all(&[e], &[p(3)])[0].step, "misdemeanour");
    }

    #[test]
    fn class_counts() {
        assert_eq!(TCls::ALL.len(), 45);
        assert_eq!(TCls::ALL.iter().filter(|c| class(**c).delegate.is_some()).count(), 14);
    }
}

// =============================================================================================
// play, art and faith
// =============================================================================================
mod paf_t {
    use super::*;
    use crate::paf::*;

    #[test]
    fn catalogue_sound() {
        assert!(data_errors().is_empty(), "{:?}", data_errors());
        let c = catalogue();
        assert!(c.len() >= 60);
        assert_eq!(c.len(), 73);
        for k in c {
            assert!(k.id().starts_with("play_art_faith."));
            assert!(!k.plan.is_empty() || k.delegate.is_some(), "{}", k.name);
        }
        for code in ["12", "13", "14"] {
            assert!(c.iter().any(|k| k.atus.starts_with(code)), "atus {code}");
        }
        let del = |n: &str| class(n).and_then(|c| c.delegate.clone()).map(|d| d.family);
        assert_eq!(del("sing").as_deref(), Some("talk_society"));
        assert_eq!(del("draw").as_deref(), Some("knowledge"));
        assert_eq!(del("play_with_child").as_deref(), Some("body_care"));
        assert!(!traces_table().is_empty());
        assert!(!society_table().is_empty());
        for k in c {
            for t in &k.traces {
                assert!(traces_table().contains_key(t), "trace {t}");
            }
            for s in &k.society {
                assert!(society_table().contains_key(s), "society {s}");
            }
        }
    }

    #[test]
    fn customs_every_kind_has_festivals_and_burial() {
        for k in FaithKind::ALL {
            let c = customs_of("f1", k.key(), 7, None).unwrap();
            assert!(!c.festivals.is_empty(), "{}", k.key());
            assert!(!c.burial.is_empty(), "{}", k.key());
        }
        assert!(customs_of("f1", "no_such", 7, None).is_none());
    }

    #[test]
    fn customs_deterministic_and_seed_dependent() {
        assert_eq!(customs_of("f1", "earth_cult", 3, None), customs_of("f1", "earth_cult", 3, None));
        let lists: BTreeSet<Vec<String>> = (0..12).map(|s| customs_of("f1", "earth_cult", s, None).unwrap().festivals.iter().map(|f| f.key.clone()).collect()).collect();
        assert!(lists.len() > 1);
        let mut o = customs_of("f1", "earth_cult", 3, None).unwrap();
        o.fast_days = 99;
        assert_eq!(customs_of("f1", "earth_cult", 3, Some(&o)).unwrap().fast_days, 99);
    }

    #[test]
    fn festival_on_and_omen() {
        let c = customs_of("f1", "sky_cult", 1, None).unwrap();
        let f0 = &c.festivals[0];
        assert_eq!(festival_on(&c, f0.at, 360.0).map(|f| f.key.clone()), Some(f0.key.clone()));
        assert_eq!(omen_of(4, -1), "unclear");
        assert!(["good", "bad"].contains(&omen_of(4, 2)));
    }

    fn f(cls: &str) -> PafFrame {
        PafFrame::new(cls, p(1))
    }

    #[test]
    fn judge_spec_cases() {
        let x = PafFacts::default();
        assert_eq!(judge(&f("no_such"), &x), Some(PReason::Unknown));
        let mut y = x.clone();
        y.flags.insert("legs".into(), false);
        assert_eq!(judge(&f("dance"), &y), Some(PReason::Legs));
        let mut y = x.clone();
        y.flags.insert("awake".into(), false);
        assert_eq!(judge(&f("dance"), &y), Some(PReason::Awake));
        let mut y = x.clone();
        y.hands_free = Some(1);
        assert_eq!(judge(&f("juggle"), &y), Some(PReason::Hands2));
        let mut y = x.clone();
        y.caps = Some([Caps::Any, Caps::Legs, Caps::Voice].into_iter().collect());
        assert_eq!(judge(&f("pray"), &y), Some(PReason::Species));
        assert_eq!(judge(&f("beast_play"), &y), None);
        let mut y = x.clone();
        y.partners = Some(vec![]);
        assert_eq!(judge(&f("race"), &y), Some(PReason::Partner));
        y.partners = Some(vec![p(2)]);
        assert_eq!(judge(&f("race"), &y), None);
        let mut y = x.clone();
        y.partners = Some(vec![p(2)]);
        y.have = Some(BTreeSet::new());
        assert_eq!(judge(&f("dice"), &y), Some(PReason::NoInstrument));
        y.have = Some(["pebbles".to_string()].into_iter().collect());
        assert_eq!(judge(&f("dice"), &y), None);
    }

    #[test]
    fn bury_living_and_corpse() {
        let mut x = PafFacts::default();
        let mut fr = f("bury");
        fr.patient = Some(Ent::Actor(p(2)));
        x.flags.insert("patient_dead".into(), false);
        assert_eq!(judge(&fr, &x), Some(PReason::PatientDead));
        x.flags.insert("patient_dead".into(), true);
        x.kinds.insert(Ent::Actor(p(2)), EKind::Corpse);
        assert_eq!(judge(&fr, &x), None);
    }

    #[test]
    fn offering_under_philosophy_strange() {
        let mut x = PafFacts::default();
        x.customs = customs_of("f", "philosophy", 1, None);
        let mut fr = f("offering");
        fr.material = Some(Ent::Item(ItemId(1)));
        assert_eq!(judge(&fr, &x), None);
        let c = class("offering").unwrap();
        let st = state_of(c, &fr, &x, variant_of(c, &fr, &x).as_deref());
        assert!(conditions(c, &fr, &x, st).contains("custom_strange"));
    }

    #[test]
    fn pilgrimage_destination_known() {
        let mut x = PafFacts::default();
        x.customs = customs_of("f", "earth_cult", 1, None);
        x.flags.insert("destination_known".into(), false);
        assert_eq!(judge(&f("pilgrimage"), &x), Some(PReason::DestinationKnown));
        let mut fr = f("pilgrimage");
        let sacred = x.customs.as_ref().unwrap().sacred[0].key.clone();
        fr.topic = Some(sacred);
        assert_eq!(judge(&fr, &x), None);
    }

    #[test]
    fn bury_variant_by_custom_and_strange_manner() {
        let mut cu = customs_of("f", "earth_cult", 1, None).unwrap();
        cu.burial = vec!["cremate".into(), "inhume".into()];
        let mut x = PafFacts::default();
        x.customs = Some(cu.clone());
        x.place = Some(["fire".to_string(), "ground".to_string()].into_iter().collect());
        x.have = Some(["fuel".to_string()].into_iter().collect());
        let c = class("bury").unwrap();
        let mut fr = f("bury");
        fr.patient = Some(Ent::Actor(p(2)));
        assert_eq!(variant_of(c, &fr, &x).as_deref(), Some("cremate"));
        cu.burial = vec!["inhume".into()];
        x.customs = Some(cu);
        fr.manner = Some("cremate".into());
        let v = variant_of(c, &fr, &x);
        assert_eq!(state_of(c, &fr, &x, v.as_deref()), Some(CustomState::Strange));
    }

    #[test]
    fn festival_adds_steps() {
        let mut x = PafFacts::default();
        let cu = customs_of("f", "earth_cult", 2, None).unwrap();
        x.year_frac = Some(cu.festivals[0].at);
        x.customs = Some(cu);
        let c = class("celebrate").unwrap();
        let base = c.plan.len();
        assert!(plan_of(c, &f("celebrate"), &x).len() > base);
    }

    #[test]
    fn fast_and_pilgrimage_durations() {
        let mut cu = customs_of("f", "one_god", 1, None).unwrap();
        cu.fast_days = 3;
        let mut x = PafFacts::default();
        x.customs = Some(cu);
        let c = class("fast").unwrap();
        let k = cost(c, &f("fast"), &x, None).unwrap();
        assert_eq!(k.minutes, 4320.0);
        assert!(k.process && k.passive);
        let pc = class("pilgrimage").unwrap();
        x.dest_km = Some(80.0);
        let a = cost(pc, &f("pilgrimage"), &x, None).unwrap().minutes;
        x.dest_km = Some(40.0);
        let b = cost(pc, &f("pilgrimage"), &x, None).unwrap().minutes;
        assert!(a > b);
    }

    #[test]
    fn checks_race_archery_pray() {
        let mut x = PafFacts::default();
        x.partners = Some(vec![p(2)]);
        let race = class("race").unwrap();
        assert!(matches!(check_of(race, &f("race"), &x, &BTreeSet::new()), PCheck::Opposed(_)));
        let y = PafFacts::default();
        let arch = class("archery_contest").unwrap();
        assert!(matches!(check_of(arch, &f("archery_contest"), &y, &BTreeSet::new()), PCheck::Skill(_)));
        let pray = class("pray").unwrap();
        assert!(!matches!(check_of(pray, &f("pray"), &y, &BTreeSet::new()), PCheck::None) || pray.skill.is_none());
        let topic = topic_skill("a wrestling bout");
        assert_eq!(topic, Some(SkillId::WRESTLING));
    }

    #[test]
    fn an_opponent_without_a_sheet_is_a_gap_not_a_plain_check() {
        let sheets = |ids: &[u64]| ids.iter().fold(JudgePhysics::new(WorldSeed(3)), |ph, i| ph.with_sheet(p(*i), 30.0, &[(SkillId::ATHLETICS, 50)]));
        let mut x = PafFacts::default();
        x.partners = Some(vec![p(2)]);
        let roll = rc("play_art_faith", "race");
        let r = resolve(&f("race"), &x, &sheets(&[1]), &roll);
        assert_eq!(r.gaps, vec![Gap::new("sheet", &["skill"])], "{r:?}");
        let r = resolve(&f("race"), &x, &sheets(&[1, 2]), &roll);
        assert!(r.gaps.is_empty(), "{r:?}");
        // Nobody to run against is known: the actor rolls alone.
        let r = resolve(&f("race"), &PafFacts::default(), &sheets(&[1]), &roll);
        assert!(r.gaps.is_empty() && r.degree.is_some(), "{r:?}");
    }

    #[test]
    fn grade_rules() {
        let dice = class("dice").unwrap();
        assert_eq!(grade_of(dice, Some(2), Some(true), false), Grade::Win);
        let pray = class("pray").unwrap();
        assert_eq!(grade_of(pray, None, None, true), Grade::FullCustom);
        assert_eq!(grade_of(pray, Some(1), None, false), Grade::Part);
        assert_eq!(grade_of(pray, Some(-1), None, false), Grade::Fail);
    }

    #[test]
    fn resolve_dice_stake_and_gamble_rumour() {
        let mut x = PafFacts::default();
        x.partners = Some(vec![p(2)]);
        x.bans.insert("gamble".into());
        let mut fr = f("dice");
        fr.material = Some(Ent::Item(ItemId(4)));
        let phys = FixedPhysics::degree(Degree::Success);
        let r = resolve(&fr, &x, &phys, &rc(FAMILY, "dice"));
        assert_eq!(r.grade, Some(Grade::Win));
        // The stake goes to the winner's hand and is his; the lost one to the other player.
        let stake = |r: &PResult| -> Vec<SocEffect> { r.effects.iter().filter(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. })).cloned().collect() };
        let to = |a: ActorId| {
            let item = Ent::Item(ItemId(4));
            vec![SocEffect::Item { item: item.clone(), from: None, to: Ent::Actor(a), slot: Some("hand".into()) }, SocEffect::Owner { item, to: Some(a) }]
        };
        assert_eq!(stake(&r), to(p(1)));
        let lost = FixedPhysics { versus_won: Some(false), ..FixedPhysics::degree(Degree::Failure) };
        assert_eq!(stake(&resolve(&fr, &x, &lost, &rc(FAMILY, "dice"))), to(p(2)));
        assert!(r.quals.iter().any(|q| q.key == "gamble" && q.event.is_none()));
        assert_eq!(r, resolve(&fr, &x, &phys, &rc(FAMILY, "dice")));
    }

    /// Tricks are rolled against who watches them: he is no partner, so the rows for the audience are his.
    #[test]
    fn tricks_are_against_a_spectator_who_stays_in_the_audience() {
        let x = PafFacts { audience: Some(vec![p(1), p(2), p(3)]), ..PafFacts::default() };
        let c = class("tricks").unwrap();
        assert_eq!(opponent(c, &f("tricks"), &x), Some(p(2)));
        assert!(matches!(check_of(c, &f("tricks"), &x, &BTreeSet::new()), PCheck::Opposed(s) if s.opponent == Some(p(2))));
        // A game that needs a partner is not played against somebody who only watches.
        assert_eq!(opponent(class("dice").unwrap(), &f("dice"), &x), None);
        let moods = |won: bool, d: Degree| {
            let phys = FixedPhysics { versus_won: Some(won), ..FixedPhysics::degree(d) };
            let r = resolve(&f("tricks"), &x, &phys, &rc(FAMILY, "tricks"));
            let rows: Vec<(Ent, String, String)> = r.effects.iter().filter_map(|e| match e {
                SocEffect::Fx { who, what, key, delta } if what == FxWhat::Mood.key() => Some((who.clone(), key.clone(), delta.clone())),
                _ => None,
            }).collect();
            (r.grade, rows)
        };
        let row = |n: u64, key: &str, delta: &str| (Ent::Actor(p(n)), key.to_string(), delta.to_string());
        assert_eq!(moods(true, Degree::Great), (Some(Grade::Win), vec![row(2, "p", "improve"), row(3, "p", "improve"), row(2, "a", "up"), row(3, "a", "up")]));
        assert_eq!(moods(false, Degree::Failure), (Some(Grade::Lose), vec![row(1, "p", "worsen")]));
    }

    #[test]
    fn resolve_delegate_and_refusal_cost() {
        let x = PafFacts::default();
        let r = resolve(&f("sing"), &x, &FixedPhysics::degree(Degree::Success), &rc(FAMILY, "sing"));
        assert_eq!(r.done, None);
        assert!(r.delegate.is_some());
        let mut y = x.clone();
        y.flags.insert("awake".into(), false);
        let r = resolve(&f("dance"), &y, &FixedPhysics::degree(Degree::Success), &rc(FAMILY, "dance"));
        assert_eq!((r.done, r.minutes), (Some(false), 0.0));
    }

    #[test]
    fn divine_omen_seeded() {
        let mut x = PafFacts::default();
        x.customs = customs_of("f", "sky_cult", 1, None);
        let r = resolve(&f("divine"), &x, &FixedPhysics::degree(Degree::Great), &rc(FAMILY, "divine"));
        assert!(matches!(r.omen.as_deref(), Some("good") | Some("bad")));
        let r = resolve(&f("divine"), &x, &FixedPhysics::degree(Degree::Failure), &rc(FAMILY, "divine"));
        assert_eq!(r.omen.as_deref(), Some("unclear"));
    }

    #[test]
    fn offer_rows_by_cues() {
        let cues: BTreeSet<String> = ["festival_today".to_string(), "partner_near".to_string()].into_iter().collect();
        let rows = offer_rows(&cues, &PafFacts::default());
        assert!(rows.iter().any(|r| r.cls == "play_art_faith.celebrate"));
        assert!(rows.windows(2).all(|w| w[0].score >= w[1].score));
    }
}

// =============================================================================================
// family adapters
// =============================================================================================
mod family_t {
    use crate::family::*;
    use we_acts::ActFamily;

    #[test]
    fn six_families_build_and_register() {
        let fams = SocialFamily::all().unwrap();
        assert_eq!(fams.len(), 6);
        let mut total = 0;
        for f in &fams {
            assert!(!f.classes().is_empty());
            for c in f.classes() {
                assert!(c.id.as_str().starts_with(f.id().as_str()));
                assert!(!c.plan.is_empty());
            }
            total += f.classes().len();
        }
        assert!(total > 200, "{total}");
        let mut reg = we_acts::Families::new();
        register_all(&mut reg, &fams).unwrap();
    }

    #[test]
    fn trace_kinds_map() {
        use we_contracts::effect::TraceKind;
        assert_eq!(trace_kind("footprints"), TraceKind::Footprint);
        assert_eq!(trace_kind("pyre_ash"), TraceKind::Ash);
        assert_eq!(trace_kind("blood_stain"), TraceKind::Blood);
    }
}

// =============================================================================================
// invariants (property tests)
// =============================================================================================
mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn customs_always_deterministic(seed in 0u64..10_000, k in 0usize..7) {
            let kind = crate::paf::FaithKind::ALL[k].key();
            let a = crate::paf::customs_of("faith", kind, seed, None).unwrap();
            prop_assert_eq!(&a, &crate::paf::customs_of("faith", kind, seed, None).unwrap());
            for f in &a.festivals {
                prop_assert!((0.0..1.0).contains(&f.at));
                prop_assert!(f.days >= 1);
            }
        }

        #[test]
        fn paf_cost_within_bounds(tempo in 0.1f64..5.0, idx in 0usize..73) {
            let c = &crate::paf::catalogue()[idx];
            let mut x = crate::paf::PafFacts::default();
            x.tempo = tempo;
            let f = crate::paf::PafFrame::new(&c.name, p(1));
            if let Some(k) = crate::paf::cost(c, &f, &x, None) {
                prop_assert!(k.minutes >= c.work_min.1 - 1e-9 || c.variants.values().any(|v| v.work_min.is_some()));
                prop_assert!(k.minutes <= c.work_min.2 + 1e-9 || c.variants.values().any(|v| v.work_min.is_some()));
            }
        }

        #[test]
        fn band_is_ordered(fair in 1u32..100_000) {
            let (f, lo, hi) = crate::things::band(fair);
            prop_assert!(lo <= f && f <= hi);
        }

        #[test]
        fn talk_cost_positive(speech in 0.0f64..1.0, pace in 0.01f64..3.0, i in 0usize..45) {
            let cls = crate::talk::TCls::ALL[i];
            let mut x = crate::talk::TFacts::new(crate::talk::TActor::person(p(1)));
            x.actor.speech = Some(speech);
            x.pace = pace;
            let (s, _, _) = crate::talk::cost(&crate::talk::TFrame::new(cls, p(1), Some(p(2))), &x);
            prop_assert!(s.is_finite() && s > 0.0);
        }
    }
}
