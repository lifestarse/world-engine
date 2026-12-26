//! Spec test ports, pass 2 (s13 3.4, 4.4, 5.4, 7.4): the cases not covered by 'tests'.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp, clippy::field_reassign_with_default)]

use crate::common::*;
use we_core::id::{ActorId, ItemId, PersonId};
use we_core::scale::Degree;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn rc(fam: &str, cls: &str) -> RollCtx {
    RollCtx::new(fam, cls, p(1), None, 1000, 7)
}

// =============================================================================================
// violence (s13 3.4)
// =============================================================================================
mod violence_spec {
    use super::*;
    use crate::violence::*;
    use we_contracts::keys::DoorId;
    use we_contracts::scales::DoorState;

    fn facts_with(patient: VPatient) -> VFacts {
        let mut x = VFacts::new(VActor::person(p(1)));
        x.timing = Timing::of(&crate::tests::Hands(1.0), p(1));
        x.patient = Some(patient);
        x
    }
    fn fr(c: VCls) -> VFrame {
        VFrame::new(c, p(1), Some(Ent::Actor(p(2))))
    }

    #[test]
    fn captive_held_bind_delegates_to_bind_prisoner() {
        let mut v = VPatient::person(p(2), 0.5);
        v.captive = Captive::Held;
        let mut x = facts_with(v);
        x.actor.held.push(Thing::new(Ent::Item(ItemId(9))).with(ThingProp::Cordage));
        let r = judge(&fr(VCls::Bind), &x);
        assert!(r.ok, "{r:?}");
        let d = r.delegate.expect("delegate");
        assert_eq!(d.verb, "bind_prisoner");
    }

    #[test]
    fn execute_free_victim_delegates_strike_bound_sentenced_no_quals() {
        let x = facts_with(VPatient::person(p(2), 0.5));
        let r = judge(&fr(VCls::Execute), &x);
        assert_eq!(r.delegate.map(|d| d.verb), Some("strike".to_string()));
        let mut v = VPatient::person(p(2), 0.5);
        v.bound = true;
        let mut y = facts_with(v);
        y.sentence = true;
        let r = judge(&fr(VCls::Execute), &y);
        assert!(r.ok && r.delegate.is_none(), "{r:?}");
        assert!(r.quals.is_empty(), "{:?}", r.quals);
    }

    #[test]
    fn beast_can_choke_with_jaws_but_not_bind() {
        let mut a = VActor::person(p(1));
        a.beast = true;
        a.hands = 0;
        a.hands_free = Some(0);
        a.jaws = true;
        let mut x = VFacts::new(a);
        let mut v = VPatient::person(p(2), 0.5);
        v.asleep = true;
        x.patient = Some(v);
        let r = judge(&fr(VCls::Choke), &x);
        assert!(r.ok, "{r:?}");
        let r = judge(&fr(VCls::Bind), &x);
        assert_eq!(r.refusal.map(|r| r.reason), Some(VReason::NoHandsKind));
    }

    #[test]
    fn poison_with_toxin_and_bread_owned_by_b() {
        let mut x = facts_with(VPatient::person(p(2), 0.5));
        let mut tox = Thing::new(Ent::Item(ItemId(5))).with(ThingProp::Toxic);
        tox.substance = Some("hemlock".into());
        x.actor.held.push(tox);
        let mut bread = Thing::new(Ent::Item(ItemId(6))).with(ThingProp::Edible);
        bread.owner = Some(p(2));
        x.material = Some(bread);
        let mut f = VFrame::new(VCls::Poison, p(1), None);
        f.material = Some(Ent::Item(ItemId(6)));
        let r = judge(&f, &x);
        assert!(r.ok, "{r:?}");
        // The victim is the owner of the vehicle.
        assert_eq!(r.quals.first().and_then(|q| q.victim.clone()), Some(Ent::Actor(p(2))));
    }

    /// s13 3.3: a seeing witness makes the hidden act very hard, and the contest rolls that spec.
    #[test]
    fn a_watched_poisoning_or_ambush_rolls_the_spec_of_its_class() {
        use we_core::id::WorldSeed;
        use we_core::scale::{Difficulty, SkillId};
        let phys = JudgePhysics::new(WorldSeed(3)).with_sheet(p(1), 30.0, &[(SkillId::STEALTH, 60)]).with_sheet(p(3), 30.0, &[(SkillId::ATTENTION, 30)]);
        for cls in [VCls::Poison, VCls::Ambush] {
            let mut x = facts_with(VPatient::person(p(2), 3.0));
            let mut tox = Thing::new(Ent::Item(ItemId(5))).with(ThingProp::Toxic);
            tox.substance = Some("hemlock".into());
            x.actor.held.push(tox);
            x.witnesses.push(Witness { id: p(3), sees: true, hears: false, guarding: false });
            let mut lower = 0;
            for n in 0..200 {
                let roll = RollCtx::new("violence", cls.key(), p(1), None, 1000, n);
                let at = |d: Difficulty| phys.stealth_vs_attention(p(1), p(3), false, &CheckSpec::plain(SkillId::STEALTH, d), &roll.key(&format!("hide.{}", actor_key(p(3))))).unwrap().0;
                let kit = VKit { phys: &phys, body: &SimpleBlows { dice: None }, roll: roll.clone() };
                let raw = execute(&fr(cls), &x, &kit).unwrap();
                assert_eq!(raw.degree, Some(at(Difficulty::VeryHard).value()), "{cls:?} {n}");
                lower += usize::from(at(Difficulty::VeryHard) < at(Difficulty::Average));
            }
            assert!(lower > 0, "{cls:?}: the spec changed no roll");
        }
    }

    fn door_place(x: &mut VFacts) {
        x.place.door = Some(VDoor { id: Ent::Door(DoorId(3)), state: DoorState::Open, lockable: true, key_ok: Some(true), strength_n: None, strength_missing: Vec::new(), space: None });
    }

    #[test]
    fn lock_in_seconds_is_close_door_plus_key_in_lock() {
        let mut v = VPatient::person(p(2), 3.0);
        v.beyond = true;
        v.asleep = true;
        let mut x = facts_with(v);
        door_place(&mut x);
        let c = cost(&fr(VCls::LockIn), &x).unwrap();
        let t = &x.timing;
        assert_eq!(c.seconds, t.close_door_s.unwrap() + t.key_in_lock_s.unwrap());
        // Only lock_in uses the door unit.
        for k in VCls::ALL {
            if *k != VCls::LockIn {
                assert_ne!(class(*k).work.0, WorkUnit::Door, "{}", k.key());
            }
        }
        // Executes to a locked door.
        let phys = FixedPhysics::degree(Degree::Success);
        let blows = SimpleBlows { dice: None };
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "lock_in") };
        let (_, o) = run(&fr(VCls::LockIn), &x, &kit);
        let o = o.unwrap();
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Door { to: DoorState::Locked, .. })), "{:?}", o.effects);
    }

    #[test]
    fn lock_in_missing_timing_is_a_gap() {
        let mut x = facts_with(VPatient::person(p(2), 3.0));
        door_place(&mut x);
        x.timing.key_in_lock_s = None;
        let g = cost(&fr(VCls::LockIn), &x).unwrap_err();
        assert_eq!(g.missing, vec!["key in lock".to_string()]);
    }

    #[test]
    fn guard_is_a_process() {
        let x = facts_with(VPatient::person(p(2), 3.0));
        let c = cost(&fr(VCls::Guard), &x).unwrap();
        assert!(c.process);
        let phys = FixedPhysics::degree(Degree::Success);
        let blows = SimpleBlows { dice: None };
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "guard") };
        let (_, o) = run(&fr(VCls::Guard), &x, &kit);
        assert!(o.unwrap().process.is_some());
    }

    #[test]
    fn disarm_asleep_armed_knife_took_knife() {
        let mut v = VPatient::person(p(2), 0.5);
        v.asleep = true;
        let mut knife = Thing::new(Ent::Item(ItemId(7)));
        knife.weapon = Some(WeaponClass::Knife);
        v.armed.push(knife);
        let x = facts_with(v);
        let phys = FixedPhysics::degree(Degree::Success);
        let blows = SimpleBlows { dice: None };
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "disarm") };
        let raw = execute(&fr(VCls::Disarm), &x, &kit).unwrap();
        assert_eq!(raw.took, vec![Ent::Item(ItemId(7))]);
        let o = outcome(&fr(VCls::Disarm), &x, &raw);
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Item { item: Ent::Item(ItemId(7)), .. })));
    }

    fn barrier(strength: Option<f64>) -> VFacts {
        let mut v = VPatient::person(p(2), 0.5);
        v.id = Ent::Door(DoorId(4));
        v.kind = PKind::Door;
        v.door = Some(VDoor { id: Ent::Door(DoorId(4)), state: DoorState::Closed, lockable: true, key_ok: None, strength_n: strength, strength_missing: if strength.is_none() { vec!["oak.mor_pa".into(), "door.thickness_m".into()] } else { Vec::new() }, space: None });
        facts_with(v)
    }

    #[test]
    fn break_barrier_threshold_099_101() {
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.force_n.insert(p(1), 500.0);
        phys.dies.insert(1000, 500);
        let fforce = break_force(500.0, 1.0, 500.0);
        let blows = SimpleBlows { dice: None };
        let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "break_barrier") };
        let raw = execute(&f, &barrier(Some(fforce * 0.99)), &kit).unwrap();
        assert_eq!(raw.ok, Some(true));
        assert_eq!(raw.door_to, Some(DoorState::Open));
        let raw = execute(&f, &barrier(Some(fforce * 1.01)), &kit).unwrap();
        assert_eq!(raw.ok, Some(false));
        assert_eq!(raw.door_to, None);
    }

    #[test]
    fn break_barrier_missing_strength_exact_gap() {
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.force_n.insert(p(1), 500.0);
        let blows = SimpleBlows { dice: None };
        let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "break_barrier") };
        let g = execute(&f, &barrier(None), &kit).unwrap_err();
        assert_eq!(g, Gap { what: "strength_unset".into(), missing: vec!["oak.mor_pa".into(), "door.thickness_m".into()] });
        let (_, o) = run(&f, &barrier(None), &kit);
        assert_eq!(o.unwrap().result, "gap");
    }

    #[test]
    fn shove_spread_mean_and_sd_exact() {
        let eff = 750.0;
        let xs: Vec<f64> = (1..=1000).map(|r| break_force(eff, 1.0, f64::from(r))).collect();
        let n = xs.len() as f64;
        let mean = xs.iter().sum::<f64>() / n;
        let var = xs.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n;
        let sd = var.sqrt();
        assert!((mean - eff * 4.0).abs() < 1e-6, "mean {mean}");
        let want = BREAK_SD_N / BREAK_MEAN_N * (1.0 - 1.0 / (1000.0f64 * 1000.0)).sqrt();
        assert!((sd / mean - want).abs() < 1e-9, "sd/mean {} want {want}", sd / mean);
    }

    #[test]
    fn self_wound_on_armour_is_actor_effect_not_wounded_offence() {
        let mut v = VPatient::person(p(2), 0.5);
        v.armour = true;
        v.in_fight = false;
        let x = facts_with(v.clone());
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.dies.insert(6, 1); // weak blow: no patient wound through armour
        let blows = SimpleBlows { dice: Some(&phys) };
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "beat") };
        let (_, o) = run(&fr(VCls::Beat), &x, &kit);
        let o = o.unwrap();
        let actor_wounds = o.effects.iter().filter(|e| matches!(e, SocEffect::Wound { who: Ent::Actor(a), .. } if *a == p(1))).count();
        assert_eq!(actor_wounds, 1, "{:?}", o.effects);
        assert!(o.law.iter().all(|l| l.kind != Offence::Wounded), "{:?}", o.law);
        // No armour: no self-wound.
        v.armour = false;
        let y = facts_with(v);
        let (_, o) = run(&fr(VCls::Beat), &y, &kit);
        let o = o.unwrap();
        assert!(!o.effects.iter().any(|e| matches!(e, SocEffect::Wound { who: Ent::Actor(a), .. } if *a == p(1))));
    }
}

