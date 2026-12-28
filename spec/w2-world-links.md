# W2 — World Links: the scene-glue layer (registry, hooks, fire/water/hazards/society/space/perception/body/fight/acts-by-family)

Source (read-only): `engine/sim/world/links.py`, `sim/world/link_*.py` (30 modules), `sim/world/fire_acts_scene.py`,
`sim/world/fire_acts_grass.py`, `sim/world/acts_route.py`, `sim/world/world_hooks.py`; tests in `sim/world/tests/test_link*.py`,
`test_links_cleanup.py`, `test_gap_links.py`, `test_acts_route_neg.py` (281 tests, all green on the Python side at time of reading).

---------------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

"Links" are the integration layer that turns a pile of pure models (fire physics, crowd flow, perception, morale,
hazards, law, bodies, action families) into a **running scene** — a bounded patch of space (the *arena*, metres)
stepped in fixed *moments* (`step_s`, typically 6 s) — and into the **daily world tick**.

A link never owns a physical model. It:

1. reads world state + scene state,
2. calls a pure model,
3. writes the result back into scene/world state,
4. emits *scene events* (fire went out, door jam, death, fear, law case …),
5. optionally contributes **actions** (verbs) that an agent can choose (offer + apply),
6. optionally contributes **ports** (named executors) used by the generic action pipeline (`sim/acts` families),
7. optionally edits the **percepts** of the moment (adds hazard signs, recognition flags, gesture sightings, attention
   filtering).

What is simulated *by the glue itself* (i.e. logic that lives only in these files and must be ported here):

| Area | Mechanics owned by this layer |
|---|---|
| Registry | lifecycle points, deterministic order, error/cleanup semantics, verb + port uniqueness |
| Fire | scene fire store, place fires from world (hearths, lamps, hazard fires), hand-held flames, heat flux per body, burn dose accumulation, smoke/crackle/light sources for perception, "step away", kindle / feed / set fire / torch / quench / flee, room fire + CO FED, grass grid ignition, heating ports (boil/melt/warm), drying |
| Water | draw/carry/pour water, rain collection, earthworks (ditch, pit, dam, drain, ice hole) as timed jobs, wallowing, drying by sun, shelter records |
| Hazards | daily catch-up of hazard events, consequences (damage levels, collapses, wounds, deaths, displacement, burning places, grain price), in-scene signs, in-scene harm + fear |
| Society | per-scene social profiles, side guessing, orders, group address (hearten/hold/charge/intimidate/incite), captives, engagement tally, law cases from fight events, obligations daily check |
| Space | formations, crowd crush, chase, door throughput, flight contagion, objective zones, chase verb |
| Perception | room barriers, door width, familiarity recognition, attention selection, battle background noise, gestures, language understanding of speech, crowd no-model policy |
| Body | scene clock, needs → pain/sleep, wake by sound, fear from new wounds and raw fight facts, drink / take substance |
| Fight | ports into the fight engine (morale, movement, natural weapons…), light & ground into fight env, arena ↔ fight sync, grapple release |
| Touch/approach/hands | touch, check breathing, press wound, approach, draw/stow/drop item, show empty palm |
| Creatures/beasts | beast info for fight, beast placement, creature reaction port, creature lookup API |
| Knowledge | who-heard-whom pairs → rumour exchange at scene end, trust lookup |
| World data | daily refresh of langs/gear/polity, work attendance, law steps, war score from engagements |
| Acts by family | the dispatcher (free intent → family pipeline), port registry, core-pipeline fallback, witness signatures, processes (long actions) per family |

Out of scope (other specs): the actual physics formulas of `sim/space/fire`, `fire_spread`, `crowd_flow`,
`pursuit`, `formation`, `sim/perception/*`, `sim/body/*`, `sim/fight/*`, `sim/hazards/*`, `sim/society/*`,
`sim/acts/fam_*`. They are referenced here by contract; where a constant matters for glue thresholds it is quoted.

---------------------------------------------------------------------------------------------------------------------

## 2. Data model (Rust sketches)

### 2.1 Registry and lifecycle

```rust
/// One subsystem glued into the world/scene. All methods optional (default no-op).
pub trait Link: Send + Sync {
    fn id(&self) -> LinkId;                                   // stable, explicit ordering key (see §3.1)
    fn install(&self, _w: &mut World) -> Result<(), LinkError> { Ok(()) }
    fn daily(&self, _w: &mut World, _day: DayIndex) -> Result<(), LinkError> { Ok(()) }
    fn scene_start(&self, _s: &mut Scene) -> Result<(), LinkError> { Ok(()) }
    fn before_inputs(&self, _s: &mut Scene, _m: Moment) -> Result<(), LinkError> { Ok(()) }
    fn perceive(&self, _s: &mut Scene, _m: Moment, _p: &mut Percepts) -> Result<(), LinkError> { Ok(()) }
    fn resolve(&self, _s: &mut Scene, _m: Moment, _moves: &Moves) -> Result<Vec<SceneEvent>, LinkError> { Ok(vec![]) }
    fn scene_end(&self, _s: &mut Scene, _log: Option<&SceneLog>) -> Result<(), LinkError> { Ok(()) }
    fn actions(&self) -> Vec<ActionDecl> { vec![] }           // "verbs()"
    fn ports(&self) -> Vec<(PortId, PortFn)> { vec![] }        // "acts_bind()"
}

pub struct LinkRegistry {
    links: Vec<Box<dyn Link>>,                 // sorted by LinkId order, fixed at build
    actions: BTreeMap<ActionId, (LinkId, ActionDecl)>,   // built once; duplicate = build error
    ports: BTreeMap<PortId, (LinkId, PortFn)>,           // built once; duplicate = build error
    installed: HashSet<WorldId>,               // install once per world object (scene copy = separate world)
    last_daily: HashMap<WorldId, DayIndex>,    // daily() runs at most once per (world, day)
}

pub struct LinkError { pub link: LinkId, pub point: Point, pub cause: String }
pub enum Point { Install, Daily, SceneStart, BeforeInputs, Perceive, Resolve, SceneEnd, Offer, Apply, Port }

pub type Moment = u32;      // moment index from 0 within scene
pub type DayIndex = i64;    // world_clock_min / day_minutes(world)
```

### 2.2 Scene context (what links can see) — replaces Python `SceneWorld` duck typing

```rust
pub struct Scene {
    pub world: World,                    // a COPY of the world for this scene (folded back at end)
    pub spec: SceneSpec,                 // key: String (rng key), kind (e.g. Chase), cast: Vec<CastRole{actor, side, group}>
    pub actors: Vec<ActorId>,            // present now (cast − departed + arrivals)
    pub arena: Option<Arena>,            // immutable value; links replace it
    pub bodies: BTreeMap<ActorId, BodyScene>,
    pub env: Option<EnvPoint>,           // indoors, air_c, wind_ms, wind_dir_deg (FROM, deg), rain_mm, lux, humidity(0..1),
                                         // sun_elev_deg, cloud, is_day, water{depth_m,temp_c}, ground{surface,slope_deg,snow_we_mm}
    pub outside: Option<EnvPoint>,       // outdoor env even when scene is indoors
    pub place: Option<PlaceRef>,         // graph place: id, kind, parent, tags, light(outdoor|window|indoor), area_m2, sight_path_m
    pub graph: Option<PlaceGraphRef>,
    pub door_xy: Option<(f64,f64)>,
    pub side_m: f64,                     // arena side (square arena)
    pub minute: i64,                     // world minute at start of current moment
    pub seconds: f64,                    // seconds since scene start
    pub step_s: f64,                     // moment length
    pub moment: Moment,
    pub rng: SceneRng,                   // keyed stream: seed(world, scene key) — ONLY randomness source
    pub fight: Option<FightState>,       // "fstate": sides, arena.pos/facing, gear, items, grabbed, info, env, forced, bodies
    pub beasts: BTreeSet<ActorId>,
    // ---- component stores owned by links (Python kept these on ctx attrs / weak dicts) ----
    pub fire: Option<FireScene>,
    pub fire_acts: FireActsState,
    pub space: SpaceState,
    pub perception: PerceptionState,
    pub society: Option<SocietyScene>,
    pub hazards: Option<HazardScene>,
    pub knowledge: KnowledgeScene,
    pub touch: TouchState,               // body_actions (1-moment), touch_events
    pub bg_sources: Vec<SoundSource>,    // battle noise (set by perception link)
    pub barriers: Option<BarrierFn>,     // sound/sight loss between two points (set by perception link)
    pub fight_facts: Vec<RawFightFact>,  // consumed & cleared by body link each moment
    pub acts: ActsSceneState,            // per-family processes, witness queue, feel cache
    pub diagnostics: Vec<Gap>,           // "ctx.gap(text)" — engine-side log, never agent input
}

/// Callbacks the scene host provides (Python: ctx.view_of, ctx.hears, ctx.hear_graph, ctx.words_for, ctx.knows,
/// ctx.fight_live, ctx.resolve_idle). In Rust these are methods on Scene backed by perception/body subsystems.
pub trait SceneQueries {
    fn view_of(&self, a: ActorId) -> BodyView;                    // age, cm, posture, injuries, swim_ms, ...
    fn hears(&self, speaker: ActorId, present: &[ActorId], volume: Volume, maskers: &[Utterance]) -> BTreeMap<ActorId, HearLevel>;
    fn hear_graph(&self, present: &[ActorId]) -> BTreeMap<ActorId, Vec<ActorId>>;  // listener -> speakers heard as words
    fn knows(&self, viewer: ActorId, other: ActorId) -> bool;     // identified (replaces words_for text)
    fn fight_live(&self) -> bool;
    fn resolve_idle(&mut self) -> Vec<FightEvent>;                 // at most one packet per moment
}
```

### 2.3 Actions (verbs), offers, intents, results

```rust
pub struct ActionDecl {
    pub id: ActionId,                          // enum, not a Russian string (see §8)
    pub offer: Option<fn(&Scene, ActorId) -> Vec<Target>>,   // one row per target; None => offered to everyone with no target
    pub apply: fn(&mut Scene, ActorId, &Intent) -> ActionResult,
    pub hidden: bool,                          // alias reachable from free intent only (e.g. BreathAsk, ShowPalm aliases)
}
pub struct OfferRow { pub action: ActionId, pub target: Target }   // Target: None|Myself|Actor|Item|Fire|House|Grass|Place|Zone|All
pub struct Intent { pub action: ActionId, pub target: Target, pub volume: Option<Volume>, pub amount: Option<f64> }   // no words: the host keeps them
pub struct ActionResult {
    pub done: bool,
    pub target: Target,
    pub public: Option<SceneEventKind>,        // replaces "line" (text for everyone)
    pub feel: Option<Feel>,                    // replaces "own" (text only to actor)
    pub reason: Option<PortFail>,              // why it is not done
    pub seconds: Option<f64>,                  // action duration
    pub delegate: Option<Delegate>,            // execute through another path (fight move, go, speech)
}
pub enum Delegate { Fight{move_key: String, target: Option<ActorId>}, Go{place: PlaceId}, Speech{volume: Volume} }
```
[NEW] (DECISIONS.md 41) An action that is spoken (order, the group addresses and intimidate of §3.9) returns
`Delegate::Speech { volume }`, and the host (we-world, through `Engine::apply_link`) utters the actor's own words at their
own volume, else a fixed line at `volume`. The line and the speech act come from the we-world table `link_words`, so a new spoken
action needs a row there too. Because of that row the host refuses a speaker without breath (`speech.no_breath`) before it calls
`apply`, and passes the volume of the words in `Intent.volume`. There is no separate `speech` field and no `World` variant. No link
returns `Fight` or `Go` today: the host has no path for them and records the gap `world.scene.link_delegate`.

### 2.4 Events

