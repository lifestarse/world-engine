//! Tests of fear from hazards, fires and wounds, and of where and when frightened people run.

use super::*;

/// spec-mind-perc:F4: the whole chain from the event to the flight, driven by the world clock alone.
/// People who are busy until after midnight (most of them asleep until morning) are in the shop next
/// door two minutes before it, put there because the evening's household verbs lead everybody home. Then
/// a quake strikes at its own minute, the last one of the day, brings down half of the houses
/// and meets them in the shop (DECISIONS 63, 65). The survivors meet the s06 fear save. Who is frightened past the flee threshold and still has a home
/// breaks off the current action, also a sleep, and runs there at that same minute, before the night's
/// sleep and before the thirst of the hours since supper (`f4_a_panic_comes_before_every_need`). The
/// bodies have ended their sleep on their own clock by then: `f4_a_panic_wakes_a_sleeping_body` covers
/// the body that has not. Who lost the home does not run into its ruins, and the rest keep the fear
/// of the threat itself (5 in a standing shop, 10 in a collapsed one) and do not run. Nothing
/// touches the plans or the needs by hand after the hazard.
#[test]
pub(super) fn f4_a_person_caught_in_a_quake_flees_home() {
    use we_hazards::local::{burning_at, HazardEvent, HazardKind};
    let (mut fled, mut kept_calm, mut broke_sleep, mut homeless) = (0, 0, 0, 0);
    for seed in 40..100 {
        let (mut st, mut or) = stormy_world(seed);
        let residents = st.residents(site_a());
        let (street, shop) = (PlaceId(80), PlaceId(81));
        let indoors: Vec<PlaceId> = (0..residents.len() as u64)
            .map(|i| PlaceId(900 + i))
            .chain([shop])
            .collect();
        or.roads = Some(Arc::new(one_street(&st, site_a(), street, &indoors)));
        for (i, pid) in residents.iter().enumerate() {
            st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
            place(&mut st, &or, *pid, PlaceId(900 + i as u64));
        }
        let d0 = first_day(&st, site_a());
        let day_min = i64::from(st.sites.get(site_a()).expect("site").day_min());
        {
            let s = st.sites.get_mut(site_a()).expect("site");
            // wattle houses: the class that takes the collapse share of the event itself
            s.tech = we_contracts::genesis::TechTier::Neolithic;
            s.hazards.events.push(HazardEvent {
                id: "quake.test".into(),
                day: d0,
                minute: day_min - 1,
                dur_min: 1,
                near: true,
                start: d0 * day_min + day_min - 1,
                data: HazardKind::Quake {
                    mw: 7.0,
                    dist_km: 10.0,
                    mmi: 7.5,
                    collapse: 0.5,
                    main: true,
                    level: 2,
                },
            });
        }
        // The minute of the quake.
        let at = day_end(&st, site_a(), d0).saturating_add(we_core::time::Span::minutes(-1));
        let pm = at.minute().0;
        let minute = |n: i64| at.saturating_add(we_core::time::Span::minutes(n));
        let mut ev =
            crate::daily::advance(&mut st, &or, &mut NoExecutor, minute(-1)).expect("advance");
        // who would decide again by the end of the test anyway is left out
        let busy: Vec<PersonId> = residents
            .into_iter()
            .filter(|pid| {
                st.people
                    .get(*pid)
                    .is_some_and(|p| p.core.alive && p.plan.busy_until > pm + 1)
            })
            .collect();
        for pid in &busy {
            place(&mut st, &or, *pid, shop);
        }
        ev.extend(
            crate::daily::advance(&mut st, &or, &mut NoExecutor, minute(1)).expect("advance"),
        );
        let limit = or.mind.morale.flee_threshold;
        let flights = |me: PersonId| -> Vec<Instant> {
            ev.iter()
                .filter_map(|e| match e {
                    SimEvent::Action {
                        actor,
                        verb,
                        done: true,
                        start,
                        ..
                    } if *actor == ActorId::Person(me) && verb.as_str() == "flee" => Some(*start),
                    _ => None,
                })
                .collect()
        };
        // asleep at the quake: the sleep began before it and was to end after it
        let slept = |me: PersonId| {
            ev.iter().any(|e| matches!(e, SimEvent::Action { actor, verb, done: true, start, end, .. } if *actor == ActorId::Person(me) && verb.as_str() == "sleep" && *start < at && *end > at))
        };
        for me in busy {
            let p = st.people.get(me).expect("p");
            if !p.core.alive {
                continue;
            }
            let here = st.whereabouts.bound_for(ActorId::Person(me));
            let ledger = &st.sites.get(site_a()).expect("site").hazards;
            let home = p.ext.home.expect("home");
            let standing = p.ext.displaced.is_none()
                && !burning_at(ledger, home, (d0 + 1) * day_min - 1)
                && ledger
                    .damage
                    .get(&home)
                    .is_none_or(|d| d.level < we_hazards::local::DISPLACE_LEVEL);
            let scared = p.mind.fear.at(pm, &or.mind.morale) >= limit;
            if scared && standing {
                assert_eq!(
                    flights(me),
                    vec![at],
                    "seed {seed} {me:?} flees at the minute of the fear: {ev:?}"
                );
                assert_eq!(here, Some(home), "seed {seed} {me:?}");
                fled += 1;
                broke_sleep += usize::from(slept(me));
            } else if scared {
                assert_ne!(here, Some(home), "seed {seed} {me:?} ran into a lost home");
                homeless += 1;
            } else {
                assert_eq!(
                    flights(me),
                    Vec::<Instant>::new(),
                    "seed {seed} {me:?} ran without panic"
                );
                // Only a wound that wakes him and a cry for help he heard (`care::cry` keeps the minute he learned of it) break
                // off what he is at: he decides anew and may leave. It came after the quake and before he went. A talk in the shop takes him
                // nowhere: the hurt who cries there wakes him, runs home and cries again, and he left when he walked after her.
                let left = ev.iter().find_map(|e| match e {
                    SimEvent::Action {
                        actor,
                        target: Some(we_contracts::actions::TargetRef::Place(to)),
                        done: true,
                        start,
                        ..
                    } if *actor == ActorId::Person(me) && *start >= at && Some(*to) == here => {
                        Some(start.minute().0)
                    }
                    _ => None,
                });
                let heard = p.mind.alarm.since;
                let called = left.is_some_and(|m| (pm..=m).contains(&heard));
                let woken = slept(me) && p.body.as_ref().is_some_and(|b| !b.wounds.is_empty());
                assert!(
                    called || woken || here == Some(shop),
                    "seed {seed} {me:?} {here:?}, heard at {heard}, left at {left:?}"
                );
                kept_calm += usize::from(here == Some(shop));
            }
        }
    }
    assert!(
        fled > 0 && kept_calm > fled,
        "{fled} fled, {kept_calm} kept calm"
    );
    assert!(
        broke_sleep > 0,
        "the panic broke off somebody's sleep action ({fled} fled)"
    );
    assert!(homeless > 0, "somebody panicked in a house that fell");
}

