//! Tests of planet, species, life, known person, memory, tie and place query records.

use super::*;
use crate::validate::{parse, to_json};
use we_core::id::PersonId;

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

#[test]
fn planet_ref_path_length() {
    assert!(parse::<PlanetRef>(r#"{"seed":1,"path":[1,2],"planet_id":3}"#).is_err());
    let r = parse::<PlanetRef>(r#"{"seed":1,"path":[1,2,3,4,5],"planet_id":3}"#).unwrap();
    assert_eq!(r.path, [1, 2, 3, 4, 5]);
    assert!(parse::<PlanetRef>(r#"{"seed":1,"path":[1,2,3,4,true],"planet_id":3}"#).is_err());
}

#[test]
fn known_person_occupation_is_optional_and_round_trips() {
    let old = r#"{"person_id":5,"name":"Ana","relation":"mother","settlement_id":{"cell":1,"nth":0},"city":"Oak","in_town":false}"#;
    let k: KnownPerson = serde_json::from_str(old).unwrap();
    assert_eq!(k.occupation, None, "an older record has no occupation");
    assert!(
        !serde_json::to_string(&k).unwrap().contains("occupation"),
        "None is not written"
    );
    let with = KnownPerson {
        occupation: Some(PropKey::new("weaver").unwrap()),
        ..k
    };
    let text = serde_json::to_string(&with).unwrap();
    assert!(text.contains(r#""occupation":"weaver""#), "{text}");
    assert_eq!(serde_json::from_str::<KnownPerson>(&text).unwrap(), with);
}

#[test]
fn life_config_required() {
    assert!(parse::<LifeConfig>("{}").is_err());
    assert!(parse::<LifeConfig>(r#"{"human_share":1.5}"#).is_err());
    assert!(parse::<LifeConfig>(r#"{"human_share":0.5}"#).is_ok());
}

#[test]
fn memory_rows() {
    let x = FactId::new("x.y").unwrap();
    assert!(FactId::new("Плохо").is_err());
    assert!(parse::<MemoryRow>(r#"{"actor":{"person":1},"fact_id":"x.y","value":1,"t":{"minute":2,"ms":0},"source":"shown"}"#).is_err());
    let mut r = MemoryRow::new(
        a(1),
        x.clone(),
        SimpleValue::int(1),
        Instant::at_minute(2),
        MemorySource::Heard,
    );
    assert!(r.check().is_err(), "heard without frm");
    r.frm = Some(a(2));
    r.topic = Some(MemoryTopic::People);
    assert!(r.check().is_ok());
    let back: MemoryRow = parse(&to_json(&r).unwrap()).unwrap();
    assert_eq!(back, r);
    assert!(serde_json::from_str::<MemoryTopic>("\"x\"").is_err());
    r.confidence = 1.5;
    assert!(r.check().is_err());
}

#[test]
fn tie_rows_sparse() {
    let t = TieRow {
        a: a(1),
        b: a(2),
        close: 10,
        trust: -5,
        since: Instant::ZERO,
        fear: 0,
        respect: 3,
        grudge: 0,
        debt: 0,
    };
    let j = to_json(&t).unwrap();
    assert!(!j.contains("fear") && j.contains("respect"));
    assert_eq!(parse::<TieRow>(&j).unwrap(), t);
    assert!(TieRow {
        b: a(1),
        ..t.clone()
    }
    .check()
    .is_err());
    assert!(TieRow { close: 101, ..t }.check().is_err());
}

#[test]
fn place_query_roll() {
    let s = SiteId {
        cell: CellId(1),
        nth: 0,
    };
    assert!(PlaceQuery {
        settlement_id: s,
        roll: 1.0
    }
    .check()
    .is_err());
    assert!(PlaceQuery {
        settlement_id: s,
        roll: 0.0
    }
    .check()
    .is_ok());
    assert!(
        parse::<PlaceQuery>(r#"{"settlement_id":{"cell":1,"nth":0},"roll":0.5,"extra":1}"#)
            .is_err()
    );
}

/// A valid non-human species: every value differs from the human template.
fn species() -> SpeciesProfile {
    SpeciesProfile {
        species_id: SpeciesId(42),
        is_human: false,
        solo_mind: true,
        name: "reefkin".into(),
        habitat: Habitat::Water,
        diet: PropKey::new("filter").unwrap(),
        fire: false,
        density: 0.4,
        communication: Communication::Song,
        lifespan_y: 110.0,
        maturity_y: 21.0,
        o2_min_bar: 0.05,
        t_min_c: -2.0,
        t_max_c: 38.0,
        p_min_bar: 0.8,
        p_max_bar: 40.0,
        mass_kg: 212.5,
        sex_system: SexSystem::Three,
        manipulator: 0.35,
        tech_cap: 5,
        signals: vec![Signal::Whistle],
        senses: BTreeMap::from([(Sense::Hearing, 9.0), (Sense::Echolocation, 11.0)]),
        night_eyes: true,
        pace: 1.7,
        run: false,
        swim: true,
        dig: false,
    }
}

/// Valid conditions of a living sea world with vents.
fn conditions() -> PlanetConditions {
    PlanetConditions {
        planet: PlanetRef {
            seed: WorldSeed(1),
            path: [1, 2, 3, 4, 5],
            planet_id: PlanetId(3),
        },
        world_type: "ocean".into(),
        star_class: "K1V".into(),
        star_mass_sun: 0.8,
        star_age_gyr: 5.1,
        gravity_g: 1.1,
        pressure_bar: 1.6,
        o2_bar: 0.2,
        t_surface_k: 289.5,
        sea_fraction: 0.9,
        land_fraction: 0.1,
        ice_fraction: 0.05,
        hydrothermal_vents: true,
        solar_day_h: 27.5,
        year_days: 301.25,
        has_life: true,
        land_plants: false,
        growth_kg_yr: 5.0e13,
        land_growth_kg_yr: 0.0,
        biosphere_from: Some(CosmicYear(1.0e9)),
        minds_from: Some(CosmicYear(4.0e9)),
        life_until: None,
        fingerprint: Hash128([7; 16]),
        air_gas_constant: 270.0,
        air_cp_j_kg_k: 950.0,
        lapse_k_per_km: 7.1,
        calendar: Some(PlanetCalendar {
            months: 9,
            equinox_offset_s: -4.0e6,
            obliquity_deg: 31.0,
            tidally_locked: false,
        }),
    }
}

/// The JSON of a valid record without one key must be refused, and the error must name the key.
fn assert_required<T: Record + core::fmt::Debug>(x: &T, key: &str) {
    let mut v: serde_json::Value = serde_json::from_str(&to_json(x).unwrap()).unwrap();
    assert!(
        v.as_object_mut().unwrap().remove(key).is_some(),
        "{key} is not written"
    );
    match parse::<T>(&v.to_string()) {
        Err(ContractError::Parse { reason, .. }) => assert!(
            reason.contains(&format!("missing field `{key}`")),
            "{key}: {reason}"
        ),
        other => panic!("a record without {key} gave {other:?}"),
    }
}

#[test]
fn species_profile_body_ranges() {
    assert_eq!(species().check(), Ok(()));
    // The ends of the closed ranges are valid.
    for (manipulator, tech_cap) in [(0.0, 0), (1.0, 16)] {
        assert_eq!(
            SpeciesProfile {
                manipulator,
                tech_cap,
                ..species()
            }
            .check(),
            Ok(())
        );
    }
    let mut bad: Vec<(SpeciesProfile, &str)> = Vec::new();
    for mass_kg in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        bad.push((
            SpeciesProfile {
                mass_kg,
                ..species()
            },
            "species.mass_kg",
        ));
    }
    for manipulator in [-0.1, 1.1, f64::NAN] {
        bad.push((
            SpeciesProfile {
                manipulator,
                ..species()
            },
            "species.manipulator",
        ));
    }
    bad.push((
        SpeciesProfile {
            tech_cap: 17,
            ..species()
        },
        "species.tech_cap",
    ));
    for (p, field) in &bad {
        let fields: Vec<Option<&str>> = p.errors().iter().map(|e| e.field()).collect();
        assert_eq!(fields, [Some(*field)], "{p:?}");
        assert!(
            to_json(p).is_err(),
            "an invalid profile is never written: {p:?}"
        );
    }
}

#[test]
fn species_profile_new_fields_required() {
    for key in [
        "mass_kg",
        "sex_system",
        "manipulator",
        "tech_cap",
        "signals",
        "senses",
        "night_eyes",
        "pace",
        "run",
        "swim",
        "dig",
    ] {
        assert_required(&species(), key);
    }
}

#[test]
fn a_profile_whose_signals_contradict_it_is_refused() {
    assert_eq!(species().check(), Ok(()));
    let bad = [
        (
            SpeciesProfile {
                signals: vec![],
                ..species()
            },
            "species.signals",
        ),
        // a scent it cannot smell itself
        (
            SpeciesProfile {
                signals: vec![Signal::Scent],
                communication: Communication::Chemical,
                ..species()
            },
            "species.signals",
        ),
        (
            SpeciesProfile {
                communication: Communication::Speech,
                ..species()
            },
            "species.communication",
        ),
        (
            SpeciesProfile {
                pace: 0.0,
                ..species()
            },
            "species.pace",
        ),
        (
            SpeciesProfile {
                senses: BTreeMap::from([(Sense::Hearing, 0.0)]),
                ..species()
            },
            "species.senses",
        ),
    ];
    for (p, field) in &bad {
        let fields: Vec<Option<&str>> = p.errors().iter().map(|e| e.field()).collect();
        assert_eq!(fields, [Some(*field)], "{p:?}");
    }
}

#[test]
fn a_species_takes_in_what_its_senses_and_signals_allow() {
    let p = species();
    assert_eq!(p.signal(), Signal::Whistle);
    assert_eq!(
        (p.reach_m(Sense::Hearing), p.reach_m(Sense::Sight)),
        (9.0, 0.0)
    );
    assert_eq!(
        p.takes_in(Signal::Speech),
        HearLevel::Words,
        "it hears, and signals by sound itself"
    );
    assert_eq!(
        p.takes_in(Signal::EchoSignal),
        HearLevel::Voice,
        "the sense, but no signal of its own in it"
    );
    assert_eq!(p.takes_in(Signal::Gesture), HearLevel::None, "no eyes");
}

#[test]
fn species_profile_round_trip() {
    for sex_system in SexSystem::ALL.iter().copied() {
        let p = SpeciesProfile {
            sex_system,
            ..species()
        };
        assert_eq!(parse::<SpeciesProfile>(&to_json(&p).unwrap()).unwrap(), p);
    }
}

#[test]
fn planet_conditions_vents_required_and_round_trip() {
    assert_required(&conditions(), "hydrothermal_vents");
    for hydrothermal_vents in [true, false] {
        let c = PlanetConditions {
            hydrothermal_vents,
            ..conditions()
        };
        assert_eq!(parse::<PlanetConditions>(&to_json(&c).unwrap()).unwrap(), c);
    }
}

#[test]
fn planet_conditions_air_and_calendar_required_and_round_trip() {
    for key in [
        "air_gas_constant",
        "air_cp_j_kg_k",
        "lapse_k_per_km",
        "calendar",
    ] {
        assert_required(&conditions(), key);
    }
    let skyless = PlanetConditions {
        calendar: None,
        ..conditions()
    };
    for c in [conditions(), skyless] {
        assert_eq!(parse::<PlanetConditions>(&to_json(&c).unwrap()).unwrap(), c);
    }
    let cal = conditions().calendar.unwrap();
    for (bad, field) in [
        (
            PlanetConditions {
                air_gas_constant: 0.0,
                ..conditions()
            },
            "air_gas_constant",
        ),
        (
            PlanetConditions {
                air_cp_j_kg_k: f64::NAN,
                ..conditions()
            },
            "air_cp_j_kg_k",
        ),
        (
            PlanetConditions {
                lapse_k_per_km: -1.0,
                ..conditions()
            },
            "lapse_k_per_km",
        ),
        (
            PlanetConditions {
                calendar: Some(PlanetCalendar { months: 0, ..cal }),
                ..conditions()
            },
            "calendar.months",
        ),
        (
            PlanetConditions {
                calendar: Some(PlanetCalendar {
                    equinox_offset_s: 1.0,
                    ..cal
                }),
                ..conditions()
            },
            "calendar.equinox_offset_s",
        ),
        (
            PlanetConditions {
                calendar: Some(PlanetCalendar {
                    obliquity_deg: 181.0,
                    ..cal
                }),
                ..conditions()
            },
            "calendar.obliquity_deg",
        ),
    ] {
        let fields: Vec<Option<String>> = bad
            .errors()
            .iter()
            .map(|e| e.field().map(str::to_string))
            .collect();
        assert_eq!(fields, [Some(field.to_string())], "{bad:?}");
    }
}

#[test]
fn sea_level_is_the_air_and_gravity_of_the_planet() {
    let p = conditions().sea_level();
    assert_eq!(
        (p.pressure_bar, p.o2_bar, p.r_dry, p.cp_j_kg_k),
        (1.6, 0.2, 270.0, 950.0)
    );
    assert!((p.gravity_ms2 - 1.1 * we_core::units::G0).abs() < 1e-12);
    assert!(p.check().is_ok());
}
