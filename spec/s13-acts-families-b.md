# S13 — Action families B: violence, motion, knowledge, things & exchange, talk & society, play/art/faith

Source (read-only): `books/ryu-an/engine/sim/acts/fam_{violence,motion,knowledge,things_exchange,talk_society,play_art_faith}*.py`,
data under `sim/acts/data/<family>/`, tests under `sim/acts/tests/test_fam_*.py`, `test_violence_self_wound.py`.
Target: Rust crate `world_acts::families` (one module per family) on top of the generic action core (spec "acts-core": frame, primitives,
judge/plan/cost/outcome pipeline, effect journal).

## 1. Purpose and scope

These six families turn an agent's *intent* (a typed frame: class + roles) into a physically judged, timed, rolled and recorded change of the
world. Each family is a pure pipeline:

```
Frame ──judge(facts)──► Verdict{ok | refuse(reason, attempt)} + quals (society qualifications) + bound roles + delegate?
      ──decompose────► Plan (ordered primitive steps before/during/after) | one Delegate step to another subsystem
      ──check_spec───► CheckSpec (skill, difficulty ladder, additive modifier, versus skill) or none
      ──cost─────────► seconds/minutes, MET key, process?(spans ticks), passive?
      ──execute(kit)─► raw result (degree, contests, physical numbers from physics/body/space ports)
      ──outcome──────► Effects{who, what, key, delta} + traces + signature (for perception) + law events + records
```
Invariants shared by all six:
1. **Refusal only for physical impossibility or incomprehensibility.** Society/law/custom never forbids; it *qualifies* (law events, custom quals).
2. **Perception filter.** Roles bind only to entities the actor perceives (seen / visible / known lists). Unseen → refusal "not seen" w/o time cost.
3. **attempt flag.** A refusal after an attempt began costs time (and may leave traces); a refusal before (unclear, unseen) costs 0.
4. **The agent never receives world numbers.** Measured quantities reach the mind as ordinal bucket estimates; errors move to a neighbouring bucket
   with the same confidence (knowledge family). This is a mind-model mechanic, not prose.
5. **Determinism.** Every roll is keyed from (family, class, actor, patient/recipient, scene time ms, action counter, tag) on a seeded dice source.
6. **Delegation, never duplication.** If another subsystem (fight engine, body locomotion, speech, shop) already implements a verb, the family
   emits a single delegate step instead of re-implementing it.
7. **Missing data is a Gap, not a roll.** When a physical constant needed for the computation is unset (door strength, g, beast speed), the act
   does nothing and reports a typed gap to the world's gap log.

Out of scope here: Russian free-text parsing (lemma tables), "feel" prose, "МОЖЕШЬ" text lines (kept only as typed action menus), book canon.

## 2. Shared data model (Rust)

```rust
pub type EntityId = u64;               // [NEW] numeric ids; Python uses strings like "нож#1", "door:<id>", "thing:<name>", "cash"
pub enum Phase { Before, During, After }
pub struct Step { prim: Primitive, phase: Phase, roles: SmallMap<PrimRole, RoleValue>, params: StepParams }
pub enum PlanOrDelegate { Plan(Vec<Step>), Delegate{ target: Subsystem /*Fight|Body|World|Link|Speech|Shop|Family(f)*/, verb: VerbId, key: Option<FightMove>, target_ent: Option<EntityId>, args: Args } }
pub enum Difficulty { Routine, Easy, Average, Hard, VeryHard, Extreme }  // ordinal; harder(n) shifts with clamp
pub struct CheckSpec { kind: CheckKind, skill: Option<Skill>, difficulty: Difficulty, modifier: i32 /*additive, percentile-style*/, versus: Option<Skill>, contest: bool }
pub type Degree = i8;   // physics DEGREES 3,2,1,-1,-2,-3,-4 (-4 = impossible); no 0
pub struct Cost { seconds: f32, met: MetKey, process: bool, passive: bool }
pub enum Refusal { reason: ReasonKey /*closed enum per family*/, attempt: bool, role: Option<Role> }
pub struct Effect { who: EntityId, what: EffectKind, key: Key, delta: Delta }
pub enum EffectKind { Wound, Item, Grab, Door, Known, Time, Signal, Process, State, Trace, Posture, Money, Thing, Obligation, Gift,
                      Tie, Mood, Skill, Made, Record, Need, Owner }
pub struct Trace { place: PlaceId, kind: TraceKind, on: Option<EntityId>, by: EntityId, fade_min: u32 /* or fade_h, strength 0..1 */, meaning: Option<Token> }
pub struct LawEvent { kind: Offence, actor, victim: Option<EntityId>, at_war: bool, self_defence: bool, order: bool }
pub enum Offence { Struck, Wounded, Killed, Abducted, Confined, Robbed, Tortured, Insulted, Trespass, Stole, Damaged, Disobeyed }
pub struct Signature { sight: Option<SightKind>, sound: Option<SoundKind>, volume: Option<Loudness>, loud: u8, stealth: bool, low: bool, threat: bool }
pub struct Gap { what: &'static str, missing: Vec<&'static str> }
```
Common rule for every class table below: **embed** as `static` Rust tables generated at build time from the JSON (serde + build.rs) and validated
by the same load-time checks Python does (closed primitive set, closed roles, every class has an executor or a delegate, one class per verb).


## 3. Family: violence (sim/acts/fam_violence*.py)

Scope: violence and restraint *outside* the combat-round engine, plus the seam to it. Classes the combat engine
(sim.fight, spec "fight") already implements are **delegated**; everything else is executed natively here.
Pure functions: (frame, facts) -> judgement/plan/cost; executor (frame, facts, kit) -> raw result; outcome(raw) -> effects.
Data: sim/acts/data/violence/{classes.json (30.9 KB), consts.json, feel.json}. **Embed** classes+consts via
`include_str!` + serde (or convert to a Rust `const` table); feel.json is prose -> dropped.

### 3.1 Data model

```rust
enum ViolenceCls { // 32 classes
  // delegate-only (no native executor):
  Attack, Strike, Grab, Shove, Restrain, Wrestle, DragOff, Surrender, Flee, Pursue, Breakthrough,
  Threaten, Defend, Hide, BreakDoor,
  // native:
  Beat, Choke, Bind, Gag, Blindfold, Disarm, Rob, Capture, Guard, Torture, Execute, Stun, Poison,
  Ambush, LockIn, Shield, BreakBarrier, BreakFree,
}
enum Role { Patient, Instrument, Material, Source, Destination, Recipient, Place, Manner, Amount, Topic }
enum Need { Hands, Hands2, JawsOk, Contact, ConsciousPatient, AlivePatient, NotWater, PatientFeels }
enum DelegateCond { Always, Fight, FightResisting, Resisting, CaptiveAsked, CaptiveHeld, ArmedResisting }
enum DelegatePath { Fight, World, Link }      // fight-engine move | generic world verb | society/link handler
enum TargetKind { Enemy, Person, None, Place, Door, Item, AllyUp }
struct Delegate { when: DelegateCond, path: DelegatePath, key: Option<FightMoveKey>, verb: VerbId, target_kind: TargetKind }
enum At { Before, During, After }
struct PlanStep { prim: Primitive, at: At, roles: BTreeMap<PrimRole, RoleRef> } // RoleRef = Role | Actor | Literal(manner)
enum CheckKind { Blow, Grip, Craft, Sneak, Push, Force, None }
struct CheckCfg { kind: CheckKind, skill: Option<SkillId>, difficulty: Difficulty, versus: Option<SkillId>,
                  resist_difficulty: Option<Difficulty>, bonds_skill: Option<SkillId>, bonds_difficulty: Option<Difficulty> }
enum WorkUnit { Manual, Door, Round, Step }    // body-timing unit, see 3.3.5
struct Work { unit: WorkUnit, n: f32 }        // n literal or named const (bind_wrists_n ...)
enum TraceWhen { Always, Success, Resisted, Wound, Bleeding }
enum TraceOn { Place, Patient, Material }
struct TraceRule { kind: TraceKind, on: TraceOn, when: TraceWhen }
enum TraceKind { Blood, Scuffle, Splinters, PoisonSmell, Lair, NeckMarks, RopeMarks, Bruises }
enum OfferKind { Never, Always, Helpless, HelplessResistFree, Held, Armed, Restrained, Door, Barrier, Toxic }
enum Offence { Struck, Wounded, Killed, Abducted, Confined, Robbed, Tortured, Insulted, Trespass } // society.law OFFENCES
struct ViolenceClass {
  cls, need: Vec<Role>, opt: Vec<Role>, needs: BitSet<Need>, delegate: Vec<Delegate>, native: Option<Executor>,
  plan: Vec<PlanStep>, check: CheckCfg, work: Work, met: MetKey, met_resisted: Option<MetKey>, process: bool,
  take: Option<TakeKind /*Weapons|Things*/>, sig: Signature, trace: Vec<TraceRule>,
  offence: Option<Offence>, offence_wound: Option<Offence>,
  offence_skip_captive: bool, offence_skip_war: bool, offence_skip_sentence: bool, offence_skip_own: bool,
  offer: OfferKind,
}
struct Signature { sight: SightKind /*Figure|Motion|Detail*/, sound: Option<Loudness>, victim_sound: Option<Loudness>, threat: bool }
enum Loudness { Whisper /*шёпот*/, Low /*вполголоса*/, Normal /*обычно*/, Loud /*громко*/, Shout /*крик*/ } // keys into VOICE_DB (perception spec)
// MetKey: metabolic activity key into body energy table: Rest(покой), Walk(ходьба), Fight(драка), FightLight(драка вяло),
//   Wrestle(борьба), Drag(вытащить), Run(бег 14.5 km/h), Cooking(готовка = light manual work).
```

Facts (input snapshot, all optional — *a missing field never blocks a check*):
```rust
struct ActorFacts { id, kind: Person|Beast, alive, conscious, asleep, hands_free: Option<u8>, hands: u8, jaws: bool,
  spent: bool /*exhausted*/, in_water: bool, held: Vec<ThingRef>, things: BTreeMap<ThingRef,u32>, reach_m: Option<f32>,
  pace: f32 /*body tempo, 1.0 nominal*/, manual_s, door_s, step_s_walk, round_s: Option<f32>,
  bound: bool, bound_firm: bool /*default true*/, held_by: Vec<EntityId>, blind: bool }
struct PatientFacts { id, kind: Person|Beast|Door|Gate|Window|Shutter|Barrier|Item, present, dist_m, alive, conscious, asleep,
  bound, gagged, blind, held_by: Vec<EntityId>, captive: None|Asked|Held, consent: bool, armed: Vec<ThingRef>,
  things: Map, state: DoorState, lockable, key_ok, beyond: bool /*already behind door*/, material, strength_n: Option<f32>,
  owner: Option<EntityId>, in_fight: bool /*default true*/ }
struct PlaceFacts { id, cover: bool, lux: Option<f32>, door: Option<DoorFacts>, env: Indoor|Dry|Rain|Snow|Water }
struct SceneFacts { fight: bool, step_s: Option<f32> }
struct WitnessFacts { id, sees: bool, hears: bool, guarding: bool }
struct ViolenceFacts { actor, patient, instrument: Option<Thing>, material: Option<Thing>, place, scene, witnesses,
  at_war_with_victim: bool, self_defence: bool, sentence: bool /*execution by lawful sentence*/ }
```

### 3.2 Class table (from classes.json; embed verbatim)

Delegate-only classes (first matching rule wins; "fight:X" = fight-engine move key X, else world/link verb):

| cls | delegates | met | offence | sig |
|---|---|---|---|---|
| attack | fight→fight:strike(enemy); always→world "strike"(person). plan: move_self before (skipped if dist<=reach), strike | Fight | struck | figure, loud, threat |
| strike | same as attack, no approach step | Fight | struck | same |
| grab | fight→fight:grab; always→world grab | Wrestle | struck | figure, normal, threat |
| shove | fight→fight:shove; always→world push | Wrestle | struck | |
| restrain | fight→fight:keep; always→world hold | Wrestle | struck | |
| wrestle | always→world wrestle | Wrestle | — | |
| drag_off | fight→fight:drag; always→world drag-out | Drag | abducted | figure, normal |
| surrender | fight→fight:surrender(none); always→world surrender | Rest | — | figure, loud |
| flee | fight→fight:flee; always→world run | Run14.5 | — | motion, normal |
| pursue | always→link pursue(person) | Run14.5 | — | motion, normal, threat |
| breakthrough | fight→fight:breach(place) (no outside-fight fallback; decompose uses last delegate) | Run14.5 | — | motion, loud |
| threaten | always→link intimidate | Rest | insulted | figure, loud, threat |
| defend | fight→fight:hold | FightLight | — | figure |
| hide | always→world hide | Rest | — | motion |
| break_door | always→world kick-door(door) | Fight | trespass | figure, shout |

Native classes:

| cls | exec | needs | delegates (checked first) | check (skill/diff/versus/resist_diff) | work | met (resisted) | proc | trace | offence | offer |
|---|---|---|---|---|---|---|---|---|---|---|
| beat | beat | contact, alive_patient | fight_resisting→fight:strike | blow | round×1 | Fight | yes | blood@place/bleeding, scuffle@place/always, bruises@patient/wound | struck (wounded if wound) | helpless |
| choke | choke | contact, alive_patient, hands, jaws_ok | — | grip wrestling/easy/vs wrestling/hard | round×1 | Wrestle | yes | neck_marks@patient/success, scuffle/resisted | wounded | held |
| bind | bind | contact, hands2 | captive_held→link "bind prisoner" | craft craft/easy/vs wrestling/very_hard | manual×bind_wrists_n(20; legs:12) | Cooking (Wrestle) | yes | rope_marks@patient/success, scuffle/resisted | confined | helpless |
| gag | gag | contact, hands | — | craft/easy/vs/hard | manual×8 | Cooking (Wrestle) | no | — | confined | helpless |
| blindfold | blindfold | contact, hands | — | craft/routine/vs/hard | manual×6 | Cooking (Wrestle) | no | — | confined | helpless |
| disarm | take(weapons) | contact, hands | captive_held→link "disarm prisoner"; fight_resisting→fight:wrest(item) | grip wrestling/routine/vs/hard | manual×2 | Wrestle | no | scuffle/resisted | robbed (skip if captive held) | armed |
| rob | take(things) | contact, hands | fight_resisting→fight:wrest | grip/routine/vs/hard | manual×12 | Wrestle | no | scuffle/resisted | robbed | helpless |
| capture | capture | contact, alive_patient | captive_asked→link "take prisoner"; fight_resisting→fight:grab | grip/routine/vs/very_hard | manual×3 | Wrestle | no | scuffle/resisted | abducted (skip at war) | helpless |
| guard | plain_ok | — | captive_held→link "guard prisoner" | none | round×1 | Rest | yes | — | — | always |
| torture | torture | contact, hands, alive_patient, patient_feels | — | blow | round×1 | FightLight | yes | blood/bleeding, bruises/wound | tortured | helpless_resist_free |
| execute | execute | contact, alive_patient | fight_resisting→fight:strike; resisting→world strike | blow | round×1 | Fight | yes | blood/bleeding | killed (skip if sentence) | helpless |
| stun | stun | contact, alive_patient | fight_resisting→fight:strike; resisting→world strike | blow | round×1 | Fight | no | blood/bleeding | struck/wounded | helpless |
| poison | poison | hands, not_water | — | sneak stealth/average | manual×4 | Rest | no | poison_smell@material/success | wounded | toxic |
| ambush | ambush | — | — | sneak stealth/average | round×1 | Rest | yes | lair@place/always | — | always |
| lock_in | lock_in | hands | — | push wrestling/routine/vs/hard | door×1 | Walk (Wrestle) | no | scuffle/resisted | confined (skip if captive held) | door |
| shield | plain_ok | — | fight→fight:cover(ally_up) | none | step×2 | Walk | yes | — | — | always |
| break_barrier | break_barrier | contact | — | force | round×1 | Fight | yes | splinters@place/success | trespass (skip if own) | barrier |
| break_free | break_free | — | — | grip wrestling/average/vs wrestling; bonds: craft/hard | round×1 | Wrestle | yes | — | — | restrained |

Signatures of native classes: beat (figure, loud, victim shout, threat); choke (figure, low, threat); bind (figure, whisper, victim shout);
gag/blindfold (figure, whisper); disarm (figure, normal, threat); rob (figure, normal, victim shout, threat); capture (figure, loud, threat);
guard/shield (figure); torture (figure, normal, victim shout, threat); execute (figure, loud, victim shout, threat); stun (figure, loud, threat);
poison (detail); ambush (motion); lock_in (figure, loud); break_barrier (figure, shout); break_free (figure, normal).

