use super::*;
use crate::common::*;
use we_contracts::actions::{EntityId, TargetRef};
use we_contracts::scales::Role;
use we_core::id::{ActorId, CreatureId, ItemId, PersonId};
use we_core::scale::Degree;

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}
fn item(n: u64) -> EntityId {
    TargetRef::Item(ItemId(n))
}
fn base() -> FoodFacts {
    FoodFacts::new(FoodActor::human(me()))
}
fn with_food(mut f: FoodFacts, n: u64, food: &str, at: Where, kg: f64) -> FoodFacts {
    f.things
        .push(FoodThing::food(item(n), new_state(food, &[], 0.0), at, kg));
    f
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
    assert_eq!(d.foods.len(), 38);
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
    assert!(out
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::FoodSet { state, .. } if state.has(FoodLabel::Sliced))));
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
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &ok).unwrap();
    assert!(v.cost.passive_s > 0.0);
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
    assert!(proc_then
        .iter()
        .any(|e| matches!(e, MatEffect::Made(m) if m.spec == "porridge")));
}

#[test]
fn fry_without_pan_falls_back_to_roast() {
    let f = fire(with_food(base(), 1, "meat", Where::Near, 0.5), "campfire");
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
fn world_beast_diets_are_bridged() {
    // s12 3.1.1: graze/seeds -> herbivore, prey -> carnivore.
    let mut f = with_food(base(), 1, "meat", Where::Near, 0.5);
    f.actor = FoodActor::beast(ActorId::Creature(CreatureId(9)), "graze");
    assert_eq!(
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "wrong_diet"
    );
    f.actor.diet = Some("seeds".into());
    assert_eq!(
        judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f)
            .unwrap_err()
            .code,
        "wrong_diet"
    );
    f.actor.diet = Some("prey".into());
    assert!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).is_ok());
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
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &f).unwrap();
    let out = outcome(&v, Some(Degree::Fumble), &f, &NoDice);
    assert_eq!(out.kind, "injury_burn");
    assert!(out
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Wound { kind, .. } if kind == "burn")));
}

#[test]
fn eat_gives_kcal_and_consumes() {
    let f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    let v = judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap();
    let out = outcome(&v, None, &f, &NoDice);
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Need { need: NeedKind::Kcal, delta, .. } if (*delta - 2120.0).abs() < 1e-9)));
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Need { need: NeedKind::FoodMl, delta, .. } if (*delta - 288.0).abs() < 1e-9)));
    assert!(out
        .effects
        .iter()
        .any(|e| matches!(e, MatEffect::Consumed { .. })));
}

#[test]
fn raw_meat_poisons_deterministically_and_cooked_meat_has_no_raw_risk() {
    let raw = new_state("meat", &[], 0.0);
    assert_eq!(food_risk_permille(&raw, 1.0), 150);
    let dice = FixedDice::new()
        .with_die(":ill", 10)
        .with_die(":sev", 50)
        .with_die(":onset", 1);
    let p = roll_poison(&dice, "", &raw, 1.0, 100).unwrap();
    assert_eq!(p.agent, PoisonAgent::Raw);
    assert_eq!(p.severity, PoisonSeverity::Mild);
    assert_eq!(p.onset_min, 360);
    let cooked = cook_apply(&raw, CookMethod::Roast, 1.0).state;
    assert_eq!(food_risk_permille(&cooked, 1.0), 0);
    assert!(roll_poison(&NoDice, "", &raw, 1.0, 0).is_none());
}

