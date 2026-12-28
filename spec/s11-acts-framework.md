# S11 — Acts Framework (action pipeline core)

Source of truth reverse-engineered: Python engine `sim/acts/*.py` (non-`fam_` files), `sim/acts/data/{core,src,sources}`,
the contract `sim/contracts/acts.py`, and the world glue that drives it (`sim/world/link_acts.py`,
`sim/world/life_acts.py`) where needed to understand the pipeline end to end.
Families (`fam_*.py`, `data/<family>/`) are specified elsewhere (s12+); this spec defines the **core they all plug into**.

Notation: **[NEW]** = invented for the Rust design, not present in Python. **[PY-BUG]** = defect found in Python.
Everything not marked is a faithful description of the Python behaviour.

---

## 1. Purpose and scope

The acts framework is the **universal action pipeline** shared by every acting body (human or animal). It turns an
*intent* (what an agent wants to do, expressed as a semantic frame) into a deterministic, physically grounded
*attempt* and its *consequences*:

```
Intent (Frame: class + role bindings)            <- chosen by an external controller (API) or by NPC utility AI
  -> Plan     (decompose: ordered steps over a CLOSED set of 65 motor/cognitive/social primitives)
  -> Ruling   (judge: species body plan, body state, things, place, -> refusal reason OR ok + skill + difficulty)
            + social qualification (offences: theft, arson, assault, insult) — never forbids, only labels
  -> Cost     (duration in seconds from primitive base times / body tempo; energy as time-weighted MET)
  -> Roll     (skill check in the physics/skill subsystem -> degree in {3,2,1,-1,-2,-3,-4}; no skill = success)
  -> Outcome  (degree -> typed effects: state change of things, things made, traces, wounds)
  -> Long actions run as Processes (advance/interrupt, half-finished state)
  -> Traces   (footprints, ash, stains, holes... with environment-dependent lifetimes)
  -> Notice   (which observers notice the act, via their existing perception level of the actor)
  -> Affordance menu (offer): ranked list of feasible (verb, target) pairs for a controller/NPC
```

Design principles carried over from Python (keep them):
- **Closed primitive vocabulary.** Any action class, however exotic, decomposes into the 65 primitives. New verbs are
  data (classes), never new code paths. The set is checked at load time (exact equality).
- **Refusal only for "physically impossible" or "not understood".** The judge never substitutes a different action.
- **Society qualifies, it does not forbid.** Crimes are possible; the law subsystem decides consequences.
- **Pure functions over plain facts.** The core never reaches into the world: the world builds an `ActorFacts`
  snapshot, the core returns rulings/effects, the world applies them. This makes the core trivially deterministic and
  testable.
- **Agents never see numbers** (Python: "no numbers to the character"). In the pure engine this becomes an API split:
  the controller-facing observation carries reason *keys* and qualitative feelings, the engine-internal ledger carries
  the numbers. [NEW] make this a typed split (`Observation` vs `LedgerEntry`) rather than string scrubbing.

Out of scope (dropped, see "dropped" list at the end): Russian morphology/lexicon text parser, LLM frame translator,
Russian feeling texts, "golden" vs "full" build bureaucracy, legacy-verb delegation to old Python handlers.

---

## 2. Data model (Rust sketches)

### 2.1 Closed enums

```rust
/// 65 primitives, exact closed set (Python primitives.NAMES; data/core/primitives.tsv must match 1:1).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug, Serialize, Deserialize)]
#[repr(u8)]
pub enum Prim {
    // group body
    MoveSelf, Posture, Grasp, Release, Carry, ExertForce, Throw, Strike,
    // group thing
    Place, Attach, Detach, Open, Close, Wear, Doff, Operate,
    // group matter
    Cut, Break, Deform, Mix, Pour, ApplySubstance, RemoveSubstance, Heat, Cool, Ignite,
    Extinguish, Wet, Dry, Assemble, Dismantle, Plant, Harvest, Dig,
    // group body_ex
    Ingest, Expel, BreatheHold, Rest, Sleep, Groom, Treat, BodyContact,
    // group mind
    Perceive, Search, Measure, Recall, Practice,
    // group sign
    Say, Gesture, Show, EmitSound, WriteMark, ReadMark, Express,
    // group society
    TransferPossession, Exchange, Bind, Command, Permit, Declare, Rite,
    // group time
    Wait, KeepDoing, Stop,
    // group society (listed last in Python)
    ControlCreature,
}
// NB: the comment groups above follow Python's NAMES order; the authoritative group of each primitive is the
// "group" column of the table in §3.1 (e.g. ControlCreature is "society", Carry is "body").

pub enum PrimGroup { Body, Thing, Matter, BodyEx, Mind, Sign, Society, Time }

/// Thematic roles (VerbNet-like, own names). The actor is implicit, never a role.
pub enum Role { Patient, Instrument, Material, Source, Destination, Recipient, Place, Manner, Amount, Topic }
// Manner, Amount, Topic carry a symbol/number, all others carry an EntityId.

pub enum EntityKind { Thing, Person, Beast, Place, Substance, Part, SelfRef, Text }

/// Allowed entity kinds per role (data/core/roles.tsv "kinds" column).
// patient:     thing,person,beast,substance,part,self,text,place
// instrument:  thing,part,substance
// material:    thing,substance
// source:      thing,place,person,beast
// destination: thing,place,person,beast
// recipient:   person,beast
// place:       place,thing
// manner/amount: (no entity)          topic: thing,person,beast,place,text,self

/// Difficulty ladder (sim.contracts.actions.DIFFICULTIES), easiest first.
pub enum Difficulty { Routine, Easy, Average, Hard, VeryHard, Extreme }   // index 0..=5

/// Check degree (sim.contracts.actions.DEGREES). 3,2 = success; 1 = success with difficulty;
/// -1 failure; -2 spoil; -3 minor mishap; -4 major mishap (contract text calls -4 "impossible", see §7).
pub struct Degree(i8);   // valid: 3,2,1,-1,-2,-3,-4

/// Sensory signature ladders of a primitive (what perception level an observer needs).
pub enum SightSig { None, Motion, Figure, Detail }   // ordered; maps to perception sight levels of same name
pub enum SoundSig { None, Quiet, Noise, Loud }       // needed hearing level: Quiet->"voice", Noise->"noise", Loud->"noise"
pub enum SmellSig { None, Faint, Clear }

/// Manner symbols (sim.contracts.stage.MANNER_WORDS values).
pub enum Manner { Quiet, Loud, Fast, Slow, Careful, Hard, Covert, Insult /* used by social.rs */ }

/// Refusal reasons (sim.contracts.acts.REFUSE) — closed, each must have a feeling key for observations.
pub enum Refuse {
    Unclear,            // "unclear": intent not understood (costs no time)
    SpeciesCannot,      // "species.cannot": body plan lacks hands/speech/grip
    BodyDown,           // "body.down": unconscious or asleep
    BodyPosture,        // "body.posture" (declared, never emitted by core)
    BodyTired,          // "body.tired": exhaustion level >= 4 for body/matter prims
    BodyNoHands,        // "body.no_hands": not enough free hands
    BodyWeak,           // "body.weak": mass > lift capacity (attempt=true)
    BodyHurt,           // "body.hurt": hurt hands (attempt=true)
    ThingNone,          // "thing.none": required role not named
    ThingNotSeen,       // "thing.not_seen": named but not perceived / unknown id
    ThingNoReach,       // "thing.no_reach"
    ThingNoTool,        // "thing.no_tool"
    ThingNoMaterial,    // "thing.no_material" (declared, never emitted by core)
    ThingUnfit,         // "thing.unfit": lacks required property
    ThingNotHeld,       // "thing.not_held"
    PlaceNoWater, PlaceNoFire, PlaceNoGround,
    PlaceNoRoom,        // declared, never emitted by core
    PlaceDark,
    PlaceMedium,
}

/// Offence kinds produced by social qualification (keys of sim.society.law.OFFENCES).
pub enum OffenceKind { Stole, Arson, Struck, Insulted /* families add: Damaged, Tortured, Confined */ }

/// Outcome feeling keys (qualitative result for the actor's observation).
pub enum Feel { Done, DoneSlow, Partial, Spoiled, Hurt, Going, Stopped, Refused(Refuse) }

pub enum WoundKind { Cut, Burn, Strain, Bruise, Choke }     // outcome-level; see §3.9 mapping to body schema
pub enum Risk { Cut, Burn, Strain, Hurt, Fall, Choke, Spill } // primitive "risk" column ("spill" has no wound mapping)
pub enum TraceKind { Footprint, Stain, Ash, Shavings, Debris, Dug, Hole, Planted, Smell, Other(Sym) }
pub enum SenseChannel { Sight, Smell }   // trace channel; families add more via Other
```

### 2.2 Primitive definition (embedded table, §3.1)

```rust
pub struct PrimDef {
    pub prim: Prim,
    pub group: PrimGroup,
    pub roles: &'static [Role],      // roles the primitive understands (order matters only for docs)
    pub needs: &'static [Need],      // preconditions, checked in order by the judge
    pub effects: &'static [EffectSpec],
    pub sight: SightSig, pub sound: SoundSig, pub smell: SmellSig,
    pub base_s: BaseSeconds,         // seconds of the reference adult per unit of work (> 0)
    pub src: TimeSource,             // provenance: Timing(key) | Mtm1(code) | Estimate
    pub met: Option<MetKey>,         // energy-cost key (§3.6)
    pub skill: Option<SkillId>,      // athletics | melee | craft | surgery | attention | persuasion
    pub diff: Difficulty,            // base difficulty; empty in data => Average
    pub risk: Option<Risk>,
    pub trace: Option<TraceKind>,    // trace left on success
}

pub enum BaseSeconds { Const(f64), FromTiming(TimingKey) }   // only Open/Close use FromTiming (door MTM-1)

pub enum Need {
    Awake,                                   // conscious and not asleep (handled by the body gate, §3.3 step 2)
    Hands(u8),                               // N free hands
    Grip, Fine,                              // species grip / fine motor (checked by species gate only)
    Speech,                                  // species speech
    Light,                                   // place.lux_ok
    Reach(Role), Held(Role), Lift(Role),     // entity in that role reachable / held (or grabbable+reachable) / liftable
    Prop(Role, PropSet),                     // entity in role has one of props ("a|b")
    Tool(Role, PropSet),                     // instrument with one of props: the named role entity or auto-found
    PlaceHas(PropSet),                       // place or a nearby entity provides (water|fire|ground|...)
}

pub enum EffectSpec {
    State(Role, StateKey),   // "state:R:<key>" -> transformation via rules table (§3.8)
    Made(ThingKindKey),      // "made:<kind>"
    Trace(TraceKind),        // "trace:<kind>"
    // Declared in Python but NEVER emitted by the core outcome (see §7, PY-BUG-1):
    Hold(Role), Drop(Role), At(Role, AtTarget /* Actor | Role */), PlaceActor, Posture,
    Need(NeedKey /* food|relief|breath|rest|sleep */), Signal(SignalKind), Known(Role), Skill(Role),
    Owner(Role, Role), Obligation, Found, Time, Process,
}
```

