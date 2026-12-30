//! Closed vocabularies of life (s03 2.8): names for what the tree of kinds ([`super::tree`]) grew.
//!
//! The Python model keyed everything by Russian display strings (s03 7.13); here every vocabulary
//! is an enum with a derived order.

use serde::{Deserialize, Serialize};
/// The sex system, the senses and the signals are contract scales: the species record and its profile share one type.
pub use we_contracts::scales::{Sense, SexSystem, Signal};

macro_rules! vocab {
    ($(#[$m:meta])* $name:ident { $($v:ident),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($v),+ }
        impl $name {
            /// Every value in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$v),+];
        }
    };
}

vocab!(
    /// Where a species lives.
    Habitat {
        Land,
        Air,
        Water,
        Burrow
    }
);
vocab!(
    /// Social form.
    Social {
        Solitary,
        Families,
        Packs,
        Clans,
        Communes,
        Cities,
        Castes,
        Colonies,
    }
);
vocab!(
    /// Reproduction mode.
    ReproMode {
        LiveBirth,
        Budding,
        Eggs,
        Spawn,
    }
);
vocab!(
    /// Diet.
    Diet {
        Omnivore,
        Herbivore,
        Frugivore,
        RootEater,
        Scavenger,
        Insectivore,
        Predator,
        Planktivore,
    }
);
vocab!(
    /// What a body is called.
    BodyPlan {
        Upright,
        Squat,
        Armored,
        ManyLegged,
        Burrower,
        Furred,
        Flyer,
        Cephalopod,
        Fishlike,
        Cetacean,
    }
);
vocab!(
    /// Light of the host star. Binary and WhiteDwarf are never produced by the current planet model.
    StarLight {
        YellowDwarf,
        OrangeDwarf,
        RedDwarf,
        BlueStar,
        Binary,
        WhiteDwarf
    }
);
vocab!(
    /// Hard limits of a species.
    Limit {
        NoFireUnderwater,
        VentsOnly,
        ThinAir,
        NoGrip,
        NoFineWork,
        NearlyImmobile,
        TightTunnels
    }
);
vocab!(
    /// Capabilities gated by the body (s03 3.34).
    Capability {
        Fire,
        Write,
        Fly,
        Swim,
        Dig,
        Run,
        Machines
    }
);
vocab!(
    /// Growth phase; stage index 3 (elder) is not a phase.
    Phase {
        Immature,
        Adolescent,
        Adult
    }
);
vocab!(
    /// Body cover.
    Cover {
        Skin,
        ShortFur,
        ThickHide,
        BonyPlates,
        ChitinCarapace,
        Chitin,
        SegmentedCarapace,
        DenseFur,
        BareSkin,
        ThickFur,
        Feathers,
        LeatheryMembrane,
        SoftSkin,
        Scales,
        SmoothSkin,
        Blubber,
    }
);
/// Limbs of a body by what they are for.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct Limbs {
    /// Free to grip.
    pub arms: u8,
    pub legs: u8,
    pub wings: u8,
    pub fins: u8,
}
vocab!(
    /// Names of life stages.
    StageName {
        Child,
        Teen,
        Cub,
        Juvenile,
        Adult,
        Elder,
        Larva,
        Pupa,
        Fry,
        Chick,
        Fledgling,
        Paralarva,
    }
);
vocab!(
    /// Names of sexes.
    SexName {
        Female,
        Male,
        Third,
        Fourth,
        Hermaphrodite,
        Unisex,
        EarlyForm,
        LateForm,
        SwarmBody,
        ColonyBody
    }
);
vocab!(
    /// The medium a body is in (s03 3.35).
    Medium { Air, Water }
);

impl Phase {
    pub fn index(self) -> usize {
        self as usize
    }
}

impl StageName {
    /// Dormant stages are immobile and can do nothing (the pupa).
    pub fn is_dormant(self) -> bool {
        self == StageName::Pupa
    }
}

impl Social {
    /// (typical group size, war factor).
    pub fn group_war(self) -> (i32, f64) {
        match self {
            Social::Solitary => (3, 0.6),
            Social::Families => (4, 0.8),
            Social::Packs => (6, 1.2),
            Social::Clans => (6, 1.4),
            Social::Communes => (7, 1.0),
            Social::Cities => (8, 1.0),
            Social::Castes => (9, 1.3),
            Social::Colonies => (10, 0.7),
        }
    }
    /// Plague multiplier: crowded forms suffer more.
    pub fn plague(self) -> f64 {
        if matches!(self, Social::Colonies | Social::Castes) {
            1.3
        } else {
            1.0
        }
    }
}

impl ReproMode {
    /// Offspring survival factor.
    pub fn survival(self) -> f64 {
        match self {
            ReproMode::LiveBirth => 1.0,
            ReproMode::Budding => 1.05,
            ReproMode::Eggs => 0.9,
            ReproMode::Spawn => 0.72,
        }
    }
}

/// The sexes of a sex system, in the species' order.
pub fn sexes_of(system: SexSystem) -> &'static [SexName] {
    match system {
        SexSystem::Two => &[SexName::Female, SexName::Male],
        SexSystem::Hermaphrodite => &[SexName::Hermaphrodite],
        SexSystem::Unisex => &[SexName::Unisex],
        SexSystem::Three => &[SexName::Female, SexName::Male, SexName::Third],
        SexSystem::Four => &[
            SexName::Female,
            SexName::Male,
            SexName::Third,
            SexName::Fourth,
        ],
        SexSystem::Sequential => &[SexName::EarlyForm, SexName::LateForm],
        SexSystem::Swarm => &[SexName::SwarmBody],
        SexSystem::Colony => &[SexName::ColonyBody],
    }
}

impl StarLight {
    /// Usable light of the star for eyes and leaves (STAR_LIGHT).
    pub fn light(self) -> f64 {
        match self {
            StarLight::YellowDwarf => 1.0,
            StarLight::OrangeDwarf => 0.95,
            StarLight::RedDwarf => 0.7,
            StarLight::Binary => 0.8,
            StarLight::WhiteDwarf => 0.5,
            StarLight::BlueStar => 0.4,
        }
    }
}

/// Adolescence starts at TEEN * adult age.
pub const TEEN: f64 = 0.6;
/// Tech cap without fire: cold-working native copper only.
pub const NO_FIRE_CAP: u8 = 1;
/// Tech rung of machines.
pub const MACHINE_TECH: u8 = 7;
/// Air thinner than this feeds no fire, bar.
pub const THIN_AIR_BAR: f64 = 0.3;
/// A planet with less sea than this has too little water for who lives in it.
pub const WET: f64 = 0.25;
/// Sea fraction of an ocean world (same limit as WorldType::Ocean).
pub const OCEAN_WORLD: f64 = 0.92;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_ordered() {
        assert_eq!(BodyPlan::ALL.len(), 10);
        assert_eq!(sexes_of(SexSystem::Four).len(), 4);
        assert_eq!(Signal::EchoSignal.sense(), Sense::Echolocation);
        assert!(StageName::Pupa.is_dormant() && !StageName::Cub.is_dormant());
        assert_eq!(
            serde_json::to_string(&BodyPlan::ManyLegged).unwrap(),
            "\"many_legged\""
        );
    }
}
