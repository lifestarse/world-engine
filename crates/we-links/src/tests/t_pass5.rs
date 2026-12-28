//! Pass-5 tests: the review findings of pass 4, each through the registry where the defect was in
//! the wiring (perceive order, scene start, the fight sync), plus the coverage gaps.

use crate::fire::acts::new_source;
use crate::fire::{self, FireBody, FireLabel, PlaceFire};
use crate::fixtures::*;
use crate::ids::{ActionId, FireId, LinkId, PortId, Target};
use crate::registry::{Link, LinkWorld, PortCall};
use crate::scene::{Intent, MoveRec, Moves, Percepts, Scene, SceneEventKind};
use we_contracts::keys::{ItemId, SideId, WoundId, ZoneId};
use we_contracts::scales::{ItemKind, ItemState, PersonSlot, Surface, Volume, WoundKind};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::scale::BodyPart;
use we_core::units::Compass;
use we_environ::fire::sources::SourceKind;

fn reg() -> &'static crate::registry::LinkRegistry {
    crate::registry::standard()
}
fn offered(s: &Scene, a: ActorId, action: ActionId) -> Vec<Target> {
    reg()
        .offers(s, a)
        .into_iter()
        .filter(|r| r.action == action)
        .map(|r| r.target)
        .collect()
}
fn wound(s: &mut Scene, a: ActorId, id: u64, kind: WoundKind, sev: u8) {
    let w = we_contracts::body::Wound::new(WoundId(id), Some(BodyPart::Chest), kind, sev, start());
    s.actors.get_mut(&a).unwrap().sheet.wounds.push(w);
}
fn campfire(s: &mut Scene, n: u32, x: f64, y: f64, kg: f64) -> FireId {
    let id = FireId::Kindled(n);
    s.fire.fires.insert(
        id,
        PlaceFire {
            body: FireBody::Source(new_source(SourceKind::Campfire, kg, 0.0, true)),
            at: Xy::new(x, y),
            label: FireLabel::Campfire,
            radius_m: 0.0,
        },
    );
    id
}
fn flask(s: &mut Scene, n: u64, units: u32, to: ActorId) -> ItemId {
    let f = give(s, n, "flask", ItemKind::Container, 1.0, to);
    let it = s.items.get_mut(&f).unwrap();
    it.water_units = units;
    it.cap_l = Some(f64::from(units.max(1)));
    it.temp_c = Some(15.0);
    f
}
fn moment(s: &mut Scene, moves: &Moves) -> Vec<crate::scene::SceneEvent> {
    reg().before_inputs(s).unwrap();
    let mut p = Percepts::new();
    reg().perceive(s, &mut p).unwrap();
    let ev = reg().resolve(s, moves).unwrap();
    s.advance_clock();
    ev
}

// ---------------------------------------------------------------- fight sync

#[test]
fn burns_stay_on_the_sheet_in_a_fight() {
    let mut s = scene("fight-burn");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    moment(&mut s, &Moves::new());
    // another link lays a burn on the scene sheet between fight moments
    wound(&mut s, a, 9_001, WoundKind::Burn, 3);
    for _ in 0..4 {
        moment(&mut s, &Moves::new());
        assert!(
            s.actors[&a]
                .sheet
                .wounds
                .iter()
                .any(|w| w.id == WoundId(9_001)),
            "the burn survives the fight moment"
        );
        assert!(
            s.fight.as_ref().unwrap().bodies[&a]
                .wounds
                .iter()
                .any(|w| w.id == WoundId(9_001)),
            "and the fight sees it"
        );
    }
}

#[test]
fn grapples_end_out_of_reach_and_the_fight_env_follows_the_scene() {
    let mut s = scene("grab");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 5.5, 5.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    // the scene's own fight options and outcome (one context builder for resolver, options and outcome)
    let opts = crate::fight::options_of(&s, a);
    assert!(
        !opts.is_empty()
            && opts
                .iter()
                .any(|o| o.target.as_ref().and_then(|t| t.actor()) == Some(b)),
        "{opts:?}"
    );
    assert!(
        crate::fight::options_of(&s, ActorId::Person(we_core::id::PersonId(999))).is_empty(),
        "not in the fight"
    );
    assert!(
        !matches!(
            crate::fight::outcome_of(&s, Some(0)),
            Some(we_contracts::fight::FightOutcome::End(_))
        ),
        "both sides stand"
    );
    assert_eq!(
        s.fight.as_ref().unwrap().arena.place,
        Some(s.place),
        "the arena knows its world place"
    );
    s.fight.as_mut().unwrap().grabbed.insert(
        a,
        we_contracts::fight::Grab {
            target: b,
            what: we_contracts::scales::GrabWhat::Body,
            item: None,
        },
    );
    crate::fight::FightLink.before_inputs(&mut s).unwrap();
    assert!(
        s.fight.as_ref().unwrap().grabbed.contains_key(&a),
        "in reach: held"
    );
    s.set_pos(b, Xy::new(12.0, 5.0));
    s.env.as_mut().unwrap().lux = 3.0;
    crate::fight::FightLink.before_inputs(&mut s).unwrap();
    assert!(
        !s.fight.as_ref().unwrap().grabbed.contains_key(&a),
        "out of reach: released"
    );
    assert_eq!(
        s.fight.as_ref().unwrap().env.lux,
        3.0,
        "the light of the moment"
    );
}

