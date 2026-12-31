//! we-sim and the effects others give it: a gift, a purchase, a birth and a death move what there is.
use crate::body_food::energy;
use crate::common::*;
use std::collections::BTreeSet;
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::effect::{Effect, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::scales::{ItemKind, ItemSize, PersonSlot, Sex};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, PersonId};
use we_core::time::Span;
use we_core::units::Money;
use we_invariants::none;
use we_mind::person::money::good;
use we_sim::ports::LocalExecutor;
use we_sim::state::Maternity;
use we_sim::{action, apply_effects, Relation, SimEvent, WorldOracles, WorldState};

/// How many things of a name a person has on him.
fn on(st: &WorldState, who: PersonId, name: &str) -> usize {
    let all = st.items.carried(ActorId::Person(who));
    all.iter().filter(|i| i.spec.as_str() == name).count()
}

fn person(p: PersonId) -> Party {
    Party::Person(p)
}

fn give(st: &mut WorldState, or: &WorldOracles, to: PersonId, name: &str, count: i32) {
    let got = Effect::Thing {
        from: Party::World,
        to: person(to),
        good: good(name),
        count,
    };
    let now = st.now;
    apply_effects(st, or, &[got], None, now).unwrap();
}

#[test]
fn what_everybody_starts_with_is_booked() {
    let (st, _) = hamlet(&WorldOracles::bare(), &["a", "b", "c"]);
    none("start", &faults_of_books(&st));
    none("start", &lost_things(&st));
}

/// Coins, soap and a knife go from one to the other: he has them less, the other has them more.
#[test]
fn a_gift_leaves_the_giver() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a", "b"]);
    let (a, b) = (ids[0], ids[1]);
    let now = st.now;
    for name in ["soap", "knife"] {
        let got = Effect::Thing {
            from: Party::World,
            to: person(a),
            good: good(name),
            count: 2,
        };
        apply_effects(&mut st, &or, &[got], None, now).unwrap();
    }
    st.people.get_mut(a).unwrap().econ.wallet.cash = Money(100);
    st.accounts.world_cash = 0;
    let owed: i128 = money_and_goods(&st).total("cash");
    st.accounts.world_cash = -i64::try_from(owed).unwrap();
    none("before", &faults_of_books(&st));
    for name in ["soap", "knife"] {
        let (was, count) = (money_and_goods(&st), st.items.len());
        let (kg_a, kg_b) = (on(&st, a, name), on(&st, b, name));
        let gift = Effect::Thing {
            from: person(a),
            to: person(b),
            good: good(name),
            count: 1,
        };
        apply_effects(&mut st, &or, &[gift], None, now).unwrap();
        let is = money_and_goods(&st);
        none(name, &was.unbalanced(&is, 0));
        let what = format!("good {name}");
        let (pa, pb) = (format!("{:?}", person(a)), format!("{:?}", person(b)));
        assert_eq!(
            is.of(&what, &pa),
            was.of(&what, &pa) - 1,
            "{name}: the giver"
        );
        assert_eq!(
            is.of(&what, &pb),
            was.of(&what, &pb) + 1,
            "{name}: the other"
        );
        assert_eq!(
            st.items.len(),
            count,
            "{name}: a gift makes or loses a thing"
        );
        assert_eq!(on(&st, a, name) + on(&st, b, name), kg_a + kg_b, "{name}");
    }
    let was = money_and_goods(&st);
    let pay = Effect::Money {
        from: person(a),
        to: person(b),
        amount: Money(40),
    };
    apply_effects(&mut st, &or, &[pay], None, now).unwrap();
    none("coins", &was.unbalanced(&money_and_goods(&st), 0));
    assert_eq!(st.people.get(a).unwrap().econ.wallet.cash, Money(60));
}

/// Who cannot pay gets nothing, and nothing of the purchase is left half done.
#[test]
fn a_purchase_beyond_the_purse_changes_nothing() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a", "b"]);
    let now = st.now;
    let more = Money(st.people.get(ids[0]).unwrap().econ.wallet.cash.0 + 1);
    let was = money_and_goods(&st);
    let deal = [
        Effect::Thing {
            from: Party::World,
            to: person(ids[0]),
            good: good("soap"),
            count: 1,
        },
        Effect::Money {
            from: person(ids[0]),
            to: person(ids[1]),
            amount: more,
        },
    ];
    let _ = apply_effects(&mut st, &or, &deal, None, now);
    none("purchase", &was.unbooked(&money_and_goods(&st), &[]));
}

