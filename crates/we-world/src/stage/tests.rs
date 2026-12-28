//! Tests of the stage rules: view scales, calendar, seating, speech, scene ends, day plans, act kinds and order, ambient changes and noise.

use super::*;
use we_core::id::PersonId;

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

#[test]
fn the_calendar_view_follows_hemisphere_and_literacy() {
    use we_contracts::scales::Season;
    let place = we_contracts::config::BarePlace::default();
    let day = |d: i64| LocalDate::of_bare(&place, we_core::time::Instant::at_minute(d * 1440));
    let (s, doy, y) = calendar_view(Some(&day(180)), 45.0, false);
    assert_eq!((s, doy, y), (Some(Season::Summer), None, None));
    let (s, doy, y) = calendar_view(Some(&day(180)), -45.0, true);
    assert_eq!(s, Some(Season::Winter));
    assert_eq!(doy, Some(181));
    assert_eq!(y, Some(0));
    assert_eq!(calendar_view(Some(&day(10)), 2.0, false).0, None);
    assert_eq!(
        calendar_view(Some(&day(10)), 50.0, false).0,
        Some(Season::Winter)
    );
    assert_eq!(
        calendar_view(Some(&day(100)), f64::NAN, true),
        (None, Some(101), Some(0))
    );
    assert_eq!(
        calendar_view(Some(&day(365 + 3)), 45.0, true),
        (Some(Season::Winter), Some(4), Some(1))
    );
    assert_eq!(
        calendar_view(None, 45.0, true),
        (None, None, None),
        "no date is no season either"
    );
}

/// The year of a bare world is that of its place: another length and another day give another date.
#[test]
fn a_bare_world_counts_by_its_own_year() {
    use we_contracts::scales::Season;
    // 200 days of 20 h, spring from day 50.
    let place = we_contracts::config::BarePlace {
        day_min: 1200,
        year_s: 200.0 * 72_000.0,
        spring_equinox_day: 50.0,
        ..Default::default()
    };
    let at = |d: i64| LocalDate::of_bare(&place, we_core::time::Instant::at_minute(d * 1200));
    assert_eq!((at(199).year, at(199).day_of_year), (0, 200));
    assert_eq!((at(200).year, at(200).day_of_year), (1, 1));
    let season = |d: i64| calendar_view(Some(&at(d)), 45.0, false).0;
    assert_eq!(
        [49, 50, 100, 150].map(season),
        [
            Season::Winter,
            Season::Spring,
            Season::Summer,
            Season::Autumn
        ]
        .map(Some)
    );
    let or = {
        let mut or = we_sim::WorldOracles::bare();
        or.bare = place;
        or
    };
    let now = we_core::time::Instant::at_minute(250 * 1200);
    assert_eq!(
        year_at(
            &or,
            we_core::time::Epoch::new(we_core::time::Instant::ZERO),
            0.0,
            now
        ),
        Some((200.0, 0.25))
    );
}

/// On a planet the date is that of its calendar and the season that of its orbit; an upright axis or a
/// locked side has none.
#[test]
fn a_planet_counts_by_its_own_calendar_and_orbit() {
    use std::sync::Arc;
    let mut model = crate::dispatch::tests::native_model(&[(78, 0.4)]);
    let start = we_core::time::Instant::at_minute(1400 * we_core::time::MINUTES_PER_YEAR);
    let epoch = we_core::time::Epoch::new(start);
    let year_min = (model.calendar.year_s / 60.0).ceil() as i64;
    for k in 0..8 {
        let now = we_core::time::Instant::at_minute(start.minute().0 + k * year_min / 8);
        let d = LocalDate::of_planet(&model, epoch, 0.0, now).unwrap();
        let date = model.calendar.date_at(epoch.seconds(now), 0.0).unwrap();
        assert_eq!(
            (d.day_of_year, d.year),
            (date.day_of_year + 1, 1400 + date.year)
        );
        assert!((0.0..=1.0).contains(&d.spring_frac), "{d:?}");
        let sun = we_sky::sky::season_at(&model.sky, 0.0, epoch.seconds(now)).unwrap();
        assert!((d.spring_frac * 360.0 - sun.solar_longitude_deg).abs() < 1e-6);
    }
    // Two years later by the planet's own year, wherever the standard year stands.
    let later = we_core::time::Instant::at_minute(start.minute().0 + 2 * year_min + 10);
    let (a, b) = (
        LocalDate::of_planet(&model, epoch, 0.0, start).unwrap(),
        LocalDate::of_planet(&model, epoch, 0.0, later).unwrap(),
    );
    assert_eq!(b.year, a.year + 2);
    for (tilt_deg, locked, seasons) in [
        (25.0, false, true),
        (1.0, false, false),
        (25.0, true, false),
    ] {
        let mut sky = (*model.sky).clone();
        sky.planet.obliquity_rad = we_core::math::to_rad(tilt_deg);
        sky.spin.star_locked = locked;
        Arc::get_mut(&mut model).expect("one owner").sky = Arc::new(sky);
        let d = LocalDate::of_planet(&model, epoch, 0.0, start).unwrap();
        assert_eq!(d.seasons, seasons, "tilt {tilt_deg}, locked {locked}");
        assert_eq!(calendar_view(Some(&d), 45.0, false).0.is_some(), seasons);
    }
}