### 2.3 Classes (composite actions)

```rust
pub struct ClassDef {
    pub id: ClassId,              // every Prim is implicitly also a class with plan "prim()" and work 1
    pub family: FamilyId,         // "core" or a family key; duplicate class id across families = load error
    pub vn_ref: Option<Sym>,      // VerbNet 3.4 class id, documentation/coverage only
    pub plan: Vec<StepTemplate>,  // ordered sub-events ("before, during, after" as in GL-VerbNet)
    pub work: f64,                // work multiplier applied to EVERY step of the plan (>=0; default 1)
}
pub struct StepTemplate {
    pub prim: Prim,
    pub bind: StepBind,
}
pub enum StepBind {
    /// "prim()" or bare "prim": take every frame role the primitive understands.
    AllKnown,
    /// "prim(a, b=c)": step role a <- frame role a; step role b <- frame role c. Missing frame roles are skipped.
    Explicit(Vec<(Role /*step*/, Role /*frame*/)>),
}
```

### 2.4 Pipeline records (immutable, serialisable)

```rust
pub enum RoleValue { Entity(EntityId), Manner(Manner), Amount(f64), Topic(TopicRef) }

pub struct Frame {
    pub class: ClassId,
    pub roles: BTreeMap<Role, RoleValue>,  // sorted => deterministic
    pub unbound: Vec<Unbound>,             // names the controller mentioned that resolve to nothing perceived
    pub source: FrameSource,               // Api | Npc | Offer   (Python: parse|translate|offer)
}
pub struct Unbound { pub role: Option<Role>, pub name: Sym }   // [NEW] role None = the name speaks for every role (PY-BUG-10)
pub struct Step { pub prim: Prim, pub roles: BTreeMap<Role, RoleValue>, pub work: f64 }
pub struct Plan { pub frame: Frame, pub steps: Vec<Step> }   // Python's "delegate" step replaced, see §8

pub struct Ruling {
    pub ok: bool,
    pub reason: Option<Refuse>,
    pub role: Option<Role>,                // the role the refusal refers to
    pub skill: Option<SkillId>,            // roll needed? (hardest skilled step)
    pub difficulty: Difficulty,            // Average when no skill
    pub bind: BTreeMap<Role, EntityId>,    // roles the judge filled (auto-found tool)
    pub quals: Vec<Offence>,               // social qualification (only on ok)
    pub attempt: bool,                     // refusal after the attempt started (weak, hurt hands): costs time [NEW use]
}
pub struct Offence { pub kind: OffenceKind, pub victim: AgentId }

pub struct Effect {                        // "common form" effect (who, what, key, delta)
    pub who: EntityOrPlace,                // thing changed / actor / place
    pub what: EffectWhat,                  // State | Made | Trace | Wound  (+ [NEW] the declared kinds of §2.2)
    pub key: Sym,                          // e.g. entity id, "acts:<n>:<k>", place id
    pub delta: EffectDelta,
}
pub enum EffectDelta {
    State { to: StateKey, from: StateKey },          // from = "" if no prior state
    Made { kind: ThingKindKey, from: Vec<EntityId> },// consumed/used inputs (material+patient, or the transformed patient)
    Trace { kind: TraceKind, by: AgentId },
    Wound { kind: WoundKind, site: WoundSite /* Hand|Body */, severity: Severity /* Minor|Moderate */, by: AgentId /* whose act did it */ },
}

pub struct ActResult {
    pub done: bool,            // degree >= 1
    pub feel: Feel,
    pub degree: Degree,        // 3 when no roll
    pub effects: Vec<Effect>,
    pub seconds: f64,
}
```

### 2.5 Facts snapshot (input to the pure core)

Built by the world for one actor at one instant (Python `sim.contracts.acts` docstring + `link_acts.facts_of`).
Rust: the records are the contract's (s01 3.18): `ActorFacts` is `we_contracts::acts::ActFacts` (`we_acts::Facts` is a plain
alias of it), `SpeciesAbilities` is `SpeciesCaps`, `BodyFacts` is `BodyCaps` and `labels` is `words`. Food state, craft
material and the like are not in `EntityFacts`: the world stages them for the family engine as typed facts.

```rust
pub struct ActorFacts {
    pub species: SpeciesAbilities,
    pub body: BodyFacts,
    pub entities: BTreeMap<EntityId, EntityFacts>,   // ONLY what the actor perceives (perception filter)
    pub place: PlaceFacts,
    pub skills: BTreeMap<SkillId, f32>,              // optional; judge only uses skill names
    pub needs: NeedLevels,                           // for offer ranking
    pub consent: BTreeSet<AgentId>,                  // persons who asked for / permitted the act
}
pub struct SpeciesAbilities {
    pub hands: u8,        // grasping limbs; human 2
    pub grip: f32,        // 0..1; "has hands" requires hands>=1 && grip>=0.25
    pub fine: bool,       // fine motor control
    pub speech: bool,
    pub swim: bool, pub dig: bool,  // dig: can dig with paws
    pub mouth: bool,      // can grasp/carry with mouth
}
// Human default: {hands:2, grip:1.0, fine:true, speech:true, swim:true, dig:true, mouth:true}
// Beast without species card (Python fallback): {hands:0, grip:0, fine:false, speech:false, swim:false, dig:false, mouth:true}
// Python: an EMPTY abilities map means "human" (everything allowed).

pub struct BodyFacts {
    pub conscious: bool,            // default true
    pub asleep: bool,               // default false
    pub posture: Posture,           // Standing|Sitting|Lying|InWater (Python: "стоя"|"сидя"|"лёжа"|"в воде")
    pub tired: u8,                  // 0..=4 exhaustion level
    pub free_hands: u8,             // default = species.hands (Python default 2 if unknown); world: count of the Free hand slots (§8.4)
    pub lift_kg: Option<f64>,       // max liftable mass; None = unchecked
    pub tempo: f64,                 // > 0, 1 = reference adult (ratio reference_time / this_body_time); bad -> 1
    pub manual: f64,                // > 0 finite, manual-work time multiplier (bigger = slower); bad -> 1
    pub cold_hands: bool,
    pub pain: f32,                  // 0..1
    pub hurt_hands: bool,
    pub mouth_free: bool,           // [NEW] default true; the mouth can grasp (§8.4)
    pub slots: Option<Vec<GraspSlot>>, // [NEW] grasp slots (§8.4); None = derived from free_hands and mouth_free
    pub speed_m_s: Option<f64>,     // [NEW] walking speed now (§8.10); None = unknown: the flat walking MET
}
pub struct EntityFacts {
    pub kind: EntityKind,
    pub props: BTreeSet<PropKey>,   // affordances (§3.8)
    pub reach: bool,                // within reach
    pub held: bool,                 // in actor's hands
    pub mass_kg: Option<f64>,
    pub owner: Option<AgentId>,
    pub mine: bool,                 // owned by actor
    pub state: Option<StateKey>,    // "whole"/None = pristine
    pub labels: Vec<Sym>,           // [NEW] stable names for API/offer display (Python: Russian words/forms)
    pub item_kind: Option<ItemKind>, // [NEW] kind of an item (offer keys "kind:<k>"); None = not an item
}
pub struct PlaceFacts {
    pub id: Option<PlaceId>,
    pub props: BTreeSet<PropKey>,   // from place kind / medium / tags / env flags (§3.8)
    pub lux_ok: bool,               // lux >= LUX_WORK (light to discern a small object; unknown lux => true)
    pub indoors: bool, pub rain: bool, pub wind: bool, pub private: bool,
}
pub struct NeedLevels { pub hunger: f32, pub thirst: f32, pub sleep: f32, pub cold: f32 }  // each 0..1
```

### 2.6 Process (long action) and Trace store

```rust
pub struct Process {
    pub id: ProcessId,
    pub actor: AgentId,
    pub plan: Plan,
    pub need_s: f64,                  // work-seconds to finish
    pub done_s: f64,                  // accumulated work-seconds
    pub place: Option<PlaceId>,
    pub effects: Vec<Effect>,         // deferred completion effects
    pub state: ProcState,             // Going | Done | Stopped
    pub family: FamilyId,             // owner family ("" = core)
    pub data: FamilyPayload,          // opaque family fields (core never reads them)
    pub started_at_s: f64,            // world seconds since epoch
}

pub struct TraceRec {
    pub kind: TraceKind,
    pub by: AgentId,
    pub at_s: f64,                    // world seconds since epoch
    pub life_s: f64,                  // lifetime (may be +inf for permanent family traces)
    pub family: FamilyId,
    pub extra: FamilyPayload,         // family fields; may NOT override kind/by/at_s/life_s
}
pub struct TraceStore { pub by_place: BTreeMap<PlaceId, Vec<TraceRec>> }  // insertion order per place

pub struct ActsStore {                // Python world_data["acts"]
    pub traces: TraceStore,
    pub log: Vec<ActLogEntry>,        // ledger of outcomes: actor, class, degree, seconds, effects
    pub made: Vec<MadeRec>,           // {by, key, kind, at}
    pub processes: BTreeMap<ProcessId, Process>,
    pub met: BTreeMap<AgentId, MetRec>, // {met, seconds, at_s}: energy load of the agent's current act
    pub n: u64,                       // roll counter (sub-key for deterministic RNG)
}
```

---

## 3. Algorithms (exact)

### 3.1 Primitive table (embed; source `sim/acts/data/core/primitives.tsv`)

Columns: `roles` comma list; `needs` space list of need keys; `effects` space list; `sight/sound/smell` signature;
`base_s` seconds per unit work for a reference adult (30 y); `src` provenance: `timing:<key>` = body timing table,
`MTM-1:<elements>` = Methods-Time Measurement, `est` = order-of-magnitude estimate [unverified]; `met` = MET key (§3.6);
`skill`, `diff` (empty = average), `risk`, `trace`.

