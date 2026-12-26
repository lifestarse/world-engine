# P6 — Checks: d100 resolution, capacities, contests, combat, saves, persuasion, and the sim-to-physics bridge

Source (read-only): `books/ryu-an/engine/physics/checks/*`, `physics/integration_check/*`, `sim/physics_link/*`.
Status of the Python: all 111 tests in `physics/checks` (test_checks + test_regress) and all 38 tests in
`sim/physics_link/tests` pass (run 2026-12-19 with `python3 -B -m unittest`). No failing tests. Section 7 lists the
latent bugs found by reading the code.

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

This subsystem is the engine's **outcome resolver for one agent doing one thing against the world or another agent**.
It has no classes, levels, XP or hit points. An actor is **a body in physical units plus a memory of skills/knowledge**.
Everything a check needs comes from those two plus circumstances:

* **Capacities**: the current ability of the body relative to a healthy adult (1.0), derived from age tables, fitness,
  wounds by body part, haemorrhagic shock, conditions.
* **d100 roll-under resolution** with six degrees (critical, great, success, failure, bad failure, fumble) plus
  "impossible" (no dice rolled), advantage/disadvantage as extra dice (best or worst of up to three).
* **Target computation**: skill level from memory times a body capacity factor, plus difficulty, tool, environment
  (light, footing), conditions, situational modifier, with a rule that a weak body cannot use favourable circumstances.
* **Physical gates**: hard minimum capacities per skill (a baby who "knows" surgery cannot perform it), missing tool,
  missing senses, dead/unconscious/collapsed.
* **Opposed checks** (higher degree, then margin; ties keep the status quo).
* **Contests**: stealth vs attention (with physical perception: visual angle, inverse-square sound, light), lie vs
  insight, force vs force (physics-decided at force ratio >= 8:1).
* **Combat physics**: hit and damage are separate; hit location by body-surface share; kinetic energy, armour layers
  by damage kind, blunt transfer through rigid armour, severity grades 0..5, vessel hits, bleeding with exponential
  clotting, striker's-hand injury, initiative by reaction time, per-round action economy, standing up.
* **Saving throws** with physical models: poison (probit LD50), disease (virulence x vitality), cold (closed-form body
  cooling with a finite shivering reserve), shock (ATLS class), fear (composure skill).
* **Persuasion** with an attitude ledger: refusal stands until new grounds; grounds have kind and weight; repeated
  attempts get harder; pressure costs attitude.
* **Sky light** (from `sim/physics_link/sky_light.py`): ground illuminance in lux from sun/moons/stars/cloud, which
  feeds the light modifier of checks and the engine-wide "is it day" predicate.
* **Keyed deterministic dice**: a roll depends only on (seed, scope, key, sides) — order-independent, replayable.

Out of scope (owned by other subsystems, only consumed here): weather fields, sun/moon ephemerides (clock_tides),
cataclysm hazard fields, the body's full physiology (sim/body), action catalog and laws (sim/acts, sim/contracts).

---------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust-like sketches)

All floats are f64. All "percent" quantities are integers on the d100 scale unless stated.

### 2.1 Dice

```rust
/// Immutable. Derived secret = SHA-256(canonical_json(["dice-v2", seed_type_name, seed, scope])).
/// seed_type_name is "int" or "str" (Python type name) — int 7 and str "7" give different dice.
pub struct DiceSource { secret: [u8; 32], seed: Seed, scope: String }
pub enum Seed { Int(i64), Str(String) }      // sim bridge only ever uses Int

/// A roll key: canonical JSON array of parts (see 3.1). Never a free-form joined string.
pub struct RollKey(String);
pub enum KeyPart { Str(String), Int(i64), Key(RollKey) /* nested key is embedded as a JSON *string* */ }
```

### 2.2 Body (reference values are age-interpolated; see 3.3)

```rust
pub struct Body {
    pub age_years: f64,        // 0..=120
    pub height_m: f64,
    pub mass_kg: f64,
    pub grip_kg: f64,          // hand-grip strength, kgf
    pub sprint_m_s: f64,
    pub reaction_ms: f64,      // simple visual reaction time
    pub fine_motor: f64,       // 0..1
    pub agility: f64,          // 0..1
    pub endurance: f64,        // 0..1 (fitness-scaled, may exceed 1 up to 1.4)
    pub speech: f64,           // 0..1
    pub cognition: f64,        // 0..1
    pub vision: f64,           // 0..1 (acuity; min resolvable angle = 1/vision arcmin)
    pub hearing_db: f64,       // hearing threshold, dB HL (0 = normal, 100 = deaf)
    pub immunity: BTreeSet<DiseaseId>,
}
```

### 2.3 Actor sheet

```rust
pub struct Actor {
    pub id: ActorId,                         // non-empty
    pub body: Body,
    pub memory: Memory,                      // survives a body swap (with_body)
    pub wounds: Vec<Wound>,                  // belong to the body
    pub conditions: BTreeMap<Condition, CondState>,
    pub blood_lost_l: f64,                   // 0..=blood_volume_l(body)
}
pub struct Memory {
    pub skills: BTreeMap<Skill, u8>,         // 0..=100
    pub knowledge: BTreeMap<TopicId, u8>,    // 0..=100, free topic ids
}
pub enum Condition { Blinded, Prone, Grabbed, Poisoned, Exhausted }
pub struct CondState { pub level: u8 /* 1, or 0..=5 for Exhausted */, pub until_s: Option<f64> }

pub enum BodyPart { Head, Neck, Chest, Abdomen, LeftArm, RightArm, LeftLeg, RightLeg } // this order matters (hit table)
pub enum DamageKind { Blunt, Cut, Pierce }
pub struct Wound {
    pub id: WoundId,          // Python: seal[:12] of the attack; striker wound: seal[:12] + "s"
    pub part: BodyPart,
    pub kind: DamageKind,
    pub severity: u8,         // 1..=5 (0 = no wound, never stored)
    pub bleed_ml_min: f64,    // initial outward bleeding rate
    pub age_s: f64,           // seconds since infliction
}
pub enum VitalStatus { Ok, Wounded, Shock, Unconscious, Dead }
```

### 2.4 Capacities

```rust
pub struct Capacities {   // dimensionless, 1.0 = healthy reference adult
    pub strength: f64, pub speed: f64, pub reaction: f64, pub agility: f64, pub fine: f64,
    pub endurance: f64, pub speech: f64, pub cognition: f64, pub vision: f64, pub hearing: f64,
}
pub enum Attr { Strength, Speed, Reaction, Agility, Fine, Endurance, Speech, Cognition, Vision, Hearing }
```

### 2.5 Skills, difficulties, outcomes

```rust
pub enum SkillKind { Motor, Sense, Mental, Social }
pub struct SkillDef {
    pub kind: SkillKind,
    pub attrs: &'static [(Attr, f64)],      // geometric weights
    pub min: &'static [(Attr, f64)],        // hard gates
    pub best_of: Option<BestOf>,            // only "attention"
    pub needs_tool: bool,
    pub light_dependent: bool,
}
pub struct BestOf { pub weight: f64, pub attrs: &'static [(Attr, f64)] }
pub enum Skill { Melee, Archery, Firearms, Wrestling, Dodge, Parry, Stealth, Athletics, Climbing,
                 Lockpicking, Surgery, Craft, Attention, Insight, Deception, Persuasion, Composure }
pub enum Difficulty { Routine=30, Easy=15, Average=0, Hard=-20, VeryHard=-40, Extreme=-60 } // ordered easy->hard
#[repr(i8)] pub enum Degree { Critical=3, Great=2, Success=1, Failure=-1, BadFailure=-2, Fumble=-3, Impossible=-4 }

pub struct Tool { pub quality: f64 /* clamped -25..25 */, pub for_skills: BTreeSet<Skill> }
pub struct Env {
    pub lux: Option<f64>,
    pub footing: Footing,          // Good=0, Poor=-10, Ice=-25, Cramped=-15 (motor skills only)
    pub situation: f64,            // clamped -30..30
}
pub struct CheckPlan {             // compute_target output
    pub possible: bool,
    pub reasons: Vec<ImpossibleReason>, // Dead, Unconscious, Collapsed, Body(Attr), NoSenses, NoTool
    pub target: u8,                // 1..=99
    pub capacity: f64,             // rounded to 4 dp in Python output
    pub level: u8,
    pub mods: Mods,                // difficulty, tool, environment, conditions, situation
    pub advantage: i32, pub disadvantage: i32,
}
pub struct D100 { pub rolls: Vec<u8>, pub roll: u8, pub net_advantage: i8, pub degree: Degree,
                  pub success: bool, pub margin: i32 /* target - roll; -999 when impossible */ }
pub struct CheckResult { pub actor: ActorId, pub skill: Skill, pub key: RollKey, pub plan: CheckPlan,
                         pub d100: Option<D100> /* None when impossible */ }
```

### 2.6 Combat

```rust
pub enum Power { Body, Stored }          // muscle-driven vs stored energy (bow, gun)
pub struct Weapon {
    pub name: WeaponId, pub skill: Skill, pub kind: DamageKind,
    pub mass_kg: f64, pub speed_m_s: f64, pub contact_cm2: f64, pub powered: Power,
    pub reach_m: Option<f64>,              // melee
    pub range_m: Option<f64>, pub max_range_m: Option<f64>, pub drag_per_m: f64, // missile
    pub quality: f64,                      // default 0; used as tool quality
}
pub struct ArmorLayer { pub name: ArmorId, pub parts: BTreeSet<BodyPart>,
                        pub absorb_j: [f64; 3] /* by DamageKind */, pub rigid: bool }
pub enum Defense { None, Dodge, Parry }
pub struct AttackResult {
    pub id: EventId, pub key: RollKey, pub attacker: ActorId, pub defender: ActorId,
    pub weapon: WeaponId, pub weapon_print: Hash, pub armor: Vec<ArmorLayer>, // frozen at the attack
    pub aim: Option<BodyPart>, pub hit: bool, pub part: Option<BodyPart>,
    pub attack: Option<CheckResult>, pub defense: Option<CheckResult>,
    pub reason: Option<AttackReason>,  // OutOfReach, OutOfRange, CannotParryMissile, CannotSeeMissile, TooFastToReact
    pub impact_speed_m_s: f64, pub target_mass_kg: f64, pub distance_m: f64,
}
pub struct DamageResult { pub attack_id: EventId, pub attacker: ActorId, pub defender: ActorId,
    pub wound: Option<Wound>, pub energy_j: f64, pub net_j: f64, pub absorbed_j: f64,
    pub striker_wound: Option<Wound> }
pub struct Turn { pub actor: ActorId, pub action: u8, pub reaction: u8, pub move_m: f64 }
pub struct InitiativeRow { pub id: ActorId, pub time_ms: f64, pub die: u8, pub can_act: bool }
```

