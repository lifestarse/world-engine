//! Daughter languages (s05 3.3), \[NEW\] history splits and language distance (s05 8.3).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::Stream;
use we_core::time::Instant;

use crate::change::{evolve, SoundChange, CHANGE_POOL, SPLIT_POOL};
use crate::convention::Convention;
use crate::domains;
use crate::error::NameError;
use crate::key::{FamilyId, LanguageId, Slot};
use crate::meaning::MeaningId;
use crate::ortho::Filter;
use crate::phoneme::{Morph, Phoneme, StressRule, LINK_PREF, STRESS_RULES};
use crate::proto::{ProtoLanguage, MORPHEMES_PER_SLOT, SPARE_MORPHEMES};
use crate::rngx::{choice, randint, sample};
use crate::rule::{rule_presets, FeatureRule};

/// Sound changes per base daughter: 3..=6 (s05 3.3).
pub const BASE_CHANGES: (i64, i64) = (3, 6);
/// \[NEW\] Changes added per century of separation by a split: 1..=2 (s05 8.3).
pub const SPLIT_CHANGES_PER_CENTURY: (i64, i64) = (1, 2);
/// \[NEW\] At most this many centuries count for one split. // [unverified]
pub const SPLIT_MAX_CENTURIES: u16 = 8;
/// \[NEW\] Probability that a split daughter also gains one feature-rule preset (`rule::RULE_PRESETS`:
/// vowel harmony, final-consonant loss, ...). Drawn from its own sub-stream, so the other split draws
/// are unchanged. // [unverified]
pub const SPLIT_RULE_P: f64 = 0.3;
/// \[NEW\] At most this many caller-given feature rules per split. // [unverified]
pub const SPLIT_MAX_RULES: usize = 8;
/// \[NEW\] Probability that a split daughter re-draws its stress rule. // [unverified]
pub const SPLIT_STRESS_REDRAW_P: f64 = 0.25;
/// \[NEW\] Scale of the intelligibility decay `exp(-d / scale)`. // [unverified]
pub const INTELLIGIBILITY_SCALE: f64 = 6.0;
/// \[NEW\] Intelligibility (permille) from which speech is understood. // [unverified]
pub const UNDERSTAND_PERMILLE: u16 = 500;
/// \[NEW\] Tree distance added between families (edges proto -> world root -> proto).
pub const CROSS_FAMILY_EDGES: u32 = 2;

/// A language: the family proto plus its own morpheme picks, stress rule and sound-change chain.
#[derive(Clone, Debug, PartialEq)]
pub struct Language {
    pub id: LanguageId,
    pub family: FamilyId,
    pub proto: Arc<ProtoLanguage>,
    pub stress: StressRule,
    /// Full chain from the proto-language, applied in order.
    pub changes: Vec<SoundChange>,
    /// `Slot::pick` entries per slot, evolved and cleaned.
    pub morphemes: BTreeMap<Slot, Vec<Morph>>,
    /// Evolved proto roots, indexed by `MeaningId`.
    pub roots: Vec<Morph>,
    /// \[NEW\] naming convention (s05 8.5).
    pub convention: Convention,
    /// Parent of a split daughter.
    pub parent: Option<LanguageId>,
}

/// Replace rough morphemes by clean ones of the same slot (s05 3.4 `clean_morphemes`).
fn clean_morphemes(
    proto: &ProtoLanguage,
    slot: Slot,
    changes: &[SoundChange],
    chosen: Vec<Morph>,
    filter: &Filter,
) -> Result<Vec<Morph>, NameError> {
    if !chosen.iter().any(|m| filter.rough_morpheme(m)) {
        return Ok(chosen);
    }
    let mut pool: Vec<Morph> = Vec::new();
    for i in 0..(MORPHEMES_PER_SLOT as u32 + SPARE_MORPHEMES) {
        let m = evolve(changes, &proto.spare_morpheme(slot, i));
        if !filter.rough_morpheme(&m) && !chosen.contains(&m) {
            pool.push(m);
        }
    }
    let mut pool = pool.into_iter();
    let mut out = Vec::with_capacity(chosen.len());
    for m in chosen {
        if filter.rough_morpheme(&m) {
            let Some(clean) = pool.next() else {
                return Err(NameError::NoCleanMorpheme {
                    slot: format!("{slot:?}"),
                    family: format!("{}/{}", proto.family.world.0, proto.family.index),
                });
            };
            out.push(clean);
        } else {
            out.push(m);
        }
    }
    Ok(out)
}

