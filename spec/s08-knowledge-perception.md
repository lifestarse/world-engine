# S08 — Knowledge & Perception (who knows what; what a present observer perceives)

Source (read-only, Python): `engine/sim/knowledge/*`, `engine/sim/perception/*`, contract `engine/sim/contracts/perception.py`,
glue `engine/sim/world/link_perception.py`, `engine/sim/world/link_knowledge.py`, dice `engine/physics/checks/dice.py`.
Python test status at time of reading: `sim/knowledge/tests` 114/114 pass; `sim/perception/tests` 113/113 pass
when `networkx` is installed (9 ForestSight tests error without it, only because `sim.space.wild` transitively imports
`sim.society.kin` -> networkx; a packaging problem, not a logic failure).

Notation: `[NEW]` = invented for the Rust engine, absent from Python. `[REG]` = value marked in Python as
"owner decision / not derived from data" (Python: `REGISTER` / `owner.proposed`) — in Rust these become fields of a
`KnowledgeConfig` / `PerceptionConfig` with the listed defaults. `[unverified]` = Python itself flags the number as not
checked against its cited source.

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

Two cooperating subsystems.

**Perception (stateless physics of the senses).** For one simulation *moment* and one *place*, given every physically
present observer (people, animals) and every source (bodies, objects, events, voices, lights, smells), compute
deterministically for each observer what it perceives on five channels — sight, hearing, smell, touch, vibration — each
at a discrete *level* (sight: none/motion/silhouette/figure/face/detail; hearing: none/noise/voice/words; ...). Levels come
from physics: illuminance (lux), angular size vs. acuity (Johnson criteria), smoke contrast (Koschmieder), forest
occlusion (Poisson free path), sound pressure level with spherical spreading + air absorption + barrier losses,
energy-summed background and masking, SNR thresholds, and the observer's body state (age, injuries, alcohol, fatigue,
sleep, submersion). On top of that: attention (capacity-limited selection with carry-over), bearing (relative direction
sector), recognition of acquaintances (probabilistic, with mistaken identity), personal labels for unknown persons,
language understanding of heard speech, appearance features filtered by level, gesture visibility, room barrier geometry.

**Knowledge (stateful epistemic ledger).** Per agent ("knower"), a memory of facts: `(fact_key -> value)` records with
source (seen/heard/inferred/guess/lie), provenance (from whom, because of which facts), confidence, importance, time.
Memory decays by a power-law forgetting curve with per-record seeded thresholds; records can *distort* before they are
forgotten (alternatives, gist, numeric drift, blur); rehearsal (recall, retelling) slows decay with a spacing effect.
Engine *truth* is stored separately and is never visible to an agent ("sealed knowledge"). Knowledge enters only
through: direct learning, perception of planted world evidence at a place, experiments against an oracle (odds-based
theory confidence update), speech (telling, with lie detection), reading, and off-scene rumor passing at meetings
(chain of tellers, trust-scaled confidence, distortion). Agents read their memory only through an immutable, time-less,
size-bounded *port* snapshot in which "forgotten" and "never known" are indistinguishable. Suspension intervals of a mind
(Python: body death -> waking in a new body; Rust: generic coma / stasis / transfer) stop subjective time and forbid writes.

Out of scope here: the body model producing `SensesBodyView`, sky/weather producing lux, space/arena geometry, social
ties, world language generation, the mind/mood model (dependencies, §5).

---------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust sketches)

### 2.1 Common

```rust
pub type AgentId = u64;            // world id of a person/animal (never shown in another agent's port)
pub type SourceId = u64;           // any perceivable thing (agent, object, event)
pub type WorldYears = f64;         // Ledger time base: world years (minute clock / MINUTES_PER_YEAR)
pub type WorldMinute = i64;        // world clock, minutes
pub const MINUTES_PER_YEAR: f64 = 525_600.0; // sim/core/timebase.MINUTES (365 d x 1440)
pub const DAY_MIN: i64 = 1440;     // default day length; worlds may pass another
pub type Unit01 = f64;             // closed interval [0,1], validated on entry
```

### 2.2 Knowledge

```rust
/// Python fact ids are dotted strings matching ^[a-z0-9_]+(?:[.:-][a-z0-9_]+)*$ .
/// Rust: keep an interned string key for compatibility AND [NEW] a structured form (see 8.1).
pub struct FactKey(Sym);           // validated against FACT_ID regex

pub enum Value {                   // any JSON value; Python canonicalises 5.0 == 5 (int-valued float -> int)
    Null, Bool(bool), Int(i64), Float(f64 /*finite only*/), Str(Sym), List(Vec<Value>), Map(BTreeMap<Sym,Value>),
    Blurred,                       // [NEW typed] Python uses the string "(смутно)" for a blurred memory
}

pub enum Source { Seen, Heard, Inferred, Guess, Lie }        // Python also has "shown" (reader only) -> dropped
// externally visible source: Lie is shown as Heard (an agent cannot tell a lie from hearsay)
pub const SOURCE_WEIGHT: [(Source,f64);5] =
    [(Seen,1.0),(Inferred,0.8),(Heard,0.7),(Lie,0.7),(Guess,0.4)];   // base._WEIGHT ("shown" 1.0 dropped)

pub enum Provenance {               // Python field "frm": str | list[str] | None
    None, One(PersonRef), Chain(Vec<PersonRef>) /* nearest teller first, capped at chain_keep */
}

pub struct Record {
    id: RecordId,                   // 20-hex prefix of sha256(canonical JSON of the 12-tuple, 3.1.1)
    fact: FactKey,
    value: Value,
    t: WorldYears,                  // objective time of learning
    source: Source,
    from: Provenance,               // required for Heard/Lie
    because: Vec<FactKey>,          // sorted; required (non-empty) for Inferred; each must be believed at t
    conf: Unit01,                   // stated confidence
    imp: Unit01,                    // importance (drives stability S)
    alts: Option<Vec<Value>>,       // plausible confusions used when distorted (e.g. similar names)
    gist: Option<Value>,            // coarse form used when distorted and no alts
    rehearsals: Vec<WorldYears>,    // sorted, unique; only moments > t count
    supersedes: Option<RecordId>,   // this record updates the confidence of an older one (experiments)
}

pub struct Suspension { start: WorldYears, end: Option<WorldYears> } // Python "gap" [died, woke|None]

pub struct KnowerMemory {           // per agent
    hot: BTreeMap<FactKey, Vec<Record>>,     // sorted by (t, id)
    cold: BTreeMap<FactKey, Vec<Record>>,    // records already forgotten as of mark (pure index optimisation)
    mark: Option<WorldYears>,
    gaps: Vec<Suspension>,                   // chronological, non-overlapping, at most one open (the last)
    last_write: WorldYears,                  // max t of any record
}

pub struct WorldEvidence {          // Python Director.plant "event" (a clue/trace lying at a place)
    id: EvidenceId, t: WorldYears, place: PlaceId,
    observable: BTreeMap<FactKey, Value>,  // what a noticer learns (may be a false trail)
    salience: f64 /*>=0*/, until: Option<WorldYears>, importance: Unit01,
    hidden_cause: Option<Value>,           // engine-only, never reaches a knower
}

pub struct Ledger {
    seed: Seed,
    now: WorldYears,                         // max time seen
    truth: BTreeMap<FactKey, Vec<(WorldYears, Value)>>,   // engine truth timeline, sorted by t, one value per t
    minds: BTreeMap<AgentId, KnowerMemory>,
    evidence: BTreeMap<EvidenceId, WorldEvidence>,
    experiments: BTreeMap<ExpKey, ExperimentResult>,      // replay cache
    observables: BTreeMap<FactKey, BTreeSet<Sym>>,        // allowed string values of oracle observations
    // caches (not serialised): fate per (agent, record), cumulative-gap index per agent
}

pub struct ViewItem {               // what an agent may read about one belief
    fact: FactKey, value: Value /*possibly distorted*/, source: Source /*Lie->Heard*/, from: Provenance,
    because: Vec<FactKey> /*only still-believed bases*/, confidence: f64 /*round 3*/, age_years: f64 /*subjective, round 2*/,
}
pub struct View { actor: AgentId, card: Option<SelfCard>, items: Vec<ViewItem>, omitted: usize }

pub enum Verdict { Ok, Unknown, Forgotten /*engine-only*/, ValueDiffers{held: Value}, BadClaim }
pub struct AgentPort { /* immutable copy of View items for one moment; no time parameter, no ledger handle */ }

pub enum KnowledgeError { Actor, Source, Range, Dead, Gap, ValueType, OracleLeak, Event, Version, Row, Unknown }
```

Constants (base.py):
| name | value | meaning |
|---|---|---|
| BETA | 0.5 | exponent of power-law forgetting R = (1 + dt/S)^-BETA |
| S_MIN_YEARS | 0.02 | stability of importance 0 (about one week) |
| S_MAX_YEARS | 30.0 | stability of importance 1 |
| VIEW_DEFAULT | 40 | default view item count |
| VIEW_MAX | 200 | hard item cap |
| VIEW_MAX_CHARS | 8000 | char budget of a view (canonical JSON length, card included) |

Speech / rumor / salience inputs:

```rust
pub enum HearLevel { None, Noise, Voice, Words }               // ordered
pub enum Understood { Full, Gist, Words, Foreign, None }
pub struct HeardUtterance {           // terms.UTTERANCE_KEYS
    speaker: PersonRef,               // how the LISTENER knows the speaker (name, personal label, or "someone")
    text: Option<Sym>, level: HearLevel, understood: Understood,
    about: Vec<FactKey>,              // facts in the speaker's memory he referred to
    claims: BTreeMap<FactKey, Value>, // what he asserted about them (overrides his memory)
    gist: Option<Value>, addressed: bool, importance: Option<Unit01>,
}
pub struct Tie { close: i32 /*-100..100*/, trust: i32 /*-100..100*/, last_m: Option<WorldMinute> }
pub struct SalienceEvent { kind: Option<EventKind>, involves_me: bool, threat: bool, pain: bool, addressed_me: bool,
                           mood_weight: Option<f64 /*1..10*/>, emotion: Option<(Emotion, u8 /*1..10*/)>, flags: Vec<EventKind> }
pub struct RumorConfig { candidates: usize /*8*/, per_meeting: usize /*3*/, w_close: f64 /*0.3*/, w_importance: f64 /*0.3*/,
                         w_novelty: f64 /*0.2*/, w_talk: f64 /*0.2*/, distort: f64 /*0.15*/, chain_keep: usize /*3*/ } // all [REG]
```

### 2.3 Perception

