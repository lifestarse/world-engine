//! Tests of the family build and its hooks: registration, lowering, traces, wounds, costs, refusals and land steps.

use super::*;
use we_acts::Families;

#[test]
fn all_six_register_and_load_without_duplicates() {
    let fams = MaterialFamily::all().unwrap();
    let mut reg = Families::new();
    for f in &fams {
        reg.register(f).unwrap();
    }
    let cat = catalog(&fams).unwrap();
    let total: usize = fams.iter().map(|f| f.classes().len()).sum();
    assert!(total > 300, "{total}");
    for f in &fams {
        for c in f.classes() {
            assert!(cat.class(&c.id).is_some(), "{} missing", c.id);
        }
    }
}

#[test]
fn lower_all_routes_made_and_perceived() {
    use we_contracts::actions::TargetRef;
    use we_core::id::{ActorId, ItemId, PersonId};
    let me = ActorId::Person(PersonId(1));
    let mut m = MadeThing::new("bread", 0.5);
    m.at = Some(TargetRef::Place(PlaceId(4)));
    m.from = vec![TargetRef::Item(ItemId(9))];
    let effs = vec![
        MatEffect::Time {
            who: me,
            seconds: 60.0,
        },
        MatEffect::Made(m.clone()),
        MatEffect::Made(MadeThing::new("crumbs", 0.01)),
        MatEffect::Perceived {
            who: me,
            channel: Sense::Smell,
            tag: "burnt".into(),
            thing: None,
        },
        // What is perceived of a thing is kept with the thing by the world.
        MatEffect::Perceived {
            who: me,
            channel: Sense::Smell,
            tag: "spoiled".into(),
            thing: Some(TargetRef::Item(ItemId(9))),
        },
        MatEffect::Need {
            who: TargetRef::Actor(me),
            need: NeedKind::Kcal,
            delta: -10.0,
        },
    ];
    let l = lower_all(&effs, 7, me);
    assert!(matches!(l.act[0], ActEffect::Time { .. }));
    assert!(
        matches!(&l.act[1], ActEffect::Learn { about: we_acts::outcome::KnowRef::Topic(t), .. } if t == "smell:burnt")
    );
    // A made thing goes one way, with its mass and food state; the need is not lowerable.
    assert_eq!(l.rest[0], MatEffect::Made(m));
    assert_eq!(l.rest.len(), 4);
    assert!(
        matches!(&l.rest[2], MatEffect::Perceived { tag, thing: Some(_), .. } if tag == "spoiled"),
        "{:?}",
        l.rest
    );
    assert_eq!(l.act.len(), 2);
    assert_eq!(lower_all(&effs, 7, me), l);
}

fn person(n: u64) -> we_core::id::ActorId {
    we_core::id::ActorId::Person(we_core::id::PersonId(n))
}

fn cook_family() -> (MaterialFamily, Plan) {
    let fam = MaterialFamily::food().unwrap();
    let cls = we_contracts::keys::ClassId::new("food.cut").unwrap();
    let m = fam.meta.get(&cls).unwrap();
    assert!(
        m.injury.is_some() && !m.traces.is_empty(),
        "food.cut must have traces and an injury"
    );
    let plan = Plan {
        frame: we_contracts::acts::ActFrame {
            cls,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: we_contracts::scales::FrameSource::Free,
        },
        steps: vec![],
    };
    (fam, plan)
}

