//! Consciousness, fight sheets and drowning flags (w3 3.15, `stage_faint` / `stage_fight_sync`).
//!
//! One owner per fact: the world body owns blood, wounds and consciousness; the fight owns the
//! prone / grabbed / fainted conditions and the positions. After a fight packet the faint rows
//! reach the body (`body_faint`); after every body tick the fight sheets are rebuilt from the
//! bodies, keeping the fight's own conditions, and the under / drowned / fainted flags follow the
//! body.
use std::collections::{BTreeMap, BTreeSet};
use we_body::types::{DeathCause, LocCause};
use we_contracts::fight::SheetCondition;
use we_contracts::keys::ConditionKey;
use we_contracts::scales::{FightStatus, Posture};
use we_fight::ops::cond;
/// Sheet conditions of the fight faint and of an unconscious body (the fight's `able` reads both).
pub use we_fight::ops::cond::{FAINTED, UNCONSCIOUS};

/// Fight rows that put a conscious body out (a failed shock save, a choke, the body port).
pub const FAINT_CODES: [&str; 2] = ["fainted", "collapsed"];
/// Fight rows that may end the faint the fight gave: a passed shock save, and the body port's
/// `woke` once a choked-out body has breathed long enough after the release.
pub const WAKE_CODES: [&str; 2] = ["shock", "woke"];
/// Conditions the fight owns, kept from the old sheet (`fight_ports.FIGHT_CONDS`). A body-port
/// death is the fight's `FightStatus::Dead`, and the body-environment state rides on
/// `ActorSheet.body`, so neither needs a condition here.
pub const FIGHT_CONDS: [&str; 3] = [cond::PRONE, cond::GRABBED, cond::FAINTED];
/// Unconscious seconds a fight faint starts with (`FAINT_ON_S`: unconscious, not yet counting).
pub const FAINT_ON_S: f64 = we_body::body::FIGHT_FAINT_ON_S;
/// Postures a fainting body falls from.
pub const LIE_FROM: [Posture; 3] = [Posture::Stand, Posture::Kneel, Posture::Sit];

/// What a fight row does to the body.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FaintAct {
    /// Unconscious (from shock; from asphyxia when a choke did it, `body_faint`), posture to lying.
    Faint,
    /// The fight's faint ends.
    Wake,
}

/// The rule of `body_faint` for one row: `fainted` / `collapsed` on a conscious body faints it;
/// `shock` / `woke` whose ops cleared the fainted condition wakes a body out from a faint the
/// fight may end with that row (`fight_cause`: shock, or asphyxia for `woke`). Any other cause,
/// e.g. drowning, is left alone.
pub fn faint_act(
    code: &str,
    conscious: bool,
    fight_cause: bool,
    cleared_fainted: bool,
) -> Option<FaintAct> {
    if FAINT_CODES.contains(&code) && conscious {
        Some(FaintAct::Faint)
    } else if WAKE_CODES.contains(&code) && cleared_fainted && fight_cause {
        Some(FaintAct::Wake)
    } else {
        None
    }
}

/// Posture of a fainting body.
pub fn faint_posture(p: Posture) -> Posture {
    if LIE_FROM.contains(&p) {
        Posture::LieDown
    } else {
        p
    }
}

/// The body drowned (`_drowned`): dead by drowning, or the final death reported in water with no
/// other cause. Deaths by blood loss, wounds or asphyxia are not drowning.
pub fn drowned(alive: bool, cause: Option<DeathCause>, final_: bool, in_water: bool) -> bool {
    if !alive && cause == Some(DeathCause::Drowning) {
        return true;
    }
    final_ && in_water && matches!(cause, None | Some(DeathCause::Drowning))
}

/// The flags of one fighter after a body tick.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Flags {
    /// Head under water by the world body, buoyancy and holds included (cleared on land).
    pub under: bool,
    /// Set when drowned; never cleared.
    pub drowned: bool,
    /// Some(false) = clear (conscious), Some(true) = set (alive, out from shock), None = keep.
    pub fainted: Option<bool>,
}

/// Flags of a fighter's body (`sync_fight_sheets` status part).
pub fn flags(
    alive: bool,
    loc: Option<LocCause>,
    in_water: bool,
    head_under: bool,
    drowned: bool,
) -> Flags {
    let conscious = alive && loc.is_none();
    Flags {
        under: in_water && head_under,
        drowned,
        fainted: if conscious {
            Some(false)
        } else if alive && loc == Some(LocCause::Shock) {
            Some(true)
        } else {
            None
        },
    }
}

/// Applies the flags to the fighter's status set and sheet conditions. The faint is kept on both:
/// the fight's rules and its body port (`PlaceEnv.statuses`) read `FightStatus::Fainted`.
pub fn apply_flags(
    status: &mut BTreeSet<FightStatus>,
    conds: &mut BTreeMap<ConditionKey, SheetCondition>,
    f: Flags,
) {
    if f.under {
        status.insert(FightStatus::Under);
    } else {
        status.remove(&FightStatus::Under);
    }
    if f.drowned {
        status.insert(FightStatus::Drowned);
    }
    match (f.fainted, ConditionKey::new(FAINTED)) {
        (Some(true), Ok(k)) => {
            status.insert(FightStatus::Fainted);
            conds.entry(k).or_insert(SheetCondition {
                level: 1,
                until_s: None,
            });
        }
        (Some(false), _) => {
            status.remove(&FightStatus::Fainted);
            conds.retain(|k, _| k.as_str() != FAINTED);
        }
        _ => {}
    }
}