### 2.7 Saves, contests, social

```rust
pub enum SaveKind { Poison, Disease, Cold, Shock, Fear }
pub enum SaveEffect { None, Poisoned, Lethal, Ill, Severe, Chilled, Hypothermia, SevereHypothermia,
                      Holds, Faint, Collapse, Dead, Steady, Shaken, Panic }
pub struct SaveResult { pub kind: SaveKind, pub actor: ActorId, pub key: RollKey, pub target: Option<u8>,
                        pub d100: Option<D100>, pub auto: Option<AutoReason>, pub success: bool,
                        pub degree: Degree, pub effect: SaveEffect, pub extra: SaveExtra }
pub enum AutoReason { NoDose, DoseFarBelow, DoseFarAbove, Immune, Harmless, Warm, FatalCore, Dead, NoLoss }
pub struct ColdState { pub core_c: f64, pub deficit_w: f64, pub reserve: f64 /* 0..1 of shivering energy */ }

pub struct Signal {                        // what an observer could perceive
    pub distance_m: f64,                   // required, >= 0
    pub size_m: f64,                       // 0 = nothing to see
    pub lux: Option<f64>,                  // else env.lux, else 500
    pub source_db: Option<f64>,            // sound level at 1 m
    pub ambient_db: f64,                   // default 30
    pub occluded: bool,
}

pub struct Attitude {                      // listener's stance toward one persuader
    pub value: i8,                         // -100..=100
    pub refusals: BTreeMap<TopicId, Refusal>,
    pub agreed: BTreeMap<TopicId, Agreement>,
}
pub struct Refusal { pub used: BTreeSet<GroundId>, pub attempts: u32, pub best: BTreeMap<GroundKind, f64> }
pub struct Agreement { pub by: Vec<String> /* ground kinds or "goodwill" */, pub coerced: bool, pub cost: f64 }
pub enum GroundKind { Argument=30, Benefit=35, Pressure=25 }
pub struct Ground { pub kind: GroundKind, pub id: GroundId, pub weight: f64 /* quantised to 0.1 */ }
pub struct Ask { pub topic: TopicId, pub cost: f64 /* 0..100, default 50 */ }
pub enum PersuadeOutcome { Agreed, AlreadyAgreed, Refused, RefusedNoNewGrounds, CannotCommunicate }
```

### 2.8 Sim bridge types (from `sim/contracts/actions.py`, how sim reaches physics)

```rust
pub struct CheckSpec {          // what an action asks the resolver to roll
    pub skill: Skill, pub difficulty: Difficulty, pub modifier: i32,
    pub advantage: u32, pub disadvantage: u32, pub tool: Option<Tool>,
    pub versus_skill: Option<Skill>,
}
impl CheckSpec { fn harder(&self, steps: i32) -> Self /* shift along Difficulty order, clamped at the ends */ }
pub enum Role { Actor /* "a" */, Opponent /* "p" */ }
```

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms (exact)

### 3.0 Numeric conventions (important for faithful reimplementation)

* `round(x)` in Python is **round-half-to-even** (`round(2.5)=2, round(3.5)=4, round(54.5)=54`). Every target
  computation uses it. Rust: `x.round_ties_even()`.
* `round(x, n)` for output rounding: decimal half-even on the binary value; only cosmetic except where noted.
* `clamp(x, lo, hi)` must reject NaN/inf (`need_finite`): every public numeric input is validated finite; bool is not a
  number. Rust: newtype `Finite(f64)` or validate at API boundary, return `Err`.
* `int(x)` truncates toward zero (used for advantage counts and attitude after clamp).

### 3.1 Keyed dice (dice.py)

Canonical JSON (`canonical`): `json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",",":"), allow_nan=False)`.
Strings: UTF-8, escape `"` and `\` and control chars (`\n \r \t \b \f`, others `\u00XX`); non-ASCII kept raw. Ints bare.

* `subkey(*parts) = canonical(list(parts))` — unambiguous: `("a/b","c")` and `("a","b/c")` never collide. A nested key is
  a string part, so it is embedded *escaped*. Example:
  `subkey(subkey("check","a","melee","x"),"d",0)` = `["[\"check\",\"a\",\"melee\",\"x\"]","d",0]`.
* Secret: `SHA-256(utf8(canonical(["dice-v2", type_name(seed), seed, scope])))`, `type_name` in {"int","str"}.
  Example material for seed 12345 scope "test": `["dice-v2","int",12345,"test"]`.
* `roll(key, sides=100)` (key non-empty str, sides int >= 2): rejection sampling
  ```
  limit = 2^64 - (2^64 mod sides)
  for counter in 0..:
      msg = utf8("roll|{sides}|{counter}|{key}")
      v = u64::from_be_bytes(SHA-256(secret || msg)[0..8])
      if v < limit: return 1 + v mod sides
  ```
  Same key -> same value, independent of call order.
* Seal (tamper evidence): `HMAC-SHA256(secret, canonical(result without "seal"))`, hex, first 32 chars; `verify`
  recomputes with constant-time compare. Seals depend on Python's float repr in JSON; see 8.1 for the Rust replacement.

**Golden vectors** (computed from the Python, keep as Rust tests):

| source | call | result |
|---|---|---|
| (12345,"test") | roll("u/0".."u/9") | 87, 78, 1, 96, 7, 95, 50, 20, 83, 29 |
| (12345,"test") | roll("u/0".."u/9", 6) | 3, 1, 1, 3, 4, 4, 5, 6, 2, 2 |
| ("12345","test") (str seed) | roll("u/0".."u/4") | 6, 28, 12, 56, 27 |
| (12345,"test") | roll_d100(50, key="z", adv=2) | rolls [91,46,97], roll 46, degree 1, margin 4 |
| (12345,"test") | check(adult30 melee 50, "melee", key "x") | target 55, capacity 0.9976, rolls [78], degree -1, margin -23, seal f30c421366d5c46809a97168ca512513 |
| (12345,"test") | recall(age35, knowledge anatomy=100, "anatomy", "r") | target 95, rolls [43], success |
| (12345,"test") | roll_initiative([p0,p1,p2] adults 30, "round") | p2 151.0 (die 27), p0 355.0 (78), p1 435.0 (98) |

### 3.2 Degree table (degree_of)

```
fn degree_of(roll: 1..=100, target: 1..=99) -> Degree:
    if roll == 100 || (roll == 99 && target < 50): return Fumble (-3)
    if roll == 1 || roll <= target:
        if roll <= max(1, target / 10 /*int div*/): return Critical (3)
        if roll <= max(1, target / 3):              return Great (2)
        return Success (1)
    return if roll >= target + 40 { BadFailure (-2) } else { Failure (-1) }