#[test]
fn generic_traces_name_the_actor_without_a_myself_entity() {
    // ACTS-2: world-style facts carry no Myself entity and the core outcome may be empty.
    let (fam, plan) = cook_family();
    let facts = we_acts::human_facts();
    let mut out = Vec::new();
    fam.outcome_extra(&plan, Degree::Great, &facts, person(7), 1, &mut out);
    let traces: Vec<_> = out
        .iter()
        .filter_map(|e| {
            if let ActEffect::Trace { by, .. } = e {
                Some(*by)
            } else {
                None
            }
        })
        .collect();
    assert!(!traces.is_empty(), "{out:?}");
    assert!(traces.iter().all(|b| *b == person(7)), "{out:?}");
    // REQ-TRACEKEY: each generic trace carries the class's exact key.
    let laid: Vec<_> = out
        .iter()
        .filter_map(|e| {
            if let ActEffect::Trace { key, kind, .. } = e {
                Some((key.as_str(), *kind))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(laid, [("offcuts", TraceKind::Shavings)], "{out:?}");
}

/// (key, channel, life) of the traces a class leaves on the generic path.
fn generic_traces(fam: &MaterialFamily, cls: &str) -> Vec<(String, Channel, Option<Span>)> {
    let cls = ClassId::new(cls).unwrap();
    assert!(fam.meta(&cls).is_some(), "{cls}");
    let plan = Plan {
        frame: we_contracts::acts::ActFrame {
            cls,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: we_contracts::scales::FrameSource::Free,
        },
        steps: vec![],
    };
    let mut out = Vec::new();
    fam.outcome_extra(
        &plan,
        Degree::Success,
        &we_acts::human_facts(),
        person(7),
        1,
        &mut out,
    );
    out.into_iter()
        .filter_map(|e| {
            if let ActEffect::Trace {
                key, channel, life, ..
            } = e
            {
                Some((key.as_str().to_string(), channel, life))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn generic_traces_keep_the_sense_and_lifetime_of_their_table() {
    let t = |k: &str, c: Channel, h: i64| (k.to_string(), c, Some(Span::hours(h)));
    let el = MaterialFamily::elements().unwrap();
    assert_eq!(
        generic_traces(&el, "el.boil"),
        [(
            "steam_smell".to_string(),
            Channel::Smell,
            Some(Span(900_000))
        )]
    );
    assert_eq!(
        generic_traces(&el, "el.dig_ditch"),
        [
            t("ditch", Channel::Sight, 8760),
            t("spoil_heap", Channel::Sight, 2160),
            t("footprints", Channel::Sight, 24)
        ]
    );
    let land = MaterialFamily::land().unwrap();
    assert_eq!(
        generic_traces(&land, "land.plow"),
        [
            t("furrow", Channel::Sight, 2000),
            t("prints_man", Channel::Sight, 36)
        ]
    );
    // The coarse kinds of these two are Blood and Debris, but the table says they are smelled.
    assert_eq!(
        generic_traces(&land, "land.butcher"),
        [
            t("blood", Channel::Smell, 72),
            t("offal", Channel::Smell, 96)
        ]
    );
    let food = MaterialFamily::food().unwrap();
    assert_eq!(
        generic_traces(&food, "food.vomit"),
        [t("vomit", Channel::Smell, 48)]
    );
    assert_eq!(
        generic_traces(&food, "food.cut"),
        [t("offcuts", Channel::Sight, 48)]
    );
    assert_eq!(
        generic_traces(&MaterialFamily::craft().unwrap(), "craft.saw"),
        [t("sawdust", Channel::Sight, 24)]
    );
    // These two tables give the lifetime as a word ("hours" = 6 h, "weeks" = 336 h).
    let body_care = MaterialFamily::body_care().unwrap();
    assert_eq!(
        generic_traces(&body_care, "body_care.launder"),
        [
            t("wet_patch", Channel::Sight, 6),
            t("dirty_water", Channel::Sight, 6),
            t("soap_smell", Channel::Smell, 6)
        ]
    );
    let trades = MaterialFamily::trades().unwrap();
    assert_eq!(
        generic_traces(&trades, "tr.blast_rock"),
        [
            t("rock_chips", Channel::Sight, 336),
            t("blast_smoke", Channel::Smell, 6)
        ]
    );
}

#[test]
fn a_bad_trace_row_fails_the_family_build() {
    assert!(ClassTrace::new("offcuts", "see", 1.0).is_ok());
    assert!(ClassTrace::new("Bad Key", "see", 1.0).is_err());
    assert!(ClassTrace::new("offcuts", "taste", 1.0).is_err());
    assert_eq!(
        ClassTrace::new("offcuts", "see", f64::INFINITY)
            .unwrap()
            .life,
        None
    );
    let table: BTreeMap<String, f64> = [("offcuts".to_string(), 2.0)].into();
    let known = "offcuts".to_string();
    let unknown = "peelings".to_string();
    assert_eq!(
        class_traces([&known], &table, |h| ("sight", *h)).unwrap(),
        [ClassTrace::new("offcuts", "sight", 2.0).unwrap()]
    );
    assert!(class_traces([&known, &unknown], &table, |h| ("sight", *h)).is_err());
}

#[test]
fn a_bad_trace_of_a_lesser_grade_fails_the_elements_build() {
    // burnt_smell is left by no full grade, so the generic path never lays it.
    let good = crate::elements::data();
    assert!(good.classes.values().all(|c| !c
        .traces
        .get("full")
        .is_some_and(|ts| ts.iter().any(|t| t == "burnt_smell"))));
    assert!(MaterialFamily::elements_of(good).is_ok());
    let mut d = good.clone();
    d.world.traces.get_mut("burnt_smell").unwrap().sense = "smel".into();
    let e = MaterialFamily::elements_of(&d).unwrap_err();
    assert!(
        e.contains("trace burnt_smell: unknown sense \"smel\""),
        "{e}"
    );
    d.world.traces.remove("burnt_smell");
    let e = MaterialFamily::elements_of(&d).unwrap_err();
    assert!(
        e.contains("trace burnt_smell: not in the family's trace table"),
        "{e}"
    );
}

#[test]
fn a_food_trace_row_without_a_sense_is_refused() {
    // s12 3.1 TraceDef: the sense is required, a missing one is not taken as "seen".
    use crate::food::data::{FoodData, CLASSES_JSON, FOODS_JSON, SPOIL_JSON, TOOLS_JSON};
    let mut classes: serde_json::Value = serde_json::from_str(CLASSES_JSON).unwrap();
    assert!(FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).is_ok());
    assert!(classes["traces"]["stew_smell"]
        .as_object_mut()
        .unwrap()
        .remove("sense")
        .is_some());
    let err =
        FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).unwrap_err();
    assert!(err.contains("sense"), "{err}");
}

#[test]
fn the_manual_factor_slows_only_classes_that_use_hands() {
    // s06 3.23: clumsy hands (panic, cold) slow hand work, not running from a fire.
    let secs = |fam: &MaterialFamily, cls: &str, manual: f64| {
        let cls = ClassId::new(cls).unwrap();
        let hands = fam.meta(&cls).unwrap().hands;
        let plan = Plan {
            frame: we_contracts::acts::ActFrame {
                cls,
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: we_contracts::scales::FrameSource::Free,
            },
            steps: vec![],
        };
        let mut facts = we_acts::human_facts();
        facts.body.manual = manual;
        (hands, fam.cost_extra(&plan, &facts, 1.0))
    };
    let el = MaterialFamily::elements().unwrap();
    let land = MaterialFamily::land().unwrap();
    for (fam, cls, want) in [(&el, "el.flee_fire", 60.0), (&land, "land.herd", 3600.0)] {
        assert_eq!(secs(fam, cls, 1.0), (0, want), "{cls}");
        assert_eq!(secs(fam, cls, 3.0), (0, want), "{cls}");
    }
    // land.milk: two hands, a job of 8 minutes.
    assert_eq!(secs(&land, "land.milk", 1.0), (2, 480.0));
    assert_eq!(secs(&land, "land.milk", 3.0), (2, 1440.0));
}

#[test]
fn a_core_wound_on_the_patient_does_not_make_the_patient_the_actor() {
    // spec-acts ACTS-2: the core wound names its victim; the family lays its traces for the actor.
    let (fam, plan) = cook_family();
    let facts = we_acts::human_facts();
    let wound = ActEffect::Wound {
        who: person(9),
        by: person(7),
        n: 3,
        kind: ActWound::Cut,
        site: WoundSite::Body,
        severity: Severity::Minor,
    };
    let mut out = vec![wound.clone()];
    fam.outcome_extra(&plan, Degree::Great, &facts, person(7), 3, &mut out);
    let traces: Vec<_> = out
        .iter()
        .filter_map(|e| {
            if let ActEffect::Trace { by, .. } = e {
                Some(*by)
            } else {
                None
            }
        })
        .collect();
    assert!(
        !traces.is_empty() && traces.iter().all(|b| *b == person(7)),
        "{out:?}"
    );
    // On a fumble the patient's wound stands and no second wound is laid on anyone.
    let mut out = vec![wound.clone()];
    fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 3, &mut out);
    assert_eq!(
        out.iter()
            .filter(|e| matches!(e, ActEffect::Wound { .. }))
            .count(),
        1,
        "{out:?}"
    );
    assert_eq!(out[0], wound);
}

#[test]
fn generic_mishap_wound_hits_the_actor_with_the_act_number() {
    let (fam, plan) = cook_family();
    let facts = we_acts::human_facts();
    let (kind, site) = fam.meta(&plan.frame.cls).unwrap().injury.unwrap();
    let wound = ActEffect::Wound {
        who: person(7),
        by: person(7),
        n: 12,
        kind,
        site,
        severity: Severity::Minor,
    };
    // No core effect and no Myself entity: the wound is still the actor's, under the number of his act.
    let mut out = Vec::new();
    fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 12, &mut out);
    assert_eq!(out, vec![wound.clone()]);
    // A core effect that is no wound does not stand in for it.
    let key = we_acts::MadeKey { n: 12, k: 0 };
    let made = ActEffect::Made {
        key,
        kind: we_contracts::keys::SpecKey::new("offcuts").unwrap(),
        from: vec![],
        by: person(7),
        at: None,
    };
    let mut out = vec![made.clone()];
    fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 12, &mut out);
    assert_eq!(out, vec![made, wound]);
}

/// A roller that counts its rolls and gives the degree set last.
struct Counted {
    degree: std::cell::Cell<Degree>,
    rolls: std::cell::Cell<u32>,
}
impl we_acts::SkillPort for Counted {
    fn roll(&self, _: &we_acts::RollSpec) -> we_acts::Rolled {
        self.rolls.set(self.rolls.get() + 1);
        we_acts::Rolled::Degree(self.degree.get())
    }
}

const FIELD: we_contracts::actions::TargetRef = we_contracts::actions::TargetRef::Place(PlaceId(7));

/// A staged land act of person 7 on the field on a day, with one thing in his hand.
fn field_act(class: &str, held: Option<crate::land::LaItem>, day: i64) -> Typed {
    use crate::land::{LaActor, LaFacts, LaFrame, LaPlace};
    let mut facts = LaFacts::new(LaActor::human(person(7)), LaPlace::field(FIELD));
    facts.held.extend(held);
    // Grain is the seed of wheat here.
    let wheat = crate::land::data::Crop::given("wheat").unwrap();
    for i in facts.held.iter_mut().filter(|i| i.spec == wheat.good) {
        i.crop = Some("wheat".into());
    }
    facts.crops.insert("wheat".into(), wheat);
    facts.day = day;
    Typed::Land {
        frame: LaFrame::new(class),
        facts,
        seconds: Some(3600.0),
    }
}

/// Two steps of one field work through the act pipeline, the second with a roller that would give a
/// failure. The thing 'spec' is in the hand and named in 'role'. Returns the two reports, the land store
/// after each and the number of rolls.
fn two_steps(
    class: &str,
    spec: &str,
    kg: f64,
    role: Role,
    tilled: f64,
) -> (Vec<(we_acts::AttemptReport, crate::land::LandStore)>, u32) {
    use we_acts::{ActsStore, AttemptCtx};
    use we_contracts::actions::TargetRef;
    use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
    use we_contracts::scales::{EntityKind, FrameSource};
    let fam = MaterialFamily::land().unwrap();
    let cat = catalog(std::slice::from_ref(&fam)).unwrap();
    let mut reg = Families::new();
    reg.register(&fam).unwrap();
    let thing = TargetRef::Item(we_core::id::ItemId(1));
    let facts = we_acts::human_facts().with_entity(
        thing.clone(),
        EntityFacts {
            held: true,
            ..we_acts::entity(EntityKind::Thing, &["grabbable"])
        },
    );
    let cls = ClassId::new(format!("land.{class}")).unwrap();
    let frame = ActFrame {
        cls: cls.clone(),
        lemma: None,
        roles: [(role, RoleFill::Entity(thing.clone()))]
            .into_iter()
            .collect(),
        unbound: vec![],
        source: FrameSource::Free,
    };
    let roller = Counted {
        degree: std::cell::Cell::new(Degree::Great),
        rolls: std::cell::Cell::new(0),
    };
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        now: we_core::time::Instant::at_minute(10),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let mut store = ActsStore::new();
    fam.with_land(|l| l.plot(&FIELD).tilled = tilled);
    store.family_state.insert(fam.id(), fam.state().unwrap());
    let mut ids = we_core::id::IdAlloc::default();
    let mut steps = Vec::new();
    for degree in [Degree::Great, Degree::from_value(-2).unwrap()] {
        roller.degree.set(degree);
        fam.stage(
            &cls,
            field_act(
                class,
                Some(crate::land::LaItem::new(thing.clone(), spec, kg)),
                0,
            ),
        )
        .unwrap();
        let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
        assert!(rep.ledger.ok, "{class}: {:?}", rep.ledger);
        steps.push((
            rep,
            serde_json::from_value(store.family_state[&fam.id()].get().clone()).unwrap(),
        ));
    }
    (steps, roller.rolls.get())
}

/// The release of a land plan comes after the whole job (s12 3.6.2 run_step drops nothing): the spade and
/// the rest of the seed stay in the hand for the next step.
#[test]
fn a_land_step_leaves_the_tool_and_the_seed_in_the_hand() {
    for (class, spec, kg, role, tilled) in [
        ("plow", "spade", 2.0, Role::Instrument, 0.0),
        ("sow", "grain", 50.0, Role::Material, 1.0),
    ] {
        for (rep, _) in two_steps(class, spec, kg, role, tilled).0 {
            assert!(
                !rep.effects
                    .iter()
                    .any(|e| matches!(e, ActEffect::Drop { .. })),
                "{class}: {:?}",
                rep.effects
            );
        }
    }
}

/// s12 3.6.2 run_step: the check is rolled once per work. The next step of the same work makes no roll and
/// reports the degree the land engine works with.
#[test]
fn a_continued_land_work_keeps_its_degree() {
    let (steps, rolls) = two_steps("plow", "spade", 2.0, Role::Instrument, 0.0);
    assert_eq!(rolls, 1);
    let tilled: Vec<f64> = steps.iter().map(|(_, l)| l.plots[&FIELD].tilled).collect();
    assert!(
        tilled[0] > 0.0 && (tilled[1] - 2.0 * tilled[0]).abs() < 1e-9,
        "{tilled:?}"
    );
    for (rep, land) in &steps {
        assert!(rep.observation.done, "{:?}", rep.observation);
        assert_eq!(rep.ledger.degree, Some(Degree::Great));
        assert_eq!(land.procs[&person(7)].degree, Some(Degree::Great.value()));
    }
}

/// The first act that writes to the land store dates it, so a gap right after it is caught up in full; an
/// act that wrote nothing leaves the store empty.
#[test]
fn the_first_land_act_dates_the_store() {
    let fam = MaterialFamily::land().unwrap();
    let cls = ClassId::new("land.plow").unwrap();
    let plan = Plan {
        frame: we_contracts::acts::ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: we_contracts::scales::FrameSource::Free,
        },
        steps: vec![],
    };
    let plow = |class: &str, held: Option<crate::land::LaItem>| {
        fam.stage(&cls, field_act(class, held, 5)).unwrap();
        fam.outcome_extra(
            &plan,
            Degree::Great,
            &we_acts::human_facts(),
            person(7),
            1,
            &mut Vec::new(),
        );
    };
    // Nothing to reap: the engine refuses.
    plow("reap", None);
    assert!(fam.land_is_empty(), "{:?}", fam.land_store());
    plow(
        "plow",
        Some(crate::land::LaItem::new(
            we_contracts::actions::TargetRef::Item(we_core::id::ItemId(1)),
            "spade",
            2.0,
        )),
    );
    assert_eq!(fam.land_store().last_day, Some(5));
    let weather = |_: &we_contracts::actions::TargetRef, _: i64, snow: we_acts::SnowPack| {
        Some(crate::land::DayWeather {
            t_c: 15.0,
            rain_mm: 1.0,
            snow,
            sun_mj_m2: 15.0,
            sky_mj_m2: -4.0,
            density: BTreeMap::new(),
        })
    };
    assert_eq!(fam.daily_to(105, &weather, 2520.0, 24.0), 100);
    assert_eq!(fam.land_store().last_day, Some(105));
}

#[test]
fn generic_cut_through_the_pipeline_names_the_actor() {
    use we_acts::{ActsStore, AttemptCtx, FixedRoller, Rolled};
    use we_contracts::actions::TargetRef;
    use we_contracts::acts::{EntityFacts, RoleFill};
    use we_contracts::scales::{EntityKind, Role};
    let fams = MaterialFamily::all().unwrap();
    let cat = catalog(&fams).unwrap();
    let mut reg = Families::new();
    for f in &fams {
        reg.register(f).unwrap();
    }
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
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
    let meat = TargetRef::Item(we_core::id::ItemId(1));
    let knife = TargetRef::Item(we_core::id::ItemId(2));
    let mut facts = we_acts::human_facts()
        .with_entity(
            meat.clone(),
            thing(&["grabbable", "cuttable", "edible"], false),
        )
        .with_entity(knife.clone(), thing(&["grabbable", "sharp"], true));
    facts.place.id = Some(PlaceId(3));
    let frame = we_contracts::acts::ActFrame {
        cls: we_contracts::keys::ClassId::new("food.cut").unwrap(),
        lemma: None,
        roles: [
            (Role::Patient, RoleFill::Entity(meat)),
            (Role::Instrument, RoleFill::Entity(knife)),
        ]
        .into_iter()
        .collect(),
        unbound: vec![],
        source: we_contracts::scales::FrameSource::Free,
    };
    let mut store = ActsStore::new();
    let mut ids = we_core::id::IdAlloc::default();
    let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
    assert!(
        rep.ledger.ok,
        "{:?} plan {:?}",
        rep.ledger,
        we_acts::decompose(&cat, &frame)
    );
    let by: Vec<_> = rep
        .effects
        .iter()
        .filter_map(|e| {
            if let ActEffect::Trace { by, .. } = e {
                Some(*by)
            } else {
                None
            }
        })
        .collect();
    assert!(!by.is_empty(), "{:?}", rep.effects);
    assert!(by.iter().all(|b| *b == person(7)), "{:?}", rep.effects);
    // REQ-TRACEKEY: the exact key reaches both the typed and the contract effects.
    assert!(
        rep.effects
            .iter()
            .any(|e| matches!(e, ActEffect::Trace { key, .. } if key.as_str() == "offcuts")),
        "{:?}",
        rep.effects
    );
    assert!(rep.contract.iter().any(|e| matches!(e, we_contracts::effect::Effect::Trace { key, .. } if key.as_str() == "offcuts")), "{:?}", rep.contract);
    // It lies there for the 48 h of the family's trace table, no longer.
    let lies = |h: i64| {
        store
            .traces_at(PlaceId(3), ctx.now + Span::hours(h), None)
            .iter()
            .any(|(t, _)| t.key.as_str() == "offcuts")
    };
    assert!(lies(0) && lies(47));
    assert!(!lies(48));
    // s11 3.9: the cut ends with a release, a step without a risk, so the wound of a bad slip is the
    // family's own; he feels it all the same.
    let slip = FixedRoller(Rolled::Degree(Degree::Fumble));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &reg,
        now: we_core::time::Instant::at_minute(20),
        step_s: None,
        roller: &slip,
        observers: &[],
    };
    let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
    assert!(
        rep.effects
            .iter()
            .any(|e| matches!(e, ActEffect::Wound { who, .. } if *who == person(7))),
        "{:?}",
        rep.effects
    );
    assert_eq!(rep.observation.feel, we_contracts::scales::Feel::Hurt);
}

