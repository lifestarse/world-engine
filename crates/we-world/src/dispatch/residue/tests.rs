//! Tests of how the family effects of an act reach body, mind, items, food and fires, at once or late, and which become gaps.

use super::*;
use crate::config::EngineConfig;
use we_acts_material::body_care;
use we_acts_material::common::{NoDice, Piece};
use we_acts_material::food::{self, FoodActor, FoodFacts, FoodFrame, FoodThing, Foodstuff, Where};
use we_contracts::genesis::GenesisSpec;
use we_contracts::items::ItemAt;
use we_contracts::scales::{PersonSlot, Role};
use we_core::id::WorldSeed;
use we_core::record::MemStore;

fn bare(seed: u64) -> (Engine<MemStore>, PersonId) {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    crate::dispatch::tests::tell_laws(&mut e);
    let who = e.info().head.unwrap();
    (e, who)
}

/// A loaf in the hand of `who`.
fn loaf(e: &mut Engine<MemStore>, who: PersonId) -> ItemId {
    let me = ActorId::Person(who);
    let at = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let id = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("bread").unwrap(),
        0.8,
        ItemSize::Small,
        at,
        Some(me),
    );
    crate::dispatch::tests::with_matter(e, id);
    id
}

/// A food of the world as the food engine reads it.
fn food_now(e: &Engine<MemStore>, id: ItemId) -> Foodstuff {
    e.food_of(e.st.items.get(id).unwrap()).unwrap()
}

/// The same loaf, burnt.
fn burnt(e: &Engine<MemStore>, id: ItemId) -> Foodstuff {
    let mut fs = food_now(e, id);
    fs.lump.marks.insert("burnt".into());
    fs
}

/// A row of notes on a thing.
fn mark(id: ItemId, add: &[&str], remove: &[&str]) -> MatEffect {
    let words = |v: &[&str]| v.iter().map(|m| m.to_string()).collect();
    MatEffect::Matter {
        thing: TargetRef::Item(id),
        op: MatterOp::Mark {
            add: words(add),
            remove: words(remove),
        },
    }
}

/// Routes the family effects of one act of `who` and applies the rows, as `settle_act` does.
fn apply(e: &mut Engine<MemStore>, who: PersonId, class: &str, effects: Vec<MatEffect>) {
    let now = e.st.now;
    let r = Residue {
        seq: 1,
        actor: ActorId::Person(who),
        class: ClassId::new(class).unwrap(),
        effects,
    };
    e.route_residues(&[r], now);
}

/// The rows the body-care table gives a full success of `class`.
fn care_rows(class: &str, who: PersonId, patient: Option<PersonId>) -> Vec<MatEffect> {
    let roles: BTreeMap<String, TargetRef> = patient
        .map(|p| ("patient".to_string(), TargetRef::Actor(ActorId::Person(p))))
        .into_iter()
        .collect();
    let c = &body_care::data().classes[format!("body_care.{class}").as_str()];
    body_care::effects_of(&c.fx["full"], &roles, ActorId::Person(who))
}

/// Pleasure and arousal now.
fn mood(e: &Engine<MemStore>, who: PersonId) -> (i16, i16) {
    let mind = &e.st.people.get(who).unwrap().mind;
    let temper = we_mind::mind::mood::temper(&mind.nature);
    mind.mood_at(temper, e.st.now.minute().0, &e.or.mind.mood)
}

/// Kind and other party of every memory, oldest first.
fn memories(e: &Engine<MemStore>, who: PersonId) -> Vec<(String, Option<PersonId>)> {
    e.st.people
        .get(who)
        .unwrap()
        .mind
        .events
        .iter()
        .map(|m| (m.kind.as_str().to_string(), m.who))
        .collect()
}

fn gaps(e: &Engine<MemStore>) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str().starts_with("world.acts.residue"))
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

/// s12 3.1.5: vomiting is mood -10, eating burnt food mood -5. The rows are the food engine's
/// own; each lowers the pleasure of the person by its delta and is remembered under the name
/// of the act (s07 3.3).
#[test]
fn the_moods_of_the_food_engine_reach_the_mind() {
    let (mut e, who) = bare(94);
    let me = ActorId::Person(who);
    let of = loaf(&mut e, who);
    let bread = TargetRef::Item(of);
    let mut facts = FoodFacts::new(FoodActor::human(me));
    facts.things.push(FoodThing::food(
        bread.clone(),
        burnt(&e, of),
        Where::Hand,
        0.8,
    ));
    for (frame, want) in [
        (FoodFrame::new("vomit"), -10_i16),
        (FoodFrame::new("eat").with(Role::Patient, bread), -5),
    ] {
        let v = food::judge(&frame, &facts).unwrap();
        let moods: Vec<MatEffect> = food::outcome(&v, None, &facts, &NoDice)
            .effects
            .into_iter()
            .filter(|x| matches!(x, MatEffect::Mood { .. }))
            .collect();
        assert_eq!(moods.len(), 1, "{}", frame.class);
        let ((p0, a0), mut known) = (mood(&e, who), memories(&e, who));
        let class = format!("food.{}", frame.class);
        apply(&mut e, who, &class, moods);
        assert!(gaps(&e).is_empty(), "{class}: {:?}", e.st.gaps);
        assert_eq!(mood(&e, who), (p0 + want, a0), "{class}");
        known.push((class, None));
        assert_eq!(memories(&e, who), known);
    }
}

/// The mood steps of the body-care table move the mind like those of play/art/faith, also when
/// they waited for the end of a long act, and both sides remember the act and each other. A
/// step with no decided size stays a gap.
#[test]
fn the_mood_steps_of_body_care_reach_the_mind() {
    let (mut e, who) = bare(97);
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let step = i16::try_from(fx_mood("p", "improve").unwrap().1).unwrap();
    let (mut mine, mut theirs) = (memories(&e, who), memories(&e, other));
    let ((p0, a0), (q0, b0)) = (mood(&e, who), mood(&e, other));

    let then = care_rows("rest", who, None);
    apply(
        &mut e,
        who,
        "body_care.rest",
        vec![MatEffect::Process {
            left_s: 0.0,
            attend: true,
            then,
        }],
    );
    assert_eq!(
        (mood(&e, who), memories(&e, who)),
        ((p0, a0), mine.clone()),
        "still resting"
    );
    e.residue_due();
    mine.push(("body_care.rest".into(), None));
    assert_eq!(
        (mood(&e, who), memories(&e, who)),
        ((p0 + step, a0), mine.clone())
    );

    apply(
        &mut e,
        who,
        "body_care.play_with",
        care_rows("play_with", who, Some(other)),
    );
    mine.push(("body_care.play_with".into(), Some(other)));
    theirs.push(("body_care.play_with".into(), Some(who)));
    assert_eq!(
        (mood(&e, who), memories(&e, who)),
        ((p0 + 2 * step, a0), mine.clone())
    );
    assert_eq!(
        (mood(&e, other), memories(&e, other)),
        ((q0 + step, b0), theirs.clone())
    );
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

    // Soothing: the pleasure has a size, the "calm" of the arousal has none.
    apply(
        &mut e,
        who,
        "body_care.soothe",
        care_rows("soothe", who, Some(other)),
    );
    theirs.push(("body_care.soothe".into(), Some(who)));
    assert_eq!(
        (mood(&e, other), memories(&e, other)),
        ((q0 + 2 * step, b0), theirs)
    );
    assert_eq!(
        (mood(&e, who), memories(&e, who)),
        ((p0 + 2 * step, a0), mine)
    );
    assert_eq!(gaps(&e), ["body:symbolic:mood:a"]);
}

