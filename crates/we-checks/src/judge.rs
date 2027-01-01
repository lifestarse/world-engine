//! The judge: the skill registry plus the rule switches, the receiver of every resolution method.
//!
//! ARCHITECTURE.md 12 #19 asks behavioural changes to sit behind flags; DECISIONS 11 makes the improved
//! behaviour the default. `Rules::default()` is the improved engine; `Rules::python_parity()` reproduces
//! the Python mechanics (still on the new dice, so not bit-compatible).

use crate::skills::SkillRegistry;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Rule switches. Every field defaults to the improved behaviour.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Rules {
    /// \[NEW\] p6 8.7: wounds give a pain modifier to every check (reduced by composure).
    pub pain: bool,
    /// \[NEW\] p6 8.7: continuous fatigue gives a modifier to motor skills.
    pub fatigue: bool,
    /// Fix p6 7.1: blunt severity is capped at 4 except on the head, where 5 needs ratio >= 4 and a vital roll.
    pub blunt_cap: bool,
    /// Fix p6 7.2: missile defence timing and modifier use the impact speed and the mean flight speed.
    pub missile_impact_timing: bool,
    /// Fix p6 7.7: a listener resists persuasion with insight level times insight capacity, not the raw level.
    pub insight_capacity_resist: bool,
    /// \[NEW\] p6 7.14: `cold_state` rewarms toward 37 C and refills the shivering reserve when heat
    /// production exceeds loss.
    pub rewarming: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            pain: true,
            fatigue: true,
            blunt_cap: true,
            missile_impact_timing: true,
            insight_capacity_resist: true,
            rewarming: true,
        }
    }
}

impl Rules {
    /// The Python mechanics (no inventions, no fixes).
    pub fn python_parity() -> Rules {
        Rules {
            pain: false,
            fatigue: false,
            blunt_cap: false,
            missile_impact_timing: false,
            insight_capacity_resist: false,
            rewarming: false,
        }
    }
}

/// Skill registry plus rules. Every check, contest, attack, save and persuasion is a method of it.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Judge {
    pub skills: SkillRegistry,
    #[serde(default)]
    pub rules: Rules,
}

impl Judge {
    pub fn new(skills: SkillRegistry, rules: Rules) -> Judge {
        Judge { skills, rules }
    }
    /// Standard registry, improved rules.
    pub fn standard() -> Judge {
        Judge::default()
    }
    /// \[NEW\] `standard`, built once: for who only asks.
    pub fn shared() -> &'static Judge {
        static JUDGE: OnceLock<Judge> = OnceLock::new();
        JUDGE.get_or_init(Judge::standard)
    }
    /// Built-in registry, Python rules.
    pub fn python_parity() -> Judge {
        Judge {
            skills: SkillRegistry::builtin(),
            rules: Rules::python_parity(),
        }
    }
}