/// s11 PY-BUG-4 and PY-BUG-10 on the real data classes: a name that resolved to nothing is refused
/// as not seen, whether a step reads its role or not.
#[test]
fn an_unresolved_name_is_not_seen() {
    use we_contracts::actions::TargetRef;
    use we_contracts::acts::{ActFrame, RoleFill, Unbound};
    use we_contracts::scales::{EntityKind, FrameSource};
    let fams = MaterialFamily::all().unwrap();
    let cat = catalog(&fams).unwrap();
    let food = TargetRef::Item(we_core::id::ItemId(1));
    let facts = we_acts::human_facts().with_entity(
        food.clone(),
        we_acts::entity(
            EntityKind::Thing,
            &["grabbable", "cuttable", "deformable", "edible"],
        ),
    );
    let plan = |cls: &str, unbound: Vec<Unbound>| {
        let roles = [(Role::Patient, RoleFill::Entity(food.clone()))]
            .into_iter()
            .collect();
        we_acts::decompose(
            &cat,
            &ActFrame {
                cls: ClassId::new(cls).unwrap(),
                lemma: None,
                roles,
                unbound,
                source: FrameSource::Free,
            },
        )
        .unwrap()
    };
    let ghost = || vec![Unbound::role(Role::Instrument, "ghost")];

    // food.cut grasps its instrument first: grasp(patient=instrument).
    for (unbound, reason) in [
        (ghost(), RefuseReason::ThingNotSeen),
        (vec![], RefuseReason::ThingNone),
    ] {
        let r = we_acts::judge(&cat, &plan("food.cut", unbound), &facts);
        assert_eq!((r.reason, r.failed_step), (Some(reason), Some(0)), "{r:?}");
    }

    // No step of food.knead reads the instrument, so the core lets it through and the family refuses.
    let family = MaterialFamily::food().unwrap();
    let judged = |unbound: Vec<Unbound>| {
        let plan = plan("food.knead", unbound);
        let core = we_acts::judge(&cat, &plan, &facts);
        assert!(core.ok, "{core:?}");
        let r = family.judge_extra(&plan, &facts, &core).unwrap();
        (r.ok, r.reason, r.role)
    };
    assert_eq!(
        judged(ghost()),
        (
            false,
            Some(RefuseReason::ThingNotSeen),
            Some(Role::Instrument)
        )
    );
    // A text role names no thing.
    assert_eq!(
        judged(vec![Unbound::role(Role::Topic, "ghost")]),
        (true, None, None)
    );
    assert_eq!(judged(vec![]), (true, None, None));
}

