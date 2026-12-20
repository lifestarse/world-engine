//! Personal labels for people the observer does not know by name (s08 3.16, labels.py). A registry
//! belongs to one observer; people indistinguishable at a level share a label (deliberate confusion in
//! the dark).

use crate::error::{PResult, PerceptionError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{PropKey, TraitKey};
use we_core::id::ActorId;

/// Display order of label parts.
pub const LABEL_ORDER: [&str; 14] = ["height", "build", "weapon", "clothing", "clothing_color", "carry", "wound", "hair", "beard", "age_look", "face_mark", "insignia", "eyes", "side"];
/// Parts shown before disambiguation.
pub const BASE_PARTS: usize = 2;

pub type TraitMap = BTreeMap<TraitKey, PropKey>;

/// One acquaintance by appearance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelEntry {
    /// Personal number, 1, 2, 3... gap-free.
    pub n: u32,
    pub parts: TraitMap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Track tokens (a tracker keeps identity across trait growth).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tracks: BTreeSet<u64>,
    pub last: u64,
}

/// A label as displayed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub n: u32,
    /// Parts that tell this person apart, in display order.
    pub parts: Vec<(TraitKey, PropKey)>,
    /// 1 + rivals with a smaller number still sharing the shown parts.
    pub ordinal: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The registry of one observer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelRegistry {
    pub owner: ActorId,
    pub entries: Vec<LabelEntry>,
    /// \[NEW\] (bug B11) Featureless sightings reuse a label seen within this many ticks.
    #[serde(default = "default_reuse")]
    pub reuse_ticks: u64,
}

fn default_reuse() -> u64 {
    3
}

impl LabelRegistry {
    pub fn new(owner: ActorId) -> LabelRegistry {
        LabelRegistry { owner, entries: Vec::new(), reuse_ticks: default_reuse() }
    }

    /// Registry using `PerceptionConfig::label_reuse_ticks` (bug B11 window).
    pub fn with_config(owner: ActorId, cfg: &crate::config::PerceptionConfig) -> LabelRegistry {
        LabelRegistry { owner, entries: Vec::new(), reuse_ticks: cfg.label_reuse_ticks }
    }

    fn entry(&self, n: u32) -> Option<&LabelEntry> {
        self.entries.iter().find(|e| e.n == n)
    }

    fn compatible(e: &LabelEntry, seen: &TraitMap) -> bool {
        seen.iter().all(|(k, v)| e.parts.get(k).is_none_or(|x| x == v))
    }

    /// s08 3.16 `find`.
    pub fn find(&self, seen: &TraitMap, track: Option<u64>, present: &[u32], tick: u64) -> Option<u32> {
        let cands: Vec<&LabelEntry> = self.entries.iter().filter(|e| !present.contains(&e.n)).collect();
        if let Some(t) = track {
            if let Some(e) = cands.iter().find(|e| e.tracks.contains(&t) && Self::compatible(e, seen)) {
                return Some(e.n);
            }
        }
        if seen.is_empty() {
            // B11: reuse the most recent unnamed featureless label seen within a few ticks
            return cands
                .iter()
                .filter(|e| e.parts.is_empty() && e.name.is_none() && tick.saturating_sub(e.last) <= self.reuse_ticks)
                .max_by(|a, b| a.last.cmp(&b.last).then(b.n.cmp(&a.n)))
                .map(|e| e.n);
        }
        cands
            .iter()
            .filter(|e| Self::compatible(e, seen))
            .map(|e| (seen.keys().filter(|k| e.parts.contains_key(*k)).count(), e))
            .filter(|(ov, _)| *ov > 0)
            .max_by(|(oa, a), (ob, b)| oa.cmp(ob).then(a.last.cmp(&b.last)).then(b.n.cmp(&a.n)))
            .map(|(_, e)| e.n)
    }

    /// Label for a sighting; `present` are the numbers already used this moment.
    pub fn label_for(&mut self, observer: ActorId, seen: &TraitMap, track: Option<u64>, present: &[u32], tick: u64) -> PResult<Label> {
        if observer != self.owner {
            return Err(PerceptionError::ForeignRegistry);
        }
        let n = match self.find(seen, track, present, tick) {
            Some(n) => n,
            None => {
                let n = self.entries.len() as u32 + 1;
                self.entries.push(LabelEntry { n, parts: TraitMap::new(), name: None, tracks: BTreeSet::new(), last: tick });
                n
            }
        };
        if let Some(e) = self.entries.iter_mut().find(|e| e.n == n) {
            for (k, v) in seen {
                e.parts.insert(k.clone(), v.clone());
            }
            e.last = tick;
            if let Some(t) = track {
                e.tracks.insert(t);
            }
        }
        self.display(n)
    }

