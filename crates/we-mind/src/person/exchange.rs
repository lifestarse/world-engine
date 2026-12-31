//! Exchange: transfers, prices with haggling, offers, and pickpocketing (s07 3.9; Py person/exchange.py).
//!
//! Kept and documented (s07 7.14): the markup factor (0.5 + 0.5 * edge) is 0 when the buyer is 100 points
//! better, so ask == fair; the floor is 0.85 fair regardless of skill. The first haggling offer is at the floor
//! (cost 100), which a persuasion rarely passes: harmless, kept.

use crate::det::{det_range, D_PRICE};
use crate::error::{MindError, MindResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::actor::Actor;
use we_checks::dice::{DiceSource, RollKey};
use we_checks::ids::{GroundId, TopicId};
use we_checks::senses::Signal;
use we_checks::social::{Ask, Attitude, Ground, GroundKind, PersuadeOutcome, FREE_ATTEMPTS};
use we_checks::Judge;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::{GoodId, SpecKey};
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::math;
use we_core::units::Money;

/// DAILY_SPREAD = 0.03 (same as the polity daily price noise).
pub const DAILY_SPREAD: f64 = 0.03;
/// OPEN_MARKUP = 0.5.
pub const OPEN_MARKUP: f64 = 0.5;
/// FLOOR_SHARE = 0.85.
pub const FLOOR_SHARE: f64 = 0.85;

/// What is transferred.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Cash,
    Good(GoodId),
    /// \[NEW\] So many grams out of a larder; an amount of it counts such helpings.
    Food {
        spec: SpecKey,
        grams: u32,
    },
}

/// can_transfer: amount > 0, from != to, both present at the place (if given), enough held (if given).
#[allow(clippy::too_many_arguments)]
pub fn transfer(
    from: Party,
    to: Party,
    what: &What,
    amount: i64,
    from_at: Option<PlaceId>,
    to_at: Option<PlaceId>,
    check_place: bool,
    have: Option<i64>,
) -> MindResult<Effect> {
    if amount <= 0 {
        return Err(MindError::NonPositive);
    }
    if from == to {
        return Err(MindError::SelfTransfer);
    }
    if check_place && (from_at.is_none() || from_at != to_at) {
        return Err(crate::error::bad("place", "parties not together"));
    }
    if let Some(h) = have {
        if h < amount {
            return Err(MindError::Overdraft {
                have: h,
                need: amount,
            });
        }
    }
    Ok(match what {
        What::Cash => Effect::Money {
            from,
            to,
            amount: Money(amount),
        },
        What::Good(g) => Effect::Thing {
            from,
            to,
            good: g.clone(),
            count: i32::try_from(amount).map_err(|_| crate::error::bad("amount", "too large"))?,
        },
        What::Food { spec, grams } => Effect::Food {
            from: FoodAt::Of(from),
            to: FoodAt::Of(to),
            spec: spec.clone(),
            grams: u32::try_from(i64::from(*grams).saturating_mul(amount))
                .map_err(|_| crate::error::bad("amount", "too large"))?,
        },
    })
}

/// A price quote.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub fair: Money,
    pub ask: Money,
    pub floor: Money,
}

/// price_at(prices, good, seller skill, buyer skill, d100, unit).
pub fn price_at(
    prices: &BTreeMap<GoodId, f64>,
    good: &GoodId,
    seller: u8,
    buyer: u8,
    dice: u8,
    unit: f64,
) -> MindResult<Quote> {
    let base = *prices.get(good).ok_or_else(|| MindError::UnknownKey {
        scale: "Good",
        key: good.to_string(),
    })?;
    if !base.is_finite() || base < 0.0 || !unit.is_finite() || unit < 0.0 {
        return Err(crate::error::bad("price", "non-finite or negative"));
    }
    let day = 1.0 + DAILY_SPREAD * (f64::from(dice.clamp(1, 100)) - 50.5) / 49.5;
    let fair = base * day * unit;
    let edge = ((f64::from(seller) - f64::from(buyer)) / 100.0).clamp(-1.0, 1.0);
    let ask = fair * (1.0 + OPEN_MARKUP * (0.5 + 0.5 * edge));
    let floor = fair * FLOOR_SHARE;
    let r = |x: f64| (math::round_half_even(x) as i64).max(1);
    let f = r(fair);
    Ok(Quote {
        fair: Money(f),
        ask: Money(r(ask).max(f)),
        floor: Money(r(floor).min(f)),
    })
}

