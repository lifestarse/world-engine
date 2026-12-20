# P5 — Cataclysms subsystem (impacts, volcanism, quakes, disasters and their rates)

Source studied (read-only): \`engine/physics/cataclysms/\` — \`__init__.py\`, \`physics.py\` (372 lines), \`planet_input.py\` (171), \`catalog.py\` (469), \`chains.py\` (469), \`world.py\` (411), \`test_cataclysms.py\` (603, 59 tests, **all pass** on the Python version, 32 s).
External users of this module: \`sim/physics_link/checks.py\` re-exports formulas (\`mmi_at\`, \`quake_rate_above\`, \`vei_rate_above\`, \`ash_thickness_m\`, \`wave_death_share\`, \`KIND_WEIGHT\`, \`KIND_MAX_MW\`, \`EARTH_BOUNDARY_WEIGHT\` …) for \`sim/hazards/ground.py\` (local ground hazards, aftershocks — separate subsystem, see §5); \`physics/integration_check/adapters.py::make_cataclysm_planet\` builds the planet input from the star/orbit/climate modules.

Nothing in this subsystem is LLM/prose related. All of it is world mechanics and is specified below. Only Russian-language error strings and the docstrings are dropped.

---

## 1. Purpose and scope

The subsystem simulates **rare, large, mostly exogenous disasters** on one planet, as a *deterministic, seed-addressable schedule* plus *causal consequence chains* plus *point queries*:

1. **Schedule.** For every kind of cataclysm, a magnitude–frequency law (truncated Gutenberg–Richter, VEI frequency table, impactor size–frequency, flare N(>E)∝1/E, supernova volume rate, …) is split into *tiers* (magnitude bands). Each tier lays events into fixed-length time *buckets*; the contents of a bucket depend only on \`(seed, tier key, bucket index)\` — never on query order. Any time span (past or far future, up to 10^9 years) can be queried lazily.
2. **Event filling.** Each event gets a location (from plate boundaries, volcano list, region populations, uniform sphere…), physical parameters (Mw, VEI, impactor body/density/velocity/angle, energy, crater, SO2, …) and a set of *precursors* (observable signs with lead time, radius, reliability).
3. **Causal chain.** Each event expands into a DAG (actually a list with \`cause\` pointers) of *nodes*: primary effect (shaking, blast, ash, …) → tsunami → dust veil / cooling → crop failure → famine → refugees → war → state collapse → knowledge loss, plus runaway greenhouse. Each node has a time window, a spatial *field* type, the share of world population it touches and a death share inside its footprint. Population-level losses only; the module **never decides an individual's fate**.
4. **Point hazard.** \`hazard(lat, lon, t)\` returns the active channels (intensity levels), a constant-intensity death *hazard rate* per year at that point and time (integrating to exactly the node's death share over the node window), daily death risk, causes.
5. **Signs.** \`signs(lat, lon, t)\` returns coarse, ambiguous observable signs (no kind/time/place of cause), mixing true precursors and seeded false alarms — a *perception* mechanic for agents.
6. **Baseline climate.** A slow Milankovitch-like glacial index → temperature anomaly and sea level; ice-age onset events.
7. **Skip.** Cheap summary of a long period (count by kind, worst event, mean annual deaths) with automatic magnitude cut-off.
8. **Persistence.** The whole state is \`(version, seed, planet input, tech epochs, forced events)\`; everything else is derived.

Kinds (14): \`earthquake, volcano, impact, flare, supernova, ice_age, drought, greenhouse, pandemic, crop_blight, nuclear_war, reactor_accident, engineered_epidemic, station_fall\`.

Time: **years from world start** (f64). Coordinates: degrees (lat −90..90, lon any, normalised −180..180 where generated). Distances: great-circle km on a sphere of \`planet.radius_km\`.

---

## 2. Data model (Rust sketches)

### 2.1 Constants (physics.rs)

\`\`\`rust
pub const G0: f64 = 9.80665;                 // m/s^2
pub const J_PER_MT: f64 = 4.184e15;          // J per megaton TNT
pub const J_PER_KT: f64 = 4.184e12;
pub const R_EARTH_KM: f64 = 6371.0;
pub const SECONDS_PER_YEAR: f64 = 365.25 * 86400.0;
pub const DAY_YEARS: f64 = 1.0 / 365.25;
pub const HOUR_YEARS: f64 = DAY_YEARS / 24.0;
pub const RUNAWAY_LIMIT_W_M2: f64 = 282.0;   // absorbed-flux limit for moist runaway greenhouse
\`\`\`

### 2.2 Planet input (validated)

\`\`\`rust
pub struct PlanetInput {
    pub radius_km: f64,          // >0, default 6371
    pub g: f64,                  // m/s^2 >0, default 9.80665
    pub ocean_fraction: f64,     // 0..=1, default 0.71
    pub ocean_depth_m: f64,      // >=0, default 3700
    pub star: StarInput,
    pub glacial_sensitivity: f64,// multiplier on glacial cooling, default 1.0
    pub boundaries: Vec<PlateBoundary>,
    pub volcanoes: Vec<Volcano>,
    pub regions: Vec<Region>,    // at least 1, unique ids
}
pub struct StarInput { pub activity: f64 /*1.0*/, pub flux_w_m2: f64 /*1361*/, pub albedo: f64 /*0.3*/ }

pub enum BoundaryKind { Subduction, Collision, Transform, Ridge }
pub struct PlateBoundary {
    pub id: String,
    pub kind: BoundaryKind,
    pub a: (f64, f64), pub b: (f64, f64),  // (lat, lon) endpoints; the boundary is the great-circle arc a→b
    pub rate_mm_yr: f64,                    // convergence/slip rate
    // derived on validation:
    pub weight: f64,                        // = arc_length_km(radius) * rate_mm_yr * KIND_WEIGHT[kind]   (km*mm/yr)
}
pub enum VolcanoKind { Arc, Caldera }       // anything else is just "not caldera"
pub struct Volcano { pub id: String /*default "v{i}"*/, pub kind: VolcanoKind /*default Arc*/, pub lat: f64, pub lon: f64 }

pub struct Region {
    pub id: String,
    pub lat: f64,          // -90..=90
    pub lon: f64,
    pub population: f64,   // >=0 (persons)
    pub radius_km: f64,    // >0, default 500 (region modelled as a planar disc of this radius)
    pub elev_m: f64,       // default 100 (typical elevation)
    pub coast_km: f64,     // default 200 (typical distance to coast)
    pub storage_years: f64,// default 0.25 (food storage in years of consumption)
}
\`\`\`
Validation: every numeric must be finite (bool is not a number); errors name the field.

Tables:
\`\`\`
KIND_WEIGHT  = {subduction: 1.0, collision: 0.25, transform: 0.2, ridge: 0.03}
KIND_MAX_MW  = {subduction: 9.6, collision: 8.6, transform: 8.0, ridge: 7.0}
EARTH_BOUNDARY_WEIGHT = 5.0e6        // Σ length*rate*weight for Earth, km*mm/yr
\`\`\`

### 2.3 Technology epochs (from society subsystem)

\`\`\`rust
pub struct TechEpoch {
    pub t0: f64, pub t1: f64,      // [t0, t1) years, t0 < t1; epochs sorted by t0, must not overlap
    pub warheads: u32,             // default 0
    pub warhead_kt: f64,           // default 0
    pub war_risk: f64,             // nuclear wars per year (given warheads > 0), default 0
    pub reactors: u32,             // default 0
    pub stations: u32,             // orbital stations, default 0
    pub station_mass_t: f64,       // default 0
    pub biolab: f64,               // bio-lab capacity index, default 0
    pub grid: f64,                 // power-grid index, default 0 (stored, unused by Python logic)
    pub spread_km_yr: f64,         // epidemic travel speed, default 1000
    pub pop_scale: f64,            // default 1.0 (stored, unused)
    pub telescopes: bool,          // sky survey; improves impact warning; default false
}
// tech_at(t): the epoch containing t, else DEFAULT epoch (all defaults above).
\`\`\`

### 2.4 Events

\`\`\`rust
pub enum Kind { Earthquake, Volcano, Impact, Flare, Supernova, IceAge, Drought, Greenhouse,
                Pandemic, CropBlight, NuclearWar, ReactorAccident, EngineeredEpidemic, StationFall }

pub struct Event {
    pub id: EventId,          // see §5 id grammar
    pub kind: Kind,
    pub tier: TierKey,        // tier key, "forced" or "orbital"
    pub scale: u8,            // 1..=5 severity class (forced default 3)
    pub t: f64,               // years
    pub source: String,       // boundary id / volcano id / body kind / region id / "star" / "sky" / "orbit" / "carbon" / "war" / "free"
    pub lat: f64, pub lon: f64,
    pub params: EventParams,  // typed per kind (below)
    pub precursors: Vec<Precursor>,
    lookback: Option<f64>,    // internal; years the hazard query must look back for this tier
}

pub enum EventParams {
    Earthquake { mw: f64, boundary: BoundaryKind, depth_km: f64 /*10..40*/, offshore: bool, thrust: bool,
                 rupture_km: f64, slip_m: f64, energy_j: f64 },
    Volcano    { vei: f64, volume_km3: f64, so2_mt: f64, supervolcano: bool /*vei>=8*/ },
    Impact     { diameter_km: f64, body: Body, density: f64 /*kg/m3*/, velocity_km_s: f64, angle_deg: f64,
                 ocean: bool, airburst: bool, energy_j: f64, energy_mt: f64, transient_km: f64,
                 burst_km: f64 /*airburst height or 0*/, crater_km: f64 /*0 if airburst*/ },
    Flare      { energy_j: f64 },
    Supernova  { distance_pc: f64, ozone_loss: f64, dose_gy: f64, radiation_death: f64 },
    IceAge     { cooling_k: f64, duration_years: f64 /*default 20000*/ },
    Drought    { deficit: f64 /*0..1*/, duration_years: f64, radius_km: f64 },
    CropBlight { loss: f64, duration_years: f64, radius_km: f64 },
    Greenhouse { gtc: f64, warming_k: f64, forcing_w_m2: f64, runaway: bool, runaway_margin_w_m2: f64,
                 duration_years: f64 /*default 1e5*/, runaway_warming_k: Option<f64>, runaway_onset_years: Option<f64> },
    Pandemic   { r0: f64, attack: f64, ifr: f64, mortality: f64, speed_km_yr: f64, duration_years: f64 },
    EngineeredEpidemic { severity: f64, r0: f64, attack: f64, ifr: f64, mortality: f64, speed_km_yr: f64, duration_years: f64 },
    NuclearWar { share_used: f64, warheads_used: u32, warhead_kt: f64, total_mt: f64,
                 targets: Vec<(f64,f64)>, soot_tg: f64, strikes_per_target: u32 },
    ReactorAccident { severity: f64, exclusion_km: f64, contamination_km: f64 },
    StationFall { severity: f64, mass_t: f64, energy_j: f64, surviving_t: f64, footprint_km: f64 },
}
pub enum Body { Comet, Iron, Stone }

pub struct Precursor {
    pub sign: Sign,
    pub lead_years: f64,
    pub radius_km: Option<f64>,  // None = whole planet
    pub strength: f64,           // = effective reliability
}
pub enum Sign { GroundTremor, WellWaterChange, GroundSwell, SkyAnomaly, UnusualSeasons, PoorFields,
                RumorsOfSickness, PoliticalTension, OfficialWarnings }
\`\`\`

### 2.5 Tiers

\`\`\`rust
pub struct Tier {
    pub key: String,          // e.g. "eq0", "vo3", "im4", "nuar1_t0.0"
    pub kind: Kind,
    pub lo: f64, pub hi: f64, // magnitude band in the tier's variable x
    pub scale: u8,
    pub survivor: Survivor,   // decreasing function N(>x) per year (before factor)
    pub factor: f64,          // multiplicative scaling of the survivor (planet/epoch)
    pub rate: f64,            // events/yr = (S(lo) - S(hi)) * factor
    pub bucket_years: f64,    // 10^max(0, ceil(log10(1/rate)))  (1.0 if rate <= 0)
    pub lookback: f64,        // max(CHAIN_TAIL_YEARS=200, explicit lookback or LOOKBACK_BY_SCALE[scale])
    pub tech_window: Option<(f64,f64)>, // Some(t0,t1) for technogenic tiers
}
LOOKBACK_BY_SCALE = {1: 3, 2: 40, 3: 150, 4: 400, 5: 3000}   // years
\`\`\`

### 2.6 Chains

\`\`\`rust
pub enum Channel { Shaking, Wave, Ash, Blast, Radiation, Uv, Cold, Drought, CropFailure, Heat, Disease,
                   Debris, Cooling, Hunger, Displacement, War, StateCollapse, KnowledgeLoss, ColdBaseline }
pub enum NodeKind { /* each event Kind */, Tsunami, DustVeil, CropFailure, Famine, Refugees, War,
                    StateCollapse, KnowledgeLoss, RunawayGreenhouse }

pub enum Field {
    Global  { peak: f64, death: f64 },
    Radial  { r_km: f64, peak: f64, death: f64 },              // Gaussian exp(-(d/r)^2), cut at 2.5 r
    Spread  { peak: f64, death: f64, speed_km_yr: f64 },        // global, arrival delay d/speed
    Mmi     { mw: f64, rupture_km: f64, r_eq_km: f64, standoff_km: f64, depth_km: f64 },
    WaveQuake  { mw: f64, deep_m: f64 },
    WaveImpact { transient_km: f64, deep_m: f64 },
    Ash     { volume_km3: f64 },
    Blast   { yield_kt: f64, height_km: f64 },
    Targets { targets: Vec<(f64,f64)>, yield_kt: f64, strikes: u32 },
}

pub struct Losses { deaths: f64, displaced: f64, crops: f64, infrastructure: f64, knowledge: f64 } // each 0..1
// LOSS_KEYS = deaths, displaced, crops, infrastructure, knowledge

pub struct ChainNode {
    pub id: String,           // "{event_id}/{node_kind}"
    pub kind: NodeKind,
    pub event: EventId,
    pub cause: Option<String>,// id of causing node (None for primary)
    pub t_start: f64, pub t_peak: f64, pub t_end: f64,
    pub lat: f64, pub lon: f64,
    pub channel: Channel,
    pub peak: f64,            // headline magnitude (units depend on channel)
    pub field: Field,
    pub pop_share: f64,       // share of world population inside the node footprint (0..1)
    pub losses: Losses,       // losses.deaths = mean death share *inside the footprint*
}
pub struct Chain {
    pub event: EventId, pub kind: Kind, pub t: f64, pub scale: u8, pub lat: f64, pub lon: f64,
    pub stages: Vec<NodeKind>,  // node kinds in order
    pub nodes: Vec<ChainNode>,
    pub precursors: Vec<Precursor>,
    pub world_losses: Losses,   // world-level shares (see §3.9 _finish)
    pub t_end: f64,             // max node t_end
}
\`\`\`

### 2.7 Query outputs

\`\`\`rust
pub struct Site { pub coast_km: f64, pub elev_m: f64 }
pub struct ActiveNode { node: String, kind: NodeKind, channel: Channel, level: f64, death_share: f64, death_rate_per_year: f64 }
pub struct Hazard {
    t, lat, lon, detail: Detail /*Near|Far*/, site: Site,
    channels: BTreeMap<Channel, f64>,          // max level per channel (+ ColdBaseline)
    death_rate_per_year: f64,                  // Σ node rates
    death_risk_per_day: f64,                   // 1 - exp(-Σ rate*min(1 day, remaining))
    by_cause: BTreeMap<NodeKind, f64>,         // Σ rate per node kind (rate > 0 only)
    active: Vec<ActiveNode>,                   // sorted by (-rate, node id)
    baseline: Baseline,
}
pub struct Baseline { glacial_index: f64, temp_anomaly_k: f64 /*<=0*/, sea_level_m: f64, glacial: bool }
pub struct SignReading { sign: Sign, strength: f64 /* one of 0.2,0.4,0.6,0.8,1.0 */ }
pub struct SkipSummary { t0, t1, min_scale: u8, auto_scale: bool, count: usize,
    by_kind: BTreeMap<Kind, usize>, worst: Option<(EventId, Kind, f64 /*t*/, f64 /*deaths*/)>,
    expected_below: f64, mean_annual_deaths: f64, events_over_1pct: usize }
\`\`\`

---

## 3. Algorithms

### 3.1 Geometry helpers

- \`to_xyz(lat,lon) = (cos la cos lo, cos la sin lo, sin la)\`; \`from_xyz\` normalises and returns \`(asin(clamp(z/n)), atan2(y,x))\` in degrees.
- \`distance_km\` = haversine: \`a = sin²(Δφ/2) + cosφ1 cosφ2 sin²(Δλ/2)\`, \`d = 2R asin(min(1, √a))\`.
- \`along_arc(a, b, f)\` = slerp between unit vectors; if angle < 1e-9 return a.
- Sphere-uniform point: \`lat = asin(2u-1)\` (deg), \`lon = U(-180,180)\` (2 draws: u then lon).
- Region stencil (5 points for averaging a field over a region): \`k = 0.6*radius_km/111.2\` deg, \`c = max(0.2, cos lat)\`; points \`(la,lo), (min(89.9,la+k),lo), (max(-89.9,la-k),lo), (la,lo+k/c), (la,lo-k/c)\`.
- \`disc_overlap(d, r1, r2)\`: planar lens area; 0 if d ≥ r1+r2; π·min(r1,r2)² if d ≤ |r1−r2|; else standard \`r1²acos(..) + r2²acos(..) − ½√((−d+r1+r2)(d+r1−r2)(d−r1+r2)(d+r1+r2))\` (acos args clamped, sqrt arg ≥ 0).
- \`ring_overlap(r, d, R)\`: fraction of circle of radius r (centred at source) lying inside disc radius R at distance d: 1 if d+r ≤ R; 0 if r ≥ d+R or d ≥ r+R or d ≤ 0; else \`acos(clamp((d²+r²−R²)/(2dr)))/π\`.

### 3.2 Physics formulas (pure functions; keep citations)

**Earthquakes**
| fn | formula | source |
|---|---|---|
| moment_from_mw | \`10^(1.5 Mw + 9.1)\` N·m | Hanks & Kanamori 1979 |
| energy_from_mw | \`10^(1.5 Mw + 4.8)\` J | Gutenberg–Richter energy relation |
| rupture_length_km | \`10^(-2.477 + 0.585 Mw)\` | Strasser et al. 2010 (subduction interface) |
| rupture_width_km | \`10^(-0.882 + 0.351 Mw)\` | Strasser et al. 2010 |
| mean_slip_m | \`M0 / (μ · L·W·1e6)\`, μ = 4.0e10 Pa | |
| quake_rate_above | \`10^(8.2 − Mw) · exp(−10^(1.5(Mw − 9.0)))\` /yr (Earth) | truncated (tapered) G-R; ≈15.8/yr ≥7, ≈1/yr ≥8, ≈1/20 yr ≥9 |
| mmi_at | \`clamp(1.5 Mw − 3.5 log10(max(r,5)) + 3.0, 1, 12)\` | crude attenuation |
| radius_for_mmi | \`10^((1.5 Mw + 3.0 − mmi)/3.5)\` km | inverse of above |
| rupture_equivalent_radius_km | \`√(L·W/π)\` | |
| mmi_death_share | 0 if mmi < 6 else \`min(1, 10^(0.75 (mmi − 12)))\` | |

**Tsunami**
| fn | formula |
|---|---|
| shallow_wave_speed | \`√(g · max(h,0))\` m/s (≈ 713 km/h at 4000 m) |
| tsunami_arrival_years | \`d·1000 / speed / SECONDS_PER_YEAR\`; ∞ if speed ≤ 0 (Chile→Japan 16000 km ≈ 22 h) |
| green_factor | \`(max(deep, shore)/shore)^0.25\`, shore = 10 m (Green's law) |
| quake_tsunami_coast_m(mw,d,deep=4000) | \`source = 0.5·slip(mw)\`; \`L = rupture_length\`; \`r = max(d, L/2)\`; \`spread = √((L/2)/r)\`; \`damping = exp(−r/15000)\`; result \`source·green(deep)·spread·damping\` |
| impact_tsunami_coast_m(Dtc_km,d,deep=4000) | \`a0 = min(deep, 0.14·Dtc·1000)\`; \`rc = Dtc/2\`; \`r = max(d, rc)\`; \`min(300, a0·(rc/r)·green(deep))\` |
| wave_death_share(wave, elev) | \`e = wave − max(elev,0)\`; 0 if e ≤ 0.5 else \`min(0.6, 0.015 e)\` |

**Volcanoes**
- \`VEI_RATE_POINTS = [(4,0.1),(5,0.02),(6,0.01),(7,0.001),(8,2e-5),(8.8,1e-6)]\` eruptions/yr ≥ VEI on Earth. \`vei_rate_above(v)\`: v ≤ 4 → 0.1; piecewise linear in log10(rate) between points; v > 8.8 → 1e-6.
- \`vei_volume_km3 = 10^(vei − 5)\` (VEI 6 = 10 km³).
- \`eruption_so2_mt = 17·(V/10)^0.6\` (Pinatubo 10 km³ → 17 Mt).
- \`ash_scale_km = 20·V^(1/3)\`; \`ash_thickness_m(V,d) = (V/(2π rs²))·1000·exp(−max(d,0)/rs)\` (volume-conserving exponential thinning: ∫ 2πr t(r) dr = V — test).
- \`ash_radius_km(V, min_m=0.001) = rs·ln(t0/min_m)\` if t0 > min_m else 0.
- \`pyroclastic_radius_km = 8·V^(1/3)\`.

**Impacts**
- \`impact_rate_above(D_km) = 1.4e-6 · D^-2.15\` /yr (1 km every ~700 kyr; 10 km ~100 Myr; 50 m ~1–3 kyr).
- \`impact_energy_j = ½ · (π/6 ρ D³) · v²\`.
- \`transient_crater_m(D,v,ρ, ρt=2700, g, θ=45°) = 1.161 (ρ/ρt)^(1/3) D^0.78 v^0.44 g^-0.22 sin(θ)^(1/3)\` (Collins, Melosh & Marcus 2005).
- \`final_crater_km(Dtc_m, complex_from=3.2)\`: \`dt = Dtc/1000\`; simple = 1.25 dt; if simple < 3.2 → simple, else \`1.17 dt^1.13 / 3.2^0.13\` (Collins et al. 2005).
- \`is_airburst(D_m, ρ)\`: ρ ≥ 5000 → D < 30 m; else D < 120 m.
- \`airburst_height_km(D_m) = max(3, 35 − 0.5 D_m)\` (Chelyabinsk ~25 km, Tunguska ~8 km).

**Blast and heat**
- \`blast_radius_km(Y_kt, psi=5) = 0.63 · Y^(1/3) · (5/psi)^0.5\`.
- \`overpressure_psi(Y, d) = 5·(r5 / max(d,0.01))²\` (0 if r5 ≤ 0).
- \`blast_death_share(psi)\` = 0 if psi < 1 else \`min(0.98, 0.5·(psi/5)^1.2)\`.
- \`blast_lethal_area_km2(Y)\`: \`rc = r5·(0.5/0.98)^(1/2.4)\`, \`r1 = r5·√5\`; \`π·(0.98 rc² + r5^2.4·(rc^-0.4 − r1^-0.4)/0.4)\` (analytic integral of death share over area; 100 kt → 41.5 km²).
- \`city_death_share(Y, N, urban_km) = min(0.98, 1 − exp(−N·A_lethal/(π urban²)))\` (Poisson overlap of N separate bursts).
- \`thermal_radius_km = 0.72·Y^0.41\` (3rd-degree burns; unused by chains).

**Climate**
- \`sulfate_cooling_k(so2) = 12·(1 − exp(−x/12))\`, \`x = 0.5·(so2/17)^0.6\` (Pinatubo → ~0.5 K; saturating at 12 K).
- \`soot_cooling_k(tg) = 30·(1 − exp(−x/30))\`, \`x = 1.6·(tg/5)^0.49\` (5 Tg → 1.5 K, 150 Tg → ~7 K, order of Robock et al.).
- \`war_soot_tg(Mt) = 5·(Mt/1.5)^0.6\` (1.5 Mt → 5 Tg, 440 Mt → ~150 Tg).
- \`impact_dust_soot_eq_tg(E_mt) = 3e-5·E_mt\`.
- \`co2_forcing_w_m2(ppm, base=280) = 5.35 ln(ppm/base)\` (Myhre et al. 1998).
- \`carbon_pulse_ppm(GtC, airborne=0.45) = GtC·0.45/2.13\`.
- \`carbon_pulse_warming_k(GtC) = 0.8 · forcing(280 + pulse_ppm)\` (sensitivity 0.8 K per W/m²).
- \`absorbed_flux = F(1−A)/4\`; \`runaway_margin = 282 − absorbed − forcing\` (Earth > 30 W/m²; Venus-like 2600 W/m² < 0).
- \`crop_loss_from_cooling(K) = 1 − exp(−0.30·max(K − 0.3, 0))\`.
- \`famine_death_share(deficit, reserve=0.26)\` = 0 if deficit < 0.1 else \`min(0.9, 0.003·deficit + 1.6·max(0, deficit − reserve)^1.5)\`.
- \`stellar_warming_k(F, A) = 255·(max(F(1−A)/(1361·0.7),0)^0.25 − 1)\`.

**Epidemics**
- \`final_size(R0)\`: SIR final size z = 1 − e^(−R0 z). 0 if R0 ≤ 1. Newton from \`z = min(1 − 1/R0 + 0.1, 0.999999)\`, step clamped to [1e-9, 0.999999], ≤ 200 iterations, tol 1e-10 (R0 2 → 0.7968, 1.5 → 0.5828, 3 → 0.9405).
- \`pandemic_rate_above(m) = 0.03·(m/0.001)^-0.6\` /yr.

**Star and sky**
- \`flare_rate_above(E, activity) = 0.01·activity·(1e25/E)\` /yr (Carrington ~1e25 J per ~100 yr).
- \`supernova_rate_within(pc) = 1.5e-9·(pc/8)³\` /yr (Gehrels et al. 2003: ~1.5 per Gyr within 8 pc).
- \`supernova_ozone_loss(pc) = min(0.7, 0.45·(8/max(pc,0.1))²)\`.
- \`supernova_dose_gy(pc) = 5/max(pc,0.1)²\`.
- \`supernova_radiation_death(pc, LD50=4 Gy) = 0.95·D⁴/(D⁴ + 4⁴)\`.

**Tech**
- \`reentry_energy_j(m, v=7800) = ½ m v²\`.

### 3.3 Tier construction (\`build_tiers(planet, tech)\`)

\`rate = (S(lo) − S(hi))·factor\`; \`bucket = 10^max(0, ceil(log10(1/rate)))\` (so a bucket holds ~0.1–1 events, or ≥1 when rate > 1/yr); \`lookback = max(200, lb or LOOKBACK_BY_SCALE[scale])\`. Tiers with rate ≤ 0 are dropped. Order of tiers in the list is the order below (matters only for scan output before sorting).

| key | kind | variable x | bands (lo, hi, scale) | survivor S(x) | factor | lookback |
|---|---|---|---|---|---|---|
| eq0..2 (if boundaries) | earthquake | Mw | (6.5,7.5,1),(7.5,8.5,2),(8.5,9.6,3) | quake_rate_above | \`Σ b.weight / 5e6\` | default |
| vo0..4 (if volcanoes) | volcano | VEI | (4,5,1),(5,6,2),(6,7,3),(7,8,4),(8,8.8,5) | vei_rate_above | 1 | default |
| im0..4 | impact | D km | (0.02,0.1,1),(0.1,0.5,2),(0.5,2,3),(2,8,4),(8,30,5) | impact_rate_above | \`(R/6371)²\` | default |
| fl0..2 | flare | E J | (1e25,1e26,2),(1e26,1e27,3),(1e27,1e29,4) | flare_rate_above(·, star.activity) | 1 | default |
| sn0..3 | supernova | x = 1/pc | (1/50,1/30,2),(1/30,1/15,3),(1/15,1/8,4),(1/8,1/1,5) | supernova_rate_within(1/x) | 1 | default |
| dr0 | drought | deficit | (0.2,0.4,1) | \`1.5·exp(−(d−0.2)/0.1)\` | land | 40 → 200 |
| dr1 | drought | deficit | (0.4,0.9,2) | same | land | 60 → 200 |
| bl0 | crop_blight | loss | (0.2,0.45,1) | \`0.5·exp(−(x−0.2)/0.12)\` | land | 6 → 200 |
| bl1 | crop_blight | loss | (0.45,0.95,2) | same | land | default |
| gh0 | greenhouse | GtC | (1000,20000,5) | \`3e-8·(1000/x)\` | 1 | 200000 |
| pa0..2 | pandemic | mortality | (0.001,0.01,2),(0.01,0.1,3),(0.1,0.6,4) | pandemic_rate_above | 1 | max(scale default, 80) |
| tech (per epoch with rate>0) | nuclear_war | u | (0,0.7,3),(0.7,1,5) | \`1−x\` | tech_rate | default |
| | reactor_accident | severity | (0,0.9,1),(0.9,1,2) | \`1−x\` | tech_rate | default |
| | engineered_epidemic | severity | (0,0.7,3),(0.7,1,4) | \`1−x\` | tech_rate | 80 → 200 |
| | station_fall | severity | (0,1,1) | \`1−x\` | tech_rate | default |

- \`land = area · (1 − ocean_fraction)/(1 − 0.71)\`, \`area = (R/6371)²\`. Rates are per land area, so results do not depend on how the map is cut into regions (test).
- \`tech_rate\`: nuclear_war = war_risk if warheads > 0 else 0; reactor = 2e-4·reactors; engineered = 1e-3·biolab; station = 0.02·stations.
- Tech tier key: \`kind[0..2] + kind[len-2..] + "{i}_t{t0:?}"\` e.g. \`nuar0_t0.0\`, \`rent1_t0.0\`, \`enic0_t0.0\`, \`stll0_t0.0\`. One tier per (kind, band, epoch) so adding a future epoch never changes past events (test). Tech tiers carry the window [t0,t1).

Earth reference numbers (example planet seed 7, with TECH of tests): eq0 45.13/yr bucket 1; eq1 4.564 bucket 1; eq2 0.4195 bucket 10; vo0 0.08 bucket 100; vo1 0.01; vo2 0.009 bucket 1000; vo3 9.8e-4 bucket 1e4; vo4 1.9e-5 bucket 1e5 (lookback 3000); im0 6.10e-3; im1 1.92e-4; im2 5.90e-6 bucket 1e6; im3 2.99e-7; im4 1.51e-8 bucket 1e8; fl0 9e-3; fl1 9e-4; fl2 9.9e-5; sn0 2.87e-7; sn1 6.92e-8; sn2 8.39e-9 bucket 1e9; sn3 1.50e-9; dr0 1.297 bucket 1; dr1 0.2016; bl0 0.4377; bl1 0.0613; gh0 2.85e-8; pa0 0.0225; pa1 5.64e-3; pa2 1.25e-3; nuar0 0.014; nuar1 0.006; rent0 0.072; rent1 0.008; enic0 7e-4; enic1 3e-4; stll0 0.04. Total scale≥1 ≈ 52.4 events/yr.

### 3.4 Bucket sampling (\`bucket_events(seed, tier, index)\`)

\`\`\`
L = tier.bucket_years
rng = stream(seed, "bucket", tier.key, index)
count = poisson(rng, tier.rate * L)
times = sorted([index*L + rng.random()*L for _ in 0..count])
for i, t in enumerate(times):
    er = stream(seed, "event", tier.key, index, i)
    er.random()                              // reserved draw: keep stream layout stable
    if tier.is_tech and not (tier.t0 <= t < tier.t1): continue   // NOTE: index i still consumed
    x = invert_survivor(tier.survivor, tier.lo, tier.hi, er.random())
    ev = Event{ id: "{key}@{index}#{i}", kind, tier: key, scale, t, lookback: tier.lookback, ... }
    fill_event(ev, x, er, planet, tech)
\`\`\`
- \`poisson(rng, mean)\`: 0 if mean ≤ 0; if mean > 500 → \`max(0, round(N(mean, √mean)))\` (Gaussian approx); else Knuth multiplication (p *= U until p ≤ e^(−mean)).
- \`invert_survivor(S, lo, hi, u)\`: target \`S(lo) − u (S(lo) − S(hi))\`; 40 bisection steps; midpoint is geometric √(ab) if lo > 0 and hi/lo > 4, else arithmetic; \`if S(m) > target: a = m else b = m\`; return (a+b)/2. (Inverse-CDF sampling of the truncated law inside the band.)
- Bucket indices covering [t0,t1]: \`floor(t0/L) ..= floor(t1/L)\`, for tech tiers clamped to \`floor(tier.t0/L) ..= floor(tier.t1/L)\`.
- Expected count over a span: \`Σ tier.rate · overlap\` (tech tiers clamp to their window) — used for the query limit and skip.

### 3.5 Event filling (\`fill_event(ev, x, rng, planet, tech, fix)\`)

\`fix\` = forced overrides (empty for scheduled events). \`epoch = tech_at(ev.t)\`. \`wet = ocean_fraction > 0 && ocean_depth_m > 0\`. Finally \`place(ev, fix, lat, lon)\`: lat/lon = fix value if given else computed. Python draw order is listed because it fixes stream layout (Rust need not be bit-compatible with Python, but should keep a fixed, documented order).

- **earthquake**: \`target = fix.mw ?? x\`; candidate boundaries = those with KIND_MAX_MW ≥ target (fallback all). Pick weighted by boundary.weight (1 draw: \`x = U·total\`, cumulative; uniform index if total ≤ 0). Location \`along_arc(a, b, U)\` (or sphere point if no boundaries; source "free", btype subduction). \`mw = min(fix.mw ?? x, KIND_MAX_MW[btype])\`. \`draw = U\`. \`depth_km = U(10,40)\`. \`offshore = wet && (fix.offshore ?? draw < (0.85 if subduction else 0.2))\`. \`thrust = fix.thrust ?? (btype == subduction)\`. Derived rupture_km, slip_m, energy_j.
- **volcano**: \`vei = fix.vei ?? x\`; pool = calderas if vei ≥ 7 (fallback all); \`v = pool[floor(U·len)]\`; sphere point if no volcanoes. volume, so2, supervolcano = vei ≥ 8.
- **impact**: \`D = fix.diameter_km ?? x\`; draw: < 0.07 comet (ρ 600, v U(30,60) km/s); < 0.12 iron (7800, U(13,22)); else stone (3000, U(14,25)). Overrides body/density/velocity_km_s. \`angle = clamp(deg(asin(√U)), 15, 85)\` (sin²-distributed, mode 45°), override angle_deg. Location: sphere point. \`ocean = (fix.ocean ?? U < ocean_fraction) && wet\` (the U is always drawn). energy, airburst; transient = 0 if airburst else transient_crater_m(D·1000, v·1000, ρ, g=planet.g, angle); burst_km = airburst_height if airburst else 0; crater_km = 0 if airburst else final_crater_km(transient). source = body.
- **flare**: energy_j; source "star"; place (0,0).
- **supernova**: distance_pc = fix.distance_pc ?? 1/x; ozone_loss, dose_gy, radiation_death. source "sky".
- **ice_age**: cooling_k = fix ?? x; duration_years = fix ?? 20000; source "orbit".
- **drought / crop_blight**: region = fix.region (by id) or picked weighted by radius_km² (area). source = region id; placed at region centre.
  - drought: \`d = fix.deficit ?? x\`; \`years = fix ?? max(1, min(35, Exp(1)·d·15))\`; \`radius_km = fix ?? min(1500, 500·√(d/0.2))\`.
  - blight: \`loss = fix ?? x\`; \`years = fix ?? U(1,4)\`; \`radius_km = fix ?? min(1200, 350·√(loss/0.2))\`.
- **greenhouse**: warming = carbon_pulse_warming_k(gtc); forcing = co2_forcing(280 + pulse_ppm); margin = runaway_margin(star.flux, star.albedo, forcing); duration = fix ?? 1e5; runaway = margin ≤ 0. If runaway: \`over = −margin\`; \`stellar = max(0, stellar_warming_k)\`; \`runaway_warming_k = min(600, warming + stellar + 60 + 4·over)\`; \`runaway_onset_years = min(0.5·duration, max(200, 5000/(1 + over/5)))\`. source "carbon".
- **pandemic**: region weighted by population; \`r0 = fix ?? U(1.4,3.5)\`; attack = final_size(r0); \`m = min(fix.mortality ?? x, 0.8·attack)\`; ifr = m/attack (0 if attack 0).
- **engineered_epidemic**: region by population; sev = fix ?? x; \`r0 = fix ?? 2 + 4U\`; attack; \`ifr = fix ?? 0.02 + 0.48 sev²\`; m = attack·ifr.
  - both: \`speed_km_yr = max(500, epoch.spread_km_yr)\`, \`duration_years = fix ?? U(1.5,3.5)\`; placed at region centre.
- **nuclear_war**: \`share = fix.share_used ?? 0.01 + 0.99 x²\`; \`warheads = fix ?? (epoch.warheads or 1000)\`; \`kt = fix ?? (epoch.warhead_kt or 100)\`; \`used = max(1, round(warheads·share))\`; total_mt = used·kt/1000. Targets: regions sorted by (−population, id); \`n = min(len, max(1, round(4 + 20 share)))\`; take top \`max(2n, 6)\`, shuffle (Python: sort by a fresh U per element, drawn in list order), first n → target (lat,lon) list. soot_tg = war_soot_tg(total_mt); strikes_per_target = max(1, floor(used/n)). Placed at first target. (Python \`round\` is banker's rounding.)
- **reactor_accident**: region by population; sev; exclusion_km = 20 + 40 sev; contamination_km = 150 + 350 sev; placed at region centre + U(−3,3)° each axis.
- **station_fall**: sev; mass_t = fix ?? (epoch.station_mass_t or 100); inclination 52°: \`lat = asin(sin 52° · sin(2πU))\`; energy = reentry(mass·1000); surviving_t = mass·(0.1 + 0.3 sev); footprint_km = 30 + 70 sev; lon U(−180,180).

**Precursors** (after kind-specific filling, one draw per table row): table rows \`(sign, lead_years, radius_km|None, reliability)\`:

| kind | rows |
|---|---|
| earthquake | (ground_tremor, 7 d, 150, 0.3), (well_water_change, 30 d, 80, 0.1), (ground_swell, 30 d, 60, 0.05) |
| volcano | (ground_tremor, 60 d, 80, 0.8), (ground_swell, 1 yr, 40, 0.5), (well_water_change, 30 d, 60, 0.6) |
| impact | (sky_anomaly, 0.5, global, 0.1) — modified, see below |
| flare | (sky_anomaly, 3 d, global, 0.5) |
| supernova | (sky_anomaly, 0.2, global, 0.3) |
| ice_age | (unusual_seasons, 200, global, 0.7) |
| drought | (unusual_seasons, 0.5, 900, 0.7), (poor_fields, 0.3, 900, 0.6) |
| greenhouse | (unusual_seasons, 300, global, 0.7) |
| pandemic | (rumors_of_sickness, 0.25, global, 0.6) |
| crop_blight | (poor_fields, 0.2, 700, 0.7) |
| nuclear_war | (political_tension, 1.0, global, 0.7), (official_warnings, 0.5, global, 0.6) |
| reactor_accident | none |
| engineered_epidemic | (rumors_of_sickness, 0.1, global, 0.4), (political_tension, 0.1, global, 0.2) |
| station_fall | (official_warnings, 0.05, global, 0.8) |

Modifiers: impact — \`seen = 0.9 if epoch.telescopes else (0.7 if comet else 0.05)\`; \`rel = seen if D ≥ 0.05 km else 0.02\`; \`lead = 2.0 if telescopes else 0.5\`. Volcano — \`lead *= 1 + 3·max(0, vei − 5)\`; \`radius *= 1 + max(0, vei − 4)\`. The precursor is present iff \`U < rel\`; stored strength = rel. \`MAX_LEAD[kind]\` = max lead in table (0 for reactor), impact overridden to 2.0. Design invariant (test): every sign is shared by ≥ 2 kinds and also appears among false signs.

### 3.6 Forced events

Input spec \`{kind, t, lat?, lon?, scale? (default 3), params{...}}\`. Validation: kind known, t present & finite, main parameter present (\`MAIN_PARAM\`: earthquake mw, volcano vei, impact diameter_km, flare energy_j, supernova distance_pc, drought deficit, crop_blight loss, greenhouse gtc, pandemic mortality, nuclear_war share_used, reactor/engineered/station severity, ice_age cooling_k), each numeric param finite and in \`PARAM_RANGES\`:
\`\`\`
mw 1..10, vei 0..9, diameter_km 1e-3..1000, energy_j 1..1e36, distance_pc 0.1..1e5, deficit 0..1, loss 0..1,
gtc 0..1e6, mortality 0..1, share_used 0..1, severity 0..1, cooling_k 0..30, r0 0..50, ifr 0..1,
density 1..25000, velocity_km_s 1..100, angle_deg 1..90, duration_years 1e-3..1e9, warheads 1..1e6,
warhead_kt 1e-3..1e6, mass_t 1e-3..1e7, lat -90..90, lon -360..360
\`\`\`
Event id \`F{i}:{kind}\`, tier "forced", rng = \`stream(seed, "forced", i)\`, \`x = fix[main]\`, then fill_event with fix (lat/lon copied into fix).

### 3.7 Glacial baseline and ice ages

\`GLACIAL_PERIODS = [(100000, 0.5), (41000, 0.3), (23000, 0.2)]\` (eccentricity, obliquity, precession; weights sum to 1). Phases φ_k = U(0, 2π) ×3 from \`stream(seed, "glacial")\`.
\`\`\`
glacial_index(t) = 0.5 + 0.5 Σ w_k sin(2π t / P_k + φ_k)          ∈ [0,1], high = cold
k  = max(0, (idx − 0.35)/0.5)
temp_anomaly_k = −6.5 · min(1, k) · planet.glacial_sensitivity     // GLACIAL_MAX_K = 6.5
sea_level_m    = 20 · temp_anomaly_k                               // −130 m at full glacial
glacial        = idx ≥ 0.68                                        // GLACIAL_ON
\`\`\`
Ice-age events on a 1000-yr grid: index i is an onset iff \`idx(i·1000) < 0.68 ≤ idx(i·1000+1000)\`. Then probe j = 1..300 at \`t + j·1000\`: track the minimum temp_anomaly, \`end = probe\`, stop after the first probe with idx < 0.68 (cap 300 kyr). Event: id \`ice@{i}\`, tier "orbital", scale 4, t = i·1000, lookback = end − t + 1, filled with \`x = −coldest\`, fix \`{cooling_k: −coldest, duration_years: end − t}\`, rng \`stream(seed,"ice",i)\` (precursor draws). Ice ages appear in \`events()\` when min_scale ≤ 4 and kind filter allows; they are **not** part of the hazard scan (their effect is carried by the \`cold_baseline\` channel) nor of \`skip\` loss totals. Test: over 1 Myr, 5..40 ice ages; coldest baseline between −7.5 and −4.5 K; min sea level < −90 m.

### 3.8 Field evaluation (\`field_at(node, lat, lon, site, R, g) -> (value, death_share, delay_years)\`)

- Global: \`(peak, death, 0)\`.
- Radial: d > 2.5 r → (0,0,0); else w = exp(−(d/r)²), \`(peak·w, death·w, 0)\`.
- Spread: \`(peak, death, d/speed)\`.
- Mmi: \`dr = max(d − r_eq, depth_km) + standoff_km\`; \`mmi = min(11, mmi_at(mw, dr))\`; \`(mmi, mmi_death_share(mmi), 0)\`. (Standoff 70 km for offshore quakes.)
- WaveQuake / WaveImpact: wave = coast-height formula at distance d; \`reach_km = min(15, wave/1.5)\` (inland run-up distance); delay = tsunami_arrival_years(d, deep, g); if site.coast_km > reach → (0,0,delay); else \`(wave, wave_death_share(wave, site.elev_m), delay)\`.
- Ash: ash = ash_thickness_m(V, d); if d ≤ pyroclastic_radius → (ash, 0.2, 0); else (ash, ash ≥ 0.1 ? min(0.05, 0.01·ash) : 0, 0).
- Blast: slant = hypot(d, height_km); psi = overpressure(yield, slant); (psi, blast_death_share(psi), 0).
- Targets: best psi over targets; near = any target within URBAN_KM = 30; death = blast_death_share(best), if near → max(death, city_death_share(yield, strikes, 30)).

### 3.9 Chain construction (\`build_chain(seed, ev, planet)\`) — pure function

Node constructor \`node(kind, cause, t0, rise, duration, channel, peak, field, losses…)\`: \`t_end = t0 + max(duration, HOUR)\`, \`t_peak = min(t0 + rise, t_end)\`, lat/lon = event's unless given, pop_share 1.0, losses zero except given.

**Primary node per kind** (t0 = ev.t; outputs: extra nodes, cooling K, e-fold years (default 3), crop share, crop radius (None = global), infra):

| kind | rise, duration | channel, peak | field | side effects |
|---|---|---|---|---|
| earthquake | 0, 3 d | shaking, mw | Mmi{mw, rupture_km, r_eq, standoff 70 if offshore else 0, depth} | infra = min(0.9, 10^(mw−9.5)); if offshore && thrust && mw ≥ 7.5: **tsunami** node (0, 6 h, wave, peak = coast height at d=0, WaveQuake{mw, deep=planet.ocean_depth_m}, infrastructure 0.4) |
| volcano | 0, 30 d | ash, ash_thickness(V,0) | Ash{V} | infra = min(0.9, 0.1(vei−3)); cooling = sulfate_cooling(so2); efold = 1.5 + 0.7·max(0, vei−6) |
| impact | 0, 1 d | blast, overpressure(kt, max(crater/2, 1)) | Blast{kt = E_mt·1000, height = burst_km} | infra = min(0.95, 0.15·log10(max(E_mt,1))); if ocean && !airburst: **tsunami** (0, 1 d, wave, impact coast height at 0, WaveImpact{transient, deep}, infra 0.5); soot = 3e-5·E_mt·(0.6 if ocean else 1); cooling = soot_cooling(soot); efold = 5 + min(5, 0.5·log10(max(soot,1))) |
| flare | 0, 5 d | radiation, E | Global{peak = min(1, E/1e28)} | if E ≥ 1e27: crop = min(0.3, 0.1·log10(E/1e26)) |
| supernova | 0.1, 10 | uv, ozone_loss | Global{peak ozone, death radiation_death} | crop = ozone ≥ 0.1 ? min(0.8, 0.9 ozone) : 0 |
| ice_age | 2000, duration | cold, cooling | Global{cooling} | — |
| drought | 0.5, duration | drought, deficit | Radial{r = radius, peak deficit} | crop = min(0.95, 1.2 deficit), crop_r = radius |
| crop_blight | 0.2, duration | crop_failure, loss | Radial{radius, loss} | crop = loss, crop_r = radius |
| greenhouse | 5000, duration | heat, warming | Global{warming} | crop = min(0.3, 0.03 warming) |
| pandemic / engineered | 0.2, duration | disease, mortality | Spread{peak attack, death mortality, speed} | crop = labour = min(0.5, 0.8·mortality) (global) |
| nuclear_war | 0, 7 d | blast, total_mt | Targets{targets, warhead_kt, strikes_per_target} | infrastructure = min(0.9, 0.2 + share); cooling = soot_cooling(soot_tg); efold = 5 |
| reactor_accident | 0, 30 yr | radiation, severity | Radial{r = contamination/2, peak sev, death 5e-5 + 2e-4 sev} | displaced 0.3 |
| station_fall | 0, 1 h | debris, surviving_t | Radial{footprint, surviving_t, death 2e-5} | infrastructure 1e-4 |
If infra ≠ 0 it overwrites the primary's infrastructure loss.

**Aggregation** (\`aggregate(node)\` → pop_share and losses.deaths; total = Σ population or 1):
- Global/Spread: pop_share 1, deaths = field.death.
- Compact (Mmi, Ash, Blast, Radial, Targets):
  - Targets: \`city = city_death_share(yield, strikes, 30)\`; for each target the nearest region (ties by id): dead += pop·URBAN_SHARE(0.3)·city; hit += pop.
  - Others: rings around the node centre: \`reach = footprint_radius(node)·(2.5 if Radial else 1)\`, clamped to [2, 0.45πR]; n = 28 geometric rings, ratio = reach^(1/28), ring i outer = ratio^i, inner = previous (first inner 0); mid = (inner+outer)/2; sample the field at a probe point moved \`mid\` km along the meridian towards the equator (toward = −1 if lat ≥ 0 else +1), with site \`{coast_km: 1e9, elev_m: 0}\`; ring = (mid, area π(outer²−inner²), death, hit = value > floor) where floor = 0.05·peak for Radial else 0. For each region at centre distance d: \`share = Σ ring_area·ring_overlap(mid,d,R_region)·death\`, \`touched = Σ ring_area·overlap (hit rings)\`; dead += pop·min(1, share/area_region); hit += pop·min(1, touched/area_region).
  - pop_share = min(1, hit/total); deaths = min(1, dead/hit) (0 if hit = 0).
- Wave (WaveQuake/WaveImpact): per region the 5-point stencil with site \`{coast 0, elev 3 m}\`; share = mean death over points; touched = fraction of points with value > 0 and death > 0; both multiplied by coastal = 0.03 (COASTAL_SHARE) if region.coast_km < 150 else 0.02; then as above.
- \`footprint_radius\`: Radial r; Mmi radius_for_mmi(mw,6) + rupture/2; Ash max(ash_radius(V, 0.01 m), 100); Blast blast_radius(yield, 1 psi); Targets 2500; else 3000.

**Grow** (\`_grow\`): nodes = [aggregate(primary)] + aggregate(extras). \`roll(stage) = stream(seed,"chain",ev.id,stage).U\`.
1. If cooling ≥ 0.3: **dust_veil** (cause root, t+0.02, rise 0.25, duration 3·efold, cooling, Global{cooling}) — not aggregated; crop = max(crop, crop_loss_from_cooling(cooling)); crop_r = None.
2. If crop ≥ 0.1: dur = max(1, efold if cooling ≥ 0.3 else (params.duration_years or 1.5)); **crop_failure** (cause last, t+0.1, rise 0.4, dur, crop_failure, peak crop, Global or Radial{crop_r}, crops = crop), aggregated. storage = population-weighted mean storage_years; reserve = min(0.45, 0.2 + 0.2·storage); eaten = crop (global) or crop·(1 − TRADE_RELIEF 0.4) (local); famine_share = famine_death_share(eaten, reserve). If famine_share ≥ 1e-4: **famine** (t + 0.1 + min(storage,1), rise 0.3, dur + 1, hunger, peak crop, field with death famine_share), aggregated.
3. share = max pop_share; if ≤ 0 stop. polity = max(share, polity_share(ev)) where polity_share = Σ pop·disc_overlap(d, R_region, 1000 km)/(πR_region²) / total, floor 1e-6 (population inside a 1000-km "state" disc).
4. world_dead = 1 − Π(1 − deaths_i·pop_share_i); local_deaths = min(1, world_dead/polity); infra = min(1, max(infra_i·share_i)/polity); moved = min(1, max(displaced_i·share_i)/polity).
5. pressure = min(0.8, 3·famine_share + 2·local_deaths + 0.2·max(0, eaten − 0.2) + 0.3·infra). displaced = max(moved, pressure) (planned evacuation creates refugees but no war pressure).
6. downstream_field(peak, death): Global if primary is Global/Spread or (crop_r None and (cooling ≥ 0.3 or crop ≥ 0.1)); else Radial{r = max(crop_r or footprint(primary), 300)}.
7. If displaced < 0.03 stop. delay = 0.3 + min(1.5, 0.2·efold). **refugees** (t+delay, rise 0.5, duration 3 + 6·displaced, displacement, displaced, downstream(displaced, 0.03·displaced), displaced loss).
8. War: if pressure ≥ 0.05 and kind ≠ nuclear_war: p_war = min(0.85, 2.5·pressure)·(1 if famine_share ≥ 0.01 else 0.3); if roll("war") < p_war: intensity = min(0.25, 0.02 + 0.4·pressure); **war** (t+delay+0.8, rise 1, duration 3 + 12·pressure, war, intensity, downstream(intensity, 0.4·intensity), displaced min(0.5, 2·intensity), infrastructure min(0.7, 2·intensity)). war = war or kind == nuclear_war.
9. deaths = min(1, (1 − Π(1 − d_i s_i))/polity). If deaths ≥ 0.05 or war: p_fall = min(0.95, 2·deaths + 0.25·war + 0.5·pressure); if roll("state_fall") < p_fall: **state_collapse** (t+delay+2, rise 2, duration 5 + 25·min(1, 2·deaths), state_collapse, peak p_fall, downstream(p_fall, 0.01), infrastructure min(0.8, 0.2 + deaths)) then **knowledge_loss** (cause = state_collapse, t+delay+4, rise 10, duration 30 + 150·min(1,deaths), knowledge_loss, know = min(0.9, 0.05 + 1.2·deaths), downstream(know), knowledge = know).
10. Greenhouse with runaway: append **runaway_greenhouse** (cause = last node, t + onset, rise 1000, duration max(duration − onset, 100), heat, runaway_warming, Global{peak, death 0.99}, deaths 0.99, crops 1, infrastructure 0.9, knowledge 0.9).

**Finish**: world_losses.deaths = 1 − Π(1 − deaths_i·share_i); displaced/crops/infrastructure/knowledge = max over nodes of (loss_i·share_i). t_end = max node t_end.

Reference results (planet example_planet(11), seed 11): Chicxulub-like (10 km stone 20 km/s ocean) → full 9-stage chain impact→tsunami→dust_veil→crop_failure→famine→refugees→war→state_collapse→knowledge_loss, world deaths 0.923 (energy 7.5e7 Mt, transient 66.7 km, crater 115.9 km, blast node pop_share 0.18, famine 0.9). VEI 8 → deaths 0.248. VEI 7.18 (Tambora) → 0.00075, stages volcano/dust_veil/crop_failure/famine. Full nuclear war 4000×100 kt → 0.796 (soot 142.7 Tg). Mw 9 offshore thrust → 0.00022, stages earthquake/tsunami/refugees. Supernova 3 pc → 0.436.

### 3.10 Point hazard (\`hazard(lat, lon, t, detail, site)\`)

1. Validate lat/lon/t finite, lat in range. min_scale = 1 (Near) or 3 (Far). Site = given (defaults coast 200, elev 100) or nearest region's coast_km/elev_m (ties by id).
2. Candidate events: for each tier with scale ≥ min_scale, scheduled events with \`t − tier.lookback ≤ ev.t ≤ t\`; plus forced events with scale ≥ min_scale and ev.t ≤ t. Sort by id.
3. Spatial prefilter: \`local_reach_km(ev)\`: earthquake without tsunami → 2.5·max(radius_for_mmi(mw,6) + rupture/2, 300); drought/blight → 2.5·max(radius,300); reactor → 2.5·max(contamination/2,300); station_fall → 2.5·max(footprint,300); others None. Skip event if distance > reach. Skip chain if chain.t_end + 80 < t.
4. For each node: (value, death, delay) = field_at; window [t_start+delay, t_end+delay]; require start ≤ t ≤ end and (value > 0 or death > 0). Envelope weight: rising linearly to peak (if t < peak and peak > start), afterwards \`exp(−3 (t − peak)/(end − peak))\` if end > peak, else 1. level = value·weight; channels[channel] = max.
5. Death rate (constant over window, independent of envelope): share = clamp(death, 0, 1 − 1e-12); \`rate = −ln(1 − share)/max(end − start, 1 h)\`; total rate += rate; day_hazard += rate·min(1 day, end − t); by_cause[node.kind] += rate if > 0.
6. baseline(t); if temp_anomaly < 0 → channels.cold_baseline = −anomaly.
7. death_risk_per_day = 1 − exp(−day_hazard). Active list sorted by (−rate, node id). Output contains **no individual outcome** (no "dies/survives/killed/outcome" words — test).

### 3.11 Signs (\`signs(lat, lon, t)\`) — perception filter

1. For each tier: lead = MAX_LEAD[kind] (×13 for volcano); skip if lead ≤ 0; scan scheduled events in [t, t + lead]. Plus forced events with ev.t ≥ t. Plus ice-age events in [t, t + 200].
2. For each precursor: ahead = ev.t − t; require 0 ≤ ahead ≤ lead_years; if radius: d ≤ radius required, space = 1 − 0.6·d/radius, else 1; level = strength·space·(1 − 0.7·ahead/lead). found[sign] = max.
3. False alarms: cell = (floor(lat/5), floor(lon/5)), month = floor(12 t); for each \`(sign, chance)\` in FALSE_SIGNS = [ground_tremor .012, well_water_change .01, ground_swell .003, sky_anomaly .004, unusual_seasons .02, poor_fields .015, rumors_of_sickness .015, political_tension .01, official_warnings .004]: rng = stream(seed,"noise",sign,cell.0,cell.1,month); if U < chance → found[sign] = max(found, 0.15 + 0.5 U).
4. Blur: week = floor(52 t); noisy = level·U(0.6,1.4) from stream(seed,"blur",sign,cell,week); output strength = SIGN_LEVELS[clamp(floor(noisy·5), 0, 4)], SIGN_LEVELS = [0.2,0.4,0.6,0.8,1.0]. Output only \`{sign, strength}\` sorted by sign. Strength cannot reveal lead time (≤ 5 distinct levels — test).

### 3.12 Events query and skip

- \`events(t0, t1, min_scale=1, kinds=None, limit=2e6)\`: error if t1 < t0 or expected count (§3.4) > limit; scheduled events with t0 ≤ t < t1, forced ones likewise, plus ice ages; sorted by (t, id); \`lookback\` hidden.
- \`skip(t0, t1, min_scale=None)\`: auto mode picks the smallest scale in 1..5 with expected ≤ SKIP_BUDGET (1000), else 5. For each event (not ice ages) chain.world_losses.deaths accumulated; worst = max by (deaths, id); events_over_1pct counts deaths ≥ 0.01; expected_below = expected(scale 1) − expected(chosen scale); mean_annual_deaths = total/span (span > 0).

### 3.13 Example planet generator (\`example_planet(seed, population=8e9, n_regions=48)\`)

rng = stream(seed,"example_planet"). Regions on a Fibonacci sphere: z = 1 − 2(i+0.5)/n, lat = asin z + U(−3,3), lon = (golden·i [deg] + U(−3,3) + 180) mod 360 − 180, golden = π(3 − √5); weight = max(LogNormal(0,1.2)·cos²lat, 1e-3); radius_km = round(1200·√(48/n),1); elev = LogNormal(4.8,1.0); coast = LogNormal(4.5,1.3); storage = U(0.1,0.5); population = round(P·w/Σw). Boundaries: kinds 7 subduction, 2 collision, 3 transform, 4 ridge; start U(−60,60),U(−180,180); arc U(15,50)°, bearing U(0,2π); end lat clamp ±80, lon wrapped; rate U(20,90) mm/yr then all rates scaled so Σweight = 5e6. Volcanoes: 36 along subduction arcs (i mod #arcs, along_arc U), kind caldera if i mod 12 == 5 else arc. Ocean 0.71, depth 3700, Earth star. (Used by tests only; Rust should provide it as a fixture generator.)

---

## 4. Public API (Rust)

\`\`\`rust
impl CataclysmWorld {
    pub fn new(seed: u64, planet: PlanetInput, tech: Vec<TechEpoch>, forced: Vec<ForcedEventSpec>) -> Result<Self, InputError>;
    pub fn events(&self, t0: f64, t1: f64, filter: EventFilter /*min_scale, kinds, limit*/) -> Result<Vec<Event>, QueryError>;
    pub fn event(&self, id: &EventId) -> Option<Event>;
    pub fn chain(&self, id: &EventId) -> Option<Arc<Chain>>;          // immutable shared, no defensive clones
    pub fn hazard(&self, lat: f64, lon: f64, t: f64, detail: Detail, site: Option<Site>) -> Result<Hazard, QueryError>;
    pub fn signs(&self, lat: f64, lon: f64, t: f64) -> Result<Vec<SignReading>, QueryError>;
    pub fn baseline(&self, t: f64) -> Baseline;
    pub fn glacial_index(&self, t: f64) -> f64;
    pub fn skip(&self, t0: f64, t1: f64, min_scale: Option<u8>) -> Result<SkipSummary, QueryError>;
    pub fn state(&self) -> CataclysmState;                           // seed, planet, tech, forced specs, version=1
    pub fn from_state(s: CataclysmState) -> Result<Self, InputError>;
    pub fn expected_count(&self, t0: f64, t1: f64, min_scale: u8) -> f64;
}
pub mod physics { /* every formula of §3.2 as pub fn */ }
pub fn example_planet(seed: u64, population: f64, n_regions: usize) -> PlanetInput;
\`\`\`
**Events emitted to the world ledger** [NEW framing; the Python returns lists]: when the world clock advances over [t0,t1), the engine driver calls \`events(t0,t1)\` and for each chain node whose (start) falls in the window emits \`CataclysmNodeStarted{event_id, node_id, kind, channel, t, lat, lon, field, pop_share, losses}\` and \`CataclysmNodeEnded\`. Consumers: population/demography (apply region death shares), economy (crop/infra losses), society (refugees/war/collapse shocks), climate (cooling/heat anomaly), perception (signs), body/health (per-agent hazard rate).

Interior mutability: caches (buckets, chains) live behind \`RwLock\`/\`DashMap\` or a per-call LRU; queries are \`&self\` and must not alter results.

---

## 5. Dependencies and cross-cutting needs

- **Planet/geography** (P-planet): radius, g, ocean fraction & mean depth; regions (centre, disc radius, population, typical elevation, coast distance, food storage). In the Rust engine regions should come from the geography/settlement grid, not hand-built.
- **Tectonics**: plate boundaries (kind, arc, rate) and volcano list (kind). Python \`sim/hazards/ground.py\` (local ground hazards: aftershocks Reasenberg–Jones 1989, Båth's law, landslides, avalanches, roof collapse from ash) reuses these formulas — the Rust \`physics\` module must be a shared crate both use.
- **Star** (stellar subsystem): flux at planet, activity, albedo (adapter computes flux = L/(4πa²)). **Orbits**: impact flux — integration check compares orbit-derived ≥1 km impact rate with \`impact_rate_above(1)\` (ratio must be within 1/3..3); in Rust the impactor survivor should be *injected* from the orbits/small-body subsystem with this law as default.
- **Society/tech**: tech epochs (warheads, risk, reactors, stations, biolabs, spread speed, telescopes).
- **Climate/weather**: consumer of baseline anomaly & dust veil cooling. Python integration check flags "cataclysms→weather feedback: gap" and "tide→cataclysms: adapter subtracts tide from site elevation" — Rust should pass tide height into Site.
- **Body/health/individual resolution**: consumes \`death_rate_per_year\` / \`death_risk_per_day\`; the individual roll happens outside with its own RNG stream (Python adapter maps risk → d100 target; risk < 0.5% → no roll).
- **RNG**: keyed independent streams \`stream(key...)\`. Python: \`blake2b(join("\\x1f", str(k)), 8 bytes)\` → big-endian int → \`random.Random\` (Mersenne Twister). Keys used: \`(seed,"example_planet")\`, \`(seed,"glacial")\`, \`(seed,"forced",i)\`, \`(seed,"ice",i)\`, \`(seed,"bucket",tier,index)\`, \`(seed,"event",tier,index,i)\`, \`(seed,"chain",event_id,"war"|"state_fall")\`, \`(seed,"noise",sign,cy,cx,month)\`, \`(seed,"blur",sign,cy,cx,week)\`. Rust: a world-wide \`KeyedRng::stream(&[KeyPart])\` (stable hash, e.g. SipHash-2-4 with fixed key or BLAKE3, over a canonical byte encoding of typed key parts; generator PCG64/Xoshiro256++/ChaCha8). Bit-compatibility with Python is **not** required; statistical and structural tests are.
- **Time base**: f64 years since world start; DAY = 1/365.25 yr. If the engine core uses integer ticks, convert at the API boundary; keep years internally (spans to 1e9 yr).
- **IDs**: \`{tier}@{bucket}#{i}\`, \`F{i}:{kind}\`, \`ice@{i}\`; node ids \`{event}/{node_kind}\`. Rust: \`enum EventId { Tier{tier: TierId, bucket: i64, i: u32}, Forced(u32), Ice(i64) }\` with Display/FromStr for the string forms.
- **Ledger**: forced events are the only mutable input; they must be recorded (with seed and input) for replay.

---

## 6. Invariants and test cases to port

Physics (ranges inclusive):
- moment(9.1) ∈ [4e22, 6e22]; energy(9.0) ∈ [1.5e18, 2.5e18]; rupture_length(9.0) ∈ [400, 900] km; slip(9.0) ∈ [5, 20] m.
- quake_rate_above(7) ∈ [10,20]; (8) ∈ [0.8,2]; 1/(9) ∈ [10,40] yr.
- wave speed at 4000 m ×3.6 ∈ [700,720] km/h; green(4000,10) = 400^0.25; quake tsunami(9,100 km) ∈ [10,40] m; (9, 8000 km) ∈ [0.5,4]; arrival 16000 km/4000 m ∈ [20,25] h.
- Chelyabinsk (19 m, 19 km/s, 3300) ∈ [0.3,0.7] Mt; Tunguska (55 m, 15, 3000) ∈ [3,30] Mt; blast radius 12 Mt at 1 psi ∈ [20,45] km; Chicxulub (10 km, 20 km/s, 3000) ∈ [5e7, 2e8] Mt, final crater ∈ [100,200] km; Barringer (50 m, 12.8 km/s, iron, target 2500) crater ∈ [0.9,1.7] km; 1/rate(1 km) ∈ [4e5,1.2e6]; 1/rate(10 km) ∈ [5e7,2e8]; 1/rate(0.05) ∈ [500,3000].
- sulfate_cooling(17) ∈ [0.4,0.6]; Tambora so2(150) ∈ [50,120], cooling ∈ [0.5,1.6]; cooling(so2(2800)) ∈ [2.5,8]; 1/vei_rate(8) ∈ [1e4,1e5]; ash volume integral = V to 1e-6.
- blast_radius(15 kt) ∈ [1.3,2]; (1000 kt) ∈ [5,7.5]; thermal(1000) ∈ [9,15]; war_soot(440) ∈ [130,170]; soot_cooling(5) ∈ [1.2,1.8]; (150) ∈ [5,10].
- co2_forcing(560) ∈ [3.6,3.8]; carbon_pulse_warming(5000) ∈ [5,8]; runaway_margin(1361,0.3) > 30; (2600,0.3) < 0.
- final_size(2)=0.7968, (1.5)=0.5828, (3)=0.9405 (3 dp); (0.9)=0.
- 1/flare_rate(1e25) ∈ [50,200]; ozone(8 pc) ∈ [0.3,0.6]; ozone(50) < 0.05; sn rate within 8 pc ×1e9 ∈ [1,2]; reentry(420 t) ∈ [1e13,1.6e13].

Schedule:
- Same seed → identical events; different seed → different times.
- Querying [0,40) whole == union of 4 sub-spans queried in any order.
- Hazard results independent of query order; hazard/signs queries do not change events.
- State JSON round-trip identical; events and hazard identical after reload; returned objects are copies (mutation does not leak).
- Earthquake count, scale ≥ 2 over 2000 yr on example planet within 20% of (rate(7.5) − rate(9.6))·2000.
- No tech → no technogenic kinds. Reactor accidents with 500 reactors over 2000 yr: |n − 200| < 60; none after the epoch ends.
- Adding a future tech epoch leaves past technogenic events identical (10 seeds).
- All of earthquake, volcano, impact, drought, crop_blight, reactor_accident, station_fall appear in [0,200) at min_scale 1 with test TECH.
- Ice ages per §3.7.
Chains:
- Chicxulub-like ocean impact: stages include impact, tsunami, dust_veil, crop_failure, famine, refugees; deaths > 0.5; every cause id exists; t_start ≤ t_end; causes start no later than effects (VEI 8). In 30 seeds the full 9-stage list appears at least once.
- All losses in [0,1] for 200 events (scale ≥ 2, 300 yr, TECH).
- Mw 6.6 onshore → stages == [earthquake], deaths < 1e-3. Mw 8.8 tsunami only if offshore.
- Full nuclear war: dust_veil and famine present, deaths > 0.2. Nuclear direct deaths increase with yield (1 < 15 < 100 kt, 24 warheads; 1 kt × 24 kills < 5e6 of 8e9); 240×10 kt kills > 1.5× 24×100 kt.
- Pandemic (mortality 0.3, spread 1000 km/yr) at antipode: no disease channel at t+0.5, present at t + 20015/1000 + 0.1.
- Historical scales: Chelyabinsk → [impact], deaths < 1e-6; Pinatubo VEI 6 no famine, deaths < 1e-4; Tambora VEI 7.18 deaths < 0.005; 1918 flu (m 0.027, R0 2) deaths ∈ [0.02,0.04]; Mw 9 offshore thrust deaths < 0.002; reactor severity 1 no war/no collapse, deaths < 1e-4.
- Subcritical pandemic (R0 0.9 and 1.0): stages [pandemic], deaths exactly 0.
- Greenhouse 20000 GtC: no runaway at 1361 W/m², runaway at 1700, with deaths higher by > 0.5 and runaway node starting after event t.
- Supernova closer is worse (6.4, 3, 1, 0.3 pc monotone; 0.3 pc > 6.4 pc + 0.3); 0.001 pc rejected.
- Background drought+blight (30 yr) world deaths < 1e-3/yr, wars < 0.3/yr, and invariant to region count (12/48/192: max < 4× min).
- No tsunami on a dry planet (ocean 0, depth 0), even for forced ocean impact.
Hazard:
- Mw 8.5 onshore at (0,0): MMI > 7 at (0.5,0.5); near rate > far rate.
- Mw 9 offshore wave: absent at 0.5× arrival, present at 1.01× arrival on coast (coast 1 km, elev 2 m), absent inland (coast 200 km).
- No danger before event time.
- Reactor sev 1 at its centre at t+10: rate·span = −ln(1 − field.death) (9 dp). Impact 10 km at ground zero: 1 − exp(−rate·span) = 0.98 (6 dp).
- Short node: daily risk ≤ node share; death_risk_per_day ≤ 1.
- Signs: before a VEI 7 forced eruption signs are present, keys exactly {sign, strength}, strength ∈ [0,1]; false alarms exist in 300 random queries; ≤ 5 distinct strengths; every sign is ambiguous (≥ 2 owner kinds and in false list).
- skip(0, 1e6, min_scale=4) count > 0, mean_annual_deaths ∈ [0,1]; auto skip over 5e4 and 1e7 yr: count ≤ 1500, keys include expected_below, mean_annual_deaths and no cumulative_deaths.
Validation: empty regions, unknown kind, too-wide query (1e9 yr at min_scale 1) rejected; NaN/negative/out-of-range forced params rejected with field name; t inf/NaN rejected; tech epoch with inf t1 rejected; region radius 0 / population −1 / lat 91 rejected naming the field; hazard/signs with lat 91 or NaN rejected; input mutated after construction does not affect world.

---

## 7. Known bugs / weak points in the Python version

All 59 tests pass. Issues found by reading and probing:

1. **Spatial prefilter changes hazard output** (contradicts the intent of \`test_spatial_filter_changes_nothing\`, which only checks 3 points). \`mmi_at\` is clamped to ≥ 1, so an earthquake's \`shaking\` channel is nonzero everywhere on the planet during its 3-day window. With the filter, a Mw 8.5 onshore quake at (0,0) gives no channel at (0,30); without it, \`shaking = 2.41\` (verified). Rust: define an explicit visibility cutoff in the field itself (e.g. report shaking only where MMI ≥ 2 or within reach), so filter = pure optimisation; add a property test over random points.
2. **Negative infrastructure loss** for volcano VEI < 3 (forced vei allowed 0..9): \`infra = min(0.9, 0.1(vei − 3))\` is negative and is written into the node because the code only tests truthiness. Clamp to ≥ 0.
3. **Magic "+80 years" tail** in hazard (\`chain.t_end + 80 < t\`) only covers arrival delays up to 80 yr; pandemic delay d/speed with speed ≥ 500 km/yr reaches 40 yr on Earth but exceeds 80 yr on planets with R > ~12,700 km → late nodes silently dropped. Rust: compute per-chain \`t_end_effective = max(node.t_end + max_delay(node))\` where max_delay = πR/speed for Spread, πR/wave_speed for waves.
4. **Silently ignored forced params**: unknown keys (e.g. test passes \`speed_km_yr\` for a pandemic, which is ignored; speed comes from the tech epoch) are accepted. Rust: typed forced specs per kind; reject unknown fields.
5. **Runaway greenhouse cause** points to whatever node was last (e.g. knowledge_loss) instead of the greenhouse root; its deaths are not included in the polity/war/collapse logic. Rust: cause = root; insert before the social cascade or run the cascade after it.
6. **Poisson for mean > 500** uses a rounded Gaussian (biased tails). Use an exact sampler (PTRS / inversion by chunks).
7. **Technogenic tier filtering consumes indices**: events outside the epoch inside a boundary bucket are skipped after drawing, so ids have gaps (harmless but surprising). Keep, but document.
8. **Rates not tied to the planet**: volcano tiers ignore number/kind of volcanoes (only presence); pandemic rate ignores population, density and connectivity; flare rate ignores distance to star; impact ignores the orbital environment. Rust: inject survivors/factors (see §8).
9. **Caches** are dict cleared entirely at 20000 entries (thrash). Use LRU.
10. **Ice ages** are excluded from hazard scan and skip losses but appear in events/signs; their duration is capped at 300 kyr silently; onset detection on a 1000-yr grid can miss short excursions. Acceptable but document; Rust could detect crossings analytically by root-finding.
11. **Wave aggregation** gives inland regions (coast ≥ 150 km) a 2% coastal share — likely intended 0. Keep as parameter.
12. **Unused tech fields** \`grid\`, \`pop_scale\`; \`thermal_radius_km\` unused by chains; \`exclusion_km\` unused.
13. Skip auto mode picks scale 5 even if still over budget; ice ages are not counted in budget.
14. \`round()\` in Python is banker's rounding (nuclear target count, warheads_used); specify \`round_half_even\` if exact parity with Python numbers matters, otherwise \`round()\` — choose one and test.

---

## 8. Improvements for the Rust design

1. **Layering**: \`physics\` (pure formulas, shared with local ground-hazards subsystem) → \`schedule\` (tiers + buckets, \`fn bucket(seed, tier, idx) -> SmallVec<Event>\`) → \`fill\` (typed per-kind samplers, trait \`HazardKind { fn tiers(&Planet,&Tech)->Vec<Tier>; fn fill(&mut Rng, x, ctx)->Params; fn primary(&Event)->PrimaryEffect; fn reach(&Event)->Option<f64> }\`) → \`chain\` (physical cascade) → \`query\` (hazard, signs, skip).
2. **Separate the physical cascade from the social cascade** [NEW]. Physical: primary, tsunami, dust veil, crop failure, famine (as *food supply shock*). Social (refugees, war, state collapse, knowledge loss) in a living world should be emergent in the society subsystem. Keep the Python heuristics as \`AbstractSocialCascade\` used only (a) for \`skip()\`/fast-forward or (b) when the society subsystem is not simulated; otherwise emit \`Shock{region, food_deficit, infra_loss, deaths, displaced}\` events.
3. **Typed RNG keys** and \`EventId\` enum (no string parsing in \`resolve\`).
4. **Injected survivors** [NEW]: \`trait SizeFrequency { fn survivor(&self, x: f64) -> f64 }\` with defaults from §3.2; orbits provides impact flux, tectonics provides per-boundary moment rate (Kostrov-style: Mw rate ∝ length·rate·coupling) and per-volcano rates weighted by kind (calderas only host VEI ≥ 7), stellar subsystem provides flare rate from activity and distance, epidemiology provides spillover rate from population density & livestock.
5. **Region-local hazards fed back** [NEW]: baseline glacial sea level → geography (coastline shift), dust-veil cooling and greenhouse heat → climate anomaly input (closes the "cataclysms→weather" gap), tide height → \`Site.elev_m\`.
6. **Per-agent resolution API** [NEW]: \`fn exposure(agent_pos, t0, t1) -> Vec<(NodeId, integrated_hazard)>\`; body subsystem rolls survival with stream \`(seed, "agent_fate", agent_id, node_id)\`; injuries [NEW] via injured-per-death ratio (3.0, Coburn & Spence 2002 as used in sim/hazards). Shelter/evacuation modifiers multiply node rate (e.g. reinforced building ×0.3 for shaking, being > reach from coast = 0 for waves).
7. **Perception & warnings** [NEW]: signs become observations in the perception subsystem; institutions with telescopes/seismographs (tech epoch) get *official_warnings* with probabilities = precursor reliability; agents can act (evacuate) via the action API, changing their exposure but never the schedule.
8. **Mitigation** [NEW, optional]: planetary defense — with \`tech.deflection\` capability, an impact with a detected precursor and lead ≥ L_min is deflected with probability p; implemented as a post-filter flag \`deflected\` on the event (schedule itself unchanged, so determinism kept).
9. **Aftershocks** [NEW here, exists in sim/hazards]: earthquake primary spawns aftershock sub-events (Reasenberg & Jones 1989 generic: a = −1.67, b = 0.91, c = 0.05, p = 1.08; Båth ΔM = 1.2) with stream \`(seed,"aftershock",event_id,k)\`.
10. **Exact time-window queries without lookback tables**: index the max effective duration per tier at build time instead of the LOOKBACK_BY_SCALE constants.
11. **Shared immutable outputs**: return \`Arc<Chain>\`; no deep clones; caches as LRU keyed by typed ids; \`hazard\` parallelisable over points (rayon) since pure.
12. **Units**: newtypes (\`Years\`, \`Km\`, \`Joules\`, \`Kt\`) at API boundaries.

---

## Dropped
- Russian error-message texts and docstrings (replaced by typed error enums naming the field).
- \`__pycache__\`.
- Nothing in this subsystem calls an LLM or formats prose; no modules dropped for that reason.
