# W1 — World core & life: the World facade, clock, people state, daily life loop, homes, gear, polity, law, sky, languages, memory, snapshots

Source reverse-engineered (Python, read-only): `sim/world/{engine,modes,assembly,lifecycle,place,presence,contacts,body,anchoring,
people,people_state,people_state_origin,life_day,life_daily,life_agents,life_body,life_mind,life_ties,life_space,life_items,
life_body_acts,life_acts,act,act_setup,act_state,acts_route,judge,effects,catalog_base,catalog_body,guests,witness,captive,
society_world,snapshot,memory,world_data,world_built,world_gear,world_homes,world_hooks,world_langs,world_law,world_names,
world_polity,world_sides,world_sky,world_space,world_text,world_work,plan_draft,motion_draft,target_case,role_world,
hazards_wide,scene_copy,scene_weather}.py` plus the tests in `sim/world/tests/` and the callers `links.py`,
`link_worlddata.py` where needed to understand the daily loop.

Notation: **[NEW]** = invented for the Rust design (not in Python). **[PY-BUG]** = defect or inconsistency found in
Python. **[CANON]** = book/heroine-specific behaviour that the pure engine drops or generalises. Everything unmarked is a
faithful description of Python behaviour. Russian identifiers that are load-bearing in Python are quoted once and given
an English/Rust name that is used afterwards.

Sibling specs referenced: s01 (contracts: ActionRequest/Cost/Ruling/Verdict/Outcome, Plain, effects, hooks, WorldConfig
"owner decisions"), s02 (core hashing, time base, Record/WorldLedger, cosmos), s03 (planet, life/species), s04 (society:
political map, polity history, muster, law, kin), s05 (names), s10 (hazards, scene, fight), s11 (acts framework),
p3 (clock/tides, sky), p4 (weather), p6 (skill checks). Subsystems not yet specced that this one calls are named by
their Python package: `sim/body` (needs, starvation, bleeding, healing, illness, intox, thermal, locomotion, exertion,
profile), `sim/mind` (mood, skills, traits), `sim/person` (jobs, money, things, verbs, ties, gear, household, languages,
literacy, exchange, obligations, work, appraisal), `sim/agency` (choose, schedule), `sim/space` (places, whereabouts,
travel, transport, items, public, residents, layout*, built*, daylight, environment, wild), `sim/knowledge`.

---

## 0. Python -> Rust vocabulary (read first)

| Python | Meaning | Rust name in this spec |
|---|---|---|
| `World` (mixins Contacts, Body, Place, Presence, Lifecycle, Snapshot, Act, People, WorldMemory) | the facade object | `World` (one struct, sub-modules, no mixins) |
| "героиня" / `"hero"` / `HEROINE = "heroine"` | the single privileged, externally driven person | **no privileged actor**; a `PersonId` may be flagged `controlled`; the *focus* (place simulated at fine LOD) is a separate concept |
| `contacts` (dict id -> {name, species, born, dies, alive, planet, settlement, relation[, sex]}) | acquaintances of the heroine; the only persistent NPCs | `Person` records in `World.people` (`PersonCore`) |
| `people_state` "who" sections body/mind/econ/ties/plan(+card,langs,literacy) | per-person simulation state, created by `World.live()` | `Person { body, mind, econ, ties, plan, card, langs, literacy }` - always present |
| "golden" mode vs "full" mode (`modes.enable()`) | regression-frozen minimal build vs the complete build | **only the full build exists**; golden-only numeric variants are listed where they differ, for reference |
| `act_setup.PLUGS` (dicts with keys catalog/laws/handlers/facts/price/after/start/sheet/stepper) | plug-in assembly of the action pipeline | static `ActionSystem` built from a fixed ordered list of modules (trait `LifeModule`) |
| `effects.HOOKS` (global dict name -> callable) | late-bound ports to other subsystems | trait objects / direct calls resolved at compile time |
| `world_data` (dict on the world, "only full build") | wars, musters, drafted, law cases, jobs, trail, gear registry, hazards, gaps | typed fields of `World` |
| `world_data.gap(world, text)` | "data was missing here" journal, deduplicated strings | `World.gaps: BTreeSet<GapCode>` + `Event::Gap` |
| `owner.proposed/owner.owner(key)` | tunable constants awaiting a human decision | `WorldConfig` fields with the proposed defaults (s01 3.19) |
| `Record` (SQLite hash-chained event log + snapshots), `world.log(kind, **data)` | journal | `EventLog` sink trait (s02) |
| `links.py` registry (`link_*.py`: install/daily/scene_start/...) | glue modules discovered by name | explicit ordered `daily` pipeline (3.15) |

One Python world = one planet anchor + one heroine. The pure engine generalises: **a `World` simulates one planet region
set (settlements of one planet) with any number of persons**; the reincarnation journey along the "space tube" is
[CANON] and dropped (see 3.34 and section 9).

---

## 1. Purpose and scope

This subsystem is the **integration core**: it owns the world clock, the roster of persons and their persistent state,
the per-settlement social fabric derived on demand (homes, addresses, place graph membership, item registry, languages,
allegiance), the bridge from the long-term polity history into day-to-day life (wars -> muster -> draft -> squads, law
cases -> guard -> court -> punishment, job attendance), the daily upkeep loop (bodies: blood, wounds, illness, reserves,
water; ties decay; memory upkeep; hazards in other settlements), the autonomous NPC scheduler, the world-level action
entry point (judge -> roll -> handler -> after-effects -> log), and save/restore (snapshot, fingerprint, change ledger,
save points, rollback).

It simulates, concretely:

1. **Time**: an integer minute clock (`MINUTES = 525600` per year), local solar time per longitude and planet day
   length, calendar-year map refresh, step-size-independent skipping.
2. **Persons**: birth/death times, lifespans, where they live, sections body/mind/econ/ties/plan, guests materialised on
   demand (building residents, couriers, mustered soldiers), derived ancestry/birthplace/people/native languages.
3. **Daily life**: NPCs pick actions from a schedule + need-urgency utility, walk between home and work on the place
   graph, eat/drink/sleep/work/rest/talk/wash, earn salary, pay rent; bodies bleed, heal, get infected, dehydrate,
   starve; relationships drift and decay.
4. **Household & material world glue**: addresses, who lives with whom, building choice from local raw materials, tech
   and household economy, household stock, an item registry with body slots synced from inventory counters, daylight
   factor of rooms.
5. **Polity glue**: country of a person, wars of that country, settlement muster, conscription of eligible persons,
   squad formation with ranks and kit, war score from skirmishes, stance (own/enemy/stranger) between two persons.
6. **Law glue**: offences recorded by actions -> report -> guard -> detention -> court next local day -> sentence.
7. **Sky/weather glue**: build the clock-tide system for the planet, sky and outdoor illuminance at a point and minute,
   weather history window, outdoor environment for insensible water loss.
8. **Persistence**: full state snapshot as plain data, stable 128-bit fingerprint, version stamping, stable entity ids
   promoted on first significant event, exact edits near the focus, folded summaries far away, sealing the past, save
   points and rollback branches.

Not simulated here (owned elsewhere, only called): planet/climate, species, political history, scene micro-simulation
(41x41 cells of 10 m), fight, perception, physics of the body, skill checks, name generation, knowledge ledger.

---

## 2. Data model (Rust-like sketches)

Conventions: all persisted numbers that Python keeps as ints stay integers (minutes, kcal, ml, permille, currency
units) so the fingerprint never depends on float rounding. Maps are `BTreeMap` (Python sorts keys before every dump).
Years are `f64` only at subsystem boundaries (cosmos/society APIs); the clock itself is `i64` minutes.

```rust
pub type Minute = i64;                 // absolute world minute; year = minute / 525_600
pub const MINUTES_PER_YEAR: i64 = 525_600;          // sim/core/timebase.MINUTES (365 d * 1440)
pub const UNIVERSE_AGE_Y: f64 = 1e13;               // end of the time scale (only used by the dropped journey)
pub const SAVE_FORMAT: u32 = 9;                     // Python memory.SAVE_FORMAT. [NEW] (DECISIONS.md 41) Rust: we_world::engine::SNAPSHOT_FORMAT, on the enclosing snapshot; WorldState has none

pub struct PersonId(pub SmolStr);      // Python: "hero", first-home kin ids ("mother","father","son",...,"neighbor",
                                       // "landlord"), met creatures "c"+16hex, guests "g"+16hex, residents
                                       // "res.<building>.<flat>.<n>", mustered "muster:<seed>:<sid>:<i>",
                                       // virtual ancestors "anc:<id>:<path of m|f>"
pub struct SettlementId(pub u32);      // index into PoliticalMap.settlements for the map of the current tech tier
pub struct Site { pub cell: u32, pub nth: u16 }     // tier-independent place of a settlement: planet cell + ordinal in cell
pub struct CountryId(pub u32); pub struct ProvinceId(pub u32);
pub struct PlaceId(pub SmolStr);       // node of the settlement place graph (sim/space/places)
pub struct ItemId(pub SmolStr);        // "<spec>#<n>" in the item registry

/// The world facade state. Everything here is serialised unless marked cache.
pub struct World {
    pub seed: i64,
    pub clock: Minute,
    pub planet: PlanetRef,                 // Python self.ref
    pub map_year: f64,                     // year the starting political map was built for (constant per world)
    pub focus: Focus,                      // Python: point/spot/route/scene/roster of the heroine
    pub people: BTreeMap<PersonId, Person>,
    pub death_due: BinaryHeap<Reverse<(OrderedF64 /*dies, years*/, PersonId)>>,  // cache rebuilt on load
    pub act: ActState,
    pub store: SocietyStore,               // Python world._society_link
    pub data: WorldData,                   // Python world._world_data
    pub knowledge: KnowledgeLedger,        // per-person facts (sim/knowledge), dumped inside the snapshot
    pub gifts: BTreeMap<PlanetKey, Vec<TechGift>>,   // knowledge injected into this planet's history (3.5, body.teach)
    pub ended: bool,
    pub attacks: AttackLedger,             // [NEW] every blow of the scene fights (p6 8.1), never pruned (DECISIONS 42)
    // caches (never serialised, always re-derivable from seed + state):
    // day length, place graph + whereabouts registry [PY-BUG: registry events are state, see 7.14], homes plan,
    // buildings, slope, daylight, provinces/origin, polity model, sky system, weather history rows, map overlays
    // [NEW] (DECISIONS 29) Rust saves the place graphs in use while the state has moved on from them (3.21.1)
}

pub struct Focus {                         // where the fine-grained scene is, Python ScenePoint + scene glue
    pub point: ScenePoint,                 // s01: ref, year, lat, lon, cell, biome, elev_m, t_mean_c, is_land,
                                           //      settlement_id, settlement_name, country_id, tech, local_people ...
    pub roster: Vec<SpeciesCount>,         // species living in point.settlement
    pub spot: Option<[f64; 2]>,            // metres inside the 410 m scene patch where the focus body stands
    pub route: Option<Route>,              // pending straight walk
    pub scene: Option<SceneRun>,           // open scene (owned by the scene subsystem; dumped via its port)
}
pub struct Route { pub bearing_deg: f64, pub left_m: f64 }   // bearing: 0 = east (+x), 90 = north (+y) (math convention)

pub struct Person {
    pub core: PersonCore,
    pub body: Option<BodyState>,           // None = not simulated (Python: section empty, profile unknown)
    pub mind: MindState,
    pub econ: Option<Econ>,
    pub ties: BTreeMap<PersonId, Tie>,
    pub plan: Plan,
    pub card: Option<GuestCard>,           // only for guests materialised on demand
    pub langs: Vec<LangSkill>,             // refreshed daily (3.26)
    pub literacy: Option<u8>,              // 0..=3, None = world has no tech tier information
}

pub struct PersonCore {                    // Python contact dict (+ heroine BodyDraft)
    pub id: PersonId,
    pub name: Option<String>,
    pub species: SpeciesId,
    pub sex: Option<Sex>,                  // Python: only present when the names service is on
    pub born_y: f64,                       // world years (= t - age at creation)
    pub dies_y: f64,                       // scheduled natural death; overwritten with actual time on violent death
    pub alive: bool,
    pub planet: PlanetPath,
    pub settlement: SettlementId,
    pub relation: Option<Relation>,        // relation *to the genesis household head*; Python stores a Russian word
    pub controlled: bool,                  // [NEW] driven by an external controller instead of the NPC scheduler
}
// Python relation words: мать отец брат сестра бабушка дедушка муж партнёр сын дочь "двоюродная сестра" знакомый
// (met in a scene) сосед/соседка курьер коллега; ids of genesis kin are the English keys mother father brother sister
// husband partner son daughter neighbor landlord.

pub struct Plan {                          // people_state "plan" section (owner: scheduler + space + effects)
    pub busy_until: Option<Minute>,        // personal clock of an NPC: next minute it may act
    pub where_label: WhereLabel,           // Home | Work | Squad            (Python "дом" | "работа" | "отряд")
    pub goal: Option<Role>,                // last chosen role, or Squad
    pub at: Option<PlaceId>,               // mirror of whereabouts registry: place the person stands in
    pub transit: Option<Transit>,          // mirror of whereabouts registry: in-flight move (from, to, t0, t1)
    pub bike_at: Option<PlaceId>,          // where the person's bicycle is parked (None = at home)
    pub sec_carry: u32,                    // sub-minute remainder of action durations, seconds (0..59)
    pub squad: Option<SquadMembership>,
}
pub struct SquadMembership { pub unit: String /* "<enemy>:<k>" */, pub rank: Rank, pub leader: PersonId,
                             pub enemy: CountryId, pub kit: bool }
pub enum Rank { Private, Sergeant, Captain }   // Python ("рядовой","десятник","сотник")
pub enum Role { Sleep, Eat, Drink, Work, Rest, Talk, Wash }      // sim/agency.ROLES

pub struct BodyState {                     // people_state "body"; formulas live in sim/body, this is the storage contract
    pub sleep: SleepAnchor,                // {asleep: bool, since: Minute, s0: i32}
    pub food: Anchor<i32>,                 // {m, kcal}
    pub drink: Anchor<i32>,                // {m, ml}
    pub spent_met: i64, pub pain: i32,
    pub wounds: Vec<Wound>, pub ill: Vec<Illness>,
    // daily-upkeep keys (life_daily):
    pub daily_m: Option<Minute>,           // last minute the daily integrator reached
    pub reserves: Option<Reserves>,        // fat/protein/glycogen/water_def_ml ... (sim/body/starvation), f64
    pub blood_lost_l: f64, pub rbc_lost_l: f64,
    pub blood_drank_ml: Option<i32>,       // water drunk since the blood loss began
    pub intake: Intake,                    // {kcal, ml, met?} accumulated since the last reserves step
    pub sweat_ml: i32,
    pub onscreen_m: Option<Minute>,        // last minute this person performed any action
    pub diuresis_t: Option<Minute>,        // last alcoholic drink already charged against body water
    pub scene_held: bool,                  // an open scene owns wounds/blood right now -> daily loop must skip them
    pub scene_body: Option<SceneBodyCarry>,// drinks[], doses[] left by the last scene (poison/diuresis bookkeeping)
    pub upkeep_day: Option<i64>,           // knowledge upkeep day counter (Python: only on the heroine's body) 
}
pub struct MindState { pub skills: BTreeMap<Skill, i32>, pub marks: Vec<Skill>, pub mood: MoodAnchor /* {m,p,a} */,
                       pub stress: StressAnchor /* {m,v} */, pub events: Vec<MindEvent> /* {m, kind, who, weight} */ }
pub struct Econ { pub cash: i64, pub things: BTreeMap<String, i32>, pub home: HomeTerms /* {housing, rent, paid_to} */,
                  pub job: Job, pub due: Vec<Due> /* {kind, day, amount} */ }
pub struct Job { pub occupation: Option<String>, pub workplace: Option<String>, pub income: i64, pub shift: Option<[i32; 2]>,
                 pub days: i32, pub years: Option<f64>, pub state: JobState /* Active | Fired */ }
pub struct Tie { pub close: i32, pub trust: i32, pub last_m: Minute,           // -100..=100
                 pub fear: Option<ScaleAnchor>, pub respect: Option<ScaleAnchor>, pub grudge: Option<ScaleAnchor>,
                 pub debt: Option<ScaleAnchor> }
pub struct LangSkill { pub lang: LangKey /* "<seed>-L<k>" */, pub level: LangLevel /* Native|Fluent|Daily|Words */,
                       pub accent: Accent }

pub struct GuestCard {                     // guests.py card
    pub source: GuestSource,               // Resident | Contact | Courier | Muster
    pub relation: Option<Relation>, pub sex: Option<Sex>, pub species: Option<SpeciesId>,
    pub age: Option<f64>, pub age_band: Option<AgeBand>,     // Working ("рабочий") | Retired ("пенсионный")
    pub home: Option<FlatRef>,             // {building, flat}
    pub settlement: Option<SettlementId>,  // muster: home settlement of the record
    pub work: Option<CardWork>,            // {occupation, workplace, income_permille, job: copy of econ.job}
    pub unit: Option<String>, pub rank: Option<String>, pub gear: Vec<String>, pub way: Option<LevyWay>, // muster only
    pub name: Option<String>, pub alive: bool,
    pub unset: Vec<CardField>,             // fields the engine could not derive (Name, Species)
}

pub struct ActState { pub n: u64, pub keys: BTreeMap<String, u64> }   // action counter + last 256 idempotency keys

pub struct SocietyStore {                  // society_world._wstate
    pub obligations: ObligationStore,      // sim/person/obligations
    pub captives: BTreeMap<PersonId, CaptiveStatus>,
    pub law: Vec<RawCase>,                 // {minute, event, steps} as produced at the moment of the offence
    pub engagements: Vec<EngagementRecord>,
    pub gaps: Vec<String>,
}
pub struct CaptiveStatus { pub actor: PersonId, pub captor: String, pub side: String, pub since_m: Minute,
    pub state: CaptiveState /* Asked | Held | Free */, pub disarmed: bool, pub bound: bool,
    pub guarded_by: Vec<PersonId> /* sorted, unique */, pub ended_by: String /* "" | "escape" | "release:<by>" */ }

pub struct WorldData {                     // world_data._new()
    pub polity: Option<PolityNow>,         // {year, country, settlement, wars: [CountryId], army, laws, since: {enemy: day}}
    pub musters: Vec<MusterNotice>,        // {day, enemy, settlement, size, short, units, people_n, way}
    pub drafted: BTreeMap<PersonId, Drafted>,   // {day, enemy}
    pub war: BTreeMap<(CountryId, CountryId), WarTally>,    // key "a-b": {score: f64 (6 dp), army: {country: losses}}
    pub seen_eng: usize, pub seen_law: usize,  // cursors into store.engagements / store.law
    pub cases: Vec<LawCase>,
    pub jobs: BTreeMap<PersonId, WorkRecord>,  // sim/person/work job: strikes, warnings, state
    pub trail: BTreeMap<PersonId, Vec<TrailRow>>,  // {settlement, from_t (years)} - where the person has lived
    pub gear: ItemRegistry,                // {items: {id: Item}, next: n}  (sim/space/items)
    pub gear_hands: BTreeMap<ItemId, HandMove>,    // unfinished draw/stow moves
    pub home_stock: BTreeMap<Address, Vec<StockRow>>,   // household stock already placed, per address
    pub hazards: HazardStore,              // owned by the hazards glue; this spec touches wide/damage/displaced/gear_done/told
    pub acts: ActsStore,                   // traces, log, made, process, met, n  (life_acts.store; STORE_KEY)
    pub gaps: Vec<String>,
}
pub struct LawCase { pub n: u32, pub minute: Minute, pub event: OffenceEvent, pub settlement: SettlementId,
    pub steps: Vec<LawStep> /* {step, after_min: Option<i64>, who: [..], what: String} from society::law::consequences */,
    pub done: Vec<LawStepKind>, pub held: bool, pub held_day: Option<i64>, pub sentence: Option<String>,
    pub fine: Option<i64>, pub death: bool, pub closed: bool }
pub struct HomeRec { pub address: Address, pub housing: HousingKind, pub settlement: SettlementId,
    pub with_head: bool, pub holders: Vec<PersonId> /* who holds keys */, pub moved: Option<Moved /* {day,cause,from} */> }
```