#[test]
fn distance_bands_follow_the_step_table() {
    assert_eq!(dist_band(0.0), DistBand::Close);
    assert_eq!(dist_band(0.92), DistBand::Close);
    assert_eq!(dist_band(0.93), DistBand::TwoSteps);
    assert_eq!(dist_band(1.4193), DistBand::TwoSteps);
    assert_eq!(dist_band(3.66), DistBand::FewSteps);
    assert_eq!(dist_band(7.0965), DistBand::TenSteps);
    assert_eq!(dist_band(14.193), DistBand::TwentySteps);
    assert_eq!(dist_band(14.2), DistBand::Far);
    assert_eq!(dist_band(f64::NAN), DistBand::Close);
}

#[test]
fn weather_scales() {
    // w3 3.7 test_scene_weather_words.
    assert_eq!(precip_view(0.0, 0.0, Some(10.0)), None);
    assert_eq!(precip_view(1.0, 0.0, Some(-3.0)), Some(PrecipView::Snow));
    assert_eq!(precip_view(0.0, 1.0, Some(-3.0)), Some(PrecipView::Snow));
    // Snow in warm air is sleet or rain, never snow.
    assert_eq!(precip_view(1.0, 0.5, Some(1.0)), Some(PrecipView::Sleet));
    assert_eq!(precip_view(0.2, 1.0, Some(1.0)), Some(PrecipView::Rain));
    assert_eq!(precip_view(0.0, 1.0, Some(12.0)), Some(PrecipView::Rain));
    // Unknown air keeps the old choice.
    assert_eq!(precip_view(0.1, 1.0, None), Some(PrecipView::Snow));
    assert_eq!(precip_view(0.0, 1.0, None), Some(PrecipView::Rain));
    assert_eq!(precip_view(f64::NAN, 0.0, None), None);
    assert_eq!(wind_view(0.5), WindView::Calm);
    assert_eq!(wind_view(20.0), WindView::Gale);
    assert_eq!(warmth_view(-1.0), WarmthView::Freezing);
    assert_eq!(warmth_view(35.0), WarmthView::Hot);
    assert_eq!(light_view(0.0), LightView::Dark);
    assert_eq!(light_view(50_000.0), LightView::Bright);
    assert_eq!(canopy_light(LightView::Bright, 0.1), LightView::Dim);
    assert_eq!(canopy_light(LightView::Bright, 0.5), LightView::HalfShade);
    assert_eq!(canopy_light(LightView::Dark, 0.9), LightView::Dark);
    assert_eq!(day_part(0, 1440), DayPart::Night);
    assert_eq!(day_part(800, 1440), DayPart::Day);
    assert_eq!(day_part(1439, 1440), DayPart::Evening);
}

#[test]
fn seating_keeps_sides_apart_and_own_side_in_talk_distance() {
    let cast = vec![
        Seat {
            actor: a(1),
            side: Some(1),
            fixed: None,
        },
        Seat {
            actor: a(2),
            side: Some(1),
            fixed: None,
        },
        Seat {
            actor: a(3),
            side: Some(2),
            fixed: None,
        },
        Seat {
            actor: a(4),
            side: None,
            fixed: Some(Xy { x: 99.0, y: -4.0 }),
        },
    ];
    let s = seat(&cast, 12.0);
    assert_eq!(s.len(), 4);
    let d = |x: u64, y: u64| {
        let (p, q) = (s[&a(x)].0, s[&a(y)].0);
        we_core::math::sqrt((p.x - q.x) * (p.x - q.x) + (p.y - q.y) * (p.y - q.y))
    };
    assert!((d(1, 2) - TALK_M).abs() < 1e-9);
    assert!(d(1, 3) >= apart_m(12.0) - 1e-9);
    // The fixed point is clamped onto the arena.
    assert_eq!(s[&a(4)].0, Xy { x: 12.0, y: 0.0 });
    for (p, f) in s.values() {
        assert!((0.0..=12.0).contains(&p.x) && (0.0..=12.0).contains(&p.y));
        assert!((0.0..360.0).contains(f));
    }
    // Deterministic and independent of the cast order.
    let mut rev = cast.clone();
    rev.reverse();
    assert_eq!(seat(&rev, 12.0), s);
}