fn put(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64) -> ItemId {
    let me = ActorId::Person(who);
    let at = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let id = e.st.items.create(
        &mut e.st.ids,
        kind,
        SpecKey::new(spec).unwrap(),
        kg,
        ItemSize::Medium,
        at,
        Some(me),
    );
    crate::dispatch::tests::with_matter(e, id);
    id
}

fn details(e: &Engine<MemStore>, code: &str) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == code)
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

/// The effects the elements engine gives a full kindle of `wood` where `who` stands.
fn kindle(e: &Engine<MemStore>, who: PersonId, wood: ItemId, flint: ItemId) -> Vec<MatEffect> {
    use we_acts_material::elements::{judge, outcome, ElFacts, ElFrame, ElItem};
    let me = ActorId::Person(who);
    let mut f = ElFacts::human(me);
    f.at = e.st.whereabouts.bound_for(me).map(TargetRef::Place);
    f.materials = ElFacts::place_materials("yard", Some("dry"), false);
    f.held = vec![
        ElItem::of(TargetRef::Item(wood), "firewood", None, 2.0),
        ElItem::of(TargetRef::Item(flint), "flint_steel", None, 0.1),
    ];
    let fr = ElFrame::new("kindle");
    let ruling = judge(&fr, &f).unwrap();
    outcome(&fr, &ruling, Some(we_core::scale::Degree::Great), &f)
        .unwrap()
        .effects
}

/// REQ-ACTS-MAT-ELEM: the port calls of an elements act are served over the store of the world. The
/// fire a kindle lights uses up the wood, is saved with the world and burns out over the days.
#[test]
fn a_kindled_fire_is_kept_and_burns_out_in_the_world() {
    let (mut e, who) = bare(98);
    let place = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let (wood, flint) = (
        put(&mut e, who, ItemKind::Misc, "firewood", 2.0),
        put(&mut e, who, ItemKind::Tool, "flint_steel", 0.1),
    );
    let fx = kindle(&e, who, wood, flint);
    apply(&mut e, who, "elements.kindle", fx);
    let fire = &e.st.fires[&place];
    assert!(
        fire.lit() && (fire.fuel.kg() - 2.0).abs() < 1e-9,
        "{fire:?}"
    );
    assert!(e.st.items.get(wood).is_none(), "the wood is on the fire");
    assert!(e.st.items.get(flint).is_some());
    for code in ["world.acts.port", "world.acts.element"] {
        assert!(details(&e, code).is_empty(), "{:?}", e.st.gaps);
    }
    assert!(
        gaps(&e).iter().all(|g| !g.contains("port")),
        "{:?}",
        e.st.gaps
    );

    let kept = e.st.fires.clone();
    e.close().unwrap();
    let mut e = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(e.st.fires, kept, "the fire is in the save");
    let minute = e.now().minute().0 + 3 * we_core::time::STD_DAY_MINUTES;
    let day = minute.div_euclid(we_core::time::STD_DAY_MINUTES);
    e.acts_day(Instant::at_minute(minute), day, day - 1);
    assert!(e.st.fires.is_empty(), "burnt out: {:?}", e.st.fires);
    // An idle store leaves no trace in the save.
    assert_eq!(serde_json::to_string(&ActsExt::default()).unwrap(), "{}");
}

/// The calls of a long act run when it ends, at the place where the work was done; one that cannot
/// be done is a gap with its reason and changes nothing.
#[test]
fn a_deferred_kindle_lights_its_fire_at_its_end_and_a_failed_call_is_a_gap() {
    let (mut e, who) = bare(99);
    let place = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let (wood, flint) = (
        put(&mut e, who, ItemKind::Misc, "firewood", 2.0),
        put(&mut e, who, ItemKind::Tool, "flint_steel", 0.1),
    );
    let then = kindle(&e, who, wood, flint);
    let fan: Vec<MatEffect> = then
        .iter()
        .filter_map(|x| match x {
            MatEffect::Port(c) if c.primitive == "ignite" => {
                let fan = PortCall {
                    port: "fire.fan".into(),
                    cls: "el.fan".into(),
                    primitive: "exert_force".into(),
                    roles: BTreeMap::new(),
                    ..PortCall::clone(c)
                };
                Some(MatEffect::Port(Box::new(fan)))
            }
            _ => None,
        })
        .collect();
    assert_eq!(fan.len(), 1);
    apply(&mut e, who, "elements.fan", fan);
    assert_eq!(details(&e, "world.acts.port"), ["el.fan:fire.fan:no_fire"]);
    assert!(
        gaps(&e).is_empty(),
        "a served call that fails is one gap: {:?}",
        e.st.gaps
    );
    assert!(e.acts_ext.is_empty());
    assert_eq!(
        e.st.items.get(wood).map(|it| (it.mass_kg, it.state)),
        Some((2.0, ItemState::Whole))
    );

    apply(
        &mut e,
        who,
        "elements.kindle",
        vec![MatEffect::Process {
            left_s: 0.0,
            attend: true,
            then,
        }],
    );
    assert!(e.st.fires.is_empty(), "still at it");
    // He is somewhere else by the time it lands.
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
    let away = if place == home { street } else { home };
    assert!(crate::engine::put(&mut e.st, ActorId::Person(who), away));
    e.residue_due();
    assert_eq!(
        e.st.fires.keys().copied().collect::<Vec<_>>(),
        [place],
        "{:?}",
        e.st.gaps
    );
    assert!(e.st.fires[&place].lit());
    assert!(e.st.items.get(wood).is_none());
}

/// A chosen night is slept through: the body sleeps as long as the act takes, not the 10 min of its core step.
#[test]
fn a_chosen_sleep_lasts_as_long_as_the_act() {
    let (mut e, who) = bare(105);
    let c = e
        .attach(who, crate::control::ControlMode::External)
        .unwrap();
    let now = e.st.now.minute().0;
    let sleep = we_contracts::control::Frame {
        class: ClassId::new("body_care.sleep").unwrap(),
        roles: Default::default(),
        amount: None,
        topic: None,
        due_days: None,
    };
    let r = e.act_through(c, who, &sleep);
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert!(r.minutes >= 240, "{r:?}");
    let p = e.st.people.get(who).unwrap();
    assert!(p.body.as_ref().unwrap().asleep());
    // Lying down takes a second or two of the act.
    assert!(
        (r.minutes - (p.ext.woke - now)).abs() <= 1,
        "{} of {} min, gaps {:?}",
        p.ext.woke - now,
        r.minutes,
        e.st.gaps
    );
}

/// Hours ago he ate and drank; the minutes of both, as the body view reads them.
fn fasting(e: &mut Engine<MemStore>, who: PersonId) -> (i64, i64) {
    let then = e.st.now.minute().0 - 480;
    let ext = &mut e.st.people.get_mut(who).unwrap().ext;
    (ext.last_meal, ext.last_drink) = (then, then);
    (then, then)
}

