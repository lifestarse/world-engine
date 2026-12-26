//! The laws of matter without a world \[NEW\]: the way in for `we laws try` (DECISIONS.md 70). we-cli sees only
//! core, contracts and world, so the contact law of we-environ is reached through here.
use we_contracts::laws::{LawSet, Laws};
use we_contracts::matter::{ContactOut, ContactTry};

/// What happens when the two things of a checked `ContactTry` meet, by the numbers of `set` and the embedded
/// material table. No world is needed or touched.
pub fn try_contact(set: &LawSet, t: &ContactTry) -> ContactOut {
    we_environ::contact::contact(&t.a, &t.b, &t.drive, &Laws::new(set, we_environ::materials::table()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::keys::MaterialKey;
    use we_contracts::laws::Num;
    use we_contracts::matter::{Drive, Form, Matter, Thing};

    /// The numbers come from the set that is given, not from the ordinary one behind its back.
    #[test]
    fn a_try_reads_the_set_it_is_given() {
        let stone = Thing {
            kg: 0.6,
            water_kg_per_kg: 0.0,
            matter: Matter {
                mat: MaterialKey::new("flint").unwrap(),
                form: Form { l_m: 0.076, w_m: 0.076, t_m: 0.076, round: true },
                edge: None,
                rim_deg: None,
            },
        };
        let t = ContactTry {
            a: stone.clone(),
            b: stone,
            drive: Drive::Blow { speed_m_s: 2.0, body_kg: 75.0, rim_m: None, with_edge: false },
        };
        let energy = |set: &LawSet| try_contact(set, &t).energy_j.unwrap();
        // The hammer alone brings 0.6 * 2^2 / 2 = 1.2 J; the hand adds its share.
        let no_hand = LawSet { numbers: [(Num::HandShare, 0.0)].into_iter().collect() };
        assert!((energy(&no_hand) - 1.2).abs() < 1e-12);
        assert!(energy(&LawSet::default()) > 1.2);
    }
}
