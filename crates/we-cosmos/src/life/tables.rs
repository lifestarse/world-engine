//! Closed vocabularies of life and the body-plan table (s03 2.8, 3.29).
//!
//! The Python model keyed everything by Russian display strings (s03 7.13); here every vocabulary
//! is an enum with a derived order, and the 13-row plan table is embedded data.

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
        Swarm
    }
);
vocab!(
    /// Reproduction mode.
    ReproMode {
        LiveBirth,
        Budding,
        Eggs,
        Spawn,
        Spores
    }
);
vocab!(
    /// Diet.
    Diet {
        Omnivore,
        Gatherer,
        Herbivore,
        Frugivore,
        RootEater,
        FungusFarmer,
        Scavenger,
        Insectivore,
        Predator,
        Planktivore,
        FilterFeeder,
        Photosynth
    }
);
vocab!(
    /// Body plan (row of the plan table).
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
        Polyp,
        Plantlike,
        Swarm
    }
);
vocab!(
    /// Air of a planet as biology sees it. ToxicLowlands is never produced by the current planet model.
    Air {
        Thin,
        Dense,
        Dry,
        Normal,
        ToxicLowlands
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
        HornCarapace,
        Chitin,
        SegmentedCarapace,
        DenseFur,
        BareSkin,
        ThickFur,
        FurWithFat,
        Feathers,
        LeatheryMembrane,
        SoftSkin,
        ChromatophoreSkin,
        Scales,
        SmoothSkin,
        Blubber,
        CalcareousSkeleton,
        SoftTissue,
        Bark,
        WaxyCuticle,
        SmallBodyChitin
    }
);
vocab!(
    /// Limb layout (descriptive; one per plan).
    LimbLayout {
        TwoArmsTwoLegs,
        FourLegsTwoShortArms,
        TwoClawsSixLegs,
        GraspingLegsManySupportLegs,
        DiggingPaws,
        TwoStrongArmsTwoLegs,
        WingsGraspingFeet,
        EightTentacles,
        FinsGraspingBarbels,
        FlippersMobileLips,
        TentacleCrowns,
        FlexibleTendrils,
        ManySmallBodies
    }
);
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
        Planula,
        YoungColony,
        MatureColony,
        OldColony,
        Seedling,
        Shoot,
        MaturePlant,
        OldPlant,
        SwarmGerm,
        YoungSwarm,
        MatureSwarm,
        OldSwarm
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
            Social::Swarm => (5, 0.9),
        }
    }
    /// Plague multiplier: crowded forms suffer more.
    pub fn plague(self) -> f64 {
        if matches!(self, Social::Colonies | Social::Swarm | Social::Castes) {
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
            ReproMode::Spores => 0.62,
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

impl Diet {
    /// Food factor of the diet.
    pub fn food(self) -> f64 {
        match self {
            Diet::Omnivore | Diet::FungusFarmer => 1.1,
            Diet::Gatherer | Diet::Planktivore | Diet::Photosynth => 1.0,
            Diet::Herbivore => 1.05,
            Diet::Frugivore | Diet::RootEater => 0.95,
            Diet::Scavenger | Diet::Insectivore => 0.85,
            Diet::Predator => 0.7,
            Diet::FilterFeeder => 0.9,
        }
    }
    /// Diets that depend on the planet's water and greenery (PLANT_FOOD).
    pub fn is_plant_food(self) -> bool {
        matches!(
            self,
            Diet::Gatherer | Diet::Herbivore | Diet::Frugivore | Diet::RootEater
        )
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
/// BioCard.water of an ocean world.
pub const OCEAN: f64 = 0.8;
/// Below this sea fraction the air is dry and plant food is scarce.
pub const DRY: f64 = 0.15;
/// Least water for aquatic plans and for spawn.
pub const WET: f64 = 0.25;
/// Sea fraction of an ocean world (same limit as WorldType::Ocean).
pub const OCEAN_WORLD: f64 = 0.92;

/// One row of the plan table.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRow {
    pub plan: BodyPlan,
    pub habitat: Habitat,
    /// Gravity range, g.
    pub gravity: (f64, f64),
    /// Planet mean temperature range, C.
    pub temp_c: (f64, f64),
    pub grip: f64,
    pub cap: u8,
    pub speed: f64,
    /// Adult mass range at 1 g, kg.
    pub mass_kg: (f64, f64),
    pub life: f64,
    pub hands: u8,
    pub senses: &'static [(Sense, f64)],
    pub signals: &'static [Signal],
    pub social: &'static [Social],
    pub repro: &'static [(ReproMode, u32)],
    pub sexes: &'static [SexSystem],
    pub diets: &'static [Diet],
    pub covers: &'static [Cover],
    pub limbs: LimbLayout,
    pub stages: [StageName; 4],
    /// Needs Dense or Normal air.
    pub thick_air: bool,
    /// Least BioCard.water of an aquatic plan.
    pub deep: f64,
    /// Needs star light >= 0.7.
    pub bright: bool,
}

impl PlanRow {
    pub fn is_aquatic(&self) -> bool {
        self.habitat == Habitat::Water
    }
    /// The mind exists only in the whole; a single body is not sapient (COLLECTIVE_PLANS).
    pub fn is_collective(&self) -> bool {
        matches!(self.plan, BodyPlan::Swarm | BodyPlan::Polyp)
    }
}

use BodyPlan as P;
use Cover as C;
use Diet as D;
use ReproMode as R;
use Sense as Se;
use SexSystem as X;
use Signal as Si;
use Social as So;
use StageName as St;

const YOUNG: [St; 4] = [St::Cub, St::Juvenile, St::Adult, St::Elder];
const LARVA: [St; 4] = [St::Larva, St::Pupa, St::Adult, St::Elder];

/// The 13 body plans (s03 3.29), in table order.
pub static PLANS: [PlanRow; 13] = [
    PlanRow {
        plan: P::Upright,
        habitat: Habitat::Land,
        gravity: (0.5, 1.35),
        temp_c: (-15.0, 40.0),
        grip: 1.0,
        cap: 16,
        speed: 2.0,
        mass_kg: (35.0, 110.0),
        life: 1.0,
        hands: 2,
        senses: &[(Se::Sight, 12.0), (Se::Hearing, 8.0), (Se::Smell, 2.0)],
        signals: &[Si::Speech, Si::Gesture, Si::Whistle],
        social: &[So::Communes, So::Clans, So::Cities],
        repro: &[(R::LiveBirth, 1), (R::Eggs, 2)],
        sexes: &[X::Two, X::Two, X::Three],
        diets: &[D::Omnivore, D::Gatherer],
        covers: &[C::Skin, C::ShortFur],
        limbs: LimbLayout::TwoArmsTwoLegs,
        stages: YOUNG,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Squat,
        habitat: Habitat::Land,
        gravity: (1.1, 1.75),
        temp_c: (-25.0, 45.0),
        grip: 0.85,
        cap: 16,
        speed: 1.2,
        mass_kg: (80.0, 380.0),
        life: 1.1,
        hands: 2,
        senses: &[(Se::Sight, 8.0), (Se::Hearing, 9.0), (Se::Smell, 5.0)],
        signals: &[Si::Speech, Si::VibrationSignal],
        social: &[So::Clans, So::Communes, So::Cities],
        repro: &[(R::LiveBirth, 1), (R::Eggs, 3)],
        sexes: &[X::Two, X::Three, X::Sequential],
        diets: &[D::Omnivore, D::Herbivore],
        covers: &[C::ThickHide, C::BonyPlates],
        limbs: LimbLayout::FourLegsTwoShortArms,
        stages: YOUNG,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Armored,
        habitat: Habitat::Land,
        gravity: (0.8, 1.75),
        temp_c: (-10.0, 60.0),
        grip: 0.6,
        cap: 12,
        speed: 1.0,
        mass_kg: (20.0, 200.0),
        life: 1.6,
        hands: 2,
        senses: &[(Se::Sight, 7.0), (Se::Smell, 6.0), (Se::Vibration, 7.0)],
        signals: &[Si::VibrationSignal, Si::Scent, Si::Gesture],
        social: &[So::Families, So::Clans, So::Communes],
        repro: &[(R::Eggs, 12), (R::Spawn, 40)],
        sexes: &[X::Two, X::Sequential, X::Hermaphrodite],
        diets: &[D::Scavenger, D::Omnivore],
        covers: &[C::ChitinCarapace, C::HornCarapace],
        limbs: LimbLayout::TwoClawsSixLegs,
        stages: LARVA,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::ManyLegged,
        habitat: Habitat::Land,
        gravity: (0.45, 1.4),
        temp_c: (0.0, 60.0),
        grip: 0.7,
        cap: 14,
        speed: 2.5,
        mass_kg: (1.0, 40.0),
        life: 0.5,
        hands: 4,
        senses: &[(Se::Sight, 6.0), (Se::Smell, 8.0), (Se::Vibration, 8.0)],
        signals: &[Si::Scent, Si::VibrationSignal],
        social: &[So::Castes, So::Colonies, So::Families],
        repro: &[(R::Eggs, 30), (R::Eggs, 12)],
        sexes: &[X::Two, X::Three, X::Unisex],
        diets: &[D::Scavenger, D::Predator, D::FungusFarmer],
        covers: &[C::Chitin, C::SegmentedCarapace],
        limbs: LimbLayout::GraspingLegsManySupportLegs,
        stages: LARVA,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Burrower,
        habitat: Habitat::Burrow,
        gravity: (0.6, 1.75),
        temp_c: (-35.0, 60.0),
        grip: 0.55,
        cap: 9,
        speed: 1.0,
        mass_kg: (5.0, 60.0),
        life: 0.9,
        hands: 2,
        senses: &[(Se::Hearing, 7.0), (Se::Smell, 9.0), (Se::Vibration, 10.0)],
        signals: &[Si::VibrationSignal, Si::Scent, Si::Whistle],
        social: &[So::Families, So::Clans, So::Colonies],
        repro: &[(R::LiveBirth, 3), (R::Eggs, 6)],
        sexes: &[X::Two, X::Unisex, X::Four],
        diets: &[D::RootEater, D::FungusFarmer, D::Insectivore],
        covers: &[C::DenseFur, C::BareSkin],
        limbs: LimbLayout::DiggingPaws,
        stages: YOUNG,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Furred,
        habitat: Habitat::Land,
        gravity: (0.6, 1.4),
        temp_c: (-35.0, 8.0),
        grip: 0.9,
        cap: 16,
        speed: 1.7,
        mass_kg: (60.0, 220.0),
        life: 1.1,
        hands: 2,
        senses: &[(Se::Sight, 10.0), (Se::Hearing, 8.0), (Se::Smell, 7.0)],
        signals: &[Si::Speech, Si::Gesture],
        social: &[So::Families, So::Clans, So::Communes],
        repro: &[(R::LiveBirth, 1), (R::LiveBirth, 2)],
        sexes: &[X::Two, X::Three],
        diets: &[D::Predator, D::Omnivore],
        covers: &[C::ThickFur, C::FurWithFat],
        limbs: LimbLayout::TwoStrongArmsTwoLegs,
        stages: YOUNG,
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Flyer,
        habitat: Habitat::Air,
        gravity: (0.45, 0.95),
        temp_c: (-10.0, 45.0),
        grip: 0.4,
        cap: 8,
        speed: 5.0,
        mass_kg: (1.0, 25.0),
        life: 0.8,
        hands: 2,
        senses: &[(Se::Sight, 16.0), (Se::Hearing, 9.0)],
        signals: &[Si::Whistle, Si::Gesture, Si::Speech],
        social: &[So::Packs, So::Families, So::Communes],
        repro: &[(R::Eggs, 2), (R::Eggs, 4)],
        sexes: &[X::Two, X::Sequential, X::Three],
        diets: &[D::Insectivore, D::Frugivore, D::Predator],
        covers: &[C::Feathers, C::LeatheryMembrane],
        limbs: LimbLayout::WingsGraspingFeet,
        stages: [St::Chick, St::Fledgling, St::Adult, St::Elder],
        thick_air: true,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Cephalopod,
        habitat: Habitat::Water,
        gravity: (0.45, 1.75),
        temp_c: (-5.0, 38.0),
        grip: 0.95,
        cap: 16,
        speed: 3.0,
        mass_kg: (5.0, 120.0),
        life: 0.35,
        hands: 6,
        senses: &[(Se::Sight, 11.0), (Se::Smell, 6.0), (Se::Vibration, 7.0)],
        signals: &[Si::SkinPattern, Si::Gesture],
        social: &[So::Solitary, So::Families, So::Communes],
        repro: &[(R::Spawn, 200), (R::Eggs, 40)],
        sexes: &[X::Two, X::Sequential],
        diets: &[D::Predator, D::Scavenger],
        covers: &[C::SoftSkin, C::ChromatophoreSkin],
        limbs: LimbLayout::EightTentacles,
        stages: [St::Paralarva, St::Juvenile, St::Adult, St::Elder],
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Fishlike,
        habitat: Habitat::Water,
        gravity: (0.45, 1.75),
        temp_c: (-5.0, 40.0),
        grip: 0.3,
        cap: 16,
        speed: 4.0,
        mass_kg: (10.0, 300.0),
        life: 0.8,
        hands: 2,
        senses: &[
            (Se::Sight, 8.0),
            (Se::Hearing, 8.0),
            (Se::Smell, 7.0),
            (Se::Vibration, 8.0),
        ],
        signals: &[Si::Whistle, Si::VibrationSignal, Si::ElectricSignal],
        social: &[So::Packs, So::Clans, So::Communes],
        repro: &[(R::Spawn, 300), (R::LiveBirth, 4)],
        sexes: &[X::Two, X::Sequential, X::Hermaphrodite],
        diets: &[D::Predator, D::Planktivore],
        covers: &[C::Scales, C::SmoothSkin],
        limbs: LimbLayout::FinsGraspingBarbels,
        stages: [St::Fry, St::Juvenile, St::Adult, St::Elder],
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Cetacean,
        habitat: Habitat::Water,
        gravity: (0.45, 1.75),
        temp_c: (-5.0, 32.0),
        grip: 0.12,
        cap: 16,
        speed: 3.5,
        mass_kg: (250.0, 6000.0),
        life: 1.6,
        hands: 0,
        senses: &[
            (Se::Sight, 6.0),
            (Se::Hearing, 14.0),
            (Se::Echolocation, 12.0),
        ],
        signals: &[Si::Whistle, Si::EchoSignal],
        social: &[So::Packs, So::Families, So::Clans],
        repro: &[(R::LiveBirth, 1)],
        sexes: &[X::Two, X::Three],
        diets: &[D::Planktivore, D::Predator],
        covers: &[C::Blubber, C::SmoothSkin],
        limbs: LimbLayout::FlippersMobileLips,
        stages: YOUNG,
        thick_air: false,
        deep: 0.5,
        bright: false,
    },
    PlanRow {
        plan: P::Polyp,
        habitat: Habitat::Water,
        gravity: (0.45, 1.75),
        temp_c: (0.0, 38.0),
        grip: 0.35,
        cap: 5,
        speed: 0.05,
        mass_kg: (10.0, 400.0),
        life: 4.0,
        hands: 6,
        senses: &[(Se::Smell, 7.0), (Se::Vibration, 8.0), (Se::Heat, 3.0)],
        signals: &[Si::Scent, Si::VibrationSignal, Si::ElectricSignal],
        social: &[So::Colonies],
        repro: &[(R::Budding, 3), (R::Spores, 60)],
        sexes: &[X::Colony, X::Hermaphrodite],
        diets: &[D::FilterFeeder],
        covers: &[C::CalcareousSkeleton, C::SoftTissue],
        limbs: LimbLayout::TentacleCrowns,
        stages: [
            St::Planula,
            St::YoungColony,
            St::MatureColony,
            St::OldColony,
        ],
        thick_air: false,
        deep: WET,
        bright: false,
    },
    PlanRow {
        plan: P::Plantlike,
        habitat: Habitat::Land,
        gravity: (0.45, 1.5),
        temp_c: (-5.0, 45.0),
        grip: 0.3,
        cap: 5,
        speed: 0.03,
        mass_kg: (20.0, 500.0),
        life: 5.0,
        hands: 4,
        senses: &[(Se::Light, 10.0), (Se::Smell, 6.0), (Se::Vibration, 5.0)],
        signals: &[Si::Scent, Si::VibrationSignal],
        social: &[So::Colonies, So::Communes, So::Solitary],
        repro: &[(R::Spores, 80), (R::Budding, 2)],
        sexes: &[X::Unisex, X::Hermaphrodite, X::Four],
        diets: &[D::Photosynth],
        covers: &[C::Bark, C::WaxyCuticle],
        limbs: LimbLayout::FlexibleTendrils,
        stages: [St::Seedling, St::Shoot, St::MaturePlant, St::OldPlant],
        thick_air: false,
        deep: WET,
        bright: true,
    },
    PlanRow {
        plan: P::Swarm,
        habitat: Habitat::Land,
        gravity: (0.45, 1.6),
        temp_c: (5.0, 55.0),
        grip: 0.5,
        cap: 11,
        speed: 3.0,
        mass_kg: (2.0, 30.0),
        life: 0.7,
        hands: 6,
        senses: &[(Se::Smell, 10.0), (Se::Vibration, 9.0), (Se::Sight, 4.0)],
        signals: &[Si::Scent, Si::VibrationSignal],
        social: &[So::Swarm],
        repro: &[(R::Budding, 2), (R::Eggs, 50)],
        sexes: &[X::Swarm],
        diets: &[D::Scavenger, D::Omnivore, D::FungusFarmer],
        covers: &[C::SmallBodyChitin],
        limbs: LimbLayout::ManySmallBodies,
        stages: [St::SwarmGerm, St::YoungSwarm, St::MatureSwarm, St::OldSwarm],
        thick_air: false,
        deep: WET,
        bright: false,
    },
];

/// The row of a plan.
pub fn plan_row(plan: BodyPlan) -> &'static PlanRow {
    &PLANS[plan as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::world::TECH_CAP_MAX;

    #[test]
    fn table_is_complete_and_ordered() {
        assert_eq!(PLANS.len(), BodyPlan::ALL.len());
        for (i, row) in PLANS.iter().enumerate() {
            assert_eq!(row.plan as usize, i);
            assert_eq!(plan_row(row.plan).plan, row.plan);
            assert!(
                row.gravity.0 < row.gravity.1
                    && row.temp_c.0 < row.temp_c.1
                    && row.mass_kg.0 < row.mass_kg.1
            );
            assert!(row.grip > 0.0 && row.grip <= 1.0 && row.cap <= TECH_CAP_MAX);
            assert!(!row.senses.is_empty() && !row.signals.is_empty() && !row.social.is_empty());
            assert!(
                !row.repro.is_empty()
                    && !row.sexes.is_empty()
                    && !row.diets.is_empty()
                    && !row.covers.is_empty()
            );
            // Every plan can receive at least one of its own signals.
            assert!(
                row.signals
                    .iter()
                    .any(|s| row.senses.iter().any(|(x, _)| *x == s.sense())),
                "{:?}",
                row.plan
            );
            assert_eq!(
                row.is_aquatic(),
                matches!(
                    row.plan,
                    P::Cephalopod | P::Fishlike | P::Cetacean | P::Polyp
                )
            );
        }
        assert_eq!(PLANS.iter().filter(|r| r.is_collective()).count(), 2);
        assert_eq!(PLANS.iter().filter(|r| r.stages[1].is_dormant()).count(), 2);
        assert_eq!(sexes_of(SexSystem::Four).len(), 4);
        assert_eq!(Signal::EchoSignal.sense(), Sense::Echolocation);
        assert_eq!(
            serde_json::to_string(&BodyPlan::ManyLegged).unwrap(),
            "\"many_legged\""
        );
    }
}
