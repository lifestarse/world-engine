# Crates

Workspace members of the world engine. Design, rules and the foundation API are in
[../ARCHITECTURE.md](../ARCHITECTURE.md); the implementation contract of each crate is the listed file(s) in
[../spec/](../spec/). A crate may depend only on crates of earlier waves that are listed in its row
(dev-dependencies, used by tests alone, are not listed); crates of the same wave can be built in parallel.

| Wave | Crate | Responsibility | Specs | Depends on |
|---|---|---|---|---|
| 0 | `we-core` | Foundation: ids, time, keyed RNG, math policy, units, canonical JSON and hashes, event log and ledger, tables, scheduler primitives | s02-core-laws-cosmos, s01-contracts | - |
| 1 | `we-contracts` | Shared vocabulary: records, scales, port traits, WorldConfig, GenesisSpec, Effect, controller types (Observation, Intent) | s01-contracts | core |
| 1 | `we-astro` | Stars (cosmology, stellar evolution, galaxy, transients) and orbits (system generator, secular theory, small bodies) | p1-stars, p2-orbits | core |
| 1 | `we-sky` | Spin, moons, calendar, sun and moon positions, tides, sky light, weather | p3-clock-tides, p4-weather, p6-checks | core |
| 1 | `we-checks` | Dice, reference body tables, capacities, checks, contests, combat kernel, saves, persuasion, approximate quantities | p6-checks, s05-names (3.12 approximate quantities) | core |
| 1 | `we-names` | Procedural languages and names, name registry | s05-names (all but the approximate quantities of 3.12) | core |
| 1 | `we-planet` | Planet generation and surface queries | s03-planet-life | core |
| 1 | `we-laws` | Laws, kinds and things as data: formula language with units, library of formulas, books and described things with every refusal, and the kernel that steps placed things in whole grains, with pushes, height and motion, lets signals travel and be heard, finds events to the ms, saves and reopens. The shipped data stand in [../laws/](../laws/README.md), and [../laws/GUIDE.md](../laws/GUIDE.md) tells how to write new ones; the crate opens no file. `cargo run --release -p we-laws --example speed` measures its steps and law calls | DECISIONS.md 72 to 75 | core |
| 2 | `we-cosmos` | Address tree, planet service, life and species, assembly of one consistent PlanetModel | s02-core-laws-cosmos, s03-planet-life | core, contracts, astro, sky, planet |
| 2 | `we-body` | Physiology of one organism | s06-body | core, contracts, checks |
| 2 | `we-perception` | Senses and the sealed per-agent knowledge ledger | s08-knowledge-perception | core, contracts, checks |
| 2 | `we-environ` | Environment at a point, terrain patch, fire, materials and buildings | s09-space, s10-hazards-scene-fight | core, contracts, checks, sky, planet |
| 2 | `we-fight` | One combat moment for all fighters at once | s10-hazards-scene-fight | core, contracts, checks |
| 2 | `we-acts` | Universal action pipeline and the ActFamily trait | s11-acts-framework | core, contracts, checks |
| 3 | `we-society` | Political map, history, kinship, groups, law, muster | s04-society, s01-contracts, w1-world-core-life | core, contracts, names |
| 3 | `we-mind` | Mind, person economy and ties, daily agency | s07-mind-person-agency | core, contracts, checks, body, perception |
| 3 | `we-space` | Places, routes, whereabouts, arenas, crowds, items | s09-space | core, contracts, checks, body, environ |
| 3 | `we-hazards` | Cataclysm schedule, local daily hazards, consequences | p5-cataclysms, s10-hazards-scene-fight | core, contracts, checks, planet, sky, environ |
| 4 | `we-sim` | WorldState, persons, world-level actions, daily pipeline, wild patch | w1-world-core-life, s10-hazards-scene-fight | core, contracts, checks, names, planet, sky, cosmos, body, perception, environ, acts, society, mind, space, hazards |
| 4 | `we-acts-material` | Action families A: food, body care, craft, trades, elements, land and animals | s12-acts-families-a | core, contracts, checks, sky, cosmos, body, environ, acts, space |
| 4 | `we-acts-social` | Action families B: violence, motion, knowledge, exchange, talk, play/art/faith | s13-acts-families-b | core, contracts, checks, names, body, perception, fight, acts, society, mind, space |
| 5 | `we-links` | Scene context and ordered cross-subsystem scene systems | w2-world-links | core, contracts, checks, sky, planet, cosmos, body, perception, environ, fight, acts, society, mind, space, hazards, sim |
| 6 | `we-world` | Engine facade: scheduler and LOD, scene loop, controller API, persistence | w3-world-stage-scene, w1-world-core-life, w2-world-links | core, contracts, checks, names, sky, planet, cosmos, body, perception, environ, fight, acts, society, mind, space, hazards, sim, acts-material, acts-social, links |
| 7 | `we-cli` | Binary `we`: CLI and headless JSON-lines server | ARCHITECTURE.md 10 | core, contracts, laws, world |
| 0 | `we-invariants` | Tests only: invariants at the borders between the layers (closed stocks, no mass or energy from nothing, planets without NaN or hangs, one seed = one hash, a town after a century), and the one list of known sources and sinks. Its tests use every layer; nothing depends on it | - | - |