#[test]
fn the_fight_body_env_takes_the_place_the_light_and_the_ground_only() {
    use we_contracts::body::BodyEnv;
    let mut s = scene("fight-ground");
    // another planet: the fight stands in its gravity and air
    s.gravity = 3.71;
    s.air_bar = Some(0.7);
    let place = BodyEnv {
        gravity_ms2: Some(3.71),
        pressure_hpa: Some(700.0),
        ..BodyEnv::default()
    };
    add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 2, 8.0, 5.0, 2);
    let e = s.env.as_mut().unwrap();
    e.lux = 50.0;
    e.ground.slope_deg = 12.0;
    e.ground.surface = Surface::Mud;
    assert!(crate::fight::open_fight(&mut s));
    let body = s.fight.as_ref().unwrap().env.body.clone();
    assert_eq!(
        body.air_c, None,
        "the scene's air stays with the world's body tick"
    );
    assert_eq!(
        body,
        BodyEnv {
            lux: Some(50.0),
            slope_deg: Some(12.0),
            surface: Some(Surface::Mud),
            ..place.clone()
        }
    );
    // the scene's light and ground change during the fight: the next moment sees them
    let e = s.env.as_mut().unwrap();
    e.lux = 3.0;
    e.ground.slope_deg = 20.0;
    e.ground.surface = Surface::Ice;
    crate::fight::FightLink.before_inputs(&mut s).unwrap();
    assert_eq!(
        s.fight.as_ref().unwrap().env.body,
        BodyEnv {
            lux: Some(3.0),
            slope_deg: Some(20.0),
            surface: Some(Surface::Ice),
            ..place.clone()
        }
    );
    // no env: nothing invented
    s.env = None;
    assert!(crate::fight::open_fight(&mut s));
    assert_eq!(
        s.fight.as_ref().unwrap().env.body,
        place,
        "light, slope and surface unknown"
    );
}

#[test]
fn the_aimed_weapon_sets_the_threat() {
    let mut s = scene("aimed");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    let knife = crate::body::aimed_lethality(
        &s,
        Some(a),
        b,
        Some(&we_contracts::keys::WeaponKey::new("knife").unwrap()),
    );
    let club = crate::body::aimed_lethality(
        &s,
        Some(a),
        b,
        Some(&we_contracts::keys::WeaponKey::new("club").unwrap()),
    );
    assert!(
        knife.is_some() || club.is_some(),
        "the catalogue knows a common weapon"
    );
    for l in [knife, club].into_iter().flatten() {
        assert!((0.0..=1.0).contains(&l));
    }
    assert_eq!(crate::body::aimed_lethality(&s, Some(a), b, None), None);
    assert_eq!(
        crate::body::aimed_lethality(
            &s,
            Some(a),
            b,
            Some(&we_contracts::keys::WeaponKey::new("no_such_thing").unwrap())
        ),
        None
    );
}

// ---------------------------------------------------------------- perceive order

#[test]
fn a_shout_wakes_a_sleeper_through_the_registry() {
    let mut s = scene("shout");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.5, 5.0);
    s.actors.get_mut(&b).unwrap().asleep = true;
    let mut woke = false;
    for _ in 0..8 {
        s.perception.spoke.insert(a, Volume::Shout);
        let mut p = Percepts::new();
        reg().perceive(&mut s, &mut p).unwrap();
        if !s.actors[&b].asleep {
            woke = true;
            break;
        }
        s.advance_clock();
    }
    assert!(
        woke,
        "a shout at 1.5 m wakes the sleeper within a few moments"
    );
    assert!(s
        .events
        .iter()
        .any(|e| e.kind == SceneEventKind::Woke && e.actor == Some(b)));
    // a whisper across the arena never does
    let mut q = scene("whisper");
    let a = add(&mut q, 1, 1.0, 1.0);
    let b = add(&mut q, 2, 19.0, 19.0);
    q.actors.get_mut(&b).unwrap().asleep = true;
    for _ in 0..8 {
        q.perception.spoke.insert(a, Volume::Whisper);
        let mut p = Percepts::new();
        reg().perceive(&mut q, &mut p).unwrap();
        q.advance_clock();
    }
    assert!(q.actors[&b].asleep);
}

#[test]
fn a_witness_signature_reaches_an_observer() {
    let mut s = scene("witness");
    let a = add(&mut s, 1, 5.0, 5.0);
    let c = add(&mut s, 2, 8.0, 5.0);
    s.actors.get_mut(&c).unwrap().facing = Compass::new(270.0);
    crate::process::sign(
        &mut s,
        a,
        we_contracts::scales::PerceptLevel::Sight(we_contracts::scales::SightLevel::Figure),
        "dig",
    );
    // no observer list yet: the signature waits
    crate::process::witness(&mut s, &mut Percepts::new());
    assert_eq!(s.processes.signatures.len(), 1);
    let mut p = Percepts::new();
    reg().perceive(&mut s, &mut p).unwrap();
    assert!(s.processes.signatures.is_empty());
    let seen = p
        .get(&c)
        .is_some_and(|l| l.iter().any(|x| x.what.iter().any(|w| w.as_str() == "dig")));
    assert!(
        seen,
        "the observer sees what the actor is doing: {:?}",
        p.get(&c)
    );
}

#[test]
fn an_open_palm_is_seen_all_round_and_needs_light() {
    let mut s = scene("palm");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.0, 8.0);
    // b faces north, away from a
    s.actors.get_mut(&b).unwrap().facing = Compass::new(0.0);
    assert!(
        reg()
            .apply(&mut s, a, &Intent::new(ActionId::ShowPalm, Target::None))
            .unwrap()
            .done
    );
    let p = crate::perception::pass(&mut s);
    assert!(
        p[&b]
            .iter()
            .any(|x| x.what.iter().any(|w| w.as_str() == "open_palm")),
        "a big gesture in a 360 deg field"
    );
    let mut dark = scene("palm-dark");
    let a = add(&mut dark, 1, 5.0, 5.0);
    add(&mut dark, 2, 5.0, 8.0);
    dark.env = None;
    reg()
        .apply(&mut dark, a, &Intent::new(ActionId::ShowPalm, Target::None))
        .unwrap();
    crate::perception::pass(&mut dark);
    assert!(dark.has_gap("perception.gesture_no_lux"));
}

#[test]
fn near_is_within_the_personal_distance() {
    let mut s = scene("near");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.0, 6.1);
    s.perception.spoke.insert(b, Volume::Normal);
    let p = crate::perception::pass(&mut s);
    assert!(
        p[&a]
            .iter()
            .all(|x| x.bearing == we_contracts::scales::BearingKey::Near),
        "1.1 m is near (Hall 1.22 m)"
    );
}

