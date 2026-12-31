//! Tests of hazards in a scene: the site clock, harm, stored fear, thunder, wildfire, building class and gaps.

use super::*;
use crate::fixtures::{add, begin, pid, room, scene, start, world, SEED};
use we_core::id::{CellId, PlaceId, SiteId};
use we_core::time::{Instant, MINUTES_PER_YEAR};
use we_sim::state::SiteState;
use we_sim::WorldState;

/// spec-body-env:SPEC5-02: the ledger is on the site's local-day scale, so a scene of a world
/// that starts in year 1200, at a site far from longitude 0, must be converted before it asks
/// what burns or starts now.
#[test]
fn the_scene_reads_the_ledger_on_the_local_clock_of_the_site() {
    let site = SiteId {
        cell: CellId(0),
        nth: 0,
    };
    let origin = 1200 * MINUTES_PER_YEAR;
    // the scene opens 3 days and 10 h (4920 min) after the epoch
    let at = Instant::at_minute(origin + 4920);
    // (longitude, day length, ledger minute): the offset is lon / 360 of a day
    for (lon, day_min, now) in [
        (150.0, 1440, 5520),
        (-150.0, 1440, 4320),
        (150.0, 1800, 5670),
    ] {
        let run = |until: i64| {
            let mut st = WorldState::new(SEED, Instant::at_minute(origin));
            st.now = at;
            let mut ss = SiteState::new(site, 45.0, lon, at, day_min);
            let mut s = scene("local_clock");
            s.start = at;
            s.minute = at.minute().0;
            s.site = Some(site);
            add(&mut s, 1, 5.0, 5.0);
            let day = now / i64::from(day_min);
            let data = HazardKind::Quake {
                mw: 6.5,
                dist_km: 20.0,
                mmi: 8.0,
                collapse: 0.0,
                main: true,
                level: 2,
            };
            ss.hazards.events.push(HazardEvent {
                id: "quake.now".to_string(),
                day,
                minute: now - day * i64::from(day_min),
                dur_min: 1,
                near: true,
                start: now,
                data,
            });
            ss.hazards.burning.insert(
                s.place,
                hz::BurningPlace {
                    fuel: we_hazards::physics::sky::Fuel::Timber,
                    moisture_pct: 10.0,
                    day,
                    until,
                },
            );
            st.sites.insert(site, ss);
            let mut link = crate::registry::LinkWorldData::default();
            begin(&mut s, &mut st, &mut link);
            assert_eq!(window(&s), (now, now + 1), "lon {lon}, day {day_min}");
            let w = LinkWorld::new(&mut st, &mut link);
            let world = place_fires(&w, site, window(&s).0).contains_key(&s.place);
            let ledger = |s: &Scene| s.hazards.ledger.clone().unwrap();
            let here = hz::burning_at(&ledger(&s), s.place, window(&s).0);
            let now_on = hz::events_between(&ledger(&s), window(&s).0, window(&s).1).len();
            assert_eq!(now_on, 1, "the quake of this minute is in effect");
            let quakes = harm_step(&mut s)
                .iter()
                .filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. }))
                .count();
            assert_eq!(quakes, 1, "the quake of this minute is announced");
            // the window moves with the scene clock
            s.minute += 61;
            let later = hz::burning_at(&ledger(&s), s.place, window(&s).0);
            (here, world, later)
        };
        assert_eq!(
            run(now + 60),
            (true, true, false),
            "lon {lon}, day {day_min}: burns for another hour"
        );
        assert_eq!(
            run(now - 180),
            (false, false, false),
            "lon {lon}, day {day_min}: out for three hours"
        );
    }
}

const SITE: SiteId = SiteId {
    cell: CellId(0),
    nth: 0,
};

/// A world whose only site has known hazard facts, at longitude 0: the scene of the fixtures
/// starts at ledger minute 0.
fn world_at_site(events: Vec<HazardEvent>) -> (WorldState, crate::registry::LinkWorldData) {
    let (mut st, link) = world();
    let mut ss = SiteState::new(SITE, 45.0, 0.0, start(), 1440);
    ss.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    ss.hazards.events = events;
    st.sites.insert(SITE, ss);
    (st, link)
}

fn now_event(id: &str, data: HazardKind) -> HazardEvent {
    HazardEvent {
        id: id.to_string(),
        day: 0,
        minute: 0,
        dur_min: 1,
        near: true,
        start: 0,
        data,
    }
}

/// The fear events the scene hands to its host: (person, fear).
fn raised(s: &Scene) -> Vec<(PersonId, f64)> {
    s.hazards
        .raised
        .iter()
        .map(|e| match e {
            MindEvent::FearChanged(f) => (f.pid, f.fear),
            other => panic!("not a fear event: {other:?}"),
        })
        .collect()
}

/// The fear of the wounds on an actor's sheet as the daily pass counts it: the s06 threat level of
/// the gravest one.
fn wound_level(s: &Scene, a: ActorId) -> f64 {
    let sheet = &s.actors[&a].sheet;
    let phys = we_fight::kernel::actor_of(sheet).unwrap().body;
    let (v, params) = (
        we_checks::body_ref::blood_volume_l(&phys),
        we_body::params::BodyParams::default(),
    );
    let level = |w: &we_contracts::body::Wound| {
        let row = we_body::types::Wound::new(
            w.id,
            w.part.expect("part"),
            w.kind,
            w.severity,
            w.bleed_ml_min,
            w.since,
        );
        we_mind::mind::morale::round3(we_body::arousal::threat_level(
            &we_body::arousal::ThreatKind::Strike(&row),
            &phys,
            v,
            &params,
        ))
    };
    sheet.wounds.iter().map(level).fold(0.0, f64::max)
}

/// Review pass 3 (spec-mind-perc:F4): a tree that crushes a person frightens by the wound when the
/// wound is graver than the storm, as in the daily pass; who is missed keeps the fear of the storm.
#[test]
fn a_wound_graver_than_its_event_frightens_by_itself() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let (mut crushed, mut missed) = (0, 0);
    for k in 0..200 {
        let storm = HazardKind::Storm {
            gust_ms: 30.0,
            level: 2,
            trees: 0.06,
            cover: 1.0,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("storm.d0.{k}"), storm)]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new(format!("crushed.{k}"), SITE))
            .unwrap()
            .0;
        let mut s = scene(&format!("storm_{k}"));
        s.site = Some(SITE);
        let a = add(&mut s, who.0, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let x = &s.actors[&a];
        let of_storm = we_mind::mind::morale::round3(
            100.0 * (0.06 * 1.0 * hz::crush_lethality(x.height_m(), x.sheet.mass_kg)),
        );
        harm_step(&mut s);
        let want = if s.actors[&a].sheet.wounds.is_empty() {
            missed += 1;
            of_storm
        } else {
            crushed += 1;
            let level = wound_level(&s, a);
            assert!(level > of_storm, "{k}: {level} is graver than the storm");
            level
        };
        assert_eq!(
            s.hazards.frights,
            vec![HazardFright {
                person: who,
                minute: s.minute,
                fear: want,
                panic: s.actors[&a].fear == FearState::Panic
            }],
            "{k}"
        );
        s.actor_mut(a).unwrap().fear = FearState::Steady;
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        assert_eq!(
            st.people.get(who).unwrap().mind.fear.at(s.minute, morale),
            want,
            "{k}"
        );
        assert_eq!(raised(&s), vec![(who, want)], "{k}");
    }
    assert!(
        crushed > 0 && missed > 0,
        "crushed {crushed}, missed {missed}"
    );
}

/// The threat level of a wound needs the body of the sheet: a sheet that gives none is a gap, and
/// the threat of the event still counts.
#[test]
fn a_wound_on_a_sheet_without_a_body_is_a_gap() {
    let storm = HazardKind::Storm {
        gust_ms: 30.0,
        level: 2,
        trees: 1.0,
        cover: 1.0,
    };
    let (mut st, mut link) = world_at_site(vec![now_event("storm.d0.0", storm)]);
    let mut s = scene("no_body");
    s.site = Some(SITE);
    let a = add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    s.actor_mut(a).unwrap().sheet.mass_kg = 0.0;
    let of_storm =
        we_mind::mind::morale::round3(100.0 * hz::crush_lethality(s.actors[&a].height_m(), 0.0));
    harm_step(&mut s);
    assert_eq!(s.actors[&a].sheet.wounds.len(), 1);
    assert!(s.has_gap("hazards.wound_fear"), "{:?}", s.diag);
    assert_eq!(
        s.hazards.frights.iter().map(|f| f.fear).collect::<Vec<_>>(),
        vec![of_storm]
    );
}

