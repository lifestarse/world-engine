use crate::fire::FireBody;
use crate::fixtures::*;
use crate::hazards;
use crate::ids::{PortFail, PortId, Target};
use crate::registry::{LinkWorld, LinkWorldData, PortCall, Primitive};
use crate::scene::{DeathCause, MoveRec, Moves, Percepts, Scene, SceneEventKind};
use we_contracts::scales::{ItemKind, PerceptFlag, Volume};
use we_core::id::{CellId, SiteId};
use we_hazards::local::{HazardEvent, HazardKind};
use we_sim::state::SiteState;
use we_sim::WorldState;

fn site() -> SiteId {
    SiteId {
        cell: CellId(0),
        nth: 0,
    }
}

fn world_with(events: Vec<HazardEvent>) -> (WorldState, LinkWorldData) {
    let (mut st, data) = world();
    // The events of these tests are stamped in scene minutes. The ledger counts minutes of the
    // site's local days since the epoch, so the site stands on the prime meridian of a world whose
    // epoch is minute 0: there both clocks agree.
    st.epoch = we_core::time::Epoch::new(we_core::time::Instant::at_minute(0));
    let mut ss = SiteState::new(site(), 45.0, 0.0, start(), 1440);
    ss.hazards.events = events;
    ss.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    st.sites.insert(site(), ss);
    (st, data)
}

fn event(id: &str, start_min: i64, dur: i64, data: HazardKind) -> HazardEvent {
    HazardEvent {
        id: id.to_string(),
        day: 0,
        minute: start_min,
        dur_min: dur,
        near: true,
        start: start_min,
        data,
    }
}

fn quake() -> HazardEvent {
    event(
        "quake.d0.0",
        600,
        1,
        HazardKind::Quake {
            mw: 6.5,
            dist_km: 20.0,
            mmi: 8.0,
            collapse: 0.0,
            main: true,
            level: 2,
        },
    )
}

fn what(p: &Percepts, a: we_core::id::ActorId, code: &str) -> bool {
    p.get(&a)
        .is_some_and(|l| l.iter().any(|x| x.what.iter().any(|w| w.as_str() == code)))
}

/// A hand-made stream for direct calls of the morale port, one per person 'i'. It stands in for the
/// resolver's: that the resolver keys its stream per moment and actor is checked where the key is made
/// (we-fight, `resolver_gives_morale_the_moments_events_and_a_stream_per_actor_and_moment`).
fn fear_rng(i: u64) -> we_core::rng::Stream {
    we_core::rng::Stream::root(SEED).sub(("fear", 0u32, pid(i)))
}

#[test]
fn a_quake_is_felt_only_in_its_moment() {
    let (mut st, mut data) = world_with(vec![quake()]);
    let mut s = scene("quake");
    s.site = Some(site());
    let a = add(&mut s, 1, 5.0, 5.0);
    begin(&mut s, &mut st, &mut data);
    assert_eq!(hazards::window(&s), (600, 601));
    let mut p = Percepts::new();
    hazards::signs(&s, &mut p);
    assert!(what(&p, a, "hazard_quake") && what(&p, a, "hazard_rumble"));
    assert!(p[&a].iter().any(|x| x.flags.contains(&PerceptFlag::Threat)));
    // at minute 700 nothing is felt
    s.minute = 700;
    s.moment = 1000;
    let mut p2 = Percepts::new();
    hazards::signs(&s, &mut p2);
    assert!(p2.is_empty());
}

#[test]
fn resolve_announces_a_hazard_exactly_once() {
    let (mut st, mut data) = world_with(vec![quake()]);
    let mut s = scene("quake_once");
    s.site = Some(site());
    add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    let n = |ev: &[crate::scene::SceneEvent]| {
        ev.iter()
            .filter(|e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "quake"))
            .count()
    };
    let e1 = reg.resolve(&mut s, &Moves::new()).unwrap();
    let e2 = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert_eq!((n(&e1), n(&e2)), (1, 0));
    // the port sees it
    let r = reg.call_port(&mut s, pid(1), PortId::HazardAt, &PortCall::default());
    assert_eq!(r.data["quake"], 1.0);
    assert_eq!(r.data["outdoor"], 1.0);
    assert_eq!(r.data["damage"], 0.0);
}

#[test]
fn a_certain_death_needs_no_roll_and_is_recorded_as_applied() {
    let ev = event(
        "tsunami.d0.0",
        600,
        30,
        HazardKind::Tsunami {
            wave_m: 12.0,
            death: 1.0,
        },
    );
    let (mut st, mut data) = world_with(vec![ev]);
    let mut s = scene("tsunami");
    s.site = Some(site());
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    let dead: Vec<_> = evs
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                SceneEventKind::Death {
                    cause: DeathCause::CarriedAway
                }
            )
        })
        .filter_map(|e| e.actor)
        .collect();
    assert_eq!(dead, vec![a, b]);
    assert!(!s.actors[&a].alive && !s.actors[&b].alive);
    // nobody is harmed twice, in the scene or by the day
    assert!(reg
        .resolve(&mut s, &Moves::new())
        .unwrap()
        .iter()
        .all(|e| !matches!(e.kind, SceneEventKind::Death { .. })));
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let ss = w.state.sites.get(site()).unwrap();
    assert_eq!(ss.hazards.applied["tsunami.d0.0"].len(), 2);
    // The site ledger is the only record of the settled (DECISIONS 29), so its daily trim must drop
    // the scene's record together with the event: kept while the event is in the window, gone with it.
    use we_hazards::local as hz;
    let who = we_core::id::PersonId(1);
    let day_min = i64::from(ss.day_min());
    let hsite = ss.hazard_site.clone().unwrap();
    let tables = hz::tables_for(&hsite, f64::from(ss.day_min()));
    let dice = we_sim::hazards::site_dice(w.state.seed, site());
    let params = hz::HazardParams::default();
    let ctx = hz::SettlementCtx {
        site: &hsite,
        tables: &tables,
        weather: &DryDay,
        day_min,
        settle_km: 1.0,
        tech: ss.tech,
        places: &[],
        people: &[],
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let mut ledger = ss.hazards.clone();
    let next = HazardEvent {
        id: "quake.d1.0".into(),
        day: 1,
        start: day_min + 600,
        ..quake()
    };
    ledger.applied.insert(next.id.clone(), [who].into());
    ledger.events.push(next);
    hz::daily(&mut ledger, &ctx, params.ledger_days);
    assert_eq!(
        ledger.applied["tsunami.d0.0"].len(),
        2,
        "the last day of the window keeps the record"
    );
    assert!(ledger.done.contains("tsunami.d0.0") && ledger.done.contains("quake.d1.0"));
    hz::daily(&mut ledger, &ctx, params.ledger_days + 1);
    assert!(
        ledger.events.iter().all(|e| e.id != "tsunami.d0.0")
            && !ledger.done.contains("tsunami.d0.0")
    );
    assert!(
        !ledger.applied.contains_key("tsunami.d0.0"),
        "the record goes with its event"
    );
    assert!(
        ledger.events.iter().any(|e| e.id == "quake.d1.0") && ledger.done.contains("quake.d1.0")
    );
    assert!(
        ledger.applied["quake.d1.0"].contains(&who),
        "a younger event keeps its people"
    );
}

#[test]
fn storm_precursor_before_onset_and_no_harm_indoors() {
    let ev = event(
        "storm.d0.0",
        630,
        120,
        HazardKind::Storm {
            gust_ms: 35.0,
            level: 2,
            trees: 1.0,
            cover: 1.0,
        },
    );
    let (mut st, mut data) = world_with(vec![ev]);
    let mut s = room("storm");
    s.site = Some(site());
    let a = add(&mut s, 1, 3.0, 3.0);
    let reg = begin(&mut s, &mut st, &mut data);
    // 30 min before the onset: the rising wind is heard, not yet a threat
    let c = hazards::cues(&s);
    assert_eq!(c.len(), 1);
    assert!(!c[0].threat && c[0].cue == we_hazards::local::CueKind::StormWind);
    s.config.hazard_lead_min = 0;
    assert!(hazards::cues(&s).is_empty());
    // at the onset indoors: announced, nobody is crushed by trees under a roof
    s.minute = 630;
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(evs
        .iter()
        .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })));
    assert!(s.actors[&a].alive);
    assert!(s
        .effects
        .iter()
        .all(|e| !matches!(e, we_contracts::effect::Effect::Wound { .. })));
}

#[test]
fn a_scene_without_a_settlement_has_no_hazards() {
    let (mut st, mut data) = world();
    let mut s = scene("nowhere");
    add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(s.hazards.ledger.is_none());
    assert!(hazards::cues(&s).is_empty());
    assert!(reg.resolve(&mut s, &Moves::new()).unwrap().is_empty());
}

/// The outcome of one hazard event for one person, as a comparable text: "death", or the wounds.
fn outcome(dead: bool, wounds: Vec<we_contracts::effect::WoundSpec>) -> String {
    if dead {
        "death".to_string()
    } else {
        format!("{wounds:?}")
    }
}

/// A dry day for the daily stepper (the scene harm rules read no weather).
struct DryDay;
impl we_hazards::local::WeatherSource for DryDay {
    fn hours(&self, _d: we_hazards::local::WorldDay) -> we_hazards::local::DayHours {
        we_hazards::local::DayHours::default()
    }
    fn month(&self, _d: we_hazards::local::WorldDay) -> we_hazards::local::MonthClimate {
        we_hazards::local::MonthClimate::default()
    }
}

