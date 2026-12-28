//! Tests of hazard fires at the start of a scene and of the offer to flee a burning place.

use super::*;
use crate::attend::utility_policy;
use crate::fixtures::{add, begin, room, scene, world};
use we_contracts::effect::WoundSpec;
use we_contracts::scales::{FearState, WoundKind};
use we_core::id::{CellId, SiteId};
use we_core::scale::BodyPart;
use we_core::time::{Epoch, Instant};
use we_hazards::local::{self as hz, HazardEvent, HazardKind, PlaceInfo};
use we_sim::state::SiteState;

/// The ledger after the daily step of local day 10, when the place caught fire at 23:00 for
/// `dur_min` minutes.
fn burnt_at_night(place: PlaceId, indoor: bool, dur_min: i64) -> hz::HazardLedger {
    let site = hz::Site::flat(we_planet::Biome::Grassland);
    let tables = hz::tables_for(&site, 1440.0);
    let weather = crate::hazards::SceneWeather {
        day: 10,
        eve: None,
        hours: Default::default(),
        month: hz::MonthClimate::default(),
    };
    let dice = we_sim::hazards::site_dice(
        crate::fixtures::SEED,
        SiteId {
            cell: CellId(0),
            nth: 0,
        },
    );
    let params = hz::HazardParams::default();
    let places = [PlaceInfo {
        id: place,
        indoor,
        home: None,
        ground_burns: !indoor,
        class: hz::BuildingClass::Timber,
        roof: we_hazards::physics::volcano::RoofClass::Timber,
    }];
    let ctx = hz::SettlementCtx {
        site: &site,
        tables: &tables,
        weather: &weather,
        day_min: 1440,
        settle_km: 1.0,
        tech: we_contracts::genesis::TechTier::DEFAULT,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let mut l = hz::HazardLedger::new();
    // dry enough for the cells of an outdoor place to burn
    l.state.fuel.insert(Fuel::Timber, 10.0);
    l.events.push(HazardEvent {
        id: "fire.d10.0".into(),
        day: 10,
        minute: 1380,
        dur_min,
        near: true,
        start: 10 * 1440 + 1380,
        // a house burns by its own fire, an open place by the front that reaches it
        data: if indoor {
            HazardKind::HouseFire { place }
        } else {
            HazardKind::WildfireReach {
                fire: "f1".to_string(),
                fuel: Fuel::Timber,
                moisture: 10.0,
                ros: 0.5,
                bearing: 0.0,
                bldg_p: 0.0,
            }
        },
    });
    hz::daily(&mut l, &ctx, 10);
    assert_eq!(
        l.burning.get(&place).map(|b| b.until),
        Some(10 * 1440 + 1380 + dur_min),
        "the daily step wrote the row"
    );
    l
}

/// Starts the scene at 00:10 local time of local day 11, at longitude 120 E of a world whose
/// epoch is year 1400, after its place caught fire at 23:00 for `dur_min` minutes. Returns
/// (lit cells, burning room).
fn started(mut s: Scene, dur_min: i64) -> (bool, bool) {
    const EPOCH_MIN: i64 = 1400 * 525_600;
    // 120 E is 8 h ahead: local day 11 00:10 is 16:10 of day 10 at longitude 0
    let start = Instant::at_minute(EPOCH_MIN + 10 * 1440 + 16 * 60 + 10);
    let site = SiteId {
        cell: CellId(0),
        nth: 0,
    };
    let (mut st, mut data) = world();
    st.epoch = Epoch::new(Instant::at_minute(EPOCH_MIN));
    let mut ss = SiteState::new(site, 45.0, 120.0, start, 1440);
    ss.hazards = burnt_at_night(s.place, s.indoors, dur_min);
    st.sites.insert(site, ss);
    s.site = Some(site);
    s.start = start;
    s.minute = start.minute().0;
    begin(&mut s, &mut st, &mut data);
    let cells = s
        .fire
        .fires
        .values()
        .any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)));
    (cells, s.fire.room.as_ref().is_some_and(|r| r.any_burning()))
}

