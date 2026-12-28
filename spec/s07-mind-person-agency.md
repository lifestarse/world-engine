# S07 — Mind, Person, Agency (Rust world-engine spec)

Source (read-only): Python engine ~/books/ryu-an/engine, packages sim/mind, sim/person, sim/agency, sim/agents,
plus the glue that wires them into the world (sim/world/life_mind.py, life_agents.py, life_day.py, life_daily.py),
read only to pin down how the pure functions are driven.

Conventions in this document
- "Py:" names the Python origin of a rule. "[NEW]" marks a mechanic or shape that does not exist in Python and is
  proposed for the Rust engine. "[OWNER]" marks a constant the Python author flagged as an unsourced design
  decision (keep the value, expose it in config). "[UNVERIFIED]" = number taken from a secondary retelling.
- All Russian identifiers in Python (verbs, goods, occupations, duties, emotions) are re-keyed to English
  snake_case ids here. The Rust engine has no natural-language output.
- Time base: integer world minutes (i64). A local day has day_minutes (from the planet clock subsystem, default
  1440). "std minute" = 0..1439, the same fraction of the local day.

---------------------------------------------------------------------------------------------------------------

## 1. Purpose and scope

This subsystem simulates the inside and the household of one person:

1. Mind: personality traits (Big Five + 7 derived traits), skills (17-skill sheet, occupation template, tenure
   learning curve, use-based growth during sleep), mood (2-axis PAD with lazy exponential decay toward
   temperament), stress accumulator, episodic event memory with recency/weight ranking, battlefield morale/fear.
2. Person: wallet (integer cash), stock counters (food, portions, soap, water), item-based gear (weapons, armor,
   shields, lights, floats, clothing), home (housing, rent, due dates), work (job, shift, wage, attendance,
   hierarchy/command power), household (members, head, dependents, duties), obligations (debts, promises,
   contracts), exchange (transfer, pricing, haggling, pickpocketing), relationships (directed tie book with 6
   scales, lazy decay, event-appraisal rules), languages (proficiency from biography), literacy (by era/class).
3. Agency: daily schedule windows (sleep / meals / shift / leisure) on any day length, need urgency curves, mood
   modifiers, repeat penalty, deterministic tie-breaking, selection of one action verb per decision, and the NPC
   action queue (who acts next, how long they are busy).
4. Agents: a port through which an external controller can drive a person instead of the built-in utility brain.

Out of scope (other subsystems): body physiology (hunger reserves, sleep debt, wounds), the action judge / law
system that accepts or refuses an action, physics checks (skill rolls, degrees), space graph and travel,
society (polity, prices, tech tree, kinship), perception/witness computation, knowledge/rumor.

---------------------------------------------------------------------------------------------------------------

## 2. Data model

### 2.1 Identifiers and shared primitives

~~~rust
pub type PersonId = Id<Person>;     // opaque stable id (u64 newtype); Python used strings
pub type PlaceId  = Id<Place>;
pub type ItemId   = Id<Item>;
pub type OrgId    = Id<Org>;
pub type Minute   = i64;            // world minute
pub type LocalDay = i64;            // floor(minute / day_minutes) relative to epoch (clock subsystem)
pub type Money    = i64;            // integer units of the local currency (one currency per settlement)

pub enum Party { Person(PersonId), Org(OrgId) }   // employer, creditor, cash holder
~~~

### 2.2 Mind

~~~rust
pub enum Skill {   // fixed order; index = position (Py tables.SKILLS, same order as physics checks)
    Melee, Archery, Firearms, Wrestling, Dodge, Parry, Stealth, Athletics, Climbing,
    Lockpicking, Surgery, Craft, Attention, Insight, Deception, Persuasion, Composure,
}                  // 17 skills
pub const SKILL_MAX: u8 = 100;      // range 0..=100

pub struct SkillSheet([u8; 17]);    // derived each read, never stored whole

pub struct MindState {               // the only stored mind data per person
    pub learned: BTreeMap<Skill, u8>,// overrides of derived levels after growth/effects
    pub marks: BTreeSet<Skill>,      // success marks awaiting next sleep (CoC 7e)
    pub mood: MoodAnchor,
    pub stress: StressAnchor,
    pub events: Vec<MemoryEvent>,    // <= EVENTS_MAX (32), sorted by m
    pub fear: FearAnchor,            // [NEW] stored fear (Python kept fear outside mind)
}

pub struct MoodAnchor   { pub m: Minute, pub p: i16, pub a: i16 }  // p,a in -1000..=1000
pub struct StressAnchor { pub m: Minute, pub v: i16 }              // 0..=1000
pub struct FearAnchor   { pub m: Minute, pub v: f32 }              // [NEW] 0..=100
pub struct Temper       { pub p: i16, pub a: i16 }                 // derived from (seed,id), not stored

pub struct MemoryEvent {
    pub m: Minute,
    pub kind: VerbId,            // what happened (action verb id or event kind id)
    pub who: Option<PersonId>,   // the other party (actor if I was the target, else target/versus)
    pub weight: u8,              // 1..=10
}

pub enum Factor { O, C, E, A, N }               // Big Five
pub enum Trait { Bravery, Panic, Loyalty, Obedience, Honor, Conformity, Talk }
pub struct Traits { pub big5: [u8; 5], pub t: [u8; 7] }   // T-scores 0..=100, mean 50, sd 10; derived, not stored

pub enum Emotion {   // OCC (Ortony, Clore & Collins 1988); 17 kinds
    Joy, Distress, Hope, Fear, Satisfaction, Disappointment, Relief, Pride, Shame, Admiration,
    Reproach, Gratitude, Anger, Remorse, Liking, Disliking, Pity,
}
pub struct Appraisal { pub dp: i16, pub da: i16, pub stress: i16 }

pub enum MoraleEventKind {
    SelfWounded { lethality: f32 },              // 0..1
    OwnFellNear { count: u32, of: Option<u32> }, // fallen own / visible own
    EnemyOutnumber { enemy: u32, own: u32 },
    EnemyRear, EnemyFlank, LeaderFell, LeaderFled,
    NeighborsFleeing { count: u32, of: Option<u32> },
    Cold, Water, Dark, Unknown,
    Covered,                                     // shield/comrade cover: multiplies, not a threat
}
pub struct PerceivedMoraleEvent { pub perceiver: PersonId, pub kind: MoraleEventKind }
~~~

### 2.3 Person — economy

~~~rust
pub enum Good { Groceries, Portion, Soap, Water }  // Py things.GOODS + PORTION; extendable via data
pub struct Stock(BTreeMap<GoodId, u32>);           // counters; zero entries removed

pub struct Wallet { pub cash: Money }              // >= 0 invariant (engine refuses overdraft)

pub enum Housing { Owned, Rented }
pub struct Home {
    pub place: Option<PlaceId>,
    pub housing: Housing,
    pub rent: Money,            // per rent period, 0 if owned
    pub paid_to: LocalDay,      // rent is owed when day >= paid_to
}

pub struct Due { pub kind: IncomeKind, pub day: LocalDay, pub amount: Money }  // recurring income
pub enum IncomeKind { Wage, Pension, Stipend, RentIncome, Other }

pub struct Job {
    pub person: PersonId,
    pub occupation: OccupationId,
    pub place: PlaceId,
    pub hirer: Party,
    pub shift: Option<Shift>,          // local minutes of the day
    pub workdays: WeekMask,            // [NEW] bitmask of 7 weekdays (Py: int count 5 or list of indices)
    pub duties: Vec<DutyId>,
    pub wage: Money,                   // per pay period
    pub period_days: u16,              // 30
    pub paid_to: LocalDay,
    pub rank: u8,                      // 0 = rank and file, higher = senior within place
    pub strikes: u16,                  // absences
    pub state: JobState,               // Employed | Fired | Quit[NEW]
    pub years: Option<f32>,            // tenure for the skill curve
    pub lang: Option<LangId>,          // language of work (languages module)
}
pub struct Shift { pub start: u16, pub end: u16 }   // local minutes; end may be < start (overnight) [NEW unify]
~~~

### 2.4 Person — items / gear

Python had two parallel models: a counter dict "things" (consumables) and an item registry (unique items with
location string "slot:holder@..."). Rust keeps both concepts in one Inventory [NEW unify], but the rules below are
the Python rules.

~~~rust
pub enum Slot { Hand, Sheath, Belt, Back, Bag, Worn }     // carried-on-body slots
pub enum ItemAt { OnPerson(PersonId, Slot), Place(PlaceId), Transport(PlaceId), InTransit(TransitId) }
pub enum SizeClass { Tiny, Small, Medium, Large, Huge }
pub enum ItemState { Whole, Wet, Lit, Broken }
pub enum ItemKind { Weapon, Shield, Armor, Light, Tool, Rope, Float, Fuel, Clothing, Text, Money, Misc }

pub struct Item {
    pub id: ItemId, pub kind: ItemKind, pub spec: Option<SpecId>,   // catalog key
    pub mass_kg: f32, pub size: SizeClass, pub grips: u8,           // hands needed
    pub owner: Option<PersonId>, pub at: ItemAt, pub state: ItemState,
    pub hidden: bool,
    pub clo: Option<f32>, pub soak_kg: Option<f32>, pub buoyancy_n: Option<f32>,
    pub text: Option<TextPayload>,                                  // see literacy; opaque fact ids, not prose
    pub lang: Option<LangId>,
}

pub struct CatalogRow {
    pub kind: ItemKind, pub physics_key: Option<WeaponKey>, pub needs_physics_kind: bool,
    pub mass_kg: f32, pub length_m: Option<f32>, pub area_m2: Option<f32>, pub volume_m3: Option<f32>,
    pub size: SizeClass, pub grips: u8, pub carry: Slot,
    pub needs: Vec<TechAlt>,          // each entry: any-of tech node ids
    pub mat: BTreeMap<GoodId, f32>,   // material units (~kg) for price
    pub ammo: Option<AmmoKey>, pub lumen: Option<f32>, pub burn_min: Option<u32>, pub oil_kg: Option<f32>,
    pub break_n: Option<f32>, pub fiber: Option<Fiber>,
    pub fuel: Option<FuelStack>,      // firewood: log_d_m, gap_m, stack_h_m, load_kg
}
~~~