#[test]
fn spoiled_food_tastes_spoiled() {
    let mut s = new_state("bread", &[], 1.2);
    assert_eq!(food_level(&s), SpoilLevel::Spoiled);
    assert_eq!(taste_tag(&s), "spoiled");
    s.spoil = 0.1;
    assert_eq!(taste_tag(&s), "fresh");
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

#[test]
fn cold_slows_spoilage_salt_and_drying_extend_life() {
    let s = new_state("meat", &[], 0.0);
    let warm = food_age(&s, 10.0, 25.0);
    let cold = food_age(&s, 10.0, 4.0);
    assert!(cold.spoil < warm.spoil);
    let salted = new_state("meat", &[FoodLabel::Salted], 0.0);
    let dried = new_state("meat", &[FoodLabel::Dried], 0.0);
    assert!(life_h(&salted) > life_h(&s) && life_h(&dried) > life_h(&salted));
}

#[test]
fn milk_sours() {
    let s = new_state("milk", &[], 0.0);
    let aged = food_age(&s, 48.0, 20.0);
    assert_eq!(aged.food, "soured_milk");
    assert!(aged.has(FoodLabel::Fermented));
    let boiled = new_state("milk", &[FoodLabel::Boiled], 0.0);
    assert_eq!(food_age(&boiled, 48.0, 20.0).food, "milk");
}

#[test]
fn spoil_level_thresholds() {
    let lv = |x| food_level(&new_state("meat", &[], x));
    assert_eq!(lv(0.59), SpoilLevel::Fresh);
    assert_eq!(lv(0.6), SpoilLevel::Stale);
    assert_eq!(lv(1.0), SpoilLevel::Spoiled);
    assert_eq!(lv(1.6), SpoilLevel::Rotten);
}

#[test]
fn cook_time_grows_with_mass_and_fermenting_needs_warmth() {
    let s = new_state("meat", &[], 0.0);
    let a = cook_minutes(&s, CookMethod::Roast, 0.5, None).unwrap();
    let b = cook_minutes(&s, CookMethod::Roast, 2.0, None).unwrap();
    assert!(b > a);
    let dough = new_state("dough", &[], 0.0);
    assert!(ferment_hours(&dough, 5.0).is_none());
    assert!((ferment_hours(&dough, 28.0).unwrap() - 4.0).abs() < 1e-9);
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

/// State and mass of thing 1 after the act: the made thing, or the changed one.
fn after(cls: &str, f: &FoodFacts) -> (FoodState, f64) {
    let mut state = f.things[0].food.clone().unwrap();
    let mut kg = f.things[0].mass();
    for e in all_effects(cls, f, None, &NoDice) {
        match e {
            MatEffect::Made(m) => {
                kg = m.kg;
                state = m.food.expect("a made food has its state");
            }
            MatEffect::FoodSet { state: s, .. } => state = s,
            MatEffect::Num { key, value, .. } if key == "mass_kg" => kg = value,
            _ => {}
        }
    }
    (state, kg)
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
            if let MatEffect::Consumed {
                thing: t,
                kg: Some(kg),
                ..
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

/// Drying, smoking and roasting take water away and leave the energy, but for the fat that drips off.
#[test]
fn what_loses_water_keeps_its_energy() {
    let meat = with_food(base(), 1, "meat", Where::Near, 1.0);
    let (dried, kg) = after("dry", &meat);
    near(kg, 0.48, 1e-9);
    near(dried.kcal_kg * kg, 2000.0, 1e-6);
    near(dried.dry_share, 0.35 / 0.48, 1e-9);
    let at_fire = fire(meat, "campfire");
    let (smoked, kg) = after("smoke", &at_fire);
    near(kg, 0.6, 1e-9);
    near(smoked.kcal_kg * kg, 2000.0, 1e-6);
    let (roasted, kg) = after("roast", &at_fire);
    near(kg, 0.75, 1e-9);
    near(roasted.kcal_kg * kg, 1800.0, 1e-6);
}

/// Water makes food heavier and never richer.
#[test]
fn what_takes_water_keeps_its_energy() {
    let flour = with_tool(
        with_food(
            with_food(base(), 1, "flour", Where::Near, 1.0),
            2,
            "water",
            Where::Near,
            5.0,
        ),
        3,
        "bowl",
        Where::Near,
    );
    let (dough, dough_kg) = after("mix", &flour);
    assert_eq!(dough.food, "dough");
    near(dough_kg, 1.65, 1e-9);
    near(dough.kcal_kg * dough_kg, 3640.0, 1e-6);
    near(
        eaten_kg(&all_effects("mix", &flour, None, &NoDice), 2),
        0.65,
        1e-9,
    );

    let mut oven = fire(base(), "oven");
    oven.things
        .push(FoodThing::food(item(1), dough, Where::Near, dough_kg));
    let (bread, bread_kg) = after("bake", &oven);
    assert_eq!(bread.food, "bread");
    near(bread_kg, 1.4025, 1e-9);
    near(bread.kcal_kg * bread_kg, 3640.0, 1e-6);

    let grain = fire(
        with_tool(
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
        ),
        "campfire",
    );
    let (porridge, kg) = after("boil", &grain);
    assert_eq!(porridge.food, "porridge");
    near(kg, 4.0, 1e-9);
    near(porridge.kcal_kg * kg, 3400.0, 1e-6);

    let honey = with_tool(
        with_food(
            with_food(base(), 1, "honey", Where::Near, 1.0),
            2,
            "water",
            Where::Near,
            3.0,
        ),
        3,
        "barrel",
        Where::Near,
    );
    let (mead, kg) = after("ferment", &honey);
    assert_eq!(mead.food, "mead");
    near(kg, 4.0, 1e-9);
    near(mead.kcal_kg * kg, 2800.0, 1e-6);
    near(
        eaten_kg(&all_effects("ferment", &honey, None, &NoDice), 2),
        3.0,
        1e-9,
    );
}

#[test]
fn too_little_water_makes_no_porridge_and_no_dough() {
    let short = |food: &str, kg: f64| {
        fire(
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
        )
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

/// A household's food cooked is lighter and holds what it held.
#[test]
fn cooked_groceries_keep_their_energy() {
    let f = fire(
        with_food(base(), 1, "groceries", Where::Near, 1.5),
        "campfire",
    );
    let (portions, kg) = after("roast", &f);
    assert_eq!(portions.food, "portion");
    near(kg, 1.2, 1e-9);
    near(portions.kcal_kg * kg, 2100.0, 1e-6);
}

/// Ten tastes of a tenth are the whole loaf: what leaves it is in the body.
#[test]
fn ten_tastes_eat_the_loaf() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    let (mut left, mut kcal) = (0.8, 0.0);
    for _ in 0..10 {
        f.things[0].mass_kg = Some(left);
        let e = all_effects("taste", &f, None, &NoDice);
        kcal += need_of(&e, NeedKind::Kcal);
        left -= eaten_kg(&e, 1);
    }
    near(left, 0.0, 1e-9);
    near(kcal, 2120.0, 1e-6);
}

#[test]
fn a_stomach_takes_no_more_than_its_room() {
    let mut f = with_food(base(), 1, "bread", Where::Hand, 1.0);
    f.actor.room_kcal = Some(100.0);
    let e = all_effects("eat", &f, None, &NoDice);
    near(eaten_kg(&e, 1), 100.0 / 2650.0, 1e-9);
    near(need_of(&e, NeedKind::Kcal), 100.0, 1e-9);
    near(need_of(&e, NeedKind::FoodMl), 14.0, 1e-9);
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
    let sound = new_state("mushrooms", &[], 0.0);
    let toxic = FoodState {
        poisonous: true,
        ..sound.clone()
    };
    let boiled = |s: &FoodState| cook_apply(s, CookMethod::Boil, 1.0).state;
    assert!(boiled(&toxic).poisonous);
    assert_eq!(food_risk_permille(&boiled(&toxic), 1.0), 800);
    let dice = FixedDice::new()
        .with_die(":ill", 800)
        .with_die(":sev", 100)
        .with_die(":onset", 1);
    let eat = |s: FoodState| {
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
    for d in tools.beast_diet.values() {
        assert!(tools.diet.contains_key(d), "{d}");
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
    near(need_of(&drink("milk"), NeedKind::ItemMl), 220.0, 1e-9);
    let mead = drink("mead");
    near(need_of(&mead, NeedKind::ItemMl), 220.0, 1e-9);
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
    jar.things[0].food = Some(new_state("water", &[FoodLabel::Boiled], 0.0));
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

/// The time after the souring belongs to the soured milk, in one long step as in many short ones.
#[test]
fn souring_keeps_the_time() {
    let milk = new_state("milk", &[], 0.0);
    let one = food_age(&milk, 24.0, 20.0);
    let mut many = milk;
    for _ in 0..4 {
        many = food_age(&many, 6.0, 20.0);
    }
    for s in [&one, &many] {
        assert_eq!(s.food, "soured_milk");
        near(s.spoil, 12.0 / 216.0, 1e-9);
    }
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
