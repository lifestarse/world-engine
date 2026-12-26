# W3 — World Stage / Scene loop (spec for the Rust world engine)

Source (Python, read-only): `sim/world/stage_*.py` (29 files, ~5000 lines) and the world-mechanics part of
`sim/stage/` (`loop.py`, `director.py`, `beats.py`, `inputs.py`, `intent.py`, `checks.py`, `speech_time.py`,
`speakers.py`, `speak_urge.py`, `say_dedupe.py`, `move_events.py`, `step_events.py`), plus `sim/contracts/stage.py`.
Tests consulted: `sim/world/tests/test_stage_*.py`, `test_scene_clock.py`, `test_move_fail_*.py`, `test_near_*.py`,
`test_medium_hearing.py`, `test_scene_weather_words.py`.

Related specs: `s01-contracts.md` (§3.10 perception, §3.12 arena, §3.13 fight, §3.16 scene records and menu ranking —
not repeated here, only referenced), `s10-hazards-scene-fight.md` (fight resolution, the 410 m ground scene),
`s11-acts-framework.md` (free acts). Conventions (units, `Compass`, `WorldMinute`, `Option` = gap) are those of s01 §2.

Legend: **[PY]** = behaviour as found in Python, to be reproduced; **[NEW]** = invented here; **[DROP]** = not ported.

---

## 1. Purpose and scope

A **scene** is a bounded stretch of fine-grained simulation at one place: a set of bodies standing on a metric
plot (*arena*), stepped in **moments** of `step_s` seconds (3 s combat round for fight/water/chase, whole minutes for
daily scenes). Outside scenes the world runs at minute/day resolution.

This subsystem is the *integrator* of the fine-grained loop. It owns no physics of its own; it wires together
place graph, arena geometry, scene bodies, environment, perception, fight resolution, gear, knowledge and society,
and defines the order in which they run inside one moment. Concretely it simulates:

1. **Scene assembly**: which place, how big the arena is, where the door is, who stands where at the start
   (*seating*), which bodies/beasts are admitted, initial fight state.
2. **Clock**: moment index -> scene seconds -> scene minute -> world clock catch-up; environment refresh.
3. **Perception pass** per moment: observers, person sources with body sound, fire sources, perception
   environment (light, canopy, smoke, weather, barriers), touch from fight contacts, per-viewer merge of channels,
   fallback "in reach" channel, what a viewer may know about each perceived person.
4. **Observation** (the agent-facing view): self body, where, near/far, heard speech with hearing levels,
   grips, gear, speech budget, action menu ranked and filtered.
5. **Intent resolution** per moment: reaction-time order, forced moves, door-crush hold, go/leave, free acts,
   link verbs, fight packet, speech audibility, move-failure attribution, felt contacts, body tick (posture, MET,
   swimming, holding in water, crush, dozing), deaths, tie shifts, arrivals and scheduled departures.
6. **Scene end**: end rules (time, moments, idle, left, event, objective, fight end reasons), fold-back of scene
   bodies into persons, and (Python only) the diff/merge of a scene world copy into the main world.

Python drove actors with an LLM ("ask -> parse -> check -> re-ask -> repair"). In Rust this becomes a
**controller API**: `perceive -> intent -> resolve`. Every actor has a `Controller`; the default is the built-in
NPC policy (utility over the same menu), an external controller may replace it for any actor. The engine never
depends on an external answer to advance.

Out of scope here (owned elsewhere, only called): perception formulas, fight resolution, body physiology,
place-graph construction, weather, gear registry, knowledge ledger, ties, society/sides.

---

## 2. Data model

~~~rust
// ---------- identifiers / small enums ----------
pub type ActorId = EntityId;            // person or beast
pub enum SceneKind { Fight, Water, Chase, Daily }           // FIGHT_KINDS = {Fight, Water, Chase}
pub enum Channel { Sight, Touch, Hearing, Smell, Vibration } // scene uses the first three
pub enum SightLevel { None, Motion, Silhouette, Figure, Face, Detail }   // ordered
pub enum HearLevel  { None, Noise, Voice, Words }                        // ordered
pub enum Volume { Whisper, Low, Normal, Loud, Shout }       // dB @1 m: 35, 52, 60, 72, 85  [PY speech.VOICE_DB]
pub enum Medium { Air, Water }
pub enum ArenaPose { Stand, Lie }                           // what the arena stores; body has the fine posture
pub enum BodyPosture { Stand, Sit, Kneel, LieUp, LieDown, Prone, Supine, Swim }
pub enum Relation { Own, Apart, Unknown }                   // seating relation of a pair
pub enum SideGuess { Own, Enemy, Unknown }
pub enum Band3 { Low, Mid, High }
pub enum DistBand { Close, TwoSteps, FewSteps, TenSteps, TwentySteps, Far }
pub enum Bearing { Front, Left, Right, Behind }             // rel_angle sectors: front, flank_l, flank_r, rear
pub enum WoundTier { Light, Heavy, Mortal }

pub const SEEN_MIN: SightLevel = SightLevel::Figure;        // posture and action are visible
pub const HEARD_MIN: HearLevel = HearLevel::Words;          // intelligible words
pub const SPEAK_VOLUME: Volume = Volume::Normal;            // default volume
pub const TALK_M: f64 = 1.2;      // conversation distance of "own" people. [unverified in PY] Hall 1966,
                                  // The Hidden Dimension: personal distance far phase 2.5-4 ft
pub const INSIDE: f64 = 1e-3;     // seating: step inward from the detection-range bisection boundary
pub const SHOULDER_OF_HEIGHT: f64 = 0.25;  // body width for shield cover: w = 0.25*height (~0.43 m at 1.7 m)
                                           // [unverified in PY]; NOTE positions.SHOULDER_SHARE = 0.259
                                           // (Drillis & Contini 1966) is used for footprint -> unify, see §7 B9
pub const FAINT_ON_S: f64 = 1e-6; // PY marker "unconscious" (see §8.6 for the Rust replacement)
pub const SHOCK_WAKE_S: f64 = 20.0; // body side: faint duration [unverified in PY; ESC syncope guidelines 2018]
pub const ROUND_S: f64 = 3.0;     // physics combat round (combat.start_turn default)
pub const REF_REACTION_MS: f64 = 240.0;

// ---------- the scene ----------
pub struct Scene {
    pub spec: SceneSpec,                 // s01 §3.16
    pub seed_stream: RngStream,          // derive(world.seed, "stage:" + spec.key)
    pub step_s: f64,                     // §3.1
    pub moment: u32,                     // index of the current moment
    pub t_s: f64,                        // = moment * step_s (never accumulated)
    pub place: Option<PlaceId>,          // None = gap, no arena
    pub arena: Option<Arena>,            // s01 §3.12; square, side = sqrt(place.area_m2)
    pub side_m: Option<f64>,
    pub door_xy: Option<Xy>,             // (side, side/2): middle of the east wall
    pub cast: Vec<ActorId>,              // sorted
    pub roles: BTreeMap<ActorId, CastRole>,
    pub bodies: BTreeMap<ActorId, BodyScene>,   // body subsystem
    pub beasts: Vec<ActorId>,            // only in FIGHT_KINDS
    pub env_outside: Option<EnvPoint>,
    pub env_inside: Option<EnvPoint>,    // env of the place itself (may be indoors)
    pub fight: Option<FightState>,       // only in FIGHT_KINDS
    pub fight_facts: Vec<FightFact>,     // raw numeric facts of this moment's packet
    pub fight_log: Vec<(u32 /*moment*/, FightFact)>,   // whole scene
    pub resolved_at: Option<u32>,        // moment of the last fight packet
    pub attacks: AttackLedger,           // [NEW] attack records the world has not taken yet (§3.5)
    pub contacts: BTreeMap<ActorId, BTreeMap<ActorId, ContactKind>>,  // touch of moment resolved_at
    pub gone: BTreeSet<ActorId>,         // left by "go"
    pub departed: Vec<ActorId>,          // in order of leaving
    pub visitors: Vec<ActorId>,          // arrived through the world mid-scene
    pub world_seen: BTreeSet<ActorId>,   // who already stood in the place at scene start
    pub busy: BTreeMap<ActorId, Busy>,   // long action continuing over several moments
    pub side_moves: BTreeMap<ActorId, Vec<(ItemId, Slot, f64)>>,  // gear displaced as a side effect
    pub ident: Identity,                 // §3.9
    pub gaps: Vec<GapName>,              // de-duplicated, order of first occurrence
}
pub struct Busy { verb: VerbKey, target: Option<TargetRef>, until_minute: WorldMinute }
pub enum ContactKind { Hit, Grab, Hold /*someone holds me*/, Held /*I hold someone*/ }

// ---------- perception products ----------
pub struct Merged {                       // one perceived source for one viewer (stage_view.perceived)
    pub via: Channel,                     // best channel: Sight > Touch > Hearing
    pub touch: bool,
    pub sight: Option<SightLevel>,        // best sight level
    pub bearing: Option<Bearing>,         // of the first percept of the best channel
    pub moving: bool,                     // only from a sight percept flagged "moving"
}

// ---------- observation (what a controller receives) ----------
pub struct Observation {
    pub actor: ActorId, pub moment: u32, pub minute_in_scene: u32,
    pub me: SelfView, pub place: WhereView,
    pub near: Vec<SeenEntity>, pub far: Vec<SeenEntity>,
    pub things: Vec<SeenThing>,           // fire of the place etc.
    pub outside: Vec<SeenThing>,          // through door/window (space.view)
    pub heard: Vec<HeardUtterance>,       // last moment's speech as perceived
    pub events: Vec<PerceivedEvent>,      // last moment's outcomes filtered by perception (§3.12)
    pub menu: Vec<MoveOption>,            // §3.10
    pub orders: Vec<OrderView>,           // delivered, not yet executed orders (society)
}
pub struct SelfView {
    pub signs: Vec<SignKey>,              // body.signs.own_signs
    pub needs: Needs,                     // sleep, food, water, exhausted, pain (+ mood); exhausted =
                                          // max(day level, body.scene_exhausted(scene body))
    pub wound_tiers: BTreeMap<BodyPart, WoundTier>,
    pub lying: bool,                      // lying_from(fight sheet conditions, body posture)
    pub held_by: Vec<EntityRef>, pub holding: Option<EntityRef>,   // §3.8 grips, every moment while held
    pub fear_shift: i8,                   // sign of society fear shift from scene addresses: -1, 0, +1
    pub gear: Vec<OwnGear>,               // slot + in-transit state (Drawing/Stowing) + side moves (once)
    pub speech: SpeechBudget,             // §3.11
    pub breath: Option<BreathWord>,       // only non-even breath
}
pub struct WhereView {                    // §3.7
    pub kind: PlaceKind, pub is_home: bool, pub indoors: bool,
    pub biome: Option<Biome>, pub canopy: Option<CanopyDensity>,      // Sparse | Open | Dense
    pub clear_sight: Option<DistBand>, pub motion_sight: Option<DistBand>,
    pub canopy_light: Option<CanopyLight>,                            // Dark | Dim | HalfShade | Light
    pub open_light: Option<OpenLight>,                                // WindowLight|WindowDark|Light|Dark
    pub fog: bool, pub precip: Option<Precip>,                        // Snow | Rain | Sleet
    pub ground: Option<GroundSurface>,                                // Mud | Snow | Ice | ShallowWater
}
pub struct SeenEntity {
    pub who: EntityRef,                   // Known(ActorId) | Stranger{sex, ordinal} — never a hidden id
    pub via: Channel, pub sight: Option<SightLevel>, pub touch: bool,
    pub bearing: Option<Bearing>, pub dist: Option<DistBand>,
    pub posture: Option<ArenaPose>,       // only if sight >= Silhouette
    pub side: Option<SideGuess>,          // only if seen or touched
    pub tie: Option<BTreeMap<TieScale, Band3>>, pub long_grudge: bool,   // only if identity known
    pub address: Option<AddressForm>,     // only if not the default form
    pub gear: Vec<GearWord>,              // seen gear, big items only below Figure
    pub signs: Vec<SignKey>, pub wound: Option<WoundTier>,  // only by eye at >= Figure
}
~~~

