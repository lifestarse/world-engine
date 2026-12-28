//! Tests of how hazards hit buildings and people: collapse, threat, wounds, flight from fire, lost homes and roof strikes.

use super::*;
use we_contracts::env::GroundHarm;

/// Review fix (spec-body-env:SPEC5-05, s10 9.8): the building class of a place decides its quake,
/// wind and ember behaviour, its roof class the ash collapse; light timber keeps the event's
/// own (timber) share.
#[test]
pub(super) fn building_classes_meet_hazards_differently() {
    use we_environ::dwelling::{RoofMat, WallMat};
    let n = 400;
    let timber = buildings(n, BuildingClass::Timber, RoofClass::Timber);
    let classes = [
        BuildingClass::Timber,
        BuildingClass::Earthen,
        BuildingClass::Masonry,
        BuildingClass::Concrete,
    ];
    let of = |class: BuildingClass, ev: &HazardEvent| {
        hit_by(&buildings(n, class, RoofClass::Timber), ev)
    };
    // the count of a class against its expected share (4 sigma)
    let near = |what: &str, got: usize, share: f64| {
        let e = share * n as f64;
        assert!(
            (got as f64 - e).abs() < 4.0 * e.sqrt() + 2.0,
            "{what}: {got} of {n} at share {share}"
        );
    };
    let collapse_share = crate::physics::quake::collapse_share;
    let mmi = 8.5;
    let share = round_to(collapse_share(mmi), 4);
    let quake = ev_at(
        "quake.d3.0",
        3,
        600,
        1,
        HazardKind::Quake {
            mw: 6.5,
            dist_km: 20.0,
            mmi,
            collapse: share,
            main: true,
            level: 2,
        },
    );
    let [t_q, e_q, m_q, c_q] = classes.map(|c| of(c, &quake).0);
    assert!(
        e_q > m_q && m_q > t_q && t_q > c_q,
        "quake collapses: earthen {e_q}, masonry {m_q}, timber {t_q}, concrete {c_q}"
    );
    // light timber has the event's share, the others shift the intensity (+2, +1, -1)
    near("quake timber", t_q, share);
    near("quake earthen", e_q, collapse_share(mmi + 2.0));
    near("quake masonry", m_q, collapse_share(mmi + 1.0));
    near("quake concrete", c_q, collapse_share(mmi - 1.0));
    // a gust at the timber median (132 mph): earth walls mostly fail, masonry and concrete mostly stand
    let gust_ms = 132.0 * MPH;
    let storm = ev_at(
        "storm.d3.0",
        3,
        600,
        60,
        HazardKind::Storm {
            gust_ms,
            level: 3,
            trees: 0.0,
            cover: 0.0,
        },
    );
    let [t_s, e_s, m_s, c_s] = classes.map(|c| of(c, &storm).0);
    assert!(
        e_s > t_s && t_s > n as usize / 4 && m_s < t_s / 4 && m_s > c_s,
        "storm at the timber median: earthen {e_s}, timber {t_s}, masonry {m_s}, concrete {c_s}"
    );
    near("storm timber", t_s, 0.5);
    near(
        "storm earthen",
        e_s,
        wind_fragility(gust_ms, 110.0 * MPH, 0.1),
    );
    near(
        "storm masonry",
        m_s,
        wind_fragility(gust_ms, 152.0 * MPH, 0.1),
    );
    near(
        "storm concrete",
        c_s,
        wind_fragility(gust_ms, 200.0 * MPH, 0.1),
    );
    let ash = ev_at(
        "eruption.d3.0",
        3,
        600,
        60,
        HazardKind::Eruption {
            vei: 5.0,
            dist_km: 30.0,
            wet: false,
            ash_m: 0.2,
            collapse: round_to(
                crate::physics::volcano::ash_collapse_share(0.2, 9.80665, false, RoofClass::Timber),
                4,
            ),
            pyro: false,
            death: 0.0,
        },
    );
    let (t_a, _) = of(BuildingClass::Timber, &ash);
    let (s_a, _) = hit_by(&buildings(n, BuildingClass::Timber, RoofClass::Sap), &ash);
    assert!(
        s_a > 4 * t_a.max(1),
        "ash 0.2 m: sheet roofs {s_a}, timber roofs {t_a}"
    );
    let bldg_p = 0.8;
    let front = ev_at(
        "wildfire_reach.d3.wf1",
        3,
        600,
        1440,
        HazardKind::WildfireReach {
            fire: "wf1".into(),
            fuel: Fuel::Grass,
            moisture: 5.0,
            ros: 0.5,
            bearing: 90.0,
            bldg_p,
        },
    );
    let [t_f, e_f, m_f, c_f] = classes.map(|c| of(c, &front).1);
    // same places and dice, same factor: earth and masonry walls catch in exactly the same houses
    assert_eq!(e_f, m_f);
    assert!(
        t_f > e_f && m_f > c_f && c_f > 0,
        "embers: timber {t_f}, earthen {e_f}, masonry {m_f}, concrete {c_f}"
    );
    near("embers timber", t_f, bldg_p);
    near("embers earthen", e_f, bldg_p * 0.5);
    near("embers concrete", c_f, bldg_p * 0.2);
    // wall and roof materials map onto the classes
    for (wall, class) in [
        (WallMat::Log, BuildingClass::Timber),
        (WallMat::Wattle, BuildingClass::Timber),
        (WallMat::Adobe, BuildingClass::Earthen),
        (WallMat::Turf, BuildingClass::Earthen),
        (WallMat::Stone, BuildingClass::Masonry),
        (WallMat::Brick, BuildingClass::Masonry),
        (WallMat::Concrete, BuildingClass::Concrete),
    ] {
        assert_eq!(BuildingClass::of_wall(wall), class, "{wall:?}");
    }
    for (roof, class) in [
        (RoofMat::Metal, RoofClass::Sap),
        (RoofMat::Concrete, RoofClass::RcOld),
        (RoofMat::Thatch, RoofClass::Timber),
        (RoofMat::Bark, RoofClass::Timber),
        (RoofMat::Shingles, RoofClass::Timber),
        (RoofMat::Tiles, RoofClass::Timber),
        (RoofMat::Turf, RoofClass::Timber),
        (RoofMat::Earth, RoofClass::Timber),
    ] {
        assert_eq!(roof_class_of(roof), class, "{roof:?}");
    }
    // a place without its class, roof or ground is rejected, not read as light timber on bare ground
    let full = serde_json::to_value(timber[0]).unwrap();
    assert_eq!(
        serde_json::from_value::<PlaceInfo>(full.clone()).unwrap(),
        timber[0]
    );
    for key in ["class", "roof", "ground_burns"] {
        let mut v = full.clone();
        assert!(
            v.as_object_mut().unwrap().remove(key).is_some(),
            "{key} is written"
        );
        assert!(
            serde_json::from_value::<PlaceInfo>(v).is_err(),
            "a place without {key} must be rejected"
        );
    }
}