/// spec-mind-perc:F4: who survives a collapse in a scene leaves it frightened: the daily pass
/// skips them, so the scene itself has to store the fear.
#[test]
fn a_quake_in_a_scene_leaves_stored_fear() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let (mut calm, mut panicked, mut dead) = (0, 0, 0);
    for k in 0..80 {
        let quake = HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 4,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new(format!("caught.{k}"), SITE))
            .unwrap()
            .0;
        let mut s = room(&format!("caught_{k}"));
        s.site = Some(SITE);
        let a = add(&mut s, who.0, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        harm_step(&mut s);
        if k % 2 == 0 {
            s.actor_mut(a).unwrap().fear = FearState::Panic;
        }
        let (alive, state) = (s.actors[&a].alive, s.actors[&a].fear);
        // the scene goes on for one half-life of fear
        s.minute += 10;
        let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
        HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
        let got = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
        let want = match (alive, state) {
            (false, _) => {
                dead += 1;
                0.0
            }
            (true, FearState::Panic) => {
                panicked += 1;
                90.0
            }
            // a collapsed house: lethality 0.1, or a graver wound (a crushed neck)
            (true, _) => {
                calm += 1;
                wound_level(&s, a).max(10.0)
            }
        };
        assert_eq!(
            got,
            we_mind::mind::morale::calm(want, 10, morale),
            "{k}: alive {alive}, {state:?}"
        );
        assert!(s.hazards.frights.is_empty());
        let told = if alive { vec![(who, got)] } else { vec![] };
        assert_eq!(
            raised(&s),
            told,
            "{k}: the host is told of the fear, as in the daily pass"
        );
    }
    assert!(
        calm > 0 && panicked > 0 && dead > 0,
        "calm {calm}, panicked {panicked}, dead {dead}"
    );
}

/// Review pass 2 (spec-mind-perc:F4): in a moment of 30 min the fear calms from the minute the
/// event struck, not from the start of the moment, so a panic of the last minutes still calls for
/// flight at the end. An event of the same moment that threatens nobody here (a fire in another
/// house) moves nothing.
#[test]
fn a_fright_of_a_long_moment_counts_from_the_strike() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let mut survived = 0;
    for k in 0..40 {
        let quake = HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 4,
        };
        let quake = HazardEvent {
            minute: 25,
            start: 25,
            ..now_event(&format!("quake.d0.{k}"), quake)
        };
        let elsewhere = HazardKind::HouseFire { place: PlaceId(9) };
        let elsewhere = HazardEvent {
            minute: 28,
            start: 28,
            ..now_event(&format!("house_fire.d0.{k}"), elsewhere)
        };
        let (mut st, mut link) = world_at_site(vec![quake, elsewhere]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new(format!("asleep.{k}"), SITE))
            .unwrap()
            .0;
        let mut s = room(&format!("long_{k}"));
        s.site = Some(SITE);
        s.step_s = 1800.0;
        let a = add(&mut s, who.0, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        let opened = s.minute;
        assert_eq!(
            harm_step(&mut s)
                .iter()
                .filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. }))
                .count(),
            1,
            "{k}: only the quake is told here"
        );
        if !s.actors[&a].alive {
            continue;
        }
        survived += 1;
        let rows: Vec<(i64, f64)> = s
            .hazards
            .frights
            .iter()
            .map(|f| (f.minute - opened, f.fear))
            .collect();
        assert_eq!(rows, vec![(25, wound_level(&s, a).max(10.0))], "{k}");
        s.actor_mut(a).unwrap().fear = FearState::Panic;
        s.advance_clock();
        assert_eq!(s.minute, opened + 30);
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        let fear = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
        assert_eq!(fear, we_mind::mind::morale::calm(90.0, 5, morale), "{k}");
        assert!(fear >= morale.flee_threshold, "{k}: {fear}");
    }
    assert!(survived > 0);
}

/// Two strikes of one long moment are two threats, each with its own minute and strength: the
/// later, weaker one does not take over the strength of the first, nor the first its minute.
#[test]
fn two_strikes_of_a_long_moment_keep_their_own_minutes() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let mut survived = 0;
    for k in 0..40 {
        let shock = |start: i64, collapse: f64| {
            let data = HazardKind::Quake {
                mw: 7.0,
                dist_km: 5.0,
                mmi: 7.5,
                collapse,
                main: start == 2,
                level: 2,
            };
            HazardEvent {
                minute: start,
                start,
                ..now_event(&format!("quake.d0.{k}.{start}"), data)
            }
        };
        let (mut st, mut link) = world_at_site(vec![shock(2, 1.0), shock(25, 0.0001)]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new(format!("shaken.{k}"), SITE))
            .unwrap()
            .0;
        let mut s = room(&format!("twice_{k}"));
        s.site = Some(SITE);
        s.step_s = 1800.0;
        let a = add(&mut s, who.0, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        let opened = s.minute;
        harm_step(&mut s);
        if !s.actors[&a].alive {
            continue;
        }
        survived += 1;
        assert_eq!(
            s.hazards.ledger.as_ref().map(|l| l.events.len()),
            Some(2),
            "{k}: the events are kept"
        );
        let rows: Vec<(i64, f64)> = s
            .hazards
            .frights
            .iter()
            .map(|f| (f.minute - opened, f.fear))
            .collect();
        let first = wound_level(&s, a).max(10.0);
        assert_eq!(rows, vec![(2, first), (25, 0.001)], "{k}");
        s.actor_mut(a).unwrap().fear = FearState::Steady;
        s.advance_clock();
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        let fear = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
        assert_eq!(fear, we_mind::mind::morale::calm(first, 28, morale), "{k}");
    }
    assert!(survived > 0);
}

/// Review pass 2 (w2 3.6): what a scene settled for a person is in the world's ledger as soon as
/// they leave, for the daily pass of a midnight before the scene ends; for the others at the end.
#[test]
fn who_leaves_the_scene_takes_the_settled_events_along() {
    let or = we_sim::WorldOracles::bare();
    let id = "tsunami.d0.0";
    let wave = HazardKind::Tsunami {
        wave_m: 0.1,
        death: 0.0,
    };
    let (mut st, mut link) = world_at_site(vec![now_event(id, wave)]);
    let mut s = scene("leaves_settled");
    s.site = Some(SITE);
    add(&mut s, 1, 5.0, 5.0);
    add(&mut s, 2, 6.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    harm_step(&mut s);
    let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
    let settled = |w: &LinkWorld<'_>| w.state.sites.get(SITE).unwrap().hazards.applied.clone();
    assert!(settled(&w).is_empty(), "nobody left yet");
    leave(&mut s, &mut w, pid(1));
    assert_eq!(
        settled(&w),
        BTreeMap::from([(id.to_string(), BTreeSet::from([PersonId(1)]))])
    );
    s.actors.remove(&pid(1));
    HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
    assert_eq!(
        settled(&w),
        BTreeMap::from([(id.to_string(), BTreeSet::from([PersonId(1), PersonId(2)]))])
    );
    assert!(s.hazards.applied.is_empty());
}

/// Who runs from the hazard and is out of the scene before it ends is frightened too: at once
/// when the host reports the leaver, else at the end. Who died after leaving is not.
#[test]
fn a_person_who_left_the_scene_keeps_the_fear() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let (mut calm, mut panicked) = (0, 0);
    for k in 0..60 {
        let quake = HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 4,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
        let [told, untold, dies] = ["told", "untold", "dies"].map(|n| {
            st.add_person(&or, we_sim::PersonInit::new(format!("{n}.{k}"), SITE))
                .unwrap()
                .0
        });
        let mut s = room(&format!("left_{k}"));
        s.site = Some(SITE);
        for (n, who) in [told, untold, dies].into_iter().enumerate() {
            let a = add(&mut s, who.0, 1.0 + n as f64, 3.0);
            if k % 2 == 0 {
                s.actor_mut(a).unwrap().fear = FearState::Panic;
            }
        }
        begin(&mut s, &mut st, &mut link);
        harm_step(&mut s);
        // what each survivor takes along: the panic floor, or a collapsed house (0.1) or a graver wound
        let felt: BTreeMap<PersonId, f64> = [told, untold, dies]
            .into_iter()
            .filter_map(|p| {
                s.actor(ActorId::from(p)).filter(|a| a.alive).map(|a| {
                    (
                        p,
                        if a.fear == FearState::Panic {
                            90.0
                        } else {
                            wound_level(&s, a.id).max(10.0)
                        },
                    )
                })
            })
            .collect();
        if felt.len() < 3 {
            continue;
        }
        let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
        leave(&mut s, &mut w, ActorId::from(told));
        assert_eq!(
            raised(&s),
            vec![(told, felt[&told])],
            "{k}: in full and at once"
        );
        assert_eq!(
            s.hazards.frights.len(),
            2,
            "{k}: the others are still in the scene"
        );
        s.actors.clear();
        w.state.people.get_mut(dies).unwrap().core.alive = false;
        s.minute += 10;
        HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
        let after = we_mind::mind::morale::calm(felt[&untold], 10, morale);
        assert_eq!(
            raised(&s),
            vec![(told, felt[&told]), (untold, after)],
            "{k}"
        );
        assert_eq!(
            st.people
                .get(untold)
                .unwrap()
                .mind
                .fear
                .at(s.minute, morale),
            after,
            "{k}"
        );
        assert_eq!(
            st.people.get(dies).unwrap().mind.fear.at(s.minute, morale),
            0.0,
            "{k}"
        );
        if felt[&untold] >= 90.0 {
            panicked += 1;
        } else {
            calm += 1;
        }
    }
    assert!(calm > 0 && panicked > 0, "calm {calm}, panicked {panicked}");
}

