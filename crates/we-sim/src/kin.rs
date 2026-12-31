//! Kinship bases of ties (w1 3.18, s07 ties): for kin, the value a close or trust tie has before
//! anything was stored for the pair is a share of the we-mind start tie of the relation; for
//! everybody else 0. Under s07 (line 729) close and trust do not decay, so the bases act where a
//! tie is first created or read (talk, action effects, the agent's view of its partners), not in
//! the daily decay (they are inert there: the decaying axes, fear, respect and grudge, have no
//! kin base).
use crate::state::{Person, Relation, WorldState};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::Sex;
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
        // The base of a pair is one number for both directions: a grandchild has that of the grandparent.
        Relation::Grandmother | Relation::Granddaughter => RelationKind::Grandmother,
        Relation::Grandfather | Relation::Grandson => RelationKind::Grandfather,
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

/// Writes the bases of a pair in both directions.
fn both(
    out: &mut BTreeMap<(PersonId, PersonId), (i8, i8)>,
    a: PersonId,
    b: PersonId,
    ab: (i8, i8),
    ba: (i8, i8),
) {
    out.insert((a, b), ab);
    out.insert((b, a), ba);
}

/// (close, trust) bases of every kin pair with a resident of `site` in it (both directions): `pair_bases` of everybody
/// who shares a head, a mother or a father, and of each with that person.
pub fn kin_bases(st: &WorldState, site: SiteId) -> BTreeMap<(PersonId, PersonId), (i8, i8)> {
    let residents: BTreeSet<PersonId> = st.residents(site).into_iter().collect();
    let mut groups: BTreeMap<PersonId, BTreeSet<PersonId>> = BTreeMap::new();
    for (pid, p) in st.people.iter() {
        for k in [p.core.head, p.core.mother, p.core.father]
            .into_iter()
            .flatten()
        {
            groups.entry(k).or_default().extend([pid, k]);
        }
    }
    let mut out = BTreeMap::new();
    for group in groups.values() {
        let ids: Vec<PersonId> = group.iter().copied().collect();
        for (i, a) in ids.iter().enumerate() {
            for b in ids
                .iter()
                .skip(i + 1)
                .filter(|b| residents.contains(a) || residents.contains(b))
            {
                out.extend(pair_bases(st, *a, *b));
            }
        }
    }
    out
}

/// The kin bases of one pair (both directions), the one rule of kinship here (used per talk and per action batch).
/// The first that fits gives the pair: a recorded parent and the child; head and member by the word of the
/// member; two members of one head (his partner and his child, two children of his, two siblings of his); children
/// of one recorded parent.
pub fn pair_bases(
    st: &WorldState,
    a: PersonId,
    b: PersonId,
) -> BTreeMap<(PersonId, PersonId), (i8, i8)> {
    let mut out = BTreeMap::new();
    let (Some(pa), Some(pb)) = (st.people.get(a), st.people.get(b)) else {
        return out;
    };
    if a == b {
        return out;
    }
    let child_kind = |p: &Person| {
        if p.core.sex == Some(Sex::Male) {
            RelationKind::Son
        } else {
            RelationKind::Daughter
        }
    };
    let sib = |p: &Person| {
        if p.core.sex == Some(Sex::Male) {
            RelationKind::Brother
        } else {
            RelationKind::Sister
        }
    };
    // 1. a recorded parent
    for (c, p) in [(pa, b), (pb, a)] {
        if c.core.mother == Some(p) || c.core.father == Some(p) {
            let v = scaled(child_kind(c));
            both(&mut out, a, b, v, v);
            return out;
        }
    }
    // 2. head and member
    for (m, h) in [(pa, b), (pb, a)] {
        if m.core.head == Some(h) {
            if let Some(kind) = m.core.relation.and_then(kin_kind) {
                let v = scaled(kind);
                both(&mut out, a, b, v, v);
                return out;
            }
        }
    }
    // 3. two members of one head
    if pa.core.head.is_some() && pa.core.head == pb.core.head {
        let (ra, rb) = (pa.core.relation, pb.core.relation);
        let child = |r: Option<Relation>| matches!(r, Some(Relation::Son | Relation::Daughter));
        let sibling_of_head =
            |r: Option<Relation>| matches!(r, Some(Relation::Brother | Relation::Sister));
        let partner = |r: Option<Relation>| r.is_some_and(Relation::is_partner);
        if (partner(ra) && child(rb)) || (child(ra) && partner(rb)) {
            let v = scaled(child_kind(if child(ra) { pa } else { pb }));
            both(&mut out, a, b, v, v);
            return out;
        }
        if (child(ra) && child(rb)) || (sibling_of_head(ra) && sibling_of_head(rb)) {
            both(&mut out, a, b, scaled(sib(pb)), scaled(sib(pa)));
            return out;
        }
    }
    // 4. children of one recorded parent
    let same = |x: Option<PersonId>, y: Option<PersonId>| x.is_some() && x == y;
    if same(pa.core.mother, pb.core.mother) || same(pa.core.father, pb.core.father) {
        both(&mut out, a, b, scaled(sib(pb)), scaled(sib(pa)));
    }
    out
}

/// \[NEW\] The living children of somebody, who may be dead, the eldest first: by recorded parents, or as a son or daughter in
/// the household he heads.
pub fn children_of(st: &WorldState, of: PersonId) -> Vec<PersonId> {
    let mut out: Vec<_> = st
        .people
        .iter()
        .filter(|(id, o)| {
            let c = &o.core;
            let word = matches!(c.relation, Some(Relation::Son | Relation::Daughter));
            c.alive
                && *id != of
                && (c.mother == Some(of) || c.father == Some(of) || (c.head == Some(of) && word))
        })
        .map(|(id, o)| (o.core.born, id))
        .collect();
    out.sort_unstable();
    out.into_iter().map(|(_, id)| id).collect()
}

