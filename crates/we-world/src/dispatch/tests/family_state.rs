//! Tests of the family registry and stored family state, the daily land upkeep, long skips, leftover seed and burnt-down fires.

use super::*;

/// The same for the seed: what is not sown yet stays in the hand of the sower.
#[test]
pub(super) fn the_seed_that_is_left_stays_in_the_hand() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot};
    let (mut e, c, who, field) = on_field(83);
    wheat_country(&mut e, who);
    let me = ActorId::Person(who);
    let plot = TargetRef::Place(field);
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    for id in e.st.items.on(me).iter().map(|it| it.id).collect::<Vec<_>>() {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let seed = put(
        &mut e,
        ItemKind::Misc,
        "grain",
        50.0,
        hand.clone(),
        Some(me),
    );
    let mut land = we_acts_material::land::LandStore::default();
    land.plot(&plot).tilled = 1.0;
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    e.st.acts
        .family_state
        .insert(id, SimpleValue::of(&land).unwrap());
    let done = (0..20).any(|_| {
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
        // A bad roll wastes seed.
        e.st.items.get_mut(seed).unwrap().mass_kg = 50.0;
        e.act_through(c, who, &frame("land.sow", &[])).done
    });
    assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    let sown = land_of(&e).unwrap().plots[&plot].clone();
    assert!(
        sown.sown > 0.0 && sown.crop.as_deref() == Some("wheat"),
        "{sown:?}"
    );
    let left = e.st.items.get(seed).unwrap();
    assert!(left.at == hand && left.mass_kg < 50.0, "{left:?}");
}

/// The summary of the acts names the day they were done on, also when a long skip follows them: nobody
/// acts during the skip, so its one day boundary closes the day it began on.
#[test]
pub(super) fn a_long_skip_closes_the_acts_of_the_day_it_began_on() {
    use we_contracts::scales::Role;
    const DAYS: i64 = 3;
    let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
    // Three days are a long skip already: only its first day boundary is asked here.
    e.cfg.skip_threshold_days = DAYS - 1;
    let day = |e: &Engine<we_core::record::MemStore>| {
        e.now()
            .minute()
            .0
            .div_euclid(we_core::time::STD_DAY_MINUTES)
    };
    let began = day(&e);
    e.act_through(
        c,
        who,
        &frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]),
    );
    assert_eq!(e.st.acts.log.len(), 1);
    assert!(DAYS > e.cfg.skip_threshold_days, "a long skip");
    e.advance(we_core::time::Span::std_days(DAYS)).unwrap();
    assert_eq!(day(&e), began + DAYS);
    let days: Vec<(i64, u64)> = e
        .god()
        .events_of::<WorldEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|w| {
            if let WorldEvent::ActsDay { day, acts, .. } = w {
                Some((day, acts))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(days, [(began, 1)]);
    assert!(e.st.acts.log.is_empty());
}

/// The first act on the land dates its store, and a long skip ticks every day since: the ground that was
/// plowed reverts for each of them, and the store is at today when the skip ends.
#[test]
pub(super) fn a_long_skip_after_the_plowing_ticks_every_day() {
    const DAYS: i64 = 100;
    let (mut e, field) = plowed(81);
    let plot = TargetRef::Place(field);
    let today = |e: &Engine<we_core::record::MemStore>| {
        e.now()
            .minute()
            .0
            .div_euclid(we_core::time::STD_DAY_MINUTES)
    };
    let mut land = land_of(&e).unwrap();
    assert_eq!(land.last_day, Some(today(&e)), "dated by the act");
    land.plots.get_mut(&plot).unwrap().tilled = 0.9;
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    e.st.acts
        .family_state
        .insert(id, SimpleValue::of(&land).unwrap());
    assert!(DAYS > e.cfg.skip_threshold_days, "a long skip");
    e.advance(we_core::time::Span::std_days(DAYS)).unwrap();
    let after = land_of(&e).unwrap();
    assert_eq!(after.last_day, Some(today(&e)));
    let want = 0.9 - DAYS as f64 * we_acts_material::land::data().crops.soil.revert_per_day;
    assert!(
        (after.plots[&plot].tilled - want).abs() < 1e-9,
        "{} for {want}",
        after.plots[&plot].tilled
    );
}

/// The details of the distinct gaps of a code.
pub(super) fn details(e: &Engine<we_core::record::MemStore>, code: &str) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == code)
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