```
At target 50 the 100 faces split 5 critical, 11 great, 34 success, 39 failure, 10 bad failure, 1 fumble.
For every target t in 1..=99 exactly t faces succeed (roll 1 always succeeds, 100 always fails).

### 3.3 d100 with advantage (roll_d100)

* `net = clamp(adv - dis, -2, 2)`; roll `|net|+1` dice with keys `subkey(key, "d", i)` for i = 0..|net|.
  Die 0 is identical to the plain roll, so extra dice only add to it (advantage never hurts, disadvantage never helps,
  adv 1 + dis 1 gives exactly the plain roll).
* `roll = min(dice)` if net > 0, `max(dice)` if net < 0, else `dice[0]`.
* `margin = target - roll`; `success = degree > 0`.
* `success_probability(t, net) = 1 - (1-p)^n` for net >= 0, `p^n` for net < 0, `p = t/100`, `n = |clamp(net,-2,2)|+1`.
  (50,+1)=.75, (50,-1)=.25, (50,+2)=.875, (50,-2)=.125, (50,+5)=.875.

### 3.4 Body reference tables (body.py) — "population medians, sexes averaged; plausible, not clinical"

Piecewise-linear `interp(table, age)`, flat outside the ends. Embed these tables (small).

| attr | (age, value) nodes |
|---|---|
| height_m | (0,.50)(1,.75)(2,.87)(3,.96)(5,1.10)(7,1.22)(10,1.38)(13,1.56)(16,1.68)(20,1.71)(60,1.70)(90,1.66) |
| mass_kg | (0,3.3)(.5,7.6)(1,9.6)(2,12.2)(3,14.3)(5,18.3)(7,23)(10,32)(13,46)(16,58)(20,65)(50,70)(90,62) |
| grip_kg | (0,.2)(1,1.5)(3,4)(5,7)(7,11)(10,18)(13,27)(16,35)(20,41)(35,42)(50,38)(60,34)(70,29)(80,23)(90,18) |
| sprint_m_s | (0,0)(.7,.15)(1,.5)(2,1.5)(3,2.5)(5,3.8)(7,4.8)(10,5.8)(13,6.6)(16,7.2)(20,7.5)(30,7.3)(50,6)(70,3.8)(90,1.5) |
| reaction_ms | (0,1500)(1,800)(3,620)(5,480)(7,400)(10,330)(13,280)(16,250)(20,240)(30,245)(50,270)(70,320)(90,420) |
| fine_motor | (0,.01)(.5,.06)(1,.15)(2,.25)(3,.35)(5,.55)(7,.7)(10,.85)(14,.97)(20,1)(50,.97)(70,.85)(90,.6) |
| agility | (0,0)(1,.1)(2,.3)(3,.45)(5,.65)(7,.78)(10,.9)(14,1)(30,1)(60,.85)(75,.65)(90,.4) |
| endurance | (0,.05)(1,.15)(3,.3)(5,.45)(8,.65)(12,.85)(16,1)(30,1)(50,.85)(70,.6)(90,.35) |
| speech | (0,0)(1,.05)(2,.3)(3,.55)(5,.85)(7,.95)(10,1)(90,.95) |
| cognition | (0,.02)(1,.1)(3,.3)(5,.45)(7,.6)(10,.75)(14,.9)(20,1)(60,.95)(80,.8)(90,.7) |
| vision | (0,.03)(.5,.25)(1,.4)(3,.8)(6,1)(40,1)(60,.85)(80,.6)(90,.45) |
| hearing_db | (0,30)(1,15)(5,5)(20,0)(50,10)(70,30)(90,50) |
| blood ml/kg | (0,85)(1,80)(5,75)(16,70)(90,65) |
| head % of BSA | (0,19)(1,17)(5,13)(10,11)(15,9)(90,9) |

* Reference adult: `REF_GRIP_KG = 41.0`, `REF_SPRINT = 7.5`, `REF_REACTION_MS = 240.0`; `REF_AGE_Y = 20` (the sprint node
  equal to REF_SPRINT; at that node grip and reaction are also the references). `G = 9.80665`.
* `make_body(age, fitness in [-1,1], immunity, overrides)`: each attribute = `round(interp, 4)`; grip, sprint, endurance
  multiplied by `1 + 0.4*fitness` (then rounded 4). Overrides must name a table attribute and be finite.
  Example age 30: height 1.7075, mass 66.6667, grip 41.6667, sprint 7.3, reaction 245, fine .99, agility 1, endurance 1,
  speech .9875, cognition .9875, vision 1, hearing_db 3.3333.
* `bsa_m2 = sqrt(height_m*100 * mass_kg / 3600)` (Mosteller). 1.70 m / 70 kg -> 1.818.
* `blood_volume_l = mass_kg * interp(blood_ml_kg, age) / 1000` (16 y, 70 kg -> 4.9 L).
* `hit_shares` (rule of nines, child head adjusted): head = interp(head share); neck 1; chest 18; abdomen 18; arms 9 each;
  each leg `(100 - head - 1 - 36 - 18)/2`. Adult: head 9, legs 18. Sums to 100.
* `shock_class(lost_l)` (ATLS haemorrhage class) by share of blood volume: <.05 -> 0, <.15 -> 1, <.30 -> 2, <.40 -> 3, else 4.

### 3.5 Vital status

```
share = blood_lost_l / blood_volume_l(body)
if any wound severity >= 5 on head|neck|chest: Dead
if share >= .50: Dead;  >= .40: Unconscious;  >= .15: Shock
if any wound: Wounded else Ok
can_act = status not in {Dead, Unconscious}
```

### 3.6 Capacities

```
strength = grip_kg / 41;  speed = sprint_m_s / 7.5;  reaction = 240 / reaction_ms
agility, fine(=fine_motor), endurance, speech, cognition, vision copied;  hearing = clamp(1 - hearing_db/100, 0, 1)

WOUND_FACTOR[severity 0..5] = (1.0, .97, .85, .55, .2, 0.0)
part_factor[p] = product of WOUND_FACTOR[w.severity] over wounds on p (default 1)
if any wounds:
    head  = f[head]*f[neck];  trunk = f[chest]*f[abdomen]
    strength *= (f[la]+f[ra])/2 * sqrt(trunk)
    fine     *= max(f[la], f[ra])
    speed    *= min(f[ll], f[rl])
    agility  *= (f[ll]+f[rl])/2
    endurance*= trunk
    cognition, vision, hearing, reaction, speech *= head
SHOCK_FACTOR[class 0..4] = (1.0, .98, .9, .65, .3); if class>0: strength, speed, agility, reaction, endurance, cognition *= it
if Blinded: vision = 0
if Exhausted(level L): strength, speed, endurance *= max(1 - .15*L, 0)
```

### 3.7 Skill table (SKILLS) — embed

| skill | kind | attrs (geometric weights) | min gates | tool | light |
|---|---|---|---|---|---|
| melee | motor | strength .3, agility .35, reaction .35 | strength .08, agility .15 | – | yes |
| archery | motor | strength .35, fine .3, agility .15, vision .2 | strength .3, fine .3 | yes | yes |
| firearms | motor | fine .4, agility .2, reaction .2, vision .2 | strength .12, fine .3 | yes | yes |
| wrestling | motor | strength .5, agility .3, reaction .2 | strength .05 | – | – |
| dodge | motor | agility .5, reaction .5 | agility .15 | – | yes |
| parry | motor | reaction .5, agility .3, strength .2 | strength .08, agility .15 | – | yes |
| stealth | motor | agility .8, cognition .2 | agility .2 | – | – |
| athletics | motor | strength .4, speed .3, endurance .3 | speed .1 | – | – |
| climbing | motor | strength .5, agility .5 | strength .2, agility .2 | – | – |
| lockpicking | motor | fine .8, cognition .2 | fine .5 | yes | yes |
| surgery | motor | fine .6, cognition .3, vision .1 | fine .6, cognition .6 | yes | yes |
| craft | motor | fine .6, strength .2, cognition .2 | fine .3 | – | yes |
| attention | sense | cognition .3; best_of weight .7 over {vision 1.0, hearing .6} | – | – | – |
| insight | mental | cognition .8, hearing .2 | cognition .3 | – | – |
| deception | social | speech .5, cognition .5 | speech .3, cognition .3 | – | – |
| persuasion | social | speech .5, cognition .5 | speech .3, cognition .3 | – | – |
| composure | mental | cognition 1.0 | – | – | – |

`skill_capacity(skill, caps)`:
```
value = 1
for (attr, w) in attrs: if caps[attr] <= 0 return 0; value *= caps[attr]^w
if best_of: v = max(caps[a]*f for (a,f)); if v <= 0 return 0; value *= v^best_of.weight
return min(1.15, value)
```

### 3.8 Conditions

* `add_condition(name, until_s=None, level=1)` (returns new actor):
  * Exhausted: `level_new = int(clamp(cur_level + level, 0, 5))`, `until_s` replaced by the new value; level 0 removes it.
  * Others: level 1; keep the **later** expiry: if current exists and (current.until is None, or new is Some and
    current.until > new) keep current.until.
* `remove_condition`, `expire_conditions(now_s)`: keep those with `until_s is None or until_s > now_s` (expires at equality).
* Check modifiers (`_condition_mods`):

| condition | applies to | modifier | extra disadvantage |
|---|---|---|---|
| blinded | light-dependent skills | -40 | +1 |
| prone | motor: melee, parry, dodge, athletics, climbing | -15 | +1 |
| prone | stealth | +5 | – |
| grabbed | motor except wrestling | -20 | +1 |
| poisoned | all | -15 | – |
| exhausted L | all | -10*L | – |

Exhausted L >= 5 makes every motor skill impossible ("collapsed") and the turn budget zero.

### 3.9 Environment modifier

```
light_modifier(lux) = 0 if lux >= 100; -60 if lux <= 0; else max(-60, 15*log10(lux/100))
    // 10 lx -15, 1 lx -30, full moon .25 lx -39.03, .01 lx -60
env_mod = (light_modifier(env.lux) if skill.light && lux given) + (FOOTING[env.footing] if motor)
env_mod = clamp(env_mod + clamp(env.situation, -30, 30), -70, 30)
```

### 3.10 Target computation (compute_target) — the core formula

```
reasons = []
if vital in {Dead, Unconscious}: reasons += vital
if motor && exhausted_level >= 5: reasons += Collapsed
for (attr, m) in skill.min: if caps[attr] < m: reasons += Body(attr)
if best_of && max(caps[a]*f) <= 0: reasons += NoSenses
usable_tool = tool if tool && skill in tool.for else None
if skill.needs_tool && usable_tool is None: reasons += NoTool
if reasons: return Impossible(reasons)           // no dice are rolled at all

level = memory.skills[skill] (default 0)         // NOT knowledge
cap   = skill_capacity(skill, caps)
mods  = { difficulty: DIFFICULTY[d],
          tool: clamp(usable_tool.quality, -25, 25) or 0,
          environment: env_mod,
          conditions: cond_mod,
          situation: clamp(modifier, -60, 60) }
gain  = sum(positive mods) * min(1, cap)          // a weak body cannot convert good circumstances
loss  = sum(negative mods)                        // penalties apply in full
target = int(clamp(round_half_even((25 + 0.6*level) * cap + gain + loss), 1, 99))
advantage    = adv + cond_adv (always 0 today)
disadvantage = dis + cond_dis
```
Worked examples: adult 30, melee 50 -> cap .9976, target 55. Age 16, climbing 0, hard -> cap .9239, target 3.
Age 4 with melee 100, routine -> cap .3322, target 38. Adult melee 100 at .25 lx on ice -> env -64.03, target 21.

`check(actor, skill, source, key, ...)`: plan; if impossible -> result degree Impossible, rolls [], margin -999, no roll;
else `roll_d100(target, source, subkey("check", actor.id, skill, key), adv, dis)`.

### 3.11 Recall (knowledge from memory)

```
level = knows(actor, topic) = max(skills[topic], knowledge[topic])
recall_factor = clamp(caps.cognition / body.cognition, 0, 1) (1 if body.cognition <= 0) * (.8 if Poisoned)
   // injury/shock/poison limit recall; an immature brain (low body.cognition) does NOT
