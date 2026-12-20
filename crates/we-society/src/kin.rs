//! Kinship graph with derived relations (s04 K.1). Two adjacency maps and a bounded BFS; no graph crate.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::Sex;
use we_core::id::PersonId;
use we_core::rng::{Key128, Stream};

/// Longest path considered by 'relation'.
pub const MAX_STEPS: usize = 4;

/// Kin term: what the other person is to ego (English names of the Python Russian terms).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KinTerm {
    Father, Mother, Son, Daughter, Husband, Wife, Partner, Brother, Sister, Grandfather, Grandmother, Grandson, Granddaughter,
    GreatGrandfather, GreatGrandmother, GreatGrandson, GreatGranddaughter, Uncle, Aunt, Nephew, Niece, CousinM, CousinF,
    WifesFather, WifesMother, HusbandsFather, HusbandsMother, WifesBrother, WifesSister, HusbandsBrother, HusbandsSister,
    SonInLaw, DaughterInLaw, SistersHusband, BrothersWife, Stepfather, Stepmother, Stepson, Stepdaughter, CoFatherInLaw, CoMotherInLaw,
}

impl KinTerm {
    /// Sex implied by the term (Partner: none).
    pub fn sex(self) -> Option<Sex> {
        use KinTerm::*;
        match self {
            Father | Son | Husband | Brother | Grandfather | Grandson | GreatGrandfather | GreatGrandson | Uncle | Nephew | CousinM | WifesFather
            | HusbandsFather | WifesBrother | HusbandsBrother | SonInLaw | SistersHusband | Stepfather | Stepson | CoFatherInLaw => Some(Sex::Male),
            Partner => None,
            _ => Some(Sex::Female),
        }
    }
    /// Blood relatives (not affinity or step).
    pub fn is_blood(self) -> bool {
        use KinTerm::*;
        matches!(self, Father | Mother | Son | Daughter | Brother | Sister | Grandfather | Grandmother | Grandson | Granddaughter | GreatGrandfather
            | GreatGrandmother | GreatGrandson | GreatGranddaughter | Uncle | Aunt | Nephew | Niece | CousinM | CousinF)
    }
}

/// Initial tie (close, trust) by kin term on the -100..100 scale (s04 K.1). The close-kin rows mirror the
/// person subsystem's START table; the rest is the owner's decision \[unverified\].
pub fn kin_tie_start(term: KinTerm, overrides: Option<&BTreeMap<KinTerm, (i32, i32)>>) -> (i32, i32) {
    use KinTerm::*;
    if let Some(v) = overrides.and_then(|o| o.get(&term)) {
        return *v;
    }
    match term {
        Mother => (70, 70),
        Father => (60, 65),
        Brother => (50, 55),
        Sister => (55, 55),
        Grandmother => (60, 70),
        Grandfather => (55, 65),
        Husband | Wife => (75, 70),
        Partner => (70, 65),
        Son | Daughter => (80, 70),
        CousinF | CousinM => (30, 35),
        WifesFather | WifesMother | HusbandsFather | HusbandsMother => (20, 30),
        WifesBrother | WifesSister | HusbandsBrother | HusbandsSister | SonInLaw | DaughterInLaw | SistersHusband | BrothersWife => (20, 25),
        Stepfather | Stepmother | Stepson | Stepdaughter => (30, 35),
        CoFatherInLaw | CoMotherInLaw => (10, 20),
        Uncle | Aunt | Nephew | Niece => (35, 40),
        Grandson | Granddaughter => (75, 70),
        GreatGrandfather | GreatGrandmother => (50, 60),
        GreatGrandson | GreatGranddaughter => (60, 60),
    }
}

/// Tie start for an optional term: unknown term = (0, 0).
pub fn kin_tie_start_opt(term: Option<KinTerm>) -> (i32, i32) {
    term.map_or((0, 0), |t| kin_tie_start(t, None))
}