// =============================================================================================
// motion (s13 4.4)
// =============================================================================================
mod motion_spec {
    use super::*;
    use crate::motion::*;
    use we_core::scale::Difficulty;

    fn z(n: u64) -> Ent {
        Ent::Item(ItemId(n))
    }
    fn me() -> MFacts {
        MFacts::new(MActor::human(p(1)))
    }
    fn zone(id: u64, depth: f64, flow: f64) -> PEnt {
        let mut e = PEnt::new(EntKind::Zone, z(id)).at(10.0);
        e.depth_m = Some(depth);
        e.flow_ms = Some(flow);
        e.crossing_m = Some(20.0);
        e
    }

    #[test]
    fn ford_too_deep_and_no_ford() {
        let x = me().with(zone(1, 2.0, 0.2));
        let r = judge(&MFrame::new(MCls::Ford, p(1)).dest(z(1)), &x).unwrap_err();
        assert_eq!(r.reason, MReason::TooDeep);
        let y = me().with(PEnt::new(EntKind::Place, z(2)).at(10.0));
        let r = judge(&MFrame::new(MCls::Ford, p(1)).dest(z(2)), &y).unwrap_err();
        assert_eq!(r.reason, MReason::NoFord);
    }

    fn boat(sail: bool) -> PEnt {
        let mut b = PEnt::new(EntKind::Thing, z(5)).tag("boat").at(1.0);
        if sail {
            b = b.tag("sail");
        }
        b.in_water = true;
        b.boat_ms = Some(1.5);
        b
    }

    #[test]
    fn sail_needs_sail_and_wind() {
        let mut x = me().with(boat(false));
        x.actor.aboard = Some(z(5));
        x.place.wind_ms = 5.0;
        let r = judge(&MFrame::new(MCls::Sail, p(1)).inst(z(5)), &x).unwrap_err();
        assert_eq!(r.reason, MReason::NoSail);
        let mut y = me().with(boat(true));
        y.actor.aboard = Some(z(5));
        y.place.wind_ms = 0.2;
        let r = judge(&MFrame::new(MCls::Sail, p(1)).inst(z(5)), &y).unwrap_err();
        assert_eq!(r.reason, MReason::NoWind);
    }

    #[test]
    fn wild_horse_is_extreme_not_refused() {
        let mut h = PEnt::new(EntKind::Beast, z(7)).at(1.0).mass(500.0);
        h.temper = Some(Temper::Wild);
        let x = me().with(h);
        let f = MFrame::new(MCls::Mount, p(1)).inst(z(7));
        judge(&f, &x).unwrap();
        assert_eq!(check_spec(&f, &x, None).unwrap().difficulty, Difficulty::Extreme);
    }

    #[test]
    fn roll_someones_barrel_flags_use_of_others() {
        let mut b = PEnt::new(EntKind::Thing, z(8)).tag("barrel").at(1.0).mass(60.0);
        b.owner = Some(p(9));
        let x = me().with(b);
        let f = MFrame::new(MCls::Roll, p(1)).patient(z(8));
        judge(&f, &x).unwrap();
        let fl = society_flags(&f, &x);
        assert!(fl.iter().any(|g| matches!(g, SocietyFlag::UseOfOthers { owner, .. } if *owner == p(9))), "{fl:?}");
    }

    #[test]
    fn forced_degrees_jump_and_ford() {
        let f = MFrame::new(MCls::Jump, p(1));
        let x = me();
        let mut k = MCost::default();
        k.jump = Some(JumpCalc { margin: 2.0, drop_m: 0.0, into_water: false, reach_m: 2.0 });
        assert_eq!(forced_degree(&f, &x, &k), Some(Degree::Fumble));
        k.jump = Some(JumpCalc { margin: 0.5, drop_m: 0.0, into_water: false, reach_m: 2.0 });
        assert_eq!(forced_degree(&f, &x, &k), None);
        let y = me().with(zone(1, 1.0, 2.0));
        let g = MFrame::new(MCls::Ford, p(1)).dest(z(1));
        assert_eq!(forced_degree(&g, &y, &MCost::default()).map(Degree::value), Some(-3));
    }

    #[test]
    fn ford_process_progress_by_degree() {
        let x = me().with(zone(1, 0.5, 0.2));
        let f = MFrame::new(MCls::Ford, p(1)).dest(z(1));
        let k = MCost { seconds: Some(40.0), speed_ms: 0.5, metres: Some(20.0), met: Some(Met::Ford), process: true, ..MCost::default() };
        let o = outcome(&f, &x, Some(1), &k);
        let pr = o.process.clone().unwrap();
        assert!((pr.done_m - 3.0).abs() < 1e-9 && !pr.finished, "{pr:?}");
        let o = outcome(&f, &x, Some(-1), &k);
        let pr = o.process.unwrap();
        assert!((pr.done_m - 1.5).abs() < 1e-9 && !pr.finished, "{pr:?}");
    }

    #[test]
    fn climb_fall_wounds_on_soil() {
        let tree = { let mut t = PEnt::new(EntKind::Thing, z(3)).tag("tree").at(1.0); t.height_m = Some(4.0); t };
        let x = me().with(tree);
        let f = MFrame::new(MCls::Climb, p(1)).dest(z(3));
        let k = cost(&f, &x);
        assert!(k.up_m > 0.0, "{k:?}");
        let o = outcome(&f, &x, Some(-3), &k);
        let w = o.effects.iter().find_map(|e| match e { SocEffect::Wound { who, wound } if *who == Ent::Actor(p(1)) => Some(wound.clone()), _ => None }).expect("fall wound");
        assert_eq!(w.cause, "fall:soil");
        assert!(w.severity >= 1);
        assert_eq!(o.result, "fumble");
    }

    #[test]
    fn drag_and_row_traces() {
        let f = MFrame::new(MCls::Drag, p(1));
        let mut mud = me();
        mud.place.surface = MSurface::Mud;
        let mut dry = me();
        dry.place.surface = MSurface::Soil;
        let mut rain = mud.clone();
        rain.place.rain_mm_h = 4.0;
        let tm = trace_of(&f, &mud, Some(1), 5.0).unwrap();
        let td = trace_of(&f, &dry, Some(1), 5.0).unwrap();
        let tr = trace_of(&f, &rain, Some(1), 5.0).unwrap();
        assert!(tm.fade_min > td.fade_min && td.fade_min > 0.0);
        assert!(tr.fade_min < tm.fade_min);
        assert!(trace_of(&f, &mud, Some(1), 0.0).is_none());
        let r = trace_of(&MFrame::new(MCls::Row, p(1)), &dry, Some(1), 5.0).unwrap();
        assert_eq!(r.meaning.as_deref(), Some("water"));
    }

    #[test]
    fn sneak_signature_by_degree() {
        let f = MFrame::new(MCls::Sneak, p(1));
        let s = signature(&f, Some(2));
        assert_eq!(s.loud, 0);
        assert!(s.stealth);
        let s = signature(&f, Some(-1));
        assert!(s.loud >= 1 && !s.stealth);
    }