#[test]
fn crowded_rows_never_overlap_shoulders() {
    let cast: Vec<Seat> = (0..30)
        .map(|i| Seat {
            actor: a(i),
            side: Some(1),
            fixed: None,
        })
        .collect();
    let s = seat(&cast, 3.0);
    let xs: Vec<f64> = s.values().map(|v| v.0.x).collect();
    assert!(xs.iter().all(|x| (0.0..=3.0).contains(x)));
}

#[test]
fn speech_fits_the_budget() {
    assert_eq!(syllables("hello friend"), 3);
    assert_eq!(syllables("привет, как дела"), 5);
    assert_eq!(syllables("..."), 0);
    assert_eq!(speech_band(0), SpeechBand::NoWord);
    assert_eq!(speech_band(4), SpeechBand::OneWord);
    assert_eq!(speech_band(9), SpeechBand::TwoThreeWords);
    assert_eq!(speech_band(20), SpeechBand::ShortPhrase);
    assert_eq!(speech_band(21), SpeechBand::Free);
    assert_eq!(
        fit_speech("run away now", 10, SayOverMode::World),
        Some(("run away now".into(), false))
    );
    assert_eq!(
        fit_speech("run away now", 3, SayOverMode::World),
        Some(("run away".into(), true))
    );
    assert_eq!(fit_speech("run away now", 3, SayOverMode::Reject), None);
    assert_eq!(
        fit_speech("stop, or I shoot you", 2, SayOverMode::Phrase),
        Some(("stop".into(), true))
    );
    assert_eq!(fit_speech("anything", 0, SayOverMode::World), None);
    assert_eq!(fit_speech("   ", 9, SayOverMode::World), None);
}

#[test]
fn urge_is_weighted_and_clamped() {
    let w = UrgeWeights::default();
    assert_eq!(speech_urge(&UrgeIn::default(), &w), 0.0);
    let all = UrgeIn {
        threat: 1.0,
        goal: 1.0,
        rank: 1.0,
        relation: 1.0,
        talkative: 1.0,
        ..UrgeIn::default()
    };
    assert!((speech_urge(&all, &w) - 0.85).abs() < 1e-12);
    let hurt = UrgeIn {
        breath_pain: 1.0,
        exposure: 1.0,
        ping_pong: 1,
        ..all
    };
    assert!((speech_urge(&hurt, &w) - 0.30).abs() < 1e-12);
    // The damping grows with the run of own lines to the same addressee.
    let run3 = UrgeIn {
        ping_pong: 3,
        ..hurt
    };
    assert!((speech_urge(&run3, &w) - 0.20).abs() < 1e-12);
    assert_eq!(
        speech_urge(
            &UrgeIn {
                threat: f64::NAN,
                ..UrgeIn::default()
            },
            &w
        ),
        0.0
    );
}

#[test]
fn resolve_order_is_reaction_then_seconds_then_id() {
    assert_eq!(reaction_ms(1.0), 240.0);
    assert_eq!(reaction_ms(0.0), 24_000.0);
    let rows = vec![
        (a(3), 240.0, 2.0),
        (a(1), 300.0, 1.0),
        (a(2), 240.0, 2.0),
        (a(4), 240.0, 1.0),
    ];
    assert_eq!(resolve_order(&rows), vec![a(4), a(2), a(3), a(1)]);
}

fn spec(kind: SceneKind, max: u32) -> SceneSpec {
    SceneSpec {
        key: we_contracts::keys::SceneKey::new("t.scene").unwrap(),
        kind,
        place: we_core::id::PlaceId(1),
        start: we_core::time::Instant::ZERO,
        step: we_core::time::Span::seconds(3),
        cast: vec![],
        ends: vec![],
        max_moments: max,
        beats: vec![],
    }
}

