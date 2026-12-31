//! Food for the tests of this crate, as matter.

use crate::person::money::grams_for;
use crate::person::work::PayMeans;
use we_contracts::effect::{Effect, FoodAt};
use we_contracts::keys::{SiteId, SpecKey};
use we_contracts::larder::{Larder, Lot};
use we_contracts::lump::Lump;
use we_core::id::CellId;
use we_core::time::Instant;

/// The settlement of the tests.
pub const SITE: SiteId = SiteId {
    cell: CellId(7),
    nth: 0,
};

/// Its stall.
pub const SHOP: FoodAt = FoodAt::Market(SITE);

/// A hirer who can pay all he owes.
pub const PLENTY: PayMeans = PayMeans {
    coin: 1.0,
    food_kg: f64::INFINITY,
};

pub fn spec(key: &str) -> SpecKey {
    SpecKey::new(key).expect("a spec")
}

/// Fresh food of so many grams.
pub fn lot(spec: &SpecKey, grams: u32) -> Lot {
    let kg = f64::from(grams) / 1000.0;
    Lot {
        spec: spec.clone(),
        pieces: 1.0,
        lump: Lump::of_spec(spec.as_str(), kg, Some(285.0), Instant::at_minute(0)).expect("food"),
        along_h: None,
    }
}

/// A larder with so many kcal of each kind.
pub fn larder(food: &[(&str, f64)]) -> Larder {
    let mut out = Larder::default();
    for (key, kcal) in food {
        let spec = spec(key);
        out.put(lot(&spec, grams_for(&spec, *kcal).expect("grams")));
    }
    out
}

/// Moves the food of a person as the world does; here nothing spoils and nothing burns.
pub fn move_food(larder: &mut Larder, effects: &[Effect]) {
    let kg = |grams: u32| f64::from(grams) / 1000.0;
    for e in effects {
        match e {
            Effect::Food {
                from,
                to,
                spec,
                grams,
            } => {
                let lots = match from {
                    FoodAt::Of(_) => larder.take(spec, kg(*grams)),
                    _ => vec![lot(spec, *grams)],
                };
                if matches!(to, FoodAt::Of(_)) {
                    lots.into_iter().for_each(|l| larder.put(l));
                }
            }
            Effect::Cook { spec, grams, .. } => {
                for mut l in larder.take(spec, kg(*grams)) {
                    l.lump.marks.insert("cooked".into());
                    larder.put(l);
                }
            }
            _ => {}
        }
    }
}
