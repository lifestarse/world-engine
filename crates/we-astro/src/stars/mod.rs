//! Stars (spec p1): cosmology and eras, single-star evolution (the single source of truth for a
//! star's mass, luminosity, radius and temperature over time), the galactic population and census,
//! transients and severe events, radiation at a planet, the night sky, the host star and the
//! time-skip state.

pub mod beginning;
pub mod config;
pub mod consts;
pub mod cosmology;
pub mod double;
pub mod eras;
pub mod events;
pub mod galaxy;
pub mod growth;
pub mod host;
pub mod matter;
pub mod population;
pub mod radiation;
pub mod sky;
pub mod state;
pub mod stellar;

pub use beginning::{beginning, Beginning};
pub use config::{FlashModel, Observer, StarsConfig, VerticalModel};
pub use cosmology::{
    cmb_peak_wavelength_m, cmb_temperature, ln_scale_factor, redshift, t_now, time_of_ln_scale,
};
pub use double::{pairing, Pairing, Partner};
pub use eras::{era_at, timeline, Era, EraSpan};
pub use events::{
    danger_radius_pc, Beam, EventBatch, EventId, EventKind, EventQuery, KindMeta, SevereBatch,
    TransientEvent,
};
pub use galaxy::Galaxy;
pub use host::{
    equilibrium_temperature_k, insolation_w_m2, Flare, FlareBatch, HostSignal, HostStar,
    StageChange,
};
pub use matter::{Element, MatterHistory, Mix, Stores};
pub use population::{Census, Imf, Population};
pub use radiation::{fluence_j_m2, radiation_at_planet, PlanetShield, RadiationReport, Severity};
pub use sky::{Instrument, LocalStar, NightSkyPerception, SkyReport, SkyView};
pub use state::{AdvanceReport, SevereRecord, StarsState};
pub use stellar::{
    black_hole_state, chandrasekhar_mass, death_age, evaporation_start_yr, habitable_zone,
    hawking_lifetime_yr, hawking_temperature, ms_lifetime, ms_luminosity, ms_radius, remnant_of,
    schedule, schwarzschild_radius_km, spectral_class, star_state, star_state_with,
    white_dwarf_radius, BhStatus, BlackHoleState, Death, HabitableZone, HzModel, ObjectKind,
    Remnant, RemnantKind, SpectralClass, Stage, StageSpan, StarParams, StarState, WdCore,
};