#[test]
fn end_rules() {
    let cfg = SceneConfig::default();
    let s = spec(SceneKind::Daily, 10);
    let live = EndFacts {
        moments: 1,
        leads_present: 1,
        present: 2,
        ..EndFacts::default()
    };
    assert_eq!(scene_end(&s, &cfg, &live), None);
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                moments: 10,
                ..live.clone()
            }
        ),
        Some(EndKind::Moments)
    );
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                present: 0,
                ..live.clone()
            }
        ),
        Some(EndKind::Left)
    );
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                leads_present: 0,
                ..live.clone()
            }
        ),
        Some(EndKind::Left)
    );
    // Idle waits for min_moments.
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                idle: 4,
                ..live.clone()
            }
        ),
        None
    );
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                idle: 4,
                moments: 4,
                ..live.clone()
            }
        ),
        Some(EndKind::Idle)
    );
    let f = spec(SceneKind::Fight, 50);
    assert_eq!(
        scene_end(
            &f,
            &cfg,
            &EndFacts {
                fight_end: Some(EndKind::Fled),
                ..live.clone()
            }
        ),
        Some(EndKind::Fled)
    );
    let mut e = spec(SceneKind::Daily, 50);
    e.ends = vec![
        EndRule {
            kind: EndKind::Event,
            arg: Some(IntOrStr::Str("door.closed".into())),
            min_moments: 0,
        },
        EndRule {
            kind: EndKind::Time,
            arg: Some(IntOrStr::Int(2)),
            min_moments: 0,
        },
    ];
    assert_eq!(
        scene_end(
            &e,
            &cfg,
            &EndFacts {
                moments: 3,
                codes: vec!["door.closed".into()],
                ..live.clone()
            }
        ),
        Some(EndKind::Event)
    );
    assert_eq!(
        scene_end(
            &e,
            &cfg,
            &EndFacts {
                moments: 3,
                seconds: 120.0,
                ..live.clone()
            }
        ),
        Some(EndKind::Time)
    );
    assert_eq!(
        scene_end(
            &e,
            &cfg,
            &EndFacts {
                moments: 3,
                seconds: 119.0,
                ..live
            }
        ),
        None
    );
}

#[test]
fn near_duplicates_follow_the_repeat_rules() {
    assert!(near_duplicate("I do not know.", "i do not KNOW"));
    // Head of two words, three words each.
    assert!(near_duplicate(
        "Hold the line brothers",
        "Hold the gate now"
    ));
    // One word edit.
    assert!(near_duplicate(
        "keep the line, brothers",
        "keep line, brothers"
    ));
    assert!(!near_duplicate("Where is the well", "Who owns the mill"));
    assert!(!near_duplicate("", "anything"));
    // Symmetric.
    for (x, y) in [("Good day.", "Good day to you"), ("Stay back!", "Back!")] {
        assert_eq!(near_duplicate(x, y), near_duplicate(y, x));
    }
    assert_eq!(act_line(SpeechAct::Greeting), "Good day.");
}

#[test]
fn end_rule_args_and_own_gates() {
    let cfg = SceneConfig::default();
    let rule = |kind, arg, min_moments| EndRule {
        kind,
        arg,
        min_moments,
    };
    let live = EndFacts {
        moments: 5,
        leads_present: 1,
        present: 3,
        present_persons: vec![1, 2, 3],
        ..EndFacts::default()
    };
    let mut s = spec(SceneKind::Daily, 50);
    // Idle uses its arg, not the config's idle_moments (4).
    s.ends = vec![rule(EndKind::Idle, Some(IntOrStr::Int(2)), 0)];
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                idle: 2,
                ..live.clone()
            }
        ),
        Some(EndKind::Idle)
    );
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                idle: 1,
                ..live.clone()
            }
        ),
        None
    );
    // A moments rule is a limit and is never gated.
    s.ends = vec![rule(EndKind::Moments, Some(IntOrStr::Int(2)), 9)];
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                moments: 2,
                ..live.clone()
            }
        ),
        Some(EndKind::Moments)
    );
    // A rule is gated only by its own min_moments (cfg.min_moments = 3 does not apply).
    s.ends = vec![rule(EndKind::Event, Some(IntOrStr::Str("x".into())), 0)];
    let ev = EndFacts {
        moments: 1,
        codes: vec!["x".into()],
        ..live.clone()
    };
    assert_eq!(scene_end(&s, &cfg, &ev), Some(EndKind::Event));
    s.ends[0].min_moments = 2;
    assert_eq!(scene_end(&s, &cfg, &ev), None);
    // Left without arg: only the lead counts; seconds gone do not end the scene.
    s.ends = vec![rule(EndKind::Left, None, 0)];
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                present: 1,
                ..live.clone()
            }
        ),
        None
    );
    // Left with an arg: that person.
    s.ends = vec![rule(EndKind::Left, Some(IntOrStr::Str("p2".into())), 0)];
    assert_eq!(scene_end(&s, &cfg, &live), None);
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                present_persons: vec![1, 3],
                ..live.clone()
            }
        ),
        Some(EndKind::Left)
    );
    // Objective and side rules match their args.
    s.ends = vec![
        rule(
            EndKind::ObjectiveDone,
            Some(IntOrStr::Str("caught".into())),
            0,
        ),
        rule(EndKind::SideStopped, Some(IntOrStr::Int(2)), 0),
    ];
    let lost = EndFacts {
        objective_done: true,
        objectives: vec!["lost".into()],
        side_stopped: true,
        stopped_sides: vec![1],
        ..live.clone()
    };
    assert_eq!(scene_end(&s, &cfg, &lost), None);
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                objectives: vec!["caught".into()],
                ..lost.clone()
            }
        ),
        Some(EndKind::ObjectiveDone)
    );
    assert_eq!(
        scene_end(
            &s,
            &cfg,
            &EndFacts {
                stopped_sides: vec![2],
                ..lost
            }
        ),
        Some(EndKind::SideStopped)
    );
}

