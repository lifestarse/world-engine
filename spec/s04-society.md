# s04 - Society: political map, states, history, kinship, groups

Reverse-engineered from the Python engine package `sim/society` (read-only source:
`/mnt/C/Users/user/claude translator tool/books/ryu-an/engine/sim/society`). Target: a pure, deterministic Rust world engine.

## 0. Coverage status of this document  (READ FIRST)

SCOPE REPORT: task not completed. The package is 42 modules / about 310 000 characters plus 13 test files; it contains five
independent sub-problems and did not fit one agent context. This file is complete and final for the parts marked DONE and
contains only an inventory for the parts marked PENDING.

| part | modules | status |
|---|---|---|
| A. Continuous state history (proto6-2) | hist_base, hist_state, hist_demo, hist_politics, hist_model, hist_bridge, history, HISTORY.md, tests/test_history.py, tests/history_cases.{py,json} | DONE (read in full) |
| B. Political map + block simulator | polity_base, polity_geo, polity_sim, polity_events, polity_world, polity_queries, polity_people, polity | DONE for code (read in full); tests/test_polity.py and tests/test_polity_fixes.py NOT read |
| K. Kinship graph, groups | kin, groups, tests/test_kin.py, tests/test_groups.py | DONE (read in full) |
| C. Civilisation chronicle and knowledge tree | chronicle (474 lines), tree (338 lines), civ_link (140 lines), civilization (re-export) | PENDING - only the interface used by part A is recorded (5.2) |
| D. Sides, status, law | status (171), sides (134), law (103) + tests test_status, test_status_banner, test_sides, test_law | PENDING |
| E. Muster, command, engagement, allocation, social scene helpers | muster (155), command (92), engagement (40), engagement_link (40), allocation (59), group_social (78), scene_social (104) + tests test_muster, test_command, test_scene_social | PENDING |
| F. Service facade and first home | service (42), service_common (69), service_home (183), service_map (231), service_place (143), first_home (163) + tests/test_service.py | PENDING (likely partly glue; must be checked for hidden mechanics: where a person is born, home/household generation) |

Sub-tasks that remain (each fits one agent; all are read-only over the listed files and should append a part to this file in the
same format - data model, algorithms with exact constants, API, tests, bugs):
1. Part C: read chronicle.py, tree.py, civ_link.py in full. Must return: the knowledge-tree node table (tracks, tiers, needs,
   costs), rung/bio-rung ladders and masks, Chronicle struct and simulate() frame loop, fade/legacy/gifts/colonies, civ_state,
   profile, tech_of_rung mapping rung -> tech tier, constants DT_*, FRAME_YEARS, RUIN_EPOCHS, MAX_COLONIES, ALLEE, DOOM_YEARS etc.
   About 52 kB of source; depends on life (BIO_EPOCH, biosphere) and planet resources. Largest remaining piece.
2. Part D: status.py, sides.py, law.py + 4 tests (about 35 kB). Depends on sim/contracts/social.py (SideSpec, SideSign,
   SideRelation, CaptiveStatus, SIGN_KINDS, SIGHT_STEPS, HEAR_LEVELS).
3. Part E: muster.py, command.py, engagement*.py, allocation.py, group_social.py, scene_social.py + 3 tests (about 38 kB).
   Depends on contracts.social (Order, ORDER_TARGETS) and on parts K and D.
4. Part F: service*.py, first_home.py + test_service.py (about 61 kB). Depends on parts B and C; decide what is engine API
   (political_map, place lookup, home generation) and what is LLM/prose glue to drop.
5. Polity tests: tests/test_polity.py (500 lines) and tests/test_polity_fixes.py (253 lines): extract concrete cases and the
   regressions they pin, add them to section 6.
Recommendation: run 1-4 as four parallel reader agents with this file's parts A/B/K as context for naming, then one short
merge pass over sections 4-8.

## 1. Purpose and scope

The society subsystem turns a planet with a sapient species into a populated political world and keeps it moving:
* **where people live**: habitat capacity per grid cell, settlement sites, catchments, urban share, provinces, roads, languages,
  faiths (part B.2);
* **who rules what**: states with capitals, governments, laws, taxes, treasuries, armies, stability/legitimacy, factions, rulers
  and heirs, treaties, wars, vassalage, secession, collapse, unification (part B.3-B.4, yearly, state level);
* **long-run history**: a province-level yearly model of population, treasury and internal tension (N-S-W), epidemics,
  conquest with occupation fronts, unions, collapses, secessions, truces, dynasties, faith and kinship drift, technology diffusion
  and external shocks over the 1000 years before a reference year (part A);
* **families and small groups**: kinship graph with derived relations (blood, affinity, step), starting tie strength by kin term,
  groups with units, chain of command and cohesion (part K);
* (pending) the civilisation-scale chronicle and knowledge tree that set the overall population level and technology rung
  (part C), sides/status/law (D), muster/command/engagement (E), service facade and first home (F).

Out of scope: individual bodies and minds, per-person daily schedules, perception, combat resolution (other subsystems).
The engine never generates prose; every output is typed data and typed events.

## 2-3. Data model and algorithms, by component

## A. Continuous state history ("hist", model proto6-2)

Source: hist_base.py, hist_state.py, hist_demo.py, hist_politics.py, hist_model.py, hist_bridge.py, history.py, HISTORY.md.
A yearly, province-level, fully deterministic model of the 1000 years before a reference year ("origin"). It is the most
rigorous part of the Python package and should become the *primary* political simulator of the Rust engine (see Improvements).

### A.1 Data model

~~~rust
/// Indices
type ProvId  = u32;   // 0..n   province of the political map (see part B: PolityGeo.provs)
type StateId = u32;   // 0..ns  state slot; states are never reused; initial states: sid == prov id
type EventId = u32;   // dense index into Hist.events
type Year    = i64;   // calendar year of the planet (same base as conditions.minds_from)

/// Input (built by the bridge from the map + chronicle; see A.3.10)
struct HistInput {
    e:        Vec<f64>,                   // E[p]  province capacity in "Ks/yield" units = sum(Ks of its settlements)/yield(tech at origin)
    adj:      Vec<Vec<(ProvId, f64)>>,    // sorted by neighbour id; weight = map distance units ("days"), multiply by kmd -> km
    area_km2: Vec<f64>,
    prov_of:  Vec<i32>,                   // per settlement: province or -1
    share:    Vec<f64>,                   // per settlement: Ks_i / sum Ks of its province (0 for prov -1)
    kmd:      f64,                        // km per map distance unit for the origin tech
    reach_km: [f64; 7],                   // per tech tier (TECHS[t].reach_km)
    near_km:  Map<(ProvId,ProvId), f64>,  // great-circle arc between the two closest settlements of adjacent provinces
    yields:   [f64; 7],                   // TECHS[t].yield
    armies:   [f64; 7],                   // TECHS[t].army (mobilisable share)
    seed:     u64, start: Year, origin: Year,   // origin - start == WINDOW == 1000
    tech0:    usize,                      // tech tier index at start
    changes:  Vec<(Year, usize)>,         // sorted (year, new tech tier) inside (start, origin]
    shocks:   Vec<(Year, ShockKind)>,     // sorted external shocks inside (start, origin]; kinds: Climate, MassExtinction
    series:   Vec<f64>,                   // chronicle fill s(t) for every year start..=origin (len = origin-start+1), clamped >= 1e-9
}

/// Per-province state (struct-of-arrays, all f64 / i64)
struct Provinces {
    p:        Vec<f64>,   // people (absolute, same unit as civ_base * E)
    s_p:      Vec<f64>,   // treasury S (dimensionless, Turchin units)
    w_p:      Vec<f64>,   // internal warfare / tension W
    imm:      Vec<f64>,   // immune share 0..1
    a_prev:   Vec<f64>,   // attack rate of last year's outbreak (0 if none)
    plague_ev:Vec<i64>,   // EventId of last plague event or -1
    fam:      Vec<bool>,  // famine flag (N > K)
    owner:    Vec<i64>,   // StateId
    coh:      Vec<f64>,   // cohesion 0..1
    acq:      Vec<i64>,   // EventId of the acquisition event (take/join/birth:*) or -1 if founder province
    fa:       Vec<i64>,   // faith id
    kin:      Vec<i64>,   // kinship system 0..kin_kinds-1
    tk:       Vec<i64>,   // tech tier index
    occ:      Vec<i64>,   // occupying StateId or -1
    front:    Vec<i64>,   // number of settlements already fallen to occ (0..m_p)
    war_loss: Vec<f64>,   // share of people lost to war this year (reset yearly)
    shock:    Vec<f64>,   // share lost to chronicle shock this year (reset yearly)
    base:     Vec<f64>,   // derived capacity base (A.3.3)
}

/// Per-state (STATE_FIELDS; default in brackets)
struct States {
    alive: Vec<bool>[false], cap: Vec<i64>[-1], faith: [-1], house: [-1], ruler_age: [0],
    level: Vec<i64>[1],       // government level 1..5
    law:   Vec<i64>[0],       // succession law 0..3
    founded: [0], ended: [NOEND = i64::MIN], founder: [-1],          // founder = founding province
    p_s: f64[0], s_s: f64[0], w_s: f64[0],                           // aggregates written by demo
    war_cost: f64[0], crisis: f64[0],
    was_zero: bool[false], was_hi: bool[false],                      // edge detectors for bankrupt / unrest
    last_b: i64[-1], last_u: i64[-1],                                // EventId of last bankrupt / unrest event
    war_t: i64[-1], war_ev: i64[-1],                                 // current war target state and its "war" EventId
    tr_with: i64[-1], tr_until: i64[-1],                             // truce partner (parent) and first year without truce
    mem: Vec<BTreeSet<ProvId>>,                                      // member provinces
    end_cause: Map<StateId, EndCause>,                               // Conquered | Union
}

struct HistEvent { id: EventId, year: Year, kind: EventKind, prov: Option<ProvId>, state: Option<StateId>, causes: Vec<Cause> }
enum EventKind { Plague, Famine, Bankrupt, Unrest, RulerDeath, HouseChange, War, Peace, Take, CapitalMoved, End,
                 Union, Join, Collapse, Revolt, BirthCollapse, BirthSecession, Level, Law, Convert, Schism, Kin, Tech,
                 ShockClimate, ShockMassExtinction }
/// Python stores causes as mixed tuple of ints (EventIds) and formatted strings ("r=1.234", "target:7", "main:army").
/// Rust: typed enum Cause { Event(EventId), Ratio(f64), Target(StateId), Main(MainCause), Coh(f64), Front(u32), ... }.
~~~

Constants: VERSION = "proto6-2"; STREAMS = ["demo","politics","rule","faith","kin","chron"] (index 0..5);
ACQ_KINDS = {take, join, birth:collapse, birth:secession}; WINDOW = 1000 years.
Field-writer discipline (WRITER table): every field may be written by exactly one module (0 demo, 1 politics, 2 rule,
3 faith, 4 kin, 5 chron), and only through apply(); a foreign write is a hard error. In Rust enforce this by ownership
(each sub-step returns an effect list typed to its own field set).

PARAMS (exact; "paper" = Turchin N-S-W equations checked against the article, "own" = modeller's choice,
"engine" = copied from the block simulator polity_events):

