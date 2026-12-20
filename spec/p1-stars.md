# P1 — Stars subsystem ("stars")

Source analysed (read-only): `engine/physics/stars/` — `__init__.py`, `checks.py`, `cosmology.py`, `stellar.py`,
`population.py`, `events.py`, `radiation.py`, `eras.py`, `sky.py`, `test_stars.py` (62 tests, all passing on the
analysed tree, run time about 3.6 s). Only consumer found outside the package: `physics/integration_check/run_chain.py`
(cross-checks against `orbits`, `cataclysms`, `clock_tides`).

Everything below is enough to re-implement the Python behaviour without reading it. Inventions are marked **[NEW]**.

---

## 1. Purpose and scope

The subsystem is a deterministic, pure-function model of:

1. **Cosmological background** — flat ΛCDM (matter + Λ, no radiation): scale factor, redshift, CMB temperature at any
   cosmic time up to 1e300 yr without overflow.
2. **Single-star evolution** — from initial mass (and metallicity for the remnant): main-sequence luminosity, radius,
   lifetime, a stage schedule (pre-MS, MS, giant phases, supergiants, Wolf–Rayet, planetary nebula), wind mass loss,
   remnant (white dwarf / neutron star / black hole / none), remnant cooling, proton decay, Hawking evaporation.
3. **Habitable zone** of any object (conservative liquid-water zone, Roche check, long-lived flag).
4. **Galactic stellar population** — Kroupa IMF, Madau–Dickinson star-formation history extended into the far future,
   census (counts by stage/class, remnants, brown dwarfs, light) at any cosmic time.
5. **Transient events** — 12 kinds (supernovae, GRBs, mergers, tidal disruptions, collisions, black-hole flashes) as
   time-dependent Poisson processes over a tiled galactic disk, placed in galactic coordinates, queried over any
   interval with exact additivity and order independence.
6. **Radiation at a planet** from a transient (fluence, ozone loss, surface dose, cosmic-ray boost, severity class).
7. **Cosmic eras** derived from the physics (primordial → stellar → degenerate → black_hole → heat_death).
8. **Night sky perception** — what an observer on a planet can see (star counts by class, colors, galaxy band,
   neighbour galaxies, CMB, nearby individual stars, current transients) — split into an internal report and an
   observer-safe perception (no model-internal values).
9. **A tiny time-skip state machine** (`new_state/advance/save/load`) that accumulates severe events into a history.

Scope boundary: one host galaxy (Milky-Way-like) and one observer/planet. Planet orbits, insolation-driven climate,
and cataclysm effects belong to other subsystems (`orbits`, `weather`, `cataclysms`, `clock_tides`).

Units throughout: solar mass (Msun), solar luminosity (Lsun), solar radius (Rsun), Kelvin, years (Julian, 3.15576e7 s),
parsecs, AU. Cosmic time `t_yr` = years since the Big Bang (f64).

---

## 2. Data model (Rust sketches)

### 2.1 Constants (`cosmology.py`, `stellar.py`)

```rust
pub const G: f64 = 6.6743e-11;          // m^3 kg^-1 s^-2
pub const C: f64 = 299_792_458.0;       // m/s
pub const HBAR: f64 = 1.054571817e-34;  // J s
pub const K_B: f64 = 1.380649e-23;      // J/K
pub const SIGMA_SB: f64 = 5.670374419e-8;
pub const M_SUN: f64 = 1.98847e30;      // kg
pub const L_SUN: f64 = 3.828e26;        // W (IAU 2015 nominal)
pub const R_SUN: f64 = 6.957e8;         // m (IAU 2015 nominal)
pub const T_SUN: f64 = 5772.0;          // K
pub const YEAR: f64 = 3.15576e7;        // s (Julian)
pub const PC: f64 = 3.0856775814913673e16; // m
pub const AU: f64 = 1.495978707e11;     // m
pub const ERG: f64 = 1e-7;              // J
pub const H0_KM_S_MPC: f64 = 67.7;      // Planck 2018-like
pub const OMEGA_M: f64 = 0.31;
pub const OMEGA_L: f64 = 0.69;
pub const T_CMB0: f64 = 2.7255;         // K
pub const WIEN_B: f64 = 2.897771955e-3; // m K

// derived
pub const H0_PER_YR = H0_KM_S_MPC * 1000.0 / (PC * 1e6) * YEAR;
pub const H_LAMBDA_PER_YR = sqrt(OMEGA_L) * H0_PER_YR;
const X_RATE = 1.5 * H_LAMBDA_PER_YR;
pub const T_NOW = asinh(sqrt(OMEGA_L / OMEGA_M)) / X_RATE;   // = 13_797_085_517.229 yr

// stellar
pub const H_BURNING_LIMIT: f64 = 0.08;   // Msun
pub const DEUTERIUM_LIMIT: f64 = 0.013;  // Msun (defined, unused)
pub const M_MAX: f64 = 150.0;            // Msun, IMF upper limit
pub const Z_SUN: f64 = 0.02;
pub const CHANDRASEKHAR: f64 = 5.83 / 4.0; // = 1.4575 Msun (mu_e = 2)
pub const DEFAULT_PROTON_LIFETIME_YR: f64 = 1e37;
pub const PROTON_GONE_EFOLDS: f64 = 230.0; // e^-230 ~ 1e-100: matter considered gone
pub const BLACK_DWARF_TEFF_K: f64 = 100.0;
pub const WD_DEBYE_YR: f64 = 5e13;       // e-fold of crystallised/Debye cooling
pub const EARLIEST_BIRTH_YR: f64 = 1e8;
```
`DEUTERIUM_LIMIT` and `SIGMA_SB` are defined but not used (keep for the [NEW] substellar mechanics below).

### 2.2 Enums

```rust
pub enum Stage {            // star_state()["stage"]
    PreMainSequence, MainSequence, BlueDwarf, Subgiant, RedGiant, CoreHelium, AsymptoticGiant,
    PlanetaryNebula, BlueSupergiant, RedSupergiant, WolfRayet,
    BrownDwarf, WhiteDwarf, BlackDwarf, NeutronStar, BlackHole,
    Dispersed,   // pair-instability SN: nothing left
    Decayed,     // proton decay removed the object
    Evaporated,  // black hole finished Hawking evaporation
}
pub enum ObjectKind { Star, BrownDwarf, WhiteDwarf, BlackDwarf, NeutronStar, BlackHole, None }
pub enum RemnantKind { BrownDwarf, WhiteDwarf, NeutronStar, BlackHole, None }
pub enum Death { None, EnvelopeLoss, CoreCollapseSupernova, DirectCollapse, PairInstabilitySupernova }
pub enum WdCore { Helium, CarbonOxygen, OxygenNeon }
pub enum SpectralClass { O, B, A, F, G, K, M }
pub enum BhStatus { GrowingOrStable, Evaporating, Evaporated, NotFormed /* census holes only */ }
pub enum Era { Primordial, Stellar, Degenerate, BlackHole, HeatDeath }   // ERA_ORDER
#[derive(PartialOrd, Ord)]
pub enum Severity { None, Detectable, Minor, Major, ExtinctionLevel, Sterilizing }
// SEVERE = Major | ExtinctionLevel | Sterilizing  (i.e. severity >= Major)
pub enum EventKind {        // sorted alphabetically in Python whenever iterated: keep that order
    BinaryBlackHoleMerger, BlackHoleFinalFlash, BlackHoleNeutronStarMerger, BrownDwarfCollision,
    CentralBlackHoleFinalFlash, CoreCollapseSupernova, DirectCollapse, LongGammaRayBurst,
    ShortGammaRayBurst, TidalDisruption, TypeIaSupernova, WhiteDwarfCollision,
}
pub enum Stream { Beamed /* "b" */, Unbeamed /* "u" */ }
pub enum StarColor { BlueWhite, White, YellowWhite, Orange, Red, None }
```
Python `kind` field quirk: for remnants `_state(m, age, stage, stage, …)` stores the stage name in `kind` too, so
`kind` ∈ {star, brown_dwarf, white_dwarf, black_dwarf, neutron_star, black_hole, none}. Keep `ObjectKind` as above.

### 2.3 Structs