#[test]
fn scene_harm_is_the_daily_harm_of_the_same_event() {
    // stubs:S4: the scene resolves an event with the daily step's own settlement context (site
    // dice, simulated disc, the site's facts), so a person in a scene gets exactly the collapse,
    // death or wound the day would have given him.
    use we_contracts::effect::Effect;
    use we_hazards::local::{self as hz, PersonInfo, PlaceInfo, WorldEffect};
    let mut seen = std::collections::BTreeSet::new();
    for k in 0..16u32 {
        let id = format!("quake.d0.{k}");
        let ev = event(
            &id,
            600,
            1,
            HazardKind::Quake {
                mw: 7.0,
                dist_km: 10.0,
                mmi: 9.0,
                collapse: 0.5,
                main: true,
                level: 3,
            },
        );
        let (mut st, mut data) = world_with(vec![ev.clone()]);
        let mut s = room(&format!("harm_{k}"));
        s.site = Some(site());
        let a = add(&mut s, 1, 3.0, 3.0);
        let (h, kg) = (s.actors[&a].height_m(), s.actors[&a].sheet.mass_kg);
        let reg = begin(&mut s, &mut st, &mut data);
        let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
        let dead = evs
            .iter()
            .any(|e| matches!(e.kind, SceneEventKind::Death { .. }) && e.actor == Some(a));
        // the scene names its wounds by the ids of its sheet; the day's effects leave the id to the body
        let sent: Vec<we_contracts::effect::WoundSpec> = s
            .effects
            .iter()
            .filter_map(|e| {
                if let Effect::Wound { who, wound } = e {
                    (*who == a).then(|| wound.clone())
                } else {
                    None
                }
            })
            .collect();
        for w in &sent {
            assert!(
                w.id.is_some() && s.actors[&a].sheet.wounds.iter().any(|o| Some(o.id) == w.id),
                "event {id}: {w:?}"
            );
        }
        let wounds = sent
            .into_iter()
            .map(|w| we_contracts::effect::WoundSpec { id: None, ..w })
            .collect();
        let in_scene = outcome(dead, wounds);
        // the same event resolved by the daily step as we-sim hazards::local_day builds it
        let (st2, _) = world_with(vec![ev]);
        let ss = st2.sites.get(site()).unwrap();
        let hsite = ss.hazard_site.clone().unwrap();
        let tables = hz::tables_for(&hsite, f64::from(ss.day_min()));
        let dice = we_sim::hazards::site_dice(st2.seed, site());
        let params = hz::HazardParams::default();
        let (class, roof) = we_sim::hazards::building_class(ss.tech, &hsite, ss.town());
        assert_eq!(
            s.hazards.building,
            Some((class, roof)),
            "the scene resolves with the daily step's building"
        );
        let places = [PlaceInfo {
            id: s.place,
            indoor: true,
            home: Some(s.place),
            ground_burns: false,
            class,
            roof,
        }];
        let people = [PersonInfo {
            id: we_core::id::PersonId(1),
            place: Some(s.place),
            home: Some(s.place),
            height_m: h,
            mass_kg: kg,
            alive: true,
            in_scene: false,
        }];
        let ctx = hz::SettlementCtx {
            site: &hsite,
            tables: &tables,
            weather: &DryDay,
            day_min: i64::from(ss.day_min()),
            settle_km: we_sim::hazards::sim_footprint_km(st2.residents(site()).len()),
            tech: s.tech,
            places: &places,
            people: &people,
            hearths: &[],
            dice: &dice,
            params: &params,
        };
        let mut ledger = ss.hazards.clone();
        let fx = hz::daily(&mut ledger, &ctx, 0);
        let by_day_dead = fx
            .iter()
            .any(|e| matches!(e, WorldEffect::Death { event, .. } if *event == id));
        let by_day_wounds = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::Wound { event, wound, .. } = e {
                    (*event == id).then(|| wound.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(in_scene, outcome(by_day_dead, by_day_wounds), "event {id}");
        seen.insert(in_scene);
    }
    assert!(
        seen.len() >= 2,
        "the events must not all end alike: {seen:?}"
    );
}

#[test]
fn scene_start_takes_the_building_class_from_the_settlement() {
    // spec-body-env:SPEC5-05: the class follows the settlement's tech level and housing (s09 3.2).
    // None of these is the default pair (Timber, Timber) that a medieval grassland house gets.
    use we_contracts::genesis::TechTier;
    use we_hazards::local::BuildingClass;
    use we_hazards::physics::volcano::RoofClass;
    let cases = [
        (
            TechTier::Modern,
            true,
            (BuildingClass::Concrete, RoofClass::RcOld),
        ),
        (
            TechTier::Modern,
            false,
            (BuildingClass::Masonry, RoofClass::Timber),
        ),
        (
            TechTier::Industrial,
            false,
            (BuildingClass::Masonry, RoofClass::Sap),
        ),
    ];
    for (tech, urban, want) in cases {
        let (mut st, mut data) = world_with(vec![]);
        let ss = st.sites.get_mut(site()).unwrap();
        ss.set_tech(tech);
        ss.urban_share = if urban { 0.6 } else { 0.0 };
        let mut s = room("building_class");
        s.site = Some(site());
        add(&mut s, 1, 3.0, 3.0);
        begin(&mut s, &mut st, &mut data);
        assert_eq!(s.hazards.building, Some(want), "{tech:?}, urban {urban}");
    }
}

#[test]
fn a_flight_from_a_burning_scene_place_costs_only_a_burnt_home() {
    // stubs:S12: a wildfire front reaches the field of the scene. The person there runs unhurt and
    // keeps his home; only a home that burns itself is lost, scene or no scene.
    use we_contracts::effect::Effect;
    use we_contracts::keys::PlaceId;
    use we_contracts::scales::PlaceKind;
    use we_core::id::PersonId;
    use we_hazards::local::{self as hz, BuildingClass, PersonInfo, PlaceInfo, WorldEffect};
    use we_hazards::physics::volcano::RoofClass;
    let home = PlaceId(2);
    let id = "wildfire_reach.d0.0";
    // (flights, lost homes) told by the daily step, after a scene in the field or without one
    let day = |bldg_p: f64, with_scene: bool| -> (Vec<Option<PlaceId>>, Vec<PlaceId>) {
        let fuel = we_hazards::physics::sky::Fuel::Grass;
        let ev = event(
            id,
            600,
            60,
            HazardKind::WildfireReach {
                fire: "wf1".into(),
                fuel,
                moisture: 5.0,
                ros: 0.5,
                bearing: 90.0,
                bldg_p,
            },
        );
        let (mut st, mut data) = world_with(vec![ev]);
        let mut s = scene("field_fire");
        s.site = Some(site());
        s.place_kind = Some(PlaceKind::Field);
        let a = add(&mut s, 1, 5.0, 5.0);
        if with_scene {
            let reg = begin(&mut s, &mut st, &mut data);
            let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
            assert!(
                evs.iter()
                    .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })),
                "the front is announced"
            );
            assert!(s.actors[&a].alive);
            assert!(
                !s.effects.iter().any(|e| matches!(e, Effect::Wound { .. })),
                "{:?}",
                s.effects
            );
            reg.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut data), None)
                .unwrap();
        }
        let ss = st.sites.get(site()).unwrap();
        assert!(
            !ss.hazards.applied.contains_key(id),
            "a flight stays open for the daily step"
        );
        assert!(
            ss.hazards.fled.is_empty() && ss.hazards.displaced.is_empty(),
            "the scene takes no home"
        );
        let hsite = ss.hazard_site.clone().unwrap();
        let tables = hz::tables_for(&hsite, f64::from(ss.day_min()));
        let dice = we_sim::hazards::site_dice(st.seed, site());
        let params = hz::HazardParams::default();
        // a house of light timber, so that `bldg_p` is the chance that the embers light it
        let (class, roof) = (BuildingClass::Timber, RoofClass::Timber);
        let places = [
            PlaceInfo {
                id: s.place,
                indoor: false,
                home: None,
                ground_burns: true,
                class,
                roof,
            },
            PlaceInfo {
                id: home,
                indoor: true,
                home: Some(home),
                ground_burns: false,
                class,
                roof,
            },
        ];
        let people = [PersonInfo {
            id: PersonId(1),
            place: Some(s.place),
            home: Some(home),
            height_m: 1.7,
            mass_kg: 70.0,
            alive: true,
            in_scene: false,
        }];
        let ctx = hz::SettlementCtx {
            site: &hsite,
            tables: &tables,
            weather: &DryDay,
            day_min: i64::from(ss.day_min()),
            settle_km: 1.0,
            tech: s.tech,
            places: &places,
            people: &people,
            hearths: &[],
            dice: &dice,
            params: &params,
        };
        let mut ledger = ss.hazards.clone();
        let fx = hz::daily(&mut ledger, &ctx, 0);
        let flights = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::Fled {
                    event, displaced, ..
                } = e
                {
                    (event == id).then(|| displaced.and_then(|d| d.home))
                } else {
                    None
                }
            })
            .collect();
        let lost = fx
            .iter()
            .filter_map(|e| {
                if let WorldEffect::Displaced {
                    event, displaced, ..
                } = e
                {
                    if event == id {
                        displaced.home
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .collect();
        (flights, lost)
    };
    assert_eq!(
        day(0.0, false),
        (vec![None], vec![]),
        "the day tells the flight, the home stands"
    );
    assert_eq!(
        day(0.0, true),
        (vec![None], vec![]),
        "the same after the scene: the home stands"
    );
    assert_eq!(
        day(1.0, true),
        (vec![None], vec![home]),
        "the home itself burnt down"
    );
}

#[test]
fn a_settlement_without_hazard_facts_skips_harm_with_a_gap() {
    // stubs:S4: no substituted flat site; a certain death is not resolved against a stand-in.
    let ev = event(
        "tsunami.d0.0",
        600,
        30,
        HazardKind::Tsunami {
            wave_m: 12.0,
            death: 1.0,
        },
    );
    let (mut st, mut data) = world_with(vec![ev]);
    st.sites.get_mut(site()).unwrap().hazard_site = None;
    let mut s = scene("tsunami_no_site");
    s.site = Some(site());
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(s.hazards.site.is_none());
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(
        evs.iter()
            .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })),
        "still announced"
    );
    assert!(s.actors[&a].alive);
    assert!(s.diag.iter().any(|d| d.code == "hazards.no_site"));
}

