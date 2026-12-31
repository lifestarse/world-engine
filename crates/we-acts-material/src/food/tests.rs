use super::*;
use crate::common::*;
use std::collections::BTreeMap;
use we_contracts::actions::{EntityId, TargetRef};
use we_contracts::lump::{Grain, Was};
use we_contracts::scales::Role;
use we_core::id::{ActorId, CreatureId, ItemId, PersonId};
use we_core::scale::Degree;
use we_core::time::Instant;

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn item(n: u64) -> EntityId {
    TargetRef::Item(ItemId(n))
}
fn base() -> FoodFacts {
    FoodFacts::new(FoodActor::human(me()))
}
/// So many kg of new food of the make-up table, at 20 C.
pub(crate) fn fresh(food: &str, kg: f64) -> Foodstuff {
    let at = Instant::at_minute(0);
    let lump = if food == "carcass" {
        // A dead body has no row of its own: it is what it was made of when it lived.
        let was = Was {
            species: Some("ungulate".into()),
            person: None,
        };
        Lump::of_body(kg, 0.1 * kg, 0.0, Some(293.0), at, was)
    } else {
        Lump::of_spec(food, kg, Some(293.0), at)
    };
    Foodstuff {
        food: food.into(),
        lump: lump.expect("a food"),
    }
}
/// The same with this share of living germs in it.
pub(crate) fn grown(food: &str, kg: f64, germs: f64) -> Foodstuff {
    let mut fs = fresh(food, kg);
    fs.lump
        .stuff
        .insert("germs".into(), Grain::from_kg(kg * germs).unwrap());
    fs
}
fn with_food(mut f: FoodFacts, n: u64, food: &str, at: Where, kg: f64) -> FoodFacts {
    f.things
        .push(FoodThing::food(item(n), fresh(food, kg), at, kg));
    f
}
/// The laws of matter say that this thing is done after so many seconds.
fn done_in(mut f: FoodFacts, n: u64, m: CookMethod, s: f64) -> FoodFacts {
    f.heat_s.insert((item(n), m.key().into()), s);
    f
}
/// The operations on the matter of thing 1.
fn ops(effects: &[MatEffect]) -> Vec<MatterOp> {
    effects
        .iter()
        .filter_map(|e| match e {
            MatEffect::Matter { thing, op } => {
                assert_eq!(*thing, item(1));
                Some(op.clone())
            }
            _ => None,
        })
        .collect()
}
fn marked(effects: &[MatEffect], mark: &str) -> bool {
    ops(effects)
        .iter()
        .any(|op| matches!(op, MatterOp::Mark { add, .. } if add.iter().any(|m| m == mark)))
}
fn with_tool(mut f: FoodFacts, n: u64, tool: &str, at: Where) -> FoodFacts {
    f.things.push(FoodThing::tool(item(n), tool, at));
    f
}
fn fire(mut f: FoodFacts, kind: &str) -> FoodFacts {
    f.place.heat.push(HeatSrc {
        kind: kind.into(),
        lit: true,
    });
    f
}

#[test]
fn tables_validate() {
    let d = data();
    assert_eq!(d.foods.len(), 39);
    assert_eq!(d.classes.len(), 40);
    assert!(d.validate().is_empty(), "{:?}", d.validate());
}

#[test]
fn cut_needs_edge_and_binds_held_knife() {
    let f = with_food(base(), 1, "meat", Where::Near, 1.0);
    let e = judge(&FoodFrame::new("cut"), &f).unwrap_err();
    assert_eq!(e.code, "no_edge");
    let f = with_tool(
        with_tool(f, 2, "sword", Where::Near),
        3,
        "knife",
        Where::Hand,
    );
    let v = judge(&FoodFrame::new("cut"), &f).unwrap();
    assert_eq!(
        v.frame.roles.get(&Role::Instrument),
        Some(&Bind::Entity(item(3)))
    );
    let out = outcome(&v, Some(Degree::Success), &f, &NoDice);
    assert!(marked(&out.effects, "sliced"));
    assert!(out
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Trace { kind, .. } if kind == "offcuts")));
}

#[test]
fn cannot_slice_water() {
    let f = with_tool(
        with_food(base(), 1, "water", Where::Hand, 1.0),
        2,
        "knife",
        Where::Hand,
    );
    let e = judge(&FoodFrame::new("cut").with(Role::Patient, item(1)), &f).unwrap_err();
    assert_eq!(e.code, "not_sliceable");
}