    #[test]
    fn offer_ford_first_and_rich() {
        let mut horse = PEnt::new(EntKind::Beast, z(7)).at(1.0).mass(500.0);
        horse.temper = Some(Temper::Tame);
        let tree = { let mut t = PEnt::new(EntKind::Thing, z(3)).tag("tree").at(2.0); t.height_m = Some(4.0); t };
        let x = me().with(zone(1, 0.5, 0.2)).with(horse).with(PEnt::new(EntKind::Thing, z(8)).tag("barrel").at(1.0).mass(60.0)).with(tree).with(boat(false));
        let rows = offer(&x);
        assert_eq!(rows.first().map(|r| r.cls.as_str()), Some("motion.ford"), "{rows:?}");
        for c in ["motion.mount", "motion.roll", "motion.climb", "motion.row"] {
            assert!(rows.iter().any(|r| r.cls == c), "missing {c}: {rows:?}");
        }
        assert!(!rows.iter().any(|r| r.cls == "motion.dismount"));
        assert_eq!(rows, offer(&x));
    }

    fn cart_facts(cart_kg: Option<f64>, beast_kg: Option<f64>, beast: bool, cargo: f64) -> MFacts {
        let mut cart = PEnt::new(EntKind::Thing, z(20)).tag("cart").at(1.0);
        cart.mass_kg = cart_kg;
        if beast {
            cart.draft = Some(z(21));
        }
        let mut x = me().with(cart);
        if beast {
            let mut b = PEnt::new(EntKind::Beast, z(21)).at(2.0);
            b.mass_kg = beast_kg;
            x = x.with(b);
        }
        if cargo > 0.0 {
            let mut c = PEnt::new(EntKind::Thing, z(22)).mass(cargo);
            c.holder = Some(z(20));
            x = x.with(c);
        }
        x
    }

    #[test]
    fn cart_speed_unloaded_loaded_and_too_heavy() {
        let f = { let mut f = MFrame::new(MCls::Drive, p(1)).inst(z(20)); f.amount = Some(100.0); f.manner = Some(MManner::Away); f };
        let x = cart_facts(Some(400.0), Some(500.0), true, 0.0);
        let k0 = cost(&f, &x);
        assert!(k0.gap.is_none() && k0.refuse.is_none(), "{k0:?}");
        assert_eq!(k0.speed_ms, we_space::transport::STEP_MS);
        let y = cart_facts(Some(400.0), Some(500.0), true, 1500.0);
        let k1 = cost(&f, &y);
        let want = we_space::transport::cart_speed_ms(400.0 + 1500.0 + 70.0, 500.0, y.place.surface.crr(), 0.0, we_space::transport::STEP_MS).unwrap();
        assert!((k1.speed_ms - want).abs() < 1e-12, "{} {want}", k1.speed_ms);
        assert!(k1.speed_ms > 0.0 && k1.speed_ms < k0.speed_ms);
        let w = cart_facts(Some(400.0), Some(500.0), true, 10_000.0);
        let k2 = cost(&f, &w);
        assert_eq!(k2.refuse, Some(MReason::CantMove));
        assert_eq!(k2.seconds, Some(w.step_s));
        assert_eq!(k2.speed_ms, 0.0);
    }

    #[test]
    fn cart_gaps_name_each_missing_value() {
        let f = MFrame::new(MCls::Drive, p(1)).inst(z(20));
        let k = cost(&f, &cart_facts(None, Some(500.0), true, 0.0));
        assert_eq!(k.gap.unwrap().missing, vec!["cart.mass_kg".to_string()]);
        let k = cost(&f, &cart_facts(Some(400.0), None, true, 0.0));
        assert_eq!(k.gap.unwrap().missing, vec!["draft.mass_kg".to_string()]);
        let k = cost(&f, &cart_facts(Some(400.0), Some(500.0), false, 0.0));
        assert_eq!(k.gap.unwrap().missing, vec!["draft".to_string()]);
        let mut x = cart_facts(Some(400.0), Some(500.0), true, 0.0);
        x.g = None;
        let k = cost(&f, &x);
        assert_eq!(k.gap.unwrap().missing, vec!["g".to_string()]);
    }
}

// =============================================================================================
// knowledge (s13 5.4)
// =============================================================================================
mod knowledge_spec {
    use super::*;
    use crate::knowledge::*;
    use we_contracts::scales::Role;
    use we_core::id::PlaceId;
    use we_core::scale::SkillId;

    fn it(n: u64) -> Ent {
        Ent::Item(ItemId(n))
    }
    fn book() -> KEnt {
        let mut b = KEnt::thing().prop(KProp::Text);
        b.chars = Some(1200);
        b.lang = Some("l0".into());
        b.spec = Some("book".into());
        b
    }
    fn desk() -> KFacts {
        KFacts::human(p(1)).with(it(1), book()).with(it(2), KEnt::thing().prop(KProp::Writing)).with(it(3), KEnt::thing().prop(KProp::Writable))
    }
    fn copy() -> KFrame {
        KFrame::new(KCls::CopyText, p(1)).patient(it(1))
    }

    #[test]
    fn copy_binds_pen_and_paper() {
        let v = judge(&copy(), &desk());
        assert!(v.ok(), "{v:?}");
        assert_eq!(v.bind.get(&Role::Instrument), Some(&it(2)));
        assert_eq!(v.bind.get(&Role::Destination), Some(&it(3)));
    }

    #[test]
    fn copy_missing_pen_paper_and_literacy() {
        let mut x = desk();
        x.entities.remove(&it(2));
        assert_eq!(judge(&copy(), &x).refusal.map(|r| r.reason), Some(KReason::NoTool));
        let mut y = desk();
        y.entities.remove(&it(3));
        assert_eq!(judge(&copy(), &y).refusal.map(|r| r.reason), Some(KReason::NoMaterial));
        let mut z = desk();
        z.mind.literacy = Some(Some(2));
        assert_eq!(judge(&copy(), &z).refusal.map(|r| r.reason), Some(KReason::CannotWrite));
    }