/// spec-mind-perc:F4 (s07 8.5): a panic wakes the body too, not only the plan. Two people sleep in
/// the street on their body's own clock when the fear comes: the one the NPC loop drives wakes, and so does
/// the player's person, who is asked what to do; both sleep on when fear has no role in the agency.
#[test]
pub(super) fn f4_a_panic_wakes_a_sleeping_body() {
    for fear_role in [true, false] {
        let mut or = oracles(false);
        or.mind.agency.fear_role = fear_role;
        let (mut st, ids) = world(69, &or);
        let (npc, player) = (ids[0], ids[2]);
        st.set_control(
            player,
            ControlKind::External(we_contracts::keys::ControllerId(1)),
        )
        .expect("control");
        let at = st.now;
        for (pid, home) in [(npc, PlaceId(900)), (player, PlaceId(901))] {
            place(&mut st, &or, pid, PlaceId(80));
            let ctx = st.step_ctx(pid, at);
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(home);
            p.plan.busy_until = at.minute().0 + 600;
            let b = p.body.as_mut().expect("body");
            b.fall_asleep(Some(600.0), None, &ctx, &mut Vec::new());
            assert!(b.asleep(), "{pid:?} sleeps before the fear");
        }
        crate::hazards::frighten(&mut st, &or, at, "test", [(npc, 100.0), (player, 100.0)]);
        for pid in [npc, player] {
            assert!(
                st.people
                    .get(pid)
                    .expect("p")
                    .mind
                    .fear
                    .at(at.minute().0, &or.mind.morale)
                    >= or.mind.morale.flee_threshold,
                "{pid:?} panics"
            );
            assert!(
                action::flee_target(&st, &or, pid, at).is_some(),
                "{pid:?} has a home to run to"
            );
        }
        let asleep = |pid: PersonId| {
            st.people
                .get(pid)
                .expect("p")
                .body
                .as_ref()
                .expect("body")
                .asleep()
        };
        assert_eq!(asleep(npc), !fear_role, "fear_role={fear_role}: the NPC");
        assert_eq!(
            asleep(player),
            !fear_role,
            "fear_role={fear_role}: the player's person"
        );
    }
}

