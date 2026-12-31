//! we-sky: sky and atmosphere oracles of the world engine (ARCHITECTURE.md section 3 row 4).
//!
//! Every query is an O(1) pull of (system, place, time); nothing is stepped:
//!
//! * [`system`]: spin, moon fate judge, tidal lock (p3 3.2-3.4).
//! * [`calendar`]: the single `Calendar` used by the whole engine and the `TimeBase` that converts
//!   world `Instant`s (through `Epoch`) into sky seconds and weather hours (ARCHITECTURE.md 12 row 3).
//! * [`sky`]: sun and moon positions, phases, eclipses, light state, insolation (p3 3.5-3.8).
//! * [`light`]: sky illuminance in lux (p6 3.17), cloud and fog passed as plain numbers.
//! * [`tides`]: equilibrium tides, ocean and bay response, extrema, spring/neap (p3 3.9).
//! * [`weather`]: climate-driven hourly/daily/monthly weather and storms from plain climate columns (p4).
//! * [`events`]: [NEW] ordered sky, tide and calendar events in a window (p3 8 scheduler).
//! * [`optim`]: [NEW] Brent's method for the extrema searches (p3 8).
//! * [`units`]: [NEW] typed unit newtypes for weather quantities (p4 8).
//! * [`astro`]: the astronomy shared by sky and weather (libm only, through `we_core::math`).
//!
//! Layer-1 rule: plain numbers in, plain numbers out; no `we-contracts`.
#![forbid(unsafe_code)]
// `!(x > 0.0)` is used on purpose: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
#![allow(clippy::too_many_arguments)]

pub mod astro;
pub mod aurora;
pub mod calendar;
pub mod consts;
pub mod error;
pub mod events;
pub mod light;
pub mod optim;
pub mod sky;
pub mod system;
pub mod tides;
pub mod units;
pub mod weather;

pub use calendar::{calendar_at, Calendar, CalendarConfig, CalendarDate, CalendarKind, TimeBase};
pub use error::{SkyError, SkyResult};
pub use system::{build_system, earth_spec, PlanetSystem, SystemSpec};

use we_core::rng::Domain;

/// RNG domains used by we-sky (ARCHITECTURE.md 5.3; checked for uniqueness in we-world).
pub const DOMAINS: &[Domain] = &[
    system::SYSTEM_DOMAIN,
    tides::TIDES_DOMAIN,
    weather::noise::WAVES_DOMAIN,
    weather::storms::STORMS_DOMAIN,
    weather::storms::STORM_NAMES_DOMAIN,
    weather::extras::FORECAST_DOMAIN,
];
/// Event kinds this crate defines, with their audiences (ARCHITECTURE.md 11 item 10). It emits none of its own.
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] = &[];