/// Review fix (spec-body-env:SPEC5-02): the row's end is a ledger minute (local solar time since
/// the epoch). Read with the world minute no fire ever burns; read without the longitude the
/// fire that went out at midnight is lit again.
#[test]
fn hazard_fires_are_read_on_the_ledger_clock_of_the_site() {
    assert_eq!(
        started(scene("ledger_clock"), 90),
        (true, false),
        "burns until 00:30"
    );
    assert_eq!(
        started(scene("ledger_clock"), 60),
        (false, false),
        "out at 00:00"
    );
    assert_eq!(
        started(room("ledger_clock_room"), 90),
        (false, true),
        "the room burns until 00:30"
    );
    assert_eq!(
        started(room("ledger_clock_room"), 60),
        (false, false),
        "the room is out at 00:00"
    );
}

/// The leg carries nobody (run and walk speed 0): in panic near a burning cell he has no flight to
/// take, so he presses his wound. With a leg that runs he flees first.
#[test]
fn who_cannot_run_is_offered_no_flight_and_presses_his_wound() {
    let mut s = scene("flee-lame");
    let a = add(&mut s, 1, 15.0, 15.0);
    add_cells(&mut s, Fuel::Grass, 5.0, 1.0, Some(Xy::new(0.5, 0.5)));
    assert!(danger(&s, a), "a cell burns");
    assert!(
        crate::fire::flux_at(&s, a).0 < CONTINUOUS_SAFE_KW_M2,
        "too far for the step away from heat"
    );
    let leg = WoundSpec {
        id: None,
        part: Some(BodyPart::LeftLeg),
        kind: WoundKind::Blunt,
        severity: 5,
        bleed_ml_min: 40.0,
        dirty_water: false,
    };
    assert!(crate::hazards::put_wound(&mut s, a, "test.leg", 0, &leg));
    let reg = crate::registry::standard();
    let x = s.actor_mut(a).unwrap();
    x.fear = FearState::Panic;
    x.run_ms = Some(4.0);
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| i.action),
        Some(ActionId::FireFlee)
    );
    let x = s.actor_mut(a).unwrap();
    (x.walk_ms, x.run_ms) = (Some(0.0), Some(0.0));
    assert_eq!(offer_flee(&s, a), vec![]);
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| (i.action, i.target)),
        Some((ActionId::PressWound, Target::Myself))
    );
}

/// A lit campfire of a known power at a point.
fn campfire(s: &mut Scene, at: Xy, power_w: f64) {
    let mut src = new_source(SourceKind::Campfire, 5.0, 0.0, true);
    src.power_w = Some(power_w);
    s.fire.fires.insert(
        FireId::World(1),
        PlaceFire {
            body: FireBody::Source(src),
            at,
            label: FireLabel::Hearth,
            radius_m: 0.0,
        },
    );
}

fn dark(s: &mut Scene) {
    s.env.as_mut().unwrap().lux = 0.0;
}

/// The percepts of the whole perceive point.
fn sensed(s: &mut Scene) -> crate::scene::Percepts {
    let mut p = crate::scene::Percepts::new();
    crate::registry::standard().perceive(s, &mut p).unwrap();
    p
}