```rust
pub struct HabitableZone {
    pub inner_au: f64,           // >= 0
    pub outer_au: f64,           // >= inner
    pub stable_yr: f64,          // how long this zone stays where it is (see 3.2.9)
    pub inside_roche_limit: bool,// outer edge inside fluid Roche limit of an Earth-density planet
    pub long_lived: bool,        // usable: ordinary MS star, outside Roche, stable >= 1e9 yr
}
pub struct Remnant { pub kind: RemnantKind, pub mass_msun: f64, pub death: Death, pub core: Option<WdCore> }
pub struct BlackHoleState {
    pub mass_msun: f64, pub status: BhStatus,
    pub evaporation_start_yr: f64, pub evaporation_end_yr: f64,
    pub hawking_temperature_k: Option<f64>,   // None when mass == 0
    pub schwarzschild_radius_km: f64,
}
pub struct StarState {
    pub mass_initial_msun: f64,
    pub age_yr: f64,
    pub kind: ObjectKind,
    pub stage: Stage,
    pub shining_by_fusion: bool,     // kind == Star && stage != PreMainSequence
    pub is_ordinary_star: bool,      // stage == MainSequence
    pub mass_msun: f64,              // current mass (wind loss, proton decay, evaporation)
    pub luminosity_lsun: f64,
    pub radius_rsun: f64,
    pub teff_k: f64,                 // for BH: Hawking temperature (Python quirk; see 7)
    pub spectral_class: Option<SpectralClass>, // only for kind == Star
    pub habitable_zone: HabitableZone,
    // present only once the star has died (age >= death_age):
    pub remnant: Option<Remnant>,
    pub remnant_age_yr: Option<f64>,
    pub black_hole: Option<BlackHoleState>,
}
pub struct StageSpan { pub stage: Stage, pub age_start: f64, pub age_end: f64 }  // schedule()

pub struct StarsConfig {            // DEFAULT_CONFIG; all keys known, unknown keys rejected
    pub sfr_now_msun_yr: f64,         // 1.65    (>= 0)  Milky Way SFR today (Licquia & Newman 2015)
    pub sfr_decline_power: f64,       // 2.0     (> 0)
    pub star_formation_end_yr: f64,   // 1e14    (> 0)
    pub first_stars_yr: f64,          // 1e8     (> 0)
    pub proton_lifetime_yr: Option<f64>, // Some(1e37); None = stable protons
    pub relaxation_yr: f64,           // 3e19    galaxy evaporation by dynamical relaxation
    pub largest_black_hole_msun: f64, // 1e11    largest hole in the universe (sets heat death)
    pub central_black_hole_msun: f64, // 4.3e6   Sgr A*
    pub disk_scale_length_pc: f64,    // 2600
    pub neighbour_merger_yr: f64,     // T_NOW + 5e9 (Andromeda merger)
    pub neighbours_naked_eye: f64,    // 3 (>= 0)   (M31, LMC, SMC)
    pub metallicity: f64,             // 0.02 (>= 0)
    pub local_faint_star_fraction: f64, // 0.4
}
// Validation: sfr_now_msun_yr, metallicity, neighbours_naked_eye: finite and >= 0; every other key finite and > 0;
// proton_lifetime_yr may be None (null).

pub struct Observer { pub galactocentric_pc: f64 /*8000, >=0*/, pub azimuth_deg: f64 /*0*/, pub z_pc: f64 /*0*/ }
pub struct PlanetShield { pub atmosphere_column_g_cm2: f64 /*1033, >=0*/, pub has_ozone: bool /*true*/ }

pub struct KindMeta {  // KINDS table, read-only
    pub mv: f64,        // mean absolute V magnitude at peak; >= 90 means "not optical"
    pub scatter: f64,   // 1-sigma of mv (mag)
    pub hard_erg: f64,  // hard (gamma/X) energy toward a beamed observer, isotropic-equivalent
    pub cr_erg: f64,    // cosmic-ray energy
    pub duration_s: f64,
    pub beam: f64,      // fraction of events beamed at a given observer
    pub h_pc: f64,      // vertical scale height of the progenitors; 0 = at galactic centre
    pub fade_mag_per_day: f64,
}

pub struct RadiationReport {
    pub fluence_j_m2: f64, pub duration_s: f64, pub beamed_at_planet: bool,
    pub ozone_depletion_fraction: f64,    // 0..0.9
    pub ozone_recovery_yr: f64,           // 10 if depletion >= 0.01 else 0
    pub uvb_multiplier: f64,              // (1-depl)^-1.2
    pub unshielded_dose_gy: f64, pub surface_gamma_dose_gy: f64,
    pub atmosphere_heating_k: Option<f64>,// None when column == 0
    pub cosmic_ray_boost: f64,            // ratio to background CR energy density
    pub cosmic_ray_delay_yr: Option<f64>, // diffusion arrival delay; None if no CRs
    pub severity: Severity,
}

pub struct TransientEvent {
    pub id: String,           // "{kind}:{stream}:{tile}:{cell}:{j}"; central flash: "central_black_hole_final_flash:0"
    pub kind: EventKind,
    pub t_yr: f64,
    pub distance_pc: f64,     // >= 1e-3
    pub lon_deg: f64, pub lat_deg: f64,   // galactic coords from the observer (lon 0 = toward centre)
    pub absolute_mag: Option<f64>, pub apparent_mag: Option<f64>,
    pub naked_eye: bool,      // apparent <= 6
    pub visible_by_day: bool, // apparent <= -4
    pub fade_mag_per_day: f64,
    pub radiation: RadiationReport,
}

pub struct EraSpan { pub era: Era, pub index: u8, pub start_yr: f64, pub end_yr: Option<f64> }

pub struct Census { /* see 3.4.7 for every field */ }

pub struct LocalStar {
    pub id: String,           // "{shell}:{k}" — stable through time
    pub distance_pc: f64, pub lon_deg: f64, pub lat_deg: f64,
    pub birth_yr: f64, pub apparent_mag: Option<f64>, pub state: StarState,
}

pub struct StarsState {          // JSON-safe, version 2
    pub version: u32,            // = 2
    pub seed: u64,               // Python: any finite number (see 7, bug B1)
    pub t_yr: f64,               // default T_NOW
    pub t_residual_yr: f64,      // time requested but not representable in t_yr
    pub config: StarsConfig,
    pub observer: Observer,
    pub planet: PlanetShield,
    pub severe_history: Vec<SevereRecord>, // last 200
}
pub struct SevereRecord { pub id: String, pub kind: EventKind, pub t_yr: f64, pub distance_pc: f64, pub severity: Severity }
```

---

## 3. Algorithms (exact)

All public functions validate inputs: "number" = not bool, int/float, finite; "positive" = number > 0;
"non_negative" = number >= 0. Violations are errors (`ValueError`). In Rust: `Result<_, StarsError::InvalidInput{name}>`.

### 3.1 Cosmology (flat ΛCDM, radiation neglected — wrong only before ~1e5 yr)

`a(t) = (Ωm/ΩΛ)^(1/3) · sinh^(2/3)(1.5 √ΩΛ H0 t)`, normalised so that a(T_NOW) = 1.

```
ln_scale_factor(t):            // error if t <= 0
  x = X_RATE * t
  ln_sinh = x - ln 2        if x > 20
          = ln x            if x < 1e-6
          = ln(sinh x)      otherwise
  return ln(Ωm/ΩΛ)/3 + 2/3 * ln_sinh
time_of_ln_scale(ln_a):        // exact inverse
  y = 1.5 ln_a + 0.5 ln(ΩΛ/Ωm)
  x = y + ln 2  if y > 20  else asinh(exp(y))
  return x / X_RATE
redshift(t)        = exp(-ln a) - 1
cmb_temperature(t) = T_CMB0 * exp(-ln a)          // underflows to exactly 0.0 at t = 1e200
cmb_peak_wavelength_m(t) = WIEN_B / T  if T > 0 else None
```
Checks: T_NOW ≈ 13.8e9 (1%), T(T_NOW)=2.7255, T(3.8e5 yr) ≈ 3000 K (20%), round-trip at 1e9…1e200 to 1e-9.

### 3.2 Single-star model (`stellar.py`)

#### 3.2.1 Main-sequence luminosity (piecewise power law, made continuous)
```
L(m) = 0.43^4 * (m/0.43)^2.3          m < 0.43
     = m^4                            0.43 <= m < 2
     = 16 * (m/2)^3.5                 2 <= m < 55     (16/2^3.5 = 1.414 ≈ textbook 1.4 M^3.5)
     = 16 * 27.5^3.5 * (m/55)         m >= 55         (linear, Eddington-like)
```
(Textbook form: 0.23 M^2.3, M^4, 1.4 M^3.5, 32000 M; Python rescales constants for continuity.) Strictly increasing.
Reference: L(2.06) ≈ 25.4 (Sirius A) within 35%; L(1)=1; L(10)=4472.1; L(55)=1.745e6; L(100)=3.173e6.

#### 3.2.2 Main-sequence radius
`R_ms(m) = m^0.8 (m <= 1) else m^0.57` (Rsun). Not input-checked (internal).

#### 3.2.3 Main-sequence lifetime — log–log interpolation of a table (embed)
| m (Msun) | t_MS (yr) |
|---|---|
| 0.08 | 1.2e13 |
| 0.10 | 6.0e12 |
| 0.20 | 1.2e12 |
| 0.30 | 4.5e11 |
| 0.50 | 7.0e10 |
| 0.80 | 1.9e10 |
| 1.00 | 1.0e10 |
| 1.50 | 2.7e9 |
| 2.00 | 1.1e9 |
| 3.00 | 3.5e8 |
| 5.00 | 1.0e8 |
| 8.00 | 3.6e7 |
| 10.00 | 2.4e7 |
| 15.00 | 1.2e7 |
| 25.00 | 7.0e6 |
| 40.00 | 4.6e6 |
| 60.00 | 3.6e6 |
| 100.00 | 3.0e6 |
| 150.00 | 2.7e6 |

(19 rows; embed as a static array.)
```
x = log10(clamp(m, 0.08, 150))
i = clamp(bisect_right(LOG_M, x) - 1, 0, len-2)
f = (x - LOG_M[i]) / (LOG_M[i+1] - LOG_M[i])
t_MS = 10^(LOG_T[i] + f*(LOG_T[i+1]-LOG_T[i]))
```
Strictly decreasing on [0.08,150]; masses outside are clamped (no extrapolation).

#### 3.2.4 Pre-main-sequence duration
`t_pre(m) = 4e7 * m^-1.2` yr (Kelvin–Helmholtz contraction; 40 Myr for the Sun).

#### 3.2.5 Stage schedule (state machine over age)
Let `ms = t_MS(m)`, `tp = t_pre(m)`. Spans after the MS:

| mass range | post-MS stages (duration) |
|---|---|
| m < 0.25 | blue_dwarf (0.05 ms) |
| 0.25 <= m < 0.5 | subgiant (0.05 ms), red_giant (0.05 ms) |
| 0.5 <= m < 8 | subgiant (0.07 ms), red_giant (0.05 ms), core_helium (0.012 ms), asymptotic_giant (0.002 ms), planetary_nebula (2e4 yr fixed) |
| 8 <= m < 40 | blue_supergiant (0.09 ms), red_supergiant (0.01 ms) |
| m >= 40 | blue_supergiant (0.07 ms), wolf_rayet (0.03 ms) |

Schedule = [pre_main_sequence [0, tp)], [main_sequence [tp, tp+ms)], then the post-MS spans back to back.
`death_age(m)` = end of the last span. Example 1 Msun: preMS 0–4e7, MS 4e7–1.004e10, subgiant –1.074e10, red_giant
–1.124e10, core_helium –1.136e10, AGB –1.138e10, PN –1.138002e10.