```rust
pub struct SceneEvent { pub kind: SceneEventKind, pub actor: Option<EntityId>, pub target: Option<EntityId>, pub cause: Cause, pub data: EventData }
pub enum SceneEventKind {
    // fire
    FireOut{cause: FireOutCause /*SourceOut|BurntOut|OutRain*/}, FireSpread, Burned, CoDown, FireActsLine(FireLine),
    FearShaken, FearPanic,
    // hazards
    Hazard(HazardKind), Death{cause: DeathCause},
    // space
    ChestCompression{ventilation: f64, seconds: f64}, KnockedDown, Caught, GotAway, BackExposed, DoorJam,
    ZonePacked{zone: ZoneId}, ZoneContested{zone: ZoneId}, ZoneTaken{side: SideId},
    // touch
    Touch,
    // acts
    ActsSigns{signs: Vec<Sign>}, ActsCraftNoise, ActsFood, LandBeast{op: BeastOp}, LandOffence{kind}, LawAct{offence: Offence},
    // fight passthrough
    Fight(FightEventCode),
}
```
Rule from `links.resolve`: events with `kind = Death` and an actor → the host applies death through the life
subsystem (`apply_deaths`); every event is appended to the scene's state "events" list (end-rule "event").
ChestCompression events are fed to the body as asphyxia (`stage_body.crush`).

### 2.5 Ports (executors for the action pipeline)

```rust
pub struct PortCall {
    pub family: FamilyId, pub cls: ClassId, pub primitive: Primitive,   // Plan | KeepDoing | Stop | Query | <domain prim>
    pub roles: Roles,             // patient, recipient, source, destination, instrument
    pub amount: Option<f64>, pub method: Option<String>, pub topic: Option<String>,
    pub seconds: Option<f64>,     // family cost (duration)
    pub step_s: f64, pub left_s: Option<f64>, pub degree: Option<i8>, pub plan: Vec<PlanStep>,
    pub physics: PortPhysics,     // {query: bool}
    pub society: Vec<SocietyKey>, pub events: Vec<LawEvent>, pub witnesses: Option<Vec<ActorId>>,
}
pub struct PortReply { pub ok: bool, pub reason: Option<PortFail>, pub effects: Vec<Effect>, pub finished: bool, pub state: PortState }
pub type PortFn = fn(&mut Scene, ActorId, &PortCall) -> PortReply;

pub enum PortId {  // complete list of the Python PORTS tuple + acts_bind names
  FireIgnite, FireKindle, FireFeed, FireExtinguish, FireQuench, FireSet, FireCarry, FireHeat, FireFan, FireDry, FireWarm, FireLight,
  WaterDraw, WaterCarry, WaterPour, WaterDam, WaterDig, WaterDrain, WaterBreakIce, WaterWallow, WaterDry,
  HazardAt, HazardShelter, CreatureReact, FightMove, ItemsAct, ItemsProps, ExchangeTransfer, LawQualify, ActsRoll, ActsTraces,
}
pub enum PortFail { NoFire, NoItem, NoContainer, NoWater, NoRain, NoEcon, NoAir, NoLight, NoBody, NoMedium, NoEnv, NoCreature, NoVerb, NoPort,
  NoReach, Wet, NoWords /* no words could pass: a mute speaker, or no listener could take them in */, Transfer(String) }
```

### 2.6 Fire scene store (link_fire + link_fire_acts)

```rust
pub struct FireScene {
    pub state: FireModelState,              // sim/space/fire: sources{id->Source}, cells{id->Cell}, links between cells
    pub at: BTreeMap<FireId, (f64,f64)>,    // arena metres
    pub words: BTreeMap<FireId, FireLabel>, // label code (Hearth, Campfire, BurningCloth, BurningGrass, RoomFire, ...)
    pub radius_m: BTreeMap<FireId, f64>,    // 0 for point sources; sqrt(area/pi) for cells
    pub dose: BTreeMap<ActorId, f64>,       // ∫ q^(4/3) dt, (kW/m²)^(4/3)·s
    pub degree: BTreeMap<ActorId, u8>,      // max burn degree already applied
    pub heated: BTreeSet<ActorId>,          // actors that currently receive extra heat
    pub n_place: u32,                       // counter for place-fire ids "fire:<n>"
}
pub struct Source { kind: SourceKind /*Candle|OilLamp|Torch|Campfire*/, fuel_kg: f64, fuel0_kg: Option<f64>, lit: bool,
                    burn_kg_h: Option<f64>, power_w: Option<f64>, mat: Option<MatMix>, moisture_pct: f64 }
pub struct Cell { fuel: FuelModel /*grass,timber,... Anderson/Rothermel*/, moisture_pct: f64, area_m2: f64, sheltered: bool, state: CellState /*Unlit|Burning|Burnt*/ }

pub struct FireActsState {
    pub building: Option<Building>,          // sim/space/fire_spread: rooms{id->{phase,e_total,e_rel,area,h,use}}, joins
    pub here: Option<PlaceId>,
    pub fed: BTreeMap<ActorId, f64>,          // CO fractional effective dose (ISO 13571), dimensionless
    pub aflame: BTreeMap<ActorId, Aflame>,    // {fid, left_s}
    pub carried: BTreeMap<FireId, ActorId>,   // fires that follow a person (burning clothes)
    pub said: Vec<LineTag>,                   // one-shot lines
    pub ign_at: Option<(f64,f64)>,            // ignition point of room fire
    pub n: u32,                               // id counter: "fire:<tag><n>" tag ∈ {w(world),k(kindled),c(cloth),t(thing)}
    pub down: Vec<ActorId>,                   // knocked out by CO
    pub fire_ok: bool,                        // O2 partial pressure allows open flame
    pub room_lit: bool,
    pub heat_jobs: BTreeMap<ActorId, HeatJob>,// {cls, j_accum}
}
```
World-persistent fire data: `world_data.lit_s: {item_id -> seconds burnt}`, `world_data.acts_heat: {item_id -> {c, minute}}`.

### 2.7 Hazards store (world-persistent)

```rust
pub struct HazardStore {
    pub state: HazardDayState,          // sim/hazards/day: day (last stepped), fuel{timber: moisture}, fires[...]
    pub events: Vec<HazardEvent>,       // kept KEEP_DAYS = 30 days
    pub done: Vec<EventId>,             // consequences applied
    pub applied: BTreeMap<EventId, Vec<ActorId>>,   // harmed in-scene (daily must skip them)
    pub damage: BTreeMap<PlaceId, Damage{level: u8 /*1..4*/, cause: HazardKind, day}>,
    pub burning: BTreeMap<PlaceId, BurnRec{fuel, area_m2: Option<f64>, moisture_pct (1 dp), day,
        until: AbsMinute}>,             // [NEW] required; end of the fire, replaces the raw flag `burning: bool`: on fire at minute m iff
                                        //   m ≤ until (`burning_at`)
    pub prices: BTreeMap<Good, PriceShift{factor (3 dp), since, cause}>,
    pub displaced: BTreeMap<PersonId, {day, cause, home}>,
    pub fled: BTreeMap<PersonId, {day, cause, home}>,   // [NEW] only a flight from the own burning home (DECISIONS 63)
    pub told: Vec<..>, pub flood_m: f64,  // last flood depth (new victims only when water rises)
}
pub struct HazardEvent { id: EventId, kind: HazardKind, day: i64, minute: i64, dur_min: i64, near: bool,
    // kind-specific: mw, dist_km, mmi, collapse(0..1), level(EF-like 0..4), depth_m, fast, flow_ms, wave_m, death(0..1),
    //   ash_m, pyro, n (places hit), trees(0..1), cover(0..1), ng (flashes/km²), fuel, moisture, bldg_p, loss(0..1), onset, place }
}
pub enum HazardKind { Quake, Storm, Flood, Tsunami, Eruption, VolcanoSigns, Landslide, Mudflow, Avalanche, Thunder,
    LightningFire, Wildfire, WildfireReach, Drought, DroughtEnd, HouseFire }
```

### 2.8 Space state (per scene)

```rust
pub struct SpaceState {
    pub objective_done: Option<SideId>,
    pub chase: BTreeMap<ActorId, ActorId>,        // chaser -> target
    pub forms: BTreeMap<SideId, Formation>,       // slots{actor->slot}, ...
    pub morale: BTreeMap<ActorId, Vec<MoraleEvent>>,  // enemy_outnumber/enemy_flank/enemy_rear/neighbors_fleeing{count,of}
    pub flight: FlightState { fled: Vec<ActorId>, seen: BTreeMap<ActorId, {count, of}> },
    pub contested: Vec<ZoneId>,
    pub held_at_exit: Vec<ActorId>,
    pub exit_carry: f64,                          // unused door capacity carried to next moment (persons)
    pub exit_plan: Option<ExitPlan{leaving: Vec<ActorId>, held, passed, avail: Option<f64>, carry: f64}>,
    pub pending: Vec<SceneEvent>,                 // formation events from before_inputs, emitted in resolve
    pub scene_xy: BTreeMap<ActorId, (f64,f64)>,   // scene metres at end (for world fold-back)
}
```

### 2.9 Perception state, society scene, knowledge scene

```rust
pub struct PerceptionState { carry: BTreeMap<ActorId, Vec<Percept>>,      // unnoticed queue (attention)
    heard: BTreeMap<Moment, BTreeMap<ActorId, BTreeMap<ActorId, HearLevel>>>, noticed: BTreeMap<ActorId, Vec<Percept>>,
    words_to: BTreeMap<Moment, BTreeMap<ActorId, Vec<ActorId>>>, gestures: Vec<Gesture{actor, sign: GestureSign, moment}>,
    door_width_m: f64 }
pub struct SocietyScene { prof: BTreeMap<ActorId, SocialProfile{status, langs, native, literacy, job}>,
    guess: BTreeMap<ActorId, BTreeMap<ActorId, SideGuess /*Own|Enemy|Unknown*/>>, seen: BTreeMap<ActorId, BTreeSet<ActorId>>,
    orders: Vec<OrderRec{order, reached: Vec<ActorId>, by, moment, done: BTreeSet<ActorId>, from: BTreeMap<ActorId, CommandRelation>}>,
    fear: BTreeMap<ActorId, f64>,       // fear shift points (0..100 scale)
    refusals: BTreeMap<(ActorId /*speaker*/, ActorId /*hearer*/, AddressKind), u32>, // [NEW] refused addresses (3.9); no entry = 0
    land_law: Option<LandLaw>,          // [NEW] (DECISIONS.md 41) of the settlement's state, for the status rule; no state = communal, None = unknown (gap)
    urban: bool,                        // [NEW] (DECISIONS.md 41) the settlement is a town: the estate of an unlisted occupation under feudal law
    captives: BTreeMap<ActorId, Captive /*state Asked|Held|Released, bound, disarmed, guarded_by*/>,
    specs: SideSpecs, relations: SideRelations, groups: BTreeMap<GroupId, Group{leader, members}>, jobs: Vec<Job> }
pub struct KnowledgeScene { pairs: BTreeSet<(ActorId /*speaker*/, ActorId /*listener*/)> }
```

### 2.10 Touch / hands

```rust
pub struct TouchState { body_actions: BTreeMap<ActorId, BodyActionPatch{press: BTreeMap<WoundId, f64>}>, touch_events: Vec<SceneEvent> }
pub struct HandMove { actor: ActorId, verb: Draw|Stow, ready_s: Option<f64>, from: Option<CarrySlot /*Sheath|Belt|Back|Bag*/> }
// world_gear.hand_moves: BTreeMap<ItemId, HandMove> (world-persistent, ready_s dropped at scene end)
```

---------------------------------------------------------------------------------------------------------------------

## 3. Algorithms

### 3.1 Registry semantics (links.py)

* **Discovery & order.** Python discovers modules `sim/world/link_*.py` and sorts by **module name** (lexicographic).
  The order is semantically load-bearing (see below). Exact order:
  `link_acts, link_acts_body_care, link_acts_craft, link_acts_elements, link_acts_food, link_acts_knowledge_acts,
  link_acts_land_animals, link_acts_motion, link_acts_play_art_faith, link_acts_talk_society, link_acts_things_exchange,
  link_acts_trades, link_acts_violence, link_approach, link_beast, link_body, link_creatures, link_fight, link_fire,
  link_fire_acts, link_gear_hands, link_hazards, link_items_acts, link_knowledge, link_perception, link_society,
  link_space, link_touch, link_water_acts, link_worlddata`.
  Load-bearing dependencies on this order:
  - `link_fire.scene_start` (sets `fire=None` or a hand-flame store) **before** `link_fire_acts.scene_start` (adds place fires).
  - `link_fight.resolve` (arena ← fight positions) **before** `link_space.resolve` (space moves, then pushes back to fight).
  - `link_perception.resolve` sets `bg_sources` **before** `link_space.resolve` reads them for "hears running".
  - perceive chain: `link_acts` (witness signatures) → `link_acts_violence` (violence signs) → `link_body` (wake) →
    `link_hazards` (hazard signs) → `link_perception` (recognition + **attention selection**) → `link_society` (side guesses on
    *noticed* percepts only). So hazard/violence percepts are subject to attention; society only guesses about what was noticed.
  - `link_body.resolve` (fear from new wounds diff) runs before `link_fire.resolve` (new burn wounds) → burn wounds trigger
    the generic wound-fear check one moment later; fire additionally does its own fear check for degree ≥ 2 in the same moment.
  - `link_touch.before_inputs` clears 1-moment body actions every moment.
  **Rust:** keep an explicit `const LINK_ORDER: [LinkId; N]` with the dependencies above written as asserted constraints.