fn fed(e: &Engine<MemStore>, who: PersonId) -> (i64, i64) {
    let ext = &e.st.people.get(who).unwrap().ext;
    (ext.last_meal, ext.last_drink)
}

/// What an act takes out of a body is no meal and no drink. The work of the land is charged by its effort,
/// so its rows are no gap; those of any other act are.
/// What is eaten and drunk still counts.
#[test]
fn a_spent_need_is_a_gap_and_no_meal() {
    let (mut e, who) = bare(104);
    let me = TargetRef::Actor(ActorId::Person(who));
    let need = |need: NeedKind, delta: f64| MatEffect::Need {
        who: me.clone(),
        need,
        delta,
    };
    let then = fasting(&mut e, who);
    apply(
        &mut e,
        who,
        "land.weed",
        vec![need(NeedKind::Kcal, -0.0), need(NeedKind::Ml, 0.0)],
    );
    assert_eq!(fed(&e, who), then);
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

    apply(
        &mut e,
        who,
        "land.plow",
        vec![need(NeedKind::Kcal, -350.0), need(NeedKind::Ml, -60.0)],
    );
    assert_eq!(fed(&e, who), then, "work is no meal");
    assert!(
        gaps(&e).is_empty(),
        "the effort charges it: {:?}",
        e.st.gaps
    );

    apply(
        &mut e,
        who,
        "tr.mine_ore",
        vec![need(NeedKind::Kcal, -350.0), need(NeedKind::Ml, -60.0)],
    );
    assert_eq!(fed(&e, who), then, "work is no meal");
    let got: BTreeSet<String> = gaps(&e).into_iter().collect();
    assert_eq!(
        got,
        BTreeSet::from([
            "body:need:kcal:spent".to_string(),
            "body:need:ml:spent".to_string()
        ])
    );

    let now = e.st.now.minute().0;
    apply(&mut e, who, "food.eat", vec![need(NeedKind::Kcal, 350.0)]);
    assert_eq!(fed(&e, who), (now, then.1));
    apply(&mut e, who, "food.drink", vec![need(NeedKind::Ml, 250.0)]);
    assert_eq!(fed(&e, who), (now, now));
}

/// Plowing staged on the land family feeds nobody, and its effort is charged to the plowman once.
#[test]
fn plowing_is_no_meal() {
    use crate::control::ControlMode;
    use we_contracts::control::Frame;
    let (mut e, who) = bare(105);
    let me = ActorId::Person(who);
    let c = e.attach(who, ControlMode::External).unwrap();
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    e.st.items.create(
        &mut e.st.ids,
        ItemKind::Tool,
        SpecKey::new("spade").unwrap(),
        2.0,
        ItemSize::Small,
        hand,
        Some(me),
    );
    let site = e.st.people.get(who).unwrap().core.site;
    let field = e.graphs[&site].keys["field"];
    assert!(crate::engine::put(&mut e.st, me, field));
    let then = fasting(&mut e, who);
    let effort = |e: &Engine<MemStore>| e.st.people.get(who).unwrap().ext.met_min;
    let before = effort(&e);
    let plow = Frame {
        class: ClassId::new("land.plow").unwrap(),
        roles: BTreeMap::new(),
        amount: None,
        topic: None,
        due_days: None,
    };
    // A bad roll is tried again.
    let done = (0..20).any(|_| e.act_through(c, who, &plow).done);
    assert!(done, "log {:?}, gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    assert_eq!(fed(&e, who), then);
    assert!(effort(&e) > before, "plowing is work: {:?}", e.st.gaps);
    assert!(
        !gaps(&e).iter().any(|g| g.ends_with(":spent")),
        "{:?}",
        e.st.gaps
    );
}

/// A made thing keeps its mass; the numbers its record has no field for are gaps, one each.
#[test]
fn the_notes_of_a_made_thing_are_gaps() {
    let (mut e, who) = bare(103);
    let mut m = MadeThing::new("sheaves", 3.0);
    m.notes = BTreeMap::from([("grain_kg".to_string(), 1.2), ("lot".to_string(), 4.0)]);
    apply(&mut e, who, "land.reap", vec![MatEffect::Made(m)]);
    let kg: Vec<f64> =
        e.st.items
            .iter()
            .filter(|i| i.spec.as_str() == "sheaves")
            .map(|i| i.mass_kg)
            .collect();
    assert_eq!(kg, [3.0], "{:?}", e.st.gaps);
    let got: BTreeSet<String> = gaps(&e).into_iter().collect();
    assert_eq!(
        got,
        BTreeSet::from([
            "made: sheaves keeps no grain_kg".to_string(),
            "made: sheaves keeps no lot".to_string()
        ])
    );
}

/// The marks of a made thing (a raw pot, fine work) have no field in its record either: each is a gap,
/// so nobody takes the plain bowl of the world for the one the potter made.
#[test]
fn the_marks_of_a_made_thing_are_gaps() {
    let (mut e, who) = bare(104);
    let mut m = MadeThing::new("raw_bowl", 0.6);
    m.tags = vec!["quality:fine".to_string(), "mark:raw".to_string()];
    apply(&mut e, who, "craft.mould", vec![MatEffect::Made(m)]);
    let kg: Vec<f64> =
        e.st.items
            .iter()
            .filter(|i| i.spec.as_str() == "raw_bowl")
            .map(|i| i.mass_kg)
            .collect();
    assert_eq!(kg, [0.6], "{:?}", e.st.gaps);
    let got: BTreeSet<String> = gaps(&e).into_iter().collect();
    assert_eq!(
        got,
        BTreeSet::from([
            "made: raw_bowl keeps no mark:raw".to_string(),
            "made: raw_bowl keeps no quality:fine".to_string()
        ])
    );
}

/// What the ports change of things and bodies lands on the records of the world.
#[test]
fn the_changes_of_the_ports_reach_things_and_bodies() {
    use super::super::elements::ElementChange;
    let (mut e, who) = bare(100);
    let me = ActorId::Person(who);
    let shirt = put(&mut e, who, ItemKind::Clothing, "shirt", 0.3);
    let torch = put(&mut e, who, ItemKind::Light, "torch", 0.8);
    let pot = put(&mut e, who, ItemKind::Container, "pot", 0.8);
    let change = |e: &mut Engine<MemStore>, changes: Vec<ElementChange>| {
        let ports = WorldPorts {
            store: Default::default(),
            fires: std::mem::take(&mut e.st.fires),
            features: std::mem::take(&mut e.link.features),
            views: BTreeMap::new(),
            minute: 0,
            changes,
        };
        let now = e.st.now;
        e.settle_elements(ports, &[], now);
    };
    let state = |e: &Engine<MemStore>, id: ItemId| e.st.items.get(id).unwrap().state;
    change(
        &mut e,
        vec![
            ElementChange::Lit {
                item: torch,
                on: true,
            },
            ElementChange::Wet {
                item: shirt,
                soak_kg: 0.2,
            },
        ],
    );
    assert_eq!(
        (state(&e, torch), state(&e, shirt)),
        (ItemState::Lit, ItemState::Wet)
    );
    assert_eq!(e.st.items.get(shirt).unwrap().soak, Some(0.2));
    // Water over a lit torch: wet, and not made whole by going out.
    change(
        &mut e,
        vec![
            ElementChange::Wet {
                item: torch,
                soak_kg: 0.1,
            },
            ElementChange::Lit {
                item: torch,
                on: false,
            },
        ],
    );
    assert_eq!(state(&e, torch), ItemState::Wet);
    assert!(
        details(&e, "world.acts.element").is_empty(),
        "{:?}",
        e.st.gaps
    );
    // Half dry: the rest of the water is on the record.
    change(
        &mut e,
        vec![ElementChange::Dried {
            item: shirt,
            kg: 0.05,
        }],
    );
    assert_eq!(state(&e, shirt), ItemState::Wet);
    assert!((e.st.items.get(shirt).unwrap().soak.unwrap() - 0.15).abs() < 1e-12);
    assert!(
        details(&e, "world.acts.element").is_empty(),
        "{:?}",
        e.st.gaps
    );
    change(
        &mut e,
        vec![ElementChange::Dried {
            item: shirt,
            kg: 0.2,
        }],
    );
    assert_eq!(state(&e, shirt), ItemState::Whole);
    assert_eq!(e.st.items.get(shirt).unwrap().soak, None);

    let clothes = |e: &Engine<MemStore>| {
        let c = &e
            .st
            .people
            .get(who)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .clothing;
        (c.water_kg, c.hold_kg)
    };
    change(
        &mut e,
        vec![ElementChange::WetBody {
            who: me,
            kg: 1000.0,
        }],
    );
    let (water, hold) = clothes(&e);
    assert_eq!(water, hold, "clothes hold no more");
    change(
        &mut e,
        vec![ElementChange::DriedBody {
            who: me,
            kg: 1000.0,
        }],
    );
    assert_eq!(clothes(&e).0, 0.0);
    change(&mut e, vec![ElementChange::SoakBody { who: me }]);
    assert_eq!(clothes(&e).0, hold);

    // The water of a vessel goes with it.
    crate::dispatch::elements::set_water(
        &mut e,
        pot,
        crate::dispatch::elements::HeldWater {
            kg: 1.0,
            temp_c: 10.0,
            boiled: false,
        },
    );
    assert!(e.set_mass(pot, 0.0));
    assert!(crate::dispatch::elements::water_of(&e, pot).is_none());
}

/// The details of the `world.acts.late` gaps.
fn late(e: &Engine<MemStore>) -> BTreeSet<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == "world.acts.late")
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

