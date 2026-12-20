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
    SiteId { cell: CellId(0), nth: 0 }
}

fn world_with(events: Vec<HazardEvent>) -> (WorldState, LinkWorldData) {
    let (mut st, data) = world();
    let mut ss = SiteState::new(site(), 45.0, 10.0, start());
    ss.hazards.events = events;
    st.sites.insert(site(), ss);
    (st, data)
}

fn event(id: &str, start_min: i64, dur: i64, data: HazardKind) -> HazardEvent {
    HazardEvent { id: id.to_string(), day: 0, minute: start_min, dur_min: dur, near: true, start: start_min, data }
}

fn quake() -> HazardEvent {
    event("quake.d0.0", 600, 1, HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi: 8.0, collapse: 0.0, main: true, level: 2 })
}

fn what(p: &Percepts, a: we_core::id::ActorId, code: &str) -> bool {
    p.get(&a).is_some_and(|l| l.iter().any(|x| x.what.iter().any(|w| w.as_str() == code)))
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
    let n = |ev: &[crate::scene::SceneEvent]| ev.iter().filter(|e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "quake")).count();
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
    let ev = event("tsunami.d0.0", 600, 30, HazardKind::Tsunami { wave_m: 12.0, death: 1.0, mw: 9.0 });
    let (mut st, mut data) = world_with(vec![ev]);
    let mut s = scene("tsunami");
    s.site = Some(site());
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    let evs = reg.resolve(&mut s, &Moves::new()).unwrap();
    let dead: Vec<_> = evs.iter().filter(|e| matches!(e.kind, SceneEventKind::Death { cause: DeathCause::CarriedAway })).filter_map(|e| e.actor).collect();
    assert_eq!(dead, vec![a, b]);
    assert!(!s.actors[&a].alive && !s.actors[&b].alive);
    // nobody is harmed twice, in the scene or by the day
    assert!(reg.resolve(&mut s, &Moves::new()).unwrap().iter().all(|e| !matches!(e.kind, SceneEventKind::Death { .. })));
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let applied = &w.state.sites.get(site()).unwrap().hazards.applied["tsunami.d0.0"];
    assert_eq!(applied.len(), 2);
    assert_eq!(w.data.hazards_applied["tsunami.d0.0"].len(), 2);
    // the daily trim keeps records of events the ledger still holds, and drops the rest
    w.data.hazards_applied.insert("gone.d0.0".into(), vec![a]);
    reg.daily(&mut w, 1).unwrap();
    assert!(w.data.hazards_applied.contains_key("tsunami.d0.0"));
    assert!(!w.data.hazards_applied.contains_key("gone.d0.0"));
}

#[test]
fn storm_precursor_before_onset_and_no_harm_indoors() {
    let ev = event("storm.d0.0", 630, 120, HazardKind::Storm { gust_ms: 35.0, level: 2, trees: 1.0, cover: 1.0 });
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
    assert!(evs.iter().any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })));
    assert!(s.actors[&a].alive);
    assert!(s.effects.iter().all(|e| !matches!(e, we_contracts::effect::Effect::Wound { .. })));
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
    assert_eq!(reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default()).reason, Some(PortFail::NoContainer));
    let p = pot(&mut s, a);
    assert_eq!(reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default()).reason, Some(PortFail::NoWater));
    assert!(!reg.call_port(&mut s, a, PortId::WaterCarry, &PortCall::default()).ok);
    // rain: 1 mm on 1 m2 is 1 kg; no rain, no water
    let rain = PortCall { method: Some("rain".into()), ..Default::default() };
    assert_eq!(reg.call_port(&mut s, a, PortId::WaterDraw, &rain).reason, Some(PortFail::NoRain));
    assert!((crate::water::rain_kg(10.0, 1.0, 3600.0) - 10.0).abs() < 1e-9);
    // open water fills the pot at once: round(cap) units of 1 kg
    s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt { depth_m: 0.5, flow_ms: 0.2, flow_to: we_core::units::Compass::new(90.0), temp_c: Some(8.0), temp_gap: None, temp_hours_needed: None, bottom: we_contracts::keys::PropKey::new("gravel").unwrap(), kind: we_contracts::keys::PropKey::new("river").unwrap(), wade: we_contracts::scales::WadeLevel::Knee, lake_depth_m: None, temp_window_full: true });
    let r = reg.call_port(&mut s, a, PortId::WaterDraw, &PortCall::default());
    assert!(r.ok && r.finished);
    assert_eq!(s.items[&p].water_units, 3);
    assert_eq!(s.items[&p].temp_c, Some(8.0));
    assert!(reg.call_port(&mut s, a, PortId::WaterCarry, &PortCall::default()).ok);
}