#### 3.2.6 Light along the schedule — `stage_light(m, stage, x)`, x = fraction of the stage in [0,1)
Let `lm = L(m)`, `rm = R_ms(m)`, `tm = T_SUN (lm/rm²)^0.25`, `lend = lm / (1 + 0.4(1 − 1/0.457))` (= 1.906 lm; end-of-MS
luminosity). `fuel(low, high, x) = low / (1 − x(1 − low/high))` (giant climb: L ∝ 1/time-left).

| stage | L (Lsun) | Teff (K) |
|---|---|---|
| pre_main_sequence | lm (1 + 5(1−x)²) | 0.8 tm + 0.2 tm x |
| main_sequence | L = lm / (1 + 0.4(1 − x/0.457)); R = rm (L/lm)^0.3 | T_SUN (L/R²)^0.25 |
| blue_dwarf | lend (1 + 9x) | tm (1 + 1.2x) |
| subgiant | lend (1 + 2x) | tm (1 − 0.25x) |
| red_giant | low = 3 lend; tip = 300 if m<0.5 else max(2400, 5 lend); hi=max(tip,low); L = fuel(low, hi, x) | 4800 − 1600 ln(L/low)/max(ln(hi/low), 1e-9) |
| core_helium | max(50, 1.5 lend) | 5000 + min(2000, 300 m) |
| asymptotic_giant | low = max(50, 1.5 lend); high = max(low, 5000 m^1.2); L = fuel(low, high, x) | 3200 − 400 ln(L/low)/max(ln(high/low), 1e-9) |
| planetary_nebula | 8000 · M_WD(m) | 100000 |
| blue_supergiant | 1.5 lend | 20000 |
| red_supergiant | 2.0 lend | 3600 |
| wolf_rayet | 1.2 lend | 60000 |

MS: at x=0 L = lm/1.4 (ZAMS Sun 0.714), x=0.457 L=lm (Sun today), x→1 L→lend. For stages other than MS the radius is
derived: `R = sqrt(L) / (Teff/T_SUN)²`.

#### 3.2.7 Remnants — `remnant_of(m, z = 0.02)`
Initial–final mass relation (three-piece fit near Cummings et al. 2018, with a low-mass extension):
```
M_WD(m) = 0.94 m                                  m < 0.5
        = 0.47 + (m − 0.5)(0.5554 − 0.47)/0.33     0.5 <= m < 0.83
        = 0.080 m + 0.489                          0.83 <= m < 2.85
        = 0.187 m + 0.184                          2.85 <= m < 3.60
        = 0.107 m + 0.471                          3.60 <= m < 7.20
        = min(1.38, 1.241 + (m − 7.2)(1.38 − 1.241)/0.8)  m >= 7.2
```
Remnant decision (zr = min(1, z/Z_SUN)):
1. m < 0.08 → BrownDwarf, mass m, death None.
2. m < 8 → WhiteDwarf, mass M_WD(m), death EnvelopeLoss, core = Helium (m<0.5) / OxygenNeon (m>=7.2) / CarbonOxygen.
3. 140 <= m <= 260 and zr < 0.1 → None, mass 0, PairInstabilitySupernova. (Reachable only for 140–150 since M_MAX=150.)
4. m < 25 → NeutronStar, mass min(2.0, 1.17 + 0.03(m − 8)), CoreCollapseSupernova.
5. else BlackHole: cap = 45 − 25 zr; bh = min(cap, m (0.25 + 0.2(1 − zr))); mass = max(3, bh);
   death = CoreCollapseSupernova if m < 40 else DirectCollapse.

Examples (z=0.02): 0.3→WD 0.282 He; 0.6→0.4959; 1→0.569; 3→0.745; 7.5→1.2931 ONe; 8→NS 1.17; 12→NS 1.29; 24→NS 1.65;
30→BH 7.5; 50→BH 12.5 direct; 100→BH 20 direct; 200 at z=1e-4→none (pair instability).

#### 3.2.8 Compact-object physics
- Chandrasekhar: `M_ch(mu_e) = 5.83 / mu_e²` (mu_e=2 → 1.4575).
- WD radius, Nauenberg (1972): `r = (M_ch/m)^(2/3) − (m/M_ch)^(2/3)`; `R = 0.0112 · sqrt(max(r, 1e-4))` Rsun (0.6 → ≈0.0128).
- Proton-decay luminosity: `L_pd = m M_SUN c² / (τ_p YEAR) / L_SUN` (0 if τ_p is None); m is the mass still present.
- WD luminosity (Mestel cooling + Debye fall-off + proton floor):
  `age = max(cool_age, 0) + 1e5; x = age / 5e13; thermal = 0 if x > 700 else m (8.8e6/age)^1.4 e^(−x); L = thermal + L_pd(m)`.
- Schwarzschild radius km = 2 G m M_SUN / c² / 1000 (1 Msun → 2.953 km).
- Hawking temperature `T_H = ħ c³ / (8π G m M_SUN k_B)` (1 Msun → 6.17e-8 K).
- Hawking power `P = ħ c⁶ / (15360 π G² M²)` W.
- Hawking lifetime (photon-only, Page 1976): `t = 5120 π G² M³ / (ħ c⁴) / YEAR` (1 Msun → 2.1e67 yr).
- Evaporation start: cosmic time when the CMB becomes colder than the hole:
  `evaporation_start_yr(m) = time_of_ln_scale(ln(T_CMB0 / T_H(m)))` (10 Msun → 3.588e11 yr).
- `black_hole_state(m0, t, formed_yr = T_NOW)`: start = max(evap_start(m0), formed_yr), life = t_H(m0), end = start+life.
  t >= end → mass 0, Evaporated; t <= start → m0, GrowingOrStable; else mass = m0 (1 − (t−start)/life)^(1/3), Evaporating.
  Hawking temperature None if mass = 0. (No accretion growth is modelled despite the name.)

#### 3.2.9 Habitable zone — `habitable_zone(L, R, M, stable_yr, ordinary)`
```
if L <= 0: {0, 0, stable 0, inside_roche true, long_lived false}
inner_au = sqrt(L / 1.1)     // S_eff = 1.1  (inner edge, Kasting et al. 1993 moist/runaway greenhouse)
outer_au = sqrt(L / 0.53)    // S_eff = 0.53 (outer edge, Kasting et al. 1993 maximum greenhouse)
rho_ratio = (M / max(R,1e-9)^3 * 1.41) / 5.51     // star mean density (Sun 1.41 g/cc) / Earth density 5.51
roche_au  = 2.44 * R * R_SUN * rho_ratio^(1/3) / AU   // fluid Roche limit of an Earth-density planet
inside = outer_au <= roche_au
long_lived = ordinary && !inside && stable_yr >= 1e9
```
No Teff dependence (see improvements). `stable_yr` per object:
- main sequence: (end of MS age) − age;
- other fusion stages: (end of current stage) − age;
- white/black dwarf: 0.64 · max(cool_age, 1e5) (Mestel L ∝ t^-1.4 halves when t grows ×2^(1/1.4)=1.64, i.e. after 0.64·t);
- brown dwarf, NS, BH, none: 0.
Sun at 4.57 Gyr: inner 0.9518, outer 1.3712, stable 5.47e9, long_lived true.

#### 3.2.10 Wind mass loss after the MS
```
ms_end = schedule[1].age_end; end = death_age
if age <= ms_end: mass = m
final = remnant_of(m, z).mass;  if final <= 0 or final >= m: mass = m
else mass = m − (m − final) ((age − ms_end)/(end − ms_end))^8
```
1 Msun at 99.9% of the red-giant stage: 0.7 < mass < 0.95.

#### 3.2.11 Spectral class from Teff
O ≥30000, B ≥10000, A ≥7500, F ≥6000, G ≥5200, K ≥3700, else M.

#### 3.2.12 `star_state(m, age, birth_yr = None, z = Z_SUN, proton_lifetime_yr = Some(1e37))`
```
birth = birth_yr ?? max(T_NOW − age, EARLIEST_BIRTH_YR)     // default: seen today, or born at 1e8 if too old
t_now = birth + age                                         // cosmic time of the observation
τ = proton_lifetime_yr; gone(t) = τ.is_some() && t > 230 τ

if m < 0.08:  // brown dwarf
  if gone(t_now): Decayed (all zero)
  mass = m e^(−t_now/τ) (or m)
  L = 1e-3 (m/0.05)^2.5 (max(age,1e6)/1e8)^-1.25 + L_pd(mass)     // Burrows & Liebert-like cooling fit
  R = 0.1; Teff = T_SUN (L/R²)^0.25; kind BrownDwarf; HZ(ordinary=false, stable=0)
sched = schedule(m); end = death_age
if age < end: find first span with age < age_end:
  (L, Teff) = stage_light(m, stage, (age − a)/(b − a)); R = sqrt(L)/(Teff/T_SUN)²
  ordinary = stage == MS; stable = ms_end − age if ordinary else b − age
  mass = wind mass (3.2.10); kind Star
else (dead): rem = remnant_of(m, z); cool = age − end
  None remnant   → Dispersed, zeros
  WhiteDwarf     → if gone(t_now): Decayed. mass = M_WD e^(−t_now/τ); L = L_WD(mass, cool, t_now, τ);
                   R = R_WD(max(mass, 1e-3)); Teff = T_SUN (L/R²)^0.25; stage BlackDwarf if Teff < 100 else WhiteDwarf
                   stable = 0.64 max(cool, 1e5)
  NeutronStar    → if gone: Decayed. mass = M_NS e^(−t_now/τ); R = 12e3 m / R_SUN;
                   T_surf = 1e6 (1 + cool/1e5)^-0.5; L = R² (T_surf/T_SUN)^4 + L_pd(mass); Teff = T_SUN (L/R²)^0.25
  BlackHole      → bh = black_hole_state(M_BH, t_now, birth + end); mass = bh.mass; L = P_H(mass)/L_SUN (0 if 0);
                   kind BlackHole / None; stage BlackHole / Evaporated; R = r_s; teff_k = T_H (0 if evaporated)
  attach remnant, remnant_age_yr = cool, (black_hole)
```
Black holes are NOT reduced by proton decay. Proton-decay heating is applied exactly once (test: for t in 1e36, 1e37,
3e37 at birth 1e9, L_1Msun = mass·M_SUN c²/(1e37·YEAR)/L_SUN within 1e-6).

