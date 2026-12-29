# s02 — Core, World Laws, Cosmos (spec for the Rust rewrite)

Source (read-only): /mnt/C/Users/user/claude translator tool/books/ryu-an/engine/sim/core, sim/laws, sim/cosmos (+ their tests). Consumers looked at for contracts only:
sim/contracts/records.py (PlanetRef, PlanetConditions, TrackRef, TubeQuery, TubeStar), sim/world/anchoring.py (BodyFinder),
sim/world/engine.py (pass logging), sim/world/memory.py (ledger usage), sim/planet/base.py (EARTH preset).

Status of the Python tests at the time of reading (python3, no pytest installed, run with unittest):
43 tests ran in test_core_api, test_laws_api, test_owner_laws and test_service, and all passed; test_ledger could not be imported
in this environment (sim.world -> sim.society.kin -> networkx missing). test_block1_* need the full World and were not run.

---------------------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

This subsystem is the foundation every other subsystem stands on. It owns:

1. **Deterministic hashing / randomness.** All "random" facts in the world are pure functions of '(seed, key...)'. There is
   no mutable RNG anywhere in this layer: h64 / unit / choose / event_h64.
2. **Time base.** Two clocks: *timeline years* (f64, 0 .. 1e13, the age of the universe) for cosmic/planetary scale, and
   *integer minutes* (i64) for the world clock, ledger rows and actions. 1 year = 525 600 minutes exactly.
3. **Record (event log).** An append-only, hash-chained, tamper-evident log, with an external "head anchor" file, plus
   world snapshots, kept rollback points, history checkpoints, a version manifest, and *branches* (rollback creates a new
   branch; nothing is ever deleted).
4. **World ledger.** On top of the record: *permanent ids* for persons/things/addresses ("promote" a formula-generated mass
   entity into a remembered one), and *exact edits* to their documents through a restricted JSON Patch (RFC 6902: add, remove,
   replace, test), with optimistic concurrency (revision numbers), idempotency keys, a forward-only "sealed past" boundary,
   rollups (counted-but-not-detailed changes far from any observer), and branch-aware replay.
5. **World laws ("hidden rules").** A small constant table of the world's metaphysics: a single disembodied *Wanderer*
   (the book called it "space") travels the universe at 1000 c along a deterministic path and can *anchor* in exactly one
   body at a time; which bodies are eligible (ordinary human, solo mind, mind-imprint below a hidden constant 0.5).
   In the pure engine this becomes a configurable 'WorldLaws' struct plus the eligibility judge.
6. **Cosmos.** The universe as an implicit hierarchical address tree (universe > supercluster > cluster > galaxy > star
   system > planet > state > city > district > place), positions of every node in light years, the Wanderer's
   trajectory as a pure function of time, the *tube query* (every real star within R ly of the trajectory over a time
   interval), the planet life-window (when biosphere / minds exist on a planet, on the timeline), and the single entry
   point to planets ('PlanetCosmosService': refs, far cards, physical planet generation, conditions summary, caches).

Out of scope here (owned elsewhere, only interfaced): planet physics generation ('sim.planet': describe/generate/may_have_life),
species/biosphere (life), political maps/settlements (society), the body-finding loop and scene (world).

---------------------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust sketches)

### 2.1 Hash keys and canonical JSON

```rust
/// One component of a hash key. Python hashed json.dumps(list(key)); the type is part of the value:
/// 1, 1.0 and true hash differently.
pub enum KeyPart<'a> {
    Int(i128),          // Python ints are unbounded; in practice |v| < 2^64 (h64 outputs are fed back as keys)
    Str(&'a str),
    Bool(bool),
    Null,
    Float(f64),         // allowed by Python h64, never needed by cosmos/ledger; see 8.1 [NEW] forbid
    List(Vec<KeyPart<'a>>),
}
pub const MASK: u64 = u64::MAX;     // (1<<64)-1
```

Canonical JSON ("py-json") used for hashing and ledger rows — must be byte-identical to
'json.dumps(obj, ensure_ascii=False, separators=(",", ":"))' (+ 'sort_keys=True, allow_nan=False' for 'canon'):
- no whitespace; separators ',' and ':';
- strings: UTF-8 raw (no \u escaping of non-ASCII), escape only '"' -> '\"', '\\' -> '\\\\', '\n','\r','\t','\b','\f' as
  two-char escapes, other code points < 0x20 as '\u00XX' (lowercase hex);
- ints: decimal; bool: 'true'/'false'; None: 'null';
- floats (only if allowed): Python 'repr' — shortest round-trip digits; scientific when exponent < -4 or >= 16, written
  as '1e+16', '1e-05', '1.2345678901234568e+17' (sign always, at least 2 exponent digits); otherwise fixed with '.0' for
  integral values ('1.0', '0.1'); NaN/Inf rejected ('allow_nan=False');
- objects with sort_keys: keys sorted by Unicode code point (= UTF-8 byte order, so BTreeMap<String,_> is correct);
- 'ensure_ascii' exception: star_map 'prefix' and Record.checkpoint state use default ensure_ascii=True (only ASCII
  content in prefix, so identical; checkpoint state differs — see 7).

### 2.2 Time

```rust
pub const MINUTES_PER_YEAR: i64 = 525_600;   // sim.core.MINUTES (365 d * 24 h * 60 min; no leap years)
pub const UNIVERSE_AGE_YEARS: f64 = 1e13;    // end of the timeline, years
pub type Minute = i64;    // world clock; 1e13 y * 525600 = 5.256e18 < i64::MAX 9.22e18: the whole timeline fits
pub type Year = f64;      // timeline years (cosmos, life windows, tube moments)
pub fn year_of(m: Minute) -> i64 { m.div_euclid(MINUTES_PER_YEAR) }   // Python // floors
```

### 2.3 Record (append-only log)

```rust
#[repr(i64)]
pub enum RowKind {           // 'kind' column; >= 0 are domain/history events owned by other subsystems
    Note = -1,               // free event from life of creatures (Record.note)
    Checkpoint = -2,         // history-sim checkpoint mark, text {"kind":"checkpoint","hash":<hex32>}
    Snapshot = -3,           // world snapshot mark, text {"kind":"snapshot","hash":<hex32>[,"kept":true]}
    Edit = -4, Identity = -5, Branch = -6, Seal = -7, Rollup = -8, Manifest = -9,   // LEDGER_KINDS (6 distinct)
    Domain(i64) /* >= 0 */,
}

pub struct Row {             // one 'events' row
    pub seq: i64,            // 1,2,3,... strictly consecutive (DB trigger: NEW.seq == max(seq)+1)
    pub world: i64,          // stream id: planet_id + (era << 32); -1 (OFF_WORLD) for ledger rows
    pub year: i64,           // timeline year (int); ledger rows: minute.div_euclid(525600)
    pub kind: i64,
    pub region: i64,         // -1 if none
    pub a: i64, pub b: i64,  // free ints, default 0
    pub text: String,        // payload, JSON for all system kinds
    pub h: [u8; 16],         // chain hash
}
// all int columns: signed 64-bit, Python 'bool' is rejected (type(v) is not int)

pub fn stream(world: i64, era: i64) -> i64 { world + (era << 32) }   // planet_id < 1e9 < 2^32

pub struct Anchor { pub seq: i64 /* >= 0 */, pub head: String /* hex of h at seq, "" never valid */ }  // file <db>.anchor

pub struct Record {
    seq: i64, head: [u8;16],           // head = [0;16] for empty log
    pending: Vec<Row>,                 // added, not yet committed
    anchor_seq: i64,
    readonly: Option<String>,          // reason the log may not be continued
    anchor_lag: Option<String>,        // anchor write failed after a commit; catches up on next write
    ledger_seq: i64,                   // max seq of any LEDGER_KINDS row (0 = none)
}
// side tables:
//   checkpoints(world, year, state BLOB)  PK(world,year), insert-once, immutable
//   snapshot(id=1, state BLOB)            single current snapshot, replaceable (INSERT OR REPLACE), never deleted
//   snapshot_log(seq PK, state BLOB)      kept rollback points, append-only, immutable
//   manifest(id=1, text)                  versions; may change only while 'events' is empty
// blobs: zlib(level 6) of compact JSON of the state.
```

### 2.4 Ledger

```rust
pub enum EntityKind { Person /* "p" */, Thing /* "t" */, Address /* "a" */ }   // PREFIX
pub type EntityId = String;           // format!("{prefix}_{:016x}", event_h64("ledger.id", seed, name, 0))

/// Natural key: non-empty strings, ints, and non-empty nested lists of them. No floats, bools, nulls, empty lists.
pub enum Natural { Int(i64), Str(String), List(Vec<Natural>) }

pub struct Entity {
    pub id: EntityId,
    pub kind: EntityKind,
    pub natural: Natural,              // key it was promoted under
    pub planet: Option<String>,        // planet key "s/c/g/z/p"; required for Address
    pub doc: serde_json::Value,        // object; for Address only {"name": non-empty str, "note": any}
    pub rev: u64,                      // +1 per edit that actually changed doc
    pub at: Minute,                    // minute of promotion / last effective edit
}

pub struct Rollup { pub events: u64, pub start: Minute, pub end: Minute }   // per scope (string, e.g. planet key)

pub struct LedgerState {
    ids: BTreeMap<String /*registry name*/, EntityId>,
    entities: BTreeMap<EntityId, Entity>,
    born: BTreeMap<EntityId, String /*canon of doc at promotion*/>,
    merged: BTreeMap<EntityId, EntityId>,      // empty id merged into a target forever (alias)
    keys: BTreeMap<String /*event key*/, (String /*content digest*/, i64 /*seq*/)>,   // idempotency, edits+rollups
    tokens: BTreeMap<String /*planet*/, i64 /*seq*/>,  // narrow map revision: last seq that changed an address *name*
    spots: BTreeMap<EntityId, (u32 /*cell*/, u32 /*n in cell*/)>,  // address -> place on planet (not in digest)
    rollups: BTreeMap<String, Rollup>,
    sealed: Minute, seal_seq: i64,             // forward-only boundary of the past
    stamped: bool,                             // a MANIFEST row exists in the chain
    loaded: i64,                               // record.ledger_seq this state reflects
}

pub enum PatchOp { Add{path: String, value: Value}, Remove{path: String}, Replace{path: String, value: Value},
                   Test{path: String, value: Value} }   // exact field sets; path must start with "/"
pub struct EditResult { pub seq: i64, pub applied: bool, pub rev: Option<u64> }
pub enum LedgerError { Conflict{eid, expected, actual}, Sealed(Minute), KeyReused, NoEntity, IdCollision,
                       BadKey, BadPatch, BadAddress, NoVersions, ChainBroken(i64), ReadOnly(String), Io(..) }
```