/// A hearth is the light of a dark room: by it two men see each other. 1 cd is 76.65 W of flame.
#[test]
fn a_hearth_lights_a_dark_room() {
    let run = |lit: bool| {
        let mut s = room("hearth-light");
        dark(&mut s);
        let a = add(&mut s, 1, 2.0, 3.0);
        let b = add(&mut s, 2, 4.0, 3.0);
        s.actor_mut(a).unwrap().facing = we_core::units::Compass::new(90.0);
        s.actor_mut(b).unwrap().facing = we_core::units::Compass::new(270.0);
        if lit {
            campfire(&mut s, Xy::new(3.0, 3.0), 10_000.0);
        }
        let p = sensed(&mut s);
        let sees = |me: ActorId, other: ActorId| {
            p.get(&me).is_some_and(|l| l.iter().any(|x| x.src == we_contracts::perception::PerceptSource::Actor(other) && matches!(x.level, we_contracts::scales::PerceptLevel::Sight(v) if v != we_contracts::scales::SightLevel::None)))
        };
        let lux = [a, b].map(|x| crate::fire::flame_lux_at(&s, s.pos(x).unwrap()));
        (lux, sees(a, b), sees(b, a))
    };
    assert_eq!(run(false), ([0.0, 0.0], false, false));
    let (lux, ab, ba) = run(true);
    assert!(lux.iter().all(|l| (l - 130.46).abs() < 0.02), "{lux:?}");
    assert!(ab && ba);
}

#[test]
fn a_wall_keeps_the_light_of_a_fire_in() {
    let mut s = scene("light-wall");
    s.perception.room = Some(we_perception::senses::rooms::Room {
        x0: 0.0,
        y0: 0.0,
        x1: 5.0,
        y1: 20.0,
    });
    campfire(&mut s, Xy::new(4.0, 5.0), 10_000.0);
    assert!(crate::fire::flame_lux_at(&s, Xy::new(3.0, 5.0)) > 100.0);
    assert_eq!(crate::fire::flame_lux_at(&s, Xy::new(5.25, 5.0)), 0.0);
    assert_eq!(
        crate::fire::lux_at(&s, Xy::new(5.25, 5.0)),
        s.lux(),
        "outside there is the light of the day"
    );
}

/// 45 min in moments of 6 s: the 450th puts the torch out for good, in the hand and on the ground.
#[test]
fn a_torch_burns_out_after_its_time() {
    for on_the_ground in [false, true] {
        let mut s = scene("burn-out");
        dark(&mut s);
        let a = add(&mut s, 1, 5.0, 5.0);
        let i = crate::fixtures::torch(&mut s, 1, a);
        if on_the_ground {
            s.actor_mut(a).unwrap().hands = vec![None, None];
            let x = s.items.get_mut(&i).unwrap();
            (x.holder, x.slot, x.at) = (None, None, Some(Xy::new(5.0, 5.0)));
        }
        let here = Xy::new(5.0, 5.0);
        for _ in 0..449 {
            assert!(FireActsLink
                .resolve(&mut s, &Moves::new())
                .unwrap()
                .is_empty());
        }
        assert!(
            s.items[&i].lit() && crate::fire::flame_lux_at(&s, here) > 0.0 && s.effects.is_empty()
        );
        let ev = FireActsLink.resolve(&mut s, &Moves::new()).unwrap();
        assert!(
            matches!(
                ev[..],
                [SceneEvent {
                    kind: SceneEventKind::FireOut {
                        cause: FireOutCause::BurntOut,
                        ..
                    },
                    ..
                }]
            ),
            "{ev:?}"
        );
        assert!(!s.items.contains_key(&i) && !s.actors[&a].holds(i));
        assert_eq!(
            s.effects,
            vec![Effect::ItemState {
                item: i,
                from: None,
                to: ItemState::Broken
            }]
        );
        assert_eq!(crate::fire::flame_lux_at(&s, here), 0.0);
    }
}

/// A lamp that has burnt its oil goes out and is filled again; that nobody counts the oil is a gap.
#[test]
fn a_lamp_goes_out_and_is_filled_again() {
    let mut s = scene("lamp-out");
    let a = add(&mut s, 1, 5.0, 5.0);
    let i = crate::fixtures::give(
        &mut s,
        1,
        "oil_lamp",
        we_contracts::scales::ItemKind::Light,
        0.5,
        a,
    );
    let x = s.items.get_mut(&i).unwrap();
    (x.state, x.burn_min, x.burnt_s, x.lumen) = (
        ItemState::Lit,
        Some(LAMP_BURN_MIN),
        LAMP_BURN_MIN * 60.0 - 1.0,
        Some(10.0),
    );
    assert_eq!(
        FireActsLink.resolve(&mut s, &Moves::new()).unwrap().len(),
        1
    );
    assert_eq!(
        (s.items[&i].state, s.items[&i].burnt_s),
        (ItemState::Whole, 0.0)
    );
    assert!(s.actors[&a].holds(i) && s.has_gap_for("fire.lamp_refilled", "oil_lamp"));
    assert_eq!(
        s.effects,
        vec![Effect::ItemState {
            item: i,
            from: None,
            to: ItemState::Whole
        }]
    );
}