Need key grammar: `awake` | `hands:N` | `grip` | `fine` | `speech` | `light` | `reach:R` | `held:R` | `lift:R` |
`prop:R:a|b` | `tool:R:a|b` | `place:a|b`. Effect grammar: `state:R:<key>` | `made:<kind>` | `trace:<kind>` |
`hold:R` | `drop:R` | `at:R:<actor|role>` | `place:actor` | `posture` | `need:<n>` | `signal:<kind>` | `known:R` |
`skill:R` | `owner:R:R2` | `obligation` | `found` | `time` | `process`.

Load-time validation (all must hold or load fails): set of rows == the 65 enum variants, no duplicates; group in
GROUPS; sight/sound/smell in their ladders; base_s > 0; an empty base_s is only allowed with `src = timing:<key>` where
key exists in the timing table (only `open`/`close` use this); every role named by reach/held/lift/prop/tool needs
is in the primitive's own roles.

| prim | group | roles | needs | effects | sight | sound | smell | base_s | src | met | skill | diff | risk | trace |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| move_self | body | destination,source,manner | awake | place:actor | motion | quiet |  | 0.75 | timing:шаг | walk | athletics | routine | fall | footprint |
| posture | body | manner | awake | posture | figure | quiet |  | 1.5 | timing:встать | stand |  |  |  |  |
| grasp | body | patient,source | awake hands:1 grip reach:patient lift:patient | hold:patient | figure | quiet |  | 1.0 | timing:взять | stand |  |  |  |  |
| release | body | patient,destination | awake held:patient | drop:patient | figure | quiet |  | 0.3 | MTM-1:RL1+M | stand |  |  |  |  |
| carry | body | patient,destination | awake hands:1 grip held:patient lift:patient | at:patient:actor | figure | quiet |  | 1.0 | timing:шаг | carry | athletics | routine | strain | footprint |
| exert_force | body | patient,destination,manner | awake reach:patient | state:patient:moved | figure | noise |  | 2.0 | est | lift | athletics | easy | strain |  |
| throw | body | patient,destination | awake hands:1 held:patient | at:patient:destination | figure | noise |  | 1.0 | est | stand | athletics | easy |  |  |
| strike | body | patient,instrument | awake reach:patient | state:patient:struck | figure | noise |  | 0.6 | timing:удар | fight | melee | easy | hurt |  |
| place | thing | patient,destination | awake hands:1 held:patient | at:patient:destination | figure | quiet |  | 0.8 | MTM-1:M+P | stand |  |  |  |  |
| attach | thing | patient,destination,instrument | awake hands:2 fine held:patient prop:patient:attachable | state:patient:attached | detail | quiet |  | 5 | est | hands | craft | easy |  |  |
| detach | thing | patient,source | awake hands:1 reach:patient prop:patient:attached | state:patient:detached | detail | quiet |  | 3 | est | hands | craft | easy |  |  |
| open | thing | patient,instrument | awake hands:1 reach:patient prop:patient:openable | state:patient:open | figure | quiet |  |  | timing:открыть дверь | stand |  |  |  |  |
| close | thing | patient | awake hands:1 reach:patient prop:patient:openable | state:patient:closed | figure | quiet |  |  | timing:закрыть дверь | stand |  |  |  |  |
| wear | thing | patient | awake hands:1 held:patient prop:patient:wearable | state:patient:worn | figure | quiet |  | 20 | est | stand |  |  |  |  |
| doff | thing | patient | awake hands:1 prop:patient:worn | state:patient:off | figure | quiet |  | 15 | est | stand |  |  |  |  |
| operate | thing | patient,manner | awake hands:1 reach:patient prop:patient:mechanism | state:patient:operated | detail | noise |  | 3 | est | hands | craft | average |  |  |
| cut | matter | patient,instrument | awake hands:1 fine reach:patient prop:patient:cuttable tool:instrument:sharp | state:patient:cut | detail | quiet |  | 4 | est | hands | craft | easy | cut | shavings |
| break | matter | patient,instrument | awake hands:1 reach:patient prop:patient:breakable | state:patient:broken | figure | noise |  | 2 | est | lift | athletics | easy | strain | debris |
| deform | matter | patient,instrument,manner | awake hands:2 reach:patient prop:patient:deformable | state:patient:shaped | detail | quiet |  | 30 | est | hands | craft | average |  |  |
| mix | matter | material,destination | awake hands:1 prop:material:mixable tool:destination:container | made:mixture | detail | quiet |  | 20 | est | hands | craft | easy |  |  |
| pour | matter | patient,destination | awake hands:1 held:patient prop:patient:liquid | state:patient:poured | figure | quiet |  | 3 | est | stand |  |  | spill | stain |
| apply_substance | matter | material,patient | awake hands:1 reach:patient prop:material:substance | state:patient:coated | detail | quiet | faint | 10 | est | hands | craft | routine |  | stain |
| remove_substance | matter | patient,instrument | awake hands:1 reach:patient | state:patient:clean | figure | quiet |  | 30 | est | hands |  |  |  |  |
| heat | matter | patient,instrument | awake reach:patient place:fire | state:patient:hot | figure | quiet | faint | 60 | est | cook | craft | easy | burn |  |
| cool | matter | patient | awake reach:patient | state:patient:cool | detail |  |  | 60 | est | stand |  |  |  |  |
| ignite | matter | patient,instrument | awake hands:2 fine reach:patient prop:patient:flammable place:fire | state:patient:burning | figure | quiet | clear | 30 | est | hands | craft | average | burn | ash |
| extinguish | matter | patient,material | awake reach:patient prop:patient:burning | state:patient:out | figure | noise | clear | 10 | est | stand |  |  | burn | ash |
| wet | matter | patient | awake reach:patient place:water | state:patient:wet | figure | quiet |  | 5 | est | stand |  |  |  |  |
| dry | matter | patient | awake reach:patient prop:patient:wet | state:patient:dry | figure |  |  | 600 | est | stand |  |  |  |  |
| assemble | matter | material,instrument,patient | awake hands:2 fine prop:material:part | made:thing | detail | noise |  | 120 | est | hands | craft | average | cut | shavings |
| dismantle | matter | patient,instrument | awake hands:2 reach:patient prop:patient:assembled | state:patient:apart | detail | noise |  | 60 | est | hands | craft | average | cut | debris |
| plant | matter | material,place | awake hands:1 place:ground prop:material:seed | trace:planted | figure | quiet |  | 30 | est | garden | craft | easy |  | dug |
| harvest | matter | patient | awake hands:1 reach:patient prop:patient:ripe | made:produce | figure | quiet |  | 10 | est | garden | craft | routine |  |  |
| dig | matter | place,instrument | awake place:ground | trace:hole | figure | noise |  | 120 | est | dig | athletics | easy | strain | dug |
| ingest | body_ex | patient | awake reach:patient prop:patient:edible | need:food | detail | quiet |  | 30 | est | sit |  |  | choke |  |
| expel | body_ex | manner | awake | need:relief | figure | noise | clear | 60 | est | stand |  |  |  |  |
| breathe_hold | body_ex |  | awake | need:breath | detail |  |  | 5 | est | stand |  |  |  |  |
| rest | body_ex | place | awake | need:rest | figure |  |  | 60 | est | sit |  |  |  |  |
| sleep | body_ex | place |  | need:sleep | figure | quiet |  | 600 | est | sleep |  |  |  |  |
| groom | body_ex | patient,instrument | awake | state:patient:groomed | figure | quiet |  | 60 | est | stand |  |  |  |  |
| treat | body_ex | patient,instrument | awake hands:2 fine reach:patient prop:patient:alive | state:patient:treated | detail | quiet |  | 30 | timing:перевязать | stand | surgery | average |  | stain |
| body_contact | body_ex | patient,manner | awake reach:patient prop:patient:alive | signal:touch | figure | quiet |  | 2 | est | stand |  |  |  |  |
| perceive | mind | patient,manner | awake | known:patient | detail |  |  | 3 | est | stand | attention | routine |  |  |
| search | mind | place,patient | awake | found | figure | quiet |  | 30 | est | stand | attention | easy |  |  |
| measure | mind | patient,instrument | awake fine reach:patient | known:patient | detail |  |  | 10 | est | stand | craft | easy |  |  |
| recall | mind | topic | awake | known:topic |  |  |  | 3 | est | sit |  |  |  |  |
| practice | mind | topic,instrument | awake | skill:topic | figure | quiet |  | 600 | est | stand | craft | easy |  |  |
| say | sign | recipient,topic | awake speech | signal:say |  | noise |  | 2 | timing:слог | stand |  |  |  |  |
| gesture | sign | recipient,manner | awake | signal:gesture | figure |  |  | 1 | est | stand |  |  |  |  |
| show | sign | patient,recipient | awake hands:1 held:patient | signal:show | figure |  |  | 2 | est | stand |  |  |  |  |
| emit_sound | sign | manner | awake | signal:sound |  | loud |  | 1 | est | stand |  |  |  |  |
| write_mark | sign | instrument,patient,topic | awake hands:1 fine light tool:instrument:writing | made:text | detail | quiet |  | 60 | est | sit | craft | easy |  |  |
| read_mark | sign | patient | awake light prop:patient:text | known:patient | detail |  |  | 30 | est | sit |  |  |  |  |
| express | sign | manner | awake | signal:express | figure | noise |  | 3 | est | stand |  |  |  |  |
| transfer_possession | society | patient,recipient | awake hands:1 held:patient | owner:patient:recipient | figure | quiet |  | 2 | timing:передать | stand |  |  |  |  |
| exchange | society | patient,recipient,material | awake hands:1 held:patient | owner:patient:recipient | figure | quiet |  | 10 | est | stand | persuasion | easy |  |  |
| bind | society | recipient,topic | awake speech | obligation | figure | quiet |  | 10 | est | stand |  |  |  |  |
| command | society | recipient,topic | awake speech | signal:command | figure | noise |  | 3 | est | stand | persuasion | easy |  |  |
| permit | society | recipient,topic | awake speech | signal:permit | figure | quiet |  | 3 | est | stand |  |  |  |  |
| declare | society | patient,topic | awake speech | signal:declare | figure | noise |  | 10 | est | stand |  |  |  |  |
| rite | society | patient,place,topic | awake | signal:rite | figure | noise | faint | 300 | est | stand |  |  |  |  |
| wait | time | amount | awake | time | figure |  |  | 60 | est | stand |  |  |  |  |
| keep_doing | time |  | awake | process | figure |  |  | 60 | est | stand |  |  |  |  |
| stop | time |  | awake | process | figure |  |  | 1 | est | stand |  |  |  |  |
| control_creature | society | patient,destination,manner | awake reach:patient prop:patient:tame | state:patient:led | figure | noise |  | 10 | est | stand | athletics | average | hurt | footprint |