Ledger row payloads (text = canon(data)):
- IDENTITY: '{"id","kind","natural","planet","doc","at"[,"place":[cell,n]]}'; alias variant
  '{"id":target,"kind","natural","alias":true,"at"[,"planet"][,"merged":old_id]}'.
- EDIT: '{"key","entity":canonical_id,"expect":rev,"patch":[...],"at"}'.
- ROLLUP: '{"key","scope","n","start","end"}'.  SEAL: '{"minute"}'.  BRANCH: '{"to":seq}'.  MANIFEST: canon(versions).

### 2.5 World laws

```rust
/// The book's "hidden rules". "Hidden" = never exposed through any observation/perception API to in-world agents or
/// external controllers; only engine systems (cosmos, wanderer/anchoring) read them.
pub struct WorldLaws {
    pub wanderer: WandererLaws,
    pub anchor: AnchorLaws,
    pub capture: CaptureLaws,
    pub mind_strength: f64,            // 0.5, constant, no growth sources; strict upper bound for imprint
    pub memory: MemoryLaws,
    pub remote_control: RemoteControlLaws,
    pub body_ordinary_human_only: bool,        // true
    pub human_share_of_sapient_species: f64,   // 0.01
    pub search: SearchLaws,
    pub first_life: FirstLifeLaws,
}
pub struct WandererLaws {   // SPACE
    pub records_from_start: bool,      // true: the world log runs from timeline start
    pub accessible: bool,              // false: the wanderer cannot be perceived/used by anyone
    pub named: bool,                   // false
    pub ever_stops: bool,              // false: the trajectory never stops
    pub speed_c: f64,                  // 1e3 (light years per year) — the ONLY speed of the wanderer
    pub records: [RecordZone; 2],      // AroundAnchor (detailed), TubeAlongPath (star passes)
}
pub struct AnchorLaws {
    pub max_at_once: u32,              // 1
    pub link_distance_ly: f64,         // +inf
    pub requires_brain_able_to_become_sapient: bool,   // true
    pub collective_only_mind_allowed: bool,            // false (hive-only minds cannot anchor)
    pub thinks_without_anchor: bool,                   // false
    pub body_affects_memory: bool,                     // false
    pub body_gives: BodyGives,                         // ComputationalPower
    pub external_computation_allowed: bool,            // true
    pub external_computation_can_be_anchor: bool,      // false
    pub external_computation_survives_anchor_death: bool, // false
}
pub struct CaptureLaws {
    pub needs_imprint_below_mind_strength: bool,       // true
    pub only_unformed_mind_for_now: bool,              // true
    pub erases_anchor_consciousness: bool,             // true (the captured body's own consciousness is erased)
    pub affects_others: bool,                          // false
    pub record_erasure: bool,                          // true
}
pub struct MemoryLaws { pub lost_on_death: bool /*false*/, pub ordinary_recall_until_skill: bool /*true*/ }
pub struct RemoteControlLaws { pub allowed_as_world_tool: bool /*true*/, pub is_anchor: bool /*false*/,
                               pub erases_consciousness: bool /*false*/, pub survives_anchor_death: bool /*false*/ }
pub struct SearchLaws { pub radius_ly: f64 /*1.0*/, pub sample_limit: Option<u64> /*None*/, pub pause_is_derived: bool /*true*/ }
pub struct FirstLifeLaws { pub is_capture: bool /*false*/, pub body_is_ordinary_human: bool /*true*/, pub age_years: f64 /*25.0*/ }
```

### 2.6 Cosmos

```rust
pub enum Level { Universe=0, Supercluster=1, Cluster=2, Galaxy=3, StarSystem=4, Planet=5, State=6, City=7, District=8, Place=9 }
/// Address = path of child indices from the universe root. len(path) = depth = level of the node it names.
/// path[0]=supercluster, [1]=cluster, [2]=galaxy, [3]=star, [4]=planet, [5]=state, [6]=city, [7]=district, [8]=place.
pub type Path = SmallVec<[u64; 9]>;          // len <= 9 (validate: len < 10)
pub fn key(path) -> String                    // "/".join(str(x)) e.g. "4339470/70/868/87872539080/0"; "" for root

pub struct PlanetRef { pub seed: i64, pub path: [u64; 5], pub planet_id: u32 /* < 1e9 */ }   // must agree: see 3.9
pub struct TrackRef { pub s0: u64 /*start supercluster*/, pub t0: f64 /*years*/, pub f: [f64; 3] /*start point ly*/ }
pub struct TubeQuery { pub seed: i64, pub track: TrackRef, pub t1: f64, pub t2: f64, pub radius_ly: f64 } // t1<=t2, r>0
pub struct TubeStar { pub at: f64 /*timeline year of closest approach*/, pub system: [u64; 4], pub gap_ly: f64 /*<= r*/ }
pub struct LifeWindow { pub born: f64, pub snapshot: f64, pub biosphere_from: Option<f64>,
                        pub minds_from: Option<f64>, pub life_until: Option<f64> }    // all timeline years
pub struct PlanetConditions {   // summary of the real physical planet; sole source of conditions for life/society
    pub r#ref: PlanetRef, pub world_type: String, pub star_class: String, pub star_mass_sun: f64, pub star_age_gyr: f64,
    pub gravity_g: f64, pub pressure_bar: f64, pub o2_bar: f64, pub t_surface_k: f64,
    pub sea_fraction: f64, pub land_fraction: f64, pub ice_fraction: f64,
    pub hydrothermal_vents: bool,   // [NEW] (plate tectonics or volcanism >= High) and a sea; see 3.9, s03 8.10, DECISIONS.md 41
    pub solar_day_h: f64,    // = rotation_h when tidally locked (card solar_day_h is None)
    pub year_days: f64, pub has_life: bool, pub land_plants: bool,
    pub biosphere_from: Option<f64>, pub minds_from: Option<f64>, pub life_until: Option<f64>, pub fingerprint: String }
```

Constants (sim/cosmos/constants.py):

| name | value | meaning |
|---|---|---|
| LEVELS | 10 names, see Level | |
| FANOUT (children count of a node at depth d) | d0: 10^7, d1: 100, d2: 1000, d3: 10^11, d4: 64 numbers, of which only the planets that formed exist, d5: 64, d6: hashed 3..12, d7: hashed 4..20, d8: 8, d>=9: 0 | superclusters per universe, clusters per SC, galaxies per cluster, stars per galaxy, planets per star, states per planet, cities per state, districts per city, places per district |
| SCALE_LY (half-extent of offset of a node of depth d inside its parent) | d0: 0, d1: 2e9, d2: 1e8, d3: 5e6, d4: 5e4 (galaxy half-size), d5: 1e-3, d6: 1e-7, d7: 2e-8, d8: 2e-9, d9: 1e-10 | |
| SECTOR_LY | 4e9 | supercluster i sits on x around i*4e9 |
| SPACE_C | = laws.speed_c = 1e3 | ly per year |
| SEARCH_RADIUS_LY | = laws.search.radius_ly = 1.0 | |
| HOP_LY | 1.05e10 | path length between consecutive gates; > longest possible chord |
| HOP_YEARS | HOP_LY / SPACE_C = 1.05e7 | |
| STAR_GRID | 4642 | galaxy lattice per axis; 4642^3 = 100 026 577 288 cells >= 1e11 stars |
| PASS_LOG_GATES | 64 | world logs star passes individually only if a time step spans <= 64 hops |
| RESOLUTION, PERIODS, AMPLITUDE, RING | see 8.6 | defined and exported, used nowhere |

Derived: STAR_CELLS = 4642^3 = 100026577288; STAR_CELL_LY = 2*5e4/4642 = 21.542438604049977 ly;
star density = 1e11 / (1e5)^3 = 1e-4 stars/ly^3. GALAXY_HALF = 5e4, CLUSTER_HALF = 5e6+5e4, SUPER_HALF = 1e8+5e6+5e4.

---------------------------------------------------------------------------------------------------------------------------------

## 3. Algorithms (exact)

### 3.1 Hashing (sim/core/hashing.py)

```
h64(*key)  = u64::from_be_bytes( BLAKE2b(digest_size=8, no key/salt/person)( pyjson(list(key)) ) )
unit(*key) = h64(*key) as f64 / 2^64          // in [0,1); NB: u64->f64 rounds; values near 2^64 may round to 1.0
                                               // (h64 >= 2^64-2^10 -> 1.0). Python has the same rounding. See 7.
choose(options, *key) = options[h64(*key) % len(options)]
event_h64(domain, seed, event_key, roll) = h64(domain, seed, event_key, roll)
    with strict types: domain non-empty str, seed int (not bool, not float), event_key non-empty str, roll int >= 0
    (not bool); else TypeError.
```
BLAKE2b with digest_size 8 is a distinct function (the parameter block encodes the output length) — use
'blake2::Blake2bVar::new(8)' (or 'Blake2b<U8>'), NOT truncation of BLAKE2b-512.