impossible if level <= 0 || factor < .1 || vital in {Dead, Unconscious}
target = int(clamp(round((25 + .7*level) * factor + DIFFICULTY[d]), 1, 99))
roll key = subkey("recall", actor.id, topic, key)
```
anatomy 100 at age 35 and at age 0.2 -> both 95; with a severity-4 head wound -> < 30.

### 3.12 Opposed

```
wins = (active.degree, active.margin) > (passive.degree, passive.margin)   // lexicographic
if active_must_succeed (default) && !active.success: wins = false
tie -> defender (status quo). Output: winner, loser, active_won, degree_gap = |da - dp|
```

### 3.13 Perception contests (contests.py)

Constants: `MIN_LUX = .0005`, `HEARING_ONLY_MOD = -15`, `MIN_SPEECH = .3`, `MIN_COGNITION = .3`.

* `sound_level_db(L1m, d) = L1m - 20*log10(max(d, .01))` (free-field point source, -6.02 dB per doubling).
* `visual_angle_arcmin(size, d) = 2*atan(size / (2*max(d, 1e-6))) / (pi/(180*60))`.
* `attention_modifier(observer, signal, env)`:
  ```
  if env.lux given and signal.lux absent: signal.lux = env.lux;  lux default 500
  options = []
  if !occluded && caps.vision > 0 && size > 0 && lux > MIN_LUX:
      min_angle = 1/caps.vision;  angle = visual_angle_arcmin(size, d)
      if angle >= min_angle: options += clamp(10*log2(angle/(5*min_angle)), -30, 20) + light_modifier(lux)
  if source_db given && caps.hearing > 0:
      floor = max(ambient_db (30), body.hearing_db);  snr = sound_level_db(source_db, d) - floor
      if snr >= -6: options += clamp(snr, -30, 20)
  detectable = options non-empty; modifier = round(max(options), 2) or 0
  ```
* `_attention_info(observer, signal?, env?)`: if vision <= 0 and hearing <= 0 -> undetectable. If signal given ->
  attention_modifier. Else if no env lux -> detectable, mod 0. Else options = [light_modifier(lux) if vision>0 and
  lux>MIN_LUX] + [HEARING_ONLY_MOD if hearing > 0]; max.
* `passive_attention` (no dice, "a median roll of 50"):
  `score = plan.target + 10*clamp(adv - dis, -2, 2) - 50` where plan = compute_target(attention, env, modifier=info.mod).
  Adult attention 60 -> score 11.
* `stealth_vs_attention(hider, observer, key, signal?, active, env, hider_tool)`:
  ```
  hide = check(hider, stealth, subkey(key,"hide"), env, tool=hider_tool)
  if !info.detectable: detected = false (reason undetectable)
  noticed = passive.possible && (hide.degree == Fumble || hide.margin <= passive.score)
  if active: seek = check(observer, attention, subkey(key,"seek"), env, modifier=info.mod)
             detected = noticed || (seek.success && !opposed(hide, seek).active_won)
  else detected = noticed
  ```
  Invariant: searching never finds less than not searching.
* `speech_barrier(speaker, listener)` -> first of: speaker_down, listener_down (dead/unconscious),
  speaker_cannot_speak (speech < .3 or cognition < .3), listener_cannot_hear (hearing <= 0),
  listener_cannot_understand (cognition < .3); else None.
* `lie_vs_insight(liar, listener, key, plausibility, evidence)`: barrier -> not believed. Else
  `lie = check(liar, deception, subkey(key,"lie"), modifier=clamp(plausibility,-40,40))`,
  `probe = check(listener, insight, subkey(key,"probe"), modifier=clamp(evidence, 0, 40))`,
  `believed = lie.success && opposed(lie, probe).active_won`.
* `effective_force_n(a) = caps.strength * 41 * 9.80665 * (mass_kg/70)^(1/3)` (adult 30 -> 402.02 N).
* `force_vs_force(a, b, key)`: if either is down -> auto, a wins iff a up and b down. If fa<=0 or fb<=0 or
  max/min >= 8 -> auto, a wins iff fa > fb. Else `shift = clamp(15*log2(fa/fb), -45, 45)`;
  wrestling checks `a: subkey(key,"a") modifier +shift`, `b: subkey(key,"b") modifier -shift`; a wins = opposed(ca, cb).

### 3.14 Combat (combat.py)

Constants (keep the "[not verified]" flags as data provenance; values are engineering guesses):

| table | head | neck | chest | abdomen | arm (each) | leg (each) |
|---|---|---|---|---|---|---|
| AIM_PENALTY | -30 | -40 | -5 | -10 | -20 | -15 |
| TOLERANCE_J (penetrating) | 50 | 20 | 100 | 60 | 60 | 120 |
| BLUNT_TOLERANCE_J | 120 | 60 | 250 | 150 | 200 | 300 |
| BLUNT_SPLIT_SEVERITY | 3 | 4 | 4 | 4 | 4 | 4 |
| VESSEL_CHANCE | .35 | .30 | .20 | .12 | .04 | .06 |

`KIND_FACTOR = {blunt 1.0, cut .5, pierce .35}`; `SEVERITY_LIMITS = (.15, .4, 1.0, 2.0, 4.0)`;
`BLEED_ML_MIN[sev 0..5] = (0, 0, 3, 15, 60, 800)`; `BLEED_KIND = {cut 1.0, pierce .7, blunt .15}`;
`CLOT_TAU_S[sev 0..5] = (1, 120, 300, 900, 1200, None /* never clots */)`; `BLUNT_TRANSFER = .25`;
`FAST_MISSILE_M_S = 150`; `STRIKER_PART = right_arm`, `STRIKER_WEAPON = fist`, `STRIKER_REF_MASS_KG = 70`.

Weapons (data; embed as default catalog, allow loading more):

| name | skill | kind | mass kg | speed m/s | contact cm² | powered | reach m | range / max / drag |
|---|---|---|---|---|---|---|---|---|
| fist | melee | blunt | 2.5 | 8.0 | 40 | body | .7 | |
| knife | melee | pierce | 1.2 | 7.0 | .5 | body | .7 | |
| club | melee | blunt | 1.5 | 12.0 | 12 | body | 1.1 | |
| sword | melee | cut | 2.0 | 12.0 | 2 | body | 1.4 | |
| spear | melee | pierce | 2.5 | 7.0 | 1 | body | 2.5 | |
| axe | melee | cut | 1.2 | 12.0 | 2.4 | body | 1.5 | |
| mace | melee | blunt | 1.5 | 12.0 | 4.0 | body | 1.3 | |
| shield_bash | melee | blunt | 7.5 | 4.62 | 15 | body | .7 | |
| longbow_arrow | archery | pierce | .06 | 55 | .5 | stored | | 60 / 220 / .0012 |
| pistol_9mm | firearms | pierce | .008 | 360 | .64 | stored | | 25 / 200 / .0024 |

Derived rows: axe/mace speed = mean of club & sword = 12; shield_bash v = 8*sqrt(2.5/7.5) = 4.62 (same muscular work as
a punch), mass = fist 2.5 + shield 5.0; reach = fist .7 + item length.

Armour (data): leather {chest, abdomen} absorb cut 30 / pierce 15 / blunt 10, soft; gambeson {torso + 4 limbs} 60/35/25 soft;
mail {torso + both arms} 250/60/10 rigid; plate_2mm {torso} 1000/140/40 rigid; helmet {head} 500/110/35 rigid.

**kinetic_energy_j(m, v) = .5*m*v²** (9 mm: 518.4 J; arrow: 90.75 J).

**strike_speed** = nominal if stored, else `nominal * sqrt(clamp(caps.strength, 0, 1.3))` (work = force x stroke).

**attack(attacker, defender, weapon, key, aim?, env, distance_m?, defense, adv, dis, armor, anticipated)**:
```
ranged = weapon.range_m is Some
distance = given or (1.0 if ranged else min(.5, reach_m (default 1.0)));  must be finite and >= 0
impact_speed = strike_speed * exp(-drag_per_m * distance)
if !ranged && distance > reach: miss, reason OutOfReach
if ranged && distance > max_range_m (default 8*range_m): miss, OutOfRange
adv/dis from defender: prone -> ranged dis+1, melee adv+1; blinded | grabbed | !can_act -> adv+1
mod = AIM_PENALTY[aim] (0 if None);  if ranged && distance > range_m: mod -= 10*log2(distance/range_m)
tool = {quality: weapon.quality (0), for: [weapon.skill]}           // a weapon is its own tool
a = check(attacker, weapon.skill, subkey(key,"atk"), tool, env, adv, dis, mod)
hit = a.success
if hit && defense != None && can_act(defender):
    blocked = ranged ? defense_block(...) : None
    if blocked: reason = blocked (hit stands)
    else: dmod = ranged ? (nominal_speed > 150 ? -60 : -25) : 0
          d = check(defender, defense_skill, subkey(key,"def"), env, modifier=dmod)
          hit = opposed(a, d).active_won
if hit: part = aim or pick_part(defender, roll(subkey("loc", attacker.id, defender.id, key)))
defense_block (missiles only): Parry -> CannotParryMissile; anticipated -> None;
    vision <= 0 -> CannotSeeMissile; reaction_s = 240/max(caps.reaction,.01)/1000;
    if nominal_speed > 150 || distance/nominal_speed < reaction_s -> TooFastToReact
