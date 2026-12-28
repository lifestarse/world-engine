//! Senses tests (s08 6, items 24-37).

use super::attention::{select_attention, Focus};
use super::core::{heard_ids, perceive_all, perceive_one, who_hears, NoWake, SenseCtx, WakeOracle};
use super::light::*;
use super::observer::*;
use super::recognize::{chance, recognize, Acquaintance, Familiarity};
use super::sound::hear_level;
use super::sound::*;
use crate::config::PerceptionConfig;
use crate::error::PerceptionError;
use std::collections::{BTreeMap, BTreeSet};
use we_checks::dice::{DiceScope, DiceSource};
use we_contracts::keys::{PropKey, SpeciesId};
use we_contracts::perception::*;
use we_contracts::scales::*;
use we_contracts::world::SpeciesProfile;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::time::Instant;
use we_core::units::Compass;

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}
fn obs(n: u64, x: f64, y: f64, facing: f64) -> Observer {
    Observer {
        id: a(n),
        pos: Pos3::new(x, y, 0.0),
        facing: Compass::new(facing),
        senses: Senses::default(),
        medium: Medium::Air,
    }
}
fn speaker(n: u64, x: f64, y: f64, db: f64) -> Source {
    let mut s = Source::person(a(n), Pos3::new(x, y, 0.0));
    s.sound = Some(SoundEmission {
        kind: SoundKind::Other,
        db_1m: db,
        speech: true,
    });
    s
}
fn env(lux: f64) -> PerceptionEnv {
    PerceptionEnv {
        lux,
        ..Default::default()
    }
}
fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}
fn level_on(ps: &[Percept], src: ActorId, ch: Channel) -> Option<PerceptLevel> {
    ps.iter()
        .find(|p| p.src == PerceptSource::Actor(src) && p.channel() == ch)
        .map(|p| p.level)
}

struct Wall;
impl Geometry for Wall {
    fn barrier(&self, _: Pos3, _: Pos3) -> Option<Barrier> {
        Some(Barrier {
            sight_blocked: true,
            sound_loss_db: 30.0,
            smell_blocked: true,
            through: Some(BarrierWhere::BehindWall),
        })
    }
}

#[test]
fn facing_away_hears_but_does_not_see() {
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let src = speaker(9, 0.0, 10.0, 60.0);
    let toward = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        std::slice::from_ref(&src),
        &ctx,
        None,
        None,
    )
    .unwrap();
    let away = perceive_one(
        &obs(2, 0.0, 0.0, 180.0),
        std::slice::from_ref(&src),
        &ctx,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        level_on(&toward, a(9), Channel::Sight),
        Some(PerceptLevel::Sight(SightLevel::Face))
    );
    assert_eq!(level_on(&away, a(9), Channel::Sight), None);
    for ps in [&toward, &away] {
        assert_eq!(
            level_on(ps, a(9), Channel::Hearing),
            Some(PerceptLevel::Hearing(HearLevel::Words))
        );
    }
    assert_eq!(toward[0].channel(), Channel::Sight, "channel order (C7)");
}

/// REQ-SPACE-4: who is seen or touched is at a known distance (to the millimetre, like the sight
/// strength); a sound, a smell or a shaking ground alone gives none.
#[test]
fn only_sight_and_touch_know_the_distance() {
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let dists = |facing: f64, x: f64, y: f64| -> BTreeMap<Channel, Option<f64>> {
        let mut s = speaker(9, x, y, 60.0);
        s.smell = Some(SmellEmission::MixedIndoor {
            kind: FeltKind::Food,
            range_m: 20.0,
        });
        s.vibration_m = 50.0;
        let ps = perceive_one(&obs(1, 0.0, 0.0, facing), &[s], &ctx, None, None).unwrap();
        assert!(
            ps.iter().all(|p| p.place.is_none()),
            "a source has no place: {ps:?}"
        );
        ps.iter().map(|p| (p.channel(), p.dist_m)).collect()
    };
    // behind the observer: heard, smelled and felt, but not seen
    let mut want: BTreeMap<Channel, Option<f64>> = [
        (Channel::Hearing, None),
        (Channel::Smell, None),
        (Channel::Vibration, None),
    ]
    .into_iter()
    .collect();
    assert_eq!(dists(180.0, 1.0, 10.0), want);
    // sqrt(101) = 10.04988 m
    want.insert(Channel::Sight, Some(10.05));
    assert_eq!(dists(0.0, 1.0, 10.0), want);
    // sqrt(0.34) = 0.58310 m, in arm's reach
    want.insert(Channel::Sight, Some(0.583));
    want.insert(Channel::Touch, Some(0.583));
    assert_eq!(dists(0.0, 0.3, 0.5), want);
}

/// REQ-SPACE-4: a gesture is seen, so its percept carries the distance too.
#[test]
fn a_seen_gesture_carries_its_distance() {
    use crate::glue::{GestureBoard, GestureMade};
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let mut b = GestureBoard::default();
    b.make(GestureMade {
        by: a(9),
        pos: Pos3::new(1.0, 10.0, 0.0),
        moment: 4,
        size: GestureSize::Big,
        gesture: WhatKey::new("gesture.wave").unwrap(),
        meaning: None,
    });
    let got = b.deliver(5, &[obs(1, 0.0, 0.0, 0.0)], &[], &ctx).unwrap();
    assert_eq!(
        got[&a(1)]
            .iter()
            .map(|p| (p.dist_m, p.place))
            .collect::<Vec<_>>(),
        vec![(Some(10.05), None)]
    );
}