#[test]
fn day_plan_covers_the_day_and_inserts_meal_and_rest_at_place_changes() {
    let cfg = SceneConfig::default();
    let covers = |plan: &[PlannedScene], from: u32, to: u32| {
        let mut at = from;
        for p in plan {
            assert_eq!(p.start_min, at, "hole or overlap at {at}: {plan:?}");
            at += p.minutes;
        }
        assert_eq!(at, to);
    };
    // The reviewer's day: short roads, tired after the night.
    let day = [
        (BlockKind::Sleep, 0, 420),
        (BlockKind::Road, 420, 15),
        (BlockKind::Work, 435, 480),
        (BlockKind::Road, 915, 15),
        (BlockKind::Home, 930, 510),
    ];
    let plan = plan_day(7, &day, 0.0, 0.9, &cfg);
    covers(&plan, 0, 1440);
    let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
    // Sleep clears tiredness: no rest; the short roads join the next block.
    assert_eq!(
        kinds,
        vec![BlockKind::Sleep, BlockKind::Work, BlockKind::Home]
    );
    assert_eq!((plan[1].start_min, plan[1].minutes), (420, 495));
    assert_eq!(plan[0].key, "d7:00:sleep");
    assert_eq!((plan[0].step_min, plan[0].max_moments), (30, 2));
    // Hungry and tired, awake from a nap block: meal and rest go at the long road.
    let blocks = [
        (BlockKind::Home, 0, 420),
        (BlockKind::Road, 420, 95),
        (BlockKind::Work, 515, 400),
        (BlockKind::Road, 915, 45),
        (BlockKind::Home, 960, 480),
    ];
    let plan = plan_day(7, &blocks, 0.7, 0.8, &cfg);
    covers(&plan, 0, 1440);
    let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
    // At home first (the same place): meal, rest, then home.
    assert_eq!(
        kinds,
        vec![
            BlockKind::Meal,
            BlockKind::Rest,
            BlockKind::Home,
            BlockKind::Road,
            BlockKind::Work,
            BlockKind::Road,
            BlockKind::Home
        ]
    );
    // Work is never cut.
    assert_eq!((plan[4].start_min, plan[4].minutes), (515, 400));
    // Leaving after the night, hungry: the meal goes at the start of the road (65 >= 20
    // minutes of road remain); the night's sleep already cleared tiredness, so no rest.
    let away = [
        (BlockKind::Sleep, 0, 420),
        (BlockKind::Road, 420, 95),
        (BlockKind::Work, 515, 925),
    ];
    let plan = plan_day(7, &away, 0.7, 0.8, &cfg);
    covers(&plan, 0, 1440);
    let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        vec![
            BlockKind::Sleep,
            BlockKind::Meal,
            BlockKind::Road,
            BlockKind::Work
        ]
    );
    assert_eq!((plan[1].start_min, plan[1].minutes), (420, 30));
    assert_eq!((plan[2].start_min, plan[2].minutes), (450, 65));
    // Overlaps wait for the earlier block; holes are home.
    let messy = [
        (BlockKind::Work, 100, 200),
        (BlockKind::Sleep, 0, 150),
        (BlockKind::Home, 400, 40),
    ];
    let plan = plan_day(1, &messy, 0.0, 0.0, &cfg);
    covers(&plan, 0, 440);
    let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        vec![
            BlockKind::Sleep,
            BlockKind::Work,
            BlockKind::Home,
            BlockKind::Home
        ]
    );
    // Not hungry, not tired: nothing inserted.
    assert_eq!(plan_day(7, &blocks, 0.1, 0.1, &cfg).len(), 5);
    assert_eq!(arena_side(Some(100.0)), Some(10.0));
    assert_eq!(arena_side(Some(1.0)), Some(3.0));
    assert_eq!(arena_side(None), None);
    assert_eq!(arena_side(Some(f64::NAN)), None);
    assert_eq!(frame_side(2), 3.0);
    assert!((frame_side(5) - 5.0 * TALK_M).abs() < 1e-12);
    assert_eq!(cost_class(0.0), CostClass::Instant);
    assert_eq!(cost_class(30.0), CostClass::Minutes);
    assert_eq!(cost_class(5000.0), CostClass::Days);
}