/// Who is asked in the midst of his sleep sleeps on to its end; only such a fear as he runs from wakes him, and then he runs.
#[test]
pub(super) fn who_is_asked_in_his_sleep_sleeps_on_unless_he_is_in_panic() {
    let or = oracles(false);
    for fear in [0.0, 90.0] {
        let (mut st, ids) = world(69, &or);
        let (me, now) = (ids[0], st.now);
        place(&mut st, &or, me, PlaceId(80));
        let ctx = st.step_ctx(me, now);
        let m = now.minute().0;
        let p = st.people.get_mut(me).expect("p");
        p.ext.home = Some(PlaceId(900));
        p.ext.woke = m + 300;
        p.mind.fear = we_mind::mind::morale::FearAnchor { m, v: fear };
        let b = p.body.as_mut().expect("body");
        b.fall_asleep(Some(300.0), None, &ctx, &mut Vec::new());
        let old = std::mem::replace(&mut p.plan.busy_until, m);
        st.schedule_wake(me, Some(old));
        let (_, ev) = crate::agents::run_npcs(&mut st, &or, &mut NoExecutor, now, 50);
        let fled = ev.iter().any(|e| {
            matches!(e, SimEvent::Action { actor, verb, done: true, .. }
                if *actor == ActorId::Person(me) && verb.as_str() == action::FLEE)
        });
        let busy = st.people.get(me).expect("p").plan.busy_until;
        assert_eq!(fled, fear > 0.0, "{ev:?}");
        assert_eq!(
            busy == m + 300,
            fear == 0.0,
            "busy until {busy}, asked at {m}"
        );
    }
}