/// The rows of a long act, held until its end.
fn held(then: Vec<MatEffect>) -> Vec<MatEffect> {
    vec![MatEffect::Process {
        left_s: 0.0,
        attend: true,
        then,
    }]
}

/// Two long meals on one (burnt) loaf, both planned while it was there: the first eats it, the
/// second gets neither its energy nor its taste, and what he missed is reported.
#[test]
fn one_loaf_feeds_one_of_two_long_meals() {
    let (mut e, who) = bare(98);
    let first = e.st.people.keys().find(|p| *p != who).unwrap();
    let bread = loaf(&mut e, who);
    let id = TargetRef::Item(bread);
    for p in [first, who] {
        // Room in the stomach for a whole loaf.
        e.st.people
            .get_mut(p)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .needs
            .reserves
            .store_kcal = 0.0;
        let mut facts = FoodFacts::new(FoodActor::human(ActorId::Person(p)));
        facts.things.push(FoodThing::food(
            id.clone(),
            burnt(&e, bread),
            Where::Hand,
            0.8,
        ));
        let v = food::judge(
            &FoodFrame::new("eat").with(Role::Patient, id.clone()),
            &facts,
        )
        .unwrap();
        let meal = food::outcome(&v, None, &facts, &NoDice).effects;
        assert!(
            meal.iter().any(|x| matches!(
                x,
                MatEffect::Matter {
                    op: MatterOp::Swallow { .. },
                    ..
                }
            )),
            "{meal:?}"
        );
        apply(&mut e, p, "food.eat", held(meal));
    }
    let ate = |e: &Engine<MemStore>, p: PersonId| {
        e.st.people
            .get(p)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .needs
            .reserves
            .gut_kcal
    };
    let (ate1, ate2) = (ate(&e, first), ate(&e, who));
    let (mood2, known2) = (mood(&e, who), memories(&e, who));
    e.residue_due();
    assert!(e.st.items.get(bread).is_none());
    assert!(ate(&e, first) > ate1, "{:?}", e.st.gaps);
    assert_eq!(ate(&e, who), ate2, "fed by a loaf that is gone");
    assert_eq!((mood(&e, who), memories(&e, who)), (mood2, known2));
    let late = late(&e);
    for want in [
        format!("food.eat:matter:{}", ent_key(&id)),
        "food.eat:need".into(),
        "food.eat:mood".into(),
    ] {
        assert!(late.contains(&want), "{want}: {late:?}");
    }
}

/// Two long acts make a thing of the same flour: there is one product, and the act that finds
/// no flour does not use up its other input either.
#[test]
fn one_input_makes_one_of_two_long_products() {
    let (mut e, who) = bare(99);
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let shared = loaf(&mut e, who);
    let count = |e: &Engine<MemStore>| {
        e.st.items
            .iter()
            .filter(|i| i.spec.as_str() == "mixture")
            .count()
    };
    let before = count(&e);
    let mut own = Vec::new();
    for p in [other, who] {
        let mine = loaf(&mut e, p);
        own.push(mine);
        let mut m = MadeThing::new("mixture", 1.0);
        m.from = vec![TargetRef::Item(shared), TargetRef::Item(mine)];
        m.at =
            e.st.whereabouts
                .bound_for(ActorId::Person(who))
                .map(TargetRef::Place);
        let rows = vec![
            MatEffect::Consumed {
                thing: TargetRef::Item(shared),
                kg: None,
                count: None,
            },
            MatEffect::Consumed {
                thing: TargetRef::Item(mine),
                kg: Some(0.2),
                count: None,
            },
            MatEffect::Made(m),
        ];
        apply(&mut e, p, "craft.mix", held(rows));
    }
    e.residue_due();
    assert_eq!(count(&e), before + 1, "{:?}", e.st.gaps);
    let kg = |id: ItemId| e.st.items.get(id).unwrap().mass_kg;
    assert!((kg(own[0]) - 0.6).abs() < 1e-9, "{}", kg(own[0]));
    assert_eq!(kg(own[1]), 0.8);
    let key = |id: ItemId| ent_key(&TargetRef::Item(id));
    let want = [
        format!("craft.mix:consumed:{}", key(shared)),
        format!("craft.mix:consumed:{}", key(own[1])),
        "craft.mix:made:mixture".to_string(),
    ];
    assert_eq!(late(&e), BTreeSet::from(want));
}

