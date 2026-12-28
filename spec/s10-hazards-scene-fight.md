# s10 — Hazards, Scene, Fight (spec for the Rust world engine)

Source (read-only): `books/ryu-an/engine/sim/hazards`, `sim/scene`, `sim/fight` plus the contract
`sim/contracts/fight.py` and the world glue `sim/world/link_hazards.py`, `sim/world/hazards_wide.py` (read only where it
hides real mechanics: casualties, damage, house fires). All Python tests in these three packages pass
(hazards 40, scene 53, fight 110) once the unrelated `networkx` import is satisfied.

Related specs already written: `p4-weather.md` (hourly weather rows), `p5-cataclysms.md` (Gutenberg–Richter,
MMI, tsunami, VEI formulas), `p6-checks.md` (keyed dice, d100 checks, force_vs_force, start_turn, strike_wound,
save_shock, passive_attention), `s04-society.md`. This spec restates the few external formulas the hazard
model cannot run without, so it is self-contained, and marks them "(owned by pN)".

Conventions: SI units unless the field name says otherwise; angles in degrees unless `_rad`; "world day" = the
planet's solar day of `day_min` minutes (Earth: 1440); "Earth day" = 86 400 s. [NEW] marks inventions not in
Python. "Dropped" items are listed in section 11. Section map vs the requested outline: data model §2, algorithms §3–5, API §6, dependencies §7, tests §8, bugs §9, improvements §10.

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

Three cooperating simulators, each deterministic and seeded:

1. **Hazards** (`hazards`) — a per-settlement daily stepper of natural and anthropogenic disasters driven by the
   planet (relief, rivers, coast, plate boundaries, volcanism, biome) and by hourly weather. It keeps a small state
   (fuel moisture, snowpack, 3-day water input, river stage, tracked wildfires, active main shocks, drought flag) and
   emits timestamped **hazard events**: quake (main and aftershocks), tsunami, eruption, volcano precursors, landslide,
   mudflow, avalanche, storm, flood, thunder, lightning roof fire, wildfire ignition/arrival, drought onset/end, and
   household (cooking/heating/lighting) fires. A **consequence** stage turns events into place damage levels,
   collapses, burning places, wounds and deaths of people, displacement, grain price shocks.
2. **Scene** (`scene`) — a fine-grained 410 m x 410 m patch (41 x 41 cells of 10 m) of the real planet around an
   observed agent ("focus body"). It builds terrain (sea/lake/river/open + procedurally placed streets/houses/yards),
   populates it with named-count minds (from the settlement roster) and fauna (from biome productivity), steps it one
   minute at a time (random-walk wandering, lifespans, predation, inflow refill), moves the focus body along
   commanded bearings with wall-sliding and BFS detours, answers an action-gate query, and produces a **perception
   slice** (what the body sees/hears/feels, through the perception core) and memory observations (only on change).
3. **Fight** (`fight`) — a simultaneous, phase-ordered resolver of a "moment" (one combat round, default 3 s)
   over a `FightState` (arena positions/facing/places, body sheets, sides, gear/items, grabs, covers, formations,
   zones, statuses, forced moves). Moves come from a catalog of 24 combat/emergency moves; the resolver computes all
   effects against the start-of-moment snapshot, emits events with an op-list (`apply`), then applies them.
   It handles strikes with awareness/angle/parry/dodge/cover interception, shove and formation press with physical
   displacement and footing/water/edge outcomes, grab/wrest/keep/escape, drag rescue with summed force, bandage and
   tourniquet, swim/float/dive, panic/fear, flee/withdraw/retreat with free strikes and a perception-based "escaped"
   rule, breach through enemy line gaps with rear attacks, contested steps to places, beast attacks, and the fight
   outcome (won / fled / parted / both_out / zone_taken).

All body physics (wounds, bleeding, shock, checks, speeds, grip, swimming) are **ports** into other subsystems
(body, checks, environment). This subsystem owns orchestration, geometry, ordering and rules — not tissue physics.

---------------------------------------------------------------------------------------------------------------------

## 2. Data model

### 2.1 Common

```rust
type WorldDay = i64;            // index of world (solar) day
type Minute = i64;              // minute within the world day (may exceed day_min: tsunami arrivals)
type AbsMinute = i64;           // day * day_min + minute
type EntityId = String;         // stable string ids; Rust: interned u32 handles + string table [NEW]

/// Keyed, order-independent dice (owned by p6-checks): roll(key, sides) -> 1..=sides, uniform, depends only on
/// (seed, scope, key, sides). Key = canonical JSON array of parts ("subkey").
trait Dice { fn roll(&self, key: &str, sides: u64) -> u64; }

/// Uniform in (0,1) used by hazards: u01(key...) = (roll(subkey("hz", key...), 1e9) - 0.5) / 1e9.
fn u01(dice: &impl Dice, key: &[KeyPart]) -> f64;
```

### 2.2 Hazards: site (facts of a place, derived purely from the planet)

```rust
struct Site {
    lat: f64, lon: f64,                 // deg
    cell: u32,                          // nearest planet cell
    land: bool,
    elev_m: f64,
    biome: Biome,                       // enum, see 3.1.1
    fuel: Option<FuelModel>,            // Anderson fuel of the biome (None = does not burn)
    cover: f64,                         // tree canopy share 0..1
    city_km: f64,                       // grid spacing of planet.refine(..,"city",9)
    slope_deg: f64,                     // local slope at the settlement point, 2 decimals
    up_deg: f64,                        // steepest rising slope above the point in the neighbourhood
    up_m: f64,                          // elevation gain of that slope
    river_q_m3s: Option<f64>,           // MEAN discharge of nearest river
    river_dist_km: Option<f64>,
    coast_km: Option<f64>,              // distance to sea (edge-corrected), None if no sea within reach
    sea_depth_m: Option<f64>,           // max depth of that sea
    quake_sources: Vec<QuakeSource>,
    plate_mm_yr: f64,
    edge_km: f64,                       // sqrt(cell area)
    volcanoes: Vec<VolcanoSource>,
    volcanism: f64,                     // multiplier of interior volcanism (Earth = 1)
    radius_km: f64,                     // planet radius (default 6371)
    g_m_s2: f64,                        // gravity_g * 9.80665
    precip_mm: f64,                     // annual
    t_mean_c: f64,
    t_cold_c: f64,                      // [NEW] (DECISIONS 29) cold season: colder solstice of the cell at the point's
                                        // elevation (3.1.3), 2 decimals; required on read; s09 3.2 turf below -10
    flux_ratio: Option<f64>,            // orbit-mean stellar flux / Earth's (eccentricity ignored)
}
struct QuakeSource { dist_km: f64, kind: QuakeKind, sea: bool, length_km: f64,
                     along: f64 /*[NEW] cosine between the fault and the direction to its middle*/ }
enum QuakeKind { Subduction, Collision, Transform, Ridge }
// [NEW] (DECISIONS 93) volcanoes: only in the schedule of the planet
enum FuelModel { Grass /*Anderson 1*/, Brush /*5*/, Litter /*8*/, Timber /*10*/ }
```

Rate tables (cached by the caller per site and per day length):

```rust
struct QuakeRow   { mw: f64, dist_km: f64, kind: QuakeKind, sea: bool, rate_per_world_day: f64 }
// [NEW] (DECISIONS 93) events of the planet schedule that reach the site: quakes from Mw 6.5, eruptions, waves, blasts
struct HazardTables { quakes: Vec<QuakeRow>, planet: Vec<HazardEvent>, year_days: f64 }
```

### 2.3 Hazards: daily state (persisted)

```rust
struct HazardState {
    version: u8,                        // 1
    day: Option<WorldDay>,              // last stepped day
    fuel: EnumMap<FuelModel, f64>,      // dead fuel moisture %, init 35.0 (M_SAT) for all four
    swe_mm: f64,                        // snow water equivalent on ground, mm
    snow_melted: bool,                  // "has the pack melted since the last snowfall" (albedo switch)
    snow_unseen_mm: Option<f64>,        // [NEW] most snow from before the first stepped day that may still lie, mm;
                                        // 0 = swe_mm is all; None = no bound (DECISIONS.md 56)
    hn: [f64; 3],                       // new snow depth cm, last 3 days (ring)
    in3: [f64; 3],                      // water input (rain + melt) mm, last 3 days (ring)
    rain72: VecDeque<f64>,              // hourly water input mm, last 72 hours
    stage: f64,                         // last river stage ratio (3-day input / bankfull 3-day input)
    fires: Vec<Wildfire>,               // at most MAX_FIRES = 8, nearest first
    mains: Vec<MainShock>,              // main shocks still producing aftershocks
    drought: bool,
    fire_n: u32,                        // wildfire id counter
    today: DaySummary,                  // diagnostics (ros_max, swe, hn3_cm, stage, gust_max, thunder_h, fuel)
}
struct Wildfire {
    id: String,                         // "wf{n}"
    day0: WorldDay, dist_km: f64, bearing_deg: f64,  // from settlement centre; dist 3 decimals, bearing 1
    fuel: FuelModel,
    head_m: f64,                        // cumulative head-fire run, m
    area_ha: f64, ros_m_s: f64, front_m: f64,
    seen: bool,                         // [NEW] its smoke rose above the horizon of the town (DECISIONS 65)
    at: bool,                           // has reached the settlement
    out: bool,
}
struct MainShock { mw: f64, day: WorldDay, dist_km: f64, minute: Minute }
```

### 2.4 Hazards: input rows

```rust
/// One hour of weather (owned by p4-weather). Missing numeric fields read as 0.
struct WeatherHour { temp_c: f64, rh_pct: f64, wind_ms: f64, gust_ms: f64, wind_dir_deg: f64 /*FROM*/,
                     rain_mm: f64, snow_mm: f64 /*water equiv.*/, precip_mm: f64, thunder: bool, storm: bool,
                     vapor_hpa: f64, pressure_hpa: f64, cloud: f64, fog: bool, sun_elevation_deg: f64 }
struct MonthClimate { precip_mm: f64, norm_precip_mm: f64, spi3: f64 }
```
`hours` for a world day has `n_h = max(1, round(day_min/60))` rows (one per hour; the last row covers any remainder).

### 2.5 Hazards: events

```rust
struct HazardEvent {
    id: String,              // "{kind}.d{day}.{index_in_day_output}"  (house fire: "house_fire.d{day}.{home}")
    day: WorldDay,
    minute: Minute,          // from start of day; can exceed the day (tsunami)
    dur_min: i64,            // default 1
    near: bool,              // touches the settlement (default true; wildfire ignition = false)
    kind: HazardKind,
}
enum HazardKind {
    Quake { mw: f64, dist_km: f64, mmi: f64, collapse: f64, main: bool, level: u8 /*0..4*/ },
    Tsunami { wave_m: f64, death: f64 },
    Blast { psi: f64, death: f64, collapse: f64, level: u8 },   // [NEW] (DECISIONS 93)
    Eruption { vei: f64, dist_km: f64, wet: bool, ash_m: f64, collapse: f64, pyro: bool, death: f64 },
    VolcanoSigns { days_left: u32, dist_km: f64 },
    Landslide { n: u32, roll: f64 }, Mudflow { n: u32, roll: f64 }, Avalanche { n: u32, roll: f64 },
    Storm { gust_ms: f64, level: u8, trees: f64, cover: f64 },
    Flood { depth_m: f64, rise_m_h: f64, fast: bool, onset: bool, flow_ms: f64 },
    Thunder { hours: u32, ng: f64 /*ground flashes per km2 this day*/ },
    LightningFire { roll: f64 },
    Wildfire { fire: String, dist_km: f64, bearing: f64, cause: IgnitionCause },
    WildfireReach { fire: String, fuel: FuelModel, moisture: f64, ros: f64, bearing: f64, bldg_p: f64 },
    HouseFire { place: PlaceId },
    Drought { loss: f64, spi3: f64 }, DroughtEnd { spi3: f64 },
}
```
Rounding in Python (keep for golden comparisons, otherwise optional): dist 2 dp in events, mmi 2, collapse 4,
gust 1, trees 3, depth 2, rise 3, flow 2, wave 2, death 4, ash 4, loss 3, spi3 2.

### 2.6 Hazards: consequences (world-side)

```rust
struct PlaceDamage { level: u8 /*1..4*/, cause: HazardCause, day: WorldDay }   // keeps max level
struct BurningPlace { fuel: FuelModel, area_m2: Option<f64>, moisture_pct: f64, day: WorldDay,
                      until: AbsMinute /*[NEW] end of the fire; required*/ }
struct Displaced { day: WorldDay, cause: HazardCause, home: Option<PlaceId> /*the home that was lost or fled*/ }
struct PriceShock { good: Good /*Grain*/, factor: f64, since: WorldDay }
enum HarmOutcome { None, Wounds(Vec<Wound>), Death(DeathCause) }
enum DeathCause { CrushedInCollapse, Drowned, SweptByWave, PyroclasticFlow, Buried, Lightning, Fire, Blast }
```

### 2.7 Scene

```rust
const CELL_M: f64 = 10.0; const GRID: usize = 41; const SIZE_M: f64 = 410.0; const AREA_KM2: f64 = 0.1681;

enum Tile { Sea, Lake, River, Open, Street, House, Yard }          // chars ~ l r . = # _
enum Medium { Land, Water, Underground }
/// passable tiles per medium
/// Land: Open|Street|Yard|River   Water: Sea|Lake|River   Underground: Open|Street|Yard
enum SettlementKind { Wild /*0*/, Hamlet /*<100*/, Village /*<2000*/, Town /*<100000*/, BigCity }

struct Ground {
    tiles: [[Tile; 41]; 41],            // row-major y, x
    biome: [[Biome; 41]; 41],
    t_c: f64,                           // mean temperature (centre sample)
    day_h: Option<f64>,                 // planet solar day hours (None if tidally locked / unknown / flat)
    real: bool,                         // true if from planet.refine("street", 41)
}

struct Creature {
    id: CreatureId,                     // "c{n}", contacts "k:{contact_id}", focus "hero"
    species: SpeciesId,
    mind: bool,                         // sapient
    medium: Medium,
    age_y: f64,
    dies_at: Option<i64>,               // scene minute of natural death (None for focus body)
    speed_m_min: f64,
    x: f64, y: f64,                     // metres in [0, 410)
    heading_rad: f64,
    alive: bool,
    full_until: i64,                    // predator digestion: no hunting until this scene minute
    eats: Vec<DietItem>,                // DietItem::Species(id) | DietItem::Sapient
    known_as: Option<ContactId>,        // a world contact (named person)
    bound_contact: Option<ContactId>,
    is_focus: bool,
    size_m: Option<f64>,
}
struct Group { species: SpeciesId, mind: bool, medium: Medium, count: u32, span_y: f64, speed_m_min: f64,
               eats: Vec<DietItem> }

struct SceneRequest {
    seed: u64, minute: i64 /*absolute world minute at open*/, place_key: String,
    point: ScenePoint, body: BodyDraft, roster: Vec<SpeciesCount>, contacts: Vec<ContactRef>,
    spot: Option<(f64, f64)>,           // where the body stood last time
}
struct ScenePoint { lat, lon, biome, elev_m, t_mean_c, is_land, local_people: u64, tech: TechEra, .. }
struct BodyDraft { species_id, age_years: f64, mass_kg, sex, stage: LifeStage, phase: u8 /*0 = infant*/ }
struct ContactRef { contact_id, name /*opaque label*/, species_id, age_years: f64, span_years: f64 }

struct SceneRun {
    format: u8, key: String, ground: Ground, origin: i64 /*world minute at open*/, minute: i64 /*since open*/,
    next_id: u32, rng: u64 /*splitmix64 state*/, creatures: Vec<Creature>,
    noted: HashMap<FactKey, FactValue>, fatal: Option<Fatal>, target: Option<(f64, f64)>,
    way: Vec<(f64, f64)>, groups: Vec<Group>, people_here: u64,
}
struct Fatal { cause: FatalCause /*Predator*/, minute: i64 }
```

