//! Tests of hazards, homes and fields in long skips, rebuilds and reopened saves, and of refusing a save of another format.

use super::*;
use crate::error::{LoadError, RollbackError};
use we_contracts::keys::SceneKey;
use we_contracts::scales::{CastTier, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::record::MemStore;
use we_hazards::local as hz;

/// The id of the one event of `with_hazard`.
const EVENT: &str = "only.x";

/// A bare world at a standard midnight on calm flat ground, where `data` strikes at 10:00 of the
/// home site `after` days after the next 10:00 there. Everything drawn before is forgotten: the day under way is
/// drawn anew, calm.
fn with_hazard(seed: u64, after: i64, data: hz::HazardKind) -> Engine<MemStore> {
    let mut e = bare(seed, 4);
    let into_day = e.st.now.minute().0.rem_euclid(STD_DAY_MINUTES);
    e.advance(Span::minutes(STD_DAY_MINUTES - into_day))
        .expect("advance");
    e.or.weather = Some(Arc::new(CalmDays));
    let (now, epoch) = (e.st.now, e.st.epoch);
    let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
    let local = s.clock(epoch).local(now);
    let today = local.day.0;
    let day = today + after + i64::from(local.minute >= 600);
    s.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
    s.hazards = hz::HazardLedger::new();
    s.hazards.state.day = Some(today - 1);
    s.hazards.events.push(hz::HazardEvent {
        id: EVENT.into(),
        day,
        minute: 600,
        dur_min: 60,
        near: true,
        start: day * i64::from(s.day_min()) + 600,
        data,
    });
    let open = we_sim::hazards::draw_open_days(&mut e.st, &e.or);
    e.log_sim_at(open);
    e
}

/// DECISIONS 63: the hazard day reads the place graph of the last hand-over, so the graph is part
/// of a save. Somebody who lives alone dies before a save point: the world that runs on and the one
/// that returns to the save point must flood the same places. So for the next day, when his house still
/// stands in the graph and is flooded too, and for the last day of a long skip, which starts with new
/// graphs without it.
#[test]
fn a_restored_world_meets_a_hazard_in_the_same_places() {
    same_places_after_a_rollback(1);
    same_places_after_a_rollback(EngineConfig::bare().skip_threshold_days + 1);
}

/// The flood comes on the last of `days` days after the save point.
fn same_places_after_a_rollback(days: i64) {
    let flood = hz::HazardKind::Flood {
        depth_m: 0.3,
        rise_m_h: 0.1,
        fast: false,
        onset: true,
        flow_ms: 0.0,
    };
    let mut e = with_hazard(52, days - 1, flood);
    let (home_site, head) = (e.info.home_site, e.info.head.expect("head"));
    let loner =
        e.st.people
            .iter()
            .map(|(id, _)| id)
            .find(|p| *p != head)
            .expect("somebody else");
    // Without an address he has a dwelling of his own.
    e.st.people.get_mut(loner).expect("loner").ext.address = None;
    e.refresh_places();
    let house = e.graphs[&home_site].home_of[&loner];
    assert_eq!(
        e.graphs[&home_site]
            .home_of
            .values()
            .filter(|h| **h == house)
            .count(),
        1
    );
    let now = e.st.now;
    we_sim::life::apply_deaths(&mut e.st, &e.or, &[(loner, "fall".into())], now);
    let sp = e.save_point().expect("save point");
    let graphs = e.graphs.clone();
    // The days after the save point: the damaged places and the fingerprint at their end.
    let run = |e: &mut Engine<MemStore>| {
        e.advance(Span::minutes(days * STD_DAY_MINUTES))
            .expect("advance");
        let hit: Vec<PlaceId> =
            e.st.sites
                .get(home_site)
                .expect("home site")
                .hazards
                .damage
                .keys()
                .copied()
                .collect();
        (hit, e.fingerprint().expect("fingerprint"))
    };
    let ran_on = run(&mut e);
    assert!(!ran_on.0.is_empty(), "{days} days: the flood came");
    assert_eq!(
        ran_on.0.contains(&house),
        days == 1,
        "{days} days: the empty house is flooded: {:?}",
        ran_on.0
    );
    e.rollback(sp).expect("rollback");
    assert_eq!(e.graphs, graphs, "the graphs of the save point are back");
    assert_eq!(e.or.place_graph(home_site), Some(&graphs[&home_site].graph));
    assert_eq!(run(&mut e), ran_on, "{days} days");
}

/// DECISIONS 63: nobody is stepped during a long skip, so who was on the street when it began meets
/// the hazards of its days at home: a storm that fells a tree on everybody outdoors spares him.
#[test]
fn a_storm_of_a_long_skip_spares_who_was_on_the_street_when_it_began() {
    let skip = EngineConfig::bare().skip_threshold_days + 1;
    let trees = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    let mut e = with_hazard(53, skip - 1, trees);
    let (site, who) = (e.info.home_site, e.info.head.expect("head"));
    let street = e.graphs[&site].street;
    assert!(put(&mut e.st, ActorId::Person(who), street));
    e.advance(Span::minutes(skip * STD_DAY_MINUTES))
        .expect("advance");
    let skipped = e.god().events_of::<WorldEvent>().expect("events");
    assert!(skipped
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { .. })));
    let met = &e.st.sites.get(site).expect("home site").hazards.applied;
    assert!(
        met.get(EVENT).is_some_and(|p| p.contains(&who)),
        "the storm came: {met:?}"
    );
    let p = e.st.people.get(who).expect("head");
    assert!(p.core.alive);
    assert!(
        p.body.as_ref().expect("body").wounds.is_empty(),
        "a tree fell on him"
    );
}