/// A node of the graph. 'virtual_' = placeholder needed only to connect relatives.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KinNode {
    pub sex: Option<Sex>,
    #[serde(default)]
    pub virtual_: bool,
}

/// Plain input of 'KinGraph::build'.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Family {
    pub people: BTreeMap<PersonId, KinNode>,
    /// (parent, child).
    pub parent: Vec<(PersonId, PersonId)>,
    pub spouse: Vec<(PersonId, PersonId)>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Edge {
    Child,
    Spouse,
}

/// Kinship graph: parent -> child edges and symmetric spouse edges.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KinGraph {
    nodes: BTreeMap<PersonId, KinNode>,
    parents: BTreeMap<PersonId, BTreeSet<PersonId>>,
    out: BTreeMap<PersonId, BTreeMap<PersonId, Edge>>,
}

/// A row of an ego-centred relative list.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgoRow {
    pub person: PersonId,
    pub term: KinTerm,
    /// \[NEW\] lineage side (s04 7-9): grandparents and cousins hang on the father's side when true.
    #[serde(default)]
    pub paternal: bool,
}

impl EgoRow {
    pub fn new(person: PersonId, term: KinTerm) -> EgoRow {
        EgoRow { person, term, paternal: false }
    }
}

fn pattern(path: &str, ego: Option<Sex>) -> Option<(KinTerm, KinTerm)> {
    use KinTerm::*;
    // (male relative, female relative)
    Some(match (path, ego) {
        ("P", _) => (Father, Mother),
        ("C", _) => (Son, Daughter),
        ("S", _) => (Husband, Wife),
        ("PC", _) => (Brother, Sister),
        ("PP", _) => (Grandfather, Grandmother),
        ("CC", _) => (Grandson, Granddaughter),
        ("PPP", _) => (GreatGrandfather, GreatGrandmother),
        ("CCC", _) => (GreatGrandson, GreatGranddaughter),
        ("PPC", _) => (Uncle, Aunt),
        ("PCC", _) => (Nephew, Niece),
        ("PPCC", _) => (CousinM, CousinF),
        ("SP", Some(Sex::Male)) => (WifesFather, WifesMother),
        ("SP", Some(Sex::Female)) => (HusbandsFather, HusbandsMother),
        ("SPC", Some(Sex::Male)) => (WifesBrother, WifesSister),
        ("SPC", Some(Sex::Female)) => (HusbandsBrother, HusbandsSister),
        ("CS", _) => (SonInLaw, DaughterInLaw),
        ("PCS", _) => (SistersHusband, BrothersWife),
        ("PS", _) => (Stepfather, Stepmother),
        ("SC", _) => (Stepson, Stepdaughter),
        ("CSP", _) => (CoFatherInLaw, CoMotherInLaw),
        _ => return None,
    })
}