/// Every held row on a thing that is gone by its due time is reported.
#[test]
fn a_held_row_on_a_thing_that_is_gone_is_a_gap() {
    let (mut e, who) = bare(100);
    let bread = loaf(&mut e, who);
    let id = TargetRef::Item(bread);
    let num = |key: &str| MatEffect::Num {
        entity: id.clone(),
        key: key.into(),
        value: 0.5,
    };
    let rows = [
        ("food.ferment", mark(bread, &["fermented"], &["fermenting"])),
        ("food.bake", num("mass_kg")),
        (
            "food.eat",
            MatEffect::Consumed {
                thing: id.clone(),
                kg: Some(0.1),
                count: None,
            },
        ),
    ];
    for (class, row) in rows {
        apply(&mut e, who, class, held(vec![row]));
    }
    e.st.remove_item(bread);
    e.residue_due();
    let key = ent_key(&id);
    let want = [
        ("food.ferment", "matter"),
        ("food.bake", "num"),
        ("food.eat", "consumed"),
    ];
    assert_eq!(
        late(&e),
        want.iter()
            .map(|(c, k)| format!("{c}:{k}:{key}"))
            .collect::<BTreeSet<_>>()
    );
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
}

/// How far a food is gone stands in its matter: neither a cut nor a note makes what is spoiled good again, and cutting loses
/// not a grain of it.
#[test]
fn rot_is_in_the_matter_and_no_act_takes_it_away() {
    use we_contracts::lump::Rot;
    let (mut e, who) = bare(101);
    let bread = loaf(&mut e, who);
    assert_eq!(food_now(&e, bread).lump.rot(), Rot::Fresh);
    crate::dispatch::tests::grow_germs(&mut e, bread, 1e-4);
    let was = food_now(&e, bread).lump;
    assert_eq!(was.rot(), Rot::Spoiled);
    let known: BTreeSet<ItemId> = e.st.items.iter().map(|it| it.id).collect();
    let slice = Piece {
        spec: "bread".into(),
        share: 0.3,
        kinds: BTreeMap::new(),
        marks: Vec::new(),
        at: None,
        owner: None,
    };
    let cut = MatEffect::Matter {
        thing: TargetRef::Item(bread),
        op: MatterOp::Cut {
            pieces: vec![slice],
            left: None,
        },
    };
    apply(
        &mut e,
        who,
        "food.cut",
        vec![cut, mark(bread, &["sliced"], &[])],
    );
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
    let new: Vec<ItemId> =
        e.st.items
            .iter()
            .map(|it| it.id)
            .filter(|id| !known.contains(id))
            .collect();
    let [slice] = new[..] else {
        panic!("one slice: {new:?}")
    };
    let (rest, slice) = (food_now(&e, bread).lump, food_now(&e, slice).lump);
    assert!(rest.has("sliced"));
    assert_eq!((rest.rot(), slice.rot()), (Rot::Spoiled, Rot::Spoiled));
    for (kind, kg) in &was.stuff {
        assert_eq!(rest.stuff[kind] + slice.stuff[kind], *kg, "{kind}");
    }
}

/// A tool in the hand of `who`.
fn tool(e: &mut Engine<MemStore>, who: PersonId, spec: &str, kg: f64) -> ItemId {
    let me = ActorId::Person(who);
    let at = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    e.st.items.create(
        &mut e.st.ids,
        ItemKind::Tool,
        SpecKey::new(spec).unwrap(),
        kg,
        ItemSize::Small,
        at,
        Some(me),
    )
}

fn state_change(id: ItemId, key: &str) -> Effect {
    Effect::EntityState {
        entity: TargetRef::Item(id),
        from: None,
        to: StateKey::new(key).unwrap(),
    }
}

fn open_state(e: &Engine<MemStore>, id: ItemId) -> Option<&str> {
    e.st.entity_states
        .get(&TargetRef::Item(id))
        .map(|k| k.as_str())
}

/// REQ-ACTS-MAT-5: a knife whetted with `craft.sharpen` has the edge of a sharp one in the craft
/// engine (s12 3.3.2: caps x1.15), whether it was plain or whetted before. The core plan of the act
/// ends with the state "moved", which must not be what is left of it.
#[test]
fn craft_sharpen_sharpens_a_plain_and_a_whetted_knife() {
    use crate::control::{ControlMode, HKey};
    use we_acts_material::Typed;
    use we_contracts::acts::{ActFrame, RoleFill};
    use we_contracts::control::{EntityRef, Frame, Handle};
    use we_core::scale::SkillId;
    for (seed, whetted) in [(105, false), (106, true)] {
        let (mut e, who) = bare(seed);
        let me = ActorId::Person(who);
        let c = e.attach(who, ControlMode::External).unwrap();
        let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.remove_item(id).unwrap();
        }
        // A practised hand; the roll may still fail.
        let now = e.st.now.minute().0;
        let mind = &mut e.st.people.get_mut(who).unwrap().mind;
        mind.set_level(SkillId::CRAFT, 90, now);
        let stone = tool(&mut e, who, "whetstone", 0.3);
        // The core step `wet` needs water: at hand, in the bag.
        let bag = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
        e.st.items.create(
            &mut e.st.ids,
            ItemKind::Misc,
            SpecKey::new("water").unwrap(),
            1.0,
            ItemSize::Small,
            bag,
            Some(me),
        );
        let edge = |e: &mut Engine<MemStore>, knife: ItemId| {
            let af = ActFrame {
                cls: ClassId::new("craft.sharpen").unwrap(),
                lemma: None,
                roles: [(Role::Patient, knife), (Role::Instrument, stone)]
                    .into_iter()
                    .map(|(r, id)| (r, RoleFill::Entity(TargetRef::Item(id))))
                    .collect(),
                unbound: Vec::new(),
                source: we_contracts::scales::FrameSource::Free,
            };
            let acts = std::sync::Arc::clone(&e.acts);
            let facts = e.act_facts(who, &acts.catalog);
            let Typed::Craft { facts, .. } =
                e.craft_typed(who, "sharpen", &af, &facts, None).unwrap()
            else {
                panic!("not a craft act")
            };
            facts
                .thing(&TargetRef::Item(knife))
                .unwrap()
                .cap("edge")
                .unwrap()
        };
        let mut tries = 0;
        let knife = loop {
            // A new knife for each try: a botched one breaks it.
            let knife = tool(&mut e, who, "knife", 0.15);
            if whetted {
                let now = e.st.now;
                assert!(
                    e.apply_one(state_change(knife, SHARPENED), now),
                    "{:?}",
                    e.st.gaps
                );
            }
            let before = if whetted { 1.15 } else { 1.0 };
            let cap = edge(&mut e, knife);
            assert!(
                (cap - before).abs() < 1e-9,
                "whetted {whetted}: cap {cap} before the act"
            );
            let s = e.sessions.get_mut(&c).unwrap();
            let frame = Frame {
                class: ClassId::new("craft.sharpen").unwrap(),
                roles: [(Role::Patient, knife), (Role::Instrument, stone)]
                    .into_iter()
                    .map(|(r, id)| (r, EntityRef::Thing(Handle(s.handle(HKey::Item(id))))))
                    .collect(),
                amount: None,
                topic: None,
                due_days: None,
            };
            let r = e.act_through(c, who, &frame);
            let log = e.st.acts.log.last().unwrap();
            assert!(log.ok && log.refusal.is_none(), "{log:?}");
            if r.done {
                break knife;
            }
            e.st.remove_item(knife).unwrap();
            tries += 1;
            assert!(
                tries < 20,
                "no whetting succeeded: {:?}",
                e.st.acts.log.last()
            );
        };
        let failed: Vec<&str> =
            e.st.gaps
                .seen()
                .map(|(k, _)| k.as_str())
                .filter(|k| {
                    [
                        "world.acts.typed",
                        "world.dispatch.effects",
                        "world.acts.residue.apply",
                    ]
                    .contains(k)
                })
                .collect();
        assert!(failed.is_empty(), "staged and applied: {:?}", e.st.gaps);
        assert_eq!(open_state(&e, knife), Some(SHARPENED), "whetted {whetted}");
        let cap = edge(&mut e, knife);
        assert!(
            (cap - 1.15).abs() < 1e-9,
            "whetted {whetted}: cap {cap} after the act"
        );
    }
}