/// DECISIONS 63: a far skip makes the home site Statistical, and its last days are settled only when it is
/// Active again. Nobody lived them, so a storm of those days spares who was on the street when the skip
/// began, though the whereabouts registry still has him there while they are settled. At its end he stands where
/// the hour has him.
#[test]
fn a_storm_of_a_far_skip_spares_who_is_on_the_street_when_it_is_caught_up() {
    let days = EngineConfig::bare().far_threshold_years * MINUTES_PER_YEAR / STD_DAY_MINUTES + 2;
    let trees = hz::HazardKind::Storm {
        gust_ms: 20.0,
        level: 0,
        trees: 1.0,
        cover: 1.0,
    };
    let mut e = with_hazard(54, days - 3, trees);
    // The storm is inside the days that are run one by one.
    e.or.cfg.max_catchup_days = 5;
    let site = e.info.home_site;
    let street = e.graphs[&site].street;
    for pid in e.st.residents(site) {
        put(&mut e.st, ActorId::Person(pid), street);
    }
    let target =
        e.st.now
            .saturating_add(Span::minutes(days * STD_DAY_MINUTES));
    e.long_skip(target).expect("skip");
    // `events_of` reads committed rows only.
    e.commit(false, false).expect("commit");
    let skipped = e.god().events_of::<WorldEvent>().expect("events");
    assert!(skipped
        .iter()
        .any(|w| matches!(w, WorldEvent::LongSkip { far: true, .. })));
    assert_eq!(e.st.sites.get(site).expect("home site").lod, Lod::Active);
    let met =
        e.st.sites
            .get(site)
            .expect("home site")
            .hazards
            .applied
            .get(EVENT)
            .cloned()
            .unwrap_or_default();
    assert!(!met.is_empty(), "the storm came");
    let out = |who: &PersonId| e.st.whereabouts.bound_for(ActorId::Person(*who)) == Some(street);
    assert!(!met.iter().any(out), "the skip leaves nobody on the street");
    for who in met {
        let p = e.st.people.get(who).expect("met the storm");
        assert!(p.core.alive);
        assert!(
            p.body.as_ref().expect("body").wounds.is_empty(),
            "a tree fell on him"
        );
    }
}

/// The instant at which the event of `with_hazard` strikes.
fn strikes_at(e: &Engine<MemStore>) -> Instant {
    let s = e.st.sites.get(e.info.home_site).expect("home site");
    let start = s
        .hazards
        .events
        .iter()
        .find(|ev| ev.id == EVENT)
        .expect("the event")
        .start;
    s.clock(e.st.epoch).ledger_instant(start)
}

/// A flood drawn for 10:00 is in the save of 09:00: the world opened from it, and the one replayed from its log,
/// are flooded at the same minute as the world that never stopped.
#[test]
fn a_reopened_world_strikes_on_time() {
    let flood = hz::HazardKind::Flood {
        depth_m: 1.0,
        rise_m_h: 0.1,
        fast: false,
        onset: true,
        flow_ms: 0.0,
    };
    let mut e = with_hazard(52, 0, flood);
    let at = strikes_at(&e);
    e.advance(at.saturating_add(Span::minutes(-60)).since(e.st.now))
        .expect("advance");
    let hit = |e: &Engine<MemStore>| {
        let h = &e.st.sites.get(e.info.home_site).expect("home site").hazards;
        (h.done.contains(EVENT), !h.damage.is_empty())
    };
    assert_eq!(hit(&e), (false, false), "an hour before the flood");
    e.save_point().expect("save point");
    let mut again = Engine::open(e.record.store().clone(), None).expect("open");
    again.or.weather = Some(Arc::new(CalmDays));
    assert_eq!(hit(&again), (false, false), "opening strikes nothing");
    for w in [&mut e, &mut again] {
        w.advance(Span::minutes(60)).expect("advance");
        assert_eq!(hit(w), (true, true), "the flood strikes at its own minute");
        w.advance(Span::minutes(60)).expect("advance");
    }
    let world = e.fingerprint().expect("fingerprint");
    assert_eq!(again.fingerprint().expect("fingerprint"), world);
    let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
    assert_eq!(replayed.fingerprint().expect("fingerprint"), world);
}

/// DECISIONS 29: a quake that throws a controlled person into a panic stops the run at the minute of the quake,
/// though he is busy for hours more. Without it the run stops when he is free.
#[test]
fn danger_asks_a_busy_controlled_person_at_its_own_minute() {
    let run = |seed: u64, comes: bool| {
        let quake = hz::HazardKind::Quake {
            mw: 7.5,
            dist_km: 5.0,
            mmi: 10.0,
            collapse: 1.0,
            main: true,
            level: 3,
        };
        let mut e = with_hazard(seed, 0, quake);
        let at = strikes_at(&e);
        if !comes {
            e.st.sites
                .get_mut(e.info.home_site)
                .expect("home site")
                .hazards
                .events
                .clear();
        }
        let who = e.info.head.expect("head");
        e.attach(who, crate::control::ControlMode::External)
            .expect("attach");
        let free = at.saturating_add(Span::minutes(240));
        let p = e.st.people.get_mut(who).expect("head");
        let old = std::mem::replace(&mut p.plan.busy_until, free.minute().0);
        e.st.schedule_wake(who, Some(old));
        let r = e.run_until_decision(Span::std_days(2)).expect("run");
        let p = e.st.people.get(who).expect("head");
        let afraid = p.core.alive && p.mind.fear.v >= e.or.mind.morale.flee_threshold;
        (r, at, free, afraid)
    };
    let mut asked = 0;
    for seed in 60..72 {
        let (r, at, _, afraid) = run(seed, true);
        if !afraid {
            continue;
        }
        assert_eq!(
            (r.stopped, r.now),
            (StopReason::NeedDecision, at),
            "seed {seed}"
        );
        asked += 1;
    }
    assert!(
        asked > 0,
        "nobody lived and panicked, the test shows nothing"
    );
    let (r, _, free, _) = run(60, false);
    assert_eq!(
        (r.stopped, r.now),
        (StopReason::NeedDecision, free),
        "no quake"
    );
}

