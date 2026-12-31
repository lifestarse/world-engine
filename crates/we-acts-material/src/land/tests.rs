use super::*;
use we_contracts::actions::TargetRef;
use we_contracts::animals::{table, AnimalCard, WildStock, ALL_LANDS};
use we_core::id::{CreatureId, ItemId, PersonId, PlaceId, WorldSeed};

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn place() -> EntityId {
    TargetRef::Place(PlaceId(7))
}
fn item(n: u64, spec: &str, kg: f64) -> LaItem {
    LaItem::new(TargetRef::Item(ItemId(n)), spec, kg)
}
/// A field crop of the Earth.
fn crop(name: &str) -> data::Crop {
    data::Crop::given(name).unwrap()
}
/// Seed of it at hand, in a country where it grows.
fn seed(f: &mut LaFacts, n: u64, name: &str, kg: f64) {
    let row = crop(name);
    let mut it = item(n, &row.good, kg);
    it.crop = Some(name.into());
    f.crops.insert(name.into(), row);
    f.held.push(it);
}
/// A beast the Earth is given.
fn card(sp: &str) -> AnimalCard {
    table().given[sp]
}
/// The animals of a grassland of the Earth.
pub(super) fn earth_game() -> BTreeMap<String, WildStock> {
    [
        ("rodent", 140.0),
        ("bird", 70.0),
        ("ungulate", 4.2),
        ("predator", 0.05),
        ("fish", 400.0),
    ]
    .into_iter()
    .map(|(sp, n)| (sp.to_string(), stock(sp, n, 0.0, 1.0)))
    .collect()
}
fn cow(n: u64) -> LaCreature {
    LaCreature {
        id: TargetRef::Actor(ActorId::Creature(CreatureId(n))),
        sp: "ungulate".into(),
        card: card("ungulate"),
        kg: 400.0,
        alive: true,
        dist_m: 2.0,
        breeding: false,
        trapped: false,
        lactating: true,
        owner: None,
        game: false,
    }
}
/// The record of a tame cow with a full udder.
fn milch() -> HerdRec {
    let c = cow(5);
    let mut body = HerdBody::of(&c.sp, c.card, c.kg, 4.0, place());
    body.udder_kg = c.card.milk_kg_day(c.kg);
    HerdRec {
        tamed: true,
        tame: 1.0,
        body: Some(body),
        ..HerdRec::default()
    }
}
fn facts() -> LaFacts {
    LaFacts::new(LaActor::human(me()), LaPlace::field(place()))
}
/// The animals that died by an act: species, kg of one, how many.
fn fallen(r: &StepResult) -> Vec<(String, f64, u32)> {
    r.effects
        .iter()
        .filter_map(|e| match e {
            MatEffect::Fallen {
                species, kg, count, ..
            } => Some((species.clone(), *kg, *count)),
            _ => None,
        })
        .collect()
}
/// What a cut leaves of this thing, and the parts that came off.
fn parted(r: &StepResult, id: &EntityId) -> Option<(String, Vec<String>)> {
    r.effects.iter().find_map(|e| match e {
        MatEffect::Matter {
            thing,
            op: MatterOp::Cut { pieces, left },
        } if thing == id => Some((
            left.clone()?,
            pieces.iter().map(|p| p.spec.clone()).collect(),
        )),
        _ => None,
    })
}
fn step(fr: &LaFrame, f: &LaFacts, store: &mut LandStore, secs: f64, deg: Degree) -> StepResult {
    let mut roll = |_: &CheckSpec, _: &str| deg;
    run_step(
        fr,
        f,
        store,
        StepEnv {
            seconds: secs,
            dice: &NoDice,
            roll: &mut roll,
        },
    )
}

#[test]
fn tables_validate() {
    let d = data();
    assert_eq!(d.classes.len(), 32);
    assert!(d.validate().is_empty(), "{:?}", d.validate());
    let snare = &d.beasts.trap.kinds["snare"];
    assert!(snare.holds(&card("bird")) && !snare.holds(&card("ungulate")));
}

#[test]
fn a_bad_trace_is_refused_at_load() {
    use super::data::{LaData, CLASSES_JSON, TRACES_JSON};
    assert!(LaData::parse(CLASSES_JSON, TRACES_JSON).is_ok());
    let e = LaData::parse(
        &CLASSES_JSON.replace("\"prints_man\"", "\"prints_mna\""),
        TRACES_JSON,
    )
    .unwrap_err();
    assert!(e.contains("unknown trace prints_mna"), "{e}");
    let mut traces: serde_json::Value = serde_json::from_str(TRACES_JSON).unwrap();
    traces["kinds"]["furrow"]["sense"] = "sihgt".into();
    let e = LaData::parse(CLASSES_JSON, &traces.to_string()).unwrap_err();
    assert_eq!(e, "trace furrow: unknown sense \"sihgt\"");
}

#[test]
#[should_panic(expected = "embedded land tables are invalid: unknown trace prints_mna")]
fn an_unknown_trace_has_no_life_of_a_day() {
    tick::trace_life("prints_mna", &LaPlace::field(place()));
}

#[test]
fn plow_sow_grow_reap_thresh() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "spade", 2.0));
    let fr = LaFrame::new("plow");
    let r = step(&fr, &f, &mut store, 3600.0, Degree::Success);
    assert!(r.ruling.is_some());
    let t1 = store.plots[&place()].tilled;
    assert!(t1 > 0.0 && t1 < 0.1);
    store.plot(&place()).tilled = 0.7;
    let mut f2 = facts();
    seed(&mut f2, 2, "wheat", 50.0);
    let r = step(
        &LaFrame::new("sow"),
        &f2,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(r.refusal.is_none(), "{:?}", r.refusal);
    assert_eq!(store.plots[&place()].crop.as_deref(), Some("wheat"));
    for day in 1..200 {
        daily(
            &mut store,
            day,
            &|_, _| {
                Some(DayWeather {
                    t_c: 18.0,
                    rain_mm: 2.0,
                    snow: SnowPack::default(),
                    sun_mj_m2: 15.0,
                    sky_mj_m2: -4.0,
                    density: BTreeMap::new(),
                })
            },
            we_core::rng::Stream::root(WorldSeed(1)),
            day as f64 * 24.0,
        )
        .unwrap();
    }
    assert!(store.plots[&place()].ripe);
    let mut f3 = facts();
    f3.held.push(item(3, "sickle", 0.4));
    let r = step(
        &LaFrame::new("reap"),
        &f3,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(
        r.effects
            .iter()
            .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "sheaves")),
        "{:?}",
        r
    );
    assert_eq!(store.lots.len(), 1);
    let mut f4 = facts();
    f4.held.push(item(4, "flail", 1.8));
    f4.near.push(item(5, "sheaves", 100.0));
    let r = step(
        &LaFrame::new("thresh"),
        &f4,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "grain")));
}

#[test]
fn refusals_and_costs() {
    let store = LandStore::default();
    let f = facts();
    let e = judge(&LaFrame::new("plow"), &f, &store).unwrap_err();
    assert_eq!(e.code, "no_tool");
    assert!(e.attempted);
    let e = judge(&LaFrame::new("nonsense"), &f, &store).unwrap_err();
    assert!(!e.attempted);
    let mut f2 = facts();
    f2.held.push(item(1, "plough", 40.0));
    assert_eq!(
        judge(&LaFrame::new("plow"), &f2, &store).unwrap_err().code,
        "needs_draft"
    );
    let mut f3 = facts();
    f3.held.push(item(1, "spade", 2.0));
    f3.place.surface = Some("snow".into());
    assert_eq!(
        judge(&LaFrame::new("plow"), &f3, &store).unwrap_err().code,
        "frozen_ground"
    );
    let mut f4 = facts();
    f4.actor = LaActor::beast(
        ActorId::Creature(CreatureId(3)),
        "ungulate",
        &card("ungulate"),
        400.0,
    );
    assert_eq!(
        judge(&LaFrame::new("plow"), &f4, &store).unwrap_err().code,
        "species_cannot"
    );
}