#[test]
fn lowering_and_trace_kinds() {
    use we_contracts::actions::TargetRef;
    use we_core::id::{ActorId, PersonId};
    let me = ActorId::Person(PersonId(1));
    let t = MatEffect::Trace {
        place: Some(TargetRef::Place(PlaceId(2))),
        kind: "ash".into(),
        sense: Sense::Sight,
        fade_h: 2.0,
        by: me,
    };
    assert!(matches!(
        lower(&t, 0, person(1)),
        Some(ActEffect::Trace {
            kind: TraceKind::Ash,
            place: Some(PlaceId(2)),
            ..
        })
    ));
    // REQ-TRACEKEY: the exact family key survives next to the coarse kind.
    let t = MatEffect::Trace {
        place: Some(TargetRef::Place(PlaceId(2))),
        kind: "prints_man".into(),
        sense: Sense::Sight,
        fade_h: 2.0,
        by: me,
    };
    assert!(
        matches!(lower(&t, 0, person(1)), Some(ActEffect::Trace { kind: TraceKind::Footprint, key, .. }) if key.as_str() == "prints_man")
    );
    // The family's own sense wins over the coarse kind: vomit (Other) is smelled, steam (Smell) is seen.
    let t = MatEffect::Trace {
        place: None,
        kind: "vomit".into(),
        sense: Sense::Smell,
        fade_h: 48.0,
        by: me,
    };
    assert!(matches!(
        lower(&t, 0, person(1)),
        Some(ActEffect::Trace {
            kind: TraceKind::Other,
            channel: Channel::Smell,
            ..
        })
    ));
    let t = MatEffect::Trace {
        place: None,
        kind: "steam".into(),
        sense: Sense::Sight,
        fade_h: 0.25,
        by: me,
    };
    assert!(matches!(
        lower(&t, 0, person(1)),
        Some(ActEffect::Trace {
            kind: TraceKind::Smell,
            channel: Channel::Sight,
            ..
        })
    ));
    // A key that is no TraceKey is not lowered (it stays residue for the world).
    let t = MatEffect::Trace {
        place: Some(TargetRef::Place(PlaceId(2))),
        kind: "Bad Key".into(),
        sense: Sense::Sight,
        fade_h: 2.0,
        by: me,
    };
    assert!(lower(&t, 0, person(1)).is_none());
    let w = MatEffect::Wound {
        who: TargetRef::Actor(me),
        kind: "burn".into(),
        part: "hand".into(),
        sev: 1,
        cause: "x".into(),
    };
    assert!(matches!(
        lower(&w, 1, person(1)),
        Some(ActEffect::Wound {
            kind: ActWound::Burn,
            site: WoundSite::Hand,
            ..
        })
    ));
    assert_eq!(trace_kind("prints_man"), TraceKind::Footprint);
    assert_eq!(trace_kind("sawdust"), TraceKind::Shavings);
}