### 2.8 Fight

```rust
struct FightState {
    arena: Arena,
    bodies: BTreeMap<FighterId, BodySheet>,     // physics sheet (owned by p6/body): id, body{mass_kg,height_m,
                                                // grip_kg, reaction_ms, sprint_m_s,..}, conditions, wounds,
                                                // blood_lost_l, skills, unconscious flag
    info: BTreeMap<FighterId, FighterInfo>,
    sides: BTreeMap<FighterId, SideId>,
    gear: BTreeMap<FighterId, Gear>,
    items: BTreeMap<ItemId, Item>,
    grabbed: BTreeMap<FighterId /*holder*/, Grab>,
    covers: BTreeMap<FighterId /*ward*/, FighterId /*coverer*/>,  // lives one moment
    formations: BTreeMap<SideId, Formation>,
    zones: BTreeMap<ZoneId, Zone>,
    env: FightEnv,
    status: BTreeMap<FighterId, BTreeSet<Status>>,
    forced: BTreeMap<FighterId, ForcedMove>,
    turns: BTreeMap<FighterId, TurnBudget>,     // reset every moment
    rear: BTreeMap<FighterId, RearContact>,
    carried: Vec<(FighterId /*carrier*/, FighterId /*body*/)>,
    moment: u32,
    time_s: f64,
}
struct Arena {
    pos: BTreeMap<EntityId, [f64; 2]>, facing_deg: BTreeMap<FighterId, f64>,
    places: BTreeMap<PlaceId, ArenaPlace>,
    body_r_m: Option<f64>,                      // body circle radius (from space.positions.body_radius_m)
}
struct ArenaPlace { pos: [f64; 2], r_m: f64, kind: PlaceKind, beyond: Option<[f64; 2]>, drop_m: Option<f64>,
                    surface: Option<Surface>, line: Option<SideId> }
enum PlaceKind { Ground, Water, Edge, Door, Gap, Exit }
struct FighterInfo { kind: FighterKind /*Person|Beast*/, width_m: Option<f64>, species: Option<SpeciesId>,
                     species_card: Option<SpeciesCard>, age: Option<f64>, natural: Vec<WeaponRec>,
                     buoyancy_n: Option<f64>, hungry: bool, eats: Vec<DietItem> }
struct SpeciesCard { run: bool, swim: bool }   // the answers to the species needs of 5.2 for this body, by s03 3.34
                                               // (DECISIONS 42); None = nothing refused
struct Gear { hands: Vec<Option<ItemId>> /*len 2 for humans*/, worn: Vec<ArmorRec>, carried: Vec<ItemId> }
struct Item { kind: ItemKind /*Weapon|Shield|Bandage|Tourniquet|Thing*/, weapon: Option<WeaponRec>,
              mass_kg: f64, wet_mass_kg: Option<f64>, width_m: Option<f64>, pos: Option<[f64; 2]>, consumed: bool }
struct WeaponRec { name: String, skill: Skill, kind: DamageKind, mass_kg: f64, speed_m_s: f64, contact_cm2: f64,
                   reach_m: f64, range_m: Option<f64>, powered: Power }
struct Grab { target: EntityId, what: GrabWhat /*Body|Item*/ }
struct Zone { holder: SideId, places: Vec<PlaceId> }
enum Status { Fled, Captive, Surrendered, Panic, Out, Afloat, Under, Frozen, Holding, Drowned, Fainted, Dead, Grabbed }
struct ForcedMove { actor: FighterId, verb: ForcedVerb, cause: ForcedCause, until_s: Option<f64>,
                    target: Option<FighterId> }
enum ForcedVerb { Lie, Collapse, Swept, Flee, Pushed, Escape }
enum ForcedCause { Panic, Shock, Pushed, Swept, Grabbed, Fell, Unconscious }
struct TurnBudget { action: f64, reaction: f64, move_m: f64 }   // start_turn: action 1, reaction 1,
                                                                 // move_m = effective_speed * round_s
struct RearContact { of: Vec<FighterId>, facing: BTreeMap<FighterId, f64> /*facing at breach time*/ }
struct Move { actor: FighterId, key: MoveKey, target: Option<EntityId>, target_kind: TargetKind }
enum TargetKind { Enemy, AllyUp, AllyDown, Place, Item, Door, None }
struct FightEvent { code: EventCode, actor: Option<EntityId>, target: Option<EntityId>, forced: bool,
                    part: Option<BodyPart>, sound: Option<SoundKind>, moment: u32,
                    data: EventData /*typed per code*/ }   // no ops: they stay in MomentResult.ops (DECISIONS 37)
enum Op {   // state mutation; applied in order by apply()
    Wound(FighterId, Wound) /*idempotent by wound id*/, Cond(FighterId, Condition, bool, Option<f64>),
    Sheet(FighterId, BodySheet), Pos(EntityId, [f64;2]), Facing(FighterId, f64),
    Status(FighterId, Status, bool), Grab(FighterId, EntityId, GrabWhat),
    Release(FighterId, EntityId) /*holder, target; nothing if he no longer holds it*/,
    Cover(FighterId /*ward*/, FighterId), Uncover(FighterId), ItemTo(ItemId, Option<FighterId>, Option<[f64;2]>),
    ItemGone(ItemId), Forced(FighterId, Option<ForcedMove>), Turn(FighterId, TurnBudget),
    Rear(FighterId, Option<RearContact>), Carried(FighterId, FighterId),
}
```

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms — Hazards

### 3.1 Site derivation `site_of(planet, lat, lon)`

Pure function of the planet and point; result cached by caller (LRU 16 per (seed, settlement, lat5, lon5, day_min)).

**3.1.1 Biome tables** (Anderson H.E. 1982, *Aids to determining fuel models*, USDA GTR INT-122; canopy order of
magnitude Hansen et al. 2013, Science 342:850 [unverified]):

| biome | fuel | cover |
|---|---|---|
| tundra | grass | 0.02 |
| taiga | timber | 0.5 |
| temperate_forest | litter | 0.6 |
| temperate_rainforest | litter | 0.8 |
| grassland | grass | 0.03 |
| shrubland | brush | 0.1 |
| desert | brush | 0.01 |
| savanna | grass | 0.2 |
| tropical_seasonal_forest | litter | 0.6 |
| tropical_rainforest | litter | 0.85 |
| alpine | grass | 0.02 |
| wetland | grass | 0.1 |
| ocean, sea_ice, lake, ice_sheet, barren | None | 0.0 |

Integer biome codes map in this order: ocean, sea_ice, lake, ice_sheet, tundra, taiga, temperate_forest,
temperate_rainforest, grassland, shrubland, desert, savanna, tropical_seasonal_forest, tropical_rainforest, alpine,
wetland, barren.

**3.1.2 Slopes** `slope_grid(grid)` on an n x n elevation grid with spacing s (m), centre h = n/2:
- `gx = (z[h][h+1] - z[h][h-1]) / (2 s)`, `gy = (z[h+1][h] - z[h-1][h]) / (2 s)`;
  `slope_deg = atan(hypot(gx, gy))` in degrees.
- `up_deg` = max over all other cells with dz = z - z_centre > 0 of `atan(dz / (hypot(dr, dc) * s))`; `up_m` = that dz.
- Two grids: `refine(lat, lon, "city", 9)` (slope and first up) and `refine(lat, lon, "district", 5)`; if the district
  up angle is larger it replaces (up_deg, up_m). `slope_at` = city-grid slope only, rounded 2 dp. Test: plane
  z = tan(20°)·x gives exactly 20.0.

**3.1.3 Plates and quake sources.** Plate speed `plate_mm_yr = 50 * heat_flow / 0.087` (Earth heat flow 0.087 W/m2,
Pollack et al. 1993; typical plate speed 50 mm/yr, DeMets et al. 2010 MORVEL) [approximation]. Cell edge
`edge = sqrt(cell_area_km2)`. BFS over cell neighbours up to `floor(FAR_KM / max(edge,1)) + 1` edges, FAR_KM = 2000 km
(beyond it even Mw 9.6 is not felt at MMI V). For every reached cell j (sorted by id), great-circle distance d
(haversine on planet radius):
- boundary code → kind: 0 none, 1 collision, 2 subduction, 3 island_arc, 4 ridge, 5 rift, 6 transform; mapping to
  quake kind: subduction→subduction, island_arc→subduction, collision→collision, transform→transform, ridge→ridge,
  rift→ridge. If kind is a quake kind and d ≤ 2000: push `QuakeSource{d (1dp), kind, sea_j, edge (1dp), along}` ([NEW] `along`: cosine between the run of the boundary and the direction
  from the site to the cell; DECISIONS 89); if the
  boundary is subduction or island_arc and the cell is land, record d as an arc cell.
- volcano column and arc cells: read by the list of volcanoes of the planet, not by the site [NEW] (DECISIONS 93).
- coast [NEW] (DECISIONS 89): the first sea on the way to each of the six nearest sea cells, the nearest of them; remember its sea_id.
- [NEW] (DECISIONS 93) The list of volcanoes of the planet has every cell with a volcano column >= 0.5 and every arc cell on land; there is no cap on
  their number.
- `coast_km` = the distance to that shore (1 dp) [NEW], without the half cell of before; `sea_depth_m` = max_depth of the sea with that id (0 → None).
- River mean discharge: if the fine sample has `river_width_m` (bankfull width): `q = channel_discharge(width) / bankfull_ratio()`;
  else if the cell's `flow_km3y > 0`: `q = flow_km3y * 1e9 / YEAR_S`; else None.
- `g = gravity_g * 9.80665`; `radius_km` default 6371; `volcanism` default 1.0.
- [NEW] (DECISIONS 89) A river counts only with a known distance from it; without one the site is not flooded.
- [NEW] (DECISIONS 29) Cold season: `t_cold_c = min(t_jan, t_jul) + (t_mean_c - cell t_mean_c)` (2 dp): the colder of the
  two solstice columns of the cell (w1 3.18.2), moved to the elevation of the point by the difference of the annual
  means. With `t_mean_c`, `precip_mm`, `biome` and `slope_deg` it is the s09 3.2 climate that gives the wall and roof
  materials, and so the building and roof class of 3.10.

**3.1.4 Channel hydraulics (owned by planet/hydrology; restated).** Leopold & Maddock 1953, USGS PP 252:
`WIDTH_EXP 0.5, DEPTH_EXP 0.4`; station exponents b = 0.26, f = 0.40, `STATION_SPEED_EXP = 1 - 0.26 - 0.40 = 0.34`.
`BANKFULL_YEARS = 1.5` (Leopold, Wolman & Miller 1964); partial-series `T_p = -1/ln(1 - 1/1.5) = 0.9102 yr`;
`bankfull_ratio(year_days) = ln(max(T_p * year_days / 3, 1.0001))` (= 4.708 at 365.25; Todorovic & Woolhiser 1975
exponential daily depths). `WIDTH_K = 9.79 * r^(0.26-0.5) ≈ 6.75`, `DEPTH_K = 0.233`, `SPEED_K = 1/(WIDTH_K*DEPTH_K) ≈ 0.636`.
`channel_geometry(Q) = (Q^0.4 / (WIDTH_K*SPEED_K), WIDTH_K * Q^0.5)` as (depth, width); Q ≤ 0 → (0,0).
`channel_discharge(W) = (W/WIDTH_K)^2`.

### 3.2 Rate tables

**Quake** `quake_table(site, year_days)` where `year_days` = world days per Earth year
= `365.25 * 1440 / day_min` (rates of physics are per Earth year).
- MW_BINS = 5.0, 5.5, 6.0; bin k = [lo, hi), the last one ends at 6.5 [NEW] (DECISIONS 93): greater quakes come from the schedule of the planet.
- Per source: `mw = 0.5 * (lo + min(hi, KIND_MAX_MW[kind]))`; skip if the nearest point of the segment is farther
  than `radius_for_mmi(mw, FELT_MMI=4)` [NEW] (DECISIONS 89).
- `_seg_rate`: top = KIND_MAX_MW[kind]; 0 if lo ≥ top; `share = length_km * plate_mm_yr * KIND_WEIGHT[kind] / 5.0e6`;
  `rate_yr = max(0, N(lo) - N(min(hi, top))) * share`; row rate = rate_yr / year_days; keep if > 0.
- (p5) `N(mw) = 10^(8.2 - mw) * exp(-10^(1.5 (mw - 9)))` events/yr on Earth (tapered Gutenberg–Richter);
  KIND_WEIGHT {subduction 1.0, collision 0.25, transform 0.2, ridge 0.03}; KIND_MAX_MW {9.6, 8.6, 8.0, 7.0};
  EARTH_BOUNDARY_WEIGHT 5.0e6 km·mm/yr.
- (p5) `mmi_at(mw, d) = clamp(1.5 mw - 3.5 log10(max(d,5)) + 3, 1, 12)`;
  `radius_for_mmi(mw, I) = 10^((1.5 mw + 3 - I)/3.5)`.
- Test: a subduction source at 30 km yields rows all with mw < 6.5; a ridge source at 1900 km yields none.

**Volcano** [NEW] (DECISIONS 93). The site has no table of its own: eruptions come from the schedule of the planet. What an eruption does at a distance:
- (p5) `R(vei)`: log-linear interpolation of points (4,0.1),(5,0.02),(6,0.01),(7,0.001),(8,2e-5),(8.8,1e-6) per yr;
  clamp to ends. `ash_scale_km = 20 vol^(1/3)`; `ash_thickness_m(vol,d) = vol/(2π rs²) * 1000 * exp(-d/rs)`;
  `pyroclastic_radius_km = 8 vol^(1/3)`.

### 3.3 Daily step `step_day(state, site, tables, hours, month, day, day_min, settle_km, dice) -> Vec<HazardEvent>`

Empty `hours` → no events, no state change. Order is significant (event ids use output index):

1. **Hourly loop** (section 3.4) — fuels, snow, wildfire ignition/spread, lightning roof fires.
2. New snow depth: `hn_cm = snow_day_mm * 1000 / NEW_SNOW_KG_M3(100) / 10` (= snow_mm numerically);
   push to ring `hn` (keep 3); `hn3 = sum(hn)`.
3. If any thunder hour: event `Thunder{hours, ng = 0.054 * thunder_h}`, near, from the first thunder hour to the end of the
   last one [NEW] (DECISIONS 65; it used to start at minute 0 and last the day).
4. **Storm**: `lvl = wind_damage(gust_max)`, `trees = tree_down_share(gust_max)`; if lvl > 0 or trees > 0: event Storm at
   `gust_h*60`, dur 180, with site.cover.
5. **Flood**: `inp = Σ rain_mm + melt_day`; `in_prev = in3[1] + in3[2]` (the two previous days); push inp into `in3`;
   `(stage, bank_ratio) = flood_stage(Σ in3, site.precip_mm)`; `prev = state.stage`; `state.stage = stage`. If river q:
   `over = overbank_depth_m(q, stage, bank_ratio)`; `above` = height of the lowest ground of the settlement
   over the river (slope at least 0.05°) [NEW] (DECISIONS 89);
   `depth = over - above`; if depth > 0: `rise = max hourly increment of flood_depths(q, in_prev, inputs, precip, above)`;
   minute = 60 × index of the rainiest hour (first max); event Flood{depth, rise, fast = flood_fast(rise, depth),
   onset = prev ≤ 1.0, flow_ms = river_speed_ms(q*bank_ratio*stage, q*bank_ratio)}, dur = day_min.
6. **Landslide / mudflow**: `ex = rain_exceedance(rain72)`, `p = landslide_p(ex, up_deg)`; if p > 0 and
   `u01(day,"slide") < p`: kind = Mudflow if river_dist_km < 1.0 else Landslide; minute =
   `floor(u01(day,"slidem") * n_h) * 60`, dur 10, `n = 1 + poisson(u01(day,"sliden"), ex - 1)`, `roll = u01(day,"slidew")`.
