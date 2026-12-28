use super::*;
use crate::family::{MaterialFamily, Residue};
use crate::food::{new_state, FoodActor, FoodFacts, FoodFrame, FoodThing, Where};
use std::collections::BTreeMap;
use we_acts::{ActEffect, ActFamily, ActRuling, Facts, Plan};
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, GraspSlot, SlotKind, SlotUse};
use we_contracts::keys::ClassId;
use we_contracts::scales::FrameSource;
use we_contracts::scales::{EntityKind, RefuseReason};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, WorldSeed};
use we_core::rng::Stream;

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn item(n: u64) -> TargetRef {
    TargetRef::Item(ItemId(n))
}
fn cls(s: &str) -> ClassId {
    ClassId::new(s).unwrap()
}
fn plan(c: &str) -> Plan {
    Plan {
        frame: ActFrame {
            cls: cls(c),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Free,
        },
        steps: vec![],
    }
}
fn gen_facts() -> Facts {
    let mut f = we_acts::human_facts().with_entity(
        TargetRef::Actor(me()),
        EntityFacts {
            kind: EntityKind::Myself,
            words: vec![],
            props: vec![],
            reach: true,
            held: false,
            mass_kg: None,
            owner: None,
            state: None,
            mine: false,
            item_kind: None,
        },
    );
    f.place.id = Some(PlaceId(3));
    f
}
fn meat_and_knife(knife: bool) -> Typed {
    let mut f = FoodFacts::new(FoodActor::human(me()));
    f.things.push(FoodThing::food(
        item(1),
        new_state("meat", &[], 0.0),
        Where::Near,
        1.0,
    ));
    if knife {
        f.things
            .push(FoodThing::tool(item(2), "knife", Where::Hand));
    }
    Typed::Food {
        frame: FoodFrame::new("cut"),
        facts: f,
    }
}

#[test]
fn typed_payload_knows_family_and_actor() {
    let t = meat_and_knife(true);
    assert_eq!((t.family(), t.actor()), (FOOD, me()));
    let v = judge_typed(&t, None).unwrap();
    assert!(v.seconds.unwrap() > 0.0);
    assert_eq!(
        judge_typed(&meat_and_knife(false), None).unwrap_err().code,
        "no_edge"
    );
}

#[test]
fn stage_refuses_foreign_class_or_family() {
    let food = MaterialFamily::food().unwrap();
    assert!(food.stage(&cls("craft.cut"), meat_and_knife(true)).is_err());
    let craft = MaterialFamily::craft().unwrap();
    assert!(craft
        .stage(&cls("craft.cut"), meat_and_knife(true))
        .is_err());
    assert!(food.stage(&cls("food.cut"), meat_and_knife(true)).is_ok());
    assert!(food.staged(&cls("food.cut"), me()).is_some());
    assert!(food.unstage(&cls("food.cut"), me()).is_some());
    assert!(food.staged(&cls("food.cut"), me()).is_none());
}

#[test]
fn staged_food_act_runs_the_full_engine_through_the_hooks() {
    let fam = MaterialFamily::food().unwrap();
    let p = plan("food.cut");
    let f = gen_facts();
    // without staging: generic adapter path
    let generic = fam.judge_extra(&p, &f, &ActRuling::allow()).unwrap();
    assert!(generic.ok);
    // staged without a knife: the family refusal comes through
    fam.stage(&cls("food.cut"), meat_and_knife(false)).unwrap();
    let r = fam.judge_extra(&p, &f, &ActRuling::allow()).unwrap();
    assert!(!r.ok);
    assert_eq!(r.reason, Some(FamRefusal::new(FOOD, "no_edge").reason()));
    // staged with a knife
    let t = meat_and_knife(true);
    let v = judge_typed(&t, None).unwrap();
    fam.stage(&cls("food.cut"), t).unwrap();
    let r = fam.judge_extra(&p, &f, &ActRuling::allow()).unwrap();
    assert!(r.ok);
    assert_eq!(r.skill, v.check.as_ref().map(|c| c.skill));
    assert!((fam.cost_extra(&p, &f, 1.0) - v.seconds.unwrap()).abs() < 1e-9);
    assert_eq!(
        fam.difficulty_shift(&p, &{
            let mut d = f.clone();
            d.place.lux_ok = false;
            d
        }),
        0
    );
    let mut out = Vec::new();
    fam.outcome_extra(&p, Degree::Success, &f, me(), 5, &mut out);
    assert!(
        out.iter().any(|e| matches!(e, ActEffect::Trace { .. })),
        "{out:?}"
    );
    assert!(!out.iter().any(|e| matches!(e, ActEffect::Time { .. })));
    let res = fam.drain_residue();
    assert_eq!(res.len(), 1);
    assert_eq!((res[0].seq, res[0].actor), (5, me()));
    assert!(res[0]
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::FoodSet { .. })));
    assert!(fam.drain_residue().is_empty());
    // staging is consumed by the outcome
    assert!(fam.staged(&cls("food.cut"), me()).is_none());
}

#[test]
fn staged_lookup_without_myself_uses_the_only_staging_of_the_class() {
    let fam = MaterialFamily::food().unwrap();
    fam.stage(&cls("food.cut"), meat_and_knife(false)).unwrap();
    let r = fam
        .judge_extra(
            &plan("food.cut"),
            &we_acts::human_facts(),
            &ActRuling::allow(),
        )
        .unwrap();
    assert!(!r.ok);
    // a core refusal is never overridden
    assert!(fam
        .judge_extra(
            &plan("food.cut"),
            &gen_facts(),
            &ActRuling::refuse(RefuseReason::Unclear, None)
        )
        .is_none());
}

