# World Engine — Architecture

Status: design, version 1. Scope: a from-scratch Rust rewrite of the world simulation as a **pure world engine**:
deterministic, seeded, typed, headless. No LLM, no prose generation, no book canon, no privileged actor.

Inputs to this document: the 22 subsystem specs in `spec/` (p1..p6 physics, s01..s13 simulation, w1..w3 world
integration). Each spec is the implementation contract for the crate(s) that list it below. Where two specs
disagree, section 12 of this document decides; where a spec and this document disagree about a *shared* type,
time base, id, RNG or event rule, this document wins.

Contents

1. Principles
2. Decisions at a glance
3. Workspace and crate list
4. Dependency DAG and layering rules
5. Foundation crate `we-core` (policies)
6. Foundation crate `we-core` (public type signatures)
7. Time, scheduler and level of detail
8. State model (no ECS), effects and events
9. Controller API and NPC choice
10. Data files, save format, CLI, JSON-lines API
11. Testing strategy
12. Cross-spec conflicts resolved, amendments, dropped parts
13. Build waves
14. Open questions

---

## 1. Principles

1. **One seed, one world.** Every fact is a pure function of `(seed, typed key)` or of logged events. Same
   seed, same config, same inputs give the same 128-bit world fingerprint on every platform.
2. **Order independence.** Random draws are addressed by key (entity + purpose + time), never taken from a
   shared sequential generator. Iteration is always in a defined order (sorted maps, sorted vectors).
3. **Oracles are pulled, integrators are ticked.** Stars, orbits, sky, tides, weather, the cataclysm schedule,
   planet geography, languages and names are closed-form or lazily generated functions of `(seed, place, time)`
   and need no stepping. Only stateful things (bodies, minds, economy, polities, hazard ledgers, fires, scenes)
   are advanced by the scheduler.
4. **Level of detail by observation.** Seconds near observed agents (scenes), minutes in an active settlement,
   closed-form daily summaries elsewhere, years for polities, ages for planets and the cosmos. An entity keeps
   one state struct across tiers; tier changes are explicit events.
5. **No guessed numbers.** A missing input is a typed `Gap`, reported once and logged, never replaced by a
   default invented at the call site.
6. **Truth and perception are different types.** Engine truth never reaches a controller. Agents (external or
   built-in) see only an `Observation` built from their own senses, memory and body, and act only through
   `Intent`.
7. **No privileged actor.** There is no hero. Any person can be driven by an external controller; all others are
   driven by the built-in policy through the same menu and the same judge.
8. **Plain data, explicit order.** State is plain serde structs in sorted tables. Systems are functions called
   in a fixed, documented order. No ECS framework, no global registries, no runtime plug-in discovery.
9. **Layered crates.** A crate depends only on crates of lower layers. Same-layer crates exchange data through
   `we-contracts` types passed as arguments.
10. **Society qualifies, physics forbids.** Laws and norms tag acts as offences; only body, physics and
    perception can make an act impossible (kept from the specs s11..s13).

---

## 2. Decisions at a glance

| Topic | Decision |
|---|---|
| Language / edition | Rust 2024, MSRV 1.85, `#![forbid(unsafe_code)]` in every crate |
| Workspace | 24 crates under `crates/`, prefix `we-`, eight build waves (0..7) |
| ECS | **No.** Sorted tables of plain structs (`we_core::store::Table`), systems are functions in a fixed pipeline |
| World clock | `Instant { minute: i64, ms: u16 }`; minute 0 = start of the timeline; 1 standard year = 525 600 minutes |
| Cosmic time | `f64` standard years for oracles; `CosmicTime` (double-double) inside the stars model |
| RNG | One scheme: BLAKE2b-128 key derivation over a canonical binary key encoding + counter-based 64-bit mixer. Splittable `Stream`, optional sequential `SeqRng` view. No `rand` crates |
| Python bit-compatibility | **Not a goal.** Structural, statistical and RNG-independent reference vectors are ported; hash-dependent golden vectors are regenerated |
| Float policy | `f64` physics, integers for every accumulated or persisted quantity (minutes, ms, kcal, ml, permille, money). Transcendentals only through `we_core::math` (pure-Rust `libm`). No FMA, no fast-math |
| Hash / fingerprint | BLAKE2b-128 over canonical JSON (sorted keys, shortest round-trip floats, no NaN) |
| Event log | Append-only, hash-chained rows; snapshots, kept save points, branches (rollback never deletes) |
| Storage backend | `EventStore` trait: in-memory store and a directory store (JSON-lines segments + anchor file). No SQLite |
| Serialization | serde everywhere; JSON for saves, config, data tables and the wire API |
| Errors | One `thiserror` enum per crate; `Gap`/`Known<T>` for missing data; no panics on data paths |
| Config | Typed, immutable structs with spec defaults; `Option` fields mean "undecided, produces a Gap" |
| Controllers | `attach(person)` -> `observe` -> `submit(intent)`; the engine never waits, a silent controller defers to the NPC policy |
| Scenes | Run in place on the world state (no world copy, no merge); opened automatically when fine resolution matters |
| Book canon | Dropped. The Wanderer / WorldLaws / anchoring / star-tube mechanics of s02 are not implemented, with no feature flag (DECISIONS.md 2) |
| Prose | None. Every output is typed data; rendering to any language is a client concern outside the workspace |
| Parallelism | Single-threaded by default; results must not depend on thread count. `rayon` may be added later behind a feature for ordered parallel maps only |

Allowed external crates (whole workspace): `serde` (+derive), `serde_json`, `thiserror`, `blake2`, `libm`,
`smallvec`, `indexmap` (only where insertion order is the specified order), `clap` (CLI only), `proptest`
(dev only). `petgraph` is not needed (kinship uses bounded BFS over two adjacency maps). `blake2` and `libm`
are the two additions to the suggested list: the first gives one audited hash for RNG keys, the log chain and
fingerprints; the second gives bit-identical `sin/cos/exp/ln/pow` on every platform.

---

## 3. Workspace and crate list

~~~text
world-engine/
  Cargo.toml              workspace: members = ["crates/*"], shared [workspace.dependencies], [workspace.lints]
  ARCHITECTURE.md
  spec/                   subsystem specs (read-only input)
  crates/
    README.md
    we-core/              wave 0   foundation
    we-contracts/         wave 1   shared vocabulary
    we-astro/             wave 1   stars + orbits
    we-sky/               wave 1   clock, calendar, sun and moons, tides, sky light, weather
    we-checks/            wave 1   dice, capacities, checks, contests, combat kernel, saves, persuasion
    we-names/             wave 1   languages and names
    we-planet/            wave 1   planet generation and surface queries
    we-laws/              wave 1   laws, kinds and things as data: the general kernel
    we-cosmos/            wave 2   address tree, planet service, life and species, system assembly
    we-body/              wave 2   physiology
    we-perception/        wave 2   senses and the knowledge ledger
    we-environ/           wave 2   environment at a point, terrain patch, fire, materials and buildings
    we-fight/             wave 2   one combat moment
    we-acts/              wave 2   universal action pipeline
    we-society/           wave 3   political map, history, kinship, groups, law, muster
    we-mind/              wave 3   mind, person economy and ties, agency
    we-space/             wave 3   places, routes, whereabouts, arenas, crowds, items
    we-hazards/           wave 3   cataclysm schedule + local daily hazards and consequences
    we-sim/               wave 4   world state, persons, world-level actions, daily life
    we-acts-material/     wave 4   action families A (food, body care, craft, trades, elements, land and animals)
    we-acts-social/       wave 4   action families B (violence, motion, knowledge, exchange, talk, play/art/faith)
    we-links/             wave 5   scene context and cross-subsystem scene systems
    we-world/             wave 6   scene loop, scheduler, controller API, persistence: the facade
    we-cli/               wave 7   `we` binary: CLI and headless JSON-lines server
  laws/                   the shipped formulas, book of laws and things (JSON), read at run time by `we laws`; not in
                          the data stamp; `we new` describes library, book and matter to the new world (DECISIONS.md 108)
  data/                   optional runtime data packs (large tables, name bank); small tables live in each crate
~~~

One responsibility per crate. "Specs" are the files in `spec/` the crate must implement; a section range means
only that part. LoC is the readers' estimate of the Rust size.

| # | Crate | Wave | Responsibility | Specs | Depends on (workspace) | LoC |
|---|---|---|---|---|---|---|
| 1 | `we-core` | 0 | Ids, time, keyed RNG, math and float policy, units, geo, universal scales, gaps, errors, canonical serialization and fingerprints, event log, record and ledger, tables, scheduler primitives, config and data helpers | s02 (2.1-2.4, 3.1-3.3, record and ledger tests of 6), s01 (2, 3.19 rules, 3.20) | - | 5 500 |
| 2 | `we-contracts` | 1 | Shared vocabulary: records, closed scales, port traits, `WorldConfig`, `GenesisSpec`, the controller types (`Observation`, `Intent`, `Controller`), aggregate consistency checks, the numbers of the physical laws (`laws`) and described things (`matter`, both DECISIONS.md 70), matter as a record: a lump of substances and the ledger of matter (`lump`), what things are made of (`makeup`), the card of a kind of animal, the food web and the beasts given to the Earth (`animals`) (DECISIONS.md 108, 113, 138). No simulation logic | s01 | core | 4 200 |
| 3 | `we-astro` | 1 | `stars`: cosmology, stellar evolution, galaxy census, transients, radiation, eras, night sky. `orbits`: elements, secular theory, system generator, small bodies, encounters, collisions, optional N-body | p1, p2 | core | 8 200 |
| 4 | `we-sky` | 1 | `system`: spin, moons, calendar. `sky`: sun and moon positions, light state, insolation, illuminance. `tides`. `weather`: climate-driven hourly/daily/monthly weather and storms. One calendar for all of it | p3, p4, p6 (3.17) | core | 6 900 |
| 5 | `we-checks` | 1 | Keyed dice, reference body tables, capacities, d100 target and degrees, opposed checks and contests, combat kernel, saves, persuasion, typed observation of outcomes, approximate quantities for a glance estimate | p6 (all but 3.17), s05 (3.12 approximate quantities) | core | 4 300 |
| 6 | `we-names` | 1 | Procedural proto-languages and daughters, word and name generation, optional real-name bank, orthography and inflection plugins, name registry | s05 (all but the approximate quantities of 3.12) | core | 3 800 |
| 7 | `we-planet` | 1 | Star/body/interior/atmosphere records, icosphere grid, plates, relief, sea level, erosion, climate, hydrology, biomes, resources, sub-cell sampling, channel geometry, validation, fingerprint | s03 (planet half: 2.1-2.7, 3.1-3.25, 4.1) | core | 5 000 |
| 8 | `we-cosmos` | 2 | `address`: implicit address tree, fixed-point positions, planet refs. `service`: far cards, planet cache, life windows, conditions. `life`: minds per epoch, species, biosphere, bodies by age, capability gates. `assembly`: one consistent `PlanetModel` (host star -> orbit system -> planet -> sky system -> weather engine). No `wanderer` feature: trajectory and tube are dropped (DECISIONS.md 2) | s02 (2.6, 3.5, 3.8, 3.9), s03 (life half: 2.8, 3.26-3.36, 4.2) | core, contracts, astro, sky, planet | 4 500 |
| 9 | `we-body` | 2 | One organism: generation, needs, reserves, exertion, thermal, immersion, wounds and bleeding, healing, illness, substances, arousal and pain, capability read-outs, animals | s06 | core, contracts, checks | 9 500 |
| 10 | `we-perception` | 2 | `senses`: five channels at discrete levels, attention, bearing, recognition, labels, language understanding. `knowledge`: sealed per-agent ledger, forgetting, telling, rumor, experiments, `AgentPort` | s08 | core, contracts, checks | 6 500 |
| 11 | `we-environ` | 2 | Environment at a point (light, water, snow, footing), 41x41 terrain patch, fire (wildland, sources, compartment, smoke, burn dose), materials table, construction choice, dwelling physics, household stock, what happens when two described things meet (`contact`, DECISIONS.md 70) | s09 (2.7-2.10, 3.2, 3.3, 3.16, 3.17, 3.19), s10 (4.1) | core, contracts, checks, sky, planet | 6 500 |
| 12 | `we-fight` | 2 | Resolve one combat moment for all fighters at once (11 phases, 24 moves), behind `FightPorts` | s10 (2.8, 5, 6.3) | core, contracts, checks | 3 000 |
| 13 | `we-acts` | 2 | Universal action pipeline: 65 primitives, decompose, judge, cost, outcome, processes, traces, notice, offer; `ActFamily` trait | s11 | core, contracts, checks | 3 200 |
| 14 | `we-society` | 3 | Political map, province-level history, block simulator, kinship, groups; sides, status, law, muster, command, engagement, households and homes | s04, s01 (3.14), w1 (3.22-3.24 as the interim source for the pending parts of s04) | core, contracts, names | 7 500 |
| 15 | `we-mind` | 3 | Traits, skills, mood, stress, memory of events, morale; wallet, work, household, obligations, exchange, ties, languages, literacy; schedule windows and utility choice | s07 | core, contracts, checks, body, perception | 6 500 |
| 16 | `we-space` | 3 | Place graph, doors, routing, trips, whereabouts, public places, transport, residents, arena geometry, formations, pursuit, crowds, zones, place view, item registry | s09 (2.1-2.6, 3.0, 3.1, 3.4-3.15, 3.18) | core, contracts, checks, body, environ | 8 000 |
| 17 | `we-hazards` | 3 | `cataclysm`: lazy tiered schedule of rare disasters, causal chains, point hazard, signs, glacial baseline. `local`: daily settlement hazards, consequence engine, cues. Shared `physics` module | p5, s10 (2.1-2.6, 3, 6.1) | core, contracts, checks, planet, sky, environ | 6 300 |
| 18 | `we-sim` | 4 | `WorldState` and the `Person` aggregate, world-level action pipeline, NPC queue, daily upkeep pipeline, origin, homes, gear, polity and law bridges, work, languages, sky and weather glue, wide hazards, the life of the open country around a site (`wild`), the remains of the dead, people and animals (`remains`, DECISIONS.md 112), state snapshot and fingerprint | w1 (all but 3.3 master loop, 3.32 save points, 3.33, 3.34), s10 (2.7, 4.2-4.8, 6.2) | core, contracts, checks, names, planet, sky, cosmos, body, perception, environ, acts, society, mind, space, hazards | 11 500 |
| 19 | `we-acts-material` | 4 | Families food, body care, craft, trades, elements, land and animals; land store and its daily tick | s12 | core, contracts, checks, sky, cosmos, body, environ, acts, space | 11 000 |
| 20 | `we-acts-social` | 4 | Families violence, motion, knowledge, things and exchange, talk and society, play/art/faith | s13 | core, contracts, checks, names, body, perception, fight, acts, society, mind, space | 9 500 |
| 21 | `we-links` | 5 | `Scene` context and the ordered scene systems: fire, hazards in scenes, space, perception, society, body, fight ports and morale, touch and hands, creatures, rumor (the process runner and the fire, water, earth and item ports of a scene: deleted 2026-12-29, never reached by a running world) | w2 | contracts, checks, sky, planet, cosmos, body, perception, environ, fight, acts, society, mind, space, hazards, sim | 9 500 |
| 22 | `we-world` | 6 | `Engine` facade: genesis, master clock loop and LOD scheduler, scene assembly and moment loop, observation and menu, intent validation, family dispatcher, controller sessions, NPC policy, save points and rollback, the host that runs every lump of matter by the described book (`matter`, with `matter/air` for what lies around it and `matter/acts` for what acts do to it, DECISIONS.md 111, 114) | w3, w1 (3.2, 3.3, 3.32, 4.1), w2 (3.14) | contracts, checks, names, sky, planet, cosmos, body, perception, environ, fight, acts, society, mind, space, hazards, sim, acts-material, acts-social, links, laws | 9 500 |
| 23 | `we-cli` | 7 | `we` binary: `new`, `run`, `inspect`, `observe`, `serve` (JSON-lines), `verify`, `rollback`, `config`, `laws` | section 10 of this document | core, contracts, laws, world | 1 500 |
| 24 | `we-laws` | 1 | Laws, kinds and things as data; the code is a general kernel: formula language with units, library of formulas, books and described things with every refusal, and a world of placed things that is stepped in whole grains and in which signals travel (3.2) | DECISIONS.md 72 to 75 | core | 26 300 |

Total about 150 000 lines. The count is four above the 12..20 target on purpose: four crates are already near
10 000 lines, and every further merge would either exceed what one implementation agent can hold or serialize
work that can run in parallel.

### 3.1 `we-planet` cell columns (as built, `we_planet::Columns`)

`Columns` (crates/we-planet/src/planet.rs) is a struct of arrays, one entry per icosphere cell, part of the
fingerprinted `PlanetData` (s03 3.25). Rounding is part of the stored model (s03 3.20). The s03 sketch columns
are kept, with these changes:

* **Renamed solstice columns** (s03 7.5): `t_north_summer_c` (declination +obliquity, Python `t_jul_c`) and
  `t_south_summer_c` (declination -obliquity, Python `t_jan_c`).
* **[NEW] columns**: `t_month_c: [f64; 12]` (monthly mean temperatures, C, s03 8.5), `precip_share: [f64; 12]`
  (share of annual precipitation per month, s03 8.5), `npp_g_m2_y` (net primary productivity, g m-2 yr-1,
  s03 8.6), `soil_texture: SoilTexture` and `soil_depth_m` (s03 8.7), `endorheic: bool` (cell belongs to a
  closed basin).

Full field list: `elev_m`, `surface_m`, `sea`, `ice`, `wetland`, `sea_id`, `land_id`, `lake`, `river`, `next`,
`flow_km3y`, `plate`, `continental`, `boundary`, `boundary_dist`, `volcano`, `t_mean_c`, `t_north_summer_c`,
`t_south_summer_c`, `t_month_c`, `precip_share`, `precip_mm`, `pet_mm`, `runoff_mm`, `wind_u`, `wind_v`, `biome`,
`res` (nine columns indexed by `Resource`), `npp_g_m2_y`, `soil_texture`, `soil_depth_m`, `endorheic`,
`hills_m`, `sea_salt`.

### 3.2 The running world of `we-laws` (as built, `we_laws::run`)

`World` holds placed things under one book (DECISIONS.md 72 to 75; how to write a book: `laws/GUIDE.md`). It is no part of `WorldState`: the matter
of the world is stored as lumps (`we_contracts::lump`), and `we_world::matter` puts one into a small `World` of its own, runs it to now and takes it out again (DECISIONS.md 111). A fire is one such `World` with several lumps in it, the thing `fire` of `laws/matter.json` (122).
Time is whole ms since its start (`Ms`).

| Module of `run/` | Job |
|---|---|
| `grains` | whole numbers of 192 bits, 2^-64 J and 2^-100 kg; what does not fit is an error with the name of the store |
| `store` | the table of stores, states and accounts, and what is in them |
| `place` | nodes, links and references; a described thing becomes part of the world; what has a speed gets a place |
| `motion` | what moves, what resists a push, and the energy of motion, which has no store and is counted in the sums |
| `gauge` | what an expression reads at a place, on plain numbers and on lines with an error band |
| `bind` | which law acts where: `build` one law at one place, `scope` its names, `acts` its actions, `push` its pushes and what mass takes along (height, motion), `draft` all of it before its accounts are opened, `conditions` its comparisons, `islands` what is stepped together and in which order it is solved, `ways` between which nodes lasting signals go while somebody moves |
| `step` | one step of one island: `eval` conditions and rates, `solve` ROS2 with an error estimate, `shares` how much of each law is done if a store runs out, `impulse` pushes and moved mass into speeds and work, `heat` the last heat of an empty node, `post` amounts into grains, `stretch` and `locate` the first ms at which a condition changes; `sends` what a row sends, whether it changes too much in the step to be told at its end, and whether somebody who is heard or hears goes too far in the step; its `mod.rs` length, dates, events and the budget of steps |
| `signal` | what is sent and arrives later: `wave` a carrier made ready (time on the way, what is felt), `path` from sender to hearer, `tell` who hears of it, `arrive` what it does there, `seen` what is felt at a distance; its `mod.rs` what is in the air, on its way and heard |
| `world` | the front door: place, run, look; it takes steps and arrivals in the order of time |
| `hand` | what comes from outside: give, set |
| `host` | a world that a host drives: rooms, and what lies around in them (`tell`, `tell_around`) |
| `lot` | stuff with its heat, states and age outside of any world: `take` a share of a node, `pour` it into another, `place_lot` a thing made of it |
| `ask` | questions that change nothing: what a word is now, what a thing wakes, why a law rests |
| `save` | the world as text (format 3); everything but the look-ahead and the list of events |
| `open` | a world from its text, or why it cannot be one |
| `save_signals` | the signals in that text, and whether they fit the book and the laws |
| `books` | what is there in all, and what the outside gave and took |


---

## 4. Dependency DAG and layering rules

~~~text
layer 7  CLI / server      we-cli
layer 6  world facade      we-world
layer 5  scene systems     we-links
layer 4  integration       we-sim            we-acts-material     we-acts-social
layer 3  society / people  we-society   we-mind   we-space   we-hazards
layer 2  planet / life /   we-cosmos   we-body   we-perception   we-environ   we-fight   we-acts
         body / actions
layer 1  physics / vocab   we-contracts   we-astro   we-sky   we-checks   we-names   we-planet   we-laws
layer 0  foundation        we-core
~~~

Edges (each crate also depends on `we-core`):

~~~text
we-contracts     ->
we-astro         ->
we-sky           ->
we-checks        ->
we-names         ->
we-planet        ->
we-laws          ->
we-cosmos        -> contracts, astro, sky, planet
we-body          -> contracts, checks
we-perception    -> contracts, checks
we-environ       -> contracts, checks, sky, planet
we-fight         -> contracts, checks
we-acts          -> contracts, checks
we-society       -> contracts, names
we-mind          -> contracts, checks, body, perception
we-space         -> contracts, checks, body, environ
we-hazards       -> contracts, checks, body, planet, sky, environ
we-sim           -> contracts, checks, names, planet, sky, cosmos, body, perception, environ, acts,
                    society, mind, space, hazards
