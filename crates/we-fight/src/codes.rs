//! Closed enums of the fight: event codes, feelings, forced verbs, sounds and cost tags (s10 5.2, 6.3, 11).
//! Every enum has a stable snake_case key; event codes become 'CodeKey's on the wire.

use we_contracts::actions::CodeKey;
use we_contracts::scales::SoundKind;

macro_rules! keyed {
    ($(#[$m:meta])* $name:ident { $($v:ident => $k:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $k)] $v),+
        }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub const fn key(self) -> &'static str {
                match self { $($name::$v => $k),+ }
            }
            pub fn from_key(s: &str) -> Option<$name> {
                match s { $($k => Some($name::$v),)+ _ => None }
            }
        }
        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.key())
            }
        }
        impl we_core::rng::KeyPart for $name {
            fn absorb(&self, h: &mut we_core::rng::KeyHasher) {
                h.str(stringify!($name));
                h.str(self.key());
            }
        }
    };
}
pub(crate) use keyed;

keyed!(
/// Event codes of a fight moment (s10 6.3, closed enum).
Code {
    Chosen => "chosen", Forced => "forced", TargetFilled => "target_filled", TargetBad => "target_bad",
    NoOption => "no_option", Gap => "gap", Hit => "hit", Miss => "miss", Parried => "parried",
    Dodged => "dodged", OutOfReach => "out_of_reach", NoWeapon => "no_weapon", Wound => "wound",
    Covered => "covered", CoverTaken => "cover_taken", CoverFailed => "cover_failed", Holding => "holding",
    Pushed => "pushed", PushHeld => "push_held", Fell => "fell", IntoWater => "into_water",
    OffEdge => "off_edge", Dragged => "dragged", DragMoved => "drag_moved", DragFailed => "drag_failed",
    DragRedundant => "drag_redundant", DragAssist => "drag_assist", Grabbed => "grabbed",
    GrabFailed => "grab_failed", Released => "released", Wrested => "wrested", WrestFailed => "wrest_failed",
    Kept => "kept", KeptFailed => "kept_failed", Shock => "shock", Fainted => "fainted",
    Collapsed => "collapsed", Died => "died", Drowned => "drowned", Under => "under", Surfaced => "surfaced",
    Swept => "swept", Afloat => "afloat", Swam => "swam", Panic => "panic", Shaken => "shaken",
    Steady => "steady", Fled => "fled", Retreat => "retreat", FreeStrike => "free_strike", Breach => "breach",
    BreachBlocked => "breach_blocked", Step => "step", Approach => "approach", StepLost => "step_lost",
    Frozen => "frozen", Dived => "dived", Aided => "aided", AidFailed => "aid_failed",
    Surrendered => "surrendered", Captive => "captive", Signal => "signal", StoodUp => "stood_up",
    BeastAttack => "beast_attack",
    // [NEW] body-environment events surfaced in the fight.
    ColdShock => "cold_shock", HandsNumb => "hands_numb", BodyStrain => "body_strain",
    Aspirated => "aspirated", Woke => "woke",
    // [NEW] a holder compressing a captive's neck (asphyxia on land).
    Choked => "choked",
});

impl Code {
    /// The wire key ('CodeKey'). Every key of this enum matches the dotted grammar.
    pub fn code_key(self) -> CodeKey {
        // Every key of this enum is '[a-z_]+', which the dotted grammar accepts (tested below).
        CodeKey::new(self.key()).expect("fight codes are valid keys")
    }
}

keyed!(
/// The felt memory key of a forced move (s10 5.4; the Russian "own words" are dropped, s10 11).
Feeling {
    Blackout => "blackout", LegsGaveWay => "legs_gave_way", WaterTookMe => "water_took_me",
    HeldFast => "held_fast", LegsRan => "legs_ran", ShovedBack => "shoved_back", KnockedDown => "knocked_down",
});