| name | value | origin | meaning |
|---|---|---|---|
| r0 | 0.015 | paper | growth of N |
| rho0 | 1.0 | paper | state income from population |
| c | 2.0 | paper | capacity drop per unit W |
| a | 0.01 | paper | growth of W from N^2 |
| k_max | 3.0 | paper | capacity without warfare |
| b | 0.05 | paper | decay of W |
| beta | 0.25 | paper | state spending per head |
| delta | 0.1 | paper | mortality from W |
| alpha | 0.1 | paper | suppression of W by treasury |
| K_min | 0.1 | own | floor of capacity |
| rk_h, rk_sub | 0.1, 10 | own | RK4 step (years) and sub-steps per year |
| w_init | 0.5 | own | upper bound of initial W |
| R0 | 2.5 | own | epidemic reproduction number (SIRS final-size form) |
| ifr | 0.10 | own | infection fatality |
| imm_loss | 0.025 | own | yearly loss of immunity |
| seed_p | 0.002 | own | yearly outbreak seeding chance per province |
| spread_p | 0.5 | own | transmission to neighbour |
| hops | 2 | own | infection rounds per year |
| A_min | 0.05 | own | minimum attack rate for an outbreak |
| w_ref | 0.5 | own | W at which army and cohesion halve |
| bankrupt_mult | 0.5 | own | army multiplier when S = 0 |
| def_bonus | 1.5 | own | defender advantage |
| css_k | 2 | own | contest-success exponent r^k/(1+r^k) |
| war_p | 0.03 | own | yearly chance to start a war when r >= 1 |
| peace_p | 0.10 | own | yearly chance of peace |
| war_cost | 1.0 | own | S deducted from both sides per attempt-year |
| war_dead, war_dead_mult, war_dead_cap | 0.035, 2, 0.5 | engine | war deaths (A.3.5) |
| size_free, size_pen | 8, 0.012 | engine | provinces without size penalty; cohesion penalty per extra province |
| truce_min, truce_max | 4, 15 | engine | parent/child truce length, years |
| coh_new, coh_union, coh_home | 0.2, 0.5, 0.6 | own | cohesion after conquest / union / home & newborn |
| coh_rate | 0.05 | own | relaxation speed of cohesion to target |
| faith_pen | 0.7 | own | target multiplier for foreign faith |
| union_p | 0.02 | own | yearly union chance under threat |
| sec_below, sec_p | 0.35, 0.04 | own | secession cohesion threshold and yearly risk |
| w_coll, coll_p, coll_coh | 0.25, 0.10, 0.5 | own | collapse W threshold, chance, cohesion of leaving provinces |
| kin_crisis_w | 0.05 | own | W added in a year of dynasty change |
| ruler_a, ruler_b | 0.004, 0.07 | own | ruler Gompertz mortality |
| convert, schism | 0.004, 0.0002 | own | faith conversion / schism chance per province-year |
| kin_shift, kin_kinds | 0.001, 6 | own | kinship drift chance, number of kinship kinds |
| law_risk, level_risk | 0.006, 0.010 | own | yearly chance of law change / level change |
| tech_spread | 0.12 | own | yearly chance tech spreads over an edge |
| shock_loss | 0.10 | own | population share lost per shock hit |
| faiths0 | 12 | own | initial faith count |
| copy_every, copies | 32, 3 | own | snapshot period (years) and retained count |
| A_nodes, A_round | 1001, 9 | own | attack table nodes / rounding digits |
| dec_round | 12 | own | rounding digits of the force-decay table |
| civ_base | 20.0 | engine | people per unit Ks (CIV_BASE_YIELD) |
| f0_years, f0_skip, f0_round | 2000, 1000, 9 | own | mean-fill calibration |

params_hash = blake2b-64(VERSION + json.dumps(PARAMS, sort_keys=True)) = "8c7c59cef594cb8e".
Citation: the N-S-W demographic-fiscal equations are Turchin's (Turchin 2003, *Historical Dynamics*, ch. 7 demographic-fiscal
model; Turchin & Korotayev 2006 N/S/W "population dynamics and internal warfare"); the Python docs only say "the article"
(scratch DESIGN notes) - treat the attribution as provisional. SIRS final-size relation and contest-success function are
"textbook" (Kermack-McKendrick 1927; Tullock 1980 / Hirshleifer 1989 ratio CSF).

### A.2 Random numbers (counter-based, order-independent)

~~~
M  = 2^64 - 1
C1 = 0x9E3779B97F4A7C15, C2 = 0xC2B2AE3D27D4EB4F, C3 = 0xFF51AFD7ED558CCD
mix(k, e, i):                       // all arithmetic wrapping u64
    x = k ^ (e*C1 + i*C2)
    x = (x ^ (x >> 29)) * C3
    x = (x ^ (x >> 32)) * C2
    return x ^ (x >> 29)
unit(k,e,i)  = (mix(k,e,i) >> 11) as f64 * 2^-53        // "rv": uniform [0,1)
pick(k,e,i,m)= (mix(k,e,i) >> 8) % m                    // integer draw
yearly keys:  K[s] = h64("history", seed, "L1", year, STREAMS[s])   for s in 0..6
init key:     k0   = h64("history", seed, "L1", start, "init")
~~~
k = stream key, e = entity id (province id or state id), i = channel number. h64 is the core subsystem's 64-bit keyed
hash over a tuple of values (see s-core spec; in Python sim.core.h64). Because every draw is addressed by
(key, entity, channel), no draw depends on iteration order. Channels used:

| stream | entity | ch | use |
|---|---|---|---|
| init | prov | 1 | initial faith = mix % faiths0 (note: plain modulo, no shift) |
| init | prov | 2 | initial kin = mix % kin_kinds |
| init | prov | 3 | initial ruler age = 20 + mix % 40 |
| init | prov | 4 | initial W = unit * w_init |
| demo | prov | 0 | plague seeding |
| demo | prov | 1+j | plague spread, hop j (0-based) |
| kin | state | 0 | ruler death |
| kin | state | 1 | same-house succession: (mix>>8)%100 < 70 + 20*law |
| kin | state | 2 | new ruler age = 18 + (mix>>8)%30 |
| kin | prov | 9 | kinship drift hit |
| kin | prov | 10 | drift direction bit (mix>>8)&1 : 1 -> +1, 0 -> -1 |
| politics | state | 0 | start war |
| politics | state | 1 | first battle step of the year |
| politics | state | 2 | peace |
| politics | state | 3 | union |
| politics | state | 4 | collapse |
| politics | prov | 5 | secession |
| politics | new state id | 6 | truce length |
| politics | state | 16+j | battle step j >= 1 of the year |
| rule | state | 0 | level change (u < level_risk) or law change (u > 1 - law_risk) |
| faith | prov | 0 | convert (u < convert) or schism (u > 1 - schism) |
| faith | prov | 1 | neighbour pick: (mix>>8) % deg |
| chron | prov | 2 | tech spread |
| chron | change counter ci (1-based) | 0 | province of a tech change: (mix>>8) % n |
| chron | shock counter si (1-based) | 1 | epicentre of a shock: (mix>>8) % n |

### A.3 Algorithms

#### A.3.1 Precomputed tables
* Attack-rate table A_tab[i], i = 0..1000, s = i/1000: if R0*s <= 1 then 0 else iterate A = s*(1 - exp(-R0*A)) 200 times
  starting from A = s, round to 9 decimals (largest root of the SIR final-size equation).