/// spec-mind-perc:F4 (s07 8.5): flight comes before every need. People stand in the street with no
/// drink, food, sleep, wash or talk for a day, so each of these needs is at its cap. Fear at the flee
/// threshold or at the panic floor (90) sends each of them home at that minute; just under the
/// threshold nobody runs and the needs decide.
#[test]
pub(super) fn f4_a_panic_comes_before_every_need() {
    use we_mind::agency::choose::{urgency, LIMIT_DRINK, LIMIT_EAT, LIMIT_SLEEP};
    let or = oracles(false);
    let limit = or.mind.morale.flee_threshold;
    for (fear, runs) in [(limit - 1.0, false), (limit, true), (90.0, true)] {
        for seed in 40..50 {
            let (mut st, _) = world(seed, &or);
            let now = st.now;
            let m = now.minute().0;
            let residents = st.residents(site_a());
            let home = |i: usize| PlaceId(900 + i as u64);
            for (i, pid) in residents.iter().enumerate() {
                place(&mut st, &or, *pid, PlaceId(80));
                let p = st.people.get_mut(*pid).expect("p");
                p.ext.home = Some(home(i));
                let long_ago = m - 1440;
                (
                    p.ext.last_drink,
                    p.ext.last_meal,
                    p.ext.woke,
                    p.ext.last_wash,
                    p.ext.last_talk,
                ) = (long_ago, long_ago, long_ago, long_ago, long_ago);
                we_mind::effects::raise_fear(&mut p.mind, *pid, m, fear, &or.mind);
                let old = std::mem::replace(&mut p.plan.busy_until, m);
                st.schedule_wake(*pid, Some(old));
            }
            for pid in &residents {
                let v = crate::agents::agent_view(&st, &or, &residents, *pid, m);
                assert_eq!(
                    (
                        urgency(v.drink_min, LIMIT_DRINK),
                        urgency(v.food_min, LIMIT_EAT),
                        urgency(v.awake_min, LIMIT_SLEEP)
                    ),
                    (1000, 1000, 1000),
                    "seed {seed} {pid:?}"
                );
            }
            let ev =
                crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
            for (i, me) in residents.iter().enumerate() {
                let ran: Vec<Instant> = ev
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action {
                            actor,
                            verb,
                            done: true,
                            start,
                            ..
                        } if *actor == ActorId::Person(*me) && verb.as_str() == "flee" => {
                            Some(*start)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    ran,
                    if runs { vec![now] } else { Vec::new() },
                    "fear {fear} seed {seed} {me:?}: {ev:?}"
                );
                if runs {
                    assert_eq!(
                        st.whereabouts.bound_for(ActorId::Person(*me)),
                        Some(home(i)),
                        "fear {fear} seed {seed} {me:?}"
                    );
                }
            }
        }
    }
}

/// The place graph of a one-street settlement for the road oracle, as the world facade derives it:
/// every place of `indoors` hangs on the outdoor `street` by a door.
pub(super) fn one_street(
    st: &WorldState,
    site: SiteId,
    street: PlaceId,
    indoors: &[PlaceId],
) -> GraphRoads {
    use we_contracts::scales::LinkKind;
    use we_contracts::space::Link;
    let mut places = vec![spot(street, PlaceKind::Street, Light::Outdoor)];
    places.extend(
        indoors
            .iter()
            .map(|p| spot(*p, PlaceKind::Room, Light::Indoor)),
    );
    let links = indoors
        .iter()
        .map(|p| Link {
            a: street,
            b: *p,
            kind: LinkKind::Door,
            length_m: Some(10.0),
            door_id: None,
        })
        .collect();
    let graph = PlaceGraph {
        seed: st.seed,
        settlement: site,
        places,
        links,
        doors: Vec::new(),
        home: None,
        work: None,
    };
    GraphRoads {
        graphs: [(site, graph)].into_iter().collect(),
        opts: Default::default(),
    }
}

