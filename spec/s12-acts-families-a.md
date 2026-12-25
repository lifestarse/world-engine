# S12 - Acts families A: food, body care, craft, trades, elements, land & animals

Reverse-engineered from the Python engine (read-only): /mnt/C/Users/user/claude translator tool/books/ryu-an/engine,
modules sim/acts/fam_food*.py, fam_body_care.py, fam_craft*.py, fam_trades*.py, fam_elements*.py, fam_land_animals*.py,
data under sim/acts/data/{food, body_care, craft, trades, elements, land_animals}, tests sim/acts/tests/test_fam_*.py.
Target: a pure, deterministic, seeded Rust world engine. This spec sits on top of S11 (acts framework: Frame, Plan, primitives,
Ruling, Effect, Process, Trace store, ActFamily trait) and must use S11's types where they exist.

Coverage: all 28 Python modules of the six families were read in full (7 330 lines), plus all their data files' schemas and the
seven test modules. Lexicons, Russian morphology parsers and feel/prose tables were read only enough to classify them as dropped.

## 1. Purpose and scope

These six families are the "doing things to the material world" layer of the action pipeline. Each family turns an intent
(class + role bindings, chosen by an external controller or by an NPC utility planner) into: a refusal reason or a plan of
closed-set primitives, a skill-check specification (CheckSpec), a cost (active seconds, passive/unattended seconds, MET key),
an outcome keyed by the check degree (typed effects on things, bodies, places, creatures), traces left on the place, a
sensory signature for witnesses, and social qualifications (the society/law subsystem decides consequences; families never forbid
an act for social reasons).

| family | simulates | Python LOC | style |
|---|---|---|---|
| food | eating, drinking, cooking (boil/fry/roast/bake/smoke), preserving (salt, dry, ferment, chill, freeze), milling, milking, churning, feeding others, breastfeeding, food spoilage (Q10), food poisoning | 1 769 | code-heavy, numeric |
| body_care | sleep/rest/posture, hygiene, toilet, dressing, hair, home upkeep, laundry/mending, childcare and nursing, first aid/medicine, childbirth, intimacy, beast self-care (128 classes) | 545 | data-driven, symbolic magnitudes |
| craft | material working: cut, saw, plane, drill, forge, cast, mould, fire clay, spin, weave, sew, plait, knot, tan, dye, glue, build, repair, sharpen, polish, bend, knap, felt, dismantle; recipes; long processes | 1 254 | properties+capabilities, numeric |
| trades | occupational work keyed by O*NET DWA/IWA/GWA and ATUS 05; router to other families + 120 own classes (mining, transport, warehouse, guard, management, accounting, services, machines) | 789 | data-driven router |
| elements | fire (kindle, feed, fan, carry, extinguish, set fire, warm, heat, boil, dry, light), water (draw, carry, pour, dam, dig ditch/pit, drain), ice/snow (break ice, melt snow), shelter (seek, build), wallow | 1 056 | judge/price only; execution via ports |
| land_animals | ploughing, sowing, planting, weeding, watering, reaping, threshing, felling, foraging, hunting (two-roll), trapping, fishing, herding, milking, shearing, slaughter, butchering, taming, harnessing, leading, vet care; beast own actions (graze, dig, mark, groom, nest, display, guard); crop growth/trap daily tick | 1 917 | stateful subsystem + rules |

Out of scope here (other specs): the generic pipeline and primitive table (S11), body physiology that consumes the effects (S06),
fire/water/hazard physics behind the elements ports (S10, P4), items/space registries (S09), society/law (S04), perception (S08).

## 2. Shared data model (all six families)

~~~rust
// From S11 (reuse): Primitive (closed set of ~65), Role, Frame, Plan, Step, Ruling, Effect, Process, TraceStore, ActFamily.
pub enum Difficulty { Routine, Easy, Average, Hard, VeryHard, Extreme }          // index 0..5; shift = clamp(idx + steps, 0, 5)
pub type Degree = i8;                                                            // {3, 2, 1, -1, -2, -3, -4}; -4 = impossible
pub enum Skill { Melee, Archery, Firearms, Wrestling, Dodge, Parry, Stealth, Athletics, Climbing, Lockpicking, Surgery, Craft,
                 Attention, Insight, Deception, Persuasion, Composure }
pub struct CheckSpec { skill: Skill, difficulty: Difficulty, modifier: i16 /*-60..60*/, advantage: u8, disadvantage: u8,
                       tool: Option<ToolBonus { for_: Vec<Skill>, quality: i8 /*-25..25*/ }> }
pub enum SocialQual {                        // emitted, never blocking
  Property { act: Consume | Use | TakeProduce, owner: AgentId, thing: EntityId },    // food
  Person { act: ForceFeed | TouchUnasked | .., victim: AgentId },
  Custom { act: Hospitality, guest: AgentId },
  Law { key: LawKey /*stole damaged trespass insulted wounded robbed abducted arson property_damage water_take water_rights land_use wood_take fire_use*/,
        actor: AgentId, victim: Option<AgentId> },
}
pub struct Sign { sight: Option<SignTag>, sound: Option<SignTag>, smell: Option<SignTag>, loud: u8 /*0..3*/ }   // for perception
pub enum RefuseReason { /* per family, see 3.x; keep as namespaced enums: food::Refuse, craft::Refuse ... */ }
pub struct Refusal { reason: RefuseReason, attempted: bool /* time spent and visible to witnesses */, seconds: f64 }
~~~
Determinism contract (all families): pure functions of (intent, facts snapshot, data tables, rolls). Rolls are drawn by the caller
from a keyed RNG stream: key = (world seed, actor id, act sequence number, tag) -> u64 -> d(sides) or [0,1). Tags used:
food ":ill" d1000, ":sev" d100, ":onset" d100, ":vomit" d100 (eater id suffixed for feed); land "a" (main check), "kill",
"fish:n", "gather:risk", "trap:<trap id>:<species>" (prefixed by day), beast "display", "idle", "which". Iteration over
candidate things is always sorted (in-hand first, then near, then by id) so that results never depend on hash order.
Time base: seconds inside an act, minutes for body_care/trades costs, world minute for timestamps (milked_at, poison from_min),
world day for land daily tick and forage resets, world hour for land traces.


## 3. Algorithms per family


## 3.1 Family FOOD (eat, drink, cook, preserve, feed, spoil, poison)

Source: sim/acts/fam_food*.py; data sim/acts/data/food/{foods.json, tools.json, classes.json, spoil.json, feel.json}.
All files are small (<35 KB): **embed** (include_str! + serde), validate once at startup/test (rules in 3.1.6). feel.json is prose only (dropped).

### 3.1.1 Data model

~~~rust
enum FoodProp { Edible, Drinkable, Pourable, Liquid, Boilable, Cookable, Sliceable, Peelable, Guttable, Pluckable,
  Butcherable, Washable, Mixable, Kneadable, Saltable, Smokable, Dryable, Fermentable, Grindable, Crackable,
  Churnable, Meltable, Steepable, Perishable, DryStore, RawMeat, HerbivoreFood, CarnivoreFood, Fragile, Cooked,
  Fermented, Salt, Fat }
enum FoodLabel { Raw, Sliced, Peeled, Gutted, Plucked, Washed, Kneaded, Cooked, Under, Burnt, Boiled, Smoked,
  Salted, Dried, Fermenting, Fermented, Melted, Chilled, Frozen, Covered, Stored }   // closed set; others = error
enum SpoilKind { Rot, Mould, Sour, None }
enum CookMethod { Boil, Fry, Roast, Bake, Smoke, Dry }
enum HeatMode { Boil, Fry, Roast, Smoke, BakeEmbers, Bake, Melt, MeltSoft, Dry, Thaw }

struct FoodDef {                 // foods.json "foods": 35 rows keyed by product id
  id: FoodId,
  kcal_100g: f32,                // USDA SR order of magnitude [not verified]
  water_pct: f32,                // 0..100
  unit_kg: f32,                  // mass of one "piece"
  props: BitSet<FoodProp>,
  shelf_h: f32,                  // hours to spoil (raw, whole, 20 C); 0 => never spoils
  spoil_kind: SpoilKind,
  raw_risk: u16,                 // per-mille illness if eaten not cooked (pathogens), removed by full cooking
  cook: Map<CookMethod, f32>,    // base minutes (for 1 kg) per method; core_c (deg C) informational
  into: Map<ActKey, FoodId>,     // boil, fry, bake, mix, grind, churn, ferment, butcher, cook
  needs_water: Map<ActKey, f32>, // litres water per kg input (flour mix 0.65, boil 4.0; grain boil 3.0)
  yield_: Map<ActKey, f32>,      // butcher, churn (milk->butter 0.04)
  ferment_h: Option<f32>,        // base ferment hours at best temperature (milk 18, dough 4)
  ferment_needs: Option<FoodId>, // salt for sauerkraut-type
  sours_into: Option<FoodId>,    // milk -> soured milk when spoil>=1 unless boiled
  ethanol_g_per_kg: f32,
}
struct FoodState {               // attached to a Thing ("fs")
  food: FoodId,
  labels: BTreeSet<FoodLabel>,
  spoil: f64,                    // fraction of shelf life consumed, 0..inf
  cook: f64,                     // cumulative doneness; 1.0 done; >=2.0 on dry heat = burnt
  dry: f64,                      // 0..1
  ferm: f64,                     // 0..1
}
struct ToolDef { caps: BitSet<ToolCap>, pace: f32, improvised: bool, vessel_l: Option<f32> }
enum ToolCap { Edge, Pot, Pan, Skewer, Container, Lid, Cloth, Grind, Crush, Churn, Surface, Store,
               Full /* derived: container that has contents */ }
struct MilkDef { l_per_min: f32, l_per_milking: f32, kick_strong: bool }
struct FoodClass {               // classes.json "classes", 38 rows
  key: ClassId, roles: Map<Role, RoleKind>,        // RoleKind = food|tool|beast|person|any|place
  need: Need,                                      // hands:u8, prop:[FoodProp], tool:[ToolCap], material:[FoodProp],
                                                   // water, surface, cold, frost, heat:[HeatMode], lactating,
                                                   // infant, recipient, mouth : bool
  steps: Vec<(Primitive, Role)>,                   // plan template (closed primitive set, see section 5)
  work: Work { unit: WorkUnit /*Kg|Item|L|Fixed|Milk*/, s: f32 },
  passive: Option<PassiveKind /*Cook|Dry|Ferment|Melt|Chill|Thaw|Steep*/>, method: Option<CookMethod>, attend: bool,
  skill: Option<Skill>, difficulty: Option<Difficulty>,   // both or neither
  met: MetKey,                                     // key into body MET table
  sign: SensorySignature,                          // {sight: Small|Medium|Large, sound: Tag?, smell: Tag?}
  traces: Vec<TraceId>, result: ResultKind,
  fail: Map<i8 /*-1,-2,-3*/, FailKind>,            // Partial|Spoil|Under|Burnt|Spill|Miss|InjuryCut|InjuryBurn|InjuryCrush|InjuryKick
  delegate: Option<Delegate>, resolve: Vec<ClassId>,   // abstract "cook" resolves to [boil, bake, fry, roast]
}
struct TraceDef { sense: Sense /*Sight|Smell|Sound*/, fade_h: f32 }   // fade at 20 C without rain
~~~

Trace table (sense, fade_h): offcuts sight 48; peelings sight 72; offal smell 96; blood sight 120; feathers sight 240; flour_dust sight 24; shells sight 720; stew_smell smell 2; fried_smell smell 3; baked_smell smell 3; smoking_smell smell 24; sour_smell smell 12; byre_smell smell 6; puddle sight 3; crumbs sight 24; spit sight 1; vomit smell 48; rot_smell smell 24; ash sight 240.

Class table (hands; needs; work unit/seconds; passive; skill difficulty; fail -1/-2/-3):

| class | hands | prop / tool / place needs | work | passive | skill | fail |
|---|---|---|---|---|---|---|
| cut | 1 | sliceable / edge | kg 90 | - | craft routine | partial/spoil/injury_cut |
| peel | 2 | peelable,guttable / edge | kg 300 | - | craft routine | partial/spoil/injury_cut |
| gut | 2 | guttable / edge | item 240 | - | craft easy | partial/spoil/injury_cut |
| pluck | 2 | pluckable | item 900 | - | - | - |
| butcher | 2 | butcherable / edge | kg 120 | - | craft average | partial/spoil/injury_cut |
| wash | 1 | washable,raw_meat,edible; water | kg 60 | - | - | - |
| mix | 1 | mixable; water; container or surface | kg 120 | - | craft routine | partial/spoil |
| knead | 2 | kneadable,mixable / surface or container | kg 600 | - | craft easy | partial/spoil |
| boil | 1 | cookable,boilable / pot; water; heat boil | fixed 120 | cook(boil), unattended | craft easy | under/burnt/injury_burn |
| fry | 1 | cookable / pan; heat fry; fat optional | fixed 60 | cook(fry), attend | craft average | under/burnt/injury_burn |
| roast | 1 | cookable; heat roast | fixed 60 | cook(roast), attend | craft average | under/burnt/injury_burn |
| bake | 1 | cookable; heat bake or bake_embers | fixed 120 | cook(bake) | craft average | under/burnt/injury_burn |
| smoke | 1 | smokable; heat smoke | fixed 300 | cook(smoke) | craft average | under/burnt/injury_burn |
| salt | 1 | saltable,edible; material salt | kg 60 | - | craft routine | partial/spoil |
| dry | 1 | dryable | kg 120 | dry | craft routine | partial/spoil |
| ferment | 1 | fermentable / container | fixed 180 | ferment | craft easy | partial/spoil |
| grind | 2 | grindable / grind | kg 2400 | - | craft routine | partial/spoil/injury_crush |
| crack | 1 | crackable / crush | kg 900 | - | - | - |
| milk | 2 | lactating beast source / container | milk 60 | - | craft easy | partial/spoil/injury_kick |
| churn | 2 | churnable / churn or container | kg 1200 | - | craft easy | partial/spoil |
| melt | 1 | meltable; heat melt/melt_soft/boil/fry | fixed 30 | melt, attend | - | - |
| chill | 1 | edible/drinkable/cooked/meltable/perishable; cold | fixed 20 | chill | - | - |
| freeze | 1 | perishable/edible/drinkable; frost | fixed 20 | chill x4 | - | - |
| thaw | 1 | edible/drinkable/perishable; heat thaw/boil/fry/roast/bake | fixed 30 | thaw | - | - |
| steep | 1 | steepable / pot or container; water; heat boil | fixed 60 | steep | - | - |
| strain | 2 | liquid,cooked / cloth, pot or container | fixed 60 | - | craft routine | partial/spill/injury_burn |
| pour | 1 | pourable,liquid / container (destination) | l 15 | - | - | - |
| cover | 1 | edible/drinkable/perishable/fermentable / lid or cloth | fixed 10 | - | - | - |
| set_table | 1 | edible/drinkable; surface | item 30 | - | - | - (society: hospitality) |
| store | 1 | edible/drinkable/perishable/dry_store/fermentable | item 20 | - | - | - |
| feed | 1 | edible/herbivore_food/carnivore_food; recipient | kg 1200 | - | - | - |
| give_drink | 1 | drinkable; recipient | l 120 | - | - | - |
| breastfeed | 1 | actor lactating; recipient infant | fixed 900 | - | - | - |
| eat | 0 | edible/herbivore_food/carnivore_food; mouth | kg 1200 | - | - | - |
| drink | 0 | drinkable or place water; mouth | l 240 | - | - | - |
| cook | 1 | abstract, resolves to boil, bake, fry, roast | fixed 60 | - | craft easy | under/burnt/injury_burn |
| taste | 0 | edible/drinkable/cookable/fermentable | fixed 10 | - | attention easy | miss x3 |
| sniff | 0 | + perishable | fixed 5 | - | attention routine | miss x3 |
| spit | 0 | actor has something in mouth | fixed 3 | - | - | - |
| vomit | 0 | - | fixed 60 | - | - | - |

Tools (tools.json): knife (edge, pace 1.0); dagger (edge 0.9); sword (edge 0.5, improvised); axe (edge+crush 0.6 impr.); spear (edge+skewer 0.4 impr.); small pot 1.5 L, cauldron 10 L, clay pot 3 L, saucepan 3 L (pot+container+lid); frying pan (pan); spit (skewer 1.0); rod (skewer 0.8 impr.); mug 0.3 L, bowl 0.6, flask 1.0, bucket 10, milk pail 10, jug 2 (container); tub 40, barrel 100 (container+lid); butter churn 10 L (container+churn); mortar (grind+crush 0.5); quern (grind 1.0); mill (grind 1.5); stone (grind+crush+edge 0.3 impr.); cloth (cloth 1.0); blanket (cloth 0.7 impr.); sack (cloth+store); bag (store); board/plank/table (surface).

Heat modes by heat-source kind (from the elements fire port): campfire/fire/hearth = boil, fry, roast, smoke, bake_embers, melt, dry, thaw; stove = boil, fry, bake, melt, dry, thaw; oven = bake, roast, dry, melt, thaw; embers = roast, bake_embers, smoke, melt, thaw; brazier = boil, fry, roast, melt, thaw; torch = melt, thaw; candle/oil_lamp = melt; lantern = none; sun (place.sun) adds dry, thaw, melt_soft. Unknown kind = "fire". Unlit source gives nothing.
Heat pace: campfire/fire/hearth/oven 1.0, stove 1.1, embers 0.7, brazier 0.8, torch 0.1, candle/oil_lamp 0.05, sun 0.2 [not verified].
Milk table (hand milking, [not verified]): cow 1.0 L/min, 6.0 L/milking, strong kick; goat 0.4/1.5; sheep 0.3/0.8; mare 0.3/1.0 strong; camel 0.6/3.0 strong; yak 0.5/2.0 strong; buffalo 0.8/4.0 strong.
skill_pace(craft level 0..100), piecewise linear through (0,0.6) (30,0.85) (60,1.0) (90,1.25) (100,1.3); clamp outside.
Breastfeed: one feed = 100 mL at 67 kcal/100 mL (WHO: mature milk ~65-70 kcal/100 mL; feed 60-120 mL).
dirty_water_risk = 50 permille. Beast-diet bridge: graze -> herbivore, seeds -> herbivore, prey -> carnivore.
Diet acceptance: herbivore {herbivore_food}; carnivore {carnivore_food}; omnivore {herbivore_food, carnivore_food, cooked}.