#[test]
fn milking_tame_cow_and_owner_offence() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "milk_pail", 1.0));
    let c = cow(5);
    f.creatures.push(c.clone());
    let fr = LaFrame::new("milk").on(LaRef::Creature(c.id.clone()));
    assert_eq!(judge(&fr, &f, &store).unwrap_err().code, "not_tame");
    store.herd.insert(
        c.id.clone(),
        HerdRec {
            owner: Some(ActorId::Person(PersonId(9))),
            ..milch()
        },
    );
    let r = judge(&fr, &f, &store).unwrap();
    assert!(r.offence.as_ref().is_some_and(|q| q.key == "stole"));
    let mut milk = || {
        let res = step(&fr, &f, &mut store, 3600.0, Degree::Success);
        assert!(res.done);
        made(&res).iter().map(|m| m.kg).sum::<f64>()
    };
    // The pail is full before the udder is empty; the next one takes the rest, and then there is none.
    let udder = card("ungulate").milk_kg_day(400.0);
    let pail = item(1, "milk_pail", 1.0).cap_l().unwrap();
    let (first, second) = (milk(), milk());
    assert!(udder > pail && first == pail, "{first} of {udder}");
    assert!((first + second - udder).abs() < 1e-9, "{first} + {second}");
    assert_eq!(judge(&fr, &f, &store).unwrap_err().code, "not_lactating");
}

#[test]
fn hunt_two_rolls_then_butcher() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "bow", 1.0));
    let mut deer = cow(6);
    deer.dist_m = 20.0;
    f.creatures.push(deer.clone());
    let fr = LaFrame::new("hunt").on(LaRef::Creature(deer.id.clone()));
    let mut tags = Vec::new();
    let mut roll = |_: &CheckSpec, t: &str| {
        tags.push(t.to_string());
        Degree::Great
    };
    let r = run_step(
        &fr,
        &f,
        &mut store,
        StepEnv {
            seconds: 600.0,
            dice: &NoDice,
            roll: &mut roll,
        },
    );
    assert_eq!(tags, vec!["a".to_string(), "kill".to_string()]);
    assert!(r.done);
    assert!(store.herd[&deer.id].dead);
    let kg = 400.0;
    assert_eq!(fallen(&r), [("ungulate".to_string(), kg, 1)]);
    // The world has laid it down as a thing.
    let body = item(9, "carcass", kg);
    let mut f2 = facts();
    f2.held.push(item(2, "knife", 0.2));
    f2.near.push(body.clone());
    let mut total = 0.0;
    let mut cut = None;
    for _ in 0..30 {
        let r = step(
            &LaFrame::new("butcher").on(LaRef::Carcass(body.id.clone())),
            &f2,
            &mut store,
            3600.0,
            Degree::Success,
        );
        total += r.units;
        if r.done {
            cut = parted(&r, &body.id);
            break;
        }
        assert_eq!(
            parted(&r, &body.id),
            None,
            "nothing is parted before its time"
        );
    }
    assert!(cut.is_some(), "{total}");
    assert!((total - kg).abs() < 1.0, "{total}");
    assert!(store.cut_kg.is_empty());
}

#[test]
fn trap_daily_is_deterministic_and_carcass_fresh() {
    let run = || {
        let mut store = LandStore::default();
        store.traps.insert(
            1,
            Trap {
                kind: "snare".into(),
                place: place(),
                owner: Some(me()),
                quality: 1.0,
                day: 0,
                caught: None,
                item: None,
            },
        );
        let mut dens = BTreeMap::new();
        dens.insert("rodent".to_string(), stock("rodent", 900.0, 0.0, 1.0));
        for day in 1..30 {
            daily(
                &mut store,
                day,
                &|_, _| {
                    Some(DayWeather {
                        t_c: 10.0,
                        rain_mm: 0.0,
                        snow: SnowPack::default(),
                        sun_mj_m2: 15.0,
                        sky_mj_m2: -4.0,
                        density: dens.clone(),
                    })
                },
                we_core::rng::Stream::root(WorldSeed(42)),
                day as f64 * 24.0,
            )
            .unwrap();
        }
        store
    };
    let a = run();
    assert_eq!(a, run());
    assert!(a.traps[&1].caught.is_some());
    let mut store = a;
    let f = facts();
    let r = step(
        &LaFrame::new("check_trap").on(LaRef::Trap(1)),
        &f,
        &mut store,
        600.0,
        Degree::Success,
    );
    assert!(r.done);
    let caught = fallen(&r);
    assert_eq!((caught.len(), caught[0].0.as_str()), (1, "rodent"));
}

#[test]
fn fish_fraction_is_rolled() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.place.water = true;
    f.held.push(item(1, "fishing_rod", 0.6));
    let fr = LaFrame::new("fish");
    let dice = FixedDice::new().with_unit("fish:frac", 0.0);
    let mut roll = |_: &CheckSpec, _: &str| Degree::Success;
    let r = run_step(
        &fr,
        &f,
        &mut store,
        StepEnv {
            seconds: 3600.0,
            dice: &dice,
            roll: &mut roll,
        },
    );
    assert!(dice.asked.borrow().iter().any(|t| t == "fish:frac"));
    assert!(fallen(&r).iter().any(|(sp, ..)| sp == "fish"), "{r:?}");
}

#[test]
fn tame_over_sessions_and_beast_chooser() {
    let mut store = LandStore::default();
    let mut f = facts();
    let c = cow(8);
    f.creatures.push(c.clone());
    let fr = LaFrame::new("tame").on(LaRef::Creature(c.id.clone()));
    for _ in 0..12 {
        step(&fr, &f, &mut store, 3600.0, Degree::Great);
    }
    assert!(store.herd[&c.id].tamed);
    let mut bf = LaFacts::new(
        LaActor::beast(
            ActorId::Creature(CreatureId(8)),
            "ungulate",
            &card("ungulate"),
            400.0,
        ),
        LaPlace::field(place()),
    );
    bf.actor.hungry = true;
    let fr = beast_step(&bf, &LandStore::default(), &NoDice).unwrap();
    assert_eq!(fr.class, "graze");
    let r = step(&fr, &bf, &mut LandStore::default(), 3600.0, Degree::Success);
    assert_eq!(r.grade, Some(Grade::Good));
}

#[test]
fn grades_and_offer() {
    assert_eq!(grade_of(Some(Degree::Critical)), (Grade::Good, 1.15));
    assert_eq!(
        grade_of(Some(Degree::from_value(-1).unwrap())),
        (Grade::Fail, 0.3)
    );
    assert_eq!(grade_of(None), (Grade::Good, 1.0));
    let mut f = facts();
    f.held.push(item(1, "spade", 2.0));
    let rows = offer(&f, &LandStore::default());
    assert!(rows.iter().any(|o| o.class == "plow"));
    assert!(rows.windows(2).all(|w| w[0].weight >= w[1].weight));
}

#[test]
fn trace_refresh_and_decay() {
    let mut store = LandStore::default();
    let p = LaPlace::field(place());
    let laid = tick::add_trace(&mut store, &p, "prints_man", "p1", 0.0, 1.0);
    assert_eq!(laid, (36.0, Sense::Sight));
    // The sense is the one of the row.
    assert_eq!(tick::trace_life("blood", &p).1, Sense::Smell);
    tick::add_trace(&mut store, &p, "prints_man", "p1", 1.0, 1.0);
    assert_eq!(store.traces[&place()].len(), 1);
    tick::decay(&mut store, 100.0);
    assert!(store.traces.is_empty());
}