Test vectors (computed from the Python engine):
- h64(42, "эталон", 0) = 6622029555010555054
- h64() = 8180073448483349959   (hash of "[]")
- h64(1) = 15637898126314631049
- h64("a", 1, True, None, 1.5) = 12000913003733159194
- unit(7, "x") = 0.9732570905034212
- choose(("a","b"), 1, "k") = "b"
- event_h64("d", 42, "k", 3) = 7621194710421726485 (== h64("d",42,"k",3))

### 3.2 Record chain (sim/core/record.py)

Chain hash:
```
link(prev[16], seq, world, year, kind, region, a, b, text) =
    BLAKE2b(digest_size=16)( prev || pyjson([seq, world, year, kind, region, a, b, text]) )
genesis prev = [0u8; 16]
digest(blob) = hex(BLAKE2b(digest_size=16)(blob))        // 32 lowercase hex chars
```
Vectors: link([0;16], 1, 1, 2, -1, -1, 0, 0, "x") = e7d6043e14f8e0b8625d2602c14cbf32; digest(b"abc") = cf4ab791c62b8d2b2109c90275287816.

Open:
1. Create tables and triggers (see 2.3). SQLite: WAL journal, synchronous=FULL when durable (default) else OFF.
2. Load last row -> (seq, head) or (0, zeros). ledger_seq = max seq with kind in LEDGER_KINDS, or 0.
3. If log empty and anchor file absent -> write anchor {seq:0, head:"000...0"}. Else readonly = check_anchor():
   - anchor unreadable / malformed (needs object with int seq >= 0 and str head) -> "anchor unreadable"
   - anchor.seq > db.seq -> "db rolled back (fewer rows than anchor)"
   - anchor.seq > 0 and (no row at anchor.seq or row.h hex != anchor.head) -> "db does not match anchor"
   The DB may only be *ahead* of the anchor (anchor lags after a failed anchor write).

add(world, year, kind, region, a=0, b=0, text=""): requires writable; all ints must be exact ints (not bool) in
[-2^63, 2^63); text a string; else ValueError *before* counters move. head = link(head, seq+1, ...); seq += 1;
if kind in LEDGER_KINDS: ledger_seq = seq; push to pending.

note(world, year, text, region=-1) = add(world, year, -1, region, 0, 0, text).

flush(extra=None): if pending or extra: mark = (seq, head, len(pending), ledger_seq); commit pending rows (+extra SQL)
in one transaction; on ANY failure (incl. interrupt) -> settle(mark) and re-raise; on success advance_anchor().

append(rows, extras=()): mark; add each row; commit in one transaction (rows + extras); on failure settle(mark), re-raise;
advance_anchor(); return seq. Rows already pending before the call are committed together with them.

settle(mark): rollback open transaction. If the DB row at self.seq exists and its h == self.head -> the commit actually
happened (interrupt arrived after COMMIT): pending = []. Otherwise restore (seq, head, ledger_seq) from mark and truncate
pending to its earlier length. A *foreign* row at the same seq (another writer) has another hash and is not taken as ours.

advance_anchor(): write_anchor(); on OSError set anchor_lag = message (the rows are on disk; anchor catches up next write).
write_anchor(): requires writable; refuse if seq < anchor_seq ("anchor never goes backwards"); put_file(anchor_path,
'{"seq":N,"head":"hex"}'); anchor_seq = seq; anchor_lag = None.
put_file(path, text): write path+".tmp", flush, fsync, then atomic rename over path (fsync must precede replace: tested).

checkpoint(sim)  — sim exposes {world, era, year (int), dt (int step), state() -> JSON, step()}:
  key = stream(world, era).
  If a checkpoints row (key, year) exists: find the CHECKPOINT event row with (world=key, year, kind=-2); if it is not on
  the live line -> error "year occupied by a checkpoint of an abandoned branch"; else just flush() and return.
  Else blob = zlib6(json(state)); append([(key, year, CHECKPOINT, -1, 0, 0, '{"kind":"checkpoint","hash":digest(blob)}')],
  extras=[insert checkpoints(key, year, blob)]).

save_snapshot(world, year, state, keep=false) -> blob length:
  blob = zlib6(pyjson(state)); mark = {"kind":"snapshot","hash":digest(blob)}; extras = [upsert snapshot(1, blob)];
  if keep: mark.kept = true, extras += insert snapshot_log(seq+1, blob)  (seq+1 = the seq this SNAPSHOT row will get);
  append([(world, year, SNAPSHOT, -1, 0, 0, json(mark))], extras). Pending events go in the same transaction.

kept(seq): row from snapshot_log at seq AND event row (seq, kind=SNAPSHOT) must exist; mark.kept must be true and
  mark.hash == digest(blob) else error. kept_state(seq) = json(zlib_decompress(kept(seq))).

on_line(seq) — is a row on the live branch?
```
limit = self.seq
for (at, text) in BRANCH rows ordered by seq DESC:
    if at > limit: continue                 # branch made on an already-abandoned segment
    if seq > at: return True
    limit = json(text).to
    if seq > limit: return False            # seq in (to, at]: abandoned by this branch
return True
```

rewind(to, world, year): blob = kept(to); append([(world, year, BRANCH, -1,0,0, '{"to":to}'),
  (world, year, SNAPSHOT, -1,0,0, '{"kind":"snapshot","hash":digest(blob)}')], extras=[upsert snapshot(1, blob)]);
  return decoded state. Old rows stay; the anchor only moves forward.

stamp(versions): requires writable and seq == 0; text = canon(versions); upsert manifest(1, text) in a transaction;
  put_file(manifest_path, text). versions(): text of the first MANIFEST row in the chain, else the manifest table row;
  None if neither; None if manifest file missing; error if file text != row text; else parsed JSON.
  (Example manifest: {"format":1,"generator":"g","python":"3.10.11","seed":42}.)

load_snapshot(): snapshot row + last SNAPSHOT event mark. No row: error if a mark exists ("declared but deleted"), else
  None. Mark missing or mark.hash != digest(row) -> error. Else decoded state.

verify() -> (ok, n) — reads only:
```
anchor = read_anchor(); if None: return (false, 0)
anchored = (anchor.seq == 0)
prev = zeros; n = 0; marks = {}; snap = None; kept = {}; stamped = None
for r in events by seq:
    if link(prev, r[0..8]) != r.h: return (false, r.seq)
    CHECKPOINT: marks[(world,year)] = json(text).hash
    SNAPSHOT:   info = json(text); snap = info.hash; if info.kept: kept[seq] = snap
    BRANCH:     to = json(text).to (parse error -> (false, seq)); to must be int and in kept (a kept point *earlier*
                in the chain) else (false, seq)
    MANIFEST:   stamped = first MANIFEST text
    if r.seq == anchor.seq: (r.h hex != anchor.head) -> (false, seq); anchored = true
    prev = r.h; n += 1
if !anchored: (false, n)
every checkpoints row: marks[(world,year)] == digest(blob), and set of checkpoint keys == set(marks) else (false, n)
snapshot row: if snap declared and no row -> false; if row and digest(row) != snap -> false
snapshot_log: {seq: digest(blob)} must equal kept exactly
manifest: stamped (chain) must equal table text if both; if no table text: ok = !(n > 0 && manifest file exists);
          else ok = (manifest file text == table text) (unreadable file -> false)
return (ok, n)
```
Note: verify does NOT catch "snapshot forged together with its mark" by hash of the blob alone — it does, because the mark
lives in a chained row: editing the mark text breaks link(). (Tests: forged snapshot + mark -> verify false.)

last_year(world, era) = max(year) of rows with world=stream(world, era) and kind >= 0.

state_at(world, year, era=0): live = years of CHECKPOINT rows of this stream that are on_line. If none or year >
max(live) -> "year not recorded". best = max live year <= year (none -> "no checkpoint"). Load checkpoint blob; its mark
hash must match. sim = replayer(state) (pluggable restore function registered by the history subsystem; error if not
registered); require (year - sim.year) % sim.dt == 0; while sim.year < year: sim.step(). Returns the sim. Writes nothing.

### 3.3 Ledger (sim/core/ledger.py)

Construction: WorldLedger(record, seed:int). record.verify() must be ok else error "chain failed verification at seq N".
Then load().

**Registry name** (key of 'ids'):
```
name(kind, natural, planet) = kind_str + (if planet.is_some() && kind != Address { "@" + planet } else "") + ":" + canon(natural)
id = format!("{}_{:016x}", prefix(kind), event_h64("ledger.id", seed, name, 0))
```
Vectors (seed 42): person ["mass",3,17] -> name 'person:["mass",3,17]' -> p_5cba1da2694c2ecf;
person ["mass",1] planet "P1" -> 'person@P1:["mass",1]' -> p_49ec4de4ed64425a;
address [[1,2],3] planet "P" -> 'address:[[1,2],3]' -> a_8ebb3627e6d95b5d; thing ["shared",1] -> t_e821526959694396.