#[test]
fn both_hands_on_a_two_handed_tool_are_usable_for_the_act() {
    // s11 8.4: a held thing of the act frees every hand that holds it.
    let kneaded = |grips: u8| {
        let mut f = with_tool(
            with_food(base(), 1, "dough", Where::Near, 0.5),
            2,
            "plank",
            Where::Hand,
        );
        f.actor.hands_free = 0;
        f.things[1].grips = grips;
        judge(
            &FoodFrame::new("knead")
                .with(Role::Patient, item(1))
                .with(Role::Instrument, item(2)),
            &f,
        )
        .map(|v| v.class)
        .map_err(|e| e.code)
    };
    assert_eq!(kneaded(2), Ok("knead".to_string()));
    assert_eq!(kneaded(1), Err("hands_busy".to_string()));
}

#[test]
fn boil_needs_heat_pot_water_and_candle_is_not_enough() {
    let f = with_tool(
        with_food(
            with_food(base(), 1, "grain", Where::Near, 1.0),
            2,
            "water",
            Where::Near,
            3.0,
        ),
        3,
        "small_pot",
        Where::Near,
    );
    assert_eq!(
        judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "no_heat"
    );
    let fc = fire(f.clone(), "candle");
    assert_eq!(
        judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &fc)
            .unwrap_err()
            .code,
        "heat_wrong"
    );
    let ok = fire(f, "campfire");
    // A fire is not enough either: the laws have to say that the grain gets done over it.
    assert_eq!(
        judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &ok)
            .unwrap_err()
            .code,
        "heat.too_low"
    );
    let ok = done_in(ok, 1, CookMethod::Boil, 1500.0);
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &ok).unwrap();
    assert_eq!(v.cost.passive_s, 1500.0);
    // boiling grain makes porridge as a process
    let out = outcome(&v, Some(Degree::Success), &ok, &NoDice);
    let proc_then = out
        .effects
        .iter()
        .find_map(|e| match e {
            MatEffect::Process { then, .. } => Some(then.clone()),
            _ => None,
        })
        .unwrap();
    assert!(ops(&proc_then)
        .iter()
        .any(|op| matches!(op, MatterOp::Heat { into: Some(to), seconds, .. } if to == "porridge" && *seconds == 1500.0)));
}

#[test]
fn fry_without_pan_falls_back_to_roast() {
    let f = fire(with_food(base(), 1, "meat", Where::Near, 0.5), "campfire");
    let f = done_in(f, 1, CookMethod::Roast, 1200.0);
    let v = judge(&FoodFrame::new("fry").with(Role::Patient, item(1)), &f).unwrap();
    assert_eq!(v.class, "roast");
}

#[test]
fn beast_eats_but_cannot_cut_and_herbivore_refuses_meat() {
    let mut f = with_tool(
        with_food(base(), 1, "meat", Where::Near, 0.5),
        2,
        "knife",
        Where::Near,
    );
    f.actor = FoodActor::beast(ActorId::Creature(CreatureId(9)), "carnivore");
    assert!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).is_ok());
    assert_eq!(
        judge(&FoodFrame::new("cut").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "no_hands"
    );
    f.actor.diet = Some("herbivore".into());
    assert_eq!(
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "wrong_diet"
    );
}

#[test]
fn out_of_reach_refused() {
    let f = with_food(base(), 1, "bread", Where::Far, 0.8);
    assert_eq!(
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "out_of_reach"
    );
}

#[test]
fn milking_needs_lactating_beast() {
    let mut f = with_tool(base(), 2, "milk_pail", Where::Hand);
    let cow = FoodBeing {
        id: TargetRef::Actor(ActorId::Creature(CreatureId(5))),
        person: false,
        alive: true,
        conscious: true,
        lactating: false,
        infant: false,
        tame: true,
        tied: true,
        species: Some("cow".into()),
        diet: Some("herbivore".into()),
        consent: None,
        owner: None,
        at: Where::Near,
    };
    f.beings.push(cow.clone());
    let e = judge(&FoodFrame::new("milk"), &f).unwrap_err();
    assert_eq!(e.code, "no_milk");
    assert!(e.attempted);
    f.beings[0].lactating = true;
    let v = judge(&FoodFrame::new("milk"), &f).unwrap();
    let out = outcome(&v, Some(Degree::Success), &f, &NoDice);
    let litres = out
        .effects
        .iter()
        .find_map(|e| match e {
            MatEffect::Made(m) if m.spec == "milk" => Some(m.kg),
            _ => None,
        })
        .unwrap();
    assert!((litres - 6.0).abs() < 1e-9);
}