pick_part(roll 1..100): walk PARTS in order accumulating hit_shares; first part with roll <= edge; else right_leg
```
The attack result freezes armour (sorted canonical list), weapon fingerprint, impact speed and target mass, so damage
cannot be re-chosen after the hit.

**resolve_damage(attack, attacker, defender, weapon, key, armor?)** — only a genuine attack result for this exact
(attacker, defender, weapon fingerprint, armour) is accepted; the caller's `key` is ignored for randomness
(tag = (attack.attacker, attack.defender, attack.key)) so a new key cannot fish for better damage.
```
if !hit: no wound
spread = .85 + .3*(roll(subkey("dmg", *tag)) - 1)/99             // .85..1.15
bonus  = {Success: 1.0, Great: 1.15, Critical: 1.3}[attack.degree]
energy = KE(weapon.mass, attack.impact_speed) * spread * bonus
layers = worn armour covering part; absorbed = sum(layer.absorb_j[weapon.kind])
size = clamp((target_mass/70)^(2/3), .1, 1.2)
blunt_net = (kind != blunt || any rigid layer) ? energy*BLUNT_TRANSFER
                                               : max(energy - sum(soft blunt absorb), energy*BLUNT_TRANSFER)
(net, kind_out, sev) = (blunt_net, Blunt, grade(ratio(blunt_net, part, Blunt)))
if weapon.kind != blunt && energy > absorbed:
    pen_net = energy - absorbed;  r = ratio(pen_net, part, weapon.kind);  pen = min(4, grade(r))
    if r >= 1 && roll(subkey("vessel", *tag)) <= 100*VESSEL_CHANCE[part]*min(1, r/4): pen = 5
    if pen >= sev: (net, kind_out, sev) = (pen_net, weapon.kind, pen)
ratio(net, part, Blunt) = net * dens_b / (BLUNT_TOLERANCE_J[part]*size),
    dens_b = weapon.kind==blunt ? clamp((40/max(contact,.01))^.25, .8, 1.5) : 1.0
ratio(net, part, cut|pierce) = net * clamp((4/max(contact,.01))^.25, .7, 1.6) / (TOLERANCE_J[part]*KIND_FACTOR[kind]*size)
grade(r) = count of SEVERITY_LIMITS <= r                           // 0..5
wound (if sev>0): {part, kind_out, sev, bleed = wound_bleed_ml_min(sev, kind_out, part), age 0}
wound_bleed_ml_min = 0 if blunt && sev < BLUNT_SPLIT_SEVERITY[part]   // closed bruise
                     else round(BLEED_ML_MIN[sev]*BLEED_KIND[kind]*(2 if neck else 1), 3)
striker_wound: only weapon == fist and any rigid layer on the part:
    e = energy*(1 - BLUNT_TRANSFER); size_att = clamp((attacker_mass/70)^(2/3), .1, 1.2)
    sev = grade(ratio(e, right_arm, Blunt with fist density)); bleed by the same rule; id = attack id + "s"
```
**apply_damage(defender, damage)**: idempotent by wound id; append; severity >= 3 on a leg or head adds Prone.
**apply_striker_wound(attacker, damage)**: idempotent, appended to the attacker.

**advance_bleeding(actor, dt >= 0)** — closed form, so two steps equal one step of their sum:
```
for each wound: rate = bleed_ml_min/60 (ml/s); tau = CLOT_TAU_S[sev]; a = age_s
    lost += tau is None ? rate*dt : rate*tau*(exp(-a/tau) - exp(-(a+dt)/tau));   age_s += dt
blood_lost_l = min(blood_volume_l, blood_lost_l + lost/1000)
```
Test: cut sev 3 at 40 ml/min for 600 s -> 40/60*900*(1-e^{-600/900})/1000 L; 250 s + 350 s gives the same to 1e-9.

**effective_speed**: 0 if grabbed or !can_act; `caps.speed * 7.5`; x .15 if prone.
**roll_initiative(actors, key)**: `d = roll(subkey("init", key, id))`; `time_ms = 240/max(caps.reaction,.01) + (d-50.5)*4`;
sort by (!can_act, time_ms, id) — input order irrelevant; lower acts first.
**start_turn(actor, round_s = 3.0)**: if !can_act or exhausted >= 5 -> {0,0,0}; else {action 1, reaction 1,
move_m = round(effective_speed*round_s, 3)} (adult 30: 21.9 m).
**spend(turn, what in {action, reaction, move_m}, amount >= 0 finite)**: error if insufficient; new value rounded 3.
**stand_up(actor, turn, round_s)**: no-op if not prone, or !can_act, grabbed, exhausted >= 5, or no working leg
(both legs' WOUND_FACTOR product 0). Else remove Prone; `full = upright_speed*round_s`, `prone_full = prone_speed*round_s`;
`left = clamp(move_m/prone_full, 0, 1)` (0 if prone_full 0); `move_m = round(max(0, left*full - full/2), 3)`.
Adult 30 standing at the start of a turn: 10.95 m left. Spent movement stays spent.

### 3.15 Saves (saves.py)

Common: `_finish` -> target = int(clamp(round(t), 1, 99)), roll key `subkey("save", kind, actor.id, key)`.
`_auto` -> no dice, degree ±1, margin 0, auto reason.

* **Poison** (probit dose-response, 50% at LD50 by construction): `ratio = dose/(ld50*mass)`;
  `survival% = 100*(1 - .5*(1+erf(slope*log10(ratio)/sqrt 2)))`, slope 4 (100 if ratio <= 0).
  dose 0 -> auto success "none"; survival >= 99.5 -> auto success, effect Poisoned if ratio >= .1 else None;
  survival <= .5 -> auto failure Lethal; else roll vs survival: fail -> Lethal; success -> Poisoned if ratio >= .1 else None.
* **Disease**: immune (disease in body.immunity) or virulence 0 -> auto success (reason Immune if immune or virulence>0,
  else Harmless); target = `100*(1-virulence)*(.6 + .4*clamp(caps.endurance,0,1))`; success None; degree <= -2 Severe; else Ill.
  Immunity belongs to the body (lost on a body swap).
* **Cold** — `cold_state(body, air_c, wind_m_s, clo, hours, wet, in_water, endurance, start_c=37, reserve=1, heat_loss=1)`:
  ```
  BODY_HEAT 3470 J/kg/K; BASAL 58.2 W/m² (1 met, ASHRAE Handbook Fundamentals ch. 9); MAX_METABOLIC 3.5;
  SUSTAINED 1.3; SHIVER_RESERVE 1.84e6 J/m² (~4 h full shivering, fit adult); SHIVER_MIN_C 32; TISSUE_R .09;
  CLO_R .155; WATER_H 230 W/m²/K [unverified]; WATER_CLO_FACTOR .1 [unverified]
  area = bsa; h = in_water ? 230 : max(3.1, 8.3*wind^.6) + 4.7          // convection + radiation
  clo_eff = clo * (in_water ? .1 : wet ? .3 : 1)
  r = (TISSUE_R + CLO_R*clo_eff + 1/h) / heat_loss;   tau = mass*3470*r/area   (s)
  endur = clamp(endurance or body.endurance, 0, 1)
  steady = 1.3*58.2;  shiver = (3.5-1.3)*58.2*endur;  full = 1.84e6*endur;  energy = reserve*full
  t = hours*3600; core = start_c; deficit = max(0, area*((core-air)/r - steady - shiver))
  relax(v, eq, dt) = eq + (v-eq)*exp(-dt/tau)
  if (core-air)/r > steady && t > 0:
      if energy > 0 && shiver > 0 && core > 32:
          need = (core-air)/r - steady
          if need <= shiver:  hold = energy/need; used = min(t, hold); energy = t>=hold ? 0 : energy - need*t; t -= used
          else: eq = air + (steady+shiver)*r; to_empty = energy/shiver
                to_limit = eq < 32 ? tau*ln((core-eq)/(32-eq)) : inf
                dt = min(t, to_empty, to_limit); core = relax(core, eq, dt)
                energy = dt == to_empty ? 0 : energy - shiver*dt; t -= dt
      if t > 0: core = relax(core, air + steady*r, t)
  return {core_c, deficit_w (round 2), reserve = energy/full (0 if full 0)}
  ```
  No rewarming, no heat stress (see 8). Steps compose when core and reserve are carried over.
  save_cold: core >= 36 -> auto success None ("warm"); core < 24 -> auto failure Lethal ("fatal_core");
  else target = clamp(90 - 18*(36-core), 2, 95); success Chilled; else core < 28 Lethal, < 32 SevereHypothermia, else Hypothermia.
  Wind chill (reported only): North American index for air <= 10 C and wind > 4.8 km/h:
  `13.12 + .6215T - 11.37v^.16 + .3965T v^.16` (-10 C/30 km/h -> -19.5).
* **Shock**: dead -> auto failure Dead; class 0 -> auto success; target = {1:95, 2:75, 3:40, 4:10}[class] *
  (.7 + .3*clamp(endurance,0,1)); success Holds; fail Faint if class < 3 else Collapse.
* **Fear**: composure check with key `subkey("fear", key)`, modifier `-.6*intensity + 20` (intensity 0..100);
  impossible -> effect None; success Steady; degree <= -2 Panic; else Shaken.

### 3.16 Persuasion (social.py)

Constants: `GROUND_KINDS = {argument 30, benefit 35, pressure 25}`, `MIN_WEIGHT .1`, `REPEAT_PENALTY 8`,
`HOPELESS_MOD -60`, `FREE_ATTEMPTS 3`.

```
clean_grounds: weight = round(clamp(w (default .5), 0, 1), 1); same id twice with different content -> error;
               drop weight < .1; sort by id
barrier = speech_barrier(persuader, target) -> CannotCommunicate (state unchanged)
deal = agreed[topic]; if deal && cost <= deal.cost -> AlreadyAgreed       // a small yes is not a big yes
record = refusals[topic]; fresh = admissible(grounds not in record.used, record)
    admissible: record.attempts >= 3 ? weight > best[kind] (strict) : weight >= best[kind]
if record && fresh empty -> RefusedNoNewGrounds (no roll)
if !record && fresh empty:
    if cost <= max(0, value)/2 -> Agreed by goodwill
    else refusals[topic] = {used: [], attempts: 1, best: {}} -> Refused (no roll)