* **install(world)**: once per world object (a scene works on a copy: separate world → installs again). Returns names installed now.
* **daily(world, day)**: skipped if the last day recorded for this world equals `day`; otherwise records it and calls every link.
  Links must catch up missed days themselves (hazards does, with a cap). Called from `life_daily` with
  `day = floor(world.clock_min / day_minutes(world))`.
* **scene_start(ctx)**: called in order; if link *k* fails, `scene_end(ctx, None)` is called on every link that already
  *started* and has `scene_end`; errors of that rollback go to `ctx.gaps` as `"scene_end: <link>: <Type> <msg>"`; then the
  original `LinkError` propagates.
* **before_inputs(ctx, moment)**: at the start of each moment, before agent inputs are assembled.
* **perceive(ctx, moment, percepts)** → chain; each link receives previous output; `None` = unchanged.
* **resolve(ctx, moment, moves)** → concatenated list of events; non-dict event is a `LinkError`. `moves` =
  `{actor: {verb, target, say, to, volume, key?}}` (what each actor did this moment).
* **scene_end(ctx, log)**: called on **all** links even if some fail; errors accumulate (string per error in gaps), then the
  **first** `LinkError` is raised. `log=None` means the scene never reached a log.
* **verbs()** → `{verb: handler}`; handler is either `apply` (offered to everybody with no target) or `{offer, apply}`.
  Same verb from two links → `ValueError` (build error). Handler without callable apply → error.
* **offer(ctx, actor)** → rows `(verb, target_text, target_kind)` sorted by verb.
* **apply_verb(ctx, actor, intent)** → result; unknown verb → `KeyError`; `None` result → `{done: false}`.
* Every exception inside a link is wrapped as `LinkError("<link>.<point>: <Type> <msg>")` (never swallowed — the scene fails loudly).
* Ports: `link_acts.ports(ctx)` = built-ins + `acts_bind(ctx)` of every link; one port name in two links → `ValueError`.
  `missing_ports()` = (requested by families − declared PORTS) ∪ (declared but no executor), with `fight.move` treated as present.

### 3.2 The moment pipeline (host side, for reference)

```
scene_start:  install(world) ; scene_start(all)
for moment i:
   before_inputs(all, i)                         # bg noise, formation hold, fight env, beast info, clear 1-moment actions
   percepts = perception.percepts(present) ; percepts = perceive-chain(i, percepts)
   for each actor: offers = links.offer + world catalog ; agent (external controller or NPC policy) picks Intent
   apply intents (links.apply_verb / world catalog / fight)  -> moves
   events = links.resolve(i, moves)              # deaths applied, crush -> body, events -> scene events
   body step (thermal, bleeding with press, intox, pharma, needs) ; i += 1
scene_end(all, log) ; fold scene world back
```

### 3.3 Fire (link_fire)

Constants: `HESKESTAD_A = 0.235`, `HESKESTAD_B = 1.02` (Heskestad, SFPE Handbook: `L = 0.235·Q^0.4 − 1.02·D`, Q kW, D m);
`SIDE_SHARE = 0.5` (point fire irradiates one side of the body); `CLOSED_LIGHTS = {lantern}`; `SELF_FUEL = {torch}`;
`WOOD_KINDS = {campfire, torch}` (crackle). Referenced from sim/space/fire: `RADIATIVE_FRACTION = 0.3`,
`CONTINUOUS_SAFE_KW_M2 = 1.58` (API RP 521), `FLAME_LM_PER_W = 4π·1 lm / CANDLE_W` with
`CANDLE_W = 0.105 g/min /1000/60 × 43.8e6 J/kg ≈ 76.65 W` (Hamins 2005), `SMOKE_SMELL_G_M3 = 35e-6` (EPA PM2.5 daily norm,
approximation), `MIN_PLUME_WIND = 1.0 m/s` (Turner 1970), `FLAME_CONTACT_KW_M2 = 50` (fire_fuel), `OIL_LAMP_BURN_G_H = 5.46` (QUT 7780).

**Self-fuel (torch) rate:** `burn_kg_h = mass_kg / (burn_min/60)` from gear catalog (torch: 0.5 kg / 0.75 h = 0.667 kg/h);
material `mat` from catalog (`{timber: 0.5}`). Missing data → error (no guessing).
**Place-fire record → source:** for torch-like: `kg_h = rec.burn_kg_h` else if `rec.power_w` then `kg_h = power_w·3600 / H(mat)`
(energy conservation, `H = fire.mat_heat_j_kg`) else self-fuel rate. Explicit `power_w` overrides model power.
Cell record: `area = rec.area_m2 or side²` (no place area → whole arena), `sheltered = indoors`, radius `sqrt(area/π)`.
Default position `at = (0.0, 0.5)` × side (wall opposite the door, which sits mid-wall at x = side). `at` clamped to [0,1].

**Hand-held lights** (`_held`): every lit item not in a bag, held by someone on the arena →
`{id: "fire:hand:<item>", holder, pos = holder pos, lumen (catalog), power_w, reach_m = catalog length_m}`.
`power_w`: 0 if closed light or not an open-flame kind; torch → `fire.power_w({kind, burn_kg_h, mat})`; candle/lamp → by kind.

**Emitters** = lit place fires `(id, at, radius, P, None)` + held flames with `P>0` `(id, holder_pos, 0, P, holder)`.
**Distance to body surface:** holder of its own flame: `max(reach_m, r_body)`; else `max(hypot(Δ) − fire_radius, r_body)`,
`r_body = 0.259·height/2` (Drillis & Contini 1966), height from profile cm else 1.71 m.
**Flux on actor:** `q = Σ min(0.3·P/(4π d²)/1000, 50)` kW/m²; nearest fire = argmax individual q.
**Heat into body:** `heat_w = Σ heat_w_at(P, d, body)` (= flux·BSA·0.725·0.3·0.95) → `body.extra.heat_w` (thermal step).
Actor leaves arena → heat_w = heat_pain = 0 once.
**Burn dose** (`_burn`), per moment if alive:
```
if q <= 1.58: heat_pain = 0; return
dose += q^(4/3) * step_s ; t_eq = dose / q^(4/3)
rec = burn_from_flux(q, t_eq, body, side_share=0.5)          # pain time API RP 521 table; degree by TDU (O'Sullivan & Jagger 2004)
heat_pain = 1 if rec.pain else 0
if rec.degree > degree_applied[actor]: degree_applied = rec.degree;
    wounds = burn_wound(q, t_eq, parts, body, key="burn:"+actor, since_min=minute) (replace same-id wounds); emit Burned(cause fire)
    if degree >= 2: fear = threat_from(body, "fire", {baux}, rng, key "fear:{actor}:fire:{moment}") ; if shaken/panic emit Fear*
```
**Fire step:** `fire.step_fire(state, step_s, env)` with indoor wind=0, rain=0. Events: `source_out|burnt_out|out_rain` →
`FireOut`, `spread` → `FireSpread`. Place-fire power: lit source → `fire.power_w(src)` (campfire uses
`stack_burn_kg_s`, Babrauskas 1979 COMPF2); burning cell → `cell_power_w(cell, wind)`.

**Perception sources** (`sources`): for each lit place fire: light `cd = FLAME_LM_PER_W·P/(4π)`; size
`max(0.235·(P/1000)^0.4 − 1.02·2r, 2r, 1e-3)`; crackle `db_1m = config fire.crackle_db_1m` if wood (cell or campfire/torch);
smell: indoors → `range_m = side·√2` (full mixing); outdoors → strength function
`S(xy) = smoke_at(kg_s, along, wind, cross).g_m3 / 35e-6`, where `kg_s = P / H_dry(moisture)`, along/cross from wind
"to" bearing; upwind = 0. Wind < 1 m/s or unknown direction → no smell + gap. Held flames: same, located at holder,
`size = max(flame size, reach_m)`, light `cd = lumen/(4π)`; closed lantern = light only.
**Words for observer:** sight ≥ "motion" → fire label; hearing → Crackle; smell → Smoke (dedupe).

**Verb "step away from fire"** (offer if able & flux from others' fires > 1.58): move away from nearest fire by
`walk_speed(view)·step_s` along the ray fire→actor (if d=0 use +x), clamp to arena, sync fight pos. done iff moved.
**Port fire.warm:** target distance `d* = sqrt(heat_flux_kw_m2(P,1.0)/1.58) + r_fire` (inverse square: flux at d*
equals the continuous-safe level), `d* ≥ r_fire + r_body`; move toward that point by one walk step, posture=sit,
`finished=false` (continuous). Stop → finished.

### 3.4 Fire as actions (link_fire_acts + fire_acts_scene + fire_acts_grass)

**Scene start:** `fire_ok = O2 partial pressure ≥ FIRE_MIN_O2_BAR = 0.10 bar` (polity_base). If arena:
1. *Place fires from world* (`fire_hearths.derive(role, tech, cook, cold, dark, awake, fire_ok)`):
   - `role = room_role(place.id, kind, siblings, light, in_transit)`; modern tech with kitchen/room_hearth → gas burner not modelled (gap).
   - `cook` = local std minute within ±`MEAL_MIN=60` of `WAKE_FREE, LUNCH_FREE, SUPPER_FREE` (schedule).
   - `cold` = outside air_c < `HEATING_BASE_C = 15.5 °C` (CIBSE TM41).
   - `dark` = sun_elev < `CIVIL_TWILIGHT_DEG = −6°` (Astronomical Almanac), fallback `!is_day`.
   - `awake` = any living body not asleep.
   - fuel: candle = catalog candle mass; oil lamp = catalog `oil_kg` (= 5.46 g/h /1000 × burn_min/60); campfire/hearth/stove =
     catalog firewood `load_kg` (initial stack mass M0). Missing → gap, skip.
   - id `fire:w<n>`, position `rec.at × side`.
2. *Building for spread*: if place kind maps to a use (`fire_spread.KIND_USE`): room = scene place (area side², ceiling
   `ceiling_m(stature)`), plus sibling places (same parent) with known `area_m2` (unknown → gap, excluded); joins = graph
   links between them with `open = door.state == open`.
3. *Hazard fires* if `fire_ok`: `hazards::place_fires(world, site, at)[place]` with `at` = the scene's start on the
   minute scale of the site's ledger (we-sim `SiteState::ledger_minute`: local days since the epoch [NEW] (DECISIONS 29), not the world
   minute), so only a fire still burning at scene start is lit (a burnt-out one is not lit again): place is a room of the building →
   `ignite_room` (room fire); else → cells via `add_entries` (label burning grass if fuel = grass else room fire).

**Resolve per moment** (order matters):
1. `follow`: carried fires move to their person.
2. `aflame_step`: `left_s -= dt`; when ≤0 or source out → extinguish, uncarry.
3. `burn_down`: for every lit held item not in bag with `burn_min`: `lit_s[item] += dt` (world-persistent); when
   `≥ burn_min·60`: torch/candle consumed (registry + econ counter −1), lamp/lantern → state whole; emit FireOut(burnt_out).
4. Building: if any room burning → `fire_spread.step(b, dt)`; spread into *here* → one-shot "fire came from behind the door";
   elsewhere → one-shot "fire behind the wall"; "full" here → one-shot flashover line.
5. `room_source`: if here-room phase ∈ {growing, full, decay}: source `fire:room` = campfire-kind with
   `Q = room_power_w(room)` (EN 1991-1-2), `fuel_kg = max(0, e_total − e_rel)/wood_ncv(0)` (≥1e-6),
   `burn_kg_h = Q/wood_ncv(0)·3600`, `lit = Q>0`, position = ignition point or centre, radius `sqrt(area_burning/π)`.
   Not burning → source off. **Only "quench" extinguishes it** (fire_step does not).