/// spec-mind-perc:F4: the people a hazard catches are at home, most of them asleep, and the home
/// itself is the danger. A quake at ten in the morning ruins every home, or a household fire burns them.
/// Who panics runs out into the street at that same minute, also from the shop next door and never into
/// the lost home; who does not panic stays. A fire kills so few of those it meets (`HOME_FIRE_DEATH_P`) that its
/// risk is under the d100 resolution: nobody panics, and nobody runs. Only the household fire is
/// started by hand, right after the day (its daily chance needs a planet model); the clock, the plans
/// and the needs are the world loop's own.
#[test]
pub(super) fn f4_a_panic_in_a_lost_home_runs_into_the_street() {
    use we_hazards::local::{HazardEvent, HazardKind};
    for fire in [false, true] {
        let (mut fled_home, mut fled_shop, mut kept_calm) = (0, 0, 0);
        for seed in 40..100 {
            let (mut st, mut or) = stormy_world(seed);
            let residents = st.residents(site_a());
            let (street, shop) = (PlaceId(80), PlaceId(81));
            let homes: Vec<PlaceId> = (0..residents.len() as u64)
                .map(|i| PlaceId(900 + i))
                .collect();
            for (pid, home) in residents.iter().zip(&homes) {
                st.people.get_mut(*pid).expect("p").ext.home = Some(*home);
                place(&mut st, &or, *pid, *home);
            }
            let indoors: Vec<PlaceId> = homes.iter().copied().chain([shop]).collect();
            or.roads = Some(Arc::new(one_street(&st, site_a(), street, &indoors)));
            let d0 = first_day(&st, site_a());
            // The minute of the danger: that of the quake, or the end of the day whose fires break out.
            let at = if fire {
                day_end(&st, site_a(), d0)
            } else {
                day_end(&st, site_a(), d0 - 1).saturating_add(we_core::time::Span::minutes(600))
            };
            if !fire {
                let s = st.sites.get_mut(site_a()).expect("site");
                let start = d0 * i64::from(s.day_min()) + 600;
                s.hazards.events.push(HazardEvent {
                    id: "quake.test".into(),
                    day: d0,
                    minute: 600,
                    dur_min: 1,
                    near: true,
                    start,
                    data: HazardKind::Quake {
                        mw: 7.5,
                        dist_km: 5.0,
                        mmi: 10.0,
                        collapse: 1.0,
                        main: true,
                        level: 4,
                    },
                });
            }
            // the household verbs lead home, so the visit to the shop is of the last minute
            crate::daily::advance(
                &mut st,
                &or,
                &mut NoExecutor,
                at.saturating_add(we_core::time::Span::minutes(-1)),
            )
            .expect("advance");
            place(&mut st, &or, residents[0], shop);
            // Who stands in the open when it strikes has nowhere to run.
            let open: Vec<PersonId> = residents
                .iter()
                .copied()
                .filter(|p| st.whereabouts.bound_for(ActorId::Person(*p)) == Some(street))
                .collect();
            crate::daily::advance(&mut st, &or, &mut NoExecutor, at).expect("advance");
            if fire {
                crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(d0), at, 1.0);
            }
            let scared: Vec<PersonId> = residents
                .iter()
                .copied()
                .filter(|p| {
                    st.people.get(*p).is_some_and(|p| {
                        p.core.alive
                            && p.mind.fear.at(at.minute().0, &or.mind.morale)
                                >= or.mind.morale.flee_threshold
                    })
                })
                .collect();
            let night =
                crate::daily::advance_minutes(&mut st, &or, &mut NoExecutor, 1).expect("advance");
            for (i, me) in residents.iter().enumerate().filter(|(_, p)| {
                !open.contains(*p) && st.people.get(**p).is_some_and(|p| p.core.alive)
            }) {
                let ran: Vec<Instant> = night
                    .iter()
                    .filter_map(|e| match e {
                        SimEvent::Action {
                            actor,
                            verb,
                            done: true,
                            start,
                            ..
                        } if *actor == ActorId::Person(*me) && verb.as_str() == "flee" => {
                            Some(*start)
                        }
                        _ => None,
                    })
                    .collect();
                if !scared.contains(me) {
                    assert_eq!(
                        ran,
                        Vec::<Instant>::new(),
                        "fire={fire} seed {seed} {me:?} ran without panic"
                    );
                    kept_calm += 1;
                    continue;
                }
                assert_eq!(
                    ran,
                    vec![at],
                    "fire={fire} seed {seed} {me:?} runs at the minute of the fear: {night:?}"
                );
                assert_eq!(
                    st.whereabouts.bound_for(ActorId::Person(*me)),
                    Some(street),
                    "fire={fire} seed {seed} {me:?}"
                );
                if i == 0 {
                    fled_shop += 1;
                } else {
                    fled_home += 1;
                }
            }
        }
        assert!(kept_calm > 0, "fire={fire}: nobody kept calm");
        assert_eq!((fled_home > 0, fled_shop > 0), (!fire, !fire), "fire={fire}: {fled_home} ran from their homes, {fled_shop} from the shop, {kept_calm} kept calm");
    }
}