### 2.1 Action-system records (world level)

`ActionRequest { actor, verb, target?, using[], args, versus?, key, forced }`, `Cost { minutes, effort(kcal), things[],
money, seconds }`, `Ruling { code, reason, shift, modifier }`, `Verdict { ok, code, law, reason, cost?, check? }`,
`CheckSpec { skill, difficulty, modifier, advantage, disadvantage, tool, versus_skill }`, `Outcome { done, n, verdict,
check, degree, cost, effects, event, seq }` are defined in s01 3.3. `DIFFICULTIES = routine < easy < average < hard <
very_hard < extreme`; `DEGREES = 3,2,1,-1,-2,-3,-4`.

```rust
pub struct CatalogEntry {                  // judge.ENTRY_KEYS + OPTIONAL_KEYS
    pub handler: Option<HandlerId>,        // None = pure check, world unchanged
    pub scene_action: Option<SceneAction>, // must be allowed by the open scene (only when a scene is open)
    pub species_action: Option<SpeciesAction>, // species.can(kind, action): Run | Swim | Write ("бег","плавание","письмо")
    pub skill: SkillSpec,                  // None | Fixed(Skill) | FromArgs ("*")
    pub difficulty: Difficulty,            // default; args["difficulty"] overrides only when skill is FromArgs
    pub contest: Option<Contest>,          // StealthVsAttention | LieVsInsight | ForceVsForce
    pub versus_skill: Option<Skill>,
    pub place: Option<PlaceCheck>,         // Trip | Compute  (pre-checks)
    pub target_kind: Option<TargetKind>,   // Person | Place | Item | Door
    pub needs: Option<Needs>,              // {hands, posture, reach, medium, item, place_kind}
    pub duration_key: Option<DurationKey>, // key into sim/body/timing.action_seconds
    pub actors: Option<ActorsAllowed>,     // [CANON] "hero" | "any" - dropped in Rust
}
pub struct Effect { pub who: PersonId, pub what: EffectKind, pub key: String, pub delta: Value }   // s01 3.17
pub struct Facts { /* 20 fields, see 3.7.2 */ }
pub struct Law { pub name: &'static str, pub f: fn(&CatalogEntry, &Facts) -> Option<Ruling>, pub hidden: bool, pub will: bool }
```

---

## 3. Algorithms

Hash primitives used below (s02): `h64(parts...)` = first 8 bytes (big-endian) of `blake2b-8(json.dumps(parts,
ensure_ascii=False, separators=(",",":")))`; `unit(parts...) = h64 / 2^64`. Three *other* ad-hoc hashes exist in this
subsystem and must be reproduced only if bit-compatibility with Python is wanted (the Rust design unifies them, 8.3):

* `_u(parts...)` (world_homes, people_state_origin): first 8 bytes of `sha256("\x1f".join(str(p)))` / 2^64;
* `jobs.h(parts...)`: first 8 bytes of `sha256("\x1f".join(repr(p)))` as integer;
* `guests._hex(parts...)`: hex of `blake2b-8("|".join(str(p)))`; `choose._hash`: sha256 of `"|".join(str)`, 8 bytes.

### 3.1 Time base and local time

* `t_years = clock / 525600`. `advance(years)` = `advance_minutes(ceil(years * 525600))`; years must be a finite
  non-negative number.
* **Day length** `day_hours(world)`: `planet.card().planet.solar_day_h` if finite, > 0 and the planet is not tidally
  locked, else **24.0**. Cached per planet path. `day_minutes = max(1, round(day_hours * 60))`.
