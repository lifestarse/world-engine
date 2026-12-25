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
    f.things.push(FoodThing::food(item(n), new_state(food, &[], 0.0), at, kg));
    f
}
fn with_tool(mut f: FoodFacts, n: u64, tool: &str, at: Where) -> FoodFacts {
    f.things.push(FoodThing::tool(item(n), tool, at));
    f
}
fn fire(mut f: FoodFacts, kind: &str) -> FoodFacts {
    f.place.heat.push(HeatSrc { kind: kind.into(), lit: true });
    f
}

#[test]
fn tables_validate() {
    let d = data();
    assert_eq!(d.foods.len(), 35);
    assert_eq!(d.classes.len(), 40);
    assert!(d.validate().is_empty(), "{:?}", d.validate());
}

#[test]
fn cut_needs_edge_and_binds_held_knife() {
    let f = with_food(base(), 1, "meat", Where::Near, 1.0);
    let e = judge(&FoodFrame::new("cut"), &f).unwrap_err();
    assert_eq!(e.code, "no_edge");
    let f = with_tool(with_tool(f, 2, "sword", Where::Near), 3, "knife", Where::Hand);
    let v = judge(&FoodFrame::new("cut"), &f).unwrap();
    assert_eq!(v.frame.roles.get(&Role::Instrument), Some(&Bind::Entity(item(3))));
    let out = outcome(&v, Some(Degree::Success), &f, &NoDice);
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::FoodSet { state, .. } if state.has(FoodLabel::Sliced))));
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Trace { kind, .. } if kind == "offcuts")));
}

#[test]
fn cannot_slice_water() {
    let f = with_tool(with_food(base(), 1, "water", Where::Hand, 1.0), 2, "knife", Where::Hand);
    let e = judge(&FoodFrame::new("cut").with(Role::Patient, item(1)), &f).unwrap_err();
    assert_eq!(e.code, "not_sliceable");
}

#[test]
fn both_hands_on_a_two_handed_tool_are_usable_for_the_act() {
    // s11 8.4: a held thing of the act frees every hand that holds it.
    let kneaded = |grips: u8| {
        let mut f = with_tool(with_food(base(), 1, "dough", Where::Near, 0.5), 2, "plank", Where::Hand);
        f.actor.hands_free = 0;
        f.things[1].grips = grips;
        judge(&FoodFrame::new("knead").with(Role::Patient, item(1)).with(Role::Instrument, item(2)), &f).map(|v| v.class).map_err(|e| e.code)
    };
    assert_eq!(kneaded(2), Ok("knead".to_string()));
    assert_eq!(kneaded(1), Err("hands_busy".to_string()));
}

#[test]
fn boil_needs_heat_pot_water_and_candle_is_not_enough() {
    let f = with_tool(with_food(with_food(base(), 1, "grain", Where::Near, 1.0), 2, "water", Where::Near, 3.0), 3, "small_pot", Where::Near);
    assert_eq!(judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &f).unwrap_err().code, "no_heat");
    let fc = fire(f.clone(), "candle");
    assert_eq!(judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &fc).unwrap_err().code, "heat_wrong");
    let ok = fire(f, "campfire");
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &ok).unwrap();
    assert!(v.cost.passive_s > 0.0);
    // boiling grain makes porridge as a process
    let out = outcome(&v, Some(Degree::Success), &ok, &NoDice);
    let proc_then = out.effects.iter().find_map(|e| match e { MatEffect::Process { then, .. } => Some(then.clone()), _ => None }).unwrap();
    assert!(proc_then.iter().any(|e| matches!(e, MatEffect::Made(m) if m.spec == "porridge")));
}

#[test]
fn fry_without_pan_falls_back_to_roast() {
    let f = fire(with_food(base(), 1, "meat", Where::Near, 0.5), "campfire");
    let v = judge(&FoodFrame::new("fry").with(Role::Patient, item(1)), &f).unwrap();
    assert_eq!(v.class, "roast");
}

#[test]
fn beast_eats_but_cannot_cut_and_herbivore_refuses_meat() {
    let mut f = with_tool(with_food(base(), 1, "meat", Where::Near, 0.5), 2, "knife", Where::Near);
    f.actor = FoodActor::beast(ActorId::Creature(CreatureId(9)), "carnivore");
    assert!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).is_ok());
    assert_eq!(judge(&FoodFrame::new("cut").with(Role::Patient, item(1)), &f).unwrap_err().code, "no_hands");
    f.actor.diet = Some("herbivore".into());
    assert_eq!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap_err().code, "wrong_diet");
}