`BodyScene`, `EnvPoint`, `Arena`, `Pos`, `Percept`, `Source`, `Observer`, `PerceptionEnv`, `FightState`,
`SpeechBudget`, `PlaceGraph`, `Whereabouts` are defined in their own specs.

---

## 3. Algorithms

### 3.1 Moment length and clocks

~~~
step_seconds(spec) =
    spec.step_s                       if set (> 0)
    ROUND_S (3.0 s)                   if spec.kind in {Fight, Water, Chase}
    spec.step_min * 60                otherwise (Daily; step_min >= 1)
~~~
Opening a scene: require `spec.start_m >= world.clock` (earlier -> error `StartBeforeClock`); if later, advance
the world to `start_m` first. Then one integer-minute scale:

~~~
t_s(i)          = i * step_s                         // computed from the index, no float accumulation
scene_minute(i) = start_m + floor(i * step_s / 60)
~~~
After each moment the world clock is advanced to `scene_minute(i+1)` if it is behind (never further), and only
then: environment refresh, world arrivals, scheduled departures (§3.14).

Test (test_scene_clock): after N moments `seconds == N*step_s`, `scene.minute == start_m + int(N*step_s // 60) == world.clock`.

Long actions [PY]: a world act whose `cost.minutes * 60 > step_s` sets `busy[actor] = (verb, target, now + minutes)`;
while `scene_minute < until` the same (verb, target) intent is a *continuation* (`going = true`, zero cost, the
world act is not re-run). Any other intent clears `busy`.

### 3.2 Scene assembly (constructor order matters)

1. `rng = derive(world.seed, "stage:" + spec.key)`.
2. **Place**: graph = world place graph (settlement + homes + wild places). `pick_place`:
   `spec.place_key` if it is a place of the graph; else `graph.work` when `spec.kind == "work"` and work exists;
   else `graph.home`. A non-empty unknown key adds gap `place_key: no place <key>`. All cast members are put
   into a scene-local whereabouts registry at that place at `world.clock`.
3. **Bodies**: for each cast member `open_body(person.body, body_profile, skills 0..100, now_min)`; a person without a
   body profile -> gap `body.<id>: no body profile` and no body. The person's body section gets `scene_held = true`
   so the daily life tick does not also progress wounds (no double counting).
   Rust: the world steps bodies at the day boundary only, so the engine first brings each cast body from its cursor to
   the open as the daily tick would, and again to the first moment if the scene starts later (`Engine::catch_up`,
   `Engine::cast_to_moment`).
4. **Environment** (before the arena: seating needs the light): §3.6.
5. **Arena**: `area = place.area_m2`; none -> gap `arena: place has no area`, no arena (perception falls back to
   "everyone perceives everything", fight is impossible: gap `fight: no arena`).
   `side = sqrt(area)`; arena = rect (0,0)-(side,side); `door_xy = (side, side/2)`. Then seating §3.3.
6. `world_seen` = everyone the world registry already places here.
7. If kind in FIGHT_KINDS: admit beasts (§3.4), then build the fight state (§3.5).

`is_indoors(place)` = light class of `place.kind` is not `outdoor` **and** `place.medium != water`.

### 3.3 Seating (initial placement) — `stage_seat.seat`

Inputs: arena, actors (sorted cast), roles, bodies, `env_inside.lux`, `place.sight_path_m` (canopy free path), level = `SEEN_MIN`.

**(a) Fixed points.** A role with `at_m` is placed there (clamped into the arena). Facing = `face_deg` if given,
else bearing to the centroid of all other placed actors (arena centre if none; 0 if the point equals the target).
Fixed actors are placed *after* the free ones.

**(b) Relation of each free pair** (`relation(a,b)`):
~~~
if role[a].side and role[b].side both non-empty:  Own if equal else Apart
else: ab = stance(world,a,b), ba = stance(world,b,a)        // society: own | enemy | stranger | ""
      Apart if "enemy" or "stranger" in {ab,ba}             // one direction is enough
      Own   if "own" in {ab,ba}
      Unknown otherwise
~~~
(Before a full run the cast roles without `side` get `world_sides.sides_for(world, cast)`.)

**(c) All free pairs Unknown** -> legacy diagonal: actor k of n at `(side*(k+1)/(n+1), side*(k+1)/(n+1))` facing the
arena centre (0 if at the centre).

**(d) Otherwise groups** = connected components over `Own` pairs (union-find), in order of first appearance.
~~~
ring_r(n) = 0                                  if n <= 1
          = max(TALK_M/2, n*shoulder_width_m()/(2*pi))      // shoulder_width = 0.259*1.71 m
pad  = max ring_r over groups
room = max(0, side/2 - pad)                    // max distance of a group centre from the arena centre
c    = (side/2, side/2)

g == 1: centres = [c]
g == 2: span = 2*room*sqrt(2)                  // along the diagonal
        d = detect_m(G0, G1, level, span);  h = d/2/sqrt(2)
        centres = [(c.x-h, c.y-h), (c.x+h, c.y+h)]
g >= 3: chord = 2*room*sin(pi/g)
        d = min over pairs i<j of detect_m(Gi, Gj, level, chord)
        r = d / (2*sin(pi/g))
        centre_i = (c.x + r*cos(2*pi*i/g + pi/4), c.y + r*sin(2*pi*i/g + pi/4))

for group i with members m_0..m_{n-1}:
    look = centroid of the other groups' centres (own centre if alone)
    base = atan2(look.y - centre.y, look.x - centre.x) + pi/2
    m_k at centre + ring_r(n) * (cos(base + 2*pi*k/n), sin(base + 2*pi*k/n)), clamped into the arena
    facing = bearing(xy -> look) (if alone: bearing to arena centre; 0 if coincident)
~~~
**Detection distance of two groups**:
~~~
sees_m(a, b, level):                                    // range at which a distinguishes b at 'level'
    if env_inside is None: return None
    s    = observer_senses(a)                           // §3.6.3
    lux  = env_inside.lux * s.lux_factor (default 1)
    size = bodies[b].profile.cm / 100   (default: Source.size_m default of the perception contract)
    d    = detect_range_m(lux, level, sight=s.sight, size_m=size, path_m=place.sight_path_m) * (1 - INSIDE)
    if d <= 0: return 0
    ok = forest_level(sight_level(d, size, lux, sight=s.sight), d, path_m) >= level
    return d if ok else 0

detect_m(Ga, Gb, level, span):
    best = max over a in Ga, b in Gb of min(sees_m(a,b), sees_m(b,a))     // mutual detection
    if any sees_m is None: gap "seat.lux: no light of the place, groups across the whole arena"; return span
    return span if best <= 0 else min(best, span)
~~~
Rationale: strangers/enemies start at the largest distance at which *both* of a pair already see each other at
`Figure` level (otherwise one of them would have an empty "near" list), but never outside the arena.

Tests to port (test_stage_seat): enemies in a forest stand at `rng*(1-1e-3)` (3 decimals), both perceive each other
at >= Figure, each faces the other exactly (angle diff 0 to 1e-6), and the distance is below the open-air
`detect_range_m` (canopy shortens it); with different heights the two one-way ranges differ and the smaller wins;
one-way `enemy` stance is enough for Apart and both stay inside the arena with distance > TALK_M; two `own` people
are within `TALK_M + 1e-9` and > 0 apart; explicit point (3,7) facing 45 is kept exactly; unknown sides keep
the diagonal `v = side*(k+1)/(n+1)`.

### 3.4 Admission: late arrivals and beasts

`admit(pid, at_door = true)`: register at the place (if registered elsewhere and not in transit, move the record),
open a body, and place at `door_xy` facing the arena centre, pose Stand (replacing an existing position).

Beasts (FIGHT_KINDS only): for each living creature of the site (sorted by id) whose position lies inside the
arena bounds and which has `beast_info`: mass = species mass from the world fauna (sex/age/climate-adjusted);
missing mass -> gap `body.beast: no species mass` and the beast is skipped (never a guessed body). Body =
`open_body({}, {kg})`; positions come from the creature coordinates. Beasts have empty gear and
`info.kind = beast`.

### 3.5 Fight state construction

For every id on the arena: `pos`, `facing`; `bodies[a] = actor_sheet(body)`;
`sides[a] = role.side or "solo.<key(a)>"`; `zones = {}`; `env = (inside or outside).check_env()`;
`arena.body_r_m = body_radius_m()` (= 0.259*1.71/2 = 0.2214 m); gear and items from the world item registry (§3.13).

`info[a]` for a person: `kind=person`, `species` (if known), `traits = traits_of(seed, a)`,
`stress` from the current mood (missing -> gap `morale.stress.<a>`, key absent so morale honestly refuses),
`cohesion` = society group cohesion of the side's members with the side's `lead`-tier actor as leader
(`leader_state = present | absent`), `width_m = round(SHOULDER_OF_HEIGHT * sheet.body.height_m, 3)` if height known
(beasts and bodies without height get no width; defence then reports a gap).

**Fight is "live" without moves** (`fight_live`) when: a beast is among the fight bodies, or `forced`/`grabbed` is
non-empty, or the scene kind is Water. In a live fight a packet is resolved every moment even with no moves
(`resolve_idle`, at most one packet per moment — guarded by `resolved_at == moment`).

**Resolve packet** (`Scene::resolve(moves, percepts)`):
1. no fight state, or no moves and not live -> nothing.
2. `notice = fight_notice(percepts)` (§3.6.6); no arena -> None (fight uses its passive-attention path).
3. `resolved_at = moment; contacts = {}`; for each fighter `info.fear_shift = society.fear_shift(a)` when non-zero.
4. `(state', events) = fight.resolve_moment(state, moves, rng, step_s, notice)`.
5. `contacts = contacts_of(events, state')` (§3.6.5).
6. For every fight sheet with a scene body: `body.wounds = wounds_from_sheet`; `(pose, grabbed) = sheet_pose`;
   if the sheet has conditions: `body.posture = pose`, arena pose = `Lie` if pose is a lying posture else `Stand`.
7. `body_faint(events)` (§3.15).
8. Each event -> public form (plus strike item forms) into the moment outcomes; its raw numeric facts are
   appended to `fight_facts` and `fight_log` with `moment`.

