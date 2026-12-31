//! Tests of fight ends, gear, events, body sheets, combatants, weapon range, aid results and state queries.

use super::*;
use crate::validate::{parse, to_json};
use we_core::id::PersonId;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

#[test]
fn fight_end_rules() {
    let end = FightEnd {
        holder: Some(SideId(1)),
        reason: FightEndReason::Fled,
        side_stopped: true,
        losses: Losses::default(),
        carried: vec![],
    };
    assert!(end.check().is_ok());
    assert!(FightEnd {
        holder: None,
        ..end.clone()
    }
    .check()
    .is_err());
    assert!(FightEnd {
        reason: FightEndReason::Parted,
        ..end.clone()
    }
    .check()
    .is_err());
    assert!(FightEnd {
        holder: None,
        reason: FightEndReason::BothOut,
        ..end.clone()
    }
    .check()
    .is_ok());
    assert_eq!(EndKind::of_fight(FightEndReason::Won), EndKind::Won);
    let o = FightOutcome::End(end);
    let back: FightOutcome = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
    assert_eq!(back, o);
}

#[test]
fn gear_and_events() {
    assert!(StrikeGear {
        weapon: WeaponKey::new("fist").unwrap(),
        item: None,
        defense: Some(Defense::Dodge),
        defense_item: Some(ItemId(1))
    }
    .check()
    .is_err());
    let ev = FightEvent {
        code: crate::actions::CodeKey::new("hit").unwrap(),
        actor: Some(p(1)),
        target: None,
        forced: false,
        part: Some(BodyPart::Head),
        sound: None,
        moment: 2,
        data: SimpleValue::int(5),
    };
    assert!(ev.public().data.is_null());
    assert_eq!(parse_fight_event(&serde_json::to_string(&ev).unwrap()), ev);
    assert_eq!(RelRaw::FlankL.side(), RelSide::Flank);
    assert!((retreat_step_m(1.4, ROUND_S) - 4.2).abs() < 1e-12);
}

#[test]
fn body_state_rides_on_the_sheet() {
    let mut sh = ActorSheet {
        actor: p(1),
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    };
    // a resting body writes no body field (old sheets parse unchanged)
    assert!(!to_json(&sh).unwrap().contains("\"body\""));
    sh.body = BodyState {
        core_c: Some(34.5),
        shiver_reserve: Some(0.4),
        immersed_s: Some(0.0),
        breath_held_s: Some(12.0),
        hands_numb_at_s: None,
        aspirated: true,
        choke_out_s: None,
        sank_unconscious: true,
    };
    assert!(sh.check().is_ok());
    let back: ActorSheet = parse(&to_json(&sh).unwrap()).unwrap();
    assert_eq!(back, sh);
    sh.body.shiver_reserve = Some(1.5);
    assert!(sh.check().is_err(), "a reserve is a share");
    sh.body.shiver_reserve = None;
    sh.body.breath_held_s = Some(-1.0);
    assert!(sh.check().is_err());
    sh.body.breath_held_s = None;
    // a core past the death lines never crosses them, so a value no living body has is refused
    for (core, ok) in [
        (5.0, false),
        (10.0, true),
        (46.0, true),
        (60.0, false),
        (f64::NAN, false),
    ] {
        sh.body.core_c = Some(core);
        assert_eq!(sh.check().is_ok(), ok, "core {core}");
    }
    let pe = PlaceEnv::default();
    assert_eq!((pe.posture, pe.airway), (Posture::Stand, Airway::Open));
    assert_eq!(
        BodyEnvEventKind::from_key("surfaced"),
        Some(BodyEnvEventKind::Surfaced)
    );
}