/// The death of a controlled person at the last minute of a step is told by that step, and only once; the world
/// opened from the save is the same.
#[test]
fn a_death_in_the_last_slice_of_a_step_is_told_by_that_step() {
    let mut e = bare(42, 4);
    let who = e.info.head.expect("head");
    let c = e
        .attach(who, crate::control::ControlMode::External)
        .expect("attach");
    let end = e.st.now.saturating_add(Span::minutes(30));
    let p = e.st.people.get_mut(who).expect("head");
    p.core.dies = end;
    // Busy past his end, so nothing asks him in the step.
    let old = std::mem::replace(&mut p.plan.busy_until, end.minute().0 + 60);
    e.st.schedule_wake(who, Some(old));
    e.save_point().expect("save point");
    let r = e.step(Span::minutes(30)).expect("step");
    assert_eq!(
        (r.stopped, r.now),
        (StopReason::ControlledPersonDied(c), end)
    );
    assert!(e.sessions[&c].died);
    let world = e.fingerprint().expect("fingerprint");
    let replayed = Engine::open(e.record.store().clone(), None).expect("replay");
    assert_eq!(replayed.fingerprint().expect("fingerprint"), world);
    let r = e.step(Span::minutes(30)).expect("step");
    assert_eq!(r.stopped, StopReason::BudgetSpent, "told already");
}

/// What one resident knows reaches another by the talks of a month, lived or skipped.
#[test]
fn the_news_of_one_resident_reaches_another_in_a_lived_and_in_a_skipped_month() {
    use we_contracts::keys::FactId;
    use we_perception::knowledge::{refs::target_key, Learn, PersonRef, Value};
    const MONTH: i64 = 30;
    for lived in [true, false] {
        let mut e = bare(42, 9);
        e.cfg.skip_threshold_days = MONTH - 1;
        let ids = e.st.residents(e.info.home_site);
        let home = |p: PersonId| e.st.people.get(p).and_then(|p| p.ext.home);
        let who = ids
            .iter()
            .copied()
            .find(|a| home(*a).is_some() && ids.iter().any(|b| b != a && home(*b) == home(*a)))
            .expect("somebody shares a home");
        let (me, fact) = (
            ActorId::Person(who),
            FactId::new("town.bridge").expect("key"),
        );
        let news = Learn::new(fact.clone(), Value::text("broken"), e.st.now)
            .with_conf(0.9)
            .with_imp(1.0);
        e.st.knowledge.learn(me, news).expect("learnt");
        let key = target_key(&fact, &PersonRef::actor(me)).expect("a key that may be told");
        for _ in 0..if lived { MONTH } else { 1 } {
            e.advance(Span::std_days(if lived { 1 } else { MONTH }))
                .expect("advance");
        }
        let skips = e.god().events_of::<WorldEvent>().expect("events");
        assert_eq!(
            skips
                .iter()
                .any(|w| matches!(w, WorldEvent::LongSkip { .. })),
            !lived
        );
        let heard = |p: &PersonId| {
            let mind = e.st.knowledge.memory(ActorId::Person(*p));
            *p != who && mind.is_some_and(|m| m.records.contains_key(&key))
        };
        assert!(
            ids.iter().any(heard),
            "lived {lived}: nobody heard of the bridge"
        );
    }
}

fn bare(seed: u64, persons: u32) -> Engine<MemStore> {
    let mut s: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
    s.persons = persons;
    Engine::genesis(WorldSeed(seed), &s, EngineConfig::bare(), MemStore::new())
        .expect("bare genesis")
}

/// A sown field after one long skip is the field after the same days in short steps, already when the
/// skip ends (in the middle of a day), and the next midnight ticks one day in both worlds.
#[test]
fn a_long_skip_ticks_the_land_store_like_the_same_days_in_steps() {
    use we_acts_material::land::{LandStore, Plot};
    use we_contracts::actions::TargetRef;
    use we_contracts::simple::SimpleValue;
    let family = we_acts::FamilyId::new(we_acts_material::common::LAND).unwrap();
    let day = |e: &Engine<MemStore>| e.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
    let land = |e: &Engine<MemStore>| -> LandStore {
        serde_json::from_value(e.st.acts.family_state[&family].get().clone()).unwrap()
    };
    // At noon the field is sown; the act that did it dated the store.
    let sown = Plot {
        tilled: 1.0,
        crop: Some("wheat".into()),
        row: we_acts_material::land::data::Crop::given("wheat"),
        sown: 1.0,
        ..Plot::default()
    };
    let world = || {
        let mut e = bare(88, 4);
        e.or.weather = Some(Arc::new(CalmDays));
        let to_noon = (STD_DAY_MINUTES / 2 - e.st.now.minute().0).rem_euclid(STD_DAY_MINUTES);
        e.advance(Span::minutes(to_noon)).unwrap();
        let field = TargetRef::Place(e.graphs[&e.info.home_site].keys["field"]);
        let mut store = LandStore {
            last_day: Some(day(&e)),
            ..LandStore::default()
        };
        store.plots.insert(field.clone(), sown.clone());
        e.st.acts
            .family_state
            .insert(family.clone(), SimpleValue::of(&store).unwrap());
        (e, field)
    };
    let ((mut skipped, field), (mut stepped, _)) = (world(), world());
    let start = day(&skipped);
    assert!((20..40).contains(&skipped.cfg.skip_threshold_days));
    skipped.advance(Span::std_days(40)).unwrap();
    for _ in 0..2 {
        stepped.advance(Span::std_days(20)).unwrap();
    }
    for days in [40, 41] {
        let (a, b) = (untrodden(land(&skipped)), untrodden(land(&stepped)));
        assert_eq!(b.last_day, Some(start + days));
        assert_ne!(b.plots[&field], sown, "the field changed over the days");
        assert_eq!(a, b, "{days} days after the sowing");
        for e in [&mut skipped, &mut stepped] {
            e.advance(Span::std_days(1)).unwrap();
        }
    }
}

/// The plots of a store that nobody carries anything to. In a skip people live by their day, in steps by their acts, and
/// what they leave on the ground they live on goes by that.
fn untrodden(mut store: we_acts_material::land::LandStore) -> we_acts_material::land::LandStore {
    use we_acts_material::land::ground::End;
    store
        .plots
        .retain(|_, p| !p.ground.book.contains_key(&End::Brought));
    store
}

/// The land store of a world.
fn land_of(e: &Engine<MemStore>) -> we_acts_material::land::LandStore {
    let id = we_acts::FamilyId::new(we_acts_material::common::LAND).expect("family");
    // An empty store is not kept.
    e.st.acts
        .family_state
        .get(&id)
        .map(|s| serde_json::from_value(s.get().clone()).expect("land store"))
        .unwrap_or_default()
}