7. **Avalanche**: `p = avalanche_p(hn3, swe_mm, rain_on_snow, up_deg)`; if p > 0 and `u01(day,"aval") < p`: event at
   `floor(u01(day,"avalm")*n_h)*60`, dur 5, n 1, roll `u01(day,"avalw")`.
8. **Quakes** (3.6), 9. **Events of the planet schedule** (3.6, 3.7).
10. **Drought**: `dry = month.spi3 <= -1.0` (SPI ≤ −1 "moderately dry", McKee et al. 1993 [NEW citation]); if
    dry ≠ state.drought: event Drought{loss = crop_loss(month.precip, month.norm, need of the crop)} or DroughtEnd{loss 0} at minute 0,
    dur day_min; flip the flag.
11. Summary `today`; `state.day = day`.

Helper `poisson(u, mean)`: inverse CDF from one uniform: mean ≤ 0 → 0; k=0, p=e^-mean, acc=p; while u > acc and k < 1000:
k+=1; p *= mean/k; acc += p; return k. Helper `pick(rows, u, col)`: cumulative by weight col; first row with
`u*total <= acc`; else last.

### 3.4 Hourly loop

`slow = Timber if site.fuel == Timber else Litter`; `horizon_km = sqrt(2 * radius_km*1000 * PLUME_TOP_M) / 1000` with
PLUME_TOP_M = 1000 m [unverified; Briggs plume rise in Hanna, Briggs & Hosker 1982 would need stability] (Earth:
≈ 112.9 km). For each hour h (row):
1. For each of the four fuel classes: `m ← step_fuel(m, row, class)` (all classes, regardless of site fuel).
2. `rain_on_snow += rain` if swe > 0 (before the snow step).
3. Snow: `(swe, melted, melt) = snow_step(swe, melted, row, flux_ratio)` (owned by space/snow: add snowfall; fresh snow
   resets `melted`; albedo 0.80 fresh / 0.40 melted; melt = min(swe, energy-balance potential); see p4/space spec).
   `inputs.push(rain + melt)`; `rain72.push(rain + melt)` (keep 72); `snow_day += snow_mm`.