* **Local time** (same formula as the scene's daylight): with `span = day_hours * 60` (float) and focus longitude
  `lon` in degrees: `total = m / span + lon / 360`;
  `local_minute(m) = min(floor(frac(total) * span), day_minutes - 1)` (0 = local midnight);
  `local_day(m) = floor(total)`.
  Test: lon 90, 24 h day: m = 1079 -> (1439, day 0); m = 1080 -> (0, day 1). Between lon 0 and lon 180 local minute
  differs by exactly 720 (mod 1440) at any clock.
  [PY-BUG] the longitude is always the *focus* longitude, also for persons living in other settlements.
* **Week**: 7 local days; `week_of(seed) = jobs.h(seed, "week") % 7`; workday iff `(local_day + week_of) % 7 < 5`.
* **World epoch for seconds** (life_acts): `epoch_min = round(track.t0 * 525600)` = the clock at world creation.
  `now_s = (minute - epoch_min) * 60 + scene_fraction_seconds`. Reason: absolute seconds (~4.35e17) have 64 s float
  granularity; differences from the epoch are exact. Rust: keep times as `i64` minutes + `u16` milliseconds, no epoch
  trick needed.

### 3.2 World creation (genesis)

Python creates "the first life" [CANON: 25-year-old human woman, modern tech, Earth-like]:

1. `ref = cosmos.first_world(seed, spec)`; `conditions = cosmos.conditions(ref)`.
2. **Choose the starting year** (`_first_moment`): `snapshot = cosmos.snapshot_year(ref)`;
   `block = polity.BLOCK_YEARS = 2000`; `base = floor(snapshot / block) * block + 1400` (`FIRST_BLOCK_YEAR = 1400`:
   "countries have formed, the cycle change is far"); if `base < snapshot` add one block. Try up to `FIRST_TRIES = 8`
   candidate years `base + attempt * block`: build `biosphere = life.first_biosphere(conditions, spec, year)` and
   `(political, home) = society.first_home(planet, conditions, biosphere, spec, year)`; accept the first where the home
   point has a country and `first_home_errors` is empty; a `ValueError` from `first_home` just moves to the next
   attempt; all fail -> error "no suitable place".
3. `clock = ceil(year * 525600)`. Consistency checks: `population_errors(political)` and `first_home_errors` must be
   empty.
4. Starting body: `life.first_body(spec)` with `span_years = span_of_first(seed, age)` (3.4).
5. `point = home.point`, `map_year = year`, `roster = political.settlements[home.city_id].species`.
6. For every person of the home (`home.people`: id, name, relation, settlement_id) compute age/span by
   `contact_years` (3.4) and add a person record: `born = t - age`, `dies = t + max(0, span - age)`, planet = this
   planet, push `(dies, id)` on the death heap. Sex (only with names on): `society.person_sex(seed, id, relation)`.
7. Knowledge: new ledger; ingest the starting facts of the household head (`first_life_rows`: self.*, home.*, work.*
   topics) - mechanism kept (every genesis person [NEW] gets their own starting facts), content is s-knowledge.
8. Log "start", commit (snapshot).

Rust [NEW]: `World::genesis(seed, GenesisSpec)` (s01 4.2) does the same for an arbitrary household spec, and may seed
several households/settlements. The year-selection rule (1400 years into a 2000-year block, up to 8 blocks forward) is
kept as the default `GenesisSpec::year = Auto`.

### 3.3 `advance_minutes(minutes)` - the master loop

Input must be a non-negative integer. With `start = clock`, `end = clock + minutes`:

```text
while focus_alive and clock < end:
    death = natural_death_minute()                    # 3.4
    left  = min(end, death) - clock
    if scene open and left > MAX_STEP (1440):         # long skip: leave the scene, reopen afterwards at the same spot
        keep_spot(); scene = None; reopen = true
    if scene open:
        before = scene.minute; at = scene.focus_xy()
        rows = scene.step(min(left, WALK_CHUNK=10) if route else left)   # scene advances minute by minute
        clock += scene.minute - before
        knowledge.ingest(rows)                        # what was noticed in the scene
        log("scene", minutes, scene fingerprint, noticed = len(rows))
        scene_deaths()                                # known persons that fell in the scene die in the world now
        settle_deaths()                               # 3.4
        if not scene.body_alive(): return die(scene.fatal.cause)
        follow_route(at)                              # 3.5.4
    else:
        moved |= skip_walk(left)                      # 3.5.5
        clock += left
        settle_deaths()
    if clock >= death: return die("lifespan")         # Python cause string "срок тела"
event = daily_tick(start)                             # 3.15 (full build only); returns a death event of the focus person
if event: return event
record_path()                                         # [CANON] star fly-by log
if focus alive and (moved or floor(t) != floor(point.year)): refresh_place()      # 3.5.2
if reopen and focus alive: enter()                    # reopen the scene
commit()                                              # one snapshot per call
return None
```

Properties (tests `test_skip_does_not_depend_on_steps`, `test_same_seed_same_world`): outside a scene the clock, the
map and the fingerprint do not depend on how the interval is split (`advance(10.0)` == 4 x `advance(2.5)`); inside a
scene random encounters *do* depend on the split (documented, accepted).

### 3.4 Lifespans and deaths

* `hero_age = body.age_years + (clock - body_started) / 525600`.
* `natural_death_minute = body_started + ceil((span_years - age_years) * 525600)`.
* `span_of_first(seed, age) = max(45 + unit(seed,"first-span") * 45, age + 1 + unit(seed,"first-rest") * 20)` years.
* `contact_years(seed, id, relation)`: key `k = (seed, "first-contact", id)`; age range by relation:

  | relation | age lo..hi (years) |
  |---|---|
  | mother 45..60 | father 46..66 |
  | brother, sister 16..40 | grandmother 66..88, grandfather 68..90 |
  | husband 24..40, partner 23..40 | son, daughter 1..6 |
  | cousin (f) 18..40 | anything else 22..62 |

  `age = lo + (hi - lo) * unit(k,"age")`; `span = max(age + 1 + 10 * unit(k,"rest"), 58 + 34 * unit(k,"span"))`.
* A creature met in a scene (`meet`) becomes a person with `age = info.age`, `span = age + years_left` (from the scene),
  relation "acquaintance".
* `settle_deaths()`: pop the heap while `dies <= t`; if the person is alive and its `dies` still equals the heap entry
  (lazy deletion), set `alive = false` and log `person_died{who, at}` with `year = floor(dies)`. Persons die at any
  distance (other settlements, other planets [CANON]).
* `scene_deaths()`: for each known person id in `scene.fallen()`: `alive = false, dies = t`, log with `in_scene`.
* `apply_deaths(rows)` (daily loop and scene): rows `{who, cause}`; duplicates and already-dead skipped; a registered
  person -> `alive = false, dies = t`, log `person_died{who, at, cause}`; a guest (no core record in Python) ->
  `card.alive = false`; the focus person -> `World::die(cause)` after all others are processed.

### 3.5 Place: map, refresh, travel, walking

#### 3.5.1 Political map by calendar year
`map_year_now()`: if `floor(t) == floor(point.year)` use `point.year` (keeps the fractional year the point was built
for), else `floor(t)`. The map is a pure function `society.first_map(planet, conditions, biosphere, spec, map_year,
year)` (genesis planet) or `society.political_map(planet, conditions, biosphere(year), year, gifts[planet])` (others),
then **overlaid** with ledger edits (3.32.3). "The map is computed per calendar year so the result does not depend on
step sizes."

#### 3.5.2 `refresh_place()`
When the calendar year changed or the body walked: recompute the map for the new year; if there is no map (no
biosphere) set `point.year = year, local_people = 0, roster = []`. Otherwise `move_people(new_map)`, then
`point = society.point_at(planet, map, point.lat, point.lon)` and `roster = map.settlements[point.settlement].species`.

`move_people(new_map)`: settlement *indices* are only valid for one tech tier; a settlement's stable identity is its
`Site = (cell, ordinal within the cell)` (`sites(map)`: walk settlements in order, counting per cell). For each person
on this planet: if its old site still exists in the new map, set `settlement` to the new index; else move it to the
nearest settlement (`point_at` of the old settlement's lat/lon).

#### 3.5.3 `travel_to(settlement)`
`trip = society.trip(planet, map, point, settlement)` -> `{km, minutes, mode}` (rail if the tech tier has rail, else
on foot; error "unknown place" (KeyError) / "no dry route" (ValueError, different landmass)). Leave the scene, clear
the route, `advance_minutes(trip.minutes)` (real time passes; the body may die on the way -> return that event). Then
place the focus at the target settlement (`point_at(target.lat, target.lon)`), `spot = None`, update roster, log
`trip{to, mode, minutes}`, commit, return `{km, minutes, mode}`.

#### 3.5.4 Walking inside scenes (`go`, `follow_route`, `cross_patch`)
`go(bearing, metres)` opens the scene if needed, tells it to walk and stores `route = {bearing, left: metres}`. After
each scene step: `left -= distance moved`; if the scene body is still walking do nothing; else if `left <= 1.0` or
the patch edge cannot be crossed, clear the route.

`cross_patch(x, y)` with `SIZE_M = 410` (41 cells x 10 m), `EDGE_M = 6`, `a = radians(bearing)`:
`ex = +1 if cos a > 1e-9 and x >= SIZE_M - EDGE_M; -1 if cos a < -1e-9 and x <= EDGE_M; else 0`; same for `ey` with
sin/y. If both 0 -> blocked by an obstacle inside the patch (false). New geographic point =
`step_place(lat, lon, ex * SIZE_M, ey * SIZE_M)`; if not walkable (not land, or water == "sea") -> false. Otherwise
close the scene, set `spot = [clamp(x - ex*SIZE_M, 0.5, SIZE_M-0.5), clamp(y - ey*SIZE_M, 0.5, SIZE_M-0.5)]`,
recompute `point`/roster for the new lat/lon (map of `point.year`), reopen the scene and continue walking
(`go(bearing, left)`).

`step_place(lat, lon, east_m, north_m)`: `R = planet.radius_km * 1000`;
`lat' = clamp(lat + deg(north_m / R), -89.9, 89.9)`;
`lon' = wrap180(lon + deg(east_m / (R * max(0.05, cos(rad(lat))))))`.

#### 3.5.5 Walking without a scene (`skip_walk(minutes)`)
Only with a route. Speed and share of the day spent walking:
* full build: `speed = locomotion.speed_ms({age}, "walk") * 60` m/min; `share = travel.travel_day_share("on foot",
  day_minutes)[0]`;
* golden (reference): `speed = 70 m/min` (scene `SPEED.land`) x 0.5 if the body is an infant in its first year after
  capture (`phase == 0 and age < start_age + 1`) [CANON]; `share = 1/3` ("eight hours a day").
[Rust: the verb `travel` takes the walking speed of the person's own body on level ground (`action::level_ms`) and share 1/3;
who cannot walk is refused with `body.impossible` (DECISIONS.md 54).]

`distance = min(route.left, speed * minutes * share)`; `parts = clamp(ceil(distance / 500), 1, 64)`
(`SKIP_WALK_STEPS = 64`); march `parts` equal sub-steps of `(cos a, sin a) * distance / parts` via `step_place`; stop at
the first non-walkable point (then `route.left = 0`). `route.left -= walked`; clear the route when `<= 1.0`. If
anything was walked: update `point.lat/lon`, `spot = None`, return true (triggers `refresh_place`).

### 3.6 Presence in the scene and making acquaintances

* `scene request` = `SceneRequest(seed, clock, place_key, point, body, roster, contacts_here, spot)` where
  `place_key = "<planet path>/<cell>/<lat:.4f>/<lon:.4f>"`, body has the current age/stage/phase, and
  `contacts_here` = alive persons whose planet and settlement equal the focus point's
  (`ContactRef(id, name, species, age = t - born, span = dies - born)`).
* Deduplication on open (`_open_scene`): the scene regenerates its creatures from the formula; a creature that was
  befriended **in this same minute** would be generated again as a stranger. So: for each formula creature with a
  mind, compute `contact_id(creature.id)`; if that person exists, is in `contacts_here`, has the same species and
  `born == t - creature.age` (exact float equality [PY-BUG fragile]), then drop that person from the request's
  contacts, reopen, and tag the formula creature as `known = name, contact = id`. One person, one body in the scene.
* `contact_id(scene_creature_id) = "c" + hex(blake2b-8("<seed>|<planet key>|<creature id>|<clock>"))`.
* `meet(ref, name)`: `info = scene.befriend(ref, name)` -> `{id, species, age, years_left}`; if the creature already
  maps to a person return that id (no duplicate, name unchanged); else add a person (3.4), link ledger ids (3.32.2),
  `scene.bind(creature, person)`, log `met{who, name, species, place, settlement}`, commit. On failure the scene
  creature's "known" tag is rolled back.
* `enter()` opens the scene at the focus point if closed; `leave()` stores `spot` and closes; `perceive()` /
  `can_do(action)` delegate to the open scene (opening it).
* `character_view(limit = 40)` = `{memory: knowledge.view(person, t, limit), body: scene.perceive() or
  {self: {species, age: int, stage}}}` - **the observation boundary**: no laws, no record, no addresses, no lifespan
  (tests `test_slice_has_no_engine_fields`, `test_slice_has_no_future_or_laws`). Rust keeps this as the
  `Observation` API (4.3).

### 3.7 World-level action pipeline (`judge` / `act`)

`World.judge(request) -> Verdict` is a **pure probe**: never changes the world, never opens a scene.
`World.act(request) -> Outcome` = `run(world, request, commit = true)`.

#### 3.7.1 `run(world, request, commit, pm)`
1. Type check. If `request.key` is non-empty and already in `act.keys` -> `Outcome(done=false, n = remembered n,
   Verdict(false, "key.repeat"))`; nothing changes.
2. `entry = CATALOG.get(verb)`; `verdict = decide(entry, facts_of(world, request, entry), LAWS)`; if ok and price
   providers exist, `verdict.cost = sum of provider costs` (`Cost` addition: minutes+, effort+, things merged and
   sorted, money+).
3. Refused -> `Outcome(false, n = 0, verdict)`. **Refusals are not logged and do not consume an action number.**
4. `n = ++act.n`; if key non-empty remember `keys[key] = n` and evict the oldest (smallest n) beyond
   `KEEP_KEYS = 256`. This happens *before* the roll and the handler, so a snapshot taken inside the handler already
   knows `n` and a resume cannot re-roll.
5. Roll (only if `verdict.check`): dice source `source_of(seed)`, roll key `key_of(n, "a")` (p6).
   * contest entry: `CONTESTS[contest](my_sheet, other_sheet, src, key, args)` with args
     stealth: `signal`, `active` (default false); lie: `plausibility` (0), `evidence` (0); force: none. The actor's own
     degree is read from the sub-result `hide` / `lie` / `a_check` if it is a check, else None.
     [PY-BUG] law shifts/modifiers of the verdict's CheckSpec are ignored for contests.
   * plain check: `check(sheet, skill, src, key, difficulty, tool, advantage, disadvantage, modifier)` -> degree.
6. Handler (`_carry`): `handler(world, request, roll_result) -> (effects, event[, spend: Cost])`.
   `KeyError` -> failure verdict `("handler.<verb>", "no such: <key>")`; `ValueError` -> `("handler.<verb>", message)`;
   other exceptions propagate. No handler -> no effects.
7. `cost = Cost(minutes = clock_after - clock_before) + spend`.
8. Forced move (`request.forced` or `args.forced == true`): append effect `{who: actor, what: "forced", key: "move",
   delta: true}`.
9. If the handler succeeded: run every module's `after(world, request, entry, normalised effects, cost) -> (more
   effects, extra Cost?)` in module order; effects and cost accumulate.
10. Log one row `action{n, actor, verb, target, using, args, key, done, code, cost, check, degree, effects, event
    [, pm][, forced]}`; cost row = `{minutes}` plus `effort`/`money`/`things` only when non-zero. Commit if asked.
11. Return `Outcome(done = handler ok, n, verdict, check, degree, cost, effects, event, seq)`.

A failed handler *does* consume `n` and *is* logged with `done = false` (test `test_meet_unknown_is_outcome`:
code `handler.знакомиться`, n = 1).

#### 3.7.2 Facts (`facts_of`) - read-only world answers for the judge
| field | how it is filled |
|---|---|
| `ended` | world ended |
| `actor_known, actor_alive` | the controlled person: (true, alive); registered person: (true, alive); creature of the open scene: (true, creature.alive); else (false, false) |
| `actor_is_hero` | [CANON] actor == "hero" |
| `has_sheet` | `SHEET_OF(world, actor)` is not None (3.7.6) |
| `args, versus` | from the request |
| *(stop here if entry is None, world ended, actor dead or no sheet)* | |
| `versus_sheet` | contest entries: versus != actor and versus has a sheet |
| `scene` | entry.scene_action, scene open, actor is the focus person: `scene.can_do(action)` -> (ok, reason) |
| `target` | entry.skill: `compute_target(sheet, skill, difficulty)` (physics dict with `possible`, `reasons`); unknown skill -> `{possible:false, reasons:["skill.unknown"]}`; unknown difficulty -> None |
| `trip, trip_reason` | place == Trip: dry-run `society.trip`: "" ok / "unknown" (target not an int or KeyError) / "no_road" (ValueError) |
| `compute` | place == Compute: `compute_available()` [CANON] |
| `extra` | merged dicts of all modules' fact providers; a duplicate key from two providers is a programming error |
| `allow_all_actors` | [CANON] |
| `forced` | forced move |
| `target_known` | entry.target_kind: Person -> target != actor and target exists (controlled alive, registered alive, any person record, or alive scene creature); Place -> place graph knows the label; Door -> graph has the door; Item -> actor has it (true) else None; no target -> false |
| `species` | entry.species_action: `species.can(kind_of(actor), action)` (only humans have a kind table in Python) |
| `place_ok` | needs.place_kind: (true,"") when the person's place is unknown; else kind match ("room" = kind in {room, hall} with tag "home") -> (false,"wrong place"); closed now -> (false,"closed") |
| `needs_ok` | other needs: `item` -> must have it; `hands` -> species hands >= n; posture/reach/medium are arena matters (not checked here) |
| `using` | request.using: each named thing must be owned (count > 0); then `species.can_hold(kind, kg, held, items)` cumulatively with masses from the item mass table |

#### 3.7.3 `decide(entry, facts, laws)`
Laws run in order; **first refusal wins**; non-refusing rulings add up `shift` (difficulty steps) and `modifier`.
A hidden law's refusal is reported only as `code = "мир"` ("world"), reason "так не выходит" ("that does not work")
[keep as `Verdict::refused_hidden()`]. A forced move skips laws with `will = true`. After the laws: unknown verb ->
`verb.unknown`; no skill -> `Verdict(ok)`; else `check = CheckSpec(skill, difficulty, modifier, versus_skill)` shifted
by `shift` steps with clamping at both ends of DIFFICULTIES.

Base laws (order fixed: integrity, body, place; module laws follow in module order):

* **integrity**: `world.ended` | `actor.unknown` | `actor.dead` | `verb.unknown` | `target.unknown` (only when
  `target_known == false`) | `actor.sheet` | `actor.hero_only` [CANON] | for FromArgs skills `args.skill` (no skill
  named) and `args.difficulty` (unknown difficulty) | for contests `versus.none`, `versus.sheet`.
* **body**: `body.species` (species cannot), `body.scene` (scene forbids), `body.needs`, `body.using`,
  `body.<first reason>` when `target.possible == false` (reasons joined with ", ").
* **place**: Trip -> `place.unknown` / `place.no_road`; Compute with `compute <= 0` -> `place.no_compute`;
  `place_ok` false -> `place.kind`.
* **resources** (life_day, only for household verbs; first match wins): `actor.econ` (person has no economy),
  `body.exhausted` (exhausted level >= 5 and the verb is not one of eat/drink/sleep/rest), `args.value` (bad args,
  e.g. minutes out of range), `place.closed`, `cost.things` (lists what is lacking), `cost.money`.

`skill_of(entry, args)`: fixed skill, or `args.skill` for FromArgs. `difficulty_of`: `args.difficulty` only for
FromArgs, else the entry default ("average").

#### 3.7.4 Catalogue (verbs). Embed as a static table.
Base (Python block 3; handler ids in brackets; [CANON] = heroine-only mechanics):

| verb (Python) | Rust id | handler | notes |
|---|---|---|---|
| идти | `Go` | go | scene_action "walk"; args bearing, metres; effect route |
| знакомиться | `Meet` | meet | target = scene creature; args name; effect contact |
| ехать | `Travel` | travel_to | place = Trip; target = settlement id |
| ждать | `Wait` | advance_minutes | args minutes |
| проверка | `Check` | - | skill FromArgs; pure check |
| скрыться | `Hide` | contest_after | skill stealth, contest StealthVsAttention, versus attention |
| солгать | `Lie` | contest_after | skill deception, contest LieVsInsight, versus insight |
| бороться | `Wrestle` | contest_after | skill wrestling, contest ForceVsForce, versus wrestling |
| подключить вычисления / подключить связь / учить | - | connect_compute / connect_remote / teach | [CANON], see 3.34 |

Household verbs (life_day; handler "быт_<verb>"; numbers in `sim/person/verbs.VERBS`): eat, drink, sleep, wash, cook,
buy, work, rest, talk, pay (есть пить спать мыться готовить купить работать отдыхать говорить платить). Entry:
skill/difficulty from the verb row (only cook: craft/easy), everything else None.

Body & scene verbs (catalog_body; handler "тело_<verb>" calls port `HOOK_OF[verb]` with fixed params):

| verbs | port | fixed | entry fields |
|---|---|---|---|
| approach / step away / sidestep (подойти отойти "шагнуть вбок") | arena.move | mode toward/away/aside | |
| turn; kneel, sit, stand, lie (повернуться присесть сесть встать лечь) | arena.posture | facing turn / posture | stand: duration_key "встать" |
| gesture, nod, point, sign | signal | kind gesture/nod/point/sign | |
| strike (ударить) | fight.strike | | target Person, duration_key "удар" |
| grab, push, hold | fight.resolve | move grab/push/hold | target Person; grab & hold need hands 1 |
| drag out (вытащить) | fight.resolve | move drag | hands 1, duration_key "вытащить на 1 м" |
| carry (нести) | carry | | hands 1, scene_action "carry" |
| run | arena.move | mode run | species_action Run |
| swim / dive | arena.move | mode swim / dive | species_action Swim, needs medium water; dive duration_key "нырнуть" |
| take cover (прятаться) | arena.move | mode cover | |
| pursue | pursuit.chase | | target Person |
| climb over | arena.move | mode climb | hands 2 |
| break door | door_act | verb break | target Door |
| bandage / tourniquet | aid | kind bandage/tourniquet | hands 1, duration_key "перевязать"/"жгут" (self-aid allowed: no target_kind) |
| drink alcohol (выпить) | intox.drink | | hands 1 |
| surrender | fight.resolve | move surrender | |
| read / write | text.read / text.write | | write: species_action Write, hands 1 |

Space verbs (life_space; handler "место_<verb>"): open, close, lock, unlock, knock, ring, look out of window ->
port `door_act` (verb open/close/lock/unlock/knock/ring/look_out; target Door; duration keys "открыть дверь",
"закрыть дверь", "ключ в замке" (lock & unlock), "позвонить в дверь"; knock and look-out have no duration);
board / leave transport -> `transport.ride` (step board/leave); wait for transport -> `transport.wait`; buy ticket ->
`transport.ticket`; **go to place** ("идти в место", target Place, any actor) -> 3.21.5.

Item & exchange verbs (life_items; handler "вещь_<verb>"): take, put, hand over, throw, pick up, hide, put on, take
off, search, draw weapon, stow weapon -> port `item_act` (verb take/put/give/throw/pick_up/hide/wear/take_off/search/
draw/stow; hands 1 for take, hand over, pick up, put on, draw; duration keys "взять" (take, pick up), "передать",
"достать оружие"); give, sell, buy from person -> `exchange.transfer` (deal gift/sell/buy, target Person); lend,
promise -> `obligations.add` (kind debt/promise); repay -> `obligations.pay` (3.29).

Generic acts (life_acts): "действие" (no roll) and "действие с навыком" (skill FromArgs) -> handler `acts_do` (3.31).

Catalogue validation at build time (`act_setup.build`): duplicate verb = error; unknown place check = error; contest
without skill = error; entry shape via `entry_errors` (target_kind in {person, place, item, door}; needs keys subset
of {hands, posture, reach, medium, item, place_kind}; duration_key non-empty string). Tests: every handler named in
the catalogue exists; every contest exists.

#### 3.7.5 Handlers, time accounting, ports
Thin handler built by `hooked(verb, port, fixed)`: call `port(world, request, entry, {check: roll, fixed}) ->
HookResult {ok, effects, seconds?, minutes?, event?, reason, money, things}` (s01). No port -> `ValueError("no_engine")`
-> `done = false, code handler.<verb>, reason no_engine` (never "success without consequences"). `ok == false` ->
failure with the port's reason. `finish`:

1. normalise + validate effects (`who, what, key, delta`; `what` in the closed EFFECT_WHAT set, s01 3.17);
2. duration: port `seconds`, else port `minutes`, else `timing.action_seconds(actor, entry.duration_key, item)` where
   `item` = `args.metres` (number) | `args.how` (string) | first of `using` | None; NaN/negative -> error; infinite ->
   error "the body cannot do this";
3. if seconds known: append effect `{what: "time", key: "seconds", delta: round(seconds, 3)}` and convert with
   `minutes_of`:
   * person has a plan section: `total = plan.sec_carry + seconds; whole = floor(total / 60);
     plan.sec_carry = round(total - whole * 60)` [PY-BUG 7.9: integer rounding drops sub-second actions]; return
     `whole`;
   * otherwise (before people exist): `ceil(seconds / 60)`;
   * price estimates call it with `keep = false` (no write);
4. `spend_time(actor, minutes)`: [CANON] the heroine advances the world clock herself (`advance_minutes(minutes)`,
   returns its event, spend 0); any other person does **not** move the world clock: the minutes are returned as
   `spend.minutes` and added to that person's `plan.busy_until` by the scheduler. Minutes are never counted twice;
5. event: the port's event, or `{world: clock event, act: port event}` when both exist;
6. return `(effects, event, Cost(spent minutes, 0, sorted(things), money))`.

Legacy effect normalisation (`{"route": r}` -> `{who, what:"route", key:"route", delta:r}` etc.) is dropped in Rust
(effects are typed from the start).

#### 3.7.6 Character sheets (`SHEET_OF`)
A sheet is the input of skill checks (p6): `sheet(id, age, skills?, conditions?)`. For a person: age from the world;
skills and conditions merged from module sheet parts in module order - **skills: last module wins; conditions: the
highest level wins**. Parts: body -> `{conditions: {exhausted: level}}` when level > 0 (3.10); mind ->
`{skills: 17 skill levels}` (3.11). A person without state has no sheet (-> `actor.sheet`). Scene creatures that are
not persons have no sheet (test `test_actor_without_sheet`).

### 3.8 Module assembly order

Fixed order **body, mind, day (economy), ties, agents**, then (full build) space, items, body-acts, acts. The order
defines the order of laws and of `after` callbacks. Assembly errors: wrong plug shape, duplicate handler name (also
against the base handlers), two steppers.

Per-module contributions:

| module | catalog | laws | facts | price | after | start | sheet | stepper |
|---|---|---|---|---|---|---|---|---|
| body (life_body) | | | exhausted, body view | | needs -> body, effort | body section | exhausted | |
| mind (life_mind) | | | | | mood, skill, memory event, growth after sleep | mind section | skills | |
| day (life_day) | 10 household verbs | resources | day | nominal cost | money, thing, rent, salary | econ section | | |
| ties (life_ties) | | | | | tie effects, verb rules | ties section | | |
| agents (life_agents) | | | | | | plan section | | NPC stepper |
| space / items / body-acts / acts | their verbs | | | by duration_key / route | | | | |

### 3.9 Enabling people (`live()`) and `step_people`

[CANON/legacy] Python creates person sections only when `World.live()` is called (and only in the first life): skeleton
of empty sections for the heroine and every alive contact, then every module's `start(world, people)` in order, log
"people enabled", one commit. Idempotent; returns the head count. Rust: sections are created at genesis and whenever
a person is added; the starters below are the constructors.

`step_people(limit = 32)` (`STEP_LIMIT = 32`, hard maximum `STEP_MAX = 64`, limit outside 1..=64 is an error): run the
NPC stepper (3.14), **one commit per call**, returns the number of people taken off the queue. The world clock never
moves here (asserted: a person's action or walk that changes `world.clock` raises).

### 3.10 Body glue (life_body)

Formulas are in `sim/body` (needs, health, sleep); this layer decides *which time* and *which profile*.

* **Personal minute** `now_of(pid)`: the controlled person -> world clock; others -> `min(plan.busy_until, clock)`
  (or the clock if there is no plan). During `after`, `busy_until` still equals the action's start minute `pm`.
  **End of action**: controlled -> world clock (already advanced by the handler); others -> `now_of + cost.minutes`.
  Food and drink land at the end of the action; sleep ends at the end of the action (`start = end - sleep_minutes`).
* **Age**: controlled: body age; registered: `t - born`; guest: `card.age`, else by `card.age_band`:
  `lo + unit_body(seed, pid, "age_band") * (hi - lo)` with (lo, hi) = (adult, old) for Working or missing band and
  (old, life) for Retired, taken from the species card (`species.HUMAN.adult/old/life`; every species is treated as
  human here - no per-species registry [PY gap]). Clamp to `[0, AGE_MAX = 120]`.
* **Profile** `profile_of(pid) -> {kg, cm, age, sex, fitness, fat_frac, swim, immunity[]}` =
  `body.profile.make_profile(seed, pid, age, sex, occupation = card.work.occupation, **creature_args)` (deterministic
  per seed and id; population and parents enter through `link_creatures.profile_args`). Golden reference: mass/height
  only from `make_body(age)` averages.
* **start**: for each person without a body section and with a profile:
  `body = needs.start(t0 = clock, local_minute(t0), day_minutes, profile)`.
* **facts**: `{exhausted: 0..5, body: needs.view(body, now, profile, local_minute(now), day_minutes)}`.
* **sheet**: `needs.levels(body, now, profile, day_min, store_day_min).exhausted` -> condition `exhausted` if > 0.
* **after** (applies effects of kind `need`; keys `met_min, kcal, ml, sleep, pain` and `sweat_ml`; deltas must be
  integers, summed per (who, key)):
  1. mark `actor.body.onscreen_m = end of action`;
  2. for each affected person in id order, with `minutes = cost.minutes` for the actor and 0 for others:
     * `met_min`: `needs.apply_met(body, met_min, minutes)`; for the actor add
       `effort += needs.effort_kcal(met_min, kg)` (met_min = MET x 10 x minutes);
     * `sleep > 0`: quality `q_pm = round(sleep.quality({pain}) * 1000)` (pain as it was before this action's pain
       delta); `needs.apply_sleep(body, end - sleep, sleep, q_pm)`; then `health.heal(body, end, day_minutes)`;
     * `kcal > 0`: `needs.apply_eat(body, end, kcal, profile, day_min)`; `ml > 0`: `needs.apply_drink(...)`;
     * `pain`: `needs.apply_pain(body, delta)`;
     * `track`: `intake.kcal += kcal`, `sweat_ml += sweat`, `onscreen_m = end` (water intake is recorded by
       `apply_drink` itself);
  3. return extra `Cost(0, effort)` if effort > 0.
  Known gap (documented in Python): sleep quality ignores core temperature, bare ground and noise outside scenes.
* **scene_body(pid)**: when a person enters a scene without a body section, build one from the card age
  (`profile_of(scene = true)`) and `needs.start`, keeping existing keys.

### 3.11 Mind glue (life_mind)

* **start**: `mind = mood.fresh(seed, pid, clock)` (mood = temperament, no stress, no learned skills).
* **skills_of(pid)** = `skills.levels(seed, pid, occupation = econ.job.occupation, learned = mind.skills,
  years = econ.job.years)` -> the 17 skill levels (quick NPC by occupation overlaid with learned values).
* **mood_now(pid, now)** = `mood.mood_at(mind.mood, temper(seed, pid), now)` + `stress_at(mind.stress, now)`.
* **appraisal_effects(who, emotion, strength)**: OCC appraisal -> mood effects for non-zero p, a, stress.
* **mark(pid, skill)**: a successful use of a skill puts a mark (CoC 7e style improvement check), cleared on sleep.
* **after**: for each effect `mood` (`key` p | a | stress, integer delta): stress -> `mood.stress_add`; p/a ->
  `mood.shift(mood, temper, now, dp, da)`; sum the deltas per person. For each effect `skill`:
  `learned[key] = clamp(level + delta, 0, SKILL_MAX)`. Then for each moved person append a memory event
  `{m: now, kind: verb, who: the other party (actor for bystanders; versus-or-target for the actor),
  weight: mood.weight(sum p, sum a, sum stress)}` through `mood.remember`.
  If the verb is sleep: **growth** - for the sleeper, with dice `make_source(seed, "grow")` and roll key
  `subkey("grow", pid, local_day(now), skill, sides)`: `gains = skills.grow(current, marks, roll)`; marks cleared;
  `learned[skill] = current + gain`; emit effects `skill` with the gains.
  [PY-BUG 7.11] `now` is the world clock even for NPCs whose personal minute lags.

### 3.12 Household economy glue (life_day)

All prices are fractions of the *reference monthly income* `base_income` = the household head's `econ.job.income`
(one currency per place) [CANON coupling; Rust: settlement price level from the polity record, 8.9].

* **start**: head: `jobs.start_econ(seed, id, local_day, day_minutes, home = genesis home record)` (occupation,
  workplace, monthly_income, monthly_rent, savings, housing, belongings); others:
  `jobs.start_econ(seed, pid, day, span, hero = head econ, relation)` (job table by relation, income as permille of
  the head's).
* **plan** `verbs.plan(verb, args, econ, base_income, local_day)` -> `{minutes, met10, skill, difficulty, uses,
  gives, money, needs, mood, open, target}`; **finish** `verbs.finish(plan, degree, things)` scales time by degree
  (permille 750/900/1000/1250/1500/1500/1000 for degrees 3/2/1/-1/-2/-3/-4), halves output at -2, no output and one
  extra consumed input at -3, nothing at -4.
* **facts "day"**: `{live, exhausted, restore, bad?, open, lack[], cash, money}`; `open` = `public.open_at(kind)` for
  shop/cafe (full) else `verbs.is_open(kind, local_minute, day_minutes, job, local_day, week)` (shop 8-21 h, cafe
  8-22 h scaled to the local day; "shift" = on_shift).
* **price**: `Cost(plan.minutes, 0, plan.uses, plan.money)`.
* **handler**: re-plan; talk requires a valid other person (not self; alive registered person or the head); finish by
  degree; re-check things and cash (error if lacking); effects in this order:
  `need met_min = met10 * minutes`; needs (sorted keys); moods (sorted); `money cash -money`; things delta
  (`-uses` counted per name `+ gives`, sorted, non-zero). Time: controlled person advances the world clock by
  `fin.minutes` and returns `Cost(0, 0, uses, money)`; others return `Cost(fin.minutes, 0, uses, money)`.
* **after**: apply `money` (`cash += delta`) and `thing` (`things.apply`) effects of *all* modules to the owners' econ
  (single owner of the econ section; ports only describe); if the verb was pay: `home = money.pay_rent(home)`
  (`paid_to += 30` local days); then **lazy payroll**: `(due, paid) = money.settle(due, local_day)` - every due item
  whose day has come pays its amount and moves 30 days forward, all missed months are paid; each payment adds cash
  and emits a `money` effect. Payroll happens only when the person performs an action.

### 3.13 Ties glue (life_ties)

* **start**: head <-> every person: `ties.start_tie(relation, clock)` both ways (`ties.START` table by relation;
  relations not in the table (in-laws, distant kin) take close/trust from `kin.kin_ties_start(relation, START)`);
  ties between two non-head persons are created lazily at the first shift, starting from UNKNOWN (0, 0).
* **after**: (1) apply explicit `tie` effects `{who, key: other, delta: {close, trust}}` via `ties.shift` and remember
  the pair; (2) if the verb has a rule (`ties.rule_for(verb)`, e.g. talk) and the target is a known person other than
  the actor, and the handler did not already shift that pair: shift actor->target, and target->actor when the rule is
  `both`; deltas from `ties.rule_delta(rule, tie, clock)` (rate-limited per time gap); emit the *actual* deltas as
  additional `tie` effects. `last_m = clock`.
* **perceived(event, roles)**: `event = {kind in tie_rules.EVENTS, actor, perceived_by[]}`,
  `roles = {observer: victim | beneficiary | witness}`; for each observer that both perceived and has a role, apply
  `appraisal.apply_perceived` to its ties (only what was perceived shifts a tie). Returns who moved.
* **decay**: once per world day (3.15) `ties.decay(book, now, day_min)` with half-lives in world days
  (fear 7, respect 90, grudge 30; close/trust/debt do not decay).
* [NEW] (DECISIONS 60) **off-screen talks**: on a local day nobody acted on (8.4) the talks come right before the decay.
  When a person talks and to whom are the choices the NPC queue (3.14) would make over that day, with every need met
  off screen; each talk applies the talk rule above to both sides, with the same time gap. Soldiers in a squad,
  prisoners, controlled persons and the cast of a scene take no part.

### 3.14 NPC scheduler (life_agents)

Constants: `MAX_PEOPLE = 4` (Python comment: "minimum for blocks 4-6; full volume 12"), `MIN_MINUTES = 30` (shortest
NPC action slot; owner decision), `TRIES = 3`, role -> place label `{work: Work}` else Home.
Verb -> role: sleep, eat, drink, work, rest, talk, wash (cook, buy, pay are never chosen [PY-BUG 7.1]).

**Who acts** (`actors`): persons other than the controlled one that are alive, on the focus planet and **in the focus
settlement**, not in a squad, with an integer `busy_until`; sorted by id; first `MAX_PEOPLE`. Scene creatures and
guests without a core record never act.

**Stepper(limit)**:
1. `plan_draft.enlist(world)` (3.22.4) - drafted persons leave daily life.
2. Loop while `done < limit`: `ready = sorted((busy_until, id))` over actors with `busy_until <= clock`; none ->
   stop. Take the first `(pm, pid)`; `(role, minutes) = one(pid, pm)`;
   `busy_until = pm + max(minutes, MIN_MINUTES)`; if a role was performed: `goal = role`,
   `where = label(role)`; `done += 1`.
   A person lagging behind the clock performs several actions in a row (catch-up), each counts against `limit`.

**one(pid, pm)**: build the view (below), `local = local_minute(pm)`; up to 3 tries: `request = choose(view, local,
verbs)` (None -> stop); if the role's place label differs from `plan.where`, first **walk there**: run the verb
"go to place" for the person at minute `pm` with target = `place graph id of the label` (3.21.2); if it succeeded
with `road > 0` minutes set `plan.where = label` (failure or missing verb = instantaneous relocation, the legacy
behaviour) [Rust, DECISIONS.md 54: a person whose body cannot walk is not relocated; `flee`, `go_to_place` and a shift that
needs a commute are refused with `body.impossible`, any other verb is done where he stands]; then run the chosen request at `pm + road` with `commit = false`. Success (`out.n > 0`, i.e. it passed
the judge) -> return `(role, road + out.cost.minutes)`; a judge refusal adds the verb to `refused` and retries.
After 3 refusals the person just waits `MIN_MINUTES` without a log row.

**view(pid, pm)** for `agency.choose`:
`{id, seed, pm, day_minutes, workday: schedule.workday(local_day(pm), seed, job.days), shift, awake_min, food_min,
drink_min, mood_p, last: plan.goal, partners: other actors, refused}` where
`awake_min = 0 if asleep else max(0, pm - sleep.since)`, `food_min = pm - food.m`, `drink_min = pm - drink.m`,
`mood_p = mind.mood.p` (0 if absent), `shift = schedule.shift_of(job.shift)` **moved earlier by the commute**:
`road = road_lead(pid)` = minutes from the current place to the workplace (0 if already at work, unknown, infinite);
`shift_with_road((a, b), road, day_minutes)`: `lead = road * 1440 // day_minutes` (local minutes -> standard minutes);
unchanged if `lead <= 0`, `road >= day_minutes` or `lead + ((b - a) mod 1440) >= 1440`; else `((a - lead) mod 1440, b)`.
So the person leaves home early enough to arrive at shift start (wake-up moves with it).

**choose** (sim/agency, summary of the contract this module relies on): scores per role = schedule window score
(sleep 800, work 700, eat 650, wash 600, rest 500, talk 500) overridden by quadratic need urgency
`min(1000, m^2 * 1000 // limit^2)` (limits: sleep 1200 min awake, eat 360, drink 240), rest >= 100 always, +300 to
rest and talk when mood_p < -300, -400 for repeating a once-role (eat, drink, wash, talk), eat window suppressed if
fed < 120 min ago, no work without a shift; ties broken by `hash(seed, id, pm, verb)`; talk target = partner with the
smallest hash. Sources cited in Python: Radiant AI (day windows, need pre-empts window), Utility AI (Dave Mark 2009,
quadratic urgency), ATUS 2024 table A-1 for the time budget (sleep 9.0 h, work 8.1 h, leisure 5.07 h) [secondary].

Determinism tests: same seed -> identical `(actor, verb, pm)` sequence and fingerprint; resume mid-way reproduces;
each actor's consecutive `pm` satisfy `pm_next = pm + max(cost.minutes, 30)`; `(pm, actor)` pairs are unique.

### 3.15 Daily upkeep tick (life_daily) - runs after every clock advance

`tick(world, start)` (called by `advance_minutes` when the focus person is alive):

1. `world_space.settle()` - arrivals of walkers whose transit ended by the clock (3.21.3).
2. `day_min = day_minutes`; dice `source_of(seed)`; **one** outside weather sample for everybody
   (`scene_weather.outside_env(world).env`; any failure -> None).
   [Rust, DECISIONS.md 21: the body tick lives the day in the dwelling's hourly room air (hearth floor 14 C) dressed
   in the body model's thermoneutral clothing `dress_clo`, not in this one sample.]
3. For each alive person with a body, in id order:
   * first sight (`daily_m` unset): `daily_m = start`, `starvation.ensure_reserves(body, start, profile, day_min)`,
     continue;
   * else if `clock > daily_m`: `deaths += body_tick(pid, daily_m, clock, dice, weather)`; `daily_m = clock`.
   So the body integrates **continuously on every clock move**, not once a day.
   [Rust, DECISIONS.md 53: after its step each living person's body, adults included, is aged to the absolute identity
   age, `Body::grow_to` (s06 8.10), every day and not at birthdays or monthly, so children grow and the age-bound
   norms of adults follow; also at each folded day and at the end of a fold, where no healthy
   body steps, and at every local midnight of a Statistical site (DECISIONS.md 60). A body held by a scene is left alone and catches up at the next
   daily tick. A body that refuses the age is the gap `sim.body.age`. Wild creatures have no identity age and are
   not aged.]
4. Knowledge upkeep (only if the head has a body): `got = upkeep.tick(ledger, clock, state, minutes_per_year, day_min)`;
   when `got.day` differs from the stored day: **ties decay** for everyone; store `upkeep = {day}`.
5. Glue modules: `links.install(world)` (once per world object) then `links.daily(world, clock // day_min)` (once per
   distinct day number per world object, not persisted [PY-BUG 7.5]). In module-name order the daily hooks relevant
   here are: creatures, hazards (incl. `hazards_wide.others`/`gear`, 3.28), society (`society_world.daily`: overdue
   obligations, 3.29), **worlddata** = `world_langs.refresh` -> `world_gear.sync` -> `world_polity.refresh(day)` ->
   `world_work.judge_day(day - 1)` -> `world_law.take_new` -> `world_law.step`.
6. `apply_deaths(deaths)` (3.4) -> returns the focus person's death event if any.

#### `body_tick(pid, t0, t1, dice, weather)` -> deaths `[{who, cause}]`
`minutes = t1 - t0`; `profile = make_profile(...)` (none -> skip); `ensure_reserves`;
`phys = make_body(min(120, age))`; `held = body.scene_held` (an open scene owns wounds and blood: skip those parts,
no double counting).

a. **Blood**. `drank = blood_drank(body)`: if `blood_lost_l > 0`, there are wounds and `intake.ml > 0` then
   `blood_drank_ml += intake.ml`; the key is removed whenever there are no wounds or no loss. If not held and
   (wounds or blood_lost > 0 or rbc_lost > 0): with `actor = {body: phys, blood_lost_l, wounds, rbc_lost_l}`:
   if wounds `bleeding.step_bleeding(actor, minutes * 60 s, gaps)` (may emit death, default cause "blood loss");
   then `bleeding.restore_blood(actor, minutes, drank_ml, day_min)` (volume and red-cell recovery continue after all
   wounds have healed; drinking share = `blood_drank_ml / (1000 * blood_lost_l)` capped at 1; sea water excluded).
b. **Poison** (not held, and the last scene left drinks or doses): `scene_hooks.poison_rows(scene_body, t1, t0,
   profile)` -> rows; for each row `poison_cause(sheet with mass = profile.kg, scene_body, row, dice)` - one roll per
   episode shared with the scene; deaths with that cause.
c. **Wounds** (not held): owner decisions `care = "basic"` (`world.daily.care`) and `nutrition = 1.0`
   (`world.daily.nutrition`); `env = {dirty_water: false}` (the wound itself carries `dirty_water`). Wounds that do not
   fit the wound schema neither bleed nor heal: they stay unchanged *after* the valid ones and a gap is recorded.
   `healing.step_healing(valid, minutes, care, nutrition, env, dice, t0, key = "heal|<pid>", day_min)` (may emit
   death, default cause "wound").
   [Rust: the gap is `sim.body.wound_row`, with the actor and the ids of the wounds outside the schema; the same
   wounds are reported once, not every day. Wild creatures report it too, and for a held body the scene's own body
   tick does.]
d. **Illness**. `new_day = (t1 // day_min) != (t0 // day_min)`. Only on a new day: `sick` = sorted unique illness ids
   of *other alive persons standing in the same place* (place graph); if non-empty:
   `illness.daily_exposure(sheet with immunity = profile.immunity, ill, sick, {}, dice, t0, key = "ill|<pid>")` adds
   new illnesses (probability per day, once per day). Every tick, for each illness:
   `illness.illness_death(None, x, t1, day_min, dice, key = "ill_death|<pid>|<id>|<t1>")`; then drop
   `illness.recovered(ill, t0, t1, day_min)`.
e. **Reserves and water**. `onscreen = onscreen_m >= t1 - day_min` (the person acted within the last local day).
   `diuresis = intox.diuresis_ml(scene_body.drinks newer than diuresis_t and <= t1)`; `diuresis_t` advances to the
   newest drink even off-screen.
   * If on-screen, or the owner decision `world.daily.offscreen_fed` is false: take `intake` (kcal, ml, met) and
     `sweat_ml` off the body, add `diuresis_ml`, add insensible loss
     `thermal.insensible_ml(M = MET_W_M2 * met (default met 1.0), p_a = humidity/100 * p_sat_kpa(air_c) * 1000 Pa,
     A = bsa_m2(phys), seconds)` (no weather -> gap "no weather for insensible loss", term omitted)
     [Rust: humidity is a share 0..1 (`WeatherSample.rh`, `BodyEnv.rh`), so `p_a = rh * p_sat_kpa(air_c) * 1000 Pa`], then
     `(reserves, events) = starvation.step_reserves(reserves, minutes, intake)`; events that are death strings
     (Python: start with "смерть") are deaths.
   * Else (**off-screen day**, proposed default `offscreen_fed = true`: "a day without a single action counts as lived
     off-screen: the person eats and drinks as usual; otherwise a long time skip would starve people whose life was
     not modelled"): discard accumulated intake and sweat; `water_def_ml` unchanged.

Body water is single-sourced: `reserves.water_def_ml` (`needs.water_left` reads it).

### 3.16 Guests: materialising people on demand (guests.py)

`materialize_guest(source, seed, settlement?) -> PersonId`; idempotent per (source, seed); requires people state.

| source | id | card |
|---|---|---|
| Resident | the resident's own id | a resident of the focus household's *building* from `space.residents.building_residents(seed, building, housing)`; `seed` = exact resident id, or any value hashed to pick one: rows sorted by id, index `int(blake2b8hex("resident-pick|<seed>"), 16) % len`; fields relation (neighbour m/f), sex, age, age_band, home {building, flat}, work {occupation, workplace, income_permille} |
| Contact | the existing person id | sections for an already registered person; card copies relation, sex, name |
| Courier | `"g" + hex(blake2b-8("<world seed>|guest|courier|<seed>"))` | outsider without housing; relation "courier"; sex by the neutral-word hash rule `person_sex(seed, id, "colleague")` |
| Muster | the muster record id `muster:<seed>:<sid>:<i>` | a soldier from `muster_of(world, sid = settlement)` (3.22.2): sex, age (int), settlement = record.home, unit, rank, gear[], way (levy rule key), work {occupation, workplace = unit}; `settlement` may be any settlement of the world (None = focus); other sources reject the parameter |

Then: `species` = the focus species (None -> "species" in `unset`); create empty sections + card; run the same
starters as for everybody (body uses the card's age/sex/occupation); **the generator record wins over the starter**:
if the card has `work.occupation`: `econ.job.occupation/workplace` from the card; for Muster also
`job.years = max(0, age - LEVY[way].age.lo)` (service years) and `econ.things += things_of(gear)` (3.22.5);
copy the final job into `card.work.job`; store; then name = names port (3.26.4) (needs the stored
`card.settlement`); no name -> "name" first in `unset`.

`known(pid)` = is the controlled person or a registered person (acquaintance happens only through Meet).
`free_now(pid, now)` = exists, alive, and (`whereabouts.free_at` if available, else `busy_until <= now`).

### 3.17 Origin: parents, lineage, birthplace, people, native languages (people_state_origin)

Nothing is stored; everything derives from seed + persons + political map.

* **Parents** `parents_of(pid) -> [mother, father]`: genesis kin use real persons (head: "mother"/"father" if present;
  son/daughter: head + husband/partner, ordered by the head's sex; brother/sister: the head's parents); everyone else
  and every missing parent is a **virtual ancestor** `"anc:<id>:m"` / `":f"`; ancestors of ancestors append letters
  (`anc:<id>:mf` = father of the mother). Infinite deterministic genealogy.
* **Birth year of an ancestor** = child's birth year - generation interval, interval ~ Normal(mean 28.0 y for mothers,
  31.5 y for fathers, sd 6.0 y) clamped to the fertile window (mothers 15-45, fathers 16-60). Citation kept from
  Python: Fenner 2005, Am. J. Phys. Anthropol. 128:415 [marked "not verified" in Python]. Normal variate by
  Box-Muller on `_u(seed,"gen",pid,1)` (floored at 1e-12) and `_u(seed,"gen",pid,2)`. A guest without age:
  `born = t - (28.0 + 31.5) / 2`. `born_t` is reported rounded to 2 decimals.
* **Provinces** `provinces()`: per province of the map: population (sum of settlements), centroid (population-weighted
  lat/lon), `self_km` = population-weighted mean distance between two residents = sum over settlement pairs (a, b) of
  `pop_a * pop_b * d(a, b)` / sum of weights, with `d(a, a) = places.mean_city_trip_m(pop) / 1000`
  (= 128 R / (45 pi) for a disc city) and `d(a, b)` = haversine km with R = 6371 km [PY: Earth radius hard-coded];
  floor 1.0 km; language (`lore.lang_of_province`), faith name.
* **Birthplace: gravity migration model** (Ravenstein 1885; Zipf 1946): a person living in province `i` was born in
  province `j` with weight `pop_j / d(i, j)^2`, `d(i, i) = self_km_i`, `d(i, j) = max(self_km_i, km between
  centroids)`; sample with `u = _u(seed, "born", pid)` over provinces in sorted id order. If `j == i` the birth
  settlement is the current one; else pick a settlement of `j` by population with `_u(seed, "born_s", pid)`.
  The head and its siblings: first row of their place trail, else the focus settlement; the head's children: their
  current settlement; an ancestor: gravity from the *child's* birth province.
* **People** `people_of(pid) = {lang, faith, heritage: distinct peoples of both parents}` where a "people" is
  (language, faith) of the birth province.
* **Native languages** `native_langs(pid)` = birth-province language, then the parents' birth-province languages
  (`kin_langs`: `{lang, raised: true}`), without repeats.
* Tests: everyone has two parents; an ancestor is older than the child by the generation interval;
  `_gravity` prefers big and near provinces; lineage deterministic; `_child_of("x")` rejects non-ancestors.

### 3.18 Homes, addresses, buildings, stock, daylight (world_homes)

#### 3.18.1 `plan() -> {pid: HomeRec}` (recomputed from seed + persons; never stored)
Inputs: genesis home record (address "ул. <street>, д. <house>[, кв. <flat>]", housing string), focus settlement.
[Rust, DECISIONS.md 61: an address is `we_contracts::space::Address { street, house, flat }`, the only address type; every
address, the head's too, is made by `we_sim::homes`; no home is made from the free text `HomeSetup.address` of genesis.]
`in_town` = the head's address has a flat number. `HOUSE_MAX = 120`, `FLAT_MAX = 80`.

* **Who lives with the head** - from the head's housing kind: "parents' flat/house" -> mother and father;
  "... with partner/husband" -> partner/husband and the children (son, daughter). They must be in the same
  settlement; they share the head's address and housing.
* **Neighbour** (same settlement): in town - same street and house, flat
  `1 + floor(_u(seed,"home",pid,"flat") * 80)`, bumped to `1 + flat % 80` if equal to the head's; in a village - same
  street, house `1 + head_house % 120`.
* **Parents not living with the head** share one address (the first parent processed defines it; the second joins if
  in the same settlement).
* **Everybody else**: street = a street name generated in the language of the person's province (names service, kind
  "street", key `"street:<pid>"`; fallback: the head's street); house `1 + floor(_u(seed,"home",pid,"house") * 120)`;
  flat (only in town) `1 + floor(_u(seed,"home",pid,"flat") * 80)`; if the address equals the head's, bump the house.
* **Housing kind** of non-cohabitants: rented (`econ.home.rent > 0`) or own, flat (town) or house (village).
* **Key holders**: each person holds own keys; a landlord in the head's settlement also holds the head's keys;
  everyone at the head's address holds its keys; parents sharing an address hold each other's.
* **Relocation of the displaced** (hazards write `hazards.displaced[pid] = {day, cause, home}`; not the head or its
  cohabitants): move in with the first kin (order mother, father, son, daughter, brother, sister) in the same
  settlement whose home is not among the lost addresses, inheriting address/housing and becoming a key holder; else a
  rented dwelling on the same street with house/flat hashed from `(seed,"home",pid,"moved",day)` /
  `"moved_flat"`; record `moved = {day, cause, from}`.
  [NEW] (DECISIONS 29) Nobody is hosted or rehoused at a lost address: the last home a displaced person lost, or any
  address with damage level >= 3. When the hashed dwelling is lost, the search takes the next houses of the street, then
  the following streets, then (for a flat) the next flat numbers, so a household can end up on another street. When
  every address of the settlement is lost, the person has none (`ext.address` = None), and the gap
  `sim.homes.no_address` is reported once per site.

Derived helpers: `residence() = {pid: address}` (same address = one household), `household_of`, `address_of`,
`is_urban` (multi-flat building by housing kind), `residents_of(address)`, `status_ctx = {laws, urban}`.

#### 3.18.2 Buildings
`climate_at(lat, lon) = {t_mean_c, t_cold_c = min(t_jan, t_jul), precip_mm, biome}` from the planet cell/sample
(defaults 10 C / 0 mm when the cell lacks a field). `slope_at` = hazards site slope in degrees (cached, key rounded
to 5 decimals).
`building(address)` = `layout_build.build(housing, tech tier, climate (+slope_deg), residents count, settlement
population)` -> walls, roof, windows, room areas, ceiling height; plus `facts` (3.19), `choice` =
`{door, door_in, window: built.choose(kind, facts)}` and `doors` = the chosen specs. For rented housing the
*landlord's* economy decides. Cache key includes `built_key(facts)` so a change of income/market/bodies yields a new
building record. Missing climate/slope/choice -> gap entries.
`extend_graph(graph)`: add the dwelling of every person of the focus settlement to the place graph
(`places.add_dwelling(address, housing, holders, build)`) and return `{pid: entry place id}`.

#### 3.18.3 Household stock
`stock(address, t_out_c)` = `layout_stock.stock(building, t_out_c or annual mean, residents)` (matches or flint,
stove, a day of firewood at the hearth, water vessels with volume). `place_stock()` puts each row once per address
into the item registry (slot Place, the dwelling's kitchen or, if that room does not exist, its entry), mass =
`mass_kg + water_l` (min 0.001), and remembers the rows in `home_stock[address]`.

#### 3.18.4 Daylight factor of a place
None for outdoor places. Dwelling room: `daylight.of_build(building, room area key)`. Other rooms:
`daylight.of_room(A = area or ROOM_MIN_M2, h = ceiling of the reference dwelling (or by tech), window = WFR * A,
cover = glass if tech index >= GLASS_TECH else shutter, wall material)`; nothing known -> `daylight.typical()`.

### 3.19 Facts for building choice (world_built.facts)

Pure read of world data -> `BuiltFacts` (s01 3.11):

* `raw` (local raw materials of the settlement's planet cell): `wood` = forest biome; `stone` = stony biome or
  slope > `STONE_SLOPE_DEG` or volcano; `clay` = wetland/river/lake cell or `fertile_soil > 0.3`; `reed` = wet cell;
  `turf` = grass-fuel biome that is not forest; ores `iron, copper, tin, salt` = resource stock > `ORE_MIN = 0.3`
  (same threshold as settlement crafts). Thresholds for clay/turf/volcano are marked "not verified" in Python.
* `tech` = names of knowledge-tree nodes available at the world's tech tier: the highest ladder rung mapping to this
  tier, all rung nodes up to it, plus prerequisites (for an "a|b" group take the option already present, else the
  lowest-numbered).
* `tools` = (kind, hardness, capability) for residents' things that are craft tools.
* `market, crafts, prices` = the settlement record of the polity model for the world year.
* `bodies` = (age in whole years, species, kg rounded, height rounded to cm) per resident - coarse units so the key
  does not change every minute.
* `econ` = `{income_h, cash, free_h: None}` of the deciders (residents, or the landlord for rented housing):
  `income_h = sum(monthly income) / sum(monthly hours)` over deciders with a job (`days > 0` and a workplace), hours
  of one = `SHIFT_HOURS(8) * days * MONTH_DAYS(30) / WEEK_DAYS(7)`; `cash = max(0, sum cash)`.
* `hearth = fire_hearths.hearth_kind(tech)`; `year_s = planet.year_days * 86400`; climate; slope.
* `gaps`: always `masters_tools, masons, sawyers, glaziers, price_stone, price_clay, price_glass, price_unit` (no
  source in the world) plus whatever was missing.

### 3.20 Item registry with body slots (world_gear)

The counter `econ.things[name]` is the truth about *how many*; the registry holds one `Item` per unit with a location
`at = "<slot>:<holder>"` (person slots: hand, sheath, belt, back, bag, worn; world slots: place, transport).

* **Alias table** counter name -> catalogue key (embed): plural documents/keys/notes/letters/books -> singular;
  knife, club, sword, spear, axe, mace, bow, crossbow, pistol -> same English keys; shield -> `shield_round`,
  buckler; torch, lamp/oil lamp -> `oil_lamp`, lantern, candle, flint & steel -> `flint_steel`, rope, lifebuoy,
  plank; leather armour -> `leather`, gambeson, mail, plate -> `plate_2mm`, helmet.
* **make**: catalogue gear (`sim/person/gear.CATALOG`) goes to slot `worn` (armour) or its `carry` slot with its
  mass/size/grips; other things need a reference mass (`items.MASS_KG`) and go to the bag with kind food (provisions,
  portion) | money (coin) | text (note, letter, document, book, sign) | misc. **A thing without a reference mass is
  not created** (mass is never invented): gap "things without reference mass: <key>".
* **sync()**: for every person: `want[key]` from counters (> 0, aliased); `have[key]` = own items in own person
  slots (ordered bag first), `away[key]` = own items held by somebody else (disarmed); remove
  `max(0, have + away - want)` items from own slots, bag first, never an "away" item; create `want - total` missing
  ones. Items in place/transport slots are untouched; an item moved to another own slot stays there.
* Queries: `weapon_of(pid)` (weapon in hand, physics WEAPONS row), `armor_of`, `gear_kg` (carried mass),
  `hands_free(pid, hands) = max(0, hands - hands_busy)`, `clothing_of`, `floats_of`, `visible_of(pid, lux)`,
  `lights_of(place, people)`, `text_items(pid | place)`, `add_text(pid, spec, text, lang)` (new text item in hand).
* **fight_gear(pid)** -> `(gear {hands: [item | None; 2], worn: [armour rows], carried: [items]}, items {id: {kind
  weapon|shield|thing, weapon row, mass_kg, width_m, spec}})`: a two-grip item takes both hands; an item in hand
  beyond free hands goes to carried; shield width = catalogue length (diameter) else `2 * sqrt(area / pi)`; worn armour
  without a physics row -> gap and skipped.
* **Visibility mechanic** (keep as API, drop the Russian phrases): another person's gear is noticed if
  `lux >= LUX_TO_NOTICE[size]`; with sight level >= "figure" everything that passed the light threshold is seen;
  at "silhouette"/"motion" only items of size large/huge; at "none" nothing; the bag is never listed; slot order
  worn, hand, sheath, belt, back.

### 3.21 Settlement space: place graph, whereabouts, roads, bicycle (world_space, world_hooks)

#### 3.21.1 Graph
`graph()` for the focus settlement (cached per settlement id; `drop()` forgets graph + registry; never serialised):
`places.build_places(seed, genesis home, {settlement_id, name, local_people, tech, is_land}, jobs = all persons' jobs
with a workplace, build = building of the head's dwelling)`; then dwellings of everyone in the settlement (3.18.2) and
household stock (3.18.3); then **wild places** by the biome of the settlement cell
(`wild.wild_places(seed, sid, biome, biome word, canopy cover, front = "street.home" or home, tech)`; only places with
new ids and links touching them are added).
[NEW] (DECISIONS 29) Rust: one graph per site with living materialised people, and neither "dropped" nor "never
serialised" holds. The graphs in use are rebuilt from the state only by `Engine::refresh_places`: at genesis, at every
standard midnight, when a controller is attached or the watch of a site changes, and in a long skip (at its start,
right after its fold, at each standard midnight that is not folded, and at its end; a far skip only at its end).
Nothing in between (a home lost, a birth, a death) changes them, and a load does not refresh them (it moves nobody).
Who has another home in the rebuilt graph is registered there without a movement, also in his trail (DECISIONS 65).
A snapshot therefore saves them in `Snapshot.places` when they differ from the graphs the state would give now;
absent = they are equal, and the load derives them from the state. This is state, not a cache: who flees, and where
to, is read from the graphs in use, so without it a reopened world would run on differently from one that was never
closed.
[Rust: we-world derives a smaller graph per site (`places::site_graph`: street, market, water, one dwelling per address, one
workplace per occupation) and hands it to we-sim with the roads: `WorldOracles::place_graph(site)`. DECISIONS.md 61.]

#### 3.21.2 Labels and the registry
`label_place(pid, label)`: Home -> the person's dwelling entry (head: `graph.home`); Work -> head: `graph.work`;
others: the non-street place whose name equals `job.workplace` (the special workplace "@hero" = the head's
workplace); any other label -> a graph place id if it exists; else None.
`registry()` = whereabouts registry; persons are placed lazily (`_put`): at `plan.at` if stored, else the head at
home and others **at work if they have a workplace in the graph, else at home**; a stored `plan.transit` is restored.
Every change is mirrored into `plan.at/plan.transit` so it survives snapshots.
`place_of(pid)` = place id if standing, None while in transit or unknown. `kind_here(pid)` = the Place record.

#### 3.21.3 Moves
`start_move(pid, to, minutes)`: `whereabouts.start_move(reg, pid, to, now = personal minute, minutes)`; mirror; if the
person rides a bicycle on this trip (below) `plan.bike_at = to`. `settle()` = `whereabouts.settle(reg, clock)` ->
arrivals `[{person, place, t}]`, mirrored.

#### 3.21.4 Road time and speed
`road_minutes(pid, from?, to)`: from defaults to where the person stands; same place -> 0; no route -> +inf; else
`travel.minutes(travel.route(graph, from, to), speed_fn, None, graph, body_view = {age})`; unknown speed -> None.
[Rust: `WorldOracles::road_minutes(st, who, from, to, at)` walks at the pace of the person's own body (age, wounds,
effort, carried gear) on the ground and in the light outside at `at`, the minute he sets out, never the world clock;
links between two inside places are walked on a level dry floor (s06 3.6 TERRAIN_ETA floor 1.0; dry earth outside 1.1).
Rain on the ground outside while `env.mud_rain_mm` has no value is walked as an unknown surface, and the walk records
the gap `env.mud_rain_mm` once (s01 3.9); older snow that neither the snowpack of the site nor the weather window decides
is walked the same way and is the gap `env.snow_cover`. Stairs links carry vertical metres and take 0.2 of the level pace
(`STAIR_RISE_PER_PACE`, [unverified]). A water link with one end in a water place is the dry way to the shore and is
walked; a link that crosses water has no walking speed (DECISIONS.md 55). No bicycle yet.]
`speed_fn(kind, medium, env)`: only on land; walking = `locomotion.speed_ms({age}, "walk", env)`; on links of kind
street or road the maximum of walking and **bicycle** speed if the person owns a bicycle (thing "велосипед") and it is
parked at the departure place: `transport.bike_speed_ms(power = exertion.critical_power_w(effort_of_view(view)),
mass = body mass, air density, g, atan(slope))`.
Air density `rho = sum_i(p_i * 1e5 * M_i) / (R * T)` over the atmosphere's partial pressures (bar), `R = 8.314`,
`T = point.t_mean_c + 273.15`, molar masses kg/mol: N2 0.028014, O2 0.031998, Ar 0.039948, CO2 0.044009,
H2O 0.018015, CH4 0.016043; if gases without a molar mass exceed 1 % of the total pressure -> unknown (no bicycle).
`g = planet.body.gravity_ms2`.

#### 3.21.5 The verb "go to place"
`road = ceil(travel.minutes)` computed up front (negative/NaN -> error; infinite -> error "no route"). Handler
`whereabouts.start_move` port: unknown label -> "no such place"; already there -> "already here"; starts the transit
and returns effect `{what: "transit", key: to, delta: transit}` and `minutes = road`. Price = `Cost(road)`.
[Rust: `go_to_place` takes its minutes from `WorldOracles::road_minutes` at the person's own pace, never from the caller; an
unknown road costs 0 minutes and is recorded once as the gap `sim.action.road`; who cannot walk is refused with `body.impossible` (DECISIONS.md 54); no commute home comes
first. The person is moved at once, no transit is started yet.]

#### 3.21.6 Opening hours, weekday, ecology
`weekday = (local_day + week_of(seed)) % 7`; `open_now(place) = public.open_at(place, local_minute, weekday,
day_minutes)`. `ecology()` = animal density correction of a scene patch from planet productivity: land-area-weighted
mean temperature and precipitation of ice-free land cells vs the focus point's values ->
`scene.population.ecology(t_point, p_point, t_land, p_land)`.

#### 3.21.7 Read-only ports provided to the judge (world_hooks)
`has_item` (counter > 0), `item_kg` (reference mass), `species_of` (human kind table or None), `place_ok`,
`needs_check`, `target_known`, `whereabouts.place_of`, `travel.minutes`, `residents` (building residents of the head's
building, building id = first three dot-separated parts of `graph.home`), `names.person`, `text.read`, `text.write`.
Ports `go.other`, `meet.other`, `travel.other` are **not implemented** (free walking/meeting/travel of non-focus
persons outside scenes -> `no_engine`).

### 3.22 Polity bridge: country state, war, muster, draft, squads

#### 3.22.1 Model access (world_polity)
`polity_of()` = the polity history model (s04 `build_polity(planet, society_seed, era = year, species_params, tech)`)
for the world year `floor(map_year_now())`. Module cache of 2 models keyed (planet fingerprint, society seed, tech);
the model only moves **forward** (`advance(year - model.year)`); asking for an earlier year rebuilds. The future is
never exposed: only `state(cid)` / `settlement(sid)` at the world year. Unavailable -> None + gap.
`country_of(pid) -> (settlement, country)` via the political map (focus point for the controlled person; the person's
settlement; a guest's `card.settlement`).

#### 3.22.2 `refresh(day)` (install + once per day)
`state = state_rec(country of the focus)` (None -> nothing). `since[enemy] = first day this war was seen` (entries of
ended wars removed). Store `polity = {year, country, settlement, wars, army, laws, since}`. For **new** wars:
* `size = floor(state.army * settlement.population / state.population)`;
  `muster = society.muster.muster(state, settlement_record, seed, size, tech_k)`;
  append a notice `{day, enemy, settlement, size, short, units, people_n, way}` per new enemy;
* **conscription**: rule `LEVY[state.laws.conscription or "levy"]` = `{sex set, age [lo, hi]}`; every alive registered
  person of that settlement not yet drafted whose profile fits (`sex in rule.sex and lo <= age <= hi`) gets
  `drafted[pid] = {day, enemy: first new enemy}`.
`muster_of(n?, sid?)`: the muster of the focus settlement (or of any settlement `sid` with its own country) of size
`n` or the proportional size; errors -> gap + None.

#### 3.22.3 War tally from skirmishes
`apply_engagement(record, side_states)`: for each war of the focus country where both armies are known:
`d = engagement_link.war_delta(record, side_states, {a: country, b: enemy}, armies)`; accumulate
`war["a-b"].score += d.score` (rounded to 6 decimals) and `army[country] += losses`.
Side -> country = majority country of the side's cast (tie: smaller id). `war_of()` = `{wars, since, musters, drafted}`.

#### 3.22.4 `enlist()` (plan_draft; called at the start of every scheduler step)
Group alive drafted persons by enemy; for each group (sorted): `pids` sorted; only if somebody is not yet in a squad.
`kit` = gear rows of `muster_of(len(pids))` by index (no model -> gap, no kit). Cut into units of
`muster.UNIT_SIZE = 10` in id order, unit id `"<enemy>:<k>"`; **unit boss** = oldest in the unit (ties by id);
**leader** = oldest of the bosses. Rank: Captain if the person is the leader and `len(pids) >= COMPANY / 2 = 50`, Sergeant
if unit boss, else Private. For each newcomer: give kit (add `things_of(gear)` to `econ.things`), set
`plan.where = Squad, plan.goal = Squad, plan.squad = {unit, rank, leader, enemy, kit}`. If anything was given,
`world_gear.sync()`. Persons in a squad are excluded from the daily-life scheduler.

#### 3.22.5 `things_of(gear rows)`
A muster gear string `"<metal>:<kind>"` -> `<kind>` (metal dropped); `"доспех"` (armour) -> mail + helmet
(Python note: muster buys armour as 10 kg of iron, mail 9.0 + helmet 2.0 = 11 kg, 1 kg discrepancy, "not verified");
if any resulting item is a one-grip catalogue weapon and no shield is listed, add one round shield per person;
unknown names are kept as is. Tests: sword + armour -> {sword, mail, helmet, shield}; a two-handed weapon gets no
shield; unknown kept, no shield.

### 3.23 Sides and stance between two persons (world_sides)

`allegiance(pid) = {sid, country, unit, rank, occupation, leader}` - unit/rank from `plan.squad`, else from a muster
guest card. `stance(a, b) -> code`, evaluated in this order:
1. same unit -> **Own** (sub-reason: b is a's leader / same unit);
2. either country unknown -> **Unknown**;
3. different countries and (a's country lists b's in `wars`, or vice versa, or a's `squad.enemy` == b's country) ->
   **Enemy**;
4. same country -> **Own**;
5. either lists the other in `allies` -> **Own**;
6. else **Stranger**.
`sides_for(cast)`: default side key for cast members without a manual side: `"unit:<unit>"` else
`"country:<cid>"`; returns nothing unless at least two distinct sides exist overall (otherwise a fight would end
immediately). `side_task(pid) = ("war:<enemy>", ...)` from `squad.enemy`; `common_task(tasks)` = the single distinct
non-empty task, else none.

### 3.24 Law enforcement (world_law, life_acts.law_case, witness, captive)

* **Recording an offence** `law_case(event, witnesses, laws, victim_alive, actor_left)`: keep only event keys
  `kind, actor, victim, at_war_with_victim, self_defence, order`; `society.law.qualify(event, laws)` None (or error)
  -> not an offence; witnesses = sorted unique non-actor ids;
  `steps = law.consequences(event, witnesses, None, {}, laws, victim_alive, actor_left)`; push
  `{minute, event, steps}` onto `store.law`.
* **Witnesses** (pure, from perception only): `how_witnessed(event, percepts)` with
  `percepts = {id: {saw: [event ids], heard: {event id: hear level}}}` -> `Saw` if the id saw it; else `Heard` if
  the hear level >= `"voice"` (understood that something happened; pure noise does not make a witness); the actor is
  never a witness; an unknown hear level is an error. Test: x actor, a saw, b heard voice, c heard noise, d nothing
  -> `{a: Saw, b: Heard}`.
* **take_new()**: for each raw case beyond `seen_law`: tellers = union of `who` of its report/rumour steps
  ("донос"/"молва"); settlement and country of the actor (default focus settlement); laws of that country;
  **recompute** `steps = law.consequences(event, tellers, None, settlement_ctx, laws, victim_alive = false,
  actor_left = true)` [PY-BUG 7.7] with `settlement_ctx = {guard: record.guard, area_km2:
  places.settlement_area_km2(local_people) (focus settlement only), authority: record.authority}`; append
  `LawCase{n, minute, event, settlement, steps, done: [], held: false, sentence: None, closed: false}`.
* **step()** (every day and after scenes), for each open case: each step with `after_min` not None becomes due at
  `case.minute + after_min`, once:
  * report ("донос"): every teller learns fact `law.case<n>.reported` = offence word (source seen, confidence 1.0,
    importance 0.5);
  * guard ("стража"): if the offender is still in the settlement (alive, same settlement), **detain**:
    `captives[actor] = accept("guard", surrender(actor, "", now), now)`; `held = true, held_day = local_day`;
  * each due step emits a journal event `{kind: law, case, step}`.
  **Court**: when held, no sentence yet and `local_day > held_day`: mark court + punishment done; sentence = the
  wording of the last step if it is the punishment step:
  * a fine word (вира/пеня/штраф = wergild/penalty/fine) and no custody word: if the owner decision
    `world.law.fine_share` (fraction of cash, 0..1) exists: `cut = floor(cash * share)`, `cash -= cut`,
    `case.fine = cut`; release the captive (`ended_by = "release:закон"`); close. Without the decision: gap, nothing
    happens;
  * execution word and owner decision `world.law.death == true` -> `closed, death = true` (the death itself is not
    applied here);
  * otherwise (prison, hard labour, outlawry, undecided execution): gap "sentence without execution"; the person
    stays held.
  **Fugitive**: not held, the search step ("розыск") done and the offender no longer in the settlement -> closed.
  [NEW] (DECISIONS 66) When several cases hold one prisoner, the one that ends last releases him; the others only close.
* **Captive state machine** (pure functions over `CaptiveStatus`): `surrender(actor, side, now, to) -> Asked`;
  `accept(captor, rec, now)`: Asked -> Held (else error); `refuse(rec)`: Asked -> no status; `disarm`, `bind`,
  `guard(guards)` (sorted unique) only when Held; `release(by)` / `escape()`: Held -> Free with `ended_by` and
  [NEW] (DECISIONS 66) `until`, the instant the custody ended;
  `can_fight(rec) = !(held && bound)`. The engine never decides whether a surrender is accepted - that is the
  opponent's move. Test: surrender -> accept -> disarm -> bind (cannot fight) -> guard(["c","b"]) = ("b","c") ->
  escape = (Free, "escape"); bind on Asked is an error.

### 3.25 Work attendance (world_work)

`judge_day(day)` (daily hook, for the previous day): for each person with a shift and not fired, on a workday:
`(known, arrived) = arrived_min(pid, day)` = scan whereabouts events of that local day: no events at all for the
person -> unknown (the day is **not judged**, gap "no place events"); first "arrived" at the work place -> its local
minute; events but no arrival -> known, None (absent). `(job, events) = work.attendance(job, arrived, true)`
(lateness, absence, deduction, warning, dismissal; `sim/person/work`); money effects of the events are applied
(deduction from the worker, credit to the employer if it has an economy). [NEW] (DECISIONS 66) A shift that began before
the person decided for itself (the end of a skip, a site that came into focus, a discharge, a newcomer) is not judged, nor
is one that began while the worker was in custody. Such a day in custody earns no wage either: the next payday comes a day
later, and the job stays. On "fired": remove salary dues (kinds
"зарплата"/"доход") and set `job.state = Fired` so payroll stops. No double pay: salary is only ever paid by
`money.settle`.

### 3.26 Languages, literacy, text, names

#### 3.26.1 Place trail (`track`)
For the head, every alive registered person and every guest: append `{settlement, from_t}` when the current
settlement differs from the last row. First row = "since birth" (`from_t = born`): the current settlement, except the
head, whose birth settlement is the mother's (else father's) settlement; if that differs from the current one a second
row `{here, from_t = now}` is added.

#### 3.26.2 `langs_of(pid)`
Needs the map, a profile and a trail. `person = {age_years, born_province = province(trail[0]), places: for each later
row {province, from_age = from_t - born, years = next.from_t (or now) - from_t}, job: None, kin}`; kin only for the
head: native language of mother/father (`raised = true`) and of partner/husband (`raised = false`);
`languages.langs_of(person, {lang_of_province})` -> `[{lang, level, accent}]`, first = native.
`lang_keys(langs)` = languages the person can read in: levels native, fluent, daily.

#### 3.26.3 `literacy_of(pid)`
None when the map lore has no `tech_k`; else `literacy.literate({id, occupation, age?}, {tech_k}, seed) -> 0..3`
(no age -> adult rule + gap). `refresh()` = track, then store `langs` and `literacy` on every person (daily, at
install and at scene start).

#### 3.26.4 Names
`person_record(pid, sex)`: language = language of the province of the person's settlement (card settlement / card
home if numeric / muster settlement / focus settlement / first settlement of the map); name =
`names.make(lang, "person", "person:<pid>", sex, culture)` (culture only for the Earth preset); sex default: card,
else the neutral-word hash rule. No names service or no language -> None.

#### 3.26.5 Reading and writing (world_text)
* **read**: sync gear; candidates = text items on the person or lying in the place where the person stands; match by
  item id, then by spec; none -> "nothing to read"; `literacy.can_read({literacy, langs: readable keys}, item, lux)`
  -> refusal reason or effect `{what: text, key: item, delta: {read: true}}` + event `{read: item}`.
* **lux at a person**: `args.lux` if the scene supplies it; else the outdoor environment (3.27) at the world point x
  the place's daylight factor (indoors) or canopy sky-light share (forest); unknown stellar flux -> Earth flux + gap.
* **write**: needs non-empty text; spec default "note" must be a writable kind (`literacy.READ_LUX` keys); tool =
  requested or first owned of `literacy.WRITE_TOOLS`; free hands = species hands - busy; body ability
  `species.can(kind, Write, age)`; `literacy.can_write(person, tool, hands, body_can)`; success -> new text item in
  the writer's hand, language = writer's native language; effect `{text, item, {wrote: true}}`, event `{wrote: item}`.

### 3.27 Sky, light and weather glue (world_sky, scene_weather)

* `spec_of(planet card)` -> clock-tide system spec (p3): star `{mass_sun, luminosity_sun, radius_sun}`, planet
  `{mass_earth, radius_earth, a_au, eccentricity, obliquity_deg, rotation_h, age_gyr (from the star), lock}`, moons
  `{mass_ratio, dist_r = distance_km / planet radius_km, density_kg_m3 (card value or the Moon's mean density
  constant)}`; non-numeric fields are omitted (the builder derives missing orbital elements from the card seed).
* `system_of()` = `sky_light.system_of(spec, card.seed)` with moon radii derived from mass and density (so a moon's
  brightness uses its own radius); cached per planet path; any failure -> None (the scene falls back to a plain
  day-phase model).
* `sky_fn_of(point)(minute) = sky_light.sky_at(lat, lon, clock_seconds(minute), system)`;
  `lux_fn_of(point)(minute) = sky_light.lux_outdoor(sky, weather_at(planet, lat, lon, t))` (sun + moons + stars under
  cloud and fog); None if sky or weather is unknown (never substitute a clear sky); memoised for the last minute.
  `install()` hands both to the scene service.
* **Weather history window** `history_of()`: hourly rows up to the current hour, oldest first; window =
  `min(ceil(year_days * 24), 366 * 24)` Earth hours (one planet year, capped; unknown year -> the cap). Snow older
  than the window is invisible (documented limit). LRU cache of 4 rows keyed (planet, lat, lon, hour).
* `env_at(spot, weather, history?, hydro?)` = `space.environment.env_of(spot, clock, weather, sky, hydro, history)`
  with `sky = {sun_elev_deg, moons: [], flux_ratio = planet.body.flux_earth}` (mean stellar flux over the orbit,
  `L / (a^2 sqrt(1 - e^2))`); unknown flux -> no sky and no history + gap.
  `outside_env()` = `(weather_at(point, clock), env_at({indoors: false}, ...))` - used by the daily tick for
  insensible water loss (one sample per tick, also for people indoors: no indoor climate outside scenes).
  [Rust: replaced for persons by the sheltered day, DECISIONS.md 21; wild creatures keep the outside sample.]

### 3.28 Hazards outside the focus place (hazards_wide)

* `house_fires(day, hours, day_min, dice)`: for every dwelling of the focus settlement graph, one roll per day:
  fire iff `u01(dice, "house_fire", day, base) < human_fire.p_day(tech, hourly temperatures)`; place = the kitchen
  (hearth) else room0; minute = `floor(u01(dice, "house_fire_m", day, base) * day_min)`; duration 60 min.
* `others(day)`: for every *other* settlement where known persons live: per-settlement hazard state
  `wide[sid] = {state, events, done}`; catch up day by day from the last processed day (at most `CATCHUP_DAYS`):
  hourly weather of that site, month climate, `hazards.day.step_day(...)` plus per-resident house-fire rolls
  (`u01(dice,"house_fire",day,sid,address) < p_day`); keep "near" events for `KEEP_DAYS`; apply each event once when
  its time has come (`_away`): skip drought, drought end, wildfire, volcano signs, thunder; damage level per home
  (house fire: level 4; landslide/mudflow/avalanche/lightning fire hit a given home with probability `1 / n`; else
  collapse/level from the hazards model); wounds and death for residents at home (not for house fires
  [PY-BUG 7.16]); damage level >= 3 -> `displaced[pid] = {day, cause, home}` and the place graph is dropped; deaths
  via `apply_deaths`.
  [NEW] (DECISIONS 29) Rust does not drop the place graph at a loss: it and `ext.home` are brought up to date by the next
  `Engine::refresh_places` (3.21.1). `ext.address` changes when the person is rehoused, but until that refresh
  `ext.home` still names the lost place, and `Displaced.home` (the same place id) marks it as lost: it is no shelter
  to flee to, and a child born in between inherits both from the mother.
  [NEW] (DECISIONS 29) Rust has no separate rules for these settlements: every simulated site takes the daily step of
  s10 3.10, which replaces the hit chance and the collapse above. Lightning fire follows its roof-strike rule: a given
  modelled building is hit with `min(ROOF_COLLECT_KM2 / disc, 1 / buildings)` (disc = that of the simulated residents),
  not `1 / n`; the rest of the strikes fall on roofs that are not modelled. Collapse and ember ignition follow the
  building class of the home (collapse under ash: its roof class). Slides (landslide, mudflow, avalanche) keep the
  uniform draw of the places they hit.
  [NEW] (DECISIONS 60) A folded day of a long skip runs the same daily step, with its rows, harm and fear. The years of a
  Statistical site have no local hazards; their cataclysms are settled once per timeline year, without fear (8.4).
* `gear(day)`: once per (place, day) of damage: items lying in a damaged place are **gone** (burning place, or house
  fire of level >= 4; also decrement the owner's counter [PY-BUG 7.15]), **broken** (level >= 4), or **wet** (flood,
  tsunami).
* [Rust, DECISIONS.md 63: `we_sim::hazards::local_day` steps every site alike over all places of its graph, indoor and
  outdoor, plus the homes the graph lacks. On a day an Active or Scene site was stepped through, a resident is where
  the trail of the whereabouts registry has him at the start of each event (DECISIONS.md 65), not always at home; on the road he
  is under the open sky; at another site or between two the event does not reach him. When a scene holds him he is where it has him. On any other day (a Background site, a folded or a missed day) he is at his home of that day. No row, a
  place the site does not have, or no home on a day that was not stepped = in no place,
  gap `sim.hazards.no_place`, one per person and site; no graph = only the homes are places, gap `sim.hazards.no_place_graph`. A home is lost by its
  own damage or fire, wherever its owner is; a flight from another place is the event `fled` and costs no home.
  `cataclysm_day` gives `HOME_SHELTER` for the part of the day somebody was in an indoor place of the site, by the same
  rule. A house fire (`we_sim::wide::house_fires`) breaks out at a minute of its own (`floor(u * day_min)`) and strikes then like every other hazard (DECISIONS 65, 90); it kills and
  frightens whoever is inside then and not held by a scene, guests too (DECISIONS 63); everybody who lives at the address loses the home and the goods in it.]
  [NEW] (DECISIONS 90) The things that lay in a lost building are lost, broken or wetted by its cause, what somebody carries stays with him,
  and lost buildings are repaired: 300 person-days for a dwelling, a share of it by the level of the damage.
* `rumor(event)`: eyewitness knowledge for everybody in the settlement: fact `hazard.<kind>.d<day>` (volcano signs:
  day + days_left), source seen, confidence 0.9, importance 0.9 for quake, tsunami, eruption, flood, wildfire reach,
  avalanche, mudflow, else 0.6; each fact told once (last 512 remembered). [Rust, DECISIONS.md 65: thunder is a fact only when
  it struck somebody, a far wildfire once, when its smoke is first seen.]
  [NEW] (DECISIONS 93) `rumor` is now `wide::tell`: seen (0.9) by who was awake and near, heard (0.6) by the others at the site, not told to who was
  away. The key is `hazard.<kind>.c<cell>n<nth>.d<day>` (cell and number of the settlement), then `.<place>` or `.<address>` when the event has one.
  Importance 0.4, 0.7 or 0.9 by the strength of the event; a stronger one with the same key raises the belief.

### 3.29 Exchange and obligations (society_world)

* `exchange.transfer` port: `what` = `args.what` or first of `using` ("money" aliases -> cash), `qty = args.amount
  or 1`; gift: `exchange.transfer(me, other, what, qty, who_at, place, have)` (both must be in the same place when
  places are known) + perceived tie event `gift` with the receiver as beneficiary; sell/buy: integer `args.price`
  required ("price not named"), `offer(buyer, seller, what, price, qty)` then `accept(deal, at, place, buyer cash,
  seller stock)`. Effects are `money`/`thing` (applied by the economy `after`).
* `obligations.add`: integer `args.due` (world minute) required; witnesses = others in the same place; **debt**:
  transfer now, record `add_debt(debtor = receiver, creditor = me, what, qty, due, now, witnesses)`, tie event
  `lent`; **promise**: `add_promise(debtor = me, creditor = other, what, due, now, witnesses)`.
* `obligations.pay`: oldest open obligation (by made, id) where I owe the target: debt -> `pay(id, amount or the
  remainder)`; promise -> `fulfil(id)`; tie event `repaid` (creditor beneficiary, witnesses witness).
* **daily**: `obligations.break_overdue(store, now)` -> for each broken one tie event `not_repaid` (creditor victim,
  witnesses witness).

### 3.30 Small pure mechanics kept as engine API

* `motion_draft.draft_of`: pairing harnessed draught animals with carts: carts within the "lead" reach
  (`RATES.lead.reach_m`) of the actor; harnessed, alive, visible, mindless beasts within reach and with known mass;
  pairs sorted by (beast-cart distance, beast id, cart id); one beast per cart, one cart per beast; the cart entity
  gets `draft = beast id`, the beast entity gets `mass_kg`. A beast without mass does not pull (gap).
* `role_world.world_known` -> **knowledge filter** [keep the mechanic, drop the prose]: what an actor may be told
  about the world: own country (from allegiance), stance towards each other actor present, home facts *only from its
  own memory* (`home.*` facts), foreign countries *only from its own memory* (`country.*`, `polity.*` facts), own
  languages with levels, own faith customs (at most 4 items). Rust: `Observation::world_known` returns typed data.

### 3.31 Shared stores for the generic act pipeline (life_acts)

`acts` store `{traces: {place: [trace]}, log: [{actor, cls, degree, seconds}], made: [{by, key, kind, at}],
process: {id: process}, met: {actor: {met, seconds, at_s}}, n}` and helper API used by all act families:

* `leave_trace(place, kind, by, env, fam, life_s?, at_s?, extra)` / `traces_at(place, fam?)` (alive traces with
  freshness 0..1) - s11 3.11;
* processes: `proc_start(fam, id, actor, need_s, place, effects, plan, data)` (stamps `at_s`), `proc_get`,
  `procs_of(fam?, actor?, going)` in id order, `proc_advance(id, seconds, tempo) -> (process, finished)`,
  `proc_stop(id) -> half-finished effects`, `proc_drop(id)` - s11 3.10;
* `wound(actor, w)`: family wound -> body-schema wound: kind map cut->cut, burn->burn, bruise/strain/blunt->blunt,
  pierce/stab->pierce, crush->crush, frost->frost (unknown kind -> not a wound, e.g. asphyxia); site map hand/arm ->
  right_arm, leg/foot -> right_leg, body/back -> chest, head -> head, belly -> abdomen (default chest); severity word
  minor/light 1, moderate 2, serious 3, severe 4, critical 5 (unknown 1; integers clamped 0..5); default bleed rate
  `injury.bleed_rate(sev, kind, part)`; `injury.normalize(since_min = now)`. Goes to the scene body if the actor is
  in a scene, else to the persistent body unless a scene holds it. Returns Scene | World | None.
* `spend(actor, met, seconds)` / `met_now(actor)`: effort of the last act; valid while
  `now_s <= at_s + max(seconds, 60)`.
* handler `acts_do`: `plan_of(request)` (frame from args, default actor facts = two-handed speaking human), `judge`
  (refusal -> handler failure with the reason key), duration `acts_cost.seconds(plan, facts)`, outcome by degree,
  effects (trace effects are stored at the facts' place; made things recorded), log row, time via
  `minutes_of`/`spend_time`.

### 3.32 Memory: snapshot, fingerprint, versions, stable ids, change ledger, rollback

#### 3.32.1 Snapshot and fingerprint
`state()` returns an independent deep copy (JSON round-trip) with keys: `format, seed, subdiv, placement, clock,
deaths, lived, hero_alive, ended, first_life, track, pass_t, visited, ref, point, map_year, roster, body,
body_started, profile, profiles (species profiles of the roster, persons and focus), spot, route, contacts, journeys,
erasures, gifts, links, ledger (knowledge dump), scene ({request, dump} or null)` and **sparse** keys present only
when non-default: `changes` (digest of the edit ledger), `act` (after the first action), `people` (after `live()`),
`world_data`, `society_link`, `names`, `home_culture`, [NEW] `attacks` (after the first blow of a
fight). Tests: the key set is frozen; `changes` is absent without edits; a world that never acted has no `act` key.
`fingerprint() = blake2b-16(canonical JSON: sorted keys, separators (",",":"), UTF-8)` hex.

`restore(state, record?)`: format must equal SAVE_FORMAT (old formats refused; [NEW] (DECISIONS.md 41) in Rust the number is
`we_world::engine::SNAPSHOT_FORMAT` of the enclosing snapshot, checked by `Snapshot::decode`, and `WorldState` has none); with a record: must be writable,
versions must match (below), the hash chain must verify (unless empty); services must match the saved planet grid
(`subdiv`), placement id, names id and home culture; rebuild the death heap from alive persons; load act/people/
world-data stores; sanity check of the loaded body [CANON]; re-register species profiles; load the knowledge ledger;
reopen the scene from its dump; apply address-name overlays to the focus point.
Round-trip tests: resume with an open scene reproduces the fingerprint and continues identically
(45 + 45 minutes == 90 minutes scene fingerprint); resume after acts keeps `n` and never repeats a roll.

#### 3.32.2 Versions
The journal is continued only by the same `{format, generator, python, seed}`; `generator` = blake2b-16 over every
engine source file (relative path + NUL + content with CRLF -> LF + NUL), excluding tests/tools, plus data files
(`names/data/*.tsv|csv`). A record without versions cannot be continued. Rust [NEW]: `{save_format, engine_semver,
data_hash}` where `data_hash` covers embedded tables; no interpreter version.

#### 3.32.3 Stable ids and edits (`WorldMemory` over `core.WorldLedger`, s02)
* `promote(kind, natural_key, doc?, same_as?)` gives a permanent id at the first significant event.
  * `address`: natural key `[planet path, settlement index]`; must be a real settlement of this planet; the ledger
    stores its `Site` beside the key. Since the index changes with the tech tier, `_address_key` first looks for an
    existing address with the same site; if the natural key is already taken by another site the key becomes
    `[planet path + [cell], ordinal]`.
  * `person`: natural key `["contact", id]` for registered persons (also under the scene alias `"k:<id>"`), or
    `["scene", place_key, minute, creature id]` for a creature of the open scene; one human, one key (a scene
    creature that becomes a person keeps its id through `same_as`; `_link_contact`).
* `change(event_key, entity_id, expected_rev, patch)`: an **exact edit**, allowed only for entities on the focus
  planet ("near"); idempotent by event key; optimistic concurrency by revision. Far away only a summary may be
  written: `fold_far(event_key, planet, n, start, end)` (n changes in a time span; never from the future; not for the
  focus planet).
* **Overlay**: address edits with a `name` replace the settlement name in the formula map
  (`_overlaid`: cache of 8 maps keyed (planet, year, ledger revision token, gifts)); `_name_point` pushes a renamed
  current settlement into the focus point and the open scene.
* `seal(minute <= clock)`: the past before that minute can no longer be edited.
* `save_point() -> seq`: a kept snapshot. `rollback(seq)`: restore and validate the world from that point **before**
  writing anything, then create a new ledger branch; the in-memory world is replaced only if the branch reached the
  disk. Test: act(wait 2), save_point, check(key "r"), wait 7, rollback -> fingerprint equals the save point and the
  same keyed check gives the same `n` and the same roll.
* Pending journal rows are flushed together with a snapshot before any ledger write (`_sync`): an edit must not
  overtake the world state.

### 3.33 Scene copy (scene_copy) - mechanism superseded
Python runs detailed scenes on a *copy* of the world with a temporary record: either restored from `state()` or (when
the names service differs) rebuilt from the seed, advanced to the same clock and patched with `carry()` (act state,
people, world data, non-serialised `_acts_*` attributes). Rust: `World: Clone` with all state serialisable makes this
a plain `world.clone()` / copy-on-write fork [NEW]; no `carry`.

### 3.34 [CANON] Anchor, body capture and the journey (documented, not ported)
For completeness: the Python world follows one mind ("anchor") that, on death, drifts through space at
`SPACE_SPEED = 1000 c` along a fixed track and takes the first suitable body: `BodyFinder.find` walks the star "tube"
(radius 1 ly) in hops, cheap filters first (planet not visited, may have humans, may host, inside the minds window),
then builds biosphere and political map, picks a settlement weighted by human population
(`unit(seed,"body-place",life_no,planet,"town")`), tries up to `BODY_TRIES = 8` young bodies judged by the hidden law
(human, solo mind, imprint < 0.5) and up to `SPOT_TRIES = 16` spots with local people and no river. `die()` logs,
drops tools, searches, jumps the clock, records the leg `{from, to, ly, years, speed_c, arrived, species}` and an
"erasure". `brain_power`, `compute_available` (`civ.compute_of(rung 11)` on "modern" worlds), `connect_compute`,
`connect_remote` are tools of that mind. `HUMAN_SHARE = 0.01` of sapient species, `HUMAN_SUITABLE = 0.273` placement
calibration. None of this belongs to a pure world engine. Two pieces are worth keeping in generic form:
* `teach(node, strength in (0, 1])` -> **tech gift**: appends `(t, node, strength)` to the planet's gift list, which
  is an input of `society.political_map` and changes only the future of that planet -> generic
  `World::inject_knowledge` (4.1);
* `BodyFinder`'s staged search -> an optional query "find an inhabited settlement matching a predicate" in the cosmos
  API (not part of this subsystem).

---

## 4. Public API the rest of the world needs (Rust shape)

### 4.1 World facade
```rust
impl World {
    // construction / persistence
    pub fn genesis(seed: i64, spec: &GenesisSpec, svc: &Services, cfg: &WorldConfig) -> Result<World, GenesisError>;
    pub fn state(&self) -> Snapshot;                       // plain, deterministic field order
    pub fn fingerprint(&self) -> Result<[u8; 16], EngineError>; // blake2b-128 of the canonical snapshot;
                                                           // a snapshot that does not serialize is an
                                                           // error, never a zero hash (DECISIONS.md 20)
    pub fn restore(s: Snapshot, svc: &Services, cfg: &WorldConfig) -> Result<World, RestoreError>;
    pub fn save_point(&mut self, log: &mut dyn EventLog) -> Result<SavePointId, EngineError>; // DECISIONS.md 20
    pub fn rollback(&mut self, to: SavePointId, log: &mut dyn EventLog) -> Result<(), RollbackError>;

    // time
    pub fn clock(&self) -> Minute;
    pub fn advance_minutes(&mut self, minutes: u32) -> Vec<Event>;     // runs scheduler [NEW] + daily upkeep
    pub fn day_minutes(&self) -> u32;
    pub fn local_minute(&self, at: SettlementId, m: Minute) -> u32;    // [NEW] per-settlement longitude
    pub fn local_day(&self, at: SettlementId, m: Minute) -> i64;
    pub fn weekday(&self, at: SettlementId, m: Minute) -> u8;

    // actions (s01 ActPort)
    pub fn judge(&self, req: &ActionRequest) -> Verdict;               // pure
    pub fn act(&mut self, req: &ActionRequest) -> Outcome;             // one journal row, one commit
    pub fn menu(&self, actor: &PersonId) -> Vec<Affordance>;           // [NEW] judged catalogue for a controller
    pub fn step_people(&mut self, limit: u32) -> u32;                  // explicit NPC step (kept for tests)

    // persons
    pub fn person(&self, id: &PersonId) -> Option<&Person>;
    pub fn add_person(&mut self, core: PersonCore) -> &mut Person;     // runs the section starters
    pub fn materialize_guest(&mut self, src: GuestSource, seed: &str, settlement: Option<SettlementId>) -> Result<PersonId, GuestError>;
    pub fn set_controlled(&mut self, id: &PersonId, on: bool);         // [NEW]
    pub fn observation(&self, id: &PersonId, limit: usize) -> Observation;   // memory view + perceived body/scene; no engine fields
    pub fn sheet(&self, id: &PersonId) -> Option<Sheet>;
    pub fn profile(&self, id: &PersonId) -> Option<BodyProfile>;
    pub fn apply_deaths(&mut self, rows: &[DeathRow]) -> Vec<Event>;

    // place
    pub fn political(&self) -> Option<Arc<PoliticalMap>>;              // map of the current calendar year with overlays
    pub fn travel_to(&mut self, who: &PersonId, to: SettlementId) -> Result<Trip, TravelError>;
    pub fn set_focus(&mut self, lat: f64, lon: f64);                   // [NEW]
    pub fn inject_knowledge(&mut self, node: TechNode, strength: f64) -> Result<(), GiftError>;   // ex "teach"

    // derived social fabric (pure reads, cached)
    pub fn homes(&self) -> &BTreeMap<PersonId, HomeRec>;
    pub fn building(&self, addr: &Address) -> Option<Arc<Building>>;
    pub fn place_graph(&self, sid: SettlementId) -> Option<Arc<PlaceGraph>>;
    pub fn whereabouts(&self, id: &PersonId) -> Option<Where>;
    pub fn road_minutes(&self, id: &PersonId, from: Option<&PlaceId>, to: &PlaceId) -> RoadTime;   // Minutes(f64)|NoRoute|Unknown
    pub fn origin(&self, id: &PersonId) -> Origin;                     // parents, born_t, birthplace, people
    pub fn lineage(&self, id: &PersonId, depth: u8) -> Vec<Origin>;
    pub fn allegiance(&self, id: &PersonId) -> Allegiance;
    pub fn stance(&self, a: &PersonId, b: &PersonId) -> Stance;        // Own | Enemy | Stranger | Unknown
    pub fn war_now(&self) -> WarView;
    pub fn muster_of(&self, sid: Option<SettlementId>, n: Option<u32>) -> Option<Muster>;
    pub fn fight_gear(&self, id: &PersonId) -> (FightGear, BTreeMap<ItemId, FightItem>);
    pub fn sky_at(&self, lat: f64, lon: f64, m: Minute) -> Option<Sky>;
    pub fn lux_outdoor(&self, lat: f64, lon: f64, m: Minute) -> Option<f64>;
    pub fn outside_env(&self, with_history: bool) -> Result<(Weather, EnvPoint), EnvError>;
    pub fn daylight_factor(&self, place: &Place) -> Option<f64>;

    // law & society stores
    pub fn record_offence(&mut self, ev: OffenceEvent, witnesses: &[PersonId], victim_alive: bool, actor_left: bool) -> Option<u32>;
    pub fn perceived(&mut self, ev: &TieEvent, roles: &BTreeMap<PersonId, TieRole>) -> Vec<PersonId>;
    pub fn captive(&self, id: &PersonId) -> Option<&CaptiveStatus>;

    // stable ids and edits
    pub fn promote(&mut self, kind: EntityKind, natural: NaturalKey, doc: Option<Value>) -> EntityId;
    pub fn change(&mut self, event_key: &str, id: EntityId, expected_rev: u32, patch: Value) -> Result<EditResult, EditError>;
    pub fn fold_far(&mut self, event_key: &str, planet: PlanetKey, n: u32, start: Minute, end: Minute) -> Result<(), EditError>;
    pub fn seal(&mut self, before: Option<Minute>) -> Result<(), EditError>;
}
```
Free pure functions: `witness::how_witnessed`, `captive::{surrender, accept, refuse, disarm, bind, guard, release,
escape, is_held, can_fight}`, `judge::decide`, `plan_draft::things_of`, `agents::shift_with_road`,
`sky::spec_of`.

### 4.2 Events emitted (journal rows / returned from mutators)
| Python kind | Rust `Event` | payload |
|---|---|---|
| начало | `WorldStarted` | place |
| сцена | `SceneStepped` | minutes, scene fingerprint, noticed count |
| действие | `Action` | n, actor, verb, target, using, args, key, done, code, cost, check, degree, effects, event, pm?, forced? |
| знакомство | `Met` | who, name, species, place, settlement |
| поездка | `Trip` | to, mode, minutes |
| смерть контакта / смерть человека | `PersonDied` | who, at, cause?, in_scene? |
| люди включены | (dropped) | |
| знание передано | `KnowledgeInjected` | node, strength |
| (returned lists) | `Arrived{person, place, t}`, `Law{case, step}`, `Attendance{..}`, `ObligationBroken{..}`, `WarDeclared{enemy}`, `Mustered{..}`, `Drafted{who}`, `Enlisted{who, unit, rank}`, `Displaced{who}`, `Gap{code}` | [NEW] in Python most are only return values or store mutations |
| смерть героини, путь, стирание, пролёт, "пролёт свёрнут", "путь с начала шкалы", "конец пути", "связь оборвана", "вычисления подключены", "удалённое управление" | (dropped, [CANON]) | |

Journal rows carry `(planet id, year = clock // 525600, json {kind, m: clock, ...})`; "events and the snapshot reach the
disk in one transaction" (`commit`).

### 4.3 Observation boundary
Controllers (external or NPC utility) receive only `Observation` (own memory view, own perceived body/scene) and
`Verdict`/`Outcome` of their own requests. Never exposed: lifespans (`dies`), hidden-law reasons, other minds, ledger,
seed-derived future. This is a mechanic (information asymmetry), not prose.

---

## 5. Dependencies and cross-cutting needs

### 5.1 Other subsystems (calls made from here)
| subsystem | used for |
|---|---|
| core (s02) | `h64/unit`, `MINUTES`, Record (hash-chained journal + snapshots), WorldLedger (promote/edit/fold/seal/branch/digest) |
| cosmos/planet (s02, s03) | `first_world, conditions, planet(ref)` -> `card(), sample(lat,lon), cell(i), nearest, resources_at, radius_km, body{gravity_ms2, year_days, flux_earth}, atmosphere.partial_bar, grid.frac, fingerprint()`; `snapshot_year` |
| life (s03) | `first_biosphere, biosphere, first_body, species table (HUMAN: adult, old, life, hands), species.can / can_hold, stage_of, phase` |
| society (s04) | `first_home, first_map, political_map, point_at, scene_point, trip, lore_of (lang_of_province, tech_k), person_sex, polity_seed, build_polity -> state(cid), settlement(sid), advance, tech_k`; `muster.muster, LEVY, UNIT_SIZE, COMPANY`; `law.qualify, consequences, PUNISH`; `engagement_link.war_delta`; `kin.kin_ties_start`; `tree, tech_of_rung, polity.TECHS` |
| names (s05) | `make(lang, kind, key, sex, culture)` for persons and streets |
| scene (s10) | `open(request, saved), step(minutes), dump, fingerprint, perceive, can_do, go, befriend, bind, fallen, creatures, hero_xy, walking, body_alive, fatal`; constants `SIZE_M = 410`, `MAX_STEP = 1440`, `SPEED.land = 70 m/min` |
| hazards (s10) | `site_of, slope_at, day.step_day, u01, human_fire.p_day, ground tables, FUEL_OF_BIOME, COVER_OF_BIOME`; hazard store (damage, displaced, burning) |
| physics (p3, p4, p6) | `check, compute_target, contests, source_of, make_source, key_of, subkey, sheet, make_body`; weather `weather_at, weather_history, clock_seconds, weather_engine`; `sky_light.{system_of, with_moon_radii, sky_at, lux_outdoor}`; `WEAPONS, ARMOR` |
| body | `needs.{start, view, levels, apply_met, apply_sleep, apply_eat, apply_drink, apply_pain, effort_kcal, NEED_KEYS}`, `health.heal`, `sleep.quality`, `profile.make_profile`, `starvation.{ensure_reserves, step_reserves}`, `bleeding.{step_bleeding, restore_blood}`, `healing.step_healing`, `illness.{daily_exposure, illness_death, recovered}`, `intox.diuresis_ml`, `thermal.{insensible_ml, p_sat_kpa, bsa_m2, MET_W_M2}`, `injury.{schema_wounds, normalize, bleed_rate}`, `scene_hooks.{poison_rows, poison_cause}`, `locomotion.speed_ms`, `exertion.{critical_power_w, effort_of_view, body_of}`, `timing.action_seconds` |
| mind | `mood.{fresh, temper, mood_at, stress_at, shift, stress_add, appraise, weight, remember}`, `skills.{levels, add_mark, grow}`, `tables.{SKILLS, SKILL_MAX}`, `traits.share` |
| person | `jobs, money, things, verbs, ties, gear, household, languages, literacy, exchange, obligations, work, appraisal` |
| agency | `choose.choose`, `schedule.{shift_of, workday, to_std, DAY}` |
| space | `places.{build_places, add_dwelling, place_of_address, parse_address, settlement_area_km2, mean_city_trip_m}`, `whereabouts`, `travel.{route, minutes, travel_day_share}`, `transport`, `items`, `public.open_at`, `residents.building_residents`, `layout, layout_build, layout_stock, built, daylight, environment.env_of, wild` |
| knowledge | `new_ledger, ingest, view, dump, load, upkeep.tick, learn` |
| acts (s11) | `decompose, judge, cost, outcome, traces, process` |

### 5.2 Cross-cutting
* **Time base**: integer minutes; local time needs planet day length + longitude; "standard minutes" (1440 per day)
  vs local minutes conversions for schedules (`x * 1440 // day_minutes` and `h * day_minutes // 24`).
* **RNG streams** (all counter-based, keyed, no sequential state): action rolls `(seed, key_of(n, "a"))`; skill growth
  `scope "grow", subkey(grow, pid, local_day, skill, sides)`; healing `"heal|<pid>"` + t0; exposure `"ill|<pid>"` + t0;
  illness death `"ill_death|<pid>|<id>|<t1>"`; house fire `("house_fire", day, base | sid, address)` and
  `"house_fire_m"`; lifespans `(seed, "first-span" | "first-rest")`, `(seed, "first-contact", id, "age"|"rest"|"span")`;
  homes `(seed, "home", pid, "house"|"flat"|"moved"|"moved_flat")`; origin `(seed, "gen"|"born"|"born_s", pid)`;
  guests `("resident-pick", seed)`, `(seed, "guest", source, key)`; jobs `(seed, "week")`; age band
  `(seed, pid, "age_band")`; scheduler tie-break `(seed, id, pm, verb)`.
  Rust: one `Rng::keyed(seed, Stream::X, &[parts])` (8.3).
* **Event log**: append-only, hash-chained, snapshot stored transactionally with the rows since the last snapshot.
* **IDs**: person ids are strings in Python and several are *semantic* ("mother"); see 8.2.
* **Gaps**: every place where data was missing is recorded once (deduplicated) - keep as typed diagnostics.
* **Config (owner decisions)** used here: `world.daily.offscreen_fed` (true), `world.daily.care` ("basic"),
  `world.daily.nutrition` (1.0), `world.law.fine_share` (undecided), `world.law.death` (undecided),
  scheduler `MIN_MINUTES = 30`, `MAX_PEOPLE = 4`, tie half-lives, `scene.day_phase_bounds`.

---

## 6. Invariants and test cases worth porting

Core / time
1. Same seed -> same fingerprint after the same advances. `advance(10 y)` == 4 x `advance(2.5 y)` (clock and
   fingerprint) when no scene is open.
2. `advance_minutes` rejects negative or non-integer input; `advance` rejects NaN/inf/negative.
3. Persons die at their scheduled time wherever they are: after any advance, `alive == (dies > t)` for all.
4. Local time: lon 0 vs 180 differ by 720 minutes on a 24 h planet at clocks 0, 333, 7217; lon 90: minute 1079 ->
   (1439, day 0), 1080 -> (0, day 1); `day_minutes == 1440` when the planet is tidally locked or has no day length.
5. Snapshot round-trip through JSON reproduces the fingerprint; with an open scene too; old format refused; the
   snapshot key set is frozen and sparse keys are absent until used.

Actions
6. `judge` never changes the fingerprint and never opens a scene (probe list: check, go, travel to an unknown place,
   unknown verb, contest).
7. A refused action leaves no journal row, consumes no `n`, creates no `act` state (unknown verb -> `verb.unknown`,
   n = 0).
8. A handler failure is an `Outcome` with `done = false`, code `handler.<verb>`, n consumed, one row logged
   (meet an unknown creature; wait with minutes = -1).
9. Idempotency: the same non-empty key twice -> second is `key.repeat` with the first `n`, world unchanged; at most 256
   keys remembered, oldest evicted (k0 gone after 259 keyed actions).
10. The check of action `n` equals an independent `check(sheet, skill, source_of(seed), key_of(n,"a"), difficulty)`;
    after resume the next action gets `n + 1` and a different roll key; after rollback the same keyed action repeats
    the same `n` and roll.
11. Judge: base laws order integrity -> body -> place; first refusal wins; shifts/modifiers of passing laws add up;
    a law returning anything but Ruling/None is an error; hidden law -> code "world", generic reason, n = 0;
    forced move skips `will` laws; integrity codes as listed in 3.7.3; free check takes skill and difficulty from
    args; `decide` mutates neither facts nor entry; the judge module imports nothing of the world.
12. "go then wait" through `act` equals direct `go` + `advance_minutes` (same clock, same scene position, same state
    except `act = {n: 2, keys: {}}`).
13. Actor without a sheet -> `actor.sheet`; unknown actor -> `actor.unknown`; contest without the opponent's sheet ->
    `versus.sheet`; unknown settlement -> `place.unknown` before any clock movement.
14. Assembly: empty module list -> base laws only; bad plug shape, duplicate handler (also vs base handlers) and two
    steppers are errors; catalogue entries complete; no verb clashes between modules; "go to place" exists and is the
    scheduler's move verb.
15. Price/after plumbing: a module price `Cost(15, 0, ["egg"], 7)` appears in `judge().cost`; an NPC action run with
    `pm = clock - 5` leaves the world clock unchanged, logs `pm`, and the cost row is
    `{minutes: 15, effort: 40, money: 7, things: ["egg"]}` after the `after` hooks add effort.

People, scheduler, life
16. Scheduler: actors = alive persons of the focus settlement, sorted, capped; each acts once when
    `busy_until == clock`; rows in `(busy_until, id)` order; one commit per step; `step_people` returns 0 when
    everybody is busy; limit respected; a person moved to another settlement never acts; a busy person waits;
    when every chosen verb is refused the person waits exactly `MIN_MINUTES` with no row; limit 65 is an error.
17. Body: sections start for everyone; sheet shows `exhausted` by hours awake; judge reads never write; the
    controlled person's meal anchors at the world clock, an NPC's at its personal minute + cost; sleep anchor ends at
    the clock; sleep quality depends on pain.
18. Economy: buying changes price/clock/cash/things consistently; no money -> refused without change; refusal codes in
    the documented order; salary and rent by local day; cook time by degree; an NPC talking keeps the world clock.
19. Ties: start from relation; talk shifts both sides once per gap and logs the actual deltas; an explicit tie effect
    is applied once and suppresses the verb rule for that pair; talking to self or a stranger does nothing.
20. Daily water: dehydration follows the formula; sweat is added; MET from intake; no weather -> gap and the norm;
    a failing weather call -> None; the tick asks the weather once for all people.
21. Daily blood: drinking after blood loss speeds volume recovery; key removed when wounds/loss are gone; a wound
    outside the schema stays unchanged and is reported once.
22. Guests: courier id stable and idempotent; resident picked deterministically; bad source and `settlement` with a
    non-muster source are errors; muster guest gets occupation, service years and kit; guest body from card age.
23. Origin: tests of 3.17. Homes: "lives with" by housing kind; generated addresses parse back; displaced person moves
    to kin or rents; fire burns items lying in the place, flood wets them.
24. Sides: tests of 3.23 (same unit own; war enemy; `squad.enemy` makes an enemy even without a state war; same
    country and allies own; stranger; unknown country; `sides_for` keeps manual sides and returns nothing for a
    single side).
25. Captive and witness: tests quoted in 3.24.
26. World data store: absent until used; round-trips with captives; a gap text is recorded once.
27. Seconds: absolute float seconds cannot resolve 3 s (`clock*60 + 3 == clock*60`), seconds counted from the epoch
    can (`now_s(b) - now_s(a) == 3.0` at 10 s and at 58 s across a minute edge); `now_s` at scene second 75.5 =
    `(start + 1 - epoch) * 60 + 15.5`; the epoch does not move when the clock advances; a trace with `life_s = 10` is
    alive after 5 s and gone after 15 s; the MET window is `max(seconds, 60)` (met 4.0 for 90 s: valid at +89 s, None
    at +91 s); wound/case minutes are world minutes.
28. Schedule with commute (`shift_with_road(shift, road, day_minutes)`): `((540,1020), 0, 1440)` -> unchanged;
    `(None, 30, 1440)` -> None; `((540,1020), 45, 1440)` -> `(495, 1020)`; a 2880-minute day halves the lead:
    `((540,1020), 60, 2880)` -> `(510, 1020)`; wraps midnight: `((10,480), 30, 1440)` -> `(1420, 480)`; too long:
    `((540,1020), 1440, 1440)` and `((0,1400), 100, 1440)` unchanged. UNIT_SIZE = 10, COMPANY = 100 (muster).
29. Sky: Earth-Moon radius from mass and density; explicit moon radii kept; `spec_of` passes density.

---

## 7. Known bugs / weak spots in the Python version, and the Rust resolution

Test status: the Python suite could **not be executed** in this environment (`import networkx` fails in
`sim/society/kin.py`, so every `sim.world` test module errors at import). Everything below comes from reading the code.

1. **NPC food supply is broken.** The scheduler only chooses sleep/eat/drink/work/rest/talk/wash with no args.
   "eat" consumes one portion; start stock is 2 portions + 2 food packs; NPCs never cook, buy or eat out, so after two
   meals "eat" is refused forever (`cost.things`). Because acting persons are "on-screen", the off-screen-fed rule does
   not protect them and reserves run down. They also never pay rent. Rust: the utility chooser plans a small
   means-end chain [NEW]: eat -> (portion? else cook if food pack, else buy if shop open and cash, else eat out),
   pay rent when due.
2. **Only 4 NPCs act, only in the focus settlement, guests never act** (`MAX_PEOPLE = 4`, actors filter). Rust: every
   person in an *active* settlement is scheduled; LOD tiers (8.4).
3. **Daily integration is step-size dependent.** Illness exposure is rolled at most once per tick even if the tick
   spans many days; `illness_death` is rolled once per tick with a key containing `t1` (more ticks = more rolls); one
   weather sample covers the whole interval. Violates the "skip does not depend on steps" property for bodies.
   Rust: the upkeep integrator always walks fixed boundaries (local-day boundaries; sub-steps of at most 60 min for
   weather-dependent terms) regardless of how the caller splits time.
4. **Two day numberings.** `local_day` (with longitude phase, float day length) vs `clock // day_minutes` (rounded
   integer minutes, no longitude) are mixed: `links.daily` passes the second, `world_work.judge_day(day - 1)` compares
   it with the first; `polity.since` mixes both. Rust: one `LocalDay` type per settlement.
5. **"Already ran today" is not persisted** (`links._DAY`, `_INSTALLED` are weak maps keyed by the Python object).
   After resume, rollback or on a scene copy the same day's hooks run again -> attendance judged twice (double
   strikes/deductions). Rust: `last_daily: LocalDay` in the snapshot.
6. **Missed days are not caught up** for attendance, law and polity when a long skip crosses several days (only
   hazards catch up). Rust: the daily pipeline iterates every crossed day (bounded, with an off-screen fast path).
7. **`world_law.take_new` discards facts of the offence**: it recomputes the consequence chain with
   `victim_alive = false, actor_left = true` hard-coded. Rust: keep both flags in the raw case.
8. **Law has no ending and no teeth**: custody has no duration, prison/execution are never applied, a held person
   (including the controlled one) can still act freely - the judge has no captivity law. Rust [NEW]: `Law::custody`
   (will = false) restricting verbs while Held; sentence table with durations and fine amounts from the polity record;
   execution = death row.
9. **Sub-minute time is lost**: `sec_carry = int(round(total - whole * 60))`; actions shorter than 0.5 s add nothing;
   59.6 s rounds to a carry of 60. Rust: integer milliseconds.
10. **Contests ignore law shifts and modifiers** (the CheckSpec is not passed to the contest functions).
11. **Mixed time bases for NPCs**: body uses the personal minute, mind/ties/economy use the world clock for the same
    action. Rust: every action carries `(start, end)` and all modules use them.
12. **Local time, prices and economy are anchored to the head**: focus longitude for everyone; all prices are
    fractions of the head's income; other persons' incomes are permille of it.
13. `travel_to` looks the target up with `next(...)` on the post-trip map -> unhandled `StopIteration` if the
    settlement disappeared at a year boundary; `_met_here` compares floats for equality.
14. **Whereabouts registry is a cache but holds state**: arrival events live only in memory (lost on drop/resume),
    yet attendance reads them; default placement puts everybody "at work" regardless of the hour; the registry is
    rebuilt by iterating all people on every query. Rust: positions and transits are person state; arrivals are
    journal events; attendance reads a per-day `arrived_at_work` field.
15. `hazards_wide.gear` decrements `econ.things[item.spec]` but counters are keyed by the un-aliased name (e.g.
    "нож" vs "knife"): the burnt item is recreated by the next `sync`. Rust: counters keyed by `ItemSpec`.
16. House fires in other settlements never hurt anybody (wounds are skipped for that kind); `_SITE_CACHE` key lacks
    the planet.
17. **Homes**: relocation hosts are the *head's* kin for any displaced person (a stranger moves in with the head's
    mother); two unrelated persons can hash to the same address; `plan()` is recomputed on every call (quadratic in
    several loops); parents' shared address depends on id sort order.
18. **Two birthplace models disagree**: languages use "born where first seen" (trail), origin uses the gravity model;
    `role_world` compares the two. Rust: origin is computed once at person creation and stored (8.5).
19. **Duplicated helpers that disagree**: five copies of "age of a person" (with/without `max(0)`), two profile
    builders (the daily one neither clamps age to 120 nor passes the occupation).
20. **Draft is one-way**: drafted persons are never demobilised when the war ends (they stay in "Squad" forever);
    only the first new enemy is recorded; `musters` grows without bound.
21. **Global mutable state**: `modes._ON`, `act_setup` module globals, `effects.HOOKS`, `world_polity._CACHE`,
    `id()`-keyed caches (`provinces`), non-serialised `_acts_*` attributes that `scene_copy.carry` must copy by hand.
    Rust: all state in `World`, caches behind `OnceCell`/LRU keyed by values.
22. Payroll is lazy (only when the person acts); a person who never acts is never paid.
23. Earth constants leak: haversine with R = 6371 km on any planet; every species uses the human life stages.
24. Dead/stale code: `scene_was_open` is written and never read; a comment in `facts_of` says the species fact is not
    collected although it is.
25. Effects of an action are applied even if the clock advance inside the handler killed the actor.
26. `people_state.local_minute` raises on non-int minutes while several callers pass values derived from floats.

---

## 8. Improvements for the Rust design

### 8.1 No protagonist [NEW]
Remove "hero", `actor_is_hero`, `actors: hero|any`, `live()`, golden mode and the "the heroine moves the world clock"
rule. **Every action has a duration and an actor-local start time**; the world clock is advanced only by
`advance_minutes`. A controlled person's request is scheduled at `max(clock, busy_until)` exactly like an NPC's; the
driver then advances time. This also removes the `spend` vs clock duality in 3.7.5 and bug 7.11.

### 8.2 Typed ids and relations [NEW]
`PersonId(u64)` = `h64(seed, "person", natural key)` with a side table for debugging names; kinship as a typed
relation graph (s04 K) instead of ids like "mother". `Relation` enum. Settlement identity = `Site` everywhere
(the per-tier index is only a view), removing `move_people` and `_address_key` complexity.

### 8.3 One RNG scheme
`Rng::keyed(seed, Stream, parts)` (BLAKE3 or SipHash-2-4 XOF, counter-based). Streams enumerated in 5.2. No sha256 /
blake2b / repr mixes. Bit-compatibility with Python is *not* a goal.

### 8.4 Level-of-detail tiers [NEW]
* **Scene** (metres, seconds) - scene subsystem.
* **Active settlement(s)**: full scheduler for all materialised persons, place graph, whereabouts.
* **Background**: persons elsewhere advance by closed-form daily summaries (fed, paid, aged; hazards catch-up as in
  3.28) - the principled version of `offscreen_fed`. They also talk (3.13).
* **Folded days** (DECISIONS 60): the days of a long skip beyond the catch-up horizon. Each of the first
  `ROLLUP_EXACT_DAYS` = 3660 runs, in the order of 8.6, bodies (only of people with an open wound or an illness), talks
  and ties decay, hazards, economy and weather. Weather and hazard rows are logged on their own day; background days,
  skill gains and tie changes are not. For the days beyond that wages, other incomes and rents are paid exactly
  by whole periods (what cannot be paid stays owed) and only the living costs are sampled (7 days, scaled); only the
  cataclysms are settled, and people with an open wound or an illness live their days in their bodies until they are well.
* **Statistical** (DECISIONS 60): every site in a skip over `far_threshold_years`. Besides the days of the hurt and the
  ill (below), one step per timeline year, at the last local midnight of the year, so it does not depend on how a skip is
  split: natural deaths, cataclysms, the people of the site in the history of that year (DECISIONS 66), owner and wars of
  the year (8.10), one `Rollup` and one `RolledUp` row. Nobody works, buys or talks. No cash moves: paydays, other incomes and rents that fall due in these years lapse, and their dates move on by whole periods.
  As long as somebody there has an open wound or an illness, the site also steps at each local midnight: the natural
  deaths up to it, then the day in the bodies of the hurt and the ill (nobody infects anybody), at the same midnights in
  a fold and in slices. This includes the days of the last, unfinished year. When the site is in focus again, its local
  hazards are caught up to the last yearly step (3.28) and the days since it are settled as off-screen days.
A person keeps one state struct across tiers; tier changes are explicit events.

### 8.5 Persons as first-class, born and stored [NEW]
Origin (parents, birth year/place, people, native languages) is derived once with the 3.17 formulas and stored.
Add the obviously missing demographic mechanics: births in households (fertility window from 3.17), coming of age,
marriage/household formation, moving out, natural death already exists, inheritance of the dwelling and cash.
Residents of a building are materialised lazily with stable ids (3.16) and may be evicted from memory when
unobserved and unchanged (re-derivable).
[NEW] (DECISIONS 60) At the end of every far skip a new generation of the resident roster fills the home settlement up to
the number of persons of the genesis spec, around the survivors: natural keys `gen.<g>.hh.<k>.*` (genesis:
`genesis.hh.<k>.*`), ages drawn for the instant of the return. The snapshot keeps generation, instant and the number of
residents already there (`Snapshot.roster`, `SNAPSHOT_FORMAT` 15), because the seed alone does not give them.

### 8.6 Daily pipeline as an explicit ordered system list
`DailySystem` trait with `fn day(&mut World, LocalDay)`; fixed order: arrivals, bodies, knowledge upkeep, ties decay,
hazards (local, wide, items), obligations, languages/literacy, gear sync, polity refresh (war/muster/draft),
enlistment, attendance, law. Iterates every crossed day (7.6), persisted cursor (7.5), fixed integration boundaries
(7.3).

### 8.7 Action system
Static `Catalog` (phf map) of typed entries; handlers as an enum dispatch; laws as a const slice; ports are traits
implemented by sibling crates - "no engine" becomes impossible at compile time (or an explicit `Unimplemented` gap).
`Effect` is an enum with typed payloads; modules subscribe by effect kind (body: Need; mind: Mood, Skill; economy:
Money, Thing; ties: Tie). Refusals are typed `RefusalCode` enums (the string codes of 3.7.3 as `Display`).
Contests receive the CheckSpec (7.10). Idempotency keys stay (256).

### 8.8 Time
`Instant { minute: i64, ms: u16 }`; durations in ms; `sec_carry` disappears. Per-settlement longitude for local time
(7.12). One `LocalDay`.

### 8.9 Economy grounding [NEW]
Prices from the settlement record of the polity model (`prices`, `market`) and a settlement wage level instead of
"permille of the head's income"; payroll and rent as scheduled daily-system events instead of lazy settlement;
shops have stock (ties into trades/crafts specs).

### 8.10 War and law lifecycle [NEW]
Demobilisation when a war leaves `state.wars` (squad dissolved, kit kept or returned by law), casualties from
`war.army` losses applied to drafted persons proportionally (keyed roll), desertion as an action; sentences with
durations; guard pursuit as a process; bail/fines from the law table.
[NEW] (DECISIONS 60) A Statistical year rolls the casualties once per soldier, with p = 1 - (1 - `war_loss_per_day`)^days.
The owner of a settlement is read on its first refresh of each year, on simulated, off-screen and missed days as in a
Statistical year. When it changes, the wars of the old country end for the settlement and its soldiers come home.

### 8.11 Persistence
`serde` snapshot with a canonical encoding (sorted maps), blake2b-128 fingerprint kept as the regression primitive;
caches never serialised (the place graphs in use are state while they differ from those of the state: 3.21.1, [NEW]
DECISIONS 29); `World: Clone` replaces scene copies; save points are snapshot ids in the event log;
version stamp `{format, engine semver, data hash}`.

### 8.12 Diagnostics
`GapCode` enum instead of free-text gaps; gaps are events, queryable, never silently swallowed; the long tail of
`except (KeyError, TypeError, ...)` fallbacks in Python becomes `Result` with explicit `Unknown` variants
(e.g. `RoadTime::Unknown`, `Stance::Unknown`).

### 8.13 Geometry
Bearings: document and keep the math convention (0 = east, counter-clockwise) or switch to compass with an explicit
type; distances by the planet's own radius (7.23).

---

## 9. Dropped (deliberately not specified as engine behaviour)

* `acts_route.py` - Russian free-text routing (lemma index, imperative/demand detection by word endings): text
  parsing for LLM output. The underlying mechanic (family adapters executing a typed frame) is s11/s12.
* `target_case.py` - Russian grammatical case government of verbs for menu lines.
* `role_world.py` phrase tables - prose for a role prompt; the *knowledge filter* is kept (3.30).
* `world_gear.{gear_noun, own_gear_lines, side_move_lines, seen_gear_words, strike_forms}` - Russian phrases and
  declension; the *visibility rule* is kept (3.20).
* `world_names` culture hook for the Earth preset beyond calling the names service.
* `modes.py` golden/full switch, `live()`, `COMMON_EFFECTS`, `ALLOW_ALL_ACTORS`, legacy effect normalisation,
  `install_mind_link` - build bureaucracy.
* `lifecycle.py`, `anchoring.py` (BodyFinder, hidden body law, capture, erasures), `body.py` compute links,
  `_record_path` fly-by log, `journeys/erasures/links/visited/track/pass_t/deaths/lived` snapshot fields - book canon
  (3.34). `teach` survives as `inject_knowledge`.
* `scene_copy.py` `carry` - replaced by `Clone`.
* `memory.generator_hash` over Python sources and the Python-version stamp.
* `character_view` forbidden-word tests and the heroine's first-life memory canon (name, city) - book-specific; the
  observation boundary itself is kept.
* "Owner decision" approval workflow (`owner.register/proposed`) - becomes `WorldConfig` defaults.
