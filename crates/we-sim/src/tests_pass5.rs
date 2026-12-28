//! Pass-5 tests: step-size independence across the long-skip horizon, the MET baseline, atomic
//! effect batches, patch deaths and knowledge, the commute lead, head spans and patch ties.
use crate::action::NoExecutor;
use crate::daily::{advance_minutes, mean_met};
use crate::events::SimEvent;
use crate::oracles::{RoadOracle, WorldOracles};
use crate::state::{PersonInit, Relation, SiteState, WorldState};
use std::sync::Arc;
use we_contracts::effect::{Effect, Location, ThingSpec};
use we_contracts::keys::{FactId, SpecKey};
use we_contracts::scales::{ItemKind, ItemState, NeedKey};
use we_core::id::{ActorId, CellId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::{Instant, Span};

fn site() -> SiteId {
    SiteId {
        cell: CellId(11),
        nth: 0,
    }
}

fn small_world(seed: u64, or: &WorldOracles, n: usize, pop: u64) -> (WorldState, Vec<PersonId>) {
    world_at(seed, or, n, pop, Lod::Active)
}

fn world_at(
    seed: u64,
    or: &WorldOracles,
    n: usize,
    pop: u64,
    lod: Lod,
) -> (WorldState, Vec<PersonId>) {
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(seed), now);
    let mut a = SiteState::new(site(), 45.0, 10.0, now, 1440);
    a.lod = lod;
    a.population = pop;
    st.add_site(a);
    let mut ids = Vec::new();
    for i in 0..n {
        let mut init = PersonInit::new(format!("r{i}"), site());
        init.relation = Some(Relation::Neighbor);
        init.age = Some(25.0 + i as f64);
        init.occupation = Some("cook".to_string());
        ids.push(st.add_person(or, init).expect("person").0);
    }
    crate::homes::assign(&mut st);
    (st, ids)
}

fn cash(st: &WorldState, ids: &[PersonId]) -> Vec<i64> {
    ids.iter()
        .map(|p| st.people.get(*p).map(|x| x.econ.wallet.cash.0).unwrap_or(0))
        .collect()
}

#[test]
fn rollup_split_across_the_horizon_keeps_population_and_cash() {
    let mut or = WorldOracles::bare();
    or.cfg.max_catchup_days = 20;
    let run = |parts: &[i64]| {
        // A Background site: nobody acts on screen, so the full days and the folded days both
        // live the closed-form background economy.
        let (mut st, ids) = world_at(51, &or, 3, 1_000_000, Lod::Background);
        let mut ev = Vec::new();
        for m in parts {
            ev.extend(advance_minutes(&mut st, &or, &mut NoExecutor, *m).expect("advance"));
        }
        (st, ids, ev)
    };
    let (one, ids, ev1) = run(&[1440 * 90]);
    let (two, _, ev2) = run(&[1440 * 45, 1440 * 45]);
    assert!(ev1.iter().any(|e| matches!(e, SimEvent::RolledUp { .. })));
    assert!(
        ev2.iter()
            .filter(|e| matches!(e, SimEvent::RolledUp { .. }))
            .count()
            >= 2,
        "both calls fold"
    );
    let pop = |st: &WorldState| st.sites.get(site()).map(|s| s.population).unwrap_or(0);
    assert_eq!(pop(&one), pop(&two));
    assert!(pop(&one) > 1_000_000, "the settlement grew: {}", pop(&one));
    assert_eq!(
        cash(&one, &ids),
        cash(&two, &ids),
        "the folded economy is exact"
    );
    let (start, _) = world_at(51, &or, 3, 1_000_000, Lod::Background);
    assert_ne!(
        cash(&start, &ids),
        cash(&one, &ids),
        "the workers were paid and spent"
    );
    // Many short calls never stall the growth (no rounding per call).
    let (many, _, _) = run(&[1440 * 30; 3]);
    assert_eq!(pop(&many), pop(&one));
}