/// Lighting and quenching a torch in the hand reach the world's record at once.
#[test]
fn a_torch_lit_or_quenched_in_the_scene_is_so_in_the_world() {
    let mut s = scene("torch-record");
    let a = add(&mut s, 1, 5.0, 5.0);
    campfire(&mut s, Xy::new(5.2, 5.0), 1_000.0);
    let i = crate::fixtures::torch(&mut s, 1, a);
    s.items.get_mut(&i).unwrap().state = ItemState::Whole;
    assert!(
        apply_torch(
            &mut s,
            a,
            &Intent::new(ActionId::FireTorch, Target::Item(i))
        )
        .done
    );
    assert!(
        apply_quench(
            &mut s,
            a,
            &Intent::new(ActionId::FireQuench, Target::Item(i))
        )
        .done
    );
    let want = [ItemState::Lit, ItemState::Whole].map(|to| Effect::ItemState {
        item: i,
        from: None,
        to,
    });
    assert_eq!(s.effects, want);
    // one that is burnt out is not lit again
    s.items.get_mut(&i).unwrap().burnt_s = 45.0 * 60.0;
    assert!(offer_torch(&s, a).is_empty());
}

/// A crackle of 50 dB at 1 m against 35 dB of quiet: heard at 2 m, not at 40 m.
#[test]
fn a_fire_is_heard_near_and_not_far() {
    let mut s = scene("crackle");
    s.side_m = 60.0;
    s.config.crackle_db_1m = Some(50.0);
    let near = add(&mut s, 1, 12.0, 10.0);
    let far = add(&mut s, 2, 50.0, 10.0);
    let deaf = add(&mut s, 3, 10.0, 12.0);
    let asleep = add(&mut s, 4, 8.0, 10.0);
    s.actor_mut(deaf).unwrap().hearing_loss_db = f64::INFINITY;
    s.actor_mut(asleep).unwrap().asleep = true;
    campfire(&mut s, Xy::new(10.0, 10.0), 10_000.0);
    let mut p = crate::scene::Percepts::new();
    crate::fire::percepts(&mut s, &mut p);
    let hears = |a: ActorId| {
        p.get(&a).is_some_and(|l| {
            l.iter().any(|x| {
                matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_))
                    && x.what.iter().any(|w| w.as_str() == "fire")
            })
        })
    };
    assert_eq!(
        [near, far, deaf, asleep].map(hears),
        [true, false, false, false],
        "{p:?}"
    );
    s.config.crackle_db_1m = None;
    let mut p = crate::scene::Percepts::new();
    crate::fire::percepts(&mut s, &mut p);
    assert!(p
        .values()
        .flatten()
        .all(|x| !matches!(x.level, we_contracts::scales::PerceptLevel::Hearing(_))));
    assert!(s.has_gap("fire.crackle_db_1m"));
}