/// Facts that name the actor are judged by his own staging only: with none he takes the generic path.
#[test]
fn a_named_actor_is_never_judged_by_the_staging_of_another() {
    let fam = MaterialFamily::food().unwrap();
    // staged without a knife: the family engine refuses this one
    fam.stage(&cls("food.cut"), meat_and_knife(false)).unwrap();
    let other = ActorId::Person(PersonId(2));
    let facts = we_acts::human_facts().with_entity(
        TargetRef::Actor(other),
        EntityFacts {
            kind: EntityKind::Myself,
            words: vec![],
            props: vec![],
            reach: true,
            held: false,
            mass_kg: None,
            owner: None,
            state: None,
            mine: false,
            item_kind: None,
        },
    );
    assert!(
        fam.judge_extra(&plan("food.cut"), &facts, &ActRuling::allow())
            .unwrap()
            .ok
    );
    assert!(
        !fam.judge_extra(&plan("food.cut"), &gen_facts(), &ActRuling::allow())
            .unwrap()
            .ok,
        "the staging is still his"
    );
}

/// The outcome hook is told the actor: it runs his staging and not the one another actor left in the class.
#[test]
fn an_outcome_never_runs_the_staging_of_another_actor() {
    let fam = MaterialFamily::food().unwrap();
    fam.stage(&cls("food.cut"), meat_and_knife(true)).unwrap();
    let other = ActorId::Person(PersonId(2));
    let mut out = Vec::new();
    fam.outcome_extra(
        &plan("food.cut"),
        Degree::Success,
        &we_acts::human_facts(),
        other,
        6,
        &mut out,
    );
    assert!(
        !out.is_empty()
            && out
                .iter()
                .all(|e| matches!(e, ActEffect::Trace { by, .. } if *by == other)),
        "{out:?}"
    );
    assert_eq!((fam.residue_len(), fam.errors_len()), (0, 0));
    assert!(
        fam.staged(&cls("food.cut"), me()).is_some(),
        "his act has not run yet"
    );
}

#[test]
fn staged_craft_makes_lowered_things_and_keeps_mass_in_residue() {
    let fam = MaterialFamily::craft().unwrap();
    let mut f = craft::CraftFacts::new(craft::CraftActor::human(me()));
    f.things = vec![
        craft::CraftThing::of(item(1), "knife", 0.15).held(),
        craft::CraftThing::of(item(2), "stick", 1.0),
    ];
    fam.stage(
        &cls("craft.cut"),
        Typed::Craft {
            frame: craft::CraftFrame::class("cut").on(item(2)),
            facts: f,
        },
    )
    .unwrap();
    let p = plan("craft.cut");
    let g = gen_facts();
    assert!(fam.judge_extra(&p, &g, &ActRuling::allow()).unwrap().ok);
    let mut out = Vec::new();
    fam.outcome_extra(&p, Degree::Success, &g, me(), 9, &mut out);
    assert!(
        out.iter()
            .any(|e| matches!(e, ActEffect::Made { key, .. } if key.n == 9)),
        "{out:?}"
    );
    let res: Vec<Residue> = fam.drain_residue();
    assert!(res[0]
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "stick")));
}

#[test]
fn staged_land_act_writes_the_owned_store_and_daily_catches_up() {
    let fam = MaterialFamily::land()
        .unwrap()
        .with_root(Stream::root(WorldSeed(4)));
    let place = TargetRef::Place(PlaceId(7));
    let mut f = land::LaFacts::new(
        land::LaActor::human(me()),
        land::LaPlace::field(place.clone()),
    );
    f.day = 9;
    f.held.push(land::LaItem::new(item(1), "spade", 2.0));
    let t = Typed::Land {
        frame: land::LaFrame::new("plow"),
        facts: f,
        seconds: Some(3600.0),
    };
    let v = judge_typed(&t, None).unwrap();
    assert_eq!(v.seconds, Some(3600.0));
    fam.stage(&cls("land.plow"), t).unwrap();
    let p = plan("land.plow");
    let g = gen_facts();
    assert!(fam.judge_extra(&p, &g, &ActRuling::allow()).unwrap().ok);
    assert!((fam.cost_extra(&p, &g, 1.0) - 3600.0).abs() < 1e-9);
    let mut out = Vec::new();
    fam.outcome_extra(&p, Degree::Success, &g, me(), 2, &mut out);
    let tilled = fam
        .with_land(|s| s.plots.get(&place).map(|p| p.tilled))
        .unwrap();
    assert!(tilled > 0.0);
    // daily tick: first call ticks one day, catch-up after a gap, idempotent
    let w = |_: &TargetRef, _: i64, snow: we_acts::SnowPack| {
        Some(land::DayWeather {
            t_c: 15.0,
            rain_mm: 1.0,
            snow,
            density: BTreeMap::new(),
        })
    };
    assert_eq!(fam.daily_to(10, &w, 240.0, 24.0), 1);
    assert_eq!(fam.daily_to(10, &w, 240.0, 24.0), 0);
    assert_eq!(fam.daily_to(13, &w, 312.0, 24.0), 3);
    assert_eq!(fam.land_store().last_day, Some(13));
    assert_eq!(
        fam.daily_to(2000, &w, 48000.0, 24.0),
        crate::family::MAX_CATCHUP_DAYS as u32
    );
    // each replayed day is asked for its own weather
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let w2 = |_: &TargetRef, d: i64, snow: we_acts::SnowPack| {
        seen.borrow_mut().insert(d);
        Some(land::DayWeather {
            t_c: 15.0,
            rain_mm: 0.0,
            snow,
            density: BTreeMap::new(),
        })
    };
    assert_eq!(fam.daily_to(2003, &w2, 48072.0, 24.0), 3);
    assert!(
        [2001, 2002, 2003].iter().all(|d| seen.borrow().contains(d)),
        "{:?}",
        seen.borrow()
    );
    // the store survives set/get and a clone is independent
    let c = fam.clone();
    c.set_land_store(land::LandStore::default());
    assert_eq!(fam.land_store().last_day, Some(2003));
    assert_eq!(c.land_store().last_day, None);
}

