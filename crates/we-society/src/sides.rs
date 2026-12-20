//! Sides: visible signs and the own/enemy guess (s04b D.2). Misidentification is not a parameter: it
//! emerges from too few visible signs or from worn enemy signs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_contracts::keys::{SideId, SignKey};
use we_contracts::scales::{HearLevel, SideRelationKind, SightLevel, SignKind};
use we_contracts::social::{SideRelation, SideSpec};
use we_core::math;

/// Minimum angle of resolution of a normal eye, arcmin (Snellen 20/20).
pub const NORMAL_MAR_ARCMIN: f64 = 1.0;
/// A sign is recognised at 5 MAR: the height of a Snellen letter (Snellen 1862; ISO 8596).
pub const RECOGNIZE_MAR: f64 = 5.0;
/// Accent and foreign words are audible from this hearing level.
pub const SPEECH_HEARD: HearLevel = HearLevel::Voice;

/// Society sight steps, coarse to fine (s01 3.14).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SightStep {
    Silhouette,
    Figure,
    Detail,
    Face,
}

impl SightStep {
    /// Kinds of sign that can be made out at this step.
    pub fn kinds(self) -> &'static [SignKind] {
        match self {
            SightStep::Silhouette => &[],
            SightStep::Figure => &[SignKind::Banner, SignKind::Weapon, SignKind::Dress],
            SightStep::Detail | SightStep::Face => &[SignKind::Banner, SignKind::Weapon, SignKind::Dress, SignKind::Mark, SignKind::Hair],
        }
    }
    /// \[NEW\] (bug D-3) the one explicit mapping from perception's sight level. Perception orders
    /// Face below Detail; society's "detail" (marks, hair) is already readable at perception's Face.
    /// None and Motion show nothing and count as Silhouette.
    pub fn from_sight(level: SightLevel) -> SightStep {
        match level {
            SightLevel::None | SightLevel::Motion | SightLevel::Silhouette => SightStep::Silhouette,
            SightLevel::Figure => SightStep::Figure,
            SightLevel::Face => SightStep::Detail,
            SightLevel::Detail => SightStep::Face,
        }
    }
    /// \[NEW\] (bug D-2) the step a normal eye reaches at a distance for a person-sized target: the
    /// angular size of a 1.7 m figure, a 0.25 m face and 0.05 m detail against RECOGNIZE_MAR.
    pub fn from_distance(distance_m: f64, mar_arcmin: f64) -> SightStep {
        let ok = |size: f64| sign_angle_arcmin(size, distance_m) >= RECOGNIZE_MAR * mar_arcmin.max(1e-9);
        if ok(0.05) {
            SightStep::Face
        } else if ok(0.25) {
            SightStep::Detail
        } else if ok(1.7) {
            SightStep::Figure
        } else {
            SightStep::Silhouette
        }
    }
}

/// Stance of an observer toward somebody.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stance {
    Own,
    Enemy,
    Neutral,
    Unknown,
}

/// A guess with its evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideGuess {
    pub guess: Stance,
    /// Sorted.
    pub candidates: Vec<SideId>,
    /// Sorted.
    pub basis: Vec<SignKey>,
}

/// Bad sight input.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SidesError {
    #[error("minimum angle of resolution must be positive, got {0}")]
    BadMar(f64),
    #[error("relations repeat the pair {0:?} / {1:?}")]
    DuplicateRelation(SideId, SideId),
}

/// degrees(2 atan(size / 2d)) * 60; d <= 0 -> infinity.
pub fn sign_angle_arcmin(size_m: f64, distance_m: f64) -> f64 {
    if distance_m <= 0.0 {
        return f64::INFINITY;
    }
    math::to_deg(2.0 * math::atan(size_m / (2.0 * distance_m))) * 60.0
}

