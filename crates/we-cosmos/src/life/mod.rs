//! Life (s03 2.8, 3.26-3.36, 4.2): minds per epoch, species, the biosphere of a planet at a
//! year, bodies by age and the body-side gates of actions. Life sees a planet only through
//! `PlanetConditions`; everything is a pure derivation of (seed, planet path, epoch).

pub mod biology;
pub mod flora;
mod lands;
pub mod perception;
pub mod service;
pub mod species;
pub mod tables;
pub mod tree;

pub use biology::{
    animal_development, body_draft, body_years, brain_power, can, can_hold, check_age, development,
    hold_limit_kg, inflow_per_hour, is_dormant, maturity, own_body, phase, sex_index, speed_at,
    stage, strength, HoldRequest, OwnBody, Timing, Unable,
};
pub use flora::{plants_of, Green, Greens};
pub use perception::{can_signal, detect, recognizes, shared_channel, SenseMap, SenseSet};
pub use service::{keeps_fire, minds_of, species_card, BiosphereBuild, LifeService};
pub use species::{
    epoch_of, human, human_profile, is_template, lot_at, lot_of, make_species, star_light, Species,
    BIO_EPOCH_YEARS, HUMAN, HUMAN_ID,
};
pub use tables::*;
pub use tree::{Ground, Kind, Traits, Tree, MINDS_MOST};