/// The scene's counterpart of the daily pass's gap: a body config without the panic level gives
/// no floor, and says so.
#[test]
fn a_missing_panic_level_is_a_gap_in_the_scene() {
    let run = |or: &we_sim::WorldOracles| {
        let (mut st, mut link) = world_at_site(vec![]);
        let who = st
            .add_person(or, we_sim::PersonInit::new("panicked", SITE))
            .unwrap()
            .0;
        let mut s = scene("no_panic_level");
        s.hazards.frights.push(HazardFright {
            person: who,
            minute: s.minute,
            fear: 10.0,
            panic: true,
        });
        store_fear(
            &mut s,
            &mut LinkWorld::new(&mut st, &mut link).with_oracles(or),
            None,
        );
        (
            raised(&s) == vec![(who, 90.0)],
            raised(&s) == vec![(who, 10.0)],
            s.has_gap_for("hazards.fear_level", "panic"),
        )
    };
    let mut or = we_sim::WorldOracles::bare();
    assert_eq!(run(&or), (true, false, false));
    or.body.cfg.arousal_fear_level.remove(&FearState::Panic);
    assert_eq!(run(&or), (false, true, true));
}

/// A slide takes the same home in the scene as in the daily pass: the people of a scene in
/// another home are not hurt, threatened or frightened by it.
#[test]
fn a_slide_on_another_home_spares_the_scene() {
    let or = we_sim::WorldOracles::bare();
    let (mut hit, mut spared) = (0, 0);
    for k in 0..80 {
        let id = format!("landslide.d0.{k}");
        let (mut st, mut link) = world_at_site(vec![now_event(
            &id,
            HazardKind::Landslide { n: 1, roll: 0.0 },
        )]);
        let folk: Vec<PersonId> = (1..=6)
            .map(|n| {
                let who = st
                    .add_person(&or, we_sim::PersonInit::new(format!("neighbour.{n}"), SITE))
                    .unwrap()
                    .0;
                st.people.get_mut(who).unwrap().ext.home = Some(PlaceId(n));
                who
            })
            .collect();
        let mut s = room(&format!("slide_{k}"));
        assert_eq!(s.place, PlaceId(1), "the scene is in the first home");
        s.site = Some(SITE);
        let a = add(&mut s, folk[0].0, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        // the homes the daily pass brings down for the same event
        let ss = st.sites.get(SITE).unwrap();
        let site = ss.hazard_site.clone().unwrap();
        let homes = we_sim::hazards::home_places(&st, None, SITE, ss.tech, &site);
        assert_eq!(homes.len(), 6);
        let calm = SceneWeather {
            day: 0,
            eve: None,
            hours: DayHours::default(),
            month: MonthClimate::default(),
        };
        let (tables, dice, params) = (
            hz::tables_for(&site, 1440.0),
            we_sim::hazards::site_dice(SEED, SITE),
            hz::HazardParams::default(),
        );
        let ctx = hz::SettlementCtx {
            site: &site,
            tables: &tables,
            weather: &calm,
            day_min: 1440,
            settle_km: we_sim::hazards::sim_footprint_km(folk.len()),
            tech: ss.tech,
            places: &homes,
            people: &[],
            hearths: &[],
            dice: &dice,
            params: &params,
        };
        let mut day = ss.hazards.clone();
        hz::daily(&mut day, &ctx, 0);
        assert_eq!(day.damage.len(), 1, "one home is hit");

        let evs = harm_step(&mut s);
        assert!(
            evs.iter()
                .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })),
            "announced either way"
        );
        // settled for the person in either case: they were here, not wherever the slide went
        assert!(s.hazards.applied[&id].contains(&folk[0]));
        if day.damage.contains_key(&s.place) {
            hit += 1;
            assert!(
                !s.actors[&a].alive || s.hazards.frights.iter().any(|f| f.person == folk[0]),
                "{k}: in the path"
            );
        } else {
            spared += 1;
            assert!(
                s.actors[&a].alive && s.actors[&a].fear == FearState::Steady,
                "{k}"
            );
            assert!(s.hazards.frights.is_empty(), "{k}: {:?}", s.hazards.frights);
            assert!(
                !s.effects.iter().any(|e| matches!(e, Effect::Wound { .. })),
                "{k}: {:?}",
                s.effects
            );
        }
    }
    assert!(hit > 0 && spared > hit, "hit {hit}, spared {spared}");
}

