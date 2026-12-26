# S01 — Contracts: shared types, scales, ports, world config

Source analysed (read-only): `engine/sim/contracts/` (26 modules, ~5 900 lines of Python, 20 test files, 158 tests),
plus the two helpers it leans on for determinism: `engine/sim/core/hashing.py` and `engine/physics/checks/dice.py`
(cross-cutting, specified here only as far as contracts need them).

Status of this document: **final** for everything marked as derived from Python; items marked **[NEW]** are
inventions for the Rust rewrite and are proposals, not ports.

---

## 1. Purpose and scope

`sim/contracts` is the *vocabulary* of the world engine. It contains no simulation logic. It fixes:

1. **Records** exchanged between subsystems (planet, life, society, scene, knowledge, body, perception, fight,
   space, items, social groups, actions). All are immutable values with a lossless JSON form.
2. **Scales** (closed enumerations) shared by all subsystems: difficulties, outcome degrees, wound kinds, body
   parts, perception levels, place kinds, door states, item slots, etc.
3. **Ports** — the method signatures each subsystem must implement (planet/cosmos, life, society, scene,
   knowledge, act/judge, materials, building choice, wound tier, ...). In Python they are `typing.Protocol` classes
   plus a runtime conformance checker; in Rust they become traits.
4. **Validation** — every record checks types and value ranges on construction (TypeError vs ValueError).
5. **Consistency checks** across aggregates (`population_errors`: population sums settlement → province → country →
   planet; home setup checks; memory topic coverage).
6. **The owner registry** — a global key/value registry of "numbers that cannot be derived from physics"
   (214 keys across the engine, 153 with a proposed working value). In Rust this is reduced to one typed,
   immutable **`WorldConfig`** struct passed explicitly (see §3.14 and §8.1).
7. **Subsystem boundaries** (`zones.py`): which package owns which directory and which records it provides /
   receives. In Rust this is simply the crate dependency graph (§5).

What it simulates: nothing by itself — but it *defines the shape* of: actions and their adjudication
(request → verdict → outcome with degree of success), cost (time/energy/items/money), wounds, body state inputs,
environment at a point, perception channels and levels, places/links/doors/arenas, items and their location,
sides/groups/orders/captivity, fight state and fight-end reasons, scene timing and end rules, building/material
facts.

### Out of scope (dropped, see the `dropped` list in §9)
LLM roles, prompts, Russian prose lines, reply filters, model-call statuses, quota numbers, golden/approval
bureaucracy, the static AST scanner of owner keys, book canon (the "first life" heroine record).

---

## 2. Conventions used across the whole engine (decided here)

| Concept | Python (as found, inconsistent) | Rust rule [decided here] |
|---|---|---|
| Length | metres (`_m`), light-years (`_ly`) | `f64` metres; newtype `Metres` where ambiguity is possible |
| Time in scene | seconds (`_s`, float) | `f64` seconds |
| World clock | integer minutes (`minute`, `start_m`, `depart_min`); 1 year = `MINUTES = 525600` (`sim/core/timebase.py`) | `WorldMinute(i64)`; `MINUTES_PER_YEAR = 525_600` (365-day calendar year) |
| Cosmic time | "years of the world scale" (float); `UNIVERSE_AGE = 1e13` | `CosmicYear(f64)` |
| Energy | kcal in `Cost.effort` (int), J in `EffortState` | `effort_kcal: u32`; physiology in J |
| Mass | kg | kg |
| Money | integer units of the world currency | `i64` minor units, never float |
| Angles | **three conventions** (see §7 bug B1) | one newtype `Compass(f64)`: 0 = north (+y), 90 = east (+x), clockwise; conversion helpers to/from math angle |
| Coordinates in a place | x east, y north, metres, origin at place corner | same |
| Probabilities / shares | 0..1 float | `f64` in [0,1], validated |
| Missing value | `None` = "gap" (unknown), *never* replaced by a guessed number | `Option<T>`; a gap is reported, not defaulted |
| Zero vs gap | 0.0 means "measured, none"; None means "unknown" | keep the distinction strictly |

The "no guessed numbers" rule is the single strongest design principle of the Python engine: whenever an
input is missing, the function returns `None`/a gap marker and names the missing input in a `gaps`/`dropped`
list instead of substituting a number. Keep it: in Rust, functions return `Result<T, Gap>` or a value plus
`Vec<GapName>`.

---

## 3. Data model and algorithms

The section is organised by Python module. Each type is given as a Rust sketch; validation rules follow it.
Unless stated otherwise every record is `#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]`, immutable
(no setters; "change" = construct a new value), and validated by a fallible constructor `T::new(..) -> Result<T, ContractError>`
that is also run after deserialisation.