/// \[NEW\] The next of kin of `of`, who may be dead, among the living, never `besides`: the partner, the eldest child (by
/// recorded parents, or a son or daughter in the household `of` heads; ties by id), the mother, the father, the
/// head whose son or daughter `of` is, and the eldest of the other kin who live with him. The one order of heirs.
pub fn next_of_kin(st: &WorldState, of: PersonId, besides: Option<PersonId>) -> Option<PersonId> {
    let p = st.people.get(of)?;
    let ok = |x: &PersonId| {
        *x != of && Some(*x) != besides && st.people.get(*x).is_some_and(|o| o.core.alive)
    };
    let child = |r: Option<Relation>| matches!(r, Some(Relation::Son | Relation::Daughter));
    if let Some(x) = crate::vital::spouse_of(st, of).filter(ok) {
        return Some(x);
    }
    if let Some(x) = children_of(st, of).into_iter().find(ok) {
        return Some(x);
    }
    let eldest = |of_them: &dyn Fn(PersonId, &Person) -> bool| {
        st.people
            .iter()
            .filter(|(id, o)| ok(id) && of_them(*id, *o))
            .min_by_key(|(id, o)| (o.core.born, *id))
            .map(|(id, _)| id)
    };
    [
        p.core.mother,
        p.core.father,
        p.core.head.filter(|_| child(p.core.relation)),
    ]
    .into_iter()
    .flatten()
    .find(ok)
    .or_else(|| eldest(&|id, _| crate::household::same_household(st, id, of)))
}

/// Kin bases of every pair among `ids`.
pub fn bases_among(st: &WorldState, ids: &[PersonId]) -> BTreeMap<(PersonId, PersonId), (i8, i8)> {
    let mut out = BTreeMap::new();
    for (i, a) in ids.iter().enumerate() {
        for b in ids.iter().skip(i + 1) {
            out.extend(pair_bases(st, *a, *b));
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

    /// ids 0..5 live at site a, 0 a man at the head, 1 his mother by relation.
    fn town() -> (WorldState, Vec<PersonId>) {
        crate::tests::world(71, &crate::tests::oracles(false))
    }

    fn put(st: &mut WorldState, pid: PersonId, sex: Sex, head: Option<PersonId>, rel: Relation) {
        let c = &mut st.people.get_mut(pid).expect("p").core;
        (c.sex, c.head, c.relation) = (Some(sex), head, Some(rel));
    }

    #[test]
    fn a_mother_is_tied_to_her_child() {
        let (mut st, ids) = town();
        let (man, wife, son, girl, other) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        put(&mut st, man, Sex::Male, None, Relation::Head);
        put(&mut st, wife, Sex::Female, Some(man), Relation::Wife);
        put(&mut st, son, Sex::Male, Some(man), Relation::Son);
        put(&mut st, girl, Sex::Female, Some(man), Relation::Daughter);
        // The wife and the son of one head, before any parent is recorded; then recorded.
        assert_eq!(
            pair_bases(&st, wife, son).get(&(son, wife)),
            Some(&(40, 35))
        );
        st.people.get_mut(son).expect("p").core.mother = Some(wife);
        let v = scaled(RelationKind::Son);
        assert_eq!(
            pair_bases(&st, son, wife),
            BTreeMap::from([((son, wife), v), ((wife, son), v)])
        );
        // Siblings: each sees what the other is.
        assert_eq!(
            pair_bases(&st, son, girl),
            BTreeMap::from([
                ((son, girl), scaled(RelationKind::Sister)),
                ((girl, son), scaled(RelationKind::Brother))
            ])
        );
        // A daughter of the same mother who heads her own household is a sister too.
        put(&mut st, other, Sex::Female, None, Relation::Head);
        assert!(pair_bases(&st, son, other).is_empty());
        st.people.get_mut(other).expect("p").core.mother = Some(wife);
        assert_eq!(
            pair_bases(&st, son, other).get(&(son, other)),
            Some(&scaled(RelationKind::Sister))
        );
        // The table of the site holds the same rows as asking every pair.
        let here = st.residents(crate::tests::site_a());
        assert_eq!(
            kin_bases(&st, crate::tests::site_a()),
            bases_among(&st, &here)
        );
    }

    #[test]
    fn the_order_of_heirs() {
        let (mut st, ids) = town();
        let (man, wife, son, father, lodger) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        put(&mut st, man, Sex::Male, None, Relation::Head);
        put(&mut st, wife, Sex::Female, Some(man), Relation::Wife);
        put(&mut st, son, Sex::Male, Some(man), Relation::Son);
        put(&mut st, father, Sex::Male, None, Relation::Head);
        put(&mut st, lodger, Sex::Male, Some(man), Relation::Brother);
        st.people.get_mut(man).expect("p").core.father = Some(father);
        for p in [man, lodger] {
            st.people.get_mut(p).expect("p").ext.home = Some(we_core::id::PlaceId(900));
        }
        let kill =
            |st: &mut WorldState, p: PersonId| st.people.get_mut(p).expect("p").core.alive = false;
        kill(&mut st, man);
        assert_eq!(next_of_kin(&st, man, None), Some(wife));
        assert_eq!(next_of_kin(&st, man, Some(wife)), Some(son));
        kill(&mut st, wife);
        assert_eq!(next_of_kin(&st, man, None), Some(son));
        kill(&mut st, son);
        assert_eq!(next_of_kin(&st, man, None), Some(father));
        kill(&mut st, father);
        assert_eq!(
            next_of_kin(&st, man, None),
            Some(lodger),
            "a brother under his roof"
        );
        kill(&mut st, lodger);
        assert_eq!(next_of_kin(&st, man, None), None);
    }
}