    #[test]
    fn copy_makes_text_and_writes_destination() {
        let x = desk();
        let v = judge(&copy(), &x);
        let o = outcome(&copy(), &x, &v, Some(1), 1.0, 0);
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Made { spec, on: Some(d), .. } if spec == "text" && *d == it(3))), "{:?}", o.effects);
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::State { who, key, on: true, .. } if *who == it(3) && key == "written")));
    }

    #[test]
    fn draw_sign_outdoors_on_ground_indoors_wall_needs_tool() {
        let mut x = KFacts::human(p(1));
        x.place.surfaces.insert(SurfaceKind::Ground);
        let v = judge(&KFrame::new(KCls::DrawSign, p(1)), &x);
        assert!(v.ok(), "{v:?}");
        assert_eq!(v.surface, Some(MarkSurface::Place(SurfaceKind::Ground)));
        let mut y = KFacts::human(p(1));
        y.place.indoors = true;
        y.place.surfaces.insert(SurfaceKind::Wall);
        assert_eq!(judge(&KFrame::new(KCls::DrawSign, p(1)), &y).refusal.map(|r| r.reason), Some(KReason::NoTool));
    }

    #[test]
    fn weigh_heavy_sack_without_scales_is_weak_attempt() {
        let mut sack = KEnt::thing();
        sack.mass_kg = Some(90.0);
        let x = KFacts::human(p(1)).with(it(4), sack);
        let r = judge(&KFrame::new(KCls::Weigh, p(1)).patient(it(4)), &x).refusal.unwrap();
        assert_eq!(r.reason, KReason::Weak);
        assert!(r.attempt);
    }

    fn beast() -> KFacts {
        let mut x = KFacts::human(p(1));
        x.species = KSpecies { hands: Some(0), fine: Some(false), speech: Some(false), beast: true, nose: true };
        x.mind.literacy = Some(None);
        x
    }

    #[test]
    fn beast_cannot_copy_but_studies_paw_trace() {
        let x = { let mut b = beast(); b.entities = desk().entities; b };
        assert_eq!(judge(&copy(), &x).refusal.map(|r| r.reason), Some(KReason::SpeciesCannot));
        let mut y = beast();
        y.traces.push(TraceFact { id: we_contracts::keys::TraceId(1).to_string(), kind: "paw".into(), by: p(5), by_kind: ByKind::Beast, age_min: 10.0, fade_min: 600.0, meaning: None, places: Vec::new(), on: None });
        let v = judge(&KFrame::new(KCls::StudyTrace, p(1)), &y);
        assert!(v.ok(), "{v:?}");
    }

    #[test]
    fn learn_without_teacher() {
        let x = KFacts::human(p(1));
        let r = judge(&KFrame::new(KCls::Learn, p(1)).topic("melee"), &x).refusal.unwrap();
        assert_eq!(r.reason, KReason::NoTeacher);
    }

    #[test]
    fn someone_elses_book_is_private_text() {
        let mut b = book();
        b.owner = Some(p(9));
        b.mine = false;
        let x = desk().with(it(1), b);
        let v = judge(&copy(), &x);
        assert!(v.quals.iter().any(|q| matches!(q, CustomQual::PrivateText { owner, .. } if *owner == p(9))), "{:?}", v.quals);
    }

    fn sheep(n: u32, moving: bool) -> KFacts {
        let mut s = KEnt::thing();
        s.kind = KKind::Group;
        s.count = Some(n);
        s.moving = moving;
        KFacts::human(p(1)).with(it(6), s)
    }

    #[test]
    fn count_moving_flock_is_harder() {
        let x = sheep(80, true);
        let f = KFrame::new(KCls::Count, p(1)).patient(it(6));
        let v = judge(&f, &x);
        let s = check_spec(&f, &x, &v).unwrap();
        assert_eq!(s.skill, SkillId::ATTENTION);
        assert!(s.modifier < 0, "{s:?}");
    }

    #[test]
    fn count_good_vs_wrong_buckets_differ() {
        let x = sheep(40, false);
        let f = KFrame::new(KCls::Count, p(1)).patient(it(6));
        let v = judge(&f, &x);
        let mut phys = FixedPhysics::degree(Degree::Failure);
        phys.dies.insert(2, 2); // the error shift goes up (roll 71 > 50)
        let shift = shift_of(grade(Some(-2), 1.0), &phys, &rc("knowledge", "count"));
        assert_ne!(shift, 0);
        let b = |o: &Outcome| o.effects.iter().find_map(|e| if let SocEffect::Estimate { est, .. } = e { Some(est.bucket) } else { None }).unwrap();
        let good = outcome(&f, &x, &v, Some(1), 1.0, 0);
        let bad = outcome(&f, &x, &v, Some(-2), 1.0, shift);
        assert_ne!(b(&good), b(&bad));
    }

    #[test]
    fn long_text_costs_more_and_is_process_cold_hands_slower() {
        let x = desk();
        let short = { let mut y = x.clone(); y.entities.get_mut(&it(1)).unwrap().chars = Some(100); y };
        let kl = cost(&copy(), &x);
        let ks = cost(&copy(), &short);
        assert!(kl.seconds > ks.seconds);
        assert!(kl.process);
        let mut cold = x.clone();
        cold.body.cold_hands = true;
        assert!(cost(&copy(), &cold).seconds > kl.seconds);
    }

    #[test]
    fn practice_melee_met_is_fight() {
        let k = cost(&KFrame::new(KCls::Practice, p(1)).topic("melee"), &KFacts::human(p(1)));
        assert_eq!(k.met, Met::Fight);
    }

    #[test]
    fn measure_with_ruler_fine_bucket() {
        let mut rod = KEnt::thing();
        rod.size_m = Some(0.8);
        let x = KFacts::human(p(1)).with(it(7), rod).with(it(8), KEnt::thing().prop(KProp::Ruler));
        let f = KFrame::new(KCls::Measure, p(1)).patient(it(7));
        let v = judge(&f, &x);
        assert_eq!(v.bind.get(&Role::Instrument), Some(&it(8)));
        let o = outcome(&f, &x, &v, Some(2), 1.0, 0);
        let est = o.effects.iter().find_map(|e| if let SocEffect::Estimate { est, .. } = e { Some(est.clone()) } else { None }).unwrap();
        assert_eq!(est.scale, Scale::LengthFine);
        assert_eq!(est.bucket, bucket(Scale::LengthFine, 0.8, 0));
    }

    #[test]
    fn map_retention_by_degree() {
        let mut x = KFacts::human(p(1)).with(it(3), KEnt::thing().prop(KProp::Writable)).with(it(2), KEnt::thing().prop(KProp::Writing));
        x.mind.places = (1..=6).map(PlaceId).collect();
        let f = KFrame::new(KCls::DrawMap, p(1));
        let v = judge(&f, &x);
        assert!(v.ok(), "{v:?}");
        let n = |o: &Outcome| o.effects.iter().find_map(|e| match e { SocEffect::Made { vals, .. } => match vals.get("places") { Some(Val::Ents(v)) => Some(v.len()), _ => None }, _ => None }).unwrap();
        let good = outcome(&f, &x, &v, Some(1), 1.0, 0);
        let bad = outcome(&f, &x, &v, Some(-2), 1.0, 1);
        assert!(n(&good) > n(&bad), "{} {}", n(&good), n(&bad));
    }

    #[test]
    fn weaker_teacher_teaches_nothing() {
        let mut x = KFacts::human(p(1));
        x.skills.insert(SkillId::MELEE, 35);
        x.recipient = Some(KHearer { id: p(2), present: true, seen: true, hears: None, native: "l0".into(), langs: Vec::new(), skills: [(SkillId::MELEE, 41)].into_iter().collect() });
        let f = KFrame::new(KCls::Learn, p(1)).topic("melee");
        let v = judge(&f, &x);
        assert!(v.ok(), "{v:?}");
        let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Known { key, .. } if key == "learn.nothing")));
        assert!(!o.effects.iter().any(|e| matches!(e, SocEffect::SkillMark { .. })));
    }

    #[test]
    fn forecast_rain_and_noon() {
        let mut x = KFacts::human(p(1));
        x.truth.forecast = Trend::Rain;
        let f = KFrame::new(KCls::Forecast, p(1));
        let v = judge(&f, &x);
        let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
        let b = o.effects.iter().find_map(|e| if let SocEffect::Estimate { est, .. } = e { Some(est.bucket) } else { None }).unwrap();
        assert_eq!(trend_of(b), Trend::Rain);
        let f = KFrame::new(KCls::TimeBySky, p(1));
        let v = judge(&f, &x);
        let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
        let b = o.effects.iter().find_map(|e| if let SocEffect::Estimate { est, .. } = e { Some(est.bucket) } else { None }).unwrap();
        assert_eq!(b, 4, "noon bucket");
    }

    #[test]
    fn tally_start_then_exact_five() {
        let f = KFrame::new(KCls::TallyDays, p(1));
        let x = KFacts::human(p(1));
        let v = judge(&f, &x);
        let o = outcome(&f, &x, &v, Some(1), 1.0, 0);
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::State { key, vals, .. } if key == "tally" && vals.get("notches") == Some(&Val::Int(1)))));
        let mut y = x.clone();
        y.mind.tally = Some(Tally { notches: 4, on: None });
        let o = outcome(&f, &y, &v, Some(1), 1.0, 0);
        let e = o.effects.iter().find_map(|e| if let SocEffect::Estimate { est, .. } = e { Some(est.clone()) } else { None }).unwrap();
        assert_eq!(e.exact, Some(5));
    }
}

// =============================================================================================
// talk (s13 7.4): phased plans
// =============================================================================================
mod talk_spec {
    use super::*;
    use crate::talk::*;
    use crate::violence::At;
    use we_acts::Prim;
    use we_contracts::scales::Role;

    fn facts() -> TFacts {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        x
    }

    #[test]
    fn hug_plan_phases_bind_recipient() {
        let x = facts();
        for c in [TCls::Hug, TCls::Kiss] {
            let steps = phased(&TFrame::new(c, p(1), Some(p(2))), &x).expect("own plan");
            let ats: Vec<At> = steps.iter().map(|s| s.at).collect();
            let mut sorted = ats.clone();
            sorted.sort();
            assert_eq!(ats, sorted);
            assert_eq!(ats, vec![At::Before, At::During, At::After], "{}", c.key());
            let bc = steps.iter().find(|s| s.prim == Prim::BodyContact).unwrap();
            assert_eq!(bc.at, At::During);
            assert_eq!(bc.roles, vec![(Role::Patient, Ent::Actor(p(2)))]);
        }
    }

    #[test]
    fn beast_threaten_posture_aimed_at_recipient_and_delegate_has_no_phases() {
        let mut x = facts();
        x.actor.speaks = false;
        let steps = phased(&TFrame::new(TCls::Threaten, p(1), Some(p(2))), &x).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].prim, Prim::Posture);
        assert_eq!(steps[0].roles, vec![(Role::Patient, Ent::Actor(p(2)))]);
        assert!(phased(&TFrame::new(TCls::Whisper, p(1), Some(p(2))), &facts()).is_none());
    }
}

// =============================================================================================
// contract lowering
// =============================================================================================
mod contract_spec {
    use super::*;
    use crate::contract::*;
    use crate::talk::*;
    use std::collections::BTreeMap;
    use we_contracts::effect::{Effect, StoreOwner};

    fn insult() -> (TFrame, Outcome) {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        let f = TFrame::new(TCls::Insult, p(1), Some(p(2)));
        let phys = FixedPhysics::degree(Degree::Success);
        let (_, o) = run(&f, &x, &phys, &rc("talk", "insult")).unwrap();
        (f, o)
    }

    #[test]
    fn insult_lowers_ties_time_and_offence() {
        let (_, o) = insult();
        let low = lower_outcome(&o);
        assert!(low.effects.iter().any(|e| matches!(e, Effect::Time { .. })));
        assert!(low.effects.iter().any(|e| matches!(e, Effect::Tie { scale: we_contracts::scales::TieScale::Grudge, .. })), "{:?}", low.effects);
        assert!(low.effects.iter().any(|e| matches!(e, Effect::Offence { kind: we_contracts::effect::OffenceKind::Insulted, .. })));
        // Close-axis ties lower to the contract's Close scale now (requests/we-acts-social.md 4).
        assert!(low.effects.iter().any(|e| matches!(e, Effect::Tie { scale: we_contracts::scales::TieScale::Close, .. })), "{:?}", low.effects);
        assert!(!low.kept.iter().any(|e| matches!(e, SocEffect::Tie { .. })));
        // Lossless: every row is in effects or kept.
        assert_eq!(lower_outcome(&o), low);
    }

    #[test]
    fn money_goods_and_items_lower_double_entry() {
        let a = Ent::Actor(p(1));
        let b = Ent::Actor(p(2));
        let o = Outcome {
            effects: vec![
                SocEffect::Money { from: a.clone(), to: b.clone(), amount: 7 },
                SocEffect::Goods { from: b.clone(), to: a.clone(), good: "bread".into(), n: 2 },
                SocEffect::Item { item: Ent::Item(ItemId(4)), from: Some(b.clone()), to: a.clone(), slot: Some("hand".into()) },
            ],
            ..Outcome::default()
        };
        let low = lower_outcome(&o);
        assert_eq!(low.effects.len(), 3, "{low:?}");
        assert!(low.kept.is_empty());
        assert_eq!(low.owned_by(StoreOwner::Mind).len(), 2);
    }