4. Track `gust_max` and its hour (strictly greater replaces).
5. `covered = swe > 0`; `ros = 0 if covered or no fuel else fire_danger(fuel, m_fuel, wind)`; `ros_max`.
6. Thunder hour: `thunder_h += 1`; if fuel and not covered: `rho = 0.054 * lightning_fire_p(fuel, m, temp)` [NEW]
   (DECISIONS 65), density per km2 of fires that spread → `ignite` (below). Roof strike: `a = π settle_km²`; dry_roof = fuel[Timber] < mx(Timber)=25`;
   `p_roof = 0.054 * a * LCC_SHARE(0.2) * (dry_roof ? 1 : 0)`; if `u01(day,"roof",h) < 1 - exp(-p_roof)`: event
   LightningFire at `h*60 + 30`, dur 60, roll `u01(day,"roofwho",h)`.
7. `spread` all fires for this hour.
After the loop drop fires with `out`.

**Ignition** (Poisson field of nearest ignitions): r² starts at settle_km²; for k = 0.. < MAX_FIRES(8):
`e = -ln(max(1e-12, 1 - u01(day,"ign",h,k)))`; `r² += e / (π rho)`; `r = sqrt(r²)`; stop if r > horizon. New fire
`wf{++fire_n}`, bearing `360 * u01(day,"ignb",h,k)`, not `seen`, no event yet. After: sort fires by dist, truncate to 8.

**Spread** per hour, per live fire: `if covered or fuel[slow] >= mx(fire.fuel): out = true` (rain-soaked slow fuels
extinguish). Else `m = fuel[fire.fuel]`; `along = cos(wind_from - bearing)` (wind blowing FROM the fire's bearing pushes it
toward the settlement); `toward = ros(fuel, m, wind, along)`; `head = ros(fuel, m, wind, 1)`; `head_m += head*3600`;
`lb = length_breadth(wind, fuel)`; `area_ha = π/4 * head_m² / lb / 1e4`; `front_m = head_m / lb`. If not `at`:
`dist_km = max(0, dist_km - toward * 3.6)`; [NEW] (DECISIONS 65) if not `seen` and
`dist_km ≤ sqrt(2 * radius_km*1000 * top) / 1000` with `top = min(PLUME_TOP_M, smoke_rise_m(burn_kg_s, m, wind))`: `seen = true`,
event Wildfire{dist, bearing, near:false, cause: Lightning} at h*60, once per fire (a fire that ends unseen has no event); if ≤ settle_km: `at = true`, event WildfireReach at h*60, dur day_min,
`bldg_p = ignition_probability(Timber, fuel[Timber], temp, Ember)`; else if dist > horizon: out.

### 3.5 Weather-hazard formulas (`sky`)

- **EMC** (Simard 1968, NFDRS), T in °F = 1.8 T_c + 32, H = clamp(rh, 0, 100):
  H < 10: `0.03229 + 0.281073 H - 0.000578 H T`; H < 50: `2.22749 + 0.160107 H - 0.01478 T`;
  else `21.0606 + 0.005565 H² - 0.00035 H T - 0.483199 H`.
- **step_fuel**: target = 35.0 (M_SAT, Fosberg & Deeming 1971; NFDRS 1978) if rain_mm > 0 else EMC;
  `m + (target - m) * (1 - exp(-1/TL))`, time lags TL (Deeming et al. 1977, GTR INT-39): grass 1 h, brush 1 h,
  litter 10 h, timber 100 h.
- **Fuel models** (owned by space/fire; Anderson 1982): ROS ch/h, load t/ac, depth ft, σ 1/ft, Mx %, WAF:
  grass 78, 0.74, 1.0, 3500, 12, 0.36; brush 18, 3.5, 2.0, 2000, 20, 0.42; litter 1.6, 5.0, 0.2, 2000, 30, 0.28;
  timber 7.9, 12.0, 1.0, 2000, 25, 0.36. ros_ref = ch/h × 20.1168/3600 m/s; load_kg_m2 = t/ac × 0.2242 (tons/acre).
- **ros_m_s(fuel, M, wind10, along)** (Rothermel 1972 wind factor, Anderson tables as reference at 5 mph and 8 %):
  `eta(M) = 0 if M/Mx >= 1 else max(0, 1 - 2.59 r + 5.11 r² - 3.52 r³)`;
  `mid = wind10 * WAF * max(0, along)`; φw(U) with U ft/min = m/s / 0.3048 × 60, β = (load_kg_m2/4.8824)/(depth·ρp),
  `β_op = 3.348 σ^-0.8189`, `C = 7.47 e^(-0.133 σ^0.55)`, `B = 0.02526 σ^0.54`, `E = 0.715 e^(-3.59e-4 σ)`,
  `φw = C U^B (β/β_op)^-E`; `ros = ros_ref * (1+φw(mid)) / (1+φw(2.2352)) * eta(M) / eta(8)`.
  (ρp particle density = 32 lb/ft3 in Rothermel; take constant from space/fire spec.)
- **ignition_probability(fuel, M, T, tool)**: M ≥ Mx → 0; Flame → 1; Spark/Ember (Schroeder 1969):
  `Q = 144.5 - 0.266T - 0.00058T² - 0.01TM + 18.54(1 - e^(-0.151M)) + 6.4M`; `χ = (344 - Q)/10`; χ ≤ 0 → 0;
  `min(1, 0.000923 χ^3.6 / 50)`.
- **fire_danger** = ros(fuel, M, wind, along 1) (0 if no fuel).
- **Lightning** (MacGorman et al. 1984; IEEE Std 1410): `flashes_per_km2(TH) = 0.054 * max(0, TH)` (linearised per thunder
  hour); LCC_SHARE = 0.2 (Latham & Williams 2001); `lightning_ignition_p = 0.2 * ignition_probability(fuel, M, T, Flame)`;
  [NEW] (DECISIONS 65) `lightning_fire_p = lightning_ignition_p * ignition_probability(fuel, M, T, Ember) * LCC_SPREAD_SHARE`,
  the chance of a fire that spreads, `LCC_SPREAD_SHARE = 0.003` [unverified];
  strike attraction radius (Eriksson 1987) `Ra = 0.84 * 30^0.74 * max(0.5, h)^0.6` m (median 30 kA),
  `strike_area_km2 = π Ra² / 1e6`; STRIKE_DEATH = 0.1 (≈90 % survive, Holle et al.).
- **length_breadth** (Anderson 1983, GTR INT-305): `u = wind * WAF * 2.23694` mph;
  `max(1, 0.936 e^(0.2566u) + 0.461 e^(-0.1548u) - 0.397)`.
- **fire_burn_kg_s** = `max(0,ros) * max(0,front) * load_kg_m2`.
- **smoke_rise_m** [NEW] (DECISIONS 65; Briggs 1971 final rise in neutral air, in Hanna, Briggs & Hosker 1982):
  `F = 8.8e-6 * burn_kg_s * wood_ncv_dry(M) * (1 - 0.3)` m4/s3; `21.425 F^0.75 / u` if F < 55, else `38.71 F^0.6 / u`; u = max(1, wind).
- **Wind damage** (EF scale rev. 2, 2006, TTU WSEC; FR12 one/two-family house; 3-s gusts): thresholds in mph ×0.44704:
  65 → 1, 122 → 2 (DOD6 roof sections), 132 → 3 (exterior walls), 152 → 4 (most walls). (97 mph is still level 1.)
  `wind_damage(g)` = highest level whose threshold ≤ g. Trees: branch 74 mph (33.08 m/s), snap 110 mph (49.17 m/s);
  `tree_down_share = clamp((g - 33.08)/(49.17 - 33.08), 0, 1)` [the 91/110 values disagree with the EF table
  columns 60/74/94/107/143 hardwood, 60/75/87/104/131 softwood — see §9].
- **flood_stage(input3, P_yr, year_days=365.25)**: `m = max(P,1)/year_days`; `bank = 3 m * bankfull_ratio(year_days)`;
  returns `(input3 / bank, bank/(3m))` (second = bankfull_ratio).
- **overbank_depth_m(q_mean, stage, ratio)**: None or stage ≤ 1 → 0; `q_bf = q_mean*ratio`;
  `depth(q_bf*stage) - depth(q_bf)` from channel_geometry (upper bound: floodplain storage ignored).
- **river_speed_ms(q, q_bf)**: either ≤ 0 → 0; `(D,W) = channel_geometry(q_bf)`; `v = q_bf/(W D) * (q/q_bf)^0.34`.
- **flood_fast(rise, depth)** = rise ≥ 0.5 m/h AND depth ≥ 2.1 m (Jonkman et al. 2008, Nat. Hazards 46:353, eq 16–17).
- **drown_share(depth, fast)** = Φ((ln h − μ)/σ), fast (1.46, 0.28), slow (7.60, 2.75); 0 for h ≤ 0. Curves cross at
  h ≈ 2.15 m.
- **flood_depths(q, in_prev, inputs, P, above)**: running total starts at in_prev, vector = [0]+inputs; for each,
  `total += w; depth_i = max(0, overbank(q, stage(total)) - above)` → n_h + 1 values; rise = max adjacent difference
  (default 0). All day water is assumed to arrive in the river in the hour it falls (no routing) → upper bound.
- **crop_loss(P, norm, need)** (Doorenbos & Kassam 1979, FAO-33; Ky grain 1.05): norm ≤ 0 → 0;
  `clamp(1.05 * clamp(1 - P/min(norm, need), 0, 1), 0, 1)`; [NEW] (DECISIONS 89) `need` = potential evapotranspiration of the time: rain above it was no use to
  the crop.

### 3.6 Earthquakes and aftershocks

Per day: `day_earth = day_min / 1440` (Earth days per world day; Omori time unit = Earth day, SI 86 400 s).
- Main shock: `λ = Σ rows.rate`; if rows and `u01(day,"eq") < 1 - e^-λ`: row = pick by rate with `u01(day,"eqrow")`;
  minute = `floor(u01(day,"eqm") * day_min)`; the shock starts at the share `u01(day,"eqpos")` of the length of the
  segment, and d is the distance to that point [NEW] (DECISIONS 89); shake(main=true); push MainShock. [NEW] (DECISIONS 93) Shocks from Mw 6.5, their
  aftershocks and their waves come from the schedule of the planet and use the same formulas.
- **shake**: `mmi = mmi_at(mw, d)`; if < 4 (MMI IV felt indoors) nothing; `collapse = min(1, mmi_death_share(mmi)/0.1)`;
  event Quake{level = clamp(round(mmi - 5), 0, 4)}. (p5) `mmi_death_share(I) = 0 if I<6 else min(1, 10^(0.75 (I-12)))`;
  COLLAPSE_LETHALITY 0.1 (10–20 % of occupants of collapsed masonry die, Coburn & Spence 2002 table 9.3, lower bound),
  INJURED_PER_DEATH 3.
- **Aftershocks** (Reasenberg & Jones 1989, Science 243:1173; a −1.67, b 0.91, c 0.05, p 1.08) for each main m:
  `age = day - m.day`; `t0 = age*day_earth`; `t1 = t0 + day_earth`; `floor = max(4.0, m.mw - 2.0)`;
  start = m.minute if age == 0 else 0; `n = aftershock_n(m.mw, floor, t0, t1)` where
  `aftershock_n = max(0, 10^(a + b(Mm - Mmin)) * (F(t1) - F(t0)))`, `F(t) = (t + c)^(1-p)/(1-p)`.
  Count `poisson(u01(day,"as",m.day), n)`; for each j: `mw = floor - log10(max(1e-9, u01(day,"asm",m.day,j))) / b`
  (GR magnitude), capped at `m.mw - 1.2` (Båth 1965); minute `start + floor(u01(day,"ast",m.day,j)*(day_min-start))`;
  shake(main=false) with the main's distance. Keep the main if `aftershock_n(m.mw, floor, t1, t1 + day_earth) >= 0.01`
  (expected at least once per hundred days).
- **tsunami(mw, d, site)** (p5): None if no coast or mw < 7; `deep = sea_depth_m or 4000`;
  wave = `quake_tsunami_coast_m(mw, d, deep)`: `slip = M0/(4e10 * L W 1e6)`, `M0 = 10^(1.5mw+9.1)`,
  `L = 10^(-2.477 + 0.585 mw)`, `W = 10^(-0.882 + 0.351 mw)` km (Strasser et al. 2010),
  `source = 0.5 slip`; `r = max(d, L/2)`; `spread = sqrt((L/2)/r)`; `damping = e^(-r/15000)`; `green = (max(deep,10)/10)^0.25`;
  wave = source·green·spread·damping. `speed = sqrt(g deep)`; ≤ 0 → None; `arrive_min = (d + coast_km)*1000/speed/60`;
  `death = wave_death_share(wave, elev)` = 0 if wave − max(elev,0) ≤ 0.5 else min(0.6, 0.015·effective).
  [NEW] (DECISIONS 89) The wave runs inland `min(wave/1.5, 15)` km and never over ground higher than itself; a place beyond has no water.

### 3.7 Volcano

- [NEW] (DECISIONS 93) Eruptions (from VEI 4) come from the schedule of the planet, at their own instant, with the same key in a day and in a skip.
  Because the schedule is known ahead, *future* eruptions are known today (used for precursors).
- On its day: `tail = hours[min(minute/60, n_h-1)..]`; wet = any rain_mm > 0
  in tail (missing rows/keys → dry); `e = eruption(vei, d, site, wet)`; event Eruption, dur day_min.
- **eruption**: `vol = 10^(vei-5)`; `ash = ash_thickness_m(vol, d)`; `pyro = d <= pyroclastic_radius_km(vol)`;
  `collapse = ash_collapse_share(ash, g, wet, Timber)`; `death = pyro ? 1 : 0`.
- **ash_collapse_share(ash, g, wet, roof)** (Spence et al. 2005, NHESS 5:477): ash ≤ 0 → 0;
  `load_kPa = ash * rho * g / 1000`, rho dry 1400 (mid of 1200–1600), wet 1750 (mid of 1500–2000) kg/m3;
  roof (mean, σ) kPa: timber (4.5, 0.9), sap (2.5, 0.5), rc_old (9.5, 1.9); `Φ((load - mean)/σ)`. Tests: at
  load = mean → 0.5; at mean + σ (dry) → Φ(1); monotone in ash; wet ≥ dry.
- **Precursors**: for k = 1..=60 (PRECURSOR_DAYS): if an eruption of the schedule comes on day + k (`coming`) and `u01(day+k,"vosign") < 0.8` (reliability,
  physics catalog): event VolcanoSigns{days_left: k, dist} at minute 0, dur day_min; break (nearest only).

### 3.8 Landslide and avalanche probabilities

- `rain_exceedance(hourly)` (Caine 1980, Geogr. Ann. 62A: I = 14.82 D^−0.39 mm/h): durations 1,3,6,12,24,48,72 h
  (stop when longer than history); `best = max(mean(last d) / (14.82 d^-0.39))`.
- `landslide_p(ex, up)` (Selby 1993: shallow slides > 15°, φ ≈ 35°): ex ≤ 1 or up < 15° → 0;
  `steep = min(1, tan up / tan 35°)`; `(1 - e^-(ex-1)) * steep`.
- `avalanche_p(hn3, swe, ros, up)` (McClung & Schaerer 2006; Schweizer et al. 2003): requires 28° ≤ up ≤ 55° and
  swe > 0; `dry = 1 - e^(-max(0, hn3 - 30)/30)`; `wet = swe >= 10 ? 1 - e^(-max(0,ros)/max(swe,1)) : 0`;
  `1 - (1-dry)(1-wet)`.

### 3.9 Household fires (`human_fire` + world glue)

`λ = (343000/128e6) * 0.49 / (365.25 * 1 h) ≈ 3.595e-6` fires per open-flame hour (NFPA Home Structure Fires 2017–2021:
≈343 000/yr in 128 M US households, 49 % cooking [unverified]; ATUS ≈1 h cooking/day [unverified]).
`flame_hours(tech, temps, dark_awake_h, cook_h)`, `cook_h = cook_hours(day_min)` = 1 h per 24 h [NEW] (DECISIONS 89): hours = cook_h; if the era has a hearth (hearth for tech ≤ iron,
stove ≤ early_modern, range = industrial, none for modern): hours = max(hours, #hours with T < 15.5 °C); if the era
has a light (oil_lamp ≤ iron, candle ≤ early_modern, kerosene = industrial, none modern): hours += dark_awake_h.
`p_day = 1 - exp(-λ * flame_hours)`. [NEW] (DECISIONS 90) One roll per home place over the hearths of the site (`hz::draw`), with the hazard dice of the site → event
HouseFire `house_fire.d{day}.{address}` at `floor(u * day_min)`, dur 60; it strikes like every other event (3.10), and the whole dwelling burns: damage 4.

### 3.10 Consequences (world glue — engine mechanics, specify as `hazards::consequence`)

Processed in (abs minute, id) order once the world clock passes the event start; each event once.
[NEW] (DECISIONS 65) An event strikes at its own minute: the world strikes who is outside scenes then, a scene whom it holds.
- Drought → grain price factor `(1 - min(0.95, loss))^(1/ε)` with ε = grain demand elasticity (configuration, negative;
  Python needs an "owner decision" — the engine takes it from `SimConfig.hazards.grain_demand_elasticity` (config key
  `sim.hazards.grain_demand_elasticity`) through `HazardParams::from_config`, default [NEW] −0.3; at most −0.01 [NEW]
  (DECISIONS 29), so that the factor stays finite at a loss of 0.95); DroughtEnd removes the shock.
  [NEW] (DECISIONS 89) The factor goes to its new value in a straight line over 120 days, and back to 1 in the same way.
- Not `near`, Wildfire (first sight of its smoke), VolcanoSigns → no physical consequence (rumour only).
- [NEW] (DECISIONS 65) Thunder is told (rumour) only when it struck somebody.
- Flood: only if depth > yesterday's max flood depth or onset (no new victims for a non-rising flood).
- Hit places: slides/avalanche → `n` places chosen by `u01(eid,"place",k)` over sorted place ids, deduplicated; house
  fire → its place; lightning fire → at most one indoor place, by the roof-strike rule below.
- [NEW] (DECISIONS 29) Roof strike: the LightningFire roll of 3.4 is for a strike on any roof of the settlement disc, but
  the graph holds only the modelled buildings (indoor places grouped by `home`, a place without one is its own building;
  sorted by that id; count `N`). `q = min(ROOF_COLLECT_KM2 / (π settle_km²), 1 / N)` (disc not finite or ≤ 0 → `1 / N`),
  `ROOF_COLLECT_KM2 = 4.65e-4` km2 (IEC 62305-2 Annex A collection area of a 10 x 7 m house 4 m high, ~930 m2, times
  location factor 0.5) [unverified]. With `u = u01(eid,"place",0)`, building i (from 0) is hit when u ∈ [i·q, (i+1)·q);
  u ≥ N·q → the strike fell on a roof that is not modelled and no place is hit. In a hit building with several indoor
  places the one that burns is `floor(u01(eid,"room") * rooms)` over their sorted ids.
- Places of the daily step (DECISIONS 63): every place of the site graph, indoor and outdoor, plus the homes the graph does
  not have (a home is a roof). A place knows its home: the nearest of itself and its parents that is somebody's home.
  A home left before the day is a ruin and no place.
- Collapse per place (outdoor never): slides → place ∈ hit; quake/eruption share = event.collapse; storm share
  {level 3: 0.5, level 4: 1.0} (EF threshold = median, half the houses fail); collapsed if `u01(eid, place, "col") < share`.
  [NEW] (DECISIONS 29) The share is per building class: `event.collapse` is the share of light timber (timber walls
  for a quake, timber roof for ash; no class is assumed for a place without one); another class is computed from the
  event's MMI (shifted, but only from MMI 6 up: below it no class collapses), ash load or gust. Storms
  use the lognormal wind curve of the class by default; the level shares above are `WindFragility::Legacy`.
- Place damage level: collapsed → 4; quake/storm min(3, level); flood depth at the place ([NEW] `flood_depth_at`, DECISIONS 89: each building has its own fixed
  point in the disc) 0 → 0, < 0.5 → 1, < 2 → 2, else 3;
  tsunami 4 where the wave reaches the place, else 0; burnt indoors → 4; eruption 1 if ash ≥ 0.01 m; hit by slide → 4. Damage keeps the max level.
- Burning: lightning/house fire → hit place burns timber at current timber moisture; wildfire reach → outdoor
  field, yard and forest [NEW] burn (fuel and moisture of the front, damage 2), other outdoor places do not;
  indoor places ignite with `u01(eid,place,"ember") < bldg_p * ember_factor` (damage 4), `ember_factor` of the
  building class [NEW] (DECISIONS 29): timber 1, earthen and masonry 0.5, concrete 0.2.
- People of the settlement (living; who is held by an active scene is struck by that scene, 6.1): `u = u01(eid, who, "harm")`. On a day an
  Active or Scene site was stepped through, each is where the trail of the whereabouts registry has him at the start of the
  event (s09 3.6 `spot_at`, DECISIONS 65), which is now [NEW] (DECISIONS 65); who was at another site then, or between two, is not
  met at all. On any other day (a Background site, a folded or a missed
  day) nobody moved and each is at his home, or where the scene has him that holds him (DECISIONS 63). Who is
  on the road or in no known place is in no place: he counts as outdoors, and only the lines below that need no hit,
  collapsed or burning place reach him.
  - eruption with pyro → dies (pyroclastic flow), whether or not the place collapsed [NEW] (DECISIONS 29: a fallen
    roof is no shelter from the flow).
  - collapsed: u < 0.1 → death (crushed); u < 0.1·(1+3) = 0.4 → crush wound (severity 4, body part from
    `pick_part(1 + floor(u01(eid,who,"part")*100))`); else knock-down fall wound from centre-of-mass height
    `0.55 * height` (Winter 2009) onto wood (indoor) / soil (outdoor).
  - quake (not collapsed): MMI ≥ 8 → knock-down wound.
  - storm outdoors: u < trees·cover → crush wound.
  - flood: u < drown_share(depth at his place, fast) → drowned. tsunami: u < death → swept, where the wave reaches.
  - [NEW] (DECISIONS 89, 93) blast: u < death → dies. Inside a burning dwelling: u < HOME_FIRE_DEATH_P = 0.00433 → dies in the fire, else a burn
    wound of severity 2 for 4.11 times as many.
  - slide in hit place outdoors: u < BURIAL_DEATH 0.7 (≈30 % survive after 35 min unrescued, Brugger et al. 2001
    [unverified]) → buried, else crush wound.
  - thunder outdoors: `p = ng * strike_area_km2(height)`; u < p → with `u01(eid,who,"strike") < 0.1` death else
    burn wound severity 2.
  - wildfire reach and the person's place is burning → `Fled { displaced }`. `displaced` is Some, and the home is lost, only
    if that place is his home or an indoor place of it (told once, kept in `ledger.fled`); from any other place, his own
    yard included, it is None: he keeps his home (told once per event).
- Displacement: anybody whose home, or an indoor place of it (not the yard), has damage level ≥ 3 from this event's day is
  displaced, wherever he stands (rehoming triggered).
  [NEW] (DECISIONS 29) once per person and home, so who was rehomed can lose the next home too. The same holds for the
  record of fleeing a wildfire; without a home every fire counts.
- Expected lethality (threat intensity for fear response in a scene): collapsed 0.1 (an eruption: max(0.1, death));
  tsunami death; eruption death + 0.1·collapse; quake indoors 0.1·collapse; storm outdoors trees·cover·crush_lethality [NEW] (DECISIONS 89); slides outdoors 0.7, indoors 0.1; flood
  drown_share(depth at the place, fast); thunder outdoors `ng * strike_area_km2(height) * 0.1` (0.1 = death share of a strike); any
  other event 0. `collapse` is the share of the person's building class.
  - [NEW] (DECISIONS 29) Outside scenes the daily pass reports this figure as `WorldEffect::Threat` for everyone the event
    threatened and did not kill (at least HOME_FIRE_DEATH_P where the event set their place burning), and the
    world raises their stored fear from it (s07 8.5). A slide threatens only the people of the places it hit (a person
    with no place: 0). Only an event that started on the settled day gives a `Threat`; the wounds of an older one (a
    catch-up) are marked `fresh: false`.
  - In a scene the fear check of each starting event uses that event's own figure, by the same rule (the home-fire
    minimum included), not the highest of the window's events, with two exceptions (w2 3.6): a flood uses the water threat (depth against chest height, raised by flow),
    not drown_share, so the same flood gives a different intensity in a scene and in the daily pass; thunder harms but
    starts no fear check of its own.
- Scene-time hazards: events whose [start, start+dur) intersects the scene window feed cue percepts (3.10a) and
  apply harm to scene actors at the start minute (once per actor per event; the daily pass then skips them). [NEW]
  (DECISIONS 29) Slide and lightning hits are drawn over the settlement's places plus the scene place, not over the scene
  place alone.

**3.10a Hazard cues (perception API, replaces `words.py`).** Cue → (channel, level, bearing):
quake (vibration, felt, below) + quake_sound (hearing, noise, below); tsunami (hearing, noise, ahead); eruption
(hearing, noise, above); ash (sight, figure, above) if outdoors/window and ash ≥ 1 mm; volcano_signs (vibration,
felt, below) at moment 0; landslide/avalanche (hearing, noise, above); mudflow (hearing, noise, ahead); storm_wind
(hearing, noise, above; threat flag when starting now); storm_trees (hearing, noise, ahead) if trees·cover > 0;
thunder (hearing, noise, above) when the current hour's weather has thunder; flood (hearing, noise, near) +
flood_see (sight, figure, near, threat) if outdoors; smoke_smell (smell, clear, near) and fire_near (hearing,
noise, ahead) for wildfire reach unless the scene place itself burns; smoke_far/glow_far (sight, figure, ahead;
by day/night) for any tracked distant fire that was `seen`; smoke_smell from a distant fire if the Gaussian plume
`smoke_at(fire_burn_kg_s, downwind, wind, crosswind) >= 35e-6 g/m3` (EPA PM2.5 daily standard as proxy) with
downwind = dist·cos(wind_from − bearing) > 0. Damage cue (sight, figure, near) with `DamageCue{level, cause}`.
Strength classification for rumours [keep as enum, not words]: quake weak < MMI 6 ≤ strong < 8 ≤ terrible; storm
strong if level < 2 else terrible; flood small if depth < 0.5 m else large.

---------------------------------------------------------------------------------------------------------------------

## 4. Algorithms — Scene

### 4.1 Terrain `read_ground(point, planet, seed, place_key)`

1. Real terrain: `planet.refine(lat, lon, "street", 41)` → 41x41 samples. Tile per sample: water == sea or not land →
   Sea; water == lake → Lake; river flag → River; else Open. Biome per sample; `t_c` = centre sample's t_mean_c;
   `day_h` = planet solar_day_h if finite > 0 and not tidally locked. If refine is unavailable or the wrong size →
   flat: all Open (land) or all Sea, biome = point biome, t_c = point.t_mean_c, day_h None, real = false.
2. Settlement kind from `local_people`: 0 Wild, < 100 Hamlet, < 2000 Village, < 100 000 Town, else BigCity.
3. Build (not Wild) with LAYOUT (block period in cells, built share): Hamlet (20, 0.08), Village (12, 0.25),
   Town (7, 0.70), BigCity (5, 0.92). Offsets `dx = floor(unit(seed,"plan",key,"x") * period)`, same for y. Each Open
   cell: Street if `(x+dx) % period == 0 || (y+dy) % period == 0`; else House if `unit(seed,"house",key,x,y) < built`
   else Yard. Water/river cells are never built over (test: on a coast, every water sample stays a water tile).
   `unit(key..) = h64(key..) / 2^64`; `h64` = big-endian u64 of BLAKE2b (8-byte digest) of the compact JSON array of
   the key parts (ensure_ascii = false, separators "," ":").
4. `people_here(people, land_share)`: 0 if either ≤ 0; `area = max(0.1681, 0.01 * people^0.77)` km2 (city area grows
   slower than population [no source]); `min(people, round(people * 0.1681 / area * land_share))`; land_share =
   non-water cells / 1681. Test: 1 ≤ result ≤ people for people ∈ {1,3,10,90,1000,1e7}, land 1.0.

### 4.2 Population

- **Minds**: roster species having ≥ 1 passable cell for their habitat (habitat from the species profile, default
  Land). Total `min(people_here, MAX_PEOPLE = 120)` split by **largest remainder** over roster counts (ties of the
  fractional part by species id); group span = profile.lifespan_y or 75 y; speed = SPEED[medium] (Land 70, Water 50,
  Underground 30 m/min) unless the locomotion port gives a speed (m/s × 60). Test: roster 700/200/100 split into 57 →
  sum 57, the 700-species gets 40.
- **Fauna** only if the roster has any people > 0 ("nothing is known about life here" otherwise → no animals).
  Base table (name, per km2, span y, m/min, medium, diet) — densities Damuth 1981 (Earth mammals); speeds are
  design defaults: rodent 300, 2, 25, land, —; bird 150, 4, 120, land, —; ungulate 6, 15, 90, land, —; predator 0.6,
  12, 110, land, {rodent, ungulate, sapient}; fish 400, 5, 40, water, —; predatory fish 3, 20, 100, water,
  {fish, sapient}. Richness by biome: ocean 1.0, sea_ice 0.2, lake 1.0, ice_sheet 0.02, tundra 0.3, taiga 0.8,
  temperate_forest 1.2, temperate_rainforest 1.3, grassland 1.0, shrubland 0.6, desert 0.15, savanna 1.0,
  tropical_seasonal_forest 1.3, tropical_rainforest 1.5, alpine 0.2, wetland 1.2, barren 0.
  Default path: rich = cell-weighted mean richness, same for all media. Eco path (full world): densities × land_rel
  (land and underground rows) or × water_rel (water rows), `land_rel = NPP(planet)/942.3` with the Miami model
  (Lieth 1975) `NPP = min(3000(1 - e^(-0.000664 P)), 3000/(1 + e^(1.315 - 0.119 T)))` g dry matter/m2/yr, Earth
  reference 56.4 Pg C/yr (Field et al. 1998, Science 281:237) over 1.33e8 km2 ice-free land, dry = C/0.45 → 942.3;
  `water_rel = exp(0.32/8.617e-5 · (1/288.15 − 1/(max(0,T)+273.15)))` (Allen, Gillooly & Brown 2005, Funct. Ecol.
  19:202, E = 0.32 eV). Local: `rich_land = NPP(local)/NPP(planet) · vegetated_share` (vegetated = not ice_sheet,
  sea_ice, barren), `rich_water = aq(local)/aq(planet)`. Tameness: Wild 1.0, Town 0.25, BigCity 0.1, else 0.6.
  Diet-bearing species (big predators) absent in Town/BigCity. Expected
  `E = per_km2 · 0.1681 · rich[medium] · tame · cells(medium)/1681`; `count = floor(E) + (unit(seed,"fauna",key,name) <
  frac(E))`, capped so total fauna ≤ MAX_FAUNA = 60, only if cells(medium) > 0.
- **Spawn** per group member (scene RNG r()): `span = g.span · (0.7 + 0.6 r)`; `age = r · span · 0.8`; position = random
  passable cell (index floor(r·n) into the passable list) + uniform offsets (two more r()) inside the cell;
  `dies = minute + max(1, floor((span − age) · 525600))`; heading r·2π. Speed for minds via the port.
- **Contacts** (world persons present): medium from profile, fallback Land then Water; random spot (or centre if no
  cell); `dies = max(1, ceil((span_years − age_years) · 525600))`; marked known.
- **Focus body**: if the request spot is passable and inside the largest 4-connected passable region → stays there;
  else the region cell nearest (squared grid distance, ties by index) to the spot tile (or the centre), at its centre.
  Speed = SPEED[medium] × (0.5 if phase == 0) unless the locomotion port answers.

### 4.3 Scene RNG

`rng0 = h64(seed, "scene", place_key, open_minute)`; r() = SplitMix64 on the stored u64:
`state += 0x9E3779B97F4A7C15; z = state; z = (z ^ z>>30) * 0xBF58476D1CE4E5B9; z = (z ^ z>>27) * 0x94D049BB133111EB;
return (z ^ z>>31) / 2^64` (all wrapping u64). The state is in the snapshot, so resume = exact continuation; the call
order is part of the behaviour.

### 4.4 Minute step `step(minutes)`

Preconditions: integer 0 ≤ minutes ≤ MAX_STEP = 1440 (longer gaps = close and reopen); body not dead unless 0. Per
minute:
1. `minute += 1`. For each living creature in list order: `age += 1/525600`; focus → walk (4.5) and continue; if
   `dies <= now` → dead; else **wander**: with `r() < 0.5` stand still; else `h += (r() − 0.5) · 1.2` rad (mod 2π) and
   advance `speed` metres; if not moved, `h += π/2`.
2. If any living non-focus creature has a diet → **hunt**: bucket living creatures by tile; in tiles with ≥ 2, each
   hunter (diet, alive, `full_until <= now`) scans other living creatures of the same medium whose kind (Sapient if
   mind, else species) is in its diet; `r() < ATTACK = 0.004` → kill, `full_until = now + 240` (DIGEST); if the victim is
   the focus → `fatal = {Predator, now}`; at most one kill per hunter per minute. (r() is drawn only for diet matches.)
3. At `now % 60 == 0` and not fatal → **arrivals**: purge dead anonymous creatures (focus and contacts kept); per group
   `short = count − living(species, anonymous)`; `rate = short · INFLOW(0.12)`; `extra = min(short, floor(rate) + (r() <
   frac(rate)))` spawns.
4. Observe (4.7); stop the loop if fatal.

**advance(c, d)** — sub-steps not longer than one cell: `parts = max(1, ceil(d/10))`, (dx,dy) = heading·d/parts; per part
try (x+dx, y+dy); else if dx ≠ 0 and (x+dx, y) passable → slide along x and set dy = 0 for the rest; else if dy ≠ 0 and
(x, y+dy) passable → slide along y, dx = 0; else stop. Returns whether the position changed. `passable(medium,x,y)` =
inside [0,410)² and tile allowed for the medium.

### 4.5 Focus movement

`go(bearing_deg, metres)`: finite, metres > 0, and can_do(Swim if in water else Walk) ok, else error. Target on the ray
clipped to the patch (limit 409.999). Clears the path. Per minute, budget = speed (m), up to 4·41 iterations:
goal = next waypoint or target; within 0.5 m → pop waypoint or clear target; if budget ≤ 1e-9 stop; move
`min(left, budget)` toward goal; budget −= metres actually moved; moved fully → continue; blocked while following a
path → abandon (target None); else plan a BFS detour: 4-connected over passable cells from the current tile, to the
reachable cell nearest the target tile — if the target tile lies on a patch edge, nearest among reachable cells on
that same edge (ties by index); path = cell centres excluding start; empty → target None; else target = last waypoint.
Tests: open land, go(0,150): after 1 minute Δx = 70.0 m, Δy = 0; after 5 more minutes Δx = 150 m, target cleared;
walking into a big city never ends on a non-passable tile.

### 4.6 Action gate `can_do(action) -> Result<(), GateReason>` (engine action menu)

Actions Walk, Swim, Speak, Carry, UseTool, MakeFire. Dead body → NoBody. Walk: age < 1.5 → TooYoung; body medium Water
→ NotLandBody; tile not passable → NoFooting. Swim: age < 1.5 → TooYoung; needs a water tile within the 3x3 tiles
around. Speak: age < 2 → TooYoung; profile.communication ≠ Speech → NoSpeech. Carry: age ≥ 4 else TooSmall. UseTool /
MakeFire: phase 0 → TooSmall; MakeFire: in water → InWater; profile.fire false → CannotHandleFire. Adult human on dry
land: all true except Swim. Infant (0.5 y, phase 0): all false; go() errors.

### 4.7 Perception slice and observations

Uses the perception core (another subsystem; interface restated). Observer at the body position, senses from
`senses_of({age_years?, submerged})` (unknown age → no age corrections, never a default age), cone 360° (a minute's
slice). Medium map Land→air, Water→water, Underground→ground. Each creature is a source: size = size_m or 1.7 m
(mind; average adult) / 0.5 m (other); moving iff speed > 0; when moving, sound "splash" (60 dB @1 m [unverified]) in
water else "footsteps" (55 dB @1 m [unverified]) and vibration radius 25 m. Light: underground 0 lx; else sky lux if
the world sky port gives it, else by phase Day 10 000, Twilight 3.4, Night 0.05 lx; lit streets (night, people > 0,
tech Industrial/Modern) → at least 10 lx (EN 13201-2 class P). Background: people_here ≥ 100 crowd, ≥ 10 street,
else silence / night silence. Line of sight: n = floor(d/10), sample points i = 1..n−1 along the segment; any House
tile → barrier {sight blocked, 45 dB loss (brick wall Rw ≈ 45), smell blocked}.
- Day phase from the sky port's sun elevation: ≥ −0.833° Day (USNO: disc radius 16' + refraction 34'), ≥ −6° Twilight
  (civil), else Night. Fallback without sky: `f = ((origin+minute) mod (day_h·60))/(day_h·60) + lon/360` mod 1; Night if
  f < 0.2 or ≥ 0.8; Twilight if < 0.3 or ≥ 0.7; else Day (configurable defaults, no source).
- `sense(c)`: Seen if sight level ∈ {figure, face, detail} (known contact: {face, detail}); underground: only felt
  vibration; else Heard if hearing ≠ none; else Felt if vibration felt or touch. Label: known & seen & face-level at
  its size → named; not seen → Unclear; non-mind or same species → species; else UnfamiliarMind.
- Slice: self {species, age (integer years), life stage}; around {ground tile, biome, medium, settlement kind, crowd
  (0 none, < 10 sparse, < 100 busy, else crowd), warmth class by t_c thresholds −15, 0, 10, 18, 27, 35 (8 classes),
  tech era if settled, day phase}; sees: ≤ 40 entries {ref = per-observer opaque id (BLAKE2b-32 of "seed|actor|id"),
  via, dist (0.1 m), label, bearing = atan2(dy, dx) in integer degrees mod 360, name?}, sorted by (dist, ref), plus
  "more" = overflow count. Nothing else leaves (no coordinates, lifespans, seed).
- Observations ("memory rows") only when the value differs from the last noted one: here.ground, here.settled,
  here.warmth, here.light (importance 0.1); contact {name, Alive|Dead} only while currently seen (importance 0.6 / 0.9);
  unfamiliar kind seen (importance 0.2); base importance 0.3. Time = (origin + minute)/525600 (years); source = Seen.
- `befriend(ref, name)`: living sapient creature becomes a known contact (never renamed); returns {id, species, age,
  years_left}. `bind(creature, contact)`, `fallen()` → dead known contacts for world sync.

### 4.8 Snapshot

`dump()` = all state above as plain data (callables excluded); `fingerprint = BLAKE2b-128(sorted canonical JSON)`.
Loading a snapshot whose format ≠ 1 or key ≠ place_key is an error. Ground per place cached (16, FIFO).

---------------------------------------------------------------------------------------------------------------------

## 5. Algorithms — Fight

### 5.1 Predicates and ordering

- `vital_status` of a fighter with the status Dead is dead whatever his sheet says: a body-port or shock death does not
  show on the sheet (DECISIONS 38). Every rule below that reads vital_status reads it this way.
- `alive`: sheet exists, vital_status ≠ dead, not Dead/Drowned.
- `able`: sheet exists, vital_status ∉ {dead, unconscious}, sheet.unconscious false, no Out/Drowned/Fainted/Dead.
- `willing`: able and none of {Fled, Captive, Surrendered, Out, Drowned}. Panic alone is NOT an exit.
- enemies/allies: by side, sorted by id, only ids with sheets.
- `wielded`: first hand item with a weapon record; else beast → its natural weapon with max mass·speed² (ties by
  name; none → gap; one of them without a record → gap, the others are not used in its place); else the physics fist
  record (WEAPONS["fist"], p6; test fake: 2.5 kg, 8 m/s, 40 cm2, reach 0.7 m).
- `free_hands`: None slots in hands; no gear record → 2 (person) / 0 (beast). reach = wielded.reach_m; arm reach =
  fist reach (beast: natural weapon reach).
- `reaction_ms` = base_reaction_ms · cap_reaction(healthy sheet)/max(cap_reaction(now), 1e-9).
- `order(ids, tag)`: sort by (reaction_ms ascending, unknown = ∞; d100 roll ("fight","order",tag,m,who); id). Used for
  every intra-phase order — never input/map order.
- `rel_side`: port rel_angle ∈ {front, flank, flank_l, flank_r, rear}; flanks fold to flank; other value = error.
- Dice keys are always canonical JSON arrays starting with "fight".

### 5.2 Move catalog

| key | target kinds | phase | needs | sound | skill |
|---|---|---|---|---|---|
| strike | enemy | strike | reach | blow | melee |
| shove | enemy | strike | adjacent, footing, upright | scuffle | wrestling |
| press | enemy | strike | adjacent, footing, upright, own side has formation | scuffle | wrestling |
| hold | none | guard | — | — | parry |
| cover | ally_up, ally_down | guard | upright | — | dodge |
| drag | ally_down, ally_up, enemy | drag | adjacent, 1 hand, upright | drag | athletics |
| step | place | step | free slot | steps | athletics |
| approach | enemy (in arena, beyond own reach) | step | upright | steps | athletics |
| breach | place (gap) | breach | free slot, upright | steps | athletics |
| withdraw | place (exit/ground/gap) | displace | free slot | steps | athletics |
| retreat | enemy | displace | footing, upright, not held | steps | athletics |
| flee | place (exit/ground/gap), none | displace | upright, species can run | running | athletics |
| grab | enemy, item, ally_down | strike | adjacent, 1 hand | scuffle | wrestling |
| wrest | item held by another | strike | adjacent, 1 hand | scuffle | wrestling |
| keep | enemy, item, ally_down (what you hold) | strike | — | — | wrestling |
| swim | place | step | water, free slot, can swim | splash | athletics |
| float | none | guard | water, can swim | splash | athletics |
| freeze | none | guard | — | — | stealth |
| dive | none | guard | water, can swim | splash | athletics |
| bandage | ally_down, ally_up, none | drag | adjacent, 2 hands, item bandage | — | surgery |
| tourniquet | ally_down, ally_up, none | drag | adjacent, 2 hands, item tourniquet | — | surgery |
| surrender | none | guard | — | call | composure |
| signal | none | guard | — | call | composure |
| stand | none | guard | prone | — | athletics |

Duration keys (for body timing ports): strike, shove, guard, step, drag, run, grab, swim, bandage, tourniquet,
signal, stand. Cost tags (enum flags exposed to controllers): opens_guard, loses_balance, tied_to_row, no_attack,
takes_blows, back_open, hands_busy, leaves_place, surrounded, leaves_line, shame, tires, stays_open, no_air, captive,
gives_away.

**Actor gate**: able; posture (prone = condition prone); medium (water iff water_at depth > 0 at position; no
answer = the depth of the fight's body environment, else land); hands: free + hands holding the needed item kind ≥ required; needed item in hands or carried; footing → not
prone; species action allowed (no species card → allowed); retreat forbidden if held (status captive/surrendered/
grabbed, condition grabbed, or any other's grab targets you); press needs a formation for the side.

**Candidates** (sorted by id): enemy — alive, not Out/Fled (approach: in arena.pos and beyond reach); ally_up — able and
not down; ally_down — alive and down (not able, prone, or Under) and not Out; place — breach only gap places,
withdraw/flee only exit/ground/gap, free-slot moves require no alive non-Out body within r_m; item — wrest: held by
someone else; others: lying (has pos) or keep own; door — door places. Distance filters: reach-moves d ≤ reach,
except the strike of a beast at prey it wants to attack (5.11), which has no distance limit;
adjacent-moves d ≤ arm reach (d to the holder for wrest; own held item with no pos skips the check); keep only the
currently held target. `options(actor)` → [(key, target, kind, cost tags)] by key.

**fill_target**: actor not ok → no_option; none-kind move with (None, none) available → unchanged; no target given:
exactly one real candidate (restricted to the requested kind unless none) → filled + target_filled; none → no_option;
several → target_bad{ambiguous, choices}; kind not allowed → target_bad{kind}; target not among candidates but exactly
one candidate with that id → refilled kind; else target_bad{not_available}.

### 5.3 Moment resolution `resolve_moment(state, moves, dice, step_s, fear?, percepts?) -> (state', events)`

Work on a deep copy, m = moment. Prep: covers cleared, turns cleared, status Holding removed.
1. **forced**: per move (sorted by actor): actor must equal the map key (else error); skip actors without sheets;
   fill_target; emit chosen (+ note, not applied); failing notes drop the move. Then per body (order "forced"):
   forced_for (5.4) → store/clear state.forced; emit forced{verb, cause, feeling}; drop the chosen move when replaced
   (Lie, Collapse, Swept, Flee replace anything; Pushed/Escape replace step/withdraw/breach/swim/flee/cover/drag).
2. **guard** (order of chosen): hold, cover (5.6); float/freeze/dive → status Afloat/Frozen/Under (events afloat,
   frozen, dived); surrender → Surrendered; signal → event; stand → stand_up port (costs half the round's movement),
   remove prone if it worked. Any guard move except freeze clears Frozen.
3. **strike** on a frozen snapshot with a shared per-moment reaction budget map: order over chosen ∪ forced; forced
   Escape → escape(captive, holder, kept = holder chose keep on the captive); strike → beast_attack (a beast
   at prey it wants to attack, 5.11) or strike; shove/press → group by (target, chain); grab/wrest/keep. Then each group (sorted) → shove(pushers).
4. **wounds**: apply all hit ops at once (mutual strikes both land). A grab of a Surrendered body adds Captive.
5. **shock** (order): newly dead by the sheet (a mortal wound, the blood share) → Dead + Out (event died). Wounded
   this moment or blood_lost_l > 0 → save_shock(key "fight","shock",m,who): faint/collapse → Fainted + prone (events
   fainted/collapsed); dead → Dead + Out (event died, cause shock). A failed save of a body already out
   before this moment's wounds (Fainted, the unconscious condition, or the vital status Unconscious) changes nothing and
   gives no fainted/collapsed row. Else if Fainted and nothing in the body's own state
   keeps it out → clear (event shock). Kept out: unconscious by the vital status (blood loss, 40 % or more),
   choked out (choke_out_s on the sheet; that faint ends only by the port's woke), without air for 30 s or more, or a
   core at or above 41 C or below 30 C. Newly prone and not fainted →
   fell. A sheet the port refuses is a gap that names its fighter; a missing port is one actor-less gap (so in 7, 8).
6. **drag**: collect drags per body; bandage/tourniquet via aid when able. Destination: body in water → nearest place
   not of kind water/edge and with no water at its pos; on land → nearest exit; ties dice; none → drag_failed{nowhere}.
7. **body_env** (order, alive): env_advance(sheet, {body_env, statuses, posture, airway}, step_s, key, effort = forced
   verb | chosen key | "still") → new sheet (DECISIONS 38). body_env = the fight's body environment with the depth and
   flow of the water at the body's position; posture = lying if prone, fainted or unconscious (the vital status of a
   bled-out body included), else standing; airway =
   Water (Under, in water) | Compressed (choked by a holder) | Open. The body state between steps (core temperature,
   shivering reserve, immersion, breath, numb hands and choke clocks) rides on the sheet (`ActorSheet.body`), not on
   conditions. Port events: drowned → Drowned; under (an unconscious body in water deep enough to cover its face when
   lying) → Under; surfaced → clear Under; death → Dead + Out (event died). A body the step bled out is told the same
   way (event died, cause blood_loss), unless a world body owns its blood (w3 3.15; `KernelPorts.blood_elsewhere`).
   Faints and deaths of cold carry the cause hypothermia, those of a choke asphyxia. A captive who had fainted before
   the choke counts as choked out from 15 s of it, with no second faint; he comes to after 20 s of breathing air, a wait
   that stands at 0 while the neck is shut or the head is under water. If his core is then at or above 41 C or below
   30 C, or his blood loss keeps him unconscious, the wait ends without woke and he stays fainted under the core or the
   blood-loss rule of step 5. A body state that is no number →
   gap `fight.body_state`; a body environment outside its contract → gap `fight.body_env`. A fighter in a water place
   without a depth from the water map or the body environment → gap `fight.water.depth_m`: the depth stays unknown, not
   0, and what hangs on it (immersion, a head under and its breath) stays as it was. The port reports surfaced for an Under body when it is out of the water, when
   it is unconscious and the water no longer covers its face when lying, or when it sank unconscious
   (`ActorSheet.body.sank_unconscious`) and is awake again in water that does not cover a standing head: it raises its
   head in the step in which it is awake, before it stands up. A chosen dive or a shove under does not end that way,
   because the port does not see moves; the resolver ends it (event surfaced): Under, able, and the chosen move is
   float or swim, or a stand that worked in water that does not cover the standing head. It then also clears
   breath_held_s, aspirated and sank_unconscious, so the next dive starts a new breath. It does so only where the port
   owns the breath, which shows in the breath_held_s it keeps for a head under water. A fighter of the world whose
   breath in water his world body owns (w3 3.15; `KernelPorts.water_breath_elsewhere`) neither sinks nor drowns
   through this port, and no move of the fight surfaces him; his Under and Drowned come from that body. Missing port →
   one gap.
8. **fear** (order; able, not Fled/Captive/Out): morale(view, who, events, key "fear",m,who) → Panic{until?} → status Panic + forced Flee
   (cause panic); Shaken/Steady → clear Panic and any panic forced move (event shaken always; steady only if it was
   panicking). Missing port → one gap.
9. **displace**: emit deferred shove events; each pushed body gets forced{Pushed} and loses a chosen movement move. Then
   (order, able): forced Swept → swept; forced Flee → flee(forced); withdraw; flee; retreat — each given
   `chasers_of(who)` = actors whose chosen move ∈ {approach, strike, shove, press, grab, keep, drag} targets who, able,
   not Fled/Captive/Surrendered (forced moves never count as chasing).
10. **breach** (order). 11. **step**: approaches (order), then contested steps/swims (5.8). Then deaths of phases 9-11
    (a free strike, a fall): newly dead by the sheet → Dead + Out (event died). Who fell or fainted in phases 9-11
    without an earlier fall row in the moment, and everybody who died in them, even if he had fallen or fainted before (a
    second fall), is `MomentResult.fell_late`: his side fears it in the next moment (w2 3.11).
12. **release_far**: drop grabs with `dist(holder, target) > arm_reach(holder) + (body_r_m or 0)` (gap → untouched).
13. moment += 1, time_s += step_s, turns cleared.

Gap events (missing port/data) are deduplicated per moment when actor-less. Invariant: permuting `moves` yields an
identical result.

### 5.4 Forced moves (strongest cause first)

Dead, Drowned or Out → none: a corpse makes no move and has no feeling, and a current does not carry it (DECISIONS 38;
the sheet of a drowned body may still read ok). end = time_s + step_s. vital unconscious → Lie/Unconscious; Fainted →
Collapse/Shock; sheet.unconscious → Lie/Unconscious; in water with |flow| > 0: not able → Swept, |flow| > own swim
speed → Swept [Rust, DECISIONS.md 58: the swim speed is asked only when the feet do not hold: depth ≥ 0.75 of the height, or
depth·|flow|·70/mass > 1.2 m²/s] (a current with a speed but no direction, of the water map or the body environment: the gap `fight.water.flow_to` instead
of Swept); condition grabbed and the first holder (by id) gripping you is able → Escape(target = holder); fear
Panic and able → Flee/Panic until fear.until or end. Feelings (memory keys): blackout, legs_gave_way, water_took_me,
held_fast, legs_ran, shoved_back, knocked_down.

### 5.5 Strike

1. Not able → no_option. Weapon & distance; melee (no range_m) and d > reach → out_of_reach (ranged: physics decides).
2. Cover: ward has a coverer ≠ attacker that is able → share = intercept_share; share > 0 and
   `d100("fight","cover",m,att,target,ward) <= round(100·share)` → defender = coverer (cover_taken), distance recomputed.
3. Side = rear for free strikes; else rear if attacker has a RearContact including the defender whose facing has not
   changed since the breach; else rel_side(rel_angle(defender, attacker)).
4. Aware = not free and noticed: percepts given → predicate/map (scene rule: sight percept ≠ none, or touch contact;
   hearing alone is not enough); else passive_attention(defender, {distance, size = attacker height, occluded = rear,
   source_db = env.blow_db? for a melee strike (a shot is passed as silent: the contract has no level for one),
   ambient_db = env.ambient_db?}) → possible && detectable. An observer who is not able notices nobody. No blow_db = a silent blow, so a
   rear strike is not noticed; a loud enough one can be. Without percepts a body hold between the two, either way, is
   touch contact while the two are within the holder's arm reach plus the body radius, and makes the defender aware
   before the signal is asked. Scenes pass the w3 3.6.6 notice rule as
   percepts (`we_links::fight::notices`: sight inside the visual field; touch by distance, by a hold, or by a blow felt
   in the moment before), and leave blow_db unset because hearing alone is not enough (DECISIONS 38). A scene in which no
   perceive point has run passes none and takes the second branch.
5. Defense = parry (weapon or shield in hand, not rear) else dodge; only if aware, defender able, not Frozen, and one
   reaction can be spent from its budget (budget lazily = state turn or start_turn).
6. `strike_wound(att, def, weapon, key("fight", free ? "free_strike" : "strike", m,att,def), defense,
   anticipated = aware, advantage 0, disadvantage 0, defense_disadvantage = (flank && defense) ? 1 : 0, armor = worn,
   env, distance)` — physics (p6).
   A free strike has its own key, because the same attacker may also strike the same foe in this moment, and two blows
   must not share one roll. Every blow is one record of the attack ledger (p6 8.1), kept in the world state (DECISIONS 42).
7. Events: hit / free_strike with ops = sheet diff (new wounds by id, conditions added/removed) + optional striker
   self-wound (bare fist on hard armour); one wound event per new wound (part, kind, severity); else miss, or
   parried/dodged if a defense was used and the attack roll itself succeeded. Data: weapon, item, side, aware,
   defense, defense_item (shield first, else first weapon in hand), p_hit = attack target %/100, weapon physics.

### 5.6 Hold and cover

- hold: reaction += action, action = 0, status Holding (defenses this moment = action + reaction; no attack).
- body_width = max(info.width_m, width of any shield in hand) (gap if missing).
- `intercept_share(att, ward, cov)`: d_w, d_c from attacker; d_c ≥ d_w → 0; `aw = atan2(w_ward/2, d_w)`,
  `ac = atan2(w_cov/2, d_c)`; θ = angle(att→cov) − angle(att→ward) wrapped to [−π, π); `overlap = max(0, min(aw, θ+ac) −
  max(−aw, θ−ac))`; `share = min(1, overlap/(2aw))`. Tests (widths 0.5): e(0,0) c(1,0) w(2,0) → 1.0; c(1,3) → 0; missing
  width → gap.
- cover: nearest able enemy of the ward (ties dice); none → cover set in place. Line point = ward + unit(enemy − ward) ·
  (w_ward/2 + width_cov/2); enemy closer than that → cover_failed{no_room}; move needed > move_m → cover_failed{too_far};
  else spend move, ops pos, facing toward enemy, cover, turn. Test: e(0,0), c(2,1), w(2,0) → c to y = 0, x < 2.

### 5.7 Shove / press

Pushers = able actors, sorted. Rows: plain shove = pushers / [target]; press = union of
`push_chain(formation[side], lead)` over pushers (gap if no formation), same for the target side. Forces
F = Σ effective_force_n of able row members. Lead = strongest pusher (ties dice). Contest force_vs_force(lead rescaled to
Fa, target rescaled to Ft) — rescale grip_kg · F_want/F_now. p6 rule: either side down → auto; ratio ≥ 8:1 → stronger
wins without dice; else wrestling checks with modifier ±clamp(15·log2(Fa/Fb), −45, 45), opposed. Lose → push_held.
Win → contact t = duration_s("shove", lead), `x = 0.5 (Fa − Ft)/M · t²` (M = Σ target-row mass; from rest under constant
net force), capped at the lead's move_m; direction = unit(target − pushers' centroid) (coincident → +x); target row and
pushers all shift by x (event pushed). Landing at the target's new point: edge place containing it → fall_wound(drop_m,
surface) + prone, moved to `beyond` if given (off_edge; gap if no drop_m); water at the point (the port's water map, else
FightEnv.body), with or without a water place around it → into_water{depth, flow, flow_ms}, with the place as target if
there is one (flow null for a current without a direction, flow_ms its speed). A water place whose depth is known to be 0 is
ground; one of unknown depth → gap `fight.water.depth_m`, no depth or flow in the row, neither head_under nor footing
asked. If head_under(sheet, water, posture) → Under, with the posture of 5.3 step 7 (lying if prone, fainted or
unconscious, else standing); otherwise (land, or water that does not cover the head) athletics check with env footing; failure → prone (fell).
Test: displacement(140 N, 70 kg, 1 s) = 1.0 m; 3 pushers' force equals the sum; order of pushers irrelevant.