/// The market-day d100 of a good at a place and day (keyed draw).
pub fn market_dice(seed: WorldSeed, place: PlaceId, good: &GoodId, day: i64) -> u8 {
    det_range(seed, D_PRICE, (place, good.clone(), day), 1, 100) as u8
}

/// One haggling round's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct HaggleStep {
    pub agreed: bool,
    pub cannot_communicate: bool,
    pub attitude: Attitude,
}

/// Result of haggling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HaggleResult {
    pub deal: bool,
    /// The agreed price, else the ask.
    pub price: Money,
    pub steps: u32,
    pub attitude: Attitude,
    /// Offers made, in order.
    pub offers: Vec<Money>,
}

/// haggle: start at the floor and move halfway to the ask each round; each round is a persuasion with
/// cost = round(100 * (ask - want) / span) and one Benefit ground of weight 0.3 + 0.2 n.
/// `persuade(round, cost, grounds, attitude)` runs one attempt.
pub fn haggle(
    q: &Quote,
    attitude: Attitude,
    rounds: u32,
    mut persuade: impl FnMut(u32, f64, &[Ground], &Attitude) -> HaggleStep,
) -> HaggleResult {
    let span = (q.ask.0 - q.floor.0).max(1);
    let mut want = q.floor.0;
    let mut att = attitude;
    let mut offers = Vec::new();
    for n in 0..rounds {
        let cost =
            math::round_half_even(100.0 * (q.ask.0 - want) as f64 / span as f64).clamp(0.0, 100.0);
        let grounds = [Ground {
            kind: GroundKind::Benefit,
            id: GroundId::named(&format!("haggle.benefit.{n}")),
            weight: math::round_to(0.3 + 0.2 * f64::from(n), 1),
        }];
        offers.push(Money(want));
        let r = persuade(n, cost, &grounds, &att);
        att = r.attitude;
        if r.agreed {
            return HaggleResult {
                deal: true,
                price: Money(want),
                steps: n + 1,
                attitude: att,
                offers,
            };
        }
        if r.cannot_communicate {
            return HaggleResult {
                deal: false,
                price: q.ask,
                steps: n + 1,
                attitude: att,
                offers,
            };
        }
        want += (q.ask.0 - want + 1) / 2;
    }
    HaggleResult {
        deal: false,
        price: q.ask,
        steps: rounds,
        attitude: att,
        offers,
    }
}

/// haggle with the checks kernel's persuasion (buyer persuades seller; keys `key.sub(n)`).
#[allow(clippy::too_many_arguments)]
pub fn haggle_judged(
    judge: &Judge,
    buyer: &Actor,
    seller: &Actor,
    q: &Quote,
    good: &GoodId,
    attitude: Attitude,
    dice: &DiceSource,
    key: &RollKey,
) -> MindResult<HaggleResult> {
    let topic = TopicId::named(&format!("price.{good}"));
    let mut err = None;
    let res = haggle(
        q,
        attitude,
        FREE_ATTEMPTS,
        |n, cost, grounds, att| match judge.persuade(
            buyer,
            seller,
            att,
            &Ask { topic, cost },
            grounds,
            dice,
            &key.sub(u64::from(n)),
        ) {
            Ok((r, a)) => HaggleStep {
                agreed: r.agreed(),
                cannot_communicate: r.outcome == PersuadeOutcome::CannotCommunicate,
                attitude: a,
            },
            Err(e) => {
                err = Some(e);
                HaggleStep {
                    agreed: false,
                    cannot_communicate: true,
                    attitude: att.clone(),
                }
            }
        },
    );
    match err {
        Some(e) => Err(e.into()),
        None => Ok(res),
    }
}

/// Which side made the last move of a deal.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DealSide {
    Buyer,
    Seller,
}

/// An open offer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deal {
    pub buyer: PersonId,
    pub seller: Party,
    pub good: GoodId,
    pub qty: u32,
    pub price: Money,
    pub by: DealSide,
    pub open: bool,
}

/// offer: a new open deal.
pub fn offer(
    buyer: PersonId,
    seller: Party,
    good: GoodId,
    qty: u32,
    price: Money,
    by: DealSide,
) -> MindResult<Deal> {
    if qty == 0 || price.0 < 0 {
        return Err(MindError::NonPositive);
    }
    if seller == Party::Person(buyer) {
        return Err(MindError::SelfTransfer);
    }
    Ok(Deal {
        buyer,
        seller,
        good,
        qty,
        price,
        by,
        open: true,
    })
}