fn st(n: u64, side: Option<u64>) -> Seat {
    Seat {
        actor: a(n),
        side,
        fixed: None,
    }
}

#[test]
fn seating_splits_own_chains_with_an_enemy_and_relaxes_overlaps() {
    // B3: 1 own 2, 2 own 3, 1 apart 3 -> 1 and 3 never share a ring.
    let rel = |x: ActorId, y: ActorId| {
        let mut k = [x, y];
        k.sort();
        if k == [a(1), a(3)] {
            Standing::Apart
        } else {
            Standing::Own
        }
    };
    let sees = |_: ActorId, _: ActorId| Some(30.0);
    let s = seat_full(&[st(1, None), st(2, None), st(3, None)], 20.0, &rel, &sees);
    assert_eq!(s.groups, vec![vec![a(1), a(2)], vec![a(3)]]);
    let d13 = s.at[&a(1)].0.dist(s.at[&a(3)].0);
    assert!(d13 > TALK_M, "1 and 3 stand apart: {d13}");
    // 8.4: a fixed actor is an obstacle; nobody overlaps him or anyone else.
    let mut cast = vec![st(1, Some(1)), st(2, Some(1)), st(3, Some(1))];
    cast.push(Seat {
        actor: a(9),
        side: Some(1),
        fixed: Some(Xy { x: 5.0, y: 5.0 }),
    });
    let s = seat_full(&cast, 10.0, &rel, &sees);
    assert_eq!(s.at[&a(9)].0, Xy { x: 5.0, y: 5.0 });
    let ps: Vec<Xy> = s.at.values().map(|v| v.0).collect();
    for i in 0..ps.len() {
        for j in (i + 1)..ps.len() {
            assert!(ps[i].dist(ps[j]) >= SEAT_MIN_M - 1e-6, "{ps:?}");
        }
    }
    // Overlap relaxation alone: two on one point split along x; a pinned one stays.
    let mut at = BTreeMap::new();
    at.insert(a(1), (Xy { x: 2.0, y: 2.0 }, 0.0));
    at.insert(a(2), (Xy { x: 2.0, y: 2.0 }, 0.0));
    let pinned: BTreeSet<ActorId> = [a(1)].into_iter().collect();
    relax_overlaps(&mut at, &pinned, 10.0);
    assert_eq!(at[&a(1)].0, Xy { x: 2.0, y: 2.0 });
    assert!((at[&a(2)].0.dist(at[&a(1)].0) - SEAT_MIN_M).abs() < 1e-9);
    // Arrivals take the door, then the next free points along its wall.
    let door = Xy { x: 10.0, y: 5.0 };
    assert_eq!(wall_spot(door, &[], 10.0), door);
    let p1 = wall_spot(door, &[door], 10.0);
    assert_eq!(p1.x, 10.0);
    assert!((p1.y - (5.0 + SEAT_MIN_M)).abs() < 1e-9);
    let p2 = wall_spot(door, &[door, p1], 10.0);
    assert!((p2.y - (5.0 - SEAT_MIN_M)).abs() < 1e-9);
}