// ---- pass 2: s12 6 land list ----

fn spade() -> LaItem {
    item(1, "spade", 2.0)
}
fn with_spade() -> LaFacts {
    let mut f = facts();
    f.held.push(spade());
    f
}
fn kinds(r: &StepResult) -> BTreeSet<&'static str> {
    r.effects
        .iter()
        .map(|e| match e {
            MatEffect::Time { .. } => "time",
            MatEffect::Need { .. } => "need",
            MatEffect::State { .. } | MatEffect::Num { .. } => "state",
            MatEffect::Trace { .. } => "trace",
            MatEffect::Process { .. } => "process",
            MatEffect::Wound { .. } => "wound",
            MatEffect::Made(_) => "made",
            MatEffect::Creature { .. } => "creature",
            _ => "other",
        })
        .collect()
}

#[test]
fn plough_with_a_draft_beast_is_ok_and_uses_the_plough_alt() {
    let store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "plough", 40.0));
    f.creatures.push(cow(2));
    let r = judge(&LaFrame::new("plow"), &f, &store).unwrap();
    assert_eq!(r.tool.unwrap().alt.tag, "plough");
}

#[test]
fn frozen_air_and_dark_refuse() {
    let store = LandStore::default();
    let mut f = with_spade();
    f.place.t_c = -10.0;
    assert_eq!(
        judge(&LaFrame::new("plow"), &f, &store).unwrap_err().code,
        "frozen_ground"
    );
    let mut f = with_spade();
    f.place.lux = 0.5;
    assert_eq!(
        judge(&LaFrame::new("plow"), &f, &store).unwrap_err().code,
        "too_dark"
    );
}

#[test]
fn no_patient_costs_nothing_and_other_refusals_cost_time() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "milk_pail", 1.0));
    let e = judge(&LaFrame::new("milk"), &f, &store).unwrap_err();
    assert_eq!(e.code, "no_patient");
    assert!(!e.attempted);
    let r = step(
        &LaFrame::new("milk"),
        &f,
        &mut store,
        600.0,
        Degree::Success,
    );
    assert_eq!(r.used_s, 0.0);
    let r = step(
        &LaFrame::new("plow"),
        &facts(),
        &mut store,
        600.0,
        Degree::Success,
    );
    assert_eq!(r.refusal.unwrap().code, "no_tool");
    assert!(r.used_s > 0.0);
}

#[test]
fn sow_needs_tilled_ground_and_seed() {
    let mut store = LandStore::default();
    let mut f = facts();
    seed(&mut f, 2, "rye", 10.0);
    store.plot(&place());
    assert_eq!(
        judge(&LaFrame::new("sow"), &f, &store).unwrap_err().code,
        "not_tilled"
    );
    store.plot(&place()).tilled = 1.0;
    assert!(judge(&LaFrame::new("sow"), &f, &store).is_ok());
    f.held.clear();
    assert_eq!(
        judge(&LaFrame::new("sow"), &f, &store).unwrap_err().code,
        "no_seed"
    );
}

#[test]
fn species_without_hands_cannot_reap_and_beasts_cannot_plow() {
    let mut store = LandStore::default();
    let p = store.plot(&place());
    (p.crop, p.row) = (Some("rye".into()), Some(crop("rye")));
    p.sown = 1.0;
    p.ripe = true;
    let mut f = facts();
    f.held.push(item(1, "sickle", 0.4));
    f.actor.hands = 0;
    f.actor.grip = 0.0;
    // A man without hands lacks them; a beast is of a kind that does not reap.
    assert_eq!(
        judge(&LaFrame::new("reap"), &f, &store).unwrap_err().code,
        "no_hands"
    );
    f.actor = LaActor::beast(
        ActorId::Creature(CreatureId(3)),
        "ungulate",
        &card("ungulate"),
        50.0,
    );
    assert_eq!(
        judge(&LaFrame::new("reap"), &f, &store).unwrap_err().code,
        "species_cannot"
    );
}

#[test]
fn skill_and_body_change_tempo() {
    let store = LandStore::default();
    let mut f = with_spade();
    let c = &data().classes["plow"];
    let r = judge(&LaFrame::new("plow"), &f, &store).unwrap();
    let slow = rate_per_h(c, &r, &f);
    f.actor.skills.insert("athletics".into(), 100.0);
    let fast = rate_per_h(c, &r, &f);
    f.actor.pain = 1.0;
    let hurt = rate_per_h(c, &r, &f);
    assert!(
        fast > slow && slow > 0.0 && hurt < fast,
        "{slow} {fast} {hurt}"
    );
}

#[test]
fn hour_classes_rate_uses_skill_body_and_quality() {
    // s12 3.6.2: the hour classes of a human (fish, hunt, herd, lead) take skill and body into account.
    let store = LandStore::default();
    let mut f = facts();
    f.place.water = true;
    f.held.push(item(1, "fishing_rod", 0.6));
    let c = &data().classes["fish"];
    assert_eq!(c.unit, "h");
    let r = judge(&LaFrame::new("fish"), &f, &store).unwrap();
    let base = rate_per_h(c, &r, &f);
    let sk = r
        .tool
        .as_ref()
        .and_then(|t| t.alt.skill.clone())
        .or(c.skill.clone())
        .unwrap();
    f.actor.skills.insert(sk, 100.0);
    let skilled = rate_per_h(c, &r, &f);
    f.actor.pain = 1.0;
    let hurt = rate_per_h(c, &r, &f);
    assert!(skilled > base && hurt < skilled, "{base} {skilled} {hurt}");
    // the units of a step follow the rate
    let mut s2 = LandStore::default();
    let a = step(&LaFrame::new("fish"), &f, &mut s2, 3600.0, Degree::Great).units;
    f.actor.pain = 0.0;
    let mut s3 = LandStore::default();
    let b = step(&LaFrame::new("fish"), &f, &mut s3, 3600.0, Degree::Great).units;
    assert!(b > a, "{a} {b}");
}

#[test]
fn reap_check_spec_has_the_craft_tool_form() {
    let mut store = LandStore::default();
    let p = store.plot(&place());
    (p.crop, p.row) = (Some("rye".into()), Some(crop("rye")));
    p.sown = 1.0;
    p.ripe = true;
    let mut f = facts();
    f.held.push(item(1, "sickle", 0.4));
    let r = judge(&LaFrame::new("reap"), &f, &store).unwrap();
    let cs = r.check.unwrap();
    assert_eq!(cs.skill, we_core::scale::SkillId::CRAFT);
    assert_eq!(
        cs.tool.unwrap().for_skills,
        vec![we_core::scale::SkillId::CRAFT]
    );
}

#[test]
fn till_progress_trace_and_effect_kinds() {
    let mut store = LandStore::default();
    let r = step(
        &LaFrame::new("plow"),
        &with_spade(),
        &mut store,
        3600.0,
        Degree::Success,
    );
    let t = store.plots[&place()].tilled;
    assert!(t > 0.0 && t < 1.0);
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Trace { kind, .. } if kind == "furrow")));
    let k = kinds(&r);
    for want in ["time", "need", "trace", "process"] {
        assert!(k.contains(want), "{want} missing in {k:?}");
    }
    assert!(store.procs.contains_key(&me()));
    let met = r
        .effects
        .iter()
        .find_map(|e| {
            if let MatEffect::Need { delta, .. } = e {
                Some(-delta)
            } else {
                None
            }
        })
        .unwrap();
    assert!(met > 0.0);
}

