use super::*;
use crate::profile::{make_profile, Occupation, PopulationParams};
use crate::thermal::ThermalSignal;
use we_core::id::{ActorId, PersonId};
use we_core::scale::Degree;
use we_core::units::G0;

fn body(seed: u64, pid: u64) -> Body {
    let p = BodyParams::default();
    let prof = make_profile(
        WorldSeed(seed),
        PersonId(seed * 100 + pid),
        30.0,
        Some(Sex::Male),
        Some(Occupation::Peasant),
        true,
        &PopulationParams::default(),
        &[],
        &p,
    )
    .unwrap();
    Body::new(
        ActorId::Person(PersonId(seed * 100 + pid)),
        WorldSeed(seed),
        prof,
        Instant::at_minute(10_000),
        &StepCtx::default(),
        &p,
    )
    .unwrap()
}

fn land() -> we_contracts::body::BodyEnv {
    we_contracts::body::BodyEnv {
        air_c: Some(15.0),
        water_c: Some(5.0),
        rh: Some(0.5),
        wind_m_s: Some(1.0),
        depth_m: Some(0.0),
        gravity_ms2: Some(G0),
        pressure_hpa: Some(1013.25),
        heat_w_m2: Some(0.0),
        ..we_contracts::body::BodyEnv::default()
    }
}

fn cut(b: &mut Body, id: u64, part: BodyPart, sev: u8, bleed: f64) -> WoundId {
    let w = Wound::new(WoundId(id), part, WoundKind::Cut, sev, bleed, b.now());
    let wid = w.id;
    b.add_wound(w, &mut Vec::new());
    wid
}

#[test]
fn ankle_depth_is_land_with_wet_feet_and_posture_works() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(1, 1);
    b.clothing.worn = true;
    b.clothing.clo = 1.0;
    b.clothing.hold_kg = 1.0;
    let env = we_contracts::body::BodyEnv {
        depth_m: Some(0.1),
        ..land()
    };
    b.step(
        60.0,
        &env,
        &BodyAction {
            posture: Some(Posture::Sit),
            ..BodyAction::default()
        },
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(!b.water.in_water, "10 cm water is not full-body immersion");
    assert_eq!(b.posture, Posture::Sit, "posture changes in shallow water");
    assert!(
        b.clothing.water_kg > 0.0 && b.clothing.water_kg < b.clothing.hold_kg,
        "wet feet, not a full soak: {}",
        b.clothing.water_kg
    );

    // Thermal heat loss weights water and air by the immersed share: warmer air (15 C) than water (2 C),
    // so a larger immersed share gives a strictly colder core over the same step.
    let core_after = |ws: f64| {
        let mut st = thermal::ThermalState::default();
        let mut cl = Clothing::default();
        let phys = crate::profile::make_profile(
            WorldSeed(1),
            PersonId(1),
            30.0,
            Some(Sex::Male),
            Some(Occupation::Peasant),
            true,
            &PopulationParams::default(),
            &[],
            &p,
        )
        .unwrap()
        .phys()
        .unwrap();
        let inp = thermal::ThermalIn {
            in_water: ws >= 1.0,
            water_share: ws,
            air_c: Some(15.0),
            water_c: Some(2.0),
            wind: 0.0,
            rh: Some(0.5),
            heat_w_m2: 0.0,
            met: 1.0,
            own_w_m2: None,
            extra_heat_w: 0.0,
            t_set: 37.0,
            heat_loss: 1.0,
            endurance: 0.0,
            p_rel: 1.0,
            shift_c: 0.0,
            shell: we_checks::cold::Shell::default(),
        };
        step_thermal(&mut st, &mut cl, &phys, 600.0, &inp, &p);
        st.core_c
    };
    let dry = core_after(0.0);
    let half = core_after(0.5);
    let full = core_after(1.0);
    assert!(
        dry > half && half > full,
        "dry {dry} > half {half} > full {full}"
    );
}