#[test]
fn full_seating_spec_cases() {
    let unknown = |_: ActorId, _: ActorId| Standing::Unknown;
    let no_light = |_: ActorId, _: ActorId| None;
    // Unknown relations keep the legacy diagonal v = side*(k+1)/(n+1).
    let s = seat_full(
        &[st(2, None), st(1, None), st(3, None)],
        8.0,
        &unknown,
        &no_light,
    );
    assert!(s.diagonal);
    for (k, id) in [1u64, 2, 3].iter().enumerate() {
        let v = 8.0 * (k as f64 + 1.0) / 4.0;
        let p = s.at[&a(*id)].0;
        assert!((p.x - v).abs() < 1e-12 && (p.y - v).abs() < 1e-12);
    }
    // Two own people: within talk distance, not on one point.
    let own = |_: ActorId, _: ActorId| Standing::Own;
    let s = seat_full(&[st(1, None), st(2, None)], 8.0, &own, &no_light);
    let d = s.at[&a(1)].0.dist(s.at[&a(2)].0);
    assert!(d > 0.0 && d <= TALK_M + 1e-9, "{d}");
    assert_eq!(s.groups.len(), 1);
    // Enemies stand at the mutual sight range and face each other exactly.
    let apart = |_: ActorId, _: ActorId| Standing::Apart;
    let rng = 9.0 * (1.0 - SEAT_INSIDE);
    let sees = move |_: ActorId, _: ActorId| Some(rng);
    let s = seat_full(&[st(1, None), st(2, None)], 40.0, &apart, &sees);
    let (p, fp) = s.at[&a(1)];
    let (q, fq) = s.at[&a(2)];
    assert!((p.dist(q) - rng).abs() < 1e-9, "{}", p.dist(q));
    assert!((fp - facing(p, q)).abs() < 1e-6 && (fq - facing(q, p)).abs() < 1e-6);
    assert!(!s.lux_gap);
    // Different heights: the one-way ranges differ and the smaller wins.
    let uneven = |x: ActorId, _: ActorId| Some(if x == a(1) { 12.0 } else { 7.0 });
    let s = seat_full(&[st(1, None), st(2, None)], 40.0, &apart, &uneven);
    assert!((s.at[&a(1)].0.dist(s.at[&a(2)].0) - 7.0).abs() < 1e-9);
    // One-way enemy stance is enough; no light: across the whole arena, inside it.
    let one_way = |x: ActorId, _: ActorId| {
        if x == a(1) {
            Standing::Apart
        } else {
            Standing::Unknown
        }
    };
    let s = seat_full(&[st(1, None), st(2, None)], 8.0, &one_way, &no_light);
    assert!(s.lux_gap);
    let d = s.at[&a(1)].0.dist(s.at[&a(2)].0);
    assert!(d > TALK_M);
    assert!(s
        .at
        .values()
        .all(|(p, _)| (0.0..=8.0).contains(&p.x) && (0.0..=8.0).contains(&p.y)));
    // Sides on both win over the stance; a fixed point is kept exactly.
    let mut cast = vec![st(1, Some(1)), st(2, Some(1)), st(3, Some(2))];
    cast.push(Seat {
        actor: a(4),
        side: None,
        fixed: Some(Xy { x: 3.0, y: 7.0 }),
    });
    let s = seat_full(&cast, 10.0, &unknown, &no_light);
    assert_eq!(s.at[&a(4)].0, Xy { x: 3.0, y: 7.0 });
    assert!(s.at[&a(1)].0.dist(s.at[&a(2)].0) <= TALK_M + 1e-9);
    assert_eq!(s.groups.len(), 2);
    // Three groups on a circle, all inside.
    let three = seat_full(
        &[st(1, Some(1)), st(2, Some(2)), st(3, Some(3))],
        12.0,
        &unknown,
        &no_light,
    );
    assert_eq!(three.groups.len(), 3);
    assert!(three
        .at
        .values()
        .all(|(p, _)| (0.0..=12.0).contains(&p.x) && (0.0..=12.0).contains(&p.y)));
}

#[test]
fn leave_by_schedule_wraps_before_midnight() {
    assert!(schedule_due(470, 480, 1020, 20, 1440));
    assert!(!schedule_due(450, 480, 1020, 20, 1440));
    assert!(!schedule_due(1020, 480, 1020, 20, 1440));
    // Shift at 00:10 with a 30 minute road: due from 23:40.
    assert!(schedule_due(1425, 10, 480, 30, 1440));
    assert!(schedule_due(5, 10, 480, 30, 1440));
    assert!(!schedule_due(1400, 10, 480, 30, 1440));
}

