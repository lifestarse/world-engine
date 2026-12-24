//! requests/we-names.md 1: the approximate-quantity bands of s05 3.12 are for an agent's glance
//! estimate, so perception must reach them. They live in `we_checks::approx` (one copy, shared with
//! every crate above layer 1); this test fails to compile if perception loses that path.

use we_checks::approx::{approx_band, handful_count, round_sig, units_count, ApproxBand, HANDFUL_PACKING};

#[test]
fn perception_reaches_the_glance_estimate() {
    assert_eq!(approx_band(37), ApproxBand::About(40));
    assert_eq!(approx_band(7), ApproxBand::AboutTen);
    assert_eq!(round_sig(25), 20);
    assert_eq!(units_count(60, 20), 3);
    assert!([59, 60].contains(&handful_count(1.0, HANDFUL_PACKING)));
}