Timing values referenced (from body timing subsystem, reference adult):
- `timing:шаг` (step) = 0.4955 s computed (0.415 x height / walking speed); the TSV row stores 0.75 explicitly.
- `timing:открыть дверь` (open door) = TMU_S x (R30B + G1A + T90S + M30B + RL1) = 0.036 x (12.9+2.0+5.4+13.4+2.0) = **1.2852 s**.
- `timing:закрыть дверь` (close door) = 0.036 x (12.9+2.0+13.4+2.0) = **1.0908 s**.
  MTM-1 element values (TMU): R30B 12.9, G1A 2.0, M30B 13.4, T90S 5.4, P3NSD 53.4, APA 10.6, RL1 2.0; 1 TMU = 0.036 s
  (1/100000 h). Only these two rows take base_s from timing; their time is additionally multiplied by `body.manual`.
- Other `timing:` src values are provenance notes only (values are stored in base_s): встать (stand up) 1.5 s =
  ROUND_S/2 with ROUND_S = 3.0 s; взять (take) 1.0 s; удар (strike) = ROUND_S 3.0 (row stores 0.6); перевязать (bandage)
  60 s (row stores 30); слог (syllable) 0.2 s = 1/5 syl/s (Pellegrino 2011) (row stores 2); передать (hand over) 1.5 s (row stores 2).

Skill ids appearing: athletics, melee, craft, surgery, attention, persuasion.

### 3.2 Decompose (Frame -> Plan)

Core classes (embed; `data/core/classes.tsv`; VerbNet 3.4 ref in brackets; families add many more via their own
classes tables — Python counts 656 engine classes total):

| class | plan | work | vn |
|---|---|---|---|
| wash | wet(patient) > remove_substance(patient,instrument) | 1 | wipe_manner-10.4.1 |
| cook | heat(patient,instrument) | 5 | cooking-45.3 |
| fetch | move_self(destination=source) > grasp(patient,source) | 1 | get-13.5.1 |
| bring | grasp(patient) > carry(patient,destination) > release(patient,destination) | 1 | bring-11.3 |
| put_in | grasp(patient) > place(patient,destination) | 1 | put-9.1 |
| fill | pour(patient=material,destination=patient) | 1 | fill-9.8 |
| feed | transfer_possession(patient,recipient) | 1 | give-13.1 |
| sweep | remove_substance(patient,instrument) | 3 | wipe_manner-10.4.1 |
| sharpen | deform(patient,instrument) | 5 | other_cos-45.4 |
| sew | assemble(material,instrument,patient) | 3 | build-26.1 |
| weave | deform(patient,instrument) | 10 | build-26.1 |
| climb | move_self(destination,manner) | 4 | run-51.3.2 |
| crawl | posture > move_self(destination) | 2 | run-51.3.2 |
| hide_thing | grasp(patient) > place(patient,destination) | 2 | put-9.1 |
| lead_creature | control_creature(patient,destination) > move_self(destination) | 1 | accompany-51.7 |
| undress | doff(patient) | 1 | dress-41.1.1 |
| dress | wear(patient) | 1 | dress-41.1.1 |
| taste / smell / look | perceive(patient,manner) | 1 | peer-30.3 / see-30.1.1 |
| listen | perceive(patient,manner) | 2 | see-30.1.1 |

Plus: every primitive P is a class with plan `P()` and work 1. Duplicate class id (core vs family, or two families) = load error.

Algorithm `plan(frame) -> Result<Plan, UnknownClass>`:
1. Look up class (Python: KeyError if missing -> world reports a fumble/refusal).
2. For each StepTemplate (template string split on `>`, whitespace removed, regex `^([a-z_]+)(?:\((.*)\))?$`; unknown prim
   = load error):
   - `Explicit` list: for each spec `mine[=theirs]`: value = frame.roles[theirs or mine]; if present, step.roles[mine] = value.
   - `AllKnown` (no args or empty parens): step.roles = { r: frame.roles[r] for r in prim.roles if r in frame.roles }.
   - step.work = class.work (same multiplier for every step).
3. Python "delegate" short-circuit (legacy.tsv: lemma/class/primitive -> old handler) is **dropped**; in Rust every class
   is either a core plan or a family handler (see §8.2).

### 3.3 Judge (Plan x Facts -> Ruling)

`judge(plan, facts)`: `unbound_for(role)` = some name in `plan.frame.unbound` has this role or no role ([NEW]: a name left
unresolved for one role counts only for that role, one without a role for all; Python has one flag for the whole frame,
PY-BUG-10). Unresolved names carry FRAME roles. For a step whose template binds `mine=theirs` (3.2), the step role `mine`
is first translated back to its frame role `theirs`: in fill = pour(patient=material,destination=patient) a missing pour
patient is `ThingNotSeen` when the name left unresolved was for Material, and `ThingNone` when it was for Patient. A role
the template does not rename, and class-level needs, use the role itself.
Steps judged **in order; first refusal wins**.
For each ok step, merge its `bind`; track the hardest skilled step: start with (skill none, diff Routine); a step with a
skill replaces it when `index(step.diff) >= index(current)` (ties -> later step wins). Final: ok, skill, difficulty
(Average if no skill), merged bind, quals = social::quals(plan, facts).

`judge_step(step, facts)` — exact order:
1. **Species gate**: if !species_allowed(prim, facts.species) -> `SpeciesCannot`.
2. **Body gate**: if prim != Sleep and (!conscious or asleep) -> `BodyDown`.
   If tired >= 4 and prim.group in {Body, Matter} -> `BodyTired`.
3. For each need, in table order (`role` = first arg; entity = step.roles[role] or bind[role]):
   - `Hands(n)`: if the usable hand slots (§8.4; Python: free_hands, default species.hands, default 2) < n -> `BodyNoHands`;
     else if hurt_hands -> `BodyHurt` (attempt=true).
   - `Speech` and !species.speech -> `SpeciesCannot`.
   - `Light` and !place.lux_ok -> `PlaceDark`.
   - `Reach|Held|Lift|Prop` (only if role in prim.roles):
     - no entity named: if kind==Prop and role in {Instrument, Material, Destination} -> skip (optional role; property
       required only when named). Else -> `ThingNotSeen` if prim != Wait and unbound_for(frame role of role),
       else `ThingNone`; role=role.
     - id named but not in facts.entities -> `ThingNotSeen` (role).
     - Reach: !(reach || held) -> `ThingNoReach`.
     - Held: !held && !(reach && props contains "grabbable") -> `ThingNotHeld` if !reach else `ThingUnfit`.
     - Lift: if lift_kg and mass_kg both known and mass > lift_kg -> `BodyWeak` (attempt=true).
     - Prop(set): props ∩ set empty -> `ThingUnfit`.
   - `Tool(role, set)`: if entity named and known: props ∩ set empty -> `ThingNoTool`. [NEW] Named but unknown, or unnamed
     and unbound_for(frame role of role) -> `ThingNotSeen` (Python takes another tool, PY-BUG-4).
     Otherwise: found = find_tool(facts, set, exclude = all values of step.roles); none -> `ThingNoTool`; else
     bind[role] = found.
   - `PlaceHas(set)`: if !place_has(facts, set) -> reason by FIRST alternative: water->`PlaceNoWater`, fire->`PlaceNoFire`,
     ground->`PlaceNoGround`, else `PlaceMedium`.
   - `Awake`, `Grip`, `Fine` are not checked here (covered by gates 1–2).
4. ok: skill = prim.skill, difficulty = difficulty_for(prim, facts) if skill else Average, bind.

`find_tool(facts, set, exclude)`: first pass held==true, second pass held==false && reach==true; within each pass iterate
entity ids in **sorted order**; skip excluded ids; return first with props ∩ set ≠ ∅.

`place_has(facts, set)`: true if place.props ∩ set ≠ ∅. Else expand: fire -> {heat_source, fire_starter, burning}
(for the primitive heat without fire_starter: a flint lights a fire and heats nothing);
water -> {liquid, water}; ground -> {ground}; if the expansion is non-empty, true iff find_tool(facts, expansion) finds
an entity (held, or reachable). Else false.

