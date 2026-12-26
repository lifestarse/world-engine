# S06 — Body: human (and animal) physiology

Source subsystem: Python sim/body (35 modules, ~6.9k LOC + ~8.6k LOC tests) plus the contracts it implements
(sim/contracts/body_effort.py, body_env.py, body_harm.py, body_words.py) and the physics kernel it calls through
sim/physics_link (physics/checks/body.py, core.py, saves.py, combat.py — specified in p6-checks.md; the exact pieces the
body consumes are repeated in Appendix A so this spec is self-contained).

Target: Rust crate "body" of a pure, deterministic, seeded world engine. No LLM, no prose, no words. Everything that was a
Russian string key in Python (postures, breath words, verbs, surfaces, event names) becomes a Rust enum.

Conventions in this document
- "owner decision" = a number the Python authors could not source and registered as a tunable (contracts.owner). In Rust all
  of these live in one BodyParams struct (serde-loadable, with the defaults listed here). They are still constants of the
  simulation: changing them changes the world.
- "[unverified]" = Python marked the number as "not checked against the primary source". Citations (author, year) are
  preserved exactly as in Python.
- [NEW] = mechanic invented by this spec, not present in Python.
- Units: SI, seconds, metres, kg, joules, watts, °C, litres/ml of blood/water as stated per field. World time is integer
  world minutes (i64) at the "life" level and f64 seconds at the "scene" level in Python; see 8.1 for the unified Rust clock.

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

The body subsystem simulates one organism's physiology as pure functions over plain data:

1. Body generation: height, mass, BMI, fat fraction, fitness, senses, swim skill, old scars — from seed + person id +
   population parameters + parents (heritability).
2. Slow needs ("life level", minutes..days): sleep pressure (two-process model), energy store and BMR, water store,
   multi-day reserves (fat, lean mass, total body water), starvation and dehydration effects and death.
3. Acute state ("scene level", seconds): exertion (W' balance, VO2 kinetics, breath), static grip endurance, core
   temperature (cold, shivering, heat, sweat, fever), hands in cold, clothing wetting/drying, immersion and drowning,
   chest-compression asphyxia, wounds and bleeding, hemorrhagic shock, first aid, alcohol (Widmark), generic substances
   (one-compartment PK + Emax), arousal/fear, pain.
4. Injury sources: weapon strike (delegated to the combat kernel), fall, burn (thermal dose), frostbite, tool slip.
5. Long-term consequences: wound healing, infection, sepsis, fever, illness course, blood restoration, anemia.
6. Capability read-outs for other subsystems: locomotion speed (walk/run/sprint/wade/swim, slope, load, terrain, dark,
   ice), carry/drag plans, action durations, speech budget (how much can be said, how loud), reaction time, the "actor
   sheet" used by skill checks, and observable/own body signs (perception filter).
7. Animals: species mass from ecology (Damuth / Carbone), natural weapons and hide by allometric scaling, individuals.

Out of scope (owned elsewhere): skill-check resolution and the hit/damage pipeline (p6-checks), fire/space, items and
clothing catalog, perception geometry, decisions (mind/utility), ecology/population.

---------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust-like sketches)

~~~rust
// ---------- identity & anatomy ----------
pub enum Sex { F, M, Unknown }                       // Python: "f" | "m" | ""
pub enum Part { Head, Neck, Chest, Abdomen, LeftArm, RightArm, LeftLeg, RightLeg }   // fixed order, used for rolls
pub const LIMBS: [Part; 4] = [LeftArm, RightArm, LeftLeg, RightLeg];

/// Physical body medians by age (p6-checks make_body), possibly overridden by the generated profile.
pub struct PhysBody {
    pub age_years: f64,        // 0..=120
    pub height_m: f64, pub mass_kg: f64,
    pub grip_kg: f64,          // REF 41.0
    pub sprint_m_s: f64,       // REF 7.5
    pub reaction_ms: f64,      // REF 240
    pub fine_motor: f64, pub agility: f64, pub endurance: f64, pub speech: f64, pub cognition: f64, pub vision: f64, // 0..~1.4
    pub hearing_db: f64,       // hearing loss, dB; capacity = clamp(1 - db/100, 0, 1)
    pub immunity: BTreeSet<IllnessId>,
}

/// Generated once per person (deterministic from seed, pid).
pub struct BodyProfile {
    pub pid: PersonId, pub age: f64, pub sex: Sex,
    pub cm: f64,               // rounded to 0.1
    pub kg: f64,               // rounded to 0.1
    pub fitness: f64,          // -1..=1, rounded 3 dp
    pub fat_frac: f64,         // 0.03..=0.6
    pub swim: f64,             // skill 0..=100 (single scale)
    pub apnea_trained: f64,    // 0..=1; Python never writes it (always 0)
    pub immunity: Vec<IllnessId>,
    pub old_wounds: Vec<OldWound>,           // { part, severity 1..=2 } scars, descriptive only in Python
    pub sight: f64,            // 0..=1
    pub hearing_db: f64, pub hearing: f64,   // hearing = clamp(1 - hearing_db/100)
    pub occupation: Option<Occupation>,
}

pub struct PopulationParams {                // per polity / origin
    pub height_k: f64,          // multiplier of species median height
    pub sex_half_frac: f64,     // half of M-F height gap as fraction of height (ref 0.038)
    pub height_sd_frac: f64,    // 0.041
    pub bmi_k: f64, pub bmi_shift: f64, pub bmi_sd_frac: f64,   // 1.0, 0.0, 3.5/22
}

// ---------- wounds ----------
pub enum WoundKind { Blunt, Cut, Pierce, Burn, Frost, Crush }
pub struct Wound {
    pub id: WoundId,                 // unique in body (Python: 12 hex of sha256 of key fields)
    pub part: Option<Part>,          // None only for legacy records; Rust: always Some (see 7)
    pub kind: WoundKind,
    pub severity: u8,                // 0..=5 (5 = major vessel / vital organ)
    pub bleed_ml_min: f64,           // initial rate before clotting (bandage lowers it)
    pub age_s: f64,                  // drives clotting
    pub treated: u8,                 // 0 none, 1 dressed, 2 surgical
    pub tourniquet_s: Option<f64>,   // ischemia timer
    pub infected: bool, pub infected_day: Option<u32>, pub sepsis: bool,
    pub since_min: i64,              // world minute received
    pub healed: f64,                 // 0..=1
    pub dirty_water: bool,
}

// ---------- needs (life level) ----------
pub struct SleepAnchor {             // all integers in Python
    pub asleep: bool,
    pub since: i64,                  // minute: start of this sleep, or of this waking span
    pub s0_pm: i32,                  // process S at 'since', per-mille 0..=1000
    pub until: i64,                  // end of sleep (== since when awake)
    pub q_pm: Option<i32>,           // sleep quality per-mille (None = 1000)
}
pub struct Needs {
    pub sleep: SleepAnchor,
    pub food: Anchor { m: i64, kcal: i64 },   // short-term store (may be < 0)
    pub spent_met: i64,              // MET*10*min above rest since last meal
    pub reserves: Reserves,          // Rust: always present (Python: optional, legacy "drink" anchor otherwise)
    pub intake: Intake,              // pending until next reserves step
    pub ill: Vec<Illness>,
}
pub struct Reserves {
    pub kg0: f64, pub kg: f64, pub cm: f64, pub age: f64, pub sex: Sex,
    pub fat_kg: f64, pub lean0_kg: f64, pub lean_kg: f64,
    pub tbw0_l: f64,                 // Watson total body water at creation
    pub water_def_ml: f64,           // deficit to a full store, >= 0
    pub kcal_store: f64,
    pub dead: Option<ReserveDeath>,  // Water | Starvation
    pub flags: BTreeSet<ReserveFlag>,// Dehyd2, Dehyd5, Dehyd10, FatLow (each event once)
}
pub struct Intake { kcal: f64, ml: f64, food_water_ml: f64, sea_ml: f64, met: f64 /*avg, 1=rest*/, sweat_ml: f64,
                    vomit: u32, diarrhea: u32, insensible_ml: Option<f64>, diuresis_ml: f64 }
pub struct Illness { id: IllnessId, since: i64, days: u32, severe: bool }

// ---------- exertion / grip ----------
pub struct EffortState {
    pub w_bal_j: f64, pub w0_j: f64, // anaerobic work capacity W'
    pub vo2max: f64,                 // ml/kg/min
    pub vt_frac: f64,                // ventilatory threshold as fraction of VO2max
    pub mass_kg: f64,
    pub met: f64,                    // last step MET (default 1.0)
    pub vo2: f64,                    // current uptake ml/kg/min (default 3.5)
}   // frac() = clamp(w_bal_j / w0_j, 0, 1), 0 if w0 <= 0
pub struct GripState { pub left: f64 /*1 fresh .. 0 released*/, pub held_s: f64 }

pub enum Breath { Even, Fast, Heavy, Gasping, None }                 // talk-test ladder (exertion)
pub enum AirwayState { Normal, Held, Gasping, Choking, Coughing, None } // acute airway state (water/asphyxia)

// ---------- clothing / environment / action ----------
pub struct Clothing { clo: f64, hand_clo: f64, hold_kg: f64, water_kg: f64, dry_kg: f64,
                      armor: Vec<SubmergedItem{kg, density_kg_m3 /*default 1500*/}>,
                      floats: Vec<FloatItem{n /*N lift*/, people}>, area_m2: Option<f64>, worn: bool /*default true*/ }
pub struct BodyEnv {              // every field Option: the body never invents missing environment (see 3.10 gaps)
    air_c, water_c, wind_m_s /*None => 0*/, rh /*0..1*/, in_water: Option<bool>, depth_m, wave_m, flow_ms, flow_deg,
    heat_w_m2 /*absorbed radiant flux on the body surface*/, water_density /*1000 fresh, 1025 sea*/, water_clean: Option<bool>,
}
pub struct BodyAction {
    met: f64 /*>=1*/, hold_frac: f64, posture: Option<Posture>, swim_mode: Option<SwimMode>, out_of_water: bool,
    heat_w: Option<f64> /*internal heat supply, W*/, load_frac: Option<f64>, press: BTreeMap<WoundId, f64>,
    threat: f64 /*0..100*/, fear: Option<Fear>,
    head_under: bool /*a dive or a shove under: the head is put under for this step*/,
}
pub enum Posture { Stand, Kneel, Sit, LieDown /*prone*/, LieUp /*supine*/, Swim }
pub enum HeadPos { Above, MouthIn, Under }
pub enum SwimMode { Tread, Swim, HoldOther }

// ---------- acute state (Python BodyScene, one per person per scene; Rust: part of the persistent Body) ----------
pub struct BodyAcute {
    pub effort: EffortState, pub grip: GripState, pub grip_frac: f64,
    pub airway: AirwayState, pub held_s: f64, pub met: f64,
    pub core_c: f64 /*37.0*/, pub shiver_reserve: f64 /*0..1, 1 fresh*/, pub shiver: f64 /*0..1*/,
    pub wet: f64 /*0..1*/, pub hand_exposure: f64 /*0..1 path to numb hands*/, pub cold_exposure_s: f64, pub hot_s: f64,
    pub posture: Posture, pub grabbed: bool, pub load_frac: f64,
    pub in_water: bool, pub head: HeadPos, pub under_s: f64, pub immersed_s: f64,
    pub unconscious_s: f64 /*>0 = unconscious*/, pub loc_cause: Option<LocCause>, pub breathing_s: f64,
    pub aspirated: bool, pub arrest: bool,
    pub immersion: ImmersionCounters { since_break_s, break_at: Option<f64>, struggle_s, hypoxic_s, shock_told: bool, water_c: Option<f64>,
        diving: bool /*the head is under because the action put it there*/ },
    pub crush: Option<Crush { vent: f64, left_s: f64 }>, pub hypoxia_s: f64,
    pub wounds: Vec<Wound>, pub blood_lost_l: f64, pub rbc_lost_l: f64, pub legs_up: bool,
    pub drinks: Vec<Drink { g: f64, t_min: f64, fed: bool }>, pub bac: f64 /*g/L ~ per-mille*/,
    pub doses: Vec<Dose { substance, mg, t_min }>, pub antidotes: Vec<(SubstanceId, f64)>, pub pharma: PharmaEffects,
    pub arousal: ArousalState { level: f64 /*0..1*/, t_s: f64, fear: Fear { state: Steady|Shaken|Panic, until_s: f64 } },
    pub pain: f64 /*0..1*/, pub threat_in: f64, pub heat_pain: f64 /*0..1 from fire subsystem*/,
    pub asleep: bool, pub asleep_min: f64, pub woke: Option<Woke { stage: SleepStage, min: f64 }>,
    pub clothing: Clothing, pub sweat_ml: f64, pub met_s: f64,
    pub mods: Vec<Mod { name: ModName, until_s: Option<f64>, mult: CapMults, cough: bool }>,
    pub alive: bool, pub death_cause: Option<DeathCause>, pub death_reported: bool /*Python extra['final']*/,
    pub exhausted_day: u8 /*0..5 from needs*/, pub poison_seen: BTreeMap<PoisonKey, (Option<f64>, f64)>,
    pub gaps: BTreeSet<DataGap>,     // missing-input diagnostics (engine-only)
}
pub enum LocCause { Drowning, BloodLoss, Hypothermia, Heatstroke, Alcohol, Shock, Asphyxia }
pub enum DeathCause { BloodLoss, Wound, Drowning, Hypothermia, Heatstroke, Asphyxia, Alcohol, Poison, Sepsis,
                      Illness(IllnessId), Thirst, Starvation }

// ---------- events ----------
pub struct BodyEvent { kind: BodyEventKind, cause: Cause, at_s: f64 /*absolute scene/world seconds*/, .. }
pub enum BodyEventKind {
  Faint, Woke, Death, Drowned /*cardiac arrest in water, still rescuable*/, Hypothermia, Heatstroke, HandsNumb,
  ColdShock, Gasp, Aspirate, OutOfWater, ReleasedGrip, ReleasedHold{other}, Shock{class}, LimbThreat{part}, LimbLost{part},
  Healed{id}, Infected{id}, Fever{id, add_c}, Sepsis{id, add_c}, FellIll{id}, Recovered{id}, Vomit, Seizure, FellAsleep,
  BurnShock, Dehydration{pct: 2|5|10}, FatLow, Hit, Miss, Prone,
}
~~~

Capacity vector used everywhere ("caps"): strength, speed, reaction, agility, fine, endurance, speech, cognition, vision,
hearing — each relative to a healthy adult = 1.0 (Appendix A.2).

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms

### 3.0 Helper conventions
- interp(table, x): piecewise-linear over sorted (x, y); clamps to end values outside.
- clamp(x, lo, hi).
- "union" of independent fractions: 1 - Π(1 - f_i).
- Dice: roll(key, sides=100) -> uniform integer 1..=sides, a pure function of (world seed, scope, key). unit(seed, id,
  field) -> uniform (0,1); normal(seed, id, field) = sqrt(-2 ln u1) * cos(2π u2) with u1 = unit(.., field+"/1"), u2 =
  unit(.., field+"/2") (Box–Muller). Python: unit = (first 8 bytes big-endian of sha256("seed|pid|field") + 0.5) / 2^64.
  Rust may use any keyed hash from the core RNG spec; bit-compatibility with Python is NOT required, statistical
  equivalence and key-addressability are.
- EARTH_DAY_MIN = 1440. Physiological rates (kcal/min, ml/min, hunger thresholds from literature) use Earth days.
  "World day" day_min (planet rotation, from the clock subsystem) scales: store capacities ("a day's worth"), hunger and
  sleep level thresholds, wound healing periods, RBC restoration, illness course.

### 3.1 Body generation (body_gen.py, profile.py)

Constants (body_gen):
~~~
HEIGHT_SD_FRAC      = 0.041   // within-population height SD (~7 cm at 171; NCD-RisC 2016)
BMI_SD_FRAC         = 3.5/22  // BMI SD ~3.5 at 22 (Penman & Johnson 2006, Obesity 14:1155)
SEX_HALF_FRAC       = 0.038   // half of M-F height difference (6.5 cm at 171; NCD-RisC 2016)
POP_HEIGHT_SD_FRAC  = 0.032   // between-population SD of mean height (NCD-RisC 2016) [unverified]
SEX_HALF_SD_FRAC    = 0.09    // between-population SD of the half-gap, fraction of it [unverified]
H2_HEIGHT = 0.8  (Silventoinen et al. 2003, Twin Res 6:399)
H2_BMI    = 0.6  (Elks et al. 2012, Front Endocrinol 3:29) [midpoint unverified]
FOOD_NEUTRAL = 4.0 months, FOOD_MAX = 9.0     // polity food stock; neutral = grain price normal
STUNT_MAX = 0.06                 // height lost at food stock 0 [unverified]
BMI_HUNGER_K = 0.85              // BMI multiplier at stock 0 (toward 18.5; James, Ferro-Luzzi, Waterlow 1988)
BMI_PLENTY_PER_MONTH = 0.02      // [unverified]
BERGMANN_BMI_PER_C = -0.07 kg/m^2 per °C (Katzmarzyk & Leonard 1998, Am J Phys Anthropol 106:483) [unverified]
T_REF_C = 15.0
~~~
population(seed, key, food_months?, t_mean_c?):
~~~
tag = "pop:"+key
f = clamp(food_months, 0, 9); if f < 4: lack=(4-f)/4; stunt = 1-0.06*lack; bmi_food = 1-0.15*lack
                              else stunt = 1; bmi_food = 1 + 0.02*(f-4)          (None => 1,1)