[NEW] **Attack ledger** (p6 8.1, DECISIONS 42): the packet puts one record per blow into `Scene.attacks`. The engine moves them
into the world's ledger (`WorldState.attacks`) right after the links have resolved the moment, and again at the scene close
before the queued effects are applied, so a moment that fails after its fight keeps the records of its blows. A record that
differs from the one kept under its id is refused with the gap `world.scene.attack_ledger`.

**Fight end** (`fight_end`): sync sheets from bodies first (§3.15), then
`fight.outcome(state, hits = count(fight_log, code in {hit, free_strike}))`. `hits == 0` distinguishes `parted`
(sides separated without a blow) from `fled`. Scene state then exposes: `side_stopped + fight_reason`
(parted|fled|won|both_out) or `objective_done` (zone taken).

### 3.6 Environment and perception pass

#### 3.6.1 Environment refresh (at open and whenever the world minute advances)
`(weather, outside) = outside_env(world)`; `inside = env_at(spot, world, weather, history, hydro)` where
`spot = {indoors: is_indoors(place), sky_light: place.sky_light, daylight_factor}` (daylight factor from the building
of the place), `history` = past weather hours (snow cover, wet ground), `hydro` = §3.16. Failure -> gap, env stays
None. `daylight() = outside.is_day` (one formula of day for the whole engine); None when no weather.

Body environment for the body tick:
~~~
body_env = { in_water: false, air_c: env.air_c?, rh: env.humidity? } + body_water(env)
body_water(env) = { water_c: env.water.temp_c? ;
                    depth_m: env.water.depth_m  only if > 0 ; flow_ms: env.water.flow_ms only if depth present }
// depth 0 or None both mean "no water data"
~~~
[PY: `humidity` is in percent, so `rh = humidity/100`. Rust: `EnvPoint.humidity` is already a share 0..1 (w2
`Scene.env`), the unit of `BodyEnv.rh` (s01 3.7), so it is passed on undivided.]
Per actor (`env_of`): wet if `place.medium == water`, else if the fight env has a water zone at the actor's xy
(`water_at`) -> `depth_m`, `flow_ms = hypot(flow vector)` of that point replace the general ones. Wet ->
`in_water = true` and `water_clean = place.kind in {well, spring}` (when the kind is known; absent key = body
treats water as dirty).

#### 3.6.2 Perception environment (`penv_of`)
`lux = inside.lux` (no env -> gap `perception.lux`, contract default light, weather and smoke unknown);
`sight_path_m = place.sight_path_m`; `bg_sources` (fight noise, set by the perception link); `barriers_fn` (doors,
walls); weather: `wind_ms`, `rain_mm_h = env.rain_mm`, `snow_mm_h = env.snow_mm` (hourly amounts = mm/h, snow as water
equivalent), `wind_to_deg = fire.wind_to_deg(wind_dir_deg)` only when wind speed is known and non-zero.
Smoke function:
* indoors and some room of the burning building has `e_rel > 0`: uniform `smoke_g_m3` of this room for any ray;
* outdoors with `wind_ms >= MIN_PLUME_WIND (1.0 m/s)` and a direction: mean smoke along the ray through the plumes
  of the scene fires (`smoke_ray.mean_smoke`, flame size from power and radius);
* else no burning fires -> 0; burning fires -> **unknown** (None) with gap `perception.smoke` (no ventilation
  model indoors / calm or no wind direction outdoors).

#### 3.6.3 Observers and their senses
Observer = `(id, xy, facing_math, senses)` for everyone present **and** on the arena.
`facing_math = (90 - facing_compass) mod 360` [PY: arena uses compass, perception uses math angles; Rust uses
`Compass` everywhere, s01 B1].
`senses = senses_of(observer_body, observer_traits, wake_fn, tunnel_fn = arousal.vision_cone)` with
~~~
observer_body = {
  pain, asleep, arousal,
  bac: body.bac_permille / 10,                 // percent; BAC_PERMILLE_PER_PERCENT = 10
  shock: vital_status(sheet) in {shock, unconscious},      // blood-loss share; cold shock not included
  submerged: medium_of(a) == Water,
  fatigue: scene_exhausted(body) / LEVEL_MAX,  // 0..1
  blinded: blindfolded(world, a),
  part_functions: {eyes, ears, head} from injury.part_functions(wounds),   // malformed wound: skipped + gap
  age_years: body.profile.age                  // missing -> gap, key absent
}
observer_traits = { night_eyes: species_card.night_eyes }   // if the species card has it
medium_of(a) = Water if body.head_under else Air            // one rule for listener, utterance and source
~~~
Declared gaps (no such state in the scene yet): `water_in_ears, stunned_db, dark_adapt_min, lux_before, sleep_depth,
left_eye, right_eye, deaf, blind, hearing_loss_db, myopia_d, glasses, smell_loss` -> see §8.9.

Tests: healthy body gives `part_functions == {eyes:1, ears:1, head:1}`, fatigue 0; head wound: `sight = healthy*pf.eyes`,
`hearing_loss_db` grows by `-20*log10(pf.ears)`; blood-loss shock: `sight = ok * SHOCK_SIGHT`; bac given in percent:
`sight = sober * max(0, 1 - BAC_SIGHT_PER_PCT * pct)`.

#### 3.6.4 Sources: people with body sound (`stage_sound`)
Source per present actor on the arena: `(id, xy, kind=person, posture=arena pose, moving, medium, size_m = cm/100 if known, sound?)`.
Sound choice, using fight facts with `moment >= now - 1` (perception of a moment is built *before* that moment's
packet, so one hears what happened in the previous one):
~~~
struck_with_weapon(a) = any fact code in {hit, free_strike, miss, parried, dodged}, actor == a, item != None
struck(a)             = same without the item condition
if struck_with_weapon(a):                       kind = WeaponClang   // 100 dB @1 m
elif struck(a) or grappling(a) or moved(a):     kind = Run if move verb is "run" else Steps   // 65 / 55 dB
elif a is alive in the fight:                   kind = Breath        // 25 dB
else:                                           no sound
grappling(a) = a is a holder or a target in fight.grabbed
~~~
dB values come only from the perception sound table (all four marked [unverified] in PY: steps in shoes on a hard
floor 45-60 dB(A); runner 65; metal on metal peak 100-110; breathing/cloth rustle 25). Fire sources of the place
(light, crackle, smoke) are appended.

`percepts = perceive_all(observers, sources, penv, near_m = |a| near_of(a))`, where
`near_of(a) = ARM_REACH_M + body_radius_m() + 0.415 * height_m(a)` (fist reach + body radius + one step of the
observer; height from the body profile, default 1.71 m). Then touch (§3.6.5) is added if a packet was resolved
this moment, then link post-processing.

#### 3.6.5 Touch from fight contacts (`stage_touch`)
`perceive_all` gives touch only within `TOUCH_M = 0.7 m`; a sword blow in the back or a grab at arm's length
would otherwise be imperceptible.
~~~
contacts_of(events, fight):
    for e in events: kind = {hit: Hit, free_strike: Hit, grabbed: Grab}[e.code]
        if kind and actor != target: out[target].entry(actor).or_insert(kind)      // first event of a pair wins
    for (holder, g) in sorted(fight.grabbed): t = g.target, t != holder:
        out[t].entry(holder).or_insert(Hold);  out[holder].entry(t).or_insert(Held) // event beats holding
add_touch(percepts, contacts):
    for target (sorted) with percepts, on the arena, alive:
        for (who, kind) sorted, who on the arena, and target has no touch percept (level != none) on who:
            push Percept{src: who, channel: Touch, level: touch, bearing: where_key(target, who.xy, near_of(target)), flags: [kind]}
~~~

#### 3.6.6 Notice rule for the fight (`stage_notice`)
An observer *notices* a source iff he has a percept on it via **Sight or Touch** with level != none. Hearing
alone is not enough (steps and clang behind the back give neither defence nor tracking of a retreating enemy).
The scene's perception pass looks all round, so a sight percept counts only inside the visual field (s08 3.9), judged
from the facing; a beast sees all round. Code: `we_links::fight::notices` (DECISIONS 38).
(`stage_seen.fight_seen`, the older any-channel filter, is dead code kept for two tests — [DROP].)

#### 3.6.7 Per-viewer merge and fallback (`stage_view.perceived / noticed`)
`perceived(viewer)`: fold the viewer's percepts by source (order of first occurrence), skipping level none and
channels outside {Sight, Touch, Hearing}: `via` = best by order Sight > Touch > Hearing, `bearing` = that of the
(first) percept of the best channel, `touch` = any touch percept, `sight` = highest sight level, `moving` = any sight
percept flagged moving.

`noticed(viewer)` = `perceived` plus, when the viewer is in the fight: every living enemy not perceived, standing
on the arena, with `dist <= reach_m(viewer)` gets a fallback entry:
`via = Touch (touch = true) if dist <= arm_reach_m(viewer) else Hearing`, `sight = None`,
`bearing = rel_angle(viewer -> x)` (front / left / right / behind). So a target within striking distance always
has at least a touch-or-sound line. Fight data gaps: for the viewer -> no fallback at all; for an enemy -> skipped.
Order: perceived first, then fallbacks by id.

Tests (test_near_targets/test_near_merge): enemy in reach without percept -> one fallback row; beyond reach -> none;
perceived and in reach -> exactly one row; three channels on one source -> one entry with via=Sight, touch=true,
bearing and moving preserved; hearing+touch -> one entry, no posture; moving only from sight.

#### 3.6.8 What a viewer may know about a perceived person (`_enrich`, `_body_view`)
* **side guess** (`society.side_code`): only if seen (any sight level) or touched — a merely heard person has no side.
* **tie bands**: only for an identified person (§3.9). For each tie scale with range `[lo, hi]`:
  `third = (hi-lo)/3`; Low if `v < lo+third`; Mid if `v <= hi-third`; else High.
  `long_grudge` = `grudge_m, now, half` are numbers, `half > 0`, `now - grudge_m >= half`, and band(grudge) in {Mid, High}
  (`half` = grudge decay half-period).
* **address form** only when not the default (formal pronoun and/or a title).
* **gear** only when `via != Hearing` and seen: `seen_gear(ref, lux, sight)` (below Figure only big items).
* **body signs and wound tier** only by eye at `sight >= SIGN_LEVEL[wound] = Figure`:
  `sign_level = min(3, max(0, index(sight) - 1))` (motion 0, silhouette 1 = far, figure 2 = mid, face/detail 3 = near);
  `signs = visible_signs(body, sign_level)` filtered by per-sign minimum sight
  (`drowning: silhouette; burning, smoke: motion; blood_heavy, wound, shaking: figure; wet, blood, asleep, eyes_closed: face; wound_small: detail`).
  Posture has one owner: if the entry has an arena posture, the body's own `posture:*` signs are dropped (in a fight
  the fight sheet owns posture). `Still` is added when the person lies (arena pose Lie or
  `lying_from(sheet.conditions, body.posture)`) and is not flagged moving. `wound = wound_tier(body)` if any.