struct Wx;
impl we_sim::oracles::WeatherOracle for Wx {
    fn at(
        &self,
        _lat: f64,
        _lon: f64,
        _at: we_core::time::Instant,
    ) -> Option<we_sim::oracles::WeatherSample> {
        None
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        _start: we_core::time::Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        Some(
            (0..hours)
                .map(|h| we_hazards::local::HazardHour {
                    temp_c: f64::from(h),
                    ..Default::default()
                })
                .collect(),
        )
    }
    fn month_climate(
        &self,
        _lat: f64,
        _lon: f64,
        _at: we_core::time::Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Some(we_hazards::local::MonthClimate::default())
    }
}

#[test]
fn scene_start_copies_the_settlement_site_and_the_day_weather() {
    let (mut st, mut data) = world_with(vec![quake()]);
    let mut own = we_hazards::local::Site::flat(we_planet::Biome::Desert);
    own.elev_m = 3.0;
    st.sites.get_mut(site()).unwrap().hazard_site = Some(own.clone());
    let mut s = scene("site_copy");
    s.site = Some(site());
    add(&mut s, 1, 5.0, 5.0);
    let mut or = we_sim::WorldOracles::bare();
    or.weather = Some(std::sync::Arc::new(Wx));
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    reg.install(&mut w).unwrap();
    reg.scene_start(&mut s, &mut w).unwrap();
    assert_eq!(s.hazards.site.as_ref(), Some(&own));
    let wx = s.hazards.weather.as_ref().expect("the oracle's day");
    assert_eq!(wx.hours.rows.len(), 24);
    assert_eq!(wx.hours.rows[5].temp_c, 5.0);
    assert!(!s.diag.iter().any(|d| d.code == "hazards.no_weather"));
    // without a weather oracle: a gap, not an invented dry day
    let (mut st2, mut data2) = world_with(vec![quake()]);
    let mut s2 = scene("site_copy2");
    s2.site = Some(site());
    begin(&mut s2, &mut st2, &mut data2);
    assert!(s2.hazards.weather.is_none());
    assert!(s2.diag.iter().any(|d| d.code == "hazards.no_weather"));
}

// ---------------------------------------------------------------- water, earth, items

fn pot(s: &mut Scene, who: we_core::id::ActorId) -> we_contracts::keys::ItemId {
    let p = give(s, 50, "pot", ItemKind::Container, 1.0, who);
    s.items.get_mut(&p).unwrap().cap_l = Some(3.0);
    p
}

#[test]
fn water_is_drawn_from_open_water_or_rain() {
    let mut s = scene("water");
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = crate::registry::standard();
    assert_eq!(
        reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default())
            .reason,
        Some(PortFail::NoContainer)
    );
    let p = pot(&mut s, a);
    assert_eq!(
        reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default())
            .reason,
        Some(PortFail::NoWater)
    );
    assert!(
        !reg.call_port(&mut s, a, PortId::WaterCarry, &PortCall::default())
            .ok
    );
    // rain: 1 mm on 1 m2 is 1 kg; no rain, no water
    let rain = PortCall {
        method: Some("rain".into()),
        ..Default::default()
    };
    assert_eq!(
        reg.call_port(&mut s, a, PortId::WaterDraw, &rain).reason,
        Some(PortFail::NoRain)
    );
    assert!((crate::water::rain_kg(10.0, 1.0, 3600.0) - 10.0).abs() < 1e-9);
    // open water fills the pot at once: round(cap) units of 1 kg
    s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt {
        depth_m: 0.5,
        flow_ms: 0.2,
        flow_to: Some(we_core::units::Compass::new(90.0)),
        temp_c: Some(8.0),
        temp_gap: None,
        temp_hours_needed: None,
        bottom: we_contracts::keys::PropKey::new("gravel").unwrap(),
        kind: we_contracts::keys::PropKey::new("river").unwrap(),
        wade: we_contracts::scales::WadeLevel::Knee,
        lake_depth_m: None,
        temp_window_full: true,
    });
    let r = reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default());
    assert!(r.ok && r.finished);
    assert_eq!(s.items[&p].water_units, 3);
    assert_eq!(s.items[&p].temp_c, Some(8.0));
    assert!(
        reg.call_port(&mut s, a, PortId::WaterCarry, &PortCall::default())
            .ok
    );
}

#[test]
fn earthworks_take_their_time_and_partial_work_persists() {
    let (mut st, mut data) = world();
    let mut s = scene("dig");
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    let plan = PortCall {
        class: Some("el.dig_ditch".into()),
        seconds: Some(18.0),
        ..Default::default()
    };
    let keep = PortCall {
        primitive: Primitive::KeepDoing,
        ..plan.clone()
    };
    let r1 = reg.call_port(&mut s, a, PortId::WaterDig, &plan);
    assert!(r1.ok && !r1.finished);
    assert!((r1.data["frac"] - 6.0 / 18.0).abs() < 1e-9);
    let r2 = reg.call_port(&mut s, a, PortId::WaterDig, &keep);
    assert!(!r2.finished);
    let r3 = reg.call_port(&mut s, a, PortId::WaterDig, &keep);
    assert!(r3.finished && r3.ok);
    // REQ-TRACEKEY: the finished ditch leaves a Dug trace keyed by what it is.
    assert!(s.effects.iter().any(|e| matches!(e, we_contracts::effect::Effect::Trace { kind: we_contracts::effect::TraceKind::Dug, key, .. } if key.as_str() == "ditch")), "{:?}", s.effects);
    // a second job stopped half way leaves a partial feature
    reg.call_port(
        &mut s,
        a,
        PortId::WaterDam,
        &PortCall {
            seconds: Some(12.0),
            ..Default::default()
        },
    );
    let stop = reg.call_port(
        &mut s,
        a,
        PortId::WaterDam,
        &PortCall {
            primitive: Primitive::Stop,
            ..Default::default()
        },
    );
    assert!(stop.finished);
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let f = crate::water::features_at(&w, s.place);
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].frac, 1.0);
    assert!((f[1].frac - 0.5).abs() < 1e-9);
    assert_eq!(f[1].by, a);
    // a job without a duration is refused (no invented norm)
    assert_eq!(
        reg.call_port(&mut s, a, PortId::WaterDrain, &PortCall::default())
            .reason,
        Some(PortFail::NoVerb)
    );
}

#[test]
fn shelter_is_a_state_and_cuts_wind_and_rain() {
    let mut s = scene("shelter");
    let a = add(&mut s, 1, 5.0, 5.0);
    s.env.as_mut().unwrap().rain_mm = 4.0;
    let reg = crate::registry::standard();
    // taking cover is a state, finished at once (w2 7.1)
    let r = reg.call_port(&mut s, a, PortId::HazardShelter, &PortCall::default());
    assert!(r.ok && r.finished);
    let e = crate::water::sheltered_env(&s, a).unwrap();
    assert_eq!(e.rain_mm, 0.0);
    assert!((e.wind_ms - 3.0 * (1.0 - crate::water::TAKE_COVER)).abs() < 1e-9);
    // building a shelter is a timed job that does finish
    let build = PortCall {
        method: Some("build".into()),
        seconds: Some(12.0),
        ..Default::default()
    };
    assert!(
        !reg.call_port(&mut s, a, PortId::HazardShelter, &build)
            .finished
    );
    let r = reg.call_port(
        &mut s,
        a,
        PortId::HazardShelter,
        &PortCall {
            primitive: Primitive::KeepDoing,
            ..build
        },
    );
    assert!(r.finished && r.ok);
    assert_eq!(s.actors[&a].shelter, Some(crate::water::SHELTER_COVER));
}

// ---------------------------------------------------------------- the whole pipeline

fn scenario(key: &str) -> (Scene, WorldState, LinkWorldData) {
    let (mut st, mut data) = world_with(vec![quake()]);
    let mut s = scene(key);
    s.site = Some(site());
    s.config.crackle_db_1m = Some(50.0);
    for i in 0..4u64 {
        add_side(&mut s, i + 1, 4.0 + i as f64, 8.0, 1);
        add_side(&mut s, i + 11, 4.0 + i as f64, 9.0, 2);
        give(&mut s, 100 + i, "sword", ItemKind::Weapon, 1.5, pid(i + 1));
        give(&mut s, 200 + i, "spear", ItemKind::Weapon, 2.0, pid(i + 11));
    }
    torch(&mut s, 1, pid(1));
    plank(&mut s, 2, 2.0, pid(12));
    begin(&mut s, &mut st, &mut data);
    crate::fight::open_fight(&mut s);
    (s, st, data)
}