height_k      = (1 + 0.032 * normal(seed, tag, "height")) * stunt
sex_half_frac = 0.038 * max(0, 1 + 0.09 * normal(seed, tag, "dimorph"))
bmi_k = bmi_food;  bmi_shift = -0.07 * (t_mean_c - 15)   (None => 0)
~~~
inherit_z(own_z, parent_zs, h2): no parents -> own_z; else mid = sum(first two parent z)/2 (one known parent: the other
counts as 0) ; z = h2*mid + sqrt(max(0, 1 - h2^2/2)) * own_z.

make_profile(seed, pid, age, sex, occupation, life{near_water}, population, parents):
~~~
base   = make_body(clamp(age,0,120))                       // Appendix A.1 medians, sexes averaged
adult_k = clamp((age-11)/7, 0, 1); sexk = +1 M, -1 F, 0 unknown
h_sex  = base.height_m * pop.height_k * (1 + pop.sex_half_frac * adult_k * sexk)
z_cm   = inherit_z(normal(seed,pid,"cm"), [normal(seed,parent,"cm")], 0.8)
cm     = h_sex*100 * (1 + pop.height_sd_frac * z_cm)
bmi_ref= base.mass_kg/base.height_m^2 * pop.bmi_k + pop.bmi_shift
z_bmi  = inherit_z(normal(seed,pid,"bmi"), [normal(seed,parent,"bmi")], 0.6)
bmi    = max(11, bmi_ref * (1 + pop.bmi_sd_frac * z_bmi));   kg = bmi * (cm/100)^2
fitness= clamp((MET_occ - 2.5)/4.0 + 0.25*normal(seed,pid,"fit"), -1, 1)          // owner: body.fit_from_met
fat_frac (Deurenberg, Weststrate, Seidell 1991, Br J Nutr 65:105), s = 1 M, 0 F, 0.5 unknown:
   age >= 16: pct = 1.2*bmi + 0.23*age - 10.8*s - 5.4 ;  else pct = 1.51*bmi - 0.70*age - 3.6*s + 1.4 ; clamp(pct/100, 0.03, 0.6)
sight      = clamp(base.vision * (1 + 0.08*normal(seed,pid,"sight")), 0, 1)
hearing_db = max(0, base.hearing_db + 5*|normal(seed,pid,"hear")|);  hearing = clamp(1 - hearing_db/100, 0, 1)
~~~
OCCUPATION_MET (Compendium 2011 occupation section [codes unverified]): scribe 1.5, scholar 1.5, official 1.5, trader 2.3,
healer 2.5, artisan 3.0, cook 2.5, fisher 4.0, sailor 4.0, peasant 4.5, hunter 5.0, carpenter 4.0, smith 5.5, soldier 5.0,
warrior 5.5, loader 6.5, lumberjack 6.0, porter 6.5, apprentice 2.0, child 3.0, none 1.8 (default for unknown).

Swim skill: p = 0.95 for fisher/sailor, else 0.8 if life.near_water else 0.15 (owner body.swim_odds). If
unit(seed,pid,"swim") >= p -> 0. Else level = 3 for fisher/sailor, otherwise 1 + floor(unit(seed,pid,"swim_level")*3);
skill = skill_of_level(level) (3.9): levels 0..3 = speeds 0, 0.3, 0.8, 1.2 m/s -> skills 0, 15, 45, 73.3.

Old wounds: rate = (0.35 if occupation in {soldier, warrior, hunter, lumberjack} else 0.1) * max(0, age-16)/10 (owner
body.old_wound_rate). left = rate; for n in 0..6 while left > 0: if unit("wound{n}") < min(1,left): part = one of
[LeftArm, RightArm, LeftLeg, RightLeg, Chest, Head][floor(unit("wound_part{n}")*6)], severity = 1 + floor(unit("wound_sev{n}")*2);
left -= 1.

### 3.2 Needs: sleep pressure, energy, water (needs.py, tables.py)

Two-process sleep model (Borbély 1982; time constants Daan, Beersma, Borbély 1984):
~~~
TAU_WAKE_MIN = 18.2*60;  TAU_SLEEP_MIN = 4.2*60;  NORM_WAKE = 16*60;  NORM_SLEEP = 8*60
C_AMP_PM = 120 [unverified, order from Daan 1984];  C_PEAK_FRACTION = 17/24 (owner)
wake(s, m)  = 1 - (1 - s) * exp(-max(0,m)/TAU_WAKE_MIN)
sleep(s, m) = s * exp(-max(0,m)/TAU_SLEEP_MIN)
s_norm()    = b*(1-a)/(1-a*b),  a = exp(-NORM_WAKE/TAU_WAKE), b = exp(-NORM_SLEEP/TAU_SLEEP)     // morning S of a normal day
s_at(anchor, t): s0 = s0_pm/1000
   awake:  wake(s0, t - since)
   asleep: slept = (min(t, until) - since) * (q_pm/1000 if q else 1)
           t > until ? wake(sleep(s0, slept), t - until) : sleep(s0, slept)
asleep_at(anchor, t) = asleep && since <= t < until
awake_equiv_min(s) = 0 if s <= s_norm; 1e9 if s >= 1; else round(-TAU_WAKE * ln((1-s)/(1-s_norm)))
circadian_pm(local_min, day_min) = round(120 * cos(2π * (local_min/day_min - 17/24)))
sleepy_pm = round(S*1000) - circadian_pm            // "S - C"
~~~
apply_sleep(start_m, minutes, q_pm): begin = max(start_m, anchor.since); s = s_at(anchor, begin); new anchor {asleep,
since: begin, s0_pm: round(s*1000), until: begin+minutes, q}. minutes <= 0 -> no-op.

Energy:
~~~
BMR (Mifflin–St Jeor 1990), kcal/day = 10*kg + 6.25*cm - 5*age + (F: -161, M: +5, unknown: -78)
   if that is <= 0: Kleiber 70 * kg^0.75   [unverified constants]   (NOT max of the two: Kleiber exceeds Mifflin for adults)
kcal_per_min = BMR/1440;   water norm (EFSA 2010 [unverified]) F 2000, M 2500, unknown 2250 ml/day; ml_per_min = norm/1440
effort_kcal(met_min, kg) = round(max(0, met_min) * kg / 600)           // met_min = MET*10*minutes
food_left(t) = food.kcal - kcal_per_min*max(0, t - food.m) - spent_met*kg/600
apply_met(met_min, minutes): spent_met += max(0, met_min - 10*max(0, minutes))      // only the part above rest
apply_eat(t, kcal): cap = kcal_per_min * day_min * FOOD_STORE_DAYS(1.0); food = {m: max(t, food.m), kcal: round(min(cap, food_left(t)+kcal))}; spent_met = 0
FAT_KCAL_PER_KG = 7700 (Hall 2011) [unverified]
~~~
Water (single model, reserves-based; the legacy "drink anchor" path is dropped, see 7):
~~~
water_cap = ml_per_min * day_min * WATER_STORE_DAYS(0.5)
deficit   = max(0, reserves.water_def_ml + pending sweat_ml - intake.ml + 1.4*intake.sea_ml - intake.sea_ml)
water_left = water_cap - deficit
dehydration_pct = deficit_ml/1000 / kg0 * 100                      // % of initial body mass
apply_drink(ml): intake.ml += ml (the only way water enters)
~~~
Levels 0..5 ("exhausted" scale; level = number of thresholds reached, threshold inclusive):
~~~
sleep:  awake_equiv hours 20/28/40/52/72 (owner) * (day_min/1440);  0 if currently asleep
food:   minutes of BMR owed (max(0,-food_left)/kcal_per_min) vs days 1/2/4/7/14 (owner; orientation Keys 1950) * (day_min/1440)
water:  dehydration_pct vs (min(p, lethal) for p in 1, 2, 5, 10) + (lethal,), lethal = 0.20 * tbw0_l / kg0 * 100
        CONSERVE_FROM_PCT = 1.0 (owner); EVENT_PCT = 2, 5, 10 (Cheuvront & Kenefick 2014, Compr Physiol 4:257; ACSM 2007);
        LETHAL_TBW_FRAC = 0.20 (Adolph 1947 gives 15-25 % mass in desert; lower bound chosen)
exhausted = min(5, max(sleep, food, water))
~~~
view(): asleep, awake_min = awake_equiv_min(S), sleepy = S_pm - C_pm, hunger = round(1000*(1 - food_left/cap_food)),
thirst = round(1000*(1 - water_left/water_cap)), food_kcal, water_ml, plus levels.

Start state (owner): woke at 07:00 local (START_WAKE_FRACTION 7/24 of the world day) but not more than 16 h ago; S at wake
= s_norm; food store = 1/3 day of BMR; water = 1/4 of daily norm (as a deficit: water_def = cap - 0.25*norm*day).

### 3.3 Reserves, starvation, dehydration (starvation.py)
~~~
LEAN_KCAL_PER_KG = 1800 (Hall 2008, Am J Physiol Endocrinol Metab 295:E1078)
FORBES_C = 10.4          (Forbes 1987, 2000: dL/dF = 10.4/F)
LETHAL_LEAN_FRAC = 0.30  (Cahill 2006; Leiter & Marliss 1982) [unverified]
ESSENTIAL_FAT = M 0.03, F 0.12, unknown 0.075 of kg0 (ACE)
URINE_LOAD_MOSM_DAY = 600, URINE_MAX_MOSM_KG = 1200 [unverified]  -> min urine = 500 ml / Earth day
SEA_URINE_PER_ML = 1.4 [unverified; chloride limit 535/400 = 1.34, Schmidt-Nielsen, from memory]
VOMIT_ML = 300, DIARRHEA_ML = 250 (owner)
TBW (Watson 1980, Am J Clin Nutr 33:27): M 2.447 - 0.09516*age + 0.1074*cm + 0.3362*kg; F -2.097 + 0.1069*cm + 0.2466*kg; unknown = mean
new_reserves: fat = kg*fat_frac (default 0.2), lean0 = lean = kg - fat, tbw0 = TBW, water_def = 0
~~~
step_reserves(minutes, intake) (no-op if dead):
~~~
need    = BMR(kg_now)/1440*minutes + max(0, met-1) * kg * minutes/60
balance = intake.kcal + kcal_store - need
balance >= 0: fat_kg += balance/7700
balance <  0: burn(-balance): chunk = max(2000, kcal/50); loop over chunks:
                 fat = max(fat_kg, 1e-3); lean_share = 10.4/(10.4+fat)
                 per_kg = lean_share*1800 + (1-lean_share)*7700; lost = part/per_kg
                 fat_kg -= lost*(1-lean_share); lean_kg -= lost*lean_share   (both floored at 0)
kg = fat_kg + lean_kg; kcal_store = 0
water = norm_ml_day/1440 * minutes
if intake.insensible_ml is Some: low = insensible_ml + 500/1440*minutes; water = max(water, low)
     pct = dehydration_pct; if pct >= 1.0: water -= (water - low) * min(1, pct/3)        // kidneys conserve
loss = water + sweat_ml + 300*vomit + 250*diarrhea + diuresis_ml
gain = ml + food_water_ml + sea_ml - 1.4*sea_ml
water_def_ml = max(0, water_def_ml + loss - gain)
events (once each, remembered in flags): Dehydration 2/5/10 when pct >= edge; FatLow when fat_kg <= 1.5*essential
death_cause:  Thirst      if water_def_l >= 0.20*tbw0_l
              Starvation  if (fat_kg <= essential && lean_kg <= 0.70*lean0) || lean_kg <= 0.55*lean0
~~~
hunger_mods (capability multipliers; owner body.dehyd_mods, body.starve_mods; strength k from Keys 1950):
~~~
for cap, (start_pct, per_pct) in endurance (1.0, 0.06), cognition (2.0, 0.04), strength (3.0, 0.03), speed (2.0, 0.03):
   f = max(0.2, 1 - per_pct * max(0, pct - start_pct))
   g = max(0.1, 1 - k_cap * mass_loss_frac),  k: strength 1.2, endurance 2.0, speed 1.0, cognition 0.3
   mult = f * g ;  mass_loss_frac = max(0, 1 - kg/kg0)
~~~
These enter the acute state as a permanent Mod named Starvation (omitted when all four are exactly 1).

### 3.4 Exertion (exertion.py)
~~~
VO2_PER_MET = 3.5 ml/kg/min (Jetté, Sidney, Blümchen 1990; Compendium 2011)
O2_KJ_PER_L = 20.9 (Weir 1949);  GROSS_EFF = 0.22 (Gaesser & Brooks 1975)
VO2MAX_REF  = M 44, F 37, unknown 40.5 ml/kg/min (ACSM GETP 10th ed.) [unverified]
vo2max(age, sex, fitness) = VO2MAX_REF[sex] * make_body(age, fitness).endurance
vt_frac(fitness) = 0.58 + (0.22*f if f >= 0 else 0.08*f)      // 0.50 .. 0.58 .. 0.80 (Wasserman et al. 2012; Brooks)
rcp_frac(vt) = vt + 0.55*(1 - vt)                             // owner body.rcp_share
w0_j(mass, fitness) = 20000 * (mass/70) * (1 + 0.25*fitness)  // 15..25 kJ (Jones et al. 2010, MSSE 42:1876; Poole 2016)
mech_w(vo2, kg) = vo2*kg/1000 * 20.9*1000/60 * 0.22
CP = mech_w(vt_frac*vo2max, kg);  P_over(met) = mech_w(met*3.5, kg) - CP
step_effort(state, met, dt):
   p = P_over(met)
   p > 0 : w = max(0, w_bal - p*dt)
   p <= 0: tau = 546*exp(-0.01*(-p)) + 316 ; w = w0 - (w0 - w_bal)*exp(-dt/tau)      // Skiba et al. 2012, MSSE 44:1526
   demand = min(met*3.5, vo2max);  vo2 = demand + (vo2 - demand)*exp(-dt/30)         // VO2_TAU_S = 30 (Whipp & Wasserman 1972; Poole & Jones 2012)
   w_bal = min(w0, w); state.met = met
time_to_empty = w_bal/p if p > 0;   recovery_s(target=0.9) = -tau*ln((1-target)*w0/(w0 - w_bal)) if p < 0
~~~
Anemia: each step VO2max = fresh vo2max(profile) * anemia_factor (3.13) — recomputed, never compounded.

Breath (talk test, Persinger 2004; Foster 2008), rel = vo2/vo2max:
~~~
level = 0 Even   if rel < 0.75*vt           (owner body.breath_easy_of_vt)
        1 Fast   if rel < vt
        2 Heavy  if rel < rcp_frac(vt)
        3 Gasping otherwise
frac = W' fraction:  frac <= 0.02 && met*3.5 >= vt*vo2max -> level >= 3
                     else frac < 0.2 -> level >= 2 ; else frac < 0.7 -> level >= 1      (owner body.breath_w_fracs, recovery_breath_frac)
apnea -> None.  If the state has never stepped (met == 1, vo2 at rest) and a met > 1 is supplied: evaluate after one ROUND_S step.
~~~
effort_mods: f = 0.6 + 0.4*min(1, frac/0.3) applied to strength and speed (owner w_mods_floor 0.6, knee 0.3).
exhausted_level from W': count of thresholds (0.75, 0.5, 0.3, 0.15, 0.05) with frac < s, capped at 4 (5 only from needs).
Save/restore across idle time: keep {frac, met, vo2}; on resume rebuild from profile, w_bal = w0*frac, then
step_effort(met = 1, elapsed seconds).
ROUND_S = 3.0 s (combat round; number of the checks kernel).