/// A long skip cut into days after one `fold_timed` for its end is the skip in one call: same fold, same
/// population and cash. Without that call no slice would fold at all.
#[test]
fn a_skip_folded_once_and_then_sliced_equals_one_advance() {
    let mut or = WorldOracles::bare();
    or.cfg.max_catchup_days = 20;
    let (mut one, ids) = world_at(51, &or, 3, 1_000_000, Lod::Background);
    let target = one.now.saturating_add(Span::std_days(90));
    let ev1 = advance_minutes(&mut one, &or, &mut NoExecutor, 1440 * 90).expect("advance");
    let (mut two, _) = world_at(51, &or, 3, 1_000_000, Lod::Background);
    let mut ev2: Vec<SimEvent> = crate::daily::fold_timed(&mut two, &or, target)
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    assert!(two.now < target, "the last days are not folded");
    while two.now < target {
        let next = target.min(two.now.saturating_add(Span::std_days(1)));
        ev2.extend(crate::daily::advance(&mut two, &or, &mut NoExecutor, next).expect("advance"));
    }
    let folds = |ev: &[SimEvent]| {
        ev.iter()
            .filter(|e| matches!(e, SimEvent::RolledUp { .. }))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(folds(&ev1).len(), 1);
    assert_eq!(folds(&ev1), folds(&ev2));
    let pop = |st: &WorldState| st.sites.get(site()).map(|s| s.population);
    assert_eq!(pop(&one), pop(&two));
    assert_eq!(cash(&one, &ids), cash(&two, &ids));
}

#[test]
fn population_grows_in_closed_form_under_repeated_short_rollups() {
    let mut or = WorldOracles::bare();
    or.cfg.max_catchup_days = 10;
    let (mut st, _) = small_world(52, &or, 0, 1200);
    for _ in 0..12 {
        advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 100).expect("advance");
    }
    // 1200 days = 3.29 standard years: 1200 * exp(0.001 * 3.29) = 1203.95 -> 1204.
    let years = (1440.0 * 1200.0) / we_core::time::STD_YEAR_MIN as f64;
    let want =
        (1200.0 * we_core::math::exp(crate::daily::POP_GROWTH_PER_YEAR * years)).round() as u64;
    assert_eq!(st.sites.get(site()).map(|s| s.population), Some(want));
    assert!(want > 1200);
}

#[test]
fn mean_met_fills_the_rest_of_the_day_with_rest() {
    // A whole day of sleep (1.0 MET = met10 10) is 1.0, not 2.0.
    assert!((mean_met(10 * 1440, 1440, 1440.0).expect("met") - 1.0).abs() < 1e-12);
    // A whole day at 1.3 MET.
    assert!((mean_met(13 * 1440, 1440, 1440.0).expect("met") - 1.3).abs() < 1e-12);
    // Two hours at 4 MET, the rest at rest: (480 + 1320) / 1440 = 1.25.
    assert!((mean_met(40 * 120, 120, 1440.0).expect("met") - 1.25).abs() < 1e-12);
    assert_eq!(mean_met(0, 0, 1440.0), None);
    assert_eq!(mean_met(100, 10, 0.0), None);
}

#[test]
fn a_failing_batch_applies_nothing() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(53, &or, 1, 500);
    let at = st.now;
    let gut = |st: &WorldState| {
        st.people
            .get(ids[0])
            .and_then(|p| p.body.as_ref())
            .map(|b| b.needs.reserves.gut_kcal)
            .expect("body")
    };
    let gut0 = gut(&st);
    let before = st.fingerprint().expect("fp");
    let bad = [
        Effect::Need {
            who: ids[0],
            need: NeedKey::Hunger,
            delta: 500,
        },
        Effect::Need {
            who: PersonId(987_654),
            need: NeedKey::Hunger,
            delta: 500,
        },
    ];
    assert!(crate::effects::apply_effects(&mut st, &or, &bad, None, at).is_err());
    assert_eq!(
        gut(&st),
        gut0,
        "the meal of the failed batch is not in the gut"
    );
    assert_eq!(st.fingerprint().expect("fp"), before);
    // Money moved by the mind batch is not committed when a later effect fails.
    let pay = Effect::Money {
        from: we_contracts::effect::Party::World,
        to: we_contracts::effect::Party::Person(ids[0]),
        amount: we_core::units::Money(77),
    };
    assert!(crate::effects::apply_effects(&mut st, &or, &[pay, bad[1].clone()], None, at).is_err());
    assert_eq!(st.fingerprint().expect("fp"), before);
    // Two transitions of one item from the same state: the second one is judged against the first.
    let me = ActorId::Person(ids[0]);
    let place = PlaceId(41);
    let spec = ThingSpec {
        spec: SpecKey::new("cup").expect("key"),
        kind: ItemKind::Tool,
        mass_kg: 0.2,
        from: vec![],
        state: ItemState::Whole,
    };
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemMade {
            spec,
            by: me,
            at: place,
        }],
        None,
        at,
    )
    .expect("made");
    let item = st.items.at_place(place).first().map(|i| i.id).expect("cup");
    let fp = st.fingerprint().expect("fp");
    let twice = [
        Effect::ItemState {
            item,
            from: Some(ItemState::Whole),
            to: ItemState::Broken,
        },
        Effect::ItemState {
            item,
            from: Some(ItemState::Whole),
            to: ItemState::Broken,
        },
    ];
    assert!(crate::effects::apply_effects(&mut st, &or, &twice, None, at).is_err());
    assert_eq!(st.fingerprint().expect("fp"), fp);
    assert_eq!(st.items.get(item).map(|i| i.state), Some(ItemState::Whole));
}