#[test]
fn failure_takes_time_but_no_progress_and_harm_wounds() {
    let mut store = LandStore::default();
    let r = step(
        &LaFrame::new("plow"),
        &with_spade(),
        &mut store,
        600.0,
        Degree::from_value(-2).unwrap(),
    );
    assert!(r.used_s > 0.0);
    assert_eq!(store.plots.get(&place()).map_or(0.0, |p| p.tilled), 0.0);
    assert!(!store.procs.contains_key(&me()));
    let mut store = LandStore::default();
    let r = step(
        &LaFrame::new("plow"),
        &with_spade(),
        &mut store,
        600.0,
        Degree::Impossible,
    );
    assert_eq!(r.grade, Some(Grade::Harm));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Wound { .. })));
}

#[test]
fn reap_rye_yields_sheaves_with_grain_then_thresh() {
    let mut store = LandStore::default();
    let p = store.plot(&place());
    *p = Plot {
        area_m2: 100.0,
        ..Plot::standing("rye", &crop("rye"), 1.0)
    };
    let mut f = facts();
    f.held.push(item(1, "sickle", 0.4));
    let r = step(
        &LaFrame::new("reap"),
        &f,
        &mut store,
        3600.0,
        Degree::Success,
    );
    let sh = r
        .effects
        .iter()
        .find_map(|e| {
            if let MatEffect::Made(m) = e {
                (m.spec == "sheaves").then(|| m.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert!(sh.notes["grain_kg"] > 0.0);
    let lot = *store.lots.keys().next().unwrap();
    let mut f2 = facts();
    f2.held.push(item(4, "flail", 1.8));
    // The record of the lot is no sheaf.
    assert_eq!(
        judge(&LaFrame::new("thresh").on(LaRef::Lot(lot)), &f2, &store)
            .unwrap_err()
            .code,
        "no_patient"
    );
    f2.near.push(item(5, "sheaves", sh.kg));
    let r = step(
        &LaFrame::new("thresh").on(LaRef::Lot(lot)),
        &f2,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(
        r.effects
            .iter()
            .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "grain")),
        "{r:?}"
    );
}

#[test]
fn job_rate_uses_tool_quality() {
    // s12 3.6.2: (1 + q/100) applies to job units too; pail q +5 beats jug q -5.
    let store = {
        let mut s = LandStore::default();
        s.herd.insert(cow(5).id.clone(), milch());
        s
    };
    let c = &data().classes["milk"];
    let rate = |spec: &str| {
        let mut f = facts();
        f.held.push(item(1, spec, 1.0));
        f.creatures.push(cow(5));
        let r = judge(
            &LaFrame::new("milk").on(LaRef::Creature(cow(5).id.clone())),
            &f,
            &store,
        )
        .unwrap();
        (r.quality, rate_per_h(c, &r, &f))
    };
    let (qp, pail) = rate("milk_pail");
    let (qj, jug) = rate("jug");
    assert!(qp > qj, "{qp} {qj}");
    assert!(pail > jug, "{pail} {jug}");
}

#[test]
fn milk_job_completes_over_two_steps() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "bucket", 1.0));
    let c = cow(5);
    f.creatures.push(c.clone());
    store.herd.insert(c.id.clone(), milch());
    let fr = LaFrame::new("milk").on(LaRef::Creature(c.id.clone()));
    let a = step(&fr, &f, &mut store, 60.0, Degree::Success);
    assert!(!a.done);
    assert!(store.procs.contains_key(&me()));
    assert!(!a.effects.iter().any(|e| matches!(e, MatEffect::Made(_))));
    let b = step(&fr, &f, &mut store, 3600.0, Degree::Success);
    assert!(b.done);
    assert!(!store.procs.contains_key(&me()));
    assert!(b
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "milk")));
}

#[test]
fn slaughter_then_butcher_gives_meat_and_hide() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "knife", 0.2));
    let c = cow(5);
    f.creatures.push(c.clone());
    store.herd.insert(
        c.id.clone(),
        HerdRec {
            tamed: true,
            tame: 1.0,
            restrained: true,
            ..HerdRec::default()
        },
    );
    let r = step(
        &LaFrame::new("slaughter").on(LaRef::Creature(c.id.clone())),
        &f,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(r.done, "{r:?}");
    assert!(store.herd[&c.id].dead);
    let body = item(9, "carcass", fallen(&r)[0].1);
    f.near.push(body.clone());
    let r = step(
        &LaFrame::new("butcher").on(LaRef::Carcass(body.id.clone())),
        &f,
        &mut store,
        3600.0 * 20.0,
        Degree::Success,
    );
    let (left, parts) = parted(&r, &body.id).unwrap();
    assert_eq!(left, "meat");
    assert!(parts.iter().any(|p| p == "hide"), "{parts:?}");
}

#[test]
fn felling_drops_logs() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.place.trees = 3;
    f.place.tree_m = 17.0;
    f.held.push(item(1, "axe", 1.5));
    f.actor.skills.insert("athletics".into(), 60.0);
    let r = step(
        &LaFrame::new("fell").on(LaRef::Tree(place(), 0)),
        &f,
        &mut store,
        3600.0,
        Degree::Success,
    );
    assert!(r.done, "{r:?}");
    assert!(
        r.effects
            .iter()
            .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "log")),
        "{r:?}"
    );
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Event { kind, .. } if kind == "land_fell")));
}

#[test]
fn crop_ripens_by_heat_and_not_when_cold() {
    let row = crop("turnip");
    // Seedlings: with no plants on it a field is no field of turnips when they would be ripe.
    let base = Plot {
        area_m2: 100.0,
        ..Plot::standing("turnip", &row, 0.11)
    };
    let warm = DayWeather {
        t_c: 18.0,
        rain_mm: 2.0,
        snow: SnowPack::default(),
        sun_mj_m2: 15.0,
        sky_mj_m2: -4.0,
        density: BTreeMap::new(),
    };
    let cold = DayWeather {
        t_c: 3.0,
        rain_mm: 2.0,
        snow: SnowPack::default(),
        sun_mj_m2: 15.0,
        sky_mj_m2: -4.0,
        density: BTreeMap::new(),
    };
    let mut p = base.clone();
    let days = ((row.gdd - p.gdd) / (warm.t_c - row.base_c)).ceil() as i32;
    for _ in 1..days {
        tick::grow_plot(&mut p, &warm);
    }
    assert!(!p.ripe, "a day too early");
    tick::grow_plot(&mut p, &warm);
    assert!(p.ripe);
    // Nobody reaps it: a hundredth of it falls every day, and within two years the field is open again.
    for _ in 0..730 {
        tick::grow_plot(&mut p, &warm);
    }
    assert!(p.crop.is_none() && !p.ripe);
    let mut q = base;
    for _ in 0..200 {
        tick::grow_plot(&mut q, &cold);
    }
    assert!(!q.ripe);
}

#[test]
fn traces_fade_and_rain_shortens_but_keeps_them() {
    let mut store = LandStore::default();
    let p = LaPlace::field(place());
    tick::add_trace(&mut store, &p, "prints_man", "p1", 0.0, 1.0);
    assert_eq!(tick::traces_at(&store, &place(), 1.0).len(), 1);
    assert!(tick::traces_at(&store, &place(), 1000.0).is_empty());
    let mut wet = LaPlace::field(TargetRef::Place(PlaceId(8)));
    wet.rain_mm = 2.0;
    let (life, _) = tick::add_trace(&mut store, &wet, "prints_man", "p1", 0.0, 1.0);
    assert!(life < 36.0);
    assert_eq!(tick::traces_at(&store, &wet.id, 1.0).len(), 1);
}

#[test]
fn offer_only_possible_acts() {
    let rows = offer(&with_spade(), &LandStore::default());
    assert!(rows.iter().any(|o| o.class == "plow"));
    assert!(!rows.iter().any(|o| o.class == "milk"));
}