### 3.3 Radiation at a planet (`radiation.py`)

Constants: μ_air = 0.0636 cm²/g (MeV-gamma mass attenuation in air); μ_en,tissue = 0.003 m²/kg; CR background energy
density 1.6e-12 erg/cm³ (~1 eV/cm³); CR diffusion coefficient 1e28 cm²/s; c_p(air) = 1004 J/kg/K.
Ozone response (log10 fluence J/m² → global ozone loss), piecewise-linear in log10 F; F <= 1 → 0; log10 F >= 8 → 0.90:
`(0,0) (3,0.01) (4,0.10) (5,0.35) (6,0.55) (7,0.75) (8,0.90)` — rough interpolation through atmospheric-model
results for gamma-ray fluences (≈35% global loss at 100 kJ/m²; the GRB ozone studies of Thomas, Melott et al. 2005).

```
fluence_j_m2(E_erg, d_pc) = E·1e-7 / (4π (max(d,1e-3)·PC)²)
radiation_at_planet(hard_erg, cr_erg, d_pc, duration_s, beamed = true, planet = default):
  column = planet.atmosphere_column_g_cm2 (default 1033)
  F = beamed ? fluence(hard, d) : 0
  depl = (has_ozone && column > 0) ? ozone(F) : 0
  unshielded = F * 0.003                 // Gy
  τ = 0.0636 * column;  surface = τ < 700 ? unshielded e^(−τ) : 0
  heating = column > 0 ? F / (column*10 * 1004) : None   // K, column in kg/m²
  if cr > 0: d_cm = max(d,1e-3) PC 100; dens = cr / (4/3 π d_cm³); boost = dens / 1.6e-12
             delay = d_cm² / (6·1e28) / 3.15576e7  (yr)
  severity = Sterilizing      if F >= 1e9
           = ExtinctionLevel  if depl >= 0.30 || surface >= 5 || boost >= 1000
           = Major            if depl >= 0.10 || boost >= 100
           = Minor            if depl >= 0.01 || boost >= 10
           = Detectable       if F >= 1e-3 || boost >= 1
           = None
  ozone_recovery_yr = 10 if depl >= 0.01 else 0; uvb_multiplier = (1−depl)^-1.2
```
Test anchors: fluence(5e52 erg, 2 kpc) = 1.04e5 J/m² (2%); that GRB → depletion 0.30–0.40, ExtinctionLevel; fluence ratio
10 pc / 20 pc = 4; SN (2e47, 0 CR) at 8 pc: surface dose < 1e-20 Gy with 1033 g/cm², equals unshielded with column 0;
SN (2e47, 1e50 CR) at 3 kpc → None/Detectable; at 5 pc → Major/ExtinctionLevel.

### 3.4 Population (`population.py`)

#### 3.4.1 Kroupa (2001) IMF, normalised to 1 Msun formed, brown dwarfs from 0.01 Msun
Segments (lo, hi, α, k), ξ(m) = k m^−α: (0.01, 0.08, 0.3, 1/0.08), (0.08, 0.5, 1.3, 1.0), (0.5, 150, 2.3, 0.5)
(continuous at 0.08 and 0.5).
`moment(seg, p, a, b) = k ln(b/a) if |p+1−α| < 1e-12 else k (b^e − a^e)/e, e = p + 1 − α`.
`mass_norm = Σ moment(s,1,lo,hi)` = 2.414248; `number(a,b) = Σ moment(s,0,clip)/mass_norm`; `mass(a,b)` likewise with p=1.
objects_per_msun = 2.605701; number(0.08,150) = 1.637775; number(8,150) = 0.0104353.
Inverse-CDF `sample(u, lo = 0.01)`: base = number(0.01, lo); target = (base + u (objects_per_msun − base)) mass_norm;
walk segments accumulating part = moment(s,0,lo_s,hi_s); in the first segment with target <= run+part (or the last):
e = 1 − α; val = lo_s^e + (target − run) e / k; return clamp(max(val,1e-30)^(1/e), lo_s, hi_s).

#### 3.4.2 Star-formation history
Madau & Dickinson (2014) shape `ψ(z) = (1+z)^2.7 / (1 + ((1+z)/2.9)^5.6)`.
```
sfr(t) = 0                                                         t < first_stars_yr
       = sfr_now · ψ(max(z(t),0)) / ψ(0)                            t <= T_NOW
       = x = t / star_formation_end_yr;  0 if x > 30
         else sfr_now · (t/T_NOW)^(−sfr_decline_power) · exp(−x²)   t > T_NOW
```
Peak between 2.5e9 and 4.5e9 yr (cosmic noon). No wall at 1e13: positive and decreasing at 1e13, 2e13, 5e13, 1e14;
sfr(4e15) < 1e-300.
Cumulative mass formed: grid log10 t from 7.5 to 16.0 step 0.005 (1701 nodes), trapezoid in ln t of sfr·t:
`formed[i] = formed[i−1] + ½(ψ_{i−1} t_{i−1} + ψ_i t_i) ln(t_i/t_{i−1})`.
`formed_before(t)`: 0 if t <= 10^7.5; formed_total if log t >= 16; else linear interpolation in the log grid
(pos = (log t − 7.5)/0.005, i = min(floor(pos), n−2)).
`formed_between(a,b)`: 0 if b <= a; if (b − a) < 1e-3 b → sfr((a+b)/2)(b − a); else max(fb(b) − fb(a), 0).
`sample_birth(u)`: target = u·formed_total; i = clamp(bisect_right(formed, target) − 1, 0, n−2); linear in the cell;
return 10^(log_t[i] + f·0.005).

#### 3.4.3 Photometry
Bolometric correction BC_V(Teff), linear in Teff, clamped at the ends (embed):
(2500,−5.5) (3000,−3.3) (3500,−1.6) (4000,−1.0) (4500,−0.6) (5000,−0.3) (5772,−0.07) (7000,0.0) (10000,−0.4)
(15000,−1.2) (20000,−2.0) (30000,−3.0) (40000,−3.7) (100000,−7.0).
`M_V = 4.74 − 2.5 log10 L − BC(Teff)`, 99 if L <= 0.
`visibility_radius(M_V, limit, ext = 0.001 mag/pc)`: 0 if M_V >= 90; lo=1e-3, hi=1e6 pc; 0 if M_V + 5 log10(lo/10) > limit;
36 geometric bisections: mid = sqrt(lo hi); keep lo=mid if M_V + 5 log10(mid/10) + ext·mid <= limit. Return lo.
(Sun-like M_V=4.83 at limit 6 → 17.006 pc.)

#### 3.4.4 Geometry helpers
- `slab_volume(d, h)` = 4/3 π d³ if d <= h else 2π h (d² − h²/3) (exact volume of a sphere of radius d clipped to the slab |z| < h).
- `surface_fraction(r, rd) = e^(−r/rd) / (2π rd²)` — share of an exponential disk per pc² at radius r.
- `scale_height(m)` = 300 pc (m<1.5), 150 (m<5), 60 otherwise.
- `local_factor(m)` = local_faint_star_fraction (0.4) if m < 0.8 else 1 (local thin-disk depletion of faint dwarfs
  relative to the galaxy-wide IMF; calibrated to the observed local density ≈0.1 star/pc³).
- `bound_fraction(t) = e^(−t/relaxation_yr)` (0 if exponent > 700). `baryon_fraction(t) = e^(−t/τ_p)` (1 if τ_p None).

#### 3.4.5 Precomputed entry table (`Population`)
48 log-uniform mass bins on [0.08, 150]: m1, m2 bin edges, m = sqrt(m1 m2), per_msun = IMF.number(m1,m2),
h = scale_height(m). For each span (stage, a, c) in schedule(m) split by fraction edges:
red_giant and asymptotic_giant → (0, 0.5, 0.9, 0.99, 1); others → (0, 1/3, 2/3, 1).
Each sub-span gives an entry `(age_lo, age_hi, per_msun, m, stage, L, Teff, M_V, h, class)` with (L,Teff) =
stage_light at the sub-span midpoint fraction. Number of such stars at time t:
`n = per_msun · formed_between(t − age_hi, t − age_lo)` (only if t > age_lo).
Remnant bins: per bin (death_age(m), per_msun, remnant kind, remnant mass, BH evaporation end = evap_start(M)+t_H(M)).
`present_v = Σ n·10^(−0.4 M_V)` at T_NOW (galaxy V-light today).
Population is cached per config (LRU 8 keyed by sorted JSON of the merged config).
`radii(limit)`: visibility radius of every entry, cached per exact limit value (cache of ≤32, cleared when full —
the cache must never change answers; test: different query orders give identical radii).

#### 3.4.6 Collision-lit stars
`BD_COLLISION_RATE = 1e-11 /yr` per galaxy; `COLLISION_STAR_LIFE_YR = 6e12`; `COLLISION_STAR_MV = 15`.
`lit(t) = 0 if t < 1e9 else 1e-11 · min(t − 1e9, 6e12) · bound(t) · baryon(t)` (Adams & Laughlin 1997 picture of
the degenerate era). Census at 1e16: 10 < lit < 200; at 1e22: < 1e-100.