/// Smoke is smelled all over a room, outdoors only downwind of the fire (the wind blows from the north).
#[test]
fn smoke_is_smelled_indoors_and_downwind() {
    let smells = |s: &mut Scene| {
        let mut p = crate::scene::Percepts::new();
        crate::fire::percepts(s, &mut p);
        let smoke = |x: &we_contracts::perception::Percept| {
            x.level
                == we_contracts::scales::PerceptLevel::Smell(
                    we_contracts::scales::SmellLevel::Faint,
                )
        };
        s.actors
            .keys()
            .map(|a| p.get(a).is_some_and(|l| l.iter().any(smoke)))
            .collect::<Vec<bool>>()
    };
    let mut s = room("smoke-in");
    add(&mut s, 1, 1.0, 1.0);
    campfire(&mut s, Xy::new(5.0, 5.0), 10_000.0);
    assert_eq!(smells(&mut s), vec![true]);
    let mut s = scene("smoke-out");
    s.side_m = 60.0;
    add(&mut s, 1, 30.0, 10.0);
    add(&mut s, 2, 30.0, 50.0);
    campfire(&mut s, Xy::new(30.0, 30.0), 10_000.0);
    assert_eq!(
        smells(&mut s),
        vec![true, false],
        "south of it, north of it"
    );
}

/// Who makes no fire has no hearth, and is told that it is his kind; one man in the room is enough to light it.
#[test]
fn a_people_without_fire_has_no_hearth() {
    use we_contracts::fight::SpeciesCard;
    let flyer = |s: &mut Scene, n: u64| {
        let a = add(s, n, 2.0, 2.0);
        s.actor_mut(a).unwrap().species = Some(crate::scene::SpeciesBody {
            profile: crate::fixtures::people_of(7, "flyer"),
            card: SpeciesCard {
                run: true,
                swim: true,
            },
        });
        a
    };
    let hearths = |men: bool, flyers: bool| {
        let mut s = room("hearth-of-whom");
        s.outside.as_mut().unwrap().air_c = -5.0;
        s.tech = we_contracts::genesis::TechTier::Medieval;
        if men {
            add(&mut s, 1, 3.0, 3.0);
        }
        if flyers {
            flyer(&mut s, 2);
        }
        place_fires_from_world(&mut s);
        s.fire.fires.values().filter(|f| f.lit()).count()
    };
    assert_eq!(hearths(false, true), 0);
    assert!(hearths(true, false) > 0 && hearths(true, true) > 0);
    assert!(
        hearths(false, false) > 0,
        "an empty room keeps the hearth of its people"
    );

    let mut s = scene("flyer-kindles");
    let a = flyer(&mut s, 1);
    crate::fixtures::plank(&mut s, 1, 2.0, a);
    assert!(offer_kindle(&s, a).is_empty());
    let none = |act: ActionId| Intent::new(act, Target::None);
    let why = [
        apply_kindle(&mut s, a, &none(ActionId::FireKindle)).reason,
        apply_feed(&mut s, a, &none(ActionId::FireFeed)).reason,
        apply_set(&mut s, a, &none(ActionId::FireSet)).reason,
        apply_torch(&mut s, a, &none(ActionId::FireTorch)).reason,
    ];
    assert!(why.iter().all(|r| *r == Some(PortFail::Species)), "{why:?}");
}

/// A door shut in the world is shut for the fire too; one the world did not touch stays as the fire left it.
#[test]
fn a_door_moved_in_the_world_is_moved_in_the_building_fire() {
    let mut s = room("siblings");
    let (east, west) = (PlaceId(2), PlaceId(3));
    let row = |p: PlaceId, open: bool| (p, PlaceKind::Room, Some(20.0), open);
    s.siblings = vec![row(east, true), row(west, false)];
    build_room_fire(&mut s);
    let doors = |s: &Scene| {
        s.fire
            .room
            .as_ref()
            .unwrap()
            .building
            .links
            .iter()
            .map(|l| l.door_open)
            .collect::<Vec<_>>()
    };
    assert_eq!(doors(&s), vec![Some(true), Some(false)]);
    // the fire burns the west door through
    let rf = s.fire.room.as_mut().unwrap();
    rf.building.set_door(rf.here, rf.rooms[&west], true);
    set_siblings(&mut s, vec![row(east, false), row(west, false)]);
    assert_eq!(doors(&s), vec![Some(false), Some(true)]);
    assert_eq!(s.siblings, vec![row(east, false), row(west, false)]);
}