#[test]
fn self_and_sleepers() {
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let me = obs(1, 0.0, 0.0, 0.0);
    assert!(
        perceive_one(&me, &[speaker(1, 0.0, 0.0, 60.0)], &ctx, None, None)
            .unwrap()
            .is_empty()
    );
    let body = SensesBodyView {
        asleep: Some(true),
        ..Default::default()
    };
    let sleeper = Observer {
        senses: senses_of(&body, &SenseTraits::default(), None).unwrap(),
        ..me.clone()
    };
    let rule = DepthWake { depth: 0.5 };
    assert!(perceive_one(
        &sleeper,
        &[speaker(9, 0.0, 10.0, 60.0)],
        &ctx,
        None,
        Some(&rule)
    )
    .unwrap()
    .is_empty());
    let mut horn = Source::person(a(9), Pos3::new(0.0, 10.0, 0.0));
    horn.kind = SourceKind::Object;
    horn.sound = Some(SoundEmission {
        kind: SoundKind::Bell,
        db_1m: SoundEvent::Horn.db_1m(),
        speech: false,
    });
    let ps = perceive_one(&sleeper, &[horn.clone()], &ctx, None, Some(&rule)).unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].level, PerceptLevel::Hearing(HearLevel::Noise));
    assert!(ps[0].flags.contains(&PerceptFlag::Woke));
    assert_eq!(
        perceive_one(&sleeper, &[horn], &ctx, None, None),
        Err(PerceptionError::MissingWake)
    );
}

#[test]
fn wall_blocks_sight_and_dampens_speech() {
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &Wall, &OpenField, &cfg);
    let ps = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        &[speaker(9, 0.0, 10.0, 76.0)],
        &ctx,
        None,
        None,
    )
    .unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].level, PerceptLevel::Hearing(HearLevel::Voice));
    assert_eq!(ps[0].bearing, BearingKey::Barrier(BarrierWhere::BehindWall));
    // B10: no touch through the wall
    let near = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        &[Source::person(a(9), Pos3::new(0.0, 0.5, 0.0))],
        &ctx,
        None,
        None,
    )
    .unwrap();
    assert!(near.is_empty());
}

#[test]
fn touch_by_day_and_in_the_dark() {
    let cfg = PerceptionConfig::default();
    let day = env(10_000.0);
    let s = Source::person(a(9), Pos3::new(0.0, 0.5, 0.0));
    let ctx = SenseCtx::new(&day, &OpenField, &OpenField, &cfg);
    let ps = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        std::slice::from_ref(&s),
        &ctx,
        None,
        None,
    )
    .unwrap();
    let t = ps.iter().find(|p| p.channel() == Channel::Touch).unwrap();
    assert_eq!(t.what[0].as_str(), "touch");
    let dark = env(0.0);
    let ctx = SenseCtx::new(&dark, &OpenField, &OpenField, &cfg);
    let ps = perceive_one(&obs(1, 0.0, 0.0, 0.0), &[s], &ctx, None, None).unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].what[0].as_str(), "touch.unseen");
}

fn utt(who: u64, x: f64, db: f64, t0: f64, t1: f64) -> Utterance {
    Utterance {
        speaker: a(who),
        pos: Pos3::new(x, 0.0, 0.0),
        db_1m: db,
        t0,
        t1,
        text: None,
        act: None,
        lang: None,
        to: vec![],
        medium: Medium::Air,
        volume: Volume::Normal,
    }
}

#[test]
fn who_hears_masking() {
    let e = PerceptionEnv::default();
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let listeners = [obs(1, 0.0, 0.0, 0.0)];
    let u = utt(9, 5.0, 60.0, 0.0, 1.0);
    let alone = who_hears(&u, &listeners, &ctx, &[], &NoWake).unwrap();
    assert_eq!(alone[&a(1)], HearLevel::Words);
    let rival = utt(8, 5.5, 78.0, 0.5, 1.5);
    assert_eq!(
        who_hears(&u, &listeners, &ctx, std::slice::from_ref(&rival), &NoWake).unwrap()[&a(1)],
        HearLevel::None
    );
    let later = utt(8, 5.5, 78.0, 1.0, 2.0);
    assert_eq!(
        who_hears(&u, &listeners, &ctx, &[later], &NoWake).unwrap()[&a(1)],
        HearLevel::Words
    );
    // the listener's own rival speech does not mask
    let own = utt(1, 0.0, 78.0, 0.5, 1.5);
    assert_eq!(
        who_hears(&u, &listeners, &ctx, &[own], &NoWake).unwrap()[&a(1)],
        HearLevel::Words
    );
    assert_eq!(heard_ids(&alone, HearLevel::Words), vec![a(1)]);
}