impl Language {
    /// Generate base daughter `id` of its family (s05 3.3, draw order: changes, morpheme picks, stress).
    pub fn generate(
        id: LanguageId,
        proto: Arc<ProtoLanguage>,
        filter: &Filter,
    ) -> Result<Language, NameError> {
        let id = id.base_of();
        let mut r = Stream::root(id.world).domain(domains::LANG).sub(id).seq();
        let n = randint(&mut r, BASE_CHANGES.0, BASE_CHANGES.1) as usize;
        let kinds = sample(&mut r, &CHANGE_POOL, n);
        let changes: Vec<SoundChange> = kinds
            .into_iter()
            .map(|k| SoundChange::draw(&mut r, k))
            .collect();
        let mut morphemes = BTreeMap::new();
        let idx: Vec<usize> = (0..MORPHEMES_PER_SLOT).collect();
        for slot in Slot::ALL {
            let mut picked = sample(&mut r, &idx, slot.pick());
            picked.sort_unstable();
            let cands = proto.morphemes.get(&slot).cloned().unwrap_or_default();
            let chosen: Vec<Morph> = picked
                .iter()
                .filter_map(|&i| cands.get(i))
                .map(|m| evolve(&changes, m))
                .collect();
            morphemes.insert(
                slot,
                clean_morphemes(&proto, slot, &changes, chosen, filter)?,
            );
        }
        let roots = proto.roots.iter().map(|m| evolve(&changes, m)).collect();
        let stress = choice(&mut r, &STRESS_RULES)
            .copied()
            .unwrap_or(StressRule::Penult);
        let convention = Convention::draw(id);
        Ok(Language {
            id,
            family: id.family(),
            proto,
            stress,
            changes,
            morphemes,
            roots,
            convention,
            parent: None,
        })
    }

    /// \[NEW\] Daughter `child` split off `parent` (s05 8.3): the parent plus 1-2 changes per century of
    /// separation, then (with `SPLIT_RULE_P`) one drawn feature-rule preset, then the node's own
    /// data-given rules, re-applied to its morphemes and roots; the stress rule may be re-drawn.
    pub fn split_from(
        parent: &Language,
        child: LanguageId,
        node: &SplitNode,
        filter: &Filter,
    ) -> Result<Language, NameError> {
        let mut r = Stream::root(child.world)
            .domain(domains::SPLIT)
            .sub(child)
            .seq();
        let centuries = node.centuries.clamp(1, SPLIT_MAX_CENTURIES);
        let mut n = 0usize;
        for _ in 0..centuries {
            n += randint(
                &mut r,
                SPLIT_CHANGES_PER_CENTURY.0,
                SPLIT_CHANGES_PER_CENTURY.1,
            ) as usize;
        }
        let mut extra = Vec::with_capacity(n);
        for _ in 0..n {
            let kind = choice(&mut r, &SPLIT_POOL)
                .copied()
                .unwrap_or(SPLIT_POOL[0]);
            extra.push(SoundChange::draw(&mut r, kind));
        }
        let mut rr = Stream::root(child.world)
            .domain(domains::SPLIT)
            .sub((child, "rules"))
            .seq();
        if rr.unit() < SPLIT_RULE_P {
            if let Some(rule) = choice(&mut rr, &rule_presets()).copied() {
                extra.push(SoundChange::from_rule(rule));
            }
        }
        extra.extend(node.rules.iter().copied().map(SoundChange::from_rule));
        let mut changes = parent.changes.clone();
        changes.extend(extra.iter().copied());
        let mut morphemes = BTreeMap::new();
        for (slot, ms) in &parent.morphemes {
            let chosen: Vec<Morph> = ms.iter().map(|m| evolve(&extra, m)).collect();
            morphemes.insert(
                *slot,
                clean_morphemes(&parent.proto, *slot, &changes, chosen, filter)?,
            );
        }
        let roots = parent.roots.iter().map(|m| evolve(&extra, m)).collect();
        let stress = if r.unit() < SPLIT_STRESS_REDRAW_P {
            choice(&mut r, &STRESS_RULES)
                .copied()
                .unwrap_or(parent.stress)
        } else {
            parent.stress
        };
        Ok(Language {
            id: child,
            family: parent.family,
            proto: parent.proto.clone(),
            stress,
            changes,
            morphemes,
            roots,
            convention: parent.convention.clone(),
            parent: Some(parent.id),
        })
    }

