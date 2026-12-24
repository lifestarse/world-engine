//! requests/we-names.md 1: the approximate-quantity bands of s05 3.12 live in `we_checks::approx` (one
//! copy, reachable by every crate with a `checks` edge, ARCHITECTURE.md 4), so they are available to
//! perception. This test fails to compile if we-perception loses that path. It checks nothing more: no
//! percept or observation carries an `ApproxBand` yet, so the glance estimate itself (s05 section 8
//! item 12) is still to be built.

use we_checks::approx::{approx_band, handful_count, round_sig, units_count, ApproxBand, HANDFUL_PACKING};

#[test]
fn approx_bands_are_available_to_perception() {
    assert_eq!(approx_band(37), ApproxBand::About(40));
    assert_eq!(approx_band(7), ApproxBand::AboutTen);
    assert_eq!(round_sig(25), 20);
    assert_eq!(units_count(60, 20), Ok(3));
    assert!(handful_count(1.0, HANDFUL_PACKING).is_ok_and(|n| [59, 60].contains(&n)));
}