#[test]
fn boil_can_burn_and_injure() {
    let f = fire(
        with_tool(
            with_food(
                with_food(base(), 1, "meat", Where::Near, 0.5),
                2,
                "water",
                Where::Near,
                3.0,
            ),
            3,
            "small_pot",
            Where::Near,
        ),
        "hearth",
    );
    let f = done_in(f, 1, CookMethod::Boil, 1200.0);
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &f).unwrap();
    // Taken off too early, or left there twice as long and burnt.
    let heated = |degree: Degree| {
        let out = outcome(&v, Some(degree), &f, &NoDice);
        let mut all = out.effects;
        if let Some(MatEffect::Process { then, .. }) = all.pop() {
            all.extend(then);
        }
        ops(&all)
            .into_iter()
            .find_map(|op| match op {
                MatterOp::Heat { seconds, marks, .. } => {
                    Some((seconds, marks.iter().any(|m| m == "burnt")))
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(heated(Degree::Success), (1200.0, false));
    assert_eq!(heated(Degree::Failure), (720.0, false));
    assert_eq!(heated(Degree::BadFailure), (2400.0, true));
    // A process that is broken off has heated the food for the time that went by.
    assert!(matches!(
        ops(&interrupt(&v, 0.5, &f)).as_slice(),
        [MatterOp::Heat { seconds, .. }] if *seconds == 600.0
    ));
    let out = outcome(&v, Some(Degree::Fumble), &f, &NoDice);
    assert_eq!(out.kind, "injury_burn");
    assert!(out
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Wound { kind, .. } if kind == "burn")));
}

/// What an eater gets is the energy and the water of the matter that leaves the loaf.
#[test]
fn eat_gives_kcal_and_consumes() {
    let f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    let e = all_effects("eat", &f, None, &NoDice);
    let bread = &f.things[0].food.as_ref().unwrap().lump;
    near(need_of(&e, NeedKind::Kcal), bread.kcal(), 1e-6);
    near(need_of(&e, NeedKind::Kcal), 0.8 * 2475.0, 1e-3);
    near(need_of(&e, NeedKind::FoodMl), 304.0, 1e-3);
    near(eaten_kg(&e, 1), 0.8, 1e-9);
}

/// The germs that are swallowed make ill: few in fresh meat, many in meat that lay, none in what the fire went through.
#[test]
fn the_germs_of_meat_poison_deterministically() {
    let raw = fresh("meat", 1.0);
    let lay = grown("meat", 1.0, 3e-5);
    assert_eq!(food_risk_permille(&raw, 1.0), 2);
    assert_eq!(food_risk_permille(&lay, 1.0), 528);
    assert!(food_risk_permille(&lay, 0.1) < food_risk_permille(&lay, 1.0));
    let dice = FixedDice::new()
        .with_die(":ill", 500)
        .with_die(":sev", 50)
        .with_die(":onset", 1);
    let p = roll_poison(&dice, "", &lay, 1.0, 100).unwrap();
    assert_eq!(p.agent, PoisonAgent::Raw);
    assert_eq!(p.severity, PoisonSeverity::Mild);
    assert_eq!(p.onset_min, 360);
    assert!(roll_poison(&dice, "", &raw, 1.0, 100).is_none());
    // The dead germs of cooked meat harm nobody.
    let mut cooked = lay.clone();
    let dead = cooked.lump.stuff.remove("germs").unwrap();
    cooked.lump.stuff.insert("germ_remains".into(), dead);
    assert_eq!(food_risk_permille(&cooked, 1.0), 0);
    assert!(roll_poison(&NoDice, "", &lay, 1.0, 0).is_none());
}

#[test]
fn spoiled_food_tastes_spoiled() {
    assert_eq!(taste_tag(&grown("bread", 0.8, 1e-4)), "spoiled");
    assert_eq!(taste_tag(&fresh("bread", 0.8)), "fresh");
    assert_eq!(taste_tag(&fresh("meat", 0.8)), "raw");
}

#[test]
fn feeding_unconscious_refused() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    f.beings.push(FoodBeing {
        id: TargetRef::Actor(ActorId::Person(PersonId(2))),
        person: true,
        alive: true,
        conscious: false,
        lactating: false,
        infant: false,
        tame: false,
        tied: false,
        species: None,
        diet: None,
        consent: None,
        owner: None,
        at: Where::Near,
    });
    let e = judge(
        &FoodFrame::new("feed").with(Role::Patient, item(1)).with(
            Role::Recipient,
            TargetRef::Actor(ActorId::Person(PersonId(2))),
        ),
        &f,
    )
    .unwrap_err();
    assert_eq!(e.code, "cannot_swallow");
}