#[test]
fn a_placed_person_can_be_moved() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(54, &or, 1, 500);
    let me = ActorId::Person(ids[0]);
    let at = st.now;
    for p in [PlaceId(5), PlaceId(6)] {
        crate::effects::apply_effects(
            &mut st,
            &or,
            &[Effect::Move {
                who: me,
                to: Location {
                    place: p,
                    pos: None,
                },
            }],
            None,
            at,
        )
        .expect("move");
        assert_eq!(st.whereabouts.place_of(me), Some(p));
    }
}

#[test]
fn patch_kill_of_the_focus_reaches_the_world_and_rows_reach_knowledge() {
    use crate::patch::{
        Fatal, FatalCause, FocusBody, Medium, PatchBiome, PatchGround, PatchRequest, PatchRun, Tile,
    };
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(55, &or, 1, 0);
    let body = FocusBody {
        person: Some(ids[0]),
        species: we_contracts::keys::SpeciesId(1),
        age_years: 30.0,
        phase: 3,
        medium: Medium::Land,
        speech: true,
        fire: true,
        speed_ms: None,
    };
    let req = PatchRequest {
        seed: st.seed,
        minute: st.now.minute().0,
        place_key: "wild".to_string(),
        people_here: 0,
        lit_streets: false,
        body,
        roster: Vec::new(),
        contacts: Vec::new(),
        spot: Some((100.0, 100.0)),
        eco: None,
    };
    let ground = PatchGround::flat(Tile::Open, PatchBiome::Grassland, 15.0);
    let run = PatchRun::open(&req, ground, None).expect("open");
    st.sites.get_mut(site()).expect("site").patch = Some(run);
    advance_minutes(&mut st, &or, &mut NoExecutor, 30).expect("advance");
    let t = st.now;
    let fact = FactId::new("here.ground").expect("fact");
    assert!(
        st.knowledge
            .belief(ActorId::Person(ids[0]), &fact, t)
            .is_some(),
        "the focus remembers the ground"
    );
    assert!(st.people.get(ids[0]).is_some_and(|p| p.core.alive));
    // A predator kill of the focus is a death in the world.
    if let Some(r) = st.sites.get_mut(site()).and_then(|s| s.patch.as_mut()) {
        r.fatal = Some(Fatal {
            cause: FatalCause::Predator,
            minute: r.minute,
        });
    }
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 5).expect("advance");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::PersonDied { who, cause, .. } if *who == ids[0] && cause == "predator")));
    assert!(st.people.get(ids[0]).is_some_and(|p| !p.core.alive));
}

/// A road over open ground that takes the same minutes at any pace above 0.
struct FixedRoad(f64);
impl RoadOracle for FixedRoad {
    fn road_minutes(
        &self,
        _site: SiteId,
        _from: PlaceId,
        _to: PlaceId,
        pace: &crate::oracles::WalkPace,
    ) -> Option<f64> {
        (pace.outdoors_ms > 0.0).then_some(self.0)
    }
}