`difficulty_for(prim, facts)`: i = index(prim.diff) (unknown -> Average). +1 each for: !place.lux_ok; body.cold_hands;
body.tired >= 3; body.pain >= 0.5; body.posture == InWater. Clamp to [0, 5]. (Docstring mentions "improvised tool
harder / own tools as-is" — not implemented; see §8 [NEW] tool quality.)

Delegate plans (Python): only social quals computed, species NOT checked despite the docstring (PY-BUG-5).

### 3.4 Species gate (`species_allowed(prim, abil)`)

```
if abil is empty: return true                                    // = human
needs = { need-kind names of prim }
if Speech in needs and !abil.speech: return false
has_hands = abil.hands >= 1 && abil.grip >= 0.25
if needs ∩ {Hands, Grip} ≠ ∅ and !has_hands: return prim ∈ MOUTH_OK && abil.mouth
if Fine in needs and !(has_hands && abil.fine): return false
if prim == Dig and !has_hands: return abil.dig
if !has_hands && !abil.speech:
    return prim ∈ ANIMAL_OK || (prim ∈ MOUTH_OK && abil.mouth) || (prim == Dig && abil.dig)
return true
MOUTH_OK  = {Grasp, Release, Carry, Ingest, Groom, BodyContact, Strike, ExertForce}
ANIMAL_OK = {MoveSelf, Posture, Rest, Sleep, Expel, BreatheHold, Perceive, Search, EmitSound, Express, Gesture,
             Wait, KeepDoing, Stop, Recall}
```
[NEW] (DECISIONS.md 41) Rust: for a person of a native species `grip = SpeciesProfile.manipulator`,
`fine = manipulator >= 0.6` (s03 3.34), `hands = 2` when `manipulator >= 0.25`, else 0 (the profile has no hand count). The other
abilities are the human default.
Reference results: abilities {hands 0, grip 0, mouth true} -> available = [move_self, posture, grasp, release, carry,
exert_force, strike, ingest, expel, breathe_hold, rest, sleep, groom, body_contact, perceive, search, recall, gesture,
emit_sound, express, wait, keep_doing, stop]. {hands 0, grip 0, mouth false, dig true} -> [move_self, posture, dig, expel,
breathe_hold, rest, sleep, perceive, search, recall, gesture, emit_sound, express, wait, keep_doing, stop].

### 3.5 Social qualification (`quals(plan, facts) -> Vec<Offence>`)

```
OFFENCE_OF: grasp,carry,ingest,transfer_possession,harvest,break,cut,dismantle,deform -> Stole
            ignite -> Arson;  strike,exert_force,throw -> Struck;  expel,express,body_contact -> Insulted
LIVING_ONLY = {strike, exert_force, throw, expel, express, body_contact}
THING_ONLY  = {grasp, carry, ingest, transfer_possession, harvest, break, cut, dismantle, deform, ignite}
for step in plan.steps:
    kind = OFFENCE_OF[step.prim] else continue
    target = step.roles[Patient] or step.roles[Recipient]; e = facts.entities[target] else continue
    if prim in LIVING_ONLY:
        if e.kind != Person or target in consent: continue
        if prim in {expel, express} and manner not in {Hard, Insult}: continue
        // body_contact: insult regardless of manner (Python quirk, see PY-BUG-6)
        victim = target
    else:
        if e.mine or e.owner is None: continue
        victim = e.owner; if victim in consent: continue
    push (kind, victim) once (dedupe by pair, keep first-occurrence order)
```
The world then calls law.qualify + consequences with witnesses (society subsystem).

### 3.6 Cost: duration and energy

```
tempo  = facts.body.tempo  if finite and > 0 else 1.0
manual = facts.body.manual if 0 < manual < inf else 1.0
step_seconds(step) = prim.base_s * max(step.work, 0) / tempo * (manual if prim is a door primitive (open, close) else 1)
plan_seconds = Σ step_seconds          (Python: delegate plans = 0, the old handler prices them)
```
Energy (MET): each primitive's `met` key -> body exertion key (`data/src/met_keys.tsv`) -> MET value (body tables,
Compendium of Physical Activities: Ainsworth et al. 2011, MSSE 43:1575; check vs Herrmann et al. 2024, J Sport Health Sci
13(1):6-12, PMC10818145):

| met key | exertion key | MET | Compendium code (note) |
|---|---|---|---|
| walk | ходьба (walking, level) | 3.5 | 17150-17231 |
| stand | стоять (standing, light) | 1.3 | 07040 |
| hands | работа руками (manual work standing) | 2.3 | [unverified] |
| sit | сидячая работа (sedentary work) | 1.5 | [unverified] |
| carry | переноска 7 (carrying 7 kg, level) | 5.0 | 17020 |
| lift | подъём (loading/lifting) | 6.5 | 11610? |
| fight | драка (martial arts moderate) | 10.3 | 15430 |
| cook | готовка (cooking) | 2.0 | [unverified] |
| sleep | сон | 1.0 | 07030? |
| rest | покой | 1.0 | 07010? |
| dig | подъём легко (light lifting, nearest row) | 5.0 | [unverified] |
| garden | работа руками (nearest row) | 2.3 | [unverified] |

```
plan_met = None if no step has a resolvable MET (body decides: rest metabolism)
         = Σ(MET_i * t_i) / Σ t_i   over steps with MET   (t_i = step_seconds)
         = mean(MET_i)              if Σ t_i == 0
```
Example: bring = grasp(1.0 s, 1.3) + carry(1.0 s, 5.0) + release(0.3 s, 1.3) -> 2.3 s, MET = 6.69/2.3 = 2.9087.
cook = heat x work 5 -> 300 s, MET 2.0.

The world records `met[actor] = {met, seconds, at_s}`; `met_now(actor)` returns met while
`now_s <= at_s + max(seconds, 60)` else None. World time charge = ceil(seconds/60) minutes in minute-stepped scenes.

### 3.7 Roll

If ruling.skill is Some: the world asks the skill/physics subsystem for a check:
`check(sheet, skill, rng, key = subkey("acts","core", actor, skill, n), difficulty)` -> degree. `n` = per-world roll
counter `store.n += 1` (Python fallback n=1 without a world). No sheet -> refusal/fumble. Families use
`subkey("acts", "<family>", actor, skill, n)` and may shift difficulty by integer steps (`CheckSpec.harder(shift)`,
clamped to the ladder; +1 = harder) with modifier 0. No skill -> degree treated as 3 (full success, no roll).

### 3.8 Affordances (props) and transformation rules

Props of a thing = union of props_of(key) over keys: `kind:<item kind or misc>`, `word:<name>`, `word:<last word of name>`
(if multiword), `state:<state>` (if state not "whole"), plus extras. Place props = union over `place:<kind>`,
`medium:<medium>`, `tag:<t>` for tags, `env:<flag>` for env flags. Multiple table rows with the same key union their
props; offers concatenate preserving first-seen order.
[NEW] A broken thing is no working tool (DECISIONS 40): in the state `broken` its kind and words no longer give any prop
that a `tool:` need of the loaded catalogue asks for (core: sharp, container, writing, sharpener), so a broken knife does
not cut. Its other props, those of the state row and the extras stay.

Core prop table: `data/core/props_core.tsv` (+ family `props.tsv`). Language-neutral rows to embed:
```
kind:weapon grabbable,hard            kind:armor wearable,grabbable,hard      kind:shield grabbable,hard,breakable
kind:light grabbable,flammable        kind:rope grabbable,attachable,cuttable,flammable,deformable
kind:float grabbable                  kind:clothing grabbable,wearable,cuttable,flammable,washable
kind:text grabbable,text,flammable,breakable,cuttable        kind:tool grabbable,hard
kind:food grabbable,edible,cuttable,cookable                 kind:container grabbable,container,openable
kind:money grabbable                  kind:misc grabbable
state:lit|burning burning,heat_source,fire_starter   state:wet wet   state:broken broken,breakable
state:cut cut,edible_if_food   state:cooked cooked   state:worn worn
person:* alive,reachable_person   beast:* alive   species:tame tame
place:room|hall|shop|cafe|station|clinic|work floor,room   place:stairs floor   place:yard ground,open,floor
place:street|market open,floor   place:pier water_near,open,floor   place:field ground,open   place:water water,open
medium:water water   medium:underground ground,dark_place
env:rain water,wet_air   env:heat_sources fire   env:fire fire   env:snow water,ground_snow
env:shallow_water water  env:mud ground,water
```
The ~110 `word:<noun>` rows (knife -> sharp,grabbable,hard; bread -> grabbable,edible,cuttable,cookable; ...) are
noun-lexicon data. In Rust they belong on **item archetypes** (s-items subsystem): each archetype carries its prop set
directly; load them from `assets/acts/props.ron` generated once from the TSV (English keys). Props vocabulary seen:
grabbable, hard, wearable, breakable, flammable, attachable, cuttable, deformable, washable, text, edible, cookable,
container, openable, burning, heat_source, fire_starter, wet, broken, cut, edible_if_food, cooked, worn, sharp,
heavy_tool, sewing, material, part, writable, sharpener, hammer, digging_tool, heatable, liquid, drinkable, substance,
mixable, cleaner, raw, seed, ripe, writing, key, mechanism, lockable, dressing, part_body, hand, leg, sharp_bite, alive,
reachable_person, tame, floor, room, ground, open, water_near, water, dark_place, wet_air, ground_snow, fire.
Design reference: BEHAVIOR-1K object properties (cookable, sliceable, flammable, heatSource...) and VirtualHome
(GRABBABLE, CAN_OPEN, CONTAINERS).

Transformation rules (embed; `data/core/rules.tsv`, modeled on BEHAVIOR-1K transition rules). `rule_for(prim, props,
state)`: **first** row with row.prim == prim, (need == "*" or need ∈ props), (from == "*" or from == state) -> {to, made}:
```
prim             need        from to         made
cut              cuttable    *    cut
break            breakable   *    broken
heat             cookable    *    cooked
heat             *           *    hot
cool             *           *    cool
ignite           flammable   *    burning
extinguish       burning     *    out
wet              *           *    wet
dry              wet         *    dry
remove_substance sharp       *    sharpened
remove_substance *           *    clean
open             openable    *    open
close            openable    *    closed
deform           deformable  *    shaped
mix              mixable     *               mixture
assemble         part        *               thing
dismantle        assembled   *    apart
harvest          ripe        *    picked     produce
pour             liquid      *    poured
attach           attachable  *    attached
detach           attached    *    detached
apply_substance  *           *    coated
wear             wearable    *    worn
doff             worn        *    off
treat            alive       *    treated
control_creature tame        *    led
groom            *           *    groomed
```
Note: in Python the rule table is consulted ONLY for primitives that have a `state:` effect, so rows for mix/assemble/
harvest never fire through rules (they produce via `made:` effect instead) — PY-BUG-2.

### 3.9 Outcome (degree -> effects, feel)

```
d = 3 if no roll else degree
if d >= 1:  effects = concat over steps k of step_effects(step, k)
if d == -1: effects = []                          // time spent, world unchanged
else (d <= -2): look only at the LAST step:
    if d <= -3 and last.prim.risk is Some:
        [Wound{kind: WOUND[risk], site: Hand if last.group in {Matter, Thing} else Body,
               severity: Minor if d == -3 else Moderate}]   who=actor, by=actor, key="acts:<n>"
        // [NEW] DECISIONS 39: risk cut or burn, last.prim.group == Matter and P (the patient) is a Person or Beast other
        // than the actor and facts.entities[P] is in reach or held: who=P, by=actor, site: Body. The tool or the heat
        // slips into the body worked on.
    elif last has patient P, facts.entities[P].kind in {Thing, Substance}, and last.prim has any state: effect:
        [State{who=P, to: "spoiled"}]
    else []
WOUND = {cut: cut, burn: burn, strain: strain, hurt: bruise, fall: bruise, choke: choke}; unknown -> bruise
        (risk "spill" -> bruise in Python; [NEW] map spill -> no wound, a Stain trace instead)

step_effects(step, k):
    for spec in prim.effects:
        State(R, _) where step.roles[R] = E:
            rule = rule_for(prim, E.props, E.state or "")
            if rule.to:   State{who=E, key=E, to: rule.to, from: E.state or ""}
            if rule.made: Made{who=actor, key="acts:<n>:<k>", kind: rule.made, from: [E]}
        Made(kind): Made{who=actor, key="acts:<n>:<k>", kind, from: sorted(values of roles material, patient)}
        Trace(kind): Trace{who=place or actor, key=place or "", kind, by: actor}
        other specs: (ignored by Python — PY-BUG-1)
    if prim.trace: Trace{who=place or actor, key=place or "", kind: prim.trace, by: actor}
    // e.g. dig: trace:hole (effect) + dug (column) -> two traces

feel = FEEL_OF[d]: 3,2 -> Done; 1 -> DoneSlow; -1 -> Partial; -2 -> Spoiled; -3,-4 -> Hurt
if d == -2 and no State effect: feel = Partial
if d <= -3 and no Wound effect with who=actor: feel = Spoiled if effects non-empty else Partial
        // [NEW] DECISIONS 39: a wound of the patient is Spoiled, not Hurt
done = d >= 1
```
Reference (cut of a cuttable thing b, place pl, n=7): d∈{None,3}: [State b cut from "", Trace pl shavings], Done;
d=1: same, DoneSlow; d=-1: [], Partial; d=-2: [State b spoiled], Spoiled; d=-3: [Wound cut hand minor key acts:7], Hurt;
d=-4: [Wound cut hand moderate], Hurt. dig d=-3: [Wound strain hand minor].