### 2.5 Person — social

~~~rust
pub enum TieScale { Close, Trust, Fear, Respect, Grudge, Debt }
pub struct Tie {                       // directed: ties[a][b] = how a sees b
    pub close: i8, pub trust: i8,      // -100..=100, always present
    pub last_m: Minute,                // last change of close/trust
    pub sparse: BTreeMap<TieScale, (i8, Minute)>,   // fear 0..100, respect -100..100, grudge 0..100,
}                                                   // debt -100..100; value + anchor minute
pub struct TieBook(BTreeMap<PersonId, BTreeMap<PersonId, Tie>>);

pub enum TieRole { Victim, Beneficiary, Witness }
pub enum DeedKind { Helped, PulledOut, Saved, Gift, Lent, Repaid, NotRepaid, Insulted, Struck, Betrayed,
                    OrderLosses, SharedDanger, LieExposed, IgnoredRequest, Threatened, Spared }
pub struct PerceivedDeed {
    pub kind: DeedKind, pub actor: Option<PersonId>,       // who the OBSERVER believes did it
    pub perceived_by: Vec<PersonId>, pub with: Option<Vec<PersonId>>,  // SharedDanger: all participants
    pub scale: f32,                                        // 0..1 magnitude multiplier
}

pub enum ObligationKind { Debt, Promise, Contract }
pub enum ObligationState { Open, Done, Broken, Forgiven }
pub struct Obligation {
    pub id: ObligationId, pub kind: ObligationKind, pub debtor: PersonId, pub creditor: PersonId,
    pub what: Owed,                 // Cash | Good(GoodId) | Deed(DeedTag)
    pub amount: u32, pub paid: u32, pub due: Minute, pub made: Minute,
    pub witnesses: BTreeSet<PersonId>,   // excludes debtor and creditor
    pub state: ObligationState, pub reported: bool, pub terms: Vec<TermTag>,
}

pub struct Household { pub members: Vec<PersonId>, pub head: Option<PersonId>, pub budget: Budget,
                       pub duties: BTreeMap<PersonId, Vec<DutyId>>, pub dependents: Vec<PersonId> }
pub enum Budget { Common, Separate }
pub enum HeadRule { EldestMan, Eldest, TopEarner }
pub struct HouseholdNorms { pub head: HeadRule, pub budget: Budget, pub adult_age: u8, pub old_age: u8,
                            pub duties: BTreeMap<DutyGroup, Vec<DutyId>> }   // DutyGroup: M, F, Child, Old

pub enum LangLevel { Native, Fluent, Daily, Words }    // ordered best..worst
pub struct LangSkill { pub lang: LangId, pub level: LangLevel, pub accent: Option<LangId> }
pub enum Literacy { None = 0, Syllables = 1, Reads = 2, Writes = 3 }
pub enum WritingEra { None, Script, Print, School }
pub enum SocialClass { Elite, Middle, Common }
~~~

### 2.6 Agency

~~~rust
pub enum Role { Sleep, Eat, Drink, Work, Rest, Talk, Wash }   // Py agency.choose.ROLES
pub struct AgentView {                    // Py "view" dict, built by the world each decision
    pub id: PersonId, pub seed: u64, pub pm: Minute,      // pm = personal minute of this action
    pub day_minutes: u32, pub workday: bool, pub shift_std: Option<(u16, u16)>,
    pub awake_min: Option<u32>, pub food_min: Option<u32>, pub drink_min: Option<u32>,
    pub mood_p: i16, pub last: Option<Role>,
    pub partners: Vec<PersonId>, pub refused: BTreeSet<VerbId>,
}
pub struct Plan {                          // stored per NPC (Py people[...]["plan"])
    pub busy_until: Minute, pub where_: WhereLabel /* Home | Work | Squad | Place(PlaceId) */,
    pub goal: Option<Role>,
}
pub struct ActionRequest { pub actor: PersonId, pub verb: VerbId, pub target: Option<PersonId>,
                           pub using: Vec<ItemId>, pub args: VerbArgs }
~~~

---------------------------------------------------------------------------------------------------------------

## 3. Algorithms

### 3.0 Deterministic hashing (cross-cutting)

Python used four different ad-hoc SHA-256 conventions; all decisions are pure functions of (world seed, ids,
tags). Exact strings, for golden-vector compatibility if wanted:

| Py function | byte string hashed with SHA-256 | output |
|---|---|---|
| mind.skills.unit(*parts) | join with 0x1F of "TYPE:VALUE" per part, TYPE = Python type name ("int","str","float") | first 8 bytes big-endian u64 |
| agency.choose._hash(*parts) | join with "|" of str(part) | first 8 bytes BE u64 |
| agency.schedule.week_offset(seed) | "week|" + str(seed) | first 4 bytes BE u32, mod 7 |
| person.jobs.h(*parts) | join with 0x1F of repr(part) (strings quoted '...') | first 8 bytes BE u64 |
| person.literacy._u(seed,pid) | "literacy|seed|pid" | first 8 bytes BE / 2^64 -> f64 in [0,1) |

Rust design [NEW]: one function

~~~rust
fn det_u64(seed: u64, domain: Domain, parts: &[Key]) -> u64   // canonical, length-prefixed encoding
fn det_unit(seed, domain, parts) -> f64                        // (u + 0.5) / 2^64, strictly in (0,1)
~~~
with enum Domain { Skill, Traits, Temper, Choose, Week, Job, Shift, Rent, PayDay, RentDay, Literacy, Grow, ... }.
Do not reproduce Python byte-for-byte unless a compatibility test-suite is wanted; but the Rust test-suite must
cover the statistical and structural invariants listed in section 6. Dice rolls for skill growth use the
physics dice stream (make_source(seed, "grow"), subkey("grow", pid, local_day, skill, sides)).

Rounding: Python round() is round-half-to-even on f64. Wherever this spec writes round(), use
f64::round_ties_even to reproduce Python. Where integer math is given (//), it is floor division (Python floors
toward -infinity even for negatives: use i64::div_euclid for positive divisors).

### 3.1 Traits (Py mind/traits.py)

Source: Big Five factors (Costa & McCrae, NEO-PI-R) ~ normal in adults, reported as T-scores (mean 50, sd 10).
Facet directions: N1 anxiety -> panic; A4 compliance + C3 dutifulness -> obedience, honor, loyalty;
E "talkative" marker (Goldberg 1992) -> talk; low O6 values -> conformity. Loading magnitudes are [OWNER].

~~~
z_f(seed,pid,"big5",f)  = Phi^-1( (unit(seed,pid,"traits","big5",f) + 0.5) / 2^64 )   for f in O,C,E,A,N
z_own(trait)            = Phi^-1( (unit(seed,pid,"traits","own",trait) + 0.5) / 2^64 )
z_trait = sum_k w_k * z_k + sqrt(max(0, 1 - sum_k w_k^2)) * z_own        (keeps sd = 1)
T(z)    = clamp(round(50 + 10*z), 0, 100)
~~~

LOADINGS [OWNER]:

| trait | loadings |
|---|---|
| bravery | N -0.5, E +0.3 |
| panic | N +0.7 |
| loyalty | A +0.4, C +0.4 |
| obedience | A +0.5, C +0.4 |
| honor | C +0.5, A +0.3 |
| conformity | A +0.3, C +0.3, O -0.4 |
| talk | E +0.7 |

Helpers: z(traits, name) = (T - 50)/10, missing trait = 0 (average person). share(traits, name) = Phi(z) — fraction
of population below; used to scale probabilities. Notable trait: |z| >= NOTICE_Z = 1.0 (~16% each tail) ->
engine API returns Vec<(Trait, Side::High|Low)> (Python mapped these to Russian adjectives: dropped).

Inverse normal CDF: Python statistics.NormalDist.inv_cdf (Wichura AS241). Use the same algorithm in Rust
(e.g. statrs or a hand port of AS241) for exactness.

### 3.2 Skills (Py mind/skills.py, mind/tables.py)

Base levels (untrained adult), adapted from Call of Cthulhu 7e base chances [UNVERIFIED; dodge, parry, archery,
craft, composure are own]:

| melee 20 | archery 5 | firearms 20 | wrestling 25 | dodge 25 | parry 10 | stealth 20 | athletics 20 | climbing 20 |
|---|---|---|---|---|---|---|---|---|
| lockpicking 1 | surgery 1 | craft 5 | attention 25 | insight 10 | deception 5 | persuasion 10 | composure 20 | |

Occupation template ("quick NPC", CoC 7e style): each occupation lists 4..6 distinct occupation skills.
DEFAULT_SKILLS (unknown/none occupation) = attention, insight, persuasion, craft.

Derived level, no tenure known (years = None):
~~~
span = LEVEL_MAX - LEVEL_MIN + 1            // LEVEL_MIN 30, LEVEL_MAX 70  [own]
level[s] = max(BASE[s], LEVEL_MIN + unit(seed,pid,"skill",s) % span)   for s in occupation skills
level[s] = BASE[s]                                                     otherwise
~~~
With tenure years >= 0 (learning curve; exponential approach chosen over Newell & Rosenbloom 1981 power law
because it is bounded and monotone):
~~~
novice = NOVICE_MIN + unit(seed,pid,"skill",s) % (NOVICE_MAX - NOVICE_MIN + 1)   // 20..40 [UNVERIFIED]
cap    = min(TENURE_CAP, SKILL_MAX)                                             // 90 [UNVERIFIED]
top    = max(cap, novice)
L      = min(SKILL_MAX, floor(novice + (top - novice) * (1 - exp(-years / TENURE_TAU_Y))))   // TAU 6.0 years
level[s] = max(BASE[s], L)
~~~
years < 0 or NaN = error. Same hash for novice and old template, so equal tenure still spreads people.