#[test]
fn world_beast_diets_are_bridged() {
    // s12 3.1.1: graze/seeds -> herbivore, prey -> carnivore.
    let mut f = with_food(base(), 1, "meat", Where::Near, 0.5);
    f.actor = FoodActor::beast(ActorId::Creature(CreatureId(9)), "graze");
    assert_eq!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap_err().code, "wrong_diet");
    f.actor.diet = Some("seeds".into());
    assert_eq!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap_err().code, "wrong_diet");
    f.actor.diet = Some("prey".into());
    assert!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).is_ok());
}

#[test]
fn out_of_reach_refused() {
    let f = with_food(base(), 1, "bread", Where::Far, 0.8);
    assert_eq!(judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap_err().code, "out_of_reach");
}

#[test]
fn milking_needs_lactating_beast() {
    let mut f = with_tool(base(), 2, "milk_pail", Where::Hand);
    let cow = FoodBeing { id: TargetRef::Actor(ActorId::Creature(CreatureId(5))), person: false, alive: true, conscious: true, lactating: false, infant: false, tame: true, tied: true, species: Some("cow".into()), diet: Some("herbivore".into()), consent: None, owner: None, at: Where::Near };
    f.beings.push(cow.clone());
    let e = judge(&FoodFrame::new("milk"), &f).unwrap_err();
    assert_eq!(e.code, "no_milk");
    assert!(e.attempted);
    f.beings[0].lactating = true;
    let v = judge(&FoodFrame::new("milk"), &f).unwrap();
    let out = outcome(&v, Some(Degree::Success), &f, &NoDice);
    let litres = out.effects.iter().find_map(|e| match e { MatEffect::Made(m) if m.spec == "milk" => Some(m.kg), _ => None }).unwrap();
    assert!((litres - 6.0).abs() < 1e-9);
}

#[test]
fn boil_can_burn_and_injure() {
    let f = fire(with_tool(with_food(with_food(base(), 1, "meat", Where::Near, 0.5), 2, "water", Where::Near, 3.0), 3, "small_pot", Where::Near), "hearth");
    let v = judge(&FoodFrame::new("boil").with(Role::Patient, item(1)), &f).unwrap();
    let out = outcome(&v, Some(Degree::Fumble), &f, &NoDice);
    assert_eq!(out.kind, "injury_burn");
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Wound { kind, .. } if kind == "burn")));
}

#[test]
fn eat_gives_kcal_and_consumes() {
    let f = with_food(base(), 1, "bread", Where::Hand, 0.8);
    let v = judge(&FoodFrame::new("eat").with(Role::Patient, item(1)), &f).unwrap();
    let out = outcome(&v, None, &f, &NoDice);
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Need { need: NeedKind::Kcal, delta, .. } if (*delta - 2120.0).abs() < 1e-9)));
    assert!(out.effects.iter().any(|e| matches!(e, MatEffect::Consumed { .. })));
}

#[test]
fn raw_meat_poisons_deterministically_and_cooked_meat_has_no_raw_risk() {
    let raw = new_state("meat", &[], 0.0);
    assert_eq!(food_risk_permille(&raw, 1.0), 150);
    let dice = FixedDice::new().with_die(":ill", 10).with_die(":sev", 50).with_die(":onset", 1);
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
    f.beings.push(FoodBeing { id: TargetRef::Actor(ActorId::Person(PersonId(2))), person: true, alive: true, conscious: false, lactating: false, infant: false, tame: false, tied: false, species: None, diet: None, consent: None, owner: None, at: Where::Near });
    let e = judge(&FoodFrame::new("feed").with(Role::Patient, item(1)).with(Role::Recipient, TargetRef::Actor(ActorId::Person(PersonId(2)))), &f).unwrap_err();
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
    let mut f = with_tool(with_food(base(), 1, "meat", Where::Near, 2.0), 2, "knife", Where::Hand);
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
    let f = fire(with_tool(with_food(with_food(base(), 1, "meat", Where::Near, 0.5), 2, "water", Where::Near, 3.0), 3, "small_pot", Where::Near), "hearth");
    let fr = FoodFrame::new("boil").with(Role::Patient, item(1));
    let d = KeyedDice::new(we_core::rng::Stream::root(we_core::id::WorldSeed(7)), me(), 3);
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