/// A thing that is handed over is one thing before and after.
#[test]
fn a_thing_handed_over_is_not_copied() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a", "b"]);
    let (me, you) = (ActorId::Person(ids[0]), ActorId::Person(ids[1]));
    let in_hand = |holder| ItemAt::Person {
        slot: PersonSlot::Hand,
        holder,
    };
    let key = SpecKey::new("bread").unwrap();
    let item = st.items.create(
        &mut st.ids,
        ItemKind::Misc,
        key,
        0.4,
        ItemSize::Small,
        in_hand(me),
        Some(me),
    );
    let (was, kg) = (things(&st), st.items.iter().map(|i| i.mass_kg).sum::<f64>());
    for (from, to) in [(me, you), (you, me), (me, you)] {
        let mut req = ActionRequest::new(from, VerbKey::new("hand_over").unwrap());
        req.target = Some(TargetRef::Actor(to));
        req.args = SimpleValue::of(&serde_json::json!({"item": item})).unwrap();
        let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, None);
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!(things(&st), was);
        assert_eq!(st.items.holder_of(item), Some(to));
    }
    assert!((st.items.iter().map(|i| i.mass_kg).sum::<f64>() - kg).abs() < 1e-9);
}

/// What is made of things uses them up.
#[test]
fn what_is_made_uses_up_what_it_is_made_of() {
    use we_contracts::effect::ThingSpec;
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a"]);
    let me = ActorId::Person(ids[0]);
    let at = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let key = SpecKey::new("bread").unwrap();
    let from: Vec<_> = (0..2)
        .map(|_| {
            st.items.create(
                &mut st.ids,
                ItemKind::Misc,
                key.clone(),
                0.5,
                ItemSize::Small,
                at.clone(),
                Some(me),
            )
        })
        .collect();
    let count = st.items.len();
    let made = Effect::ItemMade {
        spec: ThingSpec {
            spec: key,
            kind: ItemKind::Misc,
            mass_kg: 1.0,
            from: from.clone(),
            state: Default::default(),
        },
        by: me,
        at: we_core::id::PlaceId(1),
    };
    let now = st.now;
    apply_effects(&mut st, &or, std::slice::from_ref(&made), None, now).unwrap();
    assert!(
        from.iter().all(|i| st.items.get(*i).is_none()),
        "the bread is still there"
    );
    assert_eq!(st.items.len(), count - 1);
    // The end of a long act asks first what is still there: a second time there is nothing to make it of.
    let (kept, left_out) = we_sim::effects::settle_late(&st, std::slice::from_ref(&made));
    assert_eq!((kept, left_out), (vec![], vec![made]));
}

fn family(or: &WorldOracles) -> (WorldState, PersonId, PersonId) {
    let (mut st, ids) = hamlet(or, &["father", "mother"]);
    let (father, mother) = (ids[0], ids[1]);
    for (p, sex, rel, head) in [
        (father, Sex::Male, Relation::Head, None),
        (mother, Sex::Female, Relation::Wife, Some(father)),
    ] {
        let x = st.people.get_mut(p).unwrap();
        (x.core.sex, x.core.relation, x.core.head) = (Some(sex), Some(rel), head);
    }
    (st, father, mother)
}

#[test]
fn a_birth_adds_one_person_and_one_row() {
    let or = WorldOracles::bare();
    let (mut st, father, mother) = family(&or);
    let (due, first) = (st.now, living(&st));
    let conceived = due.saturating_add(Span::std_days(-280));
    st.people.get_mut(mother).unwrap().ext.maternity = Some(Maternity::Pregnant {
        father,
        conceived,
        due,
    });
    let mut rows: Vec<_> = Vec::new();
    // The second day is after the birth: one pregnancy, one child.
    for day in 1..=2 {
        let until = due.saturating_add(Span::std_days(day));
        let ev = we_sim::daily::advance(&mut st, &or, &mut LocalExecutor, until).unwrap();
        rows.extend(ev.into_iter().map(|e| (due, e)));
    }
    let r = roll(&rows);
    assert_eq!(r.born.len(), 1, "{rows:?}");
    none("birth", &faults_of_people(&first, &st, &r));
    let child = st.people.get(*r.born.first().unwrap()).unwrap();
    assert_eq!((child.core.mother, child.core.site), (Some(mother), SITE));
    none("birth", &faults_of_books(&st));
}

#[test]
fn a_death_leaves_the_goods_in_the_world() {
    let or = WorldOracles::bare();
    let (mut st, father, mother) = family(&or);
    let (now, first) = (st.now, living(&st));
    give(&mut st, &or, father, "knife", 1);
    let (was, had) = (money_and_goods(&st), things(&st));
    let dead = [(father, "fall".to_string())];
    let mut rows: Vec<(_, SimEvent)> = Vec::new();
    for _ in 0..2 {
        let ev = we_sim::life::apply_deaths(&mut st, &or, &dead, now);
        rows.extend(ev.into_iter().map(|e| (now, e)));
    }
    let r = roll(&rows);
    assert_eq!(r.died, BTreeSet::from([father]));
    none("death", &faults_of_people(&first, &st, &r));
    none("death", &was.unbalanced(&money_and_goods(&st), 0));
    none("death", &faults_of_books(&st));
    assert_eq!(things(&st), had, "things vanish or appear with a death");
    let me = format!("{:?}", person(father));
    let left = money_and_goods(&st).of("cash", &me);
    let (a, b) = (was.of("cash", &me), format!("{:?}", person(mother)));
    let got = money_and_goods(&st).of("cash", &b) - was.of("cash", &b);
    assert_eq!(left + got, a, "his wife is his only heir");
}