/// How far a food is, is read from all germs that ever grew in it, the dead ones too.
#[test]
fn the_rot_is_read_from_the_germs() {
    let key = |germs: f64| grown("meat", 1.0, germs).lump.rot().key();
    assert_eq!(key(2.9e-6), "fresh");
    assert_eq!(key(3.1e-6), "stale");
    assert_eq!(key(3.1e-5), "spoiled");
    assert_eq!(key(3.1e-4), "rotten");
    let mut boiled = grown("meat", 1.0, 3.1e-4);
    let dead = boiled.lump.stuff.remove("germs").unwrap();
    boiled.lump.stuff.insert("germ_remains".into(), dead);
    assert!(boiled.keys().contains(&"rotten".to_string()));
}

#[test]
fn fermenting_needs_warmth() {
    let dough = fresh("dough", 1.0);
    assert!(ferment_hours(&dough, 5.0).is_none());
    assert!((ferment_hours(&dough, 28.0).unwrap() - 4.0).abs() < 1e-9);
    assert!(ferment_hours(&dough, 18.0).unwrap() > 4.0);
    assert!(ferment_hours(&fresh("meat", 1.0), 28.0).is_none());
}

#[test]
fn skill_speeds_work_and_long_acts_are_processes() {
    let mut f = with_tool(
        with_food(base(), 1, "meat", Where::Near, 2.0),
        2,
        "knife",
        Where::Hand,
    );
    f.actor.craft = 10.0;
    let slow = judge(&FoodFrame::new("cut"), &f).unwrap().cost.active_s;
    f.actor.craft = 90.0;
    let fast = judge(&FoodFrame::new("cut"), &f).unwrap().cost.active_s;
    assert!(fast < slow);
    f.step_s = Some(3.0);
    assert!(judge(&FoodFrame::new("cut"), &f).unwrap().cost.process);
}

#[test]
fn same_inputs_identical_result() {
    let f = fire(
        with_tool(
            with_food(
                with_food(base(), 1, "meat", Where::Near, 0.5),
                2,
                "water",
                Where::Near,
                3.0,
            ),
            3,
            "small_pot",
            Where::Near,
        ),
        "hearth",
    );
    let f = done_in(f, 1, CookMethod::Boil, 1200.0);
    let fr = FoodFrame::new("boil").with(Role::Patient, item(1));
    let d = KeyedDice::new(
        we_core::rng::Stream::root(we_core::id::WorldSeed(7)),
        me(),
        3,
    );
    let a = outcome(&judge(&fr, &f).unwrap(), Some(Degree::Success), &f, &d);
    let b = outcome(&judge(&fr, &f).unwrap(), Some(Degree::Success), &f, &d);
    assert_eq!(a, b);
}

#[test]
fn owner_other_is_qualified_not_refused() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    f.things[0].owner = Some(ActorId::Person(PersonId(9)));
    let v = judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap();
    assert_eq!(v.quals.len(), 1);
    assert_eq!(v.quals[0].key, "consume");
}

#[test]
fn offer_ranks_eating_when_hungry() {
    let mut f = fire(with_food(base(), 1, "bread", Where::Hand, 0.8), "hearth");
    f.actor.hunger = 8.0;
    let rows = offer(&f, 10);
    assert!(!rows.is_empty());
    assert_eq!(rows[0].class, "eat");
}

/// The effects of a successful act with the later ones of its process.
fn all_effects(
    cls: &str,
    f: &FoodFacts,
    amount: Option<Amount>,
    dice: &dyn Dice,
) -> Vec<MatEffect> {
    let mut frame = FoodFrame::new(cls).with(Role::Patient, item(1));
    frame.amount = amount;
    let v = judge(&frame, f).unwrap_or_else(|e| panic!("{cls}: {}", e.code));
    assert_eq!(v.class, cls);
    let mut out = Vec::new();
    for e in outcome(&v, Some(Degree::Success), f, dice).effects {
        match e {
            MatEffect::Process { then, .. } => out.extend(then),
            e => out.push(e),
        }
    }
    out
}

