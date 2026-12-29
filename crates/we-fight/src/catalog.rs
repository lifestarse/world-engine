//! The 24-move catalogue (s10 5.2): target kinds, phase, needs, sound, skill, duration key, cost tags.

use crate::codes::{keyed, CostTag, Sound};
use we_contracts::keys::{DurationKey, MoveKey};
use we_contracts::scales::{FightItemKind, FightPhase, SkillId, TargetKind};

keyed!(
/// The 24 moves of the catalogue.
MoveKind {
    Strike => "strike", Shove => "shove", Press => "press", Hold => "hold", Cover => "cover", Drag => "drag",
    Step => "step", Approach => "approach", Breach => "breach", Withdraw => "withdraw", Retreat => "retreat",
    Flee => "flee", Grab => "grab", Wrest => "wrest", Keep => "keep", Swim => "swim", Float => "float",
    Freeze => "freeze", Dive => "dive", Bandage => "bandage", Tourniquet => "tourniquet",
    Surrender => "surrender", Signal => "signal", Stand => "stand",
});

/// A move key from a catalogue literal (always valid).
pub fn mk(s: &str) -> MoveKey {
    MoveKey::new(s).expect("catalogue keys are valid move keys")
}

impl MoveKind {
    pub fn move_key(self) -> MoveKey {
        mk(self.key())
    }
    pub fn of(key: &MoveKey) -> Option<MoveKind> {
        MoveKind::from_key(key.as_str())
    }
    pub fn entry(self) -> &'static Entry {
        &CATALOG[self as usize]
    }
    /// Movement moves lost when the body is pushed this moment.
    pub fn is_movement(self) -> bool {
        matches!(
            self,
            MoveKind::Step
                | MoveKind::Withdraw
                | MoveKind::Breach
                | MoveKind::Swim
                | MoveKind::Flee
                | MoveKind::Approach
                | MoveKind::Retreat
        )
    }
    /// \[NEW\] Goes for somebody: a blow, hands laid on him or on what he holds, a step to get at him. While nobody does so
    /// the fight rests (`outcome::at_rest`).
    pub fn goes_for(self) -> bool {
        matches!(
            self,
            MoveKind::Strike
                | MoveKind::Shove
                | MoveKind::Press
                | MoveKind::Breach
                | MoveKind::Approach
                | MoveKind::Grab
                | MoveKind::Wrest
        )
    }
    /// \[NEW\] Who is held and does this does not struggle.
    pub fn keeps_quiet(self) -> bool {
        matches!(
            self,
            MoveKind::Hold | MoveKind::Freeze | MoveKind::Surrender | MoveKind::Signal
        )
    }
    /// Moves that hold on to a leaver this moment (s10 5.3 phase 9 'chasers_of').
    pub fn chases(self) -> bool {
        matches!(
            self,
            MoveKind::Approach
                | MoveKind::Strike
                | MoveKind::Shove
                | MoveKind::Press
                | MoveKind::Grab
                | MoveKind::Keep
                | MoveKind::Drag
        )
    }
}

/// What a move needs of the actor (s10 5.2 "needs" column).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct Needs {
    /// Target within weapon reach.
    pub reach: bool,
    /// Target within arm reach.
    pub adjacent: bool,
    /// Not prone (footing).
    pub footing: bool,
    pub upright: bool,
    /// Own side has a formation.
    pub formation: bool,
    /// Hands needed (free or holding the needed item).
    pub hands: u8,
    pub item: Option<FightItemKind>,
    /// The target place must have no other body in it.
    pub free_slot: bool,
    pub water: bool,
    pub can_swim: bool,
    pub prone: bool,
    /// Species can run.
    pub run: bool,
    /// Not held (retreat).
    pub not_held: bool,
}

/// One catalogue row.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub kind: MoveKind,
    pub targets: &'static [TargetKind],
    pub phase: FightPhase,
    pub needs: Needs,
    pub sound: Option<Sound>,
    pub skill: SkillId,
    /// Duration key for body timing ports.
    pub duration: Option<&'static str>,
    /// \[NEW\] Which cost tags each move carries (the Python listed the tags, the mapping is ours).
    pub costs: &'static [CostTag],
}

impl Entry {
    pub fn duration_key(&self) -> Option<DurationKey> {
        self.duration.and_then(|d| DurationKey::new(d).ok())
    }
    pub fn allows(&self, k: TargetKind) -> bool {
        self.targets.contains(&k)
    }
    /// The only target kind is None.
    pub fn untargeted(&self) -> bool {
        self.targets == [TargetKind::None]
    }
}

const N: Needs = Needs {
    reach: false,
    adjacent: false,
    footing: false,
    upright: false,
    formation: false,
    hands: 0,
    item: None,
    free_slot: false,
    water: false,
    can_swim: false,
    prone: false,
    run: false,
    not_held: false,
};

use FightPhase as Ph;
use TargetKind as T;