    /// s08 3.16 `display_parts`.
    pub fn display(&self, n: u32) -> PResult<Label> {
        let e = self.entry(n).ok_or(PerceptionError::UnknownLabel(n))?;
        let order: Vec<&str> = LABEL_ORDER.iter().copied().filter(|k| e.parts.keys().any(|x| x.as_str() == *k)).collect();
        let get = |x: &LabelEntry, k: &str| x.parts.iter().find(|(kk, _)| kk.as_str() == k).map(|(_, v)| v.clone());
        let sex = |x: &LabelEntry| get(x, "sex");
        let mut shown: Vec<&str> = order.iter().copied().take(BASE_PARTS).collect();
        let same_shown = |r: &LabelEntry, shown: &[&str]| shown.iter().all(|k| get(r, k) == get(e, k));
        let mut rivals: Vec<&LabelEntry> = self.entries.iter().filter(|r| r.n != n && r.name.is_none() && sex(r) == sex(e) && same_shown(r, &shown)).collect();
        let mut rest = order.iter().copied().skip(BASE_PARTS).collect::<Vec<_>>().into_iter();
        while !rivals.is_empty() {
            let Some(k) = rest.find(|k| rivals.iter().any(|r| get(r, k) != get(e, k))) else { break };
            shown.push(k);
            rivals.retain(|r| same_shown(r, &shown));
        }
        let ordinal = 1 + rivals.iter().filter(|r| r.n < n).count() as u32;
        let parts = shown.iter().filter_map(|k| e.parts.iter().find(|(kk, _)| kk.as_str() == *k).map(|(a, b)| (a.clone(), b.clone()))).collect();
        Ok(Label { n, parts, ordinal, name: e.name.clone() })
    }

    /// The label keeps its number and gains the name.
    pub fn merge_name(&mut self, observer: ActorId, n: u32, name: impl Into<String>) -> PResult<()> {
        if observer != self.owner {
            return Err(PerceptionError::ForeignRegistry);
        }
        let e = self.entries.iter_mut().find(|e| e.n == n).ok_or(PerceptionError::UnknownLabel(n))?;
        e.name = Some(name.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    fn tm(pairs: &[(&str, &str)]) -> TraitMap {
        pairs.iter().map(|(k, v)| (TraitKey::new(*k).unwrap(), PropKey::new(*v).unwrap())).collect()
    }
    const ME: ActorId = ActorId::Person(PersonId(1));

    #[test]
    fn identical_axe_men() {
        let mut r = LabelRegistry::new(ME);
        let axe = tm(&[("height", "tall"), ("weapon", "axe")]);
        let a = r.label_for(ME, &axe, None, &[], 1).unwrap();
        let b = r.label_for(ME, &axe, None, &[a.n], 1).unwrap();
        assert_eq!((a.n, b.n, b.ordinal), (1, 2, 2));
        let later = r.label_for(ME, &axe, None, &[], 5).unwrap();
        assert_eq!(later.n, 1);
        let mut with_cloth = axe.clone();
        with_cloth.insert(TraitKey::new("clothing").unwrap(), PropKey::new("cloak").unwrap());
        let c = r.label_for(ME, &with_cloth, None, &[1], 6).unwrap();
        assert_eq!((c.n, c.ordinal), (2, 1));
        assert!(c.parts.iter().any(|(k, _)| k.as_str() == "clothing"));
    }

    #[test]
    fn tracks_names_and_owner() {
        let mut r = LabelRegistry::new(ME);
        let s = tm(&[("height", "short")]);
        let a = r.label_for(ME, &s, Some(77), &[], 1).unwrap();
        let grown = tm(&[("height", "short"), ("hair", "red")]);
        let _other = r.label_for(ME, &tm(&[("height", "short"), ("beard", "long")]), None, &[a.n], 1).unwrap();
        let b = r.label_for(ME, &grown, Some(77), &[], 2).unwrap();
        assert_eq!(b.n, a.n);
        r.merge_name(ME, a.n, "Bo").unwrap();
        assert_eq!(r.display(a.n).unwrap().name.as_deref(), Some("Bo"));
        assert_eq!(r.label_for(ActorId::Person(PersonId(2)), &s, None, &[], 3), Err(PerceptionError::ForeignRegistry));
    }

    #[test]
    fn featureless_sightings_do_not_inflate() {
        let mut r = LabelRegistry::new(ME);
        let a = r.label_for(ME, &TraitMap::new(), None, &[], 1).unwrap();
        let b = r.label_for(ME, &TraitMap::new(), None, &[], 2).unwrap();
        assert_eq!(a.n, b.n);
        let c = r.label_for(ME, &TraitMap::new(), None, &[], 20).unwrap();
        assert_ne!(c.n, a.n);
    }
}
