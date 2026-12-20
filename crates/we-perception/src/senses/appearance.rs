//! Appearance visible at a sight level (s08 3.15, appearance.py) and visible traits (s08 3.16,
//! labels.py TRAIT_LEVEL). Typed features, no words.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::body::{visible_at, VisibleSign, ViewRange};
use we_contracts::keys::{PropKey, SpecKey, TraitKey};
use we_contracts::perception::WhatKey;
use we_contracts::scales::{Posture, SightLevel};

/// Gear visible below Face (BIG items): matched on the last segment of the spec key.
pub const BIG_GEAR: [&str; 12] = ["spear", "axe", "sword", "shield", "bow", "sack", "load", "person", "body", "log", "buckets", "child"];
/// Traits needing colour vision (dropped below 3 lx).
pub const NEEDS_COLOR: [&str; 3] = ["clothing_color", "hair", "eyes"];

/// Minimum sight level of a visible trait; unknown traits need Figure \[NEW default\].
pub fn trait_level(key: &str) -> SightLevel {
    match key {
        "height" | "build" => SightLevel::Silhouette,
        "species" | "sex" | "weapon" | "clothing" | "side" | "carry" | "clothing_color" => SightLevel::Figure,
        "hair" | "wound" | "age_look" | "beard" | "face_mark" => SightLevel::Face,
        "eyes" | "insignia" => SightLevel::Detail,
        _ => SightLevel::Figure,
    }
}

/// Traits distinguishable at a level (colour traits need light).
pub fn visible_traits(traits: &BTreeMap<TraitKey, PropKey>, level: SightLevel, color: bool) -> Vec<(TraitKey, PropKey)> {
    traits
        .iter()
        .filter(|(k, _)| level >= trait_level(k.as_str()) && (color || !NEEDS_COLOR.contains(&k.as_str())))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A typed feature of a seen body or thing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeenFeature {
    Moving,
    Posture(Posture),
    Sign(VisibleSign),
    Gear(SpecKey),
}

fn is_big(g: &SpecKey) -> bool {
    let last = g.as_str().rsplit(['.', ':', '-']).next().unwrap_or("");
    BIG_GEAR.contains(&last)
}

/// s08 3.15: what of a body state shows at a level. Motion shows only movement; from Silhouette the
/// posture (kneeling reads as sitting below Figure); signs by their own range (contracts
/// `VisibleSign::min_range`; face and eye marks need Face); gear from Figure, only big items below Face.
pub fn seen_state(signs: &[VisibleSign], posture: Option<Posture>, gear: &[SpecKey], moving: bool, level: SightLevel) -> Vec<SeenFeature> {
    let mut out = Vec::new();
    if level == SightLevel::None {
        return out;
    }
    if moving {
        out.push(SeenFeature::Moving);
    }
    if level == SightLevel::Motion {
        return out;
    }
    if let Some(p) = posture {
        let shown = if level < SightLevel::Figure && p == Posture::Kneel { Posture::Sit } else { p };
        out.push(SeenFeature::Posture(shown));
    }
    for s in visible_at(signs, ViewRange::of_sight(level)) {
        out.push(SeenFeature::Sign(s));
    }
    if level >= SightLevel::Figure {
        for g in gear {
            if level >= SightLevel::Face || is_big(g) {
                out.push(SeenFeature::Gear(g.clone()));
            }
        }
    }
    out
}

/// Stable descriptor key of a feature ("moving", "posture.sit", "sign.blood_on.chest", "gear.spear").
pub fn feature_key(f: &SeenFeature) -> Option<WhatKey> {
    let s = match f {
        SeenFeature::Moving => "moving".to_string(),
        SeenFeature::Posture(p) => format!("posture.{}", p.key()),
        SeenFeature::Sign(s) => format!("sign.{}", sign_key(s)),
        SeenFeature::Gear(g) => format!("gear.{}", g.as_str()),
    };
    WhatKey::new(s).ok()
}

/// Dotted key of a visible sign.
pub fn sign_key(s: &VisibleSign) -> String {
    match serde_json::to_value(s) {
        Ok(serde_json::Value::String(k)) => k,
        Ok(serde_json::Value::Object(m)) => m
            .into_iter()
            .next()
            .map(|(k, v)| match v {
                serde_json::Value::String(x) => format!("{k}.{x}"),
                _ => k,
            })
            .unwrap_or_default(),
        _ => "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::scales::ArenaPosture;
    use we_core::scale::BodyPart;

    #[test]
    fn levels_filter_features() {
        let signs = [VisibleSign::Posture(ArenaPosture::Kneel), VisibleSign::Blood, VisibleSign::BloodOn(BodyPart::Head)];
        let gear = [SpecKey::new("weapon.spear").unwrap(), SpecKey::new("knife").unwrap()];
        let m = seen_state(&signs, Some(Posture::Kneel), &gear, true, SightLevel::Motion);
        assert_eq!(m, vec![SeenFeature::Moving]);
        let s = seen_state(&signs, Some(Posture::Kneel), &gear, false, SightLevel::Silhouette);
        assert!(s.contains(&SeenFeature::Posture(Posture::Sit)));
        assert!(!s.iter().any(|f| matches!(f, SeenFeature::Gear(_))));
        let fig = seen_state(&signs, Some(Posture::Kneel), &gear, false, SightLevel::Figure);
        assert!(fig.contains(&SeenFeature::Gear(gear[0].clone())) && !fig.contains(&SeenFeature::Gear(gear[1].clone())));
        assert!(!fig.contains(&SeenFeature::Sign(VisibleSign::BloodOn(BodyPart::Head))));
        let face = seen_state(&signs, Some(Posture::Kneel), &gear, false, SightLevel::Face);
        assert!(face.contains(&SeenFeature::Sign(VisibleSign::BloodOn(BodyPart::Head))));
        assert!(face.contains(&SeenFeature::Gear(gear[1].clone())));
        assert_eq!(feature_key(&SeenFeature::Sign(VisibleSign::BloodOn(BodyPart::Chest))).unwrap().as_str(), "sign.blood_on.chest");
    }

    #[test]
    fn traits_by_level_and_colour() {
        let mut t = BTreeMap::new();
        t.insert(TraitKey::new("height").unwrap(), PropKey::new("tall").unwrap());
        t.insert(TraitKey::new("hair").unwrap(), PropKey::new("red").unwrap());
        t.insert(TraitKey::new("eyes").unwrap(), PropKey::new("blue").unwrap());
        assert_eq!(visible_traits(&t, SightLevel::Silhouette, true).len(), 1);
        assert_eq!(visible_traits(&t, SightLevel::Face, true).len(), 2);
        assert_eq!(visible_traits(&t, SightLevel::Detail, false).len(), 1);
    }
}