    #[test]
    fn apply_mind_shifts_grudge() {
        let (f, o) = insult();
        let low = lower_outcome(&o);
        let src = effect_source("talk.insult", f.actor, Some(&Ent::Actor(p(2)))).unwrap();
        let mut minds: BTreeMap<PersonId, we_mind::MindState> = BTreeMap::new();
        let mut econs: BTreeMap<PersonId, we_mind::Econ> = BTreeMap::new();
        let mut accounts = we_mind::person::money::Accounts::default();
        let mut ties = we_mind::TieBook::default();
        let mut obl = we_mind::ObligationStore::default();
        let mut st = we_mind::MindStores { minds: &mut minds, econs: &mut econs, accounts: &mut accounts, ties: &mut ties, obligations: &mut obl };
        let ev = apply_mind(&low, Some(&src), &mut st, 0, we_core::id::WorldSeed(1), &we_mind::person::ties::NoBases, 1440, &we_mind::MindConfig::default()).unwrap();
        assert!(ev.iter().any(|e| matches!(e, we_mind::events::MindEvent::TieChanged(_))), "{ev:?}");
    }
    fn ctx_lower(o: &Outcome, ids: &mut SeqIds, at: Option<we_core::id::PlaceId>) -> Lowered {
        let mut cx = LowerCtx { now: we_core::time::Instant::from_minute(we_core::time::Minute(100)), at, ids };
        lower_outcome_in(o, &mut cx)
    }

    #[test]
    fn ctx_lowering_covers_known_need_move_state_made() {
        use we_contracts::effect::TextOp;
        use we_contracts::scales::{ItemState, MemorySource, NeedKey};
        let o = Outcome {
            effects: vec![
                SocEffect::Known { who: p(1), key: format!("said.{}.oath", p(2)), vals: Vals::new() },
                SocEffect::Known { who: p(1), key: "reckon:sheep".into(), vals: vals(vec![("grade", Val::Text("close".into()))]) },
                SocEffect::Need { who: p(1), key: "hunger".into(), delta: 12.4 },
                SocEffect::Need { who: p(1), key: "no_such_need".into(), delta: 1.0 },
                SocEffect::Move { who: p(1), cls: "walk".into(), metres: 30.0, target: Some(Ent::Place(we_core::id::PlaceId(9))), up_m: 0.0, finished: true },
                SocEffect::Move { who: p(1), cls: "walk".into(), metres: 3.0, target: Some(Ent::Place(we_core::id::PlaceId(9))), up_m: 0.0, finished: false },
                SocEffect::State { who: Ent::Item(ItemId(3)), key: "broken".into(), on: true, vals: Vals::new() },
                SocEffect::State { who: Ent::Item(ItemId(3)), key: "spoiled".into(), on: true, vals: Vals::new() },
                SocEffect::State { who: Ent::Item(ItemId(3)), key: "marked".into(), on: true, vals: Vals::new() },
                SocEffect::State { who: Ent::Place(we_core::id::PlaceId(9)), key: "festive".into(), on: true, vals: Vals::new() },
                SocEffect::Made { by: p(1), spec: "text".into(), on: Some(Ent::Item(ItemId(3))), vals: Vals::new() },
                SocEffect::Made { by: p(1), spec: "figurine".into(), on: None, vals: Vals::new() },
            ],
            ..Outcome::default()
        };
        let mut ids = SeqIds::default();
        let low = ctx_lower(&o, &mut ids, Some(we_core::id::PlaceId(9)));
        let e = &low.effects;
        assert!(e.iter().any(|x| matches!(x, Effect::Learn { source, .. } if source.kind == MemorySource::Heard && source.from == Some(p(2)))), "{e:?}");
        assert!(e.iter().any(|x| matches!(x, Effect::Learn { source, .. } if source.kind == MemorySource::Inferred)));
        assert!(e.iter().any(|x| matches!(x, Effect::Need { need: NeedKey::Hunger, delta: 12, .. })));
        assert_eq!(e.iter().filter(|x| matches!(x, Effect::Move { .. })).count(), 1);
        assert!(e.iter().any(|x| matches!(x, Effect::ItemState { to: ItemState::Broken, .. })));
        assert!(e.iter().any(|x| matches!(x, Effect::PlaceState { .. })));
        assert!(e.iter().any(|x| matches!(x, Effect::Text { op: TextOp::Write, .. })));
        assert!(e.iter().any(|x| matches!(x, Effect::ItemMade { at, spec, .. } if at.0 == 9 && (spec.mass_kg - MADE_MASS_KG).abs() < 1e-12)));
        // "spoiled" is the closed scale's Broken, as in we_acts::lower.
        assert_eq!(e.iter().filter(|x| matches!(x, Effect::ItemState { to: ItemState::Broken, .. })).count(), 2, "{e:?}");
        // REQ-ACTS-2: an open key goes to the entity-state store.
        assert!(e.iter().any(|x| matches!(x, Effect::EntityState { entity: Ent::Item(ItemId(3)), to, .. } if to.as_str() == "marked")), "{e:?}");
        // Kept: unknown need, the unfinished move.
        assert_eq!(low.kept.len(), 2, "{:?}", low.kept);
        // Lossless: total rows accounted for.
        assert_eq!(low.effects.len() + low.kept.len(), o.effects.len());
        // Without a place the figurine is kept.
        let low2 = ctx_lower(&o, &mut SeqIds::default(), None);
        assert_eq!(low2.kept.len(), 3);
    }

    #[test]
    fn known_value_names_entities_by_their_id_text_and_refuses_what_is_no_number() {
        use we_contracts::control::has_id_text;
        let (a, i) = (Ent::Actor(p(2)), Ent::Item(ItemId(3)));
        let v = known_value(&vals(vec![("by", Val::Ent(a.clone())), ("things", Val::Ents(vec![i.clone(), a.clone()]))])).expect("simple data");
        assert_eq!(v.get(), &serde_json::json!({"by": a.fact_word(), "things": [i.fact_word(), a.fact_word()]}));
        assert!(has_id_text(&a.fact_word()) && has_id_text(&i.fact_word()));
        assert_eq!(known_value(&Vals::new()).expect("no fields").get(), &serde_json::json!(true));
        // A non-finite number is no knowledge: the row is kept, not lowered to a bare "true" or a null.
        let bad = SocEffect::Known { who: p(1), key: "reckon:sheep".into(), vals: vals(vec![("n", Val::Num(f64::NAN))]) };
        let low = ctx_lower(&Outcome { effects: vec![bad], ..Outcome::default() }, &mut SeqIds::default(), None);
        assert!(low.effects.is_empty() && low.kept.len() == 1, "{low:?}");
    }

    #[test]
    fn ctx_lowering_obligations_settle_and_process() {
        use we_contracts::effect::{ObligationOp, Party, ProcessOp};
        let (a, b) = (Ent::Actor(p(1)), Ent::Actor(p(2)));
        let o = Outcome {
            effects: vec![
                SocEffect::Obligation { kind: "debt".into(), debtor: b.clone(), creditor: a.clone(), good: None, amount: 5, due_min: Some(1000) },
                SocEffect::Obligation { kind: "debt".into(), debtor: b.clone(), creditor: a.clone(), good: Some("t7".into()), amount: 1, due_min: None },
                SocEffect::Settle { debtor: b.clone(), creditor: a.clone(), good: None, amount: 5 },
            ],
            process: Some(ProcessState { cls: "violence.guard".into(), actor: p(1), target: None, seconds: 90.0, done_m: 0.0, total_m: 0.0, finished: false, passive: false }),
            ..Outcome::default()
        };
        let mut ids = SeqIds::starting_at(40, 7);
        // No open obligation known: the settle row is kept.
        let low = ctx_lower(&o, &mut ids, None);
        let creates: Vec<_> = low.effects.iter().filter_map(|x| match x { Effect::Obligation { op: ObligationOp::Create { id, due, .. } } => Some((*id, *due)), _ => None }).collect();
        assert_eq!(creates.len(), 1);
        assert_eq!(creates[0].0 .0, 40);
        assert_eq!(creates[0].1.map(|d| d.minute().0), Some(1000));
        assert_eq!(low.kept.len(), 2, "{:?}", low.kept);
        assert_eq!(low.started.map(|p| p.0), Some(7));
        assert!(low.effects.iter().any(|x| matches!(x, Effect::Process { op: ProcessOp::Start { until, .. } } if until.minute().0 == 101 && until.ms_in_minute() == 30_000)));
        // With the open debt registered the settle closes it.
        let mut ids2 = SeqIds::starting_at(40, 7);
        ids2.open.insert((Party::Person(PersonId(2)), Party::Person(PersonId(1))), vec![we_contracts::keys::ObligationId(3)]);
        let low2 = ctx_lower(&o, &mut ids2, None);
        assert!(low2.effects.iter().any(|x| matches!(x, Effect::Obligation { op: ObligationOp::Close { id } } if id.0 == 3)));
        assert_eq!(low2.kept.len(), 1);
        // Determinism: same ids in, same lowering out.
        assert_eq!(ctx_lower(&o, &mut SeqIds::starting_at(40, 7), None), low);
        // Context-free lowering keeps all of them and starts nothing.
        assert!(lower_outcome(&o).started.is_none());
    }