/// REQ-SPACE-4: a percept of the scene says how far its source is when it was seen or touched, and where;
/// a voice alone says neither. The witness signature of an act copies what the percept under it knew.
#[test]
fn percepts_know_the_distance_and_place_of_what_is_seen_and_touched() {
    use we_contracts::scales::Channel;
    let mut s = scene("percept-dist");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.0, 8.0);
    s.perception.spoke.insert(b, Volume::Normal);
    s.processes.signatures.push((
        b,
        we_contracts::scales::PerceptLevel::Sight(we_contracts::scales::SightLevel::Figure),
        we_contracts::perception::WhatKey::new("dig").unwrap(),
    ));
    let mut p = Percepts::new();
    reg().perceive(&mut s, &mut p).unwrap();
    // touches reach the percepts of the moment when it is resolved
    s.touch.touches.push((b, a));
    crate::touch::TouchLink
        .resolve(&mut s, &Moves::new())
        .unwrap();
    let last = &s.perception.last[&a];
    let of = |ch: Channel| -> Vec<(Option<f64>, Option<we_contracts::keys::PlaceId>)> {
        last.iter()
            .filter(|x| x.channel() == ch)
            .map(|x| (x.dist_m, x.place))
            .collect()
    };
    let there = (Some(3.0), Some(s.place));
    assert_eq!(
        of(Channel::Sight),
        vec![there; 2],
        "seen, and seen digging: {last:?}"
    );
    assert_eq!(of(Channel::Hearing), vec![(None, None)], "{last:?}");
    assert_eq!(of(Channel::Touch), vec![there], "{last:?}");
}

#[test]
fn battle_sources_follow_the_weapon_reach() {
    let mut s = scene("clash");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 2, 7.2, 5.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    crate::perception::PerceptionLink
        .before_inputs(&mut s)
        .unwrap();
    assert!(
        s.perception.bg_sources.is_empty(),
        "2.2 m apart with bare fists: no clash"
    );
    give(&mut s, 50, "spear", ItemKind::Weapon, 2.0, a);
    crate::perception::PerceptionLink
        .before_inputs(&mut s)
        .unwrap();
    assert_eq!(
        s.perception.bg_sources.len(),
        1,
        "a spear reaches: one clash at the midpoint"
    );
    assert!((s.perception.bg_sources[0].0.x - 6.1).abs() < 1e-9);
    let near = crate::perception::background_at(&s, Xy::new(6.1, 5.0));
    let far = crate::perception::background_at(&s, Xy::new(19.0, 19.0));
    assert!(near > far);
}

// ---------------------------------------------------------------- fire and water

#[test]
fn one_unit_of_water_does_not_kill_a_big_campfire_a_bucket_does() {
    let mut s = scene("quench");
    let a = add(&mut s, 1, 5.0, 5.0);
    let f = campfire(&mut s, 900, 5.6, 5.0, 40.0);
    let p = fire::power_of(&s, f);
    assert!(p > 50_000.0, "a 40 kg stack burns with tens of kW: {p}");
    let w = flask(&mut s, 1, 1, a);
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::FireQuench, Target::Fire(f)),
        )
        .unwrap();
    assert!(!r.done, "one kg is not enough");
    assert!(s.fire.fires[&f].lit());
    assert_eq!(s.items[&w].water_units, 1, "water is used only on success");
    s.items.get_mut(&w).unwrap().water_units = 10;
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::FireQuench, Target::Fire(f)),
        )
        .unwrap();
    assert!(r.done, "ten kg drown the stack");
    assert!(!s.fire.fires[&f].lit());
    // a candle-sized flame needs no water (small flame)
    let mut t = scene("quench-small");
    let a = add(&mut t, 1, 5.0, 5.0);
    let small = FireId::Kindled(1);
    let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
    src.power_w = Some(500.0);
    t.fire.fires.insert(
        small,
        PlaceFire {
            body: FireBody::Source(src),
            at: Xy::new(5.5, 5.0),
            label: FireLabel::Campfire,
            radius_m: 0.0,
        },
    );
    assert!(
        reg()
            .apply(
                &mut t,
                a,
                &Intent::new(ActionId::FireQuench, Target::Fire(small))
            )
            .unwrap()
            .done
    );
}

#[test]
fn thin_air_boils_water_cooler() {
    let mut s = scene("boil");
    assert!((crate::fire::acts::boil_c(&mut s).unwrap() - 100.0).abs() < 0.2);
    s.air_bar = Some(0.6);
    let b = crate::fire::acts::boil_c(&mut s).unwrap();
    assert!(b < 90.0 && b > 80.0, "0.6 bar boils near 86 C: {b}");
    s.air_bar = None;
    assert_eq!(
        crate::fire::acts::boil_c(&mut s),
        None,
        "no pressure, no boiling point"
    );
    assert!(s.has_gap("fire.no_air_pressure"));
    assert!(
        crate::fire::acts::water_cooling_at_w(1.0, 6.0, 15.0, 86.0)
            < crate::fire::acts::water_cooling_at_w(1.0, 6.0, 15.0, 100.0)
    );
}

/// An unknown pressure is no standard pressure: a big fire is not judged against a made-up boiling point.
#[test]
fn without_a_pressure_a_big_fire_is_not_quenched() {
    let mut s = scene("quench-no-air");
    let a = add(&mut s, 1, 5.0, 5.0);
    let f = campfire(&mut s, 1, 5.5, 5.0, 40.0);
    let w = flask(&mut s, 1, 10, a);
    s.air_bar = None;
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::FireQuench, Target::Fire(f)),
        )
        .unwrap();
    assert!(!r.done && s.has_gap("fire.no_air_pressure"));
    assert_eq!(s.items[&w].water_units, 10);
}

/// The flame of the same power is another one on another planet: height by the scene's own air and gravity.
#[test]
fn the_flame_height_follows_the_air_and_the_gravity_of_the_place() {
    let mut s = scene("flame-place");
    let here = fire::flame_size_m(&s, 50_000.0, 0.5);
    s.air_bar = Some(0.5);
    s.o2_bar = Some(0.10);
    let thin = fire::flame_size_m(&s, 50_000.0, 0.5);
    assert!(
        thin > here,
        "thin air: the flame reaches higher for its oxygen: {here} {thin}"
    );
    s.air_bar = None;
    assert_eq!(
        fire::flame_size_m(&s, 50_000.0, 0.5),
        0.5,
        "unknown air: only the floor of the bed"
    );
    campfire(&mut s, 1, 5.0, 5.0, 2.0);
    fire::sources(&mut s);
    assert!(s.has_gap("fire.flame_no_air"));
}