6. `smoke`: if building has any released energy: `sm = smoke_of(b, here)`; if `visibility_m < side` → one-shot "smoke fills";
   each living actor: `FED += fed_co_per_min · dt/60` (ISO 13571). At `FED ≥ 1` (once): unconscious (`unconscious_s = 1e-6`,
   cause CO), standing/kneeling/sitting and not in water → lie_down; emit `CoDown`. No spontaneous recovery in scene
   (COHb half-life on air ≈ 5 h, Weaver 2009).

**Verbs** (`can_fire` = able (alive, awake, on arena) ∧ fire_ok):
* **Kindle** — targets: dead hearth/campfire in reach with fuel>0 (not room, not carried, not `fire:c*`/`fire:t*`), or new
  fire if actor holds wood items. Reach = `fist reach 0.7 m + r_body`, measured to the fire edge (`+radius`).
  Steps: tinder moisture `fine_moisture_pct(env)` and `air_c` required (else gap, refuse). Wood moisture =
  `wood_moisture_pct([(water_share, kg)])` where `water_share = soak/mass` for wet items, 0 dry, unknown if wet without soak
  → refuse before roll (new fire only). If `!can_burn({campfire, moisture})` → FAIL line, wood kept, no roll.
  Method = first of `fire_kindle.methods(held, flame_at_hand, true)`; `fire_kindle.kindle(method, moist, air, wind, craft_skill,
  rng, key "fire_acts:kindle:{actor}:{int seconds}")`. Lit → new source `fire:k<n>` campfire, `fuel = Σ wood kg`, consume wood;
  or relight the dead hearth.
* **Feed** — first wood item into a lit fuelable fire in reach: mixture moisture by mass
  `wood_moisture_pct([(old_pct/100, fuel_kg), (w, kg)])`; `fuel_kg += kg`; `fuel0_kg += kg` (stack M0 grows); consume.
  Unknown water share → refuse. A soaked log can put the fire out on the next step (model).
* **Set fire** (offer needs flame at hand = lit item in hand or lit fire in reach) — targets: own non-worn items whose material
  sustains flame at the world O2; persons in reach wearing burnable clothing; the house (room phase unlit/out); grass (field place,
  not already lit).
  - room → `ignite_room`, `ign_at = actor xy`.
  - grass → grid (`fire_acts_grass`): cell edge `= sqrt(π·reach²)`, `n = ceil(side/edge)`, `step = side/n`; cells
    `fire:g<i>_<j>` fuel grass with moisture `fine_moisture_pct(env)`, area step², only the cell under the actor burning;
    links to left (bearing 90°) and lower (0°) neighbours at distance step. Success iff `moisture < FUELS.grass.mx` (moisture of
    extinction, Anderson fuel model 1).
  - person → `catches(mat, hold=step_s, O2, air_c, water_share)` for each worn burnable; caught set → source `fire:c<n>`
    campfire with `mass = Σkg`, `power = Σ garment_power_w(kg, mat, stature)`, `burn_s = garment_burn_s(stature)`,
    `burn_kg_h = mass/burn_s·3600`; carried by victim, aflame record; garments consumed.
  - item → `catches(...)` then `can_burn(moisture)` → source `fire:t<n>` at actor, burns as a firewood log [assumption], item consumed.
* **Torch** — unlit torch + flame at hand → item state lit, in hand (the flame is then handled by link_fire).
* **Quench** — targets: aflame people in reach (incl. self), own lit items (not in bag), lit sources in reach (not room, not cloth,
  not carried), room fire if burning, burning cells in reach.
  Water: items named water/flask in hands; `cooling_w = water_cooling_w(Σkg, dt, water_temp or air_c)` (needs a temperature).
  `cover = π·reach²`. person → off immediately; item → whole; source → `extinguish` (small fire out in one moment, always ok);
  room → `fire_spread.extinguish(b, room, cooling_w, cover_m2)` (criterion inside fire_spread); cells → first cell with
  `area ≤ cover` or `cooling ≥ cell_power` goes out. Water consumed only for room/cells success.
* **Flee fire** (offer if danger: building burning or own FED>0, or any burning cell): run speed × step_s toward door (indoors with
  door) else away from nearest lit fire; done iff moved. [Rust, DECISIONS.md 54: not offered to who cannot run.]

**Ports:** `fire.heat` — query ("is there a lit fire in reach?" → `{lit, kind}`), or heat-in-pot:
`need = m·c·(T_goal − T0)` (boil: goal = world boil point at sea level, water count = round(pot cap kg) water units held;
melt: `m·(c_ice·ΔT + L)` with `T0 = min(0, air)`; warm item: goal `REHEAT_C = 74 °C`, area = pot area or lump area);
per moment `J += absorbed_w(50 kW/m², area, P_fire)·step_s` (contact flux capped by fire power); done → `acts_heat[item] = {c, minute}`,
melted snow → +water units. `fire.fan` — no model (gap, ok). `fire.light` — ok while lit item in hand. `fire.dry` —
flux at actor (link_fire) × 1000 W/m² into drying.

### 3.5 Water & earth (link_water_acts) and items (link_items_acts)

* **water.draw**: needs a container (first held item with capacity; `cap_kg` from items.CAP_L), `full = max(1, round(cap))`
  water units (1 unit = 1 kg). Method rain: not indoors, rain_mm>0; per moment `acc += rain_kg(rain_mm, pot_area(cap/1000), step_s)`
  (1 mm on 1 m² = 1 kg); add `min(floor(acc), full−got)` units; finished when full. Otherwise needs open water: env water depth>0,
  or place kind/tag in elements data `place_water`, or a finished own ice hole feature here; adds `full` units at once.
* **water.carry**: ok iff holds water. **water.pour**: dest "fire" → delegates to Quench on nearest lit fire in reach; dest = a
  body → `water_kg += min(n, hold_kg − water_kg)` on clothing; else ground. `n = min(have, max(1, round(amount or have)))`.
* **Timed earthworks** (`el.dig_ditch→ditch/dug, el.dig_pit→pit/hole, el.dam→dam/debris, el.drain→drained/dug,
  el.break_ice→ice_hole/debris`): job `{need_s = call.seconds (family cost: ЕНиР norms / field manuals), done_s}`;
  each moment `done_s += step_s`; finished → feature `{kind, by, frac:1, minute}` at place + trace; stop → feature with
  `frac = done_s/need_s` (partial work persists). Re-plan or class change resets.
* **water.wallow**: water depth>0 or surface mud/shallow_water → clothing soaked to hold; snow → melt
  `snow_melt_kg(SKIN_C, clo, area = BSA/2 (or 0.9 m²), secs = data work.wallow.base or step_s)` into clothing.
* **water.dry**: sun flux `solar_w_m2(sun_elev, cloud)` (0 indoors) → `dry_with`: loose item → `dry_loose`; worn/self → `dry_worn`.
  `dry_loose`: thermal.dry_step over cloth area; dry when water ≤ `DRY_KG = 1e-3` kg. `dry_worn`: extra drying only =
  `base − hot` difference of two dry_step runs (body step already dries by ambient). Unknown air_c or rh → refuse `no_env` + gap.
* **hazard.shelter**: records shelter per person (no wind/rain body model yet → gap once); build_shelter is a timed job.
* **items.act**: core primitive → item verb (`grasp→pick_up (draw if from own belt/sheath/bag/back), release/place→put,
  transfer_possession→give, throw, wear, doff→take_off, search, hide, stow`); registry change + econ counter deltas
  (registry is re-synced from econ counters, so both must change).
* **items.props**: kind, spec, mass, size, state, owner, slot, cap_kg, lumen, burn_min, length_m, core props, element tags.
* **exchange.transfer**: giver = source if present else actor; patient "money"→cash; amount default 1; both present, enough held.
* **law.qualify**: events (explicit, or society keys `insult→insulted, trespass→trespass, theft→stole, damage→damaged`)
  → `law.qualify(ev, laws of actor's country)` → `law.consequences(ev, witnesses, …, victim_alive=true, actor_left=true)` →
  case `{minute, event, steps}` queued in society world law queue. Witnesses = present, alive, awake, not actor/victim.

### 3.6 Hazards (link_hazards)

Constants: `CATCHUP_DAYS = 366`, `KEEP_DAYS = 30`, `COM_SHARE = 0.55` (centre of mass height / stature, Winter 2009),
`BURIAL_DEATH = 0.7` (≈30 % survive burial after 35 min without organised rescue, Brugger et al. 2001 Resuscitation 51:7 —
unverified), `COLLAPSE_LETHALITY = 0.1`, `INJURED_PER_DEATH = 3.0` (sim/hazards/ground), `STRIKE_DEATH = 0.1` (Holle; 70–90 %
survive), surfaces indoor wood / outdoor soil, outdoor place kinds `{street, yard, market, field, pier, water}` or light outdoor.
Config parameter `hazards.grain_demand_elasticity` (negative; no default here, but s10 3.10 gives -0.3, which the engine uses when it
is unset: owner to settle, DECISIONS 29).

**Site:** (planet, lat, lon) → `site_of(planet, lat, lon)`; frequency tables in Earth years scaled by
`per_year = 365.25·(DAY_S/60)/day_min` (world days per Earth year); cache by (seed, settlement, lat, lon (5 dp), day_min), LRU 16.
Settlement radius `settle_km = sim_footprint_km(residents)` [NEW] (DECISIONS 29; replaces `sqrt(Σ place area / π)/1000 km`, else
`city_km/2`): the disc of the plots of the materialised residents, `sqrt(max(1, residents)/3000 per km² / π)` km; daily step and
scene use the same function.

**daily(world, day):** `start = day` if never stepped else `last+1`; if `day−start+1 > 366` → gap and start = day−365.
For each day d: hourly weather (`n_h = max(1, round(day_min/60))`, `t0 = d·day_min/60` h), month climate (cached per month),
`events += step_day(state, site, tables, hours, month, d, day_min, settle_km, dice)` + house fires (hazards_wide).
Dice = `make_source(world.seed, "hazards")` (keyed: each roll is `u01(dice, *key)` → order-independent). Keep events with
`day ≥ day − 30`. Apply consequences of every not-done event whose absolute minute `day·day_min + minute ≤ world.clock`,
sorted by (abs minute, id). Then wide effects (other settlements, gear on places). Trim done/applied to alive events.

**Consequence of an event e:**
* log + rumour (eyewitness knowledge into the world ledger).
* drought / drought_end → price: `loss = min(0.95, e.loss)`, `factor = (1−loss)^(1/el)` (3 dp) when el<0 and loss>0; drought_end removes.
* not near, wildfire, volcano_signs → nothing more.
* flood: if `depth ≤ last flood depth` and not onset → no new victims; else update.
* hit places: landslide/mudflow/avalanche/lightning_fire → `_hit_places` (n draws `i = floor(u01(e.id,"place",k)·N)`, dedupe;
  lightning_fire indoor only); house_fire → its place. [NEW] (DECISIONS 29) lightning_fire makes one draw `u01(e.id,"place",0)` over
  the modelled buildings, each hit with `min(ROOF_COLLECT_KM2 / disc, 1/buildings)` (disc = `π·settle_km²`); the rest of the draw is a
  roof that is not modelled (no place hit).
* For every place p: `collapsed` = (not outdoor) ∧ (slide kinds: p ∈ hit | quake/eruption: `u01(e,p,"col") < share` |
  storm: `u < share`). [NEW] (DECISIONS 29) `share` is that of the place's building class and roof (`collapse_share_of`):
  quake: `e.collapse` for timber walls, another class `collapse_share(mmi + shift)`, but 0 for every class below MMI 6
  (unshifted `mmi`; s10 3.10); eruption: `e.collapse` for a timber roof, another roof its own ash-load curve;
  storm: the lognormal gust curve of the class (`WindFragility::Lognormal`, default), or
  `{3:0.5, 4:1.0}[level]` for every class under `WindFragility::Legacy` (EF median-damage rule: at the threshold half of houses
  collapse). Class and roof come from `we_sim::hazards::building_class`, for the daily step and for the scene place.
  Damage level: hit (≠lightning_fire), burnt indoors or collapsed → 4; quake/storm → `min(3, level)`; flood depth `0 | <0.5→1 | <2.0→2 | else 3`;
  tsunami → 4 if `wave_m > site.elev_m` else 0; eruption → 1 if `ash ≥ 0.01 m`. Keep max level per place.