### 3.1.2 Spoilage, cooking, poisoning (fam_food_rules) - exact

Constants (spoil.json): q10 = 2.5 (microbial growth Q10 2-3, reference), ref_c = 20, freeze_c = -2, frozen_rate = 0.01, max_c = 50;
life_mult: sliced 0.7, cooked 1.0, salted 6, dried 20, smoked 4, fermented 3, covered 1.2, washed 1.1, melted 1.0, boiled 1.5;
levels: fresh < 0.6 <= stale < 1.0 <= spoiled < 1.6 <= rotten;
risk_permille by level: fresh 0, stale 20, spoiled 250, rotten 700 (food-poisoning epidemiology order, [not verified]); kind_risk: rot 1.0, mould 0.6, sour 0.4, none 0;
onset_min: spoiled-agent [60, 360], raw-agent [360, 4320]; severity mild cut = 70; rotten_shift = 30;
duration_min: mild 1440, severe 4320; fluid_loss_ml: mild 800, severe 3000;
taste_share 0.1; spit_cut 0.5; vomit_window_min 60; vomit_cut 0.6; salt_frac 0.03; burn_after 2.0; under_cook_risk_share 0.5;
dry_rate: base 0.01 per h, sun x3, fire x4, rh >= 85 x0.2, air <= 5 C x0.3; ferment_c: low 10, high 35, best 28; chill: cold_c 4, freeze_c -2.