#[test]
fn morale_uses_the_world_stress_and_morale_config() {
    // spec-mind-perc:F5: the morale port gets each person's stress and the world's MoraleConfig
    use we_contracts::fight::FightPorts;
    let mut or = we_sim::WorldOracles::bare();
    or.mind.morale.stress_shift = 77.0;
    let (mut st, mut data) = world_with(vec![]);
    let who = st
        .add_person(&or, we_sim::PersonInit::new("morale.fighter", site()))
        .unwrap()
        .0;
    st.people.get_mut(who).unwrap().mind.stress = we_mind::mind::mood::StressAnchor {
        m: start().minute().0,
        v: 600,
    };
    let mut s = scene("morale_load");
    s.site = Some(site());
    let a = we_core::id::ActorId::Person(who);
    s.actors.insert(
        a,
        crate::scene::SceneActor::person(a, we_core::geo::Xy::new(5.0, 5.0)),
    );
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(&mut st, &mut data).with_oracles(&or);
    reg.install(&mut w).unwrap();
    reg.scene_start(&mut s, &mut w).unwrap();
    assert_eq!(s.morale.stress.get(&a), Some(&600));
    assert_eq!(s.morale.config.as_ref().map(|c| c.stress_shift), Some(77.0));
    let ports = crate::fight::ScenePorts::of(&s);
    assert_eq!(
        (ports.stress.get(&a), ports.morale.stress_shift),
        (Some(&600), 77.0)
    );
    assert!(!s.diag.iter().any(|d| d.code == "fight.morale.no_config"));
    // no oracles: the defaults, with a gap
    let (s2, _, _) = scenario("morale_bare");
    assert!(s2.diag.iter().any(|d| d.code == "fight.morale.no_config"));
    // stress makes fear worse, never better (s07 3.4 + STRESS_SHIFT * clamp01(stress / 1000))
    let st2 = s2.fight.as_ref().unwrap();
    let rank = |f: Option<we_contracts::scales::FearState>| f.map_or(0, |f| f as u8);
    let mut calm = crate::fight::ScenePorts::of(&s2);
    calm.lux = Some(0.0);
    calm.morale.stress_shift = 100.0;
    let mut tense = crate::fight::ScenePorts::of(&s2);
    tense.lux = Some(0.0);
    tense.morale.stress_shift = 100.0;
    let mut worse = 0;
    for i in [1u64, 2, 3, 4, 11, 12, 13, 14] {
        tense.stress.insert(pid(i), 1000);
        let (r0, r1) = (
            rank(
                calm.morale(st2, pid(i), &[], fear_rng(i))
                    .value()
                    .map(|r| r.effect),
            ),
            rank(
                tense
                    .morale(st2, pid(i), &[], fear_rng(i))
                    .value()
                    .map(|r| r.effect),
            ),
        );
        assert!(r1 >= r0, "fighter {i}");
        worse += usize::from(r1 > r0);
    }
    assert!(worse > 0, "a stressed fighter in the dark fears more");
}

fn run(key: &str, moments: u32) -> (Scene, LinkWorldData, Vec<String>) {
    let (mut s, mut st, mut data) = scenario(key);
    let reg = crate::registry::standard();
    let mut trace = vec![];
    for m in 0..moments {
        reg.before_inputs(&mut s).unwrap();
        let mut p = Percepts::new();
        reg.perceive(&mut s, &mut p).unwrap();
        let mut moves = Moves::new();
        for a in s.present() {
            let side1 = s.actors[&a].side == Some(we_contracts::keys::SideId(1));
            let foe = s
                .nearest_where(a, |o| o.side != s.actors[&a].side && o.alive)
                .map(|x| x.0);
            let mut mv = MoveRec {
                fight: Some("strike".into()),
                target: foe.map_or(Target::None, Target::Actor),
                ..Default::default()
            };
            if side1 && m == 0 {
                mv.speech = Some(Volume::Shout);
            }
            moves.insert(a, mv);
        }
        let ev = reg.resolve(&mut s, &moves).unwrap();
        trace.push(format!("{m} {p:?} {}", serde_json::to_string(&ev).unwrap()));
        s.advance_clock();
    }
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    (s, data, trace)
}

#[test]
fn same_seed_same_scene() {
    let (s1, d1, t1) = run("battle", 6);
    let (s2, d2, t2) = run("battle", 6);
    assert_eq!(t1, t2);
    assert_eq!(
        serde_json::to_string(&s1.events).unwrap(),
        serde_json::to_string(&s2.events).unwrap()
    );
    assert_eq!(s1.effects, s2.effects);
    assert_eq!(s1.diag, s2.diag);
    assert_eq!(d1, d2);
    // the pipeline did things: fight events, the quake, an engagement record
    assert!(
        s1.events
            .iter()
            .any(|e| matches!(e.kind, SceneEventKind::Fight { .. })),
        "the fight produced events"
    );
    assert!(s1
        .events
        .iter()
        .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })));
    assert_eq!(d1.engagements.len(), 1);
    assert_eq!(s1.moment, 6);
    assert_eq!(s1.minute, 600);
    // another scene key gives another stream
    let (_, _, t3) = run("battle_b", 6);
    assert_ne!(t1, t3);
}

#[test]
fn the_scene_round_trips_through_serde() {
    let (s, _, _) = run("serde", 2);
    let j = serde_json::to_string(&s).unwrap();
    let back: Scene = serde_json::from_str(&j).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), j);
}

#[test]
fn talk_is_counted_and_battle_noise_drowns_words() {
    // a quiet talk: both hear words, the talk share is counted, rumor runs at the end without error
    let (mut st, mut data) = world();
    let mut s = scene("talk");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    let far = add(&mut s, 3, 19.5, 19.5);
    let reg = begin(&mut s, &mut st, &mut data);
    for m in 0..3 {
        reg.before_inputs(&mut s).unwrap();
        let mut p = Percepts::new();
        reg.perceive(&mut s, &mut p).unwrap();
        let mut moves = Moves::new();
        if m < 2 {
            moves.insert(
                a,
                MoveRec {
                    speech: Some(Volume::Normal),
                    target: Target::Actor(b),
                    ..Default::default()
                },
            );
        }
        reg.resolve(&mut s, &moves).unwrap();
        s.advance_clock();
    }
    assert!(s.perception.heard[&b].contains(&a));
    assert!(
        !s.perception.heard.get(&a).is_some_and(|h| h.contains(&far)),
        "the silent one was not heard"
    );
    assert_eq!(s.knowledge.moments, 3);
    assert_eq!(s.knowledge.talk[&a], 2);
    assert!(!s.knowledge.talk.contains_key(&b));
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    // in a melee of eight nobody hears a shout as words
    let (s2, _, _) = run("rumor", 3);
    assert!(s2.perception.heard.is_empty());
    assert_eq!(s2.knowledge.talk.len(), 4);
}

/// A talk where a speaks to b for two moments; a knows six town facts. Returns the rumor passed
/// and the world after the scene end.
fn rumor_talk(
    key: &str,
    cfg: impl Fn(&mut Scene),
) -> (
    Vec<(we_core::id::ActorId, we_core::id::ActorId, usize)>,
    WorldState,
) {
    use we_perception::knowledge::{value::Value, Learn};
    let (mut st, mut data) = world();
    let mut s = scene(key);
    cfg(&mut s);
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    s.actors.get_mut(&a).unwrap().ties.insert(b, (100, 100));
    s.actors.get_mut(&b).unwrap().ties.insert(a, (100, 100));
    for i in 0..6 {
        st.knowledge
            .learn(
                a,
                Learn::new(
                    we_contracts::keys::FactId::new(format!("town.fact{i}")).unwrap(),
                    Value::Int(i),
                    start(),
                )
                .with_imp(0.9),
            )
            .unwrap();
    }
    let reg = begin(&mut s, &mut st, &mut data);
    for _ in 0..2 {
        reg.before_inputs(&mut s).unwrap();
        let mut p = Percepts::new();
        reg.perceive(&mut s, &mut p).unwrap();
        let mut moves = Moves::new();
        moves.insert(
            a,
            MoveRec {
                speech: Some(Volume::Normal),
                target: Target::Actor(b),
                ..Default::default()
            },
        );
        reg.resolve(&mut s, &moves).unwrap();
        // the host says so of a statement he took in
        crate::knowledge::note_telling(&mut s, a, b);
        s.advance_clock();
    }
    assert!(s.perception.heard[&b].contains(&a), "b heard a in words");
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    (s.knowledge.passed.clone(), st)
}

#[test]
fn the_speaker_tells_the_hearer_and_the_rumor_config_is_read() {
    let (a, b) = (pid(1), pid(2));
    // the first scene key whose meeting passes something (keyed draws: deterministic)
    let key = (0..40)
        .map(|k| format!("rumor_talk_{k}"))
        .find(|k| !rumor_talk(k, |_| {}).0.is_empty())
        .expect("some meeting passes rumor");
    let (passed, st) = rumor_talk(&key, |_| {});
    // the speaker is the teller: a tells b (never the silent listener telling the speaker)
    assert!(
        passed
            .iter()
            .all(|(from, to, n)| (*from, *to) == (a, b) && *n > 0),
        "{passed:?}"
    );
    assert!(
        st.knowledge.memory(b).is_some(),
        "the hearer learnt from the speaker"
    );
    // spec-mind-perc:F8: the scene glue reads the configured rumor numbers, not the defaults
    let (none, _) = rumor_talk(&key, |s| s.config.rumor.per_meeting = 0);
    assert!(none.is_empty(), "per_meeting 0 passes nothing: {none:?}");
}

