# s09 — Space: places, paths, arenas, views (and the built environment)

Source: Python engine \`sim/space/**\` (38 modules, ~11 k lines non-test, 36 test files / 601 tests) plus the data
contracts it implements: \`sim/contracts/space.py\`, \`sim/contracts/arena.py\`, \`sim/contracts/items.py\`,
\`sim/contracts/envlink.py\`. Data files: \`sim/space/data/materials.json\`, \`sim/space/data/trees.json\`,
\`sim/space/data/service_life.json\`.

Reverse-engineered for a from-scratch Rust rewrite as a *pure world engine*: deterministic, seeded, no LLM, no prose,
no book canon. Everything Russian-language in the Python (place names, verb words, mode names, "time of day" words) is
replaced by enums; any human-readable text is a presentation-layer concern outside the engine.

Notation: \`[P]\` primary source read, \`[S]\` secondary, \`[OCR]\` number read via OCR, \`[calc]\` derived, \`[unverified]\`
the Python itself flags it as not checked against a primary source, **[NEW]** = invented here, not in the Python.

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

The space subsystem answers *where* things are and *what it costs to get from here to there*, at three nested scales:

| Scale | Python module(s) | Representation | Units |
|---|---|---|---|
| Between settlements | \`travel.road_route / trip_between\`, \`transport\` | road graph (km) from society geo | km, world minutes, days |
| Inside a settlement | \`places\`, \`layout\`, \`layout_build\`, \`wild\`, \`doors\`, \`public\`, \`residents\`, \`travel.route\`, \`whereabouts\` | **PlaceGraph**: discrete places (rooms, streets, shops, fields, forest) joined by links (door/opening/stairs/street/water/window/road) | m, minutes |
| Inside one place ("scene") | \`positions\`, \`formation\`, \`scene_formation\`, \`pursuit\`, \`crowd_flow\`, \`objective\`, \`view\` | **Arena**: continuous 2-D rectangle with bodies (points + facing + posture), obstacles (AABBs), zones, exits | m, s, compass deg |

Plus the *physical environment of a place* (\`environment\`, \`daylight\`, \`snow\`, \`water_temp\`, \`fire*\`, \`smoke_ray\`,
\`items_phys\`), the *built fabric* (\`layout_build\`, \`layout_stock\`, \`materials\`, \`built*\`), and the *item registry*
(\`items\`) which locates objects in places / on persons.

What the subsystem simulates:
1. Generation of a settlement's place graph from the terrain grid, the household's housing type, the jobs of the
   townsfolk, the tech era and the transport modes available.
2. Building physics of dwellings derived from era + climate (wall/roof material, U-values, ceiling height, room areas,
   windows, stair footprint, yard plot), household stock (fire-making kit, hearth, firewood/day, water vessels).
3. Doors: state machine (open/closed/locked), keys, acoustic insulation, break-in strength, action times.
4. Routing: shortest path in the place graph, travel minutes from an injected speed function + door handling time,
   multi-day road trips with sleep/halts, the "honest cost of leaving" (lateness vs. schedule).
5. Whereabouts: the authoritative registry of where each person is, with no instantaneous moves (transit records),
   and an event log of departures/arrivals.
6. Public places: kind of place from workplace name, opening hours, which verbs need which place kind.
7. Arena geometry: distances, bearings, view sectors, reach, occupancy, line of sight/fire, bounded stepping,
   threat-weighted fleeing, formation (ranks/files from body + weapon), simultaneous attackers by arc, pursuit,
   crowd density/flow/crush, zone control (ford, gate...), wading speed.
8. Environment at a point: air, light (sky × daylight factor × canopy + flames), water depth/flow/temperature,
   ground footing (snow/ice/mud/slope), heat and light of fires, smoke.
9. Fire: wildland cell spread (Rothermel/Anderson), sources (candle, lamp, torch, campfire), compartment fire in a
   building (EN 1991-1-2), ignition probabilities, burns, pain, smoke/CO, extinguishing.
10. Perception *filter* for places (\`view.place_view\`): what an observer may know about a place given its percepts.
11. Construction choice (\`built*\`): residents choose a door/shutter design by Pareto comparison of physically derived
    quantities.

Out of scope here (other specs): perception channels themselves, body locomotion speed, timing tables (MTM-1), combat
resolution, morale, weather generation, planet hydrology, society/economy.

---------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust sketches)

### 2.1 Identifiers and common types

\`\`\`rust
/// Interned string IDs; Python uses dotted strings, keep them stable because they appear in saved worlds.
pub struct PlaceId(Sym);   // e.g. "bld.s12345.h7.f12.hall", "street.home", "pub.0", "work.hero", "wild.forest"
pub struct LinkId(u32);    // [NEW] Python has no link ids; index into PlaceGraph.links
pub struct DoorId(Sym);    // "door.<base>.<a>.<b>" or "door.<place>"
pub struct PersonId(Sym);  pub struct ItemId(Sym); pub struct ExitId(Sym); pub struct ZoneId(Sym);

pub type Metres = f64; pub type Seconds = f64; pub type WorldMinute = i64; // world clock step = 1 minute
pub type CompassDeg = f64; // 0 = north (+y), 90 = east (+x), clockwise, normalised to [0, 360)

/// Value that may be a number, an interval, or explicitly unknown (Python: None / (lo, hi) / "unset" strings).
pub enum Known<T> { Exact(T), Range { lo: T, hi: T }, Unknown(GapId) }
/// [NEW] typed gap identifiers replacing Python "unset" / "dropped" string lists ("travel.body_view", "doors.strength.wood_g", ...)
pub struct GapId(&'static str);
pub struct Interval { pub lo: f64, pub hi: f64 } // lo <= hi, hi may be +inf
\`\`\`

### 2.2 Places and the place graph (\`contracts/space.py\`)

\`\`\`rust
pub enum PlaceKind { Room, Hall, Stairs, Yard, Street, Shop, Cafe, Market, Station, Pier, Clinic, Work, Field, Water, Forest }
pub enum LightKind { Indoor, Outdoor, Window }           // default per kind: LIGHT_OF table (§3.1.4)
pub enum Medium   { Land, Water, Underground }
pub enum LinkKind { Door, Opening, Stairs, Street, Water, Window, Road }

pub struct Place {
    pub id: PlaceId,
    pub kind: PlaceKind,
    pub key: String,                // natural dotted key, unique in the graph (DECISIONS 61)
    pub name: Option<String>,       // display name only
    pub capacity: Option<u32>,      // standing capacity = floor(area / 0.5 m²), min 1 (Fruin)
    pub light: LightKind,
    pub medium: Medium,
    pub cell: Option<(u8, u8)>,     // cell on the 41x41 scene grid (10 m cells); None = off-grid place
    pub hide_spots: Option<u32>,    // number of spots a standing person can hide behind
    pub cover: Option<f64>,         // 0..1 share of the place offering cover
    pub area_m2: Option<f64>,
    pub parent: Option<PlaceId>,    // entry place of the dwelling (rooms) or stairs of the building (entry of a flat), DECISIONS 61
    pub address: Option<Address>,
    pub tags: SmallSet<PlaceTag>,   // Home, Own, Work, Wild
    pub sky_light: Option<f64>,     // 0..1 fraction of outdoor light under canopy (wild places)
    pub biome: Option<Biome>,
    pub sight_path_m: Option<f64>,  // mean free line of sight (forest)
}
pub struct Link { pub a: PlaceId, pub b: PlaceId, pub kind: LinkKind, pub length_m: Option<f64>, pub door: Option<DoorId> }
// invariant: a != b ("Link: loop" error)

pub struct PlaceGraph {
    pub seed: u64, pub settlement: SettlementId,
    pub places: Vec<Place>, pub links: Vec<Link>, pub doors: Vec<Door>,
    pub home: Option<PlaceId>,      // entry place of the household's dwelling (hall or room0)
    pub work: Option<PlaceId>,      // "work.hero" in Python -> [NEW] per-person map PersonId -> PlaceId
}
pub struct Address { pub street: u32, pub house: u32, pub flat: Option<u32> }   // we_contracts::space, the only address type (DECISIONS 61)
\`\`\`

Python address strings are Russian ("ул. X, д. N, кв. M", regex \`ул\.\s*(?P<street>.+?),\s*д\.\s*(?P<house>\d+)(?:,\s*кв\.\s*(?P<flat>\d+))?\`).
In Rust the address is a struct; parsing of that text is dropped. Its own text form is "s3.h17.f80" (no flat: "s3.h17"),
read back only from exactly that form, as a label of a world action; place keys use "bld.s3.h17.f80" (3.1).

### 2.3 Doors (\`contracts/space.Door\`)

\`\`\`rust
pub enum DoorKind { Door, Window, Gate }
pub enum DoorState { Open, Closed, Locked }
pub enum FastenerKind { Nail, Screw, Spike, Peg, Strap }
pub struct Door {
    pub id: DoorId, pub kind: DoorKind, pub state: DoorState,
    pub key_holders: SortedVec<PersonId>,
    pub see_through: bool,                 // = kind == Window
    pub sound_loss_db: f64,                // fallback Rw of the closed leaf, dB
    pub strength_n: Option<f64>,           // break-in threshold, N; None = inputs missing
    pub lockable: bool /*true*/, pub bell: bool /*false*/, pub peephole: bool, // peephole = kind==Door && lockable
    pub leaf_mat: Option<MaterialKey>,
    pub bar: Option<(MaterialKey, f64 /*b_m*/, f64 /*h_m, along force*/, f64 /*span_m*/)>,
    pub fastener: Option<(FastenerKind, u32 /*n>=1*/, f64 /*D_m*/, f64 /*L_m*/)>, // strap: D = sqrt(4A/pi)
    pub thickness_m: Option<f64>, pub wood_g: Option<f64>,  // relative density to water
    pub screws: Option<(u32, f64, f64)>,  // legacy (n, D_m, L_m); fastener wins if both set
    pub leaf_kg: Option<f64>, pub glass_m: Option<f64>,
}
// all Some(f64) fields must be finite and > 0 (ValueError in Python)
\`\`\`

### 2.4 Whereabouts (\`contracts/space.Transit / Whereabout\`, \`whereabouts.py\`)

\`\`\`rust
pub struct Transit { pub from: PlaceId, pub to: PlaceId, pub depart: WorldMinute, pub arrive: WorldMinute, pub mode: TransportMode }
pub struct Whereabout { pub person: PersonId, pub place: PlaceId /* or departure place while in transit */,
                        pub pos: Option<(f64, f64)>, pub transit: Option<Transit> }
pub enum MoveEventKind { Placed, Left, Arrived }
pub struct MoveEvent { pub t: WorldMinute, pub person: PersonId, pub kind: MoveEventKind, pub place: PlaceId, pub to: Option<PlaceId> }
pub struct WhereaboutsRegistry { people: BTreeMap<PersonId, Whereabout>, trail: BTreeMap<PersonId, Vec<MoveEvent>> } // [NEW] trail: saved (3.6)
\`\`\`

### 2.5 Arena (\`contracts/arena.py\`)

Coordinates: metres, x east, y north, origin at the place's corner. Arena point (x, y) is scene metres
(origin.0 + x, origin.1 + y) on the 410 m × 410 m scene grid.

\`\`\`rust
pub enum Posture { Stand, Sit, Lie, Kneel, Swim, Under }
pub enum ZoneKind { Ford, Gate, House, Bank, Bridge, Wall, Hill, Field, Room }
pub type Rect = (f64, f64, f64, f64); // (x0,y0,x1,y1), x0<=x1, y0<=y1
pub struct Pos { pub x: f64, pub y: f64, pub facing_deg: CompassDeg /*0*/, pub posture: Posture /*Stand*/, pub place: PlaceId /*arena.place if empty*/ }
pub struct Zone { pub id: ZoneId, pub kind: ZoneKind, pub shape: ZoneShape /*Rect | Polygon(>=3 pts)*/,
                  pub crossing_m: f64 /*0 = use smaller bbox side*/, pub depth_m: f64 /*0 = land*/, pub beyond: Option<Rect> }
pub struct Exit { pub id: ExitId, pub x: f64, pub y: f64, pub to_place: Option<PlaceId>, pub open: bool /*true*/, pub kind: ExitKind /*Door*/ }
pub struct Arena {
    pub place: PlaceId, pub bounds: Rect, pub origin: (f64, f64),
    pub actors: BTreeMap<PersonId, Pos>,      // Python: tuple sorted by id, no duplicates
    pub items: BTreeMap<ItemId, (f64, f64)>,
    pub obstacles: Vec<Rect>,                 // non-overlapping by construction
    pub zones: Vec<Zone>, pub exits: Vec<Exit>,
}
\`\`\`
Python Arena is immutable (functions return new Arena). Rust: mutate in place inside a tick; snapshot by clone.

### 2.6 Items (\`contracts/items.py\`, \`items.py\`)

\`\`\`rust
pub enum Slot { Hand, Belt, Sheath, Bag, Worn, Back, /* person slots */ Place, Transport /* place slots */ }
pub struct ItemAt { pub slot: Slot, pub holder: HolderId /*PersonId|PlaceId|TransportId*/, pub pos: Option<(f64,f64)> /*only place slots*/ }
pub enum ItemState { Whole, Broken, Wet, Loaded, Lit }
pub enum ItemSize { Tiny /*<5cm*/, Small /*<30cm*/, Medium /*<1m*/, Large /*<2m*/, Huge /*>=2m*/ }
pub enum ItemKind { Weapon, Armor, Shield, Light, Rope, Float, Clothing, Text, Tool, Food, Container, Money, Misc }
pub struct Item { pub id: ItemId, pub kind: ItemKind, pub mass_kg: f64 /*>0*/, pub size: ItemSize, pub owner: Option<PersonId>,
                  pub at: ItemAt, pub state: ItemState, pub spec: SpecKey, pub text: Option<TextId>, pub lang: Option<LangId>,
                  pub buoyancy_n: Option<f64>, pub clo: Option<f64>, pub soak: Option<f64> /*kg water when wet*/,
                  pub grips: u8 /*0..=2, default 1*/, pub hidden: bool }
pub struct ItemRegistry { items: BTreeMap<ItemId, Item>, next: u64 } // new id = "<name>#<next>", next += 1
\`\`\`
Python encodes \`at\` as \`"<slot>:<holder>[@x,y]"\`; position allowed only for place/transport slots.

### 2.7 Built environment (\`layout_build.build\` output, \`contracts/space.Built*\`)

\`\`\`rust
pub enum HousingClass { Flat, RoomInFlat, Dorm, House, RoomInHouse }
pub enum WallMat { Log, Wattle, Adobe, Turf, Stone, Brick, Concrete }
pub enum RoofMat { Thatch, Bark, Shingles, Tiles, Turf, Metal, Earth, Concrete }
pub enum AreaKey { Room, Kitchen, Hall, Stairs, Yard, DormRoom, DormHall }
pub struct Walls { material: WallMat, thickness_m: f64, insulation_m: f64, u_w_m2k: f64, u_range: (f64,f64), lam_verified: bool, combustible: bool }
pub struct Roof  { material: RoofMat, pitch_deg: f64, combustible: bool }
pub struct Window { area_m2: f64, height_m: f64, glazed: bool, cover: WindowCover /*Glass|Shutter*/ }
pub struct Build {
    class: HousingClass, tech: TechEra, walls: Walls, roof: Roof,
    ceiling_m: f64, floor_m: f64 /*ceiling + slab*/, glazed: bool, living_rooms: u32,
    area_m2: EnumMap<AreaKey, Option<f64>>, windows: EnumMap<{Room,Kitchen,DormRoom}, Window>,
    per_person_m2: f64, residents: u32,
    doors: Option<EnumMap<{Door, DoorIn}, DoorSpec>>, // filled by built.choose (world_built) when present
}
pub struct DoorSpec { leaf_mat, thickness_m, width_m, height_m, leaf_kg, wood_g, fastener, bar, glass_m: Option<..> }
pub struct BuiltFacts { raw: BTreeMap<MaterialKey,bool>, tech: SortedVec<TechNode>, tools: SortedVec<(ToolKind, u8 /*hard 0..3*/, Capability)>,
    market: Market /*None|Weekly|Major*/, bodies: Vec<(f64 age, Species, f64 mass_kg, f64 height_m)>, econ: Option<BuiltEcon>,
    slope_deg: Option<f64>, climate: Climate, gaps: SortedVec<GapId>, crafts: SortedVec<Craft>, prices: BTreeMap<Good,f64>,
    price_unit: Option<f64>, hearth: Option<HearthKind>, year_s: Option<f64> }
pub struct BuiltResult { spec: Option<DoorSpec>, hours: Interval /*person-hours per world year*/, dropped: Vec<(GapId, Reason)>, choice: BuiltChoice }
pub struct BuiltChoice { key: String, life_y: Interval, life_src: LifeSource /*Source|Resident*/, tie: bool, estimated: Vec<WorkName>, front: Vec<String> }
\`\`\`

### 2.8 Fire state (\`fire.py\`, \`fire_spread.py\`)

\`\`\`rust
pub enum Fuel { Grass /*Anderson 1*/, Brush /*5*/, Litter /*8*/, Timber /*10*/ }
pub enum CellFireState { Unburnt, Burning, Burnt }
pub struct FireCell { fuel: Option<Fuel>, moisture_pct: f64, area_m2: f64, sheltered: bool, load_kg_m2: Option<f64>,
                      state: CellFireState, burn_s: f64, progress: BTreeMap<CellId, f64> /*0..1 per neighbour*/ }
pub struct FireLink { to: CellId, bearing_deg: f64, dist_m: f64 }   // symmetric pair inserted
pub enum SourceKind { Candle, OilLamp, Torch, Campfire }
pub struct FireSource { kind: SourceKind, fuel_kg: f64, fuel0_kg: f64, burn_kg_h: Option<f64>, mat: Option<BTreeMap<MatKey,f64>>,
                        moisture_pct: f64, stack: Option<(f64 log_d_m, f64 gap_m, f64 stack_h_m)>, lit: bool, power_w: Option<f64> }
pub struct WildFire { t_s: f64, cells: BTreeMap<CellId, FireCell>, links: BTreeMap<CellId, Vec<FireLink>>, sources: BTreeMap<SourceId, FireSource> }

pub enum RoomUse { Dwelling, Hospital, Hotel, Library, Office, School, Shop, Theatre, Transport }
pub enum RoomPhase { Unlit, Growing, Full, Decay, Out }
pub struct FireRoom { area_m2, height_m, use_: RoomUse, e_total_j, e_rel_j, t_s, phase: RoomPhase, full_s, q_w }
pub struct BuildingFire { t_s: f64, rooms: BTreeMap<RoomId, FireRoom>, links: Vec<(RoomId, RoomId, LinkKind, Option<bool /*door open*/>)> }
\`\`\`

### 2.9 Environment point (\`contracts/envlink.EnvPoint\`)

\`\`\`rust
pub enum Footing { Good, Poor, Ice, Cramped }     // check penalty: Good 0, Poor -10, Cramped -15, Ice -25
pub enum Surface { Dry, Mud, Snow, Ice, ShallowWater }
pub enum WadeLevel { Dry, Ankle, Knee, Waist, Chest, Swim }
pub struct WaterAt { depth_m, flow_ms, flow_dir_deg: Option<f64>, temp_c: Option<f64>, bottom: Option<Bottom>, kind: Option<WaterKind>,
                     wade: WadeLevel, temp_window_full: bool, lake_depth_m: Option<f64>, temp_gap: Option<GapId> }
pub struct GroundAt { footing: Footing, surface: Surface, slope_deg: f64, snow_we_mm: f64, wet: bool, reasons: Vec<FootingReason> }
pub struct HeatSourceAt { kind, dist_m, power_w, heat_w, lux, flux_kw_m2 }
pub struct EnvPoint { air_c, wind_ms, wind_dir_deg, rain_mm, snow_mm, lux, is_day: bool, water: WaterAt, ground: GroundAt,
                      cover: Vec<CoverKind>, indoors: bool, heat_sources: Vec<HeatSourceAt>, gust_ms, cloud, fog: bool,
                      humidity: Option<f64>, feels_like_c: Option<f64>, sun_elev_deg: Option<f64>, smoke: SmokeAt }
\`\`\`


### 2.10 Configuration ("owner decisions")

Python keeps a registry \`OWNER\` of values that are "not derivable" with value \`None\` (= unset, results become
None/flagged). For a self-sufficient engine these become a \`SpaceConfig\` with **[NEW] defaults** (each overridable per
world; the Python numbers are absent, these defaults are proposals):

| Python key | Meaning | Python | [NEW] default |
|---|---|---|---|
| layout.area_m2.{room,kitchen,hall,stairs,yard,dorm_room,dorm_hall} | room areas when no Build | None | not needed: always compute a Build (§3.2) |
| layout.rooms.{flat,house} | living rooms | None→1 | from Build |
| layout.floors.town / big_city | storeys | None | town 5, big city 9 (village 1–2) |
| residents.flats_per_floor | flats per storey | None | 4 |
| residents.per_flat | people per flat | None→1 | household size sampled by society (mean 2.5) |
| places.hide_spots / places.cover | per PlaceKind | {} | table §8.4 |
| public.hours | opening hours per kind | {} | station 5–24 h, market 6–14 h, clinic 8–18 h |
| transport.kmh | bus, ferry, boat | {} | bus 20 km/h (urban incl. stops), ferry 15 km/h, rowing boat 5 km/h |
| transport.capacity | seats | {} | bus 60, train 600, ferry 100, boat 4, cart 4 |
| transport.interval_min / first_min / last_min | schedule | {} | bus 15/330/1380, train 60/300/1380, ferry 60/360/1260 |
| transport.fare_permille | fare as ‰ of monthly income | {} | bus 1, train 5, ferry 3 |
| envlink.mud_rain_mm | rain in MOIST_H window that makes earth mud | None | 5 mm |

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms

### 3.0 Shared constants (anthropometry and grid)

| Constant | Value | Source |
|---|---|---|
| ADULT_HEIGHT_M | 1.71 m | median adult stature at 20 y (physics body table) |
| SHOULDER_SHARE | 0.259 × height | Drillis & Contini 1966 (NYU TR 1166.03); Winter fig. 4.1 |
| CHEST_DEPTH_SHARE | 0.145 × height | ANSUR II 2012 medians (0.14–0.15) |
| body_radius_m(h) | shoulder_width/2 = 0.1295 h → 0.221445 m at 1.71 | floor occupancy & LOS blocking circle |
| FRONT_HALF_DEG | 60° | binocular field ±60°, Spector 1990 (Clinical Methods ch.116) |
| VIEW_HALF_DEG | 100° | total horizontal field ~200°, Spector 1990; Traquair |
| REAR_FROM_DEG | 120° | ~100° eye field + ~20° head turn |
| EPS | 1e-9 | |
| CELL_M, GRID | 10 m, 41 → scene 410 m × 410 m; AREA_KM2 = 0.1681 | scene terrain |
| Grid cell codes | sea \`~\`, lake \`l\`, river \`r\`, open \`.\`, street \`=\`, house \`#\`, yard \`_\` | |
| MEDIA | land = open+street+yard+river (river is wadeable); water = sea+lake+river; underground = open+street+yard | |
| settlement_kind(people) | ≤0 Wild; <100 Hamlet; <2000 Village; <100 000 Town; else BigCity | |
| fist reach | 0.7 m (also knife 0.7, club 1.1, sword 1.4 cut, spear 2.5 pierce, axe 1.5 cut, mace 1.3 blunt, shield_bash 0.7) | physics combat WEAPONS |
| step length | 0.415 × height → STEP_M = 0.70965 m | Hunter et al., body locomotion |

Deterministic hash used everywhere for ordering/choices: Python \`jobs.h(*parts)\` = first 8 bytes (big-endian u64) of
SHA-256 of \`"\x1f".join(repr(p) for p in parts)\` UTF-8. Rust: \`stable_hash(&[Part]) -> u64\` = SHA-256 over a canonical
tagged encoding of parts (strings, ints, tuples); byte-identical reproduction of Python \`repr\` is NOT required (no
save compatibility with Python). Any "hash-in-range" pick: \`lo + (hi-lo) * (h % 1001) / 1000\` rounded to 0.1.

### 3.1 Settlement place graph (\`places.build_places\`)

Inputs: seed, household {address, housing class, workplace name}, settlement {id, local_people, tech, is_land},
optional terrain ground (41×41 grid of cell codes), jobs of townsfolk (list of workplace names, "@hero" = same as the
protagonist's—generalise to "same as household member"), household holder ids (key holders), tech era, Build.

**3.1.1 Settlement geometry**
- settlement_area_km2(people) = max(AREA_KM2 = 0.1681, 0.01 · people^0.77) (None if people ≤ 0).
- mean_city_trip_m(people): R = sqrt(area/π)·1000 m; mean distance between two random points in a disc
  = 128 R / (45 π) (geometric probability). E.g. 20 000 people → 2312.97 m.
- capacity_of(area) = max(1, floor(area / 0.5)) — Fruin 1971 *Pedestrian Planning and Design*, dense queue without
  contact ~0.3–0.65 m²/person, midpoint 0.5. area None → None.

**3.1.2 Grid helpers**
- cell_path(ground, a, b, medium): BFS, 4-neighbourhood, from a to b, stepping only onto cells whose code ∈ MEDIA[medium];
  **the target b may be impassable** (enter a house or water edge as last step). Neighbour order: (x+1,y),(x-1,y),(x,y+1),(x,y-1).
  Returns cell list inclusive or None. cell_metres = (len−1) · CELL_M.
- _components(kinds, mark): connected 4-neighbour components scanned in row-major order (y outer, x inner), BFS order.
- _front(kinds, comp): for preference tiers [STREET], then [YARD+OPEN], over all comp cells and 4-neighbours with code in
  tier, pick minimal key (|px−20|+|py−20|, py, px) (centre = (GRID//2, GRID//2) = (20,20)). None if no tier hits.
- _nearest(kinds, marks): minimal (manhattan to centre, y, x) cell with code in marks.
- _region_m2: area of the component of mark containing cell, cells·100 m²; default 100 m².

**3.1.3 Which public places exist**
1. Unique workplace names from jobs (excluding "@hero" and the household workplace); counts per name kept (\`workers\`).
   Sort names by stable_hash(seed, "place-order", name).
2. want list: ("work.hero", kind_of_workplace(workplace), …, hero_work=true) if workplace; then ("pub.<i>", kind, name).
3. If settlement kind ∉ {Wild, Hamlet} and no Shop present → add "pub.shop" (Shop).
4. If modes contain Bus or Train → "pub.station" (Station; name "stop" if no train else "station").
5. If has_water and modes contain Boat or Ferry → "pub.pier" (Pier).
   - has_water = any grid cell ∈ WATER, or settlement.is_land == false.
   - modes = transport.modes_at(tech, {kind, water}) (§3.8), or [Walk] if tech unknown.

kind_of_workplace(name): first matching substring in table (shop: магазин/лавк/аптек; market: рынок/базар; clinic:
медпункт/больниц/поликлиник; cafe: кафе/столов/ресторан; station: вокзал/станци/автопарк; pier: пристан/порт;
field: поле/ферм) else Work. **Rust: workplaces are typed entities with a PlaceKind; the string matcher is dropped.**

**3.1.4 Buildings on the grid and fronts**
- comps = HOUSE components having a front; sorted by (manhattan(front, centre), stable_hash(seed, "bld", front)).
- Slot 0 → household dwelling, slots 1.. → want list in order. For each slot a street place "street.<label>"
  (kind Street, area 100 m², cell = front or None) is created ("street.home" for the dwelling; label = place id with
  '.'→'_' otherwise). Building area = |comp|·100 m² if slot < len(comps) else None.
- LIGHT_OF: room→Window; hall, stairs, shop, cafe, clinic, work→Indoor; yard, street, market, station, pier, field, water, forest→Outdoor.

**3.1.5 Dwelling interior (\`layout.rooms_for / joins_for\`, \`places._dwelling\`)**

Rooms per class (key, kind, area key, light, shared, own):

| Class | Rooms |
|---|---|
| Flat | hall(Hall, hall, indoor) · kitchen(Room, kitchen, window) · room0..room{n-1}(Room, room, window, own) · stairs(Stairs, stairs, indoor, **shared**) |
| RoomInFlat | hall(shared) · kitchen(shared) · room0(own) · stairs(shared) |
| Dorm | room0(Room, dorm_room, own) · hall(Hall, dorm_hall, shared) · kitchen(shared) · stairs(shared) |
| House | hall("сени", Hall) · kitchen · room0..room{n-1}(own) · yard(Yard, yard, outdoor) |
| RoomInHouse | room0(own) · hall(shared) · kitchen(shared, owners') · yard(shared) |

n = living rooms (Build.living_rooms, min 1). Joins (a, b, link kind, door kind, lockable):

| Class | Joins |
|---|---|
| Flat | hall–kitchen door; hall–room_i door; hall–stairs door **lockable** (flat entrance); stairs–street door (entrance door, not lockable) |
| RoomInFlat | hall–kitchen door; hall–room0 door lockable; hall–stairs door lockable; stairs–street door |
| Dorm | room0–hall door lockable; hall–kitchen opening (no door); hall–stairs opening; stairs–street door |
| House | hall–kitchen door; room0–**kitchen**, room_i(i≥1)–hall doors; hall–yard door lockable; yard–street **gate** lockable |
| RoomInHouse | room0–hall door lockable; hall–kitchen door; hall–yard door lockable; yard–street gate lockable |
| all | every room_i – street: **window** link, door kind Window, lockable |

IDs: base = "bld.s{h(street)%100000}.h{house}" + (".f{flat}" if flat). Room id = base.key; the stairs of a flat are shared
per building: id = "bld…h{house}.stairs", no parent (DECISIONS 61: the building id is no place), tags () ; other rooms tags = (Home[,Own]) for the
protagonist household, () for added dwellings. Door id = "door.{base}.{a}.{b}"; key_holders = holders if lockable else ().
Doors start Closed.

Link lengths:
- window link: 0.0; stairs–street: 0.0 (entrance from street); yard–street: half_side(yard area) = 0.5·sqrt(area) or None.
- any link touching stairs (hall–stairs): vertical climb = floor · build.floor_m, floor = (flat−1) // flats_per_floor;
  None if flat/flats_per_floor/build unknown. (Climb is counted **exactly once**, on hall–stairs.)
- other inner links: half_side(a) + half_side(b) (rooms modelled as squares; centre-to-centre), None if an area is None.
- Entry = hall if exists else room0.

**3.1.6 Public/work places**
For each want slot: area = building area or _work_area_m2 = max(area_per_person_m2(tech) · workers, 7.0) (workers =
job count for that name, +1 for the household's own workplace); unknown tech → 7 m² per person. Place medium Land,
tags (Work) for the household's workplace. Link street-front → place: kind Street for Market/Station/Pier (no door),
else Door with door "door.<pid>" (Closed, lockable), length 0.

**3.1.7 Field and water**
- With ground: if settlement ∈ {Hamlet, Village}: nearest OPEN cell → "field.0" (area = its OPEN component), link
  street.home→field.0 kind Street, length = cell_metres(front, cell) (None if no front cell).
- Nearest WATER cell → "water.0" (medium Water, area 100 m²), linked from pub.pier (or home front) kind Water, length via cell_metres.
- Without ground but has_water and pier exists: water.0 linked to pier with length None.

**3.1.8 Street mesh**: every pair of fronts gets a Street link with length = cell_metres(land) if both have cells and a
path exists, else mean_city_trip_m(people).

**3.1.9 Wild places (\`wild.wild_places\`)** — appended by the world layer:
- biome ∈ {ocean, sea_ice, lake, ice_sheet} or empty → none.
- area = (GRID·CELL_M)² = 168 100 m²; link from front (street.home) kind Road, length = GRID·CELL_M/2 = 205 m.
- Forest biomes (taiga, temperate_forest, temperate_rainforest, tropical_seasonal_forest, tropical_rainforest):
  "wild.forest" kind Forest, tags (Wild), cover = biome canopy cover (input, e.g. temperate forest 0.6),
  hide_spots = floor(area/10⁴ · STEMS_PER_HA · 1.0), sky_light = (1−c) + c·exp(−k·LAI) (Monsi & Saeki 1953; Beer–Lambert),
  sight_path_m (below). Plus "field.0" (Field, name "field"), cover OPEN_COVER = 0.03, hide = floor(16.81·80·0.03)=40.
- Non-forest land: "field.0" named by biome word, cover = biome cover, hide = floor(16.81·80·cover), sky_light 1.

| Biome | k | LAI | stems ≥0.4 m /ha | understory free path m | sight_path_m [calc] |
|---|---|---|---|---|---|
| taiga | 0.45 | 3.5 | 60 | 50 | 44.64 |
| temperate_forest | 0.55 | 5.0 | 80 | 30 | 27.37 |
| temperate_rainforest | 0.55 | 6.0 | 100 | 15 | 14.15 |
| tropical_seasonal_forest | 0.55 | 4.5 | 50 | 20 | 19.23 |
| tropical_rainforest | 0.6 | 6.0 | 70 | 10 | 9.73 |
(all [unverified]). sky_light(temperate_forest, 0.6) = 0.43836.

sight_path_m = 1 / (n·D + 1/L_under), n = stems/ha / 10⁴, D = STEM_D_M = 0.4 m (Poisson free path of a ray among
random stems of diameter D: P(clear to d) = exp(−nDd), mean 1/(nD); two independent Poisson screens add inverse lengths).

**3.1.10 Graph queries**
- to_graph(windows=false): undirected; skip Window links unless windows; edge weight = length_m or **0.0 if unknown**;
  parallel links: keep the shorter (strictly: replace only if new < existing).
- neighbors(id) sorted; link_between(a,b): shortest link (unknown = 0) incl. windows by default.
- path(a,b): Dijkstra by weight → list of links; a==b → []; no path → [].
- place_of_address: full address → base.hall or base.room0; building only → bld.stairs | hall | yard | room0.
- add_dwelling(graph, address, housing, holders, build): idempotent if base.hall or base.room0 exists. Same building
  (bld.stairs exists): reuse its front street, stairs without one are an error (NoStreet) and add nothing; drop the new stairs–street link and its door. New building: new street
  place "street.<bld with _>" linked to street.home with length None. Rooms tags ().


### 3.2 Dwelling physics (\`layout_build.build\`)

Tech eras in order (index, "output" per person, from society TECHS): neolithic 0 (90), bronze 1 (120), iron 2 (150),
medieval 3 (180), early_modern 4 (260), industrial 5 (900), modern 6 (6000).

Climate input {t_mean_c (default 10), t_cold_c (default t_mean), precip_mm (default 2·koppen_dry(t)), biome, slope_deg (0)}.

- koppen_dry_mm(T) = 20T + 280 (Köppen 1936 aridity threshold, year-round rain).
- Local natural material: forest biome → Log; P < 20T+280 → Adobe; t_cold < −10 °C → Turf; biome ∈ {alpine, barren,
  ice_sheet} or slope > 15° → Stone; else Wattle.
- wall_material(class, tech): modern → Concrete for buildings (Flat/RoomInFlat/Dorm) else Brick; industrial → Log if
  not building and local Log, else Brick; building and tech ≥ bronze → Stone if local Stone else Brick;
  local Log and tech < bronze → Wattle (log cabin needs metal axe); else local.
- roof_material: modern → Concrete (buildings) / Tiles (houses); industrial → Metal (galvanised sheet 1829);
  building and tech ≥ iron → Tiles; dry → Earth; t_cold < −10 and not forest → Turf; forest → Shingles if ≥ medieval else Bark;
  else Thatch.
- Wall thickness (m): log 0.22, wattle 0.15, adobe 0.40, turf 0.60, stone 0.50, brick 0.38, concrete 0.20 (+0.10
  mineral-wool insulation if modern).
- Minimum roof pitch (deg): thatch 45, bark 30, shingles 30, tiles 30, turf 25, metal 10, earth 2, concrete 2.
- Combustible: log, wattle, thatch, bark, shingles.
- U-value (ISO 6946): U = 1 / (Rsi + d/λ + d_ins/λ_ins + Rse), Rsi = 0.13, Rse = 0.04 m²K/W. λ from materials table
  (midpoint of range); concrete wall uses row \`concrete_rc\`; fallbacks: turf 0.4, stone 2.3, concrete_rc 2.3 W/mK
  ([unverified], flag lam_verified=false). u_range uses λ lo/hi.
- SHUTTER_U = U of 25 mm board with λ_mid(wood) = 2.8897 W/m²K.
- Glazed iff tech ≥ early_modern. HEATING_BASE_C = 15.5 (CIBSE TM41).
- ceiling_m = round(1.25·h, 2) if not glazed and t_mean < 15.5 (raised-arm height, Drillis & Contini 1966) else
  round((2.5/1.71)·h, 2) (h = stature, default 1.71 → 2.14 / 2.50 m).
- floor_m = round(ceiling + slab, 2); slab: concrete 0.22, brick 0.25, stone 0.25, timber (others) 0.25.
- area_per_person_m2(tech) = 8 · (output/180)^b, b = ln(40/8)/ln(6000/180) (power law through medieval 8 m² — Dyer 1986
  [unverified] — and modern 40 m² — Eurostat [unverified]). Values: neolithic 5.82, bronze 6.64, iron 7.36, medieval 8.0,
  early_modern 9.47, industrial 16.75, modern 40.0.
- ROOM_MIN_M2 = 7 (IBC 2018 §1208.3); WFR = 0.08 window/floor (IBC 2018 §1204.2).
- shared = class ∈ {RoomInFlat, RoomInHouse, Dorm}; n = max(1, residents); n_all = n+1 if shared else n.
  total = max(app·n_all, 7); kitchen = 0.25 total; hall = 0.10 total; living = total − kitchen − hall;
  rooms = 1 if shared else max(1, min(n, floor(living/7))); room = max(7, max(app·n,7)·0.65 if shared else living/rooms);
  stairs = stairs_m2(floor_m); dorm_room = max(7, app·n); dorm_hall = hall.
- stairs_m2(floor_m): risers = ceil(floor_m/0.17); going = 0.63 − 2·0.17 (Blondel 2R+G=0.63);
  area = round((risers/2 · going + 1.2) · (2·1.0 + 0.1), 2) (two flights, 1 m wide, 1.2 m landing). stairs_m2(3.0)=8.0.
- yard: lot = settlement_area_km2(people)·10⁶ · n / people; foot = total + 2·sqrt(total)·wall_thickness;
  yard = max(7, lot − foot) or None without settlement people. All areas rounded to 0.01.
- window_m2(floor) = 0.08·floor if glazed or t_mean ≥ 15.5 else 0.08·floor·min(1, U_wall/SHUTTER_U);
  window height = round(min(max(0.3, ceiling−0.9), max(0.3, sqrt(a))), 2) (0 if a=0); cover Glass/Shutter.

Worked: modern flat, 1 resident, 20 000 people → walls concrete U 0.33, ceiling 2.5, floor 2.72, room 26, kitchen 10,
hall 4, stairs 7.39, yard 982.56, windows room 2.08 m² (h 1.44). Medieval house, 5 residents, temperate forest
(t_mean 5, t_cold −8, P 600), village 500 → log U 0.582 (0.422–0.732), shingles 30°, ceiling 2.14, floor 2.39,
3 living rooms of 8.67, kitchen 10, hall 4, shutters 0.14 m².

### 3.3 Household stock (\`layout_stock.stock\`)

- Fire-making: tech ≥ industrial → matches (0.012 kg, tiny) (Walker 1826); else flint & steel (0.1 kg, small).
- Hearth kind (fire_hearths.hearth_kind): idx ≤ iron → OpenHearth; ≤ early_modern → Stove; industrial → Range; modern →
  none (gas cooker 40 kg, burner 1.75 kW, EN 30-1-1 [unverified]).
- Heat loss UA (W/K): floor = room+kitchen+hall (dorm: dorm_room), min 7; walls = 4·sqrt(floor)·ceiling (×0.5 in a
  multi-unit building); windows Σ area; U_win = 5.8 single glass (CIBSE) else SHUTTER_U; roof = 0 in building else
  floor/cos(pitch) with U_roof = U_wall; ventilation 0.33 · ACH · floor · ceiling, ACH = 0.5 glazed / 2.0 unglazed
  (CIBSE Guide A [unverified]). UA = U_w·max(0, walls−win) + U_win·win + U_roof·roof + vent.
- firewood_kg_day(build, t_out, residents, hearth, air_ratio=1):
  eff_heat = hearth_heat_eff(15.5, t_out, air_ratio) for open hearth, 0.70 stove, 0.40 range [unverified];
  heat_J = UA · max(0, 15.5 − t_out) · 86400; heat_fuel = heat/eff if eff > 0 else 0;
  cook_J = 2·3·4186·80 J/person/day (3 L water heated by 80 K for drink+cooking, same for food) · max(1,residents),
  divided by COOK_EFF low end: hearth 0.14 (Jetter et al. 2012, ES&T, three-stone fire 14–15 %), stove 0.70, range 0.40;
  kg = round((heat_fuel + cook_fuel)/15e6, 1) (15 MJ/kg dry wood at 20 % MC, USDA Wood Handbook [unverified]).
  Medieval house example above at 0 °C, 5 residents, stove → 10.3 kg/day. Item "firewood" size huge if ≥ 20 kg else large.
- hearth_heat_eff(t_in, t_out, a) = min(0.07, 0.3 − a·1005·max(0, t_in−t_out)/(13.1e6·0.232)); a ≥ 1 finite else error.
  (0.07: AP-42 §1.9 draft "fireplace without door ~7 %"; χr = 0.3 radiative fraction; Huggett 1980 13.1 MJ/kg O2
  [unverified]; O2 mass fraction 0.232.) May be ≤ 0 → hearth does not heat.
- Water: piped if modern, or industrial in a multi-unit building → kettle 1.7 L (1.0 kg). Else bucket 10 L (1.5 kg) and a
  day store of 15 L/person (Sphere Handbook 2018 water standard 1): before medieval → ceil(day_L/20) clay jars of 20 L
  (6 kg each, full); else one tub of day_L litres (0.08 kg/L empty, full).
- All stock items live in the kitchen (dorm: room0).

### 3.4 Doors (\`doors.py\`)

**State machine** (\`door_act(door, verb, actor_keys, force_n, inside=true, body_view)\`):

| verb | precondition → result | fail reasons |
|---|---|---|
| open | Closed → Open | locked; already_open |
| close / slam | Open → Closed (slam emits Slam sound) | already_closed |
| lock | lockable, Closed, (inside or has key) → Locked | no_lock; open; already_locked; no_key |
| unlock | Locked, (inside or has key) → Closed | not_locked; no_key |
| knock | always ok, Knock sound | — |
| ring | bell → ok, Ring sound | no_bell |
| look_out | see_through or peephole or Open | blind |
| break | not Open; requires force_n; strength = stored or computed; None → strength_unset (+gaps); force < strength → held; else → Open | already_open; strength_unset; held |

- has_key: door.id ∈ keys or "key:<door.id>" ∈ keys (keys from the person's items: any held item named key:<door id>).
- cost_s = timing.door_seconds(verb, body_view, by_key = !inside && has_key) (MTM-1 elements; body subsystem). On failure
  cost 0 except break (attempt costs time; = ROUND_S 3.0 s). knock/look_out have no time data (None + gap).
  Reference values for the default adult: open 1.298 s, close/lock/unlock/slam 1.102 s, ring 0.855 s, break 3.0 s;
  by key from outside: lock/unlock 3.417 s.
- can_pass(door) = door is None (opening) or state == Open.

**Strength** (door/gate): F = n · 108.24 · G² · D_mm · L_mm (screw withdrawal, Wood Handbook FPL-GTR-190/282 ch.8
eq. 8-10a, k = 15 700 lbf·in units ×4.448/645.16). Upper estimate (other links—bolt timber, leaf—not modelled). Window
→ None (glass strength unknown). Example G 0.45, 2 screws #8 (D 4.17 mm, L 19 mm) → 3473.3 N.

**Sound insulation** \`sound_loss_db(link, door, build)\` → (dB, gap):
- opening or Open → 0.
- window with glass_m: Rw(glass) − 3 dB frame, Rw linear in table (4 mm → 30 dB, 5 mm → 31 dB; National Glass tables
  1B/1D) within ±1e-6 m of edges, else fallback + gap.
- modern dwelling entrance (lockable Door on hall–stairs of Flat/RoomInFlat, or room0–hall of Dorm, build.tech == modern)
  → 30 dB (dwelling door norm).
- else fallback door.sound_loss_db (drawn at creation from hash in [20,30] dB doors / [25,30] windows; SP 51.13330.2011
  [S]) + gap "no gap/seal data".
- wall_loss_db: mass law R = max(0, 20·log10(ρ·d·f) − 48) dB (NRC CBD-239, Warnock 1985 eq.1), f = 500 Hz
  [unverified], ρ: log 500 kg/m³ (COMPF2), stone 2700 (granite); other materials → hash in [45,50] dB + gap.
- opening_width_m: = build.doors[door|door_in].width_m (outer if an end is stairs/yard/street or dwelling entrance).
- door sound levels (knock/slam/break/ring): panel energy-balance law documented but no numbers → always Unknown with
  gap names (knock: leaf_kg, thickness_m, sigma, knock_energy; slam: leaf_kg, width_m, slam_speed, sigma; break: stiffness,
  sigma; ring: bell_kind). **Rust: model them, see §8.**
- scene_link(graph, here): the door of the scene place: first a dwelling entrance, else first door/gate, else first window.


### 3.5 Routing and travel time (\`travel.py\`)

**route(graph, a, b, windows=false)** → {places, links, metres, unknown, doors, ok}:
- a == b → ok, metres 0. No path → ok=false, metres None.
- metres = Σ length (unknown counted 0); unknown = count of links with None length; doors = ids of doors on the path
  that are not passable (state ≠ Open).
- Python's Dijkstra (networkx) tie-breaking is implementation defined. **Rust must define it**: minimise (total weight,
  hop count, lexicographic sequence of place ids).

**minutes_detail(route, speed_fn, env_fn, graph, body_view)**:
- for each link with length > 0: v = speed_fn(link.kind, medium, env) where medium = Water for water links else the
  medium of link.b; v ≤ 0 → error "cannot walk". t_link = m / v / 60. Unknown/zero lengths contribute 0.
  (For Stairs links the length is vertical metres; speed_fn is expected to give vertical speed.)
- door_s: for every non-passable door on the path: locked → door_seconds(unlock, by_key) + door_seconds(open); closed →
  door_seconds(open). No body → 0 and gap travel.body_view; body without hand data → gap travel.hand_function.
  Infinite time → error.
- minutes = Σ t_link + door_s/60, and if the route has ≥ 1 link: max(1, minutes) (MIN_STEP_MIN = 1, the world clock step).

**Multi-day trips (trip_between)**:
- road_route: Dijkstra by km over roads {a, b, km, kind}; water modes use kinds {sea_lane, current, mixed}, land modes
  exclude {sea_lane, current}; parallel roads keep the shorter.
- Speed: walking uses speed_fn("road", Land, {}) if given, else mode speed (§3.8), else speed_fn with {mode}; None → gap.
- Travel share of the day: carried modes (cart, bus, train, ferry) → 1.0 ("carried"); otherwise "derived":
  awake = NORM_WAKE/(NORM_SLEEP+NORM_WAKE) = 960/1440 = 2/3; halt = awake·(1 − MARCH_DAY_MIN/NORM_WAKE) = 2/3·(1−480/960) = 1/3;
  share = awake − halt = 1/3 (8 h of 24: FM 21-18 march day 8 h, 32 km at 4 km/h [S]; Borbély 1982 two-process sleep).
  Independent of day length.
- moving = km·1000 / v / 60; per_day = share·day_min (day_min = world day, default 1440).
  If moving ≤ per_day (or isclose) → minutes = moving, days = 0. Else ratio = moving/per_day;
  full = (round(ratio) if isclose(ratio, round(ratio)) else ceil(ratio)) − 1 (nights);
  rest = moving − full·per_day; minutes = full·day + rest; days = full + 1. minutes = max(1, minutes).
  Tests: exactly k·per_day → (k−1)·day + per_day minutes, k days; per_day exactly → days 0.

**leave_cost(graph, where, target, now, schedule, speed_fn, …)**: minutes to target; arrive = now + ceil(minutes);
due = earliest schedule row with at_min ≥ now (ties by place); extra = minutes target→due.place (0 if same/no path);
late = max(0, ceil(arrive + extra − due.at_min)).

**scene_length_hint(plan, now, route_min)**: limits = [next.at_min − route_min − now] if next; [activity_until − now];
if none and busy_until > now → [busy_until − now]; result max(0, floor(min)) or None.

**known_targets(graph, known_ids, where)**: places the person knows, reachable from where, sorted by id → (id, kind).
This is the engine's "go to" action menu.

### 3.6 Whereabouts registry (\`whereabouts.py\`)

- place_person: initial placement only; already present → error. Event Placed (if time given).
- start_move(person, to, now, minutes, mode): errors if unknown person, already in transit, already at \`to\`, minutes None.
  dur = max(1, ceil(minutes)); transit {from, to, depart = now, arrive = now + dur}; pos cleared; event Left.
- move(...): route + minutes from the graph then start_move; no route → ok=false.
- arrive_due(now): sorted (arrive, person, to) with arrive ≤ now. settle(now): applies them in that order, event Arrived
  stamped with the *arrival* minute (not now).
- who_at(place): persons with place == place and no transit, sorted. In transit a person is in **no** place.
- free_at(person, t, plans, place?): unknown → (false, unknown); transit arriving after t → (false, transit, from=arrive);
  plan.busy_until > t → (false, busy, from=busy); place given and not there (or not arriving there) → (false, elsewhere);
  else free.
- events_since(t, place?): events with t ≥ t and (place == p or to == p).
- [NEW] (DECISIONS 65) The events are kept per person in time order (the trail) and are part of a save. The last one agrees with
  the row: an event at an earlier time than events already noted takes their place. relocate(person, to, t): at once, events
  Left (if he stood elsewhere) and Placed. depart(person, t): leaves for another site, the row goes, event Left without a `to`.
  spot_at(person, t): the place of the last event up to t; on the way after a Left; away (not at this site) after a depart and at any
  time before one; before the first event kept, the place that event names. prune_before(t, whom) drops the events before t
  except the last one of each person; the world calls it per site after the hazard pass of each local day.
  rehome(person, old, new): a rebuilt place graph has another home for him; row and trail name `new` where they named `old`, no
  event, he did not move.
Test: start_move at 10 for 0.5 min → arrive 11; settle(10) nothing; settle(11) arrives; events [placed, left, arrived].

### 3.7 Public places (\`public.py\`)

- ALWAYS open kinds: room, hall, stairs, yard, street, field, water, pier.
- hours_of(kind, day_min=1440): config hours (h_from, h_to) scaled ·day_min/24 (integer floor); shop 8–21 h, cafe 8–22 h
  (verbs.HOURS); otherwise the shift span: earliest shift start 7 h to latest start 9 h + 8 h shift = 7–17 h.
- Workdays only for kinds governed by shifts (not shop, not cafe, not configured): weekday (day+week offset) % 7 < 5.
- open_at: lo ≤ m < hi, or wrap-around (m ≥ lo or m < hi) when lo > hi.
- NEED (verb → place kind): buy→Shop, work→own work place (id == graph.work or parent == work), eat_out→Cafe,
  get_treatment→Clinic, ride→Station, sail→Pier, sleep/cook/wash→Room or Hall tagged Home, trade→Market, fish→Water,
  plough→Field; others anywhere. place_ok also checks open_at if time given.
Tests: hours(shop) = (480, 1260); hours(work) = (420, 1020); work open at 8:00 weekday 0, closed weekday 5; shop open Sunday.

### 3.8 Transport (\`transport.py\`)

| Mode | knowledge node | stop | medium | scheduled | carried | seats | earliest era | speed |
|---|---|---|---|---|---|---|---|---|
| Walk | trails | – | land | no | no | 1 | neolithic | 4.2 km/h (service_place WALK_KMH) |
| Bicycle | steam machines | – | land | no | no | 1 | industrial | physics: bike_speed_ms |
| Boat | boats | pier | water | no | no | cfg | neolithic | cfg (hull [unverified]) |
| Cart | pack animals & wheel | – | land | no | yes | cfg | bronze | physics: cart_speed_ms |
| Bus | motors | station | land | yes | yes | cfg | modern | cfg |
| Train | steam machines | station | land | yes | yes | cfg | RAIL_TECHS[0] = industrial | 120 km/h |
| Ferry | boats | pier | water | yes | yes | cfg | medieval | cfg |

- modes_at(tech, {kind, water}): tech = knowledge bitmask (bit per tree node) or era; era test: era index ≥ earliest.
  Water modes need water; Bus and Ferry need Town/BigCity (if kind given).
- Cart (Baker 1903 *Treatise on Roads and Pavements* §24 [OCR]): F = (μ_r cosθ + sinθ)·M_total·g; F ≤ 0 → step speed;
  F > 0.25·M_beast·g → None (cannot pull); else v = min(step, 0.1·M_beast·g·1.12 / F); step default 1.12 m/s (2.5 mph).
- Bicycle (Martin et al. 1998): solve P·0.97698 = a V³ + b V² + c V by bisection, a = 0.5ρ(0.262 + 0.0044),
  b = 0.0087, c = 0.0032·m g + 0.091 + m g sinθ, m = rider + 15 kg [unverified]. P ≤ 0 and c ≥ 0 → 0; downhill coast
  root when P = 0 and c < 0. Bracket doubling from [0,1], 80 bisection steps. 150 W, 70 kg, ρ 1.2 → 9.106 m/s.
- wait_minutes(mode, now, day=1440): non-scheduled 0; t = now mod day; t ≤ first → first − t; else next = first +
  ceil((t−first)/iv)·iv; if next ≤ last → next − t else day − t + first. Test (interval 15, first 360): now 300 → 60; now 361 → 14.
- ride(mode, a, b, now, income, metres|graph, has_pass): ride_min = metres / v / 60; fare = money.share(income, permille)
  for scheduled modes without pass.
- personal(things): owned vehicles and passes from inventory (Rust: from typed items).

### 3.9 Residents of a building (\`residents.py\`)

- flats_in(class, ctx): not in building → 1 (RoomInHouse 2: tenants + owners); ctx.flats if known; else
  max(min_flat, flats_per_floor · floors(town|big_city)) if configured; else min_flat (the known flat number is a lower bound).
- Resident ids "res.<building>.<flat>.<n>" for flats 1..count except the household's own flat, n in 0..per_flat.
  sex = hash(seed, rid, "colleague") pick; occupation/workplace/income via society \`jobs.pick(seed, rid, relation)\`;
  age band retiree/working by occupation; exact age None.
- neighbor_ids(flat, reach=1): residents of flats within ±reach (same building); neighbors_of(rid) excludes self; without a
  list returns n=0 of flats flat±reach (≥1). Test: neighbors_of("res.b.3.0") → ["res.b.2.0", "res.b.4.0"].


### 3.10 Arena geometry (\`positions.py\`)

- dist = hypot; bearing_xy(p,q) = degrees(atan2(qx−px, qy−py)) mod 360 (compass); angle_diff(a,b) = signed b−a in
  (−180, 180], + = clockwise/right; heading_vec(deg) = (sin, cos).
- rel_angle(observer, target): coincident → front; |d| ≤ 60 front; |d| > 120 rear; else flank_r if d > 0 else flank_l.
- in_view: coincident or |d| ≤ 100. (Light/occlusion decided by perception.)
- in_reach(a, b, reach): same place and dist ≤ reach + chest_depth(target_h)/2 + EPS (reach measured from attacker centre
  to target's chest surface). Test: dist 1.5, reach 2.5 → true; reach 0.7 → false.
- nearest(actor, ids): same place only; iterate ids sorted; strictly smaller distance (by > EPS) wins → ties to smaller id.
- in_bounds / clamp to bounds; blocked(xy, pad) = inside any obstacle grown by pad.
- occupied(xy, body_width=shoulder(1.71), ignore): first actor (sorted id) in the arena's place with
  dist < w/2 + body_radius − EPS. Lying bodies still occupy floor.
- line_clear(a, b, others=true): segment vs every obstacle (Liang–Barsky); then third bodies (not endpoints, not lying/
  under/swim, not coincident with an endpoint) block if point–segment distance < body_radius. Sitting/standing block.
- step_toward(pos, target, max_m, stop_at): go = clamp(d − stop_at, 0, max_m); face target. step_away(pos, threat, max_m):
  unit vector from threat (coincident → opposite of facing), full max_m, face direction of travel.
- move(actor, max_m, toward | away | to, keep_facing):
  - toward: step_toward(target.xy, stop_at = 2·body_radius) (touching, not inside);
  - away: step_away from threat_center(ids) where weights w = 1/max(dist, 0.1) (closer threat pulls more);
  - to: step_toward point.
  - end = _free_end: clamp to bounds; if end inside an obstacle (grown by pad = body_radius) or the segment crosses a grown
    obstacle → bisection 30 iterations on t∈[0,1] keeping the last free t.
  - if end occupied by another body → bisection 30 iterations on the segment start→end for the last unoccupied point.
  - facing: keep if keep_facing (backing off) else new facing.
  Test: wall at y=4 with pad → stop below 4 − 0.2214; approach to contact → distance 2·0.2214 (±1e-3).
- threat_center, within(radius) (same place, sorted by (dist, id)).
- to_scene/from_scene via origin.

### 3.11 Formation (\`formation.py\`, \`scene_formation.py\`)

- frontage_m(height, reach, kind, extra) = shoulder(h) + reach·LATERAL_SHARE[kind] + extra; LATERAL_SHARE cut 1.0,
  blunt 1.0, pierce 0.0. Checks: sword 1.4 m, 1.71 m → 1.84 m ≈ Polybius 18.30 (6 ft per Roman swordsman); spear →
  0.44 m ≈ Asclepiodotus *Tactics* 4.3 synaspismos 1.5 ft; Polybius 18.29 phalanx 3 ft (shoulders + shield, pass shield as extra_m).
- build_formation(ids in fill order, bodies, weapons, front_width, origin, facing):
  step = max frontage over members; files = max(1, floor((front_width + EPS)/step)) if width > 0 else n, capped at n;
  depth = step (Asclepiodotus 4.1: depth interval equals frontage); ranks = ceil(n/files).
  Fill rank by rank; a full rank left→right; the last incomplete rank fills **centre-out** (order by |f − (files−1)/2|, f).
  Slot position: lateral = (f − (files−1)/2)·step along right vector heading(facing+90); back = r·depth + chest_depth(h)/2
  along −forward. Returns slots{id: rank,file,x,y}, ranks[[id|None]], files, step, depth, facing, origin.
- neighbors(left/right/front/back), flank_of: rank 0 → front_left / front_right (extreme filled files when > 1 filled)
  / front; last rank → rear; else inner.
- remove_from_formation → hole; gaps: holes in rank 0 or holes with someone behind; gap_fill_candidates: members of ranks
  behind the gap, sorted by (distance from current arena position or slot, id), optional capable filter; fill_gap swaps.
- push_chain(actor): same file members behind, until first hole.
- attackers_on(target, enemies, reaches, heights, weapons): candidates = enemies in same place, not lying/under, within
  reach + chest_depth(target)/2 + EPS, clear line (obstacles only). Sorted by (distance, id); each takes an arc
  half-angle asin(min(1, (w/2)/max(d, w/2))), w = frontage (if weapon known) else shoulder width; accepted if its azimuth
  from target is ≥ half + half_other − EPS away from every accepted one. Test: 12 enemies on a 0.9 m ring with reach 1.4 → all 12 fit (shoulders only);
  with weapons=sword (frontage 1.84 m) fewer than 12 but ≥ 1; reach 0.1 → none.
- scene_formation: groups_of = sides with ≥ 2 members, only if ≥ 2 sides present. facing_to = bearing from own centroid
  to enemies' centroid (no enemies → to arena centre; at centre → first member's facing). front_axis: |fy| ≥ |fx| → "x".
  Width = arena extent along that axis. Origin = own centroid. Slots outside bounds are clamped.
  maintain(form, out_ids, capable): remove each (event RankLeft); for each rank-0 gap, nearest capable from behind fills
  it (event GapFilled) and is teleported to the slot (Rust: should *walk* there—see §8).
  threats: for each formation member with attackers: own = 1 + neighbours left/right present; len(att) > own →
  EnemyOutnumber{enemy, own}; any attacker in rear → EnemyRear; attacker in flank on an open side (no neighbour or
  front_left/right extreme) → EnemyFlank. These are morale inputs.

### 3.12 Pursuit (\`pursuit.py\`)

- catch_m(h) = 0.7 + chest_depth(h)/2 = 0.82397 m (hand reaches body).
- default run speed when none given: locomotion.speed_ms(default adult, run) = 3.066 m/s.
- flee_route(actor, threats seen, exits, cover points, speed_of): candidates = open exits (rank 0) and cover points
  (rank 1) with clear line (obstacles only). t_self = dist/v_self; t_threat = min over threats of max(0, dist(threat, c)
  − catch_m)/v_threat; margin = t_threat − t_self; keep margin > 0; best = min(−margin (inf → −1e18), rank, ref, xy).
  None → "away": unit vector from threat_center to self (coincident → facing), ray to the nearest bounds edge (t > EPS).
  No threats → stay.
- chase_step(fugitive, pursuers, seconds, speed_of, target, t0): target default flee_route; dt = min(seconds,
  catch/(2·v_max)) (no tunnelling); loop: fugitive moves to goal; if exiting target and within catch of the exit →
  if exit.to_place, fugitive's place changes; stop. Each pursuer (sorted) in the same place moves toward the fugitive;
  dist ≤ catch + EPS → caught. Returns caught_by, gap_m (min centre distance among same-place pursuers, inf if none),
  exited, arena, seconds elapsed. speed_of may depend on time (fatigue).
- escaped(fugitive, observers, sees, hears): no same-place observer sees or hears him.
- back_exposed(fugitive, striker, reach): same place, striker in fugitive's rear sector (and in reach if given);
  disengage_exposed: enemies hitting the back on disengage (reach default 0.7).

### 3.13 Crowd (\`crowd_flow.py\`)

| Constant | Value | Source |
|---|---|---|
| Weidmann v0, γ, ρmax | 1.34 m/s, 1.913 p/m², 5.4 p/m² | Weidmann 1993, ETH IVT 90 |
| FRUIN_TOUCH | 0.28 m²/p (≈3.57 p/m²) | Fruin 1971 |
| STILL_DANGER / CRUSH | 5 / 6 p/m² | Still 2000/2014; Fruin 1993 |
| SHOE_MU | 0.5 | Grönqvist et al. 2001 Ergonomics 44:1102 |
| MIP | 9800 Pa | ATS/ERS 2002 (MIP ~75–105 cmH2O) |
| ADULT_MASS | 65 kg | physics body median |
| CHEST_HEIGHT_SHARE | 0.2 h | Drillis & Contini |

- level(ρ): < 0.5 free; < 1/0.28 touch; < 5 dense; < 6 danger; else crush.
- flow_speed(ρ, v0) = v0 if ρ ≤ EPS; 0 if ρ ≥ 5.4; else max(0, v0(1 − exp(−1.913(1/ρ − 1/5.4)))).
- flow_rate = ρ·v·width (p/s).
- packing_density = 1/(π/4 · shoulder · chest_depth) = 11.594 p/m² at 1.71 m.
- transmission(ρ) = 0 below 1/0.28, 1 at packing, linear between.
- crush_force(ρ, depth_m) = max(1, depth·sqrt(ρ)) · μ m g · transmission(ρ).
- ventilation_share(F) = max(0, 1 − (F / (shoulder·0.2h)) / MIP).
- crush_events(ρ, seconds, rng, depth): ChestCompression{force, ventilation, seconds, level} if ventilation < 1;
  KnockedDown{at_s ~ U(0, seconds), force} if F > μ m g (RNG only picks the instant; seed mandatory).
  Tests: crush_force(2, 10) = 0; crush_force(7, 6) > 1000 N; ρ 1 → no events.
- area_of(arena) = bounds area − obstacles (clipped); local_density = (1 + #within r)/(π r²), r default 1 m (Still).
- flight_neighbors(fleeing, radius, sees): observer → fleeing persons it can see (default: line_clear). Morale consumes it.

### 3.14 Zones and objectives (\`objective.py\`)

- in_zone: rect with EPS tolerance or even–odd polygon test; area: rect or shoelace.
- holders(zone): capable actors with a side inside the zone, grouped by side, sorted; beyond_holders: in zone.beyond.
- taken_by: winners = sides with capable members in zone or beyond while no other side has capable members *in* the
  zone; exactly one winner → it; several and attacker among them with members in the zone → attacker; else None.
- contested = more than one side holds the zone.
- wading_factor(depth, h): ≤ 0 → 1; r = depth/h; r ≥ 0.818 (acromion) → None (swim); r ≤ 0.72 (xiphoid) →
  1 − 0.65·r/0.72; else 0.35 (Barela, Stolf, Duarte 2006, J Electromyogr Kinesiol 16:250: ~0.4 vs ~1.2 m/s).
- crossing_time_s(zone, speed | speed(depth), h, swim_ms): L = crossing_m or min bbox side; inf if v ≤ EPS.
  Tests: ford rect (0,10,20,20) depth 0.6 m (L = 10 m) at 1.3 m/s → more than 10/1.3 s; zone 5×5 m depth 2.0 m → inf,
  with swim 0.5 m/s → 10.0 s; wading_factor(0.72·1.71) = 0.35.


### 3.15 Place perception filter (\`view.place_view\`) — engine API, not prose

Python builds a structure for an LLM prompt, but it encodes a real mechanic: **what an observer may know about the
place he is in**, given his percepts (from the perception subsystem). Keep it as engine API returning enums.

Constants: HALL_SOCIAL_M = 3.66 m (12 ft, Hall 1966 *The Hidden Dimension*, far social phase); HALL_PERSONAL_M = 1.22 m
(4 ft); ARM_REACH_M = 0.7 (fist); STEP_M = 0.415·1.71 = 0.70965.

Distance bands (upper bound inclusive): Close ≤ 0.7 + body_radius = 0.921445; TwoSteps ≤ 2·STEP = 1.4193;
FewSteps ≤ 3.66; TenSteps ≤ 10·STEP = 7.0965; TwentySteps ≤ 14.193; else Far.
near_m(h) = 0.7 + body_radius + 0.415 h (= 1.631 m at 1.71) — defined but not used by place_view (see §7).

Distance and place of a percept are \`Percept.dist_m\` and \`Percept.place\` (s01). The scene pass gives both for what is
seen or touched; the general pass of perception gives the distance alone. A voice, a smell or a vibration gives neither.
Without an arena, an unknown distance puts the entry last in Far, with no band.

Algorithm place_view(place, arena, observer, percepts, items_here, doors, env):
1. Merge percept entries with the same ref: primary = the sight entry if any, else first; missing keys filled from the
   others (except \`via\`); touch flag if any entry is touch. Entries without ref are kept separately.
2. Sort entries by (arena distance if both on arena, else percept dist or ∞, ref). Skip the observer himself.
3. For each: identity = known name | description | species (never an engine id); posture = percept posture, else if
   seen by sight with sight level ≥ Silhouette (SIGHT_LEVELS order) and the target is on the arena → arena posture;
   activity, signs, where (bearing key from perception), via (Hearing | Other if not sight), touch.
4. If percept's place or the target's arena place ≠ observer's place → Outside list.
5. Same place on arena → dist band. Near if (arena: same place and dist ≤ 3.66) or (percept dist ≤ 3.66); else Far.
6. Windows: if place has windows and daylight word known → Far gets Window{Light|Dusk|Dark}.
7. can_see = place lit or env lit or daylight ∈ {unknown, day, dusk}. Doors: label kind (or neighbour description);
   state Open/Closed only if can_see or observer within 0.921 m of the door.
8. Things: only items present AND in percepts.things AND with a typed description.

author_block (prose layout for an author) → **dropped**; but its *spot classification* is a useful engine descriptor:
spot(xy): within touch (0.921 m) of an exit → AtDoor/AtExit; within touch of two walls → Corner; one wall → AtWall;
within touch of an obstacle → AtObstacle; within the middle quarter box (|dx| ≤ W/4, |dy| ≤ H/4) → Centre; else Aside.
beside = others within 1.22 m; facing = the other within 3.66 m with minimal (|off-axis angle| ≤ 60°, dist, id).
time_of_day phases (phase = hour/day_h mod 1): <0.2 Night, <0.3 Dawn, <0.4 Morning, <0.6 Day, <0.7 Evening, <0.8 Dusk, else Night.

### 3.16 Environment at a point (\`environment.py\`, \`daylight.py\`, \`snow.py\`, \`water_temp.py\`)

**env_of(place, t, weather, sky, hydro, history, height, body, water_history, flux_ratio)**:
- outdoor lux = sky_light.lux_outdoor(sky, weather) (other spec). Indoors: natural = outdoor · daylight_factor (place or
  daylight.typical()). Outdoors: natural = outdoor · sky_light (canopy, default 1).
- heat sources: fire.source_effects(place.sources) (§3.17); lux = natural + Σ source lux.
- air: indoors place.air_c or weather temp; wind/rain/snow/gust/fog zeroed indoors.
- is_day = sky_light.is_day(natural); water = water_at; ground = ground_at.

**Daylight factor** (BRE average DF, Littlefair BR209 / BS 8206-2): DF% = T·Aw·θ·M / (A(1 − R²)); fraction = DF%/100,
clamped [0,1]. T glass 0.85 / shutter (open hole) 1.0; M glass 0.9 / shutter 1.0; θ = 90° (vertical window, no
obstruction); A = 2·floor + 4·sqrt(floor)·ceiling; R = area-weighted (floor 0.2, ceiling 0.4, walls refl(material) from
table else log 0.3, wattle 0.4, adobe 0.35, turf 0.1, stone 0.35, brick 0.25, concrete 0.4, unknown 0.3) [all unverified].
No window or floor → 0. of_build(area_key): rooms with windows → of_room; hall/stairs/yard → 0; unknown key → None.
typical() = of_room(7, ceiling_m(glazed era, default climate)=2.5, 0.56, shutter) = 0.01369.

**Water** water_at(cell, hydro, history, height, flux): depth from cell.depth_m, hydro.depth_m, river profile
(offset = cell.offset_m or river_dist_km·1000), or sea −elev_m.
river_profile(W, offset, Q): Q default channel_discharge(W) (planet); D = channel_geometry(Q).depth (Andreadis et al.
2013 WRR 49:7164 bankfull geometry); parabolic section dmax = 1.5 D; u = 2|offset|/W; depth = dmax(1−u²) if u < 1;
v_mean = Q/(W D); local v = v_mean (depth/D)^(2/3) (Manning, common slope). Water temp only if depth > 0 and whole-body depth
known: lake → lake_depth_m, river → mean D, sea/unknown → gap. wade_level by BODY_FRACTIONS (ankle 0.039, knee 0.285,
hip 0.530, chest 0.720, shoulder 0.818 × height): ≥shoulder Swim, ≥chest Chest, ≥hip Waist, ≥knee Knee, else Ankle; 0 Dry.

**Water temperature** (Edinger, Brady & Geyer 1974 via HESSD 2017-443 eq. 7–9; CE-QUAL-W2 v3.1 A-205; QUAL2K; CEH/WMO 2008 ch.8):
hourly step: T_d = dew point(vapor_hpa); W2 = W10·(2/10)^(1/6); f = 9.2 + 0.46 W2² (W/m²/mmHg);
β = 0.35 + 0.015 T_m + 0.0012 T_m², T_m = (T_d + T_w)/2; K = 4.5 + 0.05 T_w + (β + 0.47) f;
S_net = (1 − A_fresnel(sun elev)) · shortwave(sun, cloud, fog, flux) (A: unpolarised Fresnel, n = 1.333, elev ≤ 0 → 1);
T_e = T_d + S_net/K; τ = ρc·h/K (ρc = 4.186e6); T ← max(0, T_e + (T − T_e)·exp(−3600/τ)).
Start = max(0, first-hour air temp). Valid only if Σ dt/τ ≥ 3 (else gap with hours_needed = ceil(3ρc h /(K_min·3600)),
K_min at T_w = 0, W = 0, β at its vertex T_m = −6.25). Chunked integration must equal whole-series integration.

**Snowpack** (USACE EM 1110-2-1406, 1998): per weather hour: swe += snow_mm; if swe ≤ 0 → (0, melted=false);
fresh snowfall resets melted=false; albedo 0.40 if melted else 0.80; melt = min(swe, potential); swe −= melt;
melted |= melt > 0; all gone → melted false. Potential (mm w.e., ≥ 0) = radiation + (convection + condensation + 0.5)·hours/24
+ 0.0125·max(0,T)·rain_mm. Radiation: W = (1−α)·sun_ground + 0.985·sky_ir − 0.985σ(273.15)^4; mm = 1000·(W·h·3600/1000)
/ (334.9·1000·0.97). sky_ir = min(1, 1.24(e/T)^(1/7)(1 + 0.22c²))·σT⁴ (Brutsaert 1975/82 [S]; fog → c = 1).
Convection mm/day = K_c·(9/5)·(p/1013.25)·(T_a − 0)·v; condensation = K_e·(e_a − 6.11)·v; with K = EM coefficient
(0.00629 conv, 0.054 cond, inch/day per mph) × ((2/0.3048)(10/0.3048))^(−1/6) × 25.4 / 0.44704 → ≈ 0.263 and 1.25 [calc].
Snow on ground = replay of the full hourly history from bare ground (Python) → **Rust: incremental state per cell**.
[Rust, DECISIONS.md 57: at a snow share of 0.1 or less the snow of an hour counts as rain and does not lie. DECISIONS.md 56:
snow from before the first stepped day is unknown, bounded by `HazardState::snow_unseen_mm`, not 0.]

**Ground footing** ground_at(cell, history, water, height, air, indoors, flux):
cramped → Cramped; water deeper than ankle → Poor (+reason water_<level>), surface ShallowWater; outdoors: snow > 0 and
surface dry → Snow/Poor; wet = rain in last MOIST_H hours > 0; wet and air < 0 °C and no water → Ice/Ice; else wet, dry
surface and ground ∈ {earth, clay, field, path} → Mud/Poor if rain ≥ mud threshold (config; Python unset → reason
mud_unknown). [Rust, DECISIONS.md 57: in an hour with a snow share of 0.9 or more the rain wets nothing.] Slope: slips if required friction (locomotion.required_friction(tan θ, walk); μ_req 0.17–0.20, Redfern 2001)
> available COF of the surface → Poor. Worst footing by penalty (Good 0 > Poor −10 > Cramped −15 > Ice −25).


### 3.17 Fire (\`fire.py\`, \`fire_fuel.py\`, \`fire_kindle.py\`, \`fire_hearths.py\`, \`fire_spread.py\`, \`smoke_ray.py\`)

**Fuel models** (Anderson 1982 INT-122; ref. midflame wind 5 mph = 2.2352 m/s, 1-h fuel moisture 8 %):

| Fuel | model | ROS ch/h | load t/ac | depth ft | σ 1/ft | Mx % | WAF | → ROS m/s | load kg/m² | residence s |
|---|---|---|---|---|---|---|---|---|---|---|
| grass | 1 | 78 | 0.74 | 1.0 | 3500 | 12 | 0.36 | 0.4359 | 0.1659 | 6.58 |
| brush | 5 | 18 | 3.5 | 2.0 | 2000 | 20 | 0.42 | 0.1006 | 0.7847 | 11.52 |
| litter | 8 | 1.6 | 5.0 | 0.2 | 2000 | 30 | 0.28 | 0.00894 | 1.121 | 11.52 |
| timber | 10 | 7.9 | 12.0 | 1.0 | 2000 | 25 | 0.36 | 0.04415 | 2.690 | 11.52 |
chain/h → m/s ×20.1168/3600; t/ac → kg/m² ×0.2242; residence τ = 384/σ min (Anderson 1969 INT-69).

- Rothermel 1972 (INT-115) wind factor: β = (load·0.2242/4.8824)/(depth·32), β_op = 3.348σ^−0.8189,
  C = 7.47 exp(−0.133 σ^0.55), B = 0.02526 σ^0.54, E = 0.715 exp(−3.59e−4 σ); U (ft/min) = midflame m/s /0.3048·60;
  φw = C U^B (β/β_op)^−E. η_M(r = M/Mx) = 0 if r ≥ 1 else max(0, 1 − 2.59r + 5.11r² − 3.52r³).
- ros_m_s(fuel, M, wind10, along, sheltered) = ROS_ref · (1 + φw(wind10·WAF·max(0, along))) / (1 + φw(2.2352)) ·
  η_M(M)/η_M(8). WAF sheltered = 0.15 (Andrews 2012 RMRS-GTR-266: closed canopy 0.1–0.2).
- Ignition probability (Schroeder 1969 in NFDRS form, Cohen & Deeming 1985 PSW-82): M ≥ Mx → 0; tool flame → 1;
  spark/ember: Qig = 144.5 − 0.266T − 0.00058T² − 0.01TM + 18.54(1 − e^{−0.151M}) + 6.4M (T °C, M %);
  χ = (344 − Qig)/10; P = min(1, 0.000923 χ^3.6 / 50) (0 if χ ≤ 0). ignite: roll = rng.roll(key, 10000) ∈ 1..10000,
  lit iff roll ≤ round(P·10000).
- Wood heat: GCV_d = 18.608 MJ/kg (Rothermel 8000 BTU/lb). NCV_w (EN ISO 18125 via FAO/Krajnc 2015):
  M = mc/100, w = M/(1+M), NCV = GCV(1−w) − 2.447w − 2.447·0.0901·6·(1−w) MJ/kg; per kg dry (with its water) =
  NCV·(1+M), floored at 0 (no self-sustaining burn above ≈706 % MC).
- Oil lamp: HHV (Demirbaş 1998 Fuel 77:1117) = 49.43 − (0.041 SV + 0.015 IV) kJ/g with olive SV 190, IV 84.5 (Codex
  CXS 33-1981); NCV = HHV − 2.447·0.0901·h, h = 11.8 % (triolein) → 37.76 MJ/kg; burn 5.46 g/h (QUT eprints 7780).
- Candle: 0.105 g/min × 43.8 MJ/kg (Hamins, Bundy, Dillon 2005 JFPE 15:265) → 76.65 W; 1 cd = 4π lm → luminous efficacy
  4π/76.65 = 0.1639 lm/W applied to all open flames. Torch: burn = mass/burn_min from the gear catalogue, heat by its
  material mix (timber = NCV(0); resin 38.59 MJ/kg, Demko et al. 2022).
- Campfire burn rate (Babrauskas 1979 COMPF2, NBS TN 991 §4.2): surface regime ṁ_s = (4/D)·M0·v_p·(m/M0)^(1−1/F),
  v_p = 1.24e−3/ρ·D^−0.6, F = 2; porosity regime ṁ_p = (0.22/ρ)(s/h_c)(M0/D); ρ = 500; rate = min. Stack geometry from
  the firewood catalogue item (log_d, gap, stack_h).
- power_w(src) = burn_kg_h/3600 · heat_j_kg (or explicit power_w). can_burn(campfire) = NCV_dry(moisture) > 0.
- Radiant flux (point source, Modak 1977; SFPE): q = 0.3·P/(4πR²) [kW/m² ÷1000]. Heat absorbed by a person =
  q · BSA(Mosteller)·0.725·0.3 · 0.95 (Fanger 1970; ISO 7726). Lux = 0.1639·P/(4πR²).
- Pain (API RP 521): table (1.74 kW/m², 60 s), (2.33, 40), (2.90, 30), (4.73, 16), (6.94, 9), (9.46, 6), (11.67, 4),
  (19.87, 2); ≤ 1.58 → none; log–log interpolation inside; outside the table t = t_edge·(q_edge/q)^(4/3).
- Burns (O'Sullivan & Jagger 2004 HSL/2004/04): dose = q^(4/3)·t TDU; degree thresholds from body injury BURN_TDU (80,
  240, 870 for 1st/2nd/3rd); area = Σ exposed part shares × 0.5 (one side faces the fire); severity ABA: 1st → 1;
  2nd: <10 % → 2, ≤20 % → 3, else 4; 3rd: <2 % → 2, ≤10 % → 3, else 4.
- Smoke (Tewarson SFPE): yields soot 0.015 g/g, CO 0.004 g/g; visibility = 3/(σ_ext·C) (Jin 1978; σ_ext from perception,
  Mulholland & Croarkin 2000); CO ppm = C_CO·1000·24.45/28.01; FED rate = ppm/35000 per min (ISO 13571, Purser).
  Gaussian ground plume (Briggs 1973 rural class D): σy = 0.08x(1+0.0001x)^−0.5, σz = 0.06x(1+0.0015x)^−0.5,
  u = max(1, wind) (Turner 1970), C = Q·exp(−y²/2σy²)/(π σy σz u). smoke_in_room: burnt mass / volume, well mixed.
  Smell threshold 35 µg/m³ (EPA PM2.5 daily norm as proxy).
- wind_to_deg(from) = (270 − from) mod 360 (math angle from +x); plume_xy → (downwind, crosswind).
- mean_smoke along a sight line (smoke_ray): (1/L)∫C dl, 5-point Gauss–Legendre per sub-interval; cuts at s = flame·2^n
  and where the line crosses the plume axis and k·σy rays (k ∈ {0, .5, 1, …, 3, 4, 5, 6, 8}); the part within flame_m
  downwind of the fire is excluded; endpoint at the fire skips that plume.
- step_fire(state, dt, env{wind, wind_from, rain_mm/h, air}): rain → every unburnt/burning cell moisture = max(M, 35 %)
  (NFDRS Deeming 1977), burning cell with M ≥ Mx goes out (event OutRain). Burning cell: burn_s += dt; for each unburnt
  neighbour: along = cos(bearing − wind_to), progress += ROS·dt/dist; ≥ 1 → ignites at end of step (event Spread). Cell
  burns out when burn_s ≥ sqrt(area)/ROS(along=1) + residence (event BurntOut). Sources: not can_burn → out; fuel −=
  burn·dt; ≤ 0 → out (SourceOut). Cell power = load·area·NCV_dry(M)/max(duration, 1 s). extinguish(cell|source).
- fire_fuel: EMC (Simard 1968, NFDRS INT-169; T °F, H %): H < 10: 0.03229 + 0.281073H − 0.000578HT; H < 50:
  2.22749 + 0.160107H − 0.01478T; else 21.0606 + 0.005565H² − 0.00035HT − 0.483199H; fine moisture = 35 % if raining/
  snowing outdoors. Ignition time under flame contact 50 kW/m² (Babrauskas 2003): thin t = (ρδ c ΔT + ρδ w q_w)/q″;
  thick (Quintiere 2006 ch.7, wood Tig 384 °C, kρc 0.25) t = π/4·kρc(ΔT/q″)²·(1 + E_add/(c0 ΔT)) with Wood Handbook
  ch.4 wet heat capacity (c_p0 = 0.1031 + 0.003867T kJ/kgK, A_c = x(−0.06191 + 2.36e−4T − 1.33e−4x), FSP 30 %).
  sustains(material, O2 %) iff burns and O2 ≥ LOI (cotton 18.4, viscose 18.9, wool 25.2 — Horrocks & Price 2001);
  O2 % = 100·o2_bar/pressure_bar of the planet. Garment burn time = 0.288·stature/(0.127/3.5) s (16 CFR 1610 class 1);
  power = mass·heat/time.
- fire_kindle: methods available: Flame (if flame near), Flint (if flint_steel held), Friction (always if fire possible).
  Non-flame needs a d100 craft skill check (roll ≤ skill); tinder = grass model, P from ignition_probability(tool).
- fire_hearths.derive(role, tech, cook, cold, dark, awake, fire_ok): Camp role (outdoor in transit) → campfire lit if
  dark|cold|cook; kitchen / room_hearth → hearth (kind by era) lit if cook|cold (cold = outdoor < 15.5 °C); light source
  when dark (sun < −6°) and awake: oil lamp ≤ iron, candle ≤ early_modern, kerosene (oil_lamp kind) industrial, none modern.
  Hearth at relative (0, 0.5) of the arena, light at (0.5, 0.5).
- Compartment fire (EN 1991-1-2 annex E, tables E.4/E.5): uses (fire-load J/m², t_α s, RHR_f W/m²): dwelling (780e6,
  300, 250e3), hospital (230e6, 300, 250e3), hotel (310e6, 300, 250e3), library (1500e6, 150, 500e3), office (420e6,
  300, 250e3), school (285e6, 300, 250e3), shop (600e6, 150, 250e3), theatre (300e6, 150, 500e3), transport (100e6,
  600, 250e3). PlaceKind → use: room/hall dwelling, stairs/station transport, shop/market shop, clinic hospital, work
  office; others not combustible rooms. E_total = 0.8·load·area. Growth Q = 1e6 (t/t_α)² until Q_max = RHR_f·A (phase
  Full, "flashover"); Full until 70 % energy released → Decay: Q = Q_max·(E_total − E_rel)/(0.3 E_total); Out when all
  released. Spread to a neighbour (unlit/out with energy left) through opening/stairs/open door when source is Full or
  Decay; through a closed door after the source has been Full for DOOR_BURN_S = 0.040 m/(0.65 mm/min) = 3692 s
  (DIN 18101 40 mm leaf, EN 1995-1-2 β0). Smoke per open-connected group (union–find over openings, stairs, open doors).
  Water cooling P = m(4186(100 − T_w) + 2.257e6)/s; extinguish if cooling ≥ Q or covered area ≥ Q/RHR_f.
  ceiling for fire rooms = (2.5/1.71)·stature.

### 3.18 Items (\`items.py\`, \`items_phys.py\`)

- Mass table (kg): food set 1.5, portion 0.4, soap 0.1, water (L) 1.0, coin 0.007, purse 0.1, key 0.02, note 0.002,
  letter 0.01, document 0.01, book 0.5, sign 5.0, knife 0.15, flask 1.0, pot 0.8, blanket 1.5, bag 0.5, sack 0.3,
  phone 0.2, mug 0.3. Sizes accordingly. Capacity (L): flask 0.75, pot 1.5, mug 0.3, bucket 10, kettle 1.5, crock 2.0.
- Visibility by size (min lux): huge 0.001, large 0.01, medium 0.1, small 1.0, tiny 10.
- visible_items(place, lux, people): items lying in the place (not hidden) + items on people present except in bags or
  hidden, filtered by lux ≥ threshold(size).
- item_act verbs: take/pick_up (from place = where; hold check; target "own" claims ownership → effects −1/+1),
  put/throw (from hand to place, optional position), give (hand → other's hand, ownership transfers if giver owned it),
  hide (in hand/bag/place → hidden in place or bag), wear/take_off (kinds clothing, armor, shield, float, container),
  stow (hand → belt/sheath/bag/back; bag rejects large/huge), draw (stowed → hand), search (place or person: hidden or
  bagged items become visible; which ones are found is decided by an external stealth-vs-attention contest).
  Hold check: hands_used + max(1, grips of the thing) ≤ usable hands (HoldLimits.hands), then
  can_hold(kg, held_kg, hands_used) and load_ok(total_kg) of the body's HoldLimits (DECISIONS 62), which HoldCtx
  carries as data beside the actor's place. can_hold: a free usable hand, kg ≤ force of one hand · free hands
  [unverified], held_kg + kg ≤ carry limit. load_ok: total_kg ≤ carry limit. hands_used is what is held before the act,
  without the thing itself. The grips are not added to the argument of can_hold (as s13 6.3.1 does with total grips − 1),
  because can_hold also takes the mass limit from the free hands and a thing of two grips is borne by both. The carry limit
  is that of s06 3.5 and 3.7; for a body it replaces the mass limit of s03 3.34, and gravity is not counted yet (DECISIONS 62).
  cost_key ("take", "draw:sheath", "stow:bag", "hide:place", "search:person", …) → seconds from the one table,
  we_body::timing::item_seconds, for the actor's body (fine hands): take/pick_up, give and draw:* are the body actions of s06 3.23, stow = 1.5 · draw [unverified]; put 1, hide:place 4,
  hide:bag 2, search:place 60, search:person 20 s (the exchange classes of s13 6.2, 6.3.6); throw 1, wear 20, take_off 15 s
  (the act primitives throw, wear and doff of s11 3.1, estimates there [unverified]). Unknown key → None.
- carried_kg = Σ mass + soak if wet. hands_used = Σ grips in hand.
- items_phys: c_water 4186, c_ice 2100, L_f 334 000 J/kg (CRC); reheat target 74 °C (USDA FSIS); food c = (3.35·0.75 +
  0.84) kJ/kgK (Siebel, ASHRAE); stone (790, 2700), iron (450, 7870); pot bottom = cylinder with h = d:
  d = (4V/π)^(1/3), A = πd²/4; lump as sphere; heat_need = m c ΔT; melt = m(c_ice·(−T0) + L_f); absorbed = min(q·A,
  P); rain into vessel = mm/h/3600·s·A kg; solar on cloth = 1361·0.7^(AM^0.678)·(1 − 0.75N^3.4)·0.7 (Meinel & Meinel
  1976; Kasten & Czeplak 1980), AM = 1/sin(elev); cloth area = kg/0.25; snow melt on clothing = skin_c/(0.155·max(0.1,
  clo))·A·s/L_f.

### 3.19 Materials table and construction choice (\`materials.py\`, \`built*.py\`)

**materials.json** — schema {material_key: {property: {"v": number | [lo, hi] | null, "src": string}}}; keys match
\`[a-z][a-z0-9_]*\`; every non-null v must carry a source mark ([P], [S]/[В], [OCR], [P-HTML], [calc]); duplicate keys are
errors. 87 materials (25 wood species rows wood_* — corrected per DECISIONS 16; wood, log, earth/clay/adobe/cob/rammed_earth, turf, thatch_*, straw*,
reed, stone/granite/limestone/sandstone, brick, concrete(_rc), mineral_wool, steel/iron/bloomery_iron/copper/bronze/tin/
lead, ceramic, flint, bone, horn, fibres and textiles, leather, rope, wax, resin, glue, dye, salt, ash, water, soap, paper,
...). Properties: G, rho, lam, mor, moe, shear, tens, tens_perp, comp, comp_perp, char, char_ec5, hardwood, k_ic, t_ig_c,
krc, refl, lam_meas, comp_cyl, comp_tn996, comp_wet_share, comp_masonry, wet_share, yield, rho_stem, areal_kg_m2, c_p,
heat, loi; for the contact laws (DECISIONS 70) rho_solid (kg/m3), e_pa, tens_split, hard_pa (Pa), grain_m (m), flake_force
(multiple of the force on soda-lime glass), cut_j_m2 (J/m2), e_pa_wet (Pa): keys of their own, so the empty rho, lam, comp and refl
cells stay empty. **Embed at build time** (\`include_str!\` + serde, validated in a build script); keep the src strings.
trees.json — {plots: {name: {biome, n1, n60, d50_cm, biomass_t_ha, src}}, zones: {name: {n1, src}}, src} (Lutz 2018);
service_life.json — {table_3_2: {class: {sheltered|above|ground: {v: [lo, hi|null], src}}}, species_class: {}}
(FWPA TDG 05, AS 5604: e.g. class 1 sheltered 50+, above 40+, ground 25+ years). Embed both.

Formulas (all exact): wood_rho = 1000 G (1 + x/100); wood_lam = G(0.1941 + 0.004064x) + 0.01864 (WH4 eq. 4-17; valid G >
0.3, x < 25); wood_reg(key, G, hardwood, wet) = a·G^b (WH5 table 5-11a, columns (soft,wet),(hard,wet),(soft,dry),(hard,
dry)): mor (109700,1.02),(118800,1.16),(168700,1.00),(171200,1.13) kPa; moe (16100,.76),(13900,.72),(20300,.83),(16500,.70)
MPa; work (148,1.22),(229,1.52),(173,1.31),(219,1.54) kJ/m³; comp (49600,.94),(49000,1.11),(93200,.96),(75900,.89) kPa;
comp_perp (8700,1.52),(18400,2.48),(16400,1.56),(21500,2.08); shear (10900,.73),(17800,1.24),(16500,.84),(21900,1.13);
tens_perp (3900,.80),(10400,1.37),(6000,1.11),(10100,1.30) kPa; hardness (6320,1.43),(17620,2.39),(8620,1.52),
(15880,2.15) N. char rate: board (≤ 20 mm) 0.9 mm/min, thicker 0.65 mm/min. mass law R = max(0, 20 log10(m″f) − 48).
leak_drop = 10 log10(1 + (0.00229/5.08)(L/S)·10^(STC/10)) (NBS BSS 77 eq.23). composite R = −10 log10(Σ S·10^(−R/10)/ΣS).
Measured doors (BSS 77): hollow wood 6.1 kg/m² STC 21 sealed / 20 closed; solid wood 19 kg/m² 30/27; solid + aluminium
skin 42/34. Fastener withdrawal p = k G^n D L (mm): nail 54.12 G^2.5 (ring-shank 77.57 G²), spike 45.51 G², screw 108.25 G²;
lateral (0.38 mm slip) nail K·D^1.5, screw K·D² with K from WH8 table 8-4 (hardwood G .33–.47: 50.04/23.17, .48–.56:
69.50/31.99, .57–.74: 94.52/44.13; softwood .29–.42: 50.04/23.17, .43–.47: 62.55/29.79, .48–.52: 76.45/36.40); nail
limit 3.5p softwood / 7p hardwood. Nail sizes (L, D m): 6d (.0508,.00287), 8d (.0635,.00333), 10d (.0762,.00376),
12d (.0826,.00376), 16d (.0889,.00411), 20d (.1016,.00488), 30d (.1143,.00526). Peg (TFEC 1-07): F_vp = 9.41e6
Gp^0.926 Gt^0.778 Pa (Gp ≥ 0.57 and ≥ Gt, D 19–32 mm); double shear Z ∈ [D²F/2, πD²F/2]; joint stiffness 19.3e6 Gt N/m.
Bar: bend F = 2·MOR·b·h²/(3L); shear F = 4τbh/3; deflection FL³/(48EI); stems ≥ d per ha N = n1·d^(−ln(n1/n60)/ln 60).

**Construction choice built.choose(kind ∈ {door, door_in, window}, facts)** — residents design a door leaf / shutter:
1. Size: width = max shoulder width of residents, height = max stature (no clearance); push = max hand force of any
   resident (body hold.max_force_n); log mass M = Σ carry limits of adults; hang limit = max_force/g of strongest adult.
2. Raw wood species present; per species need mor, G, rho; log diameter D = sqrt(4M/(πρL)).
3. Ways: Split (needs chop tool ≥ hardness): 2^k sectors starting at k = ceil(log2 2π) = 3, t = πD/2^k, b = D/2; Hew (plane
   class tool): t = b = D/√2; Saw (saw tool + metal tech): t = D/n, b = sqrt(D² − t²), n ≥ 2. Divide until the board fails
   bend vs push (stop), skip if leaf heavier than hang limit.
4. Fasteners: nails (metal tech + hammer; L in (t, 2t]; n = ceil(push / withdrawal(G_low, D, L − t))), pegs (drill class
   tool; local species with G ≥ 0.57; n = ceil(push / Z_low), L = 2t).
5. Quantities per variant (intervals at 3 comparability levels: same species & way / same species / different species):
   wood_kg, split_m2, saw_m2, hew_m2, nail_n, nail_m3, peg_n, peg_m3, leaf_kg (less better); heat_w = A·ΔT/(Rsi + t/λ + Rse)
   with ΔT = 15.5 − t_cold (door_in unknown); leaf_n (bend force), fastener_n, life_y (more better). Split boards are wedges:
   mass ×[0.5,1], bend ×[0.25,1].
6. Pareto front: a variant is dropped if another is not worse on all compared quantities (its hi ≤ other's lo) and strictly
   better on one. Quantities unknown for any variant are not compared. One left → chosen; several → tie (no spec).
7. Hours (person-hours per world year) = known work hours / life_hi: fell (Putz, Fletcher & Magee 2023 regression
   ln N = 2.77 + 0.12·dbh_cm + 2.09·stone − 1.29·tensioned + 0.13·male − 0.10·experience − 0.06·stone·tensioned, blows
   × 1.7 s, valid dbh 3.5–5.6 cm, plus W′-balance rests at 8 MET), dig 5 h/2.6 m³ (Erasmus 1965), lift ≤ 0.342·5 h/m³,
   haul (round trips with 15/22/40 kg baskets), stone quarry/hew/dress (Pegoretti 1863 via Pakkanen 2023, iron tools only);
   saw/split/hew/chop_firewood unknown. Life: service_life table by position (door/window above ground, door_in sheltered)
   converted to world years ·(86400/365.25… DAY_S/DAY_YEARS)/year_s; otherwise resident horizon = lifespan − age.
   The Python \`built\` family is an elaborate "honest gaps" machine; **for the Rust engine keep the physical core (sizes,
   bend, fasteners, heat, Pareto) and replace the gap bookkeeping with Known<T>.**


---------------------------------------------------------------------------------------------------------------------

## 4. Public API and events

All functions are pure over explicit state plus \`&mut\` for mutation; no global state. Rust module layout proposal:
\`space::{graph, layout, build, stock, doors, route, whereabouts, public, transport, residents, arena, formation,
pursuit, crowd, zones, view, env, daylight, snow, water_temp, fire, items, materials, built}\`.

\`\`\`rust
// --- settlement graph
pub fn build_places(seed: u64, hh: &Household, st: &SettlementInfo, ground: Option<&Grid41>, jobs: &[WorkplaceRef],
                    tech: Option<TechEra>, build: &Build, cfg: &SpaceConfig) -> PlaceGraph;
pub fn add_dwelling(g: &mut PlaceGraph, addr: &Address, class: HousingClass, holders: &[PersonId], build: &Build) -> SpaceResult<PlaceId>;
pub fn add_wild_places(g: &mut PlaceGraph, biome: Biome, cover: f64, front: &PlaceId);
impl PlaceGraph {
    pub fn place(&self, id: &PlaceId) -> Option<&Place>; pub fn door(&self, id: &DoorId) -> Option<&Door>;
    pub fn neighbors(&self, id: &PlaceId) -> Vec<PlaceId>;            // sorted
    pub fn link_between(&self, a: &PlaceId, b: &PlaceId) -> Option<&Link>;
    pub fn path(&self, a: &PlaceId, b: &PlaceId, windows: bool) -> Vec<LinkId>;
    pub fn place_of_address(&self, addr: &Address) -> Option<PlaceId>;
    pub fn places_of_kind(&self, k: PlaceKind) -> Vec<PlaceId>;
    pub fn set_door_state(&mut self, d: &DoorId, s: DoorState);      // Python with_door
}
pub fn build_dwelling(class: HousingClass, tech: TechEra, climate: &Climate, residents: u32, people: Option<u32>, stature_m: f64) -> Build;
pub fn household_stock(build: &Build, tech: TechEra, residents: u32, t_out_c: f64, owner: &PersonId) -> Vec<ItemSpec>;
pub fn firewood_kg_day(build: &Build, t_out_c: f64, residents: u32, hearth: HearthKind, air_ratio: f64) -> f64;

// --- doors
pub fn door_act(g: &mut PlaceGraph, d: &DoorId, verb: DoorVerb, actor: &DoorActor) -> DoorOutcome;
pub struct DoorActor<'a> { keys: &'a [ItemId], force_n: Option<f64>, inside: bool, body: Option<&'a BodyView> }
pub struct DoorOutcome { ok: bool, reason: Option<DoorFail>, state: DoorState, sound: Option<DoorSound>, cost_s: Known<f64>, gaps: Vec<GapId> }
pub fn door_strength_n(d: &Door, g_wood: Option<f64>) -> Known<f64>;
pub fn sound_loss_db(link: &Link, door: Option<&Door>, build: &Build) -> (f64, Option<GapId>);
pub fn wall_loss_db(build: &Build, seed: u64) -> (f64, Option<GapId>);

// --- routing / travel
pub fn route(g: &PlaceGraph, a: &PlaceId, b: &PlaceId, windows: bool) -> Route;
pub fn route_minutes(g: &PlaceGraph, r: &Route, speed: &dyn SpeedFn, env: &dyn Fn(&PlaceId) -> EnvPoint, body: Option<&BodyView>) -> TravelTime;
pub fn road_route(roads: &[Road], a: SettlementId, b: SettlementId, mode: TransportMode) -> Option<RoadRoute>;
pub fn trip_between(roads: &[Road], a, b, mode, speed: &dyn SpeedFn, day_min: u32, now: WorldMinute) -> Trip; // minutes, days, share, gaps
pub fn leave_cost(...) -> LeaveCost; pub fn scene_length_hint(...) -> Option<u32>; pub fn known_targets(g, known, here) -> Vec<(PlaceId, PlaceKind)>;

// --- whereabouts
impl WhereaboutsRegistry {
    pub fn place(&mut self, p: PersonId, at: PlaceId, pos: Option<(f64,f64)>, t: WorldMinute) -> Result<(), SpaceError>;
    pub fn start_move(&mut self, p: &PersonId, to: PlaceId, now: WorldMinute, minutes: f64, mode: TransportMode) -> Result<Transit, SpaceError>;
    pub fn settle(&mut self, now: WorldMinute) -> Vec<MoveEvent>;    // arrivals in (arrive, person) order
    pub fn who_at(&self, place: &PlaceId) -> Vec<PersonId>; pub fn where_is(&self, p: &PersonId) -> Option<&Whereabout>;
    pub fn free_at(&self, p: &PersonId, t: WorldMinute, plans: &Plans, place: Option<&PlaceId>) -> (bool, Option<NotFree>);
    pub fn events_since(&self, t: WorldMinute, place: Option<&PlaceId>) -> Vec<&MoveEvent>;
    pub fn relocate(..); pub fn rehome(..); pub fn depart(..); pub fn spot_at(&self, p, t) -> Option<Spot>; pub fn prune_before(..); // [NEW] 3.6
}
// --- public places & transport
pub fn hours_of(kind: PlaceKind, day_min: u32, cfg: &SpaceConfig) -> Option<(u32, u32)>;
pub fn open_at(place: &Place, t: WorldMinute, cal: &Calendar, cfg) -> bool; pub fn place_ok(verb: ActionVerb, place: &Place, g: &PlaceGraph, t: Option<WorldMinute>) -> bool;
pub fn modes_at(tech: TechMask, st: &SettlementInfo) -> Vec<TransportMode>;
pub fn cart_speed_ms(mass_total_kg, beast_kg, mu_r, slope_rad, step_ms) -> Option<f64>;
pub fn bike_speed_ms(power_w, rider_kg, rho, slope_rad) -> f64;
pub fn wait_minutes(mode, now, day_min, cfg) -> u32; pub fn ride(...) -> Ride;

// --- arena
impl Arena { pub fn place_actor(&mut self, id, pos); pub fn remove_actor; pub fn set_pose; pub fn face(&mut self, id, toward: Target);
    pub fn put_item; pub fn take_item; }
pub fn rel_angle(a: &Arena, obs: &PersonId, tgt: &PersonId) -> Sector; // Front | FlankL | FlankR | Rear
pub fn in_view, in_reach, nearest, occupied, line_clear, within, threat_center;
pub fn move_actor(a: &mut Arena, id: &PersonId, max_m: f64, goal: MoveGoal, keep_facing: bool) -> MoveResult; // dist_m actually moved
pub fn build_formation(...) -> Formation; impl Formation { neighbors, flank_of, remove, gaps, fill_candidates, fill_gap, push_chain }
pub fn attackers_on(a: &Arena, target, enemies, reaches, heights, weapons) -> Vec<PersonId>;
pub fn form_sides(a: &mut Arena, sides: &BTreeMap<PersonId, SideId>, bodies, weapons) -> BTreeMap<SideId, Formation>;
pub fn maintain(f: &mut Formation, a: &mut Arena, out: &[PersonId], capable: &dyn Fn(&PersonId)->bool) -> Vec<FormationEvent>;
pub fn formation_threats(a: &Arena, forms, sides, reaches) -> Vec<ThreatEvent>;
pub fn flee_route(...) -> FleeTarget; pub fn chase_step(a: &mut Arena, fugitive, pursuers, dt_s, speed_of, target) -> ChaseResult;
pub fn escaped, back_exposed, disengage_exposed;
pub fn crowd_level(rho) -> CrowdLevel; flow_speed; flow_rate; crush_force; ventilation_share;
pub fn crush_events(rho, seconds, depth_m, rng: &mut RngStream) -> Vec<CrowdEvent>; local_density; flight_neighbors;
pub fn zone_holders, taken_by, contested, wading_factor, crossing_time_s;
pub fn place_view(place, arena, observer, percepts, items, doors, env) -> PlaceView; pub fn spot_of(a, xy) -> Spot;
// --- environment & fire
pub fn env_of(place: &Place, t: WorldMinute, ctx: &EnvCtx) -> EnvPoint; pub fn water_at; pub fn ground_at; pub fn river_profile;
pub fn daylight_factor(floor_m2, ceiling_m, window_m2, cover, wall: WallMat) -> f64;
pub struct SnowState; impl SnowState { pub fn step_hour(&mut self, w: &WeatherHour, sun: &SunHour) -> f64 /*melt mm*/ }
pub struct WaterTempState; impl WaterTempState { pub fn step_hour(&mut self, w: &WeatherHour, sun: &SunHour, depth_m: f64) }
impl WildFire { pub fn add_cell; pub fn link; pub fn add_source; pub fn ignite(&mut self, cell, tool, env, rng) -> bool;
                pub fn step(&mut self, dt_s, env) -> Vec<FireEvent>; pub fn extinguish; pub fn effects_at(xy) -> Vec<HeatSourceAt> }
impl BuildingFire { pub fn ignite(room); pub fn step(dt_s) -> Vec<FireEvent>; pub fn apply_water(room, kg, water_c, seconds) -> bool }
pub fn radiant_flux_kw_m2, pain_seconds, burn_dose, burn_degree, aba_severity, smoke_at, mean_smoke_on_ray;
// --- items
impl ItemRegistry { pub fn create; pub fn act(&mut self, verb: ItemVerb, actor, target, ctx: &HoldCtx) -> ItemOutcome;
                    pub fn visible_items(place, lux, people) -> Vec<ItemId>; pub fn carried_kg(p); pub fn hands_used(p) }
// --- construction
pub fn choose_leaf(kind: LeafKind, facts: &BuiltFacts, mats: &Materials) -> BuiltResult;
\`\`\`

**Controller actions exposed through the API** (the external controller or NPC AI picks one; the engine validates):
GoTo(place) [route + start_move], Door(verb, door), Item(verb, item, target), Step(goal) in arena, Face(target),
Posture(p), Flee, Chase(target), FormUp(side), FillGap, Ride(mode, to), Kindle(method, target), Extinguish(target),
Search(target). Each returns Ok(cost_s / minutes) or a typed failure reason (no LLM text).

**Events** (appended to the world ledger, each with world minute and, inside scenes, second offset):

| Event | Payload | Emitter |
|---|---|---|
| Placed / Left / Arrived | person, place, to | whereabouts |
| DoorChanged | door, from, to, actor, verb | door_act |
| DoorSound | door, kind (Knock, Slam, Ring, Break), level_db: Known | door_act |
| DoorBroken | door, force_n, strength_n | door_act |
| ItemMoved / OwnerChanged / ItemFound | item, from, to, actor | items |
| RankLeft / GapFilled | side, rank, file, person (filler) | scene_formation.maintain |
| EnemyOutnumber / EnemyFlank / EnemyRear | person, enemies, own | scene_formation.threats → morale |
| Caught / Exited / Escaped | fugitive, pursuer / exit / place | pursuit |
| ChestCompression / KnockedDown | person, force_n, ventilation, at_s | crowd |
| ZoneTaken / ZoneContested | zone, side | objective |
| FireSpread / FireBurntOut / FireOutRain / SourceOut / Extinguished | cell/source | fire |
| RoomFull (flashover) / RoomDecay / RoomOut / RoomSpread | room, via | building fire |
| Ignited / KindleFailed | target, method, roll, p | fire_kindle |

---------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

| Need | Provider (spec) | Used for |
|---|---|---|
| Body anthropometry, stature per person | body (s0x body) | radius, chest depth, ceiling, wade levels, frontage |
| Locomotion speeds (walk/run/swim, vertical), required friction | body.locomotion | route minutes, pursuit, ground slip |
| Motion timing (MTM-1) door_seconds, item cost_key | body.timing | door and item action cost |
| Hand strength max_force_n, carry limit, load_ok/can_hold | body.hold / carry | door break, built sizes, item take |
| Burn TDU thresholds, BSA | body.injury | fire burns |
| Weather hourly (T, wind, dir, rain, snow, vapour, pressure, cloud, fog, gust) | physics/weather | env, snow, water temp, fire |
| Sun elevation, outdoor lux, is_day, shortwave on ground | physics/sky_light | light, snow, water temp |
| Dew point, saturation vapour | physics/psychro | water temp, snow |
| Channel discharge/geometry (Andreadis 2013), cell hydrology, biome, canopy cover | planet / hydrology | river profile, wild places |
| Scene terrain grid 41×41 (CELL_M 10) | scene terrain (world gen) | place graph, fronts, field/water |
| Tech era / knowledge tree mask, TECHS output, polity species lifespan | society | building, transport, stock |
| Jobs per settlement, pick(seed, id, relation), money.share | society / economy | public places, residents, fares |
| Calendar (day length, week, weekday) | time base | hours, schedules |
| Percepts, SIGHT_LEVELS, smoke extinction σ | perception | place_view, smoke visibility |
| Weapon reach / kind table | combat | reach, frontage |
| Gear catalogue (torch, firewood stack, flint) | gear | fire sources, kindle |

**Time base**: world clock in integer minutes (MIN_STEP_MIN = 1); scenes run in seconds (f64) inside a minute
window; weather/snow/water-temp hourly; fire steps in seconds. Day length is a world parameter (default 1440 min).

**RNG**: Python mostly avoids randomness (stable hashes). Uses: crowd knock-down instant (\`rng.uniform\`), fire
ignition roll (\`rng.roll(key, 10000)\`), kindle skill d100, door insulation spare value (hash). Rust: one counter-based
stream per (world_seed, subsystem="space", purpose, entity ids, tick) [NEW], e.g. Philox/ChaCha keyed by stable_hash;
never a shared sequential RNG so results don't depend on iteration order.

**IDs**: stable symbolic ids built from seed-hash and address; never randomly generated; item ids monotonic counter.

**Ledger**: all events in §4 go to the world event ledger in (minute, seq) order; whereabouts keeps its own index.

---------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases (from \`sim/space/tests\`, 601 tests)

Invariants:
- I1 Link never self-loop; every link endpoint exists; every door id on a link exists in doors.
- I2 Place graph from same inputs is byte-identical (determinism); order of places/links stable.
- I3 Window links are never used in routing unless asked; window links have length 0.
- I4 A person in transit is in no place (who_at excludes); start_move to the current place is an error; durations ≥ 1 min.
- I5 Arrivals settle in (arrive, person) order and are stamped with the arrival minute.
- I6 Arena actors unique, sorted by id; moves never leave bounds, never end inside an obstacle grown by body radius,
  never end overlapping another body (< 2 radius).
- I7 angle_diff ∈ (−180, 180]; bearings ∈ [0, 360).
- I8 Formation slots unique per member; files ≤ n; last rank centre-out.
- I9 Fire: cell state monotone Unburnt → Burning → Burnt; progress ∈ [0, 1]; building fire energy released ≤ E_total.
- I10 Water temp integration in chunks equals whole-series integration (bit-for-bit within 1e-9).
- I11 materials table: every number has a source mark; keys snake_case; no duplicates.

Test cases to port (values exact unless noted):
- places: shop added for village and not for hamlet/wild; station named "stop" with bus only, "station" with train; pier
  only with water + boat/ferry; capacity_of(10) = 20, capacity_of(0.3) = 1; mean_city_trip_m(20000) ≈ 2312.97;
  settlement_area_km2(10) = 0.1681; flat graph contains hall, kitchen, room0, bld.stairs, street.home; flat on 3rd floor
  (flat 9, 4 per floor) → hall–stairs length = 2·floor_m; same-building add_dwelling shares stairs and adds no second
  stairs–street link; path excludes window link; path(a,a) = [].
- layout_build: modern flat 1 resident → room 26.0, kitchen 10.0, hall 4.0, stairs 7.39, floor_m 2.72, U ≈ 0.33;
  stairs_m2(3.0) = 8.0; area_per_person: medieval 8, modern 40; unglazed cold room window = 0.08·floor·U/SHUTTER_U.
- layout_stock: medieval stock has flint_steel; industrial has matches; piped water → kettle; jars count ceil(15n/20).
- doors: strength(G 0.45, 2 × 4.17 mm × 19 mm) = 3473.3 N ±0.1; lock from outside without key → no_key; inside
  needs no key; break with force below strength → held, cost 3.0 s; glass 4 mm window → 27 dB; modern dwelling door 30 dB.
- travel: route over 2 links of 50 m at 1.25 m/s → 1.333 min; closed door adds 1.298 s; locked by key 3.417+1.298 s;
  trip exactly 2·per_day → 1 night, minutes = day + per_day, days 2; share walk = 1/3, cart = 1.
- whereabouts: start at 10 for 0.5 → arrive 11; double start → error; events sequence placed/left/arrived.
- public: hours(shop) (480,1260); hours(work) (420,1020); weekday 5 closed for work.
- transport: bike(150 W, 70 kg, 1.2, 0) = 9.106 m/s ±1e-3; cart over-limit → None; wait: (iv 15, first 360) 300→60, 361→14.
- positions: bearing (0,0)→(1,0) = 90; rel_angle front/flank/rear boundaries at 60/120; in_reach(1.5 m, 2.5) true, (0.7) false;
  wall stop at 4 − 0.2214; contact stop 0.4429 ±1e-3; lying body does not block line_clear.
- formation: sword frontage ≈ 1.84; spear ≈ 0.44; 5 members in width for 3 files → ranks [3, 2] with rank-1 centred;
  12 ring attackers (see §3.11).
- pursuit: catch_m = 0.824; fugitive with faster speed escapes through an open exit (exited, to_place set); slower caught.
- crowd: level(0.4) free, (4) dense, (5.5) danger, (6) crush; flow_speed(5.4) = 0; crush_force(2,10) = 0; (7,6) > 1000 N.
- objective: §3.14 tests; taken_by attacker when both present beyond and attacker inside.
- environment: wade levels by fractions; river depth at centre = 1.5 D; footing ice when wet and < 0 °C.
- daylight typical() ≈ 0.01369; snow: fresh snow albedo 0.8; melt never exceeds swe; water temp invalid before 3τ.
- fire: grass ROS at reference = 0.4359 m/s; η_M(Mx) = 0; ignition P(T 20, M 8) in (0,1); candle 76.65 W; door burn 3692 s.
- materials: mass_law(19 kg/m² door) ≈ 31.5 dB (calc), nail withdrawal formula, peg TFEC example.

---------------------------------------------------------------------------------------------------------------------

## 7. Known bugs, failing tests, and how Rust resolves them

Test run (unittest with a networkx shim): **601 tests, 13 failures, 38 errors — all in the built family**:
- test_built (36): tests reference removed private helpers \`_pick\`, \`_measure\`, \`_fuel_hours\`, \`_add\`,
  \`_measure_window\`, \`_panel\` → stale after refactor. Rust: rewrite tests against the public choose_leaf API.
- test_built_hours (6): expects unmapped works to be skipped, code still calls them. Rust: unmapped work → Unknown hours,
  never invoked.
- test_built_off (5): spec None unexpectedly (choice ends in a tie or a gap). Rust: deterministic tie-break [NEW] (lowest
  wood_kg hi, then key) so a spec always exists when any variant exists.
- test_built_variants (4): variants gained a geom key; window works now sized; float literal check; logs counted 1 vs 2.
  Rust: define the variant schema explicitly and test on it.

Other defects found by reading:
1. **Unknown link length = weight 0** in shortest path → unknown links (new buildings' street link, water link without
   grid) become free shortcuts. Rust: unknown length → mean_city_trip_m for street links, cell-size estimate otherwise,
   flagged Known::Range; never 0.
2. Dijkstra tie-breaking depends on networkx internals → define (weight, hops, lexicographic).
3. Stair climb uses the floor index from flats_per_floor which is an unset owner value → None everywhere in practice;
   Rust gets a config default.
4. Building ordering by hash of the front makes the household dwelling the most central building rather than a random one.
   Acceptable; keep deterministic but documented.
5. Russian keyword parsing for housing class, workplace kind, and address strings is brittle (a workplace named
   "cafe-shop" matches the first table row). Rust: typed enums from generation, no parsing.
6. \`near_m\` defined but unused; place_view uses HALL_SOCIAL for near/far (fine—drop near_m or use it for "beside").
7. view: daylight words compared as Russian strings → enum.
8. door sound levels always None → door knocks are inaudible to the engine; see §8.
9. scene_formation.maintain teleports the gap filler to its slot (no movement time). Rust: emit a move goal; the filler walks.
10. Snow on ground recomputed by replaying full history each query (O(history)). Rust: incremental per-cell state.
11. trip_between returns days = 0 for same-day trips but counts nights as days−1; keep but document; isclose tolerance
    (Python default rel 1e-9) must be reproduced.
12. crowd local_density counts the actor himself (+1) — intended; area_of clips obstacles but overlapping obstacles are
    double-subtracted. Rust: union area via rectangle sweep.
13. Item \`at\` encoded in strings → typed enum (removes parse errors).
14. Owner registry values are None → most capacities, schedules and speeds are unset in Python; Rust has explicit defaults
    (§2.10) and still carries Known<T> for truly unknown inputs.

---------------------------------------------------------------------------------------------------------------------

## 8. Improvements ([NEW])

- [NEW] **Hierarchical graph**: place graph nodes carry an optional Arena template so entering a place instantiates a scene
  arena deterministically (rooms: rectangle side sqrt(area) with exits at link positions; streets 10 m × 100 m; forest
  410 m with Poisson stems as obstacles using STEMS_PER_HA).
- [NEW] Door sound levels from a simple impact model: knock L ≈ 10 log10(E·η / (4π r² ·1e-12)) with E = 0.5 J per knock
  (to be calibrated), transmission by sound_loss_db; enables "neighbours hear the slam".
- [NEW] Sound propagation across the place graph: level drops by Σ sound_loss_db along links + 20 log10(distance), so
  perception can query audible events in neighbouring places.
- [NEW] Per-person workplace map instead of the single \`work.hero\`; any household can be the "focus" household; no hero.
- [NEW] Unknown-length estimates (see §7.1) and route ranges (Known::Range minutes).
- [NEW] Congestion: when a place's occupants exceed capacity, walking speed through it is scaled by Weidmann flow_speed(ρ).
- [NEW] Formation gap filling with walking time; morale events consumed by the morale subsystem.
- [NEW] Default hide_spots/cover per PlaceKind: room 2/0.2, hall 1/0.1, stairs 1/0.1, yard 4/0.3, street 10/0.1, shop
  4/0.2, cafe 6/0.3, market 30/0.4, station 10/0.2, pier 6/0.2, clinic 4/0.2, work 6/0.3, field from cover, water 0/0,
  forest per §3.1.9.
- [NEW] Building fire coupled with the place graph automatically (rooms → FireRoom, links → spread links, doors → open
  flag from DoorState), and wild fire cells derived from the 41×41 grid (OPEN → grass, forest → timber/litter).
- [NEW] Snow and water temperature kept as per-cell incremental state advanced by the world hourly tick.
- [NEW] Counter-based RNG per purpose (§5); replay of any scene from (seed, tick) only.
- [NEW] Spatial index (uniform grid of 1 m) for arena occupancy/line_clear/local_density when actors > 32.
- [NEW] Construction choice always yields a spec via deterministic tie-break; residents can later rebuild when a door breaks
  (event DoorBroken → repair job with labour hours from built_hours).
- [NEW] Serialization: PlaceGraph, Arena, registries derive serde; versioned world save.
- [NEW] Property tests: random grids → graph connected from street.home; all moves respect I6; fire energy conservation.