/// Review pass 1 (spec-mind-perc:F4): in the open a quake is not expected to kill, but it knocks
/// people down. Who is hurt by it and leaves the scene in panic has the fear of the panic; who
/// stays steady has that of the wound: its threat level if it bleeds (a split scalp), none for a
/// bruise.
#[test]
fn a_wound_without_expected_lethality_counts_for_a_panic() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let (mut bruised, mut bleeding, mut panicked) = (0, 0, 0);
    for k in 0..200 {
        let quake = HazardKind::Quake {
            mw: 7.0,
            dist_km: 10.0,
            mmi: 9.0,
            collapse: 0.0,
            main: true,
            level: 2,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new(format!("knocked.{k}"), SITE))
            .unwrap()
            .0;
        let mut s = scene(&format!("knocked_{k}"));
        s.site = Some(SITE);
        let a = add(&mut s, who.0, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        harm_step(&mut s);
        if !s.effects.iter().any(|e| matches!(e, Effect::Wound { .. })) {
            assert!(
                s.hazards.frights.is_empty(),
                "{k}: neither threatened nor hurt"
            );
            continue;
        }
        // the body gets the wound under the id it has on the scene's sheet
        let sent: Vec<_> = s
            .effects
            .iter()
            .filter_map(|e| {
                if let Effect::Wound { wound, .. } = e {
                    Some(wound.id)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            sent,
            s.actors[&a]
                .sheet
                .wounds
                .iter()
                .map(|w| Some(w.id))
                .collect::<Vec<_>>(),
            "{k}"
        );
        let level = wound_level(&s, a);
        assert_eq!(
            s.hazards.frights,
            vec![HazardFright {
                person: who,
                minute: s.minute,
                fear: level,
                panic: false
            }],
            "{k}"
        );
        let panics = k % 2 == 0;
        if panics {
            s.actor_mut(a).unwrap().fear = FearState::Panic;
            panicked += 1;
        } else if level > 0.0 {
            bleeding += 1;
        } else {
            bruised += 1;
        }
        s.minute += 10;
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        let want = we_mind::mind::morale::calm(if panics { 90.0 } else { level }, 10, morale);
        assert_eq!(
            st.people.get(who).unwrap().mind.fear.at(s.minute, morale),
            want,
            "{k}: panics {panics}"
        );
    }
    assert!(
        bruised > 0 && bleeding > 0 && panicked > 0,
        "bruised {bruised}, bleeding {bleeding}, panicked {panicked}"
    );
}

/// Review pass 1 (spec-mind-perc:F4): a fast flood 1 m deep hardly ever drowns (its expected
/// lethality rounds to 0) but is a grave threat to who stands in it: a failed fear check is
/// recorded, so a panic counts at the end.
#[test]
fn a_failed_fear_check_without_expected_lethality_is_recorded() {
    let mut scared = 0;
    for k in 0..40 {
        let flood = HazardKind::Flood {
            depth_m: 1.0,
            rise_m_h: 1.0,
            fast: true,
            onset: true,
            flow_ms: 2.0,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("flood.d0.{k}"), flood)]);
        let mut s = scene(&format!("flood_{k}"));
        s.site = Some(SITE);
        add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let failed = harm_step(&mut s).iter().any(|e| {
            matches!(
                e.kind,
                SceneEventKind::FearShaken | SceneEventKind::FearPanic
            )
        });
        let rows: Vec<(PersonId, f64)> = s
            .hazards
            .frights
            .iter()
            .map(|f| (f.person, f.fear))
            .collect();
        assert_eq!(
            rows,
            if failed {
                vec![(PersonId(1), 0.0)]
            } else {
                vec![]
            },
            "{k}"
        );
        scared += usize::from(failed);
    }
    assert!(scared > 0);
}

/// The fear an actor keeps of a flood that is so deep where he is: its small share of drowned.
fn drown_fear(ev: &HazardEvent, depth_m: f64, land: &hz::Site, s: &Scene, a: ActorId) -> f64 {
    let x = &s.actors[&a];
    let p = hz::drowns(ev, depth_m, land, 1440, x.height_m(), x.sheet.mass_kg);
    we_mind::mind::morale::round3(100.0 * p)
}

/// w2 3.6: the fear check of a flood is that of the water (depth against the chest, raised by the
/// flow), not of its small share of drowned; what is stored of a kept head is that small share,
/// as in the daily pass.
#[test]
fn a_flood_frightens_in_a_scene_as_water_not_by_its_drowned() {
    let flood = || HazardKind::Flood {
        depth_m: 1.5,
        rise_m_h: 5.0,
        fast: false,
        onset: true,
        flow_ms: 1.0,
    };
    let land = hz::Site::flat(we_planet::Biome::Grassland);
    let mut one = scene("deep");
    let a = add(&mut one, 1, 5.0, 5.0);
    let share = drown_fear(&now_event("flood.d0.0", flood()), 1.5, &land, &one, a);
    assert!(
        share > 0.0 && share < 1.0,
        "{share}: hardly anybody would fail a check against this"
    );
    let (mut alive, mut failed) = (0, 0);
    for k in 0..40 {
        let (mut st, mut link) = world_at_site(vec![now_event(&format!("flood.d0.{k}"), flood())]);
        let mut s = scene(&format!("deep_{k}"));
        s.site = Some(SITE);
        let a = add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let evs = harm_step(&mut s);
        if !s.actors[&a].alive {
            continue;
        }
        alive += 1;
        let rows: Vec<(PersonId, f64)> = s
            .hazards
            .frights
            .iter()
            .map(|f| (f.person, f.fear))
            .collect();
        assert_eq!(rows, vec![(PersonId(1), share)], "{k}");
        failed += usize::from(evs.iter().any(|e| {
            matches!(
                e.kind,
                SceneEventKind::FearShaken | SceneEventKind::FearPanic
            )
        }));
    }
    assert!(
        alive > 30 && failed * 2 > alive,
        "{failed} of {alive} lose their head in deep water"
    );
}

/// Every hazard death has a scene cause that leads back to it; the other scene causes have no hazard.
#[test]
fn a_hazard_death_cause_leads_back_to_its_hazard() {
    use hz::DeathCause as Hazard;
    for c in [
        Hazard::CrushedInCollapse,
        Hazard::Drowned,
        Hazard::SweptByWave,
        Hazard::PyroclasticFlow,
        Hazard::Buried,
        Hazard::Lightning,
        Hazard::Fire,
        Hazard::Blast,
    ] {
        assert_eq!(hazard_cause(&death_cause(c)), Some(c));
    }
    for c in [DeathCause::Wounds, DeathCause::Other("x".into())] {
        assert_eq!(hazard_cause(&c), None, "{c:?}");
    }
}

/// What `harm_step` does to the head of one person in a scene these events strike: None if they
/// die of it, else the state of the failed fear save it reports (Steady without one). The actor
/// is left in that very state.
fn head_after(key: &str, indoors: bool, events: Vec<HazardEvent>) -> Option<FearState> {
    let (mut st, mut link) = world_at_site(events);
    let mut s = if indoors { room(key) } else { scene(key) };
    s.site = Some(SITE);
    let a = add(&mut s, 1, 3.0, 3.0);
    begin(&mut s, &mut st, &mut link);
    let evs = harm_step(&mut s);
    let failed: Vec<FearState> = evs
        .iter()
        .filter_map(|e| match e.kind {
            SceneEventKind::FearShaken => Some(FearState::Shaken),
            SceneEventKind::FearPanic => Some(FearState::Panic),
            _ => None,
        })
        .collect();
    if !s.actors[&a].alive {
        return None;
    }
    assert!(failed.len() <= 1, "{key}: one threat, one save: {failed:?}");
    let state = failed.first().copied().unwrap_or(FearState::Steady);
    assert_eq!(
        s.actors[&a].fear, state,
        "{key}: the reported state is that of the actor"
    );
    Some(state)
}

/// Review pass 4 (w2 3.6): a quake, a storm, a wave or a slide makes people lose their head by its
/// expected lethality: many do in a deadly one, more of them panic the deadlier it is, and the
/// same event without lethality calls for no save at all.
#[test]
fn a_strike_frightens_in_a_scene_by_its_expected_lethality() {
    let quake = |mmi: f64, collapse: f64| HazardKind::Quake {
        mw: 7.5,
        dist_km: 5.0,
        mmi,
        collapse,
        main: true,
        level: 2,
    };
    let storm = |trees: f64| HazardKind::Storm {
        gust_ms: 30.0,
        level: 2,
        trees,
        cover: 1.0,
    };
    let wave = |death: f64| HazardKind::Tsunami { wave_m: 0.1, death };
    // (survivors, shaken or panicked, panicked) of 60 scenes
    let run = |name: &str, indoors: bool, data: HazardKind| {
        let heads: Vec<FearState> = (0..60)
            .filter_map(|k| {
                head_after(
                    &format!("{name}_{k}"),
                    indoors,
                    vec![now_event(&format!("{name}.d0.{k}"), data.clone())],
                )
            })
            .collect();
        let count = |least: FearState| heads.iter().filter(|x| **x >= least).count();
        (
            heads.len(),
            count(FearState::Shaken),
            count(FearState::Panic),
        )
    };
    // lethality 0.1 in a fallen house, that of the wound of a tree in the storm, 0.5 in the wave, burial_death in the slide
    let (mild, grave) = (
        run("quake", true, quake(10.0, 1.0)),
        run(
            "landslide",
            false,
            HazardKind::Landslide { n: 1, roll: 0.0 },
        ),
    );
    assert!(
        run("storm", false, storm(1.0)).1 > 0,
        "a tree that falls on somebody is a threat"
    );
    for (name, (alive, failed, _)) in [
        ("quake", mild),
        ("landslide", grave),
        ("tsunami", run("tsunami", false, wave(0.5))),
    ] {
        assert!(
            alive > 0 && failed * 4 > alive,
            "{name}: {failed} of {alive} lose their head"
        );
    }
    assert!(
        grave.2 * mild.0 > mild.2 * grave.0,
        "panicked: {} of {} in the deadly slide, {} of {} in the quake",
        grave.2,
        grave.0,
        mild.2,
        mild.0
    );
    for (name, indoors, data) in [
        ("quake", true, quake(4.0, 0.0)),
        ("storm", false, storm(0.0)),
        ("tsunami", false, wave(0.0)),
    ] {
        assert_eq!(
            run(name, indoors, data),
            (60, 0, 0),
            "{name} without lethality"
        );
    }
}