* lightning_fire / house_fire → hit places burning with fuel timber at the day-state timber moisture.
* wildfire_reach → outdoor field/yard/forest places burn, no other outdoor place [NEW] (DECISIONS 63) (fuel e.fuel or grass, moisture e.moisture) with damage 2; indoor places burn
  with `u01(e,p,"ember") < e.bldg_p·ember_factor` and damage 4; `ember_factor` of the building class [NEW] (DECISIONS 29): timber 1,
  earthen and masonry 0.5, concrete 0.2.
* People (alive, in graph, not harmed in scene for this event, body exists and not `scene_held`): wildfire_reach at burning place
  → fled. If that place is the person's home or an indoor place of it, a fled record, once per person and home [NEW]
  (DECISIONS 29, 63); a flight from any other place is only the event `fled`, for every fire, and costs no home. **Harm** `_harm` with `u = u01(e.id, who, "harm")`:
  - eruption with pyro → killed by pyroclastic cloud, whether or not the place collapsed [NEW] (DECISIONS 29).
  - collapsed: `u < 0.1` → death "under rubble"; `u < 0.1·(1+3) = 0.4` → crush wound; else fall wound (knock).
  - quake: `mmi ≥ 8` → fall wound.
  - storm & outdoor: `u < trees·cover` → crush.
  - flood: `u < drown_share(depth, fast)` → drowned. `drown_share = Φ((ln h − μ)/s)`, fast μ=1.46 s=0.28, slow μ=7.60 s=2.75
    (Jonkman 2008, Nat. Hazards 46:353; fast zone = rise ≥ 0.5 m/h and depth ≥ 2.1 m).
  - tsunami: `u < e.death` → carried away.
  - slide kinds, place hit, outdoor: `u < 0.7` → buried (death) else crush.
  - thunder outdoor: `p = ng · strike_area_km2(h)`, `strike_area = π·(0.84·30^0.74·max(0.5,h)^0.6)²/1e6` km² (Eriksson 1987,
    I = 30 kA median); `u < p` → `u01(...,"strike") < 0.1` death, else burn wound severity 2 on a random part.
  - crush wound: part = `pick_part(body, 1 + floor(u01(..,"part")·100))`, kind crush, severity 4, bleed = `bleed_rate(4, crush, part)`.
  - knock: `fall_wound(kg, 0.55·height, surface, dice, key, g_site)`.
  - no age → no body: deaths still decided, wounds skipped with ONE gap per call.
  Wounds appended to `body.wounds`; deaths → `apply_deaths`.
* Displacement: anyone whose home place, or an indoor place of that home ([NEW] DECISIONS 63), has damage level ≥ 3 from this day and not yet displaced from that home ([NEW]
  DECISIONS 29: who was rehomed can lose the next home) → record. [NEW] (DECISIONS 29) Rust does not rebuild the housing graph at
  the loss: `Engine::refresh_places` does it at the next standard midnight or listed input (w1 3.21.1). Until then `ext.home` still
  names the lost place and `Displaced.home` marks it as lost; graphs the state has moved on from are saved in `Snapshot.places`.

**Scene:** `scene_start` stores site + `fired:set`, the hourly weather rows of the scene's local day (`HazardScene.weather`), and `building` = wall and roof class of the scene place
(`we_sim::hazards::building_class`), and `homes` = the places of the daily step (`we_sim::hazards::home_places`): slides and roof
strikes are drawn over `homes` plus the scene place [NEW] (DECISIONS 29). Window `[minute, minute + ceil(step_s/60))`, in
ledger minutes [NEW] (DECISIONS 29): `minute` = scene minute + `HazardScene.ledger_off_min`, the offset of the site's local-day clock
(`SiteState::ledger_minute`), fixed at scene start. A `site_of` that fails → gap `hazards.site`; no site facts at all → gap `hazards.no_site`, also
when only thunder strikes.
`events_between(m0,m1)` = events with `abs < m1 ∧ abs + dur ≥ m0`.
**perceive** (adds percepts, sign table `HW.SIGN[sign] = (channel, level, bearing, what)`):
quake now → vibration (threat) + rumble; tsunami/slide/eruption now → own sign (threat); eruption with ash ≥ 1 mm and outside
view (outdoor/window) → ash; volcano_signs at moment 0 → tremor; storm → wind (threat if now) + trees if trees·cover>0; flood →
water noise + (seen outside) flood (threat); wildfire_reach when the scene place itself is not burning → smoke smell (threat) +
fire near (seen outside); thunder in an hour the moment touches (the thunder flag of that hour's row in `HazardScene.weather`, on the
ledger clock) → thunder; outside view → far fires: smoke by day / glow by
night, and smoke smell if any active far fire's plume (`fire_burn_kg_s(fuel, ros, front_m)`, downwind distance
`dist·cos(wind_from − bearing)` > 0) reaches `≥ 35 µg/m³`; moment 0 and place damaged → damage sight (level figure).
**resolve:** for each near event starting in the window, not fired, kind not in {thunder, drought, drought_end, wildfire,
volcano_signs}: emit `Hazard(kind)` (public), compute collapse for scene place, then for each living actor: fear —
flood → `threat_from(water, {depth, flow})`; else expected lethality `_expected` (collapsed → 0.1, an eruption max(0.1, death); tsunami → death;
eruption → death + 0.1·collapse; quake indoor → 0.1·collapse; storm outdoor → trees·cover; slides → 0.7 outdoor / 0.1 indoor)
(`collapse` = the collapse share of the scene place's building class and roof, not the event's own figure; at least the home-fire
death share `HOME_FIRE_DEATH_P` = 0.00433 (DECISIONS 89) where the event set the scene place burning [NEW] (DECISIONS 29))
→ `threat_from(strike, {lethality})`, key `"fear:{actor}:hazard:{eid}:{moment}"`; harm as above (scene profile); deaths → Death
event; record actor in `applied[eid]` (daily won't harm them again). [NEW] (DECISIONS 29) Without `building` (a host that set the
site but not the building) → gap `hazards.no_building`: `Hazard(kind)` is still emitted, fear and harm are skipped and nobody is
recorded in `applied[eid]`; no default class is assumed. [NEW] (DECISIONS 63) An outdoor scene without a place kind (a host that did
not set `place_kind`) when a wildfire front arrives → gap `hazards.no_place_kind`: its ground is taken as not burning. A person a wildfire drives
out (`Fled`) is not recorded in `applied[eid]`: the daily step settles the loss of the home.
**scene_end** [NEW] (DECISIONS 29): when a person leaves (`hazards::leave`) and at the end for the rest, their
rows of `applied` go back into the ledger (a local midnight while the scene is still open must not settle the event again for who
left), and the stored fear (`mind.fear`, s07 8.5) of the living the scene's hazards threatened, hurt or burnt is raised to 100 × expected
lethality or the s06 3.18 threat level of the hazard wound received, whichever is higher (a burn: the intensity of its fear check), at least the panic floor (90) for who is in Panic, calmed for the minutes since the
threat (from the start of the event, not of its moment). An event frightens a person once, when it is settled for them at its start; one that
was already going on when the moment began frightens nobody anew. The scene has rolled its fear save already; there is no second roll. Each rise is a `FearChanged` in `HazardScene.raised`, which
the host logs and acts on. A save that cannot be made → gap `fear.save`; no panic level in the body config → gap `hazards.fear_level`;
a sheet that gives no body for the threat level of a wound → gap `hazards.wound_fear` (the fear of the threat is still stored).
**Port hazard.at** → kinds now, burning (`burning_at` the window start), damage, outdoor.

### 3.7 Space (link_space)

Constants: `ZONE_ABLE = {stand, kneel}`, `DOWN = {lie, under}`, run sound key "run" (perception tables), sight threshold
"silhouette", seed bits 62. Crowd constants (crowd_flow): Weidmann 1993 `v0 = 1.34 m/s, γ = 1.913, ρmax = 5.4`,
`flow_speed = v0·(1 − exp(−γ(1/ρ − 1/ρmax)))`, `flow_rate = ρ·v·width` persons/s; Fruin touch 0.28 m²/p; Still 2014
danger 5.0 p/m², crush 6.0 p/m².

* **install:** set scene-service walking speed port: human on land with age → `locomotion.speed_ms({age}, walk)` (m/s).
* **scene_start:** reset state; if arena and fight: real sides (exclude `solo.*`) → `scene_formation.build_all(arena, side_of,
  heights, weapons)` → place → push positions into fight → `fight.formations`.
* **before_inputs:** for each formation, out-of-rank = off arena, posture DOWN, fled last moment, or forced fight move = flee
  [Rust, DECISIONS.md 54: also a filler who can no longer walk to his slot; who cannot walk is not picked as a filler];
  `maintain(...)` (holes filled from behind), events → pending; then `threats(arena, forms, sides, reaches, weapons, heights)` →
  morale events per actor; add `neighbors_fleeing{count, of}` from last moment's flight.
* **resolve** (step_s required): classify moves — fight key flee → fight_fleeing & fleeing; verb flight → fleeing; leave verbs or
  flee key → leaving; chase verb with target id → chase map. Then:
  1. pending formation events.
  2. **crowd crush:** for each actor, local density ρ; if `crush_force(ρ) > 0` → `crush_events(ρ, step_s, seed, height)`
     (seed from scene rng key `space:crush:{moment}:{a}`) → ChestCompression{ventilation, seconds} / KnockedDown (→ posture lie).
  3. **chase:** for each chaser: target "stays" if lying, body-grabbed, or fleeing by fight move. Stays ∧ fight move-budget reaches
     → Caught. Not staying → `disengage_exposed` → BackExposed events. `pursuit.chase_step(arena, target, [chaser], step_s,
     speed_fn, target=goal)`; speed in water zones = `crossing_m / crossing_time_s` (ford; deeper than shoulders → swim).
     Caught / exited or `escaped(sees, hears)` → GotAway. *sees*: in view ∧ line clear ∧ `level_index(forest_level(sight_level(d,
     h, lux, moving), d, place.sight_path_m)) ≥ silhouette`; *hears*: `d ≤ max_range(db_run, background(bg_sources, loss via
     barriers), need noise, hearing_loss)`; deaf (∞) → false. [Rust, DECISIONS.md 54: a quarry who cannot run does not get away over the edge;
     an unknown run speed is the gap `space.no_run_speed`.]
  4. **door throughput** (two-phase): `exit_held(leaving)` may be called by the host *before* departures; plan:
     `avail = exit_carry + flow_rate(ρ_arena, door_width)·step_s`; if `ahead + n ≤ avail` none held; else sort leaving by distance
     to door (then id) and hold those after index `floor(avail) − ahead`. Single leaver never held. `carry = max(avail − passed, 0)`
     only while someone is held, else 0. In resolve the plan is committed once per moment; late leavers (fight flight) use the
     remaining capacity. Held → DoorJam events and `held_at_exit`. [Rust, DECISIONS.md 54: a fight fleer who cannot run is no
     late leaver.]
  5. **flight contagion:** for each observer seeing fleeing own-side actors: `{count = own runners seen, of = max(visible own, count)}`
     → next moment morale `neighbors_fleeing`.
  6. **zones:** inside density ≥ 5.0 p/m² → ZonePacked; contested (capable members of ≥2 sides) → ZoneContested once;
     else `taken_by` side ≠ last → ZoneTaken, `objective_done = side` (scene end rule).
  Changed positions → replace arena and push to fight.
* **scene_end:** scene_xy (+ a prose "author block" — DROP).
* **Chase verb:** offered only in fight scenes or scene kind chase; targets = actors on arena the actor can name. [Rust,
  DECISIONS.md 54: not offered at a chase speed of 0 or an unknown one.]

### 3.8 Perception glue (link_perception)

Config `perception.meets_by_relation = 10` (meets credited to a known relation; with `MEETS_SCALE = 3` familiarity
`1 − exp(−10/3) ≈ 0.96`). `FIST_REACH_M = 0.7`. Gesture size "big" (whole arm). d100 dice.