#[test]
fn beast_guards_against_a_near_person_and_cannot_do_human_work() {
    let mut bf = LaFacts::new(
        LaActor::beast(
            ActorId::Creature(CreatureId(8)),
            "ungulate",
            &card("ungulate"),
            400.0,
        ),
        LaPlace::field(place()),
    );
    bf.persons.push((TargetRef::Actor(me()), 5.0));
    let fr = beast_step(&bf, &LandStore::default(), &NoDice).unwrap();
    assert_eq!(fr.class, "guard");
    let r = step(&fr, &bf, &mut LandStore::default(), 600.0, Degree::Success);
    assert!(
        r.effects
            .iter()
            .any(|e| matches!(e, MatEffect::Event { kind, .. } if kind == "land_guard")),
        "{r:?}"
    );
    let mut hf = bf.clone();
    hf.held.push(spade());
    assert_eq!(
        judge(&LaFrame::new("plow"), &hf, &LandStore::default())
            .unwrap_err()
            .code,
        "species_cannot"
    );
    // graze leaves a grazed trace
    let mut g = LaFacts::new(
        LaActor::beast(
            ActorId::Creature(CreatureId(8)),
            "ungulate",
            &card("ungulate"),
            400.0,
        ),
        LaPlace::field(place()),
    );
    g.actor.hungry = true;
    let fr = beast_step(&g, &LandStore::default(), &NoDice).unwrap();
    let r = step(&fr, &g, &mut LandStore::default(), 3600.0, Degree::Success);
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Trace { kind, .. } if kind == "grazed")));
}

// ---- [NEW] store sections: owned, hidden, seen ----

#[test]
fn claims_make_the_claimant_the_victim_of_field_work() {
    let mut store = LandStore::default();
    let p9 = ActorId::Person(PersonId(9));
    assert!(store.claim(&place(), p9).is_ok());
    assert_eq!(store.claim(&place(), me()), Err(p9));
    let r = judge(&LaFrame::new("plow"), &with_spade(), &store).unwrap();
    assert_eq!(r.owner, Some(p9));
    assert!(r.offence.is_some());
    let mut f = with_spade();
    f.consent.insert(p9);
    assert!(judge(&LaFrame::new("plow"), &f, &store)
        .unwrap()
        .offence
        .is_none());
    store.set_claim(&place(), None);
    assert!(judge(&LaFrame::new("plow"), &with_spade(), &store)
        .unwrap()
        .offence
        .is_none());
}

#[test]
fn hidden_things_are_found_by_search_deterministically() {
    let mut store = LandStore::default();
    let a = TargetRef::Item(ItemId(1));
    let b = TargetRef::Item(ItemId(2));
    store.hide(&place(), a.clone());
    store.hide(&place(), b.clone());
    assert_eq!(store.hidden_at(&place()), vec![a.clone(), b.clone()]);
    assert!(store.search(&place(), 1.0, &NoDice).is_empty());
    let dice = FixedDice::new()
        .with_unit("search:t1", 0.1)
        .with_unit("search:t2", 0.9);
    let found = store.search(&place(), 0.5, &dice);
    assert_eq!(found, vec![a]);
    assert_eq!(store.hidden_at(&place()), vec![b.clone()]);
    assert!(store.reveal(&place(), &b));
    assert!(store.hidden.is_empty());
}

#[test]
fn work_marks_the_place_seen_and_store_roundtrips() {
    let mut store = LandStore::default();
    let mut f = with_spade();
    f.day = 12;
    step(
        &LaFrame::new("plow"),
        &f,
        &mut store,
        600.0,
        Degree::Success,
    );
    assert_eq!(store.last_seen(me(), &place()), Some(12));
    store.mark_seen(me(), &place(), 3);
    assert_eq!(store.last_seen(me(), &place()), Some(12));
    store.claim(&place(), me()).unwrap();
    let txt = serde_json::to_string(&store).unwrap();
    let back: LandStore = serde_json::from_str(&txt).unwrap();
    assert_eq!(back, store);
}

// ---- \[NEW\] what is reaped, gathered and hunted feeds, and is taken from what is there ----

fn made(r: &StepResult) -> Vec<&MadeThing> {
    r.effects
        .iter()
        .filter_map(|e| {
            if let MatEffect::Made(m) = e {
                Some(m)
            } else {
                None
            }
        })
        .collect()
}

/// A ripe field of 100 m2 of wheat, sown whole, whose store stands at day 5.
fn ripe_wheat() -> LandStore {
    let mut store = LandStore {
        last_day: Some(5),
        ..LandStore::default()
    };
    store.plots.insert(
        place(),
        Plot {
            area_m2: 100.0,
            ..Plot::standing("wheat", &crop("wheat"), 1.0)
        },
    );
    store
}

fn reaper() -> LaFacts {
    let mut f = facts();
    f.held.push(item(1, "scythe", 2.5));
    f
}

#[test]
fn a_flooded_field_gives_the_grain_that_is_left() {
    // A hundred square metres of what the card of the plant gives, and each day under water takes its part of the rest.
    let whole = 100.0 * crop("wheat").yield_kg_m2;
    let kept = 1.0 - data().crops.flood.loss_per_day;
    for (days, want) in [(0, whole), (1, whole * kept), (2, whole * kept * kept)] {
        let mut store = ripe_wheat();
        for _ in 0..days {
            store.strike(LaStrike {
                day: 5,
                place: place(),
                harm: GroundHarm::Flooded { depth_m: 2.0 },
                share: 1.0,
            });
        }
        let mut grain = 0.0;
        for _ in 0..50 {
            let r = step(
                &LaFrame::new("reap"),
                &reaper(),
                &mut store,
                3600.0,
                Degree::Great,
            );
            assert!(r.refusal.is_none(), "{r:?}");
            grain += made(&r)
                .iter()
                .filter_map(|m| m.notes.get("grain_kg"))
                .sum::<f64>();
            if r.done {
                break;
            }
        }
        assert!((grain - want).abs() < 1e-9, "{days} days: {grain}");
        let p = &store.plots[&place()];
        assert_eq!(
            (p.crop.as_deref(), p.sown, p.loss, p.tilled),
            (None, 0.0, 0.0, 0.3)
        );
    }
}

#[test]
fn grain_burnt_on_the_field_is_not_reaped() {
    let mut store = ripe_wheat();
    assert!(judge(&LaFrame::new("reap"), &reaper(), &store).is_ok());
    store.strike(LaStrike {
        day: 5,
        place: place(),
        harm: GroundHarm::Burnt,
        share: 1.0,
    });
    assert_eq!(
        judge(&LaFrame::new("reap"), &reaper(), &store)
            .unwrap_err()
            .code,
        "no_crop"
    );
}

#[test]
fn ground_first_worked_under_snow_keeps_that_snow() {
    let mut store = LandStore::default();
    let mut f = with_spade();
    f.place.snow_we_mm = 12.0;
    step(
        &LaFrame::new("plow"),
        &f,
        &mut store,
        600.0,
        Degree::Success,
    );
    assert_eq!(
        store.plots[&place()].snow,
        SnowPack {
            swe_mm: 12.0,
            melted: false
        }
    );
    // The snow of a plot that is there is its own.
    f.place.snow_we_mm = 3.0;
    step(
        &LaFrame::new("plow"),
        &f,
        &mut store,
        600.0,
        Degree::Success,
    );
    assert_eq!(store.plots[&place()].snow.swe_mm, 12.0);
}