#[test]
fn water_edges() {
    let e = env(10_000.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    for (om, sm) in [
        (Medium::Water, Medium::Water),
        (Medium::Air, Medium::Water),
        (Medium::Water, Medium::Air),
    ] {
        let o = Observer {
            medium: om,
            ..obs(1, 0.0, 0.0, 0.0)
        };
        let mut s_in = Source::person(a(9), Pos3::new(0.0, 9.99, 0.0));
        s_in.medium = sm;
        let s_out = Source {
            pos: Pos3::new(0.0, 10.01, 0.0),
            ..s_in.clone()
        };
        assert!(
            level_on(
                &perceive_one(&o, &[s_in], &ctx, None, None).unwrap(),
                a(9),
                Channel::Sight
            )
            .is_some(),
            "{om:?} {sm:?}"
        );
        assert!(
            level_on(
                &perceive_one(&o, &[s_out], &ctx, None, None).unwrap(),
                a(9),
                Channel::Sight
            )
            .is_none(),
            "{om:?} {sm:?}"
        );
    }
    let far = Source::person(a(9), Pos3::new(0.0, 10.01, 0.0));
    assert!(level_on(
        &perceive_one(&obs(1, 0.0, 0.0, 0.0), &[far], &ctx, None, None).unwrap(),
        a(9),
        Channel::Sight
    )
    .is_some());
    // one 30 dB loss air <-> water, none water <-> water
    assert_eq!(medium_loss(Medium::Air, Medium::Water), 30.0);
    assert_eq!(medium_loss(Medium::Water, Medium::Water), 0.0);
    let mut u = utt(9, 3.0, 60.0, 0.0, 1.0);
    u.medium = Medium::Water;
    let air = who_hears(&u, &[obs(1, 0.0, 0.0, 0.0)], &ctx, &[], &NoWake).unwrap()[&a(1)];
    let wet = who_hears(
        &u,
        &[Observer {
            medium: Medium::Water,
            ..obs(1, 0.0, 0.0, 0.0)
        }],
        &ctx,
        &[],
        &NoWake,
    )
    .unwrap()[&a(1)];
    assert!(air < wet, "{air:?} vs {wet:?}");
}

#[test]
fn forest_occlusion() {
    let l = Some(10.0);
    let lvl = |d: f64, moving: bool| {
        forest_level(
            sight_level(d, 1.7, 10_000.0, 1.0, 1.0, moving, true),
            d,
            l,
            moving,
        )
    };
    assert_eq!(lvl(50.0, true), SightLevel::None);
    assert!(lvl(1.0, false) > SightLevel::Figure);
    assert_eq!(lvl(11.0, true), SightLevel::Motion);
    assert_eq!(lvl(11.0, false), SightLevel::None);
    assert_eq!(lvl(25.0, true), SightLevel::None);
    assert_eq!(
        lvl(5.0, false),
        sight_level(5.0, 1.7, 10_000.0, 1.0, 1.0, false, true)
    );
    // dark and nearer than L: identical to the field
    assert_eq!(
        forest_level(
            sight_level(5.0, 1.7, 0.001, 1.0, 1.0, false, true),
            5.0,
            l,
            false
        ),
        sight_level(5.0, 1.7, 0.001, 1.0, 1.0, false, true)
    );
    let r = detect_range_m(
        10_000.0,
        SightLevel::Figure,
        1.0,
        &DetectTarget {
            path_m: l,
            ..Default::default()
        },
    );
    assert!(close(r, 10.0, 1e-6), "{r}");
    let dark = detect_range_m(
        0.001,
        SightLevel::Figure,
        1.0,
        &DetectTarget {
            path_m: Some(100.0),
            ..Default::default()
        },
    );
    assert!(close(dark, ranges(0.001, 1.0, 1.7).figure, 1e-6), "{dark}");
}

struct Plume(Option<f64>);
impl PerceptionField for Plume {
    fn smell(&self, _: we_core::geo::Xy, _: we_core::geo::Xy) -> Option<f64> {
        self.0
    }
}

#[test]
fn smell_forms() {
    use super::channels::smell_level;
    let s = Senses::default();
    let field = SmellEmission::Field {
        kind: FeltKind::Smoke,
    };
    assert_eq!(
        smell_level(&field, &s, None, 5.0, Some(0.9), None),
        SmellLevel::None
    );
    assert_eq!(
        smell_level(&field, &s, None, 5.0, Some(1.0), None),
        SmellLevel::Faint
    );
    assert_eq!(
        smell_level(&field, &s, None, 5.0, Some(50.0), None),
        SmellLevel::Faint,
        "Python: never clear"
    );
    assert_eq!(
        smell_level(&field, &s, None, 5.0, Some(50.0), Some(10.0)),
        SmellLevel::Clear,
        "8.7 improvement"
    );
    assert_eq!(
        smell_level(&field, &s, None, 5.0, None, None),
        SmellLevel::None
    );
    let nose2 = Senses {
        smell: 2.0,
        ..Senses::default()
    };
    assert_eq!(
        smell_level(&field, &nose2, None, 5.0, Some(0.6), None),
        SmellLevel::Faint
    );
    assert_eq!(
        smell_level(&field, &nose2, None, 5.0, Some(0.4), None),
        SmellLevel::None
    );
    let none = Senses {
        smell: 0.0,
        ..Senses::default()
    };
    assert_eq!(
        smell_level(&field, &none, None, 5.0, Some(5.0), None),
        SmellLevel::None
    );
    let wall = Barrier {
        sight_blocked: true,
        sound_loss_db: 30.0,
        smell_blocked: true,
        through: None,
    };
    assert_eq!(
        smell_level(&field, &s, Some(&wall), 5.0, Some(5.0), None),
        SmellLevel::None
    );
    let room = SmellEmission::MixedIndoor {
        kind: FeltKind::Food,
        range_m: 10.0,
    };
    assert_eq!(
        smell_level(&room, &s, None, 3.0, None, None),
        SmellLevel::Clear
    );
    assert_eq!(
        smell_level(&room, &s, None, 5.0, None, None),
        SmellLevel::Faint
    );
    assert_eq!(
        smell_level(&room, &s, None, 10.0, None, None),
        SmellLevel::Faint
    );
    assert_eq!(
        smell_level(&room, &s, None, 10.1, None, None),
        SmellLevel::None
    );
    assert_eq!(
        smell_level(&room, &nose2, None, 15.0, None, None),
        SmellLevel::Faint
    );
    // through a pass: the plume value comes from the field, wind is not read
    let e = PerceptionEnv {
        wind_ms: Some(10.0),
        ..env(10_000.0)
    };
    let cfg = PerceptionConfig {
        weather: false,
        ..Default::default()
    };
    let plume = Plume(Some(2.0));
    let ctx = SenseCtx::new(&e, &OpenField, &plume, &cfg);
    let mut src = Source::person(a(9), Pos3::new(0.0, -30.0, 0.0));
    src.kind = SourceKind::Event;
    src.smell = Some(field);
    let ps = perceive_one(&obs(1, 0.0, 0.0, 0.0), &[src], &ctx, None, None).unwrap();
    assert_eq!(ps[0].level, PerceptLevel::Smell(SmellLevel::Faint));
}

/// A people of the human reaches.
fn people() -> SpeciesProfile {
    SpeciesProfile {
        species_id: SpeciesId(1),
        is_human: false,
        solo_mind: true,
        name: "people".into(),
        habitat: Habitat::Land,
        diet: PropKey::new("omnivore").unwrap(),
        fire: true,
        density: 1.0,
        communication: Communication::Speech,
        lifespan_y: 72.0,
        maturity_y: 16.0,
        o2_min_bar: 0.12,
        t_min_c: -40.0,
        t_max_c: 45.0,
        p_min_bar: 0.5,
        p_max_bar: 3.0,
        mass_kg: 65.0,
        sex_system: SexSystem::Two,
        manipulator: 0.9,
        tech_cap: 16,
        signals: HUMAN_SIGNALS.to_vec(),
        senses: [Sense::Sight, Sense::Hearing, Sense::Smell]
            .into_iter()
            .map(|s| (s, s.human_reach_m()))
            .collect(),
        night_eyes: false,
        pace: 1.0,
        run: true,
        swim: true,
        dig: true,
    }
}

#[test]
fn the_senses_of_a_species() {
    let sense = |p: &SpeciesProfile| {
        senses_of(
            &SensesBodyView::default(),
            &SenseTraits::of_species(p),
            None,
        )
        .unwrap()
    };
    assert_eq!(SenseTraits::of_species(&people()), SenseTraits::default());
    let blind = SpeciesProfile {
        senses: [
            (Sense::Hearing, 7.0),
            (Sense::Smell, 9.0),
            (Sense::Vibration, 10.0),
        ]
        .into(),
        signals: vec![Signal::Speech],
        ..people()
    };
    let s = sense(&blind);
    assert_eq!((s.sight, s.smell), (0.0, 4.5));
    assert!(
        close(s.hearing_loss_db.unwrap(), 1.1599, 1e-3),
        "{:?}",
        s.hearing_loss_db
    );
    let night = SpeciesProfile {
        night_eyes: true,
        ..people()
    };
    assert_eq!(sense(&night).lux_factor, NIGHT_EYES_LUX);
    // sharper eyes and keener ears than a human's: the stored loss ends at 0
    let hawk = SpeciesProfile {
        senses: [(Sense::Sight, 24.0), (Sense::Hearing, 16.0)].into(),
        ..people()
    };
    let s = sense(&hawk);
    assert_eq!(
        (s.sight, s.hearing, s.hearing_loss_db, s.smell),
        (2.0, 1.0, Some(0.0), 0.0)
    );
    // hand work by the eyes it has
    assert_eq!(
        [&people(), &night, &blind].map(|p| work_lux(p, 1.0)),
        [1.0, NIGHT_EYES_LUX, FULL_WORK_LUX]
    );
    assert_eq!(work_lux(&blind, 5000.0), 5000.0);
}

#[test]
fn the_acuity_of_the_person_counts() {
    let of = |acuity: f64| {
        senses_of(
            &SensesBodyView {
                age_years: Some(30.0),
                ..Default::default()
            },
            &SenseTraits {
                acuity,
                ..Default::default()
            },
            None,
        )
    };
    assert!(close(
        of(0.84).unwrap().sight / of(1.0).unwrap().sight,
        0.84,
        1e-12
    ));
    assert_eq!(of(-1.0).unwrap().sight, 0.0);
    assert_eq!(of(f64::NAN), Err(PerceptionError::Invalid("acuity")));
}

#[test]
fn senses_cases() {
    let t = |m: f64, g: bool| {
        senses_of(
            &SensesBodyView::default(),
            &SenseTraits {
                myopia_d: m,
                glasses: g,
                ..Default::default()
            },
            None,
        )
        .unwrap()
    };
    assert!(close(t(-2.0, false).sight, 0.13, 1e-12));
    assert_eq!(t(-2.0, true).sight, 1.0);
    let old = senses_of(
        &SensesBodyView {
            age_years: Some(70.0),
            ..Default::default()
        },
        &SenseTraits::default(),
        None,
    )
    .unwrap();
    assert_eq!(old.hearing_loss_db, Some(15.0));
    assert_eq!(old.near_ok, Some(false));
    let unknown_age = senses_of(&SensesBodyView::default(), &SenseTraits::default(), None).unwrap();
    assert_eq!(
        (
            unknown_age.hearing_loss_db,
            unknown_age.sight,
            unknown_age.near_ok
        ),
        (Some(0.0), 1.0, None)
    );
    let one_eye = SensesBodyView {
        arousal: Some(1.0),
        part_functions: Some(SensesPartFunctions {
            left_eye: Some(0.0),
            right_eye: Some(1.0),
            ..Default::default()
        }),
        ..Default::default()
    };
    let tunnel = |x: f64| 1.0 - 0.7 * x;
    let s = senses_of(&one_eye, &SenseTraits::default(), Some(&tunnel)).unwrap();
    assert!(close(s.cone_deg, 60.0, 1e-9));
    assert_eq!(
        senses_of(&one_eye, &SenseTraits::default(), None),
        Err(PerceptionError::MissingTunnel)
    );
    let wounded = SensesBodyView {
        part_functions: Some(SensesPartFunctions {
            left_eye: Some(0.0),
            right_eye: Some(1.0),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        senses_of(&wounded, &SenseTraits::default(), None)
            .unwrap()
            .cone_deg,
        160.0
    );
    assert!(close(dark_factor(Some(0.0), 100.0), 0.001, 1e-15));
    assert!(dark_factor(Some(60.0), 100.0) > 0.99);
    assert_eq!(dark_factor(Some(0.0), 50.0), 1.0);
    let deaf = senses_of(
        &SensesBodyView {
            asleep: Some(true),
            ..Default::default()
        },
        &SenseTraits {
            deaf: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(wakes(&deaf, 120.0, 30.0, None), Ok(false));
    let awake = senses_of(&SensesBodyView::default(), &SenseTraits::default(), None).unwrap();
    assert_eq!(wakes(&awake, 10.0, 30.0, None), Ok(true));
    let lossy_sleeper = senses_of(
        &SensesBodyView {
            asleep: Some(true),
            ..Default::default()
        },
        &SenseTraits {
            hearing_loss_db: 24.0,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let seen = std::cell::Cell::new(f64::NAN);
    let rule = |h: f64, _bg: f64| {
        seen.set(h);
        false
    };
    wakes(&lossy_sleeper, 60.0, 0.0, Some(&rule)).unwrap();
    assert!(
        close(seen.get(), heard_as_db(60.0, 0.0, 24.0), 1e-12) && close(seen.get(), 36.0, 1e-12)
    );
    // a loud background hides hearing loss
    assert_eq!(heard_as_db(60.0, 70.0, 24.0), 60.0);
    let dark = senses_of(
        &SensesBodyView {
            dark_adapt_min: Some(Some(0.0)),
            ..Default::default()
        },
        &SenseTraits::default(),
        None,
    )
    .unwrap();
    assert!(close(dark.lux_factor, 0.001, 1e-15));
    let adapted = senses_of(
        &SensesBodyView {
            dark_adapt_min: Some(None),
            ..Default::default()
        },
        &SenseTraits::default(),
        None,
    )
    .unwrap();
    assert_eq!(adapted.lux_factor, 1.0);
}

fn pc(src: u64, level: PerceptLevel, flags: Vec<PerceptFlag>, strength: f64) -> Percept {
    Percept {
        src: PerceptSource::Actor(a(src)),
        level,
        bearing: BearingKey::Ahead,
        what: vec![],
        traits: vec![],
        flags,
        strength,
        dist_m: None,
        place: None,
    }
}

#[test]
fn attention_selection() {
    let cfg = PerceptionConfig::default();
    let fig = PerceptLevel::Sight(SightLevel::Figure);
    let ps = vec![
        pc(1, fig, vec![], 9.0),
        pc(2, fig, vec![], 8.0),
        pc(3, fig, vec![PerceptFlag::Moving], 1.0),
        pc(4, fig, vec![], 7.0),
        pc(5, fig, vec![], 6.0),
        pc(6, fig, vec![PerceptFlag::Threat], 1.0),
    ];
    let sel = select_attention(&ps, &Focus::default(), &[], &BTreeSet::new(), None, &cfg);
    let order: Vec<PerceptSource> = sel.noticed.iter().map(|n| n.percept.src).collect();
    assert_eq!(order.len(), 4);
    assert_eq!(
        &order[..2],
        &[PerceptSource::Actor(a(6)), PerceptSource::Actor(a(3))]
    );
    assert_eq!(sel.missed.len(), 2);
    // touch beyond capacity
    let mut more = ps.clone();
    more.push(pc(7, PerceptLevel::Touch(TouchLevel::Touch), vec![], 0.0));
    let sel2 = select_attention(&more, &Focus::default(), &[], &BTreeSet::new(), None, &cfg);
    assert_eq!(sel2.noticed.len(), 5);
    // focus first among the plain ones
    let focus = Focus {
        sources: [PerceptSource::Actor(a(5))].into_iter().collect(),
        ..Default::default()
    };
    let sel3 = select_attention(&ps[..5], &focus, &[], &BTreeSet::new(), None, &cfg);
    assert_eq!(sel3.noticed[0].percept.src, PerceptSource::Actor(a(5)));
    // carry: a missed source comes back with a bonus, a vanished one is stale
    let sel4 = select_attention(
        &[],
        &Focus::default(),
        &sel.missed,
        &BTreeSet::new(),
        None,
        &cfg,
    );
    assert_eq!(sel4.noticed.len(), 2);
    assert!(sel4.noticed.iter().all(|n| n.stale));
}

#[test]
fn recognition() {
    let mut fam = Familiarity::default();
    fam.people.insert(
        a(5),
        Acquaintance {
            meets: 10,
            last: Some(Instant::ZERO),
            close: 0,
        },
    );
    let now = Instant::at_minute(10);
    let face = pc(5, PerceptLevel::Sight(SightLevel::Face), vec![], 1.0);
    assert_eq!(recognize(&face, 5.0, &fam, now, None, 1).known, Some(a(5)));
    let sil = pc(5, PerceptLevel::Sight(SightLevel::Silhouette), vec![], 1.0);
    assert_eq!(recognize(&sil, 5.0, &fam, now, None, 1).known, None);
    assert!(close(
        chance(PerceptLevel::Sight(SightLevel::Face), 10, 0.0, 0, 5.0),
        0.95 * (1.0 - we_core::math::exp(-10.0 / 3.0)),
        1e-9
    ));
    assert_eq!(
        chance(PerceptLevel::Hearing(HearLevel::Voice), 10, 0.0, 0, 20.0),
        0.0
    );
    // mistaken identity with dice over many moments
    fam.people.insert(
        a(6),
        Acquaintance {
            meets: 3,
            last: None,
            close: 0,
        },
    );
    fam.lookalikes.insert(a(7), vec![a(6)]);
    let dice = DiceSource::new(WorldSeed(4), DiceScope::Perception);
    let stranger = pc(7, PerceptLevel::Sight(SightLevel::Silhouette), vec![], 1.0);
    let mistakes = (0..400)
        .filter(|m| recognize(&stranger, 20.0, &fam, now, Some(&dice), *m).mistaken == Some(a(6)))
        .count();
    assert!((20..=110).contains(&mistakes), "{mistakes}");
    let r1: Vec<_> = (0..50)
        .map(|m| recognize(&face, 5.0, &fam, now, Some(&dice), m))
        .collect();
    let r2: Vec<_> = (0..50)
        .map(|m| recognize(&face, 5.0, &fam, now, Some(&dice), m))
        .collect();
    assert_eq!(r1, r2);
}

#[test]
fn light_reference_values() {
    let r = ranges(10_000.0, 1.0, 1.7);
    assert!(
        close(r.silhouette, 2922.0, 1.0)
            && close(r.figure, 730.5, 0.1)
            && close(r.face, 32.2, 0.05)
            && close(r.detail, 8.59, 0.01),
        "{r:?}"
    );
    assert!(close(ranges(1.0, 1.0, 1.7).face, 12.9, 0.05));
    assert_eq!(ranges(1.0, 1.0, 1.7).color, 0.0);
    assert!(ranges(1000.0, 1.0, 1.7).color > 0.0);
    assert_eq!(ranges(0.1, 1.0, 1.7).color, 0.0);
    let star = ranges(STARLIGHT_LUX, 1.0, 1.7);
    assert!(
        close(star.figure, 36.5, 0.05) && close(star.face, 1.61, 0.01),
        "{star:?}"
    );
    assert!(close(acuity(3.4, 1.0, 1.0).unwrap(), 1.862, 0.001));
    assert!(close(acuity(0.05, 1.0, 1.0).unwrap(), 6.505, 0.001));
    let day = |d: f64| sight_level(d, 1.7, 10_000.0, 1.0, 1.0, false, true);
    assert_eq!(
        (day(5.0), day(10.0), day(200.0)),
        (SightLevel::Detail, SightLevel::Face, SightLevel::Figure)
    );
    assert_eq!(
        sight_level(10.0, 1.7, STARLIGHT_LUX, 1.0, 1.0, false, true),
        SightLevel::Figure
    );
    assert_eq!(
        sight_level(1.0, 1.7, 0.0001, 1.0, 1.0, false, true),
        SightLevel::None
    );
    assert!(r.face > 25.0 && r.face < 40.0);
    assert!(r.silhouette > r.figure && r.figure > r.face && r.face > r.detail);
    let mut last = f64::INFINITY;
    for lux in [10_000.0, 100.0, 10.0, 1.0, 0.1, 0.01, 0.001] {
        let f = ranges(lux, 1.0, 1.7).figure;
        assert!(f <= last);
        last = f;
    }
    let mar = acuity(10_000.0, 1.0, 1.0).unwrap();
    let d = range_for(1.5, 1.7, mar);
    assert_eq!(
        sight_level(d, 1.7, 10_000.0, 1.0, 1.0, true, true),
        SightLevel::Motion
    );
    assert_eq!(
        sight_level(d, 1.7, 10_000.0, 1.0, 1.0, false, true),
        SightLevel::None
    );
    assert_eq!(light_modifier(500.0), 0.0);
    assert_eq!(light_modifier(0.0), -60.0);
    assert!(close(light_modifier(1.0), -30.0, 1e-9));
    // torch under starlight
    let torch = lux_at(Pos3::default(), STARLIGHT_LUX, &[(Pos3::default(), 20.0)]);
    assert!(torch > 50.0);
    assert_eq!(smoke_contrast(0.0, 10.0), 1.0);
    assert!(smoke_contrast(0.1, 10.0) < 1.0);
    assert_eq!(smoke_contrast(1000.0, 1000.0), 0.0);
    assert!(gesture_seen(
        10.0,
        GestureSize::Big,
        10_000.0,
        1.0,
        false,
        true
    ));
    assert!(!gesture_seen(
        10.0,
        GestureSize::Big,
        10_000.0,
        1.0,
        true,
        true
    ));
    assert!(!gesture_seen(
        500.0,
        GestureSize::Finger,
        10_000.0,
        1.0,
        false,
        true
    ));
}

#[test]
fn sound_reference_values() {
    assert!(close(
        level_at(60.0, 2.0, 0.0, AIR_ABSORPTION_DB_M),
        60.0 - 6.0206 - 0.005,
        1e-4
    ));
    assert!(close(energy_sum(&[60.0, 60.0]), 63.01, 0.005));
    assert_eq!(energy_sum(&[]), SILENCE);
    assert_eq!(hear_level(60.0, 30.0, 0.0, true), HearLevel::Words);
    assert_eq!(hear_level(25.0, 30.0, 0.0, true), HearLevel::Voice);
    assert_eq!(hear_level(25.0, 30.0, 0.0, false), HearLevel::Noise);
    assert_eq!(hear_level(0.0, 30.0, 0.0, true), HearLevel::None);
    assert_eq!(hear_level(40.0, 0.0, 24.0, true), HearLevel::Voice);
    assert_eq!(hear_level(40.0, 0.0, 40.0, true), HearLevel::None);
    assert!(close(
        max_range(
            60.0,
            30.0,
            HearLevel::Words,
            0.0,
            0.0,
            true,
            AIR_ABSORPTION_DB_M
        ),
        38.95,
        0.02
    ));
    assert!(close(
        max_range(
            60.0,
            30.0,
            HearLevel::Voice,
            0.0,
            0.0,
            true,
            AIR_ABSORPTION_DB_M
        ),
        60.96,
        0.02
    ));
    assert!(close(
        max_range(
            78.0,
            30.0,
            HearLevel::Words,
            0.0,
            0.0,
            true,
            AIR_ABSORPTION_DB_M
        ),
        270.7,
        0.1
    ));
    assert!(
        max_range(
            voice_db(Volume::Shout),
            30.0,
            HearLevel::Words,
            0.0,
            0.0,
            true,
            AIR_ABSORPTION_DB_M
        ) > max_range(
            voice_db(Volume::Normal),
            30.0,
            HearLevel::Words,
            0.0,
            0.0,
            true,
            AIR_ABSORPTION_DB_M
        )
    );
    let at = Pos3::default();
    let none = |_: Pos3| 0.0;
    let quiet = background_db(&[], at, None, &none, AIR_ABSORPTION_DB_M);
    let rain = background_db(
        &[BgKind::Rain.diffuse()],
        at,
        None,
        &none,
        AIR_ABSORPTION_DB_M,
    );
    let pairs = [
        EngagedPair {
            a: Pos3::new(1.0, 0.0, 0.0),
            b: Pos3::new(1.5, 0.0, 0.0),
            reach_a: Some(1.0),
            reach_b: None,
        },
        EngagedPair {
            a: Pos3::new(9.0, 0.0, 0.0),
            b: Pos3::new(30.0, 0.0, 0.0),
            reach_a: Some(1.0),
            reach_b: None,
        },
    ];
    let mut bat = vec![BgKind::Rain.diffuse()];
    let clash = battle_bg(&pairs);
    assert_eq!(clash.len(), 1);
    bat.extend(clash);
    let battle = background_db(&bat, at, None, &none, AIR_ABSORPTION_DB_M);
    assert!(rain > quiet && battle > rain);
    assert_eq!(rain_bg(1.0), Some(BgKind::LightRain));
    assert_eq!(rain_bg(20.0), Some(BgKind::Downpour));
    assert_eq!(wind_bg(12.0), Some(BgKind::StrongWind));
    assert_eq!(wind_bg(0.5), None);
}

#[test]
fn sound_carries_as_the_air_of_the_place_lets_it() {
    // ISO 9613-1, 1 kHz: about 5 dB/km at 20 C and 70 %, 9.14 dB/km at -20 C and 50 %
    assert!(close(
        1000.0 * air_absorption_db_m(1000.0, 20.0, 0.7, 1.01325),
        5.0,
        0.1
    ));
    assert!(close(
        1000.0 * air_absorption_db_m(1000.0, -20.0, 0.5, 1.01325),
        9.14,
        0.1
    ));
    assert!(
        air_absorption_db_m(1000.0, 20.0, 0.7, 0.1)
            > air_absorption_db_m(1000.0, 20.0, 0.7, 1.01325)
    );
    assert_eq!(air_absorption_db_m(1000.0, 20.0, 0.7, 0.0), 0.0, "no air");
    // air that absorbs more shortens every range
    let horn = |abs: f64| max_range(105.0, 30.0, HearLevel::Noise, 0.0, 0.0, false, abs);
    assert!(horn(0.02) < horn(AIR_ABSORPTION_DB_M) && horn(AIR_ABSORPTION_DB_M) < horn(0.001));
    // and a pass hears by the air of its scene; an unknown one is the reference, and known as such
    let cfg = PerceptionConfig::default();
    let heard = |abs: Option<f64>| {
        let e = PerceptionEnv {
            sound_absorption_db_m: abs,
            ..env(10_000.0)
        };
        let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
        let seen = perceive_one(
            &obs(1, 0.0, 0.0, 0.0),
            &[speaker(9, 0.0, 400.0, 85.0)],
            &ctx,
            None,
            None,
        )
        .unwrap();
        (
            level_on(&seen, a(9), Channel::Hearing),
            ctx.absorption_known(),
        )
    };
    assert_eq!(heard(None).0, heard(Some(AIR_ABSORPTION_DB_M)).0);
    assert!(heard(Some(0.1)).0 < heard(None).0);
    assert!(heard(Some(0.1)).1 && !heard(None).1);
}

#[test]
fn weather_reduces_sight_and_raises_noise() {
    let cfg = PerceptionConfig::default();
    let src = speaker(9, 0.0, 600.0, 85.0);
    let clear = env(10_000.0);
    let storm = PerceptionEnv {
        rain_mm_h: Some(50.0),
        wind_ms: Some(15.0),
        ..env(10_000.0)
    };
    let o = obs(1, 0.0, 0.0, 0.0);
    let p_clear = perceive_one(
        &o,
        std::slice::from_ref(&src),
        &SenseCtx::new(&clear, &OpenField, &OpenField, &cfg),
        None,
        None,
    )
    .unwrap();
    let p_storm = perceive_one(
        &o,
        std::slice::from_ref(&src),
        &SenseCtx::new(&storm, &OpenField, &OpenField, &cfg),
        None,
        None,
    )
    .unwrap();
    let sc = p_clear
        .iter()
        .find(|p| p.channel() == Channel::Sight)
        .map(|p| p.strength)
        .unwrap_or(0.0);
    let ss = p_storm
        .iter()
        .find(|p| p.channel() == Channel::Sight)
        .map(|p| p.strength)
        .unwrap_or(0.0);
    assert!(ss < sc, "{ss} < {sc}");
    let hc = level_on(&p_clear, a(9), Channel::Hearing);
    let hs = level_on(&p_storm, a(9), Channel::Hearing);
    assert!(hs < hc, "{hs:?} < {hc:?}");
    assert!(
        precip_visibility_m(Some(50.0), None).unwrap()
            < precip_visibility_m(Some(1.0), None).unwrap()
    );
    assert_eq!(precip_visibility_m(None, Some(0.0)), None);
}

struct Sleepy(DepthWake);
impl WakeOracle for Sleepy {
    fn rule(&self, _: ActorId) -> Option<&dyn WakeRule> {
        Some(&self.0)
    }
}

#[test]
fn determinism_and_number_free_descriptors() {
    let e = env(50.0);
    let cfg = PerceptionConfig::default();
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let observers: Vec<Observer> = (1..=6)
        .map(|i| obs(i, i as f64 * 3.0, 0.0, (i * 60) as f64))
        .collect();
    let mut srcs: Vec<Source> = (1..=6)
        .map(|i| speaker(i, i as f64 * 3.0, 0.0, 55.0 + i as f64))
        .collect();
    srcs[2].traits.insert(
        we_contracts::keys::TraitKey::new("species").unwrap(),
        we_contracts::keys::PropKey::new("human").unwrap(),
    );
    srcs[3].moving = true;
    srcs[4].vibration_m = 50.0;
    let near = |_: ActorId| Some(1.22);
    let r1 = perceive_all(
        &observers,
        &srcs,
        &ctx,
        &near,
        &Sleepy(DepthWake { depth: 0.5 }),
    )
    .unwrap();
    let mut rev = observers.clone();
    rev.reverse();
    let r2 = perceive_all(&rev, &srcs, &ctx, &near, &Sleepy(DepthWake { depth: 0.5 })).unwrap();
    assert_eq!(r1, r2);
    let keys: BTreeMap<String, ()> = r1
        .values()
        .flatten()
        .flat_map(|p| p.what.iter().map(|w| (w.as_str().to_string(), ())))
        .collect();
    assert!(!keys.is_empty());
    assert!(
        keys.keys().all(|k| !k.chars().any(|c| c.is_ascii_digit())),
        "{keys:?}"
    );
    // pre-filter never drops a perceived source
    for o in &observers {
        let cands = super::core::candidates(o, &srcs, &ctx);
        for p in &r1[&o.id] {
            assert!(cands.iter().any(|s| s.id == p.src));
        }
    }
}

#[test]
fn one_reported_eye_does_not_blind() {
    let pf = SensesPartFunctions {
        left_eye: Some(0.0),
        ..Default::default()
    };
    let body = SensesBodyView {
        part_functions: Some(pf),
        ..Default::default()
    };
    let s = senses_of(&body, &SenseTraits::default(), None).unwrap();
    let full = senses_of(&SensesBodyView::default(), &SenseTraits::default(), None).unwrap();
    assert!(s.sight > 0.0 && s.sight == full.sight);
    assert!(s.cone_deg < full.cone_deg, "one-eyed field");
}

#[test]
fn gestures_arrive_next_moment_once() {
    use crate::glue::{GestureBoard, GestureMade};
    let cfg = PerceptionConfig::default();
    let o = vec![obs(1, 0.0, 0.0, 0.0), obs(2, 0.0, 0.0, 180.0)];
    let g = GestureMade {
        by: a(9),
        pos: Pos3::new(0.0, 10.0, 0.0),
        moment: 4,
        size: GestureSize::Big,
        gesture: WhatKey::new("gesture.wave").unwrap(),
        meaning: Some(WhatKey::new("meaning.come").unwrap()),
    };
    let day = env(10_000.0);
    let ctx = SenseCtx::new(&day, &OpenField, &OpenField, &cfg);
    let mut b = GestureBoard::default();
    b.make(g.clone());
    assert!(
        b.deliver(4, &o, &[], &ctx).unwrap().is_empty(),
        "not in the same moment"
    );
    let got = b.deliver(5, &o, &[], &ctx).unwrap();
    assert_eq!(
        got.keys().copied().collect::<Vec<_>>(),
        vec![a(1)],
        "only the observer facing it"
    );
    let p = &got[&a(1)][0];
    assert_eq!(
        (p.level, p.flags.clone(), p.what.len()),
        (
            PerceptLevel::Sight(SightLevel::Figure),
            vec![PerceptFlag::Moving],
            2
        )
    );
    assert!(b.deliver(5, &o, &[], &ctx).unwrap().is_empty(), "once");
    // darkness: a finger gesture is not seen at 10 m in starlight
    let night = env(0.001);
    let nctx = SenseCtx::new(&night, &OpenField, &OpenField, &cfg);
    b.make(GestureMade {
        size: GestureSize::Finger,
        ..g.clone()
    });
    assert!(b.deliver(5, &o, &[], &nctx).unwrap().is_empty());
    // dense fog lowers contrast
    let fog = SenseCtx::new(&day, &OpenField, &OpenField, &cfg).with_visibility(Some(5.0));
    b.make(GestureMade {
        size: GestureSize::Hand,
        ..g
    });
    let clear = gesture_seen_in(10.0, GestureSize::Hand, 10_000.0, 1.0, 1.0, false, true);
    let foggy = b.deliver(5, &o, &[], &fog).unwrap();
    assert!(clear && foggy.is_empty());
}

#[test]
fn near_defaults_to_config() {
    let e = env(10_000.0);
    let mut cfg = PerceptionConfig::default();
    let src = speaker(9, 0.0, 1.0, 60.0);
    let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let near = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        std::slice::from_ref(&src),
        &ctx,
        None,
        None,
    )
    .unwrap();
    cfg.near_m = 0.5;
    let ctx2 = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
    let far = perceive_one(
        &obs(1, 0.0, 0.0, 0.0),
        std::slice::from_ref(&src),
        &ctx2,
        None,
        None,
    )
    .unwrap();
    assert_ne!(near[0].bearing, far[0].bearing);
    let r = super::labels::LabelRegistry::with_config(
        a(1),
        &PerceptionConfig {
            label_reuse_ticks: 7,
            ..Default::default()
        },
    );
    assert_eq!(r.reuse_ticks, 7);
}