    /// Evolved root of a meaning.
    pub fn root(&self, m: MeaningId) -> Option<&Morph> {
        self.roots.get(usize::from(m.0))
    }

    /// Morphemes of a slot.
    pub fn morphemes(&self, slot: Slot) -> &[Morph] {
        self.morphemes.get(&slot).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Linking consonants in order (s05 3.5 `link_options`): link_cons, then n r l v s present among the
    /// consonants, then the other consonants in Zipf order; j excluded; no duplicates.
    pub fn link_options(&self) -> Vec<Phoneme> {
        let cons: Vec<Phoneme> = self
            .proto
            .consonants
            .iter()
            .map(|(c, _)| *c)
            .filter(|c| *c != Phoneme::J)
            .collect();
        let mut out = vec![self.proto.link_cons];
        for c in LINK_PREF
            .iter()
            .copied()
            .filter(|c| cons.contains(c))
            .chain(cons.iter().copied().filter(|c| !LINK_PREF.contains(c)))
        {
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }
}

/// \[NEW\] A daughter made by history (polity split, distant colony).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitNode {
    pub parent: LanguageId,
    pub at: Instant,
    /// Centuries of separation the split stands for (at least 1 counts).
    pub centuries: u16,
    /// \[NEW\] Sound changes given by data or history (s05 8.2 feature rules), applied after the drawn
    /// ones, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<FeatureRule>,
}

/// \[NEW\] The languages history has split off (s05 8.3). World state: serialized with `NameRegistry`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageTree {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    nodes: BTreeMap<LanguageId, SplitNode>,
}

/// The empty tree (base languages only).
pub static EMPTY_TREE: LanguageTree = LanguageTree {
    nodes: BTreeMap::new(),
};