#### 3.4.7 `census(t)` — expectation values for one galaxy
Iterate entries; accumulate by_stage, by_spectral_class, stars, stellar_mass (n·m), luminosity (n·L), L-weighted Teff.
Remnants: per remnant bin with kind ≠ None and t > death: n = per·formed_before(t − death); BH: n if t < end else 0;
WD/NS: n · baryon(t). Plus central black hole (count 1, its mass if > 0).
Brown dwarfs: number/mass = IMF over [0.01, 0.08] · formed_before(t) · baryon(t).
Fields: t_yr, sfr_msun_yr, formed_msun, stars, stellar_mass_msun, by_stage, by_spectral_class, white_dwarfs,
neutron_stars, black_holes, remnant_mass_msun{wd,ns,bh}, brown_dwarfs, brown_dwarf_mass_msun, collision_lit_stars,
luminosity_lsun, mean_teff_k (None if no light), central_black_hole{mass,status,evaporation_end_yr},
largest_black_hole{…}, fraction_still_bound, baryon_fraction_left.
Holes: if t < first_stars_yr → {0, NotFormed, None}; else black_hole_state(M, t, formed = first_stars_yr).
Reference (defaults, T_NOW): stars 1.335e11, stellar mass 3.995e10, L 5.947e10, WD 1.126e10, NS 8.17e8, BH 1.774e8,
BD 8.61e10, formed 8.897e10, SFR 1.65.

### 3.5 Transient events (`events.py`)

#### 3.5.1 KINDS table (embed; read-only)
| kind | mv | scatter | hard erg | cr erg | dur s | beam | h pc | fade mag/d |
|---|---|---|---|---|---|---|---|---|
| core_collapse_supernova | −17.5 | 1.0 | 2e47 | 1e50 | 8.6e6 | 1.0 | 100 | 0.012 |
| type_ia_supernova | −19.3 | 0.3 | 3e47 | 1e50 | 3.0e6 | 1.0 | 300 | 0.03 |
| long_gamma_ray_burst | −21.0 | 1.0 | 5e52 | 1e50 | 30 | 0.005 | 100 | 0.2 |
| short_gamma_ray_burst | −16.0 | 1.0 | 1e51 | 0 | 0.5 | 0.02 | 300 | 0.5 |
| black_hole_neutron_star_merger | −15.0 | 1.0 | 1e50 | 0 | 1 | 0.02 | 300 | 0.5 |
| binary_black_hole_merger | 99 | 0 | 0 | 0 | 0.2 | 1.0 | 300 | 0 |
| tidal_disruption | −20.0 | 0.7 | 1e50 | 0 | 1e7 | 1.0 | 0 (centre) | 0.02 |
| brown_dwarf_collision | 9.0 | 1.0 | 1e36 | 0 | 1e10 | 1.0 | 300 | 0 |
| white_dwarf_collision | −19.0 | 0.5 | 3e47 | 1e50 | 3e6 | 1.0 | 300 | 0.03 |
| black_hole_final_flash | 30 | 0 | 1e29 | 0 | 1 | 1.0 | 300 | 10 |
| central_black_hole_final_flash | 30 | 0 | 1e29 | 0 | 1 | 1.0 | 0 | 10 |
| direct_collapse | 99 | 0 | 0 | 0 | 1 | 1.0 | 60 | 0 |

Other constants: DISK_EDGE_PC 30000; MAX_CELLS 4e6; SEVERE_LIMIT 200000; UNBEAMED_FRACTION 1e-4 (off-axis hard
energy); EXTINCTION 0.001 mag/pc capped at 30 mag; default observer 8000 pc, azimuth 0, z 0.

#### 3.5.2 Rates (events per galaxy per year at cosmic time t)
IMF integrals: CC_PER_MSUN = number(8,40); COLLAPSE_PER_MSUN = number(40,150); MASSIVE_PER_MSUN = number(8,150).
- core_collapse_supernova = CC_PER_MSUN · sfr(t) (instantaneous: massive-star lifetimes neglected)
- direct_collapse = COLLAPSE_PER_MSUN · sfr(t)
- long_gamma_ray_burst = 5e-4 · MASSIVE_PER_MSUN · sfr(t)
- delay-time-distribution kinds, DTD ∝ 1/τ for τ in [τ_min, 1e13], 0 for t > 1e15:
  (N per Msun formed, τ_min): type_ia (1.3e-3, 4e7), short_grb (3e-6, 3e7), bh_ns_merger (1e-6, 3e7),
  bbh_merger (5e-7, 5e7). amp = N / ln(T_NOW/τ_min). With top = min(t, 1e13), 40 log steps ratio (top/τ_min)^(1/40),
  rate = Σ_bins amp · formed_between(t − b, t − a) · ln(b/a)/(b − a). 0 if t <= τ_min.
- tidal_disruption = 3e-5 · formed_between(max(t − 5e12, 1), t) / now_mass, now_mass = max(formed_between(max(T_NOW −
  5e12,1), T_NOW), 1e-30); 0 for t > 1e15.
- brown_dwarf_collision = 1e-11 · bound(t) for t > 1e9; white_dwarf_collision = 3e-12 · bound(t) for t > 1e9.
- black_hole_final_flash: c = log10(t_H(10 Msun)); x = (log10 t − c)/0.35; 0 if |x| > 8;
  rate = bh_total · N(x)/(0.35 √(2π)) / (t ln 10), bh_total = number(25,150) · formed_total (lognormal in time).
- central_black_hole_final_flash: rate 0 (it is a single scheduled event, 3.5.6).
Rate table: log-time grid 7.0..16.0 step 0.02 (451 nodes) plus 16.1..111.0 step 0.1 (950 nodes).
cum[kind][i] = cum[i−1] + ½(r_{i−1}t_{i−1} + r_i t_i) ln(t_i/t_{i−1}).
`expected_before(kind, t)`: 0 if t <= 1e7; last value if log t >= 111; linear in log t otherwise.
`time_of(kind, v)`: inverse, i = clamp(bisect_right(cum, v) − 1, 0, n−2), linear in the cell in log t.
`rate(kind, t)` (= `rates_at`) = central difference of expected_before with d = max(t·1e-3, 1).
Today (defaults): CC 0.01576, Ia 0.00416, LGRB 8.79e-6, SGRB 9.39e-6, TDE 2.96e-5, direct 1.82e-3, BBH 1.63e-6,
BH–NS 3.13e-6, BD coll 9.9e-12, WD coll 2.97e-12, flash 0.

#### 3.5.3 Galactic disk tiling (events belong to the galaxy, not to the observer)
Disk radial CDF (truncated exponential disk), r_max = max(30000, 10 rd), 6000 intervals:
`cdf(r) = (1 − (1 + r/rd) e^(−r/rd)) / top`, top = cdf_unnorm(r_max), last node forced to 1.
`radius_at(u)` = inverse by bisect + linear.
Tiles per side: total = cum[kind][last]; side = 8 (<1e5), 16 (<1e7), 64 otherwise; tiles = side²; tile index =
ir·side + ip; ring edges = radius_at(i/side); each tile holds equal expected share 1/side².
Kinds with h = 0 (tidal_disruption, central flash) use one tile located at the galactic centre.
Tile lower-bound distance (in-plane) from observer (r0, φ0): for each tile, mid azimuth (ip+0.5)·2π/side,
δ = |wrap(φ0 − mid)| − ½ step clipped at 0, rc = clamp(r0 cos δ, lo, hi),
dist = sqrt(max(r0² + rc² − 2 r0 rc cos δ, 0)).

#### 3.5.3b within_fraction (used by tests / expected local rates)
`within_fraction(d, kind, observer)`: h = KINDS[kind].h; if h <= 0 → 1 if d >= r_obs else 0. Else sf =
surface_fraction(r_obs, rd); x = d/h; V = 2/3 π d³/h if x < 1e-3 else π h² (x² − 2 + e^(−x)(2x + 2)); return min(1, sf·V).
(Sphere of radius d in a disk with vertical density e^(−|z|/h)/(2h), observer in the midplane.)

#### 3.5.4 Event sampling (the core determinism scheme)
Streams per kind: beam >= 1 → [(b, 1)]; beam <= 0 → [(u, 1)]; else [(b, beam), (u, 1 − beam)].
For a query [t0, t1) with a per-(kind, stream) reach radius:
```
v0, v1 = expected_before(kind, t0), expected_before(kind, t1); expected[kind] = v1 − v0; skip if v1 <= v0
for each stream (share): radius = reach(kind, stream); skip if radius <= 0
  frac = share / tiles;  hits = tiles with lower-bound distance <= radius
  part = 1; if spatial && radius finite: part = min(1, π radius² · density · tiles / |hits|),
        density = max(surface_fraction(r_obs, rd), 1e-30)
  a, b = v0·frac, v1·frac   // the tile's own cumulative-count axis
  plan (near, kind, stream, tile, a, b, frac, wanted = (b − a)·part, side)
if Σ wanted > limit: sort plans by (near, kind, stream, tile)   // nearest first
budget = limit; work = MAX_CELLS
for plan: first = floor(a); last = ceil(b); cells = last − first
  if wanted > budget or cells > work: skipped[kind] += wanted; continue
  budget −= wanted; work −= cells
  for cell in first..last:
     w = blake2b_8(prefix = "{seed}|cell|{kind}|{stream}|{tile}|" ++ "{cell}") as u64 LE / 2^64
     count = bisect_right(POISSON1_CDF, w)       // Poisson(1) count per unit cell, capped at 14
     for j in 0..count:
        u[0..6] = hash_floats(seed, "event", kind, stream, tile, cell, j)
        pos = cell + u0; require a <= pos < b
        (dist, lon, lat) = place(u1, u2, u3, tile, side, h, observer)
        require dist <= radius
        t = clamp(time_of(kind, pos/frac), t0, nextafter(t1, 0))
        id = "{kind}:{stream}:{tile}:{cell}:{j}"; emit build_event(..., u4, beamed = stream == b)
sort by (t_yr, id)
```
POISSON1_CDF[k] = Σ_{i<=k} e^-1/i!, for k = 0..13 (14 values).
`hash_floats(parts…)`: bytes = UTF-8 of parts joined by "|" (Python `str()` of each part), digest = BLAKE2b with
48-byte output, unpack as 6 little-endian u64, each / 2^64. Example: hash_floats(7,"event","core_collapse_supernova","b",
0,0,0) = [0.905256060537, 0.647873662895, 0.647437241863, 0.844611478809, 0.969150718236, 0.999366485747].
The cell hash is BLAKE2b with 8-byte output over `prefix + decimal(cell)` (note: digest_size changes the BLAKE2b
parameter block, so an 8-byte digest is NOT a prefix of the 48-byte digest).