/// Signs visible at a distance: speech if heard >= Voice; others if their angle >= 5 MAR.
pub fn visible_signs(side: &SideSpec, distance_m: f64, mar_arcmin: f64, heard: Option<HearLevel>) -> Result<Vec<SignKey>, SidesError> {
    if !(mar_arcmin > 0.0) {
        return Err(SidesError::BadMar(mar_arcmin));
    }
    let hears = heard.is_some_and(|h| h >= SPEECH_HEARD);
    Ok(side
        .signs
        .iter()
        .filter(|s| if s.kind == SignKind::Speech { hears } else { sign_angle_arcmin(s.size_m, distance_m) >= RECOGNIZE_MAR * mar_arcmin })
        .map(|s| s.key.clone())
        .collect())
}

/// Signs visible at a sight step (fallback when perception gives no distance), then speech if heard.
pub fn visible_at_step(side: &SideSpec, step: SightStep, heard: Option<HearLevel>) -> Vec<SignKey> {
    let kinds = step.kinds();
    let mut out: Vec<SignKey> = side.signs.iter().filter(|s| kinds.contains(&s.kind)).map(|s| s.key.clone()).collect();
    if heard.is_some_and(|h| h >= SPEECH_HEARD) {
        out.extend(side.signs.iter().filter(|s| s.kind == SignKind::Speech).map(|s| s.key.clone()));
    }
    out
}

/// Own if a == b; else the kind of the first relation of the unordered pair; default Neutral.
pub fn relation(rel: &[SideRelation], a: SideId, b: SideId) -> Stance {
    if a == b {
        return Stance::Own;
    }
    match rel.iter().find(|r| (r.a == a && r.b == b) || (r.a == b && r.b == a)).map(|r| r.kind) {
        Some(SideRelationKind::Enemy) => Stance::Enemy,
        Some(SideRelationKind::Ally) => Stance::Own,
        Some(SideRelationKind::Neutral) | None => Stance::Neutral,
    }
}

/// \[NEW\] (bug D-4) reject duplicated or conflicting relations of one unordered pair.
pub fn validate_relations(rel: &[SideRelation]) -> Result<(), SidesError> {
    let mut seen = BTreeSet::new();
    for r in rel {
        let n = r.normalized();
        if !seen.insert((n.a, n.b)) {
            return Err(SidesError::DuplicateRelation(n.a, n.b));
        }
    }
    Ok(())
}

/// Guess whose side somebody is on from the signs seen.
pub fn guess_detail(observer: SideId, seen: &[SignKey], sides: &[SideSpec], rel: &[SideRelation]) -> SideGuess {
    let seen: BTreeSet<&SignKey> = seen.iter().collect();
    let score = |s: &SideSpec| s.signs.iter().filter(|x| seen.contains(&x.key)).map(|x| &x.key).collect::<BTreeSet<_>>().len();
    let best = sides.iter().map(score).max().unwrap_or(0);
    if best == 0 {
        return SideGuess { guess: Stance::Unknown, candidates: Vec::new(), basis: Vec::new() };
    }
    let cands: Vec<&SideSpec> = sides.iter().filter(|s| score(s) == best).collect();
    let mut candidates: Vec<SideId> = cands.iter().map(|s| s.id).collect();
    candidates.sort();
    candidates.dedup();
    let basis: BTreeSet<SignKey> = cands.iter().flat_map(|s| s.signs.iter().filter(|x| seen.contains(&x.key)).map(|x| x.key.clone())).collect();
    let classes: BTreeSet<Stance> = candidates.iter().map(|c| relation(rel, observer, *c)).collect();
    let guess = if classes.len() == 1 { classes.into_iter().next().unwrap_or(Stance::Unknown) } else { Stance::Unknown };
    SideGuess { guess, candidates, basis: basis.into_iter().collect() }
}