    #[test]
    fn stress_mood_lowers_and_moves_stress() {
        // spec-mind-perc:F1: a family stress row reaches mood.stress_add (it used to be kept).
        let o = Outcome { effects: vec![SocEffect::Mood { who: Ent::Actor(p(1)), axis: MoodAxis::Stress, delta: 250 }], ..Outcome::default() };
        let low = lower_outcome(&o);
        assert!(low.kept.is_empty(), "{:?}", low.kept);
        assert_eq!(low.effects, vec![Effect::Mood { who: PersonId(1), axis: we_contracts::scales::MoodAxis::Stress, delta: 250 }]);
        let mut minds: BTreeMap<PersonId, we_mind::MindState> = [(PersonId(1), we_mind::MindState::fresh(we_core::id::WorldSeed(1), PersonId(1), 0))].into_iter().collect();
        let mut econs: BTreeMap<PersonId, we_mind::Econ> = BTreeMap::new();
        let mut accounts = we_mind::person::money::Accounts::default();
        let mut ties = we_mind::TieBook::default();
        let mut obl = we_mind::ObligationStore::default();
        let mut st = we_mind::MindStores { minds: &mut minds, econs: &mut econs, accounts: &mut accounts, ties: &mut ties, obligations: &mut obl };
        let cfg = we_mind::MindConfig::default();
        apply_mind(&low, None, &mut st, 0, we_core::id::WorldSeed(1), &we_mind::person::ties::NoBases, 1440, &cfg).unwrap();
        assert!(minds[&PersonId(1)].stress_at(0, &cfg.mood) > 0);
    }

    #[test]
    fn owner_rows_lower_to_item_owner() {
        // REQ-ACTS-2: an owner change becomes the Space-owned ItemOwner effect (it used to be kept).
        let o = Outcome { effects: vec![SocEffect::Owner { item: Ent::Item(ItemId(4)), to: Some(p(2)) }, SocEffect::Owner { item: Ent::Item(ItemId(5)), to: None }], ..Outcome::default() };
        let low = lower_outcome(&o);
        assert!(low.kept.is_empty(), "{:?}", low.kept);
        assert_eq!(low.effects, vec![Effect::ItemOwner { item: ItemId(4), to: Some(p(2)) }, Effect::ItemOwner { item: ItemId(5), to: None }]);
        assert!(low.effects.iter().all(|e| e.owner() == StoreOwner::Space));
    }

    #[test]
    fn traces_keep_their_exact_key() {
        // REQ-TRACEKEY: the family key survives next to the coarse kind; a key that is no TraceKey is kept.
        let pl = Some(we_core::id::PlaceId(4));
        let tr = |kind: &str| Trace { place: pl, kind: kind.into(), on: None, by: p(1), fade_min: 60.0, strength: 1.0, meaning: None };
        let o = Outcome { traces: vec![tr("lock_scratches"), tr("smoke_smell"), tr("Not A Key")], ..Outcome::default() };
        let low = lower_outcome(&o);
        use we_contracts::effect::TraceKind;
        use we_contracts::scales::Channel;
        let laid: Vec<_> = low.effects.iter().map(|e| match e {
            Effect::Trace { kind, key, channel, .. } => (*kind, key.as_str(), *channel),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(laid, [(TraceKind::Debris, "lock_scratches", Channel::Sight), (TraceKind::Smell, "smoke_smell", Channel::Smell)]);
        assert_eq!(low.kept_traces.len(), 1);
        assert_eq!(low.kept_traces[0].kind, "Not A Key");
    }

    #[test]
    fn lowering_takes_the_contract_id_allocator() {
        // REQ-ACTS-2: one allocator type for the world, we_acts::lower and the families.
        let o = Outcome { process: Some(ProcessState { cls: "violence.guard".into(), actor: p(1), target: None, seconds: 90.0, done_m: 0.0, total_m: 0.0, finished: false, passive: false }), ..Outcome::default() };
        let mut ids: we_contracts::effect::SeqIds = we_contracts::effect::SeqIds::starting_at(1, 5);
        let low = ctx_lower(&o, &mut ids, None);
        assert_eq!(low.started.map(|p| p.0), Some(5));
        assert_eq!(we_contracts::effect::IdSource::process(&mut ids).0, 6);
    }

    #[test]
    fn ctx_lowering_real_insult_superset_of_plain() {
        let (_, o) = insult();
        let plain = lower_outcome(&o);
        let rich = ctx_lower(&o, &mut SeqIds::default(), None);
        assert!(rich.kept.len() <= plain.kept.len());
        for e in &plain.effects {
            assert!(rich.effects.contains(e), "{e:?}");
        }
        assert_eq!(rich.effects.len() + rich.kept.len() + rich.kept_traces.len() + rich.kept_law.len(),
                   plain.effects.len() + plain.kept.len() + plain.kept_traces.len() + plain.kept_law.len() + usize::from(rich.started.is_some()));
    }
}

// =============================================================================================
// typed staging through the ActFamily hooks (request 2 workaround)
// =============================================================================================
mod staging_spec {
    use super::*;
    use crate::family::SocialFamily;
    use crate::staging::*;
    use crate::talk::*;
    use std::collections::BTreeMap;
    use we_acts::{ActFamily, ActRuling, Facts, Plan};
    use we_contracts::acts::{ActFrame, EntityFacts};
    use we_contracts::keys::ClassId;
    use we_contracts::scales::{EntityKind, FrameSource, RefuseReason};

    fn facts(me: ActorId) -> Facts {
        we_acts::human_facts().with_entity(Ent::Actor(me), EntityFacts { kind: EntityKind::Myself, words: vec![], props: vec![], reach: true, held: false, mass_kg: None, owner: None, state: None, mine: true, item_kind: None })
    }
    fn plan(cls: &str) -> Plan {
        Plan { frame: ActFrame { cls: ClassId::new(cls).unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] }
    }
    fn insult_staged() -> Staged {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        Staged::Talk { f: TFrame::new(TCls::Insult, p(1), Some(p(2))), x, roll: rc("talk", "insult") }
    }

    #[test]
    fn stage_checks_family_and_class() {
        let talk = SocialFamily::talk().unwrap();
        let motion = SocialFamily::motion().unwrap();
        assert!(motion.stage(insult_staged()).is_err());
        let c = talk.stage(insult_staged()).unwrap();
        assert_eq!(c.as_str(), "talk_society.insult");
        assert!(talk.staged(p(1), &c).is_some());
        assert!(talk.unstage(p(1), &c).is_some());
        assert!(talk.staged(p(1), &c).is_none());
    }

    #[test]
    fn staged_talk_runs_typed_engine_in_outcome_hook() {
        let fam = SocialFamily::talk().unwrap();
        let c = fam.stage(insult_staged()).unwrap();
        let pl = plan(c.as_str());
        let fx = facts(p(1));
        // Typed price replaces the class-table price.
        let (want_s, _, _) = crate::talk::cost(&TFrame::new(TCls::Insult, p(1), Some(p(2))), &{
            let mut x = TFacts::new(TActor::person(p(1)));
            x.recipient = Some(TRecipient::near(p(2)));
            x
        });
        assert!((fam.cost_extra(&pl, &fx, 999.0) - want_s).abs() < 1e-9);
        assert!(fam.met_extra(&pl, &fx, None).is_some());
        // Allowed by the typed judge.
        let r = fam.judge_extra(&pl, &fx, &ActRuling::allow()).unwrap();
        assert!(r.ok);
        let mut out = Vec::new();
        fam.outcome_extra(&pl, Degree::Success, &fx, p(1), 1, &mut out);
        let run = fam.take_outcome(p(1), &c).expect("typed run kept");
        let o = run.outcome.expect("outcome");
        assert!(o.effects.iter().any(|e| matches!(e, SocEffect::Tie { axis: TieAxis::Grudge, .. })), "{o:?}");
        assert!(o.law.iter().any(|l| l.kind.kind() == we_contracts::effect::OffenceKind::Insulted));
        // Staged facts are consumed, the run is taken once.
        assert!(fam.staged(p(1), &c).is_none());
        assert!(fam.take_outcome(p(1), &c).is_none());
        // Determinism: the same staging and degree give the same typed run.
        let a = insult_staged().run_at(Degree::Success);
        let b = insult_staged().run_at(Degree::Success);
        assert_eq!(a, b);
    }

    #[test]
    fn staged_motion_refusal_replaces_core_ruling() {
        use crate::motion::*;
        let fam = SocialFamily::motion().unwrap();
        let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
        zone.depth_m = Some(2.0);
        zone.flow_ms = Some(0.2);
        zone.crossing_m = Some(20.0);
        let x = MFacts::new(MActor::human(p(1))).with(zone);
        let s = Staged::Motion { f: MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1))), x, roll: rc("motion", "ford") };
        let want = s.refusal().expect("too deep");
        assert_eq!(want.key, "too_deep");
        let c = fam.stage(s).unwrap();
        let r = fam.judge_extra(&plan(c.as_str()), &facts(p(1)), &ActRuling::allow()).unwrap();
        assert!(!r.ok);
        assert_eq!(r.reason, Some(want.coarse));
        assert_ne!(r.reason, Some(RefuseReason::Unclear));
        // An unstaged actor keeps the class-table adapter (allowed for a human).
        let r2 = fam.judge_extra(&plan(c.as_str()), &facts(p(7)), &ActRuling::allow()).unwrap();
        assert!(r2.ok);
    }

    #[test]
    fn generic_traces_name_the_actor() {
        // C5, ACTS-2: the hook is told the actor, so with no Myself entity and no core effect the trace
        // still names him (it used to name person 0). REQ-TRACEKEY: the class's exact key survives.
        use we_acts::ActEffect;
        let fam = SocialFamily::talk().unwrap();
        let pl = plan("talk_society.hug");
        let keys: Vec<&str> = fam.meta(&pl.frame.cls).unwrap().traces.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["scent_transfer"]);
        let bare = we_acts::human_facts();
        let mut out = Vec::new();
        fam.outcome_extra(&pl, Degree::Success, &bare, p(7), 1, &mut out);
        assert!(matches!(out.as_slice(), [ActEffect::Trace { by, key, .. }] if *by == p(7) && key.as_str() == "scent_transfer"), "{out:?}");
        let mut out = Vec::new();
        fam.outcome_extra(&pl, Degree::Success, &facts(p(3)), p(3), 1, &mut out);
        assert!(out.iter().any(|e| matches!(e, ActEffect::Trace { by, .. } if *by == p(3))), "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, ActEffect::Trace { by, .. } if *by == p(0))), "{out:?}");
    }

    #[test]
    fn hooks_without_an_actor_find_no_staging() {
        // C5: a frame that names no actor used to read person 0's staged act.
        use crate::motion::*;
        let fam = SocialFamily::motion().unwrap();
        let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
        zone.depth_m = Some(2.0);
        zone.flow_ms = Some(0.2);
        zone.crossing_m = Some(20.0);
        let x = MFacts::new(MActor::human(p(0))).with(zone);
        let s = Staged::Motion { f: MFrame::new(MCls::Ford, p(0)).dest(Ent::Item(ItemId(1))), x, roll: rc("motion", "ford") };
        assert!(s.refusal().is_some());
        let c = fam.stage(s).unwrap();
        let r = fam.judge_extra(&plan(c.as_str()), &we_acts::human_facts(), &ActRuling::allow()).unwrap();
        assert!(r.ok, "{r:?}");
        assert!(fam.staged(p(0), &c).is_some());
    }

    #[test]
    fn lower_act_maps_expressible_rows() {
        use we_acts::ActEffect;
        assert!(matches!(crate::family::lower_act(&SocEffect::Known { who: p(1), key: format!("item:{}", Ent::Item(ItemId(2)).fact_word()), vals: Vals::new() }), Some(ActEffect::Learn { .. })));
        // A heard fact has a teller, which 'Learn' cannot name: it stays in the typed outcome.
        assert!(crate::family::lower_act(&SocEffect::Known { who: p(1), key: format!("said.{}.oath", p(2)), vals: Vals::new() }).is_none());
        assert!(matches!(crate::family::lower_act(&SocEffect::State { who: Ent::Item(ItemId(2)), key: "broken".into(), on: true, vals: Vals::new() }), Some(ActEffect::StateChange { .. })));
        assert!(crate::family::lower_act(&SocEffect::Time { who: p(1), seconds: 3.0 }).is_none());
    }
}