Current levels = derived, then overwritten by MindState.learned (unknown skill key = error).

Success marks (CoC 7e): a successful use of a skill adds the skill to marks (set; one per skill until next sleep).
Growth on sleep (after an action whose role is Sleep):
~~~
for s in marks (sorted by Skill order):
    lvl = current[s]; if lvl >= 100: continue
    d = roll(s, 100)                       // 1..100
    if d > lvl || d > GROW_ALWAYS(95):
        gain = min(roll(s, GROW_DIE=10), 100 - lvl)
        if gain > 0: learned[s] = lvl + gain; emit SkillGained{s, gain}
marks.clear()
~~~
Test case: current {craft 40, stealth 99, insight 100}, dice craft d100=41,d10=7; stealth d100=96,d10=9;
insight d100=100 -> gains {craft 7, stealth 1}. With d100 = 40 for craft -> {}.

Skill effects from actions: learned[s] = clamp(current[s] + delta, 0, 100).

Skill tiers (Py SKILL_WORDS, CoC 7e anchors [UNVERIFIED]): 0 novice, 20 apprentice, 50 skilled, 75 experienced,
90 master; tier = last bound <= level. Kept as an enum SkillTier (useful for AI/UI), the words are dropped.

Occupation table: Python keyed occupations by Russian modern/medieval job names (55 rows). Rust: data file
data/occupations.ron with schema { id, skills: [Skill; 4..=6], income_permille_of_median [NEW], literate: bool
[NEW, replaces WRITER_JOBS], workplace_kind }. Port the 55 rows translated; full list in Py
sim/mind/tables.py OCCUPATION_SKILLS. Representative rows:
nurse(surgery, attention, insight, composure); cook(craft, attention, athletics, composure);
warrior(melee, parry, dodge, wrestling, athletics, composure); archer(archery, attention, athletics, dodge,
composure); guard(melee, attention, wrestling, insight, composure); bandit(melee, stealth, dodge, deception,
wrestling); hunter(archery, stealth, attention, athletics, craft); smith(craft, athletics, melee, attention);
fisher(athletics, craft, attention, climbing); sailor(athletics, climbing, craft, wrestling, composure);
centurion(persuasion, composure, insight, melee, parry, attention); accountant(attention, insight, deception,
composure). Swimming is not a skill here: it lives in the body profile.

### 3.3 Mood, stress, memory (Py mind/mood.py)

Mood = PAD (Mehrabian 1996) with two axes, P pleasure and A arousal, range -AXIS..AXIS, AXIS = 1000. Dominance is
not modelled. Values are lazy: only the anchor is stored; reading never changes state.

~~~
temper.p = 0 + unit(seed,pid,"temper","p") % 201          // TEMPER_P (0,200) [own]
temper.a = -100 + unit(seed,pid,"temper","a") % 201       // TEMPER_A (-100,100) [own]

decay(v, base, minutes, half):
    if minutes <= 0 || v == base: return v
    return base + round((v - base) * 0.5^(minutes / half))
mood_at(anchor, temper, now) = { p: decay(anchor.p, temper.p, now-anchor.m, MOOD_HALF_MIN = 480),
                                 a: decay(anchor.a, temper.a, now-anchor.m, 480) }
shift(anchor, temper, now, dp, da) = MoodAnchor{ m: now, p: clamp(mood_at.p + dp, -1000, 1000),
                                                         a: clamp(mood_at.a + da, -1000, 1000) }
stress_at(s, now) = decay(s.v, 0, now - s.m, STRESS_HALF_MIN = 1440)
stress_add(s, now, dv) = StressAnchor{ m: now, v: clamp(stress_at + dv, 0, STRESS_MAX = 1000) }
fresh(seed,pid,now): mood anchor = temper at now, stress 0 at now, no learned, no marks, no events.
~~~
Stress is a decaying accumulator (Lazarus & Folkman 1984 used as the appraisal scheme).

Appraisal of an event (OCC emotion, strength 1..=10):
~~~
(P, A) = EMOTIONS[emotion]                  // ALMA table (Gebhard 2005) [UNVERIFIED]
dp = round(P * PAD_SCALE * strength)        // PAD_SCALE 50: strength 10 = half an axis
da = round(A * PAD_SCALE * strength)
stress = max(0, -dp) // STRESS_PER_PAIN     // 2
~~~
EMOTIONS (P, A): joy (0.40, 0.20); distress (-0.40, -0.20); hope (0.20, 0.20); fear (-0.64, 0.60);
satisfaction (0.30, -0.20); disappointment (-0.30, 0.10); relief (0.20, -0.30); pride (0.40, 0.30);
shame (-0.30, 0.10); admiration (0.50, 0.30); reproach (-0.30, -0.10); gratitude (0.40, 0.20);
anger (-0.51, 0.59); remorse (-0.30, 0.10); liking (0.40, 0.16); disliking (-0.40, 0.20); pity (-0.40, -0.20).
Rust [NEW]: store the table as integer milli-units (400, 200, ...) and compute dp = round_half_even(P_milli * 50 *
strength / 1000) in exact rational arithmetic, removing float-representation edge cases (e.g. 0.59*50 =
29.4999.. in f64). Document the deviation; tests below are unaffected.

Low-pleasure rule (B5): LOW_PLEASURE = -300. p < -300 raises Rest and Talk urgency (see 3.10).