Consequences (invariants): the event set depends only on (seed, config, kind, stream, tile, cell); [t0,t1) ∪ [t1,t2)
partitions [t0,t2) exactly; radius and observer are pure filters (moving the observer by 1 pc keeps >90% of ids with
identical t and distance within 1 pc); counts match expectation to within a few √N.

#### 3.5.5 Placement and event build
`place(u_r, u_φ, u_z, tile, side, h, (r0, φ0, z0))`:
h <= 0 → (r, φ, z) = (0, 0, 0). Else ir, ip = divmod(tile, side); r = radius_at((ir + u_r)/side); φ = 2π(ip + u_φ)/side;
s = +1 if u_z >= 0.5 else −1; z = s·(−h ln(max(1 − 2|u_z − 0.5|, 1e-300))) (two-sided exponential, scale h).
dx = r cos φ − r0 cos φ0; dy = r sin φ − r0 sin φ0; dz = z − z0; dist = max(|d|, 1e-3);
toward = atan2(−sin φ0, −cos φ0) (direction of the centre); lon = deg(atan2(dy,dx) − toward) mod 360;
lat = deg(asin(clamp(dz/dist, −1, 1))).
`build_event(id, kind, t, dist, lon, lat, u_mag, beamed, planet)`:
g = Φ⁻¹(clamp(u_mag, 1e-12, 1 − 1e-12)) (standard normal inverse CDF; Python uses Wichura AS241 via
statistics.NormalDist); M = mv + scatter·g if mv < 90 else None; A = min(30, 0.001·dist);
m_app = M + 5 log10(max(dist,1e-3)/10) + A; hard = hard_erg (beamed) or hard_erg·1e-4 (unbeamed);
radiation = radiation_at_planet(hard, cr, dist, dur, beamed=true, planet), then radiation.beamed_at_planet = beamed.
naked_eye = m_app <= 6; visible_by_day = m_app <= −4.

#### 3.5.6 Central black-hole final flash (scheduled, deterministic)
end = black_hole_state(central_bh_msun, 0, formed = first_stars_yr).evaporation_end_yr (≈ 1e87 yr for 4.3e6 Msun).
If t0 <= end < t1 and distance(observer, centre) <= reach → one event, id "central_black_hole_final_flash:0",
u_mag = hash_floats(seed, "scheduled", kind)[0].

#### 3.5.7 Danger radius and severe search
`danger_radius_pc(kind, planet, beamed)`: hard as above; severe(d) = radiation(...).severity >= Major;
lo = 1e-3, hi = 90000; 0 if !severe(lo); hi if severe(hi); 60 geometric bisections; return hi.
Defaults (beamed / unbeamed): CC, Ia, WD-coll 17.19 / 17.19 (driven by CR boost ≥ 100); LGRB 6464 / 64.6;
SGRB 914 / 9.14; BH–NS and TDE 289 / 2.89; others 0.
`severe_events_between`: reach(kind, stream) = danger radius for that stream; limit 200000; keep only severe events;
returns also radius_pc per kind (beamed).

#### 3.5.8 events_between
`events_between(seed, t0, t1, max_distance_pc = ∞, kinds = all (sorted), limit = 2000, observer, planet, config)`
→ {t0, t1, events, expected_in_galaxy{kind: v1−v0}, complete = no skipped plans, not_sampled_expected{kind: Σwanted}}.
Errors: t0 > t1, unknown kind, non-finite seed/time. A 1e9 → 1e100 skip with limit 200 must return in < 2 s.

### 3.6 Eras (`eras.py`)
```
stellar_end = star_formation_end_yr + t_MS(0.08)            // 1e14 + 1.2e13 = 1.12e14
if τ_p is None: eras = [Primordial 0..first_stars, Stellar ..stellar_end, Degenerate .. ∞]   (3 eras)
degenerate_end = max(230 τ_p, 10 stellar_end)                 // 2.3e39
bh_end = max(evap_start(M_largest) + t_H(M_largest), 10 degenerate_end)   // 2.0957e100
eras = Primordial [0,1e8), Stellar [1e8,1.12e14), Degenerate [..2.3e39), BlackHole [..2.1e100), HeatDeath [.., ∞)
era_at(t) = first era with end None or t < end
```
Test table: 1e7 primordial; T_NOW, 5e13 stellar; 1e15, 1e38 degenerate; 1e50, 1e99 black_hole; 1e102, 1e300 heat_death.
τ_p = 1e35 moves degenerate end earlier.

### 3.7 Night sky (`sky.py`) — the observer's perception filter
Constants: NAKED_EYE_LIMIT 6; TELESCOPE_LIMIT 26; galaxy band SB today 21 mag/arcsec², visible if <= 25;
galaxies reachable by telescope today 2e12; local shell 5 pc; max local radius 100 pc; neighbours need relative galaxy
light >= 0.1; nebulae visible if SFR >= 1e-3.

#### 3.7.1 `local_stars(seed, t, radius ≤ 100 pc)` — individual nearby objects with stable identity
density = formed_total · number(0.08,150) · surface_fraction(r_obs, rd) / (2·300)   [stars/pc³, all ever formed]
for shell s (5-pc shells up to ceil(radius/5)): V = 4/3 π (r1³ − r0³); count = floor(density·V + U(seed,"count",s)[0])
(stochastic rounding); for k in 0..count: u = U(seed,"star",s,k):
r = (r0³ + u0(r1³ − r0³))^(1/3) (skip r > radius); birth = sample_birth(u1) (skip birth > t);
mass = IMF.sample(u2, 0.08); skip if u5 >= local_factor(mass); state = star_state(mass, t − birth, birth, Z, τ_p);
M_V if L>0 and Teff>0; m_app = M_V + 5 log10(max(r,1e-3)/10) + 0.001 r; lon = 360 u3; lat = deg(asin(2u4 − 1)).
id "{s}:{k}". Sorted by (distance, id). U = hash_floats. Stars never move (no galactic orbits).
Tests: >10 objects within 10 pc; the same ids (birth, mass) persist 1 Gyr later (set grows); star density within 10 pc
averaged over seeds 0..9: 0.08–0.13 /pc³; within 20 pc: 0.03–0.3.

#### 3.7.2 `sky_report(t, seed, observer, planet, config, limit_mag = 6, nearby_radius_pc = 15)` (internal)
For each population entry with t > age_lo and n > 0:
v_light += n 10^(−0.4 M_V); density = n · sf / (2h) · local_factor(m);
tel += density · slab_volume(radius_tel_i, h); seen = density · slab_volume(radius_limit_i, h);
accumulate eye += seen, by_class[cls] += seen, Σ seen·Teff (count-weighted, despite the Python name lum_t), blue += seen if Teff >= 9000, red += seen if Teff < 4200.
Collision-lit stars: tel += lit · sf/600 · slab_volume(visibility_radius(15, 26), 300); v_light += lit·10^(−6).
relative = v_light / present_v; band_sb = 21 − 2.5 log10(relative) (None if relative 0); band visible if <= 25.
mean_teff = Σ seen·Teff / Σ seen if eye >= 1 else None. neighbours = config value if t < merger and relative >= 0.1.
galaxies_by_telescope: t <= T_NOW → 2e12 · min(1, formed(t)/formed(T_NOW)); later: x = 3 H_Λ (t − T_NOW);
0 if x > 40; n = 2e12 e^(−x), 0 if n < 1 (galaxies leave the horizon).
CMB detectable if peak wavelength < 300 m. Brightest nearby: local stars within nearby_radius with m_app <= 26, sorted
by (m_app, id), top 5. Transients now: for every optical kind (mv < 90), reach = visibility_radius(mv − 6·scatter, 6);
events in [t − 3 yr, t) within reach; m_now = m_app + fade·days_since; keep if m_now <= 6.
signs: stars_visible (eye>=1), blue_stars_visible (blue>=1), galaxy_band_visible, other_galaxies_naked_eye,
distant_galaxies_by_telescope (>0), background_glow_detectable, star_forming_nebulae_visible.
Color names: ≥9000 blue_white, ≥6500 white, ≥5200 yellow_white, ≥4200 orange, else red; None → "none".

#### 3.7.3 `night_sky(...)` (observer-safe perception)
Same as sky_report with model internals removed: no t_yr, era, SFR, relative light; numbers rounded
(telescope stars and galaxies to 2/1 significant digits; magnitudes 0.1; fractions 0.01; by_class rounded, entries
with value < 0.5 dropped); transient ids replaced by an opaque 12-hex BLAKE2b(6 bytes) of the internal id; no kind
names, no stage names. Today (seed 0): 4036 naked-eye stars, band visible at 21.0, 3 neighbours, 2e12 galaxies, CMB
detectable. Sky ages: naked-eye count falls T_NOW > 2e11 > 3e12; at 2e11 no distant galaxies and no neighbours; at
1e16: 0 stars, no band. Before first stars: no galaxies.