fn set_land(e: &mut Engine<MemStore>, store: &we_acts_material::land::LandStore) {
    let id = we_acts::FamilyId::new(we_acts_material::common::LAND).expect("family");
    let state = we_contracts::simple::SimpleValue::of(store).expect("land state");
    e.st.acts.family_state.insert(id, state);
}

/// A calm world with a plot at the field and one at the market, dated today; `plot` is the plot.
fn with_plots(
    seed: u64,
    wx: Arc<dyn we_sim::oracles::WeatherOracle>,
    plot: &we_acts_material::land::Plot,
) -> (Engine<MemStore>, [we_contracts::actions::TargetRef; 2]) {
    use we_acts_material::land::LandStore;
    let mut e = bare(seed, 4);
    let into_day = e.st.now.minute().0.rem_euclid(STD_DAY_MINUTES);
    e.advance(Span::minutes(STD_DAY_MINUTES - into_day))
        .expect("advance");
    e.or.weather = Some(wx);
    let keys = &e.graphs[&e.info.home_site].keys;
    let at = ["field", "market"].map(|k| we_contracts::actions::TargetRef::Place(keys[k]));
    let today = e.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
    let mut store = LandStore {
        last_day: Some(today),
        ..LandStore::default()
    };
    for p in &at {
        store.plots.insert(p.clone(), plot.clone());
    }
    set_land(&mut e, &store);
    (e, at)
}

/// Floods on days 7 and 8 and a front of fire on day 30 leave the same plots after one long skip as after the same
/// days in short steps: both fields were under water, and the one that burns has no crop any more.
#[test]
fn struck_fields_are_the_same_in_a_skip_and_in_steps() {
    use we_acts_material::land::Plot;
    let sown = Plot {
        tilled: 1.0,
        crop: Some("wheat".into()),
        row: we_acts_material::land::data::Crop::given("wheat"),
        sown: 1.0,
        ..Plot::default()
    };
    let world = || {
        let (mut e, at) = with_plots(88, Arc::new(CalmDays), &sown);
        let (now, epoch) = (e.st.now, e.st.epoch);
        let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
        let site = hz::Site::flat(we_planet::Biome::Grassland);
        let fuel = site.fuel.expect("grass burns");
        s.hazard_site = Some(site);
        let (today, day_min) = (s.clock(epoch).local(now).day.0, i64::from(s.day_min()));
        s.hazards = hz::HazardLedger::new();
        s.hazards.state.day = Some(today - 1);
        let flood = hz::HazardKind::Flood {
            depth_m: 1.0,
            rise_m_h: 0.1,
            fast: false,
            onset: true,
            flow_ms: 0.0,
        };
        let fire = hz::HazardKind::WildfireReach {
            fire: "f".into(),
            fuel,
            moisture: 0.05,
            ros: 0.5,
            bearing: 0.0,
            bldg_p: 0.0,
        };
        for (after, data) in [(7, flood.clone()), (8, flood), (30, fire)] {
            let day = today + after;
            s.hazards.events.push(hz::HazardEvent {
                id: format!("strike.{after}"),
                day,
                minute: 600,
                dur_min: 60,
                near: true,
                start: day * day_min + 600,
                data,
            });
        }
        (e, at)
    };
    let ((mut skipped, [field, market]), (mut stepped, _)) = (world(), world());
    assert!((20..40).contains(&skipped.cfg.skip_threshold_days));
    skipped.advance(Span::std_days(40)).expect("skip");
    for _ in 0..2 {
        stepped.advance(Span::std_days(20)).expect("advance");
    }
    for days in [40, 41] {
        let (a, b) = (untrodden(land_of(&skipped)), untrodden(land_of(&stepped)));
        assert_eq!(a, b, "after {days} days");
        assert_eq!(a.plots[&field].crop, None, "{days} days: the field burnt");
        let wet = &a.plots[&market];
        assert!(
            wet.crop.is_none() || wet.loss > 0.5,
            "{days} days: two floods took half of it: {wet:?}"
        );
        for e in [&mut skipped, &mut stepped] {
            e.advance(Span::std_days(1)).expect("advance");
        }
    }
}

/// From the event to the hand: a front of fire goes over a ripe field, and who comes to reap it finds nothing.
#[test]
fn a_wildfire_leaves_nothing_to_reap() {
    use we_acts_material::land::Plot;
    use we_contracts::control::Frame;
    let ripe = Plot {
        tilled: 1.0,
        crop: Some("wheat".into()),
        row: we_acts_material::land::data::Crop::given("wheat"),
        sown: 1.0,
        density: 1.0,
        ripe: true,
        ..Plot::default()
    };
    let fuel = hz::Site::flat(we_planet::Biome::Grassland)
        .fuel
        .expect("grass burns");
    let fire = hz::HazardKind::WildfireReach {
        fire: "f".into(),
        fuel,
        moisture: 0.05,
        ros: 0.5,
        bearing: 0.0,
        bldg_p: 0.0,
    };
    let mut e = with_hazard(88, 0, fire);
    let field = e.graphs[&e.info.home_site].keys["field"];
    let plot = we_contracts::actions::TargetRef::Place(field);
    let today = e.st.now.minute().0.div_euclid(STD_DAY_MINUTES);
    let mut store = we_acts_material::land::LandStore {
        last_day: Some(today),
        ..Default::default()
    };
    store.plots.insert(plot.clone(), ripe);
    set_land(&mut e, &store);
    // Over the fire and over the midnight that ticks its day.
    let to = strikes_at(&e).since(e.st.now) + Span::std_days(1);
    e.advance(to).expect("advance");
    assert_eq!(land_of(&e).plots[&plot].crop, None, "the corn burnt");

    let who =
        e.st.residents(e.info.home_site)
            .into_iter()
            .find(|p| e.st.people.get(*p).is_some_and(|p| p.core.alive))
            .expect("somebody lives");
    let c = e
        .attach(who, crate::control::ControlMode::External)
        .expect("attach");
    assert!(put(&mut e.st, ActorId::Person(who), field));
    let reap = Frame {
        class: we_contracts::keys::ClassId::new("land.reap").expect("class"),
        roles: Default::default(),
        amount: None,
        topic: None,
        due_days: None,
    };
    e.act_through(c, who, &reap);
    assert!(
        !e.st.items.iter().any(|it| it.spec.as_str() == "sheaves"),
        "nothing is reaped"
    );
}