/// REQ-ACTS-MAT-3, spec-acts ACTS-10 and ACTS-1: plowing is staged on the land family and
/// writes its land store, which is the family state of the world state, not of the cached
/// adapter: it survives a save and reopen, the day upkeep ticks it (its plot changes and its
/// last day moves), and the reopened world goes on exactly as the one that was not reopened.
#[test]
pub(super) fn a_plowed_field_is_saved_with_the_world_and_ticks_every_day() {
    let (mut kept, field) = plowed(81);
    let plot = TargetRef::Place(field);
    let land = land_of(&kept).expect("plowing fills the land store");
    let tilled = land.plots[&plot].clone();
    assert!(tilled.tilled > 0.0, "{tilled:?}");
    assert!(
        kept.acts
            .registry
            .material
            .iter()
            .all(MaterialFamily::land_is_empty),
        "the adapter keeps nothing"
    );
    assert_eq!(kept.acts.held_state(&kept.st.acts), Vec::<String>::new());
    // Save and reopen a second, identical world.
    let (mut other, _) = plowed(81);
    assert_eq!(land_of(&other), Some(land.clone()));
    other.close().unwrap();
    let mut reopened = Engine::open(other.into_store(), None).unwrap();
    assert_eq!(
        land_of(&reopened),
        Some(land.clone()),
        "the land store is in the save"
    );
    let start = kept.now();
    for e in [&mut kept, &mut reopened] {
        let target = start.saturating_add(we_core::time::Span::std_days(2));
        while e.now() < target {
            let before = e.now();
            e.run_until_decision(target.since(before)).unwrap();
            assert!(e.now() > before, "the world stands still: {:?}", e.st.gaps);
        }
        assert!(!held_gap(e), "{:?}", e.st.gaps);
        for code in ["world.acts.daily", "world.acts.family_state"] {
            assert!(details(e, code).is_empty(), "{:?}", e.st.gaps);
        }
    }
    let after = land_of(&kept).unwrap();
    let day = |at: Instant| at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
    assert_eq!(after.last_day, Some(day(kept.now())), "ticked up to today");
    assert!(land.last_day.is_none_or(|d| d < day(kept.now())));
    assert_ne!(after.plots[&plot], tilled, "the plot changed over the days");
    assert!(
        after.plots[&plot].tilled < tilled.tilled,
        "an unsown tilled plot reverts"
    );
    assert_eq!(land_of(&reopened), Some(after));
    assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
}

/// A plot whose weather the world does not know is not ticked on made-up weather and does not hold up
/// the others; with no weather at all the land store stays at its last day. The miss is a gap that
/// names the place.
#[test]
pub(super) fn a_day_upkeep_without_weather_leaves_the_land_store_and_records_a_gap() {
    let (mut e, field) = plowed(82);
    let before = land_of(&e).unwrap();
    // A place of no site has no weather.
    let stray = PlaceId(u64::MAX);
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let mut land = before.clone();
    land.plots.insert(
        TargetRef::Place(stray),
        land.plots[&TargetRef::Place(field)].clone(),
    );
    e.st.acts
        .family_state
        .insert(id, SimpleValue::of(&land).unwrap());
    let at = e.now();
    let day = at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES) + 1;
    let known = e.or.weather.take();
    e.acts_day(at, day, day - 1);
    let still = land_of(&e).unwrap();
    assert_eq!(still.last_day, land.last_day, "nothing ticked");
    // What people let fall comes to lie on the ground of the yard without any weather.
    // Which wild kinds would grow there is told of every ground at hand; it is no growth.
    for (at, plot) in &land.plots {
        let mut now = still.plots[at].clone();
        now.ground.wild.clone_from(&plot.ground.wild);
        assert_eq!(&now, plot, "nothing ticked");
    }
    let misses = details(&e, "world.acts.daily");
    assert!(
        misses.len() == 1 && misses[0].contains(&format!("{:?}", TargetRef::Place(field))),
        "{misses:?}"
    );

    e.or.weather = known;
    e.acts_day(at, day + 1, day);
    let after = land_of(&e).unwrap();
    assert_eq!(after.last_day, Some(day + 1));
    let [near, far] = [field, stray].map(TargetRef::Place);
    assert_eq!(after.plots[&far], land.plots[&far], "no made-up weather");
    assert!(
        after.plots[&near].tilled < land.plots[&near].tilled,
        "the field of the site ticks"
    );
    let want = format!("day {}: weather unknown at {far:?}", day + 1);
    assert!(
        details(&e, "world.acts.daily").contains(&want),
        "{:?}",
        e.st.gaps
    );
    assert!(!held_gap(&e));
}