we-acts-material -> contracts, checks, sky, cosmos, body, environ, acts, space
we-acts-social   -> contracts, checks, names, body, perception, fight, acts, society, mind, space
we-links         -> contracts, checks, sky, planet, cosmos, body, perception, environ, fight, acts,
                    society, mind, space, hazards, sim
we-world         -> contracts, checks, names, sky, planet, cosmos, body, perception, environ, fight, acts,
                    society, mind, space, hazards, sim, acts-material, acts-social, links, laws
we-cli           -> contracts, laws, world
~~~

Rules:

1. **Acyclic and layered.** A crate may depend only on crates of a strictly lower layer that are listed above.
   Adding an edge is an architecture change (edit this file first). The lists hold normal dependencies only: a
   dev-dependency, used by tests alone (`we-society` on `we-planet` and `we-cosmos`), is not an edge.
2. **Same-layer crates never see each other.** What one needs from the other arrives as a plain
   `we-contracts` value built by an upper layer (for example `BodyEnv` for the body is built in `we-sim` /
   `we-links` from weather, sky, fire and place; `ActorFacts` for an action family is built in `we-world`).
3. **Upward calls go through traits owned by the lower crate.** Examples: `FightPorts` (declared in
   contracts, used by `we-fight`, implemented in `we-links`), `ActFamily` (declared in `we-acts`,
   implemented in the family crates, registered in `we-world`), `ActExecutor` (declared in `we-sim`,
   used by scenes for daily verbs).
4. **Layer 1 physics crates take plain numbers.** `we-astro`, `we-sky`, `we-checks`, `we-names`,
   `we-planet` and `we-laws` do not know `we-contracts`; adapters live in `we-cosmos` and above.
5. **Mechanics live in the lowest crate that has the data.** A formula used by two crates of the same layer
   is duplicated only if both are in wave 1 (for example the saturation vapour pressure in planet and
   weather); from layer 2 up, reuse the lower crate. Example: the approximate-quantity bands of s05 3.12
   (`round_sig`, `ApproxBand`, handfuls) are meant for perception, so they live in `we_checks::approx`,
   which we-perception can call over its existing `checks` edge (requests/we-names.md 1). we-names does
   not use them, so no `we-names -> we-checks` edge exists (it would join two layer-1 crates, rule 2).
   The module has no production caller yet, only tests: no percept carries an approximate count. The glance
   estimate of s05 section 8 item 12 is OPEN in requests/we-names.md.
6. **One writer per store.** Each table of `WorldState` names the crate whose functions may mutate it;
   everybody else sends typed `Effect`s (section 8).

---

## 5. Foundation crate `we-core`: policies

Every other crate compiles against `we-core`. It contains no simulation rule. It fixes the things that must
be identical everywhere.

### 5.1 Identifiers

* All ids are typed newtypes; no string ids in state. Entity ids are `u64`, dense indices are `u32`.
* An entity id is either **derived** (63-bit keyed hash of a natural key, top bit 0: stable no matter in which
  order entities are materialised; used for everything a generator can re-derive: residents of a building,
  ancestors, mustered soldiers, generated places and doors) or **allocated** (top bit 1, from a per-kind
  counter stored in the world state; used for things created by play: items made, wounds, processes, scenes).
  Allocation happens only inside ordered effect application, so it is deterministic.
* Core declares the ids every layer shares (`PersonId`, `CreatureId`, `ActorId`, `ItemId`, `PlaceId`,
  `SceneId`, `ProcessId`, `GroupId`, `CellId`, `ProvinceId`, `PolityId`, `SiteId`, `PlanetId`,
  `EventSeq`). Subsystem ids (`WoundId`, `DoorId`, `LanguageId`, `SpeciesId`, `StormId`...) are declared
  where they are owned with the same `define_id!` macro.
* Text form `<tag>_<16 hex>` (for example `p_00c3...`), used in logs, JSON and the CLI. World ids never
  appear inside an `Observation` (section 9).
* Settlement identity is `SiteId { cell, nth }` (tier-independent, w1 8.2); the per-map dense index is a view.
* `PlanetId` is the 63-bit hash of the full 5-level address path (fixes the non-unique planet id of s02 7.14).

### 5.2 Time base and units

* World clock: `Instant { minute: i64, ms: u16 }`. Minute 0 is the start of the timeline; the whole timeline
  of 1e13 standard years fits in `i64` minutes. `MINUTES_PER_YEAR = 525_600` is the **standard year**, the
  unit of ages, lifespans and timeline years. A planet's own year and day come from `we-sky` and are never
  assumed to be 365 x 24 h.
* Durations: `Span` in integer milliseconds. Scenes think in `f64` seconds *relative to the moment start*;
  the absolute time of anything stored or logged is an `Instant`. No absolute `f64` seconds anywhere (the
  Python epoch trick of w1 3.1 disappears).
