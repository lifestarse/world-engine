//! Test that the registry routes every class of the act catalogue to its own family.

use super::*;

#[test]
pub(super) fn every_class_routes_to_one_family() {
    let reg = FamilyRegistry::standard().unwrap();
    let cat = reg.catalog().unwrap();
    let mut n = 0;
    for c in cat.classes() {
        assert_eq!(reg.route(&cat, &c.id), Some(c.family.clone()));
        n += 1;
    }
    assert!(n > 12, "catalogue has {n} classes");
}