/// Thing 1 after an act.
struct Worked {
    food: Foodstuff,
    /// What was cut off it.
    parts: Vec<(String, Lump)>,
    /// The media it was laid into, with the seconds.
    heats: Vec<(String, f64)>,
}

/// Does the operations of an act on thing 1 as `we_world::matter` does them. What the heat makes of the matter in its
/// time is said by the laws there and not here.
fn worked(cls: &str, f: &FoodFacts) -> Worked {
    let mut w = Worked {
        food: f.things[0].food.clone().unwrap(),
        parts: Vec::new(),
        heats: Vec::new(),
    };
    for op in ops(&all_effects(cls, f, None, &NoDice)) {
        let lump = &mut w.food.lump;
        match op {
            MatterOp::Mark { add, remove } => {
                lump.marks.retain(|m| !remove.contains(m));
                lump.marks.extend(add);
            }
            MatterOp::Heat {
                medium,
                seconds,
                into,
                marks,
                ..
            } => {
                w.heats.push((medium, seconds));
                lump.marks.extend(marks);
                w.food.food = into.unwrap_or(w.food.food);
            }
            MatterOp::Cut { pieces, left } => {
                let shares: Vec<_> = pieces.iter().map(|p| (p.share, p.kinds.clone())).collect();
                let cut = lump.cut(&shares).expect("shares of what is there");
                w.parts.extend(pieces.into_iter().map(|p| p.spec).zip(cut));
                w.food.food = left.unwrap_or(w.food.food);
            }
            MatterOp::Become { spec, marks } => {
                lump.marks.extend(marks);
                w.food.food = spec;
            }
            MatterOp::Pour { from, kg } => {
                let from = from.map_or("water", |id| {
                    let thing = f.thing(&id).and_then(|t| t.food.as_ref());
                    thing.expect("a food is poured").food.as_str()
                });
                lump.pour(fresh(from, kg).lump);
            }
            MatterOp::Swallow { kg } => {
                lump.take(kg / lump.kg(), &BTreeMap::new());
            }
        }
    }
    w
}

fn need_of(effects: &[MatEffect], want: NeedKind) -> f64 {
    effects
        .iter()
        .filter_map(|e| {
            if let MatEffect::Need { need, delta, .. } = e {
                (*need == want).then_some(*delta)
            } else {
                None
            }
        })
        .sum()
}

fn eaten_kg(effects: &[MatEffect], thing: u64) -> f64 {
    effects
        .iter()
        .filter_map(|e| {
            if let MatEffect::Matter {
                thing: t,
                op: MatterOp::Swallow { kg },
            } = e
            {
                (*t == item(thing)).then_some(*kg)
            } else {
                None
            }
        })
        .sum()
}

#[track_caller]
fn near(a: f64, b: f64, eps: f64) {
    assert!((a - b).abs() <= eps, "{a} is not {b}");
}

/// Who dries, smokes or roasts lays the food into the heat and takes nothing of it: what goes, the laws take.
#[test]
fn what_is_dried_or_cooked_is_only_laid_into_the_heat() {
    let meat = with_food(base(), 1, "meat", Where::Near, 1.0);
    let same = |w: &Worked| {
        assert_eq!(w.food.food, "meat");
        assert_eq!(w.food.lump.stuff, fresh("meat", 1.0).lump.stuff);
    };
    // In the shade the air dries it as fast as it can.
    let hung = worked("dry", &meat);
    same(&hung);
    assert!(hung.heats.is_empty() && hung.food.has("hung"));
    let at_fire = done_in(
        done_in(fire(meat, "campfire"), 1, CookMethod::Smoke, 7200.0),
        1,
        CookMethod::Roast,
        1800.0,
    );
    for (cls, medium, s) in [
        ("dry", "warm", 90_000.0),
        ("smoke", "smoke", 7200.0),
        ("roast", "roast", 1800.0),
    ] {
        let w = worked(cls, &at_fire);
        same(&w);
        assert_eq!(w.heats, [(medium.to_string(), s)], "{cls}");
    }
}

