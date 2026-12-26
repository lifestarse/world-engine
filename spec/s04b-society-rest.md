# s04b - Society, remaining parts: civilisation and tech tier (C), status/sides/law (D), muster/command/engagement (E), place service and genesis home (F)

Companion to `s04-society.md` (parts A, B, K). Reverse-engineered from the Python package `sim/society`
(read-only source: `/mnt/C/Users/user/claude translator tool/books/ryu-an/engine/sim/society`). Target: a pure,
deterministic Rust world engine (`we-society`). Everything prose-, LLM- or book-specific is dropped: Russian word keys
become enums or data-pack keys, the heroine's "first life" becomes a generic genesis household, name transliteration,
name cards and the names block are left to `we-names`.

## 0. Coverage and merge notes (READ FIRST)

| part | modules read in full | tests read |
|---|---|---|
| C. Knowledge tree, civilisation chronicle, tech tier | tree.py (338), chronicle.py (474), civ_link.py (140), civilization.py (re-export), hist_bridge.py call sites | test_service.py (tech_ladder, gifts, future gift) |
| D. Status, sides, law | status.py (171), sides.py (134), law.py (103), contracts/social.py | test_status, test_status_banner, test_sides, test_law |
| E. Muster, command, engagement, allocation, group address, scene society | muster.py (155), command.py (92), engagement.py (40), engagement_link.py (40), allocation.py (59), group_social.py (78), scene_social.py (104), groups.py (for names) | test_muster, test_command, test_scene_social |
| F. Society service (map assembly, place lookup, trip), genesis home | service.py (42), service_common.py (69), service_map.py (231), service_place.py (143), service_home.py (183), first_home.py (163) | test_service.py |

Not read here (still open from s04 section 0): tests/test_polity.py, tests/test_polity_fixes.py.

