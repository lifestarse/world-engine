//! The country of a side of a fight (s04b E.3). The fight itself is counted by the scene (we-links `society::tally`,
//! `knowledge::apply_war`).

use std::collections::BTreeMap;
use we_contracts::keys::PolityId;

/// Side -> country = majority country of the side's cast (tie: smaller id) (w1 3.22.3).
pub fn side_country(countries: &[PolityId]) -> Option<PolityId> {
    let mut n: BTreeMap<PolityId, u32> = BTreeMap::new();
    for c in countries {
        *n.entry(*c).or_default() += 1;
    }
    n.into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_is_of_the_country_of_most_of_its_people() {
        assert_eq!(
            side_country(&[PolityId(2), PolityId(1), PolityId(2), PolityId(1)]),
            Some(PolityId(1))
        );
    }
}
