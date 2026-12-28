//! we-contracts and everybody who writes effects: an effect takes from one what it gives to another.
use we_contracts::effect::{effects_errors, net_flows, net_goods, Effect, Party};
use we_core::id::PersonId;
use we_core::units::Money;
use we_invariants::Dice;
use we_mind::person::money::good;

fn party(d: &mut Dice) -> Party {
    match d.below(5) {
        0 => Party::World,
        n => Party::Person(PersonId(n)),
    }
}

#[test]
fn every_list_of_effects_nets_to_zero() {
    let mut d = Dice(11);
    for _ in 0..200 {
        let fx: Vec<Effect> = (0..d.below(12))
            .map(|_| {
                let (from, to) = (party(&mut d), party(&mut d));
                if d.below(2) == 0 {
                    Effect::Money {
                        from,
                        to,
                        amount: Money(1 + d.below(900) as i64),
                    }
                } else {
                    let good = good(["soap", "groceries"][d.below(2) as usize]);
                    Effect::Thing {
                        from,
                        to,
                        good,
                        count: 1 + d.below(9) as i32,
                    }
                }
            })
            .collect();
        assert_eq!(
            net_flows(&fx).values().map(|m| m.0).sum::<i64>(),
            0,
            "{fx:?}"
        );
        assert_eq!(net_goods(&fx).values().sum::<i64>(), 0, "{fx:?}");
    }
}

#[test]
fn nothing_and_less_than_nothing_cannot_be_moved() {
    let (a, b) = (Party::Person(PersonId(1)), Party::Person(PersonId(2)));
    for n in [0, -5] {
        let money = Effect::Money {
            from: a,
            to: b,
            amount: Money(n),
        };
        assert!(!effects_errors(&[money]).is_empty(), "{n} coins are moved");
        let thing = Effect::Thing {
            from: a,
            to: b,
            good: good("soap"),
            count: n as i32,
        };
        assert!(!effects_errors(&[thing]).is_empty(), "{n} pieces are moved");
    }
}