#[test]
fn combatant_info_carries_hunger_diet_and_species_card() {
    let eats: BTreeSet<DietItem> = [DietItem::Sapient, DietItem::Species(SpeciesId(7))]
        .into_iter()
        .collect();
    let shark = CombatantInfo {
        kind: CombatantKind::Beast,
        width_m: None,
        species: Some(SpeciesId(9)),
        natural_weapons: vec![],
        buoyancy_n: None,
        hungry: true,
        eats,
        species_card: Some(SpeciesCard {
            run: false,
            swim: true,
        }),
    };
    let j = serde_json::to_string(&shark).unwrap();
    assert!(
        j.contains(r#""species_card":{"run":false,"swim":true}"#),
        "{j}"
    );
    assert_eq!(serde_json::from_str::<CombatantInfo>(&j).unwrap(), shark);
    // a record written before these fields reads as not hungry, no diet, no card, and is written back unchanged
    let old = r#"{"kind":"beast"}"#;
    let info: CombatantInfo = serde_json::from_str(old).unwrap();
    assert!(!info.hungry && info.eats.is_empty());
    assert_eq!(info.species_card, None);
    assert_eq!(serde_json::to_string(&info).unwrap(), old);
    // a card answers both needs and nothing else
    assert!(serde_json::from_str::<SpeciesCard>(r#"{"run":true}"#).is_err());
    assert!(serde_json::from_str::<SpeciesCard>(r#"{"run":true,"swim":true,"fly":true}"#).is_err());
}

#[test]
fn weapon_record_range_makes_it_ranged() {
    let bow = WeaponRecord {
        key: WeaponKey::new("bow").unwrap(),
        skill: SkillId::ARCHERY,
        mass_kg: 0.06,
        speed_m_s: 55.0,
        contact_cm2: 0.3,
        reach_m: 220.0,
        range_m: Some(60.0),
        kind: WoundKind::Pierce,
    };
    let j = serde_json::to_string(&bow).unwrap();
    let back: WeaponRecord = serde_json::from_str(&j).unwrap();
    assert_eq!(back, bow);
    assert!(back.is_ranged());
    let club = WeaponRecord {
        key: WeaponKey::new("club").unwrap(),
        skill: SkillId::MELEE,
        reach_m: 1.0,
        range_m: None,
        kind: WoundKind::Blunt,
        ..bow
    };
    let j = serde_json::to_string(&club).unwrap();
    assert!(!j.contains("range_m"), "{j}");
    let back: WeaponRecord = serde_json::from_str(&j).unwrap();
    assert_eq!(back, club);
    assert!(!back.is_ranged());
}

#[test]
fn aid_result_carries_the_degree_of_the_check() {
    let sheet = ActorSheet {
        actor: p(1),
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    };
    let rolled = AidResult {
        done: true,
        sheet,
        reason: None,
        degree: Some(Degree::Great),
    };
    let j = serde_json::to_string(&rolled).unwrap();
    assert!(j.contains(r#""degree":"great""#), "{j}");
    assert_eq!(serde_json::from_str::<AidResult>(&j).unwrap(), rolled);
    let unrolled = AidResult {
        degree: None,
        ..rolled
    };
    let j = serde_json::to_string(&unrolled).unwrap();
    assert!(!j.contains("degree"), "{j}");
    assert_eq!(serde_json::from_str::<AidResult>(&j).unwrap(), unrolled);
}

fn parse_fight_event(s: &str) -> FightEvent {
    serde_json::from_str(s).unwrap()
}

#[test]
fn state_queries() {
    let sheet = |a| ActorSheet {
        actor: a,
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    };
    let mut st = FightState {
        arena: FightArena::default(),
        bodies: [(p(1), sheet(p(1))), (p(2), sheet(p(2)))]
            .into_iter()
            .collect(),
        info: BTreeMap::new(),
        sides: [(p(1), SideId(1)), (p(2), SideId(2))].into_iter().collect(),
        gear: BTreeMap::new(),
        items: BTreeMap::new(),
        grabbed: BTreeMap::new(),
        covers: BTreeMap::new(),
        formations: BTreeMap::new(),
        zones: BTreeMap::new(),
        env: FightEnv {
            lux: 100.0,
            footing: Footing::Good,
            situation: None,
            body: BodyEnv::default(),
            blow_db: None,
            ambient_db: None,
            gravity: we_core::units::G0,
        },
        status: BTreeMap::new(),
        forced: BTreeMap::new(),
        turns: BTreeMap::new(),
        rear: BTreeMap::new(),
        carried: vec![],
        moment: 0,
        aid_work: BTreeMap::new(),
        time_s: 0.0,
    };
    assert!(st.check().is_ok());
    assert_eq!(st.active_sides().len(), 2);
    st.status.entry(p(2)).or_default().insert(FightStatus::Fled);
    assert_eq!(st.active(), vec![p(1)]);
    let back: FightState = parse(&to_json(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    // the gravity of the place is always written and never guessed
    let mut v = serde_json::to_value(&st.env).unwrap();
    assert!(v.as_object_mut().unwrap().remove("gravity").is_some());
    assert!(serde_json::from_value::<FightEnv>(v)
        .unwrap_err()
        .to_string()
        .contains("gravity"));
    // the sound levels of the fight are numbers when they are given
    for (blow, ambient, ok) in [
        (Some(80.0), Some(30.0), true),
        (Some(f64::NAN), None, false),
        (None, Some(f64::INFINITY), false),
    ] {
        let mut loud = st.clone();
        (loud.env.blow_db, loud.env.ambient_db) = (blow, ambient);
        assert_eq!(
            loud.check().is_ok(),
            ok,
            "blow {blow:?}, ambient {ambient:?}"
        );
    }
    // the body environment of the fight keeps its own contract: rh is a share, depth and flow are not negative
    let water = BodyEnv {
        air_c: Some(35.0),
        rh: Some(0.4),
        depth_m: Some(0.0),
        flow_ms: Some(0.0),
        ..BodyEnv::default()
    };
    for (body, ok) in [
        (water.clone(), true),
        (
            BodyEnv {
                rh: Some(40.0),
                ..water.clone()
            },
            false,
        ),
        (
            BodyEnv {
                flow_ms: Some(-2.0),
                ..water.clone()
            },
            false,
        ),
        (
            BodyEnv {
                depth_m: Some(f64::NAN),
                ..water.clone()
            },
            false,
        ),
    ] {
        let mut around = st.clone();
        around.env.body = body.clone();
        assert_eq!(around.check().is_ok(), ok, "{body:?}");
    }
    let f = Formation {
        ranks: vec![vec![p(1), p(2)], vec![p(3)]],
        facing: Compass::new(0.0),
    };
    assert_eq!(f.behind(p(1)), Some(p(3)));
    assert_eq!(f.behind(p(2)), Some(p(3)));
    assert_eq!(f.behind(p(3)), None);
}

/// What the world body leaves of each capacity rides on the sheet; a sheet without one is the old record.
#[test]
fn the_state_of_the_world_body_rides_on_the_sheet() {
    let bare = ActorSheet {
        actor: p(1),
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    };
    assert!(!to_json(&bare).unwrap().contains("\"state\""));
    let tired = SheetState {
        strength: 0.8,
        speed: 0.7,
        reaction: 0.9,
        agility: 0.75,
        fine: 0.5,
        endurance: 0.4,
        speech: 1.0,
        cognition: 0.95,
        vision: 1.0,
        hearing: 1.1,
        fatigue: 0.6,
    };
    let sheet = ActorSheet {
        state: Some(tired),
        ..bare.clone()
    };
    assert_eq!(
        parse::<ActorSheet>(&to_json(&sheet).unwrap()).unwrap(),
        sheet
    );
    let fields = |s: SheetState| {
        ActorSheet {
            state: Some(s),
            ..bare.clone()
        }
        .errors()
        .iter()
        .map(|e| e.field())
        .collect::<Vec<_>>()
    };
    assert_eq!(
        fields(SheetState {
            fine: -0.1,
            ..tired
        }),
        [Some("state.fine")]
    );
    assert_eq!(
        fields(SheetState {
            vision: f64::NAN,
            ..tired
        }),
        [Some("state.vision")]
    );
    assert_eq!(
        fields(SheetState {
            fatigue: 1.1,
            ..tired
        }),
        [Some("state.fatigue")]
    );
}

#[test]
fn a_whetted_edge_is_written_only_when_there_is_one() {
    let spec = StrikeSpec {
        weapon: WeaponKey::new("knife").unwrap(),
        defense: None,
        anticipated: false,
        advantage: 0,
        disadvantage: 0,
        defense_disadvantage: 0,
        armor: vec![],
        distance_m: 1.0,
        sharp: false,
        edge: 1.0,
    };
    let j = serde_json::to_string(&spec).unwrap();
    assert!(!j.contains("sharp") && !j.contains("edge"), "{j}");
    assert_eq!(serde_json::from_str::<StrikeSpec>(&j).unwrap(), spec);
    let whetted = StrikeSpec {
        sharp: true,
        edge: 1.1,
        ..spec
    };
    assert_eq!(
        serde_json::from_str::<StrikeSpec>(&serde_json::to_string(&whetted).unwrap()).unwrap(),
        whetted
    );
    assert!(SHARP_EDGE > 1.0);
}