impl KinGraph {
    pub fn new() -> KinGraph {
        KinGraph::default()
    }
    /// build_kin: nodes in id order; edge endpoints not listed are added with unknown sex.
    pub fn build(f: &Family) -> KinGraph {
        let mut g = KinGraph::new();
        for (id, n) in &f.people {
            g.add_person(*id, n.sex, n.virtual_);
        }
        for (p, c) in &f.parent {
            g.add_parent(*p, *c);
        }
        for (a, b) in &f.spouse {
            g.add_spouse(*a, *b);
        }
        g
    }
    /// Add or update a person (a known sex is never overwritten by None).
    pub fn add_person(&mut self, id: PersonId, sex: Option<Sex>, virtual_: bool) {
        let n = self.nodes.entry(id).or_insert(KinNode { sex, virtual_ });
        if sex.is_some() {
            n.sex = sex;
        }
        n.virtual_ &= virtual_;
    }
    fn touch(&mut self, id: PersonId) {
        self.nodes.entry(id).or_insert(KinNode { sex: None, virtual_: false });
    }
    pub fn add_parent(&mut self, parent: PersonId, child: PersonId) {
        if parent == child {
            return;
        }
        self.touch(parent);
        self.touch(child);
        self.parents.entry(child).or_default().insert(parent);
        self.out.entry(parent).or_default().insert(child, Edge::Child);
    }
    pub fn add_spouse(&mut self, a: PersonId, b: PersonId) {
        if a == b {
            return;
        }
        self.touch(a);
        self.touch(b);
        self.out.entry(a).or_default().insert(b, Edge::Spouse);
        self.out.entry(b).or_default().insert(a, Edge::Spouse);
    }
    pub fn node(&self, id: PersonId) -> Option<&KinNode> {
        self.nodes.get(&id)
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn people(&self) -> impl Iterator<Item = (PersonId, &KinNode)> {
        self.nodes.iter().map(|(k, v)| (*k, v))
    }
    pub fn parents_of(&self, id: PersonId) -> Vec<PersonId> {
        self.parents.get(&id).map(|s| s.iter().copied().collect()).unwrap_or_default()
    }
    pub fn children_of(&self, id: PersonId) -> Vec<PersonId> {
        self.out.get(&id).map(|m| m.iter().filter(|(_, e)| **e == Edge::Child).map(|(k, _)| *k).collect()).unwrap_or_default()
    }
    pub fn spouses_of(&self, id: PersonId) -> Vec<PersonId> {
        self.out.get(&id).map(|m| m.iter().filter(|(_, e)| **e == Edge::Spouse).map(|(k, _)| *k).collect()).unwrap_or_default()
    }

    /// Steps from x: "P" to each parent (sorted), then each out-neighbour in id order as "C" or "S".
    fn steps(&self, x: PersonId) -> Vec<(char, PersonId)> {
        let mut v: Vec<(char, PersonId)> = self.parents.get(&x).map(|s| s.iter().map(|p| ('P', *p)).collect()).unwrap_or_default();
        if let Some(m) = self.out.get(&x) {
            v.extend(m.iter().map(|(k, e)| (if *e == Edge::Child { 'C' } else { 'S' }, *k)));
        }
        v
    }

    /// The step string of the deciding path from a to b (diagnostics).
    pub fn path(&self, a: PersonId, b: PersonId) -> Option<String> {
        self.resolve(a, b).map(|(p, _)| p)
    }

    fn resolve(&self, a: PersonId, b: PersonId) -> Option<(String, (KinTerm, KinTerm))> {
        if a == b || !self.nodes.contains_key(&a) || !self.nodes.contains_key(&b) {
            return None;
        }
        let ego = self.nodes.get(&a).and_then(|n| n.sex);
        // Breadth-first over simple paths: shortest first, then by step order.
        let mut level: Vec<(Vec<PersonId>, String)> = vec![(vec![a], String::new())];
        for _ in 0..MAX_STEPS {
            let mut next = Vec::new();
            for (nodes, s) in &level {
                let Some(last) = nodes.last().copied() else { continue };
                for (c, to) in self.steps(last) {
                    if nodes.contains(&to) {
                        continue;
                    }
                    let mut s2 = s.clone();
                    s2.push(c);
                    if to == b {
                        if let Some(t) = pattern(&s2, ego) {
                            return Some((s2, t));
                        }
                        continue;
                    }
                    let mut n2 = nodes.clone();
                    n2.push(to);
                    next.push((n2, s2));
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        None
    }

    /// "What b is to a". None if a == b, a node is missing, no pattern matches, or b's sex is unknown.
    pub fn relation(&self, a: PersonId, b: PersonId) -> Option<KinTerm> {
        let (_, (m, f)) = self.resolve(a, b)?;
        match self.nodes.get(&b)?.sex? {
            Sex::Male => Some(m),
            Sex::Female => Some(f),
        }
    }

    /// Everybody related to 'a' within MAX_STEPS, with the term, in id order.
    pub fn relatives(&self, a: PersonId) -> Vec<(PersonId, KinTerm)> {
        self.nodes.keys().filter_map(|b| self.relation(a, *b).map(|t| (*b, t))).collect()
    }

    /// Id of a virtual relative of 'center' ("{center}~{tag}").
    pub fn virtual_id(center: PersonId, tag: &str) -> PersonId {
        we_core::id::derive_id(Stream::from_key(Key128 { k0: center.0, k1: 0x6b69_6e76_6972_7475 }), tag)
    }

    /// from_relations: build the graph from an ego-centred list. Supported terms: mother, father, brother,
    /// sister, grandmother, grandfather, husband, wife, partner, son, daughter, cousins. Missing links become
    /// virtual nodes. Siblings hang under the mother and, when present, the father \[NEW\]; grandparents
    /// and cousins follow 'paternal'; a partner gets the sex opposite to ego \[NEW\] (Python forces male).
    pub fn from_ego_relations(center: PersonId, sex: Option<Sex>, rows: &[EgoRow]) -> KinGraph {
        use KinTerm::*;
        let mut g = KinGraph::new();
        g.add_person(center, sex, false);
        let find = |t: KinTerm| rows.iter().find(|r| r.term == t).map(|r| r.person);
        let (mother, father) = (find(Mother), find(Father));
        for r in rows {
            let s = r.term.sex().or(match (r.term, sex) {
                (Partner, Some(Sex::Male)) => Some(Sex::Female),
                (Partner, Some(Sex::Female)) => Some(Sex::Male),
                _ => None,
            });
            g.add_person(r.person, s, false);
        }
        let virt = |g: &mut KinGraph, tag: &str, s: Sex| {
            let id = KinGraph::virtual_id(center, tag);
            g.nodes.entry(id).or_insert(KinNode { sex: Some(s), virtual_: true });
            id
        };
        if let Some(m) = mother {
            g.add_parent(m, center);
        }
        if let Some(f) = father {
            g.add_parent(f, center);
        }
        if let (Some(m), Some(f)) = (mother, father) {
            g.add_spouse(m, f);
        }
        for r in rows {
            match r.term {
                Mother | Father => {}
                Brother | Sister => {
                    let m = mother.unwrap_or_else(|| {
                        let v = virt(&mut g, "mother", Sex::Female);
                        g.add_parent(v, center);
                        v
                    });
                    g.add_parent(m, r.person);
                    if let Some(f) = father {
                        g.add_parent(f, r.person);
                    }
                }
                Grandmother | Grandfather | CousinM | CousinF => {
                    let via = if r.paternal {
                        father.unwrap_or_else(|| {
                            let v = virt(&mut g, "father", Sex::Male);
                            g.add_parent(v, center);
                            v
                        })
                    } else {
                        mother.unwrap_or_else(|| {
                            let v = virt(&mut g, "mother", Sex::Female);
                            g.add_parent(v, center);
                            v
                        })
                    };
                    if matches!(r.term, Grandmother | Grandfather) {
                        g.add_parent(r.person, via);
                    } else {
                        let side = if r.paternal { "p" } else { "m" };
                        let gm = rows
                            .iter()
                            .find(|x| x.term == Grandmother && x.paternal == r.paternal)
                            .map(|x| x.person)
                            .unwrap_or_else(|| virt(&mut g, &format!("grandmother:{side}"), Sex::Female));
                        g.add_parent(gm, via);
                        let aunt = virt(&mut g, &format!("aunt:{}", r.person.0), Sex::Female);
                        g.add_parent(gm, aunt);
                        g.add_parent(aunt, r.person);
                    }
                }
                Husband | Wife | Partner => g.add_spouse(center, r.person),
                Son | Daughter => g.add_parent(center, r.person),
                _ => {}
            }
        }
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: u64) -> PersonId {
        PersonId(n)
    }
    const M: Option<Sex> = Some(Sex::Male);
    const F: Option<Sex> = Some(Sex::Female);

    fn family() -> KinGraph {
        // ivan 1 (m) married to maria 2 (f); olga 3 (f) and petr 4 (m) are parents of maria; olga is parent of
        // anna 5 (f); petr is parent of boris 6 (m).
        let mut f = Family::default();
        for (id, s) in [(1, M), (2, F), (3, F), (4, M), (5, F), (6, M)] {
            f.people.insert(p(id), KinNode { sex: s, virtual_: false });
        }
        f.parent = vec![(p(3), p(2)), (p(4), p(2)), (p(3), p(5)), (p(4), p(6))];
        f.spouse = vec![(p(1), p(2))];
        KinGraph::build(&f)
    }

    #[test]
    fn spec_family() {
        let g = family();
        assert_eq!(g.relation(p(2), p(3)), Some(KinTerm::Mother));
        assert_eq!(g.relation(p(2), p(5)), Some(KinTerm::Sister));
        assert_eq!(g.relation(p(1), p(2)), Some(KinTerm::Wife));
        assert_eq!(g.relation(p(1), p(3)), Some(KinTerm::WifesMother));
        assert_eq!(g.relation(p(1), p(4)), Some(KinTerm::WifesFather));
        assert_eq!(g.relation(p(1), p(6)), Some(KinTerm::WifesBrother));
        assert_eq!(g.relation(p(3), p(1)), Some(KinTerm::SonInLaw));
        assert_eq!(g.relation(p(1), p(1)), None);
        assert_eq!(g.relation(p(1), p(99)), None);
        assert_eq!(g.relation(p(5), p(1)), Some(KinTerm::SistersHusband));
        assert_eq!(g.path(p(1), p(6)).as_deref(), Some("SPC"));
    }

    #[test]
    fn ego_relations() {
        let rows = [EgoRow::new(p(11), KinTerm::Mother), EgoRow::new(p(12), KinTerm::Brother), EgoRow::new(p(13), KinTerm::Husband)];
        let g = KinGraph::from_ego_relations(p(10), F, &rows);
        assert_eq!(g.relation(p(10), p(12)), Some(KinTerm::Brother));
        assert_eq!(g.relation(p(13), p(11)), Some(KinTerm::WifesMother));
        // No mother listed: a virtual one connects the siblings.
        let g = KinGraph::from_ego_relations(p(10), F, &[EgoRow::new(p(12), KinTerm::Sister), EgoRow::new(p(14), KinTerm::CousinM), EgoRow::new(p(15), KinTerm::Grandfather)]);
        assert_eq!(g.relation(p(10), p(12)), Some(KinTerm::Sister));
        assert_eq!(g.relation(p(10), p(14)), Some(KinTerm::CousinM));
        assert_eq!(g.relation(p(10), p(15)), Some(KinTerm::Grandfather));
        assert!(g.people().any(|(_, n)| n.virtual_));
        let g2 = KinGraph::from_ego_relations(p(10), M, &[EgoRow::new(p(20), KinTerm::Partner), EgoRow::new(p(21), KinTerm::Daughter)]);
        assert_eq!(g2.relation(p(10), p(20)), Some(KinTerm::Wife));
        assert_eq!(g2.relation(p(20), p(21)), Some(KinTerm::Stepdaughter));
        assert_eq!(g2.relatives(p(10)).len(), 2);
    }

    #[test]
    fn ties_and_serde() {
        assert_eq!(kin_tie_start(KinTerm::Mother, None), (70, 70));
        assert_eq!(kin_tie_start_opt(None), (0, 0));
        let o: BTreeMap<KinTerm, (i32, i32)> = [(KinTerm::Mother, (1, 2))].into_iter().collect();
        assert_eq!(kin_tie_start(KinTerm::Mother, Some(&o)), (1, 2));
        let g = family();
        let back: KinGraph = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back, g);
        // Unknown sex of the relative gives no term.
        let mut g = KinGraph::new();
        g.add_parent(p(1), p(2));
        assert_eq!(g.relation(p(2), p(1)), None);
    }
}