/// The mark of a long whetting lands at its end on the state its contract left. A knife that is
/// gone by then is reported, and a mark the world has no store for changes nothing and is a gap.
#[test]
fn the_mark_of_a_long_whetting_lands_at_its_end() {
    let (mut e, who) = bare(107);
    let (knife, lost) = (
        tool(&mut e, who, "knife", 0.15),
        tool(&mut e, who, "knife", 0.15),
    );
    let mark = |id: ItemId, key: &str| MatEffect::State {
        entity: TargetRef::Item(id),
        key: key.into(),
        value: "plain".into(),
    };
    for id in [knife, lost] {
        apply(
            &mut e,
            who,
            "craft.sharpen",
            held(vec![mark(id, MARK_SHARP)]),
        );
    }
    let now = e.st.now;
    assert!(
        e.apply_one(state_change(knife, "moved"), now),
        "{:?}",
        e.st.gaps
    );
    e.st.remove_item(lost);
    e.residue_due();
    assert_eq!(open_state(&e, knife), Some(SHARPENED));
    assert_eq!(open_state(&e, lost), None);
    assert_eq!(
        late(&e),
        BTreeSet::from([format!(
            "craft.sharpen:state:{}",
            ent_key(&TargetRef::Item(lost))
        )])
    );
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);

    apply(
        &mut e,
        who,
        "craft.polish",
        vec![mark(knife, "mark:polished")],
    );
    assert_eq!(open_state(&e, knife), Some(SHARPENED));
    assert!(
        matches!(gaps(&e).as_slice(), [g] if g.ends_with(":state")),
        "{:?}",
        e.st.gaps
    );
}

/// Raw meat in the hand of `who`.
fn meat(e: &mut Engine<MemStore>, who: PersonId) -> ItemId {
    let me = ActorId::Person(who);
    let at = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let id = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("meat").unwrap(),
        0.5,
        ItemSize::Small,
        at,
        Some(me),
    );
    crate::dispatch::tests::with_matter(e, id);
    id
}

/// The passive time of every held row is over.
fn all_land(e: &mut Engine<MemStore>) {
    while let Some(due) = e.acts_ext.router.next_due() {
        e.st.now = due_instant(due);
        e.residue_due();
    }
    assert!(
        e.acts_ext.planned_kg.is_empty() && e.acts_ext.planned_dry_kg.is_empty(),
        "{:?}",
        e.acts_ext
    );
    assert!(late(e).is_empty() && gaps(e).is_empty(), "{:?}", e.st.gaps);
}

/// Meat in the cold takes no row of the act (DECISIONS.md 120, `food.chill`): nothing waits for an end that could undo what
/// somebody does to it meanwhile.
#[test]
fn chilling_plans_nothing_for_the_food() {
    let (mut e, who) = bare(104);
    let id = meat(&mut e, who);
    let mut facts = FoodFacts::new(FoodActor::human(ActorId::Person(who)));
    facts.place.cold = true;
    facts.things.push(FoodThing::food(
        TargetRef::Item(id),
        food_now(&e, id),
        Where::Hand,
        0.5,
    ));
    let frame = FoodFrame::new("chill").with(Role::Patient, TargetRef::Item(id));
    let v = food::judge(&frame, &facts).unwrap();
    let before = food_now(&e, id);
    let rows = food::outcome(&v, None, &facts, &NoDice).effects;
    apply(&mut e, who, "food.chill", rows);
    all_land(&mut e);
    assert_eq!(food_now(&e, id), before);
}

/// An act that notes something at once and something else later (fermenting, then fermented) takes the first note away again,
/// and the cut somebody made in between stays.
#[test]
fn a_later_note_of_an_act_follows_its_first() {
    for long in [false, true] {
        let (mut e, who) = bare(105);
        let id = meat(&mut e, who);
        let marks = |e: &Engine<MemStore>| food_now(e, id).lump.marks;
        let words = |v: &[&str]| -> BTreeSet<String> { v.iter().map(|m| m.to_string()).collect() };
        let after = |left_s: f64, then: Vec<MatEffect>| MatEffect::Process {
            left_s,
            attend: false,
            then,
        };
        let last = mark(id, &["fermented"], &["fermenting"]);
        let mut rows = vec![mark(id, &["fermenting"], &[]), after(600.0, vec![last])];
        if long {
            // The work itself took time too: both rows are held, one inside the other.
            rows = vec![after(60.0, rows)];
        }
        apply(&mut e, who, "food.ferment", rows);
        if long {
            assert_eq!(marks(&e), words(&[]));
            e.st.now = due_instant(e.acts_ext.router.next_due().unwrap());
            e.residue_due();
        }
        assert_eq!(marks(&e), words(&["fermenting"]), "long {long}");
        apply(&mut e, who, "food.cut", vec![mark(id, &["sliced"], &[])]);
        all_land(&mut e);
        assert_eq!(marks(&e), words(&["fermented", "sliced"]), "long {long}");
    }
}