**load(upto=None)** — branch-aware replay. Reset all state. Read every LEDGER_KINDS row by seq:
```
line = None; seqs = []; lines = []            # persistent cons-list: line = (seq, kind, data, parent)
for (seq, kind, text):
    if kind == MANIFEST: stamped = true; continue
    if kind == BRANCH: i = bisect_right(seqs, json(text).to); line = lines[i-1] if i > 0 else None
    else:              line = (seq, kind, json(text), line)
    seqs.push(seq); lines.push(line)
if upto: i = bisect_right(seqs, upto); line = lines[i-1] if i else None
active = walk line -> root, then apply in seq order:
    EDIT:     got = entities[merged.get(e) or e]; must exist and got.rev == data.expect else "ledger inconsistent";
              check_ops; apply patch; edited(...)
    IDENTITY: identify(data, seq)
    SEAL:     sealed = data.minute; seal_seq = seq
    ROLLUP:   rolled(data, seq)
loaded = record.ledger_seq
```
Consequence: returning to an abandoned branch (branch to a kept point that lies on it) restores that branch's edits and
entities; idempotency keys of abandoned branches are free again on the new branch.

**fresh()**: if loaded != record.ledger_seq -> load(). (Another ledger instance on the same record, or a failed write,
never leaves memory stale.) Every public method calls it first.

**identify(data, seq)**:
- alias rows: if data.merged = old: delete entities[old]; merged[old] = id; re-point every merged/ids value equal to old to
  id; delete born[old]. Then ids[name] = id. Return.
- else ids[name] = id; entities[id] = {id, kind, natural, planet, doc: deep copy, rev: 0, at}; born[id] = canon(doc);
  if place: spots[id] = place; if kind == address and "name" in doc: tokens[planet] = seq.

**edited(got, newdoc, data, seq)**: keys[data.key] = (content_digest(data), seq). If canon(newdoc) == canon(got.doc):
return (no revision bump: a no-op patch, e.g. a passing 'test', creates no false conflict). If address and name changed:
tokens[planet] = seq. got.doc = newdoc; got.rev += 1; got.at = data.at.

**rolled(data, seq)**: keys[key] = (digest, seq); row = rollups[scope] or {events:0, start, end}; events += n;
start = min, end = max.

**content_digest(data)** = digest(canon(data without "key" and "at")). The minute is not part of content: a repeat of the
same event later is still a repeat.

**digest_state()** = None if no entities, rollups and sealed == 0; else digest(canon([entities, ids, rollups, sealed])).
(spots are excluded — a place never changes.) Used by the world snapshot to bind snapshot <-> ledger state.

**write(kind, data, minute)**: if !stamped and record.versions() is None -> error "no format/generator versions".
Call before_write hook if set (the world flushes its pending rows only when a write really happens). rows =
[] if stamped else [(-1, year_of(minute), MANIFEST, -1, 0, 0, canon(versions))]; rows += (-1, year_of(minute), kind,
-1, 0, 0, canon(data)); seq = record.append(rows); stamped = true; return seq.