World application (Python link_acts._commit / life_acts._handle): Trace effects with a place -> trace store
(`add` with env {indoors}); Made -> `made` list {by, key, kind, at: place}; everything -> log entry
{actor, class, degree, seconds, effects (non-trace/made)}; plus a Time effect (seconds rounded to 3 decimals) charged
to the agent's clock. Wound mapping to the body schema (life_acts._as_wound): kind cut->cut, burn->burn, bruise->blunt,
strain->blunt, (pierce, crush, frost, stab->pierce also accepted); choke -> NOT a wound (dropped); site hand->right_arm,
arm->right_arm, leg/foot->right_leg, body/back->chest, head->head, belly->abdomen, unknown->chest; severity words
minor/light=1, moderate=2, serious=3, severe=4, critical=5 (ints clamped 0..5); bleed rate from injury subsystem.

### 3.10 Processes (long actions)

```
start(id, actor, plan, need_s, place, deferred_effects, family, data) -> Process{done_s:0, state:Going, started_at_s:now}
advance(p, seconds, tempo=1): if !Going -> (p, false)
    p.done_s += max(0, seconds) * max(tempo, 0.05)     // tempo floor 0.05 => at most 20x slower
    if p.done_s >= p.need_s: state = Done; return (p, true)
interrupt(p): if !Going -> (p, []); state = Stopped;
    half = if done_s > 0 { for e in effects where e.what == State: copy with delta {state: "half", from: e.from} } else []
left_s(p) = Going ? max(0, need_s - done_s) : 0
procs_of(family?, actor?, going_only=true): sorted by id
```
Rule (docstring): an act longer than one scene step runs as a process: visible to others each step, interruptible,
leaves half-finished things. In Python the core pipeline never starts a process itself — families do (PY-BUG-7, §8).

### 3.11 Traces

```
DAY_S = 86400
BASE_LIFE_S = footprint 6 h, stain 7 d, ash 3 d, shavings 14 d, debris 30 d, dug 60 d, hole 90 d, planted 120 d,
              smell 2 h; unknown kind 1 h          [order of magnitude, unverified]
CHANNEL     = smell -> Smell; all others -> Sight
WASH (rain x0.1) = {footprint, smell, ash, stain};  WIND (x0.3) = {smell, ash, shavings}
life_s(kind, env) = base*4 if env.indoors (rain/wind ignored)  else base * (0.1 if rain&&kind∈WASH) * (0.3 if wind&&kind∈WIND)
add(store, place, kind, by, at_s, env, extra, life=None): new record appended to place list;
     life_s = life if given else life_s(kind, env); extra cannot override kind/by/at_s/life_s. Pure (returns new store).
decay(store, now): keep records with now - at_s < life_s; drop empty places.
present(store, place, now) -> [(kind, channel, fresh)] for 0 <= age < life, fresh = 1 - age/life, insertion order.
alive(store, place, now) -> full records + fresh, same filter.
```
Examples: footprint in rain = 21600*0.1 = 2160 s; smell in rain+wind = 7200*0.1*0.3 = 216 s; unknown kind = 3600 s;
family trace with life 600 at t=0: alive at 300 with fresh 0.5, gone at 700.

### 3.12 Notice (who perceives the act)

```
signature(plan) = per channel the strongest (highest ladder index) sight/sound/smell over all steps.
noticed(sig, seen_level, heard_level) -> Sight | Hearing | None:
    if sig.sight != None and seen ∉ {"", none} and rank_sight(seen) >= rank_sight(sig.sight): Sight
    need = {Quiet: "voice", Noise: "noise", Loud: "noise"}[sig.sound]
    elif need and heard ∉ {"", none} and rank_hear(heard) >= rank_hear(need): Hearing
    else None
perception ladders: sight none<motion<silhouette<figure<face<detail; hearing none<noise<voice<words; smell none<faint<clear
```
(Smell signature computed but not used for noticing in Python — [NEW] add: smell noticed if observer's smell level of the
actor >= sig.smell.) Percept for the observer copies the channel, level and bearing of its existing percept of the
actor, flags {moving}, payload = (class, patient label). Observers only notice actors they already perceive — no new
ranges here. Example: sig {figure, quiet, clear}; seen=motion, heard=voice -> Hearing; seen=motion, heard=noise -> None.

### 3.13 Offer (affordance menu)

```
NEED_CLS = {hunger: {ingest, cook}, thirst: {ingest}, sleep: {sleep, rest}, cold: {heat}}
for e in visible entities:
    base = 3 if held else 1 if reach else 0
    if base == 0 and e.kind ∉ {Person, Beast}: skip
    keys = ["word:<w>" for each label] + ["person:*"/"beast:*" if living] + ["kind:<item_kind>" if any]
    for key, for verb in offers_of(key), take the FIRST sense/class of that verb:
        w = base + Σ_{need n: class ∈ NEED_CLS[n]} 3 * needs[n]
        candidate (-w, verb, label, class, id, kind)
sort candidates ascending (=> weight desc, then verb, then label, deterministic)
emit while not seen (verb,label) and ok(verb, class, id) [ok = judge first step feasible], max limit (default 3)
always append the free row ("act otherwise") in full builds.
```
[NEW] In Rust the offer is keyed by ClassId (not verb lemma): `offers: PropKey -> Vec<ClassId>`, `ok` = full judge of
the plan (not just the first step), and the weight gets a utility hook for NPC AI (§4).

### 3.14 Data sources (offline reference corpora)

Directory `sim/acts/data/sources/` — **build-time only; nothing at runtime reads them** (verified: only
`sim/tools/acts_*.py` and tests). They justify the class taxonomy and measure coverage of human activity.
In Rust: do **not** embed. Keep them as an optional `tools/acts-coverage` crate that reads them and emits a
coverage report; the engine ships only the curated tables (§3.1–3.9).

| file | origin / licence | schema | used for |
|---|---|---|---|
| verbnet.json (611 lines, 609 classes) | VerbNet 3.4 / GL; Kipper-Schuler 2005, Brown et al. 2022; VerbNet licence | {class_id: {frames:[[syntax, example, [preds]]], members:[[lemma, wn_keys, propbank, framenet, group]], parent, preds:[...], roles:{Role: restrictions}, sem:"3.4"|"gl"}} | vn refs in classes; predicate->primitive map |
| vn_pred_prims.tsv (190 rows) | hand-written | pred, kind ∈ {event 68, mind 14, state 56, time 12, abstract 35, world 1}, prims (comma), note | proof every VerbNet predicate decomposes into the 65 primitives (event preds must map to ≥1 prim) |
| wordnet_verbs.tsv (13,821 synsets) | Open English WordNet 2025 (CC BY 4.0 + WordNet 3.0 licence) | synset, ili, lexfile, lemmas(;), hypernyms(;), vn(;), def | verb hierarchy, links to VerbNet |
| framenet.json (1,221 frames, 5,208 verb LUs) | FrameNet 1.7, ICSI (CC BY 3.0) | {Frame: {core:[FE], def, id, nouns, other:[FE], rel:{inherits,uses,...}, verbs:[...]}} | frame/role cross-check |
| atus.tsv (448 codes) | ATUS Activity Lexicon 2025, US BLS (public domain) | code(6 digits), major, tier2, title, note, examples (' \| ') | coverage of everyday human activity; [NEW] seed for NPC daily schedules |
| compendium.tsv (1,111 activities) | 2024 Adult Compendium (Herrmann et al. 2024) — do not change MET values | code(5 digits), met, heading, activity | MET values for energy cost |
| b1k_props.json / b1k_rules.json | BEHAVIOR-1K (MIT) | props: {synset: [prop]}, params: {prop: {synset: {param}}}; rules: {rule_set: [rule]} (14 sets, 2,904 rules) | design reference for props & transitions. Numbers are OmniGibson simulator settings, not physics |
| atomic.json (1,223 verb lemmas) | ATOMIC 2020 (Hwang et al. 2021, CC BY 4.0) | events: {lemma: {heads, xNeed/xIntent/xEffect/xReact/oEffect/oReact/HinderedBy: [[tail, freq]]}}, object_use | commonsense pre/post-conditions reference; [NEW] candidate seed for NPC motive chains |
| coverage.json | generated by acts_coverage.py | {atus,compendium,dwa,verbnet:{items,levels,total}, engine_classes:656, primitives:{total,unknown_in_plans,unused}, refs} | report: ATUS levels class 49 / vn_class 253 / prims 103 / gap 43; Compendium vn_class 760 / prims 213 / gap 138; O*NET DWA 2087 all class+prims |
| manifest.json | builder metadata | inputs {name: {fetched, files:[{bytes, file, sha256, url}], license, terms}}, stats | provenance; test: no GPL/NC/SA licences, sha256 64 hex |

Licences: `sim/acts/data/LICENSES` must be copied verbatim with any redistributed derived file (VerbNet, OEWN, FrameNet,
ATUS, Compendium, BEHAVIOR-1K, ATOMIC 2020, O*NET). Excluded on licence grounds: PropBank, ConceptNet, FrameBank,
RuWordNet, YARN.

---

## 4. Public API (Rust)