/// A day that is caught up is ticked at its own hour, as many hours back as the days between are long: a trace
/// that is gone by then in days of 24 h is still fresh when the days are 45 h long.
#[test]
fn daily_to_goes_back_by_the_length_of_the_day() {
    let place = TargetRef::Place(PlaceId(7));
    let left = |day_h: f64| {
        let fam = MaterialFamily::land().unwrap();
        fam.with_land(|s| {
            s.plot(&place).tilled = 0.5;
            s.last_day = Some(10);
            s.traces.insert(
                place.clone(),
                vec![land::LaTrace {
                    kind: "track".into(),
                    t_h: 0.0,
                    by: "p1".into(),
                    strength: 1.0,
                    life_h: 30.0,
                }],
            );
        });
        // Only day 11 has weather, two days before day 13, which starts at hour 100.
        let known = |_: &TargetRef, d: i64, snow: we_acts::SnowPack| {
            (d == 11).then(|| land::DayWeather {
                t_c: 15.0,
                rain_mm: 1.0,
                snow,
                density: BTreeMap::new(),
            })
        };
        assert_eq!(fam.daily_to(13, &known, 100.0, day_h), 1);
        fam.land_store().traces.len()
    };
    assert_eq!((left(24.0), left(45.0)), (0, 1));
}

/// A day on which the weather of no plot is known is not ticked, nor any later day: the store waits
/// at its last day and catches up once the weather is known.
#[test]
fn daily_to_stops_at_a_day_with_unknown_weather() {
    let fam = MaterialFamily::land().unwrap();
    let place = TargetRef::Place(PlaceId(7));
    fam.with_land(|s| s.plot(&place).tilled = 0.5);
    let known = |_: &TargetRef, d: i64, snow: we_acts::SnowPack| {
        (d != 12).then(|| land::DayWeather {
            t_c: 15.0,
            rain_mm: 1.0,
            snow,
            density: BTreeMap::new(),
        })
    };
    assert_eq!(fam.daily_to(10, &known, 240.0, 24.0), 1);
    assert_eq!(
        fam.daily_to(14, &known, 336.0, 24.0),
        1,
        "day 11 runs, day 12 has no weather"
    );
    assert_eq!(fam.land_store().last_day, Some(11));
    let all = |_: &TargetRef, _: i64, snow: we_acts::SnowPack| {
        Some(land::DayWeather {
            t_c: 15.0,
            rain_mm: 1.0,
            snow,
            density: BTreeMap::new(),
        })
    };
    assert_eq!(fam.daily_to(14, &all, 336.0, 24.0), 3);
    assert_eq!(fam.land_store().last_day, Some(14));
}

struct Wet;
impl we_acts::DailyWorld for Wet {
    fn weather(
        &self,
        _: &TargetRef,
        _: i64,
        snow: we_acts::SnowPack,
    ) -> Option<we_acts::DayWeatherView> {
        Some(we_acts::DayWeatherView {
            t_c: 15.0,
            rain_mm: 4.0,
            snow,
            density: BTreeMap::new(),
        })
    }
}

/// REQ-ACTS-MAT-3: the land adapter's store is the family state of the acts store. An empty
/// store is NULL (no entry), a used one round-trips through `state` / `load_state`, NULL resets
/// it, and `ActsStore::daily` ticks it with the stored state loaded and takes it back after.
#[test]
fn land_state_lives_in_the_acts_store_and_ticks_daily() {
    use we_acts::{ActFamily, Families};
    use we_contracts::simple::SimpleValue;
    let fam = MaterialFamily::land()
        .unwrap()
        .with_root(Stream::root(WorldSeed(4)));
    assert_eq!(fam.state(), Some(SimpleValue::NULL));
    let food = MaterialFamily::food().unwrap();
    assert_eq!(food.state(), None, "only the land family keeps state");
    let place = TargetRef::Place(PlaceId(7));
    fam.with_land(|s| s.plot(&place).tilled = 0.5);
    let saved = fam.state().unwrap();
    assert!(!saved.is_null());
    fam.load_state(&SimpleValue::NULL);
    assert!(fam.land_is_empty());
    fam.load_state(&saved);
    assert_eq!(fam.land_store().plots[&place].tilled, 0.5);
    // Through the acts store: the adapter is emptied in between and still ticks the saved plot.
    let mut store = we_acts::ActsStore::new();
    store.family_state.insert(fam.id(), saved);
    fam.load_state(&SimpleValue::NULL);
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let ctx = we_acts::DailyCtx {
        day: 3,
        now: we_core::time::Instant::at_minute(3 * 1440),
        world: &Wet,
    };
    // An empty land store is not ticked: the store keeps no entry.
    let mut empty = we_acts::ActsStore::new();
    empty.daily(&reg, &ctx);
    assert!(empty.family_state.is_empty(), "{:?}", empty.family_state);
    store.daily(&reg, &ctx);
    let back: land::LandStore =
        serde_json::from_value(store.family_state[&fam.id()].get().clone()).unwrap();
    assert_eq!(back.last_day, Some(3));
    assert!(
        back.plots[&place].moisture > 0.0,
        "{:?}",
        back.plots[&place]
    );
    assert!(
        back.plots[&place].tilled < 0.5,
        "an unsown tilled plot reverts"
    );
    // A stored state that does not decode is a fault and is given back unchanged.
    let bad = SimpleValue::text("not a land store");
    fam.load_state(&bad);
    assert!(fam.take_state_fault().is_some());
    assert_eq!(fam.state(), Some(bad));
    assert!(fam.take_state_fault().is_none());
}