### 3.8 Time-skip state (`__init__.py`)
`new_state(seed, t_yr = T_NOW, config, observer, planet)`.
`advance(state, dt ≥ 0, max_distance_pc = 300, limit = 2000)` → (new_state, report), input untouched:
wanted = dt + residual; t1 = t0 + wanted (must be finite); residual' = wanted − (t1 − t0) (keeps steps below the f64
ulp); listed = events_between(seed, t0, t1, max_distance_pc, all, limit); danger = severe_events_between(…);
events = union by id, sorted (t, id); severe = severity >= Major; severe_history = (old + severe records)[−200:].
Report: t0, t1, era_before/after, time_advanced (t1 > t0), residual, events, severe_events, complete, listed_complete,
severe_complete, listed_radius_pc, severe_radius_pc{kind}, not_sampled_expected, severe_not_sampled_expected.
Split invariance: advance(s, 2e9) ≡ advance(advance(s, 1e9), 1e9) for t_yr and severe_history.
save_state: atomic (temp file + fsync + rename), NaN/Inf rejected; load_state: version must be 2, NaN rejected,
config re-merged and validated.

---

## 4. Public API (Rust)

```rust
// cosmology
pub fn ln_scale_factor(t_yr: f64) -> Result<f64>;  pub fn time_of_ln_scale(ln_a: f64) -> f64;
pub fn redshift(t: f64) -> Result<f64>; pub fn cmb_temperature(t: f64) -> Result<f64>;
// stellar (pure)
pub fn ms_luminosity(m: f64) -> Result<f64>; pub fn ms_radius(m: f64) -> f64; pub fn ms_lifetime(m: f64) -> Result<f64>;
pub fn schedule(m: f64) -> Vec<StageSpan>; pub fn death_age(m: f64) -> f64;
pub fn remnant_of(m: f64, z: f64) -> Result<Remnant>;
pub fn star_state(m: f64, age: f64, birth_yr: Option<f64>, z: f64, proton_lifetime: Option<f64>) -> Result<StarState>;
pub fn habitable_zone(l: f64, r: f64, m: f64, stable_yr: f64, ordinary: bool) -> HabitableZone;
pub fn black_hole_state(m0: f64, t: f64, formed: f64) -> Result<BlackHoleState>;
pub fn chandrasekhar_mass(mu_e: f64) -> Result<f64>; white_dwarf_radius, schwarzschild_radius_km,
       hawking_temperature, hawking_lifetime_yr, evaporation_start_yr, spectral_class(teff)
// galaxy (precomputed, shared)
pub struct Galaxy { cfg: StarsConfig, pop: Population, rates: RateTable }   // Arc'd, built once per config
impl Galaxy {
  pub fn new(cfg: StarsConfig) -> Result<Arc<Self>>;
  pub fn census(&self, t: f64) -> Result<Census>;
  pub fn star_formation_rate(&self, t: f64) -> f64;
  pub fn timeline(&self) -> Vec<EraSpan>; pub fn era_at(&self, t: f64) -> Result<EraSpan>;
  pub fn rates_at(&self, t: f64) -> BTreeMap<EventKind, f64>;
  pub fn events_between(&self, seed: u64, t0: f64, t1: f64, q: &EventQuery) -> Result<EventBatch>;
  pub fn severe_events_between(&self, seed: u64, t0: f64, t1: f64, obs: &Observer, planet: &PlanetShield) -> Result<SevereBatch>;
  pub fn danger_radius_pc(&self, kind: EventKind, planet: &PlanetShield, beamed: bool) -> f64;
  pub fn local_stars(&self, seed: u64, t: f64, radius_pc: f64, obs: &Observer) -> Result<Vec<LocalStar>>;
  pub fn sky_report(&self, seed: u64, t: f64, obs: &Observer, planet: &PlanetShield, limit_mag: f64, nearby_pc: f64) -> Result<SkyReport>;
  pub fn night_sky(&self, ...) -> Result<NightSkyPerception>;   // what agents may perceive
}
pub fn radiation_at_planet(hard_erg, cr_erg, d_pc, duration_s, beamed, planet) -> Result<RadiationReport>;
pub fn fluence_j_m2(e_erg: f64, d_pc: f64) -> Result<f64>;
// stateful driver
impl StarsState { pub fn new(..) -> Result<Self>; pub fn advance(&self, g: &Galaxy, dt_yr: f64, max_d: f64, limit: usize)
                  -> Result<(StarsState, AdvanceReport)>; }   // serde Serialize/Deserialize, version = 2
```
Events emitted to the world event log (**[NEW]** — Python only returns them): `StarsEvent::Transient(TransientEvent)`
for every listed event, `StarsEvent::SevereRadiation{event_id, severity, fluence, ozone_depletion, uvb_multiplier,
surface_dose_gy, cosmic_ray_boost, cosmic_ray_delay_yr, ozone_recovery_yr}` consumed by `cataclysms`/`weather`/
biosphere, `StarsEvent::EraChanged{from,to}`, and **[NEW]** `StarsEvent::HostStarStageChanged{from,to,t}` and
`HabitableZoneShift` for the planet's own star (see 8).

---

## 5. Dependencies and cross-cutting needs

- **No upstream physics dependency**: stars is a leaf. Consumers: `orbits` (host-star L, M, R, Teff — the Python
  integration check reports a luminosity "gap" between the two modules; in Rust `orbits` must call
  `star_state` for its host star, single source of truth), `cataclysms` (severe events → impacts on biosphere),
  `weather`/climate (insolation = L/a², UVB multiplier, ozone loss), `clock_tides` (system spec), perception layer
  (night_sky for agents), biosphere (radiation doses).
- **RNG**: the subsystem does not use a sequential RNG at all — it uses *counter-based hashing* (BLAKE2b of a
  structured key). Rust should expose this as a shared `HashRng::uniforms(key: &[KeyPart]) -> [f64; 6]` in the core
  crate so other subsystems can use the same order-independent scheme. Domain-separation strings used here: "cell",
  "event", "scheduled", "count", "star". Recommend prefixing with a subsystem tag "stars" in the Rust canonical
  scheme, behind a `compat_python` feature that reproduces the exact Python byte strings.
- **Time base**: cosmic years since the Big Bang, f64. The world clock (seconds/ticks since a planetary epoch) must map
  to it via a fixed offset `t_cosmic = epoch_cosmic_yr + world_seconds / YEAR`; the residual mechanism (or a
  double-double, see 8) is required because the stars subsystem may sit at t ≈ 1e20 while the world steps by days.
- **IDs**: event ids are stable strings derived from (kind, stream, tile, cell, j); local star ids "shell:k". Rust:
  keep a typed `EventId{kind, stream, tile: u32, cell: i64, j: u8}` with `Display` producing the Python string.
- **Ledger**: severe history (cap 200) → in Rust, push into the world event ledger instead and keep only a ring for
  the report.
- **Config**: StarsConfig is part of the world seed/config; Galaxy precompute (~1701 + 1401×12 table nodes, 48×~30
  entries) built once at world creation.

---

## 6. Invariants and test cases to port

Stellar:
1. T_NOW within 1% of 13.8e9; CMB(T_NOW)=2.7255; CMB(3.8e5) ≈ 3000 ±20%; redshift(T_NOW)=0 (1e-9);
   time_of_ln_scale∘ln_scale_factor = id at 1e9, T_NOW, 1e12, 1e50, 1e200 (1e-9); CMB(1e200) == 0.
2. Sun at 4.57e9: MS, L = 0.9965 (±3%), Teff 5770 (±2%), R 0.999, HZ 0.9518–1.3712 AU, long_lived; t_MS(1)=1e10;
   at age 4e7+1e6: L ≈ 0.71 (±3%); remnant mass 0.569 (≈0.57 ±6%).
3. Luminosity strictly increasing, lifetime strictly decreasing on 301 log-spaced masses 0.08–150.
4. L(2.06) ≈ 25.4 ±35%; t_MS(0.1) = 6e12 ±1%; t_MS(0.12) > 1e12; t_MS(20) < 1.2e7.
5. M_ch = 1.4575; R_WD(0.6) ≈ 0.0128 ±8%; r_s(1) = 2.953 km; T_H(1) = 6.17e-8 K ±0.5%; t_H(1) = 2.1e67 yr ±2%.
6. Remnants: 0.3 → helium core; 1.0 → WD; 7.9 → mass < M_ch; 12 → NS; 35 → BH; 100 → direct collapse;
   200 @ z=1e-4 → none.
7. WD at 1.3e10 (1 Msun): kind white_dwarf, not ordinary, no fusion, HZ not long-lived.
8. 1 Msun, birth 1e9: 1e10 yr after death L in (1e-6, 1e-3) [actual 3.0e-5, Teff 3753, mass 0.569]; at age 1e30:
   black_dwarf with Teff in (0.03, 0.12) K (proton heating); at 1e41: decayed; with stable protons at 1e41: black_dwarf.
9. BH 10 Msun formed 1e10: at 1e11 growing_or_stable, evap start > T_NOW; mid-life mass = 10·0.5^(1/3) (1e-6);
   at 1e72 evaporated.
10. Default birth lets objects die: star_state(30, 1e100) → evaporated; star_state(1, 1e40) → decayed; birth −1 → error.
11. Proton decay applied once (3 points, 1e-6). Brown dwarf 0.05: decayed at 1e45, mass < 0.05 at 1e37, unchanged with
    stable protons.
12. Giant-branch mass loss: 1 Msun at 99.9% of RG: 0.7 < M < 0.95; MS mass exactly 1.0.
Per-stage reference, 1 Msun mid-stage (L, Teff, R, M): preMS (2.25, 5194.8, 1.852, 1); MS (1.0391, 5794.2, 1.0116, 1);
subgiant (3.8115, 5050.5, 2.550, 0.99999); red_giant (11.407, 4617.0, 5.279, 0.9725); core_helium (50, 5300, 8.387,
0.7366); AGB (99.010, 3140.7, 33.61, 0.5941); PN (4552, 100000, 0.2248, 0.5690).
NS 15 Msun 1e6 yr after death: mass 1.38, L 2.215e-3, Teff 3.015e5. BH 30 Msun 1e6 yr after death: 7.5 Msun,
r_s 22.15 km, T_H 8.23e-9, evap end 8.84e69. BD 0.05 at 1e9: L 5.623e-5, Teff 1580.6.

