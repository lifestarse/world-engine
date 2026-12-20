//! Life (s03 2.8, 3.26-3.36, 4.2): minds per epoch, species, the biosphere of a planet at a
//! year, bodies by age and the body-side gates of actions. Life sees a planet only through
//! `PlanetConditions`; everything is a pure derivation of (seed, planet path, epoch).

pub mod biology;
pub mod fauna;
pub mod perception;
pub mod service;
pub mod species;
pub mod tables;

pub use biology::{
    animal_development, body_at, body_years, brain_power, can, can_hold, check_age, development, draw_body, hold_limit_kg, inflow_per_hour, is_dormant,
    maturity, own_body, phase, pick_sex, speed_at, stage, strength, young_body, Body, HoldRequest, OwnBody, Timing, Unable,
};
pub use fauna::{animal_fits, diet_prey, fauna, Animal};
pub use perception::{can_signal, detect, recognizes, shared_channel, SenseMap, SenseSet};
pub use service::{Always, BiosphereBuild, LifeEnv, LifeService, Never, Placement, Scaled, Uniform};
pub use species::{
    biocard, epoch_of, human, human_can_live, human_profile, is_template, make_species, minds, plan_can_live, plan_fits, world_of, BioCard, Species,
    BIO_EPOCH_YEARS, HUMAN_ID,
};
pub use tables::*;