/// What a knife, a churn or a hammer takes off lies beside what is left: to the grain nothing comes and nothing goes.
#[test]
fn what_is_cut_off_is_missing_in_the_rest() {
    for (cls, food, parts, left) in [
        ("butcher", "carcass", 4, "meat"),
        ("gut", "fish", 1, "fish"),
        ("peel", "turnip", 1, "turnip"),
        ("crack", "nuts", 1, "nuts"),
        ("churn", "milk", 1, "soured_milk"),
    ] {
        let mut f = with_food(base(), 1, food, Where::Near, 3.0);
        for (n, tool) in ["knife", "stone", "butter_churn"].into_iter().enumerate() {
            f = with_tool(f, 2 + n as u64, tool, Where::Near);
        }
        let before = f.things[0].food.as_ref().unwrap().lump.clone();
        let w = worked(cls, &f);
        assert_eq!(
            (w.parts.len(), w.food.food.as_str()),
            (parts, left),
            "{cls}"
        );
        for (kind, all) in &before.stuff {
            let off: Grain = w
                .parts
                .iter()
                .filter_map(|(_, lump)| lump.stuff.get(kind).copied())
                .sum();
            let rest = w.food.lump.stuff.get(kind).copied().unwrap_or_default();
            assert_eq!(off + rest, *all, "{cls}: {kind}");
        }
        assert!(w.parts.iter().all(|(_, lump)| lump.kg() > 0.0), "{cls}");
    }
}

/// Water makes food heavier and never richer.
#[test]
fn what_takes_water_keeps_its_energy() {
    let wet = |food: &str, water: f64, vessel: &str| {
        with_tool(
            with_food(
                with_food(base(), 1, food, Where::Near, 1.0),
                2,
                "water",
                Where::Near,
                water,
            ),
            3,
            vessel,
            Where::Near,
        )
    };
    let dough = worked("mix", &wet("flour", 5.0, "bowl")).food;
    assert_eq!(dough.food, "dough");
    near(dough.lump.kg(), 1.65, 1e-9);
    near(dough.lump.kcal(), 3455.0, 1e-3);

    let mut oven = done_in(fire(base(), "oven"), 1, CookMethod::Bake, 2400.0);
    let kg = dough.lump.kg();
    oven.things
        .push(FoodThing::food(item(1), dough, Where::Near, kg));
    let bread = worked("bake", &oven);
    assert_eq!(bread.food.food, "bread");
    assert_eq!(bread.heats, [("bake".to_string(), 2400.0)]);
    near(bread.food.lump.kcal(), 3455.0, 1e-3);

    let grain = fire(wet("grain", 3.0, "small_pot"), "campfire");
    let porridge = worked("boil", &done_in(grain, 1, CookMethod::Boil, 1500.0)).food;
    assert_eq!(porridge.food, "porridge");
    near(porridge.lump.kg(), 4.0, 1e-9);
    near(porridge.lump.kcal(), fresh("grain", 1.0).lump.kcal(), 1e-3);

    let mead = worked("ferment", &wet("honey", 3.0, "barrel")).food;
    assert_eq!(mead.food, "mead");
    assert!(mead.has("fermented") && !mead.has("fermenting"));
    near(mead.lump.kg(), 4.0, 1e-9);
    near(mead.lump.kcal(), fresh("honey", 1.0).lump.kcal(), 1e-3);
}

#[test]
fn too_little_water_makes_no_porridge_and_no_dough() {
    let short = |food: &str, kg: f64| {
        let f = fire(
            with_tool(
                with_food(
                    with_food(base(), 1, food, Where::Near, 1.0),
                    2,
                    "water",
                    Where::Near,
                    kg,
                ),
                3,
                "cauldron",
                Where::Near,
            ),
            "campfire",
        );
        done_in(f, 1, CookMethod::Boil, 1500.0)
    };
    let judged = |cls: &str, f: &FoodFacts| {
        judge(&FoodFrame::new(cls).with(Role::Patient, item(1)), f)
            .map(|v| v.class)
            .map_err(|e| e.code)
    };
    assert_eq!(
        judged("boil", &short("grain", 2.0)),
        Err("no_water".to_string())
    );
    assert_eq!(judged("boil", &short("grain", 3.0)), Ok("boil".to_string()));
    assert_eq!(
        judged("mix", &short("flour", 0.5)),
        Err("no_water".to_string())
    );
    let mut brook = short("grain", 2.0);
    brook.place.water = true;
    assert_eq!(judged("boil", &brook), Ok("boil".to_string()));
}

