use super::*;
use we_checks::DiceScope;
use we_core::id::WorldSeed;
use we_planet::Biome;

/// Calm, mild, dry weather every day: the stepper itself brings no event.
struct Calm;

impl WeatherSource for Calm {
    fn hours(&self, _day: WorldDay) -> Vec<HazardHour> {
        vec![HazardHour::calm(15.0, 60.0); 24]
    }
    fn month(&self, _day: WorldDay) -> MonthClimate {
        MonthClimate::default()
    }
}

const FIELD: PlaceId = PlaceId(1);
/// A resident without a home place.
const HOMELESS: PersonId = PersonId(999);

/// `homes` one-room houses with two people each, a field with three people, one person nowhere.
fn village(homes: u64) -> (Vec<PlaceInfo>, Vec<PersonInfo>) {
    let person = |id: PersonId, place: Option<PlaceId>| PersonInfo {
        id,
        place,
        home: place.filter(|p| *p != FIELD),
        height_m: 1.7,
        mass_kg: 70.0,
        alive: true,
        in_scene: false,
    };
    let mut places = vec![PlaceInfo {
        id: FIELD,
        indoor: false,
        home: None,
        ground_burns: true,
        class: BuildingClass::Timber,
        roof: RoofClass::Timber,
    }];
    let mut people = vec![person(HOMELESS, None)];
    people.extend((0..3).map(|k| person(PersonId(k), Some(FIELD))));
    for h in 0..homes {
        let home = PlaceId(100 + h);
        places.push(PlaceInfo {
            id: home,
            indoor: true,
            home: Some(home),
            ground_burns: false,
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        });
        people.extend((0..2).map(|k| person(PersonId(1000 + 10 * h + k), Some(home))));
    }
    (places, people)
}

fn dice() -> DiceSource {
    DiceSource::new(WorldSeed(4), DiceScope::Hazard)
}

/// Effects of settling `day` with the ledger last stepped on `seen` and one injected event.
fn settle(
    places: &[PlaceInfo],
    people: &[PersonInfo],
    seen: WorldDay,
    day: WorldDay,
    ev: &HazardEvent,
) -> Vec<WorldEffect> {
    settle_on(&Site::flat(Biome::Grassland), places, people, seen, day, ev)
}

