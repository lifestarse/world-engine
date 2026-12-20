//! Capacity-limited attention with carry-over (s08 3.13, attention.py).

use crate::config::PerceptionConfig;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::perception::{Percept, PerceptSource, WhatKey};
use we_contracts::scales::{Channel, PerceptFlag};

/// Objects held at once (Cowan 2001, Behav Brain Sci 24:87; Pylyshyn & Storm 1988, Spatial Vision 3:179).
pub const ATTENTION_CAPACITY: usize = 4;
/// Bonus of a source that waited \[REG\].
pub const CARRY_BONUS: f64 = 0.5;

/// Class rank of a flag \[REG; only the qualitative order is from Ohman, Flykt & Esteves 2001; Abrams &
/// Christ 2003; Moray 1959\].
pub fn flag_rank(f: PerceptFlag) -> f64 {
    match f {
        PerceptFlag::Threat => 6.0,
        PerceptFlag::Focus => 5.0,
        PerceptFlag::Moving => 4.0,
        PerceptFlag::Addressed | PerceptFlag::Named => 3.0,
        PerceptFlag::Familiar => 2.0,
        PerceptFlag::New => 1.0,
        PerceptFlag::Woke | PerceptFlag::Stale => 0.0,
    }
}

/// Number of levels of a channel's ladder.
pub fn ladder_len(c: Channel) -> usize {
    match c {
        Channel::Sight => 6,
        Channel::Hearing => 4,
        Channel::Smell => 3,
        Channel::Touch | Channel::Vibration => 2,
    }
}

/// Level score 0..1 of a percept.
pub fn level_score(p: &Percept) -> f64 {
    p.level.rank() as f64 / (ladder_len(p.channel()) - 1) as f64
}

/// What the observer attends to this moment.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Focus {
    pub sources: BTreeSet<PerceptSource>,
    pub what: BTreeSet<WhatKey>,
}

/// A noticed percept. `stale` (bug B12 \[NEW\]) marks a carried percept of a source no longer perceived:
/// delayed noticing, not a current sighting. The percept itself carries `PerceptFlag::Stale` too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Noticed {
    pub percept: Percept,
    pub stale: bool,
}

/// Result of a selection: noticed percepts and what to carry to the next moment.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Selection {
    pub noticed: Vec<Noticed>,
    pub missed: Vec<(Percept, u8)>,
}

/// s08 3.13 `select`.
pub fn select_attention(percepts: &[Percept], focus: &Focus, carry: &[(Percept, u8)], familiar: &BTreeSet<PerceptSource>, my_name: Option<&str>, cfg: &PerceptionConfig) -> Selection {
    let mut waited: BTreeMap<PerceptSource, u8> = BTreeMap::new();
    for (p, age) in carry {
        if *age <= cfg.carry_moments {
            let e = waited.entry(p.src).or_insert(0);
            *e = (*e).max(*age);
        }
    }
    let mut groups: BTreeMap<PerceptSource, (Vec<Percept>, bool)> = BTreeMap::new();
    for p in percepts {
        groups.entry(p.src).or_insert_with(|| (Vec::new(), false)).0.push(p.clone());
    }
    for (p, age) in carry {
        if *age <= cfg.carry_moments && !groups.contains_key(&p.src) {
            groups.insert(p.src, (vec![p.clone()], true));
        }
    }
    let name_key = my_name.map(|n| format!("name.{n}"));
    let mut ranked: Vec<(f64, f64, f64, PerceptSource)> = Vec::new();
    for (src, (ps, _)) in groups.iter_mut() {
        let mut flags: BTreeSet<PerceptFlag> = ps.iter().flat_map(|p| p.flags.iter().copied()).collect();
        if focus.sources.contains(src) || ps.iter().any(|p| p.what.iter().any(|w| focus.what.contains(w))) {
            flags.insert(PerceptFlag::Focus);
        }
        if let Some(nk) = &name_key {
            if ps.iter().any(|p| p.what.iter().any(|w| w.as_str() == nk)) {
                flags.insert(PerceptFlag::Named);
            }
        }
        if familiar.contains(src) {
            flags.insert(PerceptFlag::Familiar);
        } else if !flags.contains(&PerceptFlag::Familiar) {
            flags.insert(PerceptFlag::New);
        }
        let fl: Vec<PerceptFlag> = flags.iter().copied().collect();
        for p in ps.iter_mut() {
            for f in &fl {
                if !p.flags.contains(f) {
                    p.flags.push(*f);
                }
            }
            p.flags.sort();
        }
        let cls = fl.iter().map(|f| flag_rank(*f)).fold(0.0, f64::max) + if waited.contains_key(src) { CARRY_BONUS } else { 0.0 };
        let top = ps.iter().map(|p| (level_score(p), p.strength)).fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, b| if b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)).is_gt() { b } else { a });
        ranked.push((cls, top.0, top.1, *src));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)).then(b.2.total_cmp(&a.2)).then(a.3.cmp(&b.3)));
    let mut sel = Selection::default();
    let mut used = 0usize;
    for (_, _, _, src) in ranked {
        let Some((ps, stale)) = groups.remove(&src) else { continue };
        let always = ps.iter().any(|p| p.channel() == Channel::Touch);
        if always || used < cfg.attention_capacity {
            if !always {
                used += 1;
            }
            sel.noticed.extend(ps.into_iter().map(|mut percept| {
                if stale && !percept.flags.contains(&PerceptFlag::Stale) {
                    percept.flags.push(PerceptFlag::Stale);
                    percept.flags.sort();
                }
                Noticed { percept, stale }
            }));
        } else {
            let w = waited.get(&src).copied().unwrap_or(0);
            sel.missed.extend(ps.into_iter().map(|p| (p, w.saturating_add(1))));
        }
    }
    sel
}