Population: IMF number(8,150) in (0.008, 0.014); 20000 draws (u≥…, lo 0.08) within [0.08,150], share ≥8 Msun within
45% of expected; MW today 3e10<M*<8e10, 5e10<N*<4e11, 2e10<L<8e10, 5e9<WD<2e10, 3e8<NS<2e9, 5e7<BH<5e8;
SFR no wall; peak 2.5–4.5 Gyr; stars(1e13) > stars(1e15); WD(1e15) > 0.5 WD(1e13); stars(5e13) > 1.

Events: rates today in ranges CC 0.008–0.03, Ia 0.002–0.01, LGRB 1e-6–1e-4, SGRB 3e-6–5e-5, TDE 1e-5–2e-4;
CC within 10 pc per Gyr 0.1–2.0; determinism & order independence (identical output after unrelated queries; different
seed → different ids); exact interval additivity (left ∪ right = whole, disjoint); count within 5√N of expectation
(2e5 yr, CC, limit 20000, complete); radius filter is a subset; huge skip fast; events belong to the galaxy (observer
moved 1 pc); severe search finds LGRBs beyond 300 pc (>5 over seeds 0–5 in 1e9 yr) and matches a direct search
exactly; observer at 60 kpc sees all CC ≥ 29999 pc; central flash: exactly one event in [end/2, 2 end), none after;
direct-collapse share = number(40,150)/number(8,150) ±1%. Reference: seed 7, [T_NOW, T_NOW+2000): 35 events
(expected CC 31.98, Ia 8.37, direct 3.69); first id "core_collapse_supernova:b:2154:203176:0" at 13797085548.1569 yr,
11107.25 pc (Python-compat mode only).

Radiation, eras, sky, state: see 3.3, 3.6, 3.7, 3.8 anchors; outputs JSON-safe (no NaN/Inf) at T_NOW, 1e15, 1e60,
1e150; read-only tables; bad input rejected (NaN everywhere, negative mass, BH mass 0, t_yr −5).

---

## 7. Known bugs / quirks in the Python version (all 62 tests pass) and the Rust resolution

- **B1 Seed formatting in hashes.** Keys are built with Python `str()`, so seed 1 and 1.0 give different universes, and
  any non-integer seed depends on Python float repr. Rust: `seed: u64` only; canonical key encoding (length-prefixed
  binary parts) in native mode; byte-exact `"{}|…"` strings only in `compat_python`.
- **B2 `kind` duplicates `stage` for remnants** (`kind = "black_dwarf"`), and for black holes `teff_k` holds the
  Hawking temperature. Rust: `ObjectKind` enum + separate `hawking_temperature_k`; `teff_k` = blackbody temperature of
  the horizon-area emitter only if explicitly requested.
- **B3 Luminosity mismatch with `orbits`** (integration_check "stars<->orbits" gap). Resolve by making stars the only
  stellar-luminosity provider.
- **B4 Discontinuities at stage boundaries**: Teff jumps subgiant end (0.75 tm) → red giant 4800 K; red giant tip →
  core helium (L drops from 2400+ to 50); PN → WD (L 8000 M_WD → Mestel at 1e5 yr). Physical for the helium flash, but
  the radius and HZ jump instantly. Rust: keep for fidelity, but emit `HostStarStageChanged` so climate can react;
  optionally [NEW] smooth with short blending windows.
- **B5 Pair-instability window 140–260 Msun is cut by M_MAX = 150.** Keep but make M_MAX config if the IMF top is raised.
- **B6 BH final-flash rate treats all stellar BHs as 10 Msun** and ignores the per-bin remnant masses used by the census
  (whose BH counts drop per bin at their own evaporation end). Rust: derive the flash rate from the remnant bins
  (Σ per·formed density convolved with each bin's lifetime) so census and events agree.
- **B7 `formed_between` midpoint shortcut** for (b−a) < 1e-3 b is not additive with the table path. Only census and
  sky are affected (events use the rate table). Rust: integrate the piecewise-linear table exactly (or Kahan sums).
- **B8 local_stars density** uses the fixed 300 pc scale height and *all mass ever formed* (formed_total) and a
  mass-independent geometry, while sky_report uses mass-dependent heights 300/150/60 — massive local stars are
  over-represented in local_stars relative to the statistical sky. Also stars never move, so the 100-pc neighbourhood is
  frozen for billions of years. Rust: per-mass vertical density in local sampling, and [NEW] neighbourhood turnover.
- **B9 `_place` shadows `side`** (tile side reused as z-sign); harmless but confusing — use distinct names.
- **B10 Uniform-density slab vs exponential disk.** sky_report counts visible stars with a uniform slab of half-thickness
  h and density n/(2h), while events use a two-sided exponential profile (within_fraction). Two different vertical
  models of the same disk; Rust may unify on the exponential profile [NEW] behind a compat flag.
- **B11 WD IFMR small jump at 3.6 Msun** (0.8572 → 0.8562). Harmless.
- **B12 Metallicity only affects remnants**, not L or lifetimes.
- **B13 HZ has no Teff dependence** and is computed for non-stars (BH HZ at 1e-28 AU). Rust: `Option<HabitableZone>`
  for objects with L <= 0, Teff-aware edges (8).
- **B14 `black_hole_state` status "growing_or_stable"** while no accretion exists. Rename `Stable`; [NEW] accretion.
- **B15 `star_state` for m < 0.08 accepts m ≤ 0.01** (below the IMF floor and deuterium limit), giving planet-mass
  "brown dwarfs". Rust: < DEUTERIUM_LIMIT → error or `Planemo` kind [NEW].

---

## 8. Improvements and inventions

1. **Typed, precomputed Galaxy object** instead of LRU caches keyed by JSON text: `Arc<Galaxy>` built once per
   `StarsConfig` (immutable), passed explicitly. Read-only tables become `static` arrays.
2. **Host-star object [NEW]**: `HostStar { mass_initial, z, birth_yr }` attached to a planetary system; per world tick
   evaluate `star_state` lazily and cache by stage span; emit `HostStarStageChanged` and `InsolationChanged` when
   L changes by > 0.1%. Provide `insolation_w_m2(a_au) = L·L_SUN/(4π (a·AU)²)` and
   `equilibrium_temperature_k(a_au, albedo) = (L·L_SUN(1−A)/(16πσ (a·AU)²))^0.25` (uses SIGMA_SB).
3. **Teff-dependent habitable zone [NEW]** (Kopparapu et al. 2014, 1 Earth mass), S_eff = S☉ + aT + bT² + cT³ + dT⁴
   with T = Teff − 5780 K, valid 2600–7200 K (clamp outside), d = sqrt(L/S_eff):
   runaway greenhouse (inner): S☉=1.107, a=1.332e-4, b=1.580e-8, c=−8.308e-12, d=−1.931e-15;
   maximum greenhouse (outer): 0.356, 6.171e-5, 1.698e-9, −3.198e-12, −5.575e-16;
   recent Venus (optimistic inner): 1.776, 2.136e-4, 2.533e-8, −1.332e-11, −3.097e-15;
   early Mars (optimistic outer): 0.320, 5.547e-5, 1.526e-9, −2.874e-12, −5.011e-16.
   (Verify coefficients against the paper before freezing.) Keep the Python S_eff = 1.1/0.53 model as `HzModel::Kasting93`
   for compatibility; default `HzModel::Kopparapu14`.
4. **Continuously habitable zone [NEW]**: intersection of HZ over [t, t+Δ] from the schedule (needed by the biosphere
   to ask "has this orbit been habitable for 4 Gyr?").
5. **Stellar activity [NEW]**: XUV luminosity for atmospheric escape: L_X/L_bol = 1e-3.13 saturated for
   t < t_sat = 1e8 (m/1)^-1 yr, then ∝ (t/t_sat)^-1.5 (Jackson et al. 2012-style); M-dwarf flare rate as a Poisson
   process using the same hash scheme ("flare" domain). Feeds the planet's atmosphere and radiation budget.
6. **Tidal locking hint [NEW]** — leave to `orbits`, but expose stellar mass/radius/age for it.
7. **Metallicity in L and t_MS [NEW]** (optional SSE-like scaling, Tout et al. 1996 / Hurley et al. 2000): behind a
   feature flag; default reproduces Python.
8. **Binary companions [NEW]**: the sky and population are single-star; a minimal binary fraction (≈ 0.5 for FGK,
   Raghavan et al. 2010) only for local_stars and the host system.
9. **Double-double cosmic clock [NEW]**: `CosmicTime { hi: f64, lo: f64 }` replaces the residual hack; `advance` adds
   exactly; events query on `hi+lo` rounded only at the leaf.
10. **Exact event identity** as a typed struct; the opaque observer id becomes a keyed hash with a per-world secret so
    agents cannot reverse-map ids to kinds (perception hygiene — the reason night_sky exists).
11. **Perception API** `perceive_sky(observer_agent, instrument: NakedEye | Telescope{limit_mag}, cloud_cover)` [NEW]:
    combine `night_sky` with weather (clouds, day/night, light pollution) so agents only see what their senses allow.
12. **Neighbourhood turnover [NEW]**: re-key local_stars every ~ 2.5e8 yr galactic orbit epoch with a smooth fade
    (stars drift ~ 20 km/s ≈ 20 pc/Myr) so a 100-pc neighbourhood is replaced after ~5 Myr; ids include the epoch.
13. **Error type** `StarsError { InvalidInput{field}, UnknownKind, TimeNotFinite, UnsupportedVersion }`.
14. **Parallelism**: plan execution per tile is embarrassingly parallel (rayon) as long as the final sort is kept.

## Dropped
- `ERA_LABELS_RU` / `era_label_ru` field: Russian prose labels for eras (prose/localisation only).
- `save_state`/`load_state` file I/O: replaced by the world's serde snapshot; keep only the JSON-safety and version
  checks as invariants.
- `Scope.test_standard_library_only` and `Speed` tests: Python-packaging policing; replace with Rust benches.
- `physics/integration_check` Russian report lines: only the cross-check facts (B3) are kept.