/// `settle` on a given site.
fn settle_on(
    site: &Site,
    places: &[PlaceInfo],
    people: &[PersonInfo],
    seen: WorldDay,
    day: WorldDay,
    ev: &HazardEvent,
) -> Vec<WorldEffect> {
    let tables = HazardTables {
        year_days: 365.25,
        ..HazardTables::default()
    };
    let dice = dice();
    let params = HazardParams::default();
    let ctx = SettlementCtx {
        site,
        tables: &tables,
        weather: &Calm,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places,
        people,
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let mut l = HazardLedger::new();
    l.state.day = Some(seen);
    l.events.push(ev.clone());
    daily(&mut l, &ctx, day)
}

fn event(id: String, day: WorldDay, minute: i64, data: HazardKind) -> HazardEvent {
    HazardEvent {
        id,
        day,
        minute,
        dur_min: 5,
        near: true,
        start: day * 1440 + minute,
        data,
    }
}

fn threats(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeMap<PersonId, f64> {
    fx.iter()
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
        .collect()
}

fn dead(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeSet<PersonId> {
    fx.iter()
        .filter_map(|e| {
            if let WorldEffect::Death { event, person, .. } = e {
                (*event == ev.id).then_some(*person)
            } else {
                None
            }
        })
        .collect()
}

/// Review fix (spec-mind-perc:F4): a slide threatens the survivors of the places it hit and
/// nobody else, least of all a resident with no place.
#[test]
fn a_slide_threatens_only_the_places_it_hit() {
    let (places, people) = village(4);
    let (mut houses, mut fields) = (0, 0);
    for k in 0..60 {
        let data = match k % 3 {
            0 => HazardKind::Avalanche { n: 1, roll: 0.5 },
            1 => HazardKind::Landslide { n: 1, roll: 0.5 },
            _ => HazardKind::Mudflow { n: 1, roll: 0.5 },
        };
        let ev = event(format!("slide.{k}"), 3, 600, data);
        let fx = settle(&places, &people, 2, 3, &ev);
        let hit: Vec<PlaceId> = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::PlaceDamaged { event, place, .. } = e {
                    (*event == ev.id).then_some(*place)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(hit.len(), 1, "n = 1 hits one place: {hit:?}");
        let lethality = if hit[0] == FIELD {
            crate::physics::BURIAL_DEATH
        } else {
            COLLAPSE_LETHALITY
        };
        let dead = dead(&fx, &ev);
        let want: BTreeMap<PersonId, f64> = people
            .iter()
            .filter(|p| p.place == Some(hit[0]) && !dead.contains(&p.id))
            .map(|p| (p.id, lethality))
            .collect();
        assert_eq!(threats(&fx, &ev), want, "{} hit {hit:?}", ev.id);
        if hit[0] == FIELD {
            fields += 1;
        } else {
            houses += 1;
        }
    }
    assert!(
        houses > 0 && fields > 0,
        "{houses} houses and {fields} fields hit"
    );
}

/// Review fix (spec-mind-perc:F4): the catch-up after a long skip applies the harm of an old
/// event but brings no fear of it; an event that strikes on the settled day does, also one
/// whose `day` is the day before (a tsunami arriving after midnight).
#[test]
fn a_catch_up_brings_no_fear_of_old_events() {
    let (places, people) = village(30);
    let quake = |day: WorldDay| {
        event(
            format!("quake.d{day}.main"),
            day,
            600,
            HazardKind::Quake {
                mw: 7.5,
                dist_km: 5.0,
                mmi: 10.0,
                collapse: 1.0,
                main: true,
                level: 4,
            },
        )
    };
    let wounds = |fx: &[WorldEffect], ev: &HazardEvent| -> Vec<bool> {
        fx.iter()
            .filter_map(|e| {
                if let WorldEffect::Wound { event, fresh, .. } = e {
                    (*event == ev.id).then_some(*fresh)
                } else {
                    None
                }
            })
            .collect()
    };

    let old = quake(5);
    let fx = settle(&places, &people, 4, 205, &old);
    assert!(fx.iter().any(|e| matches!(e, WorldEffect::PlaceDamaged { event, damage, .. } if *event == old.id && damage.level == 4)), "the old quake still brings the houses down");
    let w = wounds(&fx, &old);
    assert!(!w.is_empty() && w.iter().all(|fresh| !fresh), "{w:?}");
    assert_eq!(threats(&fx, &old), BTreeMap::new());

    let today = quake(205);
    let fx = settle(&places, &people, 4, 205, &today);
    let w = wounds(&fx, &today);
    assert!(!w.is_empty() && w.iter().all(|fresh| *fresh), "{w:?}");
    assert!(
        threats(&fx, &today).len() > 30,
        "{:?}",
        threats(&fx, &today)
    );

    // quake at 23:20 on day 204, the wave arrives 60 minutes later, on day 205
    let wave = event(
        "tsunami.d204.main".into(),
        204,
        1460,
        HazardKind::Tsunami {
            wave_m: 3.0,
            death: 0.5,
            mw: 8.5,
        },
    );
    let fx = settle(&places, &people, 204, 205, &wave);
    assert_eq!(
        threats(&fx, &wave).len() + dead(&fx, &wave).len(),
        people.len()
    );
    assert!(!threats(&fx, &wave).is_empty());
}

/// Places an event brought down (level-4 damage).
fn down(fx: &[WorldEffect], ev: &HazardEvent) -> BTreeSet<PlaceId> {
    fx.iter()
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
        .collect()
}

/// Indoor places whose collapse roll for the event is under `share`.
fn rolled_down(places: &[PlaceInfo], ev: &HazardEvent, share: f64) -> BTreeSet<PlaceId> {
    places
        .iter()
        .filter(|p| p.indoor && u01(&dice(), (ev.id.as_str(), p.id, "col")) < share)
        .map(|p| p.id)
        .collect()
}

/// Review fix (s10 3.10): a roof that fell under the ash does not save anyone from the
/// pyroclastic flow, and the threat of the flow is certain death there too.
#[test]
fn a_fallen_roof_is_no_shelter_from_a_pyroclastic_flow() {
    let (mut places, people) = village(60);
    for p in &mut places {
        p.roof = RoofClass::Sap;
    }
    let eruption = |pyro: bool, death: f64| {
        event(
            "eruption.d3.0".into(),
            3,
            600,
            HazardKind::Eruption {
                vei: 4.5,
                dist_km: 4.0,
                wet: false,
                ash_m: 0.2,
                collapse: 0.03,
                pyro,
                death,
            },
        )
    };
    let ev = eruption(true, 1.0);
    let fx = settle(&places, &people, 2, 3, &ev);
    let fallen = down(&fx, &ev).len();
    assert!(fallen > 0 && fallen < 60, "{fallen} of 60 roofs fell");
    assert_eq!(dead(&fx, &ev).len(), people.len(), "everyone dies");
    assert!(fx.iter().all(
        |e| !matches!(e, WorldEffect::Death { cause, .. } if *cause != DeathCause::PyroclasticFlow)
    ));
    let params = HazardParams::default();
    assert_eq!(expected_lethality(&ev, true, true, 0.7, 1.7, &params), 1.0);
    assert_eq!(
        expected_lethality(&eruption(false, 0.0), true, true, 0.7, 1.7, &params),
        COLLAPSE_LETHALITY
    );
}

/// Review fix: the flight of a person without a home names no home (it used to say
/// `PlaceId(0)`); a resident's names their own.
#[test]
fn a_homeless_person_flees_from_no_home() {
    let (places, people) = village(3);
    let front = event(
        "wildfire_reach.d3.wf1".into(),
        3,
        600,
        HazardKind::WildfireReach {
            fire: "wf1".into(),
            fuel: Fuel::Grass,
            moisture: 5.0,
            ros: 0.5,
            bearing: 90.0,
            bldg_p: 1.0,
        },
    );
    let fx = settle(&places, &people, 2, 3, &front);
    let fled: BTreeMap<PersonId, Option<PlaceId>> = fx
        .iter()
        .filter_map(|e| {
            if let WorldEffect::Fled {
                person, displaced, ..
            } = e
            {
                Some((*person, displaced.and_then(|d| d.home)))
            } else {
                None
            }
        })
        .collect();
    let want: BTreeMap<PersonId, Option<PlaceId>> = people
        .iter()
        .filter(|p| p.place.is_some())
        .map(|p| (p.id, p.home))
        .collect();
    assert_eq!(fled, want);
    assert!(fled.values().any(|h| h.is_none()) && fled.values().any(|h| h.is_some()));
}

/// Review fix (spec-body-env:SPEC5-05): the class numbers of DECISIONS 29.
#[test]
fn building_class_numbers() {
    let rows = [
        (BuildingClass::Timber, 0.0, (132.0 * MPH, 0.07), 1.0),
        (BuildingClass::Earthen, 2.0, (110.0 * MPH, 0.1), 0.5),
        (BuildingClass::Masonry, 1.0, (152.0 * MPH, 0.1), 0.5),
        (BuildingClass::Concrete, -1.0, (200.0 * MPH, 0.1), 0.2),
    ];
    for (class, shift, wind, ember) in rows {
        assert_eq!(
            (class.mmi_shift(), class.wind_curve(), class.ember_factor()),
            (shift, wind, ember),
            "{class:?}"
        );
    }
}

/// Review fix (spec-mind-perc:F4): a scene threatens its people by the rule of the daily pass: at
/// least the home-fire death share where the event set the place burning, nothing where a slide
/// did not come.
#[test]
fn a_scene_threatens_by_the_rule_of_the_daily_pass() {
    let (places, people) = village(4);
    let site = Site::flat(Biome::Grassland);
    let tables = HazardTables {
        year_days: 365.25,
        ..HazardTables::default()
    };
    let dice = dice();
    let params = HazardParams::default();
    let ctx = SettlementCtx {
        site: &site,
        tables: &tables,
        weather: &Calm,
        day_min: 1440,
        settle_km: 1.0,
        tech: TechTier::Iron,
        places: &places,
        people: &people,
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let in_scene = |ev: &HazardEvent| -> Vec<(Option<PlaceId>, f64)> {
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
                threat: 0.0,
            })
            .collect();
        scene_resolve(&mut l, &ctx, (ev.start, ev.start + 1), &mut actors);
        actors.iter().map(|a| (a.place, a.threat)).collect()
    };
    let home = PlaceId(100);
    for (place, threat) in in_scene(&event(
        "house_fire.d3.0".into(),
        3,
        600,
        HazardKind::HouseFire { place: home },
    )) {
        assert_eq!(
            threat,
            if place == Some(home) {
                HOME_FIRE_DEATH_SHARE
            } else {
                0.0
            },
            "house fire, {place:?}"
        );
    }
    let front = HazardKind::WildfireReach {
        fire: "wf1".into(),
        fuel: Fuel::Grass,
        moisture: 5.0,
        ros: 0.5,
        bearing: 90.0,
        bldg_p: 1.0,
    };
    for (place, threat) in in_scene(&event("wildfire_reach.d3.wf1".into(), 3, 600, front)) {
        assert_eq!(
            threat,
            if place.is_some() {
                HOME_FIRE_DEATH_SHARE
            } else {
                0.0
            },
            "wildfire, {place:?}"
        );
    }
    for k in 0..20 {
        let ev = event(
            format!("landslide.d3.{k}"),
            3,
            600,
            HazardKind::Landslide { n: 1, roll: 0.5 },
        );
        let hit = pick_places(&ev, &sorted_places(&places), 1, &dice);
        assert_eq!(hit.len(), 1);
        for (place, threat) in in_scene(&ev) {
            let want = match place {
                Some(p) if !hit.contains(&p) => 0.0,
                Some(p) if p == FIELD => crate::physics::BURIAL_DEATH,
                Some(_) => COLLAPSE_LETHALITY,
                None => 0.0,
            };
            assert_eq!(threat, want, "{} hit {hit:?}, {place:?}", ev.id);
        }
    }
}

/// Review fix (spec-body-env:SPEC5-05, s10 3.6): the intensity shift of a class does not lower the
/// MMI VI floor: weaker shaking brings down no building, from MMI VI on the weak classes fall.
#[test]
fn no_class_collapses_below_the_intensity_floor() {
    let params = HazardParams::default();
    let share = |class: BuildingClass, mmi: f64| {
        let ev = event(
            "quake.d3.main".into(),
            3,
            600,
            HazardKind::Quake {
                mw: 5.5,
                dist_km: 20.0,
                mmi,
                collapse: round_to(collapse_share(mmi), 4),
                main: true,
                level: 1,
            },
        );
        collapse_share_of(&ev, class, RoofClass::Timber, G0, &params)
    };
    for class in [
        BuildingClass::Timber,
        BuildingClass::Earthen,
        BuildingClass::Masonry,
        BuildingClass::Concrete,
    ] {
        for mmi in [4.0, 5.0, 5.9] {
            assert_eq!(share(class, mmi), 0.0, "{class:?} at MMI {mmi}");
        }
    }
    assert_eq!(
        share(BuildingClass::Earthen, 6.0),
        round_to(collapse_share(8.0), 4)
    );
    assert_eq!(
        share(BuildingClass::Masonry, 6.0),
        round_to(collapse_share(7.0), 4)
    );
    assert!(
        share(BuildingClass::Earthen, 6.0) > share(BuildingClass::Masonry, 6.0)
            && share(BuildingClass::Masonry, 6.0) > share(BuildingClass::Timber, 6.0)
    );
}

/// Review fix (s10 3.10): a person is displaced once per home they lose, not once in their life:
/// further damage to the lost home moves nobody again, the loss of the next home does.
#[test]
fn losing_the_next_home_displaces_again() {
    let site = Site::flat(Biome::Grassland);
    let tables = HazardTables {
        year_days: 365.25,
        ..HazardTables::default()
    };
    let dice = dice();
    let params = HazardParams::default();
    let (first, next) = (PlaceId(100), PlaceId(101));
    let who = PersonId(7);
    let mut l = HazardLedger::new();
    // settles one quake on `day` with the person living in `home`, the only place of the graph
    let mut lost =
        |day: WorldDay, home: PlaceId, collapse: f64, level: u8| -> Vec<(PersonId, Displaced)> {
            let places = [PlaceInfo {
                id: home,
                indoor: true,
                home: Some(home),
                ground_burns: false,
                class: BuildingClass::Timber,
                roof: RoofClass::Timber,
            }];
            let people = [PersonInfo {
                id: who,
                place: Some(home),
                home: Some(home),
                height_m: 1.7,
                mass_kg: 70.0,
                alive: true,
                in_scene: false,
            }];
            let ctx = SettlementCtx {
                site: &site,
                tables: &tables,
                weather: &Calm,
                day_min: 1440,
                settle_km: 1.0,
                tech: TechTier::Iron,
                places: &places,
                people: &people,
                hearths: &[],
                dice: &dice,
                params: &params,
            };
            l.events.push(event(
                format!("quake.d{day}.main"),
                day,
                600,
                HazardKind::Quake {
                    mw: 6.5,
                    dist_km: 20.0,
                    mmi: 7.9,
                    collapse,
                    main: true,
                    level,
                },
            ));
            daily(&mut l, &ctx, day)
                .into_iter()
                .filter_map(|e| {
                    if let WorldEffect::Displaced {
                        person, displaced, ..
                    } = e
                    {
                        Some((person, displaced))
                    } else {
                        None
                    }
                })
                .collect()
        };
    let none: Vec<(PersonId, Displaced)> = Vec::new();
    let row = |day: WorldDay, home: PlaceId| {
        vec![(
            who,
            Displaced {
                day,
                cause: HazardCause::Quake,
                home: Some(home),
            },
        )]
    };
    assert_eq!(
        lost(3, first, 0.0, DISPLACE_LEVEL - 1),
        none,
        "a damaged home is kept"
    );
    assert_eq!(lost(4, first, 0.0, DISPLACE_LEVEL), row(4, first));
    assert_eq!(lost(5, first, 1.0, 4), none, "the home was lost already");
    assert_eq!(
        lost(6, next, 1.0, 4),
        row(6, next),
        "the new home is lost too"
    );
    assert_eq!(l.displaced.get(&who).map(|x| x.home), Some(Some(next)));
}

/// Review fix: a burning row carries the end of its fire. One without it is refused; it used to be
/// read as a fire that never goes out.
#[test]
fn a_burning_row_without_its_end_is_refused() {
    let row = BurningPlace {
        fuel: Fuel::Timber,
        area_m2: None,
        moisture_pct: 10.0,
        day: 3,
        until: 5000,
    };
    let mut v = serde_json::to_value(row).expect("row");
    assert_eq!(
        serde_json::from_value::<BurningPlace>(v.clone()).expect("whole row"),
        row
    );
    assert!(row.burning_at(5000) && !row.burning_at(5001));
    v.as_object_mut()
        .expect("object")
        .remove("until")
        .expect("the end is written");
    let e = serde_json::from_value::<BurningPlace>(v).expect_err("a row without its end");
    assert!(e.to_string().contains("until"), "{e}");
}

/// Review fix (w2 3.6): a person is driven out once per home they flee, not once in their life;
/// someone without a home flees from every fire.
#[test]
fn a_fire_at_the_next_home_drives_out_again() {
    let site = Site::flat(Biome::Grassland);
    let tables = HazardTables {
        year_days: 365.25,
        ..HazardTables::default()
    };
    let dice = dice();
    let params = HazardParams::default();
    let (first, next) = (PlaceId(100), PlaceId(101));
    let who = PersonId(7);
    let mut l = HazardLedger::new();
    // settles one wildfire front on `day` with the person at `home` and a homeless one in the field
    let mut fled = |day: WorldDay, home: PlaceId| -> BTreeMap<PersonId, Option<Displaced>> {
        let place = |id: PlaceId, home: Option<PlaceId>| PlaceInfo {
            id,
            indoor: home.is_some(),
            home,
            ground_burns: home.is_none(),
            class: BuildingClass::Timber,
            roof: RoofClass::Timber,
        };
        let person = |id: PersonId, place: PlaceId, home: Option<PlaceId>| PersonInfo {
            id,
            place: Some(place),
            home,
            height_m: 1.7,
            mass_kg: 70.0,
            alive: true,
            in_scene: false,
        };
        let places = [place(FIELD, None), place(home, Some(home))];
        let people = [person(who, home, Some(home)), person(HOMELESS, FIELD, None)];
        let ctx = SettlementCtx {
            site: &site,
            tables: &tables,
            weather: &Calm,
            day_min: 1440,
            settle_km: 1.0,
            tech: TechTier::Iron,
            places: &places,
            people: &people,
            hearths: &[],
            dice: &dice,
            params: &params,
        };
        l.events.push(event(
            format!("wildfire_reach.d{day}.wf1"),
            day,
            600,
            HazardKind::WildfireReach {
                fire: "wf1".into(),
                fuel: Fuel::Grass,
                moisture: 5.0,
                ros: 0.5,
                bearing: 90.0,
                bldg_p: 1.0,
            },
        ));
        daily(&mut l, &ctx, day)
            .into_iter()
            .filter_map(|e| {
                if let WorldEffect::Fled {
                    person, displaced, ..
                } = e
                {
                    Some((person, displaced))
                } else {
                    None
                }
            })
            .collect()
    };
    let row = |day: WorldDay, home: PlaceId| {
        Some(Displaced {
            day,
            cause: HazardCause::Wildfire,
            home: Some(home),
        })
    };
    assert_eq!(
        fled(3, first),
        BTreeMap::from([(who, row(3, first)), (HOMELESS, None)])
    );
    assert_eq!(
        fled(4, first),
        BTreeMap::from([(HOMELESS, None)]),
        "the home was fled already"
    );
    assert_eq!(
        fled(5, next),
        BTreeMap::from([(who, row(5, next)), (HOMELESS, None)])
    );
    assert_eq!(l.fled.get(&who).map(|x| x.home), Some(Some(next)));
}

/// Review fix (spec-mind-perc:F4, s10 3.10): a person with no place of the graph is under no roof.
/// Heavy ash that kills nobody by itself threatens the residents of the houses, not them; the
/// event's own death share still reaches them.
#[test]
fn no_building_means_no_threat_of_a_falling_roof() {
    let (places, mut people) = village(4);
    let lost = PersonId(998);
    people.push(PersonInfo {
        id: lost,
        place: Some(PlaceId(77)),
        ..people[0]
    });
    let ash = |death: f64| {
        event(
            "eruption.d3.0".into(),
            3,
            600,
            HazardKind::Eruption {
                vei: 5.0,
                dist_km: 30.0,
                wet: false,
                ash_m: 0.5,
                collapse: 0.9957,
                pyro: false,
                death,
            },
        )
    };
    let ev = ash(0.0);
    let fx = settle(&places, &people, 2, 3, &ev);
    let (threatened, dead) = (threats(&fx, &ev), dead(&fx, &ev));
    for p in &people {
        let roofed = p.home.is_some() && !dead.contains(&p.id);
        if roofed {
            assert!(threatened[&p.id] > 0.09, "{:?}: {threatened:?}", p.id);
        }
    }
    assert!(threatened
        .keys()
        .any(|p| people.iter().any(|q| q.id == *p && q.home.is_some())));
    assert!(
        !threatened.contains_key(&HOMELESS) && !threatened.contains_key(&lost),
        "{threatened:?}"
    );
    let ev = ash(0.2);
    let threatened = threats(&settle(&places, &people, 2, 3, &ev), &ev);
    assert_eq!(
        (threatened.get(&HOMELESS), threatened.get(&lost)),
        (Some(&0.2), Some(&0.2))
    );
}

/// Review fix (spec-body-env:SPEC5-05): the legacy wind rule knows no building classes: half of
/// the houses fall at level 3 and all at level 4, whatever they are built of.
#[test]
fn legacy_wind_shares_hold_for_every_class() {
    let params = HazardParams {
        wind: WindFragility::Legacy,
        ..HazardParams::default()
    };
    for class in [
        BuildingClass::Timber,
        BuildingClass::Earthen,
        BuildingClass::Masonry,
        BuildingClass::Concrete,
    ] {
        for (level, share) in [(2, 0.0), (3, 0.5), (4, 1.0)] {
            let ev = event(
                "storm.d3.0".into(),
                3,
                600,
                HazardKind::Storm {
                    gust_ms: 60.0,
                    level,
                    trees: 0.0,
                    cover: 0.0,
                },
            );
            assert_eq!(
                collapse_share_of(&ev, class, RoofClass::Timber, G0, &params),
                share,
                "{class:?} at level {level}"
            );
        }
    }
}

/// Review fix (spec-body-env:SPEC5-05): timber houses fall by the share the event carries (not
/// one worked out again from its intensity), other roofs by their own ash curve under the
/// gravity of the site.
#[test]
fn collapse_shares_come_from_the_event_the_roof_and_the_gravity() {
    let (mut places, _) = village(200);
    // the intensity alone would give about 0.02
    let quake = event(
        "quake.d3.main".into(),
        3,
        600,
        HazardKind::Quake {
            mw: 6.5,
            dist_km: 20.0,
            mmi: 8.5,
            collapse: 0.5,
            main: true,
            level: 2,
        },
    );
    assert_eq!(
        down(&settle(&places, &[], 2, 3, &quake), &quake),
        rolled_down(&places, &quake, 0.5)
    );

    let mut light = Site::flat(Biome::Grassland);
    light.g_m_s2 = 3.7;
    // 0.7 m of dry ash: 9.6 kPa at Earth gravity, 3.6 kPa at 3.7 m/s2
    let ash = event(
        "eruption.d3.0".into(),
        3,
        600,
        HazardKind::Eruption {
            vei: 5.0,
            dist_km: 30.0,
            wet: false,
            ash_m: 0.7,
            collapse: 0.0,
            pyro: false,
            death: 0.0,
        },
    );
    for (roof, site, lo, hi) in [
        (RoofClass::RcOld, Site::flat(Biome::Grassland), 0.4, 0.6),
        (RoofClass::RcOld, light.clone(), 0.0, 0.01),
        (RoofClass::Sap, light, 0.95, 0.999),
    ] {
        for p in &mut places {
            p.roof = roof;
        }
        let share = round_to(ash_collapse_share(0.7, site.g_m_s2, false, roof), 4);
        assert!(
            (lo..hi).contains(&share),
            "{roof:?} at {} m/s2: {share}",
            site.g_m_s2
        );
        assert_eq!(
            down(&settle_on(&site, &places, &[], 2, 3, &ash), &ash),
            rolled_down(&places, &ash, share),
            "{roof:?} at {} m/s2",
            site.g_m_s2
        );
    }

    // 0.2 m of wet ash on sheet roofs; the same ash dry would give about 0.69
    for p in &mut places {
        p.roof = RoofClass::Sap;
    }
    let wet = event(
        "eruption.d3.0".into(),
        3,
        600,
        HazardKind::Eruption {
            vei: 5.0,
            dist_km: 30.0,
            wet: true,
            ash_m: 0.2,
            collapse: 0.0,
            pyro: false,
            death: 0.0,
        },
    );
    let share = round_to(ash_collapse_share(0.2, G0, true, RoofClass::Sap), 4);
    assert!(share > 0.95, "{share}");
    assert_eq!(
        down(&settle(&places, &[], 2, 3, &wet), &wet),
        rolled_down(&places, &wet, share)
    );
}