#[test]
fn attention_reads_the_configured_capacity() {
    // spec-mind-perc:F8: attend() uses LinkConfig.perception (s08 8.6), not a hard-coded default
    let noticed = |cap: Option<usize>| {
        let (mut st, mut data) = world();
        let mut s = scene("attention_cap");
        if let Some(c) = cap {
            s.config.perception.attention_capacity = c;
        }
        let obs = add(&mut s, 1, 10.0, 10.0);
        for n in 2..9 {
            add(&mut s, n, 10.0 + f64::from(n as u32), 12.0);
        }
        let reg = begin(&mut s, &mut st, &mut data);
        reg.before_inputs(&mut s).unwrap();
        let mut p = Percepts::new();
        reg.perceive(&mut s, &mut p).unwrap();
        p.get(&obs).map_or(0, |l| {
            l.iter()
                .map(|x| x.src)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        })
    };
    let (dflt, one) = (noticed(None), noticed(Some(1)));
    assert!(dflt > 1, "seven people in plain sight: {dflt}");
    assert!(one < dflt, "capacity 1 notices fewer: {one} vs {dflt}");
    // the config round-trips and a default stays out of the written form
    let c = crate::config::LinkConfig::default();
    assert!(!serde_json::to_string(&c)
        .unwrap()
        .contains("attention_capacity"));
    let mut c2 = c.clone();
    c2.perception.attention_capacity = 2;
    let back: crate::config::LinkConfig =
        serde_json::from_str(&serde_json::to_string(&c2).unwrap()).unwrap();
    assert_eq!(back, c2);
}

#[test]
fn the_rumor_talk_share_is_the_talkativeness_trait() {
    // spec-mind-perc:F7: s08 3.8 talk = mind.talk_share(traits_a), not the share of moments spoken
    let mut s = scene("talk_share");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    s.knowledge.moments = 4;
    s.knowledge.talk.insert(a, 4);
    let want = we_mind::mind::traits::traits_of(s.seed, we_core::id::PersonId(1))
        .share(we_mind::mind::traits::Trait::Talk);
    let p = crate::knowledge::pair_info(&s, a, b).unwrap();
    assert_eq!(p.talk_share, Some(want));
    assert!(want < 1.0, "a trait share, not 4 of 4 moments");
    // no moments counted yet: still the trait
    s.knowledge = Default::default();
    assert_eq!(
        crate::knowledge::pair_info(&s, a, b).unwrap().talk_share,
        Some(want)
    );
    // a creature has no traits: None (the rumor rule's 0.5)
    let c = we_core::id::ActorId::Creature(we_core::id::CreatureId(9));
    assert_eq!(
        crate::knowledge::pair_info(&s, c, b).unwrap().talk_share,
        None
    );
}

#[test]
fn fight_ports_use_the_scene_step_and_morale_repeats_on_one_stream() {
    let (s, _, _) = scenario("ports");
    use we_contracts::fight::FightPorts;
    let ports = crate::fight::ScenePorts::of(&s);
    assert_eq!(
        ports.step_seconds(we_contracts::scales::SceneKind::Fight),
        6.0
    );
    let st = s.fight.as_ref().unwrap();
    // no events for anybody: steady, no roll
    let m = ports.morale(st, pid(1), &[], fear_rng(1));
    assert_eq!(
        m.value().map(|r| r.effect),
        Some(we_contracts::scales::FearState::Steady)
    );
    // darkness alone is an event; the same stream gives the same answer
    let mut dark = crate::fight::ScenePorts::of(&s);
    dark.lux = Some(0.0);
    let a = dark
        .morale(st, pid(1), &[], fear_rng(1))
        .value()
        .map(|r| r.effect);
    let b = dark
        .morale(st, pid(1), &[], fear_rng(1))
        .value()
        .map(|r| r.effect);
    assert_eq!(a, b);
    // a fear shift from an intimidation can only make it worse
    let rank = |f: Option<we_contracts::scales::FearState>| f.map_or(0, |f| f as u8);
    dark.shift.insert(pid(1), 100.0);
    let c = dark
        .morale(st, pid(1), &[], fear_rng(1))
        .value()
        .map(|r| r.effect);
    assert!(rank(c) >= rank(a));
    // fear held in the scene is a floor
    dark.fear
        .insert(pid(1), we_contracts::scales::FearState::Panic);
    assert_eq!(
        dark.morale(st, pid(1), &[], fear_rng(1))
            .value()
            .map(|r| r.effect),
        Some(we_contracts::scales::FearState::Panic)
    );
}

// ---------------------------------------------------------------- we-world request 4 and passes 2, 4

#[test]
fn percepts_of_reads_the_perceive_point_and_leaves_the_scene_alone() {
    // we-world request pass 2: a read-only percepts_of(&Scene)
    let (mut s, _st, _data) = scenario("percepts_ro");
    let reg = crate::registry::standard();
    for _ in 0..2 {
        reg.before_inputs(&mut s).unwrap();
        let mut p = Percepts::new();
        reg.perceive(&mut s, &mut p).unwrap();
        reg.resolve(&mut s, &Moves::new()).unwrap();
        s.advance_clock();
    }
    let before = serde_json::to_string(&s).unwrap();
    let ro = crate::registry::percepts_of(&s).unwrap();
    assert_eq!(
        serde_json::to_string(&s).unwrap(),
        before,
        "percepts_of must not touch the scene"
    );
    assert!(!ro.is_empty());
    let mut p = Percepts::new();
    reg.perceive(&mut s, &mut p).unwrap();
    assert_eq!(
        format!("{ro:?}"),
        format!("{p:?}"),
        "the same percepts as the perceive point"
    );
}

#[test]
fn a_scene_item_is_built_from_a_world_item() {
    // we-world request pass 4: SceneItem::from_item(&Item, holder)
    use we_contracts::items::{Item, ItemAt};
    use we_contracts::keys::{ItemId, SpecKey};
    use we_contracts::scales::{ItemSize, ItemState, PersonSlot, PlaceSlot};
    let holder = pid(1);
    let sword = Item {
        id: ItemId(7),
        kind: ItemKind::Weapon,
        mass_kg: 1.5,
        size: ItemSize::Small,
        owner: None,
        at: ItemAt::Person {
            slot: PersonSlot::Hand,
            holder,
        },
        state: ItemState::Wet,
        spec: SpecKey::new("sword").unwrap(),
        text: None,
        lang: None,
        buoyancy_n: None,
        clo: None,
        soak: Some(0.3),
        grips: 2,
        hidden: false,
        burnt_s: 0.0,
        lit_since: None,
    };
    let x = crate::scene::SceneItem::from_item(&sword, None, start());
    assert_eq!(
        (x.id, x.spec.as_str(), x.kind, x.mass_kg),
        (ItemId(7), "sword", ItemKind::Weapon, 1.5)
    );
    assert_eq!(
        (x.holder, x.slot, x.state, x.grips, x.worn),
        (
            Some(holder),
            Some(PersonSlot::Hand),
            ItemState::Wet,
            2,
            false
        )
    );
    assert_eq!(x.weapon.as_ref().map(|w| w.as_str()), Some("sword"));
    assert!(x.wet);
    assert!(x.water_share().is_some_and(|w| (w - 0.2).abs() < 1e-12));
    // an explicit holder wins; a worn cloak is worn
    let cloak = Item {
        id: ItemId(8),
        kind: ItemKind::Clothing,
        at: ItemAt::Person {
            slot: PersonSlot::Worn,
            holder,
        },
        state: ItemState::Whole,
        spec: SpecKey::new("cloak").unwrap(),
        soak: None,
        grips: 0,
        ..sword.clone()
    };
    let y = crate::scene::SceneItem::from_item(&cloak, Some(pid(2)), start());
    assert_eq!(
        (y.holder, y.worn, y.weapon.is_none(), y.water_share()),
        (Some(pid(2)), true, true, Some(0.0))
    );
    // a torch on the floor lies at its position and burns as a torch
    let pos = we_core::geo::Xy::new(2.0, 3.0);
    let torch = Item {
        id: ItemId(9),
        kind: ItemKind::Tool,
        at: ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: we_core::id::PlaceId(1),
            pos: Some(pos),
        },
        state: ItemState::Whole,
        spec: SpecKey::new("torch").unwrap(),
        soak: None,
        grips: 1,
        ..sword
    };
    let z = crate::scene::SceneItem::from_item(&torch, None, start());
    assert_eq!(
        (z.holder, z.slot, z.at, z.torch),
        (None, None, Some(pos), true)
    );
    assert_eq!(
        (z.burn_min, z.length_m, z.burnt_s),
        (Some(45.0), Some(0.6), 0.0),
        "its light is that of the one table"
    );
}

