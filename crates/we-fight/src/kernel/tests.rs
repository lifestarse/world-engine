//! Tests of the kernel ports: faints, choking, water, heat and cold, blood loss, morale, aid, species moves, attack records and gaps.

use super::*;
use crate::catalog::MoveKind;
use crate::codes::Code;
use crate::ctx::{Cx, FightCtx};
use crate::ops::ck;
use crate::resolve::{resolve_moment, MomentResult};
use crate::stub::{fight_state, sheet};
use we_contracts::actions::TargetRef;
use we_contracts::body::BodyEnv;
use we_contracts::keys::{SideId, SpeciesId, ZoneId};
use we_core::id::{PersonId, WorldSeed};

const HALF_M: f64 = 0.5;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}
fn rng() -> Stream {
    Stream::root(WorldSeed(1))
}
fn water(depth_m: f64) -> BodyEnv {
    BodyEnv {
        water_c: Some(20.0),
        depth_m: Some(depth_m),
        ..BodyEnv::default()
    }
}
fn place(env: BodyEnv, statuses: &[FightStatus], posture: Posture, airway: Airway) -> PlaceEnv {
    PlaceEnv {
        body_env: env,
        statuses: statuses.iter().copied().collect(),
        posture,
        airway,
    }
}
fn advance(k: &KernelPorts, s: &ActorSheet, pl: &PlaceEnv) -> EnvStepResult {
    k.env_advance(s, pl, 3.0, rng(), 1.0)
        .value()
        .expect("a value")
}
fn saw(r: &EnvStepResult, k: BodyEnvEventKind) -> bool {
    r.events.iter().any(|e| e.kind == k)
}
/// Fighters on a line, 20 m apart, each on the side given.
fn state(sides: &[(u64, u64)]) -> FightState {
    let rows: Vec<_> = sides
        .iter()
        .enumerate()
        .map(|(i, (n, side))| (p(*n), Xy::new(20.0 * i as f64, 0.0), SideId(*side)))
        .collect();
    let mut st = fight_state(&rows);
    st.env.body.water_c = Some(20.0);
    st
}
fn faint(st: &mut FightState, a: ActorId) {
    st.status.entry(a).or_default().insert(FightStatus::Fainted);
    let b = st.bodies.get_mut(&a).unwrap();
    for k in [cond::FAINTED, cond::PRONE] {
        b.conditions.insert(
            ck(k),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
}
/// Clears the faint as the shock phase and we-world's sync do; the body stays prone.
fn wake(st: &mut FightState, a: ActorId) {
    st.status
        .entry(a)
        .or_default()
        .remove(&FightStatus::Fainted);
    st.bodies
        .get_mut(&a)
        .unwrap()
        .conditions
        .remove(&ck(cond::FAINTED));
}
/// One moment in which nobody moves but a holder who keeps the hold on a captive, if given.
fn resolved(st: &FightState, keep: Option<(ActorId, ActorId)>, k: &KernelPorts) -> MomentResult {
    let moves = keep
        .into_iter()
        .map(|(h, c)| {
            (
                h,
                Move {
                    actor: h,
                    key: MoveKind::Keep.move_key(),
                    target: Some(TargetRef::Actor(c)),
                    target_kind: TargetKind::Enemy,
                },
            )
        })
        .collect();
    resolve_moment(
        st,
        &moves,
        &FightCtx::new(Stream::root(WorldSeed(7)), 3.0),
        k,
    )
    .expect("resolves")
}
fn moment(st: &FightState, k: &KernelPorts) -> FightState {
    resolved(st, None, k).state
}
fn has(events: &[FightEvent], code: Code, a: ActorId) -> bool {
    events
        .iter()
        .any(|e| e.code.as_str() == code.key() && e.actor == Some(a))
}
fn cause(events: &[FightEvent], code: Code, a: ActorId) -> Option<serde_json::Value> {
    events
        .iter()
        .find(|e| e.code.as_str() == code.key() && e.actor == Some(a))
        .map(|e| e.data.get()["cause"].clone())
}

/// REQ-BODY-10: the bare kernel port has the body's aid rule, the only one there is: the factor of severity
/// and degree on the worst bleeder alone, after a failed check too, and a tourniquet on one limb only.
#[test]
fn the_kernel_aid_is_the_aid_rule_of_the_body() {
    let k = KernelPorts::new();
    let wound = |id: u64, part: BodyPart, severity: u8, bleed: f64| {
        let mut w = Wound::new(
            WoundId(id),
            Some(part),
            WoundKind::Cut,
            severity,
            Instant::at_minute(0),
        );
        w.bleed_ml_min = bleed;
        w
    };
    let mut helper = sheet(p(1));
    helper.skills.insert(SkillId::SURGERY, 50);
    let mut patient = sheet(p(2));
    patient.wounds = vec![
        wound(1, BodyPart::Chest, 3, 80.0),
        wound(2, BodyPart::LeftArm, 3, 40.0),
        wound(3, BodyPart::LeftArm, 2, 10.0),
    ];
    let (mut held, mut failed) = (0, 0);
    for i in 0..100 {
        let r = k
            .aid(
                &helper,
                &patient,
                AidKind::Bandage,
                Stream::root(WorldSeed(i)),
            )
            .value()
            .expect("a value");
        let degree = r.degree.expect("a bandage is a check");
        assert_eq!(r.done, degree.is_success());
        assert_eq!(
            r.sheet.wounds[0].bleed_ml_min,
            80.0 * cb::bandage_bleed_factor(3, degree),
            "{degree:?}"
        );
        assert_eq!(r.sheet.wounds[0].treated, Treatment::Dressing);
        assert_eq!(
            r.sheet.wounds[1..],
            patient.wounds[1..],
            "only the worst bleeder"
        );
        if r.done {
            held += 1
        } else {
            failed += 1
        }
    }
    assert!(held > 0 && failed > 0, "{held} held, {failed} failed");
    let r = k
        .aid(&helper, &patient, AidKind::Tourniquet, rng())
        .value()
        .expect("a value");
    assert_eq!(
        (r.done, r.degree),
        (true, None),
        "a tourniquet needs no check"
    );
    assert_eq!(
        r.sheet.wounds[0], patient.wounds[0],
        "the chest takes no tourniquet"
    );
    assert!(r.sheet.wounds[1..]
        .iter()
        .all(|w| w.tourniquet_s == Some(0.0) && w.bleed_ml_min == 0.0));
    let r = k
        .aid(&helper, &patient, AidKind::Press, rng())
        .value()
        .expect("a value");
    assert_eq!(r.sheet.wounds[0].bleed_ml_min, 80.0 * cb::PRESS_FACTOR);
    assert_eq!(r.sheet.wounds[1..], patient.wounds[1..]);
    // Nothing to treat, and a helper who is out: refused, the sheet as it was.
    patient.wounds.truncate(1);
    let r = k
        .aid(&helper, &patient, AidKind::Tourniquet, rng())
        .value()
        .expect("a value");
    assert_eq!((r.done, &r.sheet), (false, &patient));
    helper.conditions.insert(
        ck(cond::UNCONSCIOUS),
        SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let r = k
        .aid(&helper, &patient, AidKind::Bandage, rng())
        .value()
        .expect("a value");
    assert_eq!((r.done, r.degree, &r.sheet), (false, None, &patient));
}

#[test]
fn a_woken_body_lifts_its_head_out_of_shallow_water() {
    let mapped = KernelPorts::new().with_water(WaterZone {
        center: Xy::new(0.0, 0.0),
        r_m: 2.0,
        depth_m: HALF_M,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    });
    let mut whole = state(&[(1, 1), (2, 2)]);
    whole.env.body.depth_m = Some(HALF_M);
    for (k, mut st) in [
        (mapped, state(&[(1, 1), (2, 2)])),
        (KernelPorts::new(), whole),
    ] {
        faint(&mut st, p(1));
        let mut st = moment(&st, &k);
        assert!(st.has_status(p(1), FightStatus::Under));
        assert_eq!(st.bodies[&p(1)].body.breath_held_s, Some(3.0));
        wake(&mut st, p(1));
        let st = moment(&st, &k);
        assert!(
            !st.has_status(p(1), FightStatus::Under),
            "awake in 0.5 m: the head is up"
        );
        assert!(
            st.bodies[&p(1)].body.breath_held_s.is_none()
                && !st.bodies[&p(1)].body.sank_unconscious
        );
    }
}

#[test]
fn only_a_faint_under_water_ends_by_waking() {
    let k = KernelPorts::new();
    // a chosen dive in the same water stays under: only a move ends it
    let under = |d: f64| {
        place(
            water(d),
            &[FightStatus::Under],
            Posture::Stand,
            Airway::Water,
        )
    };
    let r = advance(&k, &sheet(p(1)), &under(HALF_M));
    assert!(!saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s == Some(3.0));
    // a woken body in water over its head stays under too, until the water lets it stand
    let r = advance(
        &k,
        &sheet(p(1)),
        &place(
            water(2.5),
            &[FightStatus::Fainted],
            Posture::LieDown,
            Airway::Open,
        ),
    );
    assert!(saw(&r, BodyEnvEventKind::Under) && r.sheet.body.sank_unconscious);
    let r = advance(&k, &r.sheet, &under(2.5));
    assert!(!saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s == Some(6.0));
    let r = advance(&k, &r.sheet, &under(HALF_M));
    assert!(saw(&r, BodyEnvEventKind::Surfaced) && r.sheet.body.breath_held_s.is_none());
}

#[test]
fn a_fainted_body_moved_to_ankle_deep_water_surfaces() {
    let zone = |x: f64, depth_m: f64| WaterZone {
        center: Xy::new(x, 0.0),
        r_m: 2.0,
        depth_m,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    };
    let k = KernelPorts::new()
        .with_water(zone(0.0, HALF_M))
        .with_water(zone(10.0, 0.1));
    let mut st = state(&[(1, 1), (2, 2)]);
    faint(&mut st, p(1));
    let mut st = moment(&st, &k);
    assert!(st.has_status(p(1), FightStatus::Under));
    st.arena.pos.insert(p(1), Xy::new(10.0, 0.0));
    let st = moment(&st, &k);
    assert!(st.has_status(p(1), FightStatus::Fainted) && !st.has_status(p(1), FightStatus::Under));
    assert!(st.bodies[&p(1)].body.breath_held_s.is_none());
}

#[test]
fn a_body_out_from_blood_loss_sinks_and_holds_no_breath() {
    let k = KernelPorts::new();
    let bled = |share: f64| {
        let mut s = sheet(p(1));
        s.blood_lost_l = share * we_checks::body_ref::blood_volume_l(&actor_of(&s).unwrap().body);
        s
    };
    assert_eq!(
        k.vital_status(&bled(0.42)).value(),
        Some(VitalStatus::Unconscious)
    );
    // no Fainted status and no condition: the blood loss alone
    let afloat = place(water(2.0), &[], Posture::LieDown, Airway::Open);
    let r = advance(&k, &bled(0.42), &afloat);
    assert!(
        saw(&r, BodyEnvEventKind::Under) && saw(&r, BodyEnvEventKind::Aspirate),
        "{:?}",
        r.events
    );
    assert!(r.sheet.body.sank_unconscious && r.sheet.body.breath_held_s == Some(3.0));
    // in shock but awake he keeps his head up
    let r = advance(&k, &bled(0.3), &afloat);
    assert!(!saw(&r, BodyEnvEventKind::Under) && r.sheet.body.breath_held_s.is_none());
    // already under: the hold is 0 s, not the 60 s of a diver
    let under = place(
        water(2.0),
        &[FightStatus::Under],
        Posture::LieDown,
        Airway::Water,
    );
    assert!(saw(
        &advance(&k, &bled(0.42), &under),
        BodyEnvEventKind::Aspirate
    ));
    assert!(!saw(
        &advance(&k, &bled(0.3), &under),
        BodyEnvEventKind::Aspirate
    ));
}

#[test]
fn the_posture_of_the_place_decides_whether_the_water_covers_the_face() {
    let k = KernelPorts::new();
    let out = |posture: Posture| {
        advance(
            &k,
            &sheet(p(1)),
            &place(water(0.6), &[FightStatus::Fainted], posture, Airway::Open),
        )
    };
    assert!(saw(&out(Posture::LieDown), BodyEnvEventKind::Under));
    let upright = out(Posture::Stand);
    assert!(!saw(&upright, BodyEnvEventKind::Under) && upright.sheet.body.breath_held_s.is_none());
}

#[test]
fn an_empty_shivering_reserve_cools_faster() {
    let k = KernelPorts::new();
    let icy = place(
        BodyEnv {
            water_c: Some(2.0),
            depth_m: Some(1.0),
            ..BodyEnv::default()
        },
        &[],
        Posture::Stand,
        Airway::Open,
    );
    let core = |reserve: f64| {
        let mut s = sheet(p(1));
        s.body.shiver_reserve = Some(reserve);
        let out = k
            .env_advance(&s, &icy, 1800.0, rng(), 1.0)
            .value()
            .expect("a value")
            .sheet
            .body;
        assert!(
            out.shiver_reserve
                .is_some_and(|r| r <= reserve && (reserve == 0.0 || r < reserve)),
            "{out:?}"
        );
        out.core_c.expect("a cooled core")
    };
    let (full, empty) = (core(1.0), core(0.0));
    assert!(empty < full - 0.1, "empty {empty} vs full {full}");
}

#[test]
fn a_body_that_breathes_elsewhere_is_not_drowned_by_the_fight() {
    let water_kinds = [
        BodyEnvEventKind::Under,
        BodyEnvEventKind::Aspirate,
        BodyEnvEventKind::Faint,
        BodyEnvEventKind::Drowned,
    ];
    // (statuses, airway): floating unconscious with the head above, and held under while awake
    for (st, airway) in [
        (FightStatus::Fainted, Airway::Open),
        (FightStatus::Under, Airway::Water),
    ] {
        let pl = place(water(2.5), &[st], Posture::LieDown, airway);
        let run = |k: &KernelPorts| {
            let (mut s, mut kinds) = (sheet(p(1)), Vec::new());
            for _ in 0..100 {
                let r = advance(k, &s, &pl);
                kinds.extend(r.events.iter().map(|e| e.kind));
                s = r.sheet;
            }
            (s, kinds)
        };
        let (s, kinds) = run(&KernelPorts::new().with_water_breath_elsewhere(p(1)));
        assert!(!kinds.iter().any(|k| water_kinds.contains(k)), "{kinds:?}");
        assert!(s.body.breath_held_s.is_none() && s.body.immersed_s.is_some());
        // the kernel's own clock still drowns a fighter without another body
        let (_, kinds) = run(&KernelPorts::new().with_water_breath_elsewhere(p(2)));
        assert!(kinds.contains(&BodyEnvEventKind::Drowned));
    }
}

fn wkey(name: &str) -> WeaponKey {
    WeaponKey::new(name).unwrap()
}
/// A blow of fighter 1 at fighter 2, always from the same stream.
fn blow(k: &KernelPorts, weapon: &str, armor: Vec<WeaponKey>) -> Known<StrikeResult> {
    let spec = StrikeSpec {
        weapon: wkey(weapon),
        defense: None,
        anticipated: false,
        advantage: 0,
        disadvantage: 0,
        defense_disadvantage: 0,
        armor,
        distance_m: 1.0,
        sharp: false,
        edge: 1.0,
    };
    let env = FightEnv {
        lux: 500.0,
        footing: Footing::Good,
        situation: None,
        body: BodyEnv::default(),
        blow_db: None,
        ambient_db: None,
        gravity: we_core::units::G0,
    };
    k.strike_wound(&sheet(p(1)), &sheet(p(2)), &spec, rng(), &env)
}

#[test]
fn an_unknown_armour_row_is_a_gap() {
    let k = KernelPorts::new();
    assert!(matches!(
        blow(&k, "sword", vec![wkey("mail")]),
        Known::Value(_)
    ));
    assert!(matches!(
        blow(&KernelPorts::new(), "sword", vec![wkey("no_such_armour")]),
        Known::Gap(_)
    ));
}

#[test]
fn another_record_under_a_logged_attack_id_is_a_gap() {
    assert!(
        blow(&KernelPorts::new(), "club", vec![]).is_known(),
        "alone the club strikes"
    );
    let k = KernelPorts::new();
    let first = blow(&k, "sword", vec![]);
    assert!(first.is_known());
    // the same stream and the same two fighters give the same attack id, but another weapon
    assert_eq!(
        blow(&k, "club", vec![]),
        Known::Gap(gap_of(we_checks::CheckError::Mismatch("attack id")))
    );
    // the refusal leaves the first record in place and the ledger usable
    assert_eq!(blow(&k, "sword", vec![]), first);
    let ledger = k.take_attacks();
    assert_eq!(
        ledger.iter().map(|r| r.weapon()).collect::<Vec<_>>(),
        ["sword"]
    );
}

#[test]
fn a_catalogue_weapon_without_a_valid_key_is_a_gap_and_no_fist() {
    let mut k = KernelPorts::new();
    let mut bad = k.catalog.weapon("club").unwrap().clone();
    bad.name = "Bad Club!".to_string();
    k.catalog
        .to_mut()
        .weapons
        .insert("bad_club".to_string(), bad);
    assert_eq!(
        k.weapon(&wkey("bad_club")),
        Known::Gap(Gap::new("fight.weapon_key").about("Bad Club!"))
    );
    // a beast's weapons are given whole or not at all, never one short
    let mut info = state(&[(1, 1)]).info[&p(1)].clone();
    info.natural_weapons = vec![wkey("club"), wkey("knife")];
    let keys = |info: &CombatantInfo| {
        k.natural_weapons(info, &sheet(p(1)))
            .into_iter()
            .map(|w| w.key)
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&info), info.natural_weapons);
    for unusable in ["bad_club", "no_such_weapon"] {
        info.natural_weapons = vec![wkey("club"), wkey(unusable)];
        assert!(keys(&info).is_empty(), "{unusable}");
    }
}

/// REQ-FIGHT-2: the species card takes the moves a body cannot do off its menu, and says why.
#[test]
fn the_species_card_shapes_the_option_menu() {
    let k = KernelPorts::new();
    let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
    let cx = Cx {
        p: &k,
        ctx: &ctx,
        m: 0,
    };
    let mut st = state(&[(1, 1), (2, 2)]);
    st.env.body.depth_m = Some(1.5);
    // a free place to swim to
    st.arena.places.insert(
        ZoneId(1),
        FightPlace {
            pos: Xy::new(0.0, 30.0),
            r_m: 1.0,
            kind: FightPlaceKind::Ground,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        },
    );
    let moves = [
        MoveKind::Flee,
        MoveKind::Swim,
        MoveKind::Float,
        MoveKind::Dive,
        MoveKind::Hold,
    ];
    let (run, swim) = (Some("species.cannot_run"), Some("species.cannot_swim"));
    for (card, refusals) in [
        (None, [None; 5]),
        (
            Some(SpeciesCard {
                run: true,
                swim: true,
            }),
            [None; 5],
        ),
        (
            Some(SpeciesCard {
                run: false,
                swim: true,
            }),
            [run, None, None, None, None],
        ),
        (
            Some(SpeciesCard {
                run: true,
                swim: false,
            }),
            [None, swim, swim, swim, None],
        ),
    ] {
        let info = st.info.get_mut(&p(1)).unwrap();
        (info.kind, info.species, info.species_card) =
            (CombatantKind::Beast, Some(SpeciesId(9)), card);
        let info = info.clone();
        let menu: Vec<MoveKind> = crate::options::options(&cx, &st, p(1))
            .into_iter()
            .map(|o| o.key)
            .collect();
        for (m, why) in moves.into_iter().zip(refusals) {
            assert_eq!(menu.contains(&m), why.is_none(), "{card:?} {m:?}");
            let (can, code) = k.species_can(&info, &m.move_key(), 5.0);
            assert_eq!(
                (can, code.as_ref().map(|c| c.as_str())),
                (why.is_none(), why),
                "{card:?} {m:?}"
            );
        }
    }
}

#[test]
fn a_choke_puts_a_woken_captive_out_again() {
    let k = KernelPorts::new();
    let land = BodyEnv {
        air_c: Some(20.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let mut s = sheet(p(1));
    let awake = place(land.clone(), &[], Posture::LieDown, Airway::Compressed);
    for _ in 0..5 {
        s = advance(&k, &s, &awake).sheet;
    }
    assert_eq!(s.body.choke_out_s, Some(0.0), "out at 15 s");
    let out = place(
        land,
        &[FightStatus::Fainted],
        Posture::LieDown,
        Airway::Compressed,
    );
    let r = advance(&k, &s, &out);
    assert!(!saw(&r, BodyEnvEventKind::Faint), "already out");
    // the faint was cleared while the neck stays compressed
    let r = advance(&k, &r.sheet, &awake);
    let e = r
        .events
        .iter()
        .find(|e| e.kind == BodyEnvEventKind::Faint)
        .expect("out again");
    assert_eq!(
        (e.cause.as_ref().map(|c| c.as_str()), e.at_s),
        (Some("asphyxia"), 0.0)
    );
}

#[test]
fn a_choked_out_corpse_is_not_stepped_and_never_wakes() {
    let k = KernelPorts::new();
    let woke = |st: &FightState| {
        let mut st = st.clone();
        let woke = (0..10).any(|_| {
            let r = resolved(&st, None, &k);
            st = r.state;
            has(&r.events, Code::Woke, p(1))
        });
        (woke, st.bodies[&p(1)].clone())
    };
    let mut st = state(&[(1, 1), (2, 2)]);
    faint(&mut st, p(1));
    st.bodies.get_mut(&p(1)).unwrap().body.choke_out_s = Some(0.0);
    assert!(woke(&st).0, "alive it comes to");
    st.status
        .entry(p(1))
        .or_default()
        .extend([FightStatus::Dead, FightStatus::Out]);
    assert_eq!(woke(&st), (false, st.bodies[&p(1)].clone()));
}

#[test]
fn a_choke_past_its_faint_time_keeps_a_captive_out_who_fainted_from_shock() {
    let k = KernelPorts::new();
    let mut st = state(&[(1, 1), (2, 2)]);
    st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
    faint(&mut st, p(1));
    st.grabbed.insert(
        p(2),
        Grab {
            target: p(1),
            what: GrabWhat::Body,
            item: None,
        },
    );
    // out from shock before the choke: no choke faint was ever reported
    st.bodies.get_mut(&p(1)).unwrap().body.breath_held_s = Some(20.0);
    let mut r = resolved(&st, Some((p(2), p(1))), &k);
    assert!(
        has(&r.events, Code::Choked, p(2)) && !has(&r.events, Code::Fainted, p(1)),
        "{:?}",
        r.events
    );
    assert_eq!(r.state.bodies[&p(1)].body.choke_out_s, Some(0.0));
    // a trace of blood loss calls for a shock save, which holds
    r.state.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.01;
    let r = resolved(&r.state, Some((p(2), p(1))), &k);
    assert!(
        has(&r.events, Code::Choked, p(2)) && !has(&r.events, Code::Shock, p(1)),
        "{:?}",
        r.events
    );
    assert!(r.state.has_status(p(1), FightStatus::Fainted));
}

#[test]
fn the_choke_clock_starts_only_for_a_faint() {
    let k = KernelPorts::new();
    let clock = |blood_share: f64, held: f64, statuses: &[FightStatus]| {
        let mut s = sheet(p(1));
        s.blood_lost_l =
            blood_share * we_checks::body_ref::blood_volume_l(&actor_of(&s).unwrap().body);
        s.body.breath_held_s = Some(held);
        advance(
            &k,
            &s,
            &place(
                BodyEnv::default(),
                statuses,
                Posture::LieDown,
                Airway::Compressed,
            ),
        )
        .sheet
        .body
        .choke_out_s
    };
    assert_eq!(clock(0.0, 20.0, &[FightStatus::Fainted]), Some(0.0));
    assert_eq!(
        clock(0.0, 9.0, &[FightStatus::Fainted]),
        None,
        "12 s are too short"
    );
    // out from blood loss alone: there is no faint that a `woke` could end
    assert_eq!(clock(0.42, 20.0, &[]), None);
}

#[test]
fn a_cold_core_warms_from_where_it_is() {
    let k = KernelPorts::new();
    let mild = BodyEnv {
        air_c: Some(25.0),
        rh: Some(0.5),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    let mut s = sheet(p(1));
    let bsa = we_checks::body_ref::bsa_m2(&actor_of(&s).unwrap().body);
    assert!(
        heat_balance(3.0, 25.0, 0.5, 0.0, 0.0, LAND_CLO, bsa, 1.0)
            .unwrap()
            .storage
            > 0.0,
        "the heat branch runs"
    );
    s.body.core_c = Some(30.0);
    let pl = place(mild, &[], Posture::Stand, Airway::Open);
    let core = k
        .env_advance(&s, &pl, 3.0, rng(), 3.0)
        .value()
        .expect("a value")
        .sheet
        .body
        .core_c
        .expect("still cold");
    assert!(core > 30.0 && core < 30.01, "{core}");
}

#[test]
fn the_air_of_the_place_sets_the_heat_of_a_fight() {
    // a wind hotter than the skin: thin air carries less of its heat
    let hot = |p_rel: f64| heat_balance(8.0, 45.0, 0.6, 5.0, 0.0, LAND_CLO, 1.8, p_rel).unwrap();
    assert!(
        hot(0.4).dry > hot(1.0).dry && hot(0.4).storage < hot(1.0).storage,
        "{:?} {:?}",
        hot(0.4),
        hot(1.0)
    );
    assert!(heat_balance(8.0, 45.0, 0.6, 5.0, 0.0, LAND_CLO, 1.8, -1.0).is_none());
    // frost and wind: thin air cools a fighter less; an unknown pressure is the reference
    let k = KernelPorts::new();
    let mut s = sheet(p(1));
    s.body.core_c = Some(34.0);
    s.body.shiver_reserve = Some(0.0);
    let core = |hpa: Option<f64>| {
        let pl = place(
            BodyEnv {
                pressure_hpa: hpa,
                ..arctic()
            },
            &[],
            Posture::Stand,
            Airway::Open,
        );
        k.env_advance(&s, &pl, 60.0, rng(), 1.0)
            .value()
            .expect("a value")
            .sheet
            .body
            .core_c
            .expect("cold")
    };
    assert!(core(Some(300.0)) > core(Some(1013.25)));
    assert_eq!(core(None), core(Some(1013.25)));
}

/// Air that takes heat fast; no humidity, so only the cold branch runs.
fn arctic() -> BodyEnv {
    BodyEnv {
        air_c: Some(-40.0),
        wind_m_s: Some(10.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    }
}

#[test]
fn a_held_shock_save_does_not_wake_a_body_that_fainted_from_cold() {
    let k = KernelPorts::new();
    let mut st = state(&[(1, 1), (2, 2)]);
    st.env.body = arctic();
    let s = st.bodies.get_mut(&p(1)).unwrap();
    s.body.core_c = Some(FAINT_CORE_C + 0.001);
    // a trace of blood loss calls for a shock save every moment, which holds
    s.blood_lost_l = 0.01;
    let mut r = resolved(&st, None, &k);
    assert_eq!(
        cause(&r.events, Code::Fainted, p(1)),
        Some(serde_json::json!("hypothermia")),
        "{:?}",
        r.events
    );
    for _ in 0..3 {
        r = resolved(&r.state, None, &k);
        assert!(
            r.state.has_status(p(1), FightStatus::Fainted) && !has(&r.events, Code::Shock, p(1)),
            "{:?}",
            r.events
        );
    }
}

#[test]
fn an_overheated_core_stays_hot_in_a_mild_medium() {
    let k = KernelPorts::new();
    let bath = BodyEnv {
        water_c: Some(35.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    // no humidity: the heat branch does not run on land either
    let land = BodyEnv {
        air_c: Some(20.0),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    for env in [bath, land] {
        let mut s = sheet(p(1));
        s.body.core_c = Some(41.5);
        let out = advance(
            &k,
            &s,
            &place(env, &[FightStatus::Fainted], Posture::Stand, Airway::Open),
        )
        .sheet
        .body;
        assert!(
            out.core_c.is_some_and(|c| (c - 41.5).abs() < 0.01),
            "{out:?}"
        );
        assert!(
            out.shiver_reserve.is_none(),
            "a full reserve is the resting value: {out:?}"
        );
    }
}

#[test]
fn effort_that_shortens_the_hold_past_the_faint_line_faints_at_once() {
    let k = KernelPorts::new();
    let mut s = sheet(p(1));
    s.body.immersed_s = Some(75.0);
    s.body.breath_held_s = Some(75.0);
    let step = |s: &ActorSheet, statuses: &[FightStatus], met: f64| {
        k.env_advance(
            s,
            &place(water(2.5), statuses, Posture::Stand, Airway::Water),
            3.0,
            rng(),
            met,
        )
        .value()
        .expect("a value")
    };
    // at rest the hold is 60 s and the faint comes at 90 s; hard effort makes that 30 s and 60 s
    assert!(!saw(
        &step(&s, &[FightStatus::Under], 1.0),
        BodyEnvEventKind::Faint
    ));
    let r = step(&s, &[FightStatus::Under], 8.0);
    let e = r
        .events
        .iter()
        .find(|e| e.kind == BodyEnvEventKind::Faint)
        .expect("faints");
    assert_eq!(e.at_s, 0.0);
    assert!(
        !saw(
            &step(&r.sheet, &[FightStatus::Under, FightStatus::Fainted], 8.0),
            BodyEnvEventKind::Faint
        ),
        "already out"
    );
}

#[test]
fn a_released_choke_does_not_wake_a_body_whose_core_keeps_it_out() {
    let k = KernelPorts::new();
    for (core, wakes) in [(29.0, false), (41.5, false), (36.0, true)] {
        let mut st = state(&[(1, 1), (2, 2)]);
        st.env.body.air_c = Some(20.0);
        st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
        faint(&mut st, p(1));
        st.grabbed.insert(
            p(2),
            Grab {
                target: p(1),
                what: GrabWhat::Body,
                item: None,
            },
        );
        let b = &mut st.bodies.get_mut(&p(1)).unwrap().body;
        b.core_c = Some(core);
        b.breath_held_s = Some(12.0);
        let mut st = resolved(&st, Some((p(2), p(1))), &k).state;
        assert_eq!(
            st.bodies[&p(1)].body.choke_out_s,
            Some(0.0),
            "core {core}: choked for 15 s"
        );
        st.grabbed.clear();
        let mut woke = false;
        for _ in 0..8 {
            let r = resolved(&st, None, &k);
            woke |= has(&r.events, Code::Woke, p(1));
            st = r.state;
        }
        assert_eq!(
            (woke, st.has_status(p(1), FightStatus::Fainted)),
            (wakes, !wakes),
            "core {core}"
        );
        assert!(
            st.bodies[&p(1)].body.choke_out_s.is_none(),
            "core {core}: the wait is over"
        );
    }
}

#[test]
fn a_released_choke_does_not_wake_a_body_whose_blood_loss_keeps_it_out() {
    let k = KernelPorts::new();
    for (share, wakes) in [(0.42, false), (0.02, true)] {
        let mut st = state(&[(1, 1), (2, 2)]);
        st.env.body.air_c = Some(20.0);
        st.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
        faint(&mut st, p(1));
        st.grabbed.insert(
            p(2),
            Grab {
                target: p(1),
                what: GrabWhat::Body,
                item: None,
            },
        );
        let s = st.bodies.get_mut(&p(1)).unwrap();
        s.blood_lost_l = share * we_checks::body_ref::blood_volume_l(&actor_of(s).unwrap().body);
        s.body.breath_held_s = Some(12.0);
        let mut st = resolved(&st, Some((p(2), p(1))), &k).state;
        assert_eq!(
            st.bodies[&p(1)].body.choke_out_s,
            Some(0.0),
            "share {share}: choked for 15 s"
        );
        st.grabbed.clear();
        let mut woke = false;
        for _ in 0..8 {
            let r = resolved(&st, None, &k);
            woke |= has(&r.events, Code::Woke, p(1));
            st = r.state;
        }
        assert_eq!(
            (woke, st.has_status(p(1), FightStatus::Fainted)),
            (wakes, !wakes),
            "share {share}"
        );
        assert!(
            st.bodies[&p(1)].body.choke_out_s.is_none(),
            "share {share}: the wait is over"
        );
    }
}

#[test]
fn a_death_from_cold_tells_its_cause() {
    let mut st = state(&[(1, 1), (2, 2)]);
    st.env.body = arctic();
    faint(&mut st, p(1));
    st.bodies.get_mut(&p(1)).unwrap().body.core_c = Some(DEATH_CORE_C + 0.001);
    let r = resolved(&st, None, &KernelPorts::new());
    assert_eq!(
        cause(&r.events, Code::Died, p(1)),
        Some(serde_json::json!("hypothermia")),
        "{:?}",
        r.events
    );
    assert!(r.state.has_status(p(1), FightStatus::Dead));
}

#[test]
fn a_broken_body_state_is_a_gap() {
    let k = KernelPorts::new();
    let icy = BodyEnv {
        water_c: Some(2.0),
        depth_m: Some(1.0),
        ..BodyEnv::default()
    };
    let warm = BodyEnv {
        air_c: Some(45.0),
        rh: Some(0.6),
        depth_m: Some(0.0),
        ..BodyEnv::default()
    };
    for env in [icy, warm] {
        let step = |body: BodyState| {
            k.env_advance(
                &ActorSheet {
                    body,
                    ..sheet(p(1))
                },
                &place(env.clone(), &[], Posture::Stand, Airway::Open),
                3.0,
                rng(),
                1.0,
            )
        };
        assert!(step(BodyState::default()).is_known());
        for body in [
            BodyState {
                core_c: Some(f64::NAN),
                ..BodyState::default()
            },
            BodyState {
                shiver_reserve: Some(f64::NAN),
                ..BodyState::default()
            },
            BodyState {
                shiver_reserve: Some(2.0),
                ..BodyState::default()
            },
        ] {
            assert_eq!(
                step(body.clone()),
                Known::Gap(Gap::new("fight.body_state").about(p(1))),
                "{body:?}"
            );
        }
    }
}

#[test]
fn a_broken_body_environment_is_a_gap() {
    let k = KernelPorts::new();
    let good = BodyEnv {
        air_c: Some(35.0),
        rh: Some(0.4),
        depth_m: Some(0.0),
        flow_ms: Some(0.0),
        wind_m_s: Some(1.0),
        ..BodyEnv::default()
    };
    let step = |env: BodyEnv| {
        k.env_advance(
            &sheet(p(1)),
            &place(env, &[], Posture::Stand, Airway::Open),
            3.0,
            rng(),
            1.0,
        )
    };
    assert!(step(good.clone()).is_known());
    for env in [
        BodyEnv {
            rh: Some(40.0),
            ..good.clone()
        },
        BodyEnv {
            depth_m: Some(f64::NAN),
            ..good.clone()
        },
        BodyEnv {
            flow_ms: Some(-2.0),
            ..good.clone()
        },
        BodyEnv {
            wind_m_s: Some(-1.0),
            ..good.clone()
        },
    ] {
        assert_eq!(
            step(env.clone()),
            Known::Gap(Gap::new("fight.body_env").about(p(1))),
            "{env:?}"
        );
    }
}

#[test]
fn an_unknown_depth_is_not_dry_land() {
    let k = KernelPorts::new();
    let unknown = BodyEnv {
        air_c: Some(-20.0),
        water_c: Some(2.0),
        ..BodyEnv::default()
    };
    let mut s = sheet(p(1));
    s.body = BodyState {
        core_c: Some(36.0),
        immersed_s: Some(500.0),
        breath_held_s: Some(12.0),
        hands_numb_at_s: Some(420.0),
        sank_unconscious: true,
        ..BodyState::default()
    };
    // under, awake and fainted, and in the water with the head up: nothing is told and nothing is lost
    for statuses in [
        &[FightStatus::Under][..],
        &[FightStatus::Under, FightStatus::Fainted][..],
    ] {
        let r = advance(
            &k,
            &s,
            &place(unknown.clone(), statuses, Posture::LieDown, Airway::Water),
        );
        assert!(r.events.is_empty(), "{:?}", r.events);
        assert_eq!(r.sheet.body, s.body);
    }
    let r = advance(
        &k,
        &s,
        &place(unknown.clone(), &[], Posture::Stand, Airway::Open),
    );
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert_eq!(
        (r.sheet.body.immersed_s, r.sheet.body.hands_numb_at_s),
        (Some(500.0), Some(420.0))
    );
    assert!(
        r.sheet.body.breath_held_s.is_none(),
        "the head is up: it breathes"
    );
    // a depth of 0 is dry land
    let dry = BodyEnv {
        depth_m: Some(0.0),
        ..unknown
    };
    let r = advance(
        &k,
        &s,
        &place(dry, &[FightStatus::Under], Posture::LieDown, Airway::Open),
    );
    assert!(
        saw(&r, BodyEnvEventKind::OutOfWater) && saw(&r, BodyEnvEventKind::Surfaced),
        "{:?}",
        r.events
    );
    assert!(r.sheet.body.immersed_s.is_none() && r.sheet.body.breath_held_s.is_none());
}

#[test]
fn a_hold_that_shortens_below_the_breath_already_held_still_ends_in_water_breathed_in() {
    let k = KernelPorts::new();
    let step = |s: &ActorSheet, statuses: &[FightStatus], met: f64| {
        k.env_advance(
            s,
            &place(water(2.5), statuses, Posture::Stand, Airway::Water),
            3.0,
            rng(),
            met,
        )
        .value()
        .expect("a value")
    };
    let mut s = sheet(p(1));
    s.body.immersed_s = Some(40.0);
    s.body.breath_held_s = Some(40.0);
    let r = step(&s, &[FightStatus::Under], 1.0);
    assert!(
        !saw(&r, BodyEnvEventKind::Aspirate) && !r.sheet.body.aspirated,
        "43 s of 60 s"
    );
    // hard effort makes the hold 30 s, a faint makes it 0 s: both are behind already
    for (statuses, met) in [
        (&[FightStatus::Under][..], 8.0),
        (&[FightStatus::Under, FightStatus::Fainted][..], 1.0),
    ] {
        let r = step(&s, statuses, met);
        let e = r
            .events
            .iter()
            .find(|e| e.kind == BodyEnvEventKind::Aspirate)
            .expect("breathes water in");
        assert_eq!(e.at_s, 0.0);
        assert!(r.sheet.body.aspirated);
        let r = step(&r.sheet, statuses, met);
        assert!(
            !saw(&r, BodyEnvEventKind::Aspirate) && r.sheet.body.aspirated,
            "told once"
        );
        let up = advance(
            &k,
            &r.sheet,
            &place(water(2.5), &[], Posture::Stand, Airway::Open),
        );
        assert!(!up.sheet.body.aspirated, "the next time under starts anew");
    }
}

#[test]
fn a_broken_signal_is_a_gap() {
    let k = KernelPorts::new();
    let env = state(&[(1, 1)]).env;
    let look = |distance_m: f64, size_m: f64| {
        k.passive_attention(
            &sheet(p(1)),
            &FightSignal {
                distance_m,
                size_m,
                occluded: false,
                source_db: None,
                ambient_db: None,
            },
            &env,
        )
    };
    assert!(look(5.0, 1.7).value().expect("a value").possible);
    for (d, size) in [(5.0, f64::NAN), (f64::NAN, 1.7), (-1.0, 1.7), (5.0, -1.0)] {
        assert!(matches!(look(d, size), Known::Gap(_)), "{d} m, size {size}");
    }
}

#[test]
fn morale_reads_a_sheet_only_when_nothing_else_shows_the_body_down() {
    let k = KernelPorts::new();
    let ask = |st: &FightState, i: u64| k.morale(st, p(1), &[], Stream::root(WorldSeed(i)));
    let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
    let ally = st.bodies.get_mut(&p(2)).unwrap();
    ally.height_m = f64::NAN;
    ally.blood_lost_l = 0.5;
    assert!(
        matches!(ask(&st, 0), Known::Gap(_)),
        "whether he is down only his sheet can tell"
    );
    // known dead: he counts as down, and his sheet is not asked
    st.status.entry(p(2)).or_default().insert(FightStatus::Dead);
    assert!((0..200).any(|i| ask(&st, i).value().expect("a value").effect != FearState::Steady));
}

#[test]
fn a_choked_out_body_does_not_wake_under_water() {
    // breath owned by the fight, and by a world body
    for k in [
        KernelPorts::new(),
        KernelPorts::new().with_water_breath_elsewhere(p(1)),
    ] {
        let steps = |s: &mut ActorSheet, n: u32, pl: &PlaceEnv| -> Vec<BodyEnvEventKind> {
            let mut kinds = Vec::new();
            for _ in 0..n {
                let r = advance(&k, s, pl);
                kinds.extend(r.events.iter().map(|e| e.kind));
                *s = r.sheet;
            }
            kinds
        };
        let mut s = sheet(p(1));
        s.body.choke_out_s = Some(0.0);
        let land = place(
            BodyEnv {
                depth_m: Some(0.0),
                ..BodyEnv::default()
            },
            &[FightStatus::Fainted],
            Posture::LieDown,
            Airway::Open,
        );
        // part of the wait passes on land, then 30 s under water
        assert!(!steps(&mut s, 5, &land).contains(&BodyEnvEventKind::Woke));
        assert_eq!(s.body.choke_out_s, Some(15.0));
        let under = place(
            water(HALF_M),
            &[FightStatus::Fainted, FightStatus::Under],
            Posture::LieDown,
            Airway::Water,
        );
        let kinds = steps(&mut s, 10, &under);
        assert!(!kinds.contains(&BodyEnvEventKind::Woke), "{kinds:?}");
        assert_eq!(s.body.choke_out_s, Some(0.0));
        // out of the water it breathes again and comes to after the whole wait
        assert!(!steps(&mut s, 6, &land).contains(&BodyEnvEventKind::Woke));
        assert!(steps(&mut s, 1, &land).contains(&BodyEnvEventKind::Woke));
    }
}

#[test]
fn a_choked_out_body_that_sinks_drowns() {
    let k = KernelPorts::new().with_water(WaterZone {
        center: Xy::new(0.0, 0.0),
        r_m: 2.0,
        depth_m: HALF_M,
        flow_m_s: Xy::new(0.0, 0.0),
        undirected_ms: None,
    });
    let mut st = state(&[(1, 1), (2, 2)]);
    faint(&mut st, p(1));
    st.bodies.get_mut(&p(1)).unwrap().body.choke_out_s = Some(0.0);
    for i in 0..60 {
        st = moment(&st, &k);
        assert!(
            st.has_status(p(1), FightStatus::Fainted) && st.has_status(p(1), FightStatus::Under),
            "moment {i}"
        );
    }
    assert!(st.has_status(p(1), FightStatus::Drowned));
}

/// In how many of 200 draws fighter 1 is not steady.
fn afraid(k: &KernelPorts, st: &FightState, events: &[FightEvent]) -> usize {
    (0..200u64)
        .filter(|i| {
            k.morale(st, p(1), events, Stream::root(WorldSeed(*i)))
                .value()
                .unwrap()
                .effect
                != FearState::Steady
        })
        .count()
}

#[test]
fn morale_counts_a_body_with_only_the_unconscious_condition_as_down() {
    let k = KernelPorts::new();
    let knock_out = |st: &mut FightState, a: ActorId| {
        st.bodies.get_mut(&a).unwrap().conditions.insert(
            ck(cond::UNCONSCIOUS),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    };
    // an ally out from cold: he is feared for, not counted as a friend who stands
    let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
    assert_eq!(afraid(&k, &st, &[]), 0);
    knock_out(&mut st, p(2));
    assert!(afraid(&k, &st, &[]) > 0);
    // two senseless foes outnumber nobody
    let mut st = state(&[(1, 1), (2, 2), (3, 2)]);
    assert!(afraid(&k, &st, &[]) > 0);
    knock_out(&mut st, p(2));
    knock_out(&mut st, p(3));
    assert_eq!(afraid(&k, &st, &[]), 0);
}

#[test]
fn morale_fears_the_falls_the_events_tell() {
    let k = KernelPorts::new();
    let st = state(&[(1, 1), (2, 1), (3, 2)]);
    let row = |code: Code| crate::ops::Ev::new(code, 0).actor(p(2)).event;
    let (fell, woke) = (row(Code::Fell), row(Code::Woke));
    assert_eq!(
        fallen(&[woke.clone(), fell.clone()]),
        BTreeSet::from([p(2)])
    );
    assert!(fallen(std::slice::from_ref(&woke)).is_empty());
    assert!(afraid(&k, &st, &[fell]) > 0);
    assert_eq!(afraid(&k, &st, &[woke]), 0);
}

#[test]
fn morale_counts_the_bled_out_by_their_vital_status() {
    let k = KernelPorts::new();
    let bleed = |st: &mut FightState, a: ActorId| {
        st.bodies.get_mut(&a).unwrap().blood_lost_l = 3.0;
        assert_eq!(
            k.vital_status(&st.bodies[&a]).value(),
            Some(VitalStatus::Dead)
        );
    };
    // an ally bled out in an earlier moment: no event, status, condition or grave wound shows it
    let mut st = state(&[(1, 1), (2, 1), (3, 2)]);
    assert_eq!(afraid(&k, &st, &[]), 0);
    bleed(&mut st, p(2));
    assert!(afraid(&k, &st, &[]) > 0);
    // a foe bled out no longer outnumbers anyone
    let mut st = state(&[(1, 1), (2, 2), (3, 2)]);
    assert!(afraid(&k, &st, &[]) > 0);
    bleed(&mut st, p(2));
    assert_eq!(afraid(&k, &st, &[]), 0);
}

/// Person 'n' with an open artery of the leg, 600 ml/min.
fn cut_leg(n: u64) -> ActorSheet {
    let mut w = Wound::new(
        WoundId(5),
        Some(BodyPart::LeftLeg),
        WoundKind::Cut,
        5,
        Instant::at_minute(0),
    );
    w.bleed_ml_min = 600.0;
    ActorSheet {
        wounds: vec![w],
        ..sheet(p(n))
    }
}

#[test]
fn a_limb_under_a_tourniquet_does_not_bleed_in_the_fight() {
    let k = KernelPorts::new();
    let land = place(
        BodyEnv {
            depth_m: Some(0.0),
            ..BodyEnv::default()
        },
        &[],
        Posture::Stand,
        Airway::Open,
    );
    let lost = |s: &ActorSheet| advance(&k, s, &land).sheet.blood_lost_l;
    let mut s = cut_leg(1);
    assert!(
        (lost(&s) - 0.03).abs() < 1e-9,
        "600 ml/min over 3 s: {}",
        lost(&s)
    );
    s.wounds[0].tourniquet_s = Some(0.0);
    assert_eq!(lost(&s), 0.0);
}

#[test]
fn a_body_that_bleeds_elsewhere_is_not_bled_by_the_fight() {
    let k = KernelPorts::new().with_blood_elsewhere(p(1));
    let land = place(
        BodyEnv {
            depth_m: Some(0.0),
            ..BodyEnv::default()
        },
        &[],
        Posture::Stand,
        Airway::Open,
    );
    let step = |n: u64| advance(&k, &cut_leg(n), &land).sheet;
    assert_eq!(step(1).blood_lost_l, 0.0);
    assert!(step(2).blood_lost_l > 0.0);
    for n in [1, 2] {
        assert_eq!(
            step(n).wounds[0].age_s,
            3.0,
            "the wound ages whoever owns the blood"
        );
    }
}

#[test]
fn a_body_that_keeps_its_heat_elsewhere_is_not_cooled_by_the_fight() {
    let k = KernelPorts::new().with_heat_elsewhere(p(1));
    let kinds = |r: &EnvStepResult| r.events.iter().map(|e| e.kind).collect::<Vec<_>>();
    for (air_c, met, core) in [(-10.0, 1.0, 31.0), (50.0, 8.0, 39.9)] {
        let land = place(
            BodyEnv {
                air_c: Some(air_c),
                rh: Some(0.9),
                wind_m_s: Some(5.0),
                depth_m: Some(0.0),
                ..BodyEnv::default()
            },
            &[],
            Posture::Stand,
            Airway::Open,
        );
        let step = |n: u64| {
            let mut s = sheet(p(n));
            (s.body.core_c, s.body.shiver_reserve) = (Some(core), Some(0.4));
            k.env_advance(&s, &land, 600.0, rng(), met).value().unwrap()
        };
        let (own, beast) = (step(1), step(2));
        assert_eq!(
            (
                own.sheet.body.core_c,
                own.sheet.body.shiver_reserve,
                kinds(&own)
            ),
            (Some(core), Some(0.4), vec![])
        );
        assert_ne!(
            beast.sheet.body.core_c,
            Some(core),
            "without another body the kernel does it"
        );
    }
}

#[test]
fn the_state_of_the_body_is_in_the_capacities_of_the_sheet() {
    let ten = |c: &ca::Capacities| {
        [
            c.strength,
            c.speed,
            c.reaction,
            c.agility,
            c.fine,
            c.endurance,
            c.speech,
            c.cognition,
            c.vision,
            c.hearing,
        ]
    };
    let mut s = cut_leg(1);
    s.blood_lost_l = 1.0;
    s.conditions.insert(
        ck("exhausted"),
        SheetCondition {
            level: 2,
            until_s: None,
        },
    );
    let bare = ca::capacities(&actor_of(&s).unwrap());
    // a drunk: slower, clumsier, sees and hears less
    let caps = ca::Capacities {
        strength: 0.9 * bare.strength,
        speed: 0.8 * bare.speed,
        reaction: 0.7 * bare.reaction,
        agility: 0.5 * bare.agility,
        fine: 0.6 * bare.fine,
        endurance: 0.4 * bare.endurance,
        speech: 0.3 * bare.speech,
        cognition: 0.75 * bare.cognition,
        vision: 0.8 * bare.vision,
        hearing: 0.9 * bare.hearing,
    };
    s.state = Some(state_of(&s, &caps, 0.25).unwrap());
    let a = actor_of(&s).unwrap();
    for (i, (x, y)) in ten(&ca::capacities(&a))
        .into_iter()
        .zip(ten(&caps))
        .enumerate()
    {
        assert!((x - y).abs() < 1e-9, "capacity {i}: {x} vs {y}");
    }
    assert_eq!(a.fatigue, 0.25);
    // written again on a sheet that has a state already it is the same
    assert_eq!(state_of(&s, &caps, 0.25).unwrap(), s.state.unwrap());
    // a wound taken later lowers it further
    let mut hurt = s.clone();
    let mut w = Wound::new(
        WoundId(77),
        Some(BodyPart::RightArm),
        WoundKind::Cut,
        3,
        Instant::at_minute(0),
    );
    w.bleed_ml_min = 0.0;
    hurt.wounds.push(w);
    assert!(ca::capacities(&actor_of(&hurt).unwrap()).strength < caps.strength - 1e-6);
    // a mind and a body that are out react with nothing, and no number is lost
    let out = ca::Capacities {
        reaction: 0.0,
        hearing: 0.0,
        ..caps
    };
    s.state = Some(state_of(&s, &out, 1.0).unwrap());
    let c = ca::capacities(&actor_of(&s).unwrap());
    assert!(c.reaction < 1e-6 && c.hearing == 0.0 && ten(&c).iter().all(|x| x.is_finite()));
    // who is measured against himself in health: the state is taken off too
    assert_eq!(predicates::healthy_sheet(&s).state, None);
}

#[test]
fn a_drunk_acts_after_a_sober_man() {
    let k = KernelPorts::new();
    let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
    let cx = Cx {
        p: &k,
        ctx: &ctx,
        m: 0,
    };
    let mut st = state(&[(1, 1), (2, 2)]);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    let mut caps = ca::capacities(&actor_of(s).unwrap());
    caps.reaction /= 1.375;
    s.state = Some(state_of(s, &caps, 0.0).unwrap());
    let (drunk, sober) = (
        predicates::reaction_ms(&cx, &st, p(1)),
        predicates::reaction_ms(&cx, &st, p(2)),
    );
    assert!((drunk / sober - 1.375).abs() < 1e-9, "{drunk} {sober}");
    assert_eq!(predicates::order(&cx, &st, [p(1), p(2)], "t"), [p(2), p(1)]);
}

#[test]
fn a_fighter_sees_by_his_own_light() {
    let mut k = KernelPorts::new();
    let env = FightEnv {
        lux: 0.05,
        footing: Footing::Good,
        situation: None,
        body: BodyEnv::default(),
        blow_db: None,
        ambient_db: None,
        gravity: we_core::units::G0,
    };
    let target = |k: &KernelPorts, n: u64| {
        k.check(
            &sheet(p(n)),
            SkillId::MELEE,
            rng(),
            Difficulty::Average,
            &SimpleValue::NULL,
            &env,
            0,
            0,
            0,
        )
        .value()
        .unwrap()
        .target
    };
    let dark = target(&k, 1);
    assert_eq!(target(&k, 2), dark);
    k.own_lux.insert(p(1), 100.0);
    assert!(target(&k, 1) > dark);
    assert_eq!(target(&k, 2), dark, "only his own eyes");
}

#[test]
fn a_whetted_edge_strikes_as_another_weapon_of_the_same_name() {
    let strike = |sharp: bool, edge: f64, weapon: &str| {
        let k = KernelPorts::new();
        let spec = StrikeSpec {
            weapon: wkey(weapon),
            defense: None,
            anticipated: false,
            advantage: 0,
            disadvantage: 0,
            defense_disadvantage: 0,
            // A gambeson takes 60 J of the 144 J of the blow, so the depth of the cut decides; mail (250 J) stops
            // it whatever the edge, and on bare skin a sword cuts to the highest grade either way.
            armor: vec![wkey("gambeson")],
            distance_m: 1.0,
            sharp,
            edge,
        };
        let env = FightEnv {
            lux: 500.0,
            footing: Footing::Good,
            situation: None,
            body: BodyEnv::default(),
            blow_db: None,
            ambient_db: None,
            gravity: we_core::units::G0,
        };
        let sev: Vec<u32> = (0..200)
            .map(|n| {
                k.strike_wound(
                    &sheet(p(1)),
                    &sheet(p(2)),
                    &spec,
                    Stream::root(WorldSeed(n)),
                    &env,
                )
                .value()
                .expect("the ledger takes both")
                .wound
                .map_or(0, |w| u32::from(w.severity))
            })
            .collect();
        sev
    };
    let (blunt, sharp) = (strike(false, 1.0, "sword"), strike(true, 1.0, "sword"));
    assert!(
        blunt.iter().zip(&sharp).all(|(a, b)| b >= a)
            && sharp.iter().sum::<u32>() > blunt.iter().sum::<u32>()
    );
    assert_eq!(strike(false, 1.0, "club"), strike(true, 1.0, "club"));
    // A badly made blade of soft stuff cuts less than its row, a good one of hard stuff as a whetted one.
    let sum = |v: Vec<u32>| v.iter().sum::<u32>();
    assert!(sum(strike(false, 0.8, "sword")) < sum(blunt));
    assert_eq!(strike(false, SHARP_EDGE, "sword"), sharp);
}

#[test]
fn the_gap_of_a_refused_sheet_names_its_fighter() {
    let k = KernelPorts::new();
    let mut st = state(&[(1, 1), (2, 1)]);
    let s = st.bodies.get_mut(&p(1)).unwrap();
    s.height_m = f64::NAN;
    s.blood_lost_l = 0.5;
    let s = s.clone();
    let him = Some(p(1).to_string());
    let about = |g: Option<&Gap>| g.expect("a gap").subject.clone();
    assert_eq!(about(k.save_shock(&s, rng()).gap()), him);
    assert_eq!(
        about(
            k.env_advance(
                &s,
                &place(BodyEnv::default(), &[], Posture::Stand, Airway::Open),
                3.0,
                rng(),
                1.0
            )
            .gap()
        ),
        him
    );
    // his comrade needs to know whether he is down
    assert_eq!(about(k.morale(&st, p(2), &[], rng()).gap()), him);
    // his own save, for the comrade who died
    st.bodies.get_mut(&p(1)).unwrap().blood_lost_l = 0.0;
    st.status.entry(p(2)).or_default().insert(FightStatus::Dead);
    assert_eq!(about(k.morale(&st, p(1), &[], rng()).gap()), him);
}