~~~rust
pub enum ContractError {
    Type  { field: &'static str, expected: &'static str, got: String },   // Python TypeError
    Value { field: &'static str, reason: String },                        // Python ValueError
}
~~~

### 3.1 Plain serialisation rules (records.py `Plain`, `_plain`, `_build`)

The JSON form ("plain") rules, which every record follows:

1. A record serialises to a JSON object with one key per field; nested records recursively; tuples and lists → arrays;
   dicts → objects.
2. **Sparse fields**: a class may declare `SPARSE = (names...)`. A sparse field whose value equals its default is
   **omitted** from the JSON. On parse a sparse field may be missing (→ default). Purpose: adding a field never
   changes fingerprints of old records. Rust: `#[serde(default, skip_serializing_if = "is_default")]`.
3. Non-sparse fields are **all required** on parse, even those with Python defaults (a field with a default but not
   in SPARSE is still written and still required). Unknown keys are rejected (`ValueError`).
   Rust: `#[serde(deny_unknown_fields)]`, no `default` on non-sparse fields.
4. `Optional[T]`: JSON `null` → None.
5. `Tuple[T, ...]` (variadic) → any-length array; fixed tuple `Tuple[A, B, C]` → array of exactly that length,
   otherwise `ValueError("wrong tuple length")`.
6. An integer JSON number in a `float` field is coerced to float (`1 → 1.0`). The reverse is not allowed.
7. `Any` fields pass through unchanged ("simple data", see 3.2).
8. Round trip invariant: `T::from_plain(json::parse(json::dump(x.to_plain()))) == x` for every valid x.

Special-cased forms:

* **`Cost.money`** — written only when non-zero (`_cost_short`); when parsing, a missing `money` becomes 0
  (`_cost_full`). This is applied to `Cost`, to `Verdict.cost` and to `Outcome.cost` and `Outcome.verdict.cost`.
  (Effectively the same as making money sparse — see §8.)
* **`Item`** does not use `Plain`: its JSON writes *all* fields (no sparseness) and rejects unknown keys.
* **`Wound`** keeps unknown keys in `extra` and flattens them back on output (open schema, see 3.8).

### 3.2 "Simple data" (actions._need_simple, world_acts.is_simple)

A value is simple JSON data iff it is: null, bool, int, **finite** float, string, a *list* of simple values, or a
dict with **string keys** and simple values. **Tuples are rejected** (they would become lists after JSON and break
equality). NaN/inf → ValueError. Rust: `serde_json::Value` restricted by a validator that rejects non-finite
numbers (serde_json already cannot hold NaN). Used for: `ActionRequest.args`, `CheckSpec.tool`, `Outcome.check`,
`Outcome.effects[*]`, `Outcome.event`, hook `event`, `EndRule.arg` (narrower: int or str only).

### 3.3 Actions: request, ruling, verdict, cost, outcome (actions.py)

This is the core "agent acts in the world" API. An external controller or an NPC brain produces an
`ActionRequest`; a judge made of *laws* returns `Ruling`s which fold into a `Verdict`; executing produces an `Outcome`.

~~~rust
/// Ordered easiest → hardest.
pub enum Difficulty { Routine, Easy, Average, Hard, VeryHard, Extreme }   // DIFFICULTIES
/// Degrees of a check result. Exactly these 7 values; there is no 0. -4 = impossible.
pub enum Degree { P3 = 3, P2 = 2, P1 = 1, M1 = -1, M2 = -2, M3 = -3, M4 = -4 }  // DEGREES

pub struct ActionRequest {
    pub actor: ActorId,            // non-empty
    pub verb: VerbKey,             // non-empty
    pub target: Option<String>,
    pub using: Vec<String>,        // item names/ids used
    pub args: SimpleValue,         // default null
    pub versus: Option<ActorId>,   // opposed check against
    pub key: String,               // idempotency key; "" = no replay protection
    pub forced: bool,              // SPARSE; involuntary move (panic, shock, swept): judge skips "will" laws
}
// No place and no time in the request: the world supplies them.

pub struct Cost {
    pub minutes: u32,              // int >= 0 (bool rejected, float rejected)
    pub effort_kcal: u32,          // "effort" in Python, kcal, int >= 0
    pub things: Vec<String>,       // consumed items, one entry per unit (repeat name = several)
    pub money: u64,                // int >= 0, omitted from JSON when 0
    pub seconds: f64,              // SPARSE; exact duration; 0.0 = only minutes known; finite, >= 0
}

pub struct CheckSpec {
    pub skill: SkillKey,           // non-empty
    pub difficulty: Difficulty,    // default Average
    pub modifier: i32,             // default 0
    pub advantage: u32,            // >= 0
    pub disadvantage: u32,         // >= 0
    pub tool: SimpleValue,         // default null
    pub versus_skill: Option<SkillKey>,  // opponent's skill for an opposed roll
}

pub struct Ruling {                // the answer of ONE law
    pub code: String,              // non-empty = refusal
    pub reason: String,
    pub shift: i32,                // difficulty steps (+ = harder)
    pub modifier: i32,
}
// invariant: code non-empty ⇒ shift == 0 && modifier == 0  ("a refusal carries no adjustments")
// refused() = !code.is_empty()

pub struct Verdict {
    pub ok: bool,
    pub code: String,              // refusal code
    pub law: String,               // name of the refusing law
    pub reason: String,
    pub cost: Option<Cost>,
    pub check: Option<CheckSpec>,
}
// invariants: ok ⇒ code == "";  !ok ⇒ code != "";  !ok ⇒ check == None

pub struct Outcome {
    pub done: bool,
    pub n: u64,                    // action serial number, 0 = not assigned
    pub verdict: Verdict,
    pub check: Option<SimpleMap>,  // physics roll result as-is (dict of simple data)
    pub degree: Option<Degree>,
    pub cost: Cost,                // ACTUAL cost (clock delta + minutes/effort/things/money named by handler and laws)
    pub effects: Vec<SimpleValue>, // see Effect (3.11)
    pub event: SimpleValue,
    pub seq: Option<u64>,          // ledger row number
}
// invariant: done ⇒ verdict.ok.   code()/reason() delegate to verdict.
~~~

**Algorithm — difficulty shift** (`CheckSpec.harder(steps)`):
`i = clamp(index(difficulty) + steps, 0, 5)`; returns a copy with `DIFFICULTIES[i]`, all other fields unchanged.
Examples (tests): from Average, +1 → Hard; −2 → Routine; −9 → Routine; +9 → Extreme.

**Algorithm — folding rulings into a verdict** (implemented in `sim/laws`/judge, contract semantics fixed here):
laws are evaluated in order; the first ruling with a non-empty code produces `Verdict{ok:false, code, law, reason}`
with no check; otherwise the check's difficulty is shifted by `Σ shift` (via `harder`, clamped) and
`modifier += Σ modifier`. When `request.forced` is true, laws of kind *will* are skipped.

**Port**:
~~~rust
pub trait ActPort {
    fn judge(&self, req: &ActionRequest) -> Verdict;      // MUST NOT change the world
    fn act(&mut self, req: &ActionRequest) -> Outcome;    // passes the same judge, writes exactly one ledger row
}
~~~

### 3.4 Planet / cosmos / life / society / scene / knowledge records (records.py)

~~~rust
pub struct PlanetRef { pub seed: u64, pub path: [i64; 5], pub planet_id: i64 }
// path = (supercluster, cluster, galaxy, star, planet); exactly 5 ints (bool rejected) else ValueError

pub struct PlanetConditions {            // summary of the ONE real planet model (no second model allowed)
    pub r#ref: PlanetRef,
    pub world_type: String,              // = Planet.card()["world_type"]
    pub star_class: String,
    pub star_mass_sun: f64, pub star_age_gyr: f64,
    pub gravity_g: f64, pub pressure_bar: f64, pub o2_bar: f64,
    pub t_surface_k: f64,
    pub sea_fraction: f64, pub land_fraction: f64, pub ice_fraction: f64,   // 0..1
    pub hydrothermal_vents: bool,        // [NEW] (DECISIONS.md 41) vents under a sea: (plate tectonics or volcanism >= High)
                                         // and the planet has a sea; caps the tech of aquatic species (s03 3.30, 8.10)
    pub solar_day_h: f64, pub year_days: f64,                               // year_days in Earth days
    pub has_life: bool, pub land_plants: bool,
    pub biosphere_from: Option<CosmicYear>,   // None if no life
    pub minds_from: Option<CosmicYear>,
    pub life_until: Option<CosmicYear>,
    pub fingerprint: String,
}

pub struct TrackRef { pub s0: i64, pub t0: f64, pub f: [f64; 3] }   // trajectory, same s0,t0,f as world snapshot
pub struct TubeQuery { pub seed: u64, pub track: TrackRef, pub t1: f64, pub t2: f64, pub radius_ly: f64 }
// invariant: t1 <= t2 and radius_ly > 0
pub struct TubeStar { pub at: f64, pub system: [i64; 4], pub gap_ly: f64 }  // gap_ly <= radius_ly

pub struct SpeciesProfile {
    pub species_id: String, pub is_human: bool, pub solo_mind: bool,
    pub name: String,
    pub habitat: Habitat,                // land | water | underground
    pub diet: String,                    // omnivore, herbivore, fungivore, filter, ... (society polity_base.DIETS)
    pub fire: bool,
    pub density: f64,
    pub communication: Communication,    // speech | song | sign | chemical | radio
    pub lifespan_y: f64, pub maturity_y: f64,
    pub o2_min_bar: f64, pub t_min_c: f64, pub t_max_c: f64, pub p_min_bar: f64, pub p_max_bar: f64,
    // [NEW] (DECISIONS.md 41) the body facts life and society need, copied from the species record (s03 3.30):
    pub mass_kg: f64,                    // typical adult body mass, finite and > 0
    pub sex_system: SexSystem,           // which body sexes the species has
    pub manipulator: f64,                // manipulator grade (grip, dexterity), 0..1   (s04b C.3.1 step 2)
    pub tech_cap: u8,                    // highest tech tier the body allows, 0..=16 (TECH_CAP_MAX)   (s04b C.3.1 step 2)
}
// every field is required and unknown keys are rejected (3.1 rule 3); society copies the fields it needs by name, there is no second key list

// [NEW] (DECISIONS.md 41) scale, wire keys = snake_case of the variant ("two", "hermaphrodite", ...). Sexes per system: s03 3.29.
// BodyDraft.sex stays the two-valued Sex; the species' own sexes fold onto it by index parity (even = female, odd = male).
pub enum SexSystem { Two, Hermaphrodite, Unisex, Three, Four, Sequential, Swarm, Colony }

pub struct Biosphere {
    pub r#ref: PlanetRef, pub epoch: i64, pub year: CosmicYear,
    pub species: Vec<SpeciesProfile>,
    pub shares: Vec<f64>,                // same order as species, sum = 1   [NEW: validate |Σ-1| < 1e-9, len equal]
    pub first_life: bool,                // default false (NOT sparse: always written) — see §8 (rename "genesis")
}
pub struct BodyFacts { pub species_id: String, pub is_human: bool, pub solo_mind: bool, pub imprint: f64, pub age_years: f64 }
pub struct BodyDraft { pub species_id: String, pub age_years: f64, pub span_years: f64, pub sex: Sex, pub stage: String, pub phase: i32 }
pub struct LifeConfig { pub human_share: f64 }   // REQUIRED, no default; 0 <= human_share <= 1

pub struct SpeciesCount { pub species_id: String, pub people: u64 }
pub struct Settlement {
    pub settlement_id: i64, pub name: String, pub tier: String,
    pub lat: f64, pub lon: f64, pub cell: i64,
    pub population: u64, pub urban: u64, pub rural: u64,
    pub species: Vec<SpeciesCount>,
    pub province_id: i64, pub country_id: Option<i64>, pub is_port: bool,
}
pub struct Province { pub province_id: i64, pub name: String, pub country_id: Option<i64>, pub population: u64, pub settlement_ids: Vec<i64> }
pub struct Country  { pub country_id: i64, pub name: String, pub capital_id: i64, pub population: u64, pub province_ids: Vec<i64> }
pub struct PoliticalMap {
    pub r#ref: PlanetRef, pub year: CosmicYear,
    pub tech: String,                    // tech stage name (society polity_base.TECHS)
    pub population: u64,
    pub civ_population: u64,             // planet population according to the civilisation model
    pub unclaimed_population: u64,       // people in provinces without a country
    pub by_species: Vec<SpeciesCount>,
    pub countries: Vec<Country>, pub provinces: Vec<Province>, pub settlements: Vec<Settlement>,
}
pub struct PlaceQuery { pub settlement_id: i64, pub roll: f64 }   // roll in [0,1) picks the spot deterministically
pub struct ScenePoint {
    pub r#ref: PlanetRef, pub year: CosmicYear, pub lat: f64, pub lon: f64, pub cell: i64,
    pub biome: String, pub elev_m: f64, pub t_mean_c: f64, pub is_land: bool,
    pub settlement_id: i64, pub settlement_name: String,
    pub province_id: i64, pub province_name: String,
    pub country_id: Option<i64>, pub country_name: Option<String>,
    pub local_people: u64, pub tech: String,
}
pub struct KnownPerson {
    pub person_id: String, pub name: String, pub relation: String, pub settlement_id: i64, pub city: String,
    // [NEW] (DECISIONS.md 52) both optional, default None, omitted when None
    pub sex: Option<Sex>,                // None = not given by the source
    pub occupation: Option<String>,      // s04b F.5; None = no occupation (a child, a grandparent) or not given by the source
}
/// Python: FirstHome (the heroine's starting household). Rust: generic starting household of ANY person.
pub struct HomeSetup {
    pub city_id: i64, pub city_kind: String, pub housing: String,
    pub occupation: String, pub workplace: String, pub address: String /*free text, not the Address of 3.11*/,
    pub currency: String,
    pub monthly_income: i64, pub monthly_rent: i64, pub savings: i64,
    pub people: Vec<KnownPerson>, pub belongings: Vec<String>,
    pub point: ScenePoint,
}
pub struct ContactRef { pub contact_id: String, pub name: String, pub species_id: String, pub age_years: f64, pub span_years: f64 }
pub struct SceneRequest {
    pub seed: u64, pub minute: WorldMinute, pub place_key: String,
    pub point: ScenePoint, pub body: BodyDraft,
    pub roster: Vec<SpeciesCount>, pub contacts: Vec<ContactRef>,
    pub spot: Option<(f64, f64)>,        // NOT sparse in Python (has default but is written); None = near centre
}
~~~

**Memory rows** (fed to the knowledge ledger):
~~~rust
pub enum MemorySource { Seen, Heard, Inferred, Guess, Lie }    // "shown" exists only for the reader, excluded
pub enum MemoryTopic  { Self_, People, Work, Home, Money, Things }
pub struct MemoryRow {
    pub actor: ActorId,
    pub fact_id: FactId,          // regex ^[a-z0-9_]+(?:[.:-][a-z0-9_]+)*$
    pub value: SimpleValue,
    pub t: f64,
    pub source: MemorySource,
    pub topic: Option<MemoryTopic>,   // "" in Python = none
    pub frm: Option<ActorId>,         // REQUIRED (non-empty) when source ∈ {Heard, Lie}
    pub confidence: f64,              // default 0.9   [NEW: validate 0..1]
    pub importance: f64,              // default 0.5   [NEW: validate 0..1]
}
~~~
Tests: `fact_id="Плохо"` (non-ASCII/uppercase) → error; `source="shown"` → error; `source=heard` without `frm` → error;
`topic="x"` → error. `MemoryRow("a","x.y",1,2.0,"heard",topic="people",frm="b")` is valid and, fed into
`Ledger.learn`, makes `can_assert("a","x.y",1,t=2.0).ok == true`.

**Scene-side records**:
~~~rust
pub enum ForcedCause { Panic, Shock, Pushed, Swept, Grabbed, Fell, Unconscious }   // FORCED_CAUSES
pub enum TieScale { Fear, Respect, Grudge, Debt }                                 // TIE_SCALES = person.ties.SCALES
pub struct BodySceneRef { pub actor: ActorId, pub t_s: f64 /*0*/, pub state: Option<BodySceneState> }
pub struct ForcedRecord { pub actor: ActorId, pub verb: String, pub cause: ForcedCause, pub until_s: Option<f64>, pub target: Option<String> }
pub struct TieRow {                       // directed relation a -> b
    pub a: ActorId, pub b: ActorId,
    pub close: i32, pub trust: i32, pub since: f64,           // always written
    pub fear: i32, pub respect: i32, pub grudge: i32, pub debt: i32,   // SPARSE (0 omitted)
}
~~~

### 3.5 Aggregate consistency checks (first_life.py)

**`population_errors(map) -> Vec<String>`** — empty iff the political map is consistent. Exact checks, in order:

1. Settlement ids unique and province ids unique, else "ids repeat".
2. For each settlement s: `population ≥ 0, urban ≥ 0, rural ≥ 0, urban + rural == population`.
3. For each s: `Σ s.species[*].people == s.population`.
4. For each s: its province exists, lists `s.settlement_id`, and `province.country_id == s.country_id`.
5. Multiset of all `province.settlement_ids` == set of settlement ids (every settlement in exactly one province).
6. For each province: `Σ population of its (existing) settlements == province.population`.
7. Multiset of all `country.province_ids` == ids of provinces with `country_id != None`.
8. For each country: `Σ population of its (existing) provinces == country.population`, and no listed province has
   a different `country_id`.
9. `Σ population of provinces with country_id None == unclaimed_population`.
10. `Σ country.population + unclaimed_population == map.population`.
11. `Σ settlement.population == map.population`.
12. `Σ by_species.people == map.population`.
13. Per-species totals across settlements (ignoring zero entries) == `by_species` (ignoring zero entries).
14. `map.population == map.civ_population`.

Tests break each level independently: population+1, civ_population+1, unclaimed=1, by_species replaced by a
foreign species, a settlement with urban+1, province population=1, country population=1 — each must yield ≥1 error.

**`home_setup_errors(spec, home, map)`** (Python `first_home_errors`, generalised: `spec` = species_id + tech):
home city exists, belongs to a country and has >0 people of the person's species; city_kind and housing non-empty;
occupation and workplace non-empty; `people` non-empty and at least one lives in the home city; every person's
settlement exists and its name equals `person.city`; belongings, address, currency non-empty;
`monthly_income > 0, monthly_rent ≥ 0, savings ≥ 0`; `point.settlement_id == city_id`, `point.is_land`,
`point.local_people > 0`; `map.tech == spec.tech == point.tech`.

**`memory_topic_errors(rows)`**: one error per `MemoryTopic` not present among rows' topics (a newly
spawned person's initial memory must cover all six topics).

### 3.6 Body: effort contract (body_effort.py)

~~~rust
pub enum Breath { Even, Quickened, Heavy, Gasping, None_ }   // talk test, Persinger 2004; Foster 2008
pub enum Volume { Whisper, Undertone, Normal, Loud, Shout }  // ordered quieter → louder (VOICE_DB keys)
pub enum SpeechBand { NoWord, OneWord, TwoThreeWords, ShortPhrase, Free }
pub enum SceneKind { Fight, Water, Chase, Daily }            // sets step length (timing.step_seconds)
pub enum MoveMode { Walk, Run, Sprint }
pub enum PostureRu { Standing, Sitting, Lying, InWater }      // see §7 B2: unify postures

/// body_view: engine-only numbers about one body; NEVER given to an agent controller as numbers.
pub struct BodyView {
    pub mass_kg: Option<f64>,      // None = physics median by age
    pub cm: Option<f64>,           // height, cm; None = median by age
    pub age: f64,                  // default 30.0
    pub sex: Option<Sex>,          // "" = unknown
    pub fitness: f64,              // -1..1, default 0
    pub breath: Option<Breath>,    // None = derived from effort
    pub w_bal: f64,                // W' share 0..1, default 1 (fresh)
    pub wounds: Vec<Wound>,
    pub blood_lost_l: f64,         // default 0
    pub bac_permille: f64,         // g/L, default 0
    pub pain: f64,                 // 0..100, default 0
    pub arousal: f64,              // -1000..1000 (permille), default 0
    pub core_c: f64,               // default 37.0
    pub shiver: u8,                // 0..3 none/light/strong/uncontrolled
    pub hand_c: Option<f64>,       // skin temp of hands
    pub hand_function: Option<f64>,// 0..1 grip & fine-motor multiplier from cold & shiver
    pub wet: bool, pub posture: PostureRu, pub head_under: bool,
    pub load_frac: f64,            // carried load / body mass, default 0
}
~~~
`view_get(view, key)`: value if present and not None, else the contract default above; an unknown key is a
hard error (typo guard). Rust: the struct itself makes typos impossible; defaults via `Default`.

~~~rust
pub struct EffortState {           // Skiba 2012 W'bal model
    pub w_bal_j: f64, pub w0_j: f64,
    pub vo2max: f64,               // ml/kg/min
    pub vt_frac: f64,              // ventilatory threshold as share of VO2max
    pub mass_kg: f64,
    pub met: f64,                  // MET of last step, default 1.0
    pub vo2: f64,                  // current O2 uptake ml/kg/min, default 3.5 (lags load)
}
// frac() = if w0_j <= 0 {0} else clamp(w_bal_j / w0_j, 0, 1)
pub struct GripState { pub left: f64 /*1.0 fresh .. 0 released*/, pub held_s: f64 }   // Rohmert 1960
pub struct SpeechBudget {
    pub syllables: u32, pub max_volume: Volume, pub db_at_1m: f64, pub reason_key: String,
    pub band: SpeechBand /*NoWord*/, pub phrase_syllables: u32, pub seconds: f64,
}
pub struct DragPlan {
    pub possible: bool, pub speed_ms: f64, pub seconds: Option<f64>, pub met: f64,
    pub redundant: Vec<usize>, pub need_n: f64, pub force_n: f64, pub frac_of_max: f64, pub reason: String,
}
~~~

### 3.7 Body and environment contract (body_env.py)

Inputs per scene step (all optional; **missing temperature/humidity/depth is never invented** — the dependent
sub-model is skipped and a gap name pushed to `extra.body_gaps`):

~~~rust
pub struct StepEnv {
    pub air_c: Option<f64>, pub water_c: Option<f64>,    // water_c required if in water
    pub wind_m_s: Option<f64>,                           // missing = calm
    pub rh: Option<f64>,                                 // 0..1; missing on land ⇒ no drying, no sweat, no warm core branch
    pub depth_m: Option<f64>,                            // 0 = no water at point; missing = unknown (needed in water for all postures but swim)
    pub wave_m: Option<f64>,                             // trough-to-crest
    pub flow_ms: Option<f64>,                            // missing = still water
    pub flow_deg: Option<Compass>,                       // where the water flows TO, compass
    pub heat_w_m2: Option<f64>,                          // absorbed radiant heat per m² body surface
    pub water_density: Option<f64>,                      // kg/m³ (fresh 1000, sea 1025)
    pub now_s: Option<f64>,
}
pub struct Clothing {                  // supplied by items, never invented by body
    pub clo: f64,                      // ISO 9920
    pub hand_clo: f64,                 // 0 = bare hands
    pub hold_kg: f64,                  // water held when soaked
    pub water_kg: f64, pub dry_kg: f64,
    pub armor: Vec<SubmergedMass>,     // {kg, density_kg_m3}
    pub floats: Vec<FloatAid>,         // {n: lift N, people: shared by}
    pub area_m2: Option<f64>,          // default from body and clo (ISO 9920 fcl)
    pub worn: bool,
}
pub struct StepAction {
    pub verb: String, pub met: f64 /*1 = rest*/, pub hold_frac: f64 /*0..1 of max grip*/,
    pub volume: f64 /*0..1, shouting costs breath*/,
    pub posture: Option<Posture>, pub swim_mode: Option<SwimMode>,
    pub out_of_water: bool, pub heat_w: f64,
}
pub enum Posture { Stand, Kneel, Sit, LieDown, LieUp, Swim }
pub enum HeadPos { Above, MouthIn, Under }
pub enum SwimMode { Tread, Swim, HoldOther }
pub enum BodyEnvEvent { Faint, Death, Drowned, Hypothermia, ReleasedGrip, Gasp, Woke, Aspirate, Heatstroke, ColdShock, HandsNumb, OutOfWater, Under, Surfaced }
// every event carries {kind, cause, at_s}
// Under / Surfaced come from the fight's body port (env_advance, 3.13; full rules s10 5.3 step 7; DECISIONS 38).
// Under: an unconscious body sank face down (a dive or a shove under is the fight's own move, not reported here).
// Surfaced: the head of a body with the status Under came up. The port MUST report it when such a body is out of the
// water: the fight's body_env step does not clear Under on land by itself.
pub enum Airway { Open /*default*/, Water /*status Under, in water*/, Compressed /*choked by a holder*/ }  // place_env.airway of env_advance (3.13; DECISIONS 38)
~~~

**BodySceneState** (Python `BodyScene`, fields fixed by `BODY_SCENE_FIELDS`):
`id, profile, body, skills, effort, grip, breath, held_s, met, core_c, reserve, wet, posture, in_water, head,
head_under, under_s, immersed_s, unconscious_s, aspirated, arrest, wounds, blood_lost_l, doses, bac, pain,
arousal, fear_state, sleep, cold_exposure_s, hand_exposure, shiver, load_frac, alive, cause, clothing, sweat_ml,
met_s, mods, t_s, extra`. (Concrete types are owned by the body subsystem spec.)

**Step order** of `advance(state, seconds, env, action, dice) -> (state, events)` — fixed peer order:
1 effort (exertion) → 2 hold (grip) → 3 thermal → 4 water (immersion) → 5 bleeding → 6 pharma → 7 arousal → 8 pain.
Python tries each peer's uniform function and falls back to an adapter, then a fallback step, logging
`extra.peer_errors`; Rust: one `trait BodyPeer { fn step(&mut BodySceneState, f64, &StepEnv, &StepAction, &mut Dice) -> Vec<BodyEvent> }` and a fixed array — no fallbacks.

**Sign keys** (what an observer's controller may receive instead of numbers):
own: `breath_heavy, out_of_breath, breath_held, cold, very_cold, shivering, hands_numb, wet, hot, overheated,
scorched, wound:<part>, bleeding, weak, dizzy, drunk, under_water, choking, coughing, panic, afraid, pain,
severe_pain, sleepy, cannot_speak, heart_pounding, trembling, nauseous`;
visible: `posture:<pose>, still, face_down_in_water, head_under, struggling_in_water, in_water, asleep,
breath_heavy, shivering, wet, limp, blood, blood_on:<part>, pale, coughing, sweating, clutching:<part>`.
Visible signs are gated by perception level `PERCEPT_LEVELS = {none:0, far:1, mid:2, near:3}`.
Rust: `enum OwnSign` / `enum VisibleSign` with `Wound(BodyPart)`, `Posture(Posture)`, `BloodOn(BodyPart)`,
`Clutching(BodyPart)` payload variants.

**Body API surface the contract fixes** (signatures, owned by the body subsystem): `step_thermal(state, s, env, clothing) -> (state, events, sweat_ml)`,
`cold_shock(state) -> {gasp, speech_mult 0..1, intensity 0..1}`, `hand_function(state) -> 0..1`,
`shiver_mults(state) -> {speech, hands}`, `dry_step(clothing, s, env)`, `sweat_rate_l_h(heat_w, rh, clo=0)`,
`head_position(depth_m, cm, posture, conscious, swim_skill, wave, flow, buoyant) -> HeadPos`,
`apnea_s(profile, met, cold_shock, trained)`, `step_immersion`, `resuscitate(under_s, water_c, dice, breath_limit_s, key) -> {alive, grade, mods}`,
`rescue`, `buoyancy_n(profile, gear_kg_wet, floats_n, lungs, water_density) -> Option<N>`, `floats(..) -> Option<bool>`,
`swim_speed_ms(skill, effort, flow_ms, toward_deg)`, `drift(flow, s) -> (dx,dy)`, `swim_met(skill, mode)`,
`hold_lift_n`, `gear_in_water_kg(items)`, `open_body(...)`, `body_view(state)`, `actor_sheet(state)`,
`fold_back(state, ...) -> {body, spent:{met_min, sweat_ml, blood_lost_ml}}`, `own_signs(state)`, `visible_signs(state, level)`.

Owner constants listed by body_env (values live in body modules; listed for config, §3.14):
hand-loss anchor points (10 °C → 30 min, 15 °C → no loss; Giesbrecht gives only ice water), `HAND_FLOOR 0.1`,
`SHIVER_SPEECH_LOSS 0.3`, `SHIVER_HAND_LOSS 0.5`, `EVAP_RH_FLOOR 0.1` (clothed only), `HYPO_COGNITION` linear from
35 °C to 28 °C down to 0.3, `MOUTH_IN_UNDER_PCT 50`, `LOC_AFTER_BREAK_S 60`, `ARREST_AFTER_LOC_S 120`,
`APNEA_TRAINED_S 150`, `TREAD_FREEBOARD 0.05..0.2 m by skill`, after-rescue cough/weakness mods, swim speed anchors
0..1.6 m/s, `HEAD_OUT_SHARE 0.5`, BAC reaction/thinking mods, arousal fine-motor mods (Siddle zones).

### 3.8 Body: harm contract (body_harm.py) and wound severity words (body_words.py)

~~~rust
pub enum BodyPart { Head, Neck, Chest, Abdomen, LeftArm, RightArm, LeftLeg, RightLeg }  // order = physics combat PARTS
pub const LIMBS: [BodyPart; 4] = [LeftArm, RightArm, LeftLeg, RightLeg];
pub enum WoundKind { Blunt, Cut, Pierce, Burn, Frost, Crush }
pub enum BodyFunction { ArmL, ArmR, LegL, LegR, ChestBreath, MouthSpeech, Eyes, Ears, Head }  // shares 0..1
pub enum AidKind { Press, Bandage, Tourniquet, LegsUp }
pub enum FearState { Steady, Shaken, Panic }
pub enum PainBand { None_, Mild, Moderate, Severe }   // 0..10 scale, cut points 5 and 7 (Serlin et al. 1995, Pain 61:277-284)
pub enum BodyEventKind { Faint, Death, LimbThreat, LimbLost, Healed, Infected, Fever, Sepsis, FellIll, Recovered,
    Vomit, Unconscious, Seizure, Hit, Miss, Prone, BurnShock, IllDeath, PoisonDeath, Panic, Shaken, Shock, Hangover }
// every body event has kind and either at_s (second within the step) or at_min (world minute)

pub struct Wound {
    pub id: String,                 // unique within a body (from a strike: prefix of the physics strike seal)
    pub part: Option<BodyPart>,     // None only for legacy records
    pub kind: WoundKind,
    pub severity: u8,               // 0..=5, same scale as physics combat SEVERITY_LIMITS
    pub bleed_ml_min: f64,          // current bleeding before clotting, >= 0 (dressing reduces)
    pub age_s: f64,                 // >= 0, drives clotting
    pub treated: Treatment,         // 0 none, 1 dressing, 2 surgical
    pub tourniquet_s: Option<f64>,  // ischaemia counter, >= 0
    pub infected: bool,
    pub since_min: f64,             // world minute received (finite)
    pub healed: f64,                // 0..1 healing progress (default 0)
    pub dirty_water: bool,          // Python: optional key kept in the extra map; infection risk multiplier
    pub extra: BTreeMap<String, SimpleValue>,   // open schema, kept round-trip
}
~~~
**`wound_errors(dict)`** (never panics, returns all violations): required keys `id, part, kind, severity,
bleed_ml_min, age_s, treated, tourniquet_s, infected, since_min`; id string; part None or in PARTS; kind in
WOUND_KINDS; severity int (not bool) in 0..5; bleed_ml_min, age_s, tourniquet_s (if not None) finite >= 0;
since_min finite; treated in {0,1,2}; healed (default 0) finite in [0,1]. Legacy records
`{kind: bruise|cut|sprain|fracture, since}` are upgraded by `body.injury.upgrade_old` (not specified here).

**Wound tier** — the single severity scale shared by "how bad am I" and "how bad does the enemy look":
~~~rust
pub enum WoundTier { Light, Heavy, Mortal }          // ordered; compare by index
pub const SEVERITY_MAX: u8 = 5;                      // physics combat SEVERITY_LIMITS has 5 thresholds
pub const SHOCK_MAX: u8 = 4;                         // ATLS haemorrhage classes 0..4 (physics/checks/body.shock_class)
pub const HEAVY_SEVERITY: u8 = 3;                    // physics names severity 3 "heavy wound"; leg/head sev>=3 knocks down
pub const HEAVY_LETHALITY: f64 = 0.15 / 0.5;         // = 0.3: ATLS class II (15 % blood) / DEATH_SHARE (0.5, body/bleeding)
pub const MORTAL_LETHALITY: f64 = 1.0;
pub const HEAVY_SHOCK: u8 = 2;                       // class II (>= 15 %)
pub const MORTAL_SHOCK: u8 = 4;                      // class IV (>= 40 %, = faint threshold FAINT_SHARE)

pub fn tier_from(severity: u8, lethality: f64, shock: u8) -> Result<Option<WoundTier>, ContractError> {
    // severity 0..=5, shock 0..=4, lethality in [0,1] else Value error (bool / float severity rejected)
    if lethality >= MORTAL_LETHALITY || shock >= MORTAL_SHOCK { return Ok(Some(Mortal)) }
    if severity >= HEAVY_SEVERITY || lethality >= HEAVY_LETHALITY || shock >= HEAVY_SHOCK { return Ok(Some(Heavy)) }
    if severity > 0 || lethality > 0.0 || shock > 0 { return Ok(Some(Light)) }
    Ok(None)
}
~~~
Port `wound_tier(body, part: Option<BodyPart>) -> Option<WoundTier>` reduces a body to:
severity = max severity of wounds on `part` (whole body if None); lethality = min(1, sum of `bleeding.wound_lethality(w, body)`)
over the same wounds; shock = `shock_class(blood_lost_l, body)` only when part is None, else 0.
Tests: (0,0,0)->None; (1,0)->Light; (2,0)->Light; (3,0)->Heavy; (1,0.3)->Heavy; (1,0.3-1e-9)->Light; (0,0,1)->Light;
(0,0,2)->Heavy; (5,1.0)->Mortal; (0,0,4)->Mortal; (5,0.99)->Heavy; out of range (-1,.),(6,.),(.,-0.1),(.,1.1),(.,.,5),
bool, 1.0 -> error.

### 3.9 Environment at a point (envlink.py)

~~~rust
pub enum Footing { Good, Poor, Ice, Cramped }                  // = physics checks core._env_mod footing
pub enum Surface { Dry, Mud, Snow, Ice, ShallowWater }
pub enum WadeLevel { Dry, Ankle, Knee, Waist, Chest, Swim }

/// Heights of body landmarks as a share of standing height.
/// Source: Drillis R., Contini R. (1966) Body segment parameters, NYU TR 1166.03 (used by Winter, Biomechanics of Human Movement).
pub const BODY_FRACTIONS: [(&str, f64); 5] = [("ankle",0.039),("knee",0.285),("hip",0.530),("chest",0.720),("shoulder",0.818)];

pub struct EnvPoint {             // engine-only numbers; agents receive words/keys, never these numbers
    pub air_c: f64, pub wind_ms: f64, pub wind_dir_deg: Compass /*FROM, compass*/,
    pub rain_mm: f64, pub snow_mm: f64, pub lux: f64, pub is_day: bool,
    pub water: Option<WaterAt>, pub ground: GroundAt,
    pub cover: Vec<CoverObj>, pub indoors: bool,
    pub heat_sources: Vec<HeatSource>,    // {kind, power_w, dist_m, heat_w, lux}
    pub gust_ms: f64, pub cloud: f64 /*0..1*/, pub fog: bool,
    pub humidity: Option<f64>, pub feels_like_c: Option<f64>, pub sun_elev_deg: Option<f64>,
    pub smoke: Option<SmokeAt>,
}
pub struct WaterAt {
    pub depth_m: f64, pub flow_ms: f64, pub flow_dir_deg: Option<Compass>,   // None with a flow = unknown, never assumed
    pub temp_c: Option<f64>, pub temp_gap: Option<String>,   // why temp_c is missing
    pub bottom: String, pub kind: String, pub wade: WadeLevel,
    pub lake_depth_m: Option<f64>,   // area-weighted mean lake depth > 0; None = unknown / not a lake (never guessed)
    pub temp_window_full: bool,      // weather history >= 3 tau of the water body
}
pub struct GroundAt { pub footing: Footing, pub slope_deg: f64, pub surface: Surface, pub snow_we_mm: f64 }
// check_env() = {lux, footing} — the only part physics checks understand

pub struct WeatherVaporRow { pub vapor_hpa: f64 }   // 0 <= vapor_hpa <= pressure_hpa of same hourly row; NOT relative humidity
pub trait ChannelGeometry { fn channel_geometry(&self, q_bankfull_m3s: f64) -> (f64 /*depth_m*/, f64 /*width_m*/); } // q >= 0, bankfull (not mean annual)
~~~

**Wade level** [NEW — the exact mapping lives in `sim/space/environment.py`, not in contracts; this rule is
consistent with the fractions above and with config `body.swim_depth_frac = 0.75`]: with h = standing height:
depth <= 0 -> Dry; < 0.285 h -> Ankle; < 0.530 h -> Knee; < 0.720 h -> Waist; < 0.75 h -> Chest; >= 0.75 h -> Swim.
(Verify against the space spec before freezing.)

Owner decision: `envlink.mud_rain_mm` (mm of rain within the soil-wetting window `MOIST_H` that turns earthen
ground into mud) — **no value**; it needs soil texture (clay/sand share, porosity, unsaturated K). Rust: `Option<f64>`
in config; when None, `Surface::Mud` is never produced from rain and a gap is logged.

**Unsourced physics numbers** catalogued by the contract (keep verbatim as defaults of the physics/fight config;
they are flagged "no source" in Python):

| where | name | value | meaning |
|---|---|---|---|
| combat | round_s | 3.0 | default round length, s |
| combat | TOLERANCE_J | head 50, neck 20, chest 100, abdomen 60, arms 60, legs 120 | tolerable impact energy per part, J |
| combat | BLEED_ML_MIN | (0, 0, 3, 15, 60, 800) by severity 0..5 | bleeding ml/min |
| combat | CLOT_TAU_S | (1, 120, 300, 900, 1200, None) by severity | clotting time constant, s (None = never clots) |
| combat | AIM_PENALTY | head -30, neck -40, chest -5, abdomen -10, arms -20, legs -15 | aimed strike penalty |
| combat | KIND_FACTOR | blunt 1.0, cut 0.5, pierce 0.35 | strike kind multiplier |
| combat | VESSEL_CHANCE | head .35, neck .30, chest .20, abdomen .12, arms .04, legs .06 | chance to hit a major vessel |
| saves | save_shock | (95, 75, 40, 10) | shock save targets by haemorrhage class |
| social | GROUND_KINDS | argument 30, benefit 35, pressure 25 | persuasion ground weights (+REPEAT_PENALTY, HOPELESS_MOD, FREE_ATTEMPTS) |
| saves | cold_state | SUSTAINED_FACTOR 1.3, MAX_METABOLIC_FACTOR 3.5, TISSUE_R 0.09 (CLO_R 0.155 is the clo definition) | cold model |
| body | shock_class | "<5 % -> class 0" | DISCREPANCY with ATLS (class I is up to 15 %, no class 0) — see §7 B6 |
| tides | moon radius | derived from mass and density (MOON_DENSITY per NASA/GRAIL) in the full build | albedo not derivable |

### 3.10 Perception contract (perception.py)

~~~rust
pub enum Channel { Sight, Hearing, Smell, Touch, Vibration }
pub enum SightLevel   { None_, Motion, Silhouette, Figure, Face, Detail }   // ordered; Detail = 5 mm detail, finer than Face
pub enum HearLevel    { None_, Noise, Voice, Words }
pub enum SmellLevel   { None_, Faint, Clear }
pub enum TouchLevel   { None_, Touch }
pub enum VibrationLevel { None_, Felt }
pub enum Medium { Air, Water, Ground }
pub enum LangLevel { Native, Fluent, Daily, Words }
pub enum Understand { Full, Gist, Words, Foreign, None_ }
pub enum BarrierWhere { BehindWall, AtDoor, ThroughRanks, BehindTrees, UnderWater }
pub enum BearingKey { Near, Ahead, Left, Right, Behind, AheadLeft, AheadRight, BehindLeft, BehindRight, Above, Below, Barrier(BarrierWhere) }
pub enum SourceKind { Person, Animal, Object, Event, Voice }
pub enum PerceptFlag { Moving, Threat, Addressed, Named, Familiar, New, Focus, Woke }

pub fn level_rank(ch: Channel, level) -> usize;          // index in the channel's ordered scale (0 = none); unknown = error
pub fn at_least(ch, level, need) -> bool { level_rank(ch, level) >= level_rank(ch, need) }

pub type Xy = (f64, f64);
/// mean smoke concentration g/m3 along the segment source->observer (sum over fires); 0 = none
pub type SmokeFn = dyn Fn(Xy, Xy) -> f64;
/// Specific extinction of smoke, m2/g: beta = k*C [1/m]. Mulholland G., Croarkin C. (2000) Fire Mater. 24:227. [unverified]
pub const SMOKE_EXTINCTION_M2_G: f64 = 8.7;
/// odour concentration at observer (same unit as threshold); None = gap
pub type SmellFn = dyn Fn(Xy, Xy) -> Option<f64>;
/// S = C / C_threshold for a human nose (dimensionless; smell present from S = 1; species acuity divides threshold)
pub type SmellStrengthFn = dyn Fn(Xy) -> Option<f64>;

pub struct PerceptionEnv {
    pub lux: f64,                         // default 500 lx at observer
    pub bg_sources: Vec<BgSound>,         // {kind, db} diffuse at listener | {kind, db_1m, pos} point
    pub medium: Medium,                   // default Air
    pub barriers: Option<Box<BarrierFn>>, // used if geometry has no barrier()
    pub sight_path_m: Option<f64>,        // free line-of-sight length (forest); None = unobstructed
    pub wind_ms: Option<f64>, pub wind_to_deg: Option<Angle>,   // TO where; Python: from +x CCW (see B1)
    pub rain_mm_h: Option<f64>, pub snow_mm_h: Option<f64>,      // snow in mm water-equivalent per hour
    pub smoke: Option<Box<SmokeFn>>,
}   // None = gap; 0.0 = measured nothing. PerceptionEnv(rain=0.0) != PerceptionEnv()

pub struct Barrier { pub sight_blocked: bool, pub sound_loss_db: f64, pub smell_blocked: bool, pub r#where: Option<BarrierWhere> }
pub trait Geometry {                   // all optional; default = open field
    fn dist(&self, a: Pos3, b: Pos3) -> f64 { /* euclidean */ }
    fn angle(&self, a: Pos3, b: Pos3) -> Angle;
    fn barrier(&self, a: Pos3, b: Pos3) -> Option<Barrier> { None }
    fn medium(&self, p: Pos3) -> Medium { Medium::Air }
}

pub struct Source {
    pub id: String, pub pos: Pos3, pub kind: SourceKind /*Person*/,
    pub size_m: f64,                      // critical size; default 1.7 (human height)
    pub sound: Option<SoundEmission>,     // {kind, db_1m}
    pub smell: Option<SmellEmission>,     // Strength{kind, Box<SmellStrengthFn>} | MixedIndoor{kind, range_m}
    pub light_cd: Option<f64>,            // luminous intensity, cd (torch, lamp)
    pub traits: BTreeMap<String, String>, pub posture: Option<Posture>, pub signs: Vec<VisibleSign>, pub gear: Vec<String>,
    pub moving: bool, pub medium: Medium, pub vibration_m: f64, pub threat_to: Vec<ActorId>,
}
pub struct Observer { pub id: String, pub pos: Pos3, pub facing: Angle, pub senses: Senses, pub medium: Medium }
pub struct Percept {
    pub src: String, pub channel: Channel, pub level: Level, pub bearing: BearingKey,
    pub what: Vec<String>,              // description keys for the level (no numbers)
    pub traits: Vec<(String, String)>,  // traits distinguishable at this level
    pub flags: Vec<PerceptFlag>,
    pub strength: f64,                  // internal margin (angular size in thresholds or SNR) — for attention only, never exported
    // SPARSE, internal like strength:
    pub dist_m: Option<f64>,            // metres to a source seen or touched; None = not known
    pub place: Option<PlaceId>,         // where the source is; None = not known
}
pub struct Utterance {
    pub speaker: ActorId, pub pos: Pos3,
    pub db_1m: f64,                     // level at 1 m by volume step (body speech VOICE_DB)
    pub t0: f64, pub t1: f64,           // seconds within the moment, default 0..1; overlap => mutual background noise
    pub text: String, pub lang: Option<LangId>, pub to: Vec<ActorId>, pub medium: Medium,
}

/// body inputs to senses_of(); absent key = gap (unknown), NOT zero
pub struct SensesBodyView {
    pub bac_pct: Option<f64>,          // PERCENT = permille / 10 (BAC_PERMILLE_PER_PERCENT = 10)
    pub pain: Option<f64>, pub arousal: Option<f64>,      // 0..1 (scene body scale)
    pub asleep: Option<bool>, pub sleep_depth: Option<f64>, pub age_years: Option<f64>,
    pub submerged: Option<bool>, pub water_in_ears: Option<bool>, pub shock: Option<bool>,
    pub fatigue: Option<f64>, pub stunned_db: Option<f64>,
    pub part_functions: Option<SensesPartFunctions>,      // eyes (both) | left_eye/right_eye (take best) | ears | head, 0..1
    pub blinded: Option<bool>,
    pub dark_adapt_min: Option<Option<f64>>,              // inner None = eye fully adapted
    pub lux_before: Option<f64>,
}
// SENSES_BODY_SCALES: bac [0,inf), pain [0,1], arousal [0,1], sleep_depth [0,1], age_years [0,inf), fatigue [0,1],
//                     stunned_db [0,inf), dark_adapt_min [0,inf), lux_before [0,inf)
~~~
Guard codes (an exported observation must not contain these): `world_id` (world ids leaked), `engine_number`,
`other_mind` (another agent's private state), `future`, `number_gap`, `text_unheard` (text of an utterance the
listener could not hear), `unknown_name` (a name the observer never learned), `lang_key`. In the Rust engine
these become **invariants of the observation API** (§4.3), checked in debug builds.

Social overlap (social.py): `HEAR_ALIASES = {"fragments": "voice"}`; `hear_level(x)` maps aliases, None stays None,
unknown -> error. `SPEECH_HEARD = Voice`: from this level language/accent are perceivable and a witness knows
something was said. Society's own sight steps `(silhouette, figure, detail, face)` order detail *below* face — the
opposite of perception's (see §7 B3).

### 3.11 Places, links, doors, graph, whereabouts, materials, buildings (space.py)

~~~rust
pub enum PlaceKind { Room, Hall, Stairs, Yard, Street, Shop, Cafe, Market, Station, Pier, Clinic, Work, Field, Water, Forest }
pub enum Light { Indoor, Outdoor, Window }
pub enum PlaceMedium { Land, Water, Underground }        // = scene terrain MEDIA
pub enum LinkKind { Door, Opening, Stairs, Street, Water, Window, Road }
pub enum DoorState { Open, Closed, Locked }
pub enum DoorKind { Door, Window, Gate }
pub enum FastenerKind { Nail, Screw, Spike, Peg, Strap }
pub enum DistBand { Close, TwoSteps, FewSteps, TenSteps, TwentySteps, Far }   // keys of space.view.dist_band (thresholds owned by space)

pub struct Place {
    pub id: PlaceId, pub kind: PlaceKind,
    pub key: String,                    // natural dotted key, unique in the graph (DECISIONS 61)
    pub name: Option<String>,           // SPARSE; display name only
    pub capacity: Option<u32>,          // = area / standing area per person (Fruin); None if no area
    pub light: Light, pub medium: PlaceMedium,
    pub cell: Option<(i32, i32)>,       // scene cell; None = outside the 410 x 410 m scene plot
    pub hide_spots: Option<u32>, pub cover: Option<f64 /*0..1*/>,
    // SPARSE:
    pub area_m2: Option<f64>, pub parent: Option<PlaceId>, pub address: Option<Address>, pub tags: Vec<String>,
    pub sky_light: Option<f64>,         // share of outdoor light under canopy 0..1; None = open
    pub biome: Option<String>,          // wild places only
    pub sight_path_m: Option<f64>,      // free ray length; None = no screen
}
pub struct Address { pub street: u32, pub house: u32, pub flat: Option<u32> }   // text form "s3.h17.f80"
// Test: Place{id:"forest:1", kind:Forest, key, name:None, capacity:None, light:Outdoor, medium:Land, cell:None,
//       hide_spots:None, cover:None, area_m2:250000.0} round-trips; kind "woods" rejected.
pub struct Link { pub a: PlaceId, pub b: PlaceId, pub kind: LinkKind, pub length_m: Option<f64>, pub door_id: Option<DoorId> /*SPARSE*/ }
// invariant: a != b (no loops). length None = not derivable (area/floors not set)

pub struct Door {
    pub id: DoorId, pub kind: DoorKind, pub state: DoorState,
    pub key_holders: Vec<ActorId>,      // who holds a key (verified against their items)
    pub see_through: bool,
    pub sound_loss_db: f64,             // attenuation when closed
    pub strength_n: Option<f64>,        // resistance to a blow, N; None = no inputs
    // SPARSE construction inputs (None = not known; when Some: finite and > 0):
    pub lockable: bool /*default true*/, pub bell: bool, pub peephole: bool,
    pub leaf_mat: Option<MaterialKey>,
    pub bar: Option<(MaterialKey, f64 /*b_m*/, f64 /*h_m*/, f64 /*span_m*/)>,
    pub fastener: Option<(FastenerKind, u32 /*n>=1*/, f64 /*D_m*/, f64 /*L_m*/)>,  // strap: D = sqrt(4A/pi)
    pub thickness_m: Option<f64>, pub wood_g: Option<f64>,
    pub screws: Option<(u32 /*n>=1*/, f64, f64)>,  // legacy; fastener wins when both set
    pub leaf_kg: Option<f64>, pub glass_m: Option<f64>,
}
// with_state(s) = same door, other state; all inputs kept.
// Tests: scalars 0.0, -0.01, NaN, inf, true, "0.04" -> error; 1e-6 ok.
//        screws (0,..), (-1,..), (1.0,..), (true,..), (2,0.0,..), (2,..,0.0), (2,..,inf), (2,0.004), list, () -> error.
//        Door with no inputs serialises to exactly {id, kind, state, key_holders, see_through, sound_loss_db, strength_n}.
~~~
Bar bending formula referenced by the contract: **F_break = 2 * MOR * b * h^2 / (3 * L)** [N; MOR in Pa; b, h, L in m;
h along the direction of the blow, L = span between supports].

~~~rust
pub struct PlaceGraph {
    pub seed: u64, pub settlement: String,
    pub places: Vec<Place>, pub links: Vec<Link>, pub doors: Vec<Door>,
    pub home: Option<PlaceId>, pub work: Option<PlaceId>,
}
// invariants (DECISIONS 61): place ids and keys unique; a parent is in the graph, its chain ends, and it is in the same
// building where both have an address. Room -> entry of its dwelling; entry of a flat -> stairs of its building.
// place(id), door(id): lookup or NotFound; with_door(d): replace the door with the same id (NotFound if absent)

pub struct Transit { pub frm: PlaceId, pub to: PlaceId, pub depart_min: WorldMinute, pub arrive_min: WorldMinute, pub mode: TravelMode /*Foot*/ }
pub struct Whereabout { pub person: ActorId, pub place: PlaceId /*origin when in transit*/, pub pos: Option<Xy>, pub transit: Option<Transit> }
~~~

**Materials**:
~~~rust
pub struct MaterialKey(String);   // regex [a-z][a-z0-9_]* (full match). "wood", "wood_oak", "log2" ok; "", "Wood", non-ASCII, "2wood", "_wood", "wood oak", "wood\n" bad
pub enum MaterialProp { Rho /*kg/m3*/, Lam /*W/(m K), wood: across grain*/, G /*relative density to water*/,
    Mor /*Pa bending strength*/, Moe /*Pa bending modulus*/, Shear /*Pa, wood: along grain*/, Tens /*Pa along*/,
    TensPerp /*Pa*/, Comp /*Pa along*/, CompPerp /*Pa*/, Char /*m/s charring, across grain*/ }   // extra props allowed, SI
pub enum SourceMark { Primary, Secondary, Ocr, PrimaryHtml, Computed }   // Python marks "[П]","[В]","[OCR]","[П-HTML]","[расч]"
pub enum PropValue { None_, Num(f64), Range(f64, f64) /*lo <= hi, kept as a pair, never the midpoint*/ }
pub struct MaterialCell { pub v: PropValue, pub src: String /*contains >= 1 SourceMark when v is not None*/ }
pub type MaterialTable = BTreeMap<MaterialKey, BTreeMap<String, MaterialCell>>;
pub trait Materials { fn prop(&self, mat: &MaterialKey, key: &str) -> PropValue; fn source(&self, mat: &MaterialKey, key: &str) -> String /*"" if absent*/; }
~~~
Data file: `engine/sim/space/data/materials.json` — **load** at world creation (it is a sourced table that grows);
embed a frozen copy with `include_str!` only for tests. The same material keys are used by fire fuel, building
layout, daylight and crafting (`sim/acts/data/craft/materials.json`) tables: one key = one substance everywhere.

**Charring rate** (White, pp. 4-351..4-352, via `devtools/reports/physics_laws/BUILT_MATERIALS_SOURCES_2026-11-30.md` §6:
thin 20 mm panel, rho 450, board lining 0.9 mm/min [primary]; Eurocode 5 as summarised by White, one-dimensional
beta0 softwood 0.65 mm/min [secondary; verify EN 1995-1-2 Table 3.1]):
~~~rust
pub const CHAR_BOARD_M: f64 = 0.020;                 // thickness <= this is a "board"
pub const CHAR_BOARD_M_S: f64 = 0.9e-3 / 60.0;       // 1.5e-5 m/s
pub const CHAR_THICK_M_S: f64 = 0.65e-3 / 60.0;      // ~1.0833e-5 m/s
pub fn char_rate_m_s(thickness_m: f64, mat: &MaterialKey, is_wood: bool) -> Option<f64> {
    if !(thickness_m.is_finite() && thickness_m > 0.0) || !is_wood { return None }   // caller logs gap "char_rate_m_s"
    Some(if thickness_m <= CHAR_BOARD_M { CHAR_BOARD_M_S } else { CHAR_THICK_M_S })
}
// burn-through time, s = thickness_m / rate.  The material property "char" does not depend on thickness; only this fn does.
~~~

**Building choice** (what a household builds, e.g. which door). Contract only; the algorithm is owned by space/built:
~~~rust
pub enum Market { None_, Weekly, Major }        // = settlement market in society polity_world
pub enum LifeSource { Source, Resident }        // service life from a source | from the resident's own horizon
pub struct BuiltEcon { pub income_h: Option<f64> /*currency per person-hour > 0*/, pub cash: Option<f64> /*>= 0*/, pub free_h: Option<f64> /*household free person-hours per world year*/ }
pub struct BuiltFacts {
    pub raw: BTreeMap<MaterialKey, bool>,            // raw material available on site
    pub tech: Vec<String>,                           // available tech nodes, sorted
    pub tools: Vec<(String /*thing kind*/, u8 /*hardness 0..3*/, String /*capability: saw, hew..*/)>,  // sorted
    pub market: Market,
    pub bodies: Vec<(f64 /*age y*/, String /*species*/, f64 /*kg*/, f64 /*m*/)>,   // residents, sorted
    pub econ: Option<BuiltEcon>,                     // None => "econ" in gaps
    pub slope_deg: Option<f64>,                      // 0..90
    pub climate: Climate,                            // t_mean_c, t_cold_c, precip_mm per year, biome; empty => gap
    pub gaps: Vec<String>,                           // sorted names of missing inputs (econ keys without "econ.")
    pub crafts: Vec<String>,                         // settlement crafts; empty + "crafts" in gaps => no settlement record
    pub prices: BTreeMap<Good, f64>,                 // grain, salt, cloth, iron, timber; relative (grain = 1) > 0
    pub price_unit: Option<f64>,                     // currency per relative price unit; None => bought options dropped
    pub hearth: Option<HearthKind>,                  // Hearth | Stove | Range; None = modern heating (a value, not a gap)
    pub year_s: Option<f64>,                         // planet year in s = year_days * 86400; None => yearly terms dropped
}
pub struct DoorSpec { leaf_mat, thickness_m, width_m, height_m, leaf_kg, wood_g, fastener, bar, glass_m: all Option<..> }
pub struct BuiltChoice {
    pub key: String,                 // "" = none
    pub life_y: (f64, f64),          // 0 <= lo <= hi; hi may be +inf (open); never divide by 0/inf, no midpoint with inf
    pub life_src: LifeSource, pub tie: bool,
    pub estimated: Vec<String>,      // works whose hours come from craft data [estimate], sorted
    pub front: Vec<String>,          // Pareto front keys, sorted
}
pub struct BuiltResult { pub spec: Option<PartSpec>, pub hours: (f64, f64) /*person-h per world year; hi may be inf*/,
                         pub dropped: Vec<(String, String)>, pub choice: BuiltChoice }
pub trait Built { fn choose(&self, kind: &str, facts: &BuiltFacts) -> BuiltResult; }   // pure: no dice, no seed, no state
pub type HoursWork = fn(size_si: f64, facts: &BuiltFacts) -> Option<(f64, f64)>;      // person-hours for the whole size; None = no source
~~~
**built_key(facts)**: canonical hashable key — dicts become sorted (key, value) sequences, recursively; tuples
recursively; scalars as-is; insertion order irrelevant; lists/sets forbidden. Rust: `BTreeMap` everywhere +
`derive(Hash, Eq)` with ordered-float wrappers, so the struct itself is the key. Test: two facts differing only in
dict insertion order have equal keys and hashes; changing any one field changes the key.

Result rules: no option passes => spec None, front empty, tie false. More than one left after Pareto without a
deciding need => spec None, tie true, front = them, ("built.choice", trade-off) in dropped. In both cases hours (0,0),
choice.key "", life_y (0,0), life_src Resident, estimated empty. Missing `cash, free_h, price_unit, income_h, year_s`
are named by exactly those names in `dropped`; a dropped bought option is also listed by its own key.

**World edits store** (`world_data["built"]`): `{doors: {door_id: DoorPatch}, builds: {address: BuildEdits}, items: {item_id: ItemGeometry}}`,
re-applied after graph extension on every graph build; a patch for a door/address not in the graph is kept and waits.
DoorPatch = any subset of the SPARSE Door fields; overlay = Door::from_plain(door.to_plain() merged with patch);
a key set to null removes that input (bar removed, glass knocked out). BuildEdits: dict merged key-wise into the
building layout dict (nested dicts walls, roof, area_m2, windows merged by key; other values replaced).
~~~rust
pub struct ItemGeometry { pub length_m: Option<f64>, pub width_m: Option<f64>, pub thickness_m: Option<f64>,
                          pub d_m: Option<f64> /*round items; then width/thickness None*/, pub mass_kg: f64 /*= Item.mass_kg*/,
                          pub mat: Option<MaterialKey> /*never guessed from the item's name*/ }
~~~

**Space owner values** (`space.OWNER`, all **unset** in Python; the Rust defaults are in s09 2.10, DECISIONS.md 22): layout areas (m2) for room, kitchen, hall, stairs,
yard, dorm_room, dorm_hall; rooms per flat/house (unset => 1); floors for town/big_city; hide_spots and cover per
place kind; public opening hours per kind (when not derivable from worker shifts); residents per flat (unset => 1),
flats per floor; transport kmh / capacity / interval_min / first_min / last_min / fare_permille (of income) per mode
(cart speed comes from the draught-animal traction formula, not from here).
Semantics: `owner(key, sub)` returns value or None; `pending(prefix)` lists keys whose value is None or {}.

### 3.12 Arena (scene plot geometry, arena.py)

~~~rust
pub enum ArenaPosture { Stand, Sit, Lie, Kneel, Swim, Under }
pub enum ZoneKind { Ford, Gate, House, Bank, Bridge, Wall, Hill, Field, Room }
pub type Rect = (f64, f64, f64, f64);   // (x0, y0, x1, y1) with x0 <= x1, y0 <= y1
pub struct Pos { pub x: f64, pub y: f64, pub facing_deg: Compass /*SPARSE 0*/, pub posture: ArenaPosture /*Stand*/, pub place: String /*""*/ }
pub struct Zone {
    pub id: String, pub kind: ZoneKind,
    pub rect: Option<Rect>, pub polygon: Vec<Xy>,   // need rect, or polygon with >= 3 points
    pub crossing_m: f64,                            // 0 => take the smaller side of the extent
    pub depth_m: f64,                               // water depth (0 on land)
    pub beyond: Option<Rect>,                       // the far bank, the yard behind the gate
}
pub struct Exit { pub id: String, pub x: f64, pub y: f64, pub to_place: String, pub open: bool /*true*/, pub kind: String /*"door"*/ }
pub struct Arena {
    pub place: String, pub bounds: Rect, pub origin: Xy /*(0,0)*/,
    pub actors: Vec<(ActorId, Pos)>,                // unique actor ids
    pub items: Vec<(ItemId, f64, f64)>,
    pub obstacles: Vec<Rect>, pub zones: Vec<Zone>, pub exits: Vec<Exit>,
}
// arena point (x, y) lies at scene metres (origin.0 + x, origin.1 + y). Arena is replaced, never mutated.
// pos(id), zone(id), exit(id): lookup or NotFound; has(id); ids()
~~~
Coordinate system: metres, x east, y north, origin at the place corner; **facing/bearing by compass** (0 = north,
90 = east, clockwise).

### 3.13 Fight contract (fight.py, stage.py fight-end part)

~~~rust
pub enum TargetKind { Enemy, AllyUp, AllyDown, Place, Item, Door, None_, Free, Person }   // union, see B2
pub enum RelSide { Front, Flank, Rear }                 // raw port may give FlankL/FlankR, normalised to Flank
/// Order of phases inside one fight moment. All moves see the state at the START of the moment.
pub const PHASES: [Phase; 11] = [Forced, Guard, Strike, Wounds, Shock, Drag, BodyEnv, Fear, Displace, Breach, Step];
pub const SWIM_SKILL_MAX: u8 = 100;                     // one swim scale for the whole engine (= physics SKILLS)
pub const RETREAT_MOVE: &str = "retreat";              // move away from a person (target kind Enemy)
// retreat step per moment: step_m = walk_speed_m_s * step_s, direction away from the target.
// distinct from "withdraw" (move TO a place, target kind Place).

pub struct Move { pub actor: ActorId, pub key: MoveKey, pub target: Option<String>, pub target_kind: TargetKind /*None_*/ }  // non-empty strings
pub struct ForcedMove { pub actor: ActorId, pub verb: String, pub cause: ForcedCause, pub until_s: Option<f64> /*None = until recomputed*/, pub target: Option<String> }
pub struct FightEvent {
    pub code: String, pub actor: Option<ActorId>, pub target: Option<String>, pub forced: bool,
    pub part_key: Option<String>, pub sound_kind: Option<String>, pub moment: u32,
    pub data: SimpleValue,       // engine-only numbers & check seals; the public projection drops data
}
pub struct StrikeGear { pub weapon: String /*"fist" for bare hand*/, pub item: Option<ItemId>, pub defense: Option<Defense /*Parry|Dodge*/>, pub defense_item: Option<ItemId> }
// FACT_GEAR_FIELDS order fixed: weapon, item, defense, defense_item. defense_item None on dodge or no defence.

pub struct FightState {          // typed version of the Python "Any" fields
    pub arena: FightArena,       // pos {id: [x,y]}, facing_deg {id: angle}, places {place: {pos, r_m, kind: ground|water|edge|door|gap|exit, beyond?, drop_m?, line?}}
    pub bodies: BTreeMap<ActorId, ActorSheet>,     // physics check sheet: id, body, conditions, wounds, blood_lost_l, skills, body-environment state (DECISIONS 38)
    pub info: BTreeMap<ActorId, CombatantInfo>,   // kind person|beast, width_m?, species?, natural weapons?, buoyancy_n?, hungry, eats [sapient | species..], species_card? {run, swim} (DECISIONS 42)
    pub sides: BTreeMap<ActorId, SideId>,
    pub gear: BTreeMap<ActorId, Gear>,            // hands [item|None..], worn [physics armour], carried [item..]
    pub items: BTreeMap<ItemId, FightItem>,       // kind weapon|shield|bandage|tourniquet|thing, weapon record?, mass_kg, width_m?, pos? (on ground)
    pub grabbed: BTreeMap<ActorId, Grab>,         // holder -> {target, what: body|item}
    pub covers: BTreeMap<ActorId, ActorId>,       // protected -> protector
    pub formations: BTreeMap<SideId, Formation>,
    pub zones: BTreeMap<ZoneId, ZoneHold>,        // {holder: side, places: [..]}
    pub env: FightEnv,                            // lux, footing, situation?, blow_db? (one melee blow at 1 m, dB; None = silent), ambient_db? (background, dB; None = the checks' quiet default) + body_env inputs, validated by FightState::check (DECISIONS 38)
    pub status: BTreeMap<ActorId, BTreeSet<Status>>,  // Fled, Captive, Surrendered, Panic, Out, Afloat, Under, Frozen, Holding, Drowned, Fainted, Grabbed, Dead
    pub forced: BTreeMap<ActorId, ForcedMove>,
    pub turns: BTreeMap<ActorId, TurnBudget>,     // start_turn budget {action, reaction, move_m}
    pub rear: BTreeMap<ActorId, RearInfo>,        // {of: neighbours, facing: {neighbour: angle at breach}}
    pub carried: Vec<(ActorId, ActorId)>,
    pub moment: u32, pub time_s: f64,
}

pub enum FightEndReason { Parted, Fled, Won, BothOut }
pub struct FightEnd {
    pub holder: Option<SideId>,  // None for Parted and BothOut
    pub reason: FightEndReason,  // Parted: alive and standing, fight stopped without flight or defeat (moved apart, lost each other)
                                 // Fled: a side fled (fled flag on its last fighters); holder = remaining side
                                 // Won: a side removed by force (dead, unconscious, carried off, drowned, captive, surrendered)
                                 // BothOut: both sides stopped in the same moment
    pub side_stopped: bool,      // always true; triggers scene end kind SideStopped
    pub losses: Losses,          // killed/wounded/drowned/fled/captive/by_side
    pub carried: Vec<(ActorId, ActorId)>,
}
// Separate outcome ZoneTaken {holder, reason:"zone_taken", zone, losses, carried} without side_stopped; zone_taken is NOT a FightEndReason.
// outcome() = None while the fight goes on.

pub struct Gap { pub what: String, pub why: String }   // "no port or data from which the number is derived" — a gap-registry entry, not a bug
~~~

**Fight ports** (installed by the integrator; a missing port turns into a `gap` event). Rust: one `trait FightPorts`
with these methods (signatures exact from `PORT_SIGNATURES`):
check(sheet, skill, source, key, difficulty=Average, tool, env, advantage, disadvantage, modifier) -> sealed check;
opposed(active, passive) -> {active_won, ..}; force_vs_force(a, b, source, key) -> {a_wins, force_a_n, force_b_n};
save_shock(sheet, source, key) -> effect none|holds|faint|collapse|dead; subkey(parts..) -> key;
capacities(sheet) -> {reaction, strength, ..}; vital_status(sheet) -> ok|wounded|shock|unconscious|dead;
passive_attention(observer, signal{distance_m, size_m, occluded, source_db?, ambient_db?}, env) -> {possible, score}; effective_force_n(sheet) -> N;
start_turn(sheet, round_s) -> {action, reaction, move_m}; spend(turn, what, amount=1); stand_up(sheet, turn, round_s)
(costs half the movement budget); add_condition(sheet, name, until_s, level=1); remove_condition(sheet, name);
WEAPONS table ("fist" gives arm reach); strike_wound(attacker, defender, weapon, source, key, defense, anticipated,
advantage, disadvantage, defense_disadvantage, armor, env, distance_m) -> {hit, part, wound, sheet, attack, defense,
striker_wound (hand bruise), striker_sheet}; aid(helper, patient, bandage|tourniquet, source, key) ->
{done, sheet, reason?, degree?: the rolled degree of the helper's check, None without one; the sheet is taken after a failed aid too (DECISIONS 42)};
fall_wound(sheet, height_m, surface, source, key); step_seconds(kind) (fight = physics round_s);
duration_s(duration_key, sheet); drag_plan(carriers, load{mass_kg, buoyancy_n, medium}, env) -> {speed_m_s (0 = cannot), force_n, need_n};
hold(sheet, what{kind, mass_kg}) -> {grip_n}; env_advance(sheet, place_env{body_env, statuses, posture, airway}, seconds, source, key, effort) -> {sheet, events};
water_at(env, pos) -> {depth_m (0 = dry), flow_m_s:[vx,vy], undirected_ms? (speed of a current of unknown direction)} | None (the map
has no answer: depth and flow of env's body environment hold, land if that has no depth; s10 5.2); swim_speed_m_s(sheet, water) (still water, skill 0..100);
head_under(sheet, water, posture); move_speed_m_s(sheet, walk|run|sprint) (0 if grabbed or incapable; step = m/s * step_s);
rel_angle(arena, observer, other) -> RelRaw; distance(arena, a, b); push_chain(formation, actor) -> rank behind;
morale(state, actor, events, source, key) -> {effect steady|shaken|panic, until_s?}; species_can(card, action, age) -> (bool, reason);
natural_weapons(info, sheet) -> [weapon records with skill, mass_kg, speed_m_s, contact_cm2, reach_m (the maximum range of a
missile weapon), range_m? (None = melee), kind]; empty when one of them has no record, which the caller reports as a gap.

### 3.14 Sides, groups, orders, captivity (social.py)

~~~rust
pub enum SignKind { Dress, Mark, Banner, Weapon, Speech, Hair }
pub enum SideRelationKind { Enemy, Ally, Neutral }
pub enum OrderTarget { Person, Unit, All, Side }
pub enum LeaderState { Present, Absent, Fallen, Fled }
pub enum CaptiveState { Asked /*begged mercy, not accepted*/, Held, Free }

pub struct SideSign { pub key: String /*non-empty*/, pub kind: SignKind, pub size_m: f64 /*>= 0; size to make out; 0 for speech*/ }
pub struct SideSpec { pub id: SideId, pub task_key: String, pub signs: Vec<SideSign> /*unique keys*/ }
// Python also has task_words (prose for the order line) — dropped; task_key is the mechanic.
pub struct SideRelation { pub a: SideId, pub b: SideId, pub kind: SideRelationKind }   // symmetric; a != b
pub struct UnitSpec { pub id: String, pub members: Vec<ActorId>, pub leader: Option<ActorId> /*must be a member*/ }
pub struct GroupSpec {
    pub id: GroupId, pub side: SideId,
    pub members: Vec<ActorId>,          // unique
    pub leader: Option<ActorId>,        // member
    pub deputy_chain: Vec<ActorId>,     // succession order if the leader drops out; all members
    pub units: Vec<UnitSpec>,           // unit members ⊆ group members; a person in at most one unit
    pub since_days: u32,                // days together
    pub fights: u32,                    // skirmishes survived together
}
pub struct Order {
    pub id: String, pub by: ActorId,
    pub to_kind: OrderTarget, pub to: String,   // "" only allowed for All
    pub what: ActionKey,                        // non-empty
    pub until: WorldMinute,                     // 0 = until cancelled
}
// An order is information delivered to the recipient, NOT a command to the engine: the recipient's own
// decision model (utility AI or external controller) decides whether to obey.
pub struct CaptiveStatus {
    pub actor: ActorId, pub captor: ActorId, pub side: SideId, pub since_m: WorldMinute,
    pub state: CaptiveState /*Held*/, pub disarmed: bool, pub bound: bool,
    pub guarded_by: Vec<ActorId>, pub ended_by: String /*SPARSE*/,
}
~~~
Leader succession [derived from field semantics]: when the leader's state becomes Fallen/Fled/Absent, command passes
to the first member of `deputy_chain` who is present and capable.

### 3.15 Items (items.py)

~~~rust
pub enum PersonSlot { Hand, Belt, Sheath, Bag, Worn, Back }
pub enum PlaceSlot  { Place, Transport }
pub enum ItemState  { Whole, Broken, Wet, Loaded, Lit }
/// size by largest dimension: Tiny < 5 cm (coin, key), Small < 30 cm (knife, book), Medium < 1 m (sword, shield),
/// Large < 2 m (spear, oar), Huge >= 2 m (boat, log). Bounds drive only visibility and where it can be carried.
pub enum ItemSize   { Tiny, Small, Medium, Large, Huge }
pub enum ItemKind   { Weapon, Armor, Shield, Light, Rope, Float, Clothing, Text, Tool, Food, Container, Money, Misc }

pub enum ItemAt {
    Person { slot: PersonSlot, holder: ActorId },
    Place  { slot: PlaceSlot, holder: String, pos: Option<Xy> },   // pos only for place slots
}
pub struct Item {
    pub id: ItemId /*non-empty*/, pub kind: ItemKind,
    pub mass_kg: f64,              // finite > 0
    pub size: ItemSize,
    pub owner: Option<ActorId>,    // "" = nobody's
    pub at: ItemAt,
    pub state: ItemState /*Whole*/,
    pub spec: String,              // catalogue key (gear CATALOG, physics WEAPONS/ARMOR, or a counted "things" name)
    pub text: Option<String>, pub lang: Option<LangId>,   // inscription (note, sign, book)
    pub buoyancy_n: Option<f64>,   // net lift in water, N (finite, may be negative)
    pub clo: Option<f64>,          // insulation, clo (ISO 9920), >= 0
    pub soak: Option<f64>,         // kg water held when soaked, >= 0
    pub grips: u8,                 // hands needed 0..=2, default 1
    pub hidden: bool,
}
// moved(at) = same item at a new place
~~~
**Location string grammar** (kept as the stable serialised form of `ItemAt`):
`at := slot ":" holder [ "@" x "," y ]`; slot in PERSON_SLOTS ∪ PLACE_SLOTS; holder non-empty; `@x,y` only for
place slots; x, y parse as floats. `parse_at("hand:p1") = (hand, "p1", None)`; `parse_at("place:kitchen@1.5,2") =
(place, "kitchen", (1.5, 2.0))`. `at_of(slot, holder, pos)` formats with C `%g` (shortest of %e/%f with 6
significant digits; `(1, 2) -> "@1,2"`) and re-parses as a check. Rust: implement `Display/FromStr` for ItemAt;
to stay byte-compatible use a %g-equivalent formatter (6 significant digits, strip trailing zeros).

### 3.16 Scenes: spec, intents, moments, end rules, action-menu ranking (stage.py, mechanics only)

A *scene* is a bounded stretch of fine-grained simulation (seconds-to-minutes steps called **moments**) at one place
with a cast; outside scenes the world runs at coarse (minute/day) resolution.

~~~rust
pub enum CastTier { Lead, Second, Background, Crowd }    // simulation priority / level of detail
pub enum EndKind { Time, Event, Left, Moments, Idle, ObjectiveDone, SideStopped, GateDefer, GateStop,
                   Parted, Fled, Won, BothOut }
// ObjectiveDone / SideStopped come from scene state (fight outcome, objective.taken_by);
// Parted/Fled/Won/BothOut are fight end reasons (SideStopped fires on each of them);
// GateDefer/GateStop: Python LLM gate — DROP in Rust (see §9).
pub struct CastRole {
    pub actor: ActorId, pub tier: CastTier,
    pub side: Option<SideId>, pub group: Option<GroupId>,     // SPARSE
    pub at_m: Option<Xy>,                                    // explicit start point; None = auto placement
    pub face_deg: Option<Compass>,                           // None = auto
}
pub struct EndRule { pub kind: EndKind, pub arg: Option<IntOrStr> /*minute, event code, actor, count*/, pub min_moments: u32 /*SPARSE; rule inactive before*/ }
pub struct SceneSpec {
    pub key: String, pub kind: SceneKind /*Python: free string; empty/legacy = Daily*/, pub place_key: String,
    pub start_m: WorldMinute /*>= 0*/, pub step_min: u32 /*>= 1*/,
    pub step_s: Option<f64>,       // moment length in seconds (timing.step_seconds); None = step_min minutes; > 0
    pub cast: Vec<CastRole>,       // unique actors
    pub ends: Vec<EndRule>,
    pub max_moments: u32,          // >= 1
    pub beats: Vec<String>,        // scheduled scene events (keys)
}
/// An agent's chosen move for one moment (Python Intent minus prose fields).
pub struct Intent {
    pub actor: ActorId, pub verb: VerbKey, pub target: Option<String>, pub using: Option<String>,
    pub say: Option<String>,         // utterance payload (opaque to the engine except length/lang/volume)
    pub to: Option<Addressee>,       // person id or group: All | Own | Unit | Others (Python GROUP_TO)
    pub reply_to: u32,               // 0 = none
    pub volume: Option<Volume>, pub gesture: Option<String>, pub lang: Option<LangId>, pub about: Option<TopicKey>,
    pub speak: Option<f64>,          // desire to speak 0..1 (ordinal)
    pub source: IntentSource,        // Controller | Npc | Forced | Safe   (Python model|decision|voice|forced|safe)
    pub left: Option<String>,        // remainder of the move not executed this moment
    pub toward: Option<PlaceRef>,    // where
    pub manner: Option<Manner>,      // Quiet | Loud | Fast | Slow | Careful | Hard | Covert
}
pub struct Moment {
    pub scene: String, pub i: u32, pub minute: WorldMinute,
    pub intents: Vec<Intent>, pub outcomes: Vec<Outcome>,
    pub forced: Vec<ForcedRecord>,
    pub seen_outcomes: Option<BTreeMap<ActorId, Vec<Outcome>>>,   // per-viewer outcomes when they differ
}
pub struct SceneLog { pub spec: SceneSpec, pub moments: Vec<Moment>, pub end_reason: EndReasonOrFault, pub fingerprint: String, pub fight_reason: Option<FightEndReason> }
~~~

**Action menu ranking** (Python `move_rank` — the order in which available moves are offered / considered; used by NPC
utility selection to break ties and by the controller API to sort the menu):

Move classes: `Urgent, Retreat, Action, Speech, Signs, Other, Leave, Daily`.
Class of a move: Urgent if `urgent` (stops bleeding now — "press wound" with a bleeding wound; "take in hands" a
weapon when an enemy is near and hands are empty; decided by the world), else by fight-move key, else by verb,
else Other.

| fight-move key | class |
|---|---|
| approach, strike, shove, press, hold, cover, withdraw, surrender, stand, grab, wrest, keep, swim, float, dive, bandage, tourniquet | Action |
| signal | Signs |
| retreat (RETREAT_MOVE) | Retreat |
| flee, step, breach | Leave |

| verb (semantic slug) | class |
|---|---|
| take_in_hands, stow, approach | Action |
| speak | Speech |
| gesture | Signs |
| go, open_door | Leave |
| eat, drink, cook, wash, rest | Daily |

Order per scene kind (rank = index):
* fight, water, chase: `Urgent, Retreat, Action, Speech, Signs, Leave, Daily, Other`
* daily (and unknown kinds): `Urgent, Speech, Daily, Action, Other, Signs, Retreat, Leave`

Retreat is always available in fight menus and, being second, is never truncated by the menu-length cap (`CAN_MAX`,
owned by the scene subsystem).

### 3.17 World actions: effects, catalogue fields, handlers (world_acts.py)

~~~rust
pub struct Effect { pub who: ActorId /*or the controlled agent*/, pub what: EffectWhat, pub key: String, pub delta: SimpleValue }
pub enum EffectWhat {
    Need, Mood, Money, Thing, Tie, Skill,          // person state (people_state.WHAT)
    Time,        // key "seconds"
    Place,       // key place id; delta {from, to}
    Transit,     // key destination; delta Transit
    Posture,     // key "posture"
    Door,        // key door id; delta {state}
    Item,        // key item id; delta {at} or state
    Wound,       // key wound id; delta wound dict
    Aid,         // key wound id; delta {kind, degree}: the degree of the helper's check, success without one (DECISIONS 42)
    Grab,        // key target id; delta bool
    Hidden,      // key observer id or "*"; delta bool
    Lie,         // key listener id; delta believed bool
    Intox,       // key "ethanol_g"
    Signal,      // key sign kind; delta {to: id|None}
    Text,        // key text/item id; delta read/written dict
    Obligation,  // key obligation id; delta created/closed
    Known,       // key person id; delta true (acquaintance)
    Surrender,   // key opponent id; delta true
    Forced,      // key "move"; delta true
    State,       // key item/place id; delta {state, from?}
    Made,        // key new item id; delta {kind, spec, from: [ids]}
    Trace,       // key place id; delta {kind, by, life_s}
    Process,     // key process id; long action started/running/interrupted/finished
}
// Python also has legacy kinds route, contact, compute, remote, gift, raw — DROP (book-era handlers).

/// Optional catalogue entry fields (absent = default = old behaviour)
pub struct VerbEntryExt {
    pub target_kind: Option<ActTargetKind>,  // Person | Place | Item | Door
    pub needs: Option<Needs>,                // {hands, posture, reach, medium, item, place_kind}
    pub duration_key: Option<String>,        // for timing.action_seconds
    pub actors: Option<ActorsAllowed>,       // Python "hero" | "any" — Rust: Any always (no protagonist)
}
pub struct HookResult {                      // normalised by check_hook_result
    pub ok: bool,                            // required, bool
    pub effects: Vec<Effect>,                // default []
    pub seconds: Option<f64>,                // finite >= 0; wins over minutes when both given
    pub minutes: Option<u32>,                // int >= 0
    pub event: SimpleValue,
    pub reason: String,                      // refusal text/key when !ok
    pub money: u64,                          // spent, >= 0
    pub things: Vec<String>,                 // consumed
}   // unknown keys -> error; ok not bool -> type error
pub const NO_ENGINE: &str = "no_engine";    // no handler installed => done=false, world unchanged
~~~
**Uniform handlers** `handler(world, request, entry, roll{check|None, fixed params}) -> HookResult`, one per mechanic:
fight.resolve (grab, shove, hold, drag out, surrender, wrestle), fight.strike, aid (bandage, tourniquet),
arena.move (approach, back off, run, swim, dive, hide, climb over), arena.posture (sit, stand, lie), pursuit.chase,
carry, signal (gesture, nod, point), text.read, text.write, intox.drink, contest.after (consequences of hide/lie/wrestle
from a ready roll), door_act (open..break door), whereabouts.start_move (go to a graph place), transport.ride,
transport.wait, transport.ticket, item_act (take..draw/stow weapon), exchange.transfer (give, sell, buy),
obligations.add (lend, promise), obligations.pay (repay), go/meet/travel (for any person), acts.do (generic act pipeline).

**Special hooks** (exact signatures): timing.action_seconds(world, actor, duration_key, item) -> Option<f64 s>;
travel.minutes(world, actor, from, to) -> Option<f64>; place_ok(world, actor, place_kind) -> (bool, reason);
needs_check(world, actor, needs) -> (bool, reason); species_of(world, actor) -> Option<SpeciesCard>;
item_kg(world, actor, name) -> Option<f64>; has_item(world, actor, name) -> bool;
target_known(world, request, target_kind) -> Option<bool>; whereabouts.place_of(world, pid, label "home"|"work") -> PlaceId;
residents(world, seed) -> [resident drafts]; names.person(world, pid, sex) -> String;
whereabouts.free(world, pid, now) -> {free: bool, ..}; fold_back(main_world, scene_world, pid) -> body after scene.

**Materialising a person on demand** (guest sources): `Resident | Contact | Courier | Muster`. Muster card: a person
from a settlement's levy record `muster:<world seed>:<sid>:<i>` with age (int years), sex m|f, settlement = sid,
unit, rank, gear (list), way (levy|feudal|standing), work {occupation, workplace = unit, job}, and
`econ.job.years = max(0, age - min_age(LEVY[way]))`, `econ.things += count of each gear item`. `settlement` argument is
only valid for Muster.

### 3.18 Generic act pipeline (acts.py)

Pipeline, identical for humans and animals: **move (verb key or free text via an external translator) -> Frame (class +
thematic roles) -> Plan (primitive steps) -> judgement (species & body, things, place, skill; society only qualifies)
-> cost (duration, effort) -> outcome (degree -> effects, traces, witnesses) -> sensation fed back to the actor.**

~~~rust
pub enum EntityKind { Thing, Person, Beast, Place, Substance, Part, Self_, Text }
pub enum Role { Patient, Instrument, Material, Source, Destination, Recipient, Place, Manner, Amount, Topic }  // VerbNet-like; actor implicit
pub struct Frame { pub cls: ActClass, pub lemma: Option<String>, pub roles: BTreeMap<Role, RoleFill>, pub unbound: Vec<Unbound>, pub source: FrameSource }
pub struct Unbound { pub role: Option<Role>, pub name: String }   // a name that resolves to nothing perceived; role None = it speaks for every role
// RoleFill: entity id for Patient..Place (must be visible to the actor); free string for Manner, Amount, Topic
pub enum RefuseReason {                 // the only reasons to refuse: physically impossible or not understood
    Unclear,                            // costs no time
    SpeciesCannot, BodyDown, BodyPosture, BodyTired, BodyNoHands, BodyWeak, BodyHurt,
    ThingNone, ThingNotSeen, ThingNoReach, ThingNoTool, ThingNoMaterial, ThingUnfit, ThingNotHeld,
    PlaceNoWater, PlaceNoFire, PlaceNoGround, PlaceNoRoom, PlaceDark, PlaceMedium,
}   // string keys "unclear", "species.cannot", "body.down", ..., "place.medium"

/// Read-only world facts for one actor (the act pipeline's only input).
pub struct ActFacts {
    pub species: SpeciesCaps { hands: u8, grip: f64, fine: bool, speech: bool, swim: bool, dig: bool, mouth: bool },
    pub body: BodyCaps { conscious: bool, asleep: bool, posture: PostureRu, tired: u8 /*0..4*/, free_hands: u8,
                         lift_kg: Option<f64>, tempo: f64 /*>0, 1 = reference adult*/, cold_hands: bool, pain: f64 /*0..1*/, hurt_hands: bool,
                         manual: f64 /*>0, manual-work time multiplier, 1 = reference adult*/, mouth_free: bool /*default true*/,
                         slots: Option<Vec<GraspSlot>> /*None = derived from free_hands and mouth_free*/,
                         speed_m_s: Option<f64> /*>0, walking speed now; None = unknown*/ },
    pub entities: BTreeMap<EntityId, EntityFacts { kind: EntityKind, words: Vec<String>, props: Vec<PropKey>, reach: bool,
                         held: bool, mass_kg: Option<f64>, owner: Option<ActorId>, state: Option<StateKey>, mine: bool,
                         item_kind: Option<ItemKind> /*None = not an item*/ }>,
    pub place: PlaceFacts { id: Option<PlaceId>, props: Vec<PropKey>, lux_ok: bool, indoors: bool, rain: bool, wind: bool, private: bool },
    pub skills: BTreeMap<SkillKey, f64>,
    pub needs: Needs { hunger: f64, thirst: f64, sleep: f64, cold: f64 },   // 0..1, used to rank the menu
    pub consent: BTreeSet<ActorId>,         // who asked for or permitted the act (s11 3.5)
}
/// Grasp slots (s11 8.4): at most one of each kind, no more hand slots than `species.hands`.
pub struct GraspSlot { pub kind: SlotKind, pub state: SlotUse /*JSON key "use"*/ }
pub enum SlotKind { LeftHand, RightHand, Mouth }
pub enum SlotUse {
    Free,                                   // empty and usable
    Holds(EntityId),                        // holds a thing of `entities`; does not block a step that acts on that thing
    Busy,                                   // taken by something the facts do not name
    Lost,                                   // unusable (a lost or crippled limb)
}
pub trait ActWorld { fn facts(&self, actor: &ActorId) -> ActFacts; fn visible(&self, actor: &ActorId) -> Vec<VisibleEntity /*id, kind, words*/>; }
~~~
**`frame_errors(frame, classes, visible_ids)`**: not a map -> error; cls not in classes -> "cls"; roles not a map ->
error; each role must be in ROLES; Manner/Amount/Topic must be strings; other roles must be ids of entities visible to
the actor (**you cannot act on what you do not perceive**). Persistent store section `acts`: states, traces,
processes, new items.

### 3.19 Owner registry -> `WorldConfig` (owner.py, space.OWNER, body_effort.owner, talk.value, calls.need)

Python semantics (for faithful behaviour, then the reduction):
* `register(name, why, unit, module)` declares a key (non-empty, no surrounding spaces; `why` non-empty).
  Re-registering with the same why/unit is a no-op; with different text -> error. Value = `OWNER_VALUES[name]` or None.
* `owner(name)` -> value, or `OwnerDecisionMissing` if undeclared or None (the calling mechanic stops explicitly).
* `proposed(name, value, why, ..)` -> declared value if decided, else the proposed working value (never None); the key
  stays in `pending()` until decided.
* `decide(name, value)` sets (None un-sets); finite floats only. `scoped({..})` temporary values for tests.
* `pending()` sorted (name, why, unit, module) of undecided keys; `describe()` name -> {why, unit, module, value, proposed}.
* Parallel mini-registries: `space.OWNER` dict (None/{} = unset), `body_effort.OWNER_DECISIONS`, `body_env.OWNER_DECISIONS`
  (text only), `talk.DEFAULTS` (default when undecided), `calls.need(name, given)`.

**Rust reduction** — one immutable, serde-loadable config, passed by reference to every subsystem (no globals):
~~~rust
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorldConfig {
    pub body: BodyConfig,
    pub perception: PerceptionConfig,      // values owned by the perception spec (sim/perception/tables.py, observer.py)
    pub fight: FightConfig,
    pub space: SpaceConfig,                // layout, places, transport, residents: Option / map fields with the
                                           // s09 2.10 [NEW] defaults; set to None/{} => pending, the mechanic takes
                                           // the s09 fallback (DECISIONS.md 22)
    pub env: EnvConfig,                    // mud_rain_mm: Option<f64>
    pub fire: FireConfig,                  // crackle_db_1m: Option<f64>
    pub hazards: HazardsConfig,            // grain_demand_elasticity: Option<f64> (negative)
    pub daily: OffscreenConfig,            // care "basic", nutrition 1.0, offscreen_fed true
    pub law: LawConfig,                    // death_penalty: Option<bool>, fine_share: Option<f64 0..1>  (per-society in Rust, see §8)
    pub scene: SceneConfig,                // day_phase_bounds (0.2, 0.3, 0.7, 0.8)
}
pub enum Provenance { Sourced(&'static str), Proposed, Decided }   // [NEW] kept per field in a static table for reports
impl WorldConfig {
    pub fn validate(&self) -> Vec<ConfigError>;                 // ranges, finiteness, monotone tables
    pub fn pending(&self) -> Vec<(&'static str /*dotted key*/, &'static str /*why*/)>;   // Option fields that are None
}
~~~
Rules: (1) a field with a Python *proposed* value gets that value as its `Default` and provenance Proposed;
(2) a Python `register` key with no value becomes `Option<T>` = None by default, and the mechanic that needs it returns
a `Gap` instead of guessing (the `space` keys take the fallbacks of s09 instead [NEW], DECISIONS.md 22); (3) dotted Python key `a.b.c` maps to field path `a.b_c` (kept in a static
`KEY_MAP: &[(&str, &str)]` so old JSON settings can be imported); (4) no runtime mutation — tests build a config value.

**BodyConfig defaults** (from the 94 `body.*` proposed values found by the static scan; all units SI unless stated):

| key | default | notes / cited source |
|---|---|---|
| action_s | take 1.0, hand_over 1.5, dive 2.0, pressure_bandage 60.0, tourniquet 30.0 | s |
| arousal_fear_level | steady 0.0, shaken 0.7, panic 0.9 | lower arousal bounds of fear states |
| arousal_fear_mods | steady {mod 0, dis 0, flee F, speech 1.0}; shaken {-10, 0, F, 0.8}; panic {-25, 1, T, 0.4} | over physics sheet |
| arousal_fear_seconds | steady 0, shaken 30, panic 120 | lifetime of state, s |
| arousal_fine_at | (0.6, 0.3) | fine-motor share at 145 and 175 bpm (Siddle 1995 zones only) |
| arousal_hr_peak / hr_rest | 185 / 70 bpm | |
| arousal_pain_suppress_max | 0.5 | Butler & Finn 2009 (effect, no number) |
| arousal_rise_tau_s | 5.0 | |
| arousal_sense_at_tunnel | 0.3 | vision/hearing cone share at 175 bpm (Grossman 2004) |
| arousal_speech_drop / speech_from / tremor_from | 0.5 / 0.5 / 0.6 | |
| arousal_vent_add_max | 15 L/min | psychogenic hyperventilation |
| arousal_yd_opt / yd_k | 0.4 / 1.0 | Yerkes-Dodson 1908 (shape only) |
| backward_of_walk | 0.6 | backing-up dragger speed share |
| breath_easy_of_vt | 0.75 | talk test (Persinger 2004) |
| breath_group_s | even 4.0, quickened 2.0, heavy 0.8, gasping 0.3, none 0.0 | longest phrase per exhalation (Hixon 1973) |
| breath_w_fracs | (0.2, 0.02) | W'bal below => breath at least heavy / gasping |
| carry_max_of_force | 2.0 | shoulder carry up to 2*effective_force_n/g |
| cda_tow_m2 | 0.06 | towed body drag area (Kjendlie 2008 order) |
| cold_hand_grip | (25,1.0),(15,0.85),(10,0.7),(5,0.5),(0,0.3) | hand skin °C -> grip share (Heus 1995) |
| conserve_from_pct | 1.0 | kidneys conserve water from 1 % mass loss |
| crush_loc_s / crush_death_s | 30 / 360 | chest compression (Fruin 1993) [unverified] |
| dark_speed | (1 lx,0.45),(10,0.75),(50,1.0) | locomotion speed multiplier |
| dehyd_mods | endurance (1.0,0.06), cognition (2.0,0.04), strength (3.0,0.03), speed (2.0,0.03), floor 0.2 | (% mass threshold, loss per further %) |
| density | 1000 kg/m3 | unconscious body |
| depriv | from_h 16, reaction_per_h 0.025, cognition_per_h 0.015, cognition_floor 0.4, inertia_cognition 0.3 | sleep deprivation |
| diarrhea_ml / vomit_ml | 250 / 300 | per episode |
| drag_mu | asphalt 0.6, road 0.6, floor 0.4, soil 0.55, grass 0.45, wet grass 0.35, mud 0.4, snow 0.15, ice 0.05, wet ice 0.03, sand 0.65, stones 0.6, riverbed 0.5, bog 0.5 | clothed-body friction |
| draw_s | in hand 0, belt 1.0, sheath 1.5, holster 1.5, back 3.0, bag 8.0 | draw weapon by carry mode |
| drowsy_sign | 0.5 | |
| eta_snow_mud | mud 1.8, snow 1.6, deep snow 2.5, stones 1.3, riverbed 1.5 | terrain factor beyond Soule & Goldman |
| exhaust_w_steps | (0.75, 0.5, 0.3, 0.15, 0.05) | exhaustion levels 1..4 from W'bal |
| fever_c | infected +1.5, sepsis +2.5 | °C |
| fit_from_met | (2.5, 4.0, 0.25) | fitness = (occupation MET - 2.5)/4.0 + 0.25*noise |
| frost_grades | (1.0, 2.0, 4.0) | time/threshold -> severity 1,2,3 |
| gear_density | 2500 kg/m3 | |
| grip_recover_tau_s | 120 | |
| heal_care_factor | none 1.3, basic 1.0, good 0.85 | healing duration multiplier |
| heal_infected_slow | 0.3 | |
| hot_core_c | 38.5 | |
| ice_speed | walk 0.65, run 0.5, sprint 0.4 | |
| inertia_min | N1 5, N2 15, N3 30, REM 10 | sleep inertia min * (1 + 0.5*debt level) |
| infection_burn_mult / cap / dirty_water_mult / sev_ref / untreated_mult / window_days | 2.0 / 0.95 / 3.0 / 2.0 / 3.0 / 5 | |
| involuntary | from 800, span 400, posture lying 1.0, sitting 0.6, standing 0.2, moving 0.05 | involuntary sleep (S-C permille) |
| load_floor | 0.15 | |
| manual_floor | 0.05 | |
| max_pullers | 4 | |
| max_volume_by_breath | even/quickened Shout, heavy Loud, gasping Undertone, none None | |
| old_wound_rate | normal 0.1, risk 0.35 | old wounds per 10 adult years |
| rcp_share | 0.55 | RCP = VT + 0.55*(1-VT) |
| reaction_cog_floor | 0.05 | |
| recovery_breath_frac | 0.7 | |
| required_cof | walk 0.2, run 0.35, sprint 0.5 | walk 0.17-0.20 (Redfern 2001) |
| rise_load | 1.0 | stand-up time * (1 + 1.0*load_frac) |
| run_of_sprint | 0.42 | |
| rush_m | 5.0 | |
| sepsis_after_days / sepsis_death_day | 5 / 0.05 | |
| shallow_lying_m | 0.25 | |
| shiver_grades | (0, 1/3, 2/3) | |
| sleep_quality | ground 0.85, cold_per_c 0.25 (below 36.5 °C core), pain_per_100 0.6, noise_from 45 dB, noise_per_db 0.02, floor 0.1 | |
| slip_k | 0.2 | P(fall per step) = 0.2*(1-avail/need)^2*(2-agility) |
| slip_share | {-1: 0.1, -2: 0.3, -3: 0.6} | tool energy into hand on slip by failure degree |
| speak_duty | even 0.9, quickened 0.6, heavy 0.3, gasping 0.1, none 0 | |
| speech_mults | chest_wound (0.85,0.6,0.3,0.1) sev 2..5; neck (0.8,0.5,0.15,0); head (0.9,0.7,0.4,0); shock (1,0.95,0.8,0.5,0.2) class 0..4; fear_from 600, fear_floor 0.5; shiver (1,0.9,0.7,0.4); bac_per_permille 0.15, bac_floor 0.3; pain_from 40, pain_floor 0.6 | |
| starve_mods | strength 1.2 (Keys 1950), endurance 2.0, speed 1.0, cognition 0.3, floor 0.1 | ability*(1-k*mass lost share) |
| substance_event_at | 0.5 | |
| substances | None (world data: drinks, drugs, herbs, poisons) | load from a world data file |
| swim_depth_frac | 0.75 | |
| swim_head_out_share | 0.5 | |
| swim_ms | (0, 0.3, 0.8, 1.2) by level 0..3 | |
| swim_odds | near water 0.8, far 0.15, fisher 0.95, sailor 0.95 | |
| swim_speed_anchors | (0,0),(10,0.2),(30,0.6),(60,1.0),(100,1.6) | skill 0..100 -> m/s |
| syl_per_s | 5.0 | Russian conversational rate (4-7 across languages, Pellegrino 2011) — make per-language [NEW] |
| threat_kinds | None | threat 0..100 by kind (weapon aimed, ...) |
| tow_swim_skill | skill_of_level(2) | |
| volume_air | whisper 0.7, undertone 1.0, normal 1.0, loud 0.8, shout 0.6 | |
| w_mods_floor / w_mods_knee | 0.6 / 0.3 | |
| wake_adj | child_db 15, child_age 15, debt_db 3, bac_db 8, meaningful_db -10, slope_db 5, ambient_mask 10 | |
| wake_db | N1 40, N2 55, N3 75, REM 60 | Bruck 2001, Busby 1994 |
| width_of_height | 0.2 | |
| word_syl | 2.4 | Russian mean word length in syllables — per-language [NEW] |

**FightConfig**: defense_dis_ranged_as_advantage 1; duration_verbs map (strike/shove -> strike, guard -> guard, step,
run -> rush, drag -> drag 1 m, bandage, tourniquet, stand, grab -> take, signal -> syllable, swim -> whole step,
draw/stow weapon); self_wound_lethality (0.0, 0.05, 0.15, 0.35, 0.6, 0.9) by severity 0..5.
**PerceptionConfig** (proposed values visible in the scan): attention_carry_bonus 0.5;
attention_class ranks threat 6, focus 5, moving 4, addressed 3, named 3, familiar 2, new 1; meets_by_relation 10;
recog_close_div 200.0. The remaining 25 `perception.*` keys take their values from `sim/perception/tables.py` /
`observer.py` (see the perception spec).
**Unset (Option, gap when None)**: env.mud_rain_mm, fire.crackle_db_1m, hazards.grain_demand_elasticity, law.death,
law.fine_share, body.substances, body.threat_kinds. The `space` keys (layout, places, transport, residents) are not unset:
they have the s09 2.10 defaults (DECISIONS.md 22).

### 3.20 Determinism primitives used by every contract consumer (sim/core/hashing.py, physics/checks/dice.py)

~~~text
h64(key...)  = big-endian u64 of BLAKE2b(digest_size=8) over UTF-8 of
               json.dumps(list(key), ensure_ascii=False, separators=(",", ":"))
unit(key...) = h64(key...) / 2^64                      in [0, 1)
choose(options, key...) = options[h64(key...) % len(options)]
event_h64(domain: str!="" , seed: int, event_key: str!="", roll: int>=0) = h64(domain, seed, event_key, roll)  (strict types)
subkey(parts...) = canonical JSON of the list (sort_keys, no NaN, compact)  — unambiguous: ("a/b","c") != ("a","b/c")
DiceSource(seed, scope): secret = SHA-256(canonical(["dice-v2", type_name(seed), seed, scope])); final and immutable
~~~
Rust: crate `we-rng` with `blake2`; JSON canonicalisation must match Python byte-for-byte (int vs float formatting:
Python writes `1.0` for floats and `1` for ints; strings with `ensure_ascii=False`) if Python fixtures are to be
reproduced. A random draw is always a pure function of (seed, domain, entity, tick, purpose) — no shared mutable RNG.

---

## 4. Public API the rest of the world needs

The contracts crate exports types (section 3) and these traits. Every trait method is **deterministic in its
arguments and the world seed**; query methods never mutate the world; heavy objects are generated lazily and cached
with a size bound.

### 4.1 Subsystem ports (ports.py) as Rust traits

~~~rust
pub trait PlanetHandle {                         // the real planet surface model
    fn card(&self) -> PlanetCard;
    fn cell(&self, i: u32) -> CellInfo;
    fn nearest(&self, lat: f64, lon: f64) -> u32;
    fn sample(&self, lat: f64, lon: f64) -> SurfaceSample;          // includes lake_depth_m: Option<f64>
    fn refine(&self, lat: f64, lon: f64, level: RefineLevel /*City*/, n: u32 /*33*/) -> RefinedPatch;
    fn columns(&self) -> PlanetColumns;          // [NEW] (DECISIONS.md 52) the per-cell columns of s04 B.2
    fn fingerprint(&self) -> String;
}
// [NEW] (DECISIONS.md 52) One entry per cell in every column, card().cells entries, indexed by cell id. area_frac is
// non-negative and sums to 1, flow_km3y is finite and >= 0, next is a cell of the planet, volcano and resources lie in 0..1.
// Columns that break a rule are refused (SocietyFault::Planet), never replaced by assumed values.
pub struct PlanetColumns {
    pub area_frac: Vec<f64>,                     // share of the planet's surface area
    pub sea: Vec<bool>, pub lake: Vec<bool>, pub ice: Vec<bool>, pub river: Vec<bool>,   // a lake is not sea
    pub flow_km3y: Vec<f64>, pub next: Vec<Option<CellId>>,   // discharge; downstream cell, None at a sink or on the sea
    pub boundary: Vec<PlateBoundary>,            // None | Collision | Subduction | IslandArc | Ridge | Rift | Transform
    pub volcano: Vec<f64>,                       // hotspot intensity
    pub fertile_soil: Vec<f64>, pub fresh_water: Vec<f64>, pub iron: Vec<f64>, pub copper: Vec<f64>,
    pub tin: Vec<f64>, pub salt: Vec<f64>, pub coal: Vec<f64>,   // resource richness
}
// [NEW] (DECISIONS.md 41) PlanetCosmos and Life are fallible. A port never folds bad input into another value and
// never panics on it: the caller gets the cause and passes it on.
pub enum PortError {
    BadAddress(String),                              // a path outside the address tree
    ForgedRef,                                       // the planet ref's id does not match its path
    BadArg(String),                                  // an argument outside its domain (non-finite year, negative age, ...)
    Unavailable { what: &'static str, reason: String },   // the model behind the port could not build what was asked
}
pub type PortResult<T> = Result<T, PortError>;
pub trait PlanetCosmos {                          // [NEW] PortResult returns (DECISIONS.md 41)
    // Python first_world (planet_preset). Call it once per service and seed, before any query of the genesis star system, and
    // again after loading a save: a PlanetRef does not carry the preset.
    fn genesis_world(&self, seed: u64, spec: &GenesisSpec) -> PortResult<PlanetRef>;
    fn planet_ref(&self, seed: u64, path: [i64; 5]) -> PortResult<PlanetRef>;          // a path outside the tree is an error
    fn planets_of(&self, seed: u64, system: [i64; 4]) -> PortResult<Vec<PlanetRef>>;
    fn may_host(&self, r: &PlanetRef) -> PortResult<bool>;                      // cheap; Ok(false) GUARANTEES no life
    fn conditions(&self, r: &PlanetRef) -> PortResult<PlanetConditions>;        // from the one real planet model
    fn planet(&self, r: &PlanetRef) -> PortResult<Arc<dyn PlanetHandle>>;       // lazy + cached; same ref => same fingerprint
    fn tube(&self, q: &TubeQuery) -> Box<dyn Iterator<Item = TubeStar>>;       // see invariants 6.3; Python only, not in the Rust trait (DECISIONS.md 2)
    fn cache_info(&self) -> CacheInfo { planets, limit };
    fn snapshot_year(&self, r: &PlanetRef) -> PortResult<CosmicYear>;
    fn window(&self, r: &PlanetRef) -> PortResult<LifeWindow { minds_from, life_until }>;   // without surface generation
}
pub trait Life {                                  // constructed as Life::new(LifeConfig, placement: Option<PlacementFn>)
    // [NEW] PortResult returns (DECISIONS.md 41); every answer depends only on the config and the arguments, never on earlier calls
    fn may_have_humans(&self, r: &PlanetRef, year: CosmicYear) -> PortResult<bool>;     // Ok(false) GUARANTEES no is_human species
    fn biosphere(&self, c: &PlanetConditions, year: CosmicYear) -> PortResult<Option<Biosphere>>;   // Ok(None) = no minds
    fn genesis_biosphere(&self, c: &PlanetConditions, spec: &GenesisSpec, year: CosmicYear) -> PortResult<Biosphere>;
    fn body_facts(&self, p: &SpeciesProfile, seed: u64, age_years: f64) -> PortResult<BodyFacts>;
    fn young_body(&self, p: &SpeciesProfile, rng: Stream) -> PortResult<BodyDraft>;     // deterministic by the stream key
    // [NEW] p = a species of the genesis biosphere; sex and age strictly from spec when given, else drawn from the stream
    fn genesis_body(&self, p: &SpeciesProfile, spec: &GenesisSpec, rng: Stream) -> PortResult<BodyDraft>;
    fn brain_power(&self, p: &SpeciesProfile, age_years: f64) -> PortResult<f64>;       // uses p.mass_kg; does not affect memory
}
// PlacementFn(seed, ref, epoch, slot, share) -> bool; default uniform.
// [NEW] (DECISIONS.md 52) Society is fallible: an input with no answer is an error, never an empty map or a degenerate home.
pub struct SocietyWorld<'a> {                     // the world a query is about
    pub planet: &'a dyn PlanetHandle, pub conditions: &'a PlanetConditions, pub biosphere: &'a Biosphere,
    pub tech: &'a TechConfig,                     // WorldConfig.tech: the source of every tech tier (s04b C.5)
}
pub enum SocietyFault {                           // s04b F.2-F.4, C.3.4, C.5 rule 6; s04 A.3.10, B.5
    BadYear, NoSpecies, GenesisBiosphere, NoSites, SpeciesMissing, UnknownSettlement, NoSettlement, BadRoll, NoHome,
    TechMismatch { want: TechTier, have: TechTier },
    Gift(String), HistoryUnavailable(String), Household(String),
    Planet(String),                               // the planet columns are inconsistent
    Targets(String), NoTargetProvider,            // space branch: the targets cannot be listed / no provider was given
    Polity(String),
}
pub trait Society {                               // MapLore: s04b F.2 step 7
    fn political_map(&self, w: &SocietyWorld, year: CosmicYear, gifts: &[GiftKey]) -> Result<(PoliticalMap, MapLore), SocietyFault>;   // MUST pass population_errors
    // MUST pass population_errors and home_setup_errors; site_ok(lat, lon), when given, must accept the centre of the home settlement and of every settlement a known person lives in
    fn genesis_home(&self, w: &SocietyWorld, spec: &GenesisSpec, year: CosmicYear, site_ok: Option<&dyn Fn(f64, f64) -> bool>)
        -> Result<(PoliticalMap, HomeSetup, MapLore), SocietyFault>;
    fn scene_point(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, q: &PlaceQuery) -> Result<ScenePoint, SocietyFault>;
    fn genesis_map(&self, w: &SocietyWorld, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear)
        -> Result<(PoliticalMap, MapLore), SocietyFault>;                       // same history as genesis_home at home_year
    // [NEW] (DECISIONS.md 60) the countries, people and settlement owners of genesis_map at the same arguments, without its names
    fn genesis_counts(&self, w: &SocietyWorld, spec: &GenesisSpec, home_year: CosmicYear, year: CosmicYear) -> Result<GenesisCounts, SocietyFault>;
    // tier of the genesis species at home_year and its steps (year, tier) in (floor(home_year), to]
    fn genesis_tech(&self, w: &SocietyWorld, spec: &GenesisSpec, home_year: CosmicYear, to: i64)
        -> Result<(TechTier, Vec<(i64, TechTier)>), SocietyFault>;
    fn point_at(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, lat: f64, lon: f64) -> Result<ScenePoint, SocietyFault>;   // nearest settlement + local density here
    fn trip(&self, planet: &dyn PlanetHandle, m: &PoliticalMap, from: &ScenePoint, settlement: SiteId) -> Result<Trip { km, minutes, mode }, NoLandRoute>;
    // the s04 B.5 polity world, run on from the history behind political_map / genesis_map
    fn polity(&self, w: &SocietyWorld, year: CosmicYear, gifts: &[GiftKey]) -> Result<Box<dyn PolityQuery>, SocietyFault>;
    fn genesis_polity(&self, w: &SocietyWorld, spec: &GenesisSpec, home_year: CosmicYear) -> Result<Box<dyn PolityQuery>, SocietyFault>;
    fn coexistence(&self, w: &SocietyWorld, year: CosmicYear, gifts: &[GiftKey]) -> Result<Coexistence, SocietyFault>;   // s04 8.9
}
pub trait PolityQuery: Send {                     // [NEW] (DECISIONS.md 52) s04 B.5 facade: time only runs forward, no query reads the future
    // numbers: a settlement is its index in PoliticalMap.settlements of the genesis map of the same world, a province its
    // ProvinceId there; a state number is the simulator's own, not a CountryId of the map
    fn now(&self) -> f64; fn year(&self) -> i64;
    fn advance(&mut self, years: f64) -> Result<(), SocietyFault>;              // years >= 0
    fn state_of(&self, cell: CellId) -> Option<u32>;                            // the simulator's own state number, not a map country id
    fn states(&self, alive_only: bool) -> Vec<u32>;
    fn state_card(&self, id: u32) -> Result<PolityCard, SocietyFault>;
    fn events_for(&self, place: PolityPlace, t0: f64, t1: f64) -> Result<Vec<PEvent>, SocietyFault>;  // [t0, t1), never beyond now; unknown place = error (UnknownSettlement, or Polity for a state or province), not an empty list
    fn ledger(&self, id: u32, year: i64) -> Option<LedgerRow>;                  // the B.5 yearly row, finished years only (not the 4.4 envelope)
}
pub trait SceneHandle {
    fn minute(&self) -> WorldMinute; fn fatal(&self) -> Option<FatalInfo>; fn request(&self) -> &SceneRequest;
    fn step(&mut self, minutes: u32) -> Vec<MemoryRow>;      // advance and return observations for the ledger
    fn perceive(&self) -> Observation;                        // ONLY what the body perceives (see 4.3)
    fn can_do(&self, action: &str) -> (bool, String);
    fn go(&mut self, bearing: Compass, metres: f64) -> bool;  // x east, y north
    fn befriend(&mut self, r: &str, name: &str) -> ContactRef;
    fn bind(&mut self, creature_id: &str, contact_id: &str);
    fn fallen(&self) -> Vec<String>;                          // contacts who died in the scene
    fn body_alive(&self) -> bool; fn hero_xy(&self) -> Xy /*rename: body_xy*/; fn walking(&self) -> bool; fn alive(&self) -> u32;
    fn dump(&self) -> SceneSnapshot;                          // open(request, Some(dump)) resumes exactly here
    fn fingerprint(&self) -> String;
}
pub trait ScenePort { fn open(&self, req: &SceneRequest, saved: Option<&SceneSnapshot>) -> Box<dyn SceneHandle>; }
pub trait Knowledge {                                         // Python: takes plain dicts, does not import contracts
    fn new_ledger(&self, seed: u64) -> Ledger;
    fn ingest(&self, l: &mut Ledger, rows: &[MemoryRow]) -> usize;        // number accepted (via Ledger::learn)
    fn genesis_rows(&self, spec: &GenesisSpec, home: &HomeSetup, actor: &ActorId, t: f64) -> Vec<MemoryRow>;  // MUST pass memory_topic_errors
    fn body_lost(&self, l: &mut Ledger, actor: &ActorId, t: f64);
    fn body_gained(&self, l: &mut Ledger, actor: &ActorId, t: f64);
    fn view(&self, l: &Ledger, actor: &ActorId, t: f64, limit: usize /*40*/) -> KnowledgeView;   // only through the bearer's port
    fn dump(&self, l: &Ledger) -> String; fn load(&self, text: &str) -> Ledger;
}
pub trait ActPort { fn judge(&self, r: &ActionRequest) -> Verdict; fn act(&mut self, r: &ActionRequest) -> Outcome; }
pub trait BodyTiming {                                        // DECISIONS 64
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64>;   // of THIS body now; None = unknown body or impossible
}
pub enum TimedAct { Take, HandOver, DoorOpen, DoorClose, Bolt, KeyInLock, Round, Step { n: u32 } }
pub trait Materials { .. }   pub trait Built { .. }   pub trait ChannelGeometry { .. }   pub trait WoundTierPort { .. }
~~~
Python's runtime `missing(obj, port)` (method/param-name conformance) is replaced by the Rust compiler. Keep one
test per trait that a stub implementation compiles and passes the invariants of §6.

### 4.2 [NEW] GenesisSpec — replaces the book's FirstLifeSpec
~~~rust
pub struct GenesisSpec {           // how a world's first observed person is placed; NO canon defaults
    pub sex: Sex, pub age_years: f64, pub species_id: String,
    pub tech: String, pub tech_year: i32,        // tech stage and calendar year the society must have reached
    pub planet_preset: PlanetPreset,             // Earth | Random | Path([i64;5])
    pub name: Option<String>,                    // None = drawn by the names subsystem
}
~~~
Python defaults were a heroine canon (name, sex f, 25 y, human, modern, 2026, earth) and a test checked it — dropped.
The engine may spawn any number of "genesis" persons; none is privileged.

### 4.3 Observation boundary (the agent API contract)
Controllers (external or NPC brains) receive an `Observation` built only from: own signs (`OwnSign`), percepts
(`Percept` minus `strength`), visible signs gated by perception level, known names, own knowledge view, the ranked
action menu (verbs + target kinds + coarse cost bands), and orders addressed to them. Invariants (Python guard codes):
no world ids of unperceived entities, no engine numbers (positions, dB, kcal...) unless an explicit
`ObservationDetail::Numeric` mode is enabled for debugging [NEW], no other agent's private state, no future facts,
no text of unheard utterances, no names never learned. Controllers act only via `ActionRequest`/`Intent`.

### 4.4 Events emitted (shared event vocabulary)
`BodyEventKind` (3.8), `BodyEnvEvent` (3.7), `FightEvent` codes + `FightEnd` (3.13), `Effect` (3.17), `Outcome` rows
(one ledger row per `act`), `MemoryRow` (scene observations), `Gap` (missing data/port). [NEW] All of them are wrapped
in one ledger envelope:
~~~rust
pub struct LedgerRow { pub seq: u64, pub minute: WorldMinute, pub t_s: f64, pub actor: Option<ActorId>, pub kind: EventKind, pub payload: SimpleValue, pub prev_hash: [u8; 16] }
// hash chain as in sim/core/record.py: head = BLAKE2b-128(prev_head || compact_json([seq, world, year, kind, region, a, b, text]))
~~~

---

## 5. Dependencies and cross-cutting needs

* **Depends on nothing** (the hard rule of the Python package, enforced by a test that scans imports). Rust: crate
  `we-contracts` depends only on `serde`, `serde_json`, `thiserror`, `ordered-float`. Everything else depends on it.
* Crate graph replacing `zones.py` (Python BUILD_ORDER: the five services build in parallel, then the world assembles):
  `we-contracts` <- `we-rng` <- {`we-cosmos` (planet + cosmos), `we-life`, `we-society`, `we-scene`, `we-knowledge`,
  `we-body`, `we-perception`, `we-space`, `we-fight`, `we-acts`} <- `we-world` (assembly: owns the clock, ledger,
  config, and wires ports). No crate in the middle layer depends on another middle crate; they talk through
  contract traits injected by `we-world` (Python rule: "all dependencies arrive as arguments").
* **RNG**: keyed hashing only (3.20). Stream naming convention [NEW]: `(world_seed, domain, entity_id, tick, purpose)`.
  `DiceSource(seed, scope)` for physics checks; sealed check results carry the key so they are replayable.
* **Time base**: world minute (i64) for the world clock; seconds (f64) inside scenes; cosmic years for cosmology.
  Scene moment length from `SceneKind` (body timing; fight = physics `round_s` = 3.0 s).
* **Ledger**: one hash-chained append-only log (sim/core/record.py); `ActPort::act` writes exactly one row;
  `Outcome.seq` is the row number. Idempotency via `ActionRequest.key` (non-empty key => a replay returns the stored
  outcome; Python refusal code `key.repeat` appears in tests).
* **IDs**: strings in Python. Rust: newtypes `ActorId, PlaceId, DoorId, ItemId, SideId, GroupId, FactId` over
  `SmolStr`; `FactId` validated by regex; MaterialKey by regex.
* **Data files** to load: `sim/space/data/materials.json` (materials), `sim/acts/data/craft/materials.json` and
  `things.json` (crafting; owned by acts spec). `sim/contracts/say_filters.json` is LLM-only — drop.

---

## 6. Invariants and test cases worth porting

6.1 **Round trip**: every record in §3 survives to_plain -> JSON -> from_plain unchanged (tests: whole stub chain
cosmos -> life -> society -> home -> body; all action samples; all stage samples; Door with all inputs, with
`screws` coming back as a tuple of (int, float, float)). Unknown field -> error (PlaceQuery + "extra";
ActionRequest + "place"; CheckIssue + "extra").

6.2 **Validation** (port as table-driven tests):
* PlanetRef path of length 2 -> error. TubeQuery (t1=2, t2=1, r=1) and (1, 2, r=0) -> error.
* LifeConfig has no default; human_share 1.5 -> error.
* ActionRequest type errors: actor=1; verb=None; target=2; using=["x"] (list); using=(1,); args=(1,2) (tuple);
  args={1:2} (non-str key); args=object; key=None; versus=3. Value errors: actor=""; verb=""; args=NaN.
* Cost(3) == Cost(3, 0, ()) == Cost(3,0,(),0); Cost(1.5) type; Cost(True) type; Cost(-1) value; things=["a"] type;
  money -1 value, money 1.5 type. Cost(3,1,("a",)).to_plain() == {minutes:3, effort:1, things:["a"]} (no money key).
  Outcome with verdict.cost money 5 and cost money 0: plain["cost"] has no money, plain["verdict"]["cost"]["money"] == 5.
* CheckSpec("climbing", "трудно") value (unknown difficulty); skill "" value; advantage -1 value.
* Ruling("x") refused; Ruling(shift=1) not; Ruling("x", shift=1) value error.
* Verdict(False) value; Verdict(True, "x") value; Verdict(False, "x", check=..) value; Verdict(1) type; cost=5 type.
* Outcome(False, 4, Verdict(False, "key.repeat")): code "key.repeat", reason "", cost Cost(0), check None, seq None.
  Outcome(True, 1, refused verdict) value; n=-1 value; degree 0 value; every DEGREE accepted; effects=[1] (list) type;
  check {"rolls": (1,2)} (tuple) type.
* Stage: CastRole tier "hero" value; EndRule "forever" value; SceneSpec step_min 0 value; Intent verb 5 type.
* MemoryRow rules (3.4). Door bounds (3.11). tier_from table (3.8). MaterialKey good/bad lists (3.11).
* Place kind "forest" accepted, "woods" rejected.

6.3 **Port behaviour invariants** (from stub tests; every real implementation must satisfy them):
* `tube`: splitting (t1, t2] at any t into (t1, t] + (t, t2] yields the same concatenated sequence; every star has
  t1 < at <= t2 and gap_ly <= radius_ly; output sorted by (at, system); stream is lazy and unbounded in count.
* `scene.open(req, saved = dump())` after JSON round trip: same fingerprint, and the next `step(5)` returns identical rows.
* Knowledge: `load(dump(l))` gives an identical `view`; `ingest` returns the number of rows accepted.
* Society maps pass `population_errors == []`; genesis home passes `home_setup_errors == []`; each mutation listed in
  3.5 is detected.
* Genesis memory rows cover all six topics; dropping the first row (which carries a unique topic) must fail.
* `may_host == false` => no life; `may_have_humans == false` => no is_human species.
* Same PlanetRef => same planet fingerprint (cache is transparent).

6.4 **Engine-wide invariants** worth asserting in Rust:
* No subsystem crate except `we-world` depends on another subsystem crate (CI check on Cargo metadata).
* Observations never carry engine numbers or unperceived ids (property test over random scenes).
* All `SimpleValue` payloads are finite.
* Every `Option` config field that is None and needed at runtime produces exactly one `Gap` per (mechanic, key, tick).

---

## 7. Known bugs, inconsistencies and test status in the Python version

Test run (`python3 -B -m unittest discover -s sim/contracts/tests`, no bytecode written): **158 tests, 156 pass,
2 errors**, both environmental: `test_ready_services_conform` and `test_pending_subset_of_registered` import
`sim.society`, which needs `networkx` (not installed). No logic failures in contracts. Design defects found by reading:

* **B1 — three angle conventions.** `arena` and scene `go(bearing_deg)`: compass (0 = north, clockwise);
  `perception` `angle_deg`/`Observer.facing`/`wind_to_deg`: math (0 = +x, counter-clockwise); weather
  `wind_dir_deg`: compass *from*; `flow_deg`: compass *to*. Converting is left to "whoever assembles the env".
  Rust: one `Compass` newtype + explicit `WindFrom/FlowTo` wrappers; math angles exist only inside geometry code.
* **B2 — duplicated, diverging scales.** TARGET_KINDS has 7 values in fight, 9 in stage, 4 in world_acts;
  FORCED_CAUSES defined twice (records, fight); SCENE_KINDS twice (stage, body_effort); VOLUMES twice (talk,
  body_effort); four posture scales (body_env English 6 values, arena 6 different values incl. "under",
  body_effort/acts Russian 4 values, physics sheet); two MEDIA scales (space: land/water/underground; perception:
  air/water/ground). Rust: one enum per concept in `we-contracts`, with explicit projection functions
  (e.g. `Posture -> ArenaPosture`).
* **B3 — sight scale conflict.** perception orders ... Face < Detail; society SIGHT_STEPS orders ... Detail < Face with
  a different meaning of "detail". Rust: use perception's `SightLevel` only; society's "detail (insignia, rough face)"
  maps to `Figure..Face` via side-sign `size_m` (already the mechanism).
* **B4 — unit inconsistencies for the same quantity**: arousal −1000..1000 permille (body_view) vs 0..1 (senses,
  scene body); BAC permille vs percent (×10); pain 0..100 vs 0..1 vs 0..10 bands. Rust: store one canonical unit
  (arousal 0..1 signed −1..1, BAC g/L, pain 0..1) and convert at the edge.
* **B5 — five owner-registry mechanisms** with global mutable state (`owner.OWNER`, `space.OWNER`,
  `body_effort.OWNER_DECISIONS`, `body_env.OWNER_DECISIONS` text list, `talk.DEFAULTS`), plus a 400-line AST scanner
  to find keys. `scoped` restores values but leaves META mutated; `decide(name, None)` silently reverts to the
  proposed value for `proposed` keys. Rust: §3.19 single typed config.
* **B6 — ATLS discrepancy** flagged in envlink: physics `shock_class` labels "<5 % -> class 0" while ATLS class I is
  0–15 % with no class 0. `body_words` thresholds rely on classes 2 and 4 (15 % and 40 %), which match ATLS II and IV
  lower bounds, so tiers are fine; but class 1 meaning is off. Rust: classes I..IV with bounds 15/30/40 % per ATLS,
  plus an explicit "none" (<= a minimal loss) [decide in body spec].
* **B7 — wound_errors accepts `treated = True` / `1.0`** (`treated in (0, 1, 2)` with bool == int). Rust: enum.
  `Wound` is a mutable dataclass, unlike every other record. `healed` is not required but other optional-looking
  keys are.
* **B8 — Item serialisation differs from Plain** (no sparse fields, writes everything); `owner` uses "" instead of
  None. Rust: same serde rules as all records.
* **B9 — untyped records**: `FightState` is all `Any`; `EnvPoint.water/ground/smoke` are free dicts;
  `EnvPoint.humidity: float = None` (should be Optional). Rust: typed structs (3.13, 3.9).
* **B10 — missing range checks**: MemoryRow confidence/importance, Intent.speak (0..1), Biosphere.shares sum and
  length, TieRow scales, Settlement lat/lon, PlaceQuery.roll in [0,1). Rust: validate.
* **B11 — two ways to make a field sparse** (`SPARSE` vs the ad-hoc money short/full functions) — same behaviour;
  in Rust both are `skip_serializing_if`.
* **B12 — non-sparse defaulted fields** (e.g. `SceneRequest.spot`, `Biosphere.first_life`, `CheckSpec.modifier`) are
  required on parse despite having defaults — surprising; Rust keeps the rule only for compatibility mode.
* **B13 — SceneSpec.kind is a free string** while SCENE_KINDS exists; step length duplicated in `step_min` and `step_s`.
  Rust: `kind: SceneKind` and `step: Duration` only.
* **B14 — protagonist leaks**: `hero` in effects and `ACTORS = ("hero", "any")`, `hero_xy`, "guest of the book's
  heroine settlement" defaults, FIRST_LIFE canon checked by tests. Rust: no privileged actor.
* **B15 — EndRule.arg** accepts int or str but not float or None-with-meaning; `Moment.outcomes` are untyped dicts.

---

## 8. Improvements for the Rust design (bold; inventions marked [NEW])

1. **[NEW] Typed WorldConfig** with provenance per field (Sourced(citation) | Proposed | Decided) and a generated
   report `we-world config --pending`; no global registry, no AST scanning (§3.19).
2. **[NEW] Unit newtypes** (`Metres, Seconds, Kcal, Celsius, Kelvin, Lux, Decibel, Newton, Pascal, Compass`) at all
   crate boundaries; internal math in f64.
3. **[NEW] Gap as a first-class result**: `enum Known<T> { Value(T), Gap(GapName) }` for every physics-derived input
   that may be missing, with `GapName` an enum generated from config keys and data fields. Gaps are aggregated per tick
   into the ledger (one row per distinct gap), replacing Python's scattered `gaps`/`dropped`/`extra.body_gaps` lists.
4. **[NEW] Action API unification**: Python has three overlapping "move" records (`ActionRequest`, `Move`,
   `Intent`). Rust: one `Intent` chosen by a controller (verb + frame roles + manner + speech), compiled by the
   world into one or more `ActionRequest`s (adjudicated by laws) and, inside fights, `Move`s. The ranked menu
   (§3.16) is part of the observation.
5. **[NEW] Controller trait** for agents: `trait Controller { fn decide(&mut self, obs: &Observation, menu: &[MenuItem], rng: KeyedRng) -> Intent; }`
   with built-in `UtilityController` (needs/threat-driven, uses menu rank as tie-break) and `ScheduleController`
   (daily plans); external controllers plug in via the same trait; `IntentSource` records which one acted.
6. **[NEW] Single scale registry module** `we_contracts::scales` with every enum from §3 and conversions between
   projections (posture, medium, sight). Serde names in snake_case English; a compatibility deserializer accepts the
   Python Russian keys (breath, volume, speech bands, postures, draw modes) so Python fixtures can be replayed.
7. **[NEW] Per-language speech constants**: `syl_per_s` and `word_syl` become fields of a `Language` record
   (Russian 5.0 / 2.4 as the default entry; Pellegrino 2011 range 4–7 syl/s).
8. **[NEW] Law config per polity**: `law.death` and `law.fine_share` are not world constants but properties of
   a society's legal code; move them to `Country.law: LegalCode` generated by the society subsystem, with config
   only providing priors.
9. **[NEW] Fingerprints**: one canonical hash (BLAKE2b-128 of canonical JSON) for every record via a
   `Fingerprint` trait, used by scene logs, planet handles and caches.
10. **[NEW] ItemAt as an enum** with the Python string grammar only as its Display/FromStr form.
11. **[NEW] Leader succession and order expiry** as tiny pure functions in contracts (they are pure data rules):
    `acting_leader(group, states) -> Option<ActorId>` and `order_active(order, now) = order.until == 0 || now <= order.until`.
12. **[NEW] Wade level function** in contracts (pure, uses BODY_FRACTIONS + config swim_depth_frac), so body, space and
    fight stop re-deriving it.
13. Replace Python lazily-loaded module `__getattr__` tricks and runtime `missing()` checks with plain Rust modules
    and traits.

---

## 9. Dropped (deliberately not specified) and why

* `role.py` — builds a Russian one-line LLM system prompt and validates it (no digits, no Latin, forbidden words).
  Pure LLM prompt plumbing.
* `say_filters.py` + `say_filters.json` — regex tables to clean LLM replies (Latin letters, markup). LLM-only.
* `calls.py` — model-call statuses (ok / no_answer_net / no_answer_budget / bad_answer), batch size, voice re-asks,
  gate share, crowd tiers. LLM-only; the only mechanic hidden here ("which tiers are simulated cheaply") is kept as
  `CastTier` level of detail.
* `talk.py` — conversation feed window sizes, reply-repeat thresholds (difflib 0.8), over-budget reply truncation
  modes, urge weights, Russian feed phrases and addressee words. Kept as mechanics: `Volume`, hearing+understanding
  levels (`HearLevel` × `Understand`), addressee groups (All/Own/Unit/Others), "speech longer than breath budget is
  cut by the world" (the `world` truncation mode is the physical one — keep it in body speech), speak-desire as
  ordinal `Intent.speak`.
* `stage.py` LLM parts — prompt BLOCKS, ASK_ROLES, CharInput, CanLine words, Attempt, CheckIssue/ISSUE_CODES,
  IntentParser, SELF_LYING_LINE / HAND_* Russian line templates, MANNER_WORDS Russian lexicon, FREE_VERB,
  SceneSpec.conversation/live flags, END_KINDS gate_defer/gate_stop, ScenePorts dict glue, Moment.world_line /
  seen_lines prose. Mechanics kept in §3.16.
* `owner_list.py` — static AST scanner that finds owner keys across the code base; replaced by the typed config.
* `zones.py` — directory ownership and build order; replaced by the crate graph.
* `first_life.py` canon (`FirstLifeSpec` defaults: the heroine's name, sex, age, 2026, earth) and its "no future words"
  test; replaced by `GenesisSpec` without canon. The sum checks are kept.
* `perception.BARRIER_WHERE / BEARING_KEYS` Russian strings — kept only as enum variants.
* `space.DIST_WORDS` Russian distance words — kept as `DistBand` keys; words are presentation.
* `world_acts.MERGE_MODES` ("off", "pilot", "book") and LEGACY_WHAT (route, contact, compute, remote, gift) —
  book-pipeline modes and legacy handlers.
* `test_contracts.Sealed.test_no_law_words` (banned-word list for book plot words) and
  `test_agents_do_not_load_contracts` (book agents package isolation) — book bureaucracy.
* `pipeline.*`, `stage.*`, `talk.*`, `calls.*`, `pilot.*`, `checks.*` owner keys (47 + 8) — LLM pipeline and
  Russian name-case matching for reply checking.