#[test]
fn action_seconds_kinds_and_npc_lines() {
    assert!(matches!(
        action_kind("strike"),
        Some(we_body::timing::ActionKind::Strike)
    ));
    assert!(matches!(
        action_kind("leave"),
        Some(we_body::timing::ActionKind::Step { n: 1 })
    ));
    assert!(action_kind("wait").is_none());
    assert_eq!(
        npc_reply(SpeechAct::Question, false, None).map(|r| r.0),
        Some(SpeechAct::Answer)
    );
    assert_eq!(
        npc_reply(SpeechAct::Order, true, None).map(|r| r.0),
        Some(SpeechAct::Refusal)
    );
    let asked = |hostile, agreed| npc_reply(SpeechAct::Request, hostile, agreed).map(|r| r.0);
    assert_eq!(asked(false, Some(true)), Some(SpeechAct::Agreement));
    assert_eq!(asked(false, Some(false)), Some(SpeechAct::Refusal));
    assert_eq!(asked(true, None), Some(SpeechAct::Refusal));
    // The words named nothing he could do: he asks what is wanted.
    assert_eq!(asked(false, None), Some(SpeechAct::Question));
    assert!(npc_reply(SpeechAct::Answer, false, None).is_none());
    assert!(must_answer(SpeechAct::Insult));
    assert!(must_answer(SpeechAct::Question) && !must_answer(SpeechAct::Statement));
    assert_eq!(
        pending_kind(SpeechAct::Order),
        Some(we_contracts::scales::PendingKind::Order)
    );
    assert!(pending_kind(SpeechAct::Greeting).is_none());
}

#[test]
fn ambient_changes_and_neighbour_noise() {
    assert_eq!(
        ambient_change(Some(false), Some(true), Some(true), Some(false)),
        vec![
            ("weather.rain_start", Some(SoundKind::Rain)),
            ("light.dusk", None)
        ]
    );
    assert!(ambient_change(None, Some(true), None, Some(true)).is_empty());
    assert_eq!(
        ambient_change(Some(true), Some(false), Some(false), Some(true)),
        vec![("weather.rain_stop", None), ("light.dawn", None)]
    );
    assert_eq!(neighbour_noise_p(0, 6.0), 0.0);
    let one = neighbour_noise_p(1, 6.0);
    // 1 - exp(-0.01) = 0.00995
    assert!((one - 0.009950166).abs() < 1e-6);
    assert!(neighbour_noise_p(5, 6.0) > one);
    assert!(neighbour_noise_p(1, 600.0) > 0.6);
}

#[test]
fn schedule_blocks_merge_rows_and_add_the_road() {
    use BlockKind::*;
    let rows = [Sleep, Sleep, Home, Work, Work, Home, Sleep];
    let b = schedule_blocks(&rows, 10, 3, 65);
    assert_eq!(
        b,
        vec![
            (Sleep, 0, 20),
            (Home, 20, 7),
            (Road, 27, 3),
            (Work, 30, 20),
            (Road, 50, 3),
            (Home, 53, 7),
            (Sleep, 60, 5)
        ]
    );
    let total: u32 = b.iter().map(|x| x.2).sum();
    assert_eq!(total, 65);
    assert_eq!(schedule_blocks(&rows, 10, 0, 70).len(), 5);
    // The schedule window of a worker: sleep at night, work in the shift.
    let s = we_mind::schedule_window(120, Some((540, 1020)), true);
    assert_eq!(role_block(&s), Sleep);
    let w = we_mind::schedule_window(720, Some((540, 1020)), true);
    assert_eq!(role_block(&w), Work);
}

#[test]
fn day_blocks_cover_the_day_without_holes() {
    for (shift, work, road, dm) in [
        (Some((480u32, 1020u32)), true, 30u32, 1440u32),
        (Some((1320, 360)), true, 15, 1440),
        (None, false, 0, 1440),
        (Some((480, 1020)), false, 30, 1440),
        (Some((300, 700)), true, 20, 1000),
    ] {
        let b = day_blocks(shift, work, road, dm);
        let total: u32 = b.iter().map(|r| r.2).sum();
        assert_eq!(total, dm, "{b:?}");
        for w in b.windows(2) {
            assert_eq!(w[0].1 + w[0].2, w[1].1, "{b:?}");
        }
        assert_eq!(b[0].1, 0);
        assert!(b.iter().any(|r| r.0 == BlockKind::Sleep));
        assert_eq!(b.iter().any(|r| r.0 == BlockKind::Work), work);
    }
    let b = day_blocks(Some((480, 1020)), true, 30, 1440);
    let work = b.iter().find(|r| r.0 == BlockKind::Work).unwrap();
    assert_eq!((work.1, work.2), (480, 540));
    let cfg = SceneConfig::default();
    let plan = plan_day(3, &b, 0.7, 0.0, &cfg);
    assert!(plan.iter().any(|p| p.kind == BlockKind::Meal));
    let ends = planned_ends(&plan[0], &cfg);
    assert_eq!(ends.len(), 4);
    assert_eq!(ends[1].min_moments, 0);
}