**peek(kind, natural, planet)**: validate natural (strict: non-empty str, int not bool, non-empty lists thereof; else
TypeError); return ids[name] if present (follows aliases) else the formula id. Writes nothing ("the nameless mass stays a
formula").
**known(kind, natural, planet)**: ids[name] or None.

**promote(kind, natural, at:int, doc=None, planet=None, same_as=None, place=None)** -> id:
```
known = ids.get(name(kind, natural, planet))
if same_as: return alias(kind, natural, at, known, merged.get(same_as) or same_as, planet)
if known: return repeat(known, kind, doc, planet)
if at < sealed: Sealed
eid = peek(...); if eid in entities or eid in merged: IdCollision
doc must be object or None
if address: check_address_key(natural, planet); check_address_doc(doc or {})
    address key: natural == [ [int...] (planet path as list), settlement_no int >= 0 ], planet: str
    address doc: keys subset of {"name","note"}; name (if present) non-empty str
if place: only for address; place = [cell int >= 0, n int >= 0]
data = canonical JSON round-trip of {id, kind, natural, planet, doc or {}, at[, place]}
seq = write(IDENTITY, data, at); identify(data, seq); loaded = record.ledger_seq; return eid
```
repeat(known, kind, doc, planet): address with another planet -> error; doc given and canon(doc) not in
{born[known], canon(current doc)} -> error "id already issued with another document: use an edit". Return known; nothing
written.
alias(kind, natural, at, known, target, planet): target entity must exist, same kind, kind != address; if known == target
return it; at < sealed -> Sealed; data = {id: target, kind, natural, alias: true, at[, planet]}; if known exists: if it
has history (rev > 0 or non-empty doc) -> error "this key already has another id with history"; else data.merged =
known. Write IDENTITY; identify. Return target.

**entity(eid)**: deep copy of entities[merged.get(eid) or eid] else NoEntity. **token(planet)** = tokens[planet] or 0.
**spot(eid)**, **places(planet)** = address entities of that planet.

**edit(key, eid, expected:int, patch, at:int, guard=None)** -> EditResult. All checks before any write:
```
eid = merged.get(eid) or eid
data = canon round-trip {key, entity: eid, expect, patch, at}
if key seen: same content digest -> return {seq: old, applied: false}; different -> KeyReused (key must be non-empty str)
if at < sealed: Sealed
got = entity or NoEntity
guard(got) (caller rule; runs after repeat detection)
if got.rev != expected: Conflict
if at < got.at: error "edit earlier than this entity's last edit"
check_ops(patch): non-empty list; each op an object with op in {add, replace, test, remove}; path str starting with "/";
    field set exactly {op,path,value} (remove: {op,path}); move/copy/root path ""/extra fields refused
doc = apply_atomic(deepcopy(got.doc), patch)    # RFC 6902 semantics; any failure -> BadPatch, doc untouched
if address: check_address_doc(doc)               # formula fields (e.g. /population) can never be overridden
seq = write(EDIT, data, at); edited(got, doc, data, seq); return {seq, applied: true, rev: got.rev}
```
Python pinned jsonpatch==1.46 and refused to run with any other version (RuntimeError). Rust: implement the 4 ops natively
per RFC 6902 / RFC 6901 (pointer escapes ~0 ~1, array index, "-" = append for add, remove/replace require existing
target, test = deep JSON equality, add on object replaces existing member, path through a scalar -> error).

**fold(key, scope:str, n:int>0, start:int, end:int>=start)** -> rollup a batch of changes far from any observer (count +
time span, no detail). Repeat detection as edit; start < sealed -> Sealed; write(ROLLUP, data, end).

**seal(minute)**: minute int >= sealed else error ("boundary only moves forward"); write(SEAL, {minute}, minute);
seal_seq = seq. After sealing, no promote/alias/edit/fold may be dated before 'sealed'; no branch to a point < seal_seq.

**branch(to, world, year)** -> world state: check_branch(to); state = record.rewind(to, world, year); load(); return
state. **check_branch(to)**: to int >= seal_seq else error "rollback across sealed boundary impossible"; return
record.kept_state(to). **at_point(seq)**: a copy of the ledger loaded with upto=seq (preview a rollback before writing it).

### 3.4 World laws judges (sim/laws/anchor.py)

```
judge_anchor(kind, age, solo_mind: fn(kind)->bool, imprint: fn(kind, age)->f64) -> (bool, reason):
    kind is None/falsy      -> (false, "non-sapient animal")
    !solo_mind(kind)        -> (false, "mind exists only in the collective")
    !(imprint(kind,age) < MIND_STRENGTH=0.5) -> (false, "imprint too strong")
    else (true, "")

judge_body(is_human, solo_mind, imprint) -> (bool, reason):
    is_human must be exactly true, solo_mind exactly true, imprint a real number (int/float, not bool) with
    0 <= imprint < 0.5 (rejects NaN, -inf, +inf, negatives); every refusal returns the SAME reason ("body unsuitable"),
    which must not name the rule. No bypass parameter (signature exactly (is_human, solo_mind, imprint)).
```
judge_body is the live judge (world/anchoring.judge(facts) = judge_body(facts.is_human, facts.solo_mind, facts.imprint));
judge_anchor is the older form, still exported and tested.

Consumer constants in sim/world/anchoring.py (owned by the wanderer/anchoring subsystem, listed here for context):
HUMAN_SHARE = 0.01; HUMAN_SUITABLE = 0.273 (measured: share of sapient places on human-habitable planets, 24 seeds, 3600
planets, sim.tools.measure_humans); BODY_TRIES = 8; SPOT_TRIES = 16; first body span =
max(45 + 45*unit(seed,"first-span"), age + 1 + 20*unit(seed,"first-rest")).

### 3.5 Address tree (sim/cosmos/address.py)

fanout(seed, path) (cached): level = len(path); level >= 9 -> 0; FANOUT[level] if fixed; else bounds
{4: (1,12), 6: (3,12), 7: (4,20)}[level]: lo + h64(seed, "fan", key(path)) % (hi - lo + 1).
Vectors seed 7: planets of stars (0,0,0,i) i=0..4 -> [4,5,1,9,6]; states... level 6 (cities of (0,0,0,0,0,i)) -> [12,4,4,6,4];
level 7 -> [18,18,12,8,11].

validate(seed, path): len < 10 and every component an int with 0 <= x < fanout(seed, path[:depth]); else error.

**Star placement (bijective lattice).** Each galaxy has a 4642^3 lattice of cells of 21.54 ly; star index -> cell by an
affine permutation, so stars are findable by coordinates and no two share a cell:
```
star_map(seed, galaxy[3]):
    k = (seed, "star-map", key(galaxy))
    a = 1 + h64(seed, "star-map", key(galaxy), "a") % (N - 1)       # N = STAR_CELLS
    while gcd(a, N) != 1: a = a % (N - 1) + 1
    b = h64(..., "b") % N
    inv = a^-1 mod N
    prefix = pyjson([seed, "star-cell", key(galaxy)]).bytes
cell(star) = (a*star + b) mod N           (i128 arithmetic: a,star ~1e11)
star(cell) = inv*(cell - b) mod N  (Python % is non-negative); cells with star(cell) >= 1e11 are empty
cell_bits(prefix, cell) = u64_be(BLAKE2b-8(prefix || cell as 6-byte big-endian))
index(cell) = (cell % G, (cell / G) % G, cell / G^2)    G = 4642
in_cell(idx, bits, axis) = (idx + ((bits >> (21*axis)) & 0x1FFFFF) / 2^21) * STAR_CELL_LY - 5e4   # relative to galaxy centre
star_offset(seed, galaxy, star)[axis] = in_cell(index(cell)[axis], cell_bits(prefix, cell), axis)
```
Vectors seed 7, galaxy (0,0,0): (a, b, inv) = (36030919291, 23677777712, 43204115243); star 0 offset =
(22657.87912514228, 33040.587114188646, -26340.692395642112).

**offset(seed, part, axis)** — offset of node 'part' inside its parent:
```
len(part) == 4: star_offset(seed, part[0..3], part[3])[axis]
else: v = (unit(seed, "pos", key(part), axis) * 2 - 1) * SCALE_LY[len(part)]
      if len(part) == 1 and axis == 0: v += part[0] * SECTOR_LY      # superclusters strung along +x
```
position(seed, part) = sum of offset over all prefixes (root = (0,0,0)); cached.
Vectors seed 7: position((0,)) = (-483964256.5791311, -643985020.4497446, -1028552581.296076);
position((0,1)) = (-555524946.5815642, -616573048.0415926, -1061510803.2377678).

common(a, b) = length of common prefix. distance(seed, a, b) = Euclidean norm of
(sum offsets of a below the common ancestor) - (same for b) per axis: avoids catastrophic cancellation of huge absolute
coordinates for nearby places. Vector: distance(7, (0,0,0,5,1), (0,0,0,5,2)) = 0.0007632961125610627 ly.

planet_id(seed, path) = h64(seed, "planet", key(path[0..5])) % 1_000_000_000.

### 3.6 Trajectory (sim/cosmos/trajectory.py)

The Wanderer's path is a pure function of time, constant speed SPACE_C (1000 ly/yr), x-monotone, piecewise linear.
Track = (s0, t0, f): start supercluster index, start time (years), start point (the start planet's position).
```
gate(i): i == 0 -> f
         else (x,y,z) = position(seed, (s0 + i,))                  # supercluster centre
              x = max(x, f.x + 1.0) if i > 0 else min(x, f.x - 1.0)   # x only moves forward
tent(i): a = gate(i), b = gate(i+1), c = b - a, chord = |c|
         chord > HOP_LY -> error
         norm = hypot(c.y, c.z); n = (0, c.z/norm, -c.y/norm) if norm > 0 else (0, 1, 0)   # perpendicular, no x part
         h = sqrt(max(0, (HOP_LY/2)^2 - (chord/2)^2)) * (+1 if unit(seed, "tent", s0 + i) < 0.5 else -1)
         m = (a + b)/2 + n*h                                        # apex: |a-m| = |m-b| = HOP_LY/2
         return (a, m, b)
path_at(seed, track, t):
    pos = (t - t0)/HOP_YEARS; i = floor(pos); (a, m, b) = tent(i); part = pos - i
    (p, q, w) = (a, m, 2*part) if part < 0.5 else (m, b, 2*part - 1)
    return p + (q - p)*w
```
Each hop i covers [t0 + i*HOP_YEARS, t0 + (i+1)*HOP_YEARS) as two "legs" of HOP_LY/2 each (LEG_YEARS = 5.25e6).
Vectors (seed 7, s0 = 4339470, t0 = 13.8e9, f = position(first world)):
path_at(t0) = f = (1.735787814985999e16, -1057344204.9531039, -1540677840.6830144);
path_at(t0 + HOP_YEARS/4) = (1.7357879834085016e16, -1175252964.1674967, 469324296.46721697);
path_at(t0 + HOP_YEARS) = (1.7357884886760088e16, 560772422.9752362, -1095442432.807761).

### 3.7 Tube query (sim/cosmos/tube.py)

Goal: lazily enumerate, in order of (at, system), every *real* star (same coordinates as position()) whose distance to
the path is <= radius, over the half-open interval (t1, t2]. 'at' = time of closest approach on a leg; gap = that distance.
No sample limit; output for radius r1 is a subset of that for r2 > r1 (membership depends only on true distance).

```
tube_stars(seed, s0, t0, f, t1, t2, r):
    i = floor((t1 - t0)/HOP_YEARS)
    while t0 + i*HOP_YEARS < t2:
        for part in (0, 1):
            if t0 + (i + (part+1)/2)*HOP_YEARS <= t1: continue      # leg ends before t1
            if t0 + (i + part/2)*HOP_YEARS >= t2: return            # leg starts at/after t2
            for x in leg(i, part, r):                               # sorted by (at, system)
                if x.at > t2: return
                if x.at > t1: yield x
        i += 1

leg(i, part, r) (cached; 16384 entries):
    (p, q) = (a, m) if part == 0 else (m, b)   of tent(i)
    start = t0 + (i + part/2)*HOP_YEARS; length = |q - p|
    before = previous leg's (p,q): part 1 -> leg (i,0); part 0 and i > 0 -> leg (i-1, 1); else none
    out = []
    for (galaxy, w0, w1) in crossings(p, q, margin = r + 16.0):         # _ROUNDING_LY = 16
        for (w, star, gap) in galaxy_stars(galaxy, p, q, w0, w1, r):
            if before and w*length <= 1000.0:                           # _CORNER_LY: near the kink
                place = star_offset; local_before = before - galaxy centre
                if dist_to_segment(place, local_before) <= r: continue  # belongs to the earlier leg
            out.push((start + w*LEG_YEARS, galaxy + (star,), gap))
    return sorted(out)        # tuple order: at, then system lexicographically, then gap
```
crossings(p, q, margin): candidate superclusters s in [max(0, floor((x0 - reach)/SECTOR_LY)), min(1e7-1,
ceil((x1 + reach)/SECTOR_LY))] where reach = 2e9 + SUPER_HALF + margin. Hierarchical culling with slab clipping
'clip(p, q, centre, half)' (returns [w0, w1] subrange of the segment inside the axis-aligned cube, or None; for axis with
d == 0 the segment is inside iff lo <= 0 <= hi; empty if w0 >= w1): supercluster cube SUPER_HALF+margin, cluster cube
CLUSTER_HALF+margin, galaxy cube GALAXY_HALF+margin. clip_lazy for galaxies computes the centre per axis only if the
previous axis did not cull (must equal full clip: tested over 300 galaxies).

galaxy_stars(galaxy, p, q, w0, w1, r) — lattice walk in galaxy-local coordinates:
```
centre = position(galaxy); length = |q-p|; u = (q-p)/length
A = (p - centre) + (q - p)*w0; B = (p - centre) + (q - p)*w1;  run = length*(w1 - w0)
main = axis with largest |B - A|; side = other two; span = B[main] - A[main]
idx(x) = clamp(floor((x + 5e4)/STAR_CELL_LY), 0, 4641)
for i in idx(min(A,B)[main] - r) ..= idx(max(A,B)[main] + r):
    lo = i*CELL - 5e4 - r; hi = (i+1)*CELL - 5e4 + r
    (t0,t1) = (0,1) if span == 0 else sorted((lo - A[main])/span, (hi - A[main])/span) clamped to [0,1]; skip if t0 > t1
    for each side axis v: range idx(min(x0,x1) - r) ..= idx(max(x0,x1) + r) with x = A[v] + (B[v]-A[v])*t
    for j, k over the two side ranges:
        cell = ix + iy*G + iz*G^2; star = inv*(cell - b) mod N; if star >= 1e11: continue
        bits = cell_bits(prefix, cell); v = (in_cell(ix,bits,0), in_cell(iy,bits,1), in_cell(iz,bits,2)) - A
        s = clamp(v·u, 0, run); e = v - u*s; gap2 = |e|^2
        if gap2 <= r^2: out.push((w0 + s/length, star, sqrt(gap2)))
```
path_gap(seed, track, t, system): distance from path_at(t) to the star, computed in the star's galaxy-local frame.

Expected rate (test, 5 sigma): stars per year inside galaxies = density * pi * r^2 * SPEED = 1e-4 * pi * 1 * 1000 =
0.3141592...; expected count = (time spent inside galaxy cubes) * rate.

Vector (seed 7, track of first world, r = 1, (t0, t0 + 10 hops]): 41 stars; first five
(13800000000.0005, (4339470,70,868,87872539080), 0.5966502646007679), (13800000002.105703, (...,94899568995), 0.7957999935370605),
(13800000002.409218, (...,73634120438), 0.5200981504514821), (13800000004.704708, (...,5080354444), 0.70792918697318),
(13800000004.841143, (...,59395701796), 0.3228280939677356). (The first one is the home star itself; see 7.1.)

### 3.8 Life window (sim/cosmos/habitat.py)

Input: the planet's far card (from the planet subsystem): star{age_gyr, main_sequence_gyr, luminosity_sun},
planet{a_au, eccentricity}, atmosphere{life: bool, partial_bar{O2}}.
Constants: GYR = 1e9; RUNAWAY_FLUX = 1.107 (liquid-water limit in flux_earth units, same as make_atmosphere);
LIFE_DELAY_GYR = 0.4; LIFE_SCALE_GYR = 0.6; MINDS_MIN_AGE_GYR = 1.5 (oxygen rises no earlier than ~1 Gyr);
MINDS_DELAY_GYR = (0.5, 3.0); MINDS_MIN_O2_BAR = 0.03 (land_plants threshold); FIRST_BORN = 9.23e9 (so that the first
planet's snapshot is at 13.8e9 with age 4.57); FIRST_BIO_AGE_GYR = 0.8; FIRST_MINDS_BEFORE_GYR = 3e-4.
```
habitable_until_gyr(star, body):
    age, tms = star.age_gyr, star.main_sequence_gyr
    base = L * max(0.2, 1 + 0.4*(1 - age/(0.457*tms)))            # luminosity at reference age 0.457*tms
    limit = 1.107 * a^2 * sqrt(1 - e^2)
    need = base/limit
    reach = tms if need < 0.2 else (1 + (1 - need)/0.4) * 0.457 * tms
    return max(age, min(tms, reach))                               # never earlier than now
born(first): first -> 9.23e9 else 1e8 + (1e13 - 1e8 - age*1e9) * unit(seed, "card-born", key(path))^3
bio_age: u = unit(seed, "life-start", key(path))
    age <= 0.4: age*u
    else: tail = 1 - exp(-(age - 0.4)/0.6); min(age, 0.4 - 0.6*ln(1 - u*tail))   # truncated shifted exponential
life_span(seed, path, far, first):
    born, snapshot = born + age*GYR
    if !air.life: (born, snapshot, None, None, None)
    until = min(1e13, born + habitable_until_gyr*GYR)
    first: bio = 0.8; minds = age - 3e-4
    else:  bio = bio_age; minds = max(1.5, bio + 0.5 + 2.5*unit(seed, "minds-start", key(path)))
    has_minds = O2 >= 0.03 && born + minds*GYR < until
    (born, snapshot, born + bio*GYR, born + minds*GYR if has_minds else None, until)
```
Vector: first world of seed 7 -> (9.23e9, 13.8e9, 10.03e9, 13.7997e9, 14902873990.569485).

### 3.9 Planet service (sim/cosmos/service.py)

```
TRACK_ROOM = int(1e13 / HOP_YEARS) + 2 = 952382
first_path(seed): k = (seed, "first-world")
    system = (h64(k,"s") % (1e7 - TRACK_ROOM), h64(k,"c") % 100, h64(k,"g") % 1000, h64(k,"z") % 1e11)
    path = system + (h64(k,"p") % fanout(seed, system),)
    (h64(k, X) means h64(seed, "first-world", X))
```
Vectors: seed 7 -> (4339470, 70, 868, 87872539080, 0), planet_id 921752035, 2 planets in system;
seed 42 -> (1514752, 2, 782, 83518758716, 0), planet_id 982136637; seed 0 -> (746817, 69, 865, 65699727839, 2), planet_id 29336487.

The first-world planet is generated with the EARTH preset overrides (sim/planet/base.py: star_mass 1.0, age_gyr 4.57,
feh 0, a_au 1.0, eccentricity 0.0167, mass 1.0, cmf 0.325, water_fraction 2.3e-4, rotation_h 23.934, obliquity 23.44,
moons [{mass_ratio 0.0123, dist_r 60.3}], tectonics, photosynthesis, o2_bar 0.2095, n2_factor 1, co2_factor 1,
continental_fraction 0.40, n_plates 12, rad_factor 1.0); all other planets with no overrides.

Service methods:
- first_world(seed, spec): spec.planet_preset must be in {"earth"} else error; planet_ref(seed, first_path(seed)).
- planet_ref(seed, path): validate; len == 5 else error; PlanetRef(seed, path, planet_id(seed, path)).
- planets_of(seed, system): validate, len == 4; refs for i in 0..fanout(system).
- overrides(ref): ref.planet_id != planet_id(seed, path) -> error ("forged ref"); EARTH if path == first_path(seed) else {}.
- far(ref): cached (LRU 4096) describe(seed, planet_id, **overrides) — card without surface; deep copy returned. Must
  equal the full planet's card parts star/planet/interior/atmosphere exactly.
- window(ref) = life_span(seed, path, far_card, path == first_path).
- may_host(ref): if card not cached and !may_have_life(seed, pid, **ov) -> false (cheap filter; invariant: never loses
  life); else bool(far.atmosphere.life).
- planet(ref): cached (LRU, default 8: a full planet weighs tens of MB) generate(seed, pid, **ov [, subdiv if != 5]).
- conditions(ref): cached (LRU 4096) summary of the generated planet (see PlanetConditions; solar_day_h = card
  solar_day_h or rotation_h if None), fingerprint = planet.fingerprint(). Round-trips through plain JSON.
  [NEW] hydrothermal_vents = (interior.plate_tectonics || interior.volcanism >= High) && the generated surface has at
  least one sea cell. It travels in the conditions, so life takes it from there and needs no side channel to the planet
  (s03 3.30, 8.10; DECISIONS.md 41).
- snapshot_year(ref) = window.snapshot (timeline year the physical card corresponds to).
- tube(query) -> iterator of TubeStar.
- cache_info() = {planets: n, limit}.

Consumer pipeline (world/anchoring BodyFinder.candidates) — order of checks from cheap to expensive, for reference:
for each tube star (radius = laws.search.radius_ly): for each planet ref of the system: skip visited paths; skip if
!life.may_have_humans(ref, star.at); skip if !may_host; w = window; skip unless w.minds_from <= star.at <= w.life_until;
yield (star, ref). find() walks (after, until] in HOP_YEARS windows until a body is found or the timeline ends.
World logging of the pass (engine._record_path): if a time step spans more than PASS_LOG_GATES = 64 hops, write one
"pass collapsed" row {start, end, hops, radius_ly}; else one row per tube star {at, system, gap} (year = int(at)).

---------------------------------------------------------------------------------------------------------------------------------

## 4. Public API (Rust)

```rust
// core::hash
pub fn h64(key: &[KeyPart]) -> u64;               // + macro h64!(seed, "pos", key, axis)
pub fn unit(key: &[KeyPart]) -> f64;
pub fn choose<'a, T>(opts: &'a [T], key: &[KeyPart]) -> &'a T;
pub fn event_h64(domain: &str, seed: i64, event_key: &str, roll: u64) -> Result<u64, TypeError>;
pub struct Rng { seed: i64, domain: &'static str }   // [NEW] typed stream: rng.u64(key, roll), rng.unit(...)

// core::time
pub const MINUTES_PER_YEAR: i64; pub const UNIVERSE_AGE_YEARS: f64; pub fn year_of(Minute) -> i64;

// core::record
impl Record {
    pub fn open(path, durable: bool) -> Result<Record>;
    pub fn readonly_reason(&self) -> Option<&str>;
    pub fn add(&mut self, row: NewRow) -> Result<()>;   pub fn note(world, year, text, region);
    pub fn flush(&mut self) -> Result<()>;              pub fn append(rows, extras) -> Result<i64>;
    pub fn checkpoint(&mut self, sim: &dyn HistorySim) -> Result<()>;
    pub fn save_snapshot(world, year, state: &Value, keep: bool) -> Result<usize>;
    pub fn load_snapshot(&self) -> Result<Option<Value>>;
    pub fn kept_state(&self, seq) -> Result<Value>;
    pub fn rewind(&mut self, to, world, year) -> Result<Value>;
    pub fn stamp(&mut self, versions: &Value) -> Result<()>;  pub fn versions(&self) -> Result<Option<Value>>;
    pub fn verify(&self) -> (bool, i64);
    pub fn last_year(&self, world, era) -> Option<i64>;
    pub fn state_at(&self, world, year, era, restore: &dyn Fn(Value) -> Box<dyn HistorySim>) -> Result<Box<dyn HistorySim>>;
    pub fn seq(&self) -> i64; pub fn head(&self) -> [u8;16]; pub fn ledger_seq(&self) -> i64;
}
pub trait HistorySim { fn world(&self)->i64; fn era(&self)->i64; fn year(&self)->i64; fn dt(&self)->i64;
                       fn state(&self)->Value; fn step(&mut self); }

// core::ledger
impl WorldLedger {
    pub fn open(record: Arc<Mutex<Record>>, seed: i64) -> Result<Self>;
    pub fn peek(&self, kind, natural, planet) -> EntityId;          pub fn known(..) -> Option<EntityId>;
    pub fn promote(&mut self, kind, natural, at, doc, planet, same_as, place) -> Result<EntityId>;
    pub fn edit(&mut self, key, eid, expected_rev, patch, at, guard: Option<&dyn Fn(&Entity)->Result<()>>) -> Result<EditResult>;
    pub fn fold(&mut self, key, scope, n, start, end) -> Result<EditResult>;
    pub fn seal(&mut self, minute) -> Result<i64>;
    pub fn branch(&mut self, to, world, year) -> Result<Value>;     pub fn check_branch(&self, to) -> Result<Value>;
    pub fn at_point(&self, seq) -> LedgerView;
    pub fn entity(&self, eid) -> Result<Entity>; pub fn token(&self, planet) -> i64; pub fn spot(&self, eid) -> Option<(u32,u32)>;
    pub fn places(&self, planet) -> Vec<Entity>; pub fn digest_state(&self) -> Option<String>;
    pub fn set_before_write(&mut self, hook: Option<Box<dyn FnMut() -> Result<()>>>);
}

// laws
pub fn judge_body(laws: &WorldLaws, is_human: bool, solo_mind: bool, imprint: f64) -> Verdict; // Verdict::{Accept, Refused}
pub fn judge_anchor(laws, kind: Option<SpeciesId>, age, solo_mind, imprint) -> Result<(), AnchorRefusal>;
impl Default for WorldLaws  // the values in 2.5

// cosmos
pub fn fanout(seed, path) -> u64;   pub fn validate(seed, path) -> Result<Path>;
pub fn offset(seed, part, axis) -> f64; pub fn position(seed, part) -> [f64;3]; pub fn distance(seed, a, b) -> f64;
pub fn planet_id(seed, path) -> u32; pub fn path_at(seed, &TrackRef, t) -> [f64;3]; pub fn path_gap(seed, &TrackRef, t, system) -> f64;
pub fn tube(q: &TubeQuery) -> impl Iterator<Item = TubeStar>;      pub fn star_density() -> f64;
pub fn life_span(seed, path, far: &FarCard, first: bool) -> LifeWindow;
pub struct PlanetCosmosService { .. } // methods of 3.9; generic over a PlanetPhysics trait (describe/generate/may_have_life)
```
Events emitted (all as Record rows): NOTE (free events), CHECKPOINT, SNAPSHOT, EDIT, IDENTITY, BRANCH, SEAL, ROLLUP,
MANIFEST; cosmos emits nothing itself (the world logs "pass" / "pass collapsed" rows from tube results).

---------------------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

- core depends on nothing in the engine (Python: "Core: hash, time, immutable record. Depends on nothing in sim").
  External: BLAKE2b (8 and 16 byte digests), zlib, SQLite (or a replacement store), JSON, RFC 6902 patch.
- laws depends on nothing. In Python only cosmos (speed, radius) and world/anchoring may import laws (an architecture test
  enforced this; "do not import into code that builds agent tasks"). Rust: 'WorldLaws' lives in the world config; the
  observation/perception API must never expose it.
- cosmos depends on core (h64, unit, UNIVERSE_AGE), laws (speed_c, search radius), planet physics (describe, generate,
  may_have_life, EARTH preset, card schema, fingerprint), contracts (PlanetRef etc.).
- Record.state_at depends on a pluggable restore function registered by the history/society subsystem (set_replayer).
- RNG streams: every call is a named domain string. Domains used here: "fan", "pos", "star-map" (+"a"/"b"), "star-cell"
  (prefix), "planet", "tent", "first-world" (+"s","c","g","z","p"), "card-born", "life-start", "minds-start", "ledger.id".
  Other subsystems must not reuse these domains. Seeds are i64 (Python int).
- Time base: Minute (i64) for world clock/ledger; f64 years for cosmos. Conversion only via MINUTES_PER_YEAR.
- IDs: EntityId strings 'p_/t_/a_' + 16 hex; planet_id u32 < 1e9 (hash, NOT unique: collisions possible across the 10^24
  planets, only used together with the path); stream ids planet_id + era<<32.

---------------------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases worth porting

Hash/time:
- vectors in 3.1; h64 deterministic; unit in [0,1); choose in options; MINUTES 525600; UNIVERSE_AGE 1e13; stream(3,1) = 3 + 2^32.
- event_h64 strict types: ("d",1.0,"k",0), ("d",true,"k",0), ("d",1,"k",true), ("d",1,"k",-1), ("d",1,7,0), ("",1,"k",0)
  all TypeError (in Rust most are compile-time; keep runtime checks for non-empty strings).

Record:
- note + flush -> verify() == (true, 1); DELETE/UPDATE of events fails (append-only).
- add with text None, or int 1<<70, or bool -> error and seq/head/pending unchanged.
- anchor written via tmp + fsync + replace (fsync before replace); manifest likewise; synchronous >= FULL.
- malformed anchor texts "{}", "[]", "5", "null", "\"x\"", '{"seq":1}', '{"seq":0}', '{"head":"00"}' -> verify false (no crash).
- commit failure (I/O error or interrupt) before COMMIT: seq, head, pending restored exactly; retry later succeeds; verify ok.
- interrupt right after COMMIT: row kept, pending cleared; repeat of the same ledger edit key is not applied again.
- a second Record on the same DB appending a stale seq gets IntegrityError and keeps its counters; DB still verifies.
- forging: edit-row text changed / kept snapshot replaced / kept snapshot deleted / manifest file changed -> verify false.
  Snapshot forged together with its mark hash -> verify false (mark is in the chain). Damaged history row -> verify false.
- checkpoint on an abandoned branch: state_at(that year) -> "not recorded"; new checkpoint at that year -> "abandoned branch" error.

Ledger (VERSIONS = {"format":1,"generator":"g","python":"3.10.11","seed":42}; who = promote(person, ["mass",3,17], 10, {"hp":5})):
- peek is stable and writes nothing; promote of a never-promoted key returns peek's id.
- promote of known key returns same id without writing; alias ["contact","c1"] same_as who -> who; aliasing that contact to
  another person -> error; after reopen promote(["contact","c1"]) -> who.
- natural keys ["x",1.0], ["x",true], [], ["x",null] -> TypeError.
- conflict detected before write (Conflict on expected 0 after an edit), record untouched, doc unchanged.
- repeat edit (same key, same content) -> applied false, same seq, nothing written (also after reopen, and with a later
  minute); same key with different content -> error.
- only 4 ops: move, copy, replace at "", remove with value -> error, rev stays 0.
- atomic patch: [replace /hp 1, test /hp 99] fails and doc keeps hp 5; [add /new, add /hp/x] (through scalar) fails, doc unchanged.
- seal(100): edit at 99 refused, at 100 ok; promote at 99 refused; seal(99) refused; branch to a point before the seal refused;
  alias at 99 refused; fold(50..150) refused.
- branch: rows kept (+2 rows: BRANCH and SNAPSHOT), anchor moves forward, edits after the point vanish from memory,
  load_snapshot == kept state, verify ok; abandoned key reusable on new branch; map token after branch back to 0 and a new
  name gets a new token != old; only kept snapshots are branch targets; snapshot_log append-only.
- lineage: return to an abandoned branch restores its edits (hp 1, rev 1) also after reopen; entity born between points
  disappears on branch to the earlier point and comes back on branch to the later.
- two ledger instances: second sees conflict; tampered edit row -> opening the ledger fails with chain error.
- empty id merges into a person (peek and entity(old) resolve to the target; old not in entities); id with history is not
  merged ("history"); the same natural key for person and thing gives different ids; persons with the same key on two
  planets are different.
- addresses: keys ["left key",3], [[1,2],"x"], [[1,2],-1] refused; edit adding /population refused; alias of an address refused;
  note edit does not move the map token; repeat promote with other doc refused (and for address, other planet refused).
- no-op patch keeps revision ('test' passes -> applied true but rev unchanged; replace with same value -> rev unchanged).
- rows dated by year: edit at 3*525600+5 -> row year 3.
- anchor failure after commit: edit applied, anchor_lag set, repeat not applied, one EDIT row; anchor catches up next write.

Laws:
- judge_body(true,true,0.0) accept; (false,true,0.0) refuse; truthy non-bools (1, "yes", [1], object) refused for both flags;
  imprint 0.5 refused, 0.5-1e-9 accepted; NaN, +inf, -inf, -1.0, None, "0", true refused; all three refusal reasons equal and
  don't mention "human". judge_anchor: None kind refused, collective refused, strict border at 0.5.
- constants: anchor.max_at_once 1; space.ever_stops false; mind_strength constant; human share 0.01; search radius 1.0,
  sample_limit None, pause derived; first_life.is_capture false; body ordinary human only; speed_c 1e3; first life age 25.

Cosmos (SEED 7, service subdiv 2, T0 13.8e9, track = (first.path[0], T0, position(first.path)), 120 hops):
- far(ref) equals planet(ref).card() for star/planet/interior/atmosphere; describe atmosphere independent of grid subdiv.
- cheap filter never loses life (pid 0..400, seed 5); may_host == describe life over 150 sample refs and both values occur.
- conditions come from the real planet and round-trip via JSON; a tidally locked planet has numeric solar day.
- first world: EARTH physics (mass_sun 1.0, age 4.57, mass 1.0, life, land_plants, liquid water); for seeds 0..29
  first_world == planet_ref(path) and is in planets_of(system); window: biosphere_from < minds_from < snapshot < life_until.
- windows over 250 sample refs ((i, i%100, i%1000, i*17, 0)): snapshot <= 1e13; no life -> all None; else born <= bio <=
  snapshot <= until <= 1e13; minds (if any) strictly between bio and until; at least one with minds.
- tube: non-empty; all at in (T0, end], gap <= 1, len(system)==4, star < 1e11, sorted by (at, system); splitting the
  interval at arbitrary cuts yields the identical sequence; half-open boundary (x not in (x.at, x.at+1], x in (x.at-1, x.at]);
  radius 1 ⊆ radius 2, radius 0.5 gaps <= 0.5; lazy (first item of a 1e13 query equals whole[0]); count within 5 sigma of
  density*pi*r^2*SPEED*time-in-galaxies; rate == 0.3141592 (5 places); lazy clip == full clip on 300 galaxies.
- caches: planet LRU bounded (limit 2 -> 2 after 4 planets); same ref -> same fingerprint across services, identity within a
  service; forged ref (planet_id+1) refused; planet_ref with 4 levels, planets_of with 3 levels, star index 1e11 refused.

---------------------------------------------------------------------------------------------------------------------------------

## 7. Known bugs / weak spots in the Python version, and the Rust resolution

7.1 **Coordinate precision vs tube radius (real bug).** Absolute x coordinates are s*4e9 ~ up to 4e16 ly (first worlds
around 1.7e16). f64 ulp there is 2-8 ly, larger than the 1 ly tube radius and comparable to the 21.5 ly star cell. The
tube code subtracts the galaxy centre from an already-rounded absolute path point (A = p - centre), so star gaps are wrong
by up to several ly. Evidence: for seed 7 the path starts on the home planet (true distance to its own star <= ~1e-3 ly,
SCALE_LY[5]), yet the tube reports the home star at gap 0.5967 ly. The same applies to path_at, path_gap and to
'max(x, f.x + 1.0)' in gate() (f.x + 1.0 == f.x at 1.7e16, so the "strictly forward" guarantee is void).
Rust: never form absolute f64 coordinates. Represent a position as (GalaxyAddr, local [f64;3] relative to the galaxy
centre), or use i128 fixed point (e.g. 1 unit = 1e-6 ly; 4e16 ly = 4e22 units fits easily). Compute gate/tent geometry in
fixed point or in a supercluster-local frame and convert to galaxy-local only near galaxies. This changes the numbers vs
Python (accepted: new engine), but keep all *structural* invariants (sorting, split-invariance, nesting by radius, rate).

7.2 **Checkpoint year blocked after branching.** checkpoints has PK (world, year), insert-once; after a rollback, the new
branch can never checkpoint a year that an abandoned branch already checkpointed (raises "abandoned branch"). History
replay on the new branch therefore loses checkpoints. Rust: key checkpoints by (stream, year, event_seq) and resolve the
live one via on_line.

7.3 **Hash of compressed bytes.** Snapshot/checkpoint digests are over zlib output, tying integrity to a zlib
implementation (Rust flate2/miniz produce different bytes than CPython zlib). Self-consistent but not portable. Rust: hash the
canonical *uncompressed* JSON; store compressed (zstd or zlib) separately.

7.4 **Inconsistent JSON encodings.** save_snapshot uses ensure_ascii=False, checkpoint uses the default (ASCII escapes);
system row texts use Russian literals ("точка", "снимок"). Rust: one canonical encoder everywhere, ASCII enum tags.

7.5 **habitable_until linearization.** With L(t) = L_ref*(1 + 0.4*(t/t* - 1)), t* = 0.457*t_ms, the exact solution of
L(t) = limit is t/t* = 1 + (1/need - 1)/0.4; the code uses (1 - need)/0.4 (first-order). Errors grow when need is far
from 1 (e.g. need 0.5: code gives t = 2.25 t*, exact 3.5 t*, before the t_ms clamp). Also 'base' is a first-order
inversion of the same model. Keep the Python formula as default for continuity; offer [NEW] exact inversion behind a flag.

7.6 **Biosphere start before the 0.4 Gyr delay.** In _bio_age, for planets younger than 0.4 Gyr life start is uniform in
[0, age], contradicting LIFE_DELAY ("no life earlier"). Rust: if age <= LIFE_DELAY treat as "life starts at age*u" only
if the planet card says life exists — or clamp to the delay [NEW, flag-gated]. Harmless now because make_atmosphere
probably never gives life that early (not verified here).

7.7 **Negative-time trajectory.** For t < t0, gate index s0 + i can become negative or index a supercluster that does not
exist (no validation); crossings clamps at 0 only. first_path leaves TRACK_ROOM at the *top* only. Rust: either forbid
t < t0 for the wanderer path or clamp/mirror gates; validate gate indices.

7.8 **unit() can return 1.0.** h64/2^64 in f64 rounds to 1.0 for h64 >= 2^64 - 1024 (prob ~5.5e-17). Callers assume [0,1).
Rust: unit = (h64 >> 11) as f64 * 2^-53 (exact, < 1) — changes values by <= 1 ulp; or keep Python semantics and clamp.

7.9 **Ledger reload cost.** fresh() replays the whole ledger whenever record.ledger_seq moved (O(n) per write by another
instance; O(n^2) patterns). Rust: incremental apply of new rows on the live line; full rebuild only after BRANCH.

7.10 **Version pinning of a JSON-patch library** (jsonpatch 1.46 or RuntimeError). Rust: own 4-op implementation with
tests; no external dependency for semantics.

7.11 **versions() returns None when the manifest file is missing**, making the ledger unwritable with a misleading
"no versions" error even though the DB has them; verify() reports false anyway. Rust: distinct error "manifest file missing".

7.12 **Layering in tests.** sim/core/tests/test_ledger.py and test_block1_* import sim.world (World, make_services) — core
tests depend on the top layer; test_ledger is not even importable without networkx. Rust: core tests use only core; World
integration tests live in the world crate.

7.13 **may_host peeks into a cache's internals** ('ref not in self._far.items'); behaviour depends on cache state only for
speed, but the invariant "cheap filter never loses life" is what makes it correct. Keep the invariant as a property test.

7.14 **planet_id is not unique** (hash mod 1e9 over up to 1e7*100*1000*1e11*12 planets) yet used as the record stream id
'world'. Two planets visited in one run could share a stream. Rust: stream id = dense index assigned by the ledger on first
visit (or h64 of the full path, 63 bits) [NEW].

---------------------------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust shape

8.1 **Typed hash keys.** 'h64!(seed, "pos", PathKey(&p), axis)' with 'KeyPart' implemented for i64/u64/&str/bool/paths;
[NEW] forbid floats in keys at compile time (no float keys are needed by this subsystem). Keep the py-json encoding so all
Python vectors still hold.

8.2 **Rng facade [NEW].** 'Rng::new(seed).domain("cosmos.pos")' -> 'u64(key)', 'unit(key)', 'range(lo,hi,key)',
'pick(&slice,key)', 'roll(event_key, n)'. A registry of domain names checked for uniqueness in a test.

8.3 **Record as a trait** 'EventStore' with two impls: SQLite (rusqlite, WAL, FULL sync, the same triggers) and an
in-memory store for tests/headless runs. Row kind as an enum; system payloads as serde structs, not free JSON.

8.4 **Ledger as a pure reducer.** 'fn apply(state: &mut LedgerState, row: &LedgerRow) -> Result<()>' plus a persistent
(Rc-linked or index-linked) lineage list; 'at_point' is a cheap reducer over a prefix. All validation in 'prepare_*' functions
that return a row to write; the writer commits and then applies — this makes "all checks before write" structural.

8.5 **Positions [NEW].** 'struct CosmicPos { sc: u64, local: I128Vec3 }' (fixed point, 1e-6 ly) with 'to_galaxy_local'.
'distance' = subtraction in fixed point. Removes 7.1 entirely and lets the tube radius go down to AU scale.

8.6 **Dead constants.** RESOLUTION {0: 1/525600, 1: 1/8760, 2: 1/365, 3: 1/12, 4: 1, 5: 10, 6: 1e3, 7: 1e5, 8: 1e7,
9: 1e9} (years per step by LOD tier: minute, hour, day, month, year, decade, millennium, 1e5, 1e7, 1e9 years),
PERIODS (1e7, 1e6, 1e5, 1e4, 1e3, 100, 10, 1 years) with AMPLITUDE (0.45, 0.4, 0.34, 0.28, 0.22, 0.17, 0.13, 0.09) and
RING = 8 are exported but used nowhere. [NEW] Use RESOLUTION as the official level-of-detail time step table of the
scheduler (distance from the nearest observer/anchor -> LOD tier -> step size), and PERIODS/AMPLITUDE as an 8-octave
multi-scale "world cycle" noise (sum of AMPLITUDE[k]*sin(2*pi*t/PERIODS[k] + phase_k(seed))) available to climate/society
for long-period variability; RING = 8 as the size of the ring buffer of recent detailed scenes kept around the anchor.
Mark these as inventions in the code.

8.7 **WorldLaws as data [NEW].** Load from a TOML/RON world config with the defaults of 2.5; validation (mind_strength in
(0,1], speed > 0, radius > 0). 'judge_body' returns 'Verdict::Refused' with no reason to external controllers;
'RefusalReason' (NotHuman, CollectiveMind, ImprintTooStrong, BadInput) only in debug/telemetry.

8.8 **Wanderer as a first-class engine entity [NEW].** The book's "space" generalizes to an engine-level 'Wanderer' (an
observer/possessor) with: trajectory (3.6), current anchor body (<= max_at_once), external computation links (allowed, not
anchors, die with the anchor), remote-control links (tool, not anchor), memory that survives death. The tube query is how
the engine decides where it may land next; the controller API can *ask* to anchor but the laws judge decides.

8.9 **Planet service over a trait.** 'PlanetPhysics { describe, may_have_life, generate }' and a presets map ("earth")
loaded from data; caches as 'lru::LruCache' keyed by PlanetRef; return Arc<Planet> instead of deep copies.

8.10 **Tube as an iterator struct** with explicit state (hop i, part, buffered leg) instead of a generator; leg cache keyed
by (seed, track, i, part, radius bits). Parallelize galaxy scans per leg with rayon, then sort — output stays deterministic.

8.11 **Rollups & sealing for LOD [NEW].** Use 'fold' systematically: any region simulated at coarse LOD writes a ROLLUP
(count of changes, span) instead of per-entity edits; 'seal' advances automatically to (now - configurable horizon) so
rollback depth is bounded.

---------------------------------------------------------------------------------------------------------------------------------

## Dropped / generalized (book-specific or LLM-facing)

- laws.SPACE["is_heroine"] / ["accessible_to_heroine"]: heroine-specific wording; generalized to WandererLaws.accessible.
- "Hidden from agent prompts" rule (do not import laws into code that builds agent tasks): LLM-pipeline concern; replaced
  by "never exposed via the observation API".
- FirstLifeSpec (name "Рю Ан", sex, species "человек", tech modern, year 2026): book canon of the protagonist; the engine
  keeps only the generic first-life rule (ordinary human, age 25, not a capture, planet preset "earth"), configurable.
- Russian text payloads/reasons ("точка", "снимок", refusal texts): replaced by enum tags.
- Comments about fold being "far from the heroine": generalized to "far from any observer".