#[test]
fn a_scene_actor_is_built_from_a_world_person() {
    // we-world request 4: population::actor_of(st, or, pid, pos, first)
    use crate::population::ActorError;
    let or = we_sim::WorldOracles::bare();
    let (mut st, _data) = world_with(vec![]);
    let who = st
        .add_person(&or, we_sim::PersonInit::new("actor.of", site()))
        .unwrap()
        .0;
    {
        let p = st.people.get_mut(who).unwrap();
        p.econ.income = we_core::units::Money(4_200);
        let b = p.body.as_mut().expect("a body");
        b.blood.lost_l = 0.4;
        b.pain = 50.0;
        let mut cut = we_body::types::Wound::new(
            we_core::id::WoundId(3),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            3,
            30.0,
            b.now(),
        );
        cut.infected = true;
        cut.infected_day = Some(2);
        b.wounds.push(cut);
        b.vit.loc_cause = Some(we_body::types::LocCause::Shock);
    }
    // above the cap of the levels derived from a job (90), so it can only be the learned one
    let craft = we_core::scale::SkillId::CRAFT;
    st.people
        .get_mut(who)
        .unwrap()
        .mind
        .learned
        .insert(craft, 97);
    let pos = we_core::geo::Xy::new(4.0, 5.0);
    let (a, gap) = crate::population::actor_of(&st, &or, who, pos, st.now).expect("a known person");
    assert_eq!(gap, None);
    let p = st.people.get(who).unwrap();
    let b = p.body.as_ref().unwrap();
    assert_eq!(
        (a.id, a.pos),
        (we_core::id::ActorId::Person(who), Some(pos))
    );
    assert!((a.sheet.height_m - b.profile.cm / 100.0).abs() < 1e-12);
    assert!((a.sheet.mass_kg - b.profile.kg).abs() < 1e-12);
    assert_eq!(
        (a.sheet.sex, a.posture, a.alive),
        (b.profile.sex, b.posture, b.vit.alive)
    );
    assert_eq!((a.sheet.blood_lost_l, a.pain), (0.4, 0.5));
    assert!(a.needs.is_some());
    assert!(a.world_body, "the world body owns his breath in water");
    assert_eq!(a.job, p.core.occupation);
    assert_eq!(a.langs.len(), p.langs.len());
    // The speeds need the ground, the light and the posture of the scene: unknown until the host reads
    // them there, and never the constants of the bare actor.
    let sheet = crate::scene::SceneActor::person(a.id, pos);
    assert!(sheet.walk_ms.is_some() && sheet.run_ms.is_some() && sheet.swim_ms.is_some());
    assert_eq!((a.walk_ms, a.run_ms, a.swim_ms), (None, None, None));
    // a wounded and unconscious person does not enter the scene as a healthy one
    assert!(a.unconscious);
    assert_eq!(
        a.sheet.wounds,
        b.wounds
            .iter()
            .map(we_contracts::body::Wound::from)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        a.sheet
            .wounds
            .iter()
            .map(|w| (w.id, w.part, w.severity, w.bleed_ml_min, w.infected))
            .collect::<Vec<_>>(),
        [(
            we_core::id::WoundId(3),
            Some(we_core::scale::BodyPart::LeftLeg),
            3,
            30.0,
            true
        )]
    );
    // the mind's whole skill sheet, the learned level over the derived one
    let years = p.econ.job.as_ref().and_then(|j| j.years);
    let levels = we_mind::mind::skills::skill_sheet(
        st.seed,
        who,
        p.core.occupation.as_deref(),
        years,
        &p.mind.learned,
    )
    .unwrap();
    assert_eq!(
        a.sheet.skills,
        levels
            .pairs()
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>()
    );
    assert_eq!(a.sheet.skills[&craft], 97);
    let nobody = we_core::id::PersonId(u64::MAX);
    assert_eq!(
        crate::population::actor_of(&st, &or, nobody, pos, st.now).err(),
        Some(ActorError::Unknown(nobody))
    );
    // The standing: the monthly income, and the rank in the squad (1 = Ten, 2 = Hundred).
    assert_eq!((a.income, a.rank), (Some(4_200.0), 0));
    use we_sim::polity::{Rank, SquadMembership};
    for (rank, post, power) in [
        (Rank::Private, 0, 0.0),
        (Rank::Sergeant, 1, 1.0),
        (Rank::Captain, 2, 2.0),
    ] {
        st.people.get_mut(who).unwrap().ext.squad = Some(SquadMembership {
            unit: "u.alpha".into(),
            rank,
            leader: who,
            enemy: we_core::id::PolityId(9),
            kit: false,
        });
        let a = crate::population::actor_of(&st, &or, who, pos, st.now)
            .unwrap()
            .0;
        assert_eq!((a.rank, a.command_power), (post, power), "{rank:?}");
    }
    // Skills that cannot be read are an error, not an actor without skills.
    let odd = we_core::scale::SkillId(u16::MAX);
    st.people.get_mut(who).unwrap().mind.learned.insert(odd, 50);
    assert_eq!(
        crate::population::actor_of(&st, &or, who, pos, st.now).err(),
        Some(ActorError::Skills(
            who,
            we_mind::MindError::UnknownSkill(odd)
        ))
    );
    st.people.get_mut(who).unwrap().body = None;
    assert_eq!(
        crate::population::actor_of(&st, &or, who, pos, st.now).err(),
        Some(ActorError::NoBody(who))
    );
}

#[test]
fn a_host_set_site_without_settlement_figures_is_a_gap() {
    let (mut st, mut data) = world_with(vec![quake()]);
    let mut s = scene("no_settle");
    s.site = Some(site());
    add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(s.hazards.settle.is_some());
    s.hazards.settle = None;
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(s.diag.iter().any(|d| d.code == "hazards.no_settle"));
    // no settlement disc and no day length are invented: announced, nobody harmed, the ledger is back
    assert!(evs
        .iter()
        .any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })));
    assert!(s.hazards.ledger.is_some() && s.hazards.applied.is_empty());
}

#[test]
fn a_host_set_site_without_a_building_skips_harm_with_a_gap() {
    // spec-body-env:SPEC5-05: no stand-in building class; the event is announced, nobody is harmed
    // and the ledger goes back to the scene.
    let ev = event(
        "tsunami.d0.0",
        600,
        30,
        HazardKind::Tsunami {
            wave_m: 12.0,
            death: 1.0,
        },
    );
    let (mut st, mut data) = world_with(vec![ev]);
    let mut s = scene("tsunami_no_building");
    s.site = Some(site());
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    assert!(
        s.hazards.building.is_some(),
        "scene start copies the building with the site"
    );
    s.hazards.building = None;
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(
        evs.iter()
            .any(|e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "tsunami")),
        "still announced"
    );
    assert!(evs
        .iter()
        .all(|e| !matches!(e.kind, SceneEventKind::Death { .. })));
    assert!(s.actors[&a].alive);
    assert!(s.diag.iter().any(|d| d.code == "hazards.no_building"));
    let ledger = s.hazards.ledger.as_ref().expect("the ledger is put back");
    assert!(ledger.events.iter().any(|e| e.id == "tsunami.d0.0"));
    // the skipped harm is not recorded as applied: the daily step still owes it
    assert!(!ledger.applied.contains_key("tsunami.d0.0") && s.hazards.applied.is_empty());
}

#[test]
fn thunder_alone_reports_the_missing_scene_facts() {
    // thunder starts no public event, but its lightning harm needs the same facts: a missing one is
    // a gap, not a silent skip or default.
    let (mut st, mut data) = world_with(vec![event(
        "thunder.d0.all",
        600,
        60,
        HazardKind::Thunder {
            hours: 1,
            ng: 0.054,
        },
    )]);
    let mut s = scene("thunder_no_facts");
    s.site = Some(site());
    add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    s.hazards.settle = None;
    s.hazards.building = None;
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    assert!(
        evs.iter()
            .all(|e| !matches!(e.kind, SceneEventKind::Hazard { .. })),
        "thunder is not announced"
    );
    for code in ["hazards.no_settle", "hazards.no_building"] {
        assert!(s.has_gap(code), "{code}");
    }
}