/// Review pass 4 (w2 3.6, DECISIONS 29): each event of a moment frightens by its own lethality. A
/// harmless storm before or after a deadly slide in the ledger changes nothing in its fear save.
#[test]
fn a_harmless_event_of_the_moment_does_not_change_the_fear_of_a_deadly_one() {
    let calm = |id: &str| {
        now_event(
            id,
            HazardKind::Storm {
                gust_ms: 30.0,
                level: 2,
                trees: 0.0,
                cover: 1.0,
            },
        )
    };
    let (mut failed, mut living) = (0, 0);
    for k in 0..40 {
        let run =
            |events: Vec<HazardEvent>| head_after(&format!("slide_and_storm_{k}"), false, events);
        // events of one minute stand in the order of their ids
        let deadly = now_event(
            &format!("landslide.d0.b{k}"),
            HazardKind::Landslide { n: 1, roll: 0.0 },
        );
        let alone = run(vec![deadly.clone()]);
        assert_eq!(
            run(vec![deadly.clone(), calm("z.storm")]),
            alone,
            "{k}: the harmless one comes last"
        );
        assert_eq!(
            run(vec![calm("a.storm"), deadly]),
            alone,
            "{k}: the harmless one comes first"
        );
        // who is buried at once has no head to lose
        let Some(state) = alone else { continue };
        living += 1;
        failed += usize::from(state > FearState::Steady);
    }
    assert!(
        living > 0 && failed * 2 > living,
        "{failed} of {living} lose their head"
    );
}

/// Review pass 3 (w2 3.6): an event that was already going on frightens nobody again because
/// another one starts; the same flood starting now does.
#[test]
fn a_running_event_does_not_frighten_again_when_another_starts() {
    let rows = |start: i64| {
        let flood = HazardKind::Flood {
            depth_m: 1.5,
            rise_m_h: 5.0,
            fast: false,
            onset: true,
            flow_ms: 1.0,
        };
        let flood = HazardEvent {
            start,
            minute: start.rem_euclid(1440),
            day: start.div_euclid(1440),
            dur_min: 1440,
            ..now_event("flood.old", flood)
        };
        let wave = now_event(
            "tsunami.d0.0",
            HazardKind::Tsunami {
                wave_m: 0.1,
                death: 0.0,
            },
        );
        let (mut st, mut link) = world_at_site(vec![flood.clone(), wave]);
        let water = flood;
        let mut s = scene("running_flood");
        s.site = Some(SITE);
        let a = add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let land = hz::Site::flat(we_planet::Biome::Grassland);
        let share = drown_fear(&water, 1.5, &land, &s, a);
        let w = window(&s);
        let ledger = s.hazards.ledger.as_ref().unwrap();
        assert_eq!(
            hz::events_between(ledger, w.0, w.1).len(),
            2,
            "both are in effect"
        );
        harm_step(&mut s);
        assert!(
            s.hazards.applied.contains_key("tsunami.d0.0"),
            "the wave is settled"
        );
        assert_eq!(
            s.hazards.applied.contains_key("flood.old"),
            start >= w.0,
            "the flood strikes only at its start"
        );
        let rows = (s.hazards.frights.iter())
            .map(|f| (f.person, f.minute - s.minute, f.fear))
            .collect::<Vec<_>>();
        (rows, share)
    };
    let old = rows(-60).0;
    assert!(old.is_empty(), "{old:?}");
    let (now, share) = rows(0);
    assert!(share > 0.0);
    assert_eq!(now, vec![(PersonId(1), 0, share)]);
}

/// Ten moments of 6 s share one ledger minute. Thunder is no announced event, so each of them
/// resolves it again: the person it was settled for is frightened once.
#[test]
fn a_strike_frightens_once_in_the_moments_of_its_minute() {
    let (mut st, mut link) = world_at_site(vec![now_event(
        "thunder.d0.all",
        HazardKind::Thunder { hours: 1, ng: 10.0 },
    )]);
    let mut s = scene("one_minute");
    s.site = Some(SITE);
    add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    let first = window(&s);
    harm_step(&mut s);
    assert_eq!(s.hazards.frights.len(), 1, "{:?}", s.hazards.frights);
    assert!(s.hazards.frights[0].fear > 0.0);
    s.advance_clock();
    assert_eq!(window(&s), first, "still the same minute");
    harm_step(&mut s);
    assert_eq!(s.hazards.frights.len(), 1, "{:?}", s.hazards.frights);
}

/// Review pass 3 (w2 3.6): thunder is heard in the hours whose weather row has it, and only then.
#[test]
fn thunder_is_heard_in_its_hour() {
    let thunder = HazardEvent {
        dur_min: 1440,
        ..now_event(
            "thunder.d0.all",
            HazardKind::Thunder {
                hours: 1,
                ng: 0.054,
            },
        )
    };
    let (mut st, mut link) = world_at_site(vec![thunder]);
    let mut s = scene("thunder_hour");
    s.site = Some(SITE);
    let a = add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    let opened = s.minute;
    let mut hours = vec![HazardHour::calm(20.0, 60.0); 24];
    hours[2].thunder = true;
    s.hazards.weather = Some(SceneWeather {
        day: 0,
        eve: None,
        hours: hours.into(),
        month: MonthClimate::default(),
    });
    let code = WhatKey::new("hazard_thunder").unwrap();
    // (minute of the day, length of a moment in s, heard)
    for (at, step_s, heard) in [
        (0, 6.0, false),
        (119, 6.0, false),
        (120, 6.0, true),
        (179, 6.0, true),
        (180, 6.0, false),
        (100, 1800.0, true),
    ] {
        s.minute = opened + at;
        s.step_s = step_s;
        let mut p = Percepts::new();
        signs(&s, &mut p);
        let got = p
            .get(&a)
            .is_some_and(|v| v.iter().any(|x| x.what.contains(&code)));
        assert_eq!(got, heard, "minute {at}, moments of {step_s} s");
    }
}

/// Review pass 1 (spec-mind-perc:F4): the burns of a scene are noted, each degree once with its own minute, and end in
/// the stored fear, that of the worst one, whatever fire they come from.
#[test]
fn a_burn_leaves_stored_fear() {
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let run = |until: i64, state: FearState| {
        let (mut st, mut link) = world_at_site(vec![]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new("visitor", SITE))
            .unwrap()
            .0;
        let mut s = room("house_on_fire");
        s.site = Some(SITE);
        let a = add(&mut s, who.0, 3.0, 3.0);
        let row = hz::BurningPlace {
            fuel: we_hazards::physics::sky::Fuel::Timber,
            moisture_pct: 10.0,
            day: 0,
            until,
        };
        st.sites
            .get_mut(SITE)
            .unwrap()
            .hazards
            .burning
            .insert(s.place, row);
        begin(&mut s, &mut st, &mut link);
        harm_step(&mut s);
        assert!(s.hazards.frights.is_empty(), "nobody is burnt yet");
        let opened = s.minute;
        for degree in [2, 3] {
            for _ in 0..1000 {
                if s.fire.degree.get(&a).is_some_and(|d| *d >= degree) {
                    break;
                }
                crate::fire::burn_step(&mut s, a, 10.0);
            }
            assert_eq!(s.fire.degree.get(&a), Some(&degree));
            harm_step(&mut s);
            harm_step(&mut s);
            // the burn gets worse 5 min later
            if degree == 2 {
                s.minute += 5;
            }
        }
        let rows: Vec<(i64, f64)> = s
            .hazards
            .frights
            .iter()
            .map(|f| (f.minute - opened, f.fear))
            .collect();
        s.actor_mut(a).unwrap().fear = state;
        s.minute += 10;
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        (
            rows,
            st.people.get(who).unwrap().mind.fear.at(s.minute, morale),
        )
    };
    let burn = |degree: u8| fear::intensity(&Threat::Fire { degree }, 1.7);
    assert!(burn(3) > burn(2));
    let rows = vec![(0, burn(2)), (5, burn(3))];
    // the scene ends 10 min after the third degree
    let calm = |x: f64| we_mind::mind::morale::calm(x, 10, morale);
    assert_eq!(run(60, FearState::Steady), (rows.clone(), calm(burn(3))));
    assert_eq!(run(60, FearState::Panic), (rows.clone(), calm(90.0)));
    assert_eq!(run(-60, FearState::Panic), (rows, calm(90.0)));
}

