//! Tests of motion acts: class coverage, climbing refusals, fording, load, check keys, and repeatable offers and runs.

use super::*;
use crate::motion::*;

#[test]
fn own_and_delegated_cover_all() {
    assert_eq!(MCls::ALL.len(), 34);
    for c in MCls::ALL {
        let k = class(*c);
        assert!(!k.prims.is_empty() || is_delegated(*c), "{}", c.key());
    }
    assert!(is_delegated(MCls::Swim));
}

#[test]
fn climb_unconscious_refused_without_attempt() {
    let mut a = MActor::human(p(1));
    a.conscious = false;
    let x = MFacts::new(a);
    let r = judge(&MFrame::new(MCls::Climb, p(1)), &x).unwrap_err();
    assert_eq!(r.reason, MReason::Unconscious);
    assert!(!r.attempt);
}

#[test]
fn climb_species_cannot_without_hands() {
    let mut a = MActor::human(p(1));
    a.hands_max = 0;
    a.hands = 0;
    let x = MFacts::new(a);
    let r = judge(&MFrame::new(MCls::Climb, p(1)), &x).unwrap_err();
    assert_eq!(r.reason, MReason::SpeciesCannot);
}

#[test]
fn ford_hv_grows_with_depth_and_flow() {
    assert!(ford_hv(1.0, 2.0, 70.0) > ford_hv(0.5, 2.0, 70.0));
    assert!(ford_hv(1.0, 2.0, 70.0) > ford_hv(1.0, 1.0, 70.0));
}

#[test]
fn load_slows_down() {
    assert!(load_speed_factor(70.0, 30.0) < load_speed_factor(70.0, 0.0));
    assert!(load_speed_factor(70.0, 0.0) <= 1.0);
}

#[test]
fn check_key_stable_and_distinct() {
    assert_eq!(check_key(&["a", "b"]), check_key(&["a", "b"]));
    assert_ne!(check_key(&["a", "b"]), check_key(&["a", "c"]));
}

#[test]
fn offer_deterministic() {
    let x = MFacts::new(MActor::human(p(1))).with(PEnt::new(EntKind::Thing, Ent::Item(ItemId(3))).at(1.0).mass(20.0).tag("barrel"));
    assert_eq!(offer(&x), offer(&x));
}

#[test]
fn run_deterministic() {
    let x = MFacts::new(MActor::human(p(1)));
    let f = MFrame::new(MCls::Crouch, p(1));
    let phys = FixedPhysics::degree(Degree::Success);
    assert_eq!(run(&f, &x, &phys, &rc("motion", "crouch")), run(&f, &x, &phys, &rc("motion", "crouch")));
}