MET table (Compendium of Physical Activities, Ainsworth et al. 2011, MSSE 43:1575; stored MET*10) — embed as a const table:
~~~
sleep 1.0, rest 1.0, sedentary work 1.5, cooking 2.0, stand 1.3, hand work 2.3
walk km/h: 3.2->2.8, 4.0->3.0, 4.8->3.5, 5.6->4.3, 6.4->5.0, 7.2->7.0          (codes 17150-17231)
run  km/h: 6.4->6.0, 8.0->8.3, 9.7->9.8, 11.3->11.0, 12.9->11.8, 14.5->12.8, 16.1->14.5, 17.7->16.0, 19.3->19.0, 20.9->19.8, 22.5->23.0  (12020-12140)
wrestling 6.0 (15730), boxing 12.8 (15100), sparring 7.8 (15110), fight 10.3 (15430), fight slow 5.3 (15425), fencing 6.0 (15200)
chop wood 4.5, hard 6.3 (11370/11375) [unverified]
swim: crawl fast 9.8, crawl 5.8, breast 5.3, breast fast 10.3, back 4.8, back fast 9.5, butterfly 13.8, side 7.0, leisure 6.0, open water 6.0; tread 3.5, tread hard 9.8
carry 7 kg level 5.0 (17020); upstairs 1-7 kg 5.0, 7-11 6.0, 11-22 8.0, 22-34 10.0, >34 12.0 (17070-17110) [unverified]; backpack 7.0 (17010)
drag (push/pull heavy) 7.8 [unverified]; lift/load 6.5, light 5.0 [unverified]
row light 2.8, row 5.8, row hard 12.0 (18070-18100) [unverified]; wade light 2.5, wade 4.5, wade fast 6.8 (18365-18367) [unverified]
~~~
met_of_speed(v m/s): kmh = 3.6 v; if kmh <= 7.2 and kmh < 8: interp(WALK) (below 3.2: max(1.3, 2.8*kmh/3.2)); else interp(RUN).
Aliases: strike/thrust/defend -> fight 10.3; dash -> run 22.5 (23.0); drag/pull-out -> 7.8; hold-on-in-water -> tread 3.5;
sit -> 1.5; lie -> 1.0; go -> walk 3.5. carry(kg): <= 11 -> 5.0; <= 22 -> 7.0; else 8.0.

### 3.5 Static hold / grip (hold.py)
Rohmert W. 1960 (Int Z angew Physiol 18:123; Rohmert 1973 Appl Ergon): endurance of a static effort at fraction p of MVC:
~~~
P_FREE = 0.15
hold_time_s(p) = inf if p <= 0.15; 0 if p > 1; else max(0, (-1.5 + 2.1/p - 0.6/p^2 + 0.1/p^3) * 60)
step_hold(grip, frac, dt, mods): p = frac * Π mods
   p <= 0.15: left = 1 - (1-left)*exp(-dt/120)  (owner RECOVER_TAU_S = 120); held_s = 0 if p <= 0 else held_s + dt
   T = hold_time_s(p); T <= 0 -> left = 0, released
   left -= dt/T ; left <= 0 -> left = 0, held_s += max(0, old_left*T), released
cold_hand_factor(hand_c): interp over (25,1.0),(15,0.85),(10,0.7),(5,0.5),(0,0.3) (owner; orientation Heus 1995, Ergonomics 38:1209 [unverified])
max_force_n(view) = caps.strength * 41 * 9.80665 * (mass/70)^(1/3)   [the kernel's effective_force_n]
                    // caps.strength already holds effort_mods.strength and the cold hands, so neither is multiplied in
                    // again: each counts once (DECISIONS.md 59)
frac_needed(force) = force / max(max_force_n, 1e-6)
~~~
In the acute step: need = action.hold_frac; if unconscious and need > 0 -> grip.left = 0, ReleasedGrip(unconscious). Else
hands = max(1e-3, hand_function * mods.strength); step_hold(grip, need, dt, {1/hands}); released -> ReleasedGrip(hands).

### 3.6 Locomotion (locomotion.py)
~~~
WALK_MS by age: (3,0.9),(6,1.1),(10,1.2),(16,1.3),(20,1.35),(30,1.43),(50,1.40),(60,1.30),(70,1.20),(80,0.96),(90,0.8)
     (adults 1.34-1.43 m/s, decline after 60: Bohannon & Andrews 2011, Physiotherapy 97:182; child points [unverified])
RUN_OF_SPRINT = 0.42 (owner)
sprint_ms = caps.speed * 7.5 ; lying: * 0.15 (crawl)
tobler_factor(slope) = exp(-3.5 * (|slope + 0.05| - 0.05))                       // Tobler 1993, slope = rise/run, up +
pandolf_w(W, L, v, G%, eta) = 1.5W + 2.0(W+L)(L/W)^2 + eta(W+L)(1.5 v^2 + 0.35 v G)     // Pandolf, Givoni, Goldman 1977, J Appl Physiol 43:577
TERRAIN_ETA: paved/road/floor 1.0, dirt 1.1, grass 1.1, light brush 1.2, heavy brush 1.5, swamp 1.8, sand 2.1 (Soule & Goldman 1972);
             mud 1.8, snow 1.6, deep snow 2.5, ice 1.0, wet ice 1.0, rocks 1.3, riverbed 1.5 (owner body.eta_snow_mud)
load_speed_factor(W, L, eta, v0=1.35): target = pandolf(W,0,v0,0,1); if pandolf(W,L,0,0,eta) >= target -> 0.15 (LOAD_FLOOR);
      if pandolf(W,L,v0,0,eta) <= target -> 1; else bisection (40 iters) for v with equal power; max(0.15, v/v0)
ICE_SPEED: walk 0.65, run 0.5, sprint 0.4 (owner);  DARK: lux < 1 -> 0.45, < 10 -> 0.75, else 1.0 (owner; None -> 1)
mech_power_w(met, kg, eff=0.22) = max(0, met-1)*3.5*kg/1000*20.9*1000/60*eff
wade_speed(depth, met) = (mech_power / (0.5*1000*1.0*A))^(1/3), A = 0.2*height * min(depth, height)   (Cd 1.0; width owner 0.2 H)
SWIM_DEPTH_FRAC = 0.75 (owner): deeper than 0.75 H -> swim;  SWIM_EFF = 0.07 (Toussaint et al. 1990, Eur J Appl Physiol 60:409)
speed_ms(view, mode, env):
   // caps.speed here and in 3.7 is without effort_mods: the effort counts once (DECISIONS.md 59)
   lying -> sprint_ms (already *0.15) * effort_mods.speed
   lame = min(1, sprint/healthy_sprint)
   walk: min(walk_base(age)*lame, sprint); run: 0.42*sprint; sprint: sprint
   depth >= 0.75*H -> swim_speed(view, env.swim_skill or 0) = still_speed(skill,1) * min(1, caps.speed/healthy caps.speed) * effort_mods.speed
   v *= tobler(slope) * load_speed_factor(mass, load, eta[surface])
   ice/wet ice: v *= ICE_SPEED[mode]
   depth > 0: v = min(v, wade_speed(depth, met_of_speed(v) or, for walk, met_of_speed(walk_base)))
   v *= dark(lux) * effort_mods.speed
step_length = 0.415 * height.   rise_seconds = ROUND_S/2 * (1 + 1.0*load_frac) (inf if caps.speed <= 0)
~~~
Slipping:
~~~
COF: paved/road 0.6, floor 0.5, dirt 0.5, grass 0.35, wet grass 0.25, mud 0.2, snow 0.25, deep snow 0.3, ice 0.1, wet ice 0.05,
     rocks 0.45, wet rocks 0.25, riverbed 0.3, sand 0.5, swamp 0.2, brush 0.45     (owner; Gao & Abeysekera 2004, Ergonomics 47:573 [unverified])
REQUIRED_COF: walk 0.2 (Redfern et al. 2001, Ergonomics 44:1138: 0.17-0.20), run 0.35, sprint 0.5 (owner)
required_friction(slope, mode) = (mu + t)/(1 - mu*t), t = |slope|; inf if 1 - mu*t <= 0      [Coulomb on incline]
fall_chance per step = 0 if have >= need else min(1, 0.2 * (1 - have/need)^2 * max(1, 2 - agility))     (SLIP_K owner)
roll_fall(steps): total = 1 - (1-p)^steps; roll(key, 10000) <= round(total*10000)
~~~

### 3.7 Carry and drag (carry.py)
~~~
MU drag friction (owner body.drag_mu): paved/road 0.6, floor 0.4, dirt 0.55, grass 0.45, wet grass 0.35, mud 0.4, snow 0.15,
   ice 0.05, wet ice 0.03, sand 0.65, rocks 0.6, riverbed 0.5, swamp 0.5 (default 0.5)
MAX_PULLERS 4; BACKWARD_OF_WALK 0.6; CDA_TOW 0.06 m^2 (~30 N at 1 m/s; Kjendlie & Stallman 2008 [unverified]);
BODY_DENSITY 1000; GEAR_DENSITY 2500; SHALLOW_LYING_M 0.25; CARRY_MAX_OF_FORCE 2.0; default tow swim skill = 45
apparent_kg = body*(1 - 1000/density) + gear*(1 - 1000/2500)
need_force(body, gear, env, v):
   land : mu*m*g*cos(a) + m*g*sin(a), a = atan(slope)
   wade : sub = min(1, depth/0.25); app = m - sub*(m - apparent); mu*max(0,app)*g + drag*sub + app*g*sin(a); drag = 0.5*1000*0.06*v^2
   water: (mu_bottom*app*g if app > 0 else 0) + drag
drag_plan(carriers, body_kg, gear_kg, env, dist):
   order carriers by max_force desc; active = first 4
   force = Σ max_force; static = need_force(v=0); frac = static/force > 1 -> impossible "not enough force"
   cap = min over carriers (water: swim_speed(skill); else 0.6 * speed_ms(walk, env with load 0))
   power = Σ mech_power(MET drag 7.8 (water: side stroke 7.0, eff 0.07), kg) * effort_mods.speed
   v = cap if need(cap)*cap <= power else bisection (50 iters) of need(v)*v = power
   seconds = dist/v; hold = hold_time_s(need(v)/force); if 0 < hold < seconds: seconds += (seconds/hold - 1)*120   // regrips
   met = 1 + (met_full - 1) * min(1, need*v/power)
   redundant: smallest prefix k of active whose speed >= 0.999*v
carry_plan(view, load): limit_kg = 2.0*max_force/g; load > limit -> impossible. v = speed_ms(walk, load = load + load_frac*mass);
   met = pandolf_w(mass, load, v, 100*slope, eta) / (mass*3.5/1000*20.9*1000/60)
~~~

### 3.8 Swimming and buoyancy (swim.py)
~~~
fat_frac: profile value clamped 0.02..0.7, else Deurenberg adult formula with age floored at 15 (None if no age)
body_density = 495/(fat%*100 + 450) * 1000 kg/m^3                (Siri 1961, at residual lung volume)
vital capacity (Quanjer 1993, ECSC/ERS, Eur Respir J 6 Suppl 16), H m, A = max(18, age):
   M 6.10H - 0.028A - 4.65;  F 4.66H - 0.024A - 3.28;  unknown sex: mean;  age < 18: * min(1, (H/1.7)^3);  floor 0.5 L
lung_air_l: Full = VC; Normal = 0.25*VC + 0.25 (ERV ~ 0.25 VC, West); Empty = 0
gear_in_water_kg = Σ kg*(1 - 1000/density)          (cloth 1500 default; steel 7850; wood < 1000 lifts)
buoyancy_n = ((kg/density + air_l/1000)*rho_water - kg)*g - gear_wet*g + floats_n          (+ = floats)
head_support_n = kg * 0.081 (Dempster 1955) * 0.5 (owner HEAD_OUT_SHARE) * g
hold_lift_n(other) = max(0, head_support(other) - buoyancy(other, lungs Normal))
can_hold_other = buoyancy(holder, Normal) - head_support(holder) >= hold_lift_n(other)
float_share(items, people) = Σ n / max(1, people)
economy(skill) = 2.5 - 1.5*skill/100                          (Holmér 1974; Pendergast 1977: unskilled 2-3x O2 cost)
swim_met(skill, mode) = {Tread 3.5, Swim 6.0, HoldOther 9.8} * economy(skill)   (Compendium 18360, 18310, 18366)
SPEED_ANCHORS (owner): skill 0->0, 10->0.2, 30->0.6, 60->1.0, 100->1.6 m/s
still_speed(skill, effort) = interp(SPEED_ANCHORS, skill) * effort^(1/3)        (power ~ v^3)
swim_speed over ground = still_speed + flow*cos(angle between course and current)
drift(flow_ms, flow_deg, s) = (ms*sin(deg)*s east, ms*cos(deg)*s north)
skill_of_speed = inverse interp of SPEED_ANCHORS (rounded 0.1); LEVEL_MS = 0, 0.3, 0.8, 1.2 -> skills 0, 15, 45, 73.3
~~~
If age is unknown Python returns None for all buoyancy values and records a data gap; in Rust age is mandatory (7.x).

### 3.9 Thermal: core temperature, shivering, sweat, hands, clothing drying (thermal.py + kernel cold_state)

Constants:
~~~
BODY_HEAT_J_KG_K = 3470;  BASAL_W_M2 = MET_W_M2 = 58.2 (ASHRAE Fundamentals ch. 9);  MAX_METABOLIC_FACTOR = 3.5
SUSTAINED_FACTOR = 1.3;  SHIVER_RESERVE_J_M2 = 1.84e6 (~4 h full shivering);  SHIVER_MIN_C = 32.0
TISSUE_R = 0.09;  CLO_R = 0.155 m2K/W per clo;  WATER_H = 230 W/m2K [unverified];  WATER_CLO_FACTOR = 0.1 [unverified]
NORMAL_CORE_C = 37.0;  LATENT_J_KG = 2.426e6 (Wenger 1972);  SWEAT_MAX_L_H = 2.0 (ACSM 2007);  LEWIS_K_KPA = 16.5 (ASHRAE);  SKIN_C = 33
Stages (Durrer 2003, High Alt Med Biol 4:99): HYPO 35.0, IMPAIRED 32.0, UNCONSCIOUS 28.0, DEATH_COLD 24.0
HEATSTROKE_C = 40.0 (ACSM 2007);  CRIT_MAX_C = 41.6 for CRIT_MAX_S = 45 min (Bouchama & Knochel, NEJM 2002)
Cold shock (Tipton 1989, Clin Sci 77:581; Giesbrecht 1-10-1): intensity anchors water 15 °C -> 1.0, 25 °C -> 0.0 (linear, clamped);
   SHOCK_FULL_S = 60, SHOCK_END_S = 180, GASP_LEVEL = 0.5
Hands: HAND_LOSS_ANCHORS 0 °C -> 600 s (Giesbrecht), 10 °C -> 1800 s, 15 °C -> never (owner); HAND_FLOOR 0.1; HAND_REWARM_S 600 (owner)
SHIVER_SPEECH_LOSS 0.3, SHIVER_HAND_LOSS 0.5 (owner);  EVAP_RH_FLOOR 0.1 (owner, clothed only)
Insensible (Fanger): E_res = 1.72e-5 * M * (5867 - p_a);  E_diff = 3.05e-3 * (5733 - 6.99*M - p_a)   [W/m2, M W/m2, p_a Pa; each floored at 0] [unverified]
CHUNK = 60 s
~~~
Primitives:
~~~
bsa_m2 = sqrt(height_cm * mass_kg / 3600)                              (Mosteller)
h_c(wind) = max(3.1, 8.3 * wind^0.6);  air_h = h_c + 4.7 (convection + radiation)
p_sat_kpa(T) = 0.6108 * exp(17.27 T / (T + 237.3))                      (Tetens)
evap_w_m2(Ts, air, rh, wind) = 16.5 * h_c * (p_sat(Ts) - rh*p_sat(air))
e_max_w(A, air, rh, wind) = max(0, A * evap_w_m2(33, air, clamp(rh), wind))          // nude body
insensible_ml(M, p_a, A, s) = A*(E_res+E_diff)/2.426e6 * s * 1000
wet_frac = clamp(water_kg/hold_kg, 0, 1) (0 if hold_kg <= 0);  soak(): water_kg = hold_kg
~~~
Cold shock(state): not in water or no water temperature -> none. phase = 1 for immersed_s <= 60, 0 for >= 180, linear between;
level = intensity*phase; gasp = level >= 0.5; speech_mult = 1 - level.

hand_loss_s(T, in_water, wind, hand_clo) -> Option seconds:
~~~
T <= 0      : base = 600*35/(35 - T)
0 < T <= 10 : w = (T - 0)*(35 - 10)/((10 - 0)*(35 - T)); base = 600 + (1800-600)*w        // linear in x = 1/(35-T); ~688 s at 1 °C
10 < T < 15 : Python interp over the anchors with a None end returns 1800 for all T < 15 and None at >= 15 (see 7.6)
r_w0 = 0.09 + 1/230
in water: base * (0.09 + 0.155*hand_clo*0.1 + 1/230) / r_w0
in air  : base * (0.09 + 0.155*hand_clo + 1/air_h(wind)) / r_w0
hand_exposure += dt/loss (cap 1; crossing 1 emits HandsNumb); loss None -> hand_exposure -= dt/600 (floor 0)
hand_function = (1 - 0.9*hand_exposure) * (1 - 0.5*shiver)
shiver_mults = { speech: 1 - 0.3*shiver, hands: 1 - 0.5*shiver }
~~~
Sweat:
~~~
clothed_eff(rh, clo) = max(0.1, 1 - rh)/(1 + clo)              // gap: vapour permeability i_m of clothing unknown
sweat_rate_l_h(heat_w, rh, clo) = min(2.0, heat_w/(2.426e6*eff)*3600), eff = clothed_eff if clo > 0 else 1
sweat_w(e_req, rh, clo, e_rest) -> (E watts, rate l/h, eff):
   rate = sweat_rate_l_h(e_req); made_w = rate/3600*2.426e6
   clo > 0: eff = clothed_eff; E = e_req if rate < 2.0 else min(e_req, made_w*eff)
   clo = 0: E = min(e_rest, e_req if rate < 2.0 else made_w); eff = min(1, E/made_w)       // excess sweat drips
~~~
Clothing drying dry_step(clothing, dt, env, body):
~~~
needs air_c, rh and an area (clothing.area_m2 or bsa*(1 + 0.31*clo), McCullough / ISO 9920 f_cl)
worn : r_cl = 0.155*clo; fcl = area/bsa (or 1+0.31*clo); Ts = root of
          (33 - Ts)/r_cl + ext = air_h*(Ts - air) + evap_w_m2(Ts)*fcl          (monotone; bracket from the dry solution
          Td = 33 - (33-air)*r_cl/(r_cl + 1/h) + ext/(1/r_cl + h), step 1 °C to sign change, bisect to float precision)
       r_cl = 0 -> Ts = 33.  e = evap_w_m2(Ts)
unworn: e = evap_w_m2(air, air) + ext
water_kg -= max(0, e) * area / 2.426e6 * dt   (floor 0; condensation never adds water)
~~~
cold_state (kernel; closed form, composable): see Appendix A.4.

Core step. step_thermal(state, seconds, env, clothing, t_set, heat_loss) iterates 60 s chunks. On entering with in_water the
clothing is soaked. Per chunk:
~~~
medium = water_c if in_water else air_c; None -> record gap; if core < 35: cold_exposure_s += dt; skip chunk.
rh None on land -> gap; evaporation-dependent branches (drying, sweat, warm branch, rewarming) are skipped; cold and hands still run.
Drying (land, rh known): cl = dry_step(cl, dt); if worn: q_dry_w = 2.426e6 * (water lost)/dt
h = 230 in water else air_h(wind)
r_sober = 0.09 + 0.155*clo*(0.1 in water else 1) + 1/h ;  r = r_sober / heat_loss          // heat_loss from alcohol, >= 1
met = max(1, state.met);  A = bsa;  ext = 0 in water else env.heat_w_m2
env_t  = medium + (ext - q_dry_w/A)/h + extra_heat_w/A * r         // operative temperature (ASHRAE) + internal supply through r
amb    = env_t + max(0, met - 1.3)*58.2*r
steady = 1.3*58.2 ; shiver_cap = (3.5 - 1.3)*58.2*endurance(clamped 0..1)
t_cold = amb + steady*r
chills = t_set > 37 ;  shiver_to = t_set if chills else t_set - (37 - 36.5)             // HYPO_C + 1.5 = 36.5
warm equilibrium (needs rh, or water): M = 58.2*met; (E_res,E_diff) = insensible(M, rh*p_sat(medium)*1000) on land, 0 in water
   e_rest = max(0, e_max_w - E_diff*A) ; t_eq = env_t + (M - E_res - E_diff)*r
tau = mass*3470*r/A ;  e_req = max(0, A*(t_eq - t_set)/r)
loop while time left:
  A) core > t_set, or core == t_set and (e_req > 0 or t_cold >= t_set):                 [warm branch]
        (no rh -> stop; core == t_set and e_req <= 0 -> hold)
        on land with e_req > 0: (E, rate, eff) = sweat_w(e_req, rh, clo, e_rest)
        t_star = t_set + (e_req - E)*r/A if e_req > 0 else t_eq
        (core, used) = relax_to(core, t_star, tau, stop = t_set, left)
        sweat_ml += rate*used/3600*1000; dripping part rate*used/3600*(1-eff) goes into clothing.water_kg (cap hold_kg)
  B) chills && t_cold <= core < t_set && shiver_cap > 0 && reserve > 0 && core >= 32 && t_cold + shiver_cap*r > core:   [fever chills]
        spend/s = full-shiver reserve fraction per second (from cold_state on a 60 s probe at r_sober)
        (core, used) = relax_to(core, t_cold + shiver_cap*r, tau, t_set, min(left, reserve/spend)); reserve -= spend*used; shiver = 1 while below set
  C) t_cold < core:                                                                      [cooling]
        cold_state(body, amb, wind (0 in water), clo, left, in_water, endurance, start = core, reserve, heat_loss)
        shiver = clamp(((core_before - t_cold)/r)/shiver_cap, 0, 1) if shiver_cap > 0 && reserve > 0 && core > 32 else 0; consumes all time
  D) else:                                                                               [rewarming toward t_cold, not above t_set]
        (no rh -> stop) shivers = reserve > 0 && 32 <= core < shiver_to
        stop = min(t_set, t_cold); core < 32 -> min(stop, 32); shivers -> min(stop, shiver_to); stop <= core -> hold
        relax_to(core, t_cold + (shiver_cap*r if shivers else 0), tau, stop, left)