Plans (prim steps, before/during/after) are in classes.json; e.g. bind = grasp(patient) / attach(patient, instrument, destination) /
transfer_possession(instrument→patient); poison = grasp(instrument)/mix(instrument, material)/release(instrument);
ambush = move_self(place), posture(low) / wait(patient), perceive(patient) / strike(patient, instrument).
Load-time validation (port as a build-time test): every prim ∈ PRIMS, every step role ∈ ROLES∪{actor}, every need ∈ NEEDS,
every delegate.when ∈ CONDS and path ∈ {fight, world, link}, every class has native or delegate, one class per verb.

Constants (consts.json) — embed:
- contact_m = 1.0 m (arm ≈0.7 m + lean) [estimate]. Default reach if actor.reach_m absent.
- work counts (manual movements, ≈1 s each): bind_wrists_n=20 (a compliant person is tied in 15–30 s [estimate]), bind_legs_n=12,
  gag_n=8, blindfold_n=6, take_n=2, rob_n=12, capture_n=3, poison_n=4.
- resist_mult = 2.0 (resistance doubles *manual* work).
- vent_by_degree (fraction of breath left to choked victim, by check degree): {3:0.0, 2:0.05, 1:0.2, -1:0.7, -2:1.0, -3:1.0, -4:1.0};
  vent_one_hand_add = 0.25; vent_ligature = 0.0.
- helpless_advantage = 1 (one step of attack advantage vs motionless target).
- torture_aims = [left_arm, right_arm, left_leg, right_leg]; execute_aims = {cut: neck, pierce: chest, blunt: head}; stun_aim = head.
- kick_mult = 4.0 (kick/shoulder vs arm pulling force: untrained straight kick peak ≈1.5–2.5 kN [estimate]).
- tool_mult = {lever: 2.0, heavy: 2.5, edge: 1.5}.
- break_mean_n = 2008.6 N, break_sd_n = 284.8 N: straight kick 2008.6 ± 284.8 N [review source, not door-specific; ± read as SD]
  (PLACES_SOURCES_2026-11-30 §4). Only the *relative* spread is used.
- fade_min (minutes a trace stays detectable) by env {indoor, dry, rain, snow, water}:
  blood {20160, 4320, 60, 1440, 1}; scuffle {240, 720, 120, 2880, 1}; splinters {43200, 20160, 10080, 2880, 60};
  poison_smell {120, 60, 20, 60, 1}; lair {120, 1440, 360, 2880, 1}; body-traces: neck_marks 4320, rope_marks 1440, bruises 10080.
- sneak_difficulty = {dark: easy, cover: average, open: hard, watched: very_hard}; dark_lux = 5.0 lx (twilight 3–10 lx).
- props: name→property lexicon (cordage, cloth, toxic, edible, lever, heavy, edge, weapon) and weapon_of (thing name→fight weapon id:
  knife, sword, spear, club; axe counts as club), barrier_words (door, gate, window, shutter, fence_wattle, fence_board, palisade,
  wall_log, bars, ice). **In Rust these become item-material properties on the item definition (items spec), not name lookups.**

### 3.3 Algorithms

3.3.1 helpless(p) = p.alive==false || conscious==false || asleep || bound || captive∈{Asked,Held} || consent || !held_by.is_empty().
resisting(p) = p present && kind∈{Person,Beast} && !helpless(p).

3.3.2 Delegate condition (scene fight flag ANDed with patient.in_fight, default true):
always→true; fight→fight; resisting→resisting(p); fight_resisting→fight&&resisting; captive_asked/held→p.captive==Asked/Held;
armed_resisting→!p.armed.empty() && resisting. delegate_of = first rule (in data order) whose condition holds.

3.3.3 decompose(frame, facts): if delegate_of is Some, or class has no native executor → single step
`Delegate{path, verb, key, target = patient ∨ recipient, target_kind}` (if none matched, use the *last* delegate rule).
Else the native plan sorted by at (before<during<after, stable); a `move_self` *before* step is skipped when patient.dist_m ≤ reach
(reach = actor.reach_m ∨ contact_m).

3.3.4 judge(frame, facts) — first refusal wins; refusals are only *physical impossibility*; society never forbids, it **qualifies**:
1. class needs patient and frame has none → no_patient.
2. actor dead/unconscious/asleep → actor_out.
3. delegate_of Some → ok, delegate = it (no further checks; the delegate's handler judges). Non-native → ok with last delegate.
4. actor.spent && met ∉ {Rest, Walk} → actor_spent.
5. not_water && actor.in_water → in_water.
6. hands2 && hands_free<2 → no_hands (beast: no_hands_kind). hands && hands_free<1 && !(jaws_ok && actor.jaws) → same.
7. patient set: present==false → unreachable; alive_patient && dead → patient_dead; patient_feels && unconscious → patient_numb.
8. per-class things: bind needs cordage (instrument prop or any held/owned) → no_cord; blindfold needs cloth → no_cloth;
   poison needs toxic → no_poison and a vehicle (frame.material or facts.material.name) → no_vehicle; disarm needs patient.armed → unarmed;
   rob needs patient.things or armed → empty_handed; break_free: if !(bound||held_by): if !blind → not_restrained; if hands_free<1 → no_hands;
   break_barrier: patient.kind ∉ doorkinds∪{barrier} → no_barrier; state==open → barrier_open;
   lock_in: place.door None → no_door; !lockable && no lever → no_lock; key_ok==false && no lever → no_key.
9. ok, quals = [law_event(frame,facts)] if Some.
Approach is a plan step, never a refusal.

3.3.5 law_event(frame, facts, wounded, dead): kind = offence; if wounded && offence_wound → offence_wound; if dead && patient → Killed.
Return None if no kind, or skip flags: skip_captive && captive==Held; skip_war && at_war_with_victim; skip_sentence && sentence;
skip_own && patient.owner ∈ {None, actor}. victim = patient.owner if patient is door/barrier/item, else patient;
for poison victim = material.owner ∨ patient. Event {kind, actor, victim, at_war_with_victim?, self_defence?, order: sentence?}
→ consumed by society.law.qualify (spec law).

3.3.6 check_spec: kind from class; if skill: difficulty = resisting ? (resist_difficulty ∨ difficulty) : difficulty;
if resisting && versus → versus_skill. Sneak: difficulty = watched if any witness.sees; else dark if lux<5; else cover/open by place.cover.
break_free when actor.bound → skill=bonds_skill (craft), difficulty=bonds_difficulty (hard), no versus.

3.3.7 cost: seconds = n × unit_s × mult, for the unit Round also / max(0.05, pace) (DECISIONS 64), rounded to 0.01 s.
unit_s comes from the port `BodyTiming` (s01 4.1) for the actor's body: Manual = body.timing("take") (~1 s), Door = timing("close door")+timing("key in lock"), Round = ROUND_S (fight round),
Step = timing("step"). Missing unit_s (the port gave None) → gap `timing`, the act does nothing. mult = resist_mult(2.0) if resisting and unit==Manual else 1.
bind with manner legs → n = bind_legs_n. met_key = met_resisted if resisting && present else met.
process = class.process || (scene.step_s set && seconds > step_s) → the action spans ticks (continuing process).

3.3.8 signature: copy class sig; drop victim_sound if patient gagged/unconscious/dead; manner "quiet" downgrades normal/loud → low.

3.3.9 offer_ok(cls, actor, p) — action menu filter ("what may I do"): Never→false; Always→true; Helpless→helpless(p)&&alive;
HelplessResistFree→helpless&&conscious&&alive; Held→actor∈p.held_by || helpless; Armed→armed&&helpless;
Restrained→actor.bound||held_by||blind; Door|Barrier|Toxic→true (context-filtered by caller).

3.3.10 Executors (kit = ports into physics/body/space + dice; every roll key =
`["acts","violence",cls,actor,patient|"",round(seconds*1000),n,tag]` → outcome is a pure function of world state + seed):
- contest_then(spec): if versus_skill: force_vs_force(actor, patient) (physics) → versus_won; lost → degree = a_check.degree ∨ −1, stop.
  then if skill: check(actor, skill, difficulty, modifier) → degree. Missing sheet → Gap(sheet).
- blow(aim, weapon): weapon = wielded ∨ fist; armour of patient; advantage = helpless_advantage(1) if helpless else 0;
  body.injury.strike_wound(...) → wound, striker_wound (self-injury e.g. knuckles on armour → actor wound, NOT counted as "wounded" offence);
  bleeding = wound.bleed_ml_min>0; vital_status(patient) dead→dead, unconscious|dying→out.
- beat: blow(None). torture: blow(uniform pick of torture_aims via dice roll 1..4). stun: blow(head).
- execute: manner hang/rope → choke with ligature=true; else blow(execute_aims[weapon.kind] ∨ head).
- choke: patient unconscious but alive → {degree 3, vent 0, out}. Else contest_then; vent = vent_by_degree[degree];
  ligature (cordage instrument or manner rope) && vent<1 → vent=min(vent, 0.0); else non-beast with hands_free<2 → vent=min(1, vent+0.25);
  versus lost → vent=1.0. Then body.asphyxia integrates unconsciousness/death over ticks.
- tie(prop) for bind(cordage)/gag(cloth if any cloth held else cordage; fallback "hand")/blindfold(cloth): pick instrument with prop
  or first held/owned with prop; contest_then.
- take (disarm/rob): pool = patient.armed (weapons) or [named material] ∨ armed+things; if resisting: contest_then, abort on loss, hands=min(hands,1).
  disarm takes first max(1,hands) weapons; rob takes all of pool.
- capture: resisting → contest_then, else ok.
- quiet (poison/ambush): for each witness that sees (sorted by id): physics.stealth_vs_attention(actor, witness, active=guarding);
  first result's hide degree is the degree; detected → detected_by. No seeing witness → own stealth check (fail = spilled/dropped).
- lock_in: door missing → Gap(door). patient not beyond && resisting → contest (push in). close if open; lock with actor keys
  (space.doors.door_act); if still not locked and actor has lever → state=Locked ("propped from outside"). ok = locked; held = !ok.
- break_barrier: F = effective_force_n(actor) × kick_mult × max(tool_mult over instrument props, 1.0) × (1 + √3·sd/mean·(2u−1)),
  u = (roll(1..1000) − 0.5)/1000. √3·284.8/2008.6 = 0.2456 — half-width of a uniform with the measured relative SD.
  Doors/gates/windows: space.doors.door_act(door, "break", force) decides vs the door's own strength; strength unset → Gap(strength_unset, missing names
  e.g. doors.strength.wood_g, doors.strength.screws, glass_m, glass_strength). Other barriers: opened = F ≥ patient.strength_n; missing → Gap.
- break_free: blind only → ok (remove blindfold with free hands); bound → check(bonds_skill, bound_firm ? hard : average);
  held_by → force_vs_force vs first holder: win → degree 2 else −1.
Gaps are *data holes*, reported to the world's gap log, the action does nothing (not a failure roll).

3.3.11 Outcome. result_of(res): dead > out > resisted(versus_won false) > held > by degree: None→ok/fail by res.ok; ≥2 ok; 1 partial; ≤−3 fumble; else fail;
ok/partial with detected_by → seen.
Effects (generic effect record `{who, what, key, delta}`):
- each wound → (patient, Wound); each self_wound → (actor, Wound).
- state effects, "good" = result ∈ {ok, partial, seen, out, dead}: bind→patient.bound{by, with, firm = result==ok, legs};
  gag→gagged; blindfold→blind; choke (vent<1)→patient.airway{by, vent, seconds} + actor grabs patient; capture→captive{captor, held} + grab;
  guard→actor.guarding{target}; shield→actor.covering{ward}; ambush→actor.ambush{target, place, hidden = ok|partial, seen_by};
  poison→(material owner ∨ actor).tainted{thing, substance, by}; break_free (ok|partial)→actor.freed{from, bonds, blind}.
- took items → item transfer patient→actor. door → door state change. each detector → known "saw.<cls>.<actor>".
- traces: per class rule; when=success requires good result; resisted requires resisting||result==resisted; wound/bleeding on res flags.
  Target: patient→body env, material→place env, place. fade_min(kind, env) = row[env] ∨ row[body] ∨ row[dry] ∨ 60.
- signal (signature for perception), time (seconds), process {cls, actor, patient, seconds, met_key} if cost.process && result ∉ {dead, fumble}
  && !(cls∈{choke,stun} && result==out).
- law: if result ∉ {fail,fumble} or cls ∈ {beat, torture, execute, choke, stun}: ev = law_event(wounded=!wounds.empty, dead);
  include if result ∉ {fail,fumble} or wounds present.

### 3.4 Tests worth porting
Every class has native or delegate; taxonomy ⊇ the 22 listed in test; bind w/o rope (unconscious victim) → no_cord; bind with rope (asleep victim) ok,
quals[0]=confined; captive held → delegate "bind prisoner"; attack in fight → fight:strike; execute free victim → delegate strike;
execute bound + sentence → no quals; choke dead → patient_dead; beast (hands 0, jaws) can choke but bind → no_hands_kind;
torture unconscious → patient_numb; poison without toxin → no_poison, with toxin+bread owned by b → ok;
resisting bind cost > calm; lock_in seconds == close_door+key_in_lock (only door-unit class); guard → process;
executor determinism (same seed, same result); disarm asleep armed=[knife] → took=[knife];
break_barrier: strength = F·0.99 → broken, F·1.01 → held; missing strength → exact Gap; shove spread over all 1000 roll values:
mean = eff_force×4 (1e-6), sd/mean = 284.8/2008.6·√(1−1/1000²) (1e-9). Self-wound: striker wound is effect on actor, absent with no armour,
does not upgrade offence to "wounded".


## 4. Family: motion (sim/acts/fam_motion*.py)

Scope: moving oneself and loads, for humans and beasts with one pipeline: walk, run, approach, retreat, travel, swim, dive,
climb_over, carry, pull_out (all **delegated** to the body/locomotion layer), and the 21 **own** classes: crawl, sneak, climb,
climb_down, jump, ford, drag, roll, push, lift, load, unload, mount, dismount, ride, drive, row, sail, lead, follow, fly.
Plus sidestep, turn, crouch (delegated). Pure: (frame, facts) → judge / check_spec / cost / outcome effects.
Data: sim/acts/data/motion/{classes.json (classes), rates.json (reference numbers, embed), lemmas.json + names.json (Russian
lemma→class parse tables — drop)}.

### 4.1 Data model
```rust
enum MotionCls { Walk, Run, Approach, Retreat, Travel, Swim, Dive, ClimbOver, Carry, PullOut, Sidestep, Turn, Crouch, // delegated
  Crawl, Sneak, Climb, ClimbDown, Jump, Ford, Drag, Roll, Push, Lift, Load, Unload, Mount, Dismount, Ride, Drive, Row, Sail,
  Lead, Follow, Fly }                                                                             // own
enum EntKind { Person, Beast, Thing, Zone, Exit, Place }
struct EntRef { kind: EntKind, id: EntityId }
enum MotionManner { Away, Toward, Up, Down, Stealth, Fast, Slow }
struct MotionFrame { cls, actor, patient, instrument, material, source, destination, recipient, place: Option<EntRef>,
                     manner: Option<MotionManner>, amount: Option<f32 /*metres*/> }
struct MotionClass {
  prims: Vec<(Primitive, Phase, Params)>, roles: Map<Role, Vec<EntKind>> /*allowed kinds*/,
  delegate: DelegateMap /* keys: any | place (in-scene graph move) | world_place (overworld travel) | toward | away | person | pick_up */,
  needs: MotionNeeds, pace: PaceKind, mode: Option<LocoMode>, met: MetKey, met_proxy: bool,
  skill: Option<SkillId>, difficulty: Option<Difficulty>, difficulty_by: Option<DiffBy>, skill_proxy: bool,
  trace: Option<MotionTrace>, process: bool, sig: MotionSig, seconds_key: Option<..>, vehicle_mode: Option<..>, verbnet: &str }
struct MotionNeeds { legs, awake, limbs_any, hands: u8, ability: Option<Ability /*run|swim|fly*/>, medium: Vec<Land|Water>,
  not_posture: Vec<Posture>, riding, elevated, patient, sees_patient, reach_patient, patient_tags_any, target_tags_any,
  dest_tags_any, patient_in_source, mount, vehicle: Option<Cart|Boat>, draft, boat_in_water, boat_tags_any, water_path, wind }
enum PaceKind { Loco, Crawl, Sneak, Climb, Jump, Wade, Drag, Roll, Push, Lift, Fixed, Mount, Vehicle, Row, Sail, Lead, Follow, Fly, Delegate }
enum DiffBy { ClimbSurface, JumpMargin, FordFlow, WaterFlow, Wind, MountTemper }
struct MotionSig { sight: SightKey, sound: SoundKey, loud: u8 /*0..3*/, stealth: bool, low: bool }
enum MotionTrace { Footprints, FootprintsDeep, FootprintsLight, CrawlMarks, Scuffs, Landing, WetPrints, DragFurrow, DragMarks,
                   RollTrack, Hoofprints, WheelRuts, Wake }
```
Facts:
```rust
struct MotionActor { id, beast, alive, conscious, asleep, posture, hands: u8 /*free*/, hands_max: u8, hand_fn: f32 /*0..1*/, legs: bool,
  view: BodyView, mass_kg, height_m, load_kg, riding: Option<EntityId>, aboard: Option<EntityId>, elevated_m, in_water,
  wade_max_m, one_hand_kg, abilities: Set<Ability>, holds_oar, fly_ms: Option<f32>, xy }
struct MotionPlace { medium: Land|Water, indoors, surface: SurfaceKey, slope_deg, footing: Good|Poor|Ice, lux, wind_ms, rain_mm /*per h*/,
  water: { depth_m, flow_ms }, room_m /*run-up room*/ }
struct PerceivedEnt { kind, id, seen, dist_m, mass_kg, tags: Set<Tag>, height_m, gap_m, owner, temper: Tame|Known|Wild|Afraid|Hurt,
  view, depth_m, crossing_m, flow_ms, in_water, holder: Option<EntityId>, xy, size, draft: Option<EntityId> }
struct MotionFacts { actor, place, ents: BTreeMap<EntityId, PerceivedEnt> /* ONLY what the actor perceives */, step_s, g: Option<f32>,
  place_id, in_scene: bool, process: Option<ProcessState { done_m, total_m, cls, target }>, jump: Option<JumpCalc> }
```
Roles resolve only through `ents` with seen==true — this is the **perception filter**: an actor cannot act on what it does not perceive.