```rust
pub enum Channel { Hearing, Sight, Smell, Touch, Vibration }   // output sort uses Python string order:
                                                               // "hearing" < "sight" < "smell" < "touch" < "vibration"
pub enum SightLevel { None, Motion, Silhouette, Figure, Face, Detail }   // ordered
pub enum SmellLevel { None, Faint, Clear }
pub enum TouchLevel { None, Touch }
pub enum VibrationLevel { None, Felt }
pub enum Medium { Air, Water, Ground }
pub enum SourceKind { Person, Animal, Object, Event, Voice }
pub enum PerceptFlag { Moving, Threat, Addressed, Named, Familiar, New, Focus, Woke }

pub struct Barrier { sight_blocked: bool, sound_loss_db: f64, smell_blocked: bool, through: Option<BarrierWhere> }
pub enum BarrierWhere { BehindWall, AtDoor, ThroughRanks, BehindTrees, UnderWater }

pub enum SmellEmission {
    Strength { kind: SmellKind, strength_at: Box<dyn Fn(Xy) -> Option<f64>> }, // S = C / C_threshold at the nose
    Range    { kind: SmellKind, range_m: f64 },                               // well-mixed indoor smoke, no wind
}

pub struct PerceptionEnv {
    lux: f64 /*ambient at the scene, default 500*/,
    bg_sources: Vec<BgSource>,            // Diffuse{kind} | Diffuse{db} | Point{kind, db_1m, pos}
    medium: Medium /*default Air*/,
    barriers: Option<Box<dyn Fn(Pos,Pos)->Option<Barrier>>>,
    sight_path_m: Option<f64>,            // forest free-path length L (space.wild), None = open
    wind_ms: Option<f64>, wind_to_deg: Option<f64>, rain_mm_h: Option<f64>, snow_mm_h: Option<f64>, // carried, unused by core
    smoke_g_m3: Option<Box<dyn Fn(Xy /*src*/, Xy /*obs*/) -> f64>>,  // mean smoke concentration on the ray
}

pub struct PSource {
    id: SourceId, pos: Pos /*(x,y[,z]) m*/, kind: SourceKind /*default Person*/, size_m: f64 /*critical size, default 1.7*/,
    sound: Option<SoundEmission /*{kind, db_1m, speech: bool}*/>,
    smell: Option<SmellEmission>, light_cd: Option<f64>,
    traits: BTreeMap<TraitKey, TraitValue>,  // visible appearance traits (3.16)
    posture: Option<Posture>, signs: Vec<BodySign>, gear: Vec<GearItem>,
    moving: bool, medium: Medium, vibration_m: f64 /*0 = none*/, threat_to: Vec<AgentId>,
}

pub struct Senses {                        // output of senses_of (3.9)
    sight: f64 /*acuity multiplier, 1 = 1 arcmin by day; 0 blind*/,
    hearing: f64 /*10^(-loss/20); 0 deaf*/, hearing_loss_db: f64 /*may be +inf*/,
    smell: f64, touch: f64, cone_deg: f64, asleep: bool, lux_factor: f64,
    near_ok: Option<bool>, medium: Medium, stunned: bool,
    wake: Option<Box<dyn Fn(f64 /*heard_as_db*/, f64 /*bg_db*/) -> bool>>,
}
pub struct Observer { id: AgentId, pos: Pos, facing_deg: f64 /*0 = +x, CCW*/, senses: Senses, medium: Medium }

pub struct Percept {
    src: SourceId, channel: Channel, level: u8 /*index in that channel's ladder*/,
    bearing: BearingKey,                   // 3.14
    what: Vec<WhatKey>,                    // typed descriptors (Python: Russian word keys)
    traits: Vec<(TraitKey, TraitValue)>,   // traits distinguishable at this level
    flags: Vec<PerceptFlag>,
    strength: f64,                         // sight: angular size in thresholds; hearing: SNR dB; internal only
    dist_m: Option<f64>,                   // [NEW] distance to the source, sight and touch only (None for the other channels); internal only
    place: Option<PlaceId>,                // [NEW] place of the source, filled by the scene pass of sight and touch; the general pass does
                                           // not know it (None); internal only
}
pub struct Utterance { speaker: AgentId, pos: Pos, db_1m: f64, t0: f64 /*s within moment, default 0*/, t1: f64 /*default 1*/,
                       medium: Medium, lang: Option<LangId>, to: Vec<AgentId> }
pub enum LangLevel { Native, Fluent, Daily, Words }   // ordered best..worst
```

SensesBodyView (input from the body subsystem; any field may be absent = unknown, NOT zero):
`bac` (% blood alcohol, 0.08 = 0.8 per mille; >=0), `pain` 0..1, `arousal` 0..1, `asleep`, `sleep_depth` 0..1, `age_years` >=0,
`submerged` (head under water), `water_in_ears`, `shock`, `fatigue` 0..1, `stunned_db` >=0 (temporary threshold shift),
`part_functions {eyes, left_eye, right_eye, ears, head}` 0..1, `blinded`, `dark_adapt_min` (minutes in the dark after bright
light; None = adapted), `lux_before` (lux before darkness, default 100). Permanent observer traits: `deaf`, `blind`,
`hearing_loss_db`, `myopia_d` (negative diopters), `glasses`, `smell_loss`, `night_eyes` (species tapetum).

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms

### 3.1 Ledger: writing

#### 3.1.1 learn(actor, fact, value, t, source=Seen, from, because, conf=0.9, imp=0.5, alts, gist, supersedes) -> RecordId
Validation order (any failure -> error, nothing written):
1. actor valid (non-empty, not the engine pseudo-actor).
2. source in SOURCES; Heard/Lie need non-empty `from`; Inferred needs non-empty `because`.
3. conf, imp in [0,1]; t finite.
4. `check_alive(actor, t)` (3.1.4) else `Dead`.
5. value/alts/gist JSON-serialisable (finite floats only); deep-copied.
6. every `because` fact must be currently believed by actor at t (3.2.4) else `Unknown`.
7. id = first 20 hex chars of sha256(canonical_json([actor, fact, value, t, source, from, sorted(because), conf, imp,
   alts, gist, supersedes])). Canonical JSON: keys sorted, separators "," ":", no ASCII escaping, NaN forbidden.
8. If a record with that id already exists (hot or cold) for actor -> no-op (idempotent), return id.
   Else insert; keep bucket sorted by (t, id). Two learns differing only in importance are two records.
9. `last_write = max(last_write, t)`, `now = max(now, t)`.

`believe(actor, fact, value, t, because=[], conf=0.5, imp=0.5)`: source = Inferred if because non-empty else Guess.

#### 3.1.2 rehearse(actor, fact, t) -> changed: bool
check_alive; "thaw" the cold store back to hot. For each record of the fact with `rec.t < t` and t not yet in
`rec.rehearsals`: insert t (sorted), invalidate its fate cache, `changed |= alive(rec at subjective(t))`. All rehearsal
moments are stored; fate replays them in time order, so the result is independent of call order. A rehearsal after the
forgetting moment has no effect (forgotten memories cannot be revived by rehearsal).

#### 3.1.3 set_truth(fact, value, t=0) — engine truth timeline: replace any point at the same t, keep sorted.
`peek(fact, t)` = value of the last point with moment <= t, else None. Truth is never consulted by any belief function.

#### 3.1.4 Suspensions (Python body_died / woke)
* `suspend(actor, t)`: error `Gap` if the last suspension is still open or t < its end; error `Gap` if any record of the
  actor has t' > t. Append [t, None]. Invalidate caches, thaw.
* `resume(actor, t)`: the open suspension gets end = t (error if t < start; error if none open). `now = max(now,t)`.
* `check_alive(actor, t)`: scan suspensions newest-first; skip those with t <= start (the start instant itself is alive);
  for the first with start < t: if end is None or t < end -> `Dead`; else alive (the end instant is alive).
* `subjective(actor, t)`: objective time minus total suspended time before t. Let gaps be sorted by start,
  cum[i] = sum of closed gap lengths before gap i; i = last gap with start <= t (bisect_right(starts, t) - 1); if none: t.
  Else `sub = t - cum[i] - (if end_i is None or t < end_i { t - start_i } else { end_i - start_i })`.
  Effect: memory does not age during a suspension, and the gap length is invisible (test: gap 1 vs 5e9 identical views).

### 3.2 Ledger: forgetting, distortion, belief

#### 3.2.1 Per-record keyed uniforms
`unit(parts...) = big_endian_u64(sha256(join("\x1f", str(p) for p in parts))[0..8]) / 2^64` in [0,1).
Python `str()` formatting is part of the key (int "3", float "1400.0"). Rust: one canonical binary encoding (5.2);
bit-exact parity with Python is NOT required, statistical behaviour is.

#### 3.2.2 Fate of a record (computed lazily, cached)
```
start = subjective(rec.t)
S     = S_MIN * (S_MAX / S_MIN) ^ rec.imp                    // imp 0 -> 0.02 y, 0.5 -> 0.7746 y, 1 -> 30 y
segments = [(start, S)]
u = 0.05 + 0.90 * unit(seed, "forget",  actor, rec.id)        // forgetting threshold on R, in [0.05, 0.95)
d = u + (1 - u) * 0.5 * unit(seed, "distort", actor, rec.id) // distortion threshold, d in [u, u + (1-u)/2)
k_forget  = u^(-1/BETA) - 1                                   // R(dt) = u  <=>  dt = S * k_forget
k_distort = d^(-1/BETA) - 1                                   // d >= u  =>  distortion comes first
forget_at = distort_at = None
for m in rec.rehearsals (sorted):
    sr = subjective(m); if sr <= start: continue
    if distort_at is None and sr - start >= S * k_distort: distort_at = start + S * k_distort
    if sr - start >= S * k_forget: forget_at = start + S * k_forget; break     // rehearsal came too late
    S *= 1 + min(2.0, (sr - start) / S)          // spacing effect: gain up to x3, larger for longer spacing
    start = sr; segments.push((start, S))
forget_at  = forget_at  or start + S * k_forget
distort_at = distort_at or start + S * k_distort
fate = (segments, forget_at, distort_at)
```
(Python's reader pseudo-actor never forgets: forget_at = distort_at = +inf. Reader is dropped; keep an
`immortal_memory` flag for archival entities such as written records [NEW].)

State at subjective time `sub`:
* `sub >= forget_at` -> (alive=false, R=0, distorted=true).
* else pick the last segment with seg.start <= sub (default the first): `R = (1 + max(0, sub - seg.start)/seg.S)^-0.5`,
  distorted = `sub >= distort_at`.

Example (seed 3, imp 0, fresh record id 0adad34d...): S=0.02, forget_at=0.3453 y, distort_at=0.0610 y.
With imp 1: S=30, forget_at=37.64 y, distort_at=13.25 y.