relax_to(core, target, tau, stop, left): if stop lies strictly between core and target: t_x = tau*ln((core-target)/(stop-target));
        if t_x < left return (stop, t_x). Else (target + (core-target)*exp(-left/tau), left).
hands as above (in air uses wind and hand_clo).  if medium < 15 or core < 35: cold_exposure_s += dt
~~~
Stage events per chunk (before = core at chunk start): crossing below 35 -> Hypothermia; below 28 -> Faint(hypothermia);
core < 24 -> Death(hypothermia); crossing up to >= 40 -> Heatstroke + Faint(heatstroke). While core >= 41.6 accumulate hot_s;
hot_s >= 2700 -> Death(heatstroke).

Set point: t_set = 37 + max(illness fever (3.15), wound fever (3.14)). heat_loss = bac_mods(bac).heat_loss (3.19).
"core_fresh": a body whose core was never simulated starts at its set point.
cold_level: 3 if core < 35; 2 if shiver > 0.2; 1 if shiver > 0 or hand_exposure > 0.3; else 0.
cognition_mult: 1 for 35 <= core < 40; 0.3 for core >= 40; below 35: clamp(1 - 0.7*(35 - core)/(35 - 28), 0, 1) (owner slope).

### 3.10 Immersion and drowning (water.py)
~~~
Segment heights (Drillis & Contini 1966): mouth Stand 0.90 H; Kneel 0.90-0.285 = 0.615 H; Sit 0.52-(1-0.90) = 0.42 H; HEAD_DEPTH 0.11 H;
   head top above mouth 0.10 H
APNEA_REST 60 s (untrained 30-90); APNEA_TRAINED 150 (owner); APNEA_COLD 15 (Tipton 1995, Hayward 1984: 10-20); APNEA_MIN 5
IDR_S 40 (instinctive drowning response 20-60 s, Pia 1974)
MOUTH_IN_UNDER_PCT 50; LOC_AFTER_BREAK_S 60; ARREST_AFTER_LOC_S 120; WAKE_AFTER_BREATH_S 60 (all owner)
COLD_WATER_C 6, COLD_STRETCH 3 (Tipton & Golden 2011, Resuscitation 82:819); HOPELESS_S 1500
POOR_BY_MIN (Szpilman, Bierens, Handley, Orlowski, NEJM 2012): <=5 min 10 %, <=10 min 56 %, <=25 min 88 %, beyond 100 %
GRADE_DEATH_PCT (Szpilman 1997, Chest 112:660): 0: 0, 1: 0, 2: 0.6, 3: 5.2, 4: 19.4, 5: 44, 6: 93
FREEBOARD anchors (owner): skill 0 -> 0 m, 10 -> 0.05, 100 -> 0.2; float aid +0.10
~~~
head_position(depth, cm, posture, conscious, skill, wave, flow, buoyant):
~~~
depth <= 0 -> Above.  h = cm/100;  level = depth + wave/2 + flow^2/(2g)
deep(conscious, skill, wave, buoyant): !conscious -> Above if buoyant else Under; skill < 10 && !buoyant -> MouthIn;
        board = interp(FREEBOARD, skill) + (0.10 if buoyant); MouthIn if wave/2 > board else Above
LieDown: conscious: Above if level <= 0.42h else deep(...)
         unconscious: buoyant && level > 0.11h -> Above; else Under if level > 0.055h else Above
LieUp  : conscious: as LieDown; unconscious: level <= 0.099h -> Above; else Above if buoyant else Under
Swim   : deep(...)
Stand/Kneel/Sit: unconscious -> as LieDown unconscious (collapses)
         level <= mouth(posture)*h -> Above; posture != Stand && level <= 0.90h -> Above (will stand up)
         level <= 0.90h + 0.05h -> MouthIn (tiptoe); else deep(...)
~~~
apnea_s(met, cold_shock, trained) = max(5, min(base, 15 + (base - 15)*(1 - cs))), base = (60 + 90*trained)/max(1, met).
buoyant(state): held by another -> true; else buoyancy_n(profile, gear_in_water(armor), float_share(floats, people), Normal) >= head_support_n.

step_immersion: 1-second sub-steps while in water.
~~~
If arrest: under_s += 1 when head Under or not buoyant; when under_s * (1/3 if water_c < 6 else 1) > 1500 and death not yet reported
           -> Death(drowning), reported. (continue)