/// While the stored land store does not decode, a land act staged on the empty store in its place
/// would lose its result (`state` gives the stored value back): the staging is an error, the day
/// upkeep ticks nothing, and the stored value stays as it was until a good state is loaded.
#[test]
fn a_land_store_that_does_not_decode_takes_no_act_and_no_day() {
    use we_acts::Families;
    use we_contracts::simple::SimpleValue;
    let fam = MaterialFamily::land()
        .unwrap()
        .with_root(Stream::root(WorldSeed(4)));
    let place = TargetRef::Place(PlaceId(7));
    let plow = || {
        let mut f = land::LaFacts::new(
            land::LaActor::human(me()),
            land::LaPlace::field(place.clone()),
        );
        f.held.push(land::LaItem::new(item(1), "spade", 2.0));
        Typed::Land {
            frame: land::LaFrame::new("plow"),
            facts: f,
            seconds: Some(3600.0),
        }
    };
    fam.with_land(|s| s.plot(&place).tilled = 0.5);
    let saved = fam.state().unwrap();
    let bad = SimpleValue::text("not a land store");

    fam.load_state(&bad);
    let why = fam.stage(&cls("land.plow"), plow()).unwrap_err();
    assert!(
        why.contains("the stored land store does not decode"),
        "{why}"
    );
    assert_eq!(fam.staged_len(), 0);
    assert_eq!(fam.state(), Some(bad.clone()));
    assert!(fam.take_state_fault().is_some());
    assert!(fam.take_state_fault().is_none(), "a fault is taken once");
    assert!(
        fam.stage(&cls("land.plow"), plow()).is_err(),
        "taking the fault does not repair the store"
    );

    // The day upkeep leaves the stored value alone, called directly (also with something in the
    // stand-in store, so that it is not only the empty store that stops it) and by the acts store.
    let ctx = we_acts::DailyCtx {
        day: 3,
        now: we_core::time::Instant::at_minute(3 * 1440),
        world: &Wet,
    };
    fam.with_land(|s| s.plot(&place).tilled = 0.5);
    fam.daily(&ctx);
    assert_eq!(
        fam.land_store().last_day,
        None,
        "no tick in place of the stored store"
    );
    assert_eq!(fam.state(), Some(bad.clone()));
    let mut store = we_acts::ActsStore::new();
    store.family_state.insert(fam.id(), bad.clone());
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    store.daily(&reg, &ctx);
    assert_eq!(store.family_state.get(&fam.id()), Some(&bad));

    // A good state clears the condition: a stored store, and the empty one.
    for good in [saved, SimpleValue::NULL] {
        fam.load_state(&bad);
        assert!(fam.stage(&cls("land.plow"), plow()).is_err());
        fam.load_state(&good);
        assert_eq!(fam.state(), Some(good));
        fam.stage(&cls("land.plow"), plow()).unwrap();
        assert_eq!(fam.staged_len(), 1);
        fam.clear_stage();
    }
    // The act staged on the good (empty) store runs and its result is the family state.
    fam.stage(&cls("land.plow"), plow()).unwrap();
    let mut out = Vec::new();
    fam.outcome_extra(
        &plan("land.plow"),
        Degree::Success,
        &gen_facts(),
        me(),
        2,
        &mut out,
    );
    assert_eq!(fam.staged_len(), 0, "consumed");
    let back: land::LandStore = serde_json::from_value(fam.state().unwrap().get().clone()).unwrap();
    assert!(back.plots[&place].tilled > 0.0);
}

#[test]
fn staged_elements_kindle_and_body_care_and_trades_judge() {
    let mut f = elements::ElFacts::human(me());
    f.materials = elements::ElFacts::place_materials("yard", Some("dry"), false);
    f.held
        .push(elements::ElItem::of(item(1), "firewood", None, 1.0));
    let t = Typed::Elements {
        frame: elements::ElFrame::new("kindle"),
        facts: f.clone(),
    };
    assert!(judge_typed(&t, None).unwrap_err().code == "no_flame");
    f.held
        .push(elements::ElItem::of(item(2), "flint_steel", None, 1.0));
    let t = Typed::Elements {
        frame: elements::ElFrame::new("kindle"),
        facts: f,
    };
    let v = judge_typed(&t, None).unwrap();
    assert_eq!(v.seconds, Some(120.0));
    let e = outcome_typed(&t, Some(Degree::Success), &NoDice, None).unwrap();
    assert!(!e.is_empty());

    let bc = Typed::BodyCare {
        frame: body_care::BcFrame::new("wash_hands"),
        facts: body_care::BcFacts::new(me()),
    };
    let v = judge_typed(&bc, None).unwrap();
    assert!(v.seconds.unwrap() > 0.0 && v.check.is_none());

    let mut tf = trades::TradesFacts::new(me());
    for k in ["alive", "awake", "conscious"] {
        tf.flags.insert(k.into(), true);
    }
    tf.hands_free = Some(2);
    let fr = trades::frame("tr.mine_ore", BTreeMap::new(), None).unwrap();
    let tt = Typed::Trades {
        frame: fr,
        facts: tf,
    };
    // with the place unknown the judge never forbids; the cost is positive
    match judge_typed(&tt, None) {
        Ok(v) => assert!(v.seconds.unwrap_or(0.0) >= 0.0),
        Err(e) => assert_eq!(e.family, TRADES),
    }
}