/// A staged act its family engine cannot resolve is a gap with the reason, once.
#[test]
fn an_unresolved_staged_act_is_a_gap() {
    use we_acts::{ActFamily, Plan};
    use we_acts_material::body_care::{BcFacts, BcFrame};
    use we_acts_material::{MaterialFamily, Typed};
    let (mut e, who) = bare(102);
    let me = ActorId::Person(who);
    let fam = MaterialFamily::body_care().unwrap();
    let class = ClassId::new("body_care.wash_hands").unwrap();
    let mut facts = BcFacts::new(me);
    facts.tempo = 0.0;
    fam.stage(
        &class,
        Typed::BodyCare {
            frame: BcFrame::new("wash_hands"),
            facts,
        },
    )
    .unwrap();
    let frame = we_contracts::acts::ActFrame {
        cls: class,
        lemma: None,
        roles: BTreeMap::new(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    fam.outcome_extra(
        &Plan {
            frame,
            steps: Vec::new(),
        },
        we_core::scale::Degree::Success,
        &we_acts::human_facts(),
        me,
        1,
        &mut Vec::new(),
    );
    e.report_unresolved(&fam);
    let seen = |e: &Engine<MemStore>| -> Vec<String> {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == "world.acts.unresolved")
            .map(|(_, s)| s.unwrap_or("").to_string())
            .collect()
    };
    assert_eq!(seen(&e), ["body_care.wash_hands: tempo must be > 0"]);
    assert_eq!(fam.errors_len(), 0);
}

/// A long meal uses up its food between the moments of a scene, and the links read the scene's
/// copy of a thing: a loaf eaten up is out of the scene and of the hand there, one eaten in part
/// weighs what is left. One portion of bread is 0.8 kg.
#[test]
fn a_long_meal_in_a_scene_uses_up_the_scenes_loaf() {
    use crate::control::ControlMode;
    use we_contracts::control::{Choice, Frame, Intent};
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::time::Span;
    for (kg, left) in [(0.8, None), (3.0, Some(2.2_f64))] {
        let (mut e, who) = bare(63);
        let other =
            e.st.people
                .iter()
                .find(|(p, x)| *p != who && x.core.alive && x.body.is_some())
                .unwrap()
                .0;
        let me = ActorId::Person(who);
        let place = e.st.whereabouts.bound_for(me).unwrap();
        crate::engine::put(&mut e.st, ActorId::Person(other), place);
        // Free hands: whatever genesis put in them goes to the bag.
        let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            let it = e.st.items.get_mut(id).unwrap();
            if it.at.in_hand_of(me) {
                it.at = ItemAt::Person {
                    slot: PersonSlot::Bag,
                    holder: me,
                };
            }
        }
        let bread = loaf(&mut e, who);
        e.st.items.get_mut(bread).unwrap().mass_kg = kg;
        crate::dispatch::tests::with_matter(&mut e, bread);
        let dry0 =
            e.st.items
                .get(bread)
                .unwrap()
                .lump
                .as_ref()
                .unwrap()
                .dry_kg();
        // Room for the whole portion, 0.8 kg x 2650 kcal = 2120 kcal: an empty store holds a day of basal need, so he
        // also owes 1000 kcal.
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .needs
            .reserves
            .store_kcal = -1000.0;
        let c = e.attach(who, ControlMode::External).unwrap();
        let c_other = e.attach(other, ControlMode::External).unwrap();
        let role = |p: PersonId| CastRole {
            actor: ActorId::Person(p),
            tier: CastTier::Lead,
            side: None,
            group: None,
            at_m: None,
            face_deg: None,
        };
        let spec = SceneSpec {
            key: SceneKey::new("t.long_meal").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::minutes(1),
            cast: vec![role(who), role(other)],
            ends: vec![],
            max_moments: 90,
            beats: vec![],
        };
        let scene = e.open_scene(spec).unwrap();
        assert_eq!(
            e.run_until_decision(Span::minutes(5))
                .unwrap()
                .waiting
                .len(),
            2
        );
        // No role: the food engine takes what is in his hand.
        let eat = Frame {
            class: ClassId::new("food.eat").unwrap(),
            roles: BTreeMap::new(),
            amount: None,
            topic: None,
            due_days: None,
        };
        e.submit(c_other, Intent::wait()).unwrap();
        e.submit(
            c,
            Intent {
                choice: Choice::Free(eat),
                ..Intent::wait()
            },
        )
        .unwrap();
        assert_eq!(
            e.acts_ext.router.pending(),
            1,
            "the meal waits for its end: {:?}",
            e.st.gaps
        );
        let hand = |e: &Engine<MemStore>| {
            let s = &e.scenes[&scene].scene;
            let a = &s.actors[&me];
            (
                s.items.get(&bread).map(|x| x.mass_kg),
                a.holds(bread),
                a.free_hands(),
            )
        };
        assert_eq!(hand(&e), (Some(kg), true, 1), "still eating");

        // The meal ends with the work of eating, moment by moment, not at a minute known before.
        for _ in 0..80 {
            if e.acts_ext.router.pending() == 0 {
                break;
            }
            e.run_until_decision(Span::minutes(5)).unwrap();
            e.submit(c_other, Intent::wait()).unwrap();
            e.submit(
                c,
                Intent {
                    choice: Choice::Continue,
                    ..Intent::wait()
                },
            )
            .unwrap();
        }
        assert_eq!(e.acts_ext.router.pending(), 0, "{:?}", e.st.acts.log.last());
        let record = e.st.items.get(bread).map(|it| it.mass_kg);
        assert_eq!(record.is_some(), left.is_some(), "gaps {:?}", e.st.gaps);
        if let (Some(is), Some(want)) = (record, left) {
            // While he ate the loaf gave off some of its water to the air; of its dry matter the eaten part is gone.
            let dry =
                e.st.items
                    .get(bread)
                    .unwrap()
                    .lump
                    .as_ref()
                    .unwrap()
                    .dry_kg();
            assert!((dry - dry0 * want / kg).abs() < 1e-3, "dry {dry} of {dry0}");
            assert!(is <= want + 1e-9 && is > want - 5e-3, "left {is}");
        }
        let holds = left.is_some();
        assert_eq!(
            hand(&e),
            (record, holds, if holds { 1 } else { 2 }),
            "loaf of {kg} kg"
        );
    }
}

/// One state per thing: a note on its matter leaves the open state of an act on it ("cut"), a thing that breaks loses that state, so
/// the act rules see it broken, and food eaten whole takes it with it.
#[test]
fn broken_or_eaten_food_leaves_no_open_state() {
    let (mut e, who) = bare(95);
    let bread = loaf(&mut e, who);
    let id = TargetRef::Item(bread);
    let cut = StateKey::new("cut").unwrap();
    let seen = |e: &mut Engine<MemStore>| {
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        facts
            .entities
            .get(&TargetRef::Item(bread))
            .and_then(|x| x.state.as_ref())
            .map(|k| k.as_str().to_string())
    };
    let now = e.st.now;
    let cut_it = Effect::EntityState {
        entity: id.clone(),
        from: None,
        to: cut.clone(),
    };
    assert!(e.apply_one(cut_it.clone(), now), "{:?}", e.st.gaps);
    apply(&mut e, who, "food.cut", vec![mark(bread, &["sliced"], &[])]);
    assert_eq!(seen(&mut e).as_deref(), Some("cut"));
    let broken = Effect::ItemState {
        item: bread,
        from: None,
        to: ItemState::Broken,
    };
    assert!(e.apply_one(broken, now), "{:?}", e.st.gaps);
    assert_eq!(e.st.entity_states.get(&id), None);
    assert_eq!(seen(&mut e).as_deref(), Some("broken"));

    assert!(e.apply_one(cut_it, now), "{:?}", e.st.gaps);
    assert_eq!(e.st.entity_states.get(&id), Some(&cut));
    apply(
        &mut e,
        who,
        "food.eat",
        vec![MatEffect::Matter {
            thing: id.clone(),
            op: MatterOp::Swallow { kg: 0.8 },
        }],
    );
    assert!(e.st.items.get(bread).is_none());
    assert_eq!(e.st.entity_states.get(&id), None);
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
}