* Oracle time bases are derived, never stored: `Epoch { origin }` (the world's genesis instant) converts an
  `Instant` to seconds since epoch (sky, tides), hours since epoch (weather), Julian years since epoch
  (orbits), standard years since timeline start (stars, cosmos, society). Differences from the epoch are
  exact in `f64` for the whole playable range.
* Local time: `DayClock` gives local day index and local minute from the planet's solar day and the
  longitude of the *site concerned* (not of a global focus; fixes w1 7.12). The site keeps the exact length and shift of its day (`we_sim` `SiteDay`, DECISIONS 96); `day_minutes` is a rounded scale and is never added to an instant. Schedules use "standard minutes"
  (1440 per local day) through `LocalTime::to_std`.
* SI units inside all math: metres, seconds, kilograms, kelvin, pascal, watt, joule. Boundary types use the
  `units` newtypes where a mix-up is plausible (`Kelvin` vs `Celsius`, `Compass` vs math angle, `Lux`,
  `Decibel`). Angles at boundaries are degrees; `Compass` is 0 = north, 90 = east, clockwise (s01 2).
* Integer state units: `Money` (minor units), `Kcal`, `Ml`, `Permille`. They are integers so the
  fingerprint never depends on float rounding of an accumulator.

### 5.3 Deterministic RNG

One scheme replaces the six found in the Python code (BLAKE2b over JSON, SHA-256 dice, SHA-256 label seeds,
Mersenne Twister streams, the 3-multiply mixer, SplitMix64).

* **Key derivation (splittable).** A `Stream` is a 128-bit key. `Stream::root(seed)` is the world stream;
  `stream.domain(D)` and `stream.sub(part)` derive children with keyed BLAKE2b-128 over a canonical,
  self-delimiting binary encoding of the part (tag byte, little-endian fixed-width integers, length-prefixed
  UTF-8, nested sequences). No JSON, no float formatting. Floats are not key parts; a caller that truly needs
  one wraps the bit pattern in `F64Bits`.
* **Counter-based draws.** Draw number `i` of a stream is
  `mix64(mix64(k0 ^ i * 0x9E3779B97F4A7C15) ^ k1)` with the SplitMix64 finalizer as `mix64`. No state, no
  ordering: `stream.u64_at(i)`. One-shot keyed draws are `stream.sub(part).u64_at(0)`.
* **Address every draw by entity and purpose.** The convention for a key is
  `root.domain("crate.purpose").sub((entity ids..., time index, slot))`. Hot loops (the yearly province
  model of s04) derive the stream once per year and channel and then use `u64_at(entity)`.
* **Sequential view.** `SeqRng { key, n }` is a counter over one stream for algorithms with a fixed draw
  order (planet generation, language generation, the wild-patch scene). Its state is two numbers, so it
  snapshots and resumes exactly. Draw-order discipline of s03 3.1 stays: draw unconditionally in the listed
  order, then apply overrides.
* **Distributions** are part of the contract (same uniforms -> same value everywhere): `unit` in [0,1) from
  the top 53 bits, unbiased `below(n)` by rejection over the counter, normal by inverse CDF (Acklam plus one
  Halley step; one uniform per deviate, no cached pair), exponential, Poisson (inverse CDF up to lambda 30,
  PTRS above), gamma, beta, weighted pick, Fisher-Yates shuffle, `die(sides)`.
* **Domains** are `&'static str` constants named `"<crate>.<purpose>"`; every crate exports
  `pub const DOMAINS: &[Domain]`; a workspace test in `we-world` asserts global uniqueness. Domain names
  and the key layout of each draw are part of the save format; 10.2 says which format number a change bumps.
* `RNG_VERSION` is stored in every save. Changing the encoding, the mixer or a distribution algorithm bumps it.
* Dice of p6 (`d100`, advantage, initiative) are built on this scheme in `we-checks`; the SHA-256 dice,
  HMAC seals and their golden vectors are not ported.

### 5.4 Fixed versus float math

* **Integers** for: the clock, every accumulator that is persisted (needs anchors, reserves in kcal and ml,
  money, stock counts, tie scales, mood, skill levels, permille shares used in equality checks), ids, counters.
* **`f64`** for physics and geometry. `f32` is not used in state.
* **Cosmic positions** are fixed point (`i128`, 1 unit = 1e-6 light year) inside `we-cosmos`; absolute
  `f64` coordinates are never formed (fixes s02 7.1).
* **Bit-reproducible floats.** IEEE `+ - * / sqrt` are deterministic on every supported target; everything
  else (`sin cos tan atan2 exp ln log10 pow cbrt hypot erf`) must be called through `we_core::math`, which
  wraps the pure-Rust `libm`. The workspace clippy config lists `f64::sin` and friends under
  `disallowed-methods`, and `std::collections::HashMap/HashSet` under `disallowed-types` (allowed only in
  caches that never influence results, with a local `#[allow]` and a comment).
* No `mul_add`, no `-C target-feature=+fma` assumptions, no parallel float reductions. Long sums use
  `sum_neumaier`. Iteration order is always defined.
* Rounding: `round_half_even` wherever a spec says "round"; `div_floor` for Python `//`. Round only where
  the spec rounds (targets, stored body fields, confidences) and at serialization of golden files.
* Public numeric inputs are validated finite at crate boundaries (`math::finite`); NaN never enters state.

### 5.5 Event log, snapshots, replay

* Every state change of consequence is an **event**: a typed payload (`EventPayload` with a static kind
  string `"<crate>.<name>"`) wrapped in an envelope (instant, scope, actor, place, cause). Systems write into
  an `EventBuf`; the driver commits the buffer in deterministic order as rows of the **record**.
* The record is append-only and hash-chained: `hash = BLAKE2b-128(prev_hash || canonical_json(row))`. A head
  anchor is stored outside the log (tmp file, fsync, rename). Hashes are over uncompressed canonical JSON
  (fixes s02 7.3 and 7.4).
* Snapshots: one current snapshot (replaceable) and any number of **kept** snapshots (save points,
  immutable). Rollback appends a `Branch` row and a `Snapshot` row; nothing is deleted; `on_line(seq)` tells
  whether a row belongs to the live branch. Checkpoints are keyed `(scope, year, seq)` (fixes s02 7.2).
* Replay: `state(t) = nearest live snapshot + deterministic re-simulation`. Because all randomness is keyed
  and controller intents are logged as events, re-running from a snapshot with the logged intents reproduces
  the same fingerprint. `verify()` checks chain, anchor, snapshot hashes, branch targets and manifest.
* The **ledger** on top of the record (s02 3.3) remembers what generators cannot re-derive: permanent ids for
  promoted entities, aliases and merges, exact edits as 4-op JSON patches with revisions and idempotency
  keys, a forward-only seal, and rollups ("n changes happened in this scope between t0 and t1") for regions
  simulated coarsely. It is a pure reducer over ledger rows with incremental apply (fixes s02 7.9).
* Gaps and diagnostics are events too (`core.gap`), deduplicated per `(code, subject)`; they never reach
  an agent.

### 5.6 Errors

* Library code returns `Result<T, E>` with one `thiserror` enum per crate (`AstroError`, `BodyError`...).
  Variants name the offending field; no message strings carry meaning.
* Three kinds of "not ok" are kept apart: **invalid input** (programmer or data error: `Err`),
  **missing data** (`Gap`: the mechanic is skipped and the gap is logged), **refusal** (a legitimate
  in-world "no": a typed refusal code inside a normal `Ok` value, for example `Verdict`).
* `unwrap`/`expect`/indexing panics are allowed only in tests and for invariants proven a few lines above;
  `clippy::unwrap_used` is a warning in library code.

### 5.7 Serialization

* All state, config, events and wire types derive `Serialize` and `Deserialize`. Records follow the s01 3.1
  rules: `deny_unknown_fields`, sparse fields are `#[serde(default, skip_serializing_if = ...)]`, enums use
  `snake_case` English tags.
* Maps in serialized types are `BTreeMap` or `Table`. Ids serialize as their text form in JSON keys and as
  numbers in values.
* **Canonical JSON** (`canon`): compact, object keys sorted by code point, integers exact, floats as the
  shortest round-trip decimal, non-finite numbers rejected, `i128`/`u128` as decimal strings. It is the
  only input to hashes and fingerprints.
* Caches are never serialized and never change results (each cache has a "same result with cache off" test).

### 5.8 The ECS-or-not decision

Not an ECS. Reasons: (1) the specs describe pure functions over explicit state and a fixed order of systems,
and three of them list bugs that came from implicit ordering; (2) determinism and snapshotting are trivial for
sorted tables of serde structs and fragile for archetype storage; (3) there are few entity kinds (person,
creature, item, place, door, settlement, province, polity) with rich, mostly non-shared components, so an ECS
buys little; (4) level of detail means most entities are not in memory at all but re-derived from the seed plus
ledger overrides, which an ECS world does not model. Core therefore provides `Table<K, V>` (sorted, stable,
serde), `Dense<I, T>` (struct-of-arrays columns for cells and provinces) and `Lru` (bounded caches). The
struct of tables itself (`WorldState`) is defined in `we-sim` (section 8).

### 5.9 Scheduler primitives

Core owns only the vocabulary (`Lod`, `Cadence`, `Agenda`, `TickCtx`, `System`, fixed integration
boundaries). The policy (who gets which tier, the pipeline order) is in `we-world` and described in section 7.


---

## 6. Foundation crate `we-core`: public type signatures

This is the sketch the foundation implementer starts from. Unless noted, every public data type derives
`Clone, Debug, PartialEq, Serialize, Deserialize`; id and scalar newtypes also derive
`Copy, Eq, Ord, PartialOrd, Hash`. Function bodies, private fields and trait impl lists are abbreviated.
The detailed algorithms and test vectors for `record` and `ledger` are in spec s02 (3.2, 3.3, 6); where s02
describes SQLite tables, Russian tags, zlib-hashed blobs or Python JSON quirks, the rules of section 5 apply
instead.

~~~rust
//! we-core: foundation of the world engine. No simulation logic.
#![forbid(unsafe_code)]

pub mod id;      // typed ids, derivation, allocation
pub mod time;    // Instant, Span, Epoch, local time
pub mod rng;     // keyed splittable streams, distributions
pub mod math;    // deterministic f64 functions, rounding, solvers, special functions
pub mod units;   // boundary newtypes, integer state units
pub mod geo;     // lat/lon, sphere distance, bearings
pub mod scale;   // the few closed scales every layer shares
pub mod gap;     // Known<T>, Gap, GapLog
pub mod error;   // CoreError and shared error pieces
pub mod canon;   // canonical JSON, Hash128, Fingerprint, JSON patch
pub mod event;   // EventPayload, Event, EventBuf, EventSink
pub mod record;  // rows, EventStore (memory, directory), Record: chain, snapshots, branches, verify
pub mod ledger;  // permanent ids, exact edits, seal, rollups (pure reducer over record rows)
pub mod store;   // Table, Dense, Lru
pub mod sched;   // Lod, Cadence, Agenda, TickCtx, System
pub mod config;  // Validate, Provenance, ConfigError
pub mod data;    // embedded table loading (JSON, TSV), data hash
pub mod prelude; // re-exports of the names used everywhere

// ------------------------------------------------------------------------------------------------ id
pub mod id {
    /// The world seed. Everything random derives from it through rng::Stream::root.
    pub struct WorldSeed(pub u64);

    /// Implemented by every entity id newtype (generated by define_id!).
    pub trait RawId: Copy + Ord + core::hash::Hash + core::fmt::Debug {
        const TAG: &'static str;                  // text prefix, unique in the workspace: "p", "c", "t", ...
        fn raw(self) -> u64;
        fn from_raw(raw: u64) -> Self;
        fn is_derived(self) -> bool { self.raw() >> 63 == 0 }
    }

    /// define_id!(PersonId, "p");  generates the newtype, RawId, rng::KeyPart,
    /// Display/FromStr as "p_<16 lowercase hex>", serde (number in values, text form in map keys).
    #[macro_export]
    macro_rules! define_id { ($(#[$m:meta])* $name:ident, $tag:literal) => { /* ... */ }; }

    /// define_dense_id!(CellId);  u32 index newtype implementing store::DenseId and rng::KeyPart.
    #[macro_export]
    macro_rules! define_dense_id { ($(#[$m:meta])* $name:ident) => { /* ... */ }; }

    define_id!(PersonId, "p");      // a sapient individual
    define_id!(CreatureId, "c");    // a non-sapient animal
    define_id!(ItemId, "t");        // a thing
    define_id!(PlaceId, "a");       // a node of a settlement place graph (an address)
    define_id!(SceneId, "sc");
    define_id!(ProcessId, "pr");    // a long action in progress
    define_id!(GroupId, "g");       // a social group or military unit
    define_id!(PlanetId, "w");      // hash of the full address path of a planet

    define_dense_id!(CellId);       // planet grid cell (stable for a given subdivision)
    define_dense_id!(ProvinceId);
    define_dense_id!(PolityId);     // a state; never reused

    /// Tier-independent identity of a settlement: planet cell + ordinal inside the cell.
    pub struct SiteId { pub cell: CellId, pub nth: u16 }

    /// Anything that can act: persons and creatures share one ordered id space (persons first).
    pub enum ActorId { Person(PersonId), Creature(CreatureId) }

    /// Row number in the record. 1, 2, 3, ... without gaps.
    pub struct EventSeq(pub u64);

    /// Derived id: 63-bit keyed hash of a natural key. Stable, independent of creation order.
    pub fn derive_id<I: RawId>(stream: crate::rng::Stream, natural: impl crate::rng::KeyPart) -> I;

    /// Allocated ids: per-TAG counters, top bit set. Part of the world state.
    #[derive(Default)]
    pub struct IdAlloc { /* counters: BTreeMap<String, u64> */ }
    impl IdAlloc {
        pub fn alloc<I: RawId>(&mut self) -> I;
        pub fn peek<I: RawId>(&self) -> I;
    }
}

// ---------------------------------------------------------------------------------------------- time
pub mod time {
    pub const MS_PER_SECOND: i64 = 1_000;
    pub const MS_PER_MINUTE: i64 = 60_000;
    pub const MINUTES_PER_HOUR: i64 = 60;
    pub const STD_DAY_MINUTES: i64 = 1_440;
    pub const MINUTES_PER_YEAR: i64 = 525_600;            // the standard year
    pub const SECONDS_PER_YEAR: f64 = 31_536_000.0;
    pub const JULIAN_YEAR_SECONDS: f64 = 31_557_600.0;
    pub const TIMELINE_END_YEARS: f64 = 1.0e13;

    /// Whole minutes since the start of the timeline.
    pub struct Minute(pub i64);
    impl Minute {
        pub fn year(self) -> i64;                          // div_euclid(MINUTES_PER_YEAR)
        pub fn years_f64(self) -> f64;
        pub fn from_years_ceil(years: f64) -> Result<Minute, TimeError>;
    }

    /// A point on the world clock. Total order. ms is always in 0..60_000.
    pub struct Instant { minute: i64, ms: u16 }
    impl Instant {
        pub const ZERO: Instant;
        pub fn new(minute: i64, ms: u16) -> Result<Instant, TimeError>;
        pub fn from_minute(m: Minute) -> Instant;
        pub fn minute(self) -> Minute;
        pub fn ms_in_minute(self) -> u16;
        pub fn floor_minute(self) -> Instant;
        pub fn checked_add(self, d: Span) -> Option<Instant>;
        pub fn saturating_add(self, d: Span) -> Instant;
        pub fn since(self, earlier: Instant) -> Span;     // exact, may be negative
        pub fn years_f64(self) -> f64;                    // standard years since timeline start
    }

    /// Signed duration in milliseconds.
    pub struct Span(pub i64);
    impl Span {
        pub const ZERO: Span;
        pub fn ms(n: i64) -> Span;
        pub fn seconds(n: i64) -> Span;
        pub fn minutes(n: i64) -> Span;
        pub fn hours(n: i64) -> Span;
        pub fn std_days(n: i64) -> Span;
        pub fn years(n: i64) -> Option<Span>;              // standard years; checked (= checked_years)
        pub fn saturating_years(n: i64) -> Span;           // clamps at about +-2.9e8 years
        pub fn from_seconds_f64(s: f64) -> Result<Span, TimeError>;   // round half even to ms
        pub fn as_seconds_f64(self) -> f64;
        pub fn as_minutes_floor(self) -> i64;
        pub fn as_minutes_ceil(self) -> i64;
    }

    /// The world's reference instant: t = 0 for sky, tides, weather and orbits.
    pub struct Epoch { pub origin: Instant }
    impl Epoch {
        pub fn seconds(&self, at: Instant) -> f64;         // exact difference, then f64
        pub fn hours(&self, at: Instant) -> f64;
        pub fn hour_index(&self, at: Instant) -> i64;      // floor
        pub fn std_years(&self, at: Instant) -> f64;
        pub fn julian_years(&self, at: Instant) -> f64;
        pub fn instant_at_seconds(&self, t_s: f64) -> Result<Instant, TimeError>;
    }

    /// Double-double cosmic time in standard years, for the stars model far beyond the world clock.
    pub struct CosmicTime { pub hi: f64, pub lo: f64 }
    impl CosmicTime {
        pub fn from_years(y: f64) -> CosmicTime;
        pub fn from_instant(at: Instant) -> CosmicTime;
        pub fn add_years(self, dy: f64) -> CosmicTime;     // exact two-sum
        pub fn years(self) -> f64;
    }

    /// Local solar time of one site on one planet.
    pub struct DayClock { pub epoch: Instant, pub solar_day: Span, pub lon_deg: f64 }
    pub struct LocalDay(pub i64);
    pub struct LocalTime { pub day: LocalDay, pub minute: u32, pub day_minutes: u32 }
    impl DayClock {
        pub fn new(epoch: Instant, solar_day: Span, lon_deg: f64) -> Result<DayClock, TimeError>;
        pub fn day_minutes(&self) -> u32;                  // max(1, round(solar_day in minutes)); to_std scale only
        pub fn offset_ms(&self) -> i64;                    // round_half_even(lon/360 * solar_day ms)
        pub fn local(&self, at: Instant) -> LocalTime;     // exact ms: day = t div solar_day, minute = (t mod solar_day)/60000
        pub fn day_start(&self, day: LocalDay) -> Instant; // exact ms: epoch + day * solar_day - offset
        pub fn ledger_minute(&self, at: Instant) -> i64;  // nominal grid of the hazard ledger: day * day_minutes + minute
        pub fn ledger_instant(&self, m: i64) -> Instant;  // its way back; a minute past the end of a day belongs to the next days
        /// Start instants of every local day in (from, to]. The fixed integration boundaries of daily systems.
        pub fn days_between(&self, from: Instant, to: Instant) -> impl Iterator<Item = (LocalDay, Instant)>;
    }
    impl LocalTime {
        pub fn to_std(&self) -> u16;                       // 0..1440: minute * 1440 / day_minutes
        pub fn from_std(std_minute: u16, day_minutes: u32) -> u32;
        pub fn weekday(&self, week_offset: u8) -> u8;      // 7-day week
    }

    pub enum TimeError { NonFinite, Negative, OutOfRange, BadMs }
}

// ----------------------------------------------------------------------------------------------- rng
pub mod rng {
    pub const RNG_VERSION: u32 = 1;

    /// 128-bit stream key.
    pub struct Key128 { pub k0: u64, pub k1: u64 }

    /// Purpose of a stream, "<crate>.<purpose>". Declared as consts; each crate exports DOMAINS.
    #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Domain(pub &'static str);

    /// A value that can be absorbed into a key. Canonical, self-delimiting encoding:
    /// tag byte + payload (integers: 8 bytes LE; bool: 1 byte; str: u32 LE length + UTF-8;
    /// sequences and tuples: u32 LE count + parts; Option: 0 or 1 + part).
    /// Implemented for integers, bool, char, &str, String, Domain, every id, SiteId, ActorId,
    /// tuples up to 6, arrays, slices, Option<T>, F64Bits. NOT implemented for f32/f64.
    pub trait KeyPart { fn absorb(&self, h: &mut KeyHasher); }
    pub struct F64Bits(pub f64);
    pub struct KeyHasher { /* keyed BLAKE2b-128 state */ }

    /// A keyed, splittable, stateless random stream. Copy; pass by value.
    #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct Stream { /* key: Key128 */ }
    impl Stream {
        pub fn root(seed: crate::id::WorldSeed) -> Stream;
        pub fn from_key(key: Key128) -> Stream;
        pub fn key(self) -> Key128;
        pub fn domain(self, d: Domain) -> Stream;                       // == sub(d)
        pub fn sub(self, part: impl KeyPart) -> Stream;                 // child = BLAKE2b-128(key = self, msg = enc(part))

        // counter-addressed draws: two mix64 rounds, no hashing
        pub fn u64_at(self, i: u64) -> u64;
        pub fn unit_at(self, i: u64) -> f64;                            // [0, 1): (u >> 11) * 2^-53

        // one-shot keyed draws: self.sub(part) then counter 0 (rejection loops use counters 0, 1, 2, ...)
        pub fn u64(self, part: impl KeyPart) -> u64;
        pub fn unit(self, part: impl KeyPart) -> f64;                   // [0, 1)
        pub fn unit_open(self, part: impl KeyPart) -> f64;              // (0, 1)
        pub fn chance(self, part: impl KeyPart, p: f64) -> bool;        // unit < p
        pub fn below(self, part: impl KeyPart, n: u64) -> u64;          // unbiased, n >= 1
        pub fn range_i64(self, part: impl KeyPart, lo: i64, hi_inclusive: i64) -> i64;
        pub fn range_f64(self, part: impl KeyPart, lo: f64, hi: f64) -> f64;
        pub fn die(self, part: impl KeyPart, sides: u32) -> u32;        // 1..=sides
        pub fn normal(self, part: impl KeyPart) -> f64;                 // inverse CDF, one uniform
        pub fn pick<'a, T>(self, part: impl KeyPart, xs: &'a [T]) -> Option<&'a T>;
        pub fn pick_weighted(self, part: impl KeyPart, weights: &[f64]) -> Option<usize>;

        /// Sequential view starting at counter 0.
        pub fn seq(self) -> SeqRng;
    }

    /// Sequential generator over one stream: draw n is stream.u64_at(n). State is (key, n).
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SeqRng { /* key: Key128, n: u64 */ }
    impl SeqRng {
        pub fn position(&self) -> u64;
        pub fn fork(&self, part: impl KeyPart) -> SeqRng;               // child keyed on (key, part) ONLY: same child at every position
        pub fn child(&self, part: impl KeyPart) -> SeqRng;              // alias of fork
        pub fn fork_here(&mut self, part: impl KeyPart) -> SeqRng;      // keyed on (position, part); advances self by one draw
        pub fn next_u64(&mut self) -> u64;
        pub fn unit(&mut self) -> f64;
        pub fn unit_open(&mut self) -> f64;
        pub fn chance(&mut self, p: f64) -> bool;
        pub fn below(&mut self, n: u64) -> u64;
        pub fn range_i64(&mut self, lo: i64, hi_inclusive: i64) -> i64;
        pub fn range_f64(&mut self, lo: f64, hi: f64) -> f64;
        pub fn normal(&mut self) -> f64;                                // exactly one uniform
        pub fn exp(&mut self, rate: f64) -> f64;
        pub fn poisson(&mut self, lambda: f64) -> u64;
        pub fn gamma(&mut self, shape: f64) -> f64;                     // Marsaglia-Tsang
        pub fn beta(&mut self, a: f64, b: f64) -> f64;
        pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> Option<&'a T>;
        pub fn pick_weighted(&mut self, weights: &[f64]) -> Option<usize>;
        pub fn shuffle<T>(&mut self, xs: &mut [T]);
    }

    /// Pure distribution helpers on a given uniform (for callers that own their uniforms).
    pub mod dist {
        pub fn normal_from_unit(u: f64) -> f64;
        pub fn exp_from_unit(u: f64, rate: f64) -> f64;
        pub fn poisson_from_unit(u: f64, lambda: f64) -> u64;           // inverse CDF, lambda <= 30
        pub fn index_from_cdf(u: f64, cdf: &[f64]) -> usize;            // bisect_right
    }

    /// Checked by a workspace test: no two crates use the same domain string.
    pub fn assert_unique_domains(sets: &[&[Domain]]) -> Result<(), Domain>;
}

// ---------------------------------------------------------------------------------------------- math
pub mod math {
    // deterministic transcendentals (libm). The std methods are clippy-disallowed in the workspace.
    pub fn sin(x: f64) -> f64;    pub fn cos(x: f64) -> f64;    pub fn tan(x: f64) -> f64;
    pub fn asin(x: f64) -> f64;   pub fn acos(x: f64) -> f64;   pub fn atan(x: f64) -> f64;
    pub fn atan2(y: f64, x: f64) -> f64;
    pub fn sinh(x: f64) -> f64;   pub fn cosh(x: f64) -> f64;   pub fn tanh(x: f64) -> f64;
    pub fn exp(x: f64) -> f64;    pub fn exp_m1(x: f64) -> f64;
    pub fn ln(x: f64) -> f64;     pub fn ln_1p(x: f64) -> f64;  pub fn log10(x: f64) -> f64;  pub fn log2(x: f64) -> f64;
    pub fn powf(x: f64, y: f64) -> f64;   pub fn powi(x: f64, n: i32) -> f64;   // powi by repeated squaring
    pub fn cbrt(x: f64) -> f64;   pub fn hypot(x: f64, y: f64) -> f64;
    pub fn erf(x: f64) -> f64;    pub fn erfc(x: f64) -> f64;   pub fn ln_gamma(x: f64) -> f64;
    pub fn norm_cdf(z: f64) -> f64;
    pub fn norm_inv(p: f64) -> f64;                                     // Acklam + one Halley step

    // rounding and integer helpers
    pub fn round_half_even(x: f64) -> f64;
    pub fn round_to(x: f64, decimals: u32) -> f64;                      // half-even on the decimal value
    pub fn div_floor(a: i64, b: i64) -> i64;
    pub fn clamp(x: f64, lo: f64, hi: f64) -> f64;
    pub fn lerp(a: f64, b: f64, t: f64) -> f64;
    pub fn smoothstep(e0: f64, e1: f64, x: f64) -> f64;
    pub fn wrap_deg(x: f64) -> f64;                                     // [0, 360)
    pub fn wrap_pm180(x: f64) -> f64;                                   // (-180, 180]

    // validation
    pub fn finite(x: f64, field: &'static str) -> Result<f64, crate::error::InvalidInput>;
    pub fn in_range(x: f64, lo: f64, hi: f64, field: &'static str) -> Result<f64, crate::error::InvalidInput>;
    pub fn share(x: f64, field: &'static str) -> Result<f64, crate::error::InvalidInput>;   // finite, 0..=1

    /// Total-order f64 for map keys and sorting; construction rejects NaN.
    #[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct OrdF64(f64);
    impl OrdF64 { pub fn new(x: f64) -> Option<OrdF64>; pub fn get(self) -> f64; }   // + Eq, Ord, Hash

    // sums and interpolation
    pub fn sum_neumaier(xs: impl IntoIterator<Item = f64>) -> f64;
    pub fn interp_linear(xs: &[f64], ys: &[f64], x: f64) -> f64;        // clamped at the ends
    pub fn interp_loglog(xs: &[f64], ys: &[f64], x: f64) -> f64;

    // solvers with fixed iteration counts (results do not depend on tolerances met early)
    pub fn bisect(f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> f64;
    pub fn bisect_geometric(f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> f64;
    pub fn golden_min(f: impl FnMut(f64) -> f64, lo: f64, hi: f64, steps: u32) -> (f64, f64);
    pub fn rk4_step<const N: usize>(f: impl FnMut(f64, &[f64; N]) -> [f64; N], t: f64, y: &[f64; N], h: f64) -> [f64; N];
}

// --------------------------------------------------------------------------------------------- units
pub mod units {
    /// unit!(Metres, "m") generates a transparent f64 newtype with new() (finite check), get(), serde.
    #[macro_export]
    macro_rules! unit { ($name:ident, $sym:literal) => { /* ... */ }; }

    unit!(Metres, "m");   unit!(Seconds, "s");   unit!(Kilograms, "kg");   unit!(Newtons, "N");
    unit!(Pascals, "Pa"); unit!(Watts, "W");     unit!(Joules, "J");       unit!(Lux, "lx");
    unit!(Decibels, "dB"); unit!(Kelvin, "K");   unit!(Celsius, "C");
    impl Kelvin { pub fn to_celsius(self) -> Celsius; }
    impl Celsius { pub fn to_kelvin(self) -> Kelvin; }

    /// Compass bearing in degrees: 0 = north (+y), 90 = east (+x), clockwise. Always in [0, 360).
    pub struct Compass(f64);
    impl Compass {
        pub fn new(deg: f64) -> Compass;
        pub fn deg(self) -> f64;
        pub fn from_math_rad(rad: f64) -> Compass;        // math angle: 0 = +x, counter-clockwise
        pub fn to_math_rad(self) -> f64;
        pub fn from_vector(dx_east: f64, dy_north: f64) -> Option<Compass>;
        pub fn diff(self, other: Compass) -> f64;         // signed, (-180, 180]
    }

    /// Integer state units.
    pub struct Money(pub i64);        // minor units of a currency
    pub struct Kcal(pub i32);
    pub struct Ml(pub i32);
    pub struct Permille(pub i32);     // 0..=1000 for shares; may exceed for urgencies
    impl Permille { pub fn of(self, x: i64) -> i64; pub fn from_share(s: f64) -> Permille; pub fn share(self) -> f64; }

    // physical constants shared by more than one crate (CODATA / IAU values)
    pub const G: f64 = 6.674_30e-11;
    pub const C_LIGHT: f64 = 299_792_458.0;
    pub const SIGMA_SB: f64 = 5.670_374_419e-8;
    pub const G0: f64 = 9.806_65;
    pub const AU_M: f64 = 1.495_978_707e11;
    pub const M_SUN_KG: f64 = 1.988_47e30;
    pub const L_SUN_W: f64 = 3.828e26;
    pub const R_SUN_M: f64 = 6.957e8;
    pub const M_EARTH_KG: f64 = 5.972_2e24;
    pub const R_EARTH_M: f64 = 6.371e6;
    pub const LIGHT_YEAR_M: f64 = 9.460_730_472_580_8e15;
    pub const PARSEC_M: f64 = 3.085_677_581_491_367e16;
}

// ----------------------------------------------------------------------------------------------- geo
pub mod geo {
    /// A point on a planet. lat in [-90, 90], lon in (-180, 180].
    pub struct GeoPoint { pub lat_deg: f64, pub lon_deg: f64 }
    impl GeoPoint {
        pub fn new(lat_deg: f64, lon_deg: f64) -> Result<GeoPoint, crate::error::InvalidInput>;
        pub fn to_xyz(self) -> [f64; 3];                  // unit vector
        pub fn from_xyz(p: [f64; 3]) -> GeoPoint;
        pub fn central_angle(self, other: GeoPoint) -> f64;            // radians, haversine
        pub fn distance_m(self, other: GeoPoint, radius_m: f64) -> f64;
        pub fn bearing_to(self, other: GeoPoint) -> crate::units::Compass;
        pub fn offset(self, bearing: crate::units::Compass, distance_m: f64, radius_m: f64) -> GeoPoint;
    }
    /// Metres on a local tangent plane: x east, y north.
    pub struct Xy { pub x: f64, pub y: f64 }
    impl Xy { pub fn dist(self, o: Xy) -> f64; pub fn bearing_to(self, o: Xy) -> Option<crate::units::Compass>; }
}

// --------------------------------------------------------------------------------------------- scale
pub mod scale {
    /// Outcome of a check. There is no zero. Impossible = the act cannot be attempted.
    #[repr(i8)]
    pub enum Degree { Critical = 3, Great = 2, Success = 1, Failure = -1, BadFailure = -2, Fumble = -3, Impossible = -4 }
    impl Degree { pub fn value(self) -> i8; pub fn from_value(v: i8) -> Option<Degree>; pub fn is_success(self) -> bool; }

    /// Ordered easiest to hardest, with the d100 modifier of p6.
    pub enum Difficulty { Routine, Easy, Average, Hard, VeryHard, Extreme }
    impl Difficulty {
        pub const ALL: [Difficulty; 6];
        pub fn modifier(self) -> i32;                     // +30, +15, 0, -20, -40, -60
        pub fn harder(self, steps: i32) -> Difficulty;    // clamped
    }

    pub enum BodyPart { Head, Neck, Chest, Abdomen, LeftArm, RightArm, LeftLeg, RightLeg }
    impl BodyPart { pub const ALL: [BodyPart; 8]; }

    /// Skill identity. The 17 built-in skills are consts; world content may register more in we-checks.
    pub struct SkillId(pub u16);
    impl SkillId {
        pub const MELEE: SkillId;     pub const ARCHERY: SkillId;   pub const FIREARMS: SkillId;  pub const WRESTLING: SkillId;
        pub const DODGE: SkillId;     pub const PARRY: SkillId;     pub const STEALTH: SkillId;   pub const ATHLETICS: SkillId;
        pub const CLIMBING: SkillId;  pub const LOCKPICKING: SkillId; pub const SURGERY: SkillId; pub const CRAFT: SkillId;
        pub const ATTENTION: SkillId; pub const INSIGHT: SkillId;   pub const DECEPTION: SkillId; pub const PERSUASION: SkillId;
        pub const COMPOSURE: SkillId;
        pub const BUILTIN: u16 = 17;
    }
}

// ----------------------------------------------------------------------------------------------- gap
pub mod gap {
    /// Stable dotted code of a missing input: "<crate>.<mechanic>.<what>", for example "space.door.no_build".
    pub struct GapCode(pub std::borrow::Cow<'static, str>);
    pub struct Gap { pub code: GapCode, pub subject: Option<String> }   // subject: id text or config key
    impl Gap { pub fn new(code: &'static str) -> Gap; pub fn about(self, subject: impl core::fmt::Display) -> Gap; }

    /// A value that may be unknown. Unknown is never replaced by a guessed number.
    pub enum Known<T> { Value(T), Gap(Gap) }
    impl<T> Known<T> {
        pub fn value(self) -> Option<T>;
        pub fn as_ref(&self) -> Known<&T>;
        pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Known<U>;
        pub fn and_then<U>(self, f: impl FnOnce(T) -> Known<U>) -> Known<U>;
        pub fn zip<U>(self, other: Known<U>) -> Known<(T, U)>;          // first gap wins
        pub fn ok_or_log(self, log: &mut GapLog) -> Option<T>;
        pub fn from_option(v: Option<T>, gap: impl FnOnce() -> Gap) -> Known<T>;
    }

    /// Deduplicating collector. report() returns true the first time a (code, subject) pair is seen.
    #[derive(Default)]
    pub struct GapLog { /* seen: BTreeSet<(GapCode, Option<String>)>, fresh: Vec<Gap> */ }
    impl GapLog {
        pub fn report(&mut self, gap: Gap) -> bool;
        pub fn drain_fresh(&mut self) -> Vec<Gap>;        // turned into core.gap events by the driver
        pub fn seen(&self) -> impl Iterator<Item = (&GapCode, Option<&str>)>;
    }
}

// --------------------------------------------------------------------------------------------- error
pub mod error {
    /// Shared building block of every crate's error enum.
    #[derive(thiserror::Error)]
    #[error("invalid {field}: {reason}")]
    pub struct InvalidInput { pub field: &'static str, pub reason: InvalidReason }
    pub enum InvalidReason { NonFinite, OutOfRange { lo: f64, hi: f64, got: f64 }, Empty, Negative, Duplicate, Unknown, Other(&'static str) }

    #[derive(thiserror::Error)]
    pub enum CoreError {
        #[error(transparent)] Invalid(#[from] InvalidInput),
        #[error(transparent)] Time(#[from] crate::time::TimeError),
        #[error(transparent)] Canon(#[from] crate::canon::CanonError),
        #[error(transparent)] Store(#[from] crate::record::StoreError),
        #[error(transparent)] Ledger(#[from] crate::ledger::LedgerError),
        #[error(transparent)] Data(#[from] crate::data::DataError),
    }
    pub type CoreResult<T> = Result<T, CoreError>;
}

// --------------------------------------------------------------------------------------------- canon
pub mod canon {
    /// 128-bit BLAKE2b digest; serialized as 32 lowercase hex characters.
    #[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Hash128(pub [u8; 16]);
    impl Hash128 { pub const ZERO: Hash128; pub fn hex(&self) -> String; pub fn from_hex(s: &str) -> Option<Hash128>; }

    pub fn hash128(bytes: &[u8]) -> Hash128;
    pub fn hash128_chain(prev: Hash128, bytes: &[u8]) -> Hash128;       // BLAKE2b-128(prev || bytes)

    /// Canonical JSON bytes: compact, keys sorted by code point, shortest round-trip floats,
    /// non-finite numbers rejected, 128-bit integers as decimal strings.
    pub fn to_canon_bytes<T: serde::Serialize + ?Sized>(v: &T) -> Result<Vec<u8>, CanonError>;
    pub fn to_canon_string<T: serde::Serialize + ?Sized>(v: &T) -> Result<String, CanonError>;
    pub fn from_json_bytes<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T, CanonError>;
    pub fn to_value<T: serde::Serialize + ?Sized>(v: &T) -> Result<serde_json::Value, CanonError>;

    /// Content fingerprint of any serializable value. Blanket-implemented.
    pub trait Fingerprint { fn fingerprint(&self) -> Hash128; fn try_fingerprint(&self) -> Result<Hash128, CanonError>; }
    impl<T: serde::Serialize + ?Sized> Fingerprint for T { /* hash128(to_canon_bytes(self)) */ }

    /// Canonical 128-bit integers (decimal strings both ways). Bare i128/u128 are refused (CanonError::Wide128).
    pub struct Wide(pub i128);
    pub struct UWide(pub u128);
    pub const KEY_MARKER: &str = "$we_key:";   // serde name prefix of a struct/enum allowed as a map key
    pub fn from_key_or_value<'de, D: Deserializer<'de>, R: DeserializeOwned>(d: D) -> Result<R, D::Error>;

    /// "Simple data" of s01 3.2: null, bool, integer, finite float, string, list, string-keyed object.
    pub fn is_simple(v: &serde_json::Value) -> bool;

    /// Version stamp stored in every save and checked on load.
    pub struct Versions { pub format: u32, pub engine: String, pub rng: u32, pub data: Hash128 }

    /// Restricted RFC 6902 patch: exactly four operations, applied atomically.
    pub mod patch {
        pub enum PatchOp {
            Add { path: String, value: serde_json::Value },
            Remove { path: String },
            Replace { path: String, value: serde_json::Value },
            Test { path: String, value: serde_json::Value },
        }
        /// Returns Ok(true) if the document changed. On error the document is untouched.
        pub fn apply(doc: &mut serde_json::Value, ops: &[PatchOp]) -> Result<bool, PatchError>;
        pub enum PatchError { BadPath(String), Missing(String), TestFailed(String), NotContainer(String), RootReplace }
    }

    pub enum CanonError { NonFinite, Json(String), NotSimple }
}

// --------------------------------------------------------------------------------------------- event
pub mod event {
    use crate::{id::*, time::Instant};

    /// Where an event belongs. Used for filtering, rollups and per-scope replay.
    pub enum Scope { World, Planet(PlanetId), Site(PlanetId, SiteId), Scene(SceneId) }

    /// Who may ever be shown an event. Enforced by the observation builder, not by convention.
    pub enum Audience { Engine, Diagnostics }   // Default = Engine

    /// Implemented by every typed event payload. KIND is "<crate>.<name>", unique in the workspace.
    pub trait EventPayload: serde::Serialize + serde::de::DeserializeOwned + 'static {
        const KIND: &'static str;
        const AUDIENCE: Audience = Audience::Engine;
    }

    /// The envelope. body is the canonical JSON value of the payload ("simple data").
    pub struct Event {
        pub at: Instant,
        pub scope: Scope,
        pub kind: String,
        pub audience: Audience,                // set from E::AUDIENCE; serialized only when Diagnostics
        pub actor: Option<ActorId>,
        pub place: Option<PlaceId>,
        pub cause: Option<EventSeq>,          // causal link to an earlier row
        pub body: serde_json::Value,
    }
    impl Event {
        pub fn new<E: EventPayload>(at: Instant, scope: Scope, payload: &E) -> Result<Event, crate::canon::CanonError>;
        pub fn by(self, actor: ActorId) -> Event;
        pub fn at_place(self, place: PlaceId) -> Event;
        pub fn caused_by(self, seq: EventSeq) -> Event;
        pub fn is<E: EventPayload>(&self) -> bool;
        pub fn decode<E: EventPayload>(&self) -> Result<Option<E>, CanonError>;   // Ok(None): other kind
        pub fn is_diagnostic(&self) -> bool;
    }

    /// What systems write to. Never performs I/O.
    pub trait EventSink {
        fn push(&mut self, e: Event);
        fn emit<E: EventPayload>(&mut self, at: Instant, scope: Scope, payload: &E) where Self: Sized;
    }

    /// In-memory buffer filled during a tick; committed by the driver in push order.
    #[derive(Default)]
    pub struct EventBuf { /* events: Vec<Event> */ }
    impl EventSink for EventBuf { /* ... */ }
    impl EventBuf {
        pub fn len(&self) -> usize;
        pub fn iter(&self) -> impl Iterator<Item = &Event>;
        pub fn drain(&mut self) -> Vec<Event>;
        pub fn of<E: EventPayload>(&self) -> impl Iterator<Item = (&Event, E)>;
        pub fn try_of<E: EventPayload>(&self) -> impl Iterator<Item = (&Event, Result<E, CanonError>)>;
        pub fn undecodable<E: EventPayload>(&self) -> usize;
        pub fn observable(&self) -> impl Iterator<Item = &Event>;   // Diagnostics removed
    }
    pub const KIND_AUDIENCES: &[(&str, Audience)];
    pub fn check_kinds(lists: &[&[(&str, Audience)]]) -> Result<(), String>;

    /// Payload of the built-in diagnostic event.
    pub struct GapReported { pub code: String, pub subject: Option<String> }   // KIND = "core.gap", Diagnostics
}

// -------------------------------------------------------------------------------------------- record
pub mod record {
    use crate::{canon::{Hash128, Versions}, event::Event, id::EventSeq, time::Instant};

    /// Everything that can be a row of the log.
    pub enum RowBody {
        Event(Event),                                              // domain events of all crates
        Snapshot { hash: Hash128, kept: bool },                    // mark of a stored world snapshot
        Checkpoint { scope: crate::event::Scope, year: i64, hash: Hash128 },
        Identity(crate::ledger::IdentityRow),
        Edit(crate::ledger::EditRow),
        Rollup(crate::ledger::RollupRow),
        Seal { at: Instant },
        Branch { to: EventSeq },                                   // rollback: continue from a kept snapshot
        Manifest(Versions),
    }
    pub struct Row { pub seq: EventSeq, pub at: Instant, pub body: RowBody, pub hash: Hash128 }
    pub struct Head { pub seq: EventSeq, pub hash: Hash128 }       // seq 0 + ZERO for an empty log

    /// Storage backend. Implementations must make append atomic (rows + optional snapshot in one commit)
    /// and must refuse UPDATE/DELETE semantics by construction.
    pub trait EventStore {
        fn head(&self) -> Head;
        fn append(&mut self, rows: &[Row], snapshot: Option<&SnapshotWrite>) -> Result<Head, StoreError>;
        fn rows(&self, from: EventSeq, to_inclusive: EventSeq) -> Result<Vec<Row>, StoreError>;
        fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError>;      // canonical JSON bytes
        fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError>;
        fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError>;
        fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError>;   // insert-once
        fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError>;
        fn anchor(&self) -> Result<Option<Head>, StoreError>;                   // external head anchor
        fn manifest(&self) -> Result<Option<Versions>, StoreError>;
    }
    pub struct SnapshotWrite { pub bytes: Vec<u8>, pub keep: bool }

    /// Volatile store for tests and headless runs.
    #[derive(Default)]
    pub struct MemStore { /* ... */ }
    impl EventStore for MemStore { /* ... */ }

    /// Durable store: a directory with log/NNNNNN.jsonl segments, head.anchor, snapshot.json,
    /// kept/<seq>.json, checkpoints/<seq>.json, manifest.json. Anchor and manifest are written
    /// tmp + fsync + rename. A second writer on the same directory is refused (lock file).
    pub struct DirStore { /* ... */ }
    impl DirStore {
        pub fn create(dir: &std::path::Path, versions: &Versions) -> Result<DirStore, StoreError>;
        pub fn open(dir: &std::path::Path) -> Result<DirStore, StoreError>;
        pub fn open_read_only(dir: &std::path::Path) -> Result<DirStore, StoreError>;
    }
    impl EventStore for DirStore { /* ... */ }

    /// The record: pending rows, chain hashing, commit, snapshots, branches, verification (s02 3.2).
    pub struct Record<S: EventStore> { /* store, pending: Vec<RowBody>, head, read_only: Option<String> */ }
    impl<S: EventStore> Record<S> {
        pub fn open(store: S) -> Result<Record<S>, StoreError>;                 // verifies anchor vs head
        pub fn head(&self) -> Head;
        pub fn read_only_reason(&self) -> Option<&str>;
        pub fn add(&mut self, at: Instant, body: RowBody);                      // pending, not yet durable
        pub fn add_events(&mut self, events: impl IntoIterator<Item = Event>);
        pub fn pending(&self) -> usize;
        /// Commit pending rows; optionally store a snapshot in the same atomic write.
        /// On failure seq, head and pending are restored exactly.
        pub fn commit(&mut self, snapshot: Option<SnapshotWrite>) -> Result<Head, StoreError>;
        pub fn load_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError>;
        pub fn save_points(&self) -> Result<Vec<EventSeq>, StoreError>;
        /// Rollback: append Branch{to} + Snapshot rows; returns the kept snapshot bytes.
        pub fn rewind(&mut self, to: EventSeq, at: Instant) -> Result<Vec<u8>, StoreError>;
        /// Is row seq on the live branch?
        pub fn on_line(&self, seq: EventSeq) -> Result<bool, StoreError>;
        pub fn live_rows(&self, from: EventSeq) -> Result<Vec<Row>, StoreError>;
        pub fn stamp(&mut self, versions: Versions) -> Result<(), StoreError>;  // only while the log is empty
        pub fn versions(&self) -> Result<Option<Versions>, StoreError>;
        pub fn verify(&self) -> VerifyReport;
    }
    pub struct VerifyReport { pub ok: bool, pub rows: u64, pub first_bad: Option<EventSeq>, pub problems: Vec<VerifyProblem> }
    pub enum VerifyProblem { ChainBroken, AnchorMismatch, AnchorMalformed, SnapshotHash, KeptMissing, BranchTarget, ManifestMismatch, ManifestMissing }

    pub enum StoreError {
        Io(String), Corrupt(String), ChainBroken(EventSeq), StaleSeq { expected: EventSeq, got: EventSeq },
        ReadOnly(String), Locked, NotKept(EventSeq), BeforeSeal, ManifestMissing, VersionMismatch { found: Versions },
    }
}

// -------------------------------------------------------------------------------------------- ledger
pub mod ledger {
    use crate::{canon::patch::PatchOp, id::EventSeq, time::Instant};

    pub enum EntityKind { Person, Thing, Address }

    /// Natural key of a formula-generated entity: non-empty strings, integers, non-empty nested lists.
    pub enum Natural { Int(i64), Str(String), List(Vec<Natural>) }

    /// Permanent ledger id: derive_id over (kind, scope, canonical natural key). Text form uses the id TAG.
    pub struct LedgerId(pub u64);

    pub struct Entity {
        pub id: LedgerId, pub kind: EntityKind, pub natural: Natural,
        pub scope: Option<crate::id::PlanetId>,       // required for Address
        pub doc: serde_json::Value,                   // an object; overrides on top of the generated entity
        pub rev: u64,                                 // +1 per edit that changed doc
        pub at: Instant,
    }
    pub struct IdentityRow { pub id: LedgerId, pub kind: EntityKind, pub natural: Natural,
                             pub scope: Option<crate::id::PlanetId>, pub doc: Option<serde_json::Value>,
                             pub alias_of: Option<LedgerId>, pub merged: Option<LedgerId>, pub at: Instant }
    pub struct EditRow { pub key: String, pub entity: LedgerId, pub expect: u64, pub patch: Vec<PatchOp>, pub at: Instant }
    pub struct RollupRow { pub key: String, pub scope: crate::event::Scope, pub n: u64, pub start: Instant, pub end: Instant }
    pub struct Rollup { pub events: u64, pub start: Instant, pub end: Instant }
    pub struct EditResult { pub seq: EventSeq, pub applied: bool, pub rev: Option<u64> }

    /// Pure state of the ledger; rebuilt by reducing live rows, updated incrementally afterwards.
    #[derive(Default)]
    pub struct LedgerState { /* ids, entities, born, merged, keys, tokens, rollups, sealed, loaded */ }
    impl LedgerState {
        pub fn apply(&mut self, seq: EventSeq, row: &crate::record::RowBody) -> Result<(), LedgerError>;
        pub fn entity(&self, id: LedgerId) -> Option<&Entity>;
        pub fn resolve(&self, id: LedgerId) -> LedgerId;              // follows merges
        pub fn known(&self, kind: EntityKind, natural: &Natural, scope: Option<crate::id::PlanetId>) -> Option<LedgerId>;
        pub fn sealed(&self) -> Instant;
        pub fn rollup(&self, scope: &crate::event::Scope) -> Option<&Rollup>;
        pub fn map_token(&self, scope: crate::id::PlanetId) -> EventSeq;   // last row that renamed an address there
        pub fn digest(&self) -> crate::canon::Hash128;
    }

    /// Validating writer: every check happens before a row is produced; the caller commits, then applies.
    pub struct Ledger { /* seed stream, state: LedgerState */ }
    impl Ledger {
        pub fn load<S: crate::record::EventStore>(seed: crate::id::WorldSeed, record: &crate::record::Record<S>) -> Result<Ledger, LedgerError>;
        pub fn state(&self) -> &LedgerState;
        pub fn peek(&self, kind: EntityKind, natural: &Natural, scope: Option<crate::id::PlanetId>) -> Result<LedgerId, LedgerError>;
        pub fn prepare_promote(&self, kind: EntityKind, natural: Natural, scope: Option<crate::id::PlanetId>,
                               doc: serde_json::Value, same_as: Option<LedgerId>, at: Instant) -> Result<Prepared, LedgerError>;
        pub fn prepare_edit(&self, key: &str, entity: LedgerId, expected_rev: u64, patch: Vec<PatchOp>, at: Instant) -> Result<Prepared, LedgerError>;
        pub fn prepare_fold(&self, key: &str, scope: crate::event::Scope, n: u64, start: Instant, end: Instant) -> Result<Prepared, LedgerError>;
        pub fn prepare_seal(&self, at: Instant) -> Result<Prepared, LedgerError>;
        /// Apply a row that has just been committed at seq.
        pub fn committed(&mut self, seq: EventSeq, row: &crate::record::RowBody) -> Result<EditResult, LedgerError>;
    }
    /// A validated row ready to be added to the record, or the stored result of an idempotent repeat.
    pub enum Prepared { Write(crate::record::RowBody), Repeat(EditResult), Known(LedgerId) }

    pub enum LedgerError {
        Conflict { entity: LedgerId, expected: u64, actual: u64 }, Sealed(Instant), KeyReused(String), NoEntity(LedgerId),
        IdCollision(LedgerId), BadNatural, BadPatch(crate::canon::patch::PatchError), BadAddress, HasHistory(LedgerId),
        NotMonotonic, NoVersions, Chain(EventSeq),
        BadDoc, Store(crate::record::StoreError),              // added in the build, see 6.1
    }
}

// --------------------------------------------------------------------------------------------- store
pub mod store {
    /// Sorted table of plain values: the unit of world state. Deterministic iteration (by key),
    /// serde as a sequence of [key, value] pairs, O(log n) access.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Table<K: Ord + Copy, V> { /* map: BTreeMap<K, V> */ }
    impl<K: Ord + Copy, V> Table<K, V> {
        pub fn new() -> Self;
        pub fn len(&self) -> usize;                       pub fn is_empty(&self) -> bool;
        pub fn contains(&self, k: K) -> bool;
        pub fn get(&self, k: K) -> Option<&V>;            pub fn get_mut(&mut self, k: K) -> Option<&mut V>;
        pub fn insert(&mut self, k: K, v: V) -> Option<V>; pub fn remove(&mut self, k: K) -> Option<V>;
        pub fn get_or_insert_with(&mut self, k: K, f: impl FnOnce() -> V) -> &mut V;
        /// Two distinct rows mutably at once (attacker and target, giver and taker).
        pub fn pair_mut(&mut self, a: K, b: K) -> Option<(&mut V, &mut V)>;
        pub fn keys(&self) -> impl Iterator<Item = K> + '_;
        pub fn iter(&self) -> impl Iterator<Item = (K, &V)>;
        pub fn iter_mut(&mut self) -> impl Iterator<Item = (K, &mut V)>;
        pub fn range(&self, r: impl core::ops::RangeBounds<K>) -> impl Iterator<Item = (K, &V)>;
        pub fn retain(&mut self, f: impl FnMut(K, &mut V) -> bool);
    }

    /// Dense u32 index (cells, provinces, polities).
    pub trait DenseId: Copy + Ord { fn index(self) -> usize; fn from_index(i: usize) -> Self; }

    /// One column of a struct-of-arrays store.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Dense<I: DenseId, T> { /* v: Vec<T> */ }
    impl<I: DenseId, T> Dense<I, T> {
        pub fn filled(n: usize, v: T) -> Self where T: Clone;
        pub fn from_vec(v: Vec<T>) -> Self;
        pub fn len(&self) -> usize;
        pub fn ids(&self) -> impl Iterator<Item = I>;
        pub fn iter(&self) -> impl Iterator<Item = (I, &T)>;
        pub fn as_slice(&self) -> &[T];                   pub fn as_mut_slice(&mut self) -> &mut [T];
        pub fn push(&mut self, v: T) -> I;
    }   // + Index<I>, IndexMut<I>

    /// Bounded cache with least-recently-used eviction. Never serialized. Results must not depend on it.
    pub struct Lru<K: Ord + Clone, V> { /* ... */ }
    impl<K: Ord + Clone, V> Lru<K, V> {
        pub fn new(limit: usize) -> Self;
        pub fn get(&mut self, k: &K) -> Option<&V>;
        pub fn get_or_try_insert_with<E>(&mut self, k: K, f: impl FnOnce() -> Result<V, E>) -> Result<&V, E>;
        pub fn len(&self) -> usize;                       pub fn limit(&self) -> usize;
        pub fn clear(&mut self);
    }
}

// --------------------------------------------------------------------------------------------- sched
pub mod sched {
    use crate::time::{Instant, Span};

    /// Level of detail of an entity (person, creature, settlement).
    pub enum Lod {
        Scene,        // in an open scene: moments of seconds
        Active,       // materialised in an active settlement: minute-resolution scheduler
        Background,   // materialised elsewhere: closed-form daily summaries
        Statistical,  // not in memory: re-derived from seed + ledger when needed
    }

    /// Step size tier of a system. Year-scale tiers follow the RESOLUTION table of s02 8.6.
    pub enum Cadence { Moment, Minute, Hour, Day, Month, Year, Decade, Millennium, Age5, Age7, Age9 }
    impl Cadence {
        /// Nominal step; None for Moment (scene step) and Day (local day of a site).
        pub fn nominal(self) -> Option<Span>;
        pub fn years(self) -> f64;                        // 1/525600, 1/8760, 1/365, 1/12, 1, 10, 1e3, 1e5, 1e7, 1e9
    }

    /// Phase inside one instant: lower runs first. The world pipeline assigns the numbers.
    pub struct Phase(pub u8);

    /// Deterministic agenda: items ordered by (when, phase, tie). tie is an id, never an insertion counter.
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct Agenda<T> { /* items: BTreeMap<(Instant, Phase, u64), T> */ }
    impl<T> Agenda<T> {
        pub fn new() -> Self;
        pub fn push(&mut self, when: Instant, phase: Phase, tie: u64, item: T) -> Option<T>;   // replaces same key
        pub fn cancel(&mut self, when: Instant, phase: Phase, tie: u64) -> Option<T>;
        pub fn next_time(&self) -> Option<Instant>;
        pub fn pop_due(&mut self, now: Instant) -> Option<(Instant, Phase, u64, T)>;
        pub fn len(&self) -> usize;
    }

    /// Fixed integration boundaries: the instants k * step (counted from origin) that lie in (from, to].
    /// Systems integrate boundary to boundary, so results do not depend on how a time span is split.
    pub fn boundaries(origin: Instant, step: Span, from: Instant, to: Instant) -> impl Iterator<Item = Instant>;

    /// What a system gets for one run.
    pub struct TickCtx<'a> {
        pub from: Instant,                // previous boundary
        pub now: Instant,                 // this boundary
        pub epoch: crate::time::Epoch,
        pub rng: crate::rng::Stream,      // world root stream; systems add their domain and keys
        pub events: &'a mut crate::event::EventBuf,
        pub gaps: &'a mut crate::gap::GapLog,
    }

    /// A step of the world pipeline over some state type S. Implemented in we-sim / we-links / we-world
    /// as zero-sized structs listed in one static, ordered array. No dynamic registration.
    pub trait System<S> {
        const NAME: &'static str;
        const CADENCE: Cadence;
        const PHASE: Phase;
        type Error;
        fn run(&self, state: &mut S, ctx: &mut TickCtx<'_>) -> Result<(), Self::Error>;
    }

    /// Object-safe, const-constructible form of a System (the trait itself is not object safe).
    /// The pipeline is `const PIPELINE: &[SystemEntry<WorldState, SystemError>] = &[shared_entry::<_, A>(), ...]`.
    pub struct SystemEntry<S, E> {
        pub name: &'static str,
        pub cadence: Cadence,
        pub phase: Phase,
        pub run: fn(&mut S, &mut TickCtx<'_>) -> Result<(), E>,
    }
    pub const fn entry<S, T: System<S> + Default>() -> SystemEntry<S, T::Error>;
    pub const fn shared_entry<S, T: System<S> + Default>() -> SystemEntry<S, SystemError> where T::Error: Display;
    pub struct SystemError { pub system: String, pub message: String }
    pub fn check_pipeline<S, E>(entries: &[SystemEntry<S, E>]) -> Result<(), PipelineError>;
}

// -------------------------------------------------------------------------------------------- config
pub mod config {
    /// Where a default came from; reported by "we config --pending".
    pub enum Provenance { Sourced(&'static str), Proposed, Decided }
    pub struct ConfigError { pub key: &'static str, pub reason: crate::error::InvalidReason }
    pub struct PendingKey { pub key: &'static str, pub why: &'static str }

    /// Implemented by every params struct (BodyParams, FightParams, WorldConfig, ...).
    pub trait Validate {
        fn validate(&self) -> Vec<ConfigError>;
        /// Option fields that are None: the mechanics that need them will report gaps.
        fn pending(&self) -> Vec<PendingKey> { Vec::new() }
    }
}

// ---------------------------------------------------------------------------------------------- data
pub mod data {
    /// A table embedded with include_str! and parsed once.
    pub struct Embedded { pub name: &'static str, pub text: &'static str }
    pub fn parse_json<T: serde::de::DeserializeOwned>(e: &Embedded) -> Result<T, DataError>;
    /// Tab-separated text with a header row; '#' starts a comment line. Rows as string slices.
    pub fn parse_tsv<'a>(e: &'a Embedded, columns: &[&str]) -> Result<Vec<Vec<&'a str>>, DataError>;
    /// Hash of a set of data texts in name order; we-world makes canon::Versions.data with it (10.1).
    pub fn data_hash(parts: &[&Embedded]) -> crate::canon::Hash128;
    /// Optional runtime pack: a directory with an index.json listing files and their hashes.
    pub struct DataPack { /* ... */ }
    impl DataPack {
        pub fn open(dir: &std::path::Path) -> Result<DataPack, DataError>;
        pub fn read(&self, name: &str) -> Result<String, DataError>;      // verifies the listed hash
        pub fn hash(&self) -> crate::canon::Hash128;
    }
    pub enum DataError { Parse { name: String, line: usize, reason: String }, MissingColumn(String), Io(String), HashMismatch(String), NotFound(String) }
}

// ------------------------------------------------------------------------------------------- prelude
pub mod prelude {
    pub use crate::canon::{Fingerprint, Hash128, UWide, Wide};
    pub use crate::config::Validate;
    pub use crate::error::{CoreError, CoreResult, InvalidInput, InvalidReason};
    pub use crate::event::{Audience, Event, EventBuf, EventPayload, EventSink, Scope};
    pub use crate::gap::{Gap, GapLog, Known};
    pub use crate::geo::{GeoPoint, Xy};
    pub use crate::id::*;
    pub use crate::rng::{Domain, KeyPart, SeqRng, Stream};
    pub use crate::scale::{BodyPart, Degree, Difficulty, SkillId};
    pub use crate::sched::{shared_entry, Agenda, Cadence, Lod, Phase, System, SystemEntry, SystemError, TickCtx};
    pub use crate::store::{Dense, Table};
    pub use crate::time::{DayClock, Epoch, Instant, LocalDay, LocalTime, Minute, Span, MINUTES_PER_YEAR};
    pub use crate::units::*;
}
~~~

Tests the foundation must ship with (beyond the ported s02 record and ledger cases): frozen RNG vectors
(root key of seed 0/1/42, a few `sub` chains, the first 8 draws, `below`, `normal`, `poisson`), key-encoding
collision tests (`("a/b","c")` vs `("a","b/c")`, `1u64` vs `"1"` vs `true`), `unit` strictly below 1,
`Instant` arithmetic and ordering properties, `DayClock` cases of w1 3.1 (lon 90, 24 h day: minute 1079 ->
local 1439 of day 0, minute 1080 -> local 0 of day 1), `boundaries` split invariance, canonical JSON round
trips and key ordering, patch atomicity, `Table::pair_mut`, `Agenda` ordering, `libm` wrappers against a
stored table of values.

### 6.1 As built (we-core v1): additions and refinements to the sketch above

The crate matches the sketch; nothing in it was removed or renamed. These are the additions and the precise
rules the sketch left open. Downstream crates may rely on them.

* **Build.** Workspace edition 2021, resolver 2 (as ordered for the skeleton; `crates/README.md` says 2024).
  `clippy.toml` at the root lists the std transcendentals under `disallowed-methods` and `HashMap`/`HashSet`
  under `disallowed-types`; `[workspace.lints]` forbids `unsafe_code` and warns on `unwrap_used`.
* **ids.** `define_id!` ids serialize as a newtype named `"$we_id:<TAG>"`: a number in values, the text form
  `<tag>_<16 hex>` in map keys under `canon` (plain `serde_json` writes the decimal string); both forms and
  numbers are accepted when reading. Also: `id::ALLOCATED_BIT`, `id_text`, `parse_text`, `IdParseError`,
  `EventSeq::{ZERO, next}`, `ActorId::{person, creature}`, `IdAlloc::count`. `derive_id` keys on
  `(I::TAG, natural)`, so the same natural key gives different ids per id kind. `define_dense_id!` ids
  serialize as plain numbers.
* **rng.** Root key: keyed BLAKE2b-128 with the fixed key `"we-core rng v1\0\0"` over `(ROOT_DOMAIN, seed)`,
  `ROOT_DOMAIN = "core.root"`. Key encoding tags are public in `rng::tag` (unsigned ints share one tag
  whatever their width; signed ints, u128, i128, bool, char, str, seq, tuple, Option, unit, Domain, F64Bits, ids,
  dense ids, SiteId, ActorId each have their own; `tag::USER = 0x40..` is free for other crates). `KeyHasher`
  has typed writers (`uint`, `sint`, `str`, `count`, `id`, `dense`, `tag`, `raw`). `unit_open` is
  `((u >> 12) + 0.5) * 2^-52`. `below(0)` is treated as `below(1)`; `below` always consumes at least one
  draw; rejection loops are capped at 128 rounds. Extra: `SeqRng::{at, stream, die, normal_with}`,
  `rng::{mix64, unit_from_u64, unit_open_from_u64, GOLDEN}`, `dist::POISSON_INVERSE_MAX`. `exp` with a
  non-positive rate is `+inf`; `poisson`/`gamma` with invalid parameters give 0. Frozen vectors are in
  `crates/we-core/tests/vectors.rs`.
* **math.** Adds `PI, TAU, SQRT_2, SQRT_2PI, DEG_TO_RAD, RAD_TO_DEG, to_rad, to_deg, sqrt, mod_floor`.
  `round_to` uses Rust's exact decimal formatting (half-even on the exact binary value, like Python's
  `round`). `div_floor(a, 0) = 0`. `interp_linear` of an empty table is 0.0. `OrdF64` maps -0.0 to 0.0.
* **time.** Adds the C4 aliases `STD_YEAR_MIN`, `JULIAN_YEAR_S`; `Instant::{MIN, MAX, at_minute, total_ms,
  from_total_ms, year}`, `Instant +/- Span`, `Instant - Instant`; `Span::{MAX, checked_years, as_ms,
  is_negative}` and arithmetic (saturating); `CosmicTime::minus`; `Epoch::new`. `Instant` JSON is
  `{"minute": m}` plus `"ms"` when non-zero. `DayClock` local offset is `round_half_even(lon/360 *
  solar_day_ms)` ms, and day index / minute of day are exact in ms (see 6.2); `LocalDay` is a `KeyPart`.
* **units.** `unit!` types also have `ZERO`, `SYMBOL`, `new_unchecked` (const) and `+ - neg, * f64, / f64`.
  `Compass::diff(a, b)` is `wrap_pm180(a - b)` (positive when a is clockwise of b). Integer units have
  saturating `+ - neg` and `Sum`; `Money::{ZERO, checked_add, checked_sub, is_negative}`,
  `Permille::{ZERO, FULL, clamp_share}`; `Permille::of` floors. Extra constants `K_BOLTZMANN, R_GAS,
  ATM_PA, ZERO_CELSIUS_K`.
* **scale.** `Degree::ALL`, `Difficulty::index`, `BodyPart::is_limb`, `SkillId::{BUILTIN_NAMES, is_builtin,
  builtin_name, builtin_by_name}`; all four are `KeyPart`. Serde tags are snake_case names.
* **gap.** `Gap::owned` (run-time codes), `Known::{is_known, gap, into_result}`, `From<Result<T, Gap>>`,
  `GapLog::{len, is_empty}`; `GapLog` is serde (it is part of `WorldState`).
* **error/config.** Error types holding `&'static str` (`InvalidInput`, `ConfigError`) are `Serialize` only.
  `InvalidInput::new`, `ConfigError::new`, `Validate::check`, `config::rules::{range, share, positive}`.
* **canon.** Floats are written by serde_json's shortest round-trip formatter (`1e+300`, `0.1`, `1.0`);
  `-0.0` is written as `0.0`; keys are sorted at write time whatever the `serde_json::Map` backend.
  `canon::to_value` goes through the same serializer (so event bodies equal their canonical form). Adds
  `value_bytes`, `Hash128::low_u64`, `Versions::current(data)`, serde helpers `canon::i128_str` /
  `canon::u128_str`, `patch::json_eq` (numbers compared by value) and `PatchOp::path`. An empty patch is
  refused (`BadPath("")`), and every op on the root path `""` is `RootReplace`. `Fingerprint` of a value that
  cannot be canonicalised is the hash of the error text (never panics); `try_fingerprint` surfaces the error.
* **event.** `Event::new` uses `canon::to_value`. `EventSink::emit` replaces an unencodable payload by a
  `core.bad_event` (`BadEvent`, Diagnostics) event. `EventSink` is implemented for `Vec<Event>`.
  `EventBuf::{new, is_empty, push_gaps}` (fresh gaps -> `core.gap` events). `event::KINDS` lists core kinds.
  `Scope` is a `KeyPart` and `Ord`.
* **record.** Row hash = `BLAKE2b-128(prev || canon({"at", "body", "seq"}))`. The `Snapshot` mark written by
  `commit(Some(..))` is the last row and carries the instant of the last pending row. When a store was created
  with a manifest, the first commit prepends `Manifest` as row 1 automatically; a `Manifest` row is accepted
  only as row 1. Additions: `Record::{checkpoint(scope, year, at, bytes) -> seq, checkpoint_state(scope, year)
  -> Option<(year, seq, bytes)>, checkpoints, kept_snapshot, seal_seq, on_line_at(seq, head), each_live_row_at,
  rows, refresh, store, store_mut, into_store, anchor_lag, ledger_seq, last_at}`; `EventStore::anchor_lag`
  (provided method); `RowBody::{tag, is_ledger}`; `Row::{link, chained, check}`; `Head::EMPTY`;
  `CheckpointMark`; `SEGMENT_ROWS = 4096`; `record::Shared<S>` (one store, several records in one thread);
  `MemStore` fault-injection and tampering hooks for tests (`fail_next_appends`, `fail_next_anchor_writes`,
  `tamper_*`, `set_anchor*`, `set_manifest`, `truncate`); `DirStore::{break_lock, dir}`. Rewind refuses a
  target below the live `Seal` row (`BeforeSeal`). The branch row itself is not on the live line (as in
  s02). `DirStore` commit order: pending snapshot file + kept file, rows (fsync), rename of the snapshot,
  anchor; the next append finishes a failed rename first (10.2); the next writable open truncates a torn tail,
  finishes or drops a pending snapshot and deletes kept/checkpoint files above the head.
* **ledger.** `LEDGER_ID_DOMAIN = "core.ledger.id"`; the formula id of `(kind, scope, natural)` is
  `derive_id::<PersonId | ItemId | PlaceId>(root.domain(LEDGER_ID_DOMAIN), (scope raw, natural))`, so a
  promoted person's `LedgerId` raw value is a valid derived `PersonId`. The scope is part of the registry key
  for every kind. `Natural` is untagged in JSON (`3`, `"x"`, `[..]`). Alias rows: `id` = formula id of the
  aliased key, `alias_of` = target, `merged` = the empty entity folded into the target. Errors: kind mismatch
  of an alias -> `BadNatural`; another document for a known key -> `IdCollision`; a non-object doc ->
  `BadDoc`; an empty idempotency key -> `KeyReused("")`. Content digests exclude key and instant. Additions:
  `Ledger::{at_point(record, seq), sync(record), check_branch(to), write(record, prepared) -> Written}`,
  `Written { result, id }`, `LedgerState::{seal_seq, entities, places, is_stamped, loaded, key}`,
  `LedgerId::text(kind)`, `EntityKind::tag`, `Natural::{validate, list}`. `Ledger::committed` on a `Branch`
  row returns `Chain(seq)` (reload or `sync`). Address "spots" (cell, n) of s02 are not stored: the site is in
  the natural key.
* **store.** `Table::{values, first, last}`, `FromIterator`, `Extend`, `IntoIterator`; table JSON rejects
  duplicate keys. `Dense::{is_empty, iter_mut, get, get_mut, into_vec}`; `Lru::{insert, contains, is_empty}`;
  `Lru::new(0)` behaves as limit 1.
* **sched.** `Lod` orders by detail: `Statistical < Background < Active < Scene` (`Lod::detail`,
  `is_materialised`). `Cadence::ALL`, `Cadence::tier`; `nominal()` is None for Moment, Day and Age9 (1e9
  years exceed the Span range); Month = 43 800 minutes; `years()` of Moment is 0. `Agenda::{is_empty, iter,
  retain}`; Agenda JSON is `[[when, phase, tie, item], ...]`. `TickCtx::dt`.
* **data.** `parse_tsv` trims fields, skips blank lines and `#` comments, and requires every row to have the
  header's field count. `data_hash` hashes `len(name) | name | len(text) | text` in name order. A `DataPack`
  index is `{"files": {"name": "hash hex"}}`; `DataPack::names`.
* **lib.** `we_core::{FORMAT_VERSION = 1, ENGINE_VERSION, DOMAINS}`.

### 6.2 Review fixes (we-core v1.1): changed contracts downstream crates rely on

* **Ledger rows always replay.** `LedgerState::apply` checks a row completely (`LedgerState::check`) before
  changing anything, so a refused row leaves the state untouched (also the alias/merge branch). Replay
  (`Ledger::load`, `sync`, `at_point`) is total: a committed row the reducer refuses is skipped
  deterministically and listed in `LedgerState::rejected() -> &[RejectedRow { seq, error }]`; `LedgerState::replay`
  is the skipping form of `apply`. `Ledger::write` refreshes the record, syncs, recognises repeats committed
  by another writer (same key and digest -> `applied: false`; same promotion -> known id), re-checks the row
  against the synced state plus pending ledger rows, and commits only if that passes; a failed commit takes
  the row back out of the record (`Record::take_last_pending`). Edits and rollups whose idempotency key is
  already used, edits before the seal, and `merged` without `alias_of` (`LedgerError::Malformed`) are refused
  by the reducer too. Added `Record::{pending_rows, take_last_pending, clear_pending}`.
* **Formula ids are public.** `ledger::ledger_formula_id(root: Stream, kind, &Natural, Option<PlanetId>) ->
  LedgerId` and typed `person_formula_id`, `item_formula_id`, `place_formula_id`; `root` is
  `Stream::root(seed)`. Generators deriving ids of promotable entities must use them.
* **DirStore commits are atomic.** Each append ends with a marker line `#commit <seq> <hash>` after its last
  row (same segment as that row). The committed head is the row named by the last marker; complete rows after
  it (an interrupted batch, across segments too) are ignored by every open and truncated by the next writable
  open. The writer lock is an OS advisory lock on the never-deleted `lock` file (`File::try_lock`), released
  by the OS when the writer dies; `break_lock` only clears an unheld lock. Where the filesystem has no
  advisory locks, a pid recorded in the file is checked instead.
* **128-bit integers.** Canonical JSON refuses bare `i128`/`u128` (`CanonError::Wide128`). Use
  `canon::Wide`/`canon::UWide` (decimal strings, read back from strings or integers; work inside `Option`,
  `Vec`, arrays) or `#[serde(with = "canon::i128_str")]`. 5.4's cosmic positions are `Wide` in state and
  payloads. `Event::new` verifies that the body decodes back into the payload type.
* **Events carry their audience.** `Event::audience` (serialized only when Diagnostics, so Engine event
  hashes are unchanged); `Event::decode` returns `Result<Option<E>, CanonError>`; `EventBuf::{try_of,
  undecodable, observable}`; per-crate `KIND_AUDIENCES` lists checked by `event::check_kinds`.
* **Map keys.** `SiteId` and `Scope` are valid canonical map keys (key text = canonical JSON of the value,
  `canon::KEY_MARKER` serde name, `canon::from_key_or_value` in their `Deserialize`). Other structs or enums
  with data are refused as map keys at write time (use `store::Table`, or opt in the same way).
* **Scheduler.** `System<S>` is not object safe; the pipeline is a const array of `SystemEntry` values built
  with `sched::entry` / `sched::shared_entry` (shared `SystemError`), checked by `sched::check_pipeline`.
  Systems are zero-sized `Default` structs.
* **Time.** `DayClock::local`/`day_start` are exact in milliseconds (no drift for days that are not a whole
  number of minutes; ms parts of `at` and `epoch` count). `Span::years` returns `Option<Span>`;
  `Span::saturating_years` clamps.
* **RNG.** `Degree`, `Difficulty`, `BodyPart`, `SkillId`, `LocalDay` have their own key tags
  (`rng::tag::{DEGREE, DIFFICULTY, BODY_PART, SKILL, LOCAL_DAY}`). `SeqRng::fork` depends only on (key,
  part); `SeqRng::fork_here` keys on the position and advances. Every distribution has frozen vectors.
* **math.** libm is pinned `=0.2.16` (`math::LIBM_VERSION`, part of `Versions::engine`:
  `"<crate version>+libm-0.2.16"`); the libm table compares exact bits including hard arguments. A libm bump
  is a save-format change. `div_floor(i64::MIN, -1)` saturates to `i64::MAX`, `mod_floor(i64::MIN, -1) = 0`.
* **MSRV.** we-core declares `rust-version = "1.89"` (`File::try_lock`).

---

## 7. Time, scheduler and level of detail

### 7.1 Five time scales, one clock

| Scale | Step | What runs | Where |
|---|---|---|---|
| Cosmic | 1e7..1e9 years | eras, host-star stage, galaxy census, transient schedule | pure queries in `we-astro` |
| Planetary | 1e3..1e5 years | glacial baseline, cataclysm tiers, Milankovitch forcing, biosphere epochs (2 My) | pure queries in `we-hazards`, `we-astro`, `we-cosmos` |
| Polity | 1 year | provinces and states (population, treasury, wars, succession, tech), language drift | `we-society` yearly step |
| Daily life | local day, hour, minute | bodies, needs, work, money, ties, knowledge upkeep, local hazards, snow, law, muster; NPC action queue | `we-sim` pipelines |
| Scene | moment of 1..3 s (or minutes for calm scenes) | perception, intents, fight, fire, crowd, speech | `we-links` systems driven by `we-world` |

All of them read the same `Instant`. Oracles convert through `Epoch`; nothing keeps a private clock.

### 7.2 The master loop (`we_world::Engine::advance`)

~~~text
advance(until):
    while now < until:
        t = min(until, agenda.next_time(), next decision point of an external controller)
        # 1. coarse-to-fine catch-up to t over fixed boundaries (step-size independent)
        for each year boundary in (now, t]:        polity pipeline          (Cadence::Year)
        for each site s with Lod >= Background:
            for each local-day boundary of s:      daily pipeline of s      (Cadence::Day)
        for each hour boundary:                    hourly integrators       (snow, water temperature)
        # 2. minute-resolution agenda (Active tier): NPC wake-ups, arrivals, process ticks, scheduled events
        pop and run every agenda item due at or before t, in (when, phase, tie) order
        # 3. open scenes: run moments until they reach t or end
        for each open scene in SceneId order:      scene.step(...) while scene clock < t
        # 4. automatic scene opening / closing and LOD changes decided from the new state
        now = t
        commit events (and a snapshot when the save policy says so)
~~~

Rules:

* **Step-size independence.** Outside scenes, `advance(a + b)` equals `advance(a); advance(b)`: same state
  fingerprint. This holds because every non-scene system integrates between fixed boundaries
  (`sched::boundaries`, `DayClock::days_between`) and keeps a persisted cursor, and because all draws are
  keyed by entity and boundary, not by call.
* **Nothing moves the clock but the engine.** An action has a duration and an actor-local `busy_until`; a
  controlled person's intent is scheduled at `max(now, busy_until)` like an NPC's (w1 8.1).
* **Daily pipeline order** (w1 8.6), per site and local day: arrivals, table (the stall is filled, the meals of the
  ended day are served), bodies, economy (work, wages, shopping of who is alive at the end), knowledge upkeep, ties decay,
  hazards (local, wide, items), obligations, languages and literacy, gear sync, polity refresh (war, muster,
  draft), enlistment, attendance, law, vital events, weather. The order is the `const` array `DAILY_PIPELINE` in `we-sim`; meals
  stand before bodies and wages after them (DECISIONS.md 126). Folded days take the same order. Burials that fall due are
  settled after the deaths, at instants that come from their own row (125).
* **Scene pipeline order** (w2 8): `BeforeInputs`, `Perceive`, `Resolve`, `End` lists, also `const`.
* **Long skips.** `advance` over more than `skip_threshold` (default 30 standard days) closes scenes,
  demotes every site to Background, and over more than `far_threshold` (default 5 years) to Statistical:
  only the polity and planetary tiers run; persons that matter are kept through ledger identities and
  re-materialised deterministically on return (age advanced, deaths settled by keyed lifespan draws,
  `Rollup` rows written for what was not simulated in detail). As built (DECISIONS.md 60):
  * A Statistical site takes one step per timeline year, at its last local midnight of the year: natural deaths,
    cataclysms, the people the history of its country counts there in the year (DECISIONS.md 66), the country with its
    wars, one `Rollup` and one `RolledUp` row. No cash
    moves: paydays and rents of these years lapse. The hurt and the ill live their days until they are well, in a
    step of their own at each local midnight (`daily::statistical_step`), in time order with the natural deaths. All bodies age at
    each local midnight.
  * A Background site runs the daily pipeline off screen, with talks in place of the acts. Days older than the
    catch-up horizon (`sim.max_catchup_days`, default 400, on a fixed grid counted from the epoch) are folded: a
    folded day ages the bodies, runs them (only those of the hurt and the ill), talks and ties decay, hazards, economy and weather, and
    logs its weather and hazard rows. No fold is longer than that: a skip over `sim.max_catchup_days` standard days, or
    over twice as many local days, is far (`Engine::is_far`), and a year of more than 800 local days is settled in parts
    (`daily::year_ends`), so what a far skip leaves to live is at most one such part. The sampled economy of longer folds
    was deleted 2026-12-29: folded days and this choice of the tier took its place.
  * At the end of a far skip the sites in focus first settle the local hazards up to their last yearly step (at most
    366 local days) and the days since it as missed days; then a new generation of residents fills the home
    settlement around the survivors (`genesis::RosterEpoch`, saved in the snapshot, 10.2).
  * One `advance` or `run_until_decision` covers at most `MAX_RUN_YEARS` = 10 000 years, because the rows of a skip
    stay in memory until its commit. A longer one is `EngineError::SpanTooLong` before anything changes (DECISIONS.md 66).

### 7.3 Level of detail

* The **focus set** is the set of observers: persons with an attached controller plus explicit watch points
  (`Engine::watch(site)`). There is no single hero focus.
* Assignment, re-evaluated at day boundaries and when an observer moves:

  | Entity | Lod | Condition |
  |---|---|---|
  | person, creature | `Scene` | in the cast of an open scene |
  | person | `Active` | materialised and in a site that contains an observer (or a watch point) |
  | person | `Background` | materialised elsewhere (kin, contacts, people with ledger identity) |
  | person | `Statistical` | everyone else: exists only as population counts of the polity model and as a generator |
  | site | `Active` / `Background` / `Statistical` | as the best Lod of an observer-relevant person in it |

* **Materialisation** is deterministic: residents of a building, a courier, mustered soldiers are derived
  from `(seed, site, natural key)` (w1 3.16) with derived ids; "generator record wins unless a ledger
  identity exists". Unobserved, unchanged materialised persons may be evicted (they re-derive identically).
* **Promotion and demotion are events** (`world.lod_changed`). Demotion folds unsimulated detail into a
  ledger `Rollup`; promotion runs the closed-form catch-up (needs, money, age) from the person's cursor.
  A Statistical site that comes back into focus first catches up its local hazards to its cursor
  (`Engine::hazards_to_cursor`), then settles its missed local days as off-screen days
  (`we_sim::daily::settle_missed`), before anybody new is materialised.
* **Scenes open automatically** (w3 8.10) when fine resolution matters: hostile stances within mutual
  detection range, a body entering water, a pursuit, a death-risk hazard event at an Active site, or a
  controller asking for one. They close by the end rules of w3 3.17. Several scenes run at once if their
  casts are disjoint (`scene_held` flag on the person).
* **Body cadence** (s06 8.1): a body is stepped at the acute cadence (1 s sub-steps) only while
  `body::is_acute` holds; otherwise the calm closed forms are exact for any step.

---

## 8. State model (no ECS), effects and events

### 8.1 What is state and what is derived

| Kind | Examples | Stored in a save? |
|---|---|---|
| Inputs | seed, `WorldConfig`, `GenesisSpec`, data-pack hash | yes (manifest) |
| Derived oracles | galaxy, star system, planet surface, sky system, weather engine, languages, political geography | no: rebuilt from the seed; fingerprints are logged and checked |
| Simulation state | clock, persons, items, whereabouts, polity state, hazard ledgers, fires, snow, knowledge, open scenes, agenda, id counters | yes (snapshot) |
| History | events, ledger rows, save points | yes (log) |
| Caches | LRU of planets, sites, weather days, percepts of the current moment | never |

### 8.2 `WorldState` (owned by `we-sim`)

~~~rust
// we-sim (sketch; the field list is the contract between we-sim, we-links and we-world)
pub struct WorldState {
    pub seed: WorldSeed,
    pub now: Instant,
    pub epoch: Epoch,
    pub planet: PlanetRef,                         // one planet per world in version 1
    pub ids: IdAlloc,
    pub people: Table<PersonId, Person>,           // materialised persons (Lod >= Background)
    pub creatures: Table<CreatureId, Creature>,
    pub sites: Table<SiteId, SiteState>,           // per settlement: lod, day cursor, place graph overlay, hazard ledger,
                                                   //   snow and water temperature cells, price shocks, the stall (`market`)
                                                   //   and the homes that hold something (`houses`)
    pub items: ItemRegistry,                       // we-space; a thing with a make-up holds its matter (`Item.lump`), the dead too
    pub strays: Vec<Stray>,                        // we-sim: remains at no known place (DECISIONS.md 112); absent while empty
    pub matter_out: MatterBook,                    // we-contracts: what left the lumps, and negative what came in; written by
                                                   //   `use_up`, `remove_item`, `remains` and the host of matter (110)
    pub burials: BTreeMap<PersonId, Burial>,       // we-sim: the dead that wait for their rite (DECISIONS.md 125)
    pub whereabouts: WhereaboutsRegistry,          // we-space
    pub ties: TieBook,                             // we-mind
    pub obligations: ObligationStore,              // we-mind
    pub knowledge: Ledger,                         // we-perception (per-agent epistemic ledger)
    pub polity: PolityState,                       // we-society (provinces, states, wars, treaties)
    pub society: SocietyStore,                     // we-society (law cases, captives, musters, groups, kin graph)
    pub names: NameRegistry,                       // we-names (overrides + language splits; empty today: nothing in the
                                                   //   running world writes it, DECISIONS.md 24, OPEN in requests/we-names.md)
    pub acts: ActsStore,                           // we-acts (traces, processes, roll counters, family states: the land
                                                   //   store is one)
    pub scenes: Table<SceneId, SceneSlot>,         // opaque to we-sim; the Scene struct lives in we-links
    pub agenda: Agenda<Wake>,
    pub gaps: GapLog,
    pub lod: Table<PersonId, Lod>,
    pub attacks: AttackLedger,                     // we-checks: one record per blow of the scene fights, taken from the scenes
                                                   //   by we-world, never pruned (DECISIONS.md 42); absent while empty
}
pub struct Person {                                // one aggregate across all tiers (s07 8.1, w1 8.5)
    pub core: PersonCore,                          // species, sex, born, origin, home site, lifespan draw key
    pub body: Option<Body>,                        // we-body; None for the dead: their matter is the item `PlanExt.remains`
    pub mind: MindState,                           // we-mind
    pub econ: Econ,                                // we-mind; food is matter in `Econ.larder` (DECISIONS.md 118)
    pub plan: Plan,                                // busy_until, where, goal
    pub langs: Vec<LangSkill>, pub literacy: Literacy,
    pub control: ControlKind,                      // Npc | External(ControllerId)
    pub cursor: Instant,                           // up to where this person has been simulated
    pub scene_held: Option<SceneId>,
}
~~~

Each store type is defined, mutated and tested in the crate named in the comment; `we-sim` only aggregates.
`WorldState` is `Clone` (speculative forks, tests) and its canonical JSON is the snapshot.

### 8.3 Systems and the single-writer rule

* A system is a function over the stores it needs:
  `fn body_day(people: &mut Table<PersonId, Person>, env: &dyn EnvOracle, ctx: &mut TickCtx)`.
  Wrappers implementing `System<WorldState>` destructure the state and call it. Borrow conflicts are solved
  by passing disjoint fields, not by interior mutability.
* A store is mutated only by functions of its owning crate. Other code requests changes through **effects**:

~~~rust
// we-contracts
pub enum Effect {
    Need { who: PersonId, need: NeedKey, delta: i32 },          Mood { who: PersonId, axis: MoodAxis, delta: i16 },
    Skill { who: PersonId, skill: SkillId, mark: bool },        Money { from: Party, to: Party, amount: Money },
    Thing { from: Party, to: Party, good: GoodId, count: i32 }, Tie { a: PersonId, b: PersonId, scale: TieScale, delta: i8 },
    Wound { who: ActorId, wound: WoundSpec },                   Learn { who: PersonId, fact: FactRef, source: Source },
    ItemState { item: ItemId, from: StateKey, to: StateKey },   ItemMade { spec: ThingSpec, by: ActorId, at: PlaceId },
    Move { who: ActorId, to: Location },                        Posture { who: ActorId, to: Posture },
    Trace { place: PlaceId, kind: TraceKind, key: TraceKey, channel: Channel, by: ActorId, life: Span },
    Offence { kind: OffenceKind, actor: PersonId, victim: Option<PersonId> },
    Process { op: ProcessOp },                                  Signal { from: ActorId, signature: Signature },
    Food { from: FoodAt, to: FoodAt, spec: SpecKey, grams: u32 },   // food is moved as matter, never as a `Thing`
    Cook { who: PersonId, by: Party, spec: SpecKey, grams: u32, way: String, seconds: u32 },
    // ... closed enum, one variant per store operation
}
~~~

  Action families, the fight resolver and scene systems return `Vec<Effect>`; `we_sim::apply_effects` routes
  each variant to its owner in order, inside one transaction per action or moment, and emits the matching
  events. Money and goods effects are double-entry (conservation is asserted, s07 8.7).
* Every mutation path ends in events; the record is the audit trail, the snapshot is the state.

### 8.4 Oracles bundle

`we_cosmos::PlanetModel` is the read-only, `Arc`-shared bundle of everything derived for the world's planet:
`{ refs, host: HostStar, system: StarSystem, planet: Arc<Planet>, sky: Arc<PlanetSystem>,
weather: Arc<WeatherEngine>, conditions: PlanetConditions, biosphere }`. `we-sim` adds the society-dependent
oracles (`PolityGeo`, `CataclysmWorld`) in `WorldOracles`, and the numbers of the physical laws of the world with the
material table (`WorldOracles::laws`, DECISIONS.md 70). Systems receive `&WorldOracles`; nothing in it
is serialized. Two ports in it are filled by `we-world`, because `we-sim` may use neither the kernel of laws nor the acts:
`WorldOracles::matter` (`MatterOracle`: what becomes of a lot in the air of a room, in a hot medium and in a burning room; exact by the
kernel or read from curves that the kernel made, DECISIONS.md 119) and `WorldOracles::rites` (`RiteOracle`: the ways of burial by custom, and the hours,
earth, stones and wood that each needs, DECISIONS.md 125). Both are None in a bare world, and then a gap says so: food stands still, nobody buries. `we-society` does not see the `Planet`: it reads the resources, rivers, lakes, ice, volcanoes, plate
boundaries and cell areas of s04 B.2 through the port method `PlanetHandle::columns` (`PlanetColumns` in
`we-contracts`), which `we_cosmos::SurfaceHandle` fills from the generated planet.

---

## 9. Controller API and NPC choice

### 9.1 Two API surfaces

| Surface | Who uses it | Sees |
|---|---|---|
| **Controller port** (`attach`, `observe`, `submit`) | a human, a script, an AI driving one person | only `Observation`; refers to others by per-observer handles |
| **God view** (`inspect`, `events`, `state`) | tools, tests, the CLI `inspect` command | engine truth with world ids; must be requested explicitly and is never mixed into a controller session |

The split is a type boundary: `Observation` and everything inside it are defined in `we-contracts` from
types that cannot hold a world id, an engine number that the senses do not give, a lifespan, a hidden law
reason, or another mind's state. The knowledge part is the sealed `AgentPort` of s08 (forgotten is
indistinguishable from never known; no time parameter).

### 9.2 Types (in `we-contracts`)

~~~rust
pub struct ControllerId(pub u64);

/// What one embodied person perceives and may do right now.
pub struct Observation {
    pub tick: ObsTick,                 // opaque counter + mode: Daily | Scene { step_s }
    pub time: PerceivedTime,           // day part, season and calendar as far as the person can tell
    pub me: SelfView,                  // own signs: needs levels, pain bands, wound tiers, posture, breath, held items, coins
    pub place: WhereView,              // kind of place, light, weather percept, exits seen, spot (near/far split),
                                       // traces seen, smelled or felt (exact key, channel, freshness band; never who left them)
    pub seen: Vec<SeenEntity>,         // who and what, at their perception level; handle, bearing, distance band, visible signs
    pub heard: Vec<HeardItem>,         // utterances at the level heard (noise, voice, words, foreign, gist) and other sounds
    pub felt: Vec<FeltItem>,           // touch, smell, vibration, contacts in a fight
    pub results: Vec<OutcomeView>,     // outcomes of own previous intents: degree category, feel code, refusal code
    pub knowledge: KnowledgeView,      // top-ranked remembered facts through the AgentPort
    pub pending: Vec<PendingItem>,     // orders, proposals, questions addressed to me
    pub menu: Vec<MenuItem>,           // ranked actions that pass the judge now
}
/// Per-observer reference: stable while the observer keeps track of the entity. Never a world id.
pub enum EntityRef { Me, Known(Handle), Stranger(Handle), Thing(Handle), Place(Handle) }
pub struct Handle(pub u32);

pub struct MenuItem {
    pub id: MoveId,                    // valid for this tick only
    pub verb: VerbKey, pub class: MoveClass, pub target: Option<EntityRef>, pub target_kind: TargetKind,
    pub cost: CostClass,               // coarse band: instant, moments, minutes, hours, days
    pub rank: u8, pub urgent: bool,
}
pub struct Intent {
    pub choice: Choice,                // Move(MoveId) | Free(Frame) | Wait | Continue
    pub speech: Option<Utterance>,     // typed speech act + optional opaque text payload, volume, addressee, language
    pub gesture: Option<Gesture>,
    pub manner: Option<Manner>,
    pub toward: Option<EntityRef>,
}
pub struct Frame { pub class: ClassId, pub roles: BTreeMap<Role, EntityRef>, pub amount: Option<Quantity> }

pub enum Decision { Act(Intent), Defer, Wait(Span) }
pub trait Controller { fn decide(&mut self, obs: &Observation) -> Decision; }
pub enum IntentIssue { NoMove, VerbNotOffered, TargetNotOffered, TargetKindWrong, VolumeNotAllowed,
                       SpeechTooLong, NoBreathForShout, AddresseeUnknown, RoleNotPerceived, Stale }
~~~

### 9.3 Engine entry points (in `we-world`)

~~~rust
impl Engine {
    // lifecycle
    pub fn genesis(seed: WorldSeed, spec: &GenesisSpec, cfg: EngineConfig, store: impl EventStore) -> Result<Engine, GenesisError>;
    pub fn open(store: impl EventStore, cfg_override: Option<EngineConfig>) -> Result<Engine, LoadError>;
    pub fn save_point(&mut self) -> Result<EventSeq, EngineError>;       // DECISIONS.md 20
    pub fn rollback(&mut self, to: EventSeq) -> Result<(), RollbackError>;
    pub fn fingerprint(&self) -> Result<Hash128, EngineError>;         // never a zero hash (DECISIONS.md 20)

    // time
    pub fn now(&self) -> Instant;
    pub fn advance(&mut self, span: Span) -> Result<StepReport, EngineError>;  // runs to the end, NPC policy for everyone silent
    pub fn step(&mut self, budget: Span) -> Result<StepReport, EngineError>;   // stops early at the next decision point

    // controller port
    pub fn candidates(&self, filter: &BodyFilter) -> Vec<Embodiable>;    // god-side helper to pick whom to embody
    pub fn attach(&mut self, who: PersonId, mode: ControlMode) -> Result<ControllerId, AttachError>;
    pub fn detach(&mut self, c: ControllerId);
    pub fn waiting(&self) -> Vec<ControllerId>;                          // controllers whose person can act now
    pub fn observe(&mut self, c: ControllerId) -> Result<Observation, ControlError>;
    pub fn motion(&self, c: ControllerId) -> Result<MotionView, ControlError>;            // for frames between two steps; changes nothing
    pub fn map(&self, c: ControllerId) -> Result<MapView, ControlError>;                  // the village he is in; changes nothing
    pub fn submit(&mut self, c: ControllerId, intent: Intent) -> Result<Vec<IntentIssue>, ControlError>;
    pub fn take_failures(&mut self) -> Vec<SceneFailure>;                // stopped scenes not reported yet, each handed out once
    pub fn watch(&mut self, site: SiteId, on: bool);                     // keep a site Active without embodying anyone
    pub fn describe(&mut self, files: &[LawFile]) -> Result<(), EngineError>;   // a book of laws (DECISIONS.md 105)
    pub fn describe_matter(&mut self, files: &[LawFile]) -> Result<(), EngineError>;   // the same, with the gravity of this world (108)
    pub fn described(&self) -> Option<&Described>;

    // god view (never reachable through a ControllerId)
    pub fn god(&self) -> GodView<'_>;                                    // state(), person(id), site(id), oracles(), events(range)
}
pub enum ControlMode { External, Scripted(Box<dyn Controller>) }
pub struct StepReport {
    pub now: Instant, pub stopped: StopReason, pub events: u64, pub waiting: Vec<ControllerId>,
    pub deferred: u64,                 // decisions this call left to the NPC policy (`advance` only)
    pub failed: Vec<SceneFailure>,     // scenes a link error stopped, not yet handed out by `take_failures`
}
pub struct SceneFailure { pub scene: SceneId, pub link: LinkId, pub point: Point, pub error: String }
pub enum StopReason { BudgetSpent, NeedDecision, ControlledPersonDied(ControllerId), WorldEnded }
~~~

### 9.4 The loop a client runs

~~~text
c = engine.attach(person, External)
loop:
    report = engine.step(budget)                      # advances until the person is free to act or the budget ends
    if report.stopped == NeedDecision:
        obs = engine.observe(c)                       # everything decided on comes from here
        issues = engine.submit(c, intent_from(obs))   # normalized: an illegal move becomes Wait, speech is cut to the budget
~~~

* **The engine never waits.** `step` returns `NeedDecision`; if the client calls `step` again without
  submitting, the person is driven by the NPC policy for that decision (`Defer`). `advance` always defers.
  A deferral is a state of its own (`Session.defer_until`) and not the autopilot, which stands until it is switched off
  (DECISIONS 83). A living attached person without the standing autopilot blocks the long skip of `advance` and
  `run_until_decision`, whether he is asked, busy or deferred: his days are lived in full.
* **Durable inputs.** Every public input (`attach`, `detach`, `submit`, `wait`, `defer`, the autopilot, `watch`) ends with a
  commit: it is durable when it returns. `wait` and `defer` are taken only at a decision point (`not_asked`) and not from who is
  on autopilot (`autopilot`); a refused one writes nothing. A `step` or `advance` of a world that is served live returns when its
  rows are written; the disk syncs them behind the answer, and the next input waits for them (DECISIONS 200).
* **The map.** `map` gives the village of the person, asked once: the ground by cells of 10 m (height, tile, biome), the
  streets, and for every place its cell, the side of its door and the house on it. It is refused where `observe` is. A place
  without a cell has `off`, the reason; `unknown` lists what the engine does not know. A place has a handle only when the
  session has one: ask again after an observation that names a new place. The plan (`WorldState.villages`) follows from seed
  and planet and is not saved; `homes::lay_villages` lays it at genesis and in `load_snapshot`. `roads` lists the roads
  between places next to each other, and every walk of the settlement is made of them: `between` (two numbers in `places`,
  from 0), `kind`, `length_m`; `at_most`: it is no longer than that, and nobody knows how long. The streets are cut at
  crossings and doors; every stretch is a place of kind "street" with a cell.
* **Frames between steps.** `motion` tells where the person and those he sees by eye were at `arena.since` and are at
  `arena.until`; the client draws the way between. It is refused where `observe` is, gives no new handles and logs
  nothing, also at a decision point. Who walks between two places has `walk.leg`: the two cells of `map` he is between and
  the share of the line he has done (`between`), or why there is none (`no_plan`, `off_plan`). Outside a scene there are
  no other points: only the place, the posture and who walks. Of his
  own walk the person knows the way and the end, of another's only the pace (DECISIONS 202).
* **Blind and simultaneous in scenes.** All observations of a moment are built before any intent is applied;
  all intents of the moment are resolved together in reaction-time order (w3 3.12).
* **Daily mode.** Outside scenes a decision point occurs when `busy_until <= now`; the menu is the judged
  catalogue of world verbs and family offers (w1 4.1 `menu`, s11 `offer`). A body outside scenes stands at its
  last daily step; before a decision point the person's body and those at his place are brought to the clock.
  Who is unconscious is not asked until he comes to; a prisoner has no `go` rows. What reached the person since the last
  observation adds up in his inbox, at most 32 rows of a kind, and `Observation.lived` tells shortly how the time between
  went by (by habit, asleep, unconscious).
* **Validation.** `submit` checks menu membership, target handles, speech budget and volume (w3 3.11), and
  for free frames that every role refers to a perceived or held entity (s11 frame validation).
* **Replay.** A run with controllers replays from the record without them. Intents and their normalized form
  are logged (`IntentSubmitted`), and so are deferrals and waits. `observe` at a decision point can change the
  session (new handles, a new menu); such a change is logged as an `Observed` input row, so that replay gives
  later handles the same numbers. The observation the engine makes itself for an `IntentSubmitted` has no row
  of its own: replay repeats it with the intent. Away from a decision point `observe` changes and logs nothing.
  A due scene moment that was made ready and waits for a controller is logged as `MomentReady` (not an input):
  replay settles the world before an input that follows a `MomentReady`, `MomentResolved` or `SceneFailed` row,
  as the run that logged them did.
* **Stopped scenes.** A link error stops its scene (w2 3.1): the scene closes and a `SceneFailed` row is
  logged. `step` and `advance` return such scenes in `StepReport.failed`. `submit`, `defer` and `wait` can stop
  a scene too but return no report, and a run that ends in an `Err` has none either: the client then calls
  `take_failures`, or finds the failures in the next report.
* **Embodiment rules.** One controller per person; a person in `Statistical` Lod must be materialised first
  (`attach` does it). When the person dies the session ends with `ControlledPersonDied`; attaching to
  another person is a new, explicit call. No memory travels between bodies.

### 9.5 How NPCs choose

Everyone without an external decision goes through the same menu and judge, in this priority:

1. **Forced moves** from the body and the fight (faint, panic flight, swept by water): not a choice.
2. **Scene policy** (`we_world::NpcPolicy`, w3 8.3): utility over the ranked menu,
   `U = class weight + need terms + fear and morale + orders and side task + relation terms`, argmax with a
   keyed tie-break; speech from the urge model with typed speech acts. Fighters use the default
   `FightController` rules of s10 (flee on panic or shock, aid downed allies, strike in reach, approach).
3. **Daily policy** (`we_mind::agency`, s07 3.10): schedule windows (sleep, meals, shift, commute) plus
   quadratic need urgency, deterministic utility choice, one level of needs-to-goals expansion (eat -> cook
   -> buy), three retries on refusal, 30-minute minimum slot. The NPC queue is ordered by
   `(busy_until, id)` on the agenda.
4. **Background summary** for `Lod::Background`: closed-form daily outcome (fed, paid, rested, aged) with the
   same keyed draws the full policy would use for health events.
5. **State-level decisions** (war, treaty, tax, succession) come from the rules of `we-society`; a hook lets
   a future controller embody a polity (s04 4), not part of version 1.

Creatures use the beast chooser of s12 (guard, graze, breed, idle) and the reaction rules of w2 3.11.


---

## 10. Data files, save format, CLI, JSON-lines API

### 10.1 Data strategy: embed by default, load only what is big

| Class | Examples | Where | How |
|---|---|---|---|
| Physical constants, small numeric tables | age tables, MET table, stellar lifetime table, VEI rates, skill table, primitive table (65 rows), fight move catalog | Rust `const` / `static` arrays indexed by enums | compiled in |
| Structured small tables | biomes, resources, food (39), make-up of things, animals, substances, craft things (160), recipes (50), materials, crops, beasts, class tables of the action families, lexicon of 64 meanings (DECISIONS.md 17) | `crates/<crate>/data/*.json` or `*.tsv` | `include_str!` + `we_core::data`, parsed once, validated by a unit test and at first use |
| Large or licensed tables | O*NET work activities for trades (DWA 2 087 rows, IWA, GWA, rules; CC BY 4.0), the Earth real-name bank (Wikidata CC0) | `data/<pack>/` at the workspace root, outside the binaries | optional `DataPack` given with `--data-dir`; listed hashes are verified; a missing pack disables the feature and logs a gap |
| Tunables | every "owner decision" of the specs | params structs with defaults (`WorldConfig` in contracts, `StarsConfig`, `ChecksParams`... in their crates), aggregated in `we_world::EngineConfig` | one JSON config file overrides defaults; `deny_unknown_fields`; `Validate` |

The numbers of the physical laws are a table in code (`we_contracts::laws::Num`), and `EngineConfig.world_laws` names those
of a world that differ. Only the empty set, the ordinary world, runs in this build; every entry is refused with a reason
(DECISIONS.md 70).

Rules: no file I/O below `we-world` except `DirStore` and `DataPack` in core; a crate works with its
embedded defaults alone; `Versions.data` stamps the embedded data and is checked on load. The stamp
is `we_core::data::data_hash` over the data files of all crates (`EMBEDDED_DATA` in
`crates/we-world/src/engine.rs`), so any edit of a table makes older saves another build's; a unit test finds a
data file that is missing from the list. Tables written as Rust constants are code and are not in it. Once packs
are used, the hashes of the loaded ones must join it (version 1 loads none, DECISIONS.md 12). Data tables are imported
once from the tables printed in the specs (and, for the large packs, from the original data files); the
Python sources are not a runtime dependency.

### 10.2 Save format

A save is a directory (`DirStore`):

~~~text
myworld/
  manifest.json        { format, engine, rng, data, seed, genesis: GenesisSpec, config: EngineConfig }
  head.anchor          { seq, hash }                       written tmp + fsync + rename after every commit
  log/000001.jsonl     one canonical-JSON row per line: { seq, at, body, hash }   (segments of 64 MiB)
  snapshot.json        canonical JSON of Snapshot { format, seed, names_generator, spec, cfg, info,
                       roster: RosterEpoch, state: WorldState, link, scenes, sessions, watch, next_controller, reported_dead,
                       ended, acts_ext, places, described }   (acts_ext is absent while empty, described while no
                       laws are described (105), places while the place graphs
                       in use are those of the state, DECISIONS.md 29, 63; the agenda is part of state)
  kept/<seq>.json      immutable save points (rollback targets)
  checkpoints/<seq>.json   optional history checkpoints of the polity model
  LOCK
~~~

* The snapshot carries two stamps of its own besides the manifest: `format`, the number of its layout
  (`we_world::engine::SNAPSHOT_FORMAT`), and `names_generator`, the hash of everything that decides which
  names the world's name service (`WorldOracles.names`) gives (`NameService::generator_hash`, s05 8.10).
  The state stores the generated display names already given to its persons and sites (DECISIONS.md 24); the
  names of people born or materialised later, with the parts taken from the recorded parents (only people born
  in the simulation have them) and from the spouse, come from the generator, so another names generator would
  give names that do not fit the stored ones. A site name is also copied into the residents' knowledge ledger
  (`home.city`), and from there into the ledger of anyone who learned it by rumor
  (`about.<teller>.home.city`, we-perception `rumor::pass_facts`). Even with the same generator, a name
  part taken from a relative may differ from that relative's stored name, above all for genesis kin and a
  head named in the spec (DECISIONS.md 24, known limit; OPEN in requests/we-names.md).
* A world has one names service (`we_world::genesis::Derived.names`): `SocietyEngine`, which names the
  political map (the source of `SiteState.name`) and the known people of the genesis home, and
  `WorldOracles.names` share it, so the one hash covers every generated name kept in the world state.
  Exception: the running polity simulator (`we_society::PolityWorld`) does not use this service. It makes the
  names in its cards (state, province, settlement, house, currency, figure) with its own generator,
  `we_society::polity::make_name` (s04 B.1; DECISIONS.md 24), so a country or settlement has another
  name there than on the map. The hash does not cover these names and the save does not hold them.
  `MapPolity` runs the simulator through the `Society` port (`Society::genesis_polity`, `PolityQuery`). The state
  card of the port (`we_contracts::polity::PolityCard`) does carry the simulator's name of the state, but
  `MapPolity` takes only numbers, ids and laws from it (`we_sim::society::facts_of`). Until `PolityWorld` takes
  the shared service (OPEN in requests/we-society.md), no code may show or store a name from its cards.
* Load = verify anchor and chain tail, compare manifest.json with the manifest row of the log
  (`Record::versions`; a difference is `LoadError::Store(StoreError::VersionMismatch { found })`, where `found`
  is what manifest.json says), check `Versions` against this build, load `snapshot.json` (its `format`
  must be this build's), compare its names generator hash with that of this build
  (`we_world::engine::names_generator`, which depends on neither seed, spec nor configuration; a difference is
  refused with `LoadError::NamesGenerator { save, engine }` before anything is derived), rebuild oracles from
  the seed, compare logged oracle fingerprints
  (`cosmos.planet_materialized` and friends), compare the derived home site and genesis year with `info` of the
  snapshot, replay the rows after the snapshot's mark if any. `rollback`
  makes the same two snapshot checks on the save point and refuses it before the world is touched, with
  `RollbackError::VersionMismatch` or `RollbackError::NamesGenerator` (CLI: exit 3 and the same codes as on
  open).
* Laws described to a world (`Engine::describe`, DECISIONS.md 105) stand whole in one row of the log; the snapshot
  names the row and the hashes of its files and of its book. `open` and `rollback` read the book from that row before
  anything is changed, and refuse a row that is not the one described (`Snapshot`, with the number of the row).
* A commit writes the snapshot to `snapshot.json.pending`, then the rows, then renames the file. If the rename
  was interrupted or failed, the last `Snapshot` mark of the log names the pending file (rows may follow it): a
  writable open finishes the rename, a read-only open reads the pending file and changes nothing. A live writer
  reports the failure through `anchor_lag` and finishes the rename before its next append, which is refused
  (`StoreError::Io`) while the rename still fails. Any other pending file is an orphan. A head anchor that could
  not be written is reported the same way and catches up on the next commit or writable open. A read-only open
  reads `anchor_lag` from the files: a committed pending snapshot, an anchor behind the head.
* A store that fails while `Engine::open` commits the `Resumed` row is `LoadError::Store` (CLI: exit 4 for an I/O
  error), not `LoadError::Replay`, which is only for a log that does not replay.
* The configuration of a save is the one in its current snapshot. Opening with a changed configuration writes a
  snapshot together with the `Resumed` row, and a rollback to a save point of another configuration writes one
  together with the `RolledBack` row (the engine keeps its own configuration), so later rows are replayed under
  the configuration they were made with. If the commit of the `RolledBack` row fails, the snapshot stays due and
  is written with the retry, before any further input is accepted. An override may change neither a
  genesis-defining key (`EngineConfig::WORLD_KEYS`) nor the home or genesis year derived from the seed: genesis
  tests the home with the body model under `cfg.sim`, so a `sim` override that moves the home or the year is
  refused with `LoadError::WorldKeys` before anything is written; the same difference under the saved `sim` is
  `LoadError::Drift`. The law numbers of a world (`world_laws`, 10.1) are such a genesis-defining key; an ordinary world
  has no such key in its save. Only the tail logged before the override may diverge. A read-only open writes nothing.
* Snapshot policy: at every `save_point`, at clean exit, and every N committed rows (default 50 000).
* `Engine::fingerprint()` = BLAKE2b-128 of the canonical snapshot (without caches): the regression primitive.
* Compatibility: a change of the snapshot layout or of its meaning bumps `SNAPSHOT_FORMAT`
  (`we_world::engine`), the number stored in the snapshot itself; the manifest `format` (we-core
  `FORMAT_VERSION`) bumps on any change of the record layout, next to the engine, RNG and data stamps of
  `Versions`. A change of the RNG domains (a name added to or removed from the draws, or another key layout)
  bumps one of the two, by the crate that owns the domain: `FORMAT_VERSION` for the domains of we-core (the
  ids of ledger entities and the root of all streams), `SNAPSHOT_FORMAT` for those of every other crate. Their
  draws only reach what a load derives again from the seed or replays after the snapshot, and no load, replay or
  rollback gets there before the number in the snapshot is checked. So the three domains of we-society that
  DECISIONS.md 41 removes (`society.civ.body`, `society.address`, `society.civ.space`) are covered by
  `SNAPSHOT_FORMAT` 10, and `FORMAT_VERSION` stays 1. `SNAPSHOT_FORMAT` 13 (DECISIONS.md 52) keeps the layout of 12
  but not its meaning: a load derives the society from the planet columns (`PlanetHandle::columns`, 8.4) where
  format 12 estimated them, which moves sites, maps, homes and polities, and the domain `society.home` has a new
  draw key, `("job", person)`, for the occupations of the known people of the genesis home. `FORMAT_VERSION` stays
  1 here too. `SNAPSHOT_FORMAT` 15 (DECISIONS.md 60) adds the field `roster`. `SNAPSHOT_FORMAT` 17
  (DECISIONS.md 65, 66, 67, 69) adds `WhereaboutsRegistry.trail`, `Wildfire.seen`, `PlanExt.acts_from`,
  `Captive.until`, `SiteState.polity_lost` and `SocietyScene.left_fled`, and drops `LinkConfig.draw_s`.
  `SNAPSHOT_FORMAT` 18 (DECISIONS.md 79) takes the values of the Earth out of the state: the air of a scene, the
  gravity and pressure of a body environment and a fight, the share of the year of a population event, the place of a
  bare world (`EngineConfig::bare_place`). `SNAPSHOT_FORMAT` 20 (DECISIONS.md 105, 107) stands for the described
  book of laws, for illnesses that run in standard days and for the care of the body. `SNAPSHOT_FORMAT` 21 (DECISIONS.md 108 to
  116) stands for matter as one thing: `Item.lump`, `WorldState.strays` and `matter_out`, `PlanExt.remains`, and no food states, no
  `food_aged` and no carcasses in the land store. `SNAPSHOT_FORMAT` 22 (DECISIONS.md 118 to 127) stands for food, the dead and fire as one
  matter: `Econ.larder`, `SiteState.market`, `houses`, `struck` and `named0`, `WorldState.burials`, `Lump.alight` and `Lump.past`, fires that hold a lump, and no
  counters of food. `SNAPSHOT_FORMAT` covers everything the snapshot
  embeds, the we-sim `WorldState` and all its tables included: a change in a lower crate bumps it too, and it is the only number
  a load checks for them. The data stamp is the hash of every embedded data file (10.1), so it
  refuses an old save after any table change; the names generator hash also covers the version and the settings of
  the names generator. Version 1 offers no migration, only a clear refusal: `LoadError::VersionMismatch` naming
  both sides for the manifest or for another snapshot format, `LoadError::NamesGenerator` naming both hashes for
  another names generator.
* Compression is not part of version 1 (plain JSON); a `.gz` variant can be added in `DirStore` later
  without touching hashes, which are always over uncompressed bytes.

### 10.3 CLI (`we`, crate `we-cli`, `clap`)

~~~text
we new      <dir> --seed <u64> [--genesis spec.json] [--config cfg.json] [--data-dir <dir>]
we run      <dir> (--days <n> | --years <y> | --minutes <m> | --until <instant>) [--save-every <rows>] [--quiet]
we inspect  <dir> [world | planet | sky --at <lat,lon> | weather --at <lat,lon> [--hours n]
                   | site <id> | polity <id> | person <id> | people [--site <id>] | events [--since <seq>] [--kind <prefix>]
                   | gaps | fingerprint]                      # god view, JSON to stdout
we observe  <dir> --person <id> [--steps <n>] [--interactive]  # prints Observation JSON; interactive reads Intent JSON lines
we serve    <dir> [--god]                                      # headless JSON-lines session on stdin/stdout
we verify   <dir> [--replay]                                   # chain, anchor, snapshots, manifest, versions,
                                                               # snapshot format, names generator
we rollback <dir> --to <seq>
we config   [--pending] [--defaults]                           # undecided keys; dump default config
we laws try <file>                                             # what happens when two described things meet; no save
we laws check <file>... [--alone] [--laws-dir <dir>]           # a verdict for each row of files with formulas, laws or things
we laws calc <id> [name=value]... [--laws-dir <dir>]           # the value of one formula; values carry units: "T=300 K"
we laws run <file> --for <time> [--at <time>]... [--seen-from <distance>]... [--laws-dir <dir>]  # the things of a file in a world of their own, by the laws of the book
we laws why <thing> <law> [--file <file>] [--laws-dir <dir>]   # why a law does or does not act on a thing
~~~

Exit codes: 0 ok, 1 usage, 2 verification failed, 3 version mismatch (including a save of another snapshot
format, error code `version_mismatch`, or of another names generator, error code `names_generator`),
4 runtime failure (I/O, a locked save, a genesis that found no place, an engine that cannot finish a step, a
snapshot or a commit; DECISIONS.md 20; for every command that reads a save without the lock of its writer (`config --dir`, `inspect`, `verify`, `rollback`
without `--to`, `serve` and `observe` with `--dry-run`) also a save whose snapshot a live writer kept replacing
during the read, error code `busy`). All output is JSON or JSON lines unless `--pretty` is given; there is
no prose output.

`laws try` reads a `ContactTry` (`we_contracts::matter`; `we laws try --help` shows one) and prints the answer of the contact
law by the ordinary numbers (DECISIONS.md 70). It opens no save and no world. A file that cannot be read, describes no valid
meeting, names a material that is no row of the table or gives no finite answer is a usage error (code `contact`). A number that the laws lack is part of the answer (`not_known`), exit 0.

`laws check` and `laws calc` read `library.json` and `book.json`, and `check` also `things.json` and `matter.json`, at run time (DECISIONS.md 72), from `laws/` of
the repository the binary was built from or from `--laws-dir`; a missing one is a usage error (code `laws`) that names the
path and the flag. They open no save and no world. `check` puts the given files on top of the shipped ones (with `--alone`
only on top of the library) and prints `files`, the `rows` of the given files with `ok`, `faults` and `notes`, the settings
that a file `changed` and, if the book is accepted, its `hash`. A shipped row is listed only if it has a fault now. Exit 0: no
fault; exit 1: a fault in a row, or a file that cannot be read. `calc` prints value, unit, status, valid range, sources, the
kept formula behind an alias and the group with its preferred formula, exit 0. A value outside the range of the formula has
no answer (code `gap`, exit 1); an unknown id, a missing input or a wrong unit is a usage error (code `laws`, exit 1).

`new` describes `library.json`, `book.json` and `matter.json` of the repository to the new world after its genesis (DECISIONS.md 108). They then
stand in the log of the save. If one is missing or refused (code `laws`, exit 1), no save is left behind.

`laws run` and `laws why` read `library.json`, `book.json` and `things.json` in the same way and open no save (DECISIONS.md 72). `run` places the things of the
file at instant 0 and prints `wakes`, the `states` of nodes and links at each `--at` and at the end, `events`, `gaps`, what went to
and came from the `outside`, and `books`; exit 1 if the books do not close to the last grain. A time is a number and a unit: `ms`, `s`, `m` or `min` (both
minutes), `h`, `d` (86 400 s) or `y` (365 days), such as `90s` or `1.5h`, rounded to whole ms. `--at` may be given several times;
the instants are sorted, one given twice is told once, and one after `--for` is refused. An `--at` changes no bit of what comes
after it. `--seen-from` (a number and `mm`, `cm`, `m` or `km`, several times if wished) adds `seen`: for each instant of `states` and each
distance everything that is sent, its `delay_ms` and what is `felt` of it there, or under `gaps` why that cannot be told.
`why` places the thing alone, one of the shipped files or of `--file`, and prints the `places` where the letters of the
law fit: whether it `acts` there, whether its condition holds `now`, and else each word that it `lacks` with unit and meaning, or
another reason under `because`. If the letters fit nowhere, `hint` says what the law needs. A file with any fault, a time that
cannot be kept, or a thing that needs something not in this build is a usage error (code `laws`).

`run` checks the span arguments before it opens the save, so a run refused for them (code `span`) does not store
the configuration of `--config` / `--save-every`. A run of more than 10 000 years is a usage error too (code
`span_too_long`, 7.2), found once the clock of the save is known; with `--live` the limit does not apply, because the run is cut
into short ones. A span over the limit and an instant before the clock of the save (code `past_target`) are refused before
the configuration is stored.

`inspect weather` takes 1 to 336 hours; another number is a usage error (code `hours`), never a shorter answer.

`observe` on a person who has an open session continues it (`continued` in the first line) and, without `--keep`, detaches him
at the end.

`verify` reports the snapshot format (`version_mismatch`) and the names generator (`names_generator`) with
exit 3 also without `--replay`, which adds a full read-only open of the world. A save without a snapshot is the
problem `empty` (exit 2). A snapshot of this format whose format number, names hash, seed, spec or cfg does not
decode is the problem `snapshot` (exit 2), with the texts in `snapshot_errors`. The snapshot of a save whose
manifest versions are not those of this build (problem `version` or `data`, exit 3) is not decoded: its format,
names generator, seed, spec and cfg are neither compared nor reported as `snapshot`. The `match` fields of
`versions.snapshot_format` and `versions.names_generator` and the `*_match` fields of `world_file` are null when
nothing could be compared (a snapshot that is damaged, missing, or of another build or format, a field that does
not decode, or a save whose manifest.json disagrees with the log). Save points that cannot be listed are the problem
`kept_missing`, with the text in `record.save_points.error`.

`anchor_lag` in the final object of `new`, `run`, `observe` and `rollback --to` says what the last commit could not
finish after its rows were durable (10.2), or is null. The command still succeeds: no row is lost, but until the
anchor catches up the rows after it are not protected against a cut tail. `verify` has the state of the files in
`record.anchor_lag`. It is no problem of the save (exit 0), and beside a live writer it can be a commit that is
just being finished.

A manifest.json that names this build but disagrees with the manifest row of the log is a damaged save, not a
save of another build: `verify` and every command that opens the world or reads its saved configuration report
it as `manifest_mismatch`, exit 2. This holds whatever format number or names generator hash the snapshot shows:
`verify` does not read the stamps of such a save.
The decision is made once, in the conversion of `StoreError::VersionMismatch` to the CLI error
(`crates/we-cli/src/error.rs`): `found` equal to the versions of this build is `manifest_mismatch`, any other
`found` is `version_mismatch`, exit 3.

### 10.4 Headless JSON-lines API (`we serve`)

One request per line on stdin, one response per line on stdout, strictly in order; `id` is echoed.
Unsolicited lines come only after a `subscribe`: `{"event": ...}`, or
`{"event_error":{"code":"store","detail":...,"from":n,"to":m}}` when the log rows n..=m cannot be read; those
rows stay due, and each later request tries them again. A `subscribe` during an active subscription only
replaces its `kinds`: undelivered rows stay due, under the new kinds, and `from` in its response is the first of
them. `unsubscribe` gives them up; a new subscription starts at the head.
A response, success or failure, also has `"failed":[{scene, link, point, error}]` when a link error stopped
scenes (w2 3.1) that no earlier response named; each is named once (9.4 Stopped scenes).
The responses to `info`, `close` and `quit` have `anchor_lag` (10.3). A session that ends with its input instead of
`quit` has no response after its last commit; `we verify` shows a lag of that commit.
A line that is not UTF-8 is answered with `bad_json` and an unknown field with `bad_request`, before anything runs; the session
goes on. `wait` and `defer` with nothing to decide are refused (`not_asked`), for a person on autopilot with `autopilot`. `info`
lists the open `sessions` with their modes. Ids are text, because they are too big for the numbers of many JSON readers. The
protocol number (`format` of `hello`) is 2.

~~~text
-> {"id":1,"op":"hello"}
<- {"id":1,"ok":true,"engine":"0.1.0","format":2,"now":{"minute":7257600000,"ms":0},"fingerprint":"9f..."}
-> {"id":2,"op":"candidates","filter":{"site":"...","adult":true,"limit":5}}
<- {"id":2,"ok":true,"people":[{"person":"p_00c3...","age_band":"adult","site":"..."}]}
-> {"id":3,"op":"attach","person":"p_00c3..."}
<- {"id":3,"ok":true,"controller":1}
-> {"id":4,"op":"step","budget_ms":3600000}
<- {"id":4,"ok":true,"now":{...},"stopped":"need_decision","waiting":[1]}
-> {"id":5,"op":"observe","controller":1}
<- {"id":5,"ok":true,"observation":{"tick":...,"me":{...},"seen":[...],"menu":[{"id":3,"verb":"eat",...}]}}
-> {"id":6,"op":"submit","controller":1,"intent":{"choice":{"move":3}}}
<- {"id":6,"ok":true,"issues":[]}
-> {"id":7,"op":"advance","span_ms":86400000}
-> {"id":8,"op":"save_point"}        -> {"id":9,"op":"rollback","to":1234}
-> {"id":10,"op":"fingerprint"}      -> {"id":11,"op":"detach","controller":1}   -> {"id":12,"op":"quit"}
-> {"id":14,"op":"motion","controller":1}
<- {"id":14,"ok":true,"motion":{"now":{...},"place":{"place":2},"arena":{"side_m":4.0,"door":[4.0,2.0],"since":{...},"until":{...}},
    "me":{"who":"me","to":[2.0,2.79],"facing":180.0,"posture":"stand"},
    "seen":[{"who":{"known":4},"from":[1.1,2.0],"to":[1.58,2.66],"facing":147.0,"posture":"stand"}]}}   (empty fields are left out)
-> {"id":15,"op":"map","controller":1}
<- {"id":15,"ok":true,"map":{"site":{...},"ground":{"cell_m":10.0,"elev_m":[[...]],"tiles":["__#=..."],"legend":{"#":"house"},"land":[[0]],"biomes":["taiga"],
    "streets":[{"number":0,"eastward":true,"line":9}],"crossing":[19,21],"market":[[20,22],...],"water":null},
    "places":[{"kind":"room","address":{"street":0,"house":73,"flat":null},"cell":[36,10],"door":"south",
      "outside":{"width_m":4.08,"depth_m":4.08,"storeys":1,"eaves_m":1.9,"ridge_m":3.08},"walls":{...},"roof":{...},"windows":{...}}],
    "roads":[{"between":[0,1],"kind":"street","length_m":21.2},{"between":[14,2],"kind":"door","length_m":10.0}],
    "unknown":["..."]}}   (rows go from the south to the north, cells from the west to the east)
god-only (need --god): "inspect" (same selectors as the CLI), "events" {since, kind}, "subscribe" {kinds}, "watch" {site}
<- {"id":13,"ok":false,"error":{"code":"not_attached","detail":"..."}}
~~~

The wire types are the serde forms of the `we-contracts` and `we-world` types; the protocol module lives in
`we-cli` and adds nothing but the envelope. No sockets, no async: a wrapper process can bridge to anything.

---

## 11. Testing strategy

Per crate (`cargo test -p <crate>`):

1. **Ported cases.** Every spec has a section "invariants and test cases to port"; each listed case becomes a
   unit test named after its spec item. Reference vectors that do not depend on the RNG (all sampled inputs
   overridden: Earth preset planet, Sun/Earth/Moon sky system, Solar System orbits, degree table, body age
   tables, physics formulas) are ported with their numbers and tolerances.
2. **Data validation tests.** Every embedded table parses, has unique keys and satisfies its spec rules.
3. **Property tests** (`proptest`, dev-dependency): invariants stated as properties. Minimum set per crate:
   determinism (same inputs twice), order independence (query order shuffled), split invariance (interval
   cut at arbitrary points), serde round trip (`from(to(x)) == x` and identical canonical bytes), range
   invariants (shares in 0..=1, conservation of money and mass, monotone clocks), "cache off equals cache on".
4. **Statistical tests** with fixed seeds and wide tolerances for distributions (IMF, Poisson counts, storm
   rates, name collisions); they replace hash-dependent Python goldens.
5. **Regression list.** Each Python bug a spec lists as fixed gets a test that fails on the old behaviour.

Workspace level (`we-world/tests`, `we-cli/tests`):

6. **Determinism goldens.** `tests/golden/*.json`: for a small matrix of (seed, genesis, script) the world
   fingerprint after genesis, +1 day, +30 days, +1 year, +1000 years, and after a scripted scene. Regenerate
   one golden per run with `WE_BLESS=1 WE_BLESS_ONLY=<test name> WE_BLESS_REASON="<why>"`: the harness logs
   each changed key with the reason in `BLESS_LOG.md`, and `golden_log.rs` fails on a value that is not the
   latest one logged for its key. The harness refuses a bless without a test name or a reason, and any
   `WE_BLESS` under CI; `scripts/check.sh` refuses `WE_BLESS` too. Same matrix must match on x86_64 and
   aarch64 and in debug and release: the `default` and `release-goldens` stages of `scripts/check.sh` compare
   the two profiles with the same json files; nothing checks aarch64 yet.
7. **Step-size independence.** `advance(10 y)` equals `4 x advance(2.5 y)`; a day equals 1440 one-minute steps
   (outside scenes).
8. **Replay.** Run with a scripted controller, save, reload, compare fingerprints; replay the log from a kept
   snapshot with the logged intents and compare; rollback then re-run gives the same branch fingerprint.
9. **No-leak tests for the controller port.** Type-level first; plus a property test that serializes every
   `Observation` of a run and asserts that no world id text (`p_`, `c_`, `t_`, `a_` + 16 hex) and no field
   outside the whitelisted schema occurs, and that an unperceived entity never gets a handle.
10. **Domain and kind uniqueness.** RNG domains and event kinds collected from all crates are unique.
11. **Layering test.** `cargo metadata` is checked against the edge list of section 4.
12. **Conservation and sanity sweeps.** A 10-year run of a small world asserts: population accounting
    (s01 3.5 `population_errors` is empty at each year boundary), money conservation, no person in two
    places, every death emitted once, no gap code of class "must not happen".

Lints for every crate (`[workspace.lints]`): `unsafe_code = forbid`, clippy `disallowed-types` (HashMap,
HashSet) and `disallowed-methods` (std float transcendentals, `f64::mul_add`), `unwrap_used = warn`. The two
`disallowed` lists are in `clippy.toml`. Bans on `std::time::SystemTime::now` and `std::env::var` are planned but
not yet in `clippy.toml` (open in `requests/we-world.md`), so clippy does not catch either call.

There is no CI service. `scripts/check.sh` is the full test run: the default suite (`cargo test --workspace`),
the `nbody` feature of `we-astro`, every `#[ignore]` test, and the goldens of item 6 in the release profile.
It does not lint: run `cargo fmt --check` and `cargo clippy --workspace --features we-astro/nbody -- -D warnings`
by hand. The feature is named because only test builds turn `nbody` on by themselves; without it clippy skips
`crates/we-astro/src/orbits/nbody.rs`. The tree does not pass `cargo fmt --check` yet (open in
`requests/we-world.md`).

Performance budgets are `#[ignore]` tests, not part of the default run. The only one so far is
`performance_targets` in `we-sky` (24 weather hours at a fresh site, `planet_month`), run by the `ignored`
stage of `scripts/check.sh`. Budgets for planet generation, one simulated day of a 500-person settlement and
a 20-fighter moment are planned but not written, so no check covers them.

---

## 12. Cross-spec conflicts resolved, amendments, dropped parts

| # | Conflict or gap | Decision |
|---|---|---|
| 1 | Six RNG schemes; p6 and s02 ask to keep Python-exact hashing, w1/s03/s07/p4/p5 say it is not needed | One scheme (5.3). No Python bit-compatibility. Hash-dependent vectors (s02 `h64`, p6 dice, s05 name hashes, s04 history fingerprints) are regenerated as this engine's goldens |
| 2 | Time bases: minutes (w1), f64 seconds (p3), hours (p4), Julian years (p2), f64 years (p1, p5, s08), ms proposals | `Instant` + `Epoch` conversions (5.2). Knowledge and recognition use the standard year (fixes s08 B1) |
| 3 | Three calendars (p3 uniform-leap, p4 fast-rotator packing, w1 local day and week) | One `Calendar` in `we-sky`: p3's O(1) calendar with p4's conventional-day rule; weather months and world local days come from it; weather hour 0 is pinned by an equinox offset computed in `we-sky`. Ages stay in standard years |
| 4 | Host star defined three times (p1 model, p2 `L = M^4`, s03 own mass-luminosity law) | `we_astro::stars` is the single source. **Amendment to s03**: `PlanetOverrides` gains `star_luminosity`, `star_radius`, `star_teff`; `we-cosmos` always passes them. `orbits::generate_system` takes the star as input |
| 5 | Moons generated three times (p2 generator, p3 fate judge, s03 sampler) | Assembly order in `we-cosmos`: orbits draws planets, home world, moons and spin -> `sky::build_system` judges moon fate, lock and day -> the surviving moons, rotation and obliquity go to `planet::generate` as overrides. s03's own sampling remains only for stand-alone use |
| 6 | Impact and stellar-event rates in p1, p2 and p5 | p5's tiered schedule is the world's schedule. Its size-frequency survivors are injected: impacts from `orbits::impact_rate_per_year`, supernova/GRB tiers replaced by `stars::severe_events_between` when a galaxy is attached; p5's built-in laws are the fallback |
| 7 | Who owns the reference body tables: p6 or s06 (each recommends itself) | `we-checks` (lower layer) owns age tables, capacities, combat tolerances, cold kernel; `we-body` builds on them |
| 8 | Shared scales needed by both `we-checks` and `we-contracts` in the same wave | `Degree`, `Difficulty`, `BodyPart`, `SkillId` live in `we_core::scale`; nothing else domain-specific is allowed in core |
| 9 | s01: "middle crates never depend on each other, everything through injected ports" | Relaxed to the layering rules of section 4: direct dependencies downward, contract values sideways, traits upward |
| 10 | Sky light specified in p6 (3.17) but needs ephemeris and clouds | Lives in `we-sky`; takes cloud and fog as plain numbers |
| 11 | s09 is 14 000 lines | Split into `we-environ` (point environment, fire, materials, buildings, terrain patch) and `we-space` (graph, movement, arena, items) |
| 12 | Two things called "scene": s10 wild patch (410 m, minute steps, fauna) and w3 stage (moments, cast) | "Scene" means the w3 moment loop. The wild patch (`patch` module of `we-sim`) was deleted 2026-12-29, never reached by a running world; the animals of the open country come into scenes from `we_sim::wild` |
| 13 | World and scene referencing each other (w1 steps scenes, w3 scenes mutate the world, w2 links see both) | State in `we-sim`, scene context and systems in `we-links`, loop and facade in `we-world`; daily verbs reach scenes through the `ActExecutor` trait |
| 14 | Three "move" records (`ActionRequest`, `Move`, `Intent`) | Controllers produce `Intent`; `we-world` compiles it to `ActionRequest` (world verbs), `Frame` (families) or `Move` (fight) |
| 15 | s04 covers only parts A, B, K | See open question 1. Until the missing parts are specified, `we-society` implements law, muster, sides, status and home generation from s01 3.14 and w1 3.18, 3.22-3.24, and runs the history in the "Emergent" mode of s04 8.2 (no dependency on the unspecified chronicle) |
| 16 | SQLite record, zlib-hashed snapshots, Russian row tags | `EventStore` trait with memory and directory stores; hashes over canonical JSON; English enum tags |
| 17 | String ids with meaning ("mother", "hero", "res.<building>...") | Typed u64 ids; kinship is a relation graph; natural keys only feed `derive_id` |
| 18 | Hidden world laws, Wanderer, anchoring, body capture, the 1000 c journey and star tube (s02 2.5, 3.4, 3.6, 3.7; w1 3.34) | Book canon: dropped, with no feature flag (owner decision, DECISIONS.md 2). `we-cosmos` has no `wanderer` feature and no trajectory or tube code; the s02 6 tube invariants have no counterpart |
| 19 | [NEW] proposals inside the specs | Structural ones named in this document are adopted (typed ids, effects, LOD, controller API, scenes in place, single calendar). Behavioural ones (new needs, trade flows, real dynasties, weather overlays...) are implemented behind config flags that default to the Python-parity behaviour unless the spec marks the old behaviour as a bug |

Dropped everywhere: LLM prompts and parsers, Russian word tables and morphology (kept only as the optional
orthography/inflection plugin interface of `we-names`), golden/full build modes, owner-approval registries,
the hero, sealed HMAC results, Python import-policy tests.

---

## 13. Build waves

A wave starts when all crates of the previous waves compile and pass their tests. Inside a wave every crate
can be implemented by an independent agent: no crate depends on another crate of its own wave.

| Wave | Crates (parallel) | Gate before the next wave |
|---|---|---|
| 0 | `we-core` | section 6 API complete, tests of section 6 green, RNG vectors frozen, `RNG_VERSION = 1` |
| 1 | `we-contracts`, `we-astro`, `we-sky`, `we-checks`, `we-names`, `we-planet`, `we-laws` | each crate's ported tests green; Earth-preset planet, Sun-Earth-Moon sky and Solar System vectors match; every worked example of `laws/library.json` holds |
| 2 | `we-cosmos`, `we-body`, `we-perception`, `we-environ`, `we-fight`, `we-acts` | `PlanetModel` builds for seeds 0..29 with consistent star/orbit/planet/sky numbers; fight and acts pass with stub ports |
| 3 | `we-society`, `we-mind`, `we-space`, `we-hazards` | political map passes `population_errors`; place graph connected; hazard day step deterministic |
| 4 | `we-sim`, `we-acts-material`, `we-acts-social` | a world can be created and advanced by days without scenes; step-size independence holds; family catalogs load and validate |
| 5 | `we-links` | every scene system runs against a hand-built `Scene` fixture |
| 6 | `we-world` | determinism goldens, replay, no-leak tests, 10-year sanity sweep |
| 7 | `we-cli` | CLI and JSON-lines end-to-end tests |

Notes for the orchestrator:

* Waves 1 and 2 hold 13 of the 24 crates and about half of the code; they are the widest.
* Large crates can be split among sub-agents *by module* after one agent has written the crate's `lib.rs`
  with the public types: `we-astro` (stars | orbits), `we-sky` (system+sky+tides | weather), `we-body`
  (needs+reserves | acute state | injury+healing+illness | read-outs), `we-space`, `we-acts-material` and
  `we-acts-social` (one sub-agent per family), `we-sim` (state+actions | daily pipeline | society bridges |
  patch), `we-links` (one per system), `we-world` (scene loop | engine and controllers | persistence).
* Every agent gets: this file, its spec file(s), the public API (rustdoc or `lib.rs`) of the crates it may
  depend on, and the rule "do not edit other crates; report a needed change of a lower crate instead".
* `we-contracts` is consumed by 17 crates. Its first deliverable in wave 1 should be the complete type
  surface (compiling, with validation and serde); consistency checks and tests can follow in the same wave.
* The pending parts of s04 (open question 1) must be specified before wave 3 starts; readers can do this
  while waves 0..2 are built.

---

## 14. Open questions

1. **s04 is incomplete.** Parts C (civilisation chronicle and knowledge tree), D (sides, status, law), E
   (muster, command, engagement, allocation, group scenes), F (service facade, first home) and the polity
   test files were not read. Five reader tasks are needed before wave 3. Decision 15 is the fallback.
2. **Wanderer mechanics.** Answered (DECISIONS.md 2): dropped as book canon, with no feature flag
   (decision 18).
3. **No Python bit-compatibility** (decision 1). Confirm that reproducing Python outputs number for number is
   not wanted anywhere (dice, names, planets, histories).
4. **Names.** Default orthography is Latin with no inflection; the Russian Cyrillic orthography and declension
   plugin and the Earth real-name bank would be optional extras. Wanted in version 1 or not at all?
5. **Extra dependencies** `blake2` and `libm` beyond the suggested list (section 2). The alternative is
   hand-written BLAKE2b and hand-written transcendentals inside `we-core`.
6. **Storage.** Directory of JSON-lines segments instead of SQLite; no compression in version 1.
7. **One planet per world** in version 1 (the address tree exists, but only one planet is simulated).
   Multi-planet worlds would need per-planet `WorldState` partitions.
8. **How much is materialised at genesis.** Default: one Active settlement around the genesis household,
   residents materialised lazily, everything else Statistical. Is a fully populated settlement (thousands
   of persons at Active tier) a goal for version 1? It decides the performance budget of `we-sim`.
9. **[NEW] mechanics** proposed by the specs (decision 19): parity-first with flags, as decided here, or
   adopt the improved behaviour as the default from the start?
10. **Large data packs.** The O*NET trade tables and the name bank must be copied from the original data
    files once; confirm that those files may be used and where the packs should live.
11. **Crate count** is 24, above the 12..20 target (section 3). The cheapest merges, if wanted:
    `we-fight` into `we-acts`, `we-cli` into `we-world` as a binary target, `we-names` into `we-society`.
12. **Parallel execution.** Single-threaded in version 1. Planet generation, weather tiles and perception
    passes are the first candidates for ordered `rayon` maps if speed becomes a problem.
13. **Test coverage of the source.** Body, world and scene specs (s06, w1, w3) list bugs found by reading
    only, because the Python tests could not be run there; their "known bugs" sections deserve a second look
    during implementation.


---

## Critic corrections

Appended by the completeness critic. Each item amends the section it names; where it contradicts the text above,
this section wins.

### C1. Ownership of Python packages not named above

| Python source | Mechanic | Crate |
|---|---|---|
| `sim/physics_link/sky_light.py` | sky light from ephemeris, cloud and fog (p6 3.17, p3) | `we-sky` (already decision 10) |
| `sim/physics_link/weather.py`, `sim/world/scene_weather.py` | climate cell -> weather engine adapter, weather at a site and hour | adapter in `we-cosmos::assembly`; per-site glue in `we-sim` (w1 3.27) |
| `sim/physics_link/checks.py`, `physics/integration_check/adapters.py` | planet -> cataclysm planet input (p5) | `we-cosmos::assembly` builds the plain-number input; `we-hazards` consumes it |
| `physics/integration_check/*` (run_chain, sweep, fingerprint) | star -> orbits -> planet -> sky -> weather -> hazards chain | not a runtime module: the wave-2 gate test in `we-cosmos/tests/chain.rs`, extended with hazards in `we-world/tests/chain.rs` |
| `sim/body/scene_state.py`, `scene_peers.py`, `scene_hooks.py`, `scene_view.py` | acute step, peers, verb -> body action, actor sheet (s06 3.26-3.27) | `we-body` (pure functions); calling them per moment is the body system of `we-links` |
| `sim/knowledge/port.py`, `mind_link.py`, `terms.py`; `sim/agents/interface.py` | `AgentPort`, mind-to-ledger link, term keys; agent stub | `we-perception::knowledge`; the agent stub is replaced by `Controller` (section 9) |
| `sim/stage/{speakers,speak_urge,speech_time,step_events,move_events,intent,loop,director,inputs}` | who speaks, speech duration, moment events, intent intake, moment loop | `we-world` (w3). All other `sim/stage` modules are prose or prompt glue and are dropped (w3 drop list) |
| `sim/society/{status,sides,law,muster,command,engagement*,allocation,group_social}` | pure rules of sides, status signs, law cases, mustering, orders | `we-society` |
| `sim/society/scene_social.py` | social reactions inside a scene | society system of `we-links` (w2 3.9), calling `we-society` rules |
| `sim/society/{first_home,service_home,service_place,service_map}` | birthplace, home and household generation, place lookup | generation rules in `we-society`; materialising into `WorldState` in `we-sim` (w1 3.17-3.18) |
| `sim/society/{chronicle,tree,civ_link}` | civilisation chronicle, knowledge tree, rung -> tech tier | `we-society::civ` (see C2) |
| `sim/laws/*`, `sim/cosmos/{trajectory,tube}.py`, `sim/compat/hidden_rules.py` | hidden laws, anchor, Wanderer | dropped, no feature flag (decision 18, DECISIONS.md 2) |
| `sim/compat/*`, `sim/world/society_enemy_words.py`, `sim/world/world_text.py` (prose part) | re-export shims, Russian word lists | dropped |

### C2. Gap: the tech tier has no source until s04 part C is written

s04 parts A and B need a tech tier per species and year (`reach_km[t]`, `tech0`, `changes`, PolityGeo at
`tech(origin)`), which comes from `chronicle` / `tree` (`tech_of_rung`). Decision 15 ("Emergent" mode)
does not say where the tier comes from. Interim rule until part C is specified: `we-society::civ` exposes
`fn tech_tier(species, year) -> TechTier` driven by `WorldConfig.tech` (a fixed tier, default the middle
agrarian tier, or a list of `(year, tier)` changes). History and polity read only this function, so the
chronicle can later replace it without touching parts A and B. Open question 1 still stands; part C is the
largest of the missing readings (about 950 lines of Python with `tree.py`).

### C3. Double assignments in the crate table (section 3)

* **w1 3.2 (genesis)** was listed for both `we-sim` ("all but 3.3, 3.32...") and `we-world`. `we-world` owns
  the genesis order; `we-sim` provides the constructors it calls (`WorldState` tables, persons, homes).
* **w1 3.22-3.24** were listed for `we-sim` and, as interim source, for `we-society`. Pure rules (draft
  eligibility, stance between sides, law verdicts) go to `we-society`; bridging them to persons, places and
  the daily pipeline stays in `we-sim`.
* **s09 3.0** shared constants were given to `we-space`, but `we-environ` (a lower crate) needs `CELL_M`,
  `GRID`, the cell codes, `settlement_kind` and anthropometry for the terrain patch and dwelling physics.
  Anthropometry and weapon reach go to `we-checks` (its reference body tables, decision 7); grid
  constants, cell codes and `settlement_kind` go to `we-environ`. `we-space` re-exports them.
* **s09 2.10** (`SpaceConfig`) was given to `we-environ`, but most keys are about residents, public places
  and transport. `SpaceConfig` lives in `we-contracts` as part of `WorldConfig`; each crate reads its keys.

### C4. Year length: two constants, never mixed

Specs use three year values: 525 600 min = 365 d (w1, s08 fix, s10 scene, s13), 365.25 d (p2 `YEAR_S`,
p3, s10 hazard rates `year_days = 365.25*1440/day_min`, s09, w2, s03 bankfull) and `3.156e7` s (s03
`YEAR_S`). Section 5.2 is refined:

* `STD_YEAR_MIN = 525_600` (365 d): ages, lifespans, timeline year index, polity year boundary, knowledge
  forgetting and recognition, calendar-free durations.
* `JULIAN_YEAR_S = 31_557_600` (365.25 d): every **physical rate or age** given "per year": orbits, stellar
  ages and event rates, cataclysm and hazard rates, river discharge (s03 `YEAR_S = 3.156e7` is replaced by it;
  planet goldens are regenerated anyway, decision 1).
* So stars, cosmos and hazards convert through `Epoch::julian_years`, not standard years as section 5.2 said;
  society, persons and knowledge use `Epoch::std_years`. Both constants live in `we_core::time`; a literal
  `365`, `365.25` or `525960` elsewhere is a lint failure.

### C5. Moment length

w2 says "`step_s`, typically 6 s"; w3 and s10 say 3 s (fight, water, chase) or whole minutes (calm scenes);
section 7.1 says 1..3 s. Rule: `step_s` is a property of the open scene, default 3 s, calm scenes 60 s;
section 7.1 reads "3 s (or whole minutes for calm scenes)". No system in `we-links`, `we-fight` or
`we-body` may assume a value; all of them take `step_s` as input. w2's 6 s is a typo.

### C6. Money type

s01 `Cost.money: u64`, s07 `Money = i64`. One type: `we_core::units::Money(i64)` in minor units (debts and
obligations are negative balances). Fields that must be non-negative (`Cost.money`, prices) are `Money`
checked at validation, not `u64`.

### C7. Perception channel order

`Channel` is declared three times with different orders (s01: Sight, Hearing, Smell, Touch, Vibration;
s08: Hearing, Sight, ... "Python string order"; w3: Sight, Touch, Hearing, ...). One enum in `we-contracts`
with the s01 order; derived `Ord` is the only sort order for outputs and fingerprints. s08's string-order
sort is not reproduced. `SightLevel`, `HearLevel` are as in s01 3.10 (same in s08, w3). The cataclysm
`Channel` of p5 is a different type: rename it `HazardChannel` in `we-hazards`.

### C8. Stored time in the knowledge ledger

s08 5.1 stores ledger times as f64 world years. Per 5.2 (nothing stored as absolute float), ledger rows
store `Instant`; f64 years are derived on read for forgetting curves.

### C9. One more hash scheme

s09 3.0 (`jobs.h` / `stable_hash` = SHA-256) and w1 3.1 (`week_of` from `jobs.h`) are a seventh scheme
not listed in 5.3. They become keyed draws of section 5.3 (`root.domain("space.pick").sub(parts)`); the
"hash-in-range" pick `lo + (hi-lo) * (h % 1001) / 1000` becomes `lo + (hi-lo) * unit()` rounded as before.