#[test]
fn commute_lead_comes_from_the_road() {
    let mut or = WorldOracles::bare();
    let (mut st, ids) = small_world(56, &or, 1, 500);
    let me = ids[0];
    let now = st.now;
    assert_eq!(
        crate::agents::road_lead(&st, &or, me, now),
        0,
        "no workplace or road known"
    );
    let work = PlaceId(70);
    let j = st
        .people
        .get_mut(me)
        .and_then(|p| p.econ.job.as_mut())
        .expect("a cook has a job");
    j.place = Some(work);
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: PlaceId(71),
                pos: None,
            },
        }],
        None,
        now,
    )
    .expect("move");
    assert_eq!(
        crate::agents::road_lead(&st, &or, me, now),
        0,
        "no road oracle"
    );
    or.roads = Some(Arc::new(FixedRoad(12.2)));
    assert_eq!(crate::agents::road_lead(&st, &or, me, now), 13);
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: work,
                pos: None,
            },
        }],
        None,
        now,
    )
    .expect("move");
    assert_eq!(
        crate::agents::road_lead(&st, &or, me, now),
        0,
        "already at work"
    );
    or.roads = Some(Arc::new(FixedRoad(f64::INFINITY)));
    assert_eq!(crate::agents::road_lead(&st, &or, me, now), 0);
}

/// The same precipitation every hour, snow in frost and else rain.
struct Falling {
    air_c: f64,
    mm_h: f64,
}
impl crate::oracles::WeatherOracle for Falling {
    fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<crate::oracles::WeatherSample> {
        Some(crate::oracles::WeatherSample {
            air_c: self.air_c,
            rh: 0.8,
            wind_m_s: 1.0,
            cloud: 0.9,
            precip_mm_h: self.mm_h,
            snow_mm_h: if self.air_c < 0.0 { self.mm_h } else { 0.0 },
            fog: false,
        })
    }
}

/// How often the events report the undecided (mud, snow) of a road.
fn road_gaps(ev: &[SimEvent]) -> (usize, usize) {
    let count = |code: &str, about: &str| {
        let want = format!("{code}:{about}");
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Gap { code } if *code == want))
            .count()
    };
    (
        count(crate::sky::MUD_GAP, crate::oracles::ROAD_MUD_ABOUT),
        count(crate::sky::SNOW_GAP, crate::oracles::ROAD_SNOW_ABOUT),
    )
}

#[test]
fn a_commute_records_the_undecided_mud_or_snow_once() {
    let (home, work) = (PlaceId(71), PlaceId(70));
    let go = |air_c: f64, mm_h: f64, mud_rain_mm: Option<f64>, steps: &[i64]| {
        let mut or = WorldOracles::bare();
        or.roads = Some(Arc::new(FixedRoad(12.2)));
        or.weather = Some(Arc::new(Falling { air_c, mm_h }));
        or.cfg.mud_rain_mm = mud_rain_mm;
        let (mut st, ids) = small_world(59, &or, 1, 500);
        let me = ids[0];
        let now = st.now;
        let day_minutes = st.clock_of(me).local(now).day_minutes;
        let p = st.people.get_mut(me).expect("me");
        p.ext.home = Some(home);
        let job = p.econ.job.as_mut().expect("a cook has a job");
        job.place = Some(work);
        job.workdays = we_mind::person::work::WeekMask(0x7f);
        job.shift =
            we_mind::person::work::Shift::new(day_minutes / 3, day_minutes / 3 * 2, day_minutes);
        crate::effects::apply_effects(
            &mut st,
            &or,
            &[Effect::Move {
                who: ActorId::Person(me),
                to: Location {
                    place: home,
                    pos: None,
                },
            }],
            None,
            now,
        )
        .expect("move");
        let ev: Vec<SimEvent> = steps
            .iter()
            .flat_map(|m| advance_minutes(&mut st, &or, &mut NoExecutor, *m).expect("advance"))
            .collect();
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Arrived { who, place, .. } if *who == ActorId::Person(me) && *place == work)), "he went to work");
        road_gaps(&ev)
    };
    let days = 3 * 1440;
    let cut = [700, 1, 1500, days - 2201];
    assert_eq!(go(10.0, 4.0, None, &[days]), (1, 0));
    assert_eq!(
        go(10.0, 4.0, None, &cut),
        (1, 0),
        "one gap however the run is cut"
    );
    assert_eq!(go(10.0, 0.0, None, &[days]), (0, 0), "no rain");
    assert_eq!(
        go(10.0, 4.0, Some(5.0), &[days]),
        (0, 0),
        "a decided threshold"
    );
    // s09 3.16: dry frost leaves the snow of before the weather window undecided, whatever the threshold.
    for threshold in [None, Some(5.0)] {
        assert_eq!(go(-10.0, 0.0, threshold, &[days]), (0, 1), "{threshold:?}");
        assert_eq!(
            go(-10.0, 0.0, threshold, &cut),
            (0, 1),
            "{threshold:?}, cut"
        );
        assert_eq!(
            go(-10.0, 4.0, threshold, &[days]),
            (0, 0),
            "{threshold:?}: the window shows the snow"
        );
    }
}

