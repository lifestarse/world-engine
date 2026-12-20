//! Kinship bases of ties (w1 3.18, s07 ties): household kin do not drift to strangers. The
//! decay of the close and trust scales runs toward a base; for kin that base is a share of the
//! we-mind start tie of the relation, for everybody else 0.
use crate::state::{Relation, WorldState};
use std::collections::BTreeMap;
use we_core::id::{PersonId, SiteId};
use we_mind::person::ties::RelationKind;

/// Share of the start tie that kin keep as the long-run base \[NEW\] \[unverified\].
pub const KIN_BASE_SHARE: f64 = 0.5;

/// The we-mind relation kind of a kin relation to the household head; None for non-kin.
pub fn kin_kind(r: Relation) -> Option<RelationKind> {
    Some(match r {
        Relation::Mother => RelationKind::Mother,
        Relation::Father => RelationKind::Father,
        Relation::Brother => RelationKind::Brother,
        Relation::Sister => RelationKind::Sister,
        Relation::Grandmother => RelationKind::Grandmother,
        Relation::Grandfather => RelationKind::Grandfather,
        Relation::Husband | Relation::Spouse => RelationKind::Husband,
        Relation::Wife => RelationKind::Wife,
        Relation::Partner => RelationKind::Partner,
        Relation::Son => RelationKind::Son,
        Relation::Daughter => RelationKind::Daughter,
        Relation::Cousin => RelationKind::Cousin,
        _ => return None,
    })
}

fn scaled(k: RelationKind) -> (i8, i8) {
    let (c, t) = k.start();
    let f = |v: i8| (f64::from(v) * KIN_BASE_SHARE).round() as i8;
    (f(c), f(t))
}

/// (close, trust) bases of every kin pair among the residents of `site` (both directions):
/// head - member by the member's relation, and children of one head as siblings.
pub fn kin_bases(st: &WorldState, site: SiteId) -> BTreeMap<(PersonId, PersonId), (i8, i8)> {
    let mut out = BTreeMap::new();
    let ids = st.residents(site);
    let mut children: BTreeMap<PersonId, Vec<PersonId>> = BTreeMap::new();
    for pid in &ids {
        let Some(p) = st.people.get(*pid) else { continue };
        let (Some(head), Some(rel)) = (p.core.head, p.core.relation) else { continue };
        if head == *pid {
            continue;
        }
        let Some(kind) = kin_kind(rel) else { continue };
        let b = scaled(kind);
        out.insert((*pid, head), b);
        out.insert((head, *pid), b);
        if matches!(rel, Relation::Son | Relation::Daughter) {
            children.entry(head).or_default().push(*pid);
        }
    }
    for kids in children.values() {
        for (i, a) in kids.iter().enumerate() {
            for b in kids.iter().skip(i + 1) {
                let sib = |x: PersonId| match st.people.get(x).and_then(|p| p.core.relation) {
                    Some(Relation::Daughter) => RelationKind::Sister,
                    _ => RelationKind::Brother,
                };
                out.insert((*a, *b), scaled(sib(*b)));
                out.insert((*b, *a), scaled(sib(*a)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kin_have_a_kind_and_bases_are_a_share_of_the_start() {
        assert_eq!(kin_kind(Relation::Neighbor), None);
        assert_eq!(kin_kind(Relation::Soldier), None);
        assert_eq!(kin_kind(Relation::Son), Some(RelationKind::Son));
        assert_eq!(scaled(RelationKind::Son), (40, 35));
    }
}