### 5.8 Movement

- Budget `L = move_speed_m_s(sheet, mode) · step_s` (run: approach, breach, flee; walk: retreat, withdraw); fallback
  turn.move_m. Swim budget = swim_speed_m_s · step_s.
- approach: stop = 2·body_r_m (else arm reach); d ≤ stop → no_option{adjacent}; walk = min(L, d − stop) along the line.
  Tests (r = 0.25): from 100 m moves exactly L; from 1.5 m ends at 0.5 m; from 0.4 m → no_option.
- breach: place must be a gap of an enemy line, unoccupied, and |start→gap| + |gap→beyond| ≤ L; end at beyond (or gap
  pos); RearContact.of = able enemy-line members within own reach of the end point, with their current facings.
- free_strikes(leaver): every able enemy not Panic/Fled/Captive/Surrendered with the leaver within its reach, ordered by
  (reaction, dice), each spending one reaction, strikes with free = true (rear, no defense). An unknown reach or turn
  budget of an enemy → gap event and no strike by him.
- withdraw(place, mode): free strikes, move toward the place up to L; arrived at an exit → Fled + Out (event fled);
  exit not reached → escape rule; RearContact cleared.
- flee: nearest exit (ties dice) → withdraw(run); no exit → free strikes, run L away from the nearest able enemy;
  escape rule.