attempt = record.attempts or 0
resist = .2*target.skills.insight + 8*attempt
raw = .3*value + sum_over_kinds(GROUND_KINDS[k]*max weight of k in fresh) - .6*cost - resist
pressure, benefit = best weights of those kinds in fresh
refuse(): refusals[topic] = {used: used ∪ fresh ids, attempts: attempt+1, best: per-kind max(old, fresh)}
if raw < -60: value = clamp(round(value - 15*pressure)); refuse(); -> Refused("hopeless") (no roll)
c = check(persuader, persuasion, subkey(key, target.id, topic, attempt), modifier=raw)
if !c.possible -> CannotCommunicate
value = clamp(round(value - 15*pressure + (2*benefit if success)), -100, 100)
success: remove refusal; agreed[topic] = {by: sorted kinds, coerced: pressure > 0, cost} -> Agreed
else refuse() -> Refused
```
Note `raw` is also clamped to ±60 inside compute_target (situation).

### 3.17 Sky light (sim/physics_link/sky_light.py)

* `SUN_TABLE` (clear-sky horizontal illuminance vs solar altitude; Brown 1952 Natural illumination charts, US Navy
  BuShips Rep. 374-1; Bond & Henderson 1963; summary Schlyter, "Radiometry and photometry in astronomy"):
  (-18°, 7e-4) (-12°, 8e-3) (-6°, 3.4) (0°, 400) (5°, 4.6e3) (10°, 1.2e4) (20°, 3.1e4) (30°, 5.0e4) (45°, 7.8e4)
  (60°, 9.8e4) (90°, 1.16e5) lx; log10-linear interpolation; below -18° zero; times `flux_ratio`.
* `STARLIGHT_LUX = 1e-3` (moonless sky incl. airglow; Schlyter, unverified; range .001-.002).
* `moon_lux(elev, phase_angle, scale) = 0 if elev <= 0 else .25 * 10^(-0.4*(.026|a| + 4e-9 a^4)) * sin(elev)
  * 10^(-0.4*.172*(airmass(elev)-1)) * scale` — full Moon at zenith .25 lx (Krisciunas & Schaefer 1991 PASP 103:1033);
  phase law Allen 1973; extinction k = .172 mag/airmass (V band, K&S 1991); airmass Kasten & Young 1989:
  `1/(sin h + .50572*(h + 6.07995)^-1.6364)`.
* `cloud_factor(c, fog) = 1 - .75*c^3.4` with fog -> c = 1 (Kasten & Czeplak 1980, Solar Energy 24:177).
* `shortwave_w_m2(h, cloud, fog, flux_ratio) = max(0, 910 sin h - 30) * flux_ratio * cloud_factor`, 0 for h <= 0.
* `flux_ratio = star_flux_at_planet / 1361` (Kopp & Lean 2011 GRL 38:L01706); solar-like spectrum assumed.
* Moon scale = `(R/d)^2 / (1737.4/384400)^2 * flux_ratio`; R from mass if missing:
  `R = (3 q M_planet / (4 pi rho))^(1/3)`, rho = 3344 kg/m³ (NASA Moon Fact Sheet; Wieczorek et al. 2013).
* Moon phase angle = 180° - elongation.
* `lux_outdoor = (sun + sum(moons) + STARLIGHT) * cloud_factor`.
* `is_day(lux) = light_modifier(lux) == 0` i.e. lux >= 100. `day_at(weather, sky?)`: the one engine-wide day predicate;
  without an ephemeris, uses weather.sun_elevation_deg and no moons.

### 3.18 How sim reaches physics (sim/physics_link/checks.py + sim/world/act.py)

* Policy: exactly one sim file may import physics (`PHYSICS_USERS = {"physics_link/checks.py"}`); every other sim
  package declares `physics_link` in its allowed imports (body, perception, fight, space, hazards, acts, world).
* `SCOPE = "act"`; `source_of(seed: int) = DiceSource(seed, "act")` — int only (type is part of the secret).
* `key_of(n: int >= 1, role in {"a","p"}) = subkey("act", n, role)` -> `["act",2,"a"]`. n is the action number.
  Producers of n: world action counter (`sim/world/act.py`), or `check_key(*parts) = 1 + crc32("|".join(parts)) mod 2^30`
  (`sim/acts/fam_motion.py`) for stable per-action numbers; `link_acts_things_exchange` appends `"|te:tag:actor"`.
* `sheet(actor_id, age, skills, conditions)` = make_actor(make_body(age)) + add_condition per (name, level) sorted.
* Action pipeline (`act.py`): judge (catalog entry + facts + laws -> Verdict with optional CheckSpec and cost)
  -> `_roll`: if the entry names a contest (stealth_vs_attention / lie_vs_insight / force_vs_force) run it with
  `key_of(n,"a")` and take the degree of the actor's own sub-check (hide / lie / a_check); else
  `check(sheet, spec.skill, source_of(world.seed), key_of(n,"a"), difficulty, tool, adv, dis, modifier)` -> degree.
  The degree then drives consequences in the action families. Laws (`Ruling`) can refuse or shift difficulty by steps
  (`CheckSpec.harder`) and add a modifier.
* Daily life ticks (`sim/world/life_daily.py`) use the same `source_of(world.seed)` for per-person daily rolls.
* The bridge also re-exports combat, saves, weather, sky, cataclysm formulas so sim never imports physics directly.

### 3.19 Integration harness (physics/integration_check) — mechanics worth keeping

* `hazard_survival_target(risk)`: risk < .005 -> no roll (below d100 resolution, survive); else
  `clamp(round(100*(1-risk)), 1, 99)` and a plain roll_d100 with key "hazard_survival".
* `sun_to_lux(alt, cloud)` crude: alt > 0: max(400, 110000 sin(alt)(1 - .75 cloud^3)); -6 < alt <= 0: 400*10^(alt/2);
  else .2. Superseded by 3.17 — do not port.
* Scenario "person" (good integration test): attention check under current lux ("wave_notice") -> athletics check
  "reach_high_ground", difficulty hard if not noticed else average, modifier `-int(min(25, 1.5*wind_ms + 3*rain_mm))`
  -> site (coast 3 km / 45 m minus tide, or 0.3 km / 4 m minus tide) -> hazard risk -> survival roll -> save_cold
  (clo .6, 12 h, wet if failed run or raining).
* Contracts checked: same seed gives same digest; query order shuffled gives same digest; JSON round-trip of every
  module state gives identical query results; inputs not mutated.

---------------------------------------------------------------------------------------------------------------------

## 4. Public API (Rust)

```rust
// dice
impl DiceSource { fn new(seed: Seed, scope: &str) -> Self; fn roll(&self, key: &RollKey, sides: u32) -> u32; }
fn key(parts: &[KeyPart]) -> RollKey;

// sheets
fn make_body(age: f64, fitness: f64, immunity: &[DiseaseId], overrides: &BodyOverrides) -> Result<Body>;
fn make_actor(id, body, skills, knowledge) -> Result<Actor>;
fn with_body(actor: &Actor, body: Body) -> Actor;            // memory kept; wounds, conditions, blood reset
fn capacities(a: &Actor) -> Capacities;   fn vital_status(a: &Actor) -> VitalStatus;   fn knows(a, topic) -> u8;
fn add_condition / remove_condition / expire_conditions(a, now_s) -> Actor;

// resolution
fn compute_target(a, skill, CheckCtx) -> CheckPlan;          // CheckCtx {difficulty, tool, env, adv, dis, modifier}
fn check(a, skill, &DiceSource, &RollKey, CheckCtx) -> CheckResult;
fn roll_d100(target, &DiceSource, &RollKey, adv, dis) -> D100;
fn success_probability(target, net) -> f64;  fn degree_of(roll, target) -> Degree;
fn recall(a, topic, &src, &key, difficulty) -> RecallResult;
fn opposed(active: &Rolled, passive: &Rolled, active_must_succeed: bool) -> Opposed;

// perception & contests
fn attention_modifier(obs, &Signal, Option<&Env>) -> Detect;   fn passive_attention(obs, Option<&Signal>, Option<&Env>) -> Passive;
fn stealth_vs_attention(hider, obs, &src, &key, Option<&Signal>, active: bool, Option<&Env>, Option<&Tool>) -> StealthResult;
fn speech_barrier(a, b) -> Option<Barrier>;  fn lie_vs_insight(..) -> LieResult;  fn force_vs_force(..) -> ForceResult;
fn sound_level_db, visual_angle_arcmin, light_modifier, effective_force_n;

// combat
fn attack(att, def, &Weapon, &src, &key, AttackOpts) -> AttackResult;
fn resolve_damage(&AttackResult, att, def, &Weapon, &src) -> Result<DamageResult>;
fn apply_damage(def, &DamageResult) -> Actor;  fn apply_striker_wound(att, &DamageResult) -> Actor;
fn advance_bleeding(a, dt_s) -> Actor;  fn effective_speed(a) -> f64;  fn strike_speed(a, &Weapon) -> f64;
fn roll_initiative(&[Actor], &src, &key) -> Vec<InitiativeRow>;
fn start_turn(a, round_s) -> Turn;  fn spend(Turn, Budget, amount) -> Result<Turn>;  fn stand_up(a, Turn, round_s) -> (Actor, Turn);

// saves
fn save_poison(a, dose_mg, ld50_mg_kg, &src, &key) -> SaveResult;  fn save_disease(a, disease, virulence, ..);
fn save_cold(a, ColdExposure, ..);  fn cold_state(&Body, ColdExposure) -> ColdState;  fn save_shock(a, ..);  fn save_fear(a, intensity, ..);
fn poison_survival_percent(dose, ld50, mass, slope) -> f64;  fn wind_chill_c(air_c, wind_km_h) -> f64;

// social
fn persuade(p, t, &Attitude, &Ask, &[Ground], &src, &key) -> (PersuadeResult, Attitude);