/// Every place a site has is either an open one, whose site is found without the place graph, or
/// under a roof. The workplace of a farmer is an open one.
#[test]
pub(super) fn the_open_places_of_a_site_are_found_from_the_saved_state() {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 12;
    let store = we_core::record::MemStore::new();
    let mut e = Engine::genesis(
        we_core::id::WorldSeed(9),
        &spec,
        crate::config::EngineConfig::bare(),
        store,
    )
    .unwrap();
    let site = crate::genesis::BARE_SITE;
    let mut job =
        e.st.people
            .iter()
            .find_map(|(_, p)| p.econ.job.clone())
            .expect("somebody has a job");
    (job.occupation, job.place) = ("farmer".into(), None);
    let farmer = job.person;
    e.st.people.get_mut(farmer).unwrap().econ.job = Some(job);
    let g = crate::places::site_graph(&e.st, site, true);
    for (key, id) in &g.keys {
        assert_eq!(
            open_site(&e.st, *id),
            (!g.indoors(*id)).then_some(site),
            "{key}"
        );
    }
    for key in ["street", "market", "water", "field"] {
        assert!(g.keys.contains_key(key), "{key}");
    }
    let work = g
        .keys
        .get("work.farmer")
        .expect("the farmer has a workplace");
    assert!(!g.indoors(*work));
    assert_eq!(open_site(&e.st, PlaceId(u64::MAX)), None);
}

/// The last resident of a site leaves it: its plot has weather as before, and it does not hold up
/// the plot at the site he went to.
#[test]
pub(super) fn the_plots_of_a_site_nobody_lives_at_tick_with_the_others() {
    let (mut e, field) = plowed(86);
    let site = crate::genesis::BARE_SITE;
    let other = SiteId {
        nth: site.nth + 1,
        ..site
    };
    let (lat, lon) = e.st.sites.get(site).map(|s| (s.lat, s.lon)).unwrap();
    e.st.add_site(we_sim::state::SiteState::new(
        other,
        lat,
        lon,
        e.st.now,
        e.or.bare.day_min,
    ));
    for p in e.st.people.keys().collect::<Vec<_>>() {
        e.st.people.get_mut(p).unwrap().core.site = other;
    }
    e.refresh_places();
    assert_eq!(e.graphs.keys().copied().collect::<Vec<_>>(), [other]);
    let plots = [
        TargetRef::Place(field),
        TargetRef::Place(e.graphs[&other].keys["field"]),
    ];
    let mut land = land_of(&e).unwrap();
    land.plots
        .insert(plots[1].clone(), land.plots[&plots[0]].clone());
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    e.st.acts
        .family_state
        .insert(id, SimpleValue::of(&land).unwrap());
    let at = e.now();
    let day = at.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES) + 1;
    e.acts_day(at, day, day - 1);
    assert!(
        details(&e, "world.acts.daily").is_empty(),
        "{:?}",
        e.st.gaps
    );
    let after = land_of(&e).unwrap();
    assert_eq!(after.last_day, Some(day));
    for p in &plots {
        assert_ne!(after.plots[p], land.plots[p], "{p:?} did not tick");
    }
}

