use super::*;

fn body(age: f64, phase: u8) -> FocusBody {
    FocusBody {
        person: None,
        species: SpeciesId(1),
        age_years: age,
        phase,
        medium: Medium::Land,
        speech: true,
        fire: true,
        speed_ms: None,
    }
}
fn req(people: u64, b: FocusBody) -> PatchRequest {
    PatchRequest {
        seed: WorldSeed(7),
        minute: 1000,
        place_key: "p1".to_string(),
        people_here: people,
        lit_streets: false,
        body: b,
        roster: vec![RosterRow {
            species: SpeciesId(1),
            count: 1000,
            medium: Medium::Land,
            lifespan_y: None,
            speed_ms: None,
        }],
        contacts: Vec::new(),
        spot: Some((100.0, 205.0)),
        eco: None,
    }
}
fn open_land() -> PatchGround {
    PatchGround::flat(Tile::Open, PatchBiome::Grassland, 15.0)
}

#[test]
fn largest_remainder_spec_case() {
    let w = vec![
        ("a".to_string(), 700),
        ("b".to_string(), 200),
        ("c".to_string(), 100),
    ];
    let s = split_largest_remainder(57, &w);
    assert_eq!(s.iter().sum::<u64>(), 57);
    assert_eq!(s[0], 40);
}

#[test]
fn go_walks_70_m_a_minute_and_stops_at_150() {
    let mut r = req(0, body(30.0, 3));
    r.roster.clear();
    let mut run = PatchRun::open(&r, open_land(), None).expect("open");
    let (x0, y0) = run.focus_xy().expect("focus");
    run.go(0.0, 150.0).expect("go");
    run.step(1, &NoSky).expect("step");
    let (x1, y1) = run.focus_xy().expect("focus");
    assert!((x1 - x0 - 70.0).abs() < 1e-6 && (y1 - y0).abs() < 1e-9);
    run.step(5, &NoSky).expect("step");
    let (x2, _) = run.focus_xy().expect("focus");
    assert!((x2 - x0 - 150.0).abs() < 0.5 + 1e-9);
    assert!(!run.walking());
}

#[test]
fn gate_adult_and_infant() {
    let run = PatchRun::open(&req(0, body(30.0, 3)), open_land(), None).expect("open");
    for a in [
        PatchAction::Walk,
        PatchAction::Speak,
        PatchAction::Carry,
        PatchAction::UseTool,
        PatchAction::MakeFire,
    ] {
        assert_eq!(run.can_do(a), Ok(()));
    }
    assert_eq!(run.can_do(PatchAction::Swim), Err(GateReason::NoWater));
    let mut baby = PatchRun::open(&req(0, body(0.5, 0)), open_land(), None).expect("open");
    for a in [
        PatchAction::Walk,
        PatchAction::Swim,
        PatchAction::Speak,
        PatchAction::Carry,
        PatchAction::UseTool,
        PatchAction::MakeFire,
    ] {
        assert!(baby.can_do(a).is_err());
    }
    assert!(baby.go(0.0, 10.0).is_err());
}

#[test]
fn same_seed_same_fingerprint_and_resume_is_exact() {
    let r = req(500, body(30.0, 3));
    let mut a = PatchRun::open(&r, open_land(), None).expect("open");
    let mut b = PatchRun::open(&r, open_land(), None).expect("open");
    assert!(a.alive() > 1);
    a.step(300, &NoSky).expect("step");
    b.step(120, &NoSky).expect("step");
    let saved = b.dump();
    let mut b2 = PatchRun::open(&r, open_land(), Some(saved)).expect("resume");
    b2.step(180, &NoSky).expect("step");
    assert_eq!(a.fingerprint().expect("fp"), b2.fingerprint().expect("fp"));
    let mut other = r.clone();
    other.place_key = "p2".to_string();
    assert!(PatchRun::open(&other, open_land(), Some(a.dump())).is_err());
}

#[test]
fn city_walk_never_ends_inside_a_house() {
    let mut g = PatchGround::flat(Tile::Street, PatchBiome::Grassland, 15.0);
    for y in 0..GRID {
        for x in 0..GRID {
            if x % 4 != 0 && y % 4 != 0 {
                g.set(x, y, Tile::House);
            }
        }
    }
    let mut r = req(200_000, body(30.0, 3));
    r.spot = Some((205.0, 205.0));
    let mut run = PatchRun::open(&r, g, None).expect("open");
    for bearing in [0.0, 37.0, 90.0, 143.0, 200.0, 270.0, 311.0] {
        let _ = run.go(bearing, 300.0);
        for _ in 0..12 {
            if !run.body_alive() {
                return;
            }
            run.step(1, &NoSky).expect("step");
            let (x, y) = run.focus_xy().expect("focus");
            assert!(run.ground.passable(Medium::Land, x, y), "at {x},{y}");
        }
    }
}

