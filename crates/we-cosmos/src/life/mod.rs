//! Life (s03 2.8, 3.26-3.36, 4.2): minds per epoch, species, the biosphere of a planet at a
//! year, bodies by age and the body-side gates of actions. Life sees a planet only through
//! `PlanetConditions`; everything is a pure derivation of (seed, planet path, epoch).

pub mod biology;
pub mod perception;
pub mod service;
pub mod species;
pub mod tables;

pub use biology::{
    animal_development, body_draft, body_years, brain_power, can, can_hold, check_age, development,
    hold_limit_kg, inflow_per_hour, is_dormant, maturity, own_body, phase, sex_index, speed_at,
    stage, strength, HoldRequest, OwnBody, Timing, Unable,
};
pub use perception::{can_signal, detect, recognizes, shared_channel, SenseMap, SenseSet};
pub use service::{
    species_card, Always, BiosphereBuild, LifeService, Never, Placement, Scaled, Uniform,
};
pub use species::{
    biocard, epoch_of, human, human_can_live, human_profile, is_template, kind_epoch, make_species,
    mind_kind, mind_places, plan_can_live, plan_fits, world_of, BioCard, Species, BIO_EPOCH_YEARS,
    HUMAN, HUMAN_ID, MINDS_MOST,
};
pub use tables::*;