### 4.2 Class table (classes.json; embed)
| cls | delegate | needs | pace | MET key | skill / difficulty | trace | process | sig (loud) |
|---|---|---|---|---|---|---|---|---|
| walk | place→scene-graph go; world_place→travel; toward→approach; away→retreat | legs, land, awake | loco walk | walking | — | footprints | — | 1 |
| run | any→body run | legs, land, awake, ability run | loco run | run 9.7 km/h | athletics easy | footprints_deep | — | 2 |
| approach/retreat | any→body approach/retreat | legs, land, awake | loco walk | walking | — | footprints | — | 1 |
| travel | any→travel (transport) | awake | delegate | sedentary | — | — | — | 1 |
| swim/dive | any→body swim/dive | water, awake, ability swim | delegate | swimming | — | — | — | 1/2 |
| climb_over | any→body climb-over | hands 2, legs | delegate | arm work | climbing | scuffs | | 1 |
| carry | any→body carry | hands 1, legs | delegate | carry | — | footprints_deep | | 1 |
| pull_out | any→body pull-out | hands 1 | delegate | pull-out | — | drag_marks | | 2 |
| crawl | — | awake, land, limbs_any | crawl (posture lying) | walk 4.8 (proxy; Compendium has no crawl code, army crawl 5–8 MET) | — | crawl_marks | yes | 1, low |
| sneak | — | legs, awake, land | sneak | walk 3.2 | stealth average | footprints_light | yes | 0, stealth |
| climb | — | hands 2, awake, land, target tags any {climbable, tree, ladder, rope, rock, wall} | climb | carry-up 11 (proxy; Compendium 2011 #15535 rock climbing 8.0 MET) | climbing by surface | scuffs | yes | 1 |
| climb_down | — | hands 2, awake, elevated | climb | carry-up 7 (proxy) | climbing by surface | scuffs | yes | 1 |
| jump | — | legs, awake, not lying, land | jump | run 22.5 (sprint alias) | athletics by margin | landing | — | 2 |
| ford | — | legs, awake, water_path | wade | ford | athletics by h·v | wet_prints | yes | 2 |
| drag | — | hands 1, legs, patient | drag | dragging | — | drag_furrow | yes | 2 |
| roll | — | hands 1, legs, patient tags any {round, wheeled, barrel, log, wheel} | roll | dragging (proxy) | — | roll_track | yes | 2 |
| push | person→body push | hands 1, legs, patient | push | dragging | — | drag_furrow | yes | 2 |
| lift | pick_up→item pick-up (if mass ≤ one_hand_kg) | hands 1, patient | lift | lifting | — | — | — | 1 |
| load | — | hands 1, patient, dest tags any {container, vehicle, boat, cart, pack} | lift(load table) | lifting | — | — | — | 1 |
| unload | — | hands 1, patient, patient_in_source | lift(load table) | lifting | — | — | — | 1 |
| mount | — | hands 1, legs, mount | fixed mount_s | arm work | athletics(proxy) by temper | — | — | 1 |
| dismount | — | riding | fixed dismount_s | arm work | — | landing | — | 1 |
| ride | world_place→travel | riding | mount | arm work (proxy; Compendium #15370 horse walking 3.8 MET) | athletics(proxy) by temper | hoofprints | yes | 2 |
| drive | world_place→travel | hands 1, vehicle cart, draft, land | vehicle (cart) | sedentary | craft(proxy) easy | wheel_ruts | yes | 3 |
| row | — | hands 1, vehicle boat, boat_in_water | row | rowing | athletics(proxy) by water flow | wake | yes | 1 |
| sail | — | hands 1, boat in water, boat tag sail, wind | sail | arm work | craft(proxy) by wind | wake | yes | 1 |
| lead | place→scene-graph go | legs, patient, reach_patient | lead | walking | athletics(proxy) by temper | footprints | yes | 1 |
| follow | — | legs, patient, sees_patient | follow | walking | — | footprints | yes(always) | 1 |
| fly | — | ability fly | fly | run 9.7 (proxy) | — | — | yes | 1 |
| sidestep/turn/crouch | any→body ... | | | | | scuffs/—/— | | 1/0/0 |
Each class carries a VerbNet class id (e.g. run-51.3.2, carry-11.4, vehicle-51.4.1) — keep as metadata.

rates.json (embed; all sources kept):
- climb_ms (vertical m/s): ladder 0.35, tree 0.15, rope 0.2, rock 0.07, wall 0.06, climbable 0.12, ice 0.03 (ladder 0.3–0.5 m/s, Kines 2002 order of magnitude;
  amateur rock 3–6 m/min; rest [estimate]). Tag priority order: ladder, tree, rope, rock, wall, ice, climbable (first present wins).
- climb_difficulty: ladder routine, tree easy, climbable average, rope hard, rock hard, wall very_hard, ice extreme.
- jump: standing_of_height 1.15 (standing long jump ≈1.1–1.25× stature, GTO/Eurofit norms), takeoff_deg 20, takeoff_of_run 0.9
  (Hay 1993; Linthorne 2001), up_m 0.45 (CMJ 0.3–0.6 m, Bosco), margin_easy 0.6, margin_average 0.8, margin_hard 0.95, margin_max 1.15, seconds 1.5.
- ford: hv_safe 0.3, hv_limit 0.6, hv_swept 1.2 m²/s, ref_mass_kg 70 (danger at h·v > 0.6 m²/s for adults, Jonkman & Penning-Rowsell 2008;
  Abt et al. 1989: 0.7–2.1 for trained subjects; mass scaling [estimate]).
- rolling_crr by surface: floor 0.01, asphalt 0.015, road 0.02, soil 0.05, grass 0.08, mud 0.15, snow 0.1, ice 0.01, sand 0.3, bottom 0.2, stones 0.1
  (order-of-magnitude reference; cross-checked against Baker, *A Treatise on Roads and Pavements* (1903), table 8 §22 — sand 0.3 kept though 3× Baker's upper bound, ton unit unverified).
- sliding_mu (defined but UNUSED in Python; push uses body.carry.MU): floor 0.4, asphalt 0.6, road 0.6, soil 0.55, grass 0.45, mud 0.4, snow 0.12, ice 0.05, sand 0.6, bottom 0.5, stones 0.6.
- push_of_max_force 1.5 (whole-body push vs one-hand max force [estimate]).
- lift_seconds base 1.0 + 0.05/kg; load_seconds base 3.0 + 0.08/kg [estimate].
- mount: rider_frac_ok 0.2, rider_frac_max 0.3 (horse carries ≈20 % body mass without harm, Powell et al. 2008, J Equine Vet Sci; limit 25–30 %),
  mount_s 8, dismount_s 3, height_m 1.5 (fall height).
- mount_temper difficulty: tame easy, known routine, wild extreme, afraid very_hard, hurt hard. Person being led → routine.
- row.hands_frac 0.3 (no oars). sail: wind_frac 0.35, hull_ms 2.5 (hull speed 1.34·√LWL[ft] kn, Froude; 5 m boat ≈2.5 m/s), wind_min_ms 1.5,
  wind_hard_ms 10, wind_extreme_ms 15. water_flow difficulty thresholds m/s: easy ≤0.3, average ≤0.8, hard ≤1.5, very_hard ≤2.5, else extreme.
- follow.keep_m 4.0; lead.reach_m 1.5; sneak.kmh 3.2.
- trace_fade_h by surface: mud 72, snow 48, sand 24, soil 12, grass 6, floor 2, asphalt 1, road 4, ice 2, stones 1, bottom 0, water 0.05; rain divides by (1 + mm/h).
- trace_strength: footprints 0.5, footprints_deep 0.7, footprints_light 0.25, crawl_marks 0.6, scuffs 0.3, landing 0.5, wet_prints 0.6, drag_furrow 0.9,
  drag_marks 0.8, roll_track 0.7, hoofprints 0.8, wheel_ruts 1.0, wake 0.3.
- surface_fall (surface → body.injury stop-distance key): dry soil, dry_indoors wood, mud soil, snow snow, ice rock, shallow_water sand, rock rock, sand sand.

### 4.3 Algorithms
4.3.1 delegate_of: no delegate map → own. "any" → it. destination.kind==Place → (in_scene && has "place") ? place : world_place.
"person" and patient is Person → person. "pick_up" and patient Thing with mass ≤ actor.one_hand_kg → pick_up.
manner away or (source set and no destination) → away. destination set → toward. Delegated-only class → toward ∨ world_place ∨ place. else own.
decompose: delegate → one step; else prims sorted by (phase, index), manner copied into params.

4.3.2 judge → Ok or (reason, attempt) where attempt=true means time is spent ("couldn't lift"), false means not started. Order:
1. dead/unconscious → unconscious(false); awake-need && asleep → asleep(false); ability missing → species_cannot(false);
   legs-need && !legs && !riding → no_legs(true); limbs_any && !legs && hand_fn≤0 → no_legs(true);
   hands-need: hand_fn≤0 → no_hands(true); hands_max<need → species_cannot(false); hands<need → hands_busy(true);
   posture ∈ not_posture → lying(false); mount while riding → already_riding; riding-need && !riding → not_riding; elevated-need && elevated_m≤0 → not_high.
2. any role referenced but not perceived → not_visible(false); entity kind not allowed for role → unclear(false);
   patient-need && none → nothing(drag/roll/push/lift/load/unload) | no_target (false); patient==actor → self(false);
   patient_tags_any mismatch → wont_roll(true); target_tags_any mismatch → nothing_to_grip(attempt = target exists);
   dest_tags_any: no dest → nowhere(false), mismatch → nowhere(true); patient_in_source && patient.holder≠source → not_there(true);
   reach_patient && dist>1.5 → cant_reach(true); sees_patient && no patient → no_target;
   mount: instrument not Beast → no_beast; dist>1.5 → cant_reach(true); beast mass ≤0 or (rider+load) > 0.3·beast mass → beast_too_small(true);
   vehicle: none (instrument with tag, else actor.aboard entity with tag) → no_boat/no_cart; draft needed && !vehicle.draft → no_team(true);
   boat_in_water && !in_water → boat_on_land(true); boat_tags_any mismatch → no_sail(false).
3. medium: here = actor.in_water ? Water : place.medium; needed medium mismatch (except ford in water, or riding) → wrong_medium_water|land(false);
   water_path: ford zone = place|destination entity of kind Zone with depth>0, none → no_ford(false); depth ≥ wade_max_m → too_deep(true);
   wind need && wind_ms < 1.5 → no_wind(true).
Society never refuses (see society_flags).

4.3.3 check_spec (only if class has skill): base difficulty by difficulty_by:
- ClimbSurface: first tag in priority order → climb_difficulty, default average; +1 step if surface ice/snow or rain>0.
- JumpMargin: margin None → average; ≤0.6 easy; ≤0.8 average; ≤0.95 hard; else very_hard.
- FordFlow: hv = depth·flow·(70/mass_kg) (mass 0 → ∞); ≤0.3 routine; ≤0.6 average; else very_hard; +1 if footing poor|ice.
- WaterFlow: first threshold flow ≤ t; else extreme. Wind: ≥15 extreme, ≥10 hard, else average. MountTemper: as table; target Person → routine; unknown → extreme.
Extra harder steps: lux<1 (not sneak) +1; sneak on snow|ice|shallow_water +1; climb/jump/climb_down with load_kg > 0.25·mass +1.
Difficulty is an ordinal ladder (routine < easy < average < hard < very_hard < extreme); `harder(n)` moves n steps (physics check spec).

4.3.4 cost(frame, facts) → MotionCost{seconds: Option, speed_ms, metres: Option, up_m, met, process, refuse: Option<reason>, gap: Option<String>, jump}:
dist = first perceived role among destination, patient, place, source with dist_m (if source or manner away → None), else frame.amount.
pace_move(speed, metres): gap → gap; speed≤0 → refuse no_legs, seconds=step_s; metres None: if manner away or source or cls ∈ STEP_ON {row, sail, drive,
ride, fly, crawl, sneak} → move one tick (metres = speed·step_s, seconds = step_s), else gap "no dist_m"; else seconds = metres/speed, process = class.process && seconds>step_s.
Per pace:
- Loco: body.locomotion.speed_ms(view, mode, env{slope=tan(slope_deg), surface, lux, load_kg}).
- Crawl: locomotion speed with posture forced to lying.
- Sneak: min(walk speed, 3.2/3.6 m/s).
- Climb: rate from tag table (none → refuse nothing_to_grip); h = climb_down ? elevated_m : max(0, target.height_m − elevated_m) (height missing → gap);
  v = rate · clamp(hand_fn,0,1) · locomotion.load_speed_factor(mass, load). metres = h, up_m = h.
- Jump: g required (gap otherwise). standing = 1.15·height_m. running (if place.room_m ≥ 10) = v²·sin(2·20°)/g with v = 0.9·exertion.sprint_ms(view).
  reach = max. gap_m = target.gap_m ∨ dist_m ∨ 0. up = max(0, target.height − elevated); drop = manner≠up ? max(0, elevated − target.height) : 0.
  up_max = 0.45·9.80665/g. margin = max(gap_m/reach, up/up_max) (div by 0 → ∞). into = Water if target is Zone with depth>0.
  seconds 1.5; jump calc {margin, drop_m, into} is passed to check_spec and forced_degree.
- Wade: ford zone required (else refuse no_ford); speed = locomotion walk with depth_m; metres = zone.crossing_m ∨ dist.
- Drag: body.carry.drag_plan([view], kg, 0, env+medium land, metres ∨ 1) → impossible → refuse cant_move; else speed, met from plan.
- Roll / Push (force_move, coef = rolling_crr[surface] (default soil) or carry.MU[surface]): need_N = kg·g·(coef·cos θ + |sin θ|);
  can_N = 1.5 · body.hold.max_force_n(view); need>can → refuse cant_move; v = min(walk, P_mech/need) with
  P_mech = MET · VO2_PER_MET · mass/1000 · O2_KJ_PER_L · 1000/60 · GROSS_EFF (W) (constants in body.exertion spec).
- Lift/Load/Unload: limit = body.carry.carry_plan(view,0).limit_kg; kg>limit → refuse cant_lift; seconds = base + per_kg·kg.
- Fixed: seconds = mount.{mount_s|dismount_s}.
- Mount (ride): mount beast must have body view (gap otherwise); v = locomotion.speed_ms(beast_view, fast? run : walk, env with load_kg = rider mass).
- Vehicle (drive): needs g, cart mass>0, draft beast with mass>0 (all missing listed in one gap); total = cart + cargo (ents with holder==cart) + actor + load;
  v = space.transport.cart_speed_ms(beast_kg, total, crr, slope, g, beast_walk_speed) (None → refuse cant_move).
- Row: v = transport.speed_ms(boat); no oar (instrument tag oar or holds_oar) → ×0.3; × clamp(hand_fn).
- Sail: v = min(2.5, 0.35·wind_ms). Lead: min(own walk, led creature walk). Follow: metres = max(0, dist − 4.0); process always true.
- Fly: actor.fly_ms (species data) else gap.

4.3.5 forced_degree (physics overrides the roll): jump margin > 1.15 → −3; ford hv (mass-scaled) > 1.2 → −3.
progress_of(degree): None or ∈{3,2,1} → 1.0; −1 → 0.5; else 0.
4.3.6 outcome(frame, facts, degree, cost) — one tick:
if cost.metres: left = total − process.done_m; metres = min(left, speed·step_s·share); finished = left − metres ≤ 1e−6 && share>0;
seconds = finished ? min(step_s, metres/speed) : step_s; if process → effect process{done_m, total_m, finished, target}. Else finished = share>0.
Effects: time; posture after (crawl→prone; mount full→sit; dismount/lift/jump/climb_down finished → stand; ford degree≤−3 → swim);
move{cls, metres, target, manner, with, up_m, finished} if metres>0; mishaps at degree ≤ −3:
climb/climb_down → elevated 0, lying, fall wound {height = elevated + 0.5·up_m, surface}; jump → lying + (into water → in_water | drop>0 → fall wound);
mount/ride → riding None, lying, fall from 1.5 m; ford → in_water, swept; lift/load/unload/drag/roll/push → dropped item (+ back strain for lift/load);
row/sail → drift; lead → led creature broke free; drive → cart stuck; crawl/sneak/walk/run → fall prone.
Class effects: mount ok → riding=beast; dismount → riding None; lift ok → item at hand:actor; load ok → item at transport:<dest> (dest thing) or pack:<dest> (beast);
unload ok → item at place; climb finished → elevated_m = target height; climb_down finished → 0; follow → following=patient; lead → leading;
row/sail/drive → aboard=vehicle; ford → wet_to{depth_m}.
4.3.7 trace_of: kind from class; none if metres≤0 unless kind ∈ {landing, scuffs}; medium = water for wake else surface; fade_h = table (default soil)/(1+rain);
fade≤0 → none; strength table (default 0.5); footprints_light with degree ≤ −2 becomes 0.5. Record {kind, strength, fade_h, by, cls, surface, xy}.
4.3.8 signature: stealth classes on degree ≤ −1 → loud=1, sound "crack underfoot", stealth=false; mishap → loud = max(2, loud), sound fall-noise (splash for boats).
4.3.9 society_flags: for patient/instrument/destination that are Thing/Beast owned by someone else → use_of_others{role, what, owner, kind, cls};
lead/drag/push on a Person → force_on_person. Feeds society.law.qualify.
4.3.10 offer(facts) — action menu ranked by score desc, then verb, then target name; each row must pass judge:
zone with depth → ford 6; climbable-ish tags → climb 4; beast → mount 3, lead 3; person/beast → follow 2, sneak 2; loose thing: round-ish → roll 3,
mass > one_hand_kg → lift 2, drag 2; boat → row 5, sail 4; cart → drive 4; item inside a perceived holder → unload 1; exit or dry zone → crawl 1;
riding → dismount 2; elevated → climb_down 5; can fly → fly 3.
4.3.11 Roll seeds: check_key(parts) = 1 + crc32("|".join(parts)) mod 2³⁰ (stable; never language hash()).

### 4.4 Tests worth porting
Data closed (prims in set, sig has sight/sound/loud, trace in strength table); OWN ∪ DELEGATED = all; delegates: swim→body swim, dive, climb_over, carry, pull_out, travel;
plan phases sorted; frame rejects unknown class/role; climb judge: unconscious→(unconscious,false), hands 1→(hands_busy,true), hands_max 0→(species_cannot,false), unseen target→not_visible;
ford depth 2.0 → too_deep; no ford zone → no_ford; boat without sail → no_sail; sail at wind 0.2 → no_wind;
wild horse: judge OK, difficulty extreme (attempt, not refusal); roll someone's barrel → judge OK, flag use_of_others owner x;
forced: jump margin 2.0 → −3, 0.5 → None; ford depth 1.0 flow 2.0 (70 kg) → −3;
ford process: speed 0.5, total 20, step 6: degree 1 → 3.0 m unfinished; degree −1 → 1.5 m;
climb fall: degree −3 on dry outdoor → wound fall surface soil height>0; drag trace fade mud > dry > 0, rain < mud, row trace surface water, zero metres → none;
sneak sig degree 2 loud 0, degree −1 loud≥1 non-stealth; offer: ford first, includes mount/roll/climb/row, deterministic, no dismount when not riding;
cart: unloaded speed == DRAFT_STEP_MS, loaded (beast 500, cart 400, cargo 1500, actor 70) == cart_speed_ms(...), 0<loaded<unloaded;
missing cart mass/beast mass/beast/g → gap naming each; cargo 10000 kg → refuse cant_move, seconds=step_s, speed 0; check_key stable & distinct.


## 5. Family: knowledge (sim/acts/fam_knowledge*.py)

Scope: acts of knowing — literacy, marks/maps/pictures, counting, measuring, weighing, tallying days, observing, memorising, recalling,
studying things and tracks, learning/practising skills, verifying, translating, orienting, weather lore, telling time from the sky.
Core mechanic worth keeping: **the agent never receives the world's number**; it receives an *ordinal bucket estimate* on a fixed scale,
and an error lands in the **neighbouring bucket with the same confidence** — the world knows the truth, the mind holds an estimate.
Data: sim/acts/data/knowledge/{classes.json (classes + consts; embed), words.json (bucket scales — embed the *thresholds*, drop the Russian
labels or keep them as display-only i18n), props.json (thing-word → property; replace by item properties), feel.json (prose; drop)}.

### 5.1 Data model
```rust
enum KnowCls { Read, Write, Teach, TestSelf, // delegated: read→world "read", write→world "write"(args text/spec/tool), teach→world "teach", test_self→world "check"
  CopyText, ReadAloud, DrawSign, DrawMap, DrawPicture, Count, Reckon, Measure, Weigh, TallyDays, Observe, Memorize, Recall,
  StudyThing, StudyTrace, Learn, Practice, Verify, Translate, Orient, Forecast, TimeBySky }
enum Know { Copy, Aloud, Sign, Map, Picture, Count, Reckon, Measure, Weigh, Tally, Observe, Memorize, Recall, Study, Trace, Learn,
            Practice, Verify, Translate, Orient, Forecast, Time }
enum KNeed { Awake, Sight, Light, Hands, Fine, Speech, LiterateRead, LiterateWrite, Patient, PatientSeen, PatientReach, TextPatient,
  LangRead, ToolWriting, MarkTool, SurfaceWritable, SurfaceMark, Group, LiftPatient, PlacesKnown, TracesHere, Outdoor, Sky,
  TeacherOrText, SkillTopic, TwoLangs, Measurable, SayOrText }
enum WorkUnit { Fixed, Text /*per 400 chars*/, Count /*per item*/, Session /*clamped duration*/ }
enum KOffer { Never, Always, TextNear, SurfaceNear, GroupNear, ThingNear, HeldThing, TraceHere, PersonNear, Outdoor, SkillKnown, TallyOn }
struct KnowClass { cls, verbnet: &str, delegate: Option<..>, need, opt, bind: Vec<Role> /*parse binding order*/, plan, needs: Vec<KNeed>,
  check: CheckKind{None|Skill(skill or @topic, difficulty)|Delegate}, work_s: f32, unit: WorkUnit, met: MetKey /*walk|stand|hands|sit|...|@topic*/,
  know: Know, trace: Option<MarkKind>, sig, beast: bool /*usable by animals*/, sense: Option<Smell|Any>, offer: KOffer }
enum Skill { Melee, Archery, Firearms, Wrestling, Dodge, Parry, Stealth, Athletics, Climbing, Lockpicking, Surgery, Craft, Attention,
             Insight, Deception, Persuasion, Composure } // 17 skills, shared with physics/mind
struct KnowFacts {
  species: { hands: Option<u8>, fine: Option<bool>, speech: Option<bool>, beast: bool, nose: bool },
  body: { conscious, asleep, free_hands, tempo: f32, cold_hands, hurt_hands, lift_kg, vision: Option<f32 /*0..1*/> },
  entities: BTreeMap<Id, KEnt { kind, props: Set<Prop>, reach: bool, held: bool, mass_kg, size_m, dist_m, count, moving, state,
      text: bool, spec /*document kind e.g. signboard*/, lang, chars, owner, mine, marks: Vec<Mark> }>,
  place: { id, props /*ground|sand|snow|wall*/, lux_ok: Option<bool>, indoors },
  skills: Map<Skill, u8 /*0..100*/>,
  mind: { literacy: Option<Option<u8>> /*absent=unknown; Some(None)=writing doesn't exist in this world; 0..3*/,
          langs: Option<Vec<(Lang, LangLevel)>>, native: Lang, places: Vec<KnownPlace>, tally: Option<{notches, on}>,
          recent: Option<u32> /*fresh scene facts available to rehearse*/, recall_hits: Option<u32> },
  sky: Option<{ sun, stars, cloud: f32 }>, traces: Vec<TraceFact { id, kind, by, by_kind: Person|Beast|Self, age_min, fade_min, meaning, places }>,
  recipient: Option<{ id, present, seen, hears: Option<Words|Noise|None>, native, langs, skills }>, audience: Vec<..>,
  truth: { forecast: WeatherTrend, day_frac: f32, dest_dir: Option<u8 /*0..7 compass octant*/>, days },   // world truth, outcome-only
  step_s }
enum LangLevel { Native, Fluent, Daily, Words }
```

### 5.2 Class table (own classes; work_s, unit, met, check, needs)
| cls | know | needs | check | work_s/unit | met | offer | beast |
|---|---|---|---|---|---|---|---|
| copy_text | copy | awake, sight, light, hands, fine, patient, patient_seen, text_patient, literate_write, lang_read, tool_writing, surface_writable | craft easy | 600/text | sit | text_near | no |
| read_aloud | aloud | awake, sight, light, speech, patient, patient_seen, text_patient, literate_read, lang_read | none | 90/text | stand | text_near | no |
| draw_sign | sign | awake, hands, mark_tool, surface_mark | none | 30/fixed | hands | surface_near | no (trace mark) |
| draw_map | map | awake, sight, hands, fine, places_known, mark_tool, surface_mark | attention average | 900/fixed | sit | surface_near | no (trace map) |
| draw_picture | picture | awake, sight, hands, fine, mark_tool, surface_mark | craft average | 600/fixed | sit | surface_near | no |
| count | count | awake, patient, patient_seen, group | attention routine | 1.5/count | stand | group_near | no |
| reckon | reckon | awake | attention average | 60 | sit | never | no |
| measure | measure | awake, patient, patient_seen, patient_reach, measurable | attention easy | 20 | stand | thing_near | no |
| weigh | weigh | awake, hands, patient, patient_seen, patient_reach, lift_patient | attention average | 15 | hands | held_thing | no |
| tally_days | tally | awake | attention routine | 20 | hands | always | no (trace notch) |
| observe | observe | awake | attention average | 300/session | stand | always | yes (any sense) |
| memorize | memorize | awake | attention easy | 120/session | sit | always | yes |
| recall | recall | awake | attention easy | 10 | sit | never | yes |
| study_thing | study | awake, patient, patient_seen, patient_reach | attention easy | 60 | stand | thing_near | yes |
| study_trace | trace | awake, traces_here | attention hard | 120 | stand | trace_here | yes (smell) |
| learn | learn | awake, skill_topic, teacher_or_text | @topic average | 1800/session | stand | person_near | no |
| practice | practice | awake, skill_topic | @topic easy | 1800/session | @topic (skill_met) | skill_known | yes |
| verify | verify | awake, patient, patient_seen, patient_reach | attention routine | 30 | stand | thing_near | no |
| translate | translate | awake, say_or_text, two_langs | insight average | 60/text | stand | text_near | no |
| orient | orient | awake, outdoor | attention average | 60 | stand | outdoor | yes |
| forecast | forecast | awake, outdoor | attention hard | 60 | stand | outdoor | no |
| time_by_sky | time | awake, sight, outdoor, sky | attention easy | 20 | stand | outdoor | no |
Delegates: read (30/text), write (60), teach (600/session), test_self (30). skill_met: melee/wrestling/dodge/parry→fight; archery/firearms/attention/
deception/persuasion→stand; stealth/athletics→walk; climbing→dig; lockpicking/surgery/craft→hands; insight/composure→sit.
beast_skills (animals may practise): athletics, stealth, dodge, attention, wrestling, climbing.

Constants (embed): min_pace 0.2, cold_hands_pace 0.6, hurt_hands_pace 0.7, dark_mod −30, count_hard_at 12, count_very_hard_at 60 (mod −20/−40),
moving_mod −20, tool_bonus +15, no_tool_mod −15, lang_mod {native 0, fluent −5, daily −20, words −40}, cloud_mod −40 (×cloud 0..1),
trace_fresh 0.25, trace_old 0.75, trace_old_mod −30, nose_mod +30, text_unit_chars 400, teacher_gap 10, map_places_max 12,
copy_keep {rough 0.75, wrong 0.4}, session 60..14400 s, half_done 0.5, rare_skill_mod −10, literacy_reckon_mod +10, trace_default_fade_min 720,
count_exact_max 10, forecast_h 6, fade_mark_min {ground 720, sand 240, snow 360, wood 5 256 000 (~10 y), stone 52 560 000 (~100 y), paper 0 (=lives with the item), wall 525 600 (1 y)}.
All [own estimates]. Modifiers are percentile-style additive modifiers to the physics skill check (see physics/checks spec).

### 5.3 Algorithms
5.3.1 judge: delegated → ok/delegate. beast actor && class.beast==false → species_cannot. Then each need in data order; first failure wins;
the judge also **binds** found roles (instrument, destination, surface). Reasons & attempt flags (attempt=time spent):
awake: unconscious/asleep → body.down. sight: vision ≤0 → blind (unless beast with nose and class.sense ∈ {smell, any}). light: lux_ok false → place.dark.
hands: species hands<1 → species.cannot; free_hands<1 → body.no_hands. fine: species.fine false → species.cannot; hurt_hands → body.hurt. speech false → species.cannot.
literate_read: literacy None(world has no writing) → no_writing; literacy < required (2; signboard 1) → illiterate(attempt).
literate_write: no_writing; literacy<3 → cannot_write. patient missing → thing.none; not perceived → thing.not_seen;
patient_reach: !reach && !held → thing.no_reach (except measure with dist_m — pace it out). text_patient: lacks text prop → thing.unfit.
lang_read: text lang not among {native, fluent, daily} → foreign(attempt). tool_writing: instrument must have prop writing, else search reach (held first, then id order).
mark_tool/surface_mark → mark_pair: surface = given patient (must be reachable or a wall; props writable|notchable|hard|wall) or found writable|notchable
or a place surface prop ∈ {ground, sand, snow, wall} ("place:<p>"); none → no_material. Fitting tools: writable→writing; notchable/hard→sharp|writing;
wall→writing|sharp; ground/sand/snow→finger OK, or sharp/writing. surface_writable: destination writable and not already written, or found.
group: count<1 → not_group. lift_patient: scales present → bind; else mass>lift_kg → body.weak(attempt). measurable: no size_m and no dist_m → cannot_measure(attempt); bind ruler if found.
places_known empty → nothing_known(attempt). traces_here none (filtered to patient) → no_traces(attempt). outdoor: indoors → indoors.
sky: present but no sun and no stars → no_sky(attempt). teacher_or_text: visible recipient ok; or text patient (literacy ≥2); else no_teacher.
skill_topic: unknown → what_skill; beast and not beast_skill → species.cannot. two_langs: src/dst (text: text lang → recipient or own native; speech: own native → recipient native)
must each have some level → else foreign. say_or_text: needs recipient or topic or text patient → no_words.
quals (custom, not law): someone else's item (owner≠actor, !mine): reading/copying/translating its text → custom.private_text; marking it → custom.mark_on_other.
5.3.2 check_spec modifier sum: dark (lux_ok false) for observe/study/count/map/picture/verify/measure −30; count >60 −40, >12 −20, moving −20;
measure/weigh with ruler/scales +15 else −15; trace: old (age/fade > 0.75) −30, nose +30, dark w/o nose −30; orient/forecast/time: round(−40·cloud);
translate: worst lang_mod of the two languages; reckon with literacy ≥2 +10; learn without teacher −10.
5.3.3 cost: pace = tempo × (cold_hands 0.6) × (hurt_hands 0.7) [fine/hands classes only], floor 0.2. work: fixed=work_s; text = work_s·max(1, chars/400)
(chars from patient, else frame text/topic length); count = work_s·max(1, count); session = clamp(amount_s ∨ work_s, 60, 14400). seconds = work/pace (2 dp);
process = seconds > step_s.
5.3.4 grade(degree, fraction): degree None or ≥1 → ok; −1 rough; −2 wrong; ≤−3 fumble. If fraction<1: <0.5 → partial; else one step worse (ok→rough, rough→wrong).
shift (only for wrong) = −1 if roll even else +1 — deterministic error direction.
5.3.5 Bucket scales (upper bounds; last open). Store estimates as `Estimate{scale, bucket: u8, sure: Grade, source: Seen|Heard|Inferred|Guess}`:
- count: 1, 2, 3(–4), 6, 12, 30, 70, 150, 600, ∞; exact words for 1..10 only if exact (ok && degree≥2 && n≤10, or n≤3) and no shift.
- length (m): 0.05, 0.2, 0.5, 1, 2, 6, 20, 80, 300, 1500, ∞. length_fine (with ruler): 0.01, 0.03, 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1, 1.5, 2, 4, 6, 12, 20, 50, 100, 300, 1500, ∞.
- mass (kg): 0.05, 0.5, 2, 10, 30, 80, ∞. mass_fine (scales): 0.01, 0.05, 0.15, 0.5, 1, 2, 5, 10, 20, 30, 50, 80, ∞.
- day_parts (fraction of day from midnight): 0.0625 deep night, 0.1875 before dawn, 0.27 early morning, 0.42 morning, 0.54 noon, 0.70 afternoon, 0.80 evening, 0.90 late evening, ∞ night.
- compass octants N, NE, E, SE, S, SW, W, NW (index mod 8). Weather trends (ordered ring): storm, rain, snow, wind, fog, cold, warm, clear, same.
- trace freshness: age/fade ≤0.25 fresh, ≤0.75 recent, else old (fade ≤0 → fresh).
5.3.6 outcome effects by know (generic {who, what, key, delta}; what ∈ known|made|state|trace|skill|signal):
copy: fumble → destination spoiled; else made text{from, on, keep = ok 1 | rough 0.75 | wrong 0.4 | partial fraction, spec, lang} + destination written.
aloud: non-fumble → each hearer (recipient/audience whose hears ∈ {None, words}) known text:<id> (ok or rough), actor too.
sign/map/picture: fumble → spoil item surface; partial → nothing; else mark {kind, meaning=topic, by, quality}; map keeps places (first ≤12 known):
ok all, rough ⌈2n/3⌉ ((2n+2)//3), wrong ⌈n/2⌉ + flag wrong; trace {kind, on, place, by, fade_min by surface (writable→paper, notchable→wood, hard→stone, wall, ground, sand, snow), meaning, places}; item state marks.
count: ok-like → known count:<id> = bucket(count, n, shift). reckon → known inferred. measure/weigh: bucket (fine if ruler/scales), shift on wrong.
tally: no tally → start (notch 1); fumble → lost; else add = max(0, 1+shift_if_wrong); notch trace on surface unless "memory".
observe: non-partial → memory ledger.perceive{attention = ok 1.5 | rough 1.0 | wrong 0.6 | fumble 0.25}; ok/rough on patient → known props+state.
memorize: nothing recent and no patient → nothing; ok/rough → ledger.rehearse{scope scene, share 1.0/0.5}. recall: recall_hits 0 → nothing; ok/rough → rehearse{scope topic}.
study/verify: ok/rough → known props (≤3 for ok, 1 for rough), verify adds state & count; reading marks on it → known map places / mark meaning.
trace: newest-first by age; ok/rough → known trace:<id>; ok adds freshness, who (self/person/beast), meaning, places, by.
learn: teacher's skill ≤ mine + 10 → nothing; ok → skill mark +1 (growth applied at sleep by the mind spec) + known learned.
practice: ok → skill mark +1; fumble on physical skill (fight/walk/dig MET) → strain.
translate: ok-like → hearers know about (text:<id> or said:<actor>) with distorted = wrong.
orient: ok-like → known orient; with destination + truth.dest_dir → known dir = octant(dest_dir + shift). forecast: ok-like → known trend (wrong → neighbouring in ring).
time: ok-like → day part bucket(day_frac, shift). Beasts: feel key beast.<grade>. law events: none (knowledge is never an offence; only custom quals).

### 5.4 Tests worth porting
Taxonomy ⊇ 26 classes; plans use closed primitives; 17 skills match physics; copy finds pen + paper (bind instrument=pen, destination=pap);
missing pen → thing.no_tool, missing paper → thing.no_material, literacy 2 → cannot_write; draw sign with no tool outdoors → surface place:ground;
indoors wall without tool → thing.no_tool; weigh 90 kg sack w/o scales → body.weak attempt=true; beast copy → species.cannot, beast study_trace with paw trace → ok;
no sun/stars → no_sky; learn w/o skill → what_skill, w/o teacher → no_teacher; someone else's book → quals custom.private_text;
count 80 moving sheep → attention, modifier<0; long text cost > short and is process; cold hands slower; practice melee met=fight;
count 40, degree 1 vs degree −2 roll 71 → different buckets; measure 0.8 m with ruler degree 2 → length_fine bucket of 0.8;
copy → made text + destination written; map with 6 places: degree 1 keeps more than degree −2; weaker teacher (41 vs mine within 10) → learn.nothing, no skill effect;
forecast truth rain → rain; time day_frac 0.5 → noon bucket; grade(1,0.3)=partial, grade(1,0.7)=rough; tally start then notches 4 + 1 → exact 5; determinism.


## 6. Family: things_exchange (sim/acts/fam_things_exchange*.py)

Scope: handling physical things (take, put, put in, take out, open, close, lock, unlock, hide, search, tie, untie, break, discard,
pack, unpack, weigh, find) and exchange between people (give, gift, lend, borrow, return, buy, sell, haggle, pay, steal, appropriate,
share, barter). Operates on the item registry (spec items/space.items), doors (space.doors), person counters (cash, counted things),
obligations ledger (person.obligations) and exchange primitives (person.exchange).
Data: sim/acts/data/things_exchange/{classes.json (embed), properties.json (embed; container table → move into item definitions),
lexicon.json / ru_verbs.tsv / classes.tsv / legacy.tsv (Russian parsing; drop), feel.json (prose; drop)}.

### 6.1 Data model
```rust
enum ExCls { Take, Put, PutIn, TakeOut, Open, Close, Lock, Unlock, Hide, Search, Tie, Untie, Break, Discard, Pack, Unpack, Weigh,
             Give, Gift, Lend, Borrow, Return, Buy, Sell, Haggle, Pay, Steal, Find, Appropriate, Share, Barter }
enum ExEntity { Item(ItemId), Container(ItemId), Door(DoorId), Person(PersonId), Counted(GoodId) /*"thing:<name>"*/, Cash, OwnBag, Place(PlaceId) }
struct ExFrame { cls, actor, patient: Vec<ExEntity> /*pack takes many*/, instrument, material, source, destination,
                 recipient: Option<OneOrMany>, place, manner: Option<ExManner /*pick|cut|loud|consent|...*/>, amount: Option<u32> }
struct ContainerSpec { holds: Size, openable: bool, lockable: bool, starts_open: bool }
// table: chest medium/open/lock/closed; casket small/o/l/closed; jewel box small/o/l/closed; crate medium/o/-/closed; wardrobe large/o/l/closed;
// barrel medium/o/-/closed; basket medium/-/-/open; sack medium/o/-/open; satchel small/o/-/open; purse tiny/o/-/open; pot small/-/-/open;
// mug tiny/-/-/open; default container kind: small/o/-/open.
enum Size { Tiny, Small, Medium, Large, Huge }       // rank 0..4; unknown → 1
struct ExStore { open: Map<ItemId,bool>, locked: Map<ItemId,bool>, contents: Map<ItemId, BTreeSet<ItemId>>,
                 tied: Map<EntityId, Tie{ rope: ItemId, to, knot: u8 /*1..3*/, by }>, deals: Map<(buyer, other, good), u32 /*agreed price*/>,
                 stolen: Map<ItemId, {by, from, minute}>, known: BTreeSet<ItemId> /*actor-known items*/ }
// [NEW] In Rust, ExStore should not be a family-private blob: open/locked/contents/tied belong on the Item/Container component,
// deals on a Market/Relationship ledger, stolen on the item provenance, known on the agent's Memory.
struct ExFacts { actor, species: { hands, mouth: bool, fine, speech, trade }, awake, place, lux, inside: bool, wet: bool,
  reg: ItemRegistry, visible: Set<ItemId>, known: Set<ItemId>, present: Vec<PersonId>, awake_of: Map<PersonId,bool>,
  things: Map<PersonId, Map<GoodId,u32>>, cash: Map<PersonId,u32>, doors: Map<DoorId, Door>, keys: Set<KeyRef>, store: ExStore,
  prices: Map<GoodId, u32 /*settlement price*/>, obligations: ObligationStore, minute, manual: f32 /*>=1, body slowness*/,
  can_hold: Map<PersonId, Fn(mass, held_mass, grips)->(bool,reason)>, load_ok, foreign_locks: Set<..>, lock_owner, rent_place: bool,
  present_sellers: bool, ports: { detect(observer, tag)->bool, steal(item, victim)->StealResult, haggle(band, other, good)->HaggleResult } }
```
Item fields used (from items spec): id, spec (kind name), kind (food|text|light|clothing|container|rope|misc|tool|weapon|float|shield|money|armor),
at = "<slot>:<holder>" slots {hand, belt, sheath, bag, worn, back, place, transport}, owner, size, mass_kg, grips, hidden, state.

### 6.2 Class table (time base_s or body.timing key, MET, skill, society)
| cls | needs (pre, in order) | time | MET | skill (when) | offence (when) | delegate | sense |
|---|---|---|---|---|---|---|---|
| take | grasp, reach, holdable, not_in_others_hands, container_open | 1 s | hand work (lifting if any patient ≥15 kg) | — | — (taking ≠ theft) | — | sight |
| put | in_hand | 1 | hand | — | — | — | quiet |
| put_in | grasp, in_hand, reach_dest, container_open, fits | 2 | hand | — | — | — | quiet |
| take_out | grasp, reach, container_open, holdable, in_container | 2 | hand | — | — | — | quiet |
| open | grasp, reach, openable, not_locked | timing "open door" | hand | — | — | — | quiet |
| close | grasp, reach, openable, is_open | timing "close door" | hand | — | — | — | quiet |
| lock | fine, reach, lockable, is_closed, key_or_inside | timing "key in lock" (inside a door: "bolt") | hand | — | — | — | quiet |
| unlock | fine, reach, lockable, is_locked, key_or_pick | key in lock / bolt; pick_s 90 | hand | lockpicking hard (no key), +1 step in dark | trespass (foreign lock, no key) | — | quiet |
| hide | grasp, reach_or_hand, hide_spot | 4 (into own bag 2) | hand | stealth average contest (watched) | — | — | covert |
| search | (light_or_touch) | 60 (a person 20) | hand | attention average (always; person −1 step; dark +1) | insulted (person unwilling, awake, manner≠consent) | — | quiet |
| tie | hands2, fine, reach, rope | 20 | hand | craft easy | — | patient is person → society "bind prisoner" | — |
| untie | hands2, fine, reach, is_tied | 15 (cut 3) | hand | craft easy only if knot≥2 (+knot−1 steps); blade → cut, no roll | — | — | — |
| break | grasp, reach, not_broken | 5 | lifting | athletics by material | damaged (owner other) | door → body "kick door" | loud |
| discard | in_hand | 1 | hand | — | — | — | quiet |
| pack | hands2, reach, container_open, fits | 6 per item | hand | — | — | — | quiet |
| unpack | hands2, reach, not_locked, (not_tied) | 4 per item | hand | — | — | — | quiet |
| weigh | grasp, reach, liftable_or_scales | 3 (scales 20) | hand | — | — | — | — |
| give | grasp, have, recipient_here, recipient_can_take | 1.5 | hand | — | stole (giving someone else's as own) | — | — |
| gift | grasp, have, (own), recipient_here, recipient_can_take | 1.5 | hand | — | — | — | — |
| lend | grasp, have, (own), recipient_here, recipient_can_take; due 10080 min (7 d) | 10 | standing | — | — | — | — |
| borrow | speech, source_here | 30 | standing | — | — | — | speech |
| return | grasp, have, recipient_here, recipient_can_take | 1.5 | hand | — | — | — | — |
| buy | trade, source_here, price_known, cash_enough, seller_has, (seller_agrees) | 60 | standing | — | — | seller is the place & no sellers present → person "buy" (shop) | speech |
| sell | trade, have, recipient_here, price_known, (buyer_cash), (buyer_agrees) | 60 | standing | — | stole (selling foreign) | — | speech |
| haggle | speech, trade, recipient_here, price_known | 40 per round | standing | persuasion contest | — | — | speech |
| pay | grasp, trade, recipient_here, cash_enough, amount_known | 10 | hand | — | — | no recipient + renting place → person "pay rent" | quiet |
| steal | grasp, fine, reach, foreign, pocketable, container_open | 2 | hand | stealth contest (watched) | stole (always) | — | covert |
| find | (light_or_touch) | 30 | hand | attention average (if hidden) | — | — | quiet |
| appropriate | grasp, reach_or_hand, foreign_or_lost | 3 | hand | stealth average (watched) | stole (owner known) | — | covert |
| share | grasp, have, recipient_here, divisible | 5 per recipient | hand | — | — | — | speech |
| barter | grasp, trade, have, recipient_here, other_has, (buyer_agrees) | 60 | standing | — | — | — | speech |
Keys in parentheses are **declared but skipped** by Python's judge (see §11 bugs).

properties.json: ropes, blades, scales name lists (→ item tags rope/blade/scales); break_difficulty by kind: food routine, text routine, light easy,
clothing average, container average, rope hard, misc average, tool hard, weapon hard, float average, shield very_hard, money extreme, armor extreme;
break_spec overrides: mug routine, note/letter routine, phone easy, key very_hard, coin extreme, knife very_hard, pot very_hard;
size_steps tiny −1, small 0, medium +1, large +2, huge +3; pocket_sizes {tiny, small}; mouth_sizes {tiny, small, medium}; heavy_kg 15;
weight bands (kg upper bounds) hand-felt: 0.05, 0.5, 3, 15, 40, ∞; with scales: 0.02, 0.2, 1, 5, 20, ∞;
traces (fade minutes inside/outside/wet): debris 43200/10080/4320; disorder 4320/720/360; lock_scratches 129600/43200/20160; rope_bits 43200/4320/2880;
share_min_each 1. Difficulty ladder: routine, easy, average, hard, very_hard, extreme (shift clamps).

### 6.3 Algorithms
6.3.1 judge(frame, facts): unknown class → frame.unknown (attempt false, no time).
Delegate check first (patient_person, patient_door, seller_place: source ∈ {None, place} and no present sellers, no_recipient_rent).
roles gate: each needed role non-empty (frame.no_<role>); each role value must resolve to an entity (world.no_such) of an allowed kind
(container counts as item; own bag counts as container) → frame.wrong_<role>; item/container not **known** (visible ∪ known ∪ store.known ∪ carried)
→ sense.unseen (except search/find). Species gate: asleep → body.asleep; grasp/hands2/fine need hands>0 or mouth → species.no_grasp;
hands2 && hands<2 → species.no_hands; fine && (hands 0 or fine false) → species.no_fine; speech false → species.no_speech; trade false → species.no_trade.
Then pre keys in order (first failure; attempt = !reason.starts_with("frame.")):
reach: item at actor's place in slot place/transport, or on actor, or on a present person → else place.out_of_reach.
holdable: body.can_hold(mass, mass already in hands, total grips − 1) → body.cannot_hold; mouth-only species and size ∉ mouth_sizes → body.too_big_for_mouth.
not_in_others_hands: held/worn by another present person → thing.in_others_hands. container_open: holding container or target container locked → thing.locked.
in_hand → thing.not_in_hand. fits: bag refuses large/huge; container size_rank(item) ≤ rank(holds) else thing.does_not_fit; non-container → thing.not_container.
in_container: all items in source (bag: slot bag) → thing.not_inside. openable / not_locked / is_open (thing.already_closed) / lockable (thing.no_lock) /
is_closed (already locked → thing.already_locked) / key_or_inside (inside a door, or has key: key id, "key:<id>" or carried key item) → thing.no_key /
is_locked → thing.not_locked / key_or_pick (key or carried tool|weapon instrument) → thing.no_key. hide_spot: bag excludes large/huge, else huge → thing.too_big_to_hide.
rope (named rope reachable/carried, else first carried rope by id not itself a patient) → thing.no_rope. is_tied → thing.not_tied. not_broken → thing.already_broken.
liftable_or_scales: scales instrument OK; else every not-carried item must be holdable → body.cannot_lift.
have: cash ≥ amount (money.not_enough), counted ≥ amount (thing.not_have; share uses 1), item must be carried.
recipient_here/source_here: none → OK for pay/return/share else frame.no_person; not a present person → person.not_here; self → frame.self; asleep → person.cannot_take.
recipient_can_take: recipient can hold every item → else person.hands_full. price_known: price_of ≠ None → else trade.no_price.
cash_enough: actor cash ≥ (pay: amount; else price) → money.not_enough. amount_known: amount given or an open debt to recipient → else money.how_much.
seller_has / other_has: counter >0 or item held by them → trade.seller_has_none / trade.other_has_none.
foreign: counted/cash with no other source → frame.whose; item carried or owned by actor → thing.already_yours.
pocketable: on a present person: hand/worn → thing.in_others_hands, size ∉ {tiny, small} → thing.too_big; else must be reachable.
foreign_or_lost: all owner ≠ actor. divisible: ≥2 sharers (actor + recipients or all present) → else frame.no_person; items → thing.indivisible;
total (min(have, amount)) ≥ n·share_min_each.
ok → check = check_of, offences = offences_of.
6.3.2 price_of: explicit amount > agreed deal for (actor, other, good) > settlement price > None.
Price band (person.exchange): fair = settlement price; floor = max(1, round(fair·0.85)); ask = max(fair, round(fair·1.5)) in the act layer
(FLOOR_SHARE 0.85, OPEN_MARKUP 0.5: "bazaar haggling opens at 1.2–2× fair price, deal near it" [reference]).
person.exchange.price_at (full form): day = 1 + 0.03·(d100 − 50.5)/49.5; fair = price·day·unit; edge = clamp((seller_skill − buyer_skill)/100, −1, 1);
ask = fair·(1 + 0.5·(0.5 + 0.5·edge)); floor = fair·0.85; integers ≥1, ask ≥ fair, floor ≤ fair.
haggle (person.exchange): up to ROUNDS = 3 rounds; buyer's want starts at floor; cost = round(100·(ask − want)/max(1, ask − floor));
persuade(buyer→seller, grounds benefit weight 0.3 + 0.2·n); agreed → deal at want; cannot_communicate → stop; else want += (ask − want + 1) div 2.
Agreed price is stored in deals; haggle feel reports better = price < ask. Time = 40 s × rounds.
6.3.3 deal acceptance (buy/sell): if a price was named and band known: counter-party seller refuses price < floor; counter-party buyer refuses price > ask
(trade.refused). buyer cash < price·qty → money.not_enough (actor) / trade.buyer_poor. Counted goods via exchange.offer+accept (cash buyer→seller,
goods seller→buyer, stock checked); items: cash transfer + item to buyer's hand, owner = buyer.
6.3.4 check_of: unlock w/o key → lockpicking hard (+1 in dark lux<1), manner=pick; untie: blade instrument → manner cut, no roll; knot≥2 → craft easy + (knot−1);
break by material: break_spec[spec] ∨ break_difficulty[kind] ∨ average, + size_steps, −1 step with a carried tool/weapon; hide/appropriate: hidden items only (+1 dark);
watched/contest → contest (stealth vs observers); search on person −1 step.
6.3.5 offences_of(cls): always → victim = owner ∨ holding person ∨ person source; owner_other / owner_known / sells_foreign / gives_foreign_as_own (not return) →
owner ≠ actor; foreign_lock_no_key → lock_owner; person_unwilling (search a person). Kinds: stole, damaged, trespass, insulted → society.law.qualify.
6.3.6 cost(frame, n, failed): base = base_s or body.timing[key] (lock/unlock of a door from inside → "bolt"); overrides: unlock pick → 90; hide into bag → 2;
search a person → 20; untie cut → 3; weigh with scales → 20; per item/round/recipient × max(1, n); × max(1, manual), but not on body.timing (port `BodyTiming`, the actor's body; None → gap `timing`, the act does nothing; DECISIONS 64); failed → ×0.5;
refusal without attempt → 0 s. MET: class met, or met_heavy if any patient ≥15 kg.
6.3.7 run (outcome), roll(check) → degree 3..−3 from physics:
take: counted/cash → materialise n coin/good items into hand (counter −n); item → unpack from container (becomes visible, container opens), take; ownerless → owner=actor.
put_in: take into hand if needed, then into(dest): container opened, item put at place & hidden=true, added to contents, known. take_out: take each.
open (door → space.doors.door_act open; container: already_open → fail, else open, contents become known).
close (door close / slam if manner loud). lock/unlock: door via door_act with keys (+ the picked lock id); container toggles store.locked (lock also closes).
unlock with check: degree <1 → fail skill.lock_holds (degree ≤−3 leaves lock_scratches); degree 1 → success but scratches.
hide: detectors = ports.detect over awake present (all watchers if no port); covert; into container or item_act hide.
search: degree → found share {3:1, 2:1, 1:0.75, −1:0.4, −2..−4: 0}; box: opens, candidates = contents; place/person: hidden items there (+ person's bag)
not inside closed containers; found = first round(len·share) (sorted ids); filter by wanted patients (id or same spec name);
found → known effects; disorder trace unless searching a person.
tie: degree ≤ −2 → skill.knot_slips; knot = max(1, degree); rope moves with the tied item. untie: check degree<1 → skill.knot_tight; cut → rope broken + rope_bits trace; rope dropped.
break: degree <1 fail (≤−3 → actor wound hand_strain); else item broken, containers unlocked+open, debris trace.
discard: throw; owned → owner cleared, counter −1. pack: put_in all + optional tie closed with instrument. unpack: untie, take each, put down.
weigh: kg = item mass or MASS_KG[coin|good]·amount → weight band (scales or hand) — **an estimate bucket, not the number**.
find: search, then take the first wanted item now known and not carried; none → fail.
give/gift/lend/return (do_give): recipient = given ∨ owner ∨ creditor of that good; must be present. own = counted/cash or owner ∈ {"", actor};
keep_owner = hand_over/loan/return or not own (giving someone else's thing keeps the owner). gift && own → gift effect + social tie event ("gift", actor→beneficiary).
loan → obligations.add_debt(debtor=recipient, creditor=actor, good, amount, due = now + 10080 min, witnesses = watchers) → obligation effect.
return → settle open debts to that creditor for that good (partial pay allowed).
borrow: emits a request signal to the source (the other side decides later — [NEW] should feed their utility/obligation logic).
pay: recipient ∨ cash creditor; amount = given ∨ sum of open cash debts; transfer, settle. steal: per patient: from a present holder (or counted/cash) →
ports.steal (person.exchange.steal: hand/worn → detected; size ∉ {tiny, small} → detected; contest stealth_vs_attention with signal {distance 0.7 m,
size tiny 0.03 m / small 0.2 m, lux}); fail → steal.noticed or thing.too_big; success moves to thief's bag, hidden=false; else take & stow, detectors = detect.
Records store.stolen. appropriate: take & stow; ownerless → owner = actor; store.stolen. share: each = total div n_people transferred to each other sharer; even = remainder 0.
barter: hand over patient, receive material (counter 1 or item).
Result record: {ok, reason, degree, reg, store, doors, econ (money/thing counters), effects, obligations, traces, offences (kept on success or attempted failure),
ties, covert, detected, seconds, met, sense, feel key (drop), feel_args (drop), delegate}.

### 6.4 Tests worth porting
take ownerless knife → at hand:hero, owner hero, seconds>0; unseen far item → sense.unseen, visible but far → place.out_of_reach;
put_in knife → contents of chest; locked chest open → thing.locked; key elsewhere → unlock needs pick; search with degree 2 finds hidden knife + disorder trace;
break someone's cup degree −1 fails, degree 1 → broken + offence damaged; mouth-only species tie → species.no_hands; tie a person → delegate society bind prisoner;
open/close door & chest seconds = timing["open door"|"close door"] of the actor's body, whatever manual; lock/unlock from inside use "bolt", outside "key in lock";
pick = 90·manual; give 3 cash → econ hero −3; gift moves owner + tie; lend keeps owner + debt; pay debt 5 closes obligations;
steal unseen cup from place → detected [], offences [{stole, hero, olga}]; buy soap at named price 1 (< floor) → trade.refused;
share 9 cash among 3 → hero −6; determinism; unknown class → not ok, frame.unknown, attempt false, 0 s.


## 7. Family: talk_society (sim/acts/fam_talk_society*.py)

Scope: communication and social acts between agents — speaking forms (delegated to the speech/dialogue subsystem), greetings, gestures of
affection, persuasion, threats, oaths, permissions, judgement, marriage, hiring, exile, negotiation, duels, answering pending proposals.
The engine-relevant mechanics: **perception-gated delivery** (an act affects only those who perceived it at the right hearing level),
**relationship tie deltas** (close/trust/respect/grudge/fear), **society records** (oath, deal, truce, hire, marriage/betrothal, ban, verdict,
testimony, exile, duel, proposal), **pending proposals answered by agents**, and **law events**. No text is produced; the content of speech
(`topic`) is an opaque token for the engine.
Data: sim/acts/data/talk_society/{classes.json (45 classes + consts; embed), feel.json (prose; drop)}.

### 7.1 Data model
```rust
enum HearLevel { None, Noise, Voice, Words }  // ordinal (perception spec)
enum Understands { Full, Gist, Words, Foreign, None }
enum TalkCheck { None, Skill{skill, difficulty}, Opposed{skill, versus, difficulty}, Persuade{cost: u8}, Consent, Contact, Delegate }
enum TieScale { Close, Trust, Respect, Grudge, Fear }  // integer deltas on recipient's/witness's tie toward actor (social-ties spec)
struct TieDeltas(BTreeMap<TieScale, i32>);
enum OutKind { Ok, Fail, Fumble, Snub, Unwanted, At /*applies whenever reached*/ }
enum RecordKind { Request, Oath, Permit, Ban, Truce, Testimony, Verdict, Marriage, Betrothal, Hire, Dismiss, Exile, Deal, Duel, Obey, Refuse, Accept, Proposal }
struct TalkClass { cls, delegate: Option<SpeechVerb>, delegate_args: {mode?: question|answer|call, volume?}, need, opt, needs: Set<TNeed>,
  work_s: f32, met: MetKey, check: TalkCheck, sig: { sight?, sound?: speech|shout|call|laugh|sob|song, volume?: Whisper|Normal|Loud|Shout },
  ties: BTreeMap<OutKind, TieDeltas>, audience: Option<TieDeltas>, mood: Option<{p: i32}>, mood_recipient: Option<{p:i32}>,
  record: Option<RecordKind>, authority: bool, offence, offence_unwanted, offence_no_authority, offence_on_order,
  trace: Option<{kind: ScentTransfer|TearMarks, on: Actor|Both, fade: Wash|Dry}>, beast: Option<Primitive /*emit_sound|posture|groom*/>, offer: TOffer }
enum TNeed { Conscious, Speech, Voice, Air, Hands, Arms, Face, Move, Recipient, Near, Contact, SeesRecipient }
enum TOffer { Never, PersonNear, PendingToMe, Employs, Authority, Grieved, KinOrClose }
struct TalkFacts {
  actor: { id, conscious, speech: Option<f32 /*0..1 body speech ability*/>, voice, air, hands_free, arms, mobile, mouth, speaks /*species has language*/, held, reach_m },
  recipient: Option<{ id, present, dist_m, hears: Option<HearLevel>, sees, seen, understands, agent: bool /*has own will in scene → answers itself*/, close, trust, conscious, alive }>,
  audience: Vec<{ id, hears, sees }>, authority: Option<bool>, pending: Option<Pending{ id, cls, proposal, from, to, topic, authority }>,
  rite: bool /*a custom rite can be performed here*/, laws, pace, step_s, place }
```

### 7.2 Class table (embed classes.json)
Delegated to the speech subsystem (one delegate step; args): say, ask(question), answer(answer), whisper(volume whisper), shout(volume shout),
call(loud, call), meet(acquaint), lie(lie), gesture, nod, point, sign, order, promise. work_s: say/ask/answer 5, whisper 6, shout/call 3, meet 30,
lie 8, gesture 2, nod/point/sign 1, order 4, promise 10.

Own classes (work_s s, MET, check, ties by outcome, extras):
| cls | needs | work | check | ties (recipient→actor) | extras |
|---|---|---|---|---|---|
| greet | conscious, recipient, sees_recipient | 3 | none | ok close+1; snub respect−2 (unreachable, see bugs) | beast: posture; offer person_near |
| farewell | same | 4 | none | ok close+1 | |
| thank | conscious, recipient | 3 | none | ok close+2 trust+1 | |
| bow | conscious, move | 3 | none | ok respect+2 | beast posture; person_near |
| hug | conscious, arms, move, recipient, contact | 6 (hand work) | contact | ok close+4 trust+1; unwanted close−4 grudge+4 | trace scent_transfer both (wash); beast groom; kin_or_close |
| kiss | conscious, face, move, recipient, contact | 3 | contact | ok close+5; unwanted close−6 grudge+6 | offence_unwanted insulted; scent trace both |
| laugh | conscious, air | 4 | none | at grudge+3 respect−1 | mood +4 actor |
| cry | conscious | 90 (rest) | none | — | mood +3; trace tear_marks actor (dry); offer grieved |
| silence | conscious | 30 | none | ok close−2 grudge+2 | |
| request | conscious, speech, air, recipient | 20 | persuade cost 30 | ok close+1 | record request; person_near |
| oath | conscious, speech, air | 20 | none | ok trust+4 | record oath |
| permit | conscious, recipient | 3 | none | ok close+1 | record permit; authority |
| forbid | conscious, recipient | 3 | none | ok close−1 | record ban; authority |
| flatter | conscious, speech, air, recipient | 15 | opposed persuasion vs insight, average | ok close+3; fail trust−2; fumble trust−4 respect−3 | |
| comfort | conscious, recipient | 60 | skill persuasion easy | ok close+3 trust+1 | mood_recipient +5 |
| insult | conscious, recipient | 4 | none | ok close−6 grudge+8 respect−2 | audience respect−1; offence insulted |
| threaten | conscious, recipient | 5 | opposed persuasion vs composure, average | ok fear+10 close−4 grudge+4; fail grudge+4 respect−2 | beast posture |
| reconcile | conscious, recipient | 120 | persuade cost 40 | ok close+4 grudge−10 trust+2 | record truce |
| apologize | conscious, recipient | 15 | persuade cost 20 | ok grudge−6 close+1; fail respect−1 | |
| testify | conscious, speech, air | 300 | skill persuasion average | at grudge+6 | record testimony (credible = ok) |
| judge | conscious, speech | 1800 (sedentary) | skill insight hard | at respect+2 | record verdict (sound = ok); authority |
| marry | conscious, recipient | 60 | consent | ok close+10 trust+5; fail close−2 | record marriage (betrothal without rite) |
| hire | conscious, recipient | 300 | consent | ok trust+2 | record hire |
| dismiss | conscious, recipient | 60 | none | ok close−4 grudge+6 | record dismiss; authority; offer employs |
| exile | conscious, recipient | 30 | none | ok close−10 grudge+15 fear+4 | record exile; authority; offence_no_authority insulted |
| negotiate | conscious, speech, recipient | 600 | consent | ok trust+3 | record deal |
| challenge | conscious, recipient | 10 | consent | ok respect+2 grudge+2 | record duel |
| sing | conscious, voice, air | 120 | skill composure easy | ok close+1 | mood +3 |
| obey | conscious | 1 | none | ok trust+1 | record obey; offer pending_to_me |
| refuse | conscious | 2 | none | ok close−1 | record refuse; offence_on_order disobeyed |
| accept | conscious | 2 | none | ok close+2 trust+1 | record accept |
Consts: welcome_close 20, reach_m 0.8, min_pace 0.25, speech_pace_floor 0.25 (also whisper_m 1, fail_ties_share 0.5, persuade_trust_base 0,
audience_offence_min 1 — declared, unused).

### 7.3 Algorithms
7.3.1 judge: conscious need && unconscious → unconscious. "Wordy" class (plan contains say/command/declare/bind/permit) and actor.speaks==false →
beast mode if class has a beast primitive (plan replaced by that one primitive) else not_for_kind. air false → no_air(attempt); speech need && !beast && speech ≤0
→ no_words(attempt); voice false → no_voice(attempt); hands_free<1 → no_hands; arms<1 → no_arms; face && mouth false → no_face; move && !mobile → cannot_move;
named instrument not held → no_such_thing; recipient needed and absent, or present==false → no_recipient; sees_recipient && seen==false → not_seen;
contact && dist_m > reach (actor.reach_m ∨ 0.8) → too_far. Then hollow = class.authority && facts.authority==false; quals = [law_event].
7.3.2 law_event: kind = offence; hollow → offence_no_authority; unwanted → offence_unwanted; offence_on_order && pending.cls==order && pending.authority → it.
victim = recipient ∨ pending.from.
7.3.3 check modifier: understands gist −10, words/foreign −25; actor speech s<1 → −round(20·(1−s)). versus → versus_skill.
roll via ports: skill → check; opposed → actor check (subkey a) vs recipient check on versus skill (subkey p), versus_won = opposed(...).active_won;
persuade/consent → if recipient.agent: no roll (pending); else physics.social.persuade(actor, recipient, attitude{value = clamp(trust, −100, 100)},
ask{topic: "<cls>:<topic>", cost}, grounds) → agreed (cannot_communicate ⇒ false), new attitude state returned.
Roll key = subkey("acts", "talk_society", cls, actor, recipient, seconds).
7.3.4 cost: pace = facts.pace × (speech-need ? max(0.25, speech) : 1), floor 0.25; seconds = work_s/pace; process = seconds > step_s.
7.3.5 outcome: result = degree None or ≥1 → ok, ≤−3 fumble, else fail; opposed with versus lost → fail; persuade/consent: agent recipient → pending,
else agreed/refused; contact: unwanted = res.unwanted ∨ (recipient.close < 20) → unwanted|ok; hollow overrides.
Perception (_perceived): body_contact → always; sight-signature and recipient sees → yes; sound: hears None → yes; speech needs Words, other sounds need Voice;
else sees ∨ true. Not reached and class has sound → unheard.
Ties: if reached: pick ok/agreed→ok, fail/refused/hollow→fail, fumble→fumble (fallback fail), unwanted; pending → none. Apply ties[pick] and ties["at"] (unless unheard)
as effect tie{close,trust} + state tie_scale:<actor>:<scale> for the other scales (values rounded). Audience who perceived → audience deltas.
Mood: class.mood on actor if result ∈ {ok, fail, fumble}; mood_recipient on ok.
Record (if not hollow/unheard): base {kind, by, to, topic, amount?, about?}; pending → {kind: proposal, proposal: kind}; persuade/consent failed → none;
accept/refuse/obey need a pending item: accept creates the pending's proposal kind (marriage → betrothal without rite) by=pending.from, to=actor, answer_to;
refuse/obey → {kind, by actor, to pending.from, answer_to}. marriage without rite → betrothal; verdict.sound = ok; testimony.credible = ok.
oath/deal/truce/hire/marriage → effect obligation "society.<kind>"; others → state "society.<kind>".
Testimony/verdict/oath/exile → every perceiver (+recipient) learns known "said.<actor>.<kind>" {topic, about}.
Law: event included if reached or no recipient. Traces on ok/unwanted/fail/fumble (actor, or both). Signal: signature (volume override; beast → animal voice + display).
qualify_all(events) → society.law.qualify + consequences(witnesses) chain (law spec).

### 7.4 Tests worth porting
Delegate plan single step with args (whisper → volume whisper); hug plan phases before/during/after with body_contact patient = recipient; beast threaten →
[posture(recipient)]; judge: air false → no_air, voice false → no_voice, immobile bow → cannot_move, far hug (5 m) → too_far; speaks false: shout → beast ok,
oath → not_for_kind; insult → quals insulted; exile w/o authority → ok, hollow; judge cost process & MET sedentary; speech 0.5 slower;
insult heard (words) → law insulted, grudge on recipient, audience respect; heard only noise → unheard, no law; marry an agent → pending + proposal record;
accept pending marriage w/o rite → betrothal, with rite → marriage; refuse a lawful order → disobeyed; kiss with close −10 → unwanted, insulted, traces on both;
flatter degree 2 versus won → ok, deterministic; ports: request with trust 10 → agreed, attitude value 10; qualify_all insulted → first step "misdemeanour".


## 8. Family: play_art_faith (sim/acts/fam_play_art_faith*.py)

Scope: leisure, play, sport, music, dance, storytelling, visual art & ornament, adornment, and religious practice (ATUS major codes
12 socialising/leisure, 13 sport, 14 religious). 73 classes in three data files. Key engine mechanics:
- **Faith customs are procedurally generated per world faith** (not an Earth list): `customs_of(faith, lang_seed)` deterministically picks
  forms (prayer posture, offering manner, burial mode, fast/mourning lengths, festivals at fractions of the world's year, sacred site kinds,
  rites of passage) from a form space keyed by faith *kind*.
- Custom makes an act **known** (easier, fuller result "full+custom") or **strange** (harder, publicly noticed) — never forbidden.
- **Variants** chosen by custom and physical feasibility (e.g. burial: inhume/cremate/cairn/water/expose).
- Durations can come from custom (fast days, mourning days) or path length (pilgrimage).
- Graded outcomes table (fx) per class → effects on actor/partners/audience/patient.
Data: sim/acts/data/play_art_faith/{classes_play.json, classes_art.json, classes_faith.json (embed), customs.json (form space; embed),
traces.json (embed), words.json (topic_skill stems + society table; keep society, replace topic_skill with typed topic→skill), lexicon.json & feel.json
(Russian parsing/prose; drop)}. fam_play_art_faith_parse.py: Russian text → frame (drop).

### 8.1 Data model
```rust
enum Caps { Any, Hands, Legs, Voice, Speech }            // species capability needed; humans have all
enum PatientKind { None, SelfOnly, Other, Child, Beast, Corpse, Thing, Place, ThingOrPlace, SelfOrOther }
enum Grade { Full, FullCustom, Part, Fail, Spoil, Harm, Win, Lose }
enum FxWho { Actor, Patient, Instrument, Material, Source, Destination, Recipient, Place, Partners, Audience }
struct FxRow { who: FxWho, what: FxWhat /*mood|tie|skill|owner|state|wound|known|record|need*/, key: String, delta: FxDelta }
// FxDelta tokens: improve/worsen/up/down/relieve/relieve_much/raise/improve_much/practice/minor/moderate/... (ordinal steps
// interpreted by the mind/body/social specs); "winner" (actor if won else opponent), "mode" (chosen variant), "omen", "<head>:<role>",
// or a role name (resolved to that entity).
struct PafClass { id: "play_art_faith.<name>", atus: &str /*ATUS code*/, group: Group, patient: PatientKind, species: Caps,
  needs: Vec<Flag>, patient_props, instrument, instrument_opt, material, material_opt, place, place_opt: Vec<Prop>,
  plan: Vec<(Primitive, Vec<Role>)>, custom: Option<CustomKey>, variant_from: Option<Path>, variants: Map<Name, VariantOverride>,
  work_min: (typ, lo, hi) /*minutes at tempo 1*/, duration: Option<FastDays|MourningDays|WalkDestination>, met: MetKey,
  skill: Option<Skill>, diff: Difficulty, versus: Option<Skill>, topic_skill: bool, harder: Vec<Cond>, easier: Vec<Cond>,
  fx: Map<Grade, Vec<FxRow>>, uses: Map<Role, u32>, made: Option<ItemKind>, sign: {see, hear, smell}, traces: Vec<TraceKey>,
  society: Vec<SocietyKey>, cues: Vec<Cue>, delegate: Option<{to: Family|Link|World, family, cls, verb}>, process_always: bool, passive: bool }
enum Group { Game, Sport, Child, Show, Contest, Beast, Watch, Leisure, Music, Dance, Story, Visual, Ornament, Adorn, Prayer, Offering,
             Fast, Purity, Omen, Service, Passage, Death, Feast, Pilgrim }
enum CustomKey { Prayer, Offering, Fast, Burial, Mourning, Memorial, Festival, Divination, Ablution, Rites, Sacred, PassageBirth, PassageAge, PassageWedding }
enum FaithKind { AncestorCult, SkyCult, EarthCult, SeaCult, DualCreed, OneGod, Philosophy }
struct Customs { faith, kind, addressee: Vec<{key, name}>, prayer: {posture: Vec, voice, place: Vec, times: Vec}, offering: {manner: Vec, what: Vec, blood: bool},
  burial: {mode: Vec}, mourning: {days, signs: [2]}, memorial: {after_days}, fast: {days, rule}, divination: Vec, ablution: bool, officiant,
  passages: {birth{acts, after_days}, age{acts, age_years}, wedding{acts}, death{acts}}, festivals: Vec<{key, name, at: f32 /*year fraction*/, days, acts}>,
  sacred: Vec<{key: "<faith>:<kind>", kind, name}>, rites: Vec<{key, name}> }
struct PafFacts { caps: Option<Set<Caps>>, flags: Map<Flag, bool> /*refuse only on explicit false*/, hands_free, visible: Option<Set<Id>>,
  kinds: Map<Id, Person|Beast|Thing|Place|Corpse>, props_of: Map<Id, Set<Prop>>, have: Option<Set<Prop>> /*props of things at hand*/,
  place: Option<Set<PlaceProp>>, conditions: Set<Cond> /*dark, cold_hands, tired, drunk, noise, slippery, ...*/, partners, audience,
  owners, mine, laws: {code, bans}, customs: Option<Customs>, festival: Option<Festival>, tempo, step_min, day_min, dest_km, omen, sacred_ids }
```

### 8.2 Class catalogue (data; embed). Format: id — ATUS, group, patient, caps; needs; skill/diff(versus); work_min; MET; custom; harder | easier; notable fx; society; traces; uses/made
Play: dice — 120307 game; partner, hands1; insight/average(vs insight); 20[2..240]; sedentary; harder dark, drunk; instrument dice|lots|pebbles;
win/lose: mood, stake owner→winner, ties close; society gamble (rumour if law bans gamble).
board — insight/average(vs insight) 40[5..240]; instrument board_game; win: respect, insight practice.
ball — 1301 sport, legs; athletics/easy 30[5..180] MET run 6.4; open_space; easier partner; harm strain minor; trampled.
hide_seek — child; stealth/average (vs attention) 20[3..120]; easier cover, dark; footprints. tag — athletics/easy (vs athletics) 15[2..60] run 8.0, harm bruise.
child_game — any caps, no roll 20[2..180]. play_with_child → delegate family body_care.play_with. riddles — speech caps; insight/average(vs insight) 10[1..90]; harder noise, foreign_tongue.
juggle — 1203 show, hands2; athletics/hard 5[1..30]; fail: instrument dropped. tricks — audience needed; deception/average (vs attention); harder bright_close; easier dark; lose: audience knows trick seen_through.
acrobatics — athletics/average 2[1..20], harm bruise. race — 130124 contest; athletics/average(vs athletics) 3[1..30] run 11.3.
wrestle_sport — 130135, patient other, needs patient_near + patient_consent; wrestling vs wrestling 3[1..20]; society no_consent_struck (struck).
throw_contest — 10[1..60]; instrument throwable|stones|spear. archery_contest — hands2, light; archery vs archery; bow|sling + arrows|stones; arrow_marks.
strength_contest — athletics/hard 5[1..30], can_lift; heavy_stone|log; harm strain moderate. contest — generic, topic_skill chooses skill from topic (opponent uses same skill).
wager — no roll 1[1..5]; record wager. play_beast — patient beast near & alive; insight/easy; harder patient_wild, patient_hurt; easier patient_tame; harm bite.
beast_play — any (animal play). watch_show 20[1..240]. relax_muse 15[1..120] rest. collect — attention/easy; easier shore; made curio.
Art: sing → delegate talk_society.sing. sing_together — composure/easy; partner; easier custom_known. play_instrument — craft/average 15[1..240]; instrument needed; spoil → instrument damaged.
rhythm 5[1..120]. dance — athletics/easy 10[1..240] walk 5.6; harder cramped, tired, dark, slippery, pain, drunk, heavy_clothes; easier music_here, custom_known.
tell_story — listener; persuasion/average 15[2..120]; easier night, fire_near; full: audience learns story(topic). recite composure/average. compose — insight/hard 60[10..600]; known verse(topic).
perform — deception/average. mimic — patient other; deception/easy 1[1..5]; patient grudge; society mock (insulted if patient hears).
draw → delegate knowledge.draw_picture. paint_thing — thing_or_place; craft/average 60[10..900]; pigment; state decor painted; society deface (stole if owned by other).
carve_ornament — craft/hard 120[20..2880]; sharp tool; patient carvable; harm cut. carve_figure 180[30..2880] made figurine. sculpt — craft/easy 30[5..240] clay|snow|dough|wax → figurine_soft.
embroider 240[30..4320] needle+thread on cloth. wreath — flowers|greens → wreath; society foreign_harvest. adorn_self (self) state body.adorned. paint_body / tattoo (self_or_other; tattoo craft/hard
120[30..720], pain, society mark_unasked = wounded without consent). adorn_home (place) craft/routine.
Faith: pray — 140102, speech caps; composure/easy 5[1..60]; custom prayer; harder noise, pain, fear, custom_strange; easier custom_known, sacred; full+custom: stress relieve_much + audience trust.
chant — voice; custom prayer. offering — custom offering, variant_from offering.manner ∈ {place, burn(fire; ash, smoke), pour(drink|liquid; stain), bury(ground; dug_earth), water(water)};
material food|drink|incense|flowers|offerable (used 1); record offering. sacrifice_beast — beast near/alive/held; craft/average; harder patient_struggles, dull_tool; kills patient; strange if no blood custom.
fast — self; duration fast.days × day_min; process & passive; state body.fasting start. break_fast — needs fasting; eat portion. vigil — composure/hard 360[60..720], defers sleep. meditate — composure/average.
ablution — water place; state body.pure. divine — insight/average; full: known omen = facts.omen (good|bad by hash parity on success, else unclear — **not truth**).
read_scripture — literate, text patient. vow — record vow. attend_rite — needs rite_here. lead_rite — insight/average; custom rites; society rite_without_right (rumour if no officiant & public).
name_child (child; custom passage.birth; record named). coming_of_age (other, consent; composure/easy 120[10..1440]). wedding_feast (partner; 360[60..4320] process).
bury — corpse, patient_dead; custom burial (variants inhume(ground, digging opt; 240[60..720]; grave), cremate(fire+fuel; 360[120..720]; pyre_ash, smoke), cairn(stones; 180[60..600]),
water(60[20..240]), expose(high_place opt; 90[30..300]; exposed_body smell)); state body.disposal = mode; record funeral; harder heavy_alone, frozen_ground; easier partner.
mourn (voice). keep_mourning (self; duration mourning.days; 10080[1440..525600]; passive). memorial (custom memorial — known only when flags.memorial_due). visit_grave (grave place). mark_grave.
celebrate — custom festival; plan gets festival act steps. host_feast — food. pilgrimage — destination_known (or a sacred name in topic); duration walk.destination; society trespass_sacred.
teach_faith — persuasion/average; patient learns prayer. consecrate — state sacred. curse — recipient grudge, mood a up; society curse (insulted if heard).
traces.json kinds → base life class (footprint, debris, shavings, stain, ash, smell, dug, hole): trampled, footprints, play_marks, arrow_marks, shavings, paint_drips, clay_crumbs,
thread_ends, torn_stems, greens_litter, blood_stain, offering_left, ash, smoke_smell, stain, dug_earth, grave, pyre_ash, cairn, exposed_body, grave_marker, wet_patch, feast_leftovers.
Society table (key → offence | when): gamble → none | law bans gamble; no_consent_struck → struck | patient no consent; foreign_beast_hurt → none | patient owned by other;
mock → insulted | patient hears; deface → stole | patient owned other; foreign_harvest → stole | material owned other; touch_unasked → insulted | no consent; mark_unasked → wounded | no consent;
foreign_rite → none | custom strange & audience; foreign_thing → stole | material owned other; foreign_beast → stole | patient owned other; rite_without_right → none | officiant missing & audience;
trespass_grave → trespass | place owned other; trespass_sacred → trespass | destination closed; foreign_thing_claim → stole | patient owned other; curse → insulted | recipient hears.
Constants: FASTER 1.5 (speed-up per helper: optional instrument / partner) [own]; WALK_KMH 4.8 (Compendium walking 3 mph); WALK_H_PER_DAY 8.

### 8.3 Algorithms
8.3.1 customs_of(faith, lang_seed, override): None for unknown kind. stable(parts) = first 12 hex digits of SHA-256("|".join(parts)) as integer.
key = (lang_seed, faith_id, kind). pick(opts, key…) = opts[stable % len]; order(opts, key…) = sort by stable(key + option) then name (first = preferred);
span(lo, hi, key…) = lo + stable % (hi − lo + 1). Fields: addressee order; prayer posture order, voice pick, place order, times list; offering manner/what order, blood pick;
burial mode order; mourning days span, signs first 2; memorial after_days; fast days + rule; divination order; ablution pick; officiant pick; passages acts + naming after_days, age_years;
festivals: candidates whose kinds include this faith kind, n = min(|cands|, span(festival_count)), chosen by stable order, each at = (at + ((stable % 21) − 10)/365) mod 1,
days span; sacred kinds order; rites = passages + festivals. Names via world name function (language spec) — engine stores the seed, not text.
Ranges (customs.json, days unless noted): fast ancestor 1–3, sky 1–10, earth 1–7, sea 1–3, dual 3–30, one_god 1–40, philosophy 1–3;
mourning ancestor 9–365, sky 3–30, earth 7–90, sea 3–30, dual 3–40, one_god 7–365, philosophy 1–7; memorial_after 1–49, 1–30, 3–60, 1–14, 3–40, 3–40, 0;
naming_after 1–30, 1–10, 3–40, 1–7, 1–10, 1–40, 0–7; age_years 12–16, 13–16, 12–15, 12–15, 13–15, 12–14, 14–18; festival_count 2–4, 3–5, 3–5, 2–4, 2–4, 2–5, 1–2.
Festivals (at year fraction, days): year_turn 0 [1–3], light_return 0 [1–2], high_sun 0.5 [1–2], sowing 0.25, first_fruits 0.45, harvest 0.7 [2–5], ancestors_night 0.83,
boats_blessing 0.3, great_tide 0.6, remembrance 0.9, fast_end 0.35, masks_night 0.95 (each with eligible faith kinds and acts). act_steps: feast → ingest (needs food), fire → perceive,
song → emit_sound, dance → move_self+express, procession → move_self(dest), offering → place(material, dest) (needs offerable), memorial → recall, mask → wear (needs mask), game → throw (needs ball).
festival_on(year_frac, year_days): ((year_frac − at) mod 1)·year_days < days. festival_soon: 0 < ((at − year_frac) mod 1)·year_days ≤ 3. memorial_due: |days_since − after| < 1.
8.3.2 state_of(custom key): prayer: manner given, is a known posture, not in this faith's postures → strange else known; offering: no manners → strange; variant ∉ manners → strange;
beast patient and no blood → strange; burial: variant ∈ modes; fast/mourning: value present; memorial: known iff memorial_due; festival: known iff festival today; divination/ablution;
passages: known if defined; sacred: named sacred site in topic or destination ∈ sacred_ids → known, destination given otherwise → strange; rites: topic names a rite/festival → known else strange.
8.3.3 variant_of: frame.manner if it names a variant; else first custom option (variant_from) that fits physically (place props and have); else first fitting by name order; else first.
8.3.4 judge → None or reason: unknown; species (caps lacks); body flags in order alive, awake, conscious, hands1, hands2 (from hands_free), legs, voice, air, light, literate, can_lift (only explicit false);
patient kind checks (self only, other only, no_patient); any role not visible → patient_unseen; kind mismatch → patient_kind; patient props → patient_unfit; patient_* flags;
people: partner (partners, recipient, or other patient), listener (partners|audience|recipient), audience — only if the world said who is around; required instrument/material
missing from `have` and role not given → no_instrument / no_material; place props → no_place; other flags (destination_known satisfied by destination role or sacred name in topic).
NO_ATTEMPT reasons (cost 0 min): unknown, species, patient_unseen, patient_self_only, patient_other_only, no_patient, patient_kind, awake, conscious, alive, destination_known,
partner, listener, audience, fasting, rite_here; other refusals cost work_min.lo minutes.
8.3.5 conditions: world conditions ∪ {instrument (optional instrument at hand or instrument given), no_tool, partner, sacred (place), self_target, custom_known|custom_strange}.
check_of: skill (topic_skill: longest stem of topic in table) → difficulty index = diff + #harder present − #easier present (clamped);
versus → opponent = first of partners, recipient, (patient if kind other) ≠ actor; with opponent → opposed (versus skill, or same skill when topic_skill), else plain skill.
8.3.6 cost: tempo>0 required. fixed duration (custom days × day_min, or dest_km/(4.8·8)·day_min) clamped to [lo, hi]; else minutes = clamp(typ/tempo/1.5^helpers, lo, hi),
helpers = (optional instrument present) + (partner present && partner ∈ easier). process = process_always || minutes > step_min; passive (fast, mourning: body free).
8.3.7 grade_of(degree, won, custom_hit): degree ≤ −3 (not −4) → harm if class has it, else spoil if it has it; won given → win/lose; None or ≥2 → full+custom (if known custom and class has it) or full;
1 → part; −2 with spoil → spoil; else fail.
8.3.8 resolve: refusal → {done false, reason, minutes}; delegate → {done None, delegate}; roll required if check kind ≠ none; effects = fx[grade] with fallbacks
(part/win/full+custom → full; lose → fail); owner rows skipped when the role is empty (no stake); partners = partners ∨ {recipient, opponent}; audience = audience − partners − actor.
traces unless fail; uses consumed when done or spoil; made on full/full+custom/part; qualifications per society table; divine success → omen.
offer_rows(cues): own classes with ≥1 matching cue, species ok, ranked by #hits then id.

### 8.4 Tests worth porting
≥60 classes all prefixed; primitives = core set; skills ⊆ physics; MET keys exist; ATUS 12/13/14 covered; delegates sing→talk_society, draw→knowledge, play_with_child→body_care;
every faith kind has festivals and burial; customs deterministic and seed-dependent (12 seeds → >1 distinct festival lists); unknown kind → None; override wins;
festival_on(at of first festival, 360) → that festival; omen_of(4, −1) unclear, (4, 2) ∈ {good, bad};
judge unknown; dance legs false → legs; awake false → awake; juggle with 1 hand → hands2; pray with caps {any, legs, voice} → species, beast_play ok;
race without partners → partner, with → ok; dice with have [] → no_instrument, pebbles ok; bury living person (patient_dead false) → patient_dead, corpse ok;
offering under philosophy custom → judge ok but condition custom_strange; pilgrimage destination_known false → refused, sacred name in topic → ok;
bury variant with customs [cremate, inhume] and place {fire, ground}, have fuel → cremate; manner cremate under inhume-only custom → strange;
festival adds steps; fast 3 days → 4320 min, process + passive; pilgrimage 80 km > 40 km; race with partner → opposed, archery alone → skill, pray → none.


## 9. Public API (engine side)

```rust
pub trait ActionFamily {
    type Cls: Copy + Eq + Hash;  type Frame;  type Facts;  type Raw;
    fn classes() -> &'static [Self::Cls];
    fn frame(cls, actor, roles) -> Result<Self::Frame, FrameError>;          // closed role vocabulary
    fn judge(&Self::Frame, &Self::Facts) -> Verdict;                        // pure
    fn decompose(&Self::Frame, &Self::Facts) -> PlanOrDelegate;             // pure
    fn check_spec(&Self::Frame, &Self::Facts, &Verdict) -> Option<CheckSpec>;
    fn cost(&Self::Frame, &Self::Facts) -> Result<Cost, Gap>;
    fn execute(&Self::Frame, &Self::Facts, &mut Kit) -> Result<Self::Raw, Gap>;   // rolls via Kit (physics/body/space ports + keyed dice)
    fn outcome(&Self::Frame, &Self::Facts, &Self::Raw) -> Outcome;          // effects, traces, law, records, signature, process
    fn offer(&Self::Facts) -> Vec<OfferRow>;                                // action menu for API controllers and NPC utility AI
}
pub struct OfferRow { cls, target: Option<EntityId>, target_kind, score: i32 }   // sorted by (-score, cls, target) — deterministic
pub struct Outcome { result: ResultKind, effects: Vec<Effect>, traces: Vec<Trace>, law: Vec<LawEvent>, records: Vec<SocialRecord>,
                     signature: Signature, process: Option<ProcessState>, gaps: Vec<Gap> }
```
Facts builders (one per family) live in the world-link layer and read only from ECS components + the actor's perception set.
Events emitted on the world bus: `ActStarted{actor, family, cls, seconds}`, `ActRefused{reason, attempt}`, `ActResolved{outcome}`,
`LawEvent`, `TraceLaid`, `SignalEmitted{signature, place}` (consumed by perception for witnesses), `ProcessTick`, `GapReported`.
External controllers call `offer()` to get legal actions, then submit a Frame; NPCs score the same rows with their utility model.

## 10. Dependencies & cross-cutting needs

- **physics/checks**: `check(sheet, skill, dice, key, difficulty, modifier) -> {degree}`, `force_vs_force`, `opposed`, `stealth_vs_attention(active)`,
  `effective_force_n`, `social.persuade(attitude, ask{topic, cost 0..100}, grounds)`, 17-skill list, DEGREES, DIFFICULTIES.
- **body**: timing (ROUND_S, action seconds for take, hand over, open/close door, key in lock, bolt, step — MTM/TMU-derived; per body through the port `BodyTiming`, s01 4.1), locomotion.speed_ms(view, mode, env),
  load_speed_factor, carry (drag_plan, carry_plan limit_kg, MU), hold.max_force_n, exertion (met_of, VO2_PER_MET, O2_KJ_PER_L, GROSS_EFF, sprint_ms),
  injury.strike_wound (incl. striker self-wound), injury.fall_wound (surface stop distance), asphyxia (vent fraction integration), vital_status.
- **space**: doors.door_act(open/close/slam/lock/unlock/break(force)) with door strength from materials; items registry & item_act (take, put, give, stow, draw,
  hide, search, throw); transport.speed_ms(mode), cart_speed_ms, DRAFT_STEP_MS.
- **fight** engine (delegated moves strike, grab, shove, keep, drag, surrender, flee, breach, hold, wrest, cover).
- **person**: exchange (transfer, offer/accept, price_at, haggle, steal; FLOOR_SHARE 0.85, OPEN_MARKUP 0.5, DAILY_SPREAD 0.03, ROUNDS 3, pickpocket sizes),
  obligations (add_debt, pay, fulfil, open_of).
- **society**: law.qualify / consequences (OFFENCES list), social ties (close/trust/respect/grudge/fear), records, polity faiths (kind, id, language seed), settlement prices.
- **mind/memory**: Ledger.perceive(attention), rehearse(scope, share), known facts store, skill practice marks (growth during sleep), mood (p/a/stress axes).
- **perception**: hear levels (none/noise/voice/words), VOICE_DB loudness keys, lux thresholds; signatures feed witnesses.
- **world/time**: scene step length (step_s; daily step_min), minute clock, year fraction & days per year (festivals), gravity g per planet.
- **RNG**: one seeded `DiceSource` per scene; keys must be canonical byte strings (Python: JSON arrays / "|"-joined / crc32 / SHA-256 prefixes). In Rust: a counter-based
  hash RNG (e.g. SplitMix/xxh3 of (world_seed, stream, key bytes)) — **never** process-randomised hashing.
- **IDs**: stable entity ids; deterministic iteration (BTreeMap / sorted) everywhere Python sorts.

## 11. Known bugs / weak spots in the Python version (and Rust resolution)

1. **things_exchange judge silently skips declared preconditions** `seller_agrees, buyer_agrees, buyer_cash, own, not_tied, light_or_touch, seen`.
   Consequences: barter never asks the other party (forced exchange whenever they hold the item); gift/lend of someone else's item is accepted;
   unpack of a tied container just unties it; searching in total darkness has no refusal. Rust: implement every key or delete it from data;
   barter/sell/buy need a **consent decision** from the counter-party (agent controller or utility: accept iff value_received ≥ value_given·(1−generosity(tie))) [NEW].
2. **Hidden mutation in "pure" functions**: things `check_of` writes `frame["manner"] = "pick"/"cut"`; `store_of` setdefaults into facts. Rust: return the manner in the CheckSpec/Verdict; facts immutable.
3. **Price acceptance only checked when a price was explicitly named**; buying at the settlement price always succeeds with no seller will. Rust: same consent decision as (1).
4. **Steal without the steal port always fails as "noticed"**: hidden dependency. Rust: port is mandatory (compile-time).
5. **violence.breakthrough** has only a fight delegate; outside a fight decompose falls back to the *last* delegate (still the fight engine). Rust: return a refusal "not_in_fight" or a world move.
6. **violence offer_ok** returns true unconditionally for door/barrier/toxic kinds; `armed_resisting` condition and `conscious_patient` need are dead. Rust: filter by actual context (door present, toxic carried).
7. **motion**: `rates.sliding_mu` and `climb_default_height_m` unused (push uses body.carry.MU); mount pace ignores rider's carried load (only rider mass);
   a *successful* jump down from height causes no landing injury — fall wounds only on degree ≤ −3. Rust: always pass drop height to injury.fall_wound
   with a landing skill modifier [NEW].
8. **knowledge.shift_of** uses roll parity; when `roll` is absent the shift is always +1 (systematic overestimate). Rust: derive the error side from the keyed dice.
9. **talk_society**: tie key `snub` (greet) is unreachable (no "snub" result exists); consts `whisper_m, fail_ties_share, persuade_trust_base, audience_offence_min`
   and need `near` are never used. Rust: implement snub = recipient ignores greeting (their utility) [NEW], whisper range check, or drop.
10. **Duplicate mechanics across families**: weigh/measure exist in knowledge (bucket words) and things_exchange (weight bands); bind/tie in violence and
    things (both delegating to society for prisoners); threaten in violence (link) and talk_society (own). Rust: one implementation each (knowledge owns
    estimates, violence owns restraint, talk owns threat) and the others delegate.
11. **String-typed everything** (class ids, entity ids with prefixes, Russian met keys like "бег 14.5"). Rust: enums.
12. **Two clocks**: violence/knowledge/talk cost in seconds, play_art_faith in minutes. Rust: one `Duration` in ms of world time.
13. Tests with `if res["vent"] < 1.0:` / `if out["result"] in ...` assert nothing when the roll goes the other way — port them with fixed dice.

## 12. Improvements for the Rust shape (bold; [NEW] = invention)

- **One generic pipeline + data-driven class tables**: `ActionFamily` trait above; every family = tables + a few executor fns. Plans are typed Vec<Step>.
- **Typed effect journal** instead of dicts; effects applied by the world in one transaction per tick; family code never mutates the world.
- **Consent & proposals as first-class** [NEW]: a `Proposal{from, to, kind, terms, expires}` queue per agent; persuade/consent/trade/barter/loan/marriage
  create proposals; agent controllers (API or NPC utility) answer via accept/refuse/obey actions — unifies talk_society.pending and exchange consent.
- **Estimate type** [NEW]: `Estimate{quantity: Kind, bucket: u8, scale: ScaleId, sure: Grade, source}` stored in memory; display labels are an i18n concern.
- **Item properties, not name lexicons**: cordage/cloth/toxic/edible/lever/heavy/edge/weapon/writable/notchable/scales/ruler/sharp/container spec become item-definition tags.
- **Process manager** [NEW]: every `process=true` act becomes a resumable `Process{cls, actor, done, total, per_tick}` with interruption on events
  (attack, loss of sight of the followed, door opened) — motion's done_m/total_m generalised.
- **Utility hooks** [NEW]: each class exposes `need_satisfaction()` (mood/stress/kcal/social deltas from fx/ties tables) so NPC schedules can pick
  play/faith/social acts autonomously; `offer()` rows feed the same scorer.
- **Gap log as a typed channel**, surfaced in debug UI; never silently zero.
- **Witness pipeline**: Signature → perception computes per-witness noticing (lux, distance, loudness dB) → `Known` effects; violence's detected_by,
  things' detect port and talk's _perceived become one perception query.
- **Faith customs as world-gen output** [NEW]: generate Customs once per faith at world creation (stored component), not recomputed per action.

## 13. Dropped (not specified)
- fam_violence_words.py, fam_talk_society_words.py (lemma/stem matching, manner words, bind_visible): Russian free-text → frame parser for LLM/prose input. The
  perception-gated binding rule is kept (§1.2); parsing itself is a UI concern.
- fam_knowledge_words.py word labels and amount_s/skill_of text parsing: prose; bucket thresholds kept as data.
- fam_play_art_faith_parse.py, data lexicons (motion lemmas.json/names.json, things lexicon.json/ru_verbs.tsv/classes.tsv/legacy.tsv, play lexicon.json): Russian parsing tables.
- fam_things_exchange_feel.py and all feel.json files, FEEL dicts, `feel()`/`feel_text()`, feel keys/args: character-facing prose.
- "МОЖЕШЬ" verb strings (VERB_OF Russian verbs): replaced by typed OfferRow menus.
- Tests asserting "no digits/latin in texts", lemma/parse tests, catalog verb-name collision tests: prose/LLM-interface only.
