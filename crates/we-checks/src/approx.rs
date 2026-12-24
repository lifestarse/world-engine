//! Approximate quantities (s05 3.12): the language-agnostic part of the numerals module, meant for an
//! agent's glance estimate ("about 40 coins", "a handful"). The Russian number words are not built.
//! No perception code calls it yet: s05 section 8 item 12 is open (requests/we-names.md).
//! Every integer rounding here is `we_core::math::div_half_even` (s05 B11).

use crate::error::{in_range, non_negative, Res};
use serde::{Deserialize, Serialize};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::math::div_half_even;

/// Volume of an adult handful in ml (s05 3.12: about 100-150 ml, reference estimate). // [unverified]
pub const HANDFUL_ML: f64 = 100.0;
/// Random packing fraction of coins in a handful (s05 3.12: about 0.6). // [unverified]
pub const HANDFUL_PACKING: f64 = 0.6;
/// Banknotes per bundle (s05 3.12): the `per_unit` of [`units_count`] for a pile of notes.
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
    let p = 10u64.pow(n.ilog10());
    div_half_even(n, p).saturating_mul(p)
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

/// Unit counting: `max(1, round(n / per_unit))` units (half to even). A unit of 0 items is an error.
pub fn units_count(n: u64, per_unit: u64) -> Res<u64> {
    if per_unit == 0 {
        return Err(InvalidInput::new("per_unit", InvalidReason::Other("zero")).into());
    }
    Ok(div_half_even(n, per_unit).max(1))
}

/// Coins per handful: `max(1, floor(HANDFUL_ML * packing / coin_volume_ml))`. The volume must be finite
/// and above 0, the packing a fraction in [0, 1]; a volume so small that the count does not fit a u64 is
/// an error too.
pub fn handful_count(coin_volume_ml: f64, packing: f64) -> Res<u64> {
    let volume = non_negative(coin_volume_ml, "coin_volume_ml")?;
    if volume == 0.0 {
        return Err(InvalidInput::new("coin_volume_ml", InvalidReason::Other("zero")).into());
    }
    let packing = in_range(packing, 0.0, 1.0, "packing")?;
    let coins = (HANDFUL_ML * packing / volume).floor();
    // `u64::MAX as f64` is 2^64, the first value that does not fit.
    if coins >= u64::MAX as f64 {
        return Err(InvalidInput::new("coin_volume_ml", InvalidReason::Other("too small")).into());
    }
    Ok((coins as u64).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CheckError;

    /// The field an input error names.
    fn bad_field(r: Res<u64>) -> &'static str {
        match r {
            Err(CheckError::Invalid(e)) => e.field,
            other => panic!("expected an input error, got {other:?}"),
        }
    }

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

    /// Unit counts and round numbers break ties the same way (s05 B11).
    #[test]
    fn unit_counts_and_round_numbers_agree_on_ties() {
        for n in [15, 25, 35, 45, 55, 65, 75, 85, 95] {
            assert_eq!(units_count(n, 10).unwrap() * 10, round_sig(n), "{n}");
        }
        assert_eq!(units_count(50, 20), Ok(2));
        assert_eq!(units_count(70, 20), Ok(4));
        assert_eq!(units_count(u64::MAX, 1), Ok(u64::MAX));
        assert_eq!(units_count(u64::MAX, u64::MAX), Ok(1));
    }

    #[test]
    fn bands() {
        assert_eq!(approx_band(0), ApproxBand::None);
        assert_eq!(approx_band(1), ApproxBand::One);
        assert_eq!(approx_band(2), ApproxBand::Pair);
        // Both edges of each range (s05 3.12): 3-4, 5-14, then 15 and up.
        assert_eq!(approx_band(3), ApproxBand::Few);
        assert_eq!(approx_band(4), ApproxBand::Few);
        assert_eq!(approx_band(5), ApproxBand::AboutTen);
        assert_eq!(approx_band(14), ApproxBand::AboutTen);
        assert_eq!(approx_band(15), ApproxBand::About(20));
        assert_eq!(approx_band(37), ApproxBand::About(40));
        assert_eq!(approx_band(1450), ApproxBand::About(1000));
    }

    #[test]
    fn handfuls() {
        assert_eq!(handful_count(1.0, HANDFUL_PACKING), Ok(60));
        // 60 / 0.7 = 85.7: a part of a coin is not a coin.
        assert_eq!(handful_count(0.7, HANDFUL_PACKING), Ok(85));
        // A coin bigger than the hand, or no room for one: still one coin (the spec's max(1, ..)).
        assert_eq!(handful_count(1000.0, HANDFUL_PACKING), Ok(1));
        assert_eq!(handful_count(1.0, 0.0), Ok(1));
        assert_eq!(units_count(60, 20), Ok(3));
        assert_eq!(units_count(5, 20), Ok(1));
        assert_eq!(units_count(0, 20), Ok(1));
        assert_eq!(units_count(30, 20), Ok(2));
        assert_eq!(units_count(1230, PACK_NOTES), Ok(12));
    }

    #[test]
    fn invalid_input_is_an_error_not_a_made_up_count() {
        assert_eq!(bad_field(units_count(500, 0)), "per_unit");
        // 1e-300: the count does not fit a u64; 5e-324: the division overflows to infinity.
        for v in [
            0.0,
            -0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e-300,
            5e-324,
        ] {
            assert_eq!(
                bad_field(handful_count(v, HANDFUL_PACKING)),
                "coin_volume_ml",
                "{v}"
            );
        }
        for p in [-0.1, 1.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(bad_field(handful_count(1.0, p)), "packing", "{p}");
        }
    }
}