#[test]
fn threshed_wheat_is_grain_to_eat_and_flax_is_not() {
    for (name, food) in [
        ("wheat", Some("grain")),
        ("peas", Some("peas")),
        ("flax", None),
    ] {
        let row = crop(name);
        assert_eq!(row.is_food().then_some(row.good.as_str()), food);
        let mut store = LandStore::default();
        store.lots.insert(
            1,
            Lot {
                crop: name.into(),
                good: row.good.clone(),
                straw: 1.3,
                grain_kg: 100.0,
                place: place(),
                owner: Some(me()),
            },
        );
        let mut f = facts();
        f.held.push(item(4, "flail", 1.8));
        f.near.push(item(5, "sheaves", 230.0));
        let r = step(
            &LaFrame::new("thresh").on(LaRef::Lot(1)),
            &f,
            &mut store,
            3600.0,
            Degree::Great,
        );
        let things = made(&r);
        assert_eq!(things[0].spec, row.good);
        let eaten = we_contracts::makeup::is_food;
        assert_eq!(eaten(&things[0].spec), food.is_some());
        assert!(!eaten(&things[1].spec), "straw is no food");
    }
}

#[test]
fn gathered_mushrooms_are_poisonous_in_themselves() {
    let k = &data().forage.kinds["mushrooms"];
    let mut f = facts();
    f.place.t_c = (k.t_min + k.t_max) / 2.0;
    // They come up at the roots of plants that feed them, when it is wet.
    use we_contracts::plants::{given, stands};
    let of = |names: &[&str]| {
        let mut plants = given().clone();
        plants.retain(|n, _| names.contains(&n.as_str()));
        stands(&plants, ALL_LANDS, 9.0, 0.6, 1000.0, false)
    };
    f.place.forage = data::forage_at(&of(&["oak", "birch"]), f.place.t_c, true, true, true);
    let none = |flora: &BTreeMap<_, _>, wet| {
        let there = data::forage_at(flora, f.place.t_c, true, true, wet);
        !there.contains_key("mushrooms")
    };
    assert!(none(&of(&["oak", "birch"]), false) && none(&of(&["sedge"]), true));
    let fr = LaFrame::new("gather").on(LaRef::Forage(place(), "mushrooms".into()));
    for (risk, poisonous) in [(0.0, true), (0.99, false)] {
        let dice = FixedDice::new().with_unit("gather:risk", risk);
        let mut roll = |_: &CheckSpec, _: &str| Degree::Great;
        let r = run_step(
            &fr,
            &f,
            &mut LandStore::default(),
            StepEnv {
                seconds: 3600.0,
                dice: &dice,
                roll: &mut roll,
            },
        );
        let things = made(&r);
        assert_eq!(
            (things.len(), things[0].spec.as_str()),
            (1, "mushrooms"),
            "{r:?}"
        );
        // The poison is a mark on its matter.
        assert_eq!(
            things[0].tags.iter().any(|t| t == "mark:poisonous"),
            poisonous
        );
    }
}

/// Who names no beast and has none in sight hunts what lives there: nothing in a street, nothing when the
/// search met nothing, and then the time of the search is spent.
#[test]
fn without_game_there_is_no_hunt() {
    let store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "bow", 1.0));
    f.searched_s = 3600.0;
    let e = judge(&LaFrame::new("hunt"), &f, &store).unwrap_err();
    assert_eq!(
        (e.code.as_str(), e.attempted, e.seconds),
        ("no_game", true, 3600.0)
    );
    f.searched_s = 0.0;
    f.place.game.clear();
    let e = judge(&LaFrame::new("hunt"), &f, &store).unwrap_err();
    assert_eq!(
        (e.code.as_str(), e.attempted, e.seconds),
        ("no_game", true, TRY_S)
    );
}

#[test]
fn a_hunted_animal_is_one_less_until_others_come() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "bow", 1.0));
    f.place.game = BTreeMap::from([("ungulate".to_string(), stock("ungulate", 3.6, 0.0, 1.0))]);
    let deer = LaCreature {
        game: true,
        lactating: false,
        dist_m: 20.0,
        kg: 40.0,
        ..cow(6)
    };
    f.creatures.push(deer.clone());
    let r = step(
        &LaFrame::new("hunt").on(LaRef::Creature(deer.id.clone())),
        &f,
        &mut store,
        600.0,
        Degree::Great,
    );
    assert!(r.done, "{r:?}");
    assert!(
        !r.effects
            .iter()
            .any(|e| matches!(e, MatEffect::Creature { .. })),
        "no creature of the world died: {r:?}"
    );
    assert!(store.rec(&deer.id).dead, "nobody meets it again");
    assert_eq!(fallen(&r), [("ungulate".to_string(), 40.0, 1)]);
    let key = (place(), "ungulate".to_string());
    assert_eq!(store.taken[&key], 1.0);
    assert!(
        (store.density_now(&place(), "ungulate", 3.6) - (3.6 - 1.0 / GAME_AREA_KM2)).abs() < 1e-12
    );
    // 3.6 per km2 are 11.3 animals: after eleven there is no whole one left.
    store.take_game(&place(), "ungulate", 10.0);
    f.creatures.clear();
    assert_eq!(
        judge(&LaFrame::new("hunt"), &f, &store).unwrap_err().code,
        "no_game"
    );
    let back: LandStore = serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
    assert_eq!(back, store);
    // The world takes the catches over: the country is as much the poorer, and here nothing is missing twice.
    assert_eq!(store.take_taken().get(&key), Some(&11.0));
    assert!(store.taken.is_empty());
}

/// \[NEW\] The trees of a plot are felled by hand before it is sown, and nothing of them is lost.
#[test]
fn a_field_is_cleared_of_its_trees_first() {
    let mut p = Plot {
        area_m2: 100.0,
        ..Plot::default()
    };
    p.ground.trees.wood = Matter::in_spec("firewood", 10.0).unwrap();
    let before = p.ground.stock().matter;
    let (_, left) = tick::work_plot(&mut p, 3600.0, None, 0);
    assert_eq!(left, 0.0);
    let some = p.trunks_kg_m2();
    assert!(some < 10.0 && some > 0.0, "{some}");
    let after = p.ground.stock().matter;
    assert!((before.c - after.c).abs() < 1e-6 && (before.n - after.n).abs() < 1e-6);
    let (_, left) = tick::work_plot(&mut p, 1e9, None, 1);
    assert!(left > 0.0 && p.trunks_kg_m2() < 1e-9);
}

#[test]
fn the_last_fish_is_caught_once() {
    let mut store = LandStore::default();
    let mut f = facts();
    f.place.water = true;
    f.held.push(item(1, "fishing_rod", 0.6));
    // One and a half fish on the ground around the place: one whole fish.
    f.place.game = BTreeMap::from([(
        "fish".to_string(),
        stock("fish", 1.5 / GAME_AREA_KM2, 0.0, 1.0),
    )]);
    let dice = FixedDice::new().with_unit("fish:frac", 0.0);
    let mut roll = |_: &CheckSpec, _: &str| Degree::Great;
    let r = run_step(
        &LaFrame::new("fish"),
        &f,
        &mut store,
        StepEnv {
            seconds: 3600.0,
            dice: &dice,
            roll: &mut roll,
        },
    );
    assert_eq!(fallen(&r), [("fish".to_string(), card("fish").kg, 1)]);
    assert_eq!(store.taken[&(place(), "fish".to_string())], 1.0);
    let e = judge(&LaFrame::new("fish"), &f, &store).unwrap_err();
    assert_eq!((e.code.as_str(), e.attempted), ("no_fish", true));
}

#[test]
fn a_trap_is_set_only_where_what_it_catches_lives() {
    let store = LandStore::default();
    let mut f = facts();
    f.held.push(item(1, "snare", 0.1));
    let ok = |f: &LaFacts| {
        judge(&LaFrame::new("set_trap"), f, &store)
            .map(|_| ())
            .map_err(|e| e.code)
    };
    assert_eq!(ok(&f), Ok(()));
    // A snare takes no ungulate.
    f.place.game.retain(|sp, _| sp == "ungulate");
    assert_eq!(ok(&f), Err("no_game".to_string()));
    f.place.game.clear();
    assert_eq!(ok(&f), Err("no_game".to_string()));
}

