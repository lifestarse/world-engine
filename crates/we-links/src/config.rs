//! Link configuration (w2 5 "config parameters"): owner decisions become plain config with documented
//! defaults. A parameter without a default (None) turns its feature off with a gap, never a silent number.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One row of the substances table (w2 3.10 `body.substances`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Substance {
    /// A drink: ethanol grams per unit and whether it is a meal-like (fed) drink.
    Drink { ethanol_g: f64, fed: bool },
    /// A drug dose per unit.
    Drug { substance: String, dose_mg: f64 },
    /// An antidote that blocks a substance.
    Antidote { substance: String },
}

/// Ethanol grams of a drink: volume (ml) x ABV x 0.789 g/ml (CRC Handbook, ethanol density at 20 C).
pub fn ethanol_g(volume_ml: f64, abv: f64) -> f64 {
    volume_ml.max(0.0) * abv.clamp(0.0, 1.0) * 0.789
}

/// Configuration of all links.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkConfig {
    /// Crackle of a wood fire, dB at 1 m (w2 5: no default; None = no crackle + gap).
    pub crackle_db_1m: Option<f64>,
    /// Substances by item spec key (w2 3.10).
    pub substances: BTreeMap<String, Substance>,
    /// Meets credited to a known relation (w2 3.8: 10; familiarity 1 - exp(-10/3) ~ 0.96).
    pub meets_by_relation: f64,
    /// Lethality by severity 0..5: the fallback for an own wound the body physics cannot judge and the floor
    /// for a burn or a frostbite, which does not bleed (`body::worst_new_lethality`, w2 3.10 c and 3.11), and the weights of the expected lethality of an aimed
    /// weapon (`body::aimed_lethality`, w2 3.10 d).
    pub self_wound_lethality: [f64; 6],
    /// Forest sight path of the place, m (w2 3.7: beyond it only motion, beyond twice it nothing);
    /// None = open ground.
    pub sight_path_m: Option<f64>,
    /// \[NEW\] Fanning multiplies a campfire's power by (1 + fan_k) for the moment (w2 7.9: 0.3..0.5). // [unverified]
    pub fan_k: f64,
    /// \[NEW\] Sources above this power are quenched only like cells (w2 7.8), W. // [unverified]
    pub small_flame_w: f64,
    /// \[NEW\] COHb elimination half-life on air, s (Weaver 2009: about 5 h).
    pub cohb_half_life_s: f64,
    /// \[NEW\] Piloted ignition flux of items on the ground, kW/m2 (SFPE: wood 12.5).
    pub item_ignition_kw_m2: f64,
    /// \[NEW\] Lead time of hazard precursor percepts, min (w2 8 "hazard warning lead time"). // [unverified]
    pub hazard_lead_min: i64,
    /// \[NEW\] Drop duration, s (w2 7.13: MTM release + move, replaces the grab time). // [unverified]
    pub drop_s: f64,
    /// Draw durations, s, by slot (w2 3.12 timing.action_seconds) // [unverified]
    pub draw_s: BTreeMap<String, f64>,
    /// Sound loss through the walls of the scene room, dB (w2 3.8: from the building type of the
    /// place; None = the fallback `perception::WALL_LOSS_DB` with a gap).
    pub wall_loss_db: Option<f64>,
    /// Sound loss through the closed door of the scene room, dB (w2 3.8: from the door's building).
    pub door_loss_db: f64,
    /// Perception \[REG\] numbers of the scene glue (s08 8.6: attention capacity, carry moments, ...),
    /// loadable from TOML with the documented defaults; read by `attend::attend`. A default value is
    /// left out of the written config.
    #[serde(skip_serializing_if = "we_contracts::validate::is_default")]
    pub perception: we_perception::PerceptionConfig,
    /// Rumor \[REG\] numbers of the scene-end meeting (s08 8.6: weights, secret prefixes, ...);
    /// read by the knowledge link. Left out of the written config when default, like `perception`.
    #[serde(skip_serializing_if = "we_contracts::validate::is_default")]
    pub rumor: we_perception::RumorConfig,
    /// Check rules of the world (we-checks): the improved ones or the Python-parity ones
    /// (`EngineConfig.python_parity`). The host sets them when it opens a scene; read by the fear
    /// saves, the fight and the persuasion of a group address.
    #[serde(skip_serializing_if = "we_contracts::validate::is_default")]
    pub rules: we_checks::Rules,
}

impl Default for LinkConfig {
    fn default() -> Self {
        let draw_s: BTreeMap<String, f64> = [
            ("sheath".to_string(), 1.0), // [unverified]
            ("belt".to_string(), 1.5),   // [unverified]
            ("back".to_string(), 4.0),   // [unverified] shield from the back takes longer
            ("bag".to_string(), 5.0),    // [unverified]
        ]
        .into_iter()
        .collect();
        LinkConfig {
            crackle_db_1m: None,
            substances: BTreeMap::new(),
            meets_by_relation: 10.0,
            self_wound_lethality: [0.0, 0.05, 0.15, 0.35, 0.6, 0.9],
            sight_path_m: None,
            fan_k: 0.4,
            small_flame_w: 2_000.0,
            cohb_half_life_s: 5.0 * 3600.0,
            item_ignition_kw_m2: 12.5,
            hazard_lead_min: 60,
            drop_s: 0.8,
            draw_s,
            wall_loss_db: None,
            door_loss_db: crate::perception::DOOR_LOSS_DB,
            perception: we_perception::PerceptionConfig::default(),
            rumor: we_perception::RumorConfig::default(),
            rules: we_checks::Rules::default(),
        }
    }
}