* `near`/`far` split, distance band, posture (sight >= Silhouette) and "outside" come from `space.view.place_view`.
  Distance bands (upper bound inclusive): Close `<= ARM_REACH_M + 0.2214`; TwoSteps `<= 2*0.70965`; FewSteps
  `<= 3.66` (12 ft, Hall 1966); TenSteps `<= 7.0965`; TwentySteps `<= 14.193`; else Far
  (`STEP_M = 0.415 * 1.71`; `ARM_REACH_M` = fist reach of the physics weapon table).
* Engine ids never leave: entries carry `EntityRef` (§3.9).

### 3.7 "Where am I" (`stage_where`)

For a non-wild place: place kind (+ `is_home`). For a wild place (tag `wild` and known biome):

| quantity | rule |
|---|---|
| canopy density (forest only, `place.cover` 0..1) | `< 0.4` Sparse; `>= 0.7` Dense; else Open. [both thresholds unverified in PY: forest-mensuration canopy closure classes] |
| clear sight distance | `d_detail = FOREST_DETAIL_L (1.0) * sight_path_m` -> DistBand |
| motion-only distance | `d_move = FOREST_HIDE_L (2.0) * sight_path_m` -> DistBand (omitted if same band as clear; if the clear band is Far, only "far") |
| light under canopy (`place.sky_light` = share of outside light, Monsi & Saeki) | none if `sky_light` is None or `>= 1` or day unknown; night -> Dark; day: `< 0.2` Dim; `< 0.6` HalfShade; else Light [thresholds unverified] |
| fog | `env_outside.fog` |
| precipitation | `pr = snow_mm + rain_mm`; `pr <= 0` none; `air_c <= 0` Snow; else Sleet if `snow_mm/pr >= 0.5` else Rain. `air_c` unknown: Snow if `snow_mm > 0` else Rain if `rain_mm > 0` |
| ground | `env.ground.surface` in {mud, snow, ice, shallow_water}; dry is not reported (indistinguishable from unknown) |

(The forest thresholds come from `d = -L ln q` with `q = e^-1` and `e^-2`.) Physics splits precipitation by wet-bulb, so
`snow_mm > 0` can occur above 0 C — hence the air-temperature rule.

Open-light line (only one owner of "light" per observation): day unknown -> none; indoors (or no place) ->
WindowLight/WindowDark; under a canopy already described by `canopy_light` -> none; open sky -> Light/Dark.

Tests (test_scene_weather_words): snow_mm > 0 in warm air is rain/sleet, not snow; in frost it is snow; no precip ->
nothing; unknown air keeps the old choice.

### 3.8 Grips (`stage_grip`)
While `fight.grabbed[holder] = {target, what}` exists, **every moment** (not only at the `grabbed` event): the target's
self view lists each holder (`held_by`), and the holder's self view has `holding = target` when `what == body` (default).
Requires arena and fight state.

### 3.9 Identity: who knows whom (`stage_ident`)

A viewer **knows the name** of `a` iff: `a` is himself; or acquaintance predates the scene — a kin/acquaintance
relation, or `a` is in the viewer's tie book **as snapshotted at first access in this scene** (a tie created inside the
scene from a perceived deed does not give a name); or an **introduction in the scene**: the viewer heard at `Words`
level an utterance in which the speaker names himself, or the speaker (who knew the name) names/addresses a
present person. Then `acq[viewer] += {named}`.

Everyone else is a **stranger label** local to the viewer: `(sex, ordinal)` where the ordinal is the count of
previously labelled strangers of that sex, in the order in which the viewer first needed to refer to them
(deterministic). Looking up a target by label must not allocate new labels. Two known people with the same name
are disambiguated by an ordinal in key order.

Rust shape: `EntityRef::Known(ActorId) | EntityRef::Stranger { sex, ordinal }`; the scene keeps
`labels: Map<viewer, Map<ActorId, (Sex, u16)>>` to translate both ways. Russian case forms, ordinal adjectives, kin
words and the "character card" are [DROP]; the *facts* behind the card (occupation, allegiance, rank, stance to each
cast member with reason, skills above adult baseline sorted by level desc then key, at most 6, languages) are
available from their owning subsystems through the observation API.

### 3.10 Action menu (`_can_full`, `stage_rank`, `stage_menu`, `inputs.can_lines`)

Rows, in construction order:
1. `OpenDoor` (cost 1 min) while a visitor waits at the door [see §8.8].
2. Fight options `fight.catalog.options(actor)` (none for a bound captive: `society.can_fight`), filtered by perception:
   keep an option iff no arena, or it has no target, or its target is in `noticed(actor)`, or its target kind is not a
   person kind (`enemy | ally_up | ally_down`; places, items, doors are not perception-gated), or it is the
   **retreat** move (always offered; only the catalogue may forbid it). `rank = move_rank(kind', "", key)`, `keep = (key == retreat)`.
3. `Go` rows from the place graph (§3.14).
4. Link verbs offered by subsystems (`links.offer`: take/stow in hands, approach, press wound, gesture, free act...).
5. `Speak` to each present cast member, and the daily verbs (eat, drink, cook, wash, rest), each only if the world
   judge accepts the request.

Ranking: `kind' = spec.kind` if it is in FIGHT_KINDS or there are no fight options, else `Fight` (an enemy within reach
turns on the combat order even in a daily scene). Urgent (rank of class Urgent): `PressWound` always (it is only
offered with a bleeding wound and a free hand); `TakeInHands` when fight options are non-empty and the actor has no
weapon-kind item in hands (hands with pending transfers, §3.13; unknown hands -> not promoted). Stable sort by rank
(s01 §3.16 for classes and orders).

Fight filter: if `kind'` has the fight order and fight options are non-empty, drop rows of classes `Daily` and `Other`
except: urgent rows, fight rows, the safe verbs (wait, look around, listen, be silent) and the free-act row.

Cap (`can_lines`): `CAN_MIN = 4`, `CAN_MAX = 8`. Keep (after dedupe by (verb, target), refused rows hidden): rows
with `keep` first, then by rank, up to `CAN_MAX - 1 - (free row present)`; then the free-act row; then `Wait` (always
present). If fewer than `CAN_MIN`, pad with LookAround, Listen, BeSilent before Wait.
In Rust the cap is a property of the *controller view* (`menu(actor, limit)`), the full ranked list is always
available; the NPC policy uses the full list.

Cost classes [PY words, keep as enum]: minutes `<= 2` Quick, `<= 15` Short, `<= 60` Long, else VeryLong; effort and
money as share of the current stock in 4 bands.

`pair_ok(verb, target_kind)`: a fight verb is checked by `fight.catalog.pair_ok(key, kind)`; any other verb must appear
in this moment's menu with that target kind.

### 3.11 Speech in the moment

**Budget** (body subsystem, restated because the scene gates on it):
~~~
total    = SYL_PER_S * sec * SPEAK_DUTY[breath] * VOLUME_AIR[vol] * mult ;  syllables = floor(total)
phrase   = SYL_PER_S * BREATH_GROUP_S[breath] * VOLUME_AIR[vol] * mult
SYL_PER_S = 5 (4-7 syll/s across languages: Pellegrino, Coupe & Marsico 2011, Language 87:539)
BREATH_GROUP_S[even] = 4 s (Hixon 1973; Winkworth et al. 1995), faster 2.0, heavy 0.8 [unverified]
SPEAK_DUTY: even 0.9, faster 0.6, heavy 0.3, gasping 0.1 [unverified]
VOLUME_AIR: whisper 0.7, low 1.0, normal 1.0, loud 0.8, shout 0.6 [unverified]
0 syllables: unconscious/asleep/cannot speak, head under water, mouth busy (dive, drink, eat), no breath,
             speech capability < MIN_SPEECH (0.3)
band(syl): 0 -> None; <= 4 -> OneWord (floor(2*2.4)); <= 9 -> TwoThreeWords (floor(4*2.4));
           <= 20 -> ShortPhrase (round(5*4)); else Free            // WORD_SYL = 2.4
~~~
Per moment the scene computes `budgets[a] = speech_budget(body_view(a), step_s)` once (cached by
`(moment, world.clock)`) with `max_volume = max_volume_of(view)` and `db_at_1m`. `breathless` = sorted actors with
0 syllables. Breath words exposed: gasping/choking -> Gasping, coughing -> Ragged, held/none -> NoBreath.

**Validation of an intent's speech** (mechanics kept from `checks.check_move`): volume must be a known level and
`<= budget.max_volume` (else VolumeNotAllowed -> volume reset to Normal); utterance band must be `<=` budget band.

**What actually sounds** (`cut_says` / `speech_time.truncate`): if the utterance exceeds `budget.syllables`:
mode `world` — words are kept while the cumulative syllables fit, the outcome gets `cut = true`; if nothing or
only a bare address remains the utterance is dropped; mode `reject` or limit 0 — dropped; mode `phrase` — cut at
a phrase boundary. (Owner decision `talk.say_over_mode`; Rust default: `world`.)

**Simultaneous duplicates** (`say_dedupe`): all utterances of a moment sound at once. Sort speakers by
(-wish, reaction order, id); a speaker is dropped (move kept, words removed) if someone already kept hears him or
is heard by him (`hear_graph` either direction) and the two utterances are near-duplicates.

**Audibility** (`utt`, `hears`, `hear_graph`):
~~~
utt(speaker, volume) = { pos: arena xy, db_1m: VOICE_DB[volume or Normal], t0: 0, t1: step_s, medium: medium_of(speaker) }
hears(speaker, present, volume, others) = who_hears(utt, observers(present), penv, others)  -> {listener: HearLevel}
    // others = the simultaneous utterances of the moment (masking); None if no arena
hear_graph(present) = { listener: sorted speakers heard at >= Words at Normal volume }
~~~
Listeners include a visitor waiting behind the door. For each spoken outcome: store levels in `heard[k]`, record
`said (speaker, text, to, levels)`, run introductions (§3.9), tell the perception link the levels, and if a waiting
visitor heard words addressed to him -> the door counts as opened.

**Per-listener understanding** (`stage_hear.heard_for`): level `Words` is refined by language:
no common language -> `Foreign`; partial -> `Gist(recognised part)` (empty -> `Voice`); a listener not on the
arena -> `None`. The listener's copy of the outcome: Words -> content; Voice/Noise -> "a voice", no content;
Foreign -> "foreign speech"; None -> no speech at all; **the visible action always remains**.

**Tone** (`stage_tone`): first of `severe_pain, panic, afraid, trembling, out_of_breath, breath_heavy` among the
speaker's own body signs is attached to the utterance (what is audible in a voice).

**Who speaks in a crowd** (`speakers.pick`, `speak_urge` — a real mechanic, reused by the NPC policy):
1. only those with budget > 0;
2. *must* speak: directly asked a question in what he heard as words, or he is the lead, or named by name;
3. the rest if `wish > 0` and somebody would hear them (`hear_graph` has a listener), ordered by wish desc, id.
`urge = sum(weight_k * factor_k)` over factors (threat, goal needs speech, rank, relation, talkativeness,
breath/pain, risk of exposure, ping-pong = number of own last utterances in a row to the same addressee); weights
are an undecided owner setting in PY (urge = None) -> [NEW] defaults in §8.3.