fn symbolic(who: we_core::id::ActorId, what: &str, key: &str, delta: &str) -> MatEffect {
    MatEffect::Symbolic {
        who: Some(EntityId::Actor(who)),
        role: "actor".into(),
        what: what.into(),
        key: key.into(),
        delta: delta.into(),
    }
}

/// A mishap row of the tables is a wound of the body; a treatment and an old wound that gets worse are not.
#[test]
fn a_mishap_row_is_a_wound() {
    let low =
        |key: &str, delta: &str| lower(&symbolic(person(2), "wound", key, delta), 4, person(1));
    let wound = |kind, site| {
        Some(ActEffect::Wound {
            who: person(2),
            by: person(1),
            n: 4,
            kind,
            site,
            severity: Severity::Minor,
        })
    };
    assert_eq!(
        low("hand", "burn_small"),
        wound(ActWound::Burn, WoundSite::Hand)
    );
    assert_eq!(low("hand", "prick"), wound(ActWound::Cut, WoundSite::Hand));
    assert_eq!(
        low("skin", "cut_small"),
        wound(ActWound::Cut, WoundSite::Body)
    );
    assert_eq!(
        low("body", "bruise"),
        wound(ActWound::Bruise, WoundSite::Body)
    );
    assert_eq!(
        low("chest", "rib_crack"),
        wound(ActWound::Bruise, WoundSite::Body)
    );
    for other in ["dressed", "worsen", "treated"] {
        assert_eq!(low("wound", other), None, "{other}");
    }
}

