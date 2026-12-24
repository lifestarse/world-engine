//! Approximate quantities (s05 3.12, from we-names): the language-agnostic part of the numerals module, used for an
//! agent's glance estimate ("about 40 coins", "a handful"). The Russian number words are not built.

use serde::{Deserialize, Serialize};

/// Volume of an adult handful in ml (s05 3.12: about 100-150 ml, reference estimate). // [unverified]
pub const HANDFUL_ML: f64 = 100.0;
/// Random packing fraction of coins in a handful (s05 3.12: about 0.6). // [unverified]
pub const HANDFUL_PACKING: f64 = 0.6;
/// Banknotes per bundle (s05 3.12).
pub const PACK_NOTES: u64 = 100;

/// Approximate band of a count.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApproxBand {
    None,
    One,
    Pair,
    Few,
    AboutTen,
    /// About n, n = `round_sig`; About(10/100/1000) are the round-number phrases.
    About(u64),
}

/// Round to one significant digit, half to even (Python `round`; B11 decided for parity):
/// 25 -> 20, 35 -> 40, 1450 -> 1000, 160 -> 200, 37 -> 40. n < 10 is unchanged.
pub fn round_sig(n: u64) -> u64 {
    if n < 10 {
        return n;
    }
    let digits = n.ilog10();
    let p = 10u64.pow(digits);
    let q = n / p;
    let r = n % p;
    let twice = u128::from(r) * 2;
    let up = match twice.cmp(&u128::from(p)) {
        core::cmp::Ordering::Greater => true,
        core::cmp::Ordering::Less => false,
        core::cmp::Ordering::Equal => q % 2 == 1,
    };
    (q + u64::from(up)).saturating_mul(p)
}

/// Band of a count (s05 3.12).
pub fn approx_band(n: u64) -> ApproxBand {
    match n {
        0 => ApproxBand::None,
        1 => ApproxBand::One,
        2 => ApproxBand::Pair,
        3..=4 => ApproxBand::Few,
        5..=14 => ApproxBand::AboutTen,
        _ => ApproxBand::About(round_sig(n)),
    }
}

/// Unit counting: `max(1, round(n / per_unit))` units (half to even).
pub fn units_count(n: u64, per_unit: u64) -> u64 {
    if per_unit == 0 {
        return n.max(1);
    }
    let q = n / per_unit;
    let r = n % per_unit;
    let twice = u128::from(r) * 2;
    let up = match twice.cmp(&u128::from(per_unit)) {
        core::cmp::Ordering::Greater => true,
        core::cmp::Ordering::Less => false,
        core::cmp::Ordering::Equal => q % 2 == 1,
    };
    (q + u64::from(up)).max(1)
}

/// Coins per handful: `max(1, floor(HANDFUL_ML * packing / coin_volume_ml))`.
pub fn handful_count(coin_volume_ml: f64, packing: f64) -> u64 {
    if coin_volume_ml.is_nan() || coin_volume_ml <= 0.0 || !packing.is_finite() {
        return 1;
    }
    let x = (HANDFUL_ML * packing / coin_volume_ml).floor();
    if x.is_finite() && x >= 1.0 {
        x as u64
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_half_even() {
        for (n, want) in [
            (25, 20),
            (35, 40),
            (1450, 1000),
            (160, 200),
            (37, 40),
            (250, 200),
            (7, 7),
            (10, 10),
            (95, 100),
        ] {
            assert_eq!(round_sig(n), want, "{n}");
        }
    }

    #[test]
    fn bands() {
        assert_eq!(approx_band(0), ApproxBand::None);
        assert_eq!(approx_band(1), ApproxBand::One);
        assert_eq!(approx_band(2), ApproxBand::Pair);
        assert_eq!(approx_band(4), ApproxBand::Few);
        assert_eq!(approx_band(7), ApproxBand::AboutTen);
        assert_eq!(approx_band(37), ApproxBand::About(40));
        assert_eq!(approx_band(1450), ApproxBand::About(1000));
    }

    #[test]
    fn handfuls() {
        assert!([59, 60].contains(&handful_count(1.0, HANDFUL_PACKING)));
        assert_eq!(handful_count(0.0, 0.6), 1);
        assert_eq!(handful_count(1000.0, 0.6), 1);
        assert_eq!(units_count(60, 20), 3);
        assert_eq!(units_count(5, 20), 1);
        assert_eq!(units_count(30, 20), 2);
    }
}