keyed!(
    /// Verbs of forced moves (s10 2.8 ForcedVerb).
    ForcedVerb { Lie => "lie", Collapse => "collapse", Swept => "swept", Flee => "flee", Pushed => "pushed", Escape => "escape" });

impl ForcedVerb {
    pub fn move_key(self) -> we_contracts::keys::MoveKey {
        crate::catalog::mk(self.key())
    }
    /// Lie, Collapse and Swept replace any chosen move, Flee any but giving up and freezing; Pushed and Escape replace only movement and
    /// hand-busy moves (s10 5.3 phase 1).
    pub fn replaces(self, chosen: crate::catalog::MoveKind) -> bool {
        use crate::catalog::MoveKind as K;
        match self {
            ForcedVerb::Lie | ForcedVerb::Collapse | ForcedVerb::Swept => true,
            // Panic is also to cower and to give oneself up.
            ForcedVerb::Flee => !matches!(chosen, K::Surrender | K::Freeze),
            ForcedVerb::Pushed | ForcedVerb::Escape => matches!(
                chosen,
                K::Step
                    | K::Approach
                    | K::Withdraw
                    | K::Retreat
                    | K::Breach
                    | K::Swim
                    | K::Flee
                    | K::Cover
                    | K::Drag
            ),
        }
    }
    pub fn feeling(self) -> Feeling {
        match self {
            ForcedVerb::Lie => Feeling::Blackout,
            ForcedVerb::Collapse => Feeling::LegsGaveWay,
            ForcedVerb::Swept => Feeling::WaterTookMe,
            ForcedVerb::Escape => Feeling::HeldFast,
            ForcedVerb::Flee => Feeling::LegsRan,
            ForcedVerb::Pushed => Feeling::ShovedBack,
        }
    }
}

keyed!(
    /// Catalogue sound of a move (s10 5.2 "sound" column).
    Sound { Blow => "blow", Scuffle => "scuffle", Drag => "drag", Steps => "steps", Running => "running", Splash => "splash", Call => "call", Growl => "growl", Fall => "fall" });

impl Sound {
    /// The perception sound kind a listener gets.
    pub fn kind(self) -> SoundKind {
        match self {
            Sound::Blow | Sound::Fall => SoundKind::Crash,
            Sound::Scuffle | Sound::Drag => SoundKind::Struggle,
            Sound::Steps | Sound::Running => SoundKind::Footsteps,
            Sound::Splash => SoundKind::Water,
            Sound::Call => SoundKind::Cry,
            Sound::Growl => SoundKind::Animal,
        }
    }
}

keyed!(
/// Cost tags exposed to controllers (s10 5.2).
CostTag {
    OpensGuard => "opens_guard", LosesBalance => "loses_balance", TiedToRow => "tied_to_row",
    NoAttack => "no_attack", TakesBlows => "takes_blows", BackOpen => "back_open", HandsBusy => "hands_busy",
    LeavesPlace => "leaves_place", Surrounded => "surrounded", LeavesLine => "leaves_line", Shame => "shame",
    Tires => "tires", StaysOpen => "stays_open", NoAir => "no_air", Captive => "captive", GivesAway => "gives_away",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_valid_keys() {
        for c in Code::ALL {
            assert_eq!(c.code_key().as_str(), c.key());
            assert_eq!(Code::from_key(c.key()), Some(*c));
        }
        // 64 codes of s10 6.3 plus six [NEW] ones (cold_shock, hands_numb, body_strain, aspirated, woke, choked).
        assert_eq!(Code::ALL.len(), 70);
        for t in CostTag::ALL {
            assert_eq!(CostTag::from_key(t.key()), Some(*t));
        }
    }

    #[test]
    fn forced_replacement() {
        use crate::catalog::MoveKind as K;
        assert!(ForcedVerb::Lie.replaces(K::Strike));
        assert!(!ForcedVerb::Pushed.replaces(K::Strike));
        assert!(ForcedVerb::Pushed.replaces(K::Step));
        assert!(ForcedVerb::Escape.replaces(K::Drag));
    }
}