#[test]
fn sitting_lying_and_standing_are_postures_and_turning_is_none() {
    let low = |delta: &str| {
        lower(
            &symbolic(person(2), "state", "body.posture", delta),
            4,
            person(1),
        )
    };
    for (delta, to) in [
        ("set:sit", Posture::Sit),
        ("set:lie", Posture::LieDown),
        ("set:stand", Posture::Stand),
    ] {
        assert_eq!(
            low(delta),
            Some(ActEffect::Posture {
                who: person(2),
                to: Some(to)
            }),
            "{delta}"
        );
    }
    assert_eq!(low("set:turned"), None);
}

/// Runs a class of body care or trades staged with the facts of person 7.
fn staged_effects(fam: &MaterialFamily, cls: &str, typed: Typed, degree: Degree) -> Vec<ActEffect> {
    let mut out = Vec::new();
    let cls = ClassId::new(cls).unwrap();
    fam.stage(&cls, typed).unwrap();
    let plan = Plan {
        frame: we_contracts::acts::ActFrame {
            cls,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: we_contracts::scales::FrameSource::Free,
        },
        steps: vec![],
    };
    fam.outcome_extra(
        &plan,
        degree,
        &we_acts::human_facts(),
        person(7),
        3,
        &mut out,
    );
    assert_eq!(fam.errors_len(), 0, "{:?}", fam.drain_errors());
    out
}