/// A product of things that are not there, and one heavier than its things: both would come from nothing. The end of
/// a long act keeps to this (`settle_late`); here the same effects come straight from an act.
#[test]
fn a_product_is_not_more_than_its_material() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a"]);
    let me = ActorId::Person(ids[0]);
    let key = SpecKey::new("bread").unwrap();
    let mut bad = Vec::new();
    for (what, there) in [("material that is gone", false), ("1 kg of material", true)] {
        let at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
        let from = st.items.create(
            &mut st.ids,
            ItemKind::Misc,
            key.clone(),
            1.0,
            ItemSize::Small,
            at,
            Some(me),
        );
        if !there {
            st.items.remove(from);
        }
        let kg = |st: &WorldState| st.items.iter().map(|i| i.mass_kg).sum::<f64>();
        let was = kg(&st);
        let made = Effect::ItemMade {
            spec: we_contracts::effect::ThingSpec {
                spec: key.clone(),
                kind: ItemKind::Misc,
                mass_kg: 5.0,
                from: vec![from],
                state: Default::default(),
            },
            by: me,
            at: we_core::id::PlaceId(1),
        };
        let now = st.now;
        // To refuse the batch is right too.
        let _ = apply_effects(&mut st, &or, &[made], None, now);
        if kg(&st) > was + 1e-9 {
            bad.push(format!("{what} became 5 kg: {was} kg -> {} kg", kg(&st)));
        }
    }
    none("things made of nothing", &bad);
}

/// What a meal gives to the body was in the larder, and what left the larder is in the book of matter.
#[test]
fn a_meal_gives_what_was_in_the_larder() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a"]);
    let me = ids[0];
    let now = st.now;
    we_sim::larder::start(&mut st, &or, me, now);
    let p = st.people.get_mut(me).unwrap();
    // What a household has in store is raw, and here is no fire: a loaf lies with it, which is eaten as it is.
    let bread = SpecKey::new("bread").unwrap();
    let kg = 2.0;
    p.econ.larder.put(we_contracts::larder::Lot {
        lump: we_contracts::lump::Lump::of_spec(bread.as_str(), kg, None, now).unwrap(),
        spec: bread,
        pieces: 1.0,
        along_h: None,
    });
    p.econ.wallet.cash = Money(0);
    // Hungry, so that there is room for all of it.
    p.body.as_mut().unwrap().needs.reserves.store_kcal = -1500.0;
    let has = |st: &WorldState| {
        let p = st.people.get(me).unwrap();
        (
            p.econ.larder.kcal(false),
            energy(&p.body.as_ref().unwrap().needs.reserves),
            p.econ.larder.kg() + st.matter_out.kg(),
        )
    };
    let was = has(&st);
    assert!(was.0 > 0.0, "a household begins with food");
    let req = ActionRequest::new(ActorId::Person(me), VerbKey::new("eat").unwrap());
    let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, None);
    assert!(out.done, "{:?}", out.verdict);
    let is = has(&st);
    let (used, got) = (was.0 - is.0, is.1 - was.1);
    assert!(got > 0.0, "he ate and has nothing of it");
    assert!(got <= used + 1.0, "{got} kcal of {used} kcal of food");
    assert!((is.2 - was.2).abs() < 1e-6, "{} kg became {}", was.2, is.2);
}

/// Who has neither food nor coins lives on his own flesh, also on days nobody watches.
#[test]
fn an_empty_pantry_feeds_nobody() {
    let or = WorldOracles::bare();
    let (mut st, ids) = hamlet(&or, &["a"]);
    let me = ids[0];
    let p = st.people.get_mut(me).unwrap();
    (p.econ.job, p.econ.home) = (None, None);
    p.econ.dues.clear();
    p.econ.wallet.cash = Money(0);
    p.econ.stock.0.clear();
    p.econ.larder.drain();
    let days = 4;
    let until = st.now.saturating_add(Span::std_days(days));
    let fat = |st: &WorldState| {
        energy(
            &st.people
                .get(me)
                .unwrap()
                .body
                .as_ref()
                .unwrap()
                .needs
                .reserves,
        )
    };
    let was = fat(&st);
    let r = &st
        .people
        .get(me)
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .needs
        .reserves;
    let rest = r.spend_kcal(days as f64 * 1440.0, 1.0, 0.0);
    we_sim::daily::advance(&mut st, &or, &mut LocalExecutor, until).unwrap();
    let lost = was - fat(&st);
    println!("{lost} kcal lost, {rest} kcal of rest");
    assert!(
        lost > 0.8 * rest,
        "in {days} days without food he lost {lost} kcal of the {rest} he spends at rest"
    );
}