/// Oxygen is a share of the air that is there, not of a standard atmosphere.
#[test]
fn a_scene_takes_all_its_physics_from_the_place() {
    let air = we_contracts::env::PlacePhysics {
        gravity_ms2: 3.71,
        pressure_bar: 0.5,
        o2_bar: 0.15,
        r_dry: 260.0,
        cp_j_kg_k: 920.0,
    };
    let mut s = Scene::new(
        SEED,
        "place",
        we_contracts::scales::SceneKind::Daily,
        we_core::id::PlaceId(1),
        start(),
        6.0,
        20.0,
        &air,
        590.0,
    );
    assert_eq!((s.physics(), s.sun_w_m2), (Some(air), 590.0));
    assert!((s.physics().unwrap().o2_pct().unwrap() - 30.0).abs() < 1e-9);
    s.o2_bar = None;
    assert_eq!(s.physics(), None);
    // a saved scene without these values is refused, not filled with those of the Earth
    let mut j = serde_json::to_value(&s).unwrap();
    for key in ["gravity", "r_dry", "cp_j_kg_k", "sun_w_m2"] {
        let kept = j.as_object_mut().unwrap().remove(key).expect(key);
        assert!(serde_json::from_value::<Scene>(j.clone()).is_err(), "{key}");
        j[key] = kept;
    }
    assert!(serde_json::from_value::<Scene>(j).is_ok());
}

#[test]
fn pour_on_fire_picks_the_fire_in_reach() {
    let mut s = scene("pour");
    let a = add(&mut s, 1, 5.0, 5.0);
    campfire(&mut s, 1, 19.0, 5.0, 2.0);
    let near = FireId::Kindled(2);
    let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
    src.power_w = Some(500.0);
    s.fire.fires.insert(
        near,
        PlaceFire {
            body: FireBody::Source(src),
            at: Xy::new(5.5, 5.0),
            label: FireLabel::Campfire,
            radius_m: 0.0,
        },
    );
    flask(&mut s, 1, 2, a);
    let call = PortCall {
        method: Some("fire".into()),
        ..Default::default()
    };
    let r = reg().call_port(&mut s, a, PortId::WaterPour, &call);
    assert!(r.ok, "the fire in reach is quenched: {r:?}");
    assert!(!s.fire.fires[&near].lit());
    assert!(s.fire.fires[&FireId::Kindled(1)].lit());
}

#[test]
fn a_held_candle_is_seen_as_a_candle() {
    let mut s = scene("candle");
    let a = add(&mut s, 1, 5.0, 5.0);
    let c = give(&mut s, 1, "candle", ItemKind::Light, 0.1, a);
    s.items.get_mut(&c).unwrap().state = ItemState::Lit;
    s.items.get_mut(&c).unwrap().lumen = Some(12.0);
    let t = torch(&mut s, 2, a);
    fire::collect_held(&mut s);
    let em = fire::sources(&mut s);
    let label = |i: ItemId| {
        em.iter()
            .find(|e| e.fire == FireId::Hand(i))
            .map(|e| e.label)
    };
    assert_eq!(label(c), Some(FireLabel::Candle));
    assert_eq!(label(t), Some(FireLabel::Torch));
}

#[test]
fn no_air_temperature_no_ignition_and_a_gap() {
    let mut s = scene("no-air");
    add(&mut s, 1, 5.0, 5.0);
    campfire(&mut s, 1, 5.0, 5.3, 20.0);
    let mut it = crate::scene::SceneItem::new(ItemId(7), "rag", ItemKind::Misc, 0.2);
    it.material = Some("cotton".into());
    it.at = Some(Xy::new(5.0, 5.35));
    s.items.insert(ItemId(7), it);
    s.env = None;
    reg().resolve(&mut s, &Moves::new()).unwrap();
    assert!(
        !s.items.get(&ItemId(7)).is_some_and(|x| x.lit()),
        "nothing catches on a guessed temperature"
    );
    assert!(s.has_gap("fire.items.air_c"));
}

// ---------------------------------------------------------------- body