#[test]
fn care_bandage_closed_and_press_rows_reach_the_body() {
    let (mut e, who) = bare(141);
    let helper = who;
    let patient =
        e.st.people
            .keys()
            .find(|p| *p != who && e.st.people.get(*p).is_some_and(|p| p.body.is_some()))
            .expect("second person");
    let h_a = ActorId::Person(helper);
    let p_a = ActorId::Person(patient);
    let at_bag = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: h_a,
    };

    // bandaged row: wound gets Dressing, bandage item used up, and no symbolic residue gap for the row.
    let bw = we_body::types::Wound::new(
        we_checks::ids::WoundId(881),
        we_core::scale::BodyPart::LeftArm,
        we_contracts::scales::WoundKind::Cut,
        3,
        80.0,
        e.st.now,
    );
    e.st.people
        .get_mut(patient)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .add_wound(bw, &mut Vec::new());
    e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        SpecKey::new("bandage").unwrap(),
        0.1,
        ItemSize::Small,
        at_bag.clone(),
        Some(h_a),
    );
    let cloth_count = |e: &Engine<MemStore>| {
        e.st.items
            .iter()
            .filter(|it| matches!(it.spec.as_str(), "bandage" | "rag" | "cloth"))
            .count()
    };
    let cloth0 = cloth_count(&e);
    let gaps0 = gaps(&e).len();
    apply(
        &mut e,
        helper,
        "body_care.bandage",
        care_rows("bandage", helper, Some(patient)),
    );
    let w =
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == 881)
            .unwrap()
            .clone();
    assert_eq!(
        w.treated,
        we_contracts::scales::Treatment::Dressing,
        "free act bandage reached body wound"
    );
    assert!(
        w.bleed_ml_min < 80.0,
        "bleeding factor of degree applied: {}",
        w.bleed_ml_min
    );
    assert_eq!(
        cloth_count(&e),
        cloth0 - 1,
        "one bandage item in reach consumed by the bandage"
    );
    assert_eq!(
        gaps(&e).len(),
        gaps0,
        "bandaged row is not a residue gap: {:?}",
        gaps(&e)
    );

    // Second bandage on already-dressed wound gives no further bleed reduction even with cloth.
    let bid2 = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        SpecKey::new("cloth").unwrap(),
        0.2,
        ItemSize::Small,
        at_bag.clone(),
        Some(h_a),
    );
    apply(
        &mut e,
        helper,
        "body_care.bandage",
        care_rows("bandage", helper, Some(patient)),
    );
    assert_eq!(
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == 881)
            .unwrap()
            .bleed_ml_min,
        w.bleed_ml_min,
        "repeat bandaging no further gain"
    );
    assert!(
        e.st.items.get(bid2).is_some(),
        "no cloth is spent on a dressed wound"
    );

    // stitch_wound closed row -> Surgical treatment (sepsis owner reached).
    let closed_rows = care_rows("stitch_wound", helper, Some(patient));
    apply(&mut e, helper, "body_care.stitch_wound", closed_rows);
    assert_eq!(
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == 881)
            .unwrap()
            .treated,
        we_contracts::scales::Treatment::Surgical,
        "stitch_wound closed row sets Surgical"
    );

    // press_wound row (new fx row in body_care_care.json) -> press on body until its next body step.
    let pw = we_body::types::Wound::new(
        we_checks::ids::WoundId(882),
        we_core::scale::BodyPart::LeftLeg,
        we_contracts::scales::WoundKind::Cut,
        4,
        120.0,
        e.st.now,
    );
    e.st.people
        .get_mut(patient)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .add_wound(pw, &mut Vec::new());
    apply(
        &mut e,
        helper,
        "body_care.press_wound",
        care_rows("press_wound", helper, Some(patient)),
    );
    assert!(
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pressed()
            .contains(&we_checks::ids::WoundId(882)),
        "his hands lie on the wound"
    );

    // harm row torn_more -> worse bleed and treatment removed, no residue gap.
    let g_before_harm = gaps(&e).len();
    let harm = MatEffect::Symbolic {
        who: Some(TargetRef::Actor(p_a)),
        role: "patient".into(),
        what: "wound".into(),
        key: "wound".into(),
        delta: "torn_more".into(),
    };
    let b4 =
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == 882)
            .unwrap()
            .bleed_ml_min;
    apply(&mut e, helper, "body_care.stitch_wound", vec![harm]);
    let b_after =
        e.st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == 882)
            .unwrap()
            .bleed_ml_min;
    assert!(
        (b_after - b4 * CARE_HARM_BLEED_MULT).abs() < 1e-9,
        "harm row worsened bleeding: {b4} -> {b_after}"
    );
    assert_eq!(
        gaps(&e).len(),
        g_before_harm,
        "harm row is handled, not a residue gap"
    );
    let _ = (p_a, h_a);
}

#[test]
fn medicine_rows_dose_patient_and_consume_item() {
    let (mut e, who) = bare(142);
    let me = ActorId::Person(who);
    let bark = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        SpecKey::new("willow_bark").unwrap(),
        0.02,
        ItemSize::Tiny,
        ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        },
        Some(me),
    );
    let mut roles = BTreeMap::new();
    roles.insert("material".to_string(), TargetRef::Item(bark));
    roles.insert("patient".to_string(), TargetRef::Actor(me));
    let cls = &body_care::data().classes["body_care.take_medicine"];
    let mut rows = body_care::effects_of(&cls.fx["full"], &roles, me);
    // Without Consumed row passed to apply, our pre-pass emits ConsumeItem itself.
    rows.retain(|r| !matches!(r, MatEffect::Consumed { .. }));
    let g0 = gaps(&e).len();
    apply(&mut e, who, "body_care.take_medicine", rows);
    let b = e.st.people.get(who).unwrap().body.as_ref().unwrap();
    assert!(
        b.pharma
            .doses
            .iter()
            .any(|d| d.substance == "salicin" && (d.mg - 240.0).abs() < 1e-9),
        "willow_bark 240 mg dose reached Body::dose: {:?}",
        b.pharma.doses
    );
    assert!(e.st.items.get(bark).is_none(), "medicine item consumed");
    assert_eq!(gaps(&e).len(), g0, "body.dose row no longer a residue gap");

    // give_medicine doses the patient, not the giver: roles patient -> other person, material item.
    let other =
        e.st.people
            .keys()
            .find(|p| *p != who && e.st.people.get(*p).is_some_and(|p| p.body.is_some()))
            .unwrap();
    let bark2 = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        SpecKey::new("willow_bark").unwrap(),
        0.02,
        ItemSize::Tiny,
        ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        },
        Some(me),
    );
    let mut r2 = BTreeMap::new();
    r2.insert("material".into(), TargetRef::Item(bark2));
    r2.insert("patient".into(), TargetRef::Actor(ActorId::Person(other)));
    let gcls = &body_care::data().classes["body_care.give_medicine"];
    let rows2: Vec<MatEffect> = body_care::effects_of(&gcls.fx["full"], &r2, me)
        .into_iter()
        .filter(|r| matches!(r, MatEffect::Symbolic { key, .. } if key == "body.dose"))
        .collect();
    apply(&mut e, who, "body_care.give_medicine", rows2);
    assert!(
        e.st.people
            .get(other)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pharma
            .doses
            .iter()
            .any(|d| d.substance == "salicin"),
        "give_medicine dosed patient"
    );
    assert_eq!(
        e.st.people
            .get(who)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pharma
            .doses
            .len(),
        1,
        "giver dose unchanged by give_medicine (only his earlier dose)"
    );

    // Without drug/antidote at hand `body_care_typed` have refuses take_medicine with no_material (tested via BcFacts shape directly).
}