~~~text
new_state(food, labels, spoil): labels + {Cooked if prop Cooked, else Raw if Cookable or RawMeat} + {Fermented if prop Fermented}; cook=dry=ferm=0
spoil_rate(T)  = T <= freeze_c ? frozen_rate : q10 ^ ((min(T, max_c) - 20) / 10)       // 20C-hour-equivalents per hour
life_h(fs)     = 0 if shelf_h == 0 or spoil_kind == None, else shelf_h * PRODUCT(life_mult[label] for label in fs.labels)
age(fs, h, T):   if life <= 0 or h <= 0 -> unchanged
                 T' = Frozen in labels ? min(T, freeze_c - 1) : T
                 spoil += h * spoil_rate(T') / life
                 if sours_into and spoil >= 1 and not Boiled:
                     fs = new_state(sours_into, keep {Covered, Stored, Chilled}) + Fermented     // spoil resets to 0
level(fs)      = first level whose cut > spoil
cook_minutes(fs, method, m, heat_kind) = None if no cook[method]
                 k = max(m, 0.05)^(2/3); if Sliced: k *= 0.5; pace = heat_pace[kind] or 1
                 = max(1, base * k / max(pace, 0.01))       // conduction: t ~ thickness^2 ~ m^(2/3)
cook_apply(fs, method, frac): total = fs.cook + frac
                 total < 1 -> add Under, cook = total, same food
                 else name = into[method] or into["cook"] or same; keep {Sliced, Salted, Covered, Washed, Peeled, Gutted, Plucked};
                      add Cooked (+Boiled if boil, +Smoked if smoke, +Burnt if total >= 2.0 and method in fry/roast/bake);
                      spoil = transformed ? spoil * 0.5 : spoil; drop Raw, Under; cook = total
dry_per_h(place, heat) = 0.01 * (sun ? 3) * (heat gives Dry ? 4) * (rh >= 85 ? 0.2) * (air_c <= 5 ? 0.3)
ferment_hours(fs, T) = None if no ferment_h or T < 10 or T > 35; else ferment_h * (1 + |28 - T| / 10)
milk_yield_l(sp, minutes, share) = min(l_per_milking, l_per_min * minutes) * share
salt_needed_kg(m) = 0.03 * m
split_mass(m, unit) = max(1, round(m / max(unit / 4, 0.01)))     // pieces after cutting (unused by outcome; keep for inventory split)
nutrition(fs, m) = { kcal: round(kcal_100g * m * 10), ml: Drinkable ? round(water_pct * m * 10) : 0 }   // water in solids not counted
ethanol_g(fs, m) = ethanol_g_per_kg * m
risk_permille(fs, share):
   raw = 0; if not Cooked: raw = raw_risk; if Under: raw *= 0.5; if Washed: raw *= 0.5; if any(Salted, Smoked, Dried, Fermented): raw *= 0.5
   sp  = risk_permille[level] * kind_risk[spoil_kind]
   p = 1 - (1 - raw/1000) * (1 - sp/1000);   if share < 1: p = 1 - (1 - p)^share
   -> round(p * 1000)
poison(risk, r_d1000, r_sev_d100, r_onset_d100, fs):
   if r_d1000 > risk -> None
   agent = level in {spoiled, rotten} ? Spoiled : Raw
   cut = 70 - (level == rotten ? 30 : 0);   severity = r_sev <= cut ? Mild : Severe
   onset = int(lo + (hi - lo) * (r_onset - 1) / 99)
   -> FoodPoison { agent, severity, onset_min, duration_min[sev], fluid_ml[sev], from_min: now, food }
diet_ok(fs, diet): human (None) -> Edible or Drinkable; unknown diet -> true; else (props + labels) intersects diet set
~~~

### 3.1.3 Resolution, binding, judgement

Frame = {class, roles: Map<Role, Ref>}. Free-text lemma lookup is dropped; the controller (or NPC planner) sends a ClassId. Refs resolve only into the actor's PERCEIVED things/beings (perception filter: keep it - a role can only bind something the actor perceives; where in {hand, near, far}).

resolve: for each candidate class c, try the sequence [c] ++ class.resolve ++ ALT[c] (ALT: fry -> roast, bake -> roast, knead -> mix, boil -> none), skipping already-tried classes. For each: bind roles; delegate -> accept; abstract (has resolve list) -> skip; judge; first OK wins; else return the first failure.

bind (fill unset roles; deterministic order: in-hand before near, then by ref id):
- patient: first reachable (where in {hand, near}) thing whose props+labels intersect need.prop. drink with no candidate and place.water -> source = Place.
- instrument (or destination when its role kind is tool): reachable thing != patient whose caps intersect need.tool; pick min of (improvised ? 1 : 0, in_hand ? 0 : 1).
- material: first reachable thing whose props intersect need.material; fry additionally auto-binds the first reachable Fat (optional).
- milk: source = first beast with species in the milk table; breastfeed: recipient = first infant being.

judge (the first failing rule returns RefuseReason; tried = the attempt happened and visibly failed):
1. Body: actor dead -> species_cannot; asleep -> asleep; need.hands > 0 and actor.hands == 0 and class not in NOHANDS_OK -> no_hands (NOHANDS_OK = eat, drink, sniff, taste, spit, vomit, feed, breastfeed, give_drink); handless eat/drink/taste without mouth -> species_cannot; hands_free + (hands that hold bound refs, [NEW] s11 8.4: 2 for a two-handed thing) < min(need.hands, hands) -> hands_busy; need.lactating and not lactating -> not_lactating.
2. spit needs mouth_has else nothing_to_spit; vomit always ok.
3. Patient: drink-from-place ok; unknown ref -> unknown_thing; none -> no_patient; not reachable -> out_of_reach; not a food -> not_food; prop mismatch -> not_<prop> (edible -> not_edible, drinkable -> not_drinkable, liquid/pourable -> not_liquid, boilable -> not_cookable, raw_meat -> not_washable, herbivore_food/carnivore_food -> not_edible, otherwise not_<first prop> e.g. not_sliceable); human eat/taste needs Edible; beast eat needs diet_ok else wrong_diet.
4. Tool: caps(bound reachable instrument) + {Surface if place.surface} must intersect need.tool else no_<cap> (edge, pot, pan, container, grind, crush, churn, lid, cloth, surface). Missing material -> no_salt. Ferment of a food with ferment_needs = salt requires reachable salt (no_salt).
5. Living roles: milk source must be a beast (no_beast), alive (dead), lactating and species in table (no_milk, tried). Recipient: exists (no_recipient), alive (dead), conscious (cannot_swallow, tried), infant if needed (not_infant), feed diet_ok (wrong_diet, tried).
6. Place: water = place.water or a reachable water thing != patient (boiling a Liquid needs no extra water) -> no_water; surface (place or reachable surface tool) -> no_surface; cold = place.cold or air_c <= 4 -> no_cold; frost = place.frost or air_c <= -2 -> no_frost; heat: no modes -> no_heat, mode mismatch -> heat_wrong; passive-cook with cook_minutes None -> not_cookable; ferment_hours None -> not_fermentable (tried).

qualify (society never forbids; it labels the act for the law subsystem): consuming classes (eat, drink, taste, feed, give_drink, cut, boil, fry, roast, bake, smoke, salt, grind, butcher, mix, knead, ferment, churn, gut, pluck, peel, crack) on a patient/material owned by someone else -> {law: Property, act: Consume, owner, thing}; other classes -> act: Use; milking someone's beast -> act: TakeProduce; feed/give_drink to a person with consent == false -> {law: Person, act: ForceFeed, victim}; set_table with recipient -> {law: Custom, act: Hospitality, guest}.

check_spec (only if class.skill): steps = +1 improvised instrument; +1 craft when lux < 1; +1 craft with cold_hands; +1 cut a Frozen patient; milk: +2 untamed source, -1 tied; fry without fat +1. difficulty = DIFF[clamp(index + steps, 0, 5)] with DIFF = [routine, easy, average, hard, very_hard, extreme]. Returns CheckSpec{skill, difficulty, modifier 0, advantage 0, disadvantage 0}.

delegate (legacy bridge; Rust: drop and let the inventory/needs system handle abstract ration counters): eat/cook with no patient, counter items named portion/water/groceries -> household verb; drink of a non-food named thing -> world link verb.

### 3.1.4 Cost

mass(thing) = mass_kg or unit_kg * count.
eat_mass(frame, thing): amount All -> mass; fraction f -> mass*f; none -> (mass <= 1.5*unit ? mass : unit). Amount enum (was Russian words): All = 1.0, Half = 0.5, Piece = 0.25, Morsel = 0.1, Little = 0.1, Sip = 0.05, Bit = 0.05.
units: Kg -> eat/feed: eat_mass (0.3 if no thing); else max(mass, 0.05). Item -> max(1, count). L -> no thing 0.25; drink/give_drink min(mass, 0.5); else mass. Milk -> l_per_milking / l_per_min (default 1/1). Fixed -> 1.
pace = actor.pace * instrument.pace * (skill == craft ? skill_pace(craft level) : 1), floor 0.05.
active_s = work.s * units / pace   (Milk: 60 * units / pace).
passive_s, with k = max(mass, 0.05)^(2/3), hp = heat_pace(kind) or 1:
 cook 60 * cook_minutes * max(0, 1 - fs.cook); dry 3600 * (1 - fs.dry) / max(dry_per_h, 1e-6); ferment 3600 * ferment_hours * (1 - fs.ferm); melt 300*k/max(hp,0.05); chill 3600*k (freeze 14400*k); thaw: Frozen ? 3600*k/max(hp,0.2) : 600*k/max(hp,0.2); steep 600.
process = (step_s given) and active + passive > step_s. Times rounded to 0.1 s. MET key = class.met.

### 3.1.5 Outcome (degree -> effects)

Kind = full if degree is None or >= 1, else class.fail[degree] or partial; classes without skill are always full.
Always: Time(actor, active_s). Injury kinds add Wound{kind cut|burn|crush (hand) or blunt (kick, leg), depth shallow, cause class}.
Traces emitted unless kind == partial (cut and butcher always leave theirs). If passive_s > 0 and deferred effects exist -> one Process{left_s, attend, target, then: deferred} effect.
Result handlers:
- label (slice/peel/gut/pluck/wash/cover/melt-like labels): add label; partial -> nothing; spoil -> spoil += 0.5; gut -> mass * 0.85; peel (non-guttable) -> mass * 0.9.
- butcher: share full 1 / partial 0.5 / other 0.8; Made(into.butcher, mass * yield.butcher * share, inherits spoil); source consumed (partial leaves 50% mass).
- mix: into.mix (flour -> dough): water = m * needs_water.mix (default 0.6); Made mass m + water; knead+full -> Kneaded; spoil -> spoil 0.5; consume patient and the water from the first reachable water thing. No into: Kneaded if kneadable. knead on mixable-not-kneadable = mix.
- cook (boil/fry/roast/bake/smoke): frac full 1.0, under 0.6, partial 0.6, burnt 2.0 -> cook_apply (boil+burnt also adds Burnt). If transformed: mass * (1 + needs_water.boil) for boil, * 0.85 bake; Made new; consume input; consume boil water (input mass * needs_water.boil). Not transformed: state update; mass * 0.75 for fry/roast/bake, * 0.6 smoke. Fry with fat consumes 0.02 kg fat. All deferred to process end.
- salt: consume 0.03 * mass of salt (counter: -1); partial -> no label; else Salted.
- dry: partial -> dry = 0.5 (deferred); else Dried, dry = 1 (spoil -> +0.6 spoil), mass * (1 - 0.8 * water_pct/100), deferred.
- ferment: immediately Fermenting; partial stop; spoil -> spoil = max(1.6, spoil); into -> Made(into, mass * (1 + needs_water.ferment), Fermented) in container, consume input and salt if ferment_needs; else Fermented, ferm = 1.
- grind (rate 0.95) / churn (rate yield.churn): share full 1, partial 0.5, spoil 0.7, injury 0.5; Made(into, mass * share * rate); leftover mass * (1 - share). No into -> Peeled.
- crack: Peeled, mass * 0.45.
- milk: share full 1, partial 0.5, spoil 0.3, injury_kick 0.2; litres = min(milk_yield_l(sp, l_per_milking/l_per_min, share), container vessel_l); Made(milk) in container (spoil 0.5 if spoil); source state milked = now.
- melt/chill/freeze: deferred add Melted/Chilled/Frozen; thaw: drop Frozen, Chilled.
- steep: Made(decoction {Boiled, Cooked}, vessel_l default 0.5) in container; consume herb and that much water.
- strain: spill -> lose 50% mass. pour: move min(mass, dest.vessel_l) to dest (Made in dest + consume).
- set_table: move item to place. store: Stored (+Chilled if place.cold; +Covered if destination has Lid).
- eat: m = eat_mass; ingest; consume; Burnt -> mood -5.
- drink from place: 0.25 L water; risk >= 50 permille if place water not clean; salt-water place converts need.ml into need.sea_ml (same volume). From thing: min(mass, 0.25) or amount share.
- feed/give_drink: recipient ingests (feed eat_mass, give_drink min(mass, 0.25)); dice key suffixed with eater id.
- breastfeed: kcal = round(100 * 67 / 100) = 67; infant +67 kcal, +100 ml; mother -67 kcal, -100 ml.
- taste: m = min(mass, unit * 0.1); ingest with risk share 0.1; actor.mouth_has = {food, ref}; non-full -> miss. Perceived taste tag = level, or if fresh, first of Burnt / Raw / Fermented (sour) / Salted (salty).
- sniff: perceived smell tag = level (on full only).
- spit: clear mouth_has; FoodPoisonCut{share 0.5, window mouth}.
- vomit: mood -10; if poisoned and now - from_min <= 60: d100 <= 60 cures poison; also -last kcal.
ingest(eater, fs, m): effects need.kcal, need.ml, intox.ethanol_g; risk = risk_permille(fs, share); rolls key+":ill" d1000, ":sev" d100, ":onset" d100. With no dice source, roll = sides, i.e. never poisons (deterministic default).
interrupt(done_share in 0..1): cook -> cook_apply(fs, method, share); dry -> dry += share; ferment -> Fermenting, ferm += share.

offer (action menu - a real mechanic, keep as engine API): iterate classes sorted; skip spit, cook, and vomit (vomit offered only if poisoned); candidates = reachable things (patient classes) or beings (milk source / recipient); keep rows where judge ok, not delegated, and resolved class == class; rank: eat with hunger h -> 10 - min(h, 9); drink/give_drink with thirst t -> 10 - min(t, 9); boil/fry/roast/bake with heat present -> 30; sniff/taste/pour/cover/chill/store/thaw -> 70; else 50. Sort by (rank, class, target). Rust returns ActionOption{class, bindings, rank} (no words).

### 3.1.6 Data validation rules (port as a unit test)
Every food has g/gen/acc (drop), kcal_100g, water_pct, unit_kg, props, shelf_h, spoil_kind, raw_risk; every into/sours_into target exists; spoil_kind in kind_risk. Every class has lemmas(drop), roles, need, steps, work, skill, difficulty, met, sign, traces, result, fail; steps use closed primitive and role sets; work.unit in units and s > 0; passive in PASSIVE; skill and difficulty both set or both null; traces exist; fail keys in {-1, -2, -3}; resolve targets exist; trace sense in {sight, smell, sound}.


## 3.2 Family BODY_CARE (own body, care of others, home upkeep, treatment, beast self-care)

Source: sim/acts/fam_body_care.py (single module); data sim/acts/data/body_care/classes_{self,care,home,treat,beast}.json (128 classes), traces.json (43 traces), lexicon.json (drop), feel.json (drop). Embed.
Taxonomy: ATUS (American Time Use Survey, BLS) activity codes 01 personal care, 0201 housework, 03 caring for household members, 04 caring for non-household members (same class; household vs non-household is a relation of actor and patient, not a separate class). Each record carries its 6-digit ATUS code; keep it as a field (useful for time-use statistics of NPCs).

Unlike food, body_care is fully DATA-DRIVEN with SYMBOLIC effect magnitudes: the family itself never computes numbers; the receiving subsystem (body, space, items) turns "restore / improve / set:x" into numbers.

### 3.2.1 Data model

~~~rust
enum PatientKind { Self_, Other, SelfOrOther, Thing, Place, ThingOrPlace, Wound }
enum SpeciesCap { Any, Hands, Mouth, Tongue, Fur, Speech, Lactation, PawsOrMouth /* any of hands, paws, mouth */ }
const HUMAN_CAPS: [SpeciesCap] = [Any, Hands, Mouth, Speech, Lactation];   // used when actor caps unknown (human)
enum Grade { Full, Part, Fail, Spoil, Harm }
struct BodyCareClass {
  id: ClassId,                    // "body_care.<name>"
  atus: AtusCode,                 // e.g. 010201
  group: Group,                   // sleep, hygiene, hair, toilet, dress, child, care, home, laundry, treat, beast, intimacy...
  patient: PatientKind,           // default Self_
  species: SpeciesCap,            // default Hands
  needs: Vec<PreconditionKey>,    // default [awake, conscious]; refuse only on explicit false
  instrument: Vec<ThingProp>,     // any-of required ("blade", "scissors", "comb"...)
  instrument_opt: Vec<ThingProp>, // helps; absent -> condition no_tool
  material: Vec<ThingProp>, material_opt: Vec<ThingProp>,   // absent opt -> condition no_material
  place: Vec<PlaceCap>,           // any-of required (water_body, bathhouse, mud, dust, snow, sand, ...)
  place_opt: Vec<PlaceCap>,
  plan: Vec<(Primitive, Vec<Role>)>,
  work_min: (f32 typ, f32 lo, f32 hi),   // minutes at tempo 1; invariant lo <= typ <= hi
  met: MetKey,                    // default "hand work"
  skill: Option<Skill>,           // athletics, attention, composure, craft, insight, persuasion, stealth, surgery
  diff: Difficulty,               // default easy
  harder: Vec<ConditionKey>, easier: Vec<ConditionKey>,
  faster: Vec<Helper>,            // "instrument" | "material" | "place:<cap>"
  scale: Option<ScaleBy>,         // patient_count | place_area | place_clutter -> multiplies by facts.amount
  fx: Map<Grade, Vec<EffectTemplate>>,   // (who_role, what, key, SymbolicDelta)
  uses: Map<Role, u32>,           // consumed on full/part/spoil
  made: Option<ThingKind>,        // bed, lair, remedy...
  reveal: Option<KnowledgeKey>,
  sign: Map<Sense /*see|hear|smell*/, SignTag>,
  traces: Vec<TraceKey>, society: Vec<SocietyKey>, cues: Vec<CueKey>,
  delegate: Option<Delegate>,     // legacy bridge; drop in Rust (see 3.2.4)
  process: Option<Tail { prim: Primitive, work_min: (typ, lo, hi), faster: Vec<Helper> }>,  // unattended tail (drying)
  process_always: bool,
}
struct EffectTemplate { who: RoleOrLiteral, what: What /*need|mood|state|wound|made*/, key: String, delta: SymbolicDelta }
enum SymbolicDelta {
  Restore, Improve, ImproveSmall, Worsen, Clear, Set(Value), Add(RoleRef), AddLoose(RoleRef), Swap(RoleRef),
  Portion(RoleRef), Half(RoleRef), FeedInfant, MinusLactation, Risk, Chance, Soon, Calm, Spike, SpikeThenEase,
  Plus /* "+" */, ConditionalIfWelcome(Box<SymbolicDelta>), WorsenIf(Condition), From(RoleRef),
  WoundTag(String) /* cut_small, burn_small, prick, bandaged, tourniquet, clean, clean_partly, dirtied, foreign_out,
                      foreign_broken, widened, closed, closed_partly, torn_more, splinted, splinted_loose, displaced,
                      reduced, fracture, salved, seared_closed, burn, rib_crack, tear, hemorrhage, bleeding */,
  Other(String) /* drying, spill, rouse, born, born_weak, continues, cut_tied, stimulate, weak, cool_if_mud */ }
struct BodyCareTrace { sense: See|Smell|Touch, fade: Settle|Persist|Rot|Evaporate|Sweep|Wind|Dry|Erode, life: Minutes|Hours|Days|Weeks|Season }
struct BodyCareFacts {            // everything optional; ABSENT = unknown and never forbids
  caps: Option<Set<SpeciesCap>>,  // None = human
  flags: Map<PreconditionKey, bool>,
  hands_free: Option<u8>,
  visible: Option<Set<EntityId>>, // perception filter
  have: Option<Set<ThingProp>>,   // props of reachable things/substances
  place: Option<Set<PlaceCap>>,
  conditions: Set<ConditionKey>,
  tempo: f32 /* >0, default 1 */, amount: f32 /* default 1 */, step_min: Option<f32>,
}
~~~

Precondition keys (needs): body layer alive, awake, conscious, hands1, hands2, not_in_water, can_lift, lactating, in_labor, actor_adult, literate, is_dressed, is_shod, is_wet, has_beard, long_hair, need_bladder, need_bowel, nausea; patient layer any key starting "patient_" plus foreign_body, dislocation, envenomed, newborn_cord (patient_adult, patient_alive, patient_asleep, patient_can_swallow, patient_can_walk, patient_child, patient_conscious, patient_consent, patient_consent_or_helpless, patient_dirty_vessel, patient_down, patient_dressed, patient_has_wound, patient_in_labor, patient_infant, patient_lying, patient_near, patient_reach, patient_small, patient_still, patient_textile, patient_torn, patient_unconscious, patient_unconscious_or_not_breathing, patient_wet); place layer openable_near, bed_here, text_here, light.
Condition keys (harder/easier): actor_hurt, alone, barbed, big_tear, blunt_tool, cold, cold_hands, cold_water, current, dark, deep_foreign, dirty_blade, dirty_hands, dirty_wound, distracted, first_birth, injured_arm, long_down, malposition, material:boiled_water, material:spirit, midwife_present, no_heat, no_material, no_mirror, no_tie, no_tool, noise, old_dislocation, patient_cold, patient_dressed, patient_heavy, patient_hostile, patient_hungry, patient_hurt, patient_infant, patient_limp, patient_lying, patient_moves, patient_not_sleepy, patient_pain, patient_resists, patient_tense, patient_unconscious, rough_ground, self_target, tool_too_hot, unknown_herb, unwell, water_too_cold, water_too_hot, wet_garment.
Society keys: touch_unasked (18 classes), public_nudity (8), public_nudity_soft, public_indecency (2), public_affection, intimacy_status, dump_in_common, medical_harm (5), touch_unasked_exempt (CPR).
Cue keys (for the action menu): barefoot, bleeding_here, burned_here, child_alone, cold, dirty_dishes, dirty_laundry, fracture_here, hands_dirty, infant_crying, infant_hungry, infant_soiled, itchy, near_water, need_bladder, need_bowel, other_asleep, other_cold, other_distressed, other_down, other_drowned, other_fever, other_helpless, other_hungry, other_in_labor, other_limping, other_pain, other_sick, other_sleepy, other_thirsty, other_unconscious, other_wounded, place_dirty, place_stuffy, sleepy, sleepy_no_bed, torn_garment, undressed, waste_full, wet, wounded_here.

Class inventory (id: atus, patient, species, work_min typ/lo/hi, skill diff, key fx) - full records in the JSON files:
- self (37): sleep 010101 any 480/30/1440 (need.sleep restore) [delegate]; nap 30/10/90 (sleep improve); rest 60/10/480 (mood.p improve); lie_down / sit_down / get_up (posture set lie/sit/stand, 0.01-0.3 min); lie_awake 30/5/240 (mood.a worsen); wake_other other any 0.2/0.05/2 (asleep false; part drowsy; society touch_unasked); cover_sleeper other 0.5 (warm improve); wash_self 20/10/60 (clean restore, mood.p improve; part clean improve; public_nudity); wash_face 2/1/10; wash_hands 1/0.5/5; bathe_open any 15/5/60 athletics routine (harder cold_water, current; clean improve, wet soaked; harm chill worsen); steam_bath 60/20/180 composure routine (harder unwell; harm overheat); brush_teeth 3; shave 10/3/30 craft routine (harder dark, no_material, cold_hands, blunt_tool, no_mirror; part patchy; harm wound face cut_small); shave_other 15 craft easy; cut_nails 5 craft routine; comb_hair 3 (harder no_tool); braid_hair 8 craft routine; groom_other_hair 8 craft routine; cut_hair self_or_other 20/5/60 craft easy (harder self_target, dark, blunt_tool, patient_moves; part cut_uneven; spoil hacked; harm scalp cut_small); wash_hair 10; paint_face 10 craft easy (spoil smeared); perfume 0.5; urinate any 1 (bladder clear; public_indecency); defecate 5 (bowel clear); vomit 1 (stomach clear, nausea improve); dress 3 (add:material; part add_loose); undress 2 (dressed clear); change_clothes 5 (swap:material, wet improve); put_on_shoes 1; take_off_shoes 0.5; fasten 0.3; wring_clothes 3; dry_self any 20/5/120 (faster place:fire, place:sun, material); warm_up any 15/5/60 (faster place:fire, material).
- care (35): feed_other 15/3/40 persuasion routine (harder patient_resists, patient_infant; uses material 1; kcal portion:material; part half; spoil choke risk); give_drink 2 (ml portion); breastfeed lactation 15 (infant kcal/ml feed_infant, mother -lactation); swaddle 3 craft routine; change_infant 5; bathe_other 15 craft routine (harder water_too_hot/cold, patient_moves, patient_heavy); dress_other 5; undress_other 3; rock_child 15 composure routine (asleep true + calm; part calm); put_to_bed 10 persuasion easy; carry_child [delegate]; soothe any 5 persuasion easy; play_with 20; teach_child speech [delegate]; read_aloud speech 20; watch_over 30/5/480 attention routine; lead_by_hand 5; help_walk 5 athletics easy (harm fall risk); help_up 0.3 athletics routine (part sit); turn_patient 1 athletics easy (bedsore improve); lift_patient 1 athletics average (harm fall + back_strain risk); sit_with 60/10/720; examine 5 surgery easy (know.patient_body full; part rough); feel_fever 0.2 attention routine; check_breath [delegate]; touch_other [delegate]; press_wound [delegate]; cool_patient 2 (fever, swelling improve); warm_patient 15; massage 10 craft routine (pain improve; harm frostbite worsen); embrace / kiss (mouth) / caress / hold_hand (mood improve_if_welcome); intimacy 20/5/120 (bond.intimate add both, conception chance; consent is a physical precondition patient_consent).
- home (24): sweep, wash_floor, dust, scrub (craft routine; spoil scratched), wash_dishes (spoil broken), tidy, put_away, take_out_waste (spoil waste spill; dump_in_common), ventilate (air fresh, warm worsen), beat_rugs, launder 40/10/240 craft routine (harder cold_water, no_material; spoil torn worsen; hands_cold worsen if cold_water), rinse, wring, hang_to_dry (tail dry 240/30/1440 faster sun/wind/fire), iron craft easy (spoil scorched; harm hand burn_small), mend craft easy (harm finger prick), darn craft average, patch craft easy, fold_clothes, make_bed (made bed), make_up_bed, change_bedding, air_bedding (tail dry 120/30/480), delouse self_or_other attention easy.
- treat (21): bandage, tourniquet, take_medicine [delegates]; give_medicine persuasion routine; clean_wound surgery routine (harder dark, dirty_hands, patient_moves; easier material:spirit, material:boiled_water; pain spike; harm dirtied); remove_foreign surgery average; stitch_wound 15/5/60 surgery hard; splint surgery average; sling surgery routine; reduce_dislocation surgery hard (harm -> fracture); apply_salve; poultice craft easy; brew_remedy craft easy (made remedy; spoil remedy_bad); cauterize surgery hard; suck_venom mouth surgery average; induce_vomit; revive (CPR) 5/1/30 surgery hard (harder patient_cold, long_down; harm rib_crack; touch_unasked_exempt); rouse; give_birth self 360/30/1440 composure average (harder alone, first_birth, cold, malposition; easier midwife_present; process_always; full infant born; part born + tear; fail labor continues; harm hemorrhage + born_weak); deliver_baby surgery average; cut_cord surgery easy (harder dirty_blade).
- beast (11): lick_self (tongue), lick_wound (tongue, wound clean_partly), lick_young, allogroom (paws_or_mouth; bond.groomed_by add:actor), shake_off (fur), wallow (place mud/dust/snow/sand), make_lair (made lair), nurse_young (lactation), carry_young_mouth (mouth), huddle, scratch.

Constants: FASTER = 1.5 (each matching helper divides time by 1.5) [author's own estimate].

### 3.2.2 Algorithms

~~~text
species_ok(cls, caps): have = caps None ? HUMAN_CAPS : caps + {any}
     PawsOrMouth -> any of {hands, paws, mouth} in have; else need in have
bind(cls, frame): patient defaults to actor for Self_/SelfOrOther/Wound; to place for Place/ThingOrPlace
flag(facts, key): hands1/hands2 with hands_free known -> hands_free >= 1/2; else facts.flags[key] (tri-state)
judge(cls, frame, facts) -> Option<Reason>   (first hit wins; physical impossibility only, society never forbids)
  1 unknown class -> unknown
  2 !species_ok -> species
  3 for key in [alive] ++ BODY_KEYS: if (key == alive or key in needs) and flag == false -> key
  4 patient kind: Self_ and patient not in {None, actor} -> patient_self_only;
                  Other and patient == actor -> patient_other_only;
                  Other/Thing/ThingOrPlace and patient None -> no_patient
  5 visible known and patient/instrument/material (not actor) not in visible -> patient_unseen
  6 patient-layer needs false -> key
  7 instrument any-of missing from have (have known) -> no_instrument; material -> no_material;
    place any-of missing from facts.place (known) -> no_place
  8 place-layer needs false -> key; 9 any remaining need false -> key
  None => allowed
shift(cls, facts, frame): cond = facts.conditions
     + no_tool if instrument_opt non-empty, have known, none present
     + no_material likewise for material_opt
     + "material:X" for each easier entry whose X in have
     + self_target if patient == actor
  steps = count(harder in cond) - count(easier in cond)
check_spec = skill None ? None : CheckSpec{skill, DIFF[clamp(index(diff)+steps)]}
helpers(rec, facts): +1 per faster entry: "instrument" if (instrument_opt+instrument) intersects have;
     "material" if (material_opt+material) intersects have; "place:X" if X in facts.place
cost: amount = scale ? facts.amount : 1;   minutes = typ * amount / tempo / 1.5^helpers
      minutes = clamp(minutes, lo, hi * max(1, amount));  tempo <= 0 is an error
      process = process_always or (step_min known and minutes > step_min)
      tail (if process field) = clamp(t_typ / 1.5^helpers(tail.faster), t_lo, t_hi), prim
grade_of(cls, degree): None -> Full; degree in {3, 2} -> Full; 1 -> Part; -1, -2, -4 -> Fail;
      -3 -> Harm if fx has harm, else Spoil if fx has spoil, else Fail
effects(cls, grade): rows of fx[grade]; if grade == Part and no part rows -> use full rows;
      "who" role names substituted with bound ids; delta "head:role" -> "head:<entity id>" when role bound
traces: none on Fail; else one per class trace {kind, place, by: actor, sense, fade, life}
signs: per sense in order see, hear, smell -> {sense, tag, actor, patient}
qualify(grade): for key in society:
      public_* -> fires iff flags.public == true; touch_unasked -> patient != actor and flags.patient_consent == false;
      medical_harm -> grade == Harm; dump_in_common -> flags.common_place == true; touch_unasked_exempt -> never;
      other keys -> always.   Emits {key, actor, patient (only if other)}
resolve(cls, frame, facts, degree):
   reason -> {done: false, reason, minutes: (reason in NO_ATTEMPT ? 0 : work_min.lo), signs: (minutes>0 ? signs : [])}
      NO_ATTEMPT = unknown, species, patient_unseen, patient_self_only, patient_other_only, no_patient, awake, conscious, alive
      (a refused-but-attempted act still costs lo minutes and is witnessed)
   skill class and degree None -> error (caller must roll check_spec)
   used = grade in {Full, Part, Spoil}
   -> {done: grade in {Full, Part}, grade, plan, minutes, met, process, tail (if used), effects, traces, signs,
       qualify, uses {entity: n} (if used), made/reveal (if Full/Part)}
plan: steps with share = 1/len(plan) of total work each
offer_rows(cues, caps, own=true): classes (non-delegate if own) with species_ok and |cues ∩ class.cues| > 0,
      sorted by (-hits, id)
~~~
Note: Harm grade has done = false (the act went wrong and hurt someone); Spoil has done = false but consumes materials.


## 3.3 Family CRAFT (cut, saw, plane, drill, forge, cast, mould, fire clay, spin, weave, sew, plait, knot, tan, dye, glue, build, repair, sharpen, polish, bend, knap, felt, dismantle)

Source: sim/acts/fam_craft.py, fam_craft_data.py, fam_craft_judge.py, fam_craft_out.py, fam_craft_proc.py (fam_craft_parse.py = Russian text parser: DROPPED). Data sim/acts/data/craft/: actions.json (24 classes + tempo), materials.json (38 materials), things.json (160 thing rows, caps list, heat table, part_word), recipes.json (~50 products), feel.json (drop). Embed all. Material keys MUST also exist in the shared material table (sim/space/data/materials.json) - cross-check in a test (craft only stores craft props/hardness/temperatures, physics lives in the shared table).

Design principle: no product or item exists in code, only in data; materials and tools are described by PROPERTIES and CAPABILITIES with quality factors. Low skill, poor tool, dark, cold NEVER forbid: they raise difficulty and duration. Only physical impossibility refuses.

### 3.3.1 Data model

~~~rust
enum EffectKind { Split, Mark, Make, Transform, Join, Repair, Dismantle }
enum Phase { Before, During, After }
enum Organ { Hands, Beak, Teeth }
enum Cap { Edge, Point, Saw, Plane, Hew, Chop, Chisel, Drill, Awl, Hammer, Anvil, Tongs, Crucible, Mold, Needle,
           Spindle, Loom, Whet, Abrasive, Scrape, Brush, Vessel, VesselHeat, Bellows, Spade, WareRaw }
struct Material { key: MatId, group: MatGroup /*wood plant metal earth stone bone fiber thread cloth hide rope wax glue dye mineral liquid*/,
                  hard: u8 /*0..3*/, props: Set<CraftProp>, forge_c: Option<f32>, melt_c: Option<f32>, fire_c: Option<f32>,
                  glue_c: Option<f32>, needs_water: bool }
struct ThingRow { mat: MatId, form: Form /*blade tool pole stick board rope garment sheet container liquid lump block log piece substance fastener ware_raw*/,
                  caps: Map<Cap, f32 /*quality 0..1.2; 1 = proper tool*/>, parts: Map<MatId, f32 /*kg*/> }
struct ToolSpec { need: Cap, alt: Map<Cap, f32 /*substitute multiplier*/>, none: Option<f32> /*quality with no tool; None = impossible*/ }
struct CraftClass {
  key: ClassId, patient: PatientSpec { props_any, form_any, caps_any, state_any, parts: bool },
  tool: Option<ToolSpec> | ByGroup, tools_more: Vec<{cap: Cap, none: Option<f32>}>,
  needs: { thread: bool, substance_any: Vec<CraftProp>, substance_optional: bool, second: bool },
  body: { hands: u8, fine: bool, manip: Vec<Organ>, body_caps: Map<Organ, Map<Cap, f32> + max_hard> },
  place: { surface: bool, ground: bool, water: None|Need|Material|Opt, vessel: bool, heat: None|Forge|Melt|Fire|Glue|OptBend },
  work: { scale: Fixed|Area|Mass|ByGroup, ref_kg: f32, s: f32, passive_s: f32 },
  passive_by: Map<CraftProp, f32 /*s*/>,   // tan: depends on substance
  met: MetKey, difficulty: Difficulty, effect: EffectKind, mark: Option<Mark>, waste: f32,
  plan: Vec<(Primitive, Role, Phase)>, trace: Option<TraceKind>, sense: { sight, sound, smell: Tag?, loud: u8 /*0..3*/ },
  injury: Option<Cut|Puncture|Burn|Bruise>, by_group: Map<MatGroup, GroupSpec>,
}
struct Recipe { product: ProductId, cls: ClassId, inputs: Vec<{mat_any: Vec<MatId>, kg: f32, form_any: Vec<Form>}>,
                from: Option<ProductOrMat>, yield_: f32,          // transform recipes
                mass_kg: f32, kind: ItemKind, size: Size, work_s: Option<f32>, fine: bool, mat_from_input: bool,
                at: Hand|Place, room_m2: Option<f32>, tool_none_ok: bool, lift: bool, spec: Option<CatalogSpec> }
struct CraftThingFact { id, mat, group, form, props, caps, mass_kg, state: Whole|Broken|Wet.., marks: Vec<Mark>,
                        owner, held: bool, in_hand: bool, grips: u8, kind, size, parts }
struct CraftActor { id, able: bool, awake: bool, manip: Vec<Organ>, hands_total: u8, fine: f32 /*0..1 hand fitness*/,
                    fine_ok: bool /*species can do fine work*/, lift_kg: f32, in_water: bool, exhausted: u8 /*0..4*/, skill: f32 /*0..100*/ }
struct CraftPlace { heat_c: Option<f32>, water: bool, surface: Option<bool>, ground: Option<bool>, lux: Option<f32>, room_m2: Option<f32>, bellows: bool }
~~~

Constants (actions.json tempo): skill_ref 50, skill_floor 0.35, skill_cap 1.6, fine_floor 0.1, dark_lux 10, dim_lux 50, tired_level 3, max_hard_alt 1, part_min_kg 0.01. fam_craft_out: SPOIL_SHARE 0.5 [estimate]. fam_craft_proc: PARTIAL_EXTRA 0.25 [estimate].
Heat sources max temperature (things.json heat_c, deg C) [estimate: open fire ~600-900, forge with bellows ~1200-1300, kiln ~900-1100, domestic stove ~600-800]: campfire 800, hearth 800, stove 700, oven 700, kitchen 700, fireplace 800, forge 1300, kiln 1050, furnace 1250, torch 600, candle 300, oil_lamp 300, lantern 300, room 800, grass 500. bellows_heat_c = 1250 (bellows lift any fire to at least 1250). Place-kind to heat: smithy -> forge, pottery -> kiln, foundry -> furnace, bakery -> oven, kitchen -> kitchen. lift_per_grip = 1.0.
Materials (hard; key temps): wood 1; bark/withy/bast/reed/grass 0; iron 3 (forge 900, melt 1538); copper 2 (forge 0 = cold-forgeable, melt 1085); bronze 2 (forge 600, melt 950); tin 0 (melt 232); lead 0 (melt 327); clay 0 (fire 600, needs_water); ceramic 2 (brittle); stone 3 (abrasive, anvil); flint 3 (knappable); bone 2; horn 2; wool/flax/hemp/cotton/sinew/thread 0; cloth/felt/paper 0; hide 1 (tannable); leather 1; rope 0; wax 0 (melt 62); resin (glue 80); glue (glue 60); dye; salt (tannin_aid); ash (tannin_aid, lye); soap (lye); water.
Class table (scale, ref_kg, s, passive; difficulty; effect; tool need [alt multipliers] none; body):
cut area 1/40 easy split; edge [chop .5, saw .4, chisel .6] none -; hands|teeth (teeth edge .3, max_hard 1), fine, waste 0.02 (split default).
saw area 10/180 easy split; saw [edge .15]; surface. plane area 10/600 average mark planed waste .08; plane [hew .5, edge .3, chisel .4, scrape .2]. drill fixed 90 average mark holed waste .01; drill [awl .4, point .2, chisel .3]; fine.
forge mass 1/1800 hard make waste .1; hammer; + anvil (required), tongs (none .6); heat forge. cast mass 1/2400 passive 1800 hard make; crucible [vessel_heat .6]; + mold (required), tongs (none .5); heat melt.
mould mass 1/1200 average make; no tool; water material; hands|beak fine. fire_clay fixed 1800 passive 21600 average transform; patient fireable form ware_raw; heat fire.
spin mass 0.1/20000 average make; spindle none .2; fine. weave mass 1/90000 average make; loom none .1. sew fixed 600 average join; needle [awl .3]; needs thread. plait mass 1/10800 average make; hands|beak fine. knot fixed 10 routine join mark knotted; allowed in water.
tan area 5/7200 transform; scrape [edge .5]; substance tannin|tannin_aid|lye; water need; vessel; passive_by tannin 1 728 000 s (20 d), tannin_aid 604 800 (7 d), lye 259 200 (3 d) (minimum of matching). dye area 1/1200 passive 3600 easy mark dyed; brush [vessel .8] none .4; substance dye; water opt. glue fixed 180 passive 3600 easy join mark glued; brush [edge .6, scrape .6] none .5; substance glue; second required; heat glue.
build mass 10/2400 average make; hammer [chop .8, edge .5] none .4; surface+ground; hands|beak|teeth (teeth chop .3); lift. repair by material group (below) average repair; patient state broken. sharpen fixed 300 easy mark sharp; patient caps_any edge/point/chop/chisel/hew/saw/plane; whet [abrasive .6]; water opt. polish area 1/1200 easy mark polished waste .02; abrasive [whet .8, scrape .4]. bend area 1/120 easy mark bent; heat opt_bend; water opt; hands|beak. knap mass 0.5/1800 hard make waste .4; hammer. felt mass 1/10800 easy make waste .1; lye optional; water need. dismantle mass 5/600 easy dismantle; hammer [edge .7, chisel .8, chop .6] none .3; patient has parts; hands|beak|teeth.
Repair by group: cloth needle[awl .3] thread area 1/900; hide awl[needle .5] thread area 1/1200; wood hammer[edge .5, chisel .6] substance glue|fastener|rope area 2/1800; metal hammer + anvil + tongs(.6) heat forge mass 1/3600; earth glue fixed 1200; rope fixed 300; thread fixed 120; plant area 1/900; fiber fixed 300; bone glue|rope fixed 900; stone glue fixed 5/1800; paper glue fixed 300.
Recipes: see recipes.json (examples: nail forge iron 0.025 kg -> 0.02 kg, 300 s; knife forge iron 0.2 + wood/bone/horn 0.05 -> 0.15 kg, 7200 s, fine; ingot cast any metal 1.0 -> 0.95, mat_from_input; raw pot mould clay 1.6 -> 1.5, 2400 s, fine; pot fire_clay from raw pot yield 0.87; thread spin fibre 0.105 -> 0.1, 20000 s; cloth weave thread 0.31 -> 0.3, 27000 s; shirt sew cloth 0.35 + thread 0.01 -> 0.3, 28800 s; rope plait 1.6 -> 1.5; leather tan from hide yield 0.5; flake knap flint 0.1 -> 0.05; hut build wood poles 25 + thatch 8 -> 33 kg, at place, room 4 m2; raft build logs 150 + rope 3, lift; hearth build stone 40, tool_none_ok).

### 3.3.2 Algorithms

~~~text
thing_fact(item, marks): row = things[spec|word|name]; mat = row.mat or fallback {wood, iron, paper, stone, cotton->cloth, wool->cloth} by fire-fuel material
     if "sharp" in marks: every cap q = min(1.2, q * 1.15)
resolve_class(cls, product): recipe = recipes[product]; accept if cls == recipe.cls or cls in {None, build}
     or (cls, recipe.cls) in {(cut, plane), (mould, fire_clay), (plane, cut)}  => switch class to recipe.cls
judge(frame, facts) -> Ruling | Refuse(reason)    (pure, deterministic; first refusal wins)
 0 unknown class -> frame.unclear; product given but unknown -> frame.unknown_product
 1 body: !able -> body.unable; !awake -> body.asleep; actor.manip ∩ class.manip empty -> body.no_manip;
         in_water and class != knot -> body.in_water; fine work (class or recipe) with hands and !fine_ok -> body.no_fine;
         exhausted >= 4 -> body.too_tired.  organ = first of class.manip that actor has.
 2 effect = class.effect; recipe given => Transform if recipe.from else Make.
   Make/Transform with no product: first recipe of this class (sorted by product id) whose inputs are available -> choose it;
   none -> things.no_material (fire_clay: things.not_raw)
 3 patient: Transform -> thing whose word == from or mat == from (named patient must match);
            Make -> inputs = allocate(recipe); patient = first input thing;
            else -> named patient must satisfy PatientSpec (state_any -> things.not_broken; parts -> things.no_parts;
                    form_any -> things.not_raw; caps_any -> things.no_edge; props_any -> things.patient_wrong), or first fitting thing
            (held first, then by id); none -> frame.no_patient
   repair: GroupSpec by patient.group (metal fallback) else things.patient_wrong; overrides tool/tools_more/needs/work/heat
   recipe.tool_none_ok -> tool.none = tool.none or 0.3
 4 lift: lift_kg > 0 and heaviest used thing > lift_kg and class not in {fire_clay, tan, dye} -> body.too_heavy
 5 tool = pick_tool(spec, pool = named instrument only, or all things; exclude used)
     candidates sorted (held first, id); skip patient
     [NEW] DECISIONS 30: a broken thing has no cap (here, in tools_more and as the vessel); named as the instrument -> things.no_tool
     proper cap: quality caps[need] if tool hardness >= patient hardness or need is hardness-free
                 (whet, abrasive, hammer, anvil, loom, spindle, brush, vessel, crucible, vessel_heat, mold)
     substitute cap: only if patient.hard <= max_hard_alt(1) and tool.hard >= patient.hard; q = caps[cap] * alt[cap]
     keep max q; if nothing and organ has body_caps: q = body_cap[cap] (* alt if substitute) if patient.hard <= organ.max_hard (alt = true)
     still nothing: none given -> (None, none, alt = true) else refuse: things.tool_too_soft if some thing has the cap
     but is softer than patient else things.no_tool (named tool: things.no_tool)
   tools_more: each cap: thing with that cap (excluding used) -> q *= min(1, its quality);
               missing: none None -> things.no_anvil / no_mold / no_tongs; else q *= none, steps += 1
   thread needed: thing with prop thread else things.no_thread
   substance_any: first thing with any of props (fastener form counts for "fastener", rope material for "rope"); missing and not optional -> things.no_substance
   second: named, or first unused thing with class patient props; required and missing -> things.no_second
   hands: if organ == hands: hands_total - sum(grips of in-hand things NOT used by this act) >= class.hands else body.hands_busy
 6 place: surface required and place.surface == false -> place.no_surface; ground likewise -> place.no_ground;
   recipe.room_m2 > place.room_m2 (known) -> place.no_room;
   water = place.water or a thing with prop water; water Need and none -> place.no_water;
   water Material and patient not wet and no water and material.needs_water -> things.not_plastic;
   vessel and !place.water and no thing with cap vessel -> place.no_vessel;
   heat: need_c = max(material[key] over relevant materials) with key forge_c|melt_c|fire_c|glue_c
         (glue uses the substance; else patient; if recipe inputs carry the key, use those inputs); need_c <= 0 -> no heat needed
         have_c = place.heat_c (bellows -> max(heat_c, 1250)); need and have None -> place.no_heat; have < need -> place.heat_low
 7 difficulty steps: +1 substitute tool; +1 any processed material hard >= 2; lux < 10 -> +2 fine / +1 coarse;
   10 <= lux < 50 and fine -> +1; fine and actor.fine < 0.5 -> +1; exhausted >= 3 -> +1; fire_clay of undried ware -> +1;
   sharpen/bend with water Opt and none -> +1; bend OptBend with no heat and patient.hard >= 1 -> +1; tool q >= 1.1 -> -1;
   (+1 per missing optional tools_more). check = CheckSpec{craft, DIFF[clamp(base + steps)]}
 8 seconds = work_seconds(work, mass, q, skill, fine, fine_cls, recipe, amount), mass = sum(inputs kg) or patient mass
     base = recipe.work_s * max(1, amount)  if recipe has work_s
          else work.s * scale(kind, mass, ref): Fixed 1; Mass m/ref; Area (m/ref)^(2/3)   (m floored at 1e-3)
     sk = clamp(skill / 50, 0.35, 1.6); hand = fine_cls ? max(0.1, fine) : max(0.5, fine)
     seconds = base / (max(q, 0.01) * sk * hand)
   passive_s = work.passive_s, or min(passive_by[prop] for props of the bound substance)
 9 society: consumed = inputs + thread + substance; altered = patient + second;
     owner != actor and non-empty: consumed -> {kind: stole}; altered (not consumed) -> {kind: damaged}
     (for non-Make/Transform effects consumed excludes altered)
allocate(recipe, frame): order things: named in frame first (patient, material list, second), then held, then id;
     per input: need = kg * max(1, amount); take from things with mat in mat_any, form in form_any (if given), not broken,
     each thing used once, partial mass allowed; shortfall -> None
outcome(ruling, degree): degree <= -4 impossible (no effects); >= 2 great (quality fine); 1 done (quality plain);
     -1 partial (no effects; the process is extended, see proc); -2 spoiled; -3 spoiled + wound(class.injury, light)
  success effects by kind:
   Make: consume each input kg; made product x amount (mass recipe.mass_kg, mat = first input mat if mat_from_input,
         marks [raw] if product form ware_raw, at recipe.at); small-use substance; trace kg = max(0, used - mass * n)
   Transform: patient gone; made product mass = patient mass * yield (at place if patient not held); small-use substance
   Split: lost = mass * waste (default 0.02); patient mass -> half = (mass - lost)/2; made a second piece of same word/mat/marks; trace kg lost
   Mark: patient gets mark + quality; mass * (1 - waste); dye also sets state wet; small-use substance; trace
   Join: patient and second get mark (default sewn) "with" each other; small-use thread and substance
   Repair: patient state whole, mark mended; small-use thread/substance
   Dismantle: parts(share 1.0): patient gone; per part material with a part_word: kg = mass * part/total * share, made if kg >= 0.01
   small_use(kg_base): use min(thing mass, max(0.01, 0.05 * kg_base))
  spoil effects: Make -> consume 50% of each input; Dismantle -> parts(share 0.5, quality poor); else patient broken + mark spoiled
Process (proc) state machine, a JSON record {need_s, done_s, passive_s, waited_s, phase, rolls}:
   phases Active -> Roll -> Waiting -> Done; Active <-> Paused
   work(dt): Paused -> resume; spent = min(dt, need_s - done_s); done_s >= need_s -> Roll
   finish(outcome): good (great|done) and passive_s > 0 -> Waiting else Done; rolls += 1
   extend() (partial success): need_s *= 1.25, phase Active, rolls += 1
   wait(dt): waited_s = min(passive_s, waited_s + dt); reached -> Done
   left_s = Active|Paused ? need_s - done_s : passive_s - waited_s
offer: unfinished processes (active|paused) rank 0; repair of held broken things rank 1; every recipe the judge allows rank 2;
   sharpen/plane/dye/polish/knot/dismantle of held things rank 3; dedupe; take n (default 4).
~~~


## 3.4 Family TRADES (occupational work: O*NET work activities, ATUS 05)

Source: sim/acts/fam_trades.py, fam_trades_data.py. Data sim/acts/data/trades/: classes.json (120 own classes, prefix tr.), dwa.tsv (2087 O*NET Detailed Work Activities, 231 KB), iwa.tsv (332 Intermediate Work Activities), gwa.tsv (37 Generalized Work Activities, Content Model 4.A), dwa_rules.tsv (206 regex rules that produced the DWA mapping - build-time provenance only), atus05.tsv (ATUS section 05 codes, "from memory, verify against BLS lexicon"), world.json (item/place/occupation property maps), traces.json, lexicon.json (drop), feel.json (drop).
Citation: O*NET 29.0 Database, O*NET Resource Center (US DOL/ETA), CC BY 4.0 - keep the attribution in the Rust data crate. ATUS = American Time Use Survey Activity Lexicon (BLS).
Loading: classes.json, world.json, traces.json, atus05.tsv, gwa.tsv EMBED; dwa.tsv + iwa.tsv (~260 KB) embed too (include_str!, parsed lazily once) or load from data/ - recommend embedding a pre-converted compact binary table generated at build time (build.rs) keyed by DWA id. dwa_rules.tsv is not needed at runtime (only a test asserting each row's cls/req matches the first matching rule).

Role of the family: mostly a ROUTER. A work key (own class tr.*, DWA id like 4.A.1.a.1.I01.D01, ATUS code 0501xx, or IWA id) maps to an own trades class OR to a class of another family ("<family>:<class>" for body_care, craft, elements, food, land_animals, motion, talk_society, things_exchange, violence), plus extra requirements (tool, place, material) beyond the class. Own classes cover what no other family does: mining, transport & warehouse, guard & service, management, accounting, services (barber, ferryman, tavern), shift work, generic mental/paper work, machine operation. Jobs whose things do not exist in the world (computer, aircraft, crane) stay in the table and refuse by themselves ("no_tool:computer") - correct world behaviour, no special casing.

### 3.4.1 Data model
~~~rust
enum TradesPatient { None, Thing, Place, ThingOrPlace, Person, Beast }
enum When { Always, NotPermitted, NoAuthority, NoConsent, NoAuthorityNoConsent, NoClaim }
enum Target { Own(ClassId /*tr.x*/), Ref { family: FamilyKey, class: String } }
struct TradesClass {
  id, domain: Domain /*mining transport warehouse guard shift manage account tavern service barber ferry info build machine medical (+post etc. via occupations)*/,
  atus: AtusCode /*default 050101*/, patient: TradesPatient /*default None*/, species: Hands|Speech|Any /*default Hands*/,
  needs: Vec<Need /*awake conscious hands1 hands2 standing can_lift voice light literate numerate knows_two_langs draft_beast*/>,
  tool, tool_opt, material, material_opt, place, place_opt: Vec<Prop>,
  people: Option<Recipient>,
  plan: Vec<Step>,                // Step = (Primitive, roles) | Sub(Target) written "@tr.x" or "@food:cook"
  refs: Vec<Target>, delegate: Option<{to: PersonVerb, verb}>,   // only tr.shift delegates (household "work")
  skill: Option<Skill /*athletics attention climbing composure craft firearms insight persuasion surgery*/>, diff: Difficulty /*default easy*/,
  harder, easier: Vec<Condition>, work_min: (typ, lo, hi) /*default 10/1/60; invariant 0 < lo <= typ <= hi*/,
  scale: bool, met: MetKey, faster: Vec<"instrument">, made: Option<{name, kind, mass_kg, on: Vec<Grade> /*default [full, part]*/}>,
  fx: Map<Grade, Vec<EffectTemplate>>, uses: Map<Role, u32>, sign, traces, society: Vec<{key, law: Option<LawKind>, when: When}>,
  cues: Vec<Cue /*place:X | have:X | occ:Domain | person_near | beast_near | boss_of_near | on_shift | owed_by_near | no_job*/>,
  process_always: bool,
}
struct DwaRow { dwa: DwaId, iwa: IwaId, gwa: GwaId, cls: Target, tool: Vec<Prop>, place: Vec<PlaceCap>, material: Vec<Prop>, how: RuleId, title: String }
struct TradesFrame { cls: Target, key: String, req: { tool, place, material: Vec<Prop> }, roles: Map<Role, Option<EntityId>> }   // topic = key for dwa/atus/iwa
struct TradesFacts { caps: Option<Set<Cap>>, flags, hands_free, visible, have: Option<Set<Prop>>, place: Option<Set<PlaceCap>>,
                     people: Option<Vec<Id>>, beasts, domains: Option<Set<Domain>>, on_shift, subordinates, owed_by,
                     authority: Option<bool>, permitted: Option<bool>, consent: Option<bool>, claim: Option<bool>,
                     helpers: bool, conditions, tempo, amount, step_min }
~~~
world.json maps (engine-useful, keep as data): props -> (refusal word; drop text, keep the key set); items: item name/spec -> props (knife -> blade, edge; axe -> axe, blade, hammer, weapon; pick -> pick, hammer ...); kinds: item kind -> props (weapon, light, rope, tools, container, money, text, food, cloth); places: place kind -> caps (room: indoors, room; yard: outdoors, ground, yard; shop: indoors, shop, warehouse; pier: pier, shore, water; field: outdoors, ground, field ...); workplaces: workplace word -> extra caps when the actor is at their own job; occupations: occupation -> domains (miner -> mining; carter -> transport; porter -> warehouse, transport; storekeeper -> warehouse, account; postman -> post, transport ...). In Rust key these by enum/ids, not Russian words.
Class ids (120): mining: mine_ore, quarry_stone, prop_shaft, haul_rock, sink_shaft, pan_ore, blast_rock, smelt_ore; transport: cart_goods, drive_vehicle, pilot_craft, ferry, porter, deliver, route_plan, signal_traffic, operate_lift, moor_boat; warehouse: receive_goods, issue_goods, stack_goods, sort_goods, tie_load; guard: stand_guard, patrol, check_pass, pass_check, challenge, raise_alarm, keep_order, relieve_post, report; manage: pass_order, assign_work, supervise, instruct, evaluate_worker, discipline, pay_wages, schedule, plan_work, decide, council; account: keep_ledger, count_money, count_stock, calculate, estimate, collect_payment, write_receipt, file_papers, audit; tavern/service: serve_guest, pour_drink, seat_guest, take_payment, let_room, clear_table, cry_wares, display_goods, serve_customer, guide_traveler, escort, shoe_horse; barber: cut_hair_client, shave_client, dress_hair_client; ferry_fare; shift: shift (delegate), wait_work, practice_drill, seek_work, job_interview, make_for_sale; info: inspect, monitor, measure_it, test_thing, research, interview, read_docs, write_doc, mark_item, advise, explain, persuade, teach, perform, perform_rite, interpret, design, draw, decide_quality, diagnose, learn_trade, gather_samples; build: install, maintain, adjust, coat, lay_material, mix_compound, dispose_waste, protect_cover, climb_work; machine: operate_machine, use_power_tool, use_computer, use_phone, use_radio, use_camera, use_lab, use_medical_device, weld, wire, pump, fire_gun, climb_rig; medical: surgery, embalm.
Examples: mine_ore (patient place; needs hands2, standing, light; tool pick|hammer, tool_opt wedge; place mine|rock; athletics average; harder dark, tired, no_tool, cramped, wet; easier own_trade; 60/10/600 min, scale; made ore 12 kg); quarry_stone (made stone 20 kg); smelt_ore (crucible+tongs, place forge|hearth_hot, craft hard, 240/60/720, made bloom 2 kg); keep_ledger (needs literate, numerate, hands1, light; tool writing; attention average 60/5/480); cut_hair_client (recipient; scissors|razor|blade; craft average; chain: @body_care:cut_hair then exchange payment); ferry (boat; water|pier|shore; athletics average).
Society qualifications in data: dig_without_right -> trespass when not_permitted (5 classes); unlicensed_trade when not_permitted; issue_without_right -> stole; search_without_right when no_authority; touch_unasked -> insulted / wounded when no_consent; order_without_right, overreach -> insulted when no_authority; extortion -> robbed when no_claim; let_not_own -> trespass; abduct -> abducted when no_authority AND no_consent; dump_in_common when not_permitted.
Constants: FASTER = 1.5 [author's own]; OFFER_N = 6.

### 3.4.2 Algorithms
~~~text
target_of(key): tr.* known -> Own; DWA id -> row.cls + req(tool, place, material from CSV cells); ATUS code row; IWA row; else None
frame(key, actor, roles): cls = target.cls, req = target req; topic = key when the source is dwa/atus/iwa
plan(frame, depth): Ref -> single {prim ref, target}; delegate -> single {prim delegate}; depth > 3 -> error
     else each step gets share 1/n; "@sub": Ref -> ref step (share 1/n); Own -> recursively expanded, child shares divided by n
     (sum of shares == 1)
judge(frame, facts) -> Option<Reason>:
  None frame / unknown class -> unknown  (Ref classes are judged with a permissive base record: species any, no needs)
  caps known and species not in caps+{any} -> species
  flag alive == false -> alive
  BODY order awake, conscious, hands1, hands2, standing, can_lift, voice: key in needs (awake, conscious always) and false -> key
  patient in {thing, person, beast} and none bound and no recipient semantics -> no_patient
  patient bound, visible known, not visible, not actor -> patient_unseen
  people == recipient: rid = recipient or (patient if person); none and people known with nobody but the actor -> no_recipient;
                       rid not visible -> recipient_unseen
  tool: class.tool any-of missing -> no_tool:<first of list>; then frame.req.tool ALL-of: first missing -> no_tool:<p>
  material likewise -> no_material:<p>; place likewise (vs facts.place) -> no_place:<p>
  draft_beast in needs: have known, no draft_beast in have, and flag draft_beast != true -> draft_beast
  MIND order light, literate, numerate, knows_two_langs: in needs and false -> key
shift(rec, facts): cond += no_tool (tool_opt non-empty, have known, none present); own_trade (rec.domain in facts.domains);
     authority / no_authority (facts.authority true/false); helper (facts.helpers); light_here (flag light true)
     steps = #harder hit - #easier hit; check_spec (own classes with skill only) = DIFF[clamp(diff + steps)]
cost: amount = scale ? facts.amount : 1; helpers = (facts.helpers ? 1 : 0) + (faster has instrument and (tool_opt+tool) ∩ have ? 1 : 0)
     minutes = clamp(typ * amount / tempo / 1.5^helpers, lo, hi * max(1, amount)); process = process_always or minutes > step_min
grade_of: identical to body_care (None/3/2 Full, 1 Part, -1/-2/-4 Fail, -3 Harm > Spoil > Fail)
effects: like body_care, plus key and delta may also be role-substituted ("state_of:patient" -> "state_of:<id>"; a delta equal to a bound role name becomes that id)
qualify(when): Always; NotPermitted (permitted == false); NoAuthority (authority == false); NoConsent (consent == false);
     NoAuthorityNoConsent (both false); NoClaim (claim == false). victim = recipient or person patient. Emits {key, law, actor, victim}
resolve: refusal -> minutes = (reason head in NO_ATTEMPT or unknown rec) ? 0 : lo, signs if minutes > 0
         NO_ATTEMPT = unknown, species, alive, awake, conscious, no_patient, patient_unseen, no_recipient, recipient_unseen, delegate
         delegate -> {done: None, delegate}; single ref -> {done: None, ref: target} (caller runs the other family)
         else as body_care + refs (all ref steps in the chain) + made (if grade in made.on)
offer_rows(facts, n=6): own non-delegate classes with cue hits > 0 that judge ok (visibility ignored; recipient = first person sorted);
   cue weights: place:X in facts.place +1; have:X +1; occ:D in domains +2; person_near +1; beast_near +1; boss_of_near +2;
   on_shift +2; owed_by_near +2; no_job (domains known and empty) +1; sort (-hits, id), take n
props_of_item(name, spec, kind) = items[name] ∪ items[spec] ∪ kinds[kind]; place_caps(kind, workplace) = places[kind] ∪ workplaces[workplace];
domains_of(occupation) = occupations[occupation]
coverage() = counts of DWA by target family, plus atus/iwa/gwa/classes counts (diagnostic)
~~~


## 3.5 Family ELEMENTS (fire, water, ice & snow, shelter from weather)

Source: sim/acts/fam_elements.py, fam_elements_data.py, fam_elements_needs.py (judge preconditions/conditions), fam_elements_facts.py (fact builder from world plain data), fam_elements_feel.py (prose, DROPPED). Data sim/acts/data/elements/: classes.json (24 classes), world.json (tags, thresholds, work, shelter kinds, place materials, traces, physics), feel.json (drop). Embed.
Cited sources (world.json doc): Beaufort scale (wind thresholds), AMS rain-intensity scale, Russian manual earthwork norms ENiR E2-1 (order of magnitude for hand digging rates), US Army survival field manual FM 3-05.70 (shelters and fire), reference thermophysical constants of water.

The family NEVER mutates the world: it judges, plans and prices; execution goes to PORTS (fire.*, water.*, hazard.*) implemented by the fire/water/hazard subsystems, which receive a port call and return effects. Duration for energy-type work is decided by the port via physics (heat needed / fire power).

### 3.5.1 Data model
~~~rust
enum ElGrade { Full, Partial, Spoil, Injury }      // order for capping
enum Stage { Body, Things, Place }
enum Port { FireKindle, FireFeed, FireFan, FireCarry, FireQuench, FireSet, FireWarm, FireHeat, FireDry, FireLight,
            WaterDraw, WaterCarry, WaterPour, WaterDam, WaterDig, WaterDrain, WaterBreakIce, WaterDry, WaterWallow, HazardShelter }
struct ElClass { key, species: { hands: u8, ability: Option<Fire|Dig>, beast_ok: bool }, needs: Vec<NeedKey>,
                 plan: Vec<{p: Primitive, roles: Map<PlanRole, FrameRole>, manner: Option<Manner>}>,
                 port: Option<Port>, port_alt: { no_fire: Port }, skill: Option<Skill>, difficulty: Difficulty,
                 shifts: Vec<(ConditionKey, i8)>, work: WorkKey, met: (MetKey, Option<"load_kg">), process: bool,
                 signature: {sight, sound, smell: Tag?}, traces: Map<ElGrade, Vec<TraceKey>>,
                 spoil: Option<SpoilTag>, injury: Option<InjuryTag>, society: Vec<SocietyKey>, offer: Option<CueKey> }
struct ElItem { id, spec, kind, tags: Set<Tag>, kg: f32, lit: bool, wet: bool, fill: Option<{what: Water, kg}>, worn: bool, in_hand: bool, cap_kg: Option<f32> }
struct ElFire { id, lit: bool, smoulder: bool, dist_m: Option<f32> }
struct ElEnv { indoors, air_c, wind_ms, gust_ms, rain_mm /*mm/h*/, snow_mm, lux, is_day, humidity, sun_elev_deg,
               surface: Option<Dry|Mud|Snow|Ice|ShallowWater>, footing: Option<Good|Poor|Ice>, snow_we_mm, cover: Vec<Cover>, sun: bool,
               water: { depth_m, flow_ms, wade: Dry|Ankle|Knee|Chest|Swim, kind: Pond|Puddle|Pool|Marsh|.., temp_c } }
struct Abilities { hands: u8, fire: bool, dig: bool, breath: bool, paws: bool, hooves: bool }   // HUMAN = 2, true, true, true, false, false
struct ElFacts { able, abilities, hands_free (default 2), hands_bound, held: Vec<ElItem>, near: Vec<ElItem>, fires: Vec<ElFire>,
                 env: ElEnv, materials: Set<PlaceMaterial /*branches leaves grass earth stones sand mud snow ice*/>,
                 water_near: Option<Well|Spring|Stream|Brook|Ditch|Open>, standing_water, ice, ice_cm, frozen_ground: Option<bool>,
                 o2_ok, load_ok, hand_factor /*0..1 dexterity*/, fuel_wet, winded, step_s (default 60), at, place_owned_by_other, pinned,
                 delegates: Set<Verb> }
~~~
Thresholds: rain_mm_h 0.1, heavy_rain_mm_h 7.6 (AMS), wind_ms 5.5, strong_wind_ms 10.8 (Beaufort 4 and 6 lower bounds), dark_lux 3.4 (end of civil twilight), cold_water_c 10, cold_air_c 5, hot_air_c 30, fast_water_ms 0.5, shallow_wades [dry, ankle, knee], deep_wades [chest, swim], warm_reach_m 2.5, fire_reach_m 1.2, hand_factor_cold 0.7, snow_we_mm_min 5, dry_fire_w 500.
Physics (for ports): water c 4186 J/kg K, ice c 2100, fusion 334 000 J/kg, vaporization 2 257 000 J/kg, boil 100 C at sea level, new snow 100 kg/m3, water 1 kg/L.
Item tags by spec (world.json tags): water (water, pourable); flask (container, closable, water_holder); mug (+fireproof); small pot (container, water_holder, fireproof, pot, bail); kettle (... pot, closable); clay pot (... pot, coal_carrier, bail); bucket (container, water_holder, bail, big_container); sack (bag, fabric); blanket/cloak (fabric, sheet, smother); knife (blade); sword (blade, heavy_strike); axe (blade, chopper, ice_tool, heavy_strike, dig_poor); club (heavy_strike, dig_stick); spear (dig_stick, ice_tool_poor); shovel (dig_shovel, bail_poor, smother_tool); hoe (dig_hoe); pick (dig_hoe, ice_tool); crowbar (ice_tool, dig_hoe, heavy_strike); ice chisel (ice_pick, ice_tool); stick (dig_stick, ice_tool_poor); stone (heavy_strike, ice_tool_poor); plank (dig_poor); torch (light, flame, burning_when_lit, coal_carrier); oil_lamp/lantern/candle (light, flame); flint_steel/matches/lighter (igniter); firewood/brushwood/log (fuel); tinder/paper/notes (fuel, tinder); book (fuel); rope (fabric). kind_tags: container -> container; food -> heatable, food; clothing -> fabric, dryable; light -> light; text -> fuel, tinder. State wet adds tag wet; spec containing "torch" adds torch.
Place materials by place kind: yard earth; street stones; water stones, earth, mud; forest/wood branches, leaves, earth, stones; field/meadow/steppe earth, grass; river stones, earth, branches; shore stones, earth, sand; beach sand, stones; mountain stones; road earth, stones; garden/camp earth, branches; desert sand, stones; tundra stones, earth; pier/market none. Surface adds: dry earth; mud earth, mud; snow snow; ice ice; shallow_water mud, stones. Indoors: only explicit extras.
Shelter kinds (in order): windbreak needs branches (against wind, cold); lean_to branches (wind, rain, cold, heat); debris_hut branches+leaves (wind, rain, cold); snow_trench snow (wind, cold, snow); sheet_tarp needs tag sheet (rain, heat, wind).
Work table: kindle seconds by method flame_at_hand 30, igniter 120, friction 900 (default friction), mult wet_fuel x3, strong_wind_open x1.5, rain_open x1.5; feed 10 s; fan 20 s; carry_fire 20 s + move; quench 30 s (port decides); set_fire 10 s; move (port decides); open_step (open-ended, one scene step); energy_heat/boil/melt (port decides via physics, target warm/boil/melt); draw_water by source rain = open step, well 60, spring 15, open 10 (+0.5 s per kg); pour 3 s + 2 s/kg; dam volume 0.3 m3 at rate (m3/h) shovel 0.5, hoe 0.35, stick 0.2, poor 0.15, hands 0.15, paws 0.1; dig_ditch 0.09 m3 per m, default 2 m, rates shovel 0.7, hoe 0.5, stick 0.15, poor 0.1, hands 0.05, paws 0.3, mult frozen_ground x5, mud x1.25; dig_pit 0.125 m3, same rates/mults; drain bail dip 6 s, default 50 kg, else channel = dig_ditch; break_ice thickness default 10 cm, rate cm/min ice_pick 3.0, ice_tool 2.0, heavy_strike 0.7, ice_tool_poor 0.3, hooves 0.5, hole 0.3 m; shelter_seek 10 s + move; build_shelter windbreak 1800, lean_to 5400, snow_trench 3600, debris_hut 10800, sheet_tarp 900 s (default lean_to), mult blade x0.7, cold_hands x1.5; wallow 60 s.
Traces (sense, fade_h, rain_mult, wind_mult, snow_covers, feature): ash sight 72/4/1.5/y; char 720/1/1/y; ash_scatter 12/4/3/y; wet_ash 48/2/1/y; smoke_smell smell 6/2/3/n; burnt_smell 3/2/3/n; food_smell 1/2/3/n; steam_smell 0.25/1/3/n; footprints sight 24/4/1.5/y; footprints_mud 72/3/1/y; wet_ground 2/0/2/y; puddle 6/0/1.5/y; muddy_water 0.5/1/1/n; spoil_heap 2160/2/1/y; ditch 8760/1.5/1/y feature; ditch_partial 4380/2/1/y feature; pit 8760/1.5 feature; pit_partial 4380/2 feature; dam 720/3/1/n feature; dam_partial 48/3/1/n feature; ice_hole 12/1/1/y feature refreeze; ice_chips 24/2/1/y; snow_scooped 12/2/2/y; shelter_made 2160/1.5/2/n feature; shelter_partial 168/2/3/n feature; cut_branches 720/1/1/y; wallow_mark 48/3/1/y.
Classes (needs; port; skill difficulty; shifts; work; process): el.kindle (able, hands1, ability fire, fuel, flame_source, not_underwater, air_for_fire; fire.kindle; craft average; rain +1, heavy rain +1, strong wind +1, wet fuel +1, dark +1, flame_at_hand -2; kindle); el.feed (fuel, fire_lit_reach; fire.feed; no skill); el.fan (hands 0, breath, fire_reach; fire.fan); el.carry_fire (fire_reach, fire_carrier; craft easy; rain +1, strong wind +1; MET carry with load_kg); el.extinguish (hands 0, fire_reach_any; fire.quench; athletics easy; strong wind +1, water_in_hand -1); el.set_fire (flame_source, not_underwater, air; craft easy; society arson, property_damage); el.flee_fire (move away; no port); el.warm_self (fire_lit_near; fire.warm; open step; process); el.heat_thing (patient_held_or_near, fire_lit_reach; fire.heat; craft easy; energy_heat); el.dry (dry_source, not_raining_open; fire.dry, alt water.dry when no lit fire within 2.5 m; open step); el.boil (fireproof_container, water_in_container, fire_lit_reach; fire.heat; craft easy; energy_boil); el.light (lit_light_held; fire.light; open step); el.draw_water (hands, container, water_source; water.draw; shifts fast_water +2, deep_edge +1, dark +1; society water_take); el.carry_water (water_in_container, load_ok; athletics routine; bad_footing +1, dark +1); el.pour (water_in_container; society insult_if_person); el.dam (outdoors, flowing_shallow, dam_material; athletics average; fast_water +2, cold_water +1, dig_tool -1; society water_rights, land_use); el.dig_ditch / el.dig_pit (ability dig, beast_ok; outdoors, diggable; athletics easy; frozen +2, mud +1, dark +1; land_use); el.drain (standing_water, bail_or_dig; athletics easy; rain +1, cold water +1); el.break_ice (beast_ok; ice_here, ice_tool; athletics average; bad footing +1, dark +1, cold_hands +1); el.melt_snow (snow_or_ice_at_hand, fireproof_container, fire_lit_reach; craft easy; energy_melt); el.shelter (beast_ok; cover_or_lee; hazard.shelter; society trespass_if_owned); el.build_shelter (hands 2; outdoors, shelter_material; craft average; rain +1, strong wind +1, dark +1, cold_hands +1, blade -1; society land_use, wood_take); el.wallow (beast_ok; wallow_medium; water.wallow).

### 3.5.2 Algorithms
~~~text
Conditions (evaluated each judge/cost):
 rain_open: !indoors and rain_mm >= 0.1; heavy_rain_open: >= 7.6; wind_open: !indoors and wind_ms >= 5.5; strong_wind_open >= 10.8
 dark: lux known and lux < 3.4 and no lit light held and no lit fire within 2.5 m
 wet_fuel: facts.fuel_wet; flame_at_hand: lit fire within 1.2 m or lit light held; water_in_hand: held item tagged water or filled with water
 fast_water: water.flow_ms >= 0.5; deep_edge: wade in {chest, swim}; cold_water: water.temp_c < 10
 bad_footing: footing in {poor, ice}; frozen_ground: facts.frozen_ground if given else surface == ice; mud: surface == mud
 cold_hands: hand_factor < 0.7; dig_tool: has dig_shovel or dig_hoe; blade: has blade
Need predicates (judge runs needs grouped by stage Body -> Things -> Place, in list order inside a stage; first failure wins):
 able -> unable; hands: abilities.hands < class.hands -> species_cannot (unless beast_ok); hands_bound -> no_hands
 ability: fire/dig flag (dig also satisfied by paws) else species_cannot; breath: !breath -> species_cannot, winded -> no_breath
 load_ok -> too_heavy; fuel: fuel tag or materials ∩ {branches, grass, leaves} -> else no_fuel
 flame_source: flame_method() = flame_at_hand | igniter (tag) | friction (branches available, hands >= 2, not raining) | None -> no_flame
 not_underwater: wade in {chest, swim} -> underwater; air_for_fire: o2_ok else no_air
 fire_lit_reach: lit fire within 1.2 m, or any lit fire and reachable by moving (not pinned, not chest/swim deep) else no_fire_lit
 fire_reach (lit or smouldering) else no_fire; fire_lit_near: lit fire within 2.5 m or reachable else no_fire_lit
 fire_carrier: tag coal_carrier/fireproof or torch item else no_fire_carrier
 patient_held_or_near: patient bound or a heatable/food/water/container item else no_patient
 not_raining_open: rain_open and no lit fire within 2.5 m and no cover -> raining
 fireproof_container: tag fireproof else no_fireproof
 water_in_container: water held; boil passes if a fireproof container and a water source exist (plan adds a scoop step) else no_water_in_hand
 lit_light_held else no_light; container (container or sheet) else no_container
 water_source: water.depth_m > 0 or water_near or rain_open else no_water_source
 outdoors: indoors -> indoors; flowing_shallow: flow_ms > 0 and wade in shallow, or water_near in {stream, brook, ditch} else no_flow
 dam_material: materials ∩ {stones, earth, branches, mud, sand} else no_material
 diggable: surface shallow_water or materials ∩ {earth, sand, mud, snow} empty -> not_diggable;
           frozen ground and best dig tool not shovel/hoe and no ice_tool -> not_diggable
 standing_water: surface shallow_water/mud or standing_water or water.kind in {pond, puddle, pool, marsh} else no_standing_water
 bail_or_dig: bail/container tag or any dig tool (incl. hands/paws) else nothing_to_bail
 ice_here: ice flag or surface ice or (water.temp_c <= 0 and air_c < 0) else no_ice
 ice_tool: ice_tool() = first tag in [ice_pick, ice_tool, heavy_strike, ice_tool_poor]; else heavy_strike if stones and hands >= 1; else hooves; else nothing_to_break
 snow_or_ice_at_hand: snow_we_mm >= 5, or surface snow/ice, or ice flag, or snow/ice held else no_snow
 cover_or_lee: always passes; shelter_material: shelter_kinds non-empty else no_material; wallow_medium: surface mud/shallow_water/snow or depth > 0 else no_medium
 dig_tool() best of [dig_shovel, dig_hoe, dig_stick, dig_poor] tags, else hands (hands >= 1), else paws (paws or dig ability), else None
 ATTEMPT refusals (learned only by trying; the time of the attempt is spent): not_diggable, no_air, nothing_to_break, too_heavy, no_breath
judge result: ok, reason, stage, attempt, check = {skill, difficulty, shift = sum of active shifts, conditions}, cap, port, society
 el.shelter: cap = Partial unless indoors or env.cover or materials ∩ {branches, stones}
 port = class.port, or port_alt.no_fire when no lit fire within 2.5 m
 society: insult_if_person -> insult when destination_kind == person; trespass_if_owned -> trespass when place owned by other; others verbatim
plan_of: delegate first (legacy; drop); if class needs hands and hands_free < need and something held -> prepend release(put_down);
 el.boil without water held -> prepend place(scoop water into instrument); steps filtered by manner:
 blow (kindle) yes; if_worn_and_hands / if_doffed: patient_worn flag and hands >= 1; if_blade: blade present;
 extinguish water vs smother: water held -> water step else smother step; drain bail/away vs channel: bail|container present -> bail steps else channel
 roles bound from frame roles (actor, place default to themselves); every step gets n and port
cost: hand = max(0.05, hand_factor); step_s default 60
 seconds kind: method via tool_of (kindle -> flame_method; dig -> dig_tool; break_ice -> ice_tool), draw_water -> source method
               (depth > 0 open; water_near well/spring/other; rain -> rain; else open), build_shelter -> manner if feasible else first feasible kind;
               base "step" -> open-ended one step; per_kg adds per_kg * (frame.amount or container capacity or held water load);
               secs = secs * PRODUCT(mult for active conditions) / hand; port_decides when spec says or has "plus"
 step: open; energy/move: port decides (method = target)
 volume: tool = dig tool or hands; m3 = amount_m3_per_m * (amount or default_m) or (amount or amount_m3 or 0.1);
         secs = m3 / rate[tool] * 3600 * mult; hands -> /hand
 bail: capacity = max cap_kg (or kg, default 1) of held bail/container/water_holder; >0: secs = kg/cap * 6 / hand (kg default 50)
       else channel: dig_ditch m3 at dig tool rate
 thickness: secs = ice_cm(default 10) / rate_cm_min[tool] * 60 / hand
 met = class.met; detail load_kg = held water kg; process = class.process and (open or port_decides or secs > step_s)
grade_of(degree, cap): 3, 2, 1 -> Full; -1 Partial; -2 Spoil; -3 Injury; -4 is an error (it is a refusal); then grade = max(grade, cap) in order
trace_fade_h(kind, env): h = fade_h; outdoors rain >= 0.1: rain_mult 0 -> infinite (rain does not dry puddles), else h /= rain_mult;
 outdoors wind >= 5.5: h /= wind_mult; outdoors snow > 0 and snow_covers: h = min(h, 6)
outcome: {grade, traces [kind, sense, fade_h, feature, at], signature, spoil tag (if Spoil), injury tag (if Injury), society, port_grade}
port_call (contract to fire/water/hazard subsystems): {family, cls, step n, primitive, roles, manner, amount, topic, check, degree, grade,
 seconds, open, method, tool, met, met_detail, physics}; reply {ok, reason?, effects [(who, what, key, delta)], seconds?, made?, state?}
~~~


## 3.6 Family LAND_ANIMALS (agriculture, forestry, foraging, hunting, trapping, fishing, husbandry; beasts' own acts)

Source: sim/acts/fam_land_animals.py (pipeline, run_step, offer, beast_step), _frame.py (Russian text parser: DROPPED, but its "bind only what is visible/held" rule is kept), _judge.py, _cost.py, _ops.py (outcome rules), _land.py (persistent land/creature store + daily tick), _beasts.py (beast own-action chooser), _data.py. Data sim/acts/data/land_animals/: classes.json (30 classes), crops.json, beasts.json, forage.json, tools.json, traces.json, feel.json/lexicon.json/ru_verbs.tsv/classes.tsv (drop). Embed.
Cited sources in data: agronomy handbooks (seeding rates 100-200 kg/ha, growing-degree sums), medieval European yields (grain 0.6-1.2 t/ha); carcass yields (dressing 0.5-0.6, edible meat 0.35-0.45 of live mass, hide 0.06-0.08); milk (cow 600 kg -> 15-20 L/day, goat 50 kg -> 2-3 L); wool (sheep 60 kg -> 3-5 kg); forage rates (berries 0.5-1.5 kg/h, mushrooms 1-3, brushwood 10-20); hand tool masses (horse plough 30-60 kg, sickle 0.3-0.5, scythe 2-3, flail 1.5-2, spade 1.5-2.5); MET from the Compendium of Physical Activities (Ainsworth et al.); 1 MET = 1 kcal/kg/h.

This family is the only one in this group with its OWN PERSISTENT STATE and a DAILY TICK (crop growth, weeds, soil moisture, traps, trace decay, forage regrowth). In Rust this becomes a proper subsystem (LandStore resource) rather than a dict passed around.

### 3.6.1 Data model
~~~rust
enum LaGrade { Good, Poor, Fail, Spoil, Harm }
enum Unit { M2, Kg, Cm2, Job, H }
enum PatientKind { Plot, Tree, Forage, Creature, Herd, Carcass, Trap, Water, Tracks, Place, Self_, Person, ItemSheaves }
struct ToolAlt { tag: ToolTag, rate: f32 /*units per hour*/, met: f32, met_key: Option<MetKey>, skill: Option<Skill>,
                 with_: Option<Draft>, crop: Vec<CropKind>, rate_from: Option<Container|Forage>, job_min: Option<f32>,
                 job_mult: Option<f32>, quality: Option<i8>, trap: Option<TrapKind>, gear: Option<Gear>, range_m: Option<f32>, forage: Option<Dig|Mow> }
struct LaClass { key, actor: Human|Animal, patient: Vec<PatientKind>, need: PatientNeed, tools: Vec<ToolAlt>,
                 material: Option<{tag: Seed|Feed|Water, how: Option<Sow|Plant>, optional: bool, bonus: i8}>,
                 body: { hands: u8, grip: f32, stand: bool, lux: f32, fine: bool, can: Option<Ability>, diet: Option<Diet>, behave: Option<BeastOp> },
                 place: { medium: Vec<Land|Water>, needs: Option<Soil|Trees|Grass|Water|Forage>, near: Option<Water>, surface_not: Vec<Surface>, air_min_c: Option<f32> },
                 unit: Unit, job_min: Option<f32>, skill: Option<Skill>, difficulty: Option<Difficulty>, op: Op, met: Option<f32>,
                 traces: Vec<TraceKind>, society: { owner_other: Option<Trespass|Stole> }, harm: Option<{key, part, sev: u8}>, sign }
struct PatientNeed { tilled_max, tilled_min: Option<f32 | "soil.need_tilled">, crop: Option<bool>, ripe, weeds_min, alive, tame, tamable, wild,
                     lactating, wool, restrained, draft, harnessed: Option<bool>, hurt, butchered, standing, leadable, breeding }
struct Crop { kind: Grain|Root|Pulse, how: Sow|Plant, seed_kg_m2, base_c, gdd, yield_kg_m2, straw /*kg per kg grain*/, frost_c }
struct Plot { area_m2: f64 /*default 2500 = 1/4 ha*/, tilled: f64 /*0..1*/, crop: Option<CropId>, sown: f64 /*0..1*/, density: f64,
              gdd: f64, ripe: bool, weeds: f64 /*0..1*/, moisture: f64 /*0..1, default 0.5*/, loss: f64 /*0..1*/, cut: f64 /*m2*/, owner, watered }
struct TreeStand { felled: u32, cuts: Map<TreeRef, f64 /*cm2 done*/> }      // per place; tree ref = tree:<place>:<n>
struct HerdRec { tame: f64 /*progress 0..1*/, tamed: bool, owner, harnessed, restrained, last_milk_min: Option<i64>, wool_day: Option<i64>,
                 hurt, follow: Option<EntityId>, lactating }
struct Carcass { sp, kg, place, owner, done_kg, butchered: bool, day }
struct Trap { kind: Snare|TrapJaw|Pit|Net, place, owner, quality: f32, day, caught: Option<{sp, days}>, item: Option<ItemId> }
struct Lot { crop, grain_kg }                         // sheaves lot for threshing
struct LaTrace { kind, t_h: f64, by: EntityId|Species, strength: f32 /*0..1*/ }
struct LandStore { plots, trees, herd, carcass, traps, lots, hidden, owned, forage: Map<Place, Map<ForageKind, {day, kg}>>,
                   traces: Map<Place, Vec<LaTrace>>, procs, seen, n: u64 /*id counter*/ }
struct LaProc { cls, ref_: PatientRef, degree: Option<i8>, progress: f64, kill: Option<i8> }   // multi-step continuation
~~~
Crops (seed kg/m2, base C, GDD, yield kg/m2, straw, frost C): wheat grain sow 0.018, 5, 1250, 0.09, 1.3, -8; rye 0.016, 5, 1100, 0.08, 1.6, -15; barley 0.017, 5, 900, 0.09, 1.1, -5; oats 0.018, 5, 1000, 0.09, 1.2, -5; millet 0.002, 10, 900, 0.08, 1.5, -1; peas pulse 0.022, 5, 950, 0.08, 1.0, -4; turnip root sow 0.0004, 5, 650, 1.5, 0, -6; potato root plant 0.25, 7, 1000, 1.2, 0, -1.5; flax pulse 0.012, 5, 950, 0.05, 1.8, -3.
Weeds: +0.02/day when t > 6 C; full infestation loses 50 % of yield. Water: moisture loss 0.006 per C above 5 C per day; +0.04 per mm rain; irrigation 20 L/m2 to full; dry below 0.25. Soil: sowing needs tilled >= 0.6; untended tilled reverts 0.002/day.
Beasts by world species class (sp): ungulate (graze, draft, milk 0.03 kg/kg/day, wool 0.06 kg/kg, regrow 365 d, tame_sessions 12, flee 60 m, kick, traps jaw/pit, stalk hard, behave graze/mark/groom/display/guard, leadable); rodent (seeds, tame 6, flee 5, traps snare/jaw/pit, stalk average, dig/groom/nest/mark); bird (seeds, tame 8, flee 25, snare/net, stalk hard, nest/groom/display/guard); predator (prey, tame 30, flee 40, bite, jaw/pit, stalk very_hard, dig/mark/groom/guard/display, leadable); fish (net, average); predatory fish (bite, net, hard). Carcass shares: meat 0.4, hide 0.07, offal 0.12, blood 0.06 L/kg, bone 0.15.
Fish: catch per hour by gear rod 0.6, net 2.5, fish_spear 0.3, hands 0.05 at reference density 400 /km2; fish 0.4 kg; water below 6 C x0.5. Traps: catch probability per day snare 0.12, trap_jaw 0.08, pit 0.05, net 0.10 at reference density rodent 300, bird 150, ungulate 6, predator 0.6 per km2; tracks nearby x2; prey eaten after 3 days.
Forage (biomes, T window C, kg/h by hand at richness 1, risk of poisonous): berries (taiga, temperate forest/rainforest, shrubland, tundra, wetland; 12..32; 0.9; 0.05); mushrooms (forests; 8..26; needs wet; 1.5; 0.15); nuts (temperate forest, taiga, tropical seasonal; 4..22; 1.0; 0); herbs (grassland, savanna, shrubland, temperate forest, wetland, alpine, tundra; 6..35; 0.6; 0.08); roots (dig; 2..35; 0.5; 0.05); brushwood (-40..50; 14; misc); hay (mow; 10..35; 25). Trees: mean trunk diameter by biome taiga 0.28 m, temperate forest 0.35, temperate rainforest 0.6, tropical seasonal 0.4, tropical rainforest 0.5, shrubland 0.12, savanna 0.25, wetland 0.2; wet wood 750 kg/m3; height = 60 x d (max 35 m); branches 20 %; felling rates cm2/h chop 1500, saw 2500, knife 80. Grass for grazing: biomes grassland, savanna, wetland, alpine, tundra, shrubland, temperate forest, taiga; t >= 3 C.
Tools (tags, CheckSpec quality -25..25, kg, cap): knife (cut, pierce, skin, shear_poor, reap_poor; 0; 0.2); axe (chop, cut, strike, slaughter; 0; 1.5); club (strike, slaughter, flail_poor; -5); spear (pierce, hunt_pierce, fish_spear, slaughter); sword (cut, pierce, slaughter; -5); rope (bind, lead, snare_cord, harness_poor); bow (shoot, hunt_shoot); plough (plough; +5; 40 kg); ard (plough; 0; 15); spade (spade, dig); hoe (hoe, dig, weed_tool); stick (stick, flail_poor, dig_poor; -10); saw (saw, cut); sickle (sickle, reap); scythe (scythe, reap, mow); flail (flail); shears (shears; +5); bucket (container_liquid, carry_water; cap 10 L); milk pail (+5; 8 L); jug (-5; 3 L); basket (container; 10 kg); sack (container; 40 kg); net (net, fish_net; +5); rod (rod, fish_rod); snare (snare); jaw trap (trap_jaw; +10); harness (harness; +5); bandage (bandage); medicinal herbs (herbs_med). Bare hands: tags hands, weed_hand, gather_hand, fish_hand, reap_hand; quality -10. Item kind rope adds bind, lead, snare_cord, harness_poor; food adds feed; container adds container; crop seed items add seed, feed; hay/straw/grain add feed.
Traces (hours dry, rain/snow/mud multipliers, sense, range m): furrow 2000 (.7/.2) sight 80; sown 300 (.6/.3) 20; stubble 1500 60; chaff 48 10; stump 50000 30; chips 500 10; prints_man 36 (.2/.3, mud x2) 5; prints_beast 36 5; hooves 48 8; dung 240 smell 15; blood 72 smell 40; offal 96 smell 200; wool 300 6; grazed 400 30; burrow 3000 10; scrape 200 8; scent_mark 120 smell 30; nest 2000 6; lek 100 10; snare 4000 2; pit 8000 3; camp_fish 48 smell 10; picked 200 5; watered 12 10. Weather: rain if > 0.5 mm/h, snowfall if > 0.3 mm/h.
Classes (human): plow (plot; tools plough 450 m2/h MET 4.5 with draft, spade 18 MET 5, hoe 25, dig_poor 5; hands 2 grip 0.5 stand lux 10; soil, not snow/ice/shallow water, air >= -1 C; athletics easy; till; harm back strain); sow (tilled >= 0.6, no crop; hands 1200 m2/h MET 3; seed sow; air >= 0; craft easy); plant (spade/hoe 40, dig_poor 20, hands 12; seed plant); weed (weeds >= 0.05; weed_tool 50, hands 20; craft routine); water (container_liquid rate from container; needs water near; athletics routine); reap (crop ripe; scythe 250, sickle 70, reap_poor 15 for grain/pulse; spade 30, dig_poor 10 for root; reap_hand 6 root/pulse; craft average; stubble; stole); thresh (sheaves; flail 10 kg/h, flail_poor 5, hands 1; athletics easy); fell (tree standing; chop 1500 cm2/h MET 8, saw 2500 MET 7, cut 80 MET 4; grip 0.6; athletics average; harm crush torso sev 3); gather (forage; rate from forage table; lux 50; attention easy); hunt (creature alive wild or tracks; shoot 30 m archery, pierce 8 m melee, strike 1.5 m melee, hands 0.8 m wrestling; unit h; stealth hard (difficulty from species stalk); harm gore); set_trap (place/tracks; snare 15 min, snare_cord 25 min q -5, jaw 10, net 20, spade pit 240; fine; craft average; job); check_trap (trap; 5 min; attention routine); fish (water; net athletics, rod craft, spear melee, hands athletics; unit h; craft average); herd (herd alive tame; grass; insight easy; unit h); milk (alive tame lactating; container_liquid; fine; 8 min job; craft easy; harm kick sev 2); shear (wool, restrained; shears 20 min, shear_poor x2.5; craft average); slaughter (alive restrained; melee average; 5 min); butcher (carcass not butchered; skin 40 kg/h, cut 15 kg/h q -10; craft average); tame (alive, not tame, tamable; feed optional bonus; 30 min; insight hard); harness (alive tame draft not harnessed; harness 6 min, harness_poor q -10 x2; craft easy); unharness (3 min); treat_beast (hurt; bandage/herbs q +5, hands; 15 min; craft hard); feed_beast (alive; feed; 3 min; insight routine); lead (alive tame leadable; lead/harness/hands q -10; unit h; insight easy).
Classes (animal, no skill roll): graze (diet graze; grass; unit h; MET 1.8); dig (ability dig; 20 min; MET 4; scrape); mark (behave mark; 1 min; scent_mark); groom (self or creature; 5 min); nest (120 min; nest); display (breeding; 30 min; lek); guard (unit h; scent_mark).

### 3.6.2 Algorithms
~~~text
judge(frame, facts) (first failure wins):
 body: actor view dead/unconscious/asleep -> dead; animal class by human or human class by animal -> species_cannot;
       human: class needs hands and (species.hands < 1 or grip < 0.25) -> species_cannot; species grip < body.grip -> species_cannot;
       fine and grip < 0.6 -> species_cannot; body hands total < need -> no_hands; grip_kg < 4 * body.grip -> weak_grip;
       body.can / diet / behave mismatch -> species_cannot; stand and posture lying/sitting/kneeling -> not_standing;
       lux < body.lux -> too_dark
 patient: frame ref (self -> self; None with place-kind -> the place, owner = place owner); kind not allowed -> no_patient
 tool (pick_tool): for each alt in data order: skip if crop kind mismatch; hand-type alts need >= 1 FREE hand if body.hands;
       item alts need a held item with the tag (named instrument first, then id order); with draft and no draft animal -> remember needs_draft;
       best = min (named ? 0 : 1, -rate). None -> needs_draft or no_tool
 material: water -> place.water_near else no_water; else first held/near item with tag (named first); seed must match crop how;
           optional -> ok; else no_seed / no_feed / no_tool
 place: medium mismatch (unless needs water and water near) -> wrong_medium; soil missing -> no_soil; trees -> no_trees;
        grass: biome not in grass biomes and no place.grass, or t < 3 -> no_grass; water -> no_water; forage kind not growing -> no_forage
        (biome, T window, mushrooms need rain or wet days); near water -> no_water; surface in surface_not -> frozen_ground (snow/ice on soil)
        else bad_surface; air below air_min_c -> frozen_ground (soil) else too_cold
 patient state needs: already_tilled, not_tilled, already_sown (sown >= 0.999), no_crop, not_ripe, nothing_to_weed, not_alive, not_tame,
        already_tame, not_tamable, not_lactating, no_wool, not_restrained (restrained or tame or trapped ok), not_draft,
        already_harnessed, not_harnessed, not_hurt, already_butchered, tree_down, not_leadable, not_breeding
 refusals not_understood and no_patient cost 0 s; any other refusal costs TRY_S = min(20 s, step)
offence: owner = patient owner, or for place-kind and ops till/sow/weed/water/gather/fell/hunt/trap_set/fish the place owner;
         owner_other kind set, owner non-empty, != actor and not in facts.consent -> {kind (trespass|stole), actor, victim}
skill_mult(level 0..100) = 0.5 + level/100
body_mult(view, op) = clamp( (1 - 0.6 pain) * (0.5 + 0.5 effort) * (1 - 0.7 cold) * (shivering ? 0.8) * (walk op ? speed_mult clamp 0..1.5), 0.1, 1.6 )
   walk ops: till, sow, water, herd, lead, hunt, gather, graze
quality q = alt.quality or tool.quality or (hand tags -> -10) or 0
rate_per_h = base * skill_mult(skill level; 50 if no skill) * body_mult * (1 + q/100)
   base = alt.rate; container: cap_l (default 5) * 12 trips/h (if water near) / 20 L per m2; forage: kg_h * richness;
   job: base = 60 / (job_min * job_mult)
job_seconds = 3600 / rate; units_in(s) = rate * s / 3600
met = alt.met or class.met or 2.0; kcal = MET * kg(default 70) * h
check_spec (only if skill): difficulty = class difficulty (hunt: species stalk); modifier: rain > 0 and op in reap/thresh/gather/trap_set -10;
   lux < 50 and hunt/fish +5; tame patient and op in milk/shear/harness/treat/lead/slaughter +10; clamp -60..60;
   tool {for: [skill], quality clamp -25..25}
grade_of(degree): 3 good x1.15; 2 good x1.0; 1 poor x0.8; -1 fail x0.3; -2 fail x0; -3 spoil x0; -4 harm x0; None (beast) good x1
run_step(frame, facts, env{seconds, store, roll, check, now_min, day, kg_of, proc}):
   judge; fresh unless proc has same class and patient -> roll check once ("a") and start proc {degree, progress 0};
   Job unit: js = job_seconds; used = min(seconds, (1 - progress) * js); progress += seconds / js; done when >= 1; units = done ? 1 : 0
   other units: units = units_in(seconds) * mult(grade)
   hunt of a creature with good/poor stalk and alt skill: second roll "kill" with {skill, average, modifier +20 if stalk good, tool quality}
   result = OP[op](...); ends = result.done or (grade in fail/spoil/harm and unit != job) or (job and done)
   effects: time(seconds used), need.kcal -kcal, state patches, creature patches, made items, consumed items, traces, wound, process{progress, done}
ops (units already include tempo and grade multiplier):
 till: tilled = min(1, tilled + units/area); weeds -= units/area; done at 0.999
 sow: crop must match existing; spoil: lose min(seed mass, seed_kg_m2 * max(1, units) * 2); m2 = min(units, unsown area, seed/seed_kg_m2);
      sown += m2/area; density blended with (good 1.0, else 0.8); gdd reset if first sowing; consumes m2 * seed_kg_m2
 weed: weeds -= units/area; spoil: loss += 0.05
 water: moisture = min(1, moisture + units/area); spoil/harm nothing
 reap: m2 = min(units, sown*area - cut); yield_mult = density * (1 - loss) * (1 - 0.5 * weeds); spoil x0.7 and at least 1 m2;
       grain = m2 * yield_kg_m2 * yield_mult; root -> crop item kg; else "sheaves" kg = grain * (1 + straw) with note grain_kg;
       finished -> reset plot (crop None, tilled *= 0.3)
 thresh: kg = min(units, lot grain); out crop kg (spoil x0.7) + straw kg*straw; consume kg*(1+straw) of sheaves
 fell: need = pi*(d*50)^2 cm2; accumulate cut; done -> logs kg*(1-0.2) with d, brushwood kg*0.2, kg = 750*pi*(d/2)^2*min(35, 60d)*0.5;
       harm -> wound torso crush sev 3; event land_fell (loudness 3)
 gather: daily cap per place per kind = kg_h * 10 * richness; kg = min(units, cap - taken today); spoil: kg = max(kg, min(units*0.5+0.1, cap));
       poisonous note if spoil and risk > 0, else if roll("gather:risk") < risk*0.2   (the actor does not know; truth is in the item)
 hunt: tracks -> tracking result only; fail/spoil -> creature fled+aware; harm -> wound (kick: leg gore, bite: arm bite, sev 2);
       no kill roll yet -> stalked_by; kill good -> creature dead (cause hunt), carcass {kg = kg_of(sp) or state kg}, blood trace, event land_kill;
       kill poor -> hurt+fled; kill fail -> fled
 trap_set (job): fail/spoil nothing; quality good 1.0, poor 0.6, harm 0.5; new trap id trap:<place>:<n>; consumes the snare item (not for pit)
 trap_check (job): empty -> nothing; caught days >= 3 -> carcass kg x0.2, butchered (eaten); else carcass; harm -> hand bite sev 1
 fish: exp = per_h[gear] * hours * (density/400) * (water_c < 6 ? 0.5) * (5 <= lux <= 2000 ? 1.5); n = floor(exp) + (roll < frac);
       spoil/harm -> 0; fish kg = n * 0.4
 herd / graze: creature full_min = now + hours * 120 (each member); spoil -> last member flees
 milk (job): hrs since last milking (12 if never); milk kg = milk_kg_per_kg_day * mass * min(1, hrs/24), capped by container cap_l;
       fail x0.2; spoil/harm 0; made if > 0.05; last_milk_min = now
 shear (job): fail nothing; got = wool_kg * (poor/spoil 0.6 else 1); spoil hurts the animal; wool_day = day
 slaughter (job): good/poor -> dead (cause slaughter), carcass owned by animal owner or actor, herd record removed, event land_kill;
       fail nothing; spoil/harm -> hurt, unrestrained, flees if not tame
 butcher: accumulate done_kg; at mass -> meat 0.4 (spoil x0.8), hide 0.07 (spoil x0.5 torn), offal 0.12 of carcass kg (items > 0.01 kg)
 tame (job): step = {good 1, poor 0.5, fail 0, spoil -0.5, harm -0.5} / tame_sessions; x1.5 with feed if positive; tame = clamp(prev + step);
       >= 1 -> tamed, owner = existing owner or actor; spoil -> flees; consumes min(feed, 0.3 kg)
 harness/unharness (job): toggle harnessed on good/poor (unharness also on spoil)
 treat (job): good -> hurt false; poor -> healing; spoil -> hurt + worse; consumes bandage/herbs on good/poor/spoil
 feed (job): portion = min(feed mass, 0.02 * animal kg (default 50)); full_min = now + 720; untamed -> tame += 0.25 / tame_sessions
 lead: good/poor -> follow actor; spoil -> flees; fail -> follow none
 animal: dig, mark, groom, nest, display -> traces only; guard -> event land_guard per person/creature within 30 m
beast_step / choose(facts, roll): none if dead, following or harnessed;
   person/creature within 30 m and behave guard and not tame -> guard; hungry and diet graze -> graze;
   breeding -> display if behave and roll("display") < 0.5, else nest if behave;
   idle (mark, dig, groom ∩ behave): roll("idle") < 0.6 -> nothing; else idle[floor(roll("which") * n)]
   beast acts never roll; grade good; units = seconds/3600 for unit h else 1
daily(store, day, temp_of, rain_of, density_of, roll, now_h) - once per world day, places in sorted order:
 grow_plot: moisture = clamp(moisture + rain_mm*0.04 - max(0, t-5)*0.006); no crop -> tilled -= 0.002;
            crop: t > 6 -> weeds += 0.02; t < frost_c and sown > 0 and not ripe -> loss += 0.5; dry = moisture < 0.25;
            gdd += max(0, t - base_c) * (dry ? 0.4 : 1); dry -> loss += 0.01; gdd >= crop.gdd -> ripe
 trap_day: caught -> days += 1; else for each species sorted: if trap kind usable for species:
            p = min(0.9, per_day[kind] * quality * min(3, density/ref_density) * (own tracks nearby ? 2 : 1)); success if roll("trap:<id>:<sp>") < p;
            choose the success with highest p
 decay traces; reset forage counters for a new day
traces: add_trace refreshes same kind+actor (t = now, strength = min(1, s + 0.5 * new)); life = hours * (rain mult) * (snow mult) * (mud mult);
        strength(now) = s * (1 - age/life); dropped below 0.02
offer(facts, proc): every human class with a judged-ok candidate patient (first in id order); weight from table
   reap 6, milk 5, check_trap 5, butcher 5, thresh 4, feed_beast 4, treat_beast 4, sow 4, plant 3, plow 3, weed 3, water 3, harness 3,
   herd 3, fish 3, gather 3, hunt 3, set_trap 2, fell 2, tame 2, shear 2, lead 2, slaughter 1, unharness 1 (default 1);
   +10 continuing process on the same patient; hungry actor +3 for gather/fish/hunt/milk/check_trap; sort (-weight, class)
~~~


## 4. Public API (Rust)

All families implement S11's ActFamily trait; below are the family-specific entry points the rest of the world needs.

~~~rust
pub trait FamilyA: ActFamily {
    /// Action menu for an agent (player UI or NPC planner): only acts the judge allows now, ranked (lower = more urgent or higher weight).
    fn offer(&self, facts: &FamilyFacts, limit: usize) -> Vec<ActionOption /* {class, bindings, rank, cue_hits} */>;
    fn judge(&self, intent: &Intent, facts: &FamilyFacts) -> Result<Verdict, Refusal>;           // Verdict carries bound roles, CheckSpec?, cost, quals
    fn cost(&self, v: &Verdict, facts: &FamilyFacts) -> Cost /* {active_s, passive_s, attend, met, met_detail, open_ended, port_decides, process} */;
    fn outcome(&self, v: &Verdict, degree: Option<Degree>, facts: &FamilyFacts, rng: &mut ActRng) -> Outcome
        /* {grade, effects_now, effects_deferred, process: Option<ProcessSpec>, traces, sign, quals} */;
    fn interrupt(&self, v: &Verdict, done_share: f64, facts: &FamilyFacts) -> Vec<Effect>;       // half-done product (food, craft)
}

// food
pub fn food_age(fs: &FoodState, hours: f64, air_c: f64) -> FoodState;        // called by the item tick for every food item
pub fn food_level(fs: &FoodState) -> SpoilLevel;
pub fn food_risk_permille(fs: &FoodState, share: f64) -> u16;
pub fn cook_minutes(fs: &FoodState, method: CookMethod, mass_kg: f64, heat: Option<HeatKind>) -> Option<f64>;
// craft
pub fn craft_thing_fact(item: &Item, marks: &[Mark]) -> CraftThingFact;
pub struct CraftProcess; impl CraftProcess { fn work(&mut self, dt: f64) -> f64; fn wait(&mut self, dt: f64); fn pause(&mut self);
                                           fn extend(&mut self); fn finish(&mut self, out: &CraftOutcome); fn left_s(&self) -> f64; }
// trades
pub fn trades_target_of(key: WorkKey /* Class | Dwa | Atus | Iwa */) -> Option<Target>;
pub fn trades_domains_of(occ: OccupationId) -> &[Domain];
pub fn trades_props_of_item(name, spec, kind) -> PropSet; pub fn trades_place_caps(kind, workplace) -> CapSet;
// elements
pub fn elements_conditions(facts: &ElFacts) -> ConditionSet;
pub fn elements_port_call(v: &Verdict, step: &Step, cost: &Cost, degree: Option<Degree>) -> PortCall; // to fire/water/hazard subsystems
pub fn trace_fade_h(kind: ElTrace, env: &Env) -> f64;                                            // may be +inf
// land
pub struct LandStore; impl LandStore {
    fn daily(&mut self, day: i64, weather: &dyn PlaceWeather, fauna: &dyn PlaceFauna, rng: &mut DayRng, now_h: f64);
    fn run_step(&mut self, intent: &Intent, facts: &LaFacts, env: &StepEnv) -> StepResult;     // multi-step jobs via LaProc
    fn beast_step(&mut self, facts: &LaFacts, env: &StepEnv) -> Option<BeastStepResult>;      // NPC animals each scene step
    fn traces_at(&self, place: PlaceId, now_h: f64, weather: Weather) -> Vec<(TraceKind, f32, Actor)>;
    fn plot_entity(&mut self, place, area, owner) -> Entity; fn tree_entity(...); fn carcass_entity(...); fn trap_entity(...);
}
~~~
Events emitted (to the world event log/ledger, ordered by act sequence): ItemConsumed{id, kg|count}, ItemMade{kind, kg, state, at,
from}, ItemStateChanged{id, patch}, BodyNeed{who, kcal|ml|sea_ml, delta}, Intox{who, ethanol_g}, FoodPoisoning{who, FoodPoison},
Wound{who, kind, part, severity, cause}, MoodDelta{who, p|a, delta}, TraceLaid{place, kind, sense, fade_h, by}, ProcessStarted/
Progressed/Finished{id}, CreatureChanged{id, patch (alive, cause, fled, aware, hurt, full_min, tame, follow, harnessed, restrained)},
LandKill{actor, victim}, LandFell{place, loudness 3}, LandGuard{actor, at}, SocialQualified{qual}, PortCalled{port, call}.
Body-care symbolic deltas (restore/improve/set:x...) are emitted as BodyCareDelta{who, key, delta} and resolved by S06 [see 8.3].


## 5. Dependencies and cross-cutting needs

- S11 acts core: primitives (closed set; food and land_animals Python lists lack "dig" while body_care/trades/elements have it -
  use the single S11 table), Frame/Plan/Effect/Process/Trace store, ActFamily registration, roll orchestration.
- S06 body: MET table keys (every class.met must exist; tests check this), hands/grip/fine-motor/hand_factor/cold hands, pain,
  effort reserve (W'), speed_mult, lactation, need accounting (kcal, ml, sea water), intoxication, food poisoning state with
  onset/duration/fluid loss, wounds, posture, cleanliness/warmth/wetness states (body_care targets), sleep.
- S09 space/items: item registry (id, spec, kind, mass, count/counter items, state whole/broken/wet/lit, marks, owner, slot at
  "hand:<holder>", grips), shared material table (sim/space/data/materials.json; craft materials must be keys there), place kinds,
  place capabilities (surface, water, soil, trees, biome, richness, owner), perception-filtered "things/beings I can see".
- Fire/water/hazard subsystems (S10, P4 weather): heat source kind and lit state, fire distance, heat_c of the place; elements ports
  fire.*, water.*, hazard.shelter must be implemented there; EnvPoint (air_c, rh, wind, rain, snow, lux, sun, surface, footing,
  water depth/flow/wade/temp, snow water equivalent, cover).
- Physics checks (P6): roll(CheckSpec) -> Degree; DIFFICULTIES; skill levels 0..100.
- Society/law (S04): consumes SocialQual/offence events; consent and ownership facts; permitted/authority/claim flags (trades).
- Population/fauna (S03): species classes (ungulate, rodent, bird, predator, fish), densities per km2 per place, creature mass
  (kg_of), biome names, creature state (tame, lactating, wool, restrained, draft, follow).
- Economy/occupations: occupation -> trades domains, workplace -> place caps, on_shift, subordinates, debts (owed_by).
- RNG: keyed sub-streams as listed in section 2. Ledger/event log: every effect as an event with (tick, act seq, actor).
- IDs: stable string/u64 ids for items, places, creatures; land store generates trap ids trap:<place>:<n> from a monotonic counter
  (store.n) - in Rust use the world id allocator.


## 6. Invariants and test cases to port

Python status (run 2026-12-19 with python3 -m unittest, no extra packages): craft 36/36, craft_materials 2/2, elements 34/34,
land_animals 36/36 pass; food 40/41, body_care 29/32, trades 31/33 pass - every error is ModuleNotFoundError networkx raised by
importing the whole world engine for "link verb" uniqueness tests (environment issue, not a logic failure). Those tests concern
the Russian verb dispatch and are dropped; the invariant they guarded becomes: every class key is owned by exactly one family.

Data invariants (one Rust test per family, run over the embedded tables; Python D.validate() must return []):
1. Every plan primitive is in the S11 closed set (or a declared cross-family ref); every class.met key exists in the S06 MET
   table; every skill in the physics skill enum; every difficulty in DIFFICULTIES; every trace/reason has a table row.
2. Taxonomy coverage: food, body_care (family groups + ATUS codes), trades (all 2 087 DWA rows present exactly once, each with a
   target here or in a sibling family; every rule row explains rows; ATUS 05 section mapped; uncovered domains have own
   classes), elements (taxonomy), land (taxonomy, every class op exists in OPS).
3. Craft: every material key exists in the shared materials table; a missing key is reported, not silently defaulted.
Behaviour (port 1:1 with constructed facts):
- Judge order: body before things before place (body_care test_body_first, elements test_body_before_things, land
  test_species_without_hands_cannot_reap). Unknown class -> not_understood, 0 s. Unknown facts never forbid (body_care).
- Society qualifies, never forbids (all six): judge ok AND an offence/qual is produced; e.g. land reap on p9's plot ->
  {kind: stole, actor: p1, victim: p9}; consent for intimacy is a physical precondition (body_care), not a qual.
- Food: cut needs an edge and binds a held knife; cannot slice water; boil needs heat + pot + water and a candle is not
  enough; fry without pan falls back to roast; beast eats but cannot cut; herbivore refuses meat; out of reach refused; milking
  needs a lactating beast; boiling grain makes porridge as a process; boil can burn (injury on harm); cut leaves slices + trace;
  eat gives kcal and consumes; raw meat poisons deterministically with fixed rolls; cooked meat has no raw risk; spoiled food
  tastes spoiled; feeding an unconscious person refused; cold slows spoilage; salt and drying extend life; milk sours;
  spoil levels thresholds; cook time grows with mass; fermenting needs warmth; skill speeds work; process flag set for long
  acts; same inputs -> identical result.
- Body care: patient kinds and things/place checks; harder conditions raise difficulty; tempo and process; helpers speed up;
  every degree maps to a grade; a skill class requires a degree; resolve is deterministic and has the common shape; fail
  leaves no traces; role substitution (self vs other); refusal without attempt has no "attempt" cost.
- Craft: saw with named tool; make-product switches class; instrument word is not the product; amount parsing and unclear;
  saw ok with cost; no tool is an honest refusal; knife saws soft wood slower and harder; knife cannot saw iron; forging needs
  fire hot enough (copper cold-forges without fire); bird plaits nest with beak; spinning by hand without spindle is slow; sew
  needs thread; repair by material group; firing clay needs raw ware and heat; tanning needs water and tannin; darkness makes
  fine work harder; dismantle yields parts; every degree yields an outcome of common shape; split keeps mass; make consumes
  inputs; spoil and hurt; long work runs in steps and waits (passive phase); partial extends; busy hands block repair; offer
  rows feasible, bounded, open work first.
- Trades: mining needs pick and a mine; a DWA without a world thing refuses by itself; species; body and mind limits; a recipient
  is needed and must be seen; plans contain only closed primitives or refs; shift delegates to household work; DWA routed to a
  sibling is a ref; chains expand own and ref steps; check-spec shifts; cost and process; every degree resolves; refusal costs
  time only after an attempt; offer by trade and place; world props; coverage.
- Elements: kindle needs flame, ok with flint; beast cannot kindle but can dig and shelter; dig indoors refused, frozen ground
  needs a tool; boil needs pot and lit fire; draw water needs container and source; break ice needs ice and tool; melt snow
  needs snow; shelter is never refused but capped without cover; shelter kind from materials; drying refused in open rain
  without fire; conditions shift difficulty; extinguish branches water vs smother; boil adds a scoop step when the pot is empty;
  dig cost by tool and frozen; ditch amount scales time; cold hands slow manual work; energy work left to the port with
  constants; carry-water MET by load; ice cost by tool; grades map degrees; rain fades footprints; port call shape.
- Land: plow without tool -> no_tool; plough without draft -> needs_draft, with draft ok and alt tag plough; snow -> frozen_ground;
  lux below 10 -> too_dark; no patient -> no_patient and 0 s; sow on untilled -> not_tilled, without seed -> no_seed; wild
  milk -> not_tame; species without hands -> species_cannot; skill and body change tempo (fast > slow > 0, hurt < fast);
  field work is a process with met > 0; check spec tool form {for: [craft]}; till progress 0 < tilled < 1, furrow trace,
  effect kinds include time, need, state, trace, process; failure takes time but no progress and no process; harm gives a wound
  effect; refusal costs > 0 s; reap yields sheaves with grain_kg > 0 then thresh yields grain (rye); milk job completes over
  two steps (first: process, nothing made; second: milk made, no process); slaughter then butcher -> meat and hide; felling
  drops logs with feel fell_down; hunt rolls exactly twice in order ["a", "kill"] and the creature dies; trap_day deterministic
  with caught set; crop ripens by heat (and not when cold); traces fade (present at 1 h, gone at 1000 h, rain keeps one).


## 7. Known bugs and inconsistencies in Python, and Rust resolution

1. Degree vocabulary drift. land GRADE_OF maps -4 -> harm and -3 -> spoil; elsewhere -4 means "impossible" and -3 "harm".
   Craft outcome can receive degree 0 (not in DEGREES) and falls into the spoil branch; body_care Harm grade returns done=false
   but some callers treat harm as partial success. Rust: one Degree newtype with exhaustive match; a per-family
   fn grade(Degree) -> Grade table; 0 is unrepresentable.
2. food feel lookup ternary precedence: sec.get(key) or D.feel()["refuse"]["unclear"] if section == "refuse" else ... parses as
   (a or b) if c else d - the fallback is only used for refusals. Prose only (dropped), but note the pattern.
3. food bind has a dead condition (cls in (eat, drink, taste) and not fits and cls == "drink") - only drink reaches it; Rust: write
   the drink case directly.
4. food judge reuses reason no_salt for any missing preservation material (sugar, smoke wood, brine). Rust: no_material{tag}.
5. Skill-less classes (trades, body_care beast acts) produce difficulty null in CheckSpec; Rust: CheckSpec is Option, never a
   spec with a null difficulty.
6. elements and land use Russian ability keys ("огонь", "рытьё") and Russian tool/crop/forage/species keys; trades/food tools keyed
   by Russian words. Rust: ASCII ids (fire_kindle, dig; wheat, rye, ...; berries, mushrooms ...; ungulate, rodent, bird, predator,
   fish, predatory_fish) and a separate localisation table outside the engine.
7. land trap_check builds the carcass ref with replace("trap:", "c") - ids derived by string surgery can collide with creature ids.
   Rust: allocate a fresh EntityId.
8. Every family carries its own PRIMITIVES copy (food and land lists lack dig; others include it), own trace and delegate tables.
   Rust: one S11 primitive enum, one trace kind registry keyed by family, no delegates (the family owning the class handles it).
9. land feed of an untamed animal adds 0.25/tame_sessions without a check, so feeding is a strictly better taming method than the
   tame act on a fail roll; harmless, documented as design but flag for tuning.
10. land fish uses floor(exp) + (roll < frac); with no roll provided the Python roll defaults make the fraction never count -
    Rust: always draw the roll from the keyed stream.
11. land herd_of default record and the creature facts can disagree (tame in herd store vs in creature view); judge reads the view,
    outcome patches the store. Rust: one source of truth (creature component), the land store keeps only land data.
12. Link/dispatch tests require importing the whole engine (networkx) - test coupling; Rust tests are per-crate.


## 8. Improvements for Rust

- [NEW] Typed intents: Intent {class: ClassId, roles: BTreeMap<Role, EntityRef>, amount: Option<Quantity>} replaces all Russian
  text frames; the visibility rule ("bind only what the actor perceives or holds") is enforced by taking candidates from the S08
  perception filter.
- [NEW] Single Grade enum {Good, Poor, Fail, Spoil, Harm, Impossible} with per-family mapping tables (section 7.1), and output
  multipliers per grade as data.
- [NEW] Tables as embedded RON/JSON compiled with include_str! plus a build-time validator test (section 6 data invariants);
  large trades tables (dwa 2 087 rows, iwa 332, gwa 37, dwa_rules 206) are loaded from data files with a checksum, not embedded
  as code; all other tables (food 35 foods, craft 160 things, 50 recipes, 38 materials, land crops 9, beasts 6) embed.
- [NEW] Body care symbolic deltas (restore/improve/set:x/small/medium/large) resolved into numbers in one table owned by S06,
  so the family stays declarative.
- [NEW] LandStore as an ECS resource with explicit components (Plot, TreeStand, Trap, Carcass) and creature state on the creature
  entity (section 7.11); daily tick scheduled by the world clock at local midnight, places iterated in id order.
- [NEW] Process continuation unified with S11 Process: food cooking, craft long work (active + passive phases), land jobs and
  m2/kg/cm2 progress all use one Process {class, refs, degree_locked, progress, phase} so interruption and resumption behave the
  same way everywhere; the check degree is rolled once per process (as land and craft already do).
- [NEW] NPC utility: offer() returns weights (land _WANT, craft open-work-first, food hunger cues) that feed the S07 utility planner;
  the menu is identical for player and NPC.
- [NEW] Gather poison truth stored on the item (poisonous flag) and revealed only via perception/knowledge (S08), never in the
  actor's view.
- [NEW] Elements ports as traits FirePort, WaterPort, ShelterPort with typed calls; the family never mutates fire/water state.
- Keep the citations alongside the tables (ATUS, O*NET 29.0 CC BY 4.0, USDA SR, WHO breast milk, Q10 rule, Beaufort, AMS rain,
  ENiR E2-1 excavation norms, FM 3-05.70 survival, Compendium MET).

## Dropped (not specified as engine behaviour)

- Russian text parsers and lexicons (fam_craft_parse.py, fam_land_animals_frame.py, lexicon.json, ru_verbs.tsv, classes.tsv,
  food/body_care lemma tables): the engine takes typed intents.
- feel.json / *_feel.py prose (sensory phrase tables, refusal texts, "no digits or latin" tests): narrative layer; the engine emits
  typed Feel/Sign/RefuseReason codes.
- Link verb dispatch and uniqueness tests (Russian verb -> handler, legacy delegates): replaced by class ownership in ActFamily.
- Offer row wording (menu labels): engine returns class ids and bindings only.