## Waves

| Wave | Crates |
|---|---|
| 0 | `we-core`, `we-invariants` (tests only) |
| 1 | `we-contracts`, `we-astro`, `we-sky`, `we-checks`, `we-names`, `we-planet`, `we-laws` |
| 2 | `we-cosmos`, `we-body`, `we-perception`, `we-environ`, `we-fight`, `we-acts` |
| 3 | `we-society`, `we-mind`, `we-space`, `we-hazards` |
| 4 | `we-sim`, `we-acts-material`, `we-acts-social` |
| 5 | `we-links` |
| 6 | `we-world` |
| 7 | `we-cli` |

## Rules for every crate

* `#![forbid(unsafe_code)]`, edition 2021, lints inherited from the workspace.
* Randomness only through `we_core::rng` streams keyed by domain, entity and purpose; export `pub const DOMAINS`.
* Time only as `we_core::time::Instant` / `Span`; no private clocks, no wall clock.
* Float transcendentals only through `we_core::math`; no `HashMap`/`HashSet` in anything that affects results.
* State is plain serde structs in `Table` / `Dense`; missing inputs are `Gap`s, never guessed defaults.
* One `thiserror` error enum per crate; no panics on data paths.
* No prose output, no LLM hooks, no file I/O below `we-world` (except the stores in `we-core`).
* Do not edit another crate; request the change from its owner.
* An `#[ignore]` needs a reason that names the `cargo test` command running the test.

Allowed external crates: serde, serde_json, thiserror, blake2, libm, smallvec, indexmap, clap (we-cli only),
proptest (dev only).

## Full test run

`cargo test --workspace` is the default suite. [../scripts/check.sh](../scripts/check.sh) is the full test run;
the repository has no CI service, so run it before a release or a merge of a large change:

| Stage | Runs |
|---|---|
| `default` | `cargo test --workspace` |
| `nbody` | `we-astro` with `--features nbody` |
| `ignored` | every `#[ignore]` test (the `nbody` one of `we-astro` included), in release: slow sweeps and wall-clock performance targets |
| `release-goldens` | the golden tests of `we-world` in release, against the same json as the default stage |

`scripts/check.sh` runs all stages, `scripts/check.sh <stage>...` some of them. It exits non-zero when any stage
fails, refuses to start when `WE_BLESS` is set, and sets `CI=1` so that the golden harness refuses a bless too.
`CARGO=/path/to/wrapper scripts/check.sh` runs it through a cargo wrapper; a relative `CARGO` or
`CARGO_TARGET_DIR` is taken from the caller's directory.

Two we-acts tests (`*_on_reference_corpora`) read corpora kept outside this repository
(`../books/ryu-an/engine/sim/acts/data/sources`, next to the checkout) and pass without checking anything when
a file is missing, as in a plain clone or a worktree elsewhere. The summary then has a `NOT CHECKED in full`
line under `default`; the exit code does not change.

The script runs tests only, so a green run says nothing about formatting or lints, and nothing else runs those
checks. Run `cargo fmt --check` and `cargo clippy --workspace --features we-astro/nbody -- -D warnings`
(ARCHITECTURE.md 11) by hand: the workspace clippy lints, such as the ban on `HashMap` and `f64::mul_add`, are set
to `warn`, so only clippy with `-D warnings` fails on them. Without the feature named, clippy skips
`crates/we-astro/src/orbits/nbody.rs`: only test builds turn `nbody` on by themselves. The command does not lint
test code. `cargo fmt --check` fails on the current tree in 23 of the 24 crates (all but `we-laws`), whatever your
change is (open in `requests/we-world.md`).