#### 3.2.3 Remembered (possibly distorted) value
If not distorted: the stored value. Else `roll = unit(seed, "shape", actor, rec.id)`:
1. alts present -> `alts[floor(roll * n) % n]`;
2. else gist present -> gist;
3. else numeric (not bool): `sign = +1 if roll >= 0.5 else -1`; `shift = (0.1 + 0.3*|2*roll - 1|) * sign` (10%..40%);
   int: `m = round_half_even(v*(1+shift))`; return m if m != v else v + sign.
   float: `m = round(v*(1+shift), 6)`; return m if m != v else round(v + 0.1*sign, 6). (0 -> +-1 / +-0.1.)
4. else -> `Value::Blurred`.
The original record value is never modified.

#### 3.2.4 belief(actor, fact, t) -> Option<(rec, R, value, eff)>
```
sub = subjective(t)
records = all records of fact with rec.t <= t   (hot, plus cold if t < mark)
succ: parent_id -> latest child (by (t,id)) among records having supersedes = parent   // dead children included
final(rec) = follow succ chain (cycle-safe)
latest: canonical(value) -> (rec, R, value)  over ALIVE records, keeping the latest (t,id) per remembered value
best = argmax over latest of order = (SOURCE_WEIGHT[final(rec).source] * eff, rec.t, rec.id)
       where eff = final(rec).conf * (0.4 + 0.6 * R)      // R of rec itself, confidence of its final successor
```
So: the same remembered value learned twice counts once (latest instance); a confidence update persists even after the
updating record is forgotten (test "refuted theory stays down": over 300 seeds the theory confidence after a failed
experiment never rises later).

#### 3.2.5 forget_tick(t, actor=None) -> [(actor, fact)] fully forgotten
For each actor (sorted) unless t < mark: move every hot record with rec.t <= t and !alive(sub(t)) to cold; facts whose hot
bucket empties are reported and removed; mark = t. **Pure optimisation: every query answer is identical with or without
it** (tests assert view(t) equal before/after, for ticks in any order). Rust may replace hot/cold with a "next expiry"
index and must keep the observational equivalence.

### 3.3 Ledger: reading

#### 3.3.1 all_items(actor, t)
For each fact with a belief: score = `-(0.6*rec.imp + 0.4*R)`; sort by (score, fact). Item = {fact, value (remembered),
source (Lie->Heard), from, because filtered to facts still believed at t, confidence = round(eff, 3),
age_years = round(max(0, sub(t) - sub(rec.t)), 2)}.

#### 3.3.2 View slice (port._slice)
`limit = clamp(limit, 0, 200)`; `used = len(canonical(card))`; iterate items in order: stop when picked == limit; if
`used + len(canonical(item)) > 8000` skip this item (continue: smaller later items may still fit); else take it.
`omitted = total - picked`. Lengths are Unicode code points. The result is a deep copy.
Test: one 9000-char item + 10 small -> 10 items, omitted 1.

#### 3.3.3 can_assert(actor, fact, value?, t?) -> Verdict
* fact not a string -> BadClaim; value not serialisable -> BadClaim.
* no belief: if any record of the fact with t' <= t exists (hot or cold) -> **Forgotten** (engine only), else **Unknown**.
  Unknown is identical for: nonexistent fact, fact only in engine truth, fact learned only later than t.
