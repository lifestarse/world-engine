//! Configuration instead of the Python owner registry (s08 8.6). Every `[REG]` number of s08 is a field
//! here with the listed default. Defaults follow DECISIONS 11: the improved behaviour is on.

use serde::{Deserialize, Serialize};

/// Knowledge ledger constants (s08 2.2, base.py).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KnowledgeConfig {
    /// Exponent of power-law forgetting R = (1 + dt/S)^-BETA (base.py BETA 0.5).
    pub beta: f64,
    /// Stability of importance 0, standard years (about one week).
    pub s_min_years: f64,
    /// Stability of importance 1, standard years.
    pub s_max_years: f64,
    /// Default item count of a view.
    pub view_default: usize,
    /// Hard item cap of a view.
    pub view_max: usize,
    /// Char budget of a view (canonical JSON code points, card included).
    pub view_max_chars: usize,
    /// \[NEW\] (bug B18) A Seen record repeating the latest record of the fact (same value, confidence and
    /// importance) becomes a rehearsal of it instead of a new record.
    pub merge_seen_repeats: bool,
    /// \[NEW\] (bug B8) Evidence already believed with the same value is rehearsed, not re-learned.
    pub evidence_rehearse_known: bool,
    /// \[NEW\] (bug B7) Each visit to an evidence draws a fresh notice roll (cumulative search effort).
    pub evidence_roll_per_visit: bool,
    /// \[NEW\] (bug B13) Experiments update the stated confidence, not the decayed effective one.
    pub experiment_uses_stated: bool,
}

impl Default for KnowledgeConfig {
    fn default() -> Self {
        KnowledgeConfig {
            beta: 0.5,
            s_min_years: 0.02,
            s_max_years: 30.0,
            view_default: 40,
            view_max: 200,
            view_max_chars: 8000,
            merge_seen_repeats: true,
            evidence_rehearse_known: true,
            evidence_roll_per_visit: true,
            experiment_uses_stated: true,
        }
    }
}

/// Rumor passing at meetings (s08 2.2 RumorConfig, all `[REG]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RumorConfig {
    /// Items of the teller considered per meeting.
    pub candidates: usize,
    /// Facts passed at most per meeting.
    pub per_meeting: usize,
    pub w_close: f64,
    /// Weight of the item's rank in the teller's memory.
    pub w_importance: f64,
    pub w_novelty: f64,
    pub w_talk: f64,
    /// Chance that a passed value is distorted.
    pub distort: f64,
    /// Tellers kept in a provenance chain.
    pub chain_keep: usize,
    /// \[NEW\] (s08 8.5) Confidence factor per extra hop of the chain.
    pub hop_decay: f64,
    /// \[NEW\] (bug B3) Hearer importance = max(0.1, 0.5 imp_A + 0.5 salience_B); false = Python rank proxy.
    pub hearer_importance: bool,
    /// \[NEW\] (bug B13) Pass the stated confidence (decay applied once, at the hearer); false = effective.
    pub stated_confidence: bool,
    /// \[NEW\] (s08 8.4) Facts whose key has one of these prefixes are secret: they pass only when the
    /// hearer's trust in the teller is above `secret_trust`.
    pub secret_prefixes: Vec<String>,
    /// \[NEW\] (s08 8.4) Trust share needed to pass a secret.
    pub secret_trust: f64,
}

impl Default for RumorConfig {
    fn default() -> Self {
        RumorConfig {
            candidates: 8,
            per_meeting: 3,
            w_close: 0.3,
            w_importance: 0.3,
            w_novelty: 0.2,
            w_talk: 0.2,
            distort: 0.15,
            chain_keep: 3,
            hop_decay: 0.9,
            hearer_importance: true,
            stated_confidence: true,
            secret_prefixes: vec!["secret.".to_string()],
            secret_trust: 0.75,
        }
    }
}

/// Perception switches and `[REG]` numbers that are not physics (s08 3.9-3.18).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PerceptionConfig {
    /// \[NEW\] (s08 8.7) Rain and snow extinction and rain/wind noise from the environment.
    pub weather: bool,
    /// \[NEW\] (s08 8.7, bug B15) Plume smell is Clear when S * smell >= this ratio; None = never Clear
    /// (Python behaviour). \[REG placeholder\]
    pub smell_clear_ratio: Option<f64>,
    /// \[NEW\] (bug B10) Touch needs no solid barrier between the two.
    pub touch_needs_open_path: bool,
    /// Attention capacity, objects (Cowan 2001, Behav Brain Sci 24:87).
    pub attention_capacity: usize,
    /// Moments a missed percept is carried (CARRY_MOMENTS \[REG\]).
    pub carry_moments: u8,
    /// Hall's personal distance used as "near", m (Hall 1966).
    pub near_m: f64,
    /// \[NEW\] (bug B11) A featureless sighting reuses an unnamed featureless label seen within this many ticks.
    pub label_reuse_ticks: u64,
    /// \[NEW\] (s08 8.8) Skip sources outside every channel's reach before the per-channel work
    /// (`senses::core::candidates`). Never changes results; false runs the full pass.
    pub prefilter: bool,
}

impl Default for PerceptionConfig {
    fn default() -> Self {
        PerceptionConfig {
            weather: true,
            smell_clear_ratio: Some(10.0),
            touch_needs_open_path: true,
            attention_capacity: 4,
            carry_moments: 2,
            near_m: 1.22,
            label_reuse_ticks: 3,
            prefilter: true,
        }
    }
}