/// Sheaves of 10 kg of grain stand on the field in half a metre of water: half of the grain and of the sheaves
/// is lost, and the lot still weighs what the sheaves do. Fire takes sheaves and lot, but not those that were carried home before.
#[test]
fn water_and_fire_take_the_sheaves_that_lie_on_the_field() {
    use we_acts_material::land::{LandStore, Lot};
    use we_contracts::env::GroundHarm;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot, PlaceSlot};
    let run = |harm: GroundHarm, home: bool| {
        let mut e = bare(88, 4);
        let field = e.graphs[&e.info.home_site].keys["field"];
        let mut store = LandStore::default();
        let lot = Lot {
            crop: "wheat".into(),
            good: "grain".into(),
            straw: 1.3,
            grain_kg: 10.0,
            place: we_contracts::actions::TargetRef::Place(field),
            owner: None,
        };
        store.lots.insert(1, lot);
        set_land(&mut e, &store);
        let holder = ActorId::Person(e.info.head.expect("head"));
        let at = if home {
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder,
            }
        } else {
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: field,
                pos: None,
            }
        };
        let spec = we_contracts::keys::SpecKey::new("sheaves").expect("spec");
        let id = e.st.items.create(
            &mut e.st.ids,
            ItemKind::Food,
            spec,
            23.0,
            ItemSize::Large,
            at,
            None,
        );
        let now = e.st.now;
        e.st.ground_struck.push(we_sim::state::GroundStrike {
            place: field,
            at: now,
            harm,
            share: 1.0,
        });
        e.ground_struck();
        assert!(e.st.ground_struck.is_empty(), "told once");
        let left = land_of(&e).lots.get(&1).map(|l| l.grain_kg);
        (e.st.items.get(id).map(|it| it.mass_kg), left)
    };
    let flood = GroundHarm::Flooded { depth_m: 0.5 };
    let (sheaves, grain) = run(flood, false);
    let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-9);
    assert!(
        near(sheaves, 11.5) && near(grain, 5.0),
        "{sheaves:?} {grain:?}"
    );
    assert_eq!(run(GroundHarm::Burnt, false), (None, None));
    assert_eq!(
        run(GroundHarm::Burnt, true),
        (Some(23.0), Some(10.0)),
        "carried home before the fire"
    );
}

/// Weather by the hour of the standard day and the number of days since `from`.
struct Hours {
    from: i64,
    row: fn(i64, i64) -> hz::HazardHour,
}

impl we_sim::oracles::WeatherOracle for Hours {
    fn at(&self, lat: f64, lon: f64, t: Instant) -> Option<we_sim::WeatherSample> {
        CalmDays.at(lat, lon, t)
    }
    fn hazard_hours(
        &self,
        _: f64,
        _: f64,
        from: Instant,
        hours: u32,
    ) -> Option<Vec<hz::HazardHour>> {
        let first = from.minute().0.div_euclid(60);
        let row = |h: i64| (self.row)(h.div_euclid(24) - self.from, h.rem_euclid(24));
        Some((0..i64::from(hours)).map(|i| row(first + i)).collect())
    }
    fn month_climate(&self, lat: f64, lon: f64, t: Instant) -> Option<hz::MonthClimate> {
        CalmDays.month_climate(lat, lon, t)
    }
}

/// The fallow field after each of `days` days under the weather `row`.
fn fallow_under(
    row: fn(i64, i64) -> hz::HazardHour,
    days: usize,
) -> Vec<we_acts_material::land::Plot> {
    let fallow = we_acts_material::land::Plot::default();
    let (mut e, [field, _]) = with_plots(88, Arc::new(CalmDays), &fallow);
    // The plot is ticked at the midnight that begins a day.
    let from = e.st.now.minute().0.div_euclid(STD_DAY_MINUTES) + 1;
    e.or.weather = Some(Arc::new(Hours { from, row }));
    (0..days)
        .map(|_| {
            e.advance(Span::std_days(1)).expect("advance");
            land_of(&e).plots[&field].clone()
        })
        .collect()
}

/// Rain and melt that came on a plot since its count began, mm.
fn rained(p: &we_acts_material::land::Plot) -> f64 {
    let book = &p.ground.book;
    book.get(&we_acts_material::land::ground::End::Rain)
        .map_or(0.0, |f| f.water_mm)
}

/// Rain that falls between two of the old four looks at the sky of a day waters the plot, and no hour of three
/// days is read twice or left out.
#[test]
fn rain_of_every_hour_waters_the_plot() {
    let shower = |_: i64, hour: i64| {
        let rain_mm = match hour {
            1 => 4.0,
            2 | 3 => 3.0,
            _ => 0.0,
        };
        hz::HazardHour {
            rain_mm,
            precip_mm: rain_mm,
            ..hz::HazardHour::calm(5.0, 80.0)
        }
    };
    let day = fallow_under(shower, 1);
    let rain = rained(&day[0]);
    assert!((rain - 10.0).abs() < 1e-9, "10 mm in the night: {rain}");
    // 0.1 mm an hour is 2.4 mm a day.
    let drizzle = |_: i64, _: i64| hz::HazardHour {
        rain_mm: 0.1,
        precip_mm: 0.1,
        ..hz::HazardHour::calm(5.0, 90.0)
    };
    for (i, p) in fallow_under(drizzle, 3).iter().enumerate() {
        let (rain, want) = (rained(p), 2.4 * (i + 1) as f64);
        assert!((rain - want).abs() < 1e-9, "day {i}: {rain} for {want}");
    }
}