#[test]
fn no_roster_means_no_fauna_and_towns_have_no_big_predators() {
    let mut r = req(0, body(30.0, 3));
    r.roster.clear();
    assert!(population(&r, &open_land()).is_empty());
    let town = population(&req(5000, body(30.0, 3)), &open_land());
    assert!(town.iter().all(|g| g.eats.is_empty()));
    let total: u32 = town.iter().filter(|g| !g.mind).map(|g| g.count).sum();
    assert!(total <= MAX_FAUNA);
    assert_eq!(
        town.iter().filter(|g| g.mind).map(|g| g.count).sum::<u32>(),
        120
    );
}

#[test]
fn slice_hides_what_is_behind_a_wall_and_step_limit_holds() {
    let mut run = PatchRun::open(&req(50, body(30.0, 3)), open_land(), None).expect("open");
    assert!(run.step(1441, &NoSky).is_err());
    let s = run.perceive(&NoSky).expect("slice");
    assert_eq!(s.warmth, 3);
    assert_eq!(s.phase, None);
    assert!(
        s.sees.iter().all(|x| x.via != Via::Seen),
        "no light known: nothing is seen"
    );
    assert!((npp_miami(1000.0, 15.0) - 1457.0).abs() < 5.0);
    assert!((water_rel(15.0) - 1.0).abs() < 1e-12);
}

#[test]
fn advance_steps_an_open_patch_with_the_world_clock_split_free() {
    use crate::state::{SiteState, WorldState};
    use we_core::id::{CellId, SiteId};
    use we_core::time::{Instant, Minute};
    let site = SiteId {
        cell: CellId(1),
        nth: 0,
    };
    let make = || {
        let now = Instant::from_minute(Minute(1000));
        let mut st = WorldState::new(WorldSeed(7), now);
        let mut s = SiteState::new(site, 45.0, 10.0, now);
        let r = req(0, body(30.0, 3));
        s.patch = Some(PatchRun::open(&r, open_land(), None).expect("open"));
        st.add_site(s);
        st
    };
    let or = crate::oracles::WorldOracles::bare();
    let mut one = make();
    crate::daily::advance_minutes(&mut one, &or, &mut crate::action::NoExecutor, 2000)
        .expect("advance");
    let run = one
        .sites
        .get(site)
        .and_then(|s| s.patch.as_ref())
        .expect("patch");
    assert!(run.minute == 2000 || !run.body_alive());
    let mut two = make();
    crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 333)
        .expect("advance");
    crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 1667)
        .expect("advance");
    let a = one
        .sites
        .get(site)
        .and_then(|s| s.patch.as_ref())
        .expect("patch");
    let b = two
        .sites
        .get(site)
        .and_then(|s| s.patch.as_ref())
        .expect("patch");
    assert_eq!(a.minute, b.minute);
    assert_eq!(a.creatures.len(), b.creatures.len());
}

#[test]
fn patch_observations_are_reported_per_day_whatever_the_split() {
    use crate::events::SimEvent;
    use crate::state::{SiteState, WorldState};
    use we_core::id::{CellId, SiteId};
    use we_core::time::{Instant, Minute};
    let site = SiteId {
        cell: CellId(1),
        nth: 0,
    };
    let make = || {
        let now = Instant::from_minute(Minute(1000));
        let mut st = WorldState::new(WorldSeed(8), now);
        let mut s = SiteState::new(site, 45.0, 10.0, now);
        s.patch = Some(PatchRun::open(&req(0, body(30.0, 3)), open_land(), None).expect("open"));
        st.add_site(s);
        st
    };
    let or = crate::oracles::WorldOracles::bare();
    let seen = |ev: &[SimEvent]| {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::PatchObserved { count, .. } => Some(*count),
                _ => None,
            })
            .collect::<Vec<u32>>()
    };
    let mut one = make();
    let a = crate::daily::advance_minutes(&mut one, &or, &mut crate::action::NoExecutor, 3000)
        .expect("advance");
    let mut two = make();
    let mut b = crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 333)
        .expect("advance");
    b.extend(
        crate::daily::advance_minutes(&mut two, &or, &mut crate::action::NoExecutor, 2667)
            .expect("advance"),
    );
    assert_eq!(seen(&a), seen(&b));
    assert_eq!(
        one.fingerprint().expect("fp"),
        two.fingerprint().expect("fp")
    );
}