/// The catalogue in 'MoveKind' order.
pub static CATALOG: [Entry; 24] = [
    Entry {
        kind: MoveKind::Strike,
        targets: &[T::Enemy],
        phase: Ph::Strike,
        needs: Needs { reach: true, ..N },
        sound: Some(Sound::Blow),
        skill: SkillId::MELEE,
        duration: Some("strike"),
        costs: &[CostTag::OpensGuard],
    },
    Entry {
        kind: MoveKind::Shove,
        targets: &[T::Enemy],
        phase: Ph::Strike,
        needs: Needs {
            adjacent: true,
            footing: true,
            upright: true,
            ..N
        },
        sound: Some(Sound::Scuffle),
        skill: SkillId::WRESTLING,
        duration: Some("shove"),
        costs: &[CostTag::LosesBalance, CostTag::OpensGuard],
    },
    Entry {
        kind: MoveKind::Press,
        targets: &[T::Enemy],
        phase: Ph::Strike,
        needs: Needs {
            adjacent: true,
            footing: true,
            upright: true,
            formation: true,
            ..N
        },
        sound: Some(Sound::Scuffle),
        skill: SkillId::WRESTLING,
        duration: Some("shove"),
        costs: &[CostTag::TiedToRow, CostTag::LosesBalance],
    },
    Entry {
        kind: MoveKind::Hold,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: N,
        sound: None,
        skill: SkillId::PARRY,
        duration: Some("guard"),
        costs: &[CostTag::NoAttack],
    },
    Entry {
        kind: MoveKind::Cover,
        targets: &[T::AllyUp, T::AllyDown],
        phase: Ph::Guard,
        needs: Needs { upright: true, ..N },
        sound: None,
        skill: SkillId::DODGE,
        duration: Some("guard"),
        costs: &[CostTag::TakesBlows, CostTag::NoAttack],
    },
    Entry {
        kind: MoveKind::Drag,
        targets: &[T::AllyDown, T::AllyUp, T::Enemy],
        phase: Ph::Drag,
        needs: Needs {
            adjacent: true,
            hands: 1,
            upright: true,
            ..N
        },
        sound: Some(Sound::Drag),
        skill: SkillId::ATHLETICS,
        duration: Some("drag"),
        costs: &[CostTag::BackOpen, CostTag::HandsBusy],
    },
    Entry {
        kind: MoveKind::Step,
        targets: &[T::Place],
        phase: Ph::Step,
        needs: Needs {
            free_slot: true,
            ..N
        },
        sound: Some(Sound::Steps),
        skill: SkillId::ATHLETICS,
        duration: Some("step"),
        costs: &[CostTag::LeavesPlace],
    },
    Entry {
        kind: MoveKind::Approach,
        targets: &[T::Enemy],
        phase: Ph::Step,
        needs: Needs { upright: true, ..N },
        sound: Some(Sound::Steps),
        skill: SkillId::ATHLETICS,
        duration: Some("run"),
        costs: &[CostTag::LeavesPlace, CostTag::OpensGuard],
    },
    Entry {
        kind: MoveKind::Breach,
        targets: &[T::Place],
        phase: Ph::Breach,
        needs: Needs {
            free_slot: true,
            upright: true,
            ..N
        },
        sound: Some(Sound::Steps),
        skill: SkillId::ATHLETICS,
        duration: Some("run"),
        costs: &[CostTag::Surrounded, CostTag::LeavesLine],
    },
    Entry {
        kind: MoveKind::Withdraw,
        targets: &[T::Place],
        phase: Ph::Displace,
        needs: Needs {
            free_slot: true,
            ..N
        },
        sound: Some(Sound::Steps),
        skill: SkillId::ATHLETICS,
        duration: Some("step"),
        costs: &[CostTag::BackOpen, CostTag::LeavesPlace, CostTag::LeavesLine],
    },
    Entry {
        kind: MoveKind::Retreat,
        targets: &[T::Enemy],
        phase: Ph::Displace,
        needs: Needs {
            footing: true,
            upright: true,
            not_held: true,
            ..N
        },
        sound: Some(Sound::Steps),
        skill: SkillId::ATHLETICS,
        duration: Some("step"),
        costs: &[CostTag::LeavesPlace],
    },
    Entry {
        kind: MoveKind::Flee,
        targets: &[T::Place, T::None],
        phase: Ph::Displace,
        needs: Needs {
            upright: true,
            run: true,
            ..N
        },
        sound: Some(Sound::Running),
        skill: SkillId::ATHLETICS,
        duration: Some("run"),
        costs: &[CostTag::BackOpen, CostTag::Shame, CostTag::LeavesLine],
    },
    Entry {
        kind: MoveKind::Grab,
        targets: &[T::Enemy, T::Item, T::AllyDown],
        phase: Ph::Strike,
        needs: Needs {
            adjacent: true,
            hands: 1,
            ..N
        },
        sound: Some(Sound::Scuffle),
        skill: SkillId::WRESTLING,
        duration: Some("grab"),
        costs: &[CostTag::HandsBusy, CostTag::OpensGuard],
    },
    Entry {
        kind: MoveKind::Wrest,
        targets: &[T::Item],
        phase: Ph::Strike,
        needs: Needs {
            adjacent: true,
            hands: 1,
            ..N
        },
        sound: Some(Sound::Scuffle),
        skill: SkillId::WRESTLING,
        duration: Some("grab"),
        costs: &[CostTag::HandsBusy, CostTag::OpensGuard],
    },
    Entry {
        kind: MoveKind::Keep,
        targets: &[T::Enemy, T::Item, T::AllyDown],
        phase: Ph::Strike,
        needs: N,
        sound: None,
        skill: SkillId::WRESTLING,
        duration: Some("grab"),
        costs: &[CostTag::HandsBusy],
    },
    Entry {
        kind: MoveKind::Swim,
        targets: &[T::Place],
        phase: Ph::Step,
        needs: Needs {
            water: true,
            free_slot: true,
            can_swim: true,
            ..N
        },
        sound: Some(Sound::Splash),
        skill: SkillId::ATHLETICS,
        duration: Some("swim"),
        costs: &[CostTag::Tires],
    },
    Entry {
        kind: MoveKind::Float,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: Needs {
            water: true,
            can_swim: true,
            ..N
        },
        sound: Some(Sound::Splash),
        skill: SkillId::ATHLETICS,
        duration: Some("guard"),
        costs: &[CostTag::StaysOpen],
    },
    Entry {
        kind: MoveKind::Freeze,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: N,
        sound: None,
        skill: SkillId::STEALTH,
        duration: Some("guard"),
        costs: &[CostTag::StaysOpen, CostTag::NoAttack],
    },
    Entry {
        kind: MoveKind::Dive,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: Needs {
            water: true,
            can_swim: true,
            ..N
        },
        sound: Some(Sound::Splash),
        skill: SkillId::ATHLETICS,
        duration: Some("swim"),
        costs: &[CostTag::NoAir],
    },
    Entry {
        kind: MoveKind::Bandage,
        targets: &[T::AllyDown, T::AllyUp, T::None],
        phase: Ph::Drag,
        needs: Needs {
            adjacent: true,
            hands: 2,
            item: Some(FightItemKind::Bandage),
            ..N
        },
        sound: None,
        skill: SkillId::SURGERY,
        duration: Some("bandage"),
        costs: &[CostTag::HandsBusy, CostTag::BackOpen],
    },
    Entry {
        kind: MoveKind::Tourniquet,
        targets: &[T::AllyDown, T::AllyUp, T::None],
        phase: Ph::Drag,
        needs: Needs {
            adjacent: true,
            hands: 2,
            item: Some(FightItemKind::Tourniquet),
            ..N
        },
        sound: None,
        skill: SkillId::SURGERY,
        duration: Some("tourniquet"),
        costs: &[CostTag::HandsBusy, CostTag::BackOpen],
    },
    Entry {
        kind: MoveKind::Surrender,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: N,
        sound: Some(Sound::Call),
        skill: SkillId::COMPOSURE,
        duration: Some("signal"),
        costs: &[CostTag::Captive, CostTag::Shame],
    },
    Entry {
        kind: MoveKind::Signal,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: N,
        sound: Some(Sound::Call),
        skill: SkillId::COMPOSURE,
        duration: Some("signal"),
        costs: &[CostTag::GivesAway],
    },
    Entry {
        kind: MoveKind::Stand,
        targets: &[T::None],
        phase: Ph::Guard,
        needs: Needs { prone: true, ..N },
        sound: None,
        skill: SkillId::ATHLETICS,
        duration: Some("stand"),
        costs: &[CostTag::StaysOpen],
    },
];

/// Duration keys of the body timing ports (s10 5.2).
pub const DURATION_KEYS: [&str; 12] = [
    "strike",
    "shove",
    "guard",
    "step",
    "drag",
    "run",
    "grab",
    "swim",
    "bandage",
    "tourniquet",
    "signal",
    "stand",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_complete_and_ordered() {
        assert_eq!(MoveKind::ALL.len(), 24);
        for (i, k) in MoveKind::ALL.iter().enumerate() {
            assert_eq!(CATALOG[i].kind, *k, "row {i}");
            assert_eq!(MoveKind::of(&k.move_key()), Some(*k));
            if let Some(d) = CATALOG[i].duration {
                assert!(DURATION_KEYS.contains(&d), "{d}");
            }
        }
        assert_eq!(MoveKind::Cover.entry().phase, FightPhase::Guard);
        assert!(MoveKind::Approach.entry().allows(TargetKind::Enemy));
        assert!(MoveKind::Flee.entry().allows(TargetKind::None));
        assert!(MoveKind::Hold.entry().untargeted());
    }
}