/// A kind so thick, with so many young a day for each, half of which stray farther than so many km.
pub(super) fn stock(sp: &str, per_km2: f64, young_a_day: f64, stray_km: f64) -> WildStock {
    WildStock {
        per_km2,
        full_km2: per_km2,
        young_a_day,
        stray_km,
        card: card(sp),
    }
}

/// The only predator of a place goes into one of two traps and not into the other.
#[test]
fn two_traps_do_not_catch_the_same_last_animal() {
    let mut store = LandStore::default();
    for id in [1, 2] {
        store.traps.insert(
            id,
            Trap {
                kind: "trap_jaw".into(),
                place: place(),
                owner: Some(me()),
                quality: 1.0,
                day: 0,
                caught: None,
                item: None,
            },
        );
    }
    let w = DayWeather {
        t_c: 10.0,
        rain_mm: 0.0,
        snow: SnowPack::default(),
        sun_mj_m2: 15.0,
        sky_mj_m2: -4.0,
        density: BTreeMap::from([(
            "predator".to_string(),
            stock("predator", 1.1 / GAME_AREA_KM2, 0.001, 9.0),
        )]),
    };
    let run = |store: &mut LandStore, day: i64| {
        daily(
            store,
            day,
            &|_, _| Some(w.clone()),
            we_core::rng::Stream::root(WorldSeed(42)),
            day as f64 * 24.0,
        )
        .unwrap()
    };
    let held = |store: &LandStore| store.traps.values().filter(|t| t.caught.is_some()).count();
    let first = (1..5000).find(|day| {
        run(&mut store, *day);
        held(&store) > 0
    });
    let first = first.expect("a jaw trap catches something in years");
    assert_eq!(held(&store), 1);
    let taken = store.taken[&(place(), "predator".to_string())];
    assert_eq!(taken, 1.0);
    // Here nothing grows back: the country has the young (`we_sim::wild::live`).
    for day in first + 1..first + 200 {
        run(&mut store, day);
    }
    assert_eq!(held(&store), 1);
}

// ---- a broken thing is no working tool (DECISIONS 40) ----

fn broken(n: u64, spec: &str, kg: f64) -> LaItem {
    LaItem {
        broken: true,
        ..item(n, spec, kg)
    }
}
fn thing(n: u64) -> EntityId {
    TargetRef::Item(ItemId(n))
}
/// A tilled plot and a seed potato (thing 9) in the hand: `plant` works with a spade or by hand.
fn planting() -> (LaFacts, LandStore) {
    let mut store = LandStore::default();
    store.plot(&place()).tilled = 1.0;
    let mut f = facts();
    seed(&mut f, 9, "potato", 5.0);
    (f, store)
}

#[test]
fn a_named_broken_spade_refuses_the_act() {
    // Plowing: also with a whole spade at hand, and also when the broken one lies near.
    let store = LandStore::default();
    let named = LaFrame::new("plow").with(thing(1));
    let mut f = facts();
    f.held.push(broken(1, "spade", 2.0));
    let e = judge(&named, &f, &store).unwrap_err();
    assert_eq!(e.code, "no_tool");
    assert!(e.attempted);
    f.held.push(item(2, "spade", 2.0));
    assert_eq!(judge(&named, &f, &store).unwrap_err().code, "no_tool");
    let lying = f.held.remove(0);
    f.near.push(lying);
    assert_eq!(judge(&named, &f, &store).unwrap_err().code, "no_tool");
    // The other spade was there to be used all along.
    assert_eq!(
        judge(&LaFrame::new("plow"), &f, &store)
            .unwrap()
            .tool
            .unwrap()
            .item,
        Some(thing(2))
    );
    // Planting goes by hand too, but the hands do not take the place of the spade that was named.
    let (mut f, store) = planting();
    f.held.push(broken(1, "spade", 2.0));
    assert_eq!(
        judge(&LaFrame::new("plant").with(thing(1)), &f, &store)
            .unwrap_err()
            .code,
        "no_tool"
    );
    f.held[1].broken = false;
    assert_eq!(
        judge(&LaFrame::new("plant").with(thing(1)), &f, &store)
            .unwrap()
            .tool
            .unwrap()
            .item,
        Some(thing(1))
    );
}

#[test]
fn an_unnamed_broken_spade_gives_no_tool_bonus() {
    let c = &data().classes["plant"];
    let run = |spade: Option<LaItem>| {
        let (mut f, store) = planting();
        f.held.extend(spade);
        let r = judge(&LaFrame::new("plant"), &f, &store).unwrap();
        let rate = rate_per_h(c, &r, &f);
        (r.tool.unwrap().item, r.quality, rate)
    };
    let hands = run(None);
    assert_eq!(hands.0, None);
    assert_eq!(run(Some(broken(1, "spade", 2.0))), hands);
    let whole = run(Some(item(1, "spade", 2.0)));
    assert_eq!(whole.0, Some(thing(1)));
    assert!(whole.2 > hands.2, "{whole:?} {hands:?}");
    // Bare hands do not plow, so there the broken spade leaves no tool at all.
    let mut f = facts();
    f.held.push(broken(1, "spade", 2.0));
    assert_eq!(
        judge(&LaFrame::new("plow"), &f, &LandStore::default())
            .unwrap_err()
            .code,
        "no_tool"
    );
}

