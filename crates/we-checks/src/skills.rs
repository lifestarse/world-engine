//! The skill table (p6 3.7) and the open registry of extra skills (\[NEW\] p6 8.5).
//!
//! The 17 built-in skills are `SkillId` consts of we-core (ids 0..17). World content registers more with
//! the same schema; their ids continue from 17 in registration order.

use crate::actor::{Attr, Capacities};
use crate::error::CheckError;
use serde::{Deserialize, Serialize};
use we_core::error::{InvalidInput, InvalidReason};
use we_core::math;
use we_core::scale::SkillId;

/// Kind of a skill: decides which environment and condition modifiers apply.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillKind {
    Motor,
    Sense,
    Mental,
    Social,
}

/// How lying prone affects a motor skill (p6 3.8 condition table).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Posture {
    /// Needs standing: prone -15 and one disadvantage (melee, parry, dodge, athletics, climbing).
    Upright,
    /// Helped by lying low: prone +5 (stealth).
    Low,
    /// Not affected.
    #[default]
    Any,
}

/// "Best of" senses term (only attention among the built-ins).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BestOf {
    pub weight: f64,
    pub attrs: Vec<(Attr, f64)>,
}

/// One row of the skill table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDef {
    /// snake_case English name, unique in the registry.
    pub name: String,
    pub kind: SkillKind,
    /// Geometric weights of capacities.
    pub attrs: Vec<(Attr, f64)>,
    /// Hard gates: a capacity below the minimum makes the skill impossible.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub min: Vec<(Attr, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_of: Option<BestOf>,
    #[serde(default)]
    pub needs_tool: bool,
    /// Light modifier applies.
    #[serde(default)]
    pub light: bool,
    #[serde(default)]
    pub posture: Posture,
    /// Grabbed does not penalise it (wrestling).
    #[serde(default)]
    pub grab_exempt: bool,
}

impl SkillDef {
    fn row(
        name: &str,
        kind: SkillKind,
        attrs: &[(Attr, f64)],
        min: &[(Attr, f64)],
        needs_tool: bool,
        light: bool,
    ) -> SkillDef {
        SkillDef {
            name: name.to_string(),
            kind,
            attrs: attrs.to_vec(),
            min: min.to_vec(),
            best_of: None,
            needs_tool,
            light,
            posture: Posture::Any,
            grab_exempt: false,
        }
    }
    fn posture(mut self, p: Posture) -> SkillDef {
        self.posture = p;
        self
    }
    pub fn is_motor(&self) -> bool {
        self.kind == SkillKind::Motor
    }
    /// Weights finite and positive, minima finite and >= 0, name non-empty.
    pub fn validate(&self) -> Result<(), CheckError> {
        if self.name.is_empty() {
            return Err(InvalidInput::new("skill.name", InvalidReason::Empty).into());
        }
        let bad = |w: f64| !w.is_finite() || w < 0.0;
        if self.attrs.iter().any(|&(_, w)| bad(w)) || self.min.iter().any(|&(_, m)| bad(m)) {
            return Err(InvalidInput::new("skill.attrs", InvalidReason::NonFinite).into());
        }
        if let Some(b) = &self.best_of {
            if bad(b.weight) || b.attrs.is_empty() || b.attrs.iter().any(|&(_, w)| bad(w)) {
                return Err(InvalidInput::new("skill.best_of", InvalidReason::NonFinite).into());
            }
        }
        Ok(())
    }
}

/// Upper bound of skill capacity (p6 3.7).
pub const MAX_SKILL_CAPACITY: f64 = 1.15;

/// `skill_capacity` (p6 3.7): product of capacity^weight (0 if any used capacity is <= 0), times the
/// best-of sense term, capped at 1.15.
pub fn skill_capacity(def: &SkillDef, caps: &Capacities) -> f64 {
    let mut value = 1.0;
    for &(a, w) in &def.attrs {
        let v = caps.get(a);
        if v <= 0.0 {
            return 0.0;
        }
        value *= math::powf(v, w);
    }
    if let Some(b) = &def.best_of {
        let v = best_of_value(b, caps);
        if v <= 0.0 {
            return 0.0;
        }
        value *= math::powf(v, b.weight);
    }
    value.min(MAX_SKILL_CAPACITY)
}

/// max(caps[a] * f) of a best-of term.
pub fn best_of_value(b: &BestOf, caps: &Capacities) -> f64 {
    b.attrs.iter().map(|&(a, f)| caps.get(a) * f).fold(f64::NEG_INFINITY, f64::max)
}

/// The registry: built-ins at their const ids, then registered skills.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillRegistry {
    defs: Vec<SkillDef>,
}

impl Default for SkillRegistry {
    fn default() -> Self {
        SkillRegistry::standard()
    }
}

use Attr::*;
use SkillKind::*;

