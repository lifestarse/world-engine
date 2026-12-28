//! Tests of config defaults, pending keys, validation, serialization, speech rates, day parts and old keys.

use super::*;

#[test]
fn defaults_valid_and_pending() {
    let c = WorldConfig::default();
    assert_eq!(c.validate(), vec![]);
    let keys: Vec<&str> = c.pending().iter().map(|p| p.key).collect();
    for k in ["fire.crackle_db_1m", "hazards.grain_demand_elasticity", "law.death_penalty", "law.fine_share"] {
        assert!(keys.contains(&k), "{k}");
    }
    // The body substance table has the shared default now; a world that sets it to None still reports the pending key.
    assert!(c.body.substances.as_ref().is_some_and(|t| t.errors().is_empty()));
    let unset = WorldConfig { body: crate::config::BodyConfig { substances: None, ..WorldConfig::default().body }, ..WorldConfig::default() };
    assert!(unset.pending().iter().any(|p| p.key == "body.substances"));
    // s01 3.9 owner decision: no mud-from-rain threshold until a world sets one.
    assert_eq!(c.env.mud_rain_mm, None);
    assert!(keys.contains(&"env.mud_rain_mm"), "env.mud_rain_mm is an unset owner value");
    let set = WorldConfig { env: EnvConfig { mud_rain_mm: Some(5.0) }, ..WorldConfig::default() };
    assert!(set.validate().is_empty() && !set.pending().iter().any(|p| p.key == "env.mud_rain_mm"));
    let bad = WorldConfig { env: EnvConfig { mud_rain_mm: Some(-1.0) }, ..WorldConfig::default() };
    assert!(!bad.validate().is_empty());
    for k in ["space.places.cover", "space.places.hide_spots"] {
        assert!(!keys.contains(&k), "{k} has a default");
    }
    assert_eq!(c.space.places.hide_spots[&PlaceKind::Market], 30);
    assert_eq!(c.space.places.cover[&PlaceKind::Yard], 0.3);
    assert!(!c.space.places.cover.contains_key(&PlaceKind::Forest));
    assert_eq!(c.body.tow_swim_skill, c.body.skill_of_level(2));
    assert_eq!(c.body.skill_of_level(2), 45);
    assert_eq!(c.body.skill_of_speed(0.0), 0.0);
    assert_eq!(c.body.skill_of_speed(9.0), 100.0);
    assert!(keys.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(c.scene.step_s, 3.0);
    assert_eq!(c.scene.calm_step_s, 60.0);
    assert_eq!(c.body.max_volume_by_breath[&Breath::Heavy], Some(Volume::Loud));
}

/// Review fix (spec-mind-perc:F4): every fear state needs its arousal level.
#[test]
fn a_fear_state_without_a_level_is_refused() {
    for f in FearState::ALL {
        let mut c = WorldConfig::default();
        assert!(c.body.arousal_fear_level.remove(f).is_some(), "{f:?} has a default");
        assert_eq!(c.validate(), vec![ConfigError::new("body.arousal_fear_level", InvalidReason::Other("a fear state has no level"))], "{f:?}");
    }
}

/// DECISIONS.md 22 (spec-society:CON-1): space.layout.*, space.residents.*, space.places.* and space.transport.*
/// default to the s09 2.10 / 8.4 [NEW] proposals, not to the unset values of the s01 3.19 sketch; unsetting one makes it pending.
#[test]
fn space_defaults_follow_s09() {
    use PlaceKind::*;
    let c = WorldConfig::default();
    assert_eq!(c.space.layout, LayoutConfig { floors_town: Some(5), floors_big_city: Some(9) });
    assert_eq!(c.space.residents, ResidentsConfig { flats_per_floor: Some(4), per_flat_mean: Some(2.5) });
    let s09: [(PlaceKind, u32, f64); 13] = [
        (Room, 2, 0.2),
        (Hall, 1, 0.1),
        (Stairs, 1, 0.1),
        (Yard, 4, 0.3),
        (Street, 10, 0.1),
        (Shop, 4, 0.2),
        (Cafe, 6, 0.3),
        (Market, 30, 0.4),
        (Station, 10, 0.2),
        (Pier, 6, 0.2),
        (Clinic, 4, 0.2),
        (Work, 6, 0.3),
        (Water, 0, 0.0),
    ];
    assert_eq!(c.space.places.hide_spots, s09.iter().map(|(k, h, _)| (*k, *h)).collect::<BTreeMap<_, _>>());
    assert_eq!(c.space.places.cover, s09.iter().map(|(k, _, v)| (*k, *v)).collect::<BTreeMap<_, _>>());
    assert_eq!(c.space.places.hours, [(Station, (5, 24)), (Market, (6, 14)), (Clinic, (8, 18))].into_iter().collect::<BTreeMap<_, _>>());
    let line = |kmh, capacity, times: Option<(u32, u32, u32)>, fare_permille| TransportMode {
        kmh,
        capacity,
        interval_min: times.map(|t| t.0),
        first_min: times.map(|t| t.1),
        last_min: times.map(|t| t.2),
        fare_permille,
    };
    let modes = [
        ("bus", line(Some(20.0), Some(60), Some((15, 330, 1380)), Some(1))),
        ("train", line(None, Some(600), Some((60, 300, 1380)), Some(5))),
        ("ferry", line(Some(15.0), Some(100), Some((60, 360, 1260)), Some(3))),
        ("boat", line(Some(5.0), Some(4), None, None)),
        ("cart", line(None, Some(4), None, None)),
    ];
    assert_eq!(c.space.transport.modes, modes.into_iter().map(|(k, m)| (k.to_string(), m)).collect::<BTreeMap<_, _>>());
    let space_keys = [
        "space.layout.floors_town",
        "space.layout.floors_big_city",
        "space.residents.flats_per_floor",
        "space.residents.per_flat_mean",
        "space.places.hide_spots",
        "space.places.cover",
        "space.places.hours",
        "space.transport.modes",
    ];
    let pending: Vec<&str> = c.pending().iter().map(|p| p.key).collect();
    for k in space_keys {
        assert!(!pending.contains(&k), "{k} has an s09 default");
    }
    let mut unset = WorldConfig::default();
    unset.space.layout = LayoutConfig { floors_town: None, floors_big_city: None };
    unset.space.residents = ResidentsConfig { flats_per_floor: None, per_flat_mean: None };
    unset.space.places = PlacesConfig { hide_spots: BTreeMap::new(), cover: BTreeMap::new(), hours: BTreeMap::new() };
    unset.space.transport = TransportConfig { modes: BTreeMap::new() };
    assert_eq!(unset.validate(), vec![]);
    let pending: Vec<&str> = unset.pending().iter().map(|p| p.key).collect();
    for k in space_keys {
        assert!(pending.contains(&k), "{k} unset is pending");
    }
    let back: WorldConfig = serde_json::from_str(&we_core::canon::to_canon_string(&unset).unwrap()).unwrap();
    assert_eq!(back, unset, "an unset space key survives a save");
}

#[test]
fn speech_rates_per_language() {
    use crate::keys::LangId;
    use crate::perception::SpeechRate;
    let mut c = WorldConfig::default();
    assert_eq!(c.body.speech_rate(), SpeechRate::DEFAULT);
    c.body.speech_by_lang.insert(LangId(2), SpeechRate { syl_per_s: 6.5, word_syl: 2.0 });
    assert_eq!(c.validate(), vec![]);
    assert_eq!(c.body.speech_rates().rate(Some(LangId(2))).syl_per_s, 6.5);
    let j = we_core::canon::to_canon_string(&c).unwrap();
    assert_eq!(serde_json::from_str::<WorldConfig>(&j).unwrap(), c);
    c.body.speech_by_lang.insert(LangId(3), SpeechRate { syl_per_s: 40.0, word_syl: 2.0 });
    assert!(c.validate().iter().any(|e| e.key == "body.syl_per_s"));
}

#[test]
fn serde_round_trip_and_unknown_keys() {
    let c = WorldConfig::default();
    let j = we_core::canon::to_canon_string(&c).unwrap();
    let back: WorldConfig = serde_json::from_str(&j).unwrap();
    assert_eq!(back, c);
    let part: WorldConfig = serde_json::from_str(r#"{"law":{"fine_share":0.2}}"#).unwrap();
    assert_eq!(part.law.fine_share, Some(0.2));
    assert_eq!(part.body, BodyConfig::default());
    assert!(serde_json::from_str::<WorldConfig>(r#"{"lawz":{}}"#).is_err());
    assert!(serde_json::from_str::<WorldConfig>(r#"{"law":{"fine":1}}"#).is_err());
}

#[test]
fn validation_catches() {
    let mut c = WorldConfig::default();
    c.hazards.grain_demand_elasticity = Some(0.3);
    c.law.fine_share = Some(1.5);
    c.scene.day_phase_bounds = [0.3, 0.2, 0.7, 0.8];
    c.body.cold_hand_grip.reverse();
    let keys: Vec<&str> = c.validate().iter().map(|e| e.key).collect();
    for k in ["hazards.grain_demand_elasticity", "law.fine_share", "scene.day_phase_bounds", "body.cold_hand_grip"] {
        assert!(keys.contains(&k), "{k}");
    }
}

/// The hazard section carries its own rule, and the world config reports exactly what the section reports.
#[test]
fn the_hazard_section_validates_itself() {
    let key = "hazards.grain_demand_elasticity";
    let unset = HazardsConfig::default();
    assert_eq!(unset.validate(), vec![]);
    assert_eq!(unset.pending().iter().map(|p| p.key).collect::<Vec<_>>(), [key]);
    for good in [-0.6, -MIN_GRAIN_ELASTICITY] {
        let set = HazardsConfig { grain_demand_elasticity: Some(good) };
        assert!(set.validate().is_empty() && set.pending().is_empty(), "{good}");
    }
    let sign = "finite and negative";
    let size = "at most -0.01";
    for (bad, why) in [(0.0, sign), (0.3, sign), (f64::NAN, sign), (f64::NEG_INFINITY, sign), (-0.001, size), (-1e-300, size)] {
        let hazards = HazardsConfig { grain_demand_elasticity: Some(bad) };
        let errs = hazards.validate();
        assert_eq!(errs, vec![ConfigError::new(key, InvalidReason::Other(why))], "{bad}");
        assert_eq!(WorldConfig { hazards, ..WorldConfig::default() }.validate(), errs, "{bad}");
    }
}

#[test]
fn day_parts_and_keys() {
    let s = SceneConfig::default();
    assert_eq!(s.day_part(0.1), DayPart::Night);
    assert_eq!(s.day_part(0.25), DayPart::Morning);
    assert_eq!(s.day_part(0.5), DayPart::Day);
    assert_eq!(s.day_part(0.75), DayPart::Evening);
    assert_eq!(s.day_part(0.9), DayPart::Night);
    assert_eq!(map_key("law.death").as_deref(), Some("law.death_penalty"));
    assert_eq!(map_key("body.arousal.hr_peak").as_deref(), Some("body.arousal_hr_peak"));
    assert_eq!(map_key("tube.x"), None);
}

#[test]
fn a_bare_place_is_set_as_a_whole_and_checked() {
    let d = BarePlace::default();
    assert_eq!(d.errors(), vec![]);
    assert_eq!(serde_json::from_str::<BarePlace>("{}").unwrap(), d);
    let other = BarePlace {
        physics: PlacePhysics { gravity_ms2: 3.71, pressure_bar: 0.4, o2_bar: 0.15, r_dry: 270.0, cp_j_kg_k: 980.0 },
        sun_w_m2: 590.0,
        sun_elev_deg: 55.0,
        radius_m: 3.39e6,
        lat: -12.0,
        lon: 77.0,
        day_min: 1480,
        year_s: 5.9e7,
        spring_equinox_day: 300.0,
    };
    assert_eq!(crate::validate::parse::<BarePlace>(&crate::validate::to_json(&other).unwrap()).unwrap(), other);
    assert_eq!(serde_json::from_str::<BarePlace>(r#"{"day_min":600}"#).unwrap(), BarePlace { day_min: 600, ..d });
    assert!(serde_json::from_str::<BarePlace>(r#"{"daymin":600}"#).is_err());
    for bad in [
        BarePlace { day_min: 0, ..d },
        BarePlace { year_s: 0.0, ..d },
        BarePlace { lat: 91.0, ..d },
        BarePlace { radius_m: f64::NAN, ..d },
        BarePlace { sun_w_m2: -1.0, ..d },
        BarePlace { spring_equinox_day: 365.0, ..d },
        BarePlace { physics: PlacePhysics { gravity_ms2: 0.0, ..d.physics }, ..d },
    ] {
        assert_eq!(bad.errors().len(), 1, "{bad:?}: {:?}", bad.errors());
    }
}