/// Snow lies on the plot and does not water it on the day it falls; it does on the day it melts.
#[test]
fn snow_waters_the_plot_when_it_melts() {
    let row = |day: i64, hour: i64| {
        if day <= 0 {
            let snow_mm = if hour == 2 { 5.0 } else { 0.0 };
            let cold = hz::HazardHour::calm(-10.0, 70.0);
            return hz::HazardHour {
                snow_mm,
                precip_mm: snow_mm,
                vapor_hpa: 2.0,
                cloud: 1.0,
                sun_elevation_deg: -10.0,
                ..cold
            };
        }
        let warm = hz::HazardHour::calm(20.0, 60.0);
        hz::HazardHour {
            vapor_hpa: 14.0,
            wind_ms: 3.0,
            gust_ms: 5.0,
            cloud: 1.0,
            sun_elevation_deg: 40.0,
            ..warm
        }
    };
    let days = fallow_under(row, 2);
    assert_eq!(rained(&days[0]), 0.0, "{:?}", days[0]);
    assert!((days[0].snow.swe_mm - 5.0).abs() < 1e-9, "{:?}", days[0]);
    assert!((rained(&days[1]) - 5.0).abs() < 1e-9, "{:?}", days[1]);
    assert_eq!(days[1].snow.swe_mm, 0.0);
}

/// A save of another format is refused by its format, also when an open scene of it lacks a field
/// this format requires (an older scene has no `clock`).
#[test]
fn a_snapshot_of_another_format_is_refused_by_its_format() {
    let e = bare(7, 4);
    let bytes = e.snapshot_bytes().expect("snapshot");
    assert!(Snapshot::decode(&bytes).is_ok());
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    old["scenes"] = serde_json::json!([{ "id": 1 }]);
    let unreadable = serde_json::to_vec(&old).expect("bytes");
    let err = Snapshot::decode(&unreadable)
        .err()
        .expect("a scene without its fields");
    assert!(matches!(err, SnapshotError::Decode(_)), "{err:?}");
    old["format"] = serde_json::json!(3);
    let old = serde_json::to_vec(&old).expect("bytes");
    assert_eq!(Snapshot::decode(&old).err(), Some(SnapshotError::Format(3)));
}

/// The manifest versions of a save do not name the snapshot format, so an older snapshot is found
/// only when it is read: still a version mismatch, not a corrupt save.
#[test]
fn a_save_of_another_snapshot_format_is_a_version_mismatch() {
    let mut e = bare(7, 4);
    let bytes = e.snapshot_bytes().expect("snapshot");
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    old["format"] = serde_json::json!(3);
    let bytes = serde_json::to_vec(&old).expect("bytes");
    // A healthy store: the snapshot matches its mark.
    e.record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .expect("commit");
    match Engine::open(e.into_store(), None).map(|_| ()) {
        Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 3");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {other:?}"),
    }
}

/// A home lost at the site's local midnight stays in the place graphs until the next standard
/// midnight, and who flees reads them. A save in between keeps them: the reopened and the rolled
/// back world hold the same state, and the reopened one runs on as the one that never stopped.
#[test]
fn a_reopened_world_keeps_the_places_of_a_home_just_lost() {
    use we_core::time::LocalDay;
    let mut e = bare(74, 5);
    assert!(e.graphs == e.graphs_of_state(), "fresh after genesis");
    let site = e.info.home_site;
    let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
    let ended = clock.local(e.st.now).day;
    let midnight = clock.day_start(LocalDay(ended.0 + 1));
    e.advance(midnight.since(e.st.now)).expect("advance");
    assert_eq!(e.st.now, midnight);
    let into_day = midnight.minute().0.rem_euclid(STD_DAY_MINUTES);
    let left = STD_DAY_MINUTES - into_day;
    assert!(
        into_day != 0 && left < 60,
        "the site lies east of longitude 0: {into_day}"
    );

    // The facts of the ground, without which nothing burns.
    e.st.sites.get_mut(site).expect("home site").hazard_site =
        Some(hz::Site::flat(we_planet::Biome::Grassland));
    // Every house burns in the daily pass of the day that ended, and the survivors panic.
    let ev = we_sim::wide::house_fires(&mut e.st, &e.or, site, ended, midnight, 1.0);
    e.log_sim(ev);
    let now = midnight.minute().0;
    let alive: Vec<PersonId> =
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive)
            .map(|(id, _)| id)
            .collect();
    for pid in &alive {
        let p = e.st.people.get_mut(*pid).expect("alive");
        p.mind.fear = we_mind::mind::morale::FearAnchor { m: now, v: 90.0 };
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        e.st.schedule_wake(*pid, Some(old));
    }
    assert!(
        e.graphs != e.graphs_of_state(),
        "the burnt homes are still in the graphs"
    );
    let targets = |e: &Engine<MemStore>| -> Vec<Option<PlaceId>> {
        alive
            .iter()
            .map(|p| we_sim::action::flee_target(&e.st, &e.or, *p, e.st.now))
            .collect()
    };
    let sims = |e: &Engine<MemStore>| e.god().events_of::<SimEvent>().expect("events");
    let (saved, run_to) = (e.fingerprint().expect("fingerprint"), targets(&e));
    assert!(
        run_to.iter().any(Option::is_some),
        "somebody has to get out"
    );

    let sp = e.save_point().expect("save point");
    let mut again = Engine::open(e.record.store().clone(), None).expect("open");
    assert_eq!(again.fingerprint().expect("fingerprint"), saved);
    assert_eq!(again.graphs, e.graphs);
    assert_eq!(targets(&again), run_to);

    // The next hour, over the standard midnight that brings the graphs up to date.
    let before = sims(&e).len();
    e.advance(Span::minutes(60)).expect("advance");
    again.advance(Span::minutes(60)).expect("advance");
    assert_eq!(sims(&again), sims(&e));
    assert_eq!(
        again.fingerprint().expect("fingerprint"),
        e.fingerprint().expect("fingerprint")
    );
    let fled = sims(&e)[before..]
        .iter()
        .any(|ev| matches!(ev, SimEvent::Action { verb, done: true, .. } if verb.as_str() == we_sim::action::FLEE));
    assert!(fled, "nobody ran out of the burnt houses");

    e.rollback(sp).expect("rollback");
    assert_eq!(e.fingerprint().expect("fingerprint"), saved);
    assert_eq!(targets(&e), run_to);
}

/// Mild days without any storm: the hazard stepper brings no event of its own.
struct CalmDays;