/// spec-mind-perc:F4: a wound frightens by itself, without any `Threat` of the event: the stored
/// fear is the s06 3.18 threat level of the body row this wound became (not of an older, graver
/// one), or the panic floor (90) of a failed fear save. A severity-0 wound makes no row and no fear.
#[test]
pub(super) fn f4_a_wound_alone_frightens_by_its_threat_level() {
    use we_body::arousal::{threat_level, ThreatKind};
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    use we_hazards::local::WorldEffect;
    use we_mind::events::MindEvent;
    let or = oracles(false);
    // Everybody at the site already has an old wound that bleeds far more, then gets `new`.
    let hurt = |new: WoundSpec| -> (WorldState, Vec<PersonId>, Vec<SimEvent>) {
        let (mut st, _) = world(45, &or);
        let (at, day) = (st.now, LocalDay(first_day(&st, site_a())));
        let ids = st.residents(site_a());
        let old = WoundSpec {
            id: None,
            part: Some(BodyPart::RightLeg),
            kind: WoundKind::Cut,
            severity: 3,
            bleed_ml_min: 300.0,
            dirty_water: false,
        };
        for pid in &ids {
            assert!(crate::daily::wound_body(
                st.people
                    .get_mut(*pid)
                    .expect("p")
                    .body
                    .as_mut()
                    .expect("body"),
                &old
            ));
        }
        let fx: Vec<WorldEffect> = ids
            .iter()
            .map(|pid| WorldEffect::Wound {
                event: "slide.test".into(),
                person: *pid,
                wound: new.clone(),
                fresh: true,
            })
            .collect();
        let ev = crate::hazards::apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
        assert!(
            !ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })),
            "{ev:?}"
        );
        (st, ids, ev)
    };
    let told = |ev: &[SimEvent], who: PersonId| {
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Mind(MindEvent::FearChanged(f)) if f.pid == who))
            .count()
    };
    let crush = WoundSpec {
        id: None,
        part: Some(BodyPart::LeftLeg),
        kind: WoundKind::Crush,
        severity: 4,
        bleed_ml_min: 10.0,
        dirty_water: false,
    };

    let (st, ids, ev) = hurt(crush.clone());
    let mut by_threat = 0;
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        let b = p.body.as_ref().expect("body");
        assert_eq!(b.wounds.len(), 2, "{pid:?}");
        let level = |i: usize| {
            we_mind::mind::morale::round3(threat_level(
                &ThreatKind::Strike(&b.wounds[i]),
                &b.phys,
                b.blood_volume_l(),
                &or.body,
            ))
        };
        let (graver, want) = (level(0), level(1));
        assert!(
            0.0 < want && want < 90.0 && want < graver,
            "{pid:?}: the new wound {want}, the old one {graver}"
        );
        let fear = p.mind.fear.at(st.now.minute().0, &or.mind.morale);
        assert!(
            fear == want || fear == 90.0,
            "{pid:?}: fear {fear}, want {want} or a panic"
        );
        assert_eq!(told(&ev, *pid), 1, "{pid:?}");
        by_threat += usize::from(fear == want);
    }
    assert!(
        by_threat > 0,
        "somebody keeps their head and the fear of the wound itself"
    );

    let (st, ids, ev) = hurt(WoundSpec {
        severity: 0,
        bleed_ml_min: 0.0,
        ..crush
    });
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        assert_eq!(
            p.body.as_ref().expect("body").wounds.len(),
            1,
            "{pid:?}: no row for a severity-0 wound"
        );
        assert_eq!(
            p.mind.fear.at(st.now.minute().0, &or.mind.morale),
            0.0,
            "{pid:?}"
        );
        assert_eq!(told(&ev, *pid), 0, "{pid:?}");
    }
}