#[test]
fn a_drink_is_used_up() {
    let mut s = scene("drink-once");
    let a = add(&mut s, 1, 1.0, 1.0);
    let wine = give(&mut s, 1, "wine", ItemKind::Food, 0.5, a);
    s.items.get_mut(&wine).unwrap().substance = Some("wine".into());
    s.config.substances.insert(
        "wine".into(),
        crate::config::Substance::Drink {
            ethanol_g: 14.0,
            fed: false,
        },
    );
    assert!(
        reg()
            .apply(&mut s, a, &Intent::new(ActionId::Drink, Target::Item(wine)))
            .unwrap()
            .done
    );
    assert!(!s.items.contains_key(&wine), "the drink is gone");
    assert!(!s.actors[&a].holds(wine));
    assert!(
        !reg()
            .apply(&mut s, a, &Intent::new(ActionId::Drink, Target::Item(wine)))
            .unwrap()
            .done
    );
    let ints: Vec<f64> = s
        .effects
        .iter()
        .filter_map(|e| {
            if let we_contracts::effect::Effect::Intox { ethanol_g, .. } = e {
                Some(*ethanol_g)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        ints,
        vec![14.0],
        "one drink only, ethanol passed to the body once"
    );
}

// ---------------------------------------------------------------- space

#[test]
fn a_foe_right_behind_exposes_the_back() {
    for d in [0.8, 1.3] {
        let mut s = scene("backs");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        add_side(&mut s, 2, 5.0, 5.0 - d, 2);
        s.actors.get_mut(&a).unwrap().facing = Compass::new(0.0);
        let ev = crate::space::backs(&mut s);
        assert!(
            ev.iter()
                .any(|e| e.kind == SceneEventKind::BackExposed && e.actor == Some(a)),
            "a foe {d} m behind"
        );
    }
    // in front is no exposed back
    let mut s = scene("front");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 2, 5.0, 5.8, 2);
    s.actors.get_mut(&a).unwrap().facing = Compass::new(0.0);
    assert!(crate::space::backs(&mut s)
        .iter()
        .all(|e| e.actor != Some(a)));
}

#[test]
fn scene_start_keeps_what_the_host_set() {
    let (mut st, mut data) = world();
    let mut s = scene("solo");
    s.side_m = 2.0;
    for i in 0..6u64 {
        add_side(&mut s, i + 1, 0.2 + 0.3 * i as f64, 0.2, 3);
        add_side(&mut s, i + 11, 0.2 + 0.3 * i as f64, 1.8, 2);
    }
    s.space.solo_sides.insert(SideId(3));
    s.space.obstacles.push(we_contracts::arena::Rect {
        x0: 0.9,
        y0: 0.9,
        x1: 1.1,
        y1: 1.1,
    });
    assert!(crate::fight::open_fight(&mut s));
    let mut w = LinkWorld::new(&mut st, &mut data);
    crate::space::SpaceLink.scene_start(&mut s, &mut w).unwrap();
    assert!(s.space.solo_sides.contains(&SideId(3)));
    assert_eq!(s.space.obstacles.len(), 1);
    assert!(
        !s.space.form.forms.contains_key(&SideId(3)),
        "a solo side forms nothing"
    );
}

#[test]
fn a_contested_zone_is_announced_once_and_the_objective_is_taken() {
    let mut s = scene("zone");
    add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 5.5, 5.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let z = ZoneId(1);
    s.fight.as_mut().unwrap().arena.places.insert(
        z,
        we_contracts::fight::FightPlace {
            pos: Xy::new(5.0, 5.0),
            r_m: 2.0,
            kind: we_contracts::scales::FightPlaceKind::Ground,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        },
    );
    let mut n = 0;
    for _ in 0..3 {
        n += crate::space::zones(&mut s)
            .iter()
            .filter(|e| matches!(e.kind, SceneEventKind::ZoneContested { .. }))
            .count();
    }
    assert_eq!(n, 1);
    s.set_pos(b, Xy::new(15.0, 15.0));
    let ev = crate::space::zones(&mut s);
    assert!(ev
        .iter()
        .any(|e| matches!(e.kind, SceneEventKind::ZoneTaken { side } if side == SideId(1))));
    assert_eq!(s.space.objective_done, Some(SideId(1)));
    assert!(s.space.contested.is_empty());
}

#[test]
fn a_holder_does_not_flee() {
    let mut s = scene("hold");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 2, 7.0, 5.0, 2);
    s.society.holding.insert(a, true);
    let mut m = Moves::new();
    m.insert(
        a,
        MoveRec {
            verb: Some("flee".into()),
            ..Default::default()
        },
    );
    crate::space::flee_step(&mut s, &m);
    assert_eq!(s.pos(a), Some(Xy::new(5.0, 5.0)));
    assert!(!crate::space::fleeing(&s, &m).contains(&a));
    // the refused flight is an outcome of the scene, not a missing input
    crate::society::SocietyLink.resolve(&mut s, &m).unwrap();
    let mut fight = Moves::new();
    fight.insert(
        a,
        MoveRec {
            fight: Some("flee".into()),
            ..Default::default()
        },
    );
    crate::society::SocietyLink.resolve(&mut s, &fight).unwrap();
    assert!(s.diag.is_empty(), "{:?}", s.diag);
    // panic breaks the hold
    s.actors.get_mut(&a).unwrap().fear = we_contracts::scales::FearState::Panic;
    crate::space::flee_step(&mut s, &m);
    assert_ne!(s.pos(a), Some(Xy::new(5.0, 5.0)));
}

/// Review pass 4: the fight link reports the dropped flight of a holder after its own rows (the forced
/// phase is read from their head); a holder in panic runs and has no such row.
#[test]
fn a_holder_who_chose_to_flee_a_fight_is_told_that_he_stood() {
    use we_contracts::scales::FearState;
    for panic in [false, true] {
        let mut s = scene("hold_fight");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        add_side(&mut s, 2, 7.0, 5.0, 2);
        assert!(crate::fight::open_fight(&mut s));
        s.society.holding.insert(a, true);
        if panic {
            s.actor_mut(a).unwrap().fear = FearState::Panic;
        }
        let mut m = Moves::new();
        m.insert(
            a,
            MoveRec {
                fight: Some("flee".into()),
                ..Default::default()
            },
        );
        let ev = moment(&mut s, &m);
        let rows: Vec<(&str, Option<ActorId>)> = ev
            .iter()
            .filter_map(|e| match &e.kind {
                SceneEventKind::Fight { code, .. } => Some((code.as_str(), e.actor)),
                _ => None,
            })
            .collect();
        let stood = rows
            .iter()
            .filter(|r| r.0 == crate::society::HOLDS_GROUND)
            .count();
        if panic {
            assert_eq!(stood, 0, "{rows:?}");
            continue;
        }
        assert_eq!(stood, 1, "{rows:?}");
        assert_eq!(
            rows.last(),
            Some(&(crate::society::HOLDS_GROUND, Some(a))),
            "{rows:?}"
        );
        assert!(!rows.contains(&("chosen", Some(a))), "{rows:?}");
        assert!(
            s.diag.iter().all(|d| d.link != LinkId::Society),
            "{:?}",
            s.diag
        );
    }
}

// ---------------------------------------------------------------- touch and hands