/// counter: a new price from the other side.
pub fn counter(deal: &Deal, price: Money) -> MindResult<Deal> {
    if !deal.open {
        return Err(MindError::NotOpen);
    }
    let by = match deal.by {
        DealSide::Buyer => DealSide::Seller,
        DealSide::Seller => DealSide::Buyer,
    };
    Ok(Deal {
        price,
        by,
        ..deal.clone()
    })
}

/// accept: close the deal; cash buyer -> seller (price * qty, if > 0), goods seller -> buyer.
pub fn accept(deal: &mut Deal) -> MindResult<Vec<Effect>> {
    if !deal.open {
        return Err(MindError::NotOpen);
    }
    deal.open = false;
    let mut fx = Vec::new();
    let total = deal.price.0 * i64::from(deal.qty);
    if total > 0 {
        fx.push(Effect::Money {
            from: Party::Person(deal.buyer),
            to: deal.seller,
            amount: Money(total),
        });
    }
    fx.push(Effect::Thing {
        from: deal.seller,
        to: Party::Person(deal.buyer),
        good: deal.good.clone(),
        count: deal.qty as i32,
    });
    Ok(fx)
}

/// Size of a stealable thing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeClass {
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
}

/// The target of a theft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StealTarget {
    /// One unit of a good, or a helping of food.
    pub what: What,
    pub size: SizeClass,
    /// In hand or worn.
    pub held: bool,
}

/// Why a theft was not attempted.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StealRefusal {
    Held,
    TooBig,
}

/// Result of a theft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StealResult {
    pub ok: bool,
    pub detected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<StealRefusal>,
    pub effects: Vec<Effect>,
}