mod paf_names_spec {
    use crate::paf::{customs_of, name_customs};
    use we_core::id::WorldSeed;
    use we_names::{LanguageId, NameService};

    #[test]
    fn customs_names_are_words_deterministic_and_complete() {
        let svc = NameService::default_service();
        let lang = LanguageId::base(WorldSeed(11), 0);
        let c = customs_of("f1", "earth_cult", 3, None).unwrap();
        let a = name_customs(&c, &svc, lang);
        let b = name_customs(&c, &NameService::default_service(), lang);
        assert_eq!(a, b, "same language and customs give the same words");
        assert_eq!(a.addressee.len(), c.addressee.len());
        assert_eq!(a.festival.len(), c.festivals.len());
        assert_eq!(a.sacred.len(), c.sacred.len());
        assert_eq!(a.rite.len(), c.rites.len());
        for n in a.addressee.values().chain(a.festival.values()).chain(a.sacred.values()) {
            assert!(!n.trim().is_empty());
        }
        for f in &c.festivals {
            assert_eq!(a.rite.get(&f.key), a.festival.get(&f.key), "a festival rite shares the festival's word");
        }
        let other = name_customs(&c, &svc, LanguageId::base(WorldSeed(12), 0));
        assert_ne!(a.addressee, other.addressee, "another language gives other words");
    }
}

// =============================================================================================
// review fixes (pass 5)
// =============================================================================================
mod review_fixes {
    use super::*;
    use we_contracts::keys::DoorId;
    use we_contracts::scales::{DoorKind, DoorState};

    #[test]
    fn band_zero_price_keeps_order() {
        let (fair, floor, ask) = crate::things::band(0);
        assert!(floor <= fair && fair <= ask, "{floor} {fair} {ask}");
        for fair in [1u32, 2, 4, 10, 1000] {
            let (f, fl, a) = crate::things::band(fair);
            assert!(fl <= f && f <= a);
        }
    }

    #[test]
    fn haggle_free_good_does_not_panic() {
        use crate::things::*;
        let mut x = XFacts::new(p(1));
        x.place = Some(we_core::id::PlaceId(5));
        x.present = vec![p(1), p(2)];
        x.prices.insert("soap".into(), 0);
        x.things.insert(p(2), std::collections::BTreeMap::from([("soap".to_string(), 4)]));
        let f = XFrame::new(XCls::Haggle, p(1)).p(XEnt::Counted(we_contracts::keys::GoodId::new("soap").expect("valid key"))).src(XEnt::Person(p(2)));
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.agreed = Some(false);
        let r = run(&f, &x, &phys, &rc("things", "haggle"));
        assert!(r.price.is_none_or(|v| v == 0), "{r:?}");
    }

    #[test]
    fn missing_sheet_is_gap_knowledge() {
        use crate::knowledge::*;
        let mut s = KEnt::thing();
        s.kind = KKind::Group;
        s.count = Some(40);
        let x = KFacts::human(p(1)).with(Ent::Item(ItemId(6)), s);
        let f = KFrame::new(KCls::Count, p(1)).patient(Ent::Item(ItemId(6)));
        let (_, o) = run(&f, &x, &FixedPhysics::default(), &rc("knowledge", "count"), 1.0).unwrap();
        assert_eq!(o.result, "gap");
        assert!(o.effects.is_empty());
        assert_eq!(o.gaps, vec![Gap::new("sheet", &["skill"])]);
    }

    #[test]
    fn missing_gravity_is_gap_for_drag() {
        use crate::motion::*;
        let mut x = MFacts::new(MActor::human(p(1)));
        x.g = None;
        let k = cost(&MFrame::new(MCls::Drag, p(1)), &x);
        assert_eq!(k.gap, Some(Gap::new("planet", &["g"])));
    }

    #[test]
    fn break_door_through_space_door_act() {
        use crate::violence::*;
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.force_n.insert(p(1), 500.0);
        phys.dies.insert(1000, 500);
        let force = break_force(500.0, 1.0, 500.0);
        let fx = |strength: Option<f64>| {
            let mut v = VPatient::person(p(2), 0.5);
            v.id = Ent::Door(DoorId(4));
            v.kind = PKind::Door;
            let mut sd = we_contracts::space::Door::new(DoorId(4), DoorKind::Door, DoorState::Closed);
            sd.strength_n = strength;
            v.door = Some(VDoor { id: Ent::Door(DoorId(4)), state: DoorState::Closed, lockable: true, key_ok: None, strength_n: None, strength_missing: Vec::new(), space: Some(sd) });
            let mut x = VFacts::new(VActor::person(p(1)));
            x.timing = Timing::of(&crate::tests::Hands(1.0), p(1));
            x.patient = Some(v);
            x
        };
        let blows = SimpleBlows { dice: None };
        let f = VFrame::new(VCls::BreakBarrier, p(1), Some(Ent::Door(DoorId(4))));
        let kit = VKit { phys: &phys, body: &blows, roll: rc("violence", "break_barrier") };
        let raw = execute(&f, &fx(Some(force * 0.99)), &kit).unwrap();
        assert_eq!((raw.ok, raw.door_to, raw.degree), (Some(true), Some(DoorState::Open), Some(2)));
        assert_eq!(result_of(&raw), VResult::Ok);
        let raw = execute(&f, &fx(Some(force * 1.01)), &kit).unwrap();
        assert_eq!((raw.ok, raw.door_to), (Some(false), None));
        let g = execute(&f, &fx(None), &kit).unwrap_err();
        assert_eq!(g.what, "strength_unset");
    }

    #[test]
    fn text_units_count_chars_not_bytes() {
        use crate::knowledge::*;
        let x = KFacts::human(p(1));
        let a = cost(&KFrame::new(KCls::Read, p(1)).topic(&"ж".repeat(800)), &x);
        let b = cost(&KFrame::new(KCls::Read, p(1)).topic(&"z".repeat(800)), &x);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        let c = cost(&KFrame::new(KCls::Read, p(1)).topic(&"z".repeat(1600)), &x);
        assert_ne!(format!("{b:?}"), format!("{c:?}"), "topic length must matter for the test to bite");
    }
}

// =============================================================================================
// integration fixes, round 5: motion drag/wade through the body crate, delegated violence quals,
// haggle without an automatic deal and with persuasion grounds
// =============================================================================================
mod round5_fixes {
    use super::*;
    use crate::motion::*;
    use std::cell::RefCell;
    use we_body::locomotion as loco;
    use we_body::params::BodyParams;
    use we_checks::dice::RollKey;
    use we_core::id::ItemId;

    fn drag_facts(kg: f64, g: Option<f64>) -> MFacts {
        let mut x = MFacts::new(MActor::human(p(1))).with(PEnt::new(EntKind::Thing, Ent::Item(ItemId(3))).at(10.0).mass(kg));
        x.g = g;
        x
    }
    fn drag_frame() -> MFrame {
        MFrame::new(MCls::Drag, p(1)).patient(Ent::Item(ItemId(3)))
    }
    fn plan_of(x: &MFacts, kg: f64) -> we_contracts::body::DragPlan {
        let a = &x.actor;
        let env = loco::DragEnv::land(body_ground(x.place.surface), 0.0).with_g(x.g.unwrap());
        loco::drag_plan(&[loco::Carrier { view: mover_view(a), max_force_n: a.max_force_n.unwrap() }], kg, 0.0, &env, 10.0, &BodyParams::default())
    }