/// The last residents of a site die during the day. The places of the site stay as long as the remains lie there, and
/// the field still ticks, the same in the running world and in a reopened one.
#[test]
pub(super) fn a_field_whose_last_residents_died_ticks_the_same_after_a_reopen() {
    let emptied = || {
        let (mut e, field) = plowed(87);
        let all: Vec<(PersonId, String)> =
            e.st.people.keys().map(|p| (p, "t".to_string())).collect();
        let now = e.st.now;
        we_sim::life::apply_deaths(&mut e.st, &e.or, &all, now);
        (e, field)
    };
    let ((mut kept, field), (mut other, _)) = (emptied(), emptied());
    let plot = TargetRef::Place(field);
    let tilled = land_of(&kept).unwrap().plots[&plot].clone();
    other.close().unwrap();
    let mut reopened = Engine::open(other.into_store(), None).unwrap();
    assert!(
        !kept.graphs.is_empty() && reopened.graphs == kept.graphs,
        "both have the graph until midnight"
    );
    for e in [&mut kept, &mut reopened] {
        e.advance(we_core::time::Span::std_days(1)).unwrap();
        assert!(details(e, "world.acts.daily").is_empty(), "{:?}", e.st.gaps);
    }
    let after = land_of(&kept).unwrap();
    assert_eq!(
        after.last_day,
        Some(
            kept.now()
                .minute()
                .0
                .div_euclid(we_core::time::STD_DAY_MINUTES)
        )
    );
    assert_ne!(
        after.plots[&plot], tilled,
        "the plot changed over the night"
    );
    assert_eq!(land_of(&reopened), Some(after));
    assert_eq!(reopened.graphs, kept.graphs);
    assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
}

/// A stored land state that does not decode takes no act: the act has one family state gap and one
/// staging gap under its own name, the stored value stays as it was, and nothing is left in the
/// adapters for the next act.
#[test]
pub(super) fn a_land_state_that_does_not_decode_is_a_gap_of_its_act_and_stays_stored() {
    let (mut e, c, who, _) = on_field(83);
    let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
    let raw = SimpleValue::new(serde_json::json!({"plots": 7})).unwrap();
    e.st.acts.family_state.insert(id.clone(), raw.clone());
    e.act_through(c, who, &frame("land.plow", &[]));
    let faults = details(&e, "world.acts.family_state");
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(
        faults[0].starts_with("land.plow: ") && faults[0].contains("does not decode"),
        "{faults:?}"
    );
    let stage = details(&e, "world.acts.stage");
    assert_eq!(stage.len(), 1, "{stage:?}");
    assert!(
        details(&e, "world.acts.typed").is_empty(),
        "the world has the facts: {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.acts.family_state.get(&id),
        Some(&raw),
        "the stored value is not touched"
    );
    assert!(!held_gap(&e), "{:?}", e.st.gaps);
    assert_eq!(e.acts.state_faults(), Vec::<String>::new());
    assert_eq!(e.acts.held_state(&e.st.acts), Vec::<String>::new());
    // With a sound state the next act has no gap of either kind.
    e.st.acts.family_state.remove(&id);
    e.act_through(c, who, &frame("land.weed", &[]));
    assert_eq!(details(&e, "world.acts.family_state"), faults);
    assert_eq!(details(&e, "world.acts.stage"), stage);
}

/// A family state that does not encode is the fault of the call that left it, once: the check of
/// what the adapters hold reads the state again and must not leave the fault to the next call.
#[test]
pub(super) fn a_family_state_fault_is_recorded_once_under_its_own_act() {
    let (mut e, _, _, _, _, _) = bread_and_knife(70);
    let acts = Arc::clone(&e.acts);
    let land = acts
        .registry
        .material_of(&FamilyId::new(we_acts_material::common::LAND).unwrap())
        .unwrap();
    land.with_land(|l| l.plot(&TargetRef::Place(PlaceId(1))).tilled = f64::NAN);
    e.settle_adapters(&acts, "first");
    e.settle_adapters(&acts, "second");
    let faults = details(&e, "world.acts.family_state");
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].starts_with("first: "), "{faults:?}");
    assert!(land.land_is_empty());
}