Event memory (ranking scheme after Park et al. 2023, generative agents; [UNVERIFIED]):
~~~
weight(dp, da, ds) = clamp(1 + (|dp| + |da| + |ds|) // WEIGHT_STEP(40), 1, 10)
rank(e, now) = RECENCY(0.995) ^ (max(0, now - e.m) / 60.0) + e.weight / 10.0
remember(events, e, now): push e; while len > EVENTS_MAX(32): remove argmin by (rank, m, index)
recall(events, now, k=5): top k by (-rank, -m, index)
~~~
When an action's effects change mood/stress of person X, one memory event is written to X: kind = verb, who =
actor if X is not the actor else (versus or target), weight from the summed deltas of that action.

### 3.4 Morale / fear (Py mind/morale.py)

Output: fear intensity 0..100 (float, 3 decimals) for the physics fear save and body arousal.
Each perceived event gives a threat-to-life estimate p in 0..1; combination as independent probabilities.

~~~
event_p:
  SelfWounded{lethality}           -> clamp01(lethality)        (lethality from body harm)
  OwnFellNear{count k, of Some(n)} -> clamp01(k / max(n, k))
  OwnFellNear{count k, of None}    -> 1 - (1 - OWN_FELL_P 0.2)^k
  EnemyOutnumber{e, o}             -> e+o > 0 ? clamp01((e - o)/(e + o)) : 0   (same "lean" as polity war)
  NeighborsFleeing{count, of}      -> contagion(count, conformity, of)
  Covered                          -> 0 (handled as multiplier)
  others: EVENT_P [OWNER] enemy_rear 0.4, enemy_flank 0.25, leader_fell 0.3, leader_fled 0.4,
          cold 0.1, water 0.2, dark 0.1, unknown 0.15
contagion(n_fleeing, conformity_T, total = n if None):
  if total <= 0 || n <= 0: 0 else clamp01(min(n,total)/total * Phi((conformity_T - 50)/10))
threat(events) = 1 - prod(1 - p_i)
fear_intensity(actor, events, traits, stress, cohesion):
  any event with perceiver != actor -> error (fear only from own perception)
  base    = 100 * threat(non-covered events)
  shifted = base + PANIC_SHIFT(10)*z(panic) - BRAVERY_SHIFT(10)*z(bravery)
                 + STRESS_SHIFT(20)*clamp01(stress/1000)
  if any Covered: shifted *= 1 - COVER_SHARE(0.3)
  shifted *= 1 - COHESION_DAMP(0.5) * clamp01(cohesion)          // cohesion from society groups 0..1
  return round3(clamp(shifted, 0, 100))
calm(intensity, minutes) = minutes <= 0 ? intensity : round3(intensity * 0.5^(minutes / FEAR_HALF_MIN(10)))
rally(leader, hearers, degree):          // degree = physics check degree of the leader's rally
  degree <= 0 -> 0 for everyone except leader
  k = min(degree, 3)/3
  for h != leader: if !(heard && understood) -> 0
                   else -> -round3(RALLY_MAX(25) * k * (clamp(trust,-100,100) + 100)/200)
~~~
All morale constants are [OWNER]. Test values: one wound lethality 0.1, average traits -> 10.0; two wounds 0.5 ->
75.0; outnumber 5 vs 10 -> 0.0, 30 vs 10 -> 0.5; contagion(5 of 5, conformity 50) = 0.5; calm(40, 10) = 20.0;
rally with degree 3, trust 100, heard+understood -> -25.0; heard but not understood -> 0.

### 3.5 Wallet and prices (Py person/money.py, things.py)

All money integer. Spending shares after BLS Consumer Expenditure Survey [UNVERIFIED]: food ~13% of income,
housing ~33%.
~~~
share(income, permille) = permille == 0 ? 0 : max(1, income * permille // 1000)
meal_price(income)      = max(1, income * FOOD_PERMILLE(130) // (1000 * MEALS_PER_MONTH(90)))   // [NEW] (DECISIONS 95) times the food factor 1 + 0.4 (grain - 1), grain = price of grain of the site (1 = a normal year); so groceries, portions and eating out follow it, soap and water do not
eating out              = 3 * meal_price (OUTSIDE_TIMES), 45 min, 900 kcal, mood p +15, needs a cafe
unit_price(groceries)   = 3 * meal_price      // groceries = ingredients for 3 portions
unit_price(soap)        = share(income, 2);  unit_price(water) = share(income, 1)
MONTH_DAYS = 30 local days (accounting month)
rent_owed(home, day)    = (rent > 0 && day >= paid_to) ? rent : 0
pay_rent(home)          -> paid_to += 30
settle(dues, day): for each due: while amount > 0 && day >= due.day: pay(amount); due.day += 30
                   (missed months are all paid)
~~~
Python prices everything in shares of the heroine's monthly income (one reference income for the whole
settlement). Rust [NEW]: reference income = settlement median wage (from society/economy subsystem), so prices
are per-settlement and character-independent.

Stock counters: start stock {groceries 2, portion 2}. Operations: names() -> multiset; lacking(stock, needed
multiset) -> sorted missing multiset; apply(stock, good, delta) -> error if result < 0, remove zero entries.
lay_out(stock, good, n) moves n units from counter into n unique Items; take_in() is the reverse.

### 3.6 Household verbs (Py person/verbs.py)

The Sims-style "advertised effects" table. MET values from the Compendium of Physical Activities (Ainsworth 2011)
[UNVERIFIED]; stored as met10 = round(MET*10). minutes: fixed or (default, min, max) taken from args.

| verb | minutes | met10 | skill/difficulty | uses | gives | needs effect | mood | open | money |
|---|---|---|---|---|---|---|---|---|---|
| eat | 30 | 15 | - | portion 1 | - | kcal +700 | p+10 | - | 0 |
| eat (out) | 45 | 15 | - | - | - | kcal +900 | p+15 | cafe | 3*meal |
| drink | 5 | 13 | - | - | - | ml +250 | - | - | 0 |
| sleep | (480,30,1440) | 10 | - | - | - | sleep +minutes | - | - | 0 |
| wash | 20 | 20 | - | - | - | - | p+10 | - | 0 |
| cook | 60 | 20 | craft/easy | groceries 1 | portion 3 | - | - | - | 0 |
| buy | 20 | 23 | - | - | {good: count 1..20} | - | - | shop | unit_price*count |
| work | (240,30,720) | 15 | - | - | - | - | a+10 | shift | 0 |
| rest | (60,10,480) | 13 | - | - | - | - | p+30, a-20 | - | 0 |
| talk (needs target) | 30 | 15 | - | - | - | - | p+20 | - | 0 |
| pay_rent | 10 | 13 | - | - | - | - | - | - | rent_owed (error if 0) |

Default difficulty "average" when unspecified. Every verb also emits need met_min = met10 * minutes (body
converts to kcal effort).
Opening hours (local hours scaled to day length: lo*day_minutes//24 <= minute < hi*day_minutes//24):
shop 8..21, cafe 8..22; "shift" = jobs.on_shift(job, day, minute). RESTORE verbs allowed at exhausted 5:
eat, drink, sleep, rest.

Time by check degree (physics degrees 3,2,1,-1,-2,-3,-4; None = contest without own check), permille of nominal:
3: 750, 2: 900, 1: 1000, -1: 1250, -2: 1500, -3: 1500, -4: 1000, None: 1000. timed = max(1, m * permille // 1000).
finish(plan, degree, stock):
- degree -4: not started: nominal minutes, nothing used, nothing given, no money, no effects.
- 1..3 and -1: full result.
- -2: gives halved (floor), zero entries dropped.
- -3: no gives, and one extra unit of the first used good is lost if the stock has it.
Test: cook 60 min: degree 1 -> uses (groceries), gives portion 3; -2 -> portion 1; -3 -> uses groceries x2, gives
{}, minutes 90; -3 with only 1 groceries -> uses groceries x1; -4 -> minutes 60, nothing.

Resource law order (Py life_day.resources; owned by the judge subsystem but the menu needs it): refuse in order
"actor.econ" (no econ section), "body.exhausted" (exhausted >= 5 and verb not RESTORE), "args.value",
"place.closed", "cost.things" (lacking), "cost.money" (cash < money).

### 3.7 Work (Py person/jobs.py, person/work.py)

Shift generation: 8 h (ATUS 2024, full-time employed on a workday 8.1 h [UNVERIFIED]); start hour chosen from
SHIFT_STARTS (7, 8, 9) by hash(seed, "shift", pid); scaled to day length:
~~~
shift = [start * day_minutes // 24, (start + 8) * day_minutes // 24]   (local minutes)
week offset = hash(seed, "week") % 7; is_workday(day) = (day + offset) % 7 < 5      (WEEK 7, WORKDAYS 5)
on_shift(job, day, minute) = shift exists && days > 0 && is_workday && start <= minute < end
~~~
Pay (employer pays): n = max(0, (now_day - paid_to) // period_days); if n > 0 and wage > 0: effects
cash(hirer) -= n*wage, cash(person) += n*wage; advance_pay: paid_to += n*period_days.
Test: wage 9000, period 30, paid_to 0: day 29 -> nothing; day 61 -> 18000, paid_to -> 60.

Attendance (once per workday shift):
~~~
rate = wage / max(1, period_days * days/7 * (end - start))       // money per minute
grace = late_grace_min [OWNER, default 0]
arrived None or >= end -> kind Absent, missed = end - start
arrived > start + grace -> kind Late,  missed = arrived - start
else no events
events: {kind, who, hirer, minutes}, Displeasure{boss -> who, minutes},
        if cut = round(rate * missed * deduct_factor[OWNER default 1.0]) > 0: Deduction{amount, effects
        cash(boss)+cut, cash(who)-cut}
if Absent: strikes += 1; if fire_after[OWNER default None] && strikes >= fire_after: state Fired, event Fired
           else event Warning{strikes}
~~~
Test: wage 9000, shift 480..960, 5 days: late arrival 510 -> events [late, displeasure, deduction], amount =
round(9000/(30*5/7*480) * 30) = round(26.25) = 26. Absent with fire_after None -> strikes 1, Warning, still
employed; with fire_after 2, second absence -> Fired.

Hierarchy: work_rank(p) = {group "work:<place>", rank}; an employer who is a person (not employee) ranks at
max(rank in place) + 1. boss_of(p) = smallest id among employed at same place with rank+1, else person-hirer,
else none. command_power(boss, sub) = same group ? max(0, rank_boss - rank_sub) : 0 (feeds social.command).
Test: boss rank 1, worker rank 0, owner person-hirer -> boss_of(worker)=boss, boss_of(boss)=owner,
work_rank(owner)=2, command_power(owner, worker)=2, command_power(worker, boss)=0.

from_econ bridge: place = workplace or "@<person>" (works at home), hirer = Org(place), duties = [occupation].

Starting economy for NPCs (Py jobs.start_econ): contact relation -> (occupation, workplace, income permille of
heroine) table, renting 50% by hash. This is book-specific. Rust [NEW]: generic generator — occupation from
settlement labour demand (society), income = median * occupation permille * hash spread; renting probability per
settlement (Py RENTING_PERMILLE 500); rent = round_down_10(share(income, 330)); first rent day = day + 1 +
hash % 30, first pay day = day + 1 + hash % 30, starting cash = one month income, housing Rented if rent > 0.
Children/students may have 0 income and no due entries. Amounts rounded down to multiples of 10 (min 10 if > 0).

### 3.8 Gear (Py person/gear.py)

Weapon choice: among items of kind Weapon on the person: in hand first, then by draw order hand < belt < sheath <
back < bag, then item id. None -> fist (from physics WEAPONS["fist"], which MUST exist: no invented reach).
Reach = physics row reach_m if the spec has a physics row, else fist.reach_m + catalog length_m (rounded 0.01).
Mass = physics row mass if spec.physics else item mass. needs_physics_kind flag when the catalog says so or a
weapons table is given but has no row. Draw time seconds (body timing): hand 0, belt 1, sheath 1.5, back 3, bag 8.

weapon_record(key): physics row (via physics_key: shields -> shield_bash; axe, mace own rows) else derived from
fist: {..fist, name: key, reach = fist.reach + length, mass = catalog mass}.
Shield width: length_m, else 2*sqrt(area/pi).

Armor: for worn Armor items with a physics ARMOR row, per body part list layers sorted by -sum(absorb_j) then key;
armor_of = strongest per part. Armor masses kg: leather 4.0, gambeson 3.5, mail 9.0, plate_2mm 8.0, helmet 2.0.

Gear mass = sum(mass + soak if wet) over carried items. hands_busy = sum grips of items in Hand.
Visibility (perception filter, engine API): items in hand/belt/sheath/back/worn, not hidden, visible when
lux >= LUX_TO_NOTICE[size]: huge 0.001, large 0.01, medium 0.1, small 1.0, tiny 10.0 (unknown size = small).
Buoyancy: N = rho*g*V - m*g (g 9.81, rho fresh 1000, sea 1025); person needs PERSON_FLOAT_N = 50 N (ISO 12402-5);
persons_afloat = floor(max(0, N) / 50). floats_of sums buoyancy_n or catalog volume over items in hand/worn.
Test: net_buoyancy(0.02 m3, 2.5 kg) = 171.7 N -> lifebuoy holds 3; plank (0.02 m3, 10 kg) = 98.1 -> 1.
Clothing: ensemble clo = 0.835*sum(item clo) + 0.161 if anything worn (ISO 9920 / McCullough, ASHRAE), else 0;
wet item clo *= 1 - WET_LOSS[fiber] (cotton 0.8, wool 0.5, leather 0.3, synthetic 0.4; default cotton);
soak sums wet items. Test: one coat clo 1.0 -> 0.996; wet -> 0.835*0.2+0.161 = 0.328.
Light: point source E = (lumen / 4 pi) / d^2 with d >= 0.3 m. Light sources at a place = lit items lying there or
carried (not in bag) by people present.
Tech availability: a catalog row exists in the world if every needs-entry has at least one alternative known
(tech tree). price_materials = sum(qty * settlement price of good). Test: sword with iron price 9 -> 18.0.

Catalog (data/gear_catalog.ron, embed with include_str!): knife (weapon, phys, 1.2 kg, 0.25 m, small, 1 grip,
sheath, needs stone&bone, iron 0.3); club (phys, 1.5, 0.7, medium, belt, timber 1.5); sword (phys, 2.0, 0.9,
medium, sheath, bronze|iron, iron 2.0); spear (phys, 2.5, 2.2, huge, 2 grips, hand, spear, timber 2 iron 0.3);
axe (phys, 1.2, 0.8, medium, belt, copper|bronze|iron, iron 0.8 timber 0.5); mace (phys, 1.5, 0.6, belt,
bronze|iron, iron 1.2); bow (needs_physics_kind, 0.8, 1.8, large, 2 grips, back, bow&sling, timber 1, ammo
longbow_arrow); crossbow (3.5, 0.9, medium, 2 grips, back, bow&sling + iron, iron 1.5 timber 2); pistol (0.9, 0.2,
small, sheath, gunpowder, iron 0.9, ammo pistol_9mm); shield_round (phys shield_bash, 5.0, 0.85 m, 0.57 m2,
medium, back, timber 4 iron 0.5); buckler (shield_bash, 1.5, 0.35, 0.1 m2, small, belt, iron, iron 1.5);
torch (light 100 lm, 45 min, 0.5 kg, 0.6 m, fire, timber 0.5); oil_lamp (12 lm, 300 min [UNVERIFIED], 0.4 kg, oil
0.0273 kg = 5.46 g/h * 5 h, firing); lantern (12 lm, 480 min, 1.0 kg, iron); candle (12 lm, 420 min, 0.08 kg, bag,
fire); flint_steel (tool, 0.1 kg, tiny, bag, iron 0.05); rope (15 m, 1.5 kg, break 10 kN, back, cloth 1.5);
lifebuoy (float, 2.5 kg, 0.02 m3, SOLAS); plank (float, 10 kg, 0.02 m3, huge, 2 grips); firewood (fuel, 5 kg,
0.35 m, large, 2 grips, back, log_d 0.10 m, gap 0.05 m, stack_h 0.30 m, load 5 kg: inputs to the Babrauskas 1979
crib burn rate in the fire subsystem); armor rows (bag, grips 0, mat cloth=mass for leather/gambeson else iron;
needs: mail iron, plate_2mm steel, helmet bronze|iron).

### 3.9 Exchange (Py person/exchange.py)

~~~
can_transfer(from, to, what, amount): amount > 0 integer; from != to; both present at place (if checked);
                                      have >= amount (if checked)
price_at(prices, good, seller_skill, buyer_skill, dice 1..100, unit):
    day  = 1 + DAILY_SPREAD(0.03) * (dice - 50.5) / 49.5          // 0.97..1.03 (same as polity daily)
    fair = prices[good] * day * unit
    edge = clamp((seller - buyer)/100, -1, 1)                       // persuasion levels
    ask  = fair * (1 + OPEN_MARKUP(0.5) * (0.5 + 0.5*edge))
    floor= fair * FLOOR_SHARE(0.85)
    r(x) = max(1, round(x)); return fair r(fair), ask max(r(ask), r(fair)), floor min(r(floor), r(fair))
haggle(prices, buyer, seller, persuade, attitude, rounds = 3):     // 3 = physics social FREE_ATTEMPTS
    span = max(1, ask - floor); want = floor
    for n in 0..rounds:
        cost = round(100 * (ask - want) / span)                    // 0..100 how hard the request is
        grounds = [Benefit{weight: round1(0.3 + 0.2*n)}]
        r = persuade(buyer, seller, attitude, {topic: price(good), cost}, grounds, dice_key/n)
        attitude = r.state
        if r.agreed: deal at want
        if r.outcome == CannotCommunicate: break
        want += (ask - want + 1) // 2
    no deal: price = ask
offer/counter/accept: a deal record {buyer, seller, good, qty, price, by, open}; counter flips the "by" side;
    accept -> transfer cash buyer->seller (price*qty, if > 0), goods seller->buyer.
steal(thief, victim, item, env): refuse if item in hand or worn ("held"), refuse if size not tiny|small;
    signal = {distance 0.7 m, size 0.03 m (tiny) | 0.2 m (small), lux}; physics stealth_vs_attention contest
    (passive); detected -> fail; else move one unit of the item from owner to thief.
~~~
Test: haggle ask 80 floor 50, seller agrees when cost <= 30 -> first ask cost 100, deal at a price > 50 equal
to the last step's offer. Never agreeing -> no deal after exactly 3 steps.

### 3.10 Agency: schedule and action choice (Py agency/schedule.py, agency/choose.py)

Pattern: Radiant AI (day windows; a need overrides a window) and Utility AI (Dave Mark 2009, quadratic urgency).
No multi-step plans in Python.

Time budget: ATUS 2024 table A-1 [UNVERIFIED; secondary]: sleep 9.0 h, work 8.1 h, leisure 5.07 h.

~~~
DAY = 1440; SLEEP_MIN = 540; WAKE_FREE = 420 (07:00); WAKE_BEFORE_SHIFT = 90; MEAL_MIN = 60;
LUNCH_FREE = 780; SUPPER_FREE = 1140; SUPPER_AFTER_SHIFT = 60;
WINDOW_SCORE = sleep 800, work 700, eat 650, wash 600, rest 500, talk 500                 [own]
to_std(local, day_minutes) = clamp(local * 1440 // day_minutes, 0, 1439)
in(m, s, e) = half-open [s mod 1440, e mod 1440) on the circle
wake(shift) = shift None ? 420 : (shift.start - 90) mod 1440        (same on workdays and days off)
window(m, shift, workday):
   if in(m, wake-540, wake): return {sleep: 800}
   out = {}
   if in(m, wake, wake+60): out += {wash 600, eat 650}
   working = shift && workday
   if working && in(m, s.start, s.end):
        len = (end - start) mod 1440; mid = start + len // 2
        if in(m, mid-30, mid+30): out.eat = 650 else out.work = 700
        return out
   if !working && in(m, 780, 840): out.eat = 650
   supper = working ? end + 60 : 1140;  if in(m, supper, supper+60): out.eat = 650
   if out empty: out = {rest 500, talk 500}
   return out
shift_of(raw [a, b]): if a <= 24 && b <= 24 treat as hours (*60); round; mod 1440; a == b -> None
week_offset(seed) = H % 7; workday(day, seed, days) = (day + offset) % 7 in (days or 0..5)
~~~

Needs and scores:
~~~
NEED_LIMIT: sleep 1200 (min awake), eat 360 (min since food), drink 240 (min since drink)   [own]
urgency(min, limit) = (min None or <= 0) ? 0 : min(1000, min*min*1000 // (limit*limit))
scores(view, local_minute):
   out = window(to_std(local_minute), shift, workday)
   if out has eat && food_min < FED_MIN(120): remove eat
   for each need role: out[role] = max(out[role] or 0, urgency)    (only set if urgency > existing)
   out.rest = max(out.rest or 0, BASE_REST 100)
   if mood_p < SAD(-300): out.rest = out.rest + 300; out.talk = (out.talk or 100) + 300
   if last in ONCE{eat, drink, wash, talk} and last in out: out[last] = max(0, out[last] - REPEAT_PENALTY 400)
   if no shift: remove work
choose(view, local_minute, verbs: map verb -> role):
   for (verb, role) in verbs sorted by verb id:
       skip if verb refused, role not in scores, or role == talk and no partners
       rank = (-score[role], hash(seed, id, pm, verb)); keep minimum
   none -> None (nothing to do)
   talk target = argmin over sorted partners of hash(seed, id, pm, "talk", other)
~~~
View inputs: awake_min = 0 while asleep, else pm - sleep.since; food_min = pm - body.food.m; drink_min =
pm - body.drink.m (None when body has no data); mood_p = current pleasure; last = previous chosen role.

NPC action queue (Py world/life_agents.py — the "stepper"):
~~~
actors = alive people in the active settlement, not in a military squad, having plan.busy_until
          (Python also capped at MAX_PEOPLE = 4: drop that cap)
loop until step limit: ready = actors with busy_until <= clock, ordered by (busy_until, id)
   pid = first; pm = busy_until
   for attempt in 0..TRIES(3):
       req = choose(view(pid, pm, partners = all actors except self), local_minute(pm), available verbs)
       if None: break
       [optional move_via_world] if role needs another place (Work -> work place; else home): first run the
           move verb at pm; the action then starts at pm + road minutes
       outcome = judge.run(req, pm + road, commit=false)        // NPC actions never advance the world clock
       if accepted: role, minutes = road + cost.minutes; break
       refused.insert(verb)
   plan.busy_until = pm + max(minutes, MIN_MINUTES 30); if role: plan.goal = role, plan.where = Work|Home
~~~
A person lagging behind the clock acts several times in a row. Optional: shift start used in the view is moved
earlier by the road time to work (so the person leaves home in time): lead = road * 1440 // day_minutes;
unchanged if lead + length >= 1440 or road >= day_minutes. Wake time moves with the shift start.

### 3.11 Relationships (Py person/ties.py, tie_rules.py, appraisal.py)

Start tie from a relation kind (data, [own]): mother (70,70), father (60,65), brother (50,55), sister (55,55),
grandmother (60,70), grandfather (55,65), husband (75,70), partner (70,65), son (80,70), daughter (80,70),
cousin (30,35), friend (50,50), colleague (15,20), boss (10,20), neighbour (5,10), landlord (0,10),
acquaintance (0,0); unknown -> (0,0).
Talk rule: verb talk -> close +2, trust +1 to both directions, but only if the tie changed >= 60 min ago (gap);
a missing tie always gets the delta.
shift(tie, dc, dt, m): clamp to -100..100; if the actual change is (0,0) last_m is not touched; other keys kept.

Sparse scales: missing = base (0). Ranges: fear 0..100, respect -100..100, grudge 0..100, debt -100..100
(debt > 0: A thinks B owes A). Half-lives in local days [OWNER]: fear 7, respect 90, grudge 30; close, trust,
debt do not decay. Lazy value:
~~~
scale_at(tie, s, now, base, day_min=1440):
   v, m = tie[s], tie[s+"_m"] (fallback last_m); if no half or now <= m or v == base: v
   else clamp(round(base + (v - base) * 0.5^((now - m) / (half * day_min))))
shift_scale(book, a, b, s, delta, now, base): d = clamp(round(delta), -MAX_STEP 30, 30);
   cur = scale_at; new = clamp(cur + d); if new == cur and tie existed: no-op
   else store; anchor = now (close/trust -> last_m)
decay(book, now): drop sparse scales whose value at now is 0 with base 0; value and anchor of the others stay,
   scale_at reads them lazily [NEW] (DECISIONS 60)
~~~
Base per pair can come from kinship (society.kin).

Deed rules (CiF / Prom Week structure, McCoy et al. 2011): RULES[deed][role] -> deltas [OWNER]:

| deed | victim | beneficiary | witness |
|---|---|---|---|
| helped | | close+4 trust+4 debt-3 | respect+2 |
| pulled_out | | close+10 trust+10 debt-10 | respect+5 trust+2 |
| saved | | close+15 trust+15 debt-20 respect+5 | respect+8 |
| gift | | close+5 debt-5 | respect+1 |
| lent | | trust+2 debt-10 | |
| repaid | | trust+8 debt+10 | respect+2 |
| not_repaid | trust-12 grudge+10 | | respect-4 trust-3 |
| insulted | close-6 grudge+10 respect-4 | | respect-3 |
| struck | close-10 trust-8 grudge+15 fear+10 | | fear+4 respect-2 |
| betrayed | close-25 trust-30 grudge+25 | | trust-15 respect-10 |
| order_losses | trust-10 grudge+8 respect-5 | | trust-5 |
| shared_danger | close+6 trust+4 | close+6 trust+4 | close+2 |
| lie_exposed | trust-20 grudge+8 | | trust-10 respect-5 |
| ignored_request | close-4 trust-3 grudge+4 | | |
| threatened | fear+12 grudge+6 trust-5 | | fear+3 |
| spared | | debt-15 fear+5 grudge-10 | respect+3 |

apply_perceived(book, observer, deed, role, now): if observer not in perceived_by -> unchanged.
k = clamp01(scale). Targets: deed.with minus observer (shared_danger) else [actor] if actor != observer.
For each target and scale in rule: d = round(delta * k); if d != 0: shift_scale(observer -> target).
Invariant: world truth never enters; the actor field is the observer's belief (misperception yields misplaced
grudges).

### 3.12 Obligations (Py person/obligations.py)

Store {items, next}; ids sequential. add(kind, debtor, creditor, what, due, made, amount >= 1,
witnesses minus parties, terms); errors: debtor == creditor, due < made, amount <= 0.
pay(id, amount): only Open; 0 < amount <= remaining; effects debtor -> creditor of cash or good;
state Done when fully paid. fulfil -> Done; forgive -> Forgiven.
due_events(now): for Open, now > due, not reported: ObligationBroken{id, type, debtor, creditor, what,
owed = amount - paid, share_unpaid = round3(owed/amount), overdue_min = now - due, witnesses}.
mark_reported; break_overdue -> state Broken + reported. These events feed tie rule not_repaid (creditor as
victim) and law (claims with witnesses).
Test: debt 100 due 1000, pay 25, at 1060 -> owed 75, share 0.75, overdue 60, witnesses [c] (c, a given; a is
debtor, removed). At exactly 1000 -> no event (strictly now > due).

### 3.13 Household (Py person/household.py)

members = everyone with the same residence, sorted; no residence -> [pid].
Head: EldestMan = eldest adult (age >= adult_age) male, falls back to eldest; Eldest; TopEarner (max income).
Ties -> smaller id. Dependents: age < adult_age or no income. Duties by group: child (< adult_age), old
(>= old_age), else by sex. Default norms [OWNER, historical analogue: undivided Russian peasant household]:
head EldestMan, budget Common, adult_age 15, old_age 60, duties m: field, firewood, repairs, carting;
f: hearth, water, livestock, children, spinning; child: watch_younger, small_chores; old: advice, watch_children.
Norms should come from culture (society) [NEW].
Test: f(40,m,100), m(38,f,300), k(8,f), g(70,f) -> members [f,g,k,m], head f; top_earner m; eldest g;
dependents [g,k]; k duties = child list.

### 3.14 Languages (Py person/languages.py)

Native: birth language (explicit or language of birth province). Places lived: moved before CRITICAL_AGE 12
(Johnson & Newport 1989, Cognitive Psychology 21:60-99: native-like if arrived before ~7, declining to ~15)
and stayed >= 1 year -> Native; else by years: >= 5 Fluent, >= 1 Daily, > 0 Words [OWNER].
Job language: >= 10 years Fluent, >= 2 Daily, > 0 Words. Kin language: raised by a speaker -> Fluent (heritage
speaker), spouse/kin otherwise -> Daily. Keep the best level per language. Accent = native language for every
non-native entry. Output order: level, native first, lang id. Explicit override list wins.

### 3.15 Literacy (Py person/literacy.py)

Era from the tech tree: no "writing" -> None; school (society flag or tech_k >= 5 industrial) -> School (only if
writing known or tree empty); "printing" -> Print; else Script.
Share able to write, by era and class [refs: Harris 1989 "Ancient Literacy"; Cressy 1980 signatures England
1600-1640; OWID/UNESCO]: none 0/0/0; script elite 0.6 middle 0.15 common 0.02; print 0.95/0.6/0.15; school
1.0/0.98/0.9. READ_OVER_WRITE = 1.5 (Schofield 1968: more readers than signers) [OWNER].
~~~
literate(person, era, seed): era None -> 0; age known and < 7 -> 0; writer occupation or school_years >= 4 -> 3;
   s = share(era, class); u = det_unit(seed, "literacy", pid)
   u < s -> 3; u < min(1, 1.5 s) or school_years >= 2 -> 2; school_years == 1 -> 1; else 0
can_read(text kind, lux, literacy, langs): READ_LUX sign 3, book 30, document 30, letter 50, note 50;
   needed level sign 1, others 2; language must be known
can_write: body allows writing (species), literacy 3, a writing tool (quill, pencil, pen, charcoal, stylus,
   brush, chalk), a free hand
letter(sender, to, facts, sent, travel_min) -> arrives = sent + travel; item at transport:post
text item masses: sign 5 kg medium, book 0.5 small, document/letter 0.01 small, note 0.002 tiny
~~~
Writer occupations (Py WRITER_JOBS): scribe, clerk/official, teacher, priest, merchant, doctor, accountant,
secretary, lawyer, journalist, librarian, student, scholar, engineer, translator -> occupation flag literate.
Text content in Rust is a list of fact ids (knowledge subsystem), never prose.

---------------------------------------------------------------------------------------------------------------

## 4. Public API

~~~rust
// ---- mind
fn traits_of(seed: u64, pid: PersonId) -> Traits;
fn notable_traits(t: &Traits) -> Vec<(Trait, Side)>;
fn temper(seed, pid) -> Temper;
fn skill_sheet(seed, pid, occ: Option<OccupationId>, years: Option<f32>, learned: &BTreeMap<Skill,u8>) -> SkillSheet;
fn mark_success(mind: &mut MindState, s: Skill);
fn grow_on_sleep(mind: &mut MindState, sheet: &SkillSheet, dice: &mut impl Dice) -> Vec<(Skill, u8)>;
fn mood_at(mind: &MindState, temper: Temper, now: Minute) -> (i16, i16);
fn stress_at(mind: &MindState, now: Minute) -> i16;
fn apply_mood(mind: &mut MindState, temper: Temper, now: Minute, dp: i16, da: i16, dstress: i16);
fn appraise(e: Emotion, strength: u8) -> Result<Appraisal, MindError>;
fn remember(mind: &mut MindState, ev: MemoryEvent, now: Minute);
fn recall(mind: &MindState, now: Minute, k: usize) -> Vec<MemoryEvent>;
fn fear_intensity(actor, events: &[PerceivedMoraleEvent], traits: &Traits, stress: i16, cohesion: f32) -> Result<f32,_>;
fn calm(fear: f32, minutes: i64) -> f32;
fn rally(leader, hearers: &[Hearer], degree: i8) -> BTreeMap<PersonId, f32>;

// ---- person economy
fn plan_verb(verb: VerbId, args: &VerbArgs, econ: &Econ, ref_income: Money, day: LocalDay) -> Result<VerbPlan,_>;
fn is_open(kind: OpenKind, minute: u32, day_minutes: u32, job: Option<&Job>, day: LocalDay, cal: &Calendar) -> bool;
fn finish_verb(plan: &VerbPlan, degree: Option<i8>, stock: &Stock) -> VerbOutcome;  // minutes, uses, gives, money, needs, mood
fn settle_income(dues: &mut Vec<Due>, day) -> Vec<(IncomeKind, Money)>;
fn rent_owed(home: &Home, day) -> Money;
fn pay_due(job: &Job, day) -> Vec<Effect>;  fn advance_pay(job: &mut Job, day);
fn attendance(job: &mut Job, arrived: Option<u16>, workday: bool, cfg: &WorkCfg) -> Vec<WorkEvent>;
fn boss_of(jobs: &JobBook, p) -> Option<PersonId>; fn command_power(jobs, boss, sub) -> u8;
fn household_of(pid, residence, people, norms) -> Household;
fn price_at(..) -> Quote; fn haggle(..) -> HaggleResult; fn steal(..) -> StealResult; fn transfer(..) -> Result<[Effect;2],_>;
// ---- obligations
impl ObligationStore { fn add(..) -> ObligationId; fn pay(..) -> Vec<Effect>; fn fulfil; fn forgive;
                       fn open_of(pid); fn due_events(now) -> Vec<ObligationBroken>; fn break_overdue(now) }
// ---- gear
fn weapon_of(inv: &Inventory, pid, weapons: &WeaponTable) -> Result<WeaponChoice, GearError>;
fn armor_layers(inv, pid, armor: &ArmorTable) -> BTreeMap<BodyPart, Vec<ArmorKey>>;
fn gear_mass(inv, pid) -> f32; fn hands_busy(inv, pid) -> u8; fn clothing_of(inv, pid) -> Clothing;
fn floats_of(inv, pid, rho) -> f32; fn persons_afloat(n: f32) -> u32; fn light_sources(inv, place, present) -> Vec<Light>;
fn visible_gear(inv, pid, lux) -> Vec<(Slot, SpecId, SizeClass)>;     // perception filter
fn gear_by_tech(known: &TechSet, prices: Option<&Prices>) -> BTreeMap<SpecId, (ItemKind, Option<f32>)>;
// ---- social
fn start_tie(relation: RelationKind, m) -> Tie;
fn tie_value(book: &TieBook, a, b, s: TieScale, now, base, day_min) -> i8;
fn shift_scale(book: &mut TieBook, a, b, s, delta, now, base, day_min) -> i8;   // actual change
fn apply_perceived(book: &mut TieBook, observer, deed: &PerceivedDeed, role: TieRole, now, bases, day_min);
fn decay_ties(book: &mut TieBook, now, bases, day_min);
fn langs_of(bio: &LangBio, ctx: &dyn LangCtx) -> Vec<LangSkill>;
fn literacy_of(p: &LitPerson, era: WritingEra, seed) -> Literacy; fn can_read(..) -> Result<(), ReadRefusal>;

// ---- agency
fn schedule_window(std_minute: u16, shift: Option<(u16,u16)>, workday: bool) -> RoleScores;
fn scores(view: &AgentView, local_minute: u32) -> RoleScores;
fn choose(view: &AgentView, local_minute: u32, verbs: &BTreeMap<VerbId, Role>) -> Option<ActionRequest>;
fn action_menu(world: &World, pid) -> ActionMenu;                  // [NEW] verbs available + their plans
trait Controller { fn decide(&mut self, obs: &Observation, menu: &ActionMenu) -> Decision; }  // [NEW]
enum Decision { Act(ActionRequest), Defer /* use built-in utility brain */, Wait(u32 /*minutes*/) }
fn step_people(world: &mut World, limit: usize) -> usize;          // the NPC queue (3.10)
~~~

Events emitted (to the world event log): SkillGained{pid, skill, gain}, MoodChanged{pid, dp, da, dstress}
[NEW explicit], Memory{pid, ev}, ActionChosen{pid, verb, target, pm}, ActionRefused{pid, verb, law},
Wage{from, to, amount}, RentPaid, IncomeSettled, Late/Absent/Displeasure/Deduction/Warning/Fired,
ObligationBroken, TieChanged{a, b, scale, delta, cause}, Transfer{from, to, what, amount}, Theft{ok, detected},
FearChanged [NEW].

Effect record shared with the world: Effect { who: Party, what: Money | Thing(GoodId) | Mood(Axis) | Skill(Skill) |
Need(NeedKey) | Tie, key, delta }. All money/goods effects come in balanced pairs (conservation).

---------------------------------------------------------------------------------------------------------------

## 5. Dependencies and cross-cutting needs

- core/clock: world minute, local day, local minute, day_minutes per planet, calendar week offset (single source,
  see bug 7.1).
- RNG: det_u64 keyed streams (3.0); physics dice source for growth rolls and contests.
- physics checks: skill check degrees (3..-4), persuade (social), stealth_vs_attention contest, fear save,
  WEAPONS / ARMOR tables (fist row mandatory), FREE_ATTEMPTS = 3.
- body: sleep state (asleep, since), last food/drink minutes, exhausted condition 0..5, needs effects (kcal, ml,
  sleep, met_min), arousal/fear state, lethality of wounds, species can("write"), body timing DRAW_S.
- judge/laws: accepts/refuses ActionRequest; resource law order (3.6); NPC actions run with commit=false and
  never advance the clock.
- space: who is at a place, item registry locations, road minutes between places, move verb, lux at place.
- society: settlement prices (grain = 1 relative unit), median income [NEW], tech tree known nodes and tech_k,
  kinship base ties, group cohesion, culture household norms, occupation demand, polity languages per province.
- perception/witness: perceived_by lists for deeds; morale events per perceiver.
- knowledge: AgentPort (what an agent is allowed to know) -> Observation for Controllers; text payload facts.
- Event log / ledger: all effects and events above, ordered by (minute, sequence).
- IDs: stable PersonId/ItemId/PlaceId; obligation ids sequential per store.

---------------------------------------------------------------------------------------------------------------

## 6. Invariants and tests worth porting

Mind
- len(SKILLS) == 17; BASE covers all; every occupation has 4..6 unique valid skills.
- quick sheet deterministic in (seed, pid, occ); occupation skills in 30..70 (no tenure); non-occupation = BASE
  (e.g. nurse lockpicking == 1); different seeds give different sheets; unknown occupation == none == DEFAULT.
- tenure: monotone non-decreasing in years (0, .5, 1, 2, 3.5, 5, 8, 12, 20, 40, 80) for every skill; never above
  SKILL_MAX; occupation skill <= 90 at 1e6 years; 30 people at 5 years have more than one distinct melee value;
  years None == old sheet; years < 0 -> error.
- learned overrides derived; unknown learned skill -> error. Marks unique & sorted.
- decay(500, 0, 480, 480) = 250; decay(500, 100, 960, 480) = 200; decay(-300, 0, 0, 60) = -300.
- reading mood 50 times does not change the value or anchor.
- shift({m0, p900, a0}, base 0, now 0, +500, -50) = {0, 1000, -50}; then at 480 with dp -100 -> {480, 400, -25}.
- temper in ranges; fresh mood = temper at now.
- stress: add 800 -> at 1440 = 400; +5000 -> 1000; -5000 -> 0.
- appraise(joy, 5) = (100, 50, 0); appraise(fear, 10) = (-320, 300, 160); unknown emotion / strength 11 -> error.
- two distress(10) shifts from 0 push p below -300.
- weight(0,0,0)=1, weight(1000,1000,1000)=10. Memory cap: 32 weight-1 events m=0..31 at now 100, add weight 9
  event m=50 -> len 32, m=0 dropped, recall(1) returns the weight-9 one. Recency: two weight-5 events at m=0 and
  m=6000, now 6000 -> order [new, old].
- traits deterministic, 0..100, big5 keys; each loading row sum of squares <= 1; 400 people mean panic in 46..54;
  share(talk 50) = 0.5, share(talk 70) > 0.97.
- morale cases listed in 3.4; perceiver mismatch -> error; nervy (panic 70) > base; cohesion 1.0 < base.

Person
- meal_price(9000) = 13; meal_price(10) = 1; share(1000,330)=330; share(1000,0)=0; negative/float -> error.
- rent: paid_to 10, rent 300: day 9 -> 0, day 10 -> 300; after pay_rent paid_to 40; rent 0 -> 0.
- settle: due day 5 amount 100: day 4 nothing; day 5 pays once and moves to 35; day 70 pays 3 times -> day 95.
- names({egg 2, water 1}) = (water, egg, egg); lacking({egg 1}, (egg, egg, water)) = (water, egg).
- start_things(keys, keys, phone): keys 2, portion 2.
- groceries price = 3 * meal_price.
- shift 24h day is 480 min long; 48h day doubles both ends. 5 workdays in any 7 consecutive days.
- timed(60, d): 3->45, 2->54, 1->60, -1->75, -2->90, -3->90, -4->60, None->60; degree 0 -> error.
- plan buy groceries x2 -> money 6*meal, gives {groceries 2}; eat out -> 3*meal, cafe, no uses; pay at day 10
  -> 300; sleep 420 -> needs sleep 420; invalid args (pay too early, unknown good, count 0, sleep 10, bad where)
  -> errors. Shop closed at 60, open at 600; shift open 500 on workday, closed on rest day and at 1000.
- work, obligations, household, languages, literacy, exchange, gear tests: values given in sections 3.7-3.15.
  Literacy: unknown age equals the adult result; age 5 -> 0 even for a scribe; elite writers > common writers
  under print era over 400 people. Languages: born province 1 -> [L1 native]; moved at 5 for 3 years -> L2
  native; moved at 30 for 6 years -> L2 fluent with accent L1, L1 listed first; job L3 3 years -> daily;
  raised by L2 kin -> fluent; override [x native, y words] -> order [x, y], y accent x.
- ties: start anchor points mother 70, friend 50, boss 10, landlord 0; float delta -> error; clamp at 99+10 ->
  100 with actual change 1; zero actual change keeps last_m. talk rule gap 60: change at 100, call at 159 -> 0,
  at 160 -> (2,1). Sparse: fear +10 creates a->b only; grudge +500 limited to 30; fear -20 from 0 -> 0;
  fear 20 decays to 10 after 7 days. apply_perceived: non-perceiving observer -> book unchanged; victim of struck
  gets grudge > 0 toward actor and no reverse tie; shared_danger among a,b,c perceived by a -> a has ties to b and c.
- gear: nothing carried -> fist reach 0.7; no weapons table -> error; knife in hand beats sword in sheath; sword
  in sheath beats axe on back (reach 1.4 from physics row); axe without physics row -> needs_physics_kind and
  reach 0.7 + 0.8 = 1.5; mail+gambeson worn: chest [mail, gambeson], left_leg gambeson, helmet in bag not
  counted; sword+spear+candle mass 4.58, hands busy 2 (spear), visible at 100 lux [spear, sword], at 0 lux none;
  light sources ordered by item id, unlit torch excluded.

Agency
- 50 workdays in 70 days for any seed; days[0..7] == days[7..14].
- workday with job days [6]: true exactly on weekday 6.
- shift_of([9,17]) = (540,1020); (540,1026) kept; [22,6] = (1320,360); None/equal -> None.
- to_std(0,1440)=0; (1439,1440)=1439; (1500,3000)=720.
- shift (540,1026): wake 450; 449 and (450-540) mod 1440 are sleep; one minute earlier is not; 450 -> {wash, eat};
  600 -> {work}; 783 -> {eat} (mid shift); 600 off-day -> {rest, talk}; 1100 -> {eat} (supper); 800 no job -> {eat}.
- SLEEP_MIN = 540. urgency(None)=0, (180,360)=250, (360,360)=1000, (9999,360)=1000.
- choose is pure and deterministic (20 repeats equal, input untouched); default view at 600 -> work.
  (default view: seed 7, pm 1000, day 1440, workday, shift (540,1026), awake/food/drink 60, mood 0, partners 2.)
- at 100 -> sleep; food 400 -> eat; drink 300 at 100 -> drink; awake 1300 at 600 -> sleep.
- food 30 at 783 -> rest; food 300 at 783 -> eat.
- off-day leisure over pm 0..39 yields both rest and talk, talk always with target in partners; no partners ->
  always rest.
- sad -301 -> rest 400; off-day talk 800; -300 -> rest 100.
- food 300 at 450 -> eat; with last eat -> wash; last wash -> eat; work refused -> rest; empty verbs -> None;
  only rest refused -> None. No shift -> never work. Unknown role -> error.

---------------------------------------------------------------------------------------------------------------

## 7. Known bugs / inconsistencies in Python and Rust resolution

7.1 Two calendars. agency.schedule.workday uses week offset sha256("week|seed")[:4] % 7, while
    person.jobs.is_workday (used by verbs.is_open("shift") -> the law that allows "work") uses
    sha256(repr(seed) 0x1F repr("week"))[:8] % 7. On most seeds they disagree, so NPCs choose "work" on days the
    law says the shift is closed (refused, retried) and skip work on days it is open. Rust: one Calendar in the
    clock subsystem; both choice and law read it.
7.2 Shift units. jobs.shift_of stores the shift in LOCAL minutes (scaled to day_minutes), but schedule.shift_of
    treats it as standard minutes and only mods by 1440: wrong on any planet with day != 1440 min. It also reads
    any pair <= 24 as hours, which misreads a real local shift like [0, 20]. Rust: Shift is always local minutes;
    the view converts with to_std; hours-vs-minutes guessing is removed (typed input).
7.3 Overnight shifts: schedule accepts them, work.make_job rejects end <= start, jobs.on_shift uses
    start <= minute < end (breaks overnight). Rust: circular interval everywhere.
7.4 Job.days type confusion: econ.job.days is an int (5) in jobs/work, but schedule.workday expects a list of
    weekday indices (int silently falls back to the default 0..5). Rust: WeekMask.
7.5 Two income mechanisms: money.settle over econ.due vs work.pay_due/advance_pay (employer pays). The first
    creates money from nothing. Rust: only employer-paid wages with conservation; pensions/stipends are paid by an
    Org (state treasury) [NEW].
7.6 Prices are shares of the heroine's income (book-specific, and zero if there is no heroine). Rust: settlement
    reference income.
7.7 Mood/stress anchors use world.clock, but NPC actions happen at personal minute pm (which can lag the
    clock): decay is computed from the wrong time and multiple lagging actions anchor at the same minute.
    Rust: apply effects at the action's own minute.
7.8 Float rounding: round-half-even on binary floats in appraise/decay (e.g. 0.59*50). Rust: integer emotion
    table (3.3).
7.9 Morale threat() reads a private "_traits" key smuggled into event dicts. Rust: pass traits explicitly.
7.10 life_agents caps acting people at MAX_PEOPLE = 4 in a settlement; everyone else is frozen. Rust: no cap;
    use a priority queue keyed (busy_until, id) and a per-tick budget.
7.11 Only 7 of 10 verbs are selectable (cook, buy, pay never chosen), so NPCs that run out of portions keep
    choosing eat and being refused, and never pay rent. Rust: action menu + simple planner (8.2).
7.12 Test environment: sim/mind/tests/test_skills_tenure.py fails to import in a clean env (sim.world ->
    sim.society.kin imports networkx). Not a logic bug; in Rust keep mind tests independent of world crates.
    All other tests in the four packages pass (mind 30/31, person 86, agency 18, agents 2).
7.13 Agent stub (sim/agents) raises NotImplementedError: no external control exists yet. Rust: Controller trait.
7.14 exchange.price_at: markup factor (0.5 + 0.5*edge) is 0 when the buyer is 100 points better, so ask == fair;
    floor is 0.85 fair regardless of skill — keep, but document. haggle's first offer is always the floor
    (cost 100), which a persuade check rarely passes: harmless but wasteful.
7.15 households: dependents include the head if the head has no income; EldestMan ignores age when no adult
    man exists. Keep semantics; flag in docs.
7.16 Hash-key type sensitivity: mind.skills.unit hashes the Python type name, so seed 7 and seed "7" give
    different people; jobs.h hashes repr. Rust: typed keys only.

---------------------------------------------------------------------------------------------------------------

## 8. Improvements for the Rust design

8.1 One Person aggregate [NEW]: Person { id, body_ref, mind: MindState, econ: Econ { wallet, stock, home, job_ref,
    dues }, ties (in a world TieBook), plan: Plan, langs, literacy, controller: ControllerKind }. Everything
    derived (traits, temper, skill sheet) is computed on demand with a small memo cache keyed (seed, pid).
8.2 Needs-to-goals planner [NEW]: when the chosen role cannot be satisfied directly, expand one level:
    Eat -> (has portion? eat : has groceries? cook : cash & shop open? buy groceries : eat out?);
    Drink -> water source; Housing -> pay_rent when rent_owed > 0 (urgency ramps from 0 at due day to 1000 at
    due + 7 days); Hygiene -> wash. Deterministic, bounded depth 2, ties by det hash. Keeps Radiant/Utility core.
8.3 More needs [NEW]: hygiene (minutes since wash, limit ~1440), social (minutes since talk, limit ~720, scaled by
    talk trait share), fun/rest from stress level; all quadratic curves like 3.10.
8.4 Personality in choice [NEW]: multiply talk score by (0.5 + share(talk)), rest by (1 + stress/1000), work by
    (0.75 + 0.5*share(obedience)); keep off by default for Python parity (config flag).
8.5 Fear inside mind [NEW]: FearAnchor with half-life 10 min; fear >= threshold produces a Flee role with score
    = highest score of the other roles + 10 * fear [NEW] (DECISIONS 29; was 10 * fear alone): in the
    NPC loop, that is outside scenes, it comes before the schedule, every need and the mood.
    [NEW] (DECISIONS 29) Outside scenes: when a hazard of the daily pass raises an NPC's fear to the threshold or above,
    it breaks off the current action at that minute and wakes, if it has somewhere to run: its standing home, else the
    home of whoever took it in, else the nearest outdoor place. Without that the fear, halving every 10 min, would be
    gone before the next decision: a panic of 90 falls below the flee threshold (60) after about 6 minutes.
    [NEW] In a scene no roles are scored and the flee threshold is not read. The stored fear only sets the fear state a
    person enters with (Panic from 90), and of these states only Panic leads to flight:
    - in a fight it forces the flight of a fighter who is able, after the stronger causes (s10 5.4);
    - outside a fight a person without a controller flees a fire or steps away from its heat, if the scene offers that;
      from anything else they do not flee (open: requests/we-world.md);
    - the scripted controller `NpcPolicy` (we-world) adds its weight `flee` to the Leave and Retreat rows, and only
      while the menu has an enemy; there severe pain counts as Panic does.
8.6 Controller port [NEW]: Observation = knowledge-filtered view (own body sensations, visible people with
    visible_gear, place, time of day, own wallet/stock, own ties, recall top-k memories) and ActionMenu = list of
    {verb, role, target candidates, VerbPlan (minutes, cost, opens)} filtered by the resource law pre-check. An
    external controller (scripted AI, RL, human, network) returns a Decision; Defer falls back to choose().
    The engine never blocks on a controller: a tick budget/timeout yields Defer.
8.7 Conservation ledger [NEW]: every money/goods move is a double-entry transfer between Parties; the engine
    asserts total cash per currency is constant except at explicit mint/burn (treasury).
8.8 Data-driven tables: occupations, verbs, gear catalog, tie start/rules, emotions, literacy shares, household
    norms in RON files under data/ embedded via include_str! with a config override path; every [OWNER] constant
    lives in one MindPersonConfig struct (serde), no global mutable OWNER dicts.
8.9 Integer time & lazy values everywhere (mood, stress, ties, fear) with a single generic
    LazyDecay { anchor_m, value, base, half_min } helper and one rounding rule.
8.10 Skill decay [NEW, optional]: unused learned skill above derived level decays with half-life 5 years toward
    the derived level (off by default).
8.11 Determinism contract: all functions pure over (state, seed, minute); no iteration over hash maps
    (BTreeMap only); every random draw named by (domain, ids, minute/day).

---------------------------------------------------------------------------------------------------------------

## Dropped (not specified)

- mind.tables.SKILL_TITLES: Russian skill names for an LLM character card.
- mind.skills.word / SKILL_WORDS strings: prose labels (kept only as SkillTier enum).
- mind.traits.WORDS / trait_words: Russian self-description adjectives for the LLM prompt (kept as notable_traits).
- person.jobs.CONTACT_JOBS, HERO_PLACE, start_econ hero path: heroine-relative job/income table (book canon).
- tie START keyed by relation strings to the heroine: kept generically as relation kinds.
- all "golden" vs "full mode" switches (modes.on), REGISTER/OWNER/proposed approval bookkeeping.
- sim.agents.AgentInterface stub (replaced by Controller trait); AgentPort internals belong to knowledge.
- Russian error strings and reason texts (replaced by typed error enums).