/// One missing input is one gap, whether scene start or the strike notes it.
#[test]
fn a_missing_site_is_noted_once() {
    let quake = HazardKind::Quake {
        mw: 6.5,
        dist_km: 20.0,
        mmi: 8.0,
        collapse: 0.0,
        main: true,
        level: 2,
    };
    let (mut st, mut link) = world_at_site(vec![now_event("quake.d0.0", quake)]);
    st.sites.get_mut(SITE).unwrap().hazard_site = None;
    let mut s = scene("no_site_once");
    s.site = Some(SITE);
    add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    let rows = |s: &Scene| {
        s.diag
            .iter()
            .filter(|d| d.code == "hazards.no_site")
            .count()
    };
    assert_eq!(rows(&s), 1, "noted at scene start");
    assert_eq!(harm_step(&mut s).len(), 1, "the quake strikes");
    assert_eq!(rows(&s), 1, "{:?}", s.diag);
}

/// Review pass 2 (w2 3.6): a planet model that cannot give the facts of the site is its own gap,
/// with the error, not the gap of a world without a planet; the scene then opens without a site
/// or a building instead of substituted ones.
#[test]
fn a_failed_site_lookup_is_a_gap_with_its_error() {
    use we_contracts::genesis::{GenesisSpec, PlanetPreset};
    use we_cosmos::{assemble, CosmosConfig, PlanetCosmosService};
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: 2,
        planet_cache: 1,
        card_cache: 256,
        ..CosmosConfig::default()
    })
    .unwrap();
    let earth = GenesisSpec {
        planet_preset: PlanetPreset::Earth,
        ..GenesisSpec::default()
    };
    let planet = cosmos
        .try_genesis_world(we_core::id::WorldSeed(1), &earth)
        .unwrap();
    let mut or = we_sim::WorldOracles::bare();
    or.model = Some(std::sync::Arc::new(assemble(&cosmos, &planet).unwrap()));
    let open = |lat: f64| {
        let (mut st, mut link) = world_at_site(vec![]);
        let ss = st.sites.get_mut(SITE).unwrap();
        ss.hazard_site = None;
        ss.lat = lat;
        let mut s = scene("site_lookup");
        s.site = Some(SITE);
        HazardsLink
            .scene_start(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
            )
            .unwrap();
        s
    };
    let s = open(45.0);
    assert!(
        s.hazards.site.is_some() && s.hazards.building.is_some(),
        "the planet knows the site"
    );
    assert!(
        !s.has_gap("hazards.site") && !s.has_gap("hazards.no_site"),
        "{:?}",
        s.diag
    );
    // the planet refuses a coordinate that is not a number
    let s = open(f64::NAN);
    let rows: Vec<&str> = s
        .diag
        .iter()
        .filter(|d| d.code == "hazards.site")
        .map(|d| d.subject.as_str())
        .collect();
    let e = we_planet::PlanetError::BadCoordinate("refine");
    assert_eq!(rows, vec![format!("{SITE:?}:{e}")]);
    assert!(!s.has_gap("hazards.no_site"), "{:?}", s.diag);
    assert_eq!((s.hazards.site, s.hazards.building), (None, None));
}

/// Without the world's mind configuration the fear cannot be stored: a gap, not a silent loss.
#[test]
fn fear_that_cannot_be_stored_is_a_gap() {
    let (mut st, mut link) = world_at_site(vec![]);
    let mut s = scene("no_mind_config");
    s.hazards.frights.push(HazardFright {
        person: PersonId(1),
        minute: s.minute,
        fear: 10.0,
        panic: false,
    });
    store_fear(&mut s, &mut LinkWorld::new(&mut st, &mut link), None);
    assert!(s.has_gap("hazards.no_mind_config"));
}

/// A wildfire that sets the scene place burning is announced, harms nobody and stays open for
/// the daily step, which settles whether the person loses a home to it.
#[test]
fn a_wildfire_at_the_scene_is_left_to_the_daily_step() {
    let fire = HazardKind::WildfireReach {
        fire: "f1".to_string(),
        fuel: we_hazards::physics::sky::Fuel::Grass,
        moisture: 5.0,
        ros: 0.5,
        bearing: 0.0,
        bldg_p: 1.0,
    };
    let (mut st, mut link) = world_at_site(vec![now_event("wildfire_reach.d0.f1", fire)]);
    let mut s = scene("wildfire");
    // an outdoor place burns only if its ground does
    s.place_kind = Some(we_contracts::scales::PlaceKind::Field);
    s.site = Some(SITE);
    let a = add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    let evs = harm_step(&mut s);
    assert!(evs.iter().any(
        |e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "wildfire_reach")
    ));
    assert!(s.actors[&a].alive);
    let or = we_sim::WorldOracles::bare();
    HazardsLink
        .scene_end(
            &mut s,
            &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
            None,
        )
        .unwrap();
    let applied = &st.sites.get(SITE).unwrap().hazards.applied;
    assert!(!applied.contains_key("wildfire_reach.d0.f1"), "{applied:?}");
}

/// Whether a front burns an outdoor scene depends on the kind of its place: a missing one is a gap,
/// not ground that quietly does not burn. Indoors the ground is not read.
#[test]
fn a_wildfire_at_an_outdoor_scene_without_a_place_kind_is_a_gap() {
    use we_contracts::scales::PlaceKind;
    let id = "wildfire_reach.d0.f1";
    // (the gap is noted, the person is driven out and so left to the daily step)
    let run = |mut s: Scene, kind: Option<PlaceKind>| {
        let fire = HazardKind::WildfireReach {
            fire: "f1".to_string(),
            fuel: we_hazards::physics::sky::Fuel::Grass,
            moisture: 5.0,
            ros: 0.5,
            bearing: 0.0,
            bldg_p: 0.0,
        };
        let (mut st, mut link) = world_at_site(vec![now_event(id, fire)]);
        s.place_kind = kind;
        s.site = Some(SITE);
        add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let evs = harm_step(&mut s);
        assert!(
            evs.iter()
                .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })),
            "the front is announced"
        );
        (
            s.has_gap("hazards.no_place_kind"),
            !s.hazards.applied.contains_key(id),
        )
    };
    assert_eq!(run(scene("front_unknown"), None), (true, false));
    assert_eq!(
        run(scene("front_field"), Some(PlaceKind::Field)),
        (false, true)
    );
    assert_eq!(
        run(scene("front_street"), Some(PlaceKind::Street)),
        (false, false)
    );
    assert_eq!(run(room("front_room"), None), (false, false));
}

/// Thunder starts no public event, but its lightning harm needs the site: a missing one is a gap.
#[test]
fn thunder_without_a_site_is_a_gap() {
    let mut s = scene("thunder_no_site");
    add(&mut s, 1, 5.0, 5.0);
    let at = window(&s).0;
    let thunder = HazardEvent {
        id: "thunder.d0.all".to_string(),
        day: 0,
        minute: at,
        dur_min: 60,
        near: true,
        start: at,
        data: HazardKind::Thunder {
            hours: 1,
            ng: 0.054,
        },
    };
    s.hazards.ledger = Some(HazardLedger {
        events: vec![thunder],
        ..HazardLedger::default()
    });
    assert!(harm_step(&mut s).is_empty());
    assert!(s.has_gap("hazards.no_site"));
    assert!(s.hazards.ledger.is_some(), "the ledger is put back");
}