/// A household's food cooked is another dish of the same matter.
#[test]
fn cooked_groceries_keep_their_energy() {
    let f = fire(
        with_food(base(), 1, "groceries", Where::Near, 1.5),
        "campfire",
    );
    let portions = worked("roast", &done_in(f, 1, CookMethod::Roast, 1800.0)).food;
    assert_eq!(portions.food, "portion");
    assert_eq!(portions.lump.stuff, fresh("groceries", 1.5).lump.stuff);
}

/// Many tastes are the whole loaf: what leaves it is in the body, and no more than that.
#[test]
fn many_tastes_eat_the_loaf() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 0.1);
    let (mut left, mut kcal, mut ml) = (0.1, 0.0, 0.0);
    for _ in 0..10 {
        f.things[0].mass_kg = Some(left);
        let e = all_effects("taste", &f, None, &NoDice);
        kcal += need_of(&e, NeedKind::Kcal);
        ml += need_of(&e, NeedKind::FoodMl);
        left -= eaten_kg(&e, 1);
    }
    near(left, 0.0, 1e-9);
    near(kcal, 247.5, 1e-3);
    near(ml, 38.0, 1e-3);
}

#[test]
fn a_stomach_takes_no_more_than_its_room() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 1.0);
    f.actor.room_kcal = Some(100.0);
    let e = all_effects("eat", &f, None, &NoDice);
    near(eaten_kg(&e, 1), 100.0 / 2475.0, 1e-6);
    near(need_of(&e, NeedKind::Kcal), 100.0, 1e-9);
    near(need_of(&e, NeedKind::FoodMl), 380.0 * 100.0 / 2475.0, 1e-3);
    f.actor.room_kcal = Some(0.0);
    assert_eq!(
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "sated"
    );
    assert!(
        judge(&FoodFrame::new("taste").with(Role::Patient, item(1)), &f).is_ok(),
        "a taste is not a meal"
    );
}

/// No fire takes the poison out of a toxic mushroom, and a sound one that is cooked harms nobody.
#[test]
fn boiling_does_not_mend_a_toxic_mushroom() {
    let sound = fresh("mushrooms", 0.2);
    let mut toxic = sound.clone();
    toxic.lump.marks.insert("poisonous".into());
    let boiled = |s: &Foodstuff| {
        let mut f = fire(with_tool(base(), 3, "small_pot", Where::Near), "campfire");
        f.place.water = true;
        f.things
            .insert(0, FoodThing::food(item(1), s.clone(), Where::Near, 0.2));
        worked("boil", &done_in(f, 1, CookMethod::Boil, 600.0)).food
    };
    assert!(boiled(&toxic).has("poisonous") && boiled(&toxic).has("boiled"));
    assert_eq!(food_risk_permille(&boiled(&toxic), 0.2), 800);
    let dice = FixedDice::new()
        .with_die(":ill", 800)
        .with_die(":sev", 100)
        .with_die(":onset", 1);
    let eat = |s: Foodstuff| {
        let mut f = base();
        f.things.push(FoodThing::food(item(1), s, Where::Hand, 0.2));
        all_effects("eat", &f, None, &dice)
            .into_iter()
            .find_map(|e| {
                if let MatEffect::Poison { poison, .. } = e {
                    Some(poison.agent)
                } else {
                    None
                }
            })
    };
    assert_eq!(eat(boiled(&toxic)), Some(PoisonAgent::Toxic));
    assert_eq!(eat(toxic), Some(PoisonAgent::Toxic));
    assert_eq!(eat(boiled(&sound)), None);
}

#[test]
fn a_people_eats_by_its_diet() {
    let eats = |diet: Option<&str>, food: &str| {
        let mut f = with_food(base(), 1, food, Where::Hand, 0.4);
        f.actor.diet = diet.map(String::from);
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .map(|_| ())
            .map_err(|e| e.code)
    };
    assert_eq!(
        eats(Some("carnivore"), "bread"),
        Err("wrong_diet".to_string())
    );
    assert_eq!(eats(Some("carnivore"), "meat"), Ok(()));
    assert_eq!(eats(Some("carnivore"), "portion"), Ok(()));
    assert_eq!(eats(None, "bread"), Ok(()));
    // Every diet the world knows has something to eat.
    let tools = &data().tools;
    for d in [
        "herbivore",
        "carnivore",
        "omnivore",
        "fungivore",
        "filter",
        "chemotroph",
    ] {
        assert!(tools.diet.get(d).is_some_and(|set| !set.is_empty()), "{d}");
        assert_eq!(eats(Some(d), "portion"), Ok(()), "{d}");
    }
    for (name, c) in &we_contracts::animals::table().given {
        assert!(tools.diet.contains_key(c.diet()), "{name}");
    }
}