    #[test]
    fn drag_speed_and_met_come_from_body_drag_plan() {
        let x = drag_facts(50.0, Some(9.81));
        let k = cost(&drag_frame(), &x);
        let plan = plan_of(&x, 50.0);
        assert!(plan.possible, "{plan:?}");
        assert!(k.refuse.is_none() && k.gap.is_none(), "{k:?}");
        assert!((k.speed_ms - plan.speed_ms).abs() < 1e-12, "{k:?} vs {plan:?}");
        assert_eq!(k.met_value, Some(plan.met));
        assert_eq!(k.metres, Some(10.0));
        assert!((k.seconds.unwrap() - 10.0 / plan.speed_ms).abs() < 1e-9);
    }

    #[test]
    fn drag_feels_planet_gravity_through_drag_plan() {
        // 50 kg on soil (body drag_mu 0.55): 270 N at 9.81 m/s2 is within a 400 N pull, 550 N at 20 m/s2 is not.
        let earth = cost(&drag_frame(), &drag_facts(50.0, Some(9.81)));
        assert!(earth.refuse.is_none(), "{earth:?}");
        let heavy = cost(&drag_frame(), &drag_facts(50.0, Some(20.0)));
        assert_eq!(heavy.refuse, Some(MReason::CantMove), "{heavy:?}");
        assert_eq!(heavy.speed_ms, 0.0);
        let light = cost(&drag_frame(), &drag_facts(50.0, Some(1.62)));
        assert!(light.refuse.is_none() && light.speed_ms >= earth.speed_ms, "{light:?} {earth:?}");
    }

    #[test]
    fn drag_without_max_force_is_gap() {
        let mut x = drag_facts(50.0, Some(9.81));
        x.actor.max_force_n = None;
        let k = cost(&drag_frame(), &x);
        assert_eq!(k.gap, Some(Gap::new("body", &["max_force_n"])));
    }

    #[test]
    fn staged_drag_met_is_the_plan_met() {
        use crate::family::SocialFamily;
        use crate::staging::Staged;
        use std::collections::BTreeMap;
        use we_acts::{ActFamily, Plan};
        use we_contracts::acts::{ActFrame, EntityFacts};
        use we_contracts::keys::ClassId;
        use we_contracts::scales::{EntityKind, FrameSource};
        let x = drag_facts(50.0, Some(9.81));
        let want = plan_of(&x, 50.0).met;
        let s = Staged::Motion { f: drag_frame(), x, roll: rc("motion", "drag") };
        assert_eq!(s.met_value(), Some(want));
        let fam = SocialFamily::motion().unwrap();
        let c = fam.stage(s).unwrap();
        let plan = Plan { frame: ActFrame { cls: ClassId::new(c.as_str()).unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
        let facts = we_acts::human_facts().with_entity(Ent::Actor(p(1)), EntityFacts { kind: EntityKind::Myself, words: vec![], props: vec![], reach: true, held: false, mass_kg: None, owner: None, state: None, mine: true, item_kind: None });
        assert_eq!(fam.met_extra(&plan, &facts, None), Some(want));
    }

    fn ford(depth: f64) -> MFacts {
        let mut z = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
        z.depth_m = Some(depth);
        z.flow_ms = Some(0.1);
        z.crossing_m = Some(20.0);
        let mut x = MFacts::new(MActor::human(p(1))).with(z);
        x.place.surface = MSurface::Bottom;
        x
    }

    #[test]
    fn wade_speed_is_body_walk_with_depth() {
        let f = MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1)));
        let mut last = f64::INFINITY;
        for depth in [0.3, 0.6, 0.9, 1.1] {
            let x = ford(depth);
            let k = cost(&f, &x);
            let env = loco::MoveEnv { slope: 0.0, ground: loco::Ground::Riverbed, depth_m: depth, lux: x.place.lux, load_kg: 0.0 };
            let body = loco::speed_ms(&mover_view(&x.actor), loco::Gait::Walk, &env, &BodyParams::default());
            let want = body.min(x.actor.speeds.walk.unwrap());
            assert!((k.speed_ms - want).abs() < 1e-12, "depth {depth}: {k:?} want {want}");
            assert!(k.speed_ms < last, "speed must fall with depth: {depth} {k:?}");
            last = k.speed_ms;
        }
    }

    #[test]
    fn delegated_violence_carries_no_quals() {
        use crate::violence::*;
        let mut x = VFacts::new(VActor::person(p(1)));
        x.patient = Some(VPatient::person(p(2), 0.5));
        let r = judge(&VFrame::new(VCls::Execute, p(1), Some(Ent::Actor(p(2)))), &x);
        assert!(r.ok, "{r:?}");
        assert_eq!(r.delegate.as_ref().map(|d| d.verb.as_str()), Some("strike"));
        assert!(r.quals.is_empty(), "delegate judges and qualifies: {:?}", r.quals);
    }

    fn haggle_facts(fair: u32) -> crate::things::XFacts {
        let mut x = crate::things::XFacts::new(p(1));
        x.place = Some(we_core::id::PlaceId(5));
        x.present = vec![p(1), p(2)];
        x.prices.insert("soap".into(), fair);
        x.things.insert(p(2), std::collections::BTreeMap::from([("soap".to_string(), 4)]));
        x
    }
    fn haggle_frame() -> crate::things::XFrame {
        use crate::things::*;
        XFrame::new(XCls::Haggle, p(1)).p(XEnt::Counted(we_contracts::keys::GoodId::new("soap").expect("valid key"))).src(XEnt::Person(p(2))).to(p(2))
    }

    #[test]
    fn haggle_refused_three_times_is_no_deal() {
        for fair in [10, 1] {
            let mut phys = FixedPhysics::degree(Degree::Success);
            phys.agreed = Some(false);
            let r = crate::things::run(&haggle_frame(), &haggle_facts(fair), &phys, &rc("things", "haggle"));
            assert_eq!(r.price, None, "fair {fair}: {r:?}");
            assert_eq!(r.reason.as_deref(), Some("trade.no_deal"), "fair {fair}: {r:?}");
            assert!(!r.ok, "fair {fair}: {r:?}");
        }
    }

    /// A port that refuses and records the grounds weights it was given.
    struct Recorder {
        inner: FixedPhysics,
        seen: RefCell<Vec<Vec<f64>>>,
    }
    impl Physics for Recorder {
        fn check(&self, a: ActorId, s: &CheckSpec, k: &RollKey) -> Option<Degree> {
            self.inner.check(a, s, k)
        }
        fn opposed(&self, a: ActorId, o: ActorId, s: &CheckSpec, k: &RollKey) -> Option<(Degree, Degree, bool)> {
            self.inner.opposed(a, o, s, k)
        }
        fn force_vs_force(&self, a: ActorId, b: ActorId, k: &RollKey) -> Option<(bool, Option<Degree>)> {
            self.inner.force_vs_force(a, b, k)
        }
        fn effective_force_n(&self, a: ActorId) -> Option<f64> {
            self.inner.effective_force_n(a)
        }
        fn stealth_vs_attention(&self, h: ActorId, o: ActorId, act: bool, s: &CheckSpec, k: &RollKey) -> Option<(Degree, bool)> {
            self.inner.stealth_vs_attention(h, o, act, s, k)
        }
        fn persuade(&self, _a: ActorId, _t: ActorId, _tr: i32, _topic: &str, _c: f64, _k: &RollKey) -> Option<bool> {
            self.seen.borrow_mut().push(Vec::new());
            Some(false)
        }
        fn persuade_with(&self, _a: ActorId, _t: ActorId, _tr: i32, _topic: &str, _c: f64, g: &[we_checks::social::Ground], _k: &RollKey) -> Option<bool> {
            assert!(g.iter().all(|g| g.kind == we_checks::social::GroundKind::Benefit), "{g:?}");
            self.seen.borrow_mut().push(g.iter().map(|g| g.weight).collect());
            Some(false)
        }
        fn die(&self, k: &RollKey, s: u32) -> u32 {
            self.inner.die(k, s)
        }
    }

    #[test]
    fn haggle_passes_benefit_grounds_per_round() {
        let phys = Recorder { inner: FixedPhysics::degree(Degree::Success), seen: RefCell::new(Vec::new()) };
        let r = crate::things::run(&haggle_frame(), &haggle_facts(10), &phys, &rc("things", "haggle"));
        assert_eq!(r.reason.as_deref(), Some("trade.no_deal"), "{r:?}");
        assert_eq!(*phys.seen.borrow(), vec![vec![0.3], vec![0.5], vec![0.7]]);
    }

    #[test]
    fn judge_physics_weighs_persuasion_grounds() {
        use we_core::id::WorldSeed;
        use we_core::scale::SkillId;
        let phys = JudgePhysics::new(WorldSeed(11)).with_sheet(p(1), 30.0, &[(SkillId::PERSUASION, 60)]).with_sheet(p(2), 30.0, &[]);
        let g = [crate::things::haggle_ground(2)];
        let (mut bare, mut grounded) = (0, 0);
        for n in 0..40u64 {
            let k = RollKey::new(("haggle-test", n));
            bare += usize::from(phys.persuade(p(1), p(2), 0, "haggle:soap", 50.0, &k) == Some(true));
            grounded += usize::from(phys.persuade_with(p(1), p(2), 0, "haggle:soap", 50.0, &g, &k) == Some(true));
        }
        // No grounds and no goodwill: a refusal without a roll; a benefit ground earns a roll.
        assert_eq!(bare, 0);
        assert!(grounded > 0, "{grounded}");
    }
}