```rust
pub struct ActsCatalog { /* prims, classes, rules, props, met table, offers — immutable, loaded once */ }
impl ActsCatalog {
    pub fn load(core: &CoreData, families: &[FamilyData]) -> Result<Self, CatalogError>;   // all §3.1/3.2 validations
    pub fn prim(&self, p: Prim) -> &PrimDef;
    pub fn class(&self, c: ClassId) -> Option<&ClassDef>;
    pub fn classes(&self) -> impl Iterator<Item=&ClassDef>;                 // the closed menu for controllers
    pub fn available_prims(&self, abil: &SpeciesAbilities) -> Vec<Prim>;
    pub fn thing_props(&self, archetype: ArchetypeId, state: Option<StateKey>, extra: &[PropKey]) -> PropSet;
    pub fn place_props(&self, kind: Option<PlaceKind>, medium: Option<Medium>, tags: &[Sym], env: &[EnvFlag]) -> PropSet;
    pub fn rule_for(&self, p: Prim, props: &PropSet, state: Option<StateKey>) -> Option<Transform>;
}

// --- pure pipeline -----------------------------------------------------------------------------------------
pub fn decompose(cat: &ActsCatalog, frame: &Frame) -> Result<Plan, Refuse /*Unclear*/>;
pub fn judge(cat: &ActsCatalog, plan: &Plan, facts: &ActorFacts) -> Ruling;
pub fn plan_seconds(cat: &ActsCatalog, plan: &Plan, body: &BodyFacts) -> f64;
pub fn plan_met(cat: &ActsCatalog, plan: &Plan, body: &BodyFacts, met: &dyn MetTable) -> Option<f64>;
pub fn outcome(cat: &ActsCatalog, actor: AgentId, plan: &Plan, degree: Option<Degree>, facts: &ActorFacts,
               seconds: f64, place: Option<PlaceId>, n: u64) -> ActResult;
pub fn signature(cat: &ActsCatalog, plan: &Plan) -> Signature;
pub fn noticed(sig: &Signature, seen: SightLevel, heard: HearLevel, smelt: SmellLevel) -> Option<Channel>;
pub fn offer(cat: &ActsCatalog, facts: &ActorFacts, limit: usize, utility: &dyn OfferUtility) -> Vec<OfferRow>;

// --- stateful world service (the world owns ActsStore) ------------------------------------------------------
pub struct ActsSystem;
impl ActsSystem {
    /// Full attempt: decompose -> judge -> cost -> roll (via SkillPort) -> outcome -> commit -> notice queue.
    /// Long plans (seconds > scene step, or class marked durative) become a Process instead of committing at once.
    pub fn attempt(&mut self, w: &mut WorldCtx, actor: AgentId, frame: Frame) -> AttemptReport;
    pub fn price(&self, w: &WorldCtx, actor: AgentId, frame: &Frame) -> Option<f64>;   // expected seconds, no roll
    pub fn advance_processes(&mut self, w: &mut WorldCtx, dt_s: f64);                  // tick
    pub fn interrupt(&mut self, w: &mut WorldCtx, pid: ProcessId) -> Vec<Effect>;
    pub fn traces_at(&self, place: PlaceId, now_s: f64, family: Option<FamilyId>) -> Vec<(TraceRec, f64 /*fresh*/)>;
    pub fn leave_trace(&mut self, place: PlaceId, kind: TraceKind, by: AgentId, at_s: f64, env: TraceEnv,
                       family: FamilyId, life_s: Option<f64>, extra: FamilyPayload);
    pub fn decay_traces(&mut self, now_s: f64);
    pub fn met_now(&self, actor: AgentId, now_s: f64) -> Option<f64>;
}

pub struct AttemptReport {
    pub observation: ActObservation,   // what the actor's controller is told: feel key, done flag, refusal key + role,
                                       // qualitative duration bucket — no numbers [NEW typed split]
    pub ledger: ActLogEntry,           // full numbers for the event log
}
```

Events emitted to the world event bus / ledger:
- `ActAttempted{actor, class, plan_hash, ruling, degree, seconds, met}`
- `ActRefused{actor, class, reason, role, attempt}` (attempt=true still charges the time of the started step [NEW])
- `EntityStateChanged{entity, from, to, by}`; `ThingMade{key, kind, from:[ids], by, at}`; `TraceLeft{place, kind, by, life_s}`
- `WoundInflicted{actor, victim, kind, site, severity}` -> body subsystem (`actor` did the act, `victim` is the wounded body [NEW], DECISIONS.md 39)
- `OffenceCommitted{kind, actor, victim, witnesses}` -> society/law subsystem
- `ActNoticed{observer, actor, channel, level, bearing}` -> perception/mind
- `ProcessStarted/Advanced/Finished/Interrupted{pid, actor, family}`
- `EnergySpent{actor, met, seconds}` -> body exertion/needs

Controller API: `classes()` (closed menu), `offer(actor)` (ranked feasible actions), `attempt(actor, Frame)`. NPC
autonomy: the NPC brain picks Frames via the same API (offer + utility). Frame validation for external controllers
(Python `frame_errors`): class must be in the catalog; role names closed; Manner/Amount/Topic must be scalar; every
entity role must reference an id in the actor's **perceived** entity set -> else `Unclear` / `ThingNotSeen`.

---

## 5. Dependencies and cross-cutting needs

- **body** (timing, exertion, injury, needs): reference times (ROUND_S 3.0 s, door MTM-1), tempo/manual factors,
  MET table, wound schema & bleeding, consciousness/sleep/posture/tired/pain, lift capacity.
- **skills/physics check**: degree from d100-style check given skill, difficulty, shift (s-physics/skills spec).
- **perception**: perceived-entity filter (builds `entities`), light level vs LUX_WORK (lux to discern a small object,
  space.items LUX_TO_SEE["small"]), sight/hearing/smell ladders and existing percepts for notice.