- retreat(enemy): free strikes, walk L straight away from the enemy (coincident → +x); escape rule.
- **Escape rule**: Fled iff no chasers AND percepts known AND no able enemy (not Fled/Captive/Surrendered) perceives the
  leaver. Unknown percepts → gap, no Fled. Distance is never the criterion. Tests: chased → never fled; unchased and
  unseen → fled in the first moment; unchased but seen → not fled; no percepts → one gap per moment.
- swept: position += flow · step_s (event swept{depth, flow}).
- settle_steps: per wanting actor (sorted): beyond budget → no_option{too_far}; occupied by another able body →
  step_lost{occupied}; rank (reaction, dice ("fight","place",m,place,who)). Per place the best rank moves (step / swam);
  others step_lost{winner}. Test: two actors to one place → exactly one step and one step_lost.

### 5.9 Grapple

- Gripping sheet: grip_n = hold(sheet, {kind, mass}); whole body → force min(effective_force, grip), else grip only;
  sheet rescaled so effective_force equals it.
- grab item: lying → item to actor; held by another → wrest. Helpless body or ally_down → grabbed without contest
  (grab op + condition grabbed). Able enemy → force_vs_force(gripping(actor, whole), target) → grabbed or grab_failed.
- wrest: force_vs_force(actor whole-body grip, holder whole-body grip) → wrested (item to actor) or wrest_failed.
- escape: holder not able → released; else force_vs_force(captive, gripping(holder, whole = kept)) → released
  (kept_failed if kept) or kept. keep: item → kept; body not held → no_option; else kept (whole body).

### 5.10 Rescue and aid

- drag: carriers able, within arm reach, ≥ 1 free hand (others drag_failed{not_at_body}). Load = body mass + hands/
  carried items + worn armour (wet_mass_kg in water when present); buoyancy from info; medium. Carriers ordered by force
  (ties dice); drag_plan speed for prefixes k = 1..n → drag_assist when the speed increases, else drag_redundant;
  full-team speed ≤ 0 → drag_failed{too_heavy}. Step = min(left, speed·step_s); carriers move by the same vector.
  Arrived and dry (or exit) → dragged (+Out at exit, clear Under, carried pairs); else drag_moved{moved_m}.
- aid: needs the item (hands or carried), a living patient and arm reach (unless self); port aid → whole sheet replaced
  (bleeding of old wounds changes), on a failed check too: a failed bandage still slows the bleeding by the factor of
  its degree (s06 3.13). Every changed wound gives an Aid effect with the degree of the check. A consumed item is
  removed when the aid treated a wound, on a failed check too; an aid that changed no wound keeps it.
  A sheet changed by a failed aid without a degree → gap `fight.aid.degree`. The aid takes one moment, without the
  pressing time of s06 3.13 (deviation, DECISIONS 42).