#[test]
fn a_draw_cut_off_by_the_scene_end_is_complete_in_the_next_scene() {
    let (mut st, mut data) = world();
    let mut s = scene("draw-1");
    let a = add(&mut s, 1, 5.0, 5.0);
    let mut k = crate::scene::SceneItem::new(ItemId(3), "knife", ItemKind::Weapon, 0.3);
    k.holder = Some(a);
    k.slot = Some(PersonSlot::Bag);
    s.items.insert(ItemId(3), k.clone());
    assert!(
        !reg()
            .apply(&mut s, a, &by_hand(ActionId::Draw, ItemId(3)))
            .unwrap()
            .done,
        "a bag draw (8 s) takes two moments"
    );
    {
        let mut w = LinkWorld::new(&mut st, &mut data);
        crate::touch::TouchLink
            .scene_end(&mut s, &mut w, None)
            .unwrap();
    }
    assert_eq!(data.hand_moves[&ItemId(3)].ready_s, None);
    // the next scene: the host brings the knife back where the world had it (in the bag)
    let mut s2 = scene("draw-2");
    add(&mut s2, 1, 5.0, 5.0);
    s2.items.insert(ItemId(3), k);
    {
        let mut w = LinkWorld::new(&mut st, &mut data);
        crate::touch::TouchLink
            .scene_start(&mut s2, &mut w)
            .unwrap();
    }
    assert!(
        s2.touch.hand.is_empty(),
        "no move without a ready time is kept"
    );
    assert!(s2.actors[&a].holds(ItemId(3)), "the draw is complete");
    // and it can be stowed again
    assert!(offered(&s2, a, ActionId::Stow).contains(&Target::Item(ItemId(3))));
}

#[test]
fn a_two_handed_weapon_takes_both_hands() {
    let mut s = scene("grips");
    let a = add(&mut s, 1, 5.0, 5.0);
    let mut g = crate::scene::SceneItem::new(ItemId(1), "greatsword", ItemKind::Weapon, 3.0);
    g.holder = Some(a);
    g.slot = Some(PersonSlot::Back);
    g.grips = 2;
    s.items.insert(ItemId(1), g);
    let mut k = crate::scene::SceneItem::new(ItemId(2), "knife", ItemKind::Weapon, 0.3);
    k.holder = Some(a);
    k.slot = Some(PersonSlot::Belt);
    s.items.insert(ItemId(2), k);
    assert!(
        reg()
            .apply(&mut s, a, &by_hand(ActionId::Draw, ItemId(1)))
            .unwrap()
            .done
    );
    assert_eq!(s.actors[&a].hands, vec![Some(ItemId(1)), Some(ItemId(1))]);
    assert_eq!(s.actors[&a].free_hands(), 0);
    assert!(
        offered(&s, a, ActionId::Draw).is_empty(),
        "no hand left for the knife"
    );
    assert!(
        reg()
            .apply(&mut s, a, &by_hand(ActionId::Stow, ItemId(1)))
            .unwrap()
            .done
    );
    assert_eq!(s.actors[&a].free_hands(), 2);
}

#[test]
fn touch_without_a_name_goes_to_the_one_in_reach() {
    let mut s = scene("pronoun");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.8, 5.0);
    add(&mut s, 3, 15.0, 5.0);
    let r = reg()
        .apply(&mut s, a, &Intent::new(ActionId::Touch, Target::None))
        .unwrap();
    assert!(r.done);
    assert_eq!(r.target, Target::Actor(b), "the nearest");
    assert!(
        reg()
            .apply(&mut s, a, &Intent::new(ActionId::CheckBreath, Target::None))
            .unwrap()
            .done
    );
    assert_eq!(s.touch.breath[&a].0, b);
}

// ---------------------------------------------------------------- society

#[test]
fn a_bound_captive_stays_bound_next_scene_and_guarding_keeps_the_bonds() {
    let (mut st, mut data) = world();
    let foe = pid(3);
    let (boss, held) = (pid(1), foe.person().unwrap());
    let by = we_sim::law::Captor::Actor(boss);
    let rec = we_sim::law::accept(by, we_sim::law::surrender(held, by, st.now), st.now).unwrap();
    let rec =
        we_sim::law::guard(we_sim::law::bind(rec).unwrap(), &[boss.person().unwrap()]).unwrap();
    st.society.captives.insert(held, rec);
    let mut s = scene("captive-2");
    add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 3, 5.6, 5.0, 2);
    begin(&mut s, &mut st, &mut data);
    assert!(s.actors[&foe].bound);
    assert!(offered(&s, foe, ActionId::Approach).is_empty());
    assert!(offered(&s, foe, ActionId::Touch).is_empty());
}

#[test]
fn accept_and_release_spare_the_captive() {
    let (mut st, mut data) = world();
    let mut s = scene("spared");
    let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
    let foe = add_side(&mut s, 3, 5.6, 5.0, 2);
    begin(&mut s, &mut st, &mut data);
    assert!(crate::fight::open_fight(&mut s));
    s.fight
        .as_mut()
        .unwrap()
        .status
        .entry(foe)
        .or_default()
        .insert(we_contracts::scales::FightStatus::Surrendered);
    assert!(
        reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::CaptiveAccept, Target::Actor(foe))
            )
            .unwrap()
            .done
    );
    assert!(
        reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::CaptiveBind, Target::Actor(foe))
            )
            .unwrap()
            .done
    );
    assert!(
        reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::CaptiveGuard, Target::Actor(foe))
            )
            .unwrap()
            .done
    );
    let c = &s.society.captives[&foe];
    assert!(
        c.bound && c.guarded_by == vec![boss.person().unwrap()],
        "the guard keeps the bonds"
    );
    assert!(
        reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::CaptiveRelease, Target::Actor(foe))
            )
            .unwrap()
            .done
    );
    let ties = s
        .effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                we_contracts::effect::Effect::Tie {
                    scale: we_contracts::scales::TieScale::Debt,
                    delta: 1,
                    ..
                }
            )
        })
        .count();
    assert_eq!(ties, 2, "spared on accept and on release");
}

#[test]
fn old_wounds_are_no_battle_wounds() {
    let (mut st, mut data) = world();
    let mut s = scene("tally");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    add_side(&mut s, 2, 15.0, 5.0, 2);
    wound(&mut s, a, 1, WoundKind::Burn, 2);
    begin(&mut s, &mut st, &mut data);
    assert_eq!(crate::society::tally(&s).sides[&SideId(1)][1], 0);
    wound(&mut s, a, 2, WoundKind::Cut, 2);
    assert_eq!(crate::society::tally(&s).sides[&SideId(1)][1], 1);
}