impl we_sim::oracles::WeatherOracle for CalmDays {
    fn at(&self, _: f64, _: f64, _: Instant) -> Option<we_sim::WeatherSample> {
        EngineConfig::bare().bare_weather
    }
    fn hazard_hours(
        &self,
        _: f64,
        _: f64,
        _: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let hour = we_hazards::local::HazardHour::calm(15.0, 60.0);
        Some(vec![hour; hours as usize])
    }
    fn month_climate(&self, _: f64, _: f64, _: Instant) -> Option<we_hazards::local::MonthClimate> {
        Some(we_hazards::local::MonthClimate::default())
    }
}

/// Calm weather at the home site, and on each of the local days `after` days from today a quake
/// that brings down every house. Returns today.
fn quakes(e: &mut Engine<MemStore>, after: &[i64]) -> i64 {
    use we_contracts::genesis::TechTier;
    use we_hazards::local::{HazardEvent, HazardKind, Site};
    e.or.weather = Some(Arc::new(CalmDays));
    let (now, epoch) = (e.st.now, e.st.epoch);
    let s = e.st.sites.get_mut(e.info.home_site).expect("home site");
    s.hazard_site = Some(Site::flat(we_planet::Biome::Grassland));
    // Timber houses: the collapse share of the event is that of each of them.
    s.tech = TechTier::Medieval;
    let today = s.clock(epoch).local(now).day.0;
    for day in after.iter().map(|d| today + d) {
        s.hazards.events.push(HazardEvent {
            id: format!("quake.d{day}.test"),
            day,
            minute: 600,
            dur_min: 1,
            near: true,
            start: day * i64::from(s.day_min()) + 600,
            data: HazardKind::Quake {
                mw: 6.5,
                dist_km: 10.0,
                mmi: 7.0,
                collapse: 1.0,
                main: true,
                level: 2,
            },
        });
    }
    today
}

/// Two quakes inside one long skip bring down every house. Who was rehomed after the first one
/// is judged at the new home by the second and loses that too, as in a world that runs day by
/// day (DECISIONS 29). `we_sim::hazards::home_on` finds that home also without rebuilt place
/// graphs; that the graphs follow the homes in the skip is what the next test shows.
#[test]
fn who_was_rehomed_in_a_long_skip_can_lose_the_next_home_in_it() {
    let mut e = bare(74, 8);
    let site = e.info.home_site;
    let people: Vec<PersonId> = e.st.residents(site);
    let first: BTreeSet<PlaceId> = people
        .iter()
        .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
        .collect();
    assert!(!first.is_empty(), "everybody starts in a home of the graph");
    quakes(&mut e, &[5, 25]);
    e.advance(Span::std_days(45)).expect("advance");

    let skips = e.god().events_of::<WorldEvent>().expect("events");
    assert!(
        skips
            .iter()
            .any(|w| matches!(w, WorldEvent::LongSkip { far: false, .. })),
        "the span runs as one long skip"
    );
    let evs = e.god().events_of::<SimEvent>().expect("events");
    let mut survivors = 0;
    for pid in people {
        let p = e.st.people.get(pid).expect("known");
        if !p.core.alive {
            continue;
        }
        survivors += 1;
        let lost = evs
            .iter()
            .filter(|ev| matches!(ev, SimEvent::Displaced { who, cause } if *who == pid && cause == "quake"))
            .count();
        assert_eq!(lost, 2, "{pid:?} loses the first home and the next one");
        let last = p
            .ext
            .displaced
            .as_ref()
            .and_then(|d| d.home)
            .expect("a lost home");
        assert!(
            !first.contains(&last),
            "{pid:?}: the second quake found the ruin"
        );
    }
    assert!(survivors > 0, "somebody lives through both quakes");
}

/// A panic of the last night of a long skip is no reason to flee in the hours before it: the
/// personal clocks go along with the skip (`we_sim::daily::advance_timed`), so nobody acts them
/// out again. A near skip settles that night on the way, a far one at its end, as a missed day.
#[test]
fn a_panic_inside_a_long_skip_is_not_fled_from_in_the_hours_before_it() {
    for (days, far) in [(45, false), (2200, true)] {
        let mut afraid = 0;
        for seed in 74..80 {
            let case = format!("seed {seed}, {days} days");
            let mut e = bare(seed, 8);
            let site = e.info.home_site;
            let clock = e.st.sites.get(site).expect("home site").clock(e.st.epoch);
            let end = e.st.now.saturating_add(Span::std_days(days));
            // the last local day that ends inside the skip
            let night = clock.local(end).day.0 - clock.local(e.st.now).day.0 - 1;
            quakes(&mut e, &[night]);
            e.advance(Span::std_days(days)).expect("skip");
            let back = e.st.now;
            assert_eq!(back, end, "{case}");
            let skips = e.god().events_of::<WorldEvent>().expect("events");
            assert!(
                skips
                    .iter()
                    .any(|w| matches!(w, WorldEvent::LongSkip { far: f, .. } if *f == far)),
                "{case}"
            );
            assert_eq!(
                e.st.sites.get(site).expect("home site").lod,
                Lod::Active,
                "{case}"
            );
            for pid in e.st.residents(site) {
                let busy = e.st.people.get(pid).expect("resident").plan.busy_until;
                assert!(
                    busy >= back.minute().0,
                    "{case}: {pid:?} would act again from {busy} on"
                );
            }

            e.advance(Span::minutes(600)).expect("advance");
            let mut acted = 0;
            for ev in e.god().events_of::<SimEvent>().expect("events") {
                let SimEvent::Action {
                    actor, verb, start, ..
                } = ev
                else {
                    continue;
                };
                assert!(
                    start >= back,
                    "{case}: {actor:?} starts {verb:?} at {start:?}, before the return at {back:?}"
                );
                acted += 1;
            }
            assert!(acted > 0, "{case}: life goes on");
            // The stored anchor: the fear itself has faded by now.
            afraid +=
                e.st.residents(site)
                    .into_iter()
                    .filter_map(|p| e.st.people.get(p))
                    .filter(|p| p.mind.fear.v >= e.or.mind.morale.flee_threshold)
                    .count();
        }
        assert!(
            afraid > 0,
            "{days} days: nobody panicked, the test shows nothing"
        );
    }
}