#[test]
fn earthworks_take_their_time_and_partial_work_persists() {
    let (mut st, mut data) = world();
    let mut s = scene("dig");
    let a = add(&mut s, 1, 5.0, 5.0);
    let reg = begin(&mut s, &mut st, &mut data);
    let plan = PortCall { class: Some("el.dig_ditch".into()), seconds: Some(18.0), ..Default::default() };
    let keep = PortCall { primitive: Primitive::KeepDoing, ..plan.clone() };
    let r1 = reg.call_port(&mut s, a, PortId::WaterDig, &plan);
    assert!(r1.ok && !r1.finished);
    assert!((r1.data["frac"] - 6.0 / 18.0).abs() < 1e-9);
    let r2 = reg.call_port(&mut s, a, PortId::WaterDig, &keep);
    assert!(!r2.finished);
    let r3 = reg.call_port(&mut s, a, PortId::WaterDig, &keep);
    assert!(r3.finished && r3.ok);
    // a second job stopped half way leaves a partial feature
    reg.call_port(&mut s, a, PortId::WaterDam, &PortCall { seconds: Some(12.0), ..Default::default() });
    let stop = reg.call_port(&mut s, a, PortId::WaterDam, &PortCall { primitive: Primitive::Stop, ..Default::default() });
    assert!(stop.finished);
    let mut w = LinkWorld::new(&mut st, &mut data);
    reg.scene_end(&mut s, &mut w, None).unwrap();
    let f = crate::water::features_at(&w, s.place);
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].frac, 1.0);
    assert!((f[1].frac - 0.5).abs() < 1e-9);
    assert_eq!(f[1].by, a);
    // a job without a duration is refused (no invented norm)
    assert_eq!(reg.call_port(&mut s, a, PortId::WaterDrain, &PortCall::default()).reason, Some(PortFail::NoVerb));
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
    let build = PortCall { method: Some("build".into()), seconds: Some(12.0), ..Default::default() };
    assert!(!reg.call_port(&mut s, a, PortId::HazardShelter, &build).finished);
    let r = reg.call_port(&mut s, a, PortId::HazardShelter, &PortCall { primitive: Primitive::KeepDoing, ..build });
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
            let foe = s.nearest_where(a, |o| o.side != s.actors[&a].side && o.alive).map(|x| x.0);
            let mut mv = MoveRec { fight: Some("strike".into()), target: foe.map_or(Target::None, Target::Actor), ..Default::default() };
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
    assert_eq!(serde_json::to_string(&s1.events).unwrap(), serde_json::to_string(&s2.events).unwrap());
    assert_eq!(s1.effects, s2.effects);
    assert_eq!(s1.diag, s2.diag);
    assert_eq!(d1, d2);
    // the pipeline did things: fight events, the quake, an engagement record
    assert!(s1.events.iter().any(|e| matches!(e.kind, SceneEventKind::Fight { .. })), "the fight produced events");
    assert!(s1.events.iter().any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })));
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
            moves.insert(a, MoveRec { speech: Some(Volume::Normal), target: Target::Actor(b), ..Default::default() });
        }
        reg.resolve(&mut s, &moves).unwrap();
        s.advance_clock();
    }
    assert!(s.perception.heard[&b].contains(&a));
    assert!(!s.perception.heard.get(&a).is_some_and(|h| h.contains(&far)), "the silent one was not heard");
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

#[test]
fn fight_ports_use_the_scene_moment_and_morale_is_keyed() {
    let (s, _, _) = scenario("ports");
    use we_contracts::fight::FightPorts;
    let ports = crate::fight::ScenePorts::of(&s);
    assert_eq!(ports.step_seconds(we_contracts::scales::SceneKind::Fight), 6.0);
    let st = s.fight.as_ref().unwrap();
    // no events for anybody: steady, no roll
    let m = ports.morale(st, pid(1), &[]);
    assert_eq!(m.value().map(|r| r.effect), Some(we_contracts::scales::FearState::Steady));
    // darkness alone is an event; the same key gives the same answer
    let mut dark = crate::fight::ScenePorts::of(&s);
    dark.lux = Some(0.0);
    let a = dark.morale(st, pid(1), &[]).value().map(|r| r.effect);
    let b = dark.morale(st, pid(1), &[]).value().map(|r| r.effect);
    assert_eq!(a, b);
    // a fear shift from an intimidation can only make it worse
    let rank = |f: Option<we_contracts::scales::FearState>| f.map_or(0, |f| f as u8);
    dark.shift.insert(pid(1), 100.0);
    let c = dark.morale(st, pid(1), &[]).value().map(|r| r.effect);
    assert!(rank(c) >= rank(a));
    // fear held in the scene is a floor
    dark.fear.insert(pid(1), we_contracts::scales::FearState::Panic);
    assert_eq!(dark.morale(st, pid(1), &[]).value().map(|r| r.effect), Some(we_contracts::scales::FearState::Panic));
}