/// The facts of a free act are those of now: a fire an act lit at the place three days ago has
/// burnt out by the time of the act, though no day upkeep ran since.
#[test]
pub(super) fn a_free_act_finds_the_fires_burnt_down_to_now() {
    let (mut e, c, who, field) = on_field(84);
    crate::dispatch::tests_typed::put_fire(&mut e, who, field, true);
    let lit = e.st.now.minute().0;
    e.act_through(c, who, &frame("land.weed", &[]));
    assert!(e.st.fires[&field].burning(), "no time has passed");
    e.st.now = Instant::at_minute(lit + 3 * we_core::time::STD_DAY_MINUTES);
    e.act_through(c, who, &frame("land.weed", &[]));
    assert!(e.st.fires.is_empty(), "{:?}", e.st.fires);
}

#[test]
pub(super) fn registry_holds_twelve_families_in_order() {
    let reg = FamilyRegistry::standard().unwrap();
    let ids: Vec<String> = reg.ids().unwrap().iter().map(family_key).collect();
    assert_eq!(ids.len(), 12, "{ids:?}");
    let ranks: Vec<usize> = ids.iter().map(|i| priority(i)).collect();
    let mut sorted = ranks.clone();
    sorted.sort();
    assert_eq!(ranks, sorted);
    assert_eq!(priority("violence"), 0);
    assert_eq!(priority("trades"), 11);
    assert_eq!(priority("nope"), 12);
}

/// One registry per engine (spec-acts ACTS-10): typed facts staged on a family of the
/// engine's registry before a free act are what that act's family hooks read. A staged
/// refusal refuses an act the table path allows, and a staged success is consumed by the
/// act's outcome. With a registry rebuilt for every act the act never saw the staging: it
/// was done by the table path and the staging stayed behind.
#[test]
pub(super) fn a_free_act_reads_the_family_state_of_the_engine_registry() {
    use crate::control::ControlMode;
    use crate::dispatch::tests_typed;
    use we_acts_material::body_care::{BcFacts, BcFrame};
    use we_acts_material::food::{FoodActor, FoodFacts, FoodFrame};
    use we_acts_material::Typed;
    use we_contracts::control::{Choice, Intent};
    use we_contracts::scales::{ItemKind, PersonSlot, Role};
    use we_core::id::WorldSeed;
    // One free act of the head person of a fresh world; `typed` is staged on the engine's
    // family of the class first. Whether the act was done and whether the staging is left.
    let run = |class: &str, typed: Option<&dyn Fn(ActorId) -> Typed>| {
        let cls = ClassId::new(class).unwrap();
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let mut e = Engine::genesis(
            WorldSeed(50),
            &spec,
            crate::config::EngineConfig::bare(),
            we_core::record::MemStore::new(),
        )
        .unwrap();
        // Without them no act on matter is staged, and the class table judges alone.
        crate::dispatch::tests::tell_laws(&mut e);
        let who = e.info().head.unwrap();
        let me = ActorId::Person(who);
        let c = e.attach(who, ControlMode::External).unwrap();
        // Nothing to eat or to cook is there.
        let food: Vec<_> =
            e.st.items
                .iter()
                .filter(|i| i.kind == ItemKind::Food)
                .map(|i| i.id)
                .collect();
        for id in food {
            e.st.remove_item(id);
        }
        let acts = Arc::clone(&e.acts);
        let key = class.split('.').next().unwrap();
        let fam = acts
            .registry
            .material
            .iter()
            .find(|m| family_key(&m.id()) == key)
            .unwrap();
        if let Some(t) = typed {
            fam.stage(&cls, t(me)).unwrap();
            assert!(fam.staged(&cls, me).is_some());
        }
        let roles: Vec<_> = if key == "body_care" {
            let (kind, slot) = (ItemKind::Misc, PersonSlot::Hand);
            let comb = tests_typed::give(&mut e, who, kind, "comb", 0.03, slot);
            vec![(Role::Instrument, comb)]
        } else {
            vec![]
        };
        let intent = Intent {
            choice: Choice::Free(tests_typed::frame_on(&mut e, c, class, &roles)),
            ..Intent::wait()
        };
        e.submit(c, intent).unwrap();
        // The engine still holds the registry the staging was put on.
        assert!(Arc::ptr_eq(&acts, &e.acts));
        let done: Vec<bool> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .iter()
            .filter_map(|w| match w {
                WorldEvent::FamilyAct { done, .. } => Some(*done),
                _ => None,
            })
            .collect();
        assert_eq!(done.len(), 1, "{class}: {done:?}");
        // What the adapters keep past the act is state a save would lose: the dispatcher
        // records it as a gap.
        let held = e.acts.held_state(&e.st.acts);
        assert_eq!(held_gap(&e), !held.is_empty(), "{class}: {held:?}");
        // An act of some minutes is begun now and done later: what the families judge is whether it goes on at all.
        let ok = e.st.acts.log.last().unwrap().ok;
        assert!(ok || !done[0], "{class}");
        (ok, fam.staged(&cls, me).is_some(), held)
    };
    // Cooking with nothing to cook: the food engine refuses what the table path allows.
    let nothing = |me: ActorId| Typed::Food {
        frame: FoodFrame::new("cook"),
        facts: FoodFacts::new(FoodActor::human(me)),
    };
    assert!(we_acts_material::judge_typed(&nothing(ActorId::Person(PersonId(1))), None).is_err());
    // The world stages its own typed facts on the engine's registry (spec-acts ACTS-1): a
    // cook with nothing to cook is refused by the food engine, which only a staging read
    // from that registry can do (the class table alone allows it), and nothing is left.
    assert_eq!(
        run("food.cook", None),
        (false, false, vec![]),
        "the act did not read the world's staging"
    );
    assert!(
        !run("food.cook", Some(&nothing)).0,
        "the act did not read the staging"
    );
    // Combing his hair staged: done, the outcome consumed the staging and the world drained
    // the residue of its typed outcome (settle_act), so the adapters keep nothing. (Sitting down is a verb of the world
    // and asks no family.)
    let comb = |me: ActorId| Typed::BodyCare {
        frame: BcFrame::new("comb_hair"),
        facts: BcFacts::new(me),
    };
    assert_eq!(
        run("body_care.comb_hair", Some(&comb)),
        (true, false, vec![]),
        "the staging was not consumed"
    );
}