**Knowledge** (`tell`, `witnessed`): each `(speaker, text, to, levels)`: every listener at exactly `Words` gets a
`heard.*` ledger entry (speaker referenced as the listener knows him, `addressed = to == listener`, language
understanding, trust = listener's tie to the speaker) and the speaker gets `told.*`. Each non-speech act of a cast
member `"<scene>.m<i>.<k>"` gets `seen_by.*` at the actor for every witness who saw him at `>= Figure`.

### 3.12 One moment: resolve (`_apply_full`) and perception of outcomes

Input: accepted intents (at most one per present actor; actors in `gone` ignored).

1. **Order**: sort by `(reaction_ms(body_view) [default 240], action_seconds(verb) [0 if unknown], id)`;
   actors without a body go last, sorted by id. `reaction_ms = 240 / max(caps.reaction, 0.01)`.
2. Build utterances for all speaking intents (for mutual masking).
3. **Exit crush**: `held = space.exit_held(scene, actors whose intent is Go to an offered exit)`.
4. For each actor in order, first match wins:

   | condition | effect |
   |---|---|
   | body has a forced move (`fight.forced_for`) | `fight.forced[a] = move`; outcome `done, forced`; joins the fight packet |
   | OpenDoor and a visitor waits | done; `opened = true` |
   | Go and `a in held` | `done = false` (stuck in the doorway) |
   | Go to an offered exit | §3.14 |
   | free act | continuation if busy with the same text; else run the acts pipeline; its delegate may become a fight move (matching offered row), a world act, a Go, or an unlisted retreat step. [Rust, DECISIONS.md 54: a free act that leads to another place does not become a Go in a running scene: it is refused (`MoveFailed` with the cause `exit.by_leave`), and the actor leaves by the Leave move] |
   | link verb row | `links.apply_verb`; outcome done/target; private "own feel"; public aside |
   | fight row | `moves[a] = {key, target, target_kind}`; joins the packet |
   | no executor | Wait/Look/Listen/BeSilent, Speak, or any intent with speech: done. Otherwise `done = false` and a private fumble: `rng.roll("fumble:<a>:<moment>", 3)` -> slip / reach / trip |
   | else | world act (§3.1 long actions), idempotency key `"stage:<scene>:<moment>:<actor>"` |

   Then: a gesture (if any) is applied *after* the move, not replacing it; an unexecuted tail (`left`) is reported only
   to the actor ("one action per moment"); speech is processed (§3.11) — speech of a free act also masks later
   speakers; `last[a] = verb`.
5. `prone0` = fighters whose sheet had `prone` before the packet.
6. **Fight packet**: resolve if there are moves, forced moves or the fight is live. Events of actors without a move
   this moment (beast, counter-move) become *stray* rows, one per actor in order of first event.
7. For each actor with a (forced) fight move: attach his events; **settle failure** (§3.12.1).
8. **Felt contacts** (§3.12.2).
9. **Body actions** (§3.12.3), holds, `tick` (§3.12.4) -> body events; forced-move events are added as body events.
10. Deaths (body event `death` -> `life.apply_deaths(who, cause)`); tie shifts (§3.12.5).
11. Append: body-event asides (§3.12.6), stray rows, asides, link events (`links.resolve`: deaths applied, chest
    compression -> crush), visitor step, returning arrivals (`whereabouts.settle`: someone who left and came back
    leaves `gone`).
12. `moment += 1`; clock catch-up (§3.1) with env refresh, world arrivals, scheduled departures.

**Who perceives which outcome** (`perceive_rows`): a viewer gets outcome k iff it is his own, or it has no actor
(ambient event), or the actor is not on the arena (visitor behind the door, someone who left) [see §7 B8], or
the viewer sees the actor at `>= Figure` in this moment's percepts, or heard the outcome's utterance above `None`.
Percepts for this are recomputed *after* resolution.

**Perception groups** (crowd batching; becomes an optimisation for NPC policies): key =
`hash(sorted({self} + {src | percept.level != none}))`; actors with equal keys perceive the same set.

#### 3.12.1 Move failure attribution (`stage_move_fail`)
`MOVE_FAIL_OWN = {out_of_reach, miss, target_bad, gap, no_option, holds_ground}`; `MOVE_FAIL_HELD = {push_held}`.
`holds_ground` [NEW] is the row of a fighter who chose to flee while he holds his ground on a hold order (w2 3.9). The
fight link adds it after the fight's own rows; the dropped move has no `chosen` row, so the fallback branch of
`move_fail` finds it. OWN_RESULT includes it through MOVE_FAIL_OWN.
~~~
held(a, e) = e.code == push_held and e.target == a and e.actor != a     // the one who stood firm is the actor
move_fail(a, events, move):
  if move given and exists start = first index with code == chosen and actor == a:
      own = own_fail(a, events, start, move); if own: return own
      return first e with held(a, e)
  // legacy: no move or no 'chosen'
  return first e with (e.code in MOVE_FAIL_OWN and e.actor == a) or held(a, e)

OWN_RESULT = MOVE_FAIL_OWN + {no_weapon, hit, parried, dodged, covered, cover_failed, holding, afloat, frozen, dived,
  surrendered, signal, stood_up, aided, aid_failed, drag_moved, drag_failed, drag_redundant, drag_assist, grabbed,
  wrested, wrest_failed, kept, kept_failed, breach, breach_blocked, step, approach, step_lost, swam, retreat}
AIMED      = {hit, miss, parried, dodged, out_of_reach, no_weapon, gap}
FREE_BLOCK = {free_strike, miss, parried, dodged, wound, cover_taken, gap, no_weapon, out_of_reach}
NOTE       = {chosen, target_filled, target_bad, no_option}

forced_phase(events): skip the leading run of NOTE codes; then collect indices while the event is
    (gap with target None) or (forced), one per actor (a repeated actor ends the phase)
free_strike(events, j): tgt = events[j].target; wards = {tgt}
    scan after j: cover_taken by tgt adds its target to wards; first 'retreat' -> return its actor in wards;
    any code outside FREE_BLOCK -> false
own_fail(a, events, start, move):
    aim = events[start].target or move.target        // target after catalogue substitution
    early = forced_phase(events); wards = {}
    for j in start+1.. :
        if e.code == cover_taken and aim and e.target == aim: wards += e.actor   // a's blow was taken by a coverer
        skip unless e.actor == a and e.code in OWN_RESULT and j not in early
        skip if e.forced and not move.forced
        skip if e.code in AIMED and e.target != aim and e.target not in wards
        skip if e.code in AIMED and e.code != gap and move.key != strike and free_strike(events, j)
        return e if e.code in MOVE_FAIL_OWN else None       // the first own result decides
    return None
settle(row, a, fought, events, prone0, move):
    fail = move_fail(a, events, move) if fought else None
    rise_failed = a in prone0 and row.verb is a stand-up verb and no 'stood_up' event of a
    if fail or rise_failed: row.done = false; row.fail = fail; remove row.own (the feel of a successful move)
~~~
Tests (test_move_fail_own): a cover-intercept gap (actor = coverer) is not the striker's failure; forced-phase gap and
fear gap (target None while the move has a target) are not; a free-strike miss at a retreating enemy is not the
failure of a non-strike move; a forced event is not the result of a non-forced move; own miss / out_of_reach /
miss on the ward who covered the target are failures; catalogue-filled target is honoured; push_held fails the pusher.

One deed = one outcome line (`move_events`, `step_events`): when a successful, non-forced move has a fight event that
describes the same deed by the same actor on the same target — strike:hit, grab:grabbed, keep:kept, drag:dragged,
bandage|tourniquet:aided, cover:covered, retreat:retreat, rise:stood_up — the event (richer: weapon, body part)
replaces the bare move in the perceived outcome.

#### 3.12.2 Felt contacts (`stage_felt`)
`CONTACT_CODES = {grabbed, hit, free_strike, pushed, dragged, drag_moved, wrested, beast_attack, kept, kept_failed, released}`.
For each such event with `actor != target`: if the target does **not** perceive the actor's outcome (same rule as
`perceive_rows`, with this moment's percepts and hearing; an actor with no outcome row is tested as a silent row), the
event is attached to the target's own outcome as `felt` (creating an actor-only outcome if the target did not move).
No percepts (no arena) -> nothing (everyone sees everyone). Never duplicates: if the actor's move is perceived, the
event arrives with it.
Tests: grab in the dark -> target gets `felt`; full sight -> one line, no felt; hearing the actor counts as perceiving;
hit is felt, miss is not; kept/released from behind are felt.

#### 3.12.3 Body action of a move (`stage_body.action_of`)
~~~
act = body.action_of(verb, in_water, holding, view)                 // body API: MET of running by own speed, etc.
if fighting(a) and not in_water:  drop act.posture                  // the fight sheet owns posture on land
elif verb sets posture and not in_water:  act.posture default = {sit: Sit, lie: LieUp, stand|rise: Stand, kneel: Kneel}
if verb is a swim verb and in_water:  act.swim_mode default = {swim: Swim, tread: Tread, hold_on_water|tow_to_shore: HoldOther}
if no met: act.met = exertion.met_of(verb)        // unknown verb -> no MET (body assumes rest), never a guess
if family_met given (running free act): act.met = max(family_met, act.met)
~~~
Extra action keys from subsystems for this moment (e.g. wound pressing) are merged in.
`MOVING_VERBS = {go, run, leave, flee, swim}` (posture "in motion" for involuntary sleep).

#### 3.12.4 Body tick (`stage_body.tick`) — the only place bodies advance
1. **Holds in water**: `holds = {holder: target}` from fight moves with key in `{hold, drag}` and from swim verbs
   HoldOther whose target resolves to exactly one body. For sorted holders: `hold_in_water(holder, target)`
   (marks live one step); failure with a cause other than `not_in_water` -> event `hold_failed{cause}`.
2. For bodies sorted by id: `(body, events) = advance(body, step_s, env_of(a), action[a], rng)`, exactly
   one step, for the bodies stand at the start of the moment already (§3.2 item 3); body gaps and peer errors
   -> scene gaps (each once per body); events -> `{actor, kind, cause}`; then **doze**.
3. `t_s = (moment + 1) * step_s`; then `sync_fight_sheets` (§3.15).

**Doze** (involuntary sleep): skipped if dead, asleep or in water. Needs of the person (without the `asleep` flag) are
noted on the body; posture class = InMotion if the move was a moving verb, else by body posture (lying / sitting /
standing; kneel falls back to sitting on the body side); `roll = rng.roll("doze:<a>:<int(t_s)>")` in 1..100;
`body.doze(roll, posture)` decides and emits `fell_asleep{cause}`.

**Crush**: link event `chest_compression{actor, ventilation 0..1, seconds}` is stored into the body
(`take_scene_events`); asphyxia (faint, death) is computed by the *next* `advance`.

Service fields never shown to controllers [PY]: `ventilation, seconds, force_n, at_s, level, other` and any numbers. In
Rust: events are typed; the observation layer exposes the perceptual variant (§8.2).

#### 3.12.5 Tie shifts from perceived fight deeds (`_ties`)

| fight event | deed | role of the target |
|---|---|---|
| hit, free_strike, pushed, grabbed | struck | victim |
| miss, parried, dodged | threatened | victim |
| aided, drag_assist | helped | beneficiary |
| dragged | pulled_out | beneficiary |
| covered | saved | beneficiary |

Perceivers = the target plus every viewer having any percept (level != none) on the actor **or** the target this
moment, minus the actor; others get role `witness`. `ties.perceived(deed, actor, perceivers, roles)`.

Salience of the moment for memory [PY owner-proposed table, keep as config]: emotion and strength 1..10 by event
touching the actor — hit/free_strike fear 7; pushed anger 4; grabbed fear 5; miss fear 4; parried, dodged fear 3;
aided, drag_assist gratitude 5; dragged relief 6; covered gratitude 7; the strongest wins;
`importance(involves_me, addressed_me, emotion, strength)` from knowledge.

#### 3.12.6 Body events as perceived
Kinds: `vomit, seizure, faint, woke, woke_sleep, fell_asleep` (`woke` with cause in
`{recovered, breathing, blood_loss, alcohol, drowning, hypothermia, heatstroke}` = "comes to", otherwise `woke_sleep`).
The subject perceives his own event except `faint` and `fell_asleep`; a viewer seeing him at `>= Figure` perceives it
visually; a viewer only hearing him (any level) perceives vomit / seizure / faint as a sound of unknown source;
`woke*` and `fell_asleep` are silent.

### 3.13 Gear in the scene (`stage_gear`)
`fight.gear[a] = {hands: [Option<ItemId>], worn, carried}` and `fight.items` from the world item registry; beasts empty.
An item appearing at two participants is an error.

**Pending hand transfers**: registry `hand_moves[item] = {actor, verb: draw|stow, ready_s}`. While `scene.t_s < ready_s`:
* draw: an item the registry already shows in a hand is *not yet* in the hand: slot -> None, item -> carried; `moving = Draw`;
* stow: an item the registry already shows as carried is *still* in the hands if `need = min(hands, max(1, item.grips))`
  free hand slots exist: fill the first `need` free slots, remove from carried; `moving = Stow`.

The same `moving` map feeds the actor's self view, so observation and fight state agree within a moment.

`refresh(actor)` after take/stow: rebuild his gear; items that left him and do not lie on the ground are removed from
`fight.items`. **Side moves**: an item that was in the old hands, is not in the new hands, is still his in another slot
and is not his own `stow` -> `(item, slot, t_s)` recorded; reported once in the next observation, then cleared.

### 3.14 Leaving, arriving, schedule

* **Go targets** [PY]: the lead may go to `work` (if he knows where it is and it is not here); anyone may go to the first
  neighbouring place of kind `street`. [See §8.7 for the general rule.]
* **Go**: `whereabouts.move(registry, graph, actor, to, world.clock, speed = locomotion.speed_ms(view, walk), body_view)`
  (doors are opened by the same call; no body -> 0 s and gap). On success: removed from the arena, `gone += a`,
  `departed.push(a)`, and the move is mirrored into the world registry via the world act "go to place"
  (refusal -> gap).
* **World arrivals**: anyone the world registry now places here who is not in `world_seen` nor already known to the
  scene is admitted at the door (§3.4) and becomes a `visitor` (present, perceivable, not asked for intents in PY).
* **Leave by schedule** (not in FIGHT_KINDS, not when the scene is at the workplace): a non-lead present actor, alive,
  awake and conscious, whose life agent says today is a workday with shift `[s0, s1)`, leaves to the street when
  ~~~
  start = s0 - road ; end = s1                    // road = ceil(road_minutes(actor -> work)), 0 if unknown
  due = (start <= local < end)                          if start >= 0
      = (local >= start + day_minutes or local < end)   otherwise (departure before midnight wraps)
  ~~~
  using the same Go mechanics; outcome event `schedule:leave`.
* [Rust, DECISIONS.md 54: who cannot walk (his legs carry nobody: speed capacity 0; a speed of 0 that comes from deep
  water does not count) does not leave: a Go fails with `exit.cannot_walk`, he stays in the scene, keeps his position in
  the arena and does not count at the door; he does not leave by schedule either.]
* [Rust, DECISIONS.md 68: who dies, faints or falls asleep in the moment he chose to leave does not get out: he lies where
  he set out, a living one with the failed move `exit.senseless`, and his result is `stopped`.]
* `present = cast - gone + visitors + (visitor let in)`.

### 3.15 Consciousness, fight sheets and drowning flags (`stage_faint`, `stage_fight_sync`)

One owner per fact: **the scene body owns blood, wounds and consciousness; the fight owns prone/grabbed/fainted
conditions and positions.**

`body_faint(events)` after a packet:
* event code `fainted` or `collapsed` (failed shock save) on a conscious body: `unconscious_s = FAINT_ON_S`,
  `loc_cause = shock` (asphyxia after a choke; `Body::faint_from_fight(cause)`), posture `stand|kneel|sit -> lie_down`;
* event `shock` whose apply-ops clear the `fainted` status, on a body with `loc_cause == shock`: `unconscious_s = 0`,
  cause removed. A body unconscious for another cause (e.g. drowning, 5 s) is left untouched.

Waking after the fight is the body's job (`SHOCK_WAKE_S`).

`sync_fight_sheets()` (end of every tick and before `fight_end`): for each fight sheet with a body:
`sheet.{blood_lost_l, wounds, unconscious} = actor_sheet(body).{...}`;
`sheet.conditions = actor_sheet(body).conditions + {k: old.conditions[k] for k in FIGHT_CONDS}` (prone, grabbed, fainted...).
Then status flags (sorted list per fighter):
~~~
under   = body.in_water and body.head_under            (no body -> the fight's own Under is kept; its body port
                                                        surfaces it, DECISIONS 38)
drowned = set (never cleared) if  (not alive and cause == drowning)
                               or (extra.final and in_water and cause in {None, drowning})
fainted = cleared if conscious ; set if alive, unconscious and loc_cause == shock
~~~
Tests (test_stage_faint): final death by blood loss/wound/asphyxia is not drowned; a body lacking `cause`/`in_water` is not
drowned; on land `under` is cleared and `drowned` kept (status == [drowned]); an alive body fainted from drowning is
not `drowned`.

Breath in water and blood have the same single owner. For a fighter with a body (`SceneActor.world_body`) the fight's
port neither sinks nor drowns him and runs no breath clock in water (`KernelPorts.water_breath_elsewhere`; on land that
clock is the choke's), and it does not advance his blood loss (`KernelPorts.blood_elsewhere`): he bleeds to death only in
the body's own step. The sync does not touch `ActorSheet.body`. A dive or a shove under in the fight reaches the body as
the request `BodyAction.head_under`: the body holds its breath, comes up before that runs out or when he makes a move up
(float, swim, stand), and the sync writes his Under back. A choke (`choked` row) loads the body's chest compression for the moment; the faint it brings has the cause
asphyxia and ends by the fight's `woke` row or by the body itself; the `woke` row also sets the body's hypoxia debt to 0
(s06 3.11). A body whose blood loss alone keeps it unconscious is not woken by either: its faint goes on with the cause
blood_loss, and no `Fainted{woke}` is logged (s06 test 28). The sheet and statuses of a fighter who left the scene are not
synced: the fight keeps him as he was. A fighter the fight killed dies in his body with the
cause of the `died` row (DECISIONS 38). All three go through the body: `faint_from_fight(cause)`, `wake_from_fight`,
`die_from_fight(cause)`.

### 3.16 Water of a water place (`stage_water`)

Only for `place.medium == water` (dry places get no hydrology; ground as before).

`hydro_of`: sample the planet at the world point. If dry (`not (water or river)`): nearest wet sample of the
`street` grid (`terrain.GRID` points — the same grid by which the water place entered the graph), then of the
`district` grid (5x5); nearest by squared chord on the unit sphere
(`xyz = (cos lat cos lon, cos lat sin lon, sin lat)`), ties -> first in grid order. None -> gap `water.hydro: no water near the point`.

`with_temp`: depth from `environment.body_depth(hydro)` (river: mean channel depth; lake: whole-lake depth or
point depth; sea: gap), stellar flux ratio of the planet (missing -> gap `no stellar flux`, never Earth's).
`water_temp = (temp_c | None, full, gap | None)`.

`temp_of(planet, lat, lon, depth_m, flux, clock_min)` — pure function of point, depth, flux and hour:
~~~
hour  = floor(clock_seconds(clock_min) / 3600)
W     = water_temp.hours_needed(depth_m)                 // >= 3 tau of the water body
q     = max(1, ceil(W / 8))
start = (hour div q) * q - W                             // series has W+1 .. W+q hours
result = water_temp.water_temp_chunks(weather_history(start..=hour), depth_m, flux)
~~~
Because `start` depends only on hour and depth, call order cannot change the result. Optimisation (must not change
results): the next hour of the same window is advanced by one row from the previous hour's state
(`water_temp.integrate`); weather is read in chunks <= 366*24 rows; bounded LRU caches (64 hours, 16 nearest-water
lookups). A water place with no temperature -> gap `water.temp: <reason>`.
Tests (test_stage_water): order independence; next hour reads exactly one row; row length in `[W+1, W+q]`; a missing
field gives the same gap in any order; chunk size does not matter; street grid before district.

### 3.17 Scene scheduling and end rules (`director`, `beats`)

**End check** (`ended(spec, moments, state)`), evaluated before each moment; first hit wins:
~~~
n = moments so far
limit = min(spec.max_moments, args of 'moments' rules);  if n >= limit: "moments"       // always
for rule in spec.ends (in order), skipping rules with n < rule.min_moments:
  left:            who = rule.arg or lead; if state has 'departed': who in departed; else who not in present
  objective_done, side_stopped:  state flag is true, or a list containing arg (arg None: non-empty list)
  parted|fled|won|both_out:      state.fight_reason == kind
  event:           arg in codes(state.events + outcome.event of all moments)
  time:            start_m + (floor(n*step_s/60) if step_s else n*step_min) >= arg
  idle:            k = arg or idle_moments (4); n >= k and the last k moments are all 'still'
still(moment) = no speech in the intents and no outcome with done and (effects or an event)
~~~
**Day plan** (`plan_day`): the day `[day_start, day_end)` of the lead is covered by scenes without holes or overlaps.
Schedule rows are clipped to the day and sorted by (start, index); an overlapping later row waits for the earlier.
Gaps between rows: if the place changes -> optional inserted `meal` (30 min, when hunger >= 0.6) and `rest`
(40 min, when max(sleep, fatigue) >= 0.7) as long as `>= 20` min of road remain, then `road`; if the place is the
same -> meal, rest, then `home` for the remainder. A meal row clears hunger, rest/sleep rows clear tiredness.
Per scene: `step = {road: 10, sleep: 30}.get(kind, 1)` min; `cap = {sleep: 2, road: 6}.get(kind, 10)`;
`n = max(1, min(cap, ceil(len/step)))` (and `>= min_moments = 3` in the full path); ends =
`time(end), moments(n), idle(4), left(lead)` with `min_moments` on all but the moments cap; key `"d<day>:<i:02>:<kind>"`.
Cast tiers: lead; up to `max_second = 2` seconds (first those planned and perceived by the lead, then other perceived,
by proximity); crowd; everyone else background. All numbers here are *owner-proposed pacing knobs* in PY (not
physics) -> `SceneConfig`.

**Ambient events ("beats")**: at most one per scene; fires right after the first 2 consecutive still moments, or at
`late_point = max(2, max_moments div 3)` moments if the scene never stalled; candidate chosen deterministically by
scene kind and index in the day (`sorted(keys)[i mod len]`); must fit indoors/outdoors and daylight; harmless
circumstances only. The PY table (phone buzz, door knock, kettle, colleague, light rain, bus, queue) is
setting-specific flavour -> §8.8.

### 3.18 Fold-back and merge

**Fold-back** (scene end): for each scene body (sorted) `person.body = body.fold_back(person.body, now)`, clear
`scene_held`; `spent.sweat_ml` is added to `person.body.sweat_ml` as a rounded integer (consumed later by the daily
reserves step).

**Merge of a scene world copy into the main world** (`stage_merge`) [PY]. Scenes ran on a deep copy of the world.
`diff(main, scene, participants, base)` produces rows `{part, who, key, main, scene, conflict}`:
* `time` if `scene.clock > main.clock`;
* for each participant (default: all people of the scene copy): new person -> `people.new`; else for each of
  `body` (via the fold_back hook), `mind`, `econ`, `ties` (own book only), `plan` (+ `card`) whose value differs:
  `conflict = base has the person and base[part] != main[part] and base[part] != new` (the main world changed the same
  part since the copy was taken);
* new contacts, contacts that died, hero death;
* hook parts `doors, items, whereabouts, ledger`: key-wise differences.

`merge_scene(mode)`: rows sorted by `(order[part] {time:0, people.new:1, contacts.new:2, else 3}, part, who, key)`;
mode `off` (default!) applies nothing (`reason = mode.off`); `pilot` applies to the given world; `book` applies and commits.
Conflict rows are skipped (`reason = conflict`); link world data (law cases, wars, items, place traces) and society
are copied wholesale from the scene.
Tests: off by default (cash stays 5, first skipped reason `mode.off`); pilot applies cash 5 -> 3 and adds guest `g1`
(2 applied rows) and logs one journal line; a part changed in main since `base` -> skipped with `conflict`.

Rust: **no world copy, no merge** (§8.1). The diff/merge algorithm is retained only as the specification of the
optional `World::fork()` / `World::adopt(fork, policy)` what-if facility.

---

## 4. Public API

~~~rust
pub trait Controller {            // one per actor; default = NpcPolicy
    fn decide(&mut self, obs: &Observation) -> Intent;
}

impl Scene {
    pub fn open(world: &mut World, spec: SceneSpec) -> Result<Scene, SceneError>;       // §3.2
    // --- perceive ---
    pub fn present(&self) -> Vec<ActorId>;
    pub fn observe(&mut self, world: &World, actor: ActorId) -> Observation;            // §2, §3.6-3.11
    pub fn menu(&mut self, world: &World, actor: ActorId, limit: Option<usize>) -> Vec<MoveOption>;  // §3.10
    pub fn percepts(&mut self, world: &World) -> &BTreeMap<ActorId, Vec<Percept>>;      // cached per moment
    pub fn hear_graph(&mut self, world: &World) -> BTreeMap<ActorId, Vec<ActorId>>;
    pub fn speech_budget(&mut self, actor: ActorId) -> SpeechBudget;
    // --- intent ---
    pub fn validate(&self, intent: &Intent) -> Vec<IntentIssue>;    // §3.11, pair_ok, menu membership
    pub fn normalize(&self, intent: Intent) -> Intent;              // repair: illegal move -> Wait,
                                                                    // over-volume -> Normal, etc.
    // --- resolve ---
    pub fn step(&mut self, world: &mut World, intents: Vec<Intent>) -> MomentResult;    // §3.12; missing actors = NPC policy
    pub fn ended(&self, world: &World) -> Option<EndKind>;                              // §3.17
    pub fn close(self, world: &mut World) -> SceneLog;                                  // fold-back §3.18
    // --- membership ---
    pub fn admit(&mut self, world: &mut World, who: ActorId, at: Entry);                // Door | Point(xy)
}
pub fn run_scene(world: &mut World, spec: SceneSpec, controllers: &mut ControllerSet) -> SceneLog;
pub fn plan_day(view: &DayView, cfg: &SceneConfig) -> Vec<SceneSpec>;                   // §3.17
pub fn step_seconds(spec: &SceneSpec) -> f64;

pub struct MoveOption {
    pub id: MoveId,                    // stable within the moment
    pub verb: VerbKey, pub fight_key: Option<FightMoveKey>,
    pub target: Option<EntityRef>, pub target_kind: TargetKind,   // enemy|ally_up|ally_down|place|item|door|none|free|person
    pub cost: CostClass, pub rank: u8, pub urgent: bool, pub keep: bool,
}
pub enum IntentIssue { NoMove, VerbNotOffered, TargetNotOffered, TargetKindWrong, VolumeNotAllowed,
                       SpeechTooLong, NoBreathForShout, AddresseeUnknown }
pub struct MomentResult {
    pub i: u32, pub minute: WorldMinute,
    pub outcomes: Vec<Outcome>,                            // typed, world truth
    pub seen_by: BTreeMap<ActorId, Vec<usize>>,            // indices each actor perceived (§3.12)
    pub heard: BTreeMap<usize, BTreeMap<ActorId, Heard>>,  // Heard = None|Noise|Voice|Words|Foreign|Gist(f)
    pub felt: BTreeMap<ActorId, Vec<FightEvent>>,
    pub issues: Vec<(ActorId, IntentIssue)>,
}
~~~
The canonical loop (replaces `loop.run_scene` / `one_moment`):
~~~
scene = Scene::open(world, spec)
loop:
    if let Some(end) = scene.ended(world): break
    for a in scene.present():  obs[a] = scene.observe(world, a)       // all observations before any decision:
    for a in scene.present():  intent[a] = controller(a).decide(obs[a])   // actors move blind and simultaneously
    intents = normalize(each) ; drop simultaneous duplicate utterances ; truncate speech to budget
    result = scene.step(world, intents)                                // sorted by actor id on entry
log = scene.close(world)
~~~
`ended` returns `Moments` unconditionally once `max_moments` is reached, even if no rule fired.

**Events emitted to the world event log** (typed): `SceneOpened`, `SceneClosed{end, fight_reason}`, `MomentResolved`,
`ActorSeated{xy, facing}`, `ActorAdmitted{door}`, `ActorLeft{to, reason: Go|Schedule}`, `ActorArrived`,
`Utterance{speaker, volume, to, cut}`, `Heard{listener, level}`, `Introduced{listener, who}`, `FightEvent(..)`,
`MoveFailed{actor, cause}`, `Felt{target, event}`, `BodyEvent{kind, cause}` (vomit, seizure, faint, woke, fell_asleep,
hold_failed, death), `GearSideMove{actor, item, slot}`, `Witnessed{act, by}`, `TieDeed{kind, actor, perceivers}`, `Gap{name}`.

---

## 5. Dependencies and cross-cutting needs

| needs | from |
|---|---|
| place graph, `Place{kind, medium, area_m2, tags, biome, cover, sky_light, sight_path_m}`, neighbours, whereabouts move/settle, road minutes | space |
| arena ops: place/remove/clamp/in_bounds/bearing/rel_angle/dist, `body_radius_m`, `shoulder_width_m` | space.positions |
| `place_view` near/far split, `dist_band`, `near_m` | space.view |
| `perceive_all`, `who_hears`, `senses_of`, `detect_range_m`, `sight_level`, `forest_level`, `where_key`, sound table, `SIGN_LEVEL` | perception |
| `open_body`, `advance`, `body_view`, `actor_sheet`, `fold_back`, `hold_in_water`, `doze`, `note_needs`, `take_scene_events`, `visible_signs`, `own_signs`, `wound_tier(s)`, `scene_exhausted`, `speech_budget`, `max_volume_of`, `reaction_ms`, `met_of`, `action_seconds`, `locomotion.speed_ms` | body |
| `freeze`, `catalog.options`, `pair_ok`, `forced_for`, `resolve_moment`, `outcome`, `enemies`, `alive`, `dist`, `reach_m`, `arm_reach_m`, `water_at` | fight |
| `outside_env`, `env_at`, weather history, `water_temp`, `body_depth`, planet sampling/refine | environment / weather / planet |
| fire sources, plumes, room smoke | fire |
| item registry, hand moves, seen gear | gear |
| stance, sides_for, side_code, address form, orders, fear shift, group cohesion, captivity | society |
| traits, mood, skills | mind |
| tie view, perceived deeds | ties |
| ledger: heard/told/seen_by, salience | knowledge |
| languages: understanding level of an utterance | languages |
| life agents: workday/shift; local minute, day length; apply deaths | life |
| world judge / act (daily verbs), acts pipeline (free acts) | actions (s11) |

Cross-cutting:
* **RNG**: one stream per scene `derive(world.seed, "stage:" + spec.key)`; keyed rolls (`"doze:<actor>:<moment>"`,
  `"fumble:<actor>:<moment>"`) must be order-independent (hash of key); the fight uses the same stream object.
* **Time base**: integer world minutes; scene seconds = `moment * step_s`.
* **Determinism**: iterate actors in sorted order everywhere (`BTreeMap`); moment order by (reaction, duration, id).
* **Gap log**: `Scene::gap(name)` de-duplicates; gaps never become guessed numbers.
* **IDs**: actors are world person ids; beasts are creature ids; item ids unique across the scene.
* **Idempotency**: world acts keyed `"stage:<scene>:<moment>:<actor>"`.

---

## 6. Invariants and tests worth porting

Invariants:
1. `t_s == moment * step_s` exactly; `scene_minute == world.clock` after every step; opening before the world clock errors.
2. Every seated position is inside the arena; own pairs within `TALK_M`; apart groups mutually see at `>= Figure`
   whenever any range > 0 fits the arena.
3. At most one fight packet per moment.
4. Bodies advance only in `tick`; after `tick`, fight sheets' blood/wounds/unconscious equal the bodies'.
5. A viewer never receives an entity he has no percept (or fallback) for; no engine ids or numbers of hidden state
   cross the observation boundary; side guess only by sight/touch; tie only if identified.
6. A target within the viewer's reach always has an entry (touch or hearing fallback).
7. One person = one entry per observation (no duplicates across near/far/channels).
8. A contact event is either perceived with the actor's move or `felt` — never both, never neither (given an arena).
9. Retreat is always in a fight menu and survives the cap; Wait is always in the menu; menu size in `[4, 8]` when capped.
10. `drowned` is monotone; `fainted` follows body consciousness with cause shock.
11. Water temperature is independent of query order and cache state.
12. Same seed + same intents -> identical `SceneLog` fingerprint.

Concrete cases are listed inline in §3.1, §3.3, §3.6.3, §3.6.7, §3.7, §3.12.1, §3.12.2, §3.15, §3.16, §3.18.
Additional: `fight_end` with no hit in the log -> `parted`; with a hit -> `fled`; no fight -> None
(test_stage_fight_end_hits). Underwater speaker/listener: hearing level follows the medium-boundary loss
(test_medium_hearing). `breathless` equals the sorted set of zero-syllable budgets (test_stage_budgets).
Water: lake gives `water_c`; river depth = mean of channel; sea -> gap; missing flux -> gap, not Earth; shallow water place
gives `depth_m`, river gives `flow_ms`; zone water overrides the general depth/flow at the actor's point.

---

## 7. Known bugs / weak spots in the Python version

Tests could not be executed in this environment (no `pytest` installed), so no pass/fail status is reported; the list
below is from reading the code.

* **B1 "moved" never resets.** `Ports.last[a] = verb` is written for every intent (including Wait) and never cleared,
  and `percepts(moved = last)` treats `a in moved` as "moving". After his first moment every actor is a moving source
  with step sounds for the rest of the scene. Rust: `moved` = actors whose *previous resolved* move displaced them
  (or was a moving verb), recomputed each moment.
* **B2 Doze roll key** uses `int(t_s)` read *before* `t_s` is updated, so it is the previous moment's time, and for
  sub-second steps keys collide. Rust: key by moment index.
* **B3 Transitive "own" grouping.** A own B, B own C, A enemy C puts A and C in one ring. Rust: build groups by side id
  first; with pairwise stances, split a component that contains an Apart pair (greedy by id).
* **B4 Seating ignores fixed actors and collisions**: free groups are laid out as if fixed actors did not exist; clamping
  can collapse several people onto one wall point; late arrivals all spawn on the same door point. Rust: §8.4.
* **B5 Angle conventions**: compass facing converted to math angle by hand in two places (`stage_scene._observers`,
  `stage_touch.add_touch`). Rust: single `Compass` type.
* **B6 Merge is off by default** — scene results never reach the main world unless a caller opts in; parts are replaced
  wholesale (lost updates), link world data is overwritten wholesale, `time` is applied by advancing the main world
  (re-simulating what the copy already simulated), and a private method is called for new contacts. Rust: no copy.
* **B7 Variable shadowing** in `_apply_full`: `lv` is first the link-verb table and later the hearing levels; the default
  `({}, set())` gives `mine` a set where a dict is expected (safe only because the set is empty).
* **B8 Omniscience leak**: an outcome whose actor is not on the arena (left, behind the door) is perceived by everyone.
  Rust: departures are perceived by those who saw/heard the actor in the previous moment's percepts.
* **B9 Two shoulder constants**: 0.25 (shield width) vs 0.259 (footprint, Drillis & Contini 1966). Rust: one constant 0.259.
* **B10 Process-global caches keyed by `id(planet)`** in `stage_water` (kept alive by holding the object). Rust: cache keyed
  by `(PlanetId, lat, lon, depth, flux, hour)` inside the world.
* **B11 Faint marker** `unconscious_s = 1e-6` and "extra" dict keys (`loc_cause`, `final`) as state; `_drowned` is a heuristic
  over them. Rust: typed consciousness state (§8.6).
* **B12 Recomputation**: percepts are computed up to three times per moment (state, view, rows), `hear_graph` is O(n^2)
  `who_hears` calls per state, `stage_rank._armed` rebuilds the whole fight gear per menu. Rust: per-moment cache with
  explicit invalidation at resolve.
* **B13 Square arena with a door on the east wall** regardless of the place geometry; outdoor places also get a "door".
* **B14 Go targets** are hard-wired (lead -> work, anyone -> first street neighbour).
* **B15 Dead module** `stage_seen` kept only for tests.
* **B16 Global mutable switches** around a scene run (`modes.enable()`, `checks.HIDE_ISSUE_CODES`) — not re-entrant.
* **B17 Visitors are never asked for intents** (present but passive).
* **B18 Fight end polled in `state()`** every moment with a full sheet sync as a side effect of a read.

---

## 8. Improvements for the Rust design

### 8.1 Scenes run in place — no world copy, no merge
A scene borrows the world mutably, registers its actors as *scene-held* (their daily tick is suspended for the fields
the scene owns: body, position, hands) and writes back at `close`. Several scenes may run at different places in the
same world tick as long as their casts are disjoint (enforced by the scene-held flag). [NEW] `World::fork/adopt` with
the §3.18 diff remains available for speculative runs.

### 8.2 Controller API (perceive -> intent -> resolve)
* `Observation` is the only thing a controller sees; it is typed and contains no prose. A separate optional
  `render` crate may turn it into text for any language.
* `Intent` references menu rows by `MoveId` plus optional free act (s11), utterance, gesture. No text parsing;
  `validate` returns typed issues; `normalize` is the deterministic repair (illegal move -> Wait, keeping a legal
  utterance; over-budget speech truncated by the world; illegal volume -> Normal). This preserves the PY `peel`
  order: drop speech and volume first, replace the move only if the move itself is illegal.
* An actor with no intent submitted for a moment is driven by the NPC policy — the engine never waits. The Python
  "moment gate" (defer/stop on missing LLM answers) disappears.

### 8.3 [NEW] NPC policy
Utility over the full ranked menu:
`U(move) = w_class[rank] + need terms (body needs, fear, morale) + goal terms (orders, schedule, side task) + relation terms`,
argmax with seeded tie-break by `(rank, id)`. Speech: uses `must_speak` and `urge` (§3.11) with default weights
[NEW]: threat 0.25, goal 0.25, rank 0.10, relation 0.10, talkativeness 0.15, breath/pain -0.20, exposure risk -0.30,
ping-pong -0.05 per repeat; speaks if `urge > 0` and someone would hear. Utterances are typed speech acts (§8.5).
Perception groups (§3.12) let identical NPC decisions be computed once per group.

### 8.4 [NEW] Arena from real geometry
Arena polygon and doors come from the place (room footprint, exits per graph edge); outdoor places have an open
boundary with exits by bearing to neighbours. Seating keeps §3.3 but (1) includes fixed actors as obstacles,
(2) relaxes overlaps to a centre distance `>= 2*body_radius`, (3) admits arrivals at the door of the edge they came
through, offset along the wall when occupied.

### 8.5 [NEW] Typed speech acts
`Utterance { act: Greet | IntroduceSelf | Address(EntityRef) | Ask(Topic) | Answer(u32) | Order(..) | Threat | Plea | Inform(FactRef) | Signal, lang, volume, syllables }`.
Introductions (§3.9), "asked directly", "named", repeats and truncation (fraction of syllables heard) work on
structure instead of regular expressions over Russian text. A free-text payload may ride along untouched.

### 8.6 [NEW] Typed consciousness and immersion
`enum Consciousness { Awake, Asleep, Unconscious { cause: Shock | BloodLoss | Drowning | Asphyxia | Alcohol | Cold | Heat, since_s } }`
and `enum Fate { Alive, Dead { cause } }` on the body; fight status flags (`under`, `drowned`, `fainted`) become *derived
views* computed on demand instead of being synchronised twice per moment.

### 8.7 [NEW] General movement between places
Every actor may `Go` along any graph edge he perceives or knows (door, path, street), subject to doors/locks and exit
crush; NPCs use it for schedule, flight and pursuit. A scene may *follow* its lead through an edge (re-seat in the new
place) instead of ending with `left`.

### 8.8 [NEW] Ambient events and visitors as world mechanics
Replace the fixed beat table and the "guest" script with: (a) ambient events generated by the world itself (weather
change, a neighbour's noise, a caller arriving because *his* schedule brought him); (b) a `Visitor` state machine
`AtDoor{waited} -> In | Gone`: enters when the door is opened or when he hears words addressed to him; leaves after
`patience` moments (PY proposed 2; [NEW] derive from the visitor's errand urgency and traits). PY picks the guest
kind by `blake2b(seed|scene|"guest") mod 3` (neighbour, courier, known contact) — replace by whoever the world
actually routes to this door.

### 8.9 [NEW] Fill the declared perception gaps
State for `dark_adapt_min` / `lux_before` (track per-actor light history in the scene), `stunned_db` (after a clang at
close range), `water_in_ears` (after surfacing), `sleep_depth`, per-eye injuries, innate deafness/blindness/myopia from
the person record.

### 8.10 [NEW] Automatic scene opening
The world opens a scene on its own when fine resolution matters: hostile stances within mutual detection range, a body
entering water, a pursuit, a death-risk event; and closes it by the §3.17 rules. Daily life stays coarse unless a
controller requests a scene.

### 8.11 Smaller cleanups
One per-moment cache struct (`percepts, hear_graph, budgets, menu`); one `moved` set; gaps as an enum with payload;
service/public split of events by type rather than by key filtering; `SceneConfig` holding all pacing knobs
(`idle_moments 4, min_moments 3, max_second 2, default_step 1, default_max 10, step{road 10, sleep 30},
max{sleep 2, road 6}, meal 30, rest 40, road 20, hunger_at 0.6, tired_at 0.7, guest_wait 2, CAN_MIN 4, CAN_MAX 8`).

---

## 9. Dropped (not specified as engine behaviour)

* `sim/stage/voice_prompt.py`, `role_text.py`, `reask.py`, `questions.py`, `batching.py`, `crowd.py`, `moment_gate.py`,
  `answer_clean.py` — LLM prompting, re-asking, batching and network-failure gating.
* `sim/stage/intent.py` — parsing Russian free text into an intent (replaced by typed intents); `checks.py`,
  `checks_prose.py`, `say_filters.py`, `repeats.py`, `say_cut.py` — text heuristics (new names, Latin letters, markup,
  digits, vocative, repeat ratio); only volume/length/pair validation is kept (§3.11).
* `sim/stage/fact_lines.py`, `fact_texts.py`, `lexicon.py`, `body_words.py`, `look_words.py`, `place_words.py`,
  `tie_words.py`, `percept_lines.py`, `fight_verbs.py`, `line_consistent.py`, `digest.py`, `talk_feed.py`, `scenelog.py` —
  Russian prose rendering of facts, memory digest text, conversation feed text.
* `inputs.py` block assembly (prompt blocks, future/hidden-word scrubbing, 8000-char cap) — replaced by `Observation`;
  its menu cap and cost classes are kept (§3.10).
* `stage_ident.py` Russian declension of stranger labels and ordinals, kin words (`HERO_ROLE`), character card text,
  scene goal/fear phrases — the identity *rule* is kept (§3.9).
* `stage_where.py` / `stage_place.py` word tables — thresholds kept as enums (§3.7).
* `stage_grip.py` lines, `stage_life.py` BODY_LINES, `stage_full.py` GUEST_PLAIN / PLACE_FORMS / greeting strings — text;
  mechanics kept.
* `stage_seen.py` — dead code.
* `stage_run.pilot_spec`, `to_local_hour`, heroine-specific branches (`HERO`, contacts of the heroine, ledger name
  `heroine`), golden path (`full=False`), owner-approval registry plumbing (`owner.proposed`) — book/pipeline specific;
  numbers moved to `SceneConfig`.
* `stage_merge` modes `off/pilot/book` and the journal line — replaced by in-place scenes (§8.1).