### 5.11 Beast attack

wants_to_attack: info.hungry, both able, prey kind (Sapient for persons, else species) in diet, prey noticed
(percepts or passive_attention). choose_prey: nearest wanting prey of another side (ties dice). Attack: event
beast_attack; if beyond reach, move up to turn.move_m toward prey (to reach distance); strike if then in reach. Only a
beast that wants to attack this target attacks so; its strike at any other enemy (it is not hungry, the target is not in
its diet or not noticed) is a plain strike (5.5) within reach, with no closing in (DECISIONS 42).

### 5.12 Outcome

fighting = willing bodies per side; standing = sides with ≥ 1. If ≤ 1 standing: exits of bodies on non-standing sides:
body_exit = None if willing; Force if Captive/Surrendered/Drowned or not Fled; Fled if able; Fled+Out and conscious →
Fled; else Force. Reason: a holder and any Force → Won(holder); no exits → Parted; all Fled: holder → Fled(holder);
no holder and hits == 0 → Parted; else BothOut. hits default (unknown) = 1 if any wounds or killed/drowned else 0.
Else zone_taken: a zone whose holder has no fighting body in any zone place while exactly one other side has →
that side takes it. Otherwise None (fight continues). Losses: killed (dead, not drowned), drowned, wounded (alive with
wounds), fled, captive (Captive or Surrendered), and by side. Result carries the carried pairs.

---------------------------------------------------------------------------------------------------------------------

## 6. Public API

### 6.1 Hazards

```rust
pub fn site_of(planet: &dyn PlanetQuery, lat: f64, lon: f64) -> Site;
pub fn slope_at(planet: &dyn PlanetQuery, lat: f64, lon: f64) -> f64;
pub fn tables_for(site: &Site, day_min: f64) -> HazardTables;      // year_days = 365.25*1440/day_min
pub fn new_state() -> HazardState;
pub fn step_day(state: &mut HazardState, site: &Site, tables: &HazardTables, hours: &[WeatherHour],
                month: &MonthClimate, day: WorldDay, day_min: i64, settle_km: f64, dice: &impl Dice)
                -> Vec<HazardEvent>;
pub fn house_fire_p_day(tech: TechEra, temps_c: &[f64], dark_awake_h: f64, cook_h: f64) -> f64;
pub fn house_fires(day, homes: &[HomeId], p_day: f64, day_min, dice) -> Vec<HazardEvent>;

/// A place of the settlement graph; class and roof [NEW] (9 item 8, DECISIONS 29), both required
pub struct PlaceInfo { id: PlaceId, indoor: bool, home: Option<PlaceId>,
    ground_burns: bool /*open ground a wildfire front burns (DECISIONS 63)*/, class: BuildingClass, roof: RoofClass }
pub enum BuildingClass { Timber, Earthen, Masonry, Concrete }     // from the s09 3.2 wall material

/// Consequence engine [NEW as a module; Python had it in world glue]
pub struct HazardLedger { state: HazardState, events: Vec<HazardEvent> /*30-day window*/, done: BTreeSet<EventId>,
    applied: BTreeMap<EventId, BTreeSet<PersonId>>, damage: BTreeMap<PlaceId, PlaceDamage>,
    burning: BTreeMap<PlaceId, BurningPlace>, prices: BTreeMap<Good, PriceShock>,
    displaced: BTreeMap<PersonId, Displaced>, fled: BTreeMap<PersonId, Displaced> /*own burning home only*/, flood_m: f64 }
pub fn daily(ledger: &mut HazardLedger, ctx: &SettlementCtx, day: WorldDay) -> Vec<WorldEffect>;
     // catch-up ≤ 366 days (older skipped with a gap record); runs step_day + house fires; prunes > 30 days;
     // applies due consequences → WorldEffect::{PlaceDamaged, PlaceBurning, Wound, Death, Displaced, Fled,
     //   Threat { event, person, lethality } [NEW], PriceShock, Rumour}; Wound { event, person, wound, fresh [NEW] }
pub fn events_between(ledger, m0: AbsMinute, m1: AbsMinute) -> Vec<&HazardEvent>;   // start < m1 && start+dur >= m0
pub fn scene_cues(ledger, window, place: &PlaceView, outside: &OutsideWeather) -> Vec<HazardCue>;
pub fn scene_resolve(ledger, window, place, actors: &mut [SceneActor], dice) -> Vec<SceneHazardEffect>;
pub fn damage_of(ledger, place) -> Option<PlaceDamage>;
pub fn place_fires(ledger, at: AbsMinute) -> BTreeMap<PlaceId, BurningPlace>;   // only fires still burning at `at`
pub fn burning_at(ledger, place, at: AbsMinute) -> bool;
pub fn price_factor(ledger, good, at) -> f64;   // 1.0 default
```
Events emitted: HazardEvent (above) into the world event log; WorldEffect records for the ledger.

### 6.2 Scene

```rust
pub struct SceneService { ground_cache: Lru<GroundKey, Ground> /*16*/, ports: ScenePorts }
pub struct ScenePorts { planet_of: Option<Box<dyn Fn(PlanetRef) -> PlanetHandle>>,
                        species_of: Option<Box<dyn Fn(&SpeciesId) -> SpeciesProfile>>,
                        speed_ms: Option<Box<dyn Fn(&SpeciesId, Medium, f64 /*age*/) -> Option<f64>>>,
                        sky_of: Option<..> /*world minute -> sun elevation*/, lux_of: Option<..> /*minute -> lx*/ }
impl SceneService { pub fn open(&mut self, req: &SceneRequest, saved: Option<SceneSnapshot>) -> Result<SceneRun> }
impl SceneRun {
    pub fn step(&mut self, minutes: u32) -> Result<Vec<Observation>>;  // ≤ 1440, body alive
    pub fn go(&mut self, bearing_deg: f64, metres: f64) -> Result<()>;
    pub fn can_do(&self, a: SceneAction) -> Result<(), GateReason>;
    pub fn perceive(&self) -> PerceptionSlice;                         // pure
    pub fn befriend(&mut self, r: CreatureRef, label: ContactLabel) -> Result<BefriendInfo>;
    pub fn bind(&mut self, c: CreatureId, contact: ContactId);
    pub fn fallen(&self) -> Vec<ContactId>;
    pub fn body_alive(&self) -> bool; pub fn alive(&self) -> usize; pub fn walking(&self) -> bool;
    pub fn hero_xy(&self) -> (f64, f64);
    pub fn dump(&self) -> SceneSnapshot; pub fn fingerprint(&self) -> [u8; 16];
}
```
Events: Observation rows (fact key, value, time, importance), Fatal (predation), contact deaths via fallen().

### 6.3 Fight

```rust
pub trait FightPorts {   // [NEW] one trait object instead of a global mutable port registry
    fn vital_status(&self, s: &BodySheet) -> Vital;             // Ok|Wounded|Shock|Unconscious|Dead
    fn capacities(&self, s: &BodySheet) -> Capacities;          // reaction, strength, ...
    fn effective_force_n(&self, s: &BodySheet) -> f64;
    fn start_turn(&self, s: &BodySheet, round_s: f64) -> TurnBudget;
    fn stand_up(&self, s: &BodySheet, t: TurnBudget, round_s: f64) -> (BodySheet, TurnBudget);
    fn add_condition(&self, s: BodySheet, c: Condition, until_s: Option<f64>) -> BodySheet;
    fn check(&self, s: &BodySheet, skill: Skill, dice: &dyn Dice, key: &str, env: &FightEnv) -> CheckResult;
    fn force_vs_force(&self, a: &BodySheet, b: &BodySheet, dice: &dyn Dice, key: &str) -> ForceContest;
    fn save_shock(&self, s: &BodySheet, dice: &dyn Dice, key: &str) -> ShockEffect; // None|Holds|Faint|Collapse|Dead
    fn passive_attention(&self, obs: &BodySheet, sig: &Signal, env: &FightEnv) -> Attention;
    fn fist(&self) -> WeaponRec;
    fn strike_wound(&self, a: &BodySheet, d: &BodySheet, w: &WeaponRec, dice: &dyn Dice, key: &str,
                    o: StrikeOpts) -> StrikeResult;
    fn aid(&self, helper: &BodySheet, patient: &BodySheet, kind: AidKind, dice: &dyn Dice, key: &str) -> AidResult;
    fn fall_wound(&self, s: &BodySheet, h_m: f64, surface: Surface, dice: &dyn Dice, key: &str) -> FallResult;
    fn step_seconds(&self) -> f64;                               // 3.0 default (round_s)
    fn duration_s(&self, key: DurationKey, s: &BodySheet) -> f64;
    fn drag_plan(&self, carriers: &[&BodySheet], load: &Load, env: &FightEnv) -> DragPlan;
    fn hold(&self, s: &BodySheet, what: &HeldThing) -> f64 /*grip N*/;
    fn env_advance(&self, s: &BodySheet, place: &PlaceEnv, secs: f64, dice: &dyn Dice, key: &str,
                   effort: Effort) -> EnvAdvance;
    fn water_at(&self, env: &FightEnv, p: [f64; 2]) -> Option<Water>;   // depth_m, flow_m_s, undirected_ms? (speed, direction unknown)
    fn swim_speed_m_s(&self, s: &BodySheet, w: &Water) -> f64;
    fn head_under(&self, s: &BodySheet, w: &Water, posture: Posture) -> bool;
    fn move_speed_m_s(&self, s: &BodySheet, mode: Gait) -> Option<f64>;  // None → turn.move_m fallback
    fn rel_angle(&self, arena: &Arena, observer: &FighterId, other: &FighterId) -> RelAngle;
    fn distance(&self, arena: &Arena, a: &EntityId, b: &EntityId) -> Option<f64>;
    fn push_chain(&self, f: &Formation, lead: &FighterId) -> Vec<FighterId>;
    fn morale(&self, st: &FightState, who: &FighterId, evs: &[FightEvent], dice: &dyn Dice, key: &str) -> Morale;
    fn species_can(&self, card: &SpeciesCard, act: SpeciesAction, age: Option<f64>) -> bool;
    fn natural_weapons(&self, info: &FighterInfo, s: &BodySheet) -> Vec<WeaponRec>;
}
pub fn options(st: &FightState, actor: &FighterId, p: &dyn FightPorts) -> Vec<MoveOption>;
pub fn fill_target(m: Move, st: &FightState, p) -> (Move, Option<FightEvent>);
pub fn resolve_moment(st: &FightState, moves: &BTreeMap<FighterId, Move>, dice: &dyn Dice, step_s: f64,
                      percepts: Option<&dyn Fn(&FighterId, &FighterId) -> bool>, p: &dyn FightPorts)
                      -> Result<MomentResult, FightError>;
     // MomentResult {state, events, ops, effects, fell_late}; ops = every op of the moment in order (DECISIONS 37);
     // fell_late = who fell, fainted or died only after the fear phase (5.3 step 11); no later event repeats it, so the
     // caller hands these actors to the morale of the next moment (w2 3.11)
     // FightError: ActorMismatch{key, actor} (a move filed under another actor) | BadStep(step_s) (not finite or ≤ 0)
pub fn outcome(st: &FightState, hits: Option<u32>, p) -> Option<FightEnd>;
pub fn apply(st: &mut FightState, ops: &[Op], p);   // replays MomentResult.ops
pub fn public_view(e: &FightEvent) -> PublicFightEvent;   // code, actor, target, forced, part, sound, feeling
pub fn raw_facts(e: &FightEvent) -> Option<ThreatFacts>;  // hit/miss/parried/dodged/wound/swept/into_water/under
pub fn choose_prey(st, beast, dice, percepts, p) -> Option<FighterId>;   // NPC beast controller helper
```
Event codes (closed enum): chosen, forced, target_filled, target_bad, no_option, gap, hit, miss, parried, dodged,
out_of_reach, no_weapon, wound, covered, cover_taken, cover_failed, holding, pushed, push_held, fell, into_water,
off_edge, dragged, drag_moved, drag_failed, drag_redundant, drag_assist, grabbed, grab_failed, released, wrested,
wrest_failed, kept, kept_failed, shock, fainted, collapsed, died, drowned, under, surfaced, swept, afloat, swam,
panic, shaken, steady, fled, retreat, free_strike, breach, breach_blocked, step, approach, step_lost, frozen, dived,
aided, aid_failed, surrendered, captive, signal, stood_up, beast_attack.
Body parts: head, neck, chest, abdomen, left_arm, right_arm, left_leg, right_leg.

---------------------------------------------------------------------------------------------------------------------

## 7. Dependencies and cross-cutting needs

- **Planet** (s02/planet): nearest, cell, sample (land, elev, biome, river, river_width_m, river_dist_km, water,
  precip, t_mean), refine(lat, lon, level ∈ {street 41, city 9, district 5}) → samples + spacing_km, neighbors, seas,
  body (radius_km, gravity_g, flux_earth, solar_day_h, tidally_locked), interior (heat_flow_w_m2, volcanism_index),
  columns (boundary, sea, sea_id, volcano, flow_km3y), cell t_mean, t_jan and t_jul (3.1.3), channel hydraulics (3.1.4).
- **Weather** (p4): hourly rows for a site and month climate (spi3, norms); current-hour thunder for scenes.
- **Cataclysm physics** (p5): GR rates, MMI, death shares, tsunami, VEI rates, ash, pyroclastic radius.
- **Fire** (space/fire): fuel models, Rothermel ROS, Schroeder ignition, Gaussian smoke plume `smoke_at`; snow
  (space/snow): energy-balance melt step; hearth/light kinds by tech era.
- **Checks / body** (p6, body): dice, d100 checks, force_vs_force, start_turn/spend/stand_up, strike_wound, save_shock,
  passive_attention, capacities, vital_status, injury (pick_part, wound ids, bleed rates, fall_wound), locomotion,
  swimming, drag plan, grip, body_env advance (asphyxia, drowning, bleeding).
- **Perception core**: senses_of, perceive_one, sight_level, phase_lux, sound table.
- **Society / space**: settlement graph places (id, kind, light outdoor/indoor/window, area_m2, tags, parent), who is
  where, homes, formations (`push_chain`), morale (`social.morale`), species profiles and cards.