#[test]
fn the_door_is_measured_on_the_tallest_body_present() {
    let mut s = room("door-kids");
    for i in 0..3u64 {
        let a = add(&mut s, i + 1, 1.0 + i as f64, 1.0);
        s.actors.get_mut(&a).unwrap().sheet.height_m = 1.2;
    }
    s.perception.door_width_m = None;
    let w = crate::attend::measure_door(&mut s);
    assert!(
        (w - crate::geom::shoulder_m(1.2)).abs() < 1e-12,
        "children: a child-sized opening {w}"
    );
    assert!(s.has_gap("perception.no_door_width"));
}

#[test]
fn fanning_is_remembered_for_the_next_kindle() {
    let mut s = scene("fan");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert!(!crate::fire::acts::fanned_by(&s, a));
    plank(&mut s, 1, 1.0, a);
    let r = reg().call_port(&mut s, a, PortId::FireFan, &PortCall::default());
    assert!(r.ok, "fanning the tinder in the hands");
    assert!(crate::fire::acts::fanned_by(&s, a));
    s.advance_clock();
    assert!(crate::fire::acts::fanned_by(&s, a), "still the next moment");
    s.advance_clock();
    assert!(!crate::fire::acts::fanned_by(&s, a));
}

// ---------------------------------------------------------------- determinism