/// Whether the engine recorded the `world.dispatch.held_state` gap.
pub(super) fn held_gap<S: EventStore>(e: &Engine<S>) -> bool {
    e.st.gaps
        .seen()
        .any(|(c, _)| c.as_str() == "world.dispatch.held_state")
}

/// The registry cache is sound (spec-acts ACTS-10) only while no adapter keeps state past an
/// act, since the snapshot does not hold it. Every free class of the catalogue, done once by
/// the same person of one world, leaves the engine's adapters empty and records no
/// `world.dispatch.held_state` gap.
#[test]
pub(super) fn free_acts_leave_no_state_in_the_cached_adapters() {
    use crate::control::ControlMode;
    use we_contracts::control::{Choice, Intent};
    use we_core::id::WorldSeed;
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(
        WorldSeed(51),
        &spec,
        crate::config::EngineConfig::bare(),
        we_core::record::MemStore::new(),
    )
    .unwrap();
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let classes = e.acts.classes.clone();
    assert!(classes.len() > 100, "{} free classes", classes.len());
    let mut acts = 0usize;
    for cls in classes {
        let intent = Intent {
            choice: Choice::Free(Frame {
                class: cls.clone(),
                roles: Default::default(),
                amount: None,
                topic: None,
                due_days: None,
            }),
            ..Intent::wait()
        };
        if e.submit(c, intent).is_err() {
            break; // the person can no longer act (dead or gone): what ran so far counts
        }
        acts += 1;
        assert_eq!(
            e.acts.held_state(&e.st.acts),
            Vec::<String>::new(),
            "after {cls:?}"
        );
    }
    assert!(acts > 100, "only {acts} free acts ran");
    assert!(!held_gap(&e));
}