* Ruler mortality mort[a] = min(0.9, ruler_a * 2.718281828^(ruler_b*(a-30))), a = 0..255 (note the truncated e literal).
* f0 (mean fill of the paper's equations on one isolated province): integrate N,S,W with the RK4 below from
  N = k_max/2, S = 0, W = w_init/2 for f0_years = 2000 years; f0 = round(mean over years 1001..2000 of N/k_max, 9).
  World-independent; compute once (const-evaluable).
* Geometry: Dkm = all-pairs shortest paths (Floyd-Warshall) over adj with edge length = weight*kmd.
  dn_e[(p,q)] = near_km. Reach distance Dr[c][q] = min(Dkm[c][q], min over p in adj(q) of Dkm[c][p] + dn[p,q]); Dr[c][c] = 0.
  DEC[t][c][q] = round(exp(-Dr[c][q] / reach_km[t]), 12) for every tech tier t in tech0..=max(tech in changes).
  Read as DEC[tech of capital][capital][province] = power-projection decay.
* Settlement front: for each province sort its settlements by (share, index) ascending; m_p = max(1, count);
  cum[p][j] = sum of the j smallest shares (cum[p][0] = 0). Settlements fall smallest first.

#### A.3.2 Initial state (year = start)
n provinces, n states; state i owns province i, cap = founder = i, house = i, faith[state] = fa[prov], founded = start,
ruler_age from channel 3, alive, was_zero = true (S = 0 at start is not a bankruptcy), level = 1, law = 0.
tk = tech0 everywhere. base from A.3.3; P = base * lvl[0]; S_p = 0; W_p = unit(k0,p,4)*w_init; imm = 1 - 1/R0 = 0.6;
coh = coh_home; acq = -1; occ = -1; front = 0; P_s = P; W_s = W_p; next_house = n; next_faith = faiths0.
State arrays have capacity max(16, 2n) and double when a new id exceeds capacity.

#### A.3.3 Capacity ("recap", recomputed whenever any tk changes)
~~~
Yt[p]  = yields[tk[p]]
Ybar   = sum(E*Yt)/sum(E)   (1.0 if sum(E) == 0)        // use exact summation (math.fsum)
base[p]= civ_base * E[p] * Yt[p]/Ybar
cp[p]  = base[p] * lvl[year - start] / f0               // carrying capacity in people for this year
~~~
Meaning: tech share redistributes capacity between provinces; the *total* level is dictated by the chronicle series
(part C), so the history model cannot create or destroy the civilisation's overall trajectory, only distribute it.

#### A.3.4 Yearly step order (step(): year += 1)
1. chron (writer 5)   2. demo (0)   3. kin_ruler (4)   4. politics (1; applies its own effects immediately, in order)
5. rule (2)   6. faith_step (3)   7. kinship (4)   8. derived settlement people s_people[i] = P[prov_of[i]]*share[i]
9. fingerprint: print = blake2b-128(print_prev || bytes(P,S_p,W_p,imm,coh,owner,fa,kin,occ,front)) (little-endian f64/i64).
10. every copy_every = 32 years from start: snapshot (P,S_p,W_p,imm,coh,owner,fa,kin,tk,acq,occ,front, all state fields,
    event count, print); keep the last 3. (Python never restores from them.)
Modules 1,2,3,5,6,7 compute from the state *as of their start* and return an effect list that is applied atomically
afterwards; politics is sequential. Events get dense ids in creation order; apply() asserts the order.

#### A.3.5 chron - chronicle inputs
1. If any shock > 0: reset shock[:] = 0.
2. Tech diffusion. target = max(tk). If min(tk) != target: low = tk < target; high[q] = exists edge (p,q) with tk[p] > tk[q];
   for provinces with low && high and unit(chron,p,2) < tech_spread: tk += 1. If the graph has no edges at all:
   every low province jumps straight to target.
3. While the next entry of changes has year <= current: ci += 1; p = pick(chron, ci, 0, n); event Tech(p, owner[p], "chronicle");
   tk[p] = max(tk[p], t).
4. While the next shock has year <= current: si += 1; p = pick(chron, si, 1, n); event Shock:kind(p, owner[p]);
   for q in {p} + neighbours(p): sh[q] = 1 - (1 - sh[q])*(1 - shock_loss).  Then shock[:] = sh.
Effect order: shock reset, tech-change writes, shock write, diffusion write, events. tk writes use max(old,new) and mark
capacity dirty. (Shock set in year y is consumed by demo of the same year, and cleared at chron of y+1.)

#### A.3.6 demo - demography, fisc, epidemic
State aggregation (weights cp): Sm[s] = sum(cp*S_p)/sum(cp) over provinces of s; Wm likewise (denominator 1 if 0).
Per province integrate the 3-vector y:
~~~
y0 = N = k_max * P / cp                 (cp<=0 -> divide by 1)
y1 = S = max(Sm[owner] - war_cost[owner], 0)          // war_cost written by politics of the previous year
y2 = W = Wm[owner] + crisis[owner]                    // crisis written by kin_ruler of the previous year (see note)
rhs:  K = max(k_max - c*W, K_min);  L = N*(1 - N/K)
      dN = r0*L - delta*N*W
      dS = rho0*L - beta*N
      dW = a*N*N - b*W - alpha*S
      any component with value <= 0 and derivative < 0 gets derivative 0
RK4, h = 0.1, 10 sub-steps; after each sub-step y = max(y, 0).
~~~
Operation order inside rhs/RK4 is canonical for bit-reproducibility (see hist_demo._rhs: t=c*W; t=k_max-t; K=max(t,K_min);
q=N/K; q=1-q; L=N*q; dN=r0*L-(delta*N)*W; dS=rho0*L-beta*N; dW=(a*N)*N-b*W-alpha*S; combine
y += h/6*(((k1+2*k2)+2*k3)+k4)).
Note on ordering: kin_ruler runs after demo and first resets crisis to 0 then sets kin_crisis_w for states whose house
changed, so the +0.05 W is felt by demo of the *next* year. Likewise war_cost and war_loss.
Then N *= (1 - war_loss[p]); N *= (1 - shock[p]).

Epidemic (SIRS with yearly final size):
~~~
imm  = imm*(1 - imm_loss);  s = 1 - imm
Aa   = linear interpolation of A_tab at x = s*1000 (ix = min(floor(x), 999))
can  = Aa >= A_min
seed = unit(demo,p,0) < seed_p && can           -> event Plague(p, owner, causes: "seed", s, A)
wsrc = A_prev (last year's outbreaks keep spreading, weight = their attack rate);  wsrc[seed] += Aa[seed]
burn = seed
est  = max(0, 1 - 1/(R0*s))
for hop j in 0..hops:
    if no source: break
    wq[q]  = sum over edges (p->q) of wsrc[p]
    cand   = wq > 0 && !burn && can ;  if none: break
    pq     = min(1, spread_p * (wq / A_tab[1000]) * est)
    new    = cand && unit(demo,q,1+j) < pq
    for each new q: z = first neighbour of q (in adj order) that is a current source;
                    event Plague(q, owner, cause = plague_ev[z] if >= 0 else "seed", s, A); plague_ev[q] = that event
    burn |= new;  sources = new only;  wsrc = Aa on new, 0 elsewhere
on burn:  N *= 1 - ifr*Aa;   imm = min(1, (imm + Aa*(1 - ifr)) / (1 - ifr*Aa))
A_prev = Aa on burn else 0
~~~
Hop 0 sources are {A_prev > 0} + seeds; "src" for the cause lookup is wsrc > 0 at that hop.
Back to people: P = N*cp/k_max; S_p = y1; W_p = y2 (so every province of a state leaves the year with the same S and W
trajectory start but individually integrated result).
Aggregates: P_s = sum P; S_s, W_s = cp-weighted means of new S, W.
Famine: Kow = max(k_max - c*W_s[owner], K_min); fam = N > Kow; event Famine on rising edge (causes n, K).
Bankrupt: S_s == 0 exactly, rising edge vs was_zero -> event Bankrupt("S=0"), last_b = event id.
Unrest: W_s >= w_coll, rising edge vs was_hi -> event Unrest(W), last_u = event id.

#### A.3.7 kin_ruler - rulers and houses
crisis[:] = 0. For each alive state: age = ruler_age + 1; dies if unit(kin,sid,0) < mort[min(age,255)].
On death: event RulerDeath; new age = 18 + pick(kin,sid,2,30); same house if pick(kin,sid,1,100) < 70 + 20*law
(law 0..3 -> 70/90/110/130 %, i.e. law >= 2 always keeps the house). Otherwise house = next_house++, crisis = kin_crisis_w,
event HouseChange(cause = the RulerDeath id).

#### A.3.8 politics (sequential)
Cohesion target and army (start of politics):
~~~
cs   = cap[owner[p]]
T[p] = DEC[tk[cs]][cs][p] / (1 + W_s[owner]/w_ref)
if fa[p] != faith[owner]: T *= faith_pen
n_s  = province count per state
T    = max(0, T - size_pen * max(0, n_s[owner] - size_free))
coh += coh_rate * (T - coh)
pc[s]   = sum over own provinces of P * coh * (1 - cum[p][front[p]])       // occupied settlements do not serve
army[s] = armies[tk[cap[s]]] * pc[s] / (1 + W_s[s]/w_ref);  if S_s[s] <= 0: army *= bankrupt_mult
~~~
(a) _conquest
1. war_cost[:] = 0; war_loss[:] = 0.
2. Candidate edges: directed border edges (p owned by a) -> (q owned by t != a) such that
   war_t[a] < 0 or war_t[a] == t; occ[q] < 0 or occ[q] == a; and no active truce between a and t in either direction
   (tr_with[x] == y && year < tr_until[x]); blocked edges are counted in truce_blocked (diagnostic).
3. Per edge: Da = Dkm[cap_a][p] + dn(p,q); Fa = army[a]*round(exp(-Da/reach[tk[cap_a]]), 12);
   Ft = army[t]*DEC[tk[cap_t]][cap_t][q]*def_bonus; r = Fa/(Ft + 1e-300).
   best[a] = the edge with the greatest r; ties by smaller q then smaller p (lexsort keys: a, -r, q, p).
4. fresh = states not at war with best r >= 1 and S_s > 0.  For a in sorted(fresh U at_war):
   * not at war: if unit(pol,a,0) < war_p: event War(a; r, target, main) ; war_t[a] = t; war_ev[a] = event; attempt.
     main = "army" if max(ra, 1/ra) >= max(rd, 1/rd) else "distance", where ra = army[a]/army[t],
     rd = (Fa/army[a]) / (Ft/(army[t]*def_bonus)).
   * at war: if no best edge, or r < 1, or unit(pol,a,2) < peace_p: event Peace(a; cause war_ev); war_t = -1.
     else attempt with the standing war event.
   (Draw batches 0 and 2 are "consumed" only if fresh / at_war non-empty; irrelevant in Rust since draws are addressed.)
5. Attempts sorted by (-r, a). For each (r, a, p, q, t, w): skip if owner[p] != a or owner[q] != t (changed this year),
   or q is occupied by a third state.
   win = r^2/(1 + r^2) (1 if r infinite); m = m_p[q]; left = m - front[q]; steps = min(floor(r), left) (left if r inf).
   Costs once per attempt: war_cost[a] += 1; war_cost[t] += 1.
   Deaths, for each side s in (a, t): Ps = sum P of its provinces; f = min(war_dead_cap, war_dead_mult*war_dead*army[s]/Ps);
   war_loss[x] = 1 - (1 - war_loss[x])*(1 - f) for all its provinces.
   For j in 0..steps: u = unit(pol,a,1) if j == 0 else unit(pol,a,16+j).
     if u < win: front+1; if it reaches m: clear occ/front, _take(a,t,q) and stop; else occ[q] = a, front[q] = f.
     else if occ[q] == a: front-1 (occ = -1 when it returns to 0).   (defender pushes back)
_take(a,t,q): event Take(q, a; causes war event, "front:m"); owner[q] = a; coh[q] = coh_new; acq[q] = event.
   If t has no provinces left: _end(t, Conquered). Else if q was t's capital: new capital = most populous remaining
   province (ties: smaller id), event CapitalMoved.
_end(sid, cause): event End(sid; cause, ...); alive = false; ended = year; clear its war; clear war_t/war_ev of every
   state that was at war with it.

(b) _union: candidates = alive states not at war with unit(pol,a,3) < union_p, in id order. For a (not already used):
   near = set of neighbouring states; same = those with faith == faith[a]; b = strongest army among same (ties smaller id);
   threats = near states x != b with army[x] > army[a] and army[x] > army[b]; need a threat and b unused; c = strongest threat.
   Only the junior initiates: Pa < Pb, or Pa == Pb and a > b.
   T = DEC[tk[cap_b]][cap_b][cap_a]/(1 + W_s[b]/w_ref); *faith_pen if fa[cap_a] != faith[b];
   T = max(0, T - size_pen*max(0, n_s[a] + n_s[b] - size_free)); require T >= sec_below.
   Event Union(state b; threat c, armies a/b/c, junior a); every province of a (ascending): event Join(q, b),
   owner = b, coh = coh_union, acq = event; _end(a, Union). Mark a and b used.

(c) _collapse: for alive states with S_s == 0 and W_s >= w_coll, at least 2 provinces, unit(pol,sid,4) < coll_p:
   leave = non-capital provinces with coh < coll_coh (ascending); if empty skip.
   Event Collapse(sid; causes last bankrupt event or "bankrupt", last unrest event or "unrest").
   Split leave into connected components (DFS over adj restricted to leave, started in ascending order);
   each component: head = most populous (ties smaller id); new state via _new_state(head, parent sid, "collapse");
   other provinces: event Join, owner = new, coh = coh_home, acq = event. Returns the set of collapsed states.

(d) _secession: zone = provinces with coh < sec_below that are not their state's capital and whose owner did not
   collapse this year. risk = sec_p*(sec_below - coh)/sec_below; hit if unit(pol,p,5) < risk; iterate hits ascending,
   skipping provinces already gone this year or that have meanwhile become a capital.
   Event Revolt(q, sid; coh, main) with main = argmin over (DEC decay "distance", 1/(1+W_s/w_ref) "war",
   faith_pen-or-1 "faith", 1 - size_pen*max(0, n - size_free) "size") (ties broken by tuple order = value then label).
   The seceding part = connected component of zone provinces of the same owner (evaluated with ownership from the start of
   _secession) containing q; head = most populous; new state "secession"; the rest Join with coh_home.

_new_state(p, parent, kind): id = ns; house = next_house++; event Birth:kind(p, id); truce length
   L = min(truce_max, truce_min + floor((truce_max - truce_min + 1)*unit(pol,id,6))); new state: alive, cap = founder = p,
   faith = fa[p], ruler_age = 25, level 1, law 0, founded = year, was_zero/was_hi copied from parent,
   tr_with = parent, tr_until = year + L; then owner[p] = id, coh[p] = coh_home, acq[p] = birth event.

(e) Occupation cleanup: for every province with occ >= 0: if the occupier is dead or its war target is no longer the
   province's owner -> occ = -1, front = 0.

#### A.3.9 rule, faith, kinship
* rule: per alive state u = unit(rule,sid,0); cnt = provinces; want = 1 + [cnt>=3] + [cnt>=8] + [cnt>=20] + [cnt>=50].
  If want != level and u < level_risk: level moves one step toward want, event Level("provinces:cnt").
  Else if u > 1 - law_risk: law = (law+1) % 4, event Law(W).
* faith: per province u = unit(faith,p,0). If u < convert and deg > 0: q = neighbour[pick(faith,p,1,deg)]; if fa[q] != fa[p]:
  fa[p] = fa[q], event Convert. Else if u > 1 - schism: fa[p] = next_faith++, event Schism.
  (State faith is fixed at founding; only province faith drifts.)
* kinship: per province if unit(kin,p,9) < kin_shift: kin = (kin +/- 1) mod 6 by the bit of channel 10, event Kin("drift").

#### A.3.10 Bridge: building the input from the world (hist_bridge.prepare)
* Fails with HistoryUnavailable if: planet has no minds; no lead species; the window [origin-1000, origin] does not lie in
  one mind epoch (BIO_EPOCH, from the life subsystem); no chronicle for the epoch; series endpoints differ from civ_state.
* seed = polity seed of the world; (s1, r1) = civ_state at origin, (s0, r0) at start (fill and rung, part C);
  tech tier = tech_of_rung(rung) (part C). geo = PolityGeo of the lead species at tech(origin).
* changes: walk chronicle frames i >= 1 with absolute year t in (start, origin]; k = tech tier of the frame's rung;
  when k differs from the previous: when = int(t - (h64("proto-tech", seed, i)/2^64) * (years[i]-years[i-1])),
  entry (max(start+1, when), k).
* shocks: chronicle events of kind climate / mass extinction with t in (start, origin]:
  when = int(t - (h64("proto-shock", seed, j)/2^64) * 500), entry (max(start+1, when), kind).
* E[p] = sum(Ks of settlements)/yield(tech); adj = province adjacency sorted; share as in the data model;
  near_km[(p,q)] = R_planet * acos(max over settlement pairs of dot(xyz_i, xyz_j)) (clip to [-1,1]); a province with no
  settlement list uses its main settlement.
* series[k] = chronicle.size(t) for each year (0 outside the mind/life range), must match civ_state at both ends.
* Output record (Warmup): version, params hash, fingerprint, start, origin, owner per province, people per province,
  states (all STATE_FIELDS + end_cause), events, kinds histogram (prefix before ':'), truce_blocked.
  In-memory LRU of 4 keyed by (planet fingerprint, conditions, species, origin).

#### A.3.11 Consistency check (check_acquired)
For every alive state with >= 2 provinces and each province p: if acq[p] < 0 it must be the founder province, otherwise
events[acq[p]] must be an acquisition kind for exactly (p, that state). Returns (total, bad); bad must be 0.

## B. Political map and block simulator ("polity")

Source: polity_base.py, polity_geo.py, polity_sim.py, polity_events.py, polity_world.py, polity_queries.py, polity_people.py.
Two layers: (B.1-B.2) an immutable geographic layer derived from the planet (capacity, settlement sites, catchments,
provinces, roads, cultures) and (B.3-B.4) a yearly state-level simulator with wars, treaties, rulers, splits, unions.
B.5 is the query facade (settlement cards, ledgers, events by place).

### B.1 Constants and tables (embed in code)

~~~rust
const POLITY_VERSION: u32 = 2;
const BLOCK_YEARS: i64 = 2000;        // history is regenerated from "genesis" at every block boundary (see 7/8: drop)
const TURNOVER_YEARS: i64 = 60;       // last years of a block: populations glide to next block's genesis
const CAPITAL_RAMP_YEARS: i64 = 20;   // a new capital reaches its urban bonus over this time
const FIRE_MIN_O2_BAR: f64 = 0.10;    // below this open fire / smelting is impossible
const SYNC_YEARS: i64 = 8;            // period of settlement-level population sync
const ID_BASE: i64 = 100_000;         // state id = block*ID_BASE + n
const MAX_SETTLEMENTS: usize = 2400;

struct Tech { name, yield_: f64 /*people per km2 of ideal land*/, urban: f64 /*urban share*/, max_city: u64,
              kmd: f64 /*km per travel day*/, sea: f64 /*seafaring skill 0..1*/, reach_km: f64, army: f64 /*mobilisable share*/,
              output: f64 /*value per head-year*/, tax_cap: f64 }
~~~
| k | name | yield | urban | max_city | kmd | sea | reach_km | army | output | tax_cap |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | neolithic | 1.5 | 0.02 | 4 000 | 20 | 0.08 | 180 | 0.030 | 90 | 0.05 |
| 1 | bronze | 6.0 | 0.05 | 50 000 | 25 | 0.25 | 500 | 0.020 | 120 | 0.08 |
| 2 | iron | 14.0 | 0.09 | 250 000 | 30 | 0.45 | 900 | 0.018 | 150 | 0.10 |
| 3 | medieval | 25.0 | 0.12 | 400 000 | 32 | 0.60 | 1200 | 0.014 | 180 | 0.12 |
| 4 | early_modern | 40.0 | 0.20 | 900 000 | 42 | 0.85 | 2500 | 0.014 | 260 | 0.16 |
| 5 | industrial | 120.0 | 0.50 | 6 000 000 | 300 | 1.00 | 6000 | 0.010 | 900 | 0.22 |
| 6 | modern | 300.0 | 0.75 | 30 000 000 | 900 | 1.00 | 12000 | 0.005 | 6000 | 0.38 |

~~~rust
enum Habitat { Land, Water, Underground }
DIET factor:  omnivore 1.0, herbivore 0.9, fungivore 0.7, filter 0.6, chemotroph 0.5, carnivore 0.15
COMM factor:  speech 1.0, song 0.9, sign 0.8, chemical 0.5, radio 1.6
struct Species { name, habitat, diet, fire: bool, density: f64 (>0), communication, lifespan_y (>1), maturity_y (>0, < lifespan),
                 o2_min_bar, t_min_c, t_max_c, p_min_bar, p_max_bar  (0 <= p_min < p_max) }
~~~
Presets: human (land, omnivore, fire, density 1.0, speech, 70/16 y, O2 >= 0.10, -12..38 C, 0.3..3 bar);
aquatic (water, filter, no fire, 0.7, song, 90/18, O2 0, -2..34 C, 0..1000 bar);
cave (underground, fungivore, fire, 0.5, sign, 120/25, O2 0, -60..70 C, 0.05..10 bar);
longlived (land, herbivore, fire, 0.35, chemical, 300/45, O2 0.05, -5..42 C, 0.3..3 bar).
Custom species = human defaults overridden by the given keys (water habitat defaults pressure to 0..1000); unknown keys rejected.
fire_possible(species, planet) = species.fire && habitat != water && pO2 >= 0.10.
normalize_tech: default "medieval"; without fire the tier is capped at 0 (neolithic).

Settlement size tiers by urban population: <500 hamlet, <2000 village, <10000 town, <50000 large_town, <250000 city, else metropolis.
GOVS = chiefdom, monarchy, theocracy, oligarchy, republic, junta, confederation.
Succession law by government: monarchy primogeniture, chiefdom tanistry, theocracy appointed, oligarchy council,
republic election, junta force, confederation council.
FACTIONS = court, landholders, clergy, merchants, army, commons.  ROLES (non-ruler figures) = general, merchant, priest, gang_boss.
CRAFTS by local resource (> 0.3): iron smiths, copper coppersmiths, tin bronze_casters, coal colliers, salt salters,
fertile_soil millers, fresh_water brewers.  GOODS = grain, salt, cloth, iron, timber.
Event kinds: era_turnover, state_founded, tax_change, conscription, famine, siege, epidemic, regime_change, succession,
succession_crisis, war_declared, peace, province_lost, state_fell, secession, collapse, unification, alliance,
trade_treaty, vassalage, annexation.

Name generator (make_name; a mechanic worth keeping, language-neutral): per language seed pick 9 of 22 onsets
(b d g k l m n r s t v z h sh kh th br dr kr tr ly ny), 4 of 10 vowels (a e i o u ai ei ia ou ae), 5 of 13 codas
("", "", "", n r l s m th k sk nd rt); a name = 2, 2 or 3 syllables (uniform over that 3-list) of onset+vowel, with a coda
after every syllable but the first, and after the first with probability 0.3; capitalised. Keys: language "{seed}-L{k}",
faith "{seed}-F{k}"; parts ("settlement", id), ("province", id), ("state", id), ("person", figure id), ("family", ...).
[If the names subsystem provides generated languages, delegate to it and drop this.]

Randomness in Python: _rng(parts...) = Mersenne Twister seeded by the first 8 bytes of SHA-256 of "|".join(parts);
_h(parts...) = first 6 bytes / 2^48 in [0,1). Yearly stream _rng(seed, "year", block, year) is consumed *sequentially*
(order-dependent, including one draw per logged event for its day-of-year). Rust: do NOT replicate MT; use addressed
draws (see 5 and 8). Bit-equality with Python polity is a non-goal; statistical equivalence is.

### B.2 Geographic layer (PolityGeo; pure function of planet, seed, species, tech tier)

Inputs from the planet subsystem: icosphere-like grid (n cells; xyz unit vectors, neighbours nbr, cell area fraction frac,
lat, lon, mean edge angle "edge"), radius_km, area_km2, atmosphere {partial_bar.O2, pressure_bar, water_state, land_plants,
life}, per-cell columns: sea, lake (id or -1), elev_m, t_mean_c, ice, res_fertile_soil, res_fresh_water, res_iron, res_copper,
res_tin, res_salt (0..1), volcano (0..1), flow_km3y, precip_mm, biome, river (id or -1), next (downstream cell), boundary
(plate boundary kind), sea_id, land_id (connected component ids).

1. Edges: km[i][j] = R * acos(clamp(dot(xyz_i, xyz_j), -1, 1)).
2. Capacity K[i] (people) and habitable flag terr[i]. y = tech.yield * species.density * DIET[diet];
   cellArea = area_km2 * frac[i]; ok_air = pO2 >= o2_min && p_min <= pressure <= p_max; wet = water_state in {liquid, frozen}.
   * water habitat: terr = sea or lake; need ok_air, wet, t_min <= t <= t_max. depth = -elev (sea) or 50 (lake);
     shelf = 1.0 (<200 m), 0.45 (<1000 m), 0.10; coast = any non-sea neighbour; nutr = (0.45 + 0.55*coast) * (1.0 if life else 0.25);
     ice factor 0.25 if ice; K = cellArea*y*shelf*nutr*ice*clamp(1.1 - |t-16|/40, 0.2, 1).
   * underground: terr = !sea; need ok_air; t = t_mean + 12 (rock buffers and warms); ore = max(iron, copper, tin);
     base = 0.18 + 0.5*volcano + 0.25*ore + 0.3*fresh; K = cellArea*y*clamp(base, 0.05, 1)*(0.5 if !wet).
   * land: terr = !sea && !lake; need ok_air, no ice, temperature in range, land plants.
     f = 0.05 + 0.95*fertile; river = clamp(ln(1+flow)/7, 0, 1); water = clamp(0.1 + 0.9*max(fresh, river, precip/900), 0.05, 1);
     warm = clamp(1.15 - |t-17|/34, 0.08, 1); high = clamp(1.25 - elev/3200, 0.05, 1); K = cellArea*y*f*water*warm*high.
3. Travel cost. Per-cell factor tf: water species: 0.8 in water, 40 on land; underground: 30 under sea, else 1.6 (+0.7 on plate
   boundary kinds 1,2); land species: sea 1.2/(tech.sea + 0.03), lake 1.4, else roughness by biome (ice_sheet 4.0, alpine 2.4,
   wetland 2.2, tropical_rainforest 2.2, desert 1.7, taiga 1.3, tundra 1.5, barren 1.8, others 1.0) * 0.75 if on a river.
   Edge weight in days: slope = |max(h_i,0) - max(h_j,0)| / max(d_km, 1); w = d/kmd * 0.5*(tf_i + tf_j) * (1 + slope/6);
   land species crossing coast: +3.0 (loading/port); entering a cell j with flow > 80 km3/y that is not along the river
   (next[i] != j && next[j] != i) and not sea: +0.6 (ford). "adj" = these weights (travel).
   "hard" weights (used for catchments/province borders): wh = w*(1 + dh/220); if either end is a river cell with flow > 12 and
   the edge is not along the stream: wh += 2.5*d/kmd (districts do not like to cross rivers).
4. Sites. For each cell with K > 0: score = 1.5*sqrt(K/Kmax) + bonuses, reasons list:
   land: river +0.6; confluence (>= 2 inflowing cells with flow > 2) +0.5; harbor (1..3 sea neighbours) +0.8 else coast (>= 4) +0.25;
   crossing (river, flow > 40, elev < 400) +0.3; lake neighbour +0.3; pass (>= 2 neighbours more than 900 m higher, elev > 400) +0.35.
   water: coast_shelf +0.6; vent (volcano > 0.2) +0.6; estuary (river neighbour) +0.5; reef (elev > -200) +0.4.
   underground: vent +0.6; aquifer (fresh > 0.3) +0.4; cavern (boundary in 1,2,5) +0.3.
   all: ore (max ore > 0.35) +0.5*ore; salt (> 0.4) +0.3; no reason -> "farmland" (land) / "habitat".
   + 0.25*_h(seed, "site", cell). Sort by (-score, cell); keep the best floor(0.72*MAX_SETTLEMENTS) = 1728 as primary sites (weight 1).
   Secondary sites ("villages") in the best third of primary cells: 2 for the top tenth, else 1; score = 0.45*score, reason
   farmland, weight = 0.12 + 0.1*_h(seed, "extra", cell, e); at most MAX_SETTLEMENTS total.
   Final order (= settlement id): primary first, score desc, cell, slot.
5. Catchments: multi-source Dijkstra over "hard" from all primary sites -> catch[cell] = settlement id, distance, parent tree.
   Ks: base[primary] = sum of K over its catchment; the cell's settlements split it by weight.
   Urban fraction uf (rank-size rule, slope 0.85): budget = tech.urban * sum(Ks) * 0.62; top = min(0.55*max_city, budget / H),
   H = sum_{r=0}^{m-1} (r+1)^-0.85; in score order size_r = top*(r+1)^-0.85 * (0.8 + 0.4*_h(seed,"uf",id));
   uf = clamp(size / max(0.62*Ks, 1), 0.0005, 0.9).
6. Provinces: n_target = max(1, round(primaries/6)); spacing = 0.75*sqrt(habitable area km2 / n_target).
   Seeds: the best primary of every connected component (land_id, or sea_id for water species), then further primaries in id
   order while fewer than n_target, each at least "spacing" great-circle km from all seeds. Sort seeds by id; province id = index.
   Label cells by Dijkstra over "hard" from the seeds; a settlement takes the label of its cell (nearest seed by great circle if
   unreachable); pcell[cell] = province of its catchment settlement. Province record: {id, main = best-scoring settlement,
   settlements (score desc), K = sum Ks, cells (terr only), area_km2, name}.
   Adjacency padj[p][q] (days): contact weight = min travel edge weight between cells of p and q through passable cells
   (water species: water cells; others: non-sea); for land species additionally straits: multi-source Dijkstra over sea cells
   from all coasts; two provinces whose wavefronts meet (or a wave reaching another coast) are linked if water width
   (path km - one grid step) <= limit = reach_km*sqrt(tech.sea), with weight = km / kmd / max(tech.sea, 0.03).
   padj[p][q] = gc_km(main_p, main_q)/kmd + 2*contact_weight.
7. Roads: for each pair of adjacent catchments (a < b) the cheapest link total = dist[i] + w(i,j) + dist[j]. Kruskal in
   (total, pair) order joins components when total < 6*cap, cap = 30 + 2500/kmd (days); then up to max(1, chosen/6) extra
   non-tree links with total < cap. Path = parent chains of the catchment trees. kind: current (water species), tunnel
   (underground), road (no sea cells), sea_lane (>= len-2 sea cells), mixed. Record {id, a, b, days, km, kind, cells}.
   Settlements with road degree >= 3 get reason "trade" and uf = clamp(uf*1.35, 0.002, 0.9).
8. Cultures: shuffle provinces with _rng(seed, "cultures"); nl = max(1, round(n/9)) language seeds, reshuffle,
   nf = max(1, round(n/22)) faith seeds; grow each by Dijkstra over padj (ties: first reached). Faith kind =
   kinds[floor(_h(seed,"faith",k)*7)] from (ancestor_cult, sky_cult, earth_cult, sea_cult, dual_creed, one_god, philosophy).
   Settlement / province names come from the language of their province.

### B.3 Block simulator state

~~~rust
struct PolitySim {
    year: i64, block: i64, next_id: u32,
    states: BTreeMap<StateId, PState>, alive: Vec<StateId> /*sorted*/,
    wars: Vec<War { a, b, start: i64, score: f64 }>,            // a = aggressor; score > 0 favours a
    treaties: Vec<Treaty { kind: Alliance|Trade|Truce, a, b, since, until: Option<i64> }>,
    own: Vec<Option<StateId>>,                                   // per province
    t: Vec<f64>,                                                 // per settlement: people (settlement + its countryside) as of last sync
    // journals (not part of the fingerprint): events, own_log[p] = [(year, owner)], ledger[state] = (first year, [P0, P1, tax, army, food] per year)
}
struct PState {
    id, name, capital: SettlementId, provinces: Vec<ProvId> /*sorted*/, gov: Gov,
    laws: { succession, conscription: levy|feudal|standing, code: custom|written|codified, land: communal|feudal|private },
    tax: f64 /*rate*/, treasury: f64, army: f64 /*people*/, stability: f64 /*0..1*/, legitimacy: f64 /*0..1*/,
    food: f64 /*months of stock, 0..9*/, language: LangId, faith: FaithId,
    factions: [Faction { name, power /*sums to 1*/, loyalty /*0..1*/ }; 6],
    ruler_seq: u32, ruler: Ruler { id, seq, birth, death /*pre-drawn*/, since, heirs: Vec<Heir { id, birth, death }> },
    overlord: Option<StateId>, founded: i64, died: Option<i64>, cause: Option<conquered|unified|era_turnover>, parent: Option<StateId>,
    alive: bool, p: f64 /*people*/, k: f64 /*capacity*/, a: f64 /*log growth factor since last sync*/, last_tax: f64,
    cap_since: i64, ended: Map<FigureId, i64>,
}
~~~
Exact settlement population: pop(i) = round(T[i] * exp(a_owner)) (a = 0 if unowned).
Urban part: f = uf[i]; for a capital f += (clamp(2.2*f + 0.05, 0, 0.85) - f) * clamp((year - cap_since)/20, 0, 1);
urban = min(pop, round(min(pop*f, tech.max_city))). rural = pop - urban.

### B.4 Block simulator algorithms

Genesis (start of block k, stream "genesis",k): T[i] = Ks[i]*(0.45 + 0.35*u). reach_days = reach_km/kmd * COMM[communication].
Rank provinces by K*(0.4 + u) desc; greedily pick capital provinces with K > 0 whose main settlement is >= 0.8*reach_km from all
picked; keep the first ceil(len * share) with share by tech = (0.15, 0.40, 0.60, 0.85, 0.95, 1.0, 1.0) (at least 1).
Multi-source Dijkstra over padj limited to reach_days assigns provinces to capitals; unreached provinces stay unowned.
Each group becomes a state (cap_since = year - 20). Events state_founded, era_turnover.

make_state(provinces, capital province, parent): id = block*ID_BASE + next_id++; government weights over GOVS =
[2.5 if tech <= 1 else 0.3, 3.0, 0.8, 0.5 + 0.3*tech, 0.1 + 0.3*tech, 0.25, 0.5]; conscription = levy if tech < 3 else uniform
of (levy, feudal, standing); code = custom if tech < 2 else uniform (custom, written, codified); land = communal if tech < 1 else
uniform (communal, feudal, private); tax = round(tax_cap*(0.45 + 0.4u), 4); stability = 0.45 + 0.3u; legitimacy = 0.5 + 0.3u;
food = 4 + 3u; language/faith of the capital province; faction power = normalised (u + 0.2), loyalty = round(0.35 + 0.45u, 3);
then army = P*tech.army*0.7; treasury = P*output*tax*0.25.
Ruler: age = maturity + u*lifespan*(0.45 founder | 0.35 otherwise); birth = year - int(age);
death = max(year+1, birth + int(lifespan*(0.55 + 0.6u))); heirs count uniform from (0,1,1,2,2,3,4); heir n:
birth = ruler_birth + int(maturity*(1 + 0.8u)) + n; death = birth + int(lifespan*(0.55 + 0.6u)).

Yearly step (stream "year", block, year), in this order:
1. growth0 = 0.018*clamp(25/maturity_y, 0.2, 1.4); climate = N(0, 0.035) (world-wide for the year).
2. For each alive state in id order (skip accounting if P <= 0 or K <= 0):
   * harvest = clamp(1 + climate + N(0, 0.11), 0.45, 1.4); ratio = P/K; ration = min(1.25, harvest / max(ratio, 0.05)^0.5);
     food = clamp(food + 6*(ration - 1), 0, 9); g = growth0*(1 - ratio) + (0.002 if food > 3 else -0.004).
   * Famine if food <= 0 and harvest < 0.9: loss = clamp(0.03 + (0.9 - harvest)*0.45, 0.02, 0.22); g -= loss; stability -= 0.10;
     legitimacy -= 0.04; event famine at the "worst" main settlement (max T/Ks).
   * Epidemic with probability 0.004 + 0.012*min(ratio, 1.2)^3: share = clamp(lognormal(mu = ln 0.05, sigma = 0.7), 0.01, 0.35);
     g -= share; stability -= 0.06; each neighbour state with p = 0.3: P *= 1 - 0.6*share, stability -= 0.03; events epidemic.
   * f = max(0.2, 1 + g); a += ln f; P *= f.
   * Economy: income = P*output*tax; upkeep = army*output*1.1 + 0.25*income; vassal tribute = 0.1*income to a living overlord
     (overlord link dropped if dead); treasury += income - upkeep - tribute; army += 0.25*(P*tech.army*(1.8 if at war else 1) - army).
     If treasury < 0: army *= 0.97; stability -= 0.012; if tax < cap, with p = 0.18: tax = min(cap, tax*1.15), stability -= 0.03,
     event tax_change. Else if treasury > 4*income and tax > 0.3*cap, with p = 0.06: tax *= 0.9, stability += 0.02.
     over = max(0, tax/cap - 0.75); target = 0.40 + 0.35*legitimacy - 0.25*over - 0.05*[at war] - 0.012*max(0, provinces - 8);
     stability += 0.10*(target - stability) (clamped 0..1); legitimacy += 0.02*(0.6 - legitimacy).
   * Ruler: dies if year >= death or u < 0.008*50/lifespan_y. Heir = first listed heir with birth + maturity <= year < death.
     With heir: legitimacy += 0.05, event succession. Without: stability -= 0.22, legitimacy -= 0.25, new random ruler, event
     succession_crisis; then if stability < 0.32 with p = 0.55: regime change to a uniformly chosen different government
     (republic only from tech >= 2), succession law follows, legitimacy = 0.45.
   * Ledger row (P0, P1, tax income, army, food).
3. Diplomacy, per alive state with neighbours, one roll u: u < 0.012 -> alliance with a random neighbour o (only if o > self, not
   at war, no alliance yet) for 8..40 years; else u < 0.03 -> trade treaty for 10..60 years (same conditions). Expired treaties
   and treaties with dead states are purged first. Then, unless it already has >= 2 wars or stability < 0.3: with p = 0.028 pick
   the weakest-army neighbour (p 0.7) or a random one; no war if already at war with it, allied or in truce, overlord/vassal
   pair, or own army < 0.5*theirs. Otherwise War{a, b, start, score 0}; events war_declared (both), conscription (both,
   share = 0.8*tech.army).
4. War tick per war: power = army*(0.55 + stability)*(1.15 if treasury > 0 else 0.8); lean = (pa - pb)/(pa + pb);
   score += N(0.34*lean, 0.20). Each side: lost = army*(0.015 + 0.04u); army -= lost; people factor f = max(0.5, 1 - 2*lost/P)
   (the fallen and campaign deaths are twice the line losses); stability -= 0.004; treasury -= army*output*0.25.
   winner = a if score > 0 else b. Front province = loser's province adjacent to winner territory with the largest K (ties
   smaller id). No front -> truce 4..15 years, events peace(no_front). Siege with p = 0.30: months 1..11,
   dead = T[main]*clamp(months*(0.01 + 0.01u), 0, 0.25) removed from the settlement and the loser. If |score| >= 1:
   score *= 0.25 and the front province is taken. After >= 1 year, with p = 0.10 + 0.012*duration the war ends: truce 4..15
   years, events peace; if loser.army < 0.35*winner.army and neither has an overlord: loser becomes vassal (event vassalage).
5. Taking a province: sync both; transfer; event province_lost; loser stability -= 0.05; winner legitimacy += 0.03; loser with no
   provinces is killed ("conquered"); if the capital province fell: new capital = main of the largest-K province, cap_since = now,
   stability -= 0.20, legitimacy -= 0.15, event state_fell(capital_lost); then exclaves (components not connected to the capital
   province through own provinces) split off as new states ("secession").
6. Internal: for states with >= 2 provinces and stability st < 0.28, with p = 0.05 + 0.7*(0.28 - st):
   * collapse if st < 0.12 and >= 4 provinces: up to 3 times take the largest-K non-capital province, its connected component of
     the pool (with p 0.5 only a connected BFS half of it), split off as a state; then stability = 0.42; fix exclaves.
   * else secession: seed = non-capital province maximising (alienness, K); alienness = [language differs] + [faith differs];
     plus up to 2 adjacent provinces at least as alien; split; stability += 0.14; fix exclaves.
   Split: new state on the part with capital = its largest-K province; stability 0.55; army and positive treasury divided by
   population share. Events secession/collapse + state_founded(parent, via).
   Unowned provinces with K > 0, one roll each: u < 0.002 -> a new tribal state; u < 0.012 -> annexed by a random adjacent owner
   if alive with stability > 0.35 (event annexation).
   Unification: with p = 0.20 per year pick a random alive state a; candidates = neighbours of the same language, not at war,
   P < 0.5*P_a, stability < 0.55; if any and a.stability > 0.45: absorb a random candidate (event unification; it dies "unified").
7. Clamp stability/legitimacy; year += 1; every 8 years sync: per state T[i] *= exp(a), a = 0, then 8% relaxation of each
   settlement toward its Ks-proportional share of the state total (internal migration); unowned settlements grow logistically
   T *= 1 + growth0*8*(1 - T/Ks). Every 32 years faction loyalty += 0.1*(stability - 0.5) + N(0, 0.04) (clamped, own stream
   "fac", state, year).
8. Turnover: during the last 60 years of a block every T[i] moves 1/left of the way to the next block's genesis value.
Kill: alive = false, died, cause, P = army = a = 0; vassals freed; wars and treaties with it removed; event state_fell.

### B.5 Query facade (PolityWorld) - mechanics worth keeping as engine API

* Time: exact rational time (Fraction; ten steps of 0.1 are one year); advance(years >= 0) only forward; year = floor(t).
* settlement(id) card: name, cell, lat/lon, tier (or "capital"), population/urban/rural, state, province, site reasons, and
  derived local economy:
  scarcity = clamp(1 + 0.22*(4 - food), 0.65, 3.5) (food of the state, 3.0 if stateless; stability 0.35 if stateless);
  base prices grain 1.0, salt 2.5*(1.5 - res.salt), cloth 6.0, iron 9.0*(1.6 - res.iron), timber 1.6;
  price = base * (scarcity for grain | 1 + 0.3*(scarcity - 1) otherwise) * (0.85 + 0.3u), u from the settlement's fixed stream;
  crafts from local resources (+ weavers, carpenters, potters if urban >= 2000; no metal/coal crafts without fire);
  market = major (urban >= 10000) | weekly (>= 800) | none;
  walls = tech >= 1 && (capital || (urban >= 5000 && (border province || u < 0.5)));
  guard = floor(urban*(0.004 + 0.004*stability));
  crime per 1000 per year = clamp((1.2 + 0.9*log10(max(urban, 10)))*(1.5 - stability)*(0.7 + 0.25*scarcity), 0.2, 40);
  authority = crown_governor (capital) | town_council (>= 10000) | appointed_reeve | headman (< 2000) | elders (stateless);
  roads = road degree; port = reasons contain harbor or coast.
* state(id) card: all PState fields plus population/urban, provinces, cells, area, vassals, wars, allies, treaties, neighbours.
  States of finished blocks are readable (reported dead at the block end with cause era_turnover).
* state_of(cell), province_of(cell), roads(settlement?), states(alive?).
* events_for(place, t0, t1): events whose scope touches the place (world events always; state-scope events if the state owned the
  place's province in that year; place-scope events for that settlement/province), half-open [t0, t1), never beyond "now";
  blocks older than two blocks back are summarised by one era_turnover row. Sort key (t, kind, state, place).
  Events of the current unfinished year are produced by stepping a *clone* (a peek) - the world itself is not advanced.
  [NEW] (DECISIONS.md 52) An unknown state, province or settlement is an error whatever the window, never an empty list; a state
  founded in the running year is known once its first event has passed.
* ledger(state, year): the yearly row. monthly(state, year): 12 rows; tax weights 1 + 2.2*exp(-(circular month distance to the
  peak/1.3)^2), peak month index 8 (north) or 2 (south) - taxes after harvest; the last month takes the remainder so the sum is
  exact; population interpolates linearly; food + 0.5*cos((m - peak)*pi/6).
* daily(settlement, year, start_day, days): population interpolated between this year and next (clone step);
  harvest day 240 (north) / 60 (south); phase = cos(2*pi*(d - harvest)/365); grain price = base*(1 - 0.14*phase)*(0.97 + 0.06u);
  food = food + 0.6*phase; market day when (d + phase7) % 7 == 0, phase7 = floor(_h(seed,"market",i)*7); crime incidents ~
  Poisson(rate = crime_per_1000_y*max(urban,1)/1000/365, capped at 30, at most 201) by Knuth's product method; per-day stream
  ("day", i, year, d); days after "today" in the current year are flagged forecast and hold the last known population.
* summary(): world totals and one line per state. view(home): nested levels of detail - home daily, own state monthly,
  neighbours yearly, far states summary line (a level-of-detail rule: precision falls with political distance).
* figures(state): ruler, living heirs (rank), one holder per ROLE with tenure = max(6, floor(0.22*lifespan)) years and a phase
  from _h(seed,"tenure",state,role); figure card: name, family, birth, death, since, until, 2 traits out of (cautious, bold,
  greedy, pious, cruel, just, vain, patient, shrewd, loyal, sickly, learned), skill 0.25..0.95, loyalty 0.2..0.95.
  Pre-drawn death/until dates are hidden until they have passed ("the future is not revealed"). fix_figure(id) pins a card so it
  never changes and is saved.
* validate(): invariants (see 6). fingerprint(): SHA-256 of the canonical dump (24 hex). to_json/from_json: recipe + pinned
  figures (+ full sim state), refuses another planet or a changed model (fingerprint mismatch).

## K. Kinship graph and small groups

Source: kin.py, groups.py (+ tests/test_kin.py, tests/test_groups.py).

### K.1 Kinship graph (Python: networkx.DiGraph; Rust: petgraph or two adjacency maps - no graph algorithm beyond bounded BFS is used)

~~~rust
enum Sex { M, F, Unknown }
struct KinNode { id: PersonId, sex: Sex, virtual_: bool }   // virtual = placeholder needed only to connect relatives (absent person)
enum KinEdge { Parent /* parent -> child */, Spouse /* stored in both directions */ }
struct Family { people: Map<PersonId, (Sex, bool)>, parent: Vec<(PersonId, PersonId)>, spouse: Vec<(PersonId, PersonId)> }
~~~
build_kin(family): nodes in sorted id order; edge endpoints not listed in people are added with unknown sex.

Steps from a node x, in this order: "P" to each parent (sorted ids), then for each out-neighbour in sorted id order "C" (parent
edge) or "S" (spouse edge). relation(a, b) = "what b is to a": enumerate all simple paths a -> b of length <= MAX_STEPS = 4
breadth-first (shortest first, then by step order); the first path whose step string has an entry in PATTERNS (keyed by
(path, sex of a), falling back to (path, any)) decides; the term is picked by the sex of b (unknown sex of b -> None).
None if a == b, a node is missing, or no pattern matches.

| path | ego sex | male relative | female relative |
|---|---|---|---|
| P | any | Father | Mother |
| C | any | Son | Daughter |
| S | any | Husband | Wife |
| PC | any | Brother | Sister (half-siblings included) |
| PP | any | Grandfather | Grandmother |
| CC | any | Grandson | Granddaughter |
| PPP | any | GreatGrandfather | GreatGrandmother |
| CCC | any | GreatGrandson | GreatGranddaughter |
| PPC | any | Uncle | Aunt |
| PCC | any | Nephew | Niece |
| PPCC | any | CousinM | CousinF |
| SP | M | WifesFather (test') | WifesMother (tyoshcha) |
| SP | F | HusbandsFather (svyokor) | HusbandsMother (svekrov') |
| SPC | M | WifesBrother (shurin) | WifesSister (svoyachenitsa) |
| SPC | F | HusbandsBrother (dever') | HusbandsSister (zolovka) |
| CS | any | SonInLaw (zyat') | DaughterInLaw (nevestka) |
| PCS | any | SistersHusband (same word zyat') | BrothersWife (same word nevestka) |
| PS | any | Stepfather | Stepmother |
| SC | any | Stepson | Stepdaughter |
| CSP | any | CoFatherInLaw (svat) | CoMotherInLaw (svat'ya) |

(The Python table is the Russian kinship/affinity terminology "per the dictionary"; the Python keys are the Russian nominative
words. PS/SC are additionally suppressed when a length-1 path exists - redundant because shorter paths are tried first.)

Initial tie values by kin term (close, trust), both on the -100..100 tie scale of the person subsystem; unknown term -> (0, 0).
A caller-supplied table takes precedence. Close-kin rows are a hand-kept copy of sim/person/ties.START; the rest is
"owner's decision" (no source):
Mother 70/70, Father 60/65, Brother 50/55, Sister 55/55, Grandmother 60/70, Grandfather 55/65, Husband 75/70, Wife 75/70,
Partner 70/65, Son 80/70, Daughter 80/70, CousinF 30/35, CousinM 30/35, WifesFather 20/30, WifesMother 20/30,
HusbandsFather 20/30, HusbandsMother 20/30, WifesBrother 20/25, WifesSister 20/25, HusbandsBrother 20/25, HusbandsSister 20/25,
SonInLaw 20/25, DaughterInLaw 20/25, Stepfather 30/35, Stepmother 30/35, Stepson 30/35, Stepdaughter 30/35, CoFatherInLaw 10/20,
CoMotherInLaw 10/20, Uncle 35/40, Aunt 35/40, Nephew 35/40, Niece 35/40, Grandson 75/70, Granddaughter 75/70,
GreatGrandfather 50/60, GreatGrandmother 50/60, GreatGrandson 60/60, GreatGranddaughter 60/60.

from_relations(center, center_sex, [(person, term), ...]): builds the graph from an ego-centred list (the shape produced by
first_home). Supported terms: mother, father, brother, sister, grandmother, grandfather, husband, partner (treated as male
spouse), wife, son, daughter, cousin (m/f). Missing links are virtual nodes named "{center}~{tag}": a sibling hangs under the
mother (virtual if absent); grandparents are parents of the mother; a cousin hangs under a virtual aunt (one per cousin) who is a
child of a virtual maternal grandmother.

### K.2 Groups, chain of command, cohesion

~~~rust
struct UnitSpec  { id: String, members: Vec<PersonId>, leader: Option<PersonId> /* must be a member */ }
struct GroupSpec { id, side: SideId, members: Vec<PersonId>, leader: Option<PersonId>, deputy_chain: Vec<PersonId>,
                   units: Vec<UnitSpec>, since_days: u32, fights: u32 }
enum LeaderState { Present, Absent, Fallen, Fled }
type Ties = Map<PersonId, Map<PersonId, Tie { close: i32 /*-100..100*/, trust: i32 /*-100..100*/, .. }>>   // directed
~~~
* chain(group) = leader, deputies in order, unit leaders in unit order; empty and duplicate entries removed.
* successor(group, fallen) = first of chain not in fallen, else None (leaderless: who leads is decided by the people, not the engine).
* unit01(v) = (clamp(v, -100, 100) + 100)/200.
* bond(ties, present) = mean over ordered pairs (a != b) of (unit01(close) + unit01(trust))/2; missing tie = (0, 0) -> 0.5;
  no pairs -> 0.5.
* cohesion parts (present = present_ids restricted to members; lost = lost_ids restricted to members):
  bond as above; leader = mean unit01(trust of each other present member toward the leader) if state Present and a leader exists
  (0.5 if nobody else), 0.0 if Fled, else 0.5; time = 1 - 0.5^(since_days/30); fights = 1 - 0.5^(fights/2);
  seen = min(1, n_seen/max(1, |present| - 1)) if |present| > 1 else 0 (n_seen = count or number of distinct visible own ids);
  alive = max(0, 1 - |lost|/max(1, |members|)).
* cohesion = round(clamp(mean of the five parts with WEIGHTS all 1.0, 0, 1) * alive, 6 decimals).
Constants: TIME_HALF_DAYS = 30, FIGHTS_HALF = 2, WEIGHTS = 1.0 each ("owner's decision", equal weights = no evidence one matters
more). Sources cited in the code: Festinger 1950 (group attractiveness to members); Shils & Janowitz 1948 (primary group and the
commander as its anchor). An unknown leader state is an error.

## 4. Public API the rest of the world needs (Rust shape)

~~~rust
// --- map layer (pure, cacheable by (planet fingerprint, seed, species, tech))
fn build_geo(planet: &Planet, seed: u64, species: &Species, tech: TechTier) -> PolityGeo;
impl PolityGeo {
    fn settlement_count(&self) -> usize;  fn site(&self, s: SettlementId) -> &Site;       // cell, score, reasons, weight, name
    fn capacity(&self, s: SettlementId) -> f64 /*Ks*/;  fn urban_fraction(&self, s) -> f64;
    fn province_of_settlement(&self, s) -> ProvId;  fn province_of_cell(&self, cell) -> Option<ProvId>;
    fn catchment_of_cell(&self, cell) -> Option<SettlementId>;
    fn province(&self, p) -> &Province;  fn neighbours(&self, p) -> &[(ProvId, f64 /*days*/)];
    fn roads(&self, s: Option<SettlementId>) -> impl Iterator<Item = &Road>;
    fn travel_days(&self, cell_a, cell_b) -> Option<f64>;   // Dijkstra over "adj" weights; used by space/travel
    fn language_of(&self, p) -> LangId;  fn faith_of(&self, p) -> FaithId;
}
// --- political simulation (one trait, two Python implementations today; see 8)
trait PoliticalSim {
    fn year(&self) -> Year;
    fn step_year(&mut self, sink: &mut dyn EventSink);          // deterministic; emits SocietyEvent
    fn owner(&self, p: ProvId) -> Option<StateId>;
    fn state(&self, id: StateId) -> Option<StateView>;           // incl. dead states
    fn alive_states(&self) -> &[StateId];
    fn settlement(&self, s: SettlementId) -> SettlementView;     // population, urban, rural, prices, crafts, market, walls, guard, crime, authority
    fn state_of_cell(&self, cell) -> Option<StateId>;
    fn wars(&self) -> &[War];  fn treaties(&self) -> &[Treaty];
    fn ledger(&self, id: StateId, year: Year) -> Option<LedgerRow>;
    fn events_for(&self, place: PlaceRef, t0: f64, t1: f64) -> Result<Vec<SocietyEvent>, PolityError>;  // never beyond now; unknown place = error
    fn daily(&self, s: SettlementId, year: Year, start_day: u16, days: u16) -> Vec<DayRow>;
    fn monthly(&self, id: StateId, year: Year) -> [MonthRow; 12];
    fn figures(&self, id: StateId) -> Vec<FigureCard>;  fn pin_figure(&mut self, id: FigureId);
    fn validate(&self) -> Vec<Violation>;  fn fingerprint(&self) -> [u8; 16];
    fn save(&self) -> Snapshot;  fn load(geo: &PolityGeo, snap: Snapshot) -> Self;
}
// --- warm-up history (part A)
fn prepare_history(world: &WorldCtx, origin: Year) -> Result<HistInput, HistoryUnavailable>;
fn run_history(input: HistInput) -> HistRecord;   // owner[], people[], states[], events[], kinds histogram, fingerprint
// --- kinship and groups (part K)
impl KinGraph { fn relation(&self, ego: PersonId, other: PersonId) -> Option<KinTerm>;
                fn from_ego_relations(ego, sex, rows: &[(PersonId, KinTerm)]) -> KinGraph; }
fn kin_tie_start(term: KinTerm, overrides: Option<&TieTable>) -> (i32 /*close*/, i32 /*trust*/);
fn chain(g: &GroupSpec) -> Vec<PersonId>;  fn successor(g: &GroupSpec, fallen: &[PersonId]) -> Option<PersonId>;
fn cohesion(g: &GroupSpec, ties: &Ties, present: &[PersonId], lost: &[PersonId], leader: LeaderState, seen_own: usize) -> f64;
~~~
Events emitted (to the world event log): all HistEvent kinds of part A and all block-sim kinds of B.1, each with year, optional
day-of-year, scope (world | state | place), state, province, settlement and typed payload; causes are event ids.
Controller hooks [NEW]: an external controller may inject state-level decisions for a state it controls before step_year
(declare war, offer treaty, change tax, name heir); absent decisions the built-in utility/probability rules of B.4/A.3.8 act.

## 5. Dependencies and cross-cutting needs

### 5.1 Other subsystems
* planet: grid (xyz, neighbours, cell area fraction, lat/lon, edge angle), radius, total area, atmosphere summary, per-cell climate /
  hydrology / resource columns listed in B.2, biome enum, resources_at(cell), planet fingerprint.
* life: sapient species parameters (Species struct of B.1 normalised from the biosphere), BIO_EPOCH (length of a "mind epoch"),
  conditions.minds_from / life_until (years), biosphere.species list and the lead-species order.
* core: h64(key tuple) = BLAKE2b-64 (big-endian) of the compact JSON array of the key parts; unit = h64/2^64; the event log.
* person: tie scale (-100..100 close/trust) and the START table mirrored by KIN_START; person ids.
* contracts.social: GroupSpec, UnitSpec, LEADER_STATES (present, absent, fallen, fled); (pending parts use SideSpec, SideSign,
  SideRelation, Order, CaptiveStatus, SIGN_KINDS = dress/mark/banner/weapon/speech/hair, SIDE_RELATIONS = enemy/ally/neutral).
* names: Python uses its Russian decliner for kin words (dropped) and its own syllable generator for place/state/person names.

### 5.2 Interface part A needs from the pending part C (not yet specified here)
civ_state(world, year) -> (fill s in 0..1-like units, rung); tech_of_rung(rung) -> tech tier name; profile(planet, conditions,
biosphere, epoch) -> {cap, bio, ...}; epoch chronicle with fields years[] (frame offsets), masks[] (known-knowledge bitmasks),
events[] ((offset, kind, ...); kinds include "climate" and "mass extinction" - Python uses the Russian strings as identifiers),
span, size(t); rung(mask, cap, bio); lead_order(biosphere); CIV_BASE_YIELD = 20.0 people per km2 at unit fill.

### 5.3 Cross-cutting
* RNG: counter-based only. One function draw(domain, seed, stream, year, entity, channel) -> u64 built as in A.2
  (key = h64(...) once per stream-year, then the 3-multiply mixer per entity/channel). Port the polity block sim to the same
  scheme (channels per decision) instead of a sequential Mersenne Twister stream.
* Time base: integer years for state-level steps; rational sub-year time (days/365) only for queries and event stamps.
* IDs: dense u32 indices for cells, settlements, provinces, states, events; states are never reused. Drop the
  block*100000 + n id scheme.
* Event log: append-only, dense ids, causal links by id; journals are not part of the state fingerprint.
* Float determinism: fixed operation order as written in A.3; exact summation (Neumaier/fsum) where Python uses math.fsum;
  note Python round(x, d) is correctly-rounded decimal while numpy round is rint(x*10^d)/10^d - A.3.1 tables use the former
  (attack table, DEC) and the per-edge attacker decay in A.3.8 uses the latter.

## 6. Invariants and test cases worth porting

History (A) - tests/test_history.py, tests/history_cases.py/json:
* Three engine-free inputs built with integer arithmetic (TECH table copied from B.1):
  ring14_neolithic (n = 14, ring edges p-(p+1) plus chords p-(p+5) for p = 0, 7; tech neolithic -> bronze at -3180; shock climate
  at -3090; seed 7101; window -3400..-3000; series 0.35 -> 0.60; salt 1),
  grid16_bronze (4x4 grid; bronze -> iron at -1120; shock mass extinction at -1210; seed 7202; -1300..-1000; 0.45 -> 0.70; salt 2),
  grid20_industrial (5x4 grid; industrial -> modern at 1880; shock climate at 1790; seed 7303; 1700..2000; 0.55 -> 0.85; salt 3).
  Generators: edge j=(p,q): x = 4.0 + ((7p + 13q + salt) mod 9)*0.5; near = round(x*kmd*(0.55 + ((5j + salt) mod 7)*0.05), 3);
  E[p] = 20000 + ((4111p + 97 salt) mod 23)*3500; area[p] = 18000 + ((2731p + 31 salt) mod 17)*4200; settlements per province
  k = 2 + (p + salt) mod 3 with weights 1 + (3p + 5i + salt) mod 4 normalised to shares, plus one province-less settlement after
  every p divisible by 5; series[i] = round((a + (b - a)*i/span) * (1 - 0.25*max(0, 1 - (year - shock_year)/60) if year >= shock_year), 9).
* Expected (Python, numpy 2.2.6):
  | case | fingerprint | events | truce_blocked | check_acquired (total, bad) | selected kinds |
  |---|---|---|---|---|---|
  | ring14_neolithic | bdd74f16331f299f68ebd9c9ce29b44d | 290 | 47 | (14, 0) | war 13, take 11, peace 3, union 1, revolt 1, birth 1, end 11, plague 31, famine 25, ruler_death 94, house_change 19 |
  | grid16_bronze | 71fd5d1191645c9dfffebedb4ca4072e | 238 | 0 | (16, 0) | war 15, take 11, peace 5, union 2, end 12, plague 26, famine 16, ruler_death 80, house_change 9 |
  | grid20_industrial | fdae18792bd81cb8abf0b2e3c93338e6 | 360 | 36 | (18, 0) | war 22, take 17, peace 8, union 1, revolt 2, birth 2, capital_moved 1, end 15, plague 32, famine 17, ruler_death 120, house_change 15 |
  Full kinds histograms are in history_cases.json (load as test fixture; copy the file into the Rust repo's tests/data).
* params_hash == "8c7c59cef594cb8e"; batch mixer equals scalar mixer on 10 000 random triples; every case has >= 1 tech and >= 1
  shock event; repeated runs, traced runs and a fresh process give the same fingerprint; reading the result never changes it;
  run() after the window is a no-op; check_acquired bad == 0.
* Whole-world references (sim/tests/integration/history_worlds.json, 4 worlds) need the full planet pipeline - port later.
* Budget: <= 5 ms per simulated year, <= 5 s for the 1000-year warm-up (Python/numpy); Rust should beat this by >= 10x.

Polity (B) - from World.validate() (tests/test_polity*.py still to be mined, see 0):
* a dead state holds no provinces; an alive state has >= 1; every province has at most one owner and own[] agrees with the
  state's list; the capital's province belongs to the state; 0 <= stability <= 1, P >= 0, army >= 0;
* |sum of exact settlement populations - state.P| <= max(10, 0.002*pop) + 2*settlement count;
* sum(states) + sum(unowned settlements) == world population (exact integers);
* 0 <= urban <= population and urban <= tech.max_city for every settlement; no war involves a dead state;
* determinism: same (planet, seed, era, species, tech) -> same fingerprint; save/load round-trips; queries never change the
  fingerprint; advance(0.1) ten times == advance(1); the future is never revealed (death dates, events after now).

Kinship / groups (K):
* Family: ivan(m) married to maria(f); olga(f) and petr(m) are parents of maria; olga is parent of anna(f); petr is parent of
  boris(m). relation(maria, olga) = Mother; (maria, anna) = Sister; (ivan, maria) = Wife; (ivan, olga) = WifesMother;
  (ivan, petr) = WifesFather; (ivan, boris) = WifesBrother; (olga, ivan) = SonInLaw.
* from_ego_relations("hero", F, [(m1, Mother), (b1, Brother), (h1, Husband)]): relation(hero, b1) = Brother;
  relation(h1, m1) = WifesMother.
* kin_tie_start(Mother) = (70, 70); unknown term = (0, 0).
* Group g1: members a,b,c,d; leader a; deputies [b]; unit u1 = {c,d} led by c; since_days 30; fights 2.
  successor([]) = a; ([a]) = b; ([a,b]) = c; ([a,b,c]) = None.
  cohesion with all ties +80 > cohesion with all ties -80, both within [0,1];
  with ties 50: cohesion(present a,b; lost c,d; Present; seen 1) < cohesion(all present; seen 3);
  cohesion(present b,c,d; Fled; seen 2) < the same full value. Worked value: all present, ties 50, seen 3:
  bond = 0.75, leader = 0.75, time = 0.5, fights = 0.5, seen = 1.0, alive = 1 -> 0.7.
  Unknown leader state -> error. GroupSpec serialisation round-trips.

## 7. Known bugs / weak spots in the Python version and how Rust resolves them

1. **Two unreconciled political simulators.** The block simulator (B.3-B.4) feeds every map query; the far better founded
   province model (A) is computed on the side and feeds nothing (HISTORY.md: an adapter was never written because it would have
   shifted golden files). Rust: one simulator (see 8.1).
2. **2000-year blocks.** At each block boundary all states die with cause "era_turnover" and the world is regenerated from
   "genesis"; populations are bent toward the next genesis for 60 years to hide the jump; state ids encode the block. This is an
   artefact of wanting O(1) jumps to any year. Rust: continuous simulation + snapshots; no turnover.
3. **Sequential RNG stream.** One Mersenne Twister per year consumed in code order; log() draws the event's day even when
   recording is off just to keep the stream aligned. Any reordering changes all later history. Rust: addressed draws.
4. **A war with zero total power silently disappears** (polity_events._war_tick: "if tot <= 0: continue" drops it without peace
   or truce). Rust: end it with a peace event.
5. **Figure families are inconsistent.** family = name(lang, "family", state id, role): an heir's family differs from the
   ruler's and changes on accession; all generals of a state over centuries share one family; dynasties never change in the
   block sim although model A tracks house ids. Rust: family = house id from the kin graph (8.3).
6. **Model A, documented and unfixed:** a newborn state has S = 0 and so fights with bankrupt_mult 0.5 in its first year;
   sieges of the block sim were not ported (war deaths understated); truce exists only between parent and child; snapshots are
   taken every 32 years but never restored; state faith never changes after founding; the +W dynasty crisis and war costs act
   with a one-year lag (ordering artefact, keep or make explicit).
7. **Model A calibration misses (accepted by the owner, not fixed):** bronze state lifetime median 79 y vs target band 185-802;
   early_modern P(origin)/P(start) = 0.943 vs >= 0.95; early_modern largest-state share 0.096 vs 0.116-0.238; bronze state area
   996 952 km2 vs 14 001-496 908 (province granularity, median province about 398 000 km2). Unmeasured: iron, medieval, modern.
   Rust: keep the measurement harness idea (bands as soft tests), expose PARAMS as a config struct, and fix granularity by using
   more provinces (n_target = primaries/6 is too coarse for early tiers).
8. **Bit-exactness is tied to numpy 2.2.6 on one machine** (np.exp, bincount order, tobytes). Rust defines its own canonical
   operation order and its own golden fingerprints; Python fingerprints of section 6 are a stretch goal (possible because all
   exp() results are rounded to 12 digits before use, but not guaranteed).
9. **Kinship:** terms are Russian words used as dictionary keys; the PS/SC guard is dead code; from_relations hangs every
   sibling and all four grandparents on the mother and every cousin on a maternal aunt; "partner" is forced male; KIN_START
   duplicates person.ties.START by hand. Rust: KinTerm enum, one tie table owned by the person subsystem, lineage side explicit.
10. **Cohesion:** seen = 0 for a lone present member drags cohesion down by 1/5 regardless of anything else; equal weights and
    half-lives are unsourced. Keep the formula, make weights config.
11. **Minor:** World.__init__ normalises tech twice; n_target uses banker's rounding; MAX_SETTLEMENTS silently truncates on big
    planets; unification fires at a flat 20 %/year world-wide regardless of the number of states; settlement prices have no
    trade or time component except a seasonal cosine; "validate" tolerates dead states holding provinces when cause = unified
    (cannot happen).
12. No failing tests were observed for parts A and K by reading; tests were not executed in this pass (read-only task).

## 8. Improvements for the Rust design

1. [NEW] **One political engine.** Make the province-level yearly model of part A the only simulator and run it forward
   forever (not just as a 1000-year warm-up). Graft onto it the richer state attributes of part B: government form and regime
   change, laws, tax rate with the fiscal rules of B.4 feeding S, factions, alliances/trade treaties/vassalage, explicit truces
   between any ex-belligerents, sieges on the occupation front (per-settlement, already modelled as "front"), peaceful
   annexation of unowned land. Settlement populations come from province people x share (already in A as s_people) with the
   8 %-per-8-years internal migration of B.4 as share drift.
2. [NEW] **Capacity and tech per province, level from the chronicle optional.** Keep A.3.3 (chronicle dictates total level) as
   a mode "Scripted"; add mode "Emergent" where each province's capacity = sum(K of cells at its own tech tier) and the chronicle
   is not needed. This removes the hard dependency on part C for a self-sufficient engine.
3. [NEW] **Real dynasties.** Replace the scalar ruler_age/house counters by persons in the kin graph: ruler, spouse, children
   with ages drawn from species lifespan/maturity (formulas of B.4 "Ruler"); succession law (primogeniture, tanistry, election,
   council, appointed, force) picks the heir by walking the graph; house change = no eligible kin. Named figures (general,
   merchant, priest, gang_boss) become ordinary persons holding offices with tenure.
4. [NEW] **Typed causal events.** Replace formatted cause strings ("r=1.234", "main:army") by enum payloads; keep cause links
   as EventIds so a consumer can walk "revolt -> birth:secession -> join".
5. [NEW] **Level of detail as API, not as views.** Keep the idea of B.5 view(): daily at home, monthly for the own state, yearly
   for neighbours, summary beyond - expose as fn observe(place, radius_class) so perception/knowledge subsystems decide what an
   agent can know; never reveal pre-drawn future values (prefer not pre-drawing: draw death in the year it happens).
6. [NEW] **Trade and prices.** Prices today are static per settlement. Add a yearly flow solve over the road graph (surplus
   = capacity - people per good class) so grain price reacts to famine and war; keep the seasonal harvest phase of daily().
7. [NEW] **Migration between provinces/states** driven by fill N/K, famine, war loss and cohesion (none today except the
   intra-state relaxation).
8. Structure: SoA arrays for provinces/states (as numpy already does), effect lists per module with the single-writer rule of
   A.1 enforced by types; snapshots that actually restore; PARAMS and TECHS as serde-loadable config with the Python values as
   defaults; all tables in this document are small - embed them.
9. Species generality is already good (habitat/diet/communication factors); keep it and add multi-species coexistence [NEW]:
   one PolityGeo per sapient species sharing the cell grid, with contact edges where habitats touch.