* **scene_start:** reset; door width (`opening_width_m(link, door, build)`; missing → shoulder width of tallest body
  `0.259·h`, gap unless outdoor); barriers fn = `room_barriers(rect, door_xy, closed, door_loss_db, wall_loss_db, width)`
  (wall loss from the building type of the place; closed door loss from the door's building; missing → fallback + gap).
* **before_inputs / resolve:** battle background = midpoints of every opposite-side pair within `max(reach_a, reach_b)`
  (weapon reach in hand else fist 0.7 m) → `battle_sources(mids)` → `bg_sources`. Resolve also records hearing levels for
  speakers not yet recorded (call `hears` with other simultaneous utterances as maskers).
* **perceive:** (1) gestures from earlier moments → for each observer on arena with the gesturer in view:
  `gesture_seen(big, obs_xy, facing, 360, src_xy, d, lux, blocked = !line_clear)` → sight percept level figure, what =
  (gesture, sign), bearing word: ≤ `HALL_PERSONAL_M = 1.22 m` (Hall 1966) "near", else front/left/right/rear sector
  (Spector 1990). No lux → gap. (2) recognition: known people (relation ties) with `meets = 10`, last meeting; first percept of
  each known src → `recognize(ties, p, fam, dice, moment)`; known → flag familiar on all its percepts. (3) attention
  `select(marked, carry = unnoticed from last moment, familiar)` → noticed / missed (missed carried). Output = noticed only.
* **understood_for(speaker, listener, text, level):** languages of both (else "full" + gap); common language or speaker's first;
  `heard_text` → mode full|gist|words|foreign|none; accent flag → own accent if listener is native in speaker's home language.
* **Crowd policy without a model (KEEP as NPC policy):** for each crowd member: if any noticed percept has flag threat → first
  offered row among flee verbs (run, run away, leave), else wait; else wait.

### 3.9 Society glue (link_society)

* **install:** world hooks for transfer, obligations add/pay (give, sell, buy, lend, promise, return).
* **daily:** overdue obligations → broken; ties of creditor and witnesses shift by tie rule "not_repaid".
* **scene_start:** profile per person: status (`status_of(person{econ, age, sex, post=rank}, ctx{laws, urban by housing,
  country})`) + gear signs (`weapon visible` if weapon item in hand/sheath/belt/back, `armor` if any physics armor worn);
  languages (stored or derived from birth province); literacy (stored or `literate(age, occupation, tech_k, seed)`); job.
  Side specs from members' signs + native language; relations (hostile if fight); groups + command chains; captives from world.
* **perceive:** for each observer and each perceived present source: best sight step, hearing level → `guess(side_obs, spec,
  sight, heard, specs, relations)` → Own|Enemy|Unknown. Percepts unchanged.
* **Order** (offer iff someone present is under actor's command by group or job `command_power > 0`): needs speech; addressee by
  name or all; `heard = hears(actor, present, volume)` (none → fail [NEW] (DECISIONS 29): an order nobody hears is an outcome, not missing data, so no gap); understood = heard ∧ language full (or unknown);
  `command.reaches` → recorded with relation word per recipient. Orders fade by `until` and for a recipient after their next move.
* **Address own (hearten/hold/charge/incite) / intimidate one enemy** (offer only in fight; intimidate one row per enemy):
  hearers = same side (or the single target), with `trust` from ties, heard = level words, understood; `weight =
  status.weight(speaker, hearers)`; `group_social.address_group(me, weight, hearers, kind, rng, key
  "society:{seconds}:{actor}:{kind}", persuade)` → per hearer fear delta (accumulated in `fear`, consumed by fight morale as
  `fear_shift`, clamp 0..100 after adding) and tie shifts.
  [NEW] (DECISIONS.md 41) The Rust signature and the refusal rules are in s04b E.4: each hearer gets its standing count from
  `refusals` for this (speaker, hearer, kind), and the count after the address is written back when it is > 0; a sleeping hearer is
  not reached. A speaker who cannot speak is refused with `NoWords` (nothing is said, no public event). When no hearer gave an answer
  (each was unreached or stopped by a speech barrier), the result still carries the public event and the speech, but the action is not
  done and its reason is `NoWords`; no refusal is counted.
* **Captives:** surrender move → Asked; verbs accept (→ Held, tie event "spared"), disarm, bind (`can_fight=false`), guard,
  release (tie "spared"). Persisted to world.
* **scene_end:** captives to world; fight events from log: engagement tally (`OUT_OF_CODE: died/drowned→dead, wound→wounded,
  fled→fled`, captured = held) per side group ([NEW] who walked out of the scene counts as he left it: fled if the fight was live,
  wounded if he got the wound here; DECISIONS 69); law: `LAW_OF_CODE: hit→struck, wound→wounded, died→killed`;
  `self_defence = the victim struck, wounded or choked the actor before the actor first did so to the victim` (an aggressor does not
  gain it by being struck back); a choke is no law code of its own, but the first one counts as an attack, before the blows of its
  moment. Killer: a death by asphyxia is a killing by the holder who choked the dead in that moment, any other death by the last one
  who struck or wounded him; nobody → no case. A person who dies in his world body has no `died` row: at scene end his killing is the
  last choke (asphyxia) or the last wound (blood loss, wound), with that act's time, witnesses and self-defence; any other cause →
  no case (deviation from the Python rule "victim already struck the actor", DECISIONS 38). Witnesses = observers who saw the
  actor; `law.consequences`.

### 3.10 Body glue (link_body)

* **scene_start:** body clock = world minute (+ day minutes); needs from world (hunger, thirst, sleep debt, asleep) →
  `note_needs` (pain, wake chance). Missing → gap once.
* **perceive:** asleep body with any percept flagged "woke" → wake (cause noise). **wake_fn** for perception: per call
  `wake(st, level_db, roll(key "wake:{actor}:{seconds}:{counter}"), noise_db)` (sleep phase, ambient masking).
* **resolve:** (a) idle fight packet → forced events; (b) take & clear `fight_facts`; (c) new wound ids since last moment →
  threat = max over new wounds of `threat_level(strike, {wound})` (100 × wound lethality, by the rule of
  `self_wounded` in 3.11: physics first, the table as fallback and as the floor of a burn or a frostbite, lethality 0 = no check; the wounds an
  actor brings in, at scene start or on a later admission, are not new) → `fear_check(threat, key
  "fear:{actor}:{moment}")` → Fear events; (d) raw-fact threats: strike codes `{hit, free_strike, miss, parried, dodged}` on a
  target not wounded this moment (miss/parry/dodge only if aware) → `weapon_aimed{p_hit, wounds_expected = expected_strike_wounds(
  weapon_phys, impact_speed, target_mass, body, armor)}`; water codes `{swept, into_water}` → `water{depth, flow}`; worst per
  (who, kind) → `threat_from(kind, ..., key "fear:{who}:{kind}:{moment}")`.
* **Verbs drink / take:** offered only if the person holds a counter item that looks drinkable / like a remedy *and* the
  substances table has it. Table (config `body.substances`): `{name: Drink{ethanol_g, fed} | Drug{substance, dose_mg, spec?} |
  Antidote{substance}}`; ethanol grams = volume·ABV·0.789 g/ml (CRC). Drink → `intox.drink(st, g, fed)`; drug → `pharma.add_dose`;
  antidote → `give_antidote`; one unit consumed.

### 3.11 Fight glue (link_fight, link_beast, link_creatures)

* **static ports** (install): step seconds, distance, rel_angle (temporary arena padded by body radius), push_chain (formation),
  species_can, natural weapons (info.weapons → physics WEAPONS names → mass-based `natural_weapons_of(mass, carnivore, human_mass)` →
  Gap), water_at, strike_wound, fall_wound with planet g.
* **scene ports** (scene_start, removed at scene_end): aid, drag_plan, hold grip, duration_s, swim speed, move speed (locomotion
  env: surface → TERRAIN key, slope = tan(slope_deg), indoors, lux; worn armour mass Σ ARMOR_MASS_KG), head_under, env_advance, morale.
* **morale port:** requires info traits/stress/cohesion and dice. Events: `own_fell_near{count, of}` (allies with codes fell/died/
  fainted/collapsed/drowned, those who fell after the fear phase of the moment before, and those who fainted or died
  outside the fight since its last moment, in the world body or by a hazard, or passed out from blood loss alone, between two
  moments or inside the last one; each fall once, DECISIONS 38), `dark` if `skill_modifier(lux) < 0`, `water` if standing in water, `self_wounded{lethality}` (max of
  own wounds this moment: physics `wound_lethality`, else table `fight.self_wound_lethality = (0.0, 0.05, 0.15, 0.35, 0.6, 0.9)` by
  severity 0..5; for a burn or a frostbite, which never bleeds, the higher of the two; a wound of lethality 0, such as a closed bruise that does not bleed, raises no event, so on its own it
  causes no fear check, DECISIONS 38), plus space morale extras (first of each kind). No events → no fear check. `x = fear_intensity(...) + fear_shift`,
  clamp [0,100]; `save_fear(sheet, save_input(x), dice, dkey(fight, fear, moment, actor))`; effect ≠ none → returned.
  [NEW] (DECISIONS 29) A fear check that cannot be made is a gap (`fight.morale.intensity`, `fight.morale.sheet`, `fight.morale.save`;
  subject `actor:error`); the fear already held in the scene stays in force, and a panic of the fight is not calmed by it. Every `gap`
  event of a fight moment becomes a `Scene.diag` row of the Fight link.
* **before_inputs:** fight env `setdefault` lux, surface, slope_deg from place ground. A fighter who left the scene is Fled; his
  body takes no part in the fight's moments (DECISIONS 38).
* **resolve:** arena ← fight positions/facings (clamped) and ground items; release grapples beyond reach, by the fight's
  release rule: the last body hold also ends the captive's Grabbed status and condition, and the world hears it.
* **link_beast:** each moment, for fight bodies that are creatures without mind: info `{kind: beast, species, species_card, eats, hungry = alive ∧ carnivore ∧
  full_min ≤ minute, mass_kg, weapons}` (eats = the fauna species of the diet, plus sapient for a man-eater; card: DECISIONS 42) and hide armour into `gear.worn`; beasts missing from arena are placed from creature metres
  (`from_scene`, clamped).
* **link_creatures:** creature body = `anatomy.individual(fauna_of(seed, ANIMALS, g, t_mean, flyers)[sp], seed, id, age, human_mass)`;
  place temperature: open scene ground t_c else point t_mean. Human population params (heredity by country, nutrition by food_months,
  climate) and parents. **creature.react port:** feed prims `{transfer_possession, place, ingest}` and (tame or hungry) → eat;
  tame/restrained/trapped → stay; predator diet "prey", hungry, eats humans → attack; touch prims `{strike, grasp, bind, throw, cut,
  body_contact, control_creature}` or `dist ≤ flee_m` (beasts.json) → flee: move away by `speed(m/min)·step_s/60`, clamp to
  `[0, SIZE_M]`, mark fled; else stay.

### 3.12 Touch, approach, hands

* Reach = `fight.arm_reach_m(state, actor)` (fist 0.7 m or beast natural weapon). Target resolution: named → that person; no
  name/pronoun → the single other person, else nearest.
* **Touch**: in reach → public Touch event to target next resolve; **Check breathing**: dead or breath none → "not breathing";
  unconscious → hoarse/breathing; hoarse set `{gasping, choking, coughing}`; held → holding breath; else normal (private feel).
* **Press wound**: own strongest bleeding schema wound (`bleed_ml_min > 0`, tie by id) and ≥1 free hand → `press{wound: 0.2}`
  (`PRESS_FACTOR = 0.2`, bleeding multiplier) in body actions for this moment only.
* **Approach** (no fight): offer people on same arena place with `d > HALL_SOCIAL_M = 3.66 m` (Hall 1966) when the actor can walk
  (on arena, not lying, not bound, walk speed > 0). Apply: `move(toward=target, max = walk_speed·step_s)` stopping at body contact
  (2·r_body); arrived iff `d ≤ 3.66`.
* **Draw / stow / drop / show palm:** draw own weapon/shield from sheath/belt/back/bag if `grips ≤ free hands`; stow to the slot it came
  from, else catalog carry slot, else bag. Duration = `timing.action_seconds(draw|stow, body, slot)`; registry changes now, but fight
  hands see the item only when `seconds ≥ ready_s = now + duration` (multi-moment draws: shield from back, item from bag).
  Drop: put at feet (fight pos) using grab duration [unverified]. Show empty palm: ≥1 free hand → gesture (perception).

### 3.13 Knowledge & world data

* **knowledge:** every moment collect `(speaker, listener)` pairs from hear_graph; at scene end each pair → `rumor.meet(minds,
  a, b, tie_ab, tie_ba, {}, now, seed "{seed}:rumor:{scene_key}:{minute}")` (shared world ledger). trust_of = tie {close, trust}
  in −100..100 or None (neutral).
* **worlddata:** install → world data store, rebuild housing graph, langs, gear sync, polity; daily → same + work attendance for
  previous day, law: take new cases, step; scene_end → new engagement records → war score (`apply_engagement`, side → country by
  majority vote of cast settlements, tie → smaller country id), law step.

### 3.14 Actions by family (link_acts, acts_route, link_acts_*)

**Dispatcher for a free intent** (`run_text`): 1) existing action named at the start → same handler (no duplicates);
2) family router: first recognised verb lemma → families in fixed priority
`ORDER = violence, talk_society, knowledge, play_art_faith, food, land_animals, craft, elements, body_care, motion, things_exchange,
trades` (narrow before broad); first family whose adapter returns non-None executes; craft also tries its own parser;
3) (LLM translator → DROP); 4) "demand to another" (imperative aimed at someone) → speech delegate, not own action;
5) core generic pipeline (parse → decompose → judge → cost → roll → outcome); 6) else failure feel.
Only the first clause is executed; remaining clauses are reported as "left undone".