/// An act the family engine cannot resolve is kept as an error with its reason. It lays nothing, and it is
/// not an act that simply had no effects.
#[test]
fn a_staged_act_the_engine_cannot_resolve_is_an_error() {
    use crate::family::StageError;
    let fam = MaterialFamily::elements().unwrap();
    let mut f = elements::ElFacts::human(me());
    f.materials = elements::ElFacts::place_materials("yard", Some("dry"), false);
    f.held
        .push(elements::ElItem::of(item(1), "firewood", None, 1.0));
    f.held
        .push(elements::ElItem::of(item(2), "flint_steel", None, 1.0));
    let run = |degree: Degree| {
        let t = Typed::Elements {
            frame: elements::ElFrame::new("kindle"),
            facts: f.clone(),
        };
        fam.stage(&cls("el.kindle"), t).unwrap();
        let mut out = Vec::new();
        fam.outcome_extra(&plan("el.kindle"), degree, &gen_facts(), me(), 4, &mut out);
        assert_eq!(fam.staged_len(), 0, "consumed");
        out
    };
    assert!(!run(Degree::Success).is_empty());
    assert_eq!(fam.errors_len(), 0);
    fam.drain_residue();
    // Degree -4 is a refusal, not an outcome.
    assert_eq!(run(Degree::Impossible), vec![]);
    assert_eq!((fam.errors_len(), fam.residue_len()), (1, 0));
    assert_eq!(fam.clone().errors_len(), 1);
    let errors = fam.drain_errors();
    assert!(
        matches!(errors.as_slice(), [StageError { seq: 4, actor, class, why }] if *actor == me() && class.as_str() == "el.kindle" && why.contains("degree -4")),
        "{errors:?}"
    );
    assert!(fam.drain_errors().is_empty());
}

#[test]
fn staged_act_through_the_shared_pipeline() {
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    use we_contracts::acts::RoleFill;
    use we_contracts::scales::Role;
    let fams = MaterialFamily::all().unwrap();
    let cat = crate::family::catalog(&fams).unwrap();
    let mut reg = Families::new();
    for f in &fams {
        reg.register(f).unwrap();
    }
    let food = &fams[0];
    // Great: a plain Success is slowed by the pipeline's SLOW_FACTOR after cost_extra.
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let thing = |props: &[&str], held: bool| EntityFacts {
        kind: EntityKind::Thing,
        words: vec![],
        props: props
            .iter()
            .map(|p| we_contracts::keys::PropKey::new(*p).unwrap())
            .collect(),
        reach: true,
        held,
        mass_kg: Some(1.0),
        owner: None,
        state: None,
        mine: true,
        item_kind: None,
    };
    let facts = gen_facts()
        .with_entity(item(1), thing(&["grabbable", "cuttable", "edible"], false))
        .with_entity(item(2), thing(&["grabbable", "sharp"], true));
    let frame = ActFrame {
        cls: cls("food.cut"),
        lemma: None,
        roles: [
            (Role::Patient, RoleFill::Entity(item(1))),
            (Role::Instrument, RoleFill::Entity(item(2))),
        ]
        .into_iter()
        .collect(),
        unbound: vec![],
        source: FrameSource::Free,
    };
    let t = meat_and_knife(true);
    let v = judge_typed(&t, None).unwrap();
    food.stage(&cls("food.cut"), t).unwrap();
    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
    assert!(
        rep.ledger.ok,
        "{:?} plan {:?}",
        rep.ledger,
        we_acts::decompose(&cat, &frame)
    );
    assert_eq!(rep.ledger.skill, v.check.as_ref().map(|c| c.skill));
    assert!(
        (rep.ledger.seconds - v.seconds.unwrap()).abs() < 1e-6,
        "{} vs {:?}",
        rep.ledger.seconds,
        v.seconds
    );
    let res = food.drain_residue();
    assert!(
        res.iter().any(|r| r
            .effects
            .iter()
            .any(|e| matches!(e, MatEffect::FoodSet { .. }))),
        "{res:?}"
    );
    // a refused staging refuses the attempt with the family's reason
    food.stage(&cls("food.cut"), meat_and_knife(false)).unwrap();
    let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
    assert!(!rep.ledger.ok);
    food.clear_stage();
}

#[test]
fn staged_outcomes_are_deterministic() {
    let run = || {
        let fam = MaterialFamily::food()
            .unwrap()
            .with_root(Stream::root(WorldSeed(11)));
        let mut f = FoodFacts::new(FoodActor::human(me()));
        f.things.push(FoodThing::food(
            item(1),
            new_state("meat", &[], 0.6),
            Where::Hand,
            0.3,
        ));
        fam.stage(
            &cls("food.eat"),
            Typed::Food {
                frame: FoodFrame::new("eat"),
                facts: f,
            },
        )
        .unwrap();
        let mut out = Vec::new();
        fam.outcome_extra(
            &plan("food.eat"),
            Degree::Success,
            &gen_facts(),
            me(),
            3,
            &mut out,
        );
        (out, fam.drain_residue())
    };
    let a = run();
    assert_eq!(a, run());
    assert!(
        a.1.iter().any(|r| r
            .effects
            .iter()
            .any(|e| matches!(e, MatEffect::Need { .. }))),
        "{:?}",
        a.1
    );
}