#[test]
fn same_seed_same_moments_with_the_new_wiring() {
    let run = || {
        let mut s = scene("det5");
        let a = add_side(&mut s, 1, 5.0, 5.0, 1);
        let b = add_side(&mut s, 2, 6.0, 5.0, 2);
        s.actors.get_mut(&b).unwrap().asleep = true;
        crate::fight::open_fight(&mut s);
        let mut m = Moves::new();
        m.insert(
            a,
            MoveRec {
                speech: Some(Volume::Shout),
                ..Default::default()
            },
        );
        let mut out = vec![];
        for _ in 0..4 {
            out.extend(moment(&mut s, &m));
        }
        (
            serde_json::to_string(&out).unwrap(),
            s.actors[&b].asleep,
            s.body.wake_n,
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn scene_clock_is_moment_times_step_without_drift() {
    let mut s = Scene::new(
        SEED,
        "clock",
        we_contracts::scales::SceneKind::Daily,
        we_core::id::PlaceId(1),
        start(),
        0.1,
        20.0,
        &crate::fixtures::place().0,
        crate::fixtures::place().1,
    );
    for _ in 0..600 {
        s.advance_clock();
    }
    assert_eq!(s.seconds, 600.0 * 0.1);
    assert_eq!(s.minute, start().minute().0 + 1);
}

// ---------------------------------------------------------------- default fight moves (A2, WSPEC-01)

#[test]
fn default_fight_moves_are_chosen_over_the_scene_and_reach_the_fight_as_chosen() {
    use we_contracts::actions::TargetRef;
    let mut s = scene("fight-default");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    let b = add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let chosen = crate::fight::default_moves(&mut s);
    // far apart, unhurt: each fighter approaches the other (s10 10 default rules)
    for (me, foe) in [(a, b), (b, a)] {
        let m = chosen
            .get(&me)
            .expect("a default move for every able fighter");
        assert_eq!(m.key.as_str(), "approach", "{me:?}");
        assert_eq!(m.target, Some(TargetRef::Actor(foe)));
    }
    // carried as scene moves, the fight reads the same key, target and target kind back
    let moves: Moves = chosen
        .iter()
        .map(|(x, m)| {
            let target = crate::fight::scene_target(m.target.as_ref()).unwrap();
            (
                *x,
                MoveRec {
                    fight: Some(m.key.as_str().to_string()),
                    target,
                    ..MoveRec::default()
                },
            )
        })
        .collect();
    let back = crate::fight::fight_moves(&s, &moves);
    assert_eq!(back, chosen);
    // a target the scene moves cannot carry is refused, not dropped
    let place = TargetRef::Place(we_core::id::PlaceId(1));
    assert_eq!(crate::fight::scene_target(Some(&place)), Err(place));
    // a body the scene changed since the last fight moment is chosen for as it is now
    let fainted = we_contracts::keys::ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
    s.actors.get_mut(&b).unwrap().sheet.conditions.insert(
        fainted,
        we_contracts::fight::SheetCondition {
            level: 1,
            until_s: None,
        },
    );
    let chosen = crate::fight::default_moves(&mut s);
    assert!(
        !chosen.contains_key(&b),
        "a fainted fighter chooses nothing: {chosen:?}"
    );
    assert!(chosen.contains_key(&a));
}

// ---------------------------------------------------------------- fight ports (r1-fight-ports)

#[test]
fn a_body_port_death_in_the_fight_kills_the_scene_actor() {
    // The death is FightStatus::Dead (no `dead` sheet condition any more); the scene reads the status.
    let mut s = scene("fight-heat");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    {
        let f = s.fight.as_mut().unwrap();
        f.env.body.air_c = Some(60.0);
        f.env.body.rh = Some(0.9);
    }
    // the body state rides on the sheet into the fight: a core a hair under the heat death line
    s.actors.get_mut(&a).unwrap().sheet.body.core_c = Some(42.999);
    let ev = crate::fight::run_moment(&mut s, &Moves::new());
    let told = |e: &crate::scene::SceneEvent| {
        e.actor == Some(a)
            && matches!(&e.kind, SceneEventKind::Fight { code, cause: Some(c), .. } if code == "died" && c == "heatstroke")
    };
    assert!(
        ev.iter().any(told),
        "the scene row keeps the cause of the death: {ev:?}"
    );
    let f = s.fight.as_ref().unwrap();
    assert!(
        f.has_status(a, we_contracts::scales::FightStatus::Dead),
        "{:?}",
        f.status.get(&a)
    );
    assert!(!s.actors[&a].alive, "the scene actor died with the fighter");
    assert!(!s.actors[&a]
        .sheet
        .conditions
        .keys()
        .any(|k| k.as_str() == "dead"));
    assert!(
        s.actors[&a].sheet.body.core_c.is_some_and(|c| c >= 43.0),
        "the core comes back on the scene sheet"
    );
}

#[test]
fn scene_morale_draws_on_the_stream_the_fight_gives() {
    use we_contracts::fight::FightPorts;
    let mut s = scene("fight-fear");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 2.5, 2.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let ports = crate::fight::ScenePorts::of(&s);
    let mut st = s.fight.clone().unwrap();
    // a fresh wound of this moment that bleeds (a closed one has lethality 0): self_wounded
    let mut w = we_contracts::body::Wound::new(
        WoundId(77),
        Some(BodyPart::Chest),
        WoundKind::Cut,
        4,
        start(),
    );
    w.bleed_ml_min = 60.0;
    st.bodies.get_mut(&a).unwrap().wounds.push(w);
    let effects: std::collections::BTreeSet<String> = (0..200u64)
        .map(|i| {
            ports
                .morale(
                    &st,
                    a,
                    &[],
                    we_core::rng::Stream::root(we_core::id::WorldSeed(i)),
                )
                .value()
                .unwrap()
                .effect
                .key()
                .to_string()
        })
        .collect();
    assert!(
        effects.len() > 1,
        "the save depends on the given stream: {effects:?}"
    );
    let rng = we_core::rng::Stream::root(we_core::id::WorldSeed(3));
    assert_eq!(
        ports.morale(&st, a, &[], rng),
        ports.morale(&st, a, &[], rng)
    );
}

#[test]
fn a_refused_fear_save_is_a_gap_not_a_calm_fighter() {
    use we_contracts::fight::FightPorts;
    let mut s = scene("fight-fear-gap");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 2.5, 2.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let mut ports = crate::fight::ScenePorts::of(&s);
    // darkness is the morale event: without one there is no save at all
    ports.lux = Some(0.0);
    let st = s.fight.clone().unwrap();
    let rng = we_core::rng::Stream::root(we_core::id::WorldSeed(3));
    ports.shift.insert(a, 5.0);
    let known = ports.morale(&st, a, &[], rng);
    assert!(known.is_known(), "a finite shift is judged: {known:?}");
    ports.shift.insert(a, f64::NAN);
    let refused = ports.morale(&st, a, &[], rng);
    let gap = refused
        .gap()
        .unwrap_or_else(|| panic!("no gap in {refused:?}"));
    assert_eq!(gap.code.as_str(), "fight.morale.save");
    assert!(
        gap.subject
            .as_ref()
            .is_some_and(|s| s.starts_with(&format!("{a}:"))),
        "{gap:?}"
    );
}

#[test]
fn scene_morale_reads_the_moments_fight_events() {
    // w2 3.11 own_fell_near: an ally who died in this moment's events frightens, a foe's death does not.
    use we_contracts::fight::{FightEvent, FightPorts};
    use we_contracts::scales::FearState;
    let mut s = scene("fight-fell");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    let ally = add_side(&mut s, 2, 2.5, 2.0, 1);
    let foe = add_side(&mut s, 3, 6.0, 2.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    let ports = crate::fight::ScenePorts::of(&s);
    let st = s.fight.clone().unwrap();
    let died = |who| FightEvent {
        code: we_contracts::actions::CodeKey::new("died").unwrap(),
        actor: Some(who),
        target: None,
        forced: true,
        part: None,
        sound: None,
        moment: 0,
        data: we_contracts::simple::SimpleValue::NULL,
    };
    let afraid = |evs: &[FightEvent]| {
        (0..200u64)
            .filter(|i| {
                ports
                    .morale(
                        &st,
                        a,
                        evs,
                        we_core::rng::Stream::root(we_core::id::WorldSeed(*i)),
                    )
                    .value()
                    .unwrap()
                    .effect
                    != FearState::Steady
            })
            .count()
    };
    assert_eq!(afraid(&[]), 0, "nothing happened: no fear check");
    assert_eq!(afraid(&[died(foe)]), 0);
    assert!(afraid(&[died(ally)]) > 0, "an own one fell near");
}

#[test]
fn a_mortal_wound_kills_the_fighter_and_ends_the_fight() {
    use we_contracts::scales::FightStatus;
    let mut s = scene("fight-mortal");
    let a = add_side(&mut s, 1, 2.0, 2.0, 1);
    add_side(&mut s, 2, 18.0, 18.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    crate::fight::run_moment(&mut s, &Moves::new());
    assert!(s.fight_live(), "control: two unhurt sides");
    wound(&mut s, a, 9, WoundKind::Pierce, 5);
    crate::fight::run_moment(&mut s, &Moves::new());
    assert!(s.fight.as_ref().unwrap().has_status(a, FightStatus::Dead));
    assert!(!s.actors[&a].alive);
    assert!(!s.fight_live(), "he was the last of his side");
}

#[test]
fn an_ally_dying_in_the_moment_frightens_the_survivor() {
    // the resolver hands the events of the moment to the scene's morale rule (own_fell_near)
    let frightened = |dies: bool| {
        (0..200)
            .filter(|n| {
                let mut s = scene(&format!("fight-ally-{n}"));
                let a = add_side(&mut s, 1, 2.0, 2.0, 1);
                let ally = add_side(&mut s, 2, 2.5, 2.0, 1);
                add_side(&mut s, 3, 18.0, 18.0, 2);
                assert!(crate::fight::open_fight(&mut s));
                let f = s.fight.as_mut().unwrap();
                f.env.body.air_c = Some(60.0);
                f.env.body.rh = Some(0.9);
                if dies {
                    s.actors.get_mut(&ally).unwrap().sheet.body.core_c = Some(42.999);
                }
                let ev = crate::fight::run_moment(&mut s, &Moves::new());
                assert_eq!(s.actors[&ally].alive, !dies);
                ev.iter().any(|e| e.actor == Some(a) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == "shaken" || code == "panic"))
            })
            .count()
    };
    assert_eq!(frightened(false), 0, "control: nobody falls");
    assert!(frightened(true) > 0);
}