#[test]
fn comes_to_carries_the_faint_cause_not_rested() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(3, 1);
    b.vit.loc_cause = Some(LocCause::Heatstroke);
    b.thermal.core_c = 39.5;
    b.vit.unconscious_s = 10.0;
    b.thermal.core_c = 38.5;
    let mut out = Vec::new();
    b.step(2.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
    let woke: Vec<_> = out
        .iter()
        .filter(|e| matches!(e.kind, BodyEventKind::Woke))
        .collect();
    assert_eq!(woke.len(), 1);
    assert_eq!(woke[0].cause, Some(Cause::Heatstroke));

    for (loc, want) in [
        (LocCause::Shock, Cause::Shock),
        (LocCause::Substance, Cause::Substance),
        (LocCause::Alcohol, Cause::Alcohol),
        (LocCause::Co, Cause::Asphyxia),
    ] {
        let mut b = body(4, 1);
        b.vit.loc_cause = Some(loc);
        if loc == LocCause::Shock {
            b.vit.unconscious_s = p.shock_wake_s + 1.0;
        }
        let mut out = Vec::new();
        b.step(2.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        let woke: Vec<_> = out
            .iter()
            .filter(|e| matches!(e.kind, BodyEventKind::Woke))
            .collect();
        assert_eq!(woke.len(), 1, "loc {loc:?}");
        assert_eq!(woke[0].cause, Some(want), "loc {loc:?}");
    }
}

#[test]
fn frostbite_fresh_episode_new_id_and_keeps_worse_open() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    // Wind chill cold enough to frost exposed head and hands; clothing uninsulated on hands.
    let cold = we_contracts::body::BodyEnv {
        air_c: Some(-30.0),
        water_c: Some(5.0),
        wind_m_s: Some(12.0),
        rh: Some(0.5),
        depth_m: Some(0.0),
        gravity_ms2: Some(G0),
        pressure_hpa: Some(1013.25),
        ..we_contracts::body::BodyEnv::default()
    };
    let mut b = body(5, 1);
    b.clothing.worn = true;
    b.clothing.clo = 2.0;
    b.clothing.hand_clo = 0.0;
    let lean0 = b.needs.reserves.lean0_kg;
    let mut out = Vec::new();
    b.step(1800.0, &cold, &BodyAction::default(), &ctx, &p, &mut out);
    let first: Vec<_> = out
        .iter()
        .filter(|e| matches!(e.kind, BodyEventKind::Frostbite { .. }))
        .cloned()
        .collect();
    assert!(!first.is_empty(), "frostbite in severe cold wind");
    // The bite of a part grew by grades: only the last one's flesh is dead.
    let dead: f64 = (b.wounds.iter())
        .map(|w| crate::book::FLESH[usize::from(w.severity)])
        .sum();
    let lost = 1.0 - b.needs.reserves.lean0_kg / lean0;
    assert!((lost - dead).abs() < 0.1 * dead, "{lost} of {dead}");
    let hand_wounds: Vec<_> = b
        .wounds
        .iter()
        .filter(|w| w.kind == WoundKind::Frost)
        .collect();
    let first_ids: Vec<WoundId> = hand_wounds.iter().map(|w| w.id).collect();

    // Two hours of warmth bring frost_min to 0 and reset frost_sev.
    let warm = land();
    b.step(
        7200.0,
        &warm,
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(
        b.thermal.frost_sev.iter().all(|s| *s == 0),
        "frost_sev reset after frost_min back to 0"
    );
    assert!(b.thermal.frost_min.iter().all(|m| *m <= 0.0));

    let mut out2 = Vec::new();
    b.step(1800.0, &cold, &BodyAction::default(), &ctx, &p, &mut out2);
    let again: usize = out2
        .iter()
        .filter(|e| matches!(e.kind, BodyEventKind::Frostbite { .. }))
        .count();
    assert!(again > 0, "second winter frostbites again");
    let new_ids: Vec<WoundId> = b
        .wounds
        .iter()
        .filter(|w| w.kind == WoundKind::Frost)
        .map(|w| w.id)
        .collect();
    assert!(new_ids.iter().any(|id| !first_ids.contains(id)), "new wound ids carry the new time: first {first_ids:?}, now {new_ids:?}, frost {:?}, wounds {:?}", b.thermal.frost_min, b.wounds.iter().map(|w| (w.part, w.kind, w.severity, w.since)).collect::<Vec<_>>());

    // A lighter new bite never erases a worse open frost wound; a worse one replaces a lighter one.
    let mut b2 = body(6, 1);
    let part = BodyPart::Head;
    let mut sink_out = Vec::new();
    b2.on_thermal(ThermalSignal::Frostbite(part, 3), 100.0, &p, &mut sink_out);
    b2.on_thermal(ThermalSignal::Frostbite(part, 1), 5000.0, &p, &mut sink_out);
    let frost: Vec<_> = b2
        .wounds
        .iter()
        .filter(|w| w.part == part && w.kind == WoundKind::Frost)
        .collect();
    assert_eq!(
        frost.len(),
        1,
        "lighter bite does not add a second wound or erase grade 3"
    );
    assert_eq!(frost[0].severity, 3);
    b2.on_thermal(ThermalSignal::Frostbite(part, 4), 9000.0, &p, &mut sink_out);
    let frost: Vec<_> = b2
        .wounds
        .iter()
        .filter(|w| w.part == part && w.kind == WoundKind::Frost)
        .collect();
    assert_eq!(frost.len(), 1);
    assert_eq!(
        frost[0].severity, 4,
        "worse grade replaces lighter open one"
    );
}

#[test]
fn healed_severe_wound_leaves_old_wound_residual() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(7, 1);
    // Naked at rest in the wind of 15 C he would be dead of the cold before any wound healed. A warm body heals on the
    // food of a warm body.
    b.clothing.clo = 1.0;
    b.clothing.worn = true;
    let wid = cut(&mut b, 71, BodyPart::LeftArm, 5, 0.0);
    b.surgery(wid);
    let minor = cut(&mut b, 72, BodyPart::LeftLeg, 1, 0.0);
    b.surgery(minor);
    let mut out = Vec::new();
    for _ in 0..250 {
        b.eat(3000.0, 3000.0);
        b.drink(2000.0, false, false, &p);
        b.step(
            24.0 * 3600.0,
            &land(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut out,
        );
        if b.wounds.is_empty() {
            break;
        }
    }
    assert!(
        b.wounds.iter().all(|w| w.id != wid && w.id != minor),
        "wounds healed: {:?}",
        b.wounds.len()
    );
    assert!(
        b.profile
            .old_wounds
            .iter()
            .any(|o| o.part == BodyPart::LeftArm && o.severity == 2),
        "severe arm wound leaves residual 2 scar: {:?}",
        b.profile.old_wounds
    );
    assert!(
        !b.profile
            .old_wounds
            .iter()
            .any(|o| o.part == BodyPart::LeftLeg),
        "severity 1 leaves no scar"
    );
}

#[test]
fn cleaned_flag_only_for_successful_care_of_infection() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(8, 1);
    let wid = cut(&mut b, 81, BodyPart::LeftLeg, 3, 0.0);
    assert!(b.aid(
        we_contracts::scales::AidKind::Bandage,
        Some(wid),
        Degree::Success
    ));
    assert!(
        !b.wounds[0].cleaned,
        "bandage before infection does not set cleaned"
    );

    b.wounds[0].infected = true;
    b.wounds[0].infected_day = Some(0);
    assert!(b.aid(
        we_contracts::scales::AidKind::Bandage,
        Some(wid),
        Degree::Failure
    ));
    assert!(
        !b.wounds[0].cleaned,
        "failed bandage on infected wound does not clean"
    );
    assert!(b.aid(
        we_contracts::scales::AidKind::Bandage,
        Some(wid),
        Degree::Success
    ));
    assert!(
        b.wounds[0].cleaned,
        "successful bandage on infected wound cleans"
    );

    // A fresh infection clears a flag left from earlier: roll 40 dirty wounds across many days and
    // check every Infected event leaves cleaned == false on that wound.
    let mut b = body(9, 1);
    for i in 0..40u64 {
        let w = Wound::new(
            WoundId(900 + i),
            BodyPart::LeftLeg,
            WoundKind::Cut,
            3,
            0.0,
            b.now(),
        );
        b.add_wound(w, &mut Vec::new());
    }
    for w in &mut b.wounds {
        w.dirty_water = true;
        w.cleaned = true;
    }
    let mut infected_ids = Vec::new();
    for _ in 0..6 {
        let mut out = Vec::new();
        b.step(
            24.0 * 3600.0,
            &land(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut out,
        );
        for e in &out {
            if let BodyEventKind::Infected { id } = e.kind {
                infected_ids.push(id);
            }
        }
        for w in &b.wounds {
            if infected_ids.contains(&w.id) {
                assert!(!w.cleaned, "newly infected wound never inherits cleaned");
            }
        }
    }
    assert!(!infected_ids.is_empty(), "some dirty wounds got infected");
}

#[test]
fn speech_eases_with_healing_and_worst_blended_factor_wins() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(10, 1);
    b.intox.bac_g_l = 0.0;
    let wid = cut(&mut b, 101, BodyPart::Neck, 3, 0.0);
    let full = b.speech_budget(10.0, we_contracts::scales::Volume::Shout, &ctx, &p);
    assert_eq!(full.max_volume, Some(we_contracts::scales::Volume::Whisper));
    b.wounds.iter_mut().find(|w| w.id == wid).unwrap().healed = 0.95;
    let nearly = b.speech_budget(10.0, we_contracts::scales::Volume::Shout, &ctx, &p);
    assert_ne!(
        nearly.max_volume,
        Some(we_contracts::scales::Volume::Whisper),
        "95 % healed neck wound is no whisper cap"
    );
    assert!(
        nearly.syllables > full.syllables,
        "voice eases with healing: {} -> {}",
        full.syllables,
        nearly.syllables
    );

    // A fresh lighter wound on the same part is not hidden by the nearly healed severe one.
    let only_nearly = nearly.syllables;
    cut(&mut b, 102, BodyPart::Neck, 2, 0.0);
    let both = b.speech_budget(10.0, we_contracts::scales::Volume::Shout, &ctx, &p);
    assert!(
        both.syllables < only_nearly,
        "fresh lighter wound counts: {} < {only_nearly}",
        both.syllables
    );
}

