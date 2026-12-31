//! Stars: the beginning of the universe, the matter of galaxies and its history, single-star evolution (the single source of
//! truth for a star's mass, luminosity, radius and temperature over time), pairs of stars and the host star.

pub mod beginning;
pub mod consts;
pub mod cosmology;
pub mod double;
pub mod growth;
pub mod host;
pub mod matter;
pub mod population;
pub mod stellar;

pub use beginning::{beginning, Beginning};
pub use cosmology::{
    cmb_peak_wavelength_m, cmb_temperature, ln_scale_factor, redshift, t_now, time_of_ln_scale,
};
pub use double::{pairing, Pairing, Partner};
pub use host::{equilibrium_temperature_k, insolation_w_m2, HostStar};
pub use matter::{Element, MatterHistory, Mix, Stores};
pub use population::Imf;
pub use stellar::{
    black_hole_state, chandrasekhar_mass, death_age, evaporation_start_yr, habitable_zone,
    hawking_lifetime_yr, hawking_temperature, ms_lifetime, ms_luminosity, ms_radius, remnant_of,
    schedule, schwarzschild_radius_km, spectral_class, star_state, star_state_with,
    white_dwarf_radius, BhStatus, BlackHoleState, Death, HabitableZone, HzModel, ObjectKind,
    Remnant, RemnantKind, SpectralClass, Stage, StageSpan, StarParams, StarState, WdCore,
};