/// Sheet conditions of a body: those of its check sheet, plus `unconscious` when out.
pub fn body_conditions(
    sheet: &we_checks::actor::Actor,
    unconscious: bool,
) -> BTreeMap<ConditionKey, SheetCondition> {
    let mut out = BTreeMap::new();
    for (c, s) in &sheet.conditions {
        let name = match serde_json::to_value(c) {
            Ok(serde_json::Value::String(s)) => s,
            _ => continue,
        };
        if let Ok(k) = ConditionKey::new(name) {
            out.insert(
                k,
                SheetCondition {
                    level: s.level,
                    until_s: s.until_s,
                },
            );
        }
    }
    if unconscious {
        if let Ok(k) = ConditionKey::new(UNCONSCIOUS) {
            out.insert(
                k,
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
        }
    }
    out
}

/// Conditions of the new sheet: the body's, plus the fight's own of the old sheet (the fight
/// owns prone / grabbed / fainted: the body's copy of them never overrides the fight).
pub fn merge_conditions(
    fresh: BTreeMap<ConditionKey, SheetCondition>,
    old: &BTreeMap<ConditionKey, SheetCondition>,
) -> BTreeMap<ConditionKey, SheetCondition> {
    let mut out = fresh;
    out.retain(|k, _| !FIGHT_CONDS.contains(&k.as_str()));
    for (k, v) in old {
        if FIGHT_CONDS.contains(&k.as_str()) {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> ConditionKey {
        ConditionKey::new(s).unwrap()
    }
    fn c() -> SheetCondition {
        SheetCondition {
            level: 1,
            until_s: None,
        }
    }

    #[test]
    fn faint_rows_reach_the_body() {
        assert_eq!(
            faint_act("fainted", true, false, false),
            Some(FaintAct::Faint)
        );
        assert_eq!(
            faint_act("collapsed", true, false, false),
            Some(FaintAct::Faint)
        );
        assert_eq!(faint_act("fainted", false, false, false), None);
        assert_eq!(faint_act("shock", false, true, true), Some(FaintAct::Wake));
        // A body out for another cause is left untouched.
        assert_eq!(faint_act("shock", false, false, true), None);
        assert_eq!(faint_act("shock", false, true, false), None);
        // A choked-out body the fight brings to wakes in the world too, by the same rule.
        assert_eq!(faint_act("woke", false, true, true), Some(FaintAct::Wake));
        assert_eq!(faint_act("woke", false, false, true), None);
        assert_eq!(faint_act("woke", false, true, false), None);
        assert_eq!(faint_posture(Posture::Kneel), Posture::LieDown);
        assert_eq!(faint_posture(Posture::Swim), Posture::Swim);
    }

    #[test]
    fn drowning_is_only_drowning() {
        // Final deaths by blood loss, wounds or asphyxia are not drowned.
        for d in [
            DeathCause::BloodLoss,
            DeathCause::Wound,
            DeathCause::Asphyxia,
        ] {
            assert!(!drowned(false, Some(d), true, true));
        }
        assert!(drowned(false, Some(DeathCause::Drowning), true, false));
        assert!(drowned(false, None, true, true));
        // No cause and not in water: not drowned.
        assert!(!drowned(true, None, false, false));
        // Alive, fainted from drowning: not drowned.
        assert!(!drowned(true, None, false, true));
    }

    #[test]
    fn flags_on_land_clear_under_and_keep_drowned() {
        let mut status: BTreeSet<FightStatus> = [FightStatus::Under, FightStatus::Drowned].into();
        let mut conds = BTreeMap::new();
        apply_flags(
            &mut status,
            &mut conds,
            flags(false, None, false, false, false),
        );
        assert_eq!(status, [FightStatus::Drowned].into());
        // Out from shock: fainted set; awake: cleared; out from drowning: kept as is.
        apply_flags(
            &mut status,
            &mut conds,
            flags(true, Some(LocCause::Shock), false, false, false),
        );
        assert!(conds.contains_key(&k(FAINTED)) && status.contains(&FightStatus::Fainted));
        apply_flags(
            &mut status,
            &mut conds,
            flags(true, Some(LocCause::Drowning), true, true, false),
        );
        assert!(conds.contains_key(&k(FAINTED)) && status.contains(&FightStatus::Under));
        // Choked out (an asphyxia faint): the fight's faint stands until the body is awake.
        apply_flags(
            &mut status,
            &mut conds,
            flags(true, Some(LocCause::Asphyxia), false, false, false),
        );
        assert!(conds.contains_key(&k(FAINTED)) && status.contains(&FightStatus::Fainted));
        apply_flags(
            &mut status,
            &mut conds,
            flags(true, None, true, false, false),
        );
        assert!(!conds.contains_key(&k(FAINTED)) && !status.contains(&FightStatus::Under));
        assert!(
            !status.contains(&FightStatus::Fainted),
            "an awake body is not Fainted for the fight or its body port"
        );
    }

    #[test]
    fn merge_keeps_fight_conditions_only() {
        let fresh: BTreeMap<_, _> = [(k("poisoned"), c()), (k("fainted"), c())].into();
        let old: BTreeMap<_, _> =
            [(k("prone"), c()), (k("grabbed"), c()), (k("blinded"), c())].into();
        let m = merge_conditions(fresh, &old);
        let keys: Vec<&str> = m.keys().map(|k| k.as_str()).collect();
        assert_eq!(keys, vec!["grabbed", "poisoned", "prone"]);
    }
}