/// What is drunk is measured: of a thing its water, of the place the mass that is named.
#[test]
fn a_drink_is_measured() {
    let drink = |food: &str| {
        all_effects(
            "drink",
            &with_food(base(), 1, food, Where::Hand, 1.0),
            None,
            &NoDice,
        )
    };
    near(need_of(&drink("milk"), NeedKind::ItemMl), 218.75, 1e-3);
    let mead = drink("mead");
    near(need_of(&mead, NeedKind::ItemMl), 220.0, 1e-3);
    assert!(
        mead.iter().any(
            |e| matches!(e, MatEffect::Intox { ethanol_g, .. } if (*ethanol_g - 17.5).abs() < 1e-9)
        ),
        "{mead:?}"
    );
    let mut brook = base();
    brook.place.water = true;
    let from_place = |amount: Option<Amount>| {
        let frame = FoodFrame {
            amount,
            ..FoodFrame::new("drink")
        };
        need_of(
            &outcome(&judge(&frame, &brook).unwrap(), None, &brook, &NoDice).effects,
            NeedKind::Ml,
        )
    };
    near(from_place(Some(Amount::Kg(0.9))), 900.0, 1e-9);
    near(from_place(None), 250.0, 1e-9);
}

/// Foul water is told once, and the body alone rolls what it does.
#[test]
fn water_is_not_rolled_twice() {
    let dice = FixedDice::new()
        .with_die(":ill", 1)
        .with_die(":sev", 1)
        .with_die(":onset", 1);
    let rows = |e: &[MatEffect]| {
        (
            e.iter()
                .filter(|x| matches!(x, MatEffect::FoulWater { .. }))
                .count(),
            e.iter()
                .filter(|x| matches!(x, MatEffect::Poison { .. }))
                .count(),
        )
    };
    let mut brook = base();
    brook.place.water = true;
    brook.place.water_clean = false;
    let out = outcome(
        &judge(&FoodFrame::new("drink"), &brook).unwrap(),
        None,
        &brook,
        &dice,
    );
    assert_eq!(rows(&out.effects), (1, 0));
    let mut jar = with_food(brook, 1, "water", Where::Hand, 1.0);
    assert_eq!(rows(&all_effects("drink", &jar, None, &dice)), (1, 0));
    let water = jar.things[0].food.as_mut().unwrap();
    water.lump.marks.insert("boiled".into());
    assert_eq!(rows(&all_effects("drink", &jar, None, &dice)), (0, 0));
}

/// Only the mouthful of this minute can be spat out.
#[test]
fn spitting_out_takes_half_of_a_fresh_poison() {
    let cut = |from_min: Option<i64>| {
        let mut f = base();
        f.now_min = 1000;
        f.actor.mouth_has = Some(item(1));
        f.actor.poison = from_min.map(|from_min| FoodPoison {
            agent: PoisonAgent::Raw,
            severity: PoisonSeverity::Mild,
            onset_min: 360,
            duration_min: 1440,
            fluid_ml: 800.0,
            from_min,
            food: "meat".into(),
        });
        let v = judge(&FoodFrame::new("spit"), &f).unwrap();
        outcome(&v, None, &f, &NoDice)
            .effects
            .into_iter()
            .find_map(|e| {
                if let MatEffect::PoisonCut { share, .. } = e {
                    Some(share)
                } else {
                    None
                }
            })
    };
    assert_eq!(cut(Some(1000)), Some(0.5));
    assert_eq!(cut(Some(970)), None);
    assert_eq!(cut(None), None);
}

#[test]
fn smelling_the_bread_of_another_is_no_harm_to_him() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    f.things[0].owner = Some(ActorId::Person(PersonId(9)));
    let v = judge(&FoodFrame::new("sniff").with(Role::Patient, item(1)), &f).unwrap();
    assert!(v.quals.is_empty(), "{:?}", v.quals);
    let out = outcome(&v, Some(Degree::Success), &f, &NoDice);
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Perceived { thing: Some(t), tag, .. } if *t == item(1) && tag == "fresh")), "{:?}", out.effects);
}