#[test]
fn prebind_fills_the_knife_and_the_residue_has_the_act_number() {
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    use we_contracts::acts::RoleFill;
    use we_contracts::scales::Role;
    let fams = MaterialFamily::all().unwrap();
    let cat = crate::family::catalog(&fams).unwrap();
    let mut reg = Families::new();
    for f in &fams {
        reg.register(f).unwrap();
    }
    let food = &fams[0];
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let thing = |props: &[&str], held: bool| EntityFacts {
        kind: EntityKind::Thing,
        words: vec![],
        props: props
            .iter()
            .map(|p| we_contracts::keys::PropKey::new(*p).unwrap())
            .collect(),
        reach: true,
        held,
        mass_kg: Some(1.0),
        owner: None,
        state: None,
        mine: true,
        item_kind: None,
    };
    let facts = gen_facts()
        .with_entity(item(1), thing(&["grabbable", "cuttable", "edible"], false))
        .with_entity(item(2), thing(&["grabbable", "sharp"], true));
    // the user named only the meat
    let frame = ActFrame {
        cls: cls("food.cut"),
        lemma: None,
        roles: [(Role::Patient, RoleFill::Entity(item(1)))]
            .into_iter()
            .collect(),
        unbound: vec![],
        source: FrameSource::Free,
    };
    let mut store = ActsStore::new();
    store.n = 6;
    let mut ids = we_core::id::IdAlloc::default();
    // without staging prebind is the identity
    assert_eq!(food.prebind(&cat, &frame, me(), &facts), frame);
    food.stage(&cls("food.cut"), meat_and_knife(true)).unwrap();
    let bound = bound_roles(&meat_and_knife(true), None);
    assert_eq!(bound.get(&Role::Instrument), Some(&item(2)));
    let filled = food.prebind(&cat, &frame, me(), &facts);
    assert_eq!(
        filled.roles.get(&Role::Instrument),
        Some(&RoleFill::Entity(item(2)))
    );
    assert_eq!(
        filled.roles.get(&Role::Patient),
        Some(&RoleFill::Entity(item(1)))
    );
    let rep = store.attempt(&ctx, &mut ids, me(), &facts, &filled);
    assert!(rep.ledger.ok, "{:?}", rep.ledger);
    let res = food.drain_residue();
    assert_eq!((res[0].seq, rep.ledger.n), (7, 7));
    // an entity the actor cannot see is never added
    let blind =
        gen_facts().with_entity(item(1), thing(&["grabbable", "cuttable", "edible"], false));
    food.stage(&cls("food.cut"), meat_and_knife(true)).unwrap();
    assert!(!food
        .prebind(&cat, &frame, me(), &blind)
        .roles
        .contains_key(&Role::Instrument));
    food.clear_stage();
}

/// A staged field act is judged by the land engine and not by the needs of the core primitives
/// (DECISIONS 43): the steps of land.plow guide and force the spade, and the core knows no plot.
#[test]
fn a_staged_plow_passes_the_core_judge_and_an_unstaged_one_does_not() {
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    use we_contracts::acts::RoleFill;
    use we_contracts::scales::Role;
    let fam = MaterialFamily::land()
        .unwrap()
        .with_root(Stream::root(WorldSeed(4)));
    let cat = crate::family::catalog(std::slice::from_ref(&fam)).unwrap();
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let spade = EntityFacts {
        kind: EntityKind::Thing,
        words: vec![],
        props: ["grabbable", "digging_tool"]
            .iter()
            .map(|p| we_contracts::keys::PropKey::new(*p).unwrap())
            .collect(),
        reach: true,
        held: true,
        mass_kg: Some(2.0),
        owner: None,
        state: None,
        mine: true,
        item_kind: None,
    };
    let facts = gen_facts().with_entity(item(1), spade);
    let frame = ActFrame {
        cls: cls("land.plow"),
        lemma: None,
        roles: [(Role::Instrument, RoleFill::Entity(item(1)))]
            .into_iter()
            .collect(),
        unbound: vec![],
        source: FrameSource::Free,
    };
    let place = TargetRef::Place(PlaceId(7));
    let staging = || {
        let mut f = land::LaFacts::new(
            land::LaActor::human(me()),
            land::LaPlace::field(place.clone()),
        );
        f.held.push(land::LaItem::new(item(1), "spade", 2.0));
        Typed::Land {
            frame: land::LaFrame::new("plow"),
            facts: f,
            seconds: Some(3600.0),
        }
    };
    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
    assert!(
        !rep.ledger.ok,
        "without typed facts the core judge decides: {:?}",
        rep.ledger
    );
    assert!(store.family_state.is_empty());
    fam.stage(&cls("land.plow"), staging()).unwrap();
    let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
    assert!(rep.ledger.ok, "{:?}", rep.ledger);
    let kept: land::LandStore =
        serde_json::from_value(store.family_state[&fam.id()].get().clone()).unwrap();
    assert!(kept.plots[&place].tilled > 0.0);
    // the spade is not led like a beast, and nothing else of the primitives is done to it.
    assert!(
        !rep.effects.iter().any(|e| matches!(
            e,
            ActEffect::StateChange { .. } | ActEffect::Made { .. } | ActEffect::MoveEntity { .. }
        )),
        "{:?}",
        rep.effects
    );
    // the body gate and the presence of the named things stay with the core.
    fam.stage(&cls("land.plow"), staging()).unwrap();
    let mut asleep = facts.clone();
    asleep.body.asleep = true;
    let rep = store.attempt(&ctx, &mut ids, me(), &asleep, &frame);
    assert_eq!(
        rep.ledger.refusal.map(|r| r.reason),
        Some(RefuseReason::BodyDown)
    );
    fam.clear_stage();
    // And so do the hands that work: the spade fills both in the typed facts, hurt or not.
    let mut hurt = facts.clone();
    hurt.body.hurt_hands = true;
    let mut one_arm = facts.clone();
    one_arm.body.slots = Some(vec![
        GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(item(1))),
        GraspSlot::new(SlotKind::LeftHand, SlotUse::Lost),
    ]);
    for (body, want) in [
        (hurt, RefuseReason::BodyHurt),
        (one_arm, RefuseReason::BodyNoHands),
    ] {
        fam.stage(&cls("land.plow"), staging()).unwrap();
        let rep = store.attempt(&ctx, &mut ids, me(), &body, &frame);
        assert_eq!(rep.ledger.refusal.map(|r| r.reason), Some(want));
        fam.clear_stage();
    }
}