/// guess_detail folded to Own | Enemy | Unknown (Neutral -> Unknown).
pub fn side_guess(observer: SideId, seen: &[SignKey], sides: &[SideSpec], rel: &[SideRelation]) -> Stance {
    match guess_detail(observer, seen, sides, rel).guess {
        Stance::Neutral => Stance::Unknown,
        g => g,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_contracts::keys::ActionKey;
    use we_contracts::social::SideSign;

    fn sign(k: &str, kind: SignKind, size: f64) -> SideSign {
        SideSign { key: SignKey::new(k).unwrap(), kind, size_m: size }
    }
    fn k(s: &str) -> SignKey {
        SignKey::new(s).unwrap()
    }
    pub const WEST: SideId = SideId(1);
    pub const EAST: SideId = SideId(2);

    pub fn world() -> (Vec<SideSpec>, Vec<SideRelation>) {
        let task = ActionKey::new("hold").unwrap();
        let west = SideSpec { id: WEST, task: task.clone(), signs: vec![sign("red_armbands", SignKind::Dress, 0.1), sign("spear", SignKind::Weapon, 2.5), sign("speech:1", SignKind::Speech, 0.0)] };
        let east = SideSpec { id: EAST, task, signs: vec![sign("blue_shields", SignKind::Dress, 0.8), sign("spear", SignKind::Weapon, 2.5), sign("speech:2", SignKind::Speech, 0.0)] };
        (vec![west, east], vec![SideRelation { a: WEST, b: EAST, kind: SideRelationKind::Enemy }])
    }

    #[test]
    fn guesses() {
        let (sides, rel) = world();
        assert_eq!(side_guess(WEST, &[k("blue_shields")], &sides, &rel), Stance::Enemy);
        assert_eq!(side_guess(WEST, &[k("red_armbands")], &sides, &rel), Stance::Own);
        assert_eq!(side_guess(WEST, &[k("spear")], &sides, &rel), Stance::Unknown);
        assert_eq!(side_guess(WEST, &[], &sides, &rel), Stance::Unknown);
        assert_eq!(side_guess(WEST, &[k("red_armbands"), k("spear")], &sides, &rel), Stance::Own);
        let d = guess_detail(WEST, &[k("blue_shields")], &sides, &rel);
        assert_eq!(d.candidates, vec![EAST]);
        assert_eq!(d.basis, vec![k("blue_shields")]);
    }

    #[test]
    fn visibility() {
        let (sides, rel) = world();
        let east = &sides[1];
        let near = visible_signs(east, 20.0, 1.0, None).unwrap();
        assert!(near.contains(&k("blue_shields")));
        let far = visible_signs(east, 600.0, 1.0, None).unwrap();
        assert!(far.len() < near.len() && far.contains(&k("spear")));
        assert!(!visible_signs(east, 20.0, 1.0, Some(HearLevel::Noise)).unwrap().contains(&k("speech:2")));
        assert!(visible_signs(east, 20.0, 1.0, Some(HearLevel::Voice)).unwrap().contains(&k("speech:2")));
        assert!(visible_signs(east, 20.0, 0.0, None).is_err());
        assert!(visible_at_step(east, SightStep::Silhouette, None).is_empty());
        assert_eq!(visible_at_step(east, SightStep::Figure, None), vec![k("blue_shields"), k("spear")]);
        assert_eq!(relation(&rel, EAST, WEST), Stance::Enemy);
        assert_eq!(relation(&rel, WEST, SideId(9)), Stance::Neutral);
        assert_eq!(relation(&rel, SideId(9), WEST), Stance::Neutral);
        assert_eq!(sign_angle_arcmin(1.0, 0.0), f64::INFINITY);
        let mut dup = rel.clone();
        dup.push(SideRelation { a: EAST, b: WEST, kind: SideRelationKind::Ally });
        assert!(validate_relations(&dup).is_err() && validate_relations(&rel).is_ok());
    }

    #[test]
    fn steps_map() {
        assert_eq!(SightStep::from_sight(SightLevel::Motion), SightStep::Silhouette);
        assert_eq!(SightStep::from_sight(SightLevel::Figure), SightStep::Figure);
        assert!(SightStep::from_sight(SightLevel::Detail) >= SightStep::from_sight(SightLevel::Face));
        assert_eq!(SightStep::from_distance(2.0, 1.0), SightStep::Face);
        assert_eq!(SightStep::from_distance(100.0, 1.0), SightStep::Detail);
        assert_eq!(SightStep::from_distance(800.0, 1.0), SightStep::Figure);
        assert_eq!(SightStep::from_distance(5000.0, 1.0), SightStep::Silhouette);
    }
}