#[test]
fn the_same_storm_harms_by_the_building_class_of_the_scene() {
    // spec-body-env:SPEC5-05: a 70 m/s gust is above the timber wall median (132 mph = 59 m/s,
    // collapse share about 0.99) and below the concrete one (200 mph = 89 m/s, about 0.01). The
    // dice are keyed by event, place and person, so only the class differs between the two runs.
    use we_contracts::effect::Effect;
    use we_hazards::local::BuildingClass;
    use we_hazards::physics::volcano::RoofClass;
    let outcomes = |building: (BuildingClass, RoofClass)| -> Vec<String> {
        (0..32u32)
            .map(|k| {
                let ev = event(
                    &format!("storm.d0.{k}"),
                    600,
                    60,
                    HazardKind::Storm {
                        gust_ms: 70.0,
                        level: 4,
                        trees: 0.0,
                        cover: 0.0,
                    },
                );
                let (mut st, mut data) = world_with(vec![ev]);
                let mut s = room(&format!("storm_class_{k}"));
                s.site = Some(site());
                let a = add(&mut s, 1, 3.0, 3.0);
                let reg = begin(&mut s, &mut st, &mut data);
                s.hazards.building = Some(building);
                let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
                let dead = evs
                    .iter()
                    .any(|e| matches!(e.kind, SceneEventKind::Death { .. }) && e.actor == Some(a));
                let wounds = s
                    .effects
                    .iter()
                    .filter_map(|e| {
                        if let Effect::Wound { who, wound } = e {
                            (*who == a).then(|| wound.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                outcome(dead, wounds)
            })
            .collect()
    };
    let unharmed = outcome(false, vec![]);
    let timber = outcomes((BuildingClass::Timber, RoofClass::Timber));
    let concrete = outcomes((BuildingClass::Concrete, RoofClass::RcOld));
    let hurt = |v: &[String]| v.iter().filter(|o| **o != unharmed).count();
    assert!(
        hurt(&timber) > hurt(&concrete),
        "timber {timber:?}, concrete {concrete:?}"
    );
    // what brings concrete down brings timber down too, with the same harm
    for (t, c) in timber.iter().zip(&concrete) {
        assert!(*c == unharmed || c == t, "concrete {c}, timber {t}");
    }
}

/// Review fix (spec-body-env:SPEC5-02): a ledger row whose fire ended earlier the same day (the
/// daily step drops it only at the end of the day) is not a burning place for the hazard.at port,
/// the world fire query or the fire layer of the started scene; a fire still burning is.
#[test]
fn a_fire_that_is_out_is_not_burning_on_the_same_day() {
    let run = |mut s: Scene, until: i64| {
        let (mut st, mut data) = world_with(vec![]);
        s.site = Some(site());
        add(&mut s, 1, 5.0, 5.0);
        let row = we_hazards::local::BurningPlace {
            fuel: we_hazards::physics::sky::Fuel::Timber,
            area_m2: None,
            moisture_pct: 10.0,
            day: 0,
            until,
        };
        st.sites
            .get_mut(site())
            .unwrap()
            .hazards
            .burning
            .insert(s.place, row);
        let reg = begin(&mut s, &mut st, &mut data);
        let w0 = hazards::window(&s).0;
        assert_eq!(w0, 600);
        let port = reg
            .call_port(&mut s, pid(1), PortId::HazardAt, &PortCall::default())
            .data["burning"];
        // what hazard_fires lit: burning cells outdoors, the burning room indoors (a hearth or a
        // lamp of the place is a source, not a cell, so it does not count)
        let cells = s
            .fire
            .fires
            .values()
            .any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)));
        let room = s.fire.room.as_ref().is_some_and(|r| r.any_burning());
        let w = LinkWorld::new(&mut st, &mut data);
        (
            port,
            hazards::place_fires(&w, site(), w0).contains_key(&s.place),
            cells,
            room,
        )
    };
    assert_eq!(
        run(scene("burnt_out"), 500),
        (0.0, false, false, false),
        "burnt out at 08:20, the scene opens at 10:00"
    );
    assert_eq!(
        run(scene("burnt_out"), 700),
        (1.0, true, true, false),
        "still burning at 10:00"
    );
    assert_eq!(
        run(room("burnt_out_room"), 500),
        (0.0, false, false, false),
        "the room burnt out at 08:20"
    );
    assert_eq!(
        run(room("burnt_out_room"), 700),
        (1.0, true, false, true),
        "the room still burns at 10:00"
    );
}

/// A scene that goes on over midnight hears of every event once and loses no minute of the ledger, on a day
/// that is no whole number of minutes; the thunder of the hour under way at midnight is heard in it.
#[test]
fn a_scene_over_midnight_loses_no_ledger_minute() {
    use we_core::time::{Epoch, Instant, Span};
    use we_hazards::local::{DayHours, HazardHour, MonthClimate};
    let open = |key: &str, minute: i64, events: Vec<HazardEvent>| {
        let (mut st, mut data) = world();
        st.epoch = Epoch::new(Instant::at_minute(0));
        st.now = Instant::at_minute(minute);
        let day = we_sim::time::SiteDay {
            len: Span::ms(85_364_280),
            shift_deg: 0.0,
        };
        let mut ss = SiteState::on_day(site(), 45.0, 0.0, st.now, day);
        ss.hazards.events = events;
        ss.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
        st.sites.insert(site(), ss);
        let mut s = scene(key);
        (s.start, s.minute) = (st.now, minute);
        s.site = Some(site());
        add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut data);
        s
    };
    // day 3 ends at world minute 5690.952: its last nominal minute, 5691, is passed over
    let late = HazardEvent {
        day: 3,
        minute: 1422,
        ..event("quake.d3.0", 5691, 1, quake().data)
    };
    let mut s = open("midnight", 5690, vec![late]);
    let reg = crate::registry::standard();
    let (mut told, mut windows) = (0, vec![]);
    for _ in 0..20 {
        windows.push(hazards::window(&s));
        let ev = reg.resolve(&mut s, &Moves::new()).unwrap();
        told += ev
            .iter()
            .filter(|e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "quake"))
            .count();
        s.advance_clock();
    }
    windows.dedup();
    assert_eq!(
        windows,
        vec![(5690, 5692), (5692, 5693)],
        "the windows meet"
    );
    assert_eq!(told, 1);
    assert_eq!(s.hazards.applied["quake.d3.0"].len(), 1);
    // day 1 begins at 1422.738; its first own hour starts at world minute 1440
    let storm = HazardKind::Thunder { hours: 2, ng: 1.0 };
    let mut s = open("eve", 1423, vec![event("thunder.d0.0", 1360, 100, storm)]);
    let hour = |thunder: bool| HazardHour {
        thunder,
        ..Default::default()
    };
    s.hazards.weather = Some(hazards::SceneWeather {
        day: 1,
        eve: Some(hour(true)),
        hours: DayHours {
            first_min: 18,
            rows: vec![hour(false); 23],
        },
        month: MonthClimate::default(),
    });
    let mut thunder = |minute: i64| {
        s.minute = minute;
        let mut p = Percepts::new();
        hazards::signs(&s, &mut p);
        what(&p, pid(1), "hazard_thunder")
    };
    assert!(thunder(1425), "the hour that was under way at midnight");
    assert!(!thunder(1441));
}

// ---------------------------------------------------------------- what is remembered of a scene

/// The last record of 'who' under this key.
fn known(
    st: &WorldState,
    who: we_core::id::ActorId,
    key: &str,
) -> Option<we_perception::knowledge::ledger::Record> {
    let m = st.knowledge.memory(who)?;
    m.records
        .iter()
        .find(|(k, _)| k.as_str() == key)
        .and_then(|(_, r)| r.last().cloned())
}

fn slug(a: we_core::id::ActorId) -> String {
    we_perception::knowledge::refs::PersonRef::actor(a).slug()
}

fn fact(
    st: &mut WorldState,
    who: we_core::id::ActorId,
    key: &str,
    value: we_perception::knowledge::value::Value,
) {
    use we_perception::knowledge::Learn;
    st.knowledge
        .learn(
            who,
            Learn::new(
                we_contracts::keys::FactId::new(key).unwrap(),
                value,
                start(),
            )
            .with_conf(0.9)
            .with_imp(0.9),
        )
        .unwrap();
}

/// Facts are kept under the name of the one who told them: two homes told by two people stay two.
#[test]
fn two_tellers_leave_two_facts() {
    use we_perception::knowledge::value::Value;
    let (a, b, c) = (pid(1), pid(2), pid(3));
    let told = |key: &str| {
        let (mut st, mut data) = world();
        let mut s = scene(key);
        s.config.rumor.distort = 0.0;
        for (n, x) in [(1, 5.0), (2, 6.0), (3, 7.0)] {
            add(&mut s, n, x, 5.0);
        }
        for t in [a, c] {
            s.actors.get_mut(&t).unwrap().ties.insert(b, (100, 100));
            s.actors.get_mut(&b).unwrap().ties.insert(t, (100, 100));
        }
        fact(&mut st, a, "home.city", Value::text("Arden"));
        fact(&mut st, c, "home.city", Value::text("Corin"));
        let reg = begin(&mut s, &mut st, &mut data);
        crate::knowledge::note_telling(&mut s, a, b);
        crate::knowledge::note_telling(&mut s, c, b);
        reg.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut data), None)
            .unwrap();
        (s.knowledge.passed.len() == 2).then_some(st)
    };
    let st = (0..200)
        .find_map(|k| told(&format!("two_tellers_{k}")))
        .expect("some scene passes both");
    for (who, town) in [(a, "Arden"), (c, "Corin")] {
        let r = known(&st, b, &format!("about.{}.home.city", slug(who))).expect("told");
        assert_eq!(r.value, Value::text(town));
    }
    let m = st.knowledge.memory(b).unwrap();
    assert!(m.records.keys().all(|k| !k.as_str().contains("someone")));
}

/// Who leaves a scene early takes what he was told with him, by the trust he has and at his own minute.
#[test]
fn who_leaves_early_keeps_his_trust_and_his_minute() {
    use we_perception::knowledge::value::Value;
    let (a, b) = (pid(1), pid(2));
    let gone = |key: &str, friends: bool| {
        let (mut st, mut data) = world();
        let mut s = scene(key);
        s.config.rumor.distort = 0.0;
        add(&mut s, 1, 5.0, 5.0);
        add(&mut s, 2, 6.0, 5.0);
        if friends {
            s.actors.get_mut(&a).unwrap().ties.insert(b, (100, 100));
            s.actors.get_mut(&b).unwrap().ties.insert(a, (100, 100));
        }
        for i in 0..6 {
            fact(&mut st, a, &format!("town.fact{i}"), Value::Int(i));
        }
        let reg = begin(&mut s, &mut st, &mut data);
        crate::knowledge::note_telling(&mut s, a, b);
        let mut w = LinkWorld::new(&mut st, &mut data);
        let at = s.start + we_core::time::Span::seconds(60);
        s.seconds = 60.0;
        crate::knowledge::leave(&mut s, &mut w, b, at).unwrap();
        s.actors.remove(&b);
        s.seconds = 600.0;
        reg.scene_end(&mut s, &mut w, None).unwrap();
        assert!(s.knowledge.telling.is_empty());
        (!s.knowledge.passed.is_empty()).then_some((s, st, at))
    };
    for (friends, want) in [(true, 0.63), (false, 0.315)] {
        let (s, st, at) = (0..200)
            .find_map(|k| gone(&format!("leaves_early_{k}"), friends))
            .expect("some meeting passes something");
        assert_eq!(s.knowledge.passed.len(), 1, "no second meeting at the end");
        assert_eq!((s.knowledge.passed[0].0, s.knowledge.passed[0].1), (a, b));
        let from = format!("about.{}.town.", slug(a));
        let rows: Vec<_> = st
            .knowledge
            .memory(b)
            .unwrap()
            .records
            .iter()
            .filter(|(k, _)| k.as_str().starts_with(&from))
            .flat_map(|(_, r)| r)
            .collect();
        assert_eq!(rows.len(), s.knowledge.passed[0].2);
        for r in rows {
            assert_eq!(r.t, at);
            assert!(
                (r.conf - want).abs() < 1e-4,
                "friends {friends}: {}",
                r.conf
            );
        }
    }
}