* value given and `!same(value, held)` -> ValueDiffers{held} (reveals only the agent's own belief).
  `same`: canonical JSON equality after normalising int-valued floats to int; bool != int; None != 5.
* else Ok.
`check(actor, claims[])` -> failing verdicts with their index; a claim without string `fact` -> BadClaim.

#### 3.3.4 AgentPort (sealed snapshot)
`port(actor, t)` = immutable copy of the optional card + `all_items(actor,t)`. Methods: `view(limit=40)`,
`can_assert(fact, value?)`, `check(claims)`. **No time parameter, no ledger reference**; Forgotten is reported as Unknown
with an identical message shape. A new moment needs a new port.

#### 3.3.5 false_beliefs(actor, t) (engine-only god view): facts with a belief AND a truth timeline where the belief value
differs from peek(fact, t), sorted.

### 3.4 Evidence at places (Director.plant / Ledger.perceive)
`plant(id, t, place, observable, salience=1.0, until=None, importance=0.6, hidden_cause=None, truth={})`: duplicate id ->
error; store; for each truth pair: set_truth(fact, value, t). The observable may contradict truth (false trail).

`perceive_evidence(actor, t, place, attention=1.0) -> [FactKey]`: check_alive; for each evidence id (sorted) with
place == place, ev.t <= t, (until None or t <= until): noticed iff `unit(seed, "notice", actor, ev.id) < min(1, salience*attention)`;
if noticed, learn each observable fact (sorted) as Seen, conf 0.9, imp = ev.importance. hidden_cause is never copied.
Test: 100 clues with salience 0.3 -> between 10 and 55 noticed.

### 3.5 Experiments (theory testing against an oracle)
`experiment(actor, query, oracle, t)`:
1. check_alive; key = sid(actor, query, t); cached result -> return a copy (oracle not called again).
2. raw = oracle(query copy). Must be exactly `{observations: [{fact, value}, ...]}` (no extra keys anywhere); fact matches
   FACT_ID; value is a finite scalar (bool/int/float) or a string declared with `declare_observable(fact, values)`.
   Any violation -> OracleLeak, nothing written.
3. importance = query.importance ?? 0.6, in [0,1].
4. If query has `theory` and `predicts {fact: value}`: held = belief(actor, theory, t) else error Unknown (before writing).
5. Write each observation (sorted) as Seen, conf 0.95, imp = importance.
6. If held and all predicted facts were observed: matched = all equal;
   `odds = eff/max(1e-9, 1-eff) * (3 if matched else 1/3)`; `updated = round(clamp(odds/(1+odds), 0.02, 0.95), 6)`;
   learn(theory, held.value, Inferred, because = sorted observed facts, conf = updated, imp = held.rec.imp,
   supersedes = held.rec.id). Result `{observed, matched, theory_confidence}` (never states whether the theory is true;
   matched/theory_confidence are None when no update happened).
Example: conf 0.5, imp 1, fresh -> eff 0.5 -> matched -> 0.75; mismatched -> 0.25.

### 3.6 Salience (memory importance of an event), salience.py
```
FLOOR = 0.1; TOP_BAND = 0.6; MID_BAND = 0.5
TOP_FLAGS = {threat, pain, addressed_me}; MID_FLAGS = {involves_me}
kind/flag mapping: threat->threat, pain->pain, addressed->addressed_me, hit->pain, wound->pain
base = clamp(mood_weight,1,10)/10                         if mood_weight given
     = clamp(mind.mood_weight(emotion,strength),1,10)/10  if emotion+strength given (invalid emotion -> FLOOR)
     = FLOOR otherwise
band = TOP if any top flag, MID if any mid flag, else none -> return round(base,3)
return round(min(1, band + (1-band)*base), 3)
```
Examples: {} -> 0.1; involves_me -> 0.55; addressed_me -> 0.64; threat + weight 9 -> 0.96; weight 5 -> 0.5.
The weight scale 1..10 is the mind subsystem's mood-event weight.

### 3.7 Telling (speech and reading -> listener knowledge), telling.py
* `trust_norm(tie) = (clamp(tie.trust, -100, 100) + 100) / 200`; missing tie/value -> 0 -> 0.5 (stranger). `close_norm` the
  same on close. (Same formula as mind/morale.rally.)
* `heard_confidence(trust) = round(0.7 * trust01, 6)`; a 0..1 number is clamped and used directly; stranger 0.35;
  trust -100 -> 0.0.
* SELF_CONF = 0.95 (own acts and own words are remembered as Seen).

from_utterance(listener, u, trust, now, speaker?) -> keys:
1. Knowledge only if `u.level == Words` and `u.understood in {Full, Gist, Words}`; Foreign/None -> nothing. A speaker ref is required.
2. conf = heard_confidence(trust); imp = u.importance ?? salience(addressed_me = u.addressed, involves_me = true)
   (=> 0.64 if addressed, 0.55 otherwise); clamped 0..1.
3. Gist/Words understanding: needs u.gist; learn `heard.<speaker>.<hash10(gist)>` = gist (Heard, from speaker, gist=gist).
   No gist -> nothing ("the words reached, the meaning did not").
4. Full: if text: learn `heard.<speaker>.<hash10(text)>` = text (Heard). Then claims = u.claims plus, for each about-key not in
   claims and a speaker handle given, the speaker's currently held value (if he holds it). For each claim (sorted):
   source = **Lie** if the speaker's own memory contradicts the claimed value (can_assert -> ValueDiffers), else Heard;
   learn(fact, value, source, from speaker, conf, imp). A Lie looks like Heard to the listener.
   hash10 = first 10 hex chars of sha256(text).
5. Writes that hit a suspension (Dead) are silently skipped.

note_told(speaker, to_ref, keys, now, imp = salience(involves_me) = 0.55): for each valid key learn
`told.<to>.<key>` = to_ref (Seen, 0.95) and rehearse(key, now) (retelling is rehearsal).
note_seen_by(actor, witnesses, act_key, now): learn `seen_by.<witness>.<act>` = witness (Seen, 0.95, imp 0.55).
witnesses_from_percepts(percepts, name_of): sight percepts with level in {figure, face, detail}, deduplicated refs.
from_reading(reader, facts, author, now, trust?, imp?): conf = heard_confidence(trust), imp default FLOOR 0.1; a map ->
pairs sorted by key; free text -> one entry per non-empty line with key `read.<author>.<hash10(line)>`; source Heard, from author.
contradiction(who, key, value, now) = (can_assert == ValueDiffers); unknown -> false.

### 3.8 Rumor passing at meetings, rumor.py
Called once per (teller A, hearer B) pair where B heard A's words during a scene (glue link_knowledge.scene_end), or
during daily-life talk.
```
candidates(A, now): items = A.view(now, limit=200).items
    usable = items not starting with "told." / "seen_by." and value != Blurred; first cfg.candidates (8)
    place_i = 1 - i/n   (rank i = 0..n-1; top item 1.0, last 1/n)
target_key(key, A): private (told./seen_by.) -> skip; foreign (about./heard./read.) -> unchanged;
                    else "about.<A>.<key>"   (perspective shift: A's own facts become facts about A)
pass_facts(A, B, tie_ab, tie_ba, traits_a, now, dice):
    close = close_norm(tie_ab); trust = trust_norm(tie_ba); talk = mind.talk_share(traits_a), or 0.5 without traits
    for (place, item) in candidates(A):
        if passed >= cfg.per_meeting (3): break
        key = target_key(item.fact); invalid -> continue
        if B.can_assert(key, item.value) == Ok: continue              // B already holds the same
        novelty = 0.5 ^ (item.age_years / S_MIN_YEARS)               // half-life 0.02 y ~ 7.3 days
        p = 0.3*close + 0.3*place + 0.2*novelty + 0.2*talk
        if dice("rumor", A, B, item.fact, canon(now)) >= clamp01(p): continue
        value = item.value
        if dice("rumor-distort", A, B, item.fact, canon(now)) < cfg.distort (0.15):
            value = distort(value, dice("rumor-shape", A, B, item.fact))
        conf = round(clamp01(item.confidence) * 0.7 * trust, 6)
        imp  = round(place, 6)                                       // proxy; see bug B3
        from = chain(a_ref, item.from, keep=3)   // [A] + previous chain truncated to 3; a single element stays scalar
        B.learn(key, value, Heard, from, conf, imp)   (Dead -> stop, return what passed)
    if any passed: note_told(A, b_ref, source facts, now)
distort(v, roll): bool -> !v; number -> the same 10..40% shift as 3.2.3 step 3; anything else unchanged.
meet(minds, a, b, ...): if A has no memory or no candidates -> [] and B's memory is NOT created (lazy).
```
dice: a callable or a seed for `unit(seed, *parts)`. Glue seed = "<world_seed>:rumor:<scene_key>:<minute>"; glue ties:
tie_ab = A's tie to B, tie_ba = B's tie to A, missing -> neutral.

### 3.9 Senses of an observer (observer.py)
Tables (piecewise-linear interpolation, clamped at both ends):
| table | points (x -> y) | source |
|---|---|---|
| AGE_ACUITY (age -> acuity x) | 20:1.0, 50:1.0, 65:0.8, 75:0.63, 90:0.5 | Elliott, Yang & Whitaker 1995, Optom Vis Sci 72:186 |
| AGE_LUX (age -> retinal light x) | 20:1.0, 40:0.7, 60:0.33, 80:0.2 | Weale 1961, Br J Physiol Opt |
| AGE_HEARING_LOSS (age -> dB) | 18:0, 40:2, 50:4, 60:8, 70:15, 80:25, 90:35 | ISO 7029:2017, 0.5-2 kHz, sex-averaged |
| MYOPIA_ACUITY (abs D -> acuity x) | 0:1.0, 0.5:0.67, 1:0.33, 2:0.13, 3:0.08, 6:0.05 | Smith 1991, Optom Vis Sci 68:591 |

Constants: PRESBYOPIA_AGE 45 (Duane 1922; Hofstetter 1950); DARK_DEFICIT_LG 3.0 [REG], DARK_TAU_MIN 7.0 [REG]
(Hecht, Haig & Chase 1937 J Gen Physiol 20:831; Lamb & Pugh 2004), BRIGHT_LUX 100; BAC_CONE_PER_PCT 2.5 [REG];
BAC_SIGHT_PER_PCT 1.0 [REG]; FATIGUE_SIGHT 0.15 [REG]; SHOCK_SIGHT 0.5 [REG]; SHOCK_LOSS_DB 10 [REG]; PAIN_CONE 0.3 [REG];
WATER_EARS_LOSS_DB 25 [REG] (conductive loss 20-30 dB); SUBMERGED_SIGHT 0.1 [REG] (cornea loses ~40 D under water);
NIGHT_EYES_LUX 6.0 [REG]; FIELD_DEG 200, MONO_FIELD_DEG 160 (Traquair; Spector 1990, Clinical Methods ch.116).

Unknown age => no age correction at all (hearing 0 dB, acuity x1, lux x1, near_ok None) — explicitly NOT "as if 30".

```
hearing_loss_db = +inf if trait.deaf or ears <= 0  (ears = part_functions.ears, default 1)
                else trait.hearing_loss_db + age_loss(age) + (-20*log10(ears) if ears<1) + 25*water_in_ears
                     + stunned_db + 10*shock              // submerged NOT included (it is a path property, 3.11)
sight = 0 if trait.blind or blinded or eyes <= 0   (eyes = pf.eyes, else max(left_eye, right_eye), default 1)
      else max(0, eyes * age_acuity * (glasses ? 1 : myopia(abs(min(0,myopia_d)))) * max(0, 1 - 1.0*bac)
                 * (1 - 0.15*min(1,fatigue)) * (shock ? 0.5 : 1) * (submerged ? 0.1 : 1))
cone  = (one_eye ? 160 : 200)  where one_eye = min(l,r) <= 0 < max(l,r)   (l,r default 1)
        * max(0.1, 1 - 2.5*bac) * (1 - 0.3*min(1,pain))
        if arousal > 0: cone = min(cone, 200 * tunnel(arousal))   // tunnel() injected by body; required if arousal>0
lux_factor = age_lux * dark_factor * (night_eyes ? 6 : 1)
dark_factor(t_min, lux_before=100) = 1 if t_min None or lux_before < 100 else 10^(-3*exp(-max(0,t)/7))  // t=0 -> 0.001
hearing = 0 if loss = inf else 10^(-loss/20)
smell = (smell_loss ? 0 : 1) * (submerged ? 0 : 1);  touch = 1 - 0.5*min(1,pain)
near_ok = glasses ? true : (age known ? age < 45 : None);  medium = submerged ? Water : Air;  stunned = stunned_db > 0
if asleep: sight = 0, smell = 0, touch = 0.5, cone = 0
wakes(senses, level_db, bg_db) = !asleep || (loss finite && wake(heard_as_db(level_db, bg_db, loss), bg_db))
```
`wake` comes from the body (sleep-phase arousal threshold); a sleeper without it is a configuration error, a deaf sleeper
is never woken by sound and wake() is not called.
Tests: myopia -2 D -> sight 0.13; with glasses 1.0; age 70 -> loss 15 dB; one eye + arousal 1 with tunnel(a)=1-0.7a -> cone 60.

### 3.10 Sight (light.py, tables.py, core._sight)
Physics helpers (copies of physics/checks):
* `visual_angle_arcmin(size, d) = 2*atan(size / (2*max(d,1e-6))) / (pi/10800)`.
* `light_modifier(lux) = 0 if lux >= 100; -60 if lux <= 0; else max(-60, 15*log10(lux/100))` (check modifier for light-dependent skills).
* MIN_LUX = 0.0005 [unverified; Hecht, Shlaer & Pirenne 1942 to be checked]. At or below it nothing is seen.
  Consequence noted in Python: overcast moonless night 0.00025 lx and clear sky under temperate forest canopy
  0.001*0.438 = 0.00044 lx are total blindness (open question).

Acuity (minimum angle of resolution, arcmin) vs illuminance, interpolated linearly in log10(lux), clamped:
ACUITY_BY_LUX = (0.0005:30, 0.001:20, 0.01:10, 0.1:5, 1:2.5, 10:1.3, 100:1.0) — Shlaer 1937 J Gen Physiol 21:165;
scotopic ~10' and worse (Hecht 1928; Kalloniatis & Luu, Webvision); reflectance ~0.2 assumed.
`acuity(lux, sight, contrast) = None if sight<=0 or contrast<=0 or lux<=MIN_LUX else interp_log(lux) / (sight*min(1,contrast))`.
COLOR_LUX = 3.0 (colours need about 1-3 lx; mesopic limit, Webvision).

Johnson criteria (Johnson 1958): N_MOTION 1, N_SILHOUETTE 2 (detection, 1 line pair), N_FIGURE 8 (recognition, 4 lp);
face: N_FACE 16 thresholds across FACE_W_M 0.15 m (Costen, Parker & Craw 1996, Percept Psychophys 58:602, ~8 cycles/face);
detail: DETAIL_M 0.005 m [REG] needing N_DETAIL 2.
```
sight_level(d, size, lux, contrast=1, sight=1, moving=false, has_face=true):
    mar = acuity(...); if None or size <= 0: None
    n = angle(size,d)/mar
    n < 1 -> None;  n < 2 -> (moving ? Motion : None);  n < 8 -> Silhouette
    detail = angle(0.005,d)/mar >= 2
    has_face: angle(0.15,d)/mar < 16 -> Figure; else detail ? Detail : Face
    else (objects): detail ? Detail : Figure
strength = angle(size,d)/mar (0 if not visible)
range_for(n, size, lux) = size / (2*tan(n*mar*pi/10800 / 2))
ranges(lux) for a 1.7 m person: {silhouette: range_for(2), figure: range_for(8), face: range_for(16, 0.15),
                                 detail: range_for(2, 0.005), color: figure if lux >= 3 else 0}
```
Reference values: lux 10000 -> silhouette 2922 m, figure 730.5 m, face 32.2 m, detail 8.59 m; lux 1 -> face 12.9 m,
colour 0; starlight 0.001 lx (sky_light.STARLIGHT_LUX) -> figure 36.5 m, face 1.61 m. Acuity at 3.4 lx = 1.862', 0.05 lx = 6.505'.
Tests: day: 5 m detail, 10 m face, 200 m figure; starlight 10 m figure; 0.0001 lx at 1 m none.

Forest occlusion (Poisson free path L = space.wild.sight_path_m; ray of length d is clear with probability exp(-d/L);
threshold visible share q gives d = -L*ln q): FOREST_DETAIL_L 1.0 (q = e^-1 ~ 0.368), FOREST_HIDE_L 2.0 (q = e^-2 ~ 0.135)
[q unverified]. `forest_level(level, d, L, moving)`: L None or level None -> unchanged; d/L > 2 -> None;
d/L > 1 and level > Motion -> (moving ? Motion : None). Target size and strength are NOT reduced by the forest.

Smoke (Koschmieder law): contrast = exp(-k*c*d), k = SMOKE_EXTINCTION_M2_G = 8.7 m^2/g (Mulholland & Croarkin 2000, Fire
Mater 24:227 [unverified]), c = env.smoke(src_xy, obs_xy) mean g/m^3 on the ray; below f64::MIN_POSITIVE -> 0 (invisible);
no smoke function -> 1. Fog/rain/snow are not modelled (gap; see 8.7).

Point lights: `lux_at(pos) = max(0, base) + sum(cd / max(0.5, r)^2)` (inverse square; a candle ~1 cd). Lux is evaluated at
the **source** position (what illuminates the target), then multiplied by the observer's lux_factor. All sources' lights
count, including one carried by the observer. Test: 20 cd torch at the holder under starlight -> > 50 lx.

Water: if the observer's head medium or the source medium is Water and d > WATER_SIGHT_M = 10 m -> not seen
[unverified; replacement y = 4.8/c with attenuation c, Zaneveld & Pegau 2003; 10 m <=> c = 0.48 /m]. The edge is a
medium property; acuity is not cut at the edge (submerged acuity x0.1 is separate).

Fallback scene light (no sky model): LUX_DAY 10000, LUX_TWILIGHT 3.4 (end of civil twilight; Schlyter; IES Lighting
Handbook), LUX_NIGHT_DEFAULT 0.05 [REG]; lit streets >= LUX_STREET 10 (EN 13201-2 class P, 2-15 lx).
`phase_lux(phase, lit, lux)`: a given lux wins over the phase word (0.0 included); result = lit ? max(lux, 10) : lux.

`detect_range_m(lux, level, sight, size=1.7, path_m, contrast, moving, face)`: hi = range_for(N_MOTION); 0 if hi <= 0;
ok(d) = forest_level(sight_level(d,...), d, path_m, moving) >= level; ok(hi) -> hi; else 60 bisection steps on (0, hi]
(level is monotone non-increasing in d). Test: equals min(light range, FOREST_DETAIL_L*L) for level figure.

Core sight percept:
```
none if senses.sight <= 0 or barrier.sight_blocked or !in_cone(obs, src, senses.cone_deg) or water edge
lux = lux_at(src.pos) * lux_factor; contrast = smoke; lvl = forest_level(sight_level(d, size, lux, contrast, sight,
      src.moving, kind in {Person, Animal}), d, env.sight_path_m, src.moving); None -> no percept
traits = visible_traits(src.traits, lvl, color = lux >= 3); what = [head] + seen_state(signs, posture, gear, lvl)
head = Motion/Silhouette marker at those levels, else traits.species if visible, else kind
strength = round(angle/mar, 3)
```
Gesture (channels.gesture_seen): GESTURE_SIZE_M {big 0.7 (whole arm), hand 0.2, finger 0.05}; seen iff not blocked, in cone,
and sight_level(d, size, lux, moving=true, has_face=false) in {Figure, Detail}. Glue: a gesture made in moment m is
delivered in moment m+1 as a sight percept (level Figure, flag Moving, what = [gesture, optional meaning]) to each
observer who sees it; once.

### 3.11 Hearing (sound.py, core._hearing, who_hears)
```
level_at(db1, d, losses=0) = db1 - 20*log10(max(d, 0.01)) - 0.005*max(0, d - 1) - max(0, losses)
     // spherical spreading (physics sound_level_db) + air absorption 5 dB/km (ISO 9613-1, ~1 kHz, 20 C, 70 % RH)
     // db1 None -> SILENCE (-100)
energy_sum(L) = 10*log10(sum 10^(Li/10)) over Li > -100; empty -> -100 (SILENCE)
background(bg, pos) = energy_sum([30 (AMBIENT_DEFAULT_DB) or given floor] + each bg: Diffuse{db} -> db;
                      Point{db_1m,pos} -> level_at(db_1m, dist, barrier loss); Diffuse{kind} -> BG_DB[kind]; else ignored)
floor(bg, loss) = max(bg, 20 + max(0, loss))       // HEAR_THRESHOLD_DB 20 (ANSI S3.6, speech audiometer 0 dB HL)
snr = signal - floor
hear_level(sig, bg, loss, speech):
    speech && snr >= -2  -> Words     // SNR_WORDS_DB: 50 % words in sentences (Miller, Heise & Lichten 1951,
                                      //   J Exp Psychol 41:329; Plomp & Mimpen 1979: SRT ~ -5..-6 dB)
    snr >= -6            -> speech ? Voice : Noise    // SNR_VOICE_DB = physics detection threshold
    snr >= -12           -> Noise     // SNR_NOISE_DB [REG]
    else None
identified(sig,bg,loss) = snr >= -6   (non-speech sound recognised by its kind)
heard_as_db(sig, bg, loss) = sig - (floor(bg,loss) - floor(bg,0))   // level that gives a normal ear the same SNR
medium_loss(a, b) = 30 dB if exactly one of the two media is Water else 0   // WATER_SURFACE_LOSS_DB (Urick)
```
medium_loss is applied exactly once per path (observer head medium vs source medium), never inside hearing_loss.

perceive_one hearing: base_bg = background(env.bg_sources at obs). For each sounding source X (not the observer):
`bg_X = energy_sum([base_bg] + levels at the observer of all OTHER sounding sources)` — everything else audible in this
moment masks X. sig = level_at(db_1m, d, barrier.sound_loss + medium_loss). Level None -> no percept. Asleep: if !wakes ->
no percept, else level Noise + flag Woke. what: Words -> [voice, words]; Voice -> [voice]; Noise -> [kind] if non-speech
and identified, else [unidentified sound]. strength = round(snr, 2). A source is speech iff kind == Voice or sound.kind is a
speech kind or sound.speech.

who_hears(utterance, observers, env, others): rivals = other utterances overlapping in time (t0 < t1' && t0' < t1, other
speaker). For each observer != speaker (sorted): hearing <= 0 -> None; masks = rival levels at the observer except a rival
spoken by that observer himself (turn-taking inside a moment [unverified]); bg = energy_sum([background] + masks);
sig with the utterance's own medium; level = hear_level(speech=true); asleep -> (wakes ? Noise : None).
`heard_ids(levels, need=Words)` = sorted ids with level >= need.
`max_range(db1, bg, need, loss, losses)`: 0 if not reached at 1 m; double hi from 2 while still reached and hi < 1e6; then
40 bisections. Reference (bg 30): normal voice 60 dB -> words to 38.95 m, voice to 60.96 m; 78 dB -> words to 270.7 m.

Tables (Rust: embed as const arrays, keys as enums):
* VOICE_DB (body/speech.VOICE_DB, the working table): whisper 35, undertone 52, normal 60, loud 72, shout 85.
* Fallback (perception tables) [unverified, attributed to ISO 9921:2003 table LS,A,1m]: whisper 40 [REG], relaxed 54,
  normal 60, raised 66, loud 72, very_loud 78, shout 84, max 90; Pearsons, Bennett & Fidell 1977 (EPA-600/1-77-025):
  casual 52, normal 58, raised 65, loud 76, shout 89. (Conflict with the body table, see bug B9.)
* SOUND_DB_1M (dB(A) at 1 m, all [unverified] unless noted): footsteps 55, footsteps_quiet 40, running 65,
  running_in_water 70, weapon_clash 100, body_fall 75, horn 105, whistle 100, drum 105, breathing 25, splash 60,
  pain_scream 84 (ISO 9921 shout), horse 65, bird 70. Door knock comes from space.doors (gap).
* BG_DB (diffuse at the listener, dB(A)): night_quiet 25 (WHO Night Noise Guidelines 2009), quiet 30 (physics default),
  light_rain 45, rain 55, downpour 70, light_wind 35 (Beaufort 2-3), wind 50 (4-5), strong_wind 65 (6-8), river 60,
  surf 75, crowd 65, street 60, indoors 35 (all but the first two [unverified]).
* Battle background: every engaged pair of opponents within the reach of either (weapon reach_m, else fist reach from
  physics WEAPONS) is a point source weapon_clash (100 dB at 1 m) at the pair midpoint (glue link_perception.battle_bg).

### 3.12 Smell, touch, vibration (channels.py)
* Smell blocked if observer smell <= 0 or barrier.smell_blocked.
  Strength form: `s = strength_at(obs_xy)`; None -> none; `s*smell >= 1` -> Faint; else none. (No Clear level: Stevens
  power-law exponent and "clear" ratio not found — gap.)
  Range form: `r = range_m*smell`; none if r <= 0 or d > r*FAINT_SHARE (1.0); Clear if d <= r*CLEAR_SHARE (0.3 [REG]); else Faint.
  Wind is NOT read by the core (test asserts) — the emitter's strength function owns the plume physics.
* Touch: kinds Person/Animal/Object, senses.touch > 0, d <= TOUCH_M = 0.7 m (adult arm reach 0.6-0.75 m, NASA-STD-3000).
  Descriptor "touched without seeing (groped)" iff observer medium Water or sight level in {None, Motion, Silhouette}.
* Vibration: src.vibration_m > 0 and d <= vibration_m and observer medium != Water -> Felt.
* Output percepts of one observer sorted by (src, channel string); perceive_all iterates observers sorted by id.

### 3.13 Attention (attention.py)
Capacity ATTENTION_CAPACITY = 4 objects (Cowan 2001, Behav Brain Sci 24:87; Pylyshyn & Storm 1988, Spatial Vision 3:179);
CARRY_MOMENTS = 2 [REG]; class ranks [REG, only the qualitative order is from Ohman, Flykt & Esteves 2001; Abrams & Christ
2003; Moray 1959]: threat 6, focus 5, moving 4, addressed 3, named 3, familiar 2, new 1; CARRY_BONUS 0.5 [REG].
```
select(percepts, focus, capacity=4, carry=[(Percept, age)], familiar: set, my_name):
  waited[src] = max age over carry entries with age <= 2
  groups = percepts grouped by src; for carried sources absent now (age <= 2): group = [first carried percept]
  per group: flags = union(p.flags) + Focus if src in focus or any what in focus + Named if what contains name:<my_name>
             + Familiar if src in familiar, else New unless Familiar is already flagged
  cls = max rank(flags) + (0.5 if waited)
  top = max by (level_index/(ladder_len-1), strength)
  sort by (-cls, -top.level_score, -top.strength, src)
  for each group in order: always = any channel Touch
      if always or used < capacity: noticed += group; used += (always ? 0 : 1)
      else missed += [(p, waited[src]+1) for p in group]
  return (noticed, missed)        // the caller stores missed as next moment's carry
```
Test: [a, b, c(moving), d, e, t(threat)] -> 4 noticed starting [t, c], 2 missed; touch noticed beyond capacity; focus first.

### 3.14 Bearing (bearing.py)
Angles: 0 deg = +x, counter-clockwise; rel = ((angle(obs->src) - facing + 180) mod 360) - 180, positive = left.
Sectors by |rel|: <=30 Front; <=60 FrontLeft/FrontRight; >=150 Behind; >=120 BackLeft/BackRight; else Left/Right
(FRONT_HALF 30, DIAG_HALF 30, BACK_HALF 30: 12 "clock hours" of 30 deg). VERTICAL_M = 2.0 (above a ~1.7 m head).
`bearing(obs, src, barrier, near_m)`: parts = [barrier.through?]; dz >= 2 -> Above, dz <= -2 -> Below, else if near_m given,
d <= near_m and no barrier part -> return Near; then append the side. Glue uses near_m = Hall's personal distance 1.22 m
(Hall 1966). `in_cone(cone) = cone >= 360 || |rel| <= cone/2`.
Rust: `BearingKey { through: Option<BarrierWhere>, vertical: Option<Vertical>, side: Side, near: bool }` instead of words.

### 3.15 Appearance visible at a level (appearance.py)
Postures {stand, sit, lie, kneel, walk, run, swim, crawl, fall}; moving postures {walk, run, swim, crawl, fall}.
* level Motion: only "moving" (if posture moving).
* level >= Silhouette: posture shown; below Figure kneel -> sit, crawl -> lie.
* Signs and the level they need: drowning Silhouette; burning, smoke Motion; blood_heavy, wound, shaking Figure; wet, blood,
  asleep, eyes_closed Face; wound_small Detail. Wounds of eye/face need >= Face. eyes_closed is suppressed if asleep.
  wound carries a body-part tag.
* Gear (held or carried) visible from Figure; below Face only big items {spear, axe, sword, shield, bow, sack, load,
  person, body, log, buckets, child}.
Rust: return typed `SeenFeature` values (posture, sign, gear item, held/carried) — no words.

### 3.16 Visible traits and personal labels for unknowns (labels.py)
TRAIT_LEVEL (minimum sight level): height, build -> Silhouette; species, sex, weapon, clothing, side, carry, clothing_color
-> Figure; hair, wound, age_look, beard, face_mark -> Face; eyes, insignia -> Detail.
NEEDS_COLOR = {clothing_color, hair, eyes} (dropped when lux < 3). `visible_traits(traits, level, color)`.

Personal acquaintance registry per observer (Python stores it in the observer's journal under `seen_person.<n>`):
entries {n (1,2,3... gap-free, personal), parts: accumulated trait map, name: Option, tracks: [track tokens], last: tick}.
```
find(seen, track, present):  candidates = entries whose n is not in present (numbers already used this moment)
   if track: first candidate having that track and compatible -> it
   compatible(e) = every seen trait that e also has is equal
   best = argmax over compatible candidates with overlap > 0 of (overlap, e.last, -e.n)
   (no overlap with anyone -> None)
label_for: n = find(..) or new entry n = count+1; merge parts; last = tick (moment or internal counter); add track
display_parts(n): order = LABEL_ORDER restricted to e's keys, LABEL_ORDER = [height, build, weapon, clothing,
   clothing_color, carry, wound, hair, beard, age_look, face_mark, insignia, eyes, side]; keys = first 2 (BASE_PARTS);
   rivals = other unnamed entries with the same shown parts and same sex; append the next trait in order that differs
   from some rival, recompute rivals, until none; ordinal = 1 + #remaining rivals with smaller n
merge_name(n, name): the label keeps its number and gains the name.
```
A registry belongs to one observer (error on foreign use). People indistinguishable at a level share one label (deliberate
confusion in the dark). Tests: two identical axe-men present at once -> n 1 and 2, ordinal 2; seen again later -> merged
into 1; an extra clothing trait separates (n 2, ordinal 1); a track keeps identity across trait growth; name merge persists.

### 3.17 Recognition of acquaintances (recognize.py)
RECOG_BASE [REG]: sight/detail 0.98, sight/face 0.95, sight/figure 0.35, sight/silhouette 0.10, hearing/words 0.90,
hearing/voice 0.60 (others 0). KNOW_VOICE_M 15 [REG]; MEETS_SCALE 3 [REG]; FORGET_YEARS 20 [REG]; CLOSE_DIV 200 [REG];
MISTAKE_P [REG]: detail 0, face 0.01, figure 0.08, silhouette 0.15, voice 0.05, words 0.02.
```
chance(ch, lvl, meets, years, close, dist) =
    0 if ch=hearing, lvl=voice and dist > 15
    0 if base <= 0 or meets <= 0
    clamp01(base * (1 - exp(-meets/3)) * exp(-years/20) * (1 + max(0,close)/200))
recognize(ties, percept, fam, dice, moment):
    if src in fam.people: years = (now_m - last_m)/MIN_PER_YEAR  (last_m from person, else tie.last_m, else now)
        p = chance(...); if p > 0 and d100("recog|src|ch|lvl|moment|known") <= round(100p) -> known = name, return
    mistake: lookalikes(src) intersect people, minus src; p_err = MISTAKE_P[lvl];
        if p_err > 0 and d100(".. |mistake") <= round(100*p_err): sort lookalikes by (-meets, id);
            idx = d100(".. |who") % n (0 if n == 1) -> mistaken = that person
    no dice -> every roll is the fixed 50 (deterministic threshold)
```
d100 = physics DiceSource.roll(key, 100) = 1 + (first 8 bytes of sha256(secret || "roll|100|<counter>|<key>") as u64) % 100
with rejection sampling above the largest multiple of 100, secret = sha256(canonical(["dice-v2", type(seed), seed, scope])).
Glue: acquaintances with a relation get meets = MEETS_BY_RELATION 10 [REG] (the world keeps no meeting counter);
recognised sources get the Familiar flag before attention.
Test: face, meets 10, no dice -> known (p = 0.95 * 0.964 = 0.916 -> 92 >= 50); silhouette -> not known (p 0.096).

### 3.18 Understanding speech (understand.py)
Language distance (world languages "<world>-L<k>", family = k div 4, langgen.family_of): same 0; same family
LANG_SAME_FAMILY 0.5 [REG]; else LANG_OTHER_FAMILY 1.0 [REG]. GIST_DISTANCE 0.5 [REG], WORDS_DISTANCE 0.75 [REG].
OWN_MODE [REG]: native Full, fluent Full, daily Gist, words Words. WORDS_SHARE 3, WORDS_MAX 4 [REG].
```
understood(level, dist): None -> Foreign; dist <= 0 -> OWN_MODE[level]
    level in {daily, words}: (dist <= 0.5 && level == daily) ? Words : Foreign
    native/fluent: dist <= 0.5 -> Gist; <= 0.75 -> Words; else Foreign
common_lang(spk, lis) = argmin over shared langs of (max(rank_spk, rank_lis), rank_spk, lang); None if none shared
heard_text(text, spk, lis, dist_fn, level, lang, seed_key):
    level != Words -> {None, [], false}
    lang = lang ?? common_lang ?? spk[0]
    mode = lang in lis ? understood(lis[lang], 0) : best over listener langs (sorted) of understood(lvl, dist(lang, other)),
           order Full < Gist < Words < Foreign
    accent = speaker knows lang at a level != native && listener knows lang at rank <= daily
    words: Full -> all tokens [\w-]+; Words -> tokens i with blake2b-32("<seed_key>|<i>|<tok>") % 3 == 0, at most 4; else []
```
Tests: native same -> full; L1 vs L2 (same family) -> gist; L1 vs L9 -> foreign; listener daily -> gist; speaker daily +
listener native -> full with accent; words mode -> <= 4 tokens, all from the text.

### 3.19 Room barriers (rooms.py)
Room = rectangle (x0,y0,x1,y1). barriers(a,b): None if either point missing or both on the same side (inclusive inside test).
Else crossing point p = first intersection (smallest t) of segment a->b with the four edges. If a door exists and
|p - door_xy| <= door_width/2: closed door -> {sight_blocked, smell_blocked, sound_loss = door_loss_db, AtDoor}; open door
-> None. Otherwise wall -> {sight_blocked, smell_blocked, sound_loss = wall_loss_db, BehindWall}. A door without a width is
an error. Losses and widths come from the space subsystem (space.doors).

### 3.20 Upkeep (upkeep.py)
`tick(ledgers, now_min, state, minutes_per_year, day_min=1440)`: day = now_min div day_min; if a previous day >= day ->
{day: last, gone: 0}; else forget_tick(now_min/minutes_per_year) once per distinct ledger; return {day, gone}. Run daily
from the life loop. `on_recall(who, key, now)`: rehearse (Dead -> false). `Minds`: one shared ledger keyed by actor, or
one ledger per actor created lazily with seed "<world_seed>:<actor>".

### 3.21 Autobiographical seeding (service.first_life_rows, generalised)
Rows (all Seen, conf 0.95) with importance: self.name 1.0, self.sex 0.95, self.age_years 0.9; per known person (first
CLOSE_PEOPLE = 6 of the list) name and relation 0.75, others 0.28, person.city 0.25; work.occupation 0.85, work.place 0.8;
home.city 0.95, home.city_kind 0.7, housing 0.8, address 0.85, province 0.7, country 0.9 (if any); money.currency 0.8,
monthly_income 0.75, monthly_rent 0.75, savings 0.7; each owned thing 0.25. Only listed fields pass (no planet/biome/
coordinates leak). Person keys: own id if valid and unique, else "n<index>". Batch ingest validates all rows first (exact
key set, actor, fact id, source not inferred/shown, heard needs from, topic in {self, people, work, home, money, things},
ranges) — one bad row rejects the whole batch; rows during a suspension are skipped; returns the count of new records.

---------------------------------------------------------------------------------------------------------------------

## 4. Public API (Rust)

```rust
// ---- knowledge
impl Ledger {
  fn new(seed: Seed) -> Self;
  fn learn(&mut self, a: AgentId, l: Learn) -> Result<RecordId, KErr>;         // 3.1.1; Learn = builder struct
  fn believe(&mut self, a: AgentId, fact, value, t, because, conf, imp) -> Result<RecordId, KErr>;
  fn rehearse(&mut self, a, fact, t) -> Result<bool, KErr>;
  fn suspend(&mut self, a, t) -> Result<(), KErr>;  fn resume(&mut self, a, t) -> Result<(), KErr>;
  fn advance(&mut self, t);
  fn set_truth(&mut self, fact, value, t);                                       // engine-only
  fn belief(&self, a, fact, t) -> Option<Belief>;                                // engine-side; agents use the port
  fn view(&self, a, t, limit) -> View;  fn port(&self, a, t) -> AgentPort;
  fn can_assert(&self, a, fact, value: Option<&Value>, t) -> Verdict;
  fn check(&self, a, claims: &[Claim], t) -> Vec<(usize, Verdict)>;
  fn forget_tick(&mut self, t, a: Option<AgentId>) -> Vec<(AgentId, FactKey)>;
  fn declare_observable(&mut self, fact, values);
  fn experiment(&mut self, a, q: Query, oracle: &dyn Oracle, t) -> Result<ExperimentResult, KErr>;
  fn perceive_evidence(&mut self, a, t, place, attention) -> Result<Vec<FactKey>, KErr>;
  fn to_snapshot(&self) -> LedgerSnapshot;  fn from_snapshot(s: LedgerSnapshot) -> Result<Self, KErr>;   // 5.4
}
pub struct GodView<'a>(&'a mut Ledger);   // engine / debug only
impl GodView<'_> { fn plant(&mut self, ev: WorldEvidence, truth: Vec<(FactKey,Value)>) -> Result<(),KErr>;
                   fn peek(&self, fact, t) -> Option<Value>; fn false_beliefs(&self, a, t) -> Vec<FactKey>; }
pub fn salience(ev: &SalienceEvent, mind: &dyn MindPort) -> f64;
pub mod telling { fn from_utterance(..) -> Vec<FactKey>; fn note_told(..) -> Vec<FactKey>; fn note_seen_by(..) -> Vec<FactKey>;
                  fn from_reading(..) -> Vec<FactKey>; fn witnesses(&[Percept], name_of) -> Vec<PersonRef>;
                  fn heard_confidence(Option<Tie>) -> f64; fn contradiction(..) -> bool; }
pub mod rumor   { fn candidates(..); fn pass_facts(a, b, tie_ab, tie_ba, talk_share, now, rng, refs, cfg) -> Vec<FactKey>;
                  fn meet(..) -> Vec<FactKey>; }
pub mod upkeep  { fn daily_tick(..) -> TickState; fn on_recall(..) -> bool; }

// ---- perception (pure functions)
pub fn senses_of(body: &SensesBodyView, traits: &SenseTraits, wake: Option<WakeFn>, tunnel: Option<TunnelFn>) -> Result<Senses, PErr>;
pub fn perceive_one(obs: &Observer, srcs: &[PSource], env: &PerceptionEnv, geo: &dyn Geometry, near_m: Option<f64>) -> Vec<Percept>;
pub fn perceive_all(obs: &[Observer], srcs: &[PSource], env, geo, near_m: &dyn Fn(AgentId)->Option<f64>) -> BTreeMap<AgentId, Vec<Percept>>;
pub fn who_hears(u: &Utterance, obs: &[Observer], env, geo, others: &[Utterance]) -> BTreeMap<AgentId, HearLevel>;
pub fn select_attention(ps, focus, capacity, carry, familiar, my_name) -> (Vec<Percept>, Vec<(Percept, u8)>);
pub fn recognize(ties, percept, fam: &Familiarity, rng: Option<&DiceSource>, moment: u64) -> Recognition; // {known, mistaken}
pub struct LabelRegistry { /* owner: AgentId, entries */ }
impl LabelRegistry { fn label_for(&mut self, seen: &TraitMap, track: Option<Token>, present: &[u32], tick: u64) -> Label;
                     fn merge_name(&mut self, n: u32, name: PersonRef) -> Result<(), PErr>; }
pub fn heard_text(text, spk_langs, lis_langs, dist: &dyn LangDistance, level, lang, seed_key) -> Heard; // {mode, words, accent}
pub fn sight_level(..) -> SightLevel; pub fn ranges(lux, sight, size) -> Ranges; pub fn detect_range_m(..) -> f64;
pub fn max_range(..) -> f64; pub fn level_at(..) -> f64; pub fn background_db(..) -> f64; pub fn hear_level(..) -> HearLevel;
pub fn gesture_seen(..) -> bool; pub fn phase_lux(..) -> f64; pub fn light_modifier(lux) -> f64;
pub fn room_barriers(rect, door: Option<Door>, wall_loss_db) -> Result<impl Fn(Pos,Pos)->Option<Barrier>, PErr>;
pub trait Geometry { fn dist(&self,a,b)->f64; fn angle_deg(&self,a,b)->f64; fn barrier(&self,a,b)->Option<Barrier>;
                     fn medium(&self,p)->Option<Medium>; }   // default OpenField: Euclidean, atan2, no barriers
```
Events emitted [NEW, for the world event log]: `FactLearned{agent, fact, source, record}`, `FactForgotten{agent, fact}`
(from forget_tick), `RumorPassed{from, to, facts}`, `EvidenceNoticed{agent, evidence}`, `ExperimentRun{agent, theory,
matched}`, `Woke{agent, by}`, `Recognized{observer, src}`, `Misidentified{observer, src, as_}`. Percepts are per-moment
data, not logged by default.

---------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

* **Body**: `SensesBodyView` (age, pain, arousal, bac, sleep, eye/ear injuries, submersion, dark adaptation),
  `wake(heard_as_db, bg_db)` threshold by sleep phase, `tunnel(arousal)` visual-field share, speech VOICE_DB.
* **Physics / sky / weather**: outdoor lux (sun + moons + starlight 1e-3 lx, cloud/fog factor: physics_link.sky_light.lux_outdoor),
  shared formulas light_modifier / sound_level_db / visual_angle_arcmin, fire smoke field (g/m^3), smell plume strength
  functions, DiceSource.
* **Space**: arena positions/facing, forest free path `sight_path_m(biome)` (Poisson stems + understory,
  1/L = 1/L_stem + 1/L_under, None for non-forest), door/wall sound loss and door width, Hall personal distance 1.22 m,
  medium at a point, line-of-sight / in-view helpers.
* **Society / person**: ties {close, trust, last_m} in -100..100, contacts/relations, per-person language repertoire,
  language family function.
* **Mind**: "talk" trait share 0..1, mood-event weight 1..10 from (emotion, strength).
* **Fight**: engaged pairs + weapon reach for battle background; threat_to targets.
* **Scene loop**: moment index, per-moment utterances (t0..t1 seconds), gestures, the "who heard whom in words" graph that
  drives rumor pairs at scene end.

### 5.1 Time base
Ledger time = world years (f64) = world minute / 525600. Recognition uses minutes; Python divides by 525960 (Julian year) —
use the single engine constant (bug B1). Moments are integers; utterance times are seconds within a moment.

### 5.2 RNG
All randomness is keyed hashing (stateless, order-independent), never a sequential PRNG:
* knowledge stream: `unit(seed, tag, ...)` with tags "forget", "distort", "shape", "notice", "rumor", "rumor-distort", "rumor-shape".
* perception stream: DiceSource(seed, scope "perception"), keys "recog|src|channel|level|moment|known/mistake/who".
* word sampling under partial understanding: blake2b-32 of "<seed_key>|<i>|<token>".
Rust: one `KeyedRng` trait `fn unit(&self, stream: StreamId, key: &[KeyPart]) -> f64` with a canonical binary encoding of key
parts (integers, f64 bit patterns, length-prefixed strings) and SHA-256 (or BLAKE3); no float-to-string formatting.

### 5.3 IDs
World ids never enter an agent's port. Agents refer to others by `PersonRef` = known name | personal label number |
Unknown ("someone"). Fact keys that embed persons use the ref, not the world id.

### 5.4 Persistence
Snapshot = {version 2, seed, now, cards, truth, records [{actor, layer hot|cold, rec}], mark, gaps, evidence, experiments,
observables}; a round-trip must reproduce identical views for any t and an identical serialisation.

---------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases worth porting

Knowledge
1. Truth never appears in any view; a Lie record is identical in the view to a Heard record with the same fields.
2. Heard/Lie without from, Inferred without because, unknown source, Inferred from an unknown base -> error.
3. Agents never see each other's memory (view of b is empty after a learns; b's card is b's own).
4. can_assert at t=5 for (absent fact | truth-only fact | fact learned at t=10) -> all Unknown.
5. ValueDiffers message contains the agent's wrong value, never the truth. A false belief is assertable; false_beliefs lists it.
6. check returns the index of the failing claim: [{f:1 ok}, {g}] -> [(1, Unknown, "g")].
7. imp 0 learned at 0, queried at t=1e7 -> Forgotten (before and after forget_tick; also at 2e7). The port turns it into
   Unknown with an identical message shape.
8. Survivors at 20 y out of 400 grow with importance 0.1 < 0.5 < 1.0.
9. Suspension: gap of 1 y vs 5e9 y gives identical views (age removed). Fact at 0 (imp 1), suspend at 1, resume at 1e9,
   view at 1e9+1 -> age_years = 2.0 and no t field.
10. Rehearsal at 0.02, 0.1, 0.5, 2.0 y for 300 facts (imp 0.3) -> more survive at 10 y than without.
11. Distortion: 300 numeric facts = 1000 (imp 0.4) viewed at 3 y -> some values changed, every changed value != 1000, the
    stored value intact, no "distort" field. Names with alternatives -> some alternative appears. Strings without alts ->
    Blurred appears; 0 -> some nonzero.
12. 300 suspensions x 50 facts: view <= 200 items, <= ~8000 chars, fast (< 30 s in Python), identical after forget_tick.
13. Determinism: shuffled insertion -> identical snapshot; forget_tick at shuffled times -> identical views; rehearsal call
    order (1,3,9) vs (9,3,1) -> same verdict for 200 seeds; learn order of two importances -> identical snapshot.
14. learn is idempotent (same id, one record). Snapshot round-trip identical (truth, gaps, evidence, cold layer included).
15. Experiments: theory conf 0.5 matched -> > 0.4 and result keys exactly {observed, matched, theory_confidence};
    mismatched -> view confidence < 0.5, value unchanged; oracle extras / nested keys / extra obs key -> OracleLeak;
    repeated query at the same t -> oracle called once; partial bad observation (NaN) -> nothing written; undeclared
    string value -> leak; declared value accepted.
16. Evidence: nothing before perceiving; wrong place or earlier t -> []; right place -> the fact; hidden_cause only in the
    engine snapshot; perceived at 6 -> can_assert at 5.5 false; salience 0.3 x 100 -> 10..55 noticed; a false clue keeps truth.
17. Suspended agent: perceive / learn / rehearse / experiment -> Dead; after resume perceive works; cannot suspend before
    an existing later record; non-finite times rejected.
18. Views are deep copies (mutating them changes nothing); learn copies its value.
19. A big record (9000 chars) is skipped, others shown, omitted = 1.
20. Telling: level voice / understood none / foreign -> []; full -> heard item from the speaker with the text; trust -100 ->
    conf 0; heard_confidence(1.0) = 0.7, (None) = 0.35; gist without gist -> []; with gist -> value = gist; about-key
    resolved from the speaker's memory; a claim contradicting the speaker's memory stored as Lie, shown as Heard; an
    about-key the speaker does not know is not passed; note_told -> told.anna.town.bridge and a rehearsal at T; seen_by key;
    witnesses only sight >= figure; reading a list with an empty line -> 1 fact from the author; reading a map -> key kept.
21. Rumor (weights {close 1, others 0, distort 0}, close = trust = 100): passes about.anna.self.name and
    about.anna.town.bridge; from = "Anna"; conf <= 0.7; B never gets self.name; teller gets told.bo.*; second hop chain =
    ["Bo","Anna"]; all weights 0 -> []; deterministic; distort(10,0.9) != 10, distort(true) = false, distort("x") = "x";
    lazy memory creation.
22. Salience examples in 3.6; flags never lower importance for any weight 1..10; mid band < top band.
23. Upkeep: one forget pass per day; ledgers deduplicated; imp 0 forgotten after 100 years; on_recall stores a rehearsal.

Perception
24. Observer facing away does not see but hears (day, 10 m, speech 60 dB -> sight face for the one facing, hearing words for both).
25. Self not perceived. Sleeper: speech 60 dB at 10 m not heard; horn 105 dB heard as noise with Woke.
26. Wall (sight blocked, 30 dB loss): 76 dB speech at 10 m -> voice; bearing starts with BehindWall.
27. Touch at 0.5 m by day -> touched; at 0 lx -> touched unseen.
28. who_hears: 60 dB at 5 m -> words; masked by a 78 dB rival at 5.5 m overlapping in time -> none; non-overlapping -> words.
29. Water sight edge at 10 m +- 0.01 for (water,water), (air,water), (water,air); no edge in air; acuity does not cut.
30. Water hearing: one 30 dB loss air<->water, none water<->water; who_hears agrees.
31. Forest: 5L hidden, 0.1L seen; 1.1L moving -> motion only, still -> nothing; 2.5L moving -> nothing; 0.5L as in the field
    with equal strength; dark and nearer than L -> identical to the field; detect_range = min(light, L).
32. Smell strength: s < 1 none; s >= 1 faint (never clear); None -> none even with a range; nose x2 makes 0.6 faint, not 0.4;
    nose 0 none; barrier blocks; the strength fn receives the observer (x,y) only. Range: clear at 0.3R, faint between,
    faint at R, none at 1.01R; nose scales the range; wind ignored.
33. Senses cases in 3.9; dark_factor(0) = 0.001, dark_factor(60) > 0.99; eye wound narrows the cone; wake receives heard_as_db;
    loud background hides hearing loss; awake/deaf need no wake fn.
34. Attention cases 3.13; label cases 3.16; recognition cases 3.17; understanding cases 3.18.
35. Light: day face range 25..40 m; silhouette > figure > face > detail; darker never longer; motion only when moving at
    range_for(1.5); colour 0 at 0.1 lx, > 0 at 1000 lx; phase ordering and lit streets >= 10 lx.
36. Sound: level_at(60,2) = 60 - 6.0206 - 0.005; energy_sum(60,60) = 63.01; hear_level(60,30) words, (25,30) voice,
    non-speech -> noise, (0,30) none; loss 24 dB at bg 0: 40 dB -> voice; loss 40 -> none; rain > quiet, battle > rain;
    shout range > normal; unknown effort -> error.
37. Determinism: perceive_all twice equal; no numbers inside descriptors.

---------------------------------------------------------------------------------------------------------------------

## 7. Known bugs and weaknesses in the Python version (with the Rust resolution)

No Python test fails (9 errors only from a missing networkx in a transitive import). Defects found by reading:

* **B1 Year length mismatch**: recognize.MIN_PER_YEAR = 525960 (Julian) while the engine clock uses 525600. Rust: one constant.
* **B2 Telling has no perspective shift**: from_utterance stores claimed facts under the SPEAKER's key (e.g. self.name), so a
  speaker who states his own name plants a competing self.name belief in the listener. Rumor shifts to about.<A>.,
  telling does not. Rust: structured facts with an explicit subject (8.1) make this impossible.
* **B3 Rumor importance = slice rank**: imp = place gives the teller's top item importance 1.0 at the hearer (stability 30 y)
  regardless of real importance; gossip becomes the most durable memory. Rust: hearer importance from the hearer's
  salience of the fact blended with the teller's real importance (available engine-side), e.g.
  `imp_B = max(0.1, 0.5*imp_A + 0.5*salience_B)` [NEW].
* **B4 Agent views used as engine queries**: telling.held_value and rumor.candidates read the 200-item / 8000-char slice;
  a speaker "does not know" his own facts beyond it, lie detection silently fails, large values are never retold.
  Rust: engine-side belief() and an unbounded ranked iterator; the budget applies only to agent ports.
* **B5 Talkativeness unused**: the glue passes traits_a = {} so talk share is always 0.5. Rust: pass the mind's value.
* **B6 rumor-shape key omits now**: the same pair/fact distorts identically at every meeting. Include the meeting time.
* **B7 Evidence notice roll ignores time and effort**: unit(seed, "notice", actor, ev) is fixed, so a missed clue is never
  found on revisits at the same attention. Rust: key by (actor, evidence, visit index) or accumulate search effort
  `P(found) = 1 - prod(1 - p_i)` [NEW].
* **B8 Evidence re-learned on every visit** creates a new record each time (bloat, implicit rehearsal). Rust: if already
  believed with the same value -> rehearse instead.
* **B9 Two conflicting voice tables** (body 35/52/60/72/85 vs perception fallback 40/54/60/66/72/78/84/90, with different
  word-to-level mapping). Rust: one VocalEffort enum with the body table; delete the fallback.
* **B10 Touch ignores barriers**: a source 0.6 m away behind a wall is touched. Rust: touch requires no solid barrier.
* **B11 Label inflation**: find() with no overlapping traits returns None, so a featureless silhouette without a track
  gets a NEW personal number every moment. Rust: reuse the most recent unnamed featureless label seen within a few
  moments at a compatible position [NEW], or do not label featureless sightings.
* **B12 Carry resurrects absent sources**: attention re-adds carried percepts of sources no longer perceived, so a vanished
  source can be "noticed" 1-2 moments later at its old level/bearing. Acceptable as delayed noticing, but mark such
  percepts stale [NEW] so knowledge does not treat them as current.
* **B13 Compounding decay**: rumor multiplies the teller's *effective* confidence (already x (0.4+0.6R)); an experiment
  update also bakes R into the new stated confidence. Rust: carry stated confidence and apply decay once.
* **B14 Python str() inside hash keys** (float formatting) makes cross-language determinism fragile. Rust: binary keys.
* **B15 Gaps**: smell "clear" unreachable for plume sources; fog/rain/snow do not affect sight; wind recorded but unused.
* **B16 Global mutable state** (mind_link.install, owner registry, module-level _SCENES keyed by id(ctx)) leaks across
  worlds/tests. Rust: explicit context structs.
* **B17 rehearse thaws the entire cold store** of an actor at each call (O(all forgotten)). Rust: per-record index.
* **B18 RecordId hashes conf/imp**: the same fact learned again with a different confidence is a separate record; fine,
  but a world that re-observes continuously grows memory linearly. Rust: merge consecutive identical-value Seen records
  into rehearsals of the first [NEW].

---------------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design

### 8.1 Structured facts [NEW]
```rust
pub struct Fact { subject: EntityRef /* SelfRef | Person(PersonRef) | Place | Thing | Event | Abstract(Sym) */,
                  predicate: PredicateId /* registry: name, value type, default importance, privacy */,
                  qualifier: Option<Sym> }
```
Perspective is explicit (SelfRef is stored per knower; telling and rumor rewrite A's SelfRef into Person(ref of A for B)).
Dotted string keys remain as a debug / serialisation form (about.<ref>.<predicate> etc.).

### 8.2 Perception -> knowledge bridge [NEW]
Python connects them only through prose feeds and Ledger.perceive of planted evidence. Specify: noticed percepts (after
attention) become Seen/Heard records with confidence by level (sight detail 0.95, face 0.9, figure 0.7, silhouette 0.4,
motion 0.2; hearing words 0.9, voice 0.6, noise 0.3) and importance = salience(flags: threat, addressed, ...); facts:
posture, gear, visible traits, location = (bearing, moment). Evidence becomes a PSource whose observable facts are revealed
at a minimum sight level (e.g. Detail for a blood stain), replacing the separate place lookup.

### 8.3 Sealed knowledge as a type boundary
AgentPort is a separate type with no access to Ledger, truth, time, world ids or Forgotten; the external controller and the
NPC utility AI receive only AgentPort + typed percepts carrying PersonRef. This replaces the Python string-scanning
guard.py by construction.

### 8.4 Secrets and sharing policy [NEW]
Per-fact discretion 0..1: rumor probability x (1 - discretion*(1 - close_norm)); facts tagged secret pass only if
trust_norm(A->B) > 0.75. Lying as an action: the speaker chooses a claim != belief; the listener's lie-detection chance
comes from a deception-vs-insight contest (physics checks) and, if it fires, downgrades the source to Guess and lowers trust.

### 8.5 Belief revision [NEW]
When a new record contradicts the believed value with higher weighted confidence, emit BeliefChanged and optionally reduce
trust in the earlier source (trust -= k * confidence gap). Rumor chains longer than one hop: confidence x 0.9 per extra hop.

### 8.6 Config instead of owner registry
KnowledgeConfig, RumorConfig, PerceptionConfig (all [REG] numbers) with the defaults above, loadable from TOML; species
overrides (night_eyes, smell multiplier, hearing threshold, field of view, face presence) in a SpeciesSenses table [NEW
generalisation of human-only constants].

### 8.7 Weather in perception [NEW]
Fog/rain/snow extinction via Koschmieder with meteorological visibility V: contrast = exp(-3.912*d/V); rain noise from BG_DB
by rain_mm_h bands (< 2.5 light_rain, < 7.6 rain, else downpour); wind noise by Beaufort band. Smell Clear when
s*smell >= 10 [REG placeholder].

### 8.8 Performance
Spatial pre-filter: skip sources beyond max(silhouette range at current lux, maximum audible range, vibration range).
Per-moment caches: lux at each source; total sound energy at each observer computed once and the source's own
contribution subtracted (O(N*M) instead of O(N*M^2)). Memory: fate cached in the record (invalidated on rehearsal or
suspension change); a next-expiry heap per knower instead of hot/cold scans.

### 8.9 Determinism contract
Every function here is pure in (inputs, seed, keys); output collections are BTreeMap / sorted Vec; the rounding points
(confidence 3 dp, age 2 dp, rumor/experiment 6 dp, salience 3 dp) are kept because they feed equality checks.

---------------------------------------------------------------------------------------------------------------------

## 9. Dropped (not specified)

* knowledge/author_view.py + approved_brief.json: builds an LLM author brief from BOOK.md with forbidden-term filtering and
  hash approvals — prompt and book bureaucracy.
* HEROINE, READER, source "shown", Ledger.show(pov): book narrator / reader bookkeeping (what prose has shown).
* Agent "card" schema (CARD_KEYS, CARD_FORBIDDEN, CARD_MAX_CHARS): an LLM persona card; only an opaque optional SelfCard
  remains in View for controllers that want one.
* perception/guard.py: regex sanitiser of LLM input (world ids, numbers with units, other minds, future, gap-free numbering)
  — replaced by type-level sealing (8.3).
* All Russian word tables: labels.label_words / ADJ / NOUN / ORD / INSTR / PREP, appearance POSTURE_WORDS / PART_WORDS /
  sign words, core KIND_WORD / SIGHT_WORD, touch_what words, ACCENT_WORDS, bearing word keys, the BLURRED string,
  terms.slug Cyrillic transliteration, FEED_KINDS / SELF_WORD / feed records (prose digest for the LLM) — the mechanics are
  kept as enums.
* sim.contracts.owner proposed/decide registry and golden approvals: approval bureaucracy -> plain config.
* mind_link global install mechanism (kept as an injected trait), sim.compat shims, architecture / sealing import tests.
* link_perception crowd and verb glue (flee/wait/gesture verb words): action-menu wording; the gesture mechanic is specified (3.10).