/// spec-mind-perc:F4: the threat level of a wound is what it bleeds. One that does not bleed makes
/// its row in the body but no fear, no save and no fear event.
#[test]
pub(super) fn f4_a_wound_that_does_not_bleed_brings_no_fear() {
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::WoundKind;
    use we_core::scale::BodyPart;
    use we_hazards::local::WorldEffect;
    use we_mind::events::MindEvent;
    let or = oracles(false);
    let (mut st, _) = world(45, &or);
    let (at, day) = (st.now, LocalDay(first_day(&st, site_a())));
    let ids = st.residents(site_a());
    let bruise = WoundSpec {
        id: None,
        part: Some(BodyPart::LeftLeg),
        kind: WoundKind::Blunt,
        severity: 2,
        bleed_ml_min: 0.0,
        dirty_water: false,
    };
    let fx: Vec<WorldEffect> = ids
        .iter()
        .map(|pid| WorldEffect::Wound {
            event: "quake.test".into(),
            person: *pid,
            wound: bruise.clone(),
            fresh: true,
        })
        .collect();
    let ev = crate::hazards::apply_world_effects(&mut st, &or, site_a(), day, at, &fx);
    assert!(!ids.is_empty());
    for pid in &ids {
        let p = st.people.get(*pid).expect("p");
        assert_eq!(p.body.as_ref().expect("body").wounds.len(), 1, "{pid:?}");
        assert_eq!(
            p.mind.fear.at(at.minute().0, &or.mind.morale),
            0.0,
            "{pid:?}"
        );
    }
    assert!(
        !ev.iter()
            .any(|e| matches!(e, SimEvent::Mind(MindEvent::FearChanged(_)))),
        "{ev:?}"
    );
}

/// spec-mind-perc:F4: who runs from a lost home runs to the nearest dry place in the open: not into
/// the water next door, not on from the open, and nowhere from a place without a way out.
#[test]
pub(super) fn f4_the_nearest_outdoor_place_is_dry_and_in_the_open() {
    use crate::oracles::RoadOracle;
    use we_contracts::scales::{LinkKind, PlaceMedium};
    use we_contracts::space::Link;
    let (st, ids) = world(45, &oracles(false));
    let (street, home, pond, field, cellar) = (
        PlaceId(80),
        PlaceId(900),
        PlaceId(81),
        PlaceId(82),
        PlaceId(901),
    );
    let mut roads = one_street(&st, site_a(), street, &[home]);
    let g = roads.graphs.get_mut(&site_a()).expect("graph");
    let open = g.places[0].clone();
    let room = g.places[1].clone();
    g.places.push(Place {
        id: pond,
        medium: PlaceMedium::Water,
        ..open.clone()
    });
    g.places.push(Place { id: field, ..open });
    g.places.push(Place { id: cellar, ..room });
    let link = |a: PlaceId, b: PlaceId, m: f64| Link {
        a,
        b,
        kind: LinkKind::Door,
        length_m: Some(m),
        door_id: None,
    };
    g.links.push(link(home, pond, 1.0));
    g.links.push(link(home, field, 200.0));
    let to = |from: PlaceId| roads.nearest_outdoor(ids[0], site_a(), from);
    assert_eq!(
        to(home),
        Some(street),
        "10 m to the street, 200 m to the field, 1 m into the pond"
    );
    assert_eq!(to(street), None, "in the open already");
    assert_eq!(to(pond), None, "outdoors, if wet");
    assert_eq!(to(cellar), None, "no way out");
    assert_eq!(to(PlaceId(7)), None, "not a place of the site");
    assert_eq!(
        roads.nearest_outdoor(ids[0], site_b(), home),
        None,
        "no graph of the site"
    );
}