Merge into s04 when convenient: section 0 table rows C-F -> DONE (this file); s04 5.2 ("interface part A needs from
the pending part C") is superseded by C.5 below; s04 section 4 gets the APIs of 4b; ARCHITECTURE "Critic corrections" C2 is
implemented by C.5 (the interim rule becomes the permanent shape: `TechConfig::Fixed` / `Schedule` are kept as modes,
the chronicle is a third mode behind the same function).

Randomness: Python uses three hash schemes here: `sim.core.h64` (BLAKE2b-64 of the compact JSON key, `unit = h64/2^64`)
for civ, `polity_base._h` (SHA-256, first 6 bytes / 2^48) for body, home and place, and `muster._u` (SHA-256 of
`"type:value"` parts joined by 0x1F, first 8 bytes) for muster. The chronicle additionally runs one sequential
xorshift64* stream per epoch. Rust: every draw is a keyed draw of ARCHITECTURE 5.3 / C9
(`root.domain("civ.res").sub(parts).unit()` etc.); domain names are given in brackets below. Bit-equality with Python is a
non-goal (decision 1); every formula and constant below is exact.

---

## C. Knowledge tree, civilisation chronicle and tech tier ("civ")

Source: tree.py (tree, ladders, body limits, constants), chronicle.py (Chronicle, simulate, legacy, fade, queries),
civ_link.py (planet profile, epoch chaining, civ_state, tech_of_rung, civ_people, gifts). Crate: `we-society::civ`.

What it does: for one planet and one "mind epoch" (BIO_EPOCH = 2 000 000 years, from the life subsystem), it simulates the
civilisation as a single aggregate: population fill (share of planet carrying capacity), stability, inequality, trade,
resource stores, and a 81-bit mask of known discoveries, in coarse steps of 1000-2500 years. Outputs: population fill
s(t) and knowledge rung r(t) for any year; r maps to one of the seven polity tech tiers of s04 B.1.

### C.1 Data model

~~~rust
/// Ten tracks; a node's track is used only for per-track levels.
#[repr(u8)] enum Track { Food, Materials, Energy, Medicine, Comms, Transport, Arms, Governance, Knowledge, Compute }

/// Planet/body tags a node may require (bit i = TAGS[i]).
#[repr(u8)] enum Tag { Land, Water, Fire, Metal, Fuel, Rare, Farm, Bio, Fine, Grip, Cities, Launch, Air, Vents }
type TagMask = u16;

/// 81 nodes, dense index 0..81 in table order (C.1.1). Known knowledge = bit set.
#[repr(u8)] enum Node { Foraging = 0, /* ... */ ArtificialMind = 80 }
type KnowMask = u128;                       // Python int bitmask; 81 bits used

struct NodeDef { track: Track, tier: u8 /*complexity 0..12*/, req: &'static [KnowMask] /*all groups must hit*/, need: TagMask }
// REQ group = OR-mask: the group is satisfied when (mask & group) != 0.  cost(i) = 1 / (6000 * 1.48^tier)

/// Planet + body profile for one epoch (civ_link.profile).
struct CivProfile {
    tags: TagMask, ban: KnowMask,           // ban = nodes the bodies cannot build or maintain
    cap: u8,                                // machine ceiling of the most capable body (0..16)
    bio: u8,                                // living-tech ceiling (0 if no bio path)
    lead: SpeciesId, lead_water: bool,      // most abundant species and whether it lives in water
    metal: f64, fuel: f64, rare: f64, fertile: f64,   // 0..1 stores / soil
    growth: f64,                            // mean clamp(25/maturity_y, 0.3, 1.4)
    war: f64, plague: f64,                  // both 1.0 in civ_link (see bugs)
    gravity_g: f64, kinds: u32, life_y: f64 /*mean lifespan*/,
    drive: f64,                             // exp((u - 0.5) * 2.4), u = keyed [civ.drive](planet, epoch)
}

/// What survives into the next epoch (legacy()).
struct Heritage {
    ruins: f64,            // max per-track level ever reached (0..13)
    ever: KnowMask, last: KnowMask,
    langs: u32,            // 1 + falls + colonies that seceded
    diaspora: u32,         // colonies still alive at epoch end
    lead: SpeciesId, peak: u8,
    carry: bool,           // civilisation alive at the end of the epoch: it continues, not restarts
    pop: f64, stab: f64, ineq: f64, stores: (f64, f64, f64) /*metal, fuel, rare*/,
}

/// A transferred piece of knowledge ("gift": a person teaching a node).  Python string "year|node|strength".
struct Gift { year: f64 /*absolute*/, node: Node, strength: f64 /*0 < s <= 1*/ }
enum GiftStatus { Said, Absorbed, Lost, Forgotten }

enum CivEventKind {                         // Python Russian strings; MINOR = War, Epidemic, Climate, Discovery, Rediscovery
    SpeciesChange, Loss, MassExtinction, Discovery, Rediscovery, War, Epidemic, Climate, Fall, Extinction,
    Contact, Colony, ColonyLost, Secession, Empire, EmpireFell, GiftAbsorbed,
}
struct CivEvent { age: f64 /*years since epoch start*/, kind: CivEventKind, what: CivEventArg /*node list, colony key, count*/ }
// Rust: `arg: u64` = colony index for Colony / ColonyLost / Secession, planet id of the target for Contact, gift index for
// GiftAbsorbed. Extinction: cause code, 0 exhaustion (no shock before it), 1 war, 2 epidemic, 3 climate, 4 fall, 5 mass extinction.
// Loss: no cause code, 1 = faded after a species change, 0 = lost in a shock or in the mass extinction. 0 for every other kind

struct Colony { to: TargetKey, system: SystemKey, ly: f64, start: f64, end: f64, limit: f64,
                free: Option<f64> /*seceded at*/, kid: SpeciesId, r: f64, k: f64, natives: bool, speed: f64 }

/// One epoch of one planet.  Frames are step snapshots; queries never look past the asked age.
struct Chronicle {
    years: Vec<f64>, pops: Vec<f64>, masks: Vec<KnowMask>, stabs: Vec<f64>, trades: Vec<f64>, ineqs: Vec<f64>,
    held: Vec<u32>,                         // colonies held (not seceded, alive) at each frame
    events: Vec<CivEvent>,                  // sorted by age (stable)
    colonies: Vec<Colony>,
    first: BTreeMap<u8, f64>,               // rung -> first age it was reached (uncapped rung, see bugs)
    peak: u8, gifts: Vec<GiftTrace>, span: f64, ever: KnowMask, lead: SpeciesId,
    stuck: bool,                            // ships are impossible on this planet with these bodies
    falls: u32, losses: u32, empires: u32, encounters: u32, reach: u8 /*0 none, 1 own system, 2 other stars*/,
    heritage: Option<Heritage>, tags: TagMask, extinct: Option<f64>, stores: (f64, f64, f64),
}
~~~

#### C.1.1 Node table (embed; Python names are Russian, English identifiers below)

Requirements: comma = AND of groups, `A | B` = any of. Tags as in `Tag`. BASE (initial mask) = tier-0 nodes without
requirements: Foraging, StoneAndBone, Muscle, Language, Trails, Chiefs (none of them needs a tag).

| # | node | track | tier | requires (all groups; `A \| B` = any of) | planet/body tags |
|---|---|---|---|---|---|
| 0 | Foraging | Food | 0 | - | - |
| 1 | Farming | Food | 1 | Foraging | land farm |
| 2 | FishPens | Food | 1 | Foraging | water |
| 3 | FungusGardens | Food | 1 | Foraging | bio land |
| 4 | Irrigation | Food | 2 | Farming \| FungusGardens | land |
| 5 | Fertilizers | Food | 4 | Irrigation \| FishPens, Chemistry | - |
| 6 | Breeding | Food | 5 | Fertilizers, Science | - |
| 7 | FoodSynthesis | Food | 8 | Breeding, GeneMedicine | - |
| 8 | StoneAndBone | Materials | 0 | - | - |
| 9 | Firing | Materials | 1 | StoneAndBone | fire |
| 10 | Copper | Materials | 2 | Firing | fire metal |
| 11 | Bronze | Materials | 3 | Copper | fire metal |
| 12 | Iron | Materials | 4 | Bronze | fire metal |
| 13 | Steel | Materials | 6 | Iron, CoalAndSteam | fire metal |
| 14 | Alloys | Materials | 7 | Steel, Electricity | metal |
| 15 | Nanomaterials | Materials | 10 | Alloys \| LivingStructures, Microchips \| LivingComputers | - |
| 16 | GrownShell | Materials | 2 | StoneAndBone | bio |
| 17 | Biocomposites | Materials | 5 | GrownShell, Science | bio |
| 18 | LivingStructures | Materials | 8 | Biocomposites, GeneMedicine | bio |
| 19 | Muscle | Energy | 0 | - | - |
| 20 | Fire | Energy | 1 | Muscle | fire |
| 21 | CurrentsAndWind | Energy | 2 | Muscle | grip |
| 22 | CoalAndSteam | Energy | 5 | Fire, Iron | fuel |
| 23 | Electricity | Energy | 6 | CoalAndSteam \| Bioelectricity, Science | - |
| 24 | Bioelectricity | Energy | 4 | GrownShell, Counting | bio |
| 25 | Bioreactors | Energy | 7 | Bioelectricity, GeneMedicine | bio |
| 26 | Atom | Energy | 8 | Electricity, Physics | rare |
| 27 | Fusion | Energy | 10 | Atom \| Bioreactors, Physics, Alloys \| LivingStructures | - |
| 28 | Herbs | Medicine | 0 | Foraging | - |
| 29 | Hygiene | Medicine | 3 | Herbs, Writing | - |
| 30 | Vaccines | Medicine | 5 | Hygiene, Science | - |
| 31 | Antibiotics | Medicine | 6 | Vaccines, Chemistry | - |
| 32 | GeneMedicine | Medicine | 7 | Vaccines, Science | - |
| 33 | BodyImplants | Medicine | 9 | GeneMedicine, Microchips \| LivingComputers | - |
| 34 | BodyRemaking | Medicine | 11 | BodyImplants, ArtificialMind | - |
| 35 | Language | Comms | 0 | - | - |
| 36 | Writing | Comms | 2 | Language, Counting | - |
| 37 | Printing | Comms | 4 | Writing | fine |
| 38 | KnotArchives | Comms | 3 | Writing | bio |
| 39 | Telegraph | Comms | 6 | Electricity, Printing \| KnotArchives | - |
| 40 | Radio | Comms | 7 | Telegraph | - |
| 41 | Network | Comms | 9 | Radio, Microchips \| LivingComputers | - |
| 42 | Trails | Transport | 0 | - | - |
| 43 | Boats | Transport | 1 | Trails | grip |
| 44 | PackAnimalsAndWheel | Transport | 2 | Trails | land |
| 45 | Sail | Transport | 3 | Boats | air |
| 46 | LivingVessels | Transport | 4 | Boats \| Trails, GrownShell | bio |
| 47 | SteamEngines | Transport | 6 | CoalAndSteam | - |
| 48 | Motors | Transport | 7 | SteamEngines \| Bioreactors, Electricity | - |
| 49 | Aviation | Transport | 8 | Motors | air |
| 50 | Rockets | Transport | 9 | Motors, Alloys \| LivingStructures, Physics | launch |
| 51 | HeavyRockets | Transport | 10 | Motors, Fusion | - |
| 52 | InterplanetaryShips | Transport | 10 | Rockets \| HeavyRockets, Atom \| Bioreactors | - |
| 53 | Starships | Transport | 12 | InterplanetaryShips, Fusion, Nanomaterials | - |
| 54 | Spear | Arms | 0 | StoneAndBone | - |
| 55 | BowAndSling | Arms | 1 | Spear | grip |
| 56 | Armor | Arms | 3 | Bronze \| GrownShell | - |
| 57 | Fortresses | Arms | 4 | Armor, Laws | land |
| 58 | Gunpowder | Arms | 5 | Fire, Chemistry | fuel |
| 59 | MassArmies | Arms | 7 | Gunpowder \| Biocomposites, Motors \| LivingVessels | - |
| 60 | NuclearWeapons | Arms | 9 | Atom, Rockets \| Aviation | - |
| 61 | Chiefs | Governance | 0 | - | - |
| 62 | Laws | Governance | 2 | Chiefs, Writing | - |
| 63 | Cities | Governance | 3 | Laws, Farming \| FishPens \| FungusGardens | cities |
| 64 | Officials | Governance | 4 | Laws | - |
| 65 | Representation | Governance | 6 | Officials, Printing \| KnotArchives | - |
| 66 | PlanetaryGovernment | Governance | 9 | Representation, Network | - |
| 67 | InterstellarLaw | Governance | 12 | PlanetaryGovernment, InterplanetaryShips | - |
| 68 | Lore | Knowledge | 0 | Language | - |
| 69 | Counting | Knowledge | 1 | Lore | - |
| 70 | Observation | Knowledge | 2 | Counting | - |
| 71 | Science | Knowledge | 4 | Observation, Writing | - |
| 72 | Chemistry | Knowledge | 4 | Observation, Firing \| GrownShell | - |
| 73 | Physics | Knowledge | 6 | Science | - |
| 74 | Cosmology | Knowledge | 8 | Physics | - |
| 75 | CountingRods | Compute | 1 | Counting | grip |
| 76 | MechanicalCalculators | Compute | 5 | CountingRods, Iron | fine |
| 77 | ElectronicComputers | Compute | 7 | MechanicalCalculators, Electricity | - |
| 78 | Microchips | Compute | 9 | ElectronicComputers | rare |
| 79 | LivingComputers | Compute | 8 | Bioelectricity, GeneMedicine | bio |
| 80 | ArtificialMind | Compute | 11 | Microchips \| LivingComputers, Network | - |

#### C.1.2 Ladders, body limits, durability (embed)

Metal-path rungs RUNGS (rung, node): 1 Copper, 2 Bronze, 3 Iron, 4 Fortresses, 5 Gunpowder, 6 Sail, 7 CoalAndSteam,
8 Motors, 9 MassArmies, 10 Rockets, 10 HeavyRockets, 11 Network, 12 BodyImplants, 13 InterplanetaryShips, 14 Starships,
15 BodyRemaking; 16 = "limit of technique" (see ladder()).
Bio-path rungs BIO_RUNGS: 2 GrownShell, 5 Biocomposites, 7 Bioelectricity, 8 LivingStructures, 11 LivingComputers.

Body requirement per node (a node is banned when the requirement exceeds the body's ceiling):
* MACHINE (needs `cap >= r`): Copper 1, Bronze 2, Iron 3, Fortresses 4, Gunpowder 5, Sail 6, Steel 7, CoalAndSteam 7, SteamEngines 7, MechanicalCalculators 7, Alloys 8, Motors 8, Aviation 8, ElectronicComputers 9, Atom 9, NuclearWeapons 10, Rockets 10, HeavyRockets 10, Microchips 11, BodyImplants 12, InterplanetaryShips 13, Starships 14, BodyRemaking 15.
* LIVING (needs `bio >= r`): GrownShell 2, Biocomposites 5, Bioelectricity 7, Bioreactors 8, LivingStructures 8, LivingComputers 11.
* EITHER (needs `max(cap, bio) >= r`): Electricity 8, Telegraph 8, MassArmies 9, Radio 9, Fusion 10, Network 11, Nanomaterials 11, ArtificialMind 12.

DURABLE (memory carriers; `keep` = max value among known carriers, default 0.1): Network 0.92, Printing 0.72,
KnotArchives 0.6, Writing 0.4.
Special masks: WRITE = Writing, PRINT = Printing, KNOTS = KnotArchives, NET = Network, SHIPS = InterplanetaryShips,
STAR = Starships, MED_ANTI = Antibiotics, REMADE = BodyRemaking, BASIS = Iron | Biocomposites,
COMPUTE_NET = Network | LivingComputers. NEEDS_FUEL = {CoalAndSteam, SteamEngines, Gunpowder};
NEEDS_METAL = {Copper, Bronze, Iron, Steel, Alloys}.

~~~rust
const DT_LOW: f64 = 2500.0;  const DT_MID: f64 = 1500.0;  const DT_HIGH: f64 = 1000.0;   // step by max track level <3, <7, else
const FRAME_YEARS: f64 = 4000.0;     // a frame is written at least this often
const RUIN_EPOCHS: u32 = 3;          // geology erases ruins after this many epochs (see C.3.6, bug C-2)
const MAX_COLONIES: usize = 32;
const VIABLE: f64 = 0.0025;          // below this fill the population is extinct
const TRANSITION: f64 = 30_000.0;    // years over which unsupported knowledge fades after a species change
const DOOM_YEARS: f64 = 30_000.0;    // length of an end-of-epoch mass extinction
const ALLEE: f64 = 0.02;             // below this fill recovery slows linearly
const LOST_BOOST: f64 = 2.5;         // rediscovering lost knowledge is this much easier
const LIGHT_MAX: f64 = 0.2;          // fastest ship, fraction of c
const MAX_EVENTS_MINOR: usize = 600; // after this many events, MINOR kinds are no longer recorded
const CLIMATE_WAVE_YEARS: f64 = 40_000.0;
const CIV_BASE_YIELD: f64 = 20.0;    // people per km2 at unit fill (civ_people)
const BIO_EPOCH: f64 = 2_000_000.0;  // from the life subsystem (CYCLE 20 000 * EPOCH_CYCLES 100)
~~~

### C.2 Tree functions (pure; Python caches them with lru_cache - Rust may memoise by mask, results unchanged)

* `levels(mask) -> [u8; 10]`: per track, max(tier + 1) over known nodes of that track (0 = nothing known).
* `ok(i, mask)`: every REQ group of i intersects mask.
* `candidates(mask, tags, ban) -> (Vec<(Node, f64)>, f64)`: nodes in table order that are not in `mask | ban`, whose
  `need ⊆ tags` and `ok(i, mask)`; weight `cost(i)`; second value = sum of weights.
* `reach_mask(tags, ban)`: fixpoint - repeatedly add every node not in `mask | ban` with `need ⊆ tags` and `ok` until nothing is
  added (everything this planet and these bodies could ever know).
* `closure(mask)`: fixpoint - repeatedly remove known nodes that have requirements and are no longer `ok` (no radio without
  electricity).
* `ladder(mask) -> (a, b)`: `based = (mask & BASIS) != 0 && (mask & WRITE) != 0`;
  `a = max r over RUNGS with node known and (r <= 3 || based)` (0 if none); if `based && STAR && REMADE` known: `a = 16`;
  `b = max r over BIO_RUNGS with node known and (r <= 2 || WRITE known)`.
* `rung(mask, cap = 16, bio = 16) = max(min(a, cap), min(b, bio))`.
* `bio_limit(grip) = 11 if grip >= 0.6, 8 if >= 0.35, 5 if >= 0.2, else 2`.
* `body_ban(cap, bio)` = MACHINE nodes with r > cap, LIVING nodes with r > bio, EITHER nodes with r > max(cap, bio).
* `has_net(mask) = mask & COMPUTE_NET != 0`; `compute_of(level) = 0 if level < 11 else 10^(level - 10)` (external compute
  available to one individual; s08 / acts use it).
* `tech_of_rung(level)`: < 2 Neolithic, < 3 Bronze, < 4 Iron, < 6 Medieval, < 7 EarlyModern, < 10 Industrial, else Modern.

### C.3 Algorithms

#### C.3.1 Planet profile for an epoch (civ_link.profile; tree.profile is an older dict-based variant, not used - drop)

Inputs: planet surface columns, PlanetConditions, Biosphere species, epoch index e.
1. Land cells = non-sea cells (all cells if none). Area-weighted means over them (weight = cell area fraction):
   `metal = clamp(2 * mean(max(res_iron, res_copper, res_tin)), 0, 1)`; `fuel = clamp(3 * mean(res_coal), 0, 1)`;
   `fertile = clamp(mean(res_fertile_soil), 0, 1)`.
2. Body per species. Python: human -> `(grip 0.9, cap 16)`; otherwise `u = keyed [civ.body](species_id)`,
   `grip = 0.3 + 0.6u`, `cap = 12 + floor(5u)` if the species uses fire else 9 (its SpeciesProfile has no grip or tech
   ceiling). [NEW] (DECISIONS.md 41) Rust: `grip = SpeciesProfile.manipulator`, `cap = SpeciesProfile.tech_cap` for every
   species, humans included (s03 3.30, 3.31); no keyed draw and no human special case. A species without a body has no
   capability: cap 0, bio 0.
3. Tags: Land = any species not water-dwelling; Water = any water-dwelling; Fire = any species uses fire and
   `pO2 >= FIRE_MIN_O2_BAR (0.10)`; Metal = (metal >= 0.3 && Land) || Vents; Fuel = fuel >= 0.22 && Land;
   Rare = `unit[civ.res](planet, e / RUIN_EPOCHS, "rare")^1.2 >= 0.25` (rare stock changes only every 3 epochs);
   Farm = fertile >= 0.22 && sea_fraction >= 0.1; Bio = Water || any diet in {fungivore, filter, chemotroph};
   Fine = max grip >= 0.6; Grip = max grip >= 0.3; Cities = always; Launch = gravity_g <= 1.35;
   Air = pressure_bar >= 0.5 && Land; Vents = any underground species.
4. `cap = max body cap`; `bio = max bio_limit(grip)` if Bio else 0; `ban = body_ban(cap, bio)`;
   lead = first of lead_order (descending share, then species id); `growth = mean clamp(25 / maturity_y, 0.3, 1.4)`;
   `drive = exp((unit[civ.drive](planet, e) - 0.5) * 2.4)` (0.30..3.32); war = plague = 1.0
   (species-blind, still open: bug C-6); life = mean lifespan_y.

#### C.3.2 simulate(seed, ident, profile, span, heritage, gifts, targets, minds, start, doom) -> Chronicle

RNG: one stream per (planet, epoch): Python xorshift64* (`x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
out = (x * 2685821657736338717 mod 2^64) / 2^64`), seeded `h64(seed, "civ", ident) or 1`, ident = "planet.epoch".
The draw order below is normative for parity with Python; Rust replaces it by addressed draws (C.8-2).

Initial state:
* `mask = BASE` minus nodes whose need is not in tags; `ever = mask; lost = 0; ruin_bonus = 0`;
  `possible = reach_mask(tags, ban)`.
* With heritage: `lost = heritage.ever & possible & !mask`; `ruin_bonus = min(1, heritage.ruins / 12)`.
* `pop = 0.03 + 0.05 * ruin_bonus; stab = 0.7; ineq = 0.15; (metal, fuel, rare) = profile stores`.
* With heritage.carry (living civilisation crosses the epoch boundary): `mask = heritage.last; ever |= mask; lost &= !mask;
  pop, stab, ineq = heritage values; stores = elementwise min(heritage.stores, profile stores)`;
  `changed = heritage.lead != profile.lead`; `keep = durable(mask)`. For each known node i: if i not in possible ("must"),
  or (`changed && tier >= 1 && unit[civ.keep](ident, i) < (1 - keep) * (0.25 + tier / 12)`): schedule fading at
  `1000 + unit[civ.fade](ident, i) * (TRANSITION - 1000)`; sort schedule.
* Save `pop0, mask0, stab0, ineq0`. `doom_at = span - DOOM_YEARS` if doom given and `span > 2 * DOOM_YEARS`.
* If carry and `mask0 != BASE`: `mark(0)`. If changed: event SpeciesChange.

Helpers: `note(kind)` appends unless `events.len() >= 600 && kind ∈ MINOR`. `mark(when)`: for `r in 1..=rung(mask)`
(uncapped) set `first[r]` if unset. `lose(severity)`: `keep = durable(mask)`; for each known node with tier >= 1 in index
order, remove it if `rnd() < severity * (1 - keep) * (0.25 + tier / 12)`; `mask = closure(mask)`;
`gone = before & !mask`; if any: `lost |= gone & possible; losses += popcount(gone)`; event Loss(gone).

Step loop, `year = 0`, while `year < span`:
1. `lv = levels(mask)`; `dt = DT_LOW if max(lv) < 3, DT_MID if < 7, else DT_HIGH`; `dt = min(dt, span - year)`; `year += dt`.
2. Fading: pop every scheduled entry with time <= year, clear its bit; closure; record gone as in lose() (event Loss,
   payload marked "species change").
3. Doom: first time `year >= doom_at`: `doomed = true`, last cause = doom, event MassExtinction.
4. Unpack `lv` as food, mat, energy, med, comm, trans, arms, gov, sci, comp. `fuel_on = fuel > 0.02; metal_on = metal > 0.02`;
   `eff_energy = energy if fuel_on || energy < 6 else max(3, energy - 3)`.
5. Climate (independent of the civilisation): `phase = year / 40000; low = floor(phase); f = phase - low`;
   `wave = lerp(unit[civ.climate](ident, low), unit[civ.climate](ident, low + 1), f)`; `strain = max(0, wave - 0.72) * 2.2`.
6. `carrying = (0.25 + fertile) * (1 + 0.42 food + 0.2 eff_energy + 0.12 med) * (1 - 0.5 strain)`.
7. Population: if doomed: `pop *= 0.6; stab = max(0.03, 0.9 stab); lose(0.35)`. Else
   `rate = min(0.6, growth * dt / 400) * min(1, pop / ALLEE)`; `pop *= 1 + max(-0.5, (1 - pop / carrying) * rate)`.
8. Resources: `use = pop * (1 + eff_energy) * dt * 2.2e-6`; if energy >= 6: `fuel = max(0, fuel - 1.6 use)`; if mat >= 3:
   `metal = max(0, metal - 0.5 use)`; if energy >= 9 or comp >= 10: `rare = max(0, rare - 0.25 use)`; then geological refill
   `fuel = min(profile.fuel, fuel + 2e-7 dt)`, `metal = min(profile.metal, metal + 1e-7 dt)` (rare never refills).
9. `trade = min(1, (trans + comm) / 20 * stab)`; `surplus = max(0, food / 8 + 0.5 trade)`;
   `ineq = clamp(ineq + dt * (2.4e-5 * surplus * (1.2 - ineq) - 1.2e-5 * gov / 3 * ineq), 0.03, 0.95)`;
   `crowd = max(0, pop / carrying - 0.92) * 2`;
   `scarce = 0.25 [energy >= 6 && !fuel_on] + 0.2 [mat >= 4 && !metal_on]`;
   `stress = ineq * max(0.25, 0.55 - 0.025 gov) + 0.35 (1 - stab) + scarce + 0.35 strain + crowd`;
   `stab = clamp(stab + dt * (6e-4 (1 - stab)(0.5 + gov / 12) - 4e-4 stress * stab), 0.03, 1)`.
10. Discovery (draws only if the candidate list is non-empty): `power = drive (0.35 + 0.28 sci) pop^0.35 (1 + 2 trade)(0.3 + stab)`;
    lost candidates get weight `× (LOST_BOOST + 1.5 ruin_bonus)` (sum recomputed); if `rnd() < 1 - exp(-weight * power * dt)`:
    `roll = rnd() * weight`, walk candidates subtracting weights, pick the first with `roll <= 0` (default the last). If the
    pick needs fuel and `!fuel_on`, or needs metal and `!metal_on`: nothing (deposits exhausted). Else set the bit, `ever |= bit`,
    `mark(year)`, event Rediscovery if it was lost else Discovery, clear it from lost.
11. Shocks, one at most per step: `p_war = min(0.35, dt 1.6e-4 war (0.5 + 1.5 ineq + (1 - stab)))`;
    `p_plague = min(0.25, dt 8e-5 plague (1 + trade)(1.6 - min(1.2, med / 7)) × (0.5 if Antibiotics known))`;
    `p_climate = min(0.12, dt 2e-5 (1 + 8 strain))`; `p_fall = min(0.4, dt 1.3e-4 max(0, stress - 0.5))`. `u = rnd()`, cumulative:
    * War: `hit = 0.06 + 0.2 rnd() + 0.012 arms; pop *= 1 - min(0.6, hit); stab *= 0.86`; if `rnd() < 0.08 + 0.015 arms`: `lose(0.18)`.
    * Epidemic: `pop *= 0.55 + 0.35 rnd(); stab *= 0.92`.
    * Climate: `pop *= 0.5 + 0.4 rnd(); stab *= 0.82`; if `rnd() < 0.25`: `lose(0.15)`.
    * Fall (collapse): `pop *= 0.25 + 0.4 rnd(); stab = 0.25 + 0.2 rnd(); ineq *= 0.55; falls += 1; lose(0.5 + 0.4 rnd())`
      (the severity draw precedes lose's own draws).
    Each sets "last cause" (war / epidemic / climate / fall; initial "exhaustion").
12. `if pop < VIABLE`: `pop = 0; mask = 0; extinct = year`; event Extinction(doom if doomed else last cause).
13. Deliver queued arrivals with arrival age <= year (events Contact / Colony at their arrival age).
14. If extinct: write a final frame (pop 0, mask 0, trade 0, held count) and stop.
15. Space (only when a target provider is given; Python production passes none - bug C-3; [NEW] Rust: only when
    `ChronicleConfig.space` is on): see C.3.4.
16. Gifts: see C.3.5.
17. `ever |= mask`. Write a frame if mask changed since the last frame, or `year - last_frame >= FRAME_YEARS`, or
    `|pop / max(frame_pop, 1e-9) - 1| > 0.3`, or `year >= span`.

After the loop: if no frame or the first frame age > 0, insert frame 0 = (pop0, mask0, stab0, trade of first frame or 0,
ineq0, held 0). Unfinished colonies (end = inf) end at `span + (0.2 + unit[civ.tail](ident, colony.to)) * 1e6`, then
`end = min(end, limit)` (no colony outlives its star). `peak = max rung(mask)` over frames (uncapped);
`stuck = possible & SHIPS == 0`; stores; events stably sorted by age.

#### C.3.3 Chronicle queries (pure, never look past the asked age)

* frame index `i(age) = max(0, upper_bound(years, age) - 1)`.
* `size(age)`: between frames i and i+1, `w = clamp((age - y_i) / (y_{i+1} - y_i), 0, 1)`; geometric interpolation
  `p_i^(1-w) p_{i+1}^w`, linear if either is <= 0; after the last frame, the last value.
* `mask(age)` = masks[i]; `state(age)` = mask, stability, trade, inequality, held, size.
* `territory(age) = min(1, 0.08 + 0.05 lv[Transport] + 0.03 lv[Governance] + 0.5 sqrt(size))` - settled and connected share of
  regions (used by nothing in society today; keep for the far view).
* `declined(age)` = max rung over frames 0..=i > rung at i. `count(kind, age)`.
* `compute(age, cap) = compute_of(rung(mask, cap))` if has_net else 0.
* `overview(age, cap)`: level (capped rung), per-track levels, peak up to age, falls, live colonies, held, empires,
  closed_by_nature (= stuck), loss events.
* `colony_people(c, age) = k (1 - exp(-(age - start) r / 4000)) + 50` inside `[start, end)`, else 0 (closed form, no state).
* `gift_status(i, age)` = last log entry with time <= age.

#### C.3.4 Space branch (colonies, empires) - kept behind an optional target provider

Runs when `(mask & SHIPS != 0 || colonies non-empty) && targets present`. `targets()` is fetched once: list of
`{key, path, system, ly, same: bool (same star system), born, dies, ocean: Option<bool>}`; `minds(target, abs_year) -> bool`.
[NEW] (DECISIONS.md 41) In Rust the targets come through the port `civ::space::TargetProvider`, set with
`SocietyEngine::with_targets`. we-society has no provider of its own outside its tests; `ChronicleConfig.space` on without one is the
error `NoTargetProvider`, and a provider that cannot list its targets fails the query (`TargetError`): never an empty or invented sky.
[NEW] (DECISIONS.md 52) The `Society` port reports both too, as `SocietyFault::NoTargetProvider` and `SocietyFault::Targets`.
* Target record `SpaceTarget {key, path, system, ly, same, born, dies, ocean, minds_from}`: `key` = planet id, `path` = its address
  path, `system` = its star system, `born` / `dies` = absolute years, `minds_from: Option` = absolute year from which the target
  can have minds of its own (None = never).
* `targets(world)` lists every candidate, nearest first; it is asked once per world and cached. `minds(world, target, abs_year) -> bool`
  is asked at the arrival year `start + arrive`, not at the launch year, and is the only answer about natives: `minds_from` alone does
  not decide it.
* Implementation: `CosmosTargets` in we-world over we-cosmos (we-society does not depend on we-cosmos). Targets = planets with a
  biosphere, in the home system and in the systems within 60 ly (`TARGET_RADIUS_LY` [NEW, unverified]), whose life window overlaps
  the home mind window; sorted by (ly, key). `born` / `dies` = start and end of the biosphere. `minds` =
  `minds_from <= abs_year <= dies` and the species count of the target's life epoch at that year is not 0.
* `ocean` = Some(true) at a sea share `>= OCEAN_WORLD` (0.92: no land body plan), Some(false) below `WET` (0.25: too little sea for
  any aquatic body plan), None between them, where both find room (limits of s03 3.28 and 3.29). The sea share is a coarse one: the
  planet's surface generated at grid subdivision 2 (162 cells, `PlanetCosmosService::coarse_sea_fraction`), so that a whole neighbourhood
  can be scanned. It approximates `PlanetConditions.sea_fraction`, which comes from the grid of the service (default
  subdivision 5), and equals it only when the service itself runs at subdivision 2. Accepted: near either limit the flag can
  disagree with the target's own conditions, e.g. Some(true) for a planet whose conditions still allow land life.

Steps:
* `held` = colonies not seceded with end > year (snapshot before this step's launches).
* Launch if `SHIPS known && possible & SHIPS && colonies < 32 && targets non-empty && rnd() < min(0.5, dt 2.5e-4 stab (0.4 + pop))`:
  `star = Starships known`; `speed = min(LIGHT_MAX, (0.004 + 0.012 max(0, energy - 8)) × (5 if star else 1))`; candidates =
  targets with `(star || same)`, key unused, `born <= start + year < dies`, and `ocean` unset or equal to "lead is water-dwelling";
  if star: first 6 foreign + first 2 same-system; truncate to 8; pick `floor(rnd() × n)`; `arrive = year + ly / speed`; valid if
  `born <= start + arrive <= dies`. `natives = minds(t, start + arrive)`; natives -> `encounters += 1`, queued Contact (carries the target
  key: the planet need not become a colony). Colonise if
  `!natives || rnd() < 0.4` (draw only when natives): colony `{start: arrive, end: inf, limit: dies - start, r: 0.5 + rnd(),
  k: 2e5 + 4e7 rnd()^3, kid: lead}`; `reach = max(reach, 1 if same else 2)`; queued Colony; arrivals kept sorted.
* Each live colony (start <= year < end): lost if `rnd() < min(0.3, dt 1.5e-5 (1 + 6 (1 - stab)))` (`end = year`, ColonyLost);
  else, if not seceded, secedes if `rnd() < min(0.5, dt 1.2e-5 (1 + ly / (2 + gov)) × (1.5 if a fall happened this step))`.
* Empire = held live colonies span >= 3 distinct systems; transitions give Empire / EmpireFell; `empires += 1` on rise.
* After a fall each colony in `held` that is still bound secedes with `rnd() < 0.5`.

#### C.3.5 Gifts (transferred knowledge)

Each gift with `age <= year` is active: `tau = 200 + 2800 [Writing] + 6000 [KnotArchives] + 17000 [Printing] + 80000 [Network]`;
`s *= exp(-dt / tau)`; `s += (1 - s) s min(0.4, trade dt / 800)` (spread by trade). If the node is known: status Absorbed (logged
once), `s = max(s, 0.5)`. Else: Absorbed -> Lost; `s < 0.01` -> Forgotten (once); otherwise, if not banned, tags satisfied,
`ok(node, mask)` and resource gates pass: learn with `unit[civ.gift](ident, gift.age, node, floor(year)) < min(0.5, s dt / 3000)`
(set bit, ever, clear lost, mark, status Absorbed, event GiftAbsorbed). Gifts later than the query year are ignored by
`civ_state` (test: a future gift changes nothing).

Gift parsing (`parse_gifts`): "year|node|strength", node must exist, year finite, `0 < strength <= 1`, else error; sorted.
Rust: typed `Gift`; the string form is dropped.

#### C.3.6 Epoch chaining and civ_state (civ_link)

* `civ_state(planet, conditions, biosphere, year, gifts) -> (fill, rung)`: error if the planet has minds but no `minds_from`;
  `(0, 0)` before `minds_from` or after `life_until`. `e = floor((year - minds_from) / BIO_EPOCH)`;
  `start = minds_from + e BIO_EPOCH`; gifts with year <= query year; `prof = profile(e)`; `ch = epoch_chronicle(e)`;
  `age = clamp(year - start, 0, span)`; return `(ch.size(age), rung(ch.mask(age), prof.cap, prof.bio))`.
* `epoch_chronicle(e)`: `span = BIO_EPOCH`, or `min(BIO_EPOCH, life_until - start)`; none if `span <= 0`. Heritage: if
  `e > 0 && e % RUIN_EPOCHS != 0`: `legacy(epoch_chronicle(e - 1))` - Python simulates the previous epoch with the profile of the
  epoch being asked for (bug C-1); every third epoch starts with no heritage at all (bug C-2). Gifts inside the epoch window are
  passed as ages. `simulate(ref.seed, "planet.e", prof, span, heritage, gifts, targets = None, minds = None, start)`.
* `legacy(ch)`: `ruins = max(levels(ever))`; ever; `last = masks.last`; `langs = 1 + falls + seceded colonies`;
  `diaspora = colonies with end >= span`; lead; peak; `carry = extinct.is_none()`; last pop, stab, ineq; stores.
* `fade(h, epochs)` (defined, unused): `keep = 0.5^epochs`; ruins, langs (min 1), diaspora scaled; carry false; none if
  `ruins < 0.5`. Used by the Rust fix of bug C-2.
* `civ_people(fill, geo) = max(0, round(fill × Σ Ks / yield(tier) × CIV_BASE_YIELD))` - planet population from the fill and
  the tier-independent capacity of the polity map (s04 B.2 Ks).
* Python caches up to 32 chronicles (LRU) keyed by (planet, conditions, species list, query epoch, epoch, gifts); the cache
  never changes results (test: query order does not matter). Rust: memoise by the same key; chronicles are pure.

### C.4 Hist bridge use (s04 A.3.10) - unchanged, now reads C.5

The bridge reads `(s1, r1) = civ_state(origin)`, `(s0, r0) = civ_state(start)`, tier changes from chronicle frames in the window
(jittered earlier by `h64("proto-tech", seed, i) / 2^64 × frame gap`) and the fill series. With C.5 these become
`tech_tier` / `tech_changes` / `civ_fill` calls; the jitter moves inside `tech_tier` so that the bridge and any other reader
see one and the same step function.

### C.5 Tech tier API (consistent with ARCHITECTURE "Critic corrections" C2)

C2 requires one function `tech_tier(species, year) -> TechTier` in `we-society::civ`, driven by `WorldConfig.tech`, read by
history (part A) and polity (part B) and nothing else, so the chronicle can replace the interim source without touching A or B.
This part keeps that shape permanently and makes the chronicle the third mode:

~~~rust
#[repr(u8)]
pub enum TechTier { Neolithic = 0, Bronze, Iron, Medieval, EarlyModern, Industrial, Modern }   // index = s04 B.1 TECHS row
impl TechTier {
    pub const DEFAULT: TechTier = TechTier::Medieval;      // "the middle agrarian tier" of C2; also Python normalize_tech default
    pub fn params(self) -> &'static Tech;                 // s04 B.1 row (yield, urban, max_city, kmd, sea, reach_km, army, ...)
    pub fn from_rung(rung: u8) -> TechTier;               // tech_of_rung, C.2
}

/// WorldConfig.tech
pub enum TechConfig {
    Fixed(TechTier),                                       // default: Fixed(TechTier::DEFAULT)
    Schedule { initial: TechTier, changes: Vec<(Year, TechTier)> },   // strictly increasing years; regress allowed
    Chronicle(ChronicleConfig),                            // part C simulation (opt-in until calibrated, see 8b)
}
pub struct ChronicleConfig { pub gifts: Vec<Gift>, pub space: bool /*C.3.4 on; [NEW] needs a TargetProvider (we-world CosmosTargets over we-cosmos), error without one*/, pub doom: bool /*bug C-3 fix*/ }

/// Built once per world from WorldConfig.tech + planet + biosphere; pure; memoises chronicles internally.
pub struct Civ { /* config, planet ref, profiles per epoch, chronicle cache */ }
impl Civ {
    /// THE tech source for parts A and B (C2). Step function of year; deterministic; order-independent.
    pub fn tech_tier(&self, species: SpeciesId, year: Year) -> TechTier;
    /// Steps of tech_tier in (from, to], derived from the same representation (schedule entries or jittered frames),
    /// never by a separate rule. History uses it for tech0/changes.
    pub fn tech_changes(&self, species: SpeciesId, from: Year, to: Year) -> Vec<(Year, TechTier)>;
    /// Population fill s(t); Some only in Chronicle mode. None => history runs the "Emergent" mode of s04 8.2 and the
    /// polity population comes from its own capacity; Some => "Scripted" mode (A.3.3) and civ_people().
    pub fn civ_fill(&self, species: SpeciesId, year: Year) -> Option<f64>;
    /// Known nodes (for crafting/built facts, s01 BuiltFacts.tech; acts' compute). In Fixed/Schedule mode: tier_mask (C.8-5).
    pub fn known(&self, species: SpeciesId, year: Year) -> KnowMask;
    pub fn rung(&self, species: SpeciesId, year: Year) -> u8;
    pub fn compute_per_person(&self, species: SpeciesId, year: Year) -> f64;          // Chronicle.compute
    pub fn chronicle(&self, epoch: u32) -> Option<&Chronicle>;                         // None outside Chronicle mode
}
~~~

Rules:
1. **Fire cap in every mode** (moved here from polity normalize_tech): if the species cannot use fire on this planet
   (`species.fire && habitat != water && pO2 >= 0.10` is false), `tech_tier` returns `min(tier, Neolithic)`. Parts A and B no
   longer apply their own cap. The rule stands above the body ceiling: a fire-less species with tech_cap 2 (aquatic, hydrothermal
   vents, s03 8.10) is still Neolithic; the cap only limits `known` and `rung` (DECISIONS.md 41).
2. **Fixed**: same tier for every species and year (the species argument only feeds the fire cap).
3. **Schedule**: tier = `initial` before the first change, else the tier of the last change with `year_c <= year`.
4. **Chronicle**: tier = `TechTier::from_rung(rung(mask(age), cap, bio))` for the epoch of the year, except that each change of
   tier between consecutive frames i-1 and i takes effect at `years[i] - unit[civ.tech-step](species, epoch, i) × (years[i] -
   years[i-1])` (Python bridge jitter, moved inside). Outside the mind window: `Neolithic` with `civ_fill = Some(0.0)` (no people);
   readers check population, not tier, for emptiness.
5. **Species**: Chronicle mode simulates one aggregate civilisation per planet (Python); every species gets the same rung
   capped by its own body (`cap`, `bio` of that species rather than the planet maximum - [NEW], Python uses the planet maximum).
   [NEW] A species id the world does not have has no body and no fire: Neolithic, rung 0.
6. **Genesis** (s01 4.2 `GenesisSpec.tech`): Python `first_home` builds the genesis map at `spec.tech` directly. Rust: in Fixed
   and Schedule mode the genesis year must satisfy `tech_tier(species, year) == spec.tech` (error otherwise); in Chronicle mode
   the genesis search (w1 3.x) walks candidate planets/years until it does.
7. Invariant tests: `tech_changes` agrees with `tech_tier` at every integer year of a window; `tech_tier` is identical whatever the
   order of queries; Fixed default is Medieval; a fire-less species is always Neolithic.

---

## D. Status, sides, law

Source: status.py, sides.py, law.py; records from contracts/social.py (s01 3.14). All pure functions over plain data; no
world access. Crate: `we-society::{status, sides, law}` (ARCHITECTURE C1/C3: pure rules here, bridging to persons in `we-sim`).
The Python content tables are "owner's decision, historical analogue (Kievan Rus' 11th-13th c.)"; in Rust they are one
**culture data pack** (`CulturePack`, serde, embedded default = the Python values in English) and the code is culture-neutral.

### D.1 Status: estate, rank, score, visible signs, address form

~~~rust
pub enum Estate { Nobility, Clergy, Service /*armed retainers*/, Townsfolk, Peasants, Free, Unfree }
/// Decimal service ladder, low to high; index is used in the score.
pub enum Rank { Private = 0, Ten = 1, Hundred = 2, Thousand = 3, Voivode = 4, Prince = 5 }
pub enum StatusSign { RichClothes, Sword, Ring, Cassock, WeaponCarried, Armor, TownClothes, HomespunClothes, CoarseClothes }
pub enum SignKey { Status(StatusSign), Banner(CountryId) /*Python "цвета_<country>"*/, Speech(LangId), Custom(String) }
pub struct StatusInput {
    pub occupation: Option<OccupationKey>, pub income: Option<f64>, pub post: Option<Rank>,
    pub noble_lineage: bool, pub age_y: Option<f64>, pub sex: Option<Sex>, pub clergy: bool, pub unfree: bool,
}
pub struct StatusCtx<'a> { pub land_law: LandLaw /*Feudal | Private | ... from polity laws.land*/, pub median_income: Option<f64>,
    pub norms: Option<&'a Norms>, pub country: Option<CountryId> /*country served*/, pub urban: bool }
pub struct Norms { pub elder_age: Option<f64>, pub sex_rank: BTreeMap<Sex, f64>, pub polite_plural: Option<bool>,
                   pub levy_age: Option<(u32, u32)>, pub levy_sex: Option<Vec<Sex>> }
pub struct Status { pub estate: Estate, pub rank: Option<Rank>, pub score: f64 /*rounded 1e-6*/, pub signs: Vec<SignKey>, pub sex: Option<Sex> }
pub struct AddressForm { pub polite: bool /*Python "вы" vs "ты"*/, pub title: Option<TitleKey> }
~~~

Culture pack defaults (Python values):
* OCC_ESTATE: warrior, retainer, ten-leader, hundred-leader, guard, archer, spearman, shooter -> Service; militiaman,
  farm worker, agronomist, fisher, hunter -> Peasants; smith, boatman, ferryman, sailor, shop assistant, merchandiser ->
  Townsfolk. OCC_RANK: ten-leader -> Ten, hundred-leader -> Hundred. (Occupation keys are those of the occupations table of
  s07; the Python keys are Russian job words.)
* SCORE_W: rank 2.0, income 1.0, noble 3.0, clergy 2.0, elder 1.0. INCOME_CAP = 3.0 (log2, i.e. 8x above/below the median).
  POLITE_PLURAL = false.
* TITLES: Nobility m/f; Clergy m/f; Voivode m; Thousand m; Hundred m; Ten m; Prince m/f (keys, not words).
* SIGNS per estate: Nobility {RichClothes, Sword, Ring}; Clergy {Cassock}; Service {WeaponCarried, Armor}; Townsfolk
  {TownClothes}; Peasants {HomespunClothes}; Free {}; Unfree {CoarseClothes}.
* SIGN_KIND: RichClothes, Cassock, Armor, TownClothes, HomespunClothes, CoarseClothes -> Dress; Sword, WeaponCarried -> Weapon;
  Ring -> Mark; Banner(_) -> Banner; Speech(_) -> Speech. Python's dict subclass that recognises the banner prefix becomes the
  `SignKey` enum.

`status_of(input, ctx) -> Result<Status>`:
1. `rank = post or OCC_RANK[occ] or (Private if OCC_ESTATE[occ] == Service) or None`.
2. Estate: unfree -> Unfree; else clergy -> Clergy; else feudal && noble lineage -> Nobility; else feudal -> OCC_ESTATE[occ] or
   (Townsfolk if ctx.urban else Peasants); else Free. (Estates exist only under feudal land law.)
3. `score = 2 × rank index` (if rank) `+ 1 × clamp(log2(income / median), -3, 3)` (if both > 0) `+ 3` (Nobility) `+ 2` (Clergy)
   `+ 1` (age >= norms.elder_age, if both known) `+ norms.sex_rank[sex]` (0 if absent); rounded to 6 decimals.
4. `signs = SIGNS[estate]`, plus `Banner(country)` if rank is set and ctx.country is set (under any land law: troops wear
   colours even where estates do not exist).

`weight(status, others) -> f64` = (count of others with lower score + 0.5 × count with equal score) / |others|; 0.5 if nobody else.
Relative, so no scale is needed; feeds persuasion and command (E.4).

`address_form(a, b, norms, kin) -> AddressForm`: `higher = b.score > a.score`; `polite = (norms.polite_plural or POLITE_PLURAL)
&& higher && kin.is_none()`; title if `higher && kin.is_none()`: the first of TITLES[b.rank], TITLES[b.estate] that exists, in
b's sex, falling back to the male form; else none. (Words are produced by `we-names` / a renderer, not here.)

### D.2 Sides: visible signs and own/enemy guess

~~~rust
pub const NORMAL_MAR_ARCMIN: f64 = 1.0;     // minimum angle of resolution of a normal eye (Snellen 20/20)
pub const RECOGNIZE_MAR: f64 = 5.0;         // a sign is recognised at 5 MAR (height of a Snellen letter; Snellen 1862, ISO 8596)
pub enum SightStep { Silhouette, Figure, Detail, Face }     // society steps, coarse -> fine (s01 3.14)
// HearLevel from s01/s08: None < Noise < Voice < Words.  SPEECH_HEARD = Voice (accent and foreign words audible).
const STEP_SIGNS: [&[SignKind]; 4] = [
    &[],                                                   // Silhouette
    &[Banner, Weapon, Dress],                              // Figure
    &[Banner, Weapon, Dress, Mark, Hair],                  // Detail
    &[Banner, Weapon, Dress, Mark, Hair],                  // Face
];
pub enum Stance { Own, Enemy, Neutral, Unknown }
pub struct SideGuess { pub guess: Stance, pub candidates: Vec<SideId> /*sorted*/, pub basis: Vec<SignKey> /*sorted*/ }
~~~
* `sign_angle_arcmin(size_m, d) = degrees(2 atan(size / 2d)) × 60`; `d <= 0` -> infinity.
* `visible_signs(side, d, mar = 1.0, heard)`: error if `mar <= 0`; Speech signs if `heard >= Voice`; other signs if
  `angle >= RECOGNIZE_MAR × mar`. Signs listed in the side's order.
* `visible_at_step(side, step, heard)`: signs whose kind is in STEP_SIGNS[step], then Speech signs if `heard >= Voice`.
* `relation(relations, a, b)`: Own if a == b; else the kind of the first relation with `{a, b}` as unordered pair; default Neutral.
* `guess_detail(observer_side, seen, sides, relations)`: per side `score = |seen ∩ side.signs|`; best = max; best 0 -> Unknown, no
  candidates. Candidates = sides with best score (sorted); basis = `seen ∩ union(candidate signs)` (sorted); class of a candidate
  = relation to the observer with Ally folded into Own; if all candidates share one class it is the guess, else Unknown.
* `side_guess` = guess_detail mapped to Own | Enemy | Unknown (Neutral -> Unknown).
Misidentification is not a parameter: it emerges from too few visible signs (shared spears -> Unknown) or from worn enemy signs
(a captured cloak makes the guess wrong exactly as a person would be wrong).

### D.3 Law: offence and the chain of consequences

~~~rust
pub enum DeedKind { Killed, Struck, Wounded, Stole, Robbed, Arson, Insulted, Deserted, Disobeyed, Trespass, Abducted,
                    Damaged, Tortured, Confined }
pub enum LawCode { Custom, Written, Codified }              // polity laws.code; default Custom
pub enum Authority { Headman, AppointedReeve, TownCouncil, CrownGovernor, Elders }   // settlement authority (s04 B.5)
pub struct Deed { pub kind: DeedKind, pub actor: PersonId, pub victim: Option<PersonId>,
                  pub at_war_with_victim: bool, pub self_defence: bool, pub under_order: bool }
pub struct Offence { pub offence: OffenceKind, pub severity: u8 /*1..3*/, pub code: LawCode }
pub enum StepKind { Offence, Rumour, Report, GuardArrives, Search, Trial, Punishment }
pub struct LawStep { pub step: StepKind, pub who: Vec<Agent> /*persons, Guard, Judge(Authority)*/,
                     pub after_min: Option<f64> /*minutes after the deed, 0.1 resolution*/, pub what: StepArg }
pub const WALK_M_S: f64 = 1.4;   // Bohannon 1997, comfortable adult walking speed
~~~
Offence table (kind -> severity): Killed 3 (murder), Struck 1 (battery), Wounded 2 (maiming), Stole 1 (theft), Robbed 2
(robbery), Arson 3, Insulted 1, Deserted 2, Disobeyed 1, Trespass 1, Abducted 3, Damaged 1 (damage to property), Tortured 2,
Confined 2 (unlawful confinement). Punishment by code and severity (keys; culture pack): Custom: small wergild / wergild /
blood feud or great wergild; Written: fine / fine and beating / execution or confiscation and exile; Codified: fine / prison /
execution or penal labour. Judge by authority: Headman -> headman, AppointedReeve -> reeve, TownCouncil -> town court,
CrownGovernor -> governor, Elders -> council of elders (default when unknown).

`qualify(deed, code) -> Option<Offence>`: none for kinds outside the table; none for Killed/Struck/Wounded when at war with the
victim or in self-defence; [Python docstring says acting under orders is exempt too, the code never checks it - bug D-1].

`guard_distance_m(guards, area_km2) = 0.5 / sqrt(guards / (area_km2 × 1e6))` (mean nearest-neighbour distance of a Poisson field,
Clark & Evans 1954); none if no guards or no area.

`consequences(deed, witnesses, guard_density_per_km2, settlement, code, victim_alive, actor_left) -> Vec<LawStep>`:
1. No offence -> empty. Step Offence(actor) at 0.
2. Tellers = sorted witnesses minus the actor, plus the victim if `victim_alive`. None -> chain ends (impunity is the absence of
   the next step).
3. Distance to guard: from `guard_density` if given and > 0 (`0.5 / sqrt(rho / 1e6)`), else `guard_distance_m(settlement.guard,
   settlement.area_km2)`. None -> step Rumour(tellers, 0) and the chain ends.
4. `to_guard = dist / 1.4 / 60` minutes: Report(tellers, to_guard); GuardArrives(guard, 2 × to_guard) (teller walks there,
   guard walks back); if `actor_left`: Search(guard, 2 × to_guard); Trial(judge, after capture: None); Punishment(judge, None,
   PUNISH[code][severity]).
No probabilities: every step follows from witnesses, guard density and distance.

---

## E. Muster, command, engagement, allocation, group address, scene society

Source: muster.py, command.py, engagement.py, engagement_link.py, allocation.py, group_social.py, scene_social.py.
Crate: `we-society` (pure); calling them per scene moment is the society system of `we-links` (w2 3.9); bridging to persons is
w1 3.22-3.23.

### E.1 Muster: raising a troop from a settlement

~~~rust
pub enum Conscription { Levy, Feudal, Standing }            // polity laws.conscription; default Levy
pub struct LevyRule { pub age: (u32, u32), pub sex: Vec<Sex> }
// LEVY: Levy (16..=50, male), Feudal (18..=45, male), Standing (18..=35, male)  [culture pack; norms.levy_age/levy_sex override]
// TRAINING (occupation): Levy -> Militiaman, Feudal -> Retainer, Standing -> Warrior
pub const UNIT_SIZE: usize = 10;     // a "ten"
pub const COMPANY: usize = 100;      // a "hundred"; the troop gets a Hundred-rank leader when n >= COMPANY / 2
pub const ARMOR_IRON_KG: f64 = 10.0; // iron per armour (mail ~10 kg)
// KIT_BUDGET (money for armour): Levy 0, Feudal 400, Standing 2000
pub const NEIGHBOR_TIE: (i32, i32) = (5, 10);   // (close, trust) = person ties START["neighbour"]; one table, owned by s07
pub const SMALL_TIERS: [SizeTier; 2] = [Hamlet, Village];   // everybody knows everybody (unverified; Dunbar ~150 suggested)
pub const WAR_ARMY_MULT: f64 = 1.8;  // same war mobilisation target as the polity war step (s04 B.4)

pub struct Recruit { pub id: RecruitId /*(seed, settlement, i)*/, pub age: u32, pub sex: Sex, pub occupation: OccupationKey,
                     pub rank: Rank, pub gear: Vec<GearKey>, pub unit: UnitIdx, pub home: SettlementId }
pub struct Muster { pub people: Vec<Recruit>, pub units: Vec<(UnitId, Vec<RecruitId>, RecruitId /*ten-leader*/)>,
                    pub leader: Option<RecruitId>, pub deputy_chain: Vec<RecruitId>, pub ties: TieRule,
                    pub way: Conscription, pub short: u32 }
pub struct TieRule { pub start: (i32, i32), pub scope: TieScope /*Settlement | Unit*/, pub n: u32 }   // rule, not pairs
~~~
`cap(settlement, tier) = floor(population × TECHS[tier].army × 1.8)`.

`muster(conscription, norms, settlement, seed, size, tier = Medieval)`:
1. Unknown conscription -> error. Rule = LEVY[way], age/sex overridden by norms.
2. `n = min(size, cap)`; `short = size - n`.
3. `armors = floor(KIT_BUDGET[way] / (iron_price × 10))` if the settlement has an iron price and tier >= Iron, else 0.
4. Recruit i in 0..n: `age = lo + draw[muster.age](seed, sid, i) mod (hi - lo + 1)`; `sex = rule.sex[draw[muster.sex] mod len]`;
   occupation TRAINING[way]; rank Private; one weapon `metal:kind` with metal Iron if tier >= Iron, Bronze if >= Bronze, else
   Stone, kind from the pool by way (Levy: spear, axe, boar-spear; Feudal: spear, sword, axe; Standing: spear, sword) picked by
   `draw[muster.weapon] mod len`.
5. Units: consecutive slices of 10; the ten-leader is the oldest (Python ties: larger id string); rank and occupation Ten.
6. Chiefs = ten-leaders sorted by (age desc, id). If any and `n >= 50`, chiefs[0] becomes Hundred. Leader = chiefs[0];
   deputy_chain = the other chiefs.
7. Armour: the first `armors` of (chiefs, then privates in order) get Armor.
8. Ties: `scope = Settlement` if the settlement is small (size tier, else tier unless "capital", else `tier_of(urban or
   population)` ∈ SMALL_TIERS), else Unit. `tie(a, b)` = start row if both are recruits of this muster, `a != b`, and (scope
   Settlement or same unit); `ties_of(p)` = all others (Settlement) or own unit (Unit). Never materialised as pairs (test: a
   20 000-man muster has no structure larger than n).

### E.2 Orders and command

~~~rust
pub struct Order { pub id: OrderId, pub by: PersonId, pub to_kind: OrderTarget /*Person | Unit | All | Side*/, pub to: String,
                   pub what: ActionKey, pub until: WorldMinute /*0 = until cancelled*/ }   // s01 3.14; Python "words" dropped
pub enum CommandRelation { Commander, Senior }
~~~
* `issue(by, to, what, until, to_kind)`: default to_kind All if `to` is empty or "all", else Person; All clears `to`;
  Python id = "order:by:kind:to:what:until" (collides for repeated identical orders - E bug 3; Rust: `(by, minute, seq)`).
* `active(order, now) = until == 0 || now <= until`.
* `recipients(order, groups)`: Person -> [to] unless to == by; Unit -> members of the unit with that id (any group); Side ->
  members of groups of that side; All -> members of every group containing `by`. Order-preserving dedup, issuer excluded.
* `reaches(order, heard, understood, signal_seen, groups, to)` = recipients (or explicit `to`) with `heard[p] == Words &&
  understood(p)`, or who saw a pre-agreed signal. Voice (fragments) and Noise are not commands. Unknown hear level -> error.
* `relation_of(groups, giver, receiver)`: within a group containing both (giver != receiver): Commander if giver is the group
  leader; Senior if giver is in `[leader] + deputy_chain` and (receiver is not, or giver comes earlier), or giver leads the
  receiver's unit; else none.
An order is information; whether to obey is the recipient's decision (utility AI or external controller).

### E.3 Engagement tally and war delta

~~~rust
pub struct EngagementOutcome { pub dead: Vec<PersonId>, pub wounded: Vec<PersonId>, pub fled: Vec<PersonId>,
                               pub captured: Vec<PersonId>, pub held_field: Option<SideId>, pub minutes: Option<u32>, pub place: Option<PlaceRef> }
pub struct SideTally { pub start: u32, pub dead: u32, pub wounded: u32, pub fled: u32, pub captured: u32, pub left: i32, pub out_share: f64 }
pub struct Tally { pub sides: BTreeMap<SideId, SideTally>, pub winner: Option<SideId>, pub held_field: Option<SideId>, .. }
pub struct WarDelta { pub war: (StateId, StateId), pub score: f64 /*in favour of war.a*/, pub army: BTreeMap<StateId, i64 /*-losses*/> }
~~~
`tally(outcome, groups)`: `start` = sum of group sizes per side; each outcome list deduplicated, members counted for their side;
`out = dead + fled + captured`; `left = start - out`; `out_share = round(out / start, 6)` (0 if start 0). Winner = held_field if it
is a side present; else, with >= 2 sides, the side with the strictly lowest out_share (ties of the two best -> none; ordering by
(out_share, side id)).

`war_delta(tally, side_state, war, armies)`: aggregate per state (start, out, lost = dead + captured); if a or b is missing -> zero
delta. `share = out / start`; `engaged = start_a + start_b`; `weight = min(1, engaged / (army_a + army_b))` (1 if armies total 0);
`lean = share_b - share_a`; `score = round(lean × weight, 6)`; `army[state] = -lost` (wounded stay in the army). The polity war
score is in the same units (s04 B.4: |score| >= 1 takes a province); this module only returns the delta.

### E.4 Group address: hearten, hold, charge, intimidate, incite

~~~rust
pub enum AddressKind { Hearten, Hold, Charge, Intimidate, Incite }
// GROUND: Intimidate -> Pressure, all others -> Argument
// COST (persuasion ask cost 0..100): Hearten 20, Hold 40, Charge 60, Intimidate 50, Incite 40
// EFFECT (fear change per success degree, degree capped at 3): Hearten -10, Hold -6, Charge -8, Intimidate +10, Incite -4
// TIE_EFFECT on agreement: Hearten respect+3; Hold respect+2; Charge respect+3; Intimidate fear+5 grudge+3; Incite trust+2
pub struct Hearer { pub id: PersonId, pub trust: i32 /*-100..100 toward speaker*/, pub conformity_t: f64 /*T-score*/,
                    pub heard: bool /*default true*/, pub understood: bool,
                    pub refusals: u32 /*[NEW] earlier refusals of this speaker's address of this kind (E-5)*/ }
pub struct AddressResult { pub fear: f64, pub ties: BTreeMap<TieScale, i32>,
                           pub outcome: AddressOutcome /*Agreed | Refused | NoWords (p6 CannotCommunicate) | NotHeard*/, pub agreed: bool,
                           pub refusals: u32 /*[NEW] count after this address; the scene keeps it per (speaker, hearer, kind), DECISIONS.md 41*/ }
/// [NEW] (DECISIONS.md 41) the persuasion check, implemented above we-society
pub trait Persuader { fn persuade(&self, hearer: &Hearer, grounds: &[Ground], topic: &str, cost: u32) -> Result<PersuadeVerdict, PersuadeError>; }
pub struct PersuadeVerdict { pub agreed: bool, pub refused: bool /*a real refusal; false when no words could pass*/, pub degree: i32 }
pub enum PersuadeError { NoSheet(ActorId), Check(String) }
~~~
`address_group(speaker, status_weight, hearers, kind, dice, key)` (persuade = p6 `persuade`; [NEW] in Rust it arrives through the
`Persuader` trait, see below):
reached = heard && understood; `crowd = |reached| > 1`. For each reached hearer: grounds = [(GROUND[kind], "status",
clamp(status_weight, 0, 1))] + if crowd [(Argument, "crowd", Φ((conformity - 50) / 10))] (social proof, Cialdini 1984);
attitude = (trust, no refusals); ask = (topic "address:kind", COST[kind]); `degree = check.degree or (1 if agreed else 0)`;
`k = clamp(degree, 1, 3)` if agreed else 0; `fear = EFFECT[kind] × k`; ties = TIE_EFFECT[kind] if k > 0. Not reached ->
(0, {}, NotHeard, false). Results are adjustments for morale and ties, not commands.

[NEW] (DECISIONS.md 41) Rust: `address_group(status_weight, hearers, kind, &dyn Persuader) -> Result<BTreeMap<ActorId, AddressResult>,
PersuadeError>`. we-society does not depend on we-checks; speaker, dice and key live in the persuader.
* Implementation: `ChecksPersuader` in we-links over the we-checks `persuade` check, with the check sheets of the speaker and of every
  reached hearer, the scene dice, and one roll per hearer keyed under the key of the address.
* A missing sheet is `NoSheet`, an input the check rejects is `Check`. Either fails the whole address: no hearer gets a made-up verdict.
  The scene records a gap and refuses the action. An unreached hearer is not asked about.
* The attitude is (trust, standing refusal with `attempts = refusals` when that is > 0), so each earlier refusal costs the repeat penalty
  of p6. Only the number of refusals stands: the rejected grounds are not remembered, so the same grounds (status, crowd) may be tried
  again. A refusal adds 1 to the count; agreement, NotHeard and an attempt stopped by a speech barrier (p6
  CannotCommunicate, `refused = false`, outcome `NoWords`) leave it as it was.
* A sleeping hearer is not reached. `conformity_t` is the hearer's conformity trait (s07 3.1); a creature has no traits and counts as
  T 50, with the gap `society.address.no_traits`.
* The scene counts refusals per (speaker, hearer, kind): a refusal given to one speaker, or to one kind of address, makes no other
  speaker's address and no other kind harder. Only counts > 0 are stored.

### E.5 Scene society: side signs from people, scene groups

* `person_signs(status_signs, native_lang)`: sorted unique status signs with a known kind (unknown kind skipped), plus
  `Speech(lang)`.
* `side_specs(members, tasks)`: per side (sorted), signs = intersection over all its people (what identifies the side), sorted by
  (kind, key); task key from `tasks` (s01 drops task words).
* `relations_of(sides, fighting)`: if fighting, every unordered pair of distinct sides is Enemy; else none (Neutral by default).
* `guess(observer_side, other_person_spec, sight, heard, specs, relations)`: Unknown without observer side or specs; sight
  outside the society steps counts as Silhouette; heard None/"none" -> no hearing; then `side_guess(visible_at_step(...))`.
* `build_groups(roles, statuses)`: roles (actor, side, group); members sorted unique; leader = highest status score (ties by id),
  deputy_chain = the rest in that order.
* `cohesion_now` = s04 K.2 parts and value. `side_word` (prose for the agent) is dropped; the controller receives `Stance`.

### E.6 Exact integer allocation (allocation.py)

~~~rust
pub const SCALE: u128 = 1_000_000_000_000;     // to_weights: max(0, round(v × 1e12))
pub fn largest_remainder(total: u64, w: &[u128]) -> Vec<u64>;   // floor(total × w_i / Σw), then +1 to the largest remainders,
                                                                // ties by lower index; all zero if total == 0 or Σw == 0
pub fn capped(total: u64, w: &[u128], caps: &[u64]) -> Vec<u64>;   // repeat largest_remainder over the not-yet-full slots
                                                                   // (weight 0 when full), clipped to caps; leftover unassigned
pub fn split_species(people: &[u64], targets: &[u64], affinity: &[Vec<u128>], lead: usize) -> Vec<Vec<u64>>;
// rows = settlements: for each non-lead species j, capped(targets[j], free_i × affinity[i][j], free); lead gets the rest of each row
~~~
Rust note: `total × w` reaches 1e10 × 1e12 - use u128 throughout (Python ints are unbounded).

---

## F. Society service: map assembly, place lookup, trip, genesis home

Source: service.py, service_common.py, service_map.py, service_place.py, service_home.py, first_home.py. Python `SocietyService`
is a facade with caches (OrderedDict LRUs: 6 geos, 12 maps); caches never change results. Rust: `impl Society for SocietyEngine`
(s01 `trait Society`); pure functions + memoisation. Generation rules live in `we-society`; materialising homes and persons into
`WorldState` is w1 3.17-3.18 (`we-sim`). Dropped: `ru_name` transliteration, the names block and name cards, `home_culture` and
the Earth name bank, the heroine-specific modern job list as engine code (it becomes a data pack, F.5).

### F.1 Seeds and helpers

* `polity_seed(conditions, biosphere) = floor(_h("society", seed, planet_id, path, epoch) × 2^48)` [society.seed].
* `gc_km(a, b, R)`: haversine with `asin(min(1, sqrt(x)))`.
* `affinity(planet, species, cell)`: 0 unless `t_min <= t_mean(cell) <= t_max`; water species need sea, a lake, or a sea
  neighbour; others need non-sea. `air_ok`: `pO2 >= o2_min && p_min <= pressure <= p_max`.
* Full planet required (cells, grid, atmosphere, area, radius): a stub planet handle is an error.

### F.2 political_map(planet, conditions, biosphere, year, gifts) - with C.5

Python: `(fill, rung) = civ_state(year)`; `tier = tech_of_rung(rung)`; lead = first species of lead_order whose PolityGeo at that
tier has settlement sites (else the first); `total = civ_people(fill, geo)` if the geo has sites else 0; `assemble`. Errors: year
< 0, no species, or a genesis ("first life") biosphere (that one has its own map, F.4).
Rust: `tier = civ.tech_tier(lead, year)`; `total = civ_people(civ_fill)` when `Some`, else the polity's own population (Emergent).

`assemble(year, lead, geo, total)`:
1. `raw[i]` = exact settlement populations of the political simulation at `floor(year)` (s04 A/B); if all zero, `round(Ks_i)`.
2. `people = largest_remainder(total, raw)`; `urban_i = min(people_i, max_city(tier), round(people_i × urban_exact_i / raw_i))`
   (0 if raw_i == 0).
3. Species split: `affinity[i][j] = 1` for the lead, else `affinity(cell_i)` if `air_ok(j)` else 0;
   `targets = largest_remainder(total, to_weights(shares))`; `rows = split_species(people, targets, affinity, lead)`.
4. Owners per province from the political state (Python's 100-year "handover" to the next 2000-year block is a block-simulator
   artefact - dropped with the blocks, s04 7-2). Unowned if total == 0.
5. Capital of a state = its capital settlement if that province is still owned by it, else its most populous settlement (ties:
   lower index).
6. Settlement tier: Empty if total == 0, Capital, else `tier_of(urban)`; is_port = site reasons contain Harbor or Coast.
   Provinces and countries (sorted by id) aggregate people; `by_species`; `unclaimed` = people in unowned provinces.
7. Must pass `population_errors` (s01 3.5). [NEW] (DECISIONS.md 52) The port returns `MapLore` (Python `lore_of`) next to the
   map, not from a side cache keyed by object id: language, faith and kinship per province; level, law, house, faith, founding
   year, capital province, war and army share per state; site reasons per settlement; the history fingerprint and where that
   history starts; the genesis species (with a genesis home only). The tech tier is `PoliticalMap.tech`.

### F.3 Places inside a settlement

~~~rust
pub const CITY_PEOPLE_PER_KM2: f64 = 3000.0;
pub const WILD_PEOPLE_PER_KM2: f64 = 1.0;    // below this rural density the place is wilderness (local people 0)
pub const RURAL_REACH_KM2: f64 = 25.0;       // a rural spot gathers people from this area
pub const RURAL_MAX_PEOPLE: u64 = 1999;      // a rural spot never becomes a town
pub const RAIL_KMH: f64 = 120.0;  pub const RAIL_DETOUR: f64 = 1.25;
pub const WALK_KMH: f64 = 4.2;    pub const WALK_DAY_SHARE: f64 = 1.0 / 3.0;   // 8 h marching per day (FM 21-18)
pub const RAIL_TIERS: [TechTier; 2] = [Industrial, Modern];
~~~
`scene_point(planet, map, PlaceQuery{settlement, roll})`: unknown settlement -> error; `roll ∉ [0, 1)` -> error.
`share = urban / population` (0 if empty).
* Town (`roll < share`): `u = roll / share`; `reach = sqrt(urban / 3000 / π)` km; offset from the centre by
  `reach × sqrt(frac(31u))` at turn `frac(97u)`; local people = urban.
* Countryside: `u = (roll - share) / (1 - share)` (0 if share == 1); wild cell = `options[min(n - 1, floor(u n))]` over the sorted
  neighbours of the settlement cell with the same land/sea medium and not occupied by another settlement (own cell if none);
  `reach = 0.5 sqrt(cell_area / π)`; base = that cell's centre (settlement point if the own cell); same offset rule; local people
  = `rural_here`.
* `rural_here = 0` if `rural / round_km2 < 1`, else `min(rural, 1999, round(density × 25))`, where `round_km2` = area of the own cell
  plus free same-medium neighbours.
* `offset(lat, lon, km, turn, R)`: `dlat = deg(km cos a / R)`, `dlon = deg(km sin a / (R max(0.05, cos lat)))`; lat clamped to
  ±89.9, lon wrapped to [-180, 180).
* `settle` keeps the point in the settlement's medium: try 8 points sliding back to the centre (`f = 1 - k/8`), then rings of
  1, 2, 4, 8, 16, 32 km × 12 directions around the centre, else the centre.
* Result `ScenePoint` (s01): coordinates, nearest cell, biome, elevation, mean temperature, land, settlement, province,
  country, local people, tech.

`point_at(planet, map, lat, lon)`: nearest settlement by great circle (ties by id); local = urban if within the urban radius,
`rural_here` if within `sqrt(round_km2 / π)`, else 0.

`trip(planet, map, from, settlement)`: error if not on the same landmass ("no dry route"); `km = gc × 1.25`; rail if tier ∈
RAIL_TIERS (`minutes = max(1, ceil(km / 120 × 60))`), else walking at `4.2 × 1/3 = 1.4 km/h` of elapsed time.

### F.4 Genesis home (Python first_home / first_map; Rust `genesis_home` / `genesis_map`, s01 4.2)

1. The genesis species must be in the biosphere (Python: an ordinary human, else error). Tier = `spec.tech` capped by fire;
   error if the map at that tier has no sites ("planet cannot hold the requested tech"). [NEW] (DECISIONS.md 41) The genesis
   species is the lead species of the genesis map (grid, tier, history) at the home year and at every other year, whatever its
   share; other species are counted in its settlements by affinity (F.2 step 3).
2. Population anchor: `total = round(8.2e9 × land_km2 / 1.49e8)` (Earth 2026 density on land, 55.0 per km2) for the genesis year;
   [NEW] generalise to `civ_people` / Emergent capacity for tiers other than Modern. The pair (total, sim world population) is
   remembered; `genesis_map` at another year uses `total × pop(year) / pop(home_year)` so the same countries and settlements
   follow the same history.
3. Home settlement: `in_town = draw[home.in-town] < TECHS[tier].urban`; weight = urban (town) or rural; eligible = settlements
   with a country, weight > 0, on land, with people of the species. Order by `(-ln(max(draw[home.town](id), 1e-12)) / weight, id)`
   (exponential race = sampling proportional to weight). For the first 40 settlements, up to 24 spots each:
   `u = min(draw[home.spot](id, k), 0.999999)`; `roll = u × share` (town) or `share + u (1 - share)`; take
   `point_at(scene_point(roll))` and accept if it is still in that settlement, on land, local people > 0 and not on a river.
   None found -> error. [NEW] With a caller's test of the coordinates (site_ok), the first 160 settlements are looked at
   instead of 40, and only one that passes the test can be the home (DECISIONS.md 52).
4. Neighbour settlements for relatives: one per distinct coordinate pair, not the home's coordinates, same landmass,
   population > 0, with the species; sorted by (other country, distance, id); first 16.
   [NEW] With a caller's test of the coordinates (site_ok), a relative whose drawn settlement is refused lives in the next
   settlement of this list (in list order, round to the start) that passes; when none passes, the household is drawn with no
   neighbour settlements (DECISIONS.md 52).
5. Household details (F.5); the place language = province language of the home; currency language = that of the capital's
   province.

### F.5 Household generator (first_home.first_life_details) - generic rules, modern tables as a data pack

All draws `u(k) = draw[home.life](seed, k...)`. Settlement rank = index of `tier_of(urban)` (Hamlet 0 .. Metropolis 5).
* Place kind: capital if Capital and in town; in town -> size kind; else suburb if rank >= 2 else countryside; plus the first
  site reason in the order Harbor, Estuary, Coast, Lake, Confluence, River, Pass, Ore, Salt, Crossing, Trade (typed, no words).
* Job: weighted pick (cumulative, `roll = u × Σw`, first with roll < 0) over rows (occupation, workplace kind, wage multiplier,
  minimum rank, work item): "anywhere" rows weight 2, "town" rows weight 2 (in town only), local rows by site tag weight 3
  (tag Farmland added when not in town); rows above the settlement rank excluded. Python tables (Modern tier, 8 anywhere, 12
  town, 12 tag groups) become `data/households/modern.toml`; other tiers need their own packs ([NEW]; for pre-industrial tiers
  w1 3.17 origins + the s07 occupation table are the source).
* Family: relatives (mother 0.90, father 0.78, brother 0.42, sister 0.42, grandmother 0.45, grandfather 0.25) present if
  `u("family", r) < chance`; lives elsewhere if neighbours exist and `u("family", r, "away") >= here` (here: 0.55, 0.50, 0.45,
  0.45, 0.40, 0.40), at `near[floor(u("family", r, "where") × n)]`. Partner with p 0.34 (husband 0.6 / partner 0.4); then child
  with p 0.45 (son/daughter 0.5). Nobody -> one cousin (near or home).
* Housing (weights): town: rented flat 4, rented room 3, dormitory 1, parents' flat 3 (if a parent lives in the home settlement),
  own flat with partner 6 (if partner); countryside: rented house 1.5, room in another's house 1.5, parents' house 6, own house
  with partner 6. Rented flag per row.
* Money (per country: `k(x) = draw[home.country](country, x)`): `unit = (1, 10, 100)[min(2, floor(3 k("unit")))]`;
  `base = (900 + 3300 k("wealth")) × unit`; `step = 10 unit`;
  `income = max(step, floor(base × wage × (0.75 + 0.07 rank) × (0.85 + 0.3 u("income")) / step) × step)`;
  rent (if rented) `= max(step, floor(income × (0.2 + 0.18 u("rent")) × (1 if town else 0.7) / step) × step)`;
  `savings = floor(income × 3 × u("savings")^2 / step) × step`.
* People: relatives + colleague, boss, friend, neighbour (+ landlord if rented); sex of each from the relation (`person_sex`:
  fixed for gendered terms, else `draw[home.sex](pid) < 0.5 -> F`).
  [NEW, unverified] (DECISIONS.md 52) `KnownPerson.occupation`: parents, siblings, partner (husband, wife), cousin, friend,
  neighbour, landlord, colleague and boss have one; children and grandparents have none (the record knows no ages). It is the
  weighted pick of the Job bullet, with
  `u = draw[home]("job", pid)`, over the built-in pack's rows open where the person lives: tier of the map, rank and site reasons
  of that settlement, in town = the household's own flag at home, `urban > rural` in a neighbour settlement. The colleague and
  the boss work with the head: the same draw over only those rows open at the home settlement whose workplace kind is the head's
  (never empty: the head's own row is one of them). Keyed by the person, so it moves no draw of the household.
* Belongings: phone, keys, documents, the work item, a transit pass (town) or torch (countryside), a coat (t_mean < 8 C) / fan
  (> 22 C) / raincoat, plus `2 + floor(3 u("things"))` of 14 personal things ordered by `u("thing", x)`. Address: street name
  (names subsystem), house `1 + floor(120 u)`, flat `1 + floor(80 u)` in town only.
* Output `HomeSetup` (s01) must pass `home_setup_errors`; the Python test "no future words in the home" (catastrophe, death,
  future, conquest) is a prose check - dropped (the engine emits no prose).

---

## 4b. Public API added by this file (Rust shape)

~~~rust
// --- civ (C) ------------------------------------------------------------------------------------------------
impl Civ {
    pub fn new(cfg: &TechConfig, planet: &Planet, conditions: &PlanetConditions, biosphere_at: &dyn Fn(Year) -> Biosphere,
               seed: u64) -> Civ;
    pub fn tech_tier(&self, species: SpeciesId, year: Year) -> TechTier;              // C2: the only tier source of A and B
    pub fn tech_changes(&self, species: SpeciesId, from: Year, to: Year) -> Vec<(Year, TechTier)>;
    pub fn civ_fill(&self, species: SpeciesId, year: Year) -> Option<f64>;           // Some only in Chronicle mode
    pub fn known(&self, species: SpeciesId, year: Year) -> KnowMask;
    pub fn rung(&self, species: SpeciesId, year: Year) -> u8;
    pub fn compute_per_person(&self, species: SpeciesId, year: Year) -> f64;
    pub fn overview(&self, year: Year) -> Option<CivOverview>;                       // far view, never past the year asked
    pub fn gift_status(&self, gift: usize, year: Year) -> Option<GiftStatus>;
}
pub fn civ_people(fill: f64, geo: &PolityGeo) -> u64;
pub mod tree { pub fn rung(m: KnowMask, cap: u8, bio: u8) -> u8; pub fn ladder(m: KnowMask) -> (u8, u8);
               pub fn reach_mask(t: TagMask, ban: KnowMask) -> KnowMask; pub fn closure(m: KnowMask) -> KnowMask;
               pub fn levels(m: KnowMask) -> [u8; 10]; pub fn body_ban(cap: u8, bio: u8) -> KnowMask;
               pub fn bio_limit(grip: f64) -> u8; pub fn tier_mask(t: TechTier, tags: TagMask, ban: KnowMask) -> KnowMask; }
// --- status / sides / law (D) -------------------------------------------------------------------------------
pub fn status_of(p: &StatusInput, ctx: &StatusCtx, pack: &CulturePack) -> Result<Status, StatusError>;
pub fn weight(s: &Status, others: &[Status]) -> f64;
pub fn address_form(a: &Status, b: &Status, norms: Option<&Norms>, kin: Option<KinTerm>, pack: &CulturePack) -> AddressForm;
pub fn visible_signs(side: &SideSpec, distance_m: f64, mar_arcmin: f64, heard: Option<HearLevel>) -> Vec<SignKey>;
pub fn visible_at_step(side: &SideSpec, step: SightStep, heard: Option<HearLevel>) -> Vec<SignKey>;
pub fn relation(rel: &[SideRelation], a: &SideId, b: &SideId) -> Stance;
pub fn guess_detail(observer: &SideId, seen: &[SignKey], sides: &[SideSpec], rel: &[SideRelation]) -> SideGuess;
pub fn qualify(d: &Deed, code: LawCode) -> Option<Offence>;
pub fn consequences(d: &Deed, witnesses: &[PersonId], guard_density: Option<f64>, s: &SettlementLaw, code: LawCode,
                    victim_alive: bool, actor_left: bool, pack: &CulturePack) -> Vec<LawStep>;
// --- muster / command / engagement / group (E) --------------------------------------------------------------
pub fn muster_cap(population: u64, tier: TechTier) -> u64;
pub fn muster(way: Conscription, norms: Option<&Norms>, s: &SettlementView, seed: u64, size: u32, tier: TechTier) -> Muster;
impl Muster { pub fn tie(&self, a: RecruitId, b: RecruitId) -> Option<TieRow>; pub fn ties_of(&self, p: RecruitId) -> Vec<(RecruitId, TieRow)>; }
pub fn recipients(o: &Order, groups: &[GroupSpec]) -> Vec<PersonId>;
pub fn reaches(o: &Order, heard: &BTreeMap<PersonId, HearLevel>, understood: &dyn Fn(&PersonId) -> bool,
               signal_seen: &BTreeSet<PersonId>, recipients: &[PersonId]) -> Vec<PersonId>;
pub fn relation_of(groups: &[GroupSpec], giver: &PersonId, receiver: &PersonId) -> Option<CommandRelation>;
pub fn tally(o: &EngagementOutcome, groups: &[GroupSpec]) -> Tally;
pub fn war_delta(t: &Tally, side_state: &BTreeMap<SideId, StateId>, war: (StateId, StateId), armies: &BTreeMap<StateId, u64>) -> WarDelta;
pub fn address_group(status_w: f64, hearers: &[Hearer], kind: AddressKind,
                     persuader: &dyn Persuader) -> Result<BTreeMap<ActorId, AddressResult>, PersuadeError>;   // [NEW] E.4
pub fn side_specs(members: &BTreeMap<SideId, Vec<Vec<SideSign>>>, tasks: &BTreeMap<SideId, TaskKey>) -> BTreeMap<SideId, SideSpec>;
pub fn build_groups(roles: &[(PersonId, SideId, GroupId)], scores: &BTreeMap<PersonId, f64>) -> BTreeMap<GroupId, GroupSpec>;
// --- service (F): implements s01 trait Society ----------------------------------------------------------------
impl Society for SocietyEngine { political_map, genesis_home, genesis_map, genesis_counts, genesis_tech, scene_point, point_at, trip,
                                 polity, genesis_polity, coexistence }   // [NEW] fallible, SocietyFault (DECISIONS.md 52, s01 4.1)
pub fn polity_seed(c: &PlanetConditions, b: &Biosphere) -> u64;
pub fn household(seed: u64, home: &SettlementView, in_town: bool, tags: &[SiteTag], t_mean_c: f64, near: &[SettlementView],
                 pack: &HouseholdPack) -> HouseholdDraft;   // F.5; names filled by we-names
~~~
Events emitted: `CivEvent` kinds (C.1) into the world event log with absolute year (epoch start + age); law steps are returned,
not emitted - the scheduler turns them into timed world events (8b-D3).

## 6b. Invariants and test cases worth porting

Civ (C) - no Python unit tests exist for the chronicle itself; write these:
* `tech_of_rung` for rungs 0, 2, 3, 5, 6, 9, 10, 16 = Neolithic, Bronze, Iron, Medieval, EarlyModern, Industrial, Modern, Modern
  (test_service.test_tech_ladder).
* Gift parsing: "5.0|Writing|0.5" ok; missing fields, non-numeric year, unknown node, strength 0 -> error (test_gifts). A gift
  dated after the query year changes nothing (test_future_gift_changes_nothing).
* Tree: BASE = {Foraging, StoneAndBone, Muscle, Language, Trails, Chiefs}; `closure(reach_mask(t, b)) == reach_mask(t, b)`;
  `closure` removes Radio when Electricity is cleared; `ladder`: Iron without Writing gives a <= 3; Starships + BodyRemaking +
  basis + Writing gives 16; `rung(m, cap, bio) <= max(cap, bio)`; `body_ban(16, 11)` is empty; assert the exact ban masks for
  (cap, bio) = (9, 0) and (12, 5).
* Chronicle: deterministic per (seed, ident, profile); frame 0 at age 0; years strictly increasing; masks always closed
  (`closure(m) == m`) and `⊆ possible | heritage.last`; `0 <= pop`, `0.03 <= stab <= 1`, `0.03 <= ineq <= 0.95`; a frame at least
  every 4000 years; events sorted; extinction leaves pop 0 and mask 0 to the end; queries at age a never read frames > a
  (`size`, `mask` prefix-stable when the span is cut, after 8b-C2).
* Epoch chaining: query order does not matter (test_order_of_queries_does_not_matter); civ_state = (0, 0) outside the mind window.
* C.5: tech_changes agrees with tech_tier at every year; fire-less species always Neolithic; Fixed default Medieval.

Status (D) - test_status, test_status_banner:
* Feudal: occupation hundred-leader -> Service; noble lineage -> Nobility; private land law -> Free for the same occupation.
* weight: Hundred vs two warriors = 1.0; warrior vs Hundred = 0.0; nobody else = 0.5.
* address: warrior -> Hundred (male): (not polite, title Hundred); with `polite_plural`: polite; Hundred -> warrior: no title.
* Banner: a warrior serving c1 under feudal law gets `Banner(c1)` (kind Banner); a fisher does not; no country -> no banner;
  non-feudal warrior is Free but still wears colours; two warriors of c1/c2 with otherwise equal signs are told apart at Figure
  (guess Enemy, candidates [B]).
Sides (D) - test_sides: WEST = {red armbands (dress, 0.1 m), spear (weapon, 2.5 m), western accent}, EAST = {blue shields (dress,
0.8 m), spear, eastern accent}, WEST-EAST enemy: blue shields -> Enemy; red armbands -> Own; spear only -> Unknown; nothing ->
Unknown; red armbands + spear -> Own (disguise misleads); at 20 m blue shields visible, at 600 m fewer signs; accent not with
Noise, visible with Voice; Silhouette shows nothing, Figure shows the spear; relation default Neutral and symmetric.
Law (D) - test_law: Stole under Written -> theft; Killed at war -> none; unknown kind -> none; town (30 guards, 1 km2, town
council), one witness: steps Offence, Report, GuardArrives, Search, Trial, Punishment with punishment "fine" (Written, sev 1);
no witnesses -> only Offence; `guard_distance_m(1, 1.0) == 500`; 0 guards -> none.
Muster (E) - test_muster: feudal, town {id 7, population 3000, iron 10}: deterministic; size 1000 capped at cap(Medieval) =
floor(3000 × 0.014 × 1.8) = 75, short 925; 25 recruits -> 3 units and a leader, ages within 18..45, everybody has ties; village
(1500, Village) -> everybody knows everybody with (5, 10); metropolis capital (300 000) of 45 -> ties only inside the unit, first
and last recruit not tied; settlement without population -> nobody; population 3000 without id -> 10 recruits; 20 000 standing
recruits at Modern from 9 000 000 people: no structure larger than n and ties_of <= 9; unknown conscription -> error.
Command (E) - test_command: group g1 (a, b, c, d; leader a; deputy b; unit u1 = c, d led by c): All from a -> [b, c, d]; unit u1 ->
[c, d]; heard {b: Words, c: Voice, d: Words}, understood {b, c} -> [b]; with signal seen by d -> [b, d]; relation a->d Commander,
b->d Senior, c->d Senior, d->a none; order until 100 active at 50, not at 101.
Scene (E) - test_scene_social: side_specs without tasks equals with empty tasks; tasks go into the spec, signs unchanged.
Allocation (E) - test_service.Allocation: `Σ largest_remainder(10^10 + 7, [3, 5, 11, 0, 1]) == 10^10 + 7`; zero weights -> zeros;
`capped(10, [1, 1], [3, 100]) == [3, 7]`; `Σ capped(10, [1, 0], [3, 100]) == 3`; split_species([10, 20, 30], [15, 45],
[[1, 1], [0, 1], [1, 1]], lead 1): row sums kept, species 0 total 15, settlement 1 gets none of species 0.
Service (F) - test_service (needs the full planet pipeline; port with s03 goldens): political maps on seeds 7 and 42 at
minds + 1500, 4e5, 1.7e6 + 321, 9e6 years pass population_errors with people and countries; species shares 0.8 / 0.2 exact
to 1e-6 and water species only in settlements at sea or lake; map equality independent of query order and of a fresh engine;
JSON round trip; before minds: no people, no countries, scene point with 0 local people and no country; O2 = 0: no settlements;
stub planet -> error; genesis home: population_errors and home_setup_errors empty, tier Modern, home city has the species,
relatives live on the same landmass in real settlements, home point on land with people, repeatable, round trip, a biosphere
without the genesis species -> error; scene points every 37th settlement × rolls (0, 0.2, 0.61, 0.97) keep settlement,
province, country and medium and local <= population; town roll gives local = urban, countryside roll fewer and elsewhere; the
smallest rural settlement has a wilderness point; same query same point; unknown settlement / roll 1.0 -> errors.
(`test_cyrillic_names` and the "no future words" check are prose - dropped.)

## 7b. Known bugs / weak spots in the Python version and how Rust resolves them

C - civ:
1. **C-1 Previous epoch simulated with the wrong profile.** `_epoch_chronicle` builds epoch e-1 (for heritage) with the profile
   of epoch e; a query inside e-1 uses profile(e-1). The heritage epoch e inherits is not the history observed in e-1. Rust: each
   epoch is simulated once with its own profile; the cache key is (planet, epoch), not (query epoch, epoch).
2. **C-2 Hard reset every third epoch.** `e % RUIN_EPOCHS == 0` starts from BASE with no ruins even when the civilisation is alive
   (carry), contradicting "geology erases traces over 3 epochs"; `fade()` exists but is unused. Rust: a living civilisation always
   carries; an extinct one leaves ruins that `fade` by 0.5 per epoch and vanish below 0.5 (RUIN_EPOCHS becomes the horizon of the
   chain, not a reset).
3. **C-3 Dead branches in production.** `civ_link` passes `targets = None, minds = None, doom = None`; `end_star` is an unused
   parameter. Colonies, empires, encounters and end-of-epoch mass extinctions never happen in a real world. Rust: `doom` from the
   life subsystem's epoch end (cause known there), space behind `ChronicleConfig.space` with a `TargetProvider`:
   [NEW] (DECISIONS.md 41) `CosmosTargets` in we-world over we-cosmos (C.3.4), an error when space is on without a provider
   (off by default in version 1: one planet per world, open question 7).
4. **C-4 Sequential stream.** One xorshift64* stream per epoch, consumed conditionally (discovery draws only with candidates,
   the natives draw only when natives exist, etc.): any change shifts everything after it. Rust: addressed draws (8b-C2).
5. **C-5 Uncapped rungs in bookkeeping.** `mark`, `peak` and `declined` use `rung(mask)` without the body caps; `overview` caps
   machines but not bio. Rust: one `rung_for(profile)` everywhere.
6. **C-6 Species-blind parameters.** `war = plague = 1.0` and `cities = true` in civ_link (tree.profile had per-species values);
   grip and tech ceiling of non-human species are hashed from the id, not derived from the body. Rust: read all of them from the
   s03/s06 species traits.
   * Grip and tech ceiling: done, [NEW] (DECISIONS.md 41) from `SpeciesProfile.manipulator` and `tech_cap`, which every profile
     carries (C.3.1 step 2); the hash fallback is not kept.
   * War, plague and cities: OPEN. The chronicle still uses 1.0, 1.0 and "always" for every species (C.3.1 steps 3 and 4). The s03
     3.30 species record has `war` and `plague` (Castes: 1.3 and 1.3), but `SpeciesProfile` does not carry them; read them once it
     does. s03 has no trait that says whether a species builds cities, so that one needs a rule there first.
7. **C-7 Fire cap applied late and only to the tier.** A fire-less bio-path species can reach rung 11, yet its polity tier is
   forced to Neolithic by `normalize_tech` in another module. Rust: the cap lives in `tech_tier` (C.5 rule 1); optional bio
   tiers (8b-C4).
8. **C-8 Gifts.** A Forgotten gift can still be learned later (logistic growth lifts s above 0.01 again). Rust: clamp s to 0 when
   Forgotten, or document the revival as intended.
9. **C-9 Coarse step.** At most one shock per 1000-2500-year step; probabilities capped (war <= 0.35 per step). It is a
   civilisation-scale envelope, not history - which is why s04 A exists. Keep, document.
10. **C-10 Legacy code.** `tree.profile` (dict input, Russian body words) is superseded by civ_link.profile; `civilization.py` is a
    re-export shim. Drop both.

D - status, sides, law:
1. **D-1 Orders are not an excuse.** `qualify`'s docstring exempts acting under orders; `event.order` is never read. Rust:
   `Deed.under_order` exempts Killed/Struck/Wounded/Confined when the order came from a legitimate superior (`relation_of` is
   Commander or Senior); make it a culture-pack switch.
2. **D-2 Two visibility models.** `visible_signs` (distance + angular size, ignores the sight step) and `visible_at_step` (step,
   ignores sizes) can disagree; scene_social uses only the step version, so `size_m` is dead there. Rust: one function from
   perception's resolution (MAR, light, distance), the step derived from distance; the step table is only the fallback when
   perception gives no distance.
3. **D-3 Society sight steps vs perception levels.** s01 notes "detail" is coarser than "face" here but finer in perception.
   Rust: one explicit mapping `SightLevel -> SightStep`, tested.
4. **D-4 First relation wins.** Conflicting or duplicated `SideRelation`s are not rejected. Rust: validate unique unordered pairs.
5. **D-5 Banner via string prefix** (`"цвета_" + country` and a dict subclass). Rust: `SignKey::Banner(CountryId)`.
6. **D-6 Hard-coded culture.** Estates, ranks, titles, signs, offences and punishments are one historical analogue in code. Rust:
   `CulturePack` data with the Python values as the default pack; the engine is culture-neutral.
7. **D-7 The chain stops at "trial after capture".** No capture step; `actor_left = false` still yields a trial "after capture";
   witnesses always report (no fear, kinship or bribery). Rust: 8b-D3.

E - muster, command, engagement:
1. **E-1 Flat command.** One Hundred-rank leader however large the muster; 2 000 ten-leaders are all deputies of one man; no
   Thousand/Voivode. Rust: a decimal tree (tens -> hundreds -> thousands), ranks from depth, deputy chain by seniority.
2. **E-2 Synthetic recruits.** Muster invents people (`muster:seed:sid:i`) with uniform ages, independent of the settlement's
   residents; w1 3.22 bridges them. Rust: draw from the resident roster where persons are materialised (age/sex from demography),
   synthetic only for Statistical-tier settlements.
3. **E-3 Order id collisions.** Identical orders (same by, target, what, until) share one id. Rust: `OrderId(by, minute, seq)`.
4. **E-4 Tally double counting.** A person in two outcome lists or in two groups is counted twice; out may exceed start and `left`
   go negative; with 3+ sides only the best two are compared. Rust: one outcome per person (`Stayed | Dead | Fled | Captured` plus a
   `wounded` flag), membership deduplicated, winner = strict minimum over all sides.
5. **E-5 Address results are not cumulative.** `address_group` builds a fresh attitude (no refusals) for every call and discards
   the updated attitude persuade returns, so repeated exhortations never wear out; the incite target is not modelled. Rust: [NEW]
   (DECISIONS.md 41) the check arrives through the `Persuader` trait, implemented in we-links over we-checks `persuade` (E.4); a missing
   sheet is an error. Refusals are counted per (speaker, hearer, kind) in the scene, given to the check as the standing refusal and
   written back after the address. `Incite` takes a target (still open: the scene addresses the whole own side).
6. **E-6 Fragile side signs.** Side signs are the intersection over all members: one person without the banner hides it for the
   whole side. Rust: signs held by at least a share of the side (config, default 0.6).
7. **E-7 Relations only from "fighting".** Allies never appear and the polity war state is ignored (w1 3.23 compensates). Rust:
   `relations_of` starts from the polity relation of the sides' states; a scene fight overrides.
8. **E-8 Muster ties broken by id string** (`"...:10" < "...:9"`). Rust: compare numeric indices.

F - service:
1. **F-1 Handover artefact.** The 100-year province handover to the next 2000-year block exists only because of the block
   simulator; dropped with it (s04 7-2).
2. **F-2 Side caches keyed by object identity** (`id(m)` for lore and name cards, weakref finalisers). Rust: lore is returned
   with the map (F.2 step 7); names are pure functions of (language, key).
3. **F-3 Earth-2026 anchor for every genesis**: 55 people per km2 of land regardless of tier or species. Rust: anchor only for the
   Modern tier; otherwise civ_people / Emergent capacity.
4. **F-4 Modern job list in engine code** (Russian job and housing words). Rust: data packs per tier; types only in code.
5. **F-5 Linear scans.** `scene_point` and `point_at` scan all settlements and provinces per call. Rust: index maps and a cell ->
   settlements spatial index.
6. **F-6 trip ignores roads and terrain** (great circle × 1.25, rail anywhere on the landmass from Industrial). Rust: route over
   PolityGeo roads (s04 B `travel_days`), detour factor only off-network.

## 8b. Improvements for the Rust design

C - civ:
1. [NEW] **Three tech modes behind one function** (C.5): Fixed (default, ARCHITECTURE C2), Schedule, Chronicle. Parts A and B
   never know which.
2. [NEW] **Addressed chronicle draws**: `draw[civ.step](planet, epoch, step_index, channel)` with fixed channels (discover, pick,
   shock, shock_size, loss(node), launch, ...). Steps no longer depend on earlier conditional draws; a chronicle cut at age a
   equals the prefix of the full one.
3. [NEW] **Per-province knowledge**: the chronicle gives the frontier mask; s04 A's per-province tier (`tk`) diffuses toward it
   (already modelled as tech spread).
4. [NEW] **Bio tiers** (flag): for species without fire, map the bio rung to tiers with their own TECHS rows instead of capping
   at Neolithic.
5. [NEW] **`tier_mask(t, tags, ban)`** for Fixed/Schedule worlds: from BASE, repeatedly add the cheapest candidate (lowest node
   tier, then index) while `TechTier::from_rung(rung(mask | node, cap, bio)) <= t`; stop when nothing fits. Gives crafting, built
   facts (s01 `BuiltFacts.tech`) and compute a consistent node set; invariant `from_rung(rung(tier_mask(t))) == t` when the body
   allows it.
6. Calibration harness (as s04 7-7): distributions over many seeds of time-to-rung, falls per epoch, peak rung; soft bands as
   tests. Until calibrated, Chronicle mode is opt-in.

D - status, sides, law:
1. [NEW] **Culture packs** per culture (language/faith of the province, s04 B.2): estates, ranks, titles, sign sets, offences,
   punishments, judges, levy rules, politeness.
2. [NEW] **Status as a derived value** recomputed on occupation/rank/income change, emitting `StatusChanged`; perception sees only
   the signs.
3. [NEW] **Law as a process**: `consequences` becomes a schedule of world events (report, guard arrival, search with real guard
   persons moving), each step conditional on the actors' decisions (a witness may stay silent - his controller decides), with
   capture and trial as acts (s12/s13). The closed-form timings stay as the Statistical-tier shortcut.

E - muster, command, engagement:
1. [NEW] **Hierarchical muster** (E-1) and **order relay**: an order to All reaches sub-units through their leaders with per-hop
   delay and hearing loss (orders as information along the chain of command).
2. [NEW] **Engagement -> polity** through the polity effect list (single writer, s04 A.1).
3. [NEW] **Morale feedback**: address results and cohesion feed s07 fear/morale through the person state; no numbers reach agents.

F - service:
1. [NEW] **One `SocietyEngine`** owns PolityGeo, the political simulation (s04 8.1), `Civ` and the place index; `political_map` is
   a view of its state at a year, not a re-simulation.
2. [NEW] **Genesis for any tier and species** via household data packs and w1 3.17 origins; the "first life" special case is gone.
3. [NEW] **Place index**: per-settlement cached urban radius, round area and free wild cells; cell map for `point_at`.