#[test]
fn a_press_lasts_the_step_given_and_raised_legs_their_time() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(11, 1);
    let wid = cut(&mut b, 111, BodyPart::RightLeg, 4, 300.0);
    b.hands_at_work(b.t_s + 3600.0);
    b.blood.lost_l = 0.0;
    assert!(b.aid(
        we_contracts::scales::AidKind::Press,
        Some(wid),
        Degree::Success
    ));
    assert!(b.aid(we_contracts::scales::AidKind::LegsUp, None, Degree::Success));
    let l0 = b.blood.lost_l;
    b.step(
        10.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    let pressed_loss = b.blood.lost_l - l0;
    assert!(b.press.is_empty(), "press cleared at end of its body step");
    assert!(b.blood.legs_up, "the legs stay up while he lies");

    let l1 = b.blood.lost_l;
    b.step(
        10.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    let second_loss = b.blood.lost_l - l1;

    let mut ctrl = body(11, 1);
    let cwid = cut(&mut ctrl, 111, BodyPart::RightLeg, 4, 300.0);
    ctrl.hands_at_work(ctrl.t_s + 3600.0);
    ctrl.blood.lost_l = 0.0;
    let _ = cwid;
    let c0 = ctrl.blood.lost_l;
    ctrl.step(
        10.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    let c1 = ctrl.blood.lost_l;
    ctrl.step(
        10.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    let c2 = ctrl.blood.lost_l;
    assert!(
        (second_loss - (c2 - c1)).abs() < 1e-9,
        "step after release bleeds like unpressed body: {second_loss} vs {}",
        c2 - c1
    );
    assert!(
        pressed_loss < (c1 - c0),
        "press slowed bleeding during its own step: {pressed_loss} vs {}",
        c1 - c0
    );
}

#[test]
fn co_dose_faints_while_fed_high_and_kills_at_lethal() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut b = body(12, 1);
    let smoke = BodyAction {
        co_fed: 1.4,
        ..BodyAction::default()
    };
    b.step(30.0, &land(), &smoke, &ctx, &p, &mut Vec::new());
    assert_eq!(b.vit.loc_cause, Some(LocCause::Co));
    b.step(30.0, &land(), &smoke, &ctx, &p, &mut Vec::new());
    assert_eq!(
        b.vit.loc_cause,
        Some(LocCause::Co),
        "CO faint held while FED >= 1"
    );

    let mut out = Vec::new();
    let clean = BodyAction {
        co_fed: 0.3,
        ..BodyAction::default()
    };
    b.step(10.0, &land(), &clean, &ctx, &p, &mut out);
    assert!(b.vit.conscious(), "comes to once FED < 1");
    assert!(out
        .iter()
        .any(|e| e.kind == BodyEventKind::Woke && e.cause == Some(Cause::Asphyxia)));

    let mut dead = body(13, 1);
    let mut dout = Vec::new();
    dead.step(
        5.0,
        &land(),
        &BodyAction {
            co_fed: crate::body::CO_FED_LETHAL + 0.1,
            ..BodyAction::default()
        },
        &ctx,
        &p,
        &mut dout,
    );
    assert!(!dead.vit.alive);
    assert_eq!(dead.vit.death_cause, Some(DeathCause::Asphyxia));
}

#[test]
fn scene_fire_heat_pain_adds_no_watts_and_raises_pain() {
    let p = BodyParams::default();
    let ctx = StepCtx::default();
    let mut plain = body(14, 1);
    let mut hot = body(14, 1);
    plain.step(
        10.0,
        &land(),
        &BodyAction::default(),
        &ctx,
        &p,
        &mut Vec::new(),
    );
    hot.step(
        10.0,
        &land(),
        &BodyAction {
            fire_heat_pain: 1.0,
            ..BodyAction::default()
        },
        &ctx,
        &p,
        &mut Vec::new(),
    );
    assert!(
        hot.pain > plain.pain,
        "fire heat pain reaches body pain: {} vs {}",
        hot.pain,
        plain.pain
    );
    assert!(
        (hot.thermal.core_c - plain.thermal.core_c).abs() < 1e-9,
        "heat pain input adds no watts to core"
    );
}