/// spec-body-env:SPEC5-05: the address of who lives at the place decides house or flat, before
/// the housing of the settlement.
#[test]
fn the_address_of_the_residents_decides_the_building_class() {
    use hz::BuildingClass;
    use we_hazards::physics::volcano::RoofClass;
    let or = we_sim::WorldOracles::bare();
    let built = |urban: bool, flat: Option<u32>| {
        let (mut st, mut link) = world_at_site(vec![]);
        let ss = st.sites.get_mut(SITE).unwrap();
        ss.tech = we_contracts::genesis::TechTier::Modern;
        ss.urban_share = if urban { 1.0 } else { 0.0 };
        let who = st
            .add_person(&or, we_sim::PersonInit::new("tenant", SITE))
            .unwrap()
            .0;
        // the install gives everybody the address of the settlement's housing, so it runs before
        // the tenant moves to the other kind; `begin` does not repeat it
        crate::registry::standard()
            .install(&mut LinkWorld::new(&mut st, &mut link))
            .unwrap();
        let mut s = room("address");
        s.site = Some(SITE);
        let p = st.people.get_mut(who).unwrap();
        assert_eq!(
            p.ext.address.as_ref().map(|a| a.flat.is_some()),
            Some(urban),
            "the housing of the settlement"
        );
        p.ext.home = Some(s.place);
        p.ext.address = Some(we_contracts::space::Address {
            street: 1,
            house: 2,
            flat,
        });
        begin(&mut s, &mut st, &mut link);
        s.hazards.building
    };
    assert_eq!(
        built(false, Some(3)),
        Some((BuildingClass::Concrete, RoofClass::RcOld)),
        "a flat in a village"
    );
    assert_eq!(
        built(true, None),
        Some((BuildingClass::Masonry, RoofClass::Timber)),
        "a house in a town"
    );
}

/// An open scene saved before the clock of its site was kept is refused, not run on world minutes.
#[test]
fn a_saved_scene_without_the_ledger_clock_is_refused() {
    let mut v = serde_json::to_value(HazardScene::default()).unwrap();
    assert!(serde_json::from_value::<HazardScene>(v.clone()).is_ok());
    v.as_object_mut()
        .unwrap()
        .remove("clock")
        .expect("the clock is always written");
    let e = serde_json::from_value::<HazardScene>(v).unwrap_err();
    assert!(e.to_string().contains("clock"), "{e}");
}

/// The fear of a fight goes home with him as that of a hazard does: a weapon aimed at him, a wound, a panic of
/// the fight alone. After ten minutes half of it is left.
#[test]
fn the_fear_of_a_fight_goes_home() {
    use we_contracts::scales::{FightStatus, WoundKind};
    let or = we_sim::WorldOracles::bare();
    let morale = &or.mind.morale;
    let run = |hurt: bool, panics: bool, later_min: i64| {
        let (mut st, mut link) = world_at_site(vec![]);
        let who = st
            .add_person(&or, we_sim::PersonInit::new("fighter", SITE))
            .unwrap()
            .0;
        let mut s = scene("fight_fear");
        s.site = Some(SITE);
        s.config.self_wound_lethality = [0.0, 1.0, 0.7, 1.0, 1.0, 1.0];
        let a = crate::fixtures::add_side(&mut s, who.0, 5.0, 5.0, 1);
        crate::fixtures::add_side(&mut s, 2, 7.0, 5.0, 2);
        begin(&mut s, &mut st, &mut link);
        assert!(crate::fight::open_fight(&mut s));
        if hurt {
            let mut wound = we_contracts::body::Wound::new(
                we_contracts::keys::WoundId(9),
                None,
                WoundKind::Blunt,
                2,
                start(),
            );
            wound.bleed_ml_min = 0.0;
            s.actor_mut(a).unwrap().sheet.wounds.push(wound);
            crate::body::fear_step(&mut s);
            assert_eq!(
                s.hazards
                    .frights
                    .iter()
                    .map(|f| (f.person, f.fear))
                    .collect::<Vec<_>>(),
                vec![(who, 70.0)]
            );
            // the save of the scene is not the matter here
            s.actor_mut(a).unwrap().fear = FearState::Steady;
        } else {
            note_fright(&mut s, a, 0.0, true);
        }
        if panics {
            s.fight
                .as_mut()
                .unwrap()
                .status
                .entry(a)
                .or_default()
                .insert(FightStatus::Panic);
            assert!(fight_panic(&s, a));
        }
        s.minute += later_min;
        HazardsLink
            .scene_end(
                &mut s,
                &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
                None,
            )
            .unwrap();
        let fear = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
        assert_eq!(raised(&s), vec![(who, fear)], "the host is told");
        fear
    };
    assert_eq!(run(true, false, 10), 35.0);
    assert_eq!(run(true, true, 10), 45.0, "the panic floor of 90, halved");
    assert_eq!(
        run(false, true, 0),
        90.0,
        "no wound, only the panic of the fight"
    );
}

/// The strongest fright of a minute stands, and one of a later minute is a fright of its own.
#[test]
fn a_minute_has_one_fright() {
    let mut s = scene("one_fright");
    let a = add(&mut s, 1, 5.0, 5.0);
    for (fear, panic) in [(20.0, false), (50.0, false), (10.0, true)] {
        note_fright(&mut s, a, fear, panic);
    }
    s.minute += 1;
    note_fright(&mut s, a, 5.0, false);
    note_fright(
        &mut s,
        ActorId::Creature(we_core::id::CreatureId(1)),
        5.0,
        false,
    );
    let rows: Vec<(f64, bool)> = s
        .hazards
        .frights
        .iter()
        .map(|f| (f.fear, f.panic))
        .collect();
    assert_eq!(rows, vec![(50.0, true), (5.0, false)]);
}

/// A local day is no whole number of minutes: the windows of a scene over midnight still meet, so an event of
/// the nominal minute that the clock passes over strikes in the moment before it.
#[test]
fn a_scene_over_midnight_loses_no_ledger_minute() {
    // day 4 begins 5690.952 minutes after the epoch, and its first ledger minute is 4 * 1423
    let day = we_sim::time::SiteDay {
        len: Span::ms(85_364_280),
        shift_deg: 0.0,
    };
    let quake = |start: i64| {
        let data = HazardKind::Quake {
            mw: 6.5,
            dist_km: 20.0,
            mmi: 5.0,
            collapse: 0.0,
            main: true,
            level: 0,
        };
        HazardEvent {
            id: format!("quake.{start}"),
            day: start / 1423,
            minute: start % 1423,
            dur_min: 1,
            near: true,
            start,
            data,
        }
    };
    let mut st = WorldState::new(SEED, Instant::ZERO);
    let at = Instant::at_minute(5690);
    st.now = at;
    let mut ss = SiteState::on_day(SITE, 45.0, 0.0, at, day);
    ss.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    ss.hazards.events = vec![quake(5690), quake(5691), quake(5692)];
    st.sites.insert(SITE, ss);
    let mut link = crate::registry::LinkWorldData::default();
    let mut s = scene("midnight");
    (s.start, s.minute, s.step_s, s.site) = (at, 5690, 60.0, Some(SITE));
    add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut link);
    let mut told = Vec::new();
    for want in [(5690, 5692), (5692, 5693)] {
        assert_eq!(window(&s), want);
        let ids: Vec<String> = harm_step(&mut s)
            .into_iter()
            .filter_map(|e| {
                if let SceneEventKind::Hazard { event, .. } = e.kind {
                    Some(event)
                } else {
                    None
                }
            })
            .collect();
        told.push(ids);
        s.advance_clock();
    }
    assert_eq!(
        told,
        vec![
            vec!["quake.5690".to_string(), "quake.5691".to_string()],
            vec!["quake.5692".to_string()]
        ]
    );
}

/// The hour under way at midnight belongs to the day before, but its thunder is heard on.
#[test]
fn the_thunder_of_the_eve_is_heard_after_midnight() {
    let (mut st, mut link) = world_at_site(vec![]);
    let mut s = scene("eve");
    s.site = Some(SITE);
    begin(&mut s, &mut st, &mut link);
    let calm = HazardHour::calm(20.0, 60.0);
    let mut eve = calm.clone();
    eve.thunder = true;
    let hours = DayHours {
        first_min: 20,
        rows: vec![calm; 24],
    };
    s.hazards.weather = Some(SceneWeather {
        day: 0,
        eve: Some(eve),
        hours,
        month: MonthClimate::default(),
    });
    let opened = s.minute;
    for (at, heard) in [(0, true), (19, true), (20, false), (200, false)] {
        s.minute = opened + at;
        assert_eq!(thunder_now(&s), heard, "minute {at}");
    }
}