#[test]
fn a_flight_records_the_undecided_mud_or_snow_once() {
    let cases = [
        (10.0, 4.0, None, (1, 0)),
        (10.0, 0.0, None, (0, 0)),
        (10.0, 4.0, Some(5.0), (0, 0)),
        (-10.0, 0.0, None, (0, 1)),
        (-10.0, 0.0, Some(5.0), (0, 1)),
        (-10.0, 4.0, None, (0, 0)),
    ];
    for (air_c, mm_h, mud_rain_mm, want) in cases {
        let mut or = WorldOracles::bare();
        or.roads = Some(Arc::new(FixedRoad(12.2)));
        or.weather = Some(Arc::new(Falling { air_c, mm_h }));
        or.cfg.mud_rain_mm = mud_rain_mm;
        let (mut st, ids) = small_world(60, &or, 1, 500);
        let (me, now) = (ids[0], st.now);
        st.people.get_mut(me).expect("me").ext.home = Some(PlaceId(71));
        let mut ev = Vec::new();
        for _ in 0..2 {
            crate::effects::apply_effects(
                &mut st,
                &or,
                &[Effect::Move {
                    who: ActorId::Person(me),
                    to: Location {
                        place: PlaceId(72),
                        pos: None,
                    },
                }],
                None,
                now,
            )
            .expect("move");
            let (out, got) = crate::action::run(
                &mut st,
                &or,
                &mut NoExecutor,
                &crate::tests::req(me, crate::action::FLEE),
                None,
            );
            assert!(out.done, "{out:?}");
            assert_eq!(out.cost.minutes, 13);
            ev.extend(got);
        }
        assert_eq!(
            road_gaps(&ev),
            want,
            "{air_c} C, {mm_h} mm/h, threshold {mud_rain_mm:?}"
        );
    }
}

#[test]
fn an_npc_commutes_to_work_and_home_again() {
    use crate::action::commute_target;
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(58, &or, 1, 500);
    let me = ids[0];
    let now = st.now;
    let (home, work) = (PlaceId(71), PlaceId(70));
    st.people.get_mut(me).expect("me").ext.home = Some(home);
    st.people
        .get_mut(me)
        .and_then(|p| p.econ.job.as_mut())
        .expect("a cook has a job")
        .place = Some(work);
    assert_eq!(
        commute_target(&st, me, "work", now),
        None,
        "not placed: not moved"
    );
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: home,
                pos: None,
            },
        }],
        None,
        now,
    )
    .expect("move");
    assert_eq!(commute_target(&st, me, "work", now), Some(work));
    assert_eq!(commute_target(&st, me, "sleep", now), None, "already home");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: work,
                pos: None,
            },
        }],
        None,
        now,
    )
    .expect("move");
    let day = st.clock_of(me).local(now).day;
    assert_eq!(
        st.people
            .get(me)
            .and_then(|p| p.ext.arrived_work)
            .map(|(d, _)| d),
        Some(day),
        "arriving at the workplace is the attendance"
    );
    assert_eq!(
        commute_target(&st, me, "work", now),
        None,
        "already at work"
    );
    assert_eq!(
        commute_target(&st, me, "talk", now),
        None,
        "colleagues talk at work"
    );
    assert_eq!(commute_target(&st, me, "drink", now), None);
    assert_eq!(
        commute_target(&st, me, crate::action::GO_TO_PLACE, now),
        None,
        "it walks its own road"
    );
    assert_eq!(commute_target(&st, me, "sleep", now), Some(home));
    st.people.get_mut(me).expect("me").control =
        crate::state::ControlKind::External(we_contracts::keys::ControllerId(1));
    assert_eq!(
        commute_target(&st, me, "sleep", now),
        None,
        "a controlled person goes where the controller says"
    );
}

#[test]
fn a_head_with_an_age_draws_the_first_person_span() {
    let or = WorldOracles::bare();
    let (mut st, _) = small_world(57, &or, 0, 500);
    let mut init = PersonInit::new("head", site());
    init.relation = Some(Relation::Head);
    init.age = Some(40.0);
    let (pid, _) = st.add_person(&or, init).expect("head");
    let p = st.people.get(pid).expect("p");
    let tech = st.sites.get(site()).expect("site").tech;
    let span = crate::life::span_of(&crate::life::PersonKind::human(), st.seed, pid, tech, 40.0);
    let lived = p.core.dies.since(p.core.born).as_minutes_floor() as f64
        / we_core::time::STD_YEAR_MIN as f64;
    assert!((lived - span).abs() < 0.01, "{lived} vs {span}");
}

