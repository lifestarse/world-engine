# P2 — Orbits subsystem (orbital mechanics, secular theory, small bodies, encounters, impacts)

Source (read-only reference): \`books/ryu-an/engine/physics/orbits/\` — \`constants.py\`, \`catalog.py\`, \`kepler.py\`,
\`secular.py\`, \`system.py\`, \`smallbodies.py\`, \`encounters.py\`, \`collisions.py\`, \`nbody.py\`, \`rebound_runner.py\`,
\`verify_stability.py\`, \`compare_rebound.py\`, \`test_orbits.py\` (≈2 500 lines of Python, 59 unit tests; all pass, the 1 REBOUND test is skipped).

Status of this spec: **final** for everything in the package. Reference numbers in §6 were produced by running the Python
code on 2026-12-19.

---

## 1. Purpose and scope

The orbits subsystem is the *sky clockwork* of the world engine. It answers, deterministically and in O(modes) time for
any instant (past or future, ±millions of years):

1. **Where is every planet and moon** (heliocentric ecliptic-J2000 position, AU) at time *t*.
2. **What are its orbital elements** (mean elements; near-epoch JPL linear rates blended into Laplace–Lagrange secular theory).
3. **Long-term orbital forcing of climate** (Milankovitch): eccentricity, obliquity, climatic precession, summer
   insolation at a latitude — the driver that a climate/glaciation subsystem consumes.
4. **Procedural star systems from a seed**: star, rocky planets around a habitable-zone "home" planet, giants beyond the
   snow line, moons, home-planet spin; rejected and redrawn until secularly stable.
5. **Small bodies** (main-belt asteroids, near-Earth asteroids, Jupiter-family comets, Oort comets), each a pure function of
   (seed, family, index) — an unbounded lazily-evaluated catalogue.
6. **Encounters**: MOID (minimum orbit intersection distance), guaranteed-no-miss close-approach search, hazard scans,
   impact detection with gravitational focusing.
7. **Collision outcomes** (giant impacts down to cratering): regime (merger … supercatastrophic, hit-and-run), remnant
   masses, debris, impact-generated disk → new moon or ring, crater diameter, energy.
8. **Mutating the system with events**: an immutable event log on the system (mass changes, impact-born moons).
9. Optional **N-body validation** (REBOUND in the Python version) and mean-motion calibration.

Out of scope here (owned by other subsystems): star evolution/luminosity (\`stars\`), tidal migration, Hill/Laplace-plane
moon stability, day length, tides, sky rendering (\`clock_tides\`), climate response (\`weather\`), impact consequences on the
surface/biosphere (\`cataclysms\`).

Internal units (keep them): **distance AU, time Julian years since J2000.0 (TT), mass in solar masses for dynamics, kg for
physical masses, angles radians internally / degrees in stored records, frame = ecliptic and equinox J2000.**

---

## 2. Data model (Rust sketches)

### 2.1 Constants (\`constants.py\`)

\`\`\`rust
pub const G_SI: f64 = 6.67430e-11;            // m^3 kg^-1 s^-2
pub const AU_M: f64 = 1.495978707e11;
pub const AU_KM: f64 = AU_M / 1000.0;
pub const DAY_S: f64 = 86400.0;
pub const YEAR_DAYS: f64 = 365.25;            // Julian year
pub const YEAR_S: f64 = YEAR_DAYS * DAY_S;    // 31_557_600
pub const GM_SUN_SI: f64 = 1.32712440018e20;
pub const MSUN_KG: f64 = GM_SUN_SI / G_SI;    // ≈1.98841e30
pub const MEARTH_KG: f64 = 5.9722e24;
pub const REARTH_KM: f64 = 6371.0;
pub const MMOON_KG: f64 = 7.342e22;
pub const C_SI: f64 = 299_792_458.0;
pub const MU_SUN: f64 = GM_SUN_SI * YEAR_S * YEAR_S / (AU_M * AU_M * AU_M); // 39.47692641425194 AU^3/yr^2
pub const C_AU_YR: f64 = C_SI * YEAR_S / AU_M;                               // 63241.07708426628
pub const AU_YR_TO_KMS: f64 = AU_KM / YEAR_S;                                // ≈4.74047
pub const TWO_PI: f64 = 2.0 * PI;
pub const DEG: f64 = PI / 180.0;
pub const ARCSEC: f64 = DEG / 3600.0;
pub const MT_TNT_J: f64 = 4.184e15;
\`\`\`

### 2.2 Orbital elements and states

\`\`\`rust
/// Angles in radians. Ellipse only (0 <= e < 1). Python dict keys: a,e,inc,node,argp,M,varpi.
pub struct Elements { pub a: f64 /*AU*/, pub e: f64, pub inc: f64, pub node: f64, pub argp: f64,
                      pub mean_anomaly: f64, pub varpi: f64 /* = node+argp */ }
/// Shape-only elements used by MOID (no phase).
pub struct OrbitShape { pub a: f64, pub e: f64, pub inc: f64, pub node: f64, pub argp: f64 }
pub struct StateVec { pub r: [f64;3] /*AU*/, pub v: [f64;3] /*AU/yr*/ }
\`\`\`

### 2.3 System (Python: one JSON dict, schema 2; schema 1 also loads)

\`\`\`rust
pub struct StarSystem {
    pub schema: u32,                 // 2
    pub seed: Option<SeedKey>,       // None for the Solar System ("solar" used for small bodies)
    pub name: String,                // "Solar" or "S{seed}"
    pub star: Star,
    pub planets: Vec<Planet>,        // sorted by a ascending (generator guarantees)
    pub moons: Vec<Moon>,            // original moons first, impact-born ones after, sorted by (born_yr, name)
    pub home: BodyId,                // planet name, "Earth" for Solar
    pub spin: Spin,                  // spin state of the home planet
    pub belts: Belts,
    pub events: Vec<OrbitEvent>,     // sorted by (t_yr, target, id)
    pub secular: SecularModel,       // precomputed modes (derived; may be rebuilt from planets)
    pub generation_attempt: Option<u32>, pub stable_secular: Option<bool>, // generated systems only
}
pub struct Star { pub mass_msun: f64 /*0.85..1.12 generated*/, pub radius_km: f64, pub luminosity_lsun: f64 }
pub enum PlanetKind { Rocky, Giant }
pub struct Planet {
    pub name: String,            // "Mercury".."Neptune" or "P1".."Pn" (index after sorting by a)
    pub kind: PlanetKind,
    pub mass_msun: f64, pub mass_kg: f64, pub radius_km: f64,
    pub a_au: f64, pub e: f64, pub i_deg: f64,   // epoch J2000 values
    pub l_deg: f64,              // mean longitude at epoch
    pub varpi_deg: f64, pub node_deg: f64,
    pub n_deg_yr: f64,           // mean motion (deg/yr) — mean longitude rate
    pub rates_per_yr: Option<LinearRates>, // JPL rates (Solar only), per year
    pub barycenter: bool,        // elements refer to planet+moons barycenter (Earth only in Solar)
}
pub struct LinearRates { pub a: f64 /*AU/yr*/, pub e: f64 /*1/yr*/, pub i: f64, pub varpi: f64, pub node: f64 /*deg/yr*/ }
pub struct Moon {
    pub name: String, pub parent: String,
    pub a_km: f64, pub e: f64, pub i_deg: f64 /* to ecliptic */, pub l_deg: f64, pub varpi_deg: f64, pub node_deg: f64,
    pub mass_kg: f64, pub radius_km: f64,
    pub varpi_rate_deg_yr: f64, pub node_rate_deg_yr: f64,
    pub n_deg_yr: Option<f64>,   // None => Kepler from parent+moon mass
    pub born_yr: Option<f64>,    // None => exists forever; Some(t) => exists for t >= born (also its phase epoch)
    pub phase_nominal: bool,     // catalog phases are conventional, not ephemeris (Solar moons around Mars/Jupiter/Saturn)
}
pub struct Spin {
    pub planet: String,
    pub obliquity_deg: f64,            // at t=0
    pub precession_arcsec_yr: f64,     // psi = alpha*cos(obliquity); Earth 50.385
    pub pole_longitude_deg: f64,       // phase phi0 of the spin axis in the obliquity solution (Earth: 90)
    pub rotation_h: f64,
}
pub struct Belts { pub asteroid: AsteroidBelt, pub home_a: f64 }
pub struct AsteroidBelt { pub a_min: f64, pub a_max: f64, pub giant_a: f64 /* first giant's a, for Kirkwood gaps */ }
pub struct OrbitEvent {
    pub id: String,              // 12 hex chars (sha256) ; impactor record gets "{id}-i"
    pub t_yr: f64, pub target: String, pub regime: Regime, pub mass_after_kg: f64,
    pub new_moon: Option<String>, pub ring_mass_kg: Option<f64>,
    pub destroyed: Option<bool>, pub impact_on: Option<String>,  // impactor record only
}
\`\`\`

### 2.4 Secular model

\`\`\`rust
pub struct SecularModel {
    pub names: Vec<String>,
    pub g: Vec<f64>,  pub s: Vec<f64>,           // rad/yr, used for evaluation (override or raw)
    pub g_ll_arcsec: Vec<f64>, pub s_ll_arcsec: Vec<f64>, // raw Laplace–Lagrange eigenfrequencies, "/yr, ascending
    pub e_amp: Vec<Vec<Complex64>>,              // [planet][mode]  z_j(t)   = Σ_i e_amp[j][i] · exp(i g_i t)
    pub i_amp: Vec<Vec<Complex64>>,              // [planet][mode]  zeta_j(t)= Σ_i i_amp[j][i] · exp(i s_i t)
    pub calibrated: bool,                         // frequencies replaced by La2004
}
// z = k + i h = e·exp(i varpi);  zeta = q + i p = sin(I/2)·exp(i node)
\`\`\`

### 2.5 Small bodies

\`\`\`rust
pub enum SmallKind { Asteroid, Nea, Jfc, Oort }             // ids "asteroid-17", "nea-0", ...
pub enum SmallType { C, S, M, Comet }
pub struct SmallBody {
    pub id: String, pub kind: SmallKind, pub index: u64,
    pub a_au: f64, pub e: f64, pub i_deg: f64, pub node_deg: f64, pub argp_deg: f64, pub m0_deg: f64, pub epoch_yr: f64 /*0*/,
    pub diameter_km: f64, pub density_kg_m3: f64, pub albedo: f64, pub mass_kg: f64, pub type_: SmallType,
}
\`\`\`

### 2.6 Encounters / impacts

\`\`\`rust
pub struct MoidResult { pub dist_au: f64, pub u1: f64, pub u2: f64 } // eccentric anomalies of the closest points, [0,2π)
pub struct Approach {
    pub body: String, pub target: String, pub t_yr: f64, pub dist_au: f64, pub dist_km: f64,
    pub v_rel_kms: f64,            // unperturbed relative speed ≈ v_infinity
    pub capture_radius_km: f64, pub impact: bool, pub diameter_km: f64, pub mass_kg: f64,
}
pub struct HazardScan { pub target: String, pub scanned: u64,
    pub hazardous: Vec<Hazard> /*sorted (moid, body)*/, pub approaches: Vec<Approach> /*sorted (t, body)*/ }
pub struct Hazard { pub body: String, pub moid_au: f64, pub diameter_km: f64 }

pub enum Regime { Merger, MergerWithDisk, PartialAccretion, Erosion, Disruption, Supercatastrophic, HitAndRun }
pub enum Forms { Moon, Ring }
pub struct CollisionOutcome {
    pub regime: Regime, pub swapped: bool,
    pub target_mass_after_kg: f64, pub impactor_mass_after_kg: f64,
    pub contact_speed_kms: f64, pub speed_raised_to_escape: bool,
    pub energy_j: f64, pub energy_mt: f64,
    pub q_r_j_kg: f64, pub q_star_j_kg: f64, pub q_ratio: f64,
    pub v_esc_kms: f64, pub v_over_vesc: f64, pub v_hit_and_run_over_vesc: f64,
    pub largest_mass_kg: f64, pub second_mass_kg: f64, pub debris_mass_kg: f64,
    pub disk_mass_kg: f64, pub disk_lunar_masses: f64,
    pub new_moon_mass_kg: f64, pub new_moon_a_km: Option<f64>, pub ring_mass_kg: f64,
    pub crater_km: Option<f64>, pub surface_shattered: bool, pub forms: Option<Forms>,
}
pub enum MoonFate { Intact, Ring, StrengthBound, Marginal }
pub struct ClimateForcing { pub t_yr: f64, pub eccentricity: f64, pub obliquity_deg: f64,
    pub perihelion_longitude_deg: f64 /* from moving equinox */, pub climatic_precession: f64 /* e·sin(ϖ̃) */,
    pub summer_insolation_w_m2: f64, pub latitude_deg: f64, pub summer_solstice: Solstice /*June|December*/,
    pub obliquity_reliable: bool }
\`\`\`

---

## 3. Algorithms (exact)

### 3.1 Angle helpers

* \`wrap_pi(x)\`: y = fmod(x, 2π); if y > π: y −= 2π; elif y ≤ −π: y += 2π. Range (−π, π].
* \`wrap_2pi(x)\`: y = fmod(x, 2π); y<0 ⇒ y+2π. Range [0, 2π).
  (Rust: use \`%\` on f64, which is C fmod — same semantics.)

### 3.2 Kepler equation (\`kepler.solve_kepler\`, tol = 1e-13)

Input M (any real), 0 ≤ e < 1 (else error).
1. m = wrap_pi(M); if e == 0 or m == 0 return m.
2. sign = sign(m); m = |m|; bracket lo=0, hi=π.
3. Starter x = m + e·sin m / max(1e-12, 1 − sin(m+e) + sin m); clamp to [lo,hi].
4. Up to 80 iterations: f = x − e sin x − m; if f>0 hi=x else lo=x; d = 1 − e cos x;
   nx = x − f/d if d>0 else (lo+hi)/2; if nx ∉ [lo,hi] nx = (lo+hi)/2; if |nx−x| ≤ tol·(1+|x|) { x=nx; break }; x=nx.
5. return sign·x.
Encounter code calls it with tol=1e-9 (fast path).

### 3.3 Orbit frame and positions

P = (cΩ cω − sΩ sω cI, sΩ cω + cΩ sω cI, sω sI); Q = (−cΩ sω − sΩ cω cI, −sΩ sω + cΩ cω cI, cω sI).
* \`orbit_position(a,e,I,Ω,ω,M)\`: E = kepler; x = a(cos E − e), y = a√(1−e²) sin E; r = P·x + Q·y.
* \`orbit_state(..., mu)\`: rate = √(mu/a) / (a(1 − e cos E)); vx = −a sin E·rate, vy = a√(1−e²) cos E·rate; v = P vx + Q vy.
* \`period_years(a, mu) = 2π √(a³/mu)\`; mu for a planet = MU_SUN·(M★ + m_p) (masses in Msun).

### 3.4 State → osculating elements (\`state_to_elements\`)

energy = v²/2 − mu/r; energy ≥ 0 ⇒ error "not elliptic". a = −mu/(2·energy). h = r×v, inc = acos(clamp(h_z/|h|)).
Node vector n = (−h_y, h_x); node = wrap_2pi(atan2(n_y,n_x)) if |n| > 1e-14 else 0.
e-vector = ((v² − mu/r) r − (r·v) v)/mu. In-plane basis u = (cos Ω, sin Ω, 0), w = (h × u)/|h|.
If e > 1e-12: argp = wrap_2pi(atan2(e·w, e·u)); p̂ = e/|e|, q̂ = (h × p̂)/|h|; cosE = (r·p̂)/a + e; sinE = (r·q̂)/(a√(1−e²));
E = atan2; M = wrap_2pi(E − e sin E). Else argp = 0, M = wrap_2pi(atan2(r·w, r·u)) (argument of latitude).
varpi = wrap_2pi(node+argp).

### 3.5 Catalog (Solar System) — embed as Rust consts

Source citations to keep: **Standish (JPL), "Keplerian Elements for Approximate Positions of the Major Planets", 1800–2050 AD
table**; **La2004, Laskar et al. 2004** for fundamental frequencies; **Meeus** mean lunar elements; **IAU** pole RA/Dec J2000.

PLANET_ELEMENTS (a AU, e, i°, L°, ϖ°, Ω°) and rates per **century** (same order). Earth = Earth–Moon barycentre.

| name | a | e | i | L | ϖ | Ω | ȧ | ė | i̇ | L̇ | ϖ̇ | Ω̇ |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Mercury | 0.38709927 | 0.20563593 | 7.00497902 | 252.25032350 | 77.45779628 | 48.33076593 | 0.00000037 | 0.00001906 | −0.00594749 | 149472.67411175 | 0.16047689 | −0.12534081 |
| Venus | 0.72333566 | 0.00677672 | 3.39467605 | 181.97909950 | 131.60246718 | 76.67984255 | 0.00000390 | −0.00004107 | −0.00078890 | 58517.81538729 | 0.00268329 | −0.27769418 |
| Earth | 1.00000261 | 0.01671123 | −0.00001531 | 100.46457166 | 102.93768193 | 0.0 | 0.00000562 | −0.00004392 | −0.01294668 | 35999.37244981 | 0.32327364 | 0.0 |
| Mars | 1.52371034 | 0.09339410 | 1.84969142 | −4.55343205 | −23.94362959 | 49.55953891 | 0.00001847 | 0.00007882 | −0.00813131 | 19140.30268499 | 0.44441088 | −0.29257343 |
| Jupiter | 5.20288700 | 0.04838624 | 1.30439695 | 34.39644051 | 14.72847983 | 100.47390909 | −0.00011607 | −0.00013253 | −0.00183714 | 3034.74612775 | 0.21252668 | 0.20469106 |
| Saturn | 9.53667594 | 0.05386179 | 2.48599187 | 49.95424423 | 92.59887831 | 113.66242448 | −0.00125060 | −0.00050991 | 0.00193609 | 1222.49362201 | −0.41897216 | −0.28867794 |
| Uranus | 19.18916464 | 0.04725744 | 0.77263783 | 313.23810451 | 170.95427630 | 74.01692503 | −0.00196176 | −0.00004397 | −0.00242939 | 428.48202785 | 0.40805281 | 0.04240589 |
| Neptune | 30.06992276 | 0.00859048 | 1.77004347 | −55.12002969 | 44.96476227 | 131.78422574 | 0.00026291 | 0.00005105 | 0.00035372 | 218.45945325 | −0.32241464 | −0.00508664 |

INVERSE_MASS (M☉/m): Mercury 6023600.0, Venus 408523.71, Earth 328900.56 (Earth+Moon), Mars 3098708.0, Jupiter 1047.3486,
Saturn 3497.898, Uranus 22902.98, Neptune 19412.24.
RADIUS_KM: 2439.7, 6051.8, 6371.0, 3389.5, 69911.0, 58232.0, 25362.0, 24622.0.
MASS_KG: 3.3011e23, 4.8675e24, 5.9722e24, 6.4171e23, 1.89813e27, 5.6834e26, 8.6813e25, 1.02413e26.
Rocky = Mercury..Mars; Giant = Jupiter..Neptune. Planet record: mass_msun = 1/INVERSE_MASS; n_deg_yr = L̇/100;
rates_per_yr = each century rate / 100; barycenter = (name == Earth).

POLES_RA_DEC (deg): Mars (317.681, 52.887), Jupiter (268.057, 64.495), Saturn (40.589, 83.537).

MOONS: (parent, a km, e, i°, L0°, ϖ0°, Ω0°, mass kg, radius km, ϖ̇ °/yr, Ω̇ °/yr, n °/yr or None)

| moon | parent | a | e | i | L0 | ϖ0 | Ω0 | mass | R | ϖ̇ | Ω̇ | n |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Moon | Earth | 384399 | 0.0549 | 5.145 (ecl.) | 218.3164 | 83.3532 | 125.0445 | 7.342e22 | 1737.4 | 40.690137 | −19.34136 | 4812.678812 |
| Io | Jupiter | 421700 | 0.0041 | 0.05 (eq.) | 0 | 0 | 0 | 8.932e22 | 1821.6 | 0 | 0 | 203.488955·365.25 |
| Europa | Jupiter | 671034 | 0.0094 | 0.47 | 90 | 0 | 0 | 4.800e22 | 1560.8 | 0 | 0 | 101.374724·365.25 |
| Ganymede | Jupiter | 1070412 | 0.0013 | 0.20 | 225 | 0 | 0 | 1.482e23 | 2634.1 | 0 | 0 | (3·n_Europa − n_Io)/2 |
| Callisto | Jupiter | 1882709 | 0.0074 | 0.19 | 270 | 0 | 0 | 1.076e23 | 2410.3 | 0 | 0 | None |
| Titan | Saturn | 1221870 | 0.0288 | 0.34 | 0 | 0 | 0 | 1.3452e23 | 2574.7 | 0 | 0 | None |
| Phobos | Mars | 9376 | 0.0151 | 1.08 | 0 | 0 | 0 | 1.0659e16 | 11.27 | 0 | 0 | None |
| Deimos | Mars | 23463 | 0.0002 | 1.79 | 0 | 0 | 0 | 1.4762e15 | 6.2 | 0 | 0 | None |

Phases of non-Moon satellites are conventional; Io/Europa/Ganymede satisfy the **Laplace resonance L1 − 3L2 + 2L3 = 180°** exactly.
Moons whose parent has a pole entry get phase_nominal = true and their (i, Ω) converted from the planet equator to the
ecliptic (§3.6). Moon: not converted, phase_nominal = false.

LASKAR_G ("/yr, ascending): 0.673, 3.088, 4.257, 5.59, 7.452, 17.368, 17.916, 28.245.
LASKAR_S: −26.348, −18.850, −17.755, −7.05, −5.59, −2.993, −0.692, 0.0.
EARTH_OBLIQUITY_DEG 23.4393; EARTH_PRECESSION_ARCSEC_YR 50.385 (luni-solar); EARTH_ROTATION_H 23.9344696;
EARTH_DYNAMICAL_ELLIPTICITY 0.0032738.

Solar system record: star {mass 1, radius 695700 km, L 1}; home "Earth"; spin {Earth, 23.4393°, 50.385"/yr,
pole_longitude 90°, rotation 23.9344696 h}; belts asteroid {a_min 2.06, a_max 3.27, giant_a 5.2029}, home_a 1.0;
secular = build_secular(planets, 1.0, override = La2004 g,s).

### 3.6 Planet-equator → ecliptic conversion (\`_equator_to_ecliptic\`)

ra,dec of pole (rad), ε = 23.4393°. Pole equatorial unit vector (cosδ cosα, cosδ sinα, sinδ), rotated to ecliptic:
pole = (px, cosε·py + sinε·pz, −sinε·py + cosε·pz). norm = hypot(pole.x, pole.y); ex = (−pole.y/norm, pole.x/norm, 0);
ey = pole × ex. Local angular-momentum direction: (sin i sin Ω, −sin i cos Ω, cos i); h = local.x·ex + local.y·ey + local.z·pole.
Result: i_ecl = acos(clamp(h.z)) [deg], Ω_ecl = atan2(h.x, −h.y) [deg] mod 360.
Reference: Titan → (28.3922°, 169.5275°); Io → (2.2667°, 337.8246°); Phobos → (27.7974°, 82.9079°).

### 3.7 Laplace–Lagrange secular theory (\`secular.build_secular\`) — Murray & Dermott (1999) ch. 7

Laplace coefficient b_s^(j)(α) = (1/π)∫₀^{2π} cos(jψ)/(1 − 2α cosψ + α²)^s dψ by the periodic trapezoid rule with
N = max(256, ⌊64 / max(1e-3, 1−α)⌋) nodes: b = (2π/N)/π · Σ_{m=0}^{N−1} f(2πm/N).
(Reference: b_{3/2}^{(1)}(0.5) = 2.5805000300273355; b_{3/2}^{(2)}(0.5) = 1.5580264437541294; b_{1/2}^{(0)}(0.5) equals the
series 2Σ [ (2n)!/(4ⁿ n!²) ]² 0.25ⁿ to 1e-9.)

For planets j,k (masses m in Msun, a in AU, M★): n_j = √(MU_SUN·M★·(1 + m_j/M★)/a_j³) [rad/yr].
For j≠k: α = min(a_j,a_k)/max(a_j,a_k); ᾱ = α if a_k > a_j else 1;
pref = ¼ · n_j · m_k/(M★ + m_j) · α · ᾱ;
A_jj += pref·b_{3/2}^{(1)}(α); A_jk = −pref·b_{3/2}^{(2)}(α); B_jj −= pref·b_{3/2}^{(1)}(α); B_jk = +pref·b_{3/2}^{(1)}(α).
GR perihelion precession: A_jj += 3·n_j·MU_SUN·M★ / (C_AU_YR² · a_j · (1 − e_j²)).
Symmetrise: w_j = m_j n_j a_j², ρ_j = √w_j; S_rc = M_rc·ρ_r/ρ_c, then S ← (S + Sᵀ)/2.
Eigen-decompose with cyclic **Jacobi rotation** (≤80 sweeps, stop when off-diagonal Σa_ij² < 1e-40; skip a_pq == 0;
θ = (a_qq − a_pp)/(2a_pq); t = sgn(θ)/(|θ| + √(θ²+1)) with sgn(0)=+1; c = 1/√(t²+1); s = t·c; rotate columns, rows,
and V). Sort eigenpairs by eigenvalue ascending. g = eig(S_A), s = eig(S_B) (rad/yr).
If a frequency override is given ("/yr lists, ascending), **replace** g,s by override·ARCSEC but keep the LL eigenvectors.
Initial values: z0_j = e_j·exp(i ϖ_j); ζ0_j = sin(I_j/2)·exp(iΩ_j) (note: negative I gives negative magnitude — keep the
literal formula).
Amplitudes: coeff_i = Σ_r V[r][i]·ρ_r·x0_r; amp[j][i] = V[j][i]/ρ_j · coeff_i.
Evaluation \`secular_state(j, t)\`: z = Σ_i amp_e[j][i]·exp(i g_i t), ζ = Σ_i amp_i[j][i]·exp(i s_i t). At t=0 reproduces
the initial conditions exactly (test 1e-10).
Raw Solar eigenfrequencies (reference, "/yr): g = 0.6345, 2.7076, 3.7322, 5.8748, 7.4268, 17.3768, 18.0354, 22.5119;
s = −25.9873, −18.7467, −17.6374, −6.5706, −5.2010, −2.9094, −0.6788, −0.0 (invariable plane, |s8| < 1e-6).

Secular e-bound (\`secular_e_bounds\`): e_max,j = Σ_i |amp_e[j][i]|. Solar: 0.2332, 0.0721, 0.0649, 0.1401, 0.0605, 0.0830, 0.0774, 0.0142.
\`secular_stable\`: false if max bound > SECULAR_E_LIMIT = 0.3; for each adjacent pair, mutual Hill
R_H = ½(a1+a2)·((m1+m2)/(3M★))^{1/3}; unstable if a1(1+e1,max) + SECULAR_HILL_MARGIN(=2.0)·R_H ≥ a2(1 − e2,max).
\`hill_spacing(p1,p2) = (a2 − a1)/R_H\`.

### 3.8 Planet mean elements at time t (\`planet_elements\`)

BLEND_START_YR = 100, BLEND_END_YR = 300. t must be finite.
L = (L0 + n_deg_yr·t)·DEG (no wrap).
*Coarse mode*: e, |I|, ϖ, Ω frozen at epoch values.
*Fine mode*: (z, ζ) = secular_state(t). If the planet has linear rates:
* a += ȧ·clamp(t, −300, 300) (a is never secular-evolved otherwise).
* weight w = 1 for |t| ≤ 100; w = 1 − x²(3 − 2x), x = (|t| − 100)/200 for 100 < |t| < 300; 0 for |t| ≥ 300.
* if w > 0: e_l = e0 + ė t; I_l = (I0 + İ t)°; ϖ_l, Ω_l likewise; z_l = e_l e^{iϖ_l}; ζ_l = sin(I_l/2) e^{iΩ_l};
  z = w z_l + (1−w) z; ζ = w ζ_l + (1−w) ζ.
e = min(0.95, |z|); ϖ = atan2(z); I = 2 asin(min(1, |ζ|)); Ω = atan2(ζ).
Return {a, e, inc, node, argp = ϖ − Ω, M = L − ϖ, varpi}. Continuity at ±100/±300 to 1e-7 (test).

### 3.9 Moons and body positions

\`moon_relative(moon, t)\` (AU, relative to parent): n = moon.n_deg_yr or 360·YEAR_S / (2π √((a_km·1000)³ / (G(M_p + m)))) °/yr;
epoch = born_yr or 0; dt = t − epoch; L = L0 + n dt; ϖ = ϖ0 + ϖ̇ dt; Ω = Ω0 + Ω̇ dt; position = orbit_position(a_km/AU_KM,
e, I, Ω, ϖ−Ω, L−ϖ). (No evection/variation — Moon distance range 363 300–405 500 km ± 3000.)
Moon "alive" iff born_yr is None or t ≥ born_yr; querying a not-yet-born moon is an error.
\`body_position(name, t, coarse)\`: moon ⇒ position(parent) + relative. Planet ⇒ orbit_position(planet_elements); if
planet.barycenter, subtract Σ_alive-moons f·rel with f = m_moon/(m_p + m_moon) (Earth–Moon barycentre ⇒ Earth).
Invariant: (m_E·r_E + m_M·r_M)/(m_E+m_M) == EMB position to 1e-10.
\`snapshot(t, focus)\`: focus planet (or the parent of a focus moon) in fine mode, other planets coarse, plus all alive moons
of the focus planet ("detail": fine/coarse). Unknown focus ⇒ error.

### 3.10 Spin, obliquity, insolation — Milankovitch (\`secular.py\`)

Precession constant (generated systems; \`precession_constant\`):
n_orb = √(MU_SUN·M★/a³)/YEAR_S [rad/s]; ω = 2π/(rotation_h·3600); torque = n_orb² + Σ_moons [G(M_p + m)/a_m³ · m/(M_p + m) / (1 − e_m²)^{3/2}];
α = 1.5 · H · torque / ω · YEAR_S / ARCSEC ["/yr], H = dynamical ellipticity. Earth check: α = 55.365"/yr, ψ = α cos ε ≈ 50.8.
psi stored = α·cos(obliquity).

Obliquity (linear theory with resonance clamp): ψ = precession·ARCSEC, φ0 = pole_longitude·DEG, MAX_MODE_AMPLITUDE = 12°.
wave(t) = −Σ_k scale_k · (2 s_k / w_k) · Im( A_k · e^{−iφ0} · e^{i(ψ + s_k)t} ) over modes with s_k ≠ 0 and |s_k| ≥ 1e-9|ψ|,
where A_k = i_amp[home][k], w_k = ψ + s_k, but if |w_k| < 0.05|ψ| then w_k = ±0.05|ψ| (+ if w ≥ 0);
gain = 2|s_k/w_k||A_k|; scale = min(1, 12°/gain) (1 if gain = 0). (The exponent keeps the unclamped ψ+s_k.)
ε(t) = clamp(ε0 − wave(0) + wave(t), 0, π/2).
\`obliquity_resonances\`: modes (s_k ≠ 0) with |ψ + s_k| < 0.05|ψ| or gain > 12° (gain = ∞ if w = 0) → list {mode, s "/yr,
linear amplitude °}. \`obliquity_reliable\` = list empty.
Obliquity rate = (ε(t+50) − ε(t−50))/ARCSEC ["/century]. Earth today: −46.8 ± 2 "/century.

Daily-mean insolation (Berger 1978 form): x = −tanφ tanδ; h0 = π if x ≤ −1, 0 if x ≥ 1, else acos x;
Q = S/π · (1/ρ²) · (h0 sinφ sinδ + cosφ cosδ sin h0), ρ = r/a.

\`climate_forcing(t, latitude=65°, S=None)\`: S defaults to 1361·L★/a_home² (W/m²). z = secular z of the spin planet;
e = |z|; ϖ = arg z (0 if e=0); moving = (ϖ + ψ t) mod 2π (perihelion from moving equinox);
south = latitude < 0; true anomaly at local summer solstice ν = (0.5π if south else 1.5π) − moving;
ρ = (1 − e²)/(1 + e cos ν); Q = insolation(φ, δ = −ε if south else ε, ρ, S).
Outputs ClimateForcing (climatic precession = e·sin(moving)). Errors: non-finite t, |lat| > 90.
\`forcing_series(t0,t1,step)\`: step>0; count = ⌊(t1 − t0)/step + 1e-9⌋ + 1.

\`cycle_periods(top=4)\`: e-terms (|amp_e|, g), i-terms (|amp_i|, s).
Eccentricity rows: for each pair a<b with |g_a − g_b| > 0: (amp_a·amp_b, 2π/|g_a − g_b|).
Obliquity rows: for s ≠ 0, ψ+s ≠ 0: (amp·|s/(ψ+s)|, 2π/|ψ+s|). Precession rows: ψ+g ≠ 0: (amp, 2π/|ψ+g|).
Each list sorted by weight desc, top N periods rounded to 0.1 yr.
Solar reference: ecc 94882.5, 405633.8, 123853.2, 98848.3; obliquity 41097.2, 53916.9, 39718.1, 29906.5; precession 23718.0, 18974.8, 22407.8, 19128.3.

### 3.11 Procedural system generator (\`make_system\`, \`_draw_system\`)

RNG streams: \`rng(parts…)\` = seed a PRNG with the first 16 bytes (big-endian u128) of SHA-256("p1|p2|…") (parts \`str()\`-joined with "|").
Attempt loop: for attempt in 0..MAX_GENERATION_ATTEMPTS(=64): key = seed if attempt == 0 else "{seed}#{attempt}";
draw; record generation_attempt; stable_secular = secular_stable; break if stable. (If none stable, the 64th is returned with
stable_secular=false — see §7.) Seeds 24, 37, 121, 127, 184 need attempt 1 (seeds 0–199).

Draw order from stream "system|key" (order matters for reproducibility):
1. M★ = U(0.85, 1.12); L★ = M★⁴; hz = √L★; snow = 2.7·hz; R★ = 695700·M★^0.8 km.
2. home_a = hz·U(0.95, 1.08).
3. inner rocky: k = randint(1,2) times: x /= U(1.42, 1.85), append (x starts at home_a).
4. outer rocky: k = randint(1,2) times: x *= U(1.42, 1.75), append only if x < 0.72·snow (x keeps growing).
5. sort rocky a; for each: home ⇒ mass = M⊕·U(0.8,1.25), else M⊕·exp(U(ln 0.06, ln 1.0)); radius = 6371·(m/M⊕)^0.27 km.
6. giants: x = snow·U(1.25, 1.75); count = randint(2,4); first mass = 1.898e27·exp(U(ln .35, ln 1.4)), others
   M⊕·exp(U(ln 14, ln 120)); radius = 69911·min(1.05, max(0.35, mj^0.25 if mj < 0.3 else 0.74 + 0.1·mj)), mj = m/1.898e27;
   after each, x *= U(1.8, 2.5).
Per planet idx (stream "planet|key|idx"): name "P{idx+1}"; e = min(0.09, |N(0,0.025)|); I = min(4, |N(0,1.2)|)°;
L, ϖ, Ω = U(0,360); n_deg_yr = 360/period_years(a, MU_SUN(M★ + m)); no rates; barycenter false.
Home moons (stream "moons|key|{home}"), \`_home_moon_orbits\`: count = choice([0,1,1,1,2]); R_Hill = a·AU_KM·(m/(3 M★ MSUN_KG))^{1/3};
limit = 0.4·R_Hill (MOON_MAX_HILL_FRACTION); per moon: mass = M_p·exp(U(ln 1e-4, ln 0.018)), factor = U(35, 75);
moon 0: a = min(limit, R_p·factor); moon 1: a2 = min(limit, a1·(2 + 2.5(factor−35)/40)); stop if a2 < 1.3 a1;
x = 2(a2 − a1)/(8(a1 + a2)) (MOON_MIN_HILL_SPACING = 8); room = 3 M_p x³ − m1; stop if room < 1e-5 M_p; m2 = min(mass, room).
Then for each accepted orbit \`_gen_moon\` from the same stream: ρ = U(1500,3400); R = (3m/(4πρ))^{1/3}; e = min(0.08,|N(0,0.025)|);
I = min(8,|N(0,2.5)|); L, ϖ, Ω = U(0,360); rates 0; n None; name "{planet}-m{k}".
Giant moons (stream "moons|key|{name}"): a = R_p·U(5,8); count randint(2,3); each: mass = M_p·exp(U(ln 1e-6, ln 1e-4)); gen_moon; a *= U(1.7, 2.4).
Spin (stream "spin|key"): rotation = U(18,32) h; obliquity = U(12,34)°; H = 0.0033·(24/rotation)²; α = precession_constant(home moons);
psi = α cos(obliquity); pole_longitude = U(0,360) (drawn last).
Belts: giant_a = first giant a; a_max = 0.63·giant_a; a_min = 1.25·max(rocky a); if a_min ≥ a_max: a_min = 0.8·a_max.
secular = build_secular(planets, M★) (no override).
Generator invariants (tests, seeds 0..59/0..199): a strictly increasing; mutual Hill spacing > 3.5; e < 0.3 and
0 ≤ ε ≤ 90° at t ∈ {−5e5, 1e5, 9e5}; home moons ≤ 0.4 R_Hill and, when two, a1 < a2 with ≥ 8 mutual Hill radii.

Python's PRNG is Mersenne Twister with Python's \`random()\`/\`gauss()\` (Box–Muller with cached second value)/\`randint\`
(rejection on getrandbits). Bit-for-bit reproduction is *not* required for the Rust engine (see §8); statistical tests are.

### 3.12 Small bodies (\`smallbodies.py\`)

Stream: SHA-256("{seed}|{kind}|{index}")[..16] (seed default "solar"). Each body depends only on (seed, kind, index).
Size–frequency anchors N(>D) (D km, N), power law between anchors (orders of magnitude from observational estimates; the
last anchor is the catalogue's upper edge):
* asteroid: (1, 1.1e6), (10, 8.0e3), (100, 200), (900, 1)
* nea: (0.14, 2.5e4), (1, 950), (10, 4), (35, 0.5)
* jfc: (1, 1.0e3), (60, 0.42)
* oort: (1, 1.0e11), (100, 1.0e7)
Sampling (inverse CDF, uniform in rank): target = N_hi − u(N_hi − N_lo); find first segment with target ≥ n2;
D = d1·(target/n1)^{ln(d2/d1)/ln(n2/n1)}.
\`count_larger(kind, D)\`: 0 if D ≥ D_last; N_first if D ≤ D_first; else n1·(D/d1)^{ln(n2/n1)/ln(d2/d1)} on the segment containing D.
\`impact_rate_per_year(D) = 1.5e-6 · D^{−2.2}\` (≈1 per 0.67 Myr for 1 km, 1 per ~100 Myr for 10 km). D ≤ 0 or non-finite ⇒ error.
Taxonomy: (C, p .60, ρ 1400, albedo .05), (S, .30, 2700, .20), (M, .10, 5300, .15) — cumulative pick u ≤ acc.
Comets (jfc, oort): ρ = 600, albedo 0.04, type Comet. mass = π/6·ρ·(1000 D)³.
Kirkwood gaps: period ratios to the giant 3, 2.5, 7/3, 2 ⇒ a_res = a_giant·ratio^{−2/3}; in gap if |a − a_res| < 0.012·a_res.
Orbit draws (degrees):
* asteroid: ≤64 tries a = U(a_min, a_max) until not in a gap; e = min(0.4, |N(0,0.14)|); I = min(35, |N(0,9)|).
* nea: ≤64 tries a = home_a·exp(U(ln .7, ln 3.2)), e = U(0.05,0.8) until q = a(1−e) < 1.3 home_a; I = min(60, |N(0,20)|).
* jfc: q = U(0.9, 5.5)·home_a; a = max(1.15 q, giant_a·U(0.55, 2.0)); e = 1 − q/a; I = min(40, |N(0,11)|).
* oort: a = exp(U(ln 2000, ln 40000)); q = U(0.3, 8)·home_a; e = 1 − q/a; I = acos(U(−1,1)) (isotropic, may be retrograde).
Then Ω, ω, M0 = U(0,360), diameter, taxonomy u. epoch 0.
Position: unperturbed Kepler with n = √(MU_SUN·M★/a³) (small-body mass ignored), M = M0 + n(t − epoch).

### 3.13 MOID (\`encounters.moid\`, samples = 360)

Golden-section minimiser \`golden(f, lo, hi, iters)\` (G = (√5−1)/2; returns (x, f) of the better interior point).
1. If e2 > e1 swap (and swap u1/u2 back). Curve 1 parameterised by **true anomaly** (keeps the pericentre at e→1); curve 2 by
   eccentric anomaly.
2. nearest_u2(point, iters=14): u = atan2(y/b2, (x + a2 e2)/a2) after projecting point onto orbit-2 plane (P2,Q2); if e2 ≥ 0.3,
   take the best of 16 shifts u + 2πk/16; then golden on [u − 0.35, u + 0.35].
3. Grid f1 = i·2π/360: if e2 < 0.3 use the projection only, else nearest_u2. Candidates = cyclic local minima of d².
4. For the 6 best candidates: refine f1 by golden over ±step then ±step/12 (14 iters each, objective nearest_u2(·,12));
   u2 = nearest_u2(c1(f1), 24); then 4 rounds of alternating golden (24 iters) on f1 and u2 with width step/40, halving.
5. Return √d², u1 = eccentric anomaly of best f1 (atan2(√(1−e²) sin f, e + cos f) mod 2π), u2 mod 2π.
Tests: coplanar circles 1 and 1.5 AU → 0.5 (1e-5); crossing (1.5, e .5) → <1e-4; vs brute force (700×700/2 grid)
got ≤ brute + 1e-9 and > brute − 0.03; symmetric under argument swap (1e-6); oort-2350 vs Earth < 0.05 AU.

### 3.14 Close-approach search with no-miss guarantee (\`close_approaches\`)

Constants: FREEZE_YR = 20, FAST_GUARD_AU = 0.004, REFINE_STEP_YR = 0.002 (below half the Earth's barycentric wobble period),
REFINE_MINIMA = 12, golden 44 iterations, velocity central difference h = 1e-5 yr.
Inputs: body, planet target, [t0, t1), threshold > 0. If t1 ≤ t0 return [].
* e_t = min(0.5, max(e_epoch, e(t0), e(t1)) + 0.03); v_max = v_peri(body) + v_peri(target, e_t), v_peri = √(mu(1+e)/(a(1−e))).
* report = threshold; threshold = max(threshold, 3·R_planet/AU_KM) (never lose real impacts with tiny thresholds).
* min_step = min(2e-5 yr (≈10.5 min), threshold/v_max/8).
* guard = 0.004 + Σ(barycentric moons) m/(M+m)·a_moon/AU_KM.
* Loop t from t0: every FREEZE_YR refreeze target elements (fast Kepler, tol 1e-9) and its shell [a(1−e), a(1+e)].
  (a) gap = max(r_body − shell_hi, shell_lo − r_body); if gap > thr+guard: t += max(min_step, (gap − thr − guard)/v_max).
  (b) approx distance to frozen target > thr+guard ⇒ same skip.
  (c) exact distance d (full body_position incl. barycentre) > thr ⇒ t += max(min_step, (d−thr)/v_max).
  (d) inside: enter = t; walk with scan = max(min_step, thr/v_max/8) while d ≤ thr; leave = min(t, t1);
      refine: grid count = max(24, min(20000, ⌈span/0.002⌉)); local minima sorted by (value, index); golden ±1 cell on the
      best 12; take global min; v_rel by central difference; v_esc = √(2GM/R); capture radius = R·√(1 + (v_esc/max(v_rel,1e-6))²)
      (Öpik gravitational focusing); impact = miss ≤ capture. Keep the row if dist ≤ report or impact. t = leave + min_step.
Tests: planted body hits Earth at t=10.000±0.001, dist < 20000 km, impact; window split [8,9.31]+[9.31,12] equals [8,12] (1e-5);
dense brute-force (0.2 d step, 30 yr, 6 NEAs with MOID<0.03) counts equal; tiny thresholds 1e-4, 2e-5 AU still report impacts.

### 3.15 Hazard scan (\`scan_hazards\`)

Defaults: target home, window [0,100] yr, kind nea, start 0, count 1000, moid_limit 0.05 AU, threshold 0.05 AU, min D 0.14 km.
Epochs: count = max(3, min(41, ⌈span/1000⌉ + 1)), evenly spaced incl. ends; drift = max over neighbours of
2a|Δz| + 4a|Δζ| + |Δa|. q_t = min a(1−e), Q_t = max a(1+e) over epochs. limit = max(moid_limit, threshold); wide = limit + drift.
Per body: skip D < min; skip if q > Q_t + wide or Q < q_t − wide; MOID at middle epoch; skip if > limit + drift·(mid+1);
m = min MOID over all epochs; hazardous if m ≤ moid_limit; search approaches if m ≤ threshold + drift.
Sort hazardous by (moid, id), approaches by (t, id). Result independent of query order.

### 3.16 Collision outcome (\`collisions.py\`) — Leinhardt & Stewart (2012); Genda, Kokubo & Ida (2012); Collins, Melosh & Marcus (2005); Benz & Asphaug (1999)

Constants: C_STAR_SMALL 5.0, C_STAR_PLANET 1.9, MU_BAR_SMALL 0.37, MU_BAR_PLANET 0.36, GIANT_MASS_KG = 10 M⊕,
STRENGTH_RADIUS_KM = 200.
default_radius_km(m, ρ=3000): m > 10M⊕ ⇒ 69911·min(1.05, (m/1.898e27)^0.25); m > 1e23 ⇒ 6371(m/M⊕)^0.27; else sphere of ρ.
roche_limit_km(R, ρ_p, ρ_s, fluid) = (2.44 if fluid else 1.26)·R·(ρ_p/ρ_s)^{1/3}.

critical_energy(M_tot, γ, b, r1, r2) [J/kg]:
R_C1 = (3M/(4π·1000))^{1/3} m; x = clamp((log10(max(R_C1,1)) − 6)/(log10(3e6) − 6), 0, 1);
c* = 5 + (1.9 − 5)x; μ̄ = 0.37 + (0.36 − 0.37)x; Q_grav = c*·0.8π·1000·G·R_C1²; Q_str = 9e3·(max(100 R_C1, 1))^{−0.36}
(9e7 erg/g at 1 cm); Q0 = Q_grav + Q_str; Q = Q0·(¼(γ+1)²/γ)^{2/(3μ̄) − 1}.
Oblique: l = (r1 + r2)(1 − b); if l < 2r2: α = clamp((3r2 l² − l³)/(4r2³), 1e-3, 1) else 1; m1 = M/(1+γ), m2 = M − m1,
μ = m1m2/M, μ_α = α m2 m1/(α m2 + m1); return Q·(μ/μ_α)^{2 − 1.5μ̄}.
hit_and_run_velocity(γ, b) [v_esc units]: Γ = (1−γ)/(1+γ); Θ = (max(0,1−b))^{2.5}; v_cr = 2.43ΓΘ − 0.0408Γ + 1.86Θ + 1.08.
crater_diameter_km(L km, v km/s, g, ρi=2700, ρt=2700, b=0.7071): sinθ = √max(1e-4, 1 − b²);
D_tc = 1.161(ρi/ρt)^{1/3}(1000L)^{0.78}(1000v)^{0.44}g^{−0.22}sinθ^{1/3} m; D_c = 3200·9.81/g; simple = 1.25 D_tc;
final = simple if simple < D_c else simple·(simple/D_c)^{0.13}; km. Strictly increasing in L.

collision_outcome(m_t, m_i, v, b=0.7071 (= 45°), r_t?, r_i?, v_is_infinity=false):
* Validate: all finite; masses > 0; v ≥ 0; 0 ≤ b < 1. b = sin(angle from normal).
* swapped = m_i > m_t ⇒ swap masses and radii. m1 ≥ m2; r default_radius; M = m1+m2; γ = m2/m1; v_esc = √(2GM/(r1+r2)).
* v in m/s; if v_is_infinity: v = √(v² + v_esc²). raised = v < v_esc; v = max(v, v_esc).
* E = ½μv² (μ reduced); Q_R = E/M; Q* = critical_energy; ratio = Q_R/Q*.
* largest = M·max(0.1, 1 − 0.5·ratio) if ratio < 1.8 else M·0.1·(ratio/1.8)^{−1.5}; ≤ M.
* v_cr = hit_and_run_velocity; b_crit = r1/(r1+r2); grazing = b > b_crit && v > v_cr·v_esc.
* if !grazing && v ≤ 1.05 v_esc: largest = M (perfect merger).
* Regime ladder: grazing && ratio < 1 ⇒ HitAndRun, largest = max(m1(1 − 0.1 ratio), min(largest, m1)),
  second = m2·max(0.1, 1 − 0.6 ratio); else largest < 0.1M ⇒ Supercatastrophic; < 0.5M ⇒ Disruption; < m1 ⇒ Erosion;
  < 0.99M ⇒ PartialAccretion; else Merger.
* debris = max(0, M − largest − second).
* Disk: if regime ∈ {Merger, PartialAccretion, Erosion} && γ ≥ 1e-8 && v ≤ 1.6 v_esc && m1 > 1e22:
  shape = exp(−((b − 0.72)/0.2)²); disk = 0.2·m2·shape·min(1, √(γ/1e-3)); disk = min(disk, 0.05M, largest); disk/m1 < 1e-12 ⇒ 0.
  disk/m1 ≥ 3e-6 ⇒ new_moon = 0.45·disk (rest falls back); else ring = disk. largest −= new_moon + ring.
  disk > 0 && Merger ⇒ MergerWithDisk.
* Crater: g = Gm1/r1²; solid = bulk density(m1,r1) ≥ 2000; if γ < 1e-3 && solid: crater(2r2/1000, v, g, min(ρ_i, 8000), 2700, b).
  If crater > 0.5·diameter(target) ⇒ crater None, surface_shattered = true.
* new_moon_a_km = 3.8·r1/1000 if new moon.
* After-masses: HitAndRun ⇒ (target, impactor) = (second, largest) if swapped else (largest, second); otherwise (largest, 0).
* Mass conservation: largest + second + debris + new_moon + ring == M (1e-9 relative).
moon_fate(R_p, ρ_p, ρ_m, d, R_m?): d ≥ fluid Roche ⇒ Intact; d < rigid ⇒ Ring; R_m None ⇒ Marginal; R_m < 200 km ⇒ StrengthBound; else Ring.

### 3.17 Applying collisions (\`apply_collision\`)

Pure function returning a new system. event_id = sha256(JSON [repr(float t), target, [repr(outcome[k]) for k in
(regime, largest, second, new_moon, ring, target_after, impactor_after)]])[:12].
mass_after = target_mass_after_kg (fallback largest). If new moon: stream "impact-moon|{seed}|{target}|{id}"; ρ = 3300;
a = new_moon_a_km or 3.8 R_p; e = 0.05u; I = 3u°; L, ϖ, Ω = U(0,360); born_yr = t; name "{target}-impact-{id[..8]}";
moons reordered (original, then born sorted by (born, name)). Ring mass recorded on the event. If impactor is a system planet:
second event "{id}-i" with mass_after = impactor_mass_after, destroyed = (≤0), impact_on = target. Events sorted (t, target, id).
\`body_mass(name, t)\`: catalogue mass overridden by mass_after of every event on that body with event.t ≤ t (in sorted order).

### 3.18 N-body adapter (\`nbody.py\`, \`rebound_runner.py\`) and calibration

Initial particles: heliocentric states from planet_elements(t0) with a scaled by a_scale[name] and mu = MU_SUN(M★ + m).
Units G = MU_SUN, star mass M★. move_to_com; integrator "whfast" (dt default = P(r_min)/20, synchronize before output) or
"ias15" (exact finish). Frames: heliocentric (r, v) of each planet at requested times; relative energy error.
\`calibrate_mean_motions\` (4 iterations, span 2000 yr, 40 frames): mean elements are not osculating (Saturn otherwise drifts
relative to the 5:2 near-resonance with Jupiter). For each planet: unwrap Δλ = wrap_pi(M+ϖ (N-body) − M−ϖ (model)) over
frames incl. (0,0); least-squares slope; scale *= 1 + (2/3)·slope/n.
Validation tools (\`verify_stability\`, \`compare_rebound\`): 200 seeds × home two-moon systems, IAS15, 300 inner-moon
orbits, fate {stable, close (< mutual Hill), changed (a ≤ 0, e ≥ 1 or |Δa/a| > 0.2)}; planets: top-4 secular-bound
systems WHFast 200 kyr, counting frames with orbit crossing; secular vs N-body e ranges and g5/g6 via windowed DFT peak.

---

## 4. Public API (Rust)

\`\`\`rust
// kepler
pub fn solve_kepler(m: f64, e: f64) -> Result<f64, OrbitError>;
pub fn orbit_position(el: &Elements) -> [f64;3];
pub fn orbit_state(el: &Elements, mu: f64) -> StateVec;
pub fn state_to_elements(s: &StateVec, mu: f64) -> Result<Elements, OrbitError>;
pub fn period_years(a: f64, mu: f64) -> f64;
// systems
pub fn solar_system() -> StarSystem;
pub fn generate_system(seed: &SeedKey) -> StarSystem;
impl StarSystem {
    pub fn planet_elements(&self, planet: BodyRef, t: Yr, detail: Detail) -> Result<Elements, OrbitError>;
    pub fn position(&self, body: BodyRef, t: Yr, detail: Detail) -> Result<[f64;3], OrbitError>; // heliocentric AU
    pub fn velocity(&self, body: BodyRef, t: Yr) -> Result<[f64;3], OrbitError>;                 // [NEW] analytic derivative
    pub fn snapshot(&self, t: Yr, focus: Option<BodyRef>) -> Snapshot;
    pub fn mass_at(&self, body: BodyRef, t: Yr) -> f64;
    pub fn alive(&self, body: BodyRef, t: Yr) -> bool;                                          // [NEW]
    pub fn hill_spacing(&self, i: usize) -> f64; pub fn secular_e_bounds(&self) -> Vec<f64>; pub fn secular_stable(&self) -> bool;
    pub fn climate_forcing(&self, t: Yr, lat_deg: f64, solar_constant: Option<f64>) -> Result<ClimateForcing, OrbitError>;
    pub fn forcing_series(&self, t0: Yr, t1: Yr, step: f64, lat_deg: f64) -> Result<Vec<ClimateForcing>, OrbitError>;
    pub fn cycle_periods(&self, top: usize) -> CyclePeriods;
    pub fn obliquity_resonances(&self) -> Vec<ObliquityResonance>;
    pub fn apply_collision(&self, target: BodyRef, outcome: &CollisionOutcome, t: Yr, impactor: Option<BodyRef>) -> (StarSystem, Vec<OrbitEvent>);
}
// small bodies
pub fn small_body(sys: &StarSystem, kind: SmallKind, index: u64) -> SmallBody;
pub fn small_bodies(sys: &StarSystem, kind: SmallKind, range: Range<u64>) -> impl Iterator<Item=SmallBody>;
pub fn small_body_position(sys: &StarSystem, b: &SmallBody, t: Yr) -> [f64;3];
pub fn count_larger(kind: SmallKind, d_km: f64) -> f64;
pub fn impact_rate_per_year(d_km: f64) -> Result<f64, OrbitError>;
// encounters
pub fn moid(a: &OrbitShape, b: &OrbitShape) -> MoidResult;
pub fn close_approaches(sys: &StarSystem, b: &SmallBody, target: BodyRef, t0: Yr, t1: Yr, threshold_au: f64) -> Result<Vec<Approach>, OrbitError>;
pub fn scan_hazards(sys: &StarSystem, q: HazardQuery) -> HazardScan;
// collisions
pub fn collision_outcome(i: &CollisionInput) -> Result<CollisionOutcome, OrbitError>;
pub fn crater_diameter_km(l_km: f64, v_kms: f64, g: f64, rho_i: f64, rho_t: f64, b: f64) -> f64;
pub fn roche_limit_km(r: f64, rho_p: f64, rho_s: f64, fluid: bool) -> f64;
pub fn moon_fate(r_p: f64, rho_p: f64, rho_m: f64, d_km: f64, r_m: Option<f64>) -> MoonFateResult;
// persistence
pub fn save(sys: &StarSystem, path) -> io::Result<()>;  // atomic tmp+rename; refuse NaN/Inf before writing
pub fn load(path) -> Result<StarSystem, OrbitError>;    // accept schema 1|2; reject NaN/Infinity tokens
// optional (feature "nbody")
pub fn integrate_nbody(sys: &StarSystem, times: &[Yr], opts: NBodyOpts) -> NBodyResult;
pub fn calibrate_mean_motions(sys: &StarSystem, opts: CalibOpts) -> BTreeMap<String, f64>;
\`\`\`

Events emitted to the world ledger: \`OrbitEvent::Collision{id,t,target,regime,mass_after}\`, \`ImpactorDestroyed\`,
\`MoonBorn{name,parent,t}\`, \`RingFormed{parent,mass}\`; [NEW] \`CloseApproach(Approach)\`, \`Impact{approach, outcome}\`,
\`SmallBodyRemoved{id,t}\`.
Errors: \`OrbitError::{NonFinite, NotElliptic, UnknownBody(name), NotYetBorn{name,t}, BadParam(&'static str), Schema}\`.

---

## 5. Dependencies and cross-cutting needs

* **Time base**: orbits works in f64 Julian years from J2000 (TT). The world clock (likely integer ticks/seconds) needs
  \`Yr::from_world(tick)\`; keep f64 years internally (positions over ±1e6 yr need ~1e-9 relative precision only).
  The catalog epoch J2000 should be a configurable world epoch for generated worlds (t=0 = "present").
* **RNG**: named substreams derived from (world seed, label path) via SHA-256 → 128-bit seed. Labels used:
  "system|key", "planet|key|idx", "moons|key|name", "spin|key", "{seed}|{kind}|{index}" (small bodies),
  "impact-moon|seed|target|event_id". No global RNG; every query is order-independent (tests require it).
* **IDs**: body names are the IDs today (strings). Rust: \`BodyId(u32)\` + name; small body id "kind-index"; event id hash.
* **Ledger**: system.events is an append-only, sorted log; world ledger should receive the same events.
* **stars**: star mass/luminosity/radius. Python orbits uses L = M⁴ and R = M^0.8 itself — integration check showed a gap
  with the \`stars\` subsystem; Rust should take \`Star\` from \`stars\` (luminosity at the world age).
* **clock_tides**: consumes home planet (mass, radius, a, e, ϖ), moons (mass ratio, a, e, i, phase, density), spin
  (rotation, obliquity from climate_forcing). It owns tidal migration, Hill/Laplace-radius moon stability, day length.
* **weather/climate**: consumes ClimateForcing (summer insolation series, e, ε, climatic precession).
* **cataclysms**: consumes impact_rate_per_year, collision outcomes, crater size, energy (Mt); cross-check
  orbits rate vs cataclysms rate within ×3.
* Math: complex numbers (num-complex), SHA-256 (sha2), serde for persistence. No external dynamics library needed.

---

## 6. Invariants and test cases to port (from \`test_orbits.py\` + reference run)

Kepler: residual |E − e sin E − M| (mod 2π) < 1e-10 for 3000 random M ∈ [−20,20], e ∈ U[0,0.99) ∪ {0.999, 0.99999}.
Round trip orbit_state → state_to_elements (a, e, i to 1e-8; position to 1e-7) for a ∈ [0.2,40], e ∈ [0.001,0.95], i ∈ [0.01,3.1].
Planet periods within 0.2%: 87.969, 224.701, 365.256, 686.98, 4332.59, 10759.2, 30688.5, 60182.0 d.
Moon periods within 1%: Moon 27.3217, Io 1.7691, Europa 3.5512, Ganymede 7.1546, Callisto 16.689, Titan 15.945, Phobos 0.3189, Deimos 1.2624 d.
Earth r over one year: min 0.9833, max 1.0167 (2 dp). Earth–Moon distance over 0.6 yr: min 363 300 ±3000 km, max 405 500 ±3000.
Barycentre identity (1e-10). Laplace coefficient vs series (1e-9). Jacobi [[2,1],[1,2]] → 1, 3, |v00| = √½.
Raw g within 0.6"/yr of La2004 for g1..g7 (g8 within 6), s8 ≈ 0. Secular state at t=0 reproduces e and sin(I/2).
Milankovitch: eccentricity periods include 405 kyr, 95 kyr, 124 kyr (±3000); obliquity top period 41 kyr (±500);
precession includes 23.7 kyr and 19 kyr (±300).
Present: e = 0.0167, ε = 23.439°, Q65N = 478 ± 5 W/m² (ref 477.92753); obliquity rate −46.8 ± 2 "/cy.
Last 1 Myr (1 kyr step): 0.05 < max e < 0.07; min ε 22.05 ± 0.35; max ε 24.5 ± 0.35; 420 < Q < 575.
Holocene: Q(−11 000) > Q(0) + 35 (ref 526.81 vs 477.93). South: ratio Q(−65)/Q(65) at t=0 equals ((1+e)/(1−e))² within 0.01; Q(−90) > 500.
Reference elements: planet_elements(Earth, 10) = {a 1.000003172, e 0.016706838, inc 2.2863e-5, node π, varpi 1.79716569 rad};
body_position(Earth, 0) = (−0.177147445, 0.967236365, −3.1444e-6); body_position(Mars, 1000) = (−1.043044407, −1.167270686, −0.001303388).
Blend continuity at ±100/±300 (1e-7). Generated: deterministic (same seed → identical serialisation; different seed differs);
save/load round trip gives identical positions; query order independence for positions and small bodies; snapshot detail.
Small bodies: 0 ≤ e < 1, perihelion ≤ r ≤ aphelion; no asteroid within 1% of the 3:1 gap (3000 samples);
N(>1)/N(>10) in (90, 200) on 20 000 samples; impact intervals log10 5.8 ± 0.4 (1 km), 8.0 ± 0.3 (10 km);
count_larger(nea,1) = 950, count_larger(asteroid,100) = 200, count_larger(nea,35) = 0.
Encounters: §3.13/§3.14 cases; scan deterministic and hazardous ⊂ MOID ≤ 0.05; scan with threshold 0.1 gives the same
approaches for moid_limit 0.05 and 0.1.
Collisions: Theia (0.89 M⊕ + 0.11 M⊕, 10 km/s, b = 0.72) → MergerWithDisk, forms Moon, v/v_esc = 1.1022, disk 1.79 lunar masses,
new moon 0.805 M☾ (5.9125e22 kg) at 23 460 km; mass conservation over 2000 random cases (1e-9); Chicxulub (12 km, 20 km/s,
2700 kg/m³) → Merger, crater 143.8 km (test 170 ± 60), energy 1.17e8 Mt (log10 8 ± 0.5); Meteor Crater (50 m iron, 12.8 km/s,
7800/2500) → 1.55 km (1.2 ± 0.45); regime ladder for 1e20 + 2e19 kg, b = 0.2, v = 0.05…60 km/s non-decreasing:
merger, merger, erosion, supercatastrophic ×4; Earth + 0.2 M⊕ at 15 km/s b = 0.85 → HitAndRun with second > 0;
Saturn + 3e-6 Saturn mass, 25 km/s, b = .72, R 58232/900 → forms Ring; speed floor; v_infinity: contact = hypot(v, v_esc);
no crater on gas giant; Roche Earth/Moon fluid 18 400 ± 2%, rigid 9 500 ± 2%; moon_fate cases (Saturn 60 000 → Ring;
100 000 → Marginal; with R 500 → Ring; Moon → Intact; Phobos → Marginal / StrengthBound with R 11.27);
c* order: bare(1e25) = 1.9 (2 dp), bare(1e21) > 4.5; Mars hit by Earth at 25 km/s, b = .85 → HitAndRun, swapped,
Mars after 6.3658e23 kg; apply_collision immutability, birth time gating, body_mass before/after; events order independent
(including two events at the same t); tiny-body impact → surface_shattered, crater None; crater monotonic in L.
Generator: home moons within 0.4 R_Hill and ≥ 8 mutual Hill; all of seeds 0..199 secular stable; seed 121 needs attempt > 0.

---

## 7. Known bugs / weaknesses in the Python version

1. **REBOUND path is Windows-only** (\`.venv/Scripts/python.exe\`): on Linux \`rebound_available()\` is always false, so
   the only N-body test is silently skipped and calibration never runs. Rust: native integrator (§8), no subprocess.
2. **dt default uses r_min, not a_min** (\`integrate\`: a_min computed from |r|). Use a·(1−e) of the innermost orbit / 20 or
   a proper P_min/20 from elements.
3. **make_system silently returns an unstable system** after 64 rejected attempts (stable_secular=false). Rust: return
   \`Result\` or keep drawing with a hard cap and explicit flag; log it as an event.
4. **Collisions do not chain physically**: \`apply_collision\` stores an absolute mass_after computed by the caller from
   original masses; it never updates planet.mass_kg/mass_msun, radius, secular model, or orbit. A "destroyed" impactor still
   has a position. Two events at the same t on one target resolve by hash order. Rust: \`apply_collision\` must recompute
   from \`mass_at(t)\`, update the body, mark destroyed bodies dead from t, and rebuild the secular model (piecewise:
   one SecularModel per epoch segment between events).
5. **Swapped collisions place the new moon around the named target at 3.8·r of the *larger* body** (r1 after swap), while the
   merged body keeps the target name — semantically OK only if target is the survivor. Make the survivor explicit.
6. **Two inconsistent giant-radius laws**: \`collisions.default_radius_km\` ((m/MJ)^0.25 capped 1.05) vs \`system._giant_radius\`
   (floor 0.35, linear above 0.3 MJ). Use one mass–radius function.
7. **count_larger discontinuity**: at D = top anchor returns 0, just below returns ≈ N_last (≈1). And below the first anchor
   it saturates rather than extrapolates. Specify explicit behaviour: extrapolate the first segment downward; go to 0 at the top.
8. **impact_rate_per_year is Earth-specific** (1.5e-6 D^−2.2) and ignores the generated system's NEA population, target radius
   and focusing. Rust: derive from count_larger(nea) × per-body intrinsic collision probability × σ(R, v_esc) [NEW], keep the
   Earth formula as calibration.
9. **Barycentre only for Solar Earth**: generated home planets with big moons (up to 1.8% of planet mass) never wobble. Set
   barycenter = true for any planet whose moons sum > 1e-4 of its mass.
10. **body_mass ignores born_yr for impact moons** (returns their mass before birth) and events cannot target moons
    (\`_planet_index\` KeyError). close_approaches only accepts planets as targets.
11. **Python RNG coupling**: reproducibility depends on CPython's MT19937 + gauss() caching; a port cannot match bit-for-bit
    without emulating it. Determinism tests only check self-consistency, so this is acceptable.
12. Mean longitude never receives secular corrections (L = L0 + n t) — mean-element drift vs N-body; calibration exists but
    is not applied to the analytic model. Small bodies are never perturbed (no secular precession of NEAs).
13. \`planet_elements\` returns M unwrapped (e.g. 62.79 rad at t=10); harmless but wrap for cleanliness.
14. All tests pass (59 ran, 1 skipped: the REBOUND test). No failing tests.

---

## 8. Improvements / Rust shape

* **Crate layout**: \`orbits::{consts, kepler, catalog, secular, system, gen, small, encounter, collision, nbody, io}\`.
  Pure functions over an immutable \`StarSystem\`; mutation only via \`apply_*\` returning a new system + events (persistent
  data structure or \`Arc\` clones).
* **Typed units**: newtypes \`Au\`, \`Yr\`, \`Kg\`, \`Rad\` (or \`uom\`) at API boundaries; plain f64 inside hot loops.
* **BodyRef/BodyId** instead of string lookups; name → id map; moons store parent id.
* **Ephemeris trait** [NEW]: \`trait Ephemeris { fn state(&self, id, t) -> StateVec }\` with implementations
  \`AnalyticEphemeris\` (this spec) and \`NBodyEphemeris\` (cached integrated trajectory with Hermite interpolation) so higher
  layers (sky, tides, travel) don't care which.
* **Native N-body** [NEW], feature-gated: Wisdom–Holman (WHFast-equivalent, Jacobi coordinates, kick-drift-kick, Kepler
  drift via universal variables/f-g functions) and an adaptive high-order integrator (IAS15-like Gauss–Radau 15th order, or
  embedded RK8(7) as a simpler stand-in). Use it for: calibration of mean motions, stability validation of generated systems,
  and optional "chaotic mode" worlds. Ports \`verify_stability\` as a test-suite.
* **Secular segments** [NEW]: after each collision/event, rebuild \`SecularModel\` from the system's osculating/mean state at
  the event time; \`planet_elements(t)\` picks the segment. This makes collisions physically consequential.
* **Impact scheduler** [NEW]: a Poisson process per small-body family and target: λ(D) from \`count_larger\` and the
  intrinsic collision probability (Öpik/Wetherill: P_i ≈ 2–3e-18 km⁻²yr⁻¹ for Earth-crossers) × π R² (1 + v_esc²/v²);
  sampled with a named RNG stream per (target, century). Each draw yields an \`Impact\` event with a collision outcome
  (impactor from the family's D, ρ, v distribution). Lazy catalogue bodies that impact are tombstoned
  (\`SmallBodyRemoved\`). This replaces the expensive exhaustive scan for world-time stepping; \`scan_hazards\` remains as an
  on-demand "observe the sky" query.
* **Observation API** [NEW] (for agents' perception): \`apparent_position(observer_body, lat, lon, t, target) -> (ra, dec,
  distance, magnitude, phase)\`; magnitude from H/albedo for small bodies (H = 5 log10(1329/(D√p))). Lets the sky be
  perceived by in-world agents (comets visible, eclipses) without prose.
* **Eclipse / conjunction finder** [NEW]: reuse the close-approach root-finder on angular separation (Sun–Moon from home)
  → \`Eclipse{kind, t, magnitude}\` events for calendars and omens in the society layer.
* **Generated system epoch**: allow \`t0\` and star age from \`stars\`; habitable zone from stellar luminosity; snow line
  2.7√L as now.
* **RNG**: \`ChaCha8Rng\` seeded from SHA-256(label) (first 32 bytes); keep the same labels. Gaussian via Box–Muller without
  caching (each call consumes two uniforms) to avoid hidden order coupling. Optional \`PyMt19937\` compatibility shim
  (≈150 LoC) only if cross-checking against Python goldens is wanted.
* **Persistence**: serde (JSON or bincode) with \`schema\` field; derived \`secular\` can be omitted and rebuilt on load
  (store only inputs + override); keep NaN rejection and atomic write.
* **Performance**: precompute per-planet \`(cos, sin)\` of modes per query; \`close_approaches\` is the hot path — vectorise
  the fast filter; parallelise \`scan_hazards\` per body with rayon (result is order-independent by construction; sort at end).
* **Moon dynamics hook** [NEW]: \`Moon\` gets optional \`a_dot_km_per_yr\` (from clock_tides) so tidal migration changes
  positions; Roche check on generation using \`moon_fate\`.

## Dropped

* \`rebound_runner.py\` / subprocess JSON bridge — replaced by native Rust integrator; tool-specific plumbing.
* \`compare_rebound.py\`, \`verify_stability.py\` — offline validation scripts; their checks become Rust integration tests (feature "nbody").
* Russian docstrings/messages — engine errors become typed enums.
* Nothing in this package is LLM-, prose- or book-specific.