- **items/space**: item archetypes (props, mass), held/reach, ownership, states; places (kind, medium, tags, indoors).
- **weather/environment**: rain, wind, indoors for trace lifetime; env flags for place props (fire, mud, snow...).
- **society/law**: OFFENCES, qualify, consequences with witnesses.
- **species/life**: species abilities card (hands, grip, fine, speech, swim, dig, mouth).
- **acts families** (s12+): extra classes/props/rules/coverage rows; own handlers; share the trace and process stores.
- **RNG**: counter-based deterministic RNG; stream key = hash("acts", family|"core", actor, skill, n) where n is the
  world-persistent roll counter. No other randomness in the core (Python's fumble-text variant pick is prose; drop).
- **Time base**: world seconds since a fixed epoch (Python `now_s = (minute - epoch_min)*60 + scene fraction`,
  epoch avoids f64 precision loss at ~4e17 s). Rust: `SimTime(i64 ms since epoch)` or f64 seconds since epoch.
- **IDs**: stable EntityId/AgentId/PlaceId/ProcessId; Made keys `acts:<n>:<k>` -> [NEW] real ThingIds allocated by the
  items subsystem.
- **Ledger**: every attempt appends an ActLogEntry; the store is part of the save game (serde).

---

## 6. Invariants and test cases to port

Catalog invariants:
1. Primitive table set == enum set (65), no duplicates; base_s > 0; only open/close have timing-derived base.
2. Every role referenced by reach/held/lift/prop/tool needs is in the primitive's roles.
3. Every class plan parses into known primitives (with frame {patient:x, instrument:y, destination:z} and with {}).
4. Rule prims exist. Class ids unique across families. Every refusal reason has a feeling key.
5. `thing_props(tool, "knife")` contains sharp; `rule_for(cut, props(food, "bread")).to == "cut"`.
6. Every VerbNet predicate used appears in vn_pred_prims; event predicates have ≥1 primitive; listed prims ⊆ 65.

Cost:
7. For every prim, step(work 1.5) with tempo 2: seconds = base*1.5/2; with manual 3: x3 only for open/close.
8. grasp ignores manual 5.0. manual ∈ {None, "x", 0, -1, inf, NaN} => treated as 1.
9. bring plan: 2.3 s, MET 2.9087 (§3.6); cook: 300 s, MET 2.0.

Judge (facts: human, free_hands 2; i1 bread {grabbable,cuttable,edible} reach; i2 knife {grabbable,sharp} held;
i3 branch {grabbable,breakable} reach; lux ok):
10. cut(patient=i1, instrument=i2) -> ok, skill craft, difficulty easy.
11. break(patient = unknown id / unbound name) -> ThingNotSeen.
12. break(i3) with species {hands 0, grip 0} -> SpeciesCannot.
13. difficulty: cut base easy + dark + cold hands + tired 3 -> VeryHard.
14. cut(patient=b) with no instrument named, knife held -> ok and bind {instrument: knife}.

Outcome: table in §3.9 (cut, dig) exactly.

Process: start(need 100) advance 40 -> not finished, left 60, family payload preserved; interrupt after progress ->
state effects become "half"; interrupt with done_s 0 -> no effects.

Traces: add with extra {fam, on} and life 600 at t 0: alive(300).fresh == 0.5, alive(700) empty; extra {kind:"x", at_s:99}
does not override kind "ash", at_s 5.0. life_s examples §3.11.

Notice: §3.12 examples. Social: grasp of an item owned by B (not mine, B not consenting) -> [Stole victim B]; same with
B in consent -> []; strike of a person -> Struck; express without manner Hard -> nothing.

Species: §3.4 reference lists.

Wound mapping: {kind cut, site hand, severity minor} at minute 10 -> body wound {kind cut, part right_arm, severity 1,
since_min 10}; {kind choke, site body} -> None.

---

## 7. Known bugs / failing tests in Python

Test status (run with PYTHONPATH=engine): test_acts_sources, test_core_parse, test_coverage_static,
test_no_numbers_to_character, test_translate_cache pass. test_acts_core_api, test_core_primitives, test_body_lemmas
fail to import in this environment (`networkx` missing via sim.society) — environment issue, but it shows the core
"depends only on contracts" claim is false: core tests import the whole world.

- **PY-BUG-1 (major): declared effects never emitted.** outcome only handles `state:`, `made:`, `trace:`. grasp
  (`hold`), release (`drop`), carry/throw/place (`at`), move_self (`place:actor`), posture, ingest (`need:food`),
  say/gesture (`signal`), perceive (`known`), practice (`skill`), transfer_possession (`owner`), bind (`obligation`),
  search (`found`) produce **no effects** on success. Rust: every EffectSpec maps to a typed Effect (see §8.1).
- **PY-BUG-2: rule rows dead for mix/assemble/harvest.** Rules are only consulted via `state:` effects, so
  harvest never sets patient state "picked" and mix/assemble "made" comes only from the `made:` effect. Rust: consult
  rules for every primitive acting on a patient/material; a primitive's `State`/`Made` specs become defaults.
- **PY-BUG-3: `sharpen` impossible on a knife.** sharpen = deform(patient,instrument) needs prop deformable; knife props
  {sharp, grabbable, hard} -> ThingUnfit. The intended rule is `remove_substance + sharp -> sharpened`. Rust: sharpen =
  remove_substance(patient, instrument) with Tool(instrument, sharpener).
- **PY-BUG-4: named-but-unseen instrument is silently replaced.** `tool` need: if the named id is not in entities the
  judge auto-finds another tool (frame instrument "ghost" -> knife bound). Rust: named-but-unknown -> ThingNotSeen,
  and so is a name left unresolved for the role.
- **PY-BUG-5: mouth grasp always refused.** species gate allows grasp/carry with mouth for handless animals, but the
  `hands:1` need then checks free_hands (0) -> BodyNoHands. Rust: Hands(n) is satisfied by mouth (1 slot) when the
  species gate admitted the prim via MOUTH_OK. Also delegate plans skip the species gate despite the docstring.
- **PY-BUG-6: body_contact always "insulted".** Any non-consensual touch of a person qualifies as insult regardless of
  manner (asymmetric with expel/express). Rust: BodyContact is an offence only with manner Hard/Insult, or when the
  contact class is flagged intimate/assault by a family. [design decision, mark as configurable]
- **PY-BUG-7: no automatic processes.** Docstring: "act longer than a scene step runs as a process". Core never starts
  one (cook = 300 s committed instantly). Rust: `attempt` starts a Process when seconds > step length.
- **PY-BUG-8: degree -4 semantics clash.** Contract says -4 = "impossible"; outcome treats it as moderate injury; the
  elements family treats it as refusal. Rust: `Degree::Fumble` (-4) = major mishap; impossibility is a Ruling, never a degree.
- **PY-BUG-9: DoneSlow costs no extra time.** Degree 1 ("done with difficulty") has the same seconds as 3. Rust [NEW]:
  seconds x 1.5 at degree 1 (bounded, tunable).
- **PY-BUG-10: `thing.none` vs `thing.not_seen` hinges on a global unbound flag**, special-cased for `wait`. Rust: decide
  per role (did the controller name something for this role?).
- **PY-BUG-11: `attempt` flag unused.** Refusals with attempt=true (weak, hurt hands) charge no time and no fatigue.
  Rust: charge the time of the steps up to the refusal and the failed step's base time.
- **PY-BUG-12: offer target_kind mapping** `"none" if kind in (person, beast) else "none"` — both branches identical;
  offer uses only the first step's judge (rank promised full plan feasibility).
- **PY-BUG-13: smell signature unused** in notice; `decay` keeps future-dated traces while `present` hides them.
- Posture compared against the Russian string "в воде" — Rust: enum Posture::InWater.
- Risk "spill" (pour) maps to bruise wound via default — should be a stain/wet trace, not a wound.

---

## 8. Improvements for the Rust design

### 8.1 Typed effects end to end
Replace stringly `(who, what, key, delta)` with:
```rust
pub enum Effect {
    StateChange { entity: EntityId, from: StateKey, to: StateKey },
    Made { new: ThingSpec /* archetype + inputs consumed */, by: AgentId, at: Option<PlaceId> },
    Trace { place: PlaceId, kind: TraceKind, by: AgentId },
    Wound { agent: AgentId /* the wounded body */, by: AgentId /* whose act did it, §3.9 */, kind: WoundKind, site: BodySite, severity: u8 },
    Hold { agent: AgentId, entity: EntityId }, Drop { agent: AgentId, entity: EntityId, at: Option<EntityId> },  // [NEW wiring]
    MoveEntity { entity: EntityId, to: Location }, MoveSelf { agent: AgentId, to: Location }, SetPosture{..},
    NeedDelta { agent: AgentId, need: NeedKey, amount: f32 }, Signal { from: AgentId, kind: SignalKind, to: Option<AgentId> },
    Learn { agent: AgentId, about: KnowledgeRef }, Practice { agent: AgentId, skill: SkillId, seconds: f64 },
    OwnerChange { entity: EntityId, to: AgentId }, Obligation { from: AgentId, to: AgentId, topic: TopicRef },
    Found { agent: AgentId, entity: EntityId }, Wait { seconds: f64 }, ProcessControl { .. },
}
```
Each subsystem subscribes to its effect variants; the acts core stays pure.

### 8.2 Families as trait objects, no "legacy delegates"
```rust
pub trait ActFamily: Send + Sync {
    fn id(&self) -> FamilyId;
    fn classes(&self) -> &[ClassDef];                       // merged into the catalog (duplicate = error)
    fn props(&self) -> &[PropRow]; fn rules(&self) -> &[RuleRow];
    fn judge_extra(&self, plan: &Plan, facts: &ActorFacts) -> Option<Ruling> { None }   // extra checks after core judge
    fn cost_extra(&self, plan: &Plan, facts: &ActorFacts, base_s: f64) -> f64 { base_s }
    fn outcome_extra(&self, plan: &Plan, degree: Degree, facts: &ActorFacts, actor: ActorId, n: u64, out: &mut Vec<Effect>) {}  // n = act number
    fn difficulty_shift(&self, plan: &Plan, facts: &ActorFacts) -> i8 { 0 }
}
```
The Python delegate path (`legacy.tsv`: e.g. lemma "sit" -> world verb, "strike person" -> fight move) becomes: the
class is owned by the posture/motion/fight family whose handler implements the hooks.

### 8.3 Language-agnostic intents
Remove the Russian parser from the engine. The engine API takes `Frame`s. [NEW] optional crate `acts-nl` (outside the
engine) may map text to frames for a human player; it must not influence outcomes. Entity labels are stable symbols.

### 8.4 Hands as slots
[NEW] `BodyFacts.slots`: at most one slot each for the left hand, the right hand and the mouth. `free_hands` stays as the
count of the free hand slots; when `slots` is None they are derived from it and `mouth_free`.
```rust
pub struct GraspSlot { pub kind: SlotKind, pub state: SlotUse }
pub enum SlotKind { LeftHand, RightHand, Mouth }
pub enum SlotUse { Free, Holds(EntityId), Busy /* held thing not in the facts */, Lost /* the limb does not work */ }
```
- A slot is usable when it is Free or Holds a thing the step itself acts on. Hands(n) needs n usable hand slots; for a
  species without hands a MOUTH_OK prim with Hands(1) uses the Mouth slot. Fixes PY-BUG-5 and supports two-handed carry
  vs. holding a torch.
- The world fills the hands in item id order, the right hand first. A thing takes as many hands as its grips (s09 3.18), at
  least one, so a two-handed thing is in both hand slots.
- A hand whose arm cannot work (a tourniquet on it, or the limb lost, s06 3.12 and 3.13) is Lost and holds nothing.
- A mishap to the actor's own hand (§3.9) wounds the working arm: that of a hand that holds something, else of a hand that
  is not Lost (right first in each case), else the right arm.

### 8.5 Tool quality & improvisation [NEW]
Implement the docstring's promise: an auto-found tool whose prop match is secondary (e.g. a stone used as a hammer:
props {hard} for want {hammer|hard}) adds +1 difficulty; tools with prop listed first add 0; own (`mine`) tools -1 for
craft skill (min Routine). Preference order in find_tool: exact first-listed prop > other props; held > reach; then id.

### 8.6 Durative acts and interruption [NEW]
`ClassDef.durative: bool` or automatic when plan_seconds > scene step. Process advance uses current `tempo` each tick;
completion applies deferred effects; interruption emits half states; observers notice every tick (signature of the
current step). Mid-process refusal re-check each tick (e.g. fire went out -> `PlaceNoFire` -> interrupt).

### 8.7 Deterministic ordering
All maps BTreeMap; entity iteration sorted by id; candidates sorted by (−weight, class, label, id). RNG only through
the skill check stream key. No HashMap iteration in outputs.

### 8.8 NPC utility hook [NEW]
`OfferUtility::score(class, target, facts) -> f32` extending Python's weight (held 3 / reach 1 / persons 0 plus
3 x need level for need-serving classes). Default implementation reproduces Python exactly; NPC brains (s-mind) supply
richer scoring (goals, schedule from ATUS-coded activities, social norms).

### 8.9 Activity coverage as data, not runtime [NEW]
Keep ATUS codes on ClassDef (`atus: Vec<u32>`) so schedules/time-use statistics can be generated from simulated
logs (time spent per ATUS major category) — a cheap validation of society realism against BLS time-use data.

### 8.10 Energy model
Replace "MET key per primitive" with MET per primitive plus modifiers: carry uses carried mass (body exertion has
`нести` by kg: ≤11 kg 5.0, ≤22 kg 7.0 rucksack, else 8.0 uphill-22 row) and walking uses speed interpolation — wire
those already-existing body functions instead of the flat "carry 7 kg" row.

---

## Dropped (not specified as engine behaviour)

- `parse.py`, `morph.py`, `lexicon.py`, `data/core/ru_core.tsv` (280 Russian lemmas), `ru_morph.tsv`, roles.tsv
  "cases" column — Russian natural-language turn parser; the engine takes Frames via API. (The roles.tsv "kinds" column
  is kept as role->entity-kind constraints.)
- `translate.py` — LLM FrameTranslator port + cache; LLM-only. Its closed-vocabulary validation (`frame_errors`) is kept
  as API frame validation (§4).
- `feel.py`, `data/core/feel.tsv` — Russian feeling texts; replaced by `Feel`/`Refuse` enum keys in observations.
  The fumble.* text variants (picked by RNG) are prose; dropped.
- `decompose.legacy_rows` / `data/core/legacy.tsv` delegate machinery — exists only to route to old Python handlers;
  replaced by family ownership of classes (§8.2).
- `offer.free_row` ("act otherwise: in your own words") — LLM prompt menu row; the API accepts any Frame instead.
- test_no_numbers_to_character / feel.clean (strip digits and Latin from texts) — prose hygiene; replaced by the typed
  Observation/Ledger split.
- golden/full build switches (`act_setup.GOLDEN/FULL`), `available` delegate targets — build bureaucracy.
- `data/sources/*` at runtime — reference corpora; kept only for an offline coverage tool (§3.14).