/// One mishap is one wound: the row of the table makes it.
#[test]
fn a_fumbled_climb_hurts_once() {
    let fam = MaterialFamily::trades().unwrap();
    let climb = || {
        let facts = crate::trades::TradesFacts::new(person(7));
        Typed::Trades {
            frame: crate::trades::frame("tr.climb_work", BTreeMap::new(), None).unwrap(),
            facts,
        }
    };
    let wounds = |out: &[ActEffect]| {
        out.iter()
            .filter(|e| matches!(e, ActEffect::Wound { who, .. } if *who == person(7)))
            .count()
    };
    let bare = staged_effects(&fam, "tr.climb_work", climb(), Degree::Fumble);
    assert_eq!(wounds(&bare), 1, "{bare:?}");
    let up = staged_effects(&fam, "tr.climb_work", climb(), Degree::Great);
    assert_eq!(wounds(&up), 0, "{up:?}");
}

/// One deed against one victim is one offence of a kind, and who took a man's thing did not damage it as well. What is used up
/// of another's is a theft, also when the engine did not say so.
#[test]
fn one_deed_is_one_offence_for_each_victim() {
    let thing = |n: u64| EntityId::Item(we_core::id::ItemId(n));
    let q = |key: &str, victim: u64, n: u64| {
        MatEffect::Qual(
            SocialQual::new(QualKind::Law, key, person(7))
                .victim(Some(EntityId::Actor(person(victim))))
                .thing(Some(thing(n))),
        )
    };
    let gone = |n: u64| MatEffect::Consumed {
        thing: thing(n),
        kg: None,
        count: None,
    };
    let mut facts = we_acts::human_facts();
    for (n, owner) in [(5, Some(person(2))), (6, Some(person(7))), (8, None)] {
        let mut e = we_acts::entity(we_contracts::scales::EntityKind::Thing, &[]);
        (e.owner, e.mine) = (owner, owner == Some(person(7)));
        facts.entities.insert(thing(n), e);
    }
    let told = |rows: Vec<MatEffect>, facts: &Facts| {
        let mut rows = rows;
        one_deed(&mut rows, facts, person(7));
        let mut out = Vec::new();
        each_row(&rows, &mut |e| {
            if let MatEffect::Qual(q) = e {
                out.push((q.offence.unwrap(), q.victim.clone(), q.thing.clone()));
            }
        });
        out
    };
    let of = |kind, victim: u64, n: u64| {
        let victim = Some(EntityId::Actor(person(victim)));
        (kind, victim, Some(thing(n)))
    };
    use OffenceKind::{Damaged, Stole};
    assert_eq!(
        told(vec![q("use", 2, 5), q("use", 2, 6)], &facts),
        [of(Damaged, 2, 5)]
    );
    assert_eq!(
        told(
            vec![q("use", 2, 5), q("stole", 2, 6), q("stole", 2, 7)],
            &facts
        ),
        [of(Stole, 2, 6)]
    );
    // A row that lands later is a row of the same deed.
    let later = MatEffect::Process {
        left_s: 60.0,
        attend: false,
        then: vec![q("stole", 2, 6)],
    };
    assert_eq!(
        told(vec![q("use", 3, 5), q("use", 2, 5), later], &facts),
        [of(Damaged, 3, 5), of(Stole, 2, 6)]
    );
    // Used up: another's, his own, nobody's; the engine has told it already; the owner agreed.
    let all = || vec![gone(5), gone(6), gone(8)];
    assert_eq!(told(all(), &facts), [of(Stole, 2, 5)]);
    let mut said = all();
    said.push(q("stole", 2, 5));
    assert_eq!(told(said, &facts), [of(Stole, 2, 5)]);
    facts.consent.insert(person(2));
    assert!(told(all(), &facts).is_empty());
}