fn builtin_rows() -> Vec<SkillDef> {
    let mut attention = SkillDef::row("attention", Sense, &[(Cognition, 0.3)], &[], false, false);
    attention.best_of = Some(BestOf { weight: 0.7, attrs: vec![(Vision, 1.0), (Hearing, 0.6)] });
    let mut wrestling = SkillDef::row("wrestling", Motor, &[(Strength, 0.5), (Agility, 0.3), (Reaction, 0.2)], &[(Strength, 0.05)], false, false);
    wrestling.grab_exempt = true;
    vec![
        SkillDef::row("melee", Motor, &[(Strength, 0.3), (Agility, 0.35), (Reaction, 0.35)], &[(Strength, 0.08), (Agility, 0.15)], false, true)
            .posture(Posture::Upright),
        SkillDef::row("archery", Motor, &[(Strength, 0.35), (Fine, 0.3), (Agility, 0.15), (Vision, 0.2)], &[(Strength, 0.3), (Fine, 0.3)], true, true),
        SkillDef::row("firearms", Motor, &[(Fine, 0.4), (Agility, 0.2), (Reaction, 0.2), (Vision, 0.2)], &[(Strength, 0.12), (Fine, 0.3)], true, true),
        wrestling,
        SkillDef::row("dodge", Motor, &[(Agility, 0.5), (Reaction, 0.5)], &[(Agility, 0.15)], false, true).posture(Posture::Upright),
        SkillDef::row("parry", Motor, &[(Reaction, 0.5), (Agility, 0.3), (Strength, 0.2)], &[(Strength, 0.08), (Agility, 0.15)], false, true)
            .posture(Posture::Upright),
        SkillDef::row("stealth", Motor, &[(Agility, 0.8), (Cognition, 0.2)], &[(Agility, 0.2)], false, false).posture(Posture::Low),
        SkillDef::row("athletics", Motor, &[(Strength, 0.4), (Speed, 0.3), (Endurance, 0.3)], &[(Speed, 0.1)], false, false)
            .posture(Posture::Upright),
        SkillDef::row("climbing", Motor, &[(Strength, 0.5), (Agility, 0.5)], &[(Strength, 0.2), (Agility, 0.2)], false, false)
            .posture(Posture::Upright),
        SkillDef::row("lockpicking", Motor, &[(Fine, 0.8), (Cognition, 0.2)], &[(Fine, 0.5)], true, true),
        SkillDef::row("surgery", Motor, &[(Fine, 0.6), (Cognition, 0.3), (Vision, 0.1)], &[(Fine, 0.6), (Cognition, 0.6)], true, true),
        SkillDef::row("craft", Motor, &[(Fine, 0.6), (Strength, 0.2), (Cognition, 0.2)], &[(Fine, 0.3)], false, true),
        attention,
        SkillDef::row("insight", Mental, &[(Cognition, 0.8), (Hearing, 0.2)], &[(Cognition, 0.3)], false, false),
        SkillDef::row("deception", Social, &[(Speech, 0.5), (Cognition, 0.5)], &[(Speech, 0.3), (Cognition, 0.3)], false, false),
        SkillDef::row("persuasion", Social, &[(Speech, 0.5), (Cognition, 0.5)], &[(Speech, 0.3), (Cognition, 0.3)], false, false),
        SkillDef::row("composure", Mental, &[(Cognition, 1.0)], &[], false, false),
    ]
}

/// \[NEW\] p6 8.5: the standard extra skills, registered after the built-ins in this order (ids 17..).
/// Weights and gates are engineering guesses in the style of the built-in table. // [unverified]
fn standard_extras() -> Vec<SkillDef> {
    let mut tracking = SkillDef::row("tracking", Sense, &[(Cognition, 0.5)], &[(Cognition, 0.2)], false, true);
    tracking.best_of = Some(BestOf { weight: 0.5, attrs: vec![(Vision, 1.0), (Hearing, 0.3)] });
    vec![
        SkillDef::row("swimming", Motor, &[(Strength, 0.3), (Endurance, 0.4), (Agility, 0.3)], &[(Strength, 0.1), (Endurance, 0.1)], false, false),
        SkillDef::row("riding", Motor, &[(Agility, 0.5), (Strength, 0.2), (Reaction, 0.3)], &[(Agility, 0.2)], false, false)
            .posture(Posture::Upright),
        SkillDef::row("sailing", Motor, &[(Strength, 0.3), (Agility, 0.3), (Cognition, 0.4)], &[(Strength, 0.1), (Cognition, 0.3)], false, true),
        SkillDef::row("cooking", Motor, &[(Fine, 0.5), (Cognition, 0.5)], &[(Fine, 0.2)], true, true),
        SkillDef::row("medicine", Mental, &[(Cognition, 0.7), (Fine, 0.2), (Vision, 0.1)], &[(Cognition, 0.4)], false, true),
        tracking,
        SkillDef::row("animal_handling", Social, &[(Speech, 0.3), (Cognition, 0.4), (Agility, 0.3)], &[(Cognition, 0.2)], false, false),
        SkillDef::row("singing", Social, &[(Speech, 1.0)], &[(Speech, 0.3)], false, false),
        SkillDef::row("writing", Mental, &[(Fine, 0.4), (Cognition, 0.6)], &[(Fine, 0.3), (Cognition, 0.4)], true, true),
        SkillDef::row("trading", Social, &[(Speech, 0.4), (Cognition, 0.6)], &[(Speech, 0.3), (Cognition, 0.3)], false, false),
        SkillDef::row("farming", Motor, &[(Strength, 0.4), (Endurance, 0.4), (Cognition, 0.2)], &[(Strength, 0.1)], true, false),
    ]
}