**Generic family pipeline:** facts (only what the actor perceives/holds) → `judge` (ok / refuse reason) → plan (may be a delegate)
→ cost (seconds, MET, process?) → roll (`physics check` with skill, difficulty shifted by family "shift steps", key per family
counter) → port call (`primitive = plan`) → outcome grade (`degree` → full/partial/fail) → traces, witness signatures, effects.
**Processes:** an action longer than `step_s` becomes a process; repeating the same verb sends `keep_doing`; any other verb in the
moment sends `stop` (partial result persists: half-dug ditch, mid-ford position); craft: active work idle more than `1.5·step_s`
pauses; passive phases (soak, firing, setting, cooking, smoking, drying, fermenting) advance without the actor.
**Witness signatures:** `notice.signature(plan)` queued → next perceive: an observer who already perceives the actor at the level
the signature needs gets a percept (no new ranges). Violence: sight requires in view ∧ line clear; sound via `hears`.
**Per-family offer cues and thresholds** (offer only what the judge allows):
* body_care: self wet ≥ `0.3`, sleepy, wounded; other asleep, unconscious, lying, wounded, pain ≥ `0.5`, wet ≥ 0.3 (cold).
* craft: up to `OFFER_N = 4` rows; trades: `LUX_DARK = 1.0 lx` minimum, `WET_COLD = 0.3`; food: `OFFER_N = 3`, sun
  `SUN_LUX = 10 000 lx`, infants < 2 y; knowledge: fine work needs `30 lx`; core: `LUX_WORK = LUX_TO_SEE[small]`;
  things_exchange: 3 rows per verb; land_animals: sight 300 m by day / 30 m at night (lux < 50); play_art_faith: someone else's
  family action counts as "going on here" for `300 s`; made-object masses figurine 0.15, soft 0.2, wreath 0.1, curio 0.05 kg [estimate].
* food: lazy spoilage — each read ages the product by elapsed world hours at place air temperature; eating → needs (kcal, fresh ml,
  sea ml accumulated for reserves step).
* land_animals daily: crop growth, weeds, moisture, traps, trace weathering, using last seen place temperature (if seen ≤ 1 day ago)
  else annual mean (else 10 °C) and density = ANIMALS density × biome richness; beast steps per moment via creature API.

---------------------------------------------------------------------------------------------------------------------

## 4. Public API (what the rest of the world needs)

```rust
impl LinkRegistry {
    pub fn build(links: Vec<Box<dyn Link>>) -> Result<Self, BuildError>;   // validates order, unique actions/ports
    pub fn install(&mut self, w: &mut World) -> Vec<LinkId>;
    pub fn daily(&mut self, w: &mut World, day: DayIndex) -> Result<bool, LinkError>;
    pub fn scene_start(&self, s: &mut Scene) -> Result<(), LinkError>;       // with rollback
    pub fn before_inputs(&self, s: &mut Scene, m: Moment) -> Result<(), LinkError>;
    pub fn perceive(&self, s: &mut Scene, m: Moment, p: &mut Percepts) -> Result<(), LinkError>;
    pub fn resolve(&self, s: &mut Scene, m: Moment, moves: &Moves) -> Result<Vec<SceneEvent>, LinkError>;
    pub fn scene_end(&self, s: &mut Scene, log: Option<&SceneLog>) -> Result<(), LinkError>;   // all, first error
    pub fn offers(&self, s: &Scene, a: ActorId) -> Vec<(ActionId, OfferRow)>;                  // the agent's action menu
    pub fn apply(&self, s: &mut Scene, a: ActorId, i: &Intent) -> Result<ActionResult, LinkError>;
    pub fn port(&self, id: PortId) -> Option<PortFn>;
    pub fn missing_ports(&self) -> Vec<PortId>;
}
// queries other subsystems call
fire::power_of(&Scene, FireId) -> f64; fire::flux_at(&Scene, ActorId) -> (f64, Option<FireId>); fire::sources(&Scene) -> Vec<PerceptSource>;
hazards::events_between(&World, m0, m1); hazards::damage_of(&World, PlaceId); hazards::place_fires(&World, site, at);
    // m0, m1 and at are ledger minutes of the site: we-sim SiteState::ledger_minute(Epoch, Instant) [NEW] (DECISIONS 29)
space::exit_held(&mut Scene, &[ActorId]) -> BTreeSet<ActorId>; space::push_fight_positions(&mut Scene, &[ActorId]);
perception::door_width_m(&Scene); perception::understood(&Scene, spk, lst, &Utterance, HearLevel) -> Understanding; perception::crowd_policy(...)
society::side_guess(&Scene, obs, other) -> SideGuess; society::orders_for(&Scene, pid); society::fear_shift(&Scene, pid);
society::cohesion_of(&Scene, gid); society::can_fight(&Scene, pid); society::address_form(&Scene, a, b);
creatures::creatures_near(&World, place, actor); creatures::set_creature(&mut World, cid, patch); creatures::creature_body(&World, &Creature);
touch::press_of(&Scene, actor) -> BTreeMap<WoundId, f64>;   // consumed by body bleeding step
water::features_at(&World, PlaceId); water::open_water(&Scene) -> bool;
```
Events emitted: see §2.4. Every event also goes to the world event log/ledger with (world minute, scene key, moment).

---------------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

* **Depends on:** space (arena, positions, crowd_flow, pursuit, formation, objective, doors, fire, fire_spread, fire_hearths,
  fire_kindle, fire_fuel, items, items_phys), perception (senses, recognize, attention, languages, battle sources, gesture),
  body (scene_state, injury, bleeding, thermal, locomotion, timing, pharma, intox, sleep, anatomy, body_gen, needs), fight
  (state, ports, morale, grapple, catalog), mind (morale, fear), hazards (day, ground, sky, weather), society (status, sides, command,
  group_social, captive, law, engagement, ties, work, obligations), knowledge (ledger, rumor), life (species, daily, deaths),
  economy (econ things counters, prices), cosmos/planet (gravity, O2, pressure, weather engine), acts families, gear registry.
* **RNG:** one rule for the whole layer — counter-free *keyed* draws: `u = hash(world_seed, scope, key…) → [0,1)` or `d100`.
  Keys in use (port them verbatim to keep cross-checkable streams): `fire_acts:kindle:{actor}:{sec}`, `fear:{actor}:fire:{m}`,
  `fear:{actor}:hazard:{eid}:{m}`, `fear:{actor}:{m}`, `fear:{who}:{kind}:{m}`, `wake:{actor}:{sec}:{n}`,
  `dkey(fight,fear,m,actor)`, `space:crush:{m}:{a}`, `society:{sec}:{actor}:{kind}`, `acts/core/{actor}/{skill}/{n}`,
  `acts/elements/{actor}/{skill}/{n}`, `acts/fumble/...`, `acts_craft:{actor}:{short}:{n}`, `acts.land/{scene}/{actor}/{cls}/{ref}/{n}/{tag}`,
  hazards scope `hazards` with keys `(eid,"place",k)`, `(eid,place,"col")`, `(eid,who,"harm"|"part"|"strike")`, `(eid,place,"ember")`,
  rumour seed `{seed}:rumor:{scene}:{minute}`. Scene stream = `make_source(world seed, scene key)`. Per-family counters `n` live
  in world data (not globals) so two worlds with the same seed produce the same first n.
* **Time base:** world clock in integer minutes; day length `day_minutes(world)` (planet-specific); scene moment `step_s` seconds;
  conversions explicit (`DayIndex = clock // day_min`). Hazard frequencies scaled from Earth years.
* **IDs:** ActorId/PersonId (string-like), PlaceId (graph id with dotted building prefix), ItemId (registry), FireId (`fire:<tag><n>`,
  `fire:hand:<item>`, `fire:room`, `fire:g<i>_<j>`), EventId (hazards `<kind>.d<day>.<n>`), ZoneId, SideId, GroupId.
* **Ledger / diagnostics:** "gaps" are engine-side diagnostics (missing data: no air temperature, no door build, unknown substance) —
  keep them as a structured `Gap{link, code, subject}` log, never as agent input. World log entries (hazard happened) go to the world
  event log.
* **Config parameters** (Python "owner decisions"): `fire.crackle_db_1m` (dB @1 m, no default), `hazards.grain_demand_elasticity`
  (negative), `body.substances` (table), `perception.meets_by_relation = 10`, `fight.self_wound_lethality` table. Missing → feature off
  + gap (never a silent default). Exception: `hazards.grain_demand_elasticity` unset takes the s10 3.10 default -0.3, without a gap,
  and is listed by `we config --pending` as `sim.hazards.grain_demand_elasticity` (owner to settle, DECISIONS 29; see 3.6).

---------------------------------------------------------------------------------------------------------------------

## 6. Invariants and test cases worth porting

Registry (test_links_cleanup):
* scene_end failure in one link does not stop the others; first error raised afterwards; with no gaps list it still raises.
* scene_start failure at link k → scene_end(None) on links that started before k (not k, not later); rollback errors appended to gaps.
* A scene exception path calls scene_end exactly once; a normal-path scene_end failure is not repeated.
* ports() duplicate name → error and no port executes.
* No verb declared by two links (test_no_verb_twice_across_links); verb set unique (test_verbs_unique).

Fire (test_link_fire_threat, test_link_fire_acts, test_link_fire_place_torch):
* Torch power in hand = `0.5 / 0.75 / 3600 · wood_ncv_j_kg(0)` W (mass 0.5 kg, 45 min, timber), no gap. Same for a place torch
  without explicit rate.
* Flux never exceeds 50 kW/m² (flame contact) even at zero distance.
* Close to a fire → burned + heat_w>0; far → no burn. Pain without burn sets body heat_pain only.
* Outdoor smoke: downwind > 0, upwind = 0; north wind carries south; doubling wind halves strength (∝ 1/u); calm (<1 m/s) → no smell
  + gap; indoor smell range = side·√2.
* Lantern: light, no heat, no plume. Torch is a fire at its holder.
* Candle + plank → campfire; no wood → no kindle offer; wet plank without soak → refused; one unknown log refuses the whole stack before
  the roll; soaked planks fail before roll and remain; soaked dead hearth fails before roll.
* Kindle M0 = wood mass; feed increases M0; feed wet log mixes moisture by mass; feeding a soaked log can put the fire out;
  dry into dry stays 0 %.
* Set house on fire → room source appears; step alone never puts the room out; a small room fire can be quenched.
* Flee moves toward the door. Paper catches; wet note burns with its moisture; dry clothes catch; soaked clothes do not catch in one
  step; burning clothes not put out by step alone.
* CO: FED accumulation ≥ 1 knocks out (CoDown once).
* Cold kitchen → stove lit; modern kitchen → no open fire; place lamp oil mass = burn rate × burn time.
* Held torch burns down after burn_min; own candle can be put out.
* Hazard fire in a room ignites building; outdoors → cells.