/// The hearth warms the house that stands there: a kind half as heavy builds lower (`we_sim::home_goods::build_of`), and
/// such a house has less wall to lose heat through.
#[test]
fn a_hearth_warms_the_house_that_its_people_built() {
    let mut e = bare(74, 6);
    let site = e.info.home_site;
    let s = e.st.sites.get_mut(site).expect("home site");
    s.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    let who = e.st.residents(site)[0];
    let home = e.graphs[&site].home_of[&who];
    let live = |e: &Engine<MemStore>| -> Vec<PersonId> {
        let here = e.st.people.iter();
        let here = here.filter(|(_, p)| p.core.alive && p.ext.home == Some(home));
        here.map(|(id, _)| id).collect()
    };
    let of = |e: &Engine<MemStore>| {
        let heat = we_sim::air::home_heat(&e.st, &e.or, site, home).expect("a hearth");
        let house = we_sim::home_goods::build_of(&e.st, site, &live(e)).expect("a house");
        (house.ceiling_m, heat.loss_w_k)
    };
    let usual = of(&e);
    for pid in live(&e) {
        let b = e.st.people.get_mut(pid).and_then(|p| p.body.as_mut());
        b.expect("a body").profile.pop.mass_k = 0.5;
    }
    let small = of(&e);
    assert!(
        small.0 < usual.0 && small.1 < usual.1,
        "{small:?} {usual:?}"
    );
}

/// A world of penniless brothers of a rich head, each in a house of his own; the head comes first. Who is not `clothed` has
/// not even a shirt.
fn penniless_brothers(seed: u64, clothed: bool) -> (Engine<MemStore>, Vec<PersonId>) {
    use we_core::units::Money;
    use we_sim::Relation;
    let mut e = bare(seed, 6);
    let people: Vec<PersonId> = e.st.residents(e.info.home_site);
    let head = *people.first().expect("residents");
    for pid in &people {
        let p = e.st.people.get_mut(*pid).expect("resident");
        // No money, and nothing in the larder either: the default purse has neither.
        let clothes = std::mem::take(&mut p.econ.stock);
        p.econ = we_mind::Econ::default();
        if clothed {
            p.econ.stock = clothes;
        }
        p.core.relation = Some(Relation::Brother);
        p.core.head = Some(head);
        // Only who has no address is given one.
        (p.core.lives_in, p.ext.address) = (false, None);
    }
    let h = e.st.people.get_mut(head).expect("head");
    h.econ.wallet.cash = Money(1_000_000_000);
    h.core.relation = Some(Relation::Head);
    h.core.head = None;
    let gaps = we_sim::homes::assign(&mut e.st);
    e.log_sim(gaps);
    e.refresh_places();
    let homes: BTreeSet<PlaceId> = people
        .iter()
        .filter_map(|p| e.st.people.get(*p).and_then(|p| p.ext.home))
        .collect();
    assert_eq!(
        homes.len(),
        people.len(),
        "seed {seed}: a house for each of them"
    );
    (e, people)
}

/// DECISIONS 65: a rebuilt place graph gives a household another home. They were at home all the time, so
/// the new home is where they are and where they were before the rebuild, and nobody has moved. That
/// holds too when `ext.home` names a later home than the one of the old graph (two losses).
#[test]
fn a_rebuild_gives_a_new_home_without_a_movement() {
    use we_contracts::items::ItemAt;
    for (twice, empty) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut e = bare(74, 6);
        let (site, head) = (e.info.home_site, e.info.head.expect("head"));
        let old = e.graphs[&site].home_of[&head];
        let who = ActorId::Person(head);
        assert!(put(&mut e.st, who, old));
        let before = e.st.now;
        let span = (
            before.saturating_add(Span::minutes(-1)),
            before.saturating_add(Span::std_days(2)),
        );
        let moves = e.st.whereabouts.moves_between(who, span.0, span.1);

        let used: BTreeSet<_> =
            e.st.people
                .iter()
                .filter_map(|(_, p)| p.ext.address)
                .collect();
        let address =
            e.st.people
                .get(head)
                .and_then(|p| p.ext.address)
                .expect("address");
        let mut free = address;
        while used.contains(&free) {
            free.house += 1;
        }
        let ruin = PlaceId(1);
        assert!(e.graphs[&site].place(ruin).is_none(), "the set-up");
        for pid in e.st.residents(site) {
            let ext = &mut e.st.people.get_mut(pid).expect("resident").ext;
            if ext.address == Some(address) {
                ext.address = Some(free);
                if twice {
                    ext.home = Some(ruin);
                }
            }
        }
        // The house stands as long as things lie in it (`places::site_graph`).
        let in_house = |e: &Engine<MemStore>| -> Vec<we_core::id::ItemId> {
            let of_house =
                |at: &ItemAt| matches!(at, ItemAt::Place { holder, .. } if *holder == old);
            let its = e.st.items.iter().filter(|it| of_house(&it.at));
            its.map(|it| it.id).collect()
        };
        assert!(!in_house(&e).is_empty(), "the set-up");
        if empty {
            for id in in_house(&e) {
                e.st.remove_item(id).expect("a thing of the house");
            }
        }
        e.st.now = before.saturating_add(Span::minutes(300));
        e.refresh_places();

        let new = e.graphs[&site].home_of[&head];
        assert!(new != old, "twice {twice}: another home");
        assert_eq!(
            e.graphs[&site].place(old).is_some(),
            !empty,
            "twice {twice}: an empty old home is gone"
        );
        // Who was in a house that still stands is in it; the trail of one that is gone names the new home.
        let here = if empty { new } else { old };
        let trail = &e.st.whereabouts;
        assert_eq!(trail.bound_for(who), Some(here), "twice {twice}");
        let then = before.saturating_add(Span::minutes(100));
        assert_eq!(
            trail.spot_at(who, then),
            Some(we_space::whereabouts::Spot::At(here)),
            "twice {twice}"
        );
        assert_eq!(
            trail.moves_between(who, span.0, span.1),
            moves,
            "twice {twice}: nobody moved"
        );
        assert_eq!(
            e.st.people.get(head).and_then(|p| p.ext.home),
            Some(new),
            "twice {twice}"
        );
    }
}

mod long_skips;
use long_skips::*;

mod save_compatibility;

mod villages;