- **Economy**: grain price elasticity parameter.
- **RNG streams**: hazards — DiceSource(world seed, scope "hazards"), keys ("hz", day, tag, ...); house fires keys
  ("hz","house_fire",day,home); consequences (event id, person/place, tag). Scene — SplitMix64 state seeded from
  (seed, "scene", place_key, open minute) + hash-unit draws for layout/fauna. Fight — the dice given to
  resolve_moment, keys ("fight", tag, moment, ids...). All rolls are keyed, so results never depend on iteration
  order (except the scene's sequential SplitMix stream, which is order-defined).
- **Time base**: world minute integer; world day = `day_min` minutes; Earth day 86 400 s (Omori unit, aftershock rates);
  year = 525 600 minutes for ages (scene); fight seconds (moment = step_s, default 3 s).
- **Ledger / event log**: hazard events (30-day window), world log entries, memory observations, fight events, gap
  records (missing data/port) — in Rust a typed `Diagnostic` channel.
- **IDs**: string ids in Python; Rust interned ids. Hazard event id format must be stable (it keys all consequence
  rolls).

---------------------------------------------------------------------------------------------------------------------

## 8. Invariants and test cases worth porting

Hazards (models):
1. emc(30 °C, 15 %) < emc(15 °C, 90 %); step_fuel from 30 % in dry hot air decreases; with rain from 5 % increases.
2. fire_danger(grass, Mx+1, 10) = 0; fire_danger(grass, 4, 10) > fire_danger(grass, 4, 0); lightning_ignition_p wet
   or no fuel = 0.
3. flood_stage(0, 600).stage = 0; at input = 3·600/365.25·ratio → stage 1.0 (6 dp); overbank(50, 0.9) = 0;
   overbank(50, 2.0) > 0; drown_share(0.5, fast) < drown_share(4, fast); drown_share(3, slow) < drown_share(3, fast).
4. overbank(q, s, r) == D(q r s) − D(q r) for q ∈ {0.5, 50, 2000}, s ∈ {1.001, 2, 5}; overbank(q, 1.0) = 0; None → 0.
5. river_speed(q, q) = q/(W D); ratio at stage s = s^0.34; non-positive inputs → 0; 0.26 + 0.40 + exp = 1.
6. wind_damage(10) = 0, (70) = 4; tree_down(10) = 0, (60) = 1; each threshold: nextafter(limit, 0) → previous level,
   limit → level; 97 mph → 1.
7. Quake table: near subduction (30 km) non-empty and all mw ≤ 9.6; ridge at 1900 km empty.
8. landslide_p(3, 5°) = 0, (3, 30°) > 0; avalanche_p(80, 100, 0, 10°) = 0, (80, 100, 0, 38°) > 0, (10, 100, 0, 38°) = 0.
9. EARTH_DAY_MIN = 1440. Aftershock count decays: n(7, 5, 0, 1) > n(7, 5, 10, 11).
10. Ash: at load = mean → 0.5 (9 dp) for all roofs and wetness; mean + σ dry → Φ(1); monotone; wet ≥ dry; ash < 0 → 0.
Hazards (day stepper):
11. Same seed and inputs → identical events and state over 3 days.
12. 3 dry hot days of thunder → thunder and wildfire events; fires ≤ 8. [NEW] 20 temperate years of 30 thunder days → at most
    10 fires a year lit, and each told at most once.
13. Then 3 frosty snowy days → swe > 0 and no fires remain.
14. Snow pack equals sequential snow_step results; in3[-1] equals the day's melt total; peak swe = 2 days × 24 mm;
    melting reaches true; ends at (0, false).
15. A state without snow_melted reads as false (backward compatibility; Rust: serde default). A state without
    snow_unseen_mm reads as None.
16. Eruption rate 1e6/day: exactly one eruption; wet iff any rain in an hour ≥ eruption hour; rain earlier → dry;
    remainder-of-day minute (day_min 1465, minute 1450, 24 rows) uses the last row; empty/garbage rows → dry.
17. Storm 60 m/s + 30 mm/h rain at a river (q 20, 50 m, slope 0.5°) over 2 days → storm and flood events.
18. Flood depth at the last hourly point equals the event depth; rise = max adjacent increment; one-row day rises from
    the zero point formed by the two previous days.
19. flood fast iff rise ≥ 0.5 and depth ≥ 2.1 (exact bounds with nextafter); a 24-hour spread of the same water is
    not fast; 1- or 2-hour bursts are.
20. Drought onset with spi3 −1.5 gives loss > 0; next month spi3 0 → drought_end.
21. Site: river q is mean discharge (width path within half a 0.1 m rounding step; flow path exact; else None).
    slope_at equals site_of slope; uses exactly one refine call identical to site_of's first one.
Scene:
22. Step limit 1440; −1, 1441, 1.0, true → error. Same request → same rows and fingerprint; different seed → different
    fingerprint; step(100) == step(37)+step(0)+step(63); dump → reopen without planet → identical continuation and
    perception; dump is a deep copy; wrong place key → error; perceive/can_do do not change the fingerprint.
23. Terrain tiles match refine samples (sea iff water sea or not land); city of 500 000 has > 300 houses and > 200
    street cells; wild has none; buildings never on water; settlement kinds for 0, 50, 500, 50 000, 500 000.
24. Minds count = min(120, people_here) and people_here > 120 for 1e6; wild → no minds; no roster → only the focus
    body; big city → no predators; water species absent from dry patches; all creatures stay in their medium after
    120 minutes; after killing all minds, 12 hours of arrivals refill to > 50 % but ≤ capacity.
25. Walking speed, wall stop, predator kill with ATTACK forced to 2.0 → fatal at minute 1 and further steps error.
26. Senses: a bird 100 m away is seen by day; beyond 1.2 × figure range unseen; at night unseen at 100 m, seen at 20 m;
    a House tile in between blocks; moving at night at 50 m → heard, unclear label; other sapient species →
    "unfamiliar mind"; contact at 5 m named; heard contact not named and no memory row; no hidden facts in output.
27. Memory: first minute rows = {ground, settled, warmth} only; next 30 minutes none; no repeat after resume; a contact
    dying while seen → rows [seen, dead]; unseen death → no row.
28. Ecology: Miami model value at (30 °C, 10 000 mm) = 3000/(1 + e^(1.315 − 3.57)); aquatic(15 °C) = 1; Earth-like
    planet → rich 1.0.
Fight:
29. Mutual rear strikes both land; moment 1, time 3.0. Unconscious chooser: chosen + forced recorded, no hit.
    Two on one place: one step, one step_lost. Move map order irrelevant. Fear panic → forced flee next moment.
30. Flee/escape matrix (5.8 tests). Exit far away: chased → no fled; unchased → fled but not Out until the exit.
31. Strike: out of reach; front noticed → dodge, no hit; rear unnoticed → no defense, aware false, 1 wound; no
    reaction left → hit; striker wound applied to attacker only when present; percept predicate overrides
    attention; deterministic per dice. A loud rear blow (blow_db over the ambient level) is noticed, a silent or masked
    one is not.
32. Shove: displacement formula; 3-vs-1 push moves target away (+x) with summed force; held → no movement; order of
    pushers irrelevant; into water when landing in water, with or without a water place; a water place of known depth 0 is
    ground.
33. Defense: hold → reaction 2, action 0, Holding; intercept share cases; cover geometry.
34. Rescue: two carriers out in one moment, body at bank (0,0), carried pairs; three carriers → three assist/redundant
    events; far carrier fails; bandage needs item; consumed bandage disappears.
35. Grapple: grab item from ground into hands; helpless body grabbed without contest; wrest outcome moves item; escape
    from an unconscious holder → released; release_far rule.
36. Fainted: not able/willing, cannot strike, side stopped → won; sheet unconscious flag → Lie; fainted → Collapse.
    Fainted in 0.5 m of water → Under; awake again → surfaced, breath clock cleared. In deeper water than he can stand in
    he stays Under until he floats or swims. Status Dead with an unharmed sheet: not alive, not able, counted as killed.
37. Outcome table (both fighting → None; panic alone keeps side; panic + fled → fled; capture/surrender → won; parted /
    both_out by hits; fled + out is a retreat; zone taken).
38. Approach: catalog entry, candidates only beyond reach, prone not offered, exact budget, stop at 2r, no_option when
    adjacent, fallback stop at arm reach, 10 m case closes by min(L, 10 − 2r).

---------------------------------------------------------------------------------------------------------------------

## 9. Known bugs and weak spots in the Python version (and the Rust resolution)

1. **House-fire light hours are never counted**: `hazards_wide.house_fires` calls `p_day(tech, temps)` without
   `dark_awake_h`, so the lighting term of `flame_hours` is always 0. Rust: compute dark-awake hours from the sun
   elevation series (sun < −6° during the household's awake window) and pass them.
2. **Tree damage thresholds** 91/110 mph disagree with the cited EF table columns (hardwood 60/74/94/107/143, softwood
   60/75/87/104/131); also the code uses 74 (branches) → 110 (snap) as the ramp. Rust: per-forest-type table
   (hardwood/softwood) by biome, ramp from "large branches" to "trunks snapped/uprooted" thresholds; keep the old
   constants as a compatibility profile.
3. **Wildfire extinction uses the wrong fuel class's limit**: `fuel[slow] >= mx(fire.fuel)` compares slow-fuel moisture
   with the burning fuel's extinction moisture (e.g., litter at 30 % vs grass Mx 12 → grass fires die early). Rust:
   extinguish when the fire's own fuel moisture ≥ its Mx, or slow fuel ≥ slow Mx (both explicit).
4. **Lightning density linearised**: Ng = 0.054·TH^1.1 per year is applied as 0.054 per thunder hour (exponent dropped,
   annual vs per-hour mixed). Document as a calibration; Rust: `flashes_per_km2(TH) = 0.054·TH^1.1` scaled to the day's
   share with a [NEW] per-storm flash-rate option. Roof fires: a strike on the settlement disc is thinned to the
   modelled buildings by the [NEW] roof-strike rule of 3.10 (`ROOF_COLLECT_KM2`, DECISIONS 29).
5. **No flood routing**: all rain arrives in the river the same hour (stated upper bound). Rust [NEW]: optional unit
   hydrograph (linear reservoir with lag k ≈ catchment-size-based) behind a flag; default keeps Python behaviour.
6. **Event id depends on output index** (`kind.d{day}.{len(out)}`): inserting any new event type shifts ids and thus all
   consequence rolls. Rust: id = hash(kind, day, sub-key) with a stable per-kind sub-key (hour, fire id, main day/j).
7. **Precursor reliability is keyed on the eruption day**, so either all 60 days show signs or none — acceptable, but
   only the nearest future eruption can be signalled; a second eruption within 60 days is hidden. Rust: emit per
   future eruption, deduplicate by (vent, day).
8. **Collapse share for wind is ad hoc** ({3: 0.5, 4: 1.0}) and quake collapse = death share / 0.1 (circular).
   Rust: fragility curves (lognormal) per building class [NEW], keep defaults. Classes and numbers: DECISIONS 29.
9. **Scene predation** (`ATTACK = 0.004/min` per same-tile pair) is a probability hack that `fight/beast.py` was written to
   replace; both coexist. Rust: scene hunting delegates to the beast-attack rule (hungry, diet, noticed) and opens a
   fight when a predator commits; keep the per-minute hazard as a fallback for unobserved fauna.
10. **`_walk_hero` dead conditional** (`moved = X if not advance() else X`) and the `cover` guard check
    (`phase != guard and k != cover`, cover is already guard) are no-ops; harmless.
11. **Inconsistent movement budgets in fight**: approach/retreat/flee use the locomotion port, but beast approach, shove
    cap and cover use `turn.move_m` (effective_speed·round_s, no load/terrain). Rust: one `budget(actor, gait)` function
    everywhere; the turn budget tracks spent metres.
12. **Escape without percepts** emits a gap every moment and never resolves Fled outside scenes. Rust: fall back to
    passive_attention (sight occluded by distance/light) when no percept oracle is supplied.
13. **Gap-as-exception design**: missing ports silently turn into "gap" events while the world continues; easy to
    ship with a hole. Rust: ports are a required trait (compile-time completeness); data gaps remain as typed
    `Diagnostic` events.
14. **Global mutable port registry** (`sim.fight._PORTS`) makes tests order-dependent. Rust: ports passed explicitly.
15. **Drought price** requires an "owner decision" or silently does nothing. Rust: config parameter with default.
16. **Scene day-phase fallback** uses arbitrary fractions (0.2/0.3/0.7/0.8) when no sky; Rust: always compute solar
    elevation from the clock subsystem (p3) — the fallback is only for flat test worlds.
17. **Legacy `SPEED` table** (land 70 m/min etc., animals) has no source; Rust: locomotion-derived speeds for all species
    with allometric scaling [NEW] (e.g., v ∝ M^0.17 for terrestrial mammals), table kept as fallback.
18. **Hazard state carries `rain72` as an unbounded-then-trimmed list**; Rust: fixed ring buffer [f32; 72].
19. Tsunami minute may exceed the day; consumers must use absolute minutes (Rust: `AbsMinute` in events).
20. In Python `poisson` caps k at 1000 silently; fine, keep.

---------------------------------------------------------------------------------------------------------------------

## 10. Improvements (Rust shape)

- **Crate layout**: `hazards::{site, tables, sky, ground, day, human_fire, consequence, cues}`, `scene::{terrain,
  population, run, senses, moves}`, `fight::{state, catalog, predicates, resolve, strike, defense, shove, grapple, move,
  rescue, beast, outcome, events}`.
- **Typed events and ops**: closed enums instead of string codes + loose dict payloads; `EventData` per code.
- **Pure stages**: `step_day` returns `(HazardState, Vec<HazardEvent>)` (or &mut with no hidden caches); site tables are
  values, the cache lives in the caller.
- **Fixed-point or f64 with explicit rounding policy** for golden comparisons; only round at serialisation.
- **Spatial index** in scene hunting and perception (tile buckets already used; keep a reusable 41x41 bucket grid).
- **Scene ↔ fight bridge** [NEW]: when the focus body (or any NPC) commits to a fight move in the scene, the scene
  builds a FightState (positions in metres from the same patch, body_r_m from species size, places from tiles:
  water/edge/exit at patch border) and advances it at step_s = 3 s inside the current minute (20 moments/min),
  then writes positions/wounds back. Python has this in world glue (stage_scene); the Rust scene owns it.
- **Hazards inside scenes** [NEW]: scene tiles get hazard state (flooded cells from flood depth vs tile elevation,
  burning cells from fire spread at 10 m resolution using the same Rothermel ROS, debris on slide paths), so the
  scene simulation is "precise" for hazards as well, not only cue words.
- **NPC autonomy** [NEW]: a default `FightController` (utility: threat, morale, wounds, distance to exit, allies down)
  chooses moves for non-controlled fighters: flee when morale panic or vital ≥ shock; drag/bandage downed allies when
  no enemy within reach; strike the nearest enemy in reach; approach otherwise (a beast does not approach; it closes in
  only on prey it wants, 5.11); surrender when alone, wounded and enemies ≥ 2. External controllers override per fighter.
- **Scene NPC behaviour** [NEW]: replace pure random walk for minds with schedule-driven goals from the society
  subsystem (home/work/market), keeping random walk for fauna; predators stalk prey within sight.
- **Event time**: all hazard events carry `AbsMinute` start and duration; consumers query intervals.
- **Determinism tests**: property tests (permutation of moves, split steps, snapshot/restore) ported as proptest.
- **Configuration**: every unsourced constant (SPEED, ATTACK, INFLOW, DIGEST, PLUME_TOP_M, MAX_FIRES, BURIAL_DEATH,
  day-phase fractions, grain elasticity) lives in a `HazardParams` / `SceneParams` / `FightParams` struct with defaults
  equal to Python.

---------------------------------------------------------------------------------------------------------------------

## 11. Dropped (not specified as engine behaviour)

- `sim/hazards/words.py` — Russian phrases for scene lines, rumours and damage descriptions (prose). Kept as engine
  data: the cue table (channel, level, bearing per cue), strength classes, damage (level, cause) → `DamageCue`.
- `sim/fight/events.py` `CODES` Russian descriptions and `PART_WORDS` — prose; codes kept as enums; `public()` kept as a
  numberless public view (a perception filter for observers).
- `catalog verb_ru`, `cost_words_keys` wording, forced-move "own words" keys — prose; kept as enums (cost tags, feelings).
- `scene/senses.py` word tables (GROUND_WORDS, BIOME_WORDS, BIOME_WHERE, TECH_WORDS, MEDIUM_WORDS, warmth/crowd words,
  "незнакомое существо" labels) — prose; replaced by enums in the perception slice.
- Scene `ACTIONS` Russian names — replaced by the `SceneAction` enum (mechanic kept).
- "golden" reference-path toggles (eco None, SPEED table "owner decisions") and `sim.contracts.owner` proposed/owner
  decision registry — approval bureaucracy; replaced by config defaults.
- `HERO = "heroine"` and book-specific actor naming — replaced by a generic focus-body id.
- Test-only fakes (`sim/fight/tests/__init__.py` stub ports) — used only as test doubles; their rules are summarised in
  §8 where tests depend on them (fist 0.7 m reach, start_turn move_m = sprint·round_s, drag_plan 1 m/s per carrier).
- `devtools/memcap` in slope tests — test harness memory cap.