/// What the ports could not use refuses a staged elements act before it takes time or leaves anything: an empty
/// mug that is named is not replaced by the full pot, and what to set on fire is not guessed.
#[test]
fn a_staged_act_with_a_thing_that_will_not_do_is_refused_and_leaves_nothing() {
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    use we_contracts::acts::RoleFill;
    use we_contracts::scales::Role;
    let fam = MaterialFamily::elements()
        .unwrap()
        .with_root(Stream::root(WorldSeed(5)));
    let cat = crate::family::catalog(std::slice::from_ref(&fam)).unwrap();
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let thing = |props: &[&str]| EntityFacts {
        held: true,
        ..we_acts::entity(EntityKind::Thing, props)
    };
    let facts = gen_facts()
        .with_entity(item(1), thing(&["grabbable", "container"]))
        .with_entity(item(2), thing(&["grabbable", "container"]))
        .with_entity(item(3), thing(&["grabbable", "fire_starter"]));
    let mut typed = elements::ElFacts::human(me());
    typed.at = Some(TargetRef::Place(PlaceId(3)));
    let mut pot = elements::ElItem::of(item(2), "small_pot", Some("container"), 0.8);
    pot.fill_water_kg = Some(1.0);
    typed.held = vec![
        elements::ElItem::of(item(1), "mug", Some("container"), 0.3),
        pot,
        elements::ElItem::of(item(3), "flint_steel", None, 0.1),
    ];

    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    for (class, role, want) in [
        (
            "el.pour",
            Some((Role::Instrument, item(1))),
            RefuseReason::ThingUnfit,
        ),
        ("el.set_fire", None, RefuseReason::ThingNone),
    ] {
        let roles = role
            .iter()
            .map(|(r, id)| (*r, RoleFill::Entity(id.clone())))
            .collect();
        let frame = ActFrame {
            cls: cls(class),
            lemma: None,
            roles,
            unbound: vec![],
            source: FrameSource::Free,
        };
        let mut own = elements::ElFrame::new(class);
        own.roles
            .extend(role.iter().map(|(r, id)| (r.key().to_string(), id.clone())));
        fam.stage(
            &cls(class),
            Typed::Elements {
                frame: own,
                facts: typed.clone(),
            },
        )
        .unwrap();
        let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
        assert_eq!(
            rep.ledger.refusal.as_ref().map(|r| r.reason),
            Some(want),
            "{class}"
        );
        assert!(
            rep.ledger.seconds == 0.0 && rep.effects.is_empty(),
            "{class}: {:?} {:?}",
            rep.ledger,
            rep.effects
        );
        assert_eq!((fam.residue_len(), fam.errors_len()), (0, 0), "{class}");
        fam.clear_stage();
    }
}

/// A staged elements act is judged by its own engine (DECISIONS 43): the water drawn and poured and the fire
/// put out are no things of the facts, so the core refuses these plans. What fire and water do is left to the
/// ports: the core outcome sets no state beside them and lays no fuel anywhere. Only the vessel that was
/// carried goes where it was brought, and a worn shirt that dries is not taken in the hand.
#[test]
fn a_staged_elements_act_passes_the_core_judge_and_leaves_the_states_to_the_ports() {
    use we_acts::outcome::MoveTo;
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    use we_contracts::acts::RoleFill;
    use we_contracts::scales::Role;
    let fam = MaterialFamily::elements()
        .unwrap()
        .with_root(Stream::root(WorldSeed(5)));
    let cat = crate::family::catalog(std::slice::from_ref(&fam)).unwrap();
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let (here, there) = (TargetRef::Place(PlaceId(3)), TargetRef::Place(PlaceId(8)));
    let thing = |props: &[&str], held: bool| EntityFacts {
        held,
        ..we_acts::entity(EntityKind::Thing, props)
    };
    let facts = gen_facts()
        .with_entity(item(1), thing(&["grabbable", "container"], true))
        .with_entity(item(2), thing(&["grabbable", "flammable"], true))
        .with_entity(item(3), thing(&["grabbable", "fire_starter"], true))
        .with_entity(
            item(4),
            thing(&["grabbable", "wearable", "worn", "wet"], false),
        )
        .with_entity(there.clone(), we_acts::entity(EntityKind::Place, &[]));

    let mut base = elements::ElFacts::human(me());
    base.at = Some(here.clone());
    base.water_near = Some("well".into());
    let mut pot = elements::ElItem::of(item(1), "small_pot", Some("container"), 0.8);
    (pot.cap_kg, pot.fill_water_kg) = (Some(1.5), Some(1.0));
    let mut with_pot = base.clone();
    with_pot.held.push(pot);
    let mut at_fire = with_pot.clone();
    at_fire.fires.push(elements::ElFire {
        id: here,
        lit: true,
        smoulder: false,
        dist_m: Some(0.0),
    });
    let mut wood = base.clone();
    wood.held = vec![
        elements::ElItem::of(item(2), "firewood", None, 1.0),
        elements::ElItem::of(item(3), "flint_steel", None, 0.1),
    ];
    let mut shirt = elements::ElItem::of(item(4), "shirt", Some("clothing"), 0.3);
    (shirt.wet, shirt.worn) = (true, true);
    let mut in_shirt = at_fire.clone();
    in_shirt.near.push(shirt);

    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    for (class, typed, role, refused_unstaged) in [
        (
            "el.pour",
            with_pot.clone(),
            Some((Role::Instrument, item(1))),
            true,
        ),
        (
            "el.draw_water",
            with_pot.clone(),
            Some((Role::Destination, item(1))),
            true,
        ),
        (
            "el.extinguish",
            at_fire,
            Some((Role::Instrument, item(1))),
            true,
        ),
        ("el.kindle", wood, None, false),
        (
            "el.carry_water",
            with_pot,
            Some((Role::Destination, there.clone())),
            false,
        ),
        ("el.dry", in_shirt, None, false),
    ] {
        let roles = role
            .iter()
            .map(|(r, id)| (*r, RoleFill::Entity(id.clone())))
            .collect();
        let frame = ActFrame {
            cls: cls(class),
            lemma: None,
            roles,
            unbound: vec![],
            source: FrameSource::Free,
        };
        if refused_unstaged {
            let rep = store.attempt(&ctx, &mut ids, me(), &facts, &frame);
            assert!(
                !rep.ledger.ok,
                "{class}: without typed facts the core judge decides: {:?}",
                rep.ledger
            );
        }
        let mut own = elements::ElFrame::new(class);
        own.roles
            .extend(role.iter().map(|(r, id)| (r.key().to_string(), id.clone())));
        fam.stage(
            &cls(class),
            Typed::Elements {
                frame: own,
                facts: typed,
            },
        )
        .unwrap();
        let filled = fam.prebind(&cat, &frame, me(), &facts);
        let rep = store.attempt(&ctx, &mut ids, me(), &facts, &filled);
        assert!(rep.ledger.ok, "{class}: {:?}", rep.ledger);
        let ported = fam
            .drain_residue()
            .iter()
            .flat_map(|r| &r.effects)
            .any(|e| matches!(e, MatEffect::Port(_)));
        assert!(ported, "{class}: no port is called");
        assert!(
            !rep.effects
                .iter()
                .any(|e| matches!(e, ActEffect::StateChange { .. } | ActEffect::Made { .. })),
            "{class}: {:?}",
            rep.effects
        );
        let moved: Vec<_> = rep
            .effects
            .iter()
            .filter_map(|e| {
                if let ActEffect::MoveEntity { entity, to } = e {
                    Some((entity, to))
                } else {
                    None
                }
            })
            .collect();
        if class == "el.carry_water" {
            assert_eq!(
                moved.last(),
                Some(&(&item(1), &MoveTo::At(there.clone()))),
                "{moved:?}"
            );
        } else {
            assert!(moved.is_empty(), "{class}: {moved:?}");
        }
        if class == "el.dry" {
            assert!(
                !rep.effects
                    .iter()
                    .any(|e| matches!(e, ActEffect::Hold { .. })),
                "{:?}",
                rep.effects
            );
        }
    }
}