#[test]
fn largest_remainder_ties_go_by_numeric_species_id() {
    use crate::patch::{
        population, FocusBody, Medium, PatchBiome, PatchGround, PatchRequest, RosterRow, Tile,
    };
    use we_contracts::keys::SpeciesId;
    let body = FocusBody {
        person: None,
        species: SpeciesId(2),
        age_years: 30.0,
        phase: 3,
        medium: Medium::Land,
        speech: true,
        fire: true,
        speed_ms: None,
    };
    let row = |id: u64| RosterRow {
        species: SpeciesId(id),
        count: 100,
        medium: Medium::Land,
        lifespan_y: None,
        speed_ms: None,
    };
    let req = PatchRequest {
        seed: WorldSeed(1),
        minute: 0,
        place_key: "p".to_string(),
        people_here: 3,
        lit_streets: false,
        body,
        roster: vec![row(10), row(2)],
        contacts: Vec::new(),
        spot: None,
        eco: None,
    };
    let g = population(
        &req,
        &PatchGround::flat(Tile::Open, PatchBiome::Grassland, 15.0),
    );
    let n = |k: &str| {
        g.iter()
            .filter(|x| x.mind && x.species == k)
            .map(|x| x.count)
            .sum::<u32>()
    };
    assert_eq!(
        (n("sp2"), n("sp10")),
        (2, 1),
        "species 2 sorts before species 10"
    );
}

#[test]
fn deserts_count_as_vegetated_for_the_eco_share() {
    use crate::patch::{vegetated, PatchBiome};
    assert!(vegetated(PatchBiome::Desert));
    assert!(
        !vegetated(PatchBiome::IceSheet)
            && !vegetated(PatchBiome::SeaIce)
            && !vegetated(PatchBiome::Barren)
    );
}

#[test]
fn illness_contacts_count_other_carriers_in_the_same_place() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(58, &or, 3, 500);
    let at = st.now;
    let Some(ill) = or.body.illnesses.keys().next().copied() else {
        panic!("an illness table")
    };
    for (p, place) in [
        (ids[0], PlaceId(3)),
        (ids[1], PlaceId(3)),
        (ids[2], PlaceId(4)),
    ] {
        crate::effects::apply_effects(
            &mut st,
            &or,
            &[Effect::Move {
                who: ActorId::Person(p),
                to: Location { place, pos: None },
            }],
            None,
            at,
        )
        .expect("move");
    }
    let b = st
        .people
        .get_mut(ids[1])
        .and_then(|p| p.body.as_mut())
        .expect("body");
    let since = b.now_min();
    b.illnesses.push(we_body::illness::Illness {
        id: ill,
        since,
        days: 7,
        severe: false,
    });
    let c = crate::daily::illness_contacts(&st, site());
    assert_eq!(
        c.get(&ids[0]),
        Some(&vec![(ill, 1)]),
        "the carrier's room-mate is exposed"
    );
    assert_eq!(c.get(&ids[1]), None, "nobody else is ill in that place");
    assert_eq!(c.get(&ids[2]), None, "another place");
    assert_eq!(c, crate::daily::illness_contacts(&st, site()));
    // Who is held by a scene is in his place all the same, and breathes there.
    let p = st.people.get_mut(ids[2]).expect("the third");
    p.scene_held = Some(we_core::id::SceneId(1));
    let b = p.body.as_mut().expect("body");
    let since = b.now_min();
    b.illnesses.push(we_body::illness::Illness {
        id: ill,
        since,
        days: 7,
        severe: false,
    });
    st.whereabouts
        .relocate(ActorId::Person(ids[2]), PlaceId(3), None, at);
    let c = crate::daily::illness_contacts(&st, site());
    assert_eq!(
        c.get(&ids[0]),
        Some(&vec![(ill, 2)]),
        "two carriers in the room, one of them in a scene"
    );
    assert_eq!(
        c.get(&ids[1]),
        Some(&vec![(ill, 1)]),
        "each carrier is exposed to the other"
    );
}