/// Review fix (spec-mind-perc:F4): the daily pass reports the threat an event posed to each person
/// it caught and did not kill (the world's fear input): the collapse lethality in a collapsed
/// house, the chance to die of a home fire in a burning one, nothing out of harm's way.
#[test]
pub(super) fn daily_reports_the_threat_to_people_caught() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let (places, people, _) = town();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let threats = |ev: HazardEvent| {
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let dead: BTreeSet<PersonId> = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::Death { person, .. } = e {
                    Some(*person)
                } else {
                    None
                }
            })
            .collect();
        let th: std::collections::BTreeMap<PersonId, f64> = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::Threat {
                    event,
                    person,
                    lethality,
                } = e
                {
                    (*event == ev.id).then_some((*person, *lethality))
                } else {
                    None
                }
            })
            .collect();
        (th, dead)
    };
    let quake = ev_at(
        "quake.d3.0",
        3,
        600,
        1,
        HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 4,
        },
    );
    let (th, dead) = threats(quake);
    for p in &people {
        let indoor = p.place != Some(PlaceId(1));
        match (indoor, dead.contains(&p.id)) {
            (_, true) => assert!(!th.contains_key(&p.id), "no threat for the dead {:?}", p.id),
            (true, false) => assert_eq!(
                th.get(&p.id),
                Some(&crate::physics::quake::COLLAPSE_LETHALITY),
                "{:?}",
                p.id
            ),
            (false, false) => assert!(
                !th.contains_key(&p.id),
                "outdoors a quake brings no collapse threat {:?}",
                p.id
            ),
        }
    }
    assert!(th.len() > 40, "{} threatened", th.len());
    let home = PlaceId(1000);
    let fire = ev_at(
        "house_fire.d3.0",
        3,
        600,
        60,
        HazardKind::HouseFire { place: home },
    );
    let (th, dead) = threats(fire);
    let at_home: BTreeSet<PersonId> = people
        .iter()
        .filter(|p| p.place == Some(home) && !dead.contains(&p.id))
        .map(|p| p.id)
        .collect();
    assert_eq!(th.keys().copied().collect::<BTreeSet<_>>(), at_home);
    assert!(th.values().all(|x| *x == HOME_FIRE_DEATH_P && *x > 0.0));
}