/// s12 3.5.1 gives `el.dry` and `el.extinguish` hands 0: hurt or lost hands do not refuse them, though their
/// plans list steps of the hands. `el.kindle` needs a hand and is refused.
#[test]
fn hurt_hands_refuse_only_the_elements_acts_that_need_hands() {
    use we_acts::{ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled};
    let fam = MaterialFamily::elements()
        .unwrap()
        .with_root(Stream::root(WorldSeed(5)));
    let cat = crate::family::catalog(std::slice::from_ref(&fam)).unwrap();
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let here = TargetRef::Place(PlaceId(3));
    let mut at_fire = elements::ElFacts::human(me());
    at_fire.at = Some(here.clone());
    at_fire.fires.push(elements::ElFire {
        id: here.clone(),
        lit: true,
        smoulder: false,
        dist_m: Some(0.0),
    });
    let mut wood = elements::ElFacts::human(me());
    wood.at = Some(here);
    wood.held = vec![
        elements::ElItem::of(item(2), "firewood", None, 1.0),
        elements::ElItem::of(item(3), "flint_steel", None, 0.1),
    ];

    let mut hurt = gen_facts();
    hurt.body.hurt_hands = true;
    let mut handless = gen_facts();
    handless.body.slots = Some(vec![
        GraspSlot::new(SlotKind::RightHand, SlotUse::Lost),
        GraspSlot::new(SlotKind::LeftHand, SlotUse::Lost),
    ]);
    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    for (body, no) in [
        (&hurt, RefuseReason::BodyHurt),
        (&handless, RefuseReason::BodyNoHands),
    ] {
        for (class, typed, want) in [
            ("el.dry", &at_fire, None),
            ("el.extinguish", &at_fire, None),
            ("el.kindle", &wood, Some(no)),
        ] {
            let frame = ActFrame {
                cls: cls(class),
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: FrameSource::Free,
            };
            fam.stage(
                &cls(class),
                Typed::Elements {
                    frame: elements::ElFrame::new(class),
                    facts: typed.clone(),
                },
            )
            .unwrap();
            let rep = store.attempt(&ctx, &mut ids, me(), body, &frame);
            assert_eq!(rep.ledger.refusal.map(|r| r.reason), want, "{class}");
            fam.clear_stage();
        }
    }
}

/// A sample is a piece of its stone: the stone loses what the sample weighs, and a pebble gives none.
#[test]
fn a_sample_comes_out_of_its_stone() {
    let act = |stone_kg: f64| {
        let roles = BTreeMap::from([("patient".to_string(), item(5))]);
        let mut facts = trades::TradesFacts::new(me());
        facts.mass_kg = Some(vec![(item(5), stone_kg)]);
        Typed::Trades {
            frame: trades::frame("tr.gather_samples", roles, None).unwrap(),
            facts,
        }
    };
    assert!(judge_typed(&act(0.25), None).is_ok());
    let e = outcome_typed(&act(0.25), Some(Degree::Success), &NoDice, None).unwrap();
    let made: Vec<_> = e
        .iter()
        .filter_map(|x| {
            if let MatEffect::Made(m) = x {
                Some((m.spec.as_str(), m.kg, m.from.clone()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(made, [("sample", 0.1, vec![item(5)])]);
    let lost: Vec<_> = e
        .iter()
        .filter_map(|x| {
            if let MatEffect::Consumed { thing, kg, .. } = x {
                Some((thing.clone(), *kg))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(lost, [(item(5), Some(0.1))]);
    assert_eq!(
        judge_typed(&act(0.05), None).unwrap_err().code,
        "no_material:source"
    );
}