/// steal: refuse held items and anything above small; otherwise a passive stealth vs attention contest at
/// 0.7 m with a 0.03 m (tiny) or 0.2 m (small) visual size; undetected moves one unit to the thief.
#[allow(clippy::too_many_arguments)]
pub fn steal(
    judge: &Judge,
    thief: &Actor,
    victim: &Actor,
    thief_id: PersonId,
    victim_id: PersonId,
    item: &StealTarget,
    lux: f64,
    dice: &DiceSource,
    key: &RollKey,
) -> MindResult<StealResult> {
    if item.held {
        return Ok(StealResult {
            ok: false,
            detected: false,
            refused: Some(StealRefusal::Held),
            effects: vec![],
        });
    }
    let size_m = match item.size {
        SizeClass::Tiny => 0.03,
        SizeClass::Small => 0.2,
        _ => {
            return Ok(StealResult {
                ok: false,
                detected: false,
                refused: Some(StealRefusal::TooBig),
                effects: vec![],
            })
        }
    };
    let signal = Signal {
        lux: Some(lux),
        ..Signal::seen(0.7, size_m)
    };
    let r =
        judge.stealth_vs_attention(thief, victim, dice, key, Some(&signal), false, None, None)?;
    if r.detected {
        return Ok(StealResult {
            ok: false,
            detected: true,
            refused: None,
            effects: vec![],
        });
    }
    let (from, to) = (Party::Person(victim_id), Party::Person(thief_id));
    let taken = transfer(from, to, &item.what, 1, None, None, false, None)?;
    Ok(StealResult {
        ok: true,
        detected: false,
        refused: None,
        effects: vec![taken],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::money::good;
    use we_checks::actor::sheet;
    use we_core::id::ActorId;
    use we_core::scale::SkillId;

    #[test]
    fn prices() {
        let mut p = BTreeMap::new();
        p.insert(good("grain"), 10.0);
        let q = price_at(&p, &good("grain"), 50, 50, 50, 1.0).unwrap();
        assert!(q.floor <= q.fair && q.fair <= q.ask);
        let even = price_at(&p, &good("grain"), 0, 100, 50, 1.0).unwrap();
        assert_eq!(even.ask, even.fair);
        assert!(price_at(&p, &good("salt"), 50, 50, 50, 1.0).is_err());
        let d = market_dice(WorldSeed(1), PlaceId(2), &good("grain"), 3);
        assert!((1..=100).contains(&d));
        assert_eq!(d, market_dice(WorldSeed(1), PlaceId(2), &good("grain"), 3));
    }

    #[test]
    fn haggle_spec() {
        let q = Quote {
            fair: Money(60),
            ask: Money(80),
            floor: Money(50),
        };
        let mut costs = vec![];
        let r = haggle(&q, Attitude::new(0), 3, |_, cost, _, a| {
            costs.push(cost);
            HaggleStep {
                agreed: cost <= 30.0,
                cannot_communicate: false,
                attitude: a.clone(),
            }
        });
        assert_eq!(costs[0], 100.0);
        assert!(r.deal && r.price.0 > 50);
        assert_eq!(Some(&r.price), r.offers.last());
        let never = haggle(&q, Attitude::new(0), 3, |_, _, _, a| HaggleStep {
            agreed: false,
            cannot_communicate: false,
            attitude: a.clone(),
        });
        assert!(!never.deal);
        assert_eq!(never.steps, 3);
        assert_eq!(never.price, q.ask);
    }

    #[test]
    fn judged_paths() {
        let j = Judge::standard();
        let buyer = sheet(
            ActorId::Person(PersonId(1)),
            30.0,
            &[(SkillId::PERSUASION, 60)],
            &[],
        )
        .unwrap();
        let seller = sheet(
            ActorId::Person(PersonId(2)),
            30.0,
            &[(SkillId::PERSUASION, 40)],
            &[],
        )
        .unwrap();
        let dice = DiceSource::new(WorldSeed(4), we_checks::DiceScope::Social);
        let q = Quote {
            fair: Money(60),
            ask: Money(80),
            floor: Money(50),
        };
        let a = haggle_judged(
            &j,
            &buyer,
            &seller,
            &q,
            &good("grain"),
            Attitude::new(10),
            &dice,
            &RollKey::new("h"),
        )
        .unwrap();
        let b = haggle_judged(
            &j,
            &buyer,
            &seller,
            &q,
            &good("grain"),
            Attitude::new(10),
            &dice,
            &RollKey::new("h"),
        )
        .unwrap();
        assert_eq!(a, b);
        assert!(a.steps >= 1 && a.steps <= 3);
        let t = StealTarget {
            what: What::Good(good("coin")),
            size: SizeClass::Tiny,
            held: false,
        };
        let r = steal(
            &j,
            &buyer,
            &seller,
            PersonId(1),
            PersonId(2),
            &t,
            10.0,
            &dice,
            &RollKey::new("s"),
        )
        .unwrap();
        assert_eq!(r.ok, !r.detected);
        assert_eq!(r.ok, !r.effects.is_empty());
        let held = StealTarget {
            held: true,
            ..t.clone()
        };
        assert_eq!(
            steal(
                &j,
                &buyer,
                &seller,
                PersonId(1),
                PersonId(2),
                &held,
                10.0,
                &dice,
                &RollKey::new("s")
            )
            .unwrap()
            .refused,
            Some(StealRefusal::Held)
        );
        let big = StealTarget {
            size: SizeClass::Large,
            ..t
        };
        assert_eq!(
            steal(
                &j,
                &buyer,
                &seller,
                PersonId(1),
                PersonId(2),
                &big,
                10.0,
                &dice,
                &RollKey::new("s")
            )
            .unwrap()
            .refused,
            Some(StealRefusal::TooBig)
        );
    }

    #[test]
    fn deals_and_transfers() {
        let mut d = offer(
            PersonId(1),
            Party::Person(PersonId(2)),
            good("fish"),
            2,
            Money(5),
            DealSide::Buyer,
        )
        .unwrap();
        let c = counter(&d, Money(7)).unwrap();
        assert_eq!(c.by, DealSide::Seller);
        let fx = accept(&mut d).unwrap();
        assert!(we_contracts::effect::effects_errors(&fx).is_empty());
        assert_eq!(fx.len(), 2);
        assert!(accept(&mut d).is_err());
        let a = Party::Person(PersonId(1));
        let b = Party::Person(PersonId(2));
        assert!(transfer(a, b, &What::Cash, 0, None, None, false, None).is_err());
        assert!(transfer(a, a, &What::Cash, 1, None, None, false, None).is_err());
        assert!(transfer(
            a,
            b,
            &What::Cash,
            5,
            Some(PlaceId(1)),
            Some(PlaceId(2)),
            true,
            None
        )
        .is_err());
        assert!(transfer(a, b, &What::Cash, 5, None, None, false, Some(4)).is_err());
        assert!(transfer(
            a,
            b,
            &What::Good(good("fish")),
            5,
            Some(PlaceId(1)),
            Some(PlaceId(1)),
            true,
            Some(5)
        )
        .is_ok());
    }
}