impl LanguageTree {
    pub const fn new() -> LanguageTree {
        LanguageTree {
            nodes: BTreeMap::new(),
        }
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn node(&self, id: LanguageId) -> Option<&SplitNode> {
        self.nodes.get(&id)
    }
    /// \[NEW\] The languages of a map whose history is known: a row per language with its family, the row of its parent and
    /// the centuries it has been apart from it. A row is found again by its number ([`Self::numbered`]).
    pub fn of_rows(
        world: we_core::id::WorldSeed,
        at: Instant,
        rows: &[(u32, Option<u32>, u16)],
    ) -> LanguageTree {
        let id = |n: u32, family: u32| LanguageId {
            split: n + 1,
            ..LanguageId::base(world, family * crate::key::FAMILY_SIZE)
        };
        let nodes = (0u32..).zip(rows).map(|(n, (family, parent, centuries))| {
            let parent = parent.map_or(id(0, *family).base_of(), |p| id(p, *family));
            let node = SplitNode {
                parent,
                at,
                centuries: *centuries,
                rules: Vec::new(),
            };
            (id(n, *family), node)
        });
        LanguageTree {
            nodes: nodes.collect(),
        }
    }
    /// \[NEW\] The language of a number of the map: its row in a tree of rows, else the base language of that number.
    pub fn numbered(&self, world: we_core::id::WorldSeed, n: u32) -> LanguageId {
        let row = |id: &&LanguageId| id.split == n + 1 && id.world == world;
        self.nodes
            .keys()
            .find(row)
            .copied()
            .unwrap_or(LanguageId::base(world, n))
    }
    /// True for base languages and known split daughters.
    pub fn contains(&self, id: LanguageId) -> bool {
        id.is_base() || self.nodes.contains_key(&id)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&LanguageId, &SplitNode)> {
        self.nodes.iter()
    }
    /// Direct daughters of a language, in id order.
    pub fn children(&self, id: LanguageId) -> Vec<LanguageId> {
        self.nodes
            .iter()
            .filter(|(_, n)| n.parent == id)
            .map(|(k, _)| *k)
            .collect()
    }
    /// Split a daughter off `parent` at `at`. Deterministic: the id is a keyed hash of (parent, instant,
    /// centuries, ordinal among identical splits).
    pub fn split(
        &mut self,
        parent: LanguageId,
        at: Instant,
        centuries: u16,
    ) -> Result<LanguageId, NameError> {
        self.split_with(parent, at, centuries, Vec::new())
    }
    /// \[NEW\] Split with extra data-given feature rules (validated; at most `SPLIT_MAX_RULES`). The id
    /// hash covers the rules too (when there are any), so different rule sets give different ids.
    pub fn split_with(
        &mut self,
        parent: LanguageId,
        at: Instant,
        centuries: u16,
        rules: Vec<FeatureRule>,
    ) -> Result<LanguageId, NameError> {
        if !self.contains(parent) {
            return Err(NameError::UnknownLanguage(parent.text()));
        }
        if rules.len() > SPLIT_MAX_RULES {
            return Err(NameError::BadRule(format!(
                "{} rules, at most {SPLIT_MAX_RULES}",
                rules.len()
            )));
        }
        for r in &rules {
            r.validate()
                .map_err(|e| NameError::BadRule(e.to_string()))?;
        }
        let notation: Vec<String> = rules.iter().map(FeatureRule::notation).collect();
        let mut ordinal: u32 = 0;
        loop {
            let base = Stream::root(parent.world).domain(domains::SPLIT_ID);
            let s = if notation.is_empty() {
                base.sub((parent, at.total_ms(), centuries, ordinal))
            } else {
                base.sub((parent, at.total_ms(), centuries, ordinal))
                    .sub(notation.join(";"))
            };
            let h = s.u64_at(0);
            let split = ((h as u32) | 1).max(1);
            let id = LanguageId {
                world: parent.world,
                index: parent.index,
                split,
            };
            if !self.nodes.contains_key(&id) && id != parent {
                self.nodes.insert(
                    id,
                    SplitNode {
                        parent,
                        at,
                        centuries,
                        rules,
                    },
                );
                return Ok(id);
            }
            ordinal += 1;
        }
    }
    /// Remove a split daughter that has no daughters of its own (for rollback tooling).
    pub fn remove_leaf(&mut self, id: LanguageId) -> bool {
        if self.children(id).is_empty() {
            self.nodes.remove(&id).is_some()
        } else {
            false
        }
    }
    /// \[NEW\] The split nodes on the way from `id` to its base language (empty for a base language). Two
    /// trees build the same language for `id` exactly when these agree, so caches key on them.
    pub fn path(&self, id: LanguageId) -> Result<Arc<[SplitNode]>, NameError> {
        let mut out = Vec::new();
        let mut cur = id;
        while !cur.is_base() {
            let node = self
                .nodes
                .get(&cur)
                .ok_or_else(|| NameError::UnknownLanguage(cur.text()))?;
            out.push(node.clone());
            cur = node.parent;
            if out.len() > self.nodes.len() {
                return Err(NameError::UnknownLanguage(id.text()));
            }
        }
        Ok(out.into())
    }
    /// `[id, parent, ..., base]`.
    pub fn lineage(&self, id: LanguageId) -> Result<Vec<LanguageId>, NameError> {
        let mut out = vec![id];
        let mut cur = id;
        while !cur.is_base() {
            let node = self
                .nodes
                .get(&cur)
                .ok_or_else(|| NameError::UnknownLanguage(cur.text()))?;
            cur = node.parent;
            if out.contains(&cur) || out.len() > 10_000 {
                return Err(NameError::UnknownLanguage(id.text()));
            }
            out.push(cur);
        }
        Ok(out)
    }
    /// Edges between two languages in the tree (base daughters hang under their family proto, families under
    /// the world root). None for different worlds or unknown ids.
    pub fn tree_distance(&self, a: LanguageId, b: LanguageId) -> Option<u32> {
        if a.world != b.world {
            return None;
        }
        let la = self.lineage(a).ok()?;
        let lb = self.lineage(b).ok()?;
        if let Some((i, j)) = la
            .iter()
            .enumerate()
            .find_map(|(i, x)| lb.iter().position(|y| y == x).map(|j| (i, j)))
        {
            return Some((i + j) as u32);
        }
        let base = (la.len() + lb.len()) as u32;
        if a.family() == b.family() {
            Some(base)
        } else {
            Some(base + CROSS_FAMILY_EDGES)
        }
    }
}

/// \[NEW\] Distance between two languages (s05 8.3): tree distance + number of sound changes not shared
/// (multiset symmetric difference of the chains). `u32::MAX` across worlds.
pub fn distance(a: &Language, b: &Language, tree: &LanguageTree) -> u32 {
    if a.id == b.id {
        return 0;
    }
    let Some(t) = tree.tree_distance(a.id, b.id) else {
        return u32::MAX;
    };
    let mut rest: Vec<SoundChange> = b.changes.clone();
    let mut shared = 0usize;
    for c in &a.changes {
        if let Some(p) = rest.iter().position(|x| x == c) {
            rest.swap_remove(p);
            shared += 1;
        }
    }
    let non_shared = a.changes.len() + b.changes.len() - 2 * shared;
    t.saturating_add(non_shared as u32)
}

/// \[NEW\] Mutual intelligibility in permille for a language distance: `1000 * exp(-d / 6)`, 1000 at d = 0.
pub fn intelligibility(distance: u32) -> u16 {
    if distance == 0 {
        return 1000;
    }
    if distance == u32::MAX {
        return 0;
    }
    let x = 1000.0 * math::exp(-f64::from(distance) / INTELLIGIBILITY_SCALE);
    math::round_half_even(x).clamp(0.0, 1000.0) as u16
}

/// \[NEW\] True if a speaker understands speech at this distance (intelligibility >= 500 permille).
pub fn understands(distance: u32) -> bool {
    intelligibility(distance) >= UNDERSTAND_PERMILLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ortho::{LatinOrthography, Orthography};
    use we_core::id::WorldSeed;

    fn filter() -> Filter {
        Filter::new(Arc::new(LatinOrthography::default()), &[])
    }
    fn lang(w: u64, k: u32) -> Language {
        let id = LanguageId::base(WorldSeed(w), k);
        Language::generate(
            id,
            Arc::new(ProtoLanguage::generate(id.family())),
            &filter(),
        )
        .unwrap()
    }

    #[test]
    fn fifty_languages_have_valid_shape() {
        let f = filter();
        for w in [42u64, 7, 100, 5, 2026] {
            for k in 0..10 {
                let l = lang(w, k);
                assert!((3..=6).contains(&l.changes.len()));
                assert_eq!(l.morphemes.len(), Slot::ALL.len());
                for s in Slot::ALL {
                    assert_eq!(l.morphemes(s).len(), s.pick(), "{s:?}");
                    assert!(l.morphemes(s).iter().all(|m| !f.rough_morpheme(m)));
                }
                assert_eq!(l.roots.len(), l.proto.roots.len());
                let links = l.link_options();
                assert_eq!(links[0], l.proto.link_cons);
                assert!(links.iter().all(|c| c.is_consonant() && *c != Phoneme::J));
                let set: std::collections::BTreeSet<_> = links.iter().collect();
                assert_eq!(set.len(), links.len());
            }
        }
    }

    #[test]
    fn same_family_shares_proto() {
        let a = lang(42, 0);
        let b = lang(42, 3);
        let c = lang(42, 4);
        assert_eq!(a.proto.roots, b.proto.roots);
        assert_eq!(a.proto.morphemes, b.proto.morphemes);
        assert_ne!(a.proto.roots, c.proto.roots);
        assert_ne!(lang(43, 0).proto.roots, a.proto.roots);
    }

    #[test]
    fn rough_morphemes_are_replaced() {
        // Reserve the written form of a chosen morpheme: it becomes rough, so the cleaning path must replace
        // it from the evolved proto-morphemes / spares, and the language still builds.
        let plain = filter();
        let mut checked = 0;
        for k in 0..12 {
            let id = LanguageId::base(WorldSeed(42), k);
            let p = Arc::new(ProtoLanguage::generate(id.family()));
            let base = Language::generate(id, p.clone(), &plain).unwrap();
            let m0 = base.morphemes(Slot::State)[0].clone();
            let text = LatinOrthography::default().render(&m0).to_lowercase();
            if text.chars().count() < 2 {
                continue;
            }
            let f = Filter::new(
                Arc::new(LatinOrthography::default()),
                std::slice::from_ref(&text),
            );
            assert!(f.rough_morpheme(&m0));
            let l = Language::generate(id, p, &f).unwrap();
            for s in Slot::ALL {
                assert!(
                    l.morphemes(s).iter().all(|m| !f.rough_morpheme(m)),
                    "{text}"
                );
            }
            assert_ne!(l.morphemes(Slot::State)[0], m0, "{text}");
            assert_eq!(l.morphemes(Slot::State).len(), Slot::State.pick());
            checked += 1;
        }
        assert!(checked >= 3, "{checked}");
    }

    #[test]
    fn splits_and_distance() {
        let base = lang(42, 2);
        let mut tree = LanguageTree::new();
        let at = Instant::at_minute(1_000_000);
        let d1 = tree.split(base.id, at, 3).unwrap();
        let d1b = tree.split(base.id, at, 3).unwrap();
        assert_ne!(d1, d1b);
        let d2 = tree.split(d1, at, 1).unwrap();
        assert_eq!(tree.lineage(d2).unwrap(), vec![d2, d1, base.id]);
        assert_eq!(d2.family(), base.family);
        let l1 = Language::split_from(&base, d1, tree.node(d1).unwrap(), &filter()).unwrap();
        assert!(l1.changes.len() >= base.changes.len() + 3);
        assert_eq!(&l1.changes[..base.changes.len()], &base.changes[..]);
        assert_eq!(tree.tree_distance(base.id, d1), Some(1));
        assert_eq!(tree.tree_distance(d2, base.id), Some(2));
        assert_eq!(tree.tree_distance(d1, d1b), Some(2));
        let sib = lang(42, 3);
        assert_eq!(tree.tree_distance(base.id, sib.id), Some(2));
        assert_eq!(
            tree.tree_distance(base.id, LanguageId::base(WorldSeed(42), 9)),
            Some(4)
        );
        assert_eq!(
            tree.tree_distance(base.id, LanguageId::base(WorldSeed(1), 2)),
            None
        );
        let dd = distance(&base, &l1, &tree);
        assert_eq!(dd, 1 + (l1.changes.len() - base.changes.len()) as u32);
        assert_eq!(distance(&base, &base, &tree), 0);
        assert!(distance(&base, &sib, &tree) >= 2);
        assert_eq!(intelligibility(0), 1000);
        assert!(intelligibility(3) > intelligibility(10));
        assert!(understands(2) && !understands(30));
        let json = serde_json::to_string(&tree).unwrap();
        let back: LanguageTree = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tree);
        assert!(we_core::canon::to_canon_string(&tree).is_ok());
    }
}
