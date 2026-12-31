//! The constants of the yearly history model: order, plague, war, unions, revolts, faiths, customs and ideas.

/// \[NEW\] \[A\] What a head wins of its need on free land in the province that `super::f0` is counted of.
pub const FREE_LAND: f64 = 1.6;
pub const RHO0: f64 = 1.0;
pub const C: f64 = 2.0;
pub const A: f64 = 0.01;
pub const K_MAX: f64 = 3.0;
pub const B: f64 = 0.05;
pub const BETA: f64 = 0.25;
pub const DELTA: f64 = 0.1;
pub const ALPHA: f64 = 0.1;
pub const K_MIN: f64 = 0.1;
pub const RK_H: f64 = 0.1;
pub const RK_SUB: usize = 10;
pub const W_INIT: f64 = 0.5;
/// \[A\] Years between two counts of the germs of a province: an outbreak lasts longer than one.
pub const PLAGUE_EVERY: i64 = 4;
pub const W_REF: f64 = 0.5;
pub const BANKRUPT_MULT: f64 = 0.5;
pub const DEF_BONUS: f64 = 1.5;
pub const WAR_P: f64 = 0.03;
pub const PEACE_P: f64 = 0.10;
pub const WAR_COST: f64 = 1.0;
pub const WAR_DEAD: f64 = 0.035;
pub const WAR_DEAD_MULT: f64 = 2.0;
pub const WAR_DEAD_CAP: f64 = 0.5;
pub const SIZE_FREE: f64 = 8.0;
pub const SIZE_PEN: f64 = 0.012;
pub const TRUCE_MIN: i64 = 4;
pub const TRUCE_MAX: i64 = 15;
pub const COH_NEW: f64 = 0.2;
pub const COH_UNION: f64 = 0.5;
pub const COH_HOME: f64 = 0.6;
pub const COH_RATE: f64 = 0.05;
pub const FAITH_PEN: f64 = 0.7;
pub const UNION_P: f64 = 0.02;
pub const SEC_BELOW: f64 = 0.35;
pub const SEC_P: f64 = 0.04;
pub const W_COLL: f64 = 0.25;
pub const COLL_P: f64 = 0.10;
pub const COLL_COH: f64 = 0.5;
pub const KIN_CRISIS_W: f64 = 0.05;
pub const RULER_A: f64 = 0.004;
pub const RULER_B: f64 = 0.07;
pub const CONVERT: f64 = 0.004;
pub const SCHISM: f64 = 0.0002;
/// \[A\] The part of a year in which a land that follows its seat in all takes over its speech, where the orders and the
/// courts of the seat reach every village: some ten generations.
pub const COURT_SPEECH: f64 = 0.004;
pub const KIN_SHIFT: f64 = 0.001;
pub const KIN_KINDS: i64 = 6;
pub const LAW_RISK: f64 = 0.006;
pub const LEVEL_RISK: f64 = 0.010;
/// Machines go over from a province to its neighbours with this chance a year. What is made by hand has spread in the
/// chronicle already (`crate::civ`), and is not spread again.
pub const TECH_SPREAD: f64 = 0.12;
pub const SHOCK_LOSS: f64 = 0.10;
pub const FAITHS0: u64 = 12;