head = head_position(...) (if depth unknown and posture != Swim: keep previous head, record gap)
conscious && head == MouthIn && skill < 10 && !buoyant: struggle_s += 1; struggle_s > 40 -> head = Under
conscious && head == Above && posture == Swim && (hand_exposure >= 1 or W' frac <= 0) && !buoyant: head = MouthIn      // swim failure
cs = cold_shock(state); level = intensity*phase
diving (action.head_under, set at the step start) && conscious && !aspirated && not held by another
   && held_s + 1 <= apnea_s(met, level, trained): head = Under; else diving = false       // he comes up and stays up for the rest of the step
wet_breath = head == Under, or (head == MouthIn && roll("water|id|t|mouth") <= 50)
wet_breath:
    under_s += 1; held_s += 1; airway = Held
    limit = apnea_s(met, level, trained) if conscious else 0
    forced = (cs.gasp && held_s <= 1) || held_s > limit
    forced && !aspirated: aspirated = true; break_at = under_s; events Gasp (if cs.gasp) + Aspirate (cause cold_shock | breath_limit)
    aspirated: airway = Choking; since_break_s += 1; conscious && since_break_s > 60 -> unconscious (loc_cause Drowning), Faint(drowning)
    (unconscious with loc_cause Drowning) or (was unconscious && head Under): hypoxic_s += 1; hypoxic_s > 120 -> arrest = true,
         alive = false, cause Drowning, airway None, event Drowned     // not final: can still be resuscitated
else:
    cs.gasp -> airway Gasping, event ColdShock once per immersion; else airway = Coughing if aspirated else Normal
    held_s = 0
    unconscious by Drowning and alive: breathing_s += 1; >= 60 -> wake, Woke(breathing)
unconscious && alive: unconscious_s += 1
~~~
Entering water: reset under_s/held_s/immersed_s and immersion counters, soak clothing, mark all wounds dirty_water unless
env.water_clean. Leaving water alive: airway Held/Choking/Gasping -> Coughing if aspirated else Normal; counters reset;
aspirated cleared; event OutOfWater(climbed).

grade_of(under_s, breath_limit = 60): after = under_s - limit; <= 0 -> 0; <= 10 -> 1; <= 30 -> 2; <= 60 -> 3; <= 180 -> 5; else 6
(grade 4 = pulmonary oedema with hypotension is unreachable: no blood-pressure model).
resuscitate(under_s, water_c, breath_limit): pct = POOR_BY_MIN(under_min / (3 if water_c < 6)) for grade 6, else GRADE_DEATH_PCT;
alive = pct <= 0 || (pct < 100 && roll("resuscitate|key|under_s") > pct). Survivor gets Mod AfterDrowning (owner AFTER_MODS):
~~~
grade 1: 600 s   speech 0.8
grade 2: 6 h     speech 0.7, endurance 0.8, strength 0.9
grade 3: 12 h    speech 0.6, endurance 0.6, strength 0.8
grade 5: 24 h    speech 0.5, endurance 0.4, strength 0.6, cognition 0.8
grade 6: 72 h    speech 0.4, endurance 0.3, strength 0.5, cognition 0.6       (all with cough)
~~~
rescue(state): OutOfWater(rescued); posture Swim -> LieUp if unconscious else Stand; if aspirated or arrest: resuscitate with
breath_limit = break_at; survivor of arrest becomes alive, unconscious (loc_cause Drowning), airway Coughing; failure ->
Death(drowning) reported.

Holding another person's head above water (scene_hooks.hold_in_water), valid for one step: both in water, holder
conscious. static = can_hold_other(...) -> mode Tread; else if holder W' frac > 0 && hand_exposure < 1 && head != Under ->
mode HoldOther (MET 9.8*economy); else not held ("too heavy"). Held person counts as buoyant. At step end the hold lapses;
a HoldOther holder whose W' hit 0 / lost consciousness / left water emits ReleasedHold.

### 3.11 Chest-compression asphyxia (asphyxia.py)
CRUSH_LOC_S = 30, CRUSH_DEATH_S = 360 (owner; Fruin 1993, "The causes and prevention of crowd disasters" [unverified]).
compress_chest(vent 0..1, seconds): keeps the worst vent and the longest duration. Per step: on = min(dt, crush.left_s);
rate = 1 - vent; debt hypoxia_s grows by rate*on; debt at or above 30 while compressed and conscious -> Faint(asphyxia), also when the line was crossed earlier
[NEW] (DECISIONS 38); crossing 360 -> Death(asphyxia).
Free breathing for off = dt - on: debt -= off * 30/60; debt reaching 0 wakes a body unconscious by Asphyxia (not one its blood loss keeps
down: its faint goes on as BloodLoss). A fight wakes a choked-out body after 20 s of breathing air (s10 5.3 step 7); that wake sets the
debt to 0 and, on land with no compression left, the airway to Normal, so the next choke counts from 0. Airway: Choking
while compressed, Gasping while debt > 0, then Normal (not in water).

### 3.12 Injury sources (injury.py)
Severity from energy (copy of the kernel's _ratio/_grade; kernel tables in Appendix A.5):
~~~
size = clamp((mass/70)^(2/3), 0.1, 1.2)
blunt/crush: contact default 40 cm2; density = clamp((40/contact)^0.25, 0.8, 1.5) if the weapon kind is blunt/crush else 1
             ratio = net_j*density / (BLUNT_TOLERANCE_J[part]*size)
cut/pierce : contact default 4 cm2;  density = clamp((4/contact)^0.25, 0.7, 1.6)
             ratio = net_j*density / (TOLERANCE_J[part]*KIND_FACTOR[kind]*size)
severity = count of SEVERITY_LIMITS (0.15, 0.4, 1.0, 2.0, 4.0) <= ratio
bleed_rate(sev, kind, part): burn/frost 0; blunt/crush below BLUNT_SPLIT_SEVERITY[part] 0 (closed bruise);
             else round(BLEED_ML_MIN[sev] * BLEED_KIND[kind, crush as blunt] * (2 if Neck), 3)
pick_part(roll 1..100): cumulative hit_shares in Part order
~~~
Fall: energy = m*g_world*h; SURFACE_STOP_M rock 0, wood 0.01, soil 0.05, sand 0.10, snow 0.30; BODY_STOP_M 0.05 (owner).
net = energy * 0.05/(0.05 + stop) * BLUNT_TRANSFER(0.25). Part: given (feet first) or pick_part(roll("fall",key,"part")).
severity = grade(net, part, blunt, mass); kind = Crush if sev >= 4 else Blunt. (Sanity anchor cited: LD50 of falls ~4 storeys,
12-15 m; Buckman & Buckman 1991, J Trauma 31:1336.)

Burn: dose = flux_kw_m2^(4/3) * seconds (thermal dose units). Degree thresholds 80 / 240 / 870 TDU (lower bounds; O'Sullivan &
Jagger 2004, HSL/2004/04, HSE "Human vulnerability to thermal radiation offshore"). One Burn wound of severity = degree on
each exposed part; tbsa = Σ hit_share[part]*side_share for degree >= 2. Burn shock if tbsa >= 20 % (adult) or 10 % (child <
14 y) (ATLS 10th ed.): all wounds raised to severity >= 4, event BurnShock. baux = age + tbsa (Baux 1961).

Frostbite (Python: implemented, not wired): wc = wind_chill_c(air, wind_kmh) (Appendix A.4). Minutes to frostbite of exposed
skin (Environment and Climate Change Canada, midpoints): wc > -28 none; > -40: 20; > -48: 7.5; > -55: 3.5; else 1.5.
severity = count of (1.0, 2.0, 4.0) <= minutes/limit (owner body.frost_grades), one Frost wound per exposed part.

Tool slip (not wired): share of tool energy into the hand by check degree -1: 0.1, -2: 0.3, -3: 0.6 (owner). net = 0.5 m v^2 *
share; grade; for cut/pierce sev capped at 4, then vessel roll: if ratio >= 1 and roll <= 100*VESSEL_CHANCE[part]*min(1, ratio/4) -> 5.

Expected strike wounds (no dice; used for threat estimation): energy = 0.5 m v^2. For each part with share s:
layers = armour covering part; absorbed = Σ absorb_j[kind]. blunt_net = energy*0.25 if kind != blunt or any rigid layer, else
max(energy - absorbed, energy*0.25). sev_b = grade(blunt_net, blunt). If kind != blunt and energy > absorbed: (pen, ratio) =
grade(energy - absorbed, kind), pen capped 4; p_v = VESSEL_CHANCE[part]*min(1, ratio/4) if ratio >= 1; rows: (p_v, kind, 5),
(1 - p_v, kind, pen) if pen >= sev_b else (1 - p_v, blunt, sev_b). Output [(s*p, wound)] for severity > 0.

part_functions(wounds): per part factor = Π over wounds of [WOUND_FACTOR[sev] + (1 - WOUND_FACTOR[sev])*healed]; a limb under
tourniquet = 0. arm_l/arm_r/leg_l/leg_r = their part; chest_breath = chest*abdomen; mouth_speech = head*neck; eyes = ears = head;
head = head*neck. WOUND_FACTOR = (1.0, 0.97, 0.85, 0.55, 0.2, 0.0).

### 3.13 Bleeding, shock, first aid, blood restoration (bleeding.py)
~~~
FAINT_SHARE 0.4, DEATH_SHARE 0.5 of blood volume (kernel vital_status thresholds)
PRESS_FACTOR 0.2 (owner);  BANDAGE_FACTOR by surgery check degree: 3: 0.1, 2: 0.2, 1: 0.35, -1: 0.7, -2: 0.9, -3: 1.0 (owner)
BANDAGE_FLOOR_SEV5 0.5 (owner);  improvised dressing = tool quality -15
LEGS_UP_L 0.3 (Monnet & Teboul 2008, Crit Care 12:108)
TQ_SAFE_S 2 h (Kragh et al. 2008, J Trauma 64:S38);  TQ_LOSS_S 6 h (Lakstein et al. 2003, J Trauma 54:S221) [unverified]
PLASMA_H_DRY 48, PLASMA_H_WET 24, RBC_DAYS 56 (American Red Cross; Kiss et al. 2015, JAMA 313:575)
~~~
Blood loss with clotting (kernel advance_bleeding, closed form, composable): for each wound, rate = bleed_ml_min/60 ml/s,
tau = CLOT_TAU_S[severity] = (1, 120, 300, 900, 1200, None) s:
lost_ml += rate*dt if tau None else rate*tau*(exp(-age/tau) - exp(-(age+dt)/tau)); age += dt. blood_lost_l capped at volume.
Wounds under tourniquet bleed 0; pressed wounds bleed * press factor for the step.

step_bleeding(dt, press): faint_l = 0.4*V + (0.3 if legs_up); death_l = 0.5*V. Crossing times within the step found by bisection
(40 iters) on the closed form: events Faint(blood) (only if faint_l <= death_l) and Death(blood) at exact at_s. rbc_lost_l +=
max(0, Δlost) (cap V). Tourniquet timers advance; crossing 2 h -> LimbThreat, 6 h -> LimbLost. If shock_class rose -> Shock{class}.
Same-second ordering: faint before death.
status(actor) = kernel vital_status (dead/unconscious/shock/wounded/ok) except Unconscious -> Shock while legs_up and loss < faint_l.
limb_risk(tq_s) = 0 until 2 h, linear to 1 at 6 h (not wired).

aid(patient, wound, kind, helper, item, seconds): helper must be able to act. While helping, the wound is pressed (0.2) for
'seconds' of bleeding. Then: Press -> ok. Bandage -> surgery check by helper (tool = item if it is a surgery tool, else improvised
-15); bleed *= BANDAGE_FACTOR[degree] (severity 5: not below 0.5); treated = max(treated, 1); ok = check success. Tourniquet ->
only limbs; all wounds on that limb get tourniquet_s = 0. LegsUp -> legs_up = true. Patient death during the aid -> "died".
A bandage or tourniquet in a fight scene (s10 5.10, `we_fight::kernel::KernelPorts::aid`) follows the same rule on the fight's
sheets: the worst bleeder, the improvised tool, the scene's check rules, the factor of the degree on a failed check too. The world's body then gets it as
an Aid effect with that degree. It takes one moment, without the pressing for 'seconds' (deviation, DECISIONS 42).

restore_blood(minutes, drank_ml): volume: hours = 48 - 24*min(1, drank_ml/(lost*1000)); blood_lost *= exp(-minutes/(hours*60/3)).
RBC: rbc_lost *= exp(-minutes/(56*day_min/3)).
anemia_factor = 1 if rbc_lost <= 0; 0 if V - lost <= 0; 1 if rbc ≈ lost (isclose); else clamp((V - rbc)/(V - lost), 0, 1)
(VO2max ~ haemoglobin: Ekblom, Goldbarg, Gullbring 1972, J Appl Physiol 33:175). Multiplies endurance and VO2max.
wound_lethality(wound, body) -> 0..1: 1.0 if the wound alone makes vital_status dead (severity 5 in head/neck/chest); else
min(1, advance_bleeding(only this wound, 6 h).lost / V / 0.5).

### 3.14 Healing, infection, sepsis, fever (healing.py)
~~~
BASE_DAYS  by severity 0..5 = 0, 7, 10, 21, 56, 112   (owner; "verify against MSD/NHS")
BURN_DAYS  = 0, 6, 21, 60, 90, 120                     (ISBI Practice Guidelines for Burn Care 2016; 4-5 owner)
FROST_DAYS = 0, 10, 28, 90, 120, 150                   (Handford et al. 2014, Extrem Physiol Med 3:7 [unverified]; 4-5 owner)
CARE_FACTOR none 1.3, basic 1.0, good 0.85;  INFECTED_SLOW 0.3
INFECTION_BASE 0.035 (Hollander et al. 2001, Acad Emerg Med 8:716 [unverified]);  INFECTION_WINDOW_DAYS 5
UNTREATED_MULT 3.0, DIRTY_WATER_MULT 3.0, INFECTION_SEV_REF 2.0, INFECTION_BURN_MULT 2.0, INFECTION_CAP 0.95
SEPSIS_AFTER_DAYS 5, SEPSIS_DEATH_DAY 0.05;  FEVER_C infected +1.5, sepsis +2.5        (all owner)
heal_days(kind, sev, care, nutrition) = table[sev] * CARE_FACTOR[care] / (0.5 + 0.5*clamp(nutrition,0,1))
progress(w, t) = clamp(max(healed, (t - since_min)/(heal_days*day_min)), 0, 1)
infection_risk(dirty, treated, days, sev, kind): Blunt with sev <= 1 -> 0
   p = 0.035*max(1,sev)/2.0; untreated *3; dirty water *3; burn *2; p = min(0.95, p); return 1 - (1-p)^(min(days,5)/5)
daily p = 1 - (1 - p_window)^(1/5)
~~~
step_healing over [t, t+minutes): for each wound and each wound-day boundary 'day' (from since_min, day >= 1) crossed:
if not infected and day <= 5: roll(key,"inf",id,day; 10000) <= round(10000*daily p) -> infected (infected_day = day), events
Infected + Fever(+1.5). If infected and treated < 2 and day - infected_day >= 5: mark sepsis (event Sepsis +2.5 once) and roll
(key,"sepsis",id,day; 10000) <= 500 -> Death(sepsis). Then healed += minutes * (0.3 if infected else 1)/(heal_days*day_min);
healed >= 1 and no tourniquet -> removed, event Healed. fever_c(wounds) = max(2.5 if sepsis, 1.5 if infected).

### 3.15 Illness (illness.py, health.py)
ILLNESSES table (data, owner): only one entry in Python — "common cold": incubation 2 days, course 7-10 days, virulence 0.3
[unverified], no death_severe. Schema: { incubation_days, days: (lo, hi), virulence 0..1, death_severe: 0..1 }.
~~~
illness_days(roll01) = lo + min(hi - lo, floor(roll01*(hi - lo + 1)))
stage(t) = Incubation if days_passed < incubation; Sick if < incubation + days; else Over      (days_passed = (t - since) div day_min)
daily_exposure(contacts): per illness id with n ill contacts (skip if already ill): v_eff = min(1, (1 - (1-v)^n) * env.virulence_mult)
    save_disease(actor, id, v_eff) (Appendix A.6); effect Ill or Severe -> new Illness {since: t, days: illness_days((roll("days")-1)/99), severe}
ill_mods (stage Sick): SICK endurance 0.7, strength 0.85, speed 0.85, cognition 0.9; SEVERE 0.4, 0.6, 0.6, 0.75 (owner);
    fever +1.0 sick / +2.0 severe (owner). Multiple illnesses multiply; fever = max.
illness_death (severe, Sick, once per day): daily = 1 - (1 - death_severe)^(1/days); roll(10000) <= round(10000*daily)
recovered: stage transition to Over between t0 and t1 -> event Recovered at since + (incubation + days)*day_min; record removed.
~~~

### 3.16 Pain (pain.py)
~~~
PAIN_BY_SEVERITY 0..5 = 0, 20, 35, 55, 75, 90 (NRS*10, owner);  KIND_PAIN blunt/cut/pierce 1.0, crush 1.1, burn 1.2, frost 0.8
TOURNIQUET_PAIN 60 (Kragh 2008);  INFECTED_PAIN +15
STATE_PAIN weights: cold_hands (0..1) 30, hangover (0..1) 30, hunger (level 0..5) 5, thirst (level 0..5) 5, heat (0..1) 24 (= 20*1.2)
wound_pain = PAIN_BY_SEVERITY[sev]*KIND_PAIN*(1 - progress) (+15 infected; at least 60 under tourniquet), clamp 0..100
raw = 100 * (1 - Π(1 - c_i/100)) over wound pains and state contributions (weight*value)
pain = round(clamp(raw * (1 - clamp(analgesia,0,1)) * (1 - 0.5*clamp(arousal,0,1)), 0, 100))       // stress analgesia max 0.5 (Butler & Finn 2009)
analgesia = 1 - (1 - drug.analgesia)(1 - alcohol.analgesia)
bands (Serlin et al. 1995, Pain 61:277), nrs = pain/10: < 1 none, < 5 mild, < 7 moderate, else severe
cognition multiplier by band: 1.0, 0.97, 0.9, 0.75 [unverified]
pain_places: per part union of wound pains, sorted desc -> (part, band)
~~~

### 3.17 Arousal and fear (arousal.py)
~~~
RISE_TAU_S 5 (owner);  HALF_LIFE_S 180 (adrenaline plasma half-life 2-3 min, Goodman & Gilman)
HR_REST 70, HR_PEAK 185 (owner);  zones HR_FINE 115, HR_COMPLEX 145, HR_TUNNEL 175 (Siddle 1995; Grossman & Christensen 2004)
FINE_AT (0.6, 0.3); SENSE_AT_TUNNEL 0.3; PAIN_SUPPRESS_MAX 0.5; SPEECH_DROP 0.5 from level 0.5; TREMOR_FROM 0.6; VENT_ADD_MAX 15 l/min
YD_OPT 0.4, YD_K 1.0 (Yerkes–Dodson 1908 gives the shape only)
FEAR_SECONDS shaken 30, panic 120;  FEAR_LEVEL floor shaken 0.7, panic 0.9
FEAR_MODS: steady {0, 0 dis, no flee, speech 1.0}; shaken {-10, 0, no, 0.8}; panic {-25 modifier, 1 disadvantage, flee, speech 0.4}
step_arousal(intensity 0..100, dt): target = intensity/100; tau = 5 if target > level else 180/ln 2
    level = target + (level - target)*exp(-dt/tau); t_s += dt; fear expires at until_s; level = clamp(max(level, FEAR_LEVEL[fear]), .., 1)
hr_bpm = 70 + level*115
fine_motor: hr <= 145: ramp(115..145 -> 1..0.6); else ramp(145..175 -> 0.6..0.3)
vision_cone = hearing = ramp(hr, 145..175 -> 1..0.3)        // level 0.652 .. 0.913
cognition = 1 if level <= 0.4 else max(0, 1 - (level - 0.4)^2)
speech = 1 - 0.5*max(0, (level-0.5)/0.5);  tremor = max(0, (level-0.6)/0.4);  vent_add = 15*level
fear_state(sheet, intensity): kernel save_fear (composure check, modifier -0.6*intensity + 20): success Steady; degree <= -2 Panic; else Shaken;
    until_s = now + FEAR_SECONDS. apply_fear: a heavier unexpired fear is not replaced by a lighter one; level raised to the floor.
~~~
Only fine_motor, cognition, tremor and vision_cone are consumed by other code in Python; hearing/speech/vent_add are computed
but unused.

### 3.18 Threat intensity from facts (threat.py)
Scale 0..100 = 100 * probability of death/grave outcome (same scale as save_fear).
~~~
Strike        : 100 * wound_lethality(received wound)
WeaponAimed, Shout: 100 * p_hit * lethality, lethality = Σ p_i * wound_lethality(w_i) over expected_strike_wounds (or a given wound)
Fire          : baux index (age + %TBSA), capped 100
Water         : head position not Above -> 10 (first band of POOR_BY_MIN), else 0
~~~
threat_from: value 0 -> nothing. With dice: fear check (key "fear:{id}:{kind}:{t}") and the threat is queued for the next arousal
step; without dice only the arousal target. Several threats in a step: the strongest wins. The older owner-table variant
(THREAT_KINDS weapon_aimed, shout_at, attack_near, ally_down, allies_flee, cornered with owner-supplied intensities) had no
defaults in Python; Rust keeps only the fact-derived variant plus optional config intensities for the social kinds.

### 3.19 Alcohol (intox.py)
~~~
Widmark 1932: r = M 0.68, F 0.55, unknown 0.615; BETA = 0.15 g/L/h (Jones 2010, Forensic Sci Int 200:1)
absorption first order: ka = 0.07 /min fasted, 0.025 /min fed; bioavailability F = 1.0 fasted, 0.8 fed (Jones & Jönsson 1994, J Forensic Sci 39:1084) [unverified]
Dubowski 1985 (J Stud Alcohol Suppl 10:98): VOMIT 1.8, STUPOR 2.5, UNCONSCIOUS 3.5, LETHAL 4.5 g/L
HANGOVER_MIN_BAC 1.1 (Verster 2008), HANGOVER_H 24 (Penning et al. 2010) [unverified]; DIURESIS 10 ml urine per g ethanol (Eggleton 1942; Hobson & Maughan 2010)
KEEP_MIN = 48 h
~~~
trace(drinks, t): minute-stepped from the first drink: each drink enters a gut pool (g*F) at its minute; each minute
take = gut*(1 - exp(-ka*step)); level = max(0, level + Σtake/(r*kg) - 0.15/60*step); peak tracked; an "episode" restarts when a new
drink arrives after level returned to 0; zero_at = first time level == 0 after a peak while gut inflow < beta.
~~~
bac_mods(b): reaction_time x(1 + 0.15b); fine_motor max(0.2, 1 - 0.15b); balance max(0, 1 - 0.25*max(0, b - 0.5));
   cognition max(0.2, 1 - 0.12b); analgesia min(0.5, 0.2b); heat_loss 1 + 0.1*min(b, 3) [unverified];
   flags vomit b>=1.8, stupor b>=2.5, unconscious b>=3.5        (continuous slopes: owner)
hangover level = min(1, peak/2) * (1 - hours_since_zero/24) if bac == 0, zero_at known, peak >= 1.1
diuresis_ml = 10 * Σ g of drinks in (after_t, until_t]
lethal check: only if peak can reach 3.5 (Σ g*F/(r*kg) >= 3.5): one save_poison per episode with dose = bac/4.5*mass, LD50 = 1 mg/kg
   (i.e. 50 % death at 4.5 g/L, probit slope 4 of the kernel); key = episode start; re-rolled only when the episode peak rises.
~~~
Without recorded drinks a stored bac simply decays by 0.15 g/L/h.

### 3.20 Substances (pharma.py)
One-compartment PK with first-order absorption (Bateman; Rowland & Tozer), Emax effects (Holford & Sheiner 1981):
~~~
ke = ln2/half_life; ka from tmax by bisection of tmax = ln(ka/ke)/(ka - ke) (requires tmax < 1/ke)
C(t) = Σ doses F*D/(Vd*kg) * ka/(ka-ke) * (exp(-ke τ) - exp(-ka τ))         [mg/L]
effect_e = 1 - Π_substances (1 - Emax*C/(EC50 + C) * (1 - antidote_block))   for e in analgesia, drowsy, vomit, seizure
active_dose_mg = Σ doses younger than 5 half-lives: mg*exp(-ke*max(0, τ - tmax)), times (1 - block)
episode: chain of doses each within 5 half-lives of the previous; peak at one of the intake times
lethal_check: save_poison(active dose, ld50_mg_kg), one roll per episode (key: substance, episode start); re-rolled on a higher peak
~~~
Substance schema (data file, world-defined; empty in Python): { tmax_min, half_life_min, f (0,1], vd_l_kg, effects: {effect:
[EC50 mg/L, Emax]}, ld50_mg_kg?, antidote?: {name, block 0..1} }.
Substance events (once per episode): Vomit when bac >= 1.8 or vomit effect >= 0.5 (owner SUBSTANCE_EVENT_AT); Seizure when seizure
effect >= 0.5; Faint(alcohol) when bac >= 3.5 (sets unconscious, loc_cause Alcohol). drowsy multiplies cognition and reaction by (1 - drowsy).

### 3.21 Sleep mechanics (sleep.py)
~~~
CYCLE 90 min. sleep_stage(asleep_min): cycle = floor(m/90), pos = m mod 90
   rem_start = 80 - 10*min(cycle, 3)  (REM 10/20/30/40 min); n3_end = min((70, 55, 40)[cycle] or 0 for cycle >= 3, rem_start)
   pos < 5 -> N1; pos >= rem_start -> REM; 25 <= pos < n3_end -> N3; else N2          (Carskadon & Dement; shape simplified)
WAKE_DB N1 40, N2 55, N3 75, REM 60 (owner; Bruck 2001, Busby 1994)
threshold += 15 if age < 15; += 3*sleep_level; += 8*bac; -= 10 if meaningful sound (Oswald 1960)
if ambient noise known and db < ambient + 10 -> 0;  wake_chance = 1/(1 + exp(-(db - threshold)/5));  wakes if roll <= round(100*chance)
INERTIA_MIN N1 5, N2 15, N3 30, REM 10, * (1 + 0.5*sleep_level)      (Tassi & Muzet 2000; Hilditch & McHill 2019)
sleep_mods: over = max(0, awake_min/60 - 16); reaction = 1/(1 + 0.025*over); cognition = max(0.4, 1 - 0.015*over)   (Dawson & Reid 1997, Nature 388:235; Lim & Dinges 2010)
            inertia share = left/total: cognition *= 1 - 0.3*share; reaction *= 1 - 0.3*share
involuntary_chance = min(1, (sleepy_pm - 800)/400) * posture {lying 1.0, sitting 0.6, standing 0.2, moving 0.05} * max(0, 1 - arousal)
quality = clamp(0.85 if bare ground else 1) - 0.25*max(0, 36.5 - core) - 0.6*pain/100 - 0.02*max(0, noise_db - 45), floor 0.1, cap 1
~~~
Quality feeds SleepAnchor.q_pm. Dozing: not asleep, conscious, not in water, sleepy known -> roll vs involuntary_chance ->
FellAsleep. Waking in a scene records stage and time (inertia) and truncates the needs sleep anchor's 'until'.

### 3.22 Speech budget (speech.py) — engine form
World mechanic kept: how many syllables per time window and at what loudness a body can produce; language-specific parts dropped.
~~~
SYL_PER_S 5 (languages 4-7: Pellegrino, Coupé, Marsico 2011, Language 87:539)
BREATH_GROUP_S Even 4.0 (Hixon 1973; Winkworth et al. 1995), Fast 2.0, Heavy 0.8, Gasping 0.3, None 0
SPEAK_DUTY    Even 0.9, Fast 0.6, Heavy 0.3, Gasping 0.1, None 0     [unverified]
VOICE_DB at 1 m: whisper 35, low 52, normal 60, loud 72, shout 85   (Pearsons, Bennett, Fidell 1977, EPA-600/1-77-025; ANSI S3.5-1997) [unverified]
VOLUME_AIR: whisper 0.7, low 1.0, normal 1.0, loud 0.8, shout 0.6  [unverified]
MAX_VOLUME_BY_BREATH: Even shout, Fast shout, Heavy loud, Gasping low, None -;  chest wound sev >= 3 caps at normal; neck wound sev >= 3 caps at whisper
body mult = Π: chest wound sev 2..5 (0.85, 0.6, 0.3, 0.1); neck (0.8, 0.5, 0.15, 0); head (0.9, 0.7, 0.4, 0);
   shock class 0..4 (1, 0.95, 0.8, 0.5, 0.2); arousal > 0.6: 1 - 0.5*(a-0.6)/0.4; shiver grade 0..3 (1, 0.9, 0.7, 0.4);
   max(0.3, 1 - 0.15*bac); pain > 40: 1 - 0.4*(p-40)/60;  times min(1, caps.speech)      [all unverified, owner]
total syllables = floor(5 * sec * SPEAK_DUTY[breath] * air * mult);  phrase = floor(5 * BREATH_GROUP_S[breath] * air * mult)
zero when: unconscious/asleep, head under water, mouth busy (dive, drink, eat), no breath, caps.speech < 0.3
shiver grade = count of (0, 1/3, 2/3) < shiver
~~~

### 3.23 Action timing (timing.py)
~~~
strike/thrust: ROUND_S 3.0;  defend: 0 (reaction, one per round)
step: n * 0.415*height / walk speed;  rise: rise_seconds if lying else 0
dash (default 5 m): d(t) = vmax*(t - tau*(1 - exp(-t/tau))), tau 1.2 s (Furusawa, Hill, Parkinson 1927), solve by bisection (60 iters)
syllable: 1/5 s;  drag 1 m: drag_plan of one carrier, reference adult body on grass
draw weapon by carry slot: hand 0, belt 1.0, sheath 1.5, holster 1.5, back 3.0, bag 8.0 s (owner); stow = draw * 1.5 [unverified]
take 1.0, hand over 1.5, dive 2.0, bandage 60, tourniquet 30 s (owner; Kragh 2008 20-40 s) [unverified]
doors (MTM-1, 1 TMU = 0.036 s; elements R30B 12.9, G1A 2.0, M30B 13.4, T90S 5.4, P3NSD 53.4, APA 10.6, RL1 2.0):
   open = 0.036*(12.9+2.0+5.4+13.4+2.0) = 1.285 s; close = bolt = 0.036*(12.9+2.0+13.4+2.0) = 1.091 s;
   key in lock = 0.036*(53.4+2*5.4+2.0) + 1.0 = 3.383 s; ring = 0.036*(12.9+10.6) = 0.846 s; break = one ROUND_S attempt
manual actions (take, hand over, draw, stow, bandage, tourniquet, door actions) * 1/max(caps.fine, 0.05); caps.fine holds the hand factor (DECISIONS 62)
spend_actions(list, step_s): sequential until time runs out; reactions floor(step_s/ROUND_S) (min 1); order_key = reaction_ms/1000 + first action s
order_moves: sort by (reaction_ms, action duration, id)
step length by scene kind: fight/water/chase = ROUND_S; daily = step_min*60
~~~

### 3.24 Signs: perception filter (signs.py)
The engine exposes body state to observers only through sign enums (never raw numbers). Keep as engine API.
~~~
own_signs (alive & conscious only):
  UnderWater (head Under); Choking (airway Choking or aspirated in water) else Coughing; BreathHeld; BreathHeavy (airway Gasping, or
  W' frac <= 0.5) / OutOfBreath (frac <= 0.15); VeryCold (cold_level 3) / Cold (>= 1); Shivering; HandsNumb (hand_exposure >= 1 or
  hand_function < 0.5); Wet (wet > 0.1 or in water); Overheated (core >= 39) / Hot (core >= 38, or sweating with met > 3); Scorched
  (heat_pain > 0); Wound(part) per wounded part; Bleeding (Σ current rates >= 1.0 ml/min, rate_now = bleed*exp(-age/tau), 0 under
  tourniquet); Dizzy (shock class >= 2); Weak (shock >= 1 or frac <= 0); Drunk (bac >= 0.5); SeverePain / Pain (bands); HeartPounding
  (hr >= 145); Trembling (arousal tremor > 0 and not shivering); Sleepy (drowsy >= 0.5); Nauseous (bac >= 1.8 or vomit told); Panic /
  Afraid; CannotSpeak (head Under/MouthIn or airway Held/Choking/None)
visible_signs(level 0 none, 1 far, 2 mid, 3 near):
  >= 1: in water: FaceDownInWater | HeadUnder | StrugglingInWater | InWater; else Posture(p); Still or Asleep when dead/unconscious
  >= 2: BreathHeavy, Coughing, Shivering, Limp (leg wound sev >= 2, standing, on land), Sweating, Wet, Blood (bleeding, or any non-blunt wound sev >= 2)
  >= 3: Pale (shock >= 2, core < 35, or dead), BloodOn(part) (wound rate >= 1 ml/min), Clutching(part of worst wound) when in severe pain
~~~

### 3.25 Wound tier (wound_tier.py + body_words contract)
Three-level summary for self/other assessment: severity = max wound severity on the part (or body), lethality = min(1, Σ
wound_lethality), shock = shock class (whole body only).
Mortal if lethality >= 1.0 or shock >= 4; Heavy if severity >= 3 or lethality >= 0.3 (= 0.15/0.5) or shock >= 2; Light if any
> 0; else None.

### 3.26 Acute step orchestration (scene_state.advance, scene_peers, scene_hooks)

advance(state, dt, env, action, dice) -> (state, events). Pure: input not mutated. Order is load-bearing:
~~~
0. dt <= 0 -> no-op. Dead and (death reported or not in water) -> only the clock advances.
1. met = max(1, action.met); apply posture, load_frac, heat_w.
2. Water transitions: action.out_of_water && in_water -> rescue(); env.in_water && !in_water -> enter water (begin immersion, soak);
   env.in_water == false && in_water -> leave water (OutOfWater(climbed)).
   In water: wounds get dirty_water (unless water_clean); swim mode (action, or the hold mode) raises met to at least swim_met(skill, mode).
3. Peers in this order:  effort -> hold -> thermal -> water(immersion) -> bleeding -> pharma -> arousal -> pain
4. step_asphyxia;  step_poison (lethal alcohol / substance, one roll per episode)
5. Vital check: status = bleeding.status(sheet)
      Dead && alive  -> Death(cause BloodLoss if blood_lost >= 0.5 V else Wound), reported
      Unconscious && conscious -> unconscious (loc_cause BloodLoss), Faint(blood_loss)
      core < 28 && conscious -> unconscious (Hypothermia);  core >= 40 && conscious -> unconscious (Heatstroke)
6. On land, alive, unconscious: unconscious_s += dt (Drowning without arrest: breathing_s += dt). Wake rules by loc_cause:
      Drowning: !arrest && breathing_s >= 60;  BloodLoss: status not Unconscious/Dead;  Hypothermia: core >= 28;
      Heatstroke: core < 39;  Alcohol: bac < 3.5;  Shock (fight faint from the kernel's save_shock): unconscious_s >= 20 (SHOCK_WAKE_S
      [unverified]) and status not Unconscious/Dead;  Asphyxia: by step_asphyxia (debt 0), or by the fight's `woke` row through
      wake_from_fight, which settles the debt to 0 (w3 3.15, DECISIONS 38).     -> Woke(cause)
      No rule wakes a body its blood loss keeps down: a faint whose own cause is over goes on as BloodLoss.
7. A body that lost consciousness this step while Stand/Kneel/Sit on land -> LieDown.
8. asleep: asleep_min += dt/60.  met_s += met*dt;  t_s += dt;  end-of-step hold release;  expire mods with until_s <= t_s;  sort events by at_s.
~~~
Peer details not covered above: pharma step recomputes bac at the step end from the drinks list (or linear decay) and
pharma effects from doses; arousal step applies queued fear, uses max(action.threat, queued threat_in) as intensity;
pain step uses states {cold_hands: hand_exposure, hunger and thirst levels 0..5 from needs, heat: heat_pain, hangover}.

Mods: a list of named multiplier sets with optional expiry; mult(cap) = product over mods (After-drowning, Starvation).

Persistence between scenes in Python (open_body / fold_back): core_c, shiver reserve, hand_exposure, wet, bac, doses, drinks,
antidotes, arousal state, mods, effort {frac, met, vo2}, unconsciousness (unconscious_s, loc_cause, breathing_s, hypoxia_s),
immersion block, alive/cause, end minute. On reopen with elapsed time: W' rests at 1 MET for the gap; unconscious time grows by
the gap; hypoxia debt is repaid; wake rules re-evaluated; a body left in water is declared out of water with a data gap
("immersion between scenes not simulated"); a drowned-but-unreported body after a gap yields the gap "death of the drowned was
never reported". spent returned to needs: met_min = met_s/60, minutes, sweat_ml, blood_lost_ml. The Rust design removes this
open/fold machinery entirely (8.1).

Verb -> body action (scene_hooks.MOVE_BODY; the hidden action-menu mechanic). Each engine action maps to (MET key, posture
change, swim mode when in water):
~~~
Walk/Approach/Leave/Step/Retreat : walk 3.5, Stand, Swim
Run/BreakThrough                 : met_of_speed(speed_ms(run)), Stand, Swim
Swim/Dive                        : swim leisure 6.0, Swim, Swim
TreadWater                       : 3.5, Swim, Tread
Strike/Shove/Press/Grab/Wrest/Restrain/Guard : fight 10.3, -, Tread
PullOut(drag)                    : 7.8, -, HoldOther
Bandage/Tourniquet               : sedentary 1.5, Kneel, Tread
Signal/Freeze/Surrender/Wait/Look/Listen/Silent/Talk/Rest : rest 1.0, -, Tread
StandUp : 1.0, Stand;  Sit : 1.5, Sit;  LieDown : 1.0, LieUp;  Eat/Drink/Wash : 1.5;  Cook : 2.0, Stand
~~~
In water posture is always Swim; holding someone forces HoldOther. Unknown action -> rest.

### 3.27 Actor sheet for skill checks (scene_view.actor_sheet) and body_view

The checks kernel sees a PhysBody with current modifiers baked in:
~~~
hands  = hand_function;  afine = arousal fine_motor;  b = bac_mods (if bac > 0);  slp = sleep_mods;  pm = pain cognition mult
fine_motor *= hands * afine * mods.fine * (b.fine_motor)
grip_kg    *= hands * mods.strength
speech     *= shiver_mults.speech * mods.speech
agility    *= b.balance                                   // alcohol balance has no other carrier in the kernel
cognition  *= thermal.cognition_mult * b.cognition * arousal.cognition * (1 - drowsy) * mods.cognition * slp.cognition * pm
reaction_ms = reaction_ms * b.reaction_time / max(0.05, thermal.cognition_mult * (1 - drowsy) * slp.reaction)
endurance  *= mods.endurance * anemia_factor
sprint_m_s *= mods.speed
wounds = valid wounds; blood_lost_l = min(V, blood_lost)
conditions: Prone if lying or unconscious; Grabbed; Exhausted(level = min(5, exhausted_day + (1 if core < 35) + (1 if W' frac <= 0))); Poisoned
flags: legs_up, unconscious (for causes the kernel cannot see), applied-mod names (journal)
~~~
body_view (capability read-out, engine-only numbers): alive, conscious, asleep, speech_mult (0 if unconscious, head not Above or
airway Held/Choking/None; else cold-shock speech * shiver speech * min(1, mods.speech)), can_speak, airway, effort frac,
hands (hand_function * min(1, mods.fine) * arousal fine; 0 if unconscious), grip_kg = caps.strength*41*hand_function,
speed_mult = caps.speed, carry_mult = caps.strength*caps.endurance, perception_mult = min(caps.vision, caps.cognition),
cognition_mult, in_water, head, posture, cold level, wet, shivering, hot (core >= 38.5, owner HOT_CORE_C), fear, pain, vital
status, and in water swim_ms = still_speed(skill, max(0.05, frac)) * hands.
Fight-pose reconciliation (sheet_pose): the fight sheet owns Prone/Grabbed during combat; Prone in sheet -> body lies (keeps a
lying posture or becomes LieDown); no Prone and body lying and conscious -> Stand.
scene_exhausted = max(exhausted_day, exhausted_level(W')) capped 5.

### 3.28 Animals: species mass, build, natural weapons, individuals (anatomy.py, fight_ports.natural_weapons_of)
Inputs: ecology rows (name, density per km2, lifespan y, speed, medium land|air|water, diet list) from the life subsystem.
~~~
herbivore mass (Damuth 1981, Nature 290:699): D = 10^4.23 * M_g^-0.75  =>  M_kg = (10^4.23/D)^(4/3)/1000
predator mass (Carbone & Gittleman 2002, Science 295:2273): 90.1*M^-1.05 predators per 10 000 kg prey
        prey biomass B = Σ D_prey*M_prey (kg/km2) => M = (90.1*B/10000/D)^(1/1.05); no known prey -> species omitted
world scatter: * 10^(0.3 * normal(seed, "fauna:"+name, "mass")) [unverified]
gravity: / max(0.6, g);  climate: land 1 - 0.005*(T_mean - 15) (Bergmann; Roberts 1953 [unverified]); water exp(-0.03*(T - 15))
        (temperature-size rule; Forster, Hirst, Atkinson 2012, PNAS 109:19310 [unverified]); clamp 0.7..1.3
build: water: teeth if predator else tail; flyer: beak (+claws if predator); land predator: teeth + claws, hide;
       land herbivore >= 2 kg (HOOF_MIN_KG): hoof (+horns if unit("horns") < 0.5), hide; smaller: incisors, hide
dimorphism M/F mass: uniform in land 1.0..1.5 (Lindenfors, Gittleman, Jones 2007), air 0.9..1.3, water 0.8..1.0 [bounds unverified]
growth (von Bertalanffy): frac(t) = (1 - (1 - b^(1/3))*exp(-K t))^3; b = min(0.5, 0.097*M_g^0.92/M_g) (Blueweiss et al. 1978, Oecologia 37:257);
       K = mortality/1.5 (Beverton-Holt invariant, Jensen 1996); mortality = 4.899 * lifespan^-0.916 (Then et al. 2015, ICES J Mar Sci 72:82)
individual: sex 1:1; female = 2M/(1+d), male = female*d; kg = adult*growth_frac(age)*exp(cv*z - cv^2/2), cv = 3*0.041
natural weapon (geometric similarity, Schmidt-Nielsen 1984 ch. 2; strike speed size-independent, Hill 1950), r = mass/human anchor mass:
       template: teeth/incisors (knife, pierce), claws (knife, cut), beak (knife, pierce), horns (spear, pierce), hoof/tail (fist, blunt)
       mass = fist.mass*r; speed = fist.speed; contact = template.contact*r^(2/3); reach = fist.reach*r^(1/3)
hide: excess = r^(1/3) - 1; > 0 -> armour on all parts with absorb_j = leather.absorb_j*excess (cut 30, pierce 15, blunt 10)
~~~
Python builds animals but gives them no physiology; see [NEW] 8.9.

### 3.29 Strike wrapper (injury.strike_wound, fight_ports.strike_wound)
The body does not grade weapon hits itself: attack -> resolve_damage -> apply_damage of the combat kernel (p6-checks). The
wrapper adds: (a) wounds returned by the kernel are completed to the full Wound schema (treated 0, no tourniquet, not infected,
since_min = now, healed 0); (b) a Prone event when the target gained the Prone condition; (c) the striker's own hand bruise when
a bare fist hits a rigid armour layer (kernel striker_wound, part RightArm) is applied to the attacker; (d) defence disadvantage:
in melee the defender's dodge/parry check is rolled by the wrapper with the given disadvantage (key subkey(key,"def")) and compared
with the attack by the kernel's opposed() rule; against missiles each level of defence disadvantage becomes one level of attacker
advantage (owner fight.defense_dis_ranged_as_advantage = 1). Aid in a fight targets the wound with the highest bleed_ml_min and
takes one moment, not action_seconds(bandage | tourniquet) of the helper's hands (deviation, DECISIONS 42).

---------------------------------------------------------------------------------------------------------------------

## 4. Public API (what the rest of the world needs)

~~~rust
// generation
fn population_params(seed, key, food_months: Option<f64>, t_mean_c: Option<f64>) -> PopulationParams;
fn make_profile(seed, pid, age, sex, occupation, near_water: bool, pop: &PopulationParams, parents: &[PersonId]) -> BodyProfile;
fn new_body(profile: &BodyProfile, now: WorldTime, local_min, day_min) -> Body;       // needs start state + fresh acute state
fn fauna(seed, rows, gravity_g, t_mean_c, flyers) -> BTreeMap<SpeciesId, AnimalSpecies>;
fn animal_individual(species, seed, id, age_y, anchor_kg) -> AnimalBody;

// stepping (the single mutation entry point)
fn step(body: &mut Body, dt_s: f64, env: &BodyEnv, action: &BodyAction, rng: &Dice, out: &mut Vec<BodyEvent>);
fn step_daily(body: &mut Body, contacts_ill: &[IllnessId], rng, out);                  // exposure, healing boundaries, illness death

// inputs from other subsystems (commands)
fn eat(body, kcal, water_ml);  fn drink_water(body, ml, sea: bool);  fn drink_alcohol(body, ethanol_g, fed: bool);
fn take_dose(body, substance, mg);  fn give_antidote(body, substance) -> bool;
fn fall_asleep(body); fn wake(body, cause);  fn hear_sound(body, db, meaningful, ambient_db, rng) -> bool /*woke*/;
fn add_wound(body, Wound);  fn strike(...) -> StrikeResult /* wraps the combat kernel, normalises wounds */;
fn fall(body, height_m, surface, g, part: Option<Part>, rng) -> FallResult;
fn burn(body, flux_kw_m2, seconds, parts, side_share) -> BurnResult;  fn frostbite(body, air_c, wind_kmh, minutes, parts);
fn aid(patient, wound, kind: Press|Bandage|Tourniquet|LegsUp, helper_sheet, item, rng) -> AidResult;  fn release_tourniquet(body, part);
fn compress_chest(body, ventilation, seconds);
fn threat(body, kind: ThreatKind, facts, rng: Option<&Dice>) -> Option<FearResult>;
fn hold_in_water(holder, other, floats_n) -> HoldResult;  fn rescue(body, rng, out);

// read-outs (pure)
fn needs_view(body, now, local_min, day_min) -> NeedsView;       // levels 0..5, hunger/thirst per-mille, sleepy, asleep
fn capacities(body) -> Caps;  fn actor_sheet(body) -> ActorSheet;  fn body_view(body) -> BodyView;
fn speed_ms(body, mode: Walk|Run|Sprint, env: &MoveEnv) -> f64;  fn fall_chance(env, mode, agility) -> f64;
fn drag_plan(carriers, body_kg, gear_kg, env, dist_m) -> DragPlan;  fn carry_plan(body, load_kg, env, dist_m) -> CarryPlan;
fn action_seconds(action: ActionKind, body, arg) -> f64;  fn spend_actions(..);  fn order_moves(..);
fn speech_budget(body, seconds, action, volume) -> SpeechBudget;  fn max_volume(body) -> Option<Volume>;
fn own_signs(body) -> Vec<OwnSign>;  fn visible_signs(body, level: PerceptLevel) -> Vec<VisibleSign>;
fn wound_tier(body, part: Option<Part>) -> Option<WoundTier>;  fn pain_places(body) -> Vec<(Part, PainBand)>;
fn head_position(..) -> HeadPos;  fn buoyancy_n(..) -> f64;  fn swim_met(skill, mode) -> f64;
fn met_of(action) -> f64;  fn action_body(action, in_water, holding) -> BodyAction;       // 3.26 table
fn vision_cone(body) -> f64;  fn hr_bpm(body) -> f64;
fn threat_level(body, kind, facts) -> f64;  fn expected_strike_wounds(weapon, speed, target, armor) -> Vec<(f64, WoundSketch)>;
~~~
Events emitted: BodyEventKind (section 2), always with cause and absolute time. Death is emitted exactly once per body;
Drowned (cardiac arrest) precedes a possible Death(drowning) or a successful resuscitation.

---------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

- p6-checks (physics kernel): make_body age tables, capacities, vital_status, shock_class, blood_volume_l, hit_shares, bsa_m2,
  cold_state, wind_chill_c, save_poison / save_disease / save_fear / save_shock, skill check (surgery for bandaging), combat
  attack/resolve_damage/apply_damage and its tables (tolerances, bleed rates, clot taus, vessel chance, weapons, armour),
  ROUND_S, REF constants. Recommendation: move the purely physiological kernel pieces (Appendix A.1-A.4) INTO the body crate
  and let checks depend on body, not the other way round (Python had a "bridge" module only to break this cycle).
- Clock/planet (p3): world day length day_min, local time of day (circadian phase), gravity g (falls, animal mass).
- Weather/space/fire: BodyEnv (air_c, rh, wind, water depth/temperature/flow/waves, radiant flux, lux, surface, slope).
  Fire supplies flux for burns and heat_pain.
- Items: Clothing (clo, hand_clo, hold_kg, area, armour masses/densities, float aids), tools (surgery quality), food kcal/water,
  ethanol grams, substance registry.
- Life/ecology: ecology rows for fauna; polity food stock and mean temperature for population params; kinship (parents).
- Mind: consumes needs levels, pain, fear state, signs; supplies actions. Social supplies threat facts.
- RNG: one keyed, stateless dice source: roll(scope, key, sides). Scopes used: scene/body step ("water|id|t|mouth",
  "resuscitate|..", "fear:.."), "body_fall", "poison" (episode-stable scope: an episode outlives a scene, so its roll must not
  depend on scene scope), healing ("heal","inf",wound,day), illness (id, t). Keys must embed entity id + world time + purpose so
  results are independent of evaluation order and of step subdivision.
- Time base: integer world ticks; body formulas take dt in seconds (acute) and minutes (needs); see 8.1.
- Event log: all BodyEvents go to the world ledger with entity id; data gaps go to a diagnostics channel, never to agents.
- IDs: PersonId, WoundId (stable, derived from cause key), IllnessId, SubstanceId, SpeciesId.

---------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases worth porting

Structural invariants
1. Determinism and purity: same (state, dt, env, action, seed) -> identical state and events; inputs never mutated
   (test_scene_state.test_deterministic_and_pure).
2. Step-splitting invariance (closed forms): one step of T equals n steps of T/n for: blood loss and rbc loss (to 1e-9), core
   temperature / shiver reserve / sweat (to 1e-6 for 60 and 120 parts of 3600 s), arousal level, W' recovery (two rests equal one),
   cold_state.
3. S-process: s_at(wake anchor s0=0.2, t=100) = 0.2 at the anchor; after TAU_WAKE: 1 - 0.8/e; sleep from 0.6 after TAU_SLEEP: 0.6/e.
   asleep_at true at until-1, false at until. Quality q scales only sleep minutes; waking is unaffected.
4. Evening S after 16 h awake from s_norm, times exp(-480/252) equals s_norm (to 1e-12).
5. circadian_pm(17:00) = +120, (05:00) = -120, periodic in the day.
6. bmr(60,165,25,F) = 1345.25; bmr(80,180,30,M) = 1780.0; bmr(70,170,40,unknown) = 1484.5; Kleiber used only when Mifflin <= 0.
7. water_day = (2000, 2500, 2250); effort_kcal(35*60, 60) = 210; effort_kcal(-5, 60) = 0.
8. Sleep level thresholds: awake 20 h - 1 min -> 0, exactly 20 h -> 1; food levels at days 1/2/4/7/14 exactly, one minute before -> level-1.
9. Water level 5 coincides with death by thirst; with small TBW the 10 % threshold collapses to the lethal one.
10. tbw_l(70,175,30,M) = 2.447 - 0.09516*30 + 0.1074*175 + 0.3362*70.
11. Reserves: with insensible_ml given and pct >= 3 %, loss = insensible + min urine; at pct 0, loss = norm; in between linear in pct/3;
    sweat adds exactly its ml.
12. vt_frac(-1,0,1) = 0.50, 0.58, 0.80; fresh W' 15..25 kJ for 70 kg; VO2max 35..50 for a 30-y adult; vo2max(25) > vo2max(70).
13. Rohmert: hold_time(0.15) = inf, hold_time(>1) = 0, monotone decreasing; step_hold recovery below 0.15.
14. hand_loss_s(0 °C, water) = 600.0; air slower than water at the same temperature; 20 °C -> None; 700 s in 1 °C water ->
    hand_function < 0.2 and a HandsNumb event.
15. Immersion 1800 s at 5 °C (clo 0 and 1) equals cold_state(…, 0.5 h, in_water) to 1e-3; 3 h in 0 °C water -> Hypothermia event;
    rewarming by fire (25 °C, rh 0.5, 150 W/m2, clo 1) from 34 °C rises but never exceeds 37; met 8 at 35 °C makes sweat <= 2 l/h.
16. Cold shock: 2 °C water at 20 s -> gasp, speech_mult 0; at 200 s none; 28 °C none; on land none.
17. head_position: (0.15 m, 175 cm, LieDown, unconscious) Under; (0.05, same) Above; (1.0 m, Stand, conscious) Above; (3 m, Swim, skill 0)
    MouthIn; (3 m, Swim, skill 60) Above; unconscious swimmer Under unless buoyant.
18. apnea_s: rest 60.0; met 4 < 20; full cold shock 15.0; trained 1 -> 150; half shock = mean of base and cold value.
19. Drowning timeline (non-swimmer, deep water): aspirate at int(apnea)+1 s under water; Faint 60 s later; Drowned 120 s later; Death
    when under_s > 1500 (x3 in water < 6 °C); the death is reported exactly once.
20. resuscitate(40 min, 20 °C) -> dead; grade 4 never returned; poor% at 20 min is lower in 4 °C water than in 20 °C water.
21. Bleeding: leg cut severity 4 at 400 ml/min for 1 h -> Faint or Death; faint precedes death; legs_up delays the faint only;
    Shock event carries the new class; death cause BloodLoss iff blood_lost >= 0.5 V else Wound.
22. anemia_factor: rbc == lost -> 1.0; plasma restored (lost 0) -> 1 - rbc/V; rbc 1.0 & lost 0.4 -> (V-1)/(V-0.4); V - lost <= 0 -> 0.
23. restore_blood: 1 L lost, 48 h dry -> 0.0497870684 L (= e^-3) left; rbc decays ~56 days to 5 %.
24. Illness: stage at day 2 = Sick (incubation 2), day 9 of a 7-day course = Over; illness_days(0.0) = 7, (1.0) = 10.
25. Healing: legacy bruise/cut table == severity 1/2/3/4 days 7/10/21/56; wound_left counts down in world days.
26. Alcohol: balance multiplier is 1 up to 0.5 g/L; lethal BAC drives agility to 0; one lethal roll per episode regardless of step count.
27. tier_from: (0,0,0) None; severity 3 Heavy; lethality 1.0 Mortal; shock 4 Mortal; lethality 0.3 Heavy.
28. Wake-rule matrix per loc_cause (tests "wakes after / not before", shock 20 s, blood loss stays until blood is back).
29. Speech: zero budget with head under water / no breath / mouth busy; band edges from syllables; shout unavailable when Gasping.
30. Profile determinism: same (seed, pid) -> same profile; child of tall parents regresses with h2 0.8.

The Python test-suite could not be executed in this environment (no pytest installed; the repo .venv is a Windows venv), so
the pass/fail state of the 44 body test files is unknown; the list above is taken from reading the assertions.

---------------------------------------------------------------------------------------------------------------------

## 7. Known bugs / weak spots in Python and the Rust resolution

1. Two water models. Bodies without "reserves" use a time-anchored drink store with hour thresholds (12/24/36/48/72 h); bodies
   with reserves use % dehydration. Rust: reserves only.
2. Two wound schemas (legacy {kind: bruise|cut|sprain|fracture, since} and the full schema) with upgrade shims, "schema gap"
   handling for malformed dict wounds everywhere, and part = None. Rust: one typed Wound; malformed wounds are unrepresentable.
3. Scene vs. life split: acute state exists only inside a "scene"; between scenes nothing is simulated (immersion, thermal,
   bleeding stop; a drowned person's death can be lost: gap "death of the drowned was never reported"). Rust: one continuous body (8.1).
4. step_immersion iterates int(round(seconds)) one-second sub-steps: fractional seconds are dropped (0.4 s -> nothing, 2.5 s -> 2 s),
   and its event times use t_s + i + 1 while other peers use fractional crossing times. Rust: fixed 1 s acute tick or carry the remainder.
5. Unconsciousness has no event in some paths: hypothermia/heatstroke Faint events come from thermal chunk logic while the state flag
   is set later in advance (and Heatstroke emits Faint even if already unconscious); alcohol faint is emitted from the substance
   event list. Rust: a single set_unconscious(cause) that emits exactly one Faint.
6. hand_loss_s docstring says "linear in T between 10 and 15 °C" but the interpolation with a None endpoint returns a constant 1800 s
   for 10 < T < 15 and None from 15 °C. Also bare hands in still 10 °C AIR go fully numb in ~69 min (1800 * 2.3), which is too
   aggressive. Rust: keep the water curve; in air require wind chill or T <= 5 °C for hand loss [NEW], and document the 10-15 plateau.
7. BodyScene.fear_state values are calm|afraid|panic but signs also tests "frozen", which is never produced. Speech uses arousal in
   per-mille (> 600), the contract says -1000..1000, the state stores 0..1. Rust: one f64 0..1.
8. fat fraction: profile uses Deurenberg's child formula under 16; swim.fat_frac re-derives it with the adult formula and age
   floored at 15. Rust: always use the stored BodyProfile.fat_frac.
9. Infection never resolves: an infected wound stays infected until it heals at 0.3 speed; sepsis has a flat 5 %/day death roll
   forever; surgical care (treated = 2) can never be reached by any implemented action. Rust: [NEW] 8.5.
10. Immunity is never granted after recovery (profile.immunity is always empty; "no data source"). Rust: [NEW] 8.6.
11. Implemented but unwired: frost_wound (cold never produces frostbite), tool_cut, limb_risk, release_tourniquet, legs_up aid
    kind, arousal hearing/speech/vent_add, old_wounds (pure decoration), apnea_trained (never set), drowning grade 4.
    Rust: wire frostbite into the thermal step [NEW 8.4]; wire tourniquet release and limb loss; drop decorations or give them effect.
12. BAC unit sloppiness: Widmark's g/kg is read as g/L and called per-mille. Keep the numbers, name the field bac_g_l.
13. intox.trace re-integrates minute by minute from the first drink on every call (bac, hangover, episode: up to 2880 iterations
    several times per step). Rust: incremental state {gut pools, level, peak, zero_at, episode_start} advanced with dt.
14. vital_status thresholds (0.4 unconscious, 0.5 dead of blood volume) are acknowledged as diverging from ATLS; shock class 4
    starts at the same 40 %. Kept for fidelity; exposed as params.
15. Thermal: clothing wetness lowers insulation only via evaporation heat sink (the kernel's wet = 0.3*clo factor is deliberately
    never used); TISSUE_R is constant (no vasodilation/vasoconstriction); clothed evaporation uses an ad-hoc efficiency because
    clothing vapour permeability i_m is missing; warm branch is skipped entirely when rh is missing. Rust: BodyEnv from the weather
    subsystem always has rh; add i_m to the item schema [NEW 8.4].
16. cold_exposure_s accumulates but is never read. Drop.
17. "Data gap" plumbing (extra['body_gaps'], extra['peer_errors'], peer fallbacks, dynamic peer resolution by module name,
    try/except around every neighbour) exists because modules were developed in parallel. Rust: static calls, typed inputs; a
    small DataGap enum only where the environment genuinely lacks a value.
18. needs.view computes hunger per-mille with the world-day cap while BMR is per Earth day: on a planet with a very short day the
    "one day" store is tiny and people are permanently "hungry". Rust keeps the rule (people eat per their day) but floors the store
    capacity at 6 h of BMR [NEW].
19. Owner threat table (weapon_aimed, shout_at, attack_near, ally_down, allies_flee, cornered) raises OwnerDecisionMissing: it was never
    given numbers. Rust: fact-derived threat only, plus [NEW] defaults in 8.7.
20. Russian strings as keys (postures "стоя/лёжа", breath "ровное…", verbs, surfaces, event flags "обезвоживание 2", death "вода"/"голод")
    and syllable counting of Russian text. Rust: enums; speech budget is in syllables with no text handling.
21. profile rounding (cm, kg to 0.1; fitness 3 dp) and int-only needs fields are artefacts of JSON golden files. Rust: f64 state,
    no rounding inside the model (rounding only at presentation).
22. apply_eat resets spent_met to 0 and folds it into the anchor only implicitly (food_left subtracts spent_met before the reset) —
    correct but obscure; Rust integrates energy continuously in Reserves (8.2).

---------------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design

### 8.1 One continuous body, two cadences
~~~rust
pub struct Body { profile: BodyProfile, phys: PhysBody, needs: Needs, acute: BodyAcute }
impl Body { pub fn step(&mut self, dt_s, env, action, rng, out) }
~~~
No open_body/fold_back, no "scene". The world scheduler picks dt per body: Acute cadence (1 s sub-steps inside 3 s rounds) while
any of {in water, bleeding rate > 0, crush, W' < 1, fight, unconscious, |core - set| changing fast}; otherwise Calm cadence
(60 s..10 min) which is exact thanks to the closed forms (thermal, bleeding, arousal, W', S-process). All "anchor + lazy formula"
tricks of needs.py remain valid as the Calm implementation. [NEW] is_acute(&Body) -> bool predicate for the scheduler.

### 8.2 Unified energy and water ledger
Fold the short-term food anchor and spent_met into Reserves: gut_kcal (absorbing at a fixed rate into the balance) [NEW],
kcal balance integrated every step from BMR*dt + (met-1)*kg*dt, water deficit from norm/insensible/sweat/urine. Hunger level then
derives from "minutes of BMR owed" exactly as now. Sweat from the thermal step and alcohol diuresis flow in directly instead of
through an "intake" mailbox.

### 8.3 Typed capability pipeline
caps = base(age, fitness, profile) x wounds x shock x conditions x [hands, shiver, bac, arousal, drowsy, sleep, pain, anemia,
mods]. Compute once per step into a cached Caps + a Vec<CapCause> (for diagnostics), instead of rebuilding a kernel sheet by
mutating a PhysBody copy in several places (actor_sheet, body_view, contract_view, exertion.caps_of all re-derive it differently
in Python; e.g. locomotion ignores bac/arousal/sleep while skill checks include them). [NEW] single source of truth.

### 8.4 Thermal completeness [NEW]
- Frostbite inside the thermal step: when wind chill <= -28 °C and a part is exposed (clothing coverage per part from items),
  accumulate exposure minutes per part and create Frost wounds by the ECCC table (3.12).
- Clothing vapour permeability i_m per item -> proper clothed E_max = A*(p_sat(skin) - rh*p_sat(air)) / (1/(LR*h_c*f_cl) + CLO_R*clo/(LR*i_m));
  default i_m = 0.38 (typical ISO 9920 value) until the item catalog supplies it.
- Heat exhaustion stage (core >= 38.5): capability multipliers endurance 0.8, cognition 0.95 before heatstroke at 40.
- Vasomotor tissue resistance: TISSUE_R interpolated 0.03 (hot, vasodilated) .. 0.09 (cold) by core - set.
- Sunburn/radiant burns already handled by burn(); connect env.heat_w_m2 above the pain threshold to heat_pain.

### 8.5 Wound infection course [NEW]
Infected wound: each day roll recovery p = 0.15 (basic care) / 0.30 (good care) / 0.05 (none), x2 once cleaned (treated >= 1 after
infection). Surgical debridement action (surgery check) sets treated = 2, stops sepsis progression. Sepsis daily death 5 % stays
(owner value). Infection clears -> fever removed, healing speed back to 1.

### 8.6 Illness completeness [NEW]
- Immunity: on Recovered add the illness id to PhysBody.immunity for immunity_days from the illness table (None = lifelong).
- Illness table as data (assets/body/illnesses.ron): the Python table has one entry; ship it plus slots for world-defined ones
  (waterborne dysentery driven by dirty water intake -> diarrhea counts in Reserves; wound-independent fever).
- Contagion input: step_daily takes the list of ill contacts (from the society subsystem's co-presence).

### 8.7 Threat defaults [NEW]
Social threat kinds without fact-derived lethality get configurable intensities: attack_near 40, ally_down 50, allies_flee 45,
cornered 35, shout_at 15 (0..100 save_fear scale), scaled by distance by the caller. Marked as tunables.

### 8.8 Autonomy hooks for NPC utility [NEW]
fn urges(&Body) -> Urges { sleep, hunger, thirst, warmth, cool, pain_relief, breath, safety } each 0..1, derived from: sleepy_pm
(800..1200 -> 0..1), hunger/thirst per-mille and levels, cold_level/overheat, pain, W' frac, arousal. The mind/utility subsystem
consumes these; the body does not decide anything.

### 8.9 Animal physiology [NEW]
Give animals the same Body with allometric scaling instead of human tables: BMR = Kleiber 70*M^0.75 kcal/day; blood volume 70 ml/kg;
W'0 ~ mass; sprint from the ecology row speed; part layout {head, neck, chest, abdomen, 4 limbs} reused; water need scaled by
BMR ratio. Skip sleep-stage, speech, alcohol.

### 8.10 Growth and ageing [NEW]
PhysBody is a function of age; recompute medians on each birthday (or monthly) keeping the person's z-scores (height z, BMI z,
fitness noise) so children grow along their percentile. Pregnancy/lactation energy cost hooks (+300/+500 kcal/day) for the life
subsystem.

### 8.11 Data and parameters
- Embed as consts: age tables (A.1), MET table, part tables, all literature constants.
- Load from data files (RON/TOML) with embedded defaults: BodyParams (all "owner decisions" listed in this spec), illness table,
  substance registry, occupation MET table, surface tables (TERRAIN_ETA, COF, MU keyed by a shared Surface enum owned by the space
  subsystem).
- No source data files exist in Python for this subsystem: every table is inline in the modules cited per section.

---------------------------------------------------------------------------------------------------------------------

## Appendix A — physics kernel pieces the body depends on (from physics/checks; see p6-checks.md)

A.1 make_body(age, fitness): piecewise-linear age tables (age, value):
~~~
height_m   (0,.50)(1,.75)(2,.87)(3,.96)(5,1.10)(7,1.22)(10,1.38)(13,1.56)(16,1.68)(20,1.71)(60,1.70)(90,1.66)
mass_kg    (0,3.3)(.5,7.6)(1,9.6)(2,12.2)(3,14.3)(5,18.3)(7,23)(10,32)(13,46)(16,58)(20,65)(50,70)(90,62)
grip_kg    (0,.2)(1,1.5)(3,4)(5,7)(7,11)(10,18)(13,27)(16,35)(20,41)(35,42)(50,38)(60,34)(70,29)(80,23)(90,18)
sprint_m_s (0,0)(.7,.15)(1,.5)(2,1.5)(3,2.5)(5,3.8)(7,4.8)(10,5.8)(13,6.6)(16,7.2)(20,7.5)(30,7.3)(50,6)(70,3.8)(90,1.5)
reaction_ms(0,1500)(1,800)(3,620)(5,480)(7,400)(10,330)(13,280)(16,250)(20,240)(30,245)(50,270)(70,320)(90,420)
fine_motor (0,.01)(.5,.06)(1,.15)(2,.25)(3,.35)(5,.55)(7,.7)(10,.85)(14,.97)(20,1)(50,.97)(70,.85)(90,.6)
agility    (0,0)(1,.1)(2,.3)(3,.45)(5,.65)(7,.78)(10,.9)(14,1)(30,1)(60,.85)(75,.65)(90,.4)
endurance  (0,.05)(1,.15)(3,.3)(5,.45)(8,.65)(12,.85)(16,1)(30,1)(50,.85)(70,.6)(90,.35)
speech     (0,0)(1,.05)(2,.3)(3,.55)(5,.85)(7,.95)(10,1)(90,.95)
cognition  (0,.02)(1,.1)(3,.3)(5,.45)(7,.6)(10,.75)(14,.9)(20,1)(60,.95)(80,.8)(90,.7)
vision     (0,.03)(.5,.25)(1,.4)(3,.8)(6,1)(40,1)(60,.85)(80,.6)(90,.45)
hearing_db (0,30)(1,15)(5,5)(20,0)(50,10)(70,30)(90,50)
~~~
fitness in [-1,1] multiplies grip, sprint, endurance by (1 + 0.4*fitness). REF_GRIP_KG 41, REF_SPRINT 7.5, REF_REACTION_MS 240,
REF_AGE_Y 20. blood_volume_l = mass * interp[(0,85)(1,80)(5,75)(16,70)(90,65)] ml/kg / 1000.
hit_shares (% surface, rule of nines): head = interp[(0,19)(1,17)(5,13)(10,11)(15,9)(90,9)], neck 1, chest 18, abdomen 18, arms 9 each,
legs (100 - head - 1 - 36 - 18)/2 each.
shock_class(lost, body) by share of blood volume: < 0.05 -> 0; < 0.15 -> 1; < 0.30 -> 2; < 0.40 -> 3; else 4 (ATLS).

A.2 capacities: strength = grip/41; speed = sprint/7.5; reaction = 240/reaction_ms; agility, fine, endurance, speech, cognition,
vision as stored; hearing = clamp(1 - db/100). Wounds: per-part factor Π WOUND_FACTOR[sev] with (1.0, .97, .85, .55, .2, 0):
strength *= (la+ra)/2 * sqrt(chest*abdomen); fine *= max(la, ra); speed *= min(ll, rl); agility *= (ll+rl)/2; endurance *= chest*abdomen;
cognition, vision, hearing, reaction, speech *= head*neck. Shock factor by class (1.0, .98, .9, .65, .3) on strength, speed, agility,
reaction, endurance, cognition. Blinded -> vision 0. Exhausted(level): strength, speed, endurance *= max(0, 1 - 0.15*level).

A.3 vital_status: any wound severity >= 5 in head/neck/chest -> Dead; blood share >= 0.5 Dead; >= 0.4 Unconscious; >= 0.15 Shock;
any wound -> Wounded; else Ok.

A.4 cold_state(body, air_c, wind, clo, hours, wet, in_water, endurance, start_c, reserve, heat_loss): constants in 3.9.
~~~
h = 230 in water else max(3.1, 8.3*wind^0.6) + 4.7;  clo_eff = clo * (0.1 in water, 0.3 if wet, else 1)
r = (0.09 + 0.155*clo_eff + 1/h)/heat_loss;  tau = mass*3470*r/A;  steady = 1.3*58.2;  shiver = 2.2*58.2*endur;  full = 1.84e6*endur
energy = reserve*full;  if (core - air)/r > steady:
   if energy > 0 && shiver > 0 && core > 32:
       need = (core - air)/r - steady
       need <= shiver: hold = energy/need; used = min(t, hold); energy -= need*used (0 if exhausted); t -= used       // core held constant
       else: eq = air + (steady + shiver)*r; to_empty = energy/shiver; to_limit = tau*ln((core-eq)/(32-eq)) if eq < 32 else inf
             dt = min(t, to_empty, to_limit); core = eq + (core-eq)*exp(-dt/tau); energy -= shiver*dt; t -= dt
   if t > 0: core relaxes toward air + steady*r with tau
return core, reserve = energy/full
~~~
Note the units quirk: "need" and "shiver" are W/m2 while "energy" is J/m2, so hold = energy/need is seconds — consistent.
wind_chill_c(air, wind_kmh) = air if air > 10 or wind <= 4.8 else 13.12 + 0.6215*air - 11.37*v^0.16 + 0.3965*air*v^0.16.

A.5 combat tables used by injury/bleeding:
~~~
TOLERANCE_J        head 50, neck 20, chest 100, abdomen 60, arms 60, legs 120
BLUNT_TOLERANCE_J  head 120, neck 60, chest 250, abdomen 150, arms 200, legs 300
KIND_FACTOR        blunt 1.0, cut 0.5, pierce 0.35
SEVERITY_LIMITS    0.15, 0.4, 1.0, 2.0, 4.0
BLEED_ML_MIN       by severity 0, 0, 3, 15, 60, 800;  BLEED_KIND cut 1.0, pierce 0.7, blunt 0.15
BLUNT_SPLIT_SEVERITY head 3, others 4;  CLOT_TAU_S 1, 120, 300, 900, 1200, never;  BLUNT_TRANSFER 0.25 [unverified]
VESSEL_CHANCE      head .35, neck .30, chest .20, abdomen .12, arms .04, legs .06
fist: mass 2.5 kg, speed 8 m/s, contact 40 cm2, reach 0.7 m; knife contact 0.5; spear contact 1; leather absorb cut 30, pierce 15, blunt 10
~~~
A.6 saves:
~~~
save_poison(dose_mg, ld50_mg_kg): ratio = dose/(ld50*mass); survival% = 100*(1 - Φ(4*log10(ratio))) (probit, slope 4);
     >= 99.5 -> auto pass (effect Poisoned if ratio >= 0.1); <= 0.5 -> auto Lethal; else d100 roll-under survival%
save_disease(virulence): immune or virulence 0 -> none; target = 100*(1 - virulence)*(0.6 + 0.4*clamp(caps.endurance)); fail -> Ill, degree <= -2 -> Severe
save_fear(intensity): composure check with modifier -0.6*intensity + 20; fail -> Shaken, degree <= -2 -> Panic
save_shock: by shock class base 95/75/40/10 * (0.7 + 0.3*endurance); fail -> Faint (class < 3) or Collapse
d100 degrees: roll 100 (or 99 when target < 50) fumble -3; success if roll == 1 or roll <= target (crit +3 if <= target/10, great +2 if <= target/3, else +1);
     fail -2 if roll >= target + 40 else -1
~~~

## Appendix B — dropped Python parts
- contracts.owner registry / "owner decision missing" errors / proposed(): replaced by BodyParams defaults.
- Peer discovery (PEERS, importlib, fits(), FALLBACK/ADAPT), peer_errors/body_gaps string logs: integration scaffolding.
- open_body / fold_back / scene_body persistence dict / set_clock: replaced by the continuous Body.
- Legacy wound records and drink-anchor water model; schema_wounds/normalize/wound_errors validation of dict wounds.
- speech.syllables_of (Russian vowel counting via sim.names.decline), Russian word bands ("one word", "two-three words"),
  VOICE names as Russian words: language/prose concerns. The numeric budget is kept.
- wound_tier word output and body_words contract wording: kept only as the 3-level enum.
- fight_ports.py adapters (Gap exceptions, DURATION_VERBS mapping, env_advance sheet merging): glue to the Python fight module; the
  mechanics behind them (strike with defence disadvantage, fall, aid, drag, grip, durations, swim speed, head under water) are
  specified above as engine API.
- Sealed/HMAC-signed roll results (dice.sealed/verify): anti-tamper for LLM-driven callers; not needed.
- JSON-friendly rounding and int-only enforcement (_int type checks), sign words for the "talk" module.