/// What somebody noticed of another in a scene, here from one metre away, he remembers after it; the dead and the beasts keep nothing. A
/// save in the middle changes nothing.
#[test]
fn what_was_noticed_is_remembered() {
    use we_perception::knowledge::value::Value;
    let (a, b, dead) = (pid(1), pid(2), pid(3));
    let beast = we_core::id::ActorId::Creature(we_core::id::CreatureId(4));
    let look = |save: bool| {
        let (mut st, mut data) = world();
        let mut s = scene("noticed");
        add(&mut s, 1, 5.0, 5.0);
        add(&mut s, 2, 6.0, 5.0);
        add(&mut s, 3, 6.0, 6.0);
        s.actors.get_mut(&a).unwrap().facing = we_core::units::Compass::new(90.0);
        s.actors.get_mut(&b).unwrap().facing = we_core::units::Compass::new(270.0);
        let mut x = crate::scene::SceneActor::person(beast, we_core::geo::Xy::new(5.0, 6.0));
        x.beast = Some(crate::scene::BeastInfo {
            tame: true,
            ..Default::default()
        });
        (x.hands, x.lost_hands) = (vec![], vec![]);
        s.actors.insert(beast, x);
        let reg = begin(&mut s, &mut st, &mut data);
        for _ in 0..2 {
            reg.before_inputs(&mut s).unwrap();
            let mut p = Percepts::new();
            reg.perceive(&mut s, &mut p).unwrap();
            reg.resolve(&mut s, &Moves::new()).unwrap();
            s.advance_clock();
        }
        s.actors.get_mut(&dead).unwrap().alive = false;
        if save {
            s = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        }
        reg.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut data), None)
            .unwrap();
        st
    };
    let st = look(false);
    let r = known(&st, b, &format!("about.{}.seen", slug(a))).expect("he saw him");
    assert_eq!(r.value, Value::text("detail"));
    assert!(
        (r.conf - 0.9).abs() < 1e-9 && (r.imp - 0.1).abs() < 1e-9,
        "{r:?}"
    );
    assert!(st.knowledge.memory(dead).is_none() && st.knowledge.memory(beast).is_none());
    let json = |st: &WorldState| serde_json::to_string(&st.knowledge).unwrap();
    assert_eq!(json(&look(true)), json(&st));
}

/// Who saw a killing knows of it, also when he left before the end; who came later and the dead do not.
#[test]
fn a_witness_of_a_killing_knows_of_it() {
    use we_perception::knowledge::value::Value;
    let (mut st, mut data) = world();
    let mut s = scene("killing");
    let k = add(&mut s, 1, 5.0, 5.0);
    let v = add(&mut s, 2, 6.0, 5.0);
    let w = add(&mut s, 3, 9.0, 5.0);
    let early = add(&mut s, 4, 9.0, 6.0);
    let reg = begin(&mut s, &mut st, &mut data);
    for o in [v, w, early] {
        s.society.seen.entry(o).or_default().insert(k);
    }
    let row =
        |code: &str, actor, target: Option<we_core::id::ActorId>| we_contracts::fight::FightEvent {
            code: we_contracts::actions::CodeKey::new(code).unwrap(),
            actor: Some(actor),
            target: target.map(we_contracts::actions::TargetRef::Actor),
            forced: false,
            part: None,
            sound: None,
            moment: 0,
            data: we_contracts::simple::SimpleValue::new(serde_json::json!({})).unwrap(),
        };
    s.minute += 2;
    let minute = s.minute;
    crate::society::note_fight_deeds(&mut s, &[row("hit", k, Some(v)), row("died", v, None)]);
    s.actors.get_mut(&v).unwrap().alive = false;
    let key = format!("about.{}.killed.{}", slug(k), slug(v));
    let at = s.start + we_core::time::Span::minutes(3);
    crate::knowledge::leave(&mut s, &mut LinkWorld::new(&mut st, &mut data), early, at).unwrap();
    s.actors.remove(&early);
    assert!(known(&st, early, &key).is_some(), "he took it with him");
    // one who came after the deed sees the killer too
    let late = add(&mut s, 5, 9.0, 7.0);
    s.society.seen.entry(late).or_default().insert(k);
    reg.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut data), None)
        .unwrap();
    let r = known(&st, w, &key).expect("the witness");
    assert_eq!(
        (r.value, r.t),
        (Value::Bool(true), we_core::time::Instant::at_minute(minute))
    );
    assert!(
        (r.conf - 0.9).abs() < 1e-9 && (r.imp - 0.64).abs() < 1e-9,
        "conf {} imp {}",
        r.conf,
        r.imp
    );
    for o in [v, late] {
        assert!(known(&st, o, &key).is_none(), "{o:?}");
    }
}

// ---------------------------------------------------------------- eyes, hands and loads

/// The eyes of the body are the eyes of the scene: a man who sees badly makes out less of the same figure,
/// and somebody hidden from him is not seen at all.
#[test]
fn a_scene_is_seen_with_the_eyes_of_the_body() {
    use we_contracts::perception::PerceptSource;
    use we_contracts::scales::{PerceptLevel, SightLevel};
    let seen = |x: f64, sight: f64, hidden: bool| {
        let mut s = scene("eyes");
        let a = add(&mut s, 1, 1.0, 10.0);
        let b = add(&mut s, 2, 1.0 + x, 10.0);
        s.actors.get_mut(&a).unwrap().sight = sight;
        s.actors.get_mut(&a).unwrap().facing = we_core::units::Compass::new(90.0);
        if hidden {
            s.perception.hidden.insert((b, a));
        }
        let p = crate::perception::pass(&mut s);
        p[&a].iter().find_map(|q| match q.level {
            PerceptLevel::Sight(l) if q.src == PerceptSource::Actor(b) => Some(l),
            _ => None,
        })
    };
    let steps: Vec<_> = (2..=18)
        .map(|x| {
            (
                seen(f64::from(x), 1.0, false),
                seen(f64::from(x), 0.3, false),
            )
        })
        .collect();
    let rank = |l: Option<SightLevel>| l.unwrap_or(SightLevel::None);
    assert!(
        steps.iter().all(|(sharp, dim)| rank(*dim) <= rank(*sharp)),
        "{steps:?}"
    );
    assert!(
        steps.iter().any(|(sharp, dim)| rank(*dim) < rank(*sharp)),
        "{steps:?}"
    );
    assert_eq!(seen(5.0, 0.0, false), None, "the blind see nobody");
    assert!(seen(2.0, 1.0, false).is_some());
    assert_eq!(seen(2.0, 1.0, true), None);
}

/// A lost arm drops what it held, and what needs two hands; the other hand keeps its thing.
#[test]
fn a_lost_hand_drops_what_it_held() {
    let mut s = scene("lost-hand");
    let a = add(&mut s, 1, 5.0, 5.0);
    let knife = give(&mut s, 1, "knife", ItemKind::Weapon, 0.2, a);
    let cup = give(&mut s, 2, "cup", ItemKind::Misc, 0.3, a);
    assert!(s.lose_hands(a, &[false, false]).is_empty());
    assert_eq!(
        s.lose_hands(a, &[true, false]),
        vec![knife],
        "the right hand held the knife"
    );
    assert_eq!(s.actors[&a].hands, vec![Some(cup)]);
    assert_eq!(
        (s.items[&knife].holder, s.items[&knife].at),
        (None, s.pos(a))
    );
    // with one hand he takes no thing for two, and nothing changes
    assert!(s.lose_hands(a, &[true, true]) == vec![cup] && s.actors[&a].hands.is_empty());
    let mut s = scene("two-grips");
    let a = add(&mut s, 1, 5.0, 5.0);
    let mut bow =
        crate::scene::SceneItem::new(we_contracts::keys::ItemId(3), "bow", ItemKind::Weapon, 0.9);
    bow.grips = 2;
    bow.holder = Some(a);
    let bow_id = bow.id;
    s.items.insert(bow_id, bow);
    assert!(s.take_in_hands(a, bow_id));
    assert_eq!(s.actors[&a].hands, vec![Some(bow_id); 2]);
    assert_eq!(s.lose_hands(a, &[false, true]), vec![bow_id]);
    assert!(!s.take_in_hands(a, bow_id));
    assert_eq!(s.actors[&a].hands, vec![None]);
}

/// The load is all he has on him in the scene, with the water in it.
#[test]
fn the_load_counts_everything_on_him() {
    let (st, _) = world();
    let mut s = scene("load");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert_eq!(s.load_kg(&st, a), 0.0);
    give(&mut s, 1, "sword", ItemKind::Weapon, 1.5, a);
    let coat = give(&mut s, 2, "coat", ItemKind::Clothing, 2.0, a);
    assert!((s.load_kg(&st, a) - 3.5).abs() < 1e-12);
    let it = s.items.get_mut(&coat).unwrap();
    (it.wet, it.soak_kg) = (true, Some(0.7));
    assert!((s.load_kg(&st, a) - 4.2).abs() < 1e-12);
    s.items.get_mut(&coat).unwrap().holder = None;
    assert!(
        (s.load_kg(&st, a) - 1.5).abs() < 1e-12,
        "what he put down he carries no more"
    );
}