Hazards (test_link_hazards): quake vibration felt only in its moment (minute 600 vs 700); resolve emits exactly one public line once;
flood harm uses fast flag; storm level with roof damage does not collapse outdoor places; deaths do not need a body; wound without age
→ exactly one gap; age 0 is an age; age > table clamps to 120.

Space/exit (test_gap_links): far ones held at the door; flow scales with door width from bodies; no leavers → no jam; a small capacity
lets the nearest one out; carry counted once per moment; zero capacity never accumulates; fight flight after planned leavers uses the
remainder; plan bound to the leaving set; chest compression carries service fields; deterministic; **no rng → error, never seed 0**.
Forest (test_link_space_forest): near seen; detail edge; between limits not seen; behind back not seen; forest hides; no forest →
geometry only; forest limits flight contagion.

Perception/language (test_gap_links): foreign accent gives words + mark; own accent plain; foreign language → foreign; recorded level kept
without languages; no languages in world → words + gap.

Society: order active by until; fades after until; fades after recipient's answering move; "from" relation word only if recipient
identified the issuer. Intimidate: one row per enemy; apply hears only the target; armed+armoured guest has signs and the signs make
side guess possible at face level; guests of two countries wear different colours.

Touch: three verbs collected; out of reach refused; pronoun → nearest; press lowers blood loss; schema-invalid wound skipped.
Approach: far person → row; near person → none; lying actor → none; fight → none; walks until near; one moment short → still "going".
Gear hands: draw waits ready_s; shield from back takes longer than sword from sheath; stow back to sheath; scene end drops ready.
Acts: empty free text → failure feel + gap; failure variant chosen by rng; unexecutable delegate → failure feel; judge refusal is private.
Family counters: first n identical in two worlds with same seed; no global counter. Negation: "not X, do Y" picks Y; only negated → none.

---------------------------------------------------------------------------------------------------------------------

## 7. Known bugs / smells in the Python version (and the Rust resolution)

1. **Shelter never finishes** (`link_water_acts._shelter`): returns `finished=False` even after `build_shelter` is complete →
   the process never ends; shelter "take cover" is also perpetual. Rust: build → `finished=true` on completion; take-cover is a
   *state* (`Sheltered{kind}`) not a process.
2. **Scene state keyed by `id(ctx)`** in society/knowledge/talk_society/violence/play_art_faith: if scene_end is skipped the dict
   leaks and a recycled id can resurrect stale state. Rust: all scene state lives in `Scene` components, dropped with the scene.
3. **Global caches across worlds** in hazards: `_SCENE_DONE` keyed by (seed, event) with LRU 4096 — two worlds with the same seed share
   it; eviction can let daily re-harm someone harmed in a scene. Rust: keep "harmed in scene" only in `HazardStore.applied` (already
   persisted; the global is redundant).
4. **RNG style inconsistency**: link_space and link_perception *consume* `random.Random` state (`getrandbits`, `randint`) when the
   scene rng is a plain Random → results depend on call order; link_acts_land_animals ignores the scene rng and builds its own
   (world seed + scope). Rust: one keyed hash RNG everywhere; scene stream derived from (world seed, scene key); never stateful.
5. **Order-by-filename coupling** (fire before fire_acts, fight before space, perception before space, body before fire): renaming a
   file silently changes behaviour. Rust: explicit order list + asserted constraints.
6. **links.verbs() rebuilt on every call** (every module's verbs() each time; hot path in offer). Rust: built once at registry build.
7. **CO FED never decays and counts actors not on the arena** (`smoke` iterates `ctx.actors` with bodies, no `arena.has` check, no
   wash-out after leaving the room). Rust: accumulate only for actors in the smoke volume; add [NEW] COHb elimination
   (half-life ≈ 5 h on air, ~80 min on O2 — Weaver 2009) so FED-equivalent decays outside smoke.
8. **Quench of any "source" always succeeds in one moment** (a 50 kW campfire is snuffed like a candle). Rust: use the same criterion
   as cells (`cover ≥ area` or water cooling ≥ power) for sources with power above a small-flame threshold [NEW].
9. **fire.fan is a no-op** with a gap. Rust: [NEW] fanning multiplies air supply → `power ×(1 + k)` for campfire stacks for the moment
   (k ≈ 0.3–0.5, mark as tunable), and raises kindle success.
10. **heat_pain is binary** (0/1) from link_fire. Rust: pass the API RP 521 pain-time ratio (`t_eq / t_pain`, clamped 0..1).
11. **Hazard hit-place draws may repeat** (`_hit_places` dedupes without redraw → fewer than n places). Rust: sample without
    replacement (keyed Fisher–Yates).
12. **Shelter / wind / rain on body missing** (gap) and **food heat port fallback** reads ctx.fire directly (gap). Rust: body env takes
    per-actor wind/rain modifiers from shelter state [NEW]; heat queries only through the port.
13. **Drop item duration** uses "grab" time [unverified, marked in source]. Rust: own MTM-based key (release + move), tunable.
14. **daily dedupe only by equality**: going back in time (scene copy with earlier clock) re-runs daily. Rust: store last processed day
    per world and process `(last, day]` monotonically.
15. Hand-held flames' heat/burn is computed only for actors with bodies; beasts near fires get nothing. Rust: apply to all bodies.

---------------------------------------------------------------------------------------------------------------------

## 8. Improvements — the cleaner Rust shape

* **Typed actions instead of Russian verb strings.** `ActionId` enum (e.g. `FireKindle, FireFeed, FireSet, FireTorch, FireQuench,
  FireFlee, FireStepAway, Approach, Touch, CheckBreath, PressWound, Draw, Stow, Drop, ShowPalm, Gesture, Order, Address(Hearten|Hold|
  Charge|Intimidate|Incite), Captive(Accept|Disarm|Bind|Guard|Release), Chase, Drink, TakeSubstance, Free(FamilyFrame)`). Offers return
  typed targets (EntityId), never words. Name/case morphology, "words_for", target-case phrases → **dropped**; the controller API uses ids.
* **Free-text router → structured intent.** Drop `acts_route` morphology entirely. Keep the *mechanics*: family priority order
  (§3.14), "only one action per moment, rest reported undone", "a demand to another is speech, not an own act", negation is an
  input-parser concern. The engine API accepts `Intent::Family{family, class, roles}`; any NL front-end (outside the engine) maps text to it.
* **Links as ECS systems.** Each link = a system with declared reads/writes over components (`FireScene`, `SpaceState`, …). Order is
  a static schedule: `BeforeInputs: [touch.clear, perception.bg_noise, fight.env, beast.info, space.formation]`,
  `Perceive: [acts.witness, violence.signs, body.wake, hazards.signs, perception.recognize_attend, society.guess]`,
  `Resolve: [acts…, body.fear, fight.sync, fire.physics, fire_acts.step, hazards.harm, perception.bg+hearing, society.captives,
  space.crowd_chase_exit_zones, touch.events, …]`.
* **Ports as a trait** `trait Executor { fn call(&mut self, scene, actor, &PortCall) -> PortReply }` registered by enum; process lifecycle
  (`Plan → KeepDoing* → Finished|Stop(partial)`) handled once by a generic `ProcessRunner` component (today each family reimplements
  it: elements, water jobs, craft, trades, knowledge, motion, food, play_art_faith).
* **Events, not lines.** Replace public "line" strings and private "own" feelings with `SceneEventKind` + `FeelCode`; text rendering
  is a client concern.
* **Error model.** Missing data → `Gap` diagnostics + feature disabled (as Python); link logic errors → `LinkError`; scene_start
  rollback and scene_end "run all, raise first" semantics preserved.
* **One fire world.** Merge link_fire + link_fire_acts + fire_acts_scene into a `fire` system with sub-modules: `place_fires`,
  `held_flames`, `exposure` (flux, dose, burn), `emissions` (light/sound/smoke for perception), `room_fire` (building + CO),
  `actions`. The dual "who sets ctx.fire first" dance disappears.
* **[NEW] Fire spread to persons/items on the ground**: items lying inside a burning cell or within radiant ignition flux
  (`q ≥ 12.5 kW/m²` piloted ignition of wood, ~20 kW/m² cotton — SFPE) ignite; bodies standing in a burning cell catch clothing
  via the same `catches()` check each moment.
* **[NEW] Smoke visibility into perception**: room `visibility_m` should cap sight ranges (perception already has extinction
  coefficient `SPECIFIC_EXTINCTION_M2_G`); today only a one-shot line is emitted.
* **[NEW] NPC autonomy hooks**: `crowd_policy` generalises to a utility policy per actor: inputs = noticed percepts with flags
  (threat, familiar), own fear state, orders received (`society.orders_for`), offers; output = Intent. Default weights: threat → flee
  if flee offered (else take cover), order from identified superior → obey with probability = f(cohesion, trust), wounded & bleeding →
  PressWound, on fire → Quench(self) / roll, cold & fire nearby → FireWarm.
* **[NEW] Hazard warning lead time**: storms/floods/wildfire_reach currently appear at onset; add precursor percepts (rising wind,
  water level, smoke smell hours earlier) from the same event record (onset − lead), letting NPCs evacuate.
* **[NEW] Shelter effect on body**: shelter state reduces wind to `wind·(1 − cover)` and rain to 0 for the body env.
* **Persisted world-data** (`lit_s`, `acts_heat`, `features`, `hazards`, `captives`, `hand_moves`, family stores) become typed
  components on `World`, serialised in the snapshot.

---------------------------------------------------------------------------------------------------------------------

## 9. Dropped (book / LLM / prose specific)

* `link_acts.use_translator / _translated / translator` — LLM FrameTranslator (pipeline/acts_frame.py); replaced by structured intents.
* `acts_route` Russian morphology (imperative/infinitive endings, prepositions, negation, demand words, clause splitting) —
  natural-language parsing for an LLM-written move; the engine takes typed intents. Kept: family priority and one-action rule.
* `link_perception.guard_input` — checks the character's prompt input for numbers/latin/raw ids (prompt hygiene).
* `link_perception.level_of` "talk_feed" string variants and `ACCENT_WORDS` — prose rendering of hearing; the understanding
  *mechanic* (`understood_for`) is kept.
* `link_space.scene_end` author block (`view.author_block`) — "МЕСТО" prose block for the novel's author.
* All Russian line/feel constants (OUT_LINE, LIT_LINE, TOUCH_LINE, FAR, fumble.*, feel.json/tsv texts), `words_of` fire words,
  `target_case.phrase`, `_forms6`, `gear_noun`, `words_for` — text rendering; replaced by codes/ids.
* HERO/heroine special-casing (`people_state.HERO`, contacts-with-relation as the only acquaintances, `world.hero_name`,
  residents of the heroine's building in `world_hooks.residents`, hazards "settlement of the heroine") — generalise to "the
  settlement(s) containing observed agents" and a real acquaintance graph.
* Golden mode / `modes.on()` gating ("links work only in full build") — no dual mode in the engine.
* Owner-decision registry (`owner()/proposed()/register()`, OwnerDecisionMissing) — becomes plain config with documented defaults.
* `world_hooks` hook names `names.person`, `text.read/text.write` (world_text) — name formatting is dropped; reading/writing as a
  literacy mechanic belongs to the knowledge spec.
* `pending()` lists in body_care / play_art_faith / trades ("until stitched to core") — transitional plumbing; in Rust effects go
  directly to the owning subsystems.

## 10. world_hooks (world-level action hooks, outside scenes)

Pure adapters used by world-scale actions (`world_acts` effects.HOOKS), install only own names, never overwrite a foreign hook:
* `place_ok(actor, place_kind)`: where the actor stands unknown → ok; `room` means kind room|hall with tag home; else kind equality;
  then `open_now(place)` else "closed".
* `needs_check(actor, {item, hands})`: item counter > 0; species hands ≥ needed.
* `has_item`: econ counter int > 0. `item_kg`: catalog mass. `species_of`: human card or None.
* `target_known(kind)`: place → label resolves; door → exists in graph; item → held.
* `travel.minutes(from, to)`: road minutes over the place graph (locomotion speed).
* `whereabouts.start_move`: resolve target place; minutes from fixed result or `ceil(road_minutes)`; ∞ → "no path"; already there →
  refuse; else start transit effect.
In Rust these become methods of a `WorldActionContext` (no global hook table).