impl SkillRegistry {
    /// Only the 17 built-in skills.
    pub fn builtin() -> SkillRegistry {
        SkillRegistry { defs: builtin_rows() }
    }
    /// \[NEW\] Built-ins plus the standard extras (swimming, riding, sailing, cooking, medicine, tracking,
    /// animal_handling, singing, writing, trading, farming).
    pub fn standard() -> SkillRegistry {
        let mut r = SkillRegistry::builtin();
        r.defs.extend(standard_extras());
        r
    }
    /// Register a skill; its id is the next free one. Names must be unique.
    pub fn register(&mut self, def: SkillDef) -> Result<SkillId, CheckError> {
        def.validate()?;
        if self.by_name(&def.name).is_some() {
            return Err(CheckError::DuplicateSkill(def.name));
        }
        let id = u16::try_from(self.defs.len())
            .map_err(|_| CheckError::Invalid(InvalidInput::new("skill registry", InvalidReason::Other("full"))))?;
        self.defs.push(def);
        Ok(SkillId(id))
    }
    pub fn get(&self, id: SkillId) -> Result<&SkillDef, CheckError> {
        self.defs.get(usize::from(id.0)).ok_or(CheckError::UnknownSkill(id))
    }
    pub fn by_name(&self, name: &str) -> Option<SkillId> {
        self.defs.iter().position(|d| d.name == name).map(|i| SkillId(i as u16))
    }
    pub fn len(&self) -> usize {
        self.defs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
    /// All (id, def) in id order.
    pub fn iter(&self) -> impl Iterator<Item = (SkillId, &SkillDef)> {
        self.defs.iter().enumerate().map(|(i, d)| (SkillId(i as u16), d))
    }
    /// Load extra skills from a JSON array of `SkillDef` and register them in order.
    pub fn load_json(&mut self, text: &str) -> Result<Vec<SkillId>, CheckError> {
        let defs: Vec<SkillDef> = serde_json::from_str(text).map_err(|e| CheckError::Catalog(e.to_string()))?;
        defs.into_iter().map(|d| self.register(d)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{capacities, tests::adult};

    #[test]
    fn builtins_match_core_ids() {
        let r = SkillRegistry::builtin();
        assert_eq!(r.len(), usize::from(SkillId::BUILTIN));
        for (id, d) in r.iter() {
            assert_eq!(id.builtin_name(), Some(d.name.as_str()));
            d.validate().unwrap();
        }
        let s = SkillRegistry::standard();
        assert_eq!(s.by_name("swimming"), Some(SkillId(17)));
        assert!(s.get(SkillId(200)).is_err());
    }

    #[test]
    fn register_and_load() {
        let mut r = SkillRegistry::standard();
        let n = r.len() as u16;
        let def = SkillDef { name: "knitting".into(), ..r.get(SkillId::CRAFT).unwrap().clone() };
        assert_eq!(r.register(def.clone()).unwrap(), SkillId(n));
        assert_eq!(r.register(def), Err(CheckError::DuplicateSkill("knitting".into())));
        let json = r#"[{"name":"juggling","kind":"motor","attrs":[["agility",0.5],["reaction",0.5]],"light":true}]"#;
        assert_eq!(r.load_json(json).unwrap(), vec![SkillId(n + 1)]);
        assert!(r.load_json("[{}]").is_err());
        let bad = SkillDef { name: "x".into(), attrs: vec![(Attr::Fine, f64::NAN)], ..r.get(SkillId::CRAFT).unwrap().clone() };
        assert!(r.register(bad).is_err());
    }

    #[test]
    fn capacity_of_adult_melee() {
        // p6 3.10 worked example: adult 30, melee -> cap .9976.
        let r = SkillRegistry::builtin();
        let cap = skill_capacity(r.get(SkillId::MELEE).unwrap(), &capacities(&adult(1)));
        assert!((cap - 0.9976).abs() < 5e-5, "{cap}");
    }
}