/// The water of a scene is that of the ground its place stands on: a dry house hears of the flood and fears
/// nothing, a wet one has the depth the daily pass gives it.
#[test]
fn the_water_of_a_scene_is_that_of_its_place() {
    let or = we_sim::WorldOracles::bare();
    let flood = now_event(
        "flood.d0.0",
        HazardKind::Flood {
            depth_m: 1.5,
            rise_m_h: 5.0,
            fast: false,
            onset: true,
            flow_ms: 1.0,
        },
    );
    let land = hz::Site {
        river_dist_km: Some(0.0),
        slope_deg: 5.0,
        ..hz::Site::flat(we_planet::Biome::Grassland)
    };
    let dice = we_sim::hazards::site_dice(SEED, SITE);
    let (mut dry, mut wet) = (0, 0);
    // the wet strip is 34 m of a disc of 2 km, so few of the places lie in it: a wet one is searched for
    let depth_at =
        |id: PlaceId| hz::flood_depth_at(&flood, hz::WaterSpot::Building(id), &land, 1.0, &dice);
    let found = (41..4000)
        .map(PlaceId)
        .find(|p| depth_at(*p) > 0.0)
        .expect("a wet place");
    for place in (1..=40).map(PlaceId).chain([found]) {
        let depth = depth_at(place);
        let (mut st, mut link) = world_at_site(vec![flood.clone()]);
        st.sites.get_mut(SITE).unwrap().hazard_site = Some(land.clone());
        let who = st
            .add_person(
                &or,
                we_sim::PersonInit::new(format!("bank.{}", place.0), SITE),
            )
            .unwrap()
            .0;
        let mut s = room(&format!("bank_{}", place.0));
        (s.site, s.place) = (Some(SITE), place);
        let a = add(&mut s, who.0, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        s.hazards.settle = Some(SceneSettle {
            settle_km: 1.0,
            params: hz::HazardParams::default(),
        });
        let evs = harm_step(&mut s);
        let shaken = evs.iter().any(|e| {
            matches!(
                e.kind,
                SceneEventKind::FearShaken | SceneEventKind::FearPanic
            )
        });
        let rows: Vec<f64> = s.hazards.frights.iter().map(|f| f.fear).collect();
        if depth <= 0.0 {
            dry += 1;
            assert!(
                !shaken && rows.is_empty() && s.actors[&a].alive,
                "{place:?}: the water does not come here"
            );
        } else if s.actors[&a].alive {
            wet += 1;
            let share = drown_fear(&flood, depth, &land, &s, a);
            assert_eq!(
                rows,
                if share > 0.0 || shaken {
                    vec![share]
                } else {
                    vec![]
                },
                "{place:?}: {depth} m"
            );
        }
    }
    assert!(dry > 30, "dry {dry}, wet {wet}");
}

/// A house fire in the place of the scene is told once, meets everybody in it once, and the place burns; one across
/// the town is no line of the scene.
#[test]
fn the_fire_in_the_scene() {
    let fire = |place: PlaceId, id: &str| HazardEvent {
        start: 20,
        minute: 20,
        dur_min: 60,
        ..now_event(id, HazardKind::HouseFire { place })
    };
    let told = |evs: &[SceneEvent]| {
        evs.iter()
            .filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. }))
            .count()
    };
    for here in [true, false] {
        let mut s = room("own_fire");
        let place = if here { s.place } else { PlaceId(9) };
        let id = "house_fire.d0.1";
        let (mut st, mut link) = world_at_site(vec![fire(place, id)]);
        s.site = Some(SITE);
        s.step_s = 60.0;
        let who = [add(&mut s, 1, 2.0, 2.0), add(&mut s, 2, 4.0, 4.0)];
        begin(&mut s, &mut st, &mut link);
        for _ in 0..20 {
            assert_eq!(told(&harm_step(&mut s)), 0, "not burning yet");
            s.advance_clock();
        }
        assert_eq!(told(&harm_step(&mut s)), usize::from(here));
        if !here {
            continue;
        }
        let settled = &s.hazards.ledger.as_ref().unwrap().applied[id];
        assert_eq!(
            settled,
            &who.iter()
                .filter_map(|a| a.person())
                .collect::<BTreeSet<_>>()
        );
        let ledger = s.hazards.ledger.as_ref().unwrap();
        assert!(hz::burning_at(ledger, s.place, window(&s).0));
        assert_eq!(hz::damage_of(ledger, s.place).map(|d| d.level), Some(4));
        let wounds = |s: &Scene| who.map(|a| s.actors[&a].sheet.wounds.len());
        let before = (wounds(&s), s.effects.len());
        s.advance_clock();
        assert!(
            cues(&s).iter().any(|c| c.cue == CueKind::FireNear),
            "{:?}",
            cues(&s)
        );
        assert_eq!(told(&harm_step(&mut s)), 0);
        assert_eq!(
            (wounds(&s), s.effects.len()),
            before,
            "nobody is struck twice"
        );
    }
}

/// What the world draws while the scene runs reaches it: an event of a minute already played strikes once whom the
/// scene had then, not who came later; without a step of the clock nothing is taken over.
#[test]
fn an_event_drawn_late_strikes_who_was_there() {
    let or = we_sim::WorldOracles::bare();
    let quake = HazardKind::Quake {
        mw: 7.5,
        dist_km: 5.0,
        mmi: 10.0,
        collapse: 1.0,
        main: true,
        level: 4,
    };
    let late = HazardEvent {
        minute: 2,
        start: 2,
        ..now_event("quake.d0.late", quake)
    };
    let (mut st, mut link) = world_at_site(vec![]);
    let mut s = room("late");
    s.site = Some(SITE);
    s.step_s = 60.0;
    let old = add(&mut s, 1, 2.0, 2.0);
    begin(&mut s, &mut st, &mut link);
    for _ in 0..5 {
        assert!(harm_step(&mut s).is_empty());
        s.advance_clock();
    }
    let new = add(&mut s, 2, 4.0, 4.0);
    let now = Instant::at_minute(s.minute);
    join(&mut s, new, now);
    assert_eq!(
        s.hazards.since,
        BTreeMap::from([(PersonId(1), 0), (PersonId(2), 5)])
    );

    st.sites.get_mut(SITE).unwrap().hazards.events.push(late);
    refresh(&mut s, &st, &or, start());
    assert!(
        s.hazards.ledger.as_ref().unwrap().events.is_empty(),
        "the clock has not moved"
    );
    refresh(&mut s, &st, &or, now);
    assert_eq!(s.hazards.ledger.as_ref().unwrap().events.len(), 1);
    let evs = harm_step(&mut s);
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. }))
            .count(),
        1
    );
    let settled = |s: &Scene| s.hazards.ledger.as_ref().unwrap().applied["quake.d0.late"].clone();
    assert_eq!(settled(&s), BTreeSet::from([old.person().unwrap()]));
    assert!(
        s.actors[&new].alive
            && s.actors[&new].sheet.wounds.is_empty()
            && s.actors[&new].fear == FearState::Steady
    );
    // the world's ledger does not know yet whom the scene settled: the scene keeps it
    s.advance_clock();
    let now = Instant::at_minute(s.minute);
    refresh(&mut s, &st, &or, now);
    assert_eq!(settled(&s), BTreeSet::from([old.person().unwrap()]));
    let before = s.effects.len();
    assert!(harm_step(&mut s)
        .iter()
        .all(|e| !matches!(e.kind, SceneEventKind::Hazard { .. })));
    assert_eq!(s.effects.len(), before);
    // who leaves is no longer answered for
    leave(
        &mut s,
        &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or),
        old,
    );
    assert_eq!(s.hazards.since, BTreeMap::from([(PersonId(2), 5)]));
}