/// spec-mind-perc:F4: a risk under the d100 resolution (`MIN_ROLLED_RISK`) is stored as it is and
/// never becomes a panic; at the limit the fear save is rolled and some people do panic.
#[test]
pub(super) fn f4_a_risk_under_the_d100_resolution_is_stored_but_not_rolled() {
    let or = oracles(false);
    let (mut st, ids) = world(44, &or);
    let at = st.now;
    let now = at.minute().0;
    // the same 200 save keys for every person at both intensities
    let mut fears = |x: f64| -> Vec<f64> {
        let mut v = Vec::new();
        for k in 0..200 {
            for who in &ids {
                st.people.get_mut(*who).expect("p").mind.fear =
                    we_mind::mind::morale::FearAnchor { m: now, v: 0.0 };
            }
            crate::hazards::frighten(
                &mut st,
                &or,
                at,
                &format!("risk{k}"),
                ids.iter().map(|who| (*who, x)),
            );
            v.extend(ids.iter().map(|who| {
                st.people
                    .get(*who)
                    .expect("p")
                    .mind
                    .fear
                    .at(now, &or.mind.morale)
            }));
        }
        v
    };
    let limit = 100.0 * we_checks::saves::MIN_ROLLED_RISK;
    let under = limit - 0.001;
    let calm = fears(under);
    assert!(calm.iter().all(|f| (f - under).abs() < 1e-9), "{calm:?}");
    let rolled = fears(limit);
    assert!(
        rolled
            .iter()
            .all(|f| (f - limit).abs() < 1e-9 || *f == 90.0),
        "{rolled:?}"
    );
    assert!(
        rolled.contains(&90.0) && rolled.iter().any(|f| *f < 90.0),
        "some panic, some do not"
    );
}

/// spec-mind-perc:F4: a household fire frightens the residents who get out, at its own minute, by the death
/// risk of the fire. That risk is under the d100 resolution, so nobody rolls a save and nobody panics.
#[test]
pub(super) fn f4_a_household_fire_frightens_its_survivors() {
    let or = oracles(false);
    let (mut st, _) = world(43, &or);
    for (i, pid) in st.residents(site_a()).into_iter().enumerate() {
        st.people.get_mut(pid).expect("p").ext.home = Some(PlaceId(900 + i as u64));
        place(&mut st, &or, pid, PlaceId(900 + i as u64));
    }
    st.sites.get_mut(site_a()).expect("site").hazard_site =
        Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    let d = first_day(&st, site_a());
    let at = day_end(&st, site_a(), d);
    let ev = crate::wide::house_fires(&mut st, &or, site_a(), LocalDay(d), at, 1.0);
    let burnt: Vec<(PersonId, f64)> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) => Some((f.pid, f.fear)),
            _ => None,
        })
        .collect();
    let risk = we_mind::mind::morale::round3(100.0 * we_hazards::local::HOME_FIRE_DEATH_P);
    assert!(risk < 100.0 * we_checks::saves::MIN_ROLLED_RISK);
    assert!(
        !burnt.is_empty() && burnt.iter().all(|(_, f)| *f == risk),
        "{burnt:?}, want {risk}"
    );
    // Site B stands: nobody there heard of it.
    assert!(
        burnt
            .iter()
            .all(|(p, _)| st.people.get(*p).is_some_and(|p| p.core.site == site_a())),
        "{burnt:?}"
    );
    assert!(
        st.people
            .iter()
            .filter(|(_, p)| p.core.site == site_b())
            .all(|(_, p)| p.mind.fear.at(at.minute().0, &or.mind.morale) == 0.0),
        "the other town did not burn"
    );
}