/// Who has an act on the stage of its engine leaves nothing of it to the core.
#[test]
fn the_engine_owns_what_comes_of_a_staged_act() {
    use crate::craft::{CraftActor, CraftFacts, CraftFrame, CraftThing};
    let thing = |n: u64| EntityId::Item(we_core::id::ItemId(n));
    let mut facts = CraftFacts::new(CraftActor::human(person(7)));
    let mut stick = CraftThing::of(thing(2), "stick", 1.0);
    stick.owner = Some(person(2));
    facts.things = vec![CraftThing::of(thing(1), "knife", 0.15).held(), stick];
    let frame = CraftFrame::class("cut").on(thing(2));
    let fam = MaterialFamily::craft().unwrap();
    let cls = ClassId::new("craft.cut").unwrap();
    let plan = Plan {
        frame: we_contracts::acts::ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: we_contracts::scales::FrameSource::Free,
        },
        steps: vec![],
    };
    assert!(!fam.owns_outcome(&plan, person(7)));
    fam.stage(&cls, Typed::Craft { frame, facts }).unwrap();
    assert!(fam.owns_outcome(&plan, person(7)));
    assert!(!fam.owns_outcome(&plan, person(8)));
    let bare = we_acts::human_facts();
    let r = fam.judge_extra(&plan, &bare, &ActRuling::allow()).unwrap();
    assert!(r.ok && r.quals.is_empty(), "{r:?}");
    fam.outcome_extra(&plan, Degree::Success, &bare, person(7), 3, &mut Vec::new());
    let rows = fam.drain_residue().remove(0).effects;
    let offences = rows.iter().filter(|e| {
        matches!(e, MatEffect::Qual(q) if q.offence.is_some() && q.victim == Some(EntityId::Actor(person(2))))
    });
    assert_eq!(offences.count(), 1, "{rows:?}");
}