/// Review fix (spec-body-env:SPEC5-05, spec-mind-perc:F4): in a house that stands, the threat is the
/// collapse lethality times the collapse share of that house's own class (quake) or roof (ash), and
/// not the event's timber share. The daily pass and a scene agree on it.
#[test]
pub(super) fn threat_reads_the_collapse_share_of_the_building() {
    use crate::physics::quake::{collapse_share, COLLAPSE_LETHALITY};
    use crate::physics::volcano::ash_collapse_share;
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    // Checks 60 houses of one class and roof, one resident each, against the threat `standing`
    // expected in a house that did not collapse.
    let check = |ev: &HazardEvent, class: BuildingClass, roof: RoofClass, standing: f64| {
        let places = buildings(60, class, roof);
        let people: Vec<PersonInfo> = places
            .iter()
            .enumerate()
            .map(|(i, p)| PersonInfo {
                id: PersonId(i as u64),
                place: Some(p.id),
                home: p.home,
                height_m: 1.7,
                mass_kg: 70.0,
                alive: true,
                in_scene: false,
            })
            .collect();
        let ctx = SettlementCtx {
            site: &site,
            tables: &t,
            weather: &w,
            day_min: 1440,
            settle_km: 1.0,
            tech: TechTier::Iron,
            places: &places,
            people: &people,
            hearths: &[],
            dice: &d,
            params: &params,
        };
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let collapsed: BTreeSet<PlaceId> = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::PlaceDamaged {
                    event,
                    place,
                    damage,
                } = e
                {
                    (*event == ev.id && damage.level == 4).then_some(*place)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            collapsed.len() < places.len(),
            "{class:?} {roof:?}: no house stands"
        );
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let mut actors: Vec<SceneActor> = people
            .iter()
            .map(|p| SceneActor {
                person: p.id,
                place: p.place,
                height_m: p.height_m,
                mass_kg: p.mass_kg,
                alive: true,
                since: ev.day * 1440,
                threat: 0.0,
            })
            .collect();
        scene_resolve(
            &mut l,
            &ctx,
            (ev.day * 1440, (ev.day + 1) * 1440),
            &mut actors,
        );
        for (p, a) in people.iter().zip(&actors) {
            let down = p.place.is_some_and(|h| collapsed.contains(&h));
            let want = if down { COLLAPSE_LETHALITY } else { standing };
            assert_eq!(
                a.threat, want,
                "scene, {class:?} {roof:?} {:?}, collapsed {down}",
                p.id
            );
            let dead = fx
                .iter()
                .any(|e| matches!(e, WorldEffect::Death { person, .. } if *person == p.id));
            assert!(
                down || !dead,
                "{class:?} {roof:?} {:?} died in a standing house",
                p.id
            );
            let got: Vec<f64> = fx
                .iter()
                .filter_map(|e| {
                    if let WorldEffect::Threat {
                        event,
                        person,
                        lethality,
                    } = e
                    {
                        (*event == ev.id && *person == p.id).then_some(*lethality)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                got,
                if dead { vec![] } else { vec![want] },
                "daily, {class:?} {roof:?} {:?}, collapsed {down}",
                p.id
            );
        }
    };
    let mmi = 8.5;
    let collapse = round_to(collapse_share(mmi), 4);
    let quake = ev_at(
        "quake.d3.0",
        3,
        600,
        1,
        HazardKind::Quake {
            mw: 6.5,
            dist_km: 20.0,
            mmi,
            collapse,
            main: true,
            level: 2,
        },
    );
    check(
        &quake,
        BuildingClass::Timber,
        RoofClass::Timber,
        COLLAPSE_LETHALITY * collapse,
    );
    check(
        &quake,
        BuildingClass::Earthen,
        RoofClass::Timber,
        COLLAPSE_LETHALITY * round_to(collapse_share(mmi + 2.0), 4),
    );
    check(
        &quake,
        BuildingClass::Masonry,
        RoofClass::Timber,
        COLLAPSE_LETHALITY * round_to(collapse_share(mmi + 1.0), 4),
    );
    check(
        &quake,
        BuildingClass::Concrete,
        RoofClass::RcOld,
        COLLAPSE_LETHALITY * round_to(collapse_share(mmi - 1.0), 4),
    );
    // ash: the roof class decides, on top of the event's own death share
    let (ash_m, death) = (0.2, 0.01);
    let ash_share =
        |roof: RoofClass| round_to(ash_collapse_share(ash_m, site.g_m_s2, false, roof), 4);
    let ash = ev_at(
        "eruption.d3.0",
        3,
        600,
        60,
        HazardKind::Eruption {
            vei: 5.0,
            dist_km: 30.0,
            wet: false,
            ash_m,
            collapse: ash_share(RoofClass::Timber),
            pyro: false,
            death,
        },
    );
    assert!(ash_share(RoofClass::Sap) > 4.0 * ash_share(RoofClass::Timber));
    check(
        &ash,
        BuildingClass::Timber,
        RoofClass::Timber,
        death + COLLAPSE_LETHALITY * ash_share(RoofClass::Timber),
    );
    check(
        &ash,
        BuildingClass::Timber,
        RoofClass::Sap,
        death + COLLAPSE_LETHALITY * ash_share(RoofClass::Sap),
    );
}

/// Review fix (spec-mind-perc:F4, s10 3.10): the threat of a flood (fast and slow), a tsunami, a
/// storm and thunder, indoors and outdoors: the daily pass reports it for every survivor and a scene
/// reads the same figure.
#[test]
pub(super) fn threat_of_water_storm_and_thunder() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(4);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let (house, field) = (PlaceId(100), PlaceId(1));
    let places = [
        PlaceInfo {
            id: field,
            indoor: false,
            home: None,
            ground_burns: true,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: house,
            indoor: true,
            home: Some(house),
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
    ];
    // twenty people in the house and twenty in the field, half of each short (lightning reads the height)
    let people: Vec<PersonInfo> = (0..40u64)
        .map(|k| PersonInfo {
            id: PersonId(k),
            place: Some(if k % 2 == 0 { house } else { field }),
            home: Some(house),
            height_m: if k % 4 < 2 { 1.2 } else { 1.8 },
            mass_kg: 60.0,
            alive: true,
            in_scene: false,
        })
        .collect();
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    // `indoor` and `outdoor` (by height) are the expected lethalities; 0 means no threat at all
    let check = |data: HazardKind, indoor: f64, outdoor: &dyn Fn(f64) -> f64| {
        let ev = ev_at(&format!("{}.d3.all", data.code()), 3, 600, 60, data);
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let fx = daily(&mut l, &ctx, ev.day);
        let mut l = HazardLedger::new();
        l.events.push(ev.clone());
        let mut actors: Vec<SceneActor> = people
            .iter()
            .map(|p| SceneActor {
                person: p.id,
                place: p.place,
                height_m: p.height_m,
                mass_kg: p.mass_kg,
                alive: true,
                since: ev.day * 1440,
                threat: 0.0,
            })
            .collect();
        scene_resolve(
            &mut l,
            &ctx,
            (ev.day * 1440, (ev.day + 1) * 1440),
            &mut actors,
        );
        let mut survivors = [0, 0];
        for (p, a) in people.iter().zip(&actors) {
            let inside = p.place == Some(house);
            let want = if inside { indoor } else { outdoor(p.height_m) };
            assert_eq!(
                a.threat, want,
                "scene, {:?}, {:?}, inside {inside}",
                ev.data, p.id
            );
            let dead = fx
                .iter()
                .any(|e| matches!(e, WorldEffect::Death { person, .. } if *person == p.id));
            let got: Vec<f64> = fx
                .iter()
                .filter_map(|e| {
                    if let WorldEffect::Threat {
                        event,
                        person,
                        lethality,
                    } = e
                    {
                        (*event == ev.id && *person == p.id).then_some(*lethality)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                got,
                if dead || want == 0.0 {
                    vec![]
                } else {
                    vec![want]
                },
                "daily, {:?}, {:?}, inside {inside}, dead {dead}",
                ev.data,
                p.id
            );
            survivors[usize::from(inside)] += usize::from(!dead);
        }
        assert!(
            survivors.iter().all(|n| *n > 0),
            "{:?}: survivors outdoors and indoors {survivors:?}",
            ev.data
        );
    };
    // the same depth, rising fast and slowly
    let depth_m = 2.5;
    let (fast, slow) = (drown_share(depth_m, true), drown_share(depth_m, false));
    assert!(fast > 2.0 * slow && slow > 0.0, "fast {fast}, slow {slow}");
    check(
        HazardKind::Flood {
            depth_m,
            rise_m_h: 0.8,
            fast: true,
            onset: true,
            flow_ms: 1.0,
        },
        fast,
        &|_| fast,
    );
    check(
        HazardKind::Flood {
            depth_m,
            rise_m_h: 0.1,
            fast: false,
            onset: true,
            flow_ms: 1.0,
        },
        slow,
        &|_| slow,
    );
    check(
        HazardKind::Tsunami {
            wave_m: 3.0,
            death: 0.3,
        },
        0.3,
        &|_| 0.3,
    );
    // falling trees reach only people outdoors; the gust is far below any wall collapse
    let (trees, cover) = (0.4, 0.5);
    check(
        HazardKind::Storm {
            gust_ms: 30.0,
            level: 1,
            trees,
            cover,
        },
        0.0,
        &|h| trees * cover * crush_lethality(h, 60.0),
    );
    // a strike reaches only people outdoors, the taller the likelier, and kills one in ten it hits
    let ng = 0.324;
    check(HazardKind::Thunder { hours: 6, ng }, 0.0, &|h| {
        ng * strike_area_km2(h) * STRIKE_DEATH
    });
}

pub(super) fn mixed_places() -> Vec<PlaceInfo> {
    vec![
        PlaceInfo {
            id: HALL,
            indoor: true,
            home: Some(HALL),
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: ROOM,
            indoor: true,
            home: Some(HALL),
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: YARD,
            indoor: false,
            home: Some(HALL),
            ground_burns: true,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: FIELD,
            indoor: false,
            home: None,
            ground_burns: true,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: SQUARE,
            indoor: false,
            home: None,
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: SHOP,
            indoor: true,
            home: None,
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
    ]
}

pub(super) fn person_at(id: u64, place: PlaceId, home: Option<PlaceId>) -> PersonInfo {
    PersonInfo {
        id: PersonId(id),
        place: Some(place),
        home,
        height_m: 1.7,
        mass_kg: 70.0,
        alive: true,
        in_scene: false,
    }
}

/// One calm day (day 5) in which only the given event happens, over a prepared ledger.
pub(super) fn day5(
    l: HazardLedger,
    places: &[PlaceInfo],
    people: &[PersonInfo],
    data: HazardKind,
) -> (Vec<WorldEffect>, HazardLedger) {
    calm_day(l, places, people, ev_at("only.d5.x", 5, 600, 60, data))
}

/// The calm day of `ev` in which nothing else happens, over a prepared ledger.
pub(super) fn calm_day(
    mut l: HazardLedger,
    places: &[PlaceInfo],
    people: &[PersonInfo],
    ev: HazardEvent,
) -> (Vec<WorldEffect>, HazardLedger) {
    let day = ev.day;
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(5);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places,
        people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    l.state.day = Some(day - 1);
    l.events.push(ev);
    let fx = daily(&mut l, &ctx, day);
    (fx, l)
}

pub(super) fn front(bldg_p: f64) -> HazardKind {
    HazardKind::WildfireReach {
        fire: "wf1".into(),
        fuel: Fuel::Grass,
        moisture: 5.0,
        ros: 0.5,
        bearing: 90.0,
        bldg_p,
    }
}

/// Every flight of the effects: who, and the home they lost by it.
pub(super) fn flights(fx: &[WorldEffect]) -> Vec<(u64, Option<Displaced>)> {
    fx.iter()
        .filter_map(|e| {
            if let WorldEffect::Fled {
                person, displaced, ..
            } = e
            {
                Some((person.0, *displaced))
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn displaced_ids(fx: &[WorldEffect]) -> Vec<u64> {
    fx.iter()
        .filter_map(|e| {
            if let WorldEffect::Displaced { person, .. } = e {
                Some(person.0)
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn harmed_ids(fx: &[WorldEffect]) -> BTreeSet<u64> {
    fx.iter()
        .filter_map(|e| match e {
            WorldEffect::Wound { person, .. } | WorldEffect::Death { person, .. } => Some(person.0),
            _ => None,
        })
        .collect()
}

/// stubs:S12: a flight from a burning place that is not the home (field, own yard) keeps the home;
/// a homeless person flees too, with no invented home.
#[test]
pub(super) fn flight_from_a_burning_field_keeps_the_home() {
    let people = [
        person_at(1, FIELD, Some(HALL)),
        person_at(2, FIELD, None),
        person_at(3, YARD, Some(HALL)),
        person_at(4, HALL, Some(HALL)),
    ];
    let (fx, l) = day5(HazardLedger::new(), &mixed_places(), &people, front(0.0));
    assert_eq!(
        flights(&fx),
        vec![(1, None), (2, None), (3, None)],
        "{fx:?}"
    );
    assert!(
        l.fled.is_empty() && l.displaced.is_empty(),
        "{:?} {:?}",
        l.fled,
        l.displaced
    );
    assert!(displaced_ids(&fx).is_empty(), "{fx:?}");
}

/// A flight from the burning home, or from a room of it, still costs the home and is kept.
#[test]
pub(super) fn flight_from_the_burning_home_displaces() {
    let people = [
        person_at(1, HALL, Some(HALL)),
        person_at(2, ROOM, Some(HALL)),
        person_at(3, SHOP, Some(HALL)),
    ];
    let (fx, l) = day5(HazardLedger::new(), &mixed_places(), &people, front(1.0));
    let lost = Displaced {
        day: 5,
        cause: HazardCause::Wildfire,
        home: Some(HALL),
    };
    assert_eq!(
        flights(&fx),
        vec![(1, Some(lost)), (2, Some(lost)), (3, None)],
        "{fx:?}"
    );
    assert_eq!(
        l.fled,
        std::collections::BTreeMap::from([(PersonId(1), lost), (PersonId(2), lost)])
    );
    // the house burnt down, so its absent resident is displaced as well
    assert_eq!(displaced_ids(&fx), vec![1, 2, 3], "{fx:?}");
}

/// s10 3.10: a front burns the field and the yard, not the paved square; open ground burns with the
/// moisture of the front.
#[test]
pub(super) fn wildfire_front_burns_open_ground_only() {
    use we_contracts::scales::PlaceKind;
    let (fx, _) = day5(
        HazardLedger::new(),
        &mixed_places(),
        &[person_at(1, SQUARE, Some(HALL))],
        front(0.0),
    );
    let burning: Vec<(PlaceId, Fuel, f64)> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::PlaceBurning { place, burning, .. } = e {
                Some((*place, burning.fuel, burning.moisture_pct))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        burning,
        vec![(YARD, Fuel::Grass, 5.0), (FIELD, Fuel::Grass, 5.0)]
    );
    let damaged: Vec<(PlaceId, u8)> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::PlaceDamaged { place, damage, .. } = e {
                Some((*place, damage.level))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(damaged, vec![(YARD, 2), (FIELD, 2)]);
    assert!(flights(&fx).is_empty(), "nobody flees the square: {fx:?}");
    assert!([PlaceKind::Field, PlaceKind::Yard, PlaceKind::Forest]
        .into_iter()
        .all(ground_burns));
    assert!(![
        PlaceKind::Street,
        PlaceKind::Market,
        PlaceKind::Station,
        PlaceKind::Pier,
        PlaceKind::Water
    ]
    .into_iter()
    .any(ground_burns));
}

/// Lightning and falling trees hit the person in the open and spare the one under a roof.
#[test]
pub(super) fn thunder_and_storm_trees_hit_only_outdoors() {
    let people = [
        person_at(1, FIELD, Some(HALL)),
        person_at(2, HALL, Some(HALL)),
        person_at(3, SQUARE, None),
        person_at(4, SHOP, None),
    ];
    let thunder = HazardKind::Thunder { hours: 3, ng: 1e6 };
    let trees = HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    for data in [thunder, trees] {
        let (fx, _) = day5(HazardLedger::new(), &mixed_places(), &people, data.clone());
        assert_eq!(harmed_ids(&fx), BTreeSet::from([1, 3]), "{data:?}: {fx:?}");
    }
}

/// space-place-graph#0: an event meets each person where he is when it starts, whatever place the settlement
/// has for him; it does not reach who is away. Thunder that struck nobody is not told, a strike is.
#[test]
pub(super) fn an_event_meets_people_where_they_are_at_its_minute() {
    let people = [
        person_at(1, HALL, Some(HALL)),
        person_at(2, FIELD, Some(HALL)),
        person_at(3, FIELD, Some(HALL)),
    ];
    let site = Site::flat(Biome::Grassland);
    let (t, d, params) = (no_tables(), dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let places = mixed_places();
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let run = |minute: i64, data: HazardKind| {
        let mut l = HazardLedger::new();
        l.state.day = Some(4);
        l.events.push(ev_at("only.d5.x", 5, minute, 60, data));
        // The first is in the field from noon on, the second until noon; the third has gone.
        let stands = |p: &PersonInfo, at: AbsMinute| match (p.id.0, at < 5 * 1440 + 720) {
            (1, true) | (2, false) => PersonSpot::In(HALL),
            (3, _) => PersonSpot::Away,
            _ => PersonSpot::In(FIELD),
        };
        let fx = daily_at(&mut l, &ctx, 5, &stands);
        let met: Vec<u64> = l.applied["only.d5.x"].iter().map(|p| p.0).collect();
        assert_eq!(met, [1, 2], "who is away is not met");
        (
            harmed_ids(&fx),
            fx.iter().any(|e| matches!(e, WorldEffect::Rumour { .. })),
        )
    };
    let trees = HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    let thunder = |ng: f64| HazardKind::Thunder { hours: 1, ng };
    for data in [trees, thunder(1e6)] {
        assert_eq!(
            run(600, data.clone()),
            (BTreeSet::from([2]), true),
            "{data:?}"
        );
        assert_eq!(
            run(840, data.clone()),
            (BTreeSet::from([1]), true),
            "{data:?}"
        );
    }
    assert_eq!(
        run(840, thunder(0.0)),
        (BTreeSet::new(), false),
        "thunder that struck nobody is weather"
    );
}

/// A person away from a destroyed home loses it without being hurt by its collapse.
#[test]
pub(super) fn absent_resident_of_a_destroyed_home_is_displaced_unhurt() {
    let (places, people, _) = town();
    let quake = HazardKind::Quake {
        mw: 7.0,
        dist_km: 10.0,
        mmi: 7.5,
        collapse: 1.0,
        main: true,
        level: 3,
    };
    let (fx, _) = day5(HazardLedger::new(), &places, &people, quake);
    let away: BTreeSet<u64> = people
        .iter()
        .filter(|p| p.place != p.home)
        .map(|p| p.id.0)
        .collect();
    assert_eq!(away.len(), 40);
    let displaced: BTreeSet<u64> = displaced_ids(&fx).into_iter().collect();
    assert!(away.is_subset(&displaced), "{fx:?}");
    let harmed = harmed_ids(&fx);
    assert!(!harmed.is_empty(), "the collapse hurts people at home");
    assert!(harmed.is_disjoint(&away), "{harmed:?}");
}

/// Old light damage of the home place does not hide a room wrecked today; a wrecked yard is not a
/// wrecked home.
#[test]
pub(super) fn wrecked_room_displaces_and_wrecked_yard_does_not() {
    let people = [person_at(1, SQUARE, Some(HALL))];
    let burning = |id: PlaceId| {
        let mut l = HazardLedger::new();
        l.damage.insert(
            HALL,
            PlaceDamage {
                level: 1,
                cause: HazardCause::Storm,
                day: 2,
            },
        );
        l.burning.insert(
            id,
            BurningPlace {
                fuel: Fuel::Timber,
                area_m2: None,
                moisture_pct: 10.0,
                day: 5,
                until: 6 * 1440,
            },
        );
        l
    };
    let (fx, _) = day5(burning(ROOM), &mixed_places(), &people, front(0.0));
    assert_eq!(displaced_ids(&fx), vec![1], "{fx:?}");
    // a slide buries the yard alone
    let yard: Vec<PlaceInfo> = mixed_places()
        .into_iter()
        .filter(|p| p.id == YARD)
        .collect();
    let (fx, l) = day5(
        HazardLedger::new(),
        &yard,
        &people,
        HazardKind::Landslide { n: 1, roll: 0.5 },
    );
    assert_eq!(damage_of(&l, YARD).map(|d| d.level), Some(4));
    assert!(displaced_ids(&fx).is_empty(), "{fx:?}");
}

/// Roof strikes choose among buildings: each workshop without a home is its own building, and
/// outdoor places are none.
#[test]
pub(super) fn roof_strike_counts_homeless_buildings_one_by_one() {
    let site = Site::flat(Biome::Grassland);
    let t = no_tables();
    let d = dice(21);
    let params = HazardParams::default();
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let shop2 = PlaceId(31);
    let places = [
        PlaceInfo {
            id: SHOP,
            indoor: true,
            home: None,
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: shop2,
            indoor: true,
            home: None,
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
        PlaceInfo {
            id: FIELD,
            indoor: false,
            home: None,
            ground_burns: true,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        },
    ];
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 0.01,
        tech: TechTier::Iron,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let mut l = HazardLedger::new();
    let mut struck = Vec::new();
    for day in 0..200i64 {
        // repaired since: a ruin is no roof
        l.damage.clear();
        l.events.push(ev_at(
            &format!("lightning_fire.d{day}.h12"),
            day,
            750,
            60,
            HazardKind::LightningFire { roll: 0.5 },
        ));
        struck.extend(daily(&mut l, &ctx, day).into_iter().filter_map(|e| {
            if let WorldEffect::PlaceBurning { place, .. } = e {
                Some(place)
            } else {
                None
            }
        }));
    }
    assert_eq!(struck.len(), 200, "every strike lands on a building");
    let first = struck.iter().filter(|p| **p == SHOP).count();
    assert!(
        (60..=140).contains(&first),
        "{first} of 200 on the first of two equal buildings"
    );
    assert!(
        struck.iter().all(|p| *p == SHOP || *p == shop2),
        "{struck:?}"
    );
}

/// What an event did to open ground: the place and the harm.
fn ground(fx: &[WorldEffect]) -> Vec<(PlaceId, GroundHarm)> {
    fx.iter()
        .filter_map(|e| {
            if let WorldEffect::GroundStruck { place, harm, .. } = e {
                Some((*place, *harm))
            } else {
                None
            }
        })
        .collect()
}

/// plots-and-ground: the second day of a flood that is no deeper than the first damages nothing more, but its water
/// stands on the ground all the same.
#[test]
pub(super) fn a_flood_no_deeper_than_yesterday_still_wets_the_ground() {
    let mut l = HazardLedger::new();
    l.flood_day = Some(4);
    l.flood_m = 2.0;
    let data = HazardKind::Flood {
        depth_m: 1.0,
        rise_m_h: 0.1,
        fast: false,
        onset: false,
        flow_ms: 0.5,
    };
    let (fx, l) = calm_day(
        l,
        &mixed_places(),
        &[],
        ev_at("only.d5.x", 5, 600, 1440, data),
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, WorldEffect::PlaceDamaged { .. })),
        "{fx:?}"
    );
    let wet = GroundHarm::Flooded { depth_m: 1.0 };
    assert_eq!(ground(&fx), vec![(YARD, wet), (FIELD, wet), (SQUARE, wet)]);
    let from = 5 * 1440 + 600;
    assert_eq!(l.water.len(), 6, "rooms stand under water too");
    assert!(l
        .water
        .iter()
        .all(|w| (w.from, w.until, w.depth_m, w.flow_ms) == (from, from + 1440, 1.0, 0.5)));
    assert_eq!(
        [from - 1, from, from + 1439, from + 1440].map(|m| flood_at(&l, FIELD, m).is_some()),
        [false, true, true, false]
    );
    assert_eq!(floods_now(&l, from).len(), 6);
    // the water has run off by the end of the next day
    let (_, l) = calm_day(
        l,
        &mixed_places(),
        &[],
        ev_at("other.d6.x", 6, 0, 1, HazardKind::DroughtEnd { spi3: 0.0 }),
    );
    assert!(l.water.is_empty());
}

/// A field whose damage cannot rise any more is burnt again by the next front.
#[test]
pub(super) fn a_second_fire_strikes_the_same_field() {
    let mut l = HazardLedger::new();
    let (mut damaged, mut struck) = (0, 0);
    for day in [5, 9] {
        let (fx, after) = calm_day(
            l,
            &mixed_places(),
            &[],
            ev_at(
                &format!("wildfire_reach.d{day}.wf1"),
                day,
                600,
                60,
                front(0.0),
            ),
        );
        damaged += fx
            .iter()
            .filter(|e| matches!(e, WorldEffect::PlaceDamaged { place: FIELD, .. }))
            .count();
        struck += ground(&fx)
            .iter()
            .filter(|x| **x == (FIELD, GroundHarm::Burnt))
            .count();
        assert!(
            !ground(&fx).iter().any(|x| x.0 == SQUARE),
            "paved ground does not burn"
        );
        l = after;
    }
    assert_eq!((damaged, struck), (1, 2));
}

#[test]
pub(super) fn a_drought_strikes_no_ground_and_a_slide_buries_it() {
    let (fx, _) = day5(
        HazardLedger::new(),
        &mixed_places(),
        &[],
        HazardKind::Drought {
            loss: 0.5,
            spi3: -2.0,
        },
    );
    assert!(
        ground(&fx).is_empty()
            && fx
                .iter()
                .any(|e| matches!(e, WorldEffect::PriceShock { .. }))
    );
    let field: Vec<PlaceInfo> = mixed_places()
        .into_iter()
        .filter(|p| p.id == FIELD)
        .collect();
    let (fx, _) = day5(
        HazardLedger::new(),
        &field,
        &[],
        HazardKind::Landslide { n: 1, roll: 0.5 },
    );
    assert_eq!(ground(&fx), vec![(FIELD, GroundHarm::Buried)]);
}

/// A wave stands as deep as it is higher than the ground, and runs at the speed of a long wave of that depth.
#[test]
pub(super) fn a_wave_covers_the_ground_below_it() {
    let mut site = Site::flat(Biome::Grassland);
    site.elev_m = 2.0;
    let (t, d, params) = (no_tables(), dice(5), HazardParams::default());
    let w = FixedWeather(hour(15.0, 60.0), MonthClimate::default());
    let places = mixed_places();
    let ctx = SettlementCtx {
        site: &site,
        tables: &t,
        weather: &w,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &d,
        params: &params,
    };
    let wave = ev_at(
        "tsunami.d5.x",
        5,
        600,
        30,
        HazardKind::Tsunami {
            wave_m: 5.0,
            death: 0.1,
        },
    );
    let mut l = HazardLedger::new();
    let fx = strike(&mut l, &ctx, &|_, _| PersonSpot::Away, &wave, true);
    assert_eq!(ground(&fx).len(), 3);
    let row = flood_at(&l, SQUARE, wave.start).expect("water on the square");
    assert!(
        (row.depth_m - 3.0).abs() < 1e-12 && (row.flow_ms - (9.80665f64 * 3.0).sqrt()).abs() < 1e-9,
        "{row:?}"
    );
}