#[test]
fn the_whole_tool_is_used_and_not_the_broken_one() {
    let store = LandStore::default();
    // The broken one comes first in the order of ids, and a broken hoe would be the faster tool.
    let mut f = facts();
    f.held.push(broken(1, "spade", 2.0));
    f.held.push(broken(2, "hoe", 1.5));
    f.held.push(item(3, "spade", 2.0));
    let t = judge(&LaFrame::new("plow"), &f, &store)
        .unwrap()
        .tool
        .unwrap();
    assert_eq!((t.item, t.alt.tag.as_str()), (Some(thing(3)), "spade"));
    // A broken bucket holds nothing: the milk goes into the jug, as much as the jug holds (3 l).
    let mut store = LandStore::default();
    let c = cow(5);
    store.herd.insert(c.id.clone(), milch());
    let mut f = facts();
    f.creatures.push(c.clone());
    f.held.push(broken(1, "bucket", 1.2));
    f.held.push(item(2, "jug", 1.5));
    let r = step(
        &LaFrame::new("milk").on(LaRef::Creature(c.id.clone())),
        &f,
        &mut store,
        3600.0,
        Degree::Success,
    );
    let milk = r
        .effects
        .iter()
        .find_map(|e| {
            if let MatEffect::Made(m) = e {
                Some(m.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(milk.at, Some(thing(2)));
    assert!((milk.kg - 3.0).abs() < 1e-9, "{}", milk.kg);
}

#[test]
fn a_broken_thing_stays_what_it_is_but_not_as_a_tool() {
    let whole = item(1, "bucket", 1.2);
    let b = broken(1, "bucket", 1.2);
    assert_eq!(b.tags(), whole.tags());
    assert_eq!(whole.tool_tags(), whole.tags());
    assert!(b.tool_tags().is_empty());
    assert_eq!((whole.cap_l(), b.cap_l()), (Some(10.0), None));
    let pail = item(1, "milk_pail", 1.0);
    assert_eq!(
        (pail.quality(), broken(1, "milk_pail", 1.0).quality()),
        (5.0, 0.0)
    );
    // As the material of the act it still counts: seed is seed.
    let (mut f, store) = planting();
    f.held[0].broken = true;
    assert_eq!(
        judge(&LaFrame::new("plant"), &f, &store).unwrap().material,
        Some(thing(9))
    );
}

#[test]
fn an_item_saved_without_the_broken_flag_is_whole() {
    let b = broken(1, "spade", 2.0);
    let mut v = serde_json::to_value(&b).unwrap();
    assert_eq!(serde_json::from_value::<LaItem>(v.clone()).unwrap(), b);
    assert_eq!(
        v.as_object_mut().unwrap().remove("broken"),
        Some(serde_json::Value::Bool(true))
    );
    assert_eq!(
        serde_json::from_value::<LaItem>(v).unwrap(),
        item(1, "spade", 2.0)
    );
}

/// Years of a patch with nobody on it, reaped, dunged and burnt: every stock is what its ends gave.
#[test]
fn the_ground_neither_makes_nor_loses_anything() {
    let mut g = Ground::bare(1000.0);
    let wheat = &crop("wheat");
    for n in 0..10 * 365_i64 {
        let warm = 10.0 - 12.0 * we_core::math::cos(n as f64 * std::f64::consts::TAU / 365.0);
        let day = GroundDay {
            t_c: warm,
            rain_mm: if n % 5 == 0 { 11.0 } else { 0.0 },
            sun_mj_m2: 6.0 + 0.6 * warm,
            sky_mj_m2: -4.0,
            tilled: 0.5,
        };
        let crop = (n > 5 * 365).then_some(Standing {
            crop: wheat,
            ripe: false,
        });
        g.day(&day, crop);
        match n {
            1000 => g.burn(false, 1.0),
            1100 => g.lay([
                ("protein", 0.1),
                ("dry_wood", 0.4),
                ("bone_mineral", 0.02),
                ("char", 0.01),
                ("ammonia", 0.001),
                ("carbon_dioxide", 0.5),
                ("water", 2.0),
            ]),
            1150 => {
                let hay = Matter::in_spec("hay", 0.01).unwrap();
                assert!(g.pick(hay, false) > 0.0);
                let m = g.scrape(0.5);
                g.spread(m);
                let (kg, m) = g.dig(50.0);
                g.heap(kg, m);
                g.burn(false, 0.3);
                g.drain(5.0);
            }
            1200 => g.pour(500.0),
            1826 => g.sow(wheat, wheat.seed_kg_m2, 0.8),
            2000 => assert!(g.reap(wheat, 0.5, true) > 0.0),
            2010 => assert!(g.reap(wheat, 1.0, false) > 0.0),
            _ => {}
        }
        let x = g.gap();
        let off = [x.water_mm, x.soil_kg, x.matter.c, x.matter.n, x.matter.p];
        assert!(off.iter().all(|v| v.abs() < 1e-6), "day {n}: {off:?}");
        let s = g.stock();
        let least = [
            s.water_mm, g.water_mm, g.free_n, g.free_p, g.held_p, g.litter.n, g.humus.c,
        ];
        assert!(least.iter().all(|v| *v >= -1e-9), "day {n}: {least:?}");
    }
    assert!(
        g.humus.c > 0.0 && g.grass.sum().c > 0.0,
        "life came by itself"
    );
}

/// A field that is reaped each year gives less in time; what it gave is what it lost.
#[test]
fn a_harvest_takes_out_of_the_ground_what_is_in_it() {
    let wheat = &crop("wheat");
    let mut p = Plot::standing("wheat", &crop("wheat"), 1.0);
    let before = p.ground.stock().matter;
    let kg = p.cut_m2(p.area_m2, true) / p.area_m2;
    assert!((kg - wheat.yield_kg_m2).abs() < 1e-9, "{kg}");
    let after = p.ground.stock().matter;
    let mut taken = wheat.fruit(kg);
    taken.add(wheat.straw_with(kg));
    assert!((before.n - after.n - taken.n).abs() < 1e-9);
    // 1000 kg of wheat a hectare hold some 20 kg of nitrogen and 3 kg of phosphorus.
    let fruit = wheat.fruit(kg);
    assert!(
        (1.7..2.4).contains(&fruit.n) && (0.25..0.5).contains(&fruit.p),
        "{fruit:?}"
    );
}

/// \[NEW\] What tame animals are made of came off the ground, and goes back to it or into the air.
#[test]
fn a_herd_lives_on_the_ground_it_stands_on() {
    let day = |t_c: f64| DayWeather {
        t_c,
        rain_mm: 2.5,
        snow: SnowPack::default(),
        sun_mj_m2: 15.0,
        sky_mj_m2: -4.0,
        density: BTreeMap::new(),
    };
    let run = |area_m2: f64, days: i64| {
        let mut store = LandStore::default();
        let year = vec![day(14.0); 365];
        store.plots.insert(place(), {
            let past = Past {
                year: &year,
                from: -365,
                years: 30,
                year_d: 365.0,
                plants: *Wild::given(),
            };
            Plot::wild(area_m2, &past)
        });
        for (n, female) in [(5, true), (6, false)] {
            let c = cow(n);
            let mut b = HerdBody::of(&c.sp, c.card, c.card.kg, 3.0, place());
            b.female = female;
            store.herd.insert(c.id.clone(), milch());
            store.herd_in(&c.id, b);
        }
        store.last_day = Some(0);
        let w = day(14.0);
        tick::far_days(&mut store, days, &|_, _| Some(&w));
        let gap = store.herd_gap();
        assert!(gap.c.abs() + gap.n.abs() + gap.p.abs() < 1e-3, "{gap:?}");
        store
    };
    // Room enough: they have young. On a scrap of ground they starve.
    let wide = run(50_000.0, 1200);
    assert!(wide.herd.values().filter(|r| !r.dead).count() > 2);
    let narrow = run(20.0, 1200);
    assert!(narrow.herd.values().all(|r| r.dead));
}

/// \[NEW\] What a kind gives for the hours it takes says whether it is herded, not its size or its food.
#[test]
fn a_kind_is_herded_when_it_pays_for_its_keepers() {
    let of = |sp: &str| stock(sp, 10.0, 0.0, 1.0);
    let cow = of("ungulate");
    let gives = herd_gives(&cow.card);
    let pays = herd_pays(&cow, 2.0, 0.5 * gives).unwrap();
    assert!(pays > 0.5 * gives && pays < gives, "{pays} of {gives}");
    assert!(herd_pays(&cow, 2.0, 1.1 * gives).is_none());
    // Too heavy for few hands; and who lives on flesh is fed by nobody.
    let any = f64::NEG_INFINITY;
    assert!(herd_pays(&cow, 0.05, any).is_none() && herd_pays(&cow, 0.1, any).is_some());
    assert!(herd_pays(&of("predator"), 2.0, 0.0).is_none());
}

/// What a plant gives a field and a hand is read off its card.
#[test]
fn crops_and_forage_follow_from_the_plants_of_the_place() {
    use we_contracts::plants::{given, stands, wetness};
    let here = stands(given(), ALL_LANDS, 9.0, wetness(800.0, 9.0), 1200.0, false);
    let crops = data::crops_of(&here, data::harvests_of(1));
    assert!(crops.contains_key("wheat") && !crops.contains_key("oak"));
    let w = &crops["wheat"];
    assert!((0.08..0.13).contains(&w.yield_kg_m2) && (0.01..0.03).contains(&w.seed_kg_m2));
    assert_eq!((w.good.as_str(), w.how.as_str()), ("grain", "sow"));
    assert_eq!(crops["potato"].how, "plant");
    let summer = data::forage_at(&here, 15.0, true, true, false);
    assert!(["berries", "nuts", "herbs", "brushwood"]
        .iter()
        .all(|k| summer.contains_key(*k)));
    let winter = data::forage_at(&here, -10.0, true, false, false);
    assert_eq!(winter.keys().collect::<Vec<_>>(), ["brushwood"]);
    assert!((15.0..35.0).contains(&data::tree_m(&here)));
}