// sky
fn sky_at(lat, lon, t_s, &Ephemeris) -> Sky;  fn lux_outdoor(&Sky, Option<&WeatherHour>) -> f64;  fn is_day(lux) -> bool;

// observation filter (replaces views.public_view; see 8)
fn observe(result: &Resolved, viewer: ObserverRole) -> Observation; // outcome category, part, wound tier; no numbers
```

Events emitted to the world ledger (`[NEW]` explicit event types; Python only returns sealed dicts):
`CheckResolved{actor, skill, key, target, rolls, degree}`, `ContestResolved{kind, a, b, outcome}`,
`AttackResolved`, `DamageResolved`, `WoundInflicted{actor, victim, wound}` (`actor` did the act, `victim` is the wounded body; DECISIONS.md 39), `ConditionChanged`, `SaveResolved`,
`AttitudeChanged{listener, persuader, topic, from, to}`, `VitalStatusChanged`.

---------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

* **Body/physiology subsystem** (sim/body): owns the living body state over time (healing, exertion, thermal,
  intoxication); consumes WOUND_FACTOR, SHOCK_FACTOR, BLEED tables, CLOT_TAU, cold constants from here. Decide one owner
  for the age tables (recommend: this crate exports `ReferenceBody`; body subsystem extends).
* **Clock/ephemeris** (clock_tides): sun_at, moons_at, build_system -> for sky light.
* **Weather**: hourly cloud, fog, temp, wind, rain, sun_elevation -> env lux, cold exposure, movement penalties.
* **Cataclysms/hazards**: death risk per site -> survival roll (3.19).
* **Action/law pipeline** (acts, contracts): produces CheckSpec, consumes Degree.
* **Perception subsystem**: uses attention_modifier/visual angle/sound level.
* **RNG**: one DiceSource per (world seed, scope). Scopes in use: "act" (all world actions and daily ticks),
  "integration", "test", "thermal-alcohol" etc. Keys must be namespaced and unique per event; the Rust engine should
  generate keys from `(tick, actor_id, action_seq, purpose)` rather than hashes (see 7.4).
* **Time base**: seconds (f64) for condition expiry, bleeding, cold; world clock is minutes in sim (x60 -> s).
  Combat round 3.0 s.
* **IDs**: ActorId, WoundId (derived from the attack event id), EventId, TopicId, GroundId, DiseaseId — all stable strings
  or interned u64; ordering by id breaks initiative ties.
* **Ledger**: every resolution is an event with its key, so replay = re-run with same seed.

---------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases worth porting

Dice / degrees
1. Uniformity: 100 000 rolls, chi² over 100 faces < 148.2 (df 99, p .001).
2. Same key same value; shuffled order of calls gives the same map; a fresh source with same (seed, scope) agrees.
3. Golden vectors of 3.1.
4. degree counts at target 50: 5/11/34/39/10/1; degree_of(1,1)=3; degree_of(100,99)=-3; success faces == t for all t.
5. Advantage: empirical success at 50 with net +1/-1/+2/-2 within .012 of .75/.25/.875/.125 (40 000 trials);
   advantage roll <= plain roll, disadvantage roll >= plain roll for the same key; adv 1 + dis 1 == plain rolls.
6. Key collision: sources ("a|b","c") vs ("a","b|c") differ; actor "a" key "melee/k" vs actor "a/melee" key "k": < 10/200 equal.

Body / memory
7. A master (melee 100, surgery 100, persuasion 95) moved into a 0.2-year body: knows() still 100; all three checks
   impossible with no rolls even with routine + advantage 2; recall target unchanged (95).
8. Child (8 y) master target < adult master target, > untrained child target.
9. Weak body (4 y, melee 100): routine boosts target by < 30 (38 vs base).
10. Tool gate: lockpicking without tool or with a tool for another skill impossible; quality -10 < quality 15.
11. Wounds on both arms (sev 4) reduce melee target but knows() stays 80.
12. Head wound sev 4 -> recall target < 30.

Physics
13. KE 9 mm 518.4 J, arrow 90.75 J; BSA 1.70/70 -> 1.818; blood 16 y 70 kg -> 4.9 L; baby/man BSA-per-kg ratio in (2, 3.5).
14. Rule of nines sums to 100; adult head/arm/leg 9/9/18; newborn head > 18.
15. ATLS: shares .10/.2/.35/.45 -> classes 1/2/3/4.
16. Sound: L(2m)-L(4m) = 6.0206; L1m 60 at 10 m -> 40. Visual angle of 300*rad(1/60) at 300 m -> 1 arcmin (.0873 m).
17. Wind chill (-10, 30) -> -19.5; (-20, 20) -> -30.5; (15, 30) -> 15.
18. LD50 -> 50%; dose LD50/10 -> > 99%; 10x LD50 -> < 1%; same dose worse for 10 kg than 70 kg.
19. Cold: 5 °C water naked reaches 35 °C between .3 and 3 h; colder water cools faster; baby cools faster than man;
    22 °C/1 clo for 8 h and for 168 h -> 37.0 exactly; wet worse than dry; temps over air 10..-40 °C monotone with
    steps < 6 °C; naked at -21 °C still air 24 h -> < 28; -20 °C 72 h -> < 24; -40 °C 1 clo 72 h -> < 30;
    5 °C 1 clo 4 h -> 37.0; -10 °C .5 clo 48 h -> < 33; step composition 7 h + 23 h == 30 h to 1e-6.
    Golden: age 30, 5 °C water, 0 clo, 1 h -> core 33.7509, deficit 240.9 W, reserve .74949.
20. Bleeding composition (see 3.14).

Contests
21. opposed tie -> defender; margin +1 wins.
22. Stealth 90 vs 0 against attention 40: undetected count differs by > 400 of 1500.
23. Too far, too dark (2 km, .3 m, .001 lx, 40 dB in 40 dB ambient) -> undetectable, never detected even actively.
24. Blind observer hears a 60 dB source at 3 m, not a 20 dB one; blind + deaf never notices, passive impossible.
25. Darkness helps stealth (10 000 lx vs .25 lx: > 100 more detections of 2000; .25 lx >= 0 lx); active search never
    detects less than passive for the same key.
26. Lie: deception 80 vs insight 20, plausibility +20 believed > 200 more of 800 than plausibility -30 evidence 30;
    a 1-year-old body cannot lie.
27. Force: 0.5-year-old wrestling 100 vs adult wrestling 10: always auto, always loses; equal bodies, 80 vs 10 skill wins > 550/1000.
28. Unconscious listener (blood lost 2.2 L of adult): persuasion cannot_communicate, lies never believed, never detects,
    always loses force contest.

Combat
29. Hit and damage separate; aimed chest wound on chest. Forged/edited attack rejected; weapon swap (even same name with
    different stats) rejected; armour mismatch rejected; damage energy identical for 50 different keys;
    damage uses sealed target mass/speed (stronger attacker body or tiny defender body afterwards changes nothing).
30. Arrow vs 2 mm plate: no wound or blunt only; 9 mm vs plate penetrates (pierce).
31. Plate on chest does not protect a leg hit (net_j equal).
32. Fist and sword vs mail: net = energy*.25; fist net < sword net; fist vs gambeson net = max(E - 25, .25E).
33. Fist vs mail chest gives striker wound on right_arm blunt with the formula severity; none bare-handed, none with mace,
    none on a miss; apply_striker_wound idempotent and validated.
34. Fist/club to chest -> blunt sev 2 with 0 bleeding; club at 25 m/s -> split skin bleeding = BLEED_ML_MIN*.15;
    sword at 4 m/s -> cut sev 2 bleeding 3.0 ml/min.
35. Child (6 y) club strike speed < .6 x adult.
36. Hit location head share .09 ± .02 over > 3000 hits; location depends on the attacker id (< 50% same part).
37. Out of reach (fist at 3 m), out of range (pistol 1000 m, 1e6 m, arrow 1e5 m); default distance always reaches;
    pistol impact speed at 150 m < .8 x at 5 m.
38. One hit then 1 h bleeding kills < 35% for pistol, arrow, sword, spear, knife (melee/firearms/archery 100);
    pistol kills > 5%. Fist to neck never > 4, to arm never > 2. Arrow vs helmet severity monotone in speed 40..89 m/s.
39. Bullet cannot be dodged at 1 m (TooFastToReact, hit stands), but can with anticipated; arrow at 50 m can be dodged.
40. Blinded dodge target lower. Prone lowers melee/dodge target and adds disadvantage; grabbed speed 0; prone speed lower;
    exhausted 5 -> no action, melee impossible.
41. Condition expiry at equality (until 100: present at 99, gone at 100).
42. Initiative independent of input order. Turn: adult move 21.9; after 5 m 16.9; double action errors.
    Stand up -> 10.95; after spending all move -> 0; dead / held / both legs sev 5 stay prone; one leg sev 5 can stand.
43. NaN/inf rejected in modifier, env.situation, spend, advance_bleeding, distance_m; JSON save refuses NaN atomically.

Saves / social
44. Poison at LD50 survival rate .5 ± .03 over 6000; trace dose never kills; huge dose lethal.
45. Immunity is body: immune -> auto success no rolls; after with_body, no auto.
46. Cold paths: 20 °C 2 h -> none; 0 °C water 10 h -> lethal. Shock targets strictly decrease with loss. Fear: composure 90 vs 0
    succeed > 300 more of 1000 at intensity 60.
47. Persuasion: empty grounds refuse then refused_no_new_grounds forever (no roll); a spent ground cannot be reused;
    a new benefit 1.0 flips > 200/500; weight-0 ground buys nothing; 20 equal arguments give the same target as one;
    goodwill 60 agrees to cost 10 with no grounds; pressure 1.0 from 20 -> value <= 7; input state untouched; a baby
    persuader cannot communicate and records no refusal; 0.1-weight grinding of a hostile (-100) target at cost 100 never
    succeeds (300 seeds x 30 tries, skill 100 or 40); equal weak grounds buy <= 3 rolls; weaker ground after a stronger
    rejected one -> refused_no_new_grounds; small yes not a big yes; duplicate id with different weight errors (both orders).

Bridge
48. key_of(2,"a") == key(["act",2,"a"]); non-int/bool n, n < 1, bad role rejected; source seed must be int (not "1", 1.0,
    true, null); bridge check equals direct physics check; result tamper detected; different seed fails verify.
49. Impossible check via bridge: exhausted 5 climbing -> reasons contain Collapsed, rolls empty, degree -4, no roll field.
50. Integration: same seed same digest; shuffled query order same digest; JSON round-trip same results.

---------------------------------------------------------------------------------------------------------------------

## 7. Known bugs / weak spots in the Python (no test fails; found by reading and probing)

7.1 **Blunt severity 5 without a vessel roll.** Comment says "Only this [vessel roll] gives severity 5", but the blunt
    branch uses the uncapped `_grade` (0..5). Probed: mace (contact 4 cm² -> density 1.5) aimed at the neck by melee 100
    gives severity 5 on 25 of 1373 hits — instant death by vital_status. Rust: decide explicitly. Recommended: cap blunt
    at 4 except head (skull fracture / brain) where severity 5 needs ratio >= 4 AND a "vital" roll analogous to
    VESSEL_CHANCE; at minimum make the rule a documented constant `BLUNT_MAX_SEVERITY[part]`.
7.2 **Missile defence timing uses nominal speed**, not `impact_speed` after drag, and the defence modifier switch also
    uses nominal speed. Use impact speed (and mean flight speed for the reaction-time test: `distance / mean(v0, v_impact)`).
7.3 **passive_attention returns `detectable = (signal is None)`** when the attention check is impossible — a dead or
    collapsed observer with a signal reports "not detectable", without a signal "detectable". Return
    `possible=false` and the true detectability separately.
7.4 **Key collisions in the bridge**: `check_key = 1 + crc32(parts) mod 2^30` — birthday collisions at ~33k actions give
    identical dice for the same (actor, skill). Rust: never hash to small ints; keys are structured tuples
    (tick, actor, seq, purpose) encoded canonically.
7.5 **Single scope "act" shared** by world actions and daily life ticks; isolation relies entirely on key formats chosen in
    separate files. Rust: one RNG stream per subsystem (scope enum), keys typed per subsystem.
7.6 **Per-day risk used as single-roll risk** in the integration adapter (hazard_survival_target): risk per day is
    rolled once regardless of exposure time. Rust: `p = 1 - exp(-rate * dt)` from a hazard rate, then roll.
7.7 **Persuasion resistance ignores the listener's body**: `resist = .2 * skills.insight` raw level, not insight capacity;
    a drunk or concussed listener resists like a sober one. Rust: use `compute_target(listener, Insight).target` or
    `level * skill_capacity`.
7.8 **Exhaustion add overwrites until_s** (even with None or an earlier time), unlike other conditions which keep the
    later expiry. Unify: max(expiry), None = indefinite wins.
7.9 **Magic numbers duplicated**: `roll_initiative` uses literal 240.0, `effective_speed` literal 7.5, `start_turn`
    round_s 3.0 not exported (sim/body/exertion hardcodes 3.0 with a comment waiting for export). Use named constants.
7.10 **Seals depend on Python JSON float formatting** (`0` vs `0.0` vs `0.9976`), so they are not portable.
7.11 **save_fear output has no target/level**, `_auto` saves report margin 0 (looks like a tie). Make margin Option.
7.12 `opposed` treats an impossible passive (degree -4, margin -999) as beatable by any success — correct, but an
    impossible *active* with `active_must_succeed=false` compares -4 lexicographically; keep the explicit rule.
7.13 `attack` lets `distance_m=None` default to 1 m for missiles and min(.5, reach) for melee; the world should always pass
    real distance from the space subsystem.
7.14 `cold_state` has no rewarming: `start_c` below 37 in warm air stays put if `(core-air)/r <= steady`. Needed for any
    multi-step thermal sim (sim/body/thermal owns a fuller model; make this the cold-only fast path or replace).
7.15 `recall` does not validate the topic id and `knows` merges skills and knowledge by max — a skill name used as a topic
    recalls the skill. Fine, but make TopicId and Skill distinct types with an explicit mapping.

---------------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design (inventions marked [NEW])

8.1 **Replace seals with engine-owned provenance.** In a Rust engine, agents and external controllers submit *intents*;
    the engine performs every roll and stores the result in the event ledger. Damage takes an `AttackId` (index into the
    ledger), not a dict that might be forged. Keep `verify` only as `[NEW] ResultDigest = SHA-256(bincode(result))` for
    replay audits. All the anti-forgery tests become type-level guarantees (`resolve_damage(&AttackRecord)` where
    `AttackRecord` is constructible only by `attack()`).
8.2 **Keep the dice algorithm bit-exact** (SHA-256 counter, rejection sampling, canonical JSON keys) so the golden
    vectors port. It is fast enough (one hash per roll). Provide `RollKey::new(&[KeyPart])` writing canonical JSON with
    the exact escaping rules; forbid ad-hoc string keys.
8.3 **Pure functions over `&Actor`** returning deltas (`ActorPatch`) instead of deep-copying whole actors; the world
    applies patches and emits events. Idempotency by wound id stays.
8.4 **Data tables as `const` arrays** indexed by enums (`[f64; 8]` by BodyPart, `[f64; 3]` by DamageKind). Weapons and
    armour: embed the defaults, allow loading extra rows from a RON/JSON catalog file (`data/weapons.ron`,
    `data/armor.ron`) validated at load. Skill table embedded.
8.5 **[NEW] Open skill registry**: keep the 17 skills as built-ins but let world content register new skills with the same
    schema (kind, attrs, min, tool, light) — trades, swimming, riding, sailing, cooking, medicine (non-surgical),
    tracking, animal handling, singing, writing. sim/acts already references more skills than the 17.
8.6 **[NEW] Skill learning from use**: Python memory is static. Add `practice(actor, skill, degree, hours)` with a
    diminishing-returns curve, e.g. `Δlevel = k * hours * (1 - level/100)^2 * f(degree)` with failures teaching slightly
    more than routine successes, and slow decay without use. Must be deterministic (no dice) or keyed.
8.7 **[NEW] Fatigue and pain as conditions**: exhaustion is integer levels only. Add continuous `fatigue` (0..1) from
    exertion (body subsystem) and `pain` from wounds, mapped to modifiers (e.g. pain -10 per severity-3 wound, max -30)
    and composure checks to act through pain.
8.8 **Typed outcomes for the observation filter.** `views.public_view` (Russian words, "no numbers") is a real
    mechanic: actors observe *categories*, not targets/rolls. Specify `Observation { kind, outcome: Degree (as enum),
    part?, wound_tier?, detected?, agreed? }` and an `ObserverRole` (self, target, bystander with perception check). Text
    is a presentation concern outside the engine.
8.9 **Utility/NPC support [NEW]**: expose `success_probability(compute_target(...))` as `expected_success(actor, skill,
    ctx) -> f64` with advantage, so NPC utility AI can rank actions without rolling. Also `expected_damage(...)` via a
    deterministic quadrature over spread (no dice).
8.10 **[NEW] Group/assisted checks**: helpers add advantage (+1 if any helper succeeds an Average check of the same skill,
    max +1) — common need for NPC societies (lifting, hunting, building).
8.11 **[NEW] Extended tasks**: long jobs (craft, surgery) as N successes before M failures with per-roll keys
    `(task_id, step)`; failure degree <= -2 consumes materials / causes injury per family table.
8.12 **Hazard roll from rates** (7.6) and **[NEW] exposure-integrated saves** for disease and poison over time
    (daily disease progression rolls keyed by (actor, disease, day)).
8.13 **Unify light**: single `EnvLight` computed by sky_light + indoor/shade factor [NEW] (`indoor_factor`, torch/lamp
    sources with lux at 1 m, inverse-square) so night interiors are not outdoors-dark or always-bright.
8.14 **Crate layout**: `checks::{dice, body_ref, caps, skills, resolve, conditions, perception, contests, combat, saves,
    social, sky}`; the "bridge" disappears — Rust crate dependencies enforce the layering that `PHYSICS_USERS` enforced
    by test.
8.15 **Rounding**: perform all internal math in f64 without intermediate output rounding (Python rounds body fields to
    4 dp at creation and some outputs to 2-4 dp); keep the creation-time rounding of body fields (it affects targets) but
    do not re-round on every step.

---------------------------------------------------------------------------------------------------------------------

## 9. Dropped (not specified)

* `physics/checks/views.py` public_view word tables (Russian prose for outcomes/severity) — prose; replaced by the
  Observation mechanic in 8.8. `save_json/load_json` atomic JSON persistence — engine serialization concern, not a mechanic.
* `physics/integration_check/fingerprint.py`, `outside_snapshot.py`, `git_before.txt`, `hash_before.json`,
  `outside_before.json` — repository-change audit tooling for the Python refactor.
* `physics/integration_check/run_tests.py`, `sweep.py`, `run_chain.py` beyond the scenario/contracts in 3.19 —
  test harness; `adapters.clock_to_climate` crude energy balance and `sun_to_lux` are stubs superseded by real subsystems.
* `sim/physics_link/__init__.py` and the re-export half of `checks.py` — Python import-policy plumbing.
* `sim/physics_link/weather.py` — adapter from sim planet climate columns to the weather engine with an id-keyed LRU cache
  (8 entries); belongs to the weather spec (time unit: world seconds = clock minutes x 60; hour = t_s/3600).
* Russian error strings and the `hero`-specific paths in sim/world/act.py (`_go` for "hero" etc.) — book-specific.
